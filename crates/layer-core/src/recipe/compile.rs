use super::laws::{LAWS, Law};
use super::needs::View;
use super::table::{self, CURVES, Field, Setting, Value, contact, dry, grain, options, transport};
use super::{ColorSpace, Curve, Effect, Engine, How, Input, Mistake, Picture, PictureColor, PictureUse, Recipe, Response, Rule, Shape, TipOrder, Tool, When};
use crate::color::{RgbColor, RgbSpace};
use crate::paper::{DOCUMENT_PAPER_ASSET, paper_asset_id};
use crate::{
    AmplitudeLaw, AngleLaw, AssetId, BrushCombine, BrushCondition, BrushCurve, BrushExecution, BrushMapping, BrushRule, BrushRuleScale,
    BrushSecond, BrushSensor, BrushSnapshot, BrushTarget, BrushTip, BrushTipImage, BrushTipOrder, CompiledCurveSet, CountLaw, CurveEvaluator,
    InputFilter, RuleCurve, TaperMode, TipSecondColor, valid_natural_knots,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Compiled {
    pub brush: BrushSnapshot,
}

pub fn compile(recipe: &Recipe, picture: &dyn Fn(PictureUse, &str) -> Option<AssetId>) -> Result<Compiled, Vec<Mistake>> {
    let mut refused = Vec::new();
    let mut brush = Compiler { view: View { recipe, part: &recipe.main }, place: "$.parts[0]", picture, refused: &mut refused }.brush();
    if let Some(second) = &recipe.second {
        let main_size = recipe.main.number("size");
        let mut part = second.part.clone();
        let diameter = BrushSecond::diameter_for(main_size, second.size_ratio, second.size_offset_px);
        part.settings.insert("size", Value::Number(f64::from(diameter)));
        let mut sub = Compiler { view: View { recipe, part: &part }, place: "$.parts[1]", picture, refused: &mut refused }.brush();
        sub.seed = part_seed(&part.id);
        let join = second.combine.as_brush_join();
        brush.second_brush = Some(BrushSecond {
            brush: Box::new(sub),
            join,
            strength: second.strength as f32,
            size_ratio: second.size_ratio,
            size_offset: second.size_offset_px,
            main_size: (f64::from(main_size as f32) != main_size).then_some(main_size),
            main_flow: join.paints_outside_main().then_some(brush.flow),
        });
        if refused.is_empty() && let Err(error) = brush.validate() {
            refused.push(Mistake::new("$.parts[1].settings", error.to_string()));
        }
    }
    if refused.is_empty() { Ok(Compiled { brush }) } else { Err(refused) }
}

struct Compiler<'a> {
    view: View<'a>,
    place: &'static str,
    picture: &'a dyn Fn(PictureUse, &str) -> Option<AssetId>,
    refused: &'a mut Vec<Mistake>,
}

struct CompiledTip {
    tip: BrushTip,
    images: Arc<[BrushTipImage]>,
    colors: Arc<[Option<PictureColor>]>,
    ids: Arc<[Arc<str>]>,
}

impl Compiler<'_> {
    fn refuse(&mut self, place: &str, why: impl Into<String>) { self.refused.push(Mistake::new(format!("{}.{place}", self.place), why)); }

    fn brush(mut self) -> BrushSnapshot {
        let part = self.view.part;
        let mut b = self.frame();
        let compiled_tip = self.tip();
        (b.tip, b.tip_images, b.tip_colors, b.tip_ids) = (compiled_tip.tip, compiled_tip.images, compiled_tip.colors, compiled_tip.ids);
        for setting in table::settings().filter_map(|s| s.on(part.engine)).filter(|s| self.view.applies(s)) {
            let value = if self.view.is_main() || setting.main_only.is_none() || setting.id == "size" {
                part.settings.get(setting.id).copied().unwrap_or(setting.default)
            } else {
                setting.default
            };
            put(&mut b, &setting, value);
        }
        if part.engine != Engine::Procreate { b.options = b.options.filter(|options| !options.is_default()); }
        if part.engine == Engine::Watercolor && b.wet_mix.amount_of_paint == 0.0 { b.wet_mix.dilution = 1.0; }
        if part.engine == Engine::Procreate { self.procreate(&mut b); }
        self.colors(&mut b);
        self.rules(&mut b);
        let laid_by_rules = [BrushTarget::Deposit, BrushTarget::Dilution].into_iter().any(|target| b.changes(target));
        b.wet_mix.driven = part.engine == Engine::Stamp && self.view.mixes() && (laid_by_rules || !b.wet_mix.is_active());
        b.prepare_motion_kernels(None);
        if self.refused.is_empty() && let Err(error) = b.validate() { self.refuse("settings", error.to_string()); }
        b
    }

    fn frame(&mut self) -> BrushSnapshot {
        let part = self.view.part;
        let mut b = BrushSnapshot { mappings: Default::default(), ..Default::default() };
        b.execution = match part.engine {
            Engine::Stamp | Engine::Ink | Engine::DryMedia | Engine::Procreate => BrushExecution::Dry,
            Engine::Blend | Engine::Filter => BrushExecution::Smudge,
            Engine::Watercolor => BrushExecution::Watercolor,
            Engine::Liquify => BrushExecution::Liquify,
            Engine::Retouch => match self.view.recipe.tool {
                Tool::Heal => BrushExecution::Heal,
                Tool::SpotHeal => BrushExecution::SpotHeal,
                _ => BrushExecution::Clone,
            },
        };
        match part.engine {
            Engine::Ink | Engine::Retouch => contact(&mut b).rectangular = part.tip.shape == Shape::Rectangle,
            Engine::DryMedia => { dry(&mut b); }
            Engine::Watercolor => { contact(&mut b); transport(&mut b); }
            Engine::Liquify => b.deform.pressure = 0.0,
            Engine::Procreate => {
                b.curve_evaluator = CurveEvaluator::NaturalTable;
                b.stabilization.filter = InputFilter::Ordered;
                (b.shape.count_law, b.shape.amplitude_law, b.shape.angle_law) = (CountLaw::GatedExcess, AmplitudeLaw::OneSided, AngleLaw::Simultaneous);
                b.taper.mode = TaperMode::Off;
                options(&mut b);
            }
            Engine::Stamp | Engine::Blend | Engine::Filter => {}
        }
        if let Some(texture) = &part.texture {
            let g = grain(&mut b);
            g.texture = match &texture.picture {
                Picture::Image(name) => self.picture(PictureUse::texture(texture.color), name, "texture"),
                Picture::Paper(id) => Some(paper_asset_id(id)).filter(|id| id != DOCUMENT_PAPER_ASSET).map(|id| AssetId::from(id.as_str())),
            };
            g.color = (self.view.is_main() && part.engine == Engine::Stamp && matches!(texture.picture, Picture::Image(_)))
                .then_some(texture.color)
                .flatten();
        }
        b
    }

    fn picture(&mut self, kind: PictureUse, name: &str, place: &str) -> Option<AssetId> {
        let found = (self.picture)(kind, name);
        if found.is_none() { self.refuse(place, format!("the image `{name}` is missing")); }
        found
    }

    fn tip(&mut self) -> CompiledTip {
        let tip = &self.view.part.tip;
        let assets: Vec<_> = tip.images.iter().filter_map(|image| self.picture(PictureUse::tip(image.color), &image.image, &format!("tip.{}", image.id))).collect();
        let order = match tip.order.unwrap_or(TipOrder::Repeat) {
            TipOrder::Repeat => BrushTipOrder::Repeat,
            TipOrder::BackAndForth => BrushTipOrder::Reverse,
            TipOrder::Random => BrushTipOrder::Random,
            TipOrder::Once => BrushTipOrder::Once,
        };
        let plain = tip.images.iter().all(|image| image.when.is_empty() && image.rules.is_empty() && image.weight.is_none());
        let images = tip.images.iter().filter(|_| !plain).map(|image| BrushTipImage {
            when: conditions(&image.when),
            weight: image.weight.unwrap_or(1.0) as f32,
            rules: self.mappings(image.rules.iter().collect(), Some(&image.id)).into(),
        }).collect();
        let colored = self.view.is_main() && self.view.part.engine == Engine::Stamp && tip.images.iter().any(|image| image.color.is_some());
        let colors: Arc<[Option<PictureColor>]> = if colored {
            tip.images.iter().map(|image| image.color).collect()
        } else {
            Default::default()
        };
        let ids: Arc<[Arc<str>]> = tip.images.iter().map(|image| Arc::from(image.id.as_str())).collect();
        let tip = match &assets[..] {
            [] => BrushTip::AnalyticEllipse,
            [asset] => BrushTip::Mask(asset.clone()),
            _ => BrushTip::Masks { assets: assets.into(), order },
        };
        CompiledTip { tip, images, colors, ids }
    }

    fn colors(&mut self, b: &mut BrushSnapshot) {
        if let Some(color) = &self.view.part.tip.second_color {
            let tip = self.picture(PictureUse::Tip, &color.image, "tip.second_color").map_or(BrushTip::AnalyticEllipse, BrushTip::Mask);
            b.second_color = Some(TipSecondColor { tip, strength: color.strength as f32 });
        }
        if self.view.is_main() && let Some(color) = self.view.recipe.second_color {
            let rgba = color.rgba.map(|v| v as f32);
            let linear = match color.space {
                ColorSpace::SrgbLinear => RgbColor::from_linear(RgbSpace::Srgb, rgba).map(|_| rgba),
                ColorSpace::Srgb => RgbColor::new(RgbSpace::Srgb, rgba).and_then(|color| color.linear_in(RgbSpace::Srgb)),
                ColorSpace::DisplayP3 => RgbColor::new(RgbSpace::DisplayP3, rgba).and_then(|color| color.linear_in(RgbSpace::Srgb)),
            };
            match linear {
                Ok(linear) => b.color_dynamics.secondary_color_rgba_linear = linear,
                Err(why) => self.refused.push(Mistake::new("$.colors.second", why)),
            }
        }
    }

    fn procreate(&mut self, b: &mut BrushSnapshot) {
        let part = self.view.part;
        let mut mappings = Vec::new();
        for setting in table::procreate_settings().filter(|s| self.view.is_main() || s.main_only.is_none()) {
            let value = part.procreate.get(setting.id).copied().unwrap_or(setting.default);
            match (setting.field, value) {
                (Field::Amount(target, sensor), Value::Number(v)) if v != 0.0 => mappings.push(amount_mapping(target, sensor, v as f32)),
                _ => put(b, setting, value),
            }
        }
        b.mappings = mappings.into();
        let is_main = self.view.is_main();
        let curves: Vec<_> = CURVES.iter().filter(|curve| is_main || curve.main_only.is_none()).filter_map(|curve| Some((curve, part.curves.get(curve.id)?))).map(|(curve, points)| {
            let knots = in_32_bits(points);
            if !valid_natural_knots(&knots) { self.refuse(&format!("procreate.curves.{}", curve.id), "x must rise by at least 0.000001 in 32 bits"); }
            (curve.channel, knots)
        }).collect();
        if !curves.is_empty() {
            b.natural_curves = Some(CompiledCurveSet::compile_updating(None, curves.iter().map(|(channel, knots)| (*channel, &knots[..]))));
        }
    }

    fn rules(&self, b: &mut BrushSnapshot) {
        let part = self.view.part;
        let mut rules: Vec<_> = part.rules.iter().collect();
        if part.engine != Engine::Procreate {
            for law in LAWS {
                let said = |i: usize| law.amount_in(rules[i]).filter(|_| self.paints_the_same(b, &law, i, &rules));
                let Some((i, amount)) = (0..rules.len()).find_map(|i| Some((i, said(i)?))) else { continue };
                *(law.place)(b) = amount;
                rules.remove(i);
            }
        }
        let sliders: Vec<_> = table::settings().filter_map(|s| s.on(part.engine)).filter_map(|setting| self.slider(b, &setting, &rules)).collect();
        let mut mappings: Vec<_> = b.mappings.iter().cloned().chain(sliders).chain(self.mappings(rules, None)).collect();
        mappings.sort_by_key(|mapping| mapping.target as u8);
        b.mappings = mappings.into();
        if b.senses(BrushSensor::FadeSteps) { b.path.fade_steps = 1; }
    }

    fn paints_the_same(&self, b: &BrushSnapshot, law: &Law, i: usize, rules: &[&Rule]) -> bool {
        let rule = rules[i];
        let others: Vec<_> = rules.iter().enumerate().filter(|(at, other)| *at != i && other.target == rule.target).map(|(_, other)| *other).collect();
        let has = |how| others.iter().any(|other| other.how == how);
        if law.on_the_slider { return !has(How::Replace); }
        let setting = table::setting_on(self.view.part.engine, rule.target).expect("a rule's setting");
        let mut b = b.clone();
        b.mappings = self.slider(&mut b, &setting, &others).into_iter().chain(self.mappings(others.clone(), None)).collect();
        let (low, high) = b.target_range(setting.target.expect("a rule's target"));
        high <= setting.max as f32 && if rule.how == How::Multiply { !has(How::Add) } else { low >= setting.min as f32 }
    }

    fn slider(&self, b: &mut BrushSnapshot, setting: &Setting, rules: &[&Rule]) -> Option<BrushMapping> {
        let value = self.view.part.settings.get(setting.id).copied().filter(|value| *value != setting.default)?;
        let (target, Value::Number(v)) = (setting.target?, value) else { return None };
        let scattered = matches!(target, BrushTarget::ScatterAlong | BrushTarget::ScatterAcross)
            && rules.iter().any(|rule| rule.target == setting.id && rule.how != How::Add);
        if scattered { put(b, setting, Value::Number(0.0)); }
        (scattered || matches!(setting.field, Field::Slot)).then(|| constant(target, How::Replace, v as f32))
    }

    fn mappings(&self, mut rules: Vec<&Rule>, image: Option<&str>) -> Vec<BrushMapping> {
        rules.sort_by(|x, y| x.how.cmp(&y.how).then_with(|| x.id.cmp(&y.id)));
        let mut mappings: Vec<_> = rules.into_iter().filter_map(|rule| self.mapping(rule, image)).collect();
        mappings.sort_by_key(|mapping| mapping.target as u8);
        mappings
    }

    fn mapping(&self, rule: &Rule, image: Option<&str>) -> Option<BrushMapping> {
        let part = self.view.part;
        let target = table::setting_on(part.engine, rule.target)?.target?;
        let turned = |v: f64| if target == BrushTarget::Rotation && rule.how != How::Multiply { v.to_radians() } else { v };
        let (plain, curve) = match &rule.effect {
            Effect::Value(v) => (constant(target, rule.how, turned(*v) as f32), None),
            Effect::Driven(response, [low, high]) => {
                let ([input_min, input_max], exact) = (sensed(response), curve(response));
                let (curve, exact) = on_the_grid(response).map_or_else(|| (sampled(exact.as_ref()), exact.clone()), |curve| (curve, None));
                (BrushMapping {
                    sensor: response.by.sensor(), target, combine: combine(rule.how), input_min, input_max,
                    output_scale: (turned(*high) - turned(*low)) as f32, output_bias: turned(*low) as f32, curve, rule: None,
                }, exact)
            }
        };
        let scale = rule.scale.as_ref().map(|response| {
            let [input_min, input_max] = sensed(response);
            BrushRuleScale { sensor: response.by.sensor(), input_min, input_max, curve: self::curve(response) }
        });
        let ids: Vec<_> = std::iter::once(&*part.id).chain(image).chain([&*rule.id]).collect();
        let more = curve.is_some() || scale.is_some() || !rule.when.is_empty() || rule.by().is_some_and(Input::is_random);
        let rule = more.then(|| Arc::new(BrushRule { key: key(&ids), curve, when: conditions(&rule.when), scale }));
        Some(BrushMapping { rule, ..plain })
    }
}

pub(super) fn put(b: &mut BrushSnapshot, setting: &Setting, value: Value) {
    match (setting.field, value) {
        (Field::Number(place), Value::Number(v)) => *place(b) = v as f32,
        (Field::Degrees(place), Value::Number(v)) => *place(b) = v.to_radians() as f32,
        (Field::OneMinus(place), Value::Number(v)) => *place(b) = (1.0 - v) as f32,
        (Field::Power15(place), Value::Number(v)) => *place(b) = v.powf(1.5) as f32,
        (Field::Count(place), Value::Number(v)) => *place(b) = v as u8,
        (Field::TiltStart(channel), v) => {
            options(b).tilt_gates.entry(channel).or_default().angle = if let Value::Number(v) = v { Some(v as f32) } else { None };
        }
        (Field::Switch(place), Value::Switch(on)) => *place(b) = on,
        (Field::Reversed(place), Value::Switch(on)) => *place(b) = !on,
        (Field::Words(words), Value::Switch(on)) => (words[usize::from(on)].put)(b),
        (Field::Words(words), Value::Word(id)) => for word in words.iter().filter(|word| word.id == id) { (word.put)(b); },
        (Field::Point(pose), Value::Point(v)) => {
            let [width, height, rest @ ..] = v.map(|v| v as f32);
            let pose = &mut dry(b).poses[pose];
            (pose.radii, pose.relief) = ([width, height], rest);
        }
        _ => {}
    }
}

fn combine(how: How) -> BrushCombine {
    match how {
        How::Replace => BrushCombine::Replace,
        How::Multiply => BrushCombine::Multiply,
        How::Add => BrushCombine::Add,
    }
}

fn constant(target: BrushTarget, how: How, value: f32) -> BrushMapping {
    let sensor = BrushSensor::StrokeDistance;
    BrushMapping { sensor, target, combine: combine(how), output_scale: 0.0, output_bias: value, ..BrushMapping::pressure_size() }
}

fn key(ids: &[&str]) -> u32 {
    let bytes = ids.iter().flat_map(|id| id.bytes().chain([0]));
    bytes.fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

pub(crate) fn part_seed(id: &str) -> u32 { key(&[id]) }

fn in_engine_units(input: Input, v: f64) -> f32 {
    (match input {
        Input::Tilt => v.to_radians(),
        Input::Twist | Input::Direction => v / 360.0,
        Input::Stamp => v - 1.0,
        _ => v,
    }) as f32
}

fn sensed(response: &Response) -> [f32; 2] { response.range.map(|v| in_engine_units(response.by, v)) }

fn conditions(when: &When) -> Vec<BrushCondition> {
    when.iter().map(|(input, range)| BrushCondition { sensor: input.sensor(), range: range.map(|end| Some(in_engine_units(*input, end?))) }).collect()
}

pub(super) fn in_32_bits(points: &[[f64; 2]]) -> Vec<[f32; 2]> { points.iter().map(|point| point.map(|v| v as f32)).collect() }

fn curve(response: &Response) -> Option<RuleCurve> {
    let curve = response.curve.as_ref().filter(|curve| curve.points.iter().any(|[x, y]| *x as f32 != *y as f32))?;
    Some(RuleCurve::new(&in_32_bits(&curve.points), curve.straight))
}

fn sampled(curve: Option<&RuleCurve>) -> BrushCurve {
    curve.map_or(BrushCurve::LINEAR, |curve| BrushCurve { samples: BrushCurve::LINEAR.samples.map(|x| curve.sample(x)) })
}

fn on_the_grid(response: &Response) -> Option<BrushCurve> {
    let drawable = |curve: &Curve| (curve.straight || curve.points.len() == 2) && in_32_bits(&curve.points).iter().all(|[x, _]| BrushCurve::LINEAR.samples.contains(x));
    response.curve.as_ref().is_none_or(drawable).then(|| sampled(curve(response).as_ref()))
}

pub(super) fn full_amount(target: BrushTarget) -> Option<f32> {
    match target {
        BrushTarget::Hue | BrushTarget::Saturation | BrushTarget::Lightness | BrushTarget::SecondaryColor => Some(1.0),
        BrushTarget::Rotation => Some(std::f32::consts::TAU),
        _ => None,
    }
}

fn amount_mapping(target: BrushTarget, sensor: BrushSensor, v: f32) -> BrushMapping {
    let (combine, output_scale, output_bias) = full_amount(target)
        .map_or((BrushCombine::Multiply, v, 1.0 - v.max(0.0)), |full| (BrushCombine::Add, v * full, 0.0));
    BrushMapping { sensor, target, combine, output_scale, output_bias, ..BrushMapping::pressure_size() }
}
