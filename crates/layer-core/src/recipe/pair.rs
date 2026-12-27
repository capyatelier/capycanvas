use super::laws::shortest_where;
use super::table::{self, CURVES, MainOnly, SIZE_OFFSET, SIZE_RATIO, Setting, Value};
use super::{Engine, Join, Part, PictureColor, Rule, Second};

const PART_OF_ANOTHER_SETTING: [&str; 4] = ["color_mixing", "secondary_color_source", "finger_pressure", "finger_pressure_erasing"];

pub fn beside(main: &Part, mut part: Part, combine: Join) -> (Second, Vec<MainOnly>) {
    let [size_ratio, size_offset_px] = sizes(main, &part);
    let missed = missed(main, &part);
    let engine = part.engine;
    let shared = |id: &str| table::setting_on(engine, id).is_none_or(|setting| setting.main_only.is_none());
    let fits = |rule: &Rule| rule.target == "size" || shared(rule.target);
    part.settings.retain(|id, _| shared(id));
    part.procreate.retain(|id, _| table::procreate_settings().any(|setting| setting.id == *id && setting.main_only.is_none()));
    part.curves.retain(|id, _| CURVES.iter().any(|curve| curve.id == *id && curve.main_only.is_none()));
    part.rules.retain(fits);
    for image in &mut part.tip.images {
        image.rules.retain(fits);
        image.color = None;
    }
    if let Some(texture) = &mut part.texture { texture.color = None; }
    part.tip.second_color = None;
    part.id = if main.id == "second" { "main" } else { "second" }.into();
    (Second { part, combine, strength: 1.0, size_ratio, size_offset_px }, missed)
}

fn missed(main: &Part, part: &Part) -> Vec<MainOnly> {
    let common = table::settings().filter_map(|setting| setting.on(part.engine));
    let own = table::procreate_settings().copied().filter(|_| part.engine == Engine::Procreate);
    let mut told: Vec<_> = common.chain(own).filter(|setting| {
        !PART_OF_ANOTHER_SETTING.contains(&setting.id) && !setting.id.ends_with("_tilt_start") && !setting.id.ends_with("_with_tilt")
            && value(part, setting) != if setting.main_only == Some(MainOnly::Path) { value(main, setting) } else { setting.default }
    }).filter_map(|setting| setting.main_only).collect();
    if part.tip.images.iter().any(|image| image.color.is_some_and(PictureColor::is_active))
        || part.texture.as_ref().is_some_and(|texture| texture.color.is_some_and(PictureColor::is_active))
    {
        told.push(MainOnly::Color);
    }
    MainOnly::ALL.into_iter().filter(|reason| !matches!(reason, MainOnly::Preview | MainOnly::Size) && told.contains(reason)).collect()
}

fn value(part: &Part, setting: &Setting) -> Value {
    part.settings.get(setting.id).or_else(|| part.procreate.get(setting.id)).copied().unwrap_or(setting.default)
}

fn sizes(main: &Part, part: &Part) -> [f64; 2] {
    let (of_main, own) = (main.number("size"), part.number("size"));
    let kept = |size: f64| [0.0, shortest_where(size, |v| v as f32 == size as f32)];
    if part.engine != Engine::Procreate {
        let ratio = own / of_main;
        return if ratio <= SIZE_RATIO.max { [shortest_where(ratio, |v| (v * of_main) as f32 == own as f32), 0.0] } else { kept(own) };
    }
    let [[from, to], [low, high]] = [main, part].map(|part| ["min_size", "max_size"].map(|id| {
        let setting = table::procreate_settings().find(|setting| setting.id == id).expect("a size range on every Procreate brush");
        if let Value::Number(size) = value(part, setting) { f64::from(size as f32) } else { 0.0 }
    }));
    if to <= from { return kept(own); }
    let ratio: f64 = format!("{:.8e}", (high - low) / (to - from)).parse().expect("a written number");
    let offset = high - ratio * to;
    if (SIZE_RATIO.min..=SIZE_RATIO.max).contains(&ratio) && (SIZE_OFFSET.min..=SIZE_OFFSET.max).contains(&offset) {
        [ratio, shortest_where(offset, |v| (v + ratio * to) as f32 == high as f32)]
    } else {
        kept(low + (high - low) * (of_main - from) / (to - from))
    }
}
