use crate::tool_settings::{self, words};
use crate::{BrushCurveKey, Localizer, PenInput, UiLanguage};
use layer_core::recipe::{self, Effect, Engine, How, Input, Part, Picture, Recipe, Response, Rule, Shape, Texture, Tip, TipImage, Tool, table::{self, Kind, Setting, Value}};
use layer_core::{AssetId, BrushSnapshot, DefaultBrushPreset as Preset};
use std::collections::{BTreeMap, BTreeSet};

const PICTURE: &str = "a picture";
const RAMP: [[f64; 2]; 3] = [[0.0, 0.1], [0.4, 0.7], [1.0, 0.9]];
const SIZES: [f64; 2] = [0.5, 10_000.0];

fn plain(engine: Engine, shape: Shape) -> Recipe {
    let size = |by| Rule { id: "size".into(), target: "size", how: How::Multiply, when: BTreeMap::new(), scale: None,
        effect: Effect::Driven(Response { by, range: Response::FULL, curve: None }, [0.5, 1.0]) };
    let rules = matches!(engine, Engine::Stamp | Engine::Ink | Engine::DryMedia).then(|| size(Input::Pressure)).into_iter().collect();
    let image = || TipImage { id: "image".into(), image: PICTURE.into(), color: None, when: BTreeMap::new(), weight: None, rules: Vec::new() };
    let tip = Tip { shape, order: None, images: (shape == Shape::Images).then(image).into_iter().collect(), second_color: None };
    let texture = engine.textured().then(|| Texture { id: "texture".into(), picture: Picture::Image(PICTURE.into()), color: None });
    let main = Part { id: "main".into(), engine, settings: BTreeMap::new(), procreate: BTreeMap::new(), curves: BTreeMap::new(), tip, texture, rules };
    let tool = match engine { Engine::Blend | Engine::Filter => Tool::Blend, Engine::Liquify => Tool::Liquify, Engine::Retouch => Tool::Clone, _ => Tool::Brush };
    Recipe { id: "plain".into(), name: "Plain".into(), tool, main, second: None, second_color: None, controls: Vec::new(), info: Default::default(), extra: Default::default(), source: None }
}

fn preset(engine: Engine) -> u32 {
    (match engine {
        Engine::Stamp | Engine::Procreate => Preset::Paintbrush,
        Engine::Ink => Preset::GPen,
        Engine::DryMedia => Preset::Pencil,
        Engine::Watercolor => Preset::WatercolorWash,
        Engine::Blend | Engine::Filter => Preset::Smudge,
        Engine::Liquify => Preset::LiquifyPush,
        Engine::Retouch => Preset::CloneStamp,
    }) as u32
}

fn compiled(recipe: &Recipe) -> BrushSnapshot {
    recipe::compile(recipe, &|_, name| Some(AssetId::from(name))).unwrap_or_else(|mistakes| panic!("{mistakes:?}")).brush
}

fn controls(preset: u32, brush: &BrushSnapshot) -> BTreeSet<&'static str> {
    let localizer = Localizer::shared(UiLanguage::English);
    let offers = tool_settings::Offers::of(preset, brush);
    let offered = |id: &&'static str| offers.has(id);
    let choices = tool_settings::CHOICES.iter().filter(|choice| choice.applies(brush)).map(|choice| choice.id);
    let numbers: BTreeSet<_> = tool_settings::controls(preset, brush, &localizer).into_iter().map(|setting| setting.id).collect();
    let part = |id: &&'static str| numbers.contains(id) || tool_settings::choice(id).is_some_and(|choice| choice.applies(brush));
    numbers.iter().copied().filter(offered)
        .flat_map(|id| PenInput::ALL.into_iter().filter_map(move |input| tool_settings::response(brush, id, input))
            .chain(words::pen_parts(brush, id).flat_map(words::PenWords::parts).filter(part)).chain([id]))
        .chain(choices.filter(|id| offered(id) || words::is_style(id))).chain([tool_settings::TAPER, tool_settings::COLOR_MIXING]).collect()
}

fn rebuilt(preset: u32, target: &BrushSnapshot, curves: &Recipe, mut brush: BrushSnapshot) -> BrushSnapshot {
    let differs = |brush: &BrushSnapshot, id: &&str| tool_settings::value(brush, id).zip(tool_settings::value(target, id)).is_some_and(|(now, wanted)| now != wanted);
    let listed = |brush: &BrushSnapshot, id: &str, wanted: f32| tool_settings::choice(id).is_none_or(|choice| choice.toggle || choice.options_for(brush).iter().any(|(value, _)| f32::from(*value) == wanted));
    for _ in 0..3 {
        let edits: Vec<_> = controls(preset, &brush).into_iter().filter(|id| differs(&brush, id)).collect();
        for id in &edits {
            let wanted = tool_settings::value(target, id).filter(|&wanted| listed(&brush, id, wanted));
            if let Some(next) = wanted.and_then(|wanted| tool_settings::edit_value(&brush, id, wanted).ok()) { brush = next; }
        }
        if edits.is_empty() { break; }
    }
    let shown: BTreeSet<_> = controls(preset, &brush).into_iter().flat_map(|id| words::pen_parts(&brush, id).filter_map(|words| words.curve))
        .chain([layer_core::ResponseChannel::PressureOverall]).collect();
    for (channel, points) in recipe::pressure_curves(curves).filter(|(channel, _)| shown.contains(channel)) {
        crate::tools::preview_curve_edit(&mut brush, BrushCurveKey::from_response_channel(channel), &points);
    }
    brush
}

fn values(engine: Engine, setting: &Setting) -> Vec<Value> {
    let [least, most] = if setting.id == "size" { SIZES } else { [setting.min, setting.max] };
    let turns_past_half = engine == Engine::Procreate && matches!(setting.id, "follow_tilt" | "follow_twist");
    let whole = |v: f64| if setting.whole { v.round() } else { v };
    match setting.kind() {
        Kind::Number => [least, if turns_past_half { least } else { (least + most) * 0.5 }, most].map(|v| Value::Number(whole(v))).into(),
        Kind::Switch => [false, true].map(Value::Switch).into(),
        Kind::Choice => setting.words().iter().map(|word| Value::Word(word.id)).collect(),
        Kind::Point => table::POINT_ENDS.into_iter().enumerate().flat_map(|(place, [least, most])| [least, (least + most) * 0.5, most].map(|v| {
            let Value::Point(mut point) = setting.default else { unreachable!() };
            point[place] = v;
            Value::Point(point)
        })).collect(),
    }
}

fn differences(engine: Engine, say: impl Fn(&mut Part)) -> Option<String> {
    let mut first = None;
    for &shape in engine.shapes() {
        let plain = plain(engine, shape);
        let mut recipe = plain.clone();
        say(&mut recipe.main);
        let target = compiled(&recipe);
        let built = rebuilt(preset(engine), &target, &recipe, compiled(&plain));
        let words = |brush| recipe::from_snapshot(brush, "", "", recipe.tool, &|asset| asset.0.to_string()).recipe.main;
        let (wanted, built) = (words(&target), words(&built));
        let told = |part: &Part| format!("{:?} {:?} {:?} {:?}", part.settings, part.procreate, part.curves, part.rules);
        if wanted == built { return None; }
        first.get_or_insert_with(|| format!("wants {}, gets {}", told(&wanted), told(&built)));
    }
    first
}

#[test]
fn every_word_of_a_brush_file_can_be_set_in_the_editor() {
    let mut wrong = Vec::new();
    for &engine in Engine::ALL {
        let shared = table::settings().filter_map(|setting| setting.on(engine)).map(|setting| (false, setting));
        let own = table::procreate_settings().filter(|_| engine == Engine::Procreate).map(|setting| (true, *setting));
        for (own, setting) in shared.chain(own) {
            let missing = values(engine, &setting).into_iter().find_map(|value| differences(engine, |part| {
                if own { &mut part.procreate } else { &mut part.settings }.insert(setting.id, value);
            }));
            match (missing, setting.no_control_on(engine)) {
                (Some(difference), None) => wrong.push(format!("{} {}: {difference}", engine.id(), setting.id)),
                (None, Some(reason)) => wrong.push(format!("{} {}: has a control, but the table says \"{reason}\"", engine.id(), setting.id)),
                _ => {}
            }
        }
    }
    for curve in table::CURVES {
        let missing = differences(Engine::Procreate, |part| { part.curves.insert(curve.id, RAMP.into()); });
        wrong.extend(missing.map(|difference| format!("curve {}: {difference}", curve.id)));
    }
    assert!(wrong.is_empty(), "{} words:\n{}", wrong.len(), wrong.join("\n"));
}
