use super::dynamics::Draft;
use super::sub_tool::SubTool;
use super::super::box_resize_gray;
use layer_core::{BrushAccumulation, BrushWetMix, ColorMixSpace, GrainPlacement, WetTransparency};
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

const RUNNING: i64 = 1;
const SMEAR: i64 = 2;
const CLOSEST_STAMPS: f32 = 0.02;
const STAMPS_KEPT_AT_FULL_STRETCH: f32 = 14.0;

pub(in crate::brush_files) fn paint_mixing(amount: f32, density: f32, stretch: f32, spacing: f32, bare: BareCanvas) -> [(&'static str, f32); 5] {
    let kept_stamps = STAMPS_KEPT_AT_FULL_STRETCH * stretch;
    let kept_per_stamp = kept_stamps / (1.0 + kept_stamps);
    let kept = kept_per_stamp.powf(BrushWetMix::PULL_STEP_DIAMETERS / spacing);
    let (laid, picked_up) = (density * bare.weighted, (1.0 - density) * bare.whole_footprint);
    let fresh = (1.0 - kept) * laid / (laid + picked_up).max(f32::EPSILON);
    let mut pull = (kept / (1.0 - fresh).max(f32::EPSILON)).min(1.0);
    if fresh > 1.0 - 0.8 * pull {
        pull = (kept / 0.8).sqrt().min(1.0);
    }
    let room = 1.0 - 0.8 * pull;
    let load = fresh / room;
    let (charge, dilution) = if load < density {
        let dilution = (1.0 - load / density) / (1.0 - 0.75 * load / density);
        let charge = density / (1.0 - 0.75 * dilution);
        if charge < 1.0 { (charge, dilution) } else { (1.0, 1.0 - load) }
    } else {
        ((density + load.min(1.0)) / 2.0, 0.0)
    };
    let (laid, over) = (charge * (1.0 - dilution) * room, amount.powf(2.5) * (1.0 - kept));
    let over_paint = if amount >= 1.0 { 1.0 } else if over < laid { over / laid - 1.0 } else { (over - laid) / (1.0 - laid).max(f32::EPSILON) };
    [("charge", charge), ("dilution", dilution), ("pull", pull), ("over_paint", over_paint), ("average_pickup", 1.0)]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::brush_files) struct BareCanvas {
    pub weighted: f32,
    pub whole_footprint: f32,
}

impl BareCanvas {
    fn mean(all: impl Iterator<Item = Self>) -> Self {
        let (count, sum) = all.fold((0.0, [0.0; 2]), |(count, [a, b]), one| (count + 1.0, [a + one.weighted, b + one.whole_footprint]));
        if count == 0.0 { return Self { weighted: 1.0, whole_footprint: 1.0 }; }
        Self { weighted: sum[0] / count, whole_footprint: sum[1] / count }
    }
}

const PRINT_SIDE: u32 = 48;

pub(in crate::brush_files) struct TipPrint(Vec<f32>);

impl TipPrint {
    pub(in crate::brush_files) fn of_image(w: u32, h: u32, ink: &[u8]) -> Self {
        let scale = PRINT_SIDE as f32 / w.max(h).max(1) as f32;
        let [across, down] = [w, h].map(|side| ((side as f32 * scale).round() as u32).max(1));
        let small = box_resize_gray(w, h, ink, across, down);
        let [left, top] = [across, down].map(|side| (PRINT_SIDE - side) / 2);
        let mut print = vec![0.0; (PRINT_SIDE * PRINT_SIDE) as usize];
        for (at, ink) in small.into_iter().enumerate() {
            let (x, y) = (left + at as u32 % across, top + at as u32 / across);
            print[(y * PRINT_SIDE + x) as usize] = f32::from(ink) / 255.0;
        }
        Self(print)
    }

    pub(in crate::brush_files) fn round(hardness: f32) -> Self {
        let radius = PRINT_SIDE as f32 / 2.0;
        Self((0..PRINT_SIDE * PRINT_SIDE).map(|at| {
            let [x, y] = [at % PRINT_SIDE, at / PRINT_SIDE].map(|v| v as f32 + 0.5 - radius);
            let edge = ((radius - x.hypot(y)) / (radius * (1.0 - hardness)).max(1.0)).clamp(0.0, 1.0);
            edge * edge * (3.0 - 2.0 * edge)
        }).collect())
    }

    fn ink_at(&self, x: f32, y: f32) -> f32 {
        let (left, top) = (x.floor(), y.floor());
        let ink = |x: f32, y: f32| {
            let inside = [x, y].iter().all(|v| (0.0..PRINT_SIDE as f32).contains(v));
            if inside { self.0[y as usize * PRINT_SIDE as usize + x as usize] } else { 0.0 }
        };
        let row = |y: f32| ink(left, y) + (ink(left + 1.0, y) - ink(left, y)) * (x - left);
        row(top) + (row(top + 1.0) - row(top)) * (y - top)
    }

    pub(in crate::brush_files) fn bare_canvas(&self, spacing: f32, heading: f32, stretch: f32) -> BareCanvas {
        let bare = |spacing: f32, at_once: u32| {
            let step = spacing * PRINT_SIDE as f32;
            let (sin, cos) = heading.sin_cos();
            let stamps = (std::f32::consts::SQRT_2 / spacing).ceil() as u32;
            self.0.iter().enumerate().filter(|(_, ink)| **ink > 0.0).map(move |(at, &ink)| {
                let [x, y] = [at as u32 % PRINT_SIDE, at as u32 / PRINT_SIDE].map(|v| v as f32);
                let missed = |n: u32| 1.0 - self.ink_at(x + cos * step * n as f32, y - sin * step * n as f32);
                let (all, _) = (1..=stamps + at_once).rev().fold((0.0, 1.0), |(all, clear), n| {
                    let clear = clear * missed(n);
                    (all + if n <= at_once { clear } else { 0.0 }, clear)
                });
                (ink, all / at_once as f32)
            })
        };
        let step = spacing / BrushWetMix::substeps(spacing, stretch) as f32;
        let (kept, inked) = bare(step, BrushWetMix::stamps_at_once(step) as u32).fold((0.0, 0.0), |(kept, inked), (ink, missed)| (kept + ink * ink * missed, inked + ink));
        let (whole, touched) = bare(spacing, 1).fold((0.0, 0.0), |(whole, touched), (_, missed)| (whole + missed, touched + 1.0));
        BareCanvas { weighted: kept / inked.max(f32::EPSILON), whole_footprint: whole / f32::max(touched, 1.0) }
    }
}

impl SubTool<'_> {
    pub(super) fn mix(&self, draft: &mut Draft, untextured: bool, one_particle: bool, prints: &[Rc<TipPrint>]) -> bool {
        let share = |column: &str| self.num(column).map_or(0.5, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
        let mode = self.num("brushwatercolor").map_or(0, |v| v as i64);
        let (amount, stretch) = (share("brushmixcolor"), share("brushmixcolorextension"));
        let density = if mode == SMEAR { 1.0 } else { share("brushmixalpha") };
        let pigment = self.is("brushcolormixingmode", 1.0) || self.num("brushlmslinearity").is_some_and(|v| v > 0.0);
        let driven = |column: &str| self.effector(column).filter(|eff| eff.drivers != 0);
        let mix_as_one = (untextured || draft.get("grain_placement") == Some(GrainPlacement::PerStroke as u8 as f32))
            && mode == 0
            && density > 0.0
            && !pigment
            && !self.on("usedualbrush")
            && !self.on("compositemode")
            && (one_particle || !self.on("brushusespray"))
            && ["brushmixcoloreffector", "brushmixalphaeffector"].into_iter().filter_map(driven).all(|eff| eff.only_pressure())
            && driven("brushmixcolorextensioneffector").is_none();
        draft.set("overlap", BrushAccumulation::Flow as u8 as f32);
        draft.set("color_mixing", f32::from(if pigment { ColorMixSpace::Paint } else { ColorMixSpace::Classic } as u8));
        if mix_as_one {
            let kept = 20.0 * stretch;
            let pressed = |column: &str| driven(column).and_then(|eff| eff.under_pressure()).unwrap_or_else(|| vec![(0.0, 1.0), (1.0, 1.0)]);
            let charge: Vec<_> = pressed("brushmixcoloreffector").into_iter().map(|(x, y)| (x, (amount * y).powi(2))).collect();
            let dilution: Vec<_> = pressed("brushmixalphaeffector").into_iter().map(|(x, y)| (x, 1.0 - density * y)).collect();
            draft.follow_pressure("charge", &charge);
            draft.follow_pressure("dilution", &dilution);
            draft.set_all([("pull", kept / (1.0 + kept)), ("attack", 1.0)]);
            return true;
        }
        let spacing = draft.get("spacing").unwrap_or(0.1).max(CLOSEST_STAMPS);
        draft.set("spacing", spacing);
        let angle = draft.get("angle").unwrap_or(0.0);
        let headings = if draft.get("angle_follow") == Some(1.0) { vec![angle] } else { vec![angle, angle + FRAC_PI_2] };
        let bare = BareCanvas::mean(prints.iter().flat_map(|print| headings.iter().map(|&heading| print.bare_canvas(spacing, heading, stretch))));
        draft.set_all(paint_mixing(amount, density, stretch, spacing, bare));
        if density == 0.0 { draft.set("wet_transparency", WetTransparency::Smear as u8 as f32); }
        if density > 0.0 && mode != SMEAR && let Some(eff) = self.effector("brushmixalphaeffector") {
            draft.follow("charge", &eff, 5);
        }
        if mode == RUNNING {
            let blur = self.num("brushblur").map_or(0.3, |v| (v / 100.0).clamp(0.0, 1.0) as f32);
            if blur > 0.0 { draft.set("blur", blur); }
        }
        false
    }
}
