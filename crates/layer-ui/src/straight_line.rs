use super::*;
use layer_core::Point;
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

const STRAIGHT_LINE_SPEED_PX_PER_SEC: f64 = 500.0;

#[derive(Clone, Copy)]
struct ActiveLine {
    device_id: u64,
    tool: ToolKind,
    start_doc: Point,
    end_doc: Point,
    peak_pressure: f32,
    sample: PenEvent,
}

#[derive(Default)]
pub(super) struct StraightLineState {
    owner: u64,
    pub(super) history: Vec<(u64, Point)>,
    pending: Option<(u64, Point)>,
    active: Option<ActiveLine>,
    cancelled: Option<(u64, PointerKind)>,
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn can_draw_straight_line(&self) -> bool {
        let tool = self.interaction.hold_base.map_or(self.layer_interaction.tool, |c| c.canvas);
        Self::draws_with_brush(tool) && !self.cropping() && !self.operation.active()
    }

    pub(super) fn straight_line_active(&self) -> bool {
        self.straight_line.active.is_some()
    }

    fn sync_straight_line_owner(&mut self) {
        let owner = self.engine.document().owner;
        if self.straight_line.owner != owner {
            self.straight_line = StraightLineState { owner, ..Default::default() };
        }
    }

    pub(super) fn last_stroke_end(&self) -> Option<Point> {
        if self.straight_line.owner != self.engine.document().owner {
            return None;
        }
        if let Some((_, end)) = self.straight_line.pending {
            return Some(end);
        }
        self.straight_line
            .history
            .iter()
            .rev()
            .find(|(cp, _)| self.engine.history_reaches(*cp))
            .map(|(_, point)| *point)
    }

    pub(super) fn note_stroke_up(&mut self, checkpoint_before: u64, end_doc: Point) {
        self.sync_straight_line_owner();
        let current = self.engine.checkpoint();
        if current != checkpoint_before {
            self.straight_line.pending = None;
            self.record_straight_line_end(current, end_doc);
        } else if self.stroke_lifecycle() != StrokeLifecycle::Idle {
            self.straight_line.pending = Some((checkpoint_before, end_doc));
        }
    }

    pub(super) fn settle_straight_line_history(&mut self) {
        self.sync_straight_line_owner();
        let Some((before, end)) = self.straight_line.pending else { return };
        let current = self.engine.checkpoint();
        if current != before {
            self.straight_line.pending = None;
            self.record_straight_line_end(current, end);
        } else if self.stroke_lifecycle() == StrokeLifecycle::Idle {
            self.straight_line.pending = None;
        }
    }

    fn record_straight_line_end(&mut self, checkpoint: u64, end: Point) {
        self.straight_line.history.retain(|(cp, _)| self.engine.history_contains(*cp));
        self.straight_line.history.push((checkpoint, end));
    }

    pub(super) fn cancel_straight_line(&mut self, discard_contact: bool) -> bool {
        let Some(active) = self.straight_line.active.take() else { return false };
        if discard_contact {
            self.straight_line.cancelled = Some((active.device_id, PointerKind::from(active.tool)));
        }
        true
    }

    pub(super) fn append_straight_line_overlay(&self, segments: &mut Vec<layer_render::CursorSegment>) {
        let transform = self.document_to_logical();
        let (from, to) = if let Some(active) = self.straight_line.active {
            (transform(active.start_doc), transform(active.end_doc))
        } else if self.navigation_mode() == Some(NavigationMode::StraightLine)
            && self.canvas_idle()
            && !self.interaction.facts.popup_open
            && !self.state.settings_open
            && let Some(start) = self.last_stroke_end()
            && let Some(hover) = self.cursor.event
        {
            let scale = self.surface_scale();
            (transform(start), [hover.surface_position.x / scale, hover.surface_position.y / scale])
        } else {
            return;
        };
        if (to[0] - from[0]).hypot(to[1] - from[1]) > 0.5 {
            segments.push(layer_render::CursorSegment { from, to, distance: 0., marker: 0., scale: 1. });
        }
    }

    pub(super) fn straight_line_pen(&mut self, event: PenEvent) -> bool {
        self.settle_straight_line_history();
        let key = (event.device_id, PointerKind::from(event.tool));
        if self.straight_line.cancelled == Some(key) {
            if event.phase == PenPhase::Down && !event.flags.contains(SampleFlags::PREDICTED) {
                self.straight_line.cancelled = None;
            } else {
                if !event.flags.contains(SampleFlags::PREDICTED)
                    && matches!(event.phase, PenPhase::Up | PenPhase::Cancel)
                {
                    self.straight_line.cancelled = None;
                }
                return true;
            }
        }
        if let Some(active) = &mut self.straight_line.active {
            if (active.device_id, PointerKind::from(active.tool)) != key {
                return false;
            }
            if event.flags.contains(SampleFlags::PREDICTED) || event.flags.contains(SampleFlags::CORRECTION) {
                return true;
            }
            let doc_pos = self.state.camera.input_transform().map(event.surface_position);
            let pressure = if event.tool.is_pen() { event.pressure.clamp(0., 1.) } else { 1.0 };
            match event.phase {
                PenPhase::Move => {
                    if doc_pos.x.is_finite() && doc_pos.y.is_finite() {
                        active.end_doc = doc_pos;
                    }
                    active.peak_pressure = active.peak_pressure.max(pressure);
                    active.sample = event;
                }
                PenPhase::Up => {
                    let mut finished = self.straight_line.active.take().unwrap();
                    if doc_pos.x.is_finite() && doc_pos.y.is_finite() {
                        finished.end_doc = doc_pos;
                    }
                    if event.tool.is_pen() && event.pressure > 0. {
                        finished.peak_pressure = finished.peak_pressure.max(pressure);
                    }
                    finished.sample.timestamp_ns = event.timestamp_ns;
                    finished.sample.sequence = event.sequence;
                    self.emit_straight_line(finished);
                }
                PenPhase::Cancel => {
                    self.straight_line.active = None;
                }
                PenPhase::Down => {
                    self.straight_line.active = None;
                    return false;
                }
                PenPhase::Hover => {}
            }
            return true;
        }
        if event.phase != PenPhase::Down
            || event.flags.contains(SampleFlags::PREDICTED)
            || event.flags.contains(SampleFlags::CORRECTION)
            || self.navigation_mode() != Some(NavigationMode::StraightLine)
            || !self.can_draw_straight_line()
            || self.stroke_contact_held()
            || self.rendering_suspended
            || self.content_bounds.baking()
            || self.workspace_transition
            || self.workspace_read_only()
            || self.filter_trial.is_some()
            || self.eyedropper.picking.previous.is_some()
        {
            return false;
        }
        let press_doc = self.state.camera.input_transform().map(event.surface_position);
        if !press_doc.x.is_finite() || !press_doc.y.is_finite() {
            return false;
        }
        let start_doc = self.last_stroke_end().unwrap_or(press_doc);
        let peak_pressure = if event.tool.is_pen() { event.pressure.clamp(0., 1.) } else { 1.0 };
        self.straight_line.active = Some(ActiveLine {
            device_id: event.device_id,
            tool: event.tool,
            start_doc,
            end_doc: press_doc,
            peak_pressure,
            sample: event,
        });
        true
    }

    fn emit_straight_line(&mut self, line: ActiveLine) {
        let to_surface = layer_core::Affine(self.state.camera.document_to_surface());
        let start = to_surface.map(line.start_doc);
        let end = to_surface.map(line.end_doc);
        if ![start.x, start.y, end.x, end.y].into_iter().all(f32::is_finite) {
            return;
        }
        let kept = SampleFlags(
            SampleFlags::PRIMARY.0
                | SampleFlags::EXACT.0
                | (line.sample.flags.0
                    & (SampleFlags::MEASURED_TILT.0 | SampleFlags::BARREL_TWIST.0 | SampleFlags::INVERTED.0)),
        );
        let base = PenEvent {
            view_revision: self.state.camera.revision,
            pressure: line.peak_pressure,
            flags: kept,
            ..line.sample
        };
        let doc_len = f64::from(line.end_doc.x - line.start_doc.x).hypot(f64::from(line.end_doc.y - line.start_doc.y));
        let surface_len = (end.x - start.x).hypot(end.y - start.y);
        if doc_len <= 1e-4 || surface_len <= 1e-4 {
            self.admit_pen(PenEvent { phase: PenPhase::Down, surface_position: start, ..base });
            self.admit_pen(PenEvent {
                phase: PenPhase::Up,
                sequence: base.sequence.wrapping_add(1),
                surface_position: end,
                ..base
            });
            return;
        }
        let duration_ns = ((doc_len / STRAIGHT_LINE_SPEED_PX_PER_SEC) * 1e9).round().max(1_000.0) as u64;
        let steps = (duration_ns / 20_000_000).clamp(1, 256);
        let start_ns = if base.timestamp_ns >= duration_ns {
            base.timestamp_ns - duration_ns
        } else {
            base.timestamp_ns
        };
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == steps {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let offset_ns = (u128::from(duration_ns) * u128::from(i) / u128::from(steps)) as u64;
            let surface_position = if i == 0 {
                start
            } else if i == steps {
                end
            } else {
                Point { x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t }
            };
            self.admit_pen(PenEvent {
                phase,
                sequence: base.sequence.wrapping_add(i),
                timestamp_ns: start_ns.saturating_add(offset_ns),
                surface_position,
                ..base
            });
        }
    }
}
