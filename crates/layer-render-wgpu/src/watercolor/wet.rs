use super::{BrushRecordInit, CellPitch, CoarseForce, Dab, Phase, Timeline, WetLayer, BRUSH_SLOTS, CELL_PIXELS, SAMPLES, TILE_PIXELS};
use crate::{frame_demand::{Input, Outstanding}, submission::CommandEncoder, GpuRasterError, PipelineDevice};
use layer_core::{raster::{RasterIdentity, RasterRevision}, Point, SourceTarget, StrokeId, Symmetry, SymmetryCopy, WatercolorTip};
use layer_render::{DabBatch, DabBatchKind, DabStyle, FramePacket, WetStatus};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc, OnceLock, Weak};

const SETTLE: f32 = 0.05;
const SETTLED_PAPER: u64 = 180;
pub(crate) const FORCED_PAPER: u64 = 20 * 360;
const LOOKAHEAD_NS: u64 = 4_000_000;
pub(crate) const QUIET_REPEAT: std::time::Duration = std::time::Duration::from_secs(2);
const BORDERS: [[i64; 2]; 8] = [[1, 0], [0, 1], [-1, 0], [0, -1], [1, 1], [-1, 1], [-1, -1], [1, -1]];
pub(crate) const EPSILON: f32 = 1. / 512.;
pub(crate) const STALEST: u64 = 8;
const FIRST_BUDGET: usize = 12;
const FEWEST_WRITES: usize = 2;
const MOST_WRITES: usize = 36;
const MIN_TICKS_PER_SECOND: u64 = 20;
const RATE_FRAMES: u32 = 8;
const TIMED_FRAMES: usize = 8;
const STEP_SAMPLE_INTERVAL: u64 = 8;
const EMA_ALPHA: f64 = 0.25;
const DWELL_RADIUS_CELLS: f32 = 1.;
const DWELL_FULL_SECONDS: f32 = 0.05;
const DEFAULT_SAMPLE_DT: f32 = 1.0 / 240.0;
pub(crate) const PAGE_BYTES: u64 = (TILE_PIXELS * TILE_PIXELS * 16) as u64;

pub(crate) fn simulated(batch: &DabBatch) -> bool {
    batch.style.simulates_watercolor() && matches!(batch.target, SourceTarget::Paint(_)) && !matches!(batch.kind, DabBatchKind::RasterOperation(_))
}

pub(crate) fn painting<'a>(packet: FramePacket<'a>) -> impl Iterator<Item = &'a DabBatch> {
    packet.dab_batches.iter().filter(|batch| batch.kind == DabBatchKind::Persistent && simulated(batch))
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn new(seed: u64) -> Self { Self(seed) }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / 16_777_216.0)
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

fn tip_shape_code(tip: WatercolorTip) -> u32 {
    match tip {
        WatercolorTip::Round => 0,
        WatercolorTip::Flat => 1,
        WatercolorTip::Mop => 2,
        WatercolorTip::Rigger => 3,
        WatercolorTip::Filbert => 4,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LastPatch {
    pub centre: [f32; 2],
    pub axis: [f32; 2],
    pub width: f32,
    pub length: f32,
    pub elong: f32,
    pub reach: f32,
    pub bend: [f32; 2],
    pub speed: f32,
    pub pressure: f32,
    pub absorbance: [f32; 3],
    pub pitch: CellPitch,
}

impl LastPatch {
    fn placed(self, copy: SymmetryCopy) -> Self {
        Self { centre: placed_cell(copy, self.centre), axis: copy.vector(self.axis), bend: copy.vector(self.bend), ..self }
    }
}

pub(crate) fn placed_cell(copy: SymmetryCopy, [x, y]: [f32; 2]) -> [f32; 2] {
    let placed = copy.point(Point { x, y });
    [placed.x, placed.y]
}

#[derive(Clone, Debug)]
pub(crate) struct StrokeRecord {
    pub slots: Vec<u32>,
    guide: Option<Symmetry>,
    pub pitch: CellPitch,
    pub r_cells: f32,
    pub tip_shape: u32,
    pub ridge_k: f32,
    pub shear_k: f32,
    live_hardness: bool,
    last_tip: Option<[f32; 2]>,
    film_frame: Option<u64>,
    velocity: [f32; 2],
    untimed_motion: [f32; 2],
    last_drag: Option<CoarseForce>,
    bend: [f32; 2],
    axis: [f32; 2],
    motion_axis: [f32; 2],
    lean_turn: f32,
    reach: f32,
    travel: f32,
    turn_bias: f32,
    peak: f32,
    last_pressure: f32,
    anchor: Option<[f32; 2]>,
    pub dwell_s: f32,
    p_prev: f32,
    pub last_patch: Option<LastPatch>,
    span: Option<Span>,
}

impl StrokeRecord {
    pub(crate) fn open(first_dab: &layer_render::Dab, style: &DabStyle, pitch: CellPitch) -> (Self, BrushRecordInit, [f32; 2]) {
        let cell_px = pitch.cell_pixels() as f32;
        let scale = pitch.scale_f32();
        let tip = [first_dab.center.x / cell_px - 0.5, first_dab.center.y / cell_px - 0.5];
        let r_cells = (style.diameter / (2.0 * cell_px)).max(0.25 / scale);
        let water_load = style.transport.as_ref().map_or(0.86, |t| t.water_load).clamp(0.0, 2.0);
        let cap_factor = style.transport.as_ref().map_or(1.0, |t| t.capacity).max(0.01);
        let pull_scale = style.transport.as_ref().map_or(1.0, |t| t.pull_scale);
        let pull = ((0.6 + 1.8 * style.wet_mix.pull) * pull_scale).max(0.0);
        let round_wash_radius = 8.0 / scale;
        let capillary_length = round_wash_radius * (1.0 - r_cells / round_wash_radius).max(0.0).powi(2);
        let capacity = 90.0 * r_cells * (r_cells + capillary_length) * cap_factor;
        let wb = water_load.min(1.05) * capacity;
        let vt = 3.0 * r_cells * r_cells;
        let sharpness = 1.5 + 2.5 * first_dab.hardness.clamp(0.0, 1.0);
        let char_k = style.contact.map_or(1.0, |c| c.fiber_strength / 0.25);
        let fibers = style.contact.map_or(14.0, |c| c.fibers);
        let edge_rough = style.contact.map_or(0.2, |c| c.edge_roughness);
        let edge_scale = style.contact.map_or(6.0, |c| (c.resolved_edge_scale(style.diameter) / CELL_PIXELS as f32).max(0.5));
        let ridge_k = style.contact.map_or(1.0, |c| c.ridge);
        let shear_k = style.contact.map_or(1.0, |c| c.hair_drag);
        let tip_shape = tip_shape_code(style.watercolor_tip);
        let seed_tip = if scale == 1.0 { tip } else { tip.map(|v| (v + 0.5) * scale - 0.5) };
        let seed_val = (seed_tip[0].abs() * 131.0 + seed_tip[1].abs() * 17.0 + (r_cells * scale) * 7.0).floor().max(0.0) as u64;
        let mut rng = SplitMix64::new(seed_val);
        let char_seed = rng.range(0.0, 100.0);
        let plough_seed = rng.range(0.0, 100.0);
        let dry_seed = rng.range(0.0, 100.0);
        let mut tr_c = [0.0f32; 6];
        let mut tr_g = [0.0f32; 6];
        let mut tr_p = [0.0f32; 6];
        for k in 0..6 {
            tr_c[k] = rng.range(-0.9, 0.9);
            tr_g[k] = rng.range(0.5, 1.0);
            tr_p[k] = rng.range(0.0, std::f32::consts::TAU);
        }
        let tip_stock = if wb > 1e-9 { [vt, vt, vt, 0.0] } else { [0.0; 4] };
        let guide = style.symmetry.map(|symmetry| {
            let [x, y] = [symmetry.guide.center.x, symmetry.guide.center.y].map(|v| v / cell_px - 0.5);
            Symmetry { center: Point { x, y }, ..symmetry.guide }
        });
        let init = BrushRecordInit {
            wp: [wb, 0.0, 0.0, 0.0],
            tip_cap: [0.0, 0.0, 0.0, capacity],
            phys: [r_cells, pull, 0.0, sharpness],
            char_p: [char_k, fibers, edge_rough, edge_scale],
            dyn_p: [ridge_k, shear_k, char_seed, plough_seed],
            aux_p: [dry_seed, 0.0, tip_shape as f32, 0.0],
            tr_c03: [tr_c[0], tr_c[1], tr_c[2], tr_c[3]],
            tr_g03: [tr_g[0], tr_g[1], tr_g[2], tr_g[3]],
            tr_p03: [tr_p[0], tr_p[1], tr_p[2], tr_p[3]],
            tr_45_a: [tr_c[4], tr_c[5], tr_g[4], tr_g[5]],
            tr_45_b: [tr_p[4], tr_p[5], 1.0, 0.0],
            stock: [wb, wb, wb, 0.0],
            tip_stock,
            guide: crate::symmetry_words(guide),
        };
        let record = Self {
            slots: Vec::new(),
            guide,
            pitch,
            r_cells,
            tip_shape,
            ridge_k,
            shear_k,
            live_hardness: first_dab.live.wash_tip & layer_core::StrokeInkTip::HARDNESS != 0,
            last_tip: None,
            film_frame: None,
            velocity: [0.0; 2],
            untimed_motion: [0.0; 2],
            last_drag: None,
            bend: [0.0; 2],
            axis: [1.0, 0.0],
            motion_axis: first_dab.rotation,
            lean_turn: 0.,
            reach: 0.0,
            travel: 0.0,
            turn_bias: 0.0,
            peak: 0.0,
            last_pressure: 0.0,
            anchor: None,
            dwell_s: 0.0,
            p_prev: 0.0,
            last_patch: None,
            span: None,
        };
        (record, init, tip)
    }

    pub(crate) fn advance(&mut self, dab: &layer_render::Dab, style: &DabStyle) -> Option<(Dab, Option<CoarseForce>)> {
        let p = dab.contact[0].clamp(0.0, 1.0);
        if p <= 0.0 || dab.flow <= 0.0 { return None; }
        let cell_px = self.pitch.cell_pixels() as f32;
        let scale = self.pitch.scale_f32();
        let r_cells = if dab.live.size_scale == 1.0 {
            self.r_cells
        } else {
            (style.diameter * dab.live.size_scale / (2.0 * cell_px)).max(0.25 / scale)
        };
        let tip = [dab.center.x / cell_px - 0.5, dab.center.y / cell_px - 0.5];
        let first_pose = self.last_tip.is_none();
        let elapsed = dab.previous_contact[0];
        let dt_s = if elapsed.is_finite() && elapsed > 0.0 { elapsed } else if first_pose { DEFAULT_SAMPLE_DT } else { 0.0 };
        let dt_samples = dt_s * 240.0;
        let disp = match self.last_tip {
            Some(last) => [tip[0] - last[0], tip[1] - last[1]],
            None => [dab.motion[0] / cell_px, dab.motion[1] / cell_px],
        };
        self.last_tip = Some(tip);
        let sweep = if first_pose { [0.; 2] } else { dab.motion.map(|v| v / cell_px) };
        for (pending, distance) in self.untimed_motion.iter_mut().zip(disp) { *pending += distance; }
        if dt_samples > 0.0 {
            let v_alpha = 1.0 - 0.6_f32.powf(dt_samples);
            for (velocity, distance) in self.velocity.iter_mut().zip(std::mem::take(&mut self.untimed_motion)) {
                *velocity += v_alpha * (distance / dt_samples - *velocity);
            }
        }
        let speed = self.velocity[0].hypot(self.velocity[1]);
        let phys_speed = speed * scale;
        let moving = phys_speed > 1e-4;
        let move_dir = if moving { [self.velocity[0] / speed, self.velocity[1] / speed] } else { self.motion_axis };
        let tilt_az = dab.previous_contact[2];
        let tilt_mag = dab.previous_contact[3].clamp(0.0, 1.0);
        let (tz_s, tz_c) = tilt_az.sin_cos();
        let fade = ((tilt_mag - 0.08) / 0.32).clamp(0., 1.);
        let fade = fade * fade * (3. - 2. * fade);
        let lay = tilt_mag * fade;
        let drag_bend = 0.6 * (phys_speed / 0.5).min(1.0);
        let target = [
            -lay * tz_c + drag_bend * move_dir[0],
            -lay * tz_s + drag_bend * move_dir[1],
        ];
        let target_len = target[0].hypot(target[1]);
        let bend_len_old = self.bend[0].hypot(self.bend[1]);
        let k_base = if target_len < bend_len_old { 0.12 * (1.0 - 0.8 * p) } else { 0.12 };
        let k_bend = if first_pose { 1.0 } else { 1.0 - (1.0 - k_base).powf(dt_samples) };
        self.bend = [
            self.bend[0] + k_bend * (target[0] - self.bend[0]),
            self.bend[1] + k_bend * (target[1] - self.bend[1]),
        ];
        let bend_len = self.bend[0].hypot(self.bend[1]);
        if bend_len > 1e-4 {
            self.axis = [self.bend[0] / bend_len, self.bend[1] / bend_len];
        } else if phys_speed > 1e-4 {
            self.axis = move_dir;
        }
        let elong = bend_len.min(1.2);
        let elong_s = elong.min(1.0);
        let cross = if first_pose || !moving { 0. } else { self.motion_axis[0] * move_dir[1] - self.motion_axis[1] * move_dir[0] };
        if moving { self.motion_axis = move_dir; }
        self.turn_bias = if dt_samples > 0.0 { (20.0 * cross / dt_samples).clamp(-1.0, 1.0) } else { 0.0 };

        let min_r = 0.25 / scale;
        let dab_r = (dab.radii[0] * dab.radii[1]).sqrt() / cell_px;
        let r_base = if dab_r > 0.0 { dab_r } else { r_cells }.max(min_r);
        let round_radius = r_base * (0.25 + 0.75 * p);
        let rb = r_base * WatercolorTip::Round.half_width(p);
        let lp = rb * (0.85 + 1.1 * elong * (0.6 + 0.6 * p));
        let authored = dab.rotation[1].atan2(dab.rotation[0]);
        let angle = if !matches!(self.tip_shape, 1 | 4) || fade == 0. || style.follow_direction >= 1. {
            self.lean_turn = 0.;
            authored
        } else {
            let across = 2. * (tilt_az + std::f32::consts::FRAC_PI_2);
            let previous = if fade == 1. { 0. } else { self.lean_turn };
            let delta = across - previous;
            self.lean_turn = previous + delta.sin().atan2(delta.cos());
            authored + 0.5 * self.lean_turn * fade * (1. - style.follow_direction)
        };
        let (sy, cx) = angle.sin_cos();
        let chisel = [cx, sy];
        let normal = [-sy, cx];
        let r = if dab.radii[0] > 0.0 { dab.radii[0] / cell_px } else { r_cells }.max(min_r);
        let width = if self.tip_shape == 0 { rb } else { r * style.watercolor_tip.half_width(p) };
        let lean = [tz_c, tz_s];
        let along_normal = lay * (lean[0] * normal[0] + lean[1] * normal[1]);
        let (axis, front, half_width, offset, power) = match self.tip_shape {
            1 | 4 => {
                let flat = self.tip_shape == 1;
                let length = (if flat { 1.3 } else { 1.1 }) * r * (0.6 + 0.4 * p);
                let spread = 0.35 * r * p * along_normal.clamp(-1., 1.);
                (chisel, length, width + spread.abs(), normal.map(|v| v * spread), if flat { 4. } else { 2.5 })
            }
            2 => {
                let spread = 0.35 * r * p * lay;
                (lean, width + spread, width, lean.map(|v| v * spread), 2.)
            }
            3 => (lean, width + (1.2 * r - width) * lay, width, lean.map(|v| v * 0.8 * r * lay), 2.),
            _ => (self.axis, 0.85 * rb, rb, move_dir.map(|v| v * round_radius * 0.35 * p * drag_bend.min(elong)), 2.),
        };
        let centre = [tip[0] + offset[0], tip[1] + offset[1]];
        self.reach = (self.reach * 0.96_f32.powf(dt_samples)).max(rb).max(0.5 * (rb + lp));
        self.travel += speed * dt_samples;

        let dp = p - self.last_pressure;
        self.peak = (self.peak * 0.9_f32.powf(dt_samples)).max(p);
        self.last_pressure = p;

        let reset_anchor = match self.anchor {
            None => true,
            Some(anchor) => (tip[0] - anchor[0]).hypot(tip[1] - anchor[1]) > DWELL_RADIUS_CELLS / scale,
        };
        if reset_anchor {
            self.anchor = Some(tip);
            self.dwell_s = 0.0;
        } else if p >= self.p_prev {
            self.dwell_s += p * dt_s;
        }
        self.p_prev = p;

        let [cr, cg, cb, _] = dab.color_rgba_linear;
        let load = layer_render::watercolor_dab_load(style, dab);
        let absorbance = [cr, cg, cb].map(|c| -c.clamp((-5f32).exp(), 1.0).ln() * load);

        let round = self.tip_shape == 0;
        let back = if round { lp } else { front };
        let tip_bound = if round { (rb + 0.3 / scale).max(lp) } else if power == 2. { front.max(half_width) } else { front.hypot(half_width) };
        self.last_patch = Some(LastPatch { centre, axis, width: half_width, length: back, elong: elong_s, reach: tip_bound,
            bend: self.bend.map(|v| -v), speed: phys_speed, pressure: p, absorbance, pitch: self.pitch });
        let force_length = 0.5 * (front + back);
        let force_centre = std::array::from_fn(|i| centre[i] + 0.5 * (front - back) * axis[i]);
        let (long_axis, long, short) = if force_length >= half_width { (axis, force_length, half_width) }
            else { ([-axis[1], axis[0]], half_width, force_length) };
        let force = (dt_samples > 0.).then(|| {
            let mut f = CoarseForce::from_velocity(force_centre, short, self.velocity, dt_samples);
            f.segment = long_axis.map(|v| v * (long - short));
            f
        });
        if let Some(force) = force { self.last_drag = Some(force); }

        let bump_scale = 1.0 + 0.075 + 0.75 * style.contact.map_or(0.2, |c| c.edge_roughness).max(0.0);
        let suction_r = (2.1 * tip_bound + 0.3 / scale) * bump_scale + 1.;
        let ridge_r = if self.ridge_k > 0.0 { front.max(back).hypot(1.15 * half_width) + 1.0 } else { 0.0 };
        let tip_r = tip_bound * bump_scale + 1.;
        let distance = sweep[0].hypot(sweep[1]);
        let contact_reach_cells = tip_r.max(ridge_r);
        let opening_load = style.transport.as_ref().map_or(0.86, |t| t.water_load);
        let reach_cells = if first_pose && opening_load >= 0.5 { contact_reach_cells } else { contact_reach_cells.max(suction_r) };
        let mut release_exposure = dt_samples;
        if distance > 0.0 {
            let longitudinal = (sweep[0] * axis[0] + sweep[1] * axis[1]).abs() / distance;
            let lateral = ((sweep[1] * axis[0] - sweep[0] * axis[1]).abs() / (distance * half_width.max(min_r))).powf(power);
            let radius = |length: f32| ((longitudinal / length.max(min_r)).powf(power) + lateral).powf(-1.0 / power);
            release_exposure = release_exposure.max(8.0 * distance / (radius(front) + radius(back)));
        }
        let exchange_rate = 0.12 * dab.flow / 0.54;
        let wash_tip = dab.live.wash_tip;
        let sharpness = if self.live_hardness || wash_tip & layer_core::StrokeInkTip::HARDNESS != 0 {
            1.5 + 2.5 * dab.hardness.clamp(0.0, 1.0)
        } else { 0.0 };
        let gpu_dab = Dab {
            centre,
            axis: self.axis,
            move_dir,
            rb: half_width,
            lp: back,
            elong_s,
            pressure: p,
            speed: phys_speed,
            travel: self.travel,
            turn_bias: self.turn_bias,
            sweep,
            release_exposure: if dp < 0.0 { -release_exposure } else { release_exposure },
            p_prev: self.peak,
            exchange_rate,
            exposure: dt_samples,
            chisel: axis,
            reach_cells,
            contact_reach_cells,
            native_contact: half_width < 1.0 || (r_cells < 4.0 && half_width < 3.0),
            wash_tip,
            r_cells,
            sharpness,
            absorbance,
            pitch: self.pitch,
        };
        Some((gpu_dab, force))
    }

    pub(crate) fn admit(&mut self, dab: Dab, out: &mut Vec<Dab>) {
        if let Some(span) = &mut self.span && span.joins(&dab) {
            if span.take(dab) { out.extend(self.span.take().map(|span| span.dab)); }
            return;
        }
        out.extend(self.span.take().map(|span| span.dab));
        match Span::open(dab) {
            Some(span) => self.span = Some(span),
            None => out.push(dab),
        }
    }

    pub(crate) fn release(&mut self, out: &mut Vec<Dab>) { out.extend(self.span.take().map(|span| span.dab)); }

    fn held_drags(&self) -> impl Iterator<Item = CoarseForce> + '_ {
        self.last_drag.map(|pose| CoarseForce { segment: pose.segment, ..CoarseForce::from_velocity(pose.center, pose.radius, [0.; 2], 4.) })
            .into_iter().flat_map(|drag| self.copies().map(move |copy| drag.placed(copy)))
    }

    fn copies(&self) -> impl Iterator<Item = SymmetryCopy> + use<> {
        std::iter::once(SymmetryCopy::IDENTITY).chain(self.guide.into_iter().flat_map(|guide| guide.copies().skip(1)))
    }

    fn placed_dabs(&self, dabs: &[Dab]) -> Vec<Dab> {
        self.copies().flat_map(|copy| dabs.iter().map(move |dab| dab.placed(copy))).collect()
    }

    fn resting_patches(&self) -> impl Iterator<Item = LastPatch> + '_ {
        self.last_patch.filter(|_| self.dwell_factor() > 0.0).into_iter().flat_map(|patch| self.copies().map(move |copy| patch.placed(copy)))
    }

    pub(crate) fn transport_margin_cells(&self) -> f32 {
        if self.shear_k > 0.0 { 18.0 / self.pitch.scale_f32() } else if self.ridge_k > 0.0 { 2.0 } else { 0.0 }
    }

    pub(crate) fn dwell_factor(&self) -> f32 {
        (self.dwell_s / DWELL_FULL_SECONDS).clamp(0.0, 1.0)
    }
}

const SPAN_EXPOSURE: f32 = 4.0;
const SPAN_CHORD: f32 = 0.9;
const SPAN_POSE: f32 = 0.985;
const SPAN_BROAD: f32 = 0.25;

#[derive(Clone, Copy, Debug)]
struct Span { dab: Dab, arc: f32, narrowest: f32, step: f32 }

impl Span {
    fn limit(narrowest: f32, pitch: CellPitch) -> f32 {
        (0.5 * narrowest).min(1.0 / pitch.scale_f32()).max(SPAN_BROAD * narrowest)
    }

    fn open(dab: Dab) -> Option<Self> {
        let step = dab.sweep[0].hypot(dab.sweep[1]);
        let span = Self { dab, arc: step, narrowest: dab.rb, step };
        (step > 0.0 && dab.exposure > 0.0 && !span.full(dab.exposure)).then_some(span)
    }

    fn full(&self, dt: f32) -> bool {
        self.arc + self.step > Self::limit(self.narrowest, self.dab.pitch) || self.dab.exposure + dt > SPAN_EXPOSURE
    }

    fn joins(&self, next: &Dab) -> bool {
        use layer_core::StrokeInkTip as T;
        let step = next.sweep[0].hypot(next.sweep[1]);
        let chord = self.dab.sweep;
        let along = chord[0] * next.sweep[0] + chord[1] * next.sweep[1];
        let facing = |a: [f32; 2], b: [f32; 2]| a[0] * b[0] + a[1] * b[1] >= SPAN_POSE;
        step > 0.0 && next.exposure > 0.0
            && along >= SPAN_CHORD * step * chord[0].hypot(chord[1])
            && facing(self.dab.axis, next.axis) && facing(self.dab.chisel, next.chisel)
            && next.release_exposure.is_sign_negative() == self.dab.release_exposure.is_sign_negative()
            && next.absorbance == self.dab.absorbance && next.exchange_rate == self.dab.exchange_rate
            && next.native_contact == self.dab.native_contact && next.r_cells == self.dab.r_cells
            && next.wash_tip == self.dab.wash_tip && next.sharpness == self.dab.sharpness
            && (next.wash_tip & T::ANGLE == 0 || next.chisel == self.dab.chisel)
            && (next.wash_tip & T::ASPECT == 0 || (next.rb == self.dab.rb && next.lp == self.dab.lp))
            && self.arc + step <= Self::limit(self.narrowest.min(next.rb), self.dab.pitch)
            && self.dab.exposure + next.exposure <= SPAN_EXPOSURE
    }

    fn take(&mut self, next: Dab) -> bool {
        self.step = next.sweep[0].hypot(next.sweep[1]);
        self.arc += self.step;
        self.narrowest = self.narrowest.min(next.rb);
        self.dab.absorb(next);
        self.full(next.exposure)
    }
}

pub(crate) fn bead_tiles(patch: LastPatch, expand_px: f32, tiles: [u32; 2]) -> Vec<[u32; 2]> {
    let side = TILE_PIXELS as f32;
    let px = patch.pitch.cell_pixels() as f32;
    let center = [(patch.centre[0] + 0.5) * px, (patch.centre[1] + 0.5) * px];
    let radius = (patch.reach + 2.0) * px;
    let reach = radius + expand_px;
    let span = |c: f32, n: u32| {
        let [first, last] = [c - reach, c + reach].map(|v| (v / side).floor());
        first.max(0.) as u32..(last + 1.).clamp(0., n as f32) as u32
    };
    let [cols, rows] = [span(center[0], tiles[0]), span(center[1], tiles[1])];
    rows.flat_map(move |y| cols.clone().filter(move |&x| tile_hits_circle([x, y], center, radius, expand_px)).map(move |x| [x, y])).collect()
}

pub(crate) use layer_render::WetContext as Context;

pub(crate) fn tile_grid(extent: [u32; 2]) -> [u32; 2] { extent.map(|n| n.div_ceil(TILE_PIXELS)) }

pub(crate) use layer_render::watercolor_footprint as footprint;

pub(crate) fn tile_hits_circle(tile: [u32; 2], center: [f32; 2], radius: f32, expand: f32) -> bool {
    let side = TILE_PIXELS as f32;
    let [x0, y0] = [tile[0] as f32 * side - expand, tile[1] as f32 * side - expand];
    let [x1, y1] = [(tile[0] + 1) as f32 * side + expand, (tile[1] + 1) as f32 * side + expand];
    let dx = (x0 - center[0]).max(0.).max(center[0] - x1);
    let dy = (y0 - center[1]).max(0.).max(center[1] - y1);
    dx * dx + dy * dy <= radius * radius
}

pub(crate) fn dab_support_tiles(
    dabs: &[Dab],
    transport_cells: f32,
    expand_px: f32,
    include_suction: bool,
    tiles: [u32; 2],
) -> BTreeSet<[u32; 2]> {
    let side = TILE_PIXELS as f32;
    let mut out = BTreeSet::new();
    for dab in dabs.iter().filter(|dab| dab.exchange_rate > 0.0) {
        let px = dab.pitch.cell_pixels() as f32;
        let center = dab.centre_px();
        if include_suction && dab.reach_cells > dab.contact_reach_cells {
            let radius = dab.reach_cells * px;
            let reach = radius + expand_px;
            let range = |c: f32, n: u32| ((c - reach) / side).floor().max(0.) as u32
                ..(((c + reach) / side).floor() + 1.).clamp(0., n as f32) as u32;
            for y in range(center[1], tiles[1]) {
                for x in range(center[0], tiles[0]) {
                    if tile_hits_circle([x, y], center, radius, expand_px) { out.insert([x, y]); }
                }
            }
        }
        let t_margin = if dab.speed > 1e-3 { transport_cells } else { 0.0 };
        let radius = (dab.contact_reach_cells + t_margin) * px;
        let reach = radius + expand_px;
        let sweep = dab.sweep.map(|v| v * px);
        let span = |a: f32, b: f32, n: u32| {
            let first = ((a.min(b) - reach) / side).floor().max(0.) as u32;
            let end = (((a.max(b) + reach) / side).floor() + 1.).clamp(0., n as f32) as u32;
            first..end
        };
        for y in span(center[1], center[1] - sweep[1], tiles[1]) {
            let (mut t0, mut t1) = (0., 1.);
            if sweep[1] != 0. {
                let a = (center[1] - (y as f32 * side - reach)) / sweep[1];
                let b = (center[1] - ((y + 1) as f32 * side + reach)) / sweep[1];
                t0 = a.min(b).clamp(0., 1.);
                t1 = a.max(b).clamp(0., 1.);
            }
            let midpoint = 0.5 * (t0 + t1);
            let mid = [center[0] - midpoint * sweep[0], center[1] - midpoint * sweep[1]];
            let cover_radius = radius + 0.5 * (t1 - t0) * sweep[0].hypot(sweep[1]);
            for x in span(center[0] - t0 * sweep[0], center[0] - t1 * sweep[0], tiles[0]) {
                if tile_hits_circle([x, y], mid, cover_radius, expand_px) { out.insert([x, y]); }
            }
        }
    }
    out
}

pub(crate) fn preview_batch_support(
    strokes: &mut BTreeMap<StrokeId, StrokeRecord>,
    batch: &DabBatch,
    slice: &[layer_render::Dab],
    tiles: [u32; 2],
    pitch: CellPitch,
) -> (BTreeSet<[u32; 2]>, BTreeSet<[u32; 2]>) {
    let mut alloc = BTreeSet::new();
    let mut bake = BTreeSet::new();
    if !strokes.contains_key(&batch.stroke_id)
        && let Some(first) = slice.iter().find(|d| d.contact[0] > 0.0 && d.flow > 0.0)
    {
        let (rec, _, _) = StrokeRecord::open(first, &batch.style, pitch);
        strokes.insert(batch.stroke_id, rec);
    }
    if let Some(rec) = strokes.get_mut(&batch.stroke_id) {
        let mut gpu_dabs = Vec::new();
        for dab in slice {
            if let Some((gpu_dab, _)) = rec.advance(dab, &batch.style) { rec.admit(gpu_dab, &mut gpu_dabs); }
        }
        if batch.stroke_end { rec.release(&mut gpu_dabs); }
        let gpu_dabs = rec.placed_dabs(&gpu_dabs);
        let transport = rec.transport_margin_cells();
        alloc.extend(dab_support_tiles(&gpu_dabs, 0.0, layer_render::WATERCOLOR_TRANSPORT_MARGIN, false, tiles));
        bake.extend(dab_support_tiles(&gpu_dabs, transport, pitch.bake_margin(), true, tiles));
    }
    let placed: Vec<_> = slice.iter().flat_map(|dab| batch.style.placements(*dab)).collect();
    alloc.extend(footprint(&placed, true, tiles));
    if batch.stroke_end
        && let Some(rec) = strokes.remove(&batch.stroke_id)
    {
        for patch in rec.resting_patches() {
            alloc.extend(bead_tiles(patch, 0.0, tiles));
            bake.extend(bead_tiles(patch, pitch.bake_margin(), tiles));
        }
    }
    (alloc, bake)
}

pub(crate) enum Op { Restore(SourceTarget, RasterIdentity, bool), Drop(SourceTarget), Disown(SourceTarget), Close(SourceTarget), Backstop(SourceTarget), Settle(Box<crate::scene::Settlement>), Inject(Vec<(usize, usize)>) }

#[derive(Default)]
pub(crate) struct Writes { pub tiles: BTreeSet<[u32; 2]>, pub capture: Option<RasterRevision>, pub reset: bool, pub growth: Vec<[u32; 2]> }

#[derive(Default)]
pub(crate) struct Plan {
    pub ready: bool,
    pub settling: bool,
    pub failure: Option<GpuRasterError>,
    pub ops: VecDeque<(usize, Op)>,
    pub writes: BTreeMap<SourceTarget, Writes>,
    pub cold_tiles: BTreeMap<SourceTarget, Vec<[u32; 2]>>,
    pub outputs: Vec<(SourceTarget, [u32; 2])>,
    pub required: Vec<(SourceTarget, [u32; 2])>,
    pub bytes: u64,
    pub growth: u64,
}

#[derive(Clone)]
struct Sample { ticket: u64, session: u64, paper: u64, epoch: u64, steps: u64, taken: u64, slots: Arc<[(u32, [u32; 2], u32)]>, words: Option<Option<(Arc<[u32]>, bool)>> }

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct Written {
    pub projection: u64, since: u64, drift: f32, peak: Option<f32>, frame: u64, due: Option<u64>, native_contact: bool,
    support: Option<crate::PixelRect>,
    pub(super) baked: Option<(layer_core::raster::ContentName, bool)>,
}

impl Written {
    fn include(&mut self, tile: [u32; 2], rect: crate::PixelRect) {
        if let Some(support) = &mut self.support { *support = support.union(rect.intersect(crate::page_rect(tile))); }
    }
    pub(super) fn bake_region(&self, tile: [u32; 2]) -> crate::PixelRect {
        let Some(support) = self.support else { return crate::PixelRect::full([TILE_PIXELS; 2]); };
        let p = support.page_local(tile);
        crate::PixelRect::new(p.min_x() / 16 * 16, p.min_y() / 16 * 16, p.max_x().div_ceil(16) * 16, p.max_y().div_ceil(16) * 16)
    }
}

#[derive(Clone)]
pub(super) struct WetBase {
    pub view: wgpu::TextureView,
    pub charge: Arc<crate::residency::Charge>,
}

#[derive(Clone)]
pub(crate) struct WashState {
    pub context: Context,
    pub(super) bases: BTreeMap<[u32; 2], Option<WetBase>>,
    pub stroke: StrokeId,
    pub projection: u64,
    pub written: BTreeMap<[u32; 2], Written>,
    pub inked: u64,
    forced_progress: f64,
    forced_paper_at: u64,
    pub selection: Option<Arc<crate::selection_clip::SelectionClip>>,
    pub(crate) momentum: bool,
    clear_coarse_on_resume: bool,
    requests: BTreeSet<[u32; 2]>,
    epoch: u64,
    dry_since: Option<u64>,
    samples: VecDeque<Sample>,
    stepped: u64,
    observed: u64,
}

impl WashState {
    pub(super) fn new(context: Context) -> Self {
        Self { context, bases: BTreeMap::new(), stroke: StrokeId(0), projection: 0, written: BTreeMap::new(),
                inked: 0, forced_progress: 0.0, forced_paper_at: 0, selection: None, momentum: true, clear_coarse_on_resume: false, requests: BTreeSet::new(),
                epoch: 0, dry_since: None, samples: VecDeque::new(), stepped: 0, observed: 0 }
    }
}

#[derive(Clone)]
pub(crate) struct WetTarget {
    pub layer: WetLayer,
    pub frozen: bool,
    pub ending: Option<RasterIdentity>,
    pub ended: bool,
    pub fresh: BTreeSet<[u32; 2]>,
    pub captured: Option<(RasterIdentity, u64)>,
    pub freeze: u64,
    pub charge: Arc<crate::residency::Charge>,
    pub session: u64,
    pub(crate) strokes: BTreeMap<StrokeId, StrokeRecord>,
    pub(crate) brush_slots_used: u32,
    paper_offset: u64,
    pub(crate) coarse_done_this_frame: bool,
    forces_collected_this_frame: bool,
    pub state: WashState,
}

impl WetTarget {
    pub(crate) fn tiles(&self) -> [u32; 2] { tile_grid(self.layer.extent()) }
    pub(crate) fn open_bead_tiles(&self, stroke: StrokeId, expand_px: f32) -> Vec<[u32; 2]> {
        let Some(rec) = self.strokes.get(&stroke) else { return Vec::new() };
        rec.resting_patches().flat_map(|patch| bead_tiles(patch, expand_px, self.tiles())).collect()
    }
    fn alloc_brush_slots(&mut self, copies: usize) -> Vec<u32> {
        while ((BRUSH_SLOTS - self.brush_slots_used.count_ones()) as usize) < copies
            && let Some((_, oldest)) = self.strokes.pop_first() { self.free_brush_slots(&oldest.slots); }
        let slots: Vec<_> = (0..BRUSH_SLOTS).filter(|slot| self.brush_slots_used & (1 << slot) == 0).take(copies).collect();
        for slot in &slots { self.brush_slots_used |= 1 << slot; }
        slots
    }
    fn free_brush_slots(&mut self, slots: &[u32]) {
        for slot in slots { self.brush_slots_used &= !(1 << slot); }
    }
    fn neighbour(&self, tile: [u32; 2], [dx, dy]: [i64; 2]) -> Option<[u32; 2]> {
        let at = [i64::from(tile[0]) + dx, i64::from(tile[1]) + dy];
        let inside = |v: i64, n: u32| u32::try_from(v).ok().filter(|v| *v < n);
        let grid = self.tiles();
        Some([inside(at[0], grid[0])?, inside(at[1], grid[1])?])
    }
    pub(crate) fn requested(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.state.requests.iter().copied().filter(|_| !self.frozen && !self.ended) }
    fn allocate(&mut self, encoder: &mut CommandEncoder, tiles: impl IntoIterator<Item = [u32; 2]>) -> Result<bool, GpuRasterError> {
        let missing: Vec<_> = tiles.into_iter().filter(|&tile| self.layer.slot(tile).is_none()).collect();
        let allocated = self.layer.allocate_batch(encoder, &missing).ok_or(GpuRasterError::StrokeMemory)?;
        if allocated {
            self.state.epoch += 1;
            for tile in missing { self.state.written.entry(tile).or_default().support = Some(crate::PixelRect::EMPTY); }
        }
        Ok(allocated)
    }
    fn add_support(&mut self, rect: crate::PixelRect) {
        for tile in crate::page_coordinates(rect) {
            if let Some(written) = self.state.written.get_mut(&tile) { written.include(tile, rect); }
        }
    }

    fn spread_support(&mut self, cells: u32) {
        let px = self.layer.pitch().cell_pixels();
        let extent = self.tiles().map(|n| n * TILE_PIXELS);
        let spread: Vec<_> = self.layer.tiles().map(|tile| {
            self.state.written.get(&tile).and_then(|w| w.support).unwrap_or_else(|| crate::page_rect(tile)).expand(cells * px, extent)
        }).collect();
        for rect in spread { self.add_support(rect); }
    }

    fn add_contact_support(&mut self, centre: [f32; 2], sweep: [f32; 2], radius: f32) {
        let [x, y] = centre;
        let [dx, dy] = sweep;
        let px = self.layer.pitch().cell_pixels() as f32;
        let rect = crate::PixelRect::new(
            ((x.min(x - dx) - radius - 1.) * px).floor() as u32, ((y.min(y - dy) - radius - 1.) * px).floor() as u32,
            ((x.max(x - dx) + radius + 2.) * px).ceil() as u32, ((y.max(y - dy) + radius + 2.) * px).ceil() as u32,
        ).intersect(crate::PixelRect::full(self.tiles().map(|n| n * TILE_PIXELS)));
        if rect.is_empty() { return; }
        let first = [rect.min_x() / TILE_PIXELS, rect.min_y() / TILE_PIXELS];
        let last = [(rect.max_x() - 1) / TILE_PIXELS, (rect.max_y() - 1) / TILE_PIXELS];
        let pages = u64::from(last[0] - first[0] + 1) * u64::from(last[1] - first[1] + 1);
        if pages <= self.state.written.len() as u64 {
            self.add_support(rect);
        } else {
            for (&tile, written) in self.state.written.range_mut(first..=last) {
                written.include(tile, rect);
            }
        }
    }

    pub(crate) fn unread(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.layer.tiles().filter(|tile| !self.state.bases.contains_key(tile)) }
    pub(crate) fn stale(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.layer.tiles().filter(|tile| !self.current(*tile)) }
    pub(crate) fn current(&self, tile: [u32; 2]) -> bool { self.state.written.get(&tile).is_some_and(|written| written.projection == self.state.projection) }
    pub(crate) fn due(&self, tile: [u32; 2], ahead: u64, frame: u64) -> Option<f32> {
        let written = self.state.written.get(&tile).copied().unwrap_or_default();
        let steps = self.state.stepped + ahead;
        if steps <= written.since { return None; }
        let Some(peak) = written.peak else { return Some(f32::INFINITY) };
        let lag = written.drift + steps.saturating_sub(written.since.max(self.state.observed)) as f32 * peak;
        let lag = if written.native_contact { lag * (CELL_PIXELS * CELL_PIXELS) as f32 } else { lag };
        (lag >= EPSILON || written.due.is_some() || written.drift > 0. && frame.saturating_sub(written.frame) >= STALEST).then_some(lag)
    }
    pub(crate) fn overdue(&self, tile: [u32; 2], frame: u64) -> Option<u64> {
        self.state.written.get(&tile)?.due.filter(|due| frame.saturating_sub(*due) >= STALEST)
    }
    fn lagging(&self) -> bool { self.layer.tiles().any(|tile| self.due(tile, 0, u64::MAX).is_some()) }
}

#[derive(Clone)]
struct Step {
    phase: Phase,
    projection: u64,
    written: BTreeMap<[u32; 2], Written>,
    fresh: BTreeSet<[u32; 2]>,
    captured: Option<(RasterIdentity, u64)>,
    ended: bool,
    frozen: (bool, u64),
    forced_progress: f64,
    forced_paper_at: u64,
    samples: usize,
    stepped: u64,
    momentum: bool,
    clear_coarse_on_resume: bool,
    pub(crate) strokes: BTreeMap<StrokeId, StrokeRecord>,
    pub(crate) brush_slots_used: u32,
}
impl Step {
    fn of(wet: &WetTarget) -> Self {
        Self { phase: wet.layer.phase(), projection: wet.state.projection, written: wet.state.written.clone(), fresh: wet.fresh.clone(), captured: wet.captured,
            ended: wet.ended, frozen: (wet.frozen, wet.freeze), forced_progress: wet.state.forced_progress, forced_paper_at: wet.state.forced_paper_at,
            samples: wet.state.samples.len(), stepped: wet.state.stepped,
            momentum: wet.state.momentum, clear_coarse_on_resume: wet.state.clear_coarse_on_resume,
            strokes: wet.strokes.clone(), brush_slots_used: wet.brush_slots_used }
    }
    fn undo(self, wet: &mut WetTarget) {
        wet.layer.set_phase(self.phase);
        (wet.state.projection, wet.state.written, wet.fresh, wet.captured, wet.ended, wet.state.stepped) = (self.projection, self.written, self.fresh, self.captured, self.ended, self.stepped);
        (wet.frozen, wet.freeze) = self.frozen;
        (wet.state.forced_progress, wet.state.forced_paper_at) = (self.forced_progress, self.forced_paper_at);
        (wet.state.momentum, wet.state.clear_coarse_on_resume) = (self.momentum, self.clear_coarse_on_resume);
        (wet.strokes, wet.brush_slots_used) = (self.strokes, self.brush_slots_used);
        wet.state.samples.truncate(self.samples);
    }
}

enum Prior { Absent, Whole(Box<WetTarget>), Stepped(Box<Step>) }

struct Activity { target: SourceTarget, session: u64, ticket: u64, words: Option<(Arc<[u32]>, bool)> }
impl Activity {
    fn requested<'a>(&self, samples: &'a mut VecDeque<Sample>) -> Option<&'a mut Sample> {
        samples.iter_mut().find(|sample| sample.ticket == self.ticket && sample.session == self.session)
    }
}

#[derive(Clone)]
struct Capture { target: SourceTarget, revision: RasterRevision, session: u64, projection: u64 }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Watermark { pub stroke: StrokeId, pub accepted: u64, pub closed: bool }
impl Watermark {
    fn start(stroke: StrokeId) -> Self { Self { stroke, accepted: 0, closed: false } }
    pub(crate) fn admit(mark: Option<Self>, batch: &DabBatch) -> Result<(usize, Self), GpuRasterError> {
        let count = u64::from(batch.dab_count);
        let mark = match mark {
            Some(mark) if mark.stroke > batch.stroke_id => return Ok((count as usize, mark)),
            Some(mark) if mark.stroke == batch.stroke_id => mark,
            _ => Self::start(batch.stroke_id),
        };
        let first = if count == 0 { mark.accepted } else { batch.first_stroke_dab };
        let through = first + count;
        if first > mark.accepted { return Err(GpuRasterError::Invariant("a watercolor batch skips dabs its wash never received")); }
        if mark.closed && through > mark.accepted { return Err(GpuRasterError::Invariant("a watercolor batch extends a stroke after its wash ended")); }
        let skip = (mark.accepted - first).min(count) as usize;
        Ok((skip, Self { accepted: mark.accepted.max(through), closed: mark.closed || batch.stroke_end, ..mark }))
    }
}

#[derive(Clone, Default)]
pub(crate) struct WetState {
    pub timeline: Timeline,
    pub targets: BTreeMap<SourceTarget, WetTarget>,
    projection: u64,
    sessions: u64,
    freezes: u64,
    captures: Vec<Capture>,
    ordinals: BTreeMap<SourceTarget, Watermark>,
}

#[derive(Clone, Default)]
struct Ladder {
    full_per_tile_ns: f64,
    lattice_per_tile_ns: f64,
    non_tick_ns: f64,
}

impl Ladder {
    fn ema(cur: &mut f64, sample: f64) {
        *cur = if *cur == 0.0 { sample } else { *cur * (1.0 - EMA_ALPHA) + sample * EMA_ALPHA };
    }
    fn mean_non_tick_ns(&self) -> u64 { self.non_tick_ns.round() as u64 }
    fn raw_budget_ns(&self, display_hz: u32) -> u64 {
        period_ns(display_hz).saturating_sub(self.mean_non_tick_ns())
    }
    fn note_non_tick(&mut self, ns: u64) { Self::ema(&mut self.non_tick_ns, ns as f64); }
    fn record_step(&mut self, ns: u64, full_momentum: bool, tiles: u32) {
        if ns == 0 { return; }
        let per_tile = ns as f64 / f64::from(tiles.max(1));
        if full_momentum {
            Self::ema(&mut self.full_per_tile_ns, per_tile);
        } else {
            Self::ema(&mut self.lattice_per_tile_ns, per_tile);
        }
    }
    fn predicted_full_ns(&self, tiles: u32) -> u64 {
        (self.full_per_tile_ns * f64::from(tiles.max(1))).round() as u64
    }
    fn predicted_lattice_ns(&self, tiles: u32) -> u64 {
        (self.lattice_per_tile_ns * f64::from(tiles.max(1))).round() as u64
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WashDecision {
    pub momentum: bool,
    pub do_early: bool,
}

#[derive(Clone, Copy, Debug)]
struct FrameDecision {
    stroke_started: bool,
    survives: bool,
    will_step: bool,
    tiles: u32,
    momentum: bool,
    applied: bool,
}

#[derive(Clone)]
pub(super) struct SavedWash {
    target: SourceTarget,
    revision: RasterIdentity,
    pub(super) fields: super::history::Fields,
    pub(super) mark: Option<Watermark>,
    paper: u64,
    charge: Arc<crate::residency::Charge>,
    confirmed: bool,
    restore_bytes: u64,
    pub(super) state: WashState,
}

const WET_HISTORY_BYTES: u64 = 64 * 1024 * 1024;
const WET_HISTORY_STATES: usize = 4;

struct Snapshot {
    confirmed: Vec<(SourceTarget, RasterIdentity)>,
    saved: Vec<SavedWash>,
    timeline: Timeline,
    projection: u64,
    sessions: u64,
    freezes: u64,
    captures: Option<Vec<Capture>>,
    targets: BTreeMap<SourceTarget, Prior>,
    ordinals: BTreeMap<SourceTarget, Option<Watermark>>,
    reports: [usize; 2],
    restored: Vec<(SourceTarget, RasterIdentity)>,
    ladder: Ladder,
}

struct LeaseState { targets: BTreeSet<SourceTarget>, cancelled: AtomicBool }

pub(crate) struct Lease(Arc<LeaseState>);
impl Lease {
    pub(crate) fn cancelled(&self) -> bool { self.0.cancelled.load(Ordering::Acquire) }
}

pub(crate) enum Timing { Awaiting(u64), Elapsed(Option<u64>), Absent, Completion(Arc<OnceLock<web_time::Instant>>) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gpu { Elapsed(u64), Missing, Completed { elapsed_ns: u64, paced: bool } }

struct Observed {
    cpu_ns: u64,
    submitted: web_time::Instant,
    timing: Timing,
    display_hz: u32,
    mode_epoch: u64,
    steps: u64,
    step_full: Option<bool>,
    tiles: u32,
    step_sample: Option<u64>,
    paced_signalled: bool,
}

fn over(ns: u64, period_ns: u64) -> bool { ns * 5 > period_ns * 4 }
fn period_ns(display_hz: u32) -> u64 { 1_000_000_000 / u64::from(display_hz.max(1)) }

pub(crate) struct Wet {
    pitch: CellPitch,
    state: WetState,
    history: VecDeque<SavedWash>,
    staged: Option<Snapshot>,
    origin: web_time::Instant,
    tickets: u64,
    flat_paper: Option<wgpu::TextureView>,
    sender: mpsc::Sender<Activity>,
    receiver: mpsc::Receiver<Activity>,
    dropped: Vec<(SourceTarget, StrokeId)>,
    unowned: Vec<SourceTarget>,
    restored: Vec<layer_render::WetRestore>,
    quiet: BTreeMap<SourceTarget, (u64, u64)>,
    leases: std::sync::Mutex<Vec<Weak<LeaseState>>>,
    writes: u64,
    frames: u64,
    budget: usize,
    display_hz: u32,
    evaporation: f32,
    mode_epoch: u64,
    strain: u8,
    headroom: bool,
    step_samples: u64,
    timer: Option<StepTimer>,
    ladder: Ladder,
    frame_prepared: bool,
    frame_decisions: BTreeMap<SourceTarget, FrameDecision>,
    frame_due: Option<u64>,
    frame_steps: u64,
    frame_step_full: Option<bool>,
    frame_step_tiles: u32,
    frame_step_sample: Option<u64>,
    pending_frame_gpu: BTreeMap<u64, u64>,
    strained: u32,
    spare: u32,
    observed: VecDeque<Observed>,
    changes: Vec<Option<f32>>,
}

#[derive(Clone, Copy)]
struct TimedStep {
    steps: u64,
    has_early: bool,
    step_full: Option<bool>,
    display_hz: u32,
    mode_epoch: u64,
    tiles: u32,
}

struct StepTimer {
    timer: crate::frame_timing::GpuFrameTimer,
    early: crate::frame_timing::GpuFrameTimer,
    steps: BTreeMap<u64, TimedStep>,
    step_results: BTreeMap<u64, Option<u64>>,
    early_results: BTreeMap<u64, Option<u64>>,
    totals: BTreeMap<u64, (u64, u64, TimedStep)>,
    next: u64,
    begun: bool,
    early_begun: bool,
    early_frame: Option<u64>,
    early_missed: bool,
}

impl Default for Wet {
    fn default() -> Self { Self::new(CellPitch::Fine) }
}

impl Wet {
    pub(crate) fn new(pitch: CellPitch) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self { pitch, state: WetState::default(), history: Default::default(), staged: None, origin: web_time::Instant::now(), tickets: 0, flat_paper: None,
            sender, receiver, dropped: Vec::new(), unowned: Vec::new(), restored: Vec::new(), quiet: BTreeMap::new(), leases: Default::default(), writes: 0, frames: 0,
            budget: FIRST_BUDGET, display_hz: 60, evaporation: super::DEFAULT_EVAPORATION, mode_epoch: 0, strain: 0, headroom: false, step_samples: 0, timer: None,
            ladder: Ladder::default(), frame_prepared: false, frame_decisions: BTreeMap::new(), frame_due: None,
            frame_steps: 0, frame_step_full: None, frame_step_tiles: 0,
            frame_step_sample: None, pending_frame_gpu: BTreeMap::new(), strained: 0,
            spare: 0, observed: VecDeque::new(), changes: Vec::new() }
    }
    pub(crate) fn pitch(&self) -> CellPitch { self.pitch }
    pub(crate) fn targets(&self) -> &BTreeMap<SourceTarget, WetTarget> { &self.state.targets }
    pub(crate) fn target(&self, target: SourceTarget) -> Option<&WetTarget> { self.state.targets.get(&target) }
    pub(crate) fn target_mut(&mut self, target: SourceTarget) -> Option<&mut WetTarget> {
        self.touch(target);
        self.state.targets.get_mut(&target)
    }
    pub(crate) fn owns(&self, target: SourceTarget, tile: [u32; 2]) -> bool { self.target(target).is_some_and(|wet| wet.layer.slot(tile).is_some()) }
    pub(crate) fn watermark(&self, target: SourceTarget) -> Option<Watermark> { self.state.ordinals.get(&target).copied() }
    pub(crate) fn flowing(&self) -> bool { self.state.targets.values().any(|wet| !wet.ended && (!wet.frozen || !wet.state.samples.is_empty())) }
    pub(crate) fn writing(&self) -> bool {
        self.flowing() || self.state.targets.iter().any(|(&target, wet)| !wet.ended && !self.leased(target) && wet.lagging())
    }
    pub(crate) fn demand(&self) -> Option<Outstanding> {
        if self.writing() { return Some(Outstanding::Runnable); }
        (!self.state.captures.is_empty()).then_some(Outstanding::Blocked(Input::Name))
    }
    fn still(&self) -> impl Iterator<Item = (SourceTarget, u64)> + '_ {
        self.state.targets.iter().filter(|(_, wet)| wet.frozen && !wet.ended).map(|(&target, wet)| (target, wet.freeze)).filter(|(target, _)| !self.capturing(*target))
    }
    pub(crate) fn quiet_due(&self) -> Option<u64> {
        self.still().filter_map(|(target, freeze)| self.quiet.get(&target).filter(|(quiet, _)| *quiet == freeze)
            .map(|(_, at)| at.saturating_add(QUIET_REPEAT.as_nanos() as u64))).min()
    }
    fn capturing(&self, target: SourceTarget) -> bool { self.state.captures.iter().any(|capture| capture.target == target) }
    pub(crate) fn marked(&self) -> impl Iterator<Item = SourceTarget> + '_ { self.state.ordinals.keys().copied() }

    pub(crate) fn flat_paper(&mut self, device: &PipelineDevice, queue: &wgpu::Queue) -> wgpu::TextureView {
        self.flat_paper.get_or_insert_with(|| {
            use wgpu::util::DeviceExt;
            device.create_texture_with_data(queue, &wgpu::TextureDescriptor {
                label: Some("Watercolor flat paper"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }, wgpu::util::TextureDataOrder::LayerMajor, &[128]).create_view(&Default::default())
        }).clone()
    }

    pub(crate) fn begin(&mut self) {
        if self.staged.is_some() { return; }
        self.frame_prepared = false;
        self.frame_decisions.clear();
        self.frame_due = None;
        self.frame_steps = 0;
        self.frame_step_full = None;
        self.frame_step_tiles = 0;
        self.frame_step_sample = None;
        for wet in self.state.targets.values_mut() {
            wet.coarse_done_this_frame = false;
            wet.forces_collected_this_frame = false;
        }
        if let Some(timer) = &mut self.timer {
            timer.begun = false;
            timer.early_begun = false;
            timer.early_frame = None;
            timer.early_missed = false;
        }
        let state = &self.state;
        self.staged = Some(Snapshot { confirmed: Vec::new(), saved: Vec::new(), timeline: state.timeline, projection: state.projection, sessions: state.sessions, freezes: state.freezes, captures: None,
            targets: BTreeMap::new(), ordinals: BTreeMap::new(), reports: [self.dropped.len(), self.unowned.len()], restored: Vec::new(),
            ladder: self.ladder.clone() });
    }
    fn touch(&mut self, target: SourceTarget) {
        let Some(staged) = &mut self.staged else { return };
        let current = self.state.targets.get(&target);
        if let (Some(Prior::Stepped(step)), Some(wet)) = (staged.targets.get(&target), current) {
            let mut whole = wet.clone();
            step.clone().undo(&mut whole);
            staged.targets.insert(target, Prior::Whole(Box::new(whole)));
        }
        staged.targets.entry(target).or_insert_with(|| current.map_or(Prior::Absent, |wet| Prior::Whole(Box::new(wet.clone()))));
    }
    fn touch_step(&mut self, target: SourceTarget) {
        let (Some(staged), Some(wet)) = (&mut self.staged, self.state.targets.get(&target)) else { return };
        staged.targets.entry(target).or_insert_with(|| Prior::Stepped(Box::new(Step::of(wet))));
    }
    pub(crate) fn stepping_mut(&mut self, target: SourceTarget) -> Option<&mut WetTarget> {
        self.touch_step(target);
        self.state.targets.get_mut(&target)
    }
    fn note_captures(&mut self) {
        if let Some(staged) = &mut self.staged { staged.captures.get_or_insert_with(|| self.state.captures.clone()); }
    }
    fn mark(&mut self, target: SourceTarget, mark: Option<Watermark>) {
        if let Some(staged) = &mut self.staged { staged.ordinals.entry(target).or_insert_with(|| self.state.ordinals.get(&target).copied()); }
        match mark {
            Some(mark) => { self.state.ordinals.insert(target, mark); }
            None => { self.state.ordinals.remove(&target); }
        }
    }
    pub(crate) fn accept(&mut self, tier: &Arc<crate::residency::Tier>, queue: &wgpu::Queue) {
        self.frames += 1;
        self.frame_prepared = false;
        self.frame_decisions.clear();
        if let Some(timer) = self.timer.as_mut() {
            if timer.early_begun {
                timer.early_begun = false;
                timer.early.submitted(queue);
            }
            if timer.begun {
                timer.begun = false;
                timer.timer.submitted(queue);
            }
        }
        let Some(staged) = self.staged.take() else { return };
        if !staged.restored.is_empty() && staged.reports[1] > 0 {
            let mut prior = staged.reports[1];
            self.unowned.retain(|target| {
                let keep = prior == 0 || !staged.restored.iter().any(|(restored, _)| restored == target);
                prior = prior.saturating_sub(1);
                keep
            });
        }
        for (target, revision) in staged.restored {
            let wash = self.target(target).filter(|wet| !wet.ended).map(|wet| (wet.state.stroke, wet.state.context.clone()));
            self.restored.push(layer_render::WetRestore { target, revision, wash: Ok(wash) });
        }
        for (target, revision) in staged.confirmed {
            if let Some(saved) = self.history.iter_mut().find(|s| s.target == target && s.revision == revision) { saved.confirmed = true; }
        }
        if !staged.saved.is_empty() {
            for saved in staged.saved {
                self.history.retain(|old| old.target != saved.target || old.confirmed && old.revision != saved.revision);
                self.history.push_back(saved);
            }
            let mut retained: u64 = self.history.iter().map(|s| s.charge.bytes()).sum();
            while self.history.len() > WET_HISTORY_STATES || retained > WET_HISTORY_BYTES {
                retained -= self.history.pop_front().unwrap().charge.bytes();
            }
        }
        for wet in self.state.targets.values_mut() {
            if wet.charge.bytes() != wet.layer.bytes() { wet.charge = Arc::new(tier.charge(wet.layer.bytes())); }
        }
    }
    pub(crate) fn abandon(&mut self) {
        self.frame_prepared = false;
        self.frame_decisions.clear();
        self.frame_due = None;
        self.frame_steps = 0;
        self.frame_step_full = None;
        self.frame_step_tiles = 0;
        self.frame_step_sample = None;
        if let Some(timer) = &mut self.timer {
            timer.begun = false;
            timer.early_begun = false;
            timer.early_frame = None;
            timer.early_missed = false;
        }
        let Some(snapshot) = self.staged.take() else { return };
        self.state.timeline = snapshot.timeline;
        self.state.projection = snapshot.projection;
        self.state.sessions = snapshot.sessions;
        self.state.freezes = snapshot.freezes;
        if let Some(captures) = snapshot.captures { self.state.captures = captures; }
        for (target, prior) in snapshot.targets {
            match prior {
                Prior::Absent => { self.state.targets.remove(&target); }
                Prior::Whole(wet) => { self.state.targets.insert(target, *wet); }
                Prior::Stepped(step) => if let Some(wet) = self.state.targets.get_mut(&target) { step.undo(wet); },
            }
        }
        for (target, ordinal) in snapshot.ordinals {
            match ordinal { Some(ordinal) => { self.state.ordinals.insert(target, ordinal); } None => { self.state.ordinals.remove(&target); } }
        }
        self.dropped.truncate(snapshot.reports[0]);
        self.unowned.truncate(snapshot.reports[1]);
        self.ladder = snapshot.ladder;
    }

    fn changed(&mut self, target: SourceTarget) {
        self.state.projection += 1;
        let projection = self.state.projection;
        if let Some(wet) = self.stepping_mut(target) { wet.state.projection = projection; }
    }
    pub(crate) fn writes(&self) -> u64 { self.writes }
    pub(crate) fn frames(&self) -> u64 { self.frames }
    pub(crate) fn budget(&self) -> usize { self.budget }
    pub(crate) fn period_ns(&self) -> u64 { period_ns(self.display_hz) }
    #[cfg(test)]
    pub(crate) fn display_rate(&self) -> u32 { self.display_hz }
    #[cfg(test)]
    pub(crate) fn strain(&self) -> u8 { self.strain }
    pub(crate) fn set_display_rate(&mut self, hertz: u32) {
        self.display_hz = if hertz == 0 { 60 } else { hertz };
        self.mode_epoch += 1;
        self.headroom = false;
        (self.strained, self.spare) = (0, 0);
    }
    pub(crate) fn evaporation(&self) -> f32 { self.evaporation }
    pub(crate) fn set_evaporation(&mut self, evaporation: f32) {
        let evaporation = if evaporation.is_finite() { evaporation.max(0.0) } else { super::DEFAULT_EVAPORATION };
        if self.evaporation.to_bits() == evaporation.to_bits() { return; }
        let paper = self.state.timeline.paper();
        let previous = self.evaporation;
        self.evaporation = evaporation;
        for wet in self.state.targets.values_mut() {
            if !wet.frozen && !wet.ended {
                advance_forced(wet, paper, previous);
            }
            wet.layer.set_evaporation(evaporation);
        }
    }
    fn active_step_ns(&self) -> u64 {
        let mut any_active = false;
        let mut total = 0u64;
        if self.frame_prepared {
            for decision in self.frame_decisions.values() {
                if decision.will_step {
                    any_active = true;
                    let tiles = decision.tiles.max(1);
                    let est = if decision.momentum {
                        self.ladder.predicted_full_ns(tiles)
                    } else {
                        self.ladder.predicted_lattice_ns(tiles)
                    };
                    total = total.saturating_add(est);
                }
            }
            return if any_active { total } else { self.ladder.predicted_full_ns(1) };
        }
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                any_active = true;
                let tiles = wet.layer.tile_count().max(1);
                let est = if wet.state.momentum {
                    self.ladder.predicted_full_ns(tiles)
                } else {
                    self.ladder.predicted_lattice_ns(tiles)
                };
                total = total.saturating_add(est);
            }
        }
        if any_active { total } else { self.ladder.predicted_full_ns(1) }
    }
    fn raw_tick_budget_ns(&self) -> u64 {
        self.ladder.raw_budget_ns(self.display_hz)
    }
    pub(crate) fn tick_interval(&self) -> u64 {
        let step_ns = self.active_step_ns();
        if step_ns == 0 { return 1; }
        let raw_budget = self.raw_tick_budget_ns();
        if step_ns <= raw_budget { return 1; }
        let max_interval = (u64::from(self.display_hz) / MIN_TICKS_PER_SECOND).max(1);
        if raw_budget == 0 { max_interval } else { step_ns.div_ceil(raw_budget).min(max_interval).max(1) }
    }
    #[cfg(test)]
    fn active_mode(&self) -> (bool, u32) {
        let mut any_active = false;
        let mut any_full = false;
        let mut tiles = 0u32;
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                any_active = true;
                any_full |= wet.state.momentum;
                tiles = tiles.saturating_add(wet.layer.tile_count());
            }
        }
        if any_active { (any_full, tiles.max(1)) } else { (true, 1) }
    }
    fn decide_down(&mut self, target: SourceTarget, min_tiles: u32) {
        let raw_budget = self.raw_tick_budget_ns();
        let Some((current_momentum, current_tiles)) = self.state.targets.get(&target).map(|wet| (wet.state.momentum, wet.layer.tile_count())) else { return };
        let tiles = current_tiles.max(min_tiles).max(1);
        let est_full = self.ladder.predicted_full_ns(tiles);
        if current_momentum {
            if est_full > 0 && est_full > raw_budget
                && let Some(wet) = self.target_mut(target)
            {
                wet.state.momentum = false;
                wet.state.clear_coarse_on_resume = false;
                wet.layer.clear_pending_coarse();
            }
        } else if (est_full == 0 || est_full.saturating_mul(5) <= raw_budget.saturating_mul(4))
            && let Some(wet) = self.target_mut(target)
        {
            wet.state.momentum = true;
            wet.state.clear_coarse_on_resume = true;
            wet.layer.clear_pending_coarse();
        }
    }
    fn decide_due(&mut self, now: web_time::Instant) -> u64 {
        if let Some(due) = self.frame_due {
            return due;
        }
        let max_steps = self.max_steps();
        let interval = self.tick_interval();
        let period = self.period_ns();
        let due = self.state.timeline.due_paced(
            now.saturating_duration_since(self.origin).as_nanos() as u64 + LOOKAHEAD_NS,
            self.strain,
            max_steps,
            interval,
            period,
        );
        self.frame_due = Some(due);
        due
    }
    pub(crate) fn frame_prepared(&self) -> bool { self.frame_prepared }
    pub(crate) fn mark_frame_prepared(&mut self) { self.frame_prepared = true; }
    pub(crate) fn clear_frame_decision(&mut self, target: SourceTarget) {
        self.frame_decisions.remove(&target);
        self.frame_prepared = false;
    }
    pub(crate) fn has_frame_decision(&self, target: SourceTarget) -> bool {
        self.frame_decisions.contains_key(&target)
    }
    pub(crate) fn frame_survives(&self, target: SourceTarget) -> bool {
        self.frame_decisions.get(&target).is_some_and(|d| d.survives)
    }
    pub(crate) fn decide_frame_target(&mut self, target: SourceTarget, stroke_started: bool, survives: bool, will_step: bool, tiles: u32) {
        let tiles = tiles.max(1);
        let (momentum, applied) = if self.state.targets.contains_key(&target) {
            if stroke_started {
                self.decide_down(target, tiles);
            }
            (self.state.targets[&target].state.momentum, stroke_started)
        } else {
            let raw_budget = self.raw_tick_budget_ns();
            let est_full = self.ladder.predicted_full_ns(tiles);
            let planned = !(stroke_started && est_full > 0 && est_full > raw_budget);
            (planned, false)
        };
        self.frame_decisions.insert(target, FrameDecision { stroke_started, survives, will_step, tiles, momentum, applied });
    }
    pub(crate) fn wash_decision(&mut self, target: SourceTarget, now: web_time::Instant) -> WashDecision {
        if let Some(decision) = self.frame_decisions.get_mut(&target)
            && decision.stroke_started
            && !decision.applied
            && self.state.targets.contains_key(&target)
        {
            let tiles = decision.tiles;
            decision.applied = true;
            self.decide_down(target, tiles);
            if let Some(wet) = self.state.targets.get(&target)
                && let Some(dec) = self.frame_decisions.get_mut(&target)
            {
                dec.momentum = wet.state.momentum;
            }
        }
        let survives = self.frame_decisions.get(&target).is_some_and(|d| d.survives);
        let Some(wet) = self.state.targets.get(&target) else {
            return WashDecision { momentum: true, do_early: false };
        };
        let momentum = wet.state.momentum;
        let coarse_done = wet.coarse_done_this_frame;
        let do_early = if survives {
            let due = self.decide_due(now);
            due > 0 && momentum && !coarse_done
        } else {
            false
        };
        WashDecision { momentum, do_early }
    }
    #[cfg(test)]
    pub(crate) fn stepped(&mut self, step_ns: u64) {
        let (full, tiles) = self.active_mode();
        self.ladder.record_step(step_ns, full, tiles);
    }
    #[cfg(test)]
    pub(crate) fn stepped_tiles(&mut self, step_ns: u64, full_momentum: bool, tiles: u32) {
        self.ladder.record_step(step_ns, full_momentum, tiles);
    }
    #[cfg(test)]
    pub(crate) fn step_costs(&self) -> usize {
        let (full, _) = self.active_mode();
        usize::from(if full { self.ladder.full_per_tile_ns > 0.0 } else { self.ladder.lattice_per_tile_ns > 0.0 })
    }
    #[cfg(test)]
    pub(crate) fn newest_cpu_ns(&self) -> Option<u64> { self.observed.back().map(|observed| observed.cpu_ns) }
    pub(crate) fn submitted_frame(&mut self, begun: web_time::Instant, timing: Timing) {
        let submitted = web_time::Instant::now();
        let steps = std::mem::take(&mut self.frame_steps);
        let step_full = self.frame_step_full.take();
        let tiles = std::mem::take(&mut self.frame_step_tiles);
        let step_sample = self.frame_step_sample.take();
        self.observed.push_back(Observed {
            cpu_ns: submitted.saturating_duration_since(begun).as_nanos() as u64,
            submitted,
            timing,
            display_hz: self.display_hz,
            mode_epoch: self.mode_epoch,
            steps,
            step_full,
            tiles,
            step_sample,
            paced_signalled: false,
        });
    }
    pub(crate) fn observe(&mut self, samples: Vec<(u64, Option<u64>)>, now: web_time::Instant) {
        self.drain_step_timer();
        for (frame, elapsed) in samples {
            let awaiting = self.observed.iter_mut().find(|observed| matches!(observed.timing, Timing::Awaiting(awaited) if awaited == frame));
            if let Some(observed) = awaiting { observed.timing = Timing::Elapsed(elapsed); }
        }
        while !self.observed.is_empty() {
            let queued = self.observed.len();
            let front = self.observed.front_mut().unwrap();
            let (overdue, period_ns) = (queued > TIMED_FRAMES, period_ns(front.display_hz));
            let lag = |done: web_time::Instant, submitted: web_time::Instant| done.saturating_duration_since(submitted).as_nanos() as u64;
            let gpu = match &front.timing {
                Timing::Elapsed(Some(ns)) => Gpu::Elapsed(*ns),
                Timing::Elapsed(None) | Timing::Absent => Gpu::Missing,
                Timing::Awaiting(_) => break,
                Timing::Completion(done) => match done.get() {
                    Some(&done) => {
                        let elapsed_ns = lag(done, front.submitted);
                        Gpu::Completed { elapsed_ns, paced: !over(elapsed_ns, period_ns) }
                    }
                    None => {
                        let elapsed_ns = lag(now, front.submitted);
                        if !front.paced_signalled && (overdue || over(elapsed_ns, period_ns)) {
                            front.paced_signalled = true;
                            let (cpu_ns, display_hz, mode_epoch) = (front.cpu_ns, front.display_hz, front.mode_epoch);
                            let same_mode = mode_epoch == self.mode_epoch && display_hz == self.display_hz;
                            self.judge(cpu_ns, Gpu::Completed { elapsed_ns: elapsed_ns.max(period_ns), paced: false }, display_hz, same_mode);
                        }
                        if queued > TIMED_FRAMES * 4 {
                            self.observed.pop_front();
                            continue;
                        }
                        break;
                    }
                },
            };
            let Observed { cpu_ns, display_hz, mode_epoch, steps, step_full, tiles, step_sample, paced_signalled, .. } = self.observed.pop_front().unwrap();
            let same_mode = mode_epoch == self.mode_epoch && display_hz == self.display_hz;
            if same_mode {
                match gpu {
                    Gpu::Elapsed(gpu_ns) => {
                        if steps == 0 {
                            self.ladder.note_non_tick(gpu_ns);
                        } else if let Some(id) = step_sample {
                            if let Some((total_ns, per_step_ns, info)) = self.timer.as_mut().and_then(|timer| timer.totals.remove(&id)) {
                                self.ladder.note_non_tick(gpu_ns.saturating_sub(total_ns));
                                if let Some(full) = info.step_full {
                                    self.ladder.record_step(per_step_ns, full, info.tiles);
                                }
                            } else {
                                self.pending_frame_gpu.insert(id, gpu_ns);
                                while self.pending_frame_gpu.len() > TIMED_FRAMES { self.pending_frame_gpu.pop_first(); }
                            }
                        }
                    }
                    Gpu::Completed { elapsed_ns, .. } => {
                        if steps == 0 {
                            self.ladder.note_non_tick(elapsed_ns);
                        } else if let Some(full) = step_full {
                            let est = elapsed_ns.saturating_sub(self.ladder.mean_non_tick_ns()) / steps;
                            self.ladder.record_step(est.max(1), full, tiles);
                        }
                    }
                    Gpu::Missing => {
                        if let Some(id) = step_sample
                            && let Some(timer) = self.timer.as_mut()
                        {
                            timer.totals.remove(&id);
                        }
                    }
                }
            }
            if !paced_signalled {
                self.judge(cpu_ns, gpu, display_hz, same_mode);
            }
        }
    }
    fn max_steps(&self) -> u64 {
        let step_ns = self.active_step_ns();
        let period = period_ns(self.display_hz);
        let raw_budget = self.raw_tick_budget_ns();
        if self.strain > 0 || self.strained > 0 || !self.headroom || step_ns * 2 > raw_budget.min(period / 2) {
            1
        } else {
            super::timeline::MAX_STEPS_PER_FRAME
        }
    }
    #[cfg(test)]
    pub(crate) fn due_for(&mut self, present_ns: u64) -> u64 {
        let limit = self.max_steps();
        let interval = self.tick_interval();
        let period = self.period_ns();
        self.state.timeline.due_paced(present_ns, self.strain, limit, interval, period)
    }
    #[cfg(test)]
    pub(crate) fn timed(&mut self, cpu_ns: u64, gpu: Gpu) {
        self.judge(cpu_ns, gpu, self.display_hz, true);
    }
    #[cfg(test)]
    pub(crate) fn timed_with_steps(&mut self, cpu_ns: u64, gpu: Gpu, steps: u64) {
        let (full, tiles) = self.active_mode();
        if let Gpu::Elapsed(gpu_ns) | Gpu::Completed { elapsed_ns: gpu_ns, .. } = gpu {
            if steps == 0 {
                self.ladder.note_non_tick(gpu_ns);
            } else {
                let step_ns = self.active_step_ns();
                if step_ns > 0 && matches!(gpu, Gpu::Elapsed(_)) {
                    let non_tick = gpu_ns.saturating_sub(step_ns.saturating_mul(steps));
                    self.ladder.note_non_tick(non_tick);
                } else {
                    let est = gpu_ns.saturating_sub(self.ladder.mean_non_tick_ns()) / steps;
                    self.ladder.record_step(est.max(1), full, tiles);
                }
            }
        }
        self.judge(cpu_ns, gpu, self.display_hz, true);
    }
    fn judge(&mut self, cpu_ns: u64, gpu: Gpu, mode_hz: u32, same_mode: bool) {
        let period_ns = period_ns(mode_hz);
        let within = |ns: u64| ns * 10 < period_ns * 7;
        let late = over(cpu_ns, period_ns)
            || matches!(gpu, Gpu::Elapsed(ns) if over(ns, period_ns));
        let completion_late = matches!(gpu, Gpu::Completed { paced: false, .. });
        if late { self.budget = self.budget.div_ceil(2).max(FEWEST_WRITES); }
        else if matches!(gpu, Gpu::Elapsed(_) | Gpu::Completed { paced: true, .. }) {
            self.budget = (self.budget + 1).min(MOST_WRITES);
        }
        if !same_mode { return; }
        if !within(cpu_ns) { self.headroom = false; }
        if gpu == Gpu::Missing { return; }
        let step_ns = self.active_step_ns();
        let extra = step_ns * 15 / u64::from(mode_hz.max(1));
        self.headroom = !late && !completion_late && within(cpu_ns) && match gpu {
            Gpu::Elapsed(ns) | Gpu::Completed { elapsed_ns: ns, .. } => within(ns),
            Gpu::Missing => false,
        };
        let fits = self.strain > 0 && self.headroom && match gpu {
            Gpu::Elapsed(ns) | Gpu::Completed { elapsed_ns: ns, .. } => within(ns + extra),
            Gpu::Missing => false,
        };
        self.strained = if late { self.strained + 1 } else { 0 };
        self.spare = if fits { self.spare + 1 } else { 0 };
        if self.strained >= RATE_FRAMES {
            self.strain = (self.strain + 1).min(2);
            (self.strained, self.spare) = (0, 0);
        } else if self.spare >= RATE_FRAMES {
            self.strain = self.strain.saturating_sub(1);
            (self.strained, self.spare) = (0, 0);
        }
    }
    #[cfg(test)]
    pub(crate) fn timeline_mut(&mut self) -> &mut Timeline { &mut self.state.timeline }
    #[cfg(test)]
    pub(crate) fn step_origin(&self, now: web_time::Instant) -> web_time::Instant {
        self.state.timeline.seal().map_or(now, |seal| (self.origin + std::time::Duration::from_nanos(seal)).max(now))
    }
    #[cfg(test)]
    pub(crate) fn reanchor(&mut self, now: web_time::Instant) {
        if self.state.timeline.seal().is_some() {
            self.state.timeline.stop();
            self.state.timeline.start(now.saturating_duration_since(self.origin).as_nanos() as u64);
        }
    }
    #[cfg(test)]
    pub(crate) fn request(&mut self, target: SourceTarget, tile: [u32; 2]) {
        if let Some(wet) = self.state.targets.get_mut(&target) { wet.state.requests.insert(tile); }
    }
    #[cfg(test)]
    pub(crate) fn advance(&mut self, target: SourceTarget, steps: u64) {
        for _ in 0..steps {
            self.state.targets.get_mut(&target).unwrap().state.stepped += 1;
            self.changed(target);
        }
    }
    #[cfg(test)]
    pub(crate) fn sample(&mut self, target: SourceTarget, change: impl Fn([u32; 2]) -> (f32, u32)) {
        let wet = self.state.targets.get_mut(&target).unwrap();
        let slots: Arc<[_]> = wet.layer.residents().into();
        let mut words = vec![0; slots.iter().map(|&(slot, ..)| slot as usize * 5 + 5).max().unwrap_or(0)];
        for &(slot, tile, _) in slots.iter() {
            let (change, borders) = change(tile);
            (words[slot as usize * 5 + 2], words[slot as usize * 5 + 3]) = (change.to_bits(), borders);
        }
        let sample = Sample { ticket: 0, session: wet.session, paper: 0, epoch: wet.state.epoch, steps: wet.state.stepped, taken: wet.layer.steps(), slots, words: Some(Some((words.into(), false))) };
        observe(wet, sample, self.evaporation, &mut self.state.freezes, &mut self.changes);
    }
    pub(crate) fn wrote(&mut self, target: SourceTarget, tile: [u32; 2]) {
        self.writes += 1;
        let frame = self.frames;
        let Some(wet) = self.stepping_mut(target) else { return };
        let written = wet.state.written.entry(tile).or_default();
        *written = Written { projection: wet.state.projection, since: wet.state.stepped, drift: 0., frame, due: None, ..*written };
        wet.fresh.remove(&tile);
    }
    pub(crate) fn note_due(&mut self, target: SourceTarget) {
        let frame = self.frames;
        let Some(wet) = self.target(target) else { return };
        let due: Vec<_> = wet.layer.tiles().filter(|&tile| wet.state.written.get(&tile).is_none_or(|written| written.due.is_none()) && wet.due(tile, 0, frame).is_some()).collect();
        if due.is_empty() { return; }
        let Some(wet) = self.stepping_mut(target) else { return };
        for tile in due { wet.state.written.entry(tile).or_default().due = Some(frame); }
    }
    pub(crate) fn reset(&mut self, target: SourceTarget) {
        if let Some(wet) = self.stepping_mut(target).filter(|wet| !wet.ended) { for written in wet.state.written.values_mut() { written.projection = 0; } }
    }

    pub(crate) fn end_at(&mut self, target: SourceTarget, pending: RasterIdentity) {
        if let Some(wet) = self.state.targets.get_mut(&target).filter(|wet| !wet.ended) { wet.ending = Some(pending); }
    }
    pub(crate) fn capture(&mut self, target: SourceTarget, revision: &RasterRevision) {
        let identity = revision.identity();
        let Some(wet) = self.stepping_mut(target) else { return };
        wet.captured = Some((identity, wet.state.projection));
        if wet.ending == Some(identity) { wet.ended = true; }
        let (session, projection) = (wet.session, wet.state.projection);
        self.note_captures();
        self.state.captures.push(Capture { target, revision: revision.clone(), session, projection });
    }
    pub(crate) fn flushed(&self, target: SourceTarget, revision: &RasterRevision) -> bool {
        self.target(target).is_some_and(|wet| wet.captured.is_some_and(|(id, _)| id == revision.identity()))
    }

    pub(crate) fn forget(&mut self, target: SourceTarget) {
        self.mark(target, None);
        self.retire(target);
    }
    pub(crate) fn close(&mut self, target: SourceTarget) {
        let closed = self.watermark(target).map(|mark| Watermark { closed: true, ..mark });
        self.mark(target, closed);
        self.retire(target);
    }
    pub(crate) fn disown(&mut self, target: SourceTarget) {
        self.unowned.push(target);
        self.close(target);
    }
    fn retire(&mut self, target: SourceTarget) {
        self.touch(target);
        if let Some(wet) = self.state.targets.remove(&target) { self.dropped.push((target, wet.state.stroke)); }
        if self.capturing(target) {
            self.note_captures();
            self.state.captures.retain(|capture| capture.target != target);
        }
        self.stop_when_dry();
    }

    pub(crate) fn lease(&self, targets: impl IntoIterator<Item = SourceTarget>) -> Lease {
        let lease = Arc::new(LeaseState { targets: targets.into_iter().collect(), cancelled: AtomicBool::new(false) });
        let mut leases = self.leases.lock().unwrap();
        leases.retain(|held| held.strong_count() > 0);
        leases.push(Arc::downgrade(&lease));
        Lease(lease)
    }
    fn leases(&self, target: SourceTarget) -> Vec<Arc<LeaseState>> {
        self.leases.lock().unwrap().iter().filter_map(Weak::upgrade).filter(|lease| lease.targets.contains(&target)).collect()
    }
    pub(crate) fn leased(&self, target: SourceTarget) -> bool { !self.leases(target).is_empty() }
    pub(crate) fn invalidate(&self, target: SourceTarget) {
        for lease in self.leases(target) { lease.cancelled.store(true, Ordering::Release); }
    }

    pub(crate) fn create(&mut self, target: SourceTarget, mut layer: WetLayer, state: WashState, charge: crate::residency::Charge) -> &mut WetTarget {
        layer.set_evaporation(self.evaporation);
        self.touch(target);
        self.state.sessions += 1;
        let session = self.state.sessions;
        self.state.targets.entry(target).or_insert(WetTarget {
            layer, frozen: false, ending: None, ended: false, fresh: BTreeSet::new(), captured: None, freeze: 0,
            charge: Arc::new(charge), session, strokes: BTreeMap::new(), brush_slots_used: 0, paper_offset: 0,
            coarse_done_this_frame: false, forces_collected_this_frame: false,
            state,
        })
    }

    fn wants_step_sample(&self) -> bool {
        let mut any_full = false;
        let mut any_lattice = false;
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                if wet.state.momentum { any_full = true; } else { any_lattice = true; }
            }
        }
        let empty = (any_full && self.ladder.full_per_tile_ns == 0.0)
            || (any_lattice && self.ladder.lattice_per_tile_ns == 0.0)
            || (!any_full && !any_lattice && self.ladder.full_per_tile_ns == 0.0);
        let interval = if self.tick_interval() > 1 || any_lattice { 1 } else { STEP_SAMPLE_INTERVAL };
        empty || self.step_samples.is_multiple_of(interval)
    }

    fn ensure_timer(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, encoder: &mut CommandEncoder) -> Option<&mut StepTimer> {
        if self.timer.is_none() && device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            self.timer = Some(StepTimer {
                timer: crate::frame_timing::GpuFrameTimer::with_device(device, queue),
                early: crate::frame_timing::GpuFrameTimer::with_device(device, queue),
                steps: BTreeMap::new(),
                step_results: BTreeMap::new(),
                early_results: BTreeMap::new(),
                totals: BTreeMap::new(),
                next: 0,
                begun: false,
                early_begun: false,
                early_frame: None,
                early_missed: false,
            });
        }
        let timer = self.timer.as_mut()?;
        if timer.timer.has_completed() { timer.timer.resolve_completed(encoder.prologue()); }
        if timer.early.has_completed() { timer.early.resolve_completed(encoder.prologue()); }
        Some(timer)
    }

    fn begin_early_coarse(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, encoder: &mut CommandEncoder) -> bool {
        let want = self.wants_step_sample();
        let Some(timer) = self.ensure_timer(device, queue, encoder) else { return false };
        if timer.early_frame.is_some() || !want {
            timer.early_missed = true;
            return false;
        }
        timer.next += 1;
        let id = timer.next;
        if timer.early.begin_encoded(encoder.diagnostics(), id) {
            timer.early_begun = true;
            timer.early_frame = Some(id);
            true
        } else {
            timer.early_missed = true;
            false
        }
    }

    fn end_early_coarse(&mut self, encoder: &mut CommandEncoder) {
        if let Some(timer) = self.timer.as_mut() {
            timer.early.end_encoded(encoder.diagnostics());
        }
    }

    pub(crate) fn reserve_capacity(
        &mut self,
        encoder: &mut CommandEncoder,
        target: SourceTarget,
        batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        later_batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        planned_growth: &[[u32; 2]],
    ) -> Result<(), GpuRasterError> {
        let Some(wet) = self.target_mut(target) else { return Ok(()) };
        let grid = wet.tiles();
        let pitch = wet.layer.pitch();
        let mut tiles = BTreeSet::new();
        let mut preview = wet.strokes.clone();
        for &(batch, skip, source) in batches.iter().chain(later_batches.iter()) {
            let slice = source.get(skip..).unwrap_or_default();
            let (alloc, _) = preview_batch_support(&mut preview, batch, slice, grid, pitch);
            tiles.extend(alloc);
        }
        tiles.extend(planned_growth.iter().copied());
        if !tiles.is_empty() {
            let list: Vec<[u32; 2]> = tiles.into_iter().collect();
            let _ = wet.layer.reserve_capacity(encoder, &list);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn inject_batches(
        &mut self,
        device: &PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut CommandEncoder,
        uploads: &mut crate::Uploads,
        batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        extra_batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        now: web_time::Instant,
        decision: WashDecision,
    ) -> Result<(), GpuRasterError> {
        let mut events: Vec<(&DabBatch, &[layer_render::Dab], bool)> = Vec::new();
        for &(batch, skip, source) in batches {
            let prev = self.watermark(batch.target);
            let (_, mark) = Watermark::admit(prev, batch)?;
            self.mark(batch.target, Some(mark));
            let slice = source.get(skip..).unwrap_or_default();
            let closed_edge = batch.stroke_end
                && (prev.is_some_and(|m| m.stroke == batch.stroke_id && !m.closed) || !slice.is_empty());
            if !slice.is_empty() || closed_edge {
                events.push((batch, slice, closed_edge));
            }
        }
        if events.is_empty() {
            return Ok(());
        }
        let target = events[0].0.target;
        let has_dabs = events.iter().any(|(_, s, _)| !s.is_empty());
        if !self.state.targets.contains_key(&target) {
            return Ok(());
        }
        let paper = self.state.timeline.paper().saturating_sub(self.target(target).map_or(0, |wet| wet.paper_offset));
        let momentum = decision.momentum;
        let do_early = has_dabs && decision.do_early && self.state.targets.get(&target).is_some_and(|wet| !wet.coarse_done_this_frame);
        {
            let wet = self.target_mut(target).ok_or(GpuRasterError::Invariant("a watercolor target has no wet layer"))?;
            if has_dabs && momentum && wet.state.clear_coarse_on_resume {
                wet.state.clear_coarse_on_resume = false;
                wet.layer.clear_coarse_velocity(encoder);
            }
            let grid = wet.tiles();
            let pitch = wet.layer.pitch();
            let mut allocated = BTreeSet::new();
            let mut alloc_preview = wet.strokes.clone();
            for &(batch, slice, closed_edge) in &events {
                let (alloc, _) = preview_batch_support(&mut alloc_preview, batch, slice, grid, pitch);
                allocated.extend(alloc);
                if closed_edge {
                    allocated.extend(wet.open_bead_tiles(batch.stroke_id, 0.0));
                }
            }
            if do_early {
                for &(batch, skip, source) in extra_batches {
                    let slice = source.get(skip..).unwrap_or_default();
                    let (alloc, _) = preview_batch_support(&mut alloc_preview, batch, slice, grid, pitch);
                    allocated.extend(alloc);
                }
            }
            if !allocated.is_empty() {
                wet.allocate(encoder, allocated)?;
            }
            if do_early && momentum && !wet.forces_collected_this_frame {
                let mut preview = wet.strokes.clone();
                let mut forces = Vec::new();
                for &(batch, skip, source) in batches.iter().chain(extra_batches.iter()) {
                    let slice = source.get(skip..).unwrap_or_default();
                    if !slice.is_empty() {
                        if !preview.contains_key(&batch.stroke_id)
                            && let Some(first) = slice.iter().find(|d| d.contact[0] > 0.0 && d.flow > 0.0)
                        {
                            let (rec, _, _) = StrokeRecord::open(first, &batch.style, pitch);
                            preview.insert(batch.stroke_id, rec);
                        }
                        if let Some(rec) = preview.get_mut(&batch.stroke_id) {
                            for dab in slice {
                                if let Some((_, Some(force))) = rec.advance(dab, &batch.style) {
                                    forces.extend(rec.copies().map(|copy| force.placed(copy)));
                                }
                            }
                        }
                    }
                    if batch.stroke_end {
                        preview.remove(&batch.stroke_id);
                    }
                }
                wet.layer.push_coarse_forces(&forces);
                wet.forces_collected_this_frame = true;
            }
        }
        if do_early {
            let timed = self.begin_early_coarse(device, queue, encoder);
            let wet = self.state.targets.get_mut(&target).unwrap();
            wet.layer.step_coarse(encoder, uploads)?;
            wet.spread_support(2);
            wet.coarse_done_this_frame = true;
            if timed { self.end_early_coarse(encoder); }
        }
        let mut any_mutated = false;
        let frame = self.frames;
        {
            let wet = self.state.targets.get_mut(&target).unwrap();
            let grid = wet.tiles();
            let collect_forces = momentum && !wet.forces_collected_this_frame;
            let mut forces = Vec::new();
            let mut pending: Option<(StrokeId, Vec<Dab>)> = None;
            let flush = |wet: &mut WetTarget,
                         encoder: &mut CommandEncoder,
                         uploads: &mut crate::Uploads,
                         pending: &mut Option<(StrokeId, Vec<Dab>)>,
                         any_mutated: &mut bool|
             -> Result<(), GpuRasterError> {
                if let Some((stroke_id, gpu_dabs)) = pending.take()
                    && !gpu_dabs.is_empty()
                {
                    let stroke = wet.strokes.get_mut(&stroke_id).unwrap();
                    if stroke.film_frame.is_some_and(|last| last != frame) {
                        wet.layer.refresh_brush_opening(encoder, stroke.slots.iter().fold(0, |mask, slot| mask | 1 << slot))?;
                        stroke.film_frame = None;
                    }
                    if gpu_dabs.iter().any(|dab| dab.release_exposure.abs() > dab.exposure) {
                        stroke.film_frame = Some(frame);
                    }
                    let gpu_dabs = stroke.placed_dabs(&gpu_dabs);
                    for (slot, dabs) in stroke.slots.iter().zip(gpu_dabs.chunks(gpu_dabs.len() / stroke.slots.len())) {
                        wet.layer.inject_stroke(encoder, uploads, *slot, dabs, stroke.ridge_k > 0.0, stroke.shear_k > 0.0)?;
                    }
                    let fresh: Vec<_> = dab_support_tiles(&gpu_dabs, stroke.transport_margin_cells(), wet.layer.pitch().bake_margin(), true, grid).into_iter().filter(|tile| wet.layer.slot(*tile).is_some()).collect();
                    if gpu_dabs.iter().any(|dab| dab.native_contact) {
                        for tile in &fresh { wet.state.written.entry(*tile).or_default().native_contact = true; }
                    }
                    for dab in &gpu_dabs { wet.add_contact_support(dab.centre, dab.sweep, dab.contact_reach_cells); }
                    wet.fresh.extend(fresh);
                    wet.state.stroke = wet.state.stroke.max(stroke_id);
                    *any_mutated = true;
                }
                Ok(())
            };
            for &(batch, slice, closed_edge) in &events {
                if pending.as_ref().is_some_and(|p| p.0 != batch.stroke_id) {
                    flush(wet, encoder, uploads, &mut pending, &mut any_mutated)?;
                }
                if !slice.is_empty() {
                    if !wet.strokes.contains_key(&batch.stroke_id)
                        && let Some(first) = slice.iter().find(|d| d.contact[0] > 0.0 && d.flow > 0.0)
                    {
                        let (mut rec, mut init, tip_cell) = StrokeRecord::open(first, &batch.style, wet.layer.pitch());
                        rec.slots = wet.alloc_brush_slots(rec.copies().count());
                        for (copy, slot) in rec.copies().zip(&rec.slots) {
                            init.tr_45_b[2] = if copy.mirrored() { -1.0 } else { 1.0 };
                            wet.layer.open_brush(encoder, uploads, *slot, &init, placed_cell(copy, tip_cell))?;
                        }
                        wet.strokes.insert(batch.stroke_id, rec);
                    }
                    if let Some(rec) = wet.strokes.get_mut(&batch.stroke_id) {
                        let (_, dabs) = pending.get_or_insert_with(|| (batch.stroke_id, Vec::with_capacity(slice.len())));
                        for dab in slice {
                            if let Some((gpu_dab, force)) = rec.advance(dab, &batch.style) {
                                rec.admit(gpu_dab, dabs);
                                if collect_forces && let Some(force) = force {
                                    forces.extend(rec.copies().map(|copy| force.placed(copy)));
                                }
                            }
                        }
                    }
                }
                if closed_edge {
                    if let Some(rec) = wet.strokes.get_mut(&batch.stroke_id) {
                        let (_, dabs) = pending.get_or_insert_with(|| (batch.stroke_id, Vec::new()));
                        rec.release(dabs);
                    }
                    flush(wet, encoder, uploads, &mut pending, &mut any_mutated)?;
                    if let Some(rec) = wet.strokes.remove(&batch.stroke_id) {
                        wet.free_brush_slots(&rec.slots);
                        for (patch, slot) in rec.resting_patches().zip(&rec.slots) {
                            let alloc = bead_tiles(patch, 0.0, grid);
                            if !alloc.is_empty() {
                                wet.allocate(encoder, alloc)?;
                            }
                            wet.layer.apply_bead(encoder, uploads, &patch, rec.dwell_factor(), *slot)?;
                            let fresh: Vec<_> = bead_tiles(patch, patch.pitch.bake_margin(), grid).into_iter().filter(|tile| wet.layer.slot(*tile).is_some()).collect();
                            wet.add_contact_support(patch.centre, [0.; 2], patch.reach);
                            wet.fresh.extend(fresh);
                            wet.state.stroke = wet.state.stroke.max(batch.stroke_id);
                            any_mutated = true;
                        }
                    }
                }
            }
            flush(wet, encoder, uploads, &mut pending, &mut any_mutated)?;
            if collect_forces && !forces.is_empty() {
                wet.layer.push_coarse_forces(&forces);
            }
            if any_mutated {
                wet.frozen = false;
                wet.state.dry_since = None;
                wet.state.epoch += 1;
                wet.state.inked = paper;
                wet.state.forced_progress = 0.0;
                wet.state.forced_paper_at = paper;
            }
        }
        if any_mutated {
            self.changed(target);
            self.state.timeline.start(now.saturating_duration_since(self.origin).as_nanos() as u64);
        }
        Ok(())
    }

    pub(crate) fn admit_requests(&mut self, encoder: &mut CommandEncoder, target: SourceTarget, admitted: &[[u32; 2]]) -> Result<(), GpuRasterError> {
        if self.target(target).is_none_or(|wet| wet.state.requests.is_empty() && admitted.is_empty()) { return Ok(()); }
        let wet = self.target_mut(target).unwrap();
        wet.state.requests.clear();
        if wet.allocate(encoder, admitted.iter().copied())? { self.changed(target); }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn time_steps(
        &mut self,
        device: &PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut CommandEncoder,
        steps: u64,
        any_early: bool,
        step_full: Option<bool>,
        tiles: u32,
    ) -> bool {
        let sample = self.wants_step_sample();
        self.step_samples += 1;
        let display_hz = self.display_hz;
        let mode_epoch = self.mode_epoch;
        let Some(timer) = self.ensure_timer(device, queue, encoder) else { return false };
        if !sample {
            timer.begun = false;
            return false;
        }
        let id = if any_early {
            let Some(early_id) = timer.early_frame.filter(|_| !timer.early_missed) else {
                timer.begun = false;
                return false;
            };
            early_id
        } else {
            timer.next += 1;
            timer.next
        };
        timer.begun = timer.timer.begin_encoded(encoder.diagnostics(), id);
        if timer.begun {
            timer.steps.insert(id, TimedStep { steps, has_early: any_early, step_full, display_hz, mode_epoch, tiles });
            while timer.steps.len() > TIMED_FRAMES { timer.steps.pop_first(); }
            self.frame_step_sample = Some(id);
            true
        } else {
            false
        }
    }

    pub(crate) fn step(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, uploads: &mut crate::Uploads, encoder: &mut CommandEncoder, now: web_time::Instant)
        -> Result<Vec<SourceTarget>, GpuRasterError> {
        if let Some(timer) = self.timer.as_mut() {
            if timer.timer.has_completed() { timer.timer.resolve_completed(encoder.prologue()); }
            if timer.early.has_completed() { timer.early.resolve_completed(encoder.prologue()); }
        }
        let stepping: Vec<_> = self.state.targets.iter().filter(|(target, wet)| !wet.frozen && !wet.ended
            && !self.staged.iter().flat_map(|frame| &frame.restored).any(|&(t, revision)|
                t == **target && wet.captured == Some((revision, wet.state.projection)))).map(|(&target, _)| target).collect();
        let due = if stepping.is_empty() {
            self.frame_due = None;
            0
        } else {
            self.frame_due.take().unwrap_or_else(|| self.decide_due(now))
        };
        let mut any_full = false;
        let mut any_lattice = false;
        let mut stepped_tiles = 0u32;
        for &target in &stepping {
            if let Some(wet) = self.state.targets.get(&target) {
                if wet.state.momentum { any_full = true; } else { any_lattice = true; }
                stepped_tiles = stepped_tiles.saturating_add(wet.layer.tile_count());
            }
        }
        let step_full = match (any_full, any_lattice) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        };
        self.frame_steps = due;
        self.frame_step_full = step_full;
        self.frame_step_tiles = stepped_tiles;
        if due == 0 { self.stop_when_dry(); return Ok(Vec::new()); }
        let any_early = stepping.iter().any(|target| self.state.targets.get(target).is_some_and(|wet| wet.coarse_done_this_frame));
        let timed = self.time_steps(device, queue, encoder, due, any_early, step_full, stepped_tiles);
        for &target in &stepping { self.touch_step(target); }
        for &target in &stepping {
            let wet = self.state.targets.get_mut(&target).unwrap();
            if wet.state.momentum && wet.state.clear_coarse_on_resume {
                wet.state.clear_coarse_on_resume = false;
                wet.layer.clear_coarse_velocity(encoder);
            }
        }
        let start_paper = self.state.timeline.paper();
        for step_i in 0..due {
            for &target in &stepping {
                let wet = self.state.targets.get_mut(&target).unwrap();
                let tick = self.state.timeline.tick(wet.paper_offset);
                if !wet.state.momentum || (step_i == 0 && std::mem::take(&mut wet.coarse_done_this_frame)) {
                    wet.layer.step_lattice(encoder, uploads, tick)?;
                    wet.spread_support(2);
                } else {
                    wet.layer.coarse.hold_contacts(wet.strokes.values().flat_map(StrokeRecord::held_drags));
                    wet.layer.step(encoder, uploads, tick)?;
                    wet.spread_support(4);
                }
                wet.state.stepped += 1;
                self.changed(target);
            }
            self.state.timeline.advance();
        }
        if let Some(timer) = self.timer.as_mut().filter(|_| timed) { timer.timer.end_encoded(encoder.diagnostics()); }
        let paper = self.state.timeline.paper();
        for &(target, revision) in self.staged.iter().flat_map(|frame| &frame.restored) {
            if let Some(wash) = self.state.targets.get_mut(&target).filter(|wash| wash.captured == Some((revision, wash.state.projection))) {
                wash.paper_offset += paper - start_paper;
            }
        }
        for &target in &stepping {
            let wet = self.state.targets.get_mut(&target).unwrap();
            advance_forced(wet, paper, self.evaporation);
            if wet.state.forced_progress >= FORCED_PAPER as f64 { freeze(wet, &mut self.state.freezes); }
        }
        Ok(stepping)
    }

    pub(crate) fn sample_activity(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, targets: &[SourceTarget]) {
        let paper = self.state.timeline.paper();
        for &target in targets {
            if self.state.targets.get(&target).is_some_and(|wet| wet.state.samples.len() < SAMPLES) {
                self.read_activity(device, encoder, target, paper.saturating_sub(self.state.targets[&target].paper_offset));
            }
        }
    }

    fn read_activity(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, target: SourceTarget, paper: u64) {
        self.tickets += 1;
        let ticket = self.tickets;
        let wet = self.state.targets.get_mut(&target).unwrap();
        let (readback, size) = wet.layer.sample(encoder);
        wet.state.samples.push_back(Sample { ticket, session: wet.session, paper, epoch: wet.state.epoch, steps: wet.state.stepped, taken: wet.layer.steps(), slots: wet.layer.residents().into(), words: None });
        let (session, sender) = (wet.session, self.sender.clone());
        crate::raster::map_then(device, Some(encoder), &readback, size,
            |bytes| {
                let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
                let split = words.len().saturating_sub(4);
                let coarse_moving = words.get(split + 1).copied().unwrap_or(0) != 0;
                Ok((words[..split].into(), coarse_moving))
            },
            move |words| { let _ = sender.send(Activity { target, session, ticket, words: words.ok() }); });
    }

    fn drain_step_timer(&mut self) {
        let mut timed = [crate::frame_timing::GpuFrameSample::default(); TIMED_FRAMES];
        let ready_costs: Vec<(u64, u64, u64, TimedStep)> = self.timer.as_mut().map_or_else(Vec::new, |timer| {
            let count = timer.timer.take_into(&mut timed);
            for sample in &timed[..count] {
                if timer.steps.contains_key(&sample.frame) {
                    timer.step_results.insert(sample.frame, (sample.status == 1).then_some(sample.elapsed_ns));
                }
            }
            let ecount = timer.early.take_into(&mut timed);
            for sample in &timed[..ecount] {
                if timer.steps.contains_key(&sample.frame) {
                    timer.early_results.insert(sample.frame, (sample.status == 1).then_some(sample.elapsed_ns));
                }
            }
            let ready: Vec<u64> = timer.steps.iter().filter_map(|(&frame, info)| {
                (timer.step_results.contains_key(&frame) && (!info.has_early || timer.early_results.contains_key(&frame))).then_some(frame)
            }).collect();
            let mut out = Vec::new();
            for frame in ready {
                let info = timer.steps.remove(&frame).unwrap();
                let step_ns = timer.step_results.remove(&frame).flatten();
                let early_ns = if info.has_early { timer.early_results.remove(&frame).flatten() } else { Some(0) };
                if let (Some(s), Some(e)) = (step_ns, early_ns) {
                    let total_ns = s.saturating_add(e);
                    out.push((frame, total_ns, total_ns / info.steps, info));
                }
            }
            timer.step_results.retain(|frame, _| timer.steps.contains_key(frame));
            timer.early_results.retain(|frame, _| timer.steps.contains_key(frame));
            out
        });
        for (frame, total_ns, per_step_ns, info) in ready_costs {
            if info.mode_epoch != self.mode_epoch || info.display_hz != self.display_hz {
                self.pending_frame_gpu.remove(&frame);
                continue;
            }
            if let Some(gpu_ns) = self.pending_frame_gpu.remove(&frame) {
                self.ladder.note_non_tick(gpu_ns.saturating_sub(total_ns));
                if let Some(full) = info.step_full {
                    self.ladder.record_step(per_step_ns, full, info.tiles);
                }
            } else if let Some(timer) = self.timer.as_mut() {
                timer.totals.insert(frame, (total_ns, per_step_ns, info));
                while timer.totals.len() > TIMED_FRAMES { timer.totals.pop_first(); }
            }
        }
    }

    pub(crate) fn receive(&mut self) -> Vec<SourceTarget> {
        self.drain_step_timer();
        while let Ok(activity) = self.receiver.try_recv() {
            for saved in self.history.iter_mut().chain(self.staged.iter_mut().flat_map(|stage| &mut stage.saved)).filter(|saved| saved.target == activity.target) {
                if let Some(sample) = activity.requested(&mut saved.state.samples) {
                    sample.words = Some(activity.words.clone());
                }
            }
            let Some(wet) = self.state.targets.get_mut(&activity.target) else { continue };
            let Some(sample) = activity.requested(&mut wet.state.samples) else { continue };
            sample.words = Some(activity.words);
        }
        let freezes = &mut self.state.freezes;
        let evaporation = self.evaporation;
        for wet in self.state.targets.values_mut() {
            while wet.state.samples.front().is_some_and(|sample| sample.words.is_some()) {
                let sample = wet.state.samples.pop_front().unwrap();
                observe(wet, sample, evaporation, freezes, &mut self.changes);
            }
        }
        let mut settled = Vec::new();
        let targets = &self.state.targets;
        self.state.captures.retain(|capture| {
            let wash = targets.get(&capture.target).filter(|wet| wet.session == capture.session);
            if capture.revision.failed() {
                if wash.is_some_and(|wet| wet.ended && wet.ending == Some(capture.revision.identity())) { settled.push(capture.target); }
                return false;
            }
            if !capture.revision.host_backed() { return true; }
            if wash.is_some_and(|wet| wet.state.projection == capture.projection && (wet.frozen || wet.ended)) {
                settled.push(capture.target);
            }
            false
        });
        settled
    }

    pub(crate) fn history_headroom(&self) -> u64 {
        let capture = self.state.targets.values().filter(|wet| !wet.frozen && !wet.ended).map(|wet|
            super::history::Fields::bytes(&wet.layer).min(WET_HISTORY_BYTES));
        capture.chain(self.history.iter().map(|saved| saved.restore_bytes)).max().unwrap_or(0)
    }
    pub(crate) fn evictable_history(&self) -> u64 {
        self.history.iter().filter(|saved| Arc::strong_count(&saved.charge) == 1).map(|saved| saved.charge.bytes()).sum()
    }

    pub(crate) fn release_history(&mut self, mut bytes: u64) -> u64 {
        self.history.retain(|saved| {
            if bytes == 0 || Arc::strong_count(&saved.charge) != 1 { return true; }
            bytes = bytes.saturating_sub(saved.charge.bytes());
            false
        });
        bytes
    }

    pub(super) fn remember_history(&mut self, target: SourceTarget, revision: RasterIdentity, ending: bool, tier: &Arc<crate::residency::Tier>, encoder: &mut CommandEncoder) {
        let Some(wet) = self.target(target).filter(|wet| !wet.frozen && wet.strokes.is_empty() && wet.layer.tile_count() > 0) else { return };
        let bytes = super::history::Fields::bytes(&wet.layer);
        let Some(staged) = &self.staged else { return };
        let staged_bytes: u64 = staged.saved.iter().map(|s| s.charge.bytes()).sum();
        if bytes + staged_bytes > WET_HISTORY_BYTES { return; }
        let Ok(room) = tier.admit_unevicted(crate::residency::Class::Refinement, bytes) else { return };
        let charge = Arc::new(room.charge());
        encoder.hold(charge.clone());
        let wet = &self.state.targets[&target];
        let fields = super::history::Fields::capture(&wet.layer, encoder);
        let restore_bytes = fields.working_bytes();
        let saved = SavedWash { target, revision, fields, restore_bytes, state: wet.state.clone(), mark: self.watermark(target),
            paper: self.state.timeline.paper().saturating_sub(wet.paper_offset), charge, confirmed: ending };
        self.staged.as_mut().unwrap().saved.push(saved);
    }

    pub(super) fn confirm_predecessor(&mut self, target: SourceTarget, tier: &Arc<crate::residency::Tier>, encoder: &mut CommandEncoder) {
        if let Some((revision, _)) = self.target(target).and_then(|wet| wet.captured)
            && self.history.iter().any(|saved| saved.target == target && saved.revision == revision) {
            self.staged.as_mut().unwrap().confirmed.push((target, revision));
        } else if let Some(wet) = self.target(target)
            && let Some((revision, projection)) = wet.captured
            && projection == wet.state.projection {
            self.remember_history(target, revision, true, tier, encoder);
        }
    }

    pub(super) fn restore_input(&self, target: SourceTarget, revision: RasterIdentity, extent: [u32; 2]) -> Option<&SavedWash> {
        self.history.iter().rev().find(|s| s.target == target && s.revision == revision && s.fields.extent() == extent)
    }

    pub(super) fn rewind(&mut self, device: &PipelineDevice, tier: &Arc<crate::residency::Tier>, encoder: &mut CommandEncoder,
        (target, revision): (SourceTarget, RasterIdentity), upcoming: Option<&[[u32; 2]]>, now: web_time::Instant) -> Result<(), GpuRasterError> {
        self.forget(target);
        self.staged.as_mut().unwrap().restored.push((target, revision));
        let Some(extra) = upcoming else { return Ok(()) };
        let Some(saved) = self.history.iter().rev().find(|s| s.target == target && s.revision == revision) else { return Ok(()) };
        let mut capacity = saved.fields.tiles.clone();
        if !extra.is_empty() {
            capacity.extend_from_slice(extra);
            capacity.sort_unstable();
            capacity.dedup();
        }
        let bytes = if extra.is_empty() { saved.restore_bytes } else {
            WetLayer::atlas_bytes(saved.fields.extent(), &capacity, self.pitch)
        };
        let Ok(room) = tier.admit_unevicted(crate::residency::Class::Refinement, bytes) else { return Ok(()) };
        let saved = saved.clone();
        let mut layer = match saved.fields.restore(device, encoder, &capacity) {
            Ok(layer) => layer,
            Err(GpuRasterError::StrokeMemory) => { encoder.hold(room); return Ok(()); }
            Err(error) => return Err(error),
        };
        layer.select(saved.state.selection.as_ref().and_then(|clip| clip.buffer.as_ref()));
        encoder.hold(saved.charge);
        let offset = self.state.timeline.paper().saturating_sub(saved.paper);
        self.mark(target, saved.mark);
        let wet = self.create(target, layer, saved.state, room.charge());
        wet.paper_offset = offset;
        wet.captured = Some((revision, wet.state.projection));
        self.state.timeline.start(now.saturating_duration_since(self.origin).as_nanos() as u64);
        Ok(())
    }

    pub(crate) fn pending_status(&self) -> WetStatus {
        let staged = self.staged.as_ref().map(|s| &s.targets);
        let committed = self.state.targets.iter().filter(|(target, _)| !staged.is_some_and(|s| s.contains_key(*target)))
            .map(|(&target, wet)| (target, wet));
        let prior = staged.into_iter().flatten().filter_map(|(&target, prior)| match prior {
            Prior::Absent => None,
            Prior::Whole(wet) => Some((target, wet.as_ref())),
            Prior::Stepped(_) => self.state.targets.get(&target).map(|wet| (target, wet)),
        });
        WetStatus {
            wet: committed.chain(prior).map(|(target, wet)| layer_render::WetLayerStatus {
                target, stroke: wet.state.stroke, current_capture: None,
            }).collect(),
            restores: Some(Vec::new()), ..Default::default()
        }
    }

    pub(crate) fn status(&mut self, now: u64) -> WetStatus {
        let quiet: Vec<_> = self.still()
            .filter(|(target, freeze)| self.quiet.get(target).is_none_or(|(quiet, at)| quiet != freeze || now.saturating_sub(*at) >= QUIET_REPEAT.as_nanos() as u64))
            .collect();
        for &(target, freeze) in &quiet { self.quiet.insert(target, (freeze, now)); }
        let targets = &self.state.targets;
        self.quiet.retain(|target, _| targets.contains_key(target));
        WetStatus {
            wet: targets.iter().map(|(&target, wash)| layer_render::WetLayerStatus {
                target, stroke: wash.state.stroke,
                current_capture: wash.captured.filter(|&(_, projection)| !wash.ended && wash.ending.is_none() && projection == wash.state.projection)
                    .map(|(id, _)| id),
            }).collect(), dropped: std::mem::take(&mut self.dropped), quiet,
            unowned: std::mem::take(&mut self.unowned), restores: Some(std::mem::take(&mut self.restored)),
        }
    }

    fn stop_when_dry(&mut self) {
        if self.state.targets.values().all(|wet| wet.frozen || wet.ended) {
            self.state.timeline.stop();
        }
    }
}

fn advance_forced(wet: &mut WetTarget, paper: u64, evaporation: f32) {
    let current = paper.saturating_sub(wet.paper_offset);
    let delta = current.saturating_sub(wet.state.forced_paper_at);
    if delta > 0 {
        wet.state.forced_progress += delta as f64 * f64::from(evaporation.max(0.0));
        wet.state.forced_paper_at = current;
    }
}

fn settled_paper(evaporation: f32) -> u64 {
    if evaporation > 0.0 {
        (SETTLED_PAPER as f64 / f64::from(evaporation)).ceil().min(u64::MAX as f64) as u64
    } else {
        u64::MAX
    }
}

fn observe(wet: &mut WetTarget, sample: Sample, evaporation: f32, freezes: &mut u64, changes: &mut Vec<Option<f32>>) {
    let observed = std::mem::replace(&mut wet.state.observed, sample.steps);
    let Some(Some((words, coarse_moving))) = sample.words else {
        wet.state.dry_since = None;
        for written in wet.state.written.values_mut() { written.peak = None; }
        return;
    };
    if sample.epoch == wet.state.epoch && !coarse_moving {
        wet.layer.set_coarse_moving(false);
    }
    let mut wettest = 0f32;
    let mut add = |slot: u32, change: f32| {
        if changes.len() <= slot as usize { changes.resize(slot as usize + 1, None); }
        *changes[slot as usize].get_or_insert(0.) += change;
    };
    wet.layer.observe(sample.taken);
    for &(slot, tile, generation) in sample.slots.iter() {
        let Some(&[water, edges, step_change, borders, carry_change]) = words.get(slot as usize * 5..).and_then(<[u32]>::first_chunk) else { continue };
        if wet.layer.resident(slot) != Some((tile, generation)) { continue; }
        let water = f32::from_bits(water);
        if water == 0. { wet.layer.quiet(slot); }
        wettest = wettest.max(water);
        for bit in (0..4).filter(|bit| edges & (1 << bit) != 0) {
            let Some(neighbour) = wet.neighbour(tile, BORDERS[bit]) else { continue };
            if wet.layer.slot(neighbour).is_none() && !wet.frozen && !wet.ended { wet.state.requests.insert(neighbour); }
        }
        let change = f32::from_bits(step_change) + f32::from_bits(carry_change);
        add(slot, change);
        for slot in (0..BORDERS.len()).filter(|bit| borders & (1 << bit) != 0).filter_map(|bit| wet.layer.slot(wet.neighbour(tile, BORDERS[bit])?)) {
            add(slot, change);
        }
    }
    for (slot, change) in changes.drain(..).enumerate() {
        let (Some(change), Some((tile, _))) = (change, wet.layer.resident(slot as u32)) else { continue };
        let written = wet.state.written.entry(tile).or_default();
        written.drift += sample.steps.saturating_sub(observed.max(written.since)) as f32 * change;
        written.peak = Some(change);
    }
    if wet.frozen || wet.ended || sample.epoch != wet.state.epoch { return; }
    if wettest >= SETTLE { wet.state.dry_since = None; return; }
    let since = *wet.state.dry_since.get_or_insert(sample.paper);
    if sample.paper.saturating_sub(since) >= settled_paper(evaporation) { freeze(wet, freezes); }
}

fn freeze(wet: &mut WetTarget, freezes: &mut u64) {
    *freezes += 1;
    wet.frozen = true;
    wet.freeze = *freezes;
    wet.state.requests.clear();
}

#[cfg(test)]
mod rewind_tests {
    use super::*;

    #[test]
    fn a_rewound_wash_accepts_only_activity_requested_at_its_checkpoint() {
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let mut saved = VecDeque::from([Sample { ticket: 11, session: 3, paper: 24, epoch: 1, steps: 4, taken: 4,
            slots: Arc::from([]), words: None }]);
        let mut restored = saved.clone();
        let activity = |session, ticket| Activity { target, session, ticket, words: Some((Arc::from([2u32]), true)) };
        for queue in [&mut saved, &mut restored] {
            assert!(activity(3, 12).requested(queue).is_none());
            assert!(activity(4, 11).requested(queue).is_none());
            let completed = activity(3, 11);
            let sample = completed.requested(queue).unwrap();
            sample.words = Some(completed.words);
            assert_eq!(queue[0].words.as_ref().unwrap().as_ref().unwrap().0.as_ref(), [2]);
        }
    }
    #[test]
    fn sixty_four_tiles_with_shared_bases_fit_the_rewind_copy_budget() {
        let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let tier = Arc::new(crate::residency::Tier::default());
        tier.set_limit(1024 * 1024 * 1024, 0);
        let mut wet = Wet::default();
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let tiles: Vec<[u32; 2]> = (0..8).flat_map(|y| (0..8).map(move |x| [x, y])).collect();
        let extent = [8 * TILE_PIXELS; 2];
        let paper = wet.flat_paper(&r.device, &r.queue);
        let mut layer = WetLayer::new_for_tiles(&r.device, super::super::pipelines(&r).clone(), paper, super::super::Grain::FLAT, extent, &tiles).unwrap();
        let mut encoder = CommandEncoder::new(&r.device, &Default::default());
        assert_eq!(layer.allocate_batch(&mut encoder, &tiles), Some(true));
        assert_eq!(layer.tile_count(), 64);
        let copy_bytes = super::super::history::Fields::bytes(&layer);
        let base_bytes = tiles.len() as u64 * PAGE_BYTES;
        assert!(copy_bytes < WET_HISTORY_BYTES && copy_bytes + base_bytes > WET_HISTORY_BYTES);
        let charge = tier.charge(layer.bytes());
        let context = Context { paper: None, selection: None, alpha_locked: false };
        wet.begin();
        let wash = wet.create(target, layer, WashState::new(context), charge);
        for &tile in &tiles {
            let page = crate::test_support::page_texture(&r, wgpu::TextureFormat::Rgba32Float);
            wash.state.bases.insert(tile, Some(WetBase { view: page.create_view(&Default::default()), charge: Arc::new(tier.charge(PAGE_BYTES)) }));
        }
        wash.state.stroke = StrokeId(1);
        let revision = RasterRevision::pending().identity();
        let before = tier.used();
        wet.remember_history(target, revision, true, &tier, &mut encoder);
        assert_eq!(wet.staged.as_ref().unwrap().saved.len(), 1, "a 64-tile copy is {copy_bytes} bytes; its {base_bytes} bytes of live bases are shared, not copied");
        assert_eq!(tier.used() - before, copy_bytes, "charge only the new checkpoint buffer");
        encoder.submit(&r.queue).unwrap();
        crate::test_support::complete_device(&r.device);
        wet.accept(&tier, &r.queue);
        assert!(wet.restore_input(target, revision, extent).is_some(), "the 64-tile checkpoint remains available");
        wet.begin();
        let mut restore = CommandEncoder::new(&r.device, &Default::default());
        wet.rewind(&r.device, &tier, &mut restore, (target, revision), Some(&[]), web_time::Instant::now()).unwrap();
        restore.submit(&r.queue).unwrap();
        crate::test_support::complete_device(&r.device);
        wet.accept(&tier, &r.queue);
        assert_eq!(wet.target(target).map(|wash| wash.layer.tile_count()), Some(64), "rewind restores all saved tiles");
    }

    #[test]
    fn coarse_span_limit_matches_physical_bound() {
        for p in [CellPitch::Fine, CellPitch::Coarse] {
            let px = p.cell_pixels() as f32;
            for hw in [4.0f32, 8., 12., 16., 32., 64., 256.] {
                assert!((super::Span::limit(hw / px, p) * px - (0.5 * hw).min(4.).max(0.25 * hw)).abs() < 1e-5);
            }
        }
    }
}
