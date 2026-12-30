use crate::{SvgImportLimits, import_svg_bytes, import_svg_bytes_with_fonts};
use layer_core::authored::text::{
    BoxSizing, FitAdjust, Frame, FrameKind, GlyphOrientation, Length, LengthUnit, Padding,
    PathAlign, ResultMode, SpanBody, Story, TextAlign, TextDirection, TextItem, TextResult,
    TextState, TreatmentUnit, UprightMode, WritingMode,
};
use layer_core::authored::vector::Record;
use layer_core::authored::{ImportReportKind, ImportTextSetting, OccurrenceContent};
use layer_text::{FaceKey, FontDataSource, FontOrigin, MemoryFontSource, describe_font};
use std::sync::{Arc, OnceLock, atomic::AtomicBool};

pub fn test_fonts() -> &'static MemoryFontSource {
    static FONTS: OnceLock<MemoryFontSource> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut src = MemoryFontSource::new();
        let lib = font_library::library();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library");
        for id in [
            "arimo",
            "open-sans",
            "eb-garamond",
            "noto-serif-cjk",
            "noto-kufi-arabic",
            "bangers",
        ] {
            let Some(font) = lib.font(id) else { continue };
            for face in &font.faces {
                let Some(packed) = &face.packed else { continue };
                let path = root.join(&packed.file);
                let Ok(woff2) = std::fs::read(&path) else { continue };
                let Ok(bytes) = lib.unpack(&woff2) else { continue };
                let arc_bytes: Arc<[u8]> = Arc::from(bytes);
                let Some(mut cand) = describe_font(
                    Arc::clone(&arc_bytes),
                    0,
                    Some(face.sha256),
                    Some(id),
                    FontOrigin::Library,
                ) else {
                    continue;
                };
                let key = FaceKey((src.candidates_slice().len() as u64) + 1);
                cand.key = key;
                cand.catalog_order = key.0 as u32;
                src.add_candidate(
                    cand,
                    FontDataSource::WholeFile {
                        bytes: arc_bytes,
                        face_index: 0,
                        digest: Some(face.sha256),
                        digest_checked: true,
                    },
                );
            }
        }
        src
    })
}

fn first_text_item(doc: &layer_core::Document) -> (&TextItem, &Story, &Frame, Option<&TextResult>) {
    let scene = doc.scene();
    for &occ in scene.order() {
        let Some(occ_rec) = doc.artwork.occurrences.get(occ) else {
            continue;
        };
        let OccurrenceContent::Vector(vh) = occ_rec.content else {
            continue;
        };
        let Some(vec_obj) = doc.artwork.vectors.get(vh) else {
            continue;
        };
        for (_, rec) in vec_obj.records() {
            if let Record::Text(t) = rec {
                let TextState::Editable { story, frame, result } = t.state() else {
                    panic!("expected editable text item");
                };
                return (t, story, frame, result.as_deref());
            }
        }
    }
    panic!("no TextItem found in imported SVG document");
}

fn collect_all_texts(doc: &layer_core::Document) -> Vec<&TextItem> {
    let mut out = Vec::new();
    let scene = doc.scene();
    for &occ in scene.order().iter().rev() {
        let Some(occ_rec) = doc.artwork.occurrences.get(occ) else {
            continue;
        };
        let OccurrenceContent::Vector(vh) = occ_rec.content else {
            continue;
        };
        let Some(vec_obj) = doc.artwork.vectors.get(vh) else {
            continue;
        };
        for (_, rec) in vec_obj.records().rev() {
            if let Record::Text(t) = rec {
                out.push(t.as_ref());
            }
        }
    }
    out
}

#[test]
fn rule1_collapsed_whitespace_display_none_soft_hyphen_bidi_and_emoji_indexing() {
    let cancel = AtomicBool::new(false);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="0 10 20 30" y="50" font-family="Arimo" font-size="20">A  B</text>
    </svg>"#;
    let out = import_svg_bytes_with_fonts(svg, "rule1.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, story, frame, res) = first_text_item(&out.document);
    assert_eq!(frame.kind, FrameKind::Point);
    assert_eq!(story.text.as_ref(), "A B");
    let res = res.expect("rule1 must compose");
    let b_cluster = res
        .clusters
        .iter()
        .find(|c| c.source.base.start == 2)
        .expect("B must have a cluster at byte 2");
    assert!(
        (b_cluster.origin[0] - 20.0).abs() < 0.1,
        "B must land at x=20, got {} (spans={:?}, clusters={:?})",
        b_cluster.origin[0],
        story.spans,
        res.clusters.iter().map(|c| (c.source.base.start, c.origin, c.advance)).collect::<Vec<_>>()
    );

    let svg_skip = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"120\">\
        <text x=\"0 50 100\" y=\"40\" font-family=\"Arimo\" font-size=\"20\">\
        A<tspan display=\"none\">XYZ</tspan>\u{00AD}\u{200F}😀B</text>\
    </svg>";
    let out2 = import_svg_bytes_with_fonts(
        svg_skip.as_bytes(),
        "skip.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, story2, _, _) = first_text_item(&out2.document);
    assert!(!story2.text.contains("XYZ"));
    let emoji_byte = story2.text.find('😀').unwrap() as u64;
    let b_byte = story2.text.find('B').unwrap() as u64;
    let emoji_pen = story2
        .spans
        .iter()
        .find_map(|sp| match &sp.body {
            SpanBody::Pen(p) if sp.range.start == emoji_byte => Some(p),
            _ => None,
        })
        .expect("emoji gets index 1 (x=50)");
    assert_eq!(emoji_pen.x, Some(50.0));
    let b_pen2 = story2
        .spans
        .iter()
        .find_map(|sp| match &sp.body {
            SpanBody::Pen(p) if sp.range.start == b_byte => Some(p),
            _ => None,
        })
        .expect("B after 4-byte emoji gets code-point index 2 (x=100)");
    assert_eq!(b_pen2.x, Some(100.0));

    let svg_pre = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="10" y="30" xml:space="default" style="white-space:pre;inline-size:300px" font-family="Arimo" font-size="16">A  B
C</text>
    </svg>"#;
    let out3 = import_svg_bytes_with_fonts(svg_pre, "pre.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, story3, _, _) = first_text_item(&out3.document);
    assert_eq!(story3.text.as_ref(), "A  B\nC");
}

#[test]
fn rule2_nested_lists_rotate_repeat_combining_marks_opacity_hidden_and_textlength() {
    let cancel = AtomicBool::new(false);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="10 20 30 40" y="50" font-family="Arimo" font-size="20">A<tspan x="100">BC</tspan>D</text>
    </svg>"#;
    let out = import_svg_bytes_with_fonts(svg, "nested.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (item, story, _, _) = first_text_item(&out.document);
    assert_eq!(story.text.as_ref(), "ABCD");
    assert!((item.placement.0[4] - 10.0).abs() < 1e-6);
    assert!((item.placement.0[5] - 50.0).abs() < 1e-6);
    let pen_x = |byte: u64| -> Option<f64> {
        story.spans.iter().find_map(|sp| match &sp.body {
            SpanBody::Pen(p) if sp.range.start == byte => p.x,
            _ => None,
        })
    };
    assert_eq!(pen_x(1), Some(90.0));
    assert_eq!(pen_x(2), Some(20.0));
    assert_eq!(pen_x(3), Some(30.0));

    let svg_rot = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="20" y="60" rotate="10 25" font-family="Arimo" font-size="20">ABCD</text>
    </svg>"#;
    let out_rot = import_svg_bytes_with_fonts(
        svg_rot,
        "rot.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, story_rot, _, res_rot) = first_text_item(&out_rot.document);
    assert!(matches!(res_rot.map(TextResult::mode), Some(ResultMode::Native)));
    let repeat_tr = story_rot
        .spans
        .iter()
        .find_map(|sp| match &sp.body {
            SpanBody::Treatment(t) if sp.range == layer_core::authored::text::TextRange::new(1, 3) => {
                Some(t.as_ref())
            }
            _ => None,
        })
        .expect("repeated tail B..D gets one EachLetter treatment");
    assert_eq!(repeat_tr.unit, Some(TreatmentUnit::EachLetter));
    assert!((repeat_tr.transform.unwrap().turn - 25.0_f64.to_radians()).abs() < 1e-5);

    let svg_fx = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="10" y="60" font-family="Arimo" font-size="20">
            <tspan opacity="0.6">A<tspan opacity="0.5">B</tspan></tspan><tspan visibility="hidden">C</tspan>
        </text>
    </svg>"#;
    let out_fx = import_svg_bytes_with_fonts(
        svg_fx,
        "fx.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, story_fx, _, res_fx) = first_text_item(&out_fx.document);
    assert_eq!(story_fx.text.as_ref(), "ABC");
    assert!(matches!(res_fx.map(TextResult::mode), Some(ResultMode::Native)));
    let opacities: Vec<f64> = story_fx
        .spans
        .iter()
        .filter_map(|sp| match &sp.body {
            SpanBody::Treatment(t) => t.opacity,
            _ => None,
        })
        .collect();
    assert_eq!(opacities, vec![0.6, 0.5]);
    assert!(story_fx.spans.iter().any(|sp| {
        matches!(&sp.body, SpanBody::Treatment(t) if t.hidden == Some(true) && sp.range.start == 2)
    }));

    let svg_fit = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <text x="10" y="60" textLength="240" lengthAdjust="spacingAndGlyphs" font-family="Arimo" font-size="20">
            Hello <tspan textLength="90" lengthAdjust="spacing">World</tspan>
        </text>
    </svg>"#;
    let out_fit = import_svg_bytes_with_fonts(
        svg_fit,
        "fit.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, story_fit, _, res_fit) = first_text_item(&out_fit.document);
    let fits: Vec<(f64, FitAdjust)> = story_fit
        .spans
        .iter()
        .filter_map(|sp| match &sp.body {
            SpanBody::Fit(f) => Some((f.length, f.adjust.unwrap_or(FitAdjust::Spacing))),
            _ => None,
        })
        .collect();
    assert_eq!(
        fits,
        vec![
            (240.0, FitAdjust::Stretch),
            (90.0, FitAdjust::Spacing),
        ]
    );
    let res_fit = res_fit.expect("FitSpan composed to SourceOutlines");
    assert_eq!(res_fit.mode(), ResultMode::SourceOutlines);
    assert!(!res_fit.playback.ink.is_empty());
}

#[test]
fn rule3_textpath_attributes_windows_pathlength_and_stretch_fallback() {
    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200">
        <defs>
            <path id="curve1" d="M 20 120 Q 200 20 380 120"/>
            <path id="curve2" d="M 20 160 L 220 160" pathLength="100"/>
        </defs>
        <text font-family="Arimo" font-size="18" text-anchor="middle">
            <textPath xlink:href="#curve1" startOffset="30%" side="right" dominant-baseline="central">Centered on curve</textPath>
        </text>
        <text font-family="Arimo" font-size="18">
            <textPath href="#curve2" startOffset="25">Scaled offset</textPath>
        </text>
    </svg>"##;
    let out = import_svg_bytes_with_fonts(
        svg,
        "path.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts = collect_all_texts(&out.document);
    assert_eq!(texts.len(), 2);

    let TextState::Editable { frame: f0, result: r0, .. } = texts[0].state() else {
        panic!("expected editable path text 0");
    };
    assert_eq!(f0.kind, FrameKind::Path);
    assert_eq!(f0.path_flags, Some(1));
    assert_eq!(f0.path_align, Some(PathAlign::Center));
    assert_eq!(f0.start, None);
    let end_frac = f0.end.expect("symmetric window end at 0.6");
    assert_eq!(end_frac.unit, LengthUnit::Fraction);
    assert!((end_frac.value - 0.6).abs() < 1e-6);
    assert_eq!(r0.as_ref().unwrap().mode(), ResultMode::Native);

    let TextState::Editable { frame: f1, result: r1, .. } = texts[1].state() else {
        panic!("expected editable path text 1");
    };
    assert_eq!(f1.kind, FrameKind::Path);
    let start_px = f1.start.expect("startOffset scaled by real_len/pathLength");
    assert_eq!(start_px.unit, LengthUnit::Px);
    assert!((start_px.value - 50.0).abs() < 0.25);
    assert_eq!(r1.as_ref().unwrap().mode(), ResultMode::Native);

    let svg_stretch = br##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120">
        <defs><path id="p" d="M 10 80 L 290 80"/></defs>
        <text font-family="Arimo" font-size="20">
            <textPath href="#p" method="stretch">Stretched</textPath>
        </text>
    </svg>"##;
    let out_s = import_svg_bytes_with_fonts(
        svg_stretch,
        "stretch.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    assert_eq!(out_s.document.artwork.objects.iter().count(), 1);
    assert!(
        out_s
            .report
            .items
            .iter()
            .any(|i| i.kind == ImportReportKind::TextAsPixels),
        "method=stretch with ink picture must report TextAsPixels: {:?}",
        out_s.report.items
    );
}

#[test]
fn wrapped_text_inline_size_shape_inside_subtract_and_inkscape_fallback_dedup() {
    let cancel = AtomicBool::new(false);

    let svg_inline = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="160">
        <text x="20" y="40" style="inline-size:180px;font-family:Arimo;font-size:18px">
            <tspan x="20" y="40">First wrapped line </tspan>
            <tspan x="20" y="64">continues smoothly</tspan>
        </text>
    </svg>"#;
    let out_in = import_svg_bytes_with_fonts(
        svg_inline,
        "inline.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_in, f_in, r_in) = first_text_item(&out_in.document);
    assert_eq!(f_in.kind, FrameKind::Box);
    assert_eq!(f_in.sizing, Some(BoxSizing::AutoBlock));
    assert_eq!(s_in.text.as_ref(), "First wrapped line continues smoothly");
    assert!(s_in.spans.is_empty());
    assert_eq!(r_in.unwrap().mode(), ResultMode::Native);

    let svg_rect_inside = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200">
        <defs><rect id="box1" x="20" y="20" width="240" height="140"/></defs>
        <text style="shape-inside:url(#box1);shape-padding:10px;font-family:Arimo;font-size:16px">
            <tspan x="30" y="44">Inkscape stores wrapped </tspan>
            <tspan x="30" y="66">fallback lines once</tspan>
        </text>
    </svg>"#;
    let out_box = import_svg_bytes_with_fonts(
        svg_rect_inside,
        "rect-inside.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_box, s_box, f_box, r_box) = first_text_item(&out_box.document);
    assert_eq!(f_box.kind, FrameKind::Area);
    assert_eq!(f_box.regions.as_ref().unwrap()[0].padding, Padding::Disk(10.0));
    let box_first_y = ti_box.placement.map(r_box.unwrap().fragments[0].origin)[1];
    assert!((box_first_y - 44.0).abs() < 0.02, "first baseline should match Inkscape y=44, got {box_first_y}");
    assert_eq!(s_box.text.as_ref(), "Inkscape stores wrapped fallback lines once");
    assert_eq!(r_box.unwrap().mode(), ResultMode::Native);

    let svg_area = br#"<svg xmlns="http://www.w3.org/2000/svg" width="420" height="260">
        <defs>
            <circle id="col1" cx="110" cy="130" r="90"/>
            <rect id="col2" x="230" y="40" width="160" height="180"/>
            <circle id="hole" cx="110" cy="130" r="24" style="shape-margin:6px"/>
        </defs>
        <text style="shape-inside:url(#col1) url(#col2);shape-subtract:url(#hole);shape-padding:4px;font-family:Arimo;font-size:16px">
            Two chained shapes with a circular hole in the middle so words flow around it cleanly into the second column.
        </text>
    </svg>"#;
    let out_area = import_svg_bytes_with_fonts(
        svg_area,
        "area.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, _, f_area, r_area) = first_text_item(&out_area.document);
    assert_eq!(f_area.kind, FrameKind::Area);
    assert_eq!(f_area.regions.as_ref().unwrap().len(), 2);
    let excl = f_area.exclusions.as_ref().unwrap();
    assert_eq!(excl.len(), 1);
    assert!((excl[0].distance - 6.0).abs() < 1e-6);
    let r_area = r_area.expect("area text composed natively through layer-text AreaSources");
    assert_eq!(r_area.mode(), ResultMode::Native);
    assert!(!r_area.playback.ink.is_empty());
    assert!(out_area.report.is_clean(), "native area text needs no TextInShape notice: {:?}", out_area.report);

    let svg_flow = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200">
        <flowRoot style="font-family:Arimo;font-size:18px;line-height:0.01%">
            <flowRegion><rect x="20" y="20" width="260" height="150"/></flowRegion>
            <flowPara style="line-height:1.3">First comic paragraph.</flowPara>
            <flowPara style="line-height:1.3">Second comic paragraph.</flowPara>
        </flowRoot>
    </svg>"#;
    let out_flow = import_svg_bytes_with_fonts(
        svg_flow,
        "flow.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_flow, f_flow, r_flow) = first_text_item(&out_flow.document);
    assert_eq!(f_flow.kind, FrameKind::Area);
    assert_eq!(s_flow.text.as_ref(), "First comic paragraph.\nSecond comic paragraph.");
    assert_eq!(r_flow.unwrap().mode(), ResultMode::Native);
}

#[test]
fn multiline_point_text_kerning_as_positions_and_inkscape_raised_dy() {
    let cancel = AtomicBool::new(false);

    let svg_lines = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="320" height="160">
        <text x="24" y="40" font-family="Arimo" font-size="20">
            <tspan sodipodi:role="line" x="24" y="40">Line one</tspan>
            <tspan sodipodi:role="line" x="24" y="68">Line two</tspan>
            <tspan sodipodi:role="line" x="24" y="110">Paragraph two</tspan>
        </text>
    </svg>"#;
    let out_lines = import_svg_bytes_with_fonts(
        svg_lines,
        "lines.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_lines, f_lines, r_lines) = first_text_item(&out_lines.document);
    assert_eq!(f_lines.kind, FrameKind::Point);
    assert_eq!(s_lines.text.as_ref(), "Line one\nLine two\nParagraph two");
    assert!(s_lines.spans.is_empty(), "uniform lines must not leave PenSpans: {:?}", s_lines.spans);
    assert_eq!(s_lines.chars[0].leading, Some(Length::px(28.0)));
    assert_eq!(r_lines.unwrap().mode(), ResultMode::Native);

    let svg_pljava = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text x="20" y="70" font-family="Arimo" font-size="28" dx="0 0 -2 0" dy="0 0 -4 4">plJa</text>
    </svg>"#;
    let out_pl = import_svg_bytes_with_fonts(
        svg_pljava,
        "pljava.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_pl, _, r_pl) = first_text_item(&out_pl.document);
    assert_eq!(s_pl.text.as_ref(), "plJa");
    assert!(
        s_pl.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Pen(p) if p.dx.is_some() && p.dy.is_some())),
        "dy shift must stay in S7.2 PenSpan: {:?}",
        s_pl.spans
    );
    assert!(
        s_pl.chars.iter().all(|c| c.baseline_shift.is_none()),
        "dy must not synthesize C8 baseline_shift: {:?}",
        s_pl.chars
    );
    assert_eq!(r_pl.unwrap().mode(), ResultMode::SourceOutlines);

    let svg_aff = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text x="20" y="70" font-family="Arimo" font-size="24">AV<tspan x="49.5px 65.5px " y="70px 70px ">AT</tspan></text>
    </svg>"#;
    let out_aff = import_svg_bytes_with_fonts(
        svg_aff,
        "affinity.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_aff, _, r_aff) = first_text_item(&out_aff.document);
    assert_eq!(s_aff.text.as_ref(), "AVAT");
    assert!(
        s_aff.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pair(_))),
        "Affinity mid-word x kerning must emit PairSpan: {:?}",
        s_aff.spans
    );
    assert!(
        !s_aff.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))),
        "Affinity mid-word x kerning must leave zero PenSpans: {:?}",
        s_aff.spans
    );
    assert_eq!(r_aff.unwrap().mode(), ResultMode::Native);
}

#[test]
fn vertical_combined_group_font_table_embedded_woff2_and_capy_save_reopen() {
    let cancel = AtomicBool::new(false);

    let svg_vert_g = concat!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="180" height="260">"##,
        r##"<defs><rect id="capy-area-1" x="0" y="0" width="100" height="220"/></defs>"##,
        r##"<g transform="matrix(1,0,0,1,40,16)">"##,
        r##"<text data-capy-frame="box" writing-mode="vertical-rl" xml:space="preserve" style="shape-inside:url(#capy-area-1);writing-mode:vertical-rl">"##,
        r##"<tspan><tspan x="87" y="0" font-family="'Capy Serif CJK', serif" font-size="26">第</tspan>"##,
        r##"<tspan x="87" y="52" font-family="'Capy Serif CJK', serif" font-size="26">話縦書</tspan></tspan></text>"##,
        r##"<text x="87" y="46.8" data-capy-upright="3:12" text-anchor="middle" xml:space="preserve"><tspan font-family="'Capy Serif CJK', serif" font-size="26">12</tspan></text>"##,
        r##"</g></svg>"##,
    )
    .as_bytes();
    let out_vg = import_svg_bytes_with_fonts(
        svg_vert_g,
        "vert-capy.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_vg, s_vg, f_vg, r_vg) = first_text_item(&out_vg.document);
    assert_eq!(f_vg.kind, FrameKind::Box);
    assert_eq!(f_vg.size, Some([100.0, 220.0]));
    assert!((ti_vg.placement.0[4] - 40.0).abs() < 1e-6);
    assert!((ti_vg.placement.0[5] - 16.0).abs() < 1e-6);
    assert_eq!(s_vg.writing, Some(WritingMode::VerticalRl));
    assert_eq!(s_vg.text.as_ref(), "第12話縦書");
    assert!(s_vg.spans.iter().any(|sp| {
        matches!(sp.body, SpanBody::Upright(u) if u.mode == UprightMode::Combine)
            && &s_vg.text[sp.range.start as usize..(sp.range.start + sp.range.len) as usize] == "12"
    }));
    assert_eq!(r_vg.unwrap().mode(), ResultMode::Native);

    let svg_legacy_v = r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="220">
        <text x="80" y="20" style="writing-mode:tb;glyph-orientation-vertical:0;font-family:'Helvetica',sans-serif;font-size:20px">AB<tspan style="text-combine-upright:all">99</tspan></text>
        <text x="140" y="180" font-family="Arial-BoldMT" font-size="22" direction="rtl" text-anchor="start">مرحبا</text>
    </svg>"##.as_bytes();
    let out_lv = import_svg_bytes_with_fonts(
        svg_legacy_v,
        "legacy-v.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts_lv = collect_all_texts(&out_lv.document);
    assert_eq!(texts_lv.len(), 2);
    let TextState::Editable { story: s0, .. } = texts_lv[0].state() else {
        panic!("expected editable");
    };
    assert_eq!(s0.writing, Some(WritingMode::VerticalRl));
    assert_eq!(s0.chars[0].orientation, Some(GlyphOrientation::Upright));
    assert_eq!(s0.fonts[0].families[0].as_ref(), "Helvetica");
    assert!(s0.chars[0].stand_in.is_some(), "Helvetica must use C23 StandIn while keeping Helvetica in D1");
    let TextState::Editable { story: s1, .. } = texts_lv[1].state() else {
        panic!("expected editable");
    };
    assert_eq!(s1.fonts[0].postscript.as_deref(), Some("Arial-BoldMT"));
    assert_eq!(s1.fonts[0].weight, Some(700.0));
    assert_eq!(s1.paragraphs[0].direction, Some(TextDirection::Rtl));
    assert_eq!(
        s1.paragraphs[0].alignment.unwrap_or(TextAlign::Start),
        TextAlign::Start
    );

    let woff2_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/library")
        .join(
            font_library::library()
                .font("bangers")
                .unwrap()
                .faces[0]
                .packed
                .as_ref()
                .unwrap()
                .file
                .as_str(),
        );
    let woff2_bytes = std::fs::read(&woff2_path).unwrap();
    let b64 = encode_base64(&woff2_bytes);
    let svg_embed = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
            <style>@font-face {{ font-family: 'CustomEmbedded'; src: url('data:font/woff2;base64,{b64}'); }}</style>
            <text x="20" y="70" font-family="CustomEmbedded" font-size="32">EMBEDDED!</text>
        </svg>"#
    );
    let out_emb = import_svg_bytes(
        svg_embed.as_bytes(),
        "embed.svg",
        &SvgImportLimits::default(),
        &cancel,
    )
    .unwrap();
    let (_, s_emb, _, r_emb) = first_text_item(&out_emb.document);
    assert_eq!(s_emb.fonts[0].families[0].as_ref(), "CustomEmbedded");
    assert!(s_emb.chars[0].stand_in.is_none());
    let r_emb = r_emb.expect("embedded @font-face must compose even when caller_fonts is None");
    assert_eq!(r_emb.mode(), ResultMode::Native);
    assert!(!r_emb.playback.ink.is_empty());

    let reopened = crate::faithful_tests::saved_and_reopened(&out_vg.document);
    let (_, s_re, f_re, r_re) = first_text_item(&reopened);
    assert_eq!(s_re.text.as_ref(), "第12話縦書");
    assert_eq!(f_re.kind, FrameKind::Box);
    assert_eq!(r_re.unwrap().mode(), ResultMode::Native);

    let _ = ImportTextSetting::Spacing;
}

#[test]
fn bundled_weights_synthesis_cjk_and_standin_resolve_exact_faces() {
    use layer_core::authored::text::Tag4;
    let cancel = AtomicBool::new(false);
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="240">
        <text x="10" y="40" font-family="Open Sans" font-size="24" font-weight="700">Bold Open</text>
        <text x="10" y="90" font-family="Bangers" font-size="28" font-weight="700">BOLD BANGERS</text>
        <text x="10" y="140" font-family="Capy Serif CJK" font-size="24">東京</text>
        <text x="10" y="190" font-family="Arial-BoldMT" font-size="22">PostScript Bold</text>
    </svg>"##;
    let out = import_svg_bytes_with_fonts(
        svg.as_bytes(),
        "fonts.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts = collect_all_texts(&out.document);
    assert_eq!(texts.len(), 4);

    let TextState::Editable { story: s0, result: r0, .. } = texts[0].state() else { panic!() };
    assert_eq!(s0.fonts[0].catalog.as_deref(), Some("open-sans"));
    assert!(s0.chars[0].stand_in.is_none());
    assert!(s0.chars[0].axes.as_deref().unwrap().contains(&(Tag4(*b"wght"), 700.0)));
    assert_eq!(r0.as_ref().unwrap().faces[0].descriptor.catalog.as_deref(), Some("open-sans"));

    let TextState::Editable { story: s1, result: r1, .. } = texts[1].state() else { panic!() };
    assert_eq!(s1.fonts[0].catalog.as_deref(), Some("bangers"));
    assert!(s1.chars[0].stand_in.is_none());
    assert_eq!(s1.chars[0].synthesis, Some(1));
    assert_eq!(r1.as_ref().unwrap().faces[0].descriptor.catalog.as_deref(), Some("bangers"));

    let TextState::Editable { story: s2, result: r2, .. } = texts[2].state() else { panic!() };
    assert_eq!(s2.fonts[0].catalog.as_deref(), Some("noto-serif-cjk"));
    assert!(s2.chars[0].stand_in.is_none());
    assert_eq!(r2.as_ref().unwrap().faces[0].descriptor.catalog.as_deref(), Some("noto-serif-cjk"));

    let TextState::Editable { story: s3, result: r3, .. } = texts[3].state() else { panic!() };
    assert!(s3.fonts[0].catalog.is_none());
    assert_eq!(s3.fonts[0].postscript.as_deref(), Some("Arial-BoldMT"));
    let si = s3.chars[0].stand_in.as_ref().expect("Arial-BoldMT stand-in");
    assert!(si.axes.contains(&(Tag4(*b"wght"), 700.0)));
    let f3 = &r3.as_ref().unwrap().faces[0];
    assert_eq!(f3.descriptor.catalog.as_deref(), Some("arimo"));
    assert!(f3.axes.contains(&(Tag4(*b"wght"), 700.0)));
}

#[test]
fn wrapped_first_baseline_alignment_and_drawn_bold_advance_em() {
    let cancel = AtomicBool::new(false);
    let svg_box_aligned = br##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="180">
        <defs><rect id="b" x="20" y="20" width="300" height="140"/></defs>
        <text style="font-family:'Open Sans';font-size:18px;shape-inside:url(#b);shape-padding:14px">
            <tspan x="34" y="50">Positioned line one </tspan>
            <tspan x="34" y="74">and line two.</tspan>
        </text>
    </svg>"##;
    let out_a = import_svg_bytes_with_fonts(
        svg_box_aligned,
        "box_a.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_a, _, _, r_a) = first_text_item(&out_a.document);
    let y_a = ti_a.placement.map(r_a.unwrap().fragments[0].origin)[1];
    assert!((y_a - 50.0).abs() < 0.02, "first baseline should match fallback y=50, got {y_a}");

    let svg_box_plain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="180">
        <defs><rect id="b" x="20" y="20" width="300" height="140"/></defs>
        <text style="font-family:'Open Sans';font-size:18px;shape-inside:url(#b);shape-padding:14px">Unpositioned wrapped text.</text>
    </svg>"##;
    let out_p = import_svg_bytes_with_fonts(
        svg_box_plain,
        "box_p.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_p, _, f_p, _) = first_text_item(&out_p.document);
    assert_eq!(f_p.kind, FrameKind::Area);
    assert_eq!(f_p.regions.as_ref().unwrap()[0].padding, Padding::Disk(14.0));
    assert!(ti_p.placement.0[5].abs() < 1e-4, "area frame keeps text world placement");

    let svg_flow_aligned = br##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="180">
        <flowRoot style="font-family:'Arimo';font-size:16px">
            <flowRegion><rect x="20" y="100" width="300" height="60"/></flowRegion>
            <flowPara x="20" y="122">Positioned flowRoot line.</flowPara>
        </flowRoot>
    </svg>"##;
    let out_f = import_svg_bytes_with_fonts(
        svg_flow_aligned,
        "flow_a.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_f, _, _, r_f) = first_text_item(&out_f.document);
    let y_f = ti_f.placement.map(r_f.unwrap().fragments[0].origin)[1];
    assert!((y_f - 122.0).abs() < 0.02, "flowRoot baseline should match y=122, got {y_f}");

    let bold_ls = 34.0 * layer_text::bold::ADVANCE_EM;
    let bold_plus = 2.0 + bold_ls;
    let svg_bold = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="420" height="260">
            <text x="10" y="40" font-family="Bangers" font-size="34" font-weight="700" data-capy-bold="wide" letter-spacing="{bold_ls:.4}">BOOM!</text>
            <text x="10" y="90" font-family="Bangers" font-size="34" font-weight="700" data-capy-bold="wide" letter-spacing="{bold_plus:.4}">WIDE!</text>
            <text x="10" y="140" font-family="Bangers" font-size="34" font-weight="700">PLAIN!</text>
            <text x="10" y="190" font-family="Noto Kufi Arabic" font-size="28" font-weight="700" data-capy-bold="1" style="font-variation-settings:&quot;wght&quot; 400" letter-spacing="1.5">مرحبا</text>
        </svg>"##
    );
    let out_b = import_svg_bytes_with_fonts(
        svg_bold.as_bytes(),
        "bold.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts = collect_all_texts(&out_b.document);
    assert_eq!(texts.len(), 4);
    let TextState::Editable { story: s0, .. } = texts[0].state() else { panic!() };
    assert_eq!(s0.chars[0].synthesis, Some(1));
    assert_eq!(s0.chars[0].tracking, None);
    let TextState::Editable { story: s1, .. } = texts[1].state() else { panic!() };
    let tr1 = s1.chars[0].tracking.expect("extra tracking preserved");
    assert!((tr1.value - 2.0).abs() < 1e-2, "expected 2px tracking, got {tr1:?}");
    let TextState::Editable { story: s2, .. } = texts[2].state() else { panic!() };
    assert_eq!(s2.chars[0].synthesis, Some(1));
    assert_eq!(s2.chars[0].tracking, None);
    let TextState::Editable { story: s3, .. } = texts[3].state() else { panic!() };
    assert_eq!(s3.chars[0].synthesis, Some(1));
    let tr3 = s3.chars[0].tracking.expect("joined script keeps letter-spacing");
    assert!((tr3.value - 1.5).abs() < 1e-2, "expected 1.5px tracking on Arabic, got {tr3:?}");
}

#[test]
fn displaced_same_line_runs_keep_s72_positions_in_rtl_and_ltr_wrapped_and_point_text() {
    let cancel = AtomicBool::new(false);
    let svg_rtl_box = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <defs><rect id="capy-area-1" x="0" y="0" width="280" height="80"/></defs>
        <text transform="matrix(1,0,0,1,20,24)" data-capy-frame="box" direction="rtl" unicode-bidi="embed" xml:space="preserve" style="shape-inside:url(#capy-area-1)">
            <tspan direction="rtl" unicode-bidi="embed" text-anchor="start"><tspan x="280" y="25.977" font-family="'Noto Kufi Arabic', sans-serif" font-size="28" xml:lang="ar" style="font-variation-settings:&quot;wght&quot; 400" fill="#1a1f29">مرحبا </tspan><tspan x="174.857" y="25.977" font-family="'Noto Kufi Arabic', sans-serif" font-size="28" xml:lang="ar" style="font-variation-settings:&quot;wght&quot; 400" fill="#1a1f29"> بالعالم</tspan></tspan>
        </text>
    </svg>"##;
    let out_rtl = import_svg_bytes_with_fonts(
        svg_rtl_box.as_bytes(),
        "rtl-gap.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (ti_rtl, s_rtl, f_rtl, r_rtl) = first_text_item(&out_rtl.document);
    assert_eq!(f_rtl.kind, FrameKind::Box);
    assert!((ti_rtl.placement.0[4] - 20.0).abs() < 1e-4 && (ti_rtl.placement.0[5] - 24.0).abs() < 1e-4);
    let second_start = s_rtl.text.find(" بالعالم").expect("second Arabic run") as u64;
    let pen_second = s_rtl
        .spans
        .iter()
        .find_map(|sp| match &sp.body {
            SpanBody::Pen(p) if sp.range.start == second_start => Some(p),
            _ => None,
        })
        .expect("second Arabic run must keep S7.2 PenSpan");
    assert!((pen_second.x.unwrap() - 174.857).abs() < 0.05);
    assert!((pen_second.y.unwrap() - 25.977).abs() < 0.05);
    let res_rtl = r_rtl.expect("source outlines composed");
    assert_eq!(res_rtl.mode(), ResultMode::SourceOutlines);
    let mut xs_by_inst: Vec<f64> = res_rtl
        .playback
        .instances
        .iter()
        .map(|inst| inst.transform.0[4])
        .collect();
    xs_by_inst.sort_by(|a, b| a.total_cmp(b));
    let has_left_of_gap = xs_by_inst.iter().any(|&x| x < 170.0);
    let has_right_of_gap = xs_by_inst.iter().any(|&x| x > 205.0);
    let overlaps_gap = xs_by_inst.iter().any(|&x| (176.0..=200.0).contains(&x));
    assert!(has_left_of_gap && has_right_of_gap && !overlaps_gap, "emoji gap must stay clear: {xs_by_inst:?}");
    assert!(
        out_rtl
            .report
            .items
            .iter()
            .any(|i| i.kind == ImportReportKind::TextSettingNotKept { setting: ImportTextSetting::Spacing })
    );

    let svg_ltr_box = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="100">
        <defs><rect id="b" x="0" y="0" width="280" height="80"/></defs>
        <text style="shape-inside:url(#b);font-family:Arimo;font-size:20px">
            <tspan x="0" y="24">Left </tspan><tspan x="160" y="24"> Right</tspan>
        </text>
    </svg>"##;
    let out_ltr = import_svg_bytes_with_fonts(
        svg_ltr_box,
        "ltr-gap.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_ltr, _, r_ltr) = first_text_item(&out_ltr.document);
    assert!(s_ltr.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Pen(p) if p.x.is_some_and(|x| (x - 160.0).abs() < 0.05))));
    assert_eq!(r_ltr.unwrap().mode(), ResultMode::SourceOutlines);

    let svg_rtl_point = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="100">
        <text direction="rtl" text-anchor="start" font-family="Noto Kufi Arabic" font-size="24">
            <tspan x="280" y="40">مرحبا </tspan><tspan x="160" y="40"> بالعالم</tspan>
        </text>
    </svg>"##;
    let out_pt = import_svg_bytes_with_fonts(
        svg_rtl_point.as_bytes(),
        "rtl-point-gap.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_pt, f_pt, r_pt) = first_text_item(&out_pt.document);
    assert_eq!(f_pt.kind, FrameKind::Point);
    assert!(s_pt.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Pen(p) if p.x.is_some_and(|x| (x - (-120.0)).abs() < 0.05))));
    assert_eq!(r_pt.unwrap().mode(), ResultMode::SourceOutlines);
}

#[test]
fn astra_fixes_1_2_3_textpath_siblings_no_empty_picture_and_marked_groups() {
    let cancel = AtomicBool::new(false);

    let svg_tp_lead = br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="100">
        <defs><path id="p" d="M 40 70 Q 120 20 200 70"/></defs>
        <text x="10" y="30" font-family="Arimo" font-size="18">Lead <textPath href="#p">Curve</textPath> Tail</text>
    </svg>"##;
    let out1 = import_svg_bytes_with_fonts(
        svg_tp_lead,
        "tp-lead-tail.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    assert!(
        collect_all_texts(&out1.document).is_empty(),
        "dependent Tail after textPath must rasterize whole <text> without dropping words"
    );
    assert!(
        out1.report.items.iter().any(|i| i.kind == ImportReportKind::TextAsPixels),
        "rasterized <text> with dependent Tail must report TextAsPixels"
    );
    assert_eq!(out1.document.artwork.objects.iter().count(), 1);

    let svg_tp_indep = br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="100">
        <defs><path id="p" d="M 40 70 Q 120 20 200 70"/></defs>
        <text x="10" y="30" font-family="Arimo" font-size="18">Lead <textPath href="#p">Curve</textPath><tspan x="10" y="90">Tail</tspan></text>
    </svg>"##;
    let out1b = import_svg_bytes_with_fonts(
        svg_tp_indep,
        "tp-indep.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts1b = collect_all_texts(&out1b.document);
    assert_eq!(texts1b.len(), 3);
    let words1b: Vec<String> = texts1b
        .iter()
        .map(|t| match t.state() {
            TextState::Editable { story, .. } => story.text.to_string(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(words1b, vec!["Lead", "Curve", "Tail"]);

    let svg_fit = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60">
        <text x="10" y="35" font-family="Arimo" textLength="120">ABC</text>
    </svg>"#;
    let out2_no_fonts = import_svg_bytes(svg_fit, "no-fonts.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(
        collect_all_texts(&out2_no_fonts.document).is_empty(),
        "without fonts, no text with empty picture may enter drawing"
    );
    assert!(
        out2_no_fonts.document.artwork.objects.iter().count() == 0,
        "without fonts, no empty raster picture may be emitted"
    );
    assert!(
        !out2_no_fonts.report.items.iter().any(|i| i.kind == ImportReportKind::TextAsPixels),
        "TextAsPixels must not be reported without picture ink: {:?}",
        out2_no_fonts.report.items
    );
    assert!(
        out2_no_fonts.report.items.iter().any(|i| i.kind
            == ImportReportKind::TextSettingNotKept {
                setting: ImportTextSetting::Font
            }),
        "missing font must be reported: {:?}",
        out2_no_fonts.report.items
    );

    struct PendingFontSource;
    impl layer_text::FontSource for PendingFontSource {
        fn candidates(&self, _: &layer_text::Query) -> layer_text::Candidates {
            layer_text::Candidates {
                inventory_version: 1,
                pending_index: Some(layer_text::AssetTicket(0)),
                entries: Vec::new(),
            }
        }
        fn load(&self, key: layer_text::FaceKey) -> layer_text::Load {
            layer_text::Load::Pending(layer_text::AssetTicket(key.0))
        }
    }
    let pending_err = import_svg_bytes_with_fonts(
        svg_fit,
        "pending.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(&PendingFontSource),
    );
    assert!(matches!(pending_err, Err(crate::SvgImportError::PendingFonts)));

    let svg_vert_unmarked = r##"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="180">
        <g>
            <text x="160" y="20" style="writing-mode:vertical-rl;font-family:'Capy Serif CJK';font-size:24px">縦書</text>
            <text x="160" y="130" text-anchor="middle" font-family="Arimo" font-size="18">SALE</text>
        </g>
    </svg>"##;
    let out3 = import_svg_bytes_with_fonts(
        svg_vert_unmarked.as_bytes(),
        "unmarked-sale.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts3 = collect_all_texts(&out3.document);
    assert_eq!(texts3.len(), 2, "unmarked SALE near vertical text must remain separate");
    let words3: Vec<String> = texts3
        .iter()
        .map(|t| match t.state() {
            TextState::Editable { story, .. } => story.text.to_string(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(words3, vec!["縦書", "SALE"]);

    let svg_tampered_mark = r##"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="180">
        <g>
            <text x="160" y="20" style="writing-mode:vertical-rl;font-family:'Capy Serif CJK';font-size:24px">縦書</text>
            <text x="160" y="130" data-capy-upright="99:SALE" text-anchor="middle" font-family="Arimo" font-size="18">SALE</text>
        </g>
    </svg>"##;
    let out3_bad = import_svg_bytes_with_fonts(
        svg_tampered_mark.as_bytes(),
        "bad-mark.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    assert_eq!(collect_all_texts(&out3_bad.document).len(), 2);

    let svg_emoji_marked = concat!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">"##,
        r##"<g transform="matrix(1,0,0,1,20,24)">"##,
        r##"<text xml:space="preserve"><tspan direction="rtl" unicode-bidi="embed" text-anchor="end">"##,
        r##"<tspan x="280" y="26" font-family="'Noto Kufi Arabic', sans-serif" font-size="28">مرحبا </tspan>"##,
        r##"<tspan x="174" y="26" font-family="'Noto Kufi Arabic', sans-serif" font-size="28"> بالعالم</tspan>"##,
        r##"</tspan></text>"##,
        r##"<g data-capy-emoji="11:😀"><path d="M 180 4 L 204 4 L 204 28 L 180 28 Z" fill="#ffcc00"/></g>"##,
        r##"</g></svg>"##,
    );
    let out3_emoji = import_svg_bytes_with_fonts(
        svg_emoji_marked.as_bytes(),
        "marked-emoji.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let (_, s_em, _, r_em) = first_text_item(&out3_emoji.document);
    assert_eq!(s_em.text.as_ref(), "مرحبا 😀 بالعالم");
    assert_eq!(r_em.unwrap().mode(), ResultMode::Native);
    let path_count: usize = out3_emoji
        .document
        .artwork
        .vectors
        .iter()
        .map(|(_, _, vo)| vo.paths().count())
        .sum();
    assert_eq!(path_count, 0, "marked emoji fallback paths must stay out when emoji is restored");
}

#[test]
fn rasterized_text_cases_keep_visible_ink_for_patterns_filters_masks_and_textpath() {
    let cancel = AtomicBool::new(false);
    let cases: [(&str, &[u8], ImportReportKind); 5] = [
        (
            "pattern",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="90">
                <defs><pattern id="dots" width="8" height="8" patternUnits="userSpaceOnUse"><rect width="8" height="8" fill="#dbeafe"/><circle cx="4" cy="4" r="2.5" fill="#1d4ed8"/></pattern></defs>
                <text x="16" y="58" font-family="Arimo" font-size="36" font-weight="700" fill="url(#dots)">PATTERN</text>
            </svg>"##,
            ImportReportKind::PatternFillAsPixels,
        ),
        (
            "outline-grad",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="90">
                <defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="0"><stop offset="0%" stop-color="#ef4444"/><stop offset="100%" stop-color="#2563eb"/></linearGradient></defs>
                <text x="16" y="58" font-family="Arimo" font-size="36" font-weight="700" fill="url(#g)" stroke="#0f172a" stroke-width="2.5" stroke-dasharray="4 2" paint-order="stroke fill">OUTLINE</text>
            </svg>"##,
            ImportReportKind::PatternFillAsPixels,
        ),
        (
            "blur-group",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="90">
                <defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter></defs>
                <g filter="url(#blur)"><text x="16" y="58" font-family="Arimo" font-size="34" fill="#1e293b">Blurred</text></g>
            </svg>"##,
            ImportReportKind::TextAsPixels,
        ),
        (
            "mask-group",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="90">
                <defs>
                    <linearGradient id="fade"><stop offset="0%" stop-color="white"/><stop offset="100%" stop-color="#444"/></linearGradient>
                    <mask id="soft"><rect width="240" height="90" fill="url(#fade)"/></mask>
                </defs>
                <g mask="url(#soft)"><text x="16" y="58" font-family="Arimo" font-size="34" fill="#0f766e">Masked</text></g>
            </svg>"##,
            ImportReportKind::TextAsPixels,
        ),
        (
            "textpath-before-after",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="280" height="100">
                <defs><path id="p" d="M 80 68 Q 140 24 200 68"/></defs>
                <text x="12" y="68" font-family="Arimo" font-size="20" fill="#1e293b">Lead <textPath href="#p">Curve</textPath> Tail</text>
            </svg>"##,
            ImportReportKind::TextAsPixels,
        ),
    ];

    for (label, svg, expected_note) in cases {
        let out = import_svg_bytes_with_fonts(
            svg,
            &format!("{label}.svg"),
            &SvgImportLimits::default(),
            &cancel,
            Some(test_fonts()),
        )
        .unwrap();
        assert_eq!(
            out.document.artwork.objects.iter().count(),
            1,
            "{label}: rasterized text must produce a visible image layer"
        );
        let img = &out.document.artwork.objects.iter().next().unwrap().2.image;
        assert!(
            img.extent[0] >= 40 && img.extent[1] >= 12,
            "{label}: rasterized text crop too small: {:?}",
            img.extent
        );
        assert!(
            out.report.items.iter().any(|i| i.kind == expected_note),
            "{label}: missing expected note {expected_note:?} in {:?}",
            out.report.items
        );
    }

    let svg_missing_glyph = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\">\
        <defs><filter id=\"b\"><feGaussianBlur stdDeviation=\"1\"/></filter></defs>\
        <g filter=\"url(#b)\"><text x=\"10\" y=\"50\" font-family=\"Arimo\" font-size=\"24\">Hi \u{10300}</text></g>\
    </svg>";
    let out_miss = import_svg_bytes_with_fonts(
        svg_missing_glyph.as_bytes(),
        "missing-glyph.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    assert!(
        out_miss.report.items.iter().any(|i| i.kind
            == ImportReportKind::TextSettingNotKept {
                setting: ImportTextSetting::Font
            }),
        "missing glyph in rasterized text must report Font: {:?}",
        out_miss.report.items
    );

    let svg_multicol_vert = concat!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="220">"##,
        r##"<g>"##,
        r##"<text writing-mode="vertical-rl" xml:space="preserve" style="writing-mode:vertical-rl;font-family:'Capy Serif CJK';font-size:20px">"##,
        r##"<tspan x="320" y="20">一</tspan><tspan x="290" y="20">二</tspan><tspan x="260" y="20">三</tspan><tspan x="230" y="20">四</tspan><tspan x="200" y="20">五</tspan><tspan x="170" y="20">第話</tspan>"##,
        r##"</text>"##,
        r##"<text x="170" y="42" data-capy-upright="23:12" text-anchor="middle" xml:space="preserve"><tspan font-family="'Capy Serif CJK'" font-size="20">12</tspan></text>"##,
        r##"</g></svg>"##,
    );
    let out_mc = import_svg_bytes_with_fonts(
        svg_multicol_vert.as_bytes(),
        "multicol-vert.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(test_fonts()),
    )
    .unwrap();
    let texts_mc = collect_all_texts(&out_mc.document);
    assert_eq!(texts_mc.len(), 1, "digit cell on column 6 must merge into multi-column vertical text");
    let TextState::Editable { story: s_mc, .. } = texts_mc[0].state() else { panic!() };
    assert!(s_mc.text.contains("第12話"), "got {:?}", s_mc.text);
}

#[test]
fn astra_fixes_4_5_6_wrapped_area_kerning_guards_percent_size_and_p8_lines() {
    let cancel = AtomicBool::new(false);

    let svg4 = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180">
        <defs><rect id="r" x="20" y="10" width="160" height="100"/></defs>
        <text style="shape-inside:url(#r);shape-padding:5px;font-family:Arimo;font-size:16px"><tspan x="25" y="80">re</tspan><tspan x="42" y="80">do</tspan></text>
    </svg>"##;
    let out4 = import_svg_bytes_with_fonts(svg4, "astra4.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (ti4, s4, f4, _) = first_text_item(&out4.document);
    assert_eq!(s4.text.as_ref(), "redo");
    assert_eq!(f4.kind, FrameKind::Area);
    assert_eq!(f4.regions.as_ref().unwrap()[0].padding, Padding::Disk(5.0));
    assert!(ti4.placement.0[5].abs() < 1e-4, "unaligned y=80 must not pull area frame off rect y=10");

    let svg5 = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text x="10" y="40" font-family="Arimo" font-size="40" font-kerning="none">A<tspan x="180" y="36" dx="4" font-size="20">B</tspan></text>
    </svg>"#;
    let out5 = import_svg_bytes_with_fonts(svg5, "astra5.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, s5, _, r5) = first_text_item(&out5.document);
    assert!(s5.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pair(_))));
    assert!(s5.chars.iter().all(|c| c.baseline_shift.is_none()));
    assert!(s5.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Pen(p) if p.x == Some(170.0) && p.y == Some(-4.0) && p.dx == Some(Length::px(4.0)))));
    assert_eq!(r5.unwrap().mode(), ResultMode::SourceOutlines);

    let svg5_standin = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text x="20" y="70" font-family="Helvetica" font-size="24">AV<tspan x="51" y="70">AT</tspan></text>
    </svg>"#;
    let out5s = import_svg_bytes_with_fonts(svg5_standin, "astra5-si.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, s5s, _, _) = first_text_item(&out5s.document);
    assert!(s5s.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pair(_))), "stand-in must not convert x-list to PairSpan");
    assert!(s5s.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))));

    let svg6 = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="140">
        <g font-size="16"><text font-family="Arimo" style="font-size:125%;line-height:1.5"><tspan x="10" y="30">A</tspan><tspan x="10" y="60">B</tspan></text></g>
    </svg>"#;
    let out6 = import_svg_bytes_with_fonts(svg6, "astra6.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, s6, _, r6) = first_text_item(&out6.document);
    assert_eq!(s6.text.as_ref(), "A\nB");
    assert!(s6.chars.iter().all(|c| (c.size.unwrap() - 20.0).abs() < 1e-4));
    assert!((s6.paragraphs[0].auto_leading.unwrap() - 1.5).abs() < 1e-4);
    assert!(s6.chars.iter().all(|c| c.leading.is_none()), "C7 must stay unset when P8 matches step");
    assert_eq!(r6.unwrap().mode(), ResultMode::Native);

    let svg6_small_step = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="140">
        <text font-family="Arimo" font-size="20"><tspan x="10" y="30">A</tspan><tspan x="10" y="36">B</tspan></text>
    </svg>"#;
    let out6s = import_svg_bytes_with_fonts(svg6_small_step, "astra6-small.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, s6s, _, _) = first_text_item(&out6s.document);
    assert_eq!(s6s.text.as_ref(), "AB", "unmarked step < 0.5*font_size must keep positions instead of breaking");
    assert!(s6s.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))));
}

#[test]
fn astra_fixes_7_8_9_10_standin_axes_direction_inline_size_and_userspace_gradient() {
    use layer_core::authored::text::Tag4;
    use layer_core::authored::vector::{Paint, PaintEntry};
    let cancel = AtomicBool::new(false);

    let svg7 = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text x="8" y="54" font-family="Zqxw,Arimo" font-size="40" font-weight="700" style="font-variation-settings:'wght' 400;letter-spacing:1px">A<tspan font-family="Arimo">B</tspan></text>
    </svg>"#;
    let out7 = import_svg_bytes_with_fonts(svg7, "astra7.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (_, s7, _, _) = first_text_item(&out7.document);
    let ca = &s7.chars[s7.runs[0].1 as usize];
    let cb = &s7.chars[s7.runs[1].1 as usize];
    let si7 = ca
        .stand_in
        .as_ref()
        .unwrap_or_else(|| panic!("Zqxw,Arimo stand-in missing: {s7:#?}"));
    assert!(si7.axes.contains(&(Tag4(*b"wght"), 400.0)), "explicit wght=400 must win on stand-in: {si7:?}");
    assert_eq!(si7.synthesis, 0);
    assert_eq!(cb.synthesis.unwrap_or(0), 0, "unmarked B must not infer drawn bold");
    assert_eq!(cb.tracking, Some(Length::px(1.0)), "unmarked B must keep 1px tracking");

    let svg8 = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"120\">\
        <text x=\"130\" y=\"40\" text-anchor=\"start\" font-family=\"Noto Kufi Arabic\" font-size=\"22\">سلام</text>\
        <text x=\"10\" y=\"90\" font-family=\"Arimo\" font-size=\"18\">Hi <tspan direction=\"rtl\">سلام</tspan></text>\
    </svg>";
    let out8 = import_svg_bytes_with_fonts(svg8.as_bytes(), "astra8.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let texts8 = collect_all_texts(&out8.document);
    let TextState::Editable { story: s8a, .. } = texts8[0].state() else { panic!() };
    assert_eq!(s8a.paragraphs[0].direction, Some(TextDirection::Ltr));
    assert_eq!(s8a.paragraphs[0].alignment.unwrap_or(TextAlign::Start), TextAlign::Start);
    let TextState::Editable { story: s8b, .. } = texts8[1].state() else { panic!() };
    assert_eq!(s8b.paragraphs[0].direction, Some(TextDirection::Ltr), "local RTL tspan must not flip paragraph direction");

    let svg9 = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <text text-anchor="middle" font-family="Arimo" font-size="20" style="inline-size:100px"><tspan x="120" y="50">Hello</tspan></text>
    </svg>"#;
    let out9 = import_svg_bytes_with_fonts(svg9, "astra9.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (ti9, _, f9, r9) = first_text_item(&out9.document);
    assert_eq!(f9.kind, FrameKind::Box);
    assert!((ti9.placement.0[4] - 70.0).abs() < 0.05, "inline-size middle left must be 70, got {}", ti9.placement.0[4]);
    let base_y9 = ti9.placement.map(r9.unwrap().fragments[0].origin)[1];
    assert!((base_y9 - 50.0).abs() < 0.05, "inline-size first baseline must be exact y=50, got {base_y9}");

    let svg10 = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
        <defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x1="100" x2="180"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs>
        <text x="100" y="50" fill="url(#g)" font-family="Arimo" font-size="32">TEST</text>
    </svg>"##;
    let out10 = import_svg_bytes_with_fonts(svg10, "astra10.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (ti10, s10, _, r10) = first_text_item(&out10.document);
    assert!((ti10.placement.0[4] - 100.0).abs() < 1e-4);
    let grad_tx = s10.chars[0]
        .paint
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .find_map(|e| match e {
            PaintEntry::Fill(f) => match &f.paint {
                Paint::Gradient { gradient, .. } => Some(gradient.transform.0[4]),
                _ => None,
            },
            _ => None,
        })
        .expect("gradient fill");
    assert!((grad_tx - (-100.0)).abs() < 0.05, "userSpaceOnUse gradient must rebase by -100, got {grad_tx}");
    let _ = r10.unwrap();

    let svg_tall_lh = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="160">
        <defs><rect id="r" x="20" y="20" width="240" height="120"/></defs>
        <text style="shape-inside:url(#r);font-family:Arimo;font-size:16px;line-height:2.5"><tspan x="20" y="54">Wide line height</tspan></text>
    </svg>"##;
    let out_tall = import_svg_bytes_with_fonts(svg_tall_lh, "tall-lh.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (ti_tall, _, _, r_tall) = first_text_item(&out_tall.document);
    let tall_y = ti_tall.placement.map(r_tall.unwrap().fragments[0].origin)[1];
    assert!((tall_y - 54.0).abs() < 0.1, "fallback first baseline >0.5em must still align to y=54, got {tall_y}");

    let svg_foreign_rtl_tspan = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"100\">\
        <text x=\"130\" y=\"50\" font-family=\"Noto Kufi Arabic\" font-size=\"22\"><tspan direction=\"rtl\" unicode-bidi=\"embed\">سلام</tspan></text>\
    </svg>";
    let out_fr = import_svg_bytes_with_fonts(svg_foreign_rtl_tspan.as_bytes(), "foreign-rtl-tspan.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap();
    let (ti_fr, s_fr, _, r_fr) = first_text_item(&out_fr.document);
    assert_eq!(s_fr.paragraphs[0].direction, Some(TextDirection::Ltr), "foreign RTL tspan inside LTR text must keep paragraph LTR");
    let min_x_fr = r_fr
        .unwrap()
        .clusters
        .iter()
        .map(|c| ti_fr.placement.map(c.origin)[0])
        .fold(f64::INFINITY, f64::min);
    assert!(min_x_fr >= 129.0, "LTR paragraph must start at x=130 going right, got min_x={min_x_fr}");

    for (label, use_svg) in [
        (
            "plain",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><defs><filter id="b"><feGaussianBlur stdDeviation="0.5"/></filter><text id="t" x="16" y="54" font-family="Arimo" font-size="36">HI</text></defs><g filter="url(#b)"><use href="#t" fill="red"/></g></svg>"##,
        ),
        (
            "svg-blue",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80" fill="blue"><defs><filter id="b"><feGaussianBlur stdDeviation="0.5"/></filter><text id="t" x="16" y="54" font-family="Arimo" font-size="36">HI</text></defs><g filter="url(#b)"><use href="#t" fill="red"/></g></svg>"##,
        ),
        (
            "g-blue-size",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80"><defs><filter id="b"><feGaussianBlur stdDeviation="0.5"/></filter><g fill="blue"><text id="t" x="16" y="54" font-family="Arimo">HI</text></g></defs><g filter="url(#b)"><use href="#t" fill="red" font-size="36"/></g></svg>"##,
        ),
    ] {
        let out_u = import_svg_bytes_with_fonts(
            use_svg.as_bytes(),
            &format!("use-{label}.svg"),
            &SvgImportLimits::default(),
            &cancel,
            Some(test_fonts()),
        )
        .unwrap();
        assert_eq!(out_u.document.artwork.objects.iter().count(), 1, "use-{label}: expected raster object");
        let img = &out_u.document.artwork.objects.iter().next().unwrap().2.image;
        let rgba = layer_color::photo::source_preview(img.storage(), 256, &cancel).unwrap().rgba;
        let red_px = rgba.as_chunks::<4>().0.iter().filter(|px| px[3] > 128 && px[0] > 180 && px[1] < 80 && px[2] < 80).count();
        let blue_px = rgba.as_chunks::<4>().0.iter().filter(|px| px[3] > 128 && px[2] > 180 && px[0] < 80 && px[1] < 80).count();
        assert!(red_px > 120 && blue_px == 0, "use-{label}: expected red text inherited from <use>, got red={red_px} blue={blue_px}");
    }
}

#[test]
fn hostile_nested_and_cyclic_use_in_filtered_text_and_markers_finish_fast() {
    use crate::{SvgImportError, render_svg_source_image};
    use std::time::Instant;

    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();

    let mut doubling_defs = String::from(r##"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter>"##);
    for i in 0..30 {
        let next = i + 1;
        doubling_defs.push_str(&format!(
            "<g id=\"g{i}\"><use href=\"#g{next}\"/><use href=\"#g{next}\"/></g>"
        ));
    }
    doubling_defs.push_str(r##"<g id="g30"><text x="10" y="40" font-family="Arimo" font-size="24">Hi</text></g>"##);
    let doubling_plain = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{doubling_defs}</defs><use href=\"#g0\"/></svg>"
    );
    let doubling_filt = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{doubling_defs}</defs><g filter=\"url(#f)\"><use href=\"#g0\"/></g></svg>"
    );

    let t0 = Instant::now();
    let plain_res = import_svg_bytes_with_fonts(doubling_plain.as_bytes(), "dbl-plain.svg", &limits, &cancel, Some(test_fonts()));
    let filt_res = import_svg_bytes_with_fonts(doubling_filt.as_bytes(), "dbl-filt.svg", &limits, &cancel, Some(test_fonts()));
    let raster_res = render_svg_source_image(doubling_filt.as_bytes(), &limits, &cancel, Some(test_fonts()));
    let doubling_turned = doubling_plain.replace("<use ", "<use style=\"transform-box:fill-box\" transform=\"rotate(9)\" ");
    let turned_res = import_svg_bytes_with_fonts(doubling_turned.as_bytes(), "dbl-turned.svg", &limits, &cancel, Some(test_fonts()));
    assert!(t0.elapsed().as_secs_f64() < 1.0, "doubling use took {:?}", t0.elapsed());
    assert_eq!(plain_res.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(filt_res.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(raster_res.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(turned_res.unwrap_err(), SvgImportError::ElementLimitExceeded);

    let two_cycle_defs = r##"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter><g id="a"><text x="10" y="40" font-family="Arimo" font-size="24">A</text><use href="#b"/></g><g id="b"><use href="#a"/></g>"##;
    let two_cycle_plain = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{two_cycle_defs}</defs><use href=\"#a\"/></svg>"
    );
    let two_cycle_filt = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{two_cycle_defs}</defs><g filter=\"url(#f)\"><use href=\"#a\"/></g></svg>"
    );
    let t1 = Instant::now();
    let c_plain = import_svg_bytes_with_fonts(two_cycle_plain.as_bytes(), "cyc-plain.svg", &limits, &cancel, Some(test_fonts()));
    let c_filt = import_svg_bytes_with_fonts(two_cycle_filt.as_bytes(), "cyc-filt.svg", &limits, &cancel, Some(test_fonts()));
    let c_raster = render_svg_source_image(two_cycle_filt.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t1.elapsed().as_secs_f64() < 1.0, "two-id cycle took {:?}", t1.elapsed());
    assert!(
        c_plain.is_ok() && c_filt.is_ok() && c_raster.is_ok(),
        "two-id cycle: plain={:?} filt={:?} raster={:?}",
        c_plain.as_ref().err(),
        c_filt.as_ref().err(),
        c_raster.as_ref().err(),
    );
    assert_eq!(c_filt.unwrap().document.artwork.objects.iter().count(), 1);

    let self_defs = r##"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter><g id="self"><text x="10" y="40" font-family="Arimo" font-size="24">Self</text><use href="#self"/></g>"##;
    let self_plain = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{self_defs}</defs><use href=\"#self\"/></svg>"
    );
    let self_filt = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{self_defs}</defs><g filter=\"url(#f)\"><use href=\"#self\"/></g></svg>"
    );
    let t2 = Instant::now();
    let s_plain = import_svg_bytes_with_fonts(self_plain.as_bytes(), "self-plain.svg", &limits, &cancel, Some(test_fonts()));
    let s_filt = import_svg_bytes_with_fonts(self_filt.as_bytes(), "self-filt.svg", &limits, &cancel, Some(test_fonts()));
    let s_raster = render_svg_source_image(self_filt.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t2.elapsed().as_secs_f64() < 1.0, "self-target use took {:?}", t2.elapsed());
    assert!(
        s_plain.is_ok() && s_filt.is_ok() && s_raster.is_ok(),
        "self-target use: plain={:?} filt={:?} raster={:?}",
        s_plain.as_ref().err(),
        s_filt.as_ref().err(),
        s_raster.as_ref().err(),
    );
    assert_eq!(s_filt.unwrap().document.artwork.objects.iter().count(), 1);

    let cyclic_marker = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
        <defs><marker id="m" markerWidth="6" markerHeight="6"><path d="M0 0 L5 5" stroke="black" marker-start="url(#m)"/></marker></defs>
        <path d="M10 40 L90 40" stroke="black" marker-start="url(#m)"/>
    </svg>"##;
    let t3 = Instant::now();
    assert!(import_svg_bytes_with_fonts(cyclic_marker, "cyc-marker.svg", &limits, &cancel, Some(test_fonts())).is_ok());
    assert!(t3.elapsed().as_secs_f64() < 1.0, "cyclic marker took {:?}", t3.elapsed());

    let mask_doubling = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{doubling_defs}<mask id=\"m\"><use href=\"#g0\"/></mask></defs><g filter=\"url(#f)\" mask=\"url(#m)\"><rect width=\"100\" height=\"80\" fill=\"white\"/></g></svg>"
    );
    let t4 = Instant::now();
    let m_imp = import_svg_bytes_with_fonts(mask_doubling.as_bytes(), "mask-dbl.svg", &limits, &cancel, Some(test_fonts()));
    let m_ras = render_svg_source_image(mask_doubling.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t4.elapsed().as_secs_f64() < 1.0, "mask doubling took {:?}", t4.elapsed());
    assert_eq!(m_imp.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(m_ras.unwrap_err(), SvgImportError::ElementLimitExceeded);

    let pattern_doubling = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{doubling_defs}<pattern id=\"p\" width=\"20\" height=\"20\" patternUnits=\"userSpaceOnUse\"><use href=\"#g0\"/></pattern></defs><g filter=\"url(#f)\"><rect width=\"100\" height=\"80\" fill=\"url(#p)\"/></g></svg>"
    );
    let t5 = Instant::now();
    let p_imp = import_svg_bytes_with_fonts(pattern_doubling.as_bytes(), "pat-dbl.svg", &limits, &cancel, Some(test_fonts()));
    let p_ras = render_svg_source_image(pattern_doubling.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t5.elapsed().as_secs_f64() < 1.0, "pattern doubling took {:?}", t5.elapsed());
    assert_eq!(p_imp.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(p_ras.unwrap_err(), SvgImportError::ElementLimitExceeded);

    let mut nested_masks = String::from(r##"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter>"##);
    for i in 0..30 {
        let next = i + 1;
        nested_masks.push_str(&format!(
            "<mask id=\"m{i}\"><rect width=\"10\" height=\"10\" mask=\"url(#m{next})\"/><rect width=\"10\" height=\"10\" mask=\"url(#m{next})\"/></mask>"
        ));
    }
    nested_masks.push_str(r##"<mask id="m30"><rect width="10" height="10" fill="white"/></mask>"##);
    let nested_mask_svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs>{nested_masks}</defs><g filter=\"url(#f)\" mask=\"url(#m0)\"><rect width=\"100\" height=\"80\" fill=\"white\"/></g></svg>"
    );
    let t6 = Instant::now();
    let nm_imp = import_svg_bytes_with_fonts(nested_mask_svg.as_bytes(), "nested-mask.svg", &limits, &cancel, Some(test_fonts()));
    let nm_ras = render_svg_source_image(nested_mask_svg.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t6.elapsed().as_secs_f64() < 1.0, "nested mask doubling took {:?}", t6.elapsed());
    assert_eq!(nm_imp.unwrap_err(), SvgImportError::ElementLimitExceeded);
    assert_eq!(nm_ras.unwrap_err(), SvgImportError::ElementLimitExceeded);

    let mut big_group = String::with_capacity(20_000 * 10);
    for _ in 0..20_000 {
        big_group.push_str("<rect/>");
    }
    let mut many_uses = String::with_capacity(20_000 * 18);
    for _ in 0..20_000 {
        many_uses.push_str("<use href=\"#big\"/>");
    }
    let defs_fanout = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs><filter id=\"f\"><feGaussianBlur stdDeviation=\"1\"/></filter><g id=\"big\">{big_group}</g><g id=\"many\">{many_uses}</g></defs><g filter=\"url(#f)\"><text x=\"10\" y=\"40\" font-family=\"Arimo\" font-size=\"24\">Hi</text></g></svg>"
    );
    let t7 = Instant::now();
    let f_imp = import_svg_bytes_with_fonts(defs_fanout.as_bytes(), "defs-fanout.svg", &limits, &cancel, Some(test_fonts()));
    let f_ras = render_svg_source_image(defs_fanout.as_bytes(), &limits, &cancel, Some(test_fonts()));
    assert!(t7.elapsed().as_secs_f64() < 1.0, "20k defs fanout took {:?}", t7.elapsed());
    assert_eq!(f_imp.unwrap().document.artwork.objects.iter().count(), 1);
    assert_eq!(f_ras.unwrap_err(), SvgImportError::ElementLimitExceeded);

    let mut hatch_rects = String::with_capacity(12_000 * 52);
    for i in 0..12_000 {
        let x = (i % 100) * 2;
        let y = (i / 100) % 40 * 2;
        hatch_rects.push_str(&format!("<rect x=\"{x}\" y=\"{y}\" width=\"2\" height=\"2\" fill=\"url(#h)\"/>"));
    }
    let hatch_map = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs><filter id=\"f\"><feGaussianBlur stdDeviation=\"0.5\"/></filter><pattern id=\"h\" width=\"0.5\" height=\"0.5\"><rect width=\"2\" height=\"2\" fill=\"#2255aa\"/><line x1=\"0\" y1=\"0\" x2=\"2\" y2=\"2\" stroke=\"#112244\"/></pattern></defs><g filter=\"url(#f)\">{hatch_rects}</g></svg>"
    );
    let hatch_imp = import_svg_bytes_with_fonts(hatch_map.as_bytes(), "hatch-map.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    assert_eq!(hatch_imp.document.artwork.objects.iter().count(), 1);
    let (_, hatch_rgba) = crate::render_svg_preview_bytes(hatch_map.as_bytes(), 200, &limits, &cancel, Some(test_fonts())).unwrap();
    assert!(hatch_rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 128), "12k patterned rects must draw");

    let mut symbol_uses = String::with_capacity(12_000 * 44);
    for i in 0..12_000 {
        let x = (i % 100) * 2;
        let y = (i / 100) % 40 * 2;
        symbol_uses.push_str(&format!("<use href=\"#dot\" x=\"{x}\" y=\"{y}\" width=\"2\" height=\"2\"/>"));
    }
    let symbol_chart = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\"><defs><symbol id=\"dot\" viewBox=\"0 0 2 2\"><rect width=\"2\" height=\"2\" fill=\"#cc3344\"/></symbol></defs>{symbol_uses}</svg>"
    );
    assert_eq!(
        crate::parse_svg_tree(symbol_chart.as_bytes(), &limits, &cancel).err(),
        Some(SvgImportError::UseLimitExceeded),
    );
    let chart_imp = import_svg_bytes_with_fonts(symbol_chart.as_bytes(), "symbol-chart.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    assert_eq!(chart_imp.document.artwork.objects.iter().count(), 1);
    assert!(chart_imp.report.items.iter().any(|i| i.kind == ImportReportKind::ShapeAsPixels));
    let (_, chart_rgba) = crate::render_svg_preview_bytes(symbol_chart.as_bytes(), 200, &limits, &cancel, Some(test_fonts())).unwrap();
    assert!(chart_rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 128 && px[0] > 150), "12k symbol uses must draw");
}

#[test]
fn missing_font_emits_stand_in_report_while_bundled_and_generic_stay_clean() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();

    let clean_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80">
      <text x="10" y="30" font-family="Arimo" font-size="18">Bundled</text>
      <text x="10" y="60" font-family="sans-serif" font-size="18">Generic</text>
    </svg>"##;
    let clean = import_svg_bytes_with_fonts(clean_svg, "clean.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    assert!(clean.report.is_clean(), "bundled and generic families stay clean: {:?}", clean.report.items);

    let missing_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="260" height="120">
      <g inkscape:groupmode="layer" inkscape:label="Headline"><text x="10" y="35" font-family="Helvetica, sans-serif" font-size="20">Headline</text></g>
      <g inkscape:groupmode="layer" inkscape:label="Subhead"><text x="10" y="80" font-family="Helvetica" font-size="20">Subhead</text></g>
    </svg>"##;
    let missing = import_svg_bytes_with_fonts(missing_svg, "missing.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    let expected = ImportReportKind::StandInFont {
        wanted: "Helvetica".into(),
        used: "Arimo".into(),
    };
    assert_eq!(missing.report.items.len(), 2, "{:?}", missing.report.items);
    assert!(missing.report.items.iter().all(|i| i.kind == expected), "{:?}", missing.report.items);
    let layer_names: Vec<Option<&str>> = missing.report.items.iter().map(|i| i.layer_name.as_deref()).collect();
    assert_eq!(layer_names, vec![Some("Subhead"), Some("Headline")]);
}

#[test]
fn multiple_text_paths_in_one_text_stay_grouped() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="140">
      <defs>
        <path id="p1" d="M 20 50 L 140 50"/>
        <path id="p2" d="M 180 90 L 300 90"/>
      </defs>
      <text id="dual-arc" font-family="Arimo" font-size="20" fill="#111111">
        <textPath href="#p1">First arc</textPath>
        <textPath href="#p2">Second arc</textPath>
      </text>
    </svg>"##;
    let out = import_svg_bytes_with_fonts(svg, "dual.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    assert!(out.report.is_clean(), "{:?}", out.report.items);
    let vec_obj = out.document.artwork.vectors.iter().next().unwrap().2;
    let mut group_name = None;
    let mut depth = 0usize;
    let mut texts_in_group = 0usize;
    for (_, rec) in vec_obj.records() {
        match rec {
            layer_core::authored::vector::Record::Group(g) => {
                if depth == 0 {
                    group_name = g.name.as_deref().map(str::to_owned);
                }
                depth += 1;
            }
            layer_core::authored::vector::Record::End => {
                depth = depth.saturating_sub(1);
            }
            layer_core::authored::vector::Record::Text(_) if depth == 1 => {
                texts_in_group += 1;
            }
            _ => {}
        }
    }
    assert_eq!(group_name.as_deref(), Some("dual-arc"));
    assert_eq!(texts_in_group, 2, "both textPaths from one <text> must sit inside one group");
}

#[test]
fn unreadable_library_font_and_symbol_fallback_report_what_actually_drew() {
    struct OfflineFonts;
    impl layer_text::FontSource for OfflineFonts {
        fn candidates(&self, _: &layer_text::Query) -> layer_text::Candidates {
            layer_text::Candidates {
                inventory_version: 1,
                pending_index: None,
                entries: Vec::new(),
            }
        }
        fn load(&self, _: FaceKey) -> layer_text::Load {
            layer_text::Load::Unavailable
        }
    }

    struct WithoutBangers<'a>(&'a MemoryFontSource);
    impl layer_text::FontSource for WithoutBangers<'_> {
        fn candidates(&self, query: &layer_text::Query) -> layer_text::Candidates {
            self.0.candidates(query)
        }
        fn load(&self, key: FaceKey) -> layer_text::Load {
            let is_bangers = self
                .0
                .candidates_slice()
                .iter()
                .find(|c| c.key == key)
                .is_some_and(|c| c.descriptor.catalog.as_deref() == Some("bangers"));
            if is_bangers {
                layer_text::Load::Unavailable
            } else {
                self.0.load(key)
            }
        }
    }

    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let bangers_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
      <text x="10" y="40" font-family="Bangers" font-size="24">Sea</text>
    </svg>"##;

    let offline = import_svg_bytes_with_fonts(bangers_svg, "offline.svg", &limits, &cancel, Some(&OfflineFonts)).unwrap();
    assert!(!offline.report.is_clean(), "unreadable library font drawing tofu must not be clean");
    assert!(
        offline.report.items.iter().any(|i| i.kind == ImportReportKind::TextSettingNotKept { setting: ImportTextSetting::Font }),
        "unreadable library font drawing tofu must report missing font: {:?}",
        offline.report.items,
    );

    let fallback = import_svg_bytes_with_fonts(bangers_svg, "fallback.svg", &limits, &cancel, Some(&WithoutBangers(test_fonts()))).unwrap();
    assert!(
        fallback.report.items.iter().any(|i| matches!(&i.kind, ImportReportKind::StandInFont { wanted, used } if wanted == "Bangers" && used != "Bangers")),
        "unreadable library font falling back to another font must report StandInFont: {:?}",
        fallback.report.items,
    );

    let mut with_emoji = MemoryFontSource::new();
    let lib = font_library::library();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library");
    for id in ["arimo", "noto-color-emoji"] {
        let font = lib.font(id).expect("bundled font");
        for face in &font.faces {
            let Some(packed) = &face.packed else { continue };
            let bytes: Arc<[u8]> = Arc::from(lib.unpack(&std::fs::read(root.join(&packed.file)).unwrap()).unwrap());
            let mut cand = describe_font(Arc::clone(&bytes), 0, Some(face.sha256), Some(id), FontOrigin::Library).unwrap();
            let key = FaceKey((with_emoji.candidates_slice().len() as u64) + 1);
            cand.key = key;
            cand.catalog_order = key.0 as u32;
            with_emoji.add_candidate(cand, FontDataSource::WholeFile { bytes, face_index: 0, digest: Some(face.sha256), digest_checked: true });
        }
    }
    let emoji_svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"80\">\
      <text x=\"10\" y=\"40\" font-family=\"Acme Missing\" font-size=\"24\">😀</text>\
    </svg>";
    let emoji = import_svg_bytes_with_fonts(emoji_svg.as_bytes(), "emoji.svg", &limits, &cancel, Some(&with_emoji)).unwrap();
    assert!(
        emoji.report.items.iter().any(|i| i.kind == ImportReportKind::StandInFont {
            wanted: "Acme Missing".into(),
            used: "Noto Color Emoji".into(),
        }),
        "emoji drawn in Noto Color Emoji must name Noto Color Emoji, not Arimo: {:?}",
        emoji.report.items,
    );

    let blank_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
      <text x="10" y="40" xml:space="preserve" font-family="Acme Missing" font-size="24">   </text>
    </svg>"##;
    let blank = import_svg_bytes_with_fonts(blank_svg, "blank.svg", &limits, &cancel, Some(&with_emoji)).unwrap();
    assert!(blank.report.is_clean(), "whitespace-only missing font stays clean: {:?}", blank.report.items);
}

#[test]
fn installed_device_font_drops_svg_stand_in_unless_unreadable() {
    use layer_text::FontSource;

    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80">
      <text x="10" y="40" font-family="Arial" font-size="24">Hello</text>
    </svg>"##;

    let without = import_svg_bytes_with_fonts(svg, "arial-no-dev.svg", &limits, &cancel, Some(test_fonts())).unwrap();
    let (_, s_no, _, r_no) = first_text_item(&without.document);
    let r_no = r_no.expect("composed without device");
    assert!(s_no.chars[0].stand_in.is_some());
    assert_eq!(r_no.faces[0].descriptor.catalog.as_deref(), Some("arimo"));
    assert!(without.report.items.iter().any(|i| {
        i.kind == ImportReportKind::StandInFont { wanted: "Arial".into(), used: "Arimo".into() }
    }));

    let mut with_device = test_fonts().clone();
    let (src_key, src_cand) = test_fonts()
        .candidates_slice()
        .iter()
        .find(|c| c.descriptor.catalog.as_deref() == Some("eb-garamond"))
        .map(|c| (c.key, c.clone()))
        .unwrap();
    let layer_text::Load::Ready(FontDataSource::WholeFile { bytes, face_index, .. }) =
        test_fonts().load(src_key)
    else {
        panic!("expected eb-garamond bytes");
    };
    let dev_key = FaceKey((with_device.candidates_slice().len() as u64) + 1);
    let mut dev_cand = src_cand;
    dev_cand.key = dev_key;
    dev_cand.catalog_order = dev_key.0 as u32;
    dev_cand.origin = FontOrigin::Device;
    dev_cand.descriptor.families = ["Arial".into()].into();
    dev_cand.descriptor.postscript = None;
    dev_cand.descriptor.catalog = None;
    dev_cand.descriptor.digest = None;
    with_device.add_candidate(
        dev_cand,
        FontDataSource::WholeFile { bytes, face_index, digest: None, digest_checked: false },
    );

    let installed = import_svg_bytes_with_fonts(svg, "arial-dev.svg", &limits, &cancel, Some(&with_device)).unwrap();
    assert!(installed.report.is_clean(), "{:?}", installed.report.items);
    let (_, s_dev, _, r_dev) = first_text_item(&installed.document);
    let r_dev = r_dev.expect("composed with device");
    assert!(s_dev.chars[0].stand_in.is_none());
    assert_eq!(r_dev.faces.len(), 1, "{:?}", r_dev.faces);
    assert_eq!(r_dev.faces[0].descriptor.catalog, None);
    assert_eq!(r_dev.faces[0].reason, layer_core::authored::text::MatchReason::Name);
    assert_ne!(r_dev.playback.outlines, r_no.playback.outlines);

    struct UnreadableDevice<'a> {
        inner: &'a MemoryFontSource,
        blocked: FaceKey,
    }
    impl FontSource for UnreadableDevice<'_> {
        fn candidates(&self, query: &layer_text::Query) -> layer_text::Candidates {
            self.inner.candidates(query)
        }
        fn load(&self, key: FaceKey) -> layer_text::Load {
            if key == self.blocked {
                layer_text::Load::Unavailable
            } else {
                self.inner.load(key)
            }
        }
    }

    let failing = UnreadableDevice { inner: &with_device, blocked: dev_key };
    let fallback = import_svg_bytes_with_fonts(svg, "arial-fail.svg", &limits, &cancel, Some(&failing)).unwrap();
    let (_, s_fail, _, r_fail) = first_text_item(&fallback.document);
    let r_fail = r_fail.expect("composed with unreadable device fallback");
    assert!(s_fail.chars[0].stand_in.is_some());
    assert_eq!(r_fail.faces[0].descriptor.catalog.as_deref(), Some("arimo"));
    assert!(fallback.report.items.iter().any(|i| {
        i.kind == ImportReportKind::StandInFont { wanted: "Arial".into(), used: "Arimo".into() }
    }));
}

#[test]
fn legacy_symbol_fonts_keep_raw_letters_and_draw_symbols() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let lib = font_library::library();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library");

    let mut without_device = MemoryFontSource::new();
    for id in ["arimo", "tinos", "noto-sans-symbols-2", "noto-color-emoji"] {
        let font = lib.font(id).expect("bundled font");
        for face in &font.faces {
            let Some(packed) = &face.packed else { continue };
            let bytes: Arc<[u8]> = Arc::from(lib.unpack(&std::fs::read(root.join(&packed.file)).unwrap()).unwrap());
            let mut cand = describe_font(Arc::clone(&bytes), 0, Some(face.sha256), Some(id), FontOrigin::Library).unwrap();
            let key = FaceKey((without_device.candidates_slice().len() as u64) + 1);
            cand.key = key;
            cand.catalog_order = key.0 as u32;
            cand.is_menu_font = id == "arimo";
            without_device.add_candidate(
                cand,
                FontDataSource::WholeFile { bytes, face_index: 0, digest: Some(face.sha256), digest_checked: true },
            );
        }
    }

    let wingdings_svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"240\" height=\"80\">\
      <text x=\"10\" y=\"40\" font-family=\"Wingdings\" font-size=\"24\">AQ&#xF041;C</text>\
    </svg>";
    let no_dev = import_svg_bytes_with_fonts(wingdings_svg.as_bytes(), "wd.svg", &limits, &cancel, Some(&without_device)).unwrap();
    let (_, story, _, result) = first_text_item(&no_dev.document);
    assert_eq!(&*story.text, "AQ\u{F041}C");
    let result = result.expect("composed result");
    let catalogs: Vec<Option<&str>> = result.faces.iter().map(|f| f.descriptor.catalog.as_deref()).collect();
    assert!(catalogs.contains(&Some("noto-sans-symbols-2")), "{catalogs:?}");
    assert!(catalogs.contains(&Some("noto-color-emoji")), "{catalogs:?}");
    assert!(!catalogs.contains(&Some("arimo")), "{catalogs:?}");
    let edit_map = layer_text::EditMap::from_result(story, result);
    assert_eq!(edit_map.grapheme_boundaries, vec![0, 1, 2, 5, 6]);
    assert!(!edit_map.selection_shapes(0, story.text.len() as u64).is_empty());

    for (family, raw_xml, expected_raw, expected_catalog) in [
        ("Wingdings 2", "P&#xF052;", "P\u{F052}", "noto-sans-symbols-2"),
        ("Wingdings 3", "D&#xF044;", "D\u{F044}", "noto-sans-symbols-2"),
        ("Webdings", "a&#xF061;", "a\u{F061}", "noto-sans-symbols-2"),
        ("Symbol", "ab&#xF061;&#xF0AE;", "ab\u{F061}\u{F0AE}", "tinos"),
        ("Arimo, Wingdings", "AQ", "AQ", "arimo"),
    ] {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"240\" height=\"80\">\
               <text x=\"10\" y=\"40\" font-family=\"{family}\" font-size=\"24\">{raw_xml}</text>\
             </svg>"
        );
        let out = import_svg_bytes_with_fonts(svg.as_bytes(), "sym.svg", &limits, &cancel, Some(&without_device)).unwrap();
        let (_, s, _, r) = first_text_item(&out.document);
        assert_eq!(&*s.text, expected_raw, "{family}");
        let r = r.expect("composed result");
        assert!(
            r.faces.iter().any(|f| f.descriptor.catalog.as_deref() == Some(expected_catalog)),
            "{family}: {:?}",
            r.faces,
        );
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[test]
fn svg_text_lengths_and_relative_moves_match_chunk_layout() {
    let cancel = AtomicBool::new(false);
    let import_case = |attrs: &str, body: &str| {
        let raw = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='3000' height='300'>\
             <text x='20' y='50' font-family='Arimo' font-size='20' {attrs}>{body}</text></svg>"
        );
        import_svg_bytes_with_fonts(raw.as_bytes(), "len.svg", &SvgImportLimits::default(), &cancel, Some(test_fonts())).unwrap()
    };
    let insts = |out: &crate::SvgImportOutcome| -> Vec<[f64; 6]> {
        let (_, _, _, res) = first_text_item(&out.document);
        res.expect("composed result").playback.instances.iter().map(|i| i.transform.0).collect()
    };
    let near = |actual: f64, expected: f64, label: &str| {
        assert!((actual - expected).abs() < 0.05, "{label}: got {actual}, expected {expected}");
    };

    let plain = insts(&import_case("", "AB"));
    let adv_a = plain[1][4];
    let natural_ab = adv_a * 2.0;

    let zero = import_case("textLength='0' lengthAdjust='spacingAndGlyphs'", "AB");
    let (_, z_story, z_frame, z_res) = first_text_item(&zero.document);
    assert!(z_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Fit(_))));
    assert_eq!(z_res.unwrap().mode(), ResultMode::Native);
    assert!(layer_text::check_supported(z_story, z_frame).is_ok());
    let z = insts(&zero);
    near(z[0][0], 20.0, "zero textLength leaves scale A");
    near(z[1][4], adv_a, "zero textLength leaves x B");

    let small_out = import_case("textLength='0.5' lengthAdjust='spacingAndGlyphs'", "AB");
    let small = insts(&small_out);
    near(small[0][0], 20.0 * (0.5 / natural_ab), "small stretch scale");
    near(small[1][4], 0.25, "small stretch x B");
    let capture = small_out.document.artwork.capture(layer_core::authored::CaptureCheckpoint {
        owner: 1,
        document: small_out.document.artwork.id,
        session_generation: 0,
        artwork_generation: 0,
        working_generation: 0,
        edit_checkpoint: 0,
    }).unwrap();
    let mut saved = Vec::new();
    layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
    assert!(matches!(
        layer_core::package::codec::open(backing, layer_core::ProjectLimits::for_import(), &cancel),
        Ok(layer_core::package::codec::OpenOutcome::Candidate { .. })
    ));

    let wide = insts(&import_case("textLength='2000' lengthAdjust='spacingAndGlyphs'", "AB"));
    near(wide[0][0], 20.0 * (2000.0 / natural_ab), "wide stretch scale");
    near(wide[1][4], 1000.0, "wide stretch x B");

    let one_sp = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacing'>A</tspan>B"));
    near(one_sp[0][4], 0.0, "one-letter spacing x A");
    near(one_sp[1][4], adv_a, "one-letter spacing leaves B in place");

    let one_carry = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacing'>A</tspan><tspan y='70'>B</tspan>"));
    near(one_carry[1][4], adv_a, "one-letter spacing carries zero to next chunk");

    let one_st = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacingAndGlyphs'>A</tspan>B"));
    near(one_st[0][0], 20.0 * (80.0 / adv_a), "one-letter stretch scale");
    near(one_st[1][4], 80.0, "one-letter stretch shifts B");

    let plain_abc = insts(&import_case("", "ABC"));
    let adv_c = 120.0 - 105.5566;
    let inner_plain = insts(&import_case("", "<tspan textLength='50' lengthAdjust='spacingAndGlyphs'>AB</tspan>C"));
    near(inner_plain[1][4], 25.0, "inner plain B");
    near(inner_plain[2][4], 50.0, "inner plain C");

    let nested = insts(&import_case("textLength='120' lengthAdjust='spacing'", "<tspan textLength='50' lengthAdjust='spacingAndGlyphs'>AB</tspan>C"));
    near(nested[0][4], 0.0, "nested A");
    near(nested[1][4], 25.0, "nested B stays inside 50px stretched inner span");
    near(nested[2][4], 120.0 - adv_c, "nested C fills outer 120px");

    let nested_mid = insts(&import_case("textLength='120' lengthAdjust='spacing'", "A<tspan textLength='50' lengthAdjust='spacingAndGlyphs'>BC</tspan>D"));
    let bc_width = (nested_mid[2][4] - nested_mid[1][4]) + (nested_mid[2][0] / 20.0) * (plain_abc[2][4] - plain_abc[1][4]);
    near(nested_mid[0][4], 0.0, "nested mid A");
    near(nested_mid[1][4], 34.45, "nested mid B");
    near(nested_mid[3][4], 105.56, "nested mid D");
    assert!((bc_width - 50.0).abs() < 2.0, "inner BC stays grouped: {nested_mid:?}");

    let dy_st = insts(&import_case("textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan dy='2'>B</tspan>"));
    near(dy_st[0][0], 20.0 * (80.0 / natural_ab), "dy stretch scale");
    near(dy_st[1][4], 40.0, "dy stretch x B");
    near(dy_st[1][5], 2.0, "dy stretch y B");

    let dy_sp = insts(&import_case("textLength='80' lengthAdjust='spacing'", "A<tspan dy='2'>B</tspan>"));
    near(dy_sp[0][0], 20.0, "dy spacing scale");
    near(dy_sp[1][4], 80.0 - adv_a, "dy spacing x B");
    near(dy_sp[1][5], 2.0, "dy spacing y B");

    let dx_st = insts(&import_case("textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan dx='10'>B</tspan>"));
    let dx_factor = 80.0 / (natural_ab + 10.0);
    near(dx_st[0][0], 20.0 * dx_factor, "dx stretch scale");
    near(dx_st[1][4], (adv_a + 10.0) * dx_factor, "dx stretch x B");

    let dx_first = insts(&import_case("textLength='80' lengthAdjust='spacingAndGlyphs'", "<tspan dx='10'>A</tspan>B"));
    near(dx_first[0][4], 10.0, "leading dx stretch x A");
    near(dx_first[1][4], 50.0, "leading dx stretch x B");

    let rot_st = insts(&import_case("textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan rotate='30'>B</tspan>"));
    near(rot_st[0][0], 20.0 * (80.0 / natural_ab), "rotate stretch scale A");
    near(rot_st[1][4], 40.0, "rotate stretch x B");

    let mid_dy = insts(&import_case("text-anchor='middle' textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan dy='2'>B</tspan>"));
    near(mid_dy[0][4], -40.0, "middle dy stretch x A");
    near(mid_dy[1][4], 0.0, "middle dy stretch x B");
    near(mid_dy[1][5], 2.0, "middle dy stretch y B");

    let mid_dx = insts(&import_case("text-anchor='middle'", "A<tspan dx='10'>B</tspan>"));
    near(mid_dx[0][4], -(natural_ab + 10.0) * 0.5, "middle dx x A");
    near(mid_dx[1][4], (adv_a + 10.0) - (natural_ab + 10.0) * 0.5, "middle dx x B");

    let vert_dy = insts(&import_case("writing-mode='vertical-rl' textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan dy='10'>B</tspan>"));
    near(vert_dy[0][5], 0.0, "vertical dy stretch y A");
    near(vert_dy[1][5], (adv_a + 10.0) * dx_factor, "vertical dy stretch y B");

    let base_av = insts(&import_case("", "AV"));
    let dx_av_out = import_case("", "A<tspan dx='1'>V</tspan>");
    let (_, av_story, av_frame, av_res) = first_text_item(&dx_av_out.document);
    assert!(av_story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pair(_))));
    assert!(av_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pen(_))));
    assert_eq!(av_res.unwrap().mode(), ResultMode::Native);
    assert!(layer_text::check_supported(av_story, av_frame).is_ok());
    let dx_av = insts(&dx_av_out);
    near(dx_av[1][4], base_av[1][4] + 1.0, "dx preserves AV kerning");
    let typed_story = av_story.replace_range(2, 2, "!", None, &[]).unwrap();
    let typed_input = layer_text::ComposeInput::new(Arc::new(typed_story), Arc::new(av_frame.clone()));
    let layer_text::Outcome::Ready(typed_prop) =
        layer_text::Composer::new().compose(&typed_input, test_fonts(), &mut layer_text::Work::default())
    else {
        panic!("expected text with small dx to remain typable");
    };
    assert_eq!(typed_prop.result.clusters.len(), 3);
    near(typed_prop.result.playback.instances[1].transform.0[4], base_av[1][4] + 1.0, "typing keeps AV dx kern");

    let anchored_dx_out = import_case("text-anchor='start'", "A<tspan dx='1'>V</tspan>");
    let (_, anc_story, anc_frame, anc_res) = first_text_item(&anchored_dx_out.document);
    assert_eq!(anc_res.unwrap().mode(), ResultMode::Native);
    assert!(layer_text::check_supported(anc_story, anc_frame).is_ok());
    near(insts(&anchored_dx_out)[1][4], base_av[1][4] + 1.0, "text-anchor=start dx stays typable with kern");

    let empty_fonts = MemoryFontSource::new();
    let no_font_raw = "<svg xmlns='http://www.w3.org/2000/svg' width='200' height='100'>\
        <text x='20' y='50' font-family='Arimo' font-size='20'>A<tspan dx='1'>V</tspan></text></svg>";
    let no_font_out = import_svg_bytes_with_fonts(
        no_font_raw.as_bytes(),
        "nofont.svg",
        &SvgImportLimits::default(),
        &cancel,
        Some(&empty_fonts),
    )
    .unwrap();
    let (_, nf_story, _, _) = first_text_item(&no_font_out.document);
    let nf_kern = nf_story.pair_kern_at(1).expect("pair kern without loaded font");
    near(nf_kern.value, 0.05, "without known font pair kern stays dx/em");

    let tracked_dy = insts(&import_case("letter-spacing='-2'", "A<tspan dy='-5'>B</tspan>"));
    near(tracked_dy[1][4], adv_a - 2.0, "letter-spacing preserved across dy");
    near(tracked_dy[1][5], -5.0, "dy preserved with letter-spacing");

    let after_st_neg12 = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacingAndGlyphs'>AB</tspan><tspan dx='-12'>C</tspan>"));
    near(after_st_neg12[1][4], 40.0, "after stretch neg12 B");
    near(after_st_neg12[2][4], 68.0, "after stretch neg12 C carries length");

    let after_st_pos1_out = import_case("", "<tspan textLength='80' lengthAdjust='spacingAndGlyphs'>AB</tspan><tspan dx='1'>C</tspan>");
    let (_, after_st_story, _, _) = first_text_item(&after_st_pos1_out.document);
    assert!(after_st_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pair(_))));
    let after_st_pos1 = insts(&after_st_pos1_out);
    near(after_st_pos1[0][0], 20.0 * (80.0 / natural_ab), "after stretch pos1 scale");
    near(after_st_pos1[1][4], 40.0, "after stretch pos1 B");
    near(after_st_pos1[2][4], 81.0, "after stretch pos1 C");

    let after_st_neg1 = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacingAndGlyphs'>AB</tspan><tspan dx='-1'>C</tspan>"));
    near(after_st_neg1[2][4], 79.0, "after stretch neg1 C");

    let before_st_pos1 = insts(&import_case("", "A<tspan dx='1' textLength='80' lengthAdjust='spacingAndGlyphs'>BC</tspan>"));
    near(before_st_pos1[1][4], adv_a + 1.0, "before stretch pos1 B");
    near(before_st_pos1[2][4], 52.75, "before stretch pos1 C");

    let one_st_pos1 = insts(&import_case("", "<tspan textLength='80' lengthAdjust='spacingAndGlyphs'>A</tspan><tspan dx='1'>B</tspan>"));
    near(one_st_pos1[0][0], 20.0 * (80.0 / adv_a), "one-letter stretch pos1 scale");
    near(one_st_pos1[1][4], 81.0, "one-letter stretch pos1 B");

    let ebg_plain = insts(&import_case("", "<tspan font-family='EB Garamond'>fiX</tspan>"));
    let ebg_dx_out = import_case("dx='0 1'", "<tspan font-family='EB Garamond'>fiX</tspan>");
    let (_, ebg_story, _, _) = first_text_item(&ebg_dx_out.document);
    assert!(ebg_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pair(_))));
    let ebg_dx = insts(&ebg_dx_out);
    assert_eq!(ebg_dx.len(), 2, "fi ligature stays intact");
    near(ebg_dx[1][4], ebg_plain[1][4] + 1.0, "ligature dx shifts X to 11.36");

    let ebg_ffi_plain = insts(&import_case("", "<tspan font-family='EB Garamond'>ffiX</tspan>"));
    let ebg_ffi_dx = insts(&import_case("dx='0 1'", "<tspan font-family='EB Garamond'>ffiX</tspan>"));
    assert_eq!(ebg_ffi_dx.len(), 2, "ffi ligature stays intact");
    near(ebg_ffi_dx[1][4], ebg_ffi_plain[1][4] + 1.0, "ffi ligature dx shifts X");

    let bidi_plain = insts(&import_case("", "AאבB"));
    let bidi_dx_out = import_case("", "Aא<tspan dx='1'>ב</tspan>B");
    let (_, bidi_story, _, _) = first_text_item(&bidi_dx_out.document);
    assert!(bidi_story.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Pair(_))));
    let bidi_dx = insts(&bidi_dx_out);
    near(bidi_dx[1][4], bidi_plain[1][4], "bidi alef stays");
    near(bidi_dx[2][4], bidi_plain[2][4] + 1.0, "bidi bet shifts +1 to 14.34");
    near(bidi_dx[3][4], bidi_plain[3][4] + 1.0, "bidi B shifts +1");

    let bidi_end_dx = insts(&import_case("", "Aאב<tspan dx='1'>B</tspan>"));
    near(bidi_end_dx[1][4], bidi_plain[1][4], "bidi end alef stays");
    near(bidi_end_dx[2][4], bidi_plain[2][4], "bidi end bet stays");
    near(bidi_end_dx[3][4], bidi_plain[3][4] + 1.0, "bidi end B shifts +1");

    let y70_st_out = import_case("textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan y='70'>B</tspan>");
    let y70_st = insts(&y70_st_out);
    near(y70_st[0][0], 20.0 * (80.0 / natural_ab), "abs y stretch scale");
    near(y70_st[1][4], 40.0, "abs y stretch x B");
    near(y70_st[1][5], 20.0, "abs y stretch y B");

    let y70_sp = insts(&import_case("textLength='80' lengthAdjust='spacing'", "A<tspan y='70'>B</tspan>"));
    near(y70_sp[1][4], 80.0 - adv_a, "abs y spacing x B");
    near(y70_sp[1][5], 20.0, "abs y spacing y B");

    let vert_x_st = insts(&import_case("writing-mode='vertical-rl' textLength='80' lengthAdjust='spacingAndGlyphs'", "A<tspan x='40'>B</tspan>"));
    near(vert_x_st[1][4] - vert_x_st[0][4], 20.0, "vertical abs x stretch dx B");
    near(vert_x_st[1][5], 40.0, "vertical abs x stretch y B");

    for out in [&after_st_pos1_out, &ebg_dx_out, &bidi_dx_out, &y70_st_out] {
        let cap = out.document.artwork.capture(layer_core::authored::CaptureCheckpoint {
            owner: 1,
            document: out.document.artwork.id,
            session_generation: 0,
            artwork_generation: 0,
            working_generation: 0,
            edit_checkpoint: 0,
        }).unwrap();
        let mut buf = Vec::new();
        layer_core::package::codec::PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut buf, &cancel).unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(buf))).unwrap();
        assert!(matches!(
            layer_core::package::codec::open(backing, layer_core::ProjectLimits::for_import(), &cancel),
            Ok(layer_core::package::codec::OpenOutcome::Candidate { .. })
        ));
    }
}
