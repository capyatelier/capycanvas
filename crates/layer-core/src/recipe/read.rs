use super::compile::in_32_bits;
use super::forgive::Piece;
use super::needs;
use super::table::{
    self, CURVE_POINTS, CURVES, IMAGE_RULES, JOIN_STRENGTH, Kind, MainOnly, NAME_LENGTH, PART_RULES, POINT_ENDS, PRESSURE_CURVE_POINTS,
    PROCREATE_RECIPE_BYTES, RECIPE_BYTES, Rules, SIZE_OFFSET, SIZE_RATIO, SOURCE_IMAGES, Setting, TIP_COLOR_STRENGTH, Value, WEIGHT,
};
use super::{
    Color, ColorSpace, Curve, Effect, Engine, How, Input, Join, Mistake, Original, Part, Picture, PictureColor, Recipe, Response, Rule, Second,
    Settings, Shape, Source, Texture, Tip, TipColor, TipImage, TipOrder, Tool, When,
};
use crate::{MAX_RULE_VALUE, valid_natural_knots};
use crate::package::json::parse_json;
use serde_json::{Map, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

pub const KNOWN_VERSION: u64 = 2;
const FORMAT: &str = "capy.brush";
const WIDTH_TOLERANCE: f64 = 1e-9;
const ANY: [f64; 2] = [f64::MIN, f64::MAX];
pub(super) const RULE_ENDS: [f64; 2] = [-(MAX_RULE_VALUE as f64), MAX_RULE_VALUE as f64];
pub(super) const COLOR_ENDS: [[f64; 2]; 4] = [[f32::MIN as f64, f32::MAX as f64], [f32::MIN as f64, f32::MAX as f64], [f32::MIN as f64, f32::MAX as f64], [0.0, 1.0]];

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Recipe(Box<Recipe>),
    NeedsNewer { name: Option<String>, images: BTreeSet<String> },
    Mistakes(Vec<Mistake>),
}

pub fn read(bytes: &[u8]) -> Reading {
    match parse_json(bytes, PROCREATE_RECIPE_BYTES) {
        Ok(json) => read_json(&json, bytes.len()),
        Err(error) => refused("$", error.to_string()),
    }
}

pub(super) fn refused(place: &str, why: impl Into<String>) -> Reading { Reading::Mistakes(vec![Mistake::new(place, why)]) }

pub(super) fn read_json(json: &Json, length: usize) -> Reading {
    if json["format"] != FORMAT { return refused("$.format", "is not a Capy brush"); }
    let imported = json["parts"].as_array().into_iter().flatten().any(|part| part["engine"] == Engine::Procreate.id());
    if length > RECIPE_BYTES && !imported { return refused("$", format!("is larger than {} MiB", RECIPE_BYTES >> 20)); }
    let version = match json["version"].as_f64() {
        Some(version) if version >= 1.0 && version.fract() == 0.0 => {
            if version > KNOWN_VERSION as f64 {
                return Reading::NeedsNewer { name: json["name"].as_str().map(str::to_owned), images: image_names(json) };
            }
            version as u8
        }
        _ => return refused("$.version", "is not a version"),
    };
    let mut reader = Reader { version, ..Reader::default() };
    match reader.recipe(json) {
        Some(recipe) if reader.mistakes.is_empty() => {
            reader.mistakes = needs::mistakes(&recipe);
            reader.beyond_the_words(&recipe);
            if reader.mistakes.is_empty() { Reading::Recipe(Box::new(recipe.canonical())) } else { Reading::Mistakes(reader.mistakes) }
        }
        _ => Reading::Mistakes(reader.mistakes),
    }
}

pub fn image_names(json: &Json) -> BTreeSet<String> {
    fn collect<'a>(json: &'a Json, path: &mut Vec<&'a str>, found: &mut BTreeSet<String>) {
        match json {
            Json::Object(members) => for (key, value) in members {
                path.push(key);
                let unchecked = matches!(path[..], ["info" | "controls" | "extra"] | ["source", "values"] | ["source", "second", "values"]);
                match value.as_str().filter(|_| key == "image") {
                    Some(name) => { found.insert(name.to_owned()); }
                    None if !unchecked => collect(value, path, found),
                    None => {}
                }
                path.pop();
            },
            Json::Array(items) => for item in items { collect(item, path, found); },
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    collect(json, &mut Vec::new(), &mut found);
    found
}

pub(super) fn is_id(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}
fn is_hex(text: &str, length: usize) -> bool { text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
fn is_brush_id(text: &str) -> bool { is_hex(text, 32) }
fn is_checksum(text: &str) -> bool { is_hex(text, 64) }

type Members<'a> = &'a Map<String, Json>;

#[derive(Default)]
struct Reader {
    version: u8,
    mistakes: Vec<Mistake>,
}

impl Reader {
    fn miss<T>(&mut self, place: &str, why: impl Into<String>) -> Option<T> {
        self.mistakes.push(Mistake::new(place, why));
        None
    }

    fn miss_piece(&mut self, place: &str, why: String, piece: Piece) { self.mistakes.push(Mistake::new(place, why).of(piece)); }

    fn object<'a>(&mut self, json: &'a Json, place: &str, known: &[&str], needed: &[&str]) -> Option<Members<'a>> {
        let Some(members) = json.as_object() else { return self.miss(place, "is not an object") };
        for key in members.keys().filter(|key| !known.contains(&key.as_str())) { self.miss_piece(place, format!("has unknown `{key}`"), Piece::Member(key.clone())); }
        for key in needed.iter().filter(|key| !members.contains_key(**key)) { self.miss_piece(place, format!("misses `{key}`"), Piece::Member((*key).into())); }
        Some(members)
    }

    fn list<'a>(&mut self, json: &'a Json, place: &str, least: usize, most: usize) -> &'a [Json] {
        let Some(items) = json.as_array() else { self.miss::<()>(place, "is not a list"); return &[] };
        if !(least..=most).contains(&items.len()) { self.miss::<()>(place, format!("has {} items, not {least} to {most}", items.len())); }
        items
    }

    fn text(&mut self, json: &Json, place: &str) -> Option<String> {
        json.as_str().map(str::to_owned).or_else(|| self.miss(place, "is not text"))
    }

    fn name(&mut self, json: &Json, place: &str, form: fn(&str) -> bool) -> Option<String> {
        let text = self.text(json, place)?;
        if form(&text) { Some(text) } else { self.miss(place, format!("`{text}` has the wrong form")) }
    }

    fn word<T>(&mut self, json: &Json, place: &str, known: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        json.as_str().and_then(known).or_else(|| self.miss(place, format!("{json} is not one of the words here")))
    }

    fn within(&mut self, json: &Json, place: &str, [least, most]: [f64; 2]) -> Option<f64> {
        let Some(v) = json.as_f64() else { return self.miss(place, "is not a number") };
        if (least..=most).contains(&v) { Some(v + 0.0) } else { self.miss(place, format!("{json} is not from {least} to {most}")) }
    }

    fn numbers<const N: usize>(&mut self, json: &Json, place: &str, spans: [[f64; 2]; N]) -> Option<[f64; N]> {
        let items = self.list(json, place, N, N);
        let read: Vec<_> = items.iter().zip(spans).enumerate().filter_map(|(i, (v, span))| self.within(v, &format!("{place}[{i}]"), span)).collect();
        read.try_into().ok()
    }

    fn amount(&mut self, members: Members, place: &str, setting: &Setting) -> Option<f64> {
        let Value::Number(default) = setting.default else { return None };
        members.get(setting.id).map_or(Some(default), |v| self.within(v, &format!("{place}.{}", setting.id), [setting.min, setting.max]))
    }

    fn recipe(&mut self, json: &Json) -> Option<Recipe> {
        let known = ["format", "version", "id", "name", "tool", "parts", "colors", "controls", "info", "extra", "source"];
        let r = self.object(json, "$", &known, &["id", "name", "tool", "parts"])?;
        let id = r.get("id").and_then(|v| self.name(v, "$.id", is_brush_id));
        let name = r.get("name").and_then(|v| self.name(v, "$.name", |name| (1..=NAME_LENGTH).contains(&name.chars().count())));
        let tool = r.get("tool").and_then(|v| self.word(v, "$.tool", Tool::from_id));
        let parts = r.get("parts").map_or(&[][..], |v| self.list(v, "$.parts", 1, 2));
        let main = parts.first().and_then(|v| self.part(v, true));
        let engine = main.as_ref().map(|part| part.engine);
        let second = parts.get(1).and_then(|v| self.second(v, engine));
        let second_color = r.get("colors").and_then(|v| self.colors(v));
        let controls = r.get("controls").map(|v| self.texts(v, "$.controls", usize::MAX)).unwrap_or_default();
        let [info, extra] = ["info", "extra"].map(|key| r.get(key).and_then(|v| self.anything(v, &format!("$.{key}"))).unwrap_or_default());
        let source = r.get("source").and_then(|v| self.source(v));
        if engine == Some(Engine::Procreate) && r.get("source").is_none_or(|v| v["app"] != "procreate") {
            self.miss::<()>("$.source", "with `app` `procreate` belongs to an imported Procreate brush");
        }
        Some(Recipe { id: id?, name: name?, tool: tool?, main: main?, second, second_color, controls, info, extra, source })
    }

    fn anything(&mut self, json: &Json, place: &str) -> Option<Map<String, Json>> {
        json.as_object().cloned().or_else(|| self.miss(place, "is not an object"))
    }

    fn texts(&mut self, json: &Json, place: &str, most: usize) -> Vec<String> {
        self.list(json, place, 0, most).iter().enumerate().filter_map(|(i, v)| self.text(v, &format!("{place}[{i}]"))).collect()
    }

    fn colors(&mut self, json: &Json) -> Option<Color> {
        let second = self.object(json, "$.colors", &["second"], &[])?.get("second")?;
        let color = self.object(second, "$.colors.second", &["space", "rgba"], &["space", "rgba"])?;
        let space = color.get("space").and_then(|v| self.word(v, "$.colors.second.space", ColorSpace::from_id));
        let rgba = color.get("rgba").and_then(|v| self.numbers(v, "$.colors.second.rgba", COLOR_ENDS));
        Some(Color { space: space?, rgba: rgba? })
    }

    fn source(&mut self, json: &Json) -> Option<Source> {
        let known = ["app", "importer", "values", "images", "missing", "second"];
        let source = self.object(json, "$.source", &known, &["app", "importer", "values"])?;
        let [app, importer] = ["app", "importer"].map(|key| source.get(key).and_then(|v| self.text(v, &format!("$.source.{key}"))));
        let original = self.original(source, "$.source");
        let second = source.get("second").and_then(|v| {
            let second = self.object(v, "$.source.second", &["values", "images", "missing"], &["values"])?;
            self.original(second, "$.source.second")
        });
        Some(Source { app: app?, importer: importer?, original: original?, second })
    }

    fn original(&mut self, source: Members, place: &str) -> Option<Original> {
        let values = source.get("values").and_then(|v| self.anything(v, &format!("{place}.values")));
        let mut images = Vec::new();
        if let Some(json) = source.get("images") {
            let place = format!("{place}.images");
            for (i, item) in self.list(json, &place, 0, SOURCE_IMAGES).iter().enumerate() {
                let place = format!("{place}[{i}]");
                let Some(image) = self.object(item, &place, &["id", "image"], &["id", "image"]) else { continue };
                let id = image.get("id").and_then(|v| self.text(v, &format!("{place}.id")));
                images.extend(id.zip(self.image(image, &place)).map(|(id, name)| [id, name]));
            }
        }
        let missing = source.get("missing").map(|v| self.texts(v, &format!("{place}.missing"), SOURCE_IMAGES)).unwrap_or_default();
        Some(Original { values: values?, images, missing })
    }

    fn named_image(&mut self, image: Members, place: &str) -> Option<[String; 2]> {
        let id = self.id(image, place);
        Some([id?, self.image(image, place)?])
    }

    fn image(&mut self, members: Members, place: &str) -> Option<String> {
        members.get("image").and_then(|v| self.name(v, &format!("{place}.image"), is_checksum))
    }

    fn id(&mut self, members: Members, place: &str) -> Option<String> {
        members.get("id").and_then(|v| self.name(v, &format!("{place}.id"), is_id))
    }

    fn second(&mut self, json: &Json, main: Option<Engine>) -> Option<Second> {
        if main.is_some_and(|engine| !engine.has_second_brush()) { self.miss::<()>("$.parts", "a second brush needs `engine` `stamp` or `procreate`"); }
        let part = self.part(json, false)?;
        if main.is_some_and(|engine| engine != part.engine) { self.miss::<()>("$.parts[1].engine", "is not that of the main brush"); }
        let (members, settings) = (json.as_object()?, json["settings"].as_object()?);
        let version = self.version;
        let combine = members.get("combine").and_then(|v| {
            self.word(v, "$.parts[1].combine", |id| Join::from_id(id).filter(|join| join.version() <= version))
        });
        let strength = self.amount(members, "$.parts[1]", &JOIN_STRENGTH);
        let [ratio, offset] = [&SIZE_RATIO, &SIZE_OFFSET].map(|setting| self.amount(settings, "$.parts[1].settings", setting));
        Some(Second { part, combine: combine?, strength: strength?, size_ratio: ratio?, size_offset_px: offset? })
    }

    fn part(&mut self, json: &Json, on_main: bool) -> Option<Part> {
        let place = if on_main { "$.parts[0]" } else { "$.parts[1]" };
        if !json.is_object() { return self.miss(place, "is not an object"); }
        let Some(engine) = json.get("engine") else { return self.miss(place, "misses `engine`") };
        let may = |id: &str| Engine::from_id(id).filter(|engine| on_main || engine.has_second_brush());
        let engine = self.word(engine, &format!("{place}.engine"), may)?;
        let (mut known, mut needed) = (vec!["id", "engine", "settings", "tip", "rules"], vec!["id", "settings", "tip"]);
        if engine.textured() { known.push("texture"); }
        if engine == Engine::Procreate { known.push("procreate"); }
        if !on_main { known.extend(["combine", "strength"]); needed.push("combine"); }
        let part = self.object(json, place, &known, &needed)?;
        let id = self.id(part, place);
        let settings = part.get("settings").and_then(|v| {
            let rows: Vec<_> = table::settings().filter_map(|s| s.on(engine)).filter(|s| s.version <= self.version).collect();
            self.settings(v, &format!("{place}.settings"), &rows, if on_main { &[] } else { &[SIZE_RATIO.id, SIZE_OFFSET.id] }, on_main)
        });
        let (mut procreate, mut curves) = Default::default();
        if let Some(json) = part.get("procreate").filter(|_| engine == Engine::Procreate) {
            let place = format!("{place}.procreate");
            let rows: Vec<_> = table::procreate_settings().copied().collect();
            procreate = self.settings(json, &place, &rows, &["curves"], on_main).unwrap_or_default();
            curves = json.get("curves").map(|v| self.curves(v, &format!("{place}.curves"), on_main)).unwrap_or_default();
        }
        let tip = part.get("tip").and_then(|v| self.tip(v, &format!("{place}.tip"), engine, on_main));
        let texture = part.get("texture").filter(|_| engine.textured()).and_then(|v| self.texture(v, &format!("{place}.texture"), engine, on_main));
        let rules = part.get("rules").map(|v| self.rules(v, &format!("{place}.rules"), engine, on_main, false)).unwrap_or_default();
        Some(Part { id: id?, engine, settings: settings?, procreate, curves, tip: tip?, texture, rules })
    }

    fn settings(&mut self, json: &Json, place: &str, rows: &[Setting], others: &[&str], on_main: bool) -> Option<Settings> {
        let known: Vec<_> = rows.iter().map(|s| s.id).chain(others.iter().copied()).collect();
        let members = self.object(json, place, &known, &[])?;
        let mut settings = Settings::new();
        for (setting, value) in rows.iter().filter_map(|s| Some((s, members.get(s.id)?))) {
            let place = format!("{place}.{}", setting.id);
            if !self.may_stand(setting.main_only, &place, on_main) { continue; }
            if let Some(value) = self.value(value, &place, setting) { settings.insert(setting.id, value); }
        }
        Some(settings)
    }

    fn may_stand(&mut self, main_only: Option<MainOnly>, place: &str, on_main: bool) -> bool {
        let refused = main_only.filter(|_| !on_main);
        if let Some(reason) = refused { self.miss::<()>(place, format!("is set on the main brush only: {}", reason.why())); }
        refused.is_none()
    }

    fn value(&mut self, json: &Json, place: &str, setting: &Setting) -> Option<Value> {
        let span = [setting.min, setting.max];
        match setting.kind() {
            Kind::Switch => json.as_bool().map(Value::Switch).or_else(|| self.miss(place, "is not `true` or `false`")),
            Kind::Point => self.numbers(json, place, POINT_ENDS).map(Value::Point),
            Kind::Choice => self.word(json, place, |text| setting.words().iter().find(|word| word.id == text)).map(|word| Value::Word(word.id)),
            Kind::Number => {
                let v = self.within(json, place, span)?;
                if setting.whole && v.fract() != 0.0 { self.miss(place, format!("{json} is not a whole number")) } else { Some(Value::Number(v)) }
            }
        }
    }

    fn curves(&mut self, json: &Json, place: &str, on_main: bool) -> BTreeMap<&'static str, Vec<[f64; 2]>> {
        let known: Vec<_> = CURVES.iter().map(|curve| curve.id).collect();
        let Some(members) = self.object(json, place, &known, &[]) else { return BTreeMap::new() };
        if members.is_empty() { self.miss::<()>(place, "is empty"); }
        let mut curves = BTreeMap::new();
        for (curve, points) in CURVES.iter().filter_map(|curve| Some((curve, members.get(curve.id)?))) {
            let place = format!("{place}.{}", curve.id);
            if self.may_stand(curve.main_only, &place, on_main) { curves.insert(curve.id, self.points(points, &place, PRESSURE_CURVE_POINTS)); }
        }
        curves
    }

    fn points(&mut self, json: &Json, place: &str, most: usize) -> Vec<[f64; 2]> {
        let items = self.list(json, place, 2, most).iter().enumerate();
        items.filter_map(|(i, v)| self.numbers(v, &format!("{place}[{i}]"), [Response::FULL; 2])).collect()
    }

    fn tip(&mut self, json: &Json, place: &str, engine: Engine, on_main: bool) -> Option<Tip> {
        let with_images = engine.shapes().contains(&Shape::Images);
        let mut known = vec!["shape"];
        if with_images { known.extend(["order", "images"]); }
        if engine.has_second_color() { known.push("second_color"); }
        let tip = self.object(json, place, &known, &["shape"])?;
        let may = |id: &str| Shape::from_id(id).filter(|shape| engine.shapes().contains(shape));
        let shape = tip.get("shape").and_then(|v| self.word(v, &format!("{place}.shape"), may));
        if with_images && shape.is_some_and(|shape| (shape == Shape::Images) != tip.contains_key("images")) {
            self.miss::<()>(place, "has `images` with the shape `images` and with no other");
        }
        let order = tip.get("order").filter(|_| with_images).and_then(|v| self.word(v, &format!("{place}.order"), TipOrder::from_id));
        let mut images = Vec::new();
        if let Some(json) = tip.get("images").filter(|_| with_images) {
            let place = format!("{place}.images");
            for (i, v) in self.list(json, &place, 1, engine.tip_images()).iter().enumerate() {
                images.extend(self.tip_image(v, &format!("{place}[{i}]"), engine, on_main));
            }
        }
        let second_color = tip.get("second_color").filter(|_| engine.has_second_color()).and_then(|v| {
            let place = format!("{place}.second_color");
            if !self.may_stand(Some(MainOnly::Color), &place, on_main) { return None; }
            let color = self.object(v, &place, &["image", "strength"], &["image"])?;
            let image = self.image(color, &place);
            let strength = self.amount(color, &place, &TIP_COLOR_STRENGTH);
            Some(TipColor { image: image?, strength: strength? })
        });
        Some(Tip { shape: shape?, order, images, second_color })
    }

    fn tip_image(&mut self, json: &Json, place: &str, engine: Engine, on_main: bool) -> Option<TipImage> {
        if engine == Engine::Procreate {
            let [id, image] = self.object(json, place, &["id", "image"], &["id", "image"]).and_then(|image| self.named_image(image, place))?;
            return Some(TipImage { id, image, color: None, when: When::new(), weight: None, rules: Vec::new() });
        }
        let allows_color = engine == Engine::Stamp && (!on_main || self.version >= 2);
        let known: &[&str] = if allows_color {
            &["id", "image", "color", "when", "weight", "rules"]
        } else {
            &["id", "image", "when", "weight", "rules"]
        };
        let members = self.object(json, place, known, &["id", "image"])?;
        let named = self.named_image(members, place);
        let color = members.get("color").filter(|_| allows_color).and_then(|v| {
            let at = format!("{place}.color");
            if !self.may_stand(Some(MainOnly::Color), &at, on_main) { return None; }
            self.word(v, &at, PictureColor::from_id)
        });
        let when = members.get("when").map(|v| self.when(v, &format!("{place}.when"), engine)).unwrap_or_default();
        let weight = members.get("weight").and_then(|v| self.within(v, &format!("{place}.weight"), WEIGHT));
        let rules = members.get("rules").map(|v| self.rules(v, &format!("{place}.rules"), engine, on_main, true)).unwrap_or_default();
        named.map(|[id, image]| TipImage { id, image, color, when, weight, rules })
    }

    fn texture(&mut self, json: &Json, place: &str, engine: Engine, on_main: bool) -> Option<Texture> {
        let images = self.object(json, place, &["images"], &["images"])?.get("images")?;
        let place = format!("{place}.images");
        let json = self.list(images, &place, 1, 1).first()?;
        let place = format!("{place}[0]");
        let of_paper = json.get("paper").is_some();
        let allows_color = !of_paper && engine == Engine::Stamp && (!on_main || self.version >= 2);
        let (known, needed): (&[&str], &[&str]) = if of_paper {
            (&["id", "paper"], &["id", "paper"])
        } else if allows_color {
            (&["id", "image", "color"], &["id", "image"])
        } else {
            (&["id", "image"], &["id", "image"])
        };
        let texture = self.object(json, &place, known, needed)?;
        let id = self.id(texture, &place);
        let color = texture.get("color").filter(|_| allows_color).and_then(|v| {
            let at = format!("{place}.color");
            if !self.may_stand(Some(MainOnly::Color), &at, on_main) { return None; }
            self.word(v, &at, PictureColor::from_id)
        });
        let picture = if of_paper {
            self.name(&texture["paper"], &format!("{place}.paper"), table::is_paper).map(Picture::Paper)
        } else {
            self.image(texture, &place).map(Picture::Image)
        };
        Some(Texture { id: id?, picture: picture?, color })
    }

    fn rules(&mut self, json: &Json, place: &str, engine: Engine, on_main: bool, of_image: bool) -> Vec<Rule> {
        let [least, most] = if of_image { [1, IMAGE_RULES] } else { [0, PART_RULES] };
        let may = |s: &Setting| {
            (s.rules == Rules::PerPrint || s.rules == Rules::PerStamp && !of_image) && (on_main || s.main_only.is_none() || s.id == "size")
        };
        let items = self.list(json, place, least, most).iter().enumerate();
        items.filter_map(|(i, v)| self.rule(v, &format!("{place}[{i}]"), engine, &may)).collect()
    }

    fn rule(&mut self, json: &Json, place: &str, engine: Engine, may: &dyn Fn(&Setting) -> bool) -> Option<Rule> {
        let fixed = json.get("value");
        let mut known = vec!["id", "target", "how", "when"];
        known.extend(if fixed.is_some() { &["value"][..] } else { &["by", "in", "out", "curve", "straight"] });
        if engine != Engine::Procreate { known.push("scale"); }
        let needed: &[&str] = if fixed.is_some() { &["id", "target", "how"] } else { &["id", "target", "how", "by", "out"] };
        let rule = self.object(json, place, &known, needed)?;
        let id = self.id(rule, place);
        let ruled = |id: &str| table::setting_on(engine, id).filter(may).map(|setting| setting.id);
        let target = rule.get("target").and_then(|v| self.word(v, &format!("{place}.target"), ruled));
        let how = rule.get("how").and_then(|v| self.word(v, &format!("{place}.how"), How::from_id));
        let effect = if let Some(value) = fixed { self.within(value, &format!("{place}.value"), RULE_ENDS).map(Effect::Value) } else {
            let response = self.response(rule, place, engine, |_| true);
            let out = rule.get("out").and_then(|v| self.numbers(v, &format!("{place}.out"), [RULE_ENDS; 2]));
            response.zip(out).map(|(response, out)| Effect::Driven(response, out))
        };
        let when = rule.get("when").map(|v| self.when(v, &format!("{place}.when"), engine)).unwrap_or_default();
        let scale = rule.get("scale").filter(|_| engine != Engine::Procreate).and_then(|v| {
            let place = format!("{place}.scale");
            let scale = self.object(v, &place, &["by", "in", "curve", "straight"], &["by"])?;
            self.response(scale, &place, engine, |input| !input.is_random())
        });
        if fixed.is_some() && rule.contains_key("scale") && how.is_some_and(|how| how != How::Replace) {
            self.miss::<()>(&format!("{place}.how"), "`value` with `scale` is only for `replace`; a scaled factor or addition is a rule with `out`");
        }
        Some(Rule { id: id?, target: target?, how: how?, effect: effect?, when, scale })
    }

    fn response(&mut self, members: Members, place: &str, engine: Engine, may: fn(Input) -> bool) -> Option<Response> {
        let input = |id: &str| Input::from_id(id).filter(|input| input.works_on(engine) && may(*input));
        let by = members.get("by").and_then(|v| self.word(v, &format!("{place}.by"), input));
        let range = members.get("in").map_or(Some(Response::FULL), |v| self.numbers(v, &format!("{place}.in"), [ANY; 2]));
        let points = members.get("curve").map(|v| self.points(v, &format!("{place}.curve"), CURVE_POINTS));
        let straight = members.get("straight");
        if straight.is_some_and(|v| *v != true) { self.miss::<()>(&format!("{place}.straight"), "is `true` or left out"); }
        if straight.is_some() && points.is_none() { self.miss::<()>(place, "has `straight` without `curve`"); }
        Some(Response { by: by?, range: range?, curve: points.map(|points| Curve { points, straight: straight.is_some() }) })
    }

    fn when(&mut self, json: &Json, place: &str, engine: Engine) -> When {
        let known: Vec<_> = Input::ALL.iter().filter(|input| !input.is_random() && input.works_on(engine)).map(|input| input.id()).collect();
        let Some(members) = self.object(json, place, &known, &[]) else { return When::new() };
        if members.is_empty() { self.miss::<()>(place, "is empty"); }
        let mut when = When::new();
        for (input, span) in members.iter().filter_map(|(key, span)| Some((Input::from_id(key)?, span))) {
            let place = format!("{place}.{}", input.id());
            let [low, high] = self.list(span, &place, 2, 2) else { continue };
            let mut end = |i: usize, json: &Json| {
                if json.is_null() { Some(None) } else { self.within(json, &format!("{place}[{i}]"), ANY).map(Some) }
            };
            if let (Some(low), Some(high)) = (end(0, low), end(1, high)) { when.insert(input, [low, high]); }
        }
        when
    }

    fn beyond_the_words(&mut self, recipe: &Recipe) {
        let parts = [Some(&recipe.main), recipe.second.as_ref().map(|second| &second.part)];
        self.twice("$.parts", parts.iter().flatten().map(|part| part.id.as_str()));
        for (p, part) in parts.into_iter().flatten().enumerate() {
            let place = format!("$.parts[{p}]");
            self.twice(&format!("{place}.tip.images"), part.tip.images.iter().map(|image| image.id.as_str()));
            self.rules_together(&part.rules, &format!("{place}.rules"), &When::new());
            for image in &part.tip.images {
                let of_image = format!("{place}.tip.images.{}", image.id);
                self.possible(&image.when, &When::new(), &format!("{of_image}.when"));
                self.rules_together(&image.rules, &format!("{of_image}.rules"), &image.when);
            }
            for (id, _) in part.curves.iter().filter(|(_, points)| !valid_natural_knots(&in_32_bits(points))) {
                self.miss::<()>(&format!("{place}.procreate.curves.{id}"), "x must rise by at least 0.000001 in 32 bits");
            }
        }
    }

    fn twice<'a>(&mut self, place: &str, ids: impl Iterator<Item = &'a str>) {
        let mut seen = BTreeSet::new();
        let twice: BTreeSet<_> = ids.filter(|id| !seen.insert(*id)).collect();
        for id in twice { self.miss_piece(place, format!("`{id}` is there twice"), Piece::Again(id.into())); }
    }

    fn possible(&mut self, when: &When, image: &When, place: &str) {
        let past_a_circle = |(input, span): &(&Input, &[Option<f64>; 2])| input.turns() && span.iter().flatten().any(|v| !on_a_circle(*v));
        for (input, _) in when.iter().filter(past_a_circle) {
            self.miss::<()>(&format!("{place}.{}", input.id()), "degrees run from 0 to 360");
        }
        if let Some(input) = never_together(when, image) {
            let why = if when.contains_key(&input) && image.contains_key(&input) { "never holds together with that of its image" } else { "never holds" };
            self.miss::<()>(&format!("{place}.{}", input.id()), why);
        }
    }

    fn rules_together(&mut self, rules: &[Rule], place: &str, image: &When) {
        self.twice(place, rules.iter().map(|rule| rule.id.as_str()));
        for (i, rule) in rules.iter().enumerate() {
            let at = format!("{place}.{}", rule.id);
            if !rule.when.is_empty() { self.possible(&rule.when, image, &format!("{at}.when")); }
            if let Effect::Driven(response, _) = &rule.effect { self.in_32_bits(response, &at); }
            if let Some(scale) = &rule.scale { self.in_32_bits(scale, &format!("{at}.scale")); }
            let replaces = |other: &Rule| rule.how == How::Replace && other.how == How::Replace && other.target == rule.target;
            for other in rules[i + 1..].iter().filter(|other| replaces(other) && never_together(&rule.when, &other.when).is_none()) {
                self.miss_piece(place, format!("`{}` and `{}` both replace `{}` at the same time", rule.id, other.id, rule.target), Piece::Again(other.id.clone()));
            }
        }
    }

    fn in_32_bits(&mut self, response: &Response, place: &str) {
        let turns = response.by.turns();
        let around = |fell: bool| if turns && fell { 360.0 } else { 0.0 };
        let ([start, end], [low, high]) = (response.range, response.range.map(|v| v as f32));
        let width = high - low + around(high < low) as f32;
        let least = response.by.least_width();
        if turns && !response.range.into_iter().all(on_a_circle) {
            self.miss::<()>(&format!("{place}.in"), "degrees run from 0 to 360");
        } else if (end - start + around(end < start)).abs() < least - WIDTH_TOLERANCE {
            self.miss::<()>(&format!("{place}.in"), format!("is less than {least} wide"));
        } else if !width.is_finite() || width == 0.0 {
            self.miss::<()>(&format!("{place}.in"), "has no width in 32 bits");
        }
        let Some(curve) = &response.curve else { return };
        let x = |i: usize| curve.points[i][0] as f32;
        let last = curve.points.len() - 1;
        if x(0) != 0.0 || x(last) != 1.0 || (0..last).any(|i| x(i + 1) <= x(i)) { self.miss::<()>(&format!("{place}.curve"), "x must rise from 0 to 1"); }
    }
}

fn on_a_circle(degrees: f64) -> bool { (0.0..=360.0).contains(&degrees) }

fn never_together(a: &When, b: &When) -> Option<Input> {
    Input::ALL.iter().copied().find(|input| {
        let spans: Vec<_> = [a, b].into_iter().filter_map(|when| when.get(input)).collect();
        !spans.is_empty() && !happens(*input, &spans)
    })
}

fn happens(input: Input, spans: &[&[Option<f64>; 2]]) -> bool {
    let [least, most] = input.reach().map(|v| v as f32);
    let mut open = vec![[least, f32::INFINITY]];
    for [low, high] in spans {
        let (low, high) = (low.map_or(f32::NEG_INFINITY, |v| v as f32), high.map_or(f32::INFINITY, |v| v as f32));
        let stretches = if input.turns() && low > high { vec![[low, 360.0], [0.0, high]] } else { vec![[low, high]] };
        open = open.iter().flat_map(|a| stretches.iter().map(|b| [a[0].max(b[0]), a[1].min(b[1])])).collect();
    }
    open.iter().any(|&[low, high]| {
        if input == Input::Stamp { low.ceil() <= high } else { low < high && (low < most || low == most && !input.turns()) }
    })
}
