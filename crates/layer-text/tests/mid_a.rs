use harfrust::font::{Blob, TableFunction};
use layer_core::authored::text::{
    ActualFace, CharStyle, DigitStyle, FamilyClass, FontDescriptor, FontSlant, Frame, FrameFit,
    FitMode, Hyphens, Kerning, KoreanBreaks, MatchReason, OpticalSize, OutlineSegment, ParagraphStyle, Span,
    SpanBody, Story, Tag4, TextCase, TextDirection, TextOutline, TextRange, TreatmentReplacement,
    TreatmentSpan, WritingMode,
};
use layer_text::{
    analyze::{BreakKind, analyze_story},
    api::{
        AssetTicket, AxisRange, Candidate, Candidates, ChoiceReason, ComposeError, FaceKey,
        FontDataSource, FontOrigin, FontSource, GlyphPresentation, Load, PreviousClusterFace,
        PreviousComposition, Query, SubstitutionConsent, UnsupportedFeature, Work, check_supported,
    },
    display::{ResolvedOrientation, SymbolMode, build_display_chars},
    fonts::{
        FontSession, PreflightOutcome, has_indistinguishable_unverified_tie, instantiate_font,
        rank_candidates, sha256_bytes,
    },
    outlines::{OutlineCache, extract_outline},
    shape::{ShapeOutcome, UnitKind, shape_paragraph},
};
use parley_engine::{Analysis, Analyzer};
use read_fonts::FontRef;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

fn strokes(outline: &TextOutline, across: usize, at: f64) -> Vec<f64> {
    let mut crossings = Vec::new();
    for contour in outline.contours.iter() {
        let mut points = vec![contour.start.map(f64::from)];
        for segment in contour.segments.iter() {
            let from = points[points.len() - 1];
            match *segment {
                OutlineSegment::Line(to) => points.push(to.map(f64::from)),
                OutlineSegment::Cubic(a, b, to) => {
                    let [a, b, to] = [a, b, to].map(|point| point.map(f64::from));
                    points.extend((1..=32).map(|step| {
                        let t = f64::from(step) / 32.0;
                        let parts = [(1.0 - t).powi(3), 3.0 * t * (1.0 - t).powi(2), 3.0 * t * t * (1.0 - t), t.powi(3)];
                        [0, 1].map(|axis| parts[0] * from[axis] + parts[1] * a[axis] + parts[2] * b[axis] + parts[3] * to[axis])
                    }));
                }
            }
        }
        points.push(points[0]);
        for side in points.windows(2) {
            let [from, to] = [side[0], side[1]].map(|point| [point[across], point[1 - across]]);
            if (from[1] <= at) != (to[1] <= at) {
                let place = from[0] + (at - from[1]) / (to[1] - from[1]) * (to[0] - from[0]);
                crossings.push((place, if to[1] > from[1] { 1 } else { -1 }));
            }
        }
    }
    crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut around, mut start, mut strokes) = (0, 0.0, Vec::new());
    for (place, turn) in crossings {
        if around == 0 {
            start = place;
        }
        around += turn;
        if around == 0 {
            strokes.push(place - start);
        }
    }
    strokes
}

fn turns(outline: &TextOutline) -> Vec<bool> {
    outline
        .contours
        .iter()
        .map(|contour| {
            let mut points = vec![contour.start];
            points.extend(contour.segments.iter().map(|segment| match *segment {
                OutlineSegment::Line(to) | OutlineSegment::Cubic(_, _, to) => to,
            }));
            let sides = points.iter().zip(points.iter().cycle().skip(1));
            sides.map(|(a, b)| f64::from(a[0]) * f64::from(b[1]) - f64::from(a[1]) * f64::from(b[0])).sum::<f64>() > 0.0
        })
        .collect()
}

fn plain_and_bold(rel: &str, letter: char) -> [Arc<TextOutline>; 2] {
    let font = harfrust::Font::new(harfrust::font::Source::Blob(Blob::Shared(Arc::new(load_kit_bytes(rel)))), 0).unwrap();
    let gid = font.charmap().map_unicode(letter).unwrap();
    [false, true].map(|bold| OutlineCache::new().get_or_extract(1, 0, &font, bold, gid).unwrap())
}

#[test]
fn made_up_bold_thickens_every_stroke() {
    let latin = |letter| plain_and_bold("adwaita-sans/AdwaitaSans-Regular.ttf", letter);
    let all_grown = |[plain, bold]: &[Arc<TextOutline>; 2], across, at, count| {
        let [plain, bold] = [plain, bold].map(|outline| strokes(outline, across, at));
        assert_eq!([plain.len(), bold.len()], [count; 2]);
        assert!(plain.iter().zip(&bold).all(|(plain, bold)| (bold - plain - 0.028).abs() < 0.0015), "{plain:?} {bold:?}");
    };
    all_grown(&latin('l'), 0, -0.3, 1);
    all_grown(&latin('H'), 0, -0.2, 2);
    let middle = |[plain, _]: &[Arc<TextOutline>; 2]| {
        let [left, _, right, _] = layer_text::outlines::outline_bounds(plain).unwrap();
        (left + right) / 2.0
    };
    let e = latin('e');
    all_grown(&e, 1, middle(&e), 3);
    all_grown(&latin('o'), 0, -0.27, 2);
}

#[test]
fn made_up_bold_keeps_the_direction_of_every_contour() {
    for (font, letters) in [("adwaita-sans/AdwaitaSans-Regular.ttf", "aeog#%&®"), ("noto-sans-cjk/NotoSansCJK-VF-Subset.otf", "量書畫鬱龍警")] {
        for letter in letters.chars() {
            let [plain, bold] = plain_and_bold(font, letter);
            assert_eq!(turns(&plain), turns(&bold), "{letter}");
        }
    }
}

fn kit_font_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../layer-ui-kit/fonts")
        .join(rel)
}

fn load_kit_bytes(rel: &str) -> Arc<[u8]> {
    let bytes = std::fs::read(kit_font_path(rel)).expect("kit font readable");
    Arc::from(bytes)
}

struct TestFontSource {
    candidates: Vec<Candidate>,
    loads: HashMap<FaceKey, Load>,
    pending_index: Option<AssetTicket>,
}

impl TestFontSource {
    fn new() -> Self {
        Self {
            candidates: Vec::new(),
            loads: HashMap::new(),
            pending_index: None,
        }
    }

    fn add_blob(
        &mut self,
        key: u64,
        family: &str,
        catalog: Option<&str>,
        bytes: Arc<[u8]>,
        face_index: u32,
        origin: FontOrigin,
    ) -> [u8; 32] {
        let digest = sha256_bytes(&bytes);
        let desc = FontDescriptor {
            families: vec![Arc::from(family)].into(),
            face: Some(u64::from(face_index)),
            digest: Some(digest),
            catalog: catalog.map(Arc::from),
            ..FontDescriptor::default()
        };
        let fk = FaceKey(key);
        self.candidates.push(Candidate {
            key: fk,
            descriptor: desc,
            axes: Vec::new(),
            scripts: Vec::new(),
            languages: Vec::new(),
            origin,
            catalog_order: key as u32,
            family_class: FamilyClass::Sans,
            is_color: false,
            is_icon_font: false,
            is_menu_font: catalog == Some("noto-sans-cjk"),
            fetchable: false,
        });
        self.loads.insert(
            fk,
            Load::Ready(FontDataSource::WholeFile {
                bytes,
                face_index,
                digest: Some(digest),
                digest_checked: true,
            }),
        );
        digest
    }

    fn add_table_callback(&mut self, key: u64, family: &str, bytes: Arc<[u8]>) {
        let fk = FaceKey(key);
        let bytes_for_cb = Arc::clone(&bytes);
        let tables = TableFunction::new(Arc::new(move |tag| {
            let font_ref = FontRef::new(&bytes_for_cb).ok()?;
            let data = font_ref.table_data(tag)?;
            Some(Blob::from(data.as_bytes().to_vec()))
        }));
        let desc = FontDescriptor {
            families: vec![Arc::from(family)].into(),
            ..FontDescriptor::default()
        };
        self.candidates.push(Candidate {
            key: fk,
            descriptor: desc,
            axes: Vec::new(),
            scripts: Vec::new(),
            languages: Vec::new(),
            origin: FontOrigin::Device,
            catalog_order: key as u32,
            family_class: FamilyClass::Sans,
            is_color: false,
            is_icon_font: false,
            is_menu_font: false,
            fetchable: false,
        });
        self.loads.insert(
            fk,
            Load::Ready(FontDataSource::TableCallback {
                tables,
                face_index: 0,
            }),
        );
    }
}

impl FontSource for TestFontSource {
    fn candidates(&self, _query: &Query) -> Candidates {
        Candidates {
            inventory_version: 1,
            pending_index: self.pending_index,
            entries: self.candidates.clone(),
        }
    }

    fn load(&self, key: FaceKey) -> Load {
        self.loads.get(&key).cloned().unwrap_or(Load::Unavailable)
    }
}

fn plain_story(text: &str, family: &str, lang: &str) -> Story {
    let para_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let runs = if text.is_empty() {
        Vec::new()
    } else {
        vec![(text.len() as u64, 0)]
    };
    Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from(family)])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from(lang)),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: runs.into(),
        para_rows: vec![(0, 0); para_count].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    }
}

#[test]
fn analyze_paragraphs_korean_tab_u2028_and_isolate() {
    let mut analyzer = Analyzer::new();
    let mut analysis = Analysis::new();

    let mut ko_words = plain_story("오늘 만나자", "Noto Sans CJK", "ko");
    ko_words.paragraphs[0].korean_breaks = Some(KoreanBreaks::Words);
    let analyzed_w = analyze_story(&ko_words, &mut analyzer, &mut analysis).unwrap();
    let p_w = &analyzed_w.paragraphs[0];
    let allowed_w: Vec<usize> = p_w
        .scalars
        .iter()
        .enumerate()
        .filter(|&(i, _)| p_w.breaks[i] == BreakKind::Allowed)
        .map(|(_, s)| s.local_start)
        .collect();
    assert_eq!(allowed_w, vec![7]);

    let mut ko_syl = plain_story("오늘 만나자", "Noto Sans CJK", "ko");
    ko_syl.paragraphs[0].korean_breaks = Some(KoreanBreaks::Syllables);
    let analyzed_s = analyze_story(&ko_syl, &mut analyzer, &mut analysis).unwrap();
    let p_s = &analyzed_s.paragraphs[0];
    let allowed_s: Vec<usize> = p_s
        .scalars
        .iter()
        .enumerate()
        .filter(|&(i, _)| p_s.breaks[i] == BreakKind::Allowed)
        .map(|(_, s)| s.local_start)
        .collect();
    assert_eq!(allowed_s, vec![3, 7, 10, 13]);

    let mut decomposed = plain_story("한글", "Noto Sans CJK", "ko");
    decomposed.paragraphs[0].korean_breaks = Some(KoreanBreaks::Syllables);
    let analyzed_d = analyze_story(&decomposed, &mut analyzer, &mut analysis).unwrap();
    let p_d = &analyzed_d.paragraphs[0];
    let allowed_d: Vec<usize> = p_d
        .scalars
        .iter()
        .enumerate()
        .filter(|&(i, _)| p_d.breaks[i] == BreakKind::Allowed)
        .map(|(_, s)| s.local_start)
        .collect();
    assert_eq!(allowed_d, vec![9]);

    let tab_story = plain_story("אב\t12", "Adwaita Sans", "he");
    let analyzed_t = analyze_story(&tab_story, &mut analyzer, &mut analysis).unwrap();
    let p_t = &analyzed_t.paragraphs[0];
    let idx_1 = p_t.scalars.iter().position(|s| s.ch == '1').unwrap();
    assert_eq!(p_t.breaks[idx_1], BreakKind::Allowed);

    let hard_story = plain_story("a\u{2028}b\n", "Adwaita Sans", "en");
    let analyzed_h = analyze_story(&hard_story, &mut analyzer, &mut analysis).unwrap();
    assert_eq!(analyzed_h.paragraphs.len(), 2);
    assert!(analyzed_h.paragraphs[1].scalars.is_empty());
    let p0 = &analyzed_h.paragraphs[0];
    let idx_b = p0.scalars.iter().position(|s| s.ch == 'b').unwrap();
    assert_eq!(p0.breaks[idx_b], BreakKind::Hard);

    let iso_story = plain_story("\u{2067}אב\u{2069} hello", "Adwaita Sans", "en");
    let analyzed_i = analyze_story(&iso_story, &mut analyzer, &mut analysis).unwrap();
    assert_eq!(analyzed_i.paragraphs[0].paragraph_level, 0);

    let cn_stop = plain_story("。", "Noto Sans CJK", "zh-hans-cn");
    let analyzed_cn = analyze_story(&cn_stop, &mut analyzer, &mut analysis).unwrap();
    assert_eq!(analyzed_cn.paragraphs[0].scalars[0].script_tag, Tag4(*b"Hani"));
}

#[test]
fn unsupported_features_return_explicit_reasons() {
    let s = plain_story("Hello", "Adwaita Sans", "en");
    let mut f_fit = Frame::box_frame(100.0, 50.0);
    f_fit.fit = Some(FrameFit {
        mode: FitMode::Shrink,
        min_ratio: 0.5,
        max_ratio: 1.0,
    });
    assert_eq!(check_supported(&s, &f_fit), Ok(()));
    let mut f_bad_grow = Frame::box_frame(100.0, 50.0);
    f_bad_grow.fit = Some(FrameFit {
        mode: FitMode::Grow,
        min_ratio: 1.0,
        max_ratio: 2.0,
    });
    assert!(matches!(check_supported(&s, &f_bad_grow), Err(ComposeError::InvalidFrame(_))));
    let mut s_opt = s.clone();
    s_opt.chars[0].kerning = Some(Kerning::Optical);
    assert_eq!(check_supported(&s_opt, &Frame::point()), Ok(()));
    let mut s_hyp = s.clone();
    s_hyp.paragraphs[0].hyphens = Some(Hyphens::On);
    assert_eq!(check_supported(&s_hyp, &Frame::point()), Ok(()));
    let s_mong = plain_story("ᠮᠣᠩᠭᠣᠯ", "Mongolian", "mn-mong");
    assert_eq!(
        check_supported(&s_mong, &Frame::point()),
        Err(ComposeError::Unsupported(UnsupportedFeature::MongolianScript))
    );
}

#[test]
fn font_ranking_pending_table_callback_and_verification() {
    let adwaita = load_kit_bytes("adwaita-sans/AdwaitaSans-Regular.ttf");
    let italic = load_kit_bytes("adwaita-sans/AdwaitaSans-Italic.ttf");

    let mut src = TestFontSource::new();
    let d_reg = src.add_blob(1, "Adwaita Sans", Some("adwaita-sans"), Arc::clone(&adwaita), 0, FontOrigin::Library);
    src.add_blob(2, "Adwaita Sans", Some("adwaita-sans"), Arc::clone(&italic), 0, FontOrigin::Library);
    src.candidates[1].descriptor.slant = Some(FontSlant::Italic);
    src.add_table_callback(3, "Adwaita Table", Arc::clone(&adwaita));

    let pending_key = FaceKey(99);
    src.candidates.push(Candidate {
        key: pending_key,
        descriptor: FontDescriptor {
            families: vec![Arc::from("Delayed Emoji")].into(),
            catalog: Some(Arc::from("noto-color-emoji")),
            ..FontDescriptor::default()
        },
        axes: Vec::new(),
        scripts: Vec::new(),
        languages: Vec::new(),
        origin: FontOrigin::Library,
        catalog_order: 99,
        family_class: FamilyClass::Emoji,
        is_color: true,
        is_icon_font: false,
        is_menu_font: false,
        fetchable: true,
    });
    src.loads.insert(pending_key, Load::Pending(AssetTicket(77)));

    let q_exact = Query {
        descriptor: FontDescriptor {
            families: vec![Arc::from("Adwaita Sans")].into(),
            digest: Some(d_reg),
            face: Some(0),
            ..FontDescriptor::default()
        },
        axes: Vec::new(),
        language: "en".to_string(),
        script: Tag4(*b"Latn"),
        sequence: "K".to_string(),
        presentation: GlyphPresentation::Text,
        allow_fallback: false,
        require_verified: true,
    };
    let ranked = rank_candidates(&q_exact, &src.candidates);
    assert_eq!(ranked[0].key, FaceKey(1));
    assert_eq!(ranked[0].reason, MatchReason::Exact);

    let q_bad_face = Query {
        descriptor: FontDescriptor {
            families: vec![Arc::from("Adwaita Sans")].into(),
            digest: Some(d_reg),
            face: Some(2),
            ..FontDescriptor::default()
        },
        ..q_exact.clone()
    };
    assert!(rank_candidates(&q_bad_face, &src.candidates).is_empty());

    let mut dup_cands = vec![
        Candidate {
            key: FaceKey(10),
            descriptor: FontDescriptor::new(vec![Arc::from("SameName")]),
            axes: Vec::new(),
            scripts: Vec::new(),
            languages: Vec::new(),
            origin: FontOrigin::Device,
            catalog_order: 1,
            family_class: FamilyClass::Sans,
            is_color: false,
            is_icon_font: false,
            is_menu_font: false,
            fetchable: false,
        },
        Candidate {
            key: FaceKey(11),
            descriptor: FontDescriptor::new(vec![Arc::from("SameName")]),
            axes: Vec::new(),
            scripts: Vec::new(),
            languages: Vec::new(),
            origin: FontOrigin::Device,
            catalog_order: 2,
            family_class: FamilyClass::Sans,
            is_color: false,
            is_icon_font: false,
            is_menu_font: false,
            fetchable: false,
        },
    ];
    let q_dup = Query {
        descriptor: FontDescriptor::new(vec![Arc::from("SameName")]),
        axes: Vec::new(),
        language: "en".to_string(),
        script: Tag4(*b"Latn"),
        sequence: "A".to_string(),
        presentation: GlyphPresentation::Text,
        allow_fallback: false,
        require_verified: false,
    };
    let ranked_dup = rank_candidates(&q_dup, &dup_cands);
    assert!(has_indistinguishable_unverified_tie(&ranked_dup));
    dup_cands[0].axes.push(AxisRange {
        tag: Tag4(*b"wght"),
        min: 100.0,
        default: 400.0,
        max: 900.0,
    });
    let q_dup_ax = Query {
        axes: vec![(Tag4(*b"wght"), 700.0)],
        ..q_dup
    };
    assert!(!has_indistinguishable_unverified_tie(&rank_candidates(&q_dup_ax, &dup_cands)));

    let mut session = FontSession::new();
    let pending_story = plain_story("hi", "Delayed Emoji", "en");
    let preflight = session
        .preflight_story(&pending_story, &src, SubstitutionConsent::AllowFallback)
        .unwrap();
    assert_eq!(preflight, PreflightOutcome::Pending(vec![AssetTicket(77)]));

    let mut bad_rep_story = plain_story("A", "Adwaita Sans", "en");
    bad_rep_story.fonts[0].digest = Some(d_reg);
    bad_rep_story.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, 1),
        body: SpanBody::Treatment(Box::new(TreatmentSpan {
            replacement: Some(TreatmentReplacement::Glyph {
                face: 0,
                gid: 999_999,
            }),
            ..TreatmentSpan::default()
        })),
    }]
    .into();
    bad_rep_story.next_mark = Some(2);
    let rep_pre = session
        .preflight_story(&bad_rep_story, &src, SubstitutionConsent::AllowFallback)
        .unwrap();
    assert_eq!(
        rep_pre,
        PreflightOutcome::NeedChoice(vec![ChoiceReason::MissingGlyphReplacement {
            mark: 1,
            gid: 999_999
        }])
    );

    let mut analyzer = Analyzer::new();
    let mut analysis = Analysis::new();
    let blob_story = plain_story("KRAKOOM!", "Adwaita Sans", "en");
    let table_story = plain_story("KRAKOOM!", "Adwaita Table", "en");
    let pa = analyze_story(&blob_story, &mut analyzer, &mut analysis).unwrap();
    let pb = analyze_story(&table_story, &mut analyzer, &mut analysis).unwrap();

    let mut work = Work::default();
    let ShapeOutcome::Ready(shaped_blob) = shape_paragraph(
        &blob_story,
        &pa.paragraphs[0],
        1.0,
        &src,
        &mut session,
        None,
        SubstitutionConsent::AllowFallback,
        &mut work,
    )
    .unwrap() else {
        panic!("expected blob shape ready");
    };
    let ShapeOutcome::Ready(shaped_table) = shape_paragraph(
        &table_story,
        &pb.paragraphs[0],
        1.0,
        &src,
        &mut session,
        None,
        SubstitutionConsent::AllowFallback,
        &mut work,
    )
    .unwrap() else {
        panic!("expected table shape ready");
    };

    assert_eq!(shaped_blob.units.len(), shaped_table.units.len());
    for (u1, u2) in shaped_blob.units.iter().zip(&shaped_table.units) {
        assert_eq!(u1.glyphs, u2.glyphs);
    }
    let table_face = shaped_table.units[0].face.as_ref().unwrap();
    assert!(table_face.loaded.is_table_only);
    assert_eq!(table_face.loaded.digest, None);

    let mut cache = OutlineCache::new();
    let mut scratch = Vec::new();
    let blob_face = shaped_blob.units[0].face.as_ref().unwrap();
    let k0_gid = harfrust::GlyphId::new(shaped_blob.units[0].glyphs[0].gid);
    let k3_gid = harfrust::GlyphId::new(shaped_blob.units[3].glyphs[0].gid);
    assert_eq!(k0_gid, k3_gid);
    let o_blob = cache
        .get_or_extract(blob_face.loaded.key.0, 0, &blob_face.instance, false, k0_gid)
        .unwrap();
    let o_blob_again = cache
        .get_or_extract(blob_face.loaded.key.0, 0, &blob_face.instance, false, k3_gid)
        .unwrap();
    assert!(Arc::ptr_eq(&o_blob, &o_blob_again));
    let o_table = extract_outline(&table_face.instance, k0_gid, &mut scratch).unwrap();
    assert_eq!(*o_blob, o_table);
}

#[test]
fn display_case_digits_variable_axes_and_fallback() {
    let adwaita = load_kit_bytes("adwaita-sans/AdwaitaSans-Regular.ttf");
    let thai_vf = load_kit_bytes("noto-sans-thai/NotoSansThai-VF.ttf");
    let cjk_vf = load_kit_bytes("noto-sans-cjk/NotoSansCJK-VF-Subset.otf");

    let mut src = TestFontSource::new();
    let d_adw = src.add_blob(1, "Adwaita Sans", Some("adwaita-sans"), adwaita, 0, FontOrigin::Library);
    src.add_blob(2, "Noto Sans Thai", Some("noto-sans-thai"), thai_vf, 0, FontOrigin::Library);
    src.add_blob(3, "Noto Sans CJK", Some("noto-sans-cjk"), cjk_vf, 0, FontOrigin::Library);

    let mut analyzer = Analyzer::new();
    let mut analysis = Analysis::new();

    let mut sharp = plain_story("Straße", "Adwaita Sans", "de");
    sharp.chars[0].case = Some(TextCase::Uppercase);
    let p_sharp = analyze_story(&sharp, &mut analyzer, &mut analysis).unwrap();
    let d_sharp = build_display_chars(&sharp, &p_sharp.paragraphs[0], 1.0, &|_| false, &|_| SymbolMode::None);
    let mapped: String = d_sharp.iter().map(|d| d.ch).collect();
    assert_eq!(mapped, "STRASSE");
    assert_eq!(d_sharp[4].story_start, 4);
    assert_eq!(d_sharp[4].story_end, 6);
    assert_eq!(d_sharp[5].story_start, 4);
    assert_eq!(d_sharp[5].story_end, 6);

    let mut tr_up = plain_story("istanbul", "Adwaita Sans", "tr");
    tr_up.chars[0].case = Some(TextCase::Uppercase);
    let p_tr = analyze_story(&tr_up, &mut analyzer, &mut analysis).unwrap();
    let d_tr: String = build_display_chars(&tr_up, &p_tr.paragraphs[0], 1.0, &|_| false, &|_| SymbolMode::None)
        .iter()
        .map(|d| d.ch)
        .collect();
    assert_eq!(d_tr, "İSTANBUL");

    let mut gr_low = plain_story("ΟΣΟΣ", "Adwaita Sans", "el");
    gr_low.chars[0].case = Some(TextCase::Lowercase);
    let p_gr = analyze_story(&gr_low, &mut analyzer, &mut analysis).unwrap();
    let d_gr: String = build_display_chars(&gr_low, &p_gr.paragraphs[0], 1.0, &|_| false, &|_| SymbolMode::None)
        .iter()
        .map(|d| d.ch)
        .collect();
    assert_eq!(d_gr, "οσος");

    let mut persian = plain_story("123", "Adwaita Sans", "fa");
    persian.chars[0].digits = Some(DigitStyle::Persian);
    let p_fa = analyze_story(&persian, &mut analyzer, &mut analysis).unwrap();
    let d_fa: String = build_display_chars(&persian, &p_fa.paragraphs[0], 1.0, &|_| false, &|_| SymbolMode::None)
        .iter()
        .map(|d| d.ch)
        .collect();
    assert_eq!(d_fa, "۱۲۳");

    let mut vert_s = plain_story("山A", "Noto Sans CJK", "ja");
    vert_s.writing = Some(WritingMode::VerticalRl);
    let p_v = analyze_story(&vert_s, &mut analyzer, &mut analysis).unwrap();
    let d_v = build_display_chars(&vert_s, &p_v.paragraphs[0], 1.0, &|_| false, &|_| SymbolMode::None);
    assert_eq!(d_v[0].orientation, ResolvedOrientation::VerticalUpright);
    assert_eq!(d_v[1].orientation, ResolvedOrientation::VerticalSideways);

    let mut session = FontSession::new();
    let mut work = Work::default();

    let mut vf_story = plain_story("สวัสดี", "Noto Sans Thai", "th");
    vf_story.chars[0].axes = Some(vec![(Tag4(*b"wght"), 700.0)].into());
    vf_story.chars[0].optical_size = Some(OpticalSize::Auto);
    let p_vf = analyze_story(&vf_story, &mut analyzer, &mut analysis).unwrap();
    let ShapeOutcome::Ready(shaped_vf) = shape_paragraph(
        &vf_story,
        &p_vf.paragraphs[0],
        1.0,
        &src,
        &mut session,
        None,
        SubstitutionConsent::AllowFallback,
        &mut work,
    )
    .unwrap() else {
        panic!("expected thai vf shape ready");
    };
    let vf_face = shaped_vf.units[0].face.as_ref().unwrap();
    assert!(vf_face.effective_axes.iter().any(|&(t, v)| t == Tag4(*b"wght") && (v - 700.0).abs() < 1e-3));

    let mixed_story = plain_story("Hello\tสวัสดี", "Adwaita Sans", "en");
    let p_mix = analyze_story(&mixed_story, &mut analyzer, &mut analysis).unwrap();
    let ShapeOutcome::Ready(shaped_mix) = shape_paragraph(
        &mixed_story,
        &p_mix.paragraphs[0],
        1.0,
        &src,
        &mut session,
        None,
        SubstitutionConsent::AllowFallback,
        &mut work,
    )
    .unwrap() else {
        panic!("expected mixed fallback ready");
    };
    assert!(shaped_mix.units.iter().any(|u| u.kind == UnitKind::Tab && (u.natural_inline_px() - 80.0).abs() < 1e-6));
    let thai_unit = shaped_mix
        .units
        .iter()
        .find(|u| u.story_start >= 6)
        .expect("thai fallback unit");
    assert_eq!(
        thai_unit.face.as_ref().unwrap().loaded.descriptor.catalog.as_deref(),
        Some("noto-sans-thai")
    );

    let mut fi_story = plain_story("fi", "Adwaita Sans", "en");
    fi_story.chars[0].features = Some(vec![(Tag4(*b"liga"), 0)].into());
    let p_fi = analyze_story(&fi_story, &mut analyzer, &mut analysis).unwrap();
    let ShapeOutcome::Ready(shaped_fi_off) = shape_paragraph(
        &fi_story,
        &p_fi.paragraphs[0],
        1.0,
        &src,
        &mut session,
        None,
        SubstitutionConsent::AllowFallback,
        &mut work,
    )
    .unwrap() else {
        panic!("expected fi off ready");
    };
    assert_eq!(shaped_fi_off.units.len(), 2);

    let prev_comp = PreviousComposition {
        consumed: TextRange::new(0, 5),
        cluster_faces: vec![PreviousClusterFace {
            source: layer_core::authored::text::ResultRef {
                base: TextRange::new(0, 5),
                aux: None,
            },
            face: Some(ActualFace {
                descriptor: FontDescriptor {
                    families: vec![Arc::from("Adwaita Sans")].into(),
                    digest: Some(d_adw),
                    face: Some(0),
                    ..FontDescriptor::default()
                },
                axes: Vec::new().into(),
                synthesis: 0,
                reason: MatchReason::Exact,
            }),
        }],
        preserved_ranges: vec![TextRange::new(0, 5)],
        preserved_reading_ranges: Vec::new(),
    };
    let mut prev_story = plain_story("Hello", "Nonexistent Font", "en");
    prev_story.paragraphs[0].direction = Some(TextDirection::Ltr);
    let p_prev = analyze_story(&prev_story, &mut analyzer, &mut analysis).unwrap();
    let ShapeOutcome::Ready(shaped_prev) = shape_paragraph(
        &prev_story,
        &p_prev.paragraphs[0],
        1.0,
        &src,
        &mut session,
        Some(&prev_comp),
        SubstitutionConsent::RequireVerified,
        &mut work,
    )
    .unwrap() else {
        panic!("expected preserved previous face to win");
    };
    assert_eq!(
        shaped_prev.units[0].face.as_ref().unwrap().loaded.digest,
        Some(d_adw)
    );

    let loaded_adw = session.cached_face(FaceKey(1)).unwrap();
    let inst_adw = instantiate_font(loaded_adw, &[], OpticalSize::Auto, 24.0, 0, MatchReason::Exact);
    assert_eq!(inst_adw.loaded.digest, Some(d_adw));
}
