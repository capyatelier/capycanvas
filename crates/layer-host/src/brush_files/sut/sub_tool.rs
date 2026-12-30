use super::dynamics::{Draft, Dynamic, Effector, ends_change_nothing, size_taper, spray_reach_rules};
use super::materials::{Materials, ReadTip, pattern_keys};
use super::mixing::TipPrint;
use super::texture::ribbon_texture;
use super::{ColIndex, Losses};
use super::super::sqlite::Value;
use super::super::{BrushJobBudget, FLATTEST_TIP, largest_brush_size, normalize_angle_radians};
use layer_core::recipe::Rule;
use layer_core::{BrushAccumulation, BrushBlendMode, BrushTaper, BrushTipOrder, MAX_BRUSH_SCATTER_DIAMETERS, MAX_BRUSH_STAMP_COUNT, TaperMode};
use layer_ui::brush_pack::{BrushImportNote, BrushImportRefusal};
use layer_ui::{CurveOverrides, SavedBrushTexture, SavedBrushTip};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

const CONTINUOUS_PLOT_RATE_HZ: f32 = 100.0;
const GAP_FLOW: f32 = 3.0;

pub(super) struct SubTool<'a> {
    pub(super) columns: &'a ColIndex,
    pub(super) row: &'a [Value],
    pub(super) px_per_mm: f64,
    pub(super) used_millimetres: Cell<bool>,
}

pub(super) struct ReadSubTool {
    pub(super) settings: BTreeMap<String, f32>,
    pub(super) curves: CurveOverrides,
    pub(super) tip: SavedBrushTip,
    pub(super) texture: SavedBrushTexture,
    pub(super) rules: Vec<Rule>,
    pub(super) mix_as_one: bool,
    pub(super) notes: Vec<BrushImportNote>,
}

struct Shape { thin_side: f32, turned: f32 }

struct Particles { size: f64, jitter: f64, spacing: f64, across: f64, swing: f64, reach: Option<(Effector, Option<f64>)> }

impl<'a> SubTool<'a> {
    pub(super) fn num(&self, column: &str) -> Option<f64> { self.columns.get(self.row, column).and_then(Value::as_real).filter(|v| v.is_finite()) }

    pub(super) fn is(&self, column: &str, value: f64) -> bool { self.num(column) == Some(value) }

    pub(super) fn on(&self, column: &str) -> bool { self.num(column).is_some_and(|v| v != 0.0) }

    pub(super) fn blob(&self, column: &str) -> Option<&'a [u8]> { self.columns.get(self.row, column).and_then(Value::as_blob) }

    pub(super) fn percent(&self, column: &str, least: f64) -> Option<f32> { self.num(column).filter(|v| (least..=100.0).contains(v)).map(|v| (v / 100.0) as f32) }

    pub(super) fn effector(&self, column: &str) -> Option<Effector> { self.blob(column).and_then(Effector::read) }

    fn length(&self, column: &str, unit: &str) -> Option<f32> {
        let (unit, value) = (self.num(unit).unwrap_or(0.0), self.num(column)?);
        let px = if unit == 0.0 {
            value
        } else if unit == 2.0 {
            self.used_millimetres.set(true);
            value * self.px_per_mm
        } else { return None };
        (px > 0.0).then_some(px as f32)
    }

    pub(super) fn read(&self, materials: &mut Materials, budget: &mut BrushJobBudget, losses: &mut Losses) -> Result<ReadSubTool, BrushImportRefusal> {
        let mut draft = Draft::new();
        let in_pixels = !self.on("brushusespray") && !self.on("brushsizeunit");
        let brush_size = self.length("brushsize", "brushsizeunit").unwrap_or(24.0).clamp(0.5, if in_pixels { largest_brush_size() } else { 2048.0 });
        draft.set("size", brush_size);
        self.paint(&mut draft);
        self.color_changes(&mut draft);
        let (mixing, shape) = (self.on("brushusewatercolor"), self.shape());
        let ReadTip { tip, mut prints, strip } = self.tip(shape.turned, mixing, materials, budget, losses)?;
        let mut gap_scale = shape.thin_side;
        if matches!(tip, SavedBrushTip::Round) && let Some(hardness) = self.percent("brushhardness", 0.0) {
            draft.set("hardness", hardness);
            prints = vec![Rc::new(TipPrint::round(hardness))];
            gap_scale *= (3.5 - 2.5 * hardness).min(3.0);
        }
        draft.set("roundness", shape.thin_side);
        self.angle(&mut draft, shape.turned);
        let gap = self.gap(&mut draft, gap_scale);
        self.spray(&mut draft, brush_size);
        for (priority, (column, base)) in [
            ("brushsizeeffector", "size"),
            ("brushopacityeffector", "opacity"),
            ("brushfloweffector", "flow"),
            ("brushthicknesseffector", "roundness"),
        ].into_iter().enumerate() {
            if let Some(eff) = self.effector(column) { draft.follow(base, &eff, priority as u8); }
        }
        self.taper(&mut draft, brush_size);
        let particles = self.particles(&draft, gap);
        let one_particle = particles.is_some() && self.is("brushspraydensity", 1.0) && self.effector("brushspraydensityeffector").is_none_or(|eff| eff.drivers == 0);
        let spray_rules = particles.map_or_else(Vec::new, |particles| particles.write(&mut draft));
        let darkens_once = self.darkens_once(&draft);
        if darkens_once { draft.set("overlap", BrushAccumulation::Max as u8 as f32); }
        let notes = self.edges(&mut draft, &tip);
        let thinned_by_gap = self.is("brushadjustflowbyinterval", 1.0) && !darkens_once && (!self.is("brushribbon", 1.0) || self.is("brushusespray", 1.0));
        let gap_flow = |draft: &Draft| if thinned_by_gap { (draft.get("spacing").unwrap_or(0.1) / shape.thin_side * GAP_FLOW).min(1.0) } else { 1.0 };
        let (texture, contact_rules) = match strip {
            Some(strip) => (ribbon_texture(&mut draft, strip), Vec::new()),
            None => {
                let gap_flow = gap_flow(&draft);
                self.paper(&mut draft, gap_flow, mixing, materials, budget, losses)?
            }
        };
        let mix_as_one = mixing && self.mix(&mut draft, texture == SavedBrushTexture::Off, one_particle, &prints);
        if thinned_by_gap { draft.set("flow", (draft.get("flow").unwrap_or(1.0) * gap_flow(&draft)).min(1.0)); }
        let rules = draft.tilt_rules().chain(contact_rules).chain(spray_rules).collect();
        Ok(ReadSubTool { curves: draft.curves(), settings: draft.settings, tip, texture, rules, mix_as_one, notes })
    }

    fn paint(&self, draft: &mut Draft) {
        if self.is("brushsizesyncviewscale", 1.0) { draft.set("screen_size", 1.0); }
        for (column, key) in [("opacity", "opacity"), ("brushflow", "flow")] {
            if let Some(share) = self.percent(column, 0.0) { draft.set(key, share); }
        }
        if self.is("brushcontinuousplot", 1.0) { draft.set("timed_emission", CONTINUOUS_PLOT_RATE_HZ); }
        if self.is("compositemode", 2.0) && self.is("brushusewatercolor", 0.0) && !self.on("brushusewatercolor2") {
            draft.set("blend_mode", BrushBlendMode::Multiply as u8 as f32);
        }
        let stabilization = self.percent("flickerreduction", 0.0);
        let post_correction = self.percent("brushrevision", 0.0).filter(|_| self.is("brushuserevision", 1.0));
        if let Some(strength) = stabilization.into_iter().chain(post_correction).reduce(f32::hypot) {
            draft.set("smoothing_strength", strength.min(1.0));
        }
    }

    fn color_changes(&self, draft: &mut Draft) {
        let part = |column: &str, whole: f64, most: f64| self.num(column).filter(|v| *v > 0.0 && *v <= most).map(|v| (v / whole) as f32);
        let (share, turn) = (|column: &str| part(column, 100.0, 100.0), |column: &str| part(column, 360.0, 180.0));
        let random_floor = |column: &str| self.effector(column).and_then(|eff| eff.random_floor_alone());
        let mut set = |key: &str, amount: Option<f32>| if let Some(amount) = amount { draft.set(key, amount) };
        if self.is("brushsubcolor", 0.0) && self.is("brushstrokesubcolor", 0.0) {
            if self.is("brushchangestrokecolor", 1.0) {
                set("stroke_hue_jitter", turn("brushstrokehuechange"));
                set("stroke_saturation_jitter", share("brushstrokesaturationchange"));
                set("stroke_lightness_jitter", share("brushstrokevaluechange"));
            }
            if self.is("brushchangepatterncolor", 1.0) {
                for (eff, key, amount) in [
                    ("brushhuechangeeffector", "stamp_hue_jitter", turn("brushhuechange")),
                    ("brushsaturationchangeeffector", "stamp_saturation_jitter", share("brushsaturationchange")),
                    ("brushvaluechangeeffector", "stamp_lightness_jitter", share("brushvaluechange")),
                ] {
                    if random_floor(eff) == Some(-100) { set(key, amount); }
                }
            }
        }
        if !["brushchangepatterncolor", "brushchangestrokecolor"].into_iter().any(|column| self.columns.0.contains_key(column))
            && random_floor("brushsubcoloreffector") == Some(0)
        {
            set("stamp_secondary_jitter", share("brushsubcolor"));
        }
        if self.is("brushchangestrokecolor", 1.0) && self.is("brushsubcolor", 0.0) {
            set("stroke_secondary_jitter", share("brushstrokesubcolor"));
        }
    }

    fn shape(&self) -> Shape {
        let thickness = self.num("brushthickness").filter(|v| (1.0..=2000.0).contains(v)).map_or(1.0, |v| v as f32 / 100.0);
        let flat = thickness != 1.0 || self.effector("brushthicknesseffector").is_some_and(|eff| eff.drivers != 0);
        let vertical = (thickness > 1.0) != self.on("brushverticalthicknes");
        Shape {
            thin_side: if thickness > 1.0 { 1.0 / thickness } else { thickness.max(FLATTEST_TIP) },
            turned: if flat && !vertical { FRAC_PI_2 } else { 0.0 },
        }
    }

    fn tip(&self, turned: f32, mixing: bool, materials: &mut Materials, budget: &mut BrushJobBudget, losses: &mut Losses) -> Result<ReadTip, BrushImportRefusal> {
        let patterned = self.num("brushusepatternimage").is_none_or(|v| v != 0.0);
        let keys = if patterned { self.blob("brushpatternimagearray").map_or_else(Vec::new, pattern_keys) } else { Vec::new() };
        let order = match self.num("brushpatternordertype").map(|v| v as i64) {
            Some(1) => BrushTipOrder::Reverse,
            Some(2) => BrushTipOrder::Once,
            Some(3) => BrushTipOrder::Random,
            _ => BrushTipOrder::Repeat,
        };
        if self.on("brushribbon") && !self.on("brushusespray") {
            let turn = self.num("brushrotation").map_or(0.0, |v| (v as f32).to_radians()) - FRAC_PI_2;
            if let Some(ribbon) = materials.ribbon(&keys, turn, order == BrushTipOrder::Reverse, mixing, budget, losses)? { return Ok(ribbon); }
        }
        materials.tips(&keys, turned, order, mixing, budget, losses)
    }

    fn angle(&self, draft: &mut Draft, turned: f32) {
        let turns = self.num("brushrotationeffector").map_or(0, |v| v as i64);
        if Dynamic::Motion.drives(turns) {
            draft.set("angle_follow", 1.0);
        } else if Dynamic::Tilt.drives(turns) {
            draft.set("angle_follow", 2.0);
        }
        let plain_spray = self.is("brushusespray", 1.0) && self.is("brushribbon", 0.0) && self.is("brushrotation", 0.0);
        let modes = (self.num("brushrotationeffector"), self.num("brushrotationeffectorinspray"));
        let fixed_particles = plain_spray && turns == 3 && modes.1 == Some(1.0);
        let random_particles = (plain_spray && modes == (Some(3.0), Some(129.0)))
            .then(|| self.num("brushrotationinspray").zip(self.num("brushrotationrandominspray")))
            .flatten()
            .filter(|&(angle, share)| (0.0..=360.0).contains(&angle) && (0.0..=100.0).contains(&share));
        let whole_spray_turns = plain_spray && modes == (Some(195.0), Some(259.0)) && self.is("brushrotationinspray", 0.0);
        let particle_angle = self.num("brushrotationinspray").filter(|v| fixed_particles && (0.0..=360.0).contains(v));
        let raw_angle = random_particles.map(|(angle, share)| angle + 1.8 * share)
            .or(particle_angle)
            .or_else(|| self.num("brushrotation"))
            .map_or(0.0, |v| (v as f32).to_radians());
        draft.set("angle", normalize_angle_radians(raw_angle - turned));
        if let Some((_, share)) = random_particles {
            draft.set("rotation_jitter", (share / 200.0) as f32);
        } else if Dynamic::Random.drives(turns) {
            let full_turn = if whole_spray_turns || self.is("brushusespray", 0.0) && self.is("brushribbon", 0.0) { 200.0 } else { 100.0 };
            draft.set("rotation_jitter", self.num("brushrotationrandomscale").filter(|v| (0.0..=100.0).contains(v)).map_or(1.0, |v| (v / full_turn) as f32));
        }
    }

    fn gap(&self, draft: &mut Draft, scale: f32) -> Option<f64> {
        let interval = self.num("brushautointervaltype").map_or(0, |v| v as i64);
        if interval != 0 {
            let automatic = match interval { 1 => Some(0.12), 2 => Some(0.08), 3 => Some(0.04), _ => None };
            let gap = automatic.map(|gap: f64| (gap * f64::from(scale)).max(0.005));
            draft.set("spacing", gap.unwrap_or(0.12) as f32);
            return gap;
        }
        let gap = self.num("brushinterval").filter(|v| *v > 0.0).map(|v| v / 100.0);
        draft.set("spacing", gap.map_or(0.12, |gap| (gap as f32).clamp(0.005, 10.0)));
        if gap.is_some() && !self.on("brushusespray") && let Some(eff) = self.effector("brushintervaleffector") {
            draft.follow("spacing", &eff, 6);
        }
        gap
    }

    fn spray(&self, draft: &mut Draft, brush_size: f32) {
        if !self.on("brushusespray") { return; }
        let particle = if self.on("brushspraysizesyncbrushsize") {
            self.num("brushspraysize").map(|share| brush_size * (share as f32 / 100.0))
        } else {
            self.length("brushspraysize", "brushspraysizeunit")
        };
        if let Some(size) = particle.map(|size| size.clamp(0.5, 2048.0)) {
            let reach = (brush_size / size * 0.5).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS);
            draft.set_all([("size", size), ("scatter_across", reach), ("scatter_along", reach), ("scatter_radial", 1.0)]);
        }
        draft.set("count", self.num("brushspraydensity").map_or(1.0, |v| v.round().clamp(1.0, f64::from(MAX_BRUSH_STAMP_COUNT)) as f32));
        if let Some(bias) = self.num("brushspraybias") { draft.set("scatter_bias", ((bias / 100.0) as f32).clamp(-1.0, 1.0)); }
        if let Some(eff) = self.effector("brushspraydensityeffector") { draft.follow("count", &eff, 4); }
    }

    fn taper(&self, draft: &mut Draft, brush_size: f32) {
        let of_stroke = self.is("brushinouttype", 1.0);
        let end = |used: &str, share: &str, length: &str, unit: &str| self.on(used).then(|| {
            if of_stroke { self.num(share).map(|v| (v / 100.0) as f32) } else { self.length(length, unit) }
        }).flatten();
        let start = end("brushusein", "brushinratio", "brushinlength", "brushinlengthunit");
        let finish = end("brushuseout", "brushoutratio", "brushoutlength", "brushoutlengthunit");
        let targets = self.blob("brushinouttarget");
        if (start.is_some() || finish.is_some()) && let Some(pointiness) = targets.map_or(Some(1.0), size_taper).filter(|share| *share > 0.0) {
            let (mode, keys, unit, most) = if of_stroke {
                (TaperMode::Proportional, ["taper_start_share", "taper_end_share"], 1.0, BrushTaper::MAX_PROPORTIONAL_SHARE)
            } else {
                (TaperMode::Fixed, ["taper_start_widths", "taper_end_widths"], brush_size.max(1.0), BrushTaper::MAX_FIXED_WIDTHS)
            };
            draft.set("taper", mode as u8 as f32);
            for (key, end) in keys.into_iter().zip([start, finish]) { draft.set(key, (end.unwrap_or(0.0) / unit).clamp(0.0, most)); }
            draft.set("taper_pointiness", pointiness.clamp(0.0, 1.0));
        } else if (self.is("brushusein", 0.0) && self.is("brushuseout", 0.0))
            || ((self.is("brushusein", 1.0) || self.is("brushuseout", 1.0)) && targets.is_some_and(ends_change_nothing))
        {
            draft.set("taper", TaperMode::Off as u8 as f32);
        }
    }

    fn particles(&self, draft: &Draft, gap: Option<f64>) -> Option<Particles> {
        if !(self.is("brushusespray", 1.0) && self.is("brushribbon", 0.0)
            && draft.get("taper") == Some(TaperMode::Off as u8 as f32)
            && !self.on("brushspraysizesyncbrushsize")
            && self.num("brushautointervaltype").is_some()
            && ["brushsizeunit", "brushspraysizeunit", "brushsprayusefixedpoint"].into_iter().all(|column| self.is(column, 0.0)))
        {
            return None;
        }
        let optional_effector = |column: &str| match self.blob(column) {
            Some(bytes) => Effector::read(bytes).map(Some),
            None => Some(None),
        };
        let pixels = |column: &str| self.num(column).filter(|v| (0.5..=2048.0).contains(v));
        let (width, particle) = (pixels("brushsize")?, pixels("brushspraysize")?);
        let smallest = match optional_effector("brushspraysizeeffector")?.filter(|eff| eff.drivers != 0) {
            None => 100.0,
            Some(eff) => f64::from(eff.random_floor_alone().filter(|least| (1..=100).contains(least))?),
        };
        let size_eff = optional_effector("brushsizeeffector")?;
        let drivers = size_eff.as_ref().map_or(0, |eff| eff.drivers);
        let by_hand = Dynamic::Pressure.bit() | Dynamic::Tilt.bit();
        if drivers & !(by_hand | Dynamic::Random.bit()) != 0 { return None; }
        let random = drivers & Dynamic::Random.bit() != 0;
        let narrowest = match &size_eff {
            Some(eff) if random => f64::from(Some(eff.floors[Dynamic::Random as usize]).filter(|least| (0..=100).contains(least))?),
            _ => 100.0,
        };
        let gap = gap?;
        let span = particle * (100.0 + smallest);
        let (size, spacing, reach) = (span / 200.0, 200.0 * gap / (100.0 + smallest), 100.0 * width / span);
        if size < 0.5 || ![gap, spacing].iter().all(|v| (0.005..=10.0).contains(v)) || reach > f64::from(MAX_BRUSH_SCATTER_DIAMETERS) {
            return None;
        }
        let jitter = (100.0 - smallest) / (100.0 + smallest);
        if drivers & by_hand != 0 {
            return Some(Particles { size, jitter, spacing, across: reach, swing: 0.0, reach: size_eff.map(|eff| (eff, random.then_some(narrowest))) });
        }
        let swing = width * (100.0 - narrowest) / span;
        (swing <= 2.0).then_some(Particles { size, jitter, spacing, across: width * narrowest / span, swing: swing / 2.0, reach: None })
    }

    fn darkens_once(&self, draft: &Draft) -> bool {
        self.is("brushblendpatternbydarken", 1.0)
            && ["compositemode", "brushusevectoreraser", "brusherasealllayer", "brushusewatercolor", "brushusewateredge", "brushusespray", "brushribbon"]
                .into_iter().all(|column| self.is(column, 0.0))
            && !["brushusewatercolor2", "usedualbrush", "brushchangepatterncolor"].into_iter().any(|column| self.on(column))
            && !["stamp_hue_jitter", "stamp_saturation_jitter", "stamp_lightness_jitter", "stamp_secondary_jitter"]
                .into_iter().any(|key| draft.get(key).is_some_and(|v| v != 0.0))
    }

    fn edges(&self, draft: &mut Draft, tip: &SavedBrushTip) -> Vec<BrushImportNote> {
        let mut notes = Vec::new();
        match self.num("antialias") {
            Some(0.0) if !matches!(tip, SavedBrushTip::Round) => notes.push(BrushImportNote::SutPixelEdgesLeftOff),
            Some(level @ (0.0 | 2.0 | 3.0)) => draft.set("anti_aliasing", level as f32),
            _ => {}
        }
        if self.on("brushusewateredge") { notes.push(BrushImportNote::SutWatercolorEdgesLeftOff); }
        if self.on("usedualbrush") { notes.push(BrushImportNote::SutDualBrushLeftOut); }
        notes
    }
}

impl Particles {
    fn write(self, draft: &mut Draft) -> Vec<Rule> {
        draft.forget(&["size@", "size_jitter", "scatter_along"]);
        draft.set_all([("size@pressure", 0.0), ("size", self.size as f32), ("spacing", self.spacing as f32), ("scatter_across", self.across as f32)]);
        if self.jitter > 0.0 { draft.set("size_jitter", self.jitter as f32); }
        if self.swing > 0.0 { draft.set("scatter_across@random", self.swing as f32); }
        self.reach.map_or_else(Vec::new, |(eff, narrowest)| {
            draft.follow_tilt(eff.tilt("scatter_across"));
            spray_reach_rules(&eff, narrowest)
        })
    }
}
