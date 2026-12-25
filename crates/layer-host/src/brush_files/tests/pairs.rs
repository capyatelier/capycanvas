use super::super::plist::Value as Archived;
use super::super::plist::writer::ArchiveBuilder;
use super::*;
use layer_core::AssetId;
use layer_core::recipe::table::{MainOnly, Value as Set, default_of};
use layer_core::recipe::{self, Join, Original, Reading, Recipe, Second};
use layer_ui::{Localizer, UiLanguage};
use serde_json::{Value as Json, json};

pub(super) fn recipes(read: &ReadBrushArchive) -> Vec<Recipe> {
    read.imported.pack.brushes.iter().map(|brush| {
        let Reading::Recipe(recipe) = recipe::read(brush.recipe.text().as_bytes()) else { panic!("{:?}", recipe::read(brush.recipe.text().as_bytes())) };
        let kept = |name: &str| read.imported.pictures.contains_key(name) || recipe::built_in_picture(name).is_some();
        assert!(recipe.pictures().all(|(_, name)| kept(name)), "{}", brush.recipe.text());
        recipe::compile(&recipe, &|_, name| Some(AssetId::from(name))).unwrap();
        *recipe
    }).collect()
}

fn joins(recipes: &[Recipe]) -> Vec<Option<Join>> { recipes.iter().map(|recipe| recipe.second.as_ref().map(|second| second.combine)).collect() }

fn sizes(second: &Second) -> [f64; 2] { [second.size_ratio, second.size_offset_px] }

fn of_source(recipe: &Recipe) -> &Original { &recipe.source.as_ref().unwrap().original }

fn archived(b: &mut ArchiveBuilder, told: &Json) -> Archived {
    match told {
        Json::Null => Archived::Uid(0),
        Json::Bool(on) => Archived::Bool(*on),
        Json::Number(number) => number.as_i64().map_or_else(|| Archived::Real(number.as_f64().unwrap()), Archived::Int),
        Json::String(text) => b.string(text),
        Json::Array(items) => { let items = items.iter().map(|item| archived(b, item)).collect(); b.array(items) }
        Json::Object(fields) => { let fields = entries(b, fields); b.object(&["SilicaCurve", "NSObject"], fields) }
    }
}

fn entries(b: &mut ArchiveBuilder, fields: &serde_json::Map<String, Json>) -> Vec<(&'static str, Archived)> {
    fields.iter().map(|(key, told)| (&*key.clone().leak(), archived(b, told))).collect()
}

fn read_pair(main: &Json, second: &[u8], images: &[(&str, &[u8])]) -> ReadBrushArchive {
    let main = build_procreate_archive(|b| entries(b, main.as_object().unwrap()), 100_000);
    let files: Vec<_> = [("Brush.archive", &main[..]), ("Sub01/Brush.archive", second)].into_iter().chain(images.iter().copied())
        .map(|(name, bytes)| (name, bytes, 0, bytes.len() as u64)).collect();
    read_procreate(&mut Cursor::new(build_zip(&files)), "pair.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
}

fn second_archive(told: &Json) -> Vec<u8> { build_procreate_archive(|b| entries(b, told.as_object().unwrap()), 100_000) }

fn imported_again(read: &ReadBrushArchive, recipe: &Recipe) -> Recipe {
    let source = recipe.source.as_ref().unwrap();
    let second = source.second.as_ref().unwrap();
    let images: Vec<_> = [("", &source.original), ("Sub01/", second)].into_iter().flat_map(|(folder, original)| original.images.iter().map(move |[id, name]| {
        let (bundled, own) = if id == "shape" { ("bundledShapePath", "Shape.png") } else { ("bundledGrainPath", "Grain.png") };
        (format!("{folder}{}", original.values.get(bundled).and_then(Json::as_str).unwrap_or(own)), &read.imported.pictures[name][..])
    })).collect();
    let images: Vec<_> = images.iter().map(|(name, bytes)| (name.as_str(), *bytes)).collect();
    let again = read_pair(&Json::Object(source.original.values.clone()), &second_archive(&Json::Object(second.values.clone())), &images);
    recipes(&again).remove(0)
}

#[test]
fn procreate_joins_have_one_list_for_new_brushes_and_one_for_older() {
    use Join::*;
    let shared = [(0, Normal), (1, Multiply), (4, Lighten), (6, Difference), (8, LinearBurn), (9, ColorDodge), (10, ColorBurn), (11, Overlay), (20, HardMix), (26, Divide), (28, Wash)];
    let second = second_archive(&json!({ "name": "Second" }));
    for (key, own, other) in [("dualBlendModeExtended", 34, 19), ("dualBlendMode", 19, 34)] {
        for (code, join) in shared.into_iter().chain([(own, Darken)]) {
            let read = read_pair(&json!({ "name": "Main", key: code }), &second, &[]);
            assert_eq!(joins(&recipes(&read)), [Some(join)], "{key} {code}");
            assert_eq!(read.notes.contains(&BrushImportNote::SecondBrushLinearHeight), join == Wash);
        }
        let read = read_pair(&json!({ "name": "Main", key: other }), &second, &[]);
        let recipe = recipes(&read).remove(0);
        assert_eq!((&recipe.second, &of_source(&recipe).values[key]), (&None, &json!(other)));
        assert_eq!(recipe.source.as_ref().unwrap().second.as_ref().unwrap().values["name"], "Second");
        assert_eq!(read.notes, [BrushImportNote::SecondBrushUnknownJoin { brush: "Main".into(), join: other.to_string() }]);
        assert_eq!(imported_again(&read, &recipe).source, recipe.source);
    }
    let both = read_pair(&json!({ "dualBlendModeExtended": 1, "dualBlendMode": 28 }), &second, &[]);
    assert_eq!(joins(&recipes(&both)), [Some(Multiply)]);
    let older = read_pair(&json!({ "dualBlendModeExtended": 0, "legacyNormalDual": true }), &second, &[]);
    assert_eq!((joins(&recipes(&older)), &older.notes[..]), (vec![Some(Normal)], &[BrushImportNote::SecondBrushOlderNormal][..]));
}

#[test]
fn a_procreate_pair_keeps_both_brushes_and_names_what_only_the_main_brush_can_have() {
    let picture = |level: u8| layer_core::tip_masks::encode_tip_png(8, 8, &[level; 64]).unwrap();
    let pictures = [picture(50), picture(100), picture(150)];
    let curve = json!({ "points": ["{0, 0}", "{0.25, 0.75}", "{1, 1}"] });
    let main = json!({ "name": "Main", "authorName": "Maker", "dualBlendModeExtended": 28, "maxSize": 0.5, "minSize": 0.125, "plotSpacing": 0.1 });
    let second = json!({
        "name": "Second", "maxSize": 0.25, "minSize": 0.0625, "plotSpacing": 0.375, "shapeInverted": true, "dynamicsPressureSize": 0.5, "dynamicsPressureSizeCurve": curve,
        "dynamicsJitterHue": 0.5, "dynamicsMix": 0.5, "dynamicsLoad": 0.5, "plotSmoothing": 0.5, "extendedBlend2": 1, "burntEdgesAmount": 0.5, "bundledGrainPath": "Paper.png",
    });
    let read = read_pair(&main, &second_archive(&second), &[("Shape.png", &pictures[0]), ("Sub01/Shape.png", &pictures[1]), ("Sub01/Paper.png", &pictures[2])]);
    let recipe = recipes(&read).remove(0);
    let (part, told) = (&recipe.second.as_ref().unwrap(), &recipe.source.as_ref().unwrap());
    assert_eq!((part.combine, part.strength, sizes(part)), (Join::Wash, 1.0, [0.5, 0.0]));
    assert_ne!(part.part.settings["spacing"], recipe.main.settings["spacing"]);
    assert_ne!(part.part.curves["size"], recipe.main.curves.get("size").cloned().unwrap_or_default());
    assert_ne!(part.part.tip.images[0].image, recipe.main.tip.images[0].image);
    assert!(part.part.texture.is_some() && recipe.main.texture.is_none());
    assert_eq!((&Json::Object(told.original.values.clone()), &Json::Object(told.second.as_ref().unwrap().values.clone())), (&main, &second));
    let named = |ids: &[(&str, usize)]| ids.iter().map(|&(id, i)| [id.to_owned(), sha256_hex(&pictures[i])]).collect::<Vec<_>>();
    assert_eq!((&told.original.images, &told.second.as_ref().unwrap().images), (&named(&[("shape", 0)]), &named(&[("shape", 1), ("grain", 2)])));
    assert_eq!(recipe.info["author"], "Maker");
    let left_off = vec![MainOnly::Color, MainOnly::Edge, MainOnly::Mixing, MainOnly::Path, MainOnly::Picture];
    assert_eq!(read.notes, [BrushImportNote::SecondBrushLinearHeight, BrushImportNote::SecondBrushSettingsLeftOff { settings: left_off }]);
    assert_eq!(
        read.notes[1].message(&Localizer::shared(UiLanguage::English)),
        "In dual brushes, these settings of the second brush were left off: Color, Burnt edge, Mixing, Smoothing, Blend mode.",
    );
    let again = imported_again(&read, &recipe);
    assert_eq!((&again.main, &again.second, &again.source), (&recipe.main, &recipe.second, &recipe.source));
}

#[test]
fn a_damaged_second_procreate_brush_leaves_the_main_brush() {
    let read = read_pair(&json!({ "name": "Main", "dualBlendModeExtended": 1 }), b"not an archive", &[]);
    assert_eq!(joins(&recipes(&read)), [None]);
    assert_eq!(read.notes, [BrushImportNote::SecondBrushMissing { brush: "Main".into() }]);
}

fn descriptor(told: &Json) -> Descriptor {
    let fields = told.as_object().unwrap();
    fields.iter().filter(|(key, _)| *key != "_class").fold(Descriptor::new(fields["_class"].as_str().unwrap()), |to, (key, told)| to.with(key, described(told)))
}

fn described(told: &Json) -> Value {
    match told {
        Json::Bool(on) => Value::Boolean(*on),
        Json::Number(number) => number.as_i64().map_or_else(|| Value::Double(number.as_f64().unwrap()), |whole| Value::Integer(whole as i32)),
        Json::String(text) => txt(text),
        Json::Object(fields) => match (fields.get("unit"), fields.get("type")) {
            (Some(unit), _) => unit_f(unit.as_str().unwrap().as_bytes().try_into().unwrap(), fields["value"].as_f64().unwrap()),
            (_, Some(kind)) => en(kind.as_str().unwrap(), fields["value"].as_str().unwrap()),
            _ => Value::Descriptor(descriptor(told)),
        },
        _ => panic!("{told}"),
    }
}

#[test]
fn a_photoshop_dual_brush_keeps_its_second_brush() {
    let speckle = AbrSample { id: "speckle".into(), width: 16, height: 16, depth: 8, data: vec![90; 256] };
    let read = |presets: &[Descriptor]| {
        let abr = write_v6_folders(2, std::slice::from_ref(&speckle), &[], presets, &vec![vec![]; presets.len()], true).unwrap();
        read_abr(&abr, "dual.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
    };
    let preset = |name: &str, mode: &str, second: Descriptor, size: f64, [flip, along]: [bool; 2]| photoshop_round(name).with("dualBrush", Value::Descriptor(
        Descriptor::new("dualBrush")
            .with("useDualBrush", Value::Boolean(true))
            .with("Flip", Value::Boolean(flip))
            .with("BlnM", en("BlnM", mode))
            .with("Brsh", Value::Descriptor(second.with("Dmtr", unit_f(b"#Pxl", size)).with("Spcn", unit_f(b"#Prc", 40.0)).with("Rndn", unit_f(b"#Prc", 50.0)).with("Angl", unit_f(b"#Ang", 90.0))))
            .with("useScatter", Value::Boolean(true))
            .with("bothAxes", Value::Boolean(along))
            .with("Cnt ", Value::Double(3.0))
            .with("scatterDynamics", brvr(0, 150.0, 0.0)),
    ));
    let sampled = |id: &str| Descriptor::new("sampledBrush").with("sampledData", txt(id));
    let round = || Descriptor::new("computedBrush").with("Hrdn", unit_f(b"#Prc", 25.0));
    let wet = Value::Descriptor(Descriptor::new("PbTl").with("wet", unit_f(b"#Prc", 50.0)));
    let whole = read(&[
        preset("Masked", "Mltp", sampled("speckle"), 60.0, [true, false]),
        preset("Washed", "linearHeight", round(), 15.0, [false, true]),
        preset("Wet", "CBrn", sampled("speckle"), 5000.0, [false, false]).with("toolOptions", wet),
    ]);
    assert_eq!((whole.manifest.brushes.len(), &whole.notes[..]), (3, &[BrushImportNote::SecondBrushLinearHeight][..]));
    assert!(whole.manifest.brushes.iter().all(|brush| brush.second_tip.is_none() && !brush.settings.keys().any(|key| key.starts_with("second_"))));
    let pairs = recipes(&whole);
    assert_eq!(joins(&pairs), [Some(Join::Multiply), Some(Join::Wash), Some(Join::ColorBurn)]);
    assert_eq!(pairs.iter().map(|pair| sizes(pair.second.as_ref().unwrap())).collect::<Vec<_>>(), [[2.0, 0.0], [0.5, 0.0], [0.0, 5000.0]]);
    for (pair, (images, flip, along)) in pairs.iter().zip([(1, 0.5, 0.0), (0, 0.0, 0.75), (1, 0.0, 0.0)]) {
        let second = &pair.second.as_ref().unwrap().part;
        let number = |id| if let Some(Set::Number(number)) = second.settings.get(id).copied().or_else(|| default_of(id)) { number } else { panic!("{id}") };
        assert_eq!((second.tip.images.len(), number("flip_x"), number("scatter_across"), number("scatter_along")), (images, flip, 0.75, along));
        assert_eq!((number("spacing"), number("aspect"), number("angle"), number("count")), (0.4, 2.0, -90.0, 3.0));
        assert_eq!((second.settings["overlap"], second.settings.get("taper"), &second.texture), (Set::Word("maximum"), None, &None));
    }
    let presets: Vec<_> = pairs.iter().map(|pair| descriptor(&Json::Object(of_source(pair).values.clone()))).collect();
    for (again, pair) in recipes(&read(&presets)).iter().zip(&pairs) {
        assert_eq!((&again.main, &again.second, &again.source), (&pair.main, &pair.second, &pair.source));
    }
    for (preset, missing, mode, note) in [
        (preset("Lost", "Mltp", sampled("absent"), 60.0, [false; 2]), &["absent"][..], "Mltp", BrushImportNote::SecondBrushMissing { brush: "Lost".into() }),
        (preset("New", "someMode", round(), 60.0, [false; 2]), &[], "someMode", BrushImportNote::SecondBrushUnknownJoin { brush: "New".into(), join: "someMode".into() }),
    ] {
        let alone = read(std::slice::from_ref(&preset));
        let recipe = recipes(&alone).remove(0);
        let told = of_source(&recipe);
        assert_eq!((&recipe.second, &told.missing.iter().map(String::as_str).collect::<Vec<_>>()[..], &alone.notes[..]), (&None, missing, &[note][..]));
        assert_eq!((&told.values["dualBrush"]["BlnM"]["value"], &told.values["dualBrush"]["Brsh"]["Dmtr"]["value"]), (&json!(mode), &json!(60.0)));
    }
}

#[test]
fn a_clip_studio_dual_brush_keeps_its_values_and_says_that_the_second_brush_is_left_out() {
    let read = |on: i64| {
        let row = vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(on), SqlValue::Real(12.5), SqlValue::Null, SqlValue::Blob(vec![1, 2, 3])];
        let file = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Two".into()), SqlValue::Int(1)]]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, UseDualBrush INTEGER, DualSize REAL, DualFlow REAL, DualFlowEffector BLOB)", vec![row]),
        ]);
        read_sut(&file, "two.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
    };
    let (alone, pair) = (read(0), read(1));
    assert!(!alone.notes.contains(&BrushImportNote::SutDualBrushLeftOut) && pair.notes.contains(&BrushImportNote::SutDualBrushLeftOut));
    let recipe = recipes(&pair).remove(0);
    assert_eq!(recipe.second, None);
    assert_eq!(Json::Object(of_source(&recipe).values.clone()), json!({ "VariantID": 1, "BrushSize": 40.0, "UseDualBrush": 1, "DualSize": 12.5, "DualFlowEffector": { "base64": "AQID" } }));
}
