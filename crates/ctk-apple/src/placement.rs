use ctk_runtime::state::{DisplayRotation, SurfaceSize};
use ctk_scene::{DrawableTarget, physical_to_buffer_extent};
use std::rc::{Rc, Weak};

pub(crate) type PlacementKey = (SurfaceSize, u64, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refresh { Skip, Publish, Place }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CanvasPlacement {
    pub(crate) size: [f64; 2],
    pub(crate) physical: [u32; 2],
    pub(crate) scale: f64,
    pub(crate) rotation: Option<DisplayRotation>,
    pub(crate) bounds_size: [f64; 2],
    pub(crate) center: [f64; 2],
    pub(crate) transform: [f64; 4],
}

pub(crate) fn physical_extent(size: [f64; 2], scale: f64) -> [u32; 2] {
    size.map(|side| (side * scale).round().max(1.0) as u32)
}

impl CanvasPlacement {
    pub(crate) fn new(size: [f64; 2], scale: f64, rotation: Option<DisplayRotation>) -> Self {
        let physical = physical_extent(size, scale);
        let q = rotation.unwrap_or_default().quarter_turns();
        let buf = physical_to_buffer_extent(physical, q);
        Self {
            size,
            physical,
            scale,
            rotation,
            bounds_size: [f64::from(buf[0]) / scale, f64::from(buf[1]) / scale],
            center: [f64::from(physical[0]) / (2.0 * scale), f64::from(physical[1]) / (2.0 * scale)],
            transform: [[1., 0., 0., 1.], [0., -1., 1., 0.], [-1., 0., 0., -1.], [0., 1., -1., 0.]][q as usize],
        }
    }
    pub(crate) fn quarter_turns(self) -> u32 { self.rotation.unwrap_or_default().quarter_turns() }
    pub(crate) fn key(self) -> PlacementKey { (SurfaceSize::Physical(self.physical), self.scale.to_bits(), self.quarter_turns()) }
}

pub(crate) fn gravity_corner(quarter_turns: u32, flipped: bool) -> usize {
    let q = (quarter_turns % 4) as usize;
    if flipped { 3 - q } else { q }
}

pub(crate) fn target_for_publish(previous: Option<PlacementKey>, next: PlacementKey, generation: u64) -> Option<DrawableTarget> {
    (previous != Some(next)).then_some(DrawableTarget { generation, quarter_turns: next.2 })
}

pub(crate) fn animated_rotation_endpoint(current_angle: f64, target_ab: [f64; 2], dest_q: u32) -> f64 {
    let base = -f64::from(dest_q % 4) * std::f64::consts::FRAC_PI_2;
    let reference = current_angle - target_ab[1].atan2(target_ab[0]);
    let turns = ((reference - base) / std::f64::consts::TAU).round();
    base + turns * std::f64::consts::TAU + 0.0001
}

#[derive(Default)]
pub(crate) struct TurnOwner(Weak<()>);

impl TurnOwner {
    pub(crate) fn begin(&mut self) -> Rc<()> {
        let token = Rc::new(());
        self.0 = Rc::downgrade(&token);
        token
    }
    pub(crate) fn is_current(&self, token: &Rc<()>) -> bool { self.0.as_ptr() == Rc::as_ptr(token) }
    pub(crate) fn end(&mut self, token: Option<&Rc<()>>) -> bool {
        let ends = token.is_none_or(|token| self.is_current(token));
        if ends { self.0 = Weak::new(); }
        ends
    }
    pub(crate) fn refresh(&self, placed: Option<CanvasPlacement>, sampled: CanvasPlacement) -> Refresh {
        match placed.filter(|_| self.0.strong_count() > 0) {
            None => Refresh::Place,
            Some(placed) if placed.key() == sampled.key() => Refresh::Publish,
            Some(_) => Refresh::Skip,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI};

    fn map_child_point_to_parent(p: CanvasPlacement, child_pt: [f64; 2]) -> [f64; 2] {
        let dx = child_pt[0] - p.bounds_size[0] / 2.0;
        let dy = child_pt[1] - p.bounds_size[1] / 2.0;
        let [a, b, c, d] = p.transform;
        [p.center[0] + a * dx + c * dy, p.center[1] + b * dx + d * dy]
    }

    fn shader_logical_from_buffer(physical: [u32; 2], q: u32, buf_px: [f64; 2]) -> [f64; 2] {
        let [vw, vh] = physical.map(f64::from);
        match q % 4 {
            1 => [buf_px[1], vh - buf_px[0]],
            2 => [vw - buf_px[0], vh - buf_px[1]],
            3 => [vw - buf_px[1], buf_px[0]],
            _ => buf_px,
        }
    }

    fn target_ab_for_delta(delta_q: u32, half_turn_sign: f64) -> [f64; 2] {
        match delta_q % 4 {
            1 => [0.0, 1.0],
            2 => [-1.0, half_turn_sign * 0.0],
            3 => [0.0, -1.0],
            _ => [1.0, 0.0],
        }
    }

    fn rot(q: u32) -> Option<DisplayRotation> {
        Some(DisplayRotation::from_quarter_turns(q))
    }

    fn logical_for_q(panel: [f64; 2], q: u32) -> [f64; 2] {
        if q.is_multiple_of(2) { panel } else { [panel[1], panel[0]] }
    }

    fn assert_close(a: [f64; 2], b: [f64; 2], label: &str) {
        assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6, "{label}: {a:?} != {b:?}");
    }

    #[derive(Default)]
    struct ShellHarness {
        placed: Option<CanvasPlacement>,
        turn: TurnOwner,
        published: Option<(PlacementKey, u32)>,
        epoch: u64,
        target: DrawableTarget,
        target_writes: Vec<DrawableTarget>,
        published_viewports: Vec<(PlacementKey, u32)>,
        exact_writes: Vec<CanvasPlacement>,
        model_angle: f64,
    }

    impl ShellHarness {
        fn publish_placed(&mut self, inset_rev: u32) {
            let p = self.placed.unwrap();
            let key = (p.key(), inset_rev);
            let prev = self.published;
            if prev == Some(key) {
                return;
            }
            self.published = Some(key);
            self.epoch += 1;
            self.published_viewports.push(key);
            if let Some(target) = target_for_publish(prev.map(|(k, _)| k), p.key(), self.epoch) {
                self.target = target;
                self.target_writes.push(target);
            }
        }

        fn layout_changed(&mut self, actual_size: [f64; 2], actual_scale: f64, actual_rot: Option<DisplayRotation>, inset_rev: u32) {
            let sampled = CanvasPlacement::new(actual_size, actual_scale, actual_rot.or_else(|| self.placed.and_then(|p| p.rotation)));
            match self.turn.refresh(self.placed, sampled) {
                Refresh::Skip => return,
                Refresh::Publish => {}
                Refresh::Place => {
                    self.placed = Some(sampled);
                    self.exact_writes.push(sampled);
                    self.model_angle = sampled.transform[1].atan2(sampled.transform[0]);
                }
            }
            self.publish_placed(inset_rev);
        }

        fn alongside(&mut self, token: &Rc<()>, dest_size: [f64; 2], scale: f64, dest_rot: Option<DisplayRotation>, target_ab: [f64; 2], inset_rev: u32) -> bool {
            if !self.turn.is_current(token) {
                return false;
            }
            let p = CanvasPlacement::new(dest_size, scale, dest_rot.or_else(|| self.placed.and_then(|p| p.rotation)));
            self.placed = Some(p);
            self.model_angle = animated_rotation_endpoint(self.model_angle, target_ab, p.quarter_turns());
            self.publish_placed(inset_rev);
            true
        }

        fn completion(&mut self, token: &Rc<()>, actual_size: [f64; 2], scale: f64, actual_rot: Option<DisplayRotation>, inset_rev: u32) -> bool {
            if !self.turn.end(Some(token)) {
                return false;
            }
            self.layout_changed(actual_size, scale, actual_rot, inset_rev);
            true
        }
    }

    #[test]
    fn inverse_corner_mapping_holds_for_cold_landscape_fractional_scale_and_all_12_ordered_pairs() {
        for (panel, scale) in [([834.0, 1210.0], 2.0), ([393.0, 852.0], 3.0), ([412.0, 915.0], 2.625)] {
            let mut pairs = 0usize;
            for start_q in 0..4u32 {
                for dest_q in 0..4u32 {
                    if dest_q == start_q {
                        continue;
                    }
                    pairs += 1;
                    let delta_q = (dest_q + 4 - start_q) % 4;
                    let signs: &[f64] = if delta_q == 2 { &[1.0, -1.0] } else { &[1.0] };
                    for &sign in signs {
                        let mut sim = ShellHarness::default();
                        let start_size = logical_for_q(panel, start_q);
                        sim.layout_changed(start_size, scale, rot(start_q), 0);
                        let p0 = sim.placed.unwrap();
                        assert_eq!(sim.target, DrawableTarget { generation: 1, quarter_turns: start_q });
                        let panel_bounds = p0.bounds_size;
                        let panel_buf = physical_to_buffer_extent(p0.physical, start_q);

                        let target_ab = target_ab_for_delta(delta_q, sign);
                        let dest_size = logical_for_q(panel, dest_q);
                        let prev_angle = sim.model_angle;
                        let token = sim.turn.begin();
                        assert!(sim.alongside(&token, dest_size, scale, rot(dest_q), target_ab, 0));
                        let p = sim.placed.unwrap();
                        assert_eq!(p.bounds_size, panel_bounds, "pure turn {start_q}->{dest_q} keeps child bounds");
                        assert_eq!(physical_to_buffer_extent(p.physical, dest_q), panel_buf, "pure turn {start_q}->{dest_q} keeps buffer extent");

                        let expected_delta = -target_ab[1].atan2(target_ab[0]);
                        assert!(
                            ((sim.model_angle - prev_angle) - (expected_delta + 0.0001)).abs() < 1e-9,
                            "turn {start_q}->{dest_q} sign={sign}: angle {} from {prev_angle}", sim.model_angle,
                        );

                        let buf = panel_buf.map(f64::from);
                        for buf_corner in [[0.0, 0.0], [buf[0], 0.0], [buf[0], buf[1]], [0.0, buf[1]]] {
                            let child_pt = [buf_corner[0] / p.scale, buf_corner[1] / p.scale];
                            let parent_px = map_child_point_to_parent(p, child_pt).map(|v| v * p.scale);
                            let shader_px = shader_logical_from_buffer(p.physical, dest_q, buf_corner);
                            assert_close(parent_px, shader_px, &format!("corner {buf_corner:?} {start_q}->{dest_q} scale={scale}"));
                        }

                        let exact_before = sim.exact_writes.len();
                        let target_before = sim.target;
                        assert!(sim.completion(&token, dest_size, scale, rot(dest_q), 0));
                        assert_eq!(sim.exact_writes.len(), exact_before + 1, "completion settles exact even on dedupe");
                        assert_eq!(sim.target, target_before, "completion for unchanged destination keeps target");
                    }
                }
            }
            assert_eq!(pairs, 12);
        }
    }

    #[test]
    fn crop_gravity_corner_selection_anchors_logical_top_left_for_every_orientation_and_flip() {
        for q in 0..4u32 {
            let old_p = CanvasPlacement::new([400.0, 300.0], 2.0, rot(q));
            let new_p = CanvasPlacement::new([500.0, 360.0], 2.0, rot(q));
            let [ow, oh] = old_p.bounds_size;
            let [nw, nh] = new_p.bounds_size;

            let unflipped_corners = [[0.0, 0.0], [nw - ow, 0.0], [nw - ow, nh - oh], [0.0, nh - oh]];
            let flipped_to_visual = [3usize, 2, 1, 0];
            let old_logical_tl = match q {
                0 => [0.0, 0.0],
                1 => [ow, 0.0],
                2 => [ow, oh],
                _ => [0.0, oh],
            };
            for flipped in [false, true] {
                let idx = gravity_corner(q, flipped);
                let visual_idx = if flipped { flipped_to_visual[idx] } else { idx };
                let old_origin_in_new = unflipped_corners[visual_idx];
                let pinned = [old_origin_in_new[0] + old_logical_tl[0], old_origin_in_new[1] + old_logical_tl[1]];
                assert_close(map_child_point_to_parent(new_p, pinned), [0.0, 0.0], &format!("resize anchor at q={q} flipped={flipped}"));
            }
        }
    }

    #[test]
    fn early_orientation_and_destination_bounds_before_alongside_publish_no_mixed_layout() {
        let mut sim = ShellHarness::default();
        sim.layout_changed([402.0, 874.0], 3.0, rot(0), 0);
        assert_eq!(sim.target_writes, vec![DrawableTarget { generation: 1, quarter_turns: 0 }]);
        assert_eq!(sim.published_viewports.len(), 1);

        let token = sim.turn.begin();
        sim.layout_changed([402.0, 874.0], 3.0, rot(1), 1);
        sim.layout_changed([874.0, 402.0], 3.0, rot(1), 2);
        assert_eq!(sim.published_viewports.len(), 1, "early q and early destination bounds before alongside must publish no mixed Viewport");
        assert_eq!(sim.target_writes.len(), 1, "declined pre-alongside layouts must not advance target");
        assert_eq!(sim.exact_writes.len(), 1, "active turn must not write child from layout");

        sim.layout_changed([402.0, 874.0], 3.0, rot(0), 3);
        assert_eq!(sim.published_viewports.len(), 2, "matching inset update during turn must publish");
        assert_eq!(sim.published_viewports[1].0, CanvasPlacement::new([402.0, 874.0], 3.0, rot(0)).key());
        assert_eq!(sim.target_writes.len(), 1, "matching inset update must keep target");
        assert_eq!(sim.exact_writes.len(), 1);

        assert!(sim.alongside(&token, [874.0, 402.0], 3.0, rot(1), [0.0, 1.0], 2));
        assert_eq!(sim.target_writes.len(), 2, "alongside installs one target for destination");
        assert_eq!(sim.target, DrawableTarget { generation: 3, quarter_turns: 1 });
        assert_eq!(sim.published_viewports.last().unwrap().0, CanvasPlacement::new([874.0, 402.0], 3.0, rot(1)).key());

        sim.layout_changed([402.0, 874.0], 3.0, rot(1), 4);
        assert_eq!(sim.published_viewports.len(), 3, "lagging old bounds after alongside must be declined");

        sim.layout_changed([874.0, 402.0], 3.0, rot(1), 4);
        assert_eq!(sim.published_viewports.len(), 4, "matching post-alongside inset update publishes separately");
        assert_eq!(sim.target_writes.len(), 2, "post-alongside inset update keeps destination target");
        assert!(sim.completion(&token, [874.0, 402.0], 3.0, rot(1), 4));
        assert_eq!(sim.exact_writes.len(), 2, "completion settles exact on dedupe");
        assert_eq!(sim.target_writes.len(), 2);
    }

    #[test]
    fn a_turn_the_system_lets_go_of_leaves_the_next_layout_in_charge() {
        let mut sim = ShellHarness::default();
        sim.layout_changed([402.0, 874.0], 3.0, rot(0), 0);

        let token = sim.turn.begin();
        sim.layout_changed([874.0, 402.0], 3.0, rot(1), 0);
        assert_eq!(sim.exact_writes.len(), 1, "layout waits while the system holds the turn");
        drop(token);
        sim.layout_changed([874.0, 402.0], 3.0, rot(1), 0);
        assert_eq!(sim.placed.unwrap().bounds_size, [402.0, 874.0]);
        assert_eq!(sim.target, DrawableTarget { generation: 2, quarter_turns: 1 });
        sim.layout_changed([600.0, 402.0], 3.0, rot(1), 0);
        assert_eq!(sim.placed.unwrap().size, [600.0, 402.0]);
    }

    #[test]
    fn target_updates_once_per_geometry_change_and_keeps_target_across_ten_keyboard_steps() {
        let mut sim = ShellHarness::default();
        sim.layout_changed([834.0, 1210.0], 2.0, rot(0), 0);
        assert_eq!(sim.target, DrawableTarget { generation: 1, quarter_turns: 0 });

        for step in 1..=10 {
            sim.layout_changed([834.0, 1210.0], 2.0, rot(0), step);
            assert_eq!(sim.epoch, 1 + u64::from(step));
            assert_eq!(sim.target, DrawableTarget { generation: 1, quarter_turns: 0 }, "keyboard step {step} keeps target");
        }

        sim.layout_changed([600.0, 1210.0], 2.0, rot(0), 10);
        assert_eq!(sim.target, DrawableTarget { generation: 12, quarter_turns: 0 }, "same-q resize updates target");

        let token = sim.turn.begin();
        assert!(sim.alongside(&token, [900.0, 700.0], 2.0, rot(1), [0.0, 1.0], 10));
        assert_eq!(sim.placed.unwrap().bounds_size, [700.0, 900.0]);
        assert_eq!(sim.target, DrawableTarget { generation: 13, quarter_turns: 1 });
        assert!(sim.completion(&token, [900.0, 700.0], 2.0, rot(1), 10));
        assert_eq!(sim.target, DrawableTarget { generation: 13, quarter_turns: 1 });

        let half = sim.turn.begin();
        assert!(sim.alongside(&half, [900.0, 700.0], 2.0, rot(3), [-1.0, -0.0], 10));
        assert_eq!(sim.target, DrawableTarget { generation: 14, quarter_turns: 3 }, "equal-size half-turn updates target");
        assert!(sim.completion(&half, [900.0, 700.0], 2.0, rot(3), 10));
    }

    #[test]
    fn turn_owner_handles_overlap_stale_alongside_cancel_and_background_half_turn() {
        let mut sim = ShellHarness::default();
        sim.layout_changed([834.0, 1210.0], 2.0, rot(0), 0);

        let token_a = sim.turn.begin();
        assert!(sim.alongside(&token_a, [1210.0, 834.0], 2.0, rot(1), [0.0, 1.0], 0));
        assert!((sim.model_angle - (-FRAC_PI_2 + 0.0001)).abs() < 1e-9);
        assert_eq!(sim.target, DrawableTarget { generation: 2, quarter_turns: 1 });

        let token_b = sim.turn.begin();
        assert!(!sim.completion(&token_a, [834.0, 1210.0], 2.0, rot(0), 0), "stale completion A is a no-op");
        assert_eq!(sim.target, DrawableTarget { generation: 2, quarter_turns: 1 });

        assert!(sim.alongside(&token_b, [834.0, 1210.0], 2.0, rot(0), [0.0, -1.0], 0));
        assert!((sim.model_angle - 0.0001).abs() < 1e-9, "B must not double delta: {}", sim.model_angle);
        assert_eq!(sim.target, DrawableTarget { generation: 3, quarter_turns: 0 }, "A->B->A earns fresh generation");

        let exact_before = sim.exact_writes.len();
        sim.layout_changed([834.0, 1210.0], 2.0, rot(0), 1);
        assert_eq!(sim.exact_writes.len(), exact_before, "layout after alongside B does not disturb animation");
        assert!(sim.completion(&token_b, [834.0, 1210.0], 2.0, rot(0), 1));
        assert_eq!(sim.exact_writes.len(), exact_before + 1, "completion B settles exact even on dedupe");
        assert_eq!(sim.placed.unwrap().transform, [1.0, 0.0, 0.0, 1.0]);

        let stale_a = sim.turn.begin();
        let fresh_b = sim.turn.begin();
        assert!(!sim.alongside(&stale_a, [1210.0, 834.0], 2.0, rot(1), [0.0, 1.0], 1));
        assert!(sim.alongside(&fresh_b, [1210.0, 834.0], 2.0, rot(3), [0.0, -1.0], 1));
        assert!(!sim.completion(&stale_a, [1210.0, 834.0], 2.0, rot(1), 1));
        assert!(sim.completion(&fresh_b, [1210.0, 834.0], 2.0, rot(3), 1));

        let cancelled = sim.turn.begin();
        assert!(sim.alongside(&cancelled, [834.0, 1210.0], 2.0, rot(0), [0.0, 1.0], 1));
        let gen_after_move = sim.target.generation;
        assert!(sim.completion(&cancelled, [1210.0, 834.0], 2.0, rot(3), 1));
        assert_eq!(sim.target, DrawableTarget { generation: gen_after_move + 1, quarter_turns: 3 });

        let bg_turn = sim.turn.begin();
        assert!(sim.turn.end(None));
        assert!(!sim.alongside(&bg_turn, [834.0, 1210.0], 2.0, rot(0), [0.0, 1.0], 1));
        sim.layout_changed([1210.0, 834.0], 2.0, rot(1), 1);
        assert_eq!(sim.placed.unwrap().transform, [0.0, -1.0, 1.0, 0.0]);
        assert_eq!(sim.target.quarter_turns, 1, "background half-turn without resize updates target and exact placement");

        assert!((animated_rotation_endpoint(PI, [-1.0, -0.0], 0) - (2.0 * PI + 0.0001)).abs() < 1e-9);
        assert!((animated_rotation_endpoint(PI, [-1.0, 0.0], 0) - 0.0001).abs() < 1e-9);
    }
}
