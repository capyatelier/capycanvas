use super::*;
use read::{COLOR_ENDS, RULE_ENDS};
use serde_json::json;
use table::{
    CURVE_POINTS, CURVES, Fact, IMAGE_RULES, JOIN_STRENGTH, Kind, MainOnly, NAME_LENGTH, Need, PART_RULES, PRESSURE_CURVE_POINTS, Rules, SIZE_OFFSET, SIZE_RATIO,
    SOURCE_IMAGES, Setting, TIP_COLOR_STRENGTH, WEIGHT,
};

fn text() -> Json { json!({"type": "string"}) }
fn any_number() -> Json { json!({"type": "number"}) }
fn defined(name: &str) -> Json { json!({"$ref": format!("#/$defs/{name}")}) }
fn main_only(reason: MainOnly) -> Json { defined(&format!("main_only_{reason:?}").to_lowercase()) }
fn words<'a>(ids: impl IntoIterator<Item = &'a str>) -> Json { json!({"enum": ids.into_iter().collect::<Vec<_>>()}) }
fn list(least: usize, most: usize, items: Json) -> Json { json!({"type": "array", "minItems": least, "maxItems": most, "items": items}) }
fn pair(items: Json) -> Json { list(2, 2, items) }
fn from_to([least, most]: [f64; 2]) -> Json { json!({"type": "number", "minimum": least, "maximum": most}) }

fn each<const N: usize>(ends: [[f64; 2]; N]) -> Json {
    json!({"type": "array", "minItems": N, "maxItems": N, "prefixItems": ends.map(from_to).to_vec()})
}

fn object(properties: impl IntoIterator<Item = (&'static str, Json)>, required: &[&str]) -> Json {
    let properties: Map<_, _> = properties.into_iter().map(|(id, schema)| (id.to_owned(), schema)).collect();
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn with(mut schema: Json, more: Json) -> Json {
    schema.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    schema
}

fn value(setting: &Setting) -> Json {
    let span = json!({"type": if setting.whole { "integer" } else { "number" }, "minimum": setting.min, "maximum": setting.max});
    let form = match setting.kind() {
        Kind::Switch => json!({"type": "boolean"}),
        Kind::Choice => words(setting.words().iter().map(|word| word.id)),
        Kind::Point => each(table::POINT_ENDS),
        Kind::Number => span,
    };
    with(form, json!({"description": setting.means}))
}

fn row(setting: &Setting, on_main: bool) -> (&'static str, Json) {
    (setting.id, setting.main_only.filter(|_| !on_main).map_or_else(|| value(setting), main_only))
}

fn spans(engine: Engine) -> Json { defined(if engine.draws_a_line() { "when_drawn" } else { "when" }) }

fn response(engine: Engine, with_random: bool) -> [(&'static str, Json); 4] {
    let inputs = Input::ALL.iter().filter(|input| input.works_on(engine) && (with_random || !input.is_random()));
    let point = pair(from_to(Response::FULL));
    [("by", words(inputs.map(|input| input.id()))), ("in", pair(any_number())), ("curve", list(2, CURVE_POINTS, point)), ("straight", json!({"const": true}))]
}

fn rule(engine: Engine, on_main: bool, of_image: bool) -> Json {
    let may = |s: &Setting| (s.rules == Rules::PerPrint || s.rules == Rules::PerStamp && !of_image) && (on_main || s.main_only.is_none() || s.id == "size");
    let targets = table::settings().filter_map(|s| s.on(engine)).filter(may).map(|s| s.id);
    let straight = json!({"dependentRequired": {"straight": ["curve"]}});
    let scale = (engine != Engine::Procreate).then(|| ("scale", with(object(response(engine, false), &["by"]), straight.clone())));
    let members = [
        ("id", defined("id")), ("target", words(targets)), ("how", words(How::ALL.iter().map(|how| how.id()))), ("value", from_to(RULE_ENDS)),
        ("out", pair(from_to(RULE_ENDS))), ("when", spans(engine)),
    ];
    let driven: Map<_, _> = ["by", "in", "out", "curve", "straight"].map(|id| (id.to_owned(), json!(false))).into_iter().collect();
    with(object(members.into_iter().chain(response(engine, true)).chain(scale), &["id", "target", "how"]), json!({
        "if": {"required": ["value"]},
        "then": {"properties": driven, "if": {"required": ["scale"]}, "then": {"properties": {"how": {"const": "replace"}}}},
        "else": with(json!({"required": ["by", "out"]}), straight),
    }))
}

fn named_image() -> [(&'static str, Json); 2] { [("id", defined("id")), ("image", defined("sha256"))] }

fn tip(engine: Engine, on_main: bool) -> Json {
    let shape = ("shape", words(engine.shapes().iter().map(|shape| shape.id())));
    let second_color = engine.has_second_color().then(|| ("second_color", if on_main {
        object([("image", defined("sha256")), row(&TIP_COLOR_STRENGTH, true)], &["image"])
    } else {
        main_only(MainOnly::Color)
    }));
    if !engine.shapes().contains(&Shape::Images) { return object([shape].into_iter().chain(second_color), &["shape"]); }
    let color = (engine == Engine::Stamp).then(|| (
        "color",
        if on_main { words(PictureColor::ALL.iter().map(|c| c.id())) } else { main_only(MainOnly::Color) },
    ));
    let own = (engine != Engine::Procreate).then(|| [
        ("when", spans(engine)), ("weight", from_to(WEIGHT)),
        ("rules", list(1, IMAGE_RULES, rule(engine, on_main, true))),
    ]);
    let image = object(named_image().into_iter().chain(color).chain(own.into_iter().flatten()), &["id", "image"]);
    let images = [("order", words(TipOrder::ALL.iter().map(|order| order.id()))), ("images", list(1, engine.tip_images(), image))];
    with(object([shape].into_iter().chain(images).chain(second_color), &["shape"]), json!({
        "if": {"properties": {"shape": {"const": "images"}}}, "then": {"required": ["images"]}, "else": {"not": {"required": ["images"]}},
    }))
}

fn part(engine: Engine, on_main: bool) -> Json {
    let sizes = [&SIZE_RATIO, &SIZE_OFFSET].map(|setting| row(setting, true)).into_iter().filter(|_| !on_main);
    let settings = table::settings().filter_map(|s| s.on(engine)).map(|s| row(&s, on_main)).chain(sizes);
    let mut members = vec![
        ("id", defined("id")), ("engine", json!({"const": engine.id()})), ("settings", object(settings, &[])), ("tip", tip(engine, on_main)),
        ("rules", list(0, PART_RULES, rule(engine, on_main, false))),
    ];
    if engine.textured() {
        let tex = if engine == Engine::Stamp {
            if on_main { "stamp_texture" } else { "second_stamp_texture" }
        } else {
            "texture"
        };
        members.push(("texture", defined(tex)));
    }
    if engine == Engine::Procreate {
        let curve = |curve: &table::PressureCurve| (curve.id, curve.main_only.filter(|_| !on_main).map_or_else(|| defined("spline"), main_only));
        let curves = with(object(CURVES.iter().map(curve), &[]), json!({"minProperties": 1}));
        members.push(("procreate", object(table::procreate_settings().map(|s| row(s, on_main)).chain([("curves", curves)]), &[])));
    }
    if on_main { return object(members, &["id", "engine", "settings", "tip"]); }
    members.extend([("combine", words(Join::ALL.iter().map(|join| join.id()))), row(&JOIN_STRENGTH, true)]);
    object(members, &["id", "engine", "combine", "settings", "tip"])
}

fn brush(on_main: bool) -> Json {
    let engines: Vec<_> = Engine::ALL.iter().copied().filter(|engine| on_main || engine.has_second_brush()).collect();
    let ways: Vec<_> = engines.iter().map(|engine| json!({
        "if": {"properties": {"engine": {"const": engine.id()}}, "required": ["engine"]}, "then": part(*engine, on_main),
    })).collect();
    json!({"type": "object", "required": ["engine"], "properties": {"engine": words(engines.iter().map(|engine| engine.id()))}, "allOf": ways})
}

#[derive(Clone, Copy)]
struct Place(usize);

impl Place {
    fn part(self, schema: Json) -> Json {
        let mut parts = vec![json!({}); self.0];
        parts.push(schema);
        json!({"properties": {"parts": {"prefixItems": parts}}})
    }

    fn tip(self, schema: Json) -> Json { self.part(json!({"properties": {"tip": schema}})) }

    fn on(self, engines: impl IntoIterator<Item = Engine>) -> Json {
        self.part(json!({"properties": {"engine": words(engines.into_iter().map(Engine::id))}}))
    }

    fn setting(self, id: &str, schema: Json, there: bool) -> Json {
        let required = if there { vec![id] } else { Vec::new() };
        self.part(json!({"properties": {"settings": {"required": required, "properties": {id: schema}}}}))
    }

    fn ruled(self, id: &str) -> Vec<Json> {
        let aimed = json!({"required": ["rules"], "properties": {"rules": {"contains": {"properties": {"target": {"const": id}}}}}});
        let rules = table::settings().find(|s| s.id == id).map_or(Rules::No, |s| s.rules);
        let mut ways = Vec::new();
        if rules != Rules::No { ways.push(self.part(aimed.clone())); }
        if rules == Rules::PerPrint { ways.push(self.tip(json!({"required": ["images"], "properties": {"images": {"contains": aimed}}}))); }
        ways
    }

    fn used(self, ids: &[&str]) -> Vec<Json> {
        ids.iter().flat_map(|id| {
            let moved = self.setting(id, json!({"not": {"const": plain(table::default_of(id).unwrap())}}), true);
            std::iter::once(moved).chain(self.ruled(id))
        }).collect()
    }

    fn word(self, id: &str, chosen: &[&str], but: bool) -> Json {
        let is_default = matches!(table::default_of(id), Some(Value::Word(word)) if chosen.contains(&word));
        let listed = words(chosen.iter().copied());
        self.setting(id, if but { json!({"not": listed}) } else { listed }, is_default == but)
    }

    fn holds(self, fact: &Fact) -> Json {
        match *fact {
            Fact::Is(id, chosen) => self.word(id, chosen, false),
            Fact::Not(id, chosen) => self.word(id, chosen, true),
            Fact::On(ids) => json!({"anyOf": self.used(ids)}),
            Fact::Off(ids) => json!({"not": {"anyOf": self.used(ids)}}),
            Fact::Mixes(true) => {
                json!({"anyOf": self.used(&table::MIXING).into_iter().chain([self.holds(&Fact::TipSecondColor)]).collect::<Vec<_>>()})
            }
            Fact::Mixes(false) => json!({"not": self.holds(&Fact::Mixes(true))}),
            Fact::Texture => self.part(json!({"required": ["texture"]})),
            Fact::SecondColor => json!({"required": ["colors"], "properties": {"colors": {"required": ["second"]}}}),
            Fact::TipSecondColor => self.tip(json!({"required": ["second_color"]})),
            Fact::PlainTip => self.tip(json!({"not": {"required": ["images"], "properties": {"images": {"contains": {"required": ["color"]}}}}})),
            Fact::Tip(shapes) => self.tip(json!({"properties": {"shape": words(shapes.iter().map(|shape| shape.id()))}})),
            Fact::Images(least) => self.tip(json!({"required": ["images"], "properties": {"images": {"minItems": least}}})),
            Fact::RandomOrder => self.tip(json!({"required": ["order"], "properties": {"order": {"const": "random"}}})),
            Fact::Tool(tools) => json!({"properties": {"tool": words(tools.iter().map(|tool| tool.id()))}}),
            Fact::NotTool(tools) => json!({"properties": {"tool": {"not": words(tools.iter().map(|tool| tool.id()))}}}),
            Fact::OnEngine(mask) => self.on(engines(mask)),
            Fact::Above(_) | Fact::RuleBy(..) | Fact::PictureSecondColor => unreachable!("{fact:?} makes a note, not a mistake"),
        }
    }

    fn clause(self, title: &str, mask: table::Engines, there: &Json, need: &Need) -> Json {
        let ways = need.ways().iter().map(|way| json!({"allOf": way.iter().map(|fact| self.holds(fact)).collect::<Vec<_>>()})).collect::<Vec<_>>();
        let second = if self.0 == 0 { "" } else { "On the second brush: " };
        json!({
            "title": format!("{second}{title} needs {}", needs::said(need, mask)),
            "if": {"allOf": [{"properties": {"parts": {"minItems": self.0 + 1}}}, self.on(engines(mask)), there]},
            "then": {"anyOf": ways},
        })
    }

    fn clauses(self) -> Vec<Json> {
        let mut out = Vec::new();
        let look = |out: &mut Vec<Json>, title: String, mask, there: Json, needs: &[Need]| {
            out.extend(needs.iter().filter(|need| !need.asleep()).map(|need| self.clause(&title, mask, &there, need)));
        };
        let here = |setting: &Setting| self.0 == 0 || setting.main_only.is_none();
        for setting in table::settings().filter(|s| here(s)) {
            if setting.version > 1 {
                out.push(json!({
                    "title": format!("`{}` needs version {}", setting.id, setting.version),
                    "if": {"allOf": [{"properties": {"parts": {"minItems": self.0 + 1}}}, self.on(engines(setting.engines)), {"anyOf": self.used(&[setting.id])}]},
                    "then": {"properties": {"version": {"minimum": setting.version}}},
                }));
            }
            for own in variants(setting, self.0 == 0) {
                let (mask, id) = (own.engines, setting.id);
                look(&mut out, format!("`{id}`"), mask, json!({"anyOf": self.used(&[id])}), own.needs);
                look(&mut out, format!("A rule on `{id}`"), mask, json!({"anyOf": self.ruled(id)}), own.rule_needs);
                for (word, needs) in own.word_needs { look(&mut out, format!("`{id}` `{word}`"), mask, self.setting(id, json!({"const": word}), true), needs); }
            }
        }
        let all = Engine::ALL.iter().filter(|engine| self.0 == 0 || engine.has_second_brush()).fold(0, |mask, engine| mask | engine.bit());
        let ours = all & !Engine::Procreate.bit();
        let weighted = self.tip(json!({"required": ["images"], "properties": {"images": {"contains": {"required": ["weight"]}}}}));
        let mut others = vec![
            ("A texture".to_owned(), ours, self.holds(&Fact::Texture), table::TEXTURE_NEEDS),
            ("`order`".to_owned(), all, self.tip(json!({"required": ["order"]})), table::ORDER_NEEDS),
            ("`weight`".to_owned(), all, weighted, table::WEIGHT_NEEDS),
        ];
        if self.0 == 0 {
            let colored_tip = self.tip(json!({"required": ["images"], "properties": {"images": {"contains": {"required": ["color"]}}}}));
            let colored_texture = self.part(json!({"required": ["texture"], "properties": {"texture": {"required": ["images"], "properties": {"images": {"contains": {"required": ["color"]}}}}}}));
            out.push(json!({
                "title": "`color` on a tip image needs version 2",
                "if": {"allOf": [{"properties": {"parts": {"minItems": 1}}}, self.on([Engine::Stamp]), colored_tip]},
                "then": {"properties": {"version": {"minimum": 2}}},
            }));
            out.push(json!({
                "title": "`color` on a texture image needs version 2",
                "if": {"allOf": [{"properties": {"parts": {"minItems": 1}}}, self.on([Engine::Stamp]), colored_texture.clone()]},
                "then": {"properties": {"version": {"minimum": 2}}},
            }));
            others.push(("`color` on a texture image".into(), Engine::Stamp.bit(), colored_texture, table::TEXTURE_COLOR_NEEDS));
            others.push(("`second_color` on the tip".into(), all, self.holds(&Fact::TipSecondColor), table::TIP_SECOND_COLOR_NEEDS));
            others.push(("A second color in `colors`".into(), all, self.holds(&Fact::SecondColor), table::SECOND_COLOR_NEEDS));
            others.push(("`engine` `retouch`".into(), Engine::Retouch.bit(), json!({}), table::RETOUCH_NEEDS));
            others.push(("`tool` `clone`, `heal` or `spot_heal`".into(), all, self.holds(&Fact::Tool(table::RETOUCH_TOOLS)), table::RETOUCH_TOOL_NEEDS));
        }
        if self.0 == 1 {
            for join in Join::ALL.iter().copied().filter(|join| join.version() > 1) {
                out.push(json!({
                    "title": format!("`combine` `{}` needs version {}", join.id(), join.version()),
                    "if": {"allOf": [
                        {"properties": {"parts": {"minItems": 2}}},
                        self.part(json!({"required": ["combine"], "properties": {"combine": {"const": join.id()}}})),
                    ]},
                    "then": {"properties": {"version": {"minimum": join.version()}}},
                }));
            }
        }
        for (title, mask, there, needs) in others { look(&mut out, title, mask, there, needs); }
        out
    }
}

fn engines(mask: table::Engines) -> impl Iterator<Item = Engine> { Engine::ALL.iter().copied().filter(move |engine| mask & engine.bit() != 0) }

fn variants(setting: &Setting, on_main: bool) -> Vec<Setting> {
    let mut found: Vec<Setting> = Vec::new();
    for engine in engines(setting.engines).filter(|engine| on_main || engine.has_second_brush()) {
        let mut own = setting.on(engine).unwrap();
        own.engines = engine.bit();
        match found.iter_mut().find(|other| (other.needs, other.rule_needs, other.word_needs) == (own.needs, own.rule_needs, own.word_needs)) {
            Some(other) => other.engines |= own.engines,
            None => found.push(own),
        }
    }
    found
}

fn plain(value: Value) -> Json {
    match value {
        Value::Number(v) => json!(v),
        Value::Switch(on) => json!(on),
        Value::Word(word) => json!(word),
        Value::Point(point) => json!(point),
    }
}

fn schema() -> Json {
    let (main, second) = (Place(0), Place(1));
    let unpaired = Engine::ALL.iter().copied().filter(|engine| !engine.has_second_brush());
    let mut rules = vec![json!({
        "title": "A second brush needs `engine` `stamp` or `procreate`", "if": main.on(unpaired), "then": {"properties": {"parts": {"maxItems": 1}}},
    })];
    rules.extend(Engine::ALL.iter().filter(|engine| engine.has_second_brush()).map(|engine| json!({
        "title": format!("The second brush of a `{0}` brush is a `{0}` brush too", engine.id()), "if": main.on([*engine]), "then": second.on([*engine]),
    })));
    rules.push(json!({
        "title": "An imported Procreate brush needs `source`", "if": main.on([Engine::Procreate]),
        "then": {"required": ["source"], "properties": {"source": {"properties": {"app": {"const": "procreate"}}}}},
    }));
    rules.extend(main.clauses().into_iter().chain(second.clauses()));

    let original = || [
        ("values", json!({"type": "object"})), ("images", list(0, SOURCE_IMAGES, object([("id", text()), ("image", defined("sha256"))], &["id", "image"]))),
        ("missing", list(0, SOURCE_IMAGES, text())),
    ];
    let source = [("app", text()), ("importer", text()), ("second", object(original(), &["values"]))].into_iter().chain(original());
    let color = object([("space", words(ColorSpace::ALL.iter().map(|space| space.id()))), ("rgba", each(COLOR_ENDS))], &["space", "rgba"]);
    let recipe = object([
        ("format", json!({"const": "capy.brush"})), ("version", json!({"enum": (1..=KNOWN_VERSION).collect::<Vec<_>>()})),
        ("id", json!({"type": "string", "pattern": "^[0-9a-f]{32}$"})), ("name", json!({"type": "string", "minLength": 1, "maxLength": NAME_LENGTH})),
        ("tool", words(Tool::ALL.iter().map(|tool| tool.id()))),
        ("parts", json!({"type": "array", "minItems": 1, "maxItems": 2, "prefixItems": [brush(true), brush(false)]})),
        ("colors", object([("second", color)], &[])), ("controls", json!({"type": "array", "items": text()})),
        ("info", json!({"type": "object"})), ("extra", json!({"type": "object"})), ("source", object(source, &["app", "importer", "values"])),
    ], &["format", "version", "id", "name", "tool", "parts"]);

    let span = |engine: Engine| {
        let inputs = Input::ALL.iter().filter(|input| !input.is_random() && input.works_on(engine));
        with(object(inputs.map(|input| (input.id(), pair(json!({"type": ["number", "null"]})))), &[]), json!({"minProperties": 1}))
    };
    let papers = std::iter::once("document").chain(crate::paper::built_in_papers().iter().filter(|paper| paper.texture.is_some()).map(|paper| paper.id.as_ref()));
    let paper_item = || object([("id", defined("id")), ("paper", words(papers.clone()))], &["id", "paper"]);
    let textures = json!({"oneOf": [object(named_image(), &["id", "image"]), paper_item()]});
    let stamp_textures = json!({"oneOf": [
        object(named_image().into_iter().chain([("color", words(PictureColor::ALL.iter().map(|c| c.id())))]), &["id", "image"]),
        paper_item(),
    ]});
    let second_stamp_textures = json!({"oneOf": [
        object(named_image().into_iter().chain([("color", main_only(MainOnly::Color))]), &["id", "image"]),
        paper_item(),
    ]});
    let mut definitions: Map<_, _> = [
        ("id", json!({"type": "string", "pattern": "^[a-z0-9_-]{1,64}$"})), ("sha256", json!({"type": "string", "pattern": "^[0-9a-f]{64}$"})),
        ("when", span(Engine::Stamp)), ("when_drawn", span(Engine::Ink)),
        ("spline", list(2, PRESSURE_CURVE_POINTS, pair(from_to(Response::FULL)))),
        ("texture", object([("images", list(1, 1, textures))], &["images"])),
        ("stamp_texture", object([("images", list(1, 1, stamp_textures))], &["images"])),
        ("second_stamp_texture", object([("images", list(1, 1, second_stamp_textures))], &["images"])),
    ].map(|(name, schema)| (name.to_owned(), schema)).into_iter().collect();
    definitions.extend(MainOnly::ALL.map(|reason| {
        (format!("main_only_{reason:?}").to_lowercase(), json!({"not": {}, "title": format!("is set on the main brush only: {}", reason.why())}))
    }));
    with(recipe, json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema", "title": format!("Capy brush recipe, version {KNOWN_VERSION}"), "allOf": rules, "$defs": definitions,
    }))
}

#[test]
fn the_published_schema_is_that_of_the_table() { keep_up_to_date("docs/reference/brush-recipe.schema.json", &format!("{}\n", schema())); }
