use super::*;
use read::RULE_ENDS;
use table::{
    CURVE_POINTS, CURVES, IMAGE_RULES, JOIN_STRENGTH, Kind, MainOnly, PART_RULES, PRESSURE_CURVE_POINTS, PROCREATE_RECIPE_BYTES, RECIPE_BYTES, Rules,
    SIZE_OFFSET, SIZE_RATIO, SOURCE_IMAGES, Setting, TIP_COLOR_STRENGTH, WEIGHT,
};
use std::collections::BTreeSet;

fn code<'a>(ids: impl IntoIterator<Item = &'a str>) -> String { ids.into_iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ") }

fn with(has: impl Fn(Engine) -> bool) -> String { code(Engine::ALL.iter().filter(|engine| has(**engine)).map(|engine| engine.id())) }

fn table_of(titles: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> String {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.iter().map(|cell| cell.replace('|', "\\|")).collect::<Vec<_>>().join(" | "));
    let head = line(titles.iter().map(|title| (*title).to_owned()).collect());
    let rows: String = rows.into_iter().map(line).collect();
    format!("{head}|{}\n{rows}\n", "---|".repeat(titles.len()))
}

fn span(setting: &Setting) -> String {
    let Setting { min, max, unit, .. } = *setting;
    match setting.kind() {
        Kind::Switch => "`true` or `false`".into(),
        Kind::Choice => code(setting.words().iter().map(|word| word.id)),
        Kind::Point => unit.split(", ").zip(table::POINT_ENDS).map(|(number, [least, most])| format!("{number} {least} to {most}")).collect::<Vec<_>>().join(", "),
        Kind::Number if unit.starts_with(|c: char| c == '-' || c.is_ascii_digit()) => unit.into(),
        Kind::Number => format!("{min} to {max} {unit}{}", if setting.whole { ", whole" } else { "" }).trim_end().into(),
    }
}

fn default(setting: &Setting) -> String {
    match setting.default {
        Value::Number(v) => v.to_string(),
        Value::Switch(on) => format!("`{on}`"),
        Value::Word(word) => format!("`{word}`"),
        Value::Point(point) => format!("{point:?}"),
    }
}

fn rules(setting: &Setting) -> &'static str {
    match setting.rules { Rules::No => "", Rules::PerStamp => "per stamp", Rules::PerPrint => "per print" }
}

fn needed(setting: &Setting) -> String {
    let said = |need| needs::said(need, setting.engines);
    let since = later_versions(setting).into_iter().map(|(version, mask)| {
        if mask == setting.engines { format!("version {version}") } else { format!("on {} version {version}", code(engines(mask).map(Engine::id))) }
    });
    let own = setting.needs.iter().map(said);
    let ruled = setting.rule_needs.iter().map(|need| format!("a rule on it: {}", said(need)));
    let words = setting.word_needs.iter().flat_map(|(word, needs)| needs.iter().map(move |need| format!("`{word}`: {}", said(need))));
    since.chain(own).chain(ruled).chain(words).collect::<Vec<_>>().join("; ")
}

fn settings(rows: &[Setting]) -> String {
    let other_ranges = |setting: &Setting| {
        let span_here = span(setting);
        let others = engines(setting.engines).filter_map(|engine| Some((engine, setting.on(engine).map(|own| span(&own)).filter(|own| *own != span_here)?)));
        others.map(|(engine, own)| format!("; on `{}` {own}", engine.id())).collect::<String>()
    };
    let titles = ["ID", "Values", "Default", "Rules", "Brush types", "What it does", "Needs"];
    table_of(&titles, rows.iter().map(|s| vec![
        format!("`{}`", s.id), span(s) + &other_ranges(s), default(s), rules(s).into(), code(engines(s.engines).map(Engine::id)), s.means.into(), needed(s),
    ]))
}

fn plain(rows: &[Setting]) -> String {
    table_of(&["ID", "Values", "Default", "What it does"], rows.iter().map(|s| vec![format!("`{}`", s.id), span(s), default(s), s.means.into()]))
}

fn page() -> String {
    let mut out = format!(
        "# Brush recipe, version {KNOWN_VERSION}\n\n[Technical documentation](../README.md)\n\nEach shipped version is final: its settings, defaults and rules never change. A new setting or join raises the version; a recipe writes the highest version among the settings and joins it uses.\n\nGenerated from `crates/layer-core/src/recipe/table.rs` by `CAPY_BLESS=1 cargo test -p layer-core --lib recipe::`. \
        The [JSON Schema](brush-recipe.schema.json) comes from the same table.\n\n\
        - A recipe lists the settings that differ from the default. A default never changes.\n\
        - *Per stamp*: a rule can change the setting for each stamp. *Per print*: a rule of one tip image can change it too.\n\
        - *Needs* names what must be there for a setting to do anything.\n\
        - Brushes of type {} draw one line instead of stamps.\n- Brushes of type {} can have a second brush, those of type {} a second color on the tip.\n\
        - Brushes of type {} can have a texture.\n- Brushes of type {} stay in the app and its backups. A shared pack leaves them out.\n\n",
        with(Engine::draws_a_line), with(Engine::has_second_brush), with(Engine::has_second_color), with(Engine::textured), with(Engine::stays_in_the_app),
    );
    out += &table_of(&["Brush type", "Tip shapes", "Images on a tip"], Engine::ALL.iter().map(|e| {
        let images = if e.shapes().contains(&Shape::Images) { e.tip_images().to_string() } else { String::new() };
        vec![format!("`{}`", e.id()), code(e.shapes().iter().map(|shape| shape.id())), images]
    }));
    out += &format!("`tool` is one of {}. {} are the tools of `retouch`.\n\n", code(Tool::ALL.iter().map(|tool| tool.id())), code(table::RETOUCH_TOOLS.iter().map(|tool| tool.id())));
    for (group, rows) in table::SETTINGS { out += &format!("## {group}\n\n{}", settings(rows)); }

    out += "`filter_kind` `scatter` doesn't mix pigments: with `color_mixing` `paint` it mixes as `light`.\n\n";
    out += &format!("## Second color on the tip\n\n`tip.second_color` has an `image` and `strength`.\n\n{}", plain(&[TIP_COLOR_STRENGTH]));
    out += &format!("## Second brush\n\n`parts[1]` has `combine`, `strength` and settings of its own. `size_ratio` and `size_offset_px` take the place of `size`: \
        `size = size_offset_px + size_ratio × size of the main brush`.\n\n{}", plain(&[JOIN_STRENGTH, SIZE_RATIO, SIZE_OFFSET]));
    out += "These settings are the main brush's only.\n\n";
    out += &table_of(&["Settings", "Why"], MainOnly::ALL.map(|reason| {
        let own = table::settings().filter(|s| s.engines & Engine::Stamp.bit() != 0).chain(table::procreate_settings()).filter(|s| s.main_only == Some(reason));
        vec![code(own.map(|s| s.id).chain(CURVES.iter().filter(|curve| curve.main_only == Some(reason)).map(|curve| curve.id))), reason.why().into()]
    }));
    out += "`m` is the paint of the main brush at a pixel, `s` that of the second one, both from 0 to 1. `result = m × (1 − strength) + join × strength`. \
        A join with * gives less where `m` is faint: with `j` from the table, `join = min(m, j) + min(1, m ÷ (4/255)) × max(j − m, 0)`.\n\n";
    out += &table_of(&["`combine`", "`join`", "What it does", "Needs"], Join::ALL.iter().map(|join| {
        let faint = matches!(join, Join::Lighten | Join::ColorDodge | Join::HardMix | Join::Difference | Join::Divide | Join::LinearLight);
        let needs = if join.version() > 1 { format!("version {}", join.version()) } else { String::new() };
        vec![format!("`{}`", join.id()), format!("`{}`{}", join.formula(), if faint { " *" } else { "" }), join.means().into(), needs]
    }));

    out += &format!("## Rules\n\n`value = slider × every multiply rule + every add rule`. A `replace` rule takes the slider's place. A brush has at most {PART_RULES} rules and an image {IMAGE_RULES}. \
        A curve has 2 to {CURVE_POINTS} points. `value` and `out` lie from {} to {}.\n\n\
        Rules of one kind count in the byte order of their IDs. The product stays within ±{most} after every factor, the sum after every addition, and `slider × product + sum` again. \
        The setting's own range comes last, after an image's own rules.\n\n", RULE_ENDS[0], RULE_ENDS[1], most = RULE_ENDS[1]);
    out += &table_of(&["Input", "Unit", "Smallest `in`", "What it is"], Input::ALL.iter().map(|input| {
        vec![format!("`{}`", input.id()), input.unit().into(), input.least_width().to_string(), input.means().into()]
    }));
    out += &format!("`when` and `scale` take every input except {}. Brushes that draw a line have no `stamp`.\n\n", code(Input::ALL.iter().filter(|input| input.is_random()).map(|input| input.id())));

    out += &format!("## Pictures and limits\n\n- An image of a tip has a `weight` from {} to {}. `order` is one of {}.\n\
        - On the main part of a `stamp` brush (version 2), a tip image or a file `texture` image may set `color` to {}: \
        omitted is an 8-bit grey mask, `second_color` is 8-bit grey + alpha (alpha prints, grey mixes the main and second colors), \
        `picture` is 8-bit RGBA (alpha prints, RGB supplies its own color), and `main` is 8-bit grey + alpha or RGBA painted in the main color. \
        `color` cannot stand on a named paper, on `parts[1]`, or on both a tip image and a texture together. \
        A colored texture uses its colors only with `grain_placement` `follows_stroke`, and a brush that mixes paint ignores `color`.\n\
        - `source.images` keeps at most {SOURCE_IMAGES} pictures of the imported file under the IDs that they have there. `source.missing` names those that the file lacks or that are not kept whole.\n- A recipe has at most {} MiB, an imported Procreate brush {} MiB.\n\
        - A texture is an `image` or one of these papers: {}.\n\n", WEIGHT[0], WEIGHT[1], code(TipOrder::ALL.iter().map(|order| order.id())), code(PictureColor::ALL.iter().map(|color| color.id())), RECIPE_BYTES >> 20, PROCREATE_RECIPE_BYTES >> 20,
        code(std::iter::once("document").chain(crate::paper::built_in_papers().iter().filter(|paper| paper.texture.is_some()).map(|paper| paper.id.as_ref()))));

    out += "## Imported Procreate brushes\n\nThese stand in `procreate`.\n\n";
    for (group, rows) in table::PROCREATE { out += &format!("### {group}\n\n{}", plain(rows)); }
    out += &format!("### Pressure curves\n\nThese stand in `procreate.curves`, with 2 to {PRESSURE_CURVE_POINTS} points `[pressure, result]` each.\n\n");
    out += &table_of(&["ID", "What it shapes"], CURVES.iter().map(|curve| vec![format!("`{}`", curve.id), curve.shapes.into()]));
    out + "## Rules for later changes\n\n\
        - All words of version 1 ship in one beta. After that beta a new word raises the recipe version, because an app that knows only version 1 would drop it on Update Default.\n\
        - The defaults of version 1 are frozen. A file leaves out every value that equals its default, so tuning a new brush never changes them.\n\
        - A backup lists changes to built-in brushes in `library`. An addition there that older apps would drop raises the pack version.\n\
        - A changed built-in brush keeps only its changes and takes the rest from the built-in brush of the app that opens it. \
        Built-in brushes that have shipped and the named papers stay available.\n\
        - A shipped picture keeps its asset name, its bytes and so its checksum, which saved brushes name. A changed picture gets a new asset name, and the old file stays.\n"
}

fn defaults_table(version: u8) -> String {
    let mut frozen = BTreeMap::<String, BTreeSet<String>>::new();
    let others = [&SIZE_RATIO, &SIZE_OFFSET, &JOIN_STRENGTH, &TIP_COLOR_STRENGTH];
    for setting in table::settings().chain(table::procreate_settings()).chain(others) {
        if setting.version == version { frozen.entry(default(setting)).or_default().insert(setting.id.into()); }
        let varied = engines(setting.engines).filter_map(|engine| Some((engine, setting.on(engine)?)))
            .filter(|(_, own)| own.version == version && (own.default, own.version) != (setting.default, setting.version));
        for (engine, own) in varied { frozen.entry(default(&own)).or_default().insert(format!("{}@{}", own.id, engine.id())); }
    }
    frozen.into_iter().map(|(value, ids)| format!("{value}: {}\n", ids.into_iter().collect::<Vec<_>>().join(" "))).collect()
}

#[test]
fn the_defaults_of_version_1_are_frozen() {
    assert_eq!(defaults_table(1), include_str!("fixtures/defaults-1.txt"), "saved brushes leave out these values, and a new word needs a new recipe version");
    assert_eq!(defaults_table(2), include_str!("fixtures/defaults-2.txt"), "version 2 defaults are frozen");
}

#[test]
fn the_reference_page_is_that_of_the_table() { keep_up_to_date("docs/reference/brush-recipe.md", &page()); }
