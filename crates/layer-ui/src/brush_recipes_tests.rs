use super::*;
use crate::tool_settings::settled;
use crate::tools::{OWN_BRUSH_FIRST, defaults, stamp_defaults};
use layer_core::recipe::{Reading, compile, write};
use layer_core::{BrushSensor, PaintHandle, Point, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool};
use crate::{Localizer, UiLanguage};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

const OWN: u32 = OWN_BRUSH_FIRST;
const ID: &str = "0123456789abcdef0123456789abcdef";
const SHARE: usize = 8;
const NEWER_THAN_RECIPES: [&str; 1] = [crate::tool_settings::PICKUP];

fn own_brush(base: DefaultBrushPreset, saved: Value) -> ToolMemory {
    let mut own = json!({"base": base as u32, "name": "Own", "uid": ID});
    own.as_object_mut().unwrap().extend(saved.as_object().unwrap().clone());
    let mut tools = ToolMemory::default();
    tools.brushes.insert(OWN, serde_json::from_value(own).unwrap());
    tools
}

fn changes(tools: &ToolMemory) -> BrushFields {
    let ToolMemory { overrides, second_tips, .. } = tools;
    BrushFields { settings: overrides.get(&OWN).cloned().unwrap_or_default(), second_tip: second_tips.get(&OWN).cloned(), ..Default::default() }
}

fn beta(tools: &ToolMemory) -> Result<BrushSnapshot, String> {
    let own = &tools.brushes[&OWN];
    let (_, [_, mut painted]) = own.as_the_beta_painted(&changes(tools))?;
    (painted.second_brush, painted.second_color) = beta_second_at_work(own.base, &painted);
    Ok(painted)
}

fn converted(tools: &ToolMemory) -> Result<OldBrush, String> { tools.brushes[&OWN].converted(OWN, &changes(tools)) }

fn difference(place: &str, a: &Value, b: &Value) -> Option<String> {
    let none = &Value::Null;
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if { let [a, b] = [a, b].map(|n| n.as_f64().unwrap()); (a - b).abs() <= 1e-6 * a.abs().max(1.0) } => None,
        (Value::Array(a), Value::Array(b)) => (0..a.len().max(b.len())).find_map(|i| difference(&format!("{place}/{i}"), a.get(i).unwrap_or(none), b.get(i).unwrap_or(none))),
        (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys()).find_map(|key| difference(&format!("{place}/{key}"), a.get(key).unwrap_or(none), b.get(key).unwrap_or(none))),
        _ => (a != b).then(|| format!("{place}: {a} {b}")),
    }
}

fn painted(base: DefaultBrushPreset, brush: &BrushSnapshot) -> Value {
    let active = BrushSnapshot {
        second_brush: brush.active_second_brush().cloned(),
        second_color: brush.active_second_color().cloned(),
        ..brush.clone()
    };
    let recipe = |brush: &BrushSnapshot| from_snapshot(brush, ID, "Own", recipe_tool(tool(base as u32)), &picture_name).recipe;
    let compiled = compile(&recipe(&active), &picture_asset).unwrap().brush;
    by_setting(serde_json::from_str(&write(&recipe(&compiled))).unwrap())
}

fn by_setting(mut recipe: Value) -> Value {
    if let Some(rules) = recipe["parts"][0].get_mut("rules").and_then(Value::as_array_mut) {
        for rule in rules.iter_mut() {
            rule["id"] = Value::Null;
            if rule["out"][0] == rule["out"][1] && !rule["out"].is_null() { *rule = json!({"target": rule["target"], "how": rule["how"], "value": rule["out"][0]}); }
        }
        rules.sort_by_key(|rule| ["target", "how", "by", "out"].map(|member| rule[member].to_string()));
    }
    recipe
}

fn beyond(what: &str) -> bool { what.ends_with("comes after an addition") || what == "fall off by the size of each stamp" }

fn on_every_base<T: Send>(check: impl Fn(DefaultBrushPreset) -> Vec<T> + Sync) -> Vec<T> {
    let bases = DefaultBrushPreset::ALL;
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..threads).map(|n| {
            let (bases, check) = (&bases, &check);
            scope.spawn(move || bases.iter().skip(n).step_by(threads).flat_map(|base| check(*base)).collect::<Vec<_>>())
        }).collect();
        started.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    })
}

#[test]
fn saved_settings_make_the_same_brush_as_a_recipe() {
    let ids = crate::tool_settings::every_saved_id();
    let wrong = on_every_base(|base| {
        let mut wrong = Vec::new();
        for (n, id) in ids.iter().enumerate().skip(base as usize % SHARE).step_by(SHARE) {
            let value = [0.0, 1.0, 0.3, 2.0, 5.0][(n / SHARE + base as usize) % 5];
            let tools = own_brush(base, json!({"settings": {*id: value}}));
            let Ok(before) = beta(&tools) else { assert!(converted(&tools).is_err(), "{base:?} {id} {value}"); continue };
            let before = BrushSnapshot {
                second_brush: before.second_brush.clone().filter(|second| second.strength > 0.0),
                second_color: before.second_color.clone().filter(|color| color.strength > 0.0),
                ..before
            };
            match converted(&tools) {
                Err(why) => wrong.push(format!("{base:?} {id} {value} {why}")),
                Ok(old) if old.left_out.iter().any(|what| beyond(what)) => {}
                Ok(old) => {
                    let now = compile(&old.recipe, &picture_asset).unwrap().brush;
                    wrong.extend(difference("", &painted(base, &now), &painted(base, &before)).map(|what| format!("{base:?} {id} {value} {what}")));
                }
            }
        }
        wrong
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn copies_made_in_the_beta_keep_the_built_in_brush_the_beta_had() {
    use DefaultBrushPreset::{Halftone, HardEraser, SoftEraser};
    let checksum: String = Sha256::digest(FROZEN).iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(checksum, "3cacb72148152474315ca313bc8a43a796f62b0b9d6b8780fa0fdb0bf9aa8ac7");
    let (of_the_beta, later): (Vec<_>, Vec<_>) = DefaultBrushPreset::ALL.into_iter().partition(|&base| (base as u32) < Halftone as u32 || matches!(base, HardEraser | SoftEraser));
    let mut lines = 0;
    for base in of_the_beta {
        let (swept, stamp) = (frozen(base, false).unwrap(), frozen(base, true));
        assert_eq!(stamp.is_some(), stamp_defaults(base).is_some(), "{base:?}");
        let copy = own_brush(base, json!({})).brush(OWN).unwrap();
        assert_eq!(difference("", &painted(base, &copy), &painted(base, &swept)), None, "{base:?}");
        lines += 1 + usize::from(stamp.is_some());
    }
    assert_eq!(FROZEN.lines().count(), lines);
    assert!(later.into_iter().all(|base| [false, true].into_iter().all(|stamp| frozen(base, stamp).is_none())));
}

fn image_tip(names: &[&str]) -> Value {
    let assets: Vec<_> = names.iter().map(|name| format!("builtin:brush-tip/dry-ink-{name}-v1")).collect();
    assert!(assets.iter().all(|asset| built_in_picture_name(asset).is_some()), "{assets:?}");
    let tip = match &assets[..] {
        [asset] => crate::SavedBrushTip::image(asset.clone()),
        _ => crate::SavedBrushTip::images(assets, layer_core::BrushTipOrder::Random),
    };
    serde_json::to_value(tip).unwrap()
}

fn unsaved(mut tools: ToolMemory, settings: &[(&str, f32)]) -> ToolMemory {
    if !settings.is_empty() { tools.overrides.insert(OWN, settings.iter().map(|(id, value)| ((*id).into(), *value)).collect()); }
    tools
}

#[test]
fn a_second_tip_stays_if_the_beta_painted_it() {
    use DefaultBrushPreset::{BristleDab, Paintbrush, SoftEraser};
    const MASK: f32 = 1.0;
    const WASH: f32 = 2.0;
    const COLORS: f32 = 5.0;
    type Settings = &'static [(&'static str, f32)];
    type Case = (&'static str, DefaultBrushPreset, &'static [&'static str], Settings, Settings, Option<(&'static str, f64, usize)>);
    let cases: &[Case] = &[
        ("a Mask", Paintbrush, &["sweep"], &[("second_mode", MASK), ("second_strength", 0.7)], &[], Some(("multiply", 0.7, 1))),
        ("a Wash with two pictures", Paintbrush, &["sweep", "tufts"], &[("second_mode", WASH)], &[], Some(("wash", 1.0, 2))),
        ("a round Mask", Paintbrush, &[], &[("second_mode", MASK)], &[], Some(("multiply", 1.0, 0))),
        ("Two colors on a dry brush", Paintbrush, &["sweep"], &[("second_mode", COLORS)], &[], None),
        ("Two colors on a brush that mixes", BristleDab, &["sweep", "tufts"], &[("second_mode", COLORS), ("second_strength", 0.7)], &[], Some(("color", 0.7, 1))),
        ("Two colors that borrow the main picture", BristleDab, &[], &[("second_mode", COLORS)], &[], Some(("color", 1.0, 1))),
        ("Two colors on an eraser", SoftEraser, &["sweep"], &[("second_mode", COLORS), ("pull", 0.5)], &[], None),
        ("a Mask on a brush that mixes", BristleDab, &["sweep"], &[("second_mode", MASK)], &[], None),
        ("a Mask on a brush that mixes, with a larger size", BristleDab, &["sweep"], &[("second_mode", MASK)], &[("size", 90.0)], None),
        ("a Mask at strength 0", Paintbrush, &["sweep"], &[("second_mode", MASK), ("second_strength", 0.0)], &[], None),
        ("a Mask at strength 0, with a larger size", Paintbrush, &["sweep"], &[("second_mode", MASK), ("second_strength", 0.0)], &[("size", 90.0)], None),
        ("a Mask at strength 0, now at 70%", Paintbrush, &["sweep"], &[("second_mode", MASK), ("second_strength", 0.0)], &[("second_strength", 0.7)], Some(("multiply", 0.0, 1))),
        ("a Mask at strength 0, now twice as large", Paintbrush, &["sweep"], &[("second_mode", MASK), ("second_strength", 0.0)], &[("second_size", 2.0)], Some(("multiply", 0.0, 1))),
        ("a tip that is off, now a Wash", Paintbrush, &["sweep"], &[("second_strength", 0.7)], &[("second_mode", WASH)], Some(("wash", 0.0, 1))),
        ("a Mask on a brush that mixes, now dry", Paintbrush, &["sweep"], &[("second_mode", MASK), ("pull", 0.5)], &[("pull", 0.0)], Some(("multiply", 0.0, 1))),
        ("a Gloss tip", Paintbrush, &["sweep"], &[("second_mode", 6.0)], &[], None),
    ];
    for (title, base, pictures, saved, changed, expected) in cases {
        let settings: serde_json::Map<_, _> = saved.iter().map(|(id, value)| ((*id).into(), json!(value))).collect();
        let tip = if pictures.is_empty() { json!(crate::SavedBrushTip::Round) } else { image_tip(pictures) };
        let tools = unsaved(own_brush(*base, json!({"settings": settings, "second_tip": tip})), changed);
        let old = converted(&tools).unwrap();
        let (second, color) = (old.recipe.second.as_ref(), old.recipe.main.tip.second_color.as_ref());
        let found = second.map(|second| (second.combine.id(), second.strength, second.part.tip.images.len())).or(color.map(|color| ("color", color.strength, 1)));
        assert_eq!(found, *expected, "{title}");
        let painted_brush = beta(&tools).unwrap();
        let painted = painted_brush.active_second_brush().map(|second| second.strength)
            .or_else(|| painted_brush.active_second_color().map(|color| color.strength))
            .filter(|strength| *strength > 0.0);
        let unsaved_strength = changed.iter().find(|(id, _)| *id == "second_strength").map(|(_, strength)| *strength).or(old.woken.settings.get("second_strength").copied());
        assert_eq!(unsaved_strength.or(found.map(|(_, strength, _)| strength as f32)).filter(|strength| *strength > 0.0), painted, "{title}");
        assert_eq!(old.left_out, [""; 0], "{title}");
        assert_eq!(recipe::read(write(&old.recipe).as_bytes()), Reading::Recipe(Box::new(old.recipe.clone())), "{title}");
    }
}

#[test]
fn a_second_brush_holds_every_value_a_second_tip_could_have() {
    for (mode, tip) in [1.0, 2.0].into_iter().flat_map(|mode| [(mode, image_tip(&["sweep", "tufts"])), (mode, json!(crate::SavedBrushTip::Round))]) {
        let mut tools = own_brush(DefaultBrushPreset::Paintbrush, json!({"settings": {"second_mode": mode}, "second_tip": tip}));
        let brush = beta(&tools).unwrap();
        let controls = crate::tool_settings::controls(DefaultBrushPreset::Paintbrush as u32, &brush, &Localizer::shared(UiLanguage::English));
        let controls: Vec<_> = controls.into_iter().filter(|control| control.id.starts_with("second_") && control.id != "second_mode").collect();
        assert!(controls.len() > 8);
        let ends = |control: &crate::ToolSetting| if control.id == "second_angle" { [control.numeric.soft_min, control.numeric.soft_max] } else { [control.numeric.min, control.numeric.max] };
        for end in [0, 1] {
            let settings = &mut tools.brushes.get_mut(&OWN).unwrap().settings;
            settings.extend(controls.iter().map(|control| (control.id.to_owned(), ends(control)[end] as f32)));
            settings.insert("second_strength".into(), 0.5);
            let brush = beta(&tools).unwrap().second_brush.unwrap();
            let recipe = converted(&tools).unwrap().recipe;
            assert_eq!(recipe::read(write(&recipe).as_bytes()), Reading::Recipe(Box::new(recipe.clone())));
            let compiled = compile(&recipe, &picture_asset).unwrap();
            let second = compiled.brush.second_brush.unwrap();
            let shape = (second.brush.spacing, second.brush.aspect, second.brush.angle_radians, second.brush.shape.follow_direction, second.brush.shape.rotation_jitter);
            assert_eq!(shape, (brush.brush.spacing, brush.brush.aspect, brush.brush.angle_radians, brush.brush.shape.follow_direction, brush.brush.shape.rotation_jitter));
            let scatter = (second.brush.path.jitter_along, second.brush.path.jitter_across, second.brush.shape.count, second.brush.diameter);
            assert_eq!(scatter, (brush.brush.path.jitter_along, brush.brush.path.jitter_across, brush.brush.shape.count, brush.resolved_diameter(compiled.brush.diameter)));
            assert_eq!((second.strength, second.brush.tip), (brush.strength, brush.brush.tip));
        }
    }
}

#[test]
fn an_unsaved_change_never_makes_two_brushes_one() {
    let mask = |picture: &str| own_brush(DefaultBrushPreset::Paintbrush, json!({"settings": {"second_mode": 1.0, "second_strength": 0.0}, "second_tip": image_tip(&[picture])}));
    let converted = |picture: &str, changed: &[(&str, f32)]| converted(&unsaved(mask(picture), changed)).unwrap().recipe;
    assert_eq!(converted("sweep", &[]), converted("tufts", &[]));
    let [sweep, tufts] = ["sweep", "tufts"].map(|picture| converted(picture, &[("second_strength", 0.7)]));
    let image = |recipe: &Recipe| recipe.second.as_ref().unwrap().part.tip.images[0].image.clone();
    assert_eq!([&sweep, &tufts].map(image), ["sweep", "tufts"].map(|name| built_in_picture_name(&format!("builtin:brush-tip/dry-ink-{name}-v1")).unwrap()));
}

fn stamps(brush: &BrushSnapshot) -> Vec<layer_render::Dab> {
    let mut brush = brush.clone();
    brush.mappings = brush.mappings.iter().filter(|rule| !matches!(rule.sensor, BrushSensor::Random | BrushSensor::StrokeRandom)).cloned().collect();
    let point = |x: f32, pressure| StrokePoint { position: Point { x, y: 40.0 }, pressure, tilt: [0.3, 0.1], twist: 0.0, elapsed_micros: x as u32 * 200 };
    let target = SourceTarget::Paint(PaintHandle::from_index(1));
    let stroke = Stroke::new(StrokeId(1), target, StrokeTool::Brush, brush, vec![point(40.0, 0.35), point(700.0, 0.8)]).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

#[test]
fn a_landing_follows_its_fade_length_as_the_beta_painted_it() {
    let sumi = |saved: Value| own_brush(DefaultBrushPreset::Sumi, json!({"settings": saved}));
    let mut painted = vec![stamps(&beta(&sumi(json!({}))).unwrap())];
    for length in [0.0, 1.0, 2.0, 7.0, 30.0] {
        let before = stamps(&beta(&sumi(json!({"fade_steps": length}))).unwrap());
        for (when, mut tools) in [("saved", sumi(json!({"fade_steps": length}))), ("unsaved", unsaved(sumi(json!({})), &[("fade_steps", length)]))] {
            tools.wake(OWN);
            assert!(stamps(&tools.brush(OWN).unwrap()) == before, "{length} {when}");
        }
        assert!(!painted.contains(&before), "{length}");
        painted.push(before);
    }
}

fn reopened(brush: &BrushSnapshot, base: DefaultBrushPreset) -> Result<BrushSnapshot, String> {
    let text = write(&from_snapshot(brush, ID, "Own", recipe_tool(tool(base as u32)), &picture_name).recipe);
    match layer_core::recipe::read(text.as_bytes()) {
        Reading::Recipe(recipe) => compile(&recipe, &picture_asset).map(|compiled| compiled.brush).map_err(|why| format!("{why:?}")),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn the_strongest_texture_opens_again_from_a_brush_file() {
    let mut strong = 0;
    for base in DefaultBrushPreset::ALL {
        let brush = settled(base as u32, defaults(base));
        if brush.grain.is_none() || brush.maximum_grain_depth() == 1.0 { continue; }
        let brush = crate::tool_settings::edit_value(&brush, "grain_depth", 2.0).unwrap();
        assert_eq!(reopened(&brush, base).unwrap().grain.unwrap().depth, 2.0, "{base:?}");
        strong += 1;
    }
    assert!(strong > 5, "{strong}");
}

#[test]
fn a_landing_of_any_length_opens_again_and_stamps_the_same() {
    let lands = |base: &DefaultBrushPreset| defaults(*base).mappings.iter().any(|rule| rule.when().iter().any(|when| when.sensor == BrushSensor::FadeSteps));
    let inks: Vec<_> = DefaultBrushPreset::ALL.into_iter().filter(lands).collect();
    let mut wrong = Vec::new();
    for base in &inks {
        let of_the_beta = settled(*base as u32, defaults(*base));
        let of_a_recipe = reopened(&of_the_beta, *base).unwrap();
        for (kept, brush) in [("beta", &of_the_beta), ("recipe", &of_a_recipe)] {
            for length in 1..=40 {
                let mut brush = brush.clone();
                assert!(crate::tool_settings::set_fade_steps(&mut brush, length as f32));
                match reopened(&brush, *base) {
                    Ok(now) if stamps(&now) == stamps(&brush) => {}
                    Ok(_) => wrong.push(format!("{base:?} {kept} {length} stamps differently")),
                    Err(why) => wrong.push(format!("{base:?} {kept} {length} {}", why.chars().take(200).collect::<String>())),
                }
            }
        }
    }
    assert!(inks.len() >= 3, "{inks:?}");
    assert!(wrong.is_empty(), "{inks:?} {wrong:#?}");
}

#[test]
fn a_size_above_the_limit_of_an_old_import_stays_the_size_it_painted() {
    let imported = json!({"settings": {"curve_evaluator": 1.0, "input_filter": 1.0, "max_size": 256.0, "size": 100.0}, "options": {"spacing_caps_size": true}});
    let mut tools = unsaved(own_brush(DefaultBrushPreset::Paintbrush, imported), &[("size", 1000.0), ("flow", 0.7)]);
    let painted = beta(&tools).unwrap().resolved_diameter();
    assert_eq!(painted, 256.0);
    let mut stored = serde_json::to_value(&tools).unwrap();
    stored["overrides"][OWN.to_string()]["flow"] = json!(0.7);
    adopt_recipes(&mut stored, [OWN]);
    assert_eq!(stored["overrides"][OWN.to_string()], json!({"flow": 0.7, "size": 256.0}));
    tools.wake(OWN);
    assert_eq!(tools.overrides[&OWN], BTreeMap::from([("flow".to_owned(), 0.7), ("size".to_owned(), painted)]));
    assert_eq!(tools.brush(OWN).unwrap().resolved_diameter(), painted);
}

#[test]
fn a_second_color_that_came_with_the_built_in_brush_stays_when_the_brush_takes_its_own() {
    let base = DefaultBrushPreset::DoubleLoadedAcrylicFlat;
    let mut tools = unsaved(own_brush(base, json!({})), &[("secondary_color_source", 1.0)]);
    let second = |brush: BrushSnapshot| brush.color_dynamics.secondary_color_rgba_linear;
    let painted = second(beta(&tools).unwrap());
    assert_eq!(painted, second(defaults(base)));
    tools.wake(OWN);
    assert_eq!(second(tools.brush(OWN).unwrap()), painted);
}

#[test]
fn a_brush_with_a_recipe_stays_when_its_base_is_unknown() {
    let l = Localizer::new(UiLanguage::English);
    let mut tools = own_brush(DefaultBrushPreset::GrainySumi, json!({}));
    let recipe = write(&converted(&tools).unwrap().recipe);
    tools.brushes.insert(OWN, OwnBrush { recipe: Some(serde_json::from_value(json!(recipe)).unwrap()), ..tools.brushes[&OWN].clone() });
    let backup = |tools: &ToolMemory| tools.capture_brush_pack(&crate::BrushExportTarget::LibraryBackup, &l).unwrap();
    let pictures: Vec<_> = backup(&tools).pictures().into_keys().collect();
    assert!(pictures.len() > 1);
    for version in [1, 2] {
        let mut stored = serde_json::to_value(&tools).unwrap();
        stored["brushes"][OWN.to_string()]["base"] = json!(60000);
        stored["brushes"][OWN.to_string()]["recipe"] = json!(recipe.replacen("\"version\":1", &format!("\"version\":{version}"), 1));
        stored["overrides"][OWN.to_string()] = json!({"size": 31.0});
        let mut read: ToolMemory = serde_json::from_value(stored.clone()).unwrap();
        read.drop_unreadable();
        assert_eq!(serde_json::to_value(&read).unwrap()["brushes"], stored["brushes"], "{version}");
        assert_eq!((read.tool_of(OWN), read.brush(OWN).unwrap().diameter), (Some(tool(DefaultBrushPreset::GrainySumi as u32)), 31.0), "{version}");
        let pack = backup(&read);
        assert!(pack.brushes.len() == 1 && pack.pictures().into_keys().eq(pictures.iter().cloned()), "{version}");
        pack.manifest().unwrap();
        let mut restored = ToolMemory::default();
        crate::brush_pack::apply_restore_backup(&mut restored, &pack, crate::brush_pack::RestoreBackupMode::Replace, &l).unwrap();
        assert_eq!((restored.brushes.len(), restored.brushes[&OWN].recipe.is_some()), (1, true), "{version}");
        assert!(read.delete(OWN).is_some() && read.deleted.contains_key(&OWN), "{version}");
    }
    let mut old: ToolMemory = serde_json::from_value(json!({"brushes": {OWN.to_string(): {"base": 60000, "name": "Own"}}})).unwrap();
    old.drop_unreadable();
    assert!(old.brushes.is_empty());
}

#[test]
fn a_brush_keeps_its_fade_without_a_length_when_an_unsaved_change_gives_it_one() {
    use DefaultBrushPreset::{AcrylicRound, Sumi};
    let apart = |a: &BrushSnapshot, b: &BrushSnapshot| {
        let (a, b) = (stamps(a), stamps(b));
        a.iter().zip(&b).map(|(a, b)| (a.radii[0] / b.radii[0] - 1.0).abs().max((a.flow - b.flow).abs())).fold(0.0, f32::max)
    };
    for (base, fade) in [(AcrylicRound, "size@fade"), (Sumi, "flow@fade")] {
        let own = own_brush(base, json!({"settings": {fade: 0.3, "fade_steps": 0.0}}));
        let still = beta(&own).unwrap();
        let mut tools = unsaved(own, &[("fade_steps", 5.0)]);
        let fading = beta(&tools).unwrap();
        assert!(apart(&still, &fading) > 0.1, "{base:?}");
        tools.wake(OWN);
        assert!(apart(&tools.brush(OWN).unwrap(), &fading) < 1e-4, "{base:?}");
        tools.overrides.clear();
        assert!(apart(&tools.brush(OWN).unwrap(), &still) < 0.05, "{base:?}");
    }
}

fn line(brush: &BrushSnapshot) -> Vec<(f32, f32)> {
    let length = 60.0 * brush.reference_diameter().max(8.0);
    let point = |i: u32| StrokePoint { position: Point { x: i as f32, y: 0.0 }, pressure: 0.7, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 4000 };
    let stroke = Stroke::new(StrokeId(1), SourceTarget::Paint(PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), (0..length as u32).map(point).collect::<Vec<_>>()).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs.into_iter().map(|dab| (dab.center.x, dab.radii[0])).collect()
}

#[test]
fn a_brush_that_draws_a_line_keeps_its_fade_as_a_distance() {
    use DefaultBrushPreset::{Charcoal, CloneStamp, GPen, Pencil};
    let l = Localizer::shared(UiLanguage::English);
    let faded = |brush: &BrushSnapshot| {
        let line = line(brush);
        let full = line.iter().map(|(_, radius)| *radius).fold(0.0, f32::max);
        [line[0].1 / full, line.iter().find(|(_, radius)| *radius > full * 0.99).unwrap().0]
    };
    for (base, size) in [(GPen, 3.0), (GPen, 18.0), (Pencil, 14.0), (Charcoal, 60.0), (CloneStamp, 160.0)] {
        let fade = [("size@fade", 0.5), ("fade_steps", 40.0)];
        let plain = json!({"size": size, "taper": 0.0});
        let mut settings = plain.clone();
        settings.as_object_mut().unwrap().extend(fade.map(|(id, value)| (id.to_owned(), json!(value))));
        for (way, mut tools) in [("saved", own_brush(base, json!({"settings": settings}))), ("unsaved", unsaved(own_brush(base, json!({"settings": plain})), &fade))] {
            let title = format!("{base:?} {size} {way}");
            let before = beta(&tools).unwrap();
            assert_eq!(converted(&tools).unwrap().left_out, [""; 0], "{title}");
            tools.wake(OWN);
            tools.overrides.insert(base as u32, settings.as_object().unwrap().iter().map(|(id, value)| (id.clone(), value.as_f64().unwrap() as f32)).collect());
            let copies = [OWN, base as u32].map(|id| tools.duplicate(id, &l).unwrap());
            if way == "unsaved" {
                assert!(line(&tools.brush(OWN).unwrap()) == line(&before), "{title}");
                tools.update_default(OWN, &l).unwrap();
            }
            assert!(tools.overrides.get(&OWN).is_none_or(BTreeMap::is_empty), "{title}");
            let after = tools.brush(OWN).unwrap();
            let ([from, end], [start, close]) = (faded(&before), faded(&after));
            assert!((start - from).abs() < 0.02 && (close / end - 1.0).abs() < 0.1, "{title}: {from} until {end}, then {start} until {close}");
            assert_eq!((value(&after, "size@distance"), value(&after, "size@fade")), (Some(0.5), Some(0.0)), "{title}");
            assert!(copies.iter().all(|&id| line(&tools.brush(id).unwrap()) == line(&after)), "{title}");
        }
    }
}

#[test]
fn unsaved_changes_paint_the_same_on_the_recipe() {
    let own = |id: &&str| !id.starts_with("second_") && !NEWER_THAN_RECIPES.contains(id);
    let [saved_ids, unsaved_ids]: [Vec<_>; 2] = [crate::tool_settings::every_saved_id().into_iter().filter(own).collect(), crate::tool_settings::every_id().filter(own).filter(|id| !words::is_style(id)).collect()];
    let mixing = [
        "pull", "pull@pressure", "pull@speed", "over_paint", "dilution", "paint", "charge", "charge_depletion", "blur", "wetness_jitter", "attack", "persistence", "color_mixing",
    ];
    let fading = ["fade_steps", "size@fade", "flow@fade", "opacity@fade", "pull@fade", "angle@fade", "size", "size@pressure"];
    let wrong = on_every_base(|base| {
        let mut random = base as u64;
        let mut pick = |count: usize| {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (random >> 33) as usize % count
        };
        let mut wrong = Vec::new();
        for round in 0..120 {
            let [saved_ids, unsaved_ids] = if round >= 80 { [&fading[..]; 2] } else if round % 2 == 0 { [&saved_ids[..], &unsaved_ids] } else { [&mixing[..]; 2] };
            let mut settings = |ids: &[&'static str]| -> Vec<_> { (0..3).map(|_| (ids[pick(ids.len())], [0.0, 1.0, 0.3, 2.0, 5.0][pick(5)])).collect() };
            let (saved, changed) = (settings(saved_ids), settings(unsaved_ids));
            let own: serde_json::Map<_, _> = saved.iter().map(|(id, value)| ((*id).into(), json!(value))).collect();
            let mut tools = unsaved(own_brush(base, json!({"settings": own})), &changed);
            let Ok(before) = beta(&tools) else { continue };
            let title = format!("{base:?} {saved:?} then {changed:?}");
            let old = converted(&tools).unwrap_or_else(|why| panic!("{title}: {why}"));
            if old.left_out.iter().any(|what| beyond(what)) { continue; }
            tools.wake(OWN);
            let what = difference("", &painted(base, &tools.brush(OWN).unwrap()), &painted(base, &before));
            wrong.extend(what.map(|what| format!("{title} with {:?}: {what}", old.woken)));
        }
        wrong
    });
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

fn at_full_pressure(brush: &BrushSnapshot) -> [[f32; 3]; 2] {
    let pressed = |part: &mut BrushSnapshot| {
        part.mappings = part.mappings.iter().filter(|rule| (rule.sensor, rule.combine) == (BrushSensor::Pressure, BrushCombine::Multiply) && matches!(rule.target, BrushTarget::Diameter | BrushTarget::Flow | BrushTarget::Opacity)).cloned().collect();
        (part.shape.size_jitter, part.shape.rotation_jitter, part.grain) = (0.0, 0.0, None);
    };
    let mut brush = brush.clone();
    pressed(&mut brush);
    if let Some(second) = &mut brush.second_brush { pressed(&mut second.brush); }
    let kind = |part: &BrushSnapshot| (!part.tip.is_mask(), part.opacity);
    let parts = [kind(&brush), brush.second_brush.as_ref().map_or((true, 1.0), |second| kind(&second.brush))];
    let point = |x: f32| StrokePoint { position: Point { x, y: 40.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: x as u32 * 200 };
    let stroke = Stroke::new(StrokeId(1), SourceTarget::Paint(PaintHandle::from_index(1)), StrokeTool::Brush, brush, vec![point(40.0), point(2000.0), point(4000.0)]).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    [false, true].map(|second| dabs.iter().filter(|dab| dab.is_second_tip() == second).map(|dab| {
        let ([wide, high], [cos, sin], (round, opacity)) = (dab.radii, dab.rotation, parts[usize::from(second)]);
        [2.0 * wide.max(high), if round { 2.0 * (wide * cos).hypot(high * sin) } else { 0.0 }, dab.flow * dab.color_rgba_linear[3] * opacity]
    }).fold([0.0_f32; 3], |most, dab: [f32; 3]| std::array::from_fn(|at| most[at].max(dab[at]))))
}

#[test]
fn a_brush_paints_in_a_style_as_it_is_saved_and_as_large_and_strong_as_before() {
    let l = Localizer::shared(UiLanguage::English);
    let wrong = on_every_base(|base| {
        let mut tools = own_brush(base, json!({}));
        tools.wake(OWN);
        if crate::BrushType::of(&tools.brush(OWN).unwrap()).is_none() { return Vec::new(); }
        let mut wrong = Vec::new();
        for (style, changes) in [(true, vec![]), (true, vec![("second_mode", 1.0)]), (false, vec![]), (true, vec![("size", 60.0), ("roundness", 0.4), ("size@pressure", 0.4), ("size@speed", 0.5), ("grain_fill_gaps", 0.6), ("tip_image_2", 3.0)])] {
            for (id, value) in changes { let _refused = tools.set_override(OWN, id, value, &l); }
            tools.set_brush_type(OWN, crate::BrushType::Stamp).unwrap();
            let before = at_full_pressure(&tools.brush(OWN).unwrap());
            tools.set_style(OWN, Some(style)).unwrap();
            let live = tools.brush(OWN).unwrap();
            let after = at_full_pressure(&live);
            if before.iter().flatten().zip(after.iter().flatten()).any(|(before, after)| (after - before).abs() > 0.01 * before) { wrong.push(format!("{base:?} {style} {before:?} at full pressure, then {after:?}")); }
            let left_out = from_snapshot(&live, ID, "Own", recipe_tool(tool(base as u32)), &picture_name).left_out;
            if tools.has_changes(OWN) { tools.update_default(OWN, &l).unwrap(); }
            let saved = tools.brush(OWN).unwrap();
            assert!(recipe::is_procreate(&live) == style, "{base:?} {style}");
            let [now, then] = [&live, &saved].map(stamps);
            let apart = |(a, b): (&layer_render::Dab, &layer_render::Dab)| (a.radii[0] / b.radii[0] - 1.0).abs().max((a.flow - b.flow).abs()).max((a.center.x - b.center.x).abs()) > 1e-3;
            let same = now.len() == then.len() && !now.iter().zip(&then).any(apart);
            let found = [(style && !left_out.is_empty()).then(|| format!("{left_out:?}")), difference("", &painted(base, &live), &painted(base, &saved)), (!same).then(|| "other stamps".into())];
            wrong.extend(found.into_iter().flatten().map(|what| format!("{base:?} {style} {what}")));
        }
        wrong
    });
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

#[test]
fn every_other_saved_field_makes_the_same_brush_as_a_recipe() {
    use DefaultBrushPreset::{BristleDab, Charcoal, Eraser, GPen, Paintbrush, Scumble, Smudge, WatercolorWash};
    let [a, b, c] = ["a", "b", "c"].map(|digit| digit.repeat(64));
    let own_pictures = json!({
        "tip": {"kind": "images", "assets": [tip_asset_id(&a), tip_asset_id(&b)], "order": "random"},
        "texture": {"kind": "image", "asset": paper_asset_id(&c)},
    });
    let options = layer_core::BrushOptions {
        run_out: 0.4, screen_size: true, bleed: [0.2, 0.3], spacing_caps_size: true, taper_clock: Some(layer_core::TaperClock::Timed), ..Default::default()
    };
    let curve = json!([[0.0, 0.1], [0.5, 0.3], [1.0, 0.9]]);
    let channels: BTreeMap<_, _> = ["pressure", "size@pressure", "flow@pressure", "bleed@pressure", "grain_depth@pressure"].map(|key| (key, &curve)).into();
    let mut cases = vec![
        (Paintbrush, own_pictures),
        (Eraser, json!({"texture": {"kind": "image", "asset": paper_asset_id("burlap")}})),
        (Scumble, json!({"texture": {"kind": "off"}})),
        (Charcoal, json!({"texture": {"kind": "document_paper"}})),
        (Paintbrush, json!({
            "settings": {"secondary_color_source": 1.0, "stamp_secondary_jitter": 0.4},
            "colors": {"secondary_color": {"space": "DisplayP3", "rgba": [0.9, 0.2, 0.1, 1.0]}},
        })),
        (GPen, json!({"curves": {"pressure": [[0.0, 0.0], [0.4, 0.75], [1.0, 1.0]]}})),
        (GPen, json!({"curves": {"size@pressure": [[0.0, 0.2], [1.0, 1.0]]}, "settings": {"size@pressure": 0.8, "flow@tilt": 0.5}})),
        (Paintbrush, json!({"settings": {"curve_evaluator": 1.0, "size": 60.0, "flow@pressure": 0.6}, "options": options, "curves": channels})),
    ];
    for base in [Paintbrush, BristleDab, GPen, Charcoal, WatercolorWash, Smudge, Scumble] {
        cases.extend(crate::BrushType::ALL.map(|kind| (base, json!({"brush_type": kind, "settings": {"size": 44.0, "spacing": 0.2}}))));
    }
    for (base, saved) in cases {
        let title = format!("{base:?} {saved}");
        let tools = own_brush(base, saved);
        let before = beta(&tools).unwrap();
        let old = converted(&tools).unwrap_or_else(|why| panic!("{title}: {why}"));
        assert_eq!(difference("", &painted(base, &compile(&old.recipe, &picture_asset).unwrap().brush), &painted(base, &before)), None, "{title}");
        assert_eq!(tools.brushes[&OWN].tip.is_some(), old.recipe.main.tip.images.iter().any(|image| [&a, &b].contains(&&image.image)), "{title}");
        assert_eq!(old.recipe.main.texture.is_some(), before.grain.is_some(), "{title}");
        let compiled = compile(&old.recipe, &picture_asset).unwrap().brush;
        assert_eq!((&compiled.tip, compiled.grain.as_ref().map(|grain| &grain.texture)), (&before.tip, before.grain.as_ref().map(|grain| &grain.texture)), "{title}");
    }
}

#[test]
fn the_beta_library_paints_as_it_did() {
    let file = |name: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-host/tests/compat/1.2.0-beta").join(name)).unwrap();
    let l = Localizer::shared(UiLanguage::English);
    let raw_library = file("library.json");
    let opened = crate::EditingState::restore(&raw_library, &l);
    let saved_reopened = crate::EditingState::restore(&serde_json::to_string(&opened).unwrap(), &l);
    let mut adopted_json: Value = serde_json::from_str(&raw_library).unwrap();
    let own_ids: Vec<u32> = opened.tools.brushes.keys().copied().collect();
    adopt_recipes(&mut adopted_json["tools"], own_ids);
    let adopted_reopened = crate::EditingState::restore(&adopted_json.to_string(), &l);

    let brushes: BTreeMap<u32, BTreeMap<String, BTreeMap<String, Value>>> = serde_json::from_str(&file("painted.json")).unwrap();
    assert_eq!(brushes.len(), opened.tools.brushes.len() + 2);
    let mut other = Vec::new();
    for (stage, library) in [("opened", &opened.tools), ("saved_reopened", &saved_reopened.tools), ("adopted_reopened", &adopted_reopened.tools)] {
        for (&id, looks) in &brushes {
            let base = library.base(id).unwrap();
            for (look, changes) in looks {
                let mut tools = library.clone();
                if look == "saved" { tools.clear_brush_overrides(id); }
                let mut then = serde_json::from_str::<Value>(frozen_line(base, false).unwrap().0).unwrap()["brush"].take();
                if !library.brushes.contains_key(&id) {
                    let today = layer_core::default_brush(base).shape;
                    then["shape"]["follow_tilt"] = today.follow_tilt.into();
                    then["shape"]["follow_twist"] = today.follow_twist.into();
                }
                for (place, value) in changes {
                    let (parent, member) = place.rsplit_once('/').unwrap();
                    match then.pointer_mut(parent).unwrap() {
                        Value::Array(items) => items[member.parse::<usize>().unwrap()] = value.clone(),
                        Value::Object(members) if value.is_null() => { members.remove(member); }
                        parent => parent[member] = value.clone(),
                    }
                }
                let then = serde_json::from_value::<BetaBrush>(then).unwrap().into_snapshot();
                let now = tools.brush(id).unwrap();
                let name = library.brushes.get(&id).map_or("a built-in brush", |own| &own.name);
                other.extend(difference("", &painted(base, &now), &painted(base, &then)).map(|what| format!("{stage} {name} {look}: {what}")));
            }
        }
    }
    assert!(other.is_empty(), "{other:#?}");
}

#[test]
fn a_rule_keeps_its_condition_through_unsaved_and_saved_changes() {
    const TURN: &str = "angle@stroke_random";
    let old = own_brush(DefaultBrushPreset::BandedInk, json!({}));
    let mut copied = ToolMemory::default();
    let copy = copied.duplicate(DefaultBrushPreset::BandedInk as u32, &Localizer::shared(UiLanguage::English)).unwrap();
    for (mut tools, id) in [(old, OWN), (copied, copy)] {
        let saved = |tools: &ToolMemory| tools.look(id).unwrap().saved.read("").unwrap().main.rules;
        let before = saved(&tools);
        let turn = before.iter().position(|rule| rule.target == "angle" && !rule.when.is_empty()).unwrap();
        tools.overrides.insert(id, BTreeMap::from([(TURN.into(), 0.5)]));
        assert_eq!(tools.brushes[&id].converted(id, &BrushFields { settings: tools.overrides[&id].clone(), ..Default::default() }).unwrap().woken, BrushFields::default());
        tools.update_default(id, &Localizer::shared(UiLanguage::English)).unwrap();
        let mut after = saved(&tools);
        assert_ne!(after[turn].effect, before[turn].effect);
        after[turn].effect = before[turn].effect.clone();
        assert_eq!(after, before, "only the amount of the rule changed");
        assert_eq!(value(&tools.brush(id).unwrap(), TURN), Some(0.5));
    }
}

#[test]
fn a_brush_that_never_runs_dry_reads_back_from_its_file() {
    for preset in [DefaultBrushPreset::Sumi, DefaultBrushPreset::DryScript, DefaultBrushPreset::FadingWash] {
        let mut tools = ToolMemory::default();
        tools.overrides.entry(preset as u32).or_default().insert("falloff_distance".into(), 0.0);
        let brush = tools.brush(preset as u32).unwrap();
        let recipe = from_snapshot(&brush, ID, "Wet", recipe::Tool::Brush, &picture_name).recipe;
        assert_eq!(recipe::read(write(&recipe).as_bytes()), Reading::Recipe(Box::new(recipe.clone())), "{preset:?}");
        let back = compile(&recipe, &picture_asset).unwrap().brush;
        let ranges = |brush: &BrushSnapshot| [Some(&brush.mappings), brush.second_brush.as_ref().map(|second| &second.brush.mappings)].map(|rules| {
            let mut ranges: Vec<_> = rules.into_iter().flat_map(|rules| rules.iter()).filter(|rule| rule.sensor == BrushSensor::StrokeDiameters).map(|rule| format!("{:?} {} {}", rule.target, rule.input_min, rule.input_max)).collect();
            ranges.sort();
            ranges
        });
        assert_eq!((ranges(&back), value(&back, "falloff_distance")), (ranges(&brush), Some(0.0)), "{preset:?}");
    }
}

#[test]
fn a_slider_step_keeps_the_prepared_motion_kernels() {
    let imported = BrushSnapshot {
        curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
        options: Some(Arc::new(layer_core::BrushOptions { motion: [0.5, 0.25, 0.0], ..Default::default() })),
        ..defaults(DefaultBrushPreset::Paintbrush)
    };
    let recipe = from_snapshot(&imported, ID, "Imported", recipe::Tool::Brush, &picture_name).recipe;
    let mut tools = ToolMemory::default();
    tools.brushes.insert(OWN, OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, "Imported".into(), (&recipe).try_into().unwrap()));
    let kernels = |tools: &ToolMemory| tools.brush(OWN).unwrap().motion_kernels.0.unwrap();
    let before = kernels(&tools);
    tools.overrides.entry(OWN).or_default().insert("opacity".into(), 0.4);
    assert!(Arc::ptr_eq(&before, &kernels(&tools)));
}

#[test]
fn colored_tips_and_strips_keep_choices_in_saved_state_color_panel_and_double_loaded_compat() {
    use crate::brush_pack::{BrushExportTarget, ManifestError, PackManifest};
    use crate::{ColorState, EditingState, SavedBrushTexture, SavedBrushTip, TipTarget};
    use layer_core::PictureColor;

    let loc = Localizer::shared(UiLanguage::English);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let dlaf = DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32;
    let tip_hash = "11".repeat(32);
    let strip_hash = "22".repeat(32);
    let tip_asset = tip_asset_id(&tip_hash);
    let strip_asset = paper_asset_id(&strip_hash);

    let saved = json!({
        "tools": {
            "tips": {
                pb.to_string(): {"kind": "image", "asset": tip_asset, "color": "bogus"},
            },
            "second_tips": {
                pb.to_string(): {"kind": "image", "asset": tip_asset, "color": "second_color"},
            },
            "textures": {
                pb.to_string(): {"kind": "image", "asset": strip_asset, "color": "not-a-color"},
            },
        }
    });
    let restored = EditingState::restore(&saved.to_string(), &loc);
    assert_eq!(restored.tools.tips.get(&pb), Some(&SavedBrushTip::image(tip_asset.clone())));
    assert_eq!(restored.tools.second_tips.get(&pb), Some(&SavedBrushTip::image(tip_asset.clone())));
    assert_eq!(restored.tools.textures.get(&pb), Some(&SavedBrushTexture::image(strip_asset.clone())));

    let builtin_colored = json!({
        "tools": {
            "tips": {pb.to_string(): {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET, "color": "picture"}},
            "textures": {pb.to_string(): {"kind": "image", "asset": paper_asset_id("canvas"), "color": "second_color"}},
        }
    });
    let builtin_restored = EditingState::restore(&builtin_colored.to_string(), &loc);
    assert_eq!(builtin_restored.tools.tips.get(&pb), Some(&SavedBrushTip::image(layer_core::LEAF_TIP_ASSET.into())));
    assert_eq!(builtin_restored.tools.textures.get(&pb), Some(&SavedBrushTexture::image(paper_asset_id("canvas"))));

    let mut tools = ToolMemory::default();
    let colored_tip = SavedBrushTip::Image { asset: tip_asset.clone(), color: Some(PictureColor::SecondColor), slot_id: Some("ink".into()) };
    assert!(tools.set_tip(pb, TipTarget::Second, colored_tip.clone()).is_err());
    tools.set_tip(pb, TipTarget::Primary, colored_tip).unwrap();
    let mut tip_brush = tools.brush(pb).unwrap();
    assert!(tip_brush.active_two_ink() && tip_brush.uses_second_color());
    let mut colors = ColorState::default();
    let expected_secondary = RgbColor::new(RgbSpace::Srgb, [0.2, 0.8, 0.4, 1.0]).unwrap();
    colors.background = expected_secondary;
    colors.load_paint(&mut tip_brush, RgbSpace::Srgb).unwrap();
    assert_eq!(tip_brush.color_dynamics.secondary_color_rgba_linear, expected_secondary.linear_in(RgbSpace::Srgb).unwrap());

    let tip_backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    let tip_manifest: Value = serde_json::from_slice(&tip_backup.manifest().unwrap()).unwrap();
    assert_eq!(tip_manifest["version"], json!(7));

    let future_manifest = serde_json::to_vec(&json!({
        "format": "capy.brushes", "version": 8, "kind": "pack", "sets": [],
    })).unwrap();
    assert_eq!(PackManifest::read(&future_manifest).err(), Some(ManifestError::UnsupportedVersion));

    let mut strip_tools = ToolMemory::default();
    strip_tools.set_texture(pb, TipTarget::Primary, SavedBrushTexture::Image { asset: strip_asset.clone(), color: Some(PictureColor::SecondColor) }).unwrap();
    strip_tools.set_override(pb, "grain_placement", f32::from(layer_core::GrainPlacement::FollowsStroke as u8), &loc).unwrap();
    let mut strip_brush = strip_tools.brush(pb).unwrap();
    assert_eq!(strip_brush.active_ribbon_color(), Some(PictureColor::SecondColor));
    assert!(strip_brush.active_two_ink() && strip_brush.uses_second_color());
    colors.load_paint(&mut strip_brush, RgbSpace::Srgb).unwrap();
    assert_eq!(strip_brush.color_dynamics.secondary_color_rgba_linear, expected_secondary.linear_in(RgbSpace::Srgb).unwrap());

    let own = strip_tools.duplicate(pb, &loc).unwrap();
    assert_eq!(strip_tools.brush(own).unwrap().active_ribbon_color(), Some(PictureColor::SecondColor));
    strip_tools.set_texture(own, TipTarget::Primary, SavedBrushTexture::Image { asset: strip_asset, color: Some(PictureColor::Picture) }).unwrap();
    strip_tools.update_default(own, &loc).unwrap();
    let copy = strip_tools.duplicate(own, &loc).unwrap();
    assert_eq!(strip_tools.brush(copy).unwrap().active_ribbon_color(), Some(PictureColor::Picture));
    let own_pack = strip_tools.capture_brush_pack(&BrushExportTarget::Brush { id: own }, &loc).unwrap();
    let own_manifest: Value = serde_json::from_slice(&own_pack.manifest().unwrap()).unwrap();
    assert_eq!(own_manifest["version"], json!(7));

    let mut dlaf_tools = ToolMemory::default();
    let dlaf_default = dlaf_tools.brush(dlaf).unwrap();
    assert!(dlaf_default.mixes_stamp_paint() && dlaf_default.active_second_color().is_some());
    dlaf_tools.set_override(dlaf, "second_strength", 0.0, &loc).unwrap();
    dlaf_tools.set_tip(dlaf, TipTarget::Primary, SavedBrushTip::Image { asset: tip_asset, color: Some(PictureColor::Picture), slot_id: None }).unwrap();
    let dlaf_zero = dlaf_tools.brush(dlaf).unwrap();
    assert!(dlaf_zero.mixes_stamp_paint());
    assert_eq!(dlaf_zero.second_color.as_ref().map(|s| s.strength), Some(0.0));
    assert!(!dlaf_zero.active_tip_colors() && !dlaf_zero.active_two_ink());
}

#[test]
fn choosing_own_colored_texture_restores_color_and_leaves_unchanged_brush_intact() {
    use crate::SavedBrushTexture;
    use layer_core::{DefaultBrushPreset, GrainPlacement, PictureColor, paper::paper_asset_id};

    let loc = Localizer::shared(UiLanguage::English);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let strip_asset = paper_asset_id("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    let other_asset = paper_asset_id("canvas");

    let mut tools = ToolMemory::default();
    let own = tools.duplicate(pb, &loc).unwrap();
    tools.set_texture(own, TipTarget::Primary, SavedBrushTexture::Image {
        asset: strip_asset.clone(),
        color: Some(PictureColor::Picture),
    }).unwrap();
    tools.set_override(own, "grain_placement", f32::from(GrainPlacement::FollowsStroke as u8), &loc).unwrap();
    tools.update_default(own, &loc).unwrap();

    let gen_before = tools.brushes[&own].generation;
    assert_eq!(tools.textures.get(&own), None);
    assert_eq!(tools.brush(own).unwrap().active_ribbon_color(), Some(PictureColor::Picture));

    let edits = tools.choose_texture(own, TipTarget::Primary, SavedBrushTexture::image(strip_asset.clone()), &loc).unwrap();
    assert!(edits.is_empty());
    assert_eq!(tools.brushes[&own].generation, gen_before);
    assert_eq!(tools.textures.get(&own), None);
    assert_eq!(tools.brush(own).unwrap().active_ribbon_color(), Some(PictureColor::Picture));

    tools.choose_texture(own, TipTarget::Primary, SavedBrushTexture::image(other_asset.clone()), &loc).unwrap();
    assert_eq!(tools.textures.get(&own), Some(&SavedBrushTexture::image(other_asset)));
    assert_eq!(tools.brush(own).unwrap().active_ribbon_color(), None);

    tools.choose_texture(own, TipTarget::Primary, SavedBrushTexture::image(strip_asset), &loc).unwrap();
    assert_eq!(tools.textures.get(&own), None);
    assert_eq!(tools.brush(own).unwrap().active_ribbon_color(), Some(PictureColor::Picture));
}
