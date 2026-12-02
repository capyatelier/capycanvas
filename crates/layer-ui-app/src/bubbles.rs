use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use layer_ui::{
    BubbleAction, BubbleGrab, BubbleKind, CommandId, ContactPhase, UiAction, UiSnapshot,
};
use ctk_scene::{Color, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};
use ctk::{CompositorMotionState, EventResponse, PointerEvent, PointerPhase};

use crate::hit::HitTarget;
use crate::host::{CapyCtx, DirectGestureBinding, HostState};
use crate::panels::AppMsg;
use crate::property_nodes::PropertyTarget;
use crate::retained::{GlassSurfaceId, SubtreeBuilder};

pub const BRUSH_STAMP_TEXTURE_BASE: u64 = 0x5000_0000;

#[derive(Clone, Copy, Debug)]
struct BubbleDrag {
    id: u32,
    transform_id: Option<TransformId>,
    origin: [f32; 2],
    current: [f32; 2],
    start_center: [f32; 2],
    release_pending_seq: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct BubblesController {
    stamp_textures: HashMap<u32, u64>,
    stamp_gens: HashMap<u32, u64>,
    drag: Option<BubbleDrag>,
}

impl BubblesController {
    pub fn new() -> Self { Self::default() }

    pub fn has_active_interaction(&self) -> bool { self.drag.is_some() }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref().filter(|d| d.release_pending_seq.is_none())?;
        let tx = drag.transform_id?;
        Some(DirectGestureBinding::Translate {
            transforms: vec![tx],
            origin: drag.origin,
            base_offset: drag.start_center,
            axis_mask: [1.0, 1.0],
            clamp_min: [-1.0e6, -1.0e6],
            clamp_max: [1.0e6, 1.0e6],
        })
    }

    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        let changed = match texture_id {
            Some(tid) => self.stamp_textures.insert(bubble_id, tid) != Some(tid),
            None => self.stamp_textures.remove(&bubble_id).is_some(),
        };
        if changed {
            let entry = self.stamp_gens.entry(bubble_id).or_insert(0);
            *entry = entry.wrapping_add(1);
        }
        changed
    }

    pub(crate) fn sync_drag_transform(&mut self, id: u32, tx: TransformId) {
        if let Some(drag) = self.drag.as_mut().filter(|d| d.id == id) {
            drag.transform_id = Some(tx);
        }
    }

    pub(crate) fn center_for(&self, id: u32, snapshot: &UiSnapshot, motion: &CompositorMotionState) -> [f32; 2] {
        if let Some(drag) = self.drag.filter(|d| d.id == id) {
            return [drag.start_center[0] + (drag.current[0] - drag.origin[0]), drag.start_center[1] + (drag.current[1] - drag.origin[1])];
        }
        if let Some(spring) = motion.bubble_springs.iter().find(|s| s.bubble_id == id) {
            return spring.position;
        }
        snapshot.bubble_placements.iter().find(|p| p.id == id).map_or([120.0, 120.0], |p| p.center)
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> Option<TransformId> {
        if self.drag.as_ref().and_then(|d| d.release_pending_seq).is_some_and(|seq| acked_action_seq >= seq) {
            self.drag.take().and_then(|d| d.transform_id)
        } else {
            None
        }
    }

    pub(crate) fn handle_pointer_in(state: &mut HostState, event: &PointerEvent, hit: Option<&HitTarget>) -> EventResponse<AppMsg> {
        let drag_msg = |id, phase| {
            AppMsg::Ui(UiAction::Bubble {
                action: BubbleAction::Drag { grab: BubbleGrab::Bubble { id }, phase, position: event.pos, viewport: event.viewport },
            })
        };
        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::BubbleFace { id, transform_id }) => {
                    let start_center = state.snapshot.as_deref()
                        .and_then(|s| s.bubble_placements.iter().find(|p| p.id == *id))
                        .map_or(event.pos, |p| p.center);
                    let tx = state.property_nodes.bubble_transform(*id).or(Some(*transform_id));
                    state.glass.mark_moving(GlassSurfaceId::Bubble(*id));
                    state.bubbles.drag = Some(BubbleDrag { id: *id, transform_id: tx, origin: event.pos, current: event.pos, start_center, release_pending_seq: None });
                    EventResponse::action(drag_msg(*id, ContactPhase::Down)).with_capture().with_glass_changed()
                }
                Some(HitTarget::BubbleHistoryHalf { index, .. }) => {
                    let cmd = layer_ui::HISTORY_COMMANDS.get(*index).copied().unwrap_or(CommandId::Undo);
                    EventResponse::action(AppMsg::Ui(UiAction::Invoke { command: cmd }))
                }
                Some(HitTarget::BubbleRing { id, .. }) => EventResponse::action(AppMsg::Ui(UiAction::Bubble {
                    action: BubbleAction::Ring { id: *id, phase: ContactPhase::Down, position: event.pos },
                })),
                Some(HitTarget::BubbleBead { id, .. }) => EventResponse::action(AppMsg::Ui(UiAction::Bubble {
                    action: BubbleAction::Beads { id: *id, phase: ContactPhase::Down, position: event.pos },
                })),
                _ => EventResponse::default(),
            },
            PointerPhase::Move => {
                let Some(drag) = state.bubbles.drag.as_mut().filter(|d| d.release_pending_seq.is_none()) else {
                    return EventResponse::default();
                };
                drag.current = event.pos;
                let next_center = [drag.start_center[0] + (event.pos[0] - drag.origin[0]), drag.start_center[1] + (event.pos[1] - drag.origin[1])];
                let mut resp = EventResponse::action(drag_msg(drag.id, ContactPhase::Move));
                resp.compositor_override = drag.transform_id.map(|tx| (tx, next_center));
                resp
            }
            PointerPhase::Up => {
                let Some(drag) = state.bubbles.drag.as_mut().filter(|d| d.release_pending_seq.is_none()) else {
                    return EventResponse::default();
                };
                drag.current = event.pos;
                let seq = state.next_action_seq;
                state.next_action_seq += 1;
                drag.release_pending_seq = Some(seq);
                EventResponse::action(drag_msg(drag.id, ContactPhase::Up))
                    .with_release()
                    .with_clear_override_opt(drag.transform_id)
                    .with_glass_changed()
            }
            PointerPhase::Cancel | PointerPhase::Leave => state.bubbles.cancel_interaction(event),
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> EventResponse<AppMsg> {
        let Some(drag) = self.drag.take() else { return EventResponse::default(); };
        EventResponse::action(AppMsg::Ui(UiAction::Bubble {
            action: BubbleAction::Drag { grab: BubbleGrab::Bubble { id: drag.id }, phase: ContactPhase::Cancel, position: event.pos, viewport: event.viewport },
        }))
        .with_release()
        .with_clear_override_opt(drag.transform_id)
        .with_glass_changed()
    }
}

fn bubble_glass_state(id: u32, snapshot: &UiSnapshot, state: &HostState) -> (bool, GlassMode, bool) {
    let lifted = snapshot.bubble_placements.iter().find(|p| p.id == id).is_some_and(|p| p.lifted || p.homing);
    let sid = GlassSurfaceId::Bubble(id);
    let mode = if lifted { GlassMode::MovingOwnsBlur } else { state.glass.mode_for(sid) };
    (lifted, mode, !lifted && state.glass.include_in_canvas_backdrops(sid))
}

pub(crate) fn bubble_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.bubbles.iter().any(|b| b.view.id == id))
}

pub(crate) fn bubble_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some(snapshot) = ctx.frame().snapshot else { return [0.0, 0.0]; };
    let s = ctx.state();
    s.bubbles.center_for(id, snapshot, &s.motion)
}

pub(crate) fn bubble_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let f = ctx.frame();
    let Some(snapshot) = f.snapshot else { return 0; };
    let s = ctx.state();
    let (lifted, glass_mode, include_in_backdrops) = bubble_glass_state(id, snapshot, s);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.generations.bubbles_gen.hash(&mut h);
    s.bubbles.stamp_gens.get(&id).copied().unwrap_or(0).hash(&mut h);
    lifted.hash(&mut h);
    std::mem::discriminant(&glass_mode).hash(&mut h);
    include_in_backdrops.hash(&mut h);
    f.scale.to_bits().hash(&mut h);
    f.colors_fp.hash(&mut h);
    h.finish()
}

pub(crate) fn build_bubble(id: u32, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let f = ctx.frame();
    let Some(snapshot) = f.snapshot else { return; };
    let Some(bubble) = snapshot.bubbles.iter().find(|b| b.view.id == id) else { return; };
    let s = ctx.state();
    let (colors, theme) = (&f.colors, &s.theme);
    let (lifted, mode, include_in_backdrops) = bubble_glass_state(id, snapshot, s);
    let tx = s.allocator.id_for(PropertyTarget::Bubble(id));
    out.set_root_transform(tx);

    let [fw, fh] = bubble.view.face;
    let face_rect = Rect::new(-fw * 0.5, -fh * 0.5, fw, fh);
    let mut outer_bounds = face_rect;
    let (shape, radii) = match bubble.view.kind {
        BubbleKind::Layers => (ShapeKind::Squircle, Radii::uniform(theme.surface_radius)),
        BubbleKind::History => (ShapeKind::Squircle, Radii::uniform(fh * 0.5)),
        _ => (ShapeKind::Circle, Radii::uniform(fw.min(fh) * 0.5)),
    };

    if let Some(halo_diam) = bubble.view.halo {
        let halo_rect = Rect::new(-halo_diam * 0.5, -halo_diam * 0.5, halo_diam, halo_diam);
        outer_bounds = outer_bounds.union(halo_rect);
        out.list.push(DrawCmd::GlassPanel {
            rect: halo_rect, radii: Radii::uniform(halo_diam * 0.5), tint: colors.chip_glass,
            border_color: colors.border, border_width: theme.border_standard,
            mode: GlassMode::MovingOwnsBlur, transform: tx, clip: None, effect: EffectId::ROOT,
        });
    }

    let face_tint = if bubble.view.selected { colors.selection_glass } else { colors.panel_glass };
    let face_border = if bubble.view.selected { colors.accent } else { colors.border };
    let face_bw = if bubble.view.selected { theme.border_emphasis } else { theme.border_standard };
    out.push_glass_surface(face_rect, radii, shape, face_tint, face_border, face_bw, lifted, mode, include_in_backdrops, colors, theme, tx, EffectId::ROOT);
    out.hits.push(face_rect, true, None, HitTarget::BubbleFace { id, transform_id: tx });

    if let Some(stamp) = bubble.view.stamp {
        let (sw, sh) = (stamp.size[0].min(fw - 12.0).max(8.0), stamp.size[1].min(fh - 12.0).max(8.0));
        let stamp_rect = Rect::new(stamp.center[0] - sw * 0.5, stamp.center[1] - sh * 0.5, sw, sh);
        let stamp_tint = bubble.stamp_color.unwrap_or(colors.text);
        if let Some(texture_id) = s.bubbles.stamp_textures.get(&id).copied() {
            out.list.push(DrawCmd::Image {
                rect: stamp_rect, uv: [0.0, 0.0, 1.0, 1.0], texture_id, tint: stamp_tint,
                radii: Radii::uniform(sw.min(sh) * 0.5), transform: tx, clip: None, effect: EffectId::ROOT,
            });
        } else {
            out.push_quad(stamp_rect, Radii::uniform(sw.min(sh) * 0.5), ShapeKind::Circle, stamp_tint, [0.0; 4], 0.0, tx, None, EffectId::ROOT);
        }
    } else if bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2 {
        let (btn_sz, icon_sz) = (theme.bubble_history_btn_size, theme.icon_xl);
        for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
            let hc = bubble.history[idx];
            let btn_r = Rect::new(hc[0] - btn_sz * 0.5, hc[1] - btn_sz * 0.5, btn_sz, btn_sz);
            let tint = if btn.enabled { colors.text } else { colors.secondary_text };
            out.push_icon(Rect::new(hc[0] - icon_sz * 0.5, hc[1] - icon_sz * 0.5, icon_sz, icon_sz), btn.icon, tint, tx, None, EffectId::ROOT);
            out.hits.push(btn_r, true, None, HitTarget::BubbleHistoryHalf { id, index: idx });
        }
    } else if !bubble.view.icon.is_empty() {
        let icon_sz = theme.icon_bubble.min(fw - 12.0).max(theme.icon_chevron);
        let tint = if bubble.view.enabled { colors.text } else { colors.secondary_text };
        out.push_icon(Rect::new(-icon_sz * 0.5, -icon_sz * 0.5, icon_sz, icon_sz), bubble.view.icon, tint, tx, None, EffectId::ROOT);
    }

    for (ring_idx, (ring, geom)) in bubble.view.rings.iter().zip(bubble.rings.iter()).enumerate() {
        let icon_rect = Rect::new(geom.icon[0] - theme.icon_md * 0.5, geom.icon[1] - theme.icon_md * 0.5, theme.icon_md, theme.icon_md);
        outer_bounds = outer_bounds.union(icon_rect);
        let col = if ring.active { colors.accent } else { colors.text };
        out.push_icon(icon_rect, ring.icon, col, tx, None, EffectId::ROOT);
        let thumb_r = theme.bubble_ring_thumb_radius;
        let thumb_rect = Rect::new(geom.thumb[0] - thumb_r, geom.thumb[1] - thumb_r, thumb_r * 2.0, thumb_r * 2.0);
        outer_bounds = outer_bounds.union(thumb_rect);
        out.push_quad(thumb_rect, Radii::uniform(thumb_r), ShapeKind::Circle, col, colors.border, theme.border_standard, tx, None, EffectId::ROOT);
        out.hits.push(thumb_rect.expand(theme.bubble_ring_hit_expand), true, None, HitTarget::BubbleRing { id, ring_index: ring_idx });
    }

    for (bead_idx, (bead, rgba)) in bubble.view.beads.iter().zip(bubble.bead_colors.iter()).enumerate() {
        let p = bead.placement;
        if p.alpha <= 0.01 { continue; }
        let r = Rect::new(p.center[0] - p.size * 0.5, p.center[1] - p.size * 0.5, p.size, p.size);
        outer_bounds = outer_bounds.union(r);
        let fill = rgba.map(|c| [c[0], c[1], c[2], c[3] * p.alpha])
            .unwrap_or_else(|| Color(colors.control_fill).with_alpha(p.alpha).to_array());
        let border = if bead.selected { colors.accent } else { colors.border };
        let bw = if bead.selected { theme.border_thumb } else { theme.border_standard };
        out.push_quad(r, Radii::uniform(p.size * 0.5), ShapeKind::Circle, fill, border, bw, tx, None, EffectId::ROOT);
        out.hits.push(r, true, None, HitTarget::BubbleBead { id, bead_index: bead_idx });
    }

    if let Some(readout) = &bubble.view.readout {
        let rc = bubble.readout;
        let (pw, ph) = (theme.bubble_readout_width, theme.bubble_readout_height);
        let pill = Rect::new(rc[0] - pw * 0.5, rc[1] - ph * 0.5, pw, ph);
        outer_bounds = outer_bounds.union(pill);
        out.push_quad(pill, Radii::uniform(ph * 0.5), ShapeKind::Squircle, colors.chip_glass, colors.border, theme.border_standard, tx, None, EffectId::ROOT);
        out.push_text(
            readout.as_str(),
            Rect::new(pill.x + theme.gap_md, pill.y + theme.gap_sm, pill.width - theme.gap_md * 2.0, theme.line_height_lg),
            theme.font_body, colors.text, theme.weight_regular, TextAlign::Center, tx, None, EffectId::ROOT,
        );
    }

    out.base_rect = outer_bounds;
    out.elevated = lifted;
}
