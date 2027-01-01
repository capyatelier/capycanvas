use super::*;
use super::transform_frame::{inside_quad, translation};
use layer_core::authored::{Affine64, ImageObjectHandle, OccurrenceHandle, text::TextRange, vector::ItemId};
use std::{collections::BTreeSet, sync::Arc};

pub(super) const PINCH_MIN_SIDE: f32 = 120.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PinchTarget {
    TextDistort(u32),
    Transform(u64),
    Letters { visit: u32, range: TextRange },
    Text(u32),
    Images { placing: bool, objects: BTreeSet<ImageObjectHandle> },
    Vector { layer: OccurrenceHandle, items: Arc<BTreeSet<ItemId>> },
}

#[derive(Clone, Debug)]
pub(super) struct Seed {
    first_id: u64,
    first_pos: [f32; 2],
    first_ns: u64,
    doc_owner: u64,
    target: PinchTarget,
    corners: [[f64; 2]; 4],
    permitted: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Pair {
    doc_owner: u64,
    target: PinchTarget,
    camera: Camera,
    limits: [f64; 2],
    screen: Affine64,
    scale: f64,
    turn: f64,
    accepted: (Affine64, f64, f64),
    dirty: bool,
    started: bool,
}

impl Pair {
    fn new(doc_owner: u64, target: PinchTarget, camera: Camera, limits: [f64; 2], offset: Option<[f64; 2]>, started: bool) -> Self {
        let screen = offset.map_or_else(Affine64::default, |d| {
            let m = camera.view().document_to_surface.map(f64::from);
            translation([m[0] * d[0] + m[2] * d[1], m[1] * d[0] + m[3] * d[1]])
        });
        Self { doc_owner, target, camera, limits, screen, scale: 1., turn: 0., accepted: (screen, 1., 0.), dirty: false, started }
    }

    fn add_step(&mut self, step: contact_gestures::Transform) -> bool {
        let (ratio, rot) = (f64::from(step.scale), f64::from(step.rotation));
        if !ratio.is_finite() || ratio <= 0. || !rot.is_finite() || !step.from.iter().chain(&step.to).all(|v| v.is_finite()) {
            return false;
        }
        let clamped = (self.scale * ratio).clamp(self.limits[0], self.limits[1]);
        let eff_scale = clamped / self.scale;
        self.scale = clamped;
        let prev_turn = layer_core::Catch::TURN.apply(self.turn);
        self.turn += rot;
        let eff_turn = layer_core::Catch::TURN.apply(self.turn) - prev_turn;
        let (sin, cos) = eff_turn.sin_cos();
        let step_sim = translation(step.to.map(f64::from))
            .compose(Affine64([cos * eff_scale, sin * eff_scale, -sin * eff_scale, cos * eff_scale, 0., 0.]))
            .compose(translation(step.from.map(|v| -f64::from(v))));
        self.screen = step_sim.compose(self.screen);
        self.dirty = true;
        true
    }

    fn document_similarity(&self) -> Option<Affine64> {
        let [a, b, c, d, tx, ty] = self.screen.0;
        if (a - 1.).abs() <= 1e-5 && b.abs() <= 1e-5 && c.abs() <= 1e-5 && (d - 1.).abs() <= 1e-5
            && tx.abs() <= 0.01 && ty.abs() <= 0.01
        {
            return Some(Affine64::default());
        }
        let map = Affine64(self.camera.view().document_to_surface.map(f64::from));
        Some(map.inverse()?.compose(self.screen).compose(map))
    }
}

pub(super) fn box_contains_logical(quad: [[f64; 2]; 4], pt: [f64; 2], min_side: f64) -> bool {
    if !pt.iter().all(|v| v.is_finite()) || !quad.iter().flatten().all(|v| v.is_finite()) { return false; }
    if inside_quad(&quad, pt) { return true; }
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    let (ml, mr) = (mid(quad[3], quad[0]), mid(quad[1], quad[2]));
    let (mt, mb) = (mid(quad[0], quad[1]), mid(quad[2], quad[3]));
    let (au, av) = ([mr[0] - ml[0], mr[1] - ml[1]], [mb[0] - mt[0], mb[1] - mt[1]]);
    let (lu, lv) = (au[0].hypot(au[1]), av[0].hypot(av[1]));
    if lu >= min_side && lv >= min_side { return false; }
    let (u_hat, v_hat) = match (lu > 1e-6, lv > 1e-6) {
        (true, true) => ([au[0] / lu, au[1] / lu], [av[0] / lv, av[1] / lv]),
        (true, false) => { let u = [au[0] / lu, au[1] / lu]; (u, [-u[1], u[0]]) }
        (false, true) => { let v = [av[0] / lv, av[1] / lv]; ([v[1], -v[0]], v) }
        (false, false) => ([1., 0.], [0., 1.]),
    };
    let (hu, hv) = (lu.max(min_side) * 0.5, lv.max(min_side) * 0.5);
    let (c, u, v) = (mid(ml, mr), [u_hat[0] * hu, u_hat[1] * hu], [v_hat[0] * hv, v_hat[1] * hv]);
    inside_quad(&[
        [c[0] - u[0] - v[0], c[1] - u[1] - v[1]],
        [c[0] + u[0] - v[0], c[1] + u[1] - v[1]],
        [c[0] + u[0] + v[0], c[1] + u[1] + v[1]],
        [c[0] - u[0] + v[0], c[1] - u[1] + v[1]],
    ], pt)
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn pinch_owns_touch(&self) -> bool { self.element_pinch.is_some() }
    pub(super) fn pinch_live_edit(&self) -> bool { self.element_pinch.as_ref().is_some_and(|p| p.started || p.dirty) }
    pub(super) fn pinch_waiting(&self) -> bool {
        self.element_pinch.as_ref().is_some_and(|p| !self.pair_still_valid(p) || (p.dirty && (p.started || !self.finger_stroke_waits())))
    }

    fn active_pinch_box(&self) -> Option<(PinchTarget, [[f64; 2]; 4], bool)> {
        if let Some((id, c)) = self.active_text_distort_box() { return Some((PinchTarget::TextDistort(id), c, self.finger_may_grab_handle(false))); }
        if let Some((serial, c)) = self.active_transform_box() { return Some((PinchTarget::Transform(serial), c, self.finger_may_grab_handle(false))); }
        if let Some((visit, range, c)) = self.active_letter_box() { return Some((PinchTarget::Letters { visit, range }, c, self.finger_may_grab_handle(true))); }
        if let Some((id, c)) = self.active_text_box() { return Some((PinchTarget::Text(id), c, self.finger_may_grab_handle(true))); }
        if let Some((placing, objects, c)) = self.active_image_box() { return Some((PinchTarget::Images { placing, objects }, c, self.finger_may_grab_handle(false))); }
        self.active_vector_box().map(|(s, c)| (PinchTarget::Vector { layer: s.layer, items: s.items }, c, self.finger_may_grab_handle(false)))
    }

    fn target_box(&self, doc_owner: u64, target: &PinchTarget) -> Option<[[f64; 2]; 4]> {
        if self.engine.document().owner != doc_owner { return None; }
        match target {
            PinchTarget::TextDistort(id) => self.active_text_distort_box().filter(|(cur, _)| *cur == *id).map(|(_, c)| c),
            PinchTarget::Transform(serial) => self.active_transform_box().filter(|(s, _)| *s == *serial).map(|(_, c)| c),
            PinchTarget::Letters { visit, range } => self.active_letter_box().filter(|(v, r, _)| *v == *visit && *r == *range).map(|(_, _, c)| c),
            PinchTarget::Text(id) => self.active_text_box().filter(|(cur, _)| *cur == *id).map(|(_, c)| c),
            PinchTarget::Images { placing, objects } => self.active_image_box()
                .filter(|(p, o, _)| *p == *placing && o == objects)
                .map(|(_, _, c)| c),
            PinchTarget::Vector { layer, items } => self.active_vector_box()
                .filter(|(s, _)| s.layer == *layer && s.items == *items)
                .map(|(_, c)| c),
        }
    }

    fn target_body_offset(&self, target: &PinchTarget) -> Option<[f64; 2]> {
        match target {
            PinchTarget::TextDistort(_) => None,
            PinchTarget::Transform(serial) => self.transform_body_offset(*serial),
            PinchTarget::Letters { visit, range } => self.letters_body_offset(*visit, *range),
            PinchTarget::Text(id) => self.text_body_offset(*id),
            PinchTarget::Images { objects, .. } => self.image_body_offset(objects),
            PinchTarget::Vector { layer, items } => self.vector_body_offset(*layer, items),
        }
    }

    fn target_scale_limits(&self, target: &PinchTarget, c: [[f64; 2]; 4]) -> [f64; 2] {
        match target {
            PinchTarget::TextDistort(_) | PinchTarget::Text(_) => {
                let s = (c[1][0] - c[0][0]).hypot(c[1][1] - c[0][1]).max((c[2][0] - c[1][0]).hypot(c[2][1] - c[1][1])).max(1.);
                [(1. / s).max(1e-3), 100.]
            }
            PinchTarget::Transform(serial) => self.transform_scale_limits(*serial).unwrap_or([0.001, 100.]),
            PinchTarget::Letters { .. } => [text_letters::MIN_LETTER_SCALE, text_letters::MAX_LETTER_SCALE],
            PinchTarget::Images { .. } => self.image_scale_limits().unwrap_or([1e-3, 1e6]),
            PinchTarget::Vector { .. } => self.vector_scale_limits().unwrap_or([1e-3, 1e6]),
        }
    }

    fn begin_pinch_target(&mut self, target: &PinchTarget, join_move: bool) -> bool {
        match target {
            PinchTarget::TextDistort(id) => self.text_distort_pinch_begin(*id),
            PinchTarget::Transform(serial) => self.transform_pinch_begin(*serial, join_move),
            PinchTarget::Letters { visit, range } => self.letters_pinch_begin(*visit, *range, join_move),
            PinchTarget::Text(id) => self.text_pinch_begin(*id, join_move),
            PinchTarget::Images { placing, objects } => self.image_pinch_begin(*placing, objects, join_move),
            PinchTarget::Vector { layer, items } => self.vector_pinch_begin(*layer, items, join_move),
        }
    }

    fn apply_pinch_target(&mut self, target: &PinchTarget, sim: Affine64) -> Result<bool, String> {
        match target {
            PinchTarget::TextDistort(id) => self.text_distort_pinch_apply(*id, sim),
            PinchTarget::Transform(serial) => self.transform_pinch_apply(*serial, sim),
            PinchTarget::Letters { visit, .. } => self.letters_pinch_apply(*visit, sim),
            PinchTarget::Text(id) => self.text_pinch_apply(*id, sim),
            PinchTarget::Images { .. } => self.image_pinch_apply(sim),
            PinchTarget::Vector { layer, .. } => self.vector_pinch_apply(*layer, sim),
        }
    }

    fn end_pinch_target(&mut self, target: &PinchTarget, apply: bool) -> Result<bool, String> {
        match target {
            PinchTarget::TextDistort(id) => self.text_distort_pinch_end(*id, apply),
            PinchTarget::Transform(serial) => self.transform_pinch_end(*serial, apply),
            PinchTarget::Letters { .. } => self.letters_pinch_end(apply),
            PinchTarget::Text(id) => self.text_pinch_end(*id, apply),
            PinchTarget::Images { .. } => self.finish_object_gesture(apply),
            PinchTarget::Vector { .. } => self.vector_pinch_end(apply),
        }
    }

    fn pair_still_valid(&self, pair: &Pair) -> bool {
        self.finger_canvas_available()
            && self.state.camera.view() == pair.camera.view()
            && self.target_box(pair.doc_owner, &pair.target).is_some()
    }

    fn surface_hits_box(&self, corners: [[f64; 2]; 4], surface: [f32; 2]) -> bool {
        let dpi = f64::from(self.surface_scale());
        let quad = corners.map(|doc| { let s = self.state.camera.document_to_surface64(doc); [s[0] / dpi, s[1] / dpi] });
        box_contains_logical(quad, [f64::from(surface[0]) / dpi, f64::from(surface[1]) / dpi], f64::from(PINCH_MIN_SIDE))
    }

    pub(super) fn pinch_seed_down(&mut self, id: u64, position: [f32; 2], time_ns: u64) {
        if self.finger.pen.is_some() || self.touch_box.is_some() || self.element_pinch.is_some()
            || self.touch.contacts.active() || self.interaction.pointer.is_some()
            || (self.trying() && !self.text_distort_active()) || !self.finger_canvas_available()
        {
            return;
        }
        if let Some((target, corners, permitted)) = self.active_pinch_box() {
            self.touch_box = Some(Seed {
                first_id: id, first_pos: position, first_ns: time_ns,
                doc_owner: self.engine.document().owner, target, corners, permitted,
            });
        }
    }

    pub(super) fn pinch_try_claim(&mut self, id: u64, position: [f32; 2], time_ns: u64, reply: &mut InputReply) -> Result<bool, String> {
        let Some(seed) = self.touch_box.take() else { return Ok(false); };
        if self.element_pinch.is_some() || self.finger.pen.is_some() || id == seed.first_id
            || (self.trying() && !self.text_distort_active()) || !self.finger_canvas_available()
            || self.touch.contacts.decided() == Some(crate::interaction::TouchGesture::Hold) || !seed.permitted
        {
            return Ok(false);
        }
        let body_offset = self.target_body_offset(&seed.target);
        if let Some(offset) = body_offset {
            let Some(live_corners) = self.target_box(seed.doc_owner, &seed.target) else { return Ok(false); };
            if !self.surface_hits_box(seed.corners, seed.first_pos) || !self.surface_hits_box(live_corners, position) {
                return Ok(false);
            }
            if let Some(cam_snap) = self.interaction.gesture_camera.take()
                && let Some(change) = self.restore_gesture_camera(cam_snap)
            {
                reply.change = reply.change.merged(change);
            }
            self.detach_finger_stream(reply);
            let limits = self.target_scale_limits(&seed.target, seed.corners);
            if !self.begin_pinch_target(&seed.target, true) { return Ok(false); }
            self.element_pinch = Some(Pair::new(seed.doc_owner, seed.target, self.state.camera.clone(), limits, Some(offset), true));
            return Ok(true);
        }
        if time_ns.saturating_sub(seed.first_ns) > contact_gestures::CHORD_NS { return Ok(false); }
        if !self.surface_hits_box(seed.corners, seed.first_pos) || !self.surface_hits_box(seed.corners, position) {
            return Ok(false);
        }
        if let Some(cam_snap) = self.interaction.gesture_camera.take()
            && let Some(change) = self.restore_gesture_camera(cam_snap)
        {
            reply.change = reply.change.merged(change);
        }
        if self.finger.has_contact() || self.finger.raw.is_some() { self.withdraw_finger(reply)?; }
        if self.cancel_text_shape_drag() {
            if self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch) { self.interaction.pointer = None; }
            reply.change = reply.change.merged(self.changed(regions::SETTINGS_BAR, true));
        }
        if self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch && p.navigation.is_some()) {
            let change = self.cancel_navigation_contact()?;
            reply.change = reply.change.merged(change);
        }
        let Some(corners) = self.target_box(seed.doc_owner, &seed.target) else { return Ok(false); };
        let limits = self.target_scale_limits(&seed.target, corners);
        self.finger.withdrawn = true;
        self.element_pinch = Some(Pair::new(seed.doc_owner, seed.target, self.state.camera.clone(), limits, None, false));
        Ok(true)
    }

    pub(super) fn pinch_step(&mut self, gesture: Option<crate::interaction::TouchGesture>, reply: &mut InputReply) -> Result<bool, String> {
        let Some(pair) = self.element_pinch.as_ref() else { return Ok(false); };
        if !self.pair_still_valid(pair) {
            let change = self.end_pair(false, true)?;
            reply.change = reply.change.merged(change);
            return Ok(false);
        }
        if self.touch.contacts.repeat_fingers() > 1 && let Some(step) = self.touch.contacts.transform()
            && let Some(pair) = self.element_pinch.as_mut() && pair.add_step(step)
        {
            reply.change.canvas_wake = true;
        }
        let quick = matches!(gesture, Some(crate::interaction::TouchGesture::QuickPinch { .. }));
        if !self.touch.contacts.active() {
            self.sync_element_pinch();
            let change = self.end_pair(true, false)?;
            reply.change = reply.change.merged(change);
        }
        Ok(quick)
    }

    pub(super) fn sync_element_pinch(&mut self) {
        let Some(valid) = self.element_pinch.as_ref().map(|p| self.pair_still_valid(p)) else { return; };
        if !valid { let _ = self.end_pair(false, true); return; }
        if self.finger_stroke_waits() { return; }
        let Some((target, started, sim)) = self.element_pinch.as_mut().and_then(|p| {
            if !p.dirty { return None; }
            p.dirty = false;
            Some((p.target.clone(), p.started, p.document_similarity()?))
        }) else {
            return;
        };
        if !started {
            if !self.begin_pinch_target(&target, false) { let _ = self.end_pair(false, true); return; }
            if let Some(pair) = self.element_pinch.as_mut() { pair.started = true; }
        }
        let accepted = match self.apply_pinch_target(&target, sim) {
            Ok(ok) => ok,
            Err(cause) => { self.notify(cause); false }
        };
        if let Some(pair) = self.element_pinch.as_mut() {
            if accepted { pair.accepted = (pair.screen, pair.scale, pair.turn); }
            else { (pair.screen, pair.scale, pair.turn) = pair.accepted; }
        }
    }

    pub(super) fn pinch_commit_for_command(&mut self) -> Result<UiChange, String> {
        self.touch_box = None;
        if self.element_pinch.is_none() { return Ok(UiChange::default()); }
        self.sync_element_pinch();
        self.end_pair(true, true)
    }

    pub(super) fn pinch_cancel(&mut self, block_navigation: bool) -> Result<UiChange, String> {
        self.touch_box = None;
        self.end_pair(false, block_navigation)
    }

    fn end_pair(&mut self, apply: bool, block_navigation: bool) -> Result<UiChange, String> {
        let Some(pair) = self.element_pinch.take() else { return Ok(UiChange::default()); };
        if self.touch.contacts.active() {
            self.finger.withdrawn = true;
            if block_navigation { self.touch.cancel_navigation(); }
        }
        if !pair.started { return Ok(UiChange::default()); }
        let changed = self.end_pinch_target(&pair.target, apply)?;
        let mut regions = if apply { self.settle_open_step() } else { 0 };
        if changed {
            self.refresh_tools();
            if self.refresh_commands() { regions |= regions::COMMANDS; }
            regions |= regions::BRUSH | regions::DOCUMENT;
        }
        Ok(if regions != 0 { self.changed(regions, true) } else { UiChange::default() })
    }
}
