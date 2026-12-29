//! One camera/gesture implementation for native and browser event collectors.
//! Canvas coordinates are physical viewport pixels, independent of dock units.

use layer_engine::{PenPhase, ViewTransform};
use layer_render::ViewState;
use serde::{Deserialize, Serialize};

pub const MIN_ZOOM: f32 = 0.01;
pub(crate) const ZOOM_RANGE: std::ops::RangeInclusive<f32> = MIN_ZOOM..=4_194_304.0;
const LEAST_MAX_ZOOM: f32 = 16.0;
const PIXELS_ACROSS_AT_MAX_ZOOM: u32 = 16;
pub const WORK_AREA_FIT_FRACTION: f32 = 0.95;
const ZOOM_OVERTRAVEL: f32 = 1024.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit { #[default] WorkArea, Screen, Width, Fill }

#[derive(Clone, Copy)]
pub(crate) struct ViewBounds {
    pub document: [u32; 2],
    pub margin: f32,
    pub max_zoom: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub revision: u64,
    pub viewport: [u32; 2],
    pub zoom: f32,
    pub rotation: f32,
    pub zoom_locked: bool,
    pub rotation_locked: bool,
    /// Document-axis reflections; affect presentation and input, never pixels.
    pub flipped: [bool; 2],
    pub translation: [f32; 2],
    /// Fitting bounds in physical full-window coordinates; updating these does
    /// not itself move the current view.
    pub work_area: [f32; 4],
    #[serde(skip)]
    pub fit: Fit,
}

impl Camera {
    pub fn new(document: [u32; 2], viewport: [u32; 2]) -> Self {
        let mut value = Self {
            revision: 0,
            viewport,
            zoom: 1.0,
            rotation: 0.0,
            zoom_locked: false,
            rotation_locked: false,
            flipped: [false; 2],
            translation: [0.0; 2],
            work_area: [0.0, 0.0, viewport[0] as f32, viewport[1] as f32],
            fit: Fit::WorkArea,
        };
        value.fit(document);
        value
    }

    pub fn fit(&mut self, document: [u32; 2]) {
        self.fit_document(document, self.fit);
    }

    pub(crate) fn fit_document(&mut self, document: [u32; 2], fit: Fit) {
        self.fit_bounds(document, [0., 0., document[0] as f32, document[1] as f32], fit);
    }

    pub(crate) fn fits(&self, document: [u32; 2]) -> bool {
        [Fit::WorkArea, Fit::Screen].into_iter().any(|fit| {
            let mut fitted = self.clone();
            fitted.fit_document(document, fit);
            (fitted.zoom - self.zoom).abs() <= 1e-5 * self.zoom.max(1.0)
                && (fitted.translation[0] - self.translation[0]).abs() <= 0.05
                && (fitted.translation[1] - self.translation[1]).abs() <= 0.05
        })
    }

    pub fn opening(&self, document: [u32; 2], fit: Fit) -> Self {
        let mut camera = Self { rotation: 0.0, flipped: [false; 2], fit, ..self.clone() };
        camera.fit_document(document, fit);
        camera
    }

    fn zoom_limit(&self, [w, h]: [u32; 2]) -> f32 {
        let [_, _, width, height] = self.view_area();
        let across = PIXELS_ACROSS_AT_MAX_ZOOM.min(w).min(h).max(1);
        (width.min(height) / across as f32).min(ZOOM_RANGE.end() / w.max(h).max(1) as f32).max(LEAST_MAX_ZOOM)
    }

    pub fn max_zoom(&self, document: [u32; 2]) -> f32 { self.zoom_limit(document).max(self.zoom) }

    pub(crate) fn view_area(&self) -> [f32; 4] {
        match self.fit {
            Fit::Screen => [0., 0., self.viewport[0] as f32, self.viewport[1] as f32],
            _ => self.work_area,
        }
    }

    fn fit_area(&self, fit: Fit) -> [f32; 4] {
        match fit {
            Fit::Screen => [0., 0., self.viewport[0] as f32, self.viewport[1] as f32],
            Fit::WorkArea => self.work_area,
            Fit::Width | Fit::Fill => self.view_area(),
        }
    }

    pub(crate) fn visible_document_center(&self, document: [u32; 2], fit: Fit) -> [f32; 2] {
        let [x, y, w, h] = self.fit_area(fit).map(f64::from);
        let mut polygon = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
            .map(|point| self.surface_to_document64(point)).to_vec();
        for (axis, size) in document.into_iter().enumerate() {
            polygon = layer_core::clip_convex(&polygon, |p| p[axis]);
            polygon = layer_core::clip_convex(&polygon, |p| f64::from(size) - p[axis]);
        }
        let mut moment = [0.; 2];
        let mut area = 0.;
        for pair in polygon.windows(2).skip(1) {
            let [a, b, c] = [polygon[0], pair[0], pair[1]];
            let weight = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            area += weight;
            for axis in 0..2 { moment[axis] += weight * (a[axis] + b[axis] + c[axis]); }
        }
        if area == 0. { return document.map(|size| size as f32 * 0.5); }
        moment.map(|value| (value / (3. * area)) as f32)
    }

    pub(crate) fn fit_bounds(&mut self, document: [u32; 2], bounds: [f32; 4], fit: Fit) {
        let [left, top, width, height] = self.fit_area(fit);
        let (sin, cos) = self.rotation.sin_cos();
        let [w, h] = [bounds[2].max(1.), bounds[3].max(1.)];
        let x = width / (cos.abs() * w + sin.abs() * h);
        let y = height / (sin.abs() * w + cos.abs() * h);
        self.zoom = match fit {
            Fit::Width => x * WORK_AREA_FIT_FRACTION,
            Fit::Fill => x.max(y),
            Fit::WorkArea => x.min(y) * WORK_AREA_FIT_FRACTION,
            Fit::Screen => x.min(y),
        }.clamp(MIN_ZOOM, self.zoom_limit(document));
        self.place([bounds[0] + bounds[2] * 0.5, bounds[1] + bounds[3] * 0.5],
            [left + width * 0.5, top + height * 0.5]);
    }

    pub fn resize(&mut self, viewport: [u32; 2]) {
        if self.viewport == viewport {
            return;
        }
        if self.work_area == [0.0, 0.0, self.viewport[0] as f32, self.viewport[1] as f32] {
            self.work_area = [0.0, 0.0, viewport[0] as f32, viewport[1] as f32];
        }
        for (axis, size) in viewport.iter().enumerate() {
            self.translation[axis] += (*size as f32 - self.viewport[axis] as f32) * 0.5;
        }
        self.viewport = viewport;
        self.revision += 1;
    }

    pub fn resize_rotated(&mut self, viewport: [u32; 2], delta_quarter_turns: u32) {
        let turns = delta_quarter_turns % 4;
        if turns == 0 {
            self.resize(viewport);
            return;
        }
        if self.work_area == [0.0, 0.0, self.viewport[0] as f32, self.viewport[1] as f32] {
            self.work_area = [0.0, 0.0, viewport[0] as f32, viewport[1] as f32];
        }
        let old_center = [self.viewport[0] as f32 * 0.5, self.viewport[1] as f32 * 0.5];
        let new_center = [viewport[0] as f32 * 0.5, viewport[1] as f32 * 0.5];
        let delta_angle = -(turns as f32) * std::f32::consts::FRAC_PI_2;
        let _ = self.transform(old_center, new_center, 1.0, delta_angle);
        self.viewport = viewport;
    }

    /// Carries the document point at `from` to `to`, with anchored zoom/rotate.
    pub fn gesture(
        &mut self,
        from: [f32; 2],
        to: [f32; 2],
        scale: f32,
        rotation: f32,
    ) -> Result<(), String> {
        if !scale.is_finite() || scale <= 0.0 || !rotation.is_finite() {
            return Err("Invalid camera gesture".into());
        }
        self.transform(from, to, if self.zoom_locked { 1.0 } else { scale },
            if self.rotation_locked { 0.0 } else { rotation })
    }

    pub(crate) fn rotation_gesture(
        &mut self, from: [f32; 2], to: [f32; 2], scale: f32, rotation: f32,
        snapping: bool, snap: &mut layer_core::RotationSnap,
    ) -> Result<(), String> {
        if !snapping || self.rotation_locked {
            self.gesture(from, to, scale, rotation)?;
            snap.reset();
            return Ok(());
        }
        let mut next = *snap;
        let target = next.rotate(self.rotation, rotation).ok_or("Invalid camera gesture")?;
        self.gesture(from, to, scale, target - self.rotation)?;
        self.rotation = target;
        *snap = next;
        Ok(())
    }

    pub(crate) fn transform(
        &mut self,
        from: [f32; 2],
        to: [f32; 2],
        scale: f32,
        rotation: f32,
    ) -> Result<(), String> {
        if !from
            .into_iter()
            .chain(to)
            .chain([scale, rotation])
            .all(f32::is_finite)
            || scale <= 0.0
        {
            return Err("Invalid camera gesture".into());
        }
        let zoom = (self.zoom * scale).clamp(MIN_ZOOM / ZOOM_OVERTRAVEL, *ZOOM_RANGE.end());
        let scale = zoom / self.zoom;
        let (sin, cos) = rotation.sin_cos();
        let dx = self.translation[0] - from[0];
        let dy = self.translation[1] - from[1];
        let translation = [
            to[0] + scale * (cos * dx - sin * dy),
            to[1] + scale * (sin * dx + cos * dy),
        ];
        if !translation.into_iter().all(f32::is_finite) {
            return Err("Camera movement is too large".into());
        }
        self.translation = translation;
        self.zoom = zoom;
        if rotation != 0. {
            self.rotation = (self.rotation + rotation + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
        }
        self.revision += 1;
        Ok(())
    }

    pub(crate) fn bounded(&self, bounds: ViewBounds, anchor: [f32; 2]) -> Self {
        let mut camera = self.clone();
        camera.zoom = self.zoom.clamp(MIN_ZOOM, bounds.max_zoom);
        if camera.zoom != self.zoom {
            let scale = camera.zoom / self.zoom;
            for axis in 0..2 {
                camera.translation[axis] = anchor[axis] + scale * (self.translation[axis] - anchor[axis]);
            }
        }
        let shift = camera.shift_into_view(bounds);
        for axis in 0..2 { camera.translation[axis] += shift[axis]; }
        camera
    }

    fn shift_into_view(&self, bounds: ViewBounds) -> [f32; 2] {
        let [x, y, width, height] = self.work_area;
        let inset = [width, height].map(|size| bounds.margin.min(size * 0.5));
        let low = [x + inset[0], y + inset[1]].map(f32::round);
        let high = [(x + width - inset[0]).round().max(low[0]), (y + height - inset[1]).round().max(low[1])];
        let area = [low, high].map(|corner| corner.map(f64::from));
        let canvas = [[0.; 2], bounds.document.map(f64::from)];
        let area_corners = corners(area);
        let canvas_corners = corners(canvas).map(|point| self.document_to_surface64(point));
        if overlaps(canvas_corners, area)
            && overlaps(area_corners.map(|point| self.surface_to_document64(point)), canvas)
        {
            return [0.; 2];
        }
        let from_canvas = canvas_corners.map(|point| (point, nearest(area, point)));
        let from_area = area_corners.map(|point| {
            (self.document_to_surface64(nearest(canvas, self.surface_to_document64(point))), point)
        });
        from_canvas
            .into_iter()
            .chain(from_area)
            .map(|(from, to)| [to[0] - from[0], to[1] - from[1]])
            .min_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])))
            .unwrap_or_default()
            .map(|value| value as f32)
    }

    pub(crate) fn canvas_anchor(&self, document: [u32; 2], point: [f32; 2]) -> [f32; 2] {
        let position = self.surface_to_document64(point.map(f64::from));
        let on_canvas = nearest([[0.; 2], document.map(f64::from)], position);
        if on_canvas == position { return point; }
        self.document_to_surface64(on_canvas).map(|value| value as f32)
    }

    pub fn document_to_surface(&self) -> [f32; 6] {
        let (sin, cos) = self.rotation.sin_cos();
        let x = if self.flipped[0] {
            -self.zoom
        } else {
            self.zoom
        };
        let y = if self.flipped[1] {
            -self.zoom
        } else {
            self.zoom
        };
        [
            cos * x,
            sin * x,
            -sin * y,
            cos * y,
            self.translation[0],
            self.translation[1],
        ]
    }

    pub(crate) fn document_to_surface64(&self, point: [f64; 2]) -> [f64; 2] {
        layer_core::Affine64(self.document_to_surface().map(f64::from)).map(point)
    }

    pub fn surface_to_document64(&self, [u, v]: [f64; 2]) -> [f64; 2] {
        let (sin, cos) = f64::from(self.rotation).sin_cos();
        let zoom = f64::from(self.zoom);
        let scale = self.flipped.map(|flipped| if flipped { -zoom } else { zoom });
        let [x, y] = [u - f64::from(self.translation[0]), v - f64::from(self.translation[1])];
        [(cos * x + sin * y) / scale[0], (cos * y - sin * x) / scale[1]]
    }

    pub fn input_transform(&self) -> ViewTransform {
        let [a, b, c, d, x, y] = self.document_to_surface();
        let determinant = a * d - b * c;
        let [a, b, c, d] = [
            d / determinant,
            -b / determinant,
            -c / determinant,
            a / determinant,
        ];
        ViewTransform {
            revision: self.revision,
            surface_to_document: [a, b, c, d, -a * x - c * y, -b * x - d * y],
        }
    }

    pub fn view_center(&self) -> [f32; 2] {
        let [x, y, width, height] = self.view_area();
        [x + width * 0.5, y + height * 0.5]
    }

    pub fn center_on(&mut self, point: [f32; 2]) {
        self.place(point, self.view_center());
    }

    pub(crate) fn place(&mut self, point: [f32; 2], [x, y]: [f32; 2]) {
        let [a, b, c, d, _, _] = self.document_to_surface();
        self.translation = [
            x - a * point[0] - c * point[1],
            y - b * point[0] - d * point[1],
        ];
        self.revision += 1;
    }

    /// Keep the image still on screen when the document's origin moves to
    /// `origin` in its old coordinates, as a canvas crop or growth does.
    pub fn follow_document_origin(&mut self, origin: [f32; 2]) {
        let [a, b, c, d, _, _] = self.document_to_surface();
        self.translation[0] += a * origin[0] + c * origin[1];
        self.translation[1] += b * origin[0] + d * origin[1];
        self.revision += 1;
    }

    pub fn zoom_to(&mut self, zoom: f32) -> Result<(), String> {
        if !zoom.is_finite() {
            return Err("Invalid zoom".into());
        }
        let [x, y] = self.view_center();
        let center = self.input_transform().map(layer_core::Point { x, y });
        self.zoom = zoom.clamp(MIN_ZOOM, *ZOOM_RANGE.end());
        let quarters = self.rotation / std::f32::consts::FRAC_PI_2;
        let aligned = (quarters - quarters.round()).abs() < 1e-4;
        if aligned {
            self.rotation = quarters.round() * std::f32::consts::FRAC_PI_2;
        }
        self.center_on([center.x, center.y]);
        if aligned {
            self.translation = self.translation.map(f32::round);
        }
        Ok(())
    }

    pub fn flip(&mut self, horizontal: bool) {
        let [x, y] = self.view_center();
        let center = self.input_transform().map(layer_core::Point { x, y });
        self.flipped[usize::from(!horizontal)] ^= true;
        self.center_on([center.x, center.y]);
    }

    pub fn rotate_to(&mut self, rotation: f32) -> Result<(), String> {
        if !rotation.is_finite() {
            return Err("Invalid rotation".into());
        }
        let rotation = Self::wrapped_angle(rotation);
        let center = self.view_center();
        self.transform(center, center, 1.0, Self::wrapped_angle(rotation - self.rotation))?;
        self.rotation = rotation;
        Ok(())
    }

    pub(crate) fn wrapped_angle(rotation: f32) -> f32 {
        use std::f32::consts::{PI, TAU};
        if rotation.abs() <= PI { return rotation; }
        let turn = rotation.rem_euclid(TAU);
        if turn > PI { turn - TAU } else { turn }
    }

    pub fn view(&self) -> ViewState {
        ViewState {
            width_px: self.viewport[0],
            height_px: self.viewport[1],
            document_to_surface: self.document_to_surface(),
        }
    }
}

fn corners([[left, top], [right, bottom]]: [[f64; 2]; 2]) -> [[f64; 2]; 4] {
    [[left, top], [right, top], [right, bottom], [left, bottom]]
}

fn overlaps(points: [[f64; 2]; 4], [low, high]: [[f64; 2]; 2]) -> bool {
    (0..2).all(|axis| points.iter().any(|p| p[axis] >= low[axis]) && points.iter().any(|p| p[axis] <= high[axis]))
}

fn nearest([low, high]: [[f64; 2]; 2], point: [f64; 2]) -> [f64; 2] {
    [0, 1].map(|axis| point[axis].clamp(low[axis], high[axis]))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Navigation { #[default] Available, Active, Blocked }

pub struct TouchGesture {
    pub(crate) contacts: contact_gestures::Contacts,
    rotation: layer_core::RotationSnap,
    navigation: Navigation,
    latched_policy: Option<contact_gestures::Policy>,
    pub(crate) navigation_only: bool,
}
impl Default for TouchGesture {
    fn default() -> Self {
        Self {
            contacts: contact_gestures::Contacts::with_single_hold(contact_gestures::SingleHold::Settling),
            rotation: layer_core::RotationSnap::default(),
            navigation: Navigation::default(),
            latched_policy: None,
            navigation_only: false,
        }
    }
}
impl TouchGesture {
    pub fn is_active(&self) -> bool { self.navigation == Navigation::Active && self.contacts.active() }
    pub fn clear(&mut self) {
        self.contacts.clear();
        self.navigation = Navigation::Available;
        self.latched_policy = None;
        self.navigation_only = false;
        self.reset_rotation();
    }
    pub(crate) fn cancel_navigation(&mut self) {
        self.contacts.cancel();
        self.navigation = Navigation::Blocked;
        self.latched_policy = None;
        self.navigation_only = false;
        self.reset_rotation();
    }
    pub(crate) fn reset_rotation(&mut self) { self.rotation.reset(); }
    pub(crate) fn sample(&mut self, id: u64, phase: crate::ContactPhase, position: [f32;2], time_ns: u64, policy: crate::TouchPolicy, eligible: bool) -> Option<contact_gestures::Intent> {
        if !self.contacts.active() {
            self.navigation = Navigation::Available;
            self.latched_policy = Some(policy.into());
        }
        let active_policy = self.latched_policy.unwrap_or_else(|| policy.into());
        if phase != crate::ContactPhase::Move { self.reset_rotation(); }
        let intent = self.contacts.contact(id, phase.into(), Some(position), time_ns, active_policy, eligible);
        if !self.contacts.active() {
            self.navigation = Navigation::Available;
            self.latched_policy = None;
        }
        intent
    }
    pub(crate) fn apply(&mut self, camera: &mut Camera, single_pan: bool, settings: &crate::Settings) -> Option<[f32; 2]> {
        if !self.contacts.active() || self.navigation == Navigation::Blocked { return None; }
        self.navigation = Navigation::Active;
        let motion = self.contacts.transform()?;
        if self.contacts.repeat_fingers() == 1 {
            let allowed = single_pan || self.contacts.decided() == Some(contact_gestures::Intent::Transform);
            return (allowed && camera.gesture(motion.from, motion.to, 1., 0.).is_ok()).then_some(motion.to);
        }
        camera.rotation_gesture(motion.from, motion.to, motion.scale,
            if settings.rotate_with_two_fingers { motion.rotation } else { 0. },
            settings.rotate_with_two_fingers && settings.snap_rotation, &mut self.rotation).is_ok().then_some(motion.to)
    }
    pub fn update(&mut self, camera: &mut Camera, id: u64, phase: PenPhase, point: [f32; 2], single_pan: bool, settings: &crate::Settings) -> bool {
        let phase = match phase {
            PenPhase::Down => crate::ContactPhase::Down, PenPhase::Move => crate::ContactPhase::Move,
            PenPhase::Up => crate::ContactPhase::Up, PenPhase::Cancel => crate::ContactPhase::Cancel,
            PenPhase::Hover => return false,
        };
        self.sample(id, phase, point, 0, crate::TouchPolicy { slop: f32::EPSILON, ..Default::default() }, true);
        self.apply(camera, single_pan, settings).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::Point;
    fn near(a: Point, b: Point) {
        assert!(
            (a.x - b.x).abs() < 0.001 && (a.y - b.y).abs() < 0.001,
            "{a:?} != {b:?}"
        );
    }
    #[test]
    fn nonfinite_gesture_preserves_a_navigated_camera() {
        let mut camera = Camera::new([2048, 1536], [1000, 800]);
        camera
            .gesture([125.0, 220.0], [200.0, 350.0], 1.7, 0.6)
            .unwrap();
        let before = camera.clone();
        assert!(camera.gesture([0.0; 2], [f32::NAN, 0.0], 1.0, 0.0).is_err());
        assert_eq!(camera, before);
    }
    #[test]
    fn reflected_views_preserve_center_and_input_roundtrip() {
        let mut camera = Camera::new([2048, 1536], [1200, 900]);
        camera.work_area = [220.0, 48.0, 650.0, 810.0];
        camera
            .gesture([300.0, 200.0], [280.0, 170.0], 2.0, 0.6)
            .unwrap();
        let [x, y] = camera.view_center();
        let center = camera.input_transform().map(Point { x, y });
        for horizontal in [true, false, true, false] {
            camera.flip(horizontal);
            near(center, camera.input_transform().map(Point { x, y }));
            let forward = ViewTransform {
                revision: 0,
                surface_to_document: camera.document_to_surface(),
            };
            for point in [
                Point { x: 0.0, y: 0.0 },
                Point {
                    x: 1372.0,
                    y: 561.0,
                },
            ] {
                near(point, camera.input_transform().map(forward.map(point)));
            }
            let anchor = camera.input_transform().map(Point { x: 125.0, y: 220.0 });
            let mut moved = camera.clone();
            moved
                .gesture([125.0, 220.0], [200.0, 350.0], 1.7, 0.6)
                .unwrap();
            near(
                anchor,
                moved.input_transform().map(Point { x: 200.0, y: 350.0 }),
            );
        }
        assert_eq!(camera.flipped, [false; 2]);
        camera.flip(true);
        camera.fit([2048, 1536]);
        assert_eq!(camera.flipped, [true, false]);
        near(
            Point {
                x: 1024.0,
                y: 768.0,
            },
            camera.input_transform().map(Point { x, y }),
        );
    }
    #[test]
    fn zoom_to_keeps_the_centre_and_lands_on_whole_pixels_at_quarter_turns() {
        for quarter in 0..4 {
            let mut camera = Camera::new([3001, 1999], [1001, 777]);
            camera.work_area = [13.0, 7.0, 901.0, 655.0];
            let [x, y] = camera.view_center();
            camera
                .gesture([x, y], [x + 0.37, y - 0.61], 1.3, quarter as f32 * std::f32::consts::FRAC_PI_2)
                .unwrap();
            if quarter == 3 {
                camera.flip(true);
            }
            let before = camera.input_transform().map(Point { x, y });
            camera.zoom_to(1.0).unwrap();
            assert_eq!(camera.zoom, 1.0);
            assert!(camera.translation.iter().all(|v| v.fract() == 0.0), "{quarter}: {:?}", camera.translation);
            let after = camera.input_transform().map(Point { x, y });
            assert!((before.x - after.x).hypot(before.y - after.y) <= 0.71, "{quarter}: the centre stays put");
            let m = camera.document_to_surface();
            for [px, py] in [[0.5, 0.5], [17.5, 1234.5], [3000.5, 1998.5]] {
                for surface in [m[0] * px + m[2] * py + m[4], m[1] * px + m[3] * py + m[5]] {
                    let offset = surface - 0.5;
                    assert!((offset - offset.round()).abs() < 1e-3, "{quarter}: pixel centre at {surface}");
                }
            }
            camera.zoom_to(2.0).unwrap();
            assert_eq!(camera.zoom, 2.0);
            assert!(camera.translation.iter().all(|v| v.fract() == 0.0));
        }
        let mut camera = Camera::new([3001, 1999], [1001, 777]);
        camera.gesture([500.0, 380.0], [500.0, 380.0], 1.0, 0.3).unwrap();
        let [x, y] = camera.view_center();
        let before = camera.input_transform().map(Point { x, y });
        camera.zoom_to(1.0).unwrap();
        near(before, camera.input_transform().map(Point { x, y }));
        assert!((camera.rotation - 0.3).abs() < 1e-6, "free rotations are kept");
        camera.zoom_to(0.0).unwrap();
        assert_eq!(camera.zoom, MIN_ZOOM);
        let before = camera.clone();
        assert!(camera.zoom_to(f32::NAN).is_err());
        assert_eq!(camera, before);
    }
    #[test]
    fn the_largest_zoom_fills_the_view_with_sixteen_canvas_pixels_on_any_screen() {
        for (document, viewport, expected) in [
            ([2000, 3000], [2560, 1440], 90.),
            ([64, 64], [2560, 1440], 90.),
            ([8, 200], [2560, 1440], 180.),
            ([2000, 3000], [1170, 2532], 73.125),
            ([2000, 3000], [200, 180], 16.),
            ([65_536, 100], [2560, 1440], 64.),
        ] {
            let mut camera = Camera::new(document, viewport);
            assert_eq!(camera.max_zoom(document), expected, "{document:?} in {viewport:?}");
            for fit in [Fit::WorkArea, Fit::Screen, Fit::Width, Fit::Fill] {
                camera.fit_document(document, fit);
                assert!(camera.zoom <= expected, "{fit:?} {document:?} in {viewport:?}");
            }
        }
    }
    #[test]
    fn touch_snapping_preserves_the_midpoint_and_rebases_when_fingers_change() {
        let mut camera = Camera::new([1000, 1000], [1000, 1000]);
        let mut touch = TouchGesture::default();
        let settings = crate::Settings::default();
        let at = |degrees: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            [300. + 200. * cos, 300. + 200. * sin]
        };
        touch.update(&mut camera, 1, PenPhase::Down, [300., 300.], false, &settings);
        touch.update(&mut camera, 2, PenPhase::Down, at(0.), false, &settings);
        let anchor = camera.input_transform().map(Point { x: 400., y: 300. });
        touch.update(&mut camera, 2, PenPhase::Move, at(2.), false, &settings);
        assert_eq!(camera.rotation, 0.);
        let end = at(2.);
        near(anchor, camera.input_transform().map(Point { x: (300. + end[0]) * 0.5, y: (300. + end[1]) * 0.5 }));
        let before = camera.clone();
        touch.update(&mut camera, 3, PenPhase::Down, [500., 500.], false, &settings);
        touch.update(&mut camera, 3, PenPhase::Cancel, [f32::NAN; 2], false, &settings);
        assert_eq!(camera, before);
        touch.update(&mut camera, 2, PenPhase::Move, at(4.), false, &settings);
        assert_eq!(camera.rotation, 0.);
        touch.update(&mut camera, 2, PenPhase::Move, at(6.), false, &settings);
        assert!(camera.rotation > 0.);
        let before = camera.clone();
        touch.update(&mut camera, 2, PenPhase::Up, at(6.), false, &settings);
        assert_eq!(camera, before);
        let after_lift = camera.clone();
        touch.update(&mut camera, 1, PenPhase::Move, [302., 300.], false, &settings);
        assert!((camera.translation[0] - after_lift.translation[0] - 2.).abs() < 0.01);
        assert_eq!(camera.rotation, after_lift.rotation);
        let before = camera.clone();
        touch.update(&mut camera, 4, PenPhase::Down, [500., 300.], false, &settings);
        assert_eq!(camera, before);
        touch.update(&mut camera, 1, PenPhase::Up, [302., 300.], false, &settings);
        touch.update(&mut camera, 4, PenPhase::Up, [500., 300.], false, &settings);
    }

    #[test]
    fn zero_rotation_preserves_exact_angles_after_snapping_and_while_locked() {
        for angle in [0.2, -0.2, 0.4, std::f32::consts::FRAC_PI_2] {
            let mut camera = Camera::new([1000, 1000], [1000, 1000]);
            let mut snap = layer_core::RotationSnap::default();
            camera.rotation_gesture([400., 350.], [400., 350.], 1., angle, true, &mut snap).unwrap();
            let rotation = camera.rotation;
            camera.gesture([400., 350.], [420., 380.], 1.1, 0.).unwrap();
            assert_eq!(camera.rotation, rotation);
            camera.rotation_locked = true;
            camera.gesture([420., 380.], [430., 390.], 1.1, 0.5).unwrap();
            assert_eq!(camera.rotation, rotation);
        }
    }

    #[test]
    fn rejected_snapped_gestures_do_not_consume_rotation() {
        let mut camera = Camera::new([1000, 1000], [1000, 1000]);
        let mut snap = layer_core::RotationSnap::default();
        let at = [400., 350.];
        camera.rotation_gesture(at, at, 1., 2_f32.to_radians(), true, &mut snap).unwrap();
        let before = camera.clone();
        assert!(camera.rotation_gesture(at, at, 0., 2_f32.to_radians(), true, &mut snap).is_err());
        assert_eq!(camera, before);
        camera.rotation_gesture(at, at, 1., 0.25_f32.to_radians(), true, &mut snap).unwrap();
        assert_eq!(camera.rotation, 0.);
    }

    #[test]
    fn two_fingers_rotate_zoom_and_pan_without_lifecycle_jumps() {
        let mut camera = Camera::new([1000, 1000], [1000, 1000]);
        let mut touch = TouchGesture::default();
        let settings = crate::Settings::default();
        let before = camera.clone();
        assert!(!touch.update(&mut camera, 1, PenPhase::Down, [100.0, 100.0], false, &settings));
        assert!(!touch.update(&mut camera, 1, PenPhase::Move, [200.0, 100.0], false, &settings));
        assert_eq!(camera, before);
        touch.update(&mut camera, 2, PenPhase::Down, [300.0, 100.0], false, &settings);
        let anchor = camera.input_transform().map(Point { x: 250.0, y: 100.0 });
        assert!(touch.update(&mut camera, 2, PenPhase::Move, [200.0, 300.0], false, &settings));
        assert!((camera.zoom - before.zoom * 2.0).abs() < 0.001);
        assert!((camera.rotation - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        near(
            anchor,
            camera.input_transform().map(Point { x: 200.0, y: 200.0 }),
        );
        let before = camera.clone();
        touch.update(&mut camera, 3, PenPhase::Down, [400.0, 300.0], false, &settings);
        touch.update(&mut camera, 2, PenPhase::Up, [200.0, 300.0], false, &settings);
        assert_eq!(camera, before);
        let anchor3 = camera.input_transform().map(Point { x: 300.0, y: 200.0 });
        assert!(touch.update(&mut camera, 3, PenPhase::Move, [440.0, 300.0], false, &settings));
        near(anchor3, camera.input_transform().map(Point { x: 320.0, y: 200.0 }));
        let before4 = camera.clone();
        touch.update(&mut camera, 4, PenPhase::Down, [350.0, 450.0], false, &settings);
        assert_eq!(camera, before4);
        assert!(!touch.update(&mut camera, 4, PenPhase::Move, [390.0, 450.0], false, &settings));
        assert_eq!(camera, before4);
        touch.update(&mut camera, 1, PenPhase::Up, [200.0, 100.0], false, &settings);
        assert_eq!(camera, before4);
        let handoff_anchor = camera.input_transform().map(Point { x: 415.0, y: 375.0 });
        assert!(touch.update(&mut camera, 4, PenPhase::Move, [430.0, 450.0], false, &settings));
        near(handoff_anchor, camera.input_transform().map(Point { x: 435.0, y: 375.0 }));
        let before_lift = camera.clone();
        touch.update(&mut camera, 4, PenPhase::Up, [430.0, 450.0], false, &settings);
        assert_eq!(camera, before_lift);
        let surviving_anchor = camera.input_transform().map(Point { x: 440.0, y: 300.0 });
        assert!(touch.update(&mut camera, 3, PenPhase::Move, [441.0, 300.0], false, &settings));
        near(surviving_anchor, camera.input_transform().map(Point { x: 441.0, y: 300.0 }));
        let mut no_rot = settings.clone();
        no_rot.rotate_with_two_fingers = false;
        let rot_before = camera.rotation;
        touch.update(&mut camera, 5, PenPhase::Down, [241.0, 300.0], false, &no_rot);
        assert!(touch.update(&mut camera, 5, PenPhase::Move, [241.0, 380.0], false, &no_rot));
        assert_eq!(camera.rotation, rot_before);
        touch.clear();
        assert!(!touch.update(&mut camera, 3, PenPhase::Move, [300.0, 300.0], false, &settings));
    }

    #[test]
    fn resize_rotated_keeps_artwork_fixed_on_glass_through_all_turns_flips_and_rotation_lock() {
        let map_doc_to_surface = |cam: &Camera, p: Point| {
            let m = cam.document_to_surface();
            Point {
                x: m[0] * p.x + m[2] * p.y + m[4],
                y: m[1] * p.x + m[3] * p.y + m[5],
            }
        };
        let (w0, h0) = (390u32, 844u32);
        let initial_vp = [w0, h0];
        let center0 = Point { x: w0 as f32 * 0.5, y: h0 as f32 * 0.5 };
        let top_edge0 = Point { x: w0 as f32 * 0.5, y: 100.0 };

        for flipped in [[false, false], [true, false], [false, true], [true, true]] {
            for rotation_locked in [false, true] {
                let mut base = Camera::new([2048, 1536], initial_vp);
                base.gesture([180.0, 320.0], [235.0, 410.0], 1.65, 0.42).unwrap();
                base.flipped = flipped;
                base.rotation_locked = rotation_locked;

                let center_doc = base.input_transform().map(center0);
                let top_doc = base.input_transform().map(top_edge0);

                let cases = [
                    (1u32, [h0, w0], Point { x: h0 as f32 * 0.5, y: w0 as f32 * 0.5 }, Point { x: 100.0, y: w0 as f32 * 0.5 }),
                    (2u32, [w0, h0], Point { x: w0 as f32 * 0.5, y: h0 as f32 * 0.5 }, Point { x: w0 as f32 * 0.5, y: h0 as f32 - 100.0 }),
                    (3u32, [h0, w0], Point { x: h0 as f32 * 0.5, y: w0 as f32 * 0.5 }, Point { x: h0 as f32 - 100.0, y: w0 as f32 * 0.5 }),
                ];
                for (turns, next_vp, expected_center, expected_top) in cases {
                    let mut cam = base.clone();
                    cam.resize_rotated(next_vp, turns);
                    assert_eq!(cam.viewport, next_vp);
                    assert_eq!(cam.work_area, [0.0, 0.0, next_vp[0] as f32, next_vp[1] as f32]);
                    assert!((cam.zoom - base.zoom).abs() < 1e-6);
                    assert_eq!(cam.flipped, flipped);
                    near(map_doc_to_surface(&cam, center_doc), expected_center);
                    near(map_doc_to_surface(&cam, top_doc), expected_top);

                    let return_turns = (4 - turns) % 4;
                    cam.resize_rotated(initial_vp, return_turns);
                    assert_eq!(cam.viewport, initial_vp);
                    assert!((cam.zoom - base.zoom).abs() < 1e-3);
                    assert!((cam.translation[0] - base.translation[0]).abs() < 1e-3);
                    assert!((cam.translation[1] - base.translation[1]).abs() < 1e-3);
                    let angle_diff = Camera::wrapped_angle(cam.rotation - base.rotation).abs();
                    assert!(angle_diff < 1e-3, "rotation diff {angle_diff}");
                }
            }
        }

        let mut plain = Camera::new([2048, 1536], initial_vp);
        plain.gesture([180.0, 320.0], [235.0, 410.0], 1.4, 0.3).unwrap();
        let mut rotated_zero = plain.clone();
        plain.resize([500, 700]);
        rotated_zero.resize_rotated([500, 700], 0);
        assert_eq!(plain, rotated_zero);
        let mut rotated_four = plain.clone();
        plain.resize([600, 800]);
        rotated_four.resize_rotated([600, 800], 4);
        assert_eq!(plain, rotated_four);
    }

    #[test]
    fn camera_deserializes_without_fit_and_view_center_follows_fit() {
        let legacy = serde_json::json!({
            "revision": 3,
            "viewport": [440, 956],
            "zoom": 1.0,
            "rotation": 0.0,
            "zoom_locked": false,
            "rotation_locked": false,
            "flipped": [false, false],
            "translation": [0.0, 0.0],
            "work_area": [0.0, 118.0, 420.0, 804.0]
        });
        let mut camera: Camera = serde_json::from_value(legacy).unwrap();
        assert_eq!(camera.fit, Fit::WorkArea);
        assert_eq!(camera.view_center(), [210.0, 520.0]);
        camera.fit = Fit::Screen;
        assert_eq!(camera.view_center(), [220.0, 478.0]);
        let serialized = serde_json::to_value(&camera).unwrap();
        assert!(serialized.get("fit").is_none(), "Camera JSON must not serialize fit: {serialized}");
        let roundtrip: Camera = serde_json::from_value(serialized).unwrap();
        assert_eq!(roundtrip.fit, Fit::WorkArea);
        let opened = camera.opening([1000, 1000], Fit::Screen);
        assert_eq!(opened.fit, Fit::Screen);
        assert_eq!(opened.view_center(), [220.0, 478.0]);
    }
}
