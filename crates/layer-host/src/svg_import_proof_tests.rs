use layer_color::photo::write_png;
use layer_core::authored::text::{
    FrameKind, Length, LengthUnit, Padding, ResultMode, SpanBody, Story, Tag4, TextAlign,
    TextDirection, TextItem, TextState, UprightMode, WritingMode,
};
use layer_core::authored::{
    CaptureCheckpoint, ImportReportKind, ImportTextSetting, OccurrenceContent,
};
use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
use layer_core::color::{ColorProfile, DocumentColor, RgbSpace, SampleDepth};
use layer_core::package::ImmutableBacking;
use layer_core::package::codec::{OpenOutcome, PreparedPackage, open as open_capy};
use layer_core::{Document, ProjectLimits};
use layer_render_wgpu::{WgpuRasterizer, snapshot::SnapshotGpu};
use layer_svg::{
    SvgImportError, SvgImportLimits, import_svg_bytes, import_svg_bytes_with_fonts,
    import_svg_reader,
};
use layer_text::area::AreaSources;
use layer_text::{
    ComposeInput, Composer, FaceKey, FontDataSource, FontOrigin, MemoryFontSource, Outcome, Work,
    describe_font,
};
use layer_ui::font_files::{FontData, FontPlace, LibraryFonts, unpack_font};
use layer_ui::{
    ImportIntent, ImportOutcome, Localizer, PhotoOpenPolicy, SVG_ERROR_PENDING_FONTS, UiLanguage,
    photo_decode_limits, read_import_with_decoder_and_fonts,
};
use std::io::Cursor;
use std::sync::{Arc, OnceLock, atomic::AtomicBool};

struct ProofFonts {
    source: MemoryFontSource,
    unpacked: Vec<(String, Vec<u8>)>,
}

fn load_proof_fonts() -> &'static ProofFonts {
    static DATA: OnceLock<ProofFonts> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut src = MemoryFontSource::new();
        let mut unpacked = Vec::new();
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
                let arc_bytes: Arc<[u8]> = Arc::from(bytes.as_slice());
                if let Some(mut cand) = describe_font(
                    Arc::clone(&arc_bytes),
                    0,
                    Some(face.sha256),
                    Some(id),
                    FontOrigin::Library,
                ) {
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
                let out_name = packed.file.replace(".woff2", ".ttf");
                unpacked.push((out_name, bytes));
            }
        }
        ProofFonts {
            source: src,
            unpacked,
        }
    })
}

pub(crate) fn render_doc_rgba_and_png(snap_gpu: &SnapshotGpu, doc: &Document) -> (Vec<u8>, Vec<u8>) {
    let [w, h] = doc.composition().size;
    let capture = doc
        .artwork
        .capture(CaptureCheckpoint {
            owner: 1,
            document: doc.artwork.id,
            session_generation: 0,
            artwork_generation: 0,
            working_generation: 0,
            edit_checkpoint: 0,
        })
        .unwrap();
    let mut renderer = snap_gpu.capture(capture, Default::default()).unwrap();
    let pixels = renderer.read_region([0, 0, w, h]).unwrap();
    let target = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(RgbSpace::Srgb),
        profile_assumed: false,
    };
    let encoder =
        layer_color::WorkingEncoder::new(doc.composition().color.space, &target, Default::default())
            .unwrap();
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    encoder
        .encode_premultiplied(&pixels, &mut rgba, None, [0, 0])
        .unwrap();
    let mut builder = SourceBuilder::new([w, h], target, 64 << 20).unwrap();
    let stride = (w as usize) * 4;
    for row in 0..h as usize {
        builder
            .push_row(&rgba[row * stride..(row + 1) * stride])
            .unwrap();
    }
    let src_img = builder.finish().unwrap();
    let mut png = Vec::new();
    write_png(&mut png, &src_img).unwrap();
    (rgba, png)
}

fn collect_texts(doc: &Document) -> Vec<&TextItem> {
    let mut out = Vec::new();
    let scene = doc.scene();
    for &occ in scene.order().iter().rev() {
        let Some(rec) = doc.artwork.occurrences.get(occ) else {
            continue;
        };
        let OccurrenceContent::Vector(vh) = rec.content else {
            continue;
        };
        let Some(vec_obj) = doc.artwork.vectors.get(vh) else {
            continue;
        };
        for (_, r) in vec_obj.records().rev() {
            if let Some(t) = r.text() {
                out.push(t);
            }
        }
    }
    out
}

fn assert_retypeable(name: &str, text_item: &TextItem, suffix: &str, fonts: &MemoryFontSource) {
    let TextState::Editable {
        story,
        frame,
        result,
    } = text_item.state()
    else {
        panic!("{name}: expected editable text item");
    };
    let orig_res = result
        .as_ref()
        .unwrap_or_else(|| panic!("{name}: expected composed result"));
    assert_eq!(
        orig_res.mode(),
        ResultMode::Native,
        "{name}: expected Native result before retyping"
    );
    assert!(
        !orig_res.playback.ink.is_empty(),
        "{name}: expected visible ink before retyping"
    );

    let mut new_text = story.text.to_string();
    new_text.push_str(suffix);
    let mut new_runs = story.runs.to_vec();
    if let Some(last) = new_runs.last_mut() {
        last.0 += suffix.len() as u64;
    } else {
        new_runs.push((suffix.len() as u64, 0));
    }
    let edited = Story {
        text: Arc::from(new_text.as_str()),
        runs: new_runs.into(),
        ..(**story).clone()
    };
    edited
        .canonical_encode()
        .unwrap_or_else(|e| panic!("{name}: edited story failed encode: {e:?}"));

    let input = ComposeInput::new(Arc::new(edited), Arc::clone(frame))
        .with_placement(text_item.placement)
        .with_area_sources(Arc::new(AreaSources::empty()));
    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(prop) = composer.compose(&input, fonts, &mut work) else {
        panic!("{name}: retyped text failed to recompose");
    };
    assert_eq!(prop.result.mode(), ResultMode::Native, "{name}: retyped mode");
    assert!(
        !prop.result.playback.ink.is_empty(),
        "{name}: retyped text has empty ink"
    );
    assert!(
        prop.result.consumed.len >= orig_res.consumed.len,
        "{name}: retyped consumed shrunk ({} < {})",
        prop.result.consumed.len,
        orig_res.consumed.len
    );
}

fn save_and_reopen_capy(name: &str, doc: &Document) -> Document {
    let cancel = AtomicBool::new(false);
    doc.admit(ProjectLimits::for_import())
        .unwrap_or_else(|e| panic!("{name}: admit failed: {e}"));
    doc.validate_integrity()
        .unwrap_or_else(|e| panic!("{name}: validate_integrity failed: {e}"));
    let capture = doc
        .artwork
        .capture(CaptureCheckpoint {
            owner: 1,
            document: doc.artwork.id,
            session_generation: 0,
            artwork_generation: 0,
            working_generation: 0,
            edit_checkpoint: 0,
        })
        .unwrap();
    let prepared = PreparedPackage::prepare(&capture, None, &cancel).unwrap();
    let mut bytes = Vec::new();
    prepared.write(&mut bytes, &cancel).unwrap();
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let OpenOutcome::Candidate { artwork, .. } =
        open_capy(backing, ProjectLimits::for_import(), &cancel).unwrap()
    else {
        panic!("{name}: reopen did not yield Candidate");
    };
    let reopened = Document::from_artwork(artwork).unwrap();
    assert_eq!(
        collect_texts(&reopened).len(),
        collect_texts(doc).len(),
        "{name}: live text count changed across .capy round-trip"
    );
    reopened
}

fn assert_capy_save_reopen(name: &str, doc: &Document) {
    let _ = save_and_reopen_capy(name, doc);
}

fn build_ten_real_app_svgs() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "01_inkscape_shape_inside_fallback",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="180" viewBox="0 0 340 180">
  <defs>
    <rect id="ink-box" x="20" y="20" width="300" height="140"/>
  </defs>
  <rect x="20" y="20" width="300" height="140" rx="10" fill="#f7f9fc" stroke="#355c7d" stroke-width="2"/>
  <text style="font-family:'Open Sans';font-size:18px;line-height:1.35;fill:#1a2233;shape-inside:url(#ink-box);shape-padding:14px">
    <tspan x="34" y="50">Inkscape saves shape-inside </tspan>
    <tspan x="34" y="74">alongside positioned fallback </tspan>
    <tspan x="34" y="98">tspans; Capy reads them once.</tspan>
  </text>
</svg>"##,
            "!",
        ),
        (
            "02_inkscape_multicol_holes_css",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="420" height="240" viewBox="0 0 420 240">
  <style>
    .flow-copy { font-family: 'Arimo'; font-size: 15px; line-height: 1.3; fill: #18202c; }
    .col-bg { fill: #f3f6fb; stroke: #8aa1c1; stroke-width: 1.5; }
    .hole-bg { fill: #fde8e8; stroke: #c53030; stroke-width: 1.5; }
  </style>
  <defs>
    <rect id="col1" x="16" y="16" width="184" height="208"/>
    <rect id="col2" x="220" y="16" width="184" height="208"/>
    <circle id="hole1" cx="108" cy="116" r="34" style="shape-margin:6px"/>
  </defs>
  <rect x="16" y="16" width="184" height="208" class="col-bg"/>
  <rect x="220" y="16" width="184" height="208" class="col-bg"/>
  <circle cx="108" cy="116" r="34" class="hole-bg"/>
  <text class="flow-copy" style="shape-inside:url(#col1) url(#col2);shape-subtract:url(#hole1);shape-padding:8px">
    <tspan x="24" y="40">Two columns flow words </tspan>
    <tspan x="24" y="60">around a circular cutout </tspan>
    <tspan x="24" y="80">and spill cleanly over </tspan>
    <tspan x="24" y="100">into the second column </tspan>
    <tspan x="228" y="40">so every sentence stays </tspan>
    <tspan x="228" y="60">readable and live when </tspan>
    <tspan x="228" y="80">the painter edits it.</tspan>
  </text>
</svg>"##,
            "!",
        ),
        (
            "03_inkscape_multiline_dx_dy_rotate",
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="360" height="180" viewBox="0 0 360 180">
  <rect width="360" height="180" fill="#ffffff"/>
  <text x="24" y="52" font-family="Open Sans" font-size="24" fill="#1b263b">
    <tspan sodipodi:role="line" x="24" y="52">Manual Inkscape lines</tspan>
    <tspan sodipodi:role="line" x="24" y="84">keep exact step spacing</tspan>
  </text>
  <text x="24" y="144" font-family="Arimo" font-size="32" font-weight="700" fill="#b42318" dx="0 0 -2 0" dy="0 0 -6 6" rotate="0 0 -10 8 0">plJava</text>
</svg>"##,
            "!",
        ),
        (
            "04_inkscape_textpath_center_outline",
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="360" height="200" viewBox="0 0 360 200">
  <defs>
    <path id="banner-arc" d="M 30 155 Q 180 25 330 155"/>
  </defs>
  <rect width="360" height="200" fill="#fffdf7"/>
  <path d="M 30 155 Q 180 25 330 155" fill="none" stroke="#d8cfc0" stroke-width="1.5" stroke-dasharray="6 4"/>
  <text font-family="Bangers" font-size="34" text-anchor="middle" fill="#f59e0b" stroke="#1e293b" stroke-width="5" stroke-linejoin="round" paint-order="stroke fill">
    <textPath xlink:href="#banner-arc" startOffset="50%">CURVED BANNER!</textPath>
  </text>
</svg>"##,
            "!",
        ),
        (
            "05_illustrator_dtd_switch_ps_fonts",
            r##"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [
  <!ENTITY ns_ai "http://ns.adobe.com/AdobeIllustrator/10.0/">
  <!ENTITY ns_svg "http://www.w3.org/2000/svg">
]>
<svg xmlns="&ns_svg;" width="360" height="160" viewBox="0 0 360 160">
  <style>
    .st0 { font-family: 'Arimo'; font-size: 28px; fill: #0f172a; }
    .st1 { fill: #2563eb; font-weight: 700; }
    .st2 { font-family: 'Arial-BoldMT'; font-size: 20px; fill: #475569; }
  </style>
  <rect width="360" height="160" fill="#f8fafc"/>
  <switch>
    <foreignObject requiredExtensions="&ns_ai;" width="1" height="1">
      <text x="10" y="40">PRIVATE DUPLICATE MUST NEVER BE READ</text>
    </foreignObject>
    <g>
      <text transform="matrix(1 0 0 1 24 66)" class="st0">capy<tspan class="st1">.art</tspan></text>
      <text transform="matrix(1 0 0 1 24 114)" class="st2">PostScript Bold Name</text>
    </g>
  </switch>
</svg>"##,
            "!",
        ),
        (
            "06_illustrator27_textpath_odd_pct",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="200" viewBox="0 0 360 200">
  <defs>
    <path id="wave-path" d="M 24 120 C 110 40, 250 180, 336 90"/>
  </defs>
  <rect width="360" height="200" fill="#ffffff"/>
  <path d="M 24 120 C 110 40, 250 180, 336 90" fill="none" stroke="#cbd5e1" stroke-width="1.5"/>
  <text font-family="EB Garamond" font-size="22" fill="#1e3a8a" text-anchor="middle">
    <textPath href="#wave-path" startOffset="38.25%" dominant-baseline="central">
      Illustrator
      Path Wave
    </textPath>
  </text>
</svg>"##,
            "!",
        ),
        (
            "07_illustrator_vertical_japanese",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="260" viewBox="0 0 220 260">
  <rect width="220" height="260" fill="#fdfcf8"/>
  <text x="136" y="28" style="writing-mode:tb;glyph-orientation-vertical:0;font-family:'Capy Serif CJK';font-size:26px;fill:#1c1917">第<tspan style="text-combine-upright:all">99</tspan>回東京</text>
  <text x="164" y="132" style="writing-mode:tb;font-family:'Capy Serif CJK';font-size:11px;fill:#57534e">とうきょう</text>
</svg>"##,
            "新",
        ),
        (
            "08_affinity_kerning_x_list",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="140" viewBox="0 0 340 140">
  <rect width="340" height="140" fill="#ffffff"/>
  <text x="24" y="84" font-family="Arimo" font-size="32" fill="#0f172a">Dock<tspan x="94.5px 111.5px " y="84px 84px ">er</tspan></text>
</svg>"##,
            "!",
        ),
        (
            "09_figma_pre_alpha_mask_grad_clip",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="200" viewBox="0 0 360 200">
  <defs>
    <linearGradient id="badge-grad" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#2563eb"/>
      <stop offset="100%" stop-color="#06b6d4"/>
    </linearGradient>
    <mask id="alpha-cut" mask-type="alpha" maskUnits="userSpaceOnUse" x="16" y="16" width="328" height="168">
      <rect x="16" y="16" width="328" height="168" rx="16" fill="#000000"/>
    </mask>
    <clipPath id="pill-clip">
      <rect x="24" y="24" width="120" height="36" rx="18"/>
    </clipPath>
  </defs>
  <g mask="url(#alpha-cut)">
    <rect x="0" y="0" width="360" height="200" fill="#eef2ff"/>
    <rect x="24" y="24" width="120" height="36" fill="url(#badge-grad)" clip-path="url(#pill-clip)"/>
    <text xml:space="preserve" style="white-space: pre" font-family="Open Sans" font-size="16" font-weight="700" fill="#ffffff"><tspan x="46" y="48">FIGMA UI</tspan></text>
    <text xml:space="preserve" style="white-space: pre" font-family="Open Sans" font-size="20" fill="#1e293b" letter-spacing="0em"><tspan x="28" y="102">Figma writes pre tspans</tspan><tspan x="28" y="130">and alpha cut masks.</tspan></text>
  </g>
</svg>"##,
            "!",
        ),
        (
            "10_krita_bubbles_flowroot_xlink",
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="420" height="240" viewBox="0 0 420 240">
  <defs>
    <ellipse id="bubble1" cx="110" cy="78" rx="92" ry="60"/>
    <ellipse id="bubble2" cx="305" cy="78" rx="95" ry="60"/>
    <circle id="hole-b" cx="110" cy="78" r="18" style="shape-margin:4px"/>
  </defs>
  <rect width="420" height="240" fill="#fafafa"/>
  <use xlink:href="#bubble1" fill="#ffffff" stroke="#111827" stroke-width="2"/>
  <use xlink:href="#bubble2" fill="#ffffff" stroke="#111827" stroke-width="2"/>
  <circle cx="110" cy="78" r="18" fill="#fef3c7" stroke="#d97706" stroke-width="1.5"/>
  <text style="font-family:'Arimo';font-size:14px;line-height:1.25;fill:#111827;shape-inside:url(#bubble1) url(#bubble2);shape-subtract:url(#hole-b);shape-padding:10px">Krita chains speech bubbles together and subtracts cutouts cleanly while words spill into the second bubble.</text>
  <rect x="20" y="156" width="380" height="68" fill="#eff6ff" stroke="#2563eb" stroke-width="1.5"/>
  <flowRoot style="font-family:'Arimo';font-size:15px;line-height:0.01%;fill:#1e3a8a">
    <flowRegion><rect x="30" y="164" width="360" height="54"/></flowRegion>
    <flowPara style="line-height:1.3">Legacy Inkscape flowRoot caption paragraph one.</flowPara>
    <flowPara style="line-height:1.3">Second paragraph keeps its own leading.</flowPara>
  </flowRoot>
</svg>"##,
            "!",
        ),
    ]
}

#[test]
fn svg_import_proof_ten_real_app_files_render_retype_and_save() {
    let proof_fonts = load_proof_fonts();
    let fonts = &proof_fonts.source;
    let unpacked_fonts = &proof_fonts.unpacked;
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let gpu = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let snap_gpu = gpu.snapshot_gpu();

    let dump_dir = std::env::var_os("CAPY_SVG_PROOF_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &dump_dir {
        let fonts_dir = dir.join("fonts");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        for (fname, bytes) in unpacked_fonts {
            std::fs::write(fonts_dir.join(fname), bytes).unwrap();
        }
    }

    for (name, svg_src, retype_suffix) in build_ten_real_app_svgs() {
        let outcome = import_svg_bytes_with_fonts(
            svg_src.as_bytes(),
            &format!("{name}.svg"),
            &limits,
            &cancel,
            Some(fonts),
        )
        .unwrap_or_else(|e| panic!("{name}: import failed: {e}"));

        if name == "03_inkscape_multiline_dx_dy_rotate" {
            assert!(
                outcome.report.items.iter().any(|i| i.kind
                    == ImportReportKind::TextSettingNotKept {
                        setting: ImportTextSetting::Spacing
                    }),
                "{name}: expected Spacing note for plJava dy positions, got {:?}",
                outcome.report.items
            );
        } else if name == "05_illustrator_dtd_switch_ps_fonts" {
            assert_eq!(
                outcome.report.items.iter().map(|i| &i.kind).collect::<Vec<_>>(),
                vec![&ImportReportKind::StandInFont {
                    wanted: "Arial-BoldMT".into(),
                    used: "Arimo".into(),
                }],
                "{name}: expected Arial-BoldMT stand-in report, got {:?}",
                outcome.report.items
            );
        } else {
            assert!(
                outcome.report.is_clean(),
                "{name}: expected clean import report, got {:?}",
                outcome.report.items
            );
        }

        let texts = collect_texts(&outcome.document);
        assert!(!texts.is_empty(), "{name}: expected live TextItem(s)");
        for (ti_idx, ti) in texts.iter().enumerate() {
            if name == "03_inkscape_multiline_dx_dy_rotate" && ti_idx == 1 {
                let TextState::Editable { result, .. } = ti.state() else {
                    panic!("{name}: expected editable text");
                };
                let r = result.as_ref().expect("plJava result");
                assert_eq!(r.mode(), ResultMode::SourceOutlines);
                assert!(!r.playback.ink.is_empty());
            } else {
                assert_retypeable(name, ti, retype_suffix, fonts);
            }
        }

        if name == "01_inkscape_shape_inside_fallback" {
            let TextState::Editable { story, frame, result } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(frame.kind, FrameKind::Area);
            assert_eq!(frame.regions.as_ref().unwrap()[0].padding, Padding::Disk(14.0));
            assert_eq!(
                story.text.as_ref(),
                "Inkscape saves shape-inside alongside positioned fallback tspans; Capy reads them once."
            );
            let first_y = texts[0]
                .placement
                .map(result.as_ref().unwrap().fragments[0].origin)[1];
            assert!(
                (first_y - 50.0).abs() < 0.05,
                "Row 1 first baseline must match Inkscape y=50, got {first_y}"
            );
        }
        if name == "02_inkscape_multicol_holes_css" {
            let TextState::Editable { story, frame, result } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(frame.kind, FrameKind::Area);
            assert_eq!(frame.regions.as_ref().unwrap().len(), 2);
            assert_eq!(frame.exclusions.as_ref().unwrap().len(), 1);
            let frags: Vec<&str> = result
                .as_ref()
                .unwrap()
                .fragments
                .iter()
                .filter_map(|f| {
                    let s = f.source.base.start as usize;
                    let e = f.source.base.end()? as usize;
                    story.text.get(s..e)
                })
                .collect();
            for whole in ["second", "column", "cleanly", "cutout"] {
                assert!(
                    frags.iter().any(|piece| piece.contains(whole)),
                    "Row 2 must not break word '{whole}' beside the hole: {frags:?}"
                );
            }
        }
        if name == "03_inkscape_multiline_dx_dy_rotate" {
            let TextState::Editable { story: s0, .. } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(
                s0.text.as_ref(),
                "Manual Inkscape lines\nkeep exact step spacing"
            );
            assert!(s0.spans.is_empty());
            let TextState::Editable { story: s1, .. } = texts[1].state() else {
                panic!("expected editable");
            };
            assert_eq!(s1.text.as_ref(), "plJava");
            assert!(s1.spans.iter().any(|sp| matches!(sp.body, SpanBody::Treatment(_))));
            assert!(s1.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))));
            assert!(s1.chars.iter().all(|c| c.baseline_shift.is_none()));
        }
        if name == "04_inkscape_textpath_center_outline"
            || name == "06_illustrator27_textpath_odd_pct"
        {
            let TextState::Editable { frame, .. } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(frame.kind, FrameKind::Path);
        }
        if name == "05_illustrator_dtd_switch_ps_fonts" {
            assert_eq!(texts.len(), 2);
            for ti in &texts {
                let TextState::Editable { story, .. } = ti.state() else {
                    panic!("expected editable");
                };
                assert!(!story.text.contains("PRIVATE DUPLICATE"));
            }
            let TextState::Editable { story: s1, .. } = texts[1].state() else {
                panic!("expected editable");
            };
            assert_eq!(s1.fonts[0].postscript.as_deref(), Some("Arial-BoldMT"));
        }
        if name == "07_illustrator_vertical_japanese" {
            let TextState::Editable { story, .. } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(story.writing, Some(WritingMode::VerticalRl));
            assert!(story.spans.iter().any(|sp| {
                matches!(sp.body, SpanBody::Upright(u) if u.mode == UprightMode::Combine)
            }));
        }
        if name == "08_affinity_kerning_x_list" {
            let TextState::Editable { story, .. } = texts[0].state() else {
                panic!("expected editable");
            };
            assert_eq!(story.text.as_ref(), "Docker");
            assert!(
                story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pair(_))),
                "Affinity kerning must become PairSpan: {:?}",
                story.spans
            );
            assert!(
                !story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))),
                "Affinity kerning must leave zero PenSpans: {:?}",
                story.spans
            );
        }
        if name == "09_figma_pre_alpha_mask_grad_clip" {
            assert_eq!(texts.len(), 2);
            assert!(
                outcome.document.artwork.objects.iter().count() == 0,
                "Figma alpha-cut mask must become V25 clip with zero raster layers"
            );
        }
        if name == "10_krita_bubbles_flowroot_xlink" {
            assert_eq!(texts.len(), 2);
            let TextState::Editable { story: s0, frame: f0, result: r0 } = texts[0].state() else {
                panic!("expected editable");
            };
            let TextState::Editable { frame: f1, story: s1, .. } = texts[1].state() else {
                panic!("expected editable");
            };
            assert_eq!(f0.kind, FrameKind::Area);
            assert_eq!(f1.kind, FrameKind::Area);
            assert!(s1.text.contains('\n'));
            let frags: Vec<&str> = r0
                .as_ref()
                .unwrap()
                .fragments
                .iter()
                .filter_map(|f| {
                    let s = f.source.base.start as usize;
                    let e = f.source.base.end()? as usize;
                    s0.text.get(s..e)
                })
                .collect();
            for whole in ["Krita", "cutouts", "subtracts", "bubbles"] {
                assert!(
                    frags.iter().any(|piece| piece.contains(whole)),
                    "Row 10 must not break word '{whole}' beside the hole: {frags:?}"
                );
            }
        }

        assert_capy_save_reopen(name, &outcome.document);

        let (rgba, png) = render_doc_rgba_and_png(&snap_gpu, &outcome.document);
        let non_empty_pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 0)
            .count();
        assert!(
            non_empty_pixels > 500,
            "{name}: rendered document has too few visible pixels ({non_empty_pixels})"
        );

        if let Some(dir) = &dump_dir {
            std::fs::write(dir.join(format!("{name}.svg")), svg_src).unwrap();
            std::fs::write(dir.join(format!("{name}.capy.png")), &png).unwrap();
        }
    }
}

#[test]
fn svg_import_proof_reports_every_deviation() {
    let fonts = &load_proof_fonts().source;
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();

    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240">
      <style>@import url("https://example.invalid/font.css");</style>
      <defs>
        <filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
        <linearGradient id="fade"><stop offset="0%" stop-color="white" stop-opacity="1"/><stop offset="100%" stop-color="black" stop-opacity="0"/></linearGradient>
        <mask id="soft"><rect width="120" height="80" fill="url(#fade)"/></mask>
        <pattern id="dots" width="8" height="8" patternUnits="userSpaceOnUse"><circle cx="4" cy="4" r="2" fill="#2563eb"/></pattern>
        <path id="p" d="M 10 180 L 280 180"/>
      </defs>
      <script>console.log("ignored")</script>
      <image href="https://example.invalid/pic.png" width="40" height="40"/>
      <g filter="url(#blur)"><text x="10" y="30" font-family="Arimo" font-size="18">Filtered text</text></g>
      <rect x="10" y="50" width="100" height="50" fill="#10b981" mask="url(#soft)"/>
      <text x="10" y="130" font-family="Arimo" font-size="20" fill="url(#dots)">Pattern text</text>
      <text font-family="Arimo" font-size="18"><textPath href="#p" method="stretch">Stretched</textPath></text>
      <text x="10" y="210" font-family="Arimo" font-size="16" textLength="200">Fitted</text>
      <rect x="200" y="20" width="40" height="40" fill="#f97316"><animate attributeName="x" from="200" to="240" dur="1s"/></rect>
    </svg>"##;

    let out = import_svg_bytes_with_fonts(svg, "deviations.svg", &limits, &cancel, Some(fonts))
        .unwrap();
    let kinds: Vec<&ImportReportKind> = out.report.items.iter().map(|i| &i.kind).collect();
    assert!(kinds.contains(&&ImportReportKind::ShapeAsPixels), "{kinds:?}");
    assert!(kinds.contains(&&ImportReportKind::TextAsPixels), "{kinds:?}");
    assert!(kinds.contains(&&ImportReportKind::PatternFillAsPixels), "{kinds:?}");
    assert!(kinds.contains(&&ImportReportKind::AnimationTimingNotKept), "{kinds:?}");
    assert!(
        kinds.contains(&&ImportReportKind::TextSettingNotKept {
            setting: ImportTextSetting::Spacing
        }),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&&ImportReportKind::UnrecognizedLayerData {
            key: "External SVG link".into()
        }),
        "{kinds:?}"
    );
}

#[test]
fn svg_import_proof_hostile_and_broken_inputs_never_panic() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();

    let billion_laughs = br#"<!DOCTYPE svg [
      <!ENTITY a "0123456789abcdef">
      <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
      <!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">
      <!ENTITY d "&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;">
      <!ENTITY e "&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;">
    ]><svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text>&e;</text></svg>"#;
    let err = import_svg_bytes(billion_laughs, "bomb.svg", &limits, &cancel).unwrap_err();
    assert_eq!(err, SvgImportError::EntityLimitExceeded);

    let xxe = br#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text>&x;</text></svg>"#;
    assert!(import_svg_bytes(xxe, "xxe.svg", &limits, &cancel).is_err());

    let mut deep = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">"#);
    for _ in 0..400 {
        deep.push_str("<g>");
    }
    deep.push_str(r#"<rect width="10" height="10"/>"#);
    for _ in 0..400 {
        deep.push_str("</g>");
    }
    deep.push_str("</svg>");
    assert_eq!(
        import_svg_bytes(deep.as_bytes(), "deep.svg", &limits, &cancel).unwrap_err(),
        SvgImportError::DepthLimitExceeded
    );

    let cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <defs>
        <g id="a"><use href="#b"/></g>
        <g id="b"><use href="#a"/></g>
      </defs>
      <use href="#a"/>
    </svg>"##;
    assert!(import_svg_bytes(cycle, "cycle.svg", &limits, &cancel).is_ok());

    let huge = br#"<svg xmlns="http://www.w3.org/2000/svg" width="9999999" height="9999999"><rect width="10" height="10"/></svg>"#;
    assert!(matches!(
        import_svg_bytes(huge, "huge.svg", &limits, &cancel).unwrap_err(),
        SvgImportError::UnsupportedDimension { .. }
    ));

    let oversized = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"100\"><text>{}</text></svg>",
        "A".repeat(700 * 1024)
    );
    let tight = SvgImportLimits {
        max_file_bytes: 512 * 1024,
        ..SvgImportLimits::default()
    };
    assert!(matches!(
        import_svg_reader(Cursor::new(oversized.as_bytes()), "big.svg", &tight, &cancel).unwrap_err(),
        SvgImportError::TooLarge(_)
    ));

    for broken in [
        &b""[..],
        &b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"[..],
        &b"<svg xmlns='http://www.w3.org/2000/svg'><text>unclosed"[..],
        &b"\x1f\x8b\x08\x00corrupt-gzip"[..],
    ] {
        let res = import_svg_reader(Cursor::new(broken), "broken.svg", &limits, &cancel);
        assert!(res.is_err(), "broken input must return Err");
        assert!(!res.unwrap_err().to_string().is_empty());
    }
}

fn open_svg_via_app_open_lang(
    name: &str,
    svg_bytes: &[u8],
    language: Option<UiLanguage>,
) -> (Document, Vec<ImportReportKind>) {
    let cancel = AtomicBool::new(false);
    let fonts = LibraryFonts::new(&[]);
    let loc = language.map(Localizer::shared);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library");
    for _ in 0..16 {
        match read_import_with_decoder_and_fonts(
            Cursor::new(svg_bytes),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from(format!("{name}.svg")),
            loc.as_deref(),
            ProjectLimits::for_import(),
            photo_decode_limits(),
            &cancel,
            Some(&fonts),
            |mut input, limits, cancel| crate::photo_reader::local(&mut input, limits, cancel),
        ) {
            Ok(ImportOutcome::Editable(imported)) => {
                let notes = imported
                    .project
                    .artwork
                    .import_reports
                    .iter()
                    .flat_map(|(_, _, r)| r.items.iter().map(|i| i.kind.clone()))
                    .chain(
                        imported
                            .project
                            .artwork
                            .import_notes
                            .iter()
                            .flat_map(|(_, _, n)| n.items.iter().cloned()),
                    )
                    .collect();
                return (imported.project, notes);
            }
            Err(ref msg) if msg == SVG_ERROR_PENDING_FONTS => {
                let wanted = fonts.take_wanted_files();
                assert!(!wanted.is_empty(), "{name}: PendingFonts with no wanted files");
                for file in wanted {
                    let data = match &file.place {
                        FontPlace::Packaged(rel) => rel
                            .strip_prefix("fonts/")
                            .and_then(|f| std::fs::read(root.join(f)).ok())
                            .and_then(|raw| unpack_font(raw).ok())
                            .map(FontData::from),
                        _ => None,
                    };
                    fonts.install_file(file, data);
                }
            }
            Ok(_) => panic!("{name}: expected editable SVG document"),
            Err(e) => panic!("{name}: app open failed: {e}"),
        }
    }
    panic!("{name}: exceeded font-load retries");
}

fn count_paths(doc: &Document) -> usize {
    doc.artwork
        .vectors
        .iter()
        .map(|(_, _, vo)| vo.paths().count())
        .sum()
}

fn region_ink(
    rgba: &[u8],
    extent: [u32; 2],
    [x0, y0, x1, y1]: [u32; 4],
    pred: impl Fn([u8; 4]) -> bool,
) -> usize {
    let [w, h] = extent;
    let rx0 = x0.min(w);
    let ry0 = y0.min(h);
    let rx1 = x1.min(w);
    let ry1 = y1.min(h);
    let mut count = 0usize;
    for y in ry0..ry1 {
        let row = (y as usize) * (w as usize) * 4;
        for x in rx0..rx1 {
            let off = row + (x as usize) * 4;
            let px = [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]];
            if pred(px) {
                count += 1;
            }
        }
    }
    count
}

fn is_dark_ink(px: [u8; 4]) -> bool {
    px[3] > 32 && (px[0] < 200 || px[1] < 200 || px[2] < 200)
}

fn is_green_ink(px: [u8; 4]) -> bool {
    px[3] > 32 && px[1] > 120 && px[1] > px[0].saturating_add(40) && px[1] > px[2].saturating_add(30)
}

const GREEN_40X40_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAACgAAAAoAQMAAAC2MCouAAAAIGNIUk0AAHomAACAhAAA+gAAAIDoAAB1MAAA6mAAADqYAAAXcJy6UTwAAAADUExURRS0WrdC5SAAAAAHdElNRQfqDBwJESddNjqWAAAAJXRFWHRkYXRlOmNyZWF0ZQAyMDI2LTEyLTI4VDA5OjE3OjM5KzAwOjAwd0GCLAAAACV0RVh0ZGF0ZTptb2RpZnkAMjAyNi0xMi0yOFQwOToxNzozOSswMDowMAYcOpAAAAAodEVYdGRhdGU6dGltZXN0YW1wADIwMjYtMTItMjhUMDk6MTc6MzkrMDA6MDBRCRtPAAAADElEQVQI12NgGFkAAADwAAHXt5aiAAAAAElFTkSuQmCC";

fn build_astra_and_raster_proof_svgs() -> Vec<(&'static str, Option<UiLanguage>, String)> {
    let wrap = |w: u32, h: u32, inner: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>{inner}</svg>"
        )
    };
    vec![
        (
            "11_astra_01_text_beside_textpath",
            None,
            wrap(320, 120, r##"<defs><path id="p" d="M60 40H160"/></defs><text x="8" y="40" font-family="Arimo" font-size="16">Pay <textPath href="#p">10</textPath><tspan x="180" y="40">USD</tspan></text>"##),
        ),
        (
            "12_astra_02_textlength_app_open",
            None,
            wrap(320, 100, r##"<text x="10" y="35" font-family="Arimo" font-size="16" textLength="120">ABC</text>"##),
        ),
        (
            "13_astra_03_centered_near_vertical",
            None,
            wrap(320, 140, r##"<g><text x="40" y="20" writing-mode="vertical-rl" font-family="Capy Serif CJK" font-size="20">東京</text><text x="220" y="90" text-anchor="middle" font-family="Arimo" font-size="18">SALE</text></g>"##),
        ),
        (
            "14_astra_04_wrapped_shape_inside_area",
            None,
            wrap(320, 130, r##"<defs><rect id="r" x="20" y="10" width="160" height="100"/></defs><rect x="20" y="10" width="160" height="100" fill="none" stroke="#cbd5e1"/><text style="shape-inside:url(#r);shape-padding:5px;font-family:Arimo;font-size:16px"><tspan x="25" y="80">re</tspan><tspan x="42" y="80">do</tspan></text>"##),
        ),
        (
            "15_astra_05_kerning_off_and_shift",
            None,
            wrap(320, 100, r##"<text x="10" y="40" font-family="Arimo" font-size="40" font-kerning="none">A<tspan x="180" y="36" dx="4" font-size="20">B</tspan></text>"##),
        ),
        (
            "16_astra_06_percent_size_and_p8_lines",
            None,
            wrap(320, 100, r##"<g font-size="16"><text font-family="Arimo" style="font-size:125%;line-height:1.5"><tspan x="10" y="30">A</tspan><tspan x="10" y="60">B</tspan></text></g>"##),
        ),
        (
            "17_astra_07_standin_axes_and_no_inferred_bold",
            None,
            wrap(320, 100, r##"<text x="8" y="54" font-family="Zqxw,Arimo" font-size="40" font-weight="700" style="font-variation-settings:'wght' 400;letter-spacing:1px">A<tspan font-family="Arimo">B</tspan></text>"##),
        ),
        (
            "18_astra_08_direction_ltr_start_arabic",
            None,
            wrap(320, 100, r##"<text x="130" y="40" text-anchor="start" font-family="Noto Kufi Arabic" font-size="22">سلام</text>"##),
        ),
        (
            "19_astra_09_inline_size_child_coords",
            None,
            wrap(320, 100, r##"<text text-anchor="middle" font-family="Arimo" font-size="20" style="inline-size:100px"><tspan x="120" y="50">Hello</tspan></text>"##),
        ),
        (
            "20_astra_10_userspace_gradient_folded_origin",
            None,
            wrap(320, 100, r##"<defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x1="100" x2="180"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs><text x="100" y="50" fill="url(#g)" font-family="Arimo" font-size="32">TEST</text>"##),
        ),
        (
            "21_raster_pattern_fill",
            None,
            wrap(320, 110, r##"<defs><pattern id="dots" width="8" height="8" patternUnits="userSpaceOnUse"><rect width="8" height="8" fill="#dbeafe"/><circle cx="4" cy="4" r="2.2" fill="#2563eb"/></pattern></defs><text x="16" y="72" font-family="Arimo" font-size="44" font-weight="700" fill="url(#dots)">PATTERN</text>"##),
        ),
        (
            "22_raster_outline_gradient",
            None,
            wrap(320, 110, r##"<defs><linearGradient id="og" x1="0" y1="0" x2="1" y2="0"><stop offset="0%" stop-color="#ef4444"/><stop offset="100%" stop-color="#2563eb"/></linearGradient></defs><text x="16" y="72" font-family="Arimo" font-size="40" font-weight="700" fill="url(#og)" stroke="#0f172a" stroke-width="2.5" stroke-dasharray="4 2" paint-order="stroke fill">OUTLINE</text>"##),
        ),
        (
            "23_raster_blur_group",
            None,
            wrap(320, 110, r##"<defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter></defs><g filter="url(#blur)"><text x="16" y="72" font-family="Arimo" font-size="40" fill="#1e293b">Blurred</text></g>"##),
        ),
        (
            "24_raster_mask_group",
            None,
            wrap(320, 110, r##"<defs><linearGradient id="fade"><stop offset="0%" stop-color="white"/><stop offset="100%" stop-color="#444"/></linearGradient><mask id="soft"><rect width="320" height="110" fill="url(#fade)"/></mask></defs><g mask="url(#soft)"><text x="16" y="72" font-family="Arimo" font-size="40" fill="#0f766e">Masked</text></g>"##),
        ),
        (
            "25_raster_textpath_before_after",
            None,
            wrap(320, 110, r##"<defs><path id="tp" d="M 88 78 Q 160 28 232 78"/></defs><text x="14" y="78" font-family="Arimo" font-size="22" fill="#1e293b">Lead <textPath href="#tp">Curve</textPath> Tail</text>"##),
        ),
        (
            "b01_hidden",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><rect width="4" height="4"/><defs><path id="p" d="M40 70H300"/></defs><text font-family="Arimo"><tspan display="none">x</tspan><textPath href="#p">PAY</textPath><tspan x="10" y="110">USD</tspan></text></svg>"##.to_owned(),
        ),
        (
            "b02_offset",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><rect width="4" height="4"/><defs><path id="p" d="M40 70H300"/></defs><text x="8" y="30" font-family="Arimo" font-size="20">Pay<textPath href="#p" startOffset="-1">TOTAL</textPath></text></svg>"##.to_owned(),
        ),
        (
            "b03_rotate",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><rect width="4" height="4"/><defs><path id="p" d="M40 70H300"/></defs><text rotate="35" font-family="Arimo"><textPath href="#p">ABC</textPath></text></svg>"##.to_owned(),
        ),
        (
            "b04_nested",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120"><g transform="matrix(1,0,0,1,20,24)"><text xml:space="preserve"><tspan direction="rtl" unicode-bidi="embed" text-anchor="end"><tspan x="280" y="26" font-family="'Noto Kufi Arabic', sans-serif" font-size="28">مرحبا </tspan><tspan x="174" y="26" font-family="'Noto Kufi Arabic', sans-serif" font-size="28"> بالعالم</tspan></tspan></text><g data-capy-emoji="11:😀"><path d="M 180 4 L 204 4 L 204 28 L 180 28 Z" fill="#ffcc00"/><g><text x="12" y="75" font-family="Arimo">KEEP</text></g></g></g></svg>"##.to_owned(),
        ),
        (
            "b05_extra",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="220"><g><text writing-mode="vertical-rl" xml:space="preserve" style="writing-mode:vertical-rl;font-family:'Capy Serif CJK';font-size:20px"><tspan x="320" y="20">一</tspan><tspan x="290" y="20">二</tspan><tspan x="260" y="20">三</tspan><tspan x="230" y="20">四</tspan><tspan x="200" y="20">五</tspan><tspan x="170" y="20">第話</tspan></text><text x="170" y="42" data-capy-upright="23:12" text-anchor="middle" xml:space="preserve"><tspan font-family="'Capy Serif CJK'" font-size="20">12</tspan></text><rect width="4" height="4"/></g></svg>"##.to_owned(),
        ),
        (
            "b06_moved",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="220"><g><text writing-mode="vertical-rl" xml:space="preserve" style="writing-mode:vertical-rl;font-family:'Capy Serif CJK';font-size:20px"><tspan x="320" y="20">一</tspan><tspan x="290" y="20">二</tspan><tspan x="260" y="20">三</tspan><tspan x="230" y="20">四</tspan><tspan x="200" y="20">五</tspan><tspan x="170" y="20">第話</tspan></text><text x="170" y="200" data-capy-upright="23:12" text-anchor="middle" xml:space="preserve"><tspan font-family="'Capy Serif CJK'" font-size="20">12</tspan></text></g></svg>"##.to_owned(),
        ),
        (
            "b07_only",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><g><text xml:space="preserve"><tspan/></text><g data-capy-emoji="0:😀"><path d="M20 20h24v24H20Z"/></g></g></svg>"##.to_owned(),
        ),
        (
            "b08_direction",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text x="10" y="40" font-family="Arimo">X<tspan direction="rtl" unicode-bidi="bidi-override">ABC</tspan>Y</text></svg>"##.to_owned(),
        ),
        (
            "b09_empty",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text x="10" y="40" style="inline-size:250px;font-family:Arimo"><tspan x="10">re</tspan><tspan x="30"/>do</text></svg>"##.to_owned(),
        ),
        (
            "b10a_lines_dy",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" font-family="Arimo"><tspan sodipodi:role="line" x="10" y="30">one</tspan><tspan sodipodi:role="line" x="10" dy="30">two</tspan></text></svg>"##.to_owned(),
        ),
        (
            "b10b_lines_shifted_x",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" font-family="Arimo"><tspan sodipodi:role="line" x="10" y="30">one</tspan><tspan sodipodi:role="line" x="110" y="60">two</tspan></text></svg>"##.to_owned(),
        ),
        (
            "b11_kern",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text x="10" y="40" font-family="Arimo" font-size="20" style="font-feature-settings:'kern' 0" dx="0 4">AV</text></svg>"##.to_owned(),
        ),
        (
            "b12_weight",
            None,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><text x="10" y="40" font-family="Arimo" font-weight="bolder">A<tspan>B</tspan></text></svg>"##.to_owned(),
        ),
        (
            "b13_size",
            None,
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" style="width:640px;height:360px" viewBox="0 0 320 180"><rect style="width:160px;height:80px"/><circle cx="250" cy="90" r="10"/><image style="width:40px;height:30px" x="10" y="100" href="data:image/png;base64,{GREEN_40X40_PNG_B64}"/></svg>"##
            ),
        ),
        (
            "b14a_blur",
            None,
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter></defs><rect width="200" height="180" fill="#eee"/><image id="pic" x="20" y="100" width="40" height="40" filter="url(#blur)" href="data:image/png;base64,{GREEN_40X40_PNG_B64}"/></svg>"##
            ),
        ),
        (
            "b14b_clip",
            None,
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><defs><clipPath id="half"><rect x="20" y="100" width="20" height="40"/></clipPath></defs><rect width="200" height="180" fill="#eee"/><image id="pic" x="20" y="100" width="40" height="40" clip-path="url(#half)" href="data:image/png;base64,{GREEN_40X40_PNG_B64}"/></svg>"##
            ),
        ),
        (
            "b15a_lang_fr",
            Some(UiLanguage::French),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><switch><text systemLanguage="fr" x="10" y="40" font-family="Arimo">OUI</text><text x="10" y="40" font-family="Arimo">YES</text></switch></svg>"##.to_owned(),
        ),
        (
            "b15b_lang_en_fallback",
            Some(UiLanguage::German),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><switch><text systemLanguage="fr" x="10" y="40" font-family="Arimo">OUI</text><text systemLanguage="en" x="10" y="40" font-family="Arimo">ENG</text><text x="10" y="40" font-family="Arimo">LAST</text></switch></svg>"##.to_owned(),
        ),
        (
            "b15c_lang_last_default",
            Some(UiLanguage::German),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><switch><text systemLanguage="fr" x="10" y="40" font-family="Arimo">OUI</text><text x="10" y="40" font-family="Arimo">FIRST</text><text x="10" y="40" font-family="Arimo">LAST</text></switch></svg>"##.to_owned(),
        ),
    ]
}

#[test]
fn svg_import_astra_ten_files_through_app_open() {
    let proof_fonts = load_proof_fonts();
    let gpu = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let snap_gpu = gpu.snapshot_gpu();
    let dump_dir = std::env::var_os("CAPY_SVG_PROOF_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &dump_dir {
        let fonts_dir = dir.join("fonts");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        for (fname, bytes) in &proof_fonts.unpacked {
            std::fs::write(fonts_dir.join(fname), bytes).unwrap();
        }
    }

    let mut failures: Vec<String> = Vec::new();
    for (name, lang, svg_src) in build_astra_and_raster_proof_svgs() {
        let (doc, notes) = open_svg_via_app_open_lang(name, svg_src.as_bytes(), lang);
        let reopened = save_and_reopen_capy(name, &doc);

        let mut verify_doc = |stage: &str, d: &Document, check_notes: bool| {
            let texts = collect_texts(d);
            let (rgba, png) = render_doc_rgba_and_png(&snap_gpu, d);
            let ext = d.composition().size;

            let mut check = |cond: bool, msg: String| {
                if !cond {
                    failures.push(format!("{name} [{stage}]: {msg}"));
                }
            };

            for ti in &texts {
                if let TextState::Editable { result, .. } = ti.state() {
                    check(
                        result.as_ref().is_some_and(|r| !r.playback.ink.is_empty()),
                        format!("text has empty saved picture (mode={:?})", result.as_ref().map(|r| r.mode())),
                    );
                }
            }

            match name {
                "11_astra_01_text_beside_textpath" => {
                    let joined: String = texts
                        .iter()
                        .filter_map(|t| match t.state() {
                            TextState::Editable { story, .. } => Some(story.text.as_ref()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("|");
                    check(
                        joined.contains("Pay") && joined.contains("10") && joined.contains("USD"),
                        format!("missing words beside textPath: got '{joined}'"),
                    );
                }
                "12_astra_02_textlength_app_open" => {
                    check(!texts.is_empty(), "expected live TextItem for textLength".into());
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "ABC", format!("expected ABC, got {:?}", story.text));
                        check(
                            story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Fit(_))),
                            "expected FitSpan S7.3".into(),
                        );
                        check(
                            result.as_ref().is_some_and(|r| r.mode() == ResultMode::SourceOutlines && !r.playback.ink.is_empty()),
                            format!("expected non-empty SourceOutlines, got {:?}", result.as_ref().map(|r| (r.mode(), r.playback.ink.len()))),
                        );
                    }
                }
                "13_astra_03_centered_near_vertical" => {
                    check(texts.len() == 2, format!("expected 2 separate texts, got {}", texts.len()));
                    let joined: String = texts
                        .iter()
                        .filter_map(|t| match t.state() {
                            TextState::Editable { story, .. } => Some(story.text.as_ref()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("|");
                    check(joined.contains("東京") && joined.contains("SALE"), format!("got '{joined}'"));
                }
                "14_astra_04_wrapped_shape_inside_area" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, frame, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "redo", format!("expected 'redo', got {:?}", story.text));
                        check(frame.kind == FrameKind::Area, format!("expected FrameKind::Area, got {:?}", frame.kind));
                        check(
                            frame.regions.as_ref().is_some_and(|r| r[0].padding == Padding::Disk(5.0)),
                            format!("expected 5px padding, got {:?}", frame.regions),
                        );
                    }
                }
                "15_astra_05_kerning_off_and_shift" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "AB", format!("expected AB, got {:?}", story.text));
                        check(
                            !story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pair(_))),
                            format!("must not emit PairSpan: {:?}", story.spans),
                        );
                        check(
                            story.chars.iter().all(|c| c.baseline_shift.is_none()),
                            format!("must not emit C8 baseline_shift: {:?}", story.chars),
                        );
                        check(
                            story.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Pen(p) if p.x.is_some() && p.y.is_some() && p.dx.is_some())),
                            format!("expected S7.2 PenSpan with x, y, dx: {:?}", story.spans),
                        );
                    }
                }
                "16_astra_06_percent_size_and_p8_lines" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(
                            story.chars.iter().all(|c| (c.size.unwrap_or(0.0) - 20.0).abs() < 0.05),
                            format!("percent font-size reapplied: {:?}", story.chars.iter().map(|c| c.size).collect::<Vec<_>>()),
                        );
                        check(story.text.as_ref() == "A\nB", format!("expected 'A\\nB', got {:?}", story.text));
                        check(
                            story.paragraphs.first().and_then(|p| p.auto_leading).is_some_and(|v| (v - 1.5).abs() < 1e-4),
                            format!("expected P8=1.5: {:?}", story.paragraphs),
                        );
                        check(
                            story.chars.iter().all(|c| c.leading.is_none()),
                            format!("expected C7 unset when P8 matches: {:?}", story.chars.iter().map(|c| c.leading).collect::<Vec<_>>()),
                        );
                    }
                }
                "17_astra_07_standin_axes_and_no_inferred_bold" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "AB", format!("expected AB, got {:?}", story.text));
                        let ca = &story.chars[story.runs[0].1 as usize];
                        let cb = &story.chars[story.runs[1].1 as usize];
                        let si_wght = ca.stand_in.as_ref().and_then(|s| s.axes.iter().find(|(t, _)| *t == Tag4(*b"wght")).map(|(_, v)| *v));
                        check(
                            si_wght.is_some_and(|w| (w - 400.0).abs() < 0.5),
                            format!("stand-in must keep explicit wght=400, got {:?}", ca.stand_in),
                        );
                        check(cb.synthesis.unwrap_or(0) == 0, format!("must not infer drawn bold on B: {:?}", cb.synthesis));
                        check(
                            cb.tracking.is_some_and(|l| l.unit == LengthUnit::Px && (l.value - 1.0).abs() < 0.05),
                            format!("must keep 1px tracking on B: {:?}", cb.tracking),
                        );
                    }
                }
                "18_astra_08_direction_ltr_start_arabic" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "سلام", format!("expected Arabic word, got {:?}", story.text));
                        check(
                            story.paragraphs.first().and_then(|p| p.direction) == Some(TextDirection::Ltr),
                            format!("expected explicit LTR direction: {:?}", story.paragraphs),
                        );
                        check(
                            story.paragraphs.first().and_then(|p| p.alignment).unwrap_or(TextAlign::Start) == TextAlign::Start,
                            format!("expected Start alignment: {:?}", story.paragraphs),
                        );
                    }
                }
                "19_astra_09_inline_size_child_coords" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "Hello", format!("expected Hello, got {:?}", story.text));
                        check(
                            (ti.placement.0[4] - 70.0).abs() < 0.5,
                            format!("expected inline-size left=70, got {}", ti.placement.0[4]),
                        );
                        let base_y = result
                            .as_ref()
                            .and_then(|r| r.fragments.first())
                            .map(|f| ti.placement.map(f.origin)[1]);
                        check(
                            base_y.is_some_and(|y| (y - 50.0).abs() < 0.1),
                            format!("expected inline-size baseline y=50, got {base_y:?}"),
                        );
                    }
                }
                "20_astra_10_userspace_gradient_folded_origin" => {
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "TEST", format!("expected TEST, got {:?}", story.text));
                        let mut grad_tx_x = None;
                        if let Some(p) = story.chars[0].paint.as_ref() {
                            for e in p.entries.iter() {
                                if let layer_core::authored::vector::PaintEntry::Fill(f) = e
                                    && let layer_core::authored::vector::Paint::Gradient { gradient, .. } = &f.paint
                                {
                                    grad_tx_x = Some(gradient.transform.0[4]);
                                }
                            }
                        }
                        check(
                            grad_tx_x.is_some_and(|tx| (tx - (-100.0)).abs() < 0.5),
                            format!("userSpaceOnUse gradient not rebased by folded origin -100: tx_x={grad_tx_x:?}"),
                        );
                    }
                }
                "21_raster_pattern_fill" | "22_raster_outline_gradient" => {
                    check(d.artwork.objects.iter().count() == 1, format!("expected 1 raster image, got {}", d.artwork.objects.iter().count()));
                    if check_notes {
                        check(notes.contains(&ImportReportKind::PatternFillAsPixels), format!("missing PatternFillAsPixels in {notes:?}"));
                    }
                }
                "23_raster_blur_group" | "24_raster_mask_group" | "25_raster_textpath_before_after" => {
                    check(d.artwork.objects.iter().count() == 1, format!("expected 1 raster image, got {}", d.artwork.objects.iter().count()));
                    if check_notes {
                        check(notes.contains(&ImportReportKind::TextAsPixels), format!("missing TextAsPixels in {notes:?}"));
                    }
                }
                "b01_hidden" => {
                    check(texts.len() == 2, format!("expected PAY and USD, got {}", texts.len()));
                    let words: Vec<&str> = texts
                        .iter()
                        .filter_map(|t| match t.state() {
                            TextState::Editable { story, .. } => Some(story.text.as_ref()),
                            _ => None,
                        })
                        .collect();
                    check(words.contains(&"PAY") && words.contains(&"USD"), format!("got {words:?}"));
                    let pay_ink = region_ink(&rgba, ext, [35, 48, 110, 76], is_dark_ink);
                    let usd_ink = region_ink(&rgba, ext, [5, 88, 70, 118], is_dark_ink);
                    check(pay_ink > 20, format!("PAY ink missing ({pay_ink})"));
                    check(usd_ink > 20, format!("USD ink missing ({usd_ink})"));
                }
                "b02_offset" => {
                    check(d.artwork.objects.iter().count() == 1, format!("expected raster picture for negative startOffset, got {}", d.artwork.objects.iter().count()));
                    if check_notes {
                        check(notes.contains(&ImportReportKind::TextAsPixels), format!("missing TextAsPixels in {notes:?}"));
                    }
                    let pay_ink = region_ink(&rgba, ext, [4, 8, 56, 40], is_dark_ink);
                    let total_ink = region_ink(&rgba, ext, [36, 46, 130, 78], is_dark_ink);
                    check(pay_ink > 40, format!("Pay ink missing ({pay_ink})"));
                    check(total_ink > 60, format!("TOTAL ink missing ({total_ink})"));
                }
                "b03_rotate" => {
                    check(texts.len() == 1, format!("expected 1 text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, frame, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "ABC", format!("got {:?}", story.text));
                        check(frame.kind == FrameKind::Path, format!("expected Path frame, got {:?}", frame.kind));
                        let expected_rad = 35.0_f64.to_radians();
                        let has_rot = story.spans.iter().any(|sp| {
                            sp.range.start == 0
                                && sp.range.len == 3
                                && matches!(&sp.body, SpanBody::Treatment(tr) if tr.transform.as_ref().is_some_and(|t| (t.turn - expected_rad).abs() < 1e-3))
                        });
                        check(has_rot, format!("missing 35deg rotation on ABC textPath: {:?}", story.spans));
                    }
                    let ink = region_ink(&rgba, ext, [30, 45, 110, 95], is_dark_ink);
                    check(ink > 30, format!("rotated textPath ink too small ({ink})"));
                }
                "b04_nested" => {
                    check(texts.len() == 2, format!("expected Arabic+emoji and KEEP, got {}", texts.len()));
                    check(count_paths(d) == 0, format!("emoji fallback path must be replaced, got {} paths", count_paths(d)));
                    let mut saw_ar = false;
                    let mut saw_keep = false;
                    for ti in &texts {
                        if let TextState::Editable { story, .. } = ti.state() {
                            if story.text.as_ref() == "مرحبا 😀 بالعالم" {
                                saw_ar = true;
                            } else if story.text.as_ref() == "KEEP" {
                                saw_keep = true;
                                check(
                                    (ti.placement.0[4] - 32.0).abs() < 1.0 && (ti.placement.0[5] - 99.0).abs() < 1.0,
                                    format!("KEEP displaced: {:?}", ti.placement.0),
                                );
                            }
                        }
                    }
                    check(saw_ar && saw_keep, format!("saw_ar={saw_ar} saw_keep={saw_keep}"));
                    let keep_ink = region_ink(&rgba, ext, [26, 80, 95, 108], is_dark_ink);
                    check(keep_ink > 30, format!("KEEP ink missing ({keep_ink})"));
                }
                "b05_extra" => {
                    check(texts.len() == 1, format!("merged 12 must not duplicate, got {} texts", texts.len()));
                    check(count_paths(d) == 1, format!("extra rect must remain, got {} paths", count_paths(d)));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.contains("第12話"), format!("got {:?}", story.text));
                        check(
                            story.spans.iter().any(|sp| matches!(&sp.body, SpanBody::Upright(u) if u.mode == UprightMode::Combine)),
                            "missing Combine span for 12".into(),
                        );
                    }
                    let ink = region_ink(&rgba, ext, [150, 10, 340, 110], is_dark_ink);
                    check(ink > 100, format!("vertical text ink too small ({ink})"));
                }
                "b06_moved" => {
                    check(texts.len() == 2, format!("moved 12 must stay separate, got {} texts", texts.len()));
                    let mut saw_main = false;
                    let mut saw_12 = false;
                    for ti in &texts {
                        if let TextState::Editable { story, .. } = ti.state() {
                            if story.text.contains("第話") && !story.text.contains("12") {
                                saw_main = true;
                            } else if story.text.as_ref() == "12" {
                                saw_12 = true;
                                check(
                                    (ti.placement.0[5] - 200.0).abs() < 2.0,
                                    format!("moved 12 lost y=200: {:?}", ti.placement.0),
                                );
                            }
                        }
                    }
                    check(saw_main && saw_12, format!("saw_main={saw_main} saw_12={saw_12}"));
                    let moved_ink = region_ink(&rgba, ext, [150, 175, 195, 212], is_dark_ink);
                    check(moved_ink > 20, format!("moved 12 ink missing at y=200 ({moved_ink})"));
                }
                "b07_only" => {
                    check(texts.len() == 1, format!("expected lone emoji text, got {}", texts.len()));
                    check(count_paths(d) == 0, format!("fallback path must be replaced, got {}", count_paths(d)));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "😀", format!("expected lone emoji, got {:?}", story.text));
                        check((ti.placement.0[4] - 20.0).abs() < 2.0, format!("emoji x shifted: {:?}", ti.placement.0));
                    }
                    let emoji_ink = region_ink(&rgba, ext, [16, 12, 56, 56], |px| px[3] > 32);
                    check(emoji_ink > 40, format!("lone emoji ink missing ({emoji_ink})"));
                }
                "b08_direction" => {
                    check(texts.len() == 1, format!("expected 1 text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        let res = result.as_ref().expect("composed result");
                        let mut vis: Vec<(f64, &str)> = res
                            .clusters
                            .iter()
                            .filter_map(|cl| {
                                let s = cl.source.base.start as usize;
                                let e = cl.source.base.end().unwrap_or(cl.source.base.start) as usize;
                                let slice = story.text.get(s..e)?;
                                let visible = slice.trim_matches(|ch: char| {
                                    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
                                });
                                (!visible.is_empty()).then_some((cl.origin[0], visible))
                            })
                            .collect();
                        vis.sort_by(|a, b| a.0.total_cmp(&b.0));
                        let visual_str: String = vis.into_iter().map(|(_, s)| s).collect();
                        check(visual_str == "XCBAY", format!("expected visual XCBAY, got '{visual_str}'"));
                    }
                    let ink = region_ink(&rgba, ext, [8, 20, 90, 48], is_dark_ink);
                    check(ink > 40, format!("bidi-override ink missing ({ink})"));
                }
                "b09_empty" => {
                    check(texts.len() == 1, format!("expected 1 text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "redo", format!("expected 'redo', got {:?}", story.text));
                        check(
                            result.as_ref().is_some_and(|r| r.fragments.len() == 1),
                            format!("expected 1 line fragment, got {:?}", result.as_ref().map(|r| r.fragments.len())),
                        );
                    }
                    let ink = region_ink(&rgba, ext, [8, 20, 70, 48], is_dark_ink);
                    check(ink > 30, format!("redo ink missing ({ink})"));
                }
                "b10a_lines_dy" => {
                    check(texts.len() == 1, format!("expected 1 multiline text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "one\ntwo", format!("expected 'one\\ntwo', got {:?}", story.text));
                        let res = result.as_ref().expect("composed");
                        check(res.mode() == ResultMode::Native && res.fragments.len() == 2, format!("mode={:?} frags={}", res.mode(), res.fragments.len()));
                        if res.fragments.len() == 2 {
                            let y0 = ti.placement.map(res.fragments[0].origin)[1];
                            let y1 = ti.placement.map(res.fragments[1].origin)[1];
                            check((y0 - 30.0).abs() < 1.0 && (y1 - 60.0).abs() < 1.0, format!("bad line ys: {y0}, {y1}"));
                        }
                    }
                    let l0 = region_ink(&rgba, ext, [8, 12, 60, 38], is_dark_ink);
                    let l1 = region_ink(&rgba, ext, [8, 42, 60, 68], is_dark_ink);
                    check(l0 > 20 && l1 > 20, format!("line ink missing: l0={l0}, l1={l1}"));
                }
                "b10b_lines_shifted_x" => {
                    check(texts.len() == 2, format!("shifted x sodipodi line must be its own text, got {}", texts.len()));
                    let mut saw_one = false;
                    let mut saw_two = false;
                    for ti in &texts {
                        if let TextState::Editable { story, result, .. } = ti.state() {
                            check(!story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pen(_))), format!("must not emit PenSpan: {:?}", story.spans));
                            check(result.as_ref().is_some_and(|r| r.mode() == ResultMode::Native), "must be Native".into());
                            if story.text.as_ref() == "one" {
                                saw_one = (ti.placement.0[4] - 10.0).abs() < 0.5 && (ti.placement.0[5] - 30.0).abs() < 0.5;
                            } else if story.text.as_ref() == "two" {
                                saw_two = (ti.placement.0[4] - 110.0).abs() < 0.5 && (ti.placement.0[5] - 60.0).abs() < 0.5;
                            }
                        }
                    }
                    check(saw_one && saw_two, format!("saw_one={saw_one} saw_two={saw_two}"));
                    let i1 = region_ink(&rgba, ext, [8, 12, 60, 38], is_dark_ink);
                    let i2 = region_ink(&rgba, ext, [108, 42, 160, 68], is_dark_ink);
                    check(i1 > 20 && i2 > 20, format!("ink missing: i1={i1}, i2={i2}"));
                }
                "b11_kern" => {
                    check(texts.len() == 1, format!("expected 1 text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, result, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "AV", format!("got {:?}", story.text));
                        check(!story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Pair(_) | SpanBody::Pen(_))), format!("unexpected Pair/Pen span: {:?}", story.spans));
                        check(result.as_ref().is_some_and(|r| r.mode() == ResultMode::Native), "expected Native".into());
                        let ca = &story.chars[story.runs[0].1 as usize];
                        let cb = &story.chars[story.runs.last().unwrap().1 as usize];
                        check(ca.tracking == Some(Length::px(4.0)), format!("A tracking must be 4px, got {:?}", ca.tracking));
                        check(cb.tracking.is_none(), format!("V tracking must be None, got {:?}", cb.tracking));
                    }
                    let ink = region_ink(&rgba, ext, [8, 16, 60, 46], is_dark_ink);
                    check(ink > 40, format!("AV ink missing ({ink})"));
                }
                "b12_weight" => {
                    check(texts.len() == 1, format!("expected 1 text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == "AB", format!("got {:?}", story.text));
                        let weights: Vec<Option<f64>> = story
                            .runs
                            .iter()
                            .map(|&(_, ci)| story.fonts[story.chars[ci as usize].face as usize].weight)
                            .collect();
                        check(
                            !weights.is_empty() && weights.iter().all(|w| w.is_some_and(|v| (v - 700.0).abs() < 1.0)),
                            format!("bolder must compute once to 700 for both A and B, got {weights:?}"),
                        );
                    }
                    let ink = region_ink(&rgba, ext, [8, 20, 48, 46], is_dark_ink);
                    check(ink > 30, format!("AB ink missing ({ink})"));
                }
                "b13_size" => {
                    check(ext == [640, 360], format!("expected 640x360 canvas from CSS, got {ext:?}"));
                    check(count_paths(d) == 2, format!("expected rect + circle paths, got {}", count_paths(d)));
                    check(d.artwork.objects.iter().count() == 1, format!("expected CSS-sized image, got {}", d.artwork.objects.iter().count()));
                    let rect_ink = region_ink(&rgba, ext, [10, 10, 310, 150], is_dark_ink);
                    let circle_ink = region_ink(&rgba, ext, [480, 160, 520, 200], is_dark_ink);
                    let img_ink = region_ink(&rgba, ext, [22, 202, 98, 258], is_green_ink);
                    check(rect_ink > 10_000, format!("CSS rect ink missing ({rect_ink})"));
                    check(circle_ink > 300, format!("circle ink missing ({circle_ink})"));
                    check(img_ink > 1_000, format!("CSS-sized image ink missing ({img_ink})"));
                }
                "b14a_blur" => {
                    check(d.artwork.objects.iter().count() == 1, format!("filtered image disappeared: {} objects", d.artwork.objects.iter().count()));
                    let core_ink = region_ink(&rgba, ext, [24, 104, 56, 136], is_green_ink);
                    let halo_ink = region_ink(&rgba, ext, [16, 104, 20, 136], |px| {
                        px[3] > 32 && px[1] > px[0].saturating_add(5)
                    });
                    check(core_ink > 800, format!("blurred image core ink missing ({core_ink})"));
                    check(halo_ink > 15, format!("blur halo missing outside x=20 ({halo_ink})"));
                }
                "b14b_clip" => {
                    check(d.artwork.objects.iter().count() == 1, format!("clipped image missing: {} objects", d.artwork.objects.iter().count()));
                    let left_ink = region_ink(&rgba, ext, [21, 102, 39, 138], is_green_ink);
                    let right_ink = region_ink(&rgba, ext, [42, 102, 59, 138], is_green_ink);
                    check(left_ink > 500, format!("clipped image left half ink missing ({left_ink})"));
                    check(right_ink == 0, format!("clipped image leaked right half ink ({right_ink})"));
                }
                "b15a_lang_fr" | "b15b_lang_en_fallback" | "b15c_lang_last_default" => {
                    let expected = match name {
                        "b15a_lang_fr" => "OUI",
                        "b15b_lang_en_fallback" => "ENG",
                        _ => "LAST",
                    };
                    check(texts.len() == 1, format!("expected 1 switch text, got {}", texts.len()));
                    if let Some(ti) = texts.first()
                        && let TextState::Editable { story, .. } = ti.state()
                    {
                        check(story.text.as_ref() == expected, format!("expected '{expected}', got {:?}", story.text));
                        check((ti.placement.0[4] - 10.0).abs() < 0.5 && (ti.placement.0[5] - 40.0).abs() < 0.5, format!("bad placement: {:?}", ti.placement.0));
                    }
                    let ink = region_ink(&rgba, ext, [8, 20, 80, 48], is_dark_ink);
                    check(ink > 30, format!("switch text ink missing ({ink})"));
                }
                _ => {}
            }

            if !name.starts_with("b") {
                let ink_pixels = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|px| px[3] > 0 && (px[0] < 245 || px[1] < 245 || px[2] < 245))
                    .count();
                check(
                    ink_pixels > 80,
                    format!("rendered document has too few ink pixels ({ink_pixels})"),
                );
            }
            if stage == "imported"
                && let Some(dir) = &dump_dir
            {
                std::fs::write(dir.join(format!("{name}.svg")), &svg_src).unwrap();
                std::fs::write(dir.join(format!("{name}.capy.png")), &png).unwrap();
            }
        };

        verify_doc("imported", &doc, true);
        verify_doc("reopened", &reopened, false);
    }
    assert!(
        failures.is_empty(),
        "SVG proof checks failed ({}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
