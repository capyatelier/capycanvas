use std::collections::HashMap;

use layer_ui::{
    BubbleAction, BubbleGrab, BubbleKind, BubblePresentation, CommandId, ContactPhase, UiAction,
    UiSnapshot,
};
use ctk_scene::{Color, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};
use ctk::{
    CompositorMotionState, EventResponse, GlassOwnership, GlassSurfaceId, PointerEvent,
    PointerPhase, ResolvedColors,
};

use crate::hit::HitTarget;
use crate::host::DirectGestureBinding;
use crate::panels::AppMsg;
use crate::property_nodes::{PropertyNodeAllocator, PropertyTarget, ScenePropertyNodes};
use crate::retained::{
    RetainedSubtree, StateGenerations, SubtreeBuilder, SubtreeCache, SubtreeDamageTracker,
    SubtreeKey, SubtreeSpliceTarget,
};
use crate::theme::UiTheme;

pub const BRUSH_STAMP_TEXTURE_BASE: u64 = 0x5000_0000;

#[derive(Clone, Debug, PartialEq)]
struct BubbleCacheKey {
    bubbles_gen: u64,
    stamp_gen: u64,
    lifted: bool,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    scale_bits: u32,
    colors: ResolvedColors,
}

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
    caches: HashMap<u32, SubtreeCache<BubbleCacheKey>>,
    stamp_textures: HashMap<u32, u64>,
    stamp_gens: HashMap<u32, u64>,
    drag: Option<BubbleDrag>,
}

impl BubblesController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some()
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref()?;
        if drag.release_pending_seq.is_some() {
            return None;
        }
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

    pub fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.caches.get(&id).map(|c| c.subtree.revision)
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> Option<TransformId> {
        if self.drag.as_ref().and_then(|d| d.release_pending_seq).is_some_and(|seq| acked_action_seq >= seq) {
            self.drag.take().and_then(|d| d.transform_id)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        snapshot: Option<&UiSnapshot>,
        property_nodes: &ScenePropertyNodes,
        glass: &mut GlassOwnership,
        next_action_seq: &mut u64,
    ) -> EventResponse<AppMsg> {
        let drag_msg = |id, phase| {
            AppMsg::Ui(UiAction::Bubble {
                action: BubbleAction::Drag {
                    grab: BubbleGrab::Bubble { id },
                    phase,
                    position: event.pos,
                    viewport: event.viewport,
                },
            })
        };
        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::BubbleFace { id, transform_id }) => {
                    let start_center = snapshot
                        .and_then(|s| s.bubble_placements.iter().find(|p| p.id == *id))
                        .map_or(event.pos, |p| p.center);
                    let tx = property_nodes.bubble_transform(*id).or(Some(*transform_id));
                    glass.mark_moving(GlassSurfaceId::Bubble(*id));
                    self.drag = Some(BubbleDrag {
                        id: *id,
                        transform_id: tx,
                        origin: event.pos,
                        current: event.pos,
                        start_center,
                        release_pending_seq: None,
                    });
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
                let Some(drag) = self.drag.as_mut().filter(|d| d.release_pending_seq.is_none()) else {
                    return EventResponse::default();
                };
                drag.current = event.pos;
                let next_center = [
                    drag.start_center[0] + (event.pos[0] - drag.origin[0]),
                    drag.start_center[1] + (event.pos[1] - drag.origin[1]),
                ];
                let mut resp = EventResponse::action(drag_msg(drag.id, ContactPhase::Move));
                resp.compositor_override = drag.transform_id.map(|tx| (tx, next_center));
                resp
            }
            PointerPhase::Up => {
                let Some(drag) = self.drag.as_mut().filter(|d| d.release_pending_seq.is_none()) else {
                    return EventResponse::default();
                };
                drag.current = event.pos;
                let seq = *next_action_seq;
                *next_action_seq += 1;
                drag.release_pending_seq = Some(seq);
                EventResponse::action(drag_msg(drag.id, ContactPhase::Up))
                    .with_release()
                    .with_clear_override_opt(drag.transform_id)
                    .with_glass_changed()
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(event),
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> EventResponse<AppMsg> {
        let Some(drag) = self.drag.take() else { return EventResponse::default(); };
        EventResponse::action(AppMsg::Ui(UiAction::Bubble {
            action: BubbleAction::Drag {
                grab: BubbleGrab::Bubble { id: drag.id },
                phase: ContactPhase::Cancel,
                position: event.pos,
                viewport: event.viewport,
            },
        }))
        .with_release()
        .with_clear_override_opt(drag.transform_id)
        .with_glass_changed()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn assemble(
        &mut self,
        snapshot: &UiSnapshot,
        colors: &ResolvedColors,
        theme: &UiTheme,
        glass: &GlassOwnership,
        generations: &StateGenerations,
        motion: &CompositorMotionState,
        viewport: [f32; 2],
        scale: f32,
        allocator: &mut PropertyNodeAllocator,
        splice: &mut SubtreeSpliceTarget<'_>,
        damage: &mut SubtreeDamageTracker,
    ) {
        let active_ids: Vec<u32> = snapshot.bubbles.iter().map(|b| b.view.id).collect();
        self.caches.retain(|id, _| active_ids.contains(id));

        let mut bubble_positions = HashMap::new();
        if let Some(drag) = self.drag {
            bubble_positions.insert(
                drag.id,
                [
                    drag.start_center[0] + (drag.current[0] - drag.origin[0]),
                    drag.start_center[1] + (drag.current[1] - drag.origin[1]),
                ],
            );
        }
        for spring in &motion.bubble_springs {
            bubble_positions.entry(spring.bubble_id).or_insert(spring.position);
        }

        for bubble in snapshot.bubbles.iter() {
            let id = bubble.view.id;
            let placement = snapshot.bubble_placements.iter().find(|p| p.id == id);
            let center = bubble_positions
                .get(&id)
                .copied()
                .or_else(|| placement.map(|p| p.center))
                .unwrap_or([120.0, 120.0]);
            let lifted = placement.is_some_and(|p| p.lifted || p.homing);
            let surface_id = GlassSurfaceId::Bubble(id);
            let glass_mode = if lifted { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
            let include_in_backdrops = !lifted && glass.include_in_canvas_backdrops(surface_id);
            let stamp_gen = self.stamp_gens.get(&id).copied().unwrap_or(0);

            let key = BubbleCacheKey {
                bubbles_gen: generations.bubbles_gen,
                stamp_gen,
                lifted,
                glass_mode,
                include_in_backdrops,
                scale_bits: scale.to_bits(),
                colors: *colors,
            };

            let tx = allocator.id_for(PropertyTarget::Bubble(id));
            let stamp_tex = self.stamp_textures.get(&id).copied();
            let subtree = self.caches.entry(id).or_default().ensure_built(key, false, |rev| {
                build_bubble_subtree(bubble, tx, lifted, glass_mode, include_in_backdrops, colors, theme, stamp_tex, viewport, scale, rev)
            });

            splice.property_nodes.bubbles.insert(id, tx);
            if let Some(drag) = self.drag.as_mut().filter(|d| d.id == id) {
                drag.transform_id = Some(tx);
            }
            splice.splice_subtree(subtree, center, None, None);
            damage.record_subtree(SubtreeKey::Bubble(id), subtree, center, theme);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_bubble_subtree(
    bubble: &BubblePresentation,
    tx: TransformId,
    lifted: bool,
    mode: GlassMode,
    include_in_backdrops: bool,
    colors: &ResolvedColors,
    theme: &UiTheme,
    stamp_texture: Option<u64>,
    viewport: [f32; 2],
    scale: f32,
    revision: u64,
) -> RetainedSubtree {
    let id = bubble.view.id;
    let mut builder = SubtreeBuilder::new(viewport, scale);
    builder.push_root_transform(tx);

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
        builder.list.push(DrawCmd::GlassPanel {
            rect: halo_rect,
            radii: Radii::uniform(halo_diam * 0.5),
            tint: colors.chip_glass,
            border_color: colors.border,
            border_width: theme.border_standard,
            mode: GlassMode::MovingOwnsBlur,
            transform: tx,
            clip: None,
            effect: EffectId(0),
        });
    }

    let face_tint = if bubble.view.selected { colors.selection_glass } else { colors.panel_glass };
    let face_border = if bubble.view.selected { colors.accent } else { colors.border };
    let face_bw = if bubble.view.selected { theme.border_emphasis } else { theme.border_standard };
    builder.push_glass_surface(face_rect, radii, shape, face_tint, face_border, face_bw, lifted, mode, include_in_backdrops, colors, theme, tx, EffectId(0));
    builder.hits.push(face_rect, true, None, HitTarget::BubbleFace { id, transform_id: tx });

    if let Some(stamp) = bubble.view.stamp {
        let (sw, sh) = (stamp.size[0].min(fw - 12.0).max(8.0), stamp.size[1].min(fh - 12.0).max(8.0));
        let stamp_rect = Rect::new(stamp.center[0] - sw * 0.5, stamp.center[1] - sh * 0.5, sw, sh);
        let stamp_tint = bubble.stamp_color.unwrap_or(colors.text);
        if let Some(texture_id) = stamp_texture {
            builder.list.push(DrawCmd::Image {
                rect: stamp_rect,
                uv: [0.0, 0.0, 1.0, 1.0],
                texture_id,
                tint: stamp_tint,
                radii: Radii::uniform(sw.min(sh) * 0.5),
                transform: tx,
                clip: None,
                effect: EffectId(0),
            });
        } else {
            builder.push_quad(stamp_rect, Radii::uniform(sw.min(sh) * 0.5), ShapeKind::Circle, stamp_tint, [0.0; 4], 0.0, tx, None, EffectId(0));
        }
    } else if bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2 {
        let (btn_sz, icon_sz) = (theme.bubble_history_btn_size, theme.icon_xl);
        for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
            let hc = bubble.history[idx];
            let btn_r = Rect::new(hc[0] - btn_sz * 0.5, hc[1] - btn_sz * 0.5, btn_sz, btn_sz);
            let tint = if btn.enabled { colors.text } else { colors.secondary_text };
            builder.push_icon(Rect::new(hc[0] - icon_sz * 0.5, hc[1] - icon_sz * 0.5, icon_sz, icon_sz), btn.icon, tint, tx, None, EffectId(0));
            builder.hits.push(btn_r, true, None, HitTarget::BubbleHistoryHalf { id, index: idx });
        }
    } else if !bubble.view.icon.is_empty() {
        let icon_sz = theme.icon_bubble.min(fw - 12.0).max(theme.icon_chevron);
        let tint = if bubble.view.enabled { colors.text } else { colors.secondary_text };
        builder.push_icon(Rect::new(-icon_sz * 0.5, -icon_sz * 0.5, icon_sz, icon_sz), bubble.view.icon, tint, tx, None, EffectId(0));
    }

    for (ring_idx, (ring, geom)) in bubble.view.rings.iter().zip(bubble.rings.iter()).enumerate() {
        let icon_rect = Rect::new(geom.icon[0] - theme.icon_md * 0.5, geom.icon[1] - theme.icon_md * 0.5, theme.icon_md, theme.icon_md);
        outer_bounds = outer_bounds.union(icon_rect);
        let col = if ring.active { colors.accent } else { colors.text };
        builder.push_icon(icon_rect, ring.icon, col, tx, None, EffectId(0));
        let thumb_r = theme.bubble_ring_thumb_radius;
        let thumb_rect = Rect::new(geom.thumb[0] - thumb_r, geom.thumb[1] - thumb_r, thumb_r * 2.0, thumb_r * 2.0);
        outer_bounds = outer_bounds.union(thumb_rect);
        builder.push_quad(thumb_rect, Radii::uniform(thumb_r), ShapeKind::Circle, col, colors.border, theme.border_standard, tx, None, EffectId(0));
        builder.hits.push(thumb_rect.expand(theme.bubble_ring_hit_expand), true, None, HitTarget::BubbleRing { id, ring_index: ring_idx });
    }

    for (bead_idx, (bead, rgba)) in bubble.view.beads.iter().zip(bubble.bead_colors.iter()).enumerate() {
        let p = bead.placement;
        if p.alpha <= 0.01 {
            continue;
        }
        let r = Rect::new(p.center[0] - p.size * 0.5, p.center[1] - p.size * 0.5, p.size, p.size);
        outer_bounds = outer_bounds.union(r);
        let fill = rgba
            .map(|c| [c[0], c[1], c[2], c[3] * p.alpha])
            .unwrap_or_else(|| Color(colors.control_fill).with_alpha(p.alpha).to_array());
        let border = if bead.selected { colors.accent } else { colors.border };
        let bw = if bead.selected { theme.border_thumb } else { theme.border_standard };
        builder.push_quad(r, Radii::uniform(p.size * 0.5), ShapeKind::Circle, fill, border, bw, tx, None, EffectId(0));
        builder.hits.push(r, true, None, HitTarget::BubbleBead { id, bead_index: bead_idx });
    }

    if let Some(readout) = &bubble.view.readout {
        let rc = bubble.readout;
        let (pw, ph) = (theme.bubble_readout_width, theme.bubble_readout_height);
        let pill = Rect::new(rc[0] - pw * 0.5, rc[1] - ph * 0.5, pw, ph);
        outer_bounds = outer_bounds.union(pill);
        builder.push_quad(pill, Radii::uniform(ph * 0.5), ShapeKind::Squircle, colors.chip_glass, colors.border, theme.border_standard, tx, None, EffectId(0));
        builder.push_text(
            readout.as_str(),
            Rect::new(pill.x + theme.gap_md, pill.y + theme.gap_sm, pill.width - theme.gap_md * 2.0, theme.line_height_lg),
            theme.font_body,
            colors.text,
            theme.weight_regular,
            TextAlign::Center,
            tx,
            None,
            EffectId(0),
        );
    }

    builder.finish(revision, Some(tx), outer_bounds, lifted, |t| t.default_owner(None))
}
