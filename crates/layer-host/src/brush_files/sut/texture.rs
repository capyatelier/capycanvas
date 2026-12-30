use super::dynamics::{Draft, Dynamic, Effector};
use super::materials::{Materials, Strip, pattern_keys};
use super::sub_tool::SubTool;
use super::Losses;
use super::super::{BrushJobBudget, GrainLevels, LINEAR_CURVE, normalize_angle_radians, normalize_capy_curve, sampled_effect};
use layer_core::recipe::{Effect, How, Input, Response, Rule, When};
use layer_core::{BrushAccumulation, GrainBlendMode, GrainPlacement};
use layer_ui::SavedBrushTexture;
use layer_ui::brush_pack::BrushImportRefusal;

const RIBBON_SPACING: f32 = 0.02;

pub(super) fn ribbon_texture(draft: &mut Draft, strip: Strip) -> SavedBrushTexture {
    draft.forget(&["spacing", "roundness", "rotation_jitter"]);
    draft.set_all([
        ("spacing", RIBBON_SPACING), ("roundness", 1.0), ("angle", 0.0), ("angle_follow", 1.0), ("overlap", BrushAccumulation::Max as u8 as f32),
        ("grain_depth", 1.0), ("grain_mode", GrainBlendMode::Multiply as u8 as f32), ("grain_placement", GrainPlacement::FollowsStroke as u8 as f32),
        ("grain_texture_width", 1.0), ("grain_repeat_length", strip.repeat.clamp(0.25, 64.0)), ("grain_start_at_stroke_start", 1.0),
    ]);
    SavedBrushTexture::Image { asset: strip.asset, color: strip.color }
}

impl SubTool<'_> {
    pub(super) fn paper(
        &self, draft: &mut Draft, gap_flow: f32, mixing: bool, materials: &mut Materials, budget: &mut BrushJobBudget, losses: &mut Losses,
    ) -> Result<(SavedBrushTexture, Vec<Rule>), BrushImportRefusal> {
        let plain_stamps = (SavedBrushTexture::Off, Vec::new());
        let Some(key) = self.blob("textureimage").and_then(|blob| pattern_keys(blob).into_iter().next()) else { return Ok(plain_stamps) };
        let whole = !self.on("textureforplot");
        let (code, density) = (self.num("texturecompositemode").map_or(0, |v| v as i64), self.percent("texturedensity", 0.0).unwrap_or(1.0));
        let (emphasize, reversed) = (self.on("texturestressdensity"), self.on("texturereversedensity"));
        let level = |column: &str| self.percent(column, -100.0).unwrap_or(0.0);
        let levels = GrainLevels::of_clip_studio(level("texturebrightness"), level("texturecontrast"), reversed);
        let (density_eff, flow_eff, base_flow) = (self.effector("texturedensityeffector"), self.effector("brushfloweffector"), draft.get("flow").unwrap_or(1.0));
        let contact = (if whole { mixing && code == 8 } else { code == 9 || (matches!(code, 2 | 4 | 8) && !emphasize) })
            .then(|| csp_contact_texture(code, density, levels, base_flow, density_eff.as_ref(), flow_eff.as_ref())).flatten();
        let headroom = if whole { 1.0 } else { 1.0 / (base_flow * gap_flow).max(f32::EPSILON) };
        let plain = contact.is_none().then(|| csp_texture(code, density, levels, [reversed, emphasize, mixing && whole], headroom)).flatten();
        if contact.is_none() && plain.is_none() { return Ok(plain_stamps); }
        let Some((asset, own_scale)) = materials.paper(&key, budget, losses)? else { return Ok(plain_stamps) };
        let whole = whole && contact.is_none();
        let scale = self.num("texturescale2").filter(|v| *v > 0.0).map_or(1.0, |v| (v / 100.0) as f32);
        draft.set("grain_scale", (scale * own_scale).clamp(0.05, 16.0));
        draft.set("grain_placement", if whole { GrainPlacement::PerStroke } else { GrainPlacement::CanvasFixed } as u8 as f32);
        if let Some(turn) = self.num("texturerotate") {
            draft.set("grain_rotation", normalize_angle_radians((turn as f32).to_radians()));
        }
        let mut contact_rules = Vec::new();
        if let Some((levels, values, rules)) = contact {
            levels.write_settings(&mut draft.settings, GrainBlendMode::Contact, 1.0);
            draft.set_all(values);
            if code != 9 || base_flow > 0.0 { draft.set("flow", 1.0); }
            if code != 9 {
                draft.forget(&["flow@"]);
                draft.set("flow@pressure", 0.0);
            }
            if let Some(eff) = if code == 9 { &density_eff } else { &flow_eff } {
                draft.follow("grain_fill_gaps", eff, 5);
                draft.forget(&["grain_fill_gaps@pressure"]);
            }
            contact_rules = rules;
        } else if let Some((mode, depth, levels, flow_scale)) = plain {
            levels.write_settings(&mut draft.settings, mode, depth);
            if flow_scale != 1.0 { draft.set("flow", base_flow * flow_scale); }
            if let Some(eff) = &density_eff {
                draft.follow("grain_depth", eff, 5);
                if whole { draft.forget(&["grain_depth@tilt"]); }
            }
        }
        Ok((SavedBrushTexture::image(asset), contact_rules))
    }
}

fn csp_texture(code: i64, density: f32, levels: GrainLevels, [reversed, emphasize, mixing_whole]: [bool; 3], headroom: f32) -> Option<(GrainBlendMode, f32, GrainLevels, f32)> {
    let code = if (0..=9).contains(&code) { code } else { 0 };
    let d = density.clamp(0.0, 1.0);
    if mixing_whole && matches!(code, 4 | 9) { return None; }
    let emphasized = |levels: GrainLevels| levels.affine(10.0 * d, 0.75 * (1.0 - 10.0 * d));
    let steep = if reversed { emphasized(levels.swapped(1.0, 0.0)).swapped(1.0, 0.0) } else { emphasized(levels) };
    if emphasize && matches!(code, 1..=4) { return Some((GrainBlendMode::Multiply, 1.0, steep, 1.0)); }
    if d <= 0.0 { return None; }
    if code == 0 {
        let (least, reach, levels) = if emphasize { (if reversed { 0.75 } else { 0.25 }, 1.0, steep) } else { (1.5 - d, d, levels) };
        let lift = headroom.clamp(1.0, least + reach);
        let depth = (1.0 - least / lift).max(0.0);
        return (depth > 0.0 || lift > 1.0).then(|| (GrainBlendMode::Multiply, depth, levels.affine(reach / (lift - least).max(f32::EPSILON), 0.0), lift));
    }
    if mixing_whole && matches!(code, 1..=3) { return Some((GrainBlendMode::Multiply, d, levels, 1.0)); }
    match code {
        1 => Some((GrainBlendMode::Multiply, d, levels, 1.0)),
        2 => Some((GrainBlendMode::Subtract, d, levels, 1.0)),
        4 => Some((GrainBlendMode::Height, d * 0.25, levels, 1.0)),
        3 | 5 | 6 | 7 | 8 => {
            let h = (if d < 1.0 { levels.capped_at_zero() } else { levels }).affine(d, 1.0 - d);
            let (mode, depth) = match code {
                3 => (GrainBlendMode::Darken, 1.0),
                5 => (GrainBlendMode::Overlay, 1.0),
                6 => (GrainBlendMode::Dodge, 1.0),
                7 => (GrainBlendMode::Burn, 1.0),
                _ => (GrainBlendMode::Height, 0.25),
            };
            Some((mode, depth, h, 1.0))
        }
        9 => {
            let gain = 10.0 * d;
            let (mode, depth, stretch, flow) = if gain >= 2.0 {
                let k = ((gain - 1.0) * 0.25).min(1.0);
                (GrainBlendMode::Height, k, (1.0 + 4.0 * k) / (4.0 * k * gain), 1.0)
            } else {
                (GrainBlendMode::Subtract, 1.0, 1.0 / gain, gain.min(1.0))
            };
            let levels = if stretch < 1.0 { levels.capped_at_one() } else { levels };
            Some((mode, depth, levels.swapped(stretch, 0.0), flow))
        }
        _ => unreachable!(),
    }
}

type ContactTexture = (GrainLevels, [(&'static str, f32); 6], Vec<Rule>);

fn csp_contact_texture(
    code: i64, density: f32, levels: GrainLevels, base_flow: f32, density_eff: Option<&Effector>, flow_eff: Option<&Effector>,
) -> Option<ContactTexture> {
    let d = density.clamp(0.0, 1.0);
    if d <= 0.0 { return None; }
    let (big_d, scale_a, a_eff, pos) = if code == 9 {
        (1.0, 10.0 * d, density_eff?, levels.swapped(1.0, 0.0))
    } else {
        if base_flow <= 0.0 || density_eff.is_some_and(|e| e.drivers != 0) { return None; }
        (d, base_flow * match code { 4 => 1.0 + d, 8 => 2.0, _ => 1.0 }, flow_eff?, levels)
    };
    let p_min = a_eff.floor(Dynamic::Pressure).filter(|&floor| floor < 1.0)?;
    let t_hi = a_eff.tilt("").map_or(1.0, |t| t.least_pct.max(t.most_pct) as f32 / 100.0);
    let cap_a = match code { 9 => 10.0, 4 => 1.0 + big_d, 8 => 2.0, _ => 1.0 };
    let (lowest_a, highest_a) = ((scale_a * p_min).min(cap_a), (scale_a * t_hi).min(cap_a));
    if lowest_a >= 0.5 * big_d || highest_a > 3.0 * big_d || highest_a <= 0.0 { return None; }
    let b0 = (0.5 * big_d / (big_d - lowest_a)).clamp(0.5, 1.0);
    let shift = big_d - big_d / (2.0 * b0);
    let lam = 1.0f32.min(2.0 / (highest_a - shift).max(1e-6)).min(2.0 / highest_a).min(4.0 * b0 / big_d);
    let fl_const = if code == 9 { base_flow } else { highest_a.min(1.0) };
    let fs = if code == 9 { 1.0 } else { fl_const };
    let fill = (2.0 * lam * (highest_a - shift)).clamp(0.0, 4.0);
    let mul = |id: &str, target, effect| Rule { id: id.into(), target, how: How::Multiply, effect, when: When::new(), scale: None };
    let mut rules: Vec<Rule> = (fl_const > 0.0 && fl_const < 1.0).then(|| mul("contact-flow", "flow", Effect::Value(f64::from(fl_const)))).into_iter().collect();
    rules.extend(
        a_eff.curves[Dynamic::Pressure as usize].as_deref().and_then(normalize_capy_curve)
            .filter(|curve| fill > 0.0 && curve.as_slice() != LINEAR_CURVE)
            .and_then(|curve| sampled_effect(Input::Pressure, Response::FULL, |p| {
                let x = p.max(1e-3);
                (layer_core::curve_value(&curve, x).clamp(0.0, 1.0) / x).min(4.0 / fill)
            }))
            .map(|effect| mul("contact-pressure", "grain_fill_gaps", effect)),
    );
    Some((pos.affine(b0, 0.0), [
        ("grain_contact_gain", 1.0), ("grain_contact_contrast", (lam * big_d / b0).clamp(0.0, 4.0)),
        ("grain_contact_rim_relief", 0.0), ("grain_contact_rim_fade", (fs / highest_a).clamp(0.01, 1.0)),
        ("grain_edge_softness", (0.75 * lam * fs).clamp(0.005, 1.0)), ("grain_fill_gaps", fill),
    ], rules))
}
