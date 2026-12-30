use super::*;
use crate::svg_export::{SvgExportReport, SvgShapeReason, SvgTextMode, inspect_svg_text, write_svg};
use crate::{NativeHost, Renderer, export::ExportTask};
use layer_core::authored::{
    Affine64, Image,
    text::{
        ActualFace, BalloonBody, BalloonBodyKind, BalloonRecipe, CaretAffinity, CaretStop,
        CharStyle, CoverageRef, DigitStyle, Emphasis, EmphasisKind, EmphasisSide, FaceHint,
        FamilyClass, FitAdjust, FitSpan, FontDescriptor, FontSlant, Frame, Kerning, Length,
        MatchReason, OpticalSize, OutlineContour, OutlineSegment, OverlapMode, ParagraphStyle,
        PathAlign, PenSpan, ReadingPair, ReadingSpan, Region, ResultCluster, ResultDraw,
        ResultFragment, ResultInstance, ResultMode, ResultRef, ResultStamp, Span, SpanBody,
        StepEntry, StepList, StepOp, Story, Tag4, TextAlign, TextCase, TextDirection, TextOutline,
        TextPlayback, TextPosition, TextRange, TextResult, TreatmentSpan, TreatmentTransform,
        UnderlineSide, UprightMode, UprightSpan, WritingMode,
    },
    vector::{
        Anchor, Fill, FillRule, ItemId, Join, Paint, PaintEntry, PathGeometry, PathItem, Record,
        Stroke, Style, Subpath, VectorObject, map::PlaneMap,
    },
};
use layer_core::color::{RgbColor, RgbSpace, source::rgba8_source};
use layer_core::{BlendSpace, Document, DocumentNames, Editor};
use layer_render_wgpu::WgpuRasterizer;
use layer_ui::{
    CommandId, ExportDraftAction, ExportFormat, ExportRecipe, Localizer, UiAction, UiLanguage,
    UiSession, format_svg_export_changes,
};
use std::io::Cursor;
use std::sync::Arc;

fn paint(rgba: [f32; 4]) -> Paint {
    Paint::color(RgbColor::new(RgbSpace::Srgb, rgba).unwrap())
}

fn rect_outline(x0: f32, y0: f32, x1: f32, y1: f32) -> TextOutline {
    TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [x0, y0],
            segments: vec![
                OutlineSegment::Line([x1, y0]),
                OutlineSegment::Line([x1, y1]),
                OutlineSegment::Line([x0, y1]),
                OutlineSegment::Line([x0, y0]),
            ]
            .into(),
        }]
        .into(),
    }
}

#[expect(clippy::too_many_arguments, reason = "Test fixture builder takes story, frame and result parts directly")]
fn make_simple_text(
    words: &str,
    font_name: &str,
    class: FamilyClass,
    style: CharStyle,
    para: ParagraphStyle,
    writing: WritingMode,
    frame: Frame,
    fragments: Vec<ResultFragment>,
    clusters: Vec<ResultCluster>,
    outlines: Vec<TextOutline>,
    instances: Vec<ResultInstance>,
    ink: Vec<ResultDraw>,
) -> (Story, Frame, TextResult) {
    let mut font = FontDescriptor::new(vec![Arc::from(font_name)]);
    font.weight = Some(700.0);
    font.slant = Some(FontSlant::Italic);
    font.digest = Some([1; 32]);
    font.face = Some(0);
    let mut story = Story::plain(words, font.clone(), style, para, writing).unwrap();
    story.runs = vec![(words.len() as u64, 0)].into();
    let silhouette: Vec<CoverageRef> = (0..instances.len()).map(|i| CoverageRef::Instance(i as u64)).collect();
    let result = TextResult {
        consumed: TextRange { start: 0, len: words.len() as u64 },
        faces: vec![ActualFace {
            descriptor: font,
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: fragments.into(),
        clusters: clusters.into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::Native,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: outlines.into(),
            instances: instances.into(),
            ink: ink.into(),
            silhouette: silhouette.into(),
        },
        fit: 1.0,
        hints: vec![FaceHint {
            digest: [1; 32],
            face: 0,
            axes: Box::default(),
            class,
            x_height: Some(0.5),
            scripts: Box::default(),
        }]
        .into(),
        unknown_ignorable: Default::default(),
    };
    (story, frame, result)
}

fn export_doc_svg_and_png(
    doc: Document,
    mode: SvgTextMode,
) -> (String, SvgExportReport, Vec<u8>) {
    let extent = doc.composition().size;
    let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
    *host.session = UiSession::new(Renderer(Some(gpu.into())), doc, extent, layer_ui::Platform::Mac).unwrap();
    host.session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let request = host.session.state().requests.last().unwrap().id;
    let mut task = ExportTask::capture(&host.session, request, "Text.capy", RgbSpace::Srgb).unwrap();

    let svg_recipe = ExportRecipe::web_share()
        .draft_canonical(ExportDraftAction::Format(ExportFormat::Svg))
        .recipe
        .draft_canonical(ExportDraftAction::SvgText(mode))
        .recipe;
    let export_doc = host.session.capture_project_export(request).unwrap();
    let snap_gpu = crate::tasks::gpu(&host.session).unwrap().snapshot_gpu();
    let mut snap_renderer = snap_gpu.capture(export_doc.capture.clone(), Default::default()).unwrap();
    snap_renderer.set_output_extent(extent).unwrap();
    let inspect_report = inspect_svg_text(snap_renderer.scene().view(), mode);
    let mut svg_bytes = Vec::new();
    let (_, report) = write_svg(&mut snap_renderer, &mut svg_bytes, &svg_recipe).unwrap();
    assert_eq!(report, inspect_report, "preflight inspect report must match export report");
    let worker_out = pollster::block_on(crate::export_worker::export_svg(
        &snap_gpu,
        export_doc.capture,
        svg_recipe,
        Default::default(),
        |bytes| async move { crate::export_worker::job(bytes).map_err(ColorFeatureError::from) },
        || std::future::ready(()),
    ))
    .unwrap();
    assert_eq!(worker_out.bytes, svg_bytes, "browser worker SVG must match native SVG");
    assert_eq!(worker_out.svg_report.as_ref(), Some(&report), "browser worker SVG must return the report");

    let png_recipe = ExportRecipe::web_share();
    task.configure(png_recipe).unwrap();
    let mut png_bytes = Cursor::new(Vec::new());
    task.write(&mut png_bytes, Default::default()).unwrap();
    host.session.complete_document_request(request, Ok(false)).unwrap();
    (String::from_utf8(svg_bytes).unwrap(), report, png_bytes.into_inner())
}

fn parse_usvg(svg: &str) -> resvg::usvg::Tree {
    resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default())
        .unwrap_or_else(|e| panic!("SVG failed usvg parse: {e}\n{svg}"))
}

fn render_usvg_pixmap(svg: &str, width: u32, height: u32) -> resvg::tiny_skia::Pixmap {
    use resvg::tiny_skia::{Pixmap, PixmapPaint, Transform};
    use resvg::usvg;

    let tree = parse_usvg(svg);
    let mut pixmap = Pixmap::new(width, height).unwrap();
    fn draw_group(group: &usvg::Group, root_tx: Transform, parent_tx: Transform, pix: &mut resvg::tiny_skia::PixmapMut) {
        for node in group.children() {
            match node {
                usvg::Node::Image(img) if img.is_visible() => {
                    if let usvg::ImageKind::PNG(data) = img.kind() {
                        let decoded = Pixmap::decode_png(data).unwrap();
                        let tx = root_tx.pre_concat(img.abs_transform());
                        pix.draw_pixmap(0, 0, decoded.as_ref(), &PixmapPaint::default(), tx, None);
                    }
                }
                usvg::Node::Group(sub) => {
                    draw_group(sub, root_tx, parent_tx.pre_concat(sub.transform()), pix);
                }
                _ => {
                    if let Some(bbox) = node.abs_layer_bounding_box() {
                        let tx = root_tx.pre_concat(parent_tx).pre_translate(bbox.x(), bbox.y());
                        resvg::render_node(node, tx, pix);
                    }
                }
            }
        }
    }
    let sx = width as f32 / tree.size().width();
    let sy = height as f32 / tree.size().height();
    draw_group(tree.root(), Transform::from_scale(sx, sy), Transform::identity(), &mut pixmap.as_mut());
    pixmap
}

fn doc_with_vector(extent: [u32; 2], layer_name: &str, obj: VectorObject) -> Document {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    crate::test_support::composition_mut(&mut doc).blend = BlendSpace::Perceptual;
    doc.set_paper_relief(0.0);
    let mut editor = Editor::new(doc);
    let (_, edit) = editor.document().create_vector_layer_edit(layer_name, obj, None, 0).unwrap();
    editor.perform(edit).unwrap();
    editor.document().clone()
}

fn plain_frag(start: u64, len: u64, x: f64, y: f64, row: u64) -> ResultFragment {
    ResultFragment {
        source: ResultRef { base: TextRange { start, len }, aux: None },
        origin: [x, y],
        tangent: [1.0, 0.0],
        ascent: 18.0,
        descent: 4.0,
        row,
        region: 0,
    }
}

fn plain_cluster(frag: u64, start: u64, len: u64, x: f64, y: f64, adv: f64, bidi: u8) -> ResultCluster {
    ResultCluster {
        fragment: frag,
        source: ResultRef { base: TextRange { start, len }, aux: None },
        primary_face: Some(0),
        bidi_level: bidi,
        origin: [x, y],
        advance: [adv, 0.0],
        stops: vec![
            CaretStop { offset: start, caret: [x, y], affinity: CaretAffinity::Downstream },
            CaretStop { offset: start + len, caret: [x + adv, y], affinity: CaretAffinity::Upstream },
        ]
        .into(),
    }
}

#[test]
fn svg_text_saving_table_rows_parse_and_preserve_live_text_features() {
    let mut style = CharStyle::new(0);
    style.size = Some(24.0);
    style.tracking = Some(Length::px(1.5));
    style.decoration = Some(1);
    style.paint = Some(Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: paint([0.1, 0.2, 0.8, 1.0]),
        unknown: None,
    })])));

    let (st_plain, fr_plain, res_plain) = make_simple_text(
        "Hello",
        "Merriweather",
        FamilyClass::Serif,
        style.clone(),
        ParagraphStyle { alignment: Some(TextAlign::Center), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 5, 20.0, 40.0, 0)],
        vec![plain_cluster(0, 0, 5, 20.0, 40.0, 60.0, 0)],
        vec![rect_outline(20., 22., 80., 40.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: style.paint.clone().unwrap(),
        }],
    );
    let (obj_plain, _) = VectorObject::default().with_text(&st_plain, &fr_plain, &res_plain, &[], Affine64::default()).unwrap();
    let (svg_plain, rep_plain, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "Title", obj_plain), SvgTextMode::KeepText);
    parse_usvg(&svg_plain);
    assert!(rep_plain.became_shapes.is_empty(), "plain text must stay text: {rep_plain:?}");
    assert!(svg_plain.contains("font-family=\"&apos;Merriweather&apos;, serif\""), "chosen font + generic fallback:\n{svg_plain}");
    assert!(svg_plain.contains("letter-spacing=\"1.5\""), "tracking:\n{svg_plain}");
    assert!(svg_plain.contains("fill=\"#1a33cc\""), "color:\n{svg_plain}");
    assert!(svg_plain.contains(">Hello</tspan>"), "words preserved:\n{svg_plain}");

    let (st_box, fr_box, res_box) = make_simple_text(
        "Line 1\nLine 2",
        "Inter",
        FamilyClass::Sans,
        style.clone(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::box_frame(120.0, 60.0),
        vec![plain_frag(0, 6, 10.0, 24.0, 0), plain_frag(7, 6, 10.0, 48.0, 1)],
        vec![
            plain_cluster(0, 0, 6, 10.0, 24.0, 60.0, 0),
            plain_cluster(1, 7, 6, 10.0, 48.0, 60.0, 0),
        ],
        vec![rect_outline(10., 10., 70., 24.), rect_outline(10., 34., 70., 48.)],
        vec![
            ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() },
            ResultInstance { outline: 1, glyph: None, cluster: Some(1), transform: Affine64::default() },
        ],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
            paints: style.paint.clone().unwrap(),
        }],
    );
    let (obj_box, _) = VectorObject::default().with_text(&st_box, &fr_box, &res_box, &[], Affine64::default()).unwrap();
    let (svg_box, rep_box, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "Box", obj_box), SvgTextMode::KeepText);
    parse_usvg(&svg_box);
    assert!(rep_box.became_shapes.is_empty());
    assert!(svg_box.contains("data-capy-frame=\"box\""), "box area mark:\n{svg_box}");
    assert!(svg_box.contains("shape-inside:url(#capy-area-"), "Inkscape/Capy area ref:\n{svg_box}");
    assert!(svg_box.contains("<tspan x=\"10\" y=\"24\">") && svg_box.contains("<tspan x=\"10\" y=\"48\">"), "one placed tspan per line:\n{svg_box}");

    let balloon_body = BalloonBody {
        key: 1,
        frame: [8.0, 8.0, 140.0, 72.0],
        rotation: 0.0,
        pin: [78.0, 44.0],
        scale: 1.0,
        kind: BalloonBodyKind::Ellipse,
    };
    let (balloon_geom, _) = balloon_body.outline().unwrap();
    let balloon_geom = Arc::new(balloon_geom);
    let mut balloon_path = PathItem::new(
        ItemId(10),
        balloon_geom.clone(),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([1., 1., 1., 1.]), unknown: None })])),
    );
    balloon_path.balloon = Some(Arc::new(BalloonRecipe {
        next_key: 2,
        bodies: vec![balloon_body].into(),
        tails: Box::default(),
    }));
    let area_frame = Frame::area(vec![Region {
        operands: vec![Operand::Owned {
            geometry: balloon_geom,
            rule: FillRule::NonZero,
            transform: Affine64::default(),
        }]
        .into(),
        padding: layer_core::authored::text::Padding::Disk(6.0),
    }]);
    let (st_area, fr_area, res_area) = make_simple_text(
        "Pop!",
        "Inter",
        FamilyClass::Sans,
        style.clone(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        area_frame,
        vec![plain_frag(0, 4, 40.0, 48.0, 0)],
        vec![plain_cluster(0, 0, 4, 40.0, 48.0, 40.0, 0)],
        vec![rect_outline(40., 30., 80., 48.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: style.paint.clone().unwrap() }],
    );
    let obj_area = VectorObject::from_records(vec![Record::Path(balloon_path)]);
    let (obj_area, _) = obj_area.with_text(&st_area, &fr_area, &res_area, &[], Affine64::default()).unwrap();
    let (svg_area, rep_area, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "Balloon", obj_area), SvgTextMode::KeepText);
    parse_usvg(&svg_area);
    assert!(rep_area.became_shapes.is_empty());
    assert!(svg_area.contains("data-capy-frame=\"area\""), "balloon area mark:\n{svg_area}");
    assert!(svg_area.contains("shape-inside:url(#capy-area-"), "linked balloon outline ref:\n{svg_area}");

    let curve = Arc::new(
        PathGeometry::new(vec![Subpath::new(&[Anchor::corner([10., 60.]), Anchor::corner([150., 20.])], false)]).unwrap(),
    );
    let mut path_frame = Frame::path(curve);
    path_frame.start = Some(Length::fraction(0.25));
    path_frame.path_flags = Some(1);
    path_frame.path_align = Some(PathAlign::Center);
    let (st_path, fr_path, res_path) = make_simple_text(
        "Curve",
        "Inter",
        FamilyClass::Sans,
        style.clone(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        path_frame,
        vec![plain_frag(0, 5, 10.0, 60.0, 0)],
        vec![plain_cluster(0, 0, 5, 10.0, 60.0, 60.0, 0)],
        vec![rect_outline(20., 30., 90., 50.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: style.paint.clone().unwrap() }],
    );
    let (obj_path, _) = VectorObject::default().with_text(&st_path, &fr_path, &res_path, &[], Affine64::default()).unwrap();
    let (svg_path, rep_path, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "OnPath", obj_path), SvgTextMode::KeepText);
    parse_usvg(&svg_path);
    assert!(rep_path.became_shapes.is_empty());
    assert!(svg_path.contains("<textPath href=\"#capy-path-"), "real textPath:\n{svg_path}");
    assert!(svg_path.contains("startOffset=\"25%\""), "startOffset:\n{svg_path}");
    assert!(svg_path.contains("side=\"right\""), "side:\n{svg_path}");

    let (mut st_moved, fr_moved, res_moved) = make_simple_text(
        "AB",
        "Inter",
        FamilyClass::Sans,
        style.clone(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 2, 10.0, 40.0, 0)],
        vec![
            plain_cluster(0, 0, 1, 10.0, 40.0, 14.0, 0),
            plain_cluster(0, 1, 1, 35.0, 52.0, 14.0, 0),
        ],
        vec![rect_outline(10., 22., 24., 40.), rect_outline(35., 34., 49., 52.)],
        vec![
            ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() },
            ResultInstance { outline: 1, glyph: None, cluster: Some(1), transform: Affine64::default() },
        ],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
            paints: style.paint.clone().unwrap(),
        }],
    );
    st_moved.next_mark = Some(2);
    st_moved.spans = vec![Span {
        mark: 1,
        range: TextRange { start: 1, len: 1 },
        body: SpanBody::Treatment(Box::new(TreatmentSpan {
            transform: Some(TreatmentTransform {
                scale_inline: 1.0,
                scale_descent: 1.0,
                shear: 0.0,
                turn: std::f64::consts::FRAC_PI_6,
            }),
            ..Default::default()
        })),
    }]
    .into();
    let (obj_moved, _) = VectorObject::default().with_text(&st_moved, &fr_moved, &res_moved, &[], Affine64::default()).unwrap();
    let (svg_moved, rep_moved, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "Moved", obj_moved), SvgTextMode::KeepText);
    parse_usvg(&svg_moved);
    assert!(rep_moved.became_shapes.is_empty());
    assert!(svg_moved.contains("x=\"10 35\" y=\"40 52\""), "per-letter positions:\n{svg_moved}");
    assert!(svg_moved.contains("rotate=\"0 30\""), "per-letter turn:\n{svg_moved}");

    let (st_vert, fr_vert, res_vert) = make_simple_text(
        "縦書",
        "Noto Serif JP",
        FamilyClass::Serif,
        CharStyle { orientation: Some(GlyphOrientation::Upright), ..style.clone() },
        ParagraphStyle::default(),
        WritingMode::VerticalRl,
        Frame::point(),
        vec![plain_frag(0, "縦書".len() as u64, 80.0, 20.0, 0)],
        vec![plain_cluster(0, 0, "縦書".len() as u64, 80.0, 20.0, 0.0, 0)],
        vec![rect_outline(68., 20., 92., 68.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: style.paint.clone().unwrap() }],
    );
    let (obj_vert, _) = VectorObject::default().with_text(&st_vert, &fr_vert, &res_vert, &[], Affine64::default()).unwrap();
    let (svg_vert, rep_vert, _) = export_doc_svg_and_png(doc_with_vector([120, 120], "Vertical", obj_vert), SvgTextMode::KeepText);
    parse_usvg(&svg_vert);
    assert!(rep_vert.became_shapes.is_empty());
    assert!(svg_vert.contains("writing-mode=\"vertical-rl\""), "vertical writing-mode:\n{svg_vert}");
    assert!(svg_vert.contains("text-orientation:upright"), "upright orientation:\n{svg_vert}");

    let arabic = "سلام";
    let (st_rtl, fr_rtl, res_rtl) = make_simple_text(
        arabic,
        "Noto Naskh Arabic",
        FamilyClass::Serif,
        style.clone(),
        ParagraphStyle { direction: Some(TextDirection::Rtl), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, arabic.len() as u64, 120.0, 48.0, 0)],
        vec![plain_cluster(0, 0, arabic.len() as u64, 120.0, 48.0, -50.0, 1)],
        vec![rect_outline(70., 30., 120., 48.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: style.paint.clone().unwrap() }],
    );
    let (obj_rtl, _) = VectorObject::default().with_text(&st_rtl, &fr_rtl, &res_rtl, &[], Affine64::default()).unwrap();
    let (svg_rtl, rep_rtl, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "Arabic", obj_rtl), SvgTextMode::KeepText);
    parse_usvg(&svg_rtl);
    assert!(rep_rtl.became_shapes.is_empty());
    assert!(svg_rtl.contains("direction=\"rtl\" unicode-bidi=\"embed\""), "RTL attrs:\n{svg_rtl}");

    let emoji_img = Image::new(rgba8_source([8, 8], |_, _| [255, 200, 20, 255]));
    let (st_em, fr_em, res_em) = make_simple_text(
        "Hi!",
        "Inter",
        FamilyClass::Sans,
        style.clone(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 3, 12.0, 40.0, 0)],
        vec![
            plain_cluster(0, 0, 2, 12.0, 40.0, 24.0, 0),
            plain_cluster(0, 2, 1, 36.0, 40.0, 16.0, 0),
        ],
        vec![rect_outline(12., 22., 36., 40.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![
            ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: style.paint.clone().unwrap() },
            ResultDraw::Image {
                media_key: 0,
                transform: Affine64([2.0, 0.0, 0.0, 2.0, 40.0, 24.0]),
                sampling: layer_core::authored::text::ImageSampling::Linear,
                cluster: Some(1),
                glyph: None,
            },
        ],
    );
    let (obj_em, _) = VectorObject::default()
        .with_text(&st_em, &fr_em, &res_em, &[emoji_img], Affine64::default())
        .unwrap();
    let (svg_em, rep_em, _) = export_doc_svg_and_png(doc_with_vector([120, 80], "Emoji", obj_em), SvgTextMode::KeepText);
    parse_usvg(&svg_em);
    assert!(rep_em.became_shapes.is_empty());
    assert!(svg_em.contains("<text"), "text stays text beside emoji:\n{svg_em}");
    assert!(svg_em.contains("<image x=\"0\" y=\"0\" width=\"8\" height=\"8\"") && svg_em.contains("data:image/png;base64,"), "emoji exported as embedded picture:\n{svg_em}");
}

#[test]
fn svg_text_fallback_reasons_escaping_and_as_shapes_match_renderer() {
    let base_paint = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: paint([0.15, 0.45, 0.85, 1.0]),
        unknown: None,
    })]));
    let base_style = CharStyle { size: Some(28.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) };

    let make_basic = |words: &str, style: CharStyle| {
        make_simple_text(
            words,
            "Inter",
            FamilyClass::Sans,
            style,
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
            Frame::point(),
            vec![plain_frag(0, words.len() as u64, 24.0, 72.0, 0)],
            vec![plain_cluster(0, 0, words.len() as u64, 24.0, 72.0, 80.0, 0)],
            vec![rect_outline(24., 36., 104., 76.)],
            vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
            vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
        )
    };

    let (st_s, fr_s, res_s) = make_basic("Wide", CharStyle { scale_x: Some(1.5), ..base_style.clone() });
    let (obj_s, _) = VectorObject::default().with_text(&st_s, &fr_s, &res_s, &[], Affine64::default()).unwrap();
    let (svg_s, rep_s, _) = export_doc_svg_and_png(doc_with_vector([160, 120], "Scaled", obj_s), SvgTextMode::KeepText);
    parse_usvg(&svg_s);
    assert!(!svg_s.contains("<text"), "scaled letters become shapes");
    assert_eq!(rep_s.became_shapes.len(), 1);
    assert_eq!(rep_s.became_shapes[0].reason, SvgShapeReason::ScaledOrSlantedLetters);

    let (mut st_ord, fr_ord, res_ord) = make_basic("Order", base_style.clone());
    st_ord.next_mark = Some(2);
    st_ord.spans = vec![Span {
        mark: 1,
        range: TextRange { start: 0, len: 1 },
        body: SpanBody::Treatment(Box::new(TreatmentSpan { order: Some(5), ..Default::default() })),
    }]
    .into();
    let (obj_ord, _) = VectorObject::default().with_text(&st_ord, &fr_ord, &res_ord, &[], Affine64::default()).unwrap();
    let (svg_ord, rep_ord, _) = export_doc_svg_and_png(doc_with_vector([160, 120], "Order", obj_ord), SvgTextMode::KeepText);
    parse_usvg(&svg_ord);
    assert_eq!(rep_ord.became_shapes[0].reason, SvgShapeReason::CustomLetterOrder);

    let (st_sh, fr_sh, res_sh) = make_basic("Halo", base_style.clone());
    let (obj_sh, tid_sh) = VectorObject::default().with_text(&st_sh, &fr_sh, &res_sh, &[], Affine64::default()).unwrap();
    let mut white_outline = Stroke::new(paint([0.95, 0.2, 0.2, 1.0]), 8.0);
    white_outline.join = Join::Round;
    let obj_sh = obj_sh
        .set_item_steps(
            tid_sh,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Paint(PaintEntry::Stroke(white_outline)),
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let (svg_sh, rep_sh, png_sh) = export_doc_svg_and_png(doc_with_vector([160, 120], "Halo", obj_sh.clone()), SvgTextMode::KeepText);
    parse_usvg(&svg_sh);
    assert_eq!(rep_sh.became_shapes[0].reason, SvgShapeReason::SharedOutline);
    assert!(svg_sh.contains("<title>Halo</title>") && svg_sh.contains("aria-label=\"Halo\""), "accessible label:\n{svg_sh}");
    let svg_pix_sh = render_usvg_pixmap(&svg_sh, 160, 120);
    let ref_pix_sh = resvg::tiny_skia::Pixmap::decode_png(&png_sh).unwrap();
    let mean_diff_sh = svg_pix_sh
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ref_pix_sh.data().as_chunks::<4>().0)
        .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
        .sum::<u64>() as f64
        / (160.0 * 120.0);
    assert!(mean_diff_sh < 2.5, "shared outline shapes must match GPU renderer (mean diff {mean_diff_sh:.2})");

    let (st_b, fr_b, res_b) = make_basic("Arch", base_style.clone());
    let (obj_b, tid_b) = VectorObject::default().with_text(&st_b, &fr_b, &res_b, &[], Affine64::default()).unwrap();
    let obj_b = obj_b
        .set_item_steps(
            tid_b,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map {
                    op: Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.4, hd: 0.0, vd: 0.0, rect: [24., 36., 80., 40.] }),
                    unknown: None,
                },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let (svg_b, rep_b, png_b) = export_doc_svg_and_png(doc_with_vector([160, 120], "Arch", obj_b), SvgTextMode::KeepText);
    parse_usvg(&svg_b);
    assert_eq!(rep_b.became_shapes[0].reason, SvgShapeReason::Bend);
    let svg_pix_b = render_usvg_pixmap(&svg_b, 160, 120);
    let ref_pix_b = resvg::tiny_skia::Pixmap::decode_png(&png_b).unwrap();
    let mean_diff_b = svg_pix_b
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ref_pix_b.data().as_chunks::<4>().0)
        .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
        .sum::<u64>() as f64
        / (160.0 * 120.0);
    assert!(mean_diff_b < 2.5, "bent text shapes must match GPU renderer (mean diff {mean_diff_b:.2})");

    let (st_p, fr_p, res_p) = make_basic("Tilt", base_style.clone());
    let (obj_p, tid_p) = VectorObject::default().with_text(&st_p, &fr_p, &res_p, &[], Affine64::default()).unwrap();
    let obj_p = obj_p
        .set_item_steps(
            tid_p,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map {
                    op: Arc::new(StepOp::Perspective {
                        rect: [24., 36., 80., 40.],
                        corners: [[30., 40.], [104., 34.], [110., 80.], [20., 76.]],
                    }),
                    unknown: None,
                },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let (svg_p, rep_p, _) = export_doc_svg_and_png(doc_with_vector([160, 120], "Tilt", obj_p), SvgTextMode::KeepText);
    parse_usvg(&svg_p);
    assert_eq!(rep_p.became_shapes[0].reason, SvgShapeReason::Perspective);

    let (st_as, fr_as, res_as) = make_basic("Plain Shapes", base_style.clone());
    let (obj_as, _) = VectorObject::default().with_text(&st_as, &fr_as, &res_as, &[], Affine64::default()).unwrap();
    let (svg_as, rep_as, png_as) = export_doc_svg_and_png(doc_with_vector([160, 120], "Shapes", obj_as), SvgTextMode::AsShapes);
    parse_usvg(&svg_as);
    assert!(!svg_as.contains("<text"), "AsShapes mode emits paths only");
    assert_eq!(rep_as.became_shapes[0].reason, SvgShapeReason::TextAsShapes);
    assert!(svg_as.contains("<title>Plain Shapes</title>") && svg_as.contains("aria-label=\"Plain Shapes\""));
    let svg_pix_as = render_usvg_pixmap(&svg_as, 160, 120);
    let ref_pix_as = resvg::tiny_skia::Pixmap::decode_png(&png_as).unwrap();
    let mean_diff_as = svg_pix_as
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ref_pix_as.data().as_chunks::<4>().0)
        .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
        .sum::<u64>() as f64
        / (160.0 * 120.0);
    assert!(mean_diff_as < 2.0, "AsShapes export must match GPU renderer (mean diff {mean_diff_as:.2})");

    let hostile = "A & <script>alert(\"x\")</script> 'test'\u{0007}";
    let (st_esc, fr_esc, res_esc) = make_simple_text(
        hostile,
        "Bad\"'><Font",
        FamilyClass::Sans,
        base_style,
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, hostile.len() as u64, 16.0, 48.0, 0)],
        vec![plain_cluster(0, 0, hostile.len() as u64, 16.0, 48.0, 80.0, 0)],
        vec![rect_outline(16., 28., 96., 48.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint }],
    );
    let (obj_esc, _) = VectorObject::default().with_text(&st_esc, &fr_esc, &res_esc, &[], Affine64::default()).unwrap();
    for mode in [SvgTextMode::KeepText, SvgTextMode::AsShapes] {
        let (svg_esc, _, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "Esc", obj_esc.clone()), mode);
        parse_usvg(&svg_esc);
        assert!(!svg_esc.contains("<script>"), "raw markup must never appear in SVG ({mode:?}):\n{svg_esc}");
        assert!(svg_esc.contains("&lt;script&gt;"), "escaped text preserved ({mode:?}):\n{svg_esc}");
    }
}

#[test]
fn svg_text_rtl_order_anchor_joined_scripts_and_mixed_bidi() {
    let base_paint = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: paint([0.1, 0.1, 0.1, 1.0]),
        unknown: None,
    })]));
    let style = CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) };

    let words = "سلام 😀 عالم";
    let w1_end = "سلام".len() as u64;
    let sp1_end = "سلام ".len() as u64;
    let em_end = "سلام 😀".len() as u64;
    let sp2_end = "سلام 😀 ".len() as u64;
    let total_len = words.len() as u64;
    let emoji_img = Image::new(rgba8_source([8, 8], |_, _| [255, 200, 20, 255]));
    let visual_clusters = vec![
        plain_cluster(0, sp2_end, total_len - sp2_end, 20.0, 48.0, 40.0, 1),
        plain_cluster(0, em_end, sp2_end - em_end, 60.0, 48.0, 6.0, 1),
        plain_cluster(0, sp1_end, em_end - sp1_end, 66.0, 48.0, 16.0, 1),
        plain_cluster(0, w1_end, sp1_end - w1_end, 82.0, 48.0, 6.0, 1),
        plain_cluster(0, 0, w1_end, 88.0, 48.0, 40.0, 1),
    ];
    let (st_ar, fr_ar, res_ar) = make_simple_text(
        words,
        "Noto Naskh Arabic",
        FamilyClass::Serif,
        style.clone(),
        ParagraphStyle { direction: Some(TextDirection::Rtl), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, total_len, 20.0, 48.0, 0)],
        visual_clusters,
        vec![rect_outline(20., 30., 60., 48.), rect_outline(88., 30., 128., 48.)],
        vec![
            ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() },
            ResultInstance { outline: 1, glyph: None, cluster: Some(4), transform: Affine64::default() },
        ],
        vec![
            ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(), paints: base_paint.clone() },
            ResultDraw::Image {
                media_key: 0,
                transform: Affine64([2.0, 0.0, 0.0, 2.0, 66.0, 32.0]),
                sampling: layer_core::authored::text::ImageSampling::Linear,
                cluster: Some(2),
                glyph: None,
            },
        ],
    );
    let (obj_ar, _) = VectorObject::default()
        .with_text(&st_ar, &fr_ar, &res_ar, &[emoji_img], Affine64::default())
        .unwrap();
    let (svg_ar, rep_ar, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "ArabicEmoji", obj_ar), SvgTextMode::KeepText);
    parse_usvg(&svg_ar);
    assert!(rep_ar.became_shapes.is_empty());
    assert!(svg_ar.contains("direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"start\""), "RTL start-aligned paragraph anchors on right edge:\n{svg_ar}");
    let p_salam = svg_ar.find("سلام ").expect("first Arabic word in typing order");
    let p_alam = svg_ar.find(" عالم").expect("second Arabic word in typing order");
    assert!(p_salam < p_alam, "Arabic words beside emoji must stay in typing order:\n{svg_ar}");
    assert!(svg_ar.contains("x=\"128\" y=\"48\""), "first word positioned at its right edge:\n{svg_ar}");
    assert!(svg_ar.contains("x=\"66\" y=\"48\""), "second word positioned at its right edge:\n{svg_ar}");
    assert!(svg_ar.contains("<image "), "emoji picture emitted:\n{svg_ar}");

    let moved_ar = "سلام";
    let offsets: Vec<(u64, u64)> = moved_ar
        .char_indices()
        .map(|(i, ch)| (i as u64, ch.len_utf8() as u64))
        .collect();
    let (mut st_j, fr_j, res_j) = make_simple_text(
        moved_ar,
        "Noto Naskh Arabic",
        FamilyClass::Serif,
        style.clone(),
        ParagraphStyle { direction: Some(TextDirection::Rtl), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, moved_ar.len() as u64, 80.0, 48.0, 0)],
        vec![
            plain_cluster(0, offsets[3].0, offsets[3].1, 80.0, 48.0, 12.0, 1),
            plain_cluster(0, offsets[2].0, offsets[2].1, 92.0, 48.0, 8.0, 1),
            plain_cluster(0, offsets[1].0, offsets[1].1, 100.0, 58.0, 10.0, 1),
            plain_cluster(0, offsets[0].0, offsets[0].1, 110.0, 48.0, 12.0, 1),
        ],
        vec![rect_outline(80., 30., 122., 48.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
    );
    st_j.next_mark = Some(2);
    st_j.spans = vec![Span {
        mark: 1,
        range: TextRange { start: offsets[1].0, len: offsets[1].1 },
        body: SpanBody::Pen(PenSpan { dy: Some(Length::px(10.0)), ..Default::default() }),
    }]
    .into();
    let (obj_j, _) = VectorObject::default().with_text(&st_j, &fr_j, &res_j, &[], Affine64::default()).unwrap();
    let (svg_j, rep_j, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "JoinedMoved", obj_j), SvgTextMode::KeepText);
    parse_usvg(&svg_j);
    assert!(rep_j.became_shapes.is_empty());
    assert!(svg_j.contains("x=\"122\" y=\"48\"") && svg_j.contains(">س</tspan>"), "letter before moved letter:\n{svg_j}");
    assert!(svg_j.contains("x=\"110\" y=\"58\"") && svg_j.contains(">ل</tspan>"), "moved letter placed:\n{svg_j}");
    assert!(svg_j.contains("x=\"100\" y=\"48\"") && svg_j.contains(">ام</tspan>"), "untouched joined Arabic letters stay in one tspan:\n{svg_j}");

    let mixed = "Hello שלום";
    let heb_start = "Hello ".len() as u64;
    let heb_len = "שלום".len() as u64;
    let (st_mix, fr_mix, res_mix) = make_simple_text(
        mixed,
        "Inter",
        FamilyClass::Sans,
        style,
        ParagraphStyle { direction: Some(TextDirection::Auto), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, mixed.len() as u64, 16.0, 44.0, 0)],
        vec![
            plain_cluster(0, 0, heb_start, 16.0, 44.0, 48.0, 0),
            plain_cluster(0, heb_start, heb_len, 64.0, 44.0, 40.0, 1),
        ],
        vec![rect_outline(16., 24., 104., 44.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint }],
    );
    let (obj_mix, _) = VectorObject::default().with_text(&st_mix, &fr_mix, &res_mix, &[], Affine64::default()).unwrap();
    let (svg_mix, rep_mix, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "MixedBidi", obj_mix), SvgTextMode::KeepText);
    parse_usvg(&svg_mix);
    assert!(rep_mix.became_shapes.is_empty());
    assert!(!svg_mix.contains("direction=\"rtl\""), "English paragraph with Hebrew word stays LTR:\n{svg_mix}");
    assert!(!svg_mix.contains("text-anchor=\"end\""), "LTR paragraph must not get RTL anchor:\n{svg_mix}");
    assert!(svg_mix.contains(">Hello שלום</tspan>"), "mixed words preserved in typing order:\n{svg_mix}");

    let two_para = "Hello\nسلام";
    let p1_start = "Hello\n".len() as u64;
    let p1_len = "سلام".len() as u64;
    let two_para_paint = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: paint([0.1, 0.1, 0.1, 1.0]),
        unknown: None,
    })]));
    let (mut st_2p, fr_2p, res_2p) = make_simple_text(
        two_para,
        "Inter",
        FamilyClass::Sans,
        CharStyle { size: Some(24.0), paint: Some(two_para_paint.clone()), ..CharStyle::new(0) },
        ParagraphStyle { direction: Some(TextDirection::Auto), ..Default::default() },
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, p1_start, 16.0, 32.0, 0), plain_frag(p1_start, p1_len, 80.0, 64.0, 1)],
        vec![
            plain_cluster(0, 0, 5, 16.0, 32.0, 48.0, 0),
            plain_cluster(1, p1_start, p1_len, 80.0, 64.0, 44.0, 1),
        ],
        vec![rect_outline(16., 12., 64., 32.), rect_outline(80., 44., 124., 64.)],
        vec![
            ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() },
            ResultInstance { outline: 1, glyph: None, cluster: Some(1), transform: Affine64::default() },
        ],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
            paints: two_para_paint,
        }],
    );
    st_2p.para_rows = vec![(0, 0), (0, 0)].into();
    let (obj_2p, _) = VectorObject::default().with_text(&st_2p, &fr_2p, &res_2p, &[], Affine64::default()).unwrap();
    let (svg_2p, rep_2p, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "TwoParas", obj_2p), SvgTextMode::KeepText);
    parse_usvg(&svg_2p);
    assert!(rep_2p.became_shapes.is_empty());
    assert!(svg_2p.contains("<tspan x=\"16\" y=\"32\">"), "paragraph 0 stays LTR:\n{svg_2p}");
    assert!(svg_2p.contains("<tspan x=\"124\" y=\"64\" direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"start\">"), "paragraph 1 anchors RTL on right edge:\n{svg_2p}");

    for (align, expected_anchor, expected_x) in [
        (TextAlign::Left, "end", "80"),
        (TextAlign::Center, "middle", "102"),
        (TextAlign::Right, "start", "124"),
    ] {
        let mut st_al = st_2p.clone();
        st_al.paragraphs = vec![ParagraphStyle {
            direction: Some(TextDirection::Auto),
            alignment: Some(align),
            ..Default::default()
        }]
        .into();
        let (obj_al, _) = VectorObject::default().with_text(&st_al, &fr_2p, &res_2p, &[], Affine64::default()).unwrap();
        let (svg_al, _, _) = export_doc_svg_and_png(doc_with_vector([160, 96], "RtlAlign", obj_al), SvgTextMode::KeepText);
        let needle = format!(
            "<tspan x=\"{expected_x}\" y=\"64\" direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"{expected_anchor}\">"
        );
        assert!(svg_al.contains(&needle), "RTL alignment {align:?} expected {needle}:\n{svg_al}");
    }
}

#[test]
fn svg_text_writes_every_supported_style_and_lists_every_unsupported_style() {
    let base_paint = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: paint([0.1, 0.2, 0.3, 1.0]),
        unknown: None,
    })]));

    let mut rich = CharStyle::new(0);
    rich.size = Some(24.0);
    rich.paint = Some(base_paint.clone());
    rich.case = Some(TextCase::SmallCaps);
    rich.position = Some(TextPosition::Superscript);
    rich.kerning = Some(Kerning::Off);
    rich.decoration = Some(2);
    rich.features = Some(vec![(Tag4(*b"smcp"), 1)].into());
    rich.axes = Some(vec![(Tag4(*b"wght"), 650.0)].into());
    rich.optical_size = Some(OpticalSize::FontDefault);
    rich.digits = Some(DigitStyle::Arabic);
    rich.underline_side = Some(UnderlineSide::Right);

    let (mut st_rich, fr_rich, mut res_rich) = make_simple_text(
        "Item 42",
        "Inter",
        FamilyClass::Sans,
        rich,
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 7, 12.0, 44.0, 0)],
        vec![plain_cluster(0, 0, 7, 12.0, 44.0, 80.0, 0)],
        vec![rect_outline(12., 24., 92., 44.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
    );
    st_rich.fonts[0].width = Some(0.85);
    res_rich.faces[0].descriptor.width = Some(0.85);
    st_rich.next_mark = Some(2);
    st_rich.spans = vec![Span {
        mark: 1,
        range: TextRange { start: 0, len: 7 },
        body: SpanBody::Fit(FitSpan { length: 110.0, adjust: Some(FitAdjust::Stretch) }),
    }]
    .into();
    let (obj_rich, _) = VectorObject::default().with_text(&st_rich, &fr_rich, &res_rich, &[], Affine64::default()).unwrap();
    let (svg_rich, rep_rich, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "Rich", obj_rich), SvgTextMode::KeepText);
    parse_usvg(&svg_rich);
    assert!(rep_rich.became_shapes.is_empty(), "all representable styles stay text: {rep_rich:?}");
    assert!(svg_rich.contains("text-decoration=\"overline\""), "bit 2 is overline (C14):\n{svg_rich}");
    assert!(!svg_rich.contains("line-through"), "bit 2 must not be line-through:\n{svg_rich}");
    assert!(svg_rich.contains("font-variant-caps:small-caps"), "small caps in style:\n{svg_rich}");
    assert!(!svg_rich.contains("baseline-shift"), "no baseline-shift attribute (Firefox incompatible):\n{svg_rich}");
    assert!(!svg_rich.contains("font-variant-position"), "no font-variant-position:\n{svg_rich}");
    assert!(svg_rich.contains("y=\"35.6\"") && svg_rich.contains("font-size=\"14.88\""), "superscript written as raised y and numeric font-size:\n{svg_rich}");
    assert!(svg_rich.contains("font-kerning:none"), "kerning off:\n{svg_rich}");
    assert!(svg_rich.contains("font-feature-settings:&quot;smcp&quot; 1"), "features in style:\n{svg_rich}");
    assert!(svg_rich.contains("font-variation-settings:&quot;wght&quot; 650"), "axes in style:\n{svg_rich}");
    assert!(svg_rich.contains("font-optical-sizing:none"), "optical size off:\n{svg_rich}");
    assert!(svg_rich.contains("font-stretch:85%"), "font width in style:\n{svg_rich}");
    assert!(svg_rich.contains("font-weight=\"650\""), "variable wght written as font-weight too:\n{svg_rich}");
    assert!(svg_rich.contains("text-underline-position:right"), "underline side:\n{svg_rich}");
    assert!(svg_rich.contains("textLength=\"110\" lengthAdjust=\"spacingAndGlyphs\""), "fit span:\n{svg_rich}");
    assert!(svg_rich.contains(">Item ٤٢</tspan>"), "Arabic digit mapping:\n{svg_rich}");

    let strike_style = CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), decoration: Some(4), ..CharStyle::new(0) };
    let (st_strk, fr_strk, res_strk) = make_simple_text(
        "Strike",
        "Inter",
        FamilyClass::Sans,
        strike_style,
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 6, 12.0, 44.0, 0)],
        vec![plain_cluster(0, 0, 6, 12.0, 44.0, 60.0, 0)],
        vec![rect_outline(12., 24., 72., 44.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
    );
    let (obj_strk, _) = VectorObject::default().with_text(&st_strk, &fr_strk, &res_strk, &[], Affine64::default()).unwrap();
    let (svg_strk, rep_strk, _) = export_doc_svg_and_png(doc_with_vector([160, 80], "Strike", obj_strk), SvgTextMode::KeepText);
    parse_usvg(&svg_strk);
    assert!(rep_strk.became_shapes.is_empty());
    assert!(svg_strk.contains("text-decoration=\"line-through\""), "bit 4 is strike (C14):\n{svg_strk}");
    assert!(!svg_strk.contains("overline"), "bit 4 must not be overline:\n{svg_strk}");

    let jp = "第12話123!?";
    let (mut st_jp, fr_jp, res_jp) = make_simple_text(
        jp,
        "Noto Serif JP",
        FamilyClass::Serif,
        CharStyle { size: Some(20.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) },
        ParagraphStyle { upright_numbers: Some((2, true)), ..Default::default() },
        WritingMode::VerticalRl,
        Frame::point(),
        vec![plain_frag(0, jp.len() as u64, 60.0, 12.0, 0)],
        vec![plain_cluster(0, 0, jp.len() as u64, 60.0, 12.0, 0.0, 0)],
        vec![rect_outline(50., 12., 70., 110.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
    );
    let d12_start = "第".len() as u64;
    st_jp.next_mark = Some(2);
    st_jp.spans = vec![Span {
        mark: 1,
        range: TextRange { start: d12_start, len: 2 },
        body: SpanBody::Upright(UprightSpan { mode: UprightMode::Separate }),
    }]
    .into();
    let (obj_jp, _) = VectorObject::default().with_text(&st_jp, &fr_jp, &res_jp, &[], Affine64::default()).unwrap();
    let (svg_jp, rep_jp, _) = export_doc_svg_and_png(doc_with_vector([120, 140], "Tate", obj_jp), SvgTextMode::KeepText);
    parse_usvg(&svg_jp);
    assert!(rep_jp.became_shapes.is_empty());
    assert!(!svg_jp.contains("text-combine-upright"), "must not emit unsupported text-combine-upright:\n{svg_jp}");
    assert!(svg_jp.contains(">12</tspan>") && svg_jp.contains(">話123</tspan>"), "Separate 12 and 3-digit run stay in vertical column:\n{svg_jp}");
    assert!(svg_jp.contains("text-anchor=\"middle\" xml:space=\"preserve\"><tspan") && svg_jp.contains(">!?</tspan></text>"), "combined punctuation emitted as its own horizontal text centered on cell:\n{svg_jp}");

    let loc = Localizer::shared(UiLanguage::English);
    let make_case = |style: CharStyle, spans: Vec<Span>| {
        let (mut st, fr, res) = make_simple_text(
            "Test",
            "Inter",
            FamilyClass::Sans,
            style,
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
            Frame::point(),
            vec![plain_frag(0, 4, 12.0, 44.0, 0)],
            vec![plain_cluster(0, 0, 4, 12.0, 44.0, 40.0, 0)],
            vec![rect_outline(12., 24., 52., 44.)],
            vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
            vec![ResultDraw::Shape { coverage: vec![CoverageRef::Instance(0)].into(), paints: base_paint.clone() }],
        );
        if !spans.is_empty() {
            st.next_mark = Some(spans.len() as u64 + 1);
            st.spans = spans.into();
        }
        let (obj, _) = VectorObject::default().with_text(&st, &fr, &res, &[], Affine64::default()).unwrap();
        export_doc_svg_and_png(doc_with_vector([120, 80], "Note", obj), SvgTextMode::KeepText)
    };

    let (_, rep_opt, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), kerning: Some(Kerning::Optical), ..CharStyle::new(0) },
        Vec::new(),
    );
    assert_eq!(rep_opt.became_shapes[0].reason, SvgShapeReason::OpticalKerning);
    assert_eq!(format_svg_export_changes(&rep_opt, &loc), vec!["Optically spaced text on Note becomes shapes."]);

    let (_, rep_emp, _) = make_case(
        CharStyle {
            size: Some(24.0),
            paint: Some(base_paint.clone()),
            emphasis: Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
            ..CharStyle::new(0)
        },
        Vec::new(),
    );
    assert_eq!(rep_emp.became_shapes[0].reason, SvgShapeReason::EmphasisMarks);
    assert_eq!(format_svg_export_changes(&rep_emp, &loc), vec!["Emphasis marks on Note become shapes."]);

    let (_, rep_rd, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) },
        vec![Span {
            mark: 1,
            range: TextRange { start: 0, len: 4 },
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 4, text: Arc::from("ruby") }].into(),
                layout: None,
                style: None,
                side: None,
                overhang: None,
            }),
        }],
    );
    assert_eq!(rep_rd.became_shapes[0].reason, SvgShapeReason::Readings);
    assert_eq!(format_svg_export_changes(&rep_rd, &loc), vec!["Reading guides on Note become shapes."]);

    let stroked_paint = Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: paint([0.1, 0.2, 0.3, 1.0]), unknown: None }),
        PaintEntry::Stroke(Stroke::new(paint([1.0, 1.0, 1.0, 1.0]), 3.0)),
    ]));
    let (_, rep_joined, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(stroked_paint.clone()), overlap: None, ..CharStyle::new(0) },
        Vec::new(),
    );
    assert_eq!(rep_joined.became_shapes[0].reason, SvgShapeReason::SharedOutline);

    let (svg_stacked, rep_stacked, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(stroked_paint), overlap: Some(OverlapMode::Stacked), ..CharStyle::new(0) },
        Vec::new(),
    );
    parse_usvg(&svg_stacked);
    assert!(rep_stacked.became_shapes.is_empty(), "stacked stroke stays live text: {rep_stacked:?}");
    assert!(svg_stacked.contains("stroke=\"#ffffff\""), "stacked stroke emitted:\n{svg_stacked}");

    let (_, rep_hid, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) },
        vec![Span {
            mark: 1,
            range: TextRange { start: 0, len: 2 },
            body: SpanBody::Treatment(Box::new(TreatmentSpan { hidden: Some(true), ..Default::default() })),
        }],
    );
    assert_eq!(rep_hid.became_shapes[0].reason, SvgShapeReason::HiddenOrFadedLetters);
    assert_eq!(
        format_svg_export_changes(&rep_hid, &loc),
        vec!["Hidden or transparent letters on Note become shapes."]
    );

    let (_, rep_fade, _) = make_case(
        CharStyle { size: Some(24.0), paint: Some(base_paint.clone()), ..CharStyle::new(0) },
        vec![Span {
            mark: 1,
            range: TextRange { start: 0, len: 2 },
            body: SpanBody::Treatment(Box::new(TreatmentSpan { opacity: Some(0.5), ..Default::default() })),
        }],
    );
    assert_eq!(rep_fade.became_shapes[0].reason, SvgShapeReason::HiddenOrFadedLetters);

    let settled_report = SvgExportReport {
        has_text: true,
        became_shapes: vec![crate::svg_export::SvgShapeNotice {
            layer: "Note".into(),
            item_name: None,
            reason: SvgShapeReason::SettledText,
        }],
    };
    assert_eq!(
        format_svg_export_changes(&settled_report, &loc),
        vec!["Text on Note that can’t be edited becomes shapes."]
    );

    let (mut st_standin, fr_si, mut res_si) = make_simple_text(
        "Solo",
        "MissingBrandFont",
        FamilyClass::Sans,
        CharStyle { size: Some(20.0), paint: Some(base_paint), ..CharStyle::new(0) },
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 4, 10.0, 30.0, 0)],
        vec![plain_cluster(0, 0, 4, 10.0, 30.0, 40.0, 0)],
        vec![rect_outline(10., 12., 50., 30.)],
        vec![ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.1, 0.2, 0.3, 1.0]), unknown: None })])),
        }],
    );
    st_standin.fonts[0].digest = None;
    res_si.faces[0].descriptor.families = vec![Arc::from("Arimo")].into();
    let (obj_si, _) = VectorObject::default().with_text(&st_standin, &fr_si, &res_si, &[], Affine64::default()).unwrap();
    let (svg_si, _, _) = export_doc_svg_and_png(doc_with_vector([120, 60], "StandIn", obj_si), SvgTextMode::KeepText);
    assert!(
        svg_si.contains("font-family=\"&apos;MissingBrandFont&apos;, &apos;Arimo&apos;, sans-serif\""),
        "chosen font first, drawn stand-in second, generic third:\n{svg_si}"
    );
}

fn described_library_face(id: &str, face_idx: usize) -> (FontDescriptor, Vec<u8>, String) {
    let lib = font_library::library();
    let font = lib.font(id).unwrap_or_else(|| panic!("missing library font {id}"));
    let face = &font.faces[face_idx];
    let packed = face.packed.as_ref().expect("library face packed");
    let woff2_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/library")
        .join(&packed.file);
    let woff2 = std::fs::read(&woff2_path).unwrap_or_else(|e| panic!("read {woff2_path:?}: {e}"));
    let bytes = lib.unpack(&woff2).unwrap_or_else(|e| panic!("unpack {}: {e:?}", packed.file));
    let text = |s: &str| (!s.is_empty()).then(|| Arc::from(s));
    let desc = FontDescriptor {
        families: [font.name.as_str(), face.family.as_str()]
            .into_iter()
            .map(Arc::from)
            .take(if font.name == face.family { 1 } else { 2 })
            .collect(),
        subfamily: text(&face.style),
        postscript: text(&face.postscript),
        version: text(&face.version),
        weight: Some(f64::from(face.weight)),
        width: Some(f64::from(face.width) / 100.0),
        slant: Some(if face.italic { FontSlant::Italic } else { FontSlant::Upright }),
        face: Some(0),
        digest: Some(face.sha256),
        catalog: Some(Arc::from(id)),
    };
    let out_name = packed.file.replace(".woff2", ".ttf");
    (desc, bytes, out_name)
}

fn compose_real_text(
    fonts: &layer_text::MemoryFontSource,
    story: Story,
    frame: Frame,
    placement: Affine64,
) -> (VectorObject, ItemId) {
    let mut composer = layer_text::Composer::new();
    let mut work = layer_text::Work::default();
    let outcome = composer.compose(
        &layer_text::ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
        fonts,
        &mut work,
    );
    let layer_text::Outcome::Ready(prop) = outcome else {
        panic!("expected composer Ready for {:?}, got {:?}", story.text, outcome);
    };
    let media: Vec<Image> = prop
        .media
        .iter()
        .map(|m| m.to_image().expect("proposal media image"))
        .collect();
    VectorObject::default().with_text(&story, &frame, &prop.result, &media, placement).unwrap()
}

fn circle_subpath(cx: f64, cy: f64, r: f64) -> PathGeometry {
    let k = 0.552_284_749_830_793_4 * r;
    let anchors = [
        Anchor::new([cx, cy - r], [-k, 0.0], [k, 0.0], layer_core::authored::vector::AnchorKind::SYMMETRIC),
        Anchor::new([cx + r, cy], [0.0, -k], [0.0, k], layer_core::authored::vector::AnchorKind::SYMMETRIC),
        Anchor::new([cx, cy + r], [k, 0.0], [-k, 0.0], layer_core::authored::vector::AnchorKind::SYMMETRIC),
        Anchor::new([cx - r, cy], [0.0, k], [0.0, -k], layer_core::authored::vector::AnchorKind::SYMMETRIC),
    ];
    PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()
}

fn tx(x: f64, y: f64) -> Affine64 {
    Affine64([1.0, 0.0, 0.0, 1.0, x, y])
}

#[test]
fn svg_text_real_layouts_with_library_fonts_and_optional_contact_dump() {
    let mut font_source = layer_text::MemoryFontSource::new();
    let mut unpacked_fonts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut load_font = |id: &str, face_idx: usize| -> FontDescriptor {
        let (desc, bytes, out_name) = described_library_face(id, face_idx);
        let arc_bytes: Arc<[u8]> = Arc::from(bytes.as_slice());
        let mut cand = layer_text::describe_font(
            Arc::clone(&arc_bytes),
            0,
            desc.digest,
            Some(id),
            layer_text::FontOrigin::Library,
        )
        .unwrap_or_else(|| panic!("failed to load font {id}"));
        let key = layer_text::FaceKey((font_source.candidates_slice().len() as u64) + 1);
        cand.key = key;
        cand.catalog_order = key.0 as u32;
        font_source.add_candidate(
            cand,
            layer_text::FontDataSource::WholeFile {
                bytes: arc_bytes,
                face_index: 0,
                digest: desc.digest,
                digest_checked: true,
            },
        );
        unpacked_fonts.push((out_name, bytes));
        font_source
            .candidates_slice()
            .iter()
            .find(|c| c.key == key)
            .unwrap()
            .descriptor
            .clone()
    };

    let garamond = load_font("eb-garamond", 0);
    let open_sans = load_font("open-sans", 0);
    let bangers = load_font("bangers", 0);
    let arabic_font = load_font("noto-kufi-arabic", 0);
    let emoji_font = load_font("noto-color-emoji", 0);
    let arimo = load_font("arimo", 0);
    let jp_serif = load_font("noto-serif-cjk", 0);
    let _ = emoji_font;

    let ink = |rgba: [f32; 4]| {
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint(rgba), unknown: None })]))
    };
    let dark = ink([0.1, 0.12, 0.16, 1.0]);
    let blue = ink([0.12, 0.32, 0.72, 1.0]);
    let red = ink([0.75, 0.14, 0.14, 1.0]);

    let mut cases: Vec<(&str, [u32; 2], VectorObject, Option<SvgShapeReason>)> = Vec::new();

    {
        let words = "The quick brown fox jumps over the lazy dog and small caps shine cleanly.";
        let bold_start = words.find("brown fox").unwrap();
        let bold_len = "brown fox".len();
        let sc_start = words.find("small caps").unwrap();
        let sc_len = "small caps".len();
        let base_c = CharStyle { size: Some(22.0), paint: Some(dark.clone()), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let bold_c = CharStyle {
            axes: Some(vec![(Tag4(*b"wght"), 700.0)].into()),
            paint: Some(blue.clone()),
            ..base_c.clone()
        };
        let sc_c = CharStyle { case: Some(TextCase::SmallCaps), ..base_c.clone() };
        let story = Story {
            text: Arc::from(words),
            fonts: vec![garamond.clone()].into(),
            chars: vec![base_c, bold_c, sc_c].into(),
            paragraphs: vec![ParagraphStyle { alignment: Some(TextAlign::Justify), ..Default::default() }].into(),
            runs: vec![
                (bold_start as u64, 0),
                (bold_len as u64, 1),
                ((sc_start - bold_start - bold_len) as u64, 0),
                (sc_len as u64, 2),
                ((words.len() - sc_start - sc_len) as u64, 0),
            ]
            .into(),
            para_rows: vec![(0, 0)].into(),
            spans: Box::default(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: None,
        };
        let (obj, _) = compose_real_text(&font_source, story, Frame::box_frame(280.0, 140.0), tx(20.0, 20.0));
        cases.push(("01_justified_latin_bold_smallcaps", [320, 180], obj, None));
    }

    {
        let words = "BOOM! BOLD BANGERS";
        let style = CharStyle {
            size: Some(34.0),
            paint: Some(red.clone()),
            synthesis: Some(1),
            language: Some(Arc::from("en")),
            ..CharStyle::new(0)
        };
        let story = Story::plain(words, bangers.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 72.0));
        cases.push(("02_bangers_synth_bold", [380, 120], obj, None));
    }

    {
        let words = "Variable Bold 700";
        let style = CharStyle {
            size: Some(28.0),
            paint: Some(dark.clone()),
            axes: Some(vec![(Tag4(*b"wght"), 700.0)].into()),
            language: Some(Arc::from("en")),
            ..CharStyle::new(0)
        };
        let story = Story::plain(words, open_sans.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 68.0));
        cases.push(("03_variable_font_bold", [320, 120], obj, None));
    }

    {
        let words = "مرحبا 😀 بالعالم";
        let style = CharStyle { size: Some(28.0), paint: Some(dark.clone()), language: Some(Arc::from("ar")), ..CharStyle::new(0) };
        let story = Story::plain(
            words,
            arabic_font.clone(),
            style,
            ParagraphStyle { direction: Some(TextDirection::Rtl), ..Default::default() },
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::box_frame(280.0, 80.0), tx(20.0, 24.0));
        cases.push(("04_arabic_with_emoji", [320, 120], obj, None));
    }

    {
        let words = "أهلا بكم في Capy Canvas اليوم";
        let style = CharStyle { size: Some(24.0), paint: Some(dark.clone()), language: Some(Arc::from("ar")), ..CharStyle::new(0) };
        let story = Story::plain(
            words,
            arabic_font.clone(),
            style,
            ParagraphStyle { direction: Some(TextDirection::Auto), ..Default::default() },
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::box_frame(280.0, 110.0), tx(20.0, 20.0));
        cases.push(("05_arabic_with_latin", [320, 150], obj, None));
    }

    {
        let words = "Hello שלום world";
        let style = CharStyle { size: Some(26.0), paint: Some(dark.clone()), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let story = Story::plain(
            words,
            arimo.clone(),
            style,
            ParagraphStyle { direction: Some(TextDirection::Auto), ..Default::default() },
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 68.0));
        cases.push(("06_english_with_hebrew", [320, 120], obj, None));
    }

    {
        let words = "第12話縦書";
        let style = CharStyle { size: Some(26.0), paint: Some(dark.clone()), language: Some(Arc::from("ja")), ..CharStyle::new(0) };
        let story = Story::plain(
            words,
            jp_serif.clone(),
            style,
            ParagraphStyle { upright_numbers: Some((2, true)), ..Default::default() },
            WritingMode::VerticalRl,
        )
        .unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::box_frame(100.0, 220.0), tx(40.0, 16.0));
        cases.push(("07_vertical_japanese_digits", [180, 260], obj, None));
    }

    {
        let words = "Words around a circle";
        let style = CharStyle { size: Some(20.0), paint: Some(blue.clone()), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let story = Story::plain(words, open_sans.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let frame = Frame::path(Arc::new(circle_subpath(110.0, 110.0, 72.0)));
        let (obj, _) = compose_real_text(&font_source, story, frame, Affine64::default());
        cases.push(("08_words_on_circle", [220, 220], obj, None));
    }

    {
        let words = "HOP!";
        let style = CharStyle { size: Some(36.0), paint: Some(dark.clone()), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let mut story = Story::plain(words, open_sans.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        story.next_mark = Some(4);
        story.spans = vec![
            Span {
                mark: 1,
                range: TextRange { start: 1, len: 1 },
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    offset: Some([Length::px(0.0), Length::px(-14.0)]),
                    ..Default::default()
                })),
            },
            Span {
                mark: 2,
                range: TextRange { start: 2, len: 1 },
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    transform: Some(TreatmentTransform {
                        scale_inline: 1.0,
                        scale_descent: 1.0,
                        shear: 0.0,
                        turn: -0.35,
                    }),
                    ..Default::default()
                })),
            },
            Span {
                mark: 3,
                range: TextRange { start: 3, len: 1 },
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    transform: Some(TreatmentTransform {
                        scale_inline: 1.0,
                        scale_descent: 1.0,
                        shear: 0.0,
                        turn: 0.35,
                    }),
                    ..Default::default()
                })),
            },
        ]
        .into();
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(36.0, 76.0));
        cases.push(("09_letters_moved_turned", [240, 120], obj, None));
    }

    {
        let words = "ARCH BEND";
        let style = CharStyle {
            size: Some(30.0),
            paint: Some(red),
            axes: Some(vec![(Tag4(*b"wght"), 700.0)].into()),
            language: Some(Arc::from("en")),
            ..CharStyle::new(0)
        };
        let story = Story::plain(words, open_sans.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let (obj, tid) = compose_real_text(&font_source, story, Frame::point(), tx(40.0, 88.0));
        let bounds = obj.draw_plan().bounds.unwrap_or([40.0, 50.0, 260.0, 95.0]);
        let rect = [
            bounds[0] - 40.0,
            bounds[1] - 88.0,
            (bounds[2] - bounds[0]).max(1.0),
            (bounds[3] - bounds[1]).max(1.0),
        ];
        let obj = obj
            .set_item_steps(
                tid,
                Some(Arc::new(StepList::new(vec![
                    StepEntry::Map {
                        op: Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.45, hd: 0.0, vd: 0.0, rect }),
                        unknown: None,
                    },
                    StepEntry::Contents { unknown: None },
                ]))),
            )
            .unwrap();
        cases.push(("10_bent_text_shapes", [300, 150], obj, Some(SvgShapeReason::Bend)));
    }

    {
        let words = "BOLD plain";
        let outlined = Arc::new(Style::new(vec![
            PaintEntry::Stroke(Stroke::new(paint([0.08, 0.14, 0.28, 1.0]), 3.0)),
            PaintEntry::Fill(Fill { paint: paint([0.82, 0.2, 0.16, 1.0]), unknown: None }),
        ]));
        let loud = CharStyle {
            size: Some(30.0),
            paint: Some(outlined),
            axes: Some(vec![(Tag4(*b"wght"), 700.0)].into()),
            decoration: Some(1),
            tracking: Some(Length::px(4.0)),
            overlap: Some(OverlapMode::Stacked),
            language: Some(Arc::from("en")),
            ..CharStyle::new(0)
        };
        let plain_s = CharStyle {
            size: Some(30.0),
            paint: Some(dark.clone()),
            language: Some(Arc::from("en")),
            ..CharStyle::new(0)
        };
        let story = Story {
            text: Arc::from(words),
            fonts: vec![open_sans.clone()].into(),
            chars: vec![loud, plain_s].into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(4, 0), (6, 1)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Box::default(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: None,
        };
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 70.0));
        cases.push(("11_no_style_leak", [320, 120], obj, None));
    }

    {
        let words = "E = mc2  H2O  lifted";
        let normal_s = CharStyle { size: Some(26.0), paint: Some(dark.clone()), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let sup_s = CharStyle { position: Some(TextPosition::Superscript), ..normal_s.clone() };
        let sub_s = CharStyle { position: Some(TextPosition::Subscript), ..normal_s.clone() };
        let lift_s = CharStyle { baseline_shift: Some(Length::px(6.0)), ..normal_s.clone() };
        let story = Story {
            text: Arc::from(words),
            fonts: vec![arimo.clone()].into(),
            chars: vec![normal_s, sup_s, sub_s, lift_s].into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(6, 0), (1, 1), (3, 0), (1, 2), (3, 0), (6, 3)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Box::default(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: None,
        };
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 72.0));
        cases.push(("12_super_sub_baseline_shift", [340, 120], obj, None));
    }

    {
        let words = "Visible ghost end";
        let normal_s = CharStyle { size: Some(26.0), paint: Some(dark), language: Some(Arc::from("en")), ..CharStyle::new(0) };
        let empty_paint_s = CharStyle { paint: Some(Arc::new(Style::default())), ..normal_s.clone() };
        let story = Story {
            text: Arc::from(words),
            fonts: vec![open_sans].into(),
            chars: vec![normal_s, empty_paint_s].into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(8, 0), (5, 1), (4, 0)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Box::default(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: None,
        };
        let (obj, _) = compose_real_text(&font_source, story, Frame::point(), tx(20.0, 68.0));
        cases.push(("13_empty_paint_none", [320, 120], obj, None));
    }

    {
        let words = "مرحبا بالعالم";
        let style = CharStyle { size: Some(28.0), paint: Some(blue), synthesis: Some(1), language: Some(Arc::from("ar")), ..CharStyle::new(0) };
        let paragraph = ParagraphStyle { direction: Some(TextDirection::Rtl), ..Default::default() };
        let story = Story::plain(words, arabic_font, style, paragraph, WritingMode::HorizontalTb).unwrap();
        let (obj, _) = compose_real_text(&font_source, story, Frame::box_frame(280.0, 80.0), tx(20.0, 24.0));
        cases.push(("14_arabic_synth_bold", [320, 120], obj, None));
    }

    let dump_dir = std::env::var_os("CAPY_SVG_CONTACT_DIR").map(std::path::PathBuf::from);
    let reopen_snap = WgpuRasterizer::new_native_headless(layer_core::color::DocumentColor::default())
        .unwrap()
        .snapshot_gpu();
    if let Some(dir) = &dump_dir {
        let fonts_dir = dir.join("fonts");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        for (fname, bytes) in &unpacked_fonts {
            std::fs::write(fonts_dir.join(fname), bytes).unwrap();
        }
    }

    for (name, extent, obj, expected_reason) in cases {
        let doc = doc_with_vector(extent, name, obj);
        let (svg_text, rep_text, png_ref) = export_doc_svg_and_png(doc.clone(), SvgTextMode::KeepText);
        let (svg_shapes, rep_shapes, _) = export_doc_svg_and_png(doc.clone(), SvgTextMode::AsShapes);
        parse_usvg(&svg_text);
        parse_usvg(&svg_shapes);

        assert!(!svg_text.contains("font-stretch:1%"), "{name} must never emit font-stretch:1%:\n{svg_text}");
        assert!(!svg_text.contains("baseline-shift"), "{name} must not emit baseline-shift:\n{svg_text}");
        assert!(!svg_text.contains("font-variant-position"), "{name} must not emit font-variant-position:\n{svg_text}");
        assert!(!svg_text.contains("text-combine-upright"), "{name} must not emit text-combine-upright:\n{svg_text}");
        if let Some(reason) = expected_reason {
            assert_eq!(rep_text.became_shapes.len(), 1, "{name} expected shape reason {reason:?}: {rep_text:?}");
            assert_eq!(rep_text.became_shapes[0].reason, reason, "{name}");
        } else {
            assert!(rep_text.became_shapes.is_empty(), "{name} must stay live text, got {rep_text:?}");
            assert!(svg_text.contains("<text"), "{name} must emit <text>:\n{svg_text}");
        }
        if name == "02_bangers_synth_bold" {
            assert!(svg_text.contains("font-weight=\"700\""), "Bangers bold must emit font-weight=700:\n{svg_text}");
            let wider = format!("letter-spacing=\"{}\"", fmt_num(34.0 * layer_text::bold::ADVANCE_EM));
            assert!(svg_text.contains(&wider), "drawn bold letters stand as far apart as on the canvas, {wider}:\n{svg_text}");
        }
        if name == "14_arabic_synth_bold" {
            assert!(svg_text.contains("font-weight=\"700\"") && !svg_text.contains("letter-spacing"), "joined letters stay joined:\n{svg_text}");
        }
        if name == "03_variable_font_bold" {
            assert!(svg_text.contains("font-weight=\"700\""), "Variable font bold must emit font-weight=700:\n{svg_text}");
            assert!(svg_text.contains("font-variation-settings:&quot;wght&quot; 700"), "Variable font bold axes:\n{svg_text}");
        }
        if name == "06_english_with_hebrew" {
            assert!(!svg_text.contains("direction=\"rtl\""), "English with Hebrew stays LTR:\n{svg_text}");
        }
        if name == "05_arabic_with_latin" {
            assert!(svg_text.contains("direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"start\""), "Arabic with Latin anchors on right margin:\n{svg_text}");
            assert!(svg_text.contains("x=\"280\""), "RTL lines anchor flush on the 280px right margin:\n{svg_text}");
        }
        if name == "07_vertical_japanese_digits" {
            assert_eq!(svg_text.matches("<text ").count(), 2, "vertical column + horizontal combined cell:\n{svg_text}");
            assert!(svg_text.contains("text-anchor=\"middle\" xml:space=\"preserve\"><tspan") && svg_text.contains(">12</tspan></text>"), "12 rendered as horizontal centered text:\n{svg_text}");
        }
        if name == "11_no_style_leak" {
            let text_tag_end = svg_text.find("<text").and_then(|s| svg_text[s..].find('>').map(|e| &svg_text[s..s + e + 1])).unwrap();
            assert!(!text_tag_end.contains("font-weight") && !text_tag_end.contains("stroke=") && !text_tag_end.contains("text-decoration") && !text_tag_end.contains("letter-spacing"), "<text> must not carry char styles:\n{svg_text}");
            let plain_end = svg_text.find("> plain</tspan>").unwrap();
            let plain_open = svg_text[..plain_end].rfind("<tspan").unwrap();
            let plain_tag = &svg_text[plain_open..plain_end];
            assert!(!plain_tag.contains("font-weight") && !plain_tag.contains("stroke=") && !plain_tag.contains("text-decoration") && !plain_tag.contains("letter-spacing"), "plain tspan must stay plain:\n{svg_text}");
        }
        if name == "12_super_sub_baseline_shift" {
            assert!(svg_text.contains(">2</tspan>") && svg_text.contains(">lifted</tspan>"), "super/sub/lifted words present:\n{svg_text}");
            assert!(svg_text.contains("y=\"-6\"") || svg_text.contains("y=\"-6."), "lifted word raised by 6 px:\n{svg_text}");
        }
        if name == "13_empty_paint_none" {
            let ghost_end = svg_text.find(">ghost</tspan>").unwrap();
            let ghost_open = svg_text[..ghost_end].rfind("<tspan").unwrap();
            assert!(svg_text[ghost_open..ghost_end].contains("fill=\"none\""), "empty paint list must emit fill=none:\n{svg_text}");
        }

        assert_eq!(rep_shapes.became_shapes.len(), 1, "{name} as shapes");
        let svg_pix = render_usvg_pixmap(&svg_shapes, extent[0], extent[1]);
        let ref_pix = resvg::tiny_skia::Pixmap::decode_png(&png_ref).unwrap();
        let mean_diff = svg_pix
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(ref_pix.data().as_chunks::<4>().0)
            .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
            .sum::<u64>() as f64
            / (f64::from(extent[0]) * f64::from(extent[1]));
        assert!(mean_diff < 3.5, "{name} AsShapes mean diff {mean_diff:.2}");

        if let Some(dir) = &dump_dir {
            std::fs::write(dir.join(format!("{name}.ref.png")), &png_ref).unwrap();
            std::fs::write(dir.join(format!("{name}.text.svg")), &svg_text).unwrap();
            std::fs::write(dir.join(format!("{name}.shapes.svg")), &svg_shapes).unwrap();
        }

        if expected_reason.is_none() {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let reopened = layer_svg::import_svg_bytes_with_fonts(
                svg_text.as_bytes(),
                &format!("{name}.svg"),
                &layer_svg::SvgImportLimits::default(),
                &cancel,
                Some(&font_source),
            )
            .unwrap_or_else(|e| panic!("{name} re-import failed: {e}"));
            let orig_text = doc
                .artwork
                .vectors
                .iter()
                .next()
                .unwrap()
                .2
                .records()
                .find_map(|(_, r)| r.text())
                .unwrap();
            let TextState::Editable {
                story: orig_story,
                frame: orig_frame,
                ..
            } = orig_text.state()
            else {
                panic!("{name} original not editable");
            };
            let imported_text = reopened
                .document
                .artwork
                .vectors
                .iter()
                .flat_map(|(_, _, v)| v.records())
                .find_map(|(_, r)| r.text())
                .unwrap_or_else(|| panic!("{name} re-import lost live TextItem:\n{svg_text}"));
            let TextState::Editable {
                story: imp_story,
                frame: imp_frame,
                result: imp_result,
            } = imported_text.state()
            else {
                panic!("{name} re-imported text not editable");
            };
            assert_eq!(imp_frame.kind, orig_frame.kind, "{name} frame kind mismatch");
            assert_eq!(
                imp_story.writing.unwrap_or(WritingMode::HorizontalTb),
                orig_story.writing.unwrap_or(WritingMode::HorizontalTb),
                "{name} writing mode mismatch"
            );
            assert_eq!(
                imp_story.text.as_ref(),
                orig_story.text.as_ref(),
                "{name} story text mismatch\nsvg:\n{svg_text}"
            );
            if orig_frame.kind == FrameKind::Box {
                let [ow, oh] = orig_frame.size.unwrap();
                let [iw, ih] = imp_frame.size.unwrap();
                assert!(
                    (ow - iw).abs() < 0.5 && (oh - ih).abs() < 0.5,
                    "{name} box size mismatch: orig=[{ow},{oh}] imp=[{iw},{ih}]"
                );
            }
            let res = imp_result.as_ref().expect("re-imported text composed");
            for k in 0..6 {
                assert!(
                    (orig_text.placement.0[k] - imported_text.placement.0[k]).abs() < 1.0,
                    "{name} placement mismatch: orig={:?} imp={:?}\nsvg:\n{svg_text}",
                    orig_text.placement.0,
                    imported_text.placement.0
                );
            }
            assert!(
                !res.playback.ink.is_empty(),
                "{name} re-imported text has empty ink"
            );
            if name == "04_arabic_with_emoji" {
                assert_eq!(
                    res.mode(),
                    ResultMode::Native,
                    "04_arabic_with_emoji must reopen as live editable Native text with emoji restored"
                );
                assert!(
                    imp_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pen(_))),
                    "04_arabic_with_emoji should not retain split PenSpans: {:?}",
                    imp_story.spans
                );
                assert!(
                    reopened.report.items.is_empty(),
                    "04_arabic_with_emoji should reopen cleanly without report notes: {:?}",
                    reopened.report.items
                );
                assert!(
                    svg_text.contains("data-capy-emoji="),
                    "04_arabic_with_emoji must emit data-capy-emoji mark:\n{svg_text}"
                );
                let total_paths: usize = reopened
                    .document
                    .artwork
                    .vectors
                    .iter()
                    .map(|(_, _, vo)| vo.paths().count())
                    .sum();
                assert_eq!(
                    total_paths, 1,
                    "04_arabic_with_emoji must keep only the paper rect and drop all emoji fallback paths:\n{svg_text}"
                );
                assert_eq!(
                    reopened.document.artwork.objects.iter().count(),
                    0,
                    "04_arabic_with_emoji must not emit fallback image layers"
                );
            }
            if dump_dir.is_some() || name == "04_arabic_with_emoji" {
                let (_, reopened_png) =
                    crate::svg_import_proof_tests::render_doc_rgba_and_png(&reopen_snap, &reopened.document);
                if name == "04_arabic_with_emoji" {
                    let re_pix = resvg::tiny_skia::Pixmap::decode_png(&reopened_png).unwrap();
                    let re_diff = re_pix
                        .data()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(ref_pix.data().as_chunks::<4>().0)
                        .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
                        .sum::<u64>() as f64
                        / (f64::from(extent[0]) * f64::from(extent[1]));
                    assert!(
                        re_diff < 1.5,
                        "04_arabic_with_emoji reopened render diverged from original (mean diff {re_diff:.2})"
                    );
                }
                if let Some(dir) = &dump_dir {
                    std::fs::write(dir.join(format!("{name}.reopened.png")), &reopened_png).unwrap();
                }
            }
        }
    }

    let fb_story = Story::plain(
        "Hi 日本",
        arimo,
        CharStyle { size: Some(24.0), paint: Some(ink([0.1, 0.1, 0.1, 1.0])), ..CharStyle::new(0) },
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let (fb_obj, _) = compose_real_text(&font_source, fb_story, Frame::point(), tx(10.0, 40.0));
    let (fb_svg, fb_rep, _) = export_doc_svg_and_png(doc_with_vector([180, 70], "Fallback", fb_obj), SvgTextMode::KeepText);
    assert!(fb_rep.became_shapes.is_empty());
    assert!(
        fb_svg.contains("font-family=\"&apos;Arimo&apos;, &apos;Capy Serif CJK&apos;, sans-serif\"")
            || fb_svg.contains("font-family=\"&apos;Arimo&apos;, &apos;Capy Serif CJK ExtraLight&apos;, sans-serif\""),
        "fallback cluster must name chosen font first, then drawn face, then generic:\n{fb_svg}"
    );
}

#[test]
fn bent_emoji_keeps_its_gradients_on_the_canvas_and_in_svg() {
    let mut fonts = layer_text::MemoryFontSource::new();
    let (_, bytes, _) = described_library_face("noto-color-emoji", 0);
    let key = fonts.add_font_bytes(Arc::from(bytes.as_slice()), 0, Some("noto-color-emoji"), layer_text::FontOrigin::Library, false).unwrap();
    let font = fonts.candidates_slice().iter().find(|face| face.key == key).unwrap().descriptor.clone();
    let style = CharStyle { size: Some(96.0), ..CharStyle::new(0) };
    let story = Story::plain("😀🚀🎨", font, style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let (straight, id) = compose_real_text(&fonts, story, Frame::point(), tx(24.0, 150.0));
    let [x0, y0, x1, y1] = straight.draw_plan().bounds.unwrap();
    let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.3, hd: 0.0, vd: 0.0, rect: [x0 - 24.0, y0 - 150.0, x1 - x0, y1 - y0] };
    let bent = straight
        .set_item_steps(
            id,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: Arc::new(bend.clone()), unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let extent = [440, 220];
    let picture = |object| export_doc_svg_and_png(doc_with_vector(extent, "Emoji", object), SvgTextMode::KeepText);
    let (_, _, straight_png) = picture(straight);
    let (bent_svg, _, bent_png) = picture(bent);
    let decode = |png: &[u8]| resvg::tiny_skia::Pixmap::decode_png(png).unwrap();
    let (straight, canvas, svg) = (decode(&straight_png), decode(&bent_png), render_usvg_pixmap(&bent_svg, extent[0], extent[1]));
    let pixel = |picture: &resvg::tiny_skia::Pixmap, x: i64, y: i64| {
        let color = picture.pixel(x as u32, y as u32).unwrap();
        [color.red(), color.green(), color.blue(), color.alpha()]
    };
    let apart = |a: [u8; 4], b: [u8; 4]| (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
    let map = PlaneMap::new(&bend).unwrap();
    let (mut compared, mut canvas_misses, mut svg_misses) = (0, 0, 0);
    for y in 3..i64::from(extent[1]) - 3 {
        for x in 3..i64::from(extent[0]) - 3 {
            let expected = pixel(&straight, x, y);
            let even = (-2..=2).flat_map(|v| (-2..=2).map(move |u| (u, v))).all(|(u, v)| apart(pixel(&straight, x + u, y + v), expected) < 24);
            if !even || expected == [255; 4] {
                continue;
            }
            let [u, v] = map.map([x as f64 + 0.5 - 24.0, y as f64 + 0.5 - 150.0]).unwrap();
            let at = [(u + 24.0).floor() as i64, (v + 150.0).floor() as i64];
            compared += 1;
            canvas_misses += usize::from(apart(pixel(&canvas, at[0], at[1]), expected) > 16);
            svg_misses += usize::from(apart(pixel(&svg, at[0], at[1]), expected) > 48);
        }
    }
    assert!(compared > 8000, "only {compared} pixels compared");
    assert!(canvas_misses * 100 < compared, "{canvas_misses} of {compared} pixels lose their color on the canvas");
    assert!(svg_misses * 100 < compared, "{svg_misses} of {compared} pixels lose their color in the SVG");
}

#[test]
fn text_outline_and_position_export_cleanly_to_svg() {
    let mut font_source = layer_text::MemoryFontSource::new();
    let (_, bytes, _) = described_library_face("bangers", 0);
    let key = font_source.add_font_bytes(Arc::from(bytes.as_slice()), 0, Some("bangers"), layer_text::FontOrigin::Library, false).unwrap();
    let bangers = font_source.candidates_slice().iter().find(|c| c.key == key).unwrap().descriptor.clone();
    let black = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.0, 0.0, 0.0, 1.0]), unknown: None })]));
    let style = CharStyle { size: Some(48.0), paint: Some(black), language: Some(Arc::from("en")), ..CharStyle::new(0) };
    let story = Story::plain("BOOM", bangers, style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let (obj, tid) = compose_real_text(&font_source, story, Frame::point(), tx(24.0, 76.0));
    let mut white = Stroke::new(paint([1.0, 1.0, 1.0, 1.0]), 8.0);
    white.join = Join::Round;
    let outlined = obj.set_text_outline(tid, Some(white)).unwrap();
    let (svg, rep, png) = export_doc_svg_and_png(doc_with_vector([220, 110], "Boom", outlined), SvgTextMode::KeepText);
    parse_usvg(&svg);
    assert_eq!(rep.became_shapes.len(), 1);
    assert_eq!(rep.became_shapes[0].reason, SvgShapeReason::SharedOutline);
    let svg_pix = render_usvg_pixmap(&svg, 220, 110);
    let ref_pix = resvg::tiny_skia::Pixmap::decode_png(&png).unwrap();
    let diff = svg_pix.data().as_chunks::<4>().0.iter().zip(ref_pix.data().as_chunks::<4>().0)
        .map(|(a, b)| u64::from((0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()))
        .sum::<u64>() as f64 / (220.0 * 110.0);
    assert!(diff < 2.5, "set_text_outline SVG must match GPU renderer (mean diff {diff:.2})");
}

#[test]
fn pictures_in_bent_text_turn_with_it_on_the_canvas_and_in_svg() {
    let flag = Image::new(rgba8_source([8, 8], |_, y| if y < 4 { [230, 30, 30, 255] } else { [30, 30, 230, 255] }));
    let spots = [32.0, 100.0, 168.0];
    let (story, frame, result) = make_simple_text(
        "abc",
        "Inter",
        FamilyClass::Sans,
        CharStyle::new(0),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
        Frame::point(),
        vec![plain_frag(0, 3, 20.0, 104.0, 0)],
        spots.iter().enumerate().map(|(i, x)| plain_cluster(0, i as u64, 1, x - 12.0, 104.0, 24.0, 0)).collect(),
        Vec::new(),
        Vec::new(),
        spots
            .iter()
            .map(|x| ResultDraw::Image {
                media_key: 0,
                transform: Affine64([3.0, 0.0, 0.0, 3.0, x - 12.0, 80.0]),
                sampling: layer_core::authored::text::ImageSampling::Linear,
                cluster: None,
                glyph: None,
            })
            .collect(),
    );
    let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0.0, vd: 0.0, rect: [20.0, 80.0, 160.0, 24.0] };
    let (object, id) = VectorObject::default().with_text(&story, &frame, &result, &[flag], Affine64::default()).unwrap();
    let steps = StepList::new(vec![StepEntry::Map { op: Arc::new(bend.clone()), unknown: None }, StepEntry::Contents { unknown: None }]);
    let object = object.set_item_steps(id, Some(Arc::new(steps))).unwrap();
    let (svg, _, png) = export_doc_svg_and_png(doc_with_vector([200, 160], "Flags", object), SvgTextMode::KeepText);
    let map = PlaneMap::new(&bend).unwrap();
    for (place, picture) in [("canvas", resvg::tiny_skia::Pixmap::decode_png(&png).unwrap()), ("svg", render_usvg_pixmap(&svg, 200, 160))] {
        for x in spots {
            for (y, wanted) in [(86.0, [230, 30, 30]), (98.0, [30, 30, 230])] {
                let [u, v] = map.map([x, y]).unwrap();
                let seen = picture.pixel(u as u32, v as u32).unwrap();
                let apart = [seen.red(), seen.green(), seen.blue()].iter().zip(wanted).map(|(a, b): (&u8, u8)| a.abs_diff(b)).max().unwrap();
                assert!(apart < 40, "{place}: {seen:?} at {u}, {v}, wanted {wanted:?}");
            }
        }
    }
}

#[test]
fn letters_of_connected_scripts_join_without_a_gap() {
    use layer_core::authored::vector::{Mask, MaskCache, OutlineBudget, region, resolve_mask_rings};
    let area = |rings: &[region::Ring]| rings.iter().map(region::Ring::signed_area).sum::<f64>();
    let holes = |rings: &[region::Ring]| rings.iter().filter(|ring| ring.signed_area() < 0.).count();
    for (font, words, tracking) in [
        ("noto-kufi-arabic", "السلام عليكم", 0.),
        ("amiri", "السلام عليكم", 0.),
        ("kalam", "नमस्ते क्षेत्र", 0.),
        ("pacifico", "Illuminated ferry", 0.),
        ("comic-neue", "Illuminated ferry", -0.1),
    ] {
        let (_, bytes, _) = described_library_face(font, 0);
        let mut fonts = layer_text::MemoryFontSource::new();
        fonts.add_font_bytes(bytes.into(), 0, Some(font), layer_text::FontOrigin::Library, false).unwrap();
        let face = fonts.candidates_slice()[0].descriptor.clone();
        for (size, at) in [(7.3, [0.37, 11.9]), (24., [103.21, 0.5]), (61.7, [-40.63, 7.77]), (240., [1900.1, 2.03])] {
            let style = CharStyle { size: Some(size), tracking: Some(Length::em(tracking)), ..CharStyle::new(0) };
            let story = Story::plain(words, face.clone(), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
            let (text, _) = compose_real_text(&fonts, story, Frame::point(), tx(at[0], at[1]));
            let plan = text.draw_plan();
            for tolerance in [0.25, 0.01] {
                let resolve = |mask| resolve_mask_rings(&plan, mask, tolerance, &mut 1, &mut MaskCache::new(), &mut OutlineBudget::default());
                let (union, members) = (0..).map(layer_core::authored::vector::MaskId).find_map(|id| match plan.mask(id) {
                    Mask::Union(members) => Some((resolve(id), members.clone())),
                    _ => None,
                }).unwrap();
                let letters: Vec<region::Ring> = plan.union_members(members).iter().flat_map(|&letter| resolve(letter)).collect();
                let joined = region::normalize_shape(&letters, FillRule::NonZero);
                let name = format!("{font} {size} {tolerance}");
                assert_eq!((union.len(), holes(&union)), (joined.len(), holes(&joined)), "{name}");
                assert!((area(&union) - area(&joined)).abs() <= area(&joined) * 1e-4, "{name}");
                let border = |rings: &[region::Ring]| area(&region::stroke_rings(rings, &Stroke::new(paint([0., 0., 0., 1.]), size * 0.05), tolerance));
                assert!((border(&union) - border(&joined)).abs() <= border(&joined) * 1e-3, "{name}");
            }
        }
    }
}

#[test]
fn folded_oo_keeps_same_fill_across_render_scales() {
    use layer_core::authored::vector::{MaskCache, OutlineBudget, PlanOp, region};
    use layer_text::{ComposeInput, Composer, Outcome, Work};

    let (_, bytes, _) = described_library_face("arimo", 0);
    let mut fonts = layer_text::MemoryFontSource::new();
    fonts.add_font_bytes(bytes.into(), 0, Some("arimo"), layer_text::FontOrigin::Library, false).unwrap();
    let arimo = fonts.candidates_slice()[0].descriptor.clone();
    let black = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0., 0., 0., 1.]), unknown: None })]));
    let style = CharStyle { size: Some(100.0), paint: Some(black), ..CharStyle::new(0) };
    let h_story = Story::plain("H", arimo.clone(), style.clone(), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let (obj, id) = compose_real_text(&fonts, h_story, Frame::point(), tx(100.0, 200.0));
    let bent = obj.bend_text(id, Some((3, false, -1.0))).unwrap();

    let oo_story = Story::plain("OO          ", arimo, style, ParagraphStyle::default(), WritingMode::HorizontalTb)
        .unwrap()
        .restyle_chars(1, 2, |c, _| c.baseline_shift = Some(Length::px(13.0)))
        .unwrap()
        .restyle_chars(0, 12, |c, _| c.tracking = Some(Length::px(-10.8)))
        .unwrap();
    let input = ComposeInput::new(Arc::new(oo_story.clone()), Arc::new(Frame::point())).with_placement(tx(100.0, 200.0));
    let Outcome::Ready(prop) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("compose OO") };
    let bent_oo = bent.replace_text(id, &oo_story, &Frame::point(), &prop.result, &[], tx(100.0, 200.0)).unwrap();

    let plan = bent_oo.draw_plan();
    let PlanOp::Paint { mask, suffix, .. } = plan.ops.iter().find(|op| matches!(op, PlanOp::Paint { .. })).unwrap() else { unreachable!() };
    let maps = plan.suffix_maps(*suffix).unwrap();
    for scale in [0.25, 1.0, 4.0] {
        let tol = 0.25 / scale;
        let mapped = layer_core::authored::vector::resolve_mapped_mask(
            &plan,
            *mask,
            &maps,
            tol,
            &mut 1,
            &mut MaskCache::default(),
            &mut OutlineBudget::default(),
        );
        assert!(region::point_in_rings([156.75, 215.0], &mapped), "OO lost fill at scale {scale}");
    }
}
