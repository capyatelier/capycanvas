use super::*;
use layer_core::authored::{Affine64, EffectApplication, SceneView};
use layer_core::{EffectParameterKind, EffectValue, Point};
use layer_render::CursorSegment;

const SIGHT_HALF_SIZE: f32 = 7.0;
const COINCIDENT_EPSILON: f64 = 1e-2;
const GRADIENT_LINEAR: u32 = 0;
const GRADIENT_RADIAL: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterHandleKind {
    Center,
    GradientStart,
    GradientEnd,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EffectSpatialFrame {
    pub extent: [f64; 2],
    pub to_document: Affine64,
    pub from_document: Affine64,
}

impl EffectSpatialFrame {
    pub(crate) fn from_scene(scene: SceneView<'_>, application: &EffectApplication) -> Option<Self> {
        let offset = scene.evaluation_offset64();
        let (mapping, extent) = application.spatial.as_ref().map_or(
            ([1., 0., 0., 1., 0., 0.], scene.composition().size.map(f64::from)),
            |reference| (reference.mapping.0, reference.extent),
        );
        if extent[0] <= 0. || extent[1] <= 0. || !extent.iter().all(|v| v.is_finite()) {
            return None;
        }
        let to_document = Affine64([
            mapping[0],
            mapping[1],
            mapping[2],
            mapping[3],
            mapping[4] + offset[0],
            mapping[5] + offset[1],
        ]);
        let from_document = to_document.inverse()?;
        let [a, b, c, d, ..] = to_document.0;
        let det = a * d - b * c;
        if !to_document.0.iter().all(|v| v.is_finite())
            || !from_document.0.iter().all(|v| v.is_finite())
            || !det.is_finite()
            || det == 0.
        {
            return None;
        }
        Some(Self { extent, to_document, from_document })
    }

    pub(crate) fn ref_to_document(self, reference: [f64; 2]) -> [f64; 2] {
        self.to_document.map(reference)
    }

    pub(crate) fn document_to_ref(self, document: [f64; 2]) -> [f64; 2] {
        self.from_document.map(document)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FilterHandle {
    pub kind: FilterHandleKind,
    pub reference: [f64; 2],
    pub document: [f64; 2],
    pub logical: [f32; 2],
}

#[derive(Clone, Debug)]
pub(crate) struct FilterHandleOverlay {
    pub handles: Vec<FilterHandle>,
    pub line: Option<([f32; 2], [f32; 2])>,
    pub start_is_center: bool,
}

#[derive(Clone)]
pub(crate) struct FilterHandleDrag {
    id: u64,
    kind: PointerKind,
    handle: FilterHandleKind,
    start_surface: [f32; 2],
    moved: bool,
    before: EffectApplication,
    grab_doc: [f64; 2],
    anchor_ref: Option<[f64; 2]>,
    prior_angle: f64,
}

fn number_param(application: &EffectApplication, key: &str) -> Option<(usize, f64, [f64; 2])> {
    let index = application.program.parameters.iter().position(|p| p.key.as_ref() == key)?;
    let EffectParameterKind::Number { min, max, .. } = application.program.parameters[index].kind else {
        return None;
    };
    let EffectValue::Number(value) = application.values.get(index)? else {
        return None;
    };
    Some((index, f64::from(*value), [f64::from(min), f64::from(max)]))
}

fn choice_param(application: &EffectApplication, key: &str) -> Option<u32> {
    let index = application.program.parameters.iter().position(|p| p.key.as_ref() == key)?;
    match application.values.get(index)? {
        EffectValue::Choice(v) => Some(*v),
        _ => None,
    }
}

pub(crate) fn gradient_axis(angle_deg: f64) -> [f64; 2] {
    let (sin, cos) = (-angle_deg).to_radians().sin_cos();
    [cos, sin]
}

pub(crate) fn gradient_base_length(extent: [f64; 2], axis: [f64; 2], style: u32) -> f64 {
    if style == GRADIENT_RADIAL {
        0.5 * extent[0].hypot(extent[1])
    } else {
        axis[0].abs() * extent[0] + axis[1].abs() * extent[1]
    }
}

pub(crate) fn gradient_endpoints_ref(
    extent: [f64; 2],
    style: u32,
    center_pct: [f64; 2],
    angle_deg: f64,
    scale_pct: f64,
) -> ([f64; 2], [f64; 2], [f64; 2]) {
    let center = [extent[0] * center_pct[0] / 100., extent[1] * center_pct[1] / 100.];
    let axis = gradient_axis(angle_deg);
    let len = gradient_base_length(extent, axis, style) * (scale_pct / 100.);
    if style == GRADIENT_LINEAR {
        let half = [0.5 * axis[0] * len, 0.5 * axis[1] * len];
        ([center[0] - half[0], center[1] - half[1]], [center[0] + half[0], center[1] + half[1]], center)
    } else {
        (center, [center[0] + axis[0] * len, center[1] + axis[1] * len], center)
    }
}

pub(super) fn append_square_handle(segments: &mut Vec<CursorSegment>, at: [f32; 2], size: f32, filled: bool) {
    if filled {
        segments.push(CursorSegment { from: [at[0] - size, at[1] - size], to: [at[0] + size, at[1] + size], distance: 0., marker: 2., scale: 1. });
    } else {
        let corners = [[at[0] - size, at[1] - size], [at[0] + size, at[1] - size], [at[0] + size, at[1] + size], [at[0] - size, at[1] + size]];
        for i in 0..4 { segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 1., scale: 1. }); }
    }
}

pub(super) fn append_handle_marker(segments: &mut Vec<CursorSegment>, at: [f32; 2], sight: bool) {
    let half = if sight { SIGHT_HALF_SIZE } else { super::operation::HANDLE_HALF_SIZE };
    segments.push(CursorSegment {
        from: [at[0] - half, at[1] - half],
        to: [at[0] + half, at[1] + half],
        distance: 0.,
        marker: if sight { 5. } else { 2. },
        scale: 1.,
    });
}

pub(super) fn append_gradient_axis_overlay(
    segments: &mut Vec<CursorSegment>,
    start: [f32; 2],
    end: [f32; 2],
    center: Option<[f32; 2]>,
    start_is_center: bool,
) {
    segments.push(CursorSegment { from: start, to: end, distance: 0., marker: 1., scale: 1. });
    append_handle_marker(segments, start, start_is_center);
    append_handle_marker(segments, end, false);
    if let Some(center) = center {
        append_handle_marker(segments, center, true);
    }
}

pub(super) fn filter_handle_contains(center: [f32; 2], at: [f32; 2], kind: PointerKind) -> bool {
    let reach = if kind == PointerKind::Touch { super::transform_frame::FINGER_HANDLE_REACH_PT as f32 } else { super::rulers::HIT_DISTANCE };
    (at[0] - center[0]).hypot(at[1] - center[1]) <= reach
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn filter_handle_dragging(&self) -> bool {
        self.filter_trial.as_ref().is_some_and(|trial| trial.handle_drag.is_some())
    }

    pub(crate) fn filter_handle_overlay(&self) -> Option<FilterHandleOverlay> {
        let trial = self.filter_trial.as_ref()?;
        let application = trial.draft();
        let pid = application.program.id.as_ref();
        let frame = EffectSpatialFrame::from_scene(trial.candidate.scene(), application)?;
        let to_logical = self.document_to_logical();
        let make = |kind: FilterHandleKind, reference: [f64; 2]| -> FilterHandle {
            let document = frame.ref_to_document(reference);
            let logical = to_logical(Point { x: document[0] as f32, y: document[1] as f32 });
            FilterHandle { kind, reference, document, logical }
        };
        match pid {
            "vignette" | "kaleidoscope" | "swirl" | "ripple" => {
                let (_, cx, _) = number_param(application, "center_x")?;
                let (_, cy, _) = number_param(application, "center_y")?;
                let center = [frame.extent[0] * cx / 100., frame.extent[1] * cy / 100.];
                Some(FilterHandleOverlay {
                    handles: vec![make(FilterHandleKind::Center, center)],
                    line: None,
                    start_is_center: true,
                })
            }
            "gradient_fill" => {
                let style = choice_param(application, "style")?;
                let (_, cx, _) = number_param(application, "center_x")?;
                let (_, cy, _) = number_param(application, "center_y")?;
                let (_, angle, _) = number_param(application, "angle")?;
                let (_, scale, _) = number_param(application, "scale")?;
                let (start_ref, end_ref, center_ref) = gradient_endpoints_ref(frame.extent, style, [cx, cy], angle, scale);
                let end = make(FilterHandleKind::GradientEnd, end_ref);
                let center = make(FilterHandleKind::Center, center_ref);
                if style == GRADIENT_LINEAR {
                    let start = make(FilterHandleKind::GradientStart, start_ref);
                    Some(FilterHandleOverlay {
                        line: Some((start.logical, end.logical)),
                        handles: vec![end, start, center],
                        start_is_center: false,
                    })
                } else {
                    Some(FilterHandleOverlay {
                        line: Some((center.logical, end.logical)),
                        handles: vec![end, center],
                        start_is_center: true,
                    })
                }
            }
            _ => None,
        }
    }

    pub(super) fn append_filter_handle_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(overlay) = self.filter_handle_overlay() else { return };
        if let Some((start, end)) = overlay.line {
            let center = (!overlay.start_is_center)
                .then(|| overlay.handles.iter().find(|h| h.kind == FilterHandleKind::Center).map(|h| h.logical))
                .flatten();
            append_gradient_axis_overlay(segments, start, end, center, overlay.start_is_center);
        } else {
            for handle in &overlay.handles {
                append_handle_marker(segments, handle.logical, handle.kind == FilterHandleKind::Center);
            }
        }
    }

    pub(crate) fn filter_handle_hit(&self, kind: PointerKind, position: [f32; 2]) -> Option<FilterHandle> {
        let overlay = self.filter_handle_overlay()?;
        let dpi = self.surface_scale();
        let at = [position[0] / dpi, position[1] / dpi];
        let far = |handle: &FilterHandle| (handle.logical[0] - at[0]).hypot(handle.logical[1] - at[1]);
        overlay.handles.into_iter()
            .filter(|handle| filter_handle_contains(handle.logical, at, kind))
            .min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    pub(super) fn begin_filter_handle_contact(&mut self, id: u64, kind: PointerKind, position: [f32; 2]) -> bool {
        let Some(overlay) = self.filter_handle_overlay() else { return false };
        let Some(hit) = self.filter_handle_hit(kind, position) else { return false };
        let pointer_doc = self.pointer64(position);
        if !pointer_doc.iter().all(|v| v.is_finite()) {
            return false;
        }
        let grab_doc = [hit.document[0] - pointer_doc[0], hit.document[1] - pointer_doc[1]];
        let anchor_ref = match hit.kind {
            FilterHandleKind::Center => None,
            FilterHandleKind::GradientEnd => overlay
                .handles
                .iter()
                .find(|h| h.kind == if overlay.start_is_center { FilterHandleKind::Center } else { FilterHandleKind::GradientStart })
                .map(|h| h.reference),
            FilterHandleKind::GradientStart => overlay
                .handles
                .iter()
                .find(|h| h.kind == FilterHandleKind::GradientEnd)
                .map(|h| h.reference),
        };
        let Some(trial) = self.filter_trial.as_mut() else { return false };
        let before = trial.draft().clone();
        let prior_angle = number_param(&before, "angle").map_or(0., |(_, v, _)| v);
        trial.handle_drag = Some(FilterHandleDrag {
            id,
            kind,
            handle: hit.kind,
            start_surface: position,
            moved: false,
            before,
            grab_doc,
            anchor_ref,
            prior_angle,
        });
        true
    }

    pub(super) fn filter_handle_input(
        &mut self,
        id: u64,
        kind: PointerKind,
        phase: ContactPhase,
        position: [f32; 2],
    ) -> Option<UiChange> {
        let matches = self
            .filter_trial
            .as_ref()
            .and_then(|trial| trial.handle_drag.as_ref())
            .is_some_and(|drag| drag.id == id && drag.kind == kind);
        if !matches {
            return None;
        }
        match phase {
            ContactPhase::Down => Some(self.changed(0, true)),
            ContactPhase::Move => {
                let _ = self.apply_filter_handle_drag(position);
                Some(self.changed(regions::SETTINGS_BAR, true))
            }
            ContactPhase::Up => {
                let _ = self.apply_filter_handle_drag(position);
                if let Some(trial) = self.filter_trial.as_mut() {
                    trial.handle_drag = None;
                }
                self.interaction.pointer = None;
                Some(self.changed(regions::SETTINGS_BAR, true))
            }
            ContactPhase::Cancel => {
                let _ = self.cancel_filter_handle_drag();
                self.interaction.pointer = None;
                Some(self.changed(regions::SETTINGS_BAR, true))
            }
        }
    }

    pub(crate) fn cancel_filter_handle_drag(&mut self) -> bool {
        let Some(drag) = self.filter_trial.as_mut().and_then(|trial| trial.handle_drag.take()) else {
            return false;
        };
        let _ = self.patch_filter_trial_candidate(drag.before, &[]);
        true
    }

    fn apply_filter_handle_drag(&mut self, position: [f32; 2]) -> Result<(), String> {
        let pointer_doc = self.pointer64(position);
        if !pointer_doc.iter().all(|v| v.is_finite()) {
            return Ok(());
        }
        let (handle, grab_doc, anchor_ref, prior_angle, frame, mut application, moved) = {
            let trial = self.filter_trial.as_mut().ok_or("No active filter trial")?;
            let drag = trial.handle_drag.as_mut().ok_or("No active filter handle drag")?;
            if !drag.moved && position == drag.start_surface {
                return Ok(());
            }
            drag.moved = true;
            let (handle, grab_doc, anchor_ref, prior_angle, moved) =
                (drag.handle, drag.grab_doc, drag.anchor_ref, drag.prior_angle, drag.moved);
            let app = trial.draft().clone();
            let frame = EffectSpatialFrame::from_scene(trial.candidate.scene(), &app)
                .ok_or("Invalid filter spatial frame")?;
            (handle, grab_doc, anchor_ref, prior_angle, frame, app, moved)
        };
        if !moved {
            return Ok(());
        }
        let target_ref = frame.document_to_ref([pointer_doc[0] + grab_doc[0], pointer_doc[1] + grab_doc[1]]);
        if !target_ref.iter().all(|v| v.is_finite()) {
            return Ok(());
        }
        let mut updates: Vec<(&'static str, f32)> = Vec::with_capacity(4);
        match handle {
            FilterHandleKind::Center => {
                let Some((cx_i, _, cx_b)) = number_param(&application, "center_x") else { return Ok(()) };
                let Some((cy_i, _, cy_b)) = number_param(&application, "center_y") else { return Ok(()) };
                let cx = (target_ref[0] / frame.extent[0] * 100.).clamp(cx_b[0], cx_b[1]) as f32;
                let cy = (target_ref[1] / frame.extent[1] * 100.).clamp(cy_b[0], cy_b[1]) as f32;
                application.values[cx_i] = EffectValue::Number(cx);
                application.values[cy_i] = EffectValue::Number(cy);
                updates.push(("center_x", cx));
                updates.push(("center_y", cy));
            }
            FilterHandleKind::GradientStart | FilterHandleKind::GradientEnd => {
                let Some(anchor) = anchor_ref else { return Ok(()) };
                let Some(style) = choice_param(&application, "style") else { return Ok(()) };
                let Some((ang_i, _, ang_b)) = number_param(&application, "angle") else { return Ok(()) };
                let Some((sc_i, _, sc_b)) = number_param(&application, "scale") else { return Ok(()) };
                let (start, end) = if handle == FilterHandleKind::GradientEnd {
                    (anchor, target_ref)
                } else {
                    (target_ref, anchor)
                };
                let dx = end[0] - start[0];
                let dy = end[1] - start[1];
                let dist = dx.hypot(dy);
                let angle = if dist <= COINCIDENT_EPSILON {
                    prior_angle
                } else {
                    (-dy).atan2(dx).to_degrees().clamp(ang_b[0], ang_b[1])
                };
                if dist > COINCIDENT_EPSILON
                    && let Some(drag) = self.filter_trial.as_mut().and_then(|t| t.handle_drag.as_mut())
                {
                    drag.prior_angle = angle;
                }
                let axis = gradient_axis(angle);
                let base_len = gradient_base_length(frame.extent, axis, style);
                let scale = if dist <= COINCIDENT_EPSILON || base_len <= 1e-9 {
                    sc_b[0]
                } else {
                    (dist / base_len * 100.).clamp(sc_b[0], sc_b[1])
                };
                application.values[ang_i] = EffectValue::Number(angle as f32);
                application.values[sc_i] = EffectValue::Number(scale as f32);
                updates.push(("angle", angle as f32));
                updates.push(("scale", scale as f32));
                if style == GRADIENT_LINEAR {
                    let Some((cx_i, _, cx_b)) = number_param(&application, "center_x") else { return Ok(()) };
                    let Some((cy_i, _, cy_b)) = number_param(&application, "center_y") else { return Ok(()) };
                    let center = [0.5 * (start[0] + end[0]), 0.5 * (start[1] + end[1])];
                    let cx = (center[0] / frame.extent[0] * 100.).clamp(cx_b[0], cx_b[1]) as f32;
                    let cy = (center[1] / frame.extent[1] * 100.).clamp(cy_b[0], cy_b[1]) as f32;
                    application.values[cx_i] = EffectValue::Number(cx);
                    application.values[cy_i] = EffectValue::Number(cy);
                    updates.push(("center_x", cx));
                    updates.push(("center_y", cy));
                }
            }
        }
        self.patch_filter_trial_candidate(application, &updates)
    }
}
