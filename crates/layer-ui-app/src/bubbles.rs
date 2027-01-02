use ctk::{LocalHit, PointerEvent, PointerPhase, Update};
use layer_ui::{
    BubbleAction, BubbleAdjustment, BubbleCard, BubbleGrab, BubbleHit, BubblePresentation, ContactPhase, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::bubble::{
    BubbleA11y, BubbleBinding, BubbleDown, BubbleFeedback, BubbleInteraction, BubbleSurfaceSlots, BubbleTextures, paint_bubble,
};
use layer_ui_kit::components::row_drag::RowPull;
use crate::{
    a11y,
    hit::{ComponentKey, PanelSlot},
    host::{CapyCtx, HostState},
    panels::AppIntent,
    panel_ctx::{PanelRenderOutput, paint_mounted_panel},
    property_nodes::PropertyTarget,
    retained::CapyPaintCtx,
};

pub(crate) const BUBBLE_NODE_BASE: u64 = 85_000;

pub use layer_ui_kit::components::bubble::BubblePart;

impl BubbleBinding for AppIntent {
    fn tap(id: u32, position: [f32; 2]) -> Self {
        Self::from(UiAction::Bubble { action: BubbleAction::Tap { id, position } })
    }
    fn drag(
        grab: BubbleGrab,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        velocity: Option<[f32; 2]>,
        drop_under: layer_ui::DropSurface,
    ) -> Self {
        Self::from(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position, viewport, velocity, drop_under } })
    }
    fn adjust(id: u32, part: BubbleAdjustment, phase: ContactPhase, local: [f32; 2], contact: Option<layer_ui::ContactId>) -> Self {
        Self::from(UiAction::Bubble { action: part.action(id, phase, local, contact) })
    }
    fn cancel_then(contact: Option<layer_ui::ContactId>, then: Self) -> Self {
        if let Some(contact) = contact
            && let AppIntent::Session(crate::SessionCommand::Ui { action: UiAction::Bubble { action: then_action }, .. }) = then
        {
            return Self::from(UiAction::Bubble {
                action: BubbleAction::AfterCancel { contact, then: Box::new(then_action) },
            });
        }
        then
    }
    fn reset(id: u32, hit: BubbleHit, local: [f32; 2]) -> Option<Self> {
        hit.reset_action(id, local).map(|action| Self::from(UiAction::Bubble { action }))
    }
    fn resize(id: u32, scale: f32) -> Self {
        Self::from(UiAction::Bubble { action: BubbleAction::Resize { id, scale } })
    }
    fn palette(id: u32, step: i32) -> Self {
        Self::from(UiAction::Bubble { action: BubbleAction::Palette { id, step } })
    }
}

#[derive(Default)]
pub struct BubblesController {
    stamp_textures: ctk::AsyncResults<u32, (u64, f32, bool)>,
    pub(crate) interaction: BubbleInteraction,
}
impl BubblesController {
    pub fn new() -> Self { Self::default() }
    pub(crate) fn measure_card(snapshot: Option<&UiSnapshot>, metrics: &layer_ui_kit::CapyMetrics) -> Option<UiAction> {
        let (snap, id, card) = snapshot.and_then(|snap| snap.bubbles.iter().find_map(|b| b.view.card.as_ref().map(|card| (snap, b.view.id, card))))?;
        let (measurement, properties_height) = crate::panels::measure_bubble_card(snap, card, metrics);
        (card.metrics != Some((measurement, properties_height))).then_some(UiAction::Bubble { action: BubbleAction::MeasureCard { id, measurement, properties_height } })
    }
    pub fn set_stamp_preview(&mut self, bubble_id: u32, preview: Option<(u64, f32, bool)>) {
        match preview {
            Some(value) => self.stamp_textures.insert(bubble_id, value),
            None => self.stamp_textures.remove(&bubble_id),
        };
    }
    pub(crate) fn retain_stamp_previews(&mut self, snapshot: &UiSnapshot) {
        self.stamp_textures.retain(|id, _| snapshot.bubbles.iter().any(|b| b.view.id == *id && b.view.stamp.is_some()));
    }
    pub(crate) fn handle_pointer_in(
        state: &mut HostState, layout: &crate::host::LayoutTree, event: &PointerEvent, hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        let down = (event.phase == PointerPhase::Down).then(|| bubble_down(layout, hit?)).flatten();
        let mut effect = BubbleFeedback::default();
        let update = with_bubble_interaction(state, layout, event.viewport, Some(event.source), |interaction, live, placements, drop_at, next_action_seq, _, edits| {
            let adjust_contact = |press, part, phase| {
                let stream = match part {
                    BubbleAdjustment::Ring => crate::panels::STREAM_BUBBLE_RING,
                    BubbleAdjustment::Wheel(..) => crate::panels::STREAM_BUBBLE_WHEEL,
                    BubbleAdjustment::Intensity => crate::panels::STREAM_BUBBLE_INTENSITY,
                    BubbleAdjustment::Choose | BubbleAdjustment::Beads => return Some(None),
                };
                edits.step(stream, phase, press).map(Some)
            };
            interaction.handle_pointer(event, down, live, layer_ui_kit::components::bubble::BubbleDropHooks { placements, drop_at, next_action_seq }, adjust_contact, &mut effect)
        });
        match effect {
            BubbleFeedback::None => {}
            BubbleFeedback::Grabbing => { state.shell.set_capture_cursor(Some(ctk_scene::CursorIcon::Grabbing)); }
            BubbleFeedback::Palettes(id) => if let Some(menu) = palettes_menu(layout, id) { return update.with_intent(menu); },
        }
        update
    }
    pub(crate) fn handle_gesture_in(
        state: &mut HostState, layout: &crate::host::LayoutTree, gesture: &ctk::ContactGesture<'_, LocalHit, ComponentKey>,
        hit: Option<LocalHit>, viewport: [f32; 2],
    ) -> Update<AppIntent> {
        let Some(down) = hit.and_then(|hit| bubble_down(layout, hit)) else { return Update::consumed() };
        let settings = layout.snapshot.as_deref().map(|snap| &snap.settings.settings);
        let history = |fingers| settings?.color_history_tap(fingers).map(|action| AppIntent::from(UiAction::Color { action }));
        with_bubble_interaction(state, layout, viewport, None, |interaction, _, placements, drop_at, next_action_seq, _, _| {
            interaction.contact_gesture(gesture, down, viewport, history, layer_ui_kit::components::bubble::BubbleDropHooks { placements, drop_at, next_action_seq })
        })
    }
    pub(crate) fn with_row_pull<R>(
        state: &mut HostState,
        layout: &crate::host::LayoutTree,
        viewport: [f32; 2],
        source: Option<ctk::PointerSource>,
        f: impl FnOnce(
            RowPull<
                '_,
                &dyn Fn([f32; 2], Option<u32>) -> layer_ui::DropSurface,
                &mut dyn FnMut() -> u64,
            >,
            &mut crate::brush_library::BrushLibraryHost,
        ) -> R,
    ) -> R {
        with_bubble_interaction(state, layout, viewport, source, |bubbles, live, placements, drop_at, next_action_seq, library, _| {
            f(RowPull { bubbles, live, placements, drop_at, next_action_seq }, library)
        })
    }
    pub(crate) fn track_pull_in(
        state: &mut HostState, layout: &crate::host::LayoutTree, event: &PointerEvent,
    ) -> (ctk::PullStep, Update<AppIntent>) {
        Self::with_row_pull(state, layout, event.viewport, Some(event.source), |pull, _| {
            pull.bubbles.track_pull(event, pull.live, pull.placements, pull.drop_at, pull.next_action_seq)
        })
    }
}

pub(crate) fn drop_surface_for_bubble(
    layout: Option<&crate::host::LayoutTree>,
    scroll_offsets: &[ctk::ScrollHitOffset],
    source: Option<ctk::PointerSource>,
    pos: [f32; 2],
    lifted: Option<u32>,
) -> layer_ui::DropSurface {
    layout.map_or(layer_ui::DropSurface::Canvas, |layout| {
        layout.drop_surface_at(pos, scroll_offsets, source, crate::host::DraggedSurface::Bubble(lifted))
    })
}

fn with_bubble_interaction<R>(
    state: &mut HostState,
    layout: &crate::host::LayoutTree,
    viewport: [f32; 2],
    source: Option<ctk::PointerSource>,
    f: impl FnOnce(
        &mut BubbleInteraction,
        &[BubblePresentation],
        &[layer_ui::BubblePlacement],
        &dyn Fn([f32; 2], Option<u32>) -> layer_ui::DropSurface,
        &mut dyn FnMut() -> u64,
        &mut crate::brush_library::BrushLibraryHost,
        &mut crate::host::RunningEdits,
    ) -> R,
) -> R {
    state.bubbles.interaction.set_work_area(bubble_work_area(
        state.snapshot.as_deref(),
        layout.resolved.as_deref(),
        viewport,
    ));
    let mut offsets = Vec::new();
    state.layout.scroll_hit_offsets(Some(state), None, &mut offsets);
    let live: &[BubblePresentation] = state.snapshot.as_deref().map_or(&[], |s| &s.bubbles[..]);
    let placements = state.snapshot.as_deref().map_or(&[][..], |s| &s.bubble_placements[..]);
    let host_layout = &state.layout;
    let drop_at = |pos, lifted| drop_surface_for_bubble(Some(host_layout), &offsets, source, pos, lifted);
    let mut next_seq = || state.shell.next_action_seq();
    f(&mut state.bubbles.interaction, live, placements, &drop_at, &mut next_seq, &mut state.brush_settings.library, &mut state.running_edits)
}

pub(crate) fn bubble_work_area(
    snapshot: Option<&UiSnapshot>,
    resolved: Option<&layer_ui::ResolvedLayout>,
    viewport: [f32; 2],
) -> Option<layer_ui::Bounds> {
    if let Some(snap) = snapshot && snap.layout.workspace.zen_mode {
        return Some(snap.layout.workspace.layout.free_area(viewport));
    }
    resolved.map(|layout| layout.work_area)
}

fn palettes_menu(layout: &crate::host::LayoutTree, id: u32) -> Option<AppIntent> {
    let (rect, hit) = layout.hits.iter_entries().find(|(_, _, _, hit)| layout.parts.bubble(**hit) == Some(BubblePart::PaletteMenu { id }))
        .map(|(rect, _, _, hit)| (*rect, *hit))?;
    crate::popup::button_menu(layout.snapshot.as_deref()?, layer_ui::ContextTarget::BubblePalettes { id }, rect, (hit.mount, Some(menu_opener(id))))
}

fn bubble_down(layout: &crate::host::LayoutTree, hit: LocalHit) -> Option<BubbleDown<'_>> {
    let part = layout.parts.bubble(hit)?;
    let presented = layout.snapshot.as_deref()?.bubbles.iter().find(|b| b.view.id == part.id())?;
    Some(BubbleDown { part, presented, face: crate::targets::bubble_face_rect(layout, part.id())? })
}

pub(crate) fn gesture_offers(layout: &crate::host::LayoutTree, hit: LocalHit, source: ctk::PointerSource, pos: [f32; 2]) -> ctk::LeafOffers {
    let Some(down) = bubble_down(layout, hit) else { return ctk::LeafOffers::NONE };
    let mut offers = BubbleInteraction::gesture_offers(down, source, pos);
    if matches!(
        layout.parts.bubble(hit),
        Some(BubblePart::Face { .. } | BubblePart::HistoryHalf { .. } | BubblePart::Wheel { .. })
    ) {
        offers.drag_keeps = Some(layer_ui::steer_quick_menu_drag());
    }
    offers
}

pub(crate) fn additional_contact_reach(layout: &crate::host::LayoutTree, hit: LocalHit) -> Option<ctk_scene::Rect> {
    let down = bubble_down(layout, hit)?;
    let half = down.presented.view.reach() + layer_ui::SECOND_FINGER_REACH;
    let (x, y) = (down.face.x + down.face.width * 0.5, down.face.y + down.face.height * 0.5);
    Some(ctk_scene::Rect::new(x - half, y - half, half * 2., half * 2.))
}

pub(crate) fn shares_chord_target(layout: &crate::host::LayoutTree, first: LocalHit, second: LocalHit) -> bool {
    match (layout.parts.bubble(first), layout.parts.bubble(second)) {
        (Some(a), Some(b)) => {
            a.id() == b.id()
                && !matches!(
                    (a, b),
                    (BubblePart::Ring { ring_index: i, .. }, BubblePart::Ring { ring_index: j, .. }) if i != j
                )
        }
        _ => true,
    }
}

pub(crate) fn menu_opener(id: u32) -> accesskit::NodeId {
    BubbleA11y::new(a11y::WORKSPACE_CONTAINER_NODE_ID, id, BUBBLE_NODE_BASE).root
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
        if bubble.view.card.is_some() || bubble.view.kind == layer_ui::BubbleKind::Layers {
            **self.panel_output.get_or_insert_with(Box::default) = PanelRenderOutput::default();
        } else {
            self.panel_output = None;
        }
        build_bubble(snap, bubble, ctx, out, self.panel_output.as_deref_mut());
    }
}
pub(crate) fn bubble_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| {
        s.bubbles.iter().any(|b| b.view.id == id)
            && !(s.customization.quick_menu_drag.as_ref().is_some_and(|d| d.copy)
                && s.bubble_placements.iter().any(|p| p.id == id && p.lifted))
    })
}
pub(crate) fn bubble_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some(snap) = ctx.frame().snapshot else { return [0.0, 0.0] };
    let s = ctx.state();
    s.bubbles.interaction.placement_for(id, &snap.bubble_placements).center
}

fn layer_thumbnail(snap: &UiSnapshot, bubble: &BubblePresentation, ctx: &CapyCtx<'_>, output: Option<&mut PanelRenderOutput>) -> Option<u64> {
    let layer = bubble.view.layer.filter(|_| bubble.view.card.is_none())?;
    let revision = snap.document.layers.iter().find(|current| current.id == layer)?.paint_revision;
    let cached = ctx.state().panels.shared.layer_thumbnails.get(&(snap.document.document_file.drawing, layer, false)).copied();
    if let Some(output) = output.filter(|_| cached.is_none_or(|(cached, _)| cached != revision)) { output.requested_thumbnails.push((layer, revision, false)); }
    cached.map(|(_, texture)| texture)
}

fn build_bubble(snap: &UiSnapshot, bubble: &BubblePresentation, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>, mut output: Option<&mut PanelRenderOutput>) {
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
    let mut parts = crate::targets::MountedParts::take_bubble(&s.parts_builder, mount);
    out.set_root_transform(tx);
    let textures = BubbleTextures { stamp: s.bubbles.stamp_textures.get(&id).copied(), layer: layer_thumbnail(snap, bubble, ctx, output.as_deref_mut()) };
    let swatch = |p| s.panels.shared.brush_swatch(p);
    let wheel_display = (layer_ui_kit::components::charts::hdr_headroom(bubble.color.is_some(), snap.display_headroom), snap.sdr_rendition);
    let card_moving = interaction.card_content_moving(id, &snap.bubble_placements, f.splice_moved.contains(&owner));
    let res = out.with_transform(tx, |out| {
        let painted = paint_bubble(
            out,
            &f.theme,
            bubble,
            textures,
            swatch,
            wheel_display,
            visual,
            &interaction.motion_frame(bubble),
            Some(ids),
            BubbleSurfaceSlots {
                chooser: crate::hit::BUBBLE_SLOT_CHOOSER,
                pill: crate::hit::BUBBLE_SLOT_PILL,
                card: crate::hit::BUBBLE_SLOT_CARD,
            },
            |part| parts.register_hit(mount, part.part_key(), part),
        );
        if let (Some(card), Some(output)) = (&bubble.view.card, output) {
            out.in_surface(crate::hit::BUBBLE_SLOT_CARD, |out| {
                out.stamp_owner(owner);
                out.with_clip(painted.clip.0, painted.clip.1, |out| out.with_surface_motion(card_moving, |out| {
                    paint_mounted_panel(s, f, &f.theme, out, PanelSlot::Bubble(id), card_panel(card), (painted.face_rect, painted.clip.1), ids.card, snap, None, output);
                }));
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
        .tap(bubble, req)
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
        session.set_host_attention(true);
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
                action: BubbleAction::Drag { grab, phase, position: pos, viewport: vp, velocity: None, drop_under: layer_ui::DropSurface::Canvas },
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
    fn an_open_drawer_covers_the_bubble_beneath_it() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        use crate::hit::{ComponentKey, PanelSlot};
        let anchors: Vec<layer_ui::TileAnchor> = session.state().workspace.layout.panels.iter().flat_map(|cfg| match &cfg.content {
            layer_ui::PanelContent::Toolbar { tiles, .. } => tiles.iter().map(|t| layer_ui::TileAnchor { panel: cfg.id, tile: t.id }).collect(),
            _ => Vec::new(),
        }).collect();
        let toggle_for = |anchor| UiAction::Customize { action: layer_ui::CustomizationAction::ToggleToolDrawer { anchor } };
        let anchor = anchors.into_iter().find(|&anchor| session.dispatch(toggle_for(anchor)).is_ok() && session.state().customization.drawer.is_some())
            .expect("a toolbar tile that opens a drawer");
        let toggle = toggle_for(anchor);
        let mut host = WorkspaceHost::new();
        let mut prev = snap(&mut session, None, 1);
        let mut seq = 1;
        let mut settle = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, prev: &mut Arc<UiSnapshot>, from: u64| {
            for step in 0..12 {
                seq += 1;
                let t = from + step * 50_000_000;
                *prev = snap(session, Some(prev), seq);
                host.update_snapshot(prev.clone(), t);
                for action in host.build_scene(vp, 1., Some(true), t).actions { let _ = session.dispatch(action); }
            }
        };
        settle(&mut session, &mut host, &mut prev, 0);
        let drawer = host.target_rect(TargetQuery::Drawer).expect("the open drawer");
        session.dispatch(toggle.clone()).unwrap();
        settle(&mut session, &mut host, &mut prev, 1_000_000_000);
        let id = spawn_bubble(&mut session, grab, [drawer.x + drawer.width * 0.5, drawer.y + drawer.height * 0.5]);
        session.dispatch(toggle).unwrap();
        settle(&mut session, &mut host, &mut prev, 2_000_000_000);
        let center = prev.bubble_placements.iter().find(|b| b.id == id).expect("the bubble stays").center;
        let drawer = host.target_rect(TargetQuery::Drawer).expect("the reopened drawer");
        assert!(drawer.contains(center), "the bubble at {center:?} lies beneath the drawer {drawer:?}");
        let (_, owner, _, _) = host.latest_layout().hits.hit_test_owned(center).expect("a hit at the bubble's centre");
        assert!(matches!(owner, ComponentKey::Drawer(_) | ComponentKey::Panel(PanelSlot::Drawer(_), _)), "the drawer is in front of the bubble, got {owner:?}");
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
        session.set_host_attention(true);
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        let snap0 = snap(&mut session, None, 1);
        let color = snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().color.as_ref().unwrap();
        let local = color.intensity.geometry.point(0.55);
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let point = [center[0] + local[0], center[1] + local[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0.clone(), 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(draw) if draw.rect.x < 0. && draw.rect.y < 0.)
            && layer_ui_kit::color_shaders::is_color_control_cmd(c, layer_ui_kit::color_shaders::ColorControlKind::HdrArc)));
        let thumb = |built: &crate::BuiltScene, snapshot: &UiSnapshot| {
            let at = snapshot.bubbles.iter().find(|b| b.view.id == id).unwrap().color.as_ref().unwrap().intensity.point;
            built.scene.display_list.commands.iter().filter_map(|c| match c {
                DrawCmd::QuadSdf { rect, shape: ctk_scene::ShapeKind::Circle, border_width, .. } if *border_width == 2.
                    && (rect.x + rect.width * 0.5 - at[0]).hypot(rect.y + rect.height * 0.5 - at[1]) < 0.01 => Some(rect.width * 0.5 - 1.),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let resting = thumb(&built, &snap0);
        let mut held = snap0.clone();
        for (phase, t) in [(ContactPhase::Down, 2_000_000), (ContactPhase::Up, 600_000_000)] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, t);
            assert!(update.ui_actions().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Intensity { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
            if phase == ContactPhase::Down {
                held = snap(&mut session, Some(&held), 2);
                host.update_snapshot(held.clone(), t);
                host.build_scene(vp, 1., Some(true), t);
                let grown = thumb(&host.build_scene(vp, 1., Some(true), t + 500_000_000), &held);
                assert!(matches!((&resting[..], &grown[..]), ([rest], [grown]) if (grown / rest - 1.4).abs() < 1e-3), "holding the arc grows its thumb: {resting:?} {grown:?}");
            }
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
        let [w, h] = layer_ui_kit::components::controls::BrushSwatchTexture::BUNDLED_SIZE;
        host.set_brush_swatch(brush, 1, 0x1234, w, h, false);
        assert!(ctk::async_results::take_invalidation());
        for (i, dark) in [true, false, true].into_iter().enumerate() {
            let built = host.build_scene(vp, 1., Some(dark), i as u64 + 1);
            assert!(!built.panels.requested_brush_swatches.contains(&brush));
            let aspect = layer_ui::SWATCH_FRAME[0] as f32 / layer_ui::SWATCH_FRAME[1] as f32;
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c,
                DrawCmd::Image { texture_id: 0x1234, rect, uv, tint, .. } if (uv[1] > 0.5) == dark
                    && tint[..3] == [1.; 3] && (rect.width / rect.height - aspect).abs() < 0.01 && rect.height <= 22.)));
        }
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 2_000_000);
            assert!(update.ui_actions().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Choose { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.into_ui_actions() { session.dispatch(action.clone()).unwrap(); }
        }
        assert_eq!(session.state().brush.preset, brush);
    }

    #[test]
    fn layers_bubble_face_shows_the_layer_thumbnail_and_the_layer_count_like_gtk() {
        use layer_ui::{LayerAction, Panel};
        use ctk_scene::DrawCmd;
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
        for _ in 0..2 { session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap(); }
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        session.dispatch(UiAction::Bubble { action: BubbleAction::Close { id } }).unwrap();
        let folded = (*snap(&mut session, None, 1)).clone();
        let view = folded.bubbles.iter().find(|b| b.view.id == id).unwrap().view.clone();
        assert!(view.card.is_none());
        assert!(view.layers >= 3, "{} layers", view.layers);
        let layer = view.layer.expect("the face shows the current layer");
        let mut host = WorkspaceHost::new();
        let s0 = std::sync::Arc::new(folded);
        host.update_snapshot(s0.clone(), 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        let revision = s0.document.layers.iter().find(|current| current.id == layer).unwrap().paint_revision;
        assert!(built.panels.requested_thumbnails.contains(&(layer, revision, false)), "the face asks for its layer thumbnail");
        host.set_layer_thumbnail(s0.document.document_file.drawing, layer, false, revision, 0x5151);
        assert!(ctk::async_results::take_invalidation());
        let built = host.build_scene(vp, 1., Some(true), 2);
        let commands = &built.scene.display_list.commands;
        assert!(commands.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 0x5151, .. })), "the face paints the thumbnail");
        let count = view.layers.to_string();
        assert!(commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if *run.text == *count)), "the face shows the layer count {count}");
    }

    #[test]
    fn lb2_a_layers_card_scrolls_the_editing_layer_into_view_like_gtk() {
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
        let bottom = session.state().layers.last().unwrap().id;
        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: bottom, mask: false } }).unwrap();
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        if session.bubbles().iter().find(|b| b.id == id).unwrap().card.is_none() {
            session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id, position: [0.; 2] } }).unwrap();
        }
        let layers_key = ComponentKey::Panel(PanelSlot::Bubble(id), Panel::Layers);
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::Bubble { action: BubbleAction::MeasureCard { .. } })) {
            session.dispatch(measure.clone()).unwrap();
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(s1, 1);
        host.build_scene(vp, 1., Some(true), 1);
        let layout = host.latest_layout();
        let list = layout.hits.iter_entries().find_map(|(r, _, owner, hit)| (*owner == layers_key
            && matches!(layout.parts.panel(*hit)?.1, PanelPart::ScrollArea { .. })).then_some(*r)).expect("the card's layer list");
        let row = layout.hits.iter_entries().find_map(|(r, _, owner, hit)| (*owner == layers_key
            && matches!(layout.parts.panel(*hit)?.1, PanelPart::LayerRow { id, .. } if id == bottom)).then_some(*r)).expect("the editing row is mounted");
        let offset = layout.scroll_bindings.iter().find(|(_, binding)| binding.viewport_rect == list).map_or(0.0, |(_, binding)| binding.built_offset_y);
        assert!(offset > 0.0, "the list scrolled to the bottom layer");
        assert!(row.y - offset >= list.y - 0.5 && row.max_y() - offset <= list.max_y() + 0.5, "the editing row is in view: {row:?} {list:?} {offset}");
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
                PanelPart::LayerRow { id, geometry, .. } if s1.document.layers.iter().any(|l| l.id == id && l.has_thumbnail && !l.adjustment_effect) => Some((id, geometry.at_hit(*r).thumb)),
                _ => None,
            }
        }).expect("mounted thumbnail row");
        let rev = s1.document.layers.iter().find(|l| l.id == row_id).unwrap().paint_revision;
        assert!(built.panels.requested_thumbnails.contains(&(row_id, rev, false)));
        host.set_layer_thumbnail(s1.document.document_file.drawing, row_id, false, rev, 0x1234);
        assert!(ctk::async_results::take_invalidation());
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
            (point, row, bounds, action)
        };
        let (start, row, bounds, tap) = source(&host);
        let pointer = |host: &mut WorkspaceHost, phase, point, time| host.pointer_event(phase, PointerButton::Primary, point, vp, time);
        assert!(pointer(&mut host, ContactPhase::Down, start, 1).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Up, start, 2).ui_actions().eq([&tap]));
        let inside = [start[0], (row.max_y() + 12.).min(bounds.max_y() - 1.)];
        assert!(inside[1] > row.max_y() + 8.);
        assert!(pointer(&mut host, ContactPhase::Down, start, 3).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Move, inside, 4).ui_actions().next().is_none());
        assert!(pointer(&mut host, ContactPhase::Up, inside, 5).ui_actions().next().is_none());
        assert!(host.touch_event(10, ContactPhase::Down, start, vp, 6).ui_actions().next().is_none());
        let touch = host.touch_event(10, ContactPhase::Move, [start[0], start[1] - 20.], vp, 7);
        assert!(touch.ui_actions().next().is_none());
        assert!(host.touch_event(10, ContactPhase::Cancel, start, vp, 8).ui_actions().next().is_none());

        let _ = host.build_scene(vp, 1., Some(true), 9);
        let (start, _, bounds, _) = source(&host);
        let area = s0.layout_input.resolve(vp).work_area;
        let dest = [area.x + area.width * 0.5, area.y + area.height * 0.5];
        assert!(!bounds.contains(dest));
        assert!(pointer(&mut host, ContactPhase::Down, start, 10).ui_actions().next().is_none());
        let crossed = pointer(&mut host, ContactPhase::Move, dest, 11);
        let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
        assert!(crossed.ui_actions().eq([ContactPhase::Down, ContactPhase::Move].map(|phase| UiAction::Bubble {
            action: BubbleAction::Drag {
                grab,
                phase,
                position: dest,
                viewport: vp,
                velocity: None,
                drop_under: layer_ui::DropSurface::Canvas,
            }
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
            let actions: Vec<_> = update.ui_actions().collect();
            assert_eq!(actions.len(), 1);
            assert!(matches!(actions[0], UiAction::Bubble { action: BubbleAction::Drag { grab: g, phase: p, position: pos, viewport: v, .. } }
                if *g == grab && *p == phase && *pos == end && *v == vp));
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
        assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, vp, 600_000).consumed);
        let _ = host.build_scene(vp, 1.0, Some(true), 700_000);
        let cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, bc, vp, 800_000);
        assert!(cancel.consumed && cancel.ui_actions().next().is_none());
        let _ = host.build_scene(vp, 1.0, Some(true), 900_000);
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
        use accesskit::NodeId;
        use ctk::Interaction;
        const PULL_OUT_THRESHOLD: f32 = ctk::GesturePolicy::logical(1.).slop;
        let mut session = make_session();
        let id = spawn_bubble(&mut session, BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } }, [500., 360.]);
        let snapshot = snap(&mut session, None, 1);
        let bubbles = &snapshot.bubbles;
        let ids = BubbleA11y::new(NodeId(2), id, 100);
        let face = BubblePart::Face { id };
        let mut interaction = BubbleInteraction::default();
        let mut effect = BubbleFeedback::default();
        let [w, h] = bubbles[0].view.face;
        let face_rect = ctk_scene::Rect::new(100. - w * 0.5, 100. - h * 0.5, w, h);
        let input = |part: Option<BubblePart>| part.map(|part| BubbleDown { part, face: face_rect, presented: &bubbles[0] });
        let hooks = |seq| layer_ui_kit::components::bubble::BubbleDropHooks {
            placements: &snapshot.bubble_placements,
            drop_at: |_, _| layer_ui::DropSurface::Canvas,
            next_action_seq: move || seq,
        };
        let no_edit = |_, _, _| Some(None);
        let down = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(1, PointerPhase::Down, [100., 100.], [240., 240.], 0), input(Some(face)), bubbles, hooks(1), no_edit, &mut effect);
        assert!(down.consumed && down.ops.is_empty());
        let visual = |interaction: &BubbleInteraction| interaction.visual_state(id, &snapshot.bubble_placements, ids, |_, _| Interaction::HOVER);
        assert_eq!(visual(&interaction).face, Interaction::PRESSED);
        interaction.step_layout_motion(&snapshot.bubbles, &snapshot.bubble_placements, 0, &[], 0, false);
        let moved = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(1, PointerPhase::Move, [100. + PULL_OUT_THRESHOLD + 1., 100.], [240., 240.], 1), input(None), bubbles, hooks(1), no_edit, &mut effect);
        assert_eq!(moved.ops.len(), 2);
        assert!(visual(&interaction).lifted && effect == BubbleFeedback::Grabbing);
        assert_eq!(visual(&interaction).face, Interaction::NONE);
        let release_pos = [100. + PULL_OUT_THRESHOLD + 11., 100.];
        let _ = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(1, PointerPhase::Move, release_pos, [240., 240.], 2), input(None), bubbles, hooks(1), no_edit, &mut effect);
        interaction.step_layout_motion(&snapshot.bubbles, &snapshot.bubble_placements, 0, &[], 2, false);
        interaction.step_layout_motion(&snapshot.bubbles, &snapshot.bubble_placements, 0, &[], 60_000_001, false);
        assert!(visual(&interaction).lift_scale > 1.);
        assert!(visual(&interaction).lift_scale < layer_ui_kit::components::bubble::BUBBLE_LIFTED_SCALE);
        let up = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(1, PointerPhase::Up, release_pos, [240., 240.], 61_000_000),
            input(None), bubbles, hooks(8), no_edit, &mut effect);
        assert!(up.consumed && up.ops.len() == 1);
        assert!(!interaction.has_active_interaction(), "a released drag is no live contact");
        let session_center = snapshot.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
        for (acked, center) in [(7, release_pos), (9, session_center), (6, session_center)] {
            interaction.reconcile(acked);
            assert_eq!(interaction.placement_for(id, &snapshot.bubble_placements).center, center, "drawn with ack {acked}");
        }
        interaction.step_layout_motion(&snapshot.bubbles, &snapshot.bubble_placements, 9, &[], 62_000_000, true);
        assert_eq!(visual(&interaction).lift_scale, 1.);
        assert!(!interaction.has_layout_motion());
        let again = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(2, PointerPhase::Down, [100., 100.], [240., 240.], 70_000_000), input(Some(face)), bubbles, hooks(9), no_edit, &mut effect);
        assert!(again.consumed);
        let dragged = interaction.handle_pointer::<AppIntent, _, _, _>(&PointerEvent::touch(2, PointerPhase::Move, [100. + PULL_OUT_THRESHOLD + 5., 100.], [240., 240.], 71_000_000), input(None), bubbles, hooks(9), no_edit, &mut effect);
        assert_eq!(dragged.ops.len(), 2, "the next drag on the face moves the bubble although the last release was never acked");
        assert!(interaction.has_active_interaction());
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
        host.set_brush_swatch(1, 1, tex, 32, 8, false);
        assert!(ctk::async_results::take_invalidation());
        let expected_h = 32. * layer_ui::SWATCH_FRAME[1] as f32 / layer_ui::SWATCH_FRAME[0] as f32;
        let matches_face_swatch = |c: &DrawCmd| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.x == -16. && rect.width == 32.
                && (rect.y - (11. - expected_h * 0.5)).abs() < 0.01 && (rect.height - expected_h).abs() < 0.01
        );
        let preview = host.build_scene(vp, 1.0, Some(true), 100);
        assert!(preview.scene.display_list.commands.iter().any(matches_face_swatch), "idle brush bubble must use a real swatch texture receipt");
        host.set_brush_swatch(2, 2, tex, 32, 8, false);
        assert!(ctk::async_results::take_invalidation());
        assert_eq!(host.resident_brush_swatch_rev(1), None);
        let evicted = host.build_scene(vp, 1.0, Some(true), 200);
        assert!(evicted.panels.requested_brush_swatches.contains(&1));
        assert!(!evicted.scene.display_list.commands.iter().any(matches_face_swatch));
        host.set_brush_swatch(1, 3, tex, 32, 8, false);
        assert!(ctk::async_results::take_invalidation());
        assert_eq!(host.resident_brush_swatch_rev(1), Some(3));
        host.set_brush_swatch(1, 3, tex, 32, 8, false);
        assert!(!ctk::async_results::take_invalidation());
        let restored = host.build_scene(vp, 1.0, Some(true), 300);
        assert!(!restored.panels.requested_brush_swatches.contains(&1));
        assert!(restored.scene.display_list.commands.iter().any(matches_face_swatch));

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_000_000);
        assert!(host.has_pointer_capture());
        assert!(down.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position, .. } }
                if *id == brush_id
                    && (position[0] - p_start_local[0]).abs() < 1.0
                    && (position[1] - p_start_local[1]).abs() < 1.0
        )));
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, p_move, vp, 10_000_000);
        assert!(mv.ui_actions().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position, .. } }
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
        let resets = |actions: &[UiAction]| actions.iter().any(|a| match a {
            UiAction::Bubble { action: BubbleAction::ResetRing { .. } } => true,
            UiAction::Bubble { action: BubbleAction::AfterCancel { then, .. } } => matches!(then.as_ref(), BubbleAction::ResetRing { .. }),
            _ => false,
        });
        let dbl: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_060_000_000).into_ui_actions().collect();
        assert!(!resets(&dbl), "the second press resets only when it lifts");
        let lift = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_start, vp, 1_070_000_000);
        assert!(lift.ui_actions().any(|a| match a {
            UiAction::Bubble { action: BubbleAction::ResetRing { id, position } } => {
                *id == brush_id && (position[0] - p_start_local[0]).abs() < 1.0 && (position[1] - p_start_local[1]).abs() < 1.0
            }
            UiAction::Bubble { action: BubbleAction::AfterCancel { then, .. } } => matches!(
                then.as_ref(),
                BubbleAction::ResetRing { id, position }
                    if *id == brush_id && (position[0] - p_start_local[0]).abs() < 1.0 && (position[1] - p_start_local[1]).abs() < 1.0
            ),
            _ => false,
        }));

        let touch = |host: &mut WorkspaceHost, finger: u64, phase: ContactPhase, p: [f32; 2], ms: u64| -> Vec<UiAction> {
            host.touch_event(finger, phase, p, vp, ms * 1_000_000).into_ui_actions().collect()
        };
        let tap = |host: &mut WorkspaceHost, ms: u64| [touch(host, 1, ContactPhase::Down, p_start, ms), touch(host, 1, ContactPhase::Up, p_start, ms + 30)].concat();
        let pinch = |host: &mut WorkspaceHost, ms: u64| [touch(host, 1, ContactPhase::Down, p_start, ms), touch(host, 2, ContactPhase::Down, center, ms + 20),
            touch(host, 1, ContactPhase::Up, p_start, ms + 60), touch(host, 2, ContactPhase::Up, center, ms + 70)].concat();
        let pinch_then_tap = [pinch(&mut host, 3_000), tap(&mut host, 3_150)].concat();
        assert!(!resets(&pinch_then_tap), "a ring press a second finger cancels is not a click");
        let _ = tap(&mut host, 6_000);
        let touch_down2 = touch(&mut host, 2, ContactPhase::Down, p_start, 6_150);
        assert!(!resets(&touch_down2), "drag-capable bubble defers touch double-tap reset until release");
        let touch_up2 = touch(&mut host, 2, ContactPhase::Up, p_start, 6_190);
        assert!(resets(&touch_up2), "clean touch second tap resets on release");
        let _ = tap(&mut host, 7_000);
        let touch_drag2 = [
            touch(&mut host, 2, ContactPhase::Down, p_start, 7_150),
            touch(&mut host, 2, ContactPhase::Move, [p_start[0] + 57., p_start[1]], 7_170),
            touch(&mut host, 2, ContactPhase::Up, [p_start[0] + 57., p_start[1]], 7_190),
        ].concat();
        assert!(!resets(&touch_drag2), "a second touch press that drags past slop does not reset");
        let away = [p_start[0] + 57., p_start[1]];
        let first_wander = [touch(&mut host, 1, ContactPhase::Down, p_start, 9_000), touch(&mut host, 1, ContactPhase::Move, away, 9_020),
            touch(&mut host, 1, ContactPhase::Move, p_start, 9_040), touch(&mut host, 1, ContactPhase::Up, p_start, 9_050), tap(&mut host, 9_150)].concat();
        assert!(!resets(&first_wander), "a first touch press that strays past slop and comes back cannot seed a reset");
        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 12_000_000_000);
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_start, vp, 12_010_000_000);
        let mouse_wander: Vec<_> = [
            host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 12_060_000_000),
            host.pointer_event(ContactPhase::Move, PointerButton::Primary, away, vp, 12_070_000_000),
            host.pointer_event(ContactPhase::Move, PointerButton::Primary, p_start, vp, 12_080_000_000),
            host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_start, vp, 12_090_000_000),
        ].into_iter().flat_map(|o| o.into_ui_actions()).collect();
        assert!(!resets(&mouse_wander), "a mouse second press that strays and comes back does not reset");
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

    fn mounted_bubble(session: &mut UiSession<StubRenderer>, grab: BubbleGrab) -> (WorkspaceHost, u32, [f32; 2], f32) {
        let id = spawn_bubble(session, grab, [720., 450.]);
        let snapshot = snap(session, None, 1);
        let center = snapshot.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let diameter = snapshot.bubbles.iter().find(|b| b.view.id == id).unwrap().view.diameter;
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snapshot, 0);
        let _ = host.build_scene([1600., 1000.], 1., Some(true), 0);
        (host, id, center, diameter)
    }

    fn bubble_menu_open(host: &WorkspaceHost, id: u32) -> bool {
        matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu {
            menu: crate::popup::AppPopupKey::Context { target: layer_ui::ContextTarget::Bubble { id: open }, .. }, .. }) if *open == id)
    }

    fn bubble_drag(actions: &[UiAction], id: u32) -> Vec<ContactPhase> {
        actions.iter().filter_map(|a| match a {
            UiAction::Bubble { action: BubbleAction::Drag { grab: BubbleGrab::Bubble { id: grabbed }, phase, .. } } if *grabbed == id => Some(*phase),
            _ => None,
        }).collect()
    }

    #[test]
    fn holding_a_bubble_opens_its_menu_and_dragging_on_closes_it_and_moves_the_bubble() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let brush = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
        let (mut host, id, center, _) = mounted_bubble(&mut session, brush);
        assert!(host.touch_event(1, ContactPhase::Down, center, vp, 1_000_000).ui_actions().next().is_none());
        let due = host.next_timer_ns().expect("a resting finger arms the bubble menu");
        let held = host.tick_timers(due);
        assert!(bubble_menu_open(&host, id), "holding a bubble opens its menu");
        assert!(held.ui_actions().next().is_none(), "a hold is not a tap");
        let to = [center[0] + 60., center[1] + 40.];
        let moved: Vec<_> = host.touch_event(1, ContactPhase::Move, to, vp, due + 1_000_000).into_ui_actions().collect();
        assert!(host.active_menu_popup().is_none(), "dragging after the hold closes the menu");
        let released: Vec<_> = host.touch_event(1, ContactPhase::Up, to, vp, due + 2_000_000).into_ui_actions().collect();
        assert_eq!(bubble_drag(&[moved, released.clone()].concat(), id), [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up]);
        assert!(!released.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Tap { .. } })), "without choosing it");
        let _ = host.secondary_click(center, due + 900_000_000);
        assert!(bubble_menu_open(&host, id), "a right click opens the same menu");
    }

    #[test]
    fn two_fingers_on_the_color_bubble_tap_its_history_and_pinch_moves_and_resizes_it() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let (mut host, id, c, size) = mounted_bubble(&mut session, grab);
        let mut now = 1_000_000;
        let mut chord = |host: &mut WorkspaceHost, points: &[[f32; 2]]| {
            now += 1_000_000_000;
            let mut actions = Vec::new();
            for phase in [ContactPhase::Down, ContactPhase::Up] {
                for (finger, point) in points.iter().enumerate() {
                    now += 10_000_000;
                    actions.extend(host.touch_event(finger as u64 + 1, phase, *point, vp, now).into_ui_actions());
                }
            }
            actions
        };
        let [left, right, below] = [[c[0] - 20., c[1]], [c[0] + 20., c[1]], [c[0], c[1] + 24.]];
        let undo = chord(&mut host, &[left, right]);
        assert!(undo.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::Undo })), "two fingers undo: {undo:?}");
        assert!(bubble_drag(&undo, id).is_empty(), "and leave the ring where it is");
        let redo = chord(&mut host, &[left, right, below]);
        assert!(redo.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::Redo })), "three fingers redo: {redo:?}");

        now += 1_000_000_000;
        let mut drifting = Vec::new();
        for (phase, dy) in [(ContactPhase::Down, 0.), (ContactPhase::Move, 6.), (ContactPhase::Move, 12.), (ContactPhase::Up, 12.)] {
            for (finger, point) in [left, right].iter().enumerate() {
                now += 10_000_000;
                drifting.extend(host.touch_event(finger as u64 + 1, phase, [point[0], point[1] + dy], vp, now).into_ui_actions());
            }
        }
        assert!(drifting.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::Undo })), "a drifting tap undoes: {drifting:?}");
        assert_eq!(bubble_drag(&drifting, id).last(), Some(&ContactPhase::Cancel), "and puts the ring back where it was");
        assert!(!drifting.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Resize { .. } })), "at its old size: {drifting:?}");

        now += 1_000_000_000;
        let mut pinch = Vec::new();
        for (finger, x) in [(1, -24.), (2, 24.)] {
            now += 10_000_000;
            pinch.extend(host.touch_event(finger, ContactPhase::Down, [c[0] + x, c[1]], vp, now).into_ui_actions());
        }
        let at = |x: f32, step: f32| [c[0] + x * (1. + step * 0.12) + step * 6., c[1]];
        for step in 1..=6 {
            for (finger, x) in [(1, -24.), (2, 24.)] {
                now += 8_000_000;
                pinch.extend(host.touch_event(finger, ContactPhase::Move, at(x, step as f32), vp, now).into_ui_actions());
            }
        }
        for (finger, x) in [(1, -24.), (2, 24.)] {
            now += 8_000_000;
            pinch.extend(host.touch_event(finger, ContactPhase::Up, at(x, 6.), vp, now).into_ui_actions());
        }
        assert_eq!(bubble_drag(&pinch, id).first(), Some(&ContactPhase::Down));
        assert_eq!(bubble_drag(&pinch, id).last(), Some(&ContactPhase::Up));
        assert!(!pinch.iter().any(|a| matches!(a, UiAction::Color { .. })), "a pinch runs no color command");
        let before = session.state().colors.definition();
        for action in pinch { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().colors.definition(), before, "a pinch picks no color");
        session.step_bubbles(10_000_000_000);
        let after = snap(&mut session, None, 2);
        let view = &after.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        assert!(view.diameter > size + 10., "pinching enlarges the ring ({size} -> {})", view.diameter);
        assert!(after.bubble_placements.iter().find(|b| b.id == id).unwrap().center[0] > c[0] + 15., "two fingers move the ring");
    }

    #[test]
    fn a_lifted_pinch_keeps_its_size_until_the_resize_is_acked() {
        let vp = [1600., 1000.];
        for reduced in [false, true] {
            let mut session = make_session();
            let grab = color_tile(&mut session);
            let (mut host, id, c, size) = mounted_bubble(&mut session, grab);
            host.set_reduced_motion(reduced);
            let face = |host: &mut WorkspaceHost, now: u64| {
                let _ = host.build_scene(vp, 1., Some(true), now);
                crate::targets::bubble_face_rect(host.latest_layout(), id).unwrap().width
            };
            let mut now = 1_000_000_000;
            let mut actions = Vec::new();
            for step in 0..=6 {
                for (finger, x) in [(1, -24.), (2, 24.)] {
                    now += 8_000_000;
                    let phase = if step == 0 { ContactPhase::Down } else { ContactPhase::Move };
                    actions.extend(host.touch_event(finger, phase, [c[0] + x * (1. + step as f32 * 0.05) + step as f32 * 6., c[1]], vp, now).into_ui_actions());
                }
                let _ = face(&mut host, now);
            }
            let burned = host.peek_action_seq();
            for (finger, x) in [(1, -24.), (2, 24.)] {
                now += 8_000_000;
                actions.extend(host.touch_event(finger, ContactPhase::Up, [c[0] + x * 1.3 + 36., c[1]], vp, now).into_ui_actions());
            }
            let drag_up = host.peek_action_seq();
            assert_eq!(drag_up, burned + 1, "reduced={reduced}: lift reserves one action number before drag and resize");
            let resize = actions.pop().filter(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Resize { .. } })).expect("the lift resizes the ring");
            let mut held = vec![face(&mut host, now), face(&mut host, now + 8_000_000)];
            for action in actions { session.dispatch(action).unwrap(); }
            host.update_snapshot(snap(&mut session, None, drag_up), now + 16_000_000);
            held.push(face(&mut host, now + 16_000_000));
            session.dispatch(resize).unwrap();
            let resized = snap(&mut session, None, drag_up + 1);
            let diameter = resized.bubbles.iter().find(|b| b.view.id == id).unwrap().view.diameter;
            assert!(diameter > size + 40., "reduced={reduced}: the pinch enlarges the ring ({size} -> {diameter})");
            host.update_snapshot(resized, now + 16_000_000);
            let committed = face(&mut host, now + 16_000_000);
            for width in &held {
                assert!(*width >= diameter - 0.01 && *width <= diameter * layer_ui_kit::components::bubble::BUBBLE_LIFTED_SCALE + 0.01,
                    "reduced={reduced}: every frame before the resize is acked draws the pinched {diameter}, not {size}: {held:?}");
            }
            assert!((held[2] - committed).abs() < 0.01, "reduced={reduced}: the acked frame draws the same face: {} -> {committed}", held[2]);

            let mut session = make_session();
            let grab = color_tile(&mut session);
            let (mut host, id, c, size) = mounted_bubble(&mut session, grab);
            host.set_reduced_motion(reduced);
            let face = |host: &mut WorkspaceHost, now: u64| {
                let _ = host.build_scene(vp, 1., Some(true), now);
                crate::targets::bubble_face_rect(host.latest_layout(), id).unwrap().width
            };
            let mut now = 2_000_000_000;
            let mut actions = Vec::new();
            for step in 0..=6 {
                let spread = 60. - step as f32 * 5.;
                for (finger, sign) in [(1, -1.), (2, 1.)] {
                    now += 8_000_000;
                    let phase = if step == 0 { ContactPhase::Down } else { ContactPhase::Move };
                    actions.extend(host.touch_event(finger, phase, [c[0] + sign * spread, c[1]], vp, now).into_ui_actions());
                }
                let _ = face(&mut host, now);
            }
            for (finger, sign) in [(1, -1.), (2, 1.)] {
                now += 8_000_000;
                actions.extend(host.touch_event(finger, ContactPhase::Up, [c[0] + sign * 30., c[1]], vp, now).into_ui_actions());
            }
            let drag_up = host.peek_action_seq();
            for action in actions { session.dispatch(action).unwrap(); }
            let resized_pre_ack = snap(&mut session, None, drag_up);
            let diameter = resized_pre_ack.bubbles.iter().find(|b| b.view.id == id).unwrap().view.diameter;
            assert!(diameter < size - 70., "reduced={reduced}: shrink pinch reaches near min ({size} -> {diameter})");
            host.update_snapshot(resized_pre_ack, now + 16_000_000);
            let pre_ack = face(&mut host, now + 16_000_000);
            host.update_snapshot(snap(&mut session, None, drag_up + 1), now + 16_000_000);
            let committed = face(&mut host, now + 16_000_000);
            assert!(pre_ack >= diameter - 0.01 && pre_ack <= diameter * layer_ui_kit::components::bubble::BUBBLE_LIFTED_SCALE + 0.01,
                "reduced={reduced}: pre-ack snapshot with new diameter draws {diameter}, got {pre_ack}");
            assert!((pre_ack - committed).abs() < 0.01,
                "reduced={reduced}: pre-ack snapshot with new diameter matches acked frame: {pre_ack} -> {committed}");
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Device { Mouse, Touch, Pen }
    #[derive(Clone, Copy, Debug)]
    enum Gesture { Tap, DoubleTap, Hold, Nudge, Drag, DragOut, EdgeOut, Secondary, Pair(Spot) }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Outcome { Taps, Picks, Adjusts, Resets, Moves, LiftsByWheel, Resizes, Menu, PalettesMenu, Steps(i32), Nothing, Other }
    type Spot = fn([f32; 2], &layer_ui::BubbleView, &WorkspaceHost) -> [f32; 2];
    type Row = (Device, Gesture, Spot, Outcome);
    const VIEW: [f32; 2] = [1600., 1000.];
    const FACE: Spot = |c, _, _| c;
    const LEFT: Spot = |c, _, _| [c[0] - 12., c[1]];
    const WITHIN_SECOND_FINGER_REACH: Spot = |c, v, _| [c[0] + v.reach() + layer_ui::SECOND_FINGER_REACH - 10., c[1]];
    const BEYOND_SECOND_FINGER_REACH: Spot = |c, v, _| [c[0] + v.reach() + layer_ui::SECOND_FINGER_REACH + 10., c[1]];
    const RIGHT: Spot = |c, _, _| [c[0] + 12., c[1]];
    const PILL_NAME: Spot = |c, v, _| { let b = v.palette_bounds(); [c[0] + b.x + b.width * 0.5, c[1] + b.y + b.height * 0.5] };
    const PILL_PREVIOUS: Spot = |c, v, _| { let b = v.palette_bounds(); [c[0] + b.x + b.height * 0.5, c[1] + b.y + b.height * 0.5] };
    const PILL_NEXT: Spot = |c, v, _| { let b = v.palette_bounds(); [c[0] + b.x + b.width - b.height * 0.5, c[1] + b.y + b.height * 0.5] };
    const RING: Spot = |c, v, _| v.rings.iter().find(|r| r.enabled).map_or(c, |r| { let p = r.arc.point(0.5); [c[0] + p[0], c[1] + p[1]] });
    const LAYER_ROW: Spot = |_, v, host| {
        let key = crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Bubble(v.id), layer_ui::Panel::Layers);
        let layout = host.latest_layout();
        layout.hits.iter_entries().find_map(|(r, _, owner, hit)| (*owner == key
            && matches!(layout.parts.panel(*hit)?.1, crate::panels::PanelPart::LayerRow { .. })).then_some([r.x + r.width * 0.5, r.y + r.height * 0.5]))
            .expect("a layer row in the card")
    };

    fn open_menu(host: &WorkspaceHost) -> Option<layer_ui::ContextTarget> {
        match host.active_menu_popup().map(|m| &m.kind) {
            Some(ctk::PopupKind::Menu { menu: crate::popup::AppPopupKey::Context { target, .. }, .. }) => Some(*target),
            _ => None,
        }
    }

    fn perform(snapshot: &Arc<UiSnapshot>, (device, gesture, spot): (Device, Gesture, Spot), center: [f32; 2], view: &layer_ui::BubbleView) -> (Vec<UiAction>, Option<layer_ui::ContextTarget>) {
        let diameter = view.diameter;
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snapshot.clone(), 0);
        let _ = host.build_scene(VIEW, 1., Some(true), 0);
        let at = spot(center, view, &host);
        let send = |host: &mut WorkspaceHost, finger: u64, phase: ContactPhase, p: [f32; 2], now: u64| -> Vec<UiAction> {
            match device {
                Device::Mouse => host.pointer_event(phase, PointerButton::Primary, p, VIEW, now),
                Device::Touch => host.touch_event(finger, phase, p, VIEW, now),
                Device::Pen => host.pen_event_with_tool(0, phase, p, VIEW, now),
            }.into_ui_actions().collect()
        };
        let mut now = 1_000_000_000;
        let mut actions = Vec::new();
        let path: Vec<[f32; 2]> = match gesture {
            Gesture::Nudge => vec![at, [at[0] + 3., at[1] + 2.], [at[0] + 6., at[1] + 3.]],
            Gesture::Drag => (0..=6).map(|i| [at[0] + i as f32 * 8., at[1] + i as f32 * 4.]).collect(),
            Gesture::DragOut => (0..=12).map(|i| [at[0] - diameter * 1.3 * i as f32 / 12., at[1]]).collect(),
            Gesture::EdgeOut => (0..=12).map(|i| [at[0] + (VIEW[0] - 1. - at[0]) * i as f32 / 12., at[1]]).collect(),
            _ => vec![at],
        };
        match gesture {
            Gesture::Secondary => actions.extend(host.secondary_click(at, now).into_ui_actions()),
            Gesture::DoubleTap => for start in [now, now + 150_000_000] {
                actions.extend(send(&mut host, 1, ContactPhase::Down, at, start));
                actions.extend(send(&mut host, 1, ContactPhase::Up, at, start + 40_000_000));
            },
            Gesture::Hold => {
                actions.extend(send(&mut host, 1, ContactPhase::Down, at, now));
                let due = host.next_timer_ns().unwrap_or(now).max(now + ctk::LONG_PRESS_NS);
                actions.extend(host.tick_timers(due).into_ui_actions());
                let open = open_menu(&host);
                actions.extend(send(&mut host, 1, ContactPhase::Up, at, due + 1_000_000));
                return (actions, open);
            }
            Gesture::Pair(other) => {
                let fingers = [(1, at), (2, other(center, view, &host))];
                let mid = std::array::from_fn::<f32, 2, _>(|i| (fingers[0].1[i] + fingers[1].1[i]) * 0.5);
                let spread = |p: [f32; 2], step: f32| [mid[0] + (p[0] - mid[0]) * (1. + step * 0.12) + step * 6., mid[1] + (p[1] - mid[1]) * (1. + step * 0.12)];
                for (finger, p) in fingers { now += 10_000_000; actions.extend(send(&mut host, finger, ContactPhase::Down, p, now)); }
                for step in 1..=6 {
                    for (finger, p) in fingers { now += 8_000_000; actions.extend(send(&mut host, finger, ContactPhase::Move, spread(p, step as f32), now)); }
                }
                for (finger, p) in fingers { now += 8_000_000; actions.extend(send(&mut host, finger, ContactPhase::Up, spread(p, 6.), now)); }
            }
            _ => {
                actions.extend(send(&mut host, 1, ContactPhase::Down, path[0], now));
                for p in &path[1..] { now += 8_000_000; actions.extend(send(&mut host, 1, ContactPhase::Move, *p, now)); }
                actions.extend(send(&mut host, 1, ContactPhase::Up, path[path.len() - 1], now + 8_000_000));
            }
        }
        (actions, open_menu(&host))
    }

    fn outcome(actions: &[UiAction], menu: Option<layer_ui::ContextTarget>, id: u32) -> Outcome {
        let mut flat: Vec<&BubbleAction> = Vec::new();
        let mut cancelled_before_wheel = false;
        for a in actions {
            if let UiAction::Bubble { action } = a {
                if let BubbleAction::AfterCancel { then, .. } = action {
                    if matches!(then.as_ref(), BubbleAction::Drag { grab: BubbleGrab::Wheel { id: bid }, phase: ContactPhase::Down, .. } if *bid == id) {
                        cancelled_before_wheel = true;
                    }
                    flat.push(then);
                } else {
                    flat.push(action);
                }
            }
        }
        let phases = |want: BubbleGrab| flat.iter().filter_map(|a| match a {
            BubbleAction::Drag { grab, phase, .. } if *grab == want => Some(*phase),
            _ => None,
        }).collect::<Vec<_>>();
        let ended = |p: &[ContactPhase]| p.first() == Some(&ContactPhase::Down) && p.last() == Some(&ContactPhase::Up);
        let wheel_raw: Vec<_> = flat.iter().filter_map(|a| match a {
            BubbleAction::Wheel { id: w, phase, .. } if *w == id => Some(*phase), _ => None,
        }).collect();
        let wheel_cancelled_before_lift = wheel_raw.first() == Some(&ContactPhase::Down)
            && (wheel_raw.last() == Some(&ContactPhase::Cancel) || cancelled_before_wheel);
        let wheel = if wheel_raw.last() == Some(&ContactPhase::Cancel) || cancelled_before_wheel { Vec::new() } else { wheel_raw };
        let tap = flat.iter().any(|a| matches!(a, BubbleAction::Tap { id: t, .. } if *t == id));
        let resize = flat.iter().any(|a| matches!(a, BubbleAction::Resize { id: r, .. } if *r == id));
        let (moved, lifted) = (phases(BubbleGrab::Bubble { id }), phases(BubbleGrab::Wheel { id }));
        let still = moved.is_empty() && lifted.is_empty();
        let picked = wheel.first() == Some(&ContactPhase::Down);
        let steps: Vec<_> = flat.iter().filter_map(|a| match a {
            BubbleAction::Palette { id: p, step } if *p == id => Some(*step), _ => None,
        }).collect();
        let quiet = still && !tap && wheel.is_empty() && steps.is_empty();
        if quiet && menu == Some(layer_ui::ContextTarget::Bubble { id }) { return Outcome::Menu; }
        if quiet && menu == Some(layer_ui::ContextTarget::BubblePalettes { id }) { return Outcome::PalettesMenu; }
        if let [step] = steps[..] && still && !tap && menu.is_none() { return Outcome::Steps(step); }
        if ended(&lifted) && moved.is_empty() && wheel_cancelled_before_lift {
            return Outcome::LiftsByWheel;
        }
        if ended(&moved) && lifted.is_empty() && !tap && wheel.is_empty() { return if resize { Outcome::Resizes } else { Outcome::Moves }; }
        if tap && still && wheel.is_empty() { return Outcome::Taps; }
        let ring: Vec<_> = flat.iter().filter_map(|a| match a {
            BubbleAction::Ring { id: r, phase, .. } if *r == id => Some(*phase), _ => None,
        }).collect();
        let reset = flat.iter().any(|a| matches!(a, BubbleAction::ResetRing { id: r, .. } if *r == id));
        if reset && still && !tap { return Outcome::Resets; }
        if ended(&ring) && ring.contains(&ContactPhase::Move) && still && !tap { return Outcome::Adjusts; }
        if picked && wheel.last() == Some(&ContactPhase::Up) && still { return Outcome::Picks; }
        if menu.is_none() && flat.is_empty() { return Outcome::Nothing; }
        Outcome::Other
    }

    fn check_rows(grab: impl FnOnce(&mut UiSession<StubRenderer>) -> BubbleGrab, kind: layer_ui::BubbleKind, rows: &[Row]) {
        check_rows_after(grab, |_, _| {}, kind, rows);
    }

    fn check_rows_after(grab: impl FnOnce(&mut UiSession<StubRenderer>) -> BubbleGrab, prepare: impl FnOnce(&mut UiSession<StubRenderer>, u32),
        kind: layer_ui::BubbleKind, rows: &[Row]) {
        let mut session = make_session();
        let grab = grab(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        prepare(&mut session, id);
        let snapshot = snap(&mut session, None, 1);
        let view = &snapshot.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        assert_eq!(view.kind, kind);
        let center = snapshot.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let failures: Vec<_> = rows.iter().filter_map(|&(device, gesture, spot, expected)| {
            let (actions, menu) = perform(&snapshot, (device, gesture, spot), center, view);
            let got = outcome(&actions, menu, id);
            (got != expected).then(|| format!("{device:?} {gesture:?}: GTK {expected:?}, ctk {got:?} {actions:?}"))
        }).collect();
        assert!(failures.is_empty(), "{kind:?} bubble rows differ from GTK:\n{}", failures.join("\n"));
    }

    fn face_rows(spot: Spot, tap: Outcome) -> Vec<Row> {
        use {Device::*, Gesture::*};
        let mut rows = vec![(Mouse, Secondary, spot, Outcome::Menu), (Touch, Pair(RIGHT), LEFT, Outcome::Moves)];
        for device in [Mouse, Touch, Pen] {
            rows.extend([(device, Tap, spot, tap), (device, Nudge, spot, tap), (device, Drag, spot, Outcome::Moves), (device, EdgeOut, spot, Outcome::Moves)]);
            if device != Mouse { rows.push((device, Hold, spot, Outcome::Menu)); }
        }
        rows
    }

    fn control_grab(control: ToolbarControl) -> impl FnOnce(&mut UiSession<StubRenderer>) -> BubbleGrab {
        move |session| {
            let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
            session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            let layout = &session.state().workspace.layout;
            layout.panels.iter().find_map(|cfg| {
                let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                tiles.iter().find(|t| t.control == control).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
            }).or_else(|| layout.header.entries().find_map(|e| match e.item {
                layer_ui::HeaderItem::Tool { control: c } if c == control => Some(BubbleGrab::Header { id: e.id }),
                _ => None,
            })).unwrap_or_else(|| panic!("{control:?} is on a Painter toolbar or the title bar"))
        }
    }

    #[test]
    fn brush_bubble_gestures_match_gtk() {
        let grab = |_: &mut UiSession<StubRenderer>| BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
        let mut rows = face_rows(FACE, Outcome::Taps);
        rows.push((Device::Touch, Gesture::Pair(RING), FACE, Outcome::Moves));
        rows.push((Device::Touch, Gesture::Pair(WITHIN_SECOND_FINGER_REACH), FACE, Outcome::Moves));
        rows.push((Device::Touch, Gesture::Pair(BEYOND_SECOND_FINGER_REACH), FACE, Outcome::Nothing));
        for device in [Device::Mouse, Device::Touch, Device::Pen] {
            rows.extend([(device, Gesture::Drag, RING, Outcome::Adjusts), (device, Gesture::DoubleTap, RING, Outcome::Resets)]);
        }
        check_rows(grab, layer_ui::BubbleKind::Brush, &rows);
    }

    #[test]
    fn medium_bubble_gestures_match_gtk() {
        let grab = |_: &mut UiSession<StubRenderer>| BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } };
        check_rows(grab, layer_ui::BubbleKind::Medium, &face_rows(FACE, Outcome::Taps));
    }

    #[test]
    fn dial_bubble_gestures_match_gtk() {
        let control = ToolbarControl::Command { command: layer_ui::CommandId::DrawingBrush };
        let mut rows = face_rows(FACE, Outcome::Taps);
        rows.push((Device::Touch, Gesture::Pair(RING), FACE, Outcome::Moves));
        for device in [Device::Mouse, Device::Touch, Device::Pen] {
            rows.extend([(device, Gesture::Drag, RING, Outcome::Adjusts), (device, Gesture::DoubleTap, RING, Outcome::Resets)]);
        }
        check_rows(control_grab(control), layer_ui::BubbleKind::Dial, &rows);
    }

    #[test]
    fn controls_bubble_gestures_match_gtk() {
        check_rows(control_grab(ToolbarControl::ColorPicker), layer_ui::BubbleKind::Controls, &face_rows(FACE, Outcome::Taps));
    }

    #[test]
    fn history_bubble_gestures_match_gtk() {
        let undo: Spot = |c, _, _| [c[0] - layer_ui::HISTORY_BUBBLE[0] * 0.25, c[1]];
        let redo: Spot = |c, _, _| [c[0] + layer_ui::HISTORY_BUBBLE[0] * 0.25, c[1]];
        let mut rows = face_rows(undo, Outcome::Taps);
        rows.push((Device::Touch, Gesture::Pair(redo), undo, Outcome::Moves));
        let grab = |session: &mut UiSession<StubRenderer>| {
            let grab = control_grab(ToolbarControl::Command { command: layer_ui::CommandId::Undo })(session);
            session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
            grab
        };
        check_rows(grab, layer_ui::BubbleKind::History, &rows);
    }

    #[test]
    fn layers_bubble_gestures_match_gtk() {
        use {Device::*, Gesture::*};
        let rows = [
            (Mouse, Drag, LAYER_ROW, Outcome::Nothing), (Touch, Drag, LAYER_ROW, Outcome::Nothing), (Pen, Drag, LAYER_ROW, Outcome::Nothing),
            (Mouse, Secondary, LAYER_ROW, Outcome::Nothing), (Touch, Hold, LAYER_ROW, Outcome::Nothing),
        ];
        check_rows(control_grab(ToolbarControl::Panel { panel: layer_ui::Panel::Layers }), layer_ui::BubbleKind::Layers, &rows);
    }

    #[test]
    fn color_bubble_gestures_match_gtk() {
        use {Device::*, Gesture::*};
        let wheel: Spot = |c, _, _| [c[0] + 8., c[1] - 6.];
        let across: Spot = |c, _, _| [c[0] - 16., c[1] + 6.];
        let plate: Spot = |c, v, _| [c[0] - v.diameter * 0.5 + 3., c[1]];
        let mut rows = vec![(Mouse, Secondary, wheel, Outcome::Menu), (Touch, Pair(across), wheel, Outcome::Resizes), (Touch, Pair(plate), wheel, Outcome::Resizes)];
        for device in [Mouse, Touch, Pen] {
            rows.extend([
                (device, Tap, wheel, Outcome::Picks), (device, Nudge, wheel, Outcome::Picks), (device, Drag, wheel, Outcome::Picks),
                (device, DragOut, wheel, Outcome::LiftsByWheel), (device, Drag, plate, Outcome::Moves), (device, Tap, plate, Outcome::Taps),
                (device, Hold, wheel, Outcome::Picks),
            ]);
        }
        check_rows(control_grab(ToolbarControl::Color), layer_ui::BubbleKind::Color, &rows);
    }

    #[test]
    fn color_bubble_palette_pill_gestures_match_gtk() {
        use {Device::*, Gesture::*};
        let open_pill = |session: &mut UiSession<StubRenderer>, id: u32| {
            let view = session.bubbles().into_iter().find(|b| b.id == id).unwrap();
            session.dispatch(UiAction::Bubble { action: BubbleAction::SetOptions { id, options: layer_ui::BubbleOptions { palette: true, ..view.options } } }).unwrap();
            let view = session.bubbles().into_iter().find(|b| b.id == id).unwrap();
            let bead = view.beads.iter().find(|b| b.placement.bead == layer_ui::Bead::Palettes).expect("a palettes bead").placement.center;
            for phase in [ContactPhase::Down, ContactPhase::Up] {
                session.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id, phase, position: bead } }).unwrap();
            }
            assert!(session.bubbles().into_iter().find(|b| b.id == id).unwrap().pill.is_some(), "the palettes bead opens the palette name");
        };
        let mut rows = vec![(Mouse, Secondary, PILL_NAME, Outcome::Nothing), (Touch, Hold, PILL_NAME, Outcome::Nothing)];
        for device in [Mouse, Touch, Pen] {
            rows.extend([
                (device, Tap, PILL_PREVIOUS, Outcome::Steps(-1)), (device, Tap, PILL_NEXT, Outcome::Steps(1)),
                (device, Tap, PILL_NAME, Outcome::PalettesMenu), (device, Drag, PILL_NAME, Outcome::Nothing),
            ]);
        }
        check_rows_after(control_grab(ToolbarControl::Color), open_pill, layer_ui::BubbleKind::Color, &rows);
    }

    #[test]
    fn bubble_tap_rejects_past_slop_inside_target_back_and_displaced_up() {
        use super::BubblePart;
        use ctk_scene::Rect;

        let mut session = make_session();
        let color_grab = control_grab(ToolbarControl::Color)(&mut session);
        let face_grab = session.state().workspace.layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            tiles.iter().find(|t| t.control == ToolbarControl::Panel { panel: layer_ui::Panel::Layers })
                .map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
        }).expect("Layers tile in Painter layout");
        let brush_id = spawn_bubble(&mut session, face_grab, [780., 360.]);
        let _ = session.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: brush_id } });
        let face_snapshot = snap(&mut session, None, 1);

        let color_id = spawn_bubble(&mut session, color_grab, [520., 420.]);
        let view = session.bubbles().into_iter().find(|b| b.id == color_id).unwrap();
        session.dispatch(UiAction::Bubble { action: BubbleAction::SetOptions { id: color_id, options: layer_ui::BubbleOptions { palette: true, ..view.options } } }).unwrap();
        let view = session.bubbles().into_iter().find(|b| b.id == color_id).unwrap();
        let bead = view.beads.iter().find(|b| b.placement.bead == layer_ui::Bead::Palettes).expect("palettes bead").placement.center;
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            session.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id: color_id, phase, position: bead } }).unwrap();
        }
        let pill_snapshot = snap(&mut session, None, 2);

        let build_host = |s: &Arc<UiSnapshot>| {
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s.clone(), 0);
            let _ = host.build_scene(VIEW, 1., Some(true), 0);
            host
        };
        let pill_probe = build_host(&pill_snapshot);
        let face_probe = build_host(&face_snapshot);
        let find_part = |host: &WorkspaceHost, label: &str, pred: &dyn Fn(BubblePart) -> bool| -> Rect {
            host.latest_layout().hits.iter_entries().find_map(|(r, _, _, hit)| {
                host.latest_layout().parts.bubble(*hit).filter(|&p| pred(p)).map(|_| *r)
            }).unwrap_or_else(|| panic!("missing bubble target rect: {label}"))
        };
        let name_rect = find_part(&pill_probe, "palette_name", &|p| p == BubblePart::PaletteMenu { id: color_id });
        let prev_rect = find_part(&pill_probe, "palette_prev", &|p| p == BubblePart::PaletteStep { id: color_id, step: -1 });
        let next_rect = find_part(&pill_probe, "palette_next", &|p| p == BubblePart::PaletteStep { id: color_id, step: 1 });
        let face_rect = find_part(&face_probe, "blocked_face", &|p| p == BubblePart::Face { id: brush_id });
        let (pull_pos, pull_is_header) = face_probe.latest_layout().hits.iter_entries().find_map(|(r, _, _, hit)| {
            face_probe.latest_layout().parts.with_header(*hit, |h| match h {
                crate::header::HeaderPart::Item { item: layer_ui::HeaderItem::Tool { control }, .. }
                    if layer_ui::BubbleSource::for_control(*control).is_some() =>
                {
                    Some(([r.x + r.width * 0.5, r.y + r.height * 0.5], true))
                }
                _ => None,
            }).flatten().or_else(|| {
                face_probe.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    crate::panels::PanelPart::ToolbarTile { control, .. }
                        if layer_ui::BubbleSource::for_control(*control).is_some() =>
                    {
                        Some(([r.x + r.width * 0.5, r.y + r.height * 0.5], false))
                    }
                    _ => None,
                }).flatten()
            })
        }).expect("pullable tool tile or header tool");
        let pull_dest = [VIEW[0] * 0.5, VIEW[1] * 0.5];

        let span = |r: Rect, dx: f32| -> ([f32; 2], [f32; 2]) {
            let cy = r.y + r.height * 0.5;
            let start = [r.x + (r.width - dx).max(2.0) * 0.5, cy];
            let end = [start[0] + dx, cy];
            assert!(r.contains(start) && r.contains(end), "points {start:?}..{end:?} must stay inside {r:?}");
            (start, end)
        };
        let cases = [
            ("palette_name", &pill_snapshot, span(name_rect, 20.0), false),
            ("palette_prev", &pill_snapshot, span(prev_rect, 12.0), false),
            ("palette_next", &pill_snapshot, span(next_rect, 12.0), false),
            ("blocked_face", &face_snapshot, span(face_rect, 14.0), true),
        ];

        let mut failures = Vec::new();
        for (target_name, target_snap, (start, end), block_drag) in cases {
            for is_touch in [false, true] {
                let dev = if is_touch { "finger" } else { "mouse" };
                let send = |host: &mut WorkspaceHost, phase: ContactPhase, pos: [f32; 2], now: u64| -> Vec<UiAction> {
                    if is_touch {
                        host.touch_event(1, phase, pos, VIEW, now)
                    } else {
                        host.pointer_event(phase, PointerButton::Primary, pos, VIEW, now)
                    }.into_ui_actions().collect()
                };
                let start_blocker = |host: &mut WorkspaceHost, now: &mut u64| {
                    if !block_drag { return; }
                    *now += 10_000_000;
                    if is_touch {
                        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pull_pos, VIEW, *now);
                        *now += 10_000_000;
                        let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, pull_dest, VIEW, *now);
                    } else {
                        let _ = host.touch_event(2, ContactPhase::Down, pull_pos, VIEW, *now);
                        if !pull_is_header {
                            let due = host.next_timer_ns().unwrap_or(*now).max(*now + ctk::LONG_PRESS_NS);
                            *now = due;
                            let _ = host.tick_timers(*now);
                        }
                        *now += 10_000_000;
                        let _ = host.touch_event(2, ContactPhase::Move, [pull_pos[0], pull_pos[1] + 24.0], VIEW, *now);
                        *now += 10_000_000;
                        let _ = host.touch_event(2, ContactPhase::Move, pull_dest, VIEW, *now);
                    }
                    assert!(host.is_dragging_bubble(), "{target_name}/{dev}: blocker pull must be dragging");
                };
                let triggered = |host: &WorkspaceHost, acts: &[UiAction]| -> bool {
                    match target_name {
                        "palette_name" => open_menu(host) == Some(layer_ui::ContextTarget::BubblePalettes { id: color_id }),
                        "palette_prev" => acts.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Palette { id, step: -1 } } if *id == color_id)),
                        "palette_next" => acts.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Palette { id, step: 1 } } if *id == color_id)),
                        "blocked_face" => acts.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Tap { id, .. } } if *id == brush_id)),
                        _ => unreachable!(),
                    }
                };

                {
                    let mut host = build_host(target_snap);
                    let mut now = 1_000_000_000;
                    start_blocker(&mut host, &mut now);
                    now += 10_000_000;
                    let mut acts = send(&mut host, ContactPhase::Down, start, now);
                    now += 10_000_000;
                    acts.extend(send(&mut host, ContactPhase::Up, start, now));
                    if !triggered(&host, &acts) {
                        failures.push(format!("{target_name}/{dev} (plain_tap): failed to trigger (acts={acts:?})"));
                    }
                }

                for (kind, moves, up_pos, expect_trigger) in [
                    ("past_slop_inside", vec![end], end, false),
                    ("past_slop_and_back", vec![end, start], start, !block_drag),
                    ("displaced_up_no_move", vec![], end, false),
                ] {
                    let mut host = build_host(target_snap);
                    let mut now = 1_000_000_000;
                    start_blocker(&mut host, &mut now);
                    now += 10_000_000;
                    let mut acts = send(&mut host, ContactPhase::Down, start, now);
                    for p in moves {
                        now += 10_000_000;
                        acts.extend(send(&mut host, ContactPhase::Move, p, now));
                    }
                    now += 10_000_000;
                    acts.extend(send(&mut host, ContactPhase::Up, up_pos, now));
                    if triggered(&host, &acts) != expect_trigger {
                        failures.push(format!("{target_name}/{dev} ({kind}): expected triggered={expect_trigger} (acts={acts:?}, menu={:?})", open_menu(&host)));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "bubble tap slop regressions:\n{}", failures.join("\n"));
    }

    #[test]
    fn a_running_stroke_fades_its_bubbles_out_of_reach_until_after_it_ends() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let brush = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
        let (mut host, id, center, _) = mounted_bubble(&mut session, brush);
        let base = snap(&mut session, None, 2);
        let icon = base.bubbles.iter().find(|b| b.view.id == id).unwrap().view.icon;
        let with_fade = |faded: &[u32]| { let mut next = (*base).clone(); next.faded_bubbles = faded.into(); Arc::new(next) };
        let face_alpha = |host: &mut WorkspaceHost, now: u64| {
            let built = host.build_scene(vp, 1., Some(true), now);
            built.scene.display_list.commands.iter().filter_map(|c| match c {
                DrawCmd::Icon { tint, icon: drawn, rect, transform, .. } if drawn.as_str() == icon
                    && crate::tests::world_rect_of_cmd(&built.scene, *rect, *transform).contains(center) => Some(tint[3]),
                _ => None,
            }).fold(0f32, f32::max)
        };
        let reaches = |host: &mut WorkspaceHost, now: u64| host.touch_event(9, ContactPhase::Down, center, vp, now).consumed
            && host.touch_event(9, ContactPhase::Cancel, center, vp, now).consumed;
        host.update_snapshot(with_fade(&[id]), 10_000_000);
        let _ = face_alpha(&mut host, 10_000_000);
        assert!((face_alpha(&mut host, 200_000_000) - layer_ui::FADED_BUBBLE).abs() < 0.01, "a stroke near a bubble fades it");
        assert!(!reaches(&mut host, 200_000_000), "and lets contacts through to the canvas");
        host.update_snapshot(with_fade(&[]), 300_000_000);
        let _ = face_alpha(&mut host, 300_000_000);
        assert!((face_alpha(&mut host, 470_000_000) - layer_ui::FADED_BUBBLE).abs() < 0.01, "it waits after the stroke");
        let returning = face_alpha(&mut host, 550_000_000);
        assert!(returning > 0.25 && returning < 0.99, "then fades back in: {returning}");
        assert_eq!(face_alpha(&mut host, 700_000_000), 1.);
        assert!(reaches(&mut host, 700_000_000), "and takes contacts again");
    }

    #[test]
    fn bubble_drag_release_glides_from_the_release_frame_for_finger_pen_and_mouse_without_pause_or_step_back() {
        const FRAME: u64 = 16_666_667;
        let vp = [1600., 1000.];
        let assert_strictly_decreasing = |label: &str, last_drag: f32, post: &[f32], dir: f32| {
            let mut prev = last_drag;
            let mut deltas = Vec::new();
            for &x in post {
                deltas.push((x - prev) * dir);
                prev = x;
            }
            let moving = deltas.iter().rposition(|&d| d.abs() > 0.05).map_or(0, |i| i + 1);
            assert!(moving >= 5, "{label}: expected post-release glide, got {deltas:?}");
            assert!(deltas[0] > 5.0, "{label}: release frame paused or stepped back: {deltas:?}");
            for i in 0..moving {
                assert!(deltas[i] > 0.0, "{label}: zero or backwards frame at {i}: {deltas:?}");
                if i > 0 {
                    assert!(deltas[i] < deltas[i - 1] + 0.05, "{label}: step {i} did not decrease: {deltas:?}");
                }
            }
            assert!(deltas[moving - 1] < deltas[0] * 0.5, "{label}: glide did not slow down: {deltas:?}");
        };

        for (mode, kind) in [("finger", 0u8), ("pen", 1), ("mouse", 2)] {
            let mut session = make_session();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let brush = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
            let id = spawn_bubble(&mut session, brush, [920., 450.]);
            let mut s = snap(&mut session, None, 0);
            let start = s.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s.clone(), 0);
            let _ = host.build_scene(vp, 1., Some(true), 0);
            let mut seq = 0u64;
            let mut t = 1_000_000_000u64;
            let send = |host: &mut WorkspaceHost, phase: ContactPhase, pos: [f32; 2], at: u64| match kind {
                0 => host.touch_event(7, phase, pos, vp, at),
                1 => {
                    let p = match phase { ContactPhase::Down => ctk::PointerPhase::Down, ContactPhase::Move => ctk::PointerPhase::Move, ContactPhase::Up => ctk::PointerPhase::Up, ContactPhase::Cancel => ctk::PointerPhase::Cancel };
                    host.dispatch_pointer(ctk::PointerEvent::pen(8, p, pos, vp, at))
                }
                _ => host.pointer_event(phase, PointerButton::Primary, pos, vp, at),
            };
            let bubble_x = |host: &WorkspaceHost| {
                let r = host.target_rect(TargetQuery::Bubble(id)).expect("presented bubble");
                r.x + r.width * 0.5
            };
            let _ = host.build_scene(vp, 1., Some(true), t);
            let _ = send(&mut host, ContactPhase::Down, start, t);
            let mut pos = start;
            let mut last_drag_x = start[0];
            for _ in 0..8 {
                t += FRAME;
                pos[0] -= 20.0;
                let out = send(&mut host, ContactPhase::Move, pos, t);
                for action in out.into_ui_actions() {
                    seq = host.next_action_seq();
                    session.dispatch(action).unwrap();
                }
                let _ = host.build_scene(vp, 1., Some(true), t);
                last_drag_x = bubble_x(&host);
            }
            t += FRAME;
            let up = send(&mut host, ContactPhase::Up, pos, t);
            let up_actions: Vec<_> = up.into_ui_actions().collect();
            let mut up_delivered = false;
            let mut post_xs = Vec::new();
            for frame in 0..60u64 {
                if frame == 3 && !up_delivered {
                    for action in up_actions.iter().cloned() {
                        seq = host.next_action_seq();
                        session.dispatch(action).unwrap();
                    }
                    s = snap(&mut session, Some(&s), seq);
                    host.update_snapshot(s.clone(), t);
                    up_delivered = true;
                } else if up_delivered && session.bubbles_moving() {
                    let _ = session.step_bubbles(t);
                    s = snap(&mut session, Some(&s), seq);
                    host.update_snapshot(s.clone(), t);
                }
                let built = host.build_scene(vp, 1., Some(true), t);
                post_xs.push(bubble_x(&host));
                if !built.animating && up_delivered && !session.bubbles_moving() {
                    break;
                }
                t += FRAME;
            }
            assert_strictly_decreasing(mode, last_drag_x, &post_xs, -1.0);
            let desk_x = session.bubble_placements().into_iter().find(|p| p.id == id).unwrap().center[0];
            assert!((post_xs.last().unwrap() - desk_x).abs() < 1.0, "{mode}: UI settled {} vs desk {desk_x}", post_xs.last().unwrap());
        }

        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let brush = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
        let (mut host, id, start, _radius) = mounted_bubble(&mut session, brush);
        let mut s = snap(&mut session, None, 2);
        let mut t = 1_000_000_000u64;
        let _ = host.build_scene(vp, 1., Some(true), t);
        let work = host.resolved_layout().unwrap().work_area;
        let [lo, hi] = s.bubbles[0].center_bounds(work);
        let max_x = hi[0];
        let _ = host.touch_event(8, ContactPhase::Down, start, vp, t);
        let mut pos = start;
        for _ in 0..20 {
            t += FRAME;
            pos[0] = (pos[0] + 30.0).min(work.x + work.width - 10.0);
            let out = host.touch_event(8, ContactPhase::Move, pos, vp, t);
            for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
            let _ = host.build_scene(vp, 1., Some(true), t);
            let r = host.target_rect(TargetQuery::Bubble(id)).unwrap();
            assert!(r.x + r.width * 0.5 <= max_x + 0.5, "clamped during wall drag: {}", r.x + r.width * 0.5);
        }
        t += FRAME;
        let up = host.touch_event(8, ContactPhase::Up, pos, vp, t);
        for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
        s = snap(&mut session, Some(&s), 4);
        host.update_snapshot(s.clone(), t);
        for _ in 0..40 {
            if session.bubbles_moving() {
                let _ = session.step_bubbles(t);
                s = snap(&mut session, Some(&s), 4);
                host.update_snapshot(s.clone(), t);
            }
            let built = host.build_scene(vp, 1., Some(true), t);
            let at_wall = host.target_rect(TargetQuery::Bubble(id)).unwrap();
            let cx = at_wall.x + at_wall.width * 0.5;
            assert!(cx >= lo[0] - 0.5 && cx <= max_x + 0.05, "wall release stayed within bounds: {cx} vs [{}, {max_x}]", lo[0]);
            assert!(cx >= max_x - 10.0, "no snap-back at wall: {cx} vs {max_x}");
            if !built.animating && !session.bubbles_moving() { break; }
            t += FRAME;
        }
        let wall_desk_x = session.bubble_placements().into_iter().find(|p| p.id == id).unwrap().center[0];
        let wall_ui_r = host.target_rect(TargetQuery::Bubble(id)).unwrap();
        assert!((wall_ui_r.x + wall_ui_r.width * 0.5 - wall_desk_x).abs() < 1.0, "wall release settled {} vs desk {wall_desk_x}", wall_ui_r.x + wall_ui_r.width * 0.5);

        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let id = spawn_bubble(&mut session, brush, [920., 450.]);
        let s_pair = snap(&mut session, None, 0);
        let start = s_pair.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s_pair, 0);
        let mut t = 1_000_000_000u64;
        let _ = host.build_scene(vp, 1., Some(true), t);
        let _ = host.touch_event(9, ContactPhase::Down, start, vp, t);
        let mut pos = start;
        for _ in 0..6 {
            t += FRAME;
            pos[0] -= 20.0;
            let _ = host.touch_event(9, ContactPhase::Move, pos, vp, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
        }
        t += FRAME;
        let _ = host.touch_event(9, ContactPhase::Up, pos, vp, t);
        for _ in 0..3 {
            let _ = host.build_scene(vp, 1., Some(true), t);
            t += FRAME;
        }
        let caught_rect = host.target_rect(TargetQuery::Bubble(id)).unwrap();
        let caught_center = [caught_rect.x + caught_rect.width * 0.5, caught_rect.y + caught_rect.height * 0.5];
        assert!(caught_center[0] < pos[0] - 10.0, "bubble is mid-glide when caught");
        let _ = host.touch_event(10, ContactPhase::Down, caught_center, vp, t);
        t += FRAME;
        let _ = host.touch_event(10, ContactPhase::Move, [caught_center[0] + 25.0, caught_center[1]], vp, t);
        let _ = host.build_scene(vp, 1., Some(true), t);
        let moved_rect = host.target_rect(TargetQuery::Bubble(id)).unwrap();
        assert!(((moved_rect.x + moved_rect.width * 0.5) - (caught_center[0] + 25.0)).abs() < 1.0, "catching mid-glide continues from exact shown center");

        let mut session = make_session();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let id = spawn_bubble(&mut session, brush, [920., 450.]);
        let s_pair = snap(&mut session, None, 0);
        let start = s_pair.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s_pair, 0);
        let mut t = 1_000_000_000u64;
        let _ = host.build_scene(vp, 1., Some(true), t);
        let p0 = [start[0] - 12.0, start[1]];
        let p1 = [start[0] + 12.0, start[1]];
        let _ = host.touch_event(21, ContactPhase::Down, p0, vp, t);
        let _ = host.touch_event(22, ContactPhase::Down, p1, vp, t + 1_000_000);
        let mut dx = 0.0;
        let mut last_pair_x = start[0];
        for _ in 0..6 {
            t += FRAME;
            dx -= 20.0;
            let _ = host.touch_event(21, ContactPhase::Move, [p0[0] + dx, p0[1]], vp, t);
            let _ = host.touch_event(22, ContactPhase::Move, [p1[0] + dx, p1[1]], vp, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
            let r = host.target_rect(TargetQuery::Bubble(id)).unwrap();
            last_pair_x = r.x + r.width * 0.5;
        }
        t += FRAME;
        let _ = host.touch_event(21, ContactPhase::Up, [p0[0] + dx, p0[1]], vp, t);
        let _ = host.touch_event(22, ContactPhase::Up, [p1[0] + dx, p1[1]], vp, t);
        let mut pair_xs = Vec::new();
        for _ in 0..40 {
            let built = host.build_scene(vp, 1., Some(true), t);
            let r = host.target_rect(TargetQuery::Bubble(id)).unwrap();
            pair_xs.push(r.x + r.width * 0.5);
            if !built.animating { break; }
            t += FRAME;
        }
        assert_strictly_decreasing("two-finger pair", last_pair_x, &pair_xs, -1.0);
    }

    #[test]
    fn every_bubble_pullout_face_and_wheel_drag_follows_every_frame_and_glides_without_owner_acks() {
        use layer_ui::CommandId;
        const FRAME: u64 = 16_666_667;
        let vp = [1600., 1000.];
        let send = |host: &mut WorkspaceHost, device: u8, phase: ContactPhase, pos: [f32; 2], at: u64| match device {
            0 => host.pointer_event(phase, PointerButton::Primary, pos, vp, at),
            1 => {
                let p = match phase { ContactPhase::Down => ctk::PointerPhase::Down, ContactPhase::Move => ctk::PointerPhase::Move, ContactPhase::Up => ctk::PointerPhase::Up, ContactPhase::Cancel => ctk::PointerPhase::Cancel };
                host.dispatch_pointer(ctk::PointerEvent::pen(31, p, pos, vp, at))
            }
            _ => host.touch_event(32, phase, pos, vp, at),
        };
        let center_of = |host: &WorkspaceHost, id: u32| {
            let r = host.target_rect(TargetQuery::Bubble(id)).expect("presented bubble");
            [r.x + r.width * 0.5, r.y + r.height * 0.5]
        };
        let assert_moves_and_glides_unacked = |label: &str, host: &mut WorkspaceHost, device: u8, id: u32, start: [f32; 2], step_delta: [f32; 2], t: &mut u64| {
            let mut prev = center_of(host, id);
            let mut pos = start;
            for step in 1..=6 {
                *t += FRAME;
                pos = [pos[0] + step_delta[0], pos[1] + step_delta[1]];
                let out = send(host, device, ContactPhase::Move, pos, *t);
                assert!(out.needs_rebuild, "{label} step {step} must request rebuild");
                let _ = host.build_scene(vp, 1., Some(true), *t);
                let next = center_of(host, id);
                let moved = (next[0] - prev[0]).hypot(next[1] - prev[1]);
                assert!(moved > 1.0, "{label} froze at step {step}: prev={prev:?} next={next:?}");
                prev = next;
            }
            *t += FRAME;
            let _ = send(host, device, ContactPhase::Up, pos, *t);
            let mut glide_prev = prev;
            let mut moved_frames = 0usize;
            for _ in 0..8 {
                *t += FRAME;
                let _ = host.build_scene(vp, 1., Some(true), *t);
                let next = center_of(host, id);
                if (next[0] - glide_prev[0]).hypot(next[1] - glide_prev[1]) > 0.5 {
                    moved_frames += 1;
                }
                glide_prev = next;
            }
            assert!(moved_frames >= 3, "{label}: release glide must advance without owner acks, moved_frames={moved_frames}");
        };

        for (name, device) in [("mouse", 0u8), ("pen", 1), ("touch", 2)] {
            let mut session = make_session();
            let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
            session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let s0 = snap(&mut session, None, 0);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1., Some(true), 0);
            let header_tool = host.target_rect(TargetQuery::HeaderTool(ToolbarControl::Command { command: CommandId::DrawingBrush })).expect("sketch header brush");
            let start = [header_tool.x + header_tool.width * 0.5, header_tool.y + header_tool.height * 0.5];
            let area = s0.layout_input.resolve(vp).work_area;
            let spawn = [area.x + area.width * 0.35, area.y + area.height * 0.35];
            let mut t = 1_000_000_000u64;
            let _ = send(&mut host, device, ContactPhase::Down, start, t);
            t += FRAME;
            let pulled = send(&mut host, device, ContactPhase::Move, spawn, t);
            let mut seq = 0u64;
            for a in pulled.into_ui_actions() { seq = host.next_action_seq(); session.dispatch(a).unwrap(); }
            let s1 = snap(&mut session, Some(&s0), seq);
            let id = s1.bubbles[0].view.id;
            host.update_snapshot(s1, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
            assert_moves_and_glides_unacked(&format!("sketch-header-pull-{name}"), &mut host, device, id, spawn, [24., 10.], &mut t);

            let mut session = make_session();
            let _ = color_tile(&mut session);
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let s0 = snap(&mut session, None, 0);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1., Some(true), 0);
            let tile = host.latest_layout().hits.iter_entries().find_map(|(rect, _, _, hit)| {
                let (_, part) = host.latest_layout().parts.panel(*hit)?;
                matches!(part, crate::panels::PanelPart::ToolbarTile { control, .. } if layer_ui::BubbleSource::tears_without_hold(control)).then_some(*rect)
            }).expect("tearable toolbar tile");
            let start = [tile.x + tile.width * 0.5, tile.y + tile.height * 0.5];
            let spawn = [area.x + area.width * 0.4, area.y + area.height * 0.4];
            let mut t = 2_000_000_000u64;
            let _ = send(&mut host, device, ContactPhase::Down, start, t);
            t += FRAME;
            let pulled = send(&mut host, device, ContactPhase::Move, spawn, t);
            let mut seq = 0u64;
            for a in pulled.into_ui_actions() { seq = host.next_action_seq(); session.dispatch(a).unwrap(); }
            let s1 = snap(&mut session, Some(&s0), seq);
            let id = s1.bubbles[0].view.id;
            host.update_snapshot(s1, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
            assert_moves_and_glides_unacked(&format!("toolbar-tile-pull-{name}"), &mut host, device, id, spawn, [22., 12.], &mut t);

            let mut session = make_session();
            session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
            session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetPanelVisible { panel: layer_ui::Panel::Brushes, visible: true } }).unwrap();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let s0 = snap(&mut session, None, 0);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1., Some(true), 0);
            let row = host.latest_layout().hits.iter_entries().find_map(|(rect, _, _, hit)| {
                let (_, part) = host.latest_layout().parts.panel(*hit)?;
                matches!(part, crate::panels::PanelPart::ToolChoice { grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } }, .. }).then_some(*rect)
            }).expect("G-Pen choice");
            let start = [row.x + row.width * 0.5, row.y + row.height * 0.5];
            let area = s0.layout_input.resolve(vp).work_area;
            let spawn = [area.x + area.width * 0.4, area.y + area.height * 0.45];
            let mut t = 3_000_000_000u64;
            let _ = send(&mut host, device, ContactPhase::Down, start, t);
            t += FRAME;
            let pulled = send(&mut host, device, ContactPhase::Move, spawn, t);
            let mut seq = 0u64;
            for a in pulled.into_ui_actions() { seq = host.next_action_seq(); session.dispatch(a).unwrap(); }
            let s1 = snap(&mut session, Some(&s0), seq);
            let id = s1.bubbles[0].view.id;
            host.update_snapshot(s1, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
            assert_moves_and_glides_unacked(&format!("tool-set-pull-{name}"), &mut host, device, id, spawn, [22., 8.], &mut t);

            let mut session = make_session();
            let grab = color_tile(&mut session);
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let id = spawn_bubble(&mut session, grab, [700., 450.]);
            let s0 = snap(&mut session, None, 0);
            let view = &s0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
            let diameter = view.diameter;
            let center = s0.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0, 0);
            let mut t = 4_000_000_000u64;
            let _ = host.build_scene(vp, 1., Some(true), t);
            let wheel_pt = [center[0] + diameter * 0.12, center[1]];
            let lift_pt = [center[0] + diameter * 1.15, center[1]];
            let _ = send(&mut host, device, ContactPhase::Down, wheel_pt, t);
            t += FRAME;
            let _ = send(&mut host, device, ContactPhase::Move, lift_pt, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
            let first = center_of(&host, id);
            assert!((first[0] - center[0]).abs() < 0.5 && (first[1] - center[1]).abs() < 0.5, "wheel-lift-{name}: first drawn position must stay at wheel center {center:?}, got {first:?}");
            assert_moves_and_glides_unacked(&format!("wheel-lift-{name}"), &mut host, device, id, lift_pt, [24., 6.], &mut t);
        }

        let mut session = make_session();
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let s0 = snap(&mut session, None, 0);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1., Some(true), 0);
        let header_tool = host.target_rect(TargetQuery::HeaderTool(ToolbarControl::Command { command: CommandId::DrawingBrush })).unwrap();
        let start = [header_tool.x + header_tool.width * 0.5, header_tool.y + header_tool.height * 0.5];
        let area = s0.layout_input.resolve(vp).work_area;
        let mut t = 5_000_000_000u64;
        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, t);
        let mut actions = Vec::new();
        for step in 1..=4 {
            t += FRAME;
            let pt = [area.x + 120. + step as f32 * 30., area.y + 180. + step as f32 * 10.];
            actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, pt, vp, t).into_ui_actions());
        }
        t += FRAME;
        let release_pt = [area.x + 240., area.y + 220.];
        actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, release_pt, vp, t).into_ui_actions());
        let mut seq = 0u64;
        for a in actions { seq = host.next_action_seq(); session.dispatch(a).unwrap(); }
        let s1 = snap(&mut session, Some(&s0), seq);
        let id = s1.bubbles[0].view.id;
        host.update_snapshot(s1, t);
        let _ = host.build_scene(vp, 1., Some(true), t);
        let p0 = center_of(&host, id);
        t += FRAME;
        let _ = host.build_scene(vp, 1., Some(true), t);
        let p1 = center_of(&host, id);
        assert!((p1[0] - p0[0]).hypot(p1[1] - p0[1]) > 1.0, "fast pull-out released before spawn binds and glides: p0={p0:?} p1={p1:?}");
    }

    #[test]
    fn colliding_bubble_displaces_neighbor_into_moving_glass_without_double_coverage() {
        const FRAME: u64 = 16_666_667;
        let center_of = |host: &WorkspaceHost, id: u32| {
            let r = host.target_rect(TargetQuery::Bubble(id)).expect("presented bubble");
            [r.x + r.width * 0.5, r.y + r.height * 0.5]
        };
        let mut session = make_session();
        let vp = [1600., 1000.];
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let grab_a = BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } };
        let id_a = spawn_bubble(&mut session, grab_a, [620., 450.]);
        let grab_b = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
        let id_b = spawn_bubble(&mut session, grab_b, [740., 450.]);
        assert_ne!(id_a, id_b);
        let mut t = 1_000_000_000u64;
        for _ in 0..10 {
            t += FRAME;
            let _ = session.step_bubbles(t);
        }
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), t);
        let _ = host.build_scene(vp, 1., Some(true), t);
        t += 500_000_000;
        let rest = host.build_scene(vp, 1., Some(true), t);
        let b0 = center_of(&host, id_b);
        let b_rect = |center: [f32; 2]| ctk_scene::Rect::new(center[0] - 20., center[1] - 20., 40., 40.);
        let bubble_glass_modes = |built: &crate::BuiltScene, center: [f32; 2]| {
            built.scene.display_list.commands.iter().filter_map(|cmd| {
                let mode = match cmd {
                    DrawCmd::GlassPanel { mode, .. } | DrawCmd::GlassArc { mode, .. } => *mode,
                    _ => return None,
                };
                (!cmd.world_bounds(&built.scene.transforms).intersect(b_rect(center)).is_empty()).then_some(mode)
            }).collect::<Vec<_>>()
        };
        let rest_modes = bubble_glass_modes(&rest, b0);
        assert!(!rest_modes.is_empty() && rest_modes.iter().all(|&m| m == ctk_scene::GlassMode::CanvasBlur),
            "resting neighbor bubble uses CanvasBlur: {rest_modes:?}");

        let a0 = center_of(&host, id_a);
        t += FRAME;
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, a0, vp, t);
        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
        t += FRAME;
        let mv1 = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [a0[0] + 24., a0[1]], vp, t);
        for a in mv1.into_ui_actions() { session.dispatch(a).unwrap(); }
        t += FRAME;
        let into_b = [b0[0] - 4., b0[1]];
        let mv2 = host.pointer_event(ContactPhase::Move, PointerButton::Primary, into_b, vp, t);
        for a in mv2.into_ui_actions() { session.dispatch(a).unwrap(); }
        let s1 = snap(&mut session, Some(&s0), 2);
        host.update_snapshot(s1, t);
        let colliding = host.build_scene(vp, 1., Some(true), t);
        let b1 = center_of(&host, id_b);
        assert!((b1[0] - b0[0]).hypot(b1[1] - b0[1]) > 4.0, "dragging bubble A into B must displace B: b0={b0:?} b1={b1:?}");
        let move_modes = bubble_glass_modes(&colliding, b1);
        assert!(!move_modes.is_empty() && move_modes.iter().all(|&m| m == ctk_scene::GlassMode::CanvasBlur),
            "displaced neighbor bubble B stays CanvasBlur (presenter-owned): {move_modes:?}");

        t += FRAME;
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, into_b, vp, t);
        for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
        for step in 0..80 {
            t += FRAME;
            let _ = session.step_bubbles(t);
            let s = snap(&mut session, None, 3 + step);
            host.update_snapshot(s, t);
            let _ = host.build_scene(vp, 1., Some(true), t);
        }
        let settled = host.build_scene(vp, 1., Some(true), t + FRAME);
        let b_final = center_of(&host, id_b);
        let settled_modes = bubble_glass_modes(&settled, b_final);
        assert!(!settled_modes.is_empty() && settled_modes.iter().all(|&m| m == ctk_scene::GlassMode::CanvasBlur),
            "settled neighbor bubble B stays CanvasBlur: {settled_modes:?}");
    }

    #[test]
    fn brush_and_color_bubbles_draw_the_switcher_glass_and_the_layers_bubble_keeps_the_panels() {
        use layer_ui::{Panel, PreferenceAction, PreferenceId, PreferenceValue, Theme, Transparency};
        let vp = [1600., 1000.];
        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut session = UiSession::new(StubRenderer { color: doc.composition().color }, doc, [1600, 1000], Platform::Gtk).unwrap();
        let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let layers_ctrl = ToolbarControl::Panel { panel: Panel::Layers };
        layout.insert_tools(Panel::Toolbar, None, &[layers_ctrl]).unwrap();
        let tile_grab = |match_ctrl: &dyn Fn(ToolbarControl) -> bool| layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| match_ctrl(t.control))?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        });
        let brush_grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
        let color_grab = tile_grab(&|c| c == ToolbarControl::Color).expect("color tile");
        let layers_grab = tile_grab(&|c| c == layers_ctrl).expect("layers tile");
        session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);

        let brush_id = spawn_bubble(&mut session, brush_grab, [500., 450.]);
        let color_id = spawn_bubble(&mut session, color_grab, [800., 450.]);
        let layers_id = spawn_bubble(&mut session, layers_grab, [1100., 450.]);
        session.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: layers_id } }).unwrap();

        let mut seq = 1u64;
        for (choice, transparency) in [(2, Transparency::Medium), (0, Transparency::Off)] {
            session.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit { id: PreferenceId::Transparency, value: PreferenceValue::Choice(choice) },
            }).unwrap();
            assert_eq!(session.state().settings.transparency, transparency);
            for dark in [false, true] {
                seq += 1;
                let snapshot = (*snap(&mut session, None, seq)).clone();
                let mut host = WorkspaceHost::new();
                host.update_snapshot(std::sync::Arc::new(snapshot), 0);
                let (built, inventory) = host.build_scene_with_inventory(vp, 1.0, Some(dark), 1);
                let scene = &built.scene;
                let world = |rect, transform| crate::tests::world_rect_of_cmd(scene, rect, transform);
                let panel_at = |target: ctk_scene::Rect| {
                    scene.display_list.commands.iter().find_map(|c| match *c {
                        DrawCmd::GlassPanel { rect, transform, tint, contrast, .. }
                            if (world(rect, transform).x - target.x).abs() < 0.05
                                && (world(rect, transform).y - target.y).abs() < 0.05
                                && (world(rect, transform).width - target.width).abs() < 0.05
                                && (world(rect, transform).height - target.height).abs() < 0.05 => Some((tint, contrast)),
                        _ => None,
                    })
                };
                let switcher_rect = ctk_scene::Rect::from_array(inventory.header.workspace_switcher.expect("workspace switcher"));
                let switcher = panel_at(switcher_rect).expect("switcher glass panel");
                if transparency == Transparency::Medium {
                    assert!(switcher.1.is_some(), "dark={dark} {transparency:?}: switcher must carry a contrast rule");
                }
                let brush_face = panel_at(crate::targets::bubble_face_rect(host.latest_layout(), brush_id).expect("brush face")).expect("brush glass");
                let color_rect = crate::targets::bubble_face_rect(host.latest_layout(), color_id).expect("color face");
                let color_face = panel_at(color_rect).expect("color glass");
                let layers_face = panel_at(crate::targets::bubble_face_rect(host.latest_layout(), layers_id).expect("layers face")).expect("layers glass");
                assert_eq!(brush_face, switcher, "dark={dark} {transparency:?}: brush bubble face must match switcher");
                assert_eq!(color_face, switcher, "dark={dark} {transparency:?}: color bubble face must match switcher");
                let color_center = [color_rect.x + color_rect.width * 0.5, color_rect.y + color_rect.height * 0.5];
                let color_arc = scene.display_list.commands.iter().find_map(|c| match *c {
                    DrawCmd::GlassArc { center, transform, tint, contrast, .. } => {
                        let [tx, ty] = scene.transforms.world_offset(transform);
                        let p = [center[0] + tx, center[1] + ty];
                        ((p[0] - color_center[0]).hypot(p[1] - color_center[1]) < 1.0).then_some((tint, contrast))
                    }
                    _ => None,
                }).expect("HDR color bubble intensity band GlassArc");
                assert_eq!(color_arc, switcher, "dark={dark} {transparency:?}: HDR color band GlassArc must match switcher");
                let kind = if dark { Theme::Dark } else { Theme::Light };
                let palette = session.state().settings.palette(kind, Platform::Gtk, None);
                let panel_tint = layer_ui_kit::theme::color_from_glass(palette.glass.panel).0;
                assert_eq!(layers_face, (panel_tint, None), "dark={dark} {transparency:?}: layers bubble face must keep plain panel glass");
            }
        }
    }

    #[test]
    fn flicking_color_wheel_by_rim_into_quick_menu_returns_it_at_once() {
        use super::BubblePart;
        use crate::hit::ComponentKey;
        const FRAME: u64 = 16_666_667;
        let vp = [1600.0, 1000.0];
        let panel = layer_ui::Panel::QuickMenuToolbar(layer_ui::STARTER_QUICK_MENU_TOOLBAR_ID);

        for (mode, touch) in [("mouse", false), ("finger", true)] {
            let mut session = make_session();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let grab = color_tile(&mut session);
            let id = spawn_bubble(&mut session, grab, [500.0, 450.0]);
            session
                .dispatch(UiAction::QuickMenu {
                    action: layer_ui::QuickMenuAction::Open {
                        menu: layer_ui::STARTER_QUICK_MENU_ID,
                        tab: None,
                        origin: Some([920.0, 450.0]),
                    },
                })
                .unwrap();

            let mut host = WorkspaceHost::new();
            let mut seq = 1u64;
            let mut s = snap(&mut session, None, seq);
            host.update_snapshot(s.clone(), 0);
            let built0 = host.build_scene(vp, 1.0, Some(true), 0);
            if let Some((event, facts, viewport)) = built0.chrome {
                let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
            }
            let menu_rect = host.latest_layout().quick_menu_rect().expect("open quick menu");
            let view = &s.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
            let wheel_size = view.color.unwrap().wheel_size();
            let diameter = view.diameter;
            let old_center = s.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let tiles_before = session.state().workspace.layout.panel(panel).unwrap().tiles().len();

            let rim_pt = [old_center[0] + (wheel_size * 0.5 + diameter * 0.5) * 0.5, old_center[1]];
            let hit_part = host.latest_layout().hits.routed_hit_scrolled(rim_pt, &[])
                .and_then(|(h, _)| host.latest_layout().parts.bubble(h.target));
            assert_eq!(hit_part, Some(BubblePart::Face { id }), "{mode}: rim probe must hit color wheel rim");

            let drop_pt = [menu_rect.x + menu_rect.width * 0.5, menu_rect.y + menu_rect.height * 0.65];
            let send = |host: &mut WorkspaceHost, phase: ContactPhase, pos: [f32; 2], at: u64| {
                if touch {
                    host.touch_event(7, phase, pos, vp, at)
                } else {
                    host.pointer_event(phase, PointerButton::Primary, pos, vp, at)
                }
            };
            let dispatch_out = |host: &mut WorkspaceHost, session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome, seq: &mut u64| {
                for op in out.ops {
                    match op {
                        crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. }) => {
                            *seq = host.next_action_seq();
                            session.dispatch(action).unwrap();
                        }
                        crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                            let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
                        }
                        _ => {}
                    }
                }
            };

            let mut t = 1_000_000_000u64;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let down = send(&mut host, ContactPhase::Down, rim_pt, t);
            dispatch_out(&mut host, &mut session, down, &mut seq);

            let steps = 8usize;
            for step in 1..=steps {
                t += FRAME;
                let frac = step as f32 / steps as f32;
                let pos = [
                    rim_pt[0] + (drop_pt[0] - rim_pt[0]) * frac,
                    rim_pt[1] + (drop_pt[1] - rim_pt[1]) * frac,
                ];
                let mv = send(&mut host, ContactPhase::Move, pos, t);
                dispatch_out(&mut host, &mut session, mv, &mut seq);
                s = snap(&mut session, Some(&s), seq);
                host.update_snapshot(s.clone(), t);
                let _ = host.build_scene(vp, 1.0, Some(true), t);
            }

            t += FRAME;
            let up = send(&mut host, ContactPhase::Up, drop_pt, t);
            dispatch_out(&mut host, &mut session, up, &mut seq);
            assert_eq!(
                session.state().workspace.layout.panel(panel).unwrap().tiles().len(),
                tiles_before + 1,
                "{mode}: flicking color wheel into quick menu copies one tile"
            );

            s = snap(&mut session, Some(&s), seq);
            host.update_snapshot(s.clone(), t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);

            let check_at_old_place = |host: &WorkspaceHost, when: &str| {
                let rect = host.target_rect(TargetQuery::Bubble(id)).expect("color bubble drawn");
                let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                assert!(
                    (center[0] - old_center[0]).hypot(center[1] - old_center[1]) < 0.5,
                    "{mode} {when}: wheel drawn at {center:?}, expected {old_center:?}"
                );
                let hit_old = host.latest_layout().hits.routed_hit_scrolled(old_center, &[])
                    .map(|(h, _)| h.owner);
                assert_eq!(hit_old, Some(ComponentKey::Bubble(id)), "{mode} {when}: wheel hit at old place");
                let hit_drop = host.latest_layout().hits.routed_hit_scrolled(drop_pt, &[])
                    .map(|(h, _)| h.owner);
                assert_ne!(hit_drop, Some(ComponentKey::Bubble(id)), "{mode} {when}: wheel not hit at drop point");
            };
            check_at_old_place(&host, "first frame after ack");

            t += 1_000_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            check_at_old_place(&host, "one second later");
        }
    }

    #[test]
    fn second_finger_on_another_bubble_ring_does_not_pinch_or_cancel_first_ring() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } },
            [600.0, 400.0],
        );
        let s0 = snap(&mut session, None, 1);
        let pres0 = s0.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        if pres0.view.rings.is_empty() {
            let _ = session.dispatch(UiAction::Bubble {
                action: BubbleAction::ToggleSliders { id: brush_id },
            });
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        let pres = s1.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        assert!(pres.view.rings.len() >= 2 && pres.view.rings[0].enabled && pres.view.rings[1].enabled);
        let center = s1.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let arc0 = pres.view.rings[0].arc;
        let arc1 = pres.view.rings[1].arc;
        let pt = |arc: layer_ui::RingArc, t: f32| {
            let local = arc.point(t);
            [center[0] + local[0], center[1] + local[1]]
        };
        let (p0_start, p0_mid, p0_end) = (pt(arc0, 0.35), pt(arc0, 0.55), pt(arc0, 0.80));
        let (p1_start, p1_move) = (pt(arc1, 0.35), pt(arc1, 0.65));

        let mut host = WorkspaceHost::new();
        host.update_snapshot(s1, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let mut base_ms = 1_000u64;
        for delay_ms in [20u64, 600u64] {
            let mut actions = Vec::new();
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], ms: u64| {
                actions.extend(host.touch_event(finger, phase, pos, vp, ms * 1_000_000).into_ui_actions());
            };
            send(1, ContactPhase::Down, p0_start, base_ms);
            send(1, ContactPhase::Move, p0_mid, base_ms + 10);
            send(2, ContactPhase::Down, p1_start, base_ms + delay_ms);
            send(2, ContactPhase::Move, p1_move, base_ms + delay_ms + 15);
            send(2, ContactPhase::Up, p1_move, base_ms + delay_ms + 30);
            send(1, ContactPhase::Move, p0_end, base_ms + delay_ms + 45);
            send(1, ContactPhase::Up, p0_end, base_ms + delay_ms + 60);

            let first_contact = actions.iter().find_map(|a| match a {
                UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, contact, .. } } if *id == brush_id => *contact,
                _ => None,
            }).expect("first ring contact");
            assert!(
                !actions.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Drag { .. } })),
                "delay_ms={delay_ms}: second finger on Ring 1 must not start a bubble pinch: {actions:?}"
            );
            assert!(
                !actions.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Ring { phase: ContactPhase::Cancel, contact, .. } } if *contact == Some(first_contact))),
                "delay_ms={delay_ms}: second finger on Ring 1 must not cancel Ring 0: {actions:?}"
            );
            let ring_phases: Vec<ContactPhase> = actions.iter().filter_map(|a| match a {
                UiAction::Bubble { action: BubbleAction::Ring { id, phase, contact, .. } }
                    if *id == brush_id && *contact == Some(first_contact) => Some(*phase),
                _ => None,
            }).collect();
            assert_eq!(ring_phases.first(), Some(&ContactPhase::Down), "delay_ms={delay_ms}: {ring_phases:?}");
            assert_eq!(ring_phases.last(), Some(&ContactPhase::Up), "delay_ms={delay_ms}: {ring_phases:?}");
            assert!(
                ring_phases.iter().filter(|&&p| p == ContactPhase::Move).count() >= 2,
                "delay_ms={delay_ms}: Ring 0 must continue moving after second finger on Ring 1: {ring_phases:?}"
            );
            base_ms += 2_000;
        }
    }

    #[test]
    fn mouse_on_ring_zero_keeps_its_setting_when_finger_touches_ring_one() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } },
            [600.0, 400.0],
        );
        let s0 = snap(&mut session, None, 1);
        if s0.bubbles.iter().find(|b| b.view.id == brush_id).unwrap().view.rings.is_empty() {
            let _ = session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id: brush_id } });
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        let pres = s1.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        assert!(pres.view.rings.len() >= 2 && pres.view.rings[0].enabled && pres.view.rings[1].enabled);
        let initial_fills = [pres.view.rings[0].fill, pres.view.rings[1].fill];
        let center = s1.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let pt = |arc: layer_ui::RingArc, t: f32| {
            let l = arc.point(t);
            [center[0] + l[0], center[1] + l[1]]
        };
        let (arc0, arc1) = (pres.view.rings[0].arc, pres.view.rings[1].arc);
        let r0_start = pt(arc0, 0.25);
        let r0_end = pt(arc0, 0.85);
        let r1_start = pt(arc1, 0.20);
        let r1_end = pt(arc1, 0.85);

        let mut host = WorkspaceHost::new();
        host.update_snapshot(s1.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let apply = |session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| -> Vec<bool> {
            out.into_ui_actions().map(|a| session.dispatch(a).unwrap().control_admitted).collect()
        };
        let o1 = host.pointer_event(ContactPhase::Down, PointerButton::Primary, r0_start, vp, 10_000_000);
        assert!(apply(&mut session, o1).into_iter().any(|admitted| admitted));
        let o2 = host.touch_event(1, ContactPhase::Down, r1_start, vp, 20_000_000);
        let o2_admitted = apply(&mut session, o2);
        assert!(!o2_admitted.is_empty() && o2_admitted.iter().all(|&admitted| !admitted), "second ring must be refused at session: {o2_admitted:?}");
        let o3 = host.touch_event(1, ContactPhase::Move, r1_end, vp, 30_000_000);
        assert!(apply(&mut session, o3).iter().all(|&admitted| !admitted));
        let o4 = host.pointer_event(ContactPhase::Move, PointerButton::Primary, r0_end, vp, 40_000_000);
        let _ = apply(&mut session, o4);
        let o5 = host.pointer_event(ContactPhase::Up, PointerButton::Primary, r0_end, vp, 50_000_000);
        let _ = apply(&mut session, o5);
        let o6 = host.touch_event(1, ContactPhase::Up, r1_end, vp, 60_000_000);
        assert!(apply(&mut session, o6).iter().all(|&admitted| !admitted));

        let s2 = snap(&mut session, Some(&s1), 3);
        let after = s2.bubbles.iter().find(|b| b.view.id == brush_id).unwrap();
        assert!((after.view.rings[0].fill - 0.85).abs() < 0.08, "ring 0 must reflect mouse release: {:?}", after.view.rings[0].fill);
        assert!((after.view.rings[1].fill - initial_fills[1]).abs() < 1e-4, "ring 1 must stay unchanged: {} vs {}", after.view.rings[1].fill, initial_fills[1]);

        let mut pair_session = make_session();
        let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        layout.insert_tools(layer_ui::Panel::Toolbar, None, &[ToolbarControl::ColorPicker]).unwrap();
        let grab = layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            tiles.iter().find(|t| t.control == ToolbarControl::ColorPicker).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
        }).unwrap();
        pair_session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = pair_session.finish_workspace_startup();
        pair_session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        let ctrl_id = spawn_bubble(&mut pair_session, grab, [600.0, 400.0]);
        let ps1 = snap(&mut pair_session, None, 1);
        let pres = ps1.bubbles.iter().find(|b| b.view.id == ctrl_id).unwrap();
        let pcenter = ps1.bubble_placements.iter().find(|p| p.id == ctrl_id).unwrap().center;
        let ppt = |arc: layer_ui::RingArc, f: f32| { let p = arc.point(f); [pcenter[0] + p[0], pcenter[1] + p[1]] };
        let (arc0, arc1) = (pres.view.rings[0].arc, pres.view.rings[1].arc);
        let mut phost = WorkspaceHost::new();
        phost.update_snapshot(ps1.clone(), 0);
        let _ = phost.build_scene(vp, 1.0, Some(true), 0);
        let p_o1 = phost.pointer_event(ContactPhase::Down, PointerButton::Primary, ppt(arc0, 0.25), vp, 10_000_000);
        assert!(apply(&mut pair_session, p_o1).into_iter().any(|a| a));
        let p_o2 = phost.touch_event(1, ContactPhase::Down, ppt(arc1, 0.20), vp, 20_000_000);
        assert!(apply(&mut pair_session, p_o2).into_iter().any(|a| a), "disjoint Size and flow rings both admit");
        let _ = apply(&mut pair_session, phost.touch_event(1, ContactPhase::Move, ppt(arc1, 0.85), vp, 30_000_000));
        let _ = apply(&mut pair_session, phost.pointer_event(ContactPhase::Move, PointerButton::Primary, ppt(arc0, 0.85), vp, 40_000_000));
        let _ = apply(&mut pair_session, phost.pointer_event(ContactPhase::Up, PointerButton::Primary, ppt(arc0, 0.85), vp, 50_000_000));
        let _ = apply(&mut pair_session, phost.touch_event(1, ContactPhase::Up, ppt(arc1, 0.85), vp, 60_000_000));
        let ps2 = snap(&mut pair_session, Some(&ps1), 2);
        let pafter = ps2.bubbles.iter().find(|b| b.view.id == ctrl_id).unwrap();
        assert!((pafter.view.rings[0].fill - 0.85).abs() < 0.08 && (pafter.view.rings[1].fill - 0.85).abs() < 0.08);
    }

    #[test]
    fn two_rings_stay_apart_while_ring_and_face_pinch_and_move_in_both_orders() {
        let vp = [1600.0, 1000.0];
        let make_brush_bubble = || {
            let mut session = make_session();
            let id = spawn_bubble(
                &mut session,
                BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } },
                [600.0, 400.0],
            );
            let s0 = snap(&mut session, None, 1);
            if s0.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings.is_empty() {
                let _ = session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id } });
            }
            let s1 = snap(&mut session, Some(&s0), 2);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s1.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            (session, host, id, s1)
        };
        let pt = |center: [f32; 2], arc: layer_ui::RingArc, t: f32| {
            let l = arc.point(t);
            [center[0] + l[0], center[1] + l[1]]
        };

        for (first_ring, second_ring) in [(0usize, 1usize), (1usize, 0usize)] {
            let (mut session, mut host, id, s1) = make_brush_bubble();
            let pres = s1.bubbles.iter().find(|b| b.view.id == id).unwrap();
            let center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let initial_fills = [pres.view.rings[0].fill, pres.view.rings[1].fill];
            let a_start = pt(center, pres.view.rings[first_ring].arc, 0.25);
            let a_end = pt(center, pres.view.rings[first_ring].arc, 0.85);
            let b_start = pt(center, pres.view.rings[second_ring].arc, 0.25);
            let b_end = pt(center, pres.view.rings[second_ring].arc, 0.85);

            let mut t = 1_000_000_000u64;
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
                t += dt_ms * 1_000_000;
                for a in host.touch_event(finger, phase, pos, vp, t).into_ui_actions() {
                    session.dispatch(a).unwrap();
                }
            };
            send(1, ContactPhase::Down, a_start, 0);
            send(2, ContactPhase::Down, b_start, 20);
            send(1, ContactPhase::Move, a_end, 20);
            send(2, ContactPhase::Move, b_end, 10);
            send(2, ContactPhase::Up, b_end, 20);
            send(1, ContactPhase::Up, a_end, 20);
            session.step_bubbles(t + 10_000_000_000);

            let s2 = snap(&mut session, Some(&s1), 3);
            let after_center = s2.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            assert!((after_center[0] - center[0]).hypot(after_center[1] - center[1]) < 1.0,
                "rings ({first_ring}, {second_ring}) must not move bubble: {center:?} -> {after_center:?}");
            let after = s2.bubbles.iter().find(|b| b.view.id == id).unwrap();
            assert!((after.view.rings[first_ring].fill - 0.85).abs() < 0.08,
                "first ring {first_ring} must adjust: {:?}", after.view.rings[first_ring].fill);
            assert!((after.view.rings[second_ring].fill - initial_fills[second_ring]).abs() < 1e-4,
                "second ring {second_ring} must stay unchanged");
        }

        for ring_first in [true, false] {
            let (mut session, mut host, id, s1) = make_brush_bubble();
            let pres = s1.bubbles.iter().find(|b| b.view.id == id).unwrap();
            let center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let initial_fill = pres.view.rings[0].fill;
            let ring_pt = pt(center, pres.view.rings[0].arc, 0.5);
            let face_pt = center;
            let (p1, p2) = if ring_first { (ring_pt, face_pt) } else { (face_pt, ring_pt) };

            let mut t = 1_000_000_000u64;
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
                t += dt_ms * 1_000_000;
                for a in host.touch_event(finger, phase, pos, vp, t).into_ui_actions() {
                    session.dispatch(a).unwrap();
                }
            };
            send(1, ContactPhase::Down, p1, 0);
            send(2, ContactPhase::Down, p2, 20);
            for step in 1..=6 {
                let dx = step as f32 * 10.0;
                let dy = step as f32 * 6.0;
                send(1, ContactPhase::Move, [p1[0] + dx, p1[1] + dy], 10);
                send(2, ContactPhase::Move, [p2[0] + dx, p2[1] + dy], 10);
            }
            send(1, ContactPhase::Up, [p1[0] + 60.0, p1[1] + 36.0], 10);
            send(2, ContactPhase::Up, [p2[0] + 60.0, p2[1] + 36.0], 10);
            session.step_bubbles(t + 10_000_000_000);

            let s2 = snap(&mut session, Some(&s1), 3);
            let after_center = s2.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            assert!(after_center[0] > center[0] + 30.0 && after_center[1] > center[1] + 15.0,
                "ring_first={ring_first}: ring + face must move bubble: {center:?} -> {after_center:?}");
            let after_fill = s2.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings[0].fill;
            assert!((after_fill - initial_fill).abs() < 1e-4,
                "ring_first={ring_first}: ring + face pinch must keep ring value: {initial_fill} -> {after_fill}");
        }

        let make_controls_bubble = || {
            let mut session = make_session();
            let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
            layout.insert_tools(layer_ui::Panel::Toolbar, None, &[ToolbarControl::ColorPicker]).unwrap();
            let grab = layout.panels.iter().find_map(|cfg| {
                let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                tiles.iter().find(|t| t.control == ToolbarControl::ColorPicker).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
            }).unwrap();
            session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
            let id = spawn_bubble(&mut session, grab, [600.0, 400.0]);
            let s1 = snap(&mut session, None, 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(s1.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            (session, host, id, s1)
        };
        for (first_ring, second_ring) in [(0usize, 1usize), (1usize, 0usize)] {
            let (mut session, mut host, id, s1) = make_controls_bubble();
            let pres = s1.bubbles.iter().find(|b| b.view.id == id).unwrap();
            let center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let a_start = pt(center, pres.view.rings[first_ring].arc, 0.25);
            let a_end = pt(center, pres.view.rings[first_ring].arc, 0.85);
            let b_start = pt(center, pres.view.rings[second_ring].arc, 0.25);
            let b_end = pt(center, pres.view.rings[second_ring].arc, 0.85);
            let mut t = 1_000_000_000u64;
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
                t += dt_ms * 1_000_000;
                for a in host.touch_event(finger, phase, pos, vp, t).into_ui_actions() { session.dispatch(a).unwrap(); }
            };
            send(1, ContactPhase::Down, a_start, 0);
            send(2, ContactPhase::Down, b_start, 20);
            send(1, ContactPhase::Move, a_end, 20);
            send(2, ContactPhase::Move, b_end, 10);
            send(2, ContactPhase::Up, b_end, 20);
            send(1, ContactPhase::Up, a_end, 20);
            session.step_bubbles(t + 10_000_000_000);
            let s2 = snap(&mut session, Some(&s1), 2);
            let after_center = s2.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            assert!((after_center[0] - center[0]).hypot(after_center[1] - center[1]) < 1.0);
            let after = s2.bubbles.iter().find(|b| b.view.id == id).unwrap();
            assert!((after.view.rings[0].fill - 0.85).abs() < 0.08 && (after.view.rings[1].fill - 0.85).abs() < 0.08);
        }
        for ring_first in [true, false] {
            let (mut session, mut host, id, s1) = make_controls_bubble();
            let pres = s1.bubbles.iter().find(|b| b.view.id == id).unwrap();
            let center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let initial_fill = pres.view.rings[0].fill;
            let (p1, p2) = if ring_first { (pt(center, pres.view.rings[0].arc, 0.5), center) } else { (center, pt(center, pres.view.rings[0].arc, 0.5)) };
            let mut t = 1_000_000_000u64;
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
                t += dt_ms * 1_000_000;
                for a in host.touch_event(finger, phase, pos, vp, t).into_ui_actions() { session.dispatch(a).unwrap(); }
            };
            send(1, ContactPhase::Down, p1, 0);
            send(2, ContactPhase::Down, p2, 20);
            for step in 1..=6 {
                let (dx, dy) = (step as f32 * 10.0, step as f32 * 6.0);
                send(1, ContactPhase::Move, [p1[0] + dx, p1[1] + dy], 10);
                send(2, ContactPhase::Move, [p2[0] + dx, p2[1] + dy], 10);
            }
            send(1, ContactPhase::Up, [p1[0] + 60.0, p1[1] + 36.0], 10);
            send(2, ContactPhase::Up, [p2[0] + 60.0, p2[1] + 36.0], 10);
            session.step_bubbles(t + 10_000_000_000);
            let s2 = snap(&mut session, Some(&s1), 2);
            let after_center = s2.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            assert!(after_center[0] > center[0] + 30.0 && after_center[1] > center[1] + 15.0);
            assert!((s2.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings[0].fill - initial_fill).abs() < 1e-4);
        }
    }

    #[test]
    fn color_wheel_and_hdr_arc_pinch_resizes_and_moves_in_both_orders() {
        let vp = [1600.0, 1000.0];
        for wheel_first in [true, false] {
            let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
                layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
            let mut session = UiSession::new(StubRenderer { color: doc.composition().color }, doc, [1600, 1000], Platform::Gtk).unwrap();
            session.set_host_attention(true);
            let grab = color_tile(&mut session);
            let id = spawn_bubble(&mut session, grab, [720.0, 450.0]);
            let s0 = snap(&mut session, None, 1);
            let bubble = s0.bubbles.iter().find(|b| b.view.id == id).unwrap();
            let size = bubble.view.diameter;
            let center = s0.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let arc_local = bubble.color.as_ref().unwrap().intensity.geometry.point(0.55);
            let wheel_pt = [center[0] - 24.0, center[1]];
            let arc_pt = [center[0] + arc_local[0], center[1] + arc_local[1]];
            let before_color = session.state().colors.definition();

            let mut host = WorkspaceHost::new();
            host.update_snapshot(s0.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);

            let (p1, p2) = if wheel_first { (wheel_pt, arc_pt) } else { (arc_pt, wheel_pt) };
            let mut t = 1_000_000_000u64;
            let mut send = |finger: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
                t += dt_ms * 1_000_000;
                for a in host.touch_event(finger, phase, pos, vp, t).into_ui_actions() {
                    session.dispatch(a).unwrap();
                }
            };
            send(1, ContactPhase::Down, p1, 0);
            send(2, ContactPhase::Down, p2, 20);
            let mut last1 = p1;
            let mut last2 = p2;
            for step in 1..=6 {
                let s = step as f32;
                let dir = if wheel_first { 1.0 } else { -1.0 };
                last1 = [p1[0] - dir * s * 6.0 + s * 8.0, p1[1]];
                last2 = [p2[0] + dir * s * 6.0 + s * 8.0, p2[1]];
                send(1, ContactPhase::Move, last1, 10);
                send(2, ContactPhase::Move, last2, 10);
            }
            send(1, ContactPhase::Up, last1, 10);
            send(2, ContactPhase::Up, last2, 10);
            session.step_bubbles(t + 10_000_000_000);

            assert_eq!(session.state().colors.definition(), before_color, "wheel_first={wheel_first}: pinch must not alter color");
            let s1 = snap(&mut session, Some(&s0), 2);
            let after_size = s1.bubbles.iter().find(|b| b.view.id == id).unwrap().view.diameter;
            let after_center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            assert!(after_size > size + 10.0, "wheel_first={wheel_first}: wheel + HDR arc must resize ({size} -> {after_size})");
            assert!(after_center[0] > center[0] + 15.0, "wheel_first={wheel_first}: wheel + HDR arc must move ({center:?} -> {after_center:?})");
        }
    }

    #[test]
    fn one_pixel_drift_then_system_cancel_on_swatch_and_chooser_chooses_nothing() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let color_id = spawn_bubble(&mut session, grab, [720.0, 450.0]);
        let view0 = session.bubbles().into_iter().find(|b| b.id == color_id).unwrap();
        session.dispatch(UiAction::Bubble {
            action: BubbleAction::SetOptions {
                id: color_id,
                options: layer_ui::BubbleOptions { palette: true, ..view0.options },
            },
        }).unwrap();
        let s0 = snap(&mut session, None, 1);
        let pres = s0.bubbles.iter().find(|b| b.view.id == color_id).unwrap();
        let center = s0.bubble_placements.iter().find(|p| p.id == color_id).unwrap().center;
        let before_color = session.state().colors.definition();
        let swatch = pres.view.beads.iter().find_map(|b| match b.placement.bead {
            layer_ui::Bead::Swatch { .. } if b.color.is_some_and(|c| c != before_color) => Some(b.placement.center),
            _ => None,
        }).expect("alternate color bead");
        let bead_pt = [center[0] + swatch[0], center[1] + swatch[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        for (phase, pos, t) in [
            (ContactPhase::Down, bead_pt, 10_000_000u64),
            (ContactPhase::Move, [bead_pt[0] + 1.0, bead_pt[1]], 20_000_000),
            (ContactPhase::Cancel, [bead_pt[0] + 1.0, bead_pt[1]], 30_000_000),
        ] {
            for a in host.touch_event(1, phase, pos, vp, t).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        }
        assert_eq!(session.state().colors.definition(), before_color, "1px drift then system cancel on swatch must choose nothing");

        let mut session_b = make_session();
        let brush_id = spawn_bubble(&mut session_b, BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } }, [720.0, 450.0]);
        session_b.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: brush_id, position: [0.0, 0.0] } }).unwrap();
        let sb0 = snap(&mut session_b, None, 1);
        let bview = &sb0.bubbles.iter().find(|b| b.view.id == brush_id).unwrap().view;
        let item = bview.chooser.iter().find(|item| !item.selected && item.enabled).expect("alternate chooser entry");
        let before_brush = session_b.state().brush.preset;
        let bcenter = sb0.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let choose_pt = [bcenter[0] + item.center[0], bcenter[1] + item.center[1]];
        let mut bhost = WorkspaceHost::new();
        bhost.update_snapshot(sb0, 0);
        let _ = bhost.build_scene(vp, 1.0, Some(true), 0);
        for (phase, pos, t) in [
            (ContactPhase::Down, choose_pt, 10_000_000u64),
            (ContactPhase::Move, [choose_pt[0] + 1.0, choose_pt[1]], 20_000_000),
            (ContactPhase::Cancel, [choose_pt[0] + 1.0, choose_pt[1]], 30_000_000),
        ] {
            for a in bhost.touch_event(2, phase, pos, vp, t).into_ui_actions() {
                session_b.dispatch(a).unwrap();
            }
        }
        assert_eq!(session_b.state().brush.preset, before_brush, "1px drift then system cancel on chooser entry must choose nothing");
    }

    #[test]
    fn bubble_ring_moved_out_and_back_to_start_then_cancel_stays_at_start() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } },
            [600.0, 400.0],
        );
        let s0 = snap(&mut session, None, 1);
        if s0.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings.is_empty() {
            let _ = session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id } });
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        let pres = s1.bubbles.iter().find(|b| b.view.id == id).unwrap();
        let center = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
        let arc = pres.view.rings[0].arc;
        let pt = |t: f32| { let l = arc.point(t); [center[0] + l[0], center[1] + l[1]] };
        let start = pt(0.25);
        let excursion = pt(0.85);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s1.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        for (phase, pos, t) in [
            (ContactPhase::Down, start, 10_000_000u64),
            (ContactPhase::Move, excursion, 20_000_000),
            (ContactPhase::Move, start, 30_000_000),
            (ContactPhase::Cancel, start, 40_000_000),
        ] {
            for a in host.touch_event(1, phase, pos, vp, t).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        }
        let s2 = snap(&mut session, Some(&s1), 3);
        let after = s2.bubbles.iter().find(|b| b.view.id == id).unwrap().view.rings[0].fill;
        assert!((after - 0.25).abs() < 0.08, "ring moved out to 0.85 and back to 0.25 then cancelled must stay near 0.25, got {after}");
    }

    #[test]
    fn dragging_out_of_color_wheel_keeps_touched_point_for_hue_ring_and_disc_across_devices() {
        const FRAME: u64 = 16_666_667;
        let vp = [1600.0, 1000.0];
        let center_of = |host: &WorkspaceHost, id: u32| {
            let r = host.target_rect(TargetQuery::Bubble(id)).expect("presented color bubble");
            [r.x + r.width * 0.5, r.y + r.height * 0.5]
        };

        for (device_name, device) in [("finger", Device::Touch), ("pen", Device::Pen), ("mouse", Device::Mouse)] {
            for (part_name, want_part, offset_fn) in [
                ("hue", layer_ui::ColorWheelPart::Hue, (|geom: layer_ui::ColorWheelGeometry| {
                    let r = (geom.inner + geom.outer) * 0.5;
                    let a = 0.6_f32;
                    [r * a.cos(), -r * a.sin()]
                }) as fn(layer_ui::ColorWheelGeometry) -> [f32; 2]),
                ("disc", layer_ui::ColorWheelPart::Field, (|geom: layer_ui::ColorWheelGeometry| {
                    [geom.inner * 0.45, -geom.inner * 0.35]
                }) as fn(layer_ui::ColorWheelGeometry) -> [f32; 2]),
            ] {
                let mut session = make_session();
                session.set_viewport(vp, [1600, 1000]).unwrap();
                let grab = color_tile(&mut session);
                let id = spawn_bubble(&mut session, grab, [520.0, 460.0]);
                let mut seq = 1u64;
                let mut s = snap(&mut session, None, seq);
                let pres = s.bubbles.iter().find(|b| b.view.id == id).unwrap();
                let center0 = s.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
                let color_layout = pres.view.color.expect("color layout");
                let geom = layer_ui::ColorWheelGeometry::new(color_layout.wheel_size()).unwrap();
                let local_offset = offset_fn(geom);
                assert_eq!(color_layout.wheel_hit(local_offset, pres.wheel.as_ref().unwrap().shape), Some(want_part), "{device_name}/{part_name}");
                let origin = [center0[0] + local_offset[0], center0[1] + local_offset[1]];
                let inside = [origin[0] + 18.0, origin[1] + 22.0];
                let lift_target = [center0[0] + pres.view.diameter * 1.15, center0[1] + pres.view.diameter * 0.45];
                let expected = [center0[0] + (lift_target[0] - origin[0]), center0[1] + (lift_target[1] - origin[1])];
                let color_before = session.state().colors.clone();

                let mut host = WorkspaceHost::new();
                host.update_snapshot(s.clone(), 0);
                let mut t = 1_000_000_000u64;
                let _ = host.build_scene(vp, 1.0, Some(true), t);
                let send = |host: &mut WorkspaceHost, phase: ContactPhase, pos: [f32; 2], at: u64| -> Vec<UiAction> {
                    match device {
                        Device::Touch => host.touch_event(1, phase, pos, vp, at),
                        Device::Pen => host.pen_event_with_tool(0, phase, pos, vp, at),
                        Device::Mouse => host.pointer_event(phase, PointerButton::Primary, pos, vp, at),
                    }.into_ui_actions().collect()
                };
                for (phase, pos) in [(ContactPhase::Down, origin), (ContactPhase::Move, inside)] {
                    t += FRAME;
                    for a in send(&mut host, phase, pos, t) {
                        seq = host.next_action_seq();
                        session.dispatch(a).unwrap();
                    }
                    s = snap(&mut session, Some(&s), seq);
                    host.update_snapshot(s.clone(), t);
                    let _ = host.build_scene(vp, 1.0, Some(true), t);
                }
                assert_ne!(session.state().colors, color_before, "{device_name}/{part_name}: wheel picks before lifting");

                t += FRAME;
                let lift_actions = send(&mut host, ContactPhase::Move, lift_target, t);
                let first_drawn = {
                    let _ = host.build_scene(vp, 1.0, Some(true), t);
                    center_of(&host, id)
                };
                assert!(
                    (first_drawn[0] - center0[0]).abs() < 0.5 && (first_drawn[1] - center0[1]).abs() < 0.5,
                    "{device_name}/{part_name}: first drawn position after letting go must be {center0:?}, got {first_drawn:?}",
                );
                for a in lift_actions {
                    seq = host.next_action_seq();
                    session.dispatch(a).unwrap();
                }
                assert_eq!(session.state().colors, color_before, "{device_name}/{part_name}: lifting out restores color");

                for _ in 0..30 {
                    t += FRAME;
                    session.step_bubbles(t);
                    s = snap(&mut session, Some(&s), seq);
                    host.update_snapshot(s.clone(), t);
                    let _ = host.build_scene(vp, 1.0, Some(true), t);
                }
                let settled_drawn = center_of(&host, id);
                let settled_session = session.bubble_placements().into_iter().find(|p| p.id == id).unwrap().center;
                for (where_name, got) in [("drawn", settled_drawn), ("session", settled_session)] {
                    let touched_now = [got[0] + local_offset[0], got[1] + local_offset[1]];
                    assert!(
                        (touched_now[0] - lift_target[0]).abs() < 1.0 && (touched_now[1] - lift_target[1]).abs() < 1.0,
                        "{device_name}/{part_name} ({where_name}): touched point {touched_now:?} must land under {lift_target:?} (center {got:?} vs {expected:?})",
                    );
                }
            }
        }
    }

    #[test]
    fn wheel_lift_gap_shrinks_under_moving_finger_flicks_without_jump_and_respects_reduced_motion() {
        const FRAME: u64 = 16_666_667;
        let vp = [1600.0, 1000.0];
        let center_of = |host: &WorkspaceHost, id: u32| {
            let r = host.target_rect(TargetQuery::Bubble(id)).expect("presented color bubble");
            [r.x + r.width * 0.5, r.y + r.height * 0.5]
        };
        let setup = |reduced: bool| {
            let mut session = make_session();
            session.set_viewport(vp, [1600, 1000]).unwrap();
            let grab = color_tile(&mut session);
            let id = spawn_bubble(&mut session, grab, [420.0, 420.0]);
            let s = snap(&mut session, None, 0);
            let center0 = s.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
            let diameter = s.bubbles.iter().find(|b| b.view.id == id).unwrap().view.diameter;
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(reduced);
            host.update_snapshot(s, 0);
            let t0 = 1_000_000_000u64;
            let _ = host.build_scene(vp, 1.0, Some(true), t0);
            (host, id, center0, diameter, t0)
        };

        {
            let (mut host, id, center0, diameter, mut t) = setup(false);
            let offset = [32.0, -28.0];
            let origin = [center0[0] + offset[0], center0[1] + offset[1]];
            let mut pos = [center0[0] + diameter * 1.1, center0[1] + diameter * 0.35];
            let _ = host.touch_event(1, ContactPhase::Down, origin, vp, t);
            t += FRAME;
            let _ = host.touch_event(1, ContactPhase::Move, pos, vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let initial_target = [center0[0] + (pos[0] - origin[0]), center0[1] + (pos[1] - origin[1])];
            let initial_gap = [center0[0] - initial_target[0], center0[1] - initial_target[1]];
            let mut prev_gap = initial_gap[0].hypot(initial_gap[1]);
            for step in 1..=25 {
                t += FRAME;
                pos = [pos[0] + 10.0, pos[1] + 5.0];
                let _ = host.touch_event(1, ContactPhase::Move, pos, vp, t);
                let _ = host.build_scene(vp, 1.0, Some(true), t);
                let target = [center0[0] + (pos[0] - origin[0]), center0[1] + (pos[1] - origin[1])];
                let drawn = center_of(&host, id);
                let gap = [drawn[0] - target[0], drawn[1] - target[1]];
                let gap_len = gap[0].hypot(gap[1]);
                let dot = gap[0] * initial_gap[0] + gap[1] * initial_gap[1];
                assert!(gap_len <= prev_gap + 1e-3, "step {step}: gap grew from {prev_gap} to {gap_len}");
                if prev_gap > 1.0 {
                    assert!(gap_len < prev_gap - 0.1, "step {step}: gap failed to shrink ({prev_gap} -> {gap_len})");
                }
                assert!(dot >= -1e-2, "step {step}: ring passed finger's target (gap={gap:?}, initial={initial_gap:?})");
                prev_gap = gap_len;
            }
            assert!(prev_gap < 1.0, "gap must close under moving finger, left {prev_gap}");
        }

        {
            let (mut host, id, center0, diameter, mut t) = setup(false);
            let offset = [32.0, -28.0];
            let origin = [center0[0] + offset[0], center0[1] + offset[1]];
            let lift = [center0[0] + diameter * 1.1, center0[1] + diameter * 0.35];
            let flick = [lift[0] + 36.0, lift[1] + 14.0];
            let _ = host.touch_event(1, ContactPhase::Down, origin, vp, t);
            t += FRAME;
            let _ = host.touch_event(1, ContactPhase::Move, lift, vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let held0 = center_of(&host, id);
            t += FRAME;
            let _ = host.touch_event(1, ContactPhase::Move, flick, vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let last_held = center_of(&host, id);
            let held_step = (last_held[0] - held0[0]).hypot(last_held[1] - held0[1]);
            let _ = host.touch_event(1, ContactPhase::Up, flick, vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let first_released = center_of(&host, id);
            let jump = (first_released[0] - last_held[0]).hypot(first_released[1] - last_held[1]);
            assert!(jump < 0.5, "release must not jump from last held frame {last_held:?} to {first_released:?}");
            t += FRAME;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let next_released = center_of(&host, id);
            let release_step = (next_released[0] - first_released[0]).hypot(next_released[1] - first_released[1]);
            assert!(release_step > 1.0 && release_step < held_step * 2.0, "post-release motion stays smooth ({release_step} vs held {held_step})");
        }

        {
            let (mut host, id, center0, diameter, mut t) = setup(true);
            let offset = [32.0, -28.0];
            let origin = [center0[0] + offset[0], center0[1] + offset[1]];
            let lift = [center0[0] + diameter * 1.1, center0[1] + diameter * 0.35];
            let expected = [center0[0] + (lift[0] - origin[0]), center0[1] + (lift[1] - origin[1])];
            let _ = host.touch_event(1, ContactPhase::Down, origin, vp, t);
            t += FRAME;
            let _ = host.touch_event(1, ContactPhase::Move, lift, vp, t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let drawn = center_of(&host, id);
            assert!(
                (drawn[0] - expected[0]).abs() < 0.5 && (drawn[1] - expected[1]).abs() < 0.5,
                "reduced motion must draw under finger at once: {drawn:?} vs {expected:?}",
            );
        }
    }

    #[test]
    fn color_wheel_drag_out_into_bubble_move_then_cancel_ends_at_last_position() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [500.0, 400.0]);
        let s0 = snap(&mut session, None, 1);
        let pres = s0.bubbles.iter().find(|b| b.view.id == id).unwrap();
        let center = s0.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
        let diameter = pres.view.diameter;
        let wheel_start = [center[0] + 6.0, center[1]];
        let wheel_q = [center[0] + 24.0, center[1]];
        let over_out = [center[0] + diameter + 20.0, center[1]];
        let far_r = [over_out[0] + 180.0, center[1] + 60.0];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let mut t = 16_000_000u64;
        let mut send = |session: &mut UiSession<StubRenderer>, phase: ContactPhase, pos: [f32; 2]| -> Vec<UiAction> {
            t += 16_000_000;
            let actions: Vec<_> = host.touch_event(1, phase, pos, vp, t).into_ui_actions().collect();
            for a in &actions {
                session.dispatch(a.clone()).unwrap();
            }
            session.step_bubbles(t);
            actions
        };
        send(&mut session, ContactPhase::Down, wheel_start);
        send(&mut session, ContactPhase::Move, wheel_q);
        send(&mut session, ContactPhase::Move, over_out);
        for step in 1..=20 {
            let f = (step as f32 / 12.0).min(1.0);
            let pos = [over_out[0] + (far_r[0] - over_out[0]) * f, over_out[1] + (far_r[1] - over_out[1]) * f];
            send(&mut session, ContactPhase::Move, pos);
        }
        let s_before = snap(&mut session, Some(&s0), 2);
        let before_cancel = s_before.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
        let cancel_actions = send(&mut session, ContactPhase::Cancel, [0.0, 0.0]);
        assert!(
            cancel_actions.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Drag { grab: BubbleGrab::Wheel { id: bid }, phase: ContactPhase::Up, position, .. } } if *bid == id && *position == far_r)),
            "OS cancel after wheel lift-out drag must finish Wheel drag at last position {far_r:?}, got {cancel_actions:?}",
        );
        for _ in 0..30 {
            t += 16_000_000;
            session.step_bubbles(t);
        }
        let s1 = snap(&mut session, Some(&s_before), 3);
        let after = s1.bubble_placements.iter().find(|p| p.id == id).unwrap().center;
        let expected_x = far_r[0] - (wheel_start[0] - center[0]);
        assert!(
            before_cancel[0] > expected_x - 40.0 && (after[0] - before_cancel[0]).abs() < 20.0 && after[0] > expected_x - 40.0,
            "color wheel drag out to far_r then system cancel must stay near {expected_x:.1} (before={before_cancel:?}, after={after:?})",
        );
    }

    #[test]
    fn bead_8px_excursion_and_chooser_slide_then_system_cancel_choose_nothing_while_intensity_keeps_value() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let color_id = spawn_bubble(&mut session, grab, [720.0, 450.0]);
        let view0 = session.bubbles().into_iter().find(|b| b.id == color_id).unwrap();
        session.dispatch(UiAction::Bubble {
            action: BubbleAction::SetOptions {
                id: color_id,
                options: layer_ui::BubbleOptions { palette: true, ..view0.options },
            },
        }).unwrap();
        let s0 = snap(&mut session, None, 1);
        let pres = s0.bubbles.iter().find(|b| b.view.id == color_id).unwrap();
        let center = s0.bubble_placements.iter().find(|p| p.id == color_id).unwrap().center;
        let before_color = session.state().colors.definition();
        let swatch = pres.view.beads.iter().find_map(|b| match b.placement.bead {
            layer_ui::Bead::Swatch { .. } if b.color.is_some_and(|c| c != before_color) => Some(b.placement.center),
            _ => None,
        }).expect("alternate color bead");
        let bead_pt = [center[0] + swatch[0], center[1] + swatch[1]];
        let away_pt = [bead_pt[0] + 8.0, bead_pt[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        for (phase, pos, t) in [
            (ContactPhase::Down, bead_pt, 10_000_000u64),
            (ContactPhase::Move, away_pt, 20_000_000),
            (ContactPhase::Move, bead_pt, 30_000_000),
            (ContactPhase::Cancel, bead_pt, 40_000_000),
        ] {
            for a in host.touch_event(1, phase, pos, vp, t).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        }
        assert_eq!(session.state().colors.definition(), before_color, "8px away and back then system cancel on swatch bead must choose nothing");
        for (phase, pos, t) in [(ContactPhase::Down, bead_pt, 500_000_000u64), (ContactPhase::Up, bead_pt, 520_000_000)] {
            for a in host.touch_event(3, phase, pos, vp, t).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        }
        assert_ne!(session.state().colors.definition(), before_color, "plain tap on swatch bead must still pick its color");

        let mut session_b = make_session();
        let brush_id = spawn_bubble(&mut session_b, BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } }, [720.0, 450.0]);
        session_b.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: brush_id, position: [0.0, 0.0] } }).unwrap();
        let sb0 = snap(&mut session_b, None, 1);
        let bview = &sb0.bubbles.iter().find(|b| b.view.id == brush_id).unwrap().view;
        let items: Vec<_> = bview.chooser.iter().filter(|item| !item.selected && item.enabled).collect();
        assert!(items.len() >= 2, "need at least two alternate enabled chooser entries");
        let before_brush = session_b.state().brush.preset;
        let bcenter = sb0.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let entry_a = [bcenter[0] + items[0].center[0], bcenter[1] + items[0].center[1]];
        let entry_b = [bcenter[0] + items[1].center[0], bcenter[1] + items[1].center[1]];
        let mut bhost = WorkspaceHost::new();
        bhost.update_snapshot(sb0, 0);
        let _ = bhost.build_scene(vp, 1.0, Some(true), 0);
        for (phase, pos, t) in [
            (ContactPhase::Down, entry_a, 10_000_000u64),
            (ContactPhase::Move, entry_b, 20_000_000),
            (ContactPhase::Cancel, entry_b, 30_000_000),
        ] {
            for a in bhost.touch_event(2, phase, pos, vp, t).into_ui_actions() {
                session_b.dispatch(a).unwrap();
            }
        }
        assert_eq!(session_b.state().brush.preset, before_brush, "sliding onto another chooser entry then system cancel must choose nothing");

        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut hdr_session = UiSession::new(StubRenderer { color: doc.composition().color }, doc, [1600, 1000], Platform::Gtk).unwrap();
        hdr_session.set_host_attention(true);
        let hdr_grab = color_tile(&mut hdr_session);
        let hdr_id = spawn_bubble(&mut hdr_session, hdr_grab, [720.0, 450.0]);
        let hs0 = snap(&mut hdr_session, None, 1);
        let hbubble = hs0.bubbles.iter().find(|b| b.view.id == hdr_id).unwrap();
        let hcenter = hs0.bubble_placements.iter().find(|p| p.id == hdr_id).unwrap().center;
        let arc = hbubble.color.as_ref().unwrap().intensity.geometry;
        let a_start = { let l = arc.point(0.25); [hcenter[0] + l[0], hcenter[1] + l[1]] };
        let a_end = { let l = arc.point(0.85); [hcenter[0] + l[0], hcenter[1] + l[1]] };
        let mut hhost = WorkspaceHost::new();
        hhost.update_snapshot(hs0, 0);
        let _ = hhost.build_scene(vp, 1.0, Some(true), 0);
        let mut send_hdr = |session: &mut UiSession<StubRenderer>, phase: ContactPhase, pos: [f32; 2], t: u64| {
            for a in hhost.touch_event(1, phase, pos, vp, t).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        };
        send_hdr(&mut hdr_session, ContactPhase::Down, a_start, 10_000_000);
        send_hdr(&mut hdr_session, ContactPhase::Move, a_end, 20_000_000);
        let adjusted_ev = hdr_session.state().colors.hdr_intensity();
        send_hdr(&mut hdr_session, ContactPhase::Cancel, [0.0, 0.0], 30_000_000);
        assert!((hdr_session.state().colors.hdr_intensity() - adjusted_ev).abs() < 1e-3 && adjusted_ev.abs() > 0.2,
            "intensity arc must keep its adjusted value on system cancel: adjusted={adjusted_ev}, after={}", hdr_session.state().colors.hdr_intensity());
    }
}
