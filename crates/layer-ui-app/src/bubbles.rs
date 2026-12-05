use std::collections::HashMap;
use ctk::style::RetainedTweens;
use accesskit::NodeId;
use ctk_scene::TransformId;

use ctk::{
    AnimProp, AnimTarget, Animation, DEFAULT_DRAG_SLOP, DoubleClickTracker, Interaction, LocalHit, OptimisticDrag, PointerEvent, PointerPhase, Update,
};
use layer_ui::{
    BubbleAction, BubbleAdjustment, BubbleCard, BubbleGrab, BubbleHit, BubblePlacement, BubblePresentation, ContactPhase, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::{
    BUBBLE_SPRING, metrics::bubble,
    components::bubble::{
        BubbleA11y, BubbleVisualState, BUBBLE_LIFTED_SCALE, bubble_lift_transition, bubble_pose, paint_bubble,
    },
    components::surface::GlassState,
};
use crate::{
    a11y,
    glass::GlassSurfaceId,
    hit::{ComponentKey, PanelSlot},
    host::{CapyCtx, HostState},
    panels::AppIntent,
    panel_ctx::{PanelRenderOutput, paint_mounted_panel},
    property_nodes::PropertyTarget,
    retained::CapyPaintCtx,
};

pub const BRUSH_STAMP_TEXTURE_BASE: u64 = 0x5000_0000;
const BUBBLE_NODE_BASE: u64 = 85_000;

pub use layer_ui_kit::components::bubble::BubblePart;

#[derive(Clone, Copy, Debug)]
struct BubbleFace { id: u32, center: [f32; 2], scale: f32, hit: BubbleHit }

#[derive(Clone, Debug)]
enum BubbleContact {
    Face { drag: OptimisticDrag<BubbleFace>, moving: bool },
    Adjust {
        id: u32,
        center: [f32; 2],
        scale: f32,
        part: BubbleAdjustment,
    },
}

fn shift(c: [f32; 2], d: [f32; 2]) -> [f32; 2] { [c[0] + d[0], c[1] + d[1]] }
fn local_of(pos: [f32; 2], center: [f32; 2], scale: f32) -> [f32; 2] { [(pos[0] - center[0]) / scale, (pos[1] - center[1]) / scale] }
fn drag_action(id: u32, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2]) -> BubbleAction {
    BubbleAction::Drag { grab: BubbleGrab::Bubble { id }, phase, position, viewport }
}
fn bubble_placement(placements: &[BubblePlacement], id: u32) -> Option<&BubblePlacement> {
    placements.iter().find(|p| p.id == id)
}

#[derive(Clone, Debug, Default)]
pub struct BubbleInteraction {
    contact: Option<BubbleContact>,
    homing: HashMap<u32, Animation>,
    lift: RetainedTweens<u32, f32>,
    last_ring_click: DoubleClickTracker<(u32, usize)>,
    last_intensity_click: DoubleClickTracker<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum BubbleGlassEffect { #[default] None, BeginFace(u32), Remove(u32) }
#[derive(Default)]
pub struct BubbleInputEffects {
    pub glass: BubbleGlassEffect,
    pub grabbing: bool,
}

pub struct BubbleInput<'a> {
    pub part: Option<BubblePart>,
    pub pose: ([f32; 2], f32),
    pub presented: Option<&'a BubblePresentation>,
    pub live: &'a [BubblePresentation],
}

impl BubbleInteraction {
    pub fn has_active_interaction(&self) -> bool { self.contact.is_some() }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        if matches!(&self.contact, Some(BubbleContact::Face { drag, moving: true }) if drag.is_acknowledged(acked_action_seq)) {
            self.contact = None;
            true
        } else { false }
    }
    pub fn sync_homing(&mut self, prev: &[BubblePlacement], next: &[BubblePlacement], now_ns: u64, reduced: bool) {
        if reduced { return; }
        for p in next.iter().filter(|p| p.homing) {
            if let Some(anim) = self.homing.get_mut(&p.id) { anim.to = p.center; continue; }
            if bubble_placement(prev, p.id).is_none() { continue; }
            let from = self.center_for(p.id, prev);
            if from != p.center {
                self.homing.insert(p.id, Animation::spring(AnimTarget::Transform(TransformId::ROOT),
                    AnimProp::Translation, BUBBLE_SPRING, from, p.center, now_ns));
            }
        }
    }
    pub fn lifted_for(&self, id: u32, placements: &[BubblePlacement]) -> bool {
        match self.contact.as_ref() {
            Some(BubbleContact::Face { drag, moving: true }) if drag.kind.id == id => !drag.is_released(),
            _ => bubble_placement(placements, id).is_some_and(|p| p.lifted),
        }
    }
    pub fn step_layout_motion(&mut self, placements: &[BubblePlacement], now_ns: u64, reduced: bool) {
        self.homing.retain(|id, anim| !reduced && bubble_placement(placements, *id).is_some_and(|p| p.homing) && anim.step(now_ns));
        self.lift.retain(|id| bubble_placement(placements, *id).is_some());
        let transition = bubble_lift_transition();
        for p in placements {
            let target = if self.lifted_for(p.id, placements) { BUBBLE_LIFTED_SCALE } else { 1.0 };
            self.lift.set_target(p.id, target, target, transition, now_ns, reduced);
        }
        self.lift.step(now_ns);
    }
    pub fn lift_scale(&self, id: u32, placements: &[BubblePlacement]) -> f32 {
        self.lift.sample(&id, if self.lifted_for(id, placements) { BUBBLE_LIFTED_SCALE } else { 1.0 })
    }
    pub fn has_layout_motion(&self) -> bool { self.motion_ids().next().is_some() }
    pub fn motion_ids(&self) -> impl Iterator<Item=u32> + '_ {
        self.homing.keys().copied().chain(self.lift.active().copied())
    }
    pub fn center_for(&self, id: u32, placements: &[BubblePlacement]) -> [f32; 2] {
        if let Some(BubbleContact::Face { drag, moving: true }) = self.contact.as_ref() && drag.kind.id == id {
            return shift(drag.kind.center, drag.delta());
        }
        if let Some(anim) = self.homing.get(&id) { return anim.value; }
        bubble_placement(placements, id).map_or(bubble::FALLBACK_CENTER, |p| p.center)
    }
    pub fn visual_state(
        &self, id: u32, placements: &[BubblePlacement], ids: BubbleA11y,
        mut probe: impl FnMut(BubblePart, NodeId) -> Interaction,
    ) -> BubbleVisualState {
        let lifted = self.lifted_for(id, placements);
        let homing = bubble_placement(placements, id).is_some_and(|p| p.homing);
        let held = match self.contact.as_ref() {
            Some(BubbleContact::Face { drag, moving: false }) if drag.kind.id == id => Some(drag.kind.hit),
            _ => None,
        };
        let mut state_of = |part: BubblePart, node| {
            let state = probe(part, node);
            if lifted || held.is_some() {
                state.with(Interaction::HOVER, false).with(Interaction::PRESSED, !lifted && held == Some(part.hit()))
            } else { state }
        };
        BubbleVisualState {
            face: state_of(BubblePart::Face { id }, ids.root),
            history_halves: [0, 1].map(|index| state_of(BubblePart::HistoryHalf { id, index }, ids.half(index))),
            lifted, homing, lift_scale: self.lift_scale(id, placements),
        }
    }
    pub fn handle_pointer(
        &mut self, event: &PointerEvent, input: BubbleInput<'_>,
        next_action_seq: impl FnOnce() -> u64, effects: &mut BubbleInputEffects,
    ) -> Update<BubbleAction> {
        use {BubbleAction as A, BubblePart as P, ContactPhase as C};
        let BubbleInput { part: hit, pose, presented, live } = input;
        let (pos, act) = (event.pos, Update::intent);
        match event.phase {
            PointerPhase::Down => match hit {
                Some(part @ (P::Face { id, .. } | P::HistoryHalf { id, .. })) => {
                    let (center, scale) = pose;
                    effects.glass = BubbleGlassEffect::BeginFace(id);
                    self.contact = Some(BubbleContact::Face {
                        drag: OptimisticDrag::start(BubbleFace { id, center, scale, hit: part.hit() }, pos),
                        moving: false,
                    });
                    Update::consumed().with_capture()
                }
                Some(p) => {
                    let id = p.id();
                    let (center, scale) = pose;
                    let local = local_of(pos, center, scale);
                    let wheel = match p {
                        P::Ring { ring_index, .. } if self.last_ring_click.record((id, ring_index), pos, event.now_ns) =>
                            return act(A::ResetRing { id, position: local }),
                        P::Intensity { .. } if self.last_intensity_click.record(id, pos, event.now_ns) =>
                            return act(A::SetIntensity { id, stops: 0. }),
                        P::Wheel { .. } => {
                            let Some((layout, colors)) = presented.and_then(|b| b.view.color.zip(b.wheel.as_ref())) else { return Update::ignored(); };
                            layout.wheel_hit(local, colors.shape)
                        }
                        _ => None,
                    };
                    let Some(part) = BubbleAdjustment::for_hit(p.hit(), wheel) else { return Update::consumed(); };
                    self.contact = Some(BubbleContact::Adjust { id, center, scale, part });
                    act(part.action(id, C::Down, local)).with_capture()
                }
                None => Update::ignored(),
            },
            PointerPhase::Move | PointerPhase::Up => {
                let up = event.phase == PointerPhase::Up;
                let phase = if up { C::Up } else { C::Move };
                match self.contact.as_mut() {
                    Some(BubbleContact::Face { drag, moving }) => {
                        if drag.is_released() { return Update::ignored(); }
                        let BubbleFace { id, center, scale, hit } = drag.kind;
                        drag.move_to(pos);
                        let within_slop = drag.distance() < DEFAULT_DRAG_SLOP;
                        if !*moving {
                            if up {
                                self.contact = None;
                                effects.glass = BubbleGlassEffect::Remove(id);
                                let local = local_of(pos, center, scale);
                                let eligible = live.iter().find(|b| b.view.id == id).and_then(|b| b.view.hit(local)) == Some(hit);
                                return if within_slop && eligible { act(A::Tap { id, position: local }).with_release() }
                                    else { Update::consumed().with_release() };
                            }
                            if within_slop { return Update::consumed(); }
                            *moving = true;
                            effects.grabbing = true;
                            return act(drag_action(id, C::Down, drag.origin, event.viewport))
                                .with_intent(drag_action(id, C::Move, pos, event.viewport));
                        }
                        let update = act(drag_action(id, phase, pos, event.viewport));
                        if up {
                            drag.release(pos, next_action_seq());
                            update.with_release()
                        } else { update }
                    }
                    Some(BubbleContact::Adjust { id, center, scale, part }) => {
                        let update = act(part.action(*id, phase, local_of(pos, *center, *scale)));
                        if up {
                            self.contact = None;
                            update.with_release()
                        } else {
                            if *part == BubbleAdjustment::Ring { self.last_ring_click.clear(); }
                            if *part == BubbleAdjustment::Intensity { self.last_intensity_click.clear(); }
                            update
                        }
                    }
                    None => Update::ignored(),
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                match self.contact.take() {
                    Some(BubbleContact::Face { moving: false, .. }) => Update::consumed().with_release(),
                    Some(BubbleContact::Face { drag, moving: true }) => act(drag_action(drag.kind.id, C::Cancel, pos, event.viewport)).with_release(),
                    Some(BubbleContact::Adjust { id, center, scale, part }) => act(part.action(id, C::Cancel, local_of(pos, center, scale))).with_release(),
                    None => Update::ignored(),
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BubblesController {
    stamp_textures: HashMap<u32, (u64, f32)>,
    pub(crate) interaction: BubbleInteraction,
    last_card_measure: Option<(u32, bool, layer_ui::PanelScrollMeasurement, f32)>,
}
impl BubblesController {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn measure_card(&mut self, snapshot: Option<&UiSnapshot>, metrics: &layer_ui_kit::CapyMetrics) -> Option<UiAction> {
        let Some((snap, id, card)) = snapshot.and_then(|snap| snap.bubbles.iter().find_map(|b| b.view.card.as_ref().map(|card| (snap, b.view.id, card)))) else {
            self.last_card_measure = None;
            return None;
        };
        let (measurement, properties_height) = crate::panels::measure_bubble_card(snap, card, metrics);
        let result = (id, card.full, measurement, properties_height);
        if self.last_card_measure.replace(result) == Some(result) { return None; }
        (card.metrics != Some((measurement, properties_height))).then_some(UiAction::Bubble { action: BubbleAction::MeasureCard { id, measurement, properties_height } })
    }
    pub fn set_stamp_preview(&mut self, bubble_id: u32, preview: Option<(u64, f32)>) -> bool {
        match preview {
            Some(value) => self.stamp_textures.insert(bubble_id, value) != Some(value),
            None => self.stamp_textures.remove(&bubble_id).is_some(),
        }
    }
    pub(crate) fn retain_stamp_previews(&mut self, snapshot: &UiSnapshot) {
        self.stamp_textures.retain(|id, _| snapshot.bubbles.iter().any(|b| b.view.id == *id && b.view.stamp.is_some()));
    }
    pub(crate) fn handle_pointer_in(
        state: &mut HostState, layout: &crate::host::LayoutTree, event: &PointerEvent, hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| layout.parts.bubble(h));
        let presented = part.and_then(|p| layout.snapshot.as_deref()?.bubbles.iter().find(|b| b.view.id == p.id()));
        let pose = part.and_then(|part| crate::targets::bubble_face_rect(layout, part.id()))
            .map(|rect| bubble_pose(rect, presented)).unwrap_or((event.pos, 1.0));
        let mut effects = BubbleInputEffects::default();
        let update = state.bubbles.interaction.handle_pointer(event, BubbleInput { part, pose, presented, live: state.snapshot.as_deref().map_or(&[], |s| &s.bubbles[..]) },
            || state.shell.next_action_seq(), &mut effects);
        match effects.glass {
            BubbleGlassEffect::None => {}
            BubbleGlassEffect::BeginFace(id) => { state.glass.mark_moving(GlassSurfaceId::Bubble(id)); }
            BubbleGlassEffect::Remove(id) => { state.glass.remove(GlassSurfaceId::Bubble(id)); }
        }
        if effects.grabbing { state.shell.set_capture_cursor(Some(ctk_scene::CursorIcon::Grabbing)); }
        update.map(|action| AppIntent::from(UiAction::Bubble { action }))
    }
}

pub(crate) fn card_panel(card: &BubbleCard) -> Panel {
    if card.properties { Panel::Properties } else { Panel::Layers }
}

pub(crate) struct BubbleComponent {
    pub id: u32,
    pub panel_output: Option<Box<PanelRenderOutput>>,
}
impl BubbleComponent {
    pub(crate) fn new(id: u32) -> Self { Self { id, panel_output: None } }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        let Some(snap) = ctx.frame().snapshot else { return; };
        let Some(bubble) = snap.bubbles.iter().find(|b| b.view.id == self.id) else { return; };
        if bubble.view.card.is_some() {
            **self.panel_output.get_or_insert_with(Box::default) = PanelRenderOutput::default();
        } else {
            self.panel_output = None;
        }
        build_bubble(snap, bubble, ctx, out, self.panel_output.as_deref_mut());
    }
}
pub(crate) fn bubble_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.bubbles.iter().any(|b| b.view.id == id))
}
pub(crate) fn bubble_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some(snap) = ctx.frame().snapshot else { return [0.0, 0.0] };
    let s = ctx.state();
    s.bubbles.interaction.center_for(id, &snap.bubble_placements)
}

fn build_bubble(snap: &UiSnapshot, bubble: &BubblePresentation, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>, output: Option<&mut PanelRenderOutput>) {
    let id = bubble.view.id;
    let (f, s) = (ctx.frame(), ctx.state());
    let tx = s.allocator.id_for(PropertyTarget::Bubble(id));
    let owner = ComponentKey::Bubble(id);
    let Some(mount) = out.mount_id(&owner) else { return; };
    let ids = BubbleA11y::new(a11y::WORKSPACE_CONTAINER_NODE_ID, id, BUBBLE_NODE_BASE);
    let interaction = &s.bubbles.interaction;
    let visual = interaction.visual_state(id, &snap.bubble_placements, ids, |part, node| {
        out.interaction_for_owned(&owner, &LocalHit::probe(mount, part.part_key()), Some(node))
    });
    let (mode, include) = s.glass.surface_state(GlassSurfaceId::Bubble(id),
        visual.lifted || visual.homing || interaction.motion_ids().any(|active| active == id));
    let mut parts = crate::targets::MountedParts::take_bubble(&s.parts_builder, mount);
    out.set_root_transform(tx);
    let stamp = s.bubbles.stamp_textures.get(&id).copied();
    let swatch = |p| s.panels.shared.brush_swatch(p).map(|s| s.0);
    let wheel_display = (layer_ui_kit::components::charts::hdr_headroom(bubble.color.is_some(), snap.preview_sdr, snap.display_headroom), snap.sdr_rendition);
    let res = out.with_transform(tx, |out| {
        let painted = paint_bubble(
            out,
            &f.theme,
            bubble,
            stamp,
            swatch,
            wheel_display,
            visual,
            GlassState::new(mode, include),
            Some(ids),
            |part| parts.register_hit(mount, part.part_key(), part),
        );
        if let (Some(card), Some(output)) = (&bubble.view.card, output) {
            out.stamp_owner(owner);
            out.with_clip(painted.face_rect, painted.face_radii, |out| {
                paint_mounted_panel(s, f, out, PanelSlot::Bubble(id), card_panel(card), painted.face_rect, ids.card, snap, None, output);
            });
        }
        painted
    });
    s.parts_builder.publish(mount, crate::targets::MountedParts::Bubble(parts));
    out.set_base_rect(res.bounds, visual.lifted);
}

pub(crate) fn accessibility_action(
    id: u32,
    ctx: &mut crate::host::CapyEventCtx<'_>,
    req: &accesskit::ActionRequest,
) -> Option<Update<AppIntent>> {
    let bubble = ctx.state().snapshot.as_deref()?.bubbles.iter().find(|b| b.view.id == id)?;
    BubbleA11y::new(a11y::WORKSPACE_CONTAINER_NODE_ID, id, BUBBLE_NODE_BASE)
        .tap(bubble, req).map(|update| update.map(|(id, position)| AppIntent::from(UiAction::Bubble { action: BubbleAction::Tap { id, position } })))
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk_scene::DrawCmd;
    use layer_ui::{
        BubbleAction, BubbleGrab, ContactPhase, Localizer, Platform, PointerButton,
        PreparedWorkspace, ToolVariant, ToolbarControl, UiAction, UiChange, UiLanguage, UiSession,
        UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
    };

    use crate::{TargetQuery, WorkspaceHost};

    #[derive(Default)]
    struct StubRenderer { color: layer_core::color::DocumentColor }

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn document_color(&self) -> layer_core::color::DocumentColor { self.color }
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<StubRenderer> {
        let mut session = UiSession::blank_localized(
            StubRenderer::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }

    fn snap(session: &mut UiSession<StubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let next = match prev {
            Some(p) => p.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
        };
        Arc::new(next)
    }

    fn spawn_bubble(session: &mut UiSession<StubRenderer>, grab: BubbleGrab, at: [f32; 2]) -> u32 {
        let vp = [1600.0, 1000.0];
        for (phase, pos) in [
            (ContactPhase::Down, [120.0, 200.0]),
            (ContactPhase::Move, at),
            (ContactPhase::Up, at),
        ] {
            let _ = session.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: pos, viewport: vp },
            });
        }
        session.state().workspace.layout.bubbles.bubbles.last().expect("spawned bubble").id
    }

    fn color_tile(session: &mut UiSession<StubRenderer>) -> BubbleGrab {
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session.state().workspace.layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| t.control == ToolbarControl::Color)?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        }).expect("color tile")
    }

    #[test]
    fn color_bubble_draws_the_shared_wheel_and_keeps_the_native_part_during_drag() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        let snap0 = snap(&mut session, None, 1);
        let view = &snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let size = view.color.unwrap().wheel_size();
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let local = [size * 0.44, 0.];
        let hue = [center[0] + local[0], center[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(draw)
            if draw.rect.to_array() == [-size * 0.5, -size * 0.5, size, size]) && layer_ui_kit::color_shaders::is_color_control_cmd(c, layer_ui_kit::color_shaders::ColorControlKind::Wheel)));
        for (phase, point) in [(ContactPhase::Down, hue), (ContactPhase::Move, center), (ContactPhase::Up, center)] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 1_000_000);
            assert!(update.ui_actions().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Wheel { id: bid, phase: emitted, part: layer_ui::ColorWheelPart::Hue, .. } }
                if *bid == id && *emitted == phase)));
            for action in update.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        }
    }

    #[test]
    fn hdr_bubble_draws_and_captures_the_actual_intensity_arc() {
        let vp = [1600., 1000.];
        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut session = UiSession::new(StubRenderer { color: doc.composition().color }, doc, [1600, 1000], Platform::Gtk).unwrap();
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        let snap0 = snap(&mut session, None, 1);
        let color = snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().color.as_ref().unwrap();
        let local = color.intensity.geometry.point(0.55);
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let point = [center[0] + local[0], center[1] + local[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(draw) if draw.rect.x < 0. && draw.rect.y < 0.)
            && layer_ui_kit::color_shaders::is_color_control_cmd(c, layer_ui_kit::color_shaders::ColorControlKind::HdrArc)));
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 2_000_000);
            assert!(update.ui_actions().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Intensity { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        }
    }

    #[test]
    fn medium_bubble_chooser_requests_real_previews_and_routes_the_selected_brush() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let id = spawn_bubble(&mut session, BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } }, [720., 450.]);
        session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id, position: [0.; 2] } }).unwrap();
        let snap0 = snap(&mut session, None, 1);
        let view = &snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let item = view.chooser.iter().find(|item| !item.selected && item.enabled).expect("alternate brush");
        let brush = item.preview.unwrap();
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let point = [center[0] + item.center[0], center[1] + item.center[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.panels.requested_brush_swatches.contains(&brush));
        assert!(host.set_brush_swatch(brush, 1, 0x1234, 64, 16));
        let built = host.build_scene(vp, 1., Some(true), 1);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::Image { texture_id: 0x1234, rect, .. }
            if (rect.width - layer_ui::BRUSH_PILL[0] * 0.68).abs() < 0.01 && rect.height == 14.)));
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 2_000_000);
            assert!(update.ui_actions().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Choose { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        }
        assert_eq!(session.state().brush.preset, brush);
    }

    #[test]
    fn mounted_layer_bubble_measures_scrolls_restores_focus_and_retires_its_real_panel() {
        use crate::{hit::{ComponentKey, PanelSlot}, panels::PanelPart};
        use layer_ui::{LayerAction, Panel};
        let vp = [1600., 1000.];
        let mut session = make_session();
        let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let control = ToolbarControl::Panel { panel: Panel::Layers };
        layout.insert_tools(Panel::Toolbar, None, &[control]).unwrap();
        let grab = layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| t.control == control)?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        }).expect("layers bubble tile");
        session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        for _ in 0..28 { session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap(); }
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        if session.bubbles().iter().find(|b| b.id == id).unwrap().card.is_none() {
            session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id, position: [0.; 2] } }).unwrap();
        }
        let layers_key = ComponentKey::Panel(PanelSlot::Bubble(id), Panel::Layers);
        let properties_key = ComponentKey::Panel(PanelSlot::Bubble(id), Panel::Properties);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        let measure = built.actions.iter().find(|a| matches!(a, UiAction::Bubble { action: BubbleAction::MeasureCard { id: bid, .. } } if *bid == id)).expect("actual mounted card measurement");
        session.dispatch(measure.clone()).unwrap();
        let s1 = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(s1.clone(), 1);
        let built = host.build_scene(vp, 1., Some(true), 1);
        assert!(host.mount_parts_ptr(&layers_key).is_some());
        assert!(host.mount_parts_ptr(&properties_key).is_none());
        let has_blend_header = |host: &WorkspaceHost| host.latest_layout().hits.iter_entries().any(|(_, _, owner, hit)| *owner == layers_key
            && host.latest_layout().parts.panel(*hit).is_some_and(|(_, part)| matches!(part, PanelPart::LayerBlendButton { .. })));
        assert!(!has_blend_header(&host));
        let (row_id, thumb) = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if *owner != layers_key { return None; }
            match host.latest_layout().parts.panel(*hit)?.1 {
                PanelPart::LayerRow { id, geometry, .. } if s1.document.layers.iter().any(|l| l.id == id && l.has_thumbnail && !l.adjustment_effect) => Some((id, geometry.at_body(*r).thumb)),
                _ => None,
            }
        }).expect("mounted thumbnail row");
        let rev = s1.document.layers.iter().find(|l| l.id == row_id).unwrap().paint_revision;
        assert!(built.panels.requested_thumbnails.contains(&(row_id, rev, false)));
        assert!(host.set_layer_thumbnail(row_id, false, rev, 0x1234));
        let built = host.build_scene(vp, 1., Some(true), 2);
        assert!(built.scene.display_list.commands.iter().any(|c| {
            let DrawCmd::Image { texture_id: 0x1234, rect, transform, .. } = c else { return false; };
            let mut offset = [0.0; 2];
            let mut cur = Some(*transform);
            while let Some(id) = cur {
                let Some(node) = built.scene.transforms.get(id) else { break; };
                offset = [offset[0] + node.translation[0], offset[1] + node.translation[1]];
                cur = node.parent;
            }
            let actual = rect.translate(offset[0], offset[1]);
            let expected = thumb.inset(ctk_scene::Edges::all(1.0));
            actual.to_array().into_iter().zip(expected.to_array()).all(|(a, b)| (a - b).abs() < 0.001)
        }));
        let scroll = |host: &WorkspaceHost| host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if *owner != layers_key { return None; }
            match host.latest_layout().parts.panel(*hit)?.1 {
                PanelPart::ScrollArea { key, max_scroll_y, .. } if max_scroll_y > 0. => Some((key, [r.x + r.width * 0.5, r.y + r.height * 0.5])),
                _ => None,
            }
        }).expect("mounted bubble scroll area");
        let (scroll_key, point) = scroll(&host);
        assert!(host.scroll_event(point, [0., 120.], 3_000_000).consumed);
        let _ = host.build_scene(vp, 1., Some(true), 4_000_000);
        let offset = host.scroll_offset(scroll_key);
        assert!(offset > 0.);

        let footer = |host: &WorkspaceHost| host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.author_id() == Some("bubble-layer-properties")).unwrap().0;
        let req = |target_node, action| accesskit::ActionRequest { action, target_tree: accesskit::TreeId::ROOT, target_node, data: None };
        let open = footer(&host);
        assert!(host.focus_entries().iter().any(|f| f.node == open));
        let _ = host.apply_accessibility_action(req(open, accesskit::Action::Focus), 5_000_000);
        assert_eq!(host.focused_a11y_node(), Some(open));
        assert_eq!(host.focused_render_owner(), Some(ComponentKey::Bubble(id)));
        let change = host.apply_accessibility_action(req(open, accesskit::Action::Click), 6_000_000);
        assert!(change.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Properties { id: bid } } if *bid == id)));
        for action in change.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        let s2 = snap(&mut session, Some(&s1), 3);
        host.update_snapshot(s2.clone(), 7_000_000);
        let _ = host.build_scene(vp, 1., Some(true), 7_000_000);
        assert!(host.mount_parts_ptr(&layers_key).is_none());
        assert!(host.mount_parts_ptr(&properties_key).is_some());
        let back = footer(&host);
        assert_ne!(open, back);
        let change = host.apply_accessibility_action(req(back, accesskit::Action::Click), 8_000_000);
        for action in change.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        let s3 = snap(&mut session, Some(&s2), 4);
        host.update_snapshot(s3.clone(), 9_000_000);
        let _ = host.build_scene(vp, 1., Some(true), 9_000_000);
        let (restored_key, _) = scroll(&host);
        assert!((host.scroll_offset(restored_key) - offset).abs() < 1.);
        assert!(host.mount_parts_ptr(&properties_key).is_none());
        session.dispatch(UiAction::Bubble { action: BubbleAction::Option { id, option: layer_ui::BubbleOption::Full { full: true } } }).unwrap();
        let s4 = snap(&mut session, Some(&s3), 5);
        host.update_snapshot(s4.clone(), 10_000_000);
        let full = host.build_scene(vp, 1., Some(true), 10_000_000);
        assert!(has_blend_header(&host));
        assert!(full.actions.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::MeasureCard { id: bid, measurement, .. } } if *bid == id && measurement.fixed_height > layer_ui::PANEL_CONTENT_INSET * 2.)));
        let stale = footer(&host);
        session.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id } }).unwrap();
        host.update_snapshot(snap(&mut session, Some(&s4), 6), 11_000_000);
        let _ = host.build_scene(vp, 1., Some(true), 11_000_000);
        assert!(host.mount_parts_ptr(&layers_key).is_none());
        assert!(!host.focus_entries().iter().any(|f| f.node == stale));
        assert!(host.apply_accessibility_action(req(stale, accesskit::Action::Click), 12_000_000).ui_actions().next().is_none());
    }

    #[test]
    fn mounted_gpen_subtool_tears_once_into_canvas_and_keeps_tap_and_scroll_separate() {
        use crate::panels::PanelPart;
        let vp = [1600., 1000.];
        let mut session = make_session();
        session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetPanelVisible { panel: layer_ui::Panel::Brushes, visible: true } }).unwrap();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let s0 = snap(&mut session, None, 1);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1., Some(true), 0);
        let source = |host: &WorkspaceHost| {
            let (row, part) = host.latest_layout().hits.iter_entries().find_map(|(rect, _, _, hit)| {
                let (_, part) = host.latest_layout().parts.panel(*hit)?;
                matches!(part, PanelPart::ToolChoice { grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } }, .. }).then_some((*rect, part))
            }).expect("mounted G-Pen choice");
            let PanelPart::ToolChoice { action, source, .. } = part else { unreachable!() };
            let point = [row.x + row.width * 0.5, row.y + row.height * 0.5];
            let bounds = host.latest_layout().hits.iter_entries().filter(|(rect, _, owner, _)| **owner == source && rect.contains(point))
                .map(|(rect, _, _, _)| *rect).max_by(|a,b| (a.width*a.height).total_cmp(&(b.width*b.height))).unwrap();
            (point, bounds, action)
        };
        let (start, bounds, tap) = source(&host);
        let pointer = |host: &mut WorkspaceHost, phase, point, time| host.pointer_event(phase, PointerButton::Primary, point, vp, time);
        assert!(pointer(&mut host, ContactPhase::Down, start, 1).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Up, start, 2).ui_actions().eq([&tap]));
        let inside = [start[0], (start[1] + 20.).min(bounds.max_y() - 1.)];
        assert!(inside[1] - start[1] > 6.);
        assert!(pointer(&mut host, ContactPhase::Down, start, 3).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Move, inside, 4).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Up, inside, 5).ui_actions().next().is_none());
        assert!(host.touch_event(10, ContactPhase::Down, start, vp, 6).ui_actions().next().is_none());
        let touch = host.touch_event(10, ContactPhase::Move, [start[0], start[1] - 20.], vp, 7);
        assert!(touch.ui_actions().next().is_none());
        assert!(host.touch_event(10, ContactPhase::Cancel, start, vp, 8).ui_actions().next().is_none());

        let _ = host.build_scene(vp, 1., Some(true), 9);
        let (start, bounds, _) = source(&host);
        let area = s0.layout_input.resolve(vp).work_area;
        let dest = [area.x + area.width * 0.5, area.y + area.height * 0.5];
        assert!(!bounds.contains(dest));
        assert!(pointer(&mut host, ContactPhase::Down, start, 10).ui_actions().next().is_none());
        let crossed = pointer(&mut host, ContactPhase::Move, dest, 11);
        let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
        assert!(crossed.ui_actions().eq([ContactPhase::Down, ContactPhase::Move].map(|phase| UiAction::Bubble {
            action: BubbleAction::Drag { grab, phase, position: dest, viewport: vp }
        }).iter()));
        for action in crossed.into_ui_actions() { session.dispatch(action).unwrap(); }
        let s1 = snap(&mut session, Some(&s0), 2);
        assert_eq!(s1.bubbles.len(), 1);
        let id = s1.bubbles[0].view.id;
        assert!(s1.bubble_placements.iter().any(|p| p.id == id && p.lifted));
        host.update_snapshot(s1.clone(), 12);
        let _ = host.build_scene(vp, 1., Some(true), 12);
        let end = [dest[0] + 20., dest[1] + 10.];
        for phase in [ContactPhase::Move, ContactPhase::Up] {
            let update = pointer(&mut host, phase, end, 13);
            assert!(update.ui_actions().eq([&UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position: end, viewport: vp } }]));
            for action in update.into_ui_actions() { session.dispatch(action).unwrap(); }
        }
        let s2 = snap(&mut session, Some(&s1), 3);
        assert_eq!(s2.bubbles.len(), 1);
        assert_eq!(s2.bubbles[0].view.id, id);
        assert_eq!(s2.bubbles[0].view.preview, Some(1));
        assert!(s2.bubble_placements.iter().any(|p| p.id == id && !p.lifted));
        assert_eq!(session.state().brush.preset, 1);
    }

    #[test]
    fn bubble_face_and_history_distinguish_tap_from_drag_and_expose_a11y_nodes() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            [500.0, 360.0],
        );
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let tree = host.build_accessibility_tree();
        let expected_aid = format!("bubble-{brush_id}");
        let node = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(expected_aid.as_str()))
            .map(|(_, n)| n)
            .expect("visible bubble a11y node");
        assert!(node.bounds().is_some());

        let brect = host.target_rect(TargetQuery::Bubble(brush_id)).expect("brush bubble");
        let bc = [brect.x + brect.width * 0.5, brect.y + brect.height * 0.5];
        host.pointer_hover(Some(bc), 500_000);
        assert_eq!(host.desired_cursor(), ctk_scene::CursorIcon::Default);
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, vp, 1_000_000);
        assert!(down.consumed && down.ui_actions().next().is_none());
        assert_eq!(host.desired_cursor(), ctk_scene::CursorIcon::Default);
        let nudge = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [bc[0] + 2.0, bc[1] + 1.0],
            vp,
            5_000_000,
        );
        assert!(nudge.ui_actions().next().is_none());
        let up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [bc[0] + 2.0, bc[1] + 1.0],
            vp,
            10_000_000,
        );
        assert!(up.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { id, position } }
                if *id == brush_id && position[0].abs() < 5.0 && position[1].abs() < 5.0
        )));

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, vp, 20_000_000);
        let drag_mv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [bc[0] + 40.0, bc[1] + 20.0],
            vp,
            30_000_000,
        );
        assert!(drag_mv.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Down, .. } }
        )));
        assert!(drag_mv.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Move, .. } }
        )));
        assert!(drag_mv.needs_rebuild);
        let drag_up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [bc[0] + 40.0, bc[1] + 20.0],
            vp,
            40_000_000,
        );
        assert!(drag_up.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Up, .. } }
        )));
        assert!(!drag_up.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { .. } }
        )));
    }

    #[test]
    fn face_press_ends_at_drag_slop_without_losing_drag() {
        use super::*;
        let mut session = make_session();
        let id = spawn_bubble(&mut session, BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } }, [500., 360.]);
        let snapshot = snap(&mut session, None, 1);
        let bubbles = &snapshot.bubbles;
        let ids = BubbleA11y::new(NodeId(2), id, 100);
        let face = BubblePart::Face { id };
        let mut interaction = BubbleInteraction::default();
        let mut effects = BubbleInputEffects::default();
        let input = |part| BubbleInput { part, pose: ([100., 100.], 1.), presented: Some(&bubbles[0]), live: bubbles };
        let down = interaction.handle_pointer(&PointerEvent::touch(1, PointerPhase::Down, [100., 100.], [240., 240.], 0), input(Some(face)), || 1, &mut effects);
        assert!(down.consumed && down.ops.is_empty());
        let visual = |interaction: &BubbleInteraction| interaction.visual_state(id, &snapshot.bubble_placements, ids, |_, _| Interaction::HOVER);
        assert_eq!(visual(&interaction).face, Interaction::PRESSED);
        interaction.step_layout_motion(&snapshot.bubble_placements, 0, false);
        let moved = interaction.handle_pointer(&PointerEvent::touch(1, PointerPhase::Move, [100. + DEFAULT_DRAG_SLOP + 1., 100.], [240., 240.], 1), input(None), || 1, &mut effects);
        assert_eq!(moved.ops.len(), 2);
        assert!(visual(&interaction).lifted && effects.grabbing);
        assert_eq!(visual(&interaction).face, Interaction::NONE);
        interaction.step_layout_motion(&snapshot.bubble_placements, 1, false);
        interaction.step_layout_motion(&snapshot.bubble_placements, 60_000_001, false);
        assert!(interaction.lift_scale(id, &snapshot.bubble_placements) > 1.);
        assert!(interaction.lift_scale(id, &snapshot.bubble_placements) < BUBBLE_LIFTED_SCALE);
        let release_pos = [100. + DEFAULT_DRAG_SLOP + 11., 100.];
        let up = interaction.handle_pointer(&PointerEvent::touch(1, PointerPhase::Up, release_pos, [240., 240.], 61_000_000),
            input(None), || 8, &mut effects);
        assert!(up.consumed && up.ops.len() == 1);
        assert_eq!(interaction.center_for(id, &snapshot.bubble_placements), release_pos);
        assert!(interaction.has_active_interaction());
        assert!(!interaction.reconcile(7));
        assert!(interaction.reconcile(8));
        assert!(!interaction.has_active_interaction());
        interaction.step_layout_motion(&snapshot.bubble_placements, 62_000_000, true);
        assert_eq!(interaction.lift_scale(id, &snapshot.bubble_placements), 1.);
        assert!(!interaction.has_layout_motion());
    }

    #[test]
    fn disabled_controls_ring_at_visible_icon_does_not_cover_canvas() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let grab = session.state().workspace.layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| t.control == ToolbarControl::ColorPicker)?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        }).expect("color picker tile");
        let id = spawn_bubble(&mut session, grab, [700.0, 450.0]);
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Eyedropper }).unwrap();
        let s0 = snap(&mut session, None, 1);
        let view = &s0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let ring = view.rings.iter().find(|r| !r.enabled).expect("picker disables a control ring");
        let point = ring.arc.icon_point();
        assert!(ring.arc.covers(point));
        let center = s0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let pos = [center[0] + point[0], center[1] + point[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0, 0);
        host.build_scene(vp, 1.0, Some(true), 0);
        assert!(host.latest_layout().hits.hit_test(pos).is_none_or(|(_, hit, _)| host.latest_layout().parts.bubble(*hit).is_none()));
        host.pointer_hover(Some(pos), 1_000_000);
        assert_ne!(host.desired_cursor(), ctk_scene::CursorIcon::Grab);
    }

    #[test]
    fn bubble_ring_captures_move_up_with_local_coords_double_clicks_reset_and_draws_ring_arc() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            [600.0, 400.0],
        );
        let s0 = snap(&mut session, None, 1);
        let pres = s0.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        if pres.view.rings.is_empty() {
            let _ = session.dispatch(UiAction::Bubble {
                action: BubbleAction::ToggleSliders { id: brush_id },
            });
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        let pres = s1.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        assert!(!pres.view.rings.is_empty(), "selected brush bubble must expose rings");
        let center = s1.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let arc = pres.view.rings[0].arc;
        let p_start_local = arc.point(0.5);
        let p_start = [center[0] + p_start_local[0], center[1] + p_start_local[1]];
        let p_move_local = arc.point(0.8);
        let p_move = [center[0] + p_move_local[0], center[1] + p_move_local[1]];

        let mut host = WorkspaceHost::new();
        host.update_snapshot(s1, 0);
        let built = host.build_scene(vp, 1.0, Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::GlassArc { .. })));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::RingArc { .. })));

        let local_icon = arc.icon_point();
        assert!(arc.covers(local_icon));
        let icon_pos = [center[0] + local_icon[0], center[1] + local_icon[1]];
        let (_, icon_hit, _) = host.latest_layout().hits.hit_test(icon_pos).expect("visible lead icon is a hit");
        assert!(matches!(host.latest_layout().parts.bubble(*icon_hit), Some(super::BubblePart::Ring { id, ring_index: 0 }) if id == brush_id));
        let tex = 0x1234_u64;
        assert!(built.panels.requested_brush_swatches.contains(&1));
        assert!(host.set_brush_swatch(1, 1, tex, 32, 8));
        let preview = host.build_scene(vp, 1.0, Some(true), 100);
        assert!(preview.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )), "idle brush bubble must use a real swatch texture receipt");
        assert!(host.set_brush_swatch(2, 2, tex, 32, 8));
        assert_eq!(host.resident_brush_swatch_rev(1), None);
        let evicted = host.build_scene(vp, 1.0, Some(true), 200);
        assert!(evicted.panels.requested_brush_swatches.contains(&1));
        assert!(!evicted.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )));
        assert!(host.set_brush_swatch(1, 3, tex, 32, 8));
        assert_eq!(host.resident_brush_swatch_rev(1), Some(3));
        assert!(!host.set_brush_swatch(1, 3, tex, 32, 8));
        let restored = host.build_scene(vp, 1.0, Some(true), 300);
        assert!(!restored.panels.requested_brush_swatches.contains(&1));
        assert!(restored.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )));

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_000_000);
        assert!(host.has_pointer_capture());
        assert!(down.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position } }
                if *id == brush_id
                    && (position[0] - p_start_local[0]).abs() < 1.0
                    && (position[1] - p_start_local[1]).abs() < 1.0
        )));
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, p_move, vp, 10_000_000);
        assert!(mv.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position } }
                if *id == brush_id
                    && (position[0] - p_move_local[0]).abs() < 1.0
                    && (position[1] - p_move_local[1]).abs() < 1.0
        )));
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_move, vp, 20_000_000);
        assert!(!host.has_pointer_capture());
        assert!(up.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Up, .. } }
                if *id == brush_id
        )));

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_000_000_000);
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_start, vp, 1_010_000_000);
        let dbl = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_060_000_000);
        assert!(dbl.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::ResetRing { id, position } }
                if *id == brush_id
                    && (position[0] - p_start_local[0]).abs() < 1.0
                    && (position[1] - p_start_local[1]).abs() < 1.0
        )));
    }

    #[test]
    fn history_bubble_tap_vs_drag_and_color_bead_capture_use_local_coords() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let find_tile = |s: &UiSession<StubRenderer>, target: ToolbarControl| -> Option<BubbleGrab> {
            let layout = &s.state().workspace.layout;
            for entry in layout.header.zones.iter().flatten() {
                if let layer_ui::HeaderItem::Tool { control } = entry.item
                    && control == target
                {
                    return Some(BubbleGrab::Header { id: entry.id });
                }
            }
            for cfg in &layout.panels {
                if let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content
                    && let Some(tile) = tiles.iter().find(|t| t.control == target)
                {
                    return Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id });
                }
            }
            None
        };
        let undo_grab = find_tile(
            &session,
            ToolbarControl::Command { command: layer_ui::CommandId::Undo },
        )
        .expect("undo tile in default layout");
        let color_grab = find_tile(&session, ToolbarControl::Color).expect("color tile in default layout");

        let history_id = spawn_bubble(&mut session, undo_grab, [500.0, 320.0]);
        let color_id = spawn_bubble(&mut session, color_grab, [780.0, 320.0]);
        let _ = session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        let layers_after_add = session.state().layers.len();

        let s0 = snap(&mut session, None, 1);
        let h_pres = s0.bubbles.iter().find(|b| b.view.id == history_id).expect("history bubble");
        assert_eq!(h_pres.view.kind, layer_ui::BubbleKind::History);
        let h_center = s0.bubble_placements.iter().find(|p| p.id == history_id).unwrap().center;
        let undo_pt = [h_center[0] + h_pres.history[0][0], h_center[1] + h_pres.history[0][1]];

        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let tree = host.build_accessibility_tree();
        assert!(tree.nodes.iter().any(|(_, n)| n.author_id() == Some(&format!("bubble-{history_id}-undo"))));
        assert!(tree.nodes.iter().any(|(_, n)| n.author_id() == Some(&format!("bubble-{history_id}-redo"))));

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, undo_pt, vp, 1_000_000);
        assert!(down.ui_actions().next().is_none());
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, undo_pt, vp, 5_000_000);
        let tap = up.into_ui_actions().find(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { id, position } }
                if *id == history_id && position[0] < 0.0
        ));
        let tap_action = tap.expect("history left half tap dispatches BubbleAction::Tap with local negative x");
        session.dispatch(tap_action).unwrap();
        assert_eq!(session.state().layers.len(), layers_after_add - 1);

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, undo_pt, vp, 20_000_000);
        let drag_mv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [undo_pt[0] + 40.0, undo_pt[1] + 15.0],
            vp,
            30_000_000,
        );
        assert!(drag_mv.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Move, .. } }
        )));
        let drag_up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [undo_pt[0] + 40.0, undo_pt[1] + 15.0],
            vp,
            40_000_000,
        );
        assert!(!drag_up.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { .. } }
        )));

        let c_pres = s0.bubbles.iter().find(|b| b.view.id == color_id).expect("color bubble");
        if let Some(bead) = c_pres.view.beads.first() {
            let c_center = s0.bubble_placements.iter().find(|p| p.id == color_id).unwrap().center;
            let b_local = bead.placement.center;
            let b_world = [c_center[0] + b_local[0], c_center[1] + b_local[1]];
            let b_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, b_world, vp, 50_000_000);
            assert!(host.has_pointer_capture());
            assert!(b_down.ui_actions().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Down, position } }
                    if *id == color_id
                        && (position[0] - b_local[0]).abs() < 1.0
                        && (position[1] - b_local[1]).abs() < 1.0
            )));
            let b_mv = host.pointer_event(
                ContactPhase::Move,
                PointerButton::Primary,
                [b_world[0] + 6.0, b_world[1]],
                vp,
                60_000_000,
            );
            assert!(b_mv.ui_actions().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Move, .. } }
                    if *id == color_id
            )));
            let b_cancel = host.pointer_event(
                ContactPhase::Cancel,
                PointerButton::Primary,
                [b_world[0] + 6.0, b_world[1]],
                vp,
                70_000_000,
            );
            assert!(!host.has_pointer_capture());
            assert!(b_cancel.ui_actions().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Cancel, .. } }
                    if *id == color_id
            )));
        }
    }
}
