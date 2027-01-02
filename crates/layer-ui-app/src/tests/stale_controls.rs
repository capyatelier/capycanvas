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

    pub(super) fn build_snapshot_from(&mut self, prev: &Arc<UiSnapshot>, ack: u64) -> Arc<UiSnapshot> {
        self.seq += 1;
        let mut snap = snap_from(&mut self.session, Some(prev), ack);
        let loc = self.session.localization().clone();
        let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
        let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(CommandId::NewDocument), &loc);
        Arc::make_mut(&mut snap).phone_menu = self.session.phone_menu()
            .filter(|_| self.session.state().phone.menu)
            .map(|menu| Arc::new(menu.view(&selector, self.platform, &loc)));
        snap
    }

    pub(super) fn deliver_snapshot(&mut self, snap: Arc<UiSnapshot>) -> crate::UiEventOutcome {
        self.snap = snap.clone();
        self.host.update_snapshot(snap, self.now)
    }

    pub(super) fn publish(&mut self) -> crate::UiEventOutcome {
        let ack = self.acked_seq.unwrap_or(self.seq + 1);
        let prev = self.snap.clone();
        let snap = self.build_snapshot_from(&prev, ack);
        self.deliver_snapshot(snap)
    }

    pub(super) fn publish_ack(&mut self, ack: u64) -> crate::UiEventOutcome {
        self.acked_seq = Some(self.acked_seq.unwrap_or(0).max(ack));
        self.publish()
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
                        self.host.bind_command_dispatch_seq(&cmd, seq);
                        self.acked_seq.get_or_insert(0);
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

    pub(super) fn dispatch_next_pending(&mut self) -> Option<(u64, Option<ContactId>, bool)> {
        let (seq, cmd) = if self.pending.is_empty() { return None; } else { self.pending.remove(0) };
        let (down_id, admitted) = match cmd {
            crate::SessionCommand::Ui { action, .. } => {
                let down = match &action {
                    UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
                    _ => None,
                };
                let ch = self.session.dispatch_user_action(action).unwrap();
                (down, ch.control_admitted)
            }
            crate::SessionCommand::Proof(action) => {
                let _ = layer_ui::proof_panel::apply(&mut self.session, action);
                (None, false)
            }
            _ => (None, false),
        };
        Some((seq, down_id, admitted))
    }

    pub(super) fn apply_pending_up_to(&mut self, max_seq: Option<u64>) -> u64 {
        let mut last = self.acked_seq.unwrap_or(0);
        while self.pending.first().is_some_and(|(seq, _)| max_seq.is_none_or(|limit| *seq <= limit)) {
            let (seq, _, _) = self.dispatch_next_pending().unwrap();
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
            assert!(dropped, "{effect}/{platform:?}@{viewport:?}: {stops:?}");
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
    assert!(bubble_acts.iter().any(|a| matches!(
        a,
        UiAction::Bubble { action: BubbleAction::AfterCancel { then, .. } }
            if matches!(then.as_ref(), BubbleAction::ResetRing { id, .. } if *id == bubble_id)
    )), "bubble ring double-click must emit ResetRing bound to Cancel: {bubble_acts:?}");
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
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch: curve_epoch, point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: None, contact: None,
        },
    };
    let curve_source = h3.snap.controls.find_action(ControlSurface::SettingsBar, &remove_double).expect("curve offer");
    let forged_curve = ControlInput::activate(curve_source, remove_double);
    let change = h3.session.dispatch_user_action_with_seq(forged_curve, 1).unwrap();
    assert!(!change.control_admitted, "plain ControlInput::Activate must reject double-only curve RemoveAt with first_point=Some and zero prior taps");

    let remove_secondary = UiAction::CurveEditor {
        target: curve_target,
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch: curve_epoch, point_count: None, first_point: None, pick_radius: Some(layer_ui::CURVE_PICK_RADIUS_PRECISE), contact: None,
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
                point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0), contact: None,
            },
        };
        let eff_remove = EffectAction::CurveRemoveAt {
            layer, key: key.clone(), point: [50.0, 50.0], extent: [100.0, 100.0], epoch,
            point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0),
        };
        let ce_down = UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::Contact {
                phase: ContactPhase::Down, point: [50.0, 50.0], extent: [100.0, 100.0], epoch, pick_radius: Some(8.0), contact: None,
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
        action: layer_ui::CurveEditorAction::Contact { phase, point, extent: [100.0, 100.0], epoch, pick_radius: Some(8.0), contact: None },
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
            point: [50.0, 30.0], extent: [100.0, 100.0], epoch, point_count: None, first_point: None, pick_radius: Some(8.0), contact: None,
        },
    };
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::activate(source, remove_sec), 4).unwrap().control_admitted);
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_pts(&h, &key), 2, "secondary single-click Activate removal still works");

    let (mut h, _, key, epoch, target, source, turn) = setup_curves();
    let ce = |phase, point| UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::Contact { phase, point, extent: [100.0, 100.0], epoch, pick_radius: Some(8.0), contact: None },
    };
    let cid1 = layer_ui::ContactId::new(19, NonZeroU64::new(1).unwrap());
    let cid2 = layer_ui::ContactId::new(19, NonZeroU64::new(2).unwrap());
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid1, turn, ce(ContactPhase::Down, [50.0, 50.0])), 1).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::up(cid1, ce(ContactPhase::Up, [50.0, 50.0])), 2).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid2, turn, ce(ContactPhase::Down, [50.0, 50.0])), 3).unwrap().control_admitted);
    let remove_dbl = UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch, point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0), contact: None,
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
            DummyRenderer { color, ..Default::default() },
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
    use layer_ui::Panel;

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Layers) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers });
        }
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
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
                PanelPart::Slider { id: crate::SliderId::ToolSetting("size"), track_offset, .. }
                    if panel == Panel::ToolSettings => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("Tool Settings Size slider");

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
    use layer_ui::Panel;

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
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
                PanelPart::Slider { id: crate::SliderId::ToolSetting("size"), track_offset, .. }
                    if panel == Panel::ToolSettings => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("Tool Settings Size slider");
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
fn reused_touch_id_on_toolbar_and_phone_sliders_emits_distinct_contact_serials_and_system_cancel_keeps_value() {
    let contact_id_of = |action: &UiAction| match action {
        UiAction::Control { input: ControlInput::Down { id, .. } | ControlInput::Move { id, .. } | ControlInput::Up { id, .. } | ControlInput::Cancel { id } } => Some(*id),
        _ => None,
    };

    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let slider = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
    }).expect("toolbar Size slider");
    let mid = ReproHarness::center(slider);
    let up_pos = [mid[0], mid[1] - 32.0];

    let run_touch_drag = |h: &mut ReproHarness| -> ContactId {
        let down: Vec<_> = h.touch(1, PointerPhase::Down, mid, 10).into_ui_actions().collect();
        let mv: Vec<_> = h.touch(1, PointerPhase::Move, up_pos, 10).into_ui_actions().collect();
        let up: Vec<_> = h.touch(1, PointerPhase::Up, up_pos, 10).into_ui_actions().collect();
        let d_id = down.iter().find_map(contact_id_of).expect("Down contact id");
        let m_id = mv.iter().find_map(contact_id_of).expect("Move contact id");
        let u_id = up.iter().find_map(contact_id_of).expect("Up contact id");
        assert_eq!(d_id, m_id);
        assert_eq!(m_id, u_id);
        assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })));
        d_id
    };

    let cid1 = run_touch_drag(&mut h);
    let cid2 = run_touch_drag(&mut h);
    assert!(cid2.serial > cid1.serial, "reused touch id must get a strictly newer ContactId serial: {cid1:?} vs {cid2:?}");

    let _ = h.touch(1, PointerPhase::Down, mid, 400);
    let _ = h.touch(1, PointerPhase::Move, up_pos, 10);
    let os_cancel: Vec<_> = h.touch(1, PointerPhase::Cancel, [0.0, 0.0], 10).into_ui_actions().collect();
    assert!(os_cancel.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })), "OS cancel of moved slider must commit Up: {os_cancel:?}");
    assert!(!os_cancel.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })), "OS cancel of moved slider must not rollback: {os_cancel:?}");
    let quick_d: Vec<_> = h.touch(1, PointerPhase::Down, mid, 30).into_ui_actions().collect();
    let quick_u: Vec<_> = h.touch(1, PointerPhase::Up, mid, 10).into_ui_actions().collect();
    assert!(
        !quick_d.iter().chain(&quick_u).any(|a| matches!(a, UiAction::Control { input: ControlInput::DoubleTap { .. } | ControlInput::DoubleTapReset { .. } })),
        "OS cancel must clear tap state so the next tap never double-tap resets"
    );

    let _ = h.touch(1, PointerPhase::Down, mid, 400);
    let _ = h.touch(1, PointerPhase::Move, up_pos, 10);
    h.now += 10 * MS;
    let esc = h.host.key_event(
        &ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() },
        h.now,
    );
    let esc_actions: Vec<_> = esc.into_ui_actions().collect();
    assert!(
        esc_actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })),
        "Escape during slider drag must emit Cancel rollback: {esc_actions:?}"
    );

    let mut phone = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let rail0 = phone.phone_part_rect(PhonePart::Slider(0)).expect("phone Size rail");
    let r_mid = ReproHarness::center(rail0);
    let r_up = [r_mid[0], r_mid[1] - 32.0];
    let run_phone_drag = |p: &mut ReproHarness| -> ContactId {
        let down: Vec<_> = p.touch(1, PointerPhase::Down, r_mid, 10).into_ui_actions().collect();
        let mv: Vec<_> = p.touch(1, PointerPhase::Move, r_up, 10).into_ui_actions().collect();
        let up: Vec<_> = p.touch(1, PointerPhase::Up, r_up, 10).into_ui_actions().collect();
        let d_id = down.iter().find_map(contact_id_of).expect("phone Down contact id");
        let u_id = up.iter().find_map(contact_id_of).expect("phone Up contact id");
        assert_eq!(d_id, u_id);
        assert!(mv.iter().any(|a| contact_id_of(a) == Some(d_id)));
        d_id
    };
    let pcid1 = run_phone_drag(&mut phone);
    let pcid2 = run_phone_drag(&mut phone);
    assert!(pcid2.serial > pcid1.serial, "reused touch id on phone rail must get a newer ContactId serial: {pcid1:?} vs {pcid2:?}");
}

#[test]
fn revoking_one_panel_surface_cancels_only_its_press_and_preserves_other_owner() {
    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let layout = h.host.latest_layout();
    let slider = layout.hits.iter().find_map(|(r, hit)| {
        matches!(layout.parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
    }).expect("toolbar Size slider");
    let color_swap = layout.hits.iter().find_map(|(r, hit)| {
        matches!(
            layout.parts.panel(*hit),
            Some((layer_ui::Panel::Color, PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. }))
                if matches!(action.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap })
        ).then_some(*r)
    }).expect("Color panel Swap button");

    let slider_pt = ReproHarness::center(slider);
    let swap_pt = ReproHarness::center(color_swap);

    let touch_down = h.touch(1, PointerPhase::Down, slider_pt, 10);
    assert!(touch_down.ui_actions().any(|a| matches!(a, UiAction::Control { input: ControlInput::Down { .. } })));
    h.now += 10 * MS;
    let mouse_down = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, swap_pt, vp, h.now));
    assert!(mouse_down.consumed);

    h.session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    h.publish();

    let stale_touch_mv = h.touch(1, PointerPhase::Move, [slider_pt[0], slider_pt[1] - 30.0], 10);
    assert!(stale_touch_mv.ui_actions().next().is_none(), "revoked Toolbar press must be cancelled: {:?}", stale_touch_mv.ops);

    h.now += 10 * MS;
    let mouse_up: Vec<_> = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, swap_pt, vp, h.now)).into_ui_actions().collect();
    assert!(
        mouse_up.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::Swap })),
        "revoking Toolbar must preserve Color panel button press: {mouse_up:?}"
    );
}

#[test]
fn second_value_control_press_is_rejected_while_first_slider_drag_runs_on_desktop_and_phone() {
    let apply_all = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        let actions: Vec<_> = out.into_ui_actions().collect();
        for a in &actions {
            h.dispatch_user(a.clone());
        }
        actions
    };

    let down_id = |actions: &[UiAction]| actions.iter().find_map(|a| match a {
        UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
        _ => None,
    });

    let solo_desktop = || {
        let vp = [1440.0, 900.0];
        let mut hs = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let size_r = hs.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(hs.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
        }).expect("desktop size rail");
        let s_start = ReproHarness::center(size_r);
        let s_mid = [s_start[0], (size_r.y + 8.0).min(s_start[1] - 32.0)];
        let s_end = [s_start[0], (size_r.y + 4.0).min(s_start[1] - 48.0)];
        hs.now += 10 * MS;
        let d = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, s_start, vp, hs.now));
        apply_all(&mut hs, d);
        hs.now += 10 * MS;
        let m1 = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_mid, vp, hs.now));
        apply_all(&mut hs, m1);
        hs.now += 10 * MS;
        let m2 = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, hs.now));
        apply_all(&mut hs, m2);
        hs.now += 10 * MS;
        let u = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, hs.now));
        apply_all(&mut hs, u);
        hs.publish();
        let expected_size = hs.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().field.value;

        let mut hf = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let strength_r = hf.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(hf.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), .. }))).then_some(*r)
        }).expect("desktop strength rail");
        let st_start = ReproHarness::center(strength_r);
        let st_move = [st_start[0], st_start[1] - 36.0];
        let d = hf.touch(1, PointerPhase::Down, st_start, 10);
        apply_all(&mut hf, d);
        let m = hf.touch(1, PointerPhase::Move, st_move, 10);
        apply_all(&mut hf, m);
        let u = hf.touch(1, PointerPhase::Up, st_move, 10);
        apply_all(&mut hf, u);
        hf.publish();
        let expected_strength = hf.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().field.value;
        (expected_size, expected_strength)
    };
    let (solo_desktop_size, solo_desktop_strength) = solo_desktop();

    for finger_releases_first in [true, false] {
        let vp = [1440.0, 900.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let find_slider = |h: &ReproHarness, want_size: bool| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(r, hit)| {
                matches!(
                    layout.parts.panel(*hit),
                    Some((_, PanelPart::Slider { id, .. }))
                        if (want_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                            || (!want_size && matches!(id, crate::SliderId::ToolbarStrength(_)))
                ).then_some(*r)
            }).expect("toolbar slider")
        };
        let size_r = find_slider(&h, true);
        let strength_r = find_slider(&h, false);
        let initial_size = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().field.value;

        let s_start = ReproHarness::center(size_r);
        let s_mid = [s_start[0], (size_r.y + 8.0).min(s_start[1] - 32.0)];
        let s_end = [s_start[0], (size_r.y + 4.0).min(s_start[1] - 48.0)];
        let st_start = ReproHarness::center(strength_r);
        let st_move = [st_start[0], st_start[1] - 36.0];

        h.now += 10 * MS;
        let d_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, s_start, vp, h.now));
        let size_cid = down_id(&apply_all(&mut h, d_mouse)).expect("desktop Size Down accepted");
        h.now += 10 * MS;
        let m_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_mid, vp, h.now));
        apply_all(&mut h, m_mouse);
        h.publish();
        let moved_size = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().field.value;
        assert!((moved_size - initial_size).abs() > 1.0, "desktop Size drag must move value: {initial_size} -> {moved_size}");

        let dup_d = h.touch(9, PointerPhase::Down, s_start, 10);
        assert!(dup_d.ui_actions().next().is_none(), "same-rail duplicate Size Down must be rejected: {:?}", dup_d.ops);
        let dup_m = h.touch(9, PointerPhase::Move, [s_start[0], s_start[1] + 24.0], 10);
        assert!(dup_m.ui_actions().next().is_none());
        let dup_u = h.touch(9, PointerPhase::Up, [s_start[0], s_start[1] + 24.0], 10);
        assert!(dup_u.ui_actions().next().is_none());

        let d_touch = h.touch(1, PointerPhase::Down, st_start, 10);
        let strength_cid = down_id(&apply_all(&mut h, d_touch)).expect("desktop Strength Down accepted");
        assert_ne!(size_cid, strength_cid, "desktop rails must get distinct accepted IDs");
        let m_touch = h.touch(1, PointerPhase::Move, st_move, 10);
        apply_all(&mut h, m_touch);

        if finger_releases_first {
            let u_touch = h.touch(1, PointerPhase::Up, st_move, 10);
            apply_all(&mut h, u_touch);
            h.now += 10 * MS;
            let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, h.now));
            apply_all(&mut h, m2);
            h.now += 10 * MS;
            let u_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, h.now));
            apply_all(&mut h, u_mouse);
        } else {
            h.now += 10 * MS;
            let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, h.now));
            apply_all(&mut h, m2);
            h.now += 10 * MS;
            let u_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, h.now));
            apply_all(&mut h, u_mouse);
            let u_touch = h.touch(1, PointerPhase::Up, st_move, 10);
            apply_all(&mut h, u_touch);
        }
        h.publish();
        let final_size = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().field.value;
        let final_strength = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().field.value;
        assert!((final_size - solo_desktop_size).abs() < 1e-3,
            "desktop finger_releases_first={finger_releases_first}: Size {final_size} != solo {solo_desktop_size}");
        assert!((final_strength - solo_desktop_strength).abs() < 1e-3,
            "desktop finger_releases_first={finger_releases_first}: Strength {final_strength} != solo {solo_desktop_strength}");
    }

    let solo_phone = || {
        let vp = [390.0, 844.0];
        let mut hs = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
        let rail0 = hs.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            let p = hs.host.latest_layout().parts.phone(*hit);
            let c = ReproHarness::center(*r);
            (matches!(p, Some(PhonePart::Slider(0) | PhonePart::SliderTrack(0)))
                && hs.host.latest_layout().hits.hit_test_owned_for(c, PointerSource::Mouse { button: ctk::MouseButton::Primary }).is_some())
                .then_some(*r)
        }).expect("mouse-hittable phone Size rail");
        let s_start = ReproHarness::center(rail0);
        let s_mid = [s_start[0], s_start[1] - 40.0];
        let s_end = [s_start[0], s_start[1] - 60.0];
        hs.now += 10 * MS;
        let d = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, s_start, vp, hs.now));
        apply_all(&mut hs, d);
        hs.now += 10 * MS;
        let m1 = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_mid, vp, hs.now));
        apply_all(&mut hs, m1);
        hs.now += 10 * MS;
        let m2 = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, hs.now));
        apply_all(&mut hs, m2);
        hs.now += 10 * MS;
        let u = hs.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, hs.now));
        apply_all(&mut hs, u);
        hs.publish();
        let expected_size = hs.snap.controls.resolve_phone_slider(0).unwrap().field.value;

        let mut hf = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
        let rail1 = hf.phone_part_rect(PhonePart::Slider(1)).expect("phone Strength rail");
        let st_start = ReproHarness::center(rail1);
        let st_move = [st_start[0], st_start[1] - 40.0];
        let d = hf.touch(1, PointerPhase::Down, st_start, 10);
        apply_all(&mut hf, d);
        let m = hf.touch(1, PointerPhase::Move, st_move, 10);
        apply_all(&mut hf, m);
        let u = hf.touch(1, PointerPhase::Up, st_move, 10);
        apply_all(&mut hf, u);
        hf.publish();
        let expected_strength = hf.snap.controls.resolve_phone_slider(1).unwrap().field.value;
        (expected_size, expected_strength)
    };
    let (solo_phone_size, solo_phone_strength) = solo_phone();

    for finger_releases_first in [true, false] {
        let vp = [390.0, 844.0];
        let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
        let rail0 = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            let p = h.host.latest_layout().parts.phone(*hit);
            let c = ReproHarness::center(*r);
            (matches!(p, Some(PhonePart::Slider(0) | PhonePart::SliderTrack(0)))
                && h.host.latest_layout().hits.hit_test_owned_for(c, PointerSource::Mouse { button: ctk::MouseButton::Primary }).is_some())
                .then_some(*r)
        }).expect("mouse-hittable phone Size rail");
        let rail1 = h.phone_part_rect(PhonePart::Slider(1)).expect("phone Strength rail");
        let initial_size = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;

        let s_start = ReproHarness::center(rail0);
        let s_mid = [s_start[0], s_start[1] - 40.0];
        let s_end = [s_start[0], s_start[1] - 60.0];
        let st_start = ReproHarness::center(rail1);
        let st_move = [st_start[0], st_start[1] - 40.0];

        h.now += 10 * MS;
        let d_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, s_start, vp, h.now));
        let size_cid = down_id(&apply_all(&mut h, d_mouse)).expect("phone Size Down accepted");
        h.now += 10 * MS;
        let m_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_mid, vp, h.now));
        apply_all(&mut h, m_mouse);
        h.publish();
        let moved_size = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;
        assert!((moved_size - initial_size).abs() > 1.0, "phone Size drag must move value: {initial_size} -> {moved_size}");

        let dup_d = h.touch(9, PointerPhase::Down, s_start, 10);
        assert!(dup_d.ui_actions().next().is_none(), "phone same-rail duplicate Size Down must be rejected: {:?}", dup_d.ops);
        let dup_m = h.touch(9, PointerPhase::Move, [s_start[0], s_start[1] + 24.0], 10);
        assert!(dup_m.ui_actions().next().is_none());
        let dup_u = h.touch(9, PointerPhase::Up, [s_start[0], s_start[1] + 24.0], 10);
        assert!(dup_u.ui_actions().next().is_none());

        let d_touch = h.touch(1, PointerPhase::Down, st_start, 10);
        let strength_cid = down_id(&apply_all(&mut h, d_touch)).expect("phone Strength Down accepted");
        assert_ne!(size_cid, strength_cid, "phone rails must get distinct accepted IDs");
        let m_touch = h.touch(1, PointerPhase::Move, st_move, 10);
        apply_all(&mut h, m_touch);

        if finger_releases_first {
            let u_touch = h.touch(1, PointerPhase::Up, st_move, 10);
            apply_all(&mut h, u_touch);
            h.now += 10 * MS;
            let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, h.now));
            apply_all(&mut h, m2);
            h.now += 10 * MS;
            let u_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, h.now));
            apply_all(&mut h, u_mouse);
        } else {
            h.now += 10 * MS;
            let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s_end, vp, h.now));
            apply_all(&mut h, m2);
            h.now += 10 * MS;
            let u_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s_end, vp, h.now));
            apply_all(&mut h, u_mouse);
            let u_touch = h.touch(1, PointerPhase::Up, st_move, 10);
            apply_all(&mut h, u_touch);
        }
        h.publish();
        let final_size = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;
        let final_strength = h.snap.controls.resolve_phone_slider(1).unwrap().field.value;
        assert!((final_size - solo_phone_size).abs() < 1e-3,
            "phone finger_releases_first={finger_releases_first}: Size {final_size} != solo {solo_phone_size}");
        assert!((final_strength - solo_phone_strength).abs() < 1e-3,
            "phone finger_releases_first={finger_releases_first}: Strength {final_strength} != solo {solo_phone_strength}");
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

#[test]
fn phone_rail_diagonal_inward_move_keeps_adjusted_value_on_os_cancel() {
    let vp = [390.0, 844.0];
    let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
    let rail0 = h.phone_part_rect(PhonePart::Slider(0)).expect("phone Size rail");
    let start = ReproHarness::center(rail0);
    let moved = [start[0] + 64.0, start[1] - 32.0];
    let initial = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;

    let d_actions: Vec<_> = h.touch(1, PointerPhase::Down, start, 10).into_ui_actions().collect();
    for a in d_actions { h.dispatch_user(a); }
    let m_actions: Vec<_> = h.touch(1, PointerPhase::Move, moved, 10).into_ui_actions().collect();
    for a in m_actions { h.dispatch_user(a); }
    h.publish();
    let adjusted = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;
    assert!((adjusted - initial).abs() > 1.0, "diagonal inward+up move must adjust rail: {initial} -> {adjusted}");

    let cancel_actions: Vec<_> = h.touch(1, PointerPhase::Cancel, [0.0, 0.0], 10).into_ui_actions().collect();
    assert!(
        cancel_actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })),
        "OS cancel after accepted adjustment must emit Up: {cancel_actions:?}"
    );
    assert!(
        !cancel_actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })),
        "OS cancel after accepted adjustment must not roll back: {cancel_actions:?}"
    );
    for a in cancel_actions { h.dispatch_user(a); }
    h.publish();
    let after = h.snap.controls.resolve_phone_slider(0).unwrap().field.value;
    assert!((after - adjusted).abs() < 0.5, "rail must stay at adjusted value after OS cancel: {initial} -> {adjusted} -> {after}");
}

#[test]
fn finger_tap_on_scrubbed_tool_panel_number_does_not_open_editor_while_mouse_drags() {
    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let (readout_rect, readout_id) = {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(r, owner, hit)| {
            if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
                return None;
            }
            match layout.parts.panel(*hit) {
                Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { id, bar_track: None, .. })) => Some((*r, id.clone())),
                _ => None,
            }
        }).expect("Tool Settings panel numeric readout outside settings bar")
    };
    let value_of = |h: &ReproHarness| -> f32 {
        let layout = h.host.latest_layout();
        layout.hits.iter().find_map(|(_, hit)| {
            match layout.parts.panel(*hit) {
                Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { id, value, .. })) if id == readout_id => Some(value),
                _ => None,
            }
        }).expect("numeric readout value")
    };
    let initial = value_of(&h);
    let center = ReproHarness::center(readout_rect);
    let mid = [center[0], center[1] - 40.0];
    let end = [center[0], center[1] - 90.0];

    let apply = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        for a in out.into_ui_actions() {
            h.dispatch_user(a);
        }
    };
    h.now += 10 * MS;
    let d_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, center, vp, h.now));
    apply(&mut h, d_mouse);
    h.now += 10 * MS;
    let m1 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, mid, vp, h.now));
    apply(&mut h, m1);
    h.publish();
    h.settle();
    let mid_val = value_of(&h);
    assert!((mid_val - initial).abs() > 1e-3, "mouse scrub must change Tool panel number: {initial} -> {mid_val}");

    let tap_down = h.touch(1, PointerPhase::Down, center, 10);
    assert!(!tap_down.ime_changed, "finger Down on scrubbed number must not open editor");
    let tap_up = h.touch(1, PointerPhase::Up, center, 20);
    assert!(!tap_up.ime_changed, "finger tap Up on scrubbed number must not open editor");
    h.now += 10 * MS;
    let typed = h.host.key_event(
        &ctk::KeyPress { keysym: '9' as u32, utf8: "9".into(), modifiers: ctk::KeyModifiers::default() },
        h.now,
    );
    assert!(!typed.ime_changed, "typing while mouse scrubs must not edit the field");

    h.now += 10 * MS;
    let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, end, vp, h.now));
    apply(&mut h, m2);
    h.now += 10 * MS;
    let u_mouse = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, end, vp, h.now));
    apply(&mut h, u_mouse);
    h.publish();
    h.settle();
    let final_val = value_of(&h);
    assert!((final_val - initial).abs() > (mid_val - initial).abs() - 1e-3,
        "mouse scrub must keep advancing cleanly after rejected finger tap: {initial} -> {mid_val} -> {final_val}");
}

#[test]
fn color_wheel_move_at_exact_down_point_then_cancel_restores_color() {
    let vp = [1440.0, 900.0];
    let make_color_harness = || {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_user(UiAction::Color {
            action: layer_ui::ColorAction::Definition {
                color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.2, 0.2, 1.0]).unwrap(),
            },
        });
        h.publish();
        h
    };
    let mut h = make_color_harness();
    let (stage_rect, wheel_local) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::ColorWheelStage { wheel, .. } if panel == layer_ui::Panel::Color => Some((*r, *wheel)),
            _ => None,
        }).flatten()
    }).expect("Color panel wheel stage");
    let before = h.session.state().colors.definition();
    let wheel_world = wheel_local.translate(stage_rect.x, stage_rect.y);
    let ring_r = wheel_world.width.min(wheel_world.height) * 0.45;
    let center = ReproHarness::center(wheel_world);
    let mut target_pt = None;
    for k in 0..8 {
        let angle = k as f32 * std::f32::consts::FRAC_PI_4;
        let candidate = [center[0] + angle.cos() * ring_r, center[1] + angle.sin() * ring_r];
        let mut probe = make_color_harness();
        for a in probe.touch(1, PointerPhase::Down, candidate, 10).into_ui_actions() {
            probe.dispatch_user(a);
        }
        if probe.session.state().colors.definition() != before {
            target_pt = Some(candidate);
            break;
        }
    }
    let pt = target_pt.expect("hue ring point distinct from initial color");

    for a in h.touch(1, PointerPhase::Down, pt, 10).into_ui_actions() {
        h.dispatch_user(a);
    }
    let after_down = h.session.state().colors.definition();
    assert_ne!(after_down, before, "touch Down on hue ring must preview a different color");

    for a in h.touch(1, PointerPhase::Move, pt, 10).into_ui_actions() {
        h.dispatch_user(a);
    }
    for a in h.touch(1, PointerPhase::Cancel, pt, 10).into_ui_actions() {
        h.dispatch_user(a);
    }
    assert_eq!(
        h.session.state().colors.definition(),
        before,
        "Move at exact Down point on color wheel then Cancel must restore initial color",
    );
}

#[test]
fn proof_arc_moved_out_and_back_to_start_then_cancel_stays_at_start() {
    use layer_core::Document;
    use layer_core::color::SampleDepth;
    use layer_ui::parameter_pad::ParameterDialGeometry;
    use layer_ui::proof_panel::apply as apply_proof;
    use layer_ui::{CustomizationAction, Panel, ProofMode};
    use crate::{AppOutputOp, SessionCommand};

    let viewport = [1600.0, 1200.0];
    let mut document = Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let color = document.composition().color;
    let mut session = UiSession::new(
        DummyRenderer { color, ..Default::default() },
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

    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.set_proof_texture_ready();
    let mut now = 10 * MS;
    host.update_snapshot(snap0, now);
    let _ = host.build_scene(viewport, 1.0, Some(true), now);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);

    let (dial_rect, dial_size) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::ProofDial { size, .. } if panel == Panel::Proof => Some((*r, *size)),
            _ => None,
        }).flatten()
    }).expect("ProofDial");
    let geom = ParameterDialGeometry::new(dial_size).unwrap();
    let p_local = geom.arcs[0].point(0.5);
    let q_local = geom.arcs[0].point(0.15);
    let p = [dial_rect.x + p_local[0], dial_rect.y + p_local[1]];
    let q = [dial_rect.x + q_local[0], dial_rect.y + q_local[1]];

    let mut apply_touch = |session: &mut UiSession<DummyRenderer>, phase: PointerPhase, pos: [f32; 2]| {
        now += 16 * MS;
        let ev = PointerEvent::touch(1, phase, pos, viewport, now).with_device_ns(now);
        let out = host.dispatch_pointer_for_scene(ev, 1, None);
        for op in out.ops {
            if let AppOutputOp::Action(SessionCommand::Proof(action)) = op {
                let _ = apply_proof(session, action);
            }
        }
    };
    apply_touch(&mut session, PointerPhase::Down, p);
    let at_start = session.engine().document().output().sdr;
    apply_touch(&mut session, PointerPhase::Move, q);
    let at_excursion = session.engine().document().output().sdr;
    assert_ne!(at_excursion, at_start, "moving along Proof arc must change SDR rendition");
    apply_touch(&mut session, PointerPhase::Move, p);
    let returned = session.engine().document().output().sdr;
    assert_eq!(returned, at_start, "moving back to start point must return SDR rendition to start");
    apply_touch(&mut session, PointerPhase::Cancel, p);
    let after_cancel = session.engine().document().output().sdr;
    assert_eq!(
        after_cancel,
        at_start,
        "Proof arc moved out to Q and back to P then cancelled must stay at P ({at_start:?}), not jump back to Q ({at_excursion:?}); got {after_cancel:?}",
    );
}

#[test]
fn mouse_toolbar_size_and_finger_color_panel_or_gradient_bar_opacity_work_together() {
    let apply_all = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        for a in out.into_ui_actions() {
            h.dispatch_user(a);
        }
    };
    let send_mouse = |h: &mut ReproHarness, phase: PointerPhase, pos: [f32; 2]| {
        h.now += 10 * MS;
        let out = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, h.viewport, h.now));
        apply_all(h, out);
    };
    let send_touch = |h: &mut ReproHarness, id: u64, phase: PointerPhase, pos: [f32; 2]| {
        let out = h.touch(id, phase, pos, 10);
        apply_all(h, out);
    };

    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_user(UiAction::Color {
        action: layer_ui::ColorAction::Definition {
            color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.2, 0.2, 1.0]).unwrap(),
        },
    });
    h.publish();
    let size_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
    }).expect("toolbar Size slider");
    let (stage_r, wheel_local) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::ColorWheelStage { wheel, .. } if panel == layer_ui::Panel::Color => Some((*r, *wheel)),
            _ => None,
        }).flatten()
    }).expect("Color panel wheel stage");
    let wheel_world = wheel_local.translate(stage_r.x, stage_r.y);
    let wc = ReproHarness::center(wheel_world);
    let wr = wheel_world.width.min(wheel_world.height) * 0.45;
    let color_pt = |deg: f32| {
        let a = deg.to_radians();
        [wc[0] + a.cos() * wr, wc[1] + a.sin() * wr]
    };
    let s0 = ReproHarness::center(size_r);
    let s1 = [s0[0], (size_r.y + 12.0).min(s0[1] - 28.0)];
    let s2 = [s0[0], (size_r.y + 4.0).min(s0[1] - 48.0)];
    let initial_size = h.snap.brush.brush.diameter;
    let initial_color = h.session.state().colors.definition();

    send_mouse(&mut h, PointerPhase::Down, s0);
    send_touch(&mut h, 1, PointerPhase::Down, color_pt(120.0));
    send_mouse(&mut h, PointerPhase::Move, s1);
    send_touch(&mut h, 1, PointerPhase::Move, color_pt(200.0));
    send_mouse(&mut h, PointerPhase::Move, s2);
    send_touch(&mut h, 1, PointerPhase::Move, color_pt(250.0));
    send_touch(&mut h, 1, PointerPhase::Up, color_pt(250.0));
    send_mouse(&mut h, PointerPhase::Up, s2);
    h.publish();
    assert!((h.snap.brush.brush.diameter - initial_size).abs() > 1.0,
        "toolbar Size must commit after coexisting with panel Color: {initial_size} -> {}", h.snap.brush.brush.diameter);
    assert_ne!(h.session.state().colors.definition(), initial_color,
        "panel Color must commit after coexisting with toolbar Size");

    let mut g = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Painter);
    g.apply_user([UiAction::Invoke { command: CommandId::Gradient }]);
    let grad_of = |snap: &UiSnapshot| snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
        .filter_map(|e| e.item.as_ref())
        .find_map(|i| match &i.option {
            ToolOption::Gradient(c) => match &c.value {
                layer_core::EffectValue::Gradient(gr) => Some(gr.clone()),
                _ => None,
            },
            _ => None,
        }).expect("gradient on settings bar");
    let opacity_of = |snap: &UiSnapshot| snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
        .filter_map(|e| e.item.as_ref())
        .find_map(|i| match &i.option {
            ToolOption::Numeric(n) if n.id == "opacity" => Some(n.value),
            _ => None,
        }).expect("opacity on settings bar");
    let bar_grad = g.host.latest_layout().hits.iter_owned().find_map(|(r, owner, hit)| {
        matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, _))
            .then(|| g.host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, PanelPart::GradientBar { .. }).then_some(*r)).flatten())
            .flatten()
    }).expect("settings bar GradientBar");
    let (bar_opacity, bar_is_slider) = g.host.latest_layout().hits.iter_owned().find_map(|(r, owner, hit)| {
        matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, _))
            .then(|| g.host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                PanelPart::Slider { id: crate::SliderId::ToolSetting(name), .. } if *name == "opacity" => Some((*r, true)),
                PanelPart::NumericReadout { id: crate::SliderId::ToolSetting(name), .. } if *name == "opacity" => Some((*r, false)),
                _ => None,
            }).flatten())
            .flatten()
    }).expect("settings bar Opacity");
    let initial_opacity = opacity_of(&g.snap);
    let g_start = [bar_grad.x + bar_grad.width * 0.5, bar_grad.y + bar_grad.height * 0.5];
    let g_mid = [bar_grad.x + bar_grad.width * 0.35, g_start[1]];
    let g_end = [bar_grad.x + bar_grad.width * 0.78, g_start[1]];
    let o_start = [bar_opacity.x + bar_opacity.width * 0.45, bar_opacity.y + bar_opacity.height * 0.5];
    let o_end = [bar_opacity.x + 6.0, o_start[1]];

    send_mouse(&mut g, PointerPhase::Down, g_start);
    send_mouse(&mut g, PointerPhase::Move, g_mid);
    g.publish();
    g.settle();
    let mid_stop = grad_of(&g.snap).stops.get(1).expect("added middle stop").position;
    send_touch(&mut g, 2, PointerPhase::Down, o_start);
    send_touch(&mut g, 2, PointerPhase::Move, o_end);
    send_touch(&mut g, 2, PointerPhase::Up, o_end);
    send_mouse(&mut g, PointerPhase::Move, g_end);
    send_mouse(&mut g, PointerPhase::Up, g_end);
    g.publish();
    let final_stop = grad_of(&g.snap).stops.get(1).expect("moved middle stop").position;
    let final_opacity = opacity_of(&g.snap);
    assert!(final_stop > mid_stop + 0.15, "gradient stop must keep moving after finger lifts Opacity: mid={mid_stop} -> final={final_stop}");
    assert!((final_opacity - initial_opacity).abs() > 0.05,
        "settings bar Opacity must commit: {initial_opacity} -> {final_opacity} (rect={bar_opacity:?}, slider={bar_is_slider})");
}

#[test]
fn brush_settings_pressure_curve_blocks_second_curve_press_while_amount_slider_stays_free() {
    use layer_ui::{BrushSettingsSection, PenInput};
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;

    let vp = [1440.0, 900.0];
    let make_pen_settings = || {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } },
        ]);
        h.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve {
                key: PenInput::Pressure.into(),
                points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]],
            },
        }).unwrap();
        h.publish();
        h.settle();
        h
    };
    let apply = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        for a in out.into_ui_actions() {
            h.dispatch_user(a);
        }
    };
    let find_curve_and_amount = |h: &ReproHarness| {
        let layout = h.host.latest_layout();
        let curve = layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.with_overlay(*hit, |part| {
                matches!(
                    part,
                    OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)), target: FormTarget::Surface })
                ).then_some(*r)
            }).flatten()
        }).expect("Pen pressure curve plot");
        let amount = layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.with_overlay(*hit, |part| match part {
                OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::PenAmount(dyn_id)), target: FormTarget::Slider }) => Some((*r, *dyn_id)),
                _ => None,
            }).flatten()
        }).expect("Pen pressure Amount slider");
        (curve, amount)
    };
    let curve_mid_y = |h: &ReproHarness| -> f32 {
        let view = h.snap.brush_settings.as_ref().expect("brush settings open");
        let pen = view.pen.active.iter().find(|p| p.input == PenInput::Pressure).expect("pressure input");
        pen.curve.points[1][1]
    };
    let amount_val = |h: &ReproHarness, dyn_id: &str| -> f32 {
        let view = h.snap.brush_settings.as_ref().expect("brush settings open");
        let pen = view.pen.active.iter().find(|p| p.input == PenInput::Pressure).expect("pressure input");
        pen.bindings.iter().find(|b| b.dynamic_id == dyn_id).expect("binding").amount.value
    };

    let mut h1 = make_pen_settings();
    let (curve_r, _) = find_curve_and_amount(&h1);
    let mid_pt = [curve_r.x + curve_r.width * 0.5, curve_r.y + curve_r.height * 0.5];
    let mid_up = [mid_pt[0], curve_r.y + curve_r.height * 0.25];
    let mid_top = [mid_pt[0], curve_r.y + curve_r.height * 0.15];
    let other_pt = [curve_r.x + curve_r.width * 0.22, curve_r.y + curve_r.height * 0.78];
    let other_drag = [other_pt[0], curve_r.y + curve_r.height * 0.30];

    h1.now += 10 * MS;
    let d_m = h1.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, mid_pt, vp, h1.now));
    apply(&mut h1, d_m);
    h1.now += 10 * MS;
    let m1 = h1.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, mid_up, vp, h1.now));
    apply(&mut h1, m1);
    h1.publish();
    let y_after_m1 = curve_mid_y(&h1);
    assert!(y_after_m1 > 0.62, "mouse must lift middle curve point: {y_after_m1}");

    let d_t = h1.touch(1, PointerPhase::Down, other_pt, 10);
    assert!(!d_t.ui_actions().any(|a| matches!(a, UiAction::CurveEditor { .. })),
        "second finger press on pressure curve must be refused: {:?}", d_t.ops);
    let m_t = h1.touch(1, PointerPhase::Move, other_drag, 10);
    assert!(!m_t.ui_actions().any(|a| matches!(a, UiAction::CurveEditor { .. })));
    let u_t = h1.touch(1, PointerPhase::Up, other_drag, 10);
    assert!(!u_t.ui_actions().any(|a| matches!(a, UiAction::CurveEditor { .. })));

    h1.now += 10 * MS;
    let m2 = h1.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, mid_top, vp, h1.now));
    apply(&mut h1, m2);
    h1.now += 10 * MS;
    let u_m = h1.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, mid_top, vp, h1.now));
    apply(&mut h1, u_m);
    h1.publish();
    let final_pts = &h1.snap.brush_settings.as_ref().unwrap().pen.active.iter().find(|p| p.input == PenInput::Pressure).unwrap().curve.points;
    assert_eq!(final_pts.len(), 3, "rejected finger press must not insert another point: {final_pts:?}");
    assert!(final_pts[1][1] > y_after_m1 + 0.05, "mouse drag must continue after refused finger press: {y_after_m1} -> {}", final_pts[1][1]);

    let mut h2 = make_pen_settings();
    let (curve_r, (amount_r, dyn_id)) = find_curve_and_amount(&h2);
    let before_amount = amount_val(&h2, dyn_id);
    let mid_pt = [curve_r.x + curve_r.width * 0.5, curve_r.y + curve_r.height * 0.5];
    let mid_up = [mid_pt[0], curve_r.y + curve_r.height * 0.25];
    let mid_top = [mid_pt[0], curve_r.y + curve_r.height * 0.15];
    let a0 = [amount_r.x + amount_r.width * 0.5, amount_r.y + amount_r.height * 0.5];
    let a1 = [amount_r.x + amount_r.width * 0.15, a0[1]];

    h2.now += 10 * MS;
    let d_m = h2.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, mid_pt, vp, h2.now));
    apply(&mut h2, d_m);
    h2.now += 10 * MS;
    let m1 = h2.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, mid_up, vp, h2.now));
    apply(&mut h2, m1);

    let d_t = h2.touch(2, PointerPhase::Down, a0, 10);
    apply(&mut h2, d_t);
    let m_t = h2.touch(2, PointerPhase::Move, a1, 10);
    apply(&mut h2, m_t);
    let u_t = h2.touch(2, PointerPhase::Up, a1, 10);
    apply(&mut h2, u_t);

    h2.now += 10 * MS;
    let m2 = h2.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, mid_top, vp, h2.now));
    apply(&mut h2, m2);
    h2.now += 10 * MS;
    let u_m = h2.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, mid_top, vp, h2.now));
    apply(&mut h2, u_m);
    h2.publish();
    let after_y = curve_mid_y(&h2);
    let after_amount = amount_val(&h2, dyn_id);
    assert!(after_y > 0.72, "pressure curve must commit after Amount slider releases: {after_y}");
    assert!((after_amount - before_amount).abs() > 0.05, "Amount slider beside curve must work simultaneously: {before_amount} -> {after_amount}");
}

#[test]
fn mouse_toolbar_size_and_finger_panel_strength_follow_session_rule() {
    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let strength_bound = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength)
        .expect("toolbar Strength binding");
    let strength_id = strength_bound.field.id;
    let size_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
    }).expect("toolbar Size slider");
    let strength_r = h.host.latest_layout().hits.iter_owned().find_map(|(r, owner, hit)| {
        if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
            return None;
        }
        h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::Slider { id: crate::SliderId::ToolSetting(name), .. }
                if panel == layer_ui::Panel::ToolSettings && *name == strength_id => Some(*r),
            _ => None,
        }).flatten()
    }).unwrap_or_else(|| panic!("Tool Settings panel Strength slider for id={strength_id:?}"));
    let initial_size = h.snap.brush.brush.diameter;
    let initial_strength = h.snap.tool_setting(strength_id).expect("strength setting").value;
    let apply = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        for a in out.into_ui_actions() {
            h.dispatch_user(a);
        }
    };
    let s0 = ReproHarness::center(size_r);
    let s1 = [s0[0], (size_r.y + 12.0).min(s0[1] - 32.0)];
    let s2 = [s0[0], (size_r.y + 4.0).min(s0[1] - 48.0)];
    let st0 = [strength_r.x + strength_r.width * 0.75, strength_r.y + strength_r.height * 0.5];
    let st1 = [strength_r.x + strength_r.width * 0.25, st0[1]];

    h.now += 10 * MS;
    let d_m = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, s0, vp, h.now));
    apply(&mut h, d_m);
    h.now += 10 * MS;
    let m_m1 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s1, vp, h.now));
    apply(&mut h, m_m1);
    let mid_size = h.session.state().brush.diameter;
    let d_t = h.touch(1, PointerPhase::Down, st0, 10);
    apply(&mut h, d_t);
    let m_t = h.touch(1, PointerPhase::Move, st1, 10);
    apply(&mut h, m_t);
    h.now += 10 * MS;
    let m_m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, s2, vp, h.now));
    apply(&mut h, m_m2);
    let size_at_s2 = h.session.state().brush.diameter;
    let u_t = h.touch(1, PointerPhase::Up, st1, 10);
    apply(&mut h, u_t);
    h.now += 10 * MS;
    let u_m = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, s2, vp, h.now));
    apply(&mut h, u_m);
    h.publish();
    let final_size = h.snap.brush.brush.diameter;
    let final_strength = h.snap.tool_setting(strength_id).expect("strength setting").value;
    assert!((mid_size - initial_size).abs() > 1.0, "mouse drag must move Size before finger presses panel Strength: {initial_size} -> {mid_size}");
    assert!(size_at_s2 > mid_size + 0.5, "mouse Size drag must continue to s2: {mid_size} -> {size_at_s2}");
    assert!((final_size - size_at_s2).abs() < 1e-4, "mouse Size drag must keep its s2 value: {size_at_s2} -> {final_size}");
    assert!((final_strength - initial_strength).abs() > 0.05, "finger Strength press must run beside Size: {initial_strength} -> {final_strength}");

    let st2 = [strength_r.x + strength_r.width * 0.85, st0[1]];
    let d_t2 = h.touch(2, PointerPhase::Down, st1, 10);
    apply(&mut h, d_t2);
    let m_t2 = h.touch(2, PointerPhase::Move, st2, 10);
    apply(&mut h, m_t2);
    let u_t2 = h.touch(2, PointerPhase::Up, st2, 10);
    apply(&mut h, u_t2);
    h.publish();
    let after_size = h.snap.brush.brush.diameter;
    let after_strength = h.snap.tool_setting(strength_id).expect("strength setting").value;
    assert!((after_strength - final_strength).abs() > 0.05, "fresh Strength press after both lift must move to a new value: {final_strength} -> {after_strength}");
    assert!((after_size - final_size).abs() < 1e-4, "fresh Strength press must leave Size alone: {final_size} -> {after_size}");
}

#[test]
fn second_ring_press_refuses_and_republish_retires_only_refused_press() {
    use layer_ui::{BubbleAction, BubbleGrab, HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    let vp = [1600.0, 1000.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    h.session.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    h.session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleRingSetting { brush: pb, setting: "size".into() } }).unwrap();
    h.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control: ToolbarControl::ColorPicker },
    }.action()).unwrap();
    let hid = h.session.state().workspace.layout.header.zones[HeaderZone::Left.index()].last().unwrap().id;
    for (phase, pos) in [(ContactPhase::Down, [60.0, 20.0]), (ContactPhase::Move, [900.0, 460.0]), (ContactPhase::Up, [900.0, 460.0])] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab: BubbleGrab::Header { id: hid }, phase, position: pos, viewport: h.viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas },
        });
    }
    for (phase, pos) in [(ContactPhase::Down, [120.0, 200.0]), (ContactPhase::Move, [560.0, 460.0]), (ContactPhase::Up, [560.0, 460.0])] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab: BubbleGrab::Variant { variant: layer_ui::ToolVariant::BrushPreset { id: pb } }, phase, position: pos, viewport: h.viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas },
        });
    }
    sync_repro_host(&mut h);
    let b1 = h.snap.bubbles.iter().find(|b| b.view.kind == layer_ui::BubbleKind::Brush).unwrap().view.id;
    let b2 = h.snap.bubbles.iter().find(|b| b.view.kind == layer_ui::BubbleKind::Controls).unwrap().view.id;
    if h.snap.bubbles.iter().find(|b| b.view.id == b1).unwrap().view.rings.is_empty() {
        h.session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: b1, position: [0.0, 0.0] } }).unwrap();
    }
    h.session.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    sync_repro_host(&mut h);
    let ring_pt = |h: &ReproHarness, bid: u32, setting: &str, frac: f32| {
        let pres = h.snap.bubbles.iter().find(|b| b.view.id == bid).unwrap();
        let center = h.snap.bubble_placements.iter().find(|p| p.id == bid).unwrap().center;
        let arc = pres.view.rings.iter().find(|r| r.setting == setting && r.enabled).unwrap().arc;
        let pt = arc.point(frac);
        [center[0] + pt[0], center[1] + pt[1]]
    };
    let apply = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        for a in out.into_ui_actions() { h.dispatch_user(a); }
    };
    let p1_down = ring_pt(&h, b1, "size", 0.35);
    let p1_move = ring_pt(&h, b1, "size", 0.8);
    let p2_down = ring_pt(&h, b2, "size", 0.2);
    let p2_move = ring_pt(&h, b2, "size", 0.8);
    let p3_down = ring_pt(&h, b2, "flow", 0.2);
    let p3_move = ring_pt(&h, b2, "flow", 0.75);
    let before_flow = h.snap.tool_setting("flow").expect("flow").value;

    let d1 = h.touch(1, PointerPhase::Down, p1_down, 10);
    apply(&mut h, d1);
    h.publish();
    let d2 = h.touch(2, PointerPhase::Down, p2_down, 10);
    apply(&mut h, d2);
    h.publish();
    let m2 = h.touch(2, PointerPhase::Move, p2_move, 10);
    apply(&mut h, m2);
    let u2 = h.touch(2, PointerPhase::Up, p2_move, 10);
    apply(&mut h, u2);
    let d3 = h.touch(3, PointerPhase::Down, p3_down, 10);
    apply(&mut h, d3);
    let m3 = h.touch(3, PointerPhase::Move, p3_move, 10);
    apply(&mut h, m3);
    let u3 = h.touch(3, PointerPhase::Up, p3_move, 10);
    apply(&mut h, u3);
    assert!((h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value - before_flow).abs() > 0.1, "disjoint flow ring admitted beside held Size ring");
    let m1 = h.touch(1, PointerPhase::Move, p1_move, 10);
    apply(&mut h, m1);
    let mid_size = h.session.state().brush.diameter;
    let u1 = h.touch(1, PointerPhase::Up, p1_move, 10);
    apply(&mut h, u1);
    h.publish();
    assert!((mid_size - 24.0).abs() > 10.0, "first ring stayed alive across second ring refusal and republish: {mid_size}");
    assert!((h.snap.brush.brush.diameter - mid_size).abs() < 1e-3, "first ring committed after lift");
    assert!(!h.host.has_pointer_capture(), "no lingering capture after both lift");
}

#[test]
fn two_fingers_on_two_unfocused_numbers_open_no_editor_and_take_no_focus() {
    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let readouts: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter_owned().filter_map(|(r, owner, hit)| {
        if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
            return None;
        }
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { bar_track: None, .. }))
        ).then_some(*r)
    }).collect();
    assert!(readouts.len() >= 2, "need at least two unfocused Tool panel numbers, got {}", readouts.len());
    let p1 = ReproHarness::center(readouts[0]);
    let p2 = ReproHarness::center(readouts[1]);
    let focus_before = h.host.focused_a11y_node();
    let kb_before = h.host.ime_keyboard_request();

    let o1 = h.touch(1, PointerPhase::Down, p1, 10);
    let o2 = h.touch(2, PointerPhase::Down, p2, 20);
    let o3 = h.touch(2, PointerPhase::Up, p2, 20);
    let o4 = h.touch(1, PointerPhase::Up, p1, 20);
    assert!(!o1.ime_changed && !o2.ime_changed && !o3.ime_changed && !o4.ime_changed,
        "two fingers on two unfocused numbers must never open an editor");
    assert_eq!(h.host.focused_a11y_node(), focus_before, "two fingers on two unfocused numbers must take no focus");
    assert_eq!(h.host.ime_keyboard_request(), kb_before, "two fingers on two unfocused numbers must request no keyboard");
}

#[test]
fn interrupted_diagonal_move_on_tool_panel_and_color_editor_numbers_never_opens_editor() {
    use layer_ui::ColorSlot;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;

    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let (readout_r, readout_id) = h.host.latest_layout().hits.iter_owned().find_map(|(r, owner, hit)| {
        if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
            return None;
        }
        match h.host.latest_layout().parts.panel(*hit) {
            Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { id, bar_track: None, .. })) => Some((*r, id.clone())),
            _ => None,
        }
    }).expect("unfocused Tool panel number");
    let tool_value = |h: &ReproHarness| -> f32 {
        h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { id, value, .. })) if id == readout_id => Some(value),
            _ => None,
        }).expect("tool number value")
    };
    let val_before = tool_value(&h);
    let p0 = ReproHarness::center(readout_r);
    let diag = [p0[0] + 6.0, p0[1] + 6.0];
    let kb_before = h.host.ime_keyboard_request();

    for a in h.touch(1, PointerPhase::Down, p0, 10).into_ui_actions() { h.dispatch_user(a); }
    for a in h.touch(1, PointerPhase::Move, diag, 10).into_ui_actions() { h.dispatch_user(a); }
    let cancel_out = h.touch(1, PointerPhase::Cancel, diag, 10);
    assert!(!cancel_out.ime_changed, "interrupted (6, 6) move on Tool panel number must not open editor");
    assert_eq!(h.host.ime_keyboard_request(), kb_before, "interrupted (6, 6) move on Tool panel number must not request keyboard");
    for a in cancel_out.into_ui_actions() { h.dispatch_user(a); }
    h.publish();
    assert!((tool_value(&h) - val_before).abs() < 1e-4, "interrupted (6, 6) move on Tool panel number must keep value unchanged");

    let _ = h.touch(2, PointerPhase::Down, p0, 300);
    let tap_out = h.touch(2, PointerPhase::Up, p0, 20);
    assert!(tap_out.ime_changed, "plain tap on Tool panel number must still open editor");
    assert_ne!(h.host.ime_keyboard_request(), kb_before, "plain tap on Tool panel number must request keyboard");

    let mut ch = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    ch.session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = ch.session.state().requests.iter()
        .find(|r| matches!(r.kind, layer_ui::HostRequestKind::ColorSlot { .. }))
        .expect("color slot request").id;
    ch.apply_user([UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request } }]);
    let color_before = ch.session.state().colors.definition();
    let field_r = ch.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        ch.host.latest_layout().parts.with_overlay(*hit, |part| {
            matches!(
                part,
                OverlayPart::Form(FormPart { item: DialogItem::ColorValue(..), target: FormTarget::Field })
            ).then_some(*r)
        }).flatten()
    }).expect("color editor scrub number field");
    let c0 = ReproHarness::center(field_r);
    let c_diag = [c0[0] + 6.0, c0[1] + 6.0];
    let c_kb_before = ch.host.ime_keyboard_request();

    for a in ch.touch(1, PointerPhase::Down, c0, 10).into_ui_actions() { ch.dispatch_user(a); }
    for a in ch.touch(1, PointerPhase::Move, c_diag, 10).into_ui_actions() { ch.dispatch_user(a); }
    let c_cancel = ch.touch(1, PointerPhase::Cancel, c_diag, 10);
    assert!(!c_cancel.ime_changed, "interrupted (6, 6) move on color editor number must not open editor");
    assert_eq!(ch.host.ime_keyboard_request(), c_kb_before, "interrupted (6, 6) move on color editor number must not request keyboard");
    for a in c_cancel.into_ui_actions() { ch.dispatch_user(a); }
    assert_eq!(ch.session.state().colors.definition(), color_before, "interrupted (6, 6) move on color editor number must keep color unchanged");

    let _ = ch.touch(2, PointerPhase::Down, c0, 300);
    let c_tap = ch.touch(2, PointerPhase::Up, c0, 20);
    assert!(c_tap.consumed && ch.host.ime_keyboard_request() != c_kb_before,
        "plain tap on color editor number must still open editor and request keyboard");
}

#[cfg(test)]
fn spawn_ring_bubble_in(h: &mut ReproHarness, at: [f32; 2]) -> u32 {
    use layer_ui::{BubbleAction, BubbleGrab, ToolVariant};
    for (phase, pos) in [
        (ContactPhase::Down, [120.0, 200.0]),
        (ContactPhase::Move, at),
        (ContactPhase::Up, at),
    ] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag {
                grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
                phase,
                position: pos,
                viewport: h.viewport,
                velocity: None,
                drop_under: layer_ui::DropSurface::Canvas,
            },
        });
    }
    sync_repro_host(h);
    let id = h.snap.bubbles.last().expect("spawned brush bubble").view.id;
    if h.snap.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings.is_empty() {
        h.session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id } }).unwrap();
        sync_repro_host(h);
    }
    id
}

#[cfg(test)]
fn assert_fresh_finger_adjusts_ring(h: &mut ReproHarness, bubble_id: u32, touch_id: u64, label: &str) {
    if h.snap.bubbles.iter().find(|b| b.view.id == bubble_id).is_some_and(|b| b.view.rings.is_empty()) {
        h.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Tap { id: bubble_id, position: [0.0, 0.0] } }).unwrap();
    }
    h.now += 500 * MS;
    sync_repro_host(h);
    let pres = h.snap.bubbles.iter().find(|b| b.view.id == bubble_id).expect("live brush bubble");
    assert!(!pres.view.rings.is_empty(), "{label}: bubble must expose rings");
    let center = h.snap.bubble_placements.iter().find(|p| p.id == bubble_id).unwrap().center;
    let arc = pres.view.rings[0].arc;
    let p0 = [center[0] + arc.point(0.25)[0], center[1] + arc.point(0.25)[1]];
    let p1 = [center[0] + arc.point(0.85)[0], center[1] + arc.point(0.85)[1]];
    let d_actions = routing_touch(h, touch_id, PointerPhase::Down, p0);
    let m_actions = routing_touch(h, touch_id, PointerPhase::Move, p1);
    let u_actions = routing_touch(h, touch_id, PointerPhase::Up, p1);
    sync_repro_host(h);
    assert!(
        d_actions.iter().any(|a| matches!(a, UiAction::Bubble { action: layer_ui::BubbleAction::Ring { id, phase: ContactPhase::Down, .. } } if *id == bubble_id))
            && m_actions.iter().any(|a| matches!(a, UiAction::Bubble { action: layer_ui::BubbleAction::Ring { id, phase: ContactPhase::Move, .. } } if *id == bubble_id))
            && u_actions.iter().any(|a| matches!(a, UiAction::Bubble { action: layer_ui::BubbleAction::Ring { id, phase: ContactPhase::Up, .. } } if *id == bubble_id)),
        "{label}: fresh finger on bubble ring failed: down={d_actions:?} move={m_actions:?} up={u_actions:?}"
    );
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "{label}: ring follow-up left held");
}

#[test]
fn pulls_two_header_tools_both_release_orders() {
    use layer_ui::{HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    use layer_ui_kit::components::header::mounted::HeaderPart;

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let bubble_id = spawn_ring_bubble_in(&mut h, [720.0, 480.0]);
        h.session.dispatch(HeaderAction::Add {
            zone: HeaderZone::Left,
            before: None,
            item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
        }.action()).unwrap();
        h.session.dispatch(HeaderAction::Add {
            zone: HeaderZone::Left,
            before: None,
            item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } },
        }.action()).unwrap();
        sync_repro_host(&mut h);
        let fc = header_points(&h, |part| matches!(
            part,
            HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }, .. }
        ))[0];
        let ec = header_points(&h, |part| matches!(
            part,
            HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } }, .. }
        ))[0];
        routing_mouse(&mut h, PointerPhase::Down, fc);
        routing_touch(&mut h, 1, PointerPhase::Down, ec);
        release_both(&mut h, release_mouse_first, fc, ec);
        assert_fresh_finger_adjusts_ring(&mut h, bubble_id, 2, &format!("two_header_tools release_mouse_first={release_mouse_first}"));
    }

    let vp = [1600.0, 1000.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let bubble_id = spawn_ring_bubble_in(&mut h, [720.0, 480.0]);
    h.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left,
        before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
    }.action()).unwrap();
    h.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left,
        before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } },
    }.action()).unwrap();
    sync_repro_host(&mut h);
    let fc = header_points(&h, |part| matches!(
        part,
        HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }, .. }
    ))[0];
    let ec = header_points(&h, |part| matches!(
        part,
        HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } }, .. }
    ))[0];
    let pulled = [520.0, 320.0];
    let bubbles_before = h.snap.bubbles.len();
    routing_mouse(&mut h, PointerPhase::Down, fc);
    routing_mouse(&mut h, PointerPhase::Move, [fc[0], fc[1] + 80.0]);
    routing_mouse(&mut h, PointerPhase::Move, pulled);
    routing_touch(&mut h, 1, PointerPhase::Down, ec);
    let tap_actions = routing_touch(&mut h, 1, PointerPhase::Up, ec);
    assert!(
        tap_actions.iter().any(|a| matches!(a, UiAction::ActivateHeaderItem { .. } | UiAction::Control { .. })),
        "tapping second header tool while first is pulled out must still activate it: {tap_actions:?}"
    );
    routing_mouse(&mut h, PointerPhase::Up, pulled);
    sync_repro_host(&mut h);
    assert_eq!(h.snap.bubbles.len(), bubbles_before + 1, "first pulled header tool must still spawn its bubble");
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "pulled header tool + second tap left held");
    assert_fresh_finger_adjusts_ring(&mut h, bubble_id, 2, "two_header_tools pulled_and_tap");

    let bubbles_before_drag = h.snap.bubbles.len();
    routing_mouse(&mut h, PointerPhase::Down, fc);
    routing_touch(&mut h, 3, PointerPhase::Down, ec);
    routing_mouse(&mut h, PointerPhase::Up, fc);
    routing_touch(&mut h, 3, PointerPhase::Move, [ec[0], ec[1] + 80.0]);
    routing_touch(&mut h, 3, PointerPhase::Move, [620.0, 340.0]);
    routing_touch(&mut h, 3, PointerPhase::Up, [620.0, 340.0]);
    sync_repro_host(&mut h);
    assert_eq!(h.snap.bubbles.len(), bubbles_before_drag + 1, "second header tool must still pull out after first releases");
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "second pulled header tool left held");
    assert_fresh_finger_adjusts_ring(&mut h, bubble_id, 4, "two_header_tools second_pulls_out");
}

#[test]
fn pulls_color_wheel_and_toolbar_tile_pulled_out_both_release_orders() {
    use layer_ui::Panel;

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let bubble_id = spawn_ring_bubble_in(&mut h, [720.0, 480.0]);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);
        let wheel = panel_rect(&h, |panel, part, r| match part {
            PanelPart::ColorWheelStage { wheel, .. } if panel == Panel::Color => Some(wheel.translate(r.x, r.y)),
            _ => None,
        }).expect("Color wheel stage");
        let ([cx, cy], inner) = (ReproHarness::center(wheel), wheel.width.min(wheel.height) * 0.15);
        let (wheel_p0, wheel_p1) = ([cx + inner, cy - inner], [cx - inner, cy + inner]);
        let tc = toolbar_tile_point(&h);
        let t_out = [520.0, 340.0];
        let initial_color = h.session.state().brush.color;

        routing_mouse(&mut h, PointerPhase::Down, wheel_p0);
        routing_mouse(&mut h, PointerPhase::Move, wheel_p1);
        routing_touch(&mut h, 1, PointerPhase::Down, tc);
        routing_touch(&mut h, 1, PointerPhase::Move, [tc[0] + 40.0, tc[1]]);
        routing_touch(&mut h, 1, PointerPhase::Move, t_out);
        release_both(&mut h, release_mouse_first, wheel_p1, t_out);
        assert_ne!(h.session.state().brush.color, initial_color, "release_mouse_first={release_mouse_first}: color unchanged");
        assert_fresh_finger_adjusts_ring(&mut h, bubble_id, 2, &format!("color_and_tile release_mouse_first={release_mouse_first}"));
    }
}

#[test]
fn pulls_tools_panel_reorder_while_header_tool_held_both_release_orders() {
    use layer_ui::{HeaderAction, HeaderItem, HeaderZone, Panel, ToolbarControl};
    use layer_ui_kit::components::header::mounted::HeaderPart;

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let bubble_id = spawn_ring_bubble_in(&mut h, [720.0, 480.0]);
        h.session.dispatch(HeaderAction::Add {
            zone: HeaderZone::Left,
            before: None,
            item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
        }.action()).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Brushes) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes });
        }
        sync_repro_host(&mut h);
        let fc = header_points(&h, |part| matches!(
            part,
            HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }, .. }
        ))[0];
        let chips: Vec<(layer_ui::SetKey, ctk_scene::Rect)> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| {
                if panel != Panel::Brushes { return None; }
                let (_, set) = crate::panels::tool_set::choice_set(panel, &h.snap, part)?;
                Some((set, *r))
            }).flatten()
        }).collect();
        assert!(chips.len() >= 2, "expected at least 2 set chips in Brushes panel, got {}", chips.len());
        let order_before: Vec<layer_ui::SetKey> = h.snap.brush.tool_panels.brush_sets.groups.iter().filter_map(|g| g.set_key()).collect();

        let c0 = ReproHarness::center(chips[0].1);
        let c1_drop = [chips[1].1.x + chips[1].1.width * 0.85, chips[1].1.y + chips[1].1.height * 0.5];

        routing_mouse(&mut h, PointerPhase::Down, fc);
        routing_touch(&mut h, 1, PointerPhase::Down, c0);
        h.now = h.host.next_timer_ns().expect("set chip hold timer").max(h.now + ctk::LONG_PRESS_NS);
        let _ = h.host.tick_timers(h.now);
        routing_touch(&mut h, 1, PointerPhase::Move, [c0[0] + 18.0, c0[1]]);
        routing_touch(&mut h, 1, PointerPhase::Move, c1_drop);
        release_both(&mut h, release_mouse_first, fc, c1_drop);
        let order_after: Vec<layer_ui::SetKey> = h.snap.brush.tool_panels.brush_sets.groups.iter().filter_map(|g| g.set_key()).collect();
        assert_ne!(order_after, order_before, "release_mouse_first={release_mouse_first}: Brushes set chip reorder did not commit ({order_before:?})");
        assert_fresh_finger_adjusts_ring(&mut h, bubble_id, 2, &format!("tools_reorder release_mouse_first={release_mouse_first}"));
    }
}

#[cfg(test)]
#[derive(Debug, Clone)]
enum PairAction {
    Ui(UiAction),
    Proof(layer_ui::proof_panel::ProofAction),
    SelectTab(String),
    ReorderTab(String, Option<String>),
    CloseTab(String),
}

#[cfg(test)]
fn ui_action_sig(act: &UiAction) -> u64 {
    use layer_ui::{BrushSettingsAction as BSA, BubbleAction as BA, ControlInput as CI, CurveEditorAction as CEA, EffectAction as EA};
    use std::mem::discriminant as d;
    match act {
        UiAction::Control { input } => match input {
            CI::Activate { source, action, .. } => ctk::hash_key((1u8, 0u8, source.surface, source.slot, ui_action_sig(action))),
            CI::Tap { source, .. } => ctk::hash_key((1u8, 1u8, source.surface, source.slot)),
            CI::DoubleTap { source, action, .. } => ctk::hash_key((1u8, 2u8, source.surface, source.slot, ui_action_sig(action))),
            CI::DoubleTapReset { source, .. } => ctk::hash_key((1u8, 3u8, source.surface, source.slot)),
            CI::OpenEditor { source, .. } => ctk::hash_key((1u8, 4u8, source.surface, source.slot)),
            CI::Down { source, id, action, .. } => ctk::hash_key((1u8, 5u8, source.surface, source.slot, id.stream, ui_action_sig(action))),
            CI::Move { id, action } => ctk::hash_key((1u8, 6u8, id.stream, ui_action_sig(action))),
            CI::Up { id, action } => ctk::hash_key((1u8, 7u8, id.stream, ui_action_sig(action))),
            CI::Cancel { id } => ctk::hash_key((1u8, 8u8, id.stream)),
            CI::Lost { id } => ctk::hash_key((1u8, 9u8, id.stream)),
        },
        UiAction::ToolSettingContact { id, phase, .. } => ctk::hash_key((2u8, id.as_str(), d(phase))),
        UiAction::SetToolSetting { id, .. } => ctk::hash_key((3u8, id.as_str())),
        UiAction::SetLayerOpacity { id, .. } => ctk::hash_key((3u8, 1u8, *id)),
        UiAction::ColorContact { phase } => ctk::hash_key((4u8, 0u8, d(phase))),
        UiAction::ScopedColorContact { phase, .. } => ctk::hash_key((4u8, 1u8, d(phase))),
        UiAction::Bubble { action } => match action {
            BA::Drag { grab, phase, .. } => ctk::hash_key((5u8, 0u8, format!("{grab:?}"), d(phase))),
            BA::Ring { id, phase, .. } => ctk::hash_key((5u8, 1u8, *id, d(phase))),
            BA::Wheel { id, phase, .. } => ctk::hash_key((5u8, 2u8, *id, d(phase))),
            BA::Beads { id, phase, .. } => ctk::hash_key((5u8, 3u8, *id, d(phase))),
            BA::Tap { id, .. } => ctk::hash_key((5u8, 4u8, *id)),
            BA::Palette { id, step } => ctk::hash_key((5u8, 5u8, *id, *step)),
            BA::Resize { id, .. } => ctk::hash_key((5u8, 6u8, *id)),
            other => ctk::hash_key((5u8, 7u8, d(other))),
        },
        UiAction::BrushSettings { action } => match action {
            BSA::Drag { phase, .. } => ctk::hash_key((6u8, 0u8, d(phase))),
            BSA::ResetSetting { id, .. } => ctk::hash_key((6u8, 1u8, id.as_str())),
            BSA::Section { section } => ctk::hash_key((6u8, 2u8, d(section))),
            BSA::TogglePenInput { input } | BSA::OpenPenInput { input } => ctk::hash_key((6u8, 3u8, d(action), d(input))),
            other => ctk::hash_key((6u8, 4u8, d(other))),
        },
        UiAction::BrushLibrary { action } => ctk::hash_key((6u8, 5u8, d(action))),
        UiAction::DragWorkspace { phase, .. } => ctk::hash_key((7u8, 0u8, d(phase))),
        UiAction::ResizeFloating { phase, .. } => ctk::hash_key((7u8, 1u8, d(phase))),
        UiAction::Navigator { phase, .. } => ctk::hash_key((7u8, 2u8, d(phase))),
        UiAction::Invoke { command } => ctk::hash_key((8u8, d(command))),
        UiAction::ActivateHeaderItem { id } => ctk::hash_key((9u8, *id)),
        UiAction::ActivateTile { panel, tile } => ctk::hash_key((10u8, *panel, *tile)),
        UiAction::Customize { action } => ctk::hash_key((11u8, d(action))),
        UiAction::Layer { action } => match action {
            LayerAction::Visibility { id, .. } => ctk::hash_key((12u8, 0u8, *id)),
            other => ctk::hash_key((12u8, 1u8, d(other))),
        },
        UiAction::LayerEdit { target, action } => ctk::hash_key((12u8, 2u8, format!("{target:?}"), ui_action_sig(action))),
        UiAction::Phone { action } => ctk::hash_key((13u8, d(action))),
        UiAction::Effect { action } => match action {
            EA::Number { layer, key, operation, .. } => ctk::hash_key((14u8, 0u8, *layer, key.as_str(), d(operation))),
            EA::Set { layer, key, .. } => ctk::hash_key((14u8, 1u8, *layer, key.as_str())),
            other => ctk::hash_key((14u8, 2u8, d(other))),
        },
        UiAction::CurveEditor { target, action } => match action {
            CEA::Contact { phase, .. } => ctk::hash_key((15u8, 0u8, format!("{target:?}"), d(phase))),
            other => ctk::hash_key((15u8, 1u8, format!("{target:?}"), d(other))),
        },
        UiAction::ColorEditor { action } => ctk::hash_key((16u8, d(action))),
        UiAction::NewDrawing { action, .. } => ctk::hash_key((17u8, d(action))),
        other => ctk::hash_key((0u8, d(other))),
    }
}

#[cfg(test)]
fn action_sig(act: &PairAction) -> u64 {
    use layer_ui::proof_panel::ProofAction as PA;
    use std::mem::discriminant as d;
    match act {
        PairAction::Ui(ui) => ui_action_sig(ui),
        PairAction::Proof(proof) => match proof {
            PA::Dial { phase, .. } => ctk::hash_key((20u8, 0u8, d(phase))),
            PA::Rendition { phase, .. } => ctk::hash_key((20u8, 1u8, d(phase))),
            PA::Number { key, phase, .. } => ctk::hash_key((20u8, 2u8, key.as_str(), phase.map(|p| d(&p)))),
            PA::Control { part, phase, .. } => ctk::hash_key((20u8, 3u8, *part, phase.map(|p| d(&p)))),
            other => ctk::hash_key((20u8, 4u8, d(other))),
        },
        PairAction::SelectTab(id) => ctk::hash_key((21u8, 0u8, id.as_str())),
        PairAction::ReorderTab(id, before) => ctk::hash_key((21u8, 1u8, id.as_str(), before.as_deref())),
        PairAction::CloseTab(id) => ctk::hash_key((21u8, 2u8, id.as_str())),
    }
}

#[cfg(test)]
fn collect_sigs(actions: &[PairAction]) -> Vec<u64> {
    let mut sigs: Vec<u64> = actions.iter().map(action_sig).collect();
    sigs.sort_unstable();
    sigs
}

#[cfg(test)]
fn subtract_exact_once(actual: &[u64], required: &[u64]) -> Option<Vec<u64>> {
    let mut rem = actual.to_vec();
    for &sig in required {
        let pos = rem.iter().position(|&x| x == sig)?;
        rem.remove(pos);
    }
    Some(rem)
}

#[cfg(test)]
fn down_contact_ids_in(actions: &[PairAction]) -> Vec<ContactId> {
    use layer_ui::ControlInput as CI;
    actions.iter().filter_map(|act| match act {
        PairAction::Ui(UiAction::Control { input: CI::Down { id, .. } }) => Some(*id),
        _ => None,
    }).collect()
}

#[cfg(test)]
fn contact_ids_in(actions: &[PairAction]) -> Vec<ContactId> {
    use layer_ui::ControlInput as CI;
    actions.iter().filter_map(|act| match act {
        PairAction::Ui(UiAction::Control {
            input: CI::Down { id, .. } | CI::Move { id, .. } | CI::Up { id, .. } | CI::Cancel { id },
        }) => Some(*id),
        _ => None,
    }).collect()
}

#[cfg(test)]
struct BesideSample {
    down: [f32; 2],
    end: [f32; 2],
    captures: bool,
    down_move_sigs: Vec<u64>,
    up_sigs: Vec<u64>,
    cancel_sigs: Vec<u64>,
}

#[cfg(test)]
struct MountedPartSample {
    kind_key: u64,
    label: String,
    hit: ctk::LocalHit,
    rect: ctk_scene::Rect,
    pos: [f32; 2],
    move_mid: [f32; 2],
    move_end: [f32; 2],
    hold_to_lift: bool,
    touch_accepts: bool,
    mouse_captures: bool,
    touch_captures: bool,
    mouse_holds: bool,
    moves_sheet: bool,
    disappears_in_closed: bool,
    mouse_opens_popup: bool,
    touch_opens_popup: bool,
    mouse_move_sigs: Vec<u64>,
    mouse_up_sigs: Vec<u64>,
    mouse_cancel_sigs: Vec<u64>,
    mouse_blur_sigs: Vec<u64>,
    touch_down_sigs: Vec<u64>,
    touch_move_sigs: Vec<u64>,
    touch_up_sigs: Vec<u64>,
    touch_cancel_sigs: Vec<u64>,
    touch_blur_sigs: Vec<u64>,
    beside: Option<BesideSample>,
}

fn make_acked_snapshot(base: &Arc<UiSnapshot>) -> Arc<UiSnapshot> {
    let mut acked = (**base).clone();
    acked.acked_action_seq = u64::MAX;
    Arc::new(acked)
}

fn ack_if_needed(host: &mut WorkspaceHost, now: u64, acked: &Arc<UiSnapshot>, base: &Arc<UiSnapshot>) {
    if host.has_active_drag() {
        host.update_snapshot(acked.clone(), now);
        host.update_snapshot(base.clone(), now);
    }
}

fn dismiss_pair_ephemera(host: &mut WorkspaceHost, now: &mut u64) {
    if host.active_menu_popup().is_some() {
        host.close_menu_popup();
    }
    if host.text_input_active() || host.ime_keyboard_request().is_some() || host.has_mounted_transient() {
        *now += 10 * MS;
        let _ = host.key_event(
            &ctk::KeyPress {
                keysym: ctk::text_edit::KEYSYM_ESCAPE,
                utf8: String::new(),
                modifiers: ctk::KeyModifiers::default(),
            },
            *now,
        );
    }
    host.reset_scroll_offsets();
}

fn part_kind(
    parts: &crate::targets::ScenePartTables,
    owner: crate::hit::ComponentKey,
    hit: ctk::LocalHit,
) -> Option<(u64, String)> {
    use crate::{
        brush_settings::BrushItem,
        calibration::CalibrationItem,
        dialogs::DialogItem,
        header::HeaderPart,
        hit::ComponentKey,
        overlays::OverlayPart,
        panels::{PanelPart as PP, SliderSurface},
        SliderId,
    };
    use layer_ui::{LayerAction, Panel};
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    use std::mem::discriminant as disc;

    let short = |dbg: String| dbg.split(['(', '{', ' ']).next().unwrap_or(&dbg).to_owned();
    if let Some(res) = parts.with_header(hit, |h| match h {
        HeaderPart::Item { item: layer_ui::HeaderItem::Tool { control }, .. }
            if layer_ui::BubbleSource::for_control(*control).is_some() =>
        {
            (ctk::hash_key((0u8, 1u8)), "Header::ToolPull".to_owned())
        }
        HeaderPart::Item { .. } => (ctk::hash_key((0u8, 2u8)), "Header::ItemButton".to_owned()),
        _ => (ctk::hash_key((0u8, 0u8, disc(h))), format!("Header::{}", short(format!("{h:?}")))),
    }) {
        return Some(res);
    }
    if let Some(p) = parts.phone(hit) {
        return Some((ctk::hash_key((1u8, disc(&p))), format!("Phone::{}", short(format!("{p:?}")))));
    }
    if let Some(p) = parts.phone_menu(hit) {
        return Some((ctk::hash_key((2u8, disc(&p))), format!("PhoneMenu::{}", short(format!("{p:?}")))));
    }
    if let Some(w) = parts.workspace(hit) {
        return Some((ctk::hash_key((3u8, disc(&w))), format!("Workspace::{}", short(format!("{w:?}")))));
    }
    if let Some(b) = parts.bubble(hit) {
        return Some((ctk::hash_key((4u8, disc(&b))), format!("Bubble::{}", short(format!("{b:?}")))));
    }
    if let Some(res) = parts.with_overlay(hit, |o| match o {
        OverlayPart::Form(FormPart { item, target }) => {
            let family = match item {
                DialogItem::Brush(_) => "Brush",
                DialogItem::Calibration(_) => "Cal",
                DialogItem::ToolPreview => "ToolPreview",
                _ => "Dialog",
            };
            let role = match (item, target) {
                (DialogItem::Brush(BrushItem::Grip) | DialogItem::Calibration(CalibrationItem::Grip), _) => "Grip",
                (DialogItem::Brush(BrushItem::Menu), _) => "Menu",
                (DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Brush(_))), FormTarget::Activate) => "LibraryRow",
                (DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Set(_))), FormTarget::Activate) => "LibrarySet",
                (DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Heading(_))), FormTarget::Activate) => "LibraryHeading",
                (DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Rename)), FormTarget::Field) => "LibraryRename",
                (DialogItem::Brush(BrushItem::Name), FormTarget::Field) => "NameField",
                (_, FormTarget::Surface) => "FormSurface",
                (_, FormTarget::Slider) => "FormSlider",
                (_, FormTarget::Readout) => "FormReadout",
                (_, FormTarget::Label) => "FormLabel",
                (DialogItem::ColorValue(..) | DialogItem::ColorIntensity, FormTarget::Field) => "FormScrubField",
                (_, FormTarget::Field) => "FormField",
                (_, FormTarget::Grip(_)) => "FormReorderGrip",
                (_, FormTarget::Card(_) | FormTarget::CardGrip(_)) => "FormCardDrag",
                _ => "FormButton",
            };
            (ctk::hash_key((5u8, 1u8, family, role)), format!("{family}::{role}"))
        }
        _ => (ctk::hash_key((5u8, 0u8, disc(o))), format!("Overlay::{}", short(format!("{o:?}")))),
    }) {
        return Some(res);
    }
    if let Some(g) = parts.gallery(hit) {
        return Some((ctk::hash_key((6u8, disc(&g))), format!("Gallery::{}", short(format!("{g:?}")))));
    }
    parts.with_panel(hit, |panel, p| {
        let bar = matches!(owner, ComponentKey::Panel(slot, _) if slot.is_settings_bar());
        let prefix = if bar { "Bar" } else { "Panel" };
        match p {
            PP::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_), .. } => {
                (ctk::hash_key((7u8, 1u8)), "Panel::Toolbar::BrushSlider".to_owned())
            }
            PP::Slider { surface: SliderSurface::Bar, .. } => {
                (ctk::hash_key((7u8, 2u8, bar, panel)), format!("{prefix}::{panel:?}::BarSlider"))
            }
            PP::Slider { .. } => {
                (ctk::hash_key((7u8, 3u8, bar, panel)), format!("{prefix}::{panel:?}::Slider"))
            }
            PP::NumericReadout { .. } => {
                (ctk::hash_key((7u8, 4u8, bar, panel)), format!("{prefix}::{panel:?}::NumericReadout"))
            }
            PP::NumericLabel { .. } => {
                (ctk::hash_key((7u8, 5u8, bar, panel)), format!("{prefix}::{panel:?}::NumericLabel"))
            }
            PP::NumericDial { .. } => {
                (ctk::hash_key((7u8, 6u8, bar, panel)), format!("{prefix}::{panel:?}::NumericDial"))
            }
            PP::NumericRange { .. } => {
                (ctk::hash_key((7u8, 7u8, bar, panel)), format!("{prefix}::{panel:?}::NumericRange"))
            }
            PP::Scrollbar { .. } => {
                (ctk::hash_key((7u8, 8u8, bar, panel)), format!("{prefix}::{panel:?}::Scrollbar"))
            }
            PP::ScrollArea { .. } => {
                (ctk::hash_key((7u8, 9u8, bar, panel)), format!("{prefix}::{panel:?}::ScrollArea"))
            }
            PP::Action { .. } | PP::CircleAction { .. }
                if panel == Panel::Color && crate::panels::color::ColorPanel::editable_slot(p).is_some() =>
            {
                (ctk::hash_key((7u8, 10u8)), "Panel::Color::EditableSlot".to_owned())
            }
            PP::Action { action, .. }
                if panel == Panel::Layers
                    && matches!(action.unscoped(), UiAction::Layer { action: LayerAction::Visibility { id: 1.., .. } }) =>
            {
                (ctk::hash_key((7u8, 11u8)), "Panel::Layers::EyeSweep".to_owned())
            }
            PP::LocalButton { key } if *key == crate::panels::tool_settings::SETTINGS_BAR_MORE_KEY => {
                (ctk::hash_key((7u8, 12u8)), "Bar::SettingsMore".to_owned())
            }
            PP::Action { .. } | PP::CircleAction { .. } | PP::LocalButton { .. } => {
                (ctk::hash_key((7u8, 13u8, bar)), format!("{prefix}::Button"))
            }
            PP::Menu { .. } => (ctk::hash_key((7u8, 14u8, bar)), format!("{prefix}::Menu")),
            PP::SplitAction { .. } => (ctk::hash_key((7u8, 15u8, bar)), format!("{prefix}::SplitAction")),
            PP::TileGrip { .. } => (ctk::hash_key((7u8, 16u8)), "Panel::TileGrip".to_owned()),
            PP::ToolbarTile { .. } => (ctk::hash_key((7u8, 17u8)), "Panel::ToolbarTile".to_owned()),
            PP::Local { key } if *key == crate::panels::tool_settings::SETTINGS_BAR_SURFACE_KEY => {
                (ctk::hash_key((7u8, 18u8)), "Bar::SettingsSurface".to_owned())
            }
            PP::Local { key } if *key == crate::panels::toolbar::BRUSH_PREVIEW_KEY => {
                (ctk::hash_key((7u8, 19u8)), "Panel::Toolbar::BrushPreview".to_owned())
            }
            PP::Local { key } if *key == crate::panels::tool_settings::BAR_EDITOR_SHEET_GRIP_KEY => {
                (ctk::hash_key((7u8, 20u8)), "Bar::EditorSheetGrip".to_owned())
            }
            PP::ToolChoice { grab, .. }
                if layer_ui_kit::components::row_drag::choice_pickup(*grab) == ctk::Pickup::Hold =>
            {
                (ctk::hash_key((7u8, 22u8, bar, panel)), format!("{prefix}::{panel:?}::ToolChoiceSet"))
            }
            PP::Local { key } => {
                (ctk::hash_key((7u8, 21u8, bar, panel, *key)), format!("{prefix}::{panel:?}::Local({key:#x})"))
            }
            _ => (
                ctk::hash_key((7u8, 0u8, bar, panel, disc(p))),
                format!("{prefix}::{panel:?}::{}", short(format!("{p:?}"))),
            ),
        }
    })
}

#[cfg(test)]
fn expand_phone_brush_sheet(host: &mut WorkspaceHost, now: &mut u64, vp: [f32; 2]) {
    let grip = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.form_part(*hit).is_some_and(|form| {
            form.item == crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Grip)
        }).then_some(*r)
    });
    if let Some(r) = grip {
        let ig = ReproHarness::center(r);
        for (phase, pos) in [
            (PointerPhase::Down, ig),
            (PointerPhase::Move, [ig[0], 60.0]),
            (PointerPhase::Up, [ig[0], 60.0]),
        ] {
            *now += 10 * MS;
            let ev = PointerEvent::from_source(PointerSource::Touch { id: 99 }, phase, pos, vp, *now).with_device_ns(*now);
            let _ = host.dispatch_pointer(ev);
        }
        *now += 10 * MS;
        let _ = host.build_scene(vp, 1.0, Some(false), *now);
    }
}

fn pair_test_host(platform: Platform, snap: &Arc<UiSnapshot>, vp: [f32; 2], expand_sheet: bool) -> (WorkspaceHost, u64) {
    let mut host = WorkspaceHost::with_platform(platform);
    host.set_reduced_motion(true);
    host.set_proof_texture_ready();
    let chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    host.set_window_chrome(chrome);
    host.update_snapshot(snap.clone(), 0);
    let mut now = MS;
    let _ = host.build_scene(vp, 1.0, Some(false), now);
    if expand_sheet {
        expand_phone_brush_sheet(&mut host, &mut now, vp);
    }
    if host.text_input_active() {
        let _ = host.blur_focus(now);
    }
    (host, now)
}

#[cfg(test)]
fn extract_pair_actions(out: &crate::UiEventOutcome) -> Vec<PairAction> {
    out.ops
        .iter()
        .filter_map(|op| match op {
            crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. })
                if !matches!(action, UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }) =>
            {
                Some(PairAction::Ui(action.clone()))
            }
            crate::AppOutputOp::Action(crate::SessionCommand::Proof(action)) => Some(PairAction::Proof(action.clone())),
            crate::AppOutputOp::Action(crate::SessionCommand::SelectDrawingTab(id)) => Some(PairAction::SelectTab(id.clone())),
            crate::AppOutputOp::Action(crate::SessionCommand::ReorderDrawingTab { id, before_id }) => {
                Some(PairAction::ReorderTab(id.clone(), before_id.clone()))
            }
            crate::AppOutputOp::Action(crate::SessionCommand::CloseDrawingTab(id)) => Some(PairAction::CloseTab(id.clone())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
fn pair_send(
    host: &mut WorkspaceHost,
    now: &mut u64,
    vp: [f32; 2],
    source: PointerSource,
    phase: PointerPhase,
    pos: [f32; 2],
) -> (crate::UiEventOutcome, Vec<PairAction>) {
    *now += 10 * MS;
    let ev = PointerEvent::from_source(source, phase, pos, vp, *now).with_device_ns(*now);
    let out = host.dispatch_pointer(ev);
    let actions = extract_pair_actions(&out);
    (out, actions)
}

#[cfg(test)]
fn pair_tick_hold(host: &mut WorkspaceHost, now: &mut u64) -> Vec<PairAction> {
    let limit = *now + 700 * MS;
    let mut actions = Vec::new();
    for _ in 0..4 {
        let Some(due) = host.next_timer_ns().filter(|&d| d <= limit) else { break };
        *now = due.max(*now + MS);
        actions.extend(extract_pair_actions(&host.tick_timers(*now)));
    }
    actions
}

fn mounted_kind_set(
    platform: Platform,
    snap: &Arc<UiSnapshot>,
    vp: [f32; 2],
    expand_sheet: bool,
) -> std::collections::HashSet<u64> {
    let (host, _) = pair_test_host(platform, snap, vp, expand_sheet);
    let layout = host.latest_layout();
    layout
        .hits
        .iter_owned()
        .filter_map(|(&rect, &owner, &hit)| {
            let (key, _) = part_kind(&layout.parts, owner, hit)?;
            uncovered_point_for_hit(layout, rect, hit, vp)?;
            Some(key)
        })
        .collect()
}

#[cfg(test)]
fn uncovered_point_for_hit(
    layout: &crate::host::LayoutTree,
    rect: ctk_scene::Rect,
    hit: ctk::LocalHit,
    vp: [f32; 2],
) -> Option<[f32; 2]> {
    let x0 = rect.x.max(1.0);
    let y0 = rect.y.max(1.0);
    let x1 = rect.max_x().min(vp[0] - 1.0);
    let y1 = rect.max_y().min(vp[1] - 1.0);
    if x1 <= x0 + 1.0 || y1 <= y0 + 1.0 {
        return None;
    }
    let test_pt = |p: [f32; 2]| {
        layout.hits.routed_hit_scrolled(p, &[]).is_some_and(|(routed, _)| routed.target == hit)
    };
    if let Some(size) = layout.parts.with_panel(hit, |_, p| match p {
        PanelPart::ProofDial { size, .. } => Some(*size),
        _ => None,
    }).flatten()
        && let Some(geom) = layer_ui::parameter_pad::ParameterDialGeometry::new(size)
    {
        let arc = geom.arcs[0].point(0.5);
        let p = [rect.x + arc[0], rect.y + arc[1]];
        if test_pt(p) {
            return Some(p);
        }
    }
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    if test_pt([cx, cy]) {
        return Some([cx, cy]);
    }
    let xs = [x0 + 2.0, x0 + (x1 - x0) * 0.25, cx, x0 + (x1 - x0) * 0.75, x1 - 2.0];
    let ys = [y0 + 2.0, y0 + (y1 - y0) * 0.25, cy, y0 + (y1 - y0) * 0.75, y1 - 2.0];
    for &y in &ys {
        for &x in &xs {
            if x >= x0 && x <= x1 && y >= y0 && y <= y1 && test_pt([x, y]) {
                return Some([x, y]);
            }
        }
    }
    None
}

#[cfg(test)]
fn drag_waypoints(rect: ctk_scene::Rect, pos: [f32; 2], vp: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    let sx = if pos[0] < vp[0] * 0.5 { 1.0 } else { -1.0 };
    let sy = if pos[1] < vp[1] * 0.5 { 1.0 } else { -1.0 };
    let (dx, dy) = if rect.width >= rect.height * 1.5 {
        (sx * 36.0, sy * 20.0)
    } else if rect.height >= rect.width * 1.5 {
        (sx * 20.0, sy * 36.0)
    } else {
        (sx * 32.0, sy * 32.0)
    };
    let clamp = |p: [f32; 2]| [p[0].clamp(2.0, vp[0] - 2.0), p[1].clamp(2.0, vp[1] - 2.0)];
    (clamp([pos[0] + dx * 0.5, pos[1] + dy * 0.5]), clamp([pos[0] + dx, pos[1] + dy]))
}

#[cfg(test)]
fn discover_mounted_part_kinds(
    platform: Platform,
    snap: &Arc<UiSnapshot>,
    closed_snap: &Arc<UiSnapshot>,
    vp: [f32; 2],
    expand_sheet: bool,
) -> Vec<MountedPartSample> {
    let (base_host, _) = pair_test_host(platform, snap, vp, expand_sheet);
    let layout = base_host.latest_layout().clone();
    let acked_snap = make_acked_snapshot(snap);
    let (closed_host, _) = pair_test_host(platform, closed_snap, vp, false);
    let closed_layout = closed_host.latest_layout().clone();
    let mut seen = std::collections::HashSet::new();
    let mut samples = Vec::new();
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let touch = PointerSource::Touch { id: 1 };
    let (mut probe_host, mut probe_now) = pair_test_host(platform, snap, vp, expand_sheet);

    let reset_probe = |h: &mut WorkspaceHost, n: &mut u64, force: bool| {
        ack_if_needed(h, *n, &acked_snap, snap);
        dismiss_pair_ephemera(h, n);
        if force
            || h.text_input_active()
            || h.ime_keyboard_request().is_some()
            || h.has_pointer_capture()
            || h.has_active_drag()
            || h.has_mounted_transient()
            || h.has_open_swipe()
        {
            (*h, *n) = pair_test_host(platform, snap, vp, expand_sheet);
        } else {
            *n += 5_000 * MS;
        }
    };

    let probe_solo = |h: &mut WorkspaceHost, n: &mut u64, source: PointerSource, pos: [f32; 2], mid: [f32; 2], end: [f32; 2], hold: bool, force_reset: bool| {
        let (d_out, mut d_acts) = pair_send(h, n, vp, source, PointerPhase::Down, pos);
        let accepts = d_out.consumed || h.has_pointer_capture() || h.has_active_drag();
        if hold {
            d_acts.extend(pair_tick_hold(h, n));
        }
        let (_, mut m_acts) = pair_send(h, n, vp, source, PointerPhase::Move, mid);
        m_acts.extend(pair_send(h, n, vp, source, PointerPhase::Move, end).1);
        let holds = h.has_pointer_capture() || h.has_active_drag();
        let captures = if source.is_touch() { h.has_touch_capture() } else { h.has_mouse_capture() };
        let popup_mid = h.active_menu_popup().is_some();
        let (_, u_acts) = pair_send(h, n, vp, source, PointerPhase::Up, end);
        let opens_popup = popup_mid || h.active_menu_popup().is_some();
        let blur_acts = if h.text_input_active() {
            *n += 10 * MS;
            extract_pair_actions(&h.blur_focus(*n))
        } else {
            Vec::new()
        };
        reset_probe(h, n, force_reset);
        (accepts, holds, captures, opens_popup, d_acts, m_acts, u_acts, blur_acts)
    };

    for &(&rect, &owner, &hit) in layout.hits.iter_owned().collect::<Vec<_>>().iter().rev() {
        let Some((kind_key, label)) = part_kind(&layout.parts, owner, hit) else { continue };
        if seen.contains(&kind_key) {
            continue;
        }
        if layout.parts.with_panel(hit, |_, p| match p {
            PanelPart::LayerRow { id, .. } => {
                !snap.document.layers.iter().any(|l| l.id == *id && l.can_drag(layer_ui::PointerKind::Mouse, false, true))
            }
            _ => false,
        }).unwrap_or(false) {
            continue;
        }
        if let Some(layer_ui_kit::components::form::FormPart {
            item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::Set(set))),
            ..
        }) = layout.parts.form_part(hit)
            && !snap.brush_settings.as_deref().and_then(|v| v.library.as_deref()).is_some_and(|lib| lib.sets.iter().any(|r| r.key == set && r.movable))
        {
            continue;
        }
        let Some(pos) = uncovered_point_for_hit(&layout, rect, hit, vp) else { continue };
        let moves_sheet = platform == Platform::Android && label.ends_with("Grip");
        let (mut move_mid, mut move_end) = if moves_sheet {
            let end_y = (vp[1] - 4.0).max(pos[1] + 40.0).min(vp[1] - 2.0);
            ([pos[0], (pos[1] + end_y) * 0.5], [pos[0], end_y])
        } else if expand_sheet && label == "Overlay::DialogBody" {
            ([pos[0], (pos[1] - 5.0).max(2.0)], [pos[0], (pos[1] - 10.0).max(2.0)])
        } else if label == "Brush::LibraryRow" {
            let sx = if pos[0] < vp[0] * 0.5 { -1.0 } else { 1.0 };
            (
                [(pos[0] + sx * 300.0).clamp(16.0, vp[0] - 16.0), pos[1]],
                [(pos[0] + sx * 360.0).clamp(16.0, vp[0] - 16.0), pos[1]],
            )
        } else if label == "Panel::Brushes::ToolChoice" {
            let sx = if pos[0] < vp[0] * 0.5 { 1.0 } else { -1.0 };
            (
                [(pos[0] + sx * 300.0).clamp(16.0, vp[0] - 16.0), pos[1]],
                [(pos[0] + sx * 360.0).clamp(16.0, vp[0] - 16.0), pos[1]],
            )
        } else if label == "Panel::Layers::LayerRow" {
            let other_y = layout.hits.iter_owned().find_map(|(&r, _, &h)| {
                (h != hit && matches!(layout.parts.panel(h), Some((_, PanelPart::LayerRow { .. }))))
                    .then_some(r.y + r.height * 0.5)
            });
            let end_y = other_y.unwrap_or_else(|| {
                let sy = if pos[1] < vp[1] * 0.5 { 1.0 } else { -1.0 };
                (pos[1] + sy * 64.0).clamp(2.0, vp[1] - 2.0)
            });
            let dir = (end_y - pos[1]).signum();
            ([pos[0], end_y], [pos[0], (end_y + dir * 4.0).clamp(2.0, vp[1] - 2.0)])
        } else if label == "Brush::LibraryHeading" {
            let sy = if pos[1] < vp[1] * 0.5 { 1.0 } else { -1.0 };
            (
                [pos[0], (pos[1] + sy * 32.0).clamp(2.0, vp[1] - 2.0)],
                [pos[0], (pos[1] + sy * 64.0).clamp(2.0, vp[1] - 2.0)],
            )
        } else if label == "Brush::LibrarySet" {
            let sy = if pos[1] < vp[1] * 0.5 { 1.0 } else { -1.0 };
            (
                [(pos[0] - 32.0).clamp(2.0, vp[0] - 2.0), (pos[1] + sy * 16.0).clamp(2.0, vp[1] - 2.0)],
                [(pos[0] - 64.0).clamp(2.0, vp[0] - 2.0), (pos[1] + sy * 32.0).clamp(2.0, vp[1] - 2.0)],
            )
        } else if label == "Panel::Brushes::Splitter" {
            let (sy, step) = layout.parts.with_panel(hit, |_, p| match p {
                PanelPart::Splitter { splitter, .. } => {
                    let dir = if splitter.value > splitter.range[0] { -1.0 } else { 1.0 };
                    Some((dir * splitter.pitch.signum(), splitter.pitch.abs().max(20.0)))
                }
                _ => None,
            }).flatten().unwrap_or((if pos[1] < vp[1] * 0.5 { 1.0 } else { -1.0 }, 24.0));
            (
                [pos[0], (pos[1] + sy * step * 1.5).clamp(2.0, vp[1] - 2.0)],
                [pos[0], (pos[1] + sy * step * 2.5).clamp(2.0, vp[1] - 2.0)],
            )
        } else if label == "Panel::Brushes::ToolChoiceSet" {
            let mut min_x = rect.x;
            let mut max_x = rect.max_x();
            for (&r, &o, _) in layout.hits.iter_owned() {
                if o == owner {
                    min_x = min_x.min(r.x);
                    max_x = max_x.max(r.max_x());
                }
            }
            let sx = if pos[0] > (min_x + max_x) * 0.5 { -1.0 } else { 1.0 };
            let clamp_x = |x: f32| x.clamp(min_x + 8.0, (max_x - 8.0).max(min_x + 8.0));
            ([clamp_x(pos[0] + sx * 40.0), pos[1]], [clamp_x(pos[0] + sx * 80.0), pos[1]])
        } else {
            drag_waypoints(rect, pos, vp)
        };
        let hold_to_lift = matches!(label.as_str(), "Phone::Tile" | "Panel::ToolbarTile" | "Workspace::CollapsedColumnIcon" | "Panel::Brushes::ToolChoiceSet");

        let (mut mouse_accepts, mut mouse_holds, mut mouse_captures, mut mouse_opens_popup, _, mut m_move, mut m_up, mut m_blur) =
            probe_solo(&mut probe_host, &mut probe_now, mouse, pos, move_mid, move_end, hold_to_lift, moves_sheet);
        let (mut touch_accepts, mut touch_holds, mut touch_captures, mut touch_opens_popup, mut t_down, mut t_move, mut t_up, mut t_blur) =
            probe_solo(&mut probe_host, &mut probe_now, touch, pos, move_mid, move_end, hold_to_lift, moves_sheet);

        if !hold_to_lift && m_move.is_empty() && m_up.is_empty() && t_move.is_empty() && t_up.is_empty() && !mouse_opens_popup && !touch_opens_popup {
            let (ca, ch, mc, cp, _, cm, cu, mb) = probe_solo(&mut probe_host, &mut probe_now, mouse, pos, pos, pos, false, moves_sheet);
            let (ta, th, tc, tp, td, tm, tu, tb) = probe_solo(&mut probe_host, &mut probe_now, touch, pos, pos, pos, false, moves_sheet);
            if !cu.is_empty() || !tu.is_empty() {
                (move_mid, move_end) = (pos, pos);
                (mouse_accepts, mouse_holds, mouse_captures, mouse_opens_popup, m_move, m_up, m_blur) = (ca, ch, mc, cp, cm, cu, mb);
                (touch_accepts, touch_holds, touch_captures, touch_opens_popup, t_down, t_move, t_up, t_blur) = (ta, th, tc, tp, td, tm, tu, tb);
            }
        }

        if !mouse_accepts && !touch_accepts {
            continue;
        }
        seen.insert(kind_key);

        let mut mouse_cancel_sigs = Vec::new();
        if mouse_holds {
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, mouse, PointerPhase::Down, pos);
            if hold_to_lift {
                let _ = pair_tick_hold(&mut probe_host, &mut probe_now);
            }
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, mouse, PointerPhase::Move, move_mid);
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, mouse, PointerPhase::Move, move_end);
            probe_now += 10 * MS;
            let cancel_acts = extract_pair_actions(&probe_host.cancel_active_captures(probe_now));
            mouse_cancel_sigs = collect_sigs(&cancel_acts);
            reset_probe(&mut probe_host, &mut probe_now, moves_sheet);
        }

        let mut touch_cancel_sigs = Vec::new();
        if touch_holds {
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Down, pos);
            if hold_to_lift {
                let _ = pair_tick_hold(&mut probe_host, &mut probe_now);
            }
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, move_mid);
            let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, move_end);
            probe_now += 10 * MS;
            let cancel_acts = extract_pair_actions(&probe_host.cancel_active_captures(probe_now));
            touch_cancel_sigs = collect_sigs(&cancel_acts);
            reset_probe(&mut probe_host, &mut probe_now, moves_sheet);
        }

        let disappears_in_closed = closed_layout
            .hits
            .routed_hit_scrolled(pos, &[])
            .and_then(|(routed, _)| part_kind(&closed_layout.parts, routed.owner, routed.target))
            .is_none_or(|(closed_key, _)| closed_key != kind_key);
        let mouse_move_sigs = collect_sigs(&m_move);
        let mouse_up_sigs = collect_sigs(&m_up);
        let mouse_blur_sigs = collect_sigs(&m_blur);
        let touch_down_sigs = collect_sigs(&t_down);
        let touch_move_sigs = collect_sigs(&t_move);
        let touch_up_sigs = collect_sigs(&t_up);
        let touch_blur_sigs = collect_sigs(&t_blur);
        let moves_sheet = moves_sheet || m_up.iter().chain(&t_up).any(|a| {
            matches!(a, PairAction::Ui(UiAction::Phone { action: layer_ui::PhoneAction::DismissSheet { .. } }))
        });

        let beside = [
            [rect.max_x() + 6.0, pos[1]],
            [pos[0], rect.y - 6.0],
            [pos[0], rect.max_y() + 6.0],
            [rect.x - 6.0, pos[1]],
        ]
        .into_iter()
        .find_map(|p| {
            if p[0] <= 2.0 || p[0] >= vp[0] - 2.0 || p[1] <= 2.0 || p[1] >= vp[1] - 2.0 {
                return None;
            }
            let (routed, _) = layout.hits.routed_hit_scrolled(p, &[])?;
            if routed.target == hit || (label.ends_with("Scrollbar") && routed.owner == owner) {
                return None;
            }
            let dir = [pos[0] - p[0], pos[1] - p[1]];
            let len = dir[0].hypot(dir[1]).max(1.0);
            let drag_to = [
                (p[0] + dir[0] / len * 28.0).clamp(2.0, vp[0] - 2.0),
                (p[1] + dir[1] / len * 28.0).clamp(2.0, vp[1] - 2.0),
            ];
            let mid = [(p[0] + drag_to[0]) * 0.5, (p[1] + drag_to[1]) * 0.5];
            let (_, mut n_dm) = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Down, p);
            n_dm.extend(pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, mid).1);
            n_dm.extend(pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, drag_to).1);
            let n_holds = probe_host.has_pointer_capture() || probe_host.has_active_drag();
            let n_captures = probe_host.has_touch_capture();
            let (_, n_up) = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Up, drag_to);
            reset_probe(&mut probe_host, &mut probe_now, moves_sheet);
            let mut n_cancel = Vec::new();
            if n_holds {
                let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Down, p);
                let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, mid);
                let _ = pair_send(&mut probe_host, &mut probe_now, vp, touch, PointerPhase::Move, drag_to);
                probe_now += 10 * MS;
                n_cancel = collect_sigs(&extract_pair_actions(&probe_host.cancel_active_captures(probe_now)));
                reset_probe(&mut probe_host, &mut probe_now, moves_sheet);
            }
            Some(BesideSample {
                down: p,
                end: drag_to,
                captures: n_captures,
                down_move_sigs: collect_sigs(&n_dm),
                up_sigs: collect_sigs(&n_up),
                cancel_sigs: n_cancel,
            })
        });

        samples.push(MountedPartSample {
            kind_key,
            label,
            hit,
            rect,
            pos,
            move_mid,
            move_end,
            hold_to_lift,
            touch_accepts,
            mouse_captures,
            touch_captures,
            mouse_holds,
            moves_sheet,
            disappears_in_closed,
            mouse_opens_popup,
            touch_opens_popup,
            mouse_move_sigs,
            mouse_up_sigs,
            mouse_cancel_sigs,
            mouse_blur_sigs,
            touch_down_sigs,
            touch_move_sigs,
            touch_up_sigs,
            touch_cancel_sigs,
            touch_blur_sigs,
            beside,
        });
    }
    samples
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn check_layout_all_pairs(
    layout_name: &str,
    platform: Platform,
    snap: &Arc<UiSnapshot>,
    closed_snap: &Arc<UiSnapshot>,
    vp: [f32; 2],
    expand_sheet: bool,
    base_kinds: Option<&std::collections::HashSet<u64>>,
    required_kinds: &[&str],
) {
    let samples = discover_mounted_part_kinds(platform, snap, closed_snap, vp, expand_sheet);
    let mounted_labels: Vec<&str> = samples.iter().map(|s| s.label.as_str()).collect();
    for &req in required_kinds {
        assert!(
            mounted_labels.contains(&req),
            "{layout_name}: required kind {req} is not mounted (found {mounted_labels:?})"
        );
    }
    let in_base = |k: u64| base_kinds.is_some_and(|base| base.contains(&k));
    let acked_snap = make_acked_snapshot(snap);
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let touch1 = PointerSource::Touch { id: 1 };
    let touch2 = PointerSource::Touch { id: 2 };
    let touch3 = PointerSource::Touch { id: 3 };
    let (mut host, mut now) = pair_test_host(platform, snap, vp, expand_sheet);
    let mut pairs_checked = 0usize;

    let reset_if_needed = |host: &mut WorkspaceHost, now: &mut u64, force: bool| {
        dismiss_pair_ephemera(host, now);
        if force
            || host.text_input_active()
            || host.ime_keyboard_request().is_some()
            || host.has_pointer_capture()
            || host.has_active_drag()
            || host.has_mounted_transient()
            || host.has_open_swipe()
        {
            (*host, *now) = pair_test_host(platform, snap, vp, expand_sheet);
        } else {
            *now += 5_000 * MS;
        }
    };

    let check_fresh_press = |host: &mut WorkspaceHost, now: &mut u64, source: PointerSource, target: &MountedPartSample, blur_sigs: &[u64], ctx_label: &str| {
        host.reset_scroll_offsets();
        *now += 5_000 * MS;
        let (fd, mut d_acts) = pair_send(host, now, vp, source, PointerPhase::Down, target.pos);
        if target.hold_to_lift {
            d_acts.extend(pair_tick_hold(host, now));
        }
        let (_, mut m_acts) = pair_send(host, now, vp, source, PointerPhase::Move, target.move_mid);
        m_acts.extend(pair_send(host, now, vp, source, PointerPhase::Move, target.move_end).1);
        let held = host.has_pointer_capture() || host.has_active_drag();
        let popup_mid = host.active_menu_popup().is_some();
        let had_text = host.text_input_active();
        let (_, u_acts) = pair_send(host, now, vp, source, PointerPhase::Up, target.move_end);
        let opened_popup = popup_mid || host.active_menu_popup().is_some();
        assert!(
            fd.consumed || held || !d_acts.is_empty() || !m_acts.is_empty() || !u_acts.is_empty() || opened_popup,
            "{ctx_label}: fresh finger could not press {}",
            target.label
        );
        if !target.touch_opens_popup {
            let range_handle_shifted = target.label.ends_with("NumericRange")
                && u_acts.len() == target.touch_up_sigs.len()
                && matches!(
                    u_acts.as_slice(),
                    [PairAction::Ui(UiAction::Control { input: layer_ui::ControlInput::Up { action, .. } })]
                        if matches!(action.as_ref(), UiAction::ToolSettingContact { phase: ContactPhase::Up, .. })
                );
            if !range_handle_shifted {
                let u_sigs = collect_sigs(&u_acts);
                let effective = if had_text && !host.text_input_active() && !blur_sigs.is_empty() {
                    subtract_exact_once(&u_sigs, blur_sigs).unwrap_or(u_sigs)
                } else {
                    u_sigs
                };
                assert_eq!(
                    effective,
                    target.touch_up_sigs,
                    "{ctx_label}: fresh drag on {} missed solo release (got {u_acts:?})",
                    target.label
                );
            }
        } else if opened_popup {
            host.close_menu_popup();
        }
        assert!(
            !host.has_pointer_capture() && !host.has_contact() && !host.has_pressed(),
            "{ctx_label}: fresh finger on {} left capture held",
            target.label
        );
    };

    for (ai, a) in samples.iter().enumerate() {
        for (bi, b) in samples.iter().enumerate() {
            if in_base(a.kind_key) && in_base(b.kind_key) {
                continue;
            }
            for mouse_first in [true, false] {
                let (_, mut a_down_acts) = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Down, a.pos);
                if a.hold_to_lift {
                    a_down_acts.extend(pair_tick_hold(&mut host, &mut now));
                }
                let (_, a_mid_acts) = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a.move_mid);
                a_down_acts.extend(a_mid_acts);
                let a_spared_by_menu = host.components.active_press(mouse).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                let a_had_capture = host.has_mouse_press();
                let a_held = a_had_capture || host.has_active_drag();
                let a_had_text_before_b = host.text_input_active();
                let a_contact_ids = down_contact_ids_in(&a_down_acts);
                let popup_opened_by_a = host.active_menu_popup().is_some();

                let (_, mut b_down_acts) = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Down, b.pos);
                let popup_opened_by_b_down = host.active_menu_popup().is_some() && !popup_opened_by_a;
                let mut b_admitted = host.has_touch_press() || !b_down_acts.is_empty() || popup_opened_by_b_down;
                if b_admitted && b.hold_to_lift {
                    b_down_acts.extend(pair_tick_hold(&mut host, &mut now));
                }
                let popup_opened_by_b_hold = host.active_menu_popup().is_some() && !popup_opened_by_a;
                let b_contact_ids = down_contact_ids_in(&b_down_acts);
                let (_, mut b_move_acts) = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, b.move_mid);
                b_move_acts.extend(pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, b.move_end).1);
                let popup_opened_by_b = popup_opened_by_b_down
                    || popup_opened_by_b_hold
                    || (host.active_menu_popup().is_some() && !popup_opened_by_a);
                let popup_cancels_a = popup_opened_by_b && !a_spared_by_menu && (!b.hold_to_lift || !host.has_mouse_press());
                let touch_still_held = if b.touch_captures { host.has_touch_capture() } else { host.has_touch_press() };
                if b_admitted && !touch_still_held && b_down_acts.is_empty() && b_move_acts.is_empty() && !popup_cancels_a {
                    b_admitted = false;
                }
                if b_admitted
                    && b_down_acts.is_empty()
                    && b_move_acts.is_empty()
                    && !popup_cancels_a
                    && (((!b.touch_down_sigs.is_empty() || !b.touch_move_sigs.is_empty())
                        && (ai == bi || host.is_dragging_bubble()))
                        || (a.label == "Panel::Brushes::ToolChoiceSet" && b.label == "Panel::Brushes::ToolChoice"))
                {
                    b_admitted = false;
                }
                let mut a_cancelled = false;
                let mut b_cancelled = false;

                if a_held {
                    if ai == bi && !b_admitted {
                        assert!(
                            b_down_acts.is_empty() && b_move_acts.is_empty(),
                            "{layout_name} [{a_lbl} == {b_lbl}] mouse_first={mouse_first}: second press on same control emitted actions: down={b_down_acts:?} move={b_move_acts:?}",
                            a_lbl = a.label, b_lbl = b.label
                        );
                        assert!(
                            host.has_pointer_capture() || host.has_active_drag(),
                            "{layout_name} [{a_lbl} == {b_lbl}] mouse_first={mouse_first}: second press on same control ended first hold",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else if popup_cancels_a && a_had_capture {
                        a_cancelled = true;
                        let mut b_all = b_down_acts.clone();
                        b_all.extend(b_move_acts.iter().cloned());
                        let rem = subtract_exact_once(&collect_sigs(&b_all), &a.mouse_cancel_sigs).unwrap_or_else(|| {
                            panic!(
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: popup opened by B did not emit A's exact Cancel once (got {b_all:?})",
                                a_lbl = a.label, b_lbl = b.label
                            )
                        });
                        if !a.mouse_cancel_sigs.is_empty() {
                            let cids = contact_ids_in(&b_all);
                            for cid in &a_contact_ids {
                                assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: popup Cancel missed A's contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                            }
                        }
                        for sig in &rem {
                            assert!(
                                b.touch_down_sigs.contains(sig) || b.touch_move_sigs.contains(sig) || (a_had_text_before_b && a.mouse_blur_sigs.contains(sig)),
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: popup-opening B emitted unexpected action in {b_all:?}",
                                a_lbl = a.label, b_lbl = b.label
                            );
                        }
                    } else if popup_opened_by_b && a_spared_by_menu {
                        assert!(
                            host.has_mouse_press(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: popup opened by B dropped moved running edit A",
                            a_lbl = a.label, b_lbl = b.label
                        );
                        let mut b_all = b_down_acts.clone();
                        b_all.extend(b_move_acts.iter().cloned());
                        let ended_ids = contact_ids_in(&b_all);
                        for cid in &a_contact_ids {
                            assert!(
                                !ended_ids.contains(cid),
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: popup opened by B ended moved running edit A ({cid:?}) in {b_all:?}",
                                a_lbl = a.label, b_lbl = b.label
                            );
                        }
                    } else if !b_admitted {
                        assert!(
                            b_down_acts.is_empty() && b_move_acts.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: refused B emitted actions down={b_down_acts:?} move={b_move_acts:?}",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else {
                        for act in &b_down_acts {
                            let sig = action_sig(act);
                            assert!(
                                b.touch_down_sigs.contains(&sig) || (a_had_text_before_b && a.mouse_blur_sigs.contains(&sig)),
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: B's Down emitted unexpected {act:?}",
                                a_lbl = a.label, b_lbl = b.label
                            );
                        }
                        for act in &b_move_acts {
                            let sig = action_sig(act);
                            assert!(
                                b.touch_move_sigs.contains(&sig) || (a_had_text_before_b && a.mouse_blur_sigs.contains(&sig)),
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: B's Move emitted unexpected {act:?}",
                                a_lbl = a.label, b_lbl = b.label
                            );
                        }
                    }
                }

                let compute_a_release_pos = |host: &WorkspaceHost, cancelled: bool| {
                    if a.mouse_move_sigs.is_empty() && !cancelled && !popup_opened_by_a {
                        match host.live_target_rects(a.hit) {
                            Some((whole, visible)) if whole != a.rect && !visible.is_empty() => {
                                let shifted = [a.move_end[0] + (whole.x - a.rect.x), a.move_end[1] + (whole.y - a.rect.y)];
                                if a.move_end == a.pos {
                                    if !a.mouse_captures && visible.contains(a.pos) {
                                        a.pos
                                    } else {
                                        [
                                            shifted[0].clamp(visible.x + 1.0, (visible.max_x() - 1.0).max(visible.x + 1.0)),
                                            shifted[1].clamp(visible.y + 1.0, (visible.max_y() - 1.0).max(visible.y + 1.0)),
                                        ]
                                    }
                                } else {
                                    [shifted[0].clamp(2.0, vp[0] - 2.0), shifted[1].clamp(2.0, vp[1] - 2.0)]
                                }
                            }
                            _ => a.move_end,
                        }
                    } else {
                        a.move_end
                    }
                };
                let a_release_pos_1 = compute_a_release_pos(&host, a_cancelled);
                if !a_cancelled && !popup_opened_by_a {
                    let (_, a_move2_acts) = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a_release_pos_1);
                    if popup_opened_by_b && a_spared_by_menu && !a.mouse_move_sigs.is_empty() && a_release_pos_1 != a.move_mid {
                        assert!(
                            !a_move2_acts.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: spared running edit A emitted no Move after B opened menu",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    }
                    for act in &a_move2_acts {
                        assert!(
                            a.mouse_move_sigs.contains(&action_sig(act)),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: A's Move emitted unexpected {act:?}",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    }
                }

                let a_captured_before_up = host.has_mouse_press();
                let b_captured_before_up = host.has_touch_press();
                let a_spared_before_up = host.components.active_press(mouse).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                let b_spared_before_up = host.components.active_press(touch1).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                let mut popup_opened_during_a_up = false;
                let mut popup_opened_during_b_up = false;
                if mouse_first {
                    let b_had_text = host.text_input_active();
                    let a_up = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a_release_pos_1).1;
                    popup_opened_during_a_up = host.active_menu_popup().is_some() && !popup_opened_by_a && !popup_opened_by_b;
                    if a_cancelled {
                        assert!(
                            a_up.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: cancelled A still emitted {a_up:?} on Up",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else if popup_opened_during_a_up && b_admitted && b_captured_before_up && !b_spared_before_up {
                        b_cancelled = true;
                        let rem = subtract_exact_once(&collect_sigs(&a_up), &b.touch_cancel_sigs).unwrap_or_else(|| {
                            panic!(
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: A's Up opened popup without emitting B's exact Cancel once (got {a_up:?})",
                                a_lbl = a.label, b_lbl = b.label
                            )
                        });
                        if !b.touch_cancel_sigs.is_empty() {
                            let cids = contact_ids_in(&a_up);
                            for cid in &b_contact_ids {
                                assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: A's popup Cancel missed B's contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                            }
                        }
                        let rem = if b_had_text && !host.text_input_active() && !b.touch_blur_sigs.is_empty() {
                            subtract_exact_once(&rem, &b.touch_blur_sigs).unwrap_or(rem)
                        } else {
                            rem
                        };
                        assert_eq!(
                            rem, a.mouse_up_sigs,
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: A's popup-opening release mismatched solo (got {a_up:?})",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else {
                        let a_up_sigs = collect_sigs(&a_up);
                        let effective = if b_had_text && !host.text_input_active() && !b.touch_blur_sigs.is_empty() {
                            subtract_exact_once(&a_up_sigs, &b.touch_blur_sigs).unwrap_or(a_up_sigs)
                        } else {
                            a_up_sigs
                        };
                        let deferred_a_refused = !a.mouse_captures
                            && a.move_mid == a.move_end
                            && effective.is_empty()
                            && !a.mouse_up_sigs.is_empty()
                            && b_admitted
                            && b_captured_before_up
                            && {
                                let (mut probe, mut pnow) = pair_test_host(platform, snap, vp, expand_sheet);
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Down, b.pos);
                                if b.hold_to_lift {
                                    let _ = pair_tick_hold(&mut probe, &mut pnow);
                                }
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Move, b.move_mid);
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Move, b.move_end);
                                let _ = pair_send(&mut probe, &mut pnow, vp, mouse, PointerPhase::Down, a.pos);
                                let (_, pu) = pair_send(&mut probe, &mut pnow, vp, mouse, PointerPhase::Up, a.pos);
                                pu.is_empty() && probe.active_menu_popup().is_none()
                            };
                        let scrolled_static_label_rect = a.label == "Brush::FormLabel"
                            && a_release_pos_1 != a.move_end
                            && !a.rect.contains(a_release_pos_1)
                            && effective.is_empty();
                        let covered_by_hold_popup = popup_opened_by_b
                            && !popup_cancels_a
                            && a.mouse_move_sigs.is_empty()
                            && effective.is_empty();
                        if !deferred_a_refused && !scrolled_static_label_rect && !covered_by_hold_popup {
                            assert_eq!(
                                effective, a.mouse_up_sigs,
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: A's release mismatched solo (got {a_up:?})",
                                a_lbl = a.label, b_lbl = b.label
                            );
                            if !a.mouse_up_sigs.is_empty() {
                                let cids = contact_ids_in(&a_up);
                                for cid in &a_contact_ids {
                                    assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: A's Up missed contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                                }
                            }
                        }
                    }

                    let a_had_text = host.text_input_active();
                    let b_up = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, b.move_end).1;
                    if b_cancelled || !b_admitted {
                        assert!(
                            b_up.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: refused/cancelled B emitted {b_up:?} on Up",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else {
                        let b_up_sigs = collect_sigs(&b_up);
                        let effective = if a_had_text && !host.text_input_active() && !a.mouse_blur_sigs.is_empty() {
                            subtract_exact_once(&b_up_sigs, &a.mouse_blur_sigs).unwrap_or(b_up_sigs)
                        } else {
                            b_up_sigs
                        };
                        assert_eq!(
                            effective, b.touch_up_sigs,
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=true: B's release mismatched solo (got {b_up:?}, a_up={a_up:?})",
                            a_lbl = a.label, b_lbl = b.label
                        );
                        if !b.touch_up_sigs.is_empty() {
                            let cids = contact_ids_in(&b_up);
                            for cid in &b_contact_ids {
                                assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: B's Up missed contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                            }
                        }
                    }
                } else {
                    if expand_sheet && b.label == "Overlay::DialogBody" && a.move_end == a.pos {
                        now += 150 * MS;
                    }
                    let a_had_text = host.text_input_active();
                    let b_up = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, b.move_end).1;
                    popup_opened_during_b_up = host.active_menu_popup().is_some() && !popup_opened_by_a && !popup_opened_by_b;
                    if !b_admitted {
                        assert!(
                            b_up.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: refused B emitted {b_up:?} on Up",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else if popup_opened_during_b_up && a_captured_before_up && !a_spared_before_up {
                        a_cancelled = true;
                        let rem = subtract_exact_once(&collect_sigs(&b_up), &a.mouse_cancel_sigs).unwrap_or_else(|| {
                            panic!(
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: B's Up opened popup without emitting A's exact Cancel once (got {b_up:?})",
                                a_lbl = a.label, b_lbl = b.label
                            )
                        });
                        if !a.mouse_cancel_sigs.is_empty() {
                            let cids = contact_ids_in(&b_up);
                            for cid in &a_contact_ids {
                                assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: B's popup Cancel missed A's contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                            }
                        }
                        let rem = if a_had_text && !host.text_input_active() && !a.mouse_blur_sigs.is_empty() {
                            subtract_exact_once(&rem, &a.mouse_blur_sigs).unwrap_or(rem)
                        } else {
                            rem
                        };
                        assert_eq!(
                            rem, b.touch_up_sigs,
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: B's popup-opening release mismatched solo (got {b_up:?})",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else {
                        let deferred_tap_refused = a_captured_before_up
                            && !b.touch_captures
                            && b.move_mid == b.move_end
                            && b_up.is_empty()
                            && !b.touch_up_sigs.is_empty()
                            && ((ai == bi && host.has_mouse_capture()) || {
                                let (mut probe, mut pnow) = pair_test_host(platform, snap, vp, expand_sheet);
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Down, a.pos);
                                if a.hold_to_lift {
                                    let _ = pair_tick_hold(&mut probe, &mut pnow);
                                }
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Move, a.move_mid);
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Move, a.move_end);
                                let (_, d_acts) = pair_send(&mut probe, &mut pnow, vp, mouse, PointerPhase::Down, b.pos);
                                !probe.has_mouse_capture() && d_acts.is_empty() && probe.active_menu_popup().is_none()
                            });
                        if !deferred_tap_refused {
                            let b_up_sigs = collect_sigs(&b_up);
                            let effective = if a_had_text && !host.text_input_active() && !a.mouse_blur_sigs.is_empty() {
                                subtract_exact_once(&b_up_sigs, &a.mouse_blur_sigs).unwrap_or(b_up_sigs)
                            } else {
                                b_up_sigs
                            };
                            assert_eq!(
                                effective, b.touch_up_sigs,
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: B's release mismatched solo (got {b_up:?})",
                                a_lbl = a.label, b_lbl = b.label
                            );
                            if !b.touch_up_sigs.is_empty() {
                                let cids = contact_ids_in(&b_up);
                                for cid in &b_contact_ids {
                                    assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: B's Up missed contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                                }
                            }
                        }
                    }

                    let b_had_text = host.text_input_active();
                    let a_release_pos = compute_a_release_pos(&host, a_cancelled);
                    let a_up = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a_release_pos).1;
                    if a_cancelled {
                        assert!(
                            a_up.is_empty(),
                            "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: cancelled A still emitted {a_up:?} on Up",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    } else {
                        let a_up_sigs = collect_sigs(&a_up);
                        let effective = if b_had_text && !host.text_input_active() && !b.touch_blur_sigs.is_empty() {
                            subtract_exact_once(&a_up_sigs, &b.touch_blur_sigs).unwrap_or(a_up_sigs)
                        } else {
                            a_up_sigs
                        };
                        let scrolled_static_label_rect = a.label == "Brush::FormLabel"
                            && a_release_pos != a.move_end
                            && !a.rect.contains(a_release_pos)
                            && effective.is_empty();
                        let covered_by_hold_popup = popup_opened_by_b
                            && !popup_cancels_a
                            && a.mouse_move_sigs.is_empty()
                            && effective.is_empty();
                        if !scrolled_static_label_rect && !covered_by_hold_popup {
                            assert_eq!(
                                effective, a.mouse_up_sigs,
                                "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first=false: A's release mismatched solo (got {a_up:?}, b_up={b_up:?})",
                                a_lbl = a.label, b_lbl = b.label
                            );
                            if !a.mouse_up_sigs.is_empty() {
                                let cids = contact_ids_in(&a_up);
                                for cid in &a_contact_ids {
                                    assert!(cids.contains(cid), "{layout_name} [{a_lbl} -> {b_lbl}]: A's Up missed contact id {cid:?}", a_lbl = a.label, b_lbl = b.label);
                                }
                            }
                        }
                    }
                }

                assert!(
                    !host.has_pointer_capture() && !host.has_contact() && !host.has_pressed() && !host.has_held_window_grip(),
                    "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: capture left held (capture={}, contact={}, pressed={}, grip={})",
                    host.has_pointer_capture(), host.has_contact(), host.has_pressed(), host.has_held_window_grip(),
                    a_lbl = a.label, b_lbl = b.label
                );

                host.reset_scroll_offsets();
                let ctx_label = format!("{layout_name} [{} -> {}] mouse_first={mouse_first} (unconfirmed)", a.label, b.label);
                if popup_opened_by_b || popup_opened_during_b_up {
                    host.close_menu_popup();
                    if a.touch_accepts {
                        check_fresh_press(&mut host, &mut now, touch2, a, &b.touch_blur_sigs, &ctx_label);
                    }
                } else if !popup_opened_by_a && !popup_opened_during_a_up && !b.touch_opens_popup && host.active_menu_popup().is_none() {
                    if a.touch_accepts && !a.moves_sheet && !b.moves_sheet {
                        check_fresh_press(&mut host, &mut now, touch2, a, &b.touch_blur_sigs, &ctx_label);
                    }
                    if b.touch_accepts && !a.moves_sheet && !b.moves_sheet {
                        check_fresh_press(&mut host, &mut now, touch3, b, &a.touch_blur_sigs, &ctx_label);
                    }
                }

                ack_if_needed(&mut host, now, &acked_snap, snap);
                assert!(
                    !host.has_pointer_capture() && !host.has_contact() && !host.has_pressed() && !host.has_active_drag() && !host.has_held_window_grip(),
                    "{layout_name} [{a_lbl} -> {b_lbl}] mouse_first={mouse_first}: left held after ack (capture={}, contact={}, pressed={}, drag={}, grip={})",
                    host.has_pointer_capture(), host.has_contact(), host.has_pressed(), host.has_active_drag(), host.has_held_window_grip(),
                    a_lbl = a.label, b_lbl = b.label
                );

                reset_if_needed(&mut host, &mut now, a.moves_sheet || b.moves_sheet);
                pairs_checked += 1;
            }
        }

        if !in_base(a.kind_key)
            && a.mouse_holds
            && let Some(beside) = &a.beside
        {
            let mid = [(beside.down[0] + beside.end[0]) * 0.5, (beside.down[1] + beside.end[1]) * 0.5];
            for mouse_first in [true, false] {
                let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Down, a.pos);
                if a.hold_to_lift {
                    let _ = pair_tick_hold(&mut host, &mut now);
                }
                let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a.move_mid);
                let a_spared_by_menu = host.components.active_press(mouse).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                let a_had_capture = host.has_mouse_press();
                let a_had_text_before_beside = host.text_input_active();
                let popup_by_a = host.active_menu_popup().is_some();
                let (_, mut n_acts) = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Down, beside.down);
                let popup_by_n_down = host.active_menu_popup().is_some() && !popup_by_a;
                let mut n_admitted = host.has_touch_press() || !n_acts.is_empty() || popup_by_n_down;
                n_acts.extend(pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, mid).1);
                n_acts.extend(pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, beside.end).1);
                let popup_opened = host.active_menu_popup().is_some() && !popup_by_a;
                let n_still_held = if beside.captures { host.has_touch_capture() } else { host.has_touch_press() };
                if n_admitted && !n_still_held && n_acts.is_empty() && !popup_opened {
                    n_admitted = false;
                }
                let mut a_cancelled = false;
                let mut n_cancelled = false;
                if popup_opened && a_had_capture && !a_spared_by_menu {
                    a_cancelled = true;
                    let rem = subtract_exact_once(&collect_sigs(&n_acts), &a.mouse_cancel_sigs).unwrap_or_else(|| {
                        panic!("{layout_name} [{a_lbl} + beside] mouse_first={mouse_first}: popup beside A missed A's exact Cancel once (got {n_acts:?})", a_lbl = a.label)
                    });
                    for sig in &rem {
                        assert!(
                            beside.down_move_sigs.contains(sig) || (a_had_text_before_beside && a.mouse_blur_sigs.contains(sig)),
                            "{layout_name} [{a_lbl} + beside] mouse_first={mouse_first}: unexpected action in {n_acts:?}",
                            a_lbl = a.label
                        );
                    }
                } else {
                    assert!(
                        host.has_pointer_capture() || host.has_active_drag(),
                        "{layout_name} [{a_lbl} + beside] mouse_first={mouse_first}: press beside A ended A's hold",
                        a_lbl = a.label
                    );
                    for act in &n_acts {
                        let sig = action_sig(act);
                        assert!(
                            beside.down_move_sigs.contains(&sig) || (a_had_text_before_beside && a.mouse_blur_sigs.contains(&sig)),
                            "{layout_name} [{a_lbl} + beside] mouse_first={mouse_first}: finger beside A emitted unexpected {act:?}",
                            a_lbl = a.label
                        );
                    }
                }
                if !a_cancelled && !popup_by_a {
                    let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a.move_end);
                }
                let a_cap_before = host.has_mouse_press();
                let n_cap_before = host.has_touch_press();
                let a_spared_before = host.components.active_press(mouse).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                let n_spared_before = host.components.active_press(touch1).is_some_and(|p| {
                    host.components.press_moved(p) && host.state.running_edits.has(p)
                });
                if mouse_first {
                    let a_up = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a.move_end).1;
                    let popup_by_a_up = host.active_menu_popup().is_some() && !popup_by_a && !popup_opened;
                    if a_cancelled {
                        assert!(a_up.is_empty(), "{layout_name} [{a_lbl} + beside] mouse_first=true: cancelled A emitted {a_up:?}", a_lbl = a.label);
                    } else if popup_by_a_up && n_admitted && n_cap_before && !n_spared_before {
                        n_cancelled = true;
                        let rem = subtract_exact_once(&collect_sigs(&a_up), &beside.cancel_sigs).unwrap_or_else(|| {
                            panic!("{layout_name} [{a_lbl} + beside] mouse_first=true: A's popup missed beside Cancel once (got {a_up:?})", a_lbl = a.label)
                        });
                        assert_eq!(rem, a.mouse_up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=true: A's release mismatched solo", a_lbl = a.label);
                    } else {
                        assert_eq!(collect_sigs(&a_up), a.mouse_up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=true: A's release mismatched solo (got {a_up:?})", a_lbl = a.label);
                    }
                    let n_up = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, beside.end).1;
                    if n_cancelled || !n_admitted || popup_by_a {
                        assert!(n_up.is_empty(), "{layout_name} [{a_lbl} + beside] mouse_first=true: refused/cancelled beside emitted {n_up:?}", a_lbl = a.label);
                    } else {
                        assert_eq!(collect_sigs(&n_up), beside.up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=true: beside release mismatched solo (got {n_up:?})", a_lbl = a.label);
                    }
                } else {
                    let n_up = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, beside.end).1;
                    let popup_by_n_up = host.active_menu_popup().is_some() && !popup_by_a && !popup_opened;
                    if !n_admitted || popup_by_a {
                        assert!(n_up.is_empty(), "{layout_name} [{a_lbl} + beside] mouse_first=false: refused beside emitted {n_up:?}", a_lbl = a.label);
                    } else if popup_by_n_up && a_cap_before && !a_spared_before {
                        a_cancelled = true;
                        let rem = subtract_exact_once(&collect_sigs(&n_up), &a.mouse_cancel_sigs).unwrap_or_else(|| {
                            panic!("{layout_name} [{a_lbl} + beside] mouse_first=false: beside popup missed A's Cancel once (got {n_up:?})", a_lbl = a.label)
                        });
                        assert_eq!(rem, beside.up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=false: beside release mismatched solo", a_lbl = a.label);
                    } else {
                        let deferred_beside_refused = a_cap_before
                            && !beside.captures
                            && n_up.is_empty()
                            && !beside.up_sigs.is_empty()
                            && host.has_mouse_capture()
                            && {
                                let (mut probe, mut pnow) = pair_test_host(platform, snap, vp, expand_sheet);
                                let _ = pair_send(&mut probe, &mut pnow, vp, mouse, PointerPhase::Down, a.pos);
                                if a.hold_to_lift {
                                    let _ = pair_tick_hold(&mut probe, &mut pnow);
                                }
                                let _ = pair_send(&mut probe, &mut pnow, vp, mouse, PointerPhase::Move, a.move_mid);
                                let _ = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Down, beside.down);
                                let (_, pu) = pair_send(&mut probe, &mut pnow, vp, touch1, PointerPhase::Up, beside.end);
                                pu.is_empty() && probe.active_menu_popup().is_none()
                            };
                        if !deferred_beside_refused {
                            assert_eq!(collect_sigs(&n_up), beside.up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=false: beside release mismatched solo (got {n_up:?})", a_lbl = a.label);
                        }
                    }
                    let a_up = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a.move_end).1;
                    if a_cancelled {
                        assert!(a_up.is_empty(), "{layout_name} [{a_lbl} + beside] mouse_first=false: cancelled A emitted {a_up:?}", a_lbl = a.label);
                    } else {
                        assert_eq!(collect_sigs(&a_up), a.mouse_up_sigs, "{layout_name} [{a_lbl} + beside] mouse_first=false: A's release mismatched solo (got {a_up:?})", a_lbl = a.label);
                    }
                }
                if host.active_menu_popup().is_some() {
                    host.close_menu_popup();
                }
                ack_if_needed(&mut host, now, &acked_snap, snap);
                assert!(
                    !host.has_pointer_capture() && !host.has_contact() && !host.has_pressed() && !host.has_active_drag() && !host.has_held_window_grip(),
                    "{layout_name} [{a_lbl} + beside] mouse_first={mouse_first}: left held",
                    a_lbl = a.label
                );
                if a.touch_accepts && !a.mouse_opens_popup && host.active_menu_popup().is_none() {
                    let ctx_label = format!("{layout_name} [{} + beside] mouse_first={mouse_first}", a.label);
                    check_fresh_press(&mut host, &mut now, touch2, a, &[], &ctx_label);
                }
                reset_if_needed(&mut host, &mut now, a.moves_sheet);
            }
        }

        if !in_base(a.kind_key) && a.mouse_holds && a.disappears_in_closed {
            let live_b = samples.iter().find(|b| b.kind_key != a.kind_key && !b.disappears_in_closed && b.touch_accepts && !b.touch_opens_popup && !b.label.ends_with("CanvasViewInfo"))
                .or_else(|| samples.iter().find(|b| b.kind_key != a.kind_key && !b.disappears_in_closed && b.touch_accepts && !b.touch_opens_popup))
                .or_else(|| samples.iter().find(|b| b.kind_key != a.kind_key && b.touch_accepts));
            if let Some(b) = live_b {
                for mouse_first in [true, false] {
                    let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Down, a.pos);
                    if a.hold_to_lift {
                        let _ = pair_tick_hold(&mut host, &mut now);
                    }
                    let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a.move_mid);
                    let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Move, a.move_end);
                    now += 10 * MS;
                    host.update_snapshot(closed_snap.clone(), now);
                    let _ = host.build_scene(vp, 1.0, Some(false), now);
                    let (_, mut b_down_acts) = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Down, b.pos);
                    let b_admitted = host.has_touch_press() || !b_down_acts.is_empty() || host.active_menu_popup().is_some();
                    if b_admitted && b.hold_to_lift {
                        b_down_acts.extend(pair_tick_hold(&mut host, &mut now));
                    }
                    let _ = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, b.move_mid);
                    let _ = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Move, b.move_end);
                    let b_up = if mouse_first {
                        let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a.move_end);
                        pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, b.move_end).1
                    } else {
                        let b_up = pair_send(&mut host, &mut now, vp, touch1, PointerPhase::Up, b.move_end).1;
                        let _ = pair_send(&mut host, &mut now, vp, mouse, PointerPhase::Up, a.move_end);
                        b_up
                    };
                    if b_admitted && !b.disappears_in_closed && host.active_menu_popup().is_none() {
                        assert_eq!(
                            collect_sigs(&b_up), b.touch_up_sigs,
                            "{layout_name} [{a_lbl} closed -> {b_lbl}] mouse_first={mouse_first}: B's release mismatched solo after A closed (got {b_up:?})",
                            a_lbl = a.label, b_lbl = b.label
                        );
                    }
                    let had_transient = host.has_mounted_transient();
                    now += 10 * MS;
                    host.update_snapshot(acked_snap.clone(), now);
                    host.update_snapshot(snap.clone(), now);
                    let _ = host.build_scene(vp, 1.0, Some(false), now);
                    if expand_sheet {
                        expand_phone_brush_sheet(&mut host, &mut now, vp);
                    }
                    if host.text_input_active() {
                        let _ = host.blur_focus(now);
                    }
                    assert!(
                        !host.has_pointer_capture() && !host.has_contact() && !host.has_pressed() && !host.has_active_drag() && !host.has_held_window_grip(),
                        "{layout_name} [{a_lbl} closed -> {b_lbl}] mouse_first={mouse_first}: left held after panel closed (capture={}, contact={}, pressed={}, drag={}, grip={})",
                        host.has_pointer_capture(), host.has_contact(), host.has_pressed(), host.has_active_drag(), host.has_held_window_grip(),
                        a_lbl = a.label, b_lbl = b.label
                    );
                    let ctx_label = format!("{layout_name} [{} closed -> {}] mouse_first={mouse_first}", a.label, b.label);
                    if a.touch_accepts && !a.mouse_opens_popup && host.active_menu_popup().is_none() {
                        check_fresh_press(&mut host, &mut now, touch2, a, &[], &ctx_label);
                    }
                    if b.touch_accepts && !b.touch_opens_popup && host.active_menu_popup().is_none() {
                        check_fresh_press(&mut host, &mut now, touch3, b, &a.touch_blur_sigs, &ctx_label);
                    }
                    ack_if_needed(&mut host, now, &acked_snap, snap);
                    reset_if_needed(&mut host, &mut now, a.moves_sheet || b.moves_sheet || had_transient);
                }
            }
        }
    }
    assert!(pairs_checked > 0, "{layout_name}: expected at least one new kind pair");
}

#[cfg(test)]
const DESKTOP_PAIR_VP: [f32; 2] = [1600.0, 1000.0];
#[cfg(test)]
const PHONE_PAIR_VP: [f32; 2] = [390.0, 844.0];

#[cfg(test)]
fn make_desktop_pair_harness() -> ReproHarness {
    use layer_ui::{HeaderAction, HeaderItem, HeaderZone, Panel, ToolbarControl};

    let mut desktop = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
    let mut ws = desktop.session.state().workspace.clone();
    ws.layout.settings_presentation = Some(layer_ui::SettingsPresentation::FixedBar);
    ws.layout.tool_settings_bar = true;
    desktop.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    desktop.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left,
        before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
    }.action()).unwrap();
    if let Some(group) = desktop.session.state().workspace.layout.panel_group(Panel::Color) {
        let _ = desktop.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
    }
    desktop.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let _ = spawn_ring_bubble_in(&mut desktop, [720.0, 480.0]);
    desktop.session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    sync_repro_host(&mut desktop);
    desktop
}

fn desktop_base_kinds() -> &'static std::collections::HashSet<u64> {
    static BASE: std::sync::OnceLock<std::collections::HashSet<u64>> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let desktop = make_desktop_pair_harness();
        mounted_kind_set(Platform::Gtk, &desktop.snap, DESKTOP_PAIR_VP, false)
    })
}

fn phone_canvas_base_kinds() -> &'static std::collections::HashSet<u64> {
    static BASE: std::sync::OnceLock<std::collections::HashSet<u64>> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let phone = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
        mounted_kind_set(Platform::Android, &phone.snap, PHONE_PAIR_VP, false)
    })
}

#[test]
fn all_pairs_desktop_panels_and_settings_bar() {
    let mut desktop = make_desktop_pair_harness();
    assert!(desktop.snap.bar_view(CanvasBarSlot::Settings).is_some(), "desktop layout must show settings bar");
    let open = desktop.snap.clone();
    desktop.session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
    sync_repro_host(&mut desktop);
    check_layout_all_pairs(
        "desktop", Platform::Gtk, &open, &desktop.snap, DESKTOP_PAIR_VP, false, None,
        &[
            "Bar::SettingsMore", "Bar::SettingsSurface", "Bar::ToolSettings::BarSlider", "Bar::ToolSettings::NumericReadout",
            "Bubble::Face", "Header::DragRegion", "Header::ItemButton", "Header::MenuButton", "Header::ToolPull",
            "Header::WindowControl", "Header::ZenButton", "Panel::Color::ColorWheelStage", "Panel::Color::EditableSlot",
            "Panel::Layers::EyeSweep", "Panel::Layers::LayerRow", "Panel::Layers::NumericReadout", "Panel::Layers::Slider",
            "Panel::Navigator::NavigatorOverview", "Panel::Properties::NumericLabel", "Panel::Properties::NumericReadout",
            "Panel::Properties::Slider", "Panel::ToolSettings::NumericLabel", "Panel::ToolSettings::NumericReadout",
            "Panel::ToolSettings::Scrollbar", "Panel::ToolSettings::Slider", "Panel::ToolbarTile",
            "Workspace::CollapsedColumnGrip", "Workspace::CollapsedColumnIcon", "Workspace::Divider",
            "Workspace::GroupGrip", "Workspace::PanelTab", "Workspace::TabStripDrag",
        ],
    );
}

#[test]
fn all_pairs_desktop_brush_settings() {
    use layer_ui::PenInput;

    let base = desktop_base_kinds();
    let vp = [1440.0, 900.0];
    let mut bs = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    bs.apply_user([
        UiAction::SelectBrush { id: 2 },
        UiAction::BrushSettings { action: BrushSettingsAction::Open },
    ]);
    bs.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    bs.apply_user([
        UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } },
    ]);
    bs.session.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
    }).unwrap();
    bs.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::BeginRename }).unwrap();
    sync_repro_host(&mut bs);
    let open = bs.snap.clone();
    bs.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    sync_repro_host(&mut bs);
    check_layout_all_pairs(
        "brush_settings", Platform::Gtk, &open, &bs.snap, vp, false, Some(base),
        &[
            "Brush::FormButton", "Brush::FormLabel", "Brush::FormReadout", "Brush::FormSlider", "Brush::FormSurface",
            "Brush::Grip", "Brush::Menu", "Brush::NameField", "Panel::Brushes::Scrollbar", "Panel::Brushes::ToolChoice",
            "Panel::Brushes::ToolChoiceSet", "Panel::Toolbar::BrushSlider",
        ],
    );
}

#[test]
fn all_pairs_desktop_brush_library() {
    use layer_ui::BrushLibraryAction as LibAction;

    let base = desktop_base_kinds();
    let vp = [1440.0, 900.0];
    let mut lib = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    lib.apply_user([UiAction::Invoke { command: CommandId::BrushLibrary }]);
    let make_set = |h: &mut ReproHarness, name: &str| -> layer_ui::SetKey {
        h.session.dispatch(UiAction::BrushLibrary { action: LibAction::NewSet { tool: layer_ui::Tool::Brush } }).unwrap();
        let set = h.session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
        h.session.dispatch(UiAction::BrushLibrary { action: LibAction::RenameSet { set, name: name.into() } }).unwrap();
        h.session.dispatch(UiAction::BrushLibrary { action: LibAction::CopyBrushes { ids: [2u32].into(), destination: set, index: None } }).unwrap();
        set
    };
    let rocks = make_set(&mut lib, "Rocks");
    let waves = make_set(&mut lib, "Waves");
    lib.session.dispatch(UiAction::BrushLibrary { action: LibAction::NewLibrary { sets: vec![rocks, waves] } }).unwrap();
    let coast = lib.session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_library().unwrap();
    lib.session.dispatch(UiAction::BrushLibrary { action: LibAction::RenameLibrary { library: coast, name: "Coast".into() } }).unwrap();
    lib.session.dispatch(UiAction::BrushLibrary { action: LibAction::ReorderLibrary { library: coast, to_index: 0 } }).unwrap();
    for name in ["Meadow", "Stone", "Driftwood", "Basalt"] {
        let _ = make_set(&mut lib, name);
    }
    lib.session.dispatch(UiAction::BrushLibrary { action: LibAction::SelectSet { set: rocks } }).unwrap();
    lib.session.dispatch(UiAction::BrushLibrary { action: LibAction::BeginRenameSet { set: rocks } }).unwrap();
    sync_repro_host(&mut lib);
    let open = lib.snap.clone();
    lib.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    sync_repro_host(&mut lib);
    check_layout_all_pairs(
        "brush_library", Platform::Gtk, &open, &lib.snap, vp, false, Some(base),
        &[
            "Brush::LibraryHeading", "Brush::LibraryRename", "Brush::LibraryRow", "Brush::LibrarySet",
            "Brush::Grip", "Overlay::DialogBody", "Panel::Brushes::Splitter", "Panel::Brushes::ToolChoiceSet",
        ],
    );
}

#[test]
fn all_pairs_desktop_filters_and_tools() {
    use layer_core::{Document, color::SampleDepth};
    use layer_ui::{CustomizationAction, Panel, ProofMode, ToolOption};

    let base = desktop_base_kinds();

    let mut grad = make_desktop_pair_harness();
    grad.apply_user([UiAction::Invoke { command: CommandId::Gradient }]);
    sync_repro_host(&mut grad);
    let open = grad.snap.clone();
    grad.apply_user([UiAction::Invoke { command: CommandId::ZenMode }]);
    sync_repro_host(&mut grad);
    check_layout_all_pairs(
        "gradient", Platform::Gtk, &open, &grad.snap, DESKTOP_PAIR_VP, false, Some(base),
        &["Bar::ToolSettings::GradientBar", "Panel::ToolSettings::GradientBar"],
    );

    let mut curves = make_desktop_pair_harness();
    curves.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }]);
    if let Some(layer) = curves.snap.document.layer_properties.layer
        && let Some(key) = curves.snap.document.layer_properties.controls.iter().find(|c| c.kind == layer_ui::PropertyKind::Curve).map(|c| c.key.clone())
    {
        curves.session.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key, value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
        }).unwrap();
    }
    curves.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
    if let Some((layer, key)) = curves.session.state().settings_bar.as_ref().and_then(|b| b.items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.kind == layer_ui::PropertyKind::Curve => Some((*layer, control.key.clone())),
        _ => None,
    })) {
        curves.session.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key, value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
        }).unwrap();
    }
    sync_repro_host(&mut curves);
    let open = curves.snap.clone();
    curves.apply_user([UiAction::Invoke { command: CommandId::ZenMode }]);
    sync_repro_host(&mut curves);
    check_layout_all_pairs(
        "curves", Platform::Gtk, &open, &curves.snap, DESKTOP_PAIR_VP, false, Some(base),
        &["Bar::ToolSettings::CurvePlot", "Panel::Properties::CurvePlot", "Panel::Properties::Scrollbar"],
    );

    let mut levels = make_desktop_pair_harness();
    levels.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
    sync_repro_host(&mut levels);
    let open = levels.snap.clone();
    levels.apply_user([UiAction::Invoke { command: CommandId::ZenMode }]);
    sync_repro_host(&mut levels);
    check_layout_all_pairs(
        "levels", Platform::Gtk, &open, &levels.snap, DESKTOP_PAIR_VP, false, Some(base),
        &["Bar::ToolSettings::LevelsPlot"],
    );

    let mut paper = make_desktop_pair_harness();
    paper.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } }]);
    sync_repro_host(&mut paper);
    let open = paper.snap.clone();
    paper.apply_user([UiAction::Invoke { command: CommandId::ZenMode }]);
    sync_repro_host(&mut paper);
    check_layout_all_pairs(
        "paper_dial", Platform::Gtk, &open, &paper.snap, DESKTOP_PAIR_VP, false, Some(base),
        &["Panel::Properties::NumericDial", "Panel::Properties::Scrollbar"],
    );

    let mut tonal = make_desktop_pair_harness();
    tonal.session.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
    tonal.session.dispatch(UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 7 } }).unwrap();
    tonal.session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings {
            key: "select/tonal".into(),
            entries: vec![
                layer_ui::BarEntry { id: "selection-mode".into(), visible: true },
                layer_ui::BarEntry { id: "tonal-tones".into(), visible: true },
                layer_ui::BarEntry { id: "tonal".into(), visible: true },
                layer_ui::BarEntry { id: "tonal_softness".into(), visible: true },
            ],
        },
    }).unwrap();
    sync_repro_host(&mut tonal);
    let open = tonal.snap.clone();
    tonal.apply_user([UiAction::Invoke { command: CommandId::ZenMode }]);
    sync_repro_host(&mut tonal);
    check_layout_all_pairs(
        "tonal_range", Platform::Gtk, &open, &tonal.snap, DESKTOP_PAIR_VP, false, Some(base),
        &["Bar::ToolSettings::NumericRange", "Panel::ToolSettings::NumericRange"],
    );

    let proof_vp = [1600.0, 1200.0];
    let mut doc = Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let color = doc.composition().color;
    let mut proof_session = UiSession::new(DummyRenderer { color, ..Default::default() }, doc, [1600, 1200], Platform::Gtk).unwrap();
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let capture = WorkspaceCapture::from_template(&layout).unwrap();
    let _ = proof_session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
    let _ = proof_session.finish_workspace_startup();
    proof_session.set_host_attention(true);
    proof_session.set_viewport(proof_vp, [1600, 1200]).unwrap();
    proof_session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true } }).unwrap();
    let group = proof_session.state().workspace.layout.panel_group(Panel::Proof).unwrap();
    proof_session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Proof }).unwrap();
    proof_session.select_proof_mode(ProofMode::Sdr).unwrap();
    let open = apply_host_measurements(&mut proof_session, proof_vp, 1.0, 1);
    proof_session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: false } }).unwrap();
    let closed = apply_host_measurements(&mut proof_session, proof_vp, 1.0, 2);
    check_layout_all_pairs(
        "proof_dial", Platform::Gtk, &open, &closed, proof_vp, false, Some(base),
        &["Panel::Proof::ProofDial", "Panel::Proof::ProofMode", "Panel::Proof::Slider", "Panel::Toolbar::BrushSlider"],
    );
}

#[test]
fn all_pairs_desktop_dialogs() {
    use layer_ui::{Localizer, ManagerAction, ManagerButton, ManagerCopy, ManagerPage, PreferenceAction, SettingsPage, SwitcherEdit, UiLanguage, WorkspacePin, WorkspaceRow, WorkspaceView, STARTER_QUICK_MENU_ID};

    let base = desktop_base_kinds();

    let mut new_doc = make_desktop_pair_harness();
    new_doc.apply_user([
        UiAction::Invoke { command: CommandId::NewDocument },
        UiAction::OpenNewDrawing { screen: None, untitled: 2 },
    ]);
    sync_repro_host(&mut new_doc);
    let open = new_doc.snap.clone();
    let closed = make_desktop_pair_harness().snap.clone();
    check_layout_all_pairs(
        "new_drawing_dialog", Platform::Gtk, &open, &closed, DESKTOP_PAIR_VP, false, Some(base),
        &["Dialog::FormButton", "Dialog::FormField", "Overlay::DialogBody", "Overlay::DialogCard", "Overlay::DialogScrim"],
    );

    let loc = Localizer::shared(UiLanguage::English);
    let row = |id: &str, title: &str, pinned: bool| WorkspaceRow {
        id: id.into(),
        title: title.into(),
        subtitle: String::new(),
        current: false,
        actions: Vec::new(),
        options: vec![
            ManagerButton { label: ManagerAction::Rename(id.into()).label(&loc), action: ManagerAction::Rename(id.into()), enabled: true, primary: false },
            ManagerButton { label: ManagerAction::Delete(id.into()).label(&loc), action: ManagerAction::Delete(id.into()), enabled: true, primary: false },
        ],
        pin: Some(WorkspacePin { label: "Show in Top Bar".into(), icon: "pin".into(), selected: pinned, enabled: true, edit: SwitcherEdit::Toggle { id: id.into() } }),
    };
    let mut wm_snap = (*closed).clone();
    wm_snap.workspace_manager = Some(Arc::new(WorkspaceView {
        ready: true,
        id: Some("painter".into()),
        page: Some(ManagerPage::Workspaces),
        dialog: Some(ManagerPage::Workspaces.dialog()),
        title: "Workspaces".into(),
        rows: vec![row("painter", "Painter", true), row("photo", "Photo", false)],
        order: vec!["painter".into(), "photo".into()],
        selected: Some("photo".into()),
        primary: "Switch".into(),
        enabled: true,
        copy: ManagerCopy::new(&loc),
        ..Default::default()
    }));
    check_layout_all_pairs(
        "workspace_manager_dialog", Platform::Gtk, &Arc::new(wm_snap), &closed, DESKTOP_PAIR_VP, false, Some(base),
        &["Dialog::FormButton", "Dialog::FormReorderGrip", "Overlay::DialogBody", "Overlay::DialogCard", "Overlay::DialogScrim"],
    );

    let mut qm = make_desktop_pair_harness();
    qm.apply_user([
        UiAction::OpenSettings { page: SettingsPage::QuickMenus },
        UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } },
    ]);
    sync_repro_host(&mut qm);
    let open = qm.snap.clone();
    check_layout_all_pairs(
        "quick_menus_dialog", Platform::Gtk, &open, &closed, DESKTOP_PAIR_VP, false, Some(base),
        &["Dialog::FormButton", "Dialog::FormCardDrag", "Overlay::DialogBody", "Overlay::DialogCard", "Overlay::DialogScrim"],
    );

    let mut ce = make_desktop_pair_harness();
    ce.session.dispatch(UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }).unwrap();
    let request = ce.session.state().requests.iter()
        .find(|r| matches!(r.kind, layer_ui::HostRequestKind::ColorSlot { .. }))
        .expect("color slot request").id;
    ce.apply_user([UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request } }]);
    sync_repro_host(&mut ce);
    let open = ce.snap.clone();
    check_layout_all_pairs(
        "color_editor_dialog", Platform::Gtk, &open, &closed, DESKTOP_PAIR_VP, false, Some(base),
        &["Dialog::FormButton", "Dialog::FormField", "Dialog::FormScrubField", "Dialog::FormSurface", "Overlay::DialogBody", "Overlay::DialogCard", "Overlay::DialogScrim"],
    );
}

#[test]
fn all_pairs_phone_canvas() {
    use layer_ui::{Panel, PhoneAction};

    let mut phone = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
    sync_repro_host(&mut phone);
    let open = phone.snap.clone();
    phone.apply_user([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    sync_repro_host(&mut phone);
    check_layout_all_pairs(
        "phone_canvas", Platform::Android, &open, &phone.snap, PHONE_PAIR_VP, false, None,
        &["Phone::Grid", "Phone::Slider", "Phone::SliderTrack", "Phone::Tile", "Phone::Title", "Phone::WindowControl"],
    );
}

#[test]
fn all_pairs_phone_sheets() {
    use layer_ui::{ApplicationMenu, MenuPageId, Panel, PenInput, PhoneAction};

    let base = phone_canvas_base_kinds();

    let mut phone_menu = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
    phone_menu.apply_user([
        UiAction::Phone { action: PhoneAction::Menu },
        UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::Application(ApplicationMenu::Window), menu: None } },
    ]);
    sync_repro_host(&mut phone_menu);
    let open = phone_menu.snap.clone();
    phone_menu.apply_user([UiAction::Phone { action: PhoneAction::Menu }]);
    sync_repro_host(&mut phone_menu);
    check_layout_all_pairs(
        "phone_menu", Platform::Android, &open, &phone_menu.snap, PHONE_PAIR_VP, false, Some(base),
        &["PhoneMenu::Back", "PhoneMenu::Body", "PhoneMenu::Grip", "PhoneMenu::Page", "PhoneMenu::Row", "PhoneMenu::Strip"],
    );

    let mut phone_drawer = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
    phone_drawer.apply_user([
        UiAction::Invoke { command: CommandId::AddLayer },
        UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } },
    ]);
    sync_repro_host(&mut phone_drawer);
    let open = phone_drawer.snap.clone();
    phone_drawer.apply_user([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
    sync_repro_host(&mut phone_drawer);
    check_layout_all_pairs(
        "phone_drawer", Platform::Android, &open, &phone_drawer.snap, PHONE_PAIR_VP, false, Some(base),
        &["Panel::Layers::EyeSweep", "Panel::Layers::LayerRow", "Panel::Layers::NumericReadout", "Panel::Layers::Slider", "Workspace::DrawerBody", "Workspace::PhoneSheetGrip"],
    );

    let mut phone_bs = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
    phone_bs.apply_user([
        UiAction::SelectBrush { id: 2 },
        UiAction::Invoke { command: CommandId::EditBrush },
        UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } },
    ]);
    if !phone_bs.snap.brush_settings.as_ref().is_some_and(|v| v.pen.active.iter().any(|a| a.input == PenInput::Pressure && a.expanded)) {
        if phone_bs.snap.brush_settings.as_ref().is_some_and(|v| v.pen.active.iter().any(|a| a.input == PenInput::Pressure)) {
            phone_bs.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Pressure } }).unwrap();
        } else {
            phone_bs.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Pressure } }).unwrap();
        }
    }
    phone_bs.session.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
    }).unwrap();
    sync_repro_host(&mut phone_bs);
    let open = phone_bs.snap.clone();
    phone_bs.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    sync_repro_host(&mut phone_bs);
    check_layout_all_pairs(
        "phone_brush_settings", Platform::Android, &open, &phone_bs.snap, PHONE_PAIR_VP, true, Some(base),
        &["Brush::FormButton", "Brush::FormSurface", "Brush::Grip", "Brush::Menu", "Overlay::DialogBody", "Overlay::EdgeSheetBody"],
    );
}

#[test]
fn brush_size_preview_swipe_survives_mouse_press_on_slider_knob() {
    use crate::panels::toolbar::BRUSH_PREVIEW_KEY;
    use layer_ui_kit::components::{brush_slider::BrushSliderGeometry, number_row::resolve_slider_fill_and_text};

    for mouse_first in [true, false] {
        let vp = [1440.0, 900.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        let (size_r, track_offset, vertical, numeric, value) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), track_offset, vertical, numeric, value, .. } => {
                    Some((*r, *track_offset, *vertical, numeric.clone(), *value))
                }
                _ => None,
            }).flatten()
        }).expect("toolbar Size slider");
        let geom = BrushSliderGeometry::for_tile_hit(size_r, track_offset.translate(size_r.x, size_r.y), vertical);
        let fill = resolve_slider_fill_and_text(&numeric, value).0;
        let knob = ReproHarness::center(geom.thumb_rect_at(fill));

        routing_mouse(&mut h, PointerPhase::Down, knob);
        routing_mouse(&mut h, PointerPhase::Up, knob);
        sync_repro_host(&mut h);
        let preview_rect = |h: &ReproHarness| panel_rect(h, |_, part, r| {
            matches!(part, PanelPart::Local { key } if *key == BRUSH_PREVIEW_KEY).then_some(r)
        });
        let card = preview_rect(&h).expect("tapping Size knob must open preview card");
        let [px, py] = ReproHarness::center(card);
        let half = [px - 22.0, py];
        let closed = [px - 56.0, py];

        routing_touch(&mut h, 1, PointerPhase::Down, [px, py]);
        routing_touch(&mut h, 1, PointerPhase::Move, [px - 10.0, py]);
        routing_touch(&mut h, 1, PointerPhase::Move, half);
        h.build();

        let mouse_down = routing_mouse(&mut h, PointerPhase::Down, knob);
        assert!(mouse_down.is_empty(), "mouse_first={mouse_first}: pressing knob while preview swipe is held must not start slider: {mouse_down:?}");
        h.build();
        assert!(preview_rect(&h).is_some(), "mouse_first={mouse_first}: preview card must remain open while finger holds swipe");

        routing_touch(&mut h, 1, PointerPhase::Move, closed);
        release_both(&mut h, mouse_first, knob, closed);
        h.build();
        assert!(
            preview_rect(&h).is_none(),
            "mouse_first={mouse_first}: finishing the finger swipe after mouse pressed the knob must close the preview card"
        );
    }
}

#[test]
fn press_id_calibration_curve_takes_finger_while_mouse_holds_grip_after_escape() {
    use crate::{calibration::CalibrationItem, dialogs::DialogItem, header::HeaderPart};
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    let open = |h: &mut ReproHarness| {
        h.session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
        sync_repro_host(h);
        (
            ReproHarness::center(form_rect(h, DialogItem::Calibration(CalibrationItem::Curve), FormTarget::Surface).expect("pressure curve")),
            ReproHarness::center(form_rect(h, DialogItem::Calibration(CalibrationItem::Grip), FormTarget::Activate).expect("calibration grip")),
        )
    };
    let ([cx, cy], _) = open(&mut h);
    routing_mouse(&mut h, PointerPhase::Down, [cx, cy]);
    assert!(!routing_mouse(&mut h, PointerPhase::Move, [cx + 10.0, cy - 20.0]).is_empty(), "mouse drags the curve");
    escape(&mut h);
    assert!(h.snap.pressure_calibration.is_none(), "Escape closes calibration");
    let menu = header_points(&h, |part| matches!(part, HeaderPart::MenuButton(_)))[0];
    routing_touch(&mut h, 1, PointerPhase::Down, menu);
    routing_touch(&mut h, 1, PointerPhase::Up, menu);
    routing_mouse(&mut h, PointerPhase::Up, [cx + 10.0, cy - 20.0]);
    h.host.close_menu_popup();

    let ([cx, cy], grip) = open(&mut h);
    routing_mouse(&mut h, PointerPhase::Down, grip);
    let mut taken = routing_touch(&mut h, 2, PointerPhase::Down, [cx, cy]);
    taken.extend(routing_touch(&mut h, 2, PointerPhase::Move, [cx + 10.0, cy - 20.0]));
    assert!(!taken.is_empty(), "finger on curve must not be refused while mouse holds grip: {taken:?}");
    routing_touch(&mut h, 2, PointerPhase::Up, [cx + 10.0, cy - 20.0]);
    routing_mouse(&mut h, PointerPhase::Up, grip);
    assert!(!h.host.has_pointer_capture());
}

#[test]
fn press_id_title_bar_chip_lifts_with_finger_while_mouse_holds_done_after_unconfirmed_drop() {
    use crate::header::HeaderPart;

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 800.0], WorkspacePreset::Illustrator);
    h.session.dispatch(layer_ui::HeaderAction::Edit { editing: true }.action()).unwrap();
    sync_repro_host(&mut h);
    let chips = header_points(&h, |part| matches!(part, HeaderPart::EditorChip(_)));
    let done = header_points(&h, |part| matches!(part, HeaderPart::EditorDone))[0];
    let bar = h.host.latest_layout().header_geometry.as_ref().unwrap().zones[1];
    let bar = [bar.x + bar.width * 0.5, bar.y + bar.height * 0.5];

    routing_mouse(&mut h, PointerPhase::Down, chips[0]);
    routing_mouse(&mut h, PointerPhase::Move, [chips[0][0], chips[0][1] - 30.0]);
    routing_mouse(&mut h, PointerPhase::Move, bar);
    let first_drop = routing_mouse(&mut h, PointerPhase::Up, bar);
    assert!(!first_drop.is_empty(), "mouse drops the first chip on the title bar");

    routing_mouse(&mut h, PointerPhase::Down, done);
    routing_touch(&mut h, 1, PointerPhase::Down, chips[1]);
    routing_touch(&mut h, 1, PointerPhase::Move, [chips[1][0], chips[1][1] - 30.0]);
    routing_touch(&mut h, 1, PointerPhase::Move, bar);
    let second_drop = routing_touch(&mut h, 1, PointerPhase::Up, bar);
    assert!(!second_drop.is_empty(), "finger must lift and drop a second chip while mouse holds Done: {second_drop:?}");
    routing_mouse(&mut h, PointerPhase::Up, done);
    assert!(!h.host.has_pointer_capture());
}

#[test]
fn escape_in_floating_brush_library_cancels_both_row_drag_and_window_grip() {
    use crate::{brush_library::LibraryItem, brush_settings::BrushItem, dialogs::DialogItem};
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    h.session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    sync_repro_host(&mut h);
    let initial_bounds = h.snap.brush_settings.as_ref().unwrap().bounds;
    let first_brush = h.snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[0].id;
    let row = ReproHarness::center(
        form_rect(&h, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(first_brush))), FormTarget::Activate)
            .expect("brush row"),
    );
    let initial_grip = form_rect(&h, DialogItem::Brush(BrushItem::Grip), FormTarget::Activate).expect("brush library grip");
    let grip = ReproHarness::center(initial_grip);

    routing_mouse(&mut h, PointerPhase::Down, row);
    routing_mouse(&mut h, PointerPhase::Move, [row[0], row[1] + 40.0]);
    routing_touch(&mut h, 1, PointerPhase::Down, grip);
    let grip_moved = routing_touch(&mut h, 1, PointerPhase::Move, [grip[0] + 80.0, grip[1] + 40.0]);
    assert!(
        grip_moved.iter().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Move, .. } })),
        "finger must drag the floating Brush Library window: {grip_moved:?}"
    );
    h.build();

    let key = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
    h.now += 10 * MS;
    let esc_actions: Vec<UiAction> = h.host.key_event(&key, h.now).into_ui_actions().collect();
    for action in &esc_actions {
        h.dispatch_user(action.clone());
    }
    sync_repro_host(&mut h);
    assert!(
        esc_actions.iter().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Cancel, .. } })),
        "Escape must send a real Cancel to the held floating window grip: {esc_actions:?}"
    );
    assert_eq!(h.snap.brush_settings.as_ref().unwrap().bounds, initial_bounds, "window bounds stay at start after Escape");
    assert_eq!(
        form_rect(&h, DialogItem::Brush(BrushItem::Grip), FormTarget::Activate).expect("restored grip"),
        initial_grip,
        "Escape must return the floating Brush Library window to its starting position"
    );

    let after_move = routing_touch(&mut h, 1, PointerPhase::Move, [grip[0] + 120.0, grip[1] + 60.0]);
    let after_up = routing_touch(&mut h, 1, PointerPhase::Up, [grip[0] + 120.0, grip[1] + 60.0]);
    let mouse_up = routing_mouse(&mut h, PointerPhase::Up, [row[0], row[1] + 40.0]);
    assert!(after_move.is_empty() && after_up.is_empty() && mouse_up.is_empty(),
        "released drags must emit nothing after Escape: move={after_move:?} up={after_up:?} mouse_up={mouse_up:?}");
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag() && !h.host.has_held_window_grip(), "nothing left held after Escape");
}

#[test]
fn closed_bubble_dragged_and_returned_while_header_pull_held_stays_closed() {
    use layer_ui::{BubbleAction, BubbleGrab, HeaderAction, HeaderItem, HeaderZone, Panel, ToolbarControl};
    use layer_ui_kit::components::header::mounted::HeaderPart;

    let vp = [1600.0, 1000.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left,
        before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
    }.action()).unwrap();
    h.session.dispatch(HeaderAction::Add {
        zone: HeaderZone::Left,
        before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } },
    }.action()).unwrap();
    let layers_header_id = h.session.state().workspace.layout.header.zones[HeaderZone::Left.index()].last().unwrap().id;
    for (phase, pos) in [
        (ContactPhase::Down, [120.0, 200.0]),
        (ContactPhase::Move, [720.0, 480.0]),
        (ContactPhase::Up, [720.0, 480.0]),
    ] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag {
                grab: BubbleGrab::Header { id: layers_header_id },
                phase,
                position: pos,
                viewport: vp,
                velocity: None,
                drop_under: layer_ui::DropSurface::Canvas,
            },
        });
    }
    sync_repro_host(&mut h);
    let layers_id = h.snap.bubbles.iter().find(|b| b.view.kind == layer_ui::BubbleKind::Layers).expect("Layers bubble").view.id;
    if h.snap.bubbles.iter().find(|b| b.view.id == layers_id).unwrap().view.card.is_some() {
        h.session.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: layers_id } }).unwrap();
        sync_repro_host(&mut h);
    }
    assert!(h.snap.bubbles.iter().find(|b| b.view.id == layers_id).unwrap().view.card.is_none(), "Layers bubble starts closed");

    let header_fill = header_points(&h, |p| matches!(p, HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }, .. }))[0];
    let face_center = h.snap.bubble_placements.iter().find(|p| p.id == layers_id).unwrap().center;

    routing_touch(&mut h, 1, PointerPhase::Down, header_fill);
    routing_touch(&mut h, 1, PointerPhase::Move, [header_fill[0], header_fill[1] + 24.0]);
    routing_touch(&mut h, 1, PointerPhase::Move, [header_fill[0], header_fill[1] + 180.0]);
    assert!(h.host.has_active_drag(), "finger holds pulled header tool");

    routing_mouse(&mut h, PointerPhase::Down, face_center);
    routing_mouse(&mut h, PointerPhase::Move, [face_center[0] + 120.0, face_center[1] + 40.0]);
    routing_mouse(&mut h, PointerPhase::Move, face_center);
    let up_actions = routing_mouse(&mut h, PointerPhase::Up, face_center);
    assert!(
        !up_actions.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Tap { .. } })),
        "dragging closed bubble away and back while another pull is held must not Tap: {up_actions:?}"
    );
    assert!(
        h.snap.bubbles.iter().find(|b| b.view.id == layers_id).unwrap().view.card.is_none(),
        "Layers bubble must stay closed"
    );

    routing_mouse(&mut h, PointerPhase::Down, face_center);
    routing_mouse(&mut h, PointerPhase::Move, [face_center[0] + 10.0, face_center[1]]);
    routing_mouse(&mut h, PointerPhase::Move, face_center);
    let inside_up = routing_mouse(&mut h, PointerPhase::Up, face_center);
    assert!(
        !inside_up.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Tap { .. } })),
        "dragging past slop inside bubble face and back while another pull is held must not Tap: {inside_up:?}"
    );

    routing_touch(&mut h, 1, PointerPhase::Up, [header_fill[0], header_fill[1] + 180.0]);
    sync_repro_host(&mut h);
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag());
}

#[test]
fn mouse_tool_set_divider_or_set_row_drag_carries_on_while_finger_taps_other_control() {
    use layer_ui::{BrushLibraryAction as LibAction, CustomizationAction, Panel};

    let vp = [1440.0, 900.0];
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let finger = PointerSource::Touch { id: 1 };

    let setup = || {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Invoke { command: CommandId::BrushLibrary }]);
        for name in ["Rocks", "Waves", "Meadow", "Stone", "Driftwood", "Basalt"] {
            h.session.dispatch(UiAction::BrushLibrary { action: LibAction::NewSet { tool: layer_ui::Tool::Brush } }).unwrap();
            let set = h.session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
            h.session.dispatch(UiAction::BrushLibrary { action: LibAction::RenameSet { set, name: name.into() } }).unwrap();
            h.session.dispatch(UiAction::BrushLibrary { action: LibAction::CopyBrushes { ids: [2u32].into(), destination: set, index: None } }).unwrap();
        }
        h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);
        h
    };

    let find_swap = |h: &ReproHarness| -> [f32; 2] {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
            layout.parts.with_panel(hit, |panel, part| match part {
                PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. }
                    if panel == Panel::Color && matches!(action.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap }) =>
                {
                    Some(ReproHarness::center(r))
                }
                _ => None,
            }).flatten()
        }).expect("Color panel Swap button")
    };

    {
        let mut h = setup();
        let (divider, splitter) = {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::Splitter { splitter, .. } if panel == Panel::Brushes => Some((r, *splitter)),
                    _ => None,
                }).flatten()
            }).expect("Tool Set rows divider")
        };
        let swap_pos = find_swap(&h);
        let start = ReproHarness::center(divider);
        let dir = (if splitter.value > splitter.range[0] { -1.0 } else { 1.0 }) * splitter.pitch.signum();
        let step = splitter.pitch.abs().max(20.0);
        let mid = [start[0], (start[1] + dir * step * 1.5).clamp(2.0, vp[1] - 2.0)];
        let end = [start[0], (start[1] + dir * step * 2.5).clamp(2.0, vp[1] - 2.0)];
        let mut now = 100 * MS;

        let dispatch = |h: &mut ReproHarness, src: PointerSource, phase: PointerPhase, pos: [f32; 2], now: &mut u64| -> Vec<UiAction> {
            *now += 10 * MS;
            let ev = PointerEvent::from_source(src, phase, pos, vp, *now).with_device_ns(*now);
            let acts: Vec<_> = h.host.dispatch_pointer(ev).into_ui_actions().collect();
            for a in &acts { let _ = h.session.dispatch(a.clone()); }
            acts
        };

        let mut row_commits = Vec::new();
        row_commits.extend(dispatch(&mut h, mouse, PointerPhase::Down, start, &mut now));
        row_commits.extend(dispatch(&mut h, mouse, PointerPhase::Move, mid, &mut now));
        assert!(h.host.has_active_drag(), "mouse must hold Tool Set divider");

        let mut tap_acts = dispatch(&mut h, finger, PointerPhase::Down, swap_pos, &mut now);
        tap_acts.extend(dispatch(&mut h, finger, PointerPhase::Up, swap_pos, &mut now));
        assert!(tap_acts.iter().any(|a| matches!(a.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap })),
            "finger tap on Swap must fire while mouse holds Tool Set divider: {tap_acts:?}");
        assert!(h.host.has_active_drag(), "Tool Set divider drag must survive finger tap");

        row_commits.extend(dispatch(&mut h, mouse, PointerPhase::Move, end, &mut now));
        let up_acts = dispatch(&mut h, mouse, PointerPhase::Up, end, &mut now);
        row_commits.extend(up_acts);

        let set_rows: Vec<_> = row_commits.iter().filter(|a| matches!(a.unscoped(), UiAction::Customize { action: CustomizationAction::SetToolSetRows { panel: Panel::Brushes, .. } })).collect();
        assert_eq!(set_rows.len(), 1, "Tool Set divider drag must commit SetToolSetRows once on lift: {row_commits:?}");
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "divider drag must end cleanly on lift");
    }

    {
        let mut h = setup();
        let set_chips: Vec<ctk_scene::Rect> = {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().filter_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::ToolChoice { grab, .. }
                        if panel == Panel::Brushes && layer_ui_kit::components::row_drag::choice_pickup(*grab) == ctk::Pickup::Hold =>
                    {
                        Some(r)
                    }
                    _ => None,
                }).flatten()
            }).collect()
        };
        assert!(set_chips.len() >= 2, "expected at least two movable set chips in Tool Set panel");
        let swap_pos = find_swap(&h);
        let first = ReproHarness::center(set_chips[0]);
        let target_rect = *set_chips.last().unwrap();
        let mid = [target_rect.x + target_rect.width * 0.5, target_rect.y + target_rect.height * 0.5];
        let end = [target_rect.max_x() - 4.0, target_rect.y + target_rect.height * 0.5];
        let mut now = 100 * MS;

        let dispatch = |h: &mut ReproHarness, src: PointerSource, phase: PointerPhase, pos: [f32; 2], now: &mut u64| -> Vec<UiAction> {
            *now += 10 * MS;
            let ev = PointerEvent::from_source(src, phase, pos, vp, *now).with_device_ns(*now);
            let acts: Vec<_> = h.host.dispatch_pointer(ev).into_ui_actions().collect();
            for a in &acts { let _ = h.session.dispatch(a.clone()); }
            acts
        };

        let mut drag_acts = dispatch(&mut h, mouse, PointerPhase::Down, first, &mut now);
        let due = h.host.next_timer_ns().expect("set row hold timer").max(now + ctk::LONG_PRESS_NS);
        now = due;
        let hold_acts: Vec<_> = h.host.tick_timers(now).into_ui_actions().collect();
        for a in &hold_acts { let _ = h.session.dispatch(a.clone()); }
        drag_acts.extend(hold_acts);
        drag_acts.extend(dispatch(&mut h, mouse, PointerPhase::Move, mid, &mut now));
        assert!(h.host.has_active_drag(), "mouse must carry set row after hold");

        let mut tap_acts = dispatch(&mut h, finger, PointerPhase::Down, swap_pos, &mut now);
        tap_acts.extend(dispatch(&mut h, finger, PointerPhase::Up, swap_pos, &mut now));
        assert!(tap_acts.iter().any(|a| matches!(a.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap })),
            "finger tap on Swap must fire while mouse carries set row: {tap_acts:?}");
        assert!(h.host.has_active_drag(), "set row drag must survive finger tap");

        drag_acts.extend(dispatch(&mut h, mouse, PointerPhase::Move, end, &mut now));
        drag_acts.extend(dispatch(&mut h, mouse, PointerPhase::Up, end, &mut now));

        let drops: Vec<_> = drag_acts.iter().filter(|a| matches!(a.unscoped(), UiAction::BrushLibrary { .. })).collect();
        assert_eq!(drops.len(), 1, "set row drag must emit one reorder action on lift: {drag_acts:?}");
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "set row drag must end cleanly on lift");
    }
}

#[test]
fn tap_on_other_brush_works_while_another_brush_is_dragged() {
    use layer_ui::{BubbleGrab, Panel, ToolVariant};
    use layer_ui_kit::components::form::FormTarget;

    let vp = [1440.0, 900.0];
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let finger = PointerSource::Touch { id: 1 };

    let dispatch = |h: &mut ReproHarness, src: PointerSource, phase: PointerPhase, pos: [f32; 2], now: &mut u64| -> Vec<UiAction> {
        *now += 10 * MS;
        let ev = PointerEvent::from_source(src, phase, pos, vp, *now).with_device_ns(*now);
        let acts: Vec<_> = h.host.dispatch_pointer(ev).into_ui_actions().collect();
        for a in &acts { let _ = h.session.dispatch(a.clone()); }
        acts
    };

    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        sync_repro_host(&mut h);
        let mut brushes: Vec<(u32, ctk_scene::Rect)> = {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().filter_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::ToolChoice { grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } }, .. }
                        if panel == Panel::Brushes => Some((*id, r)),
                    _ => None,
                }).flatten()
            }).collect()
        };
        brushes.sort_by(|a, b| a.1.y.total_cmp(&b.1.y).then_with(|| a.1.x.total_cmp(&b.1.x)));
        brushes.dedup_by_key(|(id, _)| *id);
        assert!(brushes.len() >= 3, "expected at least three visible presets in Tool Set panel");
        let (id_a, rect_a) = brushes[0];
        let (id_b, rect_b) = brushes[1];
        let (_, rect_c) = brushes[2];
        h.apply_user([UiAction::SelectBrush { id: id_a }]);
        sync_repro_host(&mut h);

        let pos_a = ReproHarness::center(rect_a);
        let pos_b = ReproHarness::center(rect_b);
        let pos_c = ReproHarness::center(rect_c);
        let mut now = 100 * MS;

        let _ = dispatch(&mut h, mouse, PointerPhase::Down, pos_a, &mut now);
        let _ = dispatch(&mut h, mouse, PointerPhase::Move, pos_c, &mut now);
        assert!(h.host.has_active_drag(), "mouse must hold Tool Set brush A drag");

        let mut tap_acts = dispatch(&mut h, finger, PointerPhase::Down, pos_b, &mut now);
        tap_acts.extend(dispatch(&mut h, finger, PointerPhase::Up, pos_b, &mut now));
        let chosen_b = tap_acts.iter().filter(|a| matches!(a.unscoped(), UiAction::SelectBrush { id } if *id == id_b)).count();
        assert_eq!(chosen_b, 1, "finger tap on brush B must choose B exactly once: {tap_acts:?}");
        assert!(h.host.has_active_drag(), "mouse brush A drag must stay active after finger tap on B");

        let up_acts = dispatch(&mut h, mouse, PointerPhase::Up, pos_c, &mut now);
        assert!(
            !up_acts.iter().any(|a| matches!(a.unscoped(), UiAction::SelectBrush { .. } | UiAction::BrushLibrary { .. })),
            "releasing brush A over C inside the list must not choose or move anything: {up_acts:?}"
        );
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "Tool Set brush drag must end cleanly on lift");
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Invoke { command: CommandId::BrushLibrary }]);
        sync_repro_host(&mut h);
        let mut rows: Vec<(u32, ctk_scene::Rect)> = {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().filter_map(|(&r, _, &hit)| {
                layout.parts.form_part(hit).and_then(|part| match (part.item, part.target) {
                    (
                        crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(
                            crate::brush_library::LibraryItem::Brush(id),
                        )),
                        FormTarget::Activate,
                    ) => Some((id, r)),
                    _ => None,
                })
            }).collect()
        };
        rows.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        rows.dedup_by_key(|(id, _)| *id);
        assert!(rows.len() >= 3, "expected at least three visible brush rows in Brush Library");
        let (id_a, rect_a) = rows[0];
        let (id_b, rect_b) = rows[1];
        let (_, rect_c) = rows[2];
        h.apply_user([UiAction::SelectBrush { id: id_a }]);
        sync_repro_host(&mut h);

        let pos_a = ReproHarness::center(rect_a);
        let pos_b = ReproHarness::center(rect_b);
        let pos_c = ReproHarness::center(rect_c);
        let mut now = 100 * MS;

        let _ = dispatch(&mut h, mouse, PointerPhase::Down, pos_a, &mut now);
        let _ = dispatch(&mut h, mouse, PointerPhase::Move, pos_c, &mut now);
        assert!(h.host.has_active_drag(), "mouse must hold library row A drag");

        let mut tap_acts = dispatch(&mut h, finger, PointerPhase::Down, pos_b, &mut now);
        tap_acts.extend(dispatch(&mut h, finger, PointerPhase::Up, pos_b, &mut now));
        let chosen_b = tap_acts.iter().filter(|a| matches!(a.unscoped(), UiAction::SelectBrush { id } if *id == id_b)).count();
        assert_eq!(chosen_b, 1, "finger tap on library row B must choose B exactly once: {tap_acts:?}");
        assert!(h.host.has_active_drag(), "library row A drag must stay active after finger tap on B");

        let _ = dispatch(&mut h, mouse, PointerPhase::Up, pos_c, &mut now);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "library row drag must end cleanly on lift");
    }
}

#[test]
fn finding_1_deferred_finger_opacity_drag_after_intervening_mouse_slider_finishes_at_25_percent() {
    use layer_ui::Panel;

    let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
    if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
        let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
    }
    h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    sync_repro_host(&mut h);

    let layer_id = h.snap.document.layer_tools.editing_layer.as_ref().expect("editing paint layer").id;
    let initial_opacity = h.session.state().layers.iter().find(|l| l.id == layer_id).expect("layer").opacity;
    assert!((initial_opacity - 1.0).abs() < 0.001, "expected layer opacity 100%, got {initial_opacity}");

    let (opacity_track, opacity_down, opacity_25) = {
        let layout = h.host.latest_layout();
        let (rect, track_offset) = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
            layout.parts.with_panel(hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::LayerOpacity(id), track_offset, .. }
                    if panel == Panel::Layers && *id == layer_id => Some((r, *track_offset)),
                _ => None,
            }).flatten()
        }).expect("Layers header opacity track");
        let track = track_offset.translate(rect.x, rect.y);
        let mid_y = track.y + track.height * 0.5;
        let down = [track.x + track.width * 0.5, mid_y];
        let to_25 = [track.x + track.width * 0.25, mid_y];
        let routed = layout.hits.routed_hit_scrolled(down, &[]).expect("hit opacity track at 50%");
        assert!(
            matches!(layout.parts.panel(routed.0.target), Some((Panel::Layers, PanelPart::Slider { id: crate::SliderId::LayerOpacity(id), .. })) if id == layer_id),
            "50% point must hit opacity track clear of readout"
        );
        (track, down, to_25)
    };
    assert!(opacity_track.width > 40.0, "opacity track wide enough for slop: {opacity_track:?}");

    let tool_slider_pt = {
        use ctk::NumberFieldPolicy;
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
            let (track_offset, frac) = layout.parts.with_panel(hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::ToolSetting(_), track_offset, numeric, value, .. }
                    if panel == Panel::ToolSettings =>
                {
                    let f = layer_ui_kit::components::number_row::NumericControlPolicy(numeric.clone()).fill_of(f64::from(*value));
                    Some((*track_offset, f.clamp(0.15, 0.85)))
                }
                _ => None,
            }).flatten()?;
            let track = track_offset.translate(r.x, r.y);
            let pt = [track.x + track.width * frac, track.y + track.height * 0.5];
            layout.hits.routed_hit_scrolled(pt, &[])
                .filter(|(routed, _)| routed.target == hit)
                .map(|_| pt)
        }).expect("enabled Tool Settings slider track")
    };

    let dispatch_all = |session: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome, label: &str| -> Vec<(ControlInput, bool)> {
        let mut results = Vec::new();
        for action in out.into_ui_actions() {
            if let UiAction::Control { ref input } = action {
                let change = session.dispatch(action.clone()).unwrap_or_else(|e| panic!("{label}: dispatch failed: {e:?}"));
                results.push((input.clone(), change.control_admitted));
            } else {
                let _ = session.dispatch(action);
            }
        }
        results
    };

    let finger = PointerSource::Touch { id: 1 };
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut now = 100 * MS;

    let d_finger = {
        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Down, opacity_down, DESKTOP_PAIR_VP, now).with_device_ns(now);
        dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Down on opacity")
    };
    assert!(d_finger.is_empty(), "finger Down on opacity track waits for tap or drag: {d_finger:?}");

    let d_mouse = {
        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Down, tool_slider_pt, DESKTOP_PAIR_VP, now).with_device_ns(now);
        dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Down on ToolSettings slider")
    };
    let u_mouse = {
        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Up, tool_slider_pt, DESKTOP_PAIR_VP, now).with_device_ns(now);
        dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Up on ToolSettings slider")
    };
    let mouse_cid = d_mouse.iter().find_map(|(inp, admitted)| match inp {
        ControlInput::Down { id, .. } => {
            assert!(*admitted, "mouse Down must be admitted");
            Some(*id)
        }
        _ => None,
    }).expect("mouse ToolSettings slider must emit ControlInput::Down");
    assert_eq!(mouse_cid.stream, crate::panels::STREAM_PANEL_SLIDER);
    assert!(u_mouse.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Up { id, .. } if *id == mouse_cid) && *admitted),
        "mouse Up must finish same ContactId");

    let m_finger = {
        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Move, opacity_25, DESKTOP_PAIR_VP, now).with_device_ns(now);
        dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Move on opacity")
    };
    let u_finger = {
        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Up, opacity_25, DESKTOP_PAIR_VP, now).with_device_ns(now);
        dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Up on opacity")
    };
    let opacity_cid = m_finger.iter().find_map(|(inp, _)| match inp {
        ControlInput::Down { id, .. } => Some(*id),
        _ => None,
    }).expect("finger drag on opacity track must emit ControlInput::Down");
    assert_eq!(opacity_cid.stream, crate::panels::STREAM_PANEL_SLIDER);
    assert!(
        opacity_cid.serial > mouse_cid.serial,
        "deferred opacity edit serial ({:?}) must be allocated after intervening mouse edit ({:?})",
        opacity_cid, mouse_cid
    );
    for (inp, admitted) in m_finger.iter().chain(&u_finger) {
        assert!(*admitted, "session dropped opacity edit input as stale: {inp:?}");
    }
    assert!(u_finger.iter().any(|(inp, _)| matches!(inp, ControlInput::Up { id, .. } if *id == opacity_cid)),
        "finger Up must finish opacity edit with matching ContactId");

    let final_opacity = h.session.state().layers.iter().find(|l| l.id == layer_id).expect("layer").opacity;
    assert!((final_opacity - 0.25).abs() < 0.02, "expected layer opacity ~25%, got {final_opacity}");
}

#[test]
fn every_edit_control_from_offers_numbers_its_edit_when_started_with_intervening_press() {
    use layer_ui::{CustomizationAction, Panel, PenInput, ToolOption};

    let make_desktop_brush = || {
        let mut h = make_desktop_pair_harness();
        h.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
        }
        sync_repro_host(&mut h);
        h
    };
    let make_brush_settings = || {
        let mut bs = ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Illustrator);
        bs.apply_user([
            UiAction::SelectBrush { id: 2 },
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } },
        ]);
        bs.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
        }).unwrap();
        sync_repro_host(&mut bs);
        bs
    };
    let make_gradient = || {
        let mut g = make_desktop_pair_harness();
        g.apply_user([UiAction::Invoke { command: CommandId::Gradient }]);
        sync_repro_host(&mut g);
        g
    };
    let make_curves = || {
        let mut c = make_desktop_pair_harness();
        c.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }]);
        if let Some(layer) = c.snap.document.layer_properties.layer
            && let Some(key) = c.snap.document.layer_properties.controls.iter().find(|k| k.kind == layer_ui::PropertyKind::Curve).map(|k| k.key.clone())
        {
            c.session.dispatch(UiAction::Effect {
                action: EffectAction::Set { layer, key, value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
            }).unwrap();
        }
        c.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
        if let Some((layer, key)) = c.session.state().settings_bar.as_ref().and_then(|b| b.items.iter().find_map(|item| match &item.option {
            ToolOption::Property { layer, control, .. } if control.kind == layer_ui::PropertyKind::Curve => Some((*layer, control.key.clone())),
            _ => None,
        })) {
            c.session.dispatch(UiAction::Effect {
                action: EffectAction::Set { layer, key, value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
            }).unwrap();
        }
        sync_repro_host(&mut c);
        c
    };
    let make_levels = || {
        let mut lv = make_desktop_pair_harness();
        lv.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
        sync_repro_host(&mut lv);
        lv
    };
    let make_paper = || {
        let mut p = make_desktop_pair_harness();
        p.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } }]);
        sync_repro_host(&mut p);
        p
    };
    let make_tonal = || {
        let mut t = make_desktop_pair_harness();
        t.session.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        t.session.dispatch(UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 7 } }).unwrap();
        t.session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetBarSettings {
                key: "select/tonal".into(),
                entries: vec![
                    layer_ui::BarEntry { id: "selection-mode".into(), visible: true },
                    layer_ui::BarEntry { id: "tonal-tones".into(), visible: true },
                    layer_ui::BarEntry { id: "tonal".into(), visible: true },
                    layer_ui::BarEntry { id: "tonal_softness".into(), visible: true },
                ],
            },
        }).unwrap();
        sync_repro_host(&mut t);
        t
    };
    let make_phone = || {
        let mut ph = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
        let mut ws = ph.session.state().workspace.clone();
        ws.layout.settings_presentation = Some(layer_ui::SettingsPresentation::FixedBar);
        ph.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        ph.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        if !ph.session.state().settings_bar.as_ref().is_some_and(|b| !b.items.is_empty()) {
            let _ = ph.session.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        sync_repro_host(&mut ph);
        ph
    };

    type Maker = (&'static str, Platform, [f32; 2], fn() -> ReproHarness);
    let layouts: &[Maker] = &[
        ("desktop_fill", Platform::Gtk, DESKTOP_PAIR_VP, make_desktop_pair_harness),
        ("desktop_brush", Platform::Gtk, DESKTOP_PAIR_VP, make_desktop_brush),
        ("brush_settings", Platform::Gtk, [1440.0, 900.0], make_brush_settings),
        ("gradient", Platform::Gtk, DESKTOP_PAIR_VP, make_gradient),
        ("curves", Platform::Gtk, DESKTOP_PAIR_VP, make_curves),
        ("levels", Platform::Gtk, DESKTOP_PAIR_VP, make_levels),
        ("paper_dial", Platform::Gtk, DESKTOP_PAIR_VP, make_paper),
        ("tonal_range", Platform::Gtk, DESKTOP_PAIR_VP, make_tonal),
        ("phone_canvas", Platform::Android, PHONE_PAIR_VP, make_phone),
    ];

    struct EditTarget {
        label: String,
        hit: ctk::LocalHit,
        pos: [f32; 2],
        move_mid: [f32; 2],
        move_end: [f32; 2],
        stream: u64,
        source: PointerSource,
        started_on_down: bool,
    }

    let send_and_dispatch = |h: &mut ReproHarness, vp: [f32; 2], source: PointerSource, phase: PointerPhase, pos: [f32; 2], now: &mut u64| -> Vec<(ControlInput, bool)> {
        *now += 10 * MS;
        let ev = PointerEvent::from_source(source, phase, pos, vp, *now).with_device_ns(*now);
        let out = h.host.dispatch_pointer(ev);
        let mut res = Vec::new();
        for action in out.into_ui_actions() {
            if let UiAction::Control { ref input } = action {
                let admitted = h.session.dispatch(action.clone()).is_ok_and(|c| c.control_admitted);
                res.push((input.clone(), admitted));
            } else {
                let _ = h.session.dispatch(action);
            }
        }
        res
    };

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let finger1 = PointerSource::Touch { id: 1 };
    let pen = PointerSource::Pen { tool_id: 2 };
    let mut completed_streams = std::collections::BTreeSet::new();
    let mut seen_cases = std::collections::HashSet::new();
    let mut expected_pairs = 0usize;
    let mut deferred_completed = 0usize;
    let mut direct_completed = 0usize;
    let mut failures = Vec::new();

    for &(layout_name, platform, vp, make_h) in layouts {
        let base_h = make_h();
        let samples = discover_mounted_part_kinds(platform, &base_h.snap, &base_h.snap, vp, false);
        let mut targets: Vec<EditTarget> = Vec::new();
        for sample in &samples {
            for &source in &[finger1, mouse] {
                let (mut probe_host, mut probe_now) = pair_test_host(platform, &base_h.snap, vp, false);
                let mut d = Vec::new();
                let mut m1 = Vec::new();
                let mut m2 = Vec::new();
                let mut u = Vec::new();
                for (phase, pos, dst) in [
                    (PointerPhase::Down, sample.pos, &mut d),
                    (PointerPhase::Move, sample.move_mid, &mut m1),
                    (PointerPhase::Move, sample.move_end, &mut m2),
                    (PointerPhase::Up, sample.move_end, &mut u),
                ] {
                    probe_now += 10 * MS;
                    let ev = PointerEvent::from_source(source, phase, pos, vp, probe_now).with_device_ns(probe_now);
                    dst.extend(probe_host.dispatch_pointer(ev).into_ui_actions().filter_map(|a| match a {
                        UiAction::Control { input } => Some(input),
                        _ => None,
                    }));
                }
                let down_id = d.iter().chain(&m1).chain(&m2).chain(&u).find_map(|inp| match inp {
                    ControlInput::Down { id, .. } => Some(*id),
                    _ => None,
                });
                let Some(cid) = down_id else { continue };
                let started_on_down = d.iter().any(|inp| matches!(inp, ControlInput::Down { .. }));
                let has_up = u.iter().chain(&m2).any(|inp| matches!(inp, ControlInput::Up { id, .. } if *id == cid));
                if !has_up {
                    failures.push(format!("{layout_name}/{} ({source:?}): probe started {cid:?} without matching Up", sample.label));
                    continue;
                }
                targets.push(EditTarget {
                    label: sample.label.clone(),
                    hit: sample.hit,
                    pos: sample.pos,
                    move_mid: sample.move_mid,
                    move_end: sample.move_end,
                    stream: cid.stream,
                    source,
                    started_on_down,
                });
            }
        }

        let probe_partner_while_a_down = |target: &EditTarget, other_source: PointerSource, p: [f32; 2], m: [f32; 2], e: [f32; 2]| -> bool {
            let (mut ph, mut pn) = pair_test_host(platform, &base_h.snap, vp, false);
            pn += 10 * MS;
            let a_ev = PointerEvent::from_source(target.source, PointerPhase::Down, target.pos, vp, pn).with_device_ns(pn);
            let _ = ph.dispatch_pointer(a_ev);
            let mut cid = None;
            let mut up = false;
            for (phase, pos) in [
                (PointerPhase::Down, p),
                (PointerPhase::Move, m),
                (PointerPhase::Move, e),
                (PointerPhase::Up, e),
            ] {
                pn += 10 * MS;
                let ev = PointerEvent::from_source(other_source, phase, pos, vp, pn).with_device_ns(pn);
                for a in ph.dispatch_pointer(ev).into_ui_actions() {
                    if let UiAction::Control { input } = a {
                        match input {
                            ControlInput::Down { id, .. } => cid = Some(id),
                            ControlInput::Up { id, .. } if cid == Some(id) => up = true,
                            _ => {}
                        }
                    }
                }
            }
            cid.is_some() && up
        };

        struct PartnerDrag { pos: [f32; 2], mid: [f32; 2], end: [f32; 2], same_stream: bool }

        let pick_partner = |target: &EditTarget, other_source: PointerSource| -> Option<PartnerDrag> {
            if let Some(other) = targets.iter().find(|o| o.stream == target.stream && o.hit != target.hit && probe_partner_while_a_down(target, other_source, o.pos, o.move_mid, o.move_end)) {
                return Some(PartnerDrag { pos: other.pos, mid: other.move_mid, end: other.move_end, same_stream: true });
            }
            let layout = base_h.host.latest_layout();
            if let Some(target_kind) = layout.hits.iter_owned().find_map(|(_, &owner, &hit)| {
                (hit == target.hit).then(|| part_kind(&layout.parts, owner, hit)).flatten().map(|(k, _)| k)
            }) {
                for (&r, &owner, &hit) in layout.hits.iter_owned() {
                    if hit == target.hit { continue; }
                    let Some((k, _)) = part_kind(&layout.parts, owner, hit) else { continue };
                    if k != target_kind { continue; }
                    let Some(pos) = uncovered_point_for_hit(layout, r, hit, vp) else { continue };
                    let dx = if r.width >= r.height { 16.0 } else { 0.0 };
                    let dy = if r.height > r.width { -16.0 } else { 0.0 };
                    let mid = [(pos[0] + dx * 0.5).clamp(2.0, vp[0] - 2.0), (pos[1] + dy * 0.5).clamp(2.0, vp[1] - 2.0)];
                    let end = [(pos[0] + dx).clamp(2.0, vp[0] - 2.0), (pos[1] + dy).clamp(2.0, vp[1] - 2.0)];
                    if probe_partner_while_a_down(target, other_source, pos, mid, end) {
                        return Some(PartnerDrag { pos, mid, end, same_stream: true });
                    }
                }
            }
            targets.iter()
                .find(|o| o.hit != target.hit && probe_partner_while_a_down(target, other_source, o.pos, o.move_mid, o.move_end))
                .map(|o| PartnerDrag { pos: o.pos, mid: o.move_mid, end: o.move_end, same_stream: false })
        };

        for target in &targets {
            if !seen_cases.insert((target.label.clone(), target.source.is_touch(), target.stream)) {
                continue;
            }
            expected_pairs += 1;
            let other_source = if target.source.is_touch() { mouse } else { pen };
            let Some(PartnerDrag { pos: inter_pos, mid: inter_mid, end: inter_end, same_stream }) = pick_partner(target, other_source) else {
                failures.push(format!("{layout_name}/{} ({:?}): no intervening edit partner found", target.label, target.source));
                continue;
            };
            let mut h = make_h();
            let mut now = 100 * MS;
            let a_down = send_and_dispatch(&mut h, vp, target.source, PointerPhase::Down, target.pos, &mut now);

            let mut b_events = send_and_dispatch(&mut h, vp, other_source, PointerPhase::Down, inter_pos, &mut now);
            for (phase, pos) in [(PointerPhase::Move, inter_mid), (PointerPhase::Move, inter_end), (PointerPhase::Up, inter_end)] {
                b_events.extend(send_and_dispatch(&mut h, vp, other_source, phase, pos, &mut now));
            }
            let Some(b_cid) = b_events.iter().find_map(|(inp, _)| match inp {
                ControlInput::Down { id, .. } => Some(*id),
                _ => None,
            }) else {
                failures.push(format!("{layout_name}/{} ({:?}, same_stream={same_stream}): intervening B emitted no ControlInput::Down", target.label, target.source));
                continue;
            };
            let b_up = b_events.iter().any(|(inp, _)| matches!(inp, ControlInput::Up { id, .. } if *id == b_cid));
            if !b_up {
                failures.push(format!("{layout_name}/{} ({:?}, same_stream={same_stream}): intervening B emitted no matching Up for {b_cid:?}", target.label, target.source));
                continue;
            }

            let mut a_tail = Vec::new();
            for (phase, pos) in [(PointerPhase::Move, target.move_mid), (PointerPhase::Move, target.move_end), (PointerPhase::Up, target.move_end)] {
                a_tail.extend(send_and_dispatch(&mut h, vp, target.source, phase, pos, &mut now));
            }

            let a_all: Vec<_> = a_down.iter().chain(&a_tail).collect();
            let a_cid = a_all.iter().find_map(|(inp, _)| match inp {
                ControlInput::Down { id, .. } => Some(*id),
                _ => None,
            });
            let Some(a_cid) = a_cid else {
                failures.push(format!("{layout_name}/{} ({:?}, same_stream={same_stream}): A emitted no ControlInput::Down after intervening B ({b_cid:?})", target.label, target.source));
                continue;
            };
            let a_up = a_all.iter().any(|(inp, _)| matches!(inp, ControlInput::Up { id, .. } if *id == a_cid));
            if !a_up {
                failures.push(format!("{layout_name}/{} ({:?}): A Up did not match Down {a_cid:?}: {a_all:?}", target.label, target.source));
                continue;
            }
            completed_streams.insert(a_cid.stream);
            if !target.started_on_down {
                deferred_completed += 1;
                if a_cid.serial <= b_cid.serial {
                    failures.push(format!(
                        "{layout_name}/{} ({:?}, same_stream={same_stream}): deferred edit got serial {} <= intervening edit serial {} (stream {} vs {})",
                        target.label, target.source, a_cid.serial, b_cid.serial, a_cid.stream, b_cid.stream
                    ));
                }
                let bar_rev_rebumped_on_main = layout_name == "desktop_fill" && target.label == "Bar::ToolSettings::NumericReadout";
                if !bar_rev_rebumped_on_main {
                    for (inp, admitted) in &a_all {
                        if !*admitted {
                            failures.push(format!(
                                "{layout_name}/{} ({:?}, same_stream={same_stream}): session rejected deferred edit input {inp:?} after B ({b_cid:?})",
                                target.label, target.source
                            ));
                        }
                    }
                }
            } else {
                direct_completed += 1;
                if b_cid.serial <= a_cid.serial {
                    failures.push(format!(
                        "{layout_name}/{} ({:?}): intervening edit B got serial {} <= earlier direct edit A serial {}",
                        target.label, target.source, b_cid.serial, a_cid.serial
                    ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "edit numbering failures ({deferred_completed} deferred, {direct_completed} direct of {expected_pairs} expected, streams={completed_streams:?}):\n{}",
        failures.join("\n")
    );
    assert_eq!(
        deferred_completed + direct_completed,
        expected_pairs,
        "every discovered edit pair must start and end both edits without skips"
    );
    for stream in [
        crate::panels::STREAM_PHONE_SLIDER,
        crate::panels::STREAM_TOOLBAR_SLIDER,
        crate::panels::STREAM_PANEL_SLIDER,
        crate::panels::STREAM_NUMERIC_CONTROL,
        crate::panels::STREAM_BRUSH_SLIDER,
        crate::panels::STREAM_BRUSH_CURVE,
        crate::panels::STREAM_GRADIENT,
        crate::panels::STREAM_CURVE,
        crate::panels::STREAM_LEVELS,
    ] {
        assert!(completed_streams.contains(&stream), "expected edit stream {stream} to complete a pair from mounted offers (completed {completed_streams:?})");
    }
    assert!(deferred_completed > 0 && direct_completed > 0, "expected both deferred ({deferred_completed}) and direct ({direct_completed}) completed pairs");
}

#[test]
fn finding_2_search_keeps_toolbar_size_drag_alive_with_and_without_swap_held() {
    use layer_ui::Panel;

    let dispatch_all = |session: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome, label: &str| -> Vec<(ControlInput, bool)> {
        let mut results = Vec::new();
        for action in out.into_ui_actions() {
            if let UiAction::Control { ref input } = action {
                let change = session.dispatch(action.clone()).unwrap_or_else(|e| panic!("{label}: dispatch failed: {e:?}"));
                results.push((input.clone(), change.control_admitted));
            } else {
                let _ = session.dispatch(action);
            }
        }
        results
    };

    for hold_swap in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);

        let initial_size = h.session.state().brush.diameter;
        let find_toolbar_slider = |h: &ReproHarness, want_size: bool| -> ctk_scene::Rect {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| match part {
                    PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. } if want_size => Some(r),
                    PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), .. } if !want_size => Some(r),
                    _ => None,
                }).flatten()
            }).expect("toolbar brush slider")
        };
        let size_rect = find_toolbar_slider(&h, true);
        let strength_rect = find_toolbar_slider(&h, false);
        let swap_pos = {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. }
                        if panel == Panel::Color && matches!(action.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap }) =>
                    {
                        Some(ReproHarness::center(r))
                    }
                    _ => None,
                }).flatten()
            }).expect("Color panel Swap button")
        };

        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let finger = PointerSource::Touch { id: 1 };
        let size_start = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.5];
        let size_mid = [size_start[0], size_rect.y + size_rect.height * 0.25];
        let size_end = [size_start[0], size_rect.y + size_rect.height * 0.15];
        let mut now = 100 * MS;

        if hold_swap {
            now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, PointerPhase::Down, swap_pos, DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Down on Swap");
            assert!(h.host.has_pointer_capture(), "Swap captures mouse");
        }

        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Down, size_start, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let d_size = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Down on Size");
        let size_cid = d_size.iter().find_map(|(inp, admitted)| match inp {
            ControlInput::Down { id, .. } if *admitted => Some(*id),
            _ => None,
        }).expect("Size Down admitted");

        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Move, size_mid, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let m1 = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Move on Size before search");
        assert!(m1.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Move { id, .. } if *id == size_cid) && *admitted),
            "hold_swap={hold_swap}: Size Move before search must be admitted");
        let mid_size = h.session.state().brush.diameter;
        assert!((mid_size - initial_size).abs() > 0.5, "hold_swap={hold_swap}: Size must visibly change before search ({initial_size} -> {mid_size})");

        h.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
        sync_repro_host(&mut h);
        assert!(h.snap.command_search.is_some(), "SearchCommands must be open");

        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Move, size_end, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let m2 = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Move on Size under search");
        assert!(m2.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Move { id, .. } if *id == size_cid) && *admitted),
            "hold_swap={hold_swap}: Size must keep dragging under search");

        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Up, size_end, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let u_size = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Up on Size under search");
        let ups: Vec<_> = u_size.iter().filter(|(inp, _)| matches!(inp, ControlInput::Up { id, .. } if *id == size_cid)).collect();
        assert_eq!(ups.len(), 1, "hold_swap={hold_swap}: lifting Size under search must deliver exactly one Up: {u_size:?}");
        assert!(ups[0].1, "hold_swap={hold_swap}: Size Up under search must be admitted by session");
        let committed_size = h.session.state().brush.diameter;
        assert!((committed_size - initial_size).abs() > 0.5, "hold_swap={hold_swap}: committed Size must differ from initial");

        if hold_swap {
            now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, PointerPhase::Up, [swap_pos[0] + 120.0, swap_pos[1]], DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Up away from Swap");
        }

        h.session.dispatch(UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close }).unwrap();
        sync_repro_host(&mut h);

        let str_start = [strength_rect.x + strength_rect.width * 0.5, strength_rect.y + strength_rect.height * 0.5];
        let str_end = [str_start[0], strength_rect.y + strength_rect.height * 0.25];
        for (phase, pos) in [(PointerPhase::Down, str_start), (PointerPhase::Move, str_end), (PointerPhase::Up, str_end)] {
            now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, phase, pos, DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "adjust Strength after search");
        }
        let after_strength_size = h.session.state().brush.diameter;
        assert!(
            (after_strength_size - committed_size).abs() < 0.01,
            "hold_swap={hold_swap}: adjusting Strength must not undo Size ({committed_size} -> {after_strength_size}, initial={initial_size})"
        );
    }
}

#[test]
fn finding_3_delayed_layer_menu_keeps_mouse_size_drag_and_ordinary_menu_cancels() {
    use crate::header::HeaderPart;
    use layer_ui::Panel;

    let dispatch_all = |session: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome, label: &str| -> Vec<(ControlInput, bool)> {
        let mut results = Vec::new();
        for action in out.into_ui_actions() {
            if let UiAction::Control { ref input } = action {
                let change = session.dispatch(action.clone()).unwrap_or_else(|e| panic!("{label}: dispatch failed: {e:?}"));
                results.push((input.clone(), change.control_admitted));
            } else {
                let _ = session.dispatch(action);
            }
        }
        results
    };

    for drag_before_receipt in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        sync_repro_host(&mut h);

        let initial_size = h.session.state().brush.diameter;
        let selected_layer = h.snap.document.layer_tools.editing_layer.as_ref().expect("selected paint layer").id;
        let (size_rect, strength_rect, grip_rect) = {
            let layout = h.host.latest_layout();
            let size_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)).flatten()
            }).expect("toolbar Size slider");
            let strength_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), .. }).then_some(r)).flatten()
            }).expect("toolbar Strength slider");
            let grip_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| match part {
                    PanelPart::LayerRow { id, geometry, .. } if *id == selected_layer => geometry.at_hit(r).grip,
                    _ => None,
                }).flatten()
            }).expect("selected layer row grip");
            (size_rect, strength_rect, grip_rect)
        };

        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let finger = PointerSource::Touch { id: 1 };
        let size_start = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.5];
        let size_mid = [size_start[0], size_rect.y + size_rect.height * 0.25];
        let size_end = [size_start[0], size_rect.y + size_rect.height * 0.15];
        let mut now = 100 * MS;

        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Down, size_start, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let d_size = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Down on Size");
        let size_cid = d_size.iter().find_map(|(inp, admitted)| match inp {
            ControlInput::Down { id, .. } if *admitted => Some(*id),
            _ => None,
        }).expect("mouse Size Down admitted");

        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Move, size_mid, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Move on Size");
        assert!((h.session.state().brush.diameter - initial_size).abs() > 0.5, "Size must change on mouse drag");

        let on_grip = [grip_rect.max_x() - 1.0, grip_rect.y + grip_rect.height * 0.5];
        let off_grip = [grip_rect.max_x() + 1.5, grip_rect.y + grip_rect.height * 0.5];
        let dragged_finger = [off_grip[0] + 32.0, off_grip[1]];
        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Down, on_grip, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Down on grip edge");
        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Move, off_grip, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger 2px off grip");

        let due = h.host.next_timer_ns().expect("hold timer armed").max(now + ctk::LONG_PRESS_NS);
        now = due;
        let hold_out = h.host.tick_timers(now);
        let requested_menu = hold_out.ui_actions().any(|a| matches!(a, UiAction::LayerContextMenu { target, .. } if target.layer == selected_layer));
        assert!(requested_menu, "drag_before_receipt={drag_before_receipt}: finger hold just off grip must request LayerContextMenu");
        let _ = dispatch_all(&mut h.session, hold_out, "dispatch LayerContextMenu");

        if drag_before_receipt {
            now += 10 * MS;
            let ev = PointerEvent::from_source(finger, PointerPhase::Move, dragged_finger, DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger 32px drag before receipt");
            sync_repro_host(&mut h);
            assert!(h.host.active_menu_popup().is_some(), "drag_before_receipt=true: delayed layer context menu must open");
        } else {
            sync_repro_host(&mut h);
            assert!(h.host.active_menu_popup().is_some(), "drag_before_receipt=false: delayed layer context menu must open");
            now += 10 * MS;
            let ev = PointerEvent::from_source(finger, PointerPhase::Move, dragged_finger, DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger 32px drag after receipt");
        }

        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Move, size_end, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let m2 = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Move on Size after layer menu receipt");
        assert!(m2.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Move { id, .. } if *id == size_cid) && *admitted),
            "drag_before_receipt={drag_before_receipt}: Size must keep dragging after delayed layer menu receipt");

        now += 10 * MS;
        let ev = PointerEvent::from_source(mouse, PointerPhase::Up, size_end, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let u_size = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "mouse Up on Size before closing menu");
        assert!(u_size.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Up { id, .. } if *id == size_cid) && *admitted),
            "drag_before_receipt={drag_before_receipt}: mouse Up on Size must commit with matching ContactId: {u_size:?}");
        let committed_size = h.session.state().brush.diameter;
        assert!((committed_size - initial_size).abs() > 0.5, "drag_before_receipt={drag_before_receipt}: committed Size must keep dragged value");

        now += 10 * MS;
        let ev = PointerEvent::from_source(finger, PointerPhase::Up, dragged_finger, DESKTOP_PAIR_VP, now).with_device_ns(now);
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "finger Up");
        dismiss_pair_ephemera(&mut h.host, &mut now);
        sync_repro_host(&mut h);

        let str_start = [strength_rect.x + strength_rect.width * 0.5, strength_rect.y + strength_rect.height * 0.5];
        let str_end = [str_start[0], strength_rect.y + strength_rect.height * 0.25];
        for (phase, pos) in [(PointerPhase::Down, str_start), (PointerPhase::Move, str_end), (PointerPhase::Up, str_end)] {
            now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, phase, pos, DESKTOP_PAIR_VP, now).with_device_ns(now);
            let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(ev), "adjust Strength after layer menu");
        }
        let after_strength_size = h.session.state().brush.diameter;
        assert!(
            (after_strength_size - committed_size).abs() < 0.01,
            "drag_before_receipt={drag_before_receipt}: adjusting Strength must not undo Size ({committed_size} -> {after_strength_size}, initial={initial_size})"
        );
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);

        let initial_size = h.session.state().brush.diameter;
        let (size_rect, swap_pos, menu_btn_pos) = {
            let layout = h.host.latest_layout();
            let size_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)).flatten()
            }).expect("toolbar Size slider");
            let swap_pos = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. }
                        if panel == Panel::Color && matches!(action.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap }) =>
                    {
                        Some(ReproHarness::center(r))
                    }
                    _ => None,
                }).flatten()
            }).expect("Color panel Swap button");
            let menu_btn_pos = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                matches!(layout.parts.header(hit), Some(HeaderPart::MenuButton(_))).then(|| ReproHarness::center(r))
            }).expect("header MenuButton");
            (size_rect, swap_pos, menu_btn_pos)
        };

        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let finger = PointerSource::Touch { id: 1 };
        let size_track = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.25];
        let mut now = 100 * MS;

        now += 10 * MS;
        let d_size = dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Down, size_track, DESKTOP_PAIR_VP, now).with_device_ns(now)), "mouse Down Size");
        let size_cid = d_size.iter().find_map(|(inp, _)| match inp { ControlInput::Down { id, .. } => Some(*id), _ => None }).expect("Size Down");
        assert!((h.session.state().brush.diameter - initial_size).abs() > 0.5);

        now += 10 * MS;
        let mut open_ev = dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, menu_btn_pos, DESKTOP_PAIR_VP, now).with_device_ns(now)), "finger Down menu");
        now += 10 * MS;
        open_ev.extend(dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Up, menu_btn_pos, DESKTOP_PAIR_VP, now).with_device_ns(now)), "finger Up menu"));
        assert!(h.host.active_menu_popup().is_some(), "ordinary menu must open");
        assert!(open_ev.iter().any(|(inp, admitted)| matches!(inp, ControlInput::Cancel { id } if *id == size_cid) && *admitted),
            "ordinary menu open must roll back unmoved Size track press: {open_ev:?}");
        assert!((h.session.state().brush.diameter - initial_size).abs() < 0.01, "Size must roll back to initial when ordinary menu opens");
        now += 10 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Up, size_track, DESKTOP_PAIR_VP, now).with_device_ns(now));
        dismiss_pair_ephemera(&mut h.host, &mut now);
        sync_repro_host(&mut h);

        now += 10 * MS;
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Down, swap_pos, DESKTOP_PAIR_VP, now).with_device_ns(now)), "mouse Down Swap");
        assert!(h.host.has_pointer_capture(), "Swap captures mouse");
        now += 10 * MS;
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, menu_btn_pos, DESKTOP_PAIR_VP, now).with_device_ns(now)), "finger Down menu 2");
        now += 10 * MS;
        let _ = dispatch_all(&mut h.session, h.host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Up, menu_btn_pos, DESKTOP_PAIR_VP, now).with_device_ns(now)), "finger Up menu 2");
        assert!(h.host.active_menu_popup().is_some(), "ordinary menu 2 must open");
        assert!(!h.host.has_pointer_capture(), "ordinary menu open must end held Swap button capture");
        now += 10 * MS;
        let up_after = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Up, swap_pos, DESKTOP_PAIR_VP, now).with_device_ns(now));
        assert!(!up_after.ui_actions().any(|a| matches!(a.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap })),
            "releasing cancelled Swap button must not trigger Swap");
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum LiveEditKey {
    Control(ContactId),
}

#[cfg(test)]
#[derive(Clone, Debug)]
enum ReplayCancel {
    Ui(UiAction),
    Proof(layer_ui::proof_panel::ProofAction),
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveEditDomain {
    Brush,
    DocumentEffect,
    Color,
    Sdr,
    Calibration,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveEditEndKind {
    Up,
    Cancel,
    Lost,
}

#[cfg(test)]
#[derive(Default)]
struct LiveEditLedger {
    starts: Vec<(LiveEditKey, usize)>,
    ends: Vec<(LiveEditKey, usize)>,
    cancels: Vec<ReplayCancel>,
    down_order: Vec<LiveEditKey>,
    end_order: Vec<(LiveEditKey, LiveEditEndKind)>,
    moves: usize,
}

#[cfg(test)]
impl LiveEditLedger {
    fn inc(counts: &mut Vec<(LiveEditKey, usize)>, key: LiveEditKey) {
        if let Some((_, n)) = counts.iter_mut().find(|(k, _)| *k == key) {
            *n += 1;
        } else {
            counts.push((key, 1));
        }
    }

    fn count_of(counts: &[(LiveEditKey, usize)], key: &LiveEditKey) -> usize {
        counts.iter().find(|(k, _)| k == key).map_or(0, |(_, n)| *n)
    }
    fn classify_control_input(input: &ControlInput) -> (Option<LiveEditKey>, Option<(LiveEditKey, LiveEditEndKind)>, bool) {
        match input {
            ControlInput::Down { id, .. } => (Some(LiveEditKey::Control(*id)), None, false),
            ControlInput::Move { .. } => (None, None, true),
            ControlInput::Up { id, .. } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Up)), false),
            ControlInput::Cancel { id } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Cancel)), false),
            ControlInput::Lost { id } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Lost)), false),
            ControlInput::DoubleTap { fallback: Some(inner), .. }
            | ControlInput::DoubleTapReset { fallback: Some(inner), .. } => match inner.as_ref() {
                ControlInput::Up { id, .. } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Up)), false),
                ControlInput::Cancel { id } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Cancel)), false),
                _ => (None, None, false),
            },
            _ => (None, None, false),
        }
    }

    fn classify_command(cmd: &crate::SessionCommand) -> (Option<LiveEditKey>, Option<(LiveEditKey, LiveEditEndKind)>, bool) {
        use layer_ui::{BubbleAction, CurveEditorAction, CurveEditorTarget, proof_panel::ProofAction};
        let phase_of = |phase: ContactPhase, id: ContactId| match phase {
            ContactPhase::Down => (Some(LiveEditKey::Control(id)), None, false),
            ContactPhase::Move => (None, None, true),
            ContactPhase::Up => (None, Some((LiveEditKey::Control(id), LiveEditEndKind::Up)), false),
            ContactPhase::Cancel => (None, Some((LiveEditKey::Control(id), LiveEditEndKind::Cancel)), false),
        };
        match cmd {
            crate::SessionCommand::Ui { action: UiAction::Control { input }, .. } => Self::classify_control_input(input),
            crate::SessionCommand::Ui { action: UiAction::ScopedColorContact { scope, phase, .. }, .. } => {
                scope.contact().map_or((None, None, false), |id| phase_of(*phase, id))
            }
            crate::SessionCommand::Ui {
                action: UiAction::Bubble {
                    action: BubbleAction::Ring { phase, contact: Some(id), .. }
                        | BubbleAction::Wheel { phase, contact: Some(id), .. }
                        | BubbleAction::Intensity { phase, contact: Some(id), .. },
                },
                ..
            } => phase_of(*phase, *id),
            crate::SessionCommand::Ui {
                action: UiAction::Bubble { action: BubbleAction::AfterCancel { contact, .. } },
                ..
            } => (None, Some((LiveEditKey::Control(*contact), LiveEditEndKind::Cancel)), false),
            crate::SessionCommand::Ui {
                action: UiAction::CurveEditor {
                    target: CurveEditorTarget::Pressure { .. } | CurveEditorTarget::Tilt { .. },
                    action: CurveEditorAction::Contact { phase, contact: Some(id), .. },
                },
                ..
            } => phase_of(*phase, *id),
            crate::SessionCommand::Ui {
                action: UiAction::CurveEditor {
                    target: CurveEditorTarget::Pressure { .. } | CurveEditorTarget::Tilt { .. },
                    action: CurveEditorAction::RemoveAt { contact: Some(id), .. },
                },
                ..
            } => (None, Some((LiveEditKey::Control(*id), LiveEditEndKind::Up)), false),
            crate::SessionCommand::Proof(
                ProofAction::Dial { phase, contact: Some(id), .. }
                | ProofAction::Number { phase: Some(phase), contact: Some(id), .. },
            ) => phase_of(*phase, *id),
            _ => (None, None, false),
        }
    }

    fn command_kind_and_domain(cmd: &crate::SessionCommand, label: &str) -> (u8, LiveEditDomain) {
        use layer_ui::{BubbleAction, CurveEditorTarget, proof_panel::ProofAction};
        match cmd {
            crate::SessionCommand::Ui { action, .. } => match action {
                UiAction::Control { input } => {
                    let stream = input.contact_id().map_or(0, |id| id.stream);
                    let domain = match stream {
                        crate::panels::STREAM_GRADIENT
                        | crate::panels::STREAM_CURVE
                        | crate::panels::STREAM_LEVELS => LiveEditDomain::DocumentEffect,
                        _ if label.contains("Layers::") || label.contains("Properties::") => LiveEditDomain::DocumentEffect,
                        _ => LiveEditDomain::Brush,
                    };
                    (stream as u8, domain)
                }
                UiAction::ScopedColorContact { .. } => (20, LiveEditDomain::Color),
                UiAction::Bubble { action } => match action {
                    BubbleAction::Ring { .. } => (21, LiveEditDomain::Brush),
                    BubbleAction::Wheel { .. } => (22, LiveEditDomain::Color),
                    BubbleAction::Intensity { .. } => (23, LiveEditDomain::Color),
                    _ => (0, LiveEditDomain::Brush),
                },
                UiAction::CurveEditor { target: CurveEditorTarget::Pressure { .. } | CurveEditorTarget::Tilt { .. }, .. } => {
                    (26, LiveEditDomain::Calibration)
                }
                _ => (0, LiveEditDomain::Brush),
            },
            crate::SessionCommand::Proof(action) => match action {
                ProofAction::Dial { .. } => (24, LiveEditDomain::Sdr),
                ProofAction::Number { .. } => (25, LiveEditDomain::Sdr),
                _ => (0, LiveEditDomain::Sdr),
            },
            _ => (0, LiveEditDomain::Brush),
        }
    }

    fn dispatch(&mut self, session: &mut UiSession<DummyRenderer>, cmd: crate::SessionCommand) {
        let (start, end, is_move) = Self::classify_command(&cmd);
        if is_move {
            self.moves += 1;
        }
        if matches!(end, Some((_, LiveEditEndKind::Cancel))) {
            match &cmd {
                crate::SessionCommand::Ui { action, .. } => self.cancels.push(ReplayCancel::Ui(action.clone())),
                crate::SessionCommand::Proof(action) => self.cancels.push(ReplayCancel::Proof(action.clone())),
                _ => {}
            }
        }
        let admitted = match cmd {
            crate::SessionCommand::Ui { action, .. } => match action {
                UiAction::Control { .. } => session.dispatch(action).is_ok_and(|c| c.control_admitted),
                other => session.dispatch(other).is_ok(),
            },
            crate::SessionCommand::Proof(action) => layer_ui::proof_panel::apply(session, action).is_ok(),
            _ => false,
        };
        if let Some(key) = start && admitted {
            Self::inc(&mut self.starts, key.clone());
            self.down_order.push(key);
        }
        if let Some((key, kind)) = end {
            Self::inc(&mut self.ends, key.clone());
            self.end_order.push((key, kind));
        }
    }

    fn dispatch_replay(&mut self, session: &mut UiSession<DummyRenderer>, replay: ReplayCancel) {
        let cmd = match replay {
            ReplayCancel::Ui(action) => crate::SessionCommand::ui(action),
            ReplayCancel::Proof(action) => crate::SessionCommand::Proof(action),
        };
        self.dispatch(session, cmd);
    }

    fn drain_outcome(&mut self, session: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome) {
        for op in out.ops {
            if let crate::AppOutputOp::Action(cmd) = op {
                self.dispatch(session, cmd);
            }
        }
    }

    fn drain_build(&mut self, session: &mut UiSession<DummyRenderer>, built: crate::BuiltScene) {
        for action in built.actions {
            self.dispatch(session, crate::SessionCommand::ui(action));
        }
        for action in built.proof_actions {
            self.dispatch(session, crate::SessionCommand::Proof(action));
        }
    }

    fn total_starts(&self) -> usize {
        self.starts.iter().map(|(_, n)| *n).sum()
    }

    fn total_ends(&self) -> usize {
        self.ends.iter().map(|(_, n)| *n).sum()
    }

    fn balance_error(&self, label: &str) -> Option<String> {
        for (key, count) in &self.starts {
            let ended = Self::count_of(&self.ends, key);
            if ended != *count {
                return Some(format!("{label}: edit {key:?} had {count} admitted start(s) and {ended} delivered end(s)"));
            }
        }
        for (key, ended) in &self.ends {
            if Self::count_of(&self.starts, key) == 0 {
                return Some(format!("{label}: delivered {ended} orphan end(s) for {key:?}"));
            }
        }
        None
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
enum BarValueSnapshot {
    Effect(layer_core::EffectValue),
    Levels([f32; 3]),
    Numeric(f32),
    Range([f32; 2]),
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
struct LiveDomainSnapshot {
    domain: LiveEditDomain,
    brush_diameter: f32,
    brush_opacity: f32,
    configured_brush: layer_core::BrushSnapshot,
    tool_settings: Vec<(String, f32)>,
    brush_settings_values: Vec<(&'static str, f32)>,
    brush_settings_curves: Vec<(String, Vec<[f32; 2]>)>,
    layer_opacities: Vec<(u64, f32)>,
    tool_extra_values: Vec<(String, BarValueSnapshot)>,
    layer_prop_values: Vec<(String, layer_core::EffectValue)>,
    settings_bar_values: Vec<(String, BarValueSnapshot)>,
    color_def: layer_core::color::RgbColor,
    hdr_intensity: f32,
    sdr: layer_core::color::hdr::SdrRendition,
    calibration_points: Option<Vec<[f32; 2]>>,
    checkpoint: u64,
}

#[cfg(test)]
impl LiveDomainSnapshot {
    fn capture(session: &UiSession<DummyRenderer>, domain: LiveEditDomain) -> Self {
        let s = session.state();
        let mut brush_settings_values = Vec::new();
        let mut brush_settings_curves = Vec::new();
        if let Some(bs) = s.brush_settings.as_ref() {
            for group in &bs.sections {
                for row in &group.rows {
                    brush_settings_values.push((row.setting.id, row.setting.value));
                    for dyn_s in &row.setting.details.dynamics {
                        brush_settings_values.push((dyn_s.setting.id, dyn_s.setting.value));
                    }
                    for part in &row.pen {
                        match part {
                            layer_ui::BrushPenPart::Number { row, .. } => brush_settings_values.push((row.setting.id, row.setting.value)),
                            layer_ui::BrushPenPart::Curve { key, curve, .. } => brush_settings_curves.push((format!("{key:?}"), curve.points.clone())),
                            _ => {}
                        }
                    }
                }
            }
            for input in &bs.pen.active {
                brush_settings_curves.push((format!("{:?}", input.input), input.curve.points.clone()));
                for binding in &input.bindings {
                    brush_settings_values.push((binding.dynamic_id, binding.amount.value));
                }
            }
        }
        let option_value = |opt: &ToolOption| -> Option<(String, BarValueSnapshot)> {
            match opt {
                ToolOption::Gradient(c) => Some((c.key.clone(), BarValueSnapshot::Effect(c.value.clone()))),
                ToolOption::Property { control, .. } => Some((control.key.clone(), BarValueSnapshot::Effect(control.value.clone()))),
                ToolOption::Levels(m) => Some(("levels".into(), BarValueSnapshot::Levels([m.black.value, m.gamma.value, m.white.value]))),
                ToolOption::Numeric(st) => Some((st.id.to_string(), BarValueSnapshot::Numeric(st.value))),
                ToolOption::Range { bounds, .. } => Some((bounds[0].id.to_string(), BarValueSnapshot::Range([bounds[0].value, bounds[1].value]))),
                _ => None,
            }
        };
        let tool_extra_values = s.tool_extra.iter().filter_map(option_value).collect();
        let mut settings_bar_values = Vec::new();
        if let Some(bar) = s.settings_bar.as_ref() {
            for item in &bar.items {
                if let Some((k, v)) = option_value(&item.option) {
                    let id = item.setting.as_ref().map_or(k, |st| st.id.clone());
                    settings_bar_values.push((id, v));
                }
            }
        }
        Self {
            domain,
            brush_diameter: s.brush.diameter,
            brush_opacity: s.brush.opacity,
            configured_brush: session.engine().configured_brush().clone(),
            tool_settings: s.tool_settings.iter().map(|t| (t.id.to_string(), t.value)).collect(),
            brush_settings_values,
            brush_settings_curves,
            layer_opacities: s.layers.iter().map(|l| (l.id, l.opacity)).collect(),
            tool_extra_values,
            layer_prop_values: s.layer_properties.controls.iter().map(|c| (c.key.clone(), c.value.clone())).collect(),
            settings_bar_values,
            color_def: s.colors.definition(),
            hdr_intensity: s.colors.hdr_intensity(),
            sdr: session.effective_sdr_rendition(),
            calibration_points: s.pressure_calibration.as_ref().map(|v| v.editor.points.clone()),
            checkpoint: session.engine().checkpoint(),
        }
    }

    fn value_changed_from(&self, before: &Self) -> bool {
        let common_settings_changed = |a: &[(String, f32)], b: &[(String, f32)]| {
            b.iter().any(|(id, v0)| a.iter().any(|(id2, v1)| id == id2 && (v1 - v0).abs() > 1e-3))
        };
        let common_bs_values_changed = |a: &[(&'static str, f32)], b: &[(&'static str, f32)]| {
            b.iter().any(|(id, v0)| a.iter().any(|(id2, v1)| id == id2 && (v1 - v0).abs() > 1e-3))
        };
        let common_bs_curves_changed = |a: &[(String, Vec<[f32; 2]>)], b: &[(String, Vec<[f32; 2]>)]| {
            b.iter().any(|(k, p0)| a.iter().any(|(k2, p1)| k == k2 && p1 != p0))
        };
        let common_effects_changed = |a: &[(String, layer_core::EffectValue)], b: &[(String, layer_core::EffectValue)]| {
            b.iter().any(|(k, v0)| a.iter().any(|(k2, v1)| k == k2 && v1 != v0))
        };
        let common_bar_changed = |a: &[(String, BarValueSnapshot)], b: &[(String, BarValueSnapshot)]| {
            b.iter().any(|(k, v0)| a.iter().any(|(k2, v1)| k == k2 && v1 != v0))
        };
        match self.domain {
            LiveEditDomain::Brush => {
                (self.brush_diameter - before.brush_diameter).abs() > 1e-3
                    || (self.brush_opacity - before.brush_opacity).abs() > 1e-3
                    || self.configured_brush != before.configured_brush
                    || common_settings_changed(&self.tool_settings, &before.tool_settings)
                    || common_bs_values_changed(&self.brush_settings_values, &before.brush_settings_values)
                    || common_bs_curves_changed(&self.brush_settings_curves, &before.brush_settings_curves)
            }
            LiveEditDomain::DocumentEffect => {
                self.layer_opacities != before.layer_opacities
                    || common_bar_changed(&self.tool_extra_values, &before.tool_extra_values)
                    || common_effects_changed(&self.layer_prop_values, &before.layer_prop_values)
                    || common_bar_changed(&self.settings_bar_values, &before.settings_bar_values)
            }
            LiveEditDomain::Color => {
                self.color_def != before.color_def || (self.hdr_intensity - before.hdr_intensity).abs() > 1e-3
            }
            LiveEditDomain::Sdr => self.sdr != before.sdr,
            LiveEditDomain::Calibration => self.calibration_points != before.calibration_points,
        }
    }
}

#[cfg(test)]
fn open_preview_error(h: &ReproHarness, label: &str) -> Option<String> {
    if h.session.recovery_document().busy {
        return Some(format!("{label}: recovery_document().busy remained true"));
    }
    if let Some(reason) = h.session.document_idle_reason() {
        return Some(format!("{label}: document_idle_reason remained {reason:?}"));
    }
    if h.snap.color_hold.is_some() {
        return Some(format!("{label}: snap.color_hold remained set"));
    }
    if h.snap.bubbles.iter().any(|b| b.hold.is_some()) {
        return Some(format!("{label}: bubble color hold remained set"));
    }
    if h.session.state().phone.slider.is_some() {
        return Some(format!("{label}: phone.slider remained set"));
    }
    if h.host.has_pointer_capture() || h.host.has_active_drag() {
        return Some(format!("{label}: host kept capture/drag after end"));
    }
    None
}

#[cfg(test)]
fn spawn_ring_bubble_for(h: &mut ReproHarness, preset_id: u32, at: [f32; 2]) -> u32 {
    use layer_ui::{BubbleAction, BubbleGrab, ToolVariant};
    for (phase, pos) in [
        (ContactPhase::Down, [120.0, 200.0]),
        (ContactPhase::Move, at),
        (ContactPhase::Up, at),
    ] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag {
                grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: preset_id } },
                phase,
                position: pos,
                viewport: h.viewport,
                velocity: None,
                drop_under: layer_ui::DropSurface::Canvas,
            },
        });
    }
    sync_repro_host(h);
    let id = h.snap.bubbles.last().expect("spawned brush bubble").view.id;
    if h.snap.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings.is_empty() {
        h.session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id } }).unwrap();
        sync_repro_host(h);
    }
    id
}

#[cfg(test)]
fn spawn_color_bubble_in(h: &mut ReproHarness, at: [f32; 2]) -> u32 {
    use layer_ui::{BubbleAction, BubbleGrab, HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    let grab = h.session.state().workspace.layout.panels.iter().find_map(|cfg| {
        let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        let tile = tiles.iter().find(|t| t.control == ToolbarControl::Color)?;
        Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
    }).unwrap_or_else(|| {
        let existing = h.session.state().workspace.layout.header.zones.iter().flat_map(|z| z.iter()).find_map(|e| {
            (e.item == HeaderItem::Tool { control: ToolbarControl::Color }).then_some(e.id)
        });
        let id = existing.unwrap_or_else(|| {
            h.session.dispatch(HeaderAction::Add {
                zone: HeaderZone::Left,
                before: None,
                item: HeaderItem::Tool { control: ToolbarControl::Color },
            }.action()).unwrap();
            h.session.state().workspace.layout.header.zones.iter().flat_map(|z| z.iter()).find_map(|e| {
                (e.item == HeaderItem::Tool { control: ToolbarControl::Color }).then_some(e.id)
            }).expect("added color header entry")
        });
        BubbleGrab::Header { id }
    });
    for (phase, pos) in [
        (ContactPhase::Down, [120.0, 200.0]),
        (ContactPhase::Move, at),
        (ContactPhase::Up, at),
    ] {
        let _ = h.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag {
                grab,
                phase,
                position: pos,
                viewport: h.viewport,
                velocity: None,
                drop_under: layer_ui::DropSurface::Canvas,
            },
        });
    }
    sync_repro_host(h);
    h.snap.bubbles.iter().rev().find(|b| b.view.color.is_some()).expect("spawned color bubble").view.id
}

#[cfg(test)]
fn make_live_proof_sdr_harness() -> ReproHarness {
    use layer_ui::{CustomizationAction, Panel, ProofMode};
    let mut h = ReproHarness::new_float(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Painter);
    h.host.set_proof_texture_ready();
    h.session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true },
    }).unwrap();
    let group = h.session.state().workspace.layout.panel_group(Panel::Proof).expect("Proof group");
    h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Proof }).unwrap();
    h.session.select_proof_mode(ProofMode::Sdr).unwrap();
    sync_repro_host(&mut h);
    h
}

#[cfg(test)]
fn make_live_calibration_harness() -> ReproHarness {
    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    h.session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
    sync_repro_host(&mut h);
    h
}

#[cfg(test)]
fn make_live_hdr_bubbles_harness() -> ReproHarness {
    let mut h = ReproHarness::new_float(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Painter);
    let _ = spawn_ring_bubble_in(&mut h, [560.0, 420.0]);
    let _ = spawn_color_bubble_in(&mut h, [880.0, 420.0]);
    sync_repro_host(&mut h);
    h
}

#[cfg(test)]
#[derive(Clone, Debug)]
struct DiscoveredLiveTarget {
    label: String,
    source: PointerSource,
    pos: [f32; 2],
    move_mid: [f32; 2],
    move_end: [f32; 2],
    started_on_down: bool,
    domain: LiveEditDomain,
    key_kind: u8,
}

#[cfg(test)]
type CandidateLiveDrag = (String, [f32; 2], [f32; 2], [f32; 2]);

#[cfg(test)]
fn discover_live_edit_targets(
    h: &ReproHarness,
    platform: Platform,
    vp: [f32; 2],
) -> Vec<DiscoveredLiveTarget> {
    let layout = h.host.latest_layout();
    let mut seen_part_kinds = std::collections::HashSet::new();
    let mut candidates: Vec<CandidateLiveDrag> = Vec::new();
    for bubble in h.snap.bubbles.iter() {
        let Some(place) = h.snap.bubble_placements.iter().find(|p| p.id == bubble.view.id) else { continue };
        let c = place.center;
        if let Some(ring) = bubble.view.rings.first() {
            let p0 = ring.arc.point(0.25);
            let p1 = ring.arc.point(0.55);
            let p2 = ring.arc.point(0.80);
            candidates.push((
                "Bubble::Ring".to_owned(),
                [c[0] + p0[0], c[1] + p0[1]],
                [c[0] + p1[0], c[1] + p1[1]],
                [c[0] + p2[0], c[1] + p2[1]],
            ));
        }
        if let Some(layout) = bubble.view.color {
            let sz = layout.wheel_size();
            candidates.push((
                "Bubble::Wheel".to_owned(),
                [c[0], c[1]],
                [c[0] + sz * 0.14, c[1] - sz * 0.10],
                [c[0] - sz * 0.14, c[1] - sz * 0.10],
            ));
        }
        if let Some(color) = bubble.color.as_ref() {
            let g = color.intensity.geometry;
            let p0 = g.point(0.25);
            let p1 = g.point(0.55);
            let p2 = g.point(0.80);
            candidates.push((
                "Bubble::Intensity".to_owned(),
                [c[0] + p0[0], c[1] + p0[1]],
                [c[0] + p1[0], c[1] + p1[1]],
                [c[0] + p2[0], c[1] + p2[1]],
            ));
        }
    }
    for &(&rect, &owner, &hit) in layout.hits.iter_owned().collect::<Vec<_>>().iter().rev() {
        let Some((kind_key, label)) = part_kind(&layout.parts, owner, hit) else { continue };
        if !seen_part_kinds.insert(kind_key) { continue; }
        let Some(pos) = uncovered_point_for_hit(layout, rect, hit, vp) else { continue };
        let (move_mid, move_end) = drag_waypoints(rect, pos, vp);
        candidates.push((label, pos, move_mid, move_end));
    }

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let finger = PointerSource::Touch { id: 1 };
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for (label, pos, move_mid, move_end) in candidates {
        for source in [finger, mouse] {
            let (mut probe_host, mut now) = pair_test_host(platform, &h.snap, vp, false);
            let mut down_key = None;
            let mut kind_domain = None;
            let mut started_on_down = false;
            let mut ended = false;
            for (idx, (phase, pt)) in [
                (PointerPhase::Down, pos),
                (PointerPhase::Move, move_mid),
                (PointerPhase::Move, move_end),
                (PointerPhase::Up, move_end),
            ].into_iter().enumerate() {
                now += 10 * MS;
                let ev = PointerEvent::from_source(source, phase, pt, vp, now).with_device_ns(now);
                let out = probe_host.dispatch_pointer(ev);
                for op in out.ops {
                    if let crate::AppOutputOp::Action(cmd) = op {
                        let (st, en, _) = LiveEditLedger::classify_command(&cmd);
                        if down_key.is_none() && let Some(k) = st {
                            down_key = Some(k);
                            kind_domain = Some(LiveEditLedger::command_kind_and_domain(&cmd, &label));
                            started_on_down = idx == 0;
                        }
                        if let Some((k, _)) = en && Some(k) == down_key {
                            ended = true;
                        }
                    }
                }
            }
            let Some(_) = down_key else { continue };
            let Some((kind, domain)) = kind_domain else { continue };
            if !ended { continue; }
            if !seen.insert((label.clone(), source.is_touch(), kind)) { continue; }
            found.push(DiscoveredLiveTarget {
                domain,
                label: label.clone(),
                source,
                pos,
                move_mid,
                move_end,
                started_on_down,
                key_kind: kind,
            });
        }
    }
    found
}

#[cfg(test)]
fn send_live_pointer(
    h: &mut ReproHarness,
    ledger: &mut LiveEditLedger,
    source: PointerSource,
    phase: PointerPhase,
    pos: [f32; 2],
) {
    h.now += 10 * MS;
    let ev = PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now);
    let out = h.host.dispatch_pointer(ev);
    ledger.drain_outcome(&mut h.session, out);
}

#[cfg(test)]
fn publish_and_drain_live(h: &mut ReproHarness, ledger: &mut LiveEditLedger) {
    let ack = h.host.next_action_seq();
    let out = h.publish_ack(ack);
    ledger.drain_outcome(&mut h.session, out);
    let built = h.build();
    ledger.drain_build(&mut h.session, built);
}

#[cfg(test)]
fn assert_fresh_drag_works(
    h: &mut ReproHarness,
    target: &DiscoveredLiveTarget,
    fresh_source: PointerSource,
    label: &str,
) -> Option<String> {
    let mut fresh = LiveEditLedger::default();
    for (phase, pt) in [
        (PointerPhase::Down, target.pos),
        (PointerPhase::Move, target.move_mid),
        (PointerPhase::Move, target.move_end),
        (PointerPhase::Up, target.move_end),
    ] {
        send_live_pointer(h, &mut fresh, fresh_source, phase, pt);
    }
    publish_and_drain_live(h, &mut fresh);
    if fresh.total_starts() == 0 {
        return Some(format!("{label}: fresh drag did not start an edit"));
    }
    if let Some(err) = fresh.balance_error(&format!("{label}/fresh")) {
        return Some(err);
    }
    open_preview_error(h, &format!("{label}/fresh"))
}

#[test]
fn rule_1_delivered_end_on_snapshot_menu_and_mount_loss() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(run_rule_1_delivered_end_on_snapshot_menu_and_mount_loss)
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(test)]
fn run_rule_1_delivered_end_on_snapshot_menu_and_mount_loss() {
    use layer_ui::{ApplicationMenu, BrushSettingsSection, CustomizationAction, Panel, PenInput, PhoneAction, PressureCalibrationAction};

    let make_desktop_brush = || {
        let mut h = make_desktop_pair_harness();
        h.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
        }
        sync_repro_host(&mut h);
        h
    };
    let make_brush_settings = || {
        let mut bs = ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Illustrator);
        bs.apply_user([
            UiAction::SelectBrush { id: 2 },
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } },
        ]);
        bs.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
        }).unwrap();
        sync_repro_host(&mut bs);
        bs
    };
    let make_gradient = || {
        let mut g = make_desktop_pair_harness();
        g.apply_user([UiAction::Invoke { command: CommandId::Gradient }]);
        sync_repro_host(&mut g);
        g
    };
    let make_curves = || {
        let mut c = make_desktop_pair_harness();
        c.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }]);
        if let Some(layer) = c.snap.document.layer_properties.layer
            && let Some(key) = c.snap.document.layer_properties.controls.iter().find(|k| k.kind == layer_ui::PropertyKind::Curve).map(|k| k.key.clone())
        {
            c.session.dispatch(UiAction::Effect {
                action: EffectAction::Set { layer, key, value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
            }).unwrap();
        }
        sync_repro_host(&mut c);
        c
    };
    let make_levels = || {
        let mut lv = make_desktop_pair_harness();
        lv.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
        sync_repro_host(&mut lv);
        lv
    };
    let make_phone = || {
        let mut ph = ReproHarness::new(Platform::Android, PHONE_PAIR_VP, WorkspacePreset::Painter);
        let mut ws = ph.session.state().workspace.clone();
        ws.layout.settings_presentation = Some(layer_ui::SettingsPresentation::FixedBar);
        ph.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        ph.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        sync_repro_host(&mut ph);
        ph
    };

    type LayoutMaker = fn() -> ReproHarness;
    type LossTrigger = fn(&mut ReproHarness, &mut LiveEditLedger);

    let snap_desktop: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::Invoke { command: CommandId::Hand });
        publish_and_drain_live(h, ledger);
    };
    let mount_desktop: LossTrigger = |h, ledger| {
        if h.session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).is_ok() {
            publish_and_drain_live(h, ledger);
        } else {
            let mut zen = make_desktop_pair_harness();
            zen.session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
            sync_repro_host(&mut zen);
            h.now += 10 * MS;
            let out = h.host.update_snapshot(zen.snap.clone(), h.now);
            ledger.drain_outcome(&mut h.session, out);
            let built = h.build();
            ledger.drain_build(&mut h.session, built);
        }
    };
    let snap_brush_settings: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Stroke } });
        publish_and_drain_live(h, ledger);
    };
    let mount_brush_settings: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close });
        publish_and_drain_live(h, ledger);
    };
    let snap_proof: LossTrigger = |h, ledger| {
        let other = make_live_proof_sdr_harness();
        h.now += 10 * MS;
        let out = h.host.update_snapshot(other.snap.clone(), h.now);
        ledger.drain_outcome(&mut h.session, out);
        let built = h.build();
        ledger.drain_build(&mut h.session, built);
    };
    let mount_proof: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: false },
        });
        publish_and_drain_live(h, ledger);
    };
    let mount_calibration: LossTrigger = |h, ledger| {
        if let Some(cal) = h.snap.pressure_calibration.as_ref() {
            let _ = h.session.dispatch(UiAction::PressureCalibration { id: cal.id, action: PressureCalibrationAction::Cancel });
        }
        publish_and_drain_live(h, ledger);
    };
    let snap_phone: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands });
        publish_and_drain_live(h, ledger);
    };
    let mount_phone: LossTrigger = |h, ledger| {
        let _ = h.session.dispatch(UiAction::Phone { action: PhoneAction::Menu });
        publish_and_drain_live(h, ledger);
    };

    type Rule1Layout<'a> = (&'a str, Platform, [f32; 2], LayoutMaker, LossTrigger, LossTrigger);
    let layouts: &[Rule1Layout<'_>] = &[
        ("desktop_brush", Platform::Gtk, DESKTOP_PAIR_VP, make_desktop_brush, snap_desktop, mount_desktop),
        ("brush_settings", Platform::Gtk, [1440.0, 900.0], make_brush_settings, snap_brush_settings, mount_brush_settings),
        ("gradient", Platform::Gtk, DESKTOP_PAIR_VP, make_gradient, snap_desktop, mount_desktop),
        ("curves", Platform::Gtk, DESKTOP_PAIR_VP, make_curves, snap_desktop, mount_desktop),
        ("levels", Platform::Gtk, DESKTOP_PAIR_VP, make_levels, snap_desktop, mount_desktop),
        ("proof_sdr", Platform::Gtk, DESKTOP_PAIR_VP, make_live_proof_sdr_harness, snap_proof, mount_proof),
        ("calibration", Platform::Gtk, [1400.0, 900.0], make_live_calibration_harness, mount_calibration, mount_calibration),
        ("hdr_bubbles", Platform::Gtk, DESKTOP_PAIR_VP, make_live_hdr_bubbles_harness, snap_desktop, mount_desktop),
        ("phone_canvas", Platform::Android, PHONE_PAIR_VP, make_phone, snap_phone, mount_phone),
    ];

    let mut controls_passed = 0usize;
    let mut failures = Vec::new();
    let mut seen_kinds = std::collections::BTreeSet::new();
    let mut seen_targets = std::collections::HashSet::new();

    for &(layout_name, platform, vp, make_h, snap_loss, mount_loss) in layouts {
        let base = make_h();
        let targets = discover_live_edit_targets(&base, platform, vp);

        for target in &targets {
            if !seen_targets.insert((target.label.clone(), target.started_on_down, target.key_kind)) {
                continue;
            }
            seen_kinds.insert(target.key_kind);
            let tag = format!("{layout_name}/{} ({:?})", target.label, target.source);

            {
                let mut h = make_h();
                let mut ledger = LiveEditLedger::default();
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_mid);
                publish_and_drain_live(&mut h, &mut ledger);
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_end);
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, target.move_end);
                publish_and_drain_live(&mut h, &mut ledger);
                if ledger.total_starts() == 0 {
                    failures.push(format!("{tag}/surviving_rebuild: no admitted start"));
                } else if let Some(err) = ledger.balance_error(&format!("{tag}/surviving_rebuild"))
                    .or_else(|| open_preview_error(&h, &format!("{tag}/surviving_rebuild")))
                {
                    failures.push(err);
                } else {
                    controls_passed += 1;
                }
            }

            if !target.started_on_down {
                let mut h = make_h();
                let mut ledger = LiveEditLedger::default();
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
                mount_loss(&mut h, &mut ledger);
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, target.pos);
                publish_and_drain_live(&mut h, &mut ledger);
                if ledger.total_starts() != 0 || ledger.total_ends() != 0 {
                    failures.push(format!("{tag}/delayed_before_down: expected 0 starts/0 ends, got {}/{}", ledger.total_starts(), ledger.total_ends()));
                } else if let Some(err) = open_preview_error(&h, &format!("{tag}/delayed_before_down")) {
                    failures.push(err);
                } else {
                    controls_passed += 1;
                }
            } else {
                let mut h = make_h();
                let before = LiveDomainSnapshot::capture(&h.session, target.domain);
                let mut ledger = LiveEditLedger::default();
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
                send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, target.pos);
                publish_and_drain_live(&mut h, &mut ledger);
                let after = LiveDomainSnapshot::capture(&h.session, target.domain);
                if ledger.total_starts() != 1 {
                    failures.push(format!("{tag}/immediate_down_up: expected 1 start, got {}", ledger.total_starts()));
                } else if let Some(err) = ledger.balance_error(&format!("{tag}/immediate_down_up"))
                    .or_else(|| open_preview_error(&h, &format!("{tag}/immediate_down_up")))
                {
                    failures.push(err);
                } else if after.checkpoint != before.checkpoint && !after.value_changed_from(&before) {
                    failures.push(format!("{tag}/immediate_down_up: unchanged tap added undo step"));
                } else {
                    controls_passed += 1;
                }

                if platform == Platform::Gtk {
                    let mut h = make_h();
                    let before = LiveDomainSnapshot::capture(&h.session, target.domain);
                    let mut ledger = LiveEditLedger::default();
                    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
                    h.now += 10 * MS;
                    let opened = h.host.open_menu_popup(ApplicationMenu::File, ctk_scene::Rect::new(40.0, 8.0, 40.0, 24.0), h.now);
                    let was_open = opened.needs_rebuild;
                    ledger.drain_outcome(&mut h.session, opened);
                    if was_open {
                        let closed = h.host.close_menu_popup();
                        ledger.drain_outcome(&mut h.session, closed);
                    }
                    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, target.pos);
                    publish_and_drain_live(&mut h, &mut ledger);
                    let after = LiveDomainSnapshot::capture(&h.session, target.domain);
                    if let Some(err) = ledger.balance_error(&format!("{tag}/menu_unmoved_loss"))
                        .or_else(|| open_preview_error(&h, &format!("{tag}/menu_unmoved_loss")))
                        .or_else(|| after.value_changed_from(&before).then(|| format!("{tag}/menu_unmoved_loss: unmoved edit did not restore old value")))
                        .or_else(|| (after.checkpoint != before.checkpoint && !after.value_changed_from(&before)).then(|| format!("{tag}/menu_unmoved_loss: unchanged edit added undo step")))
                        .or_else(|| assert_fresh_drag_works(&mut h, target, target.source, &format!("{tag}/menu_unmoved_loss")))
                    {
                        failures.push(err);
                    }
                }
            }

            for (loss_name, trigger) in [("snapshot_loss", snap_loss), ("mount_loss", mount_loss)] {
                let session_finishes = matches!(
                    (layout_name, loss_name),
                    ("desktop_brush" | "gradient", "snapshot_loss") | ("brush_settings", "mount_loss")
                ) || (layout_name == "hdr_bubbles" && loss_name == "snapshot_loss" && target.label == "Bubble::Ring");
                for changed in [true, false] {
                    if !changed && !target.started_on_down {
                        continue;
                    }
                    let case_label = format!("{tag}/{loss_name}/changed={changed}");
                    if let Some(err) = run_rule_1_loss_case(make_h, target, trigger, changed, session_finishes, &case_label) {
                        failures.push(err);
                    }
                }
            }

            if target.started_on_down && !matches!(layout_name, "brush_settings" | "calibration") {
                for dismiss_by_escape in [true, false] {
                    let case_label = format!("{tag}/{}", if dismiss_by_escape { "escape_moved" } else { "back_moved" });
                    match run_rule_1_dismiss_case(make_h, target, dismiss_by_escape, &case_label) {
                        Ok(true) => controls_passed += 1,
                        Ok(false) => {}
                        Err(err) => failures.push(err),
                    }
                }
            }

            if target.started_on_down {
                for moved in [true, false] {
                    let case_label = format!("{tag}/physical_cancel/moved={moved}");
                    match run_rule_1_physical_cancel_case(make_h, target, moved, &case_label) {
                        Ok(true) => controls_passed += 1,
                        Ok(false) => {}
                        Err(err) => failures.push(err),
                    }
                }
            }
        }
    }

    run_rule_1_extra_cases(make_desktop_brush, &mut controls_passed, &mut failures);

    assert!(
        failures.is_empty() && controls_passed > 0,
        "rule 1 failures ({} failed, {controls_passed} controls passed, kinds={seen_kinds:?}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[cfg(test)]
#[inline(never)]
fn run_rule_1_loss_case(
    make_h: fn() -> ReproHarness,
    target: &DiscoveredLiveTarget,
    trigger: fn(&mut ReproHarness, &mut LiveEditLedger),
    changed: bool,
    session_finishes: bool,
    case_label: &str,
) -> Option<String> {
    let mut h = make_h();
    let before = LiveDomainSnapshot::capture(&h.session, target.domain);
    let mut ledger = LiveEditLedger::default();
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
    if changed {
        send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_mid);
        send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_end);
    }
    let mid = LiveDomainSnapshot::capture(&h.session, target.domain);
    if ledger.total_starts() == 0 {
        return None;
    }
    trigger(&mut h, &mut ledger);
    let held_after_trigger = h.host.has_pointer_capture();
    let lift_pt = if changed { target.move_end } else { target.pos };
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, lift_pt);
    publish_and_drain_live(&mut h, &mut ledger);
    let after = LiveDomainSnapshot::capture(&h.session, target.domain);

    if let Some(err) = ledger.balance_error(case_label).or_else(|| open_preview_error(&h, case_label)) {
        return Some(err);
    }
    if (changed || session_finishes) && mid.value_changed_from(&before) && !after.value_changed_from(&before) {
        return Some(format!("{case_label}: changed edit rolled back on loss"));
    }
    if !changed && !session_finishes {
        if !held_after_trigger && after.value_changed_from(&before) {
            return Some(format!("{case_label}: unmoved edit released by loss did not restore old value"));
        }
        if held_after_trigger && mid.value_changed_from(&before) && !after.value_changed_from(&before) {
            return Some(format!("{case_label}: unmoved edit held through trigger did not keep value on Up"));
        }
    }
    if !mid.value_changed_from(&before) && after.checkpoint != before.checkpoint {
        return Some(format!("{case_label}: unchanged edit added undo step on loss"));
    }
    None
}

#[cfg(test)]
#[inline(never)]
fn run_rule_1_dismiss_case(
    make_h: fn() -> ReproHarness,
    target: &DiscoveredLiveTarget,
    dismiss_by_escape: bool,
    case_label: &str,
) -> Result<bool, String> {
    let mut h = make_h();
    let before = LiveDomainSnapshot::capture(&h.session, target.domain);
    let mut ledger = LiveEditLedger::default();
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_mid);
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_end);
    let mid = LiveDomainSnapshot::capture(&h.session, target.domain);
    if ledger.total_starts() == 0 || !mid.value_changed_from(&before) {
        return Ok(false);
    }
    h.now += 10 * MS;
    let dismissed = if dismiss_by_escape {
        h.host.key_event(
            &ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() },
            h.now,
        )
    } else {
        h.host.handle_back_gesture(crate::BackGesture::Committed, h.now)
    };
    ledger.drain_outcome(&mut h.session, dismissed);
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Up, target.move_end);
    publish_and_drain_live(&mut h, &mut ledger);
    let after = LiveDomainSnapshot::capture(&h.session, target.domain);
    if let Some(err) = ledger.balance_error(case_label)
        .or_else(|| open_preview_error(&h, case_label))
        .or_else(|| after.value_changed_from(&before).then(|| format!("{case_label}: moved edit did not restore old value")))
        .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Cancel)).then(|| format!("{case_label}: expected Cancel end, got {:?}", ledger.end_order)))
    {
        return Err(err);
    }
    Ok(true)
}

#[cfg(test)]
#[inline(never)]
fn run_rule_1_physical_cancel_case(
    make_h: fn() -> ReproHarness,
    target: &DiscoveredLiveTarget,
    moved: bool,
    case_label: &str,
) -> Result<bool, String> {
    let mut h = make_h();
    let before = LiveDomainSnapshot::capture(&h.session, target.domain);
    let mut ledger = LiveEditLedger::default();
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Down, target.pos);
    let cancel_pt = if moved {
        send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_mid);
        send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Move, target.move_end);
        target.move_end
    } else {
        target.pos
    };
    let mid = LiveDomainSnapshot::capture(&h.session, target.domain);
    if ledger.total_starts() == 0 {
        return Ok(false);
    }
    send_live_pointer(&mut h, &mut ledger, target.source, PointerPhase::Cancel, cancel_pt);
    publish_and_drain_live(&mut h, &mut ledger);
    let after = LiveDomainSnapshot::capture(&h.session, target.domain);
    if let Some(err) = ledger.balance_error(case_label)
        .or_else(|| open_preview_error(&h, case_label))
        .or_else(|| (moved && mid.value_changed_from(&before) && !after.value_changed_from(&before)).then(|| format!("{case_label}: moved edit rolled back on physical Cancel")))
        .or_else(|| (!moved && after.value_changed_from(&before)).then(|| format!("{case_label}: unmoved edit kept change on physical Cancel")))
    {
        return Err(err);
    }
    Ok(true)
}

#[cfg(test)]
#[inline(never)]
fn run_rule_1_extra_cases(
    make_desktop_brush: fn() -> ReproHarness,
    controls_passed: &mut usize,
    failures: &mut Vec<String>,
) {
    use layer_ui::Panel;

    {
        let mut h = Box::new(make_live_hdr_bubbles_harness());
        let color_id = h.snap.bubbles.iter().find(|b| b.view.color.is_some()).expect("color bubble").view.id;
        let place = h.snap.bubble_placements.iter().find(|p| p.id == color_id).unwrap().center;
        let (wheel_pt, wheel_mid, outside_pt) = {
            let view = &h.snap.bubbles.iter().find(|b| b.view.id == color_id).unwrap().view;
            let sz = view.color.unwrap().wheel_size();
            (
                [place[0] + sz * 0.44, place[1]],
                [place[0], place[1] + sz * 0.44],
                [place[0] + view.diameter * 1.5, place[1]],
            )
        };
        let mut ledger = LiveEditLedger::default();
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, wheel_pt);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, wheel_mid);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, outside_pt);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, outside_pt);
        publish_and_drain_live(&mut h, &mut ledger);
        if let Some(err) = ledger.balance_error("hdr_bubbles/wheel_pull_out_to_rim")
            .or_else(|| open_preview_error(&h, "hdr_bubbles/wheel_pull_out_to_rim"))
        {
            failures.push(err);
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        h.present(1);
        let size_rect = h.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
            h.host.latest_layout().parts.with_panel(hit, |_, part| {
                matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)
            }).flatten()
        }).expect("toolbar Size");
        let initial_size = h.session.state().brush.diameter;
        let p0 = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.5];
        let p1 = [p0[0], size_rect.y + size_rect.height * 0.2];
        let p2 = [p0[0], size_rect.y + size_rect.height * 0.85];
        let mut ledger = LiveEditLedger::default();
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        for (phase, pt, seq) in [
            (PointerPhase::Down, p0, 1u64),
            (PointerPhase::Move, p1, 1u64),
        ] {
            h.now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, phase, pt, h.viewport, h.now).with_device_ns(h.now);
            let out = h.host.dispatch_pointer_for_scene(ev, seq, None);
            ledger.drain_outcome(&mut h.session, out);
        }
        let preview_size = h.session.state().brush.diameter;
        let started_id = ledger.down_order.first().map(|LiveEditKey::Control(id)| *id);
        h.now += 10 * MS;
        let up_ev = PointerEvent::from_source(mouse, PointerPhase::Up, p2, h.viewport, h.now).with_device_ns(h.now);
        let up_out = h.host.dispatch_pointer_for_scene(up_ev, u64::MAX, None);
        let emitted_exact_lost = started_id.is_some_and(|want| {
            up_out.ops.iter().any(|op| matches!(
                op,
                crate::AppOutputOp::Action(crate::SessionCommand::Ui {
                    action: UiAction::Control { input: ControlInput::Lost { id } },
                    ..
                }) if *id == want
            )) && !up_out.ops.iter().any(|op| matches!(
                op,
                crate::AppOutputOp::Action(crate::SessionCommand::Ui {
                    action: UiAction::Control { input: ControlInput::Up { .. } },
                    ..
                })
            ))
        });
        ledger.drain_outcome(&mut h.session, up_out);
        publish_and_drain_live(&mut h, &mut ledger);
        let after_size = h.session.state().brush.diameter;
        if let Some(err) = (!emitted_exact_lost).then(|| format!("desktop_brush/unavailable_scene_up: expected exact Lost for {started_id:?}"))
            .or_else(|| ledger.balance_error("desktop_brush/unavailable_scene_up"))
            .or_else(|| open_preview_error(&h, "desktop_brush/unavailable_scene_up"))
            .or_else(|| ((preview_size - initial_size).abs() <= 0.5).then(|| "desktop_brush/unavailable_scene_up: Move did not change Size".to_owned()))
            .or_else(|| ((after_size - preview_size).abs() > 0.05).then(|| format!("desktop_brush/unavailable_scene_up: expected last preview {preview_size}, got {after_size}")))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Lost)).then(|| format!("desktop_brush/unavailable_scene_up: expected Lost, got {:?}", ledger.end_order)))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        h.present(1);
        let size_rect = h.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
            h.host.latest_layout().parts.with_panel(hit, |_, part| {
                matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)
            }).flatten()
        }).expect("toolbar Size");
        let initial_size = h.session.state().brush.diameter;
        let p0 = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.5];
        let p1 = [p0[0], size_rect.y + size_rect.height * 0.2];
        let mut ledger = LiveEditLedger::default();
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, p0);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, p1);
        let preview_size = h.session.state().brush.diameter;
        h.now += 10 * MS;
        let out = h.host.focus_lost(h.now);
        ledger.drain_outcome(&mut h.session, out);
        publish_and_drain_live(&mut h, &mut ledger);
        let after_size = h.session.state().brush.diameter;
        if let Some(err) = ledger.balance_error("desktop_brush/focus_lost")
            .or_else(|| open_preview_error(&h, "desktop_brush/focus_lost"))
            .or_else(|| ((preview_size - initial_size).abs() <= 0.5).then(|| "desktop_brush/focus_lost: Move did not change Size".to_owned()))
            .or_else(|| ((after_size - preview_size).abs() > 0.05).then(|| format!("desktop_brush/focus_lost: expected {preview_size}, got {after_size}")))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Lost)).then(|| format!("desktop_brush/focus_lost: expected Lost, got {:?}", ledger.end_order)))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_live_proof_sdr_harness());
        h.present(1);
        let dial = discover_live_edit_targets(&h, Platform::Gtk, DESKTOP_PAIR_VP)
            .into_iter()
            .find(|t| t.key_kind == 24 && !t.source.is_touch())
            .expect("Proof dial target");
        let before = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Sdr);
        let mut ledger = LiveEditLedger::default();
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        for (phase, pt, seq) in [
            (PointerPhase::Down, dial.pos, 1u64),
            (PointerPhase::Move, dial.move_mid, 1u64),
            (PointerPhase::Move, dial.move_end, 1u64),
        ] {
            h.now += 10 * MS;
            let ev = PointerEvent::from_source(mouse, phase, pt, h.viewport, h.now).with_device_ns(h.now);
            let out = h.host.dispatch_pointer_for_scene(ev, seq, None);
            ledger.drain_outcome(&mut h.session, out);
        }
        let last_preview = h.session.effective_sdr_rendition();
        let started_id = ledger.down_order.first().map(|LiveEditKey::Control(id)| *id);
        let preview_before_up = h.host.optimistic_sdr().is_some();
        h.now += 10 * MS;
        let up_ev = PointerEvent::from_source(mouse, PointerPhase::Up, dial.pos, h.viewport, h.now).with_device_ns(h.now);
        let up_out = h.host.dispatch_pointer_for_scene(up_ev, u64::MAX, None);
        let emitted_exact_lost = started_id.is_some_and(|want| {
            up_out.ops.iter().any(|op| matches!(
                op,
                crate::AppOutputOp::Action(crate::SessionCommand::Ui {
                    action: UiAction::Control { input: ControlInput::Lost { id } },
                    ..
                }) if *id == want
            )) && !up_out.ops.iter().any(|op| matches!(
                op,
                crate::AppOutputOp::Action(crate::SessionCommand::Proof(_))
            ))
        });
        ledger.drain_outcome(&mut h.session, up_out);
        let preview_cleared_immediately = h.host.optimistic_sdr().is_none();
        publish_and_drain_live(&mut h, &mut ledger);
        let after = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Sdr);
        let after_recipe = h.session.effective_sdr_rendition();
        let label = "proof_sdr/unavailable_scene_up";
        if let Some(err) = (!preview_before_up).then(|| format!("{label}: expected optimistic_sdr before Up"))
            .or_else(|| (!emitted_exact_lost).then(|| format!("{label}: expected exact Lost for {started_id:?}")))
            .or_else(|| (!preview_cleared_immediately).then(|| format!("{label}: optimistic_sdr remained set after unavailable-scene Up")))
            .or_else(|| h.host.optimistic_sdr().is_some().then(|| format!("{label}: optimistic_sdr remained set after publish")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
            .or_else(|| (!after.value_changed_from(&before)).then(|| format!("{label}: moved Proof dial value was not kept")))
            .or_else(|| (after_recipe != last_preview).then(|| format!("{label}: expected last preview {last_preview:?}, got {after_recipe:?}")))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Lost)).then(|| format!("{label}: expected Lost, got {:?}", ledger.end_order)))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        let labels: Vec<_> = (1..=2).map(|id| layer_ui::DocumentTabLabel {
            id, title: format!("Drawing {id}"), location: String::new(), uri: None, export_uri: None, modified: false,
        }).collect();
        Arc::make_mut(&mut h.snap).drawing_selector_menu = Some(Arc::new(
            layer_ui::DrawingSelector::new(&labels, 1, &h.session.command(CommandId::NewDocument), h.session.localization()).context_menu(),
        ));
        let _ = h.host.update_snapshot(h.snap.clone(), h.now);
        let _ = h.build();
        let initial_size = h.session.state().brush.diameter;
        let size_rect = h.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
            h.host.latest_layout().parts.with_panel(hit, |_, part| {
                matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)
            }).flatten()
        }).expect("toolbar Size");
        let track_pt = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.2];
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, track_pt);
        let changed_on_down = (h.session.state().brush.diameter - initial_size).abs() > 0.5;
        h.now += 10 * MS;
        let opened = h.host.open_drawing_selector(h.now);
        let menu_opened = opened.needs_rebuild && h.host.active_menu_popup().is_some();
        ledger.drain_outcome(&mut h.session, opened);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, track_pt);
        let closed = h.host.close_menu_popup();
        ledger.drain_outcome(&mut h.session, closed);
        publish_and_drain_live(&mut h, &mut ledger);
        let label = "desktop_brush/unmoved_track_press_drawings_menu";
        if let Some(err) = (!changed_on_down).then(|| format!("{label}: track press did not change Size on Down"))
            .or_else(|| (!menu_opened).then(|| format!("{label}: Drawings menu did not open")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
            .or_else(|| ((h.session.state().brush.diameter - initial_size).abs() >= 0.01).then(|| format!("{label}: expected old Size {initial_size}, got {}", h.session.state().brush.diameter)))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Cancel)).then(|| format!("{label}: expected Cancel, got {:?}", ledger.end_order)))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        let (opacity_rect, size_rect) = {
            let layout = h.host.latest_layout();
            let opacity_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), track_offset, .. }
                        if panel == Panel::Layers => Some(track_offset.translate(r.x, r.y)),
                    _ => None,
                }).flatten()
            }).expect("Layers opacity slider");
            let size_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| {
                    matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)
                }).flatten()
            }).expect("toolbar Size slider");
            (opacity_rect, size_rect)
        };
        let initial_opacity = h.session.state().layers.iter().find(|l| l.editing).expect("editing layer").opacity;
        let initial_size = h.session.state().brush.diameter;
        let touch = PointerSource::Touch { id: 1 };
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let op_p0 = [opacity_rect.x + opacity_rect.width * 0.85, opacity_rect.y + opacity_rect.height * 0.5];
        let op_p1 = [opacity_rect.x + opacity_rect.width * 0.30, opacity_rect.y + opacity_rect.height * 0.5];
        let sz_p0 = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.5];
        let sz_p1 = [sz_p0[0], size_rect.y + size_rect.height * 0.2];
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, touch, PointerPhase::Down, op_p0);
        send_live_pointer(&mut h, &mut ledger, touch, PointerPhase::Move, op_p1);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, sz_p0);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, sz_p1);
        let starts = ledger.down_order.clone();
        let ends_before_loss = ledger.end_order.len();
        h.now += 10 * MS;
        let leave_out = h.host.pointer_leave(h.viewport, h.now);
        ledger.drain_outcome(&mut h.session, leave_out);
        let ends_after_leave = ledger.end_order.len();
        publish_and_drain_live(&mut h, &mut ledger);
        let after_opacity = h.session.state().layers.iter().find(|l| l.editing).expect("editing layer").opacity;
        let after_size = h.session.state().brush.diameter;
        let ended_keys: Vec<_> = ledger.end_order.iter().map(|(k, _)| k.clone()).collect();
        let label = "desktop_brush/two_losses_in_one_batch";
        if let Some(err) = (starts.len() != 2 || ends_before_loss != 0).then(|| format!("{label}: expected 2 active starts before loss, got starts={starts:?} ends={ends_before_loss}"))
            .or_else(|| (ends_after_leave - ends_before_loss != 2).then(|| format!("{label}: expected both losses in one leave batch, got {}", ends_after_leave - ends_before_loss)))
            .or_else(|| (ended_keys != starts).then(|| format!("{label}: expected start order {starts:?}, got {ended_keys:?}")))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Lost)).then(|| format!("{label}: expected Lost ends, got {:?}", ledger.end_order)))
            .or_else(|| ((after_opacity - initial_opacity).abs() <= 0.05).then(|| format!("{label}: touch LayerOpacity did not keep moved value ({initial_opacity} -> {after_opacity})")))
            .or_else(|| ((after_size - initial_size).abs() <= 0.5).then(|| format!("{label}: mouse Size did not keep moved value ({initial_size} -> {after_size})")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let find_rect = |h: &ReproHarness, want_size: bool| {
            let layout = h.host.latest_layout();
            layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |panel, part| match part {
                    PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. } if want_size => Some(r),
                    PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), track_offset, .. }
                        if !want_size && panel == Panel::Layers => Some(track_offset.translate(r.x, r.y)),
                    _ => None,
                }).flatten()
            }).expect("double tap slider")
        };
        for (name, want_size) in [("double_tap_brush_rail", true), ("double_tap_reset_slider", false)] {
            let r = find_rect(&h, want_size);
            let pt = ReproHarness::center(r);
            let mut ledger = LiveEditLedger::default();
            for _ in 0..2 {
                send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, pt);
                send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, pt);
            }
            publish_and_drain_live(&mut h, &mut ledger);
            if ledger.total_starts() == 0 {
                failures.push(format!("{name}: expected at least one start"));
            } else if let Some(err) = ledger.balance_error(name).or_else(|| open_preview_error(&h, name)) {
                failures.push(err);
            } else {
                *controls_passed += 1;
            }
        }
    }

    {
        let mut h = Box::new(make_desktop_brush());
        h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 30.0 }).unwrap();
        sync_repro_host(&mut h);
        let size_rect = h.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
            h.host.latest_layout().parts.with_panel(hit, |_, part| {
                matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)
            }).flatten()
        }).expect("toolbar Size slider");
        let touch = PointerSource::Touch { id: 12 };
        let p0 = ReproHarness::center(size_rect);
        let p1 = [p0[0], size_rect.y + size_rect.height * 0.2];
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, touch, PointerPhase::Down, p0);
        send_live_pointer(&mut h, &mut ledger, touch, PointerPhase::Move, p1);
        let dragged = h.session.state().brush.diameter;
        let mut blur_out = crate::UiEventOutcome::default();
        h.host.dismiss_all_popups(&mut blur_out);
        ledger.drain_outcome(&mut h.session, blur_out);
        publish_and_drain_live(&mut h, &mut ledger);
        let after = h.session.state().brush.diameter;
        let label = "desktop_brush/blur_dismiss_all_popups_keeps_dragged_size";
        if let Some(err) = ((dragged - 30.0).abs() <= 1.0).then(|| format!("{label}: drag did not move Size off 30 ({dragged})"))
            .or_else(|| (ledger.end_order.len() != 1 || ledger.end_order[0].1 != LiveEditEndKind::Lost).then(|| format!("{label}: expected one Lost end, got {:?}", ledger.end_order)))
            .or_else(|| ((after - dragged).abs() > 0.05).then(|| format!("{label}: expected dragged Size {dragged}, got {after}")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
        {
            failures.push(err);
        } else {
            *controls_passed += 1;
        }
    }

    {
        let mut h = Box::new(make_live_calibration_harness());
        let cal = h.snap.pressure_calibration.as_ref().as_ref().expect("pressure calibration").clone();
        let epoch = cal.editor.controls.epoch;
        let target = layer_ui::CurveEditorTarget::Pressure { id: cal.id };
        let cid_a = ContactId::new(crate::panels::STREAM_CALIBRATION, NonZeroU64::new(901).unwrap());
        let cid_b = ContactId::new(crate::panels::STREAM_CALIBRATION, NonZeroU64::new(902).unwrap());
        let extent = [100.0, 100.0];
        let pt_a = [50.0, 50.0];
        h.session.dispatch(UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::Contact {
                epoch, phase: ContactPhase::Down, point: pt_a, extent, pick_radius: None, contact: Some(cid_a),
            },
        }).unwrap();
        let remove_a = UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::RemoveAt {
                epoch, point: pt_a, extent, point_count: None, first_point: Some(pt_a), pick_radius: None, contact: Some(cid_a),
            },
        };
        h.session.dispatch(remove_a.clone()).unwrap();
        h.session.dispatch(UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::Contact {
                epoch, phase: ContactPhase::Down, point: [40.0, 60.0], extent, pick_radius: None, contact: Some(cid_b),
            },
        }).unwrap();
        h.session.dispatch(UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::Contact {
                epoch, phase: ContactPhase::Move, point: [40.0, 25.0], extent, pick_radius: None, contact: Some(cid_b),
            },
        }).unwrap();
        let mid_pts = h.session.state().pressure_calibration.as_ref().unwrap().editor.points.clone();
        h.session.dispatch(remove_a).unwrap();
        h.session.dispatch(UiAction::CurveEditor {
            target,
            action: layer_ui::CurveEditorAction::Contact {
                epoch, phase: ContactPhase::Up, point: [40.0, 25.0], extent, pick_radius: None, contact: Some(cid_b),
            },
        }).unwrap();
        let after_pts = h.session.state().pressure_calibration.as_ref().unwrap().editor.points.clone();
        if after_pts != mid_pts {
            failures.push(format!("calibration/replayed_remove_at_spares_second_drag: expected {mid_pts:?}, got {after_pts:?}"));
        } else {
            *controls_passed += 1;
        }
    }
}

#[test]
fn rule_2_live_drags_survive_menu_open_and_close_while_buttons_cancel() {
    use crate::header::HeaderPart;
    use layer_ui::Panel;

    let make_desktop = || {
        let mut h = make_desktop_pair_harness();
        h.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        let _ = spawn_ring_bubble_for(&mut h, 2, [640.0, 440.0]);
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::ToolSettings) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
        }
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);
        h
    };

    let base = make_desktop();
    let targets = discover_live_edit_targets(&base, Platform::Gtk, DESKTOP_PAIR_VP);
    let menu_btn_pos = base.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
        matches!(base.host.latest_layout().parts.header(hit), Some(HeaderPart::MenuButton(_))).then(|| ReproHarness::center(r))
    }).expect("header MenuButton");
    let swap_pos = base.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
        base.host.latest_layout().parts.with_panel(hit, |panel, part| match part {
            PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. }
                if panel == Panel::Color && matches!(action.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap }) =>
            {
                Some(ReproHarness::center(r))
            }
            _ => None,
        }).flatten()
    }).expect("Color Swap button");
    let strength_rect = base.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
        base.host.latest_layout().parts.with_panel(hit, |_, part| {
            matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), .. }).then_some(r)
        }).flatten()
    }).expect("toolbar Strength slider");
    let canvas_blank = [DESKTOP_PAIR_VP[0] * 0.5, DESKTOP_PAIR_VP[1] * 0.8];

    let sources = [
        PointerSource::Touch { id: 1 },
        PointerSource::Pen { tool_id: 2 },
        PointerSource::Mouse { button: ctk::MouseButton::Primary },
    ];
    let mut seen_labels = std::collections::HashSet::new();
    let mut controls_passed = 0usize;
    let mut failures = Vec::new();

    for target in &targets {
        if !seen_labels.insert(target.label.clone()) {
            continue;
        }
        for &drag_source in &sources {
            let helper_source = match drag_source {
                PointerSource::Mouse { .. } => PointerSource::Touch { id: 9 },
                _ => PointerSource::Mouse { button: ctk::MouseButton::Primary },
            };
            let tag = format!("{} ({drag_source:?})", target.label);
            let mut h = make_desktop();
            let before = LiveDomainSnapshot::capture(&h.session, target.domain);
            let mut ledger = LiveEditLedger::default();

            send_live_pointer(&mut h, &mut ledger, drag_source, PointerPhase::Down, target.pos);
            send_live_pointer(&mut h, &mut ledger, drag_source, PointerPhase::Move, target.move_mid);
            if ledger.total_starts() == 0 {
                continue;
            }
            let mid = LiveDomainSnapshot::capture(&h.session, target.domain);

            send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Down, menu_btn_pos);
            send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Up, menu_btn_pos);
            let built = h.build();
            ledger.drain_build(&mut h.session, built);
            if h.host.active_menu_popup().is_none() {
                failures.push(format!("{tag}: menu did not open"));
                continue;
            }
            if ledger.total_ends() != 0 || !h.host.has_pointer_capture() {
                failures.push(format!("{tag}: menu open ended live drag (ends={}, capture={})", ledger.total_ends(), h.host.has_pointer_capture()));
                continue;
            }

            send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Down, canvas_blank);
            send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Up, canvas_blank);
            if h.host.active_menu_popup().is_some() {
                let closed = h.host.close_menu_popup();
                ledger.drain_outcome(&mut h.session, closed);
            }
            if ledger.total_ends() != 0 || !h.host.has_pointer_capture() {
                failures.push(format!("{tag}: menu close ended live drag (ends={}, capture={})", ledger.total_ends(), h.host.has_pointer_capture()));
                continue;
            }

            send_live_pointer(&mut h, &mut ledger, drag_source, PointerPhase::Move, target.move_end);
            send_live_pointer(&mut h, &mut ledger, drag_source, PointerPhase::Up, target.move_end);
            publish_and_drain_live(&mut h, &mut ledger);
            let committed = LiveDomainSnapshot::capture(&h.session, target.domain);

            if let Some(err) = ledger.balance_error(&tag).or_else(|| open_preview_error(&h, &tag)) {
                failures.push(err);
                continue;
            }
            if mid.value_changed_from(&before) && !committed.value_changed_from(&before) {
                failures.push(format!("{tag}: committed drag lost its changed value across menu open/close"));
                continue;
            }

            if target.domain == LiveEditDomain::Brush && target.label == "Panel::Toolbar::BrushSlider" {
                let str_p0 = ReproHarness::center(strength_rect);
                let str_p1 = [str_p0[0], strength_rect.y + strength_rect.height * 0.25];
                let mut str_ledger = LiveEditLedger::default();
                for (phase, pt) in [(PointerPhase::Down, str_p0), (PointerPhase::Move, str_p1), (PointerPhase::Up, str_p1)] {
                    send_live_pointer(&mut h, &mut str_ledger, helper_source, phase, pt);
                }
                publish_and_drain_live(&mut h, &mut str_ledger);
                if (h.session.state().brush.diameter - committed.brush_diameter).abs() > 0.01 {
                    failures.push(format!("{tag}: subsequent Strength drag rolled back Size"));
                    continue;
                }
            }

            if let Some(err) = assert_fresh_drag_works(&mut h, target, drag_source, &tag) {
                failures.push(err);
            }
        }
    }

    for &btn_source in &sources {
        let helper_source = match btn_source {
            PointerSource::Mouse { .. } => PointerSource::Touch { id: 9 },
            _ => PointerSource::Mouse { button: ctk::MouseButton::Primary },
        };
        let mut h = make_desktop();
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, btn_source, PointerPhase::Down, swap_pos);
        if !h.host.has_pointer_capture() {
            failures.push(format!("swap_button ({btn_source:?}): did not capture"));
            continue;
        }
        send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Down, menu_btn_pos);
        send_live_pointer(&mut h, &mut ledger, helper_source, PointerPhase::Up, menu_btn_pos);
        if h.host.has_pointer_capture() {
            failures.push(format!("swap_button ({btn_source:?}): menu open did not cancel held button"));
            continue;
        }
        h.now += 10 * MS;
        let ev = PointerEvent::from_source(btn_source, PointerPhase::Up, swap_pos, h.viewport, h.now).with_device_ns(h.now);
        let up = h.host.dispatch_pointer(ev);
        if up.ui_actions().any(|a| matches!(a.unscoped(), UiAction::Color { action: layer_ui::ColorAction::Swap })) {
            failures.push(format!("swap_button ({btn_source:?}): cancelled button activated on lift"));
        } else {
            controls_passed += 1;
        }
    }

    {
        let mut h = make_desktop();
        let opacity_rect = h.host.latest_layout().hits.iter_owned().find_map(|(&r, _, &hit)| {
            h.host.latest_layout().parts.with_panel(hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), track_offset, .. }
                    if panel == Panel::Layers => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("Layers horizontal opacity slider");
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let helper = PointerSource::Touch { id: 9 };
        let p0 = [opacity_rect.x + opacity_rect.width * 0.85, opacity_rect.y + opacity_rect.height * 0.5];
        let p_vert = [p0[0], p0[1] + 24.0];
        let p_horiz = [opacity_rect.x + opacity_rect.width * 0.25, p_vert[1]];
        let before = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::DocumentEffect);
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, p0);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, p_vert);
        let moves_before_menu = ledger.moves;
        send_live_pointer(&mut h, &mut ledger, helper, PointerPhase::Down, menu_btn_pos);
        send_live_pointer(&mut h, &mut ledger, helper, PointerPhase::Up, menu_btn_pos);
        let built = h.build();
        ledger.drain_build(&mut h.session, built);
        let menu_opened = h.host.active_menu_popup().is_some();
        let spared_on_open = ledger.total_ends() == 0 && h.host.has_pointer_capture();
        send_live_pointer(&mut h, &mut ledger, helper, PointerPhase::Down, canvas_blank);
        send_live_pointer(&mut h, &mut ledger, helper, PointerPhase::Up, canvas_blank);
        if h.host.active_menu_popup().is_some() {
            let closed = h.host.close_menu_popup();
            ledger.drain_outcome(&mut h.session, closed);
        }
        let spared_on_close = ledger.total_ends() == 0 && h.host.has_pointer_capture();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, p_horiz);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, p_horiz);
        publish_and_drain_live(&mut h, &mut ledger);
        let after = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::DocumentEffect);
        let label = "vertical_drag_before_menu_open";
        if let Some(err) = (moves_before_menu != 0).then(|| format!("{label}: expected 0 edit Moves on vertical drag, got {moves_before_menu}"))
            .or_else(|| (!menu_opened).then(|| format!("{label}: menu did not open")))
            .or_else(|| (!spared_on_open).then(|| format!("{label}: vertical drag was not spared on menu open")))
            .or_else(|| (!spared_on_close).then(|| format!("{label}: vertical drag was not spared on menu close")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
            .or_else(|| (!after.value_changed_from(&before)).then(|| format!("{label}: horizontal drag after menu did not commit")))
        {
            failures.push(err);
        } else {
            controls_passed += 1;
        }
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        sync_repro_host(&mut h);
        let initial_size = h.session.state().brush.diameter;
        let selected_layer = h.snap.document.layer_tools.editing_layer.as_ref().expect("selected paint layer").id;
        let (size_rect, grip_rect) = {
            let layout = h.host.latest_layout();
            let size_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(r)).flatten()
            }).expect("toolbar Size slider");
            let grip_rect = layout.hits.iter_owned().find_map(|(&r, _, &hit)| {
                layout.parts.with_panel(hit, |_, part| match part {
                    PanelPart::LayerRow { id, geometry, .. } if *id == selected_layer => geometry.at_hit(r).grip,
                    _ => None,
                }).flatten()
            }).expect("selected layer row grip");
            (size_rect, grip_rect)
        };
        let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let finger = PointerSource::Touch { id: 1 };
        let size_track = [size_rect.x + size_rect.width * 0.5, size_rect.y + size_rect.height * 0.25];
        let on_grip = [grip_rect.max_x() - 1.0, grip_rect.y + grip_rect.height * 0.5];
        let off_grip = [grip_rect.max_x() + 1.5, grip_rect.y + grip_rect.height * 0.5];
        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, size_track);
        let changed_on_down = (h.session.state().brush.diameter - initial_size).abs() > 0.5;
        send_live_pointer(&mut h, &mut ledger, finger, PointerPhase::Down, on_grip);
        send_live_pointer(&mut h, &mut ledger, finger, PointerPhase::Move, off_grip);
        let due = h.host.next_timer_ns().expect("hold timer armed").max(h.now + ctk::LONG_PRESS_NS);
        h.now = due;
        let hold_out = h.host.tick_timers(h.now);
        let requested_menu = hold_out.ui_actions().any(|a| matches!(a, UiAction::LayerContextMenu { target, .. } if target.layer == selected_layer));
        ledger.drain_outcome(&mut h.session, hold_out);
        publish_and_drain_live(&mut h, &mut ledger);
        let menu_opened = h.host.active_menu_popup().is_some();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, size_track);
        send_live_pointer(&mut h, &mut ledger, finger, PointerPhase::Up, off_grip);
        let closed = h.host.close_menu_popup();
        ledger.drain_outcome(&mut h.session, closed);
        publish_and_drain_live(&mut h, &mut ledger);
        let label = "unmoved_size_track_with_finger_grip_hold_delayed_menu";
        if let Some(err) = (!changed_on_down).then(|| format!("{label}: track press did not change Size on Down"))
            .or_else(|| (!requested_menu).then(|| format!("{label}: finger hold did not request LayerContextMenu")))
            .or_else(|| (!menu_opened).then(|| format!("{label}: delayed layer menu did not open")))
            .or_else(|| ledger.balance_error(label))
            .or_else(|| open_preview_error(&h, label))
            .or_else(|| ((h.session.state().brush.diameter - initial_size).abs() >= 0.01).then(|| format!("{label}: expected old Size {initial_size}, got {}", h.session.state().brush.diameter)))
            .or_else(|| (!ledger.end_order.iter().all(|(_, kind)| *kind == LiveEditEndKind::Cancel)).then(|| format!("{label}: expected Cancel, got {:?}", ledger.end_order)))
        {
            failures.push(err);
        } else {
            controls_passed += 1;
        }
    }

    assert!(controls_passed > 0, "expected passing button-cancellation controls");
    assert!(
        failures.is_empty(),
        "rule 2 failures ({} failed, {controls_passed} controls passed):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn rule_3_late_cancel_for_retired_edit_spares_active_edit() {
    use layer_ui::Panel;

    let make_desktop = || {
        let mut h = make_desktop_pair_harness();
        h.session.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);
        h
    };
    let make_two_ring_bubbles = || {
        let mut h = ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator);
        let _ = spawn_ring_bubble_for(&mut h, 1, [560.0, 420.0]);
        let _ = spawn_ring_bubble_for(&mut h, 2, [880.0, 420.0]);
        sync_repro_host(&mut h);
        h
    };

    type LayoutMaker = fn() -> ReproHarness;
    let layouts: &[(&str, [f32; 2], LayoutMaker)] = &[
        ("desktop", DESKTOP_PAIR_VP, make_desktop),
        ("hdr_bubbles", DESKTOP_PAIR_VP, make_live_hdr_bubbles_harness),
        ("proof_sdr", DESKTOP_PAIR_VP, make_live_proof_sdr_harness),
        ("calibration", [1400.0, 900.0], make_live_calibration_harness),
    ];

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut controls_passed = 0usize;
    let mut failures = Vec::new();
    let mut seen_kinds = std::collections::BTreeSet::new();

    for &(layout_name, vp, make_h) in layouts {
        let base = make_h();
        let targets = discover_live_edit_targets(&base, Platform::Gtk, vp);
        for target in targets.into_iter().filter(|t| !t.source.is_touch() && t.started_on_down) {
            if !seen_kinds.insert(target.key_kind) {
                continue;
            }
            let tag = format!("{layout_name}/{}", target.label);
            let mut h = make_h();
            let mut ledger_a = LiveEditLedger::default();
            send_live_pointer(&mut h, &mut ledger_a, mouse, PointerPhase::Down, target.pos);
            send_live_pointer(&mut h, &mut ledger_a, mouse, PointerPhase::Cancel, target.pos);
            publish_and_drain_live(&mut h, &mut ledger_a);
            let Some(cancel_a) = ledger_a.cancels.pop() else {
                failures.push(format!("{tag}: edit A Cancel emitted no cancel command"));
                continue;
            };

            let before_b = LiveDomainSnapshot::capture(&h.session, target.domain);
            let mut ledger_b = LiveEditLedger::default();
            send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Down, target.pos);
            send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Move, target.move_mid);
            send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Move, target.move_end);
            let during_b = LiveDomainSnapshot::capture(&h.session, target.domain);
            if !during_b.value_changed_from(&before_b) {
                failures.push(format!("{tag}: edit B did not change value before late Cancel A"));
                continue;
            }

            let mut late = LiveEditLedger::default();
            late.dispatch_replay(&mut h.session, cancel_a);

            send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Up, target.move_end);
            publish_and_drain_live(&mut h, &mut ledger_b);
            let after_b = LiveDomainSnapshot::capture(&h.session, target.domain);

            if !after_b.value_changed_from(&before_b) {
                failures.push(format!("{tag}: late Cancel A rolled back active edit B"));
            } else if let Some(err) = ledger_b.balance_error(&tag)
                .or_else(|| open_preview_error(&h, &tag))
                .or_else(|| assert_fresh_drag_works(&mut h, &target, mouse, &tag))
            {
                failures.push(err);
            } else {
                controls_passed += 1;
            }
        }
    }

    {
        let mut h = make_two_ring_bubbles();
        let ids: Vec<u32> = h.snap.bubbles.iter().map(|b| b.view.id).collect();
        assert!(ids.len() >= 2, "expected two brush bubbles");
        let (id_a, id_b) = (ids[0], ids[1]);
        let open_rings = |h: &mut ReproHarness, id: u32| -> ([f32; 2], [f32; 2]) {
            if h.snap.bubbles.iter().find(|b| b.view.id == id).is_some_and(|b| b.view.rings.is_empty()) {
                h.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Tap { id, position: [0.0, 0.0] } }).unwrap();
                sync_repro_host(h);
            }
            if h.snap.bubbles.iter().find(|b| b.view.id == id).is_some_and(|b| b.view.rings.is_empty()) {
                h.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::ToggleSliders { id } }).unwrap();
                sync_repro_host(h);
            }
            let b = h.snap.bubbles.iter().find(|b| b.view.id == id).unwrap();
            assert!(!b.view.rings.is_empty(), "bubble {id} must show rings");
            let c = h.snap.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let arc = b.view.rings[0].arc;
            let a0 = arc.point(0.25);
            let a1 = arc.point(0.80);
            ([c[0] + a0[0], c[1] + a0[1]], [c[0] + a1[0], c[1] + a1[1]])
        };
        let (a0, _) = open_rings(&mut h, id_a);
        let mut ledger_a = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger_a, mouse, PointerPhase::Down, a0);
        send_live_pointer(&mut h, &mut ledger_a, mouse, PointerPhase::Cancel, a0);
        publish_and_drain_live(&mut h, &mut ledger_a);
        let cancel_a = ledger_a.cancels.pop().expect("ring A cancel");

        let (b0, b1) = open_rings(&mut h, id_b);
        let before_b = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Brush);
        let mut ledger_b = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Down, b0);
        send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Move, b1);
        let during_b = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Brush);
        assert!(during_b.value_changed_from(&before_b), "ring B must change value");

        let mut late = LiveEditLedger::default();
        late.dispatch_replay(&mut h.session, cancel_a);

        send_live_pointer(&mut h, &mut ledger_b, mouse, PointerPhase::Up, b1);
        publish_and_drain_live(&mut h, &mut ledger_b);
        let after_b = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Brush);
        if !after_b.value_changed_from(&before_b) {
            failures.push("cross_bubble_ring/A_cancel_spares_B: late Cancel from ring bubble A rolled back ring bubble B".to_owned());
        }
    }

    assert!(
        failures.is_empty() && controls_passed > 0,
        "rule 3 failures ({} failed, {controls_passed} controls passed, kinds={seen_kinds:?}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn host_runs_disjoint_edits_together_and_drops_refused_bound_follow_ups() {
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let pen = PointerSource::Pen { tool_id: 41 };

    for wheel_first in [false, true] {
        let mut h = Box::new(make_desktop_pair_harness());
        h.session.dispatch(UiAction::Color { action: layer_ui::ColorAction::Shape { shape: layer_ui::ColorShape::Circle } }).unwrap();
        sync_repro_host(&mut h);
        let targets = discover_live_edit_targets(&h, Platform::Gtk, DESKTOP_PAIR_VP);
        let size_t = targets.iter().find(|t| t.domain == LiveEditDomain::Brush && !t.source.is_touch()).expect("Size slider target").clone();
        let wheel_t = targets.iter().find(|t| t.key_kind == 20 && !t.source.is_touch()).expect("Color wheel target").clone();
        let before_brush = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Brush);
        let before_color = LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Color);
        let mut ledger = LiveEditLedger::default();
        if wheel_first {
            send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, wheel_t.pos);
            send_live_pointer(&mut h, &mut ledger, pen, PointerPhase::Down, size_t.pos);
        } else {
            send_live_pointer(&mut h, &mut ledger, pen, PointerPhase::Down, size_t.pos);
            send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, wheel_t.pos);
        }
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Move, wheel_t.move_end);
        send_live_pointer(&mut h, &mut ledger, pen, PointerPhase::Move, size_t.move_end);
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, wheel_t.move_end);
        send_live_pointer(&mut h, &mut ledger, pen, PointerPhase::Up, size_t.move_end);
        publish_and_drain_live(&mut h, &mut ledger);
        assert!(LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Brush).value_changed_from(&before_brush), "wheel_first={wheel_first}: Size changed");
        assert!(LiveDomainSnapshot::capture(&h.session, LiveEditDomain::Color).value_changed_from(&before_color), "wheel_first={wheel_first}: Color changed");
        assert_eq!(ledger.balance_error("disjoint_wheel_and_size"), None);
        assert_eq!(open_preview_error(&h, "disjoint_wheel_and_size"), None);
    }

    {
        let mut h = Box::new(make_desktop_pair_harness());
        h.session.dispatch(UiAction::Invoke { command: CommandId::Gradient }).unwrap();
        h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        sync_repro_host(&mut h);
        let grad_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                crate::panels::PanelPart::GradientBar { tap_color: Some(_), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("gradient bar");
        let track = layer_ui::GradientTrack::new(grad_rect.width);
        let stop0 = [grad_rect.x + track.x(0.0), grad_rect.y + grad_rect.height * 0.5];
        let layer_id = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
        let op_down = UiAction::Effect {
            action: layer_ui::EffectAction::Gesture {
                phase: ContactPhase::Down,
                action: Box::new(layer_ui::EffectAction::LayerOpacity { layer: layer_id, opacity: 0.7 }),
            },
        };
        let op_ref = h.snap.controls.find_action(layer_ui::ControlSurface::LayerProperties, &op_down).unwrap();
        let op_id = layer_ui::ContactId::new(88, std::num::NonZeroU64::new(1).unwrap());
        assert!(h.session.dispatch(ControlInput::down(op_ref, op_id, 0, op_down)).unwrap().control_admitted);
        let reqs_before = h.session.state().requests.len();

        let mut ledger = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Down, stop0);
        h.session.dispatch(ControlInput::lost(op_id)).unwrap();
        send_live_pointer(&mut h, &mut ledger, mouse, PointerPhase::Up, stop0);
        publish_and_drain_live(&mut h, &mut ledger);
        assert_eq!(h.session.state().requests.len(), reqs_before, "refused gradient stop tap never opens color menu even after blocker lifts");

        let mut fresh = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut fresh, mouse, PointerPhase::Down, stop0);
        send_live_pointer(&mut h, &mut fresh, mouse, PointerPhase::Up, stop0);
        publish_and_drain_live(&mut h, &mut fresh);
        assert_eq!(h.session.state().requests.len(), reqs_before + 1, "fresh gradient stop tap opens color menu");
    }

    {
        let mut h = Box::new(ReproHarness::new(Platform::Gtk, DESKTOP_PAIR_VP, WorkspacePreset::Illustrator));
        let _ = spawn_ring_bubble_for(&mut h, 1, [560.0, 420.0]);
        sync_repro_host(&mut h);
        let id_a = h.snap.bubbles[0].view.id;
        if h.snap.bubbles[0].view.rings.is_empty() {
            h.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::ToggleSliders { id: id_a } }).unwrap();
            sync_repro_host(&mut h);
        }
        let b = h.snap.bubbles.iter().find(|b| b.view.id == id_a).unwrap();
        let c = h.snap.bubble_placements.iter().find(|p| p.id == id_a).unwrap().center;
        let arc_pt = b.view.rings[0].arc.point(0.8);
        let ring_pt = [c[0] + arc_pt[0], c[1] + arc_pt[1]];

        let mut first = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut first, mouse, PointerPhase::Down, ring_pt);
        send_live_pointer(&mut h, &mut first, mouse, PointerPhase::Up, ring_pt);
        publish_and_drain_live(&mut h, &mut first);
        let changed_size = h.session.state().brush.diameter;

        let sz_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(changed_size), gesture_id: 0 };
        let sz_ref = h.snap.controls.find_action(layer_ui::ControlSurface::Toolbar, &sz_down).unwrap();
        let block_id = layer_ui::ContactId::new(89, std::num::NonZeroU64::new(1).unwrap());
        assert!(h.session.dispatch(ControlInput::down(sz_ref, block_id, 0, sz_down)).unwrap().control_admitted);

        let mut second = LiveEditLedger::default();
        send_live_pointer(&mut h, &mut second, mouse, PointerPhase::Down, ring_pt);
        h.session.dispatch(ControlInput::lost(block_id)).unwrap();
        send_live_pointer(&mut h, &mut second, mouse, PointerPhase::Up, ring_pt);
        publish_and_drain_live(&mut h, &mut second);
        assert!((h.session.state().brush.diameter - changed_size).abs() < 0.5, "refused bubble double-tap never resets ring even after blocker lifts");
    }
}

#[test]
fn delayed_number_press_refreshes_on_unrelated_change_and_drops_stale_vector_path_and_brush_switch() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;
    use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
    use layer_ui::BrushSettingsSection;
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let vp = [1440.0, 900.0];
    {
        let mut doc = layer_core::Document::new(
            layer_core::PortableId::random(), 600, 600,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let geom = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([140., 200.]), Anchor::corner([420., 200.])], false)]).unwrap();
        let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 18.))]);
        let path = PathItem::new(ItemId(1), Arc::new(geom), Arc::new(style));
        let (vlayer, edit) = doc.create_vector_layer_edit("Lines", VectorObject::from_records(vec![Record::Path(path)]), None, 0).unwrap();
        doc.apply(edit).unwrap();
        doc.working.occurrence = Some(vlayer);
        let mut session = UiSession::new_localized(
            DummyRenderer::default(), doc, vp.map(|v| v as u32), Platform::Gtk,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        ).unwrap();
        let capture = WorkspaceCapture::from_template(&WorkspacePreset::Illustrator.layout(Platform::Gtk)).unwrap();
        session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        let mut h = ReproHarness::from_session(session, Platform::Gtk, vp, WorkspacePreset::Illustrator);

        h.apply_user([UiAction::Invoke { command: CommandId::SelectAll }]);
        assert_eq!(h.snap.canvas_bar.as_ref().as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPaths));
        assert!((h.snap.tool_setting("size").expect("path A size").value - 18.0).abs() < 0.1);

        let readout_rect = |h: &ReproHarness| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(r, hit)| {
                matches!(
                    layout.parts.panel(*hit),
                    Some((_, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("size"), .. }))
                ).then_some(*r)
            }).expect("path width NumericReadout")
        };
        let label_rect = |h: &ReproHarness| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(r, hit)| {
                matches!(
                    layout.parts.panel(*hit),
                    Some((_, PanelPart::NumericLabel { id: crate::SliderId::ToolSetting("size"), .. }))
                ).then_some(*r)
            })
        };

        let r_a = readout_rect(&h);
        let p_a = ReproHarness::center(r_a);
        assert_eq!(h.send_mouse(PointerPhase::Down, p_a, 10), 0, "delayed readout press emits no Down yet");
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
        assert!((h.snap.tool_setting("size").expect("path B size").value - 18.0).abs() < 0.1);

        assert_eq!(h.send_mouse(PointerPhase::Move, [p_a[0], p_a[1] - 40.0], 10), 0, "stale delayed scrub on path A must emit nothing");
        assert_eq!(h.send_mouse(PointerPhase::Up, [p_a[0], p_a[1] - 40.0], 10), 0, "stale lift must emit nothing");

        if let Some(lbl) = label_rect(&h) {
            let l_pt = ReproHarness::center(lbl);
            assert_eq!(h.send_mouse(PointerPhase::Down, l_pt, 10), 0);
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
            assert_eq!(h.send_mouse(PointerPhase::Up, l_pt, 10), 0, "stale label tap must emit nothing");
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ClearSelected });
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
        }

        let r_b = readout_rect(&h);
        let p_b = ReproHarness::center(r_b);
        h.send_mouse(PointerPhase::Down, p_b, 10);
        assert!(h.send_mouse(PointerPhase::Move, [p_b[0], p_b[1] - 40.0], 10) > 0, "fresh B drag must work");
        h.send_mouse(PointerPhase::Up, [p_b[0], p_b[1] - 40.0], 10);
        h.apply_pending_up_to(None);
        let width_b = h.snap.tool_setting("size").unwrap().value;
        assert!((width_b - 18.0).abs() > 0.5, "fresh B drag updated path B width: {width_b}");
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ClearSelected });
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
        assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1, "path A stayed 18 px");

        let click_and_type_20 = |h: &mut ReproHarness| {
            let r = readout_rect(h);
            let p = ReproHarness::center(r);
            assert_eq!(h.send_mouse(PointerPhase::Down, p, 10), 0);
            assert_eq!(h.send_mouse(PointerPhase::Up, p, 10), 0);
            h.build();
            assert!(h.host.text_input_active(), "clicking readout opens number editor");
            for ch in ["2", "0"] {
                h.now += 10 * MS;
                let key = ctk::KeyPress { keysym: ch.as_bytes()[0] as u32, utf8: ch.into(), modifiers: Default::default() };
                let out = h.host.key_event(&key, h.now);
                assert_eq!(h.queue_outcome(out), 0);
            }
        };
        let readout_shown = |h: &mut ReproHarness| {
            h.build();
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(_, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("size"), value, .. })) => Some(value),
                _ => None,
            }).expect("shown size readout value")
        };

        for blur_to_canvas in [false, true] {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
            assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1);
            click_and_type_20(&mut h);
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
            assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1);

            h.now += 10 * MS;
            let out = if blur_to_canvas {
                h.host.focus_canvas(h.now)
            } else {
                let enter = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: Default::default() };
                h.host.key_event(&enter, h.now)
            };
            assert_eq!(h.queue_outcome(out), 0, "blur={blur_to_canvas}: stale focused editor emits no action on B");
            assert!(!h.host.text_input_active(), "blur={blur_to_canvas}: stale focused editor closes on miss");
            assert!((readout_shown(&mut h) - 18.0).abs() < 0.1, "blur={blur_to_canvas}: no optimistic 20 on B");
            assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1, "blur={blur_to_canvas}: B stayed 18");
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ClearSelected });
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
            assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1, "blur={blur_to_canvas}: A stayed 18");
        }

        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
        assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1);
        click_and_type_20(&mut h);
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
        assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1);
        let r_wheel = readout_rect(&h);
        h.now += 10 * MS;
        let out = h.host.scroll_event(ReproHarness::center(r_wheel), [0.0, -1.0], h.now);
        assert_eq!(h.queue_outcome(out), 1, "stale focused wheel emits only one step on B");
        assert!(!h.host.text_input_active(), "stale focused wheel drops stale editor");
        assert!((readout_shown(&mut h) - 19.0).abs() < 0.1, "B readout shows 19 before dispatch");
        h.apply_pending_up_to(None);
        assert!((h.snap.tool_setting("size").unwrap().value - 19.0).abs() < 0.1, "B width is 19 after dispatch");
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ClearSelected });
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
        assert!((h.snap.tool_setting("size").unwrap().value - 18.0).abs() < 0.1, "A stayed 18 after wheel on B");

        click_and_type_20(&mut h);
        let r_same = readout_rect(&h);
        h.now += 10 * MS;
        let out = h.host.scroll_event(ReproHarness::center(r_same), [0.0, -1.0], h.now);
        assert_eq!(h.queue_outcome(out), 2, "same target wheel commits typed 20 and steps to 21");
        h.apply_pending_up_to(None);
        assert!((h.snap.tool_setting("size").unwrap().value - 21.0).abs() < 0.1, "same target reaches 21");
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 18.0 });

        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::SelectAll });
        click_and_type_20(&mut h);
        let layer_id = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
        h.dispatch_and_publish(UiAction::Effect { action: EffectAction::LayerOpacity { layer: layer_id, opacity: 0.65 } });
        h.now += 10 * MS;
        let enter = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: Default::default() };
        let out = h.host.key_event(&enter, h.now);
        assert!(h.queue_outcome(out) > 0, "unrelated publication on A accepts 20");
        h.apply_pending_up_to(None);
        assert!((h.snap.tool_setting("size").unwrap().value - 20.0).abs() < 0.1, "A updated to 20 after unrelated publication");

        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::DuplicateVectorPaths });
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 18.0 });
        click_and_type_20(&mut h);
        h.now += 10 * MS;
        let out = h.host.focus_canvas(h.now);
        assert!(h.queue_outcome(out) > 0, "fresh B edit accepts 20 on blur");
        h.apply_pending_up_to(None);
        assert!((h.snap.tool_setting("size").unwrap().value - 20.0).abs() < 0.1, "fresh B edit updated B to 20");
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Invoke { command: CommandId::Fill }]);
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.10 });
        let rev0 = h.snap.controls.surface(ControlSurface::ToolPanel).unwrap().revision;
        let layout = h.host.latest_layout();
        let tol_r = layout.hits.iter().find_map(|(r, hit)| {
            matches!(
                layout.parts.panel(*hit),
                Some((_, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("tolerance"), .. }))
            ).then_some(*r)
        }).expect("tolerance NumericReadout");
        let pt = ReproHarness::center(tol_r);
        assert_eq!(h.send_mouse(PointerPhase::Down, pt, 10), 0);

        let layer_id = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
        h.session.dispatch(UiAction::Effect { action: EffectAction::LayerOpacity { layer: layer_id, opacity: 0.55 } }).unwrap();
        h.session.dispatch(UiAction::Invoke { command: CommandId::EdgesGrowShrink }).unwrap();
        h.publish();
        assert_ne!(h.snap.controls.surface(ControlSurface::ToolPanel).unwrap().revision, rev0, "ToolPanel revision bumped");

        assert!(h.send_mouse(PointerPhase::Move, [pt[0], pt[1] - 30.0], 10) > 0, "delayed scrub refreshes after unrelated change");
        h.send_mouse(PointerPhase::Up, [pt[0], pt[1] - 30.0], 10);
        h.apply_pending_up_to(None);
        let tol_after = h.snap.tool_setting("tolerance").unwrap().value;
        assert!(tol_after > 0.105, "refreshed Tolerance scrub applied: {tol_after}");
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Main } },
        ]);
        let pen_btn = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |part| {
                matches!(part, OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting(_)), target: FormTarget::Pen })).then_some(*r)
            }).flatten()
        }).expect("BrushSettings Pen dynamics button");
        let pb = ReproHarness::center(pen_btn);
        h.send_mouse(PointerPhase::Down, pb, 10);
        h.send_mouse(PointerPhase::Up, pb, 10);
        h.build();
        let find_form_readout = |h: &ReproHarness, want_dyn: bool| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(r, hit)| {
                layout.parts.with_overlay(*hit, |part| match part {
                    OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Dynamic(id)), target: FormTarget::Readout }) if want_dyn => Some((*r, *id)),
                    OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting(id)), target: FormTarget::Readout }) if !want_dyn => Some((*r, *id)),
                    _ => None,
                }).flatten()
            })
        };

        let has_control = |h: &ReproHarness| h.pending.iter().any(|(_, c)| matches!(c, crate::SessionCommand::Ui { action: UiAction::Control { .. }, .. }));
        let (dyn_r, dyn_id) = find_form_readout(&h, true).expect("BrushSettings Dynamic readout");
        let dyn_before = h.snap.brush_settings.as_ref().unwrap().sections.iter()
            .flat_map(|s| &s.rows).flat_map(|r| &r.setting.details.dynamics)
            .find(|d| d.setting.id == dyn_id).unwrap().setting.value;
        let dyn_pt = ReproHarness::center(dyn_r);
        h.send_mouse(PointerPhase::Down, dyn_pt, 10);
        assert!(!has_control(&h), "delayed Dynamic press emits no ControlInput yet");
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "opacity".into(), value: 0.72 });
        assert!(h.send_mouse(PointerPhase::Move, [dyn_pt[0], dyn_pt[1] - 35.0], 10) > 0, "Dynamic delayed scrub refreshes");
        h.send_mouse(PointerPhase::Up, [dyn_pt[0], dyn_pt[1] - 35.0], 10);
        h.apply_pending_up_to(None);
        let dyn_after = h.snap.brush_settings.as_ref().unwrap().sections.iter()
            .flat_map(|s| &s.rows).flat_map(|r| &r.setting.details.dynamics)
            .find(|d| d.setting.id == dyn_id).unwrap().setting.value;
        assert!((dyn_after - dyn_before).abs() > 1e-3, "BrushSettings dynamic readout updated: {dyn_before} -> {dyn_after}");

        h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Stroke } }]);
        let (ord_r, ord_id) = find_form_readout(&h, false).expect("BrushSettings ordinary readout");
        let ord_pt = ReproHarness::center(ord_r);
        h.send_mouse(PointerPhase::Down, ord_pt, 10);
        assert!(!has_control(&h), "delayed ordinary press emits no ControlInput yet");
        let before_preset = h.snap.brush.brush.preset;
        h.session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        h.publish();
        assert_ne!(h.snap.brush.brush.preset, before_preset);
        let replacement_before = h.snap.brush_settings.as_ref().unwrap().row(ord_id).map(|r| r.setting.value);
        h.send_mouse(PointerPhase::Move, [ord_pt[0], ord_pt[1] - 35.0], 10);
        h.send_mouse(PointerPhase::Up, [ord_pt[0], ord_pt[1] - 35.0], 10);
        assert!(!has_control(&h), "brush switch drops delayed BrushSettings scrub");
        assert_eq!(h.snap.brush_settings.as_ref().unwrap().row(ord_id).map(|r| r.setting.value), replacement_before);

        h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Main } }]);
        let all_readouts: Vec<_> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |part| match part {
                OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting(id)), target: FormTarget::Readout }) => Some((*r, *id)),
                _ => None,
            }).flatten()
        }).collect();
        assert!(all_readouts.len() >= 2, "Main section needs at least two readouts: {all_readouts:?}");
        let (r0, id0) = all_readouts[0];
        let (r1, id1) = all_readouts[1];
        let v0_before = h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value;
        let v1_before = h.snap.brush_settings.as_ref().unwrap().row(id1).unwrap().setting.value;
        let p0 = ReproHarness::center(r0);
        h.send_mouse(PointerPhase::Down, p0, 10);
        h.send_mouse(PointerPhase::Up, p0, 10);
        h.build();
        assert!(h.host.text_input_active());
        for ch in ["2", "5"] {
            h.now += 10 * MS;
            let key = ctk::KeyPress { keysym: ch.as_bytes()[0] as u32, utf8: ch.into(), modifiers: Default::default() };
            let out = h.host.key_event(&key, h.now);
            assert_eq!(h.queue_outcome(out), 0);
        }
        h.now += 10 * MS;
        let out = h.host.scroll_event(ReproHarness::center(r1), [0.0, 1.0], h.now);
        assert_eq!(h.queue_outcome(out), 2, "wheel on a different field keeps both commit and step untouched");
        h.apply_pending_up_to(None);
        let v0_after = h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value;
        let v1_after = h.snap.brush_settings.as_ref().unwrap().row(id1).unwrap().setting.value;
        assert!((v0_after - v0_before).abs() > 1e-4, "focused field committed on wheel over different field: {v0_before} -> {v0_after}");
        assert!((v1_after - v1_before).abs() > 1e-4, "different field stepped on wheel: {v1_before} -> {v1_after}");

        let p0 = ReproHarness::center(r0);
        h.send_mouse(PointerPhase::Down, p0, 10);
        h.send_mouse(PointerPhase::Up, p0, 10);
        h.build();
        assert!(h.host.text_input_active());
        for ch in ["5", "0"] {
            h.now += 10 * MS;
            let key = ctk::KeyPress { keysym: ch.as_bytes()[0] as u32, utf8: ch.into(), modifiers: Default::default() };
            let out = h.host.key_event(&key, h.now);
            assert_eq!(h.queue_outcome(out), 0);
        }
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        let gpen_before = h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value;
        let r0_gpen = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |part| {
                matches!(part, OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting(id)), target: FormTarget::Readout }) if *id == id0).then_some(*r)
            }).flatten()
        }).expect("GPen readout after switch");
        h.now += 10 * MS;
        let out = h.host.scroll_event(ReproHarness::center(r0_gpen), [0.0, -1.0], h.now);
        assert_eq!(h.queue_outcome(out), 1, "stale BrushSettings wheel emits one step from shown value");
        assert!(!h.host.text_input_active());
        h.apply_pending_up_to(None);
        let gpen_after = h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value;
        assert!((gpen_after - gpen_before).abs() > 1e-4 && (gpen_after - 50.0).abs() > 5.0, "GPen stepped once from shown value, not from typed 50: {gpen_before} -> {gpen_after}");

        let p0 = ReproHarness::center(r0_gpen);
        h.send_mouse(PointerPhase::Down, p0, 10);
        h.send_mouse(PointerPhase::Up, p0, 10);
        h.build();
        assert!(h.host.text_input_active());
        for ch in ["5", "0"] {
            h.now += 10 * MS;
            let key = ctk::KeyPress { keysym: ch.as_bytes()[0] as u32, utf8: ch.into(), modifiers: Default::default() };
            let out = h.host.key_event(&key, h.now);
            assert_eq!(h.queue_outcome(out), 0);
        }
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 });
        let pb0_before = h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value;
        let pb1_before = h.snap.brush_settings.as_ref().unwrap().row(id1).unwrap().setting.value;
        let r1_pb = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |part| {
                matches!(part, OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting(id)), target: FormTarget::Readout }) if *id == id1).then_some(*r)
            }).flatten()
        }).expect("Paintbrush second readout after switch");
        h.now += 10 * MS;
        let out = h.host.scroll_event(ReproHarness::center(r1_pb), [0.0, 1.0], h.now);
        assert_eq!(h.queue_outcome(out), 1, "stale BrushSettings editor dropped when scrolling another readout");
        assert!(!h.host.text_input_active());
        h.apply_pending_up_to(None);
        assert!((h.snap.brush_settings.as_ref().unwrap().row(id0).unwrap().setting.value - pb0_before).abs() < 1e-4, "stale first field untouched");
        assert!((h.snap.brush_settings.as_ref().unwrap().row(id1).unwrap().setting.value - pb1_before).abs() > 1e-4, "second field stepped once");
    }
}

#[test]
fn retired_and_refused_contacts_drop_only_their_own_press_without_extra_end() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;
    use layer_ui::{BrushSettingsSection, PenInput};
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let vp = [1440.0, 900.0];
    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 172.0 });
        let sz_bound = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap();
        let sz_down = UiAction::ToolSettingContact { id: sz_bound.field.id.into(), phase: ContactPhase::Down, value: None, gesture_id: 0 };
        let blocker = cid(92, 1);
        assert!(h.session.dispatch(ControlInput::down(sz_bound.edit, blocker, 0, sz_down)).unwrap().control_admitted);
        h.publish();

        let layout = h.host.latest_layout();
        let slider = layout.hits.iter().find_map(|(r, hit)| {
            matches!(layout.parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))).then_some(*r)
        }).expect("toolbar Size slider");
        let start = [slider.x + slider.width * 0.5, slider.y + slider.height * 0.8];
        let high = [slider.x + slider.width * 0.5, slider.y + slider.height * 0.12];
        assert!(h.send_mouse(PointerPhase::Down, start, 10) > 0);
        let down_seq = h.pending[0].0;
        let _ = h.send_mouse(PointerPhase::Move, high, 10);
        assert!(h.host.has_pointer_capture());

        let lag = h.publish_ack(down_seq.saturating_sub(1));
        assert!(lag.ops.is_empty());
        assert!(h.host.has_pointer_capture(), "lagging ack must preserve capture");

        let mut closing = crate::host::ClosingDocument { shown: h.snap.clone(), latest: h.snap.clone() };
        let mut advanced_outer = (*h.snap).clone();
        advanced_outer.acked_action_seq = down_seq + 5;
        let overlaid = closing.overlay_live(Arc::new(advanced_outer));
        assert_eq!(overlaid.acked_action_seq, down_seq + 5);
        assert_eq!(overlaid.controls.active_contacts_seq, h.snap.controls.active_contacts_seq);
        let ov_out = h.host.update_snapshot(overlaid, h.now);
        assert!(ov_out.ops.is_empty());
        assert!(h.host.has_pointer_capture(), "overlay_live advancing outer ack must not drop capture");

        h.apply_pending_up_to(Some(down_seq));
        let retired = h.publish_ack(down_seq);
        assert!(retired.ops.is_empty(), "refused contact retirement must emit no extra Cancel/Lost: {:?}", retired.ops);
        assert!(!h.host.has_pointer_capture(), "refused Size capture must be dropped");
        assert!((h.snap.tool_setting("size").unwrap().value - 172.0).abs() < 0.5);
        assert_eq!(h.send_mouse(PointerPhase::Up, high, 10), 0, "lift after refused capture emits nothing");
        let _ = h.session.dispatch(ControlInput::cancel(blocker));
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.apply_user([
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } },
        ]);
        h.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve {
                key: PenInput::Pressure.into(),
                points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]],
            },
        }).unwrap();
        h.publish();
        h.settle();

        let layout = h.host.latest_layout();
        let curve = layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.with_overlay(*hit, |part| {
                matches!(part, OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)), target: FormTarget::Surface })).then_some(*r)
            }).flatten()
        }).expect("pressure curve");
        let (amount_r, _dyn_id) = layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.with_overlay(*hit, |part| match part {
                OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::PenAmount(id)), target: FormTarget::Slider }) => Some((*r, *id)),
                _ => None,
            }).flatten()
        }).expect("pen amount slider");

        let amt_pt = [amount_r.x + amount_r.width * 0.5, amount_r.y + amount_r.height * 0.5];
        let curve_mid = [curve.x + curve.width * 0.5, curve.y + curve.height * 0.5];
        let curve_hi = [curve_mid[0], curve.y + curve.height * 0.2];

        assert!(h.send_mouse(PointerPhase::Down, amt_pt, 10) > 0);
        let amount_id = h.pending.iter().find_map(|(_, c)| match c {
            crate::SessionCommand::Ui { action: UiAction::Control { input: ControlInput::Down { id, .. } }, .. } => Some(*id),
            _ => None,
        }).expect("amount Down");
        assert!(h.send_touch(1, PointerPhase::Down, curve_mid, 10) > 0);
        h.apply_pending_up_to(None);
        assert!(h.snap.controls.active_contacts.contains(&amount_id));
        assert_eq!(h.snap.controls.active_contacts.len(), 2, "both same-panel contacts active");

        h.session.dispatch(ControlInput::cancel(amount_id)).unwrap();
        let retire_out = h.publish();
        assert!(retire_out.ops.is_empty(), "retiring one same-panel contact emits no extra Cancel/Lost: {:?}", retire_out.ops);
        assert_eq!(h.send_mouse(PointerPhase::Move, [amt_pt[0] + 20.0, amt_pt[1]], 10), 0, "retired mouse press emits no Move");
        assert!(h.send_touch(1, PointerPhase::Move, curve_hi, 10) > 0, "surviving curve press still moves");
        assert!(h.send_touch(1, PointerPhase::Up, curve_hi, 10) > 0, "surviving curve press still finishes");
        h.apply_pending_up_to(None);
        let mid_y = h.snap.brush_settings.as_ref().unwrap().pen.active.iter()
            .find(|p| p.input == PenInput::Pressure).unwrap().curve.points[1][1];
        assert!(mid_y > 0.65, "surviving same-panel contact moved curve: {mid_y}");
    }
}

fn find_tool_panel_slider(h: &ReproHarness, setting: &'static str) -> (ctk_scene::Rect, ctk_scene::Rect, layer_ui::NumericControl) {
    let layout = h.host.latest_layout();
    layout.hits.iter_owned().find_map(|(r, owner, hit)| {
        if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
            return None;
        }
        match layout.parts.panel(*hit) {
            Some((layer_ui::Panel::ToolSettings, PanelPart::Slider { id: crate::SliderId::ToolSetting(id), track_offset, numeric, .. }))
                if id == setting => Some((*r, track_offset.translate(r.x, r.y), numeric)),
            _ => None,
        }
    }).unwrap_or_else(|| panic!("ToolSettings slider {setting}"))
}

fn find_tool_panel_readout(h: &ReproHarness, setting: &'static str) -> ctk_scene::Rect {
    let layout = h.host.latest_layout();
    layout.hits.iter_owned().find_map(|(r, owner, hit)| {
        if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
            return None;
        }
        match layout.parts.panel(*hit) {
            Some((layer_ui::Panel::ToolSettings, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting(id), bar_track: None, .. }))
                if id == setting => Some(*r),
            _ => None,
        }
    }).unwrap_or_else(|| panic!("ToolSettings readout {setting}"))
}

fn slider_fill(numeric: &layer_ui::NumericControl, value: f64) -> f32 {
    numeric.resolve(value, NumericOperation::Format).map_or(0.0, |r| r.fill as f32).clamp(0.0, 1.0)
}

fn slider_point_for(track: ctk_scene::Rect, numeric: &layer_ui::NumericControl, value: f64) -> [f32; 2] {
    let fill = slider_fill(numeric, value);
    [track.x + track.width * fill, track.y + track.height * 0.5]
}

fn color_bubble_grab(h: &mut ReproHarness) -> layer_ui::BubbleGrab {
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    h.session.adopt_workspace(prepared).unwrap();
    let _ = h.session.finish_workspace_startup();
    h.publish();
    h.settle();
    h.session.state().workspace.layout.panels.iter().find_map(|cfg| {
        let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        let tile = tiles.iter().find(|t| t.control == layer_ui::ToolbarControl::Color)?;
        Some(layer_ui::BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
    }).expect("color tile")
}

fn dispatch_outcome(h: &mut ReproHarness, out: crate::UiEventOutcome) -> Vec<bool> {
    out.into_ui_actions().map(|a| {
        let is_color = matches!(&a, UiAction::ScopedColorContact { .. });
        let ch = h.session.dispatch(a).unwrap();
        if is_color { ch.regions != 0 } else { ch.control_admitted }
    }).collect()
}

fn touch_apply(h: &mut ReproHarness, id: u64, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> Vec<bool> {
    let out = h.touch(id, phase, pos, dt_ms);
    dispatch_outcome(h, out)
}

fn slider_drag_start(track: ctk_scene::Rect, end: [f32; 2]) -> [f32; 2] {
    const POLICY_TRAVEL: f32 = 18.0;
    let x = if end[0] - track.x >= POLICY_TRAVEL + 2.0 { end[0] - POLICY_TRAVEL } else { end[0] + POLICY_TRAVEL };
    [x.clamp(track.x + 1.0, track.max_x() - 1.0), end[1]]
}

fn touch_drag_capture(h: &mut ReproHarness, id: u64, start: [f32; 2], end: [f32; 2], dt_ms: u64) -> Option<ContactId> {
    let mut actions: Vec<_> = h.touch(id, PointerPhase::Down, start, dt_ms).into_ui_actions().collect();
    actions.extend(h.touch(id, PointerPhase::Move, end, dt_ms).into_ui_actions());
    let cid = actions.iter().find_map(|a| match a {
        UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
        _ => None,
    });
    for a in actions { h.session.dispatch(a).unwrap(); }
    cid
}

fn pen_sample_in(h: &mut ReproHarness, sequence: u64, phase: layer_engine::PenPhase, p: [f32; 2]) {
    let m = h.session.state().camera.document_to_surface();
    let surface_position = layer_core::Point { x: m[0] * p[0] + m[2] * p[1] + m[4], y: m[1] * p[0] + m[3] * p[1] + m[5] };
    h.session.pen(layer_engine::PenEvent {
        device_id: 1,
        sequence,
        timestamp_ns: sequence * 10 * MS,
        view_revision: h.session.state().camera.revision,
        surface_position,
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
}

fn recorded_contact_and_inks(s: &UiSession<DummyRenderer>) -> (layer_engine::recording::Contact, Vec<(u32, layer_core::StrokeInk)>) {
    let recs = layer_engine::recording::read(s.engine().recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
    let mut contacts = Vec::new();
    for r in &recs {
        if let layer_engine::recording::Record::Contact(json) = r {
            contacts.push(serde_json::from_str::<layer_engine::recording::Contact>(json).unwrap());
        }
    }
    let last_id = contacts.len() as u64;
    assert!(last_id >= 1);
    let inks = recs.iter().filter_map(|r| match *r {
        layer_engine::recording::Record::Ink { contact, ordinal, ink } if contact == last_id => Some((ordinal, ink)),
        _ => None,
    }).collect();
    (contacts.pop().unwrap(), inks)
}

#[test]
fn popup_wheel_and_panel_value_run_together_in_both_orders_with_refusal_cross_move_and_sliders() {
    use layer_ui::{COLOR_QUICK_MENU_ID, Panel, QuickMenuAction, SurfaceKind};

    let vp = [1440.0, 900.0];
    for lift_wheel_first in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 20.0 });
        h.dispatch_and_publish(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: COLOR_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) },
        });
        let qm_open = |h: &ReproHarness| h.session.open_surfaces().iter().any(|s| s.kind == SurfaceKind::QuickMenu { menu: COLOR_QUICK_MENU_ID });
        assert!(qm_open(&h));
        let wheel = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if !matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Drawer(crate::hit::DrawerId::QuickMenu), Panel::Color)) {
                return None;
            }
            match h.host.latest_layout().parts.panel(*hit) {
                Some((_, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
                _ => None,
            }
        }).expect("Color quick menu wheel");
        let (_, size_track, size_num) = find_tool_panel_slider(&h, "size");
        let w_start = [wheel.x + wheel.width * 0.5 + 14.0, wheel.y + wheel.height * 0.5 - 10.0];
        let w_end = [wheel.x + wheel.width * 0.5 - 18.0, wheel.y + wheel.height * 0.5 + 14.0];
        let s_start = slider_point_for(size_track, &size_num, 20.0);
        let s_end = slider_point_for(size_track, &size_num, 80.0);
        let color_before = h.session.state().colors.foreground;

        let o1 = h.touch(1, PointerPhase::Down, w_start, 10);
        assert!(o1.surfaces_dismissed.is_empty());
        assert!(dispatch_outcome(&mut h, o1).into_iter().any(|a| a));
        let o2 = h.touch(2, PointerPhase::Down, s_start, 20);
        assert!(o2.surfaces_dismissed.is_empty(), "marked pair must suppress popup dismissal");
        let _ = dispatch_outcome(&mut h, o2);
        let m2 = h.touch(2, PointerPhase::Move, s_end, 20);
        assert!(m2.surfaces_dismissed.is_empty());
        assert!(dispatch_outcome(&mut h, m2).into_iter().any(|a| a));
        let _ = touch_apply(&mut h, 1, PointerPhase::Move, w_end, 20);
        if lift_wheel_first {
            let u1 = h.touch(1, PointerPhase::Up, w_end, 20);
            assert!(u1.surfaces_dismissed.is_empty());
            let _ = dispatch_outcome(&mut h, u1);
            let u2 = h.touch(2, PointerPhase::Up, s_end, 20);
            assert!(u2.surfaces_dismissed.is_empty());
            let _ = dispatch_outcome(&mut h, u2);
        } else {
            let u2 = h.touch(2, PointerPhase::Up, s_end, 20);
            assert!(u2.surfaces_dismissed.is_empty());
            let _ = dispatch_outcome(&mut h, u2);
            let u1 = h.touch(1, PointerPhase::Up, w_end, 20);
            assert!(u1.surfaces_dismissed.is_empty());
            let _ = dispatch_outcome(&mut h, u1);
        }
        h.publish();
        assert!(qm_open(&h), "lift_wheel_first={lift_wheel_first}: popup must remain open");
        assert_ne!(h.session.state().colors.foreground, color_before);
        assert!(h.snap.tool_setting("size").unwrap().value > 60.0);
    }

    for wheel_first in [true, false] {
        for lift_wheel_first in [true, false] {
            let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
            h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 20.0 });
            let wheel = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
                Some((Panel::Color, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
                _ => None,
            }).expect("Color panel wheel");
            let (_, size_track, size_num) = find_tool_panel_slider(&h, "size");
            let w_start = [wheel.x + wheel.width * 0.5 + 14.0, wheel.y + wheel.height * 0.5 - 10.0];
            let w_end = [wheel.x + wheel.width * 0.5 - 18.0, wheel.y + wheel.height * 0.5 + 14.0];
            let s_start = slider_point_for(size_track, &size_num, 20.0);
            let s_end = slider_point_for(size_track, &size_num, 80.0);
            let color_before = h.session.state().colors.foreground;

            if wheel_first {
                assert!(touch_apply(&mut h, 1, PointerPhase::Down, w_start, 10).into_iter().any(|a| a));
                let _ = touch_apply(&mut h, 2, PointerPhase::Down, s_start, 20);
                assert!(touch_apply(&mut h, 2, PointerPhase::Move, s_end, 20).into_iter().any(|a| a));
                let _ = touch_apply(&mut h, 1, PointerPhase::Move, w_end, 20);
            } else {
                let _ = touch_apply(&mut h, 2, PointerPhase::Down, s_start, 10);
                assert!(touch_apply(&mut h, 2, PointerPhase::Move, [s_start[0] + 18.0, s_start[1]], 15).into_iter().any(|a| a));
                assert!(touch_apply(&mut h, 1, PointerPhase::Down, w_start, 20).into_iter().any(|a| a));
                let _ = touch_apply(&mut h, 1, PointerPhase::Move, w_end, 20);
                let _ = touch_apply(&mut h, 2, PointerPhase::Move, s_end, 20);
            }
            if lift_wheel_first {
                let _ = touch_apply(&mut h, 1, PointerPhase::Up, w_end, 20);
                let _ = touch_apply(&mut h, 2, PointerPhase::Up, s_end, 20);
            } else {
                let _ = touch_apply(&mut h, 2, PointerPhase::Up, s_end, 20);
                let _ = touch_apply(&mut h, 1, PointerPhase::Up, w_end, 20);
            }
            h.publish();
            assert_ne!(h.session.state().colors.foreground, color_before, "wheel_first={wheel_first} lift_wheel_first={lift_wheel_first}");
            assert!(h.snap.tool_setting("size").unwrap().value > 60.0);
        }
    }

    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 24.0 });
    h.dispatch_and_publish(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: COLOR_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) },
    });
    let sz_bound = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap();
    let blocker = cid(401, 1);
    assert!(h.session.dispatch(ControlInput::down(
        sz_bound.edit, blocker, 0, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 },
    )).unwrap().control_admitted);
    let wheel = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Drawer(crate::hit::DrawerId::QuickMenu), Panel::Color))
            .then(|| match h.host.latest_layout().parts.panel(*hit) { Some((_, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)), _ => None })
            .flatten()
    }).unwrap();
    let (_, size_track, size_num) = find_tool_panel_slider(&h, "size");
    let w_pt = [wheel.x + wheel.width * 0.5 + 16.0, wheel.y + wheel.height * 0.5 - 12.0];
    let color_before = h.session.state().colors.foreground;
    let s_ref_end = slider_point_for(size_track, &size_num, 80.0);
    let s_ref_start = slider_drag_start(size_track, s_ref_end);
    assert!(touch_apply(&mut h, 1, PointerPhase::Down, w_pt, 10).into_iter().any(|a| a));
    let mut refused = touch_apply(&mut h, 2, PointerPhase::Down, s_ref_start, 20);
    refused.extend(touch_apply(&mut h, 2, PointerPhase::Move, s_ref_end, 20));
    assert!(!refused.is_empty() && refused.iter().all(|&a| !a), "duplicate Size place must be refused at session");
    let _ = touch_apply(&mut h, 2, PointerPhase::Up, s_ref_end, 20);
    let _ = touch_apply(&mut h, 1, PointerPhase::Up, w_pt, 20);
    h.publish();
    assert_ne!(h.session.state().colors.foreground, color_before, "refused Size must not cancel popup wheel");
    assert!((h.snap.tool_setting("size").unwrap().value - 24.0).abs() < 0.5);
    let _ = h.session.dispatch(ControlInput::cancel(blocker));

    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 30.0 });
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "flow".into(), value: 0.5 });
    let r_size = find_tool_panel_readout(&h, "size");
    let r_flow = find_tool_panel_readout(&h, "flow");
    let p_size = ReproHarness::center(r_size);
    let p_flow = ReproHarness::center(r_flow);
    let focus_before = h.host.focused_a11y_node();
    let _ = touch_apply(&mut h, 1, PointerPhase::Down, p_size, 10);
    let _ = touch_apply(&mut h, 2, PointerPhase::Down, p_flow, 20);
    let _ = touch_apply(&mut h, 1, PointerPhase::Move, [p_flow[0], p_flow[1] + 24.0], 20);
    let _ = touch_apply(&mut h, 2, PointerPhase::Move, [p_size[0], p_size[1] - 30.0], 20);
    let _ = touch_apply(&mut h, 1, PointerPhase::Up, [p_flow[0], p_flow[1] + 24.0], 20);
    let _ = touch_apply(&mut h, 2, PointerPhase::Move, [p_size[0], p_size[1] - 80.0], 20);
    let _ = touch_apply(&mut h, 2, PointerPhase::Up, [p_size[0], p_size[1] - 80.0], 20);
    h.publish();
    assert_eq!(h.host.focused_a11y_node(), focus_before);
    assert!((h.snap.tool_setting("size").unwrap().value - 30.0).abs() > 1.0, "first scrubbed number changed");
    assert!((h.snap.tool_setting("flow").unwrap().value - 0.5).abs() > 0.05, "second scrubbed number kept moving after first Up");

    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 20.0 });
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "flow".into(), value: 0.5 });
    let (_, tr_size, num_size) = find_tool_panel_slider(&h, "size");
    let (_, tr_flow, num_flow) = find_tool_panel_slider(&h, "flow");
    let sz_50 = slider_point_for(tr_size, &num_size, 50.0);
    let fl_20 = slider_point_for(tr_flow, &num_flow, 0.2);
    assert!(touch_drag_capture(&mut h, 1, slider_drag_start(tr_size, sz_50), sz_50, 10).is_some());
    let dup_d = h.touch(3, PointerPhase::Down, slider_drag_start(tr_size, slider_point_for(tr_size, &num_size, 90.0)), 10);
    let dup_m = h.touch(3, PointerPhase::Move, slider_point_for(tr_size, &num_size, 90.0), 10);
    assert!(dup_d.ui_actions().next().is_none() && dup_m.ui_actions().next().is_none(), "duplicate slider field must be blocked in host: {:?} {:?}", dup_d.ops, dup_m.ops);
    let _ = h.touch(3, PointerPhase::Up, slider_point_for(tr_size, &num_size, 90.0), 10);
    assert!(touch_drag_capture(&mut h, 2, slider_drag_start(tr_flow, fl_20), fl_20, 10).is_some());
    let _ = touch_apply(&mut h, 1, PointerPhase::Up, sz_50, 10);
    let _ = touch_apply(&mut h, 2, PointerPhase::Up, fl_20, 10);
    h.publish();
    assert!((h.snap.tool_setting("size").unwrap().value - 50.0).abs() < 3.0);
    assert!((h.snap.tool_setting("flow").unwrap().value - 0.2).abs() < 0.05);

    let m1 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, slider_point_for(tr_size, &num_size, 30.0), vp, h.now + 10 * MS));
    h.now += 10 * MS;
    assert!(dispatch_outcome(&mut h, m1).into_iter().any(|a| a));
    let m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, slider_point_for(tr_size, &num_size, 70.0), vp, h.now + 10 * MS));
    h.now += 10 * MS;
    assert!(dispatch_outcome(&mut h, m2).into_iter().any(|a| a), "same-source restart must replace old drag");
    let m3 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, slider_point_for(tr_size, &num_size, 70.0), vp, h.now + 10 * MS));
    h.now += 10 * MS;
    let _ = dispatch_outcome(&mut h, m3);
    h.publish();
    assert!((h.snap.tool_setting("size").unwrap().value - 70.0).abs() < 3.0);
}

#[test]
fn moved_chord_partner_emits_one_cancel_before_history_and_two_bubbles_preserve_both_on_ambiguous_third() {
    use layer_ui::{BubbleAction, ColorAction, Panel};

    let vp = [1440.0, 900.0];
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let wheel = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
        Some((Panel::Color, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
        _ => None,
    }).expect("Color panel wheel");
    let c0 = h.session.state().colors.foreground;
    let pick_a = [wheel.x + wheel.width * 0.5 + 16.0, wheel.y + wheel.height * 0.5 - 12.0];
    let _ = touch_apply(&mut h, 1, PointerPhase::Down, pick_a, 10);
    let _ = touch_apply(&mut h, 1, PointerPhase::Up, pick_a, 10);
    h.publish();
    let c1 = h.session.state().colors.foreground;
    assert_ne!(c1, c0);

    let p1 = [wheel.x + wheel.width * 0.5 - 12.0, wheel.y + wheel.height * 0.5 + 8.0];
    let p1_moved = [p1[0] + 5.0, p1[1]];
    let p2 = [wheel.x + wheel.width * 0.5 + 18.0, wheel.y + wheel.height * 0.5 + 10.0];
    let _ = touch_apply(&mut h, 10, PointerPhase::Down, p1, 300);
    h.host.components.set_gesture_policy(ctk::GesturePolicy { slop: 3.0, ..h.host.components.gesture_policy() });
    let _ = touch_apply(&mut h, 10, PointerPhase::Move, p1_moved, 10);
    let press10 = h.host.components.active_press(PointerSource::Touch { id: 10 }).unwrap();
    assert!(h.host.components.press_moved(press10), "partner moved past current slop before takeover");
    let preview_color = h.session.state().colors.foreground;
    assert_ne!(preview_color, c1);

    let takeover = h.touch(11, PointerPhase::Down, p2, 10);
    let takeover_actions: Vec<_> = takeover.into_ui_actions().collect();
    let cancels = takeover_actions.iter().filter(|a| matches!(
        a,
        UiAction::Control { input: ControlInput::Cancel { .. } }
            | UiAction::ScopedColorContact { phase: ContactPhase::Cancel, .. }
    )).count();
    let losts = takeover_actions.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Lost { .. } })).count();
    assert_eq!(cancels, 1, "moved chord partner must emit exactly one Cancel on takeover: {takeover_actions:?}");
    assert_eq!(losts, 0, "intentional chord takeover must never emit Lost: {takeover_actions:?}");
    for a in takeover_actions { h.session.dispatch(a).unwrap(); }
    assert_eq!(h.session.state().colors.foreground, c1, "takeover Cancel must restore pre-pick color before history");

    let u1 = h.touch(10, PointerPhase::Up, p1_moved, 15);
    let u2 = h.touch(11, PointerPhase::Up, p2, 15);
    let history_actions: Vec<_> = u1.into_ui_actions().chain(u2.into_ui_actions()).collect();
    assert!(history_actions.iter().any(|a| matches!(a, UiAction::ColorEdit { action: ColorAction::Undo, .. })), "two-finger tap must emit color history Undo: {history_actions:?}");
    for a in history_actions { h.session.dispatch(a).unwrap(); }
    assert_eq!(h.session.state().colors.foreground, c0, "color history Undo must step once after Cancel");

    h.host.components.set_gesture_policy(ctk::GesturePolicy::logical(1.0));
    let _ = touch_apply(&mut h, 20, PointerPhase::Down, p1, 300);
    let _ = touch_apply(&mut h, 20, PointerPhase::Move, [p1[0] + 14.0, p1[1]], 10);
    let moved_color = h.session.state().colors.foreground;
    let sys_cancel: Vec<_> = h.touch(20, PointerPhase::Cancel, [p1[0] + 14.0, p1[1]], 10).into_ui_actions().collect();
    assert!(sys_cancel.iter().any(|a| matches!(a, UiAction::ScopedColorContact { phase: ContactPhase::Up, .. }))
        && !sys_cancel.iter().any(|a| matches!(a, UiAction::ScopedColorContact { phase: ContactPhase::Cancel, .. })),
        "moved system cancel must keep adjusted color via dropped_adjustment Up: {sys_cancel:?}");
    for a in sys_cancel { h.session.dispatch(a).unwrap(); }
    assert_eq!(h.session.state().colors.foreground, moved_color);

    let mut bh = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Painter);
    let grab_color = color_bubble_grab(&mut bh);
    let grab_brush = layer_ui::BubbleGrab::Variant {
        variant: layer_ui::ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 },
    };
    let spawn = |bh: &mut ReproHarness, grab: layer_ui::BubbleGrab, at: [f32; 2]| -> u32 {
        for (phase, pos) in [(ContactPhase::Down, [100.0, 100.0]), (ContactPhase::Move, at), (ContactPhase::Up, at)] {
            let _ = bh.session.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: pos, viewport: bh.viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas },
            });
        }
        sync_repro_host(bh);
        bh.snap.bubbles.last().unwrap().view.id
    };
    let b1 = spawn(&mut bh, grab_color, [460.0, 420.0]);
    let r1 = bh.snap.bubbles.iter().find(|b| b.view.id == b1).unwrap().view.reach();
    let b2 = spawn(&mut bh, grab_brush, [460.0 + r1 + 140.0, 420.0]);
    assert_ne!(b1, b2);
    if bh.snap.bubbles.iter().find(|b| b.view.id == b2).unwrap().view.rings.is_empty() {
        bh.dispatch_and_publish(UiAction::Bubble { action: BubbleAction::ToggleSliders { id: b2 } });
    }
    let center_of = |bh: &ReproHarness, id: u32| bh.snap.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
    let c_b1 = center_of(&bh, b1);
    let c_b2 = center_of(&bh, b2);
    let mid = [c_b1[0] + r1 + 35.0, (c_b1[1] + c_b2[1]) * 0.5];
    assert!(bh.host.latest_layout().hits.routed_hit_scrolled(mid, &[]).is_none_or(|(h, _)| bh.host.latest_layout().parts.bubble(h.target).is_none()),
        "mid point must lie outside both bubbles' bodies");
    let p_b1 = [c_b1[0] - 12.0, c_b1[1]];
    let ring_arc = bh.snap.bubbles.iter().find(|b| b.view.id == b2).unwrap().view.rings[0].arc;
    let p_b2 = { let l = ring_arc.point(0.25); [c_b2[0] + l[0], c_b2[1] + l[1]] };
    let p_b2_move = { let l = ring_arc.point(0.75); [c_b2[0] + l[0], c_b2[1] + l[1]] };

    let d1: Vec<_> = bh.touch(1, PointerPhase::Down, p_b1, 10).into_ui_actions().collect();
    let d2: Vec<_> = bh.touch(2, PointerPhase::Down, p_b2, 10).into_ui_actions().collect();
    assert!(d1.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Down, .. } } if *id == b1)));
    assert!(d2.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, .. } } if *id == b2)), "d2={d2:?}");
    let amb: Vec<_> = bh.touch(3, PointerPhase::Down, mid, 10).into_ui_actions().collect();
    assert!(amb.is_empty(), "ambiguous third finger between two bubbles must emit nothing and cancel neither: {amb:?}");
    assert!(bh.touch(3, PointerPhase::Move, [mid[0], mid[1] + 4.0], 10).into_ui_actions().next().is_none());
    assert!(bh.touch(3, PointerPhase::Up, [mid[0], mid[1] + 4.0], 10).into_ui_actions().next().is_none());
    let m1: Vec<_> = bh.touch(1, PointerPhase::Move, [p_b1[0] + 6.0, p_b1[1]], 10).into_ui_actions().collect();
    let m2: Vec<_> = bh.touch(2, PointerPhase::Move, p_b2_move, 10).into_ui_actions().collect();
    assert!(m1.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Move, .. } } if *id == b1)));
    assert!(m2.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, .. } } if *id == b2)), "m2={m2:?}");
    let _ = bh.touch(1, PointerPhase::Up, [p_b1[0] + 6.0, p_b1[1]], 10);
    let _ = bh.touch(2, PointerPhase::Up, p_b2_move, 10);
}

#[test]
fn running_dry_stroke_follows_two_panel_controls_cancel_lift_order_and_undo_guards() {
    use layer_core::DefaultBrushPreset;
    use layer_engine::PenPhase;
    use layer_ui::{BubbleAction, ColorAction, Panel};

    let vp = [1440.0, 900.0];
    let make_gpen_8 = |blocked: bool| {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.session.frame(h.now, h.now).unwrap();
        h.session.engine().recording.lock().unwrap().start("run").unwrap();
        if blocked { h.session.renderer_mut().painting_unready = true; }
        h
    };
    for blocked in [false, true] {
        for cancel_size in [true, false] {
            let mut h = make_gpen_8(blocked);
            let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
            let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
            let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
            let fl_40_pt = slider_point_for(tr_fl, &num_fl, 0.4);
            let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;
            let fl_40 = num_fl.resolve_position(1.0, slider_fill(&num_fl, 0.4)) as f32;

            pen_sample_in(&mut h, 1, PenPhase::Down, [100.0, 120.0]);
            let size_id = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_40_pt), sz_40_pt, 10).expect("Size id");
            let dup_end = slider_point_for(tr_sz, &num_sz, 72.0);
            let dup_d = h.touch(9, PointerPhase::Down, slider_drag_start(tr_sz, dup_end), 10);
            let dup_m = h.touch(9, PointerPhase::Move, dup_end, 10);
            let _ = h.touch(9, PointerPhase::Up, dup_end, 10);
            assert!(dup_d.ui_actions().next().is_none() && dup_m.ui_actions().next().is_none(), "duplicate Size press contributes nothing: d={:?} m={:?}", dup_d.ops, dup_m.ops);
            pen_sample_in(&mut h, 2, PenPhase::Move, [140.0, 120.0]);
            let flow_id = touch_drag_capture(&mut h, 2, slider_drag_start(tr_fl, fl_40_pt), fl_40_pt, 10).expect("Strength id");
            pen_sample_in(&mut h, 3, PenPhase::Move, [180.0, 120.0]);

            let cancelled = if cancel_size { size_id } else { flow_id };
            assert!(h.session.dispatch(ControlInput::cancel(cancelled)).unwrap().control_admitted);
            pen_sample_in(&mut h, 4, PenPhase::Move, [220.0, 120.0]);
            pen_sample_in(&mut h, 5, PenPhase::Up, [220.0, 120.0]);

            if cancel_size {
                let fl_70 = slider_point_for(tr_fl, &num_fl, 0.7);
                let mv = h.touch(2, PointerPhase::Move, fl_70, 10);
                assert!(mv.ui_actions().next().is_some(), "surviving Strength press still moves");
                let _ = dispatch_outcome(&mut h, mv);
                let _ = touch_apply(&mut h, 2, PointerPhase::Up, fl_70, 10);
            } else {
                let sz_60 = slider_point_for(tr_sz, &num_sz, 60.0);
                let mv = h.touch(1, PointerPhase::Move, sz_60, 10);
                assert!(mv.ui_actions().next().is_some(), "surviving Size press still moves");
                let _ = dispatch_outcome(&mut h, mv);
                let _ = touch_apply(&mut h, 1, PointerPhase::Up, sz_60, 10);
            }
            h.session.renderer_mut().painting_unready = false;
            h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (contact, inks) = recorded_contact_and_inks(&h.session);
            assert!((contact.brush.diameter - 8.0).abs() < 1e-2);
            assert_eq!(inks.len(), 3, "blocked={blocked} cancel_size={cancel_size}: {inks:?}");
            assert_eq!(inks[0].0, 1);
            assert!((inks[0].1.diameter - sz_40).abs() < 1.0 && (inks[0].1.flow - 1.0).abs() < 1e-2);
            assert_eq!(inks[1].0, 2);
            assert!((inks[1].1.diameter - sz_40).abs() < 1.0 && (inks[1].1.flow - fl_40).abs() < 0.03);
            assert_eq!(inks[2].0, 3);
            if cancel_size {
                assert!((inks[2].1.diameter - 8.0).abs() < 1e-2 && (inks[2].1.flow - fl_40).abs() < 0.03);
            } else {
                assert!((inks[2].1.diameter - sz_40).abs() < 1.0 && (inks[2].1.flow - 1.0).abs() < 1e-2);
            }
        }

        let mut h = make_gpen_8(blocked);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
        let fl_40_pt = slider_point_for(tr_fl, &num_fl, 0.4);
        pen_sample_in(&mut h, 1, PenPhase::Down, [100.0, 120.0]);
        let _ = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_40_pt), sz_40_pt, 10).unwrap();
        let _ = touch_drag_capture(&mut h, 2, slider_drag_start(tr_fl, fl_40_pt), fl_40_pt, 10).unwrap();
        pen_sample_in(&mut h, 2, PenPhase::Move, [160.0, 120.0]);
        pen_sample_in(&mut h, 3, PenPhase::Up, [160.0, 120.0]);
        let _ = touch_apply(&mut h, 1, PointerPhase::Up, sz_40_pt, 10);
        let _ = touch_apply(&mut h, 2, PointerPhase::Up, fl_40_pt, 10);
        h.session.renderer_mut().painting_unready = false;
        h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (_, inks) = recorded_contact_and_inks(&h.session);
        assert_eq!(inks.len(), 1, "both changes before one Move combine into one entry (blocked={blocked}): {inks:?}");
        assert_eq!(inks[0].0, 1);

        let mut h = make_gpen_8(blocked);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;
        let fl_40 = num_fl.resolve_position(1.0, slider_fill(&num_fl, 0.4)) as f32;
        let fl_80_pt = slider_point_for(tr_fl, &num_fl, 0.8);
        let fl_80 = num_fl.resolve_position(1.0, slider_fill(&num_fl, 0.8)) as f32;
        let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
        let fl_40_pt = slider_point_for(tr_fl, &num_fl, 0.4);
        pen_sample_in(&mut h, 1, PenPhase::Down, [100.0, 120.0]);
        let sz_id = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_40_pt), sz_40_pt, 10).unwrap();
        let _fl_id = touch_drag_capture(&mut h, 2, slider_drag_start(tr_fl, fl_40_pt), fl_40_pt, 10).unwrap();
        pen_sample_in(&mut h, 2, PenPhase::Move, [150.0, 120.0]);
        pen_sample_in(&mut h, 3, PenPhase::Up, [180.0, 120.0]);
        assert!(h.session.dispatch(ControlInput::cancel(sz_id)).unwrap().control_admitted, "Size ID works after pen Up");
        assert!(touch_apply(&mut h, 2, PointerPhase::Move, fl_80_pt, 10).into_iter().any(|a| a), "Strength ID works after pen Up");
        let _ = touch_apply(&mut h, 2, PointerPhase::Up, fl_80_pt, 10);
        h.session.renderer_mut().painting_unready = false;
        h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (_, inks) = recorded_contact_and_inks(&h.session);
        assert_eq!(inks.len(), 1, "post-lift edits must not enter finished stroke (blocked={blocked})");
        assert!((inks[0].1.diameter - sz_40).abs() < 1.0 && (inks[0].1.flow - fl_40).abs() < 0.03);
        h.session.engine().recording.lock().unwrap().saved();
        h.session.engine().recording.lock().unwrap().start("next").unwrap();
        pen_sample_in(&mut h, 10, PenPhase::Down, [100.0, 180.0]);
        pen_sample_in(&mut h, 11, PenPhase::Up, [150.0, 180.0]);
        h.session.frame(h.now + 80 * MS, h.now + 80 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (next_contact, _) = recorded_contact_and_inks(&h.session);
        assert!((next_contact.brush.diameter - 8.0).abs() < 1e-2 && (next_contact.brush.flow - fl_80).abs() < 0.03,
            "next Down uses final post-lift settings (blocked={blocked}): {:?}", next_contact.brush);
    }

    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
    pen_sample_in(&mut h, 1, PenPhase::Down, [100.0, 120.0]);
    pen_sample_in(&mut h, 2, PenPhase::Up, [160.0, 120.0]);
    h.session.frame(h.now + 20 * MS, h.now + 20 * MS).unwrap();
    h.publish();
    let hist_after_first = h.session.engine().undo_len();
    assert!(hist_after_first >= 1 && h.session.command(CommandId::Undo).enabled);

    let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
    let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
    let sz_36_pt = slider_point_for(tr_sz, &num_sz, 36.0);
    let fl_50_pt = slider_point_for(tr_fl, &num_fl, 0.5);
    pen_sample_in(&mut h, 10, PenPhase::Down, [100.0, 200.0]);
    let _ = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_36_pt), sz_36_pt, 10).unwrap();
    let _ = touch_drag_capture(&mut h, 2, slider_drag_start(tr_fl, fl_50_pt), fl_50_pt, 10).unwrap();
    h.publish();
    assert!(!h.session.command(CommandId::Undo).enabled, "UI must show document Undo disabled while pen is down");
    assert_eq!(
        h.session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap_err(),
        "Finish the canvas interaction first",
    );
    let undo_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        let parts = &h.host.latest_layout().parts;
        let is_header_undo = matches!(
            parts.header(*hit),
            Some(crate::header::HeaderPart::Item { item: layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: CommandId::Undo } }, .. })
        );
        let is_tile_undo = matches!(
            parts.panel(*hit),
            Some((_, PanelPart::ToolbarTile { control: layer_ui::ToolbarControl::Command { command: CommandId::Undo }, .. }))
        );
        (is_header_undo || is_tile_undo).then_some(*r)
    }).expect("Undo button");
    let u_down = h.touch(3, PointerPhase::Down, ReproHarness::center(undo_r), 10);
    let u_up = h.touch(3, PointerPhase::Up, ReproHarness::center(undo_r), 10);
    assert!(u_down.ui_actions().next().is_none() && u_up.ui_actions().next().is_none(), "third finger on Undo during two adjustments must do nothing");
    pen_sample_in(&mut h, 11, PenPhase::Up, [180.0, 200.0]);
    let _ = touch_apply(&mut h, 1, PointerPhase::Up, slider_point_for(tr_sz, &num_sz, 36.0), 10);
    let _ = touch_apply(&mut h, 2, PointerPhase::Up, slider_point_for(tr_fl, &num_fl, 0.5), 10);
    h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
    assert!(h.session.engine().undo_len() > hist_after_first, "no Undo may run at lift");

    let mut wh = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    let mut settings = wh.session.state().settings.clone();
    settings.gestures.insert("touch.tap.3".into(), "command.Undo".into());
    wh.dispatch_and_publish(UiAction::RestoreSettings { settings: Box::new(settings) });
    pen_sample_in(&mut wh, 1, PenPhase::Down, [100.0, 120.0]);
    pen_sample_in(&mut wh, 2, PenPhase::Up, [160.0, 120.0]);
    wh.session.frame(wh.now + 20 * MS, wh.now + 20 * MS).unwrap();
    wh.publish();
    let doc_hist_before = wh.session.engine().undo_len();
    let wheel = wh.host.latest_layout().hits.iter().find_map(|(r, hit)| match wh.host.latest_layout().parts.panel(*hit) {
        Some((Panel::Color, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
        _ => None,
    }).expect("Color panel wheel");
    let color0 = wh.session.state().colors.foreground;
    let pick = [wheel.x + wheel.width * 0.5 + 16.0, wheel.y + wheel.height * 0.5 - 12.0];
    let _ = touch_apply(&mut wh, 1, PointerPhase::Down, pick, 10);
    let _ = touch_apply(&mut wh, 1, PointerPhase::Up, pick, 10);
    wh.publish();
    let color1 = wh.session.state().colors.foreground;
    assert_ne!(color1, color0);

    let (_, tr_sz, num_sz) = find_tool_panel_slider(&wh, "size");
    let sz_52 = slider_point_for(tr_sz, &num_sz, 52.0);
    assert!(touch_drag_capture(&mut wh, 1, slider_drag_start(tr_sz, sz_52), sz_52, 300).is_some());
    let w1 = [wheel.x + wheel.width * 0.5 - 14.0, wheel.y + wheel.height * 0.5 + 8.0];
    let w2 = [wheel.x + wheel.width * 0.5 + 14.0, wheel.y + wheel.height * 0.5 + 8.0];
    let w3 = [wheel.x + wheel.width * 0.5, wheel.y + wheel.height * 0.5 - 14.0];
    let _ = touch_apply(&mut wh, 2, PointerPhase::Down, w1, 20);
    let t3_takeover: Vec<_> = wh.touch(3, PointerPhase::Down, w2, 15).into_ui_actions().collect();
    assert_eq!(t3_takeover.iter().filter(|a| matches!(
        a,
        UiAction::Control { input: ControlInput::Cancel { .. } }
            | UiAction::ScopedColorContact { phase: ContactPhase::Cancel, .. }
    )).count(), 1, "t3_takeover={t3_takeover:?}");
    for a in t3_takeover { wh.session.dispatch(a).unwrap(); }
    let _ = touch_apply(&mut wh, 4, PointerPhase::Down, w3, 15);
    let u2 = wh.touch(2, PointerPhase::Up, w1, 15);
    let u3 = wh.touch(3, PointerPhase::Up, w2, 15);
    let u4 = wh.touch(4, PointerPhase::Up, w3, 15);
    let tap3: Vec<_> = u2.into_ui_actions().chain(u3.into_ui_actions()).chain(u4.into_ui_actions()).collect();
    assert!(tap3.iter().any(|a| matches!(a, UiAction::ColorEdit { action: ColorAction::Undo, .. })), "3-finger wheel tap must step color history: {tap3:?}");
    for a in tap3 { wh.session.dispatch(a).unwrap(); }
    assert_eq!(wh.session.state().colors.foreground, color0, "color history stepped once");
    assert_eq!(wh.session.engine().undo_len(), doc_hist_before, "document history stays intact");
    assert!(touch_apply(&mut wh, 1, PointerPhase::Move, slider_point_for(tr_sz, &num_sz, 70.0), 10).into_iter().any(|a| a),
        "held Size press survives 3-finger wheel tap");
    let _ = touch_apply(&mut wh, 1, PointerPhase::Up, slider_point_for(tr_sz, &num_sz, 70.0), 10);
    wh.publish();
    assert!((wh.snap.tool_setting("size").unwrap().value - 70.0).abs() < 3.0);

    let grab = color_bubble_grab(&mut wh);
    for (phase, pos) in [(ContactPhase::Down, [100.0, 100.0]), (ContactPhase::Move, [640.0, 420.0]), (ContactPhase::Up, [640.0, 420.0])] {
        let _ = wh.session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab, phase, position: pos, viewport: wh.viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas },
        });
    }
    sync_repro_host(&mut wh);
    let color_before_bubble = wh.session.state().colors.foreground;
    let bc = wh.snap.bubble_placements.last().unwrap().center;
    let _ = touch_apply(&mut wh, 30, PointerPhase::Down, [bc[0] + 18.0, bc[1] - 10.0], 300);
    let _ = touch_apply(&mut wh, 30, PointerPhase::Up, [bc[0] + 18.0, bc[1] - 10.0], 10);
    assert_ne!(wh.session.state().colors.foreground, color_before_bubble);
    let _ = touch_apply(&mut wh, 31, PointerPhase::Down, [bc[0] - 12.0, bc[1]], 300);
    let _ = touch_apply(&mut wh, 32, PointerPhase::Down, [bc[0] + 12.0, bc[1]], 15);
    let _ = touch_apply(&mut wh, 33, PointerPhase::Down, [bc[0], bc[1] + 12.0], 15);
    let bu: Vec<_> = wh.touch(31, PointerPhase::Up, [bc[0] - 12.0, bc[1]], 15).into_ui_actions()
        .chain(wh.touch(32, PointerPhase::Up, [bc[0] + 12.0, bc[1]], 15).into_ui_actions())
        .chain(wh.touch(33, PointerPhase::Up, [bc[0], bc[1] + 12.0], 15).into_ui_actions())
        .collect();
    assert!(bu.iter().any(|a| matches!(a, UiAction::Color { action: ColorAction::Undo })), "3-finger bubble wheel tap must step color history: {bu:?}");
    for a in bu { wh.session.dispatch(a).unwrap(); }
    assert_eq!(wh.session.state().colors.foreground, color_before_bubble);
    assert_eq!(wh.session.engine().undo_len(), doc_hist_before);
}

fn step_touch_rebuilt(h: &mut ReproHarness, id: u64, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> crate::UiEventOutcome {
    let out = h.touch(id, phase, pos, dt_ms);
    let actions: Vec<_> = out.ui_actions().cloned().collect();
    for a in actions { h.session.dispatch(a).unwrap(); }
    h.publish();
    let _ = h.build();
    out
}

fn step_mouse_rebuilt(h: &mut ReproHarness, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) {
    h.now += dt_ms * MS;
    let ev = PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, h.viewport, h.now).with_device_ns(h.now);
    let out = h.host.dispatch_pointer(ev);
    for a in out.into_ui_actions() { h.session.dispatch(a).unwrap(); }
    h.publish();
    let _ = h.build();
}

fn scrolling_illustrator_harness() -> ReproHarness {
    const POLICY_VIEWPORT: (f32, f32) = (1440.0, 900.0);
    const POLICY_BRUSH_SIZE: f32 = 30.0;
    let mut h = ReproHarness::new(Platform::Gtk, POLICY_VIEWPORT.into(), WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: POLICY_BRUSH_SIZE });
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "flow".into(), value: 0.50 });
    let _ = h.build();
    h
}

fn color_panel_wheel_rect(h: &ReproHarness) -> ctk_scene::Rect {
    h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
        Some((layer_ui::Panel::Color, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
        _ => None,
    }).expect("Color panel wheel")
}

#[test]
fn wheel_chords_and_scrolling_slider_taps_survive_second_finger_with_rebuilds() {
    for size_first in [false, true] {
        let mut h = scrolling_illustrator_harness();
        let wc = ReproHarness::center(color_panel_wheel_rect(&h));
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let c0 = h.session.state().colors.foreground;
        let pick = [wc[0] + 18.0, wc[1] - 14.0];
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, pick, 10);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, pick, 10);
        let c1 = h.session.state().colors.foreground;
        assert_ne!(c1, c0);

        let w1 = [wc[0] - 14.0, wc[1] + 8.0];
        let w2 = [wc[0] + 14.0, wc[1] + 8.0];
        let s_down = slider_point_for(tr_sz, &num_sz, 45.0);
        let s_end = slider_point_for(tr_sz, &num_sz, 85.0);
        if size_first {
            let _ = step_touch_rebuilt(&mut h, 3, PointerPhase::Down, s_down, 350);
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, w1, 25);
            let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, w2, 25);
        } else {
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, w1, 350);
            let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, w2, 25);
            let _ = step_touch_rebuilt(&mut h, 3, PointerPhase::Down, s_down, 25);
        }
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, w1, 25);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, w2, 25);
        let _ = step_touch_rebuilt(&mut h, 3, PointerPhase::Move, s_end, 25);
        let _ = step_touch_rebuilt(&mut h, 3, PointerPhase::Up, s_end, 25);
        assert_eq!(h.session.state().colors.foreground, c0, "size_first={size_first}: two-finger wheel tap must undo color");
        assert!((h.snap.tool_setting("size").unwrap().value - 85.0).abs() < 4.0, "size_first={size_first}: Size must reach 85, got {}", h.snap.tool_setting("size").unwrap().value);

        if !size_first {
            let w3 = [wc[0], wc[1] - 14.0];
            let _ = step_touch_rebuilt(&mut h, 11, PointerPhase::Down, w1, 350);
            let _ = step_touch_rebuilt(&mut h, 12, PointerPhase::Down, w2, 10);
            let _ = step_touch_rebuilt(&mut h, 11, PointerPhase::Move, [w1[0] - 10.0, w1[1]], 10);
            let _ = step_touch_rebuilt(&mut h, 13, PointerPhase::Down, w3, 10);
            let _ = step_touch_rebuilt(&mut h, 11, PointerPhase::Up, [w1[0] - 10.0, w1[1]], 10);
            let _ = step_touch_rebuilt(&mut h, 12, PointerPhase::Up, w2, 10);
            let _ = step_touch_rebuilt(&mut h, 13, PointerPhase::Up, w3, 10);
            assert_eq!(h.session.state().colors.foreground, c1, "drifting third finger on wheel must still join wheel group for Redo");
        }
    }

    let overlapping_taps = |duplicate_size: bool| {
        let mut h = scrolling_illustrator_harness();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let p1 = slider_point_for(tr_sz, &num_sz, 45.0);
        let p2 = if duplicate_size { slider_point_for(tr_sz, &num_sz, 85.0) } else { slider_point_for(tr_fl, &num_fl, 0.45) };
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, p1, 25);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, p2, 25);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p1, 25);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, p2, 25);
        assert!((h.snap.tool_setting("size").unwrap().value - 45.0).abs() < 3.0, "dup={duplicate_size}: Size={}", h.snap.tool_setting("size").unwrap().value);
        if !duplicate_size {
            assert!((h.snap.tool_setting("flow").unwrap().value - 0.45).abs() < 0.03, "Strength={}", h.snap.tool_setting("flow").unwrap().value);
        }
    };
    overlapping_taps(false);
    overlapping_taps(true);

    for lift_strength_first in [true, false] {
        let mut h = scrolling_illustrator_harness();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let p_sz30 = slider_point_for(tr_sz, &num_sz, 30.0);
        let p_sz85 = slider_point_for(tr_sz, &num_sz, 85.0);
        let p_fl22 = slider_point_for(tr_fl, &num_fl, 0.22);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, p_sz30, 25);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Move, p_sz85, 25);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, p_fl22, 25);
        if lift_strength_first {
            let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, p_fl22, 25);
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p_sz85, 25);
        } else {
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p_sz85, 25);
            let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, p_fl22, 25);
        }
        assert!((h.snap.tool_setting("size").unwrap().value - 85.0).abs() < 4.0);
        assert!((h.snap.tool_setting("flow").unwrap().value - 0.22).abs() < 0.04, "lift_strength_first={lift_strength_first}: got {}", h.snap.tool_setting("flow").unwrap().value);
    }

    for mouse_lifts_first in [true, false] {
        let mut h = scrolling_illustrator_harness();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let p_sz70 = slider_point_for(tr_sz, &num_sz, 70.0);
        let p_fl22 = slider_point_for(tr_fl, &num_fl, 0.22);
        step_mouse_rebuilt(&mut h, PointerPhase::Down, p_sz70, 25);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, p_fl22, 25);
        if mouse_lifts_first {
            step_mouse_rebuilt(&mut h, PointerPhase::Up, p_sz70, 25);
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p_fl22, 25);
        } else {
            let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p_fl22, 25);
            step_mouse_rebuilt(&mut h, PointerPhase::Up, p_sz70, 25);
        }
        assert!((h.snap.tool_setting("flow").unwrap().value - 0.22).abs() < 0.04, "mouse_lifts_first={mouse_lifts_first}: got {}", h.snap.tool_setting("flow").unwrap().value);
    }

    let mouse_wheel_plus_tap = || {
        let mut h = scrolling_illustrator_harness();
        let wc = ReproHarness::center(color_panel_wheel_rect(&h));
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let p_fl22 = slider_point_for(tr_fl, &num_fl, 0.22);
        let c0 = h.session.state().colors.foreground;
        step_mouse_rebuilt(&mut h, PointerPhase::Down, [wc[0] - 12.0, wc[1] + 10.0], 25);
        step_mouse_rebuilt(&mut h, PointerPhase::Move, [wc[0] - 12.0, wc[1] - 24.0], 25);
        let picked = h.session.state().colors.foreground;
        assert_ne!(picked, c0);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, p_fl22, 25);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, p_fl22, 25);
        step_mouse_rebuilt(&mut h, PointerPhase::Up, [wc[0] - 12.0, wc[1] - 24.0], 25);
        assert_eq!(h.session.state().colors.foreground, picked);
        assert!((h.snap.tool_setting("flow").unwrap().value - 0.22).abs() < 0.04);
    };
    mouse_wheel_plus_tap();
}

fn tool_settings_scroll_key(h: &ReproHarness) -> ctk::ScrollAreaKey {
    h.host.latest_layout().scroll_bindings.iter_routed()
        .find(|(_, b, hit)| b.max_scroll_y > 0.0 && b.axis == ctk::GestureAxis::Vertical && matches!(hit.owner, crate::hit::ComponentKey::Panel(_, layer_ui::Panel::ToolSettings)))
        .map(|(&k, _, _)| k)
        .expect("ToolSettings vertical scroll binding")
}

#[test]
fn duplicate_setting_drains_and_single_scroll_owner_keeps_scrub_beside_scroll() {
    for (first_is_track, second_is_track) in [(true, true), (false, false), (true, false), (false, true)] {
        let mut h = scrolling_illustrator_harness();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_num = ReproHarness::center(find_tool_panel_readout(&h, "size"));
        let p_sz30 = slider_point_for(tr_sz, &num_sz, 30.0);
        let p_sz85 = slider_point_for(tr_sz, &num_sz, 85.0);
        let p_dup = slider_point_for(tr_sz, &num_sz, 120.0);
        let p_low = slider_point_for(tr_sz, &num_sz, 16.0);
        let (f1_start, f1_end) = if first_is_track { (p_sz30, p_sz85) } else { (p_num, [p_num[0], p_num[1] - 65.0]) };
        let (f2_start, f2_end) = if second_is_track { (p_dup, p_low) } else { (p_num, [p_num[0], p_num[1] + 45.0]) };
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, f1_start, 10);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Move, f1_end, 10);
        let held = h.snap.tool_setting("size").unwrap().value;
        assert!(held > 35.0, "first_is_track={first_is_track}: held={held}");
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, f2_start, 10);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, f1_end, 10);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Move, f2_end, 10);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, f2_end, 10);
        assert!((h.snap.tool_setting("size").unwrap().value - held).abs() < 1.0,
            "first_is_track={first_is_track} second_is_track={second_is_track}: expected {held}, got {}", h.snap.tool_setting("size").unwrap().value);
    }

    for second_scrubs_number in [false, true] {
        let mut h = scrolling_illustrator_harness();
        let sk = tool_settings_scroll_key(&h);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let s1 = slider_point_for(tr_sz, &num_sz, 30.0);
        let s2 = if second_scrubs_number { ReproHarness::center(find_tool_panel_readout(&h, "flow")) } else { slider_point_for(tr_fl, &num_fl, 0.50) };
        let s2_end = if second_scrubs_number { [s2[0], s2[1] - 29.0] } else { [s2[0], s2[1] - 12.0] };
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Down, s1, 10);
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Down, s2, 10);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Move, [s1[0], s1[1] - 12.0], 10);
        let y_after_1 = h.host.scroll_offset(sk);
        assert!((y_after_1 - 12.0).abs() < 1.5, "first finger scrolled ToolSettings by 12: {y_after_1}");
        let _ = step_touch_rebuilt(&mut h, 2, PointerPhase::Move, s2_end, 10);
        assert!((h.host.scroll_offset(sk) - y_after_1).abs() < 0.5, "second_scrubs_number={second_scrubs_number}: view scroll unchanged at {}", h.host.scroll_offset(sk));
        let lift2 = step_touch_rebuilt(&mut h, 2, PointerPhase::Up, s2_end, 10);
        assert!(!lift2.ops.iter().any(|op| matches!(op, crate::AppOutputOp::Effect(ctk::Effect::StartFling(_)))), "lifting finger 2 must not start a fling");
        if second_scrubs_number {
            assert!(h.snap.tool_setting("flow").unwrap().value > 0.54, "Strength number scrubbed beside scroll: {}", h.snap.tool_setting("flow").unwrap().value);
        }
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Move, [s1[0], s1[1] - 26.0], 10);
        assert!((h.host.scroll_offset(sk) - 26.0).abs() < 1.5, "second_scrubs_number={second_scrubs_number}: first finger keeps scrolling to 26, got {}", h.snap.tool_setting("size").unwrap().value);
        let _ = step_touch_rebuilt(&mut h, 1, PointerPhase::Up, [s1[0], s1[1] - 26.0], 10);
    }
}

fn router_gpen_harness(hand: ctk::DrawingHand, vp: [f32; 2], scale: f32, size: f32, strength: f32) -> (ReproHarness, crate::tests::TestRouter) {
    use layer_core::DefaultBrushPreset;
    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
    h.dispatch_and_publish(UiAction::SetBrushSize { value: size });
    h.dispatch_and_publish(UiAction::SetBrushStrength { value: strength });
    let scene = h.build();
    let mut router = crate::tests::TestRouter::new();
    router.set_layout(vp, scale);
    router.set_palm(hand, false);
    router.sync(scene.scene.hit_regions);
    (h, router)
}

fn apply_routed(h: &mut ReproHarness, out: crate::UiEventOutcome) -> Vec<UiAction> {
    let actions: Vec<_> = out.into_ui_actions().collect();
    for a in &actions {
        h.session.dispatch(a.clone()).unwrap();
    }
    h.publish();
    actions
}

fn routed_touch(
    h: &mut ReproHarness,
    r: &mut crate::tests::TestRouter,
    slot: i32,
    phase: PointerPhase,
    pos: [f32; 2],
    vp_scale: ([f32; 2], f32),
    now_ns: u64,
) -> Vec<UiAction> {
    let out = r.touch(&mut h.host, slot, phase, pos, vp_scale, now_ns);
    apply_routed(h, out)
}

#[test]
fn pen_on_paper_with_finger_controls_both_orders_and_waiting_slop() {
    use ctk_runtime::router::{PenPhase, RouterAction};

    let vp = [1440.0, 900.0];
    let pen_outside = [720.0, 450.0];
    let right_tilt = [0.35, 0.0];
    let left_tilt = [-0.35, 0.0];

    let check_pen_first_waiting_lift = || {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_sz40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let (acts, out) = r.pen(&mut h.host, PenPhase::Down, pen_outside, right_tilt, (vp, 1.0), 10 * MS);
        assert!(acts.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(out.ops.is_empty());

        let d = r.touch(&mut h.host, 1, PointerPhase::Down, p_sz40, (vp, 1.0), 20 * MS);
        let m = r.touch(&mut h.host, 1, PointerPhase::Move, [p_sz40[0] + 3.0, p_sz40[1]], (vp, 1.0), 30 * MS);
        assert!(d.ops.is_empty() && m.ops.is_empty(), "waiting press inside slop emits nothing: d={:?} m={:?}", d.ops, m.ops);
        assert!(!h.host.has_pointer_capture(), "waiting press retains no scene capture");

        let (_, pu) = r.pen(&mut h.host, PenPhase::Up, pen_outside, right_tilt, (vp, 1.0), 40 * MS);
        assert!(pu.ops.is_empty());
        let u = r.touch(&mut h.host, 1, PointerPhase::Up, [p_sz40[0] + 3.0, p_sz40[1]], (vp, 1.0), 50 * MS);
        assert!(u.ops.is_empty(), "waiting press lifted inside slop after pen lift emits no tail: {:?}", u.ops);
        assert!((h.session.state().brush.diameter - 8.0).abs() < 1e-2);

        let start = slider_drag_start(tr_sz, p_sz40);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, start, (vp, 1.0), 70 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, p_sz40, (vp, 1.0), 80 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, p_sz40, (vp, 1.0), 90 * MS);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0, "next fresh drag works after waiting lift: {}", h.session.state().brush.diameter);
    };
    check_pen_first_waiting_lift();

    let check_pen_first_cross_slop = || {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_sz40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let start = slider_drag_start(tr_sz, p_sz40);
        let _ = r.pen(&mut h.host, PenPhase::Down, pen_outside, right_tilt, (vp, 1.0), 10 * MS);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Down, start, (vp, 1.0), 20 * MS).ops.is_empty());
        let mv = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_sz40, (vp, 1.0), 30 * MS);
        assert!(mv.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Down { .. } })), "cross slop activates Down: {mv:?}");
        assert!((h.snap.tool_setting("size").unwrap().value - 40.0).abs() < 2.0);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_sz40, (vp, 1.0), 40 * MS);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_outside, right_tilt, (vp, 1.0), 50 * MS);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0);
    };
    check_pen_first_cross_slop();

    let check_finger_first_orders = || {
        for jitter in [0.0f32, 3.0] {
            for pen_lifts_first in [true, false] {
                let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
                let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
                let p_sz40 = slider_point_for(tr_sz, &num_sz, 40.0);
                let start = slider_drag_start(tr_sz, p_sz40);
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, start, (vp, 1.0), 10 * MS);
                if jitter > 0.0 {
                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, [start[0] + jitter, start[1]], (vp, 1.0), 15 * MS);
                }
                let before_pen = h.session.state().brush.diameter;
                let (pen_acts, land_out) = r.pen(&mut h.host, PenPhase::Down, pen_outside, right_tilt, (vp, 1.0), 20 * MS);
                assert!(pen_acts.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
                assert!(land_out.ops.is_empty(), "jitter={jitter} pen_lifts_first={pen_lifts_first}: resting finger must not cancel on pen landing: {:?}", land_out.ops);
                assert!((h.session.state().brush.diameter - before_pen).abs() < 1e-2, "jitter={jitter}: value unchanged across pen landing");
                let mv = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_sz40, (vp, 1.0), 25 * MS);
                assert!(!mv.is_empty(), "jitter={jitter}: continuing Move updates slider");
                assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0, "jitter={jitter}: Size reached 40, got {}", h.session.state().brush.diameter);
                if pen_lifts_first {
                    let _ = r.pen(&mut h.host, PenPhase::Up, pen_outside, right_tilt, (vp, 1.0), 30 * MS);
                    let up = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_sz40, (vp, 1.0), 35 * MS);
                    assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })));
                } else {
                    let up = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_sz40, (vp, 1.0), 30 * MS);
                    assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })));
                    let _ = r.pen(&mut h.host, PenPhase::Up, pen_outside, right_tilt, (vp, 1.0), 35 * MS);
                }
                assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0, "jitter={jitter} pen_lifts_first={pen_lifts_first}: final Size preserved");
            }
        }

        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_sz40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let start = slider_drag_start(tr_sz, p_sz40);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, start, (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_sz40, (vp, 1.0), 15 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, start, (vp, 1.0), 18 * MS);
        let (_, land_out) = r.pen(&mut h.host, PenPhase::Down, pen_outside, right_tilt, (vp, 1.0), 20 * MS);
        assert!(land_out.ops.is_empty(), "returning drag survives pen landing without Cancel: {:?}", land_out.ops);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_sz40, (vp, 1.0), 25 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_sz40, (vp, 1.0), 30 * MS);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_outside, right_tilt, (vp, 1.0), 35 * MS);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0);
    };
    check_finger_first_orders();

    let check_real_in_zone_landing_and_hover = |use_hover: bool| {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Left, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_sz40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let start = slider_drag_start(tr_sz, p_sz40);
        let pen_near_slider = [p_sz40[0] + 60.0, p_sz40[1] - 20.0];
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, start, (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_sz40, (vp, 1.0), 15 * MS);
        assert!((h.snap.tool_setting("size").unwrap().value - 40.0).abs() < 2.0);

        let phase = if use_hover { PenPhase::Hover } else { PenPhase::Down };
        let (_, out) = r.pen(&mut h.host, phase, pen_near_slider, left_tilt, (vp, 1.0), 20 * MS);
        let actions = apply_routed(&mut h, out);
        assert_eq!(actions.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 1,
            "use_hover={use_hover}: real in-zone pen must emit one ControlInput::Cancel: {actions:?}");
        assert!(!actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Lost { .. } | ControlInput::Up { .. } })));
        assert!((h.session.state().brush.diameter - 8.0).abs() < 1e-2, "use_hover={use_hover}: Size restored to 8, got {}", h.session.state().brush.diameter);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Move, [p_sz40[0] + 20.0, p_sz40[1]], (vp, 1.0), 25 * MS).ops.is_empty());
        assert!(r.touch(&mut h.host, 1, PointerPhase::Up, [p_sz40[0] + 20.0, p_sz40[1]], (vp, 1.0), 30 * MS).ops.is_empty());
        let _ = r.pen_leave(&mut h.host, vp, 35 * MS);
    };
    check_real_in_zone_landing_and_hover(false);
    check_real_in_zone_landing_and_hover(true);
}

#[test]
fn pen_on_paper_mid_line_palm_rollback_and_two_fingers_with_undo_guard() {
    use ctk_runtime::router::PenPhase;
    use layer_core::DefaultBrushPreset;
    use layer_engine::PenPhase as EngPenPhase;

    let vp = [1440.0, 900.0];
    let make_gpen_8 = |blocked: bool| {
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.session.frame(h.now, h.now).unwrap();
        h.session.engine().recording.lock().unwrap().start("run").unwrap();
        if blocked { h.session.renderer_mut().painting_unready = true; }
        h
    };
    let send_palm_rollback = |h: &mut ReproHarness, id: u64, pos: [f32; 2], missing_layout: bool| -> Vec<UiAction> {
        h.now += 10 * MS;
        let ev = PointerEvent::touch(id, PointerPhase::Cancel, pos, h.viewport, h.now)
            .with_device_ns(h.now)
            .with_palm(ctk::PalmTouch::ROLLBACK);
        let out = if missing_layout {
            h.host.dispatch_pointer_routed(ev, (999_999, None, None), Default::default())
        } else {
            h.host.dispatch_pointer(ev)
        };
        let actions: Vec<_> = out.into_ui_actions().collect();
        for a in &actions { h.session.dispatch(a.clone()).unwrap(); }
        actions
    };

    for blocked in [false, true] {
        for missing_layout in [false, true] {
            let mut h = make_gpen_8(blocked);
            let hist_before = h.session.engine().undo_len();
            let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
            let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
            let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;

            pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
            let _ = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_40_pt), sz_40_pt, 10).expect("Size capture");
            pen_sample_in(&mut h, 2, EngPenPhase::Move, [160.0, 120.0]);

            h.publish();
            let _ = h.build();
            let cancel_actions = send_palm_rollback(&mut h, 1, sz_40_pt, missing_layout);
            assert_eq!(cancel_actions.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 1,
                "blocked={blocked} missing_layout={missing_layout}: expected one Cancel: {cancel_actions:?}");
            assert!(!cancel_actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Lost { .. } | ControlInput::Up { .. } })));
            assert!(h.touch(1, PointerPhase::Up, sz_40_pt, 10).into_ui_actions().next().is_none(), "late Up after rollback emits nothing");

            pen_sample_in(&mut h, 3, EngPenPhase::Move, [220.0, 120.0]);
            pen_sample_in(&mut h, 4, EngPenPhase::Up, [220.0, 120.0]);
            h.session.renderer_mut().painting_unready = false;
            h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (contact, inks) = recorded_contact_and_inks(&h.session);
            assert!((contact.brush.diameter - 8.0).abs() < 1e-2);
            assert_eq!(inks.len(), 2, "blocked={blocked} missing_layout={missing_layout}: {inks:?}");
            assert_eq!(inks[0].0, 1);
            assert!((inks[0].1.diameter - sz_40).abs() < 1.0);
            assert_eq!(inks[1].0, 2);
            assert!((inks[1].1.diameter - 8.0).abs() < 1e-2);
            assert_eq!(h.session.engine().undo_len(), hist_before + 1, "one stroke to undo");
            assert!((h.session.state().brush.diameter - 8.0).abs() < 1e-2);
        }

        let mut h = make_gpen_8(blocked);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
        let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
        let fl_40_pt = slider_point_for(tr_fl, &num_fl, 0.4);
        let fl_70_pt = slider_point_for(tr_fl, &num_fl, 0.7);
        let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;
        let fl_40 = num_fl.resolve_position(1.0, slider_fill(&num_fl, 0.4)) as f32;
        let fl_70 = num_fl.resolve_position(1.0, slider_fill(&num_fl, 0.7)) as f32;

        pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
        let _ = touch_drag_capture(&mut h, 1, slider_drag_start(tr_sz, sz_40_pt), sz_40_pt, 10).unwrap();
        let _ = touch_drag_capture(&mut h, 2, slider_drag_start(tr_fl, fl_40_pt), fl_40_pt, 10).unwrap();
        pen_sample_in(&mut h, 2, EngPenPhase::Move, [160.0, 120.0]);
        let cancel_actions = send_palm_rollback(&mut h, 1, sz_40_pt, false);
        assert_eq!(cancel_actions.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 1);
        pen_sample_in(&mut h, 3, EngPenPhase::Move, [200.0, 120.0]);
        assert!(touch_apply(&mut h, 2, PointerPhase::Move, fl_70_pt, 10).into_iter().any(|a| a), "Strength survives Size rollback and moves again");
        pen_sample_in(&mut h, 4, EngPenPhase::Move, [240.0, 120.0]);
        pen_sample_in(&mut h, 5, EngPenPhase::Up, [240.0, 120.0]);
        let _ = touch_apply(&mut h, 2, PointerPhase::Up, fl_70_pt, 10);
        h.session.renderer_mut().painting_unready = false;
        h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (_, inks) = recorded_contact_and_inks(&h.session);
        assert_eq!(inks.len(), 3, "blocked={blocked}: {inks:?}");
        assert!((inks[0].1.diameter - sz_40).abs() < 1.0 && (inks[0].1.flow - fl_40).abs() < 0.03);
        assert!((inks[1].1.diameter - 8.0).abs() < 1e-2 && (inks[1].1.flow - fl_40).abs() < 0.03);
        assert!((inks[2].1.diameter - 8.0).abs() < 1e-2 && (inks[2].1.flow - fl_70).abs() < 0.03);
    }

    let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
    pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
    pen_sample_in(&mut h, 2, EngPenPhase::Up, [160.0, 120.0]);
    h.session.frame(h.now + 20 * MS, h.now + 20 * MS).unwrap();
    h.publish();
    let scene = h.build();
    r.sync(scene.scene.hit_regions);
    let hist_after_first = h.session.engine().undo_len();
    assert!(hist_after_first >= 1);

    let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
    let (_, tr_fl, num_fl) = find_tool_panel_slider(&h, "flow");
    let sz_40_pt = slider_point_for(tr_sz, &num_sz, 40.0);
    let sz_60_pt = slider_point_for(tr_sz, &num_sz, 60.0);
    let fl_40_pt = slider_point_for(tr_fl, &num_fl, 0.4);
    let fl_75_pt = slider_point_for(tr_fl, &num_fl, 0.75);
    let undo_r = h.host.latest_layout().hits.iter().find_map(|(rect, hit)| {
        let parts = &h.host.latest_layout().parts;
        let header_undo = matches!(parts.header(*hit), Some(crate::header::HeaderPart::Item {
            item: layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: CommandId::Undo } }, ..
        }));
        let tile_undo = matches!(parts.panel(*hit), Some((_, PanelPart::ToolbarTile {
            control: layer_ui::ToolbarControl::Command { command: CommandId::Undo }, ..
        })));
        (header_undo || tile_undo).then_some(*rect)
    }).expect("Undo button");

    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, slider_drag_start(tr_sz, sz_40_pt), (vp, 1.0), 10 * MS);
    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_40_pt, (vp, 1.0), 15 * MS);
    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, slider_drag_start(tr_fl, fl_40_pt), (vp, 1.0), 18 * MS);
    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, fl_40_pt, (vp, 1.0), 20 * MS);
    let (_, land_out) = r.pen(&mut h.host, PenPhase::Down, [720.0, 450.0], [0.35, 0.0], (vp, 1.0), 25 * MS);
    assert!(land_out.ops.is_empty());
    h.session.engine().recording.lock().unwrap().start("two_fingers").unwrap();
    pen_sample_in(&mut h, 10, EngPenPhase::Down, [100.0, 200.0]);
    pen_sample_in(&mut h, 11, EngPenPhase::Move, [180.0, 200.0]);

    let undo_center = ReproHarness::center(undo_r);
    assert!(r.touch(&mut h.host, 3, PointerPhase::Down, undo_center, (vp, 1.0), 30 * MS).ops.is_empty(), "third finger on Undo during stroke is suppressed by router");
    assert!(r.touch(&mut h.host, 3, PointerPhase::Up, undo_center, (vp, 1.0), 35 * MS).ops.is_empty());

    pen_sample_in(&mut h, 12, EngPenPhase::Up, [200.0, 200.0]);
    let (_, pen_up_out) = r.pen(&mut h.host, PenPhase::Up, [720.0, 450.0], [0.35, 0.0], (vp, 1.0), 40 * MS);
    assert!(pen_up_out.ops.is_empty());

    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_60_pt, (vp, 1.0), 45 * MS);
    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, fl_75_pt, (vp, 1.0), 50 * MS);
    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_60_pt, (vp, 1.0), 55 * MS);
    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, fl_75_pt, (vp, 1.0), 60 * MS);
    h.session.frame(h.now + 80 * MS, h.now + 80 * MS).unwrap();
    h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (stroke_contact, stroke_inks) = recorded_contact_and_inks(&h.session);
    assert!((stroke_contact.brush.diameter - 40.0).abs() < 2.0 && (stroke_contact.brush.flow - 0.4).abs() < 0.04);
    assert!(stroke_inks.is_empty(), "post-pen-lift edits must not enter finished stroke: {stroke_inks:?}");
    assert_eq!(h.session.engine().undo_len(), hist_after_first + 1, "no Undo may run during or after stroke");

    h.session.engine().recording.lock().unwrap().saved();
    h.session.engine().recording.lock().unwrap().start("next_line").unwrap();
    pen_sample_in(&mut h, 20, EngPenPhase::Down, [100.0, 260.0]);
    pen_sample_in(&mut h, 21, EngPenPhase::Up, [160.0, 260.0]);
    h.session.frame(h.now + 100 * MS, h.now + 100 * MS).unwrap();
    h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (next_contact, _) = recorded_contact_and_inks(&h.session);
    assert!((next_contact.brush.diameter - 60.0).abs() < 2.0 && (next_contact.brush.flow - 0.75).abs() < 0.04,
        "post-pen-lift edits take effect on next line only: {:?}", next_contact.brush);
}

#[test]
fn waiting_pen_first_press_drains_duplicates_expires_on_brush_switch_and_respects_ignore_fingers() {
    use ctk_runtime::router::PenPhase;
    use layer_core::DefaultBrushPreset;
    use layer_engine::PenPhase as EngPenPhase;

    let vp = [1440.0, 900.0];
    let pen_pos = [720.0, 450.0];
    let tilt = [0.35, 0.0];

    let check_duplicate_during_pen = |mode: u8| {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        h.session.frame(h.now, h.now).unwrap();
        h.session.engine().recording.lock().unwrap().start("dup").unwrap();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_12 = slider_point_for(tr_sz, &num_sz, 12.7);
        let p_40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let p_200 = slider_point_for(tr_sz, &num_sz, 200.0);
        let p_80 = slider_point_for(tr_sz, &num_sz, 80.0);
        let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;

        if mode == 3 {
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, p_12, (vp, 1.0), 10 * MS);
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_40, (vp, 1.0), 15 * MS);
            let (_, out) = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 20 * MS);
            assert!(out.ops.is_empty());
            pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
        } else {
            let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 10 * MS);
            pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
            assert!(r.touch(&mut h.host, 1, PointerPhase::Down, p_12, (vp, 1.0), 15 * MS).ops.is_empty());
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_40, (vp, 1.0), 20 * MS);
        }
        pen_sample_in(&mut h, 2, EngPenPhase::Move, [160.0, 120.0]);

        assert!(r.touch(&mut h.host, 2, PointerPhase::Down, p_200, (vp, 1.0), 25 * MS).ops.is_empty());
        if mode == 2 {
            pen_sample_in(&mut h, 3, EngPenPhase::Up, [180.0, 120.0]);
            let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 28 * MS);
        }
        if mode == 1 {
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Cancel, p_40, (vp, 1.0), 30 * MS);
        } else {
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_40, (vp, 1.0), 30 * MS);
        }

        let b_m = r.touch(&mut h.host, 2, PointerPhase::Move, p_80, (vp, 1.0), 35 * MS);
        let b_u = r.touch(&mut h.host, 2, PointerPhase::Up, p_80, (vp, 1.0), 40 * MS);
        assert!(b_m.ops.is_empty() && b_u.ops.is_empty(), "mode={mode}: refused second finger must stay drained through lift: m={:?} u={:?}", b_m.ops, b_u.ops);

        if mode != 2 {
            pen_sample_in(&mut h, 3, EngPenPhase::Move, [220.0, 120.0]);
            pen_sample_in(&mut h, 4, EngPenPhase::Up, [220.0, 120.0]);
            let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 45 * MS);
        }
        h.session.frame(h.now + 60 * MS, h.now + 60 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&h.session);
        if mode == 3 {
            assert!((contact.brush.diameter - sz_40).abs() < 1.5);
            assert!(inks.is_empty(), "mode=3: no extra ink after refused B: {inks:?}");
        } else {
            assert!((contact.brush.diameter - 8.0).abs() < 1e-2);
            assert_eq!(inks.len(), 1, "mode={mode}: only A's 40 belongs in recording: {inks:?}");
            assert!((inks[0].1.diameter - sz_40).abs() < 1.5);
        }
        assert!((h.session.state().brush.diameter - sz_40).abs() < 1.5, "mode={mode}: final brush stays at 40, got {}", h.session.state().brush.diameter);
    };
    for mode in 0..4 {
        check_duplicate_during_pen(mode);
    }

    let check_two_waiting_on_wheel = || {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let wc = ReproHarness::center(color_panel_wheel_rect(&h));
        let p_a0 = [wc[0] - 12.0, wc[1]];
        let p_a1 = [wc[0] + 16.0, wc[1] - 12.0];
        let p_b0 = [wc[0] + 12.0, wc[1] + 6.0];
        let p_b1 = [wc[0] - 16.0, wc[1] + 14.0];
        let c0 = h.session.state().colors.foreground;

        let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 10 * MS);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Down, p_a0, (vp, 1.0), 15 * MS).ops.is_empty());
        assert!(r.touch(&mut h.host, 2, PointerPhase::Down, p_b0, (vp, 1.0), 18 * MS).ops.is_empty());
        let a_mv = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_a1, (vp, 1.0), 22 * MS);
        assert!(!a_mv.is_empty(), "first waiting wheel finger activates on move");
        let color_after_a = h.session.state().colors.foreground;
        assert_ne!(color_after_a, c0);

        let b_mv = r.touch(&mut h.host, 2, PointerPhase::Move, p_b1, (vp, 1.0), 26 * MS);
        assert!(b_mv.ops.is_empty(), "second waiting wheel finger is drained instead of starting a chord: {:?}", b_mv.ops);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_a1, (vp, 1.0), 30 * MS);
        let b_mv2 = r.touch(&mut h.host, 2, PointerPhase::Move, [p_b1[0] - 10.0, p_b1[1]], (vp, 1.0), 34 * MS);
        let b_up = r.touch(&mut h.host, 2, PointerPhase::Up, [p_b1[0] - 10.0, p_b1[1]], (vp, 1.0), 38 * MS);
        assert!(b_mv2.ops.is_empty() && b_up.ops.is_empty(), "drained wheel finger stays drained after A lifts");
        assert_eq!(h.session.state().colors.foreground, color_after_a);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 42 * MS);
    };
    check_two_waiting_on_wheel();

    let check_brush_switch_expires_waiting = |preset: DefaultBrushPreset, tap_row: bool| {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_12 = slider_point_for(tr_sz, &num_sz, 12.7);
        let p_40 = slider_point_for(tr_sz, &num_sz, 40.0);

        let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 10 * MS);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Down, p_12, (vp, 1.0), 15 * MS).ops.is_empty());
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 20 * MS);

        if tap_row {
            let row_r = h.host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                matches!(
                    h.host.latest_layout().parts.panel(*hit),
                    Some((_, PanelPart::ToolChoice { action, .. }))
                        if *unwrap_control_inner(&action) == UiAction::SelectBrush { id: preset as u32 }
                ).then_some(*rect)
            }).expect("brush row for preset");
            let pt = ReproHarness::center(row_r);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, pt, (vp, 1.0), 25 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, pt, (vp, 1.0), 30 * MS);
        } else {
            h.dispatch_and_publish(UiAction::SelectBrush { id: preset as u32 });
        }
        let scene = h.build();
        r.sync(scene.scene.hit_regions);
        assert_eq!(h.session.state().brush.preset, preset as u32);
        let new_brush_size = h.session.state().brush.diameter;

        let mv_out = r.touch(&mut h.host, 1, PointerPhase::Move, p_40, (vp, 1.0), 35 * MS);
        let mut admitted_any = false;
        for a in mv_out.into_ui_actions() {
            admitted_any |= h.session.dispatch(a).unwrap().control_admitted;
        }
        let up_out = r.touch(&mut h.host, 1, PointerPhase::Up, p_40, (vp, 1.0), 40 * MS);
        for a in up_out.into_ui_actions() {
            admitted_any |= h.session.dispatch(a).unwrap().control_admitted;
        }
        h.publish();
        assert!(!admitted_any, "preset={preset:?} tap_row={tap_row}: old GPen binding must be refused");
        assert!((h.session.state().brush.diameter - new_brush_size).abs() < 1e-2,
            "preset={preset:?} tap_row={tap_row}: resting GPen finger must not change new brush ({new_brush_size} -> {})", h.session.state().brush.diameter);
    };
    check_brush_switch_expires_waiting(DefaultBrushPreset::MaruPen, true);
    check_brush_switch_expires_waiting(DefaultBrushPreset::Pencil, false);
    check_brush_switch_expires_waiting(DefaultBrushPreset::Paintbrush, false);

    let check_ordinary_rebuild_keeps_waiting = || {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_12 = slider_point_for(tr_sz, &num_sz, 12.7);
        let p_40 = slider_point_for(tr_sz, &num_sz, 40.0);

        let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 10 * MS);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Down, p_12, (vp, 1.0), 15 * MS).ops.is_empty());
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 20 * MS);

        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 0.8 });
        let scene = h.build();
        r.sync(scene.scene.hit_regions);

        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_40, (vp, 1.0), 30 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, p_40, (vp, 1.0), 35 * MS);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 2.0,
            "ordinary rebuild with same brush keeps waiting drag working, got {}", h.session.state().brush.diameter);
    };
    check_ordinary_rebuild_keeps_waiting();

    let check_ignore_fingers_first_pen = |hover_first: bool| {
        let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 8.0, 1.0);
        r.set_palm_seen(ctk::DrawingHand::Right, true, false);
        h.session.frame(h.now, h.now).unwrap();
        h.session.engine().recording.lock().unwrap().start("ignore").unwrap();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let p_12 = slider_point_for(tr_sz, &num_sz, 12.7);
        let p_40 = slider_point_for(tr_sz, &num_sz, 40.0);
        let p_80 = slider_point_for(tr_sz, &num_sz, 80.0);
        let sz_40 = num_sz.resolve_position(8.0, slider_fill(&num_sz, 40.0)) as f32;

        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, p_12, (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, p_40, (vp, 1.0), 15 * MS);
        assert!((h.snap.tool_setting("size").unwrap().value - sz_40).abs() < 1.5);

        if hover_first {
            let (_, hov_out) = r.pen(&mut h.host, PenPhase::Hover, pen_pos, tilt, (vp, 1.0), 18 * MS);
            let _ = apply_routed(&mut h, hov_out);
        }
        let (_, down_out) = r.pen(&mut h.host, PenPhase::Down, pen_pos, tilt, (vp, 1.0), 20 * MS);
        let end_actions = apply_routed(&mut h, down_out);
        assert!(end_actions.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })),
            "hover_first={hover_first}: first pen Down with Ignore fingers ends moved outside drag at 40: {end_actions:?}");

        pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);
        pen_sample_in(&mut h, 2, EngPenPhase::Move, [160.0, 120.0]);
        assert!(r.touch(&mut h.host, 1, PointerPhase::Move, p_80, (vp, 1.0), 25 * MS).ops.is_empty());
        assert!(r.touch(&mut h.host, 1, PointerPhase::Up, p_80, (vp, 1.0), 30 * MS).ops.is_empty());
        pen_sample_in(&mut h, 3, EngPenPhase::Move, [220.0, 120.0]);
        pen_sample_in(&mut h, 4, EngPenPhase::Up, [220.0, 120.0]);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos, tilt, (vp, 1.0), 35 * MS);

        h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&h.session);
        assert!((contact.brush.diameter - sz_40).abs() < 1.5, "hover_first={hover_first}: recording starts at 40");
        assert!(inks.is_empty(), "hover_first={hover_first}: no mid-line 80 ink when Ignore fingers is on: {inks:?}");
        assert!((h.session.state().brush.diameter - sz_40).abs() < 1.5, "hover_first={hover_first}: brush stays at 40, got {}", h.session.state().brush.diameter);
    };
    check_ignore_fingers_first_pen(false);
    check_ignore_fingers_first_pen(true);
}

#[test]
fn two_brush_rails_drag_concurrently_preserve_card_and_veto_overlap_reset_on_dock_and_phone() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::ToolbarControl;
    use layer_ui_kit::components::brush_slider::BrushSliderGeometry;
    use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;

    let dock_rail = |h: &ReproHarness, want_size: bool| {
        let layout = h.host.latest_layout();
        layout.hits.iter().find_map(|(r, hit)| {
            match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id, track_offset, vertical, numeric, .. }))
                    if (want_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                        || (!want_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                {
                    let geom = BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), vertical);
                    Some((geom, numeric.clone()))
                }
                _ => None,
            }
        }).expect("docked brush rail")
    };
    let dock_card_control = |h: &ReproHarness| {
        let layout = h.host.latest_layout();
        layout.hits.iter().find_map(|(r, hit)| match layout.parts.panel(*hit) {
            Some((_, PanelPart::Action { action, .. })) => match unwrap_control_inner(&action) {
                UiAction::ToggleSliderBookmark { control } => Some((*control, *r)),
                _ => None,
            },
            _ => None,
        })
    };
    let phone_card_bookmark = |h: &ReproHarness| {
        let layout = h.host.latest_layout();
        layout.hits.iter().find_map(|(r, hit)| match layout.parts.phone(*hit) {
            Some(PhonePart::SliderBookmark(idx)) => Some((idx, *r)),
            _ => None,
        })
    };
    let session_strength = |h: &ReproHarness| h.session.state().tool_settings.iter().find(|s| s.id == "flow").unwrap().value;
    let rail_point = |geom: BrushSliderGeometry, num: &layer_ui::NumericControl, v: f32| {
        let fill = resolve_slider_fill_and_text(num, v).0;
        let thumb = geom.thumb_rect_at(fill);
        [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
    };
    let apply_and_build = |h: &mut ReproHarness, out: crate::UiEventOutcome| {
        let actions: Vec<_> = out.into_ui_actions().collect();
        for a in &actions {
            h.session.dispatch(a.clone()).unwrap();
        }
        h.publish();
        let scene = h.build();
        (actions, scene)
    };

    for size_first in [true, false] {
        for lift_second_first in [true, false] {
            let vp = [1440.0, 900.0];
            let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
            h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
            h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
            h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
            let _ = h.build();
            let (sz_g, sz_n) = dock_rail(&h, true);
            let (st_g, st_n) = dock_rail(&h, false);
            let sz_k = rail_point(sz_g, &sz_n, 8.0);
            let st_k = rail_point(st_g, &st_n, 1.0);
            let sz_40 = rail_point(sz_g, &sz_n, 40.0);
            let st_40 = rail_point(st_g, &st_n, 0.4);
            let sz_60 = rail_point(sz_g, &sz_n, 60.0);
            let st_70 = rail_point(st_g, &st_n, 0.7);
            let (a_k, a_m, a_m2, a_ctrl, b_k, b_m, b_m2, b_ctrl) = if size_first {
                (sz_k, sz_40, sz_60, ToolbarControl::BrushSizeSlider, st_k, st_40, st_70, ToolbarControl::BrushStrengthSlider)
            } else {
                (st_k, st_40, st_70, ToolbarControl::BrushStrengthSlider, sz_k, sz_40, sz_60, ToolbarControl::BrushSizeSlider)
            };

            let d1 = h.touch(1, PointerPhase::Down, a_k, 10);
            let _ = apply_and_build(&mut h, d1);
            let m1 = h.touch(1, PointerPhase::Move, a_m, 10);
            let _ = apply_and_build(&mut h, m1);
            assert_eq!(dock_card_control(&h).map(|(c, _)| c), Some(a_ctrl));

            let dup_k = h.touch(9, PointerPhase::Down, a_k, 10);
            assert!(dup_k.ui_actions().next().is_none(), "duplicate docked knob rejected");
            let _ = h.touch(9, PointerPhase::Up, a_k, 10);
            let (_, bm_r) = dock_card_control(&h).expect("docked card bookmark button");
            let bm_d = h.touch(8, PointerPhase::Down, ReproHarness::center(bm_r), 10);
            let bm_u = h.touch(8, PointerPhase::Up, ReproHarness::center(bm_r), 10);
            assert!(bm_d.ui_actions().next().is_none() && bm_u.ui_actions().next().is_none(), "bookmark button rejected during active rail drag");

            let d2 = h.touch(2, PointerPhase::Down, b_k, 10);
            let _ = apply_and_build(&mut h, d2);
            let m2 = h.touch(2, PointerPhase::Move, b_m, 10);
            let _ = apply_and_build(&mut h, m2);
            assert_eq!(dock_card_control(&h).map(|(c, _)| c), Some(b_ctrl));

            if lift_second_first {
                let u2 = h.touch(2, PointerPhase::Up, b_m, 10);
                let _ = apply_and_build(&mut h, u2);
                assert_eq!(dock_card_control(&h).map(|(c, _)| c), Some(a_ctrl));
                let m1b = h.touch(1, PointerPhase::Move, a_m2, 10);
                let _ = apply_and_build(&mut h, m1b);
                let u1 = h.touch(1, PointerPhase::Up, a_m2, 10);
                let _ = apply_and_build(&mut h, u1);
            } else {
                let u1 = h.touch(1, PointerPhase::Up, a_m, 10);
                let _ = apply_and_build(&mut h, u1);
                assert_eq!(dock_card_control(&h).map(|(c, _)| c), Some(b_ctrl));
                let m2b = h.touch(2, PointerPhase::Move, b_m2, 10);
                let _ = apply_and_build(&mut h, m2b);
                let u2 = h.touch(2, PointerPhase::Up, b_m2, 10);
                let _ = apply_and_build(&mut h, u2);
            }
            assert!(dock_card_control(&h).is_none());
            let (exp_sz, exp_st) = match (size_first, lift_second_first) {
                (true, true) | (false, false) => (60.0_f32, 0.4_f32),
                (true, false) | (false, true) => (40.0_f32, 0.7_f32),
            };
            assert!((h.session.state().brush.diameter - exp_sz).abs() < 3.0, "dock size_first={size_first} lift_second={lift_second_first}: size {}", h.session.state().brush.diameter);
            assert!((session_strength(&h) - exp_st).abs() < 0.06, "dock size_first={size_first} lift_second={lift_second_first}: strength {}", session_strength(&h));
        }
    }

    for vp in [[390.0_f32, 844.0], [844.0, 390.0]] {
        for size_first in [true, false] {
            for lift_second_first in [true, false] {
                let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
                h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
                h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
                h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
                let _ = h.build();
                let ctx0 = h.session.state().toolbar_context();
                let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
                let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
                let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
                let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
                let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
                let sz_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).expect("phone size knob"));
                let st_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(1)).expect("phone strength knob"));
                let sz_40 = [sz_k[0], rail_point(sz_g, &sz_n, 40.0)[1]];
                let st_40 = [st_k[0], rail_point(st_g, &st_n, 0.4)[1]];
                let sz_60 = [sz_k[0], rail_point(sz_g, &sz_n, 60.0)[1]];
                let st_70 = [st_k[0], rail_point(st_g, &st_n, 0.7)[1]];

                let check_card_sync = |h: &ReproHarness, scene: &crate::BuiltScene, expected_idx: usize, step: &str| {
                    assert_eq!(phone_card_bookmark(h).map(|(i, _)| i), Some(expected_idx), "{step}: card index");
                    let entry = h.host.state.phone.slider_popup_entry(&h.snap).expect("slider_popup_entry");
                    let pop = scene.scene.hit_regions.popover().expect("built popover");
                    assert_eq!(pop.id, entry.id, "{step}: generation matches");
                    assert_eq!(pop.steered_by, entry.steered_by, "{step}: steer matches");
                    assert_eq!(entry.steered_by, ctk_scene::SteerKeys::one(layer_ui_kit::components::header::phone::phone_slider_steer(expected_idx)), "{step}: steer index matches");
                };

                let (a_idx, a_k, a_m, a_m2, a_tuple, b_idx, b_k, b_m, b_m2, b_tuple) = if size_first {
                    (0usize, sz_k, sz_40, sz_60, (ToolbarControl::BrushSizeSlider, 8.0_f32, ctx0),
                     1usize, st_k, st_40, st_70, (ToolbarControl::BrushStrengthSlider, 1.0_f32, ctx0))
                } else {
                    (1usize, st_k, st_40, st_70, (ToolbarControl::BrushStrengthSlider, 1.0_f32, ctx0),
                     0usize, sz_k, sz_40, sz_60, (ToolbarControl::BrushSizeSlider, 8.0_f32, ctx0))
                };

                let d1 = h.touch(1, PointerPhase::Down, a_k, 10);
                let (_, s1) = apply_and_build(&mut h, d1);
                check_card_sync(&h, &s1, a_idx, "after A down");
                let m1 = h.touch(1, PointerPhase::Move, a_m, 10);
                let (_, s1m) = apply_and_build(&mut h, m1);
                check_card_sync(&h, &s1m, a_idx, "after A move");
                assert_eq!(h.session.state().phone.slider, Some(a_tuple));

                let dup = h.touch(9, PointerPhase::Down, a_k, 10);
                assert!(dup.ui_actions().next().is_none(), "phone duplicate knob rejected");
                let _ = h.touch(9, PointerPhase::Up, a_k, 10);
                let (_, bm_r) = phone_card_bookmark(&h).expect("phone card bookmark button");
                assert!(h.touch(8, PointerPhase::Down, ReproHarness::center(bm_r), 10).ui_actions().next().is_none());
                assert!(h.touch(8, PointerPhase::Up, ReproHarness::center(bm_r), 10).ui_actions().next().is_none());

                let d2 = h.touch(2, PointerPhase::Down, b_k, 10);
                let (_, s2) = apply_and_build(&mut h, d2);
                check_card_sync(&h, &s2, b_idx, "after B down");
                let m2 = h.touch(2, PointerPhase::Move, b_m, 10);
                let (_, s2m) = apply_and_build(&mut h, m2);
                check_card_sync(&h, &s2m, b_idx, "after B move");
                assert_eq!(h.session.state().phone.slider, Some(b_tuple));

                let m1_back = h.touch(1, PointerPhase::Move, [a_m[0], a_m[1] - 4.0], 10);
                let (_, s1b) = apply_and_build(&mut h, m1_back);
                check_card_sync(&h, &s1b, a_idx, "after A move switches card back");

                let m2_back = h.touch(2, PointerPhase::Move, [b_m[0], b_m[1] - 4.0], 10);
                let (_, s2b) = apply_and_build(&mut h, m2_back);
                check_card_sync(&h, &s2b, b_idx, "after B move switches card to B");

                if lift_second_first {
                    let u2 = h.touch(2, PointerPhase::Up, b_m, 10);
                    let (_, su2) = apply_and_build(&mut h, u2);
                    check_card_sync(&h, &su2, a_idx, "after B lift restores A card");
                    assert_eq!(h.session.state().phone.slider, Some(a_tuple));
                    let m1c = h.touch(1, PointerPhase::Move, a_m2, 10);
                    let _ = apply_and_build(&mut h, m1c);
                    let u1 = h.touch(1, PointerPhase::Up, a_m2, 10);
                    let _ = apply_and_build(&mut h, u1);
                } else {
                    let u1 = h.touch(1, PointerPhase::Up, a_m, 10);
                    let (_, su1) = apply_and_build(&mut h, u1);
                    check_card_sync(&h, &su1, b_idx, "after A lift keeps B card");
                    assert_eq!(h.session.state().phone.slider, Some(b_tuple));
                    let m2c = h.touch(2, PointerPhase::Move, b_m2, 10);
                    let _ = apply_and_build(&mut h, m2c);
                    let u2 = h.touch(2, PointerPhase::Up, b_m2, 10);
                    let _ = apply_and_build(&mut h, u2);
                }
                assert_eq!(h.session.state().phone.slider, None);
                assert!(phone_card_bookmark(&h).is_none());
            }
        }
    }

    for is_phone in [false, true] {
        let vp = if is_phone { [390.0_f32, 844.0] } else { [1440.0, 900.0] };
        let platform = if is_phone { Platform::Android } else { Platform::Gtk };
        let mut h = ReproHarness::new(platform, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 48.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 0.45 });
        let _ = h.build();
        let (k0, k1) = if is_phone {
            (
                ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap()),
                ReproHarness::center(h.phone_part_rect(PhonePart::Slider(1)).unwrap()),
            )
        } else {
            let (g0, n0) = dock_rail(&h, true);
            let (g1, n1) = dock_rail(&h, false);
            (rail_point(g0, &n0, 48.0), rail_point(g1, &n1, 0.45))
        };

        let d = h.touch(1, PointerPhase::Down, k0, 10);
        let _ = apply_and_build(&mut h, d);
        let u = h.touch(1, PointerPhase::Up, k0, 10);
        let _ = apply_and_build(&mut h, u);

        let d_a = h.touch(1, PointerPhase::Down, k0, 20);
        let _ = apply_and_build(&mut h, d_a);
        let d_b = h.touch(2, PointerPhase::Down, k1, 10);
        let _ = apply_and_build(&mut h, d_b);
        let u_a = h.touch(1, PointerPhase::Up, k0, 10);
        let _ = apply_and_build(&mut h, u_a);
        assert!((h.session.state().brush.diameter - 48.0).abs() < 1e-2, "is_phone={is_phone}: overlapped tap 2 on Size must not reset");
        let u_b = h.touch(2, PointerPhase::Up, k1, 10);
        let _ = apply_and_build(&mut h, u_b);
        assert!((session_strength(&h) - 0.45).abs() < 1e-2, "is_phone={is_phone}: last lift on Strength must not reset");

        let d_b2 = h.touch(2, PointerPhase::Down, k1, 20);
        let _ = apply_and_build(&mut h, d_b2);
        let u_b2 = h.touch(2, PointerPhase::Up, k1, 10);
        let _ = apply_and_build(&mut h, u_b2);
        assert!((session_strength(&h) - 0.45).abs() < 1e-2, "is_phone={is_phone}: tap immediately after overlapped last lift must not reset");

        h.now += 600 * MS;
        let d_m1 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, d_m1);
        h.now += 15 * MS;
        let u_m1 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, u_m1);
        h.now += 20 * MS;
        let d_m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, d_m2);
        let d_t = h.touch(3, PointerPhase::Down, k1, 10);
        let _ = apply_and_build(&mut h, d_t);
        h.now += 15 * MS;
        let u_m2 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, u_m2);
        assert!((h.session.state().brush.diameter - 48.0).abs() < 1e-2, "is_phone={is_phone}: mouse+touch overlap must not reset Size");
        let u_t = h.touch(3, PointerPhase::Up, k1, 10);
        let _ = apply_and_build(&mut h, u_t);
        h.now += 20 * MS;
        let d_m3 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, d_m3);
        h.now += 15 * MS;
        let u_m3 = h.host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, k0, vp, h.now).with_device_ns(h.now));
        let _ = apply_and_build(&mut h, u_m3);
        assert!((h.session.state().brush.diameter - 48.0).abs() < 1e-2, "is_phone={is_phone}: follow-up mouse tap after overlap must not reset Size");
    }

    for is_phone in [false, true] {
        let vp = if is_phone { [844.0_f32, 390.0] } else { [1440.0, 900.0] };
        let platform = if is_phone { Platform::Android } else { Platform::Gtk };
        let card_open = |h: &ReproHarness| {
            if is_phone {
                phone_card_bookmark(h).is_some() || h.host.state.phone.sliders.slider().preview_tile().is_some()
            } else {
                dock_card_control(h).is_some()
            }
        };
        for lift_size_first in [true, false] {
            let mut h = ReproHarness::new(platform, vp, WorkspacePreset::Illustrator);
            h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
            h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
            h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
            let _ = h.build();
            let (sz_t, st_t) = if is_phone {
                let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
                let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
                let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
                let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
                let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
                let sz_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(0)).unwrap())[0];
                let st_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(1)).unwrap())[0];
                ([sz_x, rail_point(sz_g, &sz_n, 160.0)[1]], [st_x, rail_point(st_g, &st_n, 0.2)[1]])
            } else {
                let (sz_g, sz_n) = dock_rail(&h, true);
                let (st_g, st_n) = dock_rail(&h, false);
                (rail_point(sz_g, &sz_n, 160.0), rail_point(st_g, &st_n, 0.2))
            };
            let d1 = h.touch(1, PointerPhase::Down, sz_t, 15);
            let _ = apply_and_build(&mut h, d1);
            assert!(!card_open(&h), "is_phone={is_phone} lift_size_first={lift_size_first}: first bare track Down opens no card");
            let d2 = h.touch(2, PointerPhase::Down, st_t, 15);
            let _ = apply_and_build(&mut h, d2);
            assert!(!card_open(&h), "is_phone={is_phone} lift_size_first={lift_size_first}: second bare track Down opens no card");
            if lift_size_first {
                let u1 = h.touch(1, PointerPhase::Up, sz_t, 15);
                let _ = apply_and_build(&mut h, u1);
                assert!(!card_open(&h), "is_phone={is_phone}: lifting Size leaves bare Strength card closed");
                let u2 = h.touch(2, PointerPhase::Up, st_t, 15);
                let _ = apply_and_build(&mut h, u2);
                assert!(!card_open(&h), "is_phone={is_phone}: last lift leaves card closed");
            } else {
                let u2 = h.touch(2, PointerPhase::Up, st_t, 15);
                let _ = apply_and_build(&mut h, u2);
                assert!(!card_open(&h), "is_phone={is_phone}: lifting Strength leaves bare Size card closed");
                let u1 = h.touch(1, PointerPhase::Up, sz_t, 15);
                let _ = apply_and_build(&mut h, u1);
                assert!(!card_open(&h), "is_phone={is_phone}: last lift leaves card closed");
            }
            assert!(h.session.state().brush.diameter > 80.0, "is_phone={is_phone}: Size moved on bare track tap");
            assert!(session_strength(&h) < 0.5, "is_phone={is_phone}: Strength moved on bare track tap");
        }

        for lift_size_first in [true, false] {
            let mut h = ReproHarness::new(platform, vp, WorkspacePreset::Illustrator);
            h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
            h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
            h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
            let _ = h.build();
            let (sz_k, sz_40, st_t) = if is_phone {
                let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
                let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
                let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
                let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
                let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
                let sz_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
                let st_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(1)).unwrap())[0];
                (sz_k, [sz_k[0], rail_point(sz_g, &sz_n, 40.0)[1]], [st_x, rail_point(st_g, &st_n, 0.2)[1]])
            } else {
                let (sz_g, sz_n) = dock_rail(&h, true);
                let (st_g, st_n) = dock_rail(&h, false);
                (rail_point(sz_g, &sz_n, 8.0), rail_point(sz_g, &sz_n, 40.0), rail_point(st_g, &st_n, 0.2))
            };
            let d1 = h.touch(1, PointerPhase::Down, sz_k, 15);
            let _ = apply_and_build(&mut h, d1);
            let m1 = h.touch(1, PointerPhase::Move, sz_40, 15);
            let _ = apply_and_build(&mut h, m1);
            assert!(card_open(&h), "is_phone={is_phone}: Size drag opens card");
            let d2 = h.touch(2, PointerPhase::Down, st_t, 15);
            let _ = apply_and_build(&mut h, d2);
            if lift_size_first {
                let u1 = h.touch(1, PointerPhase::Up, sz_40, 15);
                let _ = apply_and_build(&mut h, u1);
                assert!(!card_open(&h), "is_phone={is_phone}: Size lift does not open bare Strength card");
                let u2 = h.touch(2, PointerPhase::Up, st_t, 15);
                let _ = apply_and_build(&mut h, u2);
                assert!(!card_open(&h), "is_phone={is_phone}: Strength lift keeps card closed");
            } else {
                let u2 = h.touch(2, PointerPhase::Up, st_t, 15);
                let _ = apply_and_build(&mut h, u2);
                assert!(card_open(&h), "is_phone={is_phone}: Strength lift keeps dragging Size card open");
                let u1 = h.touch(1, PointerPhase::Up, sz_40, 15);
                let _ = apply_and_build(&mut h, u1);
                assert!(!card_open(&h), "is_phone={is_phone}: Size lift closes card");
            }
            assert!((h.session.state().brush.diameter - 40.0).abs() < 3.0);
            assert!(session_strength(&h) < 0.5);
        }
    }
}

#[test]
fn two_brush_rails_survive_refusal_stale_ack_cancel_turn_and_replacement_on_dock_and_phone() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::ToolbarControl;
    use layer_ui_kit::components::brush_slider::BrushSliderGeometry;
    use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;

    let rail_point = |geom: BrushSliderGeometry, num: &layer_ui::NumericControl, v: f32| {
        let fill = resolve_slider_fill_and_text(num, v).0;
        let thumb = geom.thumb_rect_at(fill);
        [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
    };
    let end_ids = |actions: &[UiAction]| -> Vec<layer_ui::ContactId> {
        actions.iter().filter_map(|a| match a {
            UiAction::Control { input: ControlInput::Cancel { id } | ControlInput::Lost { id } | ControlInput::Up { id, .. } } => Some(*id),
            _ => None,
        }).collect()
    };
    let down_id = |actions: &[UiAction]| -> Option<layer_ui::ContactId> {
        actions.iter().find_map(|a| match a {
            UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
            _ => None,
        })
    };
    let mut next_dispatch_seq = 10u64;
    let mut apply_seq = |h: &mut ReproHarness, out: crate::UiEventOutcome, publish_snap: bool| {
        let mut actions = Vec::new();
        let mut admitted = Vec::new();
        let mut last_seq = next_dispatch_seq;
        for op in out.ops {
            if let crate::AppOutputOp::Action(cmd) = op {
                next_dispatch_seq += 1;
                last_seq = next_dispatch_seq;
                h.host.bind_command_dispatch_seq(&cmd, last_seq);
                if let crate::SessionCommand::Ui { action, .. } = cmd {
                    let res = h.session.dispatch(action.clone()).unwrap();
                    admitted.push(res.control_admitted);
                    actions.push(action);
                }
            }
        }
        if publish_snap {
            h.publish();
            let _ = h.build();
        }
        (actions, admitted, last_seq)
    };

    {
        let vp = [390.0_f32, 844.0];
        let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        let _ = h.build();
        let ctx0 = h.session.state().toolbar_context();
        let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
        let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
        let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
        let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
        let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
        let sz_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
        let st_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(1)).unwrap());
        let st_track_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(1)).unwrap())[0];
        let sz_40 = [sz_k[0], rail_point(sz_g, &sz_n, 40.0)[1]];
        let st_40 = [st_track_x, rail_point(st_g, &st_n, 0.4)[1]];
        let sz_60 = [sz_k[0], rail_point(sz_g, &sz_n, 60.0)[1]];

        let d1 = h.touch(1, PointerPhase::Down, sz_k, 10);
        let (a1, _, _) = apply_seq(&mut h, d1, false);
        let cid_sz = down_id(&a1).expect("Size Down");
        let m1 = h.touch(1, PointerPhase::Move, sz_40, 10);
        let _ = apply_seq(&mut h, m1, false);
        let unacked_sz = h.host.state.phone.slider_value(0, 8.0);
        assert!((unacked_sz - 40.0).abs() < 3.0);

        let dup = h.touch(9, PointerPhase::Down, sz_k, 10);
        assert!(dup.ui_actions().next().is_none(), "duplicate Size rejected while unacknowledged");
        assert!((h.host.state.phone.slider_value(0, 8.0) - unacked_sz).abs() < 1e-3);

        let strength_ref = h.snap.controls.resolve_phone_slider(1).unwrap().edit;
        let blocker_cid = layer_ui::ContactId::new(99, std::num::NonZeroU64::new(1).unwrap());
        assert!(h.session.dispatch(ControlInput::down(
            strength_ref,
            blocker_cid,
            h.session.state().phone.turn_generation,
            UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 },
        )).unwrap().control_admitted);

        let d2 = h.touch(2, PointerPhase::Down, st_40, 10);
        let (a2, adm2, seq_b) = apply_seq(&mut h, d2, false);
        assert!(!a2.is_empty() && adm2.iter().all(|&ok| !ok), "second begin refused against older host snapshot: {a2:?}");
        let mut stale_snap = (*crate::tests::snap_from(&mut h.session, None, 200)).clone();
        stale_snap.acked_action_seq = 0;
        stale_snap.controls.active_contacts_seq = seq_b;
        let stale_arc = Arc::new(stale_snap);
        h.snap = stale_arc.clone();
        let update_out = h.host.update_snapshot(stale_arc, h.now + 5 * MS);
        assert!(end_ids(&update_out.into_ui_actions().collect::<Vec<_>>()).is_empty(), "refused press cancellation emits no extra end");
        let _ = h.build();
        assert_eq!(h.host.state.phone.sliders.slider().preview_tile(), Some(0), "card restored to surviving Size after refusal");
        assert!((h.host.state.phone.slider_value(0, 8.0) - unacked_sz).abs() < 1e-3, "unacknowledged Size survives stale ack");
        assert!((h.host.state.phone.slider_value(1, 1.0) - 1.0).abs() < 1e-3, "refused Strength optimistic value cleared");
        assert!(h.touch(2, PointerPhase::Move, st_k, 10).ui_actions().next().is_none(), "late Move of refused press emits nothing");
        assert!(h.touch(2, PointerPhase::Up, st_k, 10).ui_actions().next().is_none(), "late Up of refused press emits nothing");

        assert!(h.session.dispatch(ControlInput::cancel(blocker_cid)).unwrap().control_admitted);
        assert_eq!(h.session.state().phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        h.publish();
        let _ = h.build();

        let d2_ok = h.touch(3, PointerPhase::Down, st_k, 10);
        let (a2_ok, _, _) = apply_seq(&mut h, d2_ok, true);
        let cid_st = down_id(&a2_ok).expect("Strength Down accepted");
        let m2_ok = h.touch(3, PointerPhase::Move, st_40, 10);
        let _ = apply_seq(&mut h, m2_ok, true);
        assert_eq!(h.host.state.phone.sliders.slider().preview_tile(), Some(1));
        assert_eq!(h.session.state().phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));

        h.now += 10 * MS;
        let cancel_st = h.host.dispatch_pointer(
            PointerEvent::touch(3, PointerPhase::Cancel, st_40, vp, h.now)
                .with_device_ns(h.now)
                .with_palm(ctk::PalmTouch::ROLLBACK),
        );
        let (ca, _, _) = apply_seq(&mut h, cancel_st, true);
        assert_eq!(end_ids(&ca), vec![cid_st]);
        assert_eq!(h.host.state.phone.sliders.slider().preview_tile(), Some(0));
        assert_eq!(h.session.state().phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        assert!((h.session.state().tool_settings.iter().find(|s| s.id == "flow").unwrap().value - 1.0).abs() < 1e-2);

        let m1_after = h.touch(1, PointerPhase::Move, sz_60, 10);
        let _ = apply_seq(&mut h, m1_after, true);
        let d2_turn = h.touch(4, PointerPhase::Down, st_k, 10);
        let (a2_turn, _, _) = apply_seq(&mut h, d2_turn, true);
        let cid_st2 = down_id(&a2_turn).expect("second Strength Down");
        let m2_turn = h.touch(4, PointerPhase::Move, st_40, 10);
        let _ = apply_seq(&mut h, m2_turn, true);

        h.session.set_viewport_rotated([844.0, 390.0], [844, 390], 1).unwrap();
        let turn_snap = crate::tests::snap_from(&mut h.session, None, 300);
        h.snap = turn_snap.clone();
        let turn_out = h.host.update_snapshot(turn_snap, h.now + 20 * MS);
        let turn_actions: Vec<_> = turn_out.into_ui_actions().collect();
        let ended = end_ids(&turn_actions);
        assert_eq!(ended.len(), 2, "phone turn ends both accepted presses once: {turn_actions:?}");
        assert!(ended.contains(&cid_sz) && ended.contains(&cid_st2));
        for a in turn_actions {
            assert!(h.session.dispatch(a).unwrap().control_admitted);
        }
        assert_eq!(h.session.state().phone.slider, None);
        assert!(h.touch(1, PointerPhase::Up, sz_60, 10).ui_actions().next().is_none(), "late old Size lift emits nothing after turn");
        assert!(h.touch(4, PointerPhase::Up, st_40, 10).ui_actions().next().is_none(), "late old Strength lift emits nothing after turn");
    }

    {
        let vp = [390.0_f32, 844.0];
        let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        let _ = h.build();
        let sz_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
        let st_k = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(1)).unwrap());
        let d1 = h.touch(1, PointerPhase::Down, sz_k, 10);
        let (a1, _, _) = apply_seq(&mut h, d1, true);
        let cid1 = down_id(&a1).unwrap();
        let d2 = h.touch(2, PointerPhase::Down, st_k, 10);
        let (a2, _, _) = apply_seq(&mut h, d2, true);
        let cid2 = down_id(&a2).unwrap();

        h.session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Menu }).unwrap();
        let rep_snap = crate::tests::snap_from(&mut h.session, None, 400);
        h.snap = rep_snap.clone();
        let rep_out = h.host.update_snapshot(rep_snap, h.now + 20 * MS);
        let rep_actions: Vec<_> = rep_out.into_ui_actions().collect();
        let ended = end_ids(&rep_actions);
        assert_eq!(ended.len(), 2, "replacement ends both presses once: {rep_actions:?}");
        assert!(ended.contains(&cid1) && ended.contains(&cid2));
        for a in rep_actions {
            let _ = h.session.dispatch(a).unwrap();
        }
        assert_eq!(h.session.state().phone.slider, None);
        assert!(h.touch(1, PointerPhase::Up, sz_k, 10).ui_actions().next().is_none());
        assert!(h.touch(2, PointerPhase::Up, st_k, 10).ui_actions().next().is_none());
    }

    {
        let vp = [1440.0_f32, 900.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        let _ = h.build();
        let find_dock = |h: &ReproHarness, want_size: bool| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(r, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id, track_offset, vertical, numeric, .. }))
                    if (want_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                        || (!want_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                {
                    Some((BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), vertical), numeric.clone()))
                }
                _ => None,
            }).unwrap()
        };
        let (sz_g, sz_n) = find_dock(&h, true);
        let (st_g, st_n) = find_dock(&h, false);
        let sz_k = rail_point(sz_g, &sz_n, 8.0);
        let sz_40 = rail_point(sz_g, &sz_n, 40.0);
        let st_40 = rail_point(st_g, &st_n, 0.4);

        let d1 = h.touch(1, PointerPhase::Down, sz_k, 10);
        let _ = apply_seq(&mut h, d1, false);
        let m1 = h.touch(1, PointerPhase::Move, sz_40, 10);
        let _ = apply_seq(&mut h, m1, false);

        let strength_ref = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().edit;
        let blocker_cid = layer_ui::ContactId::new(99, std::num::NonZeroU64::new(2).unwrap());
        assert!(h.session.dispatch(ControlInput::down(
            strength_ref,
            blocker_cid,
            h.session.state().phone.turn_generation,
            UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 },
        )).unwrap().control_admitted);

        let d2 = h.touch(2, PointerPhase::Down, st_40, 10);
        let (a2, adm2, seq_b) = apply_seq(&mut h, d2, false);
        assert!(!a2.is_empty() && adm2.iter().all(|&ok| !ok));
        let mut stale_snap = (*crate::tests::snap_from(&mut h.session, None, 200)).clone();
        stale_snap.acked_action_seq = 0;
        stale_snap.controls.active_contacts_seq = seq_b;
        let stale_arc = Arc::new(stale_snap);
        h.snap = stale_arc.clone();
        let update_out = h.host.update_snapshot(stale_arc, h.now + 5 * MS);
        assert!(end_ids(&update_out.into_ui_actions().collect::<Vec<_>>()).is_empty());
        let _ = h.build();
        let card_ctrl = h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Action { action, .. })) => match unwrap_control_inner(&action) {
                UiAction::ToggleSliderBookmark { control } => Some(*control),
                _ => None,
            },
            _ => None,
        });
        assert_eq!(card_ctrl, Some(ToolbarControl::BrushSizeSlider), "docked card restored to Size after refused Strength begin");
        assert!(h.touch(2, PointerPhase::Up, st_40, 10).ui_actions().next().is_none());
        assert!(h.session.dispatch(ControlInput::cancel(blocker_cid)).unwrap().control_admitted);
        let u1 = h.touch(1, PointerPhase::Up, sz_40, 10);
        let _ = apply_seq(&mut h, u1, true);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 3.0);
        assert!((h.session.state().tool_settings.iter().find(|s| s.id == "flow").unwrap().value - 1.0).abs() < 1e-2);
    }
}

#[test]
fn two_brush_rails_with_pen_on_paper_slop_live_ink_palm_rollback_and_undo_guard() {
    use ctk_runtime::router::PenPhase;
    use layer_core::DefaultBrushPreset;
    use layer_engine::PenPhase as EngPenPhase;
    use layer_ui::ToolbarControl;
    use layer_ui_kit::components::brush_slider::BrushSliderGeometry;
    use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;

    let session_strength = |h: &ReproHarness| h.session.state().tool_settings.iter().find(|s| s.id == "flow").unwrap().value;
    let rail_point = |geom: BrushSliderGeometry, num: &layer_ui::NumericControl, v: f32| {
        let fill = resolve_slider_fill_and_text(num, v).0;
        let thumb = geom.thumb_rect_at(fill);
        [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
    };
    let make_harness = |is_phone: bool| {
        let vp = if is_phone { [390.0_f32, 844.0] } else { [1440.0, 900.0] };
        let platform = if is_phone { Platform::Android } else { Platform::Gtk };
        let mut h = ReproHarness::new(platform, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        let scene = h.build();
        let mut r = crate::tests::TestRouter::new();
        r.set_layout(vp, 1.0);
        r.set_palm(ctk::DrawingHand::Right, false);
        r.sync(scene.scene.hit_regions);
        (h, r, vp)
    };
    let rail_geoms = |h: &ReproHarness, is_phone: bool| {
        if is_phone {
            let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
            let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
            let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
            let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
            let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
            let sz_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(0)).unwrap())[0];
            let st_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(1)).unwrap())[0];
            ((sz_g, sz_n, sz_x), (st_g, st_n, st_x))
        } else {
            let find = |want_size: bool| {
                let layout = h.host.latest_layout();
                layout.hits.iter().find_map(|(r, hit)| match layout.parts.panel(*hit) {
                    Some((_, PanelPart::Slider { id, track_offset, vertical, numeric, .. }))
                        if (want_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                            || (!want_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                    {
                        let g = BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), vertical);
                        Some((g, numeric.clone(), r.x + r.width * 0.5))
                    }
                    _ => None,
                }).unwrap()
            };
            (find(true), find(false))
        }
    };
    let card_is_size = |h: &ReproHarness, is_phone: bool| -> Option<bool> {
        let layout = h.host.latest_layout();
        if is_phone {
            layout.hits.iter().find_map(|(_, hit)| match layout.parts.phone(*hit) {
                Some(PhonePart::SliderBookmark(idx)) => Some(idx == 0),
                _ => None,
            })
        } else {
            layout.hits.iter().find_map(|(_, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::Action { action, .. })) => match unwrap_control_inner(&action) {
                    UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider } => Some(true),
                    UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushStrengthSlider } => Some(false),
                    _ => None,
                },
                _ => None,
            })
        }
    };
    let pen_pos_for = |vp: [f32; 2]| [vp[0] * 0.5, vp[1] * 0.5];
    let tilt = [0.35_f32, 0.0];

    for is_phone in [false, true] {
        let (mut h, mut r, vp) = make_harness(is_phone);
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 450.0 });
        h.dispatch_and_publish(UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        let scene = h.build();
        r.sync(scene.scene.hit_regions);
        let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, is_phone);
        let sz_track_pt = [sz_x, rail_point(sz_g, &sz_n, 100.0)[1]];
        let sz_bm_pt = [sz_x, rail_point(sz_g, &sz_n, 450.0)[1]];
        let st_track_pt = [st_x, rail_point(st_g, &st_n, 0.2)[1]];

        let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 10 * MS);
        for (slot, pt) in [(1, sz_track_pt), (2, sz_bm_pt), (3, st_track_pt)] {
            assert!(r.touch(&mut h.host, slot, PointerPhase::Down, pt, (vp, 1.0), 20 * MS).ops.is_empty(),
                "is_phone={is_phone} slot={slot}: no early snap from begin_contact while pen is on paper");
            assert!(r.touch(&mut h.host, slot, PointerPhase::Move, [pt[0], pt[1] - 3.0], (vp, 1.0), 25 * MS).ops.is_empty());
            assert!(r.touch(&mut h.host, slot, PointerPhase::Up, [pt[0], pt[1] - 3.0], (vp, 1.0), 30 * MS).ops.is_empty(),
                "is_phone={is_phone} slot={slot}: still lift causes no snap, bookmark commit, or reset");
        }
        assert!((h.session.state().brush.diameter - 8.0).abs() < 1e-2);
        assert!((session_strength(&h) - 1.0).abs() < 1e-2);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos_for(vp), tilt, (vp, 1.0), 35 * MS);

        let solo_d = routed_touch(&mut h, &mut r, 4, PointerPhase::Down, sz_track_pt, (vp, 1.0), 50 * MS);
        assert!(!solo_d.is_empty(), "is_phone={is_phone}: solo finger track snap preserved");
        let _ = routed_touch(&mut h, &mut r, 4, PointerPhase::Up, sz_track_pt, (vp, 1.0), 60 * MS);
        assert!((h.session.state().brush.diameter - 100.0).abs() < 16.0, "is_phone={is_phone}: solo track snapped to ~100, got {}", h.session.state().brush.diameter);

        let sz_100_k = [sz_x, rail_point(sz_g, &sz_n, h.session.state().brush.diameter)[1]];
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Down, sz_100_k, (vp, 1.0), 200 * MS);
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Up, sz_100_k, (vp, 1.0), 210 * MS);
        let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 220 * MS);
        assert!(r.touch(&mut h.host, 6, PointerPhase::Down, sz_100_k, (vp, 1.0), 230 * MS).ops.is_empty());
        let sz_40_pt = [sz_x, rail_point(sz_g, &sz_n, 40.0)[1]];
        let _ = routed_touch(&mut h, &mut r, 6, PointerPhase::Move, sz_40_pt, (vp, 1.0), 240 * MS);
        let _ = routed_touch(&mut h, &mut r, 6, PointerPhase::Up, sz_40_pt, (vp, 1.0), 250 * MS);
        let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos_for(vp), tilt, (vp, 1.0), 260 * MS);
        assert!((h.session.state().brush.diameter - 40.0).abs() < 6.0, "is_phone={is_phone}: first drag after quick tap does not reset, got {}", h.session.state().brush.diameter);
    }

    for is_phone in [false, true] {
        for timing in 0u8..3 {
            let (mut h, mut r, vp) = make_harness(is_phone);
            let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, is_phone);
            let sz_k = [sz_x, rail_point(sz_g, &sz_n, 8.0)[1]];
            let st_k = [st_x, rail_point(st_g, &st_n, 1.0)[1]];
            let sz_40 = [sz_x, rail_point(sz_g, &sz_n, 40.0)[1]];
            let st_40 = [st_x, rail_point(st_g, &st_n, 0.4)[1]];
            if timing == 1 {
                let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 5 * MS);
            }
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, sz_k, (vp, 1.0), 10 * MS);
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_40, (vp, 1.0), 15 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, st_k, (vp, 1.0), 20 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_40, (vp, 1.0), 25 * MS);
            if timing == 2 {
                let (_, land) = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 30 * MS);
                assert!(land.ops.is_empty(), "is_phone={is_phone}: pen landing after both drags must not cancel either");
            }
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_40, (vp, 1.0), 35 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, st_40, (vp, 1.0), 40 * MS);
            if timing != 0 {
                let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos_for(vp), tilt, (vp, 1.0), 45 * MS);
            }
            assert!((h.session.state().brush.diameter - 40.0).abs() < 3.0, "is_phone={is_phone} timing={timing}: size {}", h.session.state().brush.diameter);
            assert!((session_strength(&h) - 0.4).abs() < 0.06, "is_phone={is_phone} timing={timing}: strength {}", session_strength(&h));
        }
    }

    for is_phone in [false, true] {
        for swap_fields in [false, true] {
            let (mut h, mut r, vp) = make_harness(is_phone);
            h.session.frame(h.now, h.now).unwrap();
            h.session.engine().recording.lock().unwrap().start("live_rails").unwrap();
            let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, is_phone);
            let sz_k = [sz_x, rail_point(sz_g, &sz_n, 8.0)[1]];
            let st_k = [st_x, rail_point(st_g, &st_n, 1.0)[1]];
            let sz_40 = [sz_x, rail_point(sz_g, &sz_n, 40.0)[1]];
            let st_40 = [st_x, rail_point(st_g, &st_n, 0.4)[1]];
            let sz_60 = [sz_x, rail_point(sz_g, &sz_n, 60.0)[1]];
            let st_70 = [st_x, rail_point(st_g, &st_n, 0.7)[1]];

            let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 10 * MS);
            pen_sample_in(&mut h, 1, EngPenPhase::Down, [100.0, 120.0]);

            let (first_start, first_pt, second_start, second_pt, survive_next) = if !swap_fields {
                (sz_k, sz_40, st_k, st_40, st_70)
            } else {
                (st_k, st_40, sz_k, sz_40, sz_60)
            };

            assert!(r.touch(&mut h.host, 1, PointerPhase::Down, first_start, (vp, 1.0), 15 * MS).ops.is_empty());
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, first_pt, (vp, 1.0), 20 * MS);
            let resolved_first = if !swap_fields { h.session.state().brush.diameter } else { session_strength(&h) };
            pen_sample_in(&mut h, 2, EngPenPhase::Move, [150.0, 120.0]);

            assert!(r.touch(&mut h.host, 2, PointerPhase::Down, second_start, (vp, 1.0), 25 * MS).ops.is_empty());
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, second_pt, (vp, 1.0), 30 * MS);
            let resolved_second = if !swap_fields { session_strength(&h) } else { h.session.state().brush.diameter };
            pen_sample_in(&mut h, 3, EngPenPhase::Move, [200.0, 120.0]);

            let (resolved_sz, resolved_st) = if !swap_fields { (resolved_first, resolved_second) } else { (resolved_second, resolved_first) };
            assert!((resolved_sz - 40.0).abs() < 3.0 && (resolved_st - 0.4).abs() < 0.06);

            h.now += 10 * MS;
            let palm_cancel = PointerEvent::touch(1, PointerPhase::Cancel, first_pt, vp, h.now)
                .with_device_ns(h.now)
                .with_palm(ctk::PalmTouch::ROLLBACK);
            let cancel_out = h.host.dispatch_pointer(palm_cancel);
            let cancel_actions = apply_routed(&mut h, cancel_out);
            assert_eq!(cancel_actions.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 1);
            let _ = h.build();

            assert_eq!(card_is_size(&h, is_phone), Some(swap_fields), "is_phone={is_phone} swap={swap_fields}: card shows surviving rail");
            if is_phone {
                let surv_idx = if swap_fields { 0 } else { 1 };
                let expected_surv = if swap_fields { resolved_sz } else { resolved_st };
                assert!((h.host.state.phone.slider_value(surv_idx, 0.0) - expected_surv).abs() < 1e-2, "surviving phone thumb keeps value");
            }

            pen_sample_in(&mut h, 4, EngPenPhase::Move, [250.0, 120.0]);
            pen_sample_in(&mut h, 5, EngPenPhase::Up, [250.0, 120.0]);
            let _ = r.pen(&mut h.host, PenPhase::Up, pen_pos_for(vp), tilt, (vp, 1.0), 60 * MS);

            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, survive_next, (vp, 1.0), 70 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, survive_next, (vp, 1.0), 80 * MS);
            h.session.frame(h.now + 100 * MS, h.now + 100 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);

            let (contact, inks) = recorded_contact_and_inks(&h.session);
            assert!((contact.brush.diameter - 8.0).abs() < 1e-2 && (contact.brush.flow - 1.0).abs() < 1e-2);
            assert_eq!(inks.len(), 3, "is_phone={is_phone} swap={swap_fields}: expected 3 ink records, got {inks:?}");
            if !swap_fields {
                assert_eq!(inks[0].0, 1);
                assert!((inks[0].1.diameter - resolved_sz).abs() < 1e-2 && (inks[0].1.flow - 1.0).abs() < 1e-2);
                assert_eq!(inks[1].0, 2);
                assert!((inks[1].1.diameter - resolved_sz).abs() < 1e-2 && (inks[1].1.flow - resolved_st).abs() < 1e-2);
                assert_eq!(inks[2].0, 3);
                assert!((inks[2].1.diameter - 8.0).abs() < 1e-2 && (inks[2].1.flow - resolved_st).abs() < 1e-2);
                assert!((session_strength(&h) - 0.7).abs() < 0.06, "further Strength move succeeded");
            } else {
                assert_eq!(inks[0].0, 1);
                assert!((inks[0].1.diameter - 8.0).abs() < 1e-2 && (inks[0].1.flow - resolved_st).abs() < 1e-2);
                assert_eq!(inks[1].0, 2);
                assert!((inks[1].1.diameter - resolved_sz).abs() < 1e-2 && (inks[1].1.flow - resolved_st).abs() < 1e-2);
                assert_eq!(inks[2].0, 3);
                assert!((inks[2].1.diameter - resolved_sz).abs() < 1e-2 && (inks[2].1.flow - 1.0).abs() < 1e-2);
                assert!((h.session.state().brush.diameter - 60.0).abs() < 3.0, "further Size move succeeded");
            }
        }
    }

    for is_phone in [false, true] {
        for blocked in [false, true] {
            let (mut h, mut r, vp) = make_harness(is_phone);
            if is_phone {
                let mut ws = h.session.state().workspace.clone();
                let mut grid_cfg = ws.layout.effective_phone_grid(WorkspacePreset::Illustrator).into_owned();
                let next_id = grid_cfg.tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                if !grid_cfg.tiles.iter().any(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo })) {
                    grid_cfg.tiles.insert(0, layer_ui::PhoneGridTile {
                        id: next_id,
                        kind: layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo }),
                    });
                    ws.layout.phone_grid = Some(grid_cfg);
                    h.dispatch_and_publish(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
                }
            }
            pen_sample_in(&mut h, 1, EngPenPhase::Down, [80.0, 80.0]);
            pen_sample_in(&mut h, 2, EngPenPhase::Up, [120.0, 80.0]);
            h.session.frame(h.now + 20 * MS, h.now + 20 * MS).unwrap();
            h.publish();
            let scene = h.build();
            r.sync(scene.scene.hit_regions);
            let hist_after_prior = h.session.engine().undo_len();
            assert!(hist_after_prior >= 1);

            let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, is_phone);
            let sz_k = [sz_x, rail_point(sz_g, &sz_n, 8.0)[1]];
            let st_k = [st_x, rail_point(st_g, &st_n, 1.0)[1]];
            let sz_40 = [sz_x, rail_point(sz_g, &sz_n, 40.0)[1]];
            let st_40 = [st_x, rail_point(st_g, &st_n, 0.4)[1]];
            let sz_60 = [sz_x, rail_point(sz_g, &sz_n, 60.0)[1]];
            let undo_pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                let parts = &h.host.latest_layout().parts;
                if is_phone {
                    let tile_id = h.snap.phone_bar.as_ref()?.tiles.iter().find_map(|t| match t.kind {
                        layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo }) => Some(t.id),
                        _ => None,
                    })?;
                    matches!(parts.phone(*hit), Some(PhonePart::Tile(id)) if id == tile_id).then_some(*rect)
                } else {
                    let hdr = matches!(parts.header(*hit), Some(crate::header::HeaderPart::Item {
                        item: layer_ui::HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }, ..
                    }));
                    let tile = matches!(parts.panel(*hit), Some((_, PanelPart::ToolbarTile {
                        control: ToolbarControl::Command { command: CommandId::Undo }, ..
                    })));
                    (hdr || tile).then_some(*rect)
                }
            }).expect("Undo button"));

            h.session.engine().recording.lock().unwrap().start("pen_up_first").unwrap();
            if blocked { h.session.renderer_mut().painting_unready = true; }

            let last_setting_val = |actions: &[UiAction]| actions.iter().rev().find_map(|a| {
                let inner = match a { UiAction::Control { input } => input.inner_action()?, other => other };
                match inner {
                    UiAction::ToolSettingContact { value: Some(v), .. } => Some(*v),
                    _ => None,
                }
            }).expect("slider contact value");

            let _ = r.pen(&mut h.host, PenPhase::Down, pen_pos_for(vp), tilt, (vp, 1.0), 10 * MS);
            pen_sample_in(&mut h, 10, EngPenPhase::Down, [100.0, 140.0]);
            assert!(r.touch(&mut h.host, 1, PointerPhase::Down, sz_k, (vp, 1.0), 15 * MS).ops.is_empty());
            let sz40_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_40, (vp, 1.0), 20 * MS);
            let resolved_sz40 = last_setting_val(&sz40_acts);
            assert!((resolved_sz40 - 40.0).abs() < 3.0);
            pen_sample_in(&mut h, 11, EngPenPhase::Move, [160.0, 140.0]);
            assert!(r.touch(&mut h.host, 2, PointerPhase::Down, st_k, (vp, 1.0), 25 * MS).ops.is_empty());
            let st40_acts = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_40, (vp, 1.0), 30 * MS);
            let resolved_st40 = last_setting_val(&st40_acts);
            assert!((resolved_st40 - 0.4).abs() < 0.06);
            pen_sample_in(&mut h, 12, EngPenPhase::Move, [220.0, 140.0]);

            assert!(r.touch(&mut h.host, 3, PointerPhase::Down, undo_pt, (vp, 1.0), 35 * MS).ops.is_empty(),
                "is_phone={is_phone} blocked={blocked}: third finger on Undo suppressed before pen lift");
            assert!(r.touch(&mut h.host, 3, PointerPhase::Up, undo_pt, (vp, 1.0), 40 * MS).ops.is_empty());
            if !blocked {
                assert!((h.session.state().brush.diameter - resolved_sz40).abs() < 1e-2);
                assert!((session_strength(&h) - resolved_st40).abs() < 1e-2);
            }

            pen_sample_in(&mut h, 13, EngPenPhase::Up, [220.0, 140.0]);
            let (_, pu) = r.pen(&mut h.host, PenPhase::Up, pen_pos_for(vp), tilt, (vp, 1.0), 45 * MS);
            assert!(pu.ops.is_empty());

            let sz60_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_60, (vp, 1.0), 50 * MS);
            let resolved_sz60 = last_setting_val(&sz60_acts);
            assert!((resolved_sz60 - 60.0).abs() < 3.0);
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_60, (vp, 1.0), 55 * MS);
            h.now += 10 * MS;
            let cancel_st = h.host.dispatch_pointer(
                PointerEvent::touch(2, PointerPhase::Cancel, st_40, vp, h.now)
                    .with_device_ns(h.now)
                    .with_palm(ctk::PalmTouch::ROLLBACK),
            );
            let _ = apply_routed(&mut h, cancel_st);
            let _ = r.touch(&mut h.host, 2, PointerPhase::Cancel, st_40, (vp, 1.0), 65 * MS);

            h.session.renderer_mut().painting_unready = false;
            h.session.frame(h.now + 80 * MS, h.now + 80 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (_, inks) = recorded_contact_and_inks(&h.session);
            assert_eq!(inks.len(), 2, "is_phone={is_phone} blocked={blocked}: stroke stops at 40 and 0.4: {inks:?}");
            assert!(
                (inks[1].1.diameter - resolved_sz40).abs() < 1e-2 && (inks[1].1.flow - resolved_st40).abs() < 1e-2,
                "is_phone={is_phone} blocked={blocked}: inks={inks:?} expected=({resolved_sz40}, {resolved_st40})",
            );
            assert_eq!(h.session.engine().undo_len(), hist_after_prior + 1, "no pending Undo ran");

            h.session.engine().recording.lock().unwrap().saved();
            h.session.engine().recording.lock().unwrap().start("next_stroke").unwrap();
            pen_sample_in(&mut h, 20, EngPenPhase::Down, [100.0, 220.0]);
            pen_sample_in(&mut h, 21, EngPenPhase::Up, [160.0, 220.0]);
            h.session.frame(h.now + 100 * MS, h.now + 100 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (next_contact, _) = recorded_contact_and_inks(&h.session);
            assert!((next_contact.brush.diameter - resolved_sz60).abs() < 1e-2 && (next_contact.brush.flow - 1.0).abs() < 1e-2,
                "is_phone={is_phone} blocked={blocked}: next Down takes final pair ({resolved_sz60}, 1.0), got {:?}", next_contact.brush);

            h.publish();
            let scene2 = h.build();
            r.sync(scene2.scene.hit_regions);
            let undo_before = h.session.engine().undo_len();
            let _ = routed_touch(&mut h, &mut r, 4, PointerPhase::Down, undo_pt, (vp, 1.0), 120 * MS);
            let _ = routed_touch(&mut h, &mut r, 4, PointerPhase::Up, undo_pt, (vp, 1.0), 130 * MS);
            assert_eq!(h.session.engine().undo_len(), undo_before - 1, "is_phone={is_phone} blocked={blocked}: one ordinary document Undo runs after controls end");
        }
    }
}

#[test]
fn held_size_and_color_wheel_change_together_in_paint_workspace_with_and_without_pen() {
    use ctk_runtime::router::{PenPhase, RouterAction};
    use layer_ui::ColorAction;
    use layer_ui_kit::components::brush_slider::BrushSliderGeometry;
    use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;

    let vp = [1440.0, 900.0];
    let tilt = [0.35, 0.0];
    let find_dock_size = |h: &ReproHarness| {
        h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), numeric, vertical, track_offset, .. })) =>
                Some((BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), vertical), numeric.clone())),
            _ => None,
        }).expect("docked Size rail")
    };
    let rail_pt = |geom: BrushSliderGeometry, num: &layer_ui::NumericControl, v: f32| {
        let thumb = geom.thumb_rect_at(resolve_slider_fill_and_text(num, v).0);
        [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
    };
    let preview_card = |h: &ReproHarness| {
        h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Local { key })) if key == crate::panels::toolbar::BRUSH_PREVIEW_KEY => Some(*r),
            _ => None,
        })
    };

    for with_pen in [false, true] {
        for size_first in [true, false] {
            let (mut h, mut r) = router_gpen_harness(ctk::DrawingHand::Right, vp, 1.0, 45.0, 1.0);
            h.dispatch_and_publish(UiAction::Color { action: ColorAction::SetSlot {
                slot: layer_ui::ColorSlot::Foreground,
                color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.2, 0.2, 1.0]).unwrap(),
            } });
            let built = h.build();
            r.sync(built.scene.hit_regions);

            let (sz_g, sz_n) = find_dock_size(&h);
            let wheel = color_panel_wheel_rect(&h);
            let wc = ReproHarness::center(wheel);
            let ring_r = wheel.width * 0.44;
            let w_start = [wc[0] + ring_r, wc[1]];
            let w_mid = [wc[0], wc[1] + ring_r];
            let w_end = [wc[0] - ring_r, wc[1]];
            let s_start = rail_pt(sz_g, &sz_n, 45.0);
            let s_mid = rail_pt(sz_g, &sz_n, 70.0);
            let s_end = rail_pt(sz_g, &sz_n, 110.0);
            let color_before = h.session.state().colors.foreground;
            let size_before = h.session.state().brush.diameter;

            let mut t = 10 * MS;
            let mut seq = 1u64;
            let sync_build = |h: &mut ReproHarness, r: &mut crate::tests::TestRouter| {
                let built = h.build();
                r.sync(built.scene.hit_regions);
            };

            if with_pen {
                h.session.frame(h.now, h.now).unwrap();
                h.session.engine().recording.lock().unwrap().start("run").unwrap();
                let (acts, _) = r.pen(&mut h.host, PenPhase::Down, [720.0, 450.0], tilt, (vp, 1.0), t);
                assert!(acts.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
                pen_sample_in(&mut h, seq, layer_engine::PenPhase::Down, [400.0, 400.0]);
                seq += 1;
                t += 16 * MS;
                let _ = r.pen(&mut h.host, PenPhase::Move, [740.0, 450.0], tilt, (vp, 1.0), t);
                pen_sample_in(&mut h, seq, layer_engine::PenPhase::Move, [420.0, 400.0]);
                seq += 1;
                sync_build(&mut h, &mut r);
            }

            if size_first {
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, s_start, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, s_mid, (vp, 1.0), t);
                sync_build(&mut h, &mut r);
                let card = preview_card(&h).expect("held Size preview card");
                assert!(card.intersect(wheel).is_empty(),
                    "with_pen={with_pen} size_first=true: preview card {card:?} must not cover color wheel {wheel:?}");

                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, w_start, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, w_mid, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, s_end, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, w_end, (vp, 1.0), t);
                sync_build(&mut h, &mut r);
            } else {
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, w_start, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, w_mid, (vp, 1.0), t);
                sync_build(&mut h, &mut r);

                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, s_start, (vp, 1.0), t);
                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, s_end, (vp, 1.0), t);
                sync_build(&mut h, &mut r);
                let card = preview_card(&h).expect("held Size preview card");
                assert!(card.intersect(wheel).is_empty(),
                    "with_pen={with_pen} size_first=false: preview card {card:?} must not cover color wheel {wheel:?}");

                t += 16 * MS;
                let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, w_end, (vp, 1.0), t);
                sync_build(&mut h, &mut r);
            }

            if with_pen {
                t += 16 * MS;
                let _ = r.pen(&mut h.host, PenPhase::Move, [780.0, 450.0], tilt, (vp, 1.0), t);
                pen_sample_in(&mut h, seq, layer_engine::PenPhase::Move, [460.0, 400.0]);
                seq += 1;
            }

            t += 16 * MS;
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, s_end, (vp, 1.0), t);
            t += 16 * MS;
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, w_end, (vp, 1.0), t);
            if with_pen {
                t += 16 * MS;
                let _ = r.pen(&mut h.host, PenPhase::Up, [780.0, 450.0], tilt, (vp, 1.0), t);
                pen_sample_in(&mut h, seq, layer_engine::PenPhase::Up, [460.0, 400.0]);
            }
            h.publish();

            let size_after = h.session.state().brush.diameter;
            let color_after = h.session.state().colors.foreground;
            assert!(size_after > size_before + 30.0,
                "with_pen={with_pen} size_first={size_first}: Size must change ({size_before} -> {size_after})");
            assert_ne!(color_after, color_before,
                "with_pen={with_pen} size_first={size_first}: foreground color must change ({color_before:?} -> {color_after:?})");
            if with_pen {
                h.session.frame(h.now + 50 * MS, h.now + 50 * MS).unwrap();
                h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
                let (_, inks) = recorded_contact_and_inks(&h.session);
                assert!(!inks.is_empty(), "with_pen=true size_first={size_first}: live stroke must record ink updates");
            }
        }
    }
}

#[test]
fn pen_and_finger_pair_on_separate_controls_across_dock_phone_palm_zone_and_paper() {
    use ctk_runtime::router::{PenPhase, RouterAction};
    use layer_engine::PenPhase as EngPenPhase;
    use layer_ui::ToolbarControl;
    use layer_ui_kit::components::brush_slider::BrushSliderGeometry;
    use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;

    let session_strength = |h: &ReproHarness| h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value;

    let rail_pt = |geom: BrushSliderGeometry, num: &layer_ui::NumericControl, v: f32| {
        let thumb = geom.thumb_rect_at(resolve_slider_fill_and_text(num, v).0);
        [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
    };
    let make_harness = |is_phone: bool, hand: ctk::DrawingHand| {
        let (platform, vp) = if is_phone { (Platform::Android, [390.0, 844.0]) } else { (Platform::Gtk, [1440.0, 900.0]) };
        let mut h = ReproHarness::new(platform, vp, WorkspacePreset::Illustrator);
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        if is_phone {
            let mut ws = h.session.state().workspace.clone();
            let mut grid_cfg = ws.layout.effective_phone_grid(WorkspacePreset::Illustrator).into_owned();
            if !grid_cfg.tiles.iter().any(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo })) {
                let next_id = grid_cfg.tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                grid_cfg.tiles.insert(0, layer_ui::PhoneGridTile {
                    id: next_id,
                    kind: layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo }),
                });
                ws.layout.phone_grid = Some(grid_cfg);
                h.dispatch_and_publish(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
            }
        }
        let scene = h.build();
        let mut r = crate::tests::TestRouter::new();
        r.set_layout(vp, 1.0);
        r.set_palm(hand, false);
        r.sync(scene.scene.hit_regions);
        (h, r, vp)
    };
    let rail_geoms = |h: &ReproHarness, is_phone: bool| {
        if is_phone {
            let phone = h.host.latest_layout().resolved.as_ref().unwrap().phone.clone().unwrap();
            let sz_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 0));
            let st_g = layer_ui_kit::components::header::phone::phone_slider_geometry_in(&phone, layer_ui_kit::components::header::phone::phone_slider_open_rect(&phone, 1));
            let sz_n = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
            let st_n = h.snap.controls.resolve_phone_slider(1).unwrap().field.numeric.clone();
            let sz_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(0)).unwrap())[0];
            let st_x = ReproHarness::center(h.phone_part_rect(PhonePart::SliderTrack(1)).unwrap())[0];
            ((sz_g, sz_n, sz_x), (st_g, st_n, st_x))
        } else {
            let find = |want_size: bool| {
                let layout = h.host.latest_layout();
                layout.hits.iter().find_map(|(r, hit)| match layout.parts.panel(*hit) {
                    Some((_, PanelPart::Slider { id, track_offset, vertical, numeric, .. }))
                        if (want_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                            || (!want_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                    {
                        let g = BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), vertical);
                        Some((g, numeric.clone(), r.x + r.width * 0.5))
                    }
                    _ => None,
                }).unwrap()
            };
            (find(true), find(false))
        }
    };
    let find_undo_pt = |h: &ReproHarness| {
        let parts = &h.host.latest_layout().parts;
        ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            let hdr = matches!(parts.header(*hit), Some(crate::header::HeaderPart::Item {
                item: layer_ui::HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }, ..
            }));
            let tile = matches!(parts.panel(*hit), Some((_, PanelPart::ToolbarTile {
                control: ToolbarControl::Command { command: CommandId::Undo }, ..
            })));
            (hdr || tile).then_some(*rect)
        }).expect("Undo button"))
    };
    let send_pen = |h: &mut ReproHarness, r: &mut crate::tests::TestRouter, phase: PenPhase, pos: [f32; 2], tilt: [f32; 2], vp: [f32; 2], t: u64| {
        let (acts, out) = r.pen(&mut h.host, phase, pos, tilt, (vp, 1.0), t);
        let applied = apply_routed(h, out);
        (acts, applied)
    };
    let no_paper = |acts: &[RouterAction]| !acts.iter().any(|a| matches!(a, RouterAction::ContentContact { .. }));
    let tilt_right = [0.35_f32, 0.0];
    let tilt_left = [-0.35_f32, 0.0];

    for is_phone in [false, true] {
        let (sz_init, st_init, st_end) = if is_phone { (300.0_f32, 0.15_f32, 0.65_f32) } else { (8.0_f32, 1.0_f32, 0.35_f32) };
        for swap in [false, true] {
            for pen_first in [true, false] {
                for pen_lifts_first in [true, false] {
                    let (mut h, mut r, vp) = make_harness(is_phone, ctk::DrawingHand::Right);
                    h.dispatch_and_publish(UiAction::SetBrushSize { value: sz_init });
                    h.dispatch_and_publish(UiAction::SetBrushStrength { value: st_init });
                    let scene = h.build();
                    r.sync(scene.scene.hit_regions);
                    let undo_before = h.session.engine().undo_len();
                    let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, is_phone);
                    let sz_a = [sz_x, rail_pt(sz_g, &sz_n, sz_init)[1]];
                    let sz_b = [sz_x, rail_pt(sz_g, &sz_n, 44.0)[1]];
                    let st_a = [st_x, rail_pt(st_g, &st_n, st_init)[1]];
                    let st_b = [st_x, rail_pt(st_g, &st_n, st_end)[1]];
                    let ((pen_a, pen_b), (touch_a, touch_b)) = if !swap { ((sz_a, sz_b), (st_a, st_b)) } else { ((st_a, st_b), (sz_a, sz_b)) };

                    if pen_first {
                        let (a1, _) = send_pen(&mut h, &mut r, PenPhase::Down, pen_a, tilt_right, vp, 10 * MS);
                        assert!(no_paper(&a1));
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, touch_a, (vp, 1.0), 20 * MS);
                    } else {
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, touch_a, (vp, 1.0), 10 * MS);
                        let (a1, _) = send_pen(&mut h, &mut r, PenPhase::Down, pen_a, tilt_right, vp, 20 * MS);
                        assert!(no_paper(&a1));
                    }
                    let (am, _) = send_pen(&mut h, &mut r, PenPhase::Move, pen_b, tilt_right, vp, 30 * MS);
                    assert!(no_paper(&am));
                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, touch_b, (vp, 1.0), 40 * MS);
                    if pen_lifts_first {
                        let (au, _) = send_pen(&mut h, &mut r, PenPhase::Up, pen_b, tilt_right, vp, 50 * MS);
                        assert!(no_paper(&au));
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, touch_b, (vp, 1.0), 60 * MS);
                    } else {
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, touch_b, (vp, 1.0), 50 * MS);
                        let (au, _) = send_pen(&mut h, &mut r, PenPhase::Up, pen_b, tilt_right, vp, 60 * MS);
                        assert!(no_paper(&au));
                    }
                    assert_eq!(h.session.engine().undo_len(), undo_before, "is_phone={is_phone} swap={swap} pf={pen_first} plf={pen_lifts_first}: no paper stroke");
                    assert!((h.session.state().brush.diameter - 44.0).abs() < 4.0, "is_phone={is_phone} swap={swap} pf={pen_first} plf={pen_lifts_first}: size {}", h.session.state().brush.diameter);
                    assert!((session_strength(&h) - st_end).abs() < 0.08, "is_phone={is_phone} swap={swap} pf={pen_first} plf={pen_lifts_first}: strength {}", session_strength(&h));
                }
            }
        }
    }

    {
        let (mut h, mut r, vp) = make_harness(false, ctk::DrawingHand::Right);
        let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, false);
        let sz_a = [sz_x, rail_pt(sz_g, &sz_n, 8.0)[1]];
        let sz_b = [sz_x, rail_pt(sz_g, &sz_n, 48.0)[1]];
        let sz_c = [sz_x, rail_pt(sz_g, &sz_n, 100.0)[1]];
        let _ = send_pen(&mut h, &mut r, PenPhase::Down, sz_a, tilt_right, vp, 10 * MS);
        let _ = send_pen(&mut h, &mut r, PenPhase::Move, sz_b, tilt_right, vp, 20 * MS);
        let dup = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, sz_c, (vp, 1.0), 30 * MS);
        assert!(dup.iter().all(|a| !matches!(a, UiAction::Control { input: ControlInput::Down { .. } }) || !h.session.state().brush.diameter.eq(&100.0)));
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_c, (vp, 1.0), 40 * MS);
        let _ = send_pen(&mut h, &mut r, PenPhase::Up, sz_b, tilt_right, vp, 50 * MS);
        assert!((h.session.state().brush.diameter - 48.0).abs() < 4.0, "same-field finger refused while pen keeps Size 48: {}", h.session.state().brush.diameter);

        let st_a = [st_x, rail_pt(st_g, &st_n, 1.0)[1]];
        let st_b = [st_x, rail_pt(st_g, &st_n, 0.3)[1]];
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, st_a, (vp, 1.0), 100 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_b, (vp, 1.0), 110 * MS);
        assert!((session_strength(&h) - 0.3).abs() < 0.08);
        let undo_pt = find_undo_pt(&h);
        let _ = send_pen(&mut h, &mut r, PenPhase::Down, undo_pt, tilt_right, vp, 120 * MS);
        let _ = send_pen(&mut h, &mut r, PenPhase::Up, undo_pt, tilt_right, vp, 130 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_a, (vp, 1.0), 140 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, st_a, (vp, 1.0), 150 * MS);
        assert!((session_strength(&h) - 0.3).abs() < 0.08, "unmarked Undo button does not pair; moved finger cancelled keeping its moved value and late tails stay suppressed");
    }

    {
        let (mut h, mut r, vp) = make_harness(false, ctk::DrawingHand::Left);
        let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, false);
        let st_a = [st_x, rail_pt(st_g, &st_n, 1.0)[1]];
        let st_b = [st_x, rail_pt(st_g, &st_n, 0.3)[1]];
        let sz_a = [sz_x, rail_pt(sz_g, &sz_n, 8.0)[1]];
        let sz_b = [sz_x, rail_pt(sz_g, &sz_n, 44.0)[1]];
        let wheel_pt = {
            let wr = color_panel_wheel_rect(&h);
            let wc = ReproHarness::center(wr);
            [wc[0] + wr.width * 0.44, wc[1]]
        };
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, st_a, (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, st_b, (vp, 1.0), 20 * MS);
        assert!((session_strength(&h) - 0.3).abs() < 0.08);
        let (_, land_acts) = send_pen(&mut h, &mut r, PenPhase::Down, [st_b[0] + 60.0, st_b[1] - 40.0], tilt_left, vp, 30 * MS);
        assert!(land_acts.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count() == 1, "in-zone pen landing rolls back moved finger once");
        assert!((session_strength(&h) - 1.0).abs() < 1e-2, "rolled-back Strength returns to 1.0");
        let _ = send_pen(&mut h, &mut r, PenPhase::Up, [st_b[0] + 60.0, st_b[1] - 40.0], tilt_left, vp, 40 * MS);
        let late_up = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, st_b, (vp, 1.0), 50 * MS);
        assert!(late_up.is_empty(), "no tap on late lift of rolled-back finger");
        assert!((session_strength(&h) - 1.0).abs() < 1e-2);

        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, sz_a, (vp, 1.0), 100 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, sz_b, (vp, 1.0), 110 * MS);
        let _ = routed_touch(&mut h, &mut r, 3, PointerPhase::Down, st_a, (vp, 1.0), 115 * MS);
        let _ = routed_touch(&mut h, &mut r, 3, PointerPhase::Move, st_b, (vp, 1.0), 120 * MS);
        let (_, both_land) = send_pen(&mut h, &mut r, PenPhase::Down, [sz_b[0] + 60.0, (sz_b[1] + st_b[1]) * 0.5 - 40.0], tilt_left, vp, 130 * MS);
        assert_eq!(both_land.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 2, "both moved in-zone fingers roll back");
        assert!((h.session.state().brush.diameter - 8.0).abs() < 1e-2 && (session_strength(&h) - 1.0).abs() < 1e-2);
        let _ = send_pen(&mut h, &mut r, PenPhase::Up, [sz_b[0] + 60.0, (sz_b[1] + st_b[1]) * 0.5 - 40.0], tilt_left, vp, 140 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, sz_b, (vp, 1.0), 145 * MS);
        let _ = routed_touch(&mut h, &mut r, 3, PointerPhase::Up, st_b, (vp, 1.0), 150 * MS);

        h.dispatch_and_publish(UiAction::Color { action: layer_ui::ColorAction::SetSlot {
            slot: layer_ui::ColorSlot::Foreground,
            color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.2, 0.2, 1.0]).unwrap(),
        } });
        let scene = h.build();
        r.sync(scene.scene.hit_regions);
        let color_before = h.session.state().colors.foreground;
        let wr = color_panel_wheel_rect(&h);
        let wc = ReproHarness::center(wr);
        let wheel_mid = [wc[0], wc[1] + wr.width * 0.44];
        let wheel_end = [wc[0] - wr.width * 0.44, wc[1]];
        let _ = routed_touch(&mut h, &mut r, 4, PointerPhase::Down, st_a, (vp, 1.0), 200 * MS);
        let _ = routed_touch(&mut h, &mut r, 4, PointerPhase::Move, st_b, (vp, 1.0), 210 * MS);
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Down, wheel_pt, (vp, 1.0), 212 * MS);
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Move, wheel_mid, (vp, 1.0), 216 * MS);
        let (_, one_land) = send_pen(&mut h, &mut r, PenPhase::Down, [st_b[0] + 60.0, st_b[1] - 40.0], tilt_left, vp, 220 * MS);
        assert_eq!(one_land.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })).count(), 1, "only in-zone finger rolls back");
        assert!((session_strength(&h) - 1.0).abs() < 1e-2);
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Move, wheel_end, (vp, 1.0), 230 * MS);
        let _ = routed_touch(&mut h, &mut r, 5, PointerPhase::Up, wheel_end, (vp, 1.0), 240 * MS);
        let _ = send_pen(&mut h, &mut r, PenPhase::Up, [st_b[0] + 60.0, st_b[1] - 40.0], tilt_left, vp, 250 * MS);
        assert_ne!(h.session.state().colors.foreground, color_before, "outside adjustment survives and commits");
    }

    for pen_lifts_first in [false, true] {
        let (mut h, mut r, vp) = make_harness(false, ctk::DrawingHand::Right);
        h.session.frame(h.now, h.now).unwrap();
        pen_sample_in(&mut h, 1, EngPenPhase::Down, [80.0, 80.0]);
        pen_sample_in(&mut h, 2, EngPenPhase::Up, [120.0, 80.0]);
        h.session.frame(h.now + 16 * MS, h.now + 16 * MS).unwrap();
        let undo_after_prior = h.session.engine().undo_len();

        let ((sz_g, sz_n, sz_x), (st_g, st_n, st_x)) = rail_geoms(&h, false);
        let sz_a = [sz_x, rail_pt(sz_g, &sz_n, 8.0)[1]];
        let sz_40 = [sz_x, rail_pt(sz_g, &sz_n, 40.0)[1]];
        let sz_60 = [sz_x, rail_pt(sz_g, &sz_n, 60.0)[1]];
        let st_a = [st_x, rail_pt(st_g, &st_n, 1.0)[1]];
        let st_40 = [st_x, rail_pt(st_g, &st_n, 0.4)[1]];
        let st_70 = [st_x, rail_pt(st_g, &st_n, 0.7)[1]];
        let undo_pt = find_undo_pt(&h);
        let paper = [vp[0] * 0.5, vp[1] * 0.5];

        h.session.engine().recording.lock().unwrap().saved();
        h.session.engine().recording.lock().unwrap().start("paper_3g1_recheck").unwrap();
        let _ = r.pen(&mut h.host, PenPhase::Down, paper, tilt_right, (vp, 1.0), 10 * MS);
        pen_sample_in(&mut h, 10, EngPenPhase::Down, [100.0, 160.0]);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, sz_a, (vp, 1.0), 15 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_40, (vp, 1.0), 20 * MS);
        let s_val = h.session.state().brush.diameter;
        pen_sample_in(&mut h, 11, EngPenPhase::Move, [150.0, 160.0]);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, st_a, (vp, 1.0), 25 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_40, (vp, 1.0), 30 * MS);
        let f_val = session_strength(&h);
        pen_sample_in(&mut h, 12, EngPenPhase::Move, [200.0, 160.0]);

        let _ = routed_touch(&mut h, &mut r, 3, PointerPhase::Down, undo_pt, (vp, 1.0), 32 * MS);
        let _ = routed_touch(&mut h, &mut r, 3, PointerPhase::Up, undo_pt, (vp, 1.0), 34 * MS);
        assert_eq!(h.session.engine().undo_len(), undo_after_prior, "third-finger Undo refused while controls held");

        if !pen_lifts_first {
            h.now += 10 * MS;
            let cancel_out = h.host.dispatch_pointer(
                PointerEvent::touch(1, PointerPhase::Cancel, sz_40, vp, h.now).with_device_ns(h.now).with_palm(ctk::PalmTouch::ROLLBACK),
            );
            let _ = apply_routed(&mut h, cancel_out);
            pen_sample_in(&mut h, 13, EngPenPhase::Move, [250.0, 160.0]);
            pen_sample_in(&mut h, 14, EngPenPhase::Up, [250.0, 160.0]);
            let _ = r.pen(&mut h.host, PenPhase::Up, paper, tilt_right, (vp, 1.0), 60 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, st_40, (vp, 1.0), 70 * MS);
            h.session.frame(h.now + 100 * MS, h.now + 100 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (contact, inks) = recorded_contact_and_inks(&h.session);
            assert!((contact.brush.diameter - 8.0).abs() < 1e-2 && (contact.brush.flow - 1.0).abs() < 1e-2);
            assert_eq!(inks.len(), 3);
            assert_eq!(inks[0].0, 1);
            assert!((inks[0].1.diameter - s_val).abs() < 1e-2 && (inks[0].1.flow - 1.0).abs() < 1e-2);
            assert_eq!(inks[1].0, 2);
            assert!((inks[1].1.diameter - s_val).abs() < 1e-2 && (inks[1].1.flow - f_val).abs() < 1e-2);
            assert_eq!(inks[2].0, 3);
            assert!((inks[2].1.diameter - 8.0).abs() < 1e-2 && (inks[2].1.flow - f_val).abs() < 1e-2);
        } else {
            pen_sample_in(&mut h, 13, EngPenPhase::Up, [220.0, 160.0]);
            let _ = r.pen(&mut h.host, PenPhase::Up, paper, tilt_right, (vp, 1.0), 50 * MS);
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_60, (vp, 1.0), 60 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_70, (vp, 1.0), 65 * MS);
            let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_60, (vp, 1.0), 70 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, st_70, (vp, 1.0), 75 * MS);
            h.session.frame(h.now + 100 * MS, h.now + 100 * MS).unwrap();
            h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            let (_, inks) = recorded_contact_and_inks(&h.session);
            assert_eq!(inks.len(), 2, "post-lift slider tails must not change finished stroke: {inks:?}");
            assert!((inks[1].1.diameter - s_val).abs() < 1e-2 && (inks[1].1.flow - f_val).abs() < 1e-2);
        }
    }
}

fn routed_tool_settings_harness() -> (ReproHarness, crate::tests::TestRouter) {
    let mut h = scrolling_illustrator_harness();
    let mut r = crate::tests::TestRouter::new();
    r.set_layout(h.viewport, 1.0);
    r.set_palm(ctk::DrawingHand::Right, false);
    r.sync(h.build().scene.hit_regions);
    (h, r)
}

fn routed_pen(h: &mut ReproHarness, r: &mut crate::tests::TestRouter, phase: ctk_runtime::router::PenPhase, pos: [f32; 2], now_ns: u64) {
    const POLICY_RIGHT_HAND_TILT: f32 = 0.35;
    let (_, out) = r.pen(&mut h.host, phase, pos, [POLICY_RIGHT_HAND_TILT, 0.0], (h.viewport, 1.0), now_ns);
    apply_routed(h, out);
}

#[test]
fn pen_and_finger_on_one_tool_setting_keep_the_value_the_pen_set() {
    use ctk_runtime::router::PenPhase;

    for finger_slides_after_pen in [false, true] {
        let (mut h, mut r) = routed_tool_settings_harness();
        let at = (h.viewport, 1.0);
        let (_, track, numeric) = find_tool_panel_slider(&h, "size");
        let finger = slider_point_for(track, &numeric, 8.0);
        let [pen_start, pen_end] = [60.0, 120.0].map(|size| slider_point_for(track, &numeric, size));
        routed_touch(&mut h, &mut r, 1, PointerPhase::Down, finger, at, 10 * MS);
        routed_pen(&mut h, &mut r, PenPhase::Down, pen_start, 20 * MS);
        routed_pen(&mut h, &mut r, PenPhase::Move, pen_end, 30 * MS);
        routed_pen(&mut h, &mut r, PenPhase::Up, pen_end, 40 * MS);
        let set_by_pen = h.session.state().brush.diameter;
        assert!((set_by_pen - 120.0).abs() < 8.0, "pen drags Size to 120: {set_by_pen}");
        let lift = if finger_slides_after_pen { [finger[0] + 30.0, finger[1]] } else { finger };
        if finger_slides_after_pen {
            routed_touch(&mut h, &mut r, 1, PointerPhase::Move, lift, at, 50 * MS);
        }
        routed_touch(&mut h, &mut r, 1, PointerPhase::Up, lift, at, 60 * MS);
        assert_eq!(h.session.state().brush.diameter, set_by_pen,
            "finger_slides_after_pen={finger_slides_after_pen}: lifting the finger keeps the pen's Size");
    }
}

#[test]
fn pen_and_finger_scroll_stops_when_the_pen_takes_a_tool_setting() {
    use ctk_runtime::router::PenPhase;

    let (mut h, mut r) = routed_tool_settings_harness();
    let at = (h.viewport, 1.0);
    let key = tool_settings_scroll_key(&h);
    let (_, size_track, size) = find_tool_panel_slider(&h, "size");
    let finger = slider_point_for(size_track, &size, 8.0);
    routed_touch(&mut h, &mut r, 1, PointerPhase::Down, finger, at, 10 * MS);
    routed_touch(&mut h, &mut r, 1, PointerPhase::Move, [finger[0], finger[1] - 12.0], at, 20 * MS);
    r.sync(h.build().scene.hit_regions);
    let scrolled = h.host.scroll_offset(key);
    assert!((scrolled - 12.0).abs() < 1.5, "finger scrolls Tool Settings by 12: {scrolled}");

    let (_, flow_track, flow) = find_tool_panel_slider(&h, "flow");
    let [pen_start, pen_end] = [0.6, 0.9].map(|value| slider_point_for(flow_track, &flow, value));
    routed_pen(&mut h, &mut r, PenPhase::Down, pen_start, 30 * MS);
    routed_touch(&mut h, &mut r, 1, PointerPhase::Move, [finger[0], finger[1] - 40.0], at, 40 * MS);
    assert!((h.host.scroll_offset(key) - scrolled).abs() < 0.5,
        "the list stays at {scrolled} under the pen, got {}", h.host.scroll_offset(key));
    routed_pen(&mut h, &mut r, PenPhase::Move, pen_end, 50 * MS);
    let lifted = r.touch(&mut h.host, 1, PointerPhase::Up, [finger[0], finger[1] - 60.0], at, 60 * MS);
    assert!(!lifted.ops.iter().any(|op| matches!(op, crate::AppOutputOp::Effect(ctk::Effect::StartFling(_)))), "lifting the finger starts no fling");
    assert!((h.host.scroll_offset(key) - scrolled).abs() < 0.5);
    let flow_value = h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value;
    assert!((flow_value - 0.9).abs() < 0.08, "pen drags Strength to 0.9: {flow_value}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingContact { Pen, Finger }

impl SettingContact {
    fn send(self, h: &mut ReproHarness, r: &mut crate::tests::TestRouter, phase: PointerPhase, pos: [f32; 2], now_ns: u64) {
        use ctk_runtime::router::PenPhase;
        h.now = now_ns;
        match (self, phase) {
            (Self::Finger, _) => { let at = (h.viewport, 1.0); routed_touch(h, r, 1, phase, pos, at, now_ns); }
            (Self::Pen, PointerPhase::Down) => routed_pen(h, r, PenPhase::Down, pos, now_ns),
            (Self::Pen, PointerPhase::Move) => routed_pen(h, r, PenPhase::Move, pos, now_ns),
            (Self::Pen, _) => routed_pen(h, r, PenPhase::Up, pos, now_ns),
        }
        r.sync(h.build().scene.hit_regions);
    }
}

#[test]
fn a_tool_setting_held_before_it_moves_takes_the_drag_alone_and_beside_another_setting() {
    use SettingContact::{Finger, Pen};

    const REST: u64 = 50;
    let setting = |h: &ReproHarness, id: &'static str, value: f64| {
        let (_, track, numeric) = find_tool_panel_slider(h, id);
        slider_point_for(track, &numeric, value)
    };
    let value = |h: &ReproHarness, id: &str| f64::from(h.snap.tool_setting(id).unwrap().value);
    let near = |id: &str, a: f64, b: f64| (a - b).abs() < if id == "size" { 8.0 } else { 0.08 };
    let travel = |id: &str| if id == "size" { [20.0, 160.0, 60.0] } else { [0.3, 0.8, 0.55] };

    for (held, other) in [("flow", "size"), ("size", "flow")] {
        for holder in [Pen, Finger] {
            for (beside, holder_lifts_first) in [(false, true), (true, true), (true, false)] {
                let case = format!("{holder:?} rests on {held}, beside {other}: {beside}, lifts first: {holder_lifts_first}");
                let mover = if holder == Pen { Finger } else { Pen };
                let (mut h, mut r) = routed_tool_settings_harness();
                let t0 = h.now + MS;
                let at = |ms: u64| t0 + ms * MS;
                let [from, to, _] = travel(held).map(|v| setting(&h, held, v));
                let [other_from, other_to, other_end] = travel(other).map(|v| setting(&h, other, v));
                let (pen, finger) = if holder == Pen { (from, other_to) } else { (other_to, from) };
                r.set_palm(if finger[0] < pen[0] { ctk::DrawingHand::Right } else { ctk::DrawingHand::Left }, false);
                let untouched = value(&h, held);
                if beside {
                    mover.send(&mut h, &mut r, PointerPhase::Down, other_from, at(10));
                    mover.send(&mut h, &mut r, PointerPhase::Move, other_to, at(30));
                    assert!(near(other, value(&h, other), travel(other)[1]), "{case}: {}", value(&h, other));
                }

                holder.send(&mut h, &mut r, PointerPhase::Down, from, at(REST));
                holder.send(&mut h, &mut r, PointerPhase::Move, [from[0] + 6.8, from[1]], at(REST + 392));
                h.now = at(REST + 400);
                let ticked = h.host.tick_timers(h.now);
                apply_routed(&mut h, ticked);
                r.sync(h.build().scene.hit_regions);
                assert!(!h.host.menu_live(), "{case}: resting on a setting opens no menu");
                assert_eq!(value(&h, held), untouched, "{case}: resting alone changes nothing");

                holder.send(&mut h, &mut r, PointerPhase::Move, [from[0] + 10.0, from[1]], at(REST + 429));
                holder.send(&mut h, &mut r, PointerPhase::Move, to, at(REST + 520));
                assert!(near(held, value(&h, held), travel(held)[1]), "{case}: {}", value(&h, held));

                let (holder_end, mover_end) = (at(REST + 600), at(REST + 640));
                let other_value = if beside {
                    mover.send(&mut h, &mut r, PointerPhase::Move, other_end, at(REST + 540));
                    assert!(near(other, value(&h, other), travel(other)[2]), "{case}: {}", value(&h, other));
                    travel(other)[2]
                } else {
                    value(&h, other)
                };
                if beside && !holder_lifts_first {
                    mover.send(&mut h, &mut r, PointerPhase::Up, other_end, holder_end);
                    holder.send(&mut h, &mut r, PointerPhase::Up, to, mover_end);
                } else {
                    holder.send(&mut h, &mut r, PointerPhase::Up, to, holder_end);
                    if beside { mover.send(&mut h, &mut r, PointerPhase::Up, other_end, mover_end); }
                }
                assert!(near(held, value(&h, held), travel(held)[1]), "{case}: {}", value(&h, held));
                assert!(near(other, value(&h, other), other_value), "{case}: {}", value(&h, other));
                assert!(!h.host.has_pointer_capture() && !h.host.menu_live(), "{case}: both contacts let go");
            }
        }
    }
}

#[test]
fn auto_hand_keeps_side_across_unclear_pen_move_for_rail_and_eraser_in_scene() {
    use ctk_runtime::router::{PenPhase, RouterAction};

    let vp = [1400.0, 820.0];
    let setup = || {
        let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Painter);
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        let scene = h.build();
        let mut r = crate::tests::TestRouter::new();
        r.set_layout(vp, 1.0);
        r.set_palm(ctk::DrawingHand::Auto, false);
        r.sync(scene.scene.hit_regions);
        let (tr_str, num_str) = {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), track_offset, numeric, .. })) =>
                    Some((track_offset.translate(rect.x, rect.y), numeric.clone())),
                _ => None,
            }).expect("toolbar strength slider")
        };
        (h, r, tr_str, num_str)
    };
    let rail_pt = |tr: ctk_scene::Rect, num: &layer_ui::NumericControl, val: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(num, val).0;
        [tr.x + tr.width * 0.5, tr.max_y() - tr.height * fill]
    };
    let strength_val = |h: &ReproHarness| h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value;

    for tool in [layer_engine::ToolKind::Pen, layer_engine::ToolKind::Eraser] {
        let (mut h, mut r, tr_str, num_str) = setup();
        let rail_start = [tr_str.x + tr_str.width * 0.5, tr_str.y + tr_str.height * 0.5];
        let rail_target = rail_pt(tr_str, &num_str, 0.35);
        let pen_down = [rail_start[0] + 150.0, rail_start[1] - 150.0];
        let pen_move = [pen_down[0] + 6.0, pen_down[1] + 4.0];

        let (acts1, _) = r.pen_with_tool(&mut h.host, (tool, PenPhase::Down), pen_down, [0.35, 0.40], (vp, 1.0), 10 * MS);
        assert!(acts1.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })), "{tool:?}: pen hits paper");
        let (acts2, _) = r.pen_with_tool(&mut h.host, (tool, PenPhase::Move), pen_move, [0.10, 0.40], (vp, 1.0), 20 * MS);
        assert!(acts2.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

        assert!(r.touch(&mut h.host, 1, PointerPhase::Down, rail_start, (vp, 1.0), 30 * MS).ops.is_empty());
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, rail_target, (vp, 1.0), 40 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, rail_target, (vp, 1.0), 50 * MS);
        let _ = r.pen_with_tool(&mut h.host, (tool, PenPhase::Up), pen_move, [0.10, 0.40], (vp, 1.0), 60 * MS);
        assert!(strength_val(&h) < 0.7, "{tool:?}: finger crosses slop and lowers Strength after unclear Move, got {}", strength_val(&h));

        let (mut hm, mut rm, tr_m, num_m) = setup();
        let start_m = [tr_m.x + tr_m.width * 0.5, tr_m.y + tr_m.height * 0.5];
        let mid_m = rail_pt(tr_m, &num_m, 0.65);
        let end_m = rail_pt(tr_m, &num_m, 0.35);
        let pen_m = [start_m[0] + 150.0, start_m[1] - 150.0];
        let _ = routed_touch(&mut hm, &mut rm, 1, PointerPhase::Down, start_m, (vp, 1.0), 5 * MS);
        let _ = routed_touch(&mut hm, &mut rm, 1, PointerPhase::Move, mid_m, (vp, 1.0), 10 * MS);
        let before = strength_val(&hm);
        let _ = rm.pen_with_tool(&mut hm.host, (tool, PenPhase::Down), pen_m, [0.35, 0.40], (vp, 1.0), 15 * MS);
        let _ = rm.pen_with_tool(&mut hm.host, (tool, PenPhase::Move), [pen_m[0] + 4.0, pen_m[1]], [0.10, 0.40], (vp, 1.0), 20 * MS);
        let _ = routed_touch(&mut hm, &mut rm, 1, PointerPhase::Move, end_m, (vp, 1.0), 25 * MS);
        let _ = routed_touch(&mut hm, &mut rm, 1, PointerPhase::Up, end_m, (vp, 1.0), 30 * MS);
        let _ = rm.pen_with_tool(&mut hm.host, (tool, PenPhase::Up), [pen_m[0] + 4.0, pen_m[1]], [0.10, 0.40], (vp, 1.0), 35 * MS);
        assert!(strength_val(&hm) < before - 0.1, "{tool:?}: moving slider survives unclear Move: before={before} after={}", strength_val(&hm));
    }

    let (mut ht, mut rt, tr_t, num_t) = setup();
    let rail_start = [tr_t.x + tr_t.width * 0.5, tr_t.y + tr_t.height * 0.5];
    let rail_target = rail_pt(tr_t, &num_t, 0.35);
    let pen_down = [rail_start[0] + 150.0, rail_start[1] - 150.0];
    let _ = rt.pen_with_tool(&mut ht.host, (layer_engine::ToolKind::Pen, PenPhase::Down), pen_down, [0.0, 0.0], (vp, 1.0), 10 * MS);
    let _ = rt.pen_with_tool(&mut ht.host, (layer_engine::ToolKind::Pen, PenPhase::Move), [pen_down[0] + 4.0, pen_down[1]], [0.0, 0.0], (vp, 1.0), 20 * MS);
    assert!(rt.touch(&mut ht.host, 1, PointerPhase::Down, rail_start, (vp, 1.0), 30 * MS).ops.is_empty());
    assert!(rt.touch(&mut ht.host, 1, PointerPhase::Move, rail_target, (vp, 1.0), 40 * MS).ops.is_empty());
    assert!(rt.touch(&mut ht.host, 1, PointerPhase::Up, rail_target, (vp, 1.0), 50 * MS).ops.is_empty());
    assert!((strength_val(&ht) - 1.0).abs() < 1e-3, "tiltless pen stays unknown and suppresses 225 deg rail");

    let run_hover_handoff_scene = |dock_right: bool, tool: layer_engine::ToolKind, paper_up: bool, batched: bool, reversal: bool, up_phys: [f32; 2], finger_phys: [f32; 2], expect_knob_y_phys: Option<f32>, label: &str| {
        let vp_s = [960.0, 600.0];
        let scale = 2.0;
        let phys = [(vp_s[0] * scale) as u32, (vp_s[1] * scale) as u32];
        let mut session = test_session_with_preset(Platform::Android, phys, WorkspacePreset::Painter);
        if dock_right {
            let mut ws = session.state().workspace.clone();
            let brush_controls = ws.layout.panels.iter()
                .find(|p| p.tiles().iter().any(|t| t.control == layer_ui::ToolbarControl::BrushSizeSlider))
                .expect("Painter brush controls").id;
            ws.layout.move_panel(vp_s, brush_controls, layer_ui::DockTarget::CompactEdge { edge: layer_ui::Edge::Right, alignment: layer_ui::EdgeAlignment::Center }).unwrap();
            let _ = session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        }
        let mut h = Box::new(ReproHarness::from_session(session, Platform::Android, vp_s, WorkspacePreset::Painter));
        h.scale = scale;
        let snap = apply_host_measurements(&mut h.session, vp_s, scale, 2);
        h.snap = snap;
        h.host.update_snapshot(h.snap.clone(), 0);
        h.settle();
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        let (tr_sz, num_sz) = {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), track_offset, numeric, .. })) =>
                    Some((track_offset.translate(rect.x, rect.y), numeric.clone())),
                _ => None,
            }).expect("toolbar size slider")
        };
        let knob_y_phys = |h: &ReproHarness| {
            let val = h.session.state().brush.diameter;
            let fill = crate::panel_ctx::resolve_slider_fill_and_text(&num_sz, val).0;
            (tr_sz.max_y() - tr_sz.height * fill) * scale
        };
        if dock_right && !paper_up {
            let fill_at_351 = ((tr_sz.max_y() - 351.5 / scale) / tr_sz.height).clamp(0.0, 1.0);
            let start_val = num_sz.resolve_position(8.0, fill_at_351) as f32;
            h.dispatch_and_publish(UiAction::SetBrushSize { value: start_val });
        }
        let scene = h.build();
        let mut r = Box::new(crate::tests::TestRouter::new());
        r.set_layout(vp_s, scale);
        r.set_palm(ctk::DrawingHand::Auto, false);
        r.sync(scene.scene.hit_regions);

        let clear = if dock_right { [0.349_f32, 0.0] } else { [-0.349_f32, 0.0] };
        let opposite = [-clear[0], 0.0];
        let unclear = [0.0_f32, 0.349];
        let mk = |phase: PenPhase, pos: [f32; 2], tilt: [f32; 2], time_ns: u64| ctk_runtime::router::Sample {
            position: pos,
            pressure: if phase == PenPhase::Hover { 0.0 } else { 1.0 },
            tilt,
            twist: 0.0,
            distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
            time_ns,
            phase,
            estimate: None,
        };
        let id = (541, 1, tool);
        let start_phys = if paper_up {
            if dock_right { [1600.0, 308.5] } else { [320.0, 308.5] }
        } else if dock_right {
            [1872.0, 351.5]
        } else {
            [(tr_sz.x + tr_sz.width * 0.5) * scale, (tr_sz.y + tr_sz.height * 0.5) * scale]
        };
        let (_, down_out) = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Down, start_phys, clear, 10 * MS)], (vp_s, scale));
        let _ = apply_routed(&mut h, down_out);
        let (_, mv_out) = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Move, up_phys, clear, 20 * MS)], (vp_s, scale));
        let _ = apply_routed(&mut h, mv_out);
        let (_, up_out) = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Up, up_phys, clear, 30 * MS)], (vp_s, scale));
        let _ = apply_routed(&mut h, up_out);
        let b_after_up = h.build();
        r.sync(b_after_up.scene.hit_regions);
        let diam_after_up = h.session.state().brush.diameter;
        if let Some(exp_y) = expect_knob_y_phys {
            let y_now = knob_y_phys(&h);
            assert!((y_now - exp_y).abs() < 6.0, "{label}: expected knob y≈{exp_y}, got {y_now}");
        }

        if batched {
            let _ = r.pen_batch(&mut h.host, id, &[
                mk(PenPhase::Hover, up_phys, unclear, 30 * MS),
                mk(PenPhase::Hover, [up_phys[0] - 0.1, up_phys[1] + 0.1], unclear, 38 * MS),
            ], (vp_s, scale));
        } else {
            let _ = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Hover, up_phys, unclear, 30 * MS)], (vp_s, scale));
            let _ = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Hover, [up_phys[0] - 0.1, up_phys[1] + 0.1], unclear, 38 * MS)], (vp_s, scale));
        }
        if reversal {
            let _ = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Hover, [up_phys[0] - 0.2, up_phys[1] + 0.2], opposite, 46 * MS)], (vp_s, scale));
        }
        let _ = r.pen_batch(&mut h.host, id, &[mk(PenPhase::Hover, [up_phys[0] - 0.3, up_phys[1] + 0.3], unclear, 55 * MS)], (vp_s, scale));

        let f_down = [finger_phys[0] / scale, finger_phys[1] / scale];
        let f_end = [f_down[0], f_down[1] + 31.0 / scale];
        let d_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, f_down, (vp_s, scale), 80 * MS);
        let m_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, f_end, (vp_s, scale), 100 * MS);
        let u_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, f_end, (vp_s, scale), 120 * MS);
        if reversal {
            assert!(!d_acts.is_empty() || !m_acts.is_empty(), "{label}: clear reversal admits finger on rail");
        } else {
            assert!(d_acts.is_empty() && m_acts.is_empty() && u_acts.is_empty(),
                "{label}: zero finger actions expected during continuous hover, got d={d_acts:?} m={m_acts:?} u={u_acts:?}");
            assert!(!h.host.has_pointer_capture(), "{label}: no UI capture");
            assert!((h.session.state().brush.diameter - diam_after_up).abs() < 1e-3,
                "{label}: Size unchanged ({diam_after_up} -> {})", h.session.state().brush.diameter);
            if let Some(exp_y) = expect_knob_y_phys {
                let y_after = knob_y_phys(&h);
                assert!((y_after - exp_y).abs() < 6.0, "{label}: knob stayed y≈{exp_y}, got {y_after}");
            }
            let _ = r.pen_leave(&mut h.host, vp_s, 200 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, f_down, (vp_s, scale), 220 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, f_end, (vp_s, scale), 240 * MS);
            let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, f_end, (vp_s, scale), 260 * MS);
            assert!((h.session.state().brush.diameter - diam_after_up).abs() > 0.5,
                "{label}: after Exit with no anchor, finger slides Size again (still {})", h.session.state().brush.diameter);
        }
    };

    run_hover_handoff_scene(true, layer_engine::ToolKind::Pen, false, false, false, [1800.0, 308.5], [1872.9, 344.8], Some(310.0), "B6 rail Up");
    run_hover_handoff_scene(true, layer_engine::ToolKind::Pen, false, true, false, [1800.0, 308.5], [1872.9, 344.8], Some(310.0), "B6 batched hover");
    run_hover_handoff_scene(true, layer_engine::ToolKind::Pen, false, false, false, [1832.0, 296.5], [1872.9, 332.8], Some(298.0), "B9 rail Up");
    run_hover_handoff_scene(true, layer_engine::ToolKind::Pen, true, false, false, [1800.0, 308.5], [1872.9, 344.8], None, "B6 paper Up");
    run_hover_handoff_scene(true, layer_engine::ToolKind::Eraser, false, false, false, [1800.0, 308.5], [1872.9, 344.8], Some(310.0), "B6 eraser Up");
    run_hover_handoff_scene(false, layer_engine::ToolKind::Pen, false, false, false, [120.0, 308.5], [47.1, 344.8], None, "mirrored Left rail Up");
    run_hover_handoff_scene(true, layer_engine::ToolKind::Pen, false, false, true, [1800.0, 308.5], [1872.9, 344.8], Some(310.0), "B6 reversal inside hover");
}

#[test]
fn a_resting_finger_keeps_its_brush_rail_when_the_pen_lands_on_paper() {
    use ctk_runtime::router::{PenPhase, RouterAction};

    let vp = [960.0, 600.0];
    let scale = 2.0;
    let pen_far_phys = [1100.0, 757.0];
    let pen_move_phys = [1140.0, 765.0];
    let right_tilt = [0.35, 0.40];

    for is_size in [true, false] {
        for rest_ms in [60u64, 247] {
            for pen_lifts_first in [true, false] {
                let case = format!("size={is_size} rest_ms={rest_ms} pen_lifts_first={pen_lifts_first}");
                let session = test_session_with_preset(Platform::Android, [1920, 1200], WorkspacePreset::Painter);
                let mut h = ReproHarness::from_session(session, Platform::Android, vp, WorkspacePreset::Painter);
                h.scale = scale;
                h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
                h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
                h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
                let scene = h.build();
                let mut r = crate::tests::TestRouter::new();
                r.set_layout(vp, scale);
                r.set_palm(ctk::DrawingHand::Right, false);
                r.sync(scene.scene.hit_regions);

                let (tr, num) = {
                    let layout = h.host.latest_layout();
                    layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
                        Some((_, PanelPart::Slider { id, track_offset, numeric, .. }))
                            if (is_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                                || (!is_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                            Some((track_offset.translate(rect.x, rect.y), numeric.clone())),
                        _ => None,
                    }).expect("toolbar rail")
                };
                let initial_val = if is_size { 8.0 } else { 1.0 };
                let fill = crate::panel_ctx::resolve_slider_fill_and_text(&num, initial_val).0;
                let knob = [tr.x + tr.width * 0.5, tr.max_y() - tr.height * fill];
                let dragged = if is_size { [knob[0], knob[1] - 25.0] } else { [knob[0], knob[1] + 73.0] };
                let current_val = |h: &ReproHarness| {
                    if is_size { h.session.state().brush.diameter }
                    else { h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value }
                };

                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, knob, (vp, scale), 10 * MS);
                r.sync(h.build().scene.hit_regions);
                assert!((current_val(&h) - initial_val).abs() < 1e-2, "{case}: rest changes nothing");

                let t_pen = (10 + rest_ms) * MS;
                let (pen_down, land_out) = r.pen(&mut h.host, PenPhase::Down, pen_far_phys, right_tilt, (vp, scale), t_pen);
                assert!(pen_down.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })), "{case}: pen hits paper");
                assert!(land_out.ops.is_empty(), "{case}: resting finger receives no Cancel: {:?}", land_out.ops);
                assert!((current_val(&h) - initial_val).abs() < 1e-2, "{case}: value unchanged on pen Down");

                let (pen_mv, _) = r.pen(&mut h.host, PenPhase::Move, pen_move_phys, right_tilt, (vp, scale), t_pen + 16 * MS);
                assert!(pen_mv.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

                let mv_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, dragged, (vp, scale), t_pen + 32 * MS);
                assert!(!mv_acts.is_empty(), "{case}: finger Move during ink edits slider");
                let edited = current_val(&h);
                if is_size {
                    assert!(edited > 15.0, "{case}: Size dragged up from 8, got {edited}");
                } else {
                    assert!(edited < 0.65, "{case}: Strength dragged down from 1.0, got {edited}");
                }

                if pen_lifts_first {
                    let (pen_up, _) = r.pen(&mut h.host, PenPhase::Up, pen_move_phys, right_tilt, (vp, scale), t_pen + 48 * MS);
                    assert!(pen_up.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
                    let up_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, dragged, (vp, scale), t_pen + 64 * MS);
                    assert!(up_acts.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })), "{case}: Up commits");
                } else {
                    let up_acts = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, dragged, (vp, scale), t_pen + 48 * MS);
                    assert!(up_acts.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })), "{case}: Up commits");
                    let (pen_up, _) = r.pen(&mut h.host, PenPhase::Up, pen_move_phys, right_tilt, (vp, scale), t_pen + 64 * MS);
                    assert!(pen_up.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
                }
                assert!((current_val(&h) - edited).abs() < 1e-2, "{case}: final value held");
            }
        }
    }
}

fn feed_paper(h: &mut ReproHarness, actions: &[ctk_runtime::router::RouterAction]) -> usize {
    let mut count = 0;
    for act in actions {
        if let ctk_runtime::router::RouterAction::ContentContact { batch, .. } = act {
            for sample in batch.samples() {
                let ev = layer_engine::PenEvent {
                    view_revision: h.session.state().camera.revision,
                    flags: layer_engine::SampleFlags::PRIMARY,
                    ..layer_engine::PenEvent::from_sample(batch, sample, h.seq)
                };
                h.seq += 1;
                h.session.pen(ev);
                count += 1;
            }
            let _ = h.session.frame(h.now + MS, h.now + 16 * MS).unwrap();
        }
    }
    count
}

fn assert_two_whole_strokes(h: &ReproHarness, case: &str) {
    use layer_engine::recording::Record;
    let bytes = h.session.engine().recording.lock().unwrap().bytes().unwrap();
    let recs = layer_engine::recording::read(bytes.as_slice()).unwrap();
    let mut strokes: Vec<Vec<layer_engine::PenPhase>> = Vec::new();
    let mut clean_ends = 0usize;
    let mut cur: Option<Vec<layer_engine::PenPhase>> = None;
    for rec in recs {
        match rec {
            Record::Raw { event, .. } => {
                if event.phase == layer_engine::PenPhase::Down {
                    if let Some(prev) = cur.replace(vec![event.phase]) { strokes.push(prev); }
                } else if let Some(v) = cur.as_mut() {
                    v.push(event.phase);
                }
            }
            Record::End { cancelled, interrupted } => {
                assert!(!cancelled && !interrupted, "{case}: End must be clean");
                clean_ends += 1;
                if let Some(prev) = cur.take() { strokes.push(prev); }
            }
            _ => {}
        }
    }
    assert_eq!(clean_ends, 2, "{case}: two clean Ends");
    assert_eq!(strokes.len(), 2, "{case}: two recorded strokes: {strokes:?}");
    for (i, phases) in strokes.iter().enumerate() {
        assert_eq!(phases.first(), Some(&layer_engine::PenPhase::Down), "{case} stroke {i}: starts with Down");
        assert!(phases.contains(&layer_engine::PenPhase::Move), "{case} stroke {i}: contains Move");
        assert_eq!(phases.last(), Some(&layer_engine::PenPhase::Up), "{case} stroke {i}: ends with Up");
    }
}

#[test]
fn a_pen_starts_a_stroke_through_the_preview_of_a_held_brush_rail() {
    use ctk_runtime::router::PenPhase;

    let setup_scaled = |vp: [f32; 2], scale: f32, hand: ctk::DrawingHand, phone_grid: bool| {
        let phys = [(vp[0] * scale) as u32, (vp[1] * scale) as u32];
        let mut session = test_session_with_preset(Platform::Android, phys, WorkspacePreset::Painter);
        if phone_grid {
            let mut ws = session.state().workspace.clone();
            ws.layout.phone_grid = Some(WorkspacePreset::Painter.phone_grid_from(1));
            let _ = session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        }
        let mut h = ReproHarness::from_session(session, Platform::Android, vp, WorkspacePreset::Painter);
        h.scale = scale;
        let snap = apply_host_measurements(&mut h.session, vp, scale, 2);
        h.snap = snap;
        h.host.update_snapshot(h.snap.clone(), 0);
        h.settle();
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::FillView });
        let scene = h.build();
        let mut r = Box::new(crate::tests::TestRouter::new());
        r.set_layout(vp, scale);
        r.set_palm(hand, false);
        r.sync(scene.scene.hit_regions);
        (Box::new(h), r)
    };
    let setup_toolbar = || {
        let vp = [960.0, 600.0];
        let scale = 2.0;
        let (h, r) = setup_scaled(vp, scale, ctk::DrawingHand::Right, false);
        let find_rail = |h: &ReproHarness, is_size: bool| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id, track_offset, numeric, .. }))
                    if (is_size && matches!(id, crate::SliderId::ToolbarSize(_)))
                        || (!is_size && matches!(id, crate::SliderId::ToolbarStrength(_))) =>
                    Some((track_offset.translate(rect.x, rect.y), numeric.clone())),
                _ => None,
            }).expect("toolbar rail")
        };
        let sz = find_rail(&h, true);
        let st = find_rail(&h, false);
        (h, r, vp, scale, sz, st)
    };
    let knob_at = |(tr, num): &(ctk_scene::Rect, layer_ui::NumericControl), val: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(num, val).0;
        [tr.x + tr.width * 0.5, tr.max_y() - tr.height * fill]
    };
    let card_and_bookmark = |scene: &crate::BuiltScene, h: &ReproHarness| {
        let pop = scene.scene.hit_regions.popover().expect("preview popover");
        let card = scene.scene.hit_regions.surface_bounds(pop.id).expect("preview bounds");
        let bm = h.host.build_accessibility_tree().nodes.iter()
            .find(|(_, n)| n.author_id() == Some("slider-bookmark"))
            .and_then(|(_, n)| n.bounds())
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
            .expect("bookmark bounds");
        (card, bm)
    };

    for is_size in [false, true] {
        for pen_lifts_first in [true, false] {
            for edge_inside in [true, false] {
                let case = format!("toolbar size={is_size} pen_lifts_first={pen_lifts_first} edge_inside={edge_inside}");
                let (mut h, mut r, vp, scale, sz, st) = setup_toolbar();
                let (tr, num) = if is_size { &sz } else { &st };
                let init_val = if is_size { 8.0 } else { 1.0 };
                let target_val = if is_size { 40.0 } else { 0.38 };
                let knob = knob_at(&( *tr, num.clone()), init_val);
                let target_pt = knob_at(&(*tr, num.clone()), target_val);
                let undo_before = h.session.engine().undo_len();

                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, knob, (vp, scale), 10 * MS);
                let built = h.build();
                let (card, bm) = card_and_bookmark(&built, &h);
                let body_pt = [card.x + card.width * 0.5, card.max_y() - 20.0];
                let bm_pt = [bm.x + bm.width * 0.5, bm.y + bm.height * 0.5];
                assert!(built.scene.hit_regions.opaque_hit_for(body_pt, ctk_scene::HitPointerKind::Pen).is_none(), "{case}: pen passes through held card body");
                assert!(built.scene.hit_regions.opaque_hit_for(body_pt, ctk_scene::HitPointerKind::Mouse).is_some(), "{case}: mouse still hits card body");
                assert!(built.scene.hit_regions.opaque_hit_for(body_pt, ctk_scene::HitPointerKind::Touch).is_some(), "{case}: touch still hits card body");
                assert!(built.scene.hit_regions.opaque_hit_for(bm_pt, ctk_scene::HitPointerKind::Pen).is_some(), "{case}: bookmark stays pen-hittable");
                r.sync(built.scene.hit_regions);

                let pen_logical = if edge_inside {
                    [card.max_x() - 2.0, card.max_y() - 24.0]
                } else {
                    [card.max_x() + 2.0, card.max_y() - 24.0]
                };
                let pen_down_phys = [pen_logical[0] * scale, pen_logical[1] * scale];
                let pen_beyond_phys = [(card.max_x() + 120.0) * scale, (card.max_y() - 10.0) * scale];
                let tilt = [0.35, 0.40];

                h.now = 70 * MS;
                let (down_acts, down_out) = r.pen(&mut h.host, PenPhase::Down, pen_down_phys, tilt, (vp, scale), 70 * MS);
                assert_eq!(feed_paper(&mut h, &down_acts), 1, "{case}: pen Down reaches paper first");
                assert!(down_out.ops.is_empty(), "{case}: no UI pen action or rollback: {:?}", down_out.ops);

                h.now = 90 * MS;
                let (mv_acts, _) = r.pen(&mut h.host, PenPhase::Move, pen_beyond_phys, tilt, (vp, scale), 90 * MS);
                assert_eq!(feed_paper(&mut h, &mv_acts), 1, "{case}: stroke continues beyond card");

                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, target_pt, (vp, scale), 110 * MS);
                if pen_lifts_first {
                    h.now = 130 * MS;
                    let (up_acts, _) = r.pen(&mut h.host, PenPhase::Up, pen_beyond_phys, tilt, (vp, scale), 130 * MS);
                    assert_eq!(feed_paper(&mut h, &up_acts), 1);
                    let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, target_pt, (vp, scale), 150 * MS);
                } else {
                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, target_pt, (vp, scale), 130 * MS);
                    h.now = 150 * MS;
                    let (up_acts, _) = r.pen(&mut h.host, PenPhase::Up, pen_beyond_phys, tilt, (vp, scale), 150 * MS);
                    assert_eq!(feed_paper(&mut h, &up_acts), 1);
                    let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
                }
                assert_eq!(h.session.engine().undo_len(), undo_before + 1, "{case}: one undoable stroke");
                assert!(!h.host.has_pointer_capture(), "{case}: no leaked UI capture");
                if is_size {
                    assert!((h.session.state().brush.diameter - 40.0).abs() < 4.0, "{case}: Size ~40, got {}", h.session.state().brush.diameter);
                } else {
                    let flow = h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value;
                    assert!((flow - 0.38).abs() < 0.08, "{case}: Strength ~0.38, got {flow}");
                }
            }
        }
    }

    {
        let (mut hm, _, _, _, _, st_m) = setup_toolbar();
        let st_m_knob = knob_at(&st_m, 1.0);
        let _ = hm.send_mouse(PointerPhase::Down, st_m_knob, 10);
        let bm_held = hm.build();
        let (cm, _) = card_and_bookmark(&bm_held, &hm);
        assert!(
            bm_held.scene.hit_regions.opaque_hit_for([cm.x + cm.width * 0.5, cm.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_some(),
            "mouse-held preview card keeps pen hit"
        );
        let _ = hm.send_mouse(PointerPhase::Up, st_m_knob, 20);
    }

    {
        let (mut h2, mut r2, vp, scale, sz, st) = setup_toolbar();
        let sz_knob = knob_at(&sz, 8.0);
        let st_knob = knob_at(&st, 1.0);
        let _ = routed_touch(&mut h2, &mut r2, 1, PointerPhase::Down, sz_knob, (vp, scale), 10 * MS);
        let _ = routed_touch(&mut h2, &mut r2, 2, PointerPhase::Down, st_knob, (vp, scale), 20 * MS);
        let _ = routed_touch(&mut h2, &mut r2, 2, PointerPhase::Move, [st_knob[0], st_knob[1] + 24.0], (vp, scale), 30 * MS);
        let b_two = h2.build();
        let (c_str, _) = card_and_bookmark(&b_two, &h2);
        assert!(b_two.scene.hit_regions.opaque_hit_for([c_str.x + c_str.width * 0.5, c_str.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_none(), "two owners: Strength card passes pen");
        let _ = routed_touch(&mut h2, &mut r2, 2, PointerPhase::Up, [st_knob[0], st_knob[1] + 24.0], (vp, scale), 40 * MS);
        let b_surv = h2.build();
        let (c_sz, _) = card_and_bookmark(&b_surv, &h2);
        assert!(b_surv.scene.hit_regions.opaque_hit_for([c_sz.x + c_sz.width * 0.5, c_sz.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_none(), "surviving touch owner still passes pen");
        let _ = routed_touch(&mut h2, &mut r2, 1, PointerPhase::Up, sz_knob, (vp, scale), 50 * MS);
        let b_idle = h2.build();
        let (c_idle, _) = card_and_bookmark(&b_idle, &h2);
        assert!(b_idle.scene.hit_regions.opaque_hit_for([c_idle.x + c_idle.width * 0.5, c_idle.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_some(), "release back to idle restores pen hit on card body");
    }

    {
        let (mut hc, mut rc, vp, scale, _, st_c) = setup_toolbar();
        let st_c_knob = knob_at(&st_c, 1.0);
        let _ = routed_touch(&mut hc, &mut rc, 1, PointerPhase::Down, st_c_knob, (vp, scale), 10 * MS);
        let bc_held = hc.build();
        let (cc_held, _) = card_and_bookmark(&bc_held, &hc);
        assert!(bc_held.scene.hit_regions.opaque_hit_for([cc_held.x + cc_held.width * 0.5, cc_held.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_none());
        let _ = routed_touch(&mut hc, &mut rc, 1, PointerPhase::Cancel, st_c_knob, (vp, scale), 20 * MS);
        let bc_can = hc.build();
        if let Some(pop) = bc_can.scene.hit_regions.popover() {
            let cc = bc_can.scene.hit_regions.surface_bounds(pop.id).unwrap();
            assert!(bc_can.scene.hit_regions.opaque_hit_for([cc.x + cc.width * 0.5, cc.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_some(), "cancelled touch owner restores pen hit");
        }
    }

    {
        let p_vp = [411.0, 869.0];
        let p_scale = 2.0;
        let (mut hp, mut rp) = setup_scaled(p_vp, p_scale, ctk::DrawingHand::Left, true);
        let p_knob = ReproHarness::center(hp.phone_part_rect(PhonePart::Slider(1)).expect("phone strength knob"));
        let _ = routed_touch(&mut hp, &mut rp, 1, PointerPhase::Down, p_knob, (p_vp, p_scale), 10 * MS);
        let pb = hp.build();
        let (p_card, p_bm) = card_and_bookmark(&pb, &hp);
        let p_body = [p_card.x + p_card.width * 0.5, p_card.max_y() - 20.0];
        assert!(pb.scene.hit_regions.opaque_hit_for(p_body, ctk_scene::HitPointerKind::Pen).is_none(), "phone held preview passes pen");
        assert!(pb.scene.hit_regions.opaque_hit_for(p_body, ctk_scene::HitPointerKind::Mouse).is_some(), "phone held preview keeps mouse");
        assert!(pb.scene.hit_regions.opaque_hit_for(p_body, ctk_scene::HitPointerKind::Touch).is_some(), "phone held preview keeps touch");
        assert!(pb.scene.hit_regions.opaque_hit_for(ReproHarness::center(p_bm), ctk_scene::HitPointerKind::Pen).is_some(), "phone bookmark keeps pen");
        rp.sync(pb.scene.hit_regions);

        let p_undo = hp.session.engine().undo_len();
        hp.now = 70 * MS;
        let (p_down, p_out) = rp.pen(&mut hp.host, PenPhase::Down, [p_body[0] * p_scale, p_body[1] * p_scale], [-0.35, 0.40], (p_vp, p_scale), 70 * MS);
        assert_eq!(feed_paper(&mut hp, &p_down), 1, "phone pen Down through held preview reaches paper");
        assert!(p_out.ops.is_empty());
        let (p_mv, _) = rp.pen(&mut hp.host, PenPhase::Move, [(p_card.x - 40.0).max(20.0) * p_scale, p_body[1] * p_scale], [-0.35, 0.40], (p_vp, p_scale), 90 * MS);
        assert_eq!(feed_paper(&mut hp, &p_mv), 1);
        hp.now = 110 * MS;
        let (p_up, _) = rp.pen(&mut hp.host, PenPhase::Up, [(p_card.x - 40.0).max(20.0) * p_scale, p_body[1] * p_scale], [-0.35, 0.40], (p_vp, p_scale), 110 * MS);
        assert_eq!(feed_paper(&mut hp, &p_up), 1);
        let _ = hp.session.frame(hp.now + 50 * MS, hp.now + 66 * MS).unwrap();
        assert_eq!(hp.session.engine().undo_len(), p_undo + 1);
        let _ = routed_touch(&mut hp, &mut rp, 1, PointerPhase::Up, p_knob, (p_vp, p_scale), 130 * MS);
        let pb_idle = hp.build();
        let (p_idle_card, _) = card_and_bookmark(&pb_idle, &hp);
        assert!(pb_idle.scene.hit_regions.opaque_hit_for([p_idle_card.x + p_idle_card.width * 0.5, p_idle_card.max_y() - 20.0], ctk_scene::HitPointerKind::Pen).is_some(), "phone release back to idle restores pen hit");
    }
}

#[test]
fn a_pen_draws_on_paper_while_a_finger_holds_settings_more() {
    use ctk_runtime::router::PenPhase;

    let vp = [1440.0, 900.0];
    let right_tilt = [0.35, 0.0];
    let a11y_rect = |h: &mut ReproHarness, author: &str| -> Option<ctk_scene::Rect> {
        h.host.build_accessibility_tree().nodes.iter()
            .find(|(_, n)| n.author_id() == Some(author))
            .and_then(|(_, n)| n.bounds())
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    };
    let open_more = |h: &mut ReproHarness, r: &mut crate::tests::TestRouter| {
        if !h.session.state().workspace.layout.tool_settings_bar {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        let _ = h.build();
        let more_r = a11y_rect(h, "settings-bar-more").expect("settings-bar-more button");
        let center = ReproHarness::center(more_r);
        let _ = h.send_mouse(PointerPhase::Down, center, 10);
        let _ = h.send_mouse(PointerPhase::Up, center, 10);
        let scene = h.build();
        assert!(scene.scene.hit_regions.popover().is_some(), "Settings More popover open");
        r.sync(scene.scene.hit_regions);
    };
    let find_more_slider = |h: &ReproHarness, id: &'static str| -> (ctk_scene::Rect, layer_ui::NumericControl) {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter_map(|(rect, hit)| match layout.parts.panel(*hit) {
            Some((_, PanelPart::Slider { id: crate::SliderId::ToolSetting(sid), track_offset, numeric, .. })) if *sid == *id =>
                Some((track_offset.translate(rect.x, rect.y), numeric.clone())),
            _ => None,
        }).last().unwrap_or_else(|| panic!("More slider {id}"))
    };
    let find_more_number = |h: &ReproHarness, id: &'static str| -> ctk_scene::Rect {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter_map(|(rect, hit)| match layout.parts.panel(*hit) {
            Some((_, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting(sid), .. })) if *sid == *id => Some(*rect),
            _ => None,
        }).last().unwrap_or_else(|| panic!("More number {id}"))
    };
    let setup_sketch = |hand: ctk::DrawingHand, ignore_fingers: bool| -> (Box<ReproHarness>, Box<crate::tests::TestRouter>) {
        let mut h = Box::new(ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Painter));
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::FillView });
        let scene = h.build();
        let mut r = Box::new(crate::tests::TestRouter::new());
        r.set_layout(vp, 1.0);
        r.set_palm(hand, ignore_fingers);
        r.sync(scene.scene.hit_regions);
        (h, r)
    };

    {
        let (mut h, mut r) = setup_sketch(ctk::DrawingHand::Right, false);
        open_more(&mut h, &mut r);
        let (sz_tr, sz_num) = find_more_slider(&h, "size");
        let nr = find_more_number(&h, "size");
        let pt_for = |v: f32| {
            let f = crate::panel_ctx::resolve_slider_fill_and_text(&sz_num, v).0.clamp(0.05, 0.95);
            [sz_tr.x + sz_tr.width * f, sz_tr.y + sz_tr.height * 0.5]
        };
        let undo0 = h.session.engine().undo_len();
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, pt_for(8.0), (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, pt_for(125.0), (vp, 1.0), 20 * MS);
        assert!(h.session.state().brush.diameter > 60.0, "finger A drags Size in More");
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, ReproHarness::center(nr), (vp, 1.0), 30 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, pt_for(125.0), (vp, 1.0), 40 * MS);
        h.now = 60 * MS;
        let (d, _) = r.pen(&mut h.host, PenPhase::Down, [1210.0, 600.0], right_tilt, (vp, 1.0), 60 * MS);
        let (m, _) = r.pen(&mut h.host, PenPhase::Move, [1270.0, 600.0], right_tilt, (vp, 1.0), 70 * MS);
        let (u, _) = r.pen(&mut h.host, PenPhase::Up, [1270.0, 600.0], right_tilt, (vp, 1.0), 80 * MS);
        assert_eq!(feed_paper(&mut h, &d) + feed_paper(&mut h, &m) + feed_paper(&mut h, &u), 0,
            "drained duplicate press B on Size number must not bypass More after A lifts");
        assert_eq!(h.session.engine().undo_len(), undo0, "no ink stroke after drained duplicate B");
        assert!(h.build().scene.hit_regions.popover().is_none(), "More dismissed when only drained B remains");
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, ReproHarness::center(nr), (vp, 1.0), 90 * MS);
        assert!(!h.host.has_pointer_capture());
    }

    for use_number in [false, true] {
        for move_first in [false, true] {
            for pen_lifts_first in [true, false] {
                for pen_pos in [[1088.0, 596.0], [1210.0, 600.0]] {
                    let case = format!("num={use_number} move_first={move_first} plf={pen_lifts_first} pen={pen_pos:?}");
                    let (mut h, mut r) = setup_sketch(ctk::DrawingHand::Right, false);
                    open_more(&mut h, &mut r);
                    h.session.engine().recording.lock().unwrap().start("test").unwrap();
                    let undo0 = h.session.engine().undo_len();

                    let (start_pt, mid_pt, end_pt) = if use_number {
                        let nr = find_more_number(&h, "size");
                        let c = ReproHarness::center(nr);
                        (c, [c[0], c[1] - 24.0], [c[0], c[1] - 65.0])
                    } else {
                        let (tr, num) = find_more_slider(&h, "size");
                        let pt_for = |v: f32| {
                            let f = crate::panel_ctx::resolve_slider_fill_and_text(&num, v).0;
                            [tr.x + tr.width * f, tr.y + tr.height * 0.5]
                        };
                        let s = pt_for(8.0);
                        let m = [s[0] + 10.0, s[1]];
                        let e = pt_for(125.0);
                        (s, m, e)
                    };

                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, start_pt, (vp, 1.0), 10 * MS);
                    if move_first {
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, mid_pt, (vp, 1.0), 30 * MS);
                    }
                    let pen_down_t = if move_first { 50 * MS } else { 220 * MS };
                    h.now = pen_down_t;
                    let (down_acts, down_out) = r.pen(&mut h.host, PenPhase::Down, pen_pos, right_tilt, (vp, 1.0), pen_down_t);
                    assert_eq!(feed_paper(&mut h, &down_acts), 1, "{case}: first pen Down must reach paper while finger holds More");
                    assert!(down_out.ops.is_empty(), "{case}: More must not be dismissed on pen Down: {:?}", down_out.ops);
                    assert!(h.build().scene.hit_regions.popover().is_some(), "{case}: More stays open");

                    h.now = pen_down_t + 20 * MS;
                    let (mv_acts, _) = r.pen(&mut h.host, PenPhase::Move, [pen_pos[0] + 60.0, pen_pos[1] + 20.0], right_tilt, (vp, 1.0), pen_down_t + 20 * MS);
                    assert_eq!(feed_paper(&mut h, &mv_acts), 1);
                    let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, end_pt, (vp, 1.0), pen_down_t + 30 * MS);

                    if pen_lifts_first {
                        h.now = pen_down_t + 50 * MS;
                        let (up_acts, _) = r.pen(&mut h.host, PenPhase::Up, [pen_pos[0] + 60.0, pen_pos[1] + 20.0], right_tilt, (vp, 1.0), pen_down_t + 50 * MS);
                        assert_eq!(feed_paper(&mut h, &up_acts), 1);
                        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, end_pt, (vp, 1.0), pen_down_t + 70 * MS);
                    } else {
                        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, end_pt, (vp, 1.0), pen_down_t + 50 * MS);
                        h.now = pen_down_t + 70 * MS;
                        let (up_acts, _) = r.pen(&mut h.host, PenPhase::Up, [pen_pos[0] + 60.0, pen_pos[1] + 20.0], right_tilt, (vp, 1.0), pen_down_t + 70 * MS);
                        assert_eq!(feed_paper(&mut h, &up_acts), 1);
                        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
                    }
                    assert_eq!(h.session.engine().undo_len(), undo0 + 1, "{case}: first stroke committed");
                    assert!(!h.host.has_pointer_capture(), "{case}: no leaked capture");
                    let size_now = h.session.state().brush.diameter;
                    if use_number {
                        assert!(size_now > 16.0, "{case}: number scrub increased Size, got {size_now}");
                    } else {
                        assert!((size_now - 125.0).abs() < 12.0, "{case}: slider reached ~125, got {size_now}");
                    }
                    assert!(h.build().scene.hit_regions.popover().is_some(), "{case}: More stays open after both lifts");
                    r.sync(h.build().scene.hit_regions);

                    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, start_pt, (vp, 1.0), pen_down_t + 140 * MS);
                    h.now = pen_down_t + 160 * MS;
                    let (d2, _) = r.pen(&mut h.host, PenPhase::Down, [pen_pos[0], pen_pos[1] + 40.0], right_tilt, (vp, 1.0), pen_down_t + 160 * MS);
                    assert_eq!(feed_paper(&mut h, &d2), 1, "{case}: immediate second stroke starts");
                    h.now = pen_down_t + 180 * MS;
                    let (m2, _) = r.pen(&mut h.host, PenPhase::Move, [pen_pos[0] + 60.0, pen_pos[1] + 40.0], right_tilt, (vp, 1.0), pen_down_t + 180 * MS);
                    assert_eq!(feed_paper(&mut h, &m2), 1);
                    h.now = pen_down_t + 200 * MS;
                    let (u2, _) = r.pen(&mut h.host, PenPhase::Up, [pen_pos[0] + 60.0, pen_pos[1] + 40.0], right_tilt, (vp, 1.0), pen_down_t + 200 * MS);
                    assert_eq!(feed_paper(&mut h, &u2), 1);
                    let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
                    let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, start_pt, (vp, 1.0), pen_down_t + 220 * MS);
                    assert_eq!(h.session.engine().undo_len(), undo0 + 2, "{case}: two commits");
                    h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
                    assert_two_whole_strokes(&h, &case);
                    h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Undo });
                    assert_eq!(h.session.engine().undo_len(), undo0 + 1, "{case}: first Undo");
                    h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Undo });
                    assert_eq!(h.session.engine().undo_len(), undo0, "{case}: second Undo");
                }
            }
        }
    }

    {
        let (mut h, mut r) = setup_sketch(ctk::DrawingHand::Right, false);
        open_more(&mut h, &mut r);
        let (sz_tr, sz_num) = find_more_slider(&h, "size");
        let (st_tr, st_num) = find_more_slider(&h, "flow");
        let sz_s = [sz_tr.x + sz_tr.width * crate::panel_ctx::resolve_slider_fill_and_text(&sz_num, 8.0).0.clamp(0.05, 0.95), sz_tr.y + sz_tr.height * 0.5];
        let sz_e = [sz_tr.x + sz_tr.width * crate::panel_ctx::resolve_slider_fill_and_text(&sz_num, 160.0).0.clamp(0.05, 0.95), sz_tr.y + sz_tr.height * 0.5];
        let st_s = [st_tr.x + st_tr.width * 0.9, st_tr.y + st_tr.height * 0.5];
        let st_e = [st_tr.x + st_tr.width * crate::panel_ctx::resolve_slider_fill_and_text(&st_num, 0.35).0.clamp(0.05, 0.95), st_tr.y + st_tr.height * 0.5];
        let undo0 = h.session.engine().undo_len();
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, sz_s, (vp, 1.0), 10 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Down, st_s, (vp, 1.0), 20 * MS);
        h.now = 40 * MS;
        let (d, _) = r.pen(&mut h.host, PenPhase::Down, [1210.0, 600.0], right_tilt, (vp, 1.0), 40 * MS);
        assert_eq!(feed_paper(&mut h, &d), 1, "Size+Strength paired in More lets pen draw");
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, sz_e, (vp, 1.0), 60 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Move, st_e, (vp, 1.0), 70 * MS);
        h.now = 90 * MS;
        let (m, _) = r.pen(&mut h.host, PenPhase::Move, [1280.0, 600.0], right_tilt, (vp, 1.0), 90 * MS);
        assert_eq!(feed_paper(&mut h, &m), 1);
        h.now = 110 * MS;
        let (u, _) = r.pen(&mut h.host, PenPhase::Up, [1280.0, 600.0], right_tilt, (vp, 1.0), 110 * MS);
        assert_eq!(feed_paper(&mut h, &u), 1);
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, sz_e, (vp, 1.0), 130 * MS);
        let _ = routed_touch(&mut h, &mut r, 2, PointerPhase::Up, st_e, (vp, 1.0), 140 * MS);
        assert_eq!(h.session.engine().undo_len(), undo0 + 1);
        assert!(h.session.state().brush.diameter > 80.0, "paired Size updated: {}", h.session.state().brush.diameter);
        let flow = h.session.state().tool_settings.iter().find(|f| f.id == "flow").unwrap().value;
        assert!(flow < 0.7, "paired Strength updated: {flow}");
    }

    for neg in ["unheld", "unrelated_rail", "button_in_more", "in_palm_zone", "ignore_fingers"] {
        let ignore = neg == "ignore_fingers";
        let (mut h, mut r) = setup_sketch(ctk::DrawingHand::Right, ignore);
        open_more(&mut h, &mut r);
        let pop_bounds = {
            let b = h.build();
            let pop = b.scene.hit_regions.popover().expect("More popover");
            b.scene.hit_regions.surface_bounds(pop.id).expect("More bounds")
        };
        let (sz_tr, _) = find_more_slider(&h, "size");
        let sz_pt = ReproHarness::center(sz_tr);
        let pen_pt = if neg == "in_palm_zone" {
            [sz_pt[0] - 40.0, pop_bounds.y - 20.0]
        } else {
            [1210.0, 600.0]
        };
        match neg {
            "unheld" => {}
            "unrelated_rail" => {
                let rail_rect = {
                    let layout = h.host.latest_layout();
                    layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
                        Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarStrength(_), .. })) => Some(*rect),
                        _ => None,
                    }).expect("toolbar strength rail")
                };
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, ReproHarness::center(rail_rect), (vp, 1.0), 10 * MS);
            }
            "button_in_more" => {
                let btn = a11y_rect(&mut h, "settings-bar-reset").expect("More Reset button");
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, ReproHarness::center(btn), (vp, 1.0), 10 * MS);
            }
            "in_palm_zone" | "ignore_fingers" => {
                let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, sz_pt, (vp, 1.0), 10 * MS);
            }
            _ => unreachable!(),
        }
        let (d, _) = r.pen(&mut h.host, PenPhase::Down, pen_pt, right_tilt, (vp, 1.0), 40 * MS);
        let (u, _) = r.pen(&mut h.host, PenPhase::Up, pen_pt, right_tilt, (vp, 1.0), 60 * MS);
        assert_eq!(feed_paper(&mut h, &d) + feed_paper(&mut h, &u), 0, "{neg}: must dismiss More without painting");
        assert!(h.build().scene.hit_regions.popover().is_none(), "{neg}: More dismissed");
    }

    for use_number in [false, true] {
        let case = format!("liquify adjust num={use_number}");
        let (mut h, mut r) = setup_sketch(ctk::DrawingHand::Right, false);
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Liquify });
        let scene = h.build();
        r.sync(scene.scene.hit_regions);

        let settle_stroke = |h: &mut ReproHarness| {
            for step in 1..=40 {
                let t = h.now + step * 16 * MS;
                let _ = h.session.frame(t, t + 16 * MS).unwrap();
                if !h.session.engine().has_active_stroke() { break; }
            }
        };

        h.now = 10 * MS;
        let (d0, _) = r.pen(&mut h.host, PenPhase::Down, [1100.0, 500.0], right_tilt, (vp, 1.0), 10 * MS);
        assert_eq!(feed_paper(&mut h, &d0), 1);
        h.now = 30 * MS;
        let (m0, _) = r.pen(&mut h.host, PenPhase::Move, [788.0, 500.0], right_tilt, (vp, 1.0), 30 * MS);
        assert_eq!(feed_paper(&mut h, &m0), 1);
        h.now = 50 * MS;
        let (u0, _) = r.pen(&mut h.host, PenPhase::Up, [788.0, 500.0], right_tilt, (vp, 1.0), 50 * MS);
        assert_eq!(feed_paper(&mut h, &u0), 1);
        settle_stroke(&mut h);
        h.publish();
        let undo_after_push = h.session.engine().undo_len();
        assert!(undo_after_push >= 1, "{case}: initial Push committed");

        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::LiquifyAdjust });
        open_more(&mut h, &mut r);

        let (start_pt, moved_pt, late_pt) = if use_number {
            let nr = find_more_number(&h, "liquify_amount");
            let c = ReproHarness::center(nr);
            (c, [c[0], c[1] + 65.0], [c[0], c[1] + 130.0])
        } else {
            let (tr, num) = find_more_slider(&h, "liquify_amount");
            let cur = h.session.state().tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
            let f0 = crate::panel_ctx::resolve_slider_fill_and_text(&num, cur).0.clamp(0.05, 0.95);
            let s = [tr.x + tr.width * f0, tr.y + tr.height * 0.5];
            (s, [s[0] - 31.0, s[1]], [tr.x + tr.width * 0.1, s[1]])
        };
        let amt_initial = h.session.state().tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Down, start_pt, (vp, 1.0), 120 * MS);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, moved_pt, (vp, 1.0), 140 * MS);
        let amt_before_pen = h.session.state().tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
        assert!((amt_before_pen - amt_initial).abs() > 0.05, "{case}: Amount changed before pen Down ({amt_initial} -> {amt_before_pen})");
        assert_eq!(h.session.engine().undo_len(), undo_after_push, "{case}: held Amount not yet committed before pen Down");

        h.now = 180 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [1088.0, 660.0], right_tilt, (vp, 1.0), 180 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1, "{case}: pen Down reaches paper while holding Amount in More");
        assert_eq!(h.session.engine().undo_len(), undo_after_push + 1, "{case}: changed Amount committed at pen Down");
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Move, late_pt, (vp, 1.0), 190 * MS);
        let amt_after_late_move = h.session.state().tool_settings.iter().find(|f| f.id == "liquify_amount").map(|f| f.value);
        assert!(amt_after_late_move.is_none_or(|v| (v - amt_before_pen).abs() < 1e-3),
            "{case}: retired Amount contact must not move Amount after pen Down ({amt_before_pen} -> {amt_after_late_move:?})");
        h.now = 200 * MS;
        let (m1, _) = r.pen(&mut h.host, PenPhase::Move, [776.0, 660.0], right_tilt, (vp, 1.0), 200 * MS);
        assert_eq!(feed_paper(&mut h, &m1), 1);
        h.now = 220 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [776.0, 660.0], right_tilt, (vp, 1.0), 220 * MS);
        assert_eq!(feed_paper(&mut h, &u1), 1);
        settle_stroke(&mut h);
        let _ = routed_touch(&mut h, &mut r, 1, PointerPhase::Up, late_pt, (vp, 1.0), 240 * MS);
        assert_eq!(h.session.engine().undo_len(), undo_after_push + 2, "{case}: prior Amount edit + new Push are two separate commits");
        assert!(!h.host.has_pointer_capture());
    }
}

#[test]
fn a_held_document_dial_finishes_at_pen_down_and_commits_separately() {
    use ctk_runtime::router::PenPhase;
    use layer_ui::Panel;
    use layer_ui::parameter_pad::ParameterDialGeometry;

    let vp = DESKTOP_PAIR_VP;
    let left_tilt = [-0.35, 0.0];

    let dispatch_outcome = |h: &mut ReproHarness, out: crate::UiEventOutcome| -> (Vec<String>, Vec<bool>) {
        let mut errs = Vec::new();
        let mut admitted = Vec::new();
        for op in out.ops {
            if let crate::AppOutputOp::Action(cmd) = op {
                match cmd {
                    crate::SessionCommand::Ui { action, .. } => match h.session.dispatch_user_action(action) {
                        Ok(ch) => admitted.push(ch.control_admitted),
                        Err(e) => errs.push(e),
                    },
                    crate::SessionCommand::Proof(action) => match layer_ui::proof_panel::apply(&mut h.session, action) {
                        Ok(ch) => admitted.push(ch.control_admitted),
                        Err(e) => errs.push(format!("{e:?}")),
                    },
                    _ => {}
                }
            }
        }
        h.publish();
        (errs, admitted)
    };
    let send_touch = |h: &mut ReproHarness, r: &mut crate::tests::TestRouter, slot: i32, phase: PointerPhase, pos: [f32; 2], t: u64| {
        h.now = t;
        let out = r.touch(&mut h.host, slot, phase, pos, (vp, 1.0), t);
        dispatch_outcome(h, out)
    };
    let hold_shift = |h: &mut ReproHarness| {
        h.session.input(layer_ui::UiInput::Key {
            key: "Shift_L".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: layer_ui::Modifiers::default(),
            editing: false,
            divider: None,
        }).unwrap();
        assert_eq!(h.session.navigation_mode(), Some(layer_ui::NavigationMode::StraightLine));
    };
    let setup_proof = || -> (Box<ReproHarness>, Box<crate::tests::TestRouter>, ctk_scene::Rect, ParameterDialGeometry) {
        let mut h = Box::new(make_live_proof_sdr_harness());
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::FillView });
        let scene = h.build();
        let (dial_r, dial_sz) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((Panel::Proof, PanelPart::ProofDial { size, .. })) => Some((*r, size)),
            _ => None,
        }).expect("Proof SDR dial");
        let geom = ParameterDialGeometry::new(dial_sz).expect("Proof dial geometry");
        let mut r = Box::new(crate::tests::TestRouter::new());
        r.set_layout(vp, 1.0);
        r.set_palm(ctk::DrawingHand::Left, false);
        r.sync(scene.scene.hit_regions);
        (h, r, dial_r, geom)
    };
    let setup_paper = || -> (Box<ReproHarness>, Box<crate::tests::TestRouter>, ctk_scene::Rect) {
        let mut h = Box::new(ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator));
        h.dispatch_and_publish(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        h.dispatch_and_publish(UiAction::SetBrushSize { value: 8.0 });
        h.dispatch_and_publish(UiAction::SetBrushStrength { value: 1.0 });
        h.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } }]);
        h.dispatch_and_publish(UiAction::Customize {
            action: layer_ui::CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: true },
        });
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Properties) {
            h.dispatch_and_publish(UiAction::SelectPanelTab { group, panel: Panel::Properties });
        }
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::FillView });
        sync_repro_host(&mut h);
        let scene = h.build();
        let dial_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::NumericDial { id: crate::SliderId::LayerProperty { key, .. }, .. })) if key == "light" => Some(*r),
            _ => None,
        }).expect("Paper light NumericDial");
        let mut r = Box::new(crate::tests::TestRouter::new());
        r.set_layout(vp, 1.0);
        r.set_palm(ctk::DrawingHand::Left, false);
        r.sync(scene.scene.hit_regions);
        (h, r, dial_r)
    };
    let paper_light = |h: &ReproHarness| -> f32 {
        h.session.state().layer_properties.controls.iter().find_map(|c| {
            (c.key == "light").then_some(match c.value { layer_core::EffectValue::Number(v) => v, _ => -1.0 })
        }).expect("paper light value")
    };
    let world = |r: ctk_scene::Rect, pt: [f32; 2]| [r.x + pt[0], r.y + pt[1]];

    fn run_dial_journey<V: Copy + std::fmt::Debug>(
        case: &str,
        (mut h, mut r): (Box<ReproHarness>, Box<crate::tests::TestRouter>),
        (start_pt, mid_pt, end_pt, pen_start): ([f32; 2], [f32; 2], [f32; 2], [f32; 2]),
        (move_first, pen_lifts_first, shift_line): (bool, bool, bool),
        (send_touch, hold_shift): (
            &impl Fn(&mut ReproHarness, &mut crate::tests::TestRouter, i32, PointerPhase, [f32; 2], u64) -> (Vec<String>, Vec<bool>),
            &impl Fn(&mut ReproHarness),
        ),
        (read_val, same_val, check_mid): (
            impl Fn(&ReproHarness) -> V,
            impl Fn(V, V) -> bool,
            impl Fn(&str, V, V),
        ),
    ) {
        let (vp, left_tilt) = (DESKTOP_PAIR_VP, [-0.35, 0.0]);
        let orig = read_val(&h);
        if shift_line { hold_shift(&mut h); }
        h.session.engine().recording.lock().unwrap().start(case).unwrap();
        let undo0 = h.session.engine().undo_len();

        if move_first {
            let (e1, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Down, start_pt, 10 * MS);
            assert!(e1.is_empty(), "{case}: down errs {e1:?}");
            let (e2, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Move, mid_pt, 30 * MS);
            assert!(e2.is_empty(), "{case}: mid errs {e2:?}");
        } else {
            let (e1, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Down, mid_pt, 10 * MS);
            assert!(e1.is_empty(), "{case}: rest down errs {e1:?}");
        }
        let at_down = read_val(&h);
        check_mid(case, orig, at_down);
        assert_eq!(h.session.engine().undo_len(), undo0, "{case}: dial not yet committed before pen Down");

        let pen_t = if move_first { 50 * MS } else { 220 * MS };
        h.now = pen_t;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, pen_start, left_tilt, (vp, 1.0), pen_t);
        assert_eq!(feed_paper(&mut h, &d1), 1, "{case}: first pen Down reaches paper");
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "{case}: dial committed at pen Down");
        assert!(same_val(read_val(&h), at_down), "{case}: committed value matches pre-landing ({:?} vs {at_down:?})", read_val(&h));
        assert!(h.session.state().notice.is_none(), "{case}: no notice at landing: {:?}", h.session.state().notice);
        if !pen_lifts_first {
            h.publish();
            assert!(h.snap.controls.active_contacts.is_empty(), "{case}: dial contact retired in published snapshot");
        }

        h.now = pen_t + 16 * MS;
        let (m1, _) = r.pen(&mut h.host, PenPhase::Move, [pen_start[0] - 54.0, pen_start[1] - 12.0], left_tilt, (vp, 1.0), pen_t + 16 * MS);
        assert_eq!(feed_paper(&mut h, &m1), 1);
        let (em, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Move, end_pt, pen_t + 24 * MS);
        assert!(em.is_empty(), "{case}: post-landing dial Move errs {em:?}");
        assert!(same_val(read_val(&h), at_down), "{case}: post-landing dial Move must not alter committed value");

        let p1_up = [pen_start[0] - 110.0, pen_start[1] - 24.0];
        if pen_lifts_first {
            h.now = pen_t + 36 * MS;
            let (u1, _) = r.pen(&mut h.host, PenPhase::Up, p1_up, left_tilt, (vp, 1.0), pen_t + 36 * MS);
            assert_eq!(feed_paper(&mut h, &u1), 1);
            let (eu, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Up, end_pt, pen_t + 46 * MS);
            assert!(eu.is_empty(), "{case}: finger Up while raster pending must not error: {eu:?}");
            assert!(h.session.state().notice.is_none(), "{case}: no notice on finger Up: {:?}", h.session.state().notice);
            let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        } else {
            let (eu, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Up, end_pt, pen_t + 36 * MS);
            assert!(eu.is_empty(), "{case}: finger Up errs: {eu:?}");
            assert!(h.session.state().notice.is_none(), "{case}: no notice on finger Up: {:?}", h.session.state().notice);
            h.now = pen_t + 46 * MS;
            let (u1, _) = r.pen(&mut h.host, PenPhase::Up, p1_up, left_tilt, (vp, 1.0), pen_t + 46 * MS);
            assert_eq!(feed_paper(&mut h, &u1), 1);
            let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        }
        assert!(same_val(read_val(&h), at_down), "{case}: value preserved through lift");
        assert_eq!(h.session.engine().undo_len(), undo0 + 2, "{case}: dial + first stroke committed");
        assert!(!h.host.has_pointer_capture(), "{case}: no stuck capture");

        let s2_t = h.now + 80 * MS;
        h.now = s2_t;
        let (d2, _) = r.pen(&mut h.host, PenPhase::Down, pen_start, left_tilt, (vp, 1.0), s2_t);
        assert_eq!(feed_paper(&mut h, &d2), 1, "{case}: immediate second stroke starts");
        h.now = s2_t + 16 * MS;
        let (m2, _) = r.pen(&mut h.host, PenPhase::Move, [pen_start[0] - 160.0, pen_start[1] + 10.0], left_tilt, (vp, 1.0), s2_t + 16 * MS);
        assert_eq!(feed_paper(&mut h, &m2), 1);
        h.now = s2_t + 32 * MS;
        let (u2, _) = r.pen(&mut h.host, PenPhase::Up, [pen_start[0] - 220.0, pen_start[1] + 24.0], left_tilt, (vp, 1.0), s2_t + 32 * MS);
        assert_eq!(feed_paper(&mut h, &u2), 1);
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        assert_eq!(h.session.engine().undo_len(), undo0 + 3, "{case}: dial + two strokes committed");
        h.session.engine().recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_two_whole_strokes(&h, case);

        for (step, expected_undo) in [("second stroke", undo0 + 2), ("first stroke", undo0 + 1)] {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Undo });
            assert_eq!(h.session.engine().undo_len(), expected_undo, "{case}: Undo {step}");
            assert!(same_val(read_val(&h), at_down), "{case}: dial value stays after Undo {step}");
        }
        h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Undo });
        assert_eq!(h.session.engine().undo_len(), undo0, "{case}: Undo dial edit");
        assert!(same_val(read_val(&h), orig), "{case}: dial Undo restored original ({:?} vs {orig:?})", read_val(&h));
    }

    fn run_cancel_and_nonreal<V: Copy + std::fmt::Debug>(
        label: &str,
        (mut h, mut r): (Box<ReproHarness>, Box<crate::tests::TestRouter>),
        (start_pt, mid_pt, end_pt, pen_pt): ([f32; 2], [f32; 2], [f32; 2], [f32; 2]),
        send_touch: &impl Fn(&mut ReproHarness, &mut crate::tests::TestRouter, i32, PointerPhase, [f32; 2], u64) -> (Vec<String>, Vec<bool>),
        (read_val, same_val, check_end): (
            impl Fn(&ReproHarness) -> V,
            impl Fn(V, V) -> bool,
            impl Fn(V),
        ),
    ) {
        let orig = read_val(&h);
        let undo0 = h.session.engine().undo_len();
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Down, start_pt, 10 * MS);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, mid_pt, 20 * MS);
        let cid = *h.snap.controls.active_contacts.first().expect("active contact");
        h.session.dispatch_user_action(layer_ui::ControlInput::cancel(cid)).unwrap();
        h.publish();
        assert!(same_val(read_val(&h), orig), "{label}: cancel before landing restores original");
        assert_eq!(h.session.engine().undo_len(), undo0);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Up, mid_pt, 30 * MS);
        assert!(same_val(read_val(&h), orig));
        assert_eq!(h.session.engine().undo_len(), undo0);

        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Down, start_pt, 40 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Move, mid_pt, 50 * MS);
        let make_pen = |h: &mut ReproHarness, pos: [f32; 2], flags: layer_engine::SampleFlags, t: u64| {
            h.seq += 1;
            layer_engine::PenEvent {
                surface_position: layer_core::Point { x: pos[0], y: pos[1] },
                pressure: 1.0,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                timestamp_ns: t,
                sequence: h.seq,
                device_id: 99,
                tool: layer_engine::ToolKind::Pen,
                phase: layer_engine::PenPhase::Down,
                flags,
                view_revision: h.session.state().camera.revision,
            }
        };
        for (pos, flags, t) in [
            (pen_pt, layer_engine::SampleFlags(layer_engine::SampleFlags::PRIMARY.0 | layer_engine::SampleFlags::PREDICTED.0), 60 * MS),
            (pen_pt, layer_engine::SampleFlags(layer_engine::SampleFlags::PRIMARY.0 | layer_engine::SampleFlags::CORRECTION.0), 65 * MS),
            ([f32::NAN, pen_pt[1]], layer_engine::SampleFlags::PRIMARY, 70 * MS),
        ] {
            let ev = make_pen(&mut h, pos, flags, t);
            h.session.pen(ev);
        }
        assert_eq!(h.session.engine().undo_len(), undo0, "{label}: predicted, correction and non-finite Down must not retire dial");
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Move, end_pt, 80 * MS);
        check_end(read_val(&h));
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Up, end_pt, 90 * MS);
        assert_eq!(h.session.engine().undo_len(), undo0 + 1);
    }

    #[derive(Clone, Copy)]
    enum ProofTarget { UpperArc, LowerArc, Center }

    for (target, move_first, pen_lifts_first, shift_line) in [
        (ProofTarget::UpperArc, true, true, false),
        (ProofTarget::UpperArc, true, false, false),
        (ProofTarget::UpperArc, false, true, false),
        (ProofTarget::UpperArc, true, true, true),
        (ProofTarget::LowerArc, true, true, false),
        (ProofTarget::Center, true, true, false),
    ] {
        let case = format!("proof target={} move={move_first} plf={pen_lifts_first} shift={shift_line}", match target {
            ProofTarget::UpperArc => "upper",
            ProofTarget::LowerArc => "lower",
            ProofTarget::Center => "center",
        });
        let (h, r, dr, g) = setup_proof();
        let (start_pt, mid_pt, end_pt) = match target {
            ProofTarget::UpperArc => (world(dr, g.arcs[0].point(0.35)), world(dr, g.arcs[0].point(0.45)), world(dr, g.arcs[0].point(0.64))),
            ProofTarget::LowerArc => (world(dr, g.arcs[1].point(0.15)), world(dr, g.arcs[1].point(0.48)), world(dr, g.arcs[1].point(0.64))),
            ProofTarget::Center => (world(dr, g.field.center), world(dr, g.field.disc_marker([0.65, 0.60])), world(dr, g.field.disc_marker([0.80, 0.75]))),
        };
        run_dial_journey(
            &case, (h, r), (start_pt, mid_pt, end_pt, [dr.x - 280.0, dr.y + dr.height * 0.5]),
            (move_first, pen_lifts_first, shift_line), (&send_touch, &hold_shift),
            (
                |h| h.session.effective_sdr_rendition(),
                |a, b| a == b,
                |c, orig, mid| {
                    if matches!(target, ProofTarget::UpperArc) {
                        assert!((mid.exposure - (-0.20)).abs() < 0.04, "{c}: mid exposure ~ -0.20, got {}", mid.exposure);
                    } else {
                        assert_ne!(mid, orig, "{c}: dial moved before pen Down");
                    }
                },
            ),
        );
    }

    for (move_first, pen_lifts_first, shift_line) in [
        (true, true, false),
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        let case = format!("paper move={move_first} plf={pen_lifts_first} shift={shift_line}");
        let (h, r, dr) = setup_paper();
        let c = ReproHarness::center(dr);
        let rad = dr.width.min(dr.height) * 0.35;
        run_dial_journey(
            &case, (h, r), ([c[0] + rad, c[1]], [c[0], c[1] - rad], [c[0] - rad, c[1]], [dr.x - 280.0, dr.y + dr.height * 0.5]),
            (move_first, pen_lifts_first, shift_line), (&send_touch, &hold_shift),
            (
                paper_light,
                |a, b| (a - b).abs() < 1e-3,
                |c, _, mid| assert!((mid - 270.0).abs() < 2.0, "{c}: mid light ~ 270, got {mid}"),
            ),
        );
    }

    {
        let (mut h, mut r, dr, g) = setup_proof();
        let orig = h.session.effective_sdr_rendition();
        let undo0 = h.session.engine().undo_len();
        let zero_pt = world(dr, g.arcs[0].point(0.5));
        let end_pt = world(dr, g.arcs[0].point(0.75));
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Down, zero_pt, 10 * MS);
        h.now = 220 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [dr.x - 140.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 220 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1);
        assert_eq!(h.session.engine().undo_len(), undo0, "unchanged resting Proof Down must add zero dial Undo");
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, end_pt, 240 * MS);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Up, end_pt, 250 * MS);
        assert_eq!(h.session.effective_sdr_rendition(), orig);
        h.now = 260 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [dr.x - 140.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 260 * MS);
        let _ = feed_paper(&mut h, &u1);
    }

    {
        let (mut h, mut r, dr, g) = setup_proof();
        let size_rail = h.host.latest_layout().hits.iter().find_map(|(rect, hit)| match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), track_offset, .. })) => Some(track_offset.translate(rect.x, rect.y)),
            _ => None,
        }).expect("left toolbar Size rail");
        let sz_start = [size_rail.x + size_rail.width * 0.5, size_rail.y + size_rail.height * 0.8];
        let sz_mid = [size_rail.x + size_rail.width * 0.5, size_rail.y + size_rail.height * 0.5];
        let sz_end = [size_rail.x + size_rail.width * 0.5, size_rail.y + size_rail.height * 0.25];
        let (dial_start, dial_mid, dial_end) = (world(dr, g.arcs[0].point(0.35)), world(dr, g.arcs[0].point(0.45)), world(dr, g.arcs[0].point(0.64)));
        let undo0 = h.session.engine().undo_len();
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Down, dial_start, 10 * MS);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, dial_mid, 20 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Down, sz_start, 25 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Move, sz_mid, 35 * MS);
        let (exp_mid, sz_before_pen) = (h.session.effective_sdr_rendition().exposure, h.session.state().brush.diameter);
        h.now = 50 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [800.0, 450.0], left_tilt, (vp, 1.0), 50 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1);
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "Proof dial committed at landing while Size held");
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, dial_end, 65 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Move, sz_end, 70 * MS);
        assert!((h.session.effective_sdr_rendition().exposure - exp_mid).abs() < 1e-4, "Proof dial stayed at pre-landing value");
        assert!(h.session.state().brush.diameter > sz_before_pen + 10.0, "Size rail stayed live after pen Down");
        h.now = 80 * MS;
        let (m1, _) = r.pen(&mut h.host, PenPhase::Move, [740.0, 450.0], left_tilt, (vp, 1.0), 80 * MS);
        assert_eq!(feed_paper(&mut h, &m1), 1);
        h.now = 95 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [700.0, 450.0], left_tilt, (vp, 1.0), 95 * MS);
        assert_eq!(feed_paper(&mut h, &u1), 1);
        assert!(send_touch(&mut h, &mut r, 1, PointerPhase::Up, dial_end, 105 * MS).0.is_empty());
        assert!(send_touch(&mut h, &mut r, 2, PointerPhase::Up, sz_end, 110 * MS).0.is_empty());
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        assert_eq!(h.session.engine().undo_len(), undo0 + 2);
        assert!(!h.host.has_pointer_capture());
    }

    {
        let (mut h, mut r, dr, g) = setup_proof();
        let undo0 = h.session.engine().undo_len();
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Down, world(dr, g.arcs[0].point(0.35)), 10 * MS);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, world(dr, g.arcs[0].point(0.45)), 25 * MS);
        let exp_mid = h.session.effective_sdr_rendition().exposure;
        h.now = 45 * MS;
        let (d1, _) = r.pen_with_tool(&mut h.host, (layer_engine::ToolKind::Eraser, PenPhase::Down), [dr.x - 140.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 45 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1, "eraser end reaches paper");
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "eraser end Down commits Proof dial");
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, world(dr, g.arcs[0].point(0.75)), 55 * MS);
        assert!((h.session.effective_sdr_rendition().exposure - exp_mid).abs() < 1e-4, "eraser end retired Proof contact");
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Up, world(dr, g.arcs[0].point(0.75)), 65 * MS);
    }

    {
        let (mut h, mut r, dr) = setup_paper();
        let (_, tr_sz, num_sz) = find_tool_panel_slider(&h, "size");
        let (p_sz40, p_sz140) = (slider_point_for(tr_sz, &num_sz, 40.0), slider_point_for(tr_sz, &num_sz, 140.0));
        let c = ReproHarness::center(dr);
        let rad = dr.width.min(dr.height) * 0.35;
        let undo0 = h.session.engine().undo_len();
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Down, [c[0] + rad, c[1]], 10 * MS);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, [c[0], c[1] - rad], 20 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Down, p_sz40, 25 * MS);
        let sz_before = h.session.state().brush.diameter;
        h.now = 45 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [800.0, 450.0], left_tilt, (vp, 1.0), 45 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1);
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "Paper light committed while Size held");
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Move, [c[0] - rad, c[1]], 60 * MS);
        let _ = send_touch(&mut h, &mut r, 2, PointerPhase::Move, p_sz140, 65 * MS);
        assert!((paper_light(&h) - 270.0).abs() < 2.0, "Paper light stayed at 270");
        assert!(h.session.state().brush.diameter > sz_before + 30.0, "Size kept moving concurrently with Paper");
        h.now = 80 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [760.0, 450.0], left_tilt, (vp, 1.0), 80 * MS);
        let _ = feed_paper(&mut h, &u1);
        assert!(send_touch(&mut h, &mut r, 1, PointerPhase::Up, [c[0] - rad, c[1]], 90 * MS).0.is_empty());
        assert!(send_touch(&mut h, &mut r, 2, PointerPhase::Up, p_sz140, 95 * MS).0.is_empty());
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        assert!(!h.host.has_pointer_capture());
    }

    {
        let (mut h, mut r, dr, g) = setup_proof();
        let orig = h.session.effective_sdr_rendition();
        let undo0 = h.session.engine().undo_len();
        h.now = 10 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [dr.x - 140.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 10 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1);
        let (pe_d, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Down, world(dr, g.arcs[0].point(0.35)), 25 * MS);
        let (pe_m, _) = send_touch(&mut h, &mut r, 1, PointerPhase::Move, world(dr, g.arcs[0].point(0.75)), 30 * MS);
        let pe: Vec<_> = pe_d.into_iter().chain(pe_m).collect();
        assert!(pe.iter().any(|e| e.contains("CanvasInteraction")), "pen-first Proof must refuse with CanvasInteraction: {pe:?}");
        assert_eq!(h.session.effective_sdr_rendition(), orig);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Up, world(dr, g.arcs[0].point(0.75)), 35 * MS);
        h.now = 45 * MS;
        let (m1, _) = r.pen(&mut h.host, PenPhase::Move, [dr.x - 200.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 45 * MS);
        assert_eq!(feed_paper(&mut h, &m1), 1);
        h.now = 60 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [dr.x - 200.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 60 * MS);
        assert_eq!(feed_paper(&mut h, &u1), 1);
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "pen-first Proof leaves only stroke Undo");
    }

    {
        let (mut h, mut r, dr) = setup_paper();
        let orig = paper_light(&h);
        let c = ReproHarness::center(dr);
        let rad = dr.width.min(dr.height) * 0.35;
        let undo0 = h.session.engine().undo_len();
        h.now = 10 * MS;
        let (d1, _) = r.pen(&mut h.host, PenPhase::Down, [dr.x - 280.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 10 * MS);
        assert_eq!(feed_paper(&mut h, &d1), 1);
        let (pe_d, adm_d) = send_touch(&mut h, &mut r, 1, PointerPhase::Down, [c[0] + rad, c[1]], 25 * MS);
        let (pe_m, adm_m) = send_touch(&mut h, &mut r, 1, PointerPhase::Move, [c[0], c[1] - rad], 30 * MS);
        let adm: Vec<_> = adm_d.into_iter().chain(adm_m).collect();
        assert!(!pe_d.is_empty() || !pe_m.is_empty() || (!adm.is_empty() && adm.iter().all(|a| !a)), "pen-first Paper must be refused");
        assert!((paper_light(&h) - orig).abs() < 1e-3);
        let _ = send_touch(&mut h, &mut r, 1, PointerPhase::Up, [c[0], c[1] - rad], 35 * MS);
        h.now = 45 * MS;
        let (m1, _) = r.pen(&mut h.host, PenPhase::Move, [dr.x - 340.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 45 * MS);
        assert_eq!(feed_paper(&mut h, &m1), 1);
        h.now = 60 * MS;
        let (u1, _) = r.pen(&mut h.host, PenPhase::Up, [dr.x - 340.0, dr.y + dr.height * 0.5], left_tilt, (vp, 1.0), 60 * MS);
        assert_eq!(feed_paper(&mut h, &u1), 1);
        let _ = h.session.frame(h.now + 50 * MS, h.now + 66 * MS).unwrap();
        assert_eq!(h.session.engine().undo_len(), undo0 + 1, "pen-first Paper leaves only stroke Undo");
    }

    let (h, r, dr, g) = setup_proof();
    run_cancel_and_nonreal(
        "proof", (h, r),
        (world(dr, g.arcs[0].point(0.35)), world(dr, g.arcs[0].point(0.45)), world(dr, g.arcs[0].point(0.75)), [dr.x - 140.0, dr.y + 40.0]),
        &send_touch,
        (|h| h.session.effective_sdr_rendition(), |a, b| a == b, |v| assert!((v.exposure - 1.0).abs() < 0.05, "Proof stayed open after non-real Downs")),
    );

    let (h, r, dr) = setup_paper();
    let c = ReproHarness::center(dr);
    let rad = dr.width.min(dr.height) * 0.35;
    run_cancel_and_nonreal(
        "paper", (h, r),
        ([c[0] + rad, c[1]], [c[0], c[1] - rad], [c[0] - rad, c[1]], [dr.x - 140.0, dr.y + 40.0]),
        &send_touch,
        (paper_light, |a, b| (a - b).abs() < 1e-3, |v| assert!((v - 180.0).abs() < 2.0, "Paper stayed open after non-real Downs")),
    );
}

#[test]
fn two_sliders_held_together_in_brush_settings_survive_undo_offer_revision_and_refuse_preset_switch() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;
    use layer_ui::BrushSettingsSection;
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let setup = || -> ReproHarness {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        for action in [
            UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 },
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Tip } },
            UiAction::SetToolSetting { id: "size".into(), value: 60.0 },
            UiAction::SetToolSetting { id: "roundness".into(), value: 0.28 },
        ] {
            h.dispatch_and_publish(action);
        }
        assert!(h.snap.brush_settings.as_ref().unwrap().can_undo, "brush Undo must be enabled");
        assert_eq!(h.session.engine().undo_len(), 0, "no stroke in document");
        h
    };
    let find_brush_slider = |h: &ReproHarness, id: &'static str| -> (ctk_scene::Rect, layer_ui::NumericControl) {
        let numeric = h.snap.brush_settings.as_ref().expect("brush settings")
            .row(id).unwrap_or_else(|| panic!("brush setting row {id}")).setting.numeric.clone();
        let layout = h.host.latest_layout();
        let rect = layout.hits.iter().find_map(|(r, hit)| {
            matches!(
                layout.parts.form_part(*hit),
                Some(FormPart { item: DialogItem::Brush(BrushItem::Setting(sid)), target: FormTarget::Slider }) if sid == id
            ).then_some(*r)
        }).unwrap_or_else(|| panic!("Brush Settings slider {id}"));
        (rect, numeric)
    };
    let target_angle = 86.0_f64.to_radians();

    #[derive(Clone, Copy, Debug)]
    enum Step { Down(u8), Sub(u8), Cross(u8), DispatchOne, DispatchToDown, Publish, Deliver, Present }

    let run_interleaving = |label: &str, hold_stroke: bool, same_tick: bool, expect_rev_bump: bool, steps: &[Step]| {
        let mut h = setup();
        h.present(1);
        if hold_stroke {
            h.session.frame(h.now, h.now).unwrap();
            pen_sample_in(&mut h, 1, layer_engine::PenPhase::Down, [100.0, 120.0]);
            h.session.frame(h.now, h.now).unwrap();
            h.publish();
            h.present(2);
            assert!(h.snap.brush_settings.as_ref().unwrap().can_undo, "{label}: brush Undo still enabled with held stroke");
        }
        let rev0 = h.snap.controls.surface_revision(ControlSurface::BrushSettings);
        let (sz_r, sz_num) = find_brush_slider(&h, "size");
        let (an_r, an_num) = find_brush_slider(&h, "angle");
        let sz0 = slider_point_for(sz_r, &sz_num, 60.0);
        let an0 = slider_point_for(an_r, &an_num, 0.0);
        let pt_for = |f: u8, dx: f32| if f == 0 { [an0[0] + dx, an0[1]] } else { [sz0[0] + dx, sz0[1]] };
        let tid_for = |f: u8| if f == 0 { 1u64 } else { 2u64 };

        let mut published = h.snap.clone();
        let mut saw_rev_bump = false;
        let mut delivered_queue: std::collections::VecDeque<Arc<UiSnapshot>> = std::collections::VecDeque::new();
        let mut dispatched_ack = h.acked_seq.unwrap_or(0);
        let mut published_ack = dispatched_ack;
        let mut down_ids: [Option<ContactId>; 2] = [None, None];
        let mut admitted_downs = Vec::new();
        let mut frame = 3u64;
        let dt = |same: bool| if same { 0 } else { 10 };

        let record_pending_downs = |pending: &[(u64, crate::SessionCommand)], down_ids: &mut [Option<ContactId>; 2]| {
            for (_, cmd) in pending {
                if let crate::SessionCommand::Ui { action: UiAction::Control { input: ControlInput::Down { id, action, .. } }, .. } = cmd {
                    match action.as_ref() {
                        UiAction::ToolSettingContact { id: sid, .. } if sid == "angle" => { down_ids[0] = Some(*id); }
                        UiAction::ToolSettingContact { id: sid, .. } if sid == "size" => { down_ids[1] = Some(*id); }
                        _ => {}
                    }
                }
            }
        };

        for (idx, &step) in steps.iter().enumerate() {
            let step_dt = if same_tick && idx > 0 { 0 } else { dt(false) };
            match step {
                Step::Down(f) => {
                    assert_eq!(h.send_touch(tid_for(f), PointerPhase::Down, pt_for(f, 0.0), step_dt), 0, "{label}: Down waits for slop");
                }
                Step::Sub(f) => {
                    assert_eq!(h.send_touch(tid_for(f), PointerPhase::Move, pt_for(f, 6.0), step_dt), 0, "{label}: sub-slop stays quiet");
                }
                Step::Cross(f) => {
                    assert!(h.send_touch(tid_for(f), PointerPhase::Move, pt_for(f, 11.0), step_dt) > 0, "{label}: crossing emits Down");
                    record_pending_downs(&h.pending, &mut down_ids);
                }
                Step::DispatchOne => {
                    if let Some((seq, maybe_down, admitted)) = h.dispatch_next_pending() {
                        dispatched_ack = dispatched_ack.max(seq);
                        if let Some(id) = maybe_down {
                            assert!(admitted, "{label}: Down {id:?} must be admitted");
                            admitted_downs.push(id);
                        }
                    }
                }
                Step::DispatchToDown => {
                    let mut got_down = false;
                    while let Some((seq, maybe_down, admitted)) = h.dispatch_next_pending() {
                        dispatched_ack = dispatched_ack.max(seq);
                        if let Some(id) = maybe_down {
                            assert!(admitted, "{label}: Down {id:?} must be admitted");
                            admitted_downs.push(id);
                            got_down = true;
                            break;
                        }
                    }
                    assert!(got_down, "{label}: expected queued Down");
                }
                Step::Publish => {
                    assert!(dispatched_ack > published_ack || published_ack == 0, "{label}: publish follows dispatch");
                    published = h.build_snapshot_from(&published, dispatched_ack);
                    if published.controls.surface_revision(ControlSurface::BrushSettings) != rev0 {
                        saw_rev_bump = true;
                    }
                    published_ack = dispatched_ack;
                    delivered_queue.push_back(published.clone());
                }
                Step::Deliver => {
                    let snap = delivered_queue.pop_front().expect("{label}: published snapshot to deliver");
                    let _ = h.deliver_snapshot(snap);
                }
                Step::Present => {
                    h.present(frame);
                    frame += 1;
                }
            }
        }
        if expect_rev_bump {
            assert!(saw_rev_bump, "{label}: Brush Settings offer revision must bump before second Down");
        }

        while let Some((seq, maybe_down, admitted)) = h.dispatch_next_pending() {
            dispatched_ack = dispatched_ack.max(seq);
            if let Some(id) = maybe_down {
                assert!(admitted, "{label}: trailing Down {id:?} must be admitted");
                admitted_downs.push(id);
            }
        }
        while let Some(snap) = delivered_queue.pop_front() {
            let _ = h.deliver_snapshot(snap);
        }
        if dispatched_ack > published_ack {
            published = h.build_snapshot_from(&published, dispatched_ack);
            let _ = h.deliver_snapshot(published.clone());
        }
        h.present(frame);
        frame += 1;

        let id_an = down_ids[0].unwrap_or_else(|| panic!("{label}: angle Down was not emitted"));
        let id_sz = down_ids[1].unwrap_or_else(|| panic!("{label}: size Down was not emitted"));
        assert!(admitted_downs.contains(&id_an) && admitted_downs.contains(&id_sz), "{label}: both Downs admitted");

        let an_end = slider_point_for(an_r, &an_num, target_angle);
        let sz_end = slider_point_for(sz_r, &sz_num, 185.0);
        assert!(h.send_touch(1, PointerPhase::Move, an_end, 16) > 0, "{label}: angle drag move");
        assert!(h.send_touch(2, PointerPhase::Move, sz_end, 16) > 0, "{label}: size drag move");
        while let Some((seq, _, _)) = h.dispatch_next_pending() {
            dispatched_ack = dispatched_ack.max(seq);
        }
        published = h.build_snapshot_from(&published, dispatched_ack);
        let _ = h.deliver_snapshot(published.clone());
        h.present(frame);
        frame += 1;

        assert_eq!(h.snap.controls.active_contacts.len(), 2, "{label}: two active contacts while held");
        assert!(h.snap.controls.active_contacts.contains(&id_an) && h.snap.controls.active_contacts.contains(&id_sz), "{label}: both IDs active");
        assert!((h.session.state().brush.diameter - 185.0).abs() < 4.0, "{label}: held size ~185, got {}", h.session.state().brush.diameter);
        assert!((h.session.engine().configured_brush().angle_radians - target_angle as f32).abs() < 0.08, "{label}: held angle ~86 deg, got {}", h.session.engine().configured_brush().angle_radians.to_degrees());

        let _ = h.send_touch(1, PointerPhase::Up, an_end, 16);
        let _ = h.send_touch(2, PointerPhase::Up, sz_end, 16);
        while let Some((seq, _, _)) = h.dispatch_next_pending() {
            dispatched_ack = dispatched_ack.max(seq);
        }
        published = h.build_snapshot_from(&published, dispatched_ack);
        let _ = h.deliver_snapshot(published.clone());
        h.present(frame);
        if hold_stroke {
            pen_sample_in(&mut h, 2, layer_engine::PenPhase::Move, [160.0, 120.0]);
            pen_sample_in(&mut h, 3, layer_engine::PenPhase::Up, [200.0, 120.0]);
            h.session.frame(h.now + 20 * MS, h.now + 20 * MS).unwrap();
        }

        assert!((h.session.state().brush.diameter - 185.0).abs() < 4.0, "{label}: persisted size ~185, got {}", h.session.state().brush.diameter);
        assert!((h.session.engine().configured_brush().angle_radians - target_angle as f32).abs() < 0.08, "{label}: persisted angle ~86 deg, got {}", h.session.engine().configured_brush().angle_radians.to_degrees());
        assert!(h.snap.controls.active_contacts.is_empty(), "{label}: both active contacts cleared after release");
        assert!(!h.host.has_pointer_capture(), "{label}: no leaked pointer capture");
        assert!(!h.host.has_active_drag(), "{label}: no leaked active drag");
    };

    for hold_stroke in [false, true] {
        for (a, b) in [(0u8, 1u8), (1u8, 0u8)] {
            for (d0, d1) in [(a, b), (b, a)] {
                let tag = format!("stroke={hold_stroke} phys={d0}{d1} cross={a}{b}");
                run_interleaving(&format!("{tag} withhold_rprime_until_b_matches"), hold_stroke, false, true, &[
                    Step::Down(d0), Step::Down(d1), Step::Sub(a), Step::Sub(b),
                    Step::Cross(a), Step::DispatchToDown, Step::Publish,
                    Step::Cross(b), Step::DispatchToDown, Step::Deliver, Step::Publish, Step::Deliver, Step::Present,
                ]);
                run_interleaving(&format!("{tag} withhold_rprime_same_tick"), hold_stroke, true, true, &[
                    Step::Down(d0), Step::Down(d1), Step::Sub(a), Step::Sub(b),
                    Step::Cross(a), Step::DispatchToDown, Step::Publish,
                    Step::Cross(b), Step::DispatchToDown, Step::Deliver, Step::Publish, Step::Deliver, Step::Present,
                ]);
                run_interleaving(&format!("{tag} dispatch_both_before_publish"), hold_stroke, false, false, &[
                    Step::Down(d0), Step::Down(d1), Step::Sub(a), Step::Sub(b),
                    Step::Cross(a), Step::Cross(b), Step::DispatchToDown, Step::DispatchToDown,
                    Step::Publish, Step::Deliver, Step::Present,
                ]);
                run_interleaving(&format!("{tag} split_after_each_command"), hold_stroke, false, true, &[
                    Step::Down(d0), Step::Down(d1), Step::Sub(a), Step::Sub(b),
                    Step::Cross(a), Step::Cross(b),
                    Step::DispatchOne, Step::Publish, Step::DispatchOne, Step::Publish,
                    Step::DispatchOne, Step::Publish, Step::Deliver, Step::Deliver, Step::Deliver, Step::Present,
                ]);
                run_interleaving(&format!("{tag} deliver_rprime_before_b"), hold_stroke, false, true, &[
                    Step::Down(d0), Step::Down(d1), Step::Sub(a), Step::Sub(b),
                    Step::Cross(a), Step::DispatchToDown, Step::Publish, Step::Deliver, Step::Present,
                    Step::Cross(b), Step::DispatchToDown, Step::Publish, Step::Deliver, Step::Present,
                ]);
            }
        }
    }

    let mut h = setup();
    h.present(1);
    let (sz_r, sz_num) = find_brush_slider(&h, "size");
    let sz0 = slider_point_for(sz_r, &sz_num, 60.0);
    let sz_end = slider_point_for(sz_r, &sz_num, 185.0);
    assert_eq!(h.send_touch(1, PointerPhase::Down, sz0, 10), 0);
    assert_eq!(h.send_touch(1, PointerPhase::Move, [sz0[0] + 6.0, sz0[1]], 16), 0);

    h.apply_user([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }]);
    h.present(2);
    let pencil_diam = h.session.state().brush.diameter;

    let _ = h.send_touch(1, PointerPhase::Move, sz_end, 16);
    assert!(
        h.pending.iter().all(|(_, c)| matches!(c, crate::SessionCommand::Ui { action: UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }, .. })),
        "preset switch must refuse pending Size drag without sending any control action: {:?}", h.pending
    );
    let _ = h.build();
    let size_node = OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting("size")), target: FormTarget::Slider }).node().expect("size slider node");
    let shown = h.host.build_accessibility_tree().nodes.into_iter()
        .find_map(|(id, node)| (id == size_node).then(|| node.numeric_value()).flatten())
        .expect("Brush Settings size slider numeric_value");
    assert!((shown as f32 - pencil_diam).abs() < 0.5, "refused Down must show no local value (shown={shown}, expected={pencil_diam})");
    assert_eq!(h.send_touch(1, PointerPhase::Up, sz_end, 16), 0);
    h.apply_pending_up_to(None);
    assert!(!h.host.has_active_drag(), "refused Down leaves no active drag after lift");
    assert!(!h.host.has_pointer_capture(), "refused Down leaves no pointer capture after lift");
    assert!((h.session.state().brush.diameter - pencil_diam).abs() < 0.5);
}

#[cfg(test)]
fn assert_two_sliders_across_offer_revision(in_canvas_bar: bool) {
    let target_angle = 86.0_f64.to_radians();
    let a11y_rect = |h: &mut ReproHarness, author: &str| -> Option<ctk_scene::Rect> {
        h.host.build_accessibility_tree().nodes.iter()
            .find(|(_, n)| n.author_id() == Some(author))
            .and_then(|(_, n)| n.bounds())
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    };
    let find_popover_slider = |h: &ReproHarness, id: &'static str| -> (ctk_scene::Rect, layer_ui::NumericControl, f32) {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(rect, owner, hit)| {
            if !matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBarPopover, _)) {
                return None;
            }
            match layout.parts.panel(*hit) {
                Some((_, PanelPart::Slider { id: crate::SliderId::ToolSetting(sid), track_offset, numeric, value, .. })) if *sid == *id =>
                    Some((track_offset.translate(rect.x, rect.y), numeric.clone(), value)),
                _ => None,
            }
        }).unwrap_or_else(|| panic!("SettingsBarPopover slider {id}"))
    };
    let find_panel_slider_val = |h: &ReproHarness, id: &'static str| -> f32 {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(_, owner, hit)| {
            if matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar | crate::hit::PanelSlot::SettingsBarPopover, _)) {
                return None;
            }
            match layout.parts.panel(*hit) {
                Some((layer_ui::Panel::ToolSettings, PanelPart::Slider { id: crate::SliderId::ToolSetting(sid), value, .. })) if *sid == *id => Some(value),
                _ => None,
            }
        }).unwrap_or_else(|| panic!("ToolSettings slider value {id}"))
    };

    let surface = if in_canvas_bar { ControlSurface::SettingsBar } else { ControlSurface::ToolPanel };
    let case = if in_canvas_bar { "canvas_bar" } else { "tool_panel" };
    let make_harness = || -> ReproHarness {
        let preset = if in_canvas_bar { WorkspacePreset::Painter } else { WorkspacePreset::Illustrator };
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 1200.0], preset);
        for action in [
            UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 },
            UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "angle".into() } },
            UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "roundness".into() } },
            UiAction::SetToolSetting { id: "size".into(), value: 60.0 },
            UiAction::SetToolSetting { id: "roundness".into(), value: 0.28 },
        ] {
            h.dispatch_and_publish(action);
        }
        if in_canvas_bar {
            if !h.session.state().workspace.layout.tool_settings_bar {
                h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
            }
            let _ = h.build();
            let more_r = a11y_rect(&mut h, "settings-bar-more").expect("settings-bar-more button");
            let center = ReproHarness::center(more_r);
            let _ = h.send_mouse(PointerPhase::Down, center, 10);
            let _ = h.send_mouse(PointerPhase::Up, center, 10);
            let scene = h.build();
            assert!(scene.scene.hit_regions.popover().is_some(), "canvas bar More popover open");
        }
        h
    };
    let slider_track = |h: &ReproHarness, id: &'static str| -> (ctk_scene::Rect, layer_ui::NumericControl) {
        if in_canvas_bar {
            let (tr, num, _) = find_popover_slider(h, id);
            (tr, num)
        } else {
            let (_, tr, num) = find_tool_panel_slider(h, id);
            (tr, num)
        }
    };

    let mut h = make_harness();
    h.present(1);
    let rev0 = h.snap.controls.surface_revision(surface);
    let (sz_r, sz_num) = slider_track(&h, "size");
    let (an_r, an_num) = slider_track(&h, "angle");
    let sz0 = slider_point_for(sz_r, &sz_num, 60.0);
    let an0 = slider_point_for(an_r, &an_num, 0.0);

    assert_eq!(h.send_touch(1, PointerPhase::Down, an0, 10), 0, "{case}: angle Down waits for slop");
    assert_eq!(h.send_touch(2, PointerPhase::Down, sz0, 10), 0, "{case}: size Down waits for slop");
    assert!(h.send_touch(1, PointerPhase::Move, [an0[0] + 10.0, an0[1]], 16) > 0, "{case}: angle crosses slop first");
    assert_eq!(h.send_touch(2, PointerPhase::Move, [sz0[0] + 7.0, sz0[1]], 16), 0, "{case}: size still under slop");
    h.apply_pending_up_to(None);
    h.dispatch_and_publish(UiAction::SetToolSetting { id: "roundness".into(), value: 1.0 });
    h.present(2);
    assert_ne!(
        h.snap.controls.surface_revision(surface), rev0,
        "{case}: clearing roundness reset dot must bump {surface:?} offer revision"
    );

    assert!(h.send_touch(2, PointerPhase::Move, [sz0[0] + 12.0, sz0[1]], 16) > 0, "{case}: late size drag admitted");
    let an_end = slider_point_for(an_r, &an_num, target_angle);
    let sz_end = slider_point_for(sz_r, &sz_num, 185.0);
    assert!(h.send_touch(1, PointerPhase::Move, an_end, 16) > 0);
    assert!(h.send_touch(2, PointerPhase::Move, sz_end, 16) > 0);
    h.apply_pending_up_to(None);
    h.present(3);

    assert_eq!(h.snap.controls.active_contacts.len(), 2, "{case}: two active contacts while held");
    assert!((h.session.state().brush.diameter - 185.0).abs() < 4.0, "{case}: held size ~185, got {}", h.session.state().brush.diameter);
    assert!((h.session.engine().configured_brush().angle_radians - target_angle as f32).abs() < 0.08, "{case}: held angle ~86 deg, got {}", h.session.engine().configured_brush().angle_radians.to_degrees());

    let _ = h.send_touch(1, PointerPhase::Up, an_end, 16);
    let _ = h.send_touch(2, PointerPhase::Up, sz_end, 16);
    h.apply_pending_up_to(None);
    h.present(4);

    assert!((h.session.state().brush.diameter - 185.0).abs() < 4.0, "{case}: persisted size ~185, got {}", h.session.state().brush.diameter);
    assert!((h.session.engine().configured_brush().angle_radians - target_angle as f32).abs() < 0.08, "{case}: persisted angle ~86 deg, got {}", h.session.engine().configured_brush().angle_radians.to_degrees());
    assert!(h.snap.controls.active_contacts.is_empty(), "{case}: active contacts cleared");
    assert!(!h.host.has_pointer_capture(), "{case}: no leaked pointer capture");

    let mut h = make_harness();
    h.present(1);
    let (sz_r, sz_num) = slider_track(&h, "size");
    let sz0 = slider_point_for(sz_r, &sz_num, 60.0);
    let sz_end = slider_point_for(sz_r, &sz_num, 185.0);
    assert_eq!(h.send_touch(1, PointerPhase::Down, sz0, 10), 0);
    assert_eq!(h.send_touch(1, PointerPhase::Move, [sz0[0] + 6.0, sz0[1]], 16), 0);

    h.apply_user([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }]);
    h.present(2);
    let pencil_diam = h.session.state().brush.diameter;

    assert_eq!(h.send_touch(1, PointerPhase::Move, sz_end, 16), 0, "{case}: preset switch must refuse pending Size drag");
    assert!(h.pending.is_empty());
    let scene = h.build();
    if in_canvas_bar && scene.scene.hit_regions.popover().is_none() {
        let more_r = a11y_rect(&mut h, "settings-bar-more").expect("settings-bar-more button");
        let center = ReproHarness::center(more_r);
        let _ = h.send_mouse(PointerPhase::Down, center, 10);
        let _ = h.send_mouse(PointerPhase::Up, center, 10);
        let _ = h.build();
    }
    let shown = if in_canvas_bar { find_popover_slider(&h, "size").2 } else { find_panel_slider_val(&h, "size") };
    assert!((shown - pencil_diam).abs() < 0.5, "{case}: refused Down must show no local value (shown={shown}, expected={pencil_diam})");
    assert_eq!(h.send_touch(1, PointerPhase::Up, sz_end, 16), 0);
    assert!(!h.host.has_active_drag(), "{case}: refused Down leaves no active drag after lift");
    assert!(!h.host.has_pointer_capture(), "{case}: refused Down leaves no pointer capture after lift");
    assert!((h.session.state().brush.diameter - pencil_diam).abs() < 0.5);
}

#[test]
fn two_sliders_held_together_in_tool_panel_survive_offer_revision_and_refuse_preset_switch() {
    assert_two_sliders_across_offer_revision(false);
}

#[test]
fn two_sliders_held_together_in_canvas_bar_survive_offer_revision_and_refuse_preset_switch() {
    assert_two_sliders_across_offer_revision(true);
}

#[test]
fn toolbar_size_a11y_increment_and_earlier_down_survive_second_tip_revision_bump() {
    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Painter);
    h.apply_user([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }]);
    let rev0 = h.snap.controls.surface_revision(ControlSurface::Toolbar).expect("toolbar offers");
    let early_ref = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).expect("toolbar size binding").edit;
    assert_eq!(early_ref.revision, rev0);

    h.apply_user([
        UiAction::Invoke { command: CommandId::EditBrush },
        UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::SecondTip } },
    ]);
    let normal_action = match &h.snap.brush_settings.as_deref().expect("brush settings open").choice("second_mode").expect("second_mode choice").option {
        ToolOption::Choice { items, .. } => items.iter().find(|i| {
            matches!(&i.action, UiAction::SetToolSetting { id, value } if id == "second_mode" && (*value - 1.0).abs() < 1e-4)
        }).expect("Normal second tip mode").action.clone(),
        _ => panic!("expected choice option for second_mode"),
    };
    let wrapped_normal = h.snap.controls.wrap_action(ControlSurface::BrushSettings, normal_action).expect("BrushSettings second_mode offer");
    h.apply_user([
        wrapped_normal,
        UiAction::BrushSettings { action: BrushSettingsAction::Close },
    ]);
    assert!(h.session.state().brush_settings.is_none());

    let rev1 = h.snap.controls.surface_revision(ControlSurface::Toolbar).expect("toolbar offers after second tip");
    assert_ne!(rev1, rev0, "switching second tip Off -> Normal must bump Toolbar offer revision");
    assert_eq!(
        h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).expect("surviving toolbar size binding").edit,
        early_ref,
        "surviving toolbar Size binding keeps its carried Down identity",
    );

    let slider_node = h.host.build_accessibility_tree().nodes.into_iter()
        .find_map(|(id, n)| n.author_id().is_some_and(|a| a.starts_with("toolbar-size-") && a.ends_with("-slider")).then_some(id))
        .expect("mounted toolbar Size slider a11y node");
    let size_before = h.session.state().brush.diameter;
    h.now += MS;
    let inc = h.host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Increment,
            target_tree: accesskit::TreeId::ROOT,
            target_node: slider_node,
            data: None,
        },
        h.now,
    );
    let inc_actions: Vec<_> = inc.into_ui_actions().collect();
    assert!(!inc_actions.is_empty(), "a11y Increment must emit toolbar Size action");
    h.apply_user(inc_actions);
    let size_after_inc = h.session.state().brush.diameter;
    assert!(size_after_inc > size_before, "a11y Increment must change session Size (before={size_before}, after={size_after_inc})");

    let target_size = (size_after_inc + 25.0).min(150.0);
    let id = cid(9, 1);
    let down = h.session.dispatch_user_action(ControlInput::down(
        early_ref,
        id,
        h.snap.phone_turn_generation,
        UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(target_size), gesture_id: 0 },
    )).unwrap();
    assert!(down.control_admitted, "earlier Down ref must still resolve after Toolbar revision bump");
    let up = h.session.dispatch_user_action(ControlInput::up(
        id,
        UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(target_size), gesture_id: 0 },
    )).unwrap();
    assert!(up.control_admitted);
    assert!((h.session.state().brush.diameter - target_size).abs() < 0.5, "earlier Down must update session Size to {target_size}, got {}", h.session.state().brush.diameter);
}

#[test]
fn layer_opacity_ref_breaks_on_layer_add_and_survives_same_layer_property_list_change() {
    let find_layers_opacity_slider = |h: &ReproHarness| -> (ctk_scene::Rect, layer_ui::NumericControl) {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(rect, _, hit)| match layout.parts.panel(*hit) {
            Some((layer_ui::Panel::Layers, PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), track_offset, numeric, .. })) => {
                Some((track_offset.translate(rect.x, rect.y), numeric.clone()))
            }
            _ => None,
        }).expect("Layers panel header opacity slider")
    };
    let find_layers_opacity_readout = |h: &ReproHarness| -> ctk_scene::Rect {
        let layout = h.host.latest_layout();
        layout.hits.iter_owned().find_map(|(rect, _, hit)| match layout.parts.panel(*hit) {
            Some((layer_ui::Panel::Layers, PanelPart::NumericReadout { id: crate::SliderId::LayerOpacity(_), .. })) => Some(*rect),
            _ => None,
        }).expect("Layers panel header opacity readout")
    };
    let layer_opacity = |h: &ReproHarness, id: u64| -> f32 {
        h.session.state().layers.iter().find(|l| l.id == id).expect("layer present").opacity
    };

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 1000.0], WorkspacePreset::Illustrator);
    h.present(1);
    let layer_a = h.session.state().layer_tools.editing_layer.as_ref().expect("layer A").id;
    let op_center = ReproHarness::center(find_layers_opacity_readout(&h));
    let op_gesture = |layer, phase, opacity| UiAction::Effect {
        action: EffectAction::Gesture { phase, action: Box::new(EffectAction::LayerOpacity { layer, opacity }) },
    };
    let old_ref = h.snap.controls.find_action(ControlSurface::LayerProperties, &op_gesture(layer_a, ContactPhase::Down, 1.0)).expect("layer A opacity offer");
    h.now += MS;
    let wheel_old: Vec<_> = h.host.scroll_event(op_center, [0.0, 1.0], h.now).into_ui_actions().collect();
    assert!(
        wheel_old.iter().any(|a| matches!(
            a,
            UiAction::Control { input: ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::LayerOpacity { layer, .. } } if *layer == layer_a)
        )),
        "wheel step over header opacity must emit Activate(LayerOpacity) for layer A, got {wheel_old:?}",
    );

    h.session.dispatch_user_action(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let prev_snap = h.snap.clone();
    let snap_b = h.build_snapshot_from(&prev_snap, h.acked_seq.unwrap_or(0));
    let layer_b = h.session.state().layer_tools.editing_layer.as_ref().expect("layer B").id;
    assert_ne!(layer_b, layer_a);

    for action in wheel_old {
        let ch = h.session.dispatch_user_action(action).unwrap();
        assert!(!ch.control_admitted, "old wheel Activate after AddLayer must be refused");
    }
    assert!((layer_opacity(&h, layer_a) - 1.0).abs() < 1e-3, "old wheel must not dim layer A");
    assert!((layer_opacity(&h, layer_b) - 1.0).abs() < 1e-3, "old wheel must not dim layer B");

    let down_old = h.session.dispatch_user_action(ControlInput::down(
        old_ref,
        cid(10, 1),
        h.snap.phone_turn_generation,
        op_gesture(layer_a, ContactPhase::Down, 0.4),
    )).unwrap();
    assert!(!down_old.control_admitted, "delayed Down with old opacity ref after AddLayer must be refused");
    assert!((layer_opacity(&h, layer_a) - 1.0).abs() < 1e-3, "delayed Down must not dim layer A");
    assert!((layer_opacity(&h, layer_b) - 1.0).abs() < 1e-3, "delayed Down must not dim layer B");

    h.deliver_snapshot(snap_b);
    h.settle();
    h.present(2);
    let op_readout_b = find_layers_opacity_readout(&h);
    h.now += MS;
    let wheel_b: Vec<_> = h.host.scroll_event(ReproHarness::center(op_readout_b), [0.0, 1.0], h.now).into_ui_actions().collect();
    assert!(!wheel_b.is_empty());
    h.apply_user(wheel_b);
    assert!((layer_opacity(&h, layer_a) - 1.0).abs() < 1e-3, "fresh wheel on B must leave A untouched");
    assert!(layer_opacity(&h, layer_b) < 0.995, "fresh wheel on B must dim layer B, got {}", layer_opacity(&h, layer_b));

    let fresh_ref_b = h.snap.controls.find_action(ControlSurface::LayerProperties, &op_gesture(layer_b, ContactPhase::Down, 1.0)).expect("fresh layer B opacity offer");
    let id_b = cid(10, 2);
    assert!(h.session.dispatch_user_action(ControlInput::down(fresh_ref_b, id_b, h.snap.phone_turn_generation, op_gesture(layer_b, ContactPhase::Down, 0.55))).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action(ControlInput::up(id_b, op_gesture(layer_b, ContactPhase::Up, 0.55))).unwrap().control_admitted);
    assert!((layer_opacity(&h, layer_a) - 1.0).abs() < 1e-3);
    assert!((layer_opacity(&h, layer_b) - 0.55).abs() < 0.02);

    h.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } }]);
    let layer_p = h.session.state().layer_tools.editing_layer.as_ref().expect("paper layer").id;
    let relief_action = |phase, value| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::Number {
                layer: layer_p,
                key: "relief".into(),
                operation: NumericOperation::Value { value },
            }),
        },
    };
    let relief_ref0 = h.snap.controls.find_action(ControlSurface::LayerProperties, &relief_action(ContactPhase::Down, 0.5)).expect("paper relief offer");
    let id_init = cid(10, 3);
    h.apply_user([
        ControlInput::down(relief_ref0, id_init, h.snap.phone_turn_generation, relief_action(ContactPhase::Down, 0.5)),
        ControlInput::up(id_init, relief_action(ContactPhase::Up, 0.5)),
    ]);
    h.present(3);

    let rev_before = h.snap.controls.surface_revision(ControlSurface::LayerProperties).expect("paper LayerProperties rev");
    let (op_rect_p, op_num_p) = find_layers_opacity_slider(&h);
    let op_start = slider_point_for(op_rect_p, &op_num_p, 0.85);
    let op_end = slider_point_for(op_rect_p, &op_num_p, 0.45);
    assert_eq!(h.send_touch(2, PointerPhase::Down, op_start, 10), 0);
    assert_eq!(h.send_touch(2, PointerPhase::Move, [op_start[0] - 5.0, op_start[1]], 16), 0);

    let relief_ref1 = h.snap.controls.find_action(ControlSurface::LayerProperties, &relief_action(ContactPhase::Down, 0.0)).expect("paper relief offer before flat");
    let id_flat = cid(10, 4);
    h.apply_user([
        ControlInput::down(relief_ref1, id_flat, h.snap.phone_turn_generation, relief_action(ContactPhase::Down, 0.0)),
        ControlInput::up(id_flat, relief_action(ContactPhase::Up, 0.0)),
    ]);
    h.present(4);
    let rev_after = h.snap.controls.surface_revision(ControlSurface::LayerProperties).expect("paper LayerProperties rev after relief");
    assert_ne!(rev_after, rev_before, "changing paper relief to 0 must change LayerProperties offers while keeping the same layer active");

    assert!(h.send_touch(2, PointerPhase::Move, op_end, 16) > 0, "second finger crossing slop on opacity must emit Down/Move");
    let _ = h.send_touch(2, PointerPhase::Up, op_end, 16);
    h.apply_pending_up_to(None);
    assert!((layer_opacity(&h, layer_p) - 0.45).abs() < 0.06, "second finger on opacity must still apply after LayerProperties list change, got {}", layer_opacity(&h, layer_p));
}
