use super::compile::{full_amount, in_32_bits};
use super::laws::{LAWS, shortest, shortest_where};
use super::needs::{Subject, View};
use super::table::{self, CURVES, Field, MIXING, Setting, Value, options};
use super::{
    Color, ColorSpace, Curve, Effect, Engine, How, Input, Join, Original, Part, Picture, Recipe, Response, Rule, Second, Settings, Shape,
    Source, Texture, Tip, TipColor, TipImage, TipOrder, Tool, When,
};
use crate::paper::paper_id_from_asset;
use crate::{
    AssetId, BlenderKind, BrushBlendMode, BrushCombine, BrushCondition, BrushCurve, BrushExecution, BrushMapping, BrushRuleScale, BrushSensor,
    BrushSnapshot, BrushTarget, BrushTipOrder, CurveEvaluator, ResponseChannel, RuleCurve, SecondColorSource, TaperClock, combine,
    curve_value,
};
use std::f32::consts::TAU;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Converted {
    pub recipe: Recipe,
    pub left_out: Vec<String>,
}

pub fn from_snapshot(brush: &BrushSnapshot, id: &str, name: &str, tool: Tool, picture: &dyn Fn(&AssetId) -> String) -> Converted {
    let brush = &brush.with_resolved_second_flow();
    let engine = engine_of(brush);
    let mut left_out = Vec::new();
    let mut beyond = Vec::new();
    let main = part_of(brush, "main", engine, true, picture, &mut left_out, &mut beyond);
    let mut second_beyond = Vec::new();
    let second = brush.second_brush.as_ref().filter(|second| second.join.is_active()).and_then(|second| {
        if !engine.has_second_brush() {
            left_out.push("second brush".into());
            return None;
        }
        let combine = Join::from_brush_join(second.join)?;
        let clamp = |v: f64, id: &str, min: f64, max: f64, fallback: f64, left_out: &mut Vec<String>| {
            if (min..=max).contains(&v) { v + 0.0 } else {
                left_out.push(format!("{id} {v}"));
                if v.is_finite() { v.clamp(min, max) + 0.0 } else { fallback }
            }
        };
        let strength = clamp(shortest(second.strength), "strength", 0.0, 1.0, 1.0, &mut left_out);
        let size_ratio = clamp(second.size_ratio, table::SIZE_RATIO.id, table::SIZE_RATIO.min, table::SIZE_RATIO.max, 1.0, &mut left_out);
        let size_offset_px = clamp(second.size_offset, table::SIZE_OFFSET.id, table::SIZE_OFFSET.min, table::SIZE_OFFSET.max, 0.0, &mut left_out);
        let part = part_of(&second.brush, "second", engine, false, picture, &mut left_out, &mut second_beyond);
        Some(Second { part, combine, strength, size_ratio, size_offset_px })
    });
    let second_color = (brush.color_dynamics.secondary_color_source == SecondColorSource::Brush)
        .then(|| Color { space: ColorSpace::SrgbLinear, rgba: brush.color_dynamics.secondary_color_rgba_linear.map(shortest) });
    let source = (engine == Engine::Procreate).then(|| Source {
        app: "procreate".into(), importer: "capy".into(), original: Original { values: Default::default(), images: Vec::new(), missing: Vec::new() }, second: None,
    });
    let mut recipe = Recipe {
        id: id.into(), name: name.into(), tool, main, second, second_color, controls: Vec::new(), info: Default::default(),
        extra: Default::default(), source,
    };
    drop_idle(&mut recipe);
    let mut keep = |part: &Part, beyond: Vec<(&'static str, String)>| {
        left_out.extend(beyond.into_iter().filter(|(id, _)| [&part.settings, &part.procreate].iter().any(|kept| kept.contains_key(id))).map(|(_, why)| why));
    };
    keep(&recipe.main, beyond);
    if let Some(second) = &recipe.second { keep(&second.part, second_beyond); }
    Converted { recipe: recipe.canonical(), left_out }
}

fn part_of(
    brush: &BrushSnapshot, id: &str, engine: Engine, on_main: bool, picture: &dyn Fn(&AssetId) -> String,
    left_out: &mut Vec<String>, beyond: &mut Vec<(&'static str, String)>,
) -> Part {
    let mut b = brush.clone();
    if engine == Engine::Procreate { settle_imported(&mut b); }
    let mut settings = Settings::new();
    let textured = b.grain.is_some();
    for setting in table::settings().filter_map(|s| s.on(engine)).filter(|s| (on_main || s.main_only.is_none()) && (textured || !s.needs.contains(&table::TEXTURED))) {
        settings.extend(value_of(&mut b, &setting, beyond).map(|value| (setting.id, value)));
    }
    let mut part = Part {
        id: id.into(), engine, settings, procreate: Settings::new(), curves: Default::default(),
        tip: tip(&b, engine, on_main, left_out, picture),
        texture: texture(&b, engine, on_main, picture),
        rules: rules(&b, &b.mappings, engine, on_main, left_out),
    };
    for setting in table::settings().filter_map(|s| s.on(engine)).filter(|s| s.target.is_some_and(BrushTarget::starts_in_a_rule)) {
        let Some(at) = part.rules.iter().position(|rule| rule.target == setting.id) else { continue };
        let own = part.settings.get(setting.id).is_some_and(|value| *value != setting.default);
        let Some(v) = part.rules[at].starting_value().filter(|v| !own && (setting.min..=setting.max).contains(v)) else { continue };
        part.rules.remove(at);
        part.settings.insert(setting.id, Value::Number(v));
    }
    if engine == Engine::Procreate {
        for setting in table::procreate_settings().filter(|s| on_main || s.main_only.is_none()) {
            part.procreate.extend(value_of(&mut b, setting, beyond).map(|value| (setting.id, value)));
        }
        let curves = CURVES.iter().filter(|curve| on_main || curve.main_only.is_none())
            .filter_map(|curve| Some((curve.id, b.natural_curves.as_ref()?.table(curve.channel)?.knots())));
        part.curves = curves.map(|(id, knots)| (id, knots.into_iter().map(|point| point.map(shortest)).collect())).collect();
    } else {
        part.rules.extend(said_by_laws(&mut b, engine, on_main, left_out));
        part.rules.extend(fall_off(&b, left_out));
    }
    if engine == Engine::Stamp && (!on_main || !b.mixes_stamp_paint()) { part.rules.retain(|rule| !MIXING.contains(&rule.target)); }
    if on_main && let Some(color) = b.second_color.as_ref() {
        match color.tip.assets() {
            [asset, ..] => part.tip.second_color = Some(TipColor { image: picture(asset), strength: shortest(color.strength) }),
            _ => left_out.push("second color".into()),
        }
    }
    part
}

fn engine_of(b: &BrushSnapshot) -> Engine {
    match b.execution {
        BrushExecution::Clone | BrushExecution::Heal | BrushExecution::SpotHeal => Engine::Retouch,
        BrushExecution::Watercolor => Engine::Watercolor,
        BrushExecution::Liquify => Engine::Liquify,
        BrushExecution::Smudge if matches!(b.blender.kind, BlenderKind::Soft | BlenderKind::Bristle | BlenderKind::Knife) => Engine::Blend,
        BrushExecution::Smudge => Engine::Filter,
        BrushExecution::Dry => match b.contact {
            Some(contact) if contact.dry.is_some() => Engine::DryMedia,
            Some(_) => Engine::Ink,
            None if b.curve_evaluator == CurveEvaluator::NaturalTable => Engine::Procreate,
            None => Engine::Stamp,
        },
    }
}

pub fn draws_a_line(b: &BrushSnapshot) -> bool { engine_of(b).draws_a_line() }

pub fn is_procreate(b: &BrushSnapshot) -> bool { engine_of(b) == Engine::Procreate }

#[derive(Clone, Copy)]
struct Fade {
    steps: u32,
    step_on_a_line: Option<f64>,
}

impl Fade {
    fn of(b: &BrushSnapshot) -> Self {
        let step = f64::from((b.reference_diameter() * 0.5).max(4.0) / b.resolved_diameter());
        Self { steps: b.path.fade_steps, step_on_a_line: draws_a_line(b).then_some(step) }
    }

    fn input(self, sensor: BrushSensor) -> Option<Input> {
        let sensor = if sensor == BrushSensor::FadeSteps && self.step_on_a_line.is_some() { BrushSensor::StrokeDiameters } else { sensor };
        Input::ALL.iter().find(|input| input.sensor() == sensor).copied()
    }
}

fn settle_imported(b: &mut BrushSnapshot) {
    let (sizes, diameter) = (b.resolved_size_bounds(), b.resolved_diameter());
    let settled = options(b);
    settled.burnt_edge_blend.get_or_insert(BrushBlendMode::Multiply);
    settled.taper_clock.get_or_insert(TaperClock::Timed);
    settled.pen_taper.get_or_insert_default();
    settled.touch_taper.get_or_insert_default();
    settled.preview.get_or_insert_default();
    if std::mem::take(&mut settled.spacing_caps_size) { (b.bounds.minimum_size, b.bounds.maximum_size, b.diameter) = (sizes.0, sizes.1, diameter); }
    if b.angle_radians.abs() > TAU { b.angle_radians %= TAU; }
    b.grain = b.grain.take().filter(|grain| grain.texture.is_some() || grain.depth != 0.0);
}

pub(super) fn value_of(b: &mut BrushSnapshot, setting: &Setting, beyond: &mut Vec<(&'static str, String)>) -> Option<Value> {
    let read = match setting.field {
        Field::Slot => return None,
        Field::Number(place) => Value::Number(shortest(*place(b))),
        Field::Degrees(place) => Value::Number(degrees(*place(b))),
        Field::OneMinus(place) => { let v = *place(b); Value::Number(shortest_where(1.0 - f64::from(v), |d| (1.0 - d) as f32 == v)) }
        Field::Power15(place) => { let v = *place(b); Value::Number(shortest_where(f64::from(v).powf(1.0 / 1.5), |d| d.powf(1.5) as f32 == v)) }
        Field::Count(place) => Value::Number(f64::from(*place(b))),
        Field::Switch(place) => Value::Switch(*place(b)),
        Field::Reversed(place) => Value::Switch(!*place(b)),
        Field::Point(pose) => {
            let ([width, height], [middle, slope, bend]) = { let pose = table::dry(b).poses[pose]; (pose.radii, pose.relief) };
            Value::Point([width, height, middle, slope, bend].map(shortest))
        }
        Field::TiltStart(channel) => Value::Number(shortest(options(b).tilt_gates.get(&channel)?.angle?)),
        Field::Amount(target, sensor) => Value::Number(shortest(amount(b, target, sensor))),
        Field::Words(words) => {
            let same = |put: fn(&mut BrushSnapshot)| { let mut changed = b.clone(); put(&mut changed); changed == *b };
            let Some(i) = words.iter().position(|word| same(word.put)) else { beyond.push((setting.id, format!("{} has no word", setting.id))); return Some(setting.default) };
            if matches!(setting.default, Value::Switch(_)) { Value::Switch(i == 1) } else { Value::Word(words[i].id) }
        }
    };
    if let Value::Number(v) = read && !(setting.min..=setting.max).contains(&v) {
        beyond.push((setting.id, format!("{} {v}", setting.id)));
        return Some(Value::Number(v.clamp(setting.min, setting.max)));
    }
    Some(read)
}

fn degrees(radians: f32) -> f64 { shortest_where(f64::from(radians).to_degrees(), |d| d.to_radians() as f32 == radians) }

fn amount(b: &BrushSnapshot, target: BrushTarget, sensor: BrushSensor) -> f32 {
    b.mappings.iter().find(|m| m.target == target && m.sensor == sensor).map_or(0.0, |m| {
        let peak = m.output_bias + m.output_scale.max(0.0);
        let full = if m.combine == BrushCombine::Multiply && peak > 0.0 { peak } else { full_amount(target).unwrap_or(1.0) };
        (m.output_scale / full).clamp(-1.0, 1.0)
    })
}

fn tip(
    b: &BrushSnapshot,
    engine: Engine,
    on_main: bool,
    left_out: &mut Vec<String>,
    picture: &dyn Fn(&AssetId) -> String,
) -> Tip {
    let tip = &b.tip;
    let tip_colors = &b.tip_colors;
    let tip_ids = &b.tip_ids;
    let (assets, more) = tip.assets().split_at(tip.assets().len().min(engine.tip_images()));
    if !more.is_empty() { left_out.push(format!("{} tip images", more.len())); }
    let several = assets.len() > 1;
    let order = several.then_some(match tip.order() {
        BrushTipOrder::Repeat => TipOrder::Repeat,
        BrushTipOrder::Reverse => TipOrder::BackAndForth,
        BrushTipOrder::Random => TipOrder::Random,
        BrushTipOrder::Once => TipOrder::Once,
    });
    let has_ids = tip_ids.len() == tip.assets().len();
    let reserved: Vec<&str> = if has_ids {
        tip_ids[..assets.len()].iter().map(Arc::as_ref).filter(|id| super::read::is_id(id)).collect()
    } else {
        Vec::new()
    };
    let fade = Fade::of(b);
    let mut used = Vec::with_capacity(assets.len());
    let images = assets.iter().enumerate().map(|(i, asset)| {
        let candidate = has_ids.then(|| tip_ids[i].as_ref()).filter(|id| super::read::is_id(id) && !used.iter().any(|u: &String| u == id));
        let id = match candidate {
            Some(id) => id.to_owned(),
            None => {
                let default = if several { format!("tip-{}", i + 1) } else { "tip".into() };
                std::iter::once(default)
                    .chain((1..).map(|n| format!("tip-{n}")))
                    .find(|id| !used.contains(id) && !reserved.contains(&id.as_str()))
                    .unwrap_or_default()
            }
        };
        used.push(id.clone());
        let color = (on_main && engine == Engine::Stamp)
            .then(|| tip_colors.get(i).copied().flatten())
            .flatten();
        let own = b.tip_images.get(i).filter(|_| engine != Engine::Procreate);
        TipImage {
            id,
            image: picture(asset),
            color,
            when: own.iter().flat_map(|own| &own.when).filter_map(|when| condition(when, fade)).collect(),
            weight: own.filter(|_| order == Some(TipOrder::Random)).map(|own| shortest(own.weight)),
            rules: own.map(|own| rules(b, &own.rules, engine, on_main, left_out)).unwrap_or_default(),
        }
    }).collect();
    let rectangular = b.contact.is_some_and(|contact| contact.rectangular);
    let shape = if tip.is_mask() { Shape::Images } else if rectangular { Shape::Rectangle } else { Shape::Round };
    Tip { shape, order, images, second_color: None }
}

fn texture(b: &BrushSnapshot, engine: Engine, on_main: bool, picture: &dyn Fn(&AssetId) -> String) -> Option<Texture> {
    let grain = b.grain.as_ref()?;
    let (id, picture) = match &grain.texture {
        None => ("paper", Picture::Paper("document".into())),
        Some(asset) => match paper_id_from_asset(&asset.0).filter(|id| table::is_paper(id)) {
            Some(paper) => ("paper", Picture::Paper(paper.into())),
            None => ("texture", Picture::Image(picture(asset))),
        },
    };
    let color = (on_main && engine == Engine::Stamp && matches!(picture, Picture::Image(_)))
        .then_some(grain.color)
        .flatten();
    Some(Texture { id: id.into(), picture, color })
}

fn rules(b: &BrushSnapshot, mappings: &[BrushMapping], engine: Engine, on_main: bool, left_out: &mut Vec<String>) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut added = Vec::new();
    let fade = Fade::of(b);
    for (i, mapping) in mappings.iter().enumerate() {
        let still = if fade.steps == 0 { on_a_still_count(mapping) } else { Some(mapping.clone()) };
        let Some(mapping) = still.as_ref().filter(|mapping| mapping.when().iter().all(|when| ever_holds(when, fade.steps))) else { continue };
        let name = format!("{:?} by {:?}", mapping.target, mapping.sensor);
        let setting = table::settings().filter_map(|s| s.on(engine))
            .find(|s| s.target == Some(mapping.target) && (on_main || s.id == "size" || s.main_only.is_none()));
        let is_amount = |s: &&Setting| (on_main || s.main_only.is_none()) && matches!(s.field, Field::Amount(target, sensor) if (target, sensor) == (mapping.target, mapping.sensor));
        if engine == Engine::Procreate && setting.is_none() && mapping.curve == BrushCurve::LINEAR && table::procreate_settings().any(|s| is_amount(&s)) { continue; }
        let rule = setting.and_then(|setting| rule(mapping, setting.id, i, fade));
        if rule.as_ref().is_some_and(|rule| matches!((rule.how, &rule.effect), (How::Add, Effect::Value(0.0)) | (How::Multiply, Effect::Value(1.0)))) { continue; }
        if rule.is_none() { left_out.push(name); } else if mapping.combine != BrushCombine::Add && added.contains(&mapping.target) {
            left_out.push(format!("{name} comes after an addition"));
        }
        if mapping.combine == BrushCombine::Add { added.push(mapping.target); }
        rules.extend(rule);
    }
    rules
}

fn on_a_still_count(mapping: &BrushMapping) -> Option<BrushMapping> {
    let mut mapping = mapping.clone();
    let Some(rule) = mapping.rule.as_mut().map(Arc::make_mut) else { return Some(mapping) };
    if rule.when.iter().any(|when| when.sensor == BrushSensor::FadeSteps && !when.holds(0.0)) { return None; }
    rule.when.retain(|when| when.sensor != BrushSensor::FadeSteps);
    if let Some(scale) = rule.scale.as_mut().filter(|scale| scale.sensor == BrushSensor::FadeSteps) {
        let share = scale.height(0.0);
        *scale = BrushRuleScale { sensor: BrushSensor::Pressure, input_min: 0.0, input_max: 1.0, curve: Some(RuleCurve::new(&[[0.0, share], [1.0, share]], true)) };
    }
    Some(mapping)
}

fn stamps_within(range: [Option<f32>; 2], fade_steps: u32) -> [Option<u32>; 2] {
    let holds = |range, stamp: u32| BrushCondition { sensor: BrushSensor::FadeSteps, range }.holds(stamp as f32 / fade_steps as f32);
    let first = |reached: &dyn Fn(u32) -> bool| {
        let (mut from, mut to) = (0, u32::MAX);
        while from < to { let middle = from + (to - from) / 2; if reached(middle) { to = middle } else { from = middle + 1 } }
        from
    };
    [range[0].map(|from| first(&|stamp| holds([Some(from), None], stamp))), range[1].map(|to| first(&|stamp| !holds([None, Some(to)], stamp)))]
}

fn ever_holds(when: &BrushCondition, fade_steps: u32) -> bool {
    if when.sensor != BrushSensor::FadeSteps { return true; }
    let [first, end] = stamps_within(when.range, fade_steps);
    first.unwrap_or(0) < end.unwrap_or(u32::MAX)
}

fn condition(when: &BrushCondition, fade: Fade) -> Option<(Input, [Option<f64>; 2])> {
    if when.sensor != BrushSensor::FadeSteps { return sensed(when.sensor, when.range, fade); }
    let [first, end] = stamps_within(when.range, fade.steps).map(|stamp| stamp.map(f64::from));
    Some(match fade.step_on_a_line {
        Some(step) => (Input::Distance, [first, end].map(|stamp| stamp.map(|stamp| shortest((stamp * step) as f32)))),
        None => (Input::Stamp, [first.map(|first| first + 1.0), end]),
    })
}

fn sensed<const N: usize>(sensor: BrushSensor, ends: [Option<f32>; N], fade: Fade) -> Option<(Input, [Option<f64>; N])> {
    let by = fade.input(sensor)?;
    let steps = f64::from(fade.steps);
    if by.turns() && !ends.iter().flatten().all(|v| (0.0..=1.0).contains(v)) { return None; }
    Some((by, ends.map(|end| end.map(|v| match by {
        Input::Tilt => degrees(v),
        Input::Twist | Input::Direction => shortest_where(f64::from(v) * 360.0, |d| (d / 360.0) as f32 == v),
        Input::Stamp => shortest_where(f64::from(v) * steps + 1.0, |d| ((d - 1.0) / steps) as f32 == v),
        _ => shortest(match fade.step_on_a_line {
            Some(step) if sensor == BrushSensor::FadeSteps => (f64::from(v) * steps * step) as f32,
            _ => v,
        }),
    }))))
}

fn rule(m: &BrushMapping, target: &'static str, i: usize, fade: Fade) -> Option<Rule> {
    let by = fade.input(m.sensor)?;
    let response = |sensor, ends: [f32; 2], curve| {
        let (by, range) = sensed(sensor, ends.map(Some), fade)?;
        Some(Response { by, range: range.map(Option::unwrap_or_default), curve })
    };
    let exact = |curve: &RuleCurve| Some(Curve { points: curve.straight_points()?.into_iter().map(|point| point.map(shortest)).collect(), straight: true });
    let when: When = m.when().iter().map(|when| condition(when, fade)).collect::<Option<_>>()?;
    let scale = match m.scale() {
        Some(scale) => Some(response(scale.sensor, [scale.input_min, scale.input_max], match &scale.curve { Some(curve) => Some(exact(curve)?), None => None })?),
        None => None,
    };
    let turned = m.target == BrushTarget::Rotation && m.combine != BrushCombine::Multiply;
    let decode = |d: f64| if turned { d.to_radians() } else { d };
    let encode = |v: f64| if turned { v.to_degrees() } else { v };
    let said = |v: f32| shortest_where(encode(f64::from(v)), |d| decode(d) as f32 == v);
    let low = said(m.output_bias);
    let high = shortest_where(encode(decode(low) + f64::from(m.output_scale)), |d| (decode(d) - decode(low)) as f32 == m.output_scale);
    let how = match m.combine { BrushCombine::Replace => How::Replace, BrushCombine::Multiply => How::Multiply, BrushCombine::Add => How::Add };
    let effect = if m.input_min == m.input_max || m.sensor == BrushSensor::FadeSteps && fade.steps == 0 {
        Effect::Value(said(output(m, m.input_min)))
    } else {
        let curve = match own_curve(m).and_then(exact) { Some(curve) => Some(curve), None => curve(&m.curve)? };
        Effect::Driven(response(m.sensor, [m.input_min, m.input_max], curve)?, [low, high])
    };
    let id = format!("{i:02}-{}-{target}", by.id());
    Some(Rule { id, target, how, effect, when, scale })
}

fn own_curve(m: &BrushMapping) -> Option<&RuleCurve> { m.rule.as_deref().and_then(|rule| rule.curve.as_ref()) }

fn output(m: &BrushMapping, input: f32) -> f32 {
    let width = m.input_max - m.input_min;
    let input = if width == 0.0 { 0.0 } else { (input - m.input_min) / width };
    own_curve(m).map_or_else(|| m.curve.sample(input), |curve| curve.sample(input)).mul_add(m.output_scale, m.output_bias)
}

fn curve(curve: &BrushCurve) -> Option<Option<Curve>> {
    if *curve == BrushCurve::LINEAR { return Some(None); }
    if !curve.samples.iter().all(|v| (0.0..=1.0).contains(v)) { return None; }
    let last = curve.samples.len() - 1;
    let point = |i: usize| [BrushCurve::LINEAR.samples[i], curve.samples[i]];
    let straight = |a: usize, b: usize| { let line = RuleCurve::new(&[point(a), point(b)], true); (a..=b).all(|i| line.sample(point(i)[0]) == point(i)[1]) };
    let mut points = vec![0];
    while let Some(&a) = points.last().filter(|a| **a < last) { points.extend((a + 1..=last).rev().find(|b| straight(a, *b))); }
    Some(Some(Curve { points: points.into_iter().map(|i| point(i).map(shortest)).collect(), straight: true }))
}

pub fn draw_curves<'a>(recipe: &mut Recipe, drawn: impl IntoIterator<Item = &'a [[f32; 2]]>) {
    let places = BrushCurve::LINEAR.samples;
    let drawn: Vec<_> = drawn.into_iter().map(|points| (places.map(|x| curve_value(points, x).clamp(0.0, 1.0)), points)).collect();
    let second = recipe.second.iter_mut().flat_map(|second| &mut second.part.rules);
    for rule in recipe.main.rules.iter_mut().chain(second) {
        let Effect::Driven(Response { curve: Some(curve), .. }, _) = &mut rule.effect else { continue };
        if !curve.straight { continue; }
        let line = RuleCurve::new(&in_32_bits(&curve.points), true);
        let Some((_, points)) = drawn.iter().find(|(samples, _)| places.map(|x| line.sample(x)) == *samples) else { continue };
        *curve = Curve { points: points.iter().map(|point| point.map(shortest)).collect(), straight: false };
    }
}

pub fn smooth_curves(brush: &BrushSnapshot) -> Vec<Vec<[f32; 2]>> {
    let second = brush.second_brush.iter().flat_map(|second| second.brush.mappings.iter());
    brush.mappings.iter().chain(second).filter_map(own_curve).filter_map(RuleCurve::smooth_points).collect()
}

pub struct RuleShape {
    pub on_main: bool,
    pub target: BrushTarget,
    pub sensor: BrushSensor,
    pub place: usize,
    pub points: Vec<[f32; 2]>,
    pub drawn: bool,
}

pub fn rule_shapes(recipe: &Recipe) -> Vec<RuleShape> {
    let mut shapes = shapes_of(&recipe.main, true);
    shapes.extend(recipe.second.iter().flat_map(|second| shapes_of(&second.part, false)));
    shapes
}

fn shapes_of(part: &Part, on_main: bool) -> Vec<RuleShape> {
    let mut shapes: Vec<_> = part.rules.iter().filter_map(|rule| {
        let Effect::Driven(response, out) = &rule.effect else { return None };
        if (rule.target, response.by, &response.curve, out) == ("stamp_opacity", Input::Distance, &None, &[1.0, 0.0]) { return None; }
        let target = table::setting_on(part.engine, rule.target)?.target?;
        let points = response.curve.as_ref().map_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]], |curve| in_32_bits(&curve.points));
        Some(((rule.how, &rule.id), RuleShape { on_main, target, sensor: response.by.sensor(), place: 0, points, drawn: response.curve.as_ref().is_some_and(|curve| !curve.straight) }))
    }).collect();
    for index in 0..shapes.len() {
        let (order, shape) = &shapes[index];
        let place = shapes.iter().filter(|(other, rule)| other < order && (rule.target, rule.sensor) == (shape.target, shape.sensor)).count();
        shapes[index].1.place = place;
    }
    shapes.into_iter().map(|(_, shape)| shape).collect()
}

pub fn pressure_curves(part: &Part) -> impl Iterator<Item = (ResponseChannel, Vec<[f32; 2]>)> {
    part.curves.iter().filter_map(|(id, points)| {
        let curve = CURVES.iter().find(|curve| curve.id == *id)?;
        Some((curve.channel, in_32_bits(points)))
    })
}

fn said_by_laws(b: &mut BrushSnapshot, engine: Engine, on_main: bool, left_out: &mut Vec<String>) -> Vec<Rule> {
    let mut said = Vec::new();
    for law in LAWS {
        let rule = (law.rule)(1.0);
        let stands = |s: &Setting| (on_main || s.id == "size" || s.main_only.is_none()) && (b.grain.is_some() || !s.needs.contains(&table::TEXTURED));
        let Some(setting) = table::setting_on(engine, rule.target).filter(stands) else { continue };
        let amount = *(law.place)(b);
        if amount == law.neutral { continue; }
        let adds = b.mappings.iter().any(|mapping| Some(mapping.target) == setting.target && mapping.combine == BrushCombine::Add);
        if rule.how == How::Multiply && !law.on_the_slider && adds { left_out.push(format!("{} comes after an addition", rule.id)); }
        said.push((law.rule)(shortest(amount)));
    }
    said
}

fn fall_off(b: &BrushSnapshot, left_out: &mut Vec<String>) -> Option<Rule> {
    let widths = Some(b.path.falloff_distance).filter(|widths| *widths > 0.0)?;
    let sizes = || b.mappings.iter().filter(|m| m.target == BrushTarget::Diameter);
    if sizes().next().is_some() { left_out.push("fall off by the size of each stamp".into()); }
    let pressed = sizes().filter(|m| m.sensor == BrushSensor::Pressure).fold(b.diameter, |size, m| combine(size, output(m, 1.0), m.combine));
    let pressed = pressed.clamp(b.bounds.minimum_size, b.bounds.maximum_size);
    let response = Response { by: Input::Distance, range: [0.0, shortest(widths * pressed / b.diameter)], curve: None };
    let effect = Effect::Driven(response, [1.0, 0.0]);
    Some(Rule { id: "fall-off".into(), target: "stamp_opacity", how: How::Multiply, effect, when: When::new(), scale: None })
}

fn drop_idle(recipe: &mut Recipe) {
    loop {
        let left = |r: &Recipe| (
            r.main.settings.len(), r.main.rules.len(), r.main.tip.second_color.is_some(), r.second_color.is_some(),
            r.main.texture.as_ref().is_some_and(|t| t.color.is_some()),
            r.second.as_ref().map(|s| (s.part.settings.len(), s.part.rules.len())),
        );
        let before = left(recipe);
        let unmet = View { recipe, part: &recipe.main }.unmet();
        let idle: Vec<_> = unmet.into_iter().filter(|(_, need)| !need.asleep()).map(|(subject, _)| subject).collect();
        for subject in idle {
            match subject {
                Subject::Setting(id) => { recipe.main.settings.remove(id); recipe.main.rules.retain(|rule| rule.target != id); }
                Subject::RulesOn(id) => recipe.main.rules.retain(|rule| rule.target != id),
                Subject::TextureColor => if let Some(texture) = &mut recipe.main.texture { texture.color = None; },
                Subject::TipSecondColor => recipe.main.tip.second_color = None,
                Subject::SecondColor => recipe.second_color = None,
                _ => {}
            }
        }
        if let Some(second) = &recipe.second {
            let unmet = View { recipe, part: &second.part }.unmet();
            let idle: Vec<_> = unmet.into_iter().filter(|(_, need)| !need.asleep()).map(|(subject, _)| subject).collect();
            let part = &mut recipe.second.as_mut().unwrap().part;
            for subject in idle {
                match subject {
                    Subject::Setting(id) => { part.settings.remove(id); part.rules.retain(|rule| rule.target != id); }
                    Subject::RulesOn(id) => part.rules.retain(|rule| rule.target != id),
                    _ => {}
                }
            }
        }
        if left(recipe) == before { return; }
    }
}
