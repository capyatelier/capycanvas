use content_input::{
    BatchMeta, ContactNormalizer, ContentBatch, InputDevice, PenPhase, PressButton, Sample, SampleFlags, SurfaceBounds, ToolKind,
};
use ctk::{KeyModifiers, PointerPhase};
use ctk_runtime::router::{ContactInput, InputTimestamp, MouseButtons, RouterInput};
use ctk_runtime::shell::InWindowShell;
use std::sync::Arc;

pub(crate) const ORIGIN_OFFSET_MS: f64 = 1_000.0;
const ORIGIN_OFFSET_NS: u64 = 1_000_000_000;
const MAX_EVENT_LEAD_NS: u64 = 2_000_000;
const FOREIGN_CLOCK_DRIFT_NS: u64 = 60_000_000_000;
const ZERO_STAMP_GRACE_NS: u64 = 2_000_000_000;
const MAX_PREDICTION_HORIZON_NS: u64 = 250_000_000;
const SURFACE_MARGIN_LOGICAL: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebPointerKind {
    Down,
    Move,
    Up,
    Cancel,
    Leave,
    LostCapture,
}

impl WebPointerKind {
    pub(crate) fn from_dom(kind: &str) -> Option<Self> {
        match kind {
            "pointerdown" => Some(Self::Down),
            "pointermove" => Some(Self::Move),
            "pointerup" => Some(Self::Up),
            "pointercancel" => Some(Self::Cancel),
            "pointerleave" => Some(Self::Leave),
            "lostpointercapture" => Some(Self::LostCapture),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawWebPointerSample {
    pub(crate) pointer_id: i32,
    pub(crate) pointer_type: String,
    pub(crate) client_xy: [f64; 2],
    pub(crate) button: i16,
    pub(crate) buttons: u16,
    pub(crate) pressure: f32,
    pub(crate) tilt_deg: [i32; 2],
    pub(crate) altitude_azimuth: [f64; 2],
    pub(crate) twist_deg: i32,
    pub(crate) time_stamp_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawWebPointerEvent {
    pub(crate) kind: WebPointerKind,
    pub(crate) sample: RawWebPointerSample,
    pub(crate) root_origin_xy: [f64; 2],
    pub(crate) scale: f64,
    pub(crate) coalesced: Vec<RawWebPointerSample>,
    pub(crate) predicted: Vec<RawWebPointerSample>,
    pub(crate) receipt_ns: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct WebPenOutput {
    pub(crate) batches: Vec<ContentBatch>,
    pub(crate) leave: Option<(u64, u64)>,
    pub(crate) capture_pointer: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WebTouchSample {
    pub(crate) pointer_id: i32,
    pub(crate) phase: PointerPhase,
    pub(crate) position_logical: [f32; 2],
    pub(crate) event_ns: u64,
    pub(crate) receipt_ns: u64,
}

pub(crate) fn checked_event_ns(time_stamp_ms: f64) -> Option<u64> {
    if !time_stamp_ms.is_finite() || time_stamp_ms < 0.0 {
        return None;
    }
    let shifted = (time_stamp_ms + ORIGIN_OFFSET_MS) * 1_000_000.0;
    if !shifted.is_finite() || shifted < 0.0 || shifted > u64::MAX as f64 {
        return None;
    }
    Some(shifted.round() as u64)
}

fn is_foreign_clock(sample_ns: u64, sample_ms: f64, receipt_ns: u64) -> bool {
    (sample_ms == 0.0 && receipt_ns > ORIGIN_OFFSET_NS + ZERO_STAMP_GRACE_NS)
        || sample_ns.abs_diff(receipt_ns) > FOREIGN_CLOCK_DRIFT_NS
}

fn coalesced_real_time_ns(sample_ms: f64, parent_ns: u64, parent_clock_valid: bool, receipt_ns: u64) -> Option<u64> {
    let ns = checked_event_ns(sample_ms)?;
    if is_foreign_clock(ns, sample_ms, receipt_ns) {
        return None;
    }
    if parent_clock_valid && ns > parent_ns.saturating_add(MAX_EVENT_LEAD_NS) {
        return None;
    }
    Some(ns.min(parent_ns).min(receipt_ns))
}

fn predicted_time_ns(sample_ms: f64, receipt_ns: u64) -> Option<u64> {
    let ns = checked_event_ns(sample_ms)?;
    if is_foreign_clock(ns, sample_ms, receipt_ns) {
        return None;
    }
    if ns > receipt_ns.saturating_add(MAX_PREDICTION_HORIZON_NS) {
        return None;
    }
    Some(ns)
}

pub(crate) fn logical_from_client(client_xy: [f64; 2], root_origin_xy: [f64; 2]) -> Option<[f32; 2]> {
    if !client_xy[0].is_finite()
        || !client_xy[1].is_finite()
        || !root_origin_xy[0].is_finite()
        || !root_origin_xy[1].is_finite()
    {
        return None;
    }
    let logical = [(client_xy[0] - root_origin_xy[0]) as f32, (client_xy[1] - root_origin_xy[1]) as f32];
    (logical[0].is_finite() && logical[1].is_finite()).then_some(logical)
}

fn physical_from_client(client_xy: [f64; 2], root_origin_xy: [f64; 2], scale: f64) -> Option<[f32; 2]> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let [lx, ly] = logical_from_client(client_xy, root_origin_xy)?;
    let scale = scale as f32;
    let physical = [lx * scale, ly * scale];
    (physical[0].is_finite() && physical[1].is_finite()).then_some(physical)
}

fn pen_tool_and_flags(buttons: u16) -> (ToolKind, SampleFlags) {
    let eraser = buttons & 32 != 0;
    let tool = if eraser { ToolKind::Eraser } else { ToolKind::Pen };
    let flags = SampleFlags(SampleFlags::MEASURED_TILT.0 | if eraser { SampleFlags::INVERTED.0 } else { 0 });
    (tool, flags)
}

fn pen_touches(sample: &RawWebPointerSample) -> bool {
    sample.buttons & 1 != 0 || sample.pressure.is_finite() && sample.pressure > 0.0
}

fn pen_tilt(tilt_deg: [i32; 2], [altitude, azimuth]: [f64; 2]) -> [f32; 2] {
    let fine = [azimuth.cos(), azimuth.sin()].map(|along| (altitude.cos() * along).atan2(altitude.sin()));
    let whole = tilt_deg.map(|deg| f64::from(deg).to_radians());
    let agree = fine.iter().zip(whole).all(|(fine, whole)| (fine - whole).abs() < 1.01f64.to_radians());
    if agree { fine } else { whole }.map(|angle| angle as f32)
}

fn build_pen_sample(
    raw: &RawWebPointerSample,
    phase: PenPhase,
    time_ns: u64,
    root_origin_xy: [f64; 2],
    scale: f64,
) -> Option<Sample> {
    let position = physical_from_client(raw.client_xy, root_origin_xy, scale)?;
    Some(Sample {
        position,
        pressure: raw.pressure,
        tilt: pen_tilt(raw.tilt_deg, raw.altitude_azimuth),
        twist: (raw.twist_deg as f32).to_radians(),
        distance: 0.0,
        time_ns,
        phase,
        estimate: None,
    })
}

pub(crate) struct WebPointerNormalizer {
    pen_device: Arc<InputDevice>,
    normalizer: ContactNormalizer,
    active_pen: Option<i32>,
    active_tool: ToolKind,
    active_flags: SampleFlags,
    side_button: PressButton,
    hovering_pen: Option<i32>,
    touches: Vec<i32>,
    touch_last_ns: Vec<(i32, u64)>,
}

impl WebPointerNormalizer {
    pub(crate) fn new(pen_device: Arc<InputDevice>) -> Self {
        Self {
            pen_device,
            normalizer: ContactNormalizer::new(),
            active_pen: None,
            active_tool: ToolKind::Pen,
            active_flags: SampleFlags::MEASURED_TILT,
            side_button: PressButton::Primary,
            hovering_pen: None,
            touches: Vec::new(),
            touch_last_ns: Vec::new(),
        }
    }

    pub(crate) fn set_physical_size(&mut self, physical: [u32; 2], scale: f64) {
        let scale = if scale.is_finite() { scale.max(0.5) as f32 } else { 1.0 };
        let bounds = SurfaceBounds::from_size(physical[0] as f32, physical[1] as f32)
            .with_margin(SURFACE_MARGIN_LOGICAL * scale);
        self.normalizer.set_bounds(Some(bounds));
    }

    fn meta(&self, contact: u64, (tool, flags): (ToolKind, SampleFlags), receipt_ns: u64) -> BatchMeta {
        BatchMeta::new(Arc::clone(&self.pen_device), contact, tool, flags, receipt_ns).with_button(self.side_button)
    }

    fn active_meta(&self, contact: u64, receipt_ns: u64) -> BatchMeta {
        self.meta(contact, (self.active_tool, self.active_flags), receipt_ns)
    }

    pub(crate) fn cancel_active_pen(&mut self, receipt_ns: u64) -> Option<ContentBatch> {
        let pointer_id = self.active_pen.take()?;
        let contact = crate::formats::pen_contact(pointer_id);
        let meta = self.active_meta(contact, receipt_ns);
        self.normalizer.cancel_active(meta)
    }

    fn pen_kind(&self, event: &RawWebPointerEvent) -> WebPointerKind {
        let touches = pen_touches(&event.sample);
        match (event.kind, event.sample.button) {
            (WebPointerKind::Down, 1 | 2) if !touches => WebPointerKind::Move,
            (WebPointerKind::Move, 0 | 5) if touches && self.active_pen.is_none() => WebPointerKind::Down,
            (WebPointerKind::Up, 1 | 2) if self.active_pen.is_none() => WebPointerKind::Move,
            (kind, _) => kind,
        }
    }

    pub(crate) fn normalize_pen(&mut self, event: &RawWebPointerEvent) -> WebPenOutput {
        let mut output = WebPenOutput::default();
        if event.sample.pointer_type != "pen" {
            return output;
        }
        let pointer_id = event.sample.pointer_id;
        let contact = crate::formats::pen_contact(pointer_id);
        let parent_checked_ns = checked_event_ns(event.sample.time_stamp_ms)
            .filter(|&ns| !is_foreign_clock(ns, event.sample.time_stamp_ms, event.receipt_ns));
        let parent_clock_valid = parent_checked_ns.is_some();
        let parent_ns = parent_checked_ns.map_or(event.receipt_ns, |ns| ns.min(event.receipt_ns));

        self.side_button = PressButton::pen_side(event.sample.buttons & 2 != 0, event.sample.buttons & 4 != 0);
        let kind = self.pen_kind(event);
        match kind {
            WebPointerKind::Leave => {
                if self.active_pen.is_none() {
                    self.hovering_pen = None;
                    output.leave = Some((contact, parent_ns));
                }
                return output;
            }
            WebPointerKind::LostCapture => {
                if self.active_pen == Some(pointer_id) {
                    self.active_pen = None;
                    let meta = self.active_meta(contact, event.receipt_ns);
                    if let Some(batch) = self.normalizer.cancel_active(meta) {
                        output.batches.push(batch);
                    }
                }
                return output;
            }
            WebPointerKind::Down => {
                if self.active_pen.is_some() {
                    return output;
                }
                let Some(sample) = build_pen_sample(&event.sample, PenPhase::Down, parent_ns, event.root_origin_xy, event.scale) else {
                    return output;
                };
                let (tool, flags) = pen_tool_and_flags(event.sample.buttons);
                let meta = self.meta(contact, (tool, flags), event.receipt_ns);
                self.normalizer.normalize_real_into(meta, &[sample], |batch| output.batches.push(batch));
                if self.normalizer.is_active() {
                    self.active_pen = Some(pointer_id);
                    self.hovering_pen = None;
                    self.active_tool = tool;
                    self.active_flags = flags;
                    output.capture_pointer = Some(pointer_id);
                }
                return output;
            }
            WebPointerKind::Up | WebPointerKind::Cancel => {
                if self.active_pen != Some(pointer_id) {
                    return output;
                }
                self.active_pen = None;
                let phase = if kind == WebPointerKind::Up { PenPhase::Up } else { PenPhase::Cancel };
                let sample = build_pen_sample(&event.sample, phase, parent_ns, event.root_origin_xy, event.scale)
                    .unwrap_or(Sample {
                        position: [f32::NAN, f32::NAN],
                        pressure: 0.0,
                        tilt: [0.0, 0.0],
                        twist: 0.0,
                        distance: 0.0,
                        time_ns: parent_ns,
                        phase,
                        estimate: None,
                    });
                let meta = self.active_meta(contact, event.receipt_ns);
                self.normalizer.normalize_real_into(meta, &[sample], |batch| output.batches.push(batch));
                return output;
            }
            WebPointerKind::Move => {}
        }

        if let Some(active_id) = self.active_pen {
            if active_id != pointer_id {
                return output;
            }
            if !pen_touches(&event.sample) {
                self.active_pen = None;
                let sample = build_pen_sample(&event.sample, PenPhase::Up, parent_ns, event.root_origin_xy, event.scale)
                    .unwrap_or(Sample {
                        position: [f32::NAN, f32::NAN],
                        pressure: 0.0,
                        tilt: [0.0, 0.0],
                        twist: 0.0,
                        distance: 0.0,
                        time_ns: parent_ns,
                        phase: PenPhase::Up,
                        estimate: None,
                    });
                let meta = self.active_meta(contact, event.receipt_ns);
                self.normalizer.normalize_real_into(meta, &[sample], |batch| output.batches.push(batch));
                return output;
            }

            let raw_real = collect_coalesced_pen(
                event,
                pointer_id,
                PenPhase::Move,
                parent_ns,
                parent_clock_valid,
            );
            let meta = self.active_meta(contact, event.receipt_ns);
            self.normalizer.normalize_real_into(meta, &raw_real, |batch| output.batches.push(batch));

            if !event.predicted.is_empty() {
                let mut raw_predicted = Vec::with_capacity(event.predicted.len());
                for sub in &event.predicted {
                    if sub.pointer_id != pointer_id || sub.pointer_type != "pen" {
                        continue;
                    }
                    let Some(time_ns) = predicted_time_ns(sub.time_stamp_ms, event.receipt_ns) else {
                        continue;
                    };
                    if let Some(sample) = build_pen_sample(sub, PenPhase::Move, time_ns, event.root_origin_xy, event.scale) {
                        raw_predicted.push(sample);
                    }
                }
                let meta = self.active_meta(contact, event.receipt_ns);
                self.normalizer.normalize_predicted_into(meta, &raw_predicted, |batch| output.batches.push(batch));
            }
            return output;
        }

        let raw_hover = collect_coalesced_pen(
            event,
            pointer_id,
            PenPhase::Hover,
            parent_ns,
            parent_clock_valid,
        );
        let meta = self.meta(contact, pen_tool_and_flags(event.sample.buttons), event.receipt_ns);
        self.normalizer.normalize_real_into(meta, &raw_hover, |batch| output.batches.push(batch));
        if !output.batches.is_empty() {
            self.hovering_pen = Some(pointer_id);
        }
        output
    }

    pub(crate) fn route_pen(&mut self, input: &mut InWindowShell, event: &RawWebPointerEvent, modifiers: KeyModifiers) -> Option<i32> {
        let output = self.normalize_pen(event);
        for batch in output.batches {
            input.route(RouterInput::Contact(ContactInput { batch, scale: event.scale as f32, modifiers, press_grant: None }));
        }
        if let Some((contact, time_ns)) = output.leave {
            input.route(RouterInput::ContactLeave { contact, time_ns });
        }
        output.capture_pointer
    }

    pub(crate) fn route_touch(&mut self, input: &mut InWindowShell, event: &RawWebPointerEvent) {
        let mut time_ns = event.receipt_ns;
        for sample in self.normalize_contact(event) {
            time_ns = sample.event_ns;
            let time = InputTimestamp::new(sample.event_ns, sample.receipt_ns);
            input.touch(sample.pointer_id, sample.phase, sample.position_logical, event.scale as f32, time);
        }
        if let Some(pen) = self.hover_unreported_since_touches(event) {
            input.touch_frame();
            input.route(RouterInput::ContactLeave { contact: crate::formats::pen_contact(pen), time_ns });
        }
    }

    pub(crate) fn route_mouse_drag(&mut self, input: &mut InWindowShell, event: &RawWebPointerEvent, modifiers: KeyModifiers, buttons: MouseButtons) {
        for sample in self.normalize_contact(event) {
            input.mouse_move(sample.position_logical, event.scale as f32, modifiers, Some(buttons), sample.event_ns);
        }
    }

    fn hover_unreported_since_touches(&mut self, event: &RawWebPointerEvent) -> Option<i32> {
        let pointer_id = event.sample.pointer_id;
        match event.kind {
            WebPointerKind::Down if !self.touches.contains(&pointer_id) => self.touches.push(pointer_id),
            WebPointerKind::Up | WebPointerKind::Cancel if self.touches.contains(&pointer_id) => {
                self.touches.retain(|&touch| touch != pointer_id);
                if self.touches.is_empty() && self.active_pen.is_none() {
                    return self.hovering_pen.take();
                }
            }
            _ => {}
        }
        None
    }

    fn last_touch_ns(&self, pointer_id: i32) -> u64 {
        self.touch_last_ns
            .iter()
            .find_map(|&(id, ns)| (id == pointer_id).then_some(ns))
            .unwrap_or(0)
    }

    fn set_touch_last_ns(&mut self, pointer_id: i32, time_ns: u64) {
        if let Some((_, ns)) = self.touch_last_ns.iter_mut().find(|(id, _)| *id == pointer_id) {
            *ns = (*ns).max(time_ns);
        } else {
            self.touch_last_ns.push((pointer_id, time_ns));
        }
    }

    fn clear_touch_last_ns(&mut self, pointer_id: i32) {
        self.touch_last_ns.retain(|&(id, _)| id != pointer_id);
    }

    fn normalize_contact(&mut self, event: &RawWebPointerEvent) -> Vec<WebTouchSample> {
        let phase = match event.kind {
            WebPointerKind::Down => PointerPhase::Down,
            WebPointerKind::Move => PointerPhase::Move,
            WebPointerKind::Up => PointerPhase::Up,
            WebPointerKind::Cancel => PointerPhase::Cancel,
            WebPointerKind::Leave | WebPointerKind::LostCapture => return Vec::new(),
        };
        let pointer_id = event.sample.pointer_id;
        let pointer_type = event.sample.pointer_type.as_str();
        let min_ns = if phase == PointerPhase::Down {
            self.clear_touch_last_ns(pointer_id);
            0
        } else {
            self.last_touch_ns(pointer_id)
        };
        let parent_checked_ns = checked_event_ns(event.sample.time_stamp_ms)
            .filter(|&ns| {
                (event.sample.time_stamp_ms > 0.0 || event.receipt_ns <= ORIGIN_OFFSET_NS)
                    && !is_foreign_clock(ns, event.sample.time_stamp_ms, event.receipt_ns)
            });
        let parent_clock_valid = parent_checked_ns.is_some();
        let parent_ns = parent_checked_ns
            .map_or(event.receipt_ns, |ns| ns.min(event.receipt_ns))
            .max(min_ns);

        let mut samples = Vec::new();
        if phase == PointerPhase::Move && !event.coalesced.is_empty() {
            let mut last_ns = min_ns;
            for sub in &event.coalesced {
                if sub.pointer_id != pointer_id || sub.pointer_type != pointer_type {
                    continue;
                }
                let Some(event_ns) = coalesced_real_time_ns(sub.time_stamp_ms, parent_ns, parent_clock_valid, event.receipt_ns) else {
                    continue;
                };
                if event_ns < last_ns {
                    continue;
                }
                let Some(position_logical) = logical_from_client(sub.client_xy, event.root_origin_xy) else {
                    continue;
                };
                last_ns = event_ns;
                samples.push(WebTouchSample {
                    pointer_id,
                    phase,
                    position_logical,
                    event_ns,
                    receipt_ns: event.receipt_ns,
                });
            }
        }
        if samples.is_empty()
            && let Some(position_logical) = logical_from_client(event.sample.client_xy, event.root_origin_xy)
        {
            samples.push(WebTouchSample {
                pointer_id,
                phase,
                position_logical,
                event_ns: parent_ns,
                receipt_ns: event.receipt_ns,
            });
        }
        if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
            self.clear_touch_last_ns(pointer_id);
        } else if let Some(last) = samples.last() {
            self.set_touch_last_ns(pointer_id, last.event_ns);
        }
        samples
    }
}

fn collect_coalesced_pen(
    event: &RawWebPointerEvent,
    pointer_id: i32,
    phase: PenPhase,
    parent_ns: u64,
    parent_clock_valid: bool,
) -> Vec<Sample> {
    let mut collected = Vec::new();
    for sub in &event.coalesced {
        if sub.pointer_id != pointer_id || sub.pointer_type != "pen" {
            continue;
        }
        let Some(time_ns) = coalesced_real_time_ns(sub.time_stamp_ms, parent_ns, parent_clock_valid, event.receipt_ns) else {
            continue;
        };
        let Some(sample) = build_pen_sample(sub, phase, time_ns, event.root_origin_xy, event.scale) else {
            continue;
        };
        if collected
            .last()
            .is_some_and(|prev: &Sample| prev.position == sample.position && prev.time_ns == sample.time_ns)
        {
            continue;
        }
        collected.push(sample);
    }
    if collected.is_empty()
        && let Some(sample) = build_pen_sample(&event.sample, phase, parent_ns, event.root_origin_xy, event.scale)
    {
        collected.push(sample);
    }
    collected
}

#[cfg(test)]
mod tests {
    use super::*;
    use content_input::{Axes, BatchKind, DeviceFeatures};

    fn pen_normalizer() -> WebPointerNormalizer {
        let device = Arc::new(InputDevice::pen(
            1,
            Axes(Axes::PRESSURE.0 | Axes::TILT.0 | Axes::TWIST.0),
            DeviceFeatures(DeviceFeatures::HISTORY.0 | DeviceFeatures::PREDICTION.0 | DeviceFeatures::HOVER.0),
            2,
        ));
        let mut normalizer = WebPointerNormalizer::new(device);
        normalizer.set_physical_size([2732, 2048], 2.0);
        normalizer
    }

    fn raw_sample(pointer_id: i32, pointer_type: &str, client_xy: [f64; 2], buttons: u16, pressure: f32, time_stamp_ms: f64) -> RawWebPointerSample {
        RawWebPointerSample {
            pointer_id,
            pointer_type: pointer_type.to_owned(),
            client_xy,
            button: -1,
            buttons,
            pressure,
            tilt_deg: [12, -8],
            altitude_azimuth: [f64::NAN; 2],
            twist_deg: 0,
            time_stamp_ms,
        }
    }

    #[test]
    fn a_pen_leans_by_fractions_of_a_degree_where_the_browser_gives_them() {
        let close = |tilt: [f32; 2], expected: [f32; 2]| tilt.iter().zip(expected).all(|(tilt, expected)| (tilt.to_degrees() - expected).abs() < 0.01);
        let chrome = [85.898f64.to_radians(), 34.06f64.to_radians()];
        assert!(close(pen_tilt([3, 2], chrome), [3.4, 2.3]));
        assert!(close(pen_tilt([3, 2], [f64::NAN; 2]), [3., 2.]), "a browser without the angles");
        assert!(close(pen_tilt([30, -20], [std::f64::consts::FRAC_PI_2, 0.]), [30., -20.]), "a browser that leaves the angles at their defaults");
        assert!(close(pen_tilt([0, 0], [std::f64::consts::FRAC_PI_2, 0.]), [0., 0.]));
    }

    #[test]
    fn webkit_coalesced_equal_backwards_foreign_and_interleaved_touch_stay_in_polyline_reach_and_monotonic() {
        let mut norm = pen_normalizer();
        let origin = [0.0, 74.0];
        let scale = 2.0;

        let path_logical = [
            [100.0, 200.0],
            [120.0, 204.0],
            [140.0, 210.0],
            [160.0, 218.0],
            [180.0, 224.0],
            [200.0, 230.0],
        ];
        let mut emitted_real = Vec::new();

        let down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(7, "pen", [path_logical[0][0] + origin[0], path_logical[0][1] + origin[1]], 1, 0.5, 5000.0),
            root_origin_xy: origin,
            scale,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(5001.0).unwrap(),
        };
        let out = norm.normalize_pen(&down);
        assert_eq!(out.capture_pointer, Some(7));
        emitted_real.extend(out.batches);

        let touch_palm = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(42, "touch", [900.0, 900.0], 1, 0.9, 5003.0),
            root_origin_xy: origin,
            scale,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(5004.0).unwrap(),
        };
        assert!(norm.normalize_pen(&touch_palm).batches.is_empty());

        let second_pen = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(99, "pen", [800.0, 800.0], 1, 0.8, 5004.0),
            root_origin_xy: origin,
            scale,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(5005.0).unwrap(),
        };
        assert!(norm.normalize_pen(&second_pen).batches.is_empty());

        let move_with_webkit_faults = RawWebPointerEvent {
            kind: WebPointerKind::Move,
            sample: raw_sample(7, "pen", [path_logical[4][0] + origin[0], path_logical[4][1] + origin[1]], 0, 0.65, 5012.0),
            root_origin_xy: origin,
            scale,
            coalesced: vec![
                raw_sample(7, "pen", [path_logical[1][0] + origin[0], path_logical[1][1] + origin[1]], 0, 0.55, 5000.0),
                raw_sample(42, "touch", [950.0, 950.0], 1, 0.9, 5002.0),
                raw_sample(99, "pen", [950.0, 950.0], 1, 0.9, 5003.0),
                raw_sample(7, "pen", [path_logical[2][0] + origin[0], path_logical[2][1] + origin[1]], 0, 0.6, 5004.0),
                raw_sample(7, "pen", [600.0, 600.0], 1, 0.7, 5001.0),
                raw_sample(7, "pen", [700.0, 700.0], 1, 0.7, 0.0),
                raw_sample(7, "pen", [720.0, 720.0], 1, 0.7, f64::NAN),
                raw_sample(7, "pen", [740.0, 740.0], 1, 0.7, 1_765_000_000_000.0),
                raw_sample(7, "pen", [760.0, 760.0], 1, 0.7, 5040.0),
                raw_sample(7, "pen", [50000.0, 50000.0], 1, 0.7, 5008.0),
                raw_sample(7, "pen", [path_logical[3][0] + origin[0], path_logical[3][1] + origin[1]], 0, 0.62, 5008.0),
                raw_sample(7, "pen", [path_logical[4][0] + origin[0], path_logical[4][1] + origin[1]], 0, 0.65, 5012.0),
            ],
            predicted: vec![
                raw_sample(7, "pen", [190.0 + origin[0], 226.0 + origin[1]], 1, 0.65, 5010.0),
                raw_sample(42, "touch", [900.0, 900.0], 1, 0.9, 5020.0),
                raw_sample(7, "pen", [195.0 + origin[0], 228.0 + origin[1]], 1, 0.65, 5020.0),
                raw_sample(7, "pen", [205.0 + origin[0], 232.0 + origin[1]], 1, 0.65, 5028.0),
                raw_sample(7, "pen", [800.0 + origin[0], 800.0 + origin[1]], 1, 0.65, 5900.0),
            ],
            receipt_ns: checked_event_ns(5013.0).unwrap(),
        };
        let move_out = norm.normalize_pen(&move_with_webkit_faults);
        let predicted_batches: Vec<_> = move_out.batches.iter().filter(|b| b.kind() == BatchKind::Predicted).cloned().collect();
        emitted_real.extend(move_out.batches.into_iter().filter(|b| b.kind() == BatchKind::Real));

        assert_eq!(predicted_batches.len(), 1);
        let pred_times: Vec<_> = predicted_batches[0].samples().iter().map(|s| s.time_ns).collect();
        assert_eq!(pred_times, vec![checked_event_ns(5020.0).unwrap(), checked_event_ns(5028.0).unwrap()]);

        let up = RawWebPointerEvent {
            kind: WebPointerKind::Up,
            sample: raw_sample(7, "pen", [path_logical[5][0] + origin[0], path_logical[5][1] + origin[1]], 0, 0.0, 5011.0),
            root_origin_xy: origin,
            scale,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(5016.0).unwrap(),
        };
        emitted_real.extend(norm.normalize_pen(&up).batches);

        let all_real: Vec<_> = emitted_real.iter().flat_map(|batch| {
            assert_eq!(batch.validate(), Ok(()));
            assert_eq!(batch.contact(), 7);
            batch.samples()
        }).collect();

        assert_eq!(all_real.first().unwrap().phase, PenPhase::Down);
        assert_eq!(all_real.last().unwrap().phase, PenPhase::Up);
        assert_eq!(all_real.len(), 6);

        let min_x = path_logical[0][0] as f32 * scale as f32;
        let max_x = path_logical[5][0] as f32 * scale as f32;
        let min_y = path_logical[0][1] as f32 * scale as f32;
        let max_y = path_logical[5][1] as f32 * scale as f32;
        let mut prev_ns = 0u64;
        for sample in &all_real {
            assert!(sample.time_ns >= prev_ns, "real timestamps must be monotonic");
            prev_ns = sample.time_ns;
            assert!(
                sample.position[0] >= min_x && sample.position[0] <= max_x
                    && sample.position[1] >= min_y && sample.position[1] <= max_y,
                "sample {:?} left polyline reach [{min_x}..{max_x}, {min_y}..{max_y}]",
                sample.position
            );
        }
    }

    #[test]
    fn lost_pointer_capture_and_cancel_active_pen_close_open_stroke() {
        let mut norm = pen_normalizer();
        let down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(3, "pen", [100.0, 120.0], 1, 0.5, 100.0),
            root_origin_xy: [10.0, 20.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(101.0).unwrap(),
        };
        assert_eq!(norm.normalize_pen(&down).batches.len(), 1);

        let lost = RawWebPointerEvent {
            kind: WebPointerKind::LostCapture,
            sample: raw_sample(3, "pen", [0.0, 0.0], 0, 0.0, 105.0),
            root_origin_xy: [10.0, 20.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(106.0).unwrap(),
        };
        let canceled = norm.normalize_pen(&lost);
        assert_eq!(canceled.batches.len(), 1);
        assert_eq!(canceled.batches[0].first().phase, PenPhase::Cancel);
        assert_eq!(canceled.batches[0].first().position, [180.0, 200.0]);

        let down2 = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(5, "pen", [200.0, 220.0], 1, 0.5, 200.0),
            root_origin_xy: [10.0, 20.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(201.0).unwrap(),
        };
        assert_eq!(norm.normalize_pen(&down2).batches.len(), 1);
        let blur_cancel = norm.cancel_active_pen(checked_event_ns(210.0).unwrap()).expect("active pen cancels on blur");
        assert_eq!(blur_cancel.first().phase, PenPhase::Cancel);
        assert!(norm.cancel_active_pen(checked_event_ns(220.0).unwrap()).is_none());
    }

    struct UnplacedLayers;

    impl ctk_runtime::shell::PopupLayers for UnplacedLayers {
        fn place(&self, _slot: ctk_runtime::state::PopupSlot, _rect_logical: ctk_scene::Rect, _scale: f64) {}
    }

    #[derive(Default)]
    struct ContentLog(std::sync::Mutex<Vec<String>>);

    impl ctk_runtime::router::ContentEventSink for ContentLog {
        fn on_content_event(&self, event: ctk_runtime::router::RoutedContentEvent) {
            let entry = match event {
                ctk_runtime::router::RoutedContentEvent::Contact { batch, .. } => {
                    format!("pen {} {:?}", batch.contact(), batch.samples().iter().map(|sample| sample.phase).collect::<Vec<_>>())
                }
                ctk_runtime::router::RoutedContentEvent::Pointer { phase, position_physical, .. } => format!("mouse {phase:?} {position_physical:?}"),
                ctk_runtime::router::RoutedContentEvent::Touch(touches) => format!("touch {:?}", touches.iter().map(|touch| touch.phase).collect::<Vec<_>>()),
                _ => return,
            };
            self.0.lock().unwrap().push(entry);
        }
    }

    fn shell() -> (InWindowShell, Arc<ContentLog>, std::sync::mpsc::Receiver<ctk_runtime::state::ShellUiMsg>) {
        let (comp, _) = std::sync::mpsc::channel();
        let comp_tx = ctk_runtime::state::CompSender::new(comp, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(ctk_loop::StdMonotonicClock))));
        let (ui, ui_rx) = std::sync::mpsc::channel();
        let core = Arc::new(ctk_runtime::state::RuntimeCore::default());
        let (link, bind) = ctk_runtime::shell::ShellLink::new(core, comp_tx, ctk_runtime::state::ShellUiSender::from_channel(ui));
        let content = Arc::new(ContentLog::default());
        bind.send(content.clone()).unwrap();
        (InWindowShell::new(link, Arc::new(UnplacedLayers)), content, ui_rx)
    }

    fn open_menu(shell: &mut InWindowShell, generation: u64) {
        let regions = ctk_scene::HitTestRegions {
            4: Some(ctk_scene::PresentedMenu {
                generation,
                panes: vec![ctk_scene::PresentedMenuPane {
                    id: generation,
                    rows_id: generation,
                    outline: ctk_scene::PopupOutline::rectangular(ctk_scene::Rect::new(560.0, 600.0, 240.0, 280.0)),
                    rows: vec![].into(),
                }].into(),
            }),
            ..Default::default()
        }
        .with_surfaces(
            std::sync::Arc::from([ctk_scene::SurfaceEntry {
                id: ctk_scene::SurfaceId::menu(generation),
                parent: None,
                preset: ctk_scene::SurfacePreset::POPUP_MODAL,
                steered_by: ctk_scene::SteerKeys::EMPTY,
            }]),
            8.0,
        );
        shell.link.core.ui.publish_presented_hits(generation, regions);
    }

    fn dismissed(rx: &std::sync::mpsc::Receiver<ctk_runtime::state::ShellUiMsg>) -> Vec<u64> {
        rx.try_iter().flat_map(|msg| match msg {
            ctk_runtime::state::ShellUiMsg::SurfacesDismissed { ids, .. } => ids
                .iter()
                .filter(|id| id.owner == ctk_scene::SurfaceOwner::Menu)
                .map(|id| id.value)
                .collect(),
            _ => Vec::new(),
        }).collect()
    }

    fn event(kind: WebPointerKind, pointer_id: i32, pointer_type: &str, buttons: u16, ms: f64) -> RawWebPointerEvent {
        RawWebPointerEvent {
            kind,
            sample: raw_sample(pointer_id, pointer_type, [300.0, 300.0], buttons, if buttons == 0 { 0.0 } else { 0.5 }, ms),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(ms + 1.0).unwrap(),
        }
    }

    fn touch(norm: &mut WebPointerNormalizer, shell: &mut InWindowShell, kind: WebPointerKind, pointer_id: i32, ms: f64) {
        norm.route_touch(shell, &event(kind, pointer_id, "touch", u16::from(kind == WebPointerKind::Down), ms));
        shell.touch_frame();
    }

    fn press(norm: &mut WebPointerNormalizer, shell: &mut InWindowShell, pointer_id: i32, ms: f64) {
        norm.route_touch(shell, &event(WebPointerKind::Down, pointer_id, "touch", 1, ms));
        touch(norm, shell, WebPointerKind::Up, pointer_id, ms + 8.0);
    }

    fn pen(norm: &mut WebPointerNormalizer, shell: &mut InWindowShell, kind: WebPointerKind, buttons: u16, ms: f64) {
        norm.route_pen(shell, &event(kind, 1, "pen", buttons, ms), KeyModifiers::default());
    }

    #[test]
    fn a_mouse_drag_draws_through_every_point_the_browser_merged_into_one_event() {
        let (mut norm, (mut shell, content, _ui)) = (pen_normalizer(), shell());
        let at = |ms: u64| checked_event_ns(ms as f64).unwrap();
        let mods = KeyModifiers::default();
        shell.mouse_button(ctk::MouseButton::Primary, true, [100.0, 100.0], 2.0, mods, at(100));
        let mut drag = event(WebPointerKind::Move, 1, "mouse", 1, 116.0);
        drag.coalesced = [([120.0, 140.0], 104.0), ([140.0, 100.0], 110.0), ([300.0, 300.0], 116.0)]
            .map(|(client, ms)| raw_sample(1, "mouse", client, 1, 0.5, ms)).to_vec();
        norm.route_mouse_drag(&mut shell, &drag, mods, MouseButtons(1));
        shell.mouse_button(ctk::MouseButton::Primary, false, [300.0, 300.0], 2.0, mods, at(120));
        let mut drawn = content.0.lock().unwrap().clone();
        drawn.dedup();
        assert_eq!(drawn, ["mouse Down [200.0, 200.0]", "mouse Move [240.0, 280.0]", "mouse Move [280.0, 200.0]", "mouse Move [600.0, 600.0]", "mouse Up [600.0, 600.0]"]);
    }

    #[test]
    fn a_stroke_drawn_with_a_held_side_button_starts_and_ends_with_the_tip() {
        for (button, bit, held) in [(2, 2, PressButton::Middle), (1, 4, PressButton::Secondary)] {
            let (mut norm, (mut shell, content, ui_rx)) = (pen_normalizer(), shell());
            let mut captures = Vec::new();
            let mut pen = |kind, button, buttons, pressure, ms| {
                let mut event = event(kind, 1, "pen", buttons, ms);
                (event.sample.button, event.sample.pressure) = (button, pressure);
                captures.extend(norm.route_pen(&mut shell, &event, KeyModifiers::default()));
            };
            pen(WebPointerKind::Move, -1, 0, 0.0, 100.0);
            pen(WebPointerKind::Down, button, bit, 0.0, 110.0);
            pen(WebPointerKind::Move, 0, bit | 1, 0.5, 120.0);
            pen(WebPointerKind::Move, -1, bit | 1, 0.5, 130.0);
            pen(WebPointerKind::Move, 0, bit, 0.0, 140.0);
            pen(WebPointerKind::Up, button, 0, 0.0, 150.0);
            assert_eq!(captures, [1], "only the tip captures the pointer");
            assert_eq!(*content.0.lock().unwrap(), ["pen 1 [Hover]", "pen 1 [Hover]", "pen 1 [Down]", "pen 1 [Move]", "pen 1 [Up]", "pen 1 [Hover]"]);
            let buttons: Vec<_> = ui_rx.try_iter().filter_map(|msg| match msg {
                ctk_runtime::state::ShellUiMsg::PenButton { button, .. } => Some(button),
                _ => None,
            }).collect();
            assert_eq!(buttons, [held, PressButton::Primary], "the press and the release reach the app once each");
        }
    }

    #[test]
    fn the_last_finger_lift_ends_a_pencil_hover_whose_end_safari_withheld_during_the_touch() {
        let (mut norm, (mut shell, _, ui_rx)) = (pen_normalizer(), shell());
        open_menu(&mut shell, 3);
        pen(&mut norm, &mut shell, WebPointerKind::Move, 0, 100.0);
        assert!(dismissed(&ui_rx).is_empty());
        press(&mut norm, &mut shell, 2, 200.0);
        assert!(dismissed(&ui_rx).is_empty(), "a palm landing while the pencil hovers keeps the menu open");
        press(&mut norm, &mut shell, 3, 1_400.0);
        assert_eq!(dismissed(&ui_rx), [3], "a finger closes the menu after the pencil left hover range during the last touch");

        open_menu(&mut shell, 4);
        pen(&mut norm, &mut shell, WebPointerKind::Move, 0, 1_500.0);
        assert!(dismissed(&ui_rx).is_empty());
        press(&mut norm, &mut shell, 4, 1_600.0);
        assert!(dismissed(&ui_rx).is_empty(), "a pencil hover reported after the lift rejects the next palm");
        pen(&mut norm, &mut shell, WebPointerKind::Leave, 0, 1_700.0);
        assert!(dismissed(&ui_rx).is_empty());
        press(&mut norm, &mut shell, 5, 2_800.0);
        assert_eq!(dismissed(&ui_rx), [4]);
    }

    #[test]
    fn a_palm_lifting_during_a_pen_stroke_never_ends_the_pen_and_a_later_withheld_hover_still_ends_on_the_last_lift() {
        let (mut norm, (mut shell, content, ui_rx)) = (pen_normalizer(), shell());
        pen(&mut norm, &mut shell, WebPointerKind::Move, 0, 100.0);
        pen(&mut norm, &mut shell, WebPointerKind::Down, 1, 110.0);
        pen(&mut norm, &mut shell, WebPointerKind::Move, 1, 120.0);
        press(&mut norm, &mut shell, 2, 130.0);
        touch(&mut norm, &mut shell, WebPointerKind::Down, 3, 150.0);
        pen(&mut norm, &mut shell, WebPointerKind::Move, 1, 160.0);
        touch(&mut norm, &mut shell, WebPointerKind::Up, 3, 170.0);
        pen(&mut norm, &mut shell, WebPointerKind::Up, 0, 180.0);
        assert_eq!(*content.0.lock().unwrap(), ["pen 1 [Hover]", "pen 1 [Down]", "pen 1 [Move]", "pen 1 [Move]", "pen 1 [Up]"],
            "palms landing and lifting during the stroke stay rejected and the stroke ends only with its own lift");

        open_menu(&mut shell, 3);
        pen(&mut norm, &mut shell, WebPointerKind::Move, 0, 200.0);
        press(&mut norm, &mut shell, 4, 300.0);
        assert!(dismissed(&ui_rx).is_empty(), "a palm landing while the pencil hovers keeps the menu open");
        press(&mut norm, &mut shell, 5, 1_400.0);
        assert_eq!(dismissed(&ui_rx), [3], "a finger closes the menu after the pencil left hover range during the last touch");
    }

    #[test]
    fn touch_normalization_uses_client_origin_and_filters_mismatched_and_backwards_coalesced() {
        let mut norm = pen_normalizer();
        let event = RawWebPointerEvent {
            kind: WebPointerKind::Move,
            sample: raw_sample(11, "touch", [310.0, 274.0], 1, 0.5, 5020.0),
            root_origin_xy: [10.0, 74.0],
            scale: 2.0,
            coalesced: vec![
                raw_sample(11, "touch", [300.0, 274.0], 1, 0.5, 5016.0),
                raw_sample(12, "touch", [900.0, 900.0], 1, 0.5, 5017.0),
                raw_sample(11, "pen", [900.0, 900.0], 1, 0.5, 5018.0),
                raw_sample(11, "touch", [800.0, 800.0], 1, 0.5, 5010.0),
                raw_sample(11, "touch", [310.0, 274.0], 1, 0.5, 5020.0),
            ],
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(5021.0).unwrap(),
        };
        let samples = norm.normalize_contact(&event);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].position_logical, [290.0, 200.0]);
        assert_eq!(samples[1].position_logical, [300.0, 200.0]);
        assert!(samples[1].event_ns >= samples[0].event_ns);
    }

    #[test]
    fn touch_hold_timestamps_stay_monotonic_across_jitter_and_lagging_browser_clocks() {
        use ctk::{
            BuildInputs, Component, ComponentInput, Components, GestureOffers, OwnedHits, PaintCtx, PointerEvent,
            PointerSource, RoutedHit, Update, WindowShell, dispatch_pointer_event, dispatch_timers,
        };
        use ctk_scene::Rect;

        #[derive(Default)]
        struct Tile {
            long_presses: usize,
        }
        impl Component for Tile {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();

            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> ctk::LeafOffers {
                (GestureOffers::TAP | GestureOffers::HOLD_DRAG).into()
            }
            fn handle(
                &mut self,
                _: &mut (),
                _: Option<&RoutedHit<u8, u8>>,
                _: Rect,
                input: ComponentInput<'_, u8, u8>,
            ) -> Update<()> {
                match input {
                    ComponentInput::LongPress(_) => {
                        self.long_presses += 1;
                        Update::consumed()
                    }
                    _ => Update::ignored(),
                }
            }
        }

        let mut norm = pen_normalizer();
        let receipt_down = checked_event_ns(10_000.0).unwrap();
        let down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(7, "touch", [100.0, 100.0], 1, 0.5, 10_000.5),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: receipt_down,
        };
        let down_samples = norm.normalize_contact(&down);
        assert_eq!(down_samples.len(), 1);
        assert_eq!(down_samples[0].event_ns, receipt_down);

        let move_backwards = RawWebPointerEvent {
            kind: WebPointerKind::Move,
            sample: raw_sample(7, "touch", [100.2, 100.1], 1, 0.5, 9_999.8),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: vec![raw_sample(7, "touch", [100.1, 100.0], 1, 0.5, 9_999.5)],
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_004.0).unwrap(),
        };
        let move_samples = norm.normalize_contact(&move_backwards);
        assert_eq!(move_samples.len(), 1);
        assert!(move_samples[0].event_ns >= down_samples[0].event_ns);

        let move_mixed_coalesced = RawWebPointerEvent {
            kind: WebPointerKind::Move,
            sample: raw_sample(7, "touch", [100.3, 100.2], 1, 0.5, 10_008.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: vec![
                raw_sample(7, "touch", [100.2, 100.1], 1, 0.5, 9_999.9),
                raw_sample(7, "touch", [100.3, 100.2], 1, 0.5, 10_008.0),
            ],
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_009.0).unwrap(),
        };
        let mixed_samples = norm.normalize_contact(&move_mixed_coalesced);
        assert_eq!(mixed_samples.len(), 1);
        assert_eq!(mixed_samples[0].event_ns, checked_event_ns(10_008.0).unwrap());

        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Tile::default());
        let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 200.0, 200.0), true, None, 1, 1);
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        for s in down_samples.into_iter().chain(move_samples).chain(mixed_samples) {
            let ev = PointerEvent::from_source(
                PointerSource::Touch { id: s.pointer_id as u64 },
                s.phase,
                s.position_logical,
                [400.0, 800.0],
                s.receipt_ns,
            )
            .with_device_ns(s.event_ns);
            let press = hits.resolve_press(ev.pos, &[], Some(ev.source));
            let _ = dispatch_pointer_event(&mut comps, press, &mut shell, ev, |_, _, _, _, _| false, |_, _| ());
        }
        let deadline = shell.next_timer_ns(&comps).expect("hold deadline must survive skewed move timestamps");
        assert_eq!(deadline, receipt_down + ctk::LONG_PRESS_NS);
        let tip = ctk::TooltipCatalog::tooltip_style(
            &ctk::DefaultTheme::dark(),
            ctk::DefaultClass,
            ctk::SurfaceTone::Opaque,
        );
        let _ = dispatch_timers(&mut comps, &mut shell, deadline, &tip, |_| ());
        assert_eq!(comps.iter().next().unwrap().long_presses, 1);

        let zero_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(8, "touch", [50.0, 50.0], 1, 0.5, 0.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(800.0).unwrap(),
        };
        let zero_samples = norm.normalize_contact(&zero_down);
        assert_eq!(zero_samples[0].event_ns, checked_event_ns(800.0).unwrap());

        let foreign_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(9, "touch", [50.0, 50.0], 1, 0.5, 1_700_000_000_000.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_000.0).unwrap(),
        };
        let foreign_samples = norm.normalize_contact(&foreign_down);
        assert_eq!(foreign_samples[0].event_ns, checked_event_ns(10_000.0).unwrap());
    }

    #[test]
    fn web_touch_normalization_preserves_valid_lagged_event_times_and_coalesced_motion() {
        use ctk::{
            BuildInputs, Component, ComponentInput, Components, GestureOffers, OwnedHits, PaintCtx, PointerEvent,
            PointerSource, RoutedHit, Update, WindowShell, button_pointer_update, dispatch_pointer_event,
        };
        use ctk_scene::Rect;

        #[derive(Default)]
        struct Tile {
            long_presses: usize,
            taps: usize,
        }
        impl Component for Tile {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();

            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> ctk::LeafOffers {
                (GestureOffers::TAP | GestureOffers::HOLD_DRAG).into()
            }
            fn handle(
                &mut self,
                _: &mut (),
                _: Option<&RoutedHit<u8, u8>>,
                _: Rect,
                input: ComponentInput<'_, u8, u8>,
            ) -> Update<()> {
                match input {
                    ComponentInput::LongPress(_) => {
                        self.long_presses += 1;
                        Update::consumed()
                    }
                    ComponentInput::Pointer(ev, _) => button_pointer_update(ev, || {
                        self.taps += 1;
                        Update::consumed()
                    }),
                    _ => Update::ignored(),
                }
            }
        }

        let dispatch_samples = |samples: Vec<WebTouchSample>| -> (usize, usize) {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Tile::default());
            let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
            hits.push(Rect::new(0.0, 0.0, 200.0, 200.0), true, None, 1, 1);
            let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
            for s in samples {
                let ev = PointerEvent::from_source(
                    PointerSource::Touch { id: s.pointer_id as u64 },
                    s.phase,
                    s.position_logical,
                    [400.0, 800.0],
                    s.receipt_ns,
                )
                .with_device_ns(s.event_ns);
                let press = hits.resolve_press(ev.pos, &[], Some(ev.source));
            let _ = dispatch_pointer_event(&mut comps, press, &mut shell, ev, |_, _, _, _, _| false, |_, _| ());
            }
            let tile = comps.iter().next().unwrap();
            (tile.long_presses, tile.taps)
        };

        let mut norm = pen_normalizer();
        let lagged_tap_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(1, "touch", [100.0, 100.0], 1, 0.5, 10_000.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_000.0).unwrap(),
        };
        let lagged_tap_up = RawWebPointerEvent {
            kind: WebPointerKind::Up,
            sample: raw_sample(1, "touch", [100.0, 100.0], 0, 0.0, 10_200.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_510.0).unwrap(),
        };
        let tap_down_s = norm.normalize_contact(&lagged_tap_down);
        let tap_up_s = norm.normalize_contact(&lagged_tap_up);
        assert_eq!(tap_up_s[0].event_ns - tap_down_s[0].event_ns, 200_000_000);
        let (lp, taps) = dispatch_samples(tap_down_s.into_iter().chain(tap_up_s).collect());
        assert_eq!((lp, taps), (0, 1));

        let scroll_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(2, "touch", [100.0, 100.0], 1, 0.5, 10_000.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_000.0).unwrap(),
        };
        let scroll_move = RawWebPointerEvent {
            kind: WebPointerKind::Move,
            sample: raw_sample(2, "touch", [100.0, 140.0], 1, 0.5, 10_200.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: vec![
                raw_sample(2, "touch", [100.0, 120.0], 1, 0.5, 10_150.0),
                raw_sample(2, "touch", [100.0, 140.0], 1, 0.5, 10_200.0),
            ],
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_510.0).unwrap(),
        };
        let scroll_down_s = norm.normalize_contact(&scroll_down);
        let scroll_move_s = norm.normalize_contact(&scroll_move);
        assert_eq!(scroll_move_s.len(), 2);
        assert_eq!(scroll_move_s[0].event_ns, checked_event_ns(10_150.0).unwrap());
        assert_eq!(scroll_move_s[1].event_ns, checked_event_ns(10_200.0).unwrap());
        let (lp, _) = dispatch_samples(scroll_down_s.into_iter().chain(scroll_move_s).collect());
        assert_eq!(lp, 0);

        let delayed_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(3, "touch", [100.0, 100.0], 1, 0.5, 10_000.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_300.0).unwrap(),
        };
        let prompt_up = RawWebPointerEvent {
            kind: WebPointerKind::Up,
            sample: raw_sample(3, "touch", [100.0, 100.0], 0, 0.0, 10_501.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(10_501.0).unwrap(),
        };
        let delayed_down_s = norm.normalize_contact(&delayed_down);
        let prompt_up_s = norm.normalize_contact(&prompt_up);
        assert_eq!(prompt_up_s[0].event_ns - delayed_down_s[0].event_ns, 501_000_000);
        let (lp, taps) = dispatch_samples(delayed_down_s.into_iter().chain(prompt_up_s).collect());
        assert_eq!((lp, taps), (1, 0));

        let android_down = RawWebPointerEvent {
            kind: WebPointerKind::Down,
            sample: raw_sample(4, "touch", [100.0, 100.0], 1, 0.5, 20_000.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(20_250.0).unwrap(),
        };
        let android_up = RawWebPointerEvent {
            kind: WebPointerKind::Up,
            sample: raw_sample(4, "touch", [100.0, 100.0], 0, 0.0, 20_401.0),
            root_origin_xy: [0.0, 0.0],
            scale: 2.0,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            receipt_ns: checked_event_ns(20_401.0).unwrap(),
        };
        let android_down_s = norm.normalize_contact(&android_down);
        let android_up_s = norm.normalize_contact(&android_up);
        assert_eq!(android_up_s[0].event_ns - android_down_s[0].event_ns, 401_000_000);
        let (lp, taps) = dispatch_samples(android_down_s.into_iter().chain(android_up_s).collect());
        assert_eq!((lp, taps), (1, 0));
    }
}
