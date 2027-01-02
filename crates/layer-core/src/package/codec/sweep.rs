use super::*;
use crate::{ColorMixSpace, EffectParameterKind, TextureSource, color::{RgbColor, ProofRecipe, RenderingIntent, hdr::SdrRendition}, package::{effect_records, registry, values as wire, vector_records}};
use std::collections::{BTreeMap, BTreeSet};

fn color(default: RgbColor) -> RgbColor {
    let first = RgbColor::new(RgbSpace::Srgb, [0.25, 0.5, 0.75, 1.]).unwrap();
    if first != default { first } else { RgbColor::new(RgbSpace::Srgb, [0.75, 0.5, 0.25, 1.]).unwrap() }
}

fn nondefault(mut instance: EffectInstance) -> EffectInstance {
    for parameter in instance.program.clone().parameters.iter() {
        let candidates = match (&parameter.kind, &parameter.default) {
            (EffectParameterKind::Number {min, max, step, ..}, _) => {
                let [low, high] = parameter.soft_bounds.unwrap_or([f64::from(*min), f64::from(*max)]);
                [low + (high-low)*0.25, low + (high-low)*0.75, low, high].into_iter().map(|value| {
                    let value = if *step > 0. { f64::from(*min) + ((value-f64::from(*min))/f64::from(*step)).round()*f64::from(*step) } else { value };
                    EffectValue::Number(value as f32)
                }).collect::<Vec<_>>()
            },
            (EffectParameterKind::Toggle, EffectValue::Toggle(value)) => vec![EffectValue::Toggle(!value)],
            (EffectParameterKind::Choice {options}, EffectValue::Choice(value)) => (0..options.len()).filter(|index| *index != *value as usize).map(|index| EffectValue::Choice(index as u32)).collect(),
            (EffectParameterKind::Color, EffectValue::Color(value)) => vec![EffectValue::Color(color(*value))],
            (EffectParameterKind::Curve, EffectValue::Curve(points)) => [[0.25, 0.375], [0.5, 0.625], [0.75, 0.875]].into_iter()
                .map(|point| EffectValue::Curve(vec![points[0], point, *points.last().unwrap()])).collect(),
            (EffectParameterKind::Gradient, EffectValue::Gradient(value)) => {
                let mut gradient = value.clone();
                gradient.stops[0].color = color(gradient.stops[0].color);
                gradient.interpolation = ColorMixSpace::GRADIENT_ALL.into_iter().find(|space| *space != value.interpolation).unwrap();
                vec![EffectValue::Gradient(gradient)]
            },
            (EffectParameterKind::Lut3d, _) => vec![EffectValue::Lut3d(Some(Arc::new(Lut3d::from_samples(2, [[0.;3],[1.;3]], "Exact table".into(), vec![[0.125,0.75,0.5];8].into()).unwrap())))],
            (EffectParameterKind::Texture, _) => vec![EffectValue::Texture(Some(TextureSource::Program(nondefault(EffectInstance::new(crate::bundled_texture_catalog().filters()[0].program())))))],
            _ => panic!("unsupported parameter {}.{}", instance.program.id, parameter.key),
        };
        assert!(candidates.into_iter().any(|value| instance.set(&parameter.key, value).is_ok() && instance.value(&parameter.key) != Some(&parameter.default)),
            "no non-default candidate for {}.{}", instance.program.id, parameter.key);
    }
    instance
}

fn occurrence(artwork: &mut Artwork, content: OccurrenceContent, name: &str) -> OccurrenceHandle {
    let handle = artwork.occurrences.insert(PortableId::random(), Occurrence::new(content, name)).unwrap();
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(stack).unwrap().entries.push(handle);
    handle
}

fn effect(artwork: &mut Artwork, instance: EffectInstance, name: &str) {
    let handle = artwork.effects.insert(PortableId::random(), EffectApplication::new(instance.program, instance.values, [64;2])).unwrap();
    occurrence(artwork, OccurrenceContent::Effect(handle), name);
}

fn image(channels: SourceChannels, depth: SampleDepth, profile: ColorProfile, assumed: bool) -> Image {
    let interpretation = SourceInterpretation { channels, depth, profile, profile_assumed: assumed };
    let bytes = vec![0; interpretation.descriptor().byte_len([TILE_SIZE;2]).unwrap()];
    let tile = Arc::new(TileBlob::encode(interpretation.descriptor(), &bytes).unwrap());
    Image::new(Arc::new(SourceImage {extent:[64;2], resolution:Some(crate::ImageResolution::ppi(300)), interpretation, tiles:[([0,0],tile)].into()}))
}

fn save(directory: &Path, name: &str, artwork: &Artwork) {
    std::fs::write(directory.join(name), serialize(&prepare(artwork, true))).unwrap();
}

fn reductions() -> [crate::color::ColorReduction; 4] {
    use crate::color::{ColorReduction::*, TwoTone as Tones, TwoToneColors::*};
    let tones = |colors| TwoTone(Tones {threshold:0.25, alpha_threshold:0.75, colors});
    [Grayscale, tones(BlackWhite), tones(Black), tones(White)]
}

fn builtin(program: &str) -> String { format!("built-in {program}") }

pub(super) fn saved_words(directory: &Path) -> BTreeSet<String> {
    fn words(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(fields) => {
                if let (Some(Value::String(kind)), Some(Value::Object(data))) = (fields.get("type"), fields.get("data")) { found.extend(data.keys().map(|field| format!("{kind}.{field}"))); }
                if let Some(Value::String(program)) = fields.get("builtin") { found.insert(builtin(program)); }
                for value in fields.values() { words(value, found); }
            },
            Value::Array(values) => for value in values { words(value, found); },
            _ => {},
        }
    }
    let mut found = BTreeSet::new();
    for path in std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()) {
        if path.is_dir() {
            if path.file_name().unwrap() != "newer" { found.append(&mut saved_words(&path)); }
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("capy") => words(&serde_json::from_reader(zip::ZipArchive::new(Cursor::new(&bytes)).unwrap().by_name("manifest.json").unwrap()).unwrap(), &mut found),
            Some("json") => words(&serde_json::from_slice(&bytes).unwrap(), &mut found),
            _ => {},
        }
    }
    found
}

pub(super) fn generate(directory: &Path) {
    let released = saved_words(&super::released());
    let [mut known, mut newer] = [(); 2].map(|_| Artwork::new([64;2]).unwrap());
    let mut effect = |instance: EffectInstance, name: &str| {
        let texture = instance.values.iter().find_map(|value| match value { EffectValue::Texture(Some(TextureSource::Program(texture))) => Some(&texture.program.id), _ => None });
        let drawing = if [&instance.program.id].into_iter().chain(texture).all(|program| released.contains(&builtin(program))) { &mut known } else { &mut newer };
        effect(drawing, instance, name);
    };
    let mut definitions: Vec<_> = crate::bundled_effect_catalog().filters().iter().collect();
    definitions.sort_by_key(|definition| definition.id());
    let instances: Vec<_> = definitions.iter().map(|definition| nondefault(EffectInstance::new(definition.program()))).collect();
    for instance in &instances { effect(instance.clone(), &instance.program.id); }
    for instance in instances {
        for (parameter, chosen) in instance.program.parameters.iter().zip(&instance.values) {
            let alternatives = match (&parameter.kind, chosen) {
                (EffectParameterKind::Choice {options}, EffectValue::Choice(chosen)) => (0..options.len()).filter(|index| *index != *chosen as usize).map(|index| EffectValue::Choice(index as u32)).collect::<Vec<_>>(),
                (EffectParameterKind::Gradient, EffectValue::Gradient(chosen)) => ColorMixSpace::GRADIENT_ALL.into_iter().filter(|space| *space != chosen.interpolation).map(|space| {
                    let EffectValue::Gradient(mut gradient) = parameter.default.clone() else { unreachable!() };
                    gradient.interpolation = space; EffectValue::Gradient(gradient)
                }).collect(),
                _ => Vec::new(),
            };
            for value in alternatives {
                let mut variant = EffectInstance::new(instance.program.clone());
                variant.set(&parameter.key, value).unwrap();
                effect(variant, &instance.program.id);
            }
        }
    }
    for texture in crate::bundled_texture_catalog().filters().iter().skip(1) {
        let mut paper = EffectInstance::new(crate::bundled_effect_catalog().get(crate::paper::PAPER_PROGRAM).unwrap().program());
        paper.set("texture", EffectValue::Texture(Some(TextureSource::Program(nondefault(EffectInstance::new(texture.program())))))).unwrap();
        effect(paper, texture.id());
    }
    let mut paper = EffectInstance::new(crate::bundled_effect_catalog().get(crate::paper::PAPER_PROGRAM).unwrap().program());
    paper.set("texture", EffectValue::Texture(Some(TextureSource::Image(image(SourceChannels::Gray, SampleDepth::U8, ColorProfile::Builtin(RgbSpace::Srgb), false))))).unwrap();
    effect(paper, "image texture");
    let mut paper = EffectInstance::new(crate::bundled_effect_catalog().get(crate::paper::PAPER_PROGRAM).unwrap().program());
    paper.set("texture", EffectValue::Texture(None)).unwrap();
    effect(paper, "no texture");
    save(directory, "filters.capy", &known);
    save(&directory.join("newer"), "filters.capy", &newer);

    let mut layers = Artwork::new([64;2]).unwrap();
    for (channels, depth, profile, blend) in [
        (SourceChannels::GrayAlpha, SampleDepth::U16, ColorProfile::Builtin(RgbSpace::AdobeRgb), crate::LayerBlend::GlowDodge),
        (SourceChannels::Rgb, SampleDepth::F16, ColorProfile::Builtin(RgbSpace::ProPhoto), crate::LayerBlend::DarkerColor),
        (SourceChannels::Cmyk, SampleDepth::U8, ColorProfile::Icc(Resource::from((0..256).map(|n| n as u8).collect::<Vec<_>>())), crate::LayerBlend::LighterColor),
    ] {
        let object = ImageObject::new(image(channels, depth, profile, channels == SourceChannels::GrayAlpha));
        let object = layers.objects.insert(PortableId::random(), object).unwrap();
        let source = occurrence(&mut layers, OccurrenceContent::Objects(object), &format!("Source channels and {}", blend.label()));
        layers.occurrences.get_mut(source).unwrap().blend = blend;
    }
    for reduction in reductions() {
        let paint = layers.paint.insert(PortableId::random(), PaintSource {domain:[64;2], raster:Default::default(), base:None, operations:Default::default()}).unwrap();
        let reduced = occurrence(&mut layers, OccurrenceContent::Paint(paint), "Color reduction");
        let occ = layers.occurrences.get_mut(reduced).unwrap();
        occ.color_reduction = Some(reduction);
        occ.position_locked = true;
        occ.pixels_locked = true;
    }
    {
        use crate::authored::vector::*;
        let shape = LiveShape {kind:ShapeKind::Ellipse, center:[16.;2], size:[12.,8.], rotation:0.125};
        let mut stroke = Stroke::new(Paint::color(color(RgbColor::new(RgbSpace::Srgb, [0.,0.,0.,1.]).unwrap())), 2.);
        stroke.miter_limit = 6.5;
        let mut path = PathItem::new(ItemId(1), Arc::new(shape.geometry().unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
        path.shape = Some(Arc::new(shape));
        let vector = layers.vectors.insert(PortableId::random(), VectorObject::from_records(vec![Record::Path(path)])).unwrap();
        let shape = occurrence(&mut layers, OccurrenceContent::Vector(vector), "Live shape, miter limit and Add (Glow)");
        layers.occurrences.get_mut(shape).unwrap().blend = crate::LayerBlend::AddGlow;
        let anchored_geo = Arc::new(LiveShape {kind:ShapeKind::Ellipse, center:[16.;2], size:[12.,8.], rotation:0.}.geometry().unwrap());
        let mut anchored_stroke = Stroke::new(Paint::color(color(RgbColor::new(RgbSpace::Srgb, [0.,0.,0.,1.]).unwrap())), 2.);
        anchored_stroke.set_ink(vec![
            InkStop { segment: 0, t: 0., rgba: [0.9, 0.1, 0.1, 1.], flow: 1. },
            InkStop { segment: 0, t: 1., rgba: [0.1, 0.1, 0.9, 0.6], flow: 0.5 },
        ], anchored_geo.segment_count()).unwrap();
        let anchored = VectorObject::from_records(vec![Record::Path(PathItem::new(ItemId(1), anchored_geo, Arc::new(Style::new(vec![PaintEntry::Stroke(anchored_stroke)]))))])
            .with_transform(crate::authored::Affine64([2., 0., 0., 1., 4., 0.])).unwrap()
            .with_captured_fallback(image(SourceChannels::Rgba, SampleDepth::U8, ColorProfile::Builtin(RgbSpace::Srgb), false), crate::authored::Affine64([1., 0., 0., 1., 0., 0.])).unwrap();
        let anchored = layers.vectors.insert(PortableId::random(), anchored).unwrap();
        occurrence(&mut layers, OccurrenceContent::Vector(anchored), "Anchored vector");

        use crate::authored::text::*;
        let tri = Arc::new(PathGeometry::new(vec![Subpath::new(&[
            Anchor::corner([0., 0.]), Anchor::corner([16., 0.]), Anchor::corner([8., 16.]),
        ], true)]).unwrap());
        let grad = Arc::new(Gradient {
            kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
            box_mode: GradientBox::Item,
            spread: GradientSpread::Pad,
            mix: GradientMix::Srgb,
            transform: crate::authored::Affine64::default(),
            stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
        });
        let mut clipped = PathItem::new(ItemId(2), tri.clone(), Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: grad, unknown: None }, unknown: None })])));
        clipped.clip = Some(Arc::new(((*tri).clone(), FillRule::NonZero)));
        let long_text: Arc<str> = "Hello Capy ".repeat(12).into();
        let story = Story {
            text: long_text.clone(),
            fonts: Box::from([FontDescriptor::new(vec!["A".into()])]),
            chars: Box::from([CharStyle::new(0)]),
            paragraphs: Box::from([ParagraphStyle::default()]),
            runs: Box::from([(long_text.len() as u64, 0)]),
            para_rows: Box::from([(0, 0)]),
            spans: Box::default(),
            writing: None,
            next_mark: None,
        };
        let story_bytes = crate::package::text_story::encode_story(&story);
        let frame = Frame::box_frame(16., 32.);
        let frame_bytes = crate::package::text_frame::encode_frame(&frame);
        let text_len = long_text.len() as u64;
        let result = TextResult {
            consumed: TextRange::new(0, text_len),
            faces: Box::from([ActualFace { descriptor: FontDescriptor::new(vec!["A".into()]), axes: Box::default(), synthesis: 0, reason: MatchReason::Exact }]),
            fragments: Box::from([ResultFragment {
                source: ResultRef { base: TextRange::new(0, text_len), aux: None },
                origin: [0., 16.],
                tangent: [1., 0.],
                ascent: 16.,
                descent: 4.,
                row: 0,
                region: 0,
            }]),
            clusters: Box::from([ResultCluster {
                fragment: 0,
                source: ResultRef { base: TextRange::new(0, text_len), aux: None },
                primary_face: Some(0),
                bidi_level: 0,
                origin: [0., 16.],
                advance: [10., 0.],
                stops: Box::from([
                    CaretStop { offset: 0, caret: [0., 16.], affinity: CaretAffinity::Downstream },
                    CaretStop { offset: text_len, caret: [10., 16.], affinity: CaretAffinity::Upstream },
                ]),
            }]),
            playback: TextPlayback {
                stamp: ResultStamp { mode: ResultMode::Native, composer: "capy/1".into(), shaper: "test/1".into(), unicode: "".into(), data_hash: None },
                outlines: Box::from([TextOutline {
                    rule: FillRule::NonZero,
                    contours: std::sync::Arc::from([OutlineContour {
                        start: [0., 0.],
                        segments: Box::from([OutlineSegment::Line([1., 0.]), OutlineSegment::Line([0., 1.])]),
                    }]),
                }]),
                instances: Box::from([ResultInstance {
                    outline: 0,
                    glyph: None,
                    cluster: Some(0),
                    transform: crate::authored::Affine64::default(),
                }]),
                ink: Box::from([ResultDraw::Shape {
                    coverage: Box::from([CoverageRef::Instance(0)]),
                    paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
                }]),
                silhouette: Box::from([CoverageRef::Instance(0)]),
            },
            fit: 1.,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        let result_bytes = crate::package::text_result::encode_result(&result);
        let media_img = image(SourceChannels::Rgba, SampleDepth::U8, ColorProfile::Builtin(RgbSpace::Srgb), false);
        let mut group = GroupItem::new(ItemId(1));
        group.placement = crate::authored::Affine64([1., 0., 0., 1., 4., 2.]);
        group.clip = Some(Arc::new(((*tri).clone(), FillRule::EvenOdd)));
        group.opacity = 0.8;
        group.steps = Some(Arc::new(StepList::new(vec![
            StepEntry::Map { op: Arc::new(StepOp::Affine(crate::authored::Affine64([1., 0., 0., 1., 1., 0.]))), unknown: None },
            StepEntry::Contents { unknown: None },
        ])));
        let mut text_item = TextItem::new(ItemId(3), 0, 1, frame_bytes.into());
        text_item.media = Box::from([2]);
        text_item.links = Box::from([ItemId(2)]);
        let text_chunks = VectorObject::from_records(vec![
            Record::Group(group),
            Record::Path(clipped),
            Record::Text(Box::new(text_item)),
            Record::End,
        ]).chunks().to_vec();
        let text_vec = VectorObject::with_slots(text_chunks, Arc::from([
            Slot::TextStory(Resource::from(story_bytes)),
            Slot::TextResult(Resource::from(result_bytes)),
            Slot::Image(media_img),
        ])).with_captured_fallback(image(SourceChannels::Rgba, SampleDepth::U8, ColorProfile::Builtin(RgbSpace::Srgb), false), crate::authored::Affine64::default()).unwrap();
        let text_vec = layers.vectors.insert(PortableId::random(), text_vec).unwrap();
        occurrence(&mut layers, OccurrenceContent::Vector(text_vec), "Text and group");
    }
    let selection = layers.selections.insert(PortableId::random(), SavedSelection {selection:Selection::pixels(Arc::new(SelectionPixels::new([8,1], [0,0,8,1], vec![0x43214321]).unwrap()))}).unwrap();
    occurrence(&mut layers, OccurrenceContent::Selection(selection), "Packed coverage");
    {
        use crate::authored::{ImportDocumentExtras, ImportNoteRecord, ImportReportItem, ImportReportKind, ImportReportRecord, ImportStyleKind};
        let noted = layers.occurrences.iter().next().unwrap();
        let report = ImportReportRecord {
            composition: layers.root,
            source_name: "Sweep.psd".into(),
            items: vec![
                ImportReportItem {
                    kind: ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow },
                    occurrence_id: Some(noted.1),
                    layer_name: Some("Title".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::TextAsPixels,
                    occurrence_id: Some(noted.1),
                    layer_name: Some("Title".into()),
                    hidden: true,
                    fonts: vec!["Inter".into()],
                },
            ],
            extras: ImportDocumentExtras { layer_comps: 1, paths: 1, ..Default::default() },
            has_saved_composite: true,
        };
        layers.import_reports.insert(PortableId::random(), report).unwrap();
        layers.import_notes.insert(
            PortableId::random(),
            ImportNoteRecord {
                occurrence: noted.0,
                items: vec![ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow }],
            },
        ).unwrap();
    }
    save(&directory.join("newer"), "layers.capy", &layers);

    for (n, depth) in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32].into_iter().enumerate() {
        let mut artwork = Artwork::new([16;2]).unwrap();
        if n == 0 { artwork.metadata = Arc::new(PhotoMetadata {xmp:Some(Resource::from(format!("<xmp>{}</xmp>", "sweep".repeat(32)).into_bytes())), ..Default::default()}); }
        let composition = artwork.compositions.get_mut(artwork.root).unwrap();
        composition.color = DocumentColor {space:RgbSpace::ALL[n], depth};
        composition.blend = crate::BlendSpace::ALL[n % 2].for_depth(depth);
        composition.resolution = Some(crate::ImageResolution {unit:[crate::ResolutionUnit::Inch,crate::ResolutionUnit::Centimetre,crate::ResolutionUnit::Metre][n % 3], density:[[300,1];2]});
        let output = artwork.outputs.get_mut(artwork.default_output).unwrap();
        let mut proof = ProofRecipe::new("Sweep proof".into(), ColorProfile::Builtin(RgbSpace::ALL[n]));
        if n == 0 { proof.profile = ColorProfile::Icc(Resource::from((0..256).map(|n| n as u8).collect::<Vec<_>>().repeat(4))); }
        proof.conversion.intent = [RenderingIntent::Perceptual, RenderingIntent::RelativeColorimetric, RenderingIntent::Saturation, RenderingIntent::AbsoluteColorimetric][n];
        proof.conversion.black_point_compensation = n % 2 == 0;
        proof.simulate_paper = n % 2 != 0;
        output.proof = Some(proof);
        output.sdr = SdrRendition {exposure:0.5, contrast:1.25, headroom:3., highlight_color:0.5, balance:0.25};
        save(directory, &format!("document-{n}.capy"), &artwork);
    }
}

fn collect(value: &Value, records: &mut Vec<Value>) {
    match value {
        Value::Object(fields) => {
            if fields.get("type").and_then(Value::as_str).is_some_and(|kind| registry::descriptor(kind).is_some()) { records.push(value.clone()); }
            for value in fields.values() { collect(value, records); }
        },
        Value::Array(values) => for value in values { collect(value, records); },
        _ => {},
    }
}

fn inputs(directory: &Path, records: &mut Vec<Value>, kinds: &mut BTreeSet<u64>, tags: &mut BTreeSet<u64>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { inputs(&path, records, kinds, tags); }
        else if path.extension().is_some_and(|extension| extension == "capy") {
            if path.file_name().unwrap() == "unsupported-pass-through.capy" { continue; }
            let bytes = std::fs::read(&path).unwrap();
            let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
            let value: Value = serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
            collect(&value, records);
            let artwork = editable(bytes);
            for resource in &prepare(&artwork, false).resources().entries {
                if resource.record["type"] != "capy.vector-items/1" { continue; }
                let encoded = resource.payload.encoded().unwrap();
                let raw = match encoded.encoding {
                    ResourceEncoding::Raw => encoded.bytes.to_vec(),
                    ResourceEncoding::Lz4 => lz4_flex::block::decompress(&encoded.bytes, resource.record["data"]["decoded_bytes"].as_str().unwrap().parse().unwrap()).unwrap(),
                    ResourceEncoding::Deflate => crate::package::archive::inflate(&encoded.bytes, resource.record["data"]["decoded_bytes"].as_str().unwrap().parse().unwrap(), true).unwrap(),
                };
                let (found_kinds, found_tags) = vector_records::item_words(&raw).unwrap();
                kinds.extend(found_kinds); tags.extend(found_tags);
            }
        } else if path.parent().unwrap().file_name().is_some_and(|name| name == "generations") {
            collect(&serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(), records);
        }
    }
}

pub(super) fn check(directory: &Path) {
    let (mut records, mut kinds, mut tags) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    inputs(&directory.join("codec"), &mut records, &mut kinds, &mut tags);
    let mut private = Vec::new();
    inputs(&directory.join("sessions"), &mut private, &mut BTreeSet::new(), &mut BTreeSet::new());
    let mut missing = Vec::new();
    for descriptor in registry::RECORDS {
        let source = if descriptor.type_id == "capy.wgsl/1" { &private } else { &records };
        let values: Vec<_> = source.iter().filter(|record| record["type"] == descriptor.type_id).map(|record| &record["data"]).collect();
        assert!(!values.is_empty(), "missing record kind: {}", descriptor.type_id);
        for field in descriptor.data_fields {
            if matches!((descriptor.type_id, *field), ("capy.paint-source/2", "color_mode") | ("capy.coverage-source/2", "material") | ("capy.lut3d/1", "title")) { continue; }
            let present = if (descriptor.type_id, *field) == ("capy.effect/2", "program") {
                private.iter().any(|record| record["type"] == descriptor.type_id && record["data"].get(*field).is_some())
            } else { values.iter().any(|value| value.get(*field).is_some()) };
            if !present { missing.push(format!("{}.{field}", descriptor.type_id)); }
        }
    }
    assert!(missing.is_empty(), "missing record fields: {missing:?}");
    for (catalog, texture) in [(crate::bundled_effect_catalog(), false), (crate::bundled_texture_catalog(), true)] {
        for definition in catalog.filters() {
            let program = definition.program();
            let mut applications = Vec::new();
            fn find<'a>(value: &'a Value, id: &str, texture: bool, applications: &mut Vec<&'a Value>) {
                let application = if texture && value["kind"] == "texture" { Some(&value["value"]) }
                    else if !texture && value["type"] == "capy.effect/2" { Some(&value["data"]) } else { None };
                if let Some(application) = application
                    && application.get("builtin").and_then(Value::as_str) == Some(id)
                    && let Some(values) = application.get("values") { applications.push(values); }
                match value { Value::Object(values) => for value in values.values() { find(value, id, texture, applications); }, Value::Array(values) => for value in values { find(value, id, texture, applications); }, _ => {} }
            }
            for record in &records { find(record, definition.id(), texture, &mut applications); }
            assert!(!applications.is_empty(), "missing builtin: {}", definition.id());
            let defaults = EffectInstance::new(program.clone());
            let defaults = effect_records::encode_values(&program, &defaults.values, &mut resources::ResourceInventory::default()).unwrap();
            for parameter in program.parameters.iter() {
                assert!(applications.iter().any(|values| values.get(parameter.key.as_ref()).is_some_and(|value| value != &defaults[parameter.key.as_ref()])), "missing non-default parameter: {}.{}", definition.id(), parameter.key);
                if let EffectParameterKind::Choice {options} = &parameter.kind {
                    for option in options.iter() {
                        assert!(applications.iter().any(|values| values[parameter.key.as_ref()]["value"] == option.value()), "missing choice: {}.{}={}", definition.id(), parameter.key, option.value());
                    }
                }
                if parameter.kind == EffectParameterKind::Gradient {
                    for space in ColorMixSpace::GRADIENT_ALL {
                        assert!(applications.iter().any(|values| values[parameter.key.as_ref()]["value"]["interpolation"] == wire::encode_mix_space(space).unwrap()), "missing gradient interpolation: {}.{}={space:?}", definition.id(), parameter.key);
                    }
                }
            }
        }
    }
    let mut seen: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut add = |label, value: Value| { seen.entry(label).or_default().insert(value.to_string()); };
    fn textures(value: &Value, form: &str) -> bool {
        if value["kind"] == "texture" && value["value"].get(form).is_some() { return true; }
        match value { Value::Object(values) => values.values().any(|v| textures(v, form)), Value::Array(values) => values.iter().any(|v| textures(v, form)), _ => false }
    }
    for form in ["image", "none"] { assert!(records.iter().any(|v| textures(v, form)), "missing {form} texture"); }
    for record in &records {
        let data = &record["data"];
        match record["type"].as_str().unwrap() {
            "capy.occurrence/3" => {
                add("layer blend", data.get("blend").cloned().unwrap_or_else(|| wire::encode_layer_blend(crate::LayerBlend::Normal)));
                if let Some(value) = data.get("color_reduction") { add("color reduction", value.clone()); }
                if let Some(value) = data.get("position_locked") { add("position locked", value.clone()); }
                if let Some(value) = data.get("pixels_locked") { add("pixels locked", value.clone()); }
                if let Some(value) = data.get("attachment") { add("attachment", value.clone()); }
            },
            "capy.paint-source/2" => {
                if let Some(base) = data.get("base") { add("paint base policy", base.get("policy").cloned().unwrap_or(json!("source_profile"))); }
            },
            "capy.composition/2" => {
                let color = wire::parse_document_color(data.get("color").unwrap_or(&json!({}))).unwrap();
                add("composition profile", wire::encode_rgb_space(color.space)); add("composition depth", wire::encode_depth(color.depth));
                add("blend space", data.get("blend").cloned().unwrap_or_else(|| wire::encode_blend_space(crate::BlendSpace::Linear)));
                if let Some(resolution) = data.get("resolution") { add("resolution unit", resolution["unit"].clone()); }
            },
            "capy.image/1" => {
                let interpretation = &data["interpretation"];
                add("source channels", interpretation["channels"].clone()); add("source depth", interpretation["depth"].clone());
                if let Some(profile) = interpretation["profile"].get("builtin") { add("source profile", profile.clone()); }
                if interpretation["profile_assumed"] == true { add("assumed profile", json!(true)); }
            },
            "capy.image-object/1" => add("image interpolation", data.get("interpolation").cloned().unwrap_or(json!("linear"))),
            "capy.output/2" => if let Some(proof) = data.get("proof") { add("proof intent", proof.get("intent").cloned().unwrap_or_else(|| wire::encode_intent(RenderingIntent::RelativeColorimetric))); },
            "capy.guides/1" => if let Some(rulers) = data["rulers"].as_array() { for ruler in rulers { add("ruler geometry", ruler["geometry"]["kind"].clone()); } },
            "capy.selection/1" => for kind in ["pixels", "contours"] { if data["shape"].get(kind).is_some() { add("selection shape", json!(kind)); } },
            "capy.selection-coverage/1" => add("selection depth", data["depth"].clone()),
            _ => {},
        }
    }
    let require = |label: &str, value: Value| assert!(seen.get(label).is_some_and(|values| values.contains(&value.to_string())), "missing {label}: {value}");
    for blend in crate::LayerBlend::ALL { require("layer blend", wire::encode_layer_blend(blend)); }
    for value in ["clip","effect"] { require("attachment", json!(value)); }
    for value in reductions() { require("color reduction", serde_json::to_value(value).unwrap()); }
    for space in RgbSpace::ALL { require("composition profile", wire::encode_rgb_space(space)); require("source profile", wire::encode_rgb_space(space)); }
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] { require("composition depth", wire::encode_depth(depth)); require("source depth", wire::encode_depth(depth)); }
    for space in crate::BlendSpace::ALL { require("blend space", wire::encode_blend_space(space)); }
    for unit in [crate::ResolutionUnit::Inch,crate::ResolutionUnit::Centimetre,crate::ResolutionUnit::Metre] { require("resolution unit", wire::encode_resolution(crate::ImageResolution {unit,density:[[300,1];2]}).unwrap()["unit"].clone()); }
    for intent in [RenderingIntent::Perceptual,RenderingIntent::RelativeColorimetric,RenderingIntent::Saturation,RenderingIntent::AbsoluteColorimetric] { require("proof intent", wire::encode_intent(intent)); }
    for value in ["gray","gray_alpha","rgb","rgba","cmyk"] { require("source channels", json!(value)); }
    for (label, values) in [("image interpolation", ["linear","nearest"]),("paint base policy",["source_profile","working_pixels"]),("selection shape",["pixels","contours"]),("selection depth",["u4","u8"])] { for value in values { require(label, json!(value)); } }
    for value in ["straight","parallel","radial"] { require("ruler geometry", json!(value)); }
    require("assumed profile", json!(true));
    for number in vector_records::KINDS { assert!(kinds.contains(&number.word), "missing vector kind: {}", number.name); }
    for number in vector_records::TAGS { assert!(tags.contains(&number.word), "missing vector tag: {}", number.name); }
}
