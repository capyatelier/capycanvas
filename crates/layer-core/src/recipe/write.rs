use super::table::{self, JOIN_STRENGTH, SIZE_OFFSET, SIZE_RATIO, Setting, TIP_COLOR_STRENGTH, Value};
use super::{Curve, Effect, Original, Part, Picture, Recipe, Response, Rule, Second, Settings, TipImage, When};
use serde_json::{Map, Value as Json};

fn version(recipe: &Recipe) -> u8 {
    let colored = recipe.main.tip.images.iter().any(|image| image.color.is_some())
        || recipe.main.texture.as_ref().is_some_and(|texture| texture.color.is_some());
    std::iter::once(&recipe.main)
        .chain(recipe.second.as_ref().map(|second| &second.part))
        .flat_map(|part| part.settings.keys().filter_map(|id| table::setting_on(part.engine, id)))
        .map(|setting| setting.version)
        .chain(recipe.second.as_ref().map(|second| second.combine.version()))
        .chain(colored.then_some(2))
        .max()
        .unwrap_or(1)
}

pub fn write(recipe: &Recipe) -> String {
    let r = recipe.clone().canonical();
    let mut parts = vec![part(&r.main, None)];
    parts.extend(r.second.as_ref().map(|second| part(&second.part, Some(second))));
    object([
        ("format", Some(text("capy.brush"))),
        ("version", Some(version(&r).to_string())),
        ("id", Some(text(&r.id))),
        ("name", Some(text(&r.name))),
        ("tool", Some(text(r.tool.id()))),
        ("parts", Some(list(parts))),
        ("colors", r.second_color.map(|color| {
            let color = object([("space", Some(text(color.space.id()))), ("rgba", Some(numbers(&color.rgba)))]);
            object([("second", Some(color))])
        })),
        ("controls", filled(r.controls.iter().map(|id| text(id)))),
        ("info", kept(&r.info)),
        ("extra", kept(&r.extra)),
        ("source", r.source.as_ref().map(|source| {
            let second = source.second.as_ref().map(|second| object(original(second)));
            object([("app", Some(text(&source.app))), ("importer", Some(text(&source.importer)))].into_iter().chain(original(&source.original)).chain([("second", second)]))
        })),
    ])
}

type Member = (&'static str, Option<String>);

fn object(members: impl IntoIterator<Item = Member>) -> String {
    let written: Vec<_> = members.into_iter().filter_map(|(key, value)| Some(format!("\"{key}\":{}", value?))).collect();
    format!("{{{}}}", written.join(","))
}

fn list(items: impl IntoIterator<Item = String>) -> String { format!("[{}]", items.into_iter().collect::<Vec<_>>().join(",")) }

fn filled(items: impl IntoIterator<Item = String, IntoIter: ExactSizeIterator>) -> Option<String> {
    let items = items.into_iter();
    (items.len() > 0).then(|| list(items))
}

fn text(text: &str) -> String { Json::from(text).to_string() }

fn number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { (v as i64).to_string() } else { Json::from(v).to_string() }
}

fn numbers(values: &[f64]) -> String { list(values.iter().map(|v| number(*v))) }

fn points(points: &[[f64; 2]]) -> String { list(points.iter().map(|point| numbers(point))) }

fn kept(members: &Map<String, Json>) -> Option<String> {
    (!members.is_empty()).then(|| Json::Object(members.clone()).to_string())
}

fn away(v: f64, setting: &Setting) -> Option<String> { (Value::Number(v) != setting.default).then(|| number(v)) }

fn setting(value: &Value) -> String {
    match value {
        Value::Number(v) => number(*v),
        Value::Switch(on) => on.to_string(),
        Value::Word(word) => text(word),
        Value::Point(point) => numbers(point),
    }
}

fn settings(settings: &Settings) -> impl Iterator<Item = Member> { settings.iter().map(|(id, value)| (*id, Some(setting(value)))) }

fn part(part: &Part, second: Option<&Second>) -> String {
    let sizes = second.map(|second| [("size_offset_px", away(second.size_offset_px, &SIZE_OFFSET)), ("size_ratio", away(second.size_ratio, &SIZE_RATIO))]);
    let curves = (!part.curves.is_empty()).then(|| object(part.curves.iter().map(|(id, curve)| (*id, Some(points(curve))))));
    let own = (curves.is_some() || !part.procreate.is_empty()).then(|| object(settings(&part.procreate).chain([("curves", curves)])));
    let tip = object([
        ("shape", Some(text(part.tip.shape.id()))),
        ("order", part.tip.order.map(|order| text(order.id()))),
        ("images", filled(part.tip.images.iter().map(tip_image))),
        ("second_color", part.tip.second_color.as_ref().map(|color| {
            object([("image", Some(text(&color.image))), ("strength", away(color.strength, &TIP_COLOR_STRENGTH))])
        })),
    ]);
    object([
        ("id", Some(text(&part.id))),
        ("engine", Some(text(part.engine.id()))),
        ("combine", second.map(|second| text(second.combine.id()))),
        ("strength", second.and_then(|second| away(second.strength, &JOIN_STRENGTH))),
        ("settings", Some(object(sizes.into_iter().flatten().chain(settings(&part.settings))))),
        ("procreate", own),
        ("tip", Some(tip)),
        ("texture", part.texture.as_ref().map(|texture| {
            let (kind, name) = match &texture.picture { Picture::Image(name) => ("image", name), Picture::Paper(name) => ("paper", name) };
            object([("images", Some(list([object([
                ("id", Some(text(&texture.id))),
                (kind, Some(text(name))),
                ("color", texture.color.map(|color| text(color.id()))),
            ])])))])
        })),
        ("rules", rules(&part.rules)),
    ])
}

fn tip_image(image: &TipImage) -> String {
    object([
        ("id", Some(text(&image.id))),
        ("image", Some(text(&image.image))),
        ("color", image.color.map(|color| text(color.id()))),
        ("when", when(&image.when)),
        ("weight", image.weight.map(number)),
        ("rules", rules(&image.rules)),
    ])
}

fn rules(rules: &[Rule]) -> Option<String> {
    filled(rules.iter().map(|rule| {
        let (value, driven, out) = match &rule.effect {
            Effect::Value(value) => (Some(number(*value)), None, None),
            Effect::Driven(driven, out) => (None, Some(driven), Some(numbers(out))),
        };
        let head = [("id", Some(text(&rule.id))), ("target", Some(text(rule.target))), ("how", Some(text(rule.how.id())))];
        let tail = [("value", value), ("when", when(&rule.when)), ("scale", rule.scale.as_ref().map(|scale| object(response(scale, None))))];
        object(head.into_iter().chain(driven.into_iter().flat_map(|driven| response(driven, out.clone()))).chain(tail))
    }))
}

fn response(response: &Response, out: Option<String>) -> [Member; 5] {
    let curve: Option<&Curve> = response.curve.as_ref();
    [
        ("by", Some(text(response.by.id()))),
        ("in", (response.range != Response::FULL).then(|| numbers(&response.range))),
        ("out", out),
        ("curve", curve.map(|curve| points(&curve.points))),
        ("straight", curve.filter(|curve| curve.straight).map(|_| "true".into())),
    ]
}

fn when(when: &When) -> Option<String> {
    let end = |v: &Option<f64>| v.map_or("null".into(), number);
    (!when.is_empty()).then(|| object(when.iter().map(|(input, span)| (input.id(), Some(list(span.iter().map(end)))))))
}

fn original(original: &Original) -> [Member; 3] {
    let image = |[id, name]: &[String; 2]| object([("id", Some(text(id))), ("image", Some(text(name)))]);
    [
        ("values", Some(Json::Object(original.values.clone()).to_string())),
        ("images", filled(original.images.iter().map(image))),
        ("missing", filled(original.missing.iter().map(|name| text(name)))),
    ]
}
