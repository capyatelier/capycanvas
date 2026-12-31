use crate::tool_settings::{self, words};
use crate::{BrushCurveKey, Localizer, PenInput, TipTarget, UiLanguage};
use layer_core::recipe::{self, Effect, Engine, How, Input, Join, Part, Picture, Recipe, Response, Rule, Second, Shape, Texture, Tip, TipImage, Tool, table::{self, Kind, Setting, Value}};
use layer_core::{AssetId, BrushMapping, BrushSnapshot, DefaultBrushPreset as Preset};
use std::collections::{BTreeMap, BTreeSet};

const PICTURE: &str = "a picture";
const RAMP: [[f64; 2]; 3] = [[0.0, 0.1], [0.4, 0.7], [1.0, 0.9]];
const SIZES: [f64; 2] = [0.5, 10_000.0];
type Amount = fn(&mut Second) -> &mut f64;

fn plain(engine: Engine, shape: Shape, tip: TipTarget) -> Recipe {
    let tool = match engine { Engine::Blend | Engine::Filter => Tool::Blend, Engine::Liquify => Tool::Liquify, Engine::Retouch => Tool::Clone, _ => Tool::Brush };
    let second = (tip == TipTarget::Second).then(|| Second { part: Part { id: "second".into(), ..plain_part(engine, shape) }, combine: Join::Multiply, strength: 0.5, size_ratio: 2.0, size_offset_px: 3.0 });
    let main = plain_part(engine, if second.is_some() { Shape::Round } else { shape });
    Recipe { id: "plain".into(), name: "Plain".into(), tool, main, second, second_color: None, controls: Vec::new(), info: Default::default(), extra: Default::default(), source: None }
}

fn part(recipe: &mut Recipe, tip: TipTarget) -> &mut Part {
    match tip { TipTarget::Primary => &mut recipe.main, TipTarget::Second => &mut recipe.second.as_mut().unwrap().part }
}

fn plain_part(engine: Engine, shape: Shape) -> Part {
    let size = |by| Rule { id: "size".into(), target: "size", how: How::Multiply, when: BTreeMap::new(), scale: None,
        effect: Effect::Driven(Response { by, range: Response::FULL, curve: None }, [0.5, 1.0]) };
    let rules = matches!(engine, Engine::Stamp | Engine::Ink | Engine::DryMedia).then(|| size(Input::Pressure)).into_iter().collect();
    let image = || TipImage { id: "image".into(), image: PICTURE.into(), color: None, when: BTreeMap::new(), weight: None, rules: Vec::new() };
    let tip = Tip { shape, order: None, images: (shape == Shape::Images).then(image).into_iter().collect(), second_color: None };
    let texture = engine.textured().then(|| Texture { id: "texture".into(), picture: Picture::Image(PICTURE.into()), color: None });
    Part { id: "main".into(), engine, settings: BTreeMap::new(), procreate: BTreeMap::new(), curves: BTreeMap::new(), tip, texture, rules }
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
            .chain(words::pen_parts(brush, id).flat_map(words::PenPart::parts).filter(part)).chain([id]))
        .chain(choices.filter(|id| offered(id) || words::is_style(id))).chain([tool_settings::COLOR_MIXING]).collect()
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
    let tips = [(TipTarget::Primary, Some(&curves.main)), (TipTarget::Second, curves.second.as_ref().map(|second| &second.part))];
    let shown: BTreeSet<_> = controls(preset, &brush).into_iter().flat_map(|id| words::pen_parts(&brush, id).filter_map(words::PenPart::curve))
        .chain(tips.iter().filter_map(|(tip, _)| BrushCurveKey::of_channel(*tip, layer_core::ResponseChannel::PressureOverall))).collect();
    for (tip, part) in tips {
        for (channel, points) in part.into_iter().flat_map(recipe::pressure_curves) {
            let Some(key) = BrushCurveKey::of_channel(tip, channel).filter(|key| shown.contains(key)) else { continue };
            crate::tools::preview_curve_edit(&mut brush, key, &points);
        }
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

fn differences(engine: Engine, tip: TipTarget, say: impl Fn(&mut Recipe)) -> Option<String> {
    let mut first = None;
    for &shape in engine.shapes() {
        let plain = plain(engine, shape, tip);
        let mut recipe = plain.clone();
        say(&mut recipe);
        let target = compiled(&recipe);
        let built = rebuilt(preset(engine), &target, &recipe, compiled(&plain));
        let words = |brush| recipe::from_snapshot(brush, "", "", recipe.tool, &|asset| asset.0.to_string()).recipe;
        let (mut wanted, mut built) = (words(&target), words(&built));
        if (&wanted.main, &wanted.second) == (&built.main, &built.second) {
            if wanted != words(&compiled(&plain)) { return None; }
            continue;
        }
        let told = |recipe: &mut Recipe| {
            let joined = recipe.second.as_ref().map(|second| (second.combine, second.strength, second.size_ratio, second.size_offset_px));
            let part = part(recipe, tip);
            format!("{:?} {:?} {:?} {:?} {joined:?}", part.settings, part.procreate, part.curves, part.rules)
        };
        first.get_or_insert_with(|| format!("wants {}, gets {}", told(&mut wanted), told(&mut built)));
    }
    first
}

#[test]
fn every_word_of_a_brush_file_can_be_set_in_the_editor() {
    let mut wrong = Vec::new();
    let mut check = |name: String, reason: Option<&str>, missing: Option<String>| match (missing, reason) {
        (Some(difference), None) => wrong.push(format!("{name}: {difference}")),
        (None, Some(reason)) => wrong.push(format!("{name}: has a control, but the table says \"{reason}\"")),
        _ => {}
    };
    let engines = Engine::ALL.iter().map(|&engine| (engine, TipTarget::Primary)).chain([(Engine::Stamp, TipTarget::Second), (Engine::Procreate, TipTarget::Second)]);
    for (engine, tip) in engines {
        let on_tip = |main_only: Option<table::MainOnly>| tip == TipTarget::Primary || main_only.is_none();
        let shared = table::settings().filter_map(|setting| setting.on(engine)).map(|setting| (false, setting));
        let own = table::procreate_settings().filter(|_| engine == Engine::Procreate).map(|setting| (true, *setting));
        for (own, setting) in shared.chain(own).filter(|(_, setting)| on_tip(setting.main_only)) {
            let missing = values(engine, &setting).into_iter().find_map(|value| differences(engine, tip, |recipe| {
                let part = part(recipe, tip);
                if own { &mut part.procreate } else { &mut part.settings }.insert(setting.id, value);
            }));
            check(format!("{tip:?} {} {}", engine.id(), setting.id), setting.no_control_on(engine), missing);
        }
        for curve in table::CURVES.iter().filter(|curve| engine == Engine::Procreate && on_tip(curve.main_only)) {
            check(format!("{tip:?} curve {}", curve.id), None, differences(engine, tip, |recipe| { part(recipe, tip).curves.insert(curve.id, RAMP.into()); }));
        }
        if tip == TipTarget::Primary { continue; }
        for join in Join::ALL {
            check(format!("{} join {join:?}", engine.id()), None, differences(engine, tip, |recipe| recipe.second.as_mut().unwrap().combine = *join));
        }
        let amounts: [(_, Amount); 3] = [(&table::JOIN_STRENGTH, |second| &mut second.strength), (&table::SIZE_RATIO, |second| &mut second.size_ratio),
            (&table::SIZE_OFFSET, |second| &mut second.size_offset_px)];
        for (setting, amount) in amounts {
            let missing = [setting.min, (setting.min + setting.max) * 0.5, setting.max].into_iter()
                .find_map(|value| differences(engine, tip, |recipe| *amount(recipe.second.as_mut().unwrap()) = value));
            check(format!("{} {}", engine.id(), setting.id), None, missing);
        }
    }
    assert!(wrong.is_empty(), "{} words:\n{}", wrong.len(), wrong.join("\n"));
}

fn words(brush: &BrushSnapshot) -> Recipe { recipe::from_snapshot(brush, "", "", Tool::Brush, &|asset| asset.0.to_string()).recipe }

fn edited(brush: &BrushSnapshot, id: &str, value: f32) -> BrushSnapshot { tool_settings::edit_value(brush, id, value).unwrap_or_else(|error| panic!("{id}: {error:?}")) }

#[test]
fn a_value_that_pen_rules_multiply_or_add_to_stays_the_settings_own() {
    let leafield = crate::tools::defaults(Preset::Leafield);
    assert_eq!(tool_settings::value(&leafield, "scatter_across"), Some(0.3));
    assert!(tool_settings::blocked("scatter_across", &leafield).is_none());
    let wider = edited(&leafield, "scatter_across", 0.5);
    assert_eq!((tool_settings::value(&wider, "scatter_across"), wider.path.jitter_across, wider.mappings.len()), (Some(0.5), 0.0, leafield.mappings.len()));
    assert_eq!(edited(&wider, "scatter_across", 0.3), leafield);
    let fading = edited(&leafield, "scatter_across@distance", 0.5);
    assert_eq!((tool_settings::value(&fading, "scatter_across"), tool_settings::value(&fading, "scatter_across@distance")), (Some(0.3), Some(0.5)));
    assert_eq!(edited(&fading, "scatter_across@distance", 0.0), leafield);

    let saved = words(&leafield);
    let wider = recipe::updated(&saved, &leafield, &wider, &|asset| asset.0.to_string()).recipe;
    assert_eq!(wider.main.settings.get("scatter_across"), Some(&Value::Number(0.5)));
    assert_eq!(wider.main.rules, saved.main.rules);

    let mut always = saved.clone();
    always.main.settings.remove("scatter_across");
    always.main.rules.push(Rule { id: "always".into(), target: "scatter_across", how: How::Replace, effect: Effect::Value(0.3), when: BTreeMap::new(), scale: None });
    let before = compiled(&always);
    let after = recipe::updated(&always, &before, &edited(&before, "scatter_across", 0.5), &|asset| asset.0.to_string()).recipe;
    assert_eq!(tool_settings::value(&compiled(&after), "scatter_across"), Some(0.5));

    let mut shifted = plain(Engine::Stamp, Shape::Round, TipTarget::Primary);
    shifted.main.settings.insert("hue_shift", Value::Number(0.2));
    assert!(tool_settings::blocked("stamp_hue_jitter", &compiled(&shifted)).is_none());
    assert_eq!(words(&compiled(&shifted)).main.settings, shifted.main.settings);
}

#[test]
fn moving_a_pen_response_keeps_how_its_rule_changes_the_setting() {
    let kept = [(Preset::Leafield, "scatter_across@pressure"), (Preset::BroadCharcoal, "angle@direction"), (Preset::Sketcher, "angle@direction")];
    for (preset, id) in kept {
        let brush = crate::tools::defaults(preset);
        let entry = tool_settings::dynamic(id).unwrap();
        let rule = |brush: &BrushSnapshot| tool_settings::rule_of(brush, &entry).unwrap().clone();
        let how = |brush: &BrushSnapshot| (rule(brush).combine, rule(brush).when().to_vec(), brush.mappings.len());
        let moved = edited(&brush, id, 0.25);
        assert_eq!((how(&moved), tool_settings::value(&moved, id)), (how(&brush), Some(0.25)), "{preset:?}");
        let back = edited(&moved, id, tool_settings::value(&brush, id).unwrap());
        assert_eq!(how(&back), how(&brush), "{preset:?}");
        let off = [|rule: BrushMapping| rule.output_scale, |rule: BrushMapping| rule.output_bias].map(|part| (part(rule(&back)) - part(rule(&brush))).abs());
        assert!(off.iter().all(|off| *off < 1e-6), "{preset:?} {off:?}");
    }
    let shows = |preset| tool_settings::response(&crate::tools::defaults(preset), "angle", crate::PenInput::Direction);
    assert_eq!([Preset::BroadCharcoal, Preset::Sketcher].map(shows), [Some("angle@direction"), None]);
}

#[test]
fn a_fixed_change_is_shown_where_a_brush_has_or_can_use_one() {
    let shown = |brush: &BrushSnapshot, setting: &str| words::pen_parts(brush, setting).flat_map(|part| part.more())
        .filter(|id| id.contains("@") && tool_settings::supports(brush, id)).collect::<Vec<_>>();
    let mut recipe = plain(Engine::Stamp, Shape::Round, TipTarget::Second);
    let brush = compiled(&recipe);
    assert_eq!(shown(&brush, "angle"), ["angle@fixed", "angle@leaning"]);
    assert_eq!(shown(&brush, "second_angle"), ["second_angle@fixed", "second_angle@leaning"]);
    assert!(shown(&brush, "flow").is_empty() && shown(&brush, "size").is_empty());
    assert_eq!(shown(&crate::tools::defaults(Preset::Leafield), "flow"), ["flow@fixed"]);
    assert!(tool_settings::blocked("angle@leaning", &brush).is_some() && tool_settings::blocked("angle@fixed", &brush).is_none());

    let quarter = -std::f32::consts::FRAC_PI_2;
    let leaning = edited(&edited(&brush, "angle@fixed", quarter), "angle@leaning", 1.0);
    assert!(tool_settings::blocked("angle@leaning", &leaning).is_none());
    let saved = words(&leaning);
    let rule = saved.main.rules.iter().find(|rule| rule.target == "angle").unwrap();
    assert_eq!((saved.main.rules.len(), rule.how), (brush.mappings.len() + 1, How::Add));
    assert!(matches!(rule.effect, Effect::Driven(_, [-90.0, -90.0])), "{rule:?}");
    let from = rule.when.get(&Input::Tilt).unwrap()[0].unwrap();
    assert!((from - 0.001).abs() < 1e-6, "{from}");
    let turned = compiled(&saved);
    assert_eq!(["angle@fixed", "angle@leaning"].map(|id| tool_settings::is_in_use(id, &turned) || tool_settings::choice_in_use(id, &turned)), [true, true]);

    recipe.main.rules.push(Rule { id: "contact".into(), target: "flow", how: How::Multiply, effect: Effect::Value(0.6), when: BTreeMap::new(), scale: None });
    let soft = compiled(&recipe);
    assert_eq!((shown(&soft, "flow"), tool_settings::value(&soft, "flow@fixed")), (vec!["flow@fixed"], Some(0.6)));
    let fading = edited(&soft, "flow@distance", 0.5);
    assert_eq!(["flow@fixed", "flow@distance"].map(|id| tool_settings::value(&fading, id)), [Some(0.6), Some(0.5)]);

    let held = crate::tools::defaults(Preset::Sketcher);
    assert_eq!(shown(&held, "angle"), ["angle@fixed"]);
    assert!(tool_settings::blocked("angle@fixed", &held).is_some());
    assert_eq!(edited(&held, "angle@fixed", 1.0), held);
}
