use super::*;
use crate::camera::Fit;
use crate::interaction::NavigationContact;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ViewPosition {
    zoom: f32,
    rotation: f32,
    flipped: [bool; 2],
    center: [f32; 2],
}
impl ViewPosition {
    pub(super) fn capture(camera: &Camera) -> Self {
        let center = camera.view_center().map(f64::from);
        Self { zoom: camera.zoom, rotation: camera.rotation, flipped: camera.flipped,
            center: camera.surface_to_document64(center).map(|v| v as f32) }
    }
    pub(super) fn restore(self, camera: &mut Camera) {
        camera.zoom = self.zoom;
        camera.rotation = self.rotation;
        camera.flipped = self.flipped;
        camera.center_on(self.center);
    }
}

struct PinchFocus {
    document: [f32; 2],
    surface: [f32; 2],
}

impl PinchFocus {
    fn project(camera: &Camera, [x, y]: [f32; 2]) -> [f32; 2] {
        let point = layer_core::Affine(camera.document_to_surface()).map(layer_core::Point { x, y });
        [point.x, point.y]
    }

    fn new(camera: &Camera, size: [u32; 2], fit: Fit) -> Self {
        let document = camera.visible_document_center(size, fit);
        Self { document, surface: Self::project(camera, document) }
    }
}

pub(super) struct PinchAnimation {
    start_ns: u64,
    duration_ns: u64,
    restoring: bool,
    from_zoom: f32,
    from_rotation: f32,
    from_focus: PinchFocus,
    to_focus: PinchFocus,
    rotation_delta: f32,
    to: Camera,
}

impl PinchAnimation {
    fn new(start_ns: u64, from: &Camera, to: Camera, restoring: bool, document: [u32; 2], fit: Fit) -> Self {
        let rotation_delta = Camera::wrapped_angle(to.rotation - from.rotation);
        let zoom = (to.zoom.log2() - from.zoom.log2()).abs() / 2.5_f32.log2();
        let turn = rotation_delta.abs() / std::f32::consts::FRAC_PI_6;
        let from_focus = PinchFocus::new(from, document, fit);
        let to_focus = PinchFocus::new(&to, document, fit);
        let (pan_from, pan_to) = if restoring {
            (PinchFocus::project(from, to_focus.document), to_focus.surface)
        } else {
            (from_focus.surface, PinchFocus::project(&to, from_focus.document))
        };
        let [width, height] = from.viewport.map(|v| v.max(1) as f32);
        let pan = ((pan_to[0] - pan_from[0]).abs() / width).max((pan_to[1] - pan_from[1]).abs() / height);
        let pan_zoom = zoom.max(3. * pan);
        let distance = f64::from(pan_zoom.max(turn).min(1.));
        let mut duration = 200. * distance * (3. - distance);
        if !restoring && duration > 100. {
            duration *= Self::settling_fraction(true, pan_zoom, turn) / Self::settling_fraction(false, pan_zoom, turn);
        }
        let duration_ms = duration.clamp(100., 400.).round() as u64;
        Self { start_ns, duration_ns: duration_ms * 1_000_000, restoring, from_zoom: from.zoom,
            from_rotation: from.rotation, from_focus, to_focus, rotation_delta, to }
    }

    fn settling_fraction(restoring: bool, pan_zoom: f32, turn: f32) -> f64 {
        let threshold = 0.01 * f64::from(pan_zoom.max(turn));
        let (mut moving, mut settled) = (0., 1.);
        for _ in 0..12 {
            let t = (moving + settled) * 0.5;
            let (position, angle) = Self::progress(t, restoring);
            let remaining = (f64::from(pan_zoom) * (1. - position)).max(f64::from(turn) * (1. - angle));
            if remaining > threshold { moving = t; } else { settled = t; }
        }
        settled
    }

    fn progress(t: f64, restoring: bool) -> (f64, f64) {
        let remaining = 1. - t;
        let progress = if restoring {
            1. - remaining.powi(3)
        } else {
            1. - remaining.powi(2) * (1. - 1.9 * t * remaining)
        };
        let turn = if restoring {
            progress + t * remaining.powi(5)
        } else {
            0.25 * t + t.powi(4) * (4. - 3.25 * t)
        };
        (progress, turn)
    }

    fn sample(&self, camera: &mut Camera, elapsed: u64) {
        let (progress, turn) = Self::progress(elapsed as f64 / self.duration_ns as f64, self.restoring);
        let start_depth = f64::from(self.from_zoom).recip();
        let end_depth = f64::from(self.to.zoom).recip();
        let depth = start_depth * (end_depth / start_depth).powf(progress);
        let travel = if start_depth == end_depth { progress } else { (depth - start_depth) / (end_depth - start_depth) };
        let projected = travel * end_depth / depth;
        let lerp = |from: [f32; 2], to: [f32; 2], fraction: f64| {
            std::array::from_fn(|i| (f64::from(from[i]) * (1. - fraction) + f64::from(to[i]) * fraction) as f32)
        };
        camera.rotation = Camera::wrapped_angle(self.from_rotation + self.rotation_delta * turn as f32);
        camera.zoom = depth.recip() as f32;
        camera.place(lerp(self.from_focus.document, self.to_focus.document, travel),
            lerp(self.from_focus.surface, self.to_focus.surface, projected));
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    pub previous: Option<ViewPosition>,
    pub saved: Option<ViewPosition>,
    pub quick_fit: Option<(Camera, layer_render::ViewState)>,
    pub pinch: Option<PinchAnimation>,
    pub indirect_pinch: Option<IndirectPinch>,
    pub rotation_snap: layer_core::RotationSnap,
    pub free: Option<FreeView>,
}

pub(super) struct IndirectPinch {
    before: Camera,
    last_revision: u64,
    tracker: contact_gestures::ScaleQuickPinch,
}

pub(super) struct FreeView {
    revision: u64,
    zoom: f32,
    translation: [f32; 2],
}

const VISIBLE_CANVAS_MARGIN: f32 = 64.;

pub(super) fn command_mode(command: CommandId) -> Option<NavigationMode> {
    match command {
        CommandId::Hand => Some(NavigationMode::Pan),
        CommandId::Zoom => Some(NavigationMode::Zoom),
        CommandId::RotateView => Some(NavigationMode::Rotate),
        _ => None,
    }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn append_navigation_overlay(&self, segments: &mut Vec<layer_render::CursorSegment>) {
        self.append_straight_line_overlay(segments);
        let Some(pointer) = self.interaction.pointer else { return };
        let Some(contact) = pointer.navigation.filter(|c| c.zoom.drag == ZoomDrag::Area && c.dragged && matches!(c.mode, NavigationMode::Zoom | NavigationMode::ZoomOut)) else { return };
        let dpi = self.logical_viewport.map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        let [x, y] = contact.origin.map(|v| v / dpi);
        let [u, v] = pointer.position.map(|v| v / dpi);
        let points = [[x, y], [u, y], [u, v], [x, v]];
        for index in 0..4 {
            segments.push(layer_render::CursorSegment { from: points[index], to: points[(index + 1) % 4], distance: 0., marker: 0., scale: 1. });
        }
    }
    pub fn begin_view_gesture(&mut self) {
        self.navigation.free = None;
        if self.navigation_idle() { self.remember_view(); }
    }
    pub(super) fn remember_view(&mut self) {
        self.navigation.free = None;
        self.navigation.rotation_snap.reset();
        self.touch.reset_rotation();
        self.navigation.previous = Some(ViewPosition::capture(&self.state.camera));
    }
    pub(super) fn restore_camera_view(&mut self, from: &Camera) -> bool {
        let changed = self.state.camera.zoom != from.zoom
            || self.state.camera.translation != from.translation
            || self.state.camera.rotation != from.rotation
            || self.state.camera.flipped != from.flipped;
        if changed {
            self.state.camera.zoom = from.zoom;
            self.state.camera.translation = from.translation;
            self.state.camera.rotation = from.rotation;
            self.state.camera.flipped = from.flipped;
            self.state.camera.revision += 1;
            self.sync_camera();
        }
        changed
    }
    pub(super) fn capture_gesture_camera(&mut self, rollback_armed: bool) {
        if self.interaction.gesture_camera.is_none() {
            self.interaction.gesture_camera = Some(crate::interaction::GestureCamera {
                camera: self.state.camera.clone(),
                previous_view: self.navigation.previous,
                initial_fit: self.initial_fit,
                last_revision: self.state.camera.revision,
                moved: false,
                rollback_armed,
                keep_view: false,
                members: Vec::new(),
            });
        }
    }
    pub(super) fn add_gesture_camera_member(&mut self, id: u64, position: [f32; 2]) {
        if !position.iter().all(|v| v.is_finite()) {
            return;
        }
        if let Some(gesture) = self.interaction.gesture_camera.as_mut()
            && gesture.rollback_armed
        {
            if let Some((_, stored)) = gesture.members.iter_mut().find(|(member, _)| *member == id) {
                *stored = position;
            } else {
                gesture.members.push((id, position));
            }
        }
    }
    pub(super) fn note_gesture_camera_position(&mut self, id: u64, position: [f32; 2]) {
        if !position.iter().all(|v| v.is_finite()) {
            return;
        }
        if let Some(gesture) = self.interaction.gesture_camera.as_mut()
            && let Some((_, stored)) = gesture.members.iter_mut().find(|(member, _)| *member == id)
        {
            *stored = position;
        }
    }
    pub(super) fn gesture_camera_member_position(&self, id: u64) -> Option<[f32; 2]> {
        self.interaction
            .gesture_camera
            .as_ref()
            .and_then(|gesture| gesture.members.iter().find_map(|&(member, pos)| (member == id).then_some(pos)))
    }
    pub(super) fn prepare_gesture_camera_motion(&mut self) {
        let Some(gesture) = self.interaction.gesture_camera.as_mut() else { return };
        if self.state.camera.viewport != gesture.camera.viewport {
            self.interaction.gesture_camera = None;
            return;
        }
        if self.state.camera.revision != gesture.last_revision {
            if gesture.moved {
                self.interaction.gesture_camera = None;
            } else {
                gesture.camera = self.state.camera.clone();
                gesture.previous_view = self.navigation.previous;
                gesture.initial_fit = self.initial_fit;
                gesture.last_revision = self.state.camera.revision;
            }
        }
    }
    pub(super) fn note_gesture_camera_motion(&mut self, revision_before: u64) {
        if self.state.camera.revision != revision_before
            && let Some(gesture) = self.interaction.gesture_camera.as_mut()
        {
            gesture.moved = true;
            gesture.last_revision = self.state.camera.revision;
        }
    }
    pub(super) fn restore_gesture_camera(&mut self, snapshot: crate::interaction::GestureCamera) -> Option<UiChange> {
        if snapshot.camera.viewport != self.state.camera.viewport
            || (snapshot.rollback_armed && self.state.camera.revision != snapshot.last_revision)
        {
            return None;
        }
        self.navigation.free = None;
        self.navigation.rotation_snap.reset();
        self.touch.reset_rotation();
        self.navigation.previous = snapshot.previous_view;
        self.initial_fit = snapshot.initial_fit;
        self.restore_camera_view(&snapshot.camera).then(|| self.changed(regions::CAMERA, true))
    }
    pub(super) fn finish_gesture_camera_member(&mut self, id: u64, keep_view: bool) {
        if let Some(gesture) = self.interaction.gesture_camera.as_mut()
            && let Some(index) = gesture.members.iter().position(|&(member, _)| member == id)
        {
            gesture.members.remove(index);
            gesture.keep_view |= keep_view;
        }
    }
    pub(super) fn settle_gesture_camera(&mut self) -> Option<UiChange> {
        let touch_nav_active = self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch && p.navigation.is_some());
        if self.touch.contacts.active() || touch_nav_active {
            return None;
        }
        let gesture = self.interaction.gesture_camera.as_ref()?;
        if !gesture.members.is_empty() {
            return None;
        }
        let snapshot = self.interaction.gesture_camera.take()?;
        if snapshot.rollback_armed && !snapshot.keep_view {
            self.restore_gesture_camera(snapshot)
        } else {
            None
        }
    }
    pub(super) fn free_camera(&self) -> Camera {
        let mut camera = self.state.camera.clone();
        if let Some(free) = self.navigation.free.as_ref().filter(|free| free.revision == camera.revision) {
            camera.zoom = free.zoom;
            camera.translation = free.translation;
        }
        camera
    }
    pub(crate) fn view_bounds(&self) -> crate::camera::ViewBounds {
        let document = self.engine.document().composition().size;
        crate::camera::ViewBounds {
            document,
            margin: VISIBLE_CANVAS_MARGIN * self.surface_scale(),
            max_zoom: self.state.camera.max_zoom(document),
        }
    }
    pub(super) fn keep_canvas_in_view(&mut self) -> bool {
        if self.initial_fit { return false; }
        let camera = &self.state.camera;
        let [x, y, width, height] = camera.work_area;
        let shown = camera.bounded(self.view_bounds(), [x + width * 0.5, y + height * 0.5]);
        if shown == *camera { return false; }
        self.state.camera = Camera { revision: shown.revision + 1, ..shown };
        self.automatic_camera_revision += 1;
        self.sync_camera();
        true
    }
    pub(super) fn show_camera(&mut self, free: Camera, anchor: [f32; 2]) {
        self.state.camera = free.bounded(self.view_bounds(), anchor);
        self.navigation.free = Some(FreeView { revision: free.revision, zoom: free.zoom, translation: free.translation });
        self.initial_fit = false;
        self.sync_camera();
    }
    pub(super) fn zoom_anchor(&self, point: [f32; 2]) -> [f32; 2] {
        self.free_camera().canvas_anchor(self.engine.document().composition().size, point)
    }
    pub fn navigation_mode(&self) -> Option<NavigationMode> {
        if let Some(mode) = self.interaction.pointer.and_then(|p| p.navigation.map(|n| n.mode)) { return Some(mode); }
        let mode = self.interaction.navigation.as_ref().map(|(_, mode)| *mode)
            .or_else(|| self.layer_interaction.tool.navigation())?;
        let mode = if mode == NavigationMode::Zoom && self.state.settings.zoom_tool.zoom_out { NavigationMode::ZoomOut } else { mode };
        Some(if self.interaction.modifiers.alt && !self.in_modifier_hold("alt") {
            match mode { NavigationMode::Zoom => NavigationMode::ZoomOut, NavigationMode::ZoomOut => NavigationMode::Zoom, _ => mode }
        } else { mode })
    }
    pub fn canvas_system_cursor(&self) -> crate::CanvasSystemCursor {
        let navigation = self.navigation_mode();
        if navigation.is_none() && let Some(cursor) = self.text_cursor() { return cursor; }
        crate::CanvasSystemCursor::new(navigation, self.state.fill_gesture.as_ref().is_some_and(|g| g.resize_cursor))
    }
    pub(super) fn begin_navigation(&mut self, button: PointerButton, origin: [f32; 2]) -> NavigationContact {
        self.interaction.navigation_tap = false;
        let mode = if button == PointerButton::Pan { NavigationMode::Pan }
            else { self.navigation_mode().unwrap_or_default() };
        let brush_size = if mode.resizes_brush() { self.begin_brush_size_drag() } else {
            if mode != NavigationMode::PickLayer { self.remember_view(); }
            None
        };
        let mut zoom = self.state.settings.zoom_tool;
        if self.interaction.modifiers.shift && !self.in_modifier_hold("shift") { zoom.drag = ZoomDrag::Area; }
        NavigationContact { mode, origin, dragged: false, zoom, brush_size }
    }
    pub(super) fn release_navigation(&mut self, key: &str) -> Result<UiChange, String> {
        if self.interaction.navigation.as_ref().is_some_and(|(token, _)| token == key) {
            let (_, mode) = self.interaction.navigation.take().unwrap();
            if std::mem::take(&mut self.interaction.navigation_tap) {
                let command = match mode { NavigationMode::Pan => CommandId::Hand,
                    NavigationMode::Rotate => CommandId::RotateView, _ => CommandId::Zoom };
                return self.dispatch(UiAction::Invoke { command });
            }
        }
        Ok(UiChange::default())
    }
    pub(super) fn navigate_pointer(&mut self, contact: &mut NavigationContact, previous: [f32; 2],
        phase: ContactPhase, position: [f32; 2]) -> Result<UiChange, String> {
        if contact.mode.resizes_brush() { return self.drag_brush_size(contact, phase, position); }
        if contact.mode == NavigationMode::PickLayer {
            return Ok(if phase == ContactPhase::Up { self.request_layer_pick_at(position) } else { UiChange::default() });
        }
        if phase == ContactPhase::Cancel { return Ok(self.changed(regions::CAMERA, true)); }
        if phase == ContactPhase::Down { return Ok(UiChange::default()); }
        let dpi = self.logical_viewport.map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        let moved = (position[0] - contact.origin[0]).hypot(position[1] - contact.origin[1]) > 3. * dpi;
        let from = if contact.dragged { previous } else { contact.origin };
        contact.dragged |= moved;
        if contact.dragged {
            if matches!(contact.mode, NavigationMode::Zoom | NavigationMode::ZoomOut) && contact.zoom.drag == ZoomDrag::Area {
                if self.interaction.pressed.iter().any(|key| key == " ") && !self.in_modifier_hold(" ") && phase == ContactPhase::Move {
                    for axis in 0..2 { contact.origin[axis] += position[axis] - previous[axis]; }
                }
                if phase == ContactPhase::Up && !self.state.camera.zoom_locked
                    && (position[0] - contact.origin[0]).abs().min((position[1] - contact.origin[1]).abs()) > 3. * dpi {
                    let mut camera = self.state.camera.clone();
                    let center = [(contact.origin[0] + position[0]) * 0.5, (contact.origin[1] + position[1]) * 0.5];
                    let point = camera.surface_to_document64(center.map(f64::from)).map(|v| v as f32);
                    let [_, _, width, height] = camera.view_area();
                    let scale = (width / (position[0] - contact.origin[0]).abs().max(1.))
                        .min(height / (position[1] - contact.origin[1]).abs().max(1.));
                    camera.zoom = (camera.zoom * scale).clamp(MIN_ZOOM, self.view_bounds().max_zoom);
                    camera.center_on(point);
                    self.show_camera(camera, center);
                }
                return Ok(self.changed(regions::CAMERA, true));
            }
            return match contact.mode {
                NavigationMode::Pan => self.gesture(from, position, 1., 0.),
                NavigationMode::Zoom | NavigationMode::ZoomOut => {
                    if contact.zoom.drag == ZoomDrag::ClickOnly { return Ok(UiChange::default()); }
                    let scale = (contact.zoom.direction.distance(from, position) / dpi * 0.01 * self.state.settings.zoom_speed).clamp(-10., 10.).exp();
                    let anchor = self.zoom_anchor(contact.origin);
                    self.gesture(anchor, anchor, scale, 0.)
                }
                NavigationMode::Rotate => {
                    let center = self.state.camera.view_center();
                    let angle = |p: [f32; 2]| (p[1] - center[1]).atan2(p[0] - center[0]);
                    let delta = (angle(position) - angle(from) + std::f32::consts::PI)
                        .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                    self.navigation_gesture(center, center, 1., delta, true)
                }
                NavigationMode::BrushSize | NavigationMode::BrushSizeFromSmallest | NavigationMode::BrushDiameter
                | NavigationMode::BrushDiameterFromSmallest | NavigationMode::PickLayer | NavigationMode::StraightLine => Ok(UiChange::default()),
            };
        }
        if phase != ContactPhase::Up { return Ok(UiChange::default()); }
        if matches!(contact.mode, NavigationMode::Zoom | NavigationMode::ZoomOut) {
            if self.state.camera.zoom_locked { return Ok(UiChange::default()); }
            let scale = if contact.mode == NavigationMode::ZoomOut { 0.5_f32.sqrt() } else { 2_f32.sqrt() };
            let from = self.zoom_anchor(contact.origin);
            let to = if contact.zoom.center_clicked_point { self.state.camera.view_center() } else { from };
            return self.gesture(from, to, scale, 0.);
        }
        Ok(UiChange::default())
    }
    fn request_layer_pick_at(&mut self, position: [f32; 2]) -> UiChange {
        let [dx, dy] = self.state.camera.surface_to_document64(position.map(f64::from));
        let [w, h] = self.engine.document().composition().size;
        if dx.is_finite() && dy.is_finite() && dx >= 0. && dy >= 0. && dx < f64::from(w) && dy < f64::from(h) {
            self.eyedropper.queue_layer_pick([dx.floor() as u32, dy.floor() as u32]);
            return self.changed(0, true);
        }
        UiChange::default()
    }
    pub(super) fn cancel_navigation_contact(&mut self) -> Result<UiChange, String> {
        let Some(contact) = self.interaction.pointer.and_then(|pointer| pointer.navigation) else { return Ok(UiChange::default()) };
        self.interaction.pointer = None;
        let change = self.drag_brush_size(&contact, ContactPhase::Cancel, contact.origin)?;
        Ok(change.merged(self.changed(regions::CAMERA, true)))
    }
    pub(super) fn navigation_key(&mut self, key: &str, pressed: bool, reply: &mut InputReply) -> Result<bool, String> {
        if let Some(contact) = self.interaction.pointer.and_then(|pointer| pointer.navigation) {
            let area = contact.zoom.drag == ZoomDrag::Area && matches!(contact.mode, NavigationMode::Zoom | NavigationMode::ZoomOut);
            if key == "escape" && (area || contact.brush_size.is_some()) {
                if pressed {
                    let change = self.cancel_navigation_contact()?;
                    reply.change = reply.change.merged(change);
                    self.settle_holds_into(reply)?;
                    reply.navigation_cursor = self.navigation_mode();
                    reply.pan_cursor = reply.navigation_cursor == Some(NavigationMode::Pan);
                }
                reply.handled = true;
                return Ok(true);
            }
            if key == " " && area { reply.handled = true; return Ok(true); }
        }
        if self.navigation_mode() != Some(NavigationMode::Pan) || !self.navigation_idle()
            || self.interaction.modifiers.command || self.interaction.modifiers.alt { return Ok(false); }
        let direction = match key {
            "arrowleft" => [1., 0.], "arrowright" => [-1., 0.],
            "arrowup" | "pageup" => [0., 1.], "arrowdown" | "pagedown" => [0., -1.],
            _ => return Ok(false),
        };
        if pressed {
            self.interaction.navigation_tap = false;
            self.remember_view();
            let camera = &self.state.camera;
            let center = camera.view_center();
            let amount = if key.starts_with("page") { camera.work_area[3] * 0.9 } else { 40. *
                self.logical_viewport.map_or(1., |v| camera.viewport[0] as f32 / v[0]) };
            reply.change = reply.change.merged(self.gesture(center, [center[0] + direction[0] * amount, center[1] + direction[1] * amount], 1., 0.)?);
        }
        reply.handled = true;
        reply.pan_cursor = true;
        reply.navigation_cursor = Some(NavigationMode::Pan);
        Ok(true)
    }
    pub(super) fn canvas_fit(&self) -> Fit {
        self.layout_presentation_input().canvas_fit(self.workspace_viewport())
    }

    pub(super) fn quick_pinch(&mut self, outward: bool, start_ns: u64) -> Option<UiChange> {
        let before = self.interaction.gesture_camera.take()?.camera;
        self.quick_pinch_from(before, outward, start_ns)
    }

    pub(super) fn quick_pinch_from(&mut self, before: Camera, outward: bool, start_ns: u64) -> Option<UiChange> {
        let document = self.engine.document().composition().size;
        let fit = self.canvas_fit();
        let mut target = self.state.camera.clone();
        if outward {
            if !self.state.settings.quick_pinch_restore
                || !self.navigation.quick_fit.as_ref().is_some_and(|(_, fit)| before.view() == *fit) {
                return None;
            }
            let (previous, _) = self.navigation.quick_fit.take()?;
            target.zoom = previous.zoom;
            target.rotation = previous.rotation;
            target.translation = previous.translation;
            target.flipped = previous.flipped;
        } else {
            if !self.state.settings.quick_pinch_fit { return None; }
            let quarter = std::f32::consts::FRAC_PI_2;
            target.rotation = (target.rotation / quarter).round() * quarter;
            target.fit_document(document, fit);
            self.navigation.previous = Some(ViewPosition::capture(&before));
            self.navigation.quick_fit = Some((before, target.view()));
        }
        self.initial_fit = false;
        self.navigation.rotation_snap.reset();
        if self.state.reduced_motion || target.view() == self.state.camera.view() {
            target.revision = self.state.camera.revision + 1;
            self.state.camera = target;
            self.sync_camera();
        } else {
            self.navigation.pinch = Some(PinchAnimation::new(start_ns, &self.state.camera, target, outward, document, fit));
        }
        Some(self.changed(regions::CAMERA, true))
    }

    fn indirect_pinch_eligible(&self) -> bool {
        !self.touch.contacts.active() && !self.workspace_transition && !self.workspace_read_only()
            && !self.state.settings_open && !self.interaction.facts.popup_open && self.state.command_search.is_none()
            && self.interaction.pointer.is_none() && self.eyedropper.picking.previous.is_none()
            && self.navigation_idle() && self.touch_canvas_idle()
    }

    fn indirect_pinch_unchanged(&self, pinch: &IndirectPinch) -> bool {
        self.state.camera.viewport == pinch.before.viewport && self.state.camera.revision == pinch.last_revision
    }

    pub fn begin_indirect_pinch(&mut self, time_ns: u64, explicit_end: bool) {
        self.navigation.indirect_pinch = None;
        if explicit_end && self.indirect_pinch_eligible() {
            if self.navigation.pinch.take().is_some() && let Some((_, fit)) = &mut self.navigation.quick_fit {
                *fit = self.state.camera.view();
            }
            self.navigation.indirect_pinch = Some(IndirectPinch {
                before: self.state.camera.clone(),
                last_revision: self.state.camera.revision,
                tracker: contact_gestures::ScaleQuickPinch::new(time_ns),
            });
        }
        self.begin_view_gesture();
    }

    pub fn update_indirect_pinch(
        &mut self, from: [f32; 2], to: [f32; 2], scale_step: f32, cumulative_scale: f32, rotation: f32, time_ns: u64,
    ) -> Result<UiChange, String> {
        if self.navigation.indirect_pinch.as_ref().is_some_and(|p| !self.indirect_pinch_unchanged(p)) {
            self.navigation.indirect_pinch = None;
        }
        let change = self.multi_touch_gesture(from, to, scale_step, rotation)?;
        if !self.indirect_pinch_eligible() {
            self.navigation.indirect_pinch = None;
        } else if let Some(pinch) = self.navigation.indirect_pinch.as_mut() {
            pinch.tracker.update(cumulative_scale, [to[0] - from[0], to[1] - from[1]], rotation, time_ns);
            pinch.last_revision = self.state.camera.revision;
        }
        Ok(change)
    }

    pub fn finish_indirect_pinch(&mut self, time_ns: u64, start_ns: u64, cancelled: bool) -> Option<UiChange> {
        let pinch = self.navigation.indirect_pinch.take()?;
        if cancelled || !self.indirect_pinch_eligible() || !self.indirect_pinch_unchanged(&pinch) { return None; }
        let outward = pinch.tracker.finish(time_ns, cancelled, self.interaction.touch_policy.slop)?;
        self.quick_pinch_from(pinch.before, outward, start_ns)
    }

    pub fn animating_view(&self) -> bool {
        self.navigation.pinch.is_some()
    }

    pub(super) fn advance_pinch(&mut self, now_ns: u64) -> u32 {
        let Some(pinch) = &self.navigation.pinch else { return 0; };
        let elapsed = now_ns.saturating_sub(pinch.start_ns);
        let camera = &mut self.state.camera;
        if self.state.reduced_motion || elapsed >= pinch.duration_ns {
            camera.zoom = pinch.to.zoom;
            camera.rotation = pinch.to.rotation;
            camera.flipped = pinch.to.flipped;
            camera.translation = pinch.to.translation;
            camera.revision += 1;
            self.sync_camera();
        } else {
            if elapsed == 0 { return 0; }
            pinch.sample(camera, elapsed);
            self.apply_camera();
        }
        regions::CAMERA
    }
    pub(super) fn navigate_command(&mut self, command: CommandId) -> Result<(), String> {
        use CommandId as C;
        let position = ViewPosition::capture(&self.state.camera);
        if command == C::SaveView { self.navigation.saved = Some(position); return Ok(()); }
        let restored = match command { C::PreviousView => self.navigation.previous, C::RestoreView => self.navigation.saved, _ => None };
        self.remember_view();
        let size = self.engine.document().composition().size;
        let selection = self.engine.document().working.selection.as_ref().map(|selection| {
            if selection.inverted { layer_core::Rect::from_extent(size) } else { selection.bounds() }
        }).filter(|bounds| !bounds.is_empty());
        let fit = self.canvas_fit();
        let mut camera = self.state.camera.clone();
        let mut anchor = camera.view_center();
        if let Some(position) = restored { position.restore(&mut camera); }
        else {
            match command {
                C::ResetView => { camera.rotation = 0.; camera.flipped = [false; 2]; camera.fit_document(size, fit); }
                C::FitCanvas => camera.fit_document(size, fit),
                C::FitWidth => camera.fit_document(size, Fit::Width),
                C::FillView => camera.fit_document(size, Fit::Fill),
                C::ZoomSelection => if let Some(bounds) = selection {
                    camera.fit_bounds(size, [bounds.min.x, bounds.min.y, bounds.max.x - bounds.min.x, bounds.max.y - bounds.min.y], fit);
                },
                C::ActualPixels => camera.zoom_to(1.)?,
                C::ResetRotation => camera.rotate_to(0.)?,
                C::FlipHorizontal | C::FlipVertical => camera.flip(command == C::FlipHorizontal),
                C::ZoomIn | C::ZoomOut | C::RotateLeft | C::RotateRight => {
                    let step: f32 = if self.state.settings.keymap.as_ref().is_some_and(|p| p.id == "krita") { 15. } else { 5. };
                    let scale = match command { C::ZoomIn => 2_f32.sqrt(), C::ZoomOut => 0.5_f32.sqrt(), _ => 1. };
                    let rotation = match command { C::RotateLeft => -step.to_radians(), C::RotateRight => step.to_radians(), _ => 0. };
                    if scale != 1. { anchor = camera.canvas_anchor(size, anchor); }
                    camera.transform(anchor, anchor, scale, rotation)?;
                }
                _ => {}
            }
        }
        self.show_camera(camera, anchor);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_pinch_keeps_a_centered_drawing_still_during_zoom_and_rotation() {
        let document = [2000, 1000];
        let mut fit = Camera::new(document, [1600, 1200]);
        fit.work_area = [60., 40., 1200., 1000.];
        fit.flipped = [true, false];
        fit.fit(document);
        let center = fit.view_center();
        for angle in [0., 0.6] {
            let mut enlarged = fit.clone();
            enlarged.gesture(center, center, 5., angle).unwrap();
            for (from, to, restoring) in [(&fit, &enlarged, true), (&enlarged, &fit, false)] {
                let animation = PinchAnimation::new(0, from, to.clone(), restoring, document, Fit::WorkArea);
                let mut camera = from.clone();
                for frame in 1..36 {
                    animation.sample(&mut camera, animation.duration_ns * frame / 36);
                    let point = camera.surface_to_document64(center.map(f64::from));
                    assert!((point[0] - 1000.).abs() < 0.001 && (point[1] - 500.).abs() < 0.001, "{point:?}");
                }
            }
        }
    }

    #[test]
    fn quick_pinch_never_reverses_an_off_center_pan_with_or_without_zoom() {
        let side = (1000. * crate::WORK_AREA_FIT_FRACTION).round() as u32;
        let fit = Camera::new([side, side], [1000, 1000]);
        let detail = layer_core::Point { x: side as f32 * 0.5 + 250., y: side as f32 * 0.5 };
        for zoom in [1., 1. + f32::EPSILON, 8.] {
            let mut saved = fit.clone();
            saved.gesture([750., 500.], [500., 500.], zoom, 0.).unwrap();
            for (from, to, restoring) in [(&saved, &fit, false), (&fit, &saved, true)] {
                let animation = PinchAnimation::new(0, from, to.clone(), restoring, [side, side], Fit::WorkArea);
                let mut camera = from.clone();
                let mut last = layer_core::Affine(camera.document_to_surface()).map(detail).x;
                for frame in 1..=48 {
                    animation.sample(&mut camera, animation.duration_ns * frame / 48);
                    let point = layer_core::Affine(camera.document_to_surface()).map(detail);
                    assert!((point.y - 500.).abs() < 0.001);
                    assert!(if restoring { point.x <= last + 0.001 } else { point.x >= last - 0.001 });
                    last = point.x;
                }
                assert!((last - if restoring { 500. } else { 750. }).abs() < 0.001);
            }
        }
    }

    #[test]
    fn quick_pinch_matches_settling_time_for_the_largest_motion_in_either_direction() {
        let document = [1000, 500];
        let mut from = Camera::new(document, [2000, 1000]);
        let center = from.view_center();
        from.rotate_to(170_f32.to_radians()).unwrap();
        let duration = |zoom: f32, degrees: f32, dx: f32, dy: f32| {
            let mut to = from.clone();
            to.gesture(center, [center[0] + dx, center[1] + dy], zoom, degrees.to_radians()).unwrap();
            let forward = PinchAnimation::new(0, &from, to.clone(), false, document, Fit::WorkArea);
            let reverse = PinchAnimation::new(0, &to, from.clone(), true, document, Fit::WorkArea);
            (forward.duration_ns / 1_000_000, reverse.duration_ns / 1_000_000)
        };
        assert_eq!(duration(1., 0., 1., 0.), (100, 100));
        assert_eq!(duration(1., 5., 0., 0.), (100, 100));
        assert_eq!(duration(1., 0., 200., 0.), (143, 162));
        assert_eq!(duration(1.25, 5., 200., 100.), (134, 162));
        assert_eq!(duration(1., 15., 0., 0.), (203, 250));
        assert_eq!(duration(1.5, 15., 200., 100.), (203, 250));
        assert_eq!(duration(2., 0., 0., 0.), (300, 339));
        assert_eq!(duration(2., 15., 200., 100.), (279, 339));
        assert_eq!(duration(1., 30., 0., 0.), (324, 400));
        assert_eq!(duration(1., 0., 0., 334.), (353, 400));
        assert_eq!(duration(2.5, 0., 0., 0.), (353, 400));
    }
}
