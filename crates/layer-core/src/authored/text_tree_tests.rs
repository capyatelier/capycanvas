use crate::authored::{
    Affine64, Image, PortableId, Resource,
    text::*,
    text_edits::{StoryClip, canonical_frame, normalize_story_input},
    vector::{
        Anchor, AnchorRef, Arrange, COPY_SAFE, EncodedText, EraseMode, Eraser, Fill, FillRule, IGNORABLE, ItemId, OpaqueRecord, Paint,
        PaintEntry, PathGeometry, PathItem, Record, Slot, Stroke, Style, Subpath, TextUpdate, TreeTarget,
        UnknownProperty, VectorIndex, VectorObject, baked_body_frame,
    },
};
use crate::color::RgbColor;
use crate::package::{
    ImmutableBacking,
    codec::{OpenOutcome, PreparedPackage, open},
    text_frame::decode_frame_parsed,
    text_result::encode_result,
    text_story::decode_story_parsed,
    vector_records::{ValueClass, tag_word},
};
use crate::{Document, DocumentNames, Editor};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, atomic::AtomicBool};

fn font(name: &str) -> FontDescriptor {
    FontDescriptor { families: Box::from([Arc::from(name)]), ..FontDescriptor::default() }
}

fn plain_char(face: u64, size: Option<f64>) -> CharStyle {
    CharStyle { face, size, ..CharStyle::default() }
}

fn make_story(text: &str, spans: Vec<Span>, next_mark: Option<u64>) -> Story {
    let f = font("Sans");
    let c = plain_char(0, Some(20.0));
    let p = ParagraphStyle::default();
    let para_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let runs: Box<[(u64, u64)]> = if text.is_empty() { Box::default() } else { Box::from([(text.len() as u64, 0)]) };
    Story {
        text: Arc::from(text),
        fonts: Box::from([f]),
        chars: Box::from([c]),
        paragraphs: Box::from([p]),
        runs,
        para_rows: vec![(0, 0); para_count].into(),
        spans: spans.into(),
        writing: None,
        next_mark,
    }
}

fn roundtrip_story(story: &Story) -> Story {
    let bytes = story.canonical_encode().unwrap();
    let mut st = CheckState::default();
    let (decoded, _) = decode_story_parsed(&bytes, &mut st);
    assert!(!st.is_settled(), "decoded story settled: {:?}", st.primary);
    let decoded = decoded.expect("decoded story");
    assert_eq!(&decoded, story);
    decoded
}

fn rect_geo(x: f64, y: f64, w: f64, h: f64) -> PathGeometry {
    let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(Anchor::corner);
    PathGeometry::new(vec![Subpath::new(&pts, true)]).unwrap()
}

fn open_line(p0: [f64; 2], p1: [f64; 2]) -> PathGeometry {
    PathGeometry::new(vec![Subpath::new(&[Anchor::corner(p0), Anchor::corner(p1)], false)]).unwrap()
}

fn black_style() -> Arc<Style> {
    Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None }),
        PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 2.0)),
    ]))
}

fn make_path(id: u64, x: f64, y: f64, w: f64, h: f64) -> PathItem {
    PathItem::new(ItemId(id), Arc::new(rect_geo(x, y, w, h)), black_style())
}

fn make_result_bytes(fit: f64) -> Vec<u8> {
    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([OutlineSegment::Line([20.0, 0.0]), OutlineSegment::Line([20.0, 12.0]), OutlineSegment::Line([0.0, 12.0])]),
        }]),
    };
    let inst = ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() };
    let draw = ResultDraw::Shape {
        coverage: Box::from([CoverageRef::Instance(0)]),
        paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
    };
    let res = TextResult {
        consumed: TextRange::new(0, 1),
        faces: Box::default(),
        fragments: Box::default(),
        clusters: Box::default(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourceOutlines,
                composer: Arc::from(""),
                shaper: Arc::from(""),
                unicode: Arc::from(""),
                data_hash: None,
            },
            outlines: Box::from([outline]),
            instances: Box::from([inst]),
            ink: Box::from([draw]),
            silhouette: Box::from([CoverageRef::Instance(0)]),
        },
        fit,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    encode_result(&res)
}

fn make_frame_box(w: f64, h: f64, regions: Option<Vec<Region>>, fit: Option<FrameFit>) -> Vec<u8> {
    let mut f = match regions {
        Some(regs) => Frame::area(regs),
        None => Frame::box_frame(w, h),
    };
    f.fit = fit;
    f.canonical_encode().unwrap()
}

fn make_balloon_body(key: u64, frame: [f64; 4], kind: BalloonBodyKind) -> BalloonBody {
    BalloonBody { key, frame, rotation: 0.0, pin: [frame[0] + frame[2] * 0.5, frame[1] + frame[3] * 0.5], scale: 1.0, kind }
}

fn make_balloon_path(id: u64, body: BalloonBody) -> PathItem {
    let (geo, rule) = body.outline().unwrap();
    let mut p = PathItem::new(ItemId(id), Arc::new(geo), black_style());
    p.fill_rule = rule;
    p.balloon = Some(Arc::new(BalloonRecipe { next_key: body.key + 1, bodies: Box::from([body]), tails: Box::default() }));
    p
}

fn make_editable_text(id: u64, story_slot: usize, result_slot: usize, frame_bytes: Vec<u8>, links: &[u64], placement: Affine64) -> TextItem {
    let mut t = TextItem::new(ItemId(id), story_slot, result_slot, frame_bytes.into());
    t.links = links.iter().copied().map(ItemId).collect();
    t.placement = placement;
    t
}

fn build_vector(records: Vec<Record>, slots: Vec<Slot>) -> VectorObject {
    let vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), Arc::from(slots))
        .resolve_texts()
        .unwrap();
    for (_, r) in vo.records() {
        if let Record::Text(t) = r { assert!(!t.state.is_settled(), "test fixture text settled unexpectedly: {:?}", t.id); }
    }
    vo
}

fn affine_close(a: Affine64, b: Affine64, tol: f64) {
    for i in 0..6 {
        assert!((a.0[i] - b.0[i]).abs() <= tol, "affine mismatch at {i}: {:?} vs {:?}", a.0, b.0);
    }
}

fn translate(tx: f64, ty: f64) -> Affine64 { Affine64([1., 0., 0., 1., tx, ty]) }

fn rotate(rad: f64) -> Affine64 { let (s, c) = rad.sin_cos(); Affine64([c, s, -s, c, 0., 0.]) }

fn scale_xy(sx: f64, sy: f64) -> Affine64 { Affine64([sx, 0., 0., sy, 0., 0.]) }

fn test_img(seed: u8) -> Image {
    Image::new(crate::color::source::rgba8_source([4, 4], move |x, y| [x as u8 * 40 + seed, y as u8 * 40, seed, 255]))
}

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, n: usize) -> usize { (self.next() as usize) % n }
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedChar {
    face: FontDescriptor,
    stand_in_face: Option<FontDescriptor>,
    size: Option<f64>,
    tracking: Option<Length>,
    language: Option<Arc<str>>,
}

fn resolve_char(story: &Story, ci: u64) -> ResolvedChar {
    let c = &story.chars[ci as usize];
    ResolvedChar {
        face: story.fonts[c.face as usize].clone(),
        stand_in_face: c.stand_in.as_ref().map(|s| story.fonts[s.face as usize].clone()),
        size: c.size,
        tracking: c.tracking,
        language: c.language.clone(),
    }
}

fn effective_byte_styles(story: &Story) -> Vec<ResolvedChar> {
    let mut out = Vec::with_capacity(story.text.len());
    for &(len, ci) in story.runs.iter() {
        let rc = resolve_char(story, ci);
        for _ in 0..len { out.push(rc.clone()); }
    }
    out
}

fn effective_para_styles(story: &Story) -> Vec<ParagraphStyle> {
    story.para_rows.iter().map(|&(pi, _)| story.paragraphs[pi as usize].clone()).collect()
}

#[test]
fn story_random_edit_sequence_matches_simple_model_and_roundtrips() {
    let mut rng = XorShift(0x00C0_FFEE_1234_5678);
    let palette_fonts = [font("Alpha"), font("Beta"), font("Gamma")];
    let palette_styles = [
        (plain_char(0, Some(14.0)), ResolvedChar { face: font("Alpha"), stand_in_face: None, size: Some(14.0), tracking: None, language: None }),
        (CharStyle {
            face: 1, size: Some(24.0), tracking: Some(Length { unit: LengthUnit::Em, value: 0.1 }),
            language: Some(Arc::from("ja")),
            stand_in: Some(Box::new(StandIn {
                face: 2, size_ratio: 1.05, width_ratio: 1.0, axes: Box::default(),
                features: Box::default(), synthesis: 0, language: Some(Arc::from("ja")), case: None,
            })),
            ..CharStyle::default()
        }, ResolvedChar {
            face: font("Beta"), stand_in_face: Some(font("Gamma")), size: Some(24.0),
            tracking: Some(Length { unit: LengthUnit::Em, value: 0.1 }), language: Some(Arc::from("ja")),
        }),
        (CharStyle { face: 2, size: None, language: Some(Arc::from("en-us")), ..CharStyle::default() },
         ResolvedChar { face: font("Gamma"), stand_in_face: None, size: None, tracking: None, language: Some(Arc::from("en-us")) }),
    ];
    let palette_paras = [
        ParagraphStyle::default(),
        ParagraphStyle { alignment: Some(TextAlign::Center), auto_leading: Some(1.5), ..ParagraphStyle::default() },
        ParagraphStyle { alignment: Some(TextAlign::End), hyphens: Some(Hyphens::On), ..ParagraphStyle::default() },
    ];
    let snippets = ["", "a", "hi", "東京", "e\u{0301}", "\n", "x\r\ny", "p\u{2029}q", "αβ\nγ"];

    let mut story = Story {
        text: Arc::from("hello\nworld"),
        fonts: Box::from([font("Alpha")]),
        chars: Box::from([palette_styles[0].0.clone()]),
        paragraphs: Box::from([palette_paras[0].clone()]),
        runs: Box::from([(11, 0)]),
        para_rows: Box::from([(0, 0), (0, 0)]),
        spans: Box::default(),
        writing: None,
        next_mark: None,
    };
    let mut model_text = "hello\nworld".to_string();
    let mut model_bytes: Vec<ResolvedChar> = vec![palette_styles[0].1.clone(); model_text.len()];
    let mut model_paras: Vec<ParagraphStyle> = vec![palette_paras[0].clone(); 2];
    let mut model_ins: Vec<ResolvedChar> = vec![palette_styles[0].1.clone(); 2];
    struct ModelClip { clip: StoryClip, text: String, bytes: Vec<ResolvedChar>, paras: Vec<ParagraphStyle>, ins: Vec<ResolvedChar>, fc: bool, lc: bool }
    let typing = |text: &str, bytes: &[ResolvedChar], ins: &[ResolvedChar], start: usize, end: usize| {
        let line = text[..start].matches('\n').count();
        let p_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        let p_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
        if let Some(first) = text[start..end].find(|c| c != '\n') { bytes[start + first].clone() }
        else if start > p_start { bytes[start - 1].clone() }
        else if end < p_end && !(start == p_start && text[start..].starts_with('\n')) { bytes[end].clone() }
        else { ins[line].clone() }
    };
    let blank = |text: &str, line: usize| text.split('\n').nth(line) == Some("");
    let mut clip: Option<ModelClip> = None;

    for _ in 0..240 {
        let mut bounds: Vec<usize> = model_text.char_indices().map(|(i, _)| i).collect();
        bounds.push(model_text.len());
        let a = bounds[rng.range(bounds.len())];
        let b = bounds[rng.range(bounds.len())];
        let (start, end) = (a.min(b), a.max(b));
        let op = rng.range(6);

        match op {
            0 | 1 => {
                let raw = snippets[rng.range(snippets.len())];
                let norm = normalize_story_input(raw);
                if model_text.len() - (end - start) + norm.len() > 200 { continue; }
                let explicit = op == 0;
                let si = rng.range(palette_styles.len());
                let first_p = model_text[..start].bytes().filter(|&x| x == b'\n').count();
                let last_p = model_text[..end].bytes().filter(|&x| x == b'\n').count();
                let typing_rc = if explicit {
                    palette_styles[si].1.clone()
                } else {
                    typing(&model_text, &model_bytes, &model_ins, start, end)
                };
                story = story.replace_range(start, end, raw, explicit.then_some(&palette_styles[si].0), &palette_fonts).unwrap();
                model_text.replace_range(start..end, &norm);
                model_bytes.splice(start..end, std::iter::repeat_n(typing_rc.clone(), norm.len()));
                let added_lfs = norm.bytes().filter(|&x| x == b'\n').count();
                let p0 = model_paras[first_p].clone();
                let ins0 = model_ins[first_p].clone();
                model_paras.splice(first_p..=last_p, std::iter::repeat_n(p0, 1 + added_lfs));
                let mut new_ins = vec![if blank(&model_text, first_p) { typing_rc.clone() } else { ins0 }];
                new_ins.extend(std::iter::repeat_n(typing_rc, added_lfs));
                model_ins.splice(first_p..=last_p, new_ins);
            }
            2 => {
                let sz = [None, Some(14.0), Some(20.0)][rng.range(3)];
                story = story.restyle_chars(start, end, |c, _| { c.size = sz; }).unwrap();
                if start == end {
                    let p = model_text[..start].bytes().filter(|&x| x == b'\n').count();
                    model_ins[p].size = sz;
                } else {
                    for rc in &mut model_bytes[start..end] { rc.size = sz; }
                    let mut from = 0;
                    for (line, words) in model_text.split('\n').enumerate() {
                        if words.is_empty() && from >= start && (from < end || end == model_text.len()) { model_ins[line].size = sz; }
                        from += words.len() + 1;
                    }
                }
            }
            3 => {
                let pi = rng.range(palette_paras.len());
                let target_p = palette_paras[pi].clone();
                story = story.restyle_paragraphs(start, end, |p| *p = target_p.clone()).unwrap();
                let first_p = model_text[..start].bytes().filter(|&x| x == b'\n').count();
                let last_p = model_text[..end].bytes().filter(|&x| x == b'\n').count();
                for p in &mut model_paras[first_p..=last_p] { *p = target_p.clone(); }
            }
            4 => {
                let c = story.copy_range(start, end).unwrap();
                let sl = &model_text[start..end];
                let first_p = model_text[..start].bytes().filter(|&x| x == b'\n').count();
                let last_p = model_text[..end].bytes().filter(|&x| x == b'\n').count();
                let at_s = start == 0 || model_text.as_bytes()[start - 1] == b'\n';
                let at_line_end = end == model_text.len() || model_text.as_bytes()[end] == b'\n';
                let at_e = end == model_text.len() || (!sl.ends_with('\n') && model_text.as_bytes()[end] == b'\n');
                let fc = !sl.is_empty() && at_s && (sl.contains('\n') || at_e);
                let lc = !sl.is_empty() && at_e && (sl.contains('\n') || at_s);
                assert_eq!((c.first_complete, c.last_complete), (fc, lc));
                let mut ins = model_ins[first_p..=last_p].to_vec();
                if sl.starts_with('\n') { ins[0] = typing(&model_text, &model_bytes, &model_ins, start, start); }
                if sl.ends_with('\n') && !at_line_end { ins[last_p - first_p] = typing(&model_text, &model_bytes, &model_ins, end - 1, end - 1); }
                clip = Some(ModelClip { clip: c, text: sl.to_string(), bytes: model_bytes[start..end].to_vec(), paras: model_paras[first_p..=last_p].to_vec(), ins, fc, lc });
            }
            _ => {
                let Some(ModelClip { clip: ref c, text: ref ct, bytes: ref cb, paras: ref cp, ref ins, fc, lc }) = clip else { continue };
                if model_text.len() - (end - start) + ct.len() > 200 { continue; }
                let first_p = model_text[..start].bytes().filter(|&x| x == b'\n').count();
                let last_p = model_text[..end].bytes().filter(|&x| x == b'\n').count();
                let pre_empty = start == 0 || model_text.as_bytes()[start - 1] == b'\n';
                let suf_empty = end == model_text.len() || model_text.as_bytes()[end] == b'\n';
                story = story.paste_range(start, end, c).unwrap();
                model_text.replace_range(start..end, ct);
                model_bytes.splice(start..end, cb.iter().cloned());
                let mut next_p = Vec::new();
                let mut next_i = Vec::new();
                if cp.len() == 1 {
                    if fc && pre_empty && suf_empty {
                        next_p.push(cp[0].clone());
                        next_i.push(ins[0].clone());
                    } else {
                        next_p.push(model_paras[first_p].clone());
                        next_i.push(model_ins[first_p].clone());
                    }
                } else {
                    if fc && pre_empty {
                        next_p.push(cp[0].clone());
                        next_i.push(ins[0].clone());
                    } else {
                        next_p.push(model_paras[first_p].clone());
                        next_i.push(model_ins[first_p].clone());
                    }
                    next_p.extend_from_slice(&cp[1..cp.len() - 1]);
                    next_i.extend_from_slice(&ins[1..ins.len() - 1]);
                    next_p.push(if lc && suf_empty { cp.last().unwrap().clone() } else { model_paras[last_p].clone() });
                    next_i.push(if !ct.ends_with('\n') || suf_empty { ins.last().unwrap().clone() } else { model_ins[last_p].clone() });
                }
                if blank(&model_text, first_p) { next_i[0] = ins[0].clone(); }
                model_paras.splice(first_p..=last_p, next_p);
                model_ins.splice(first_p..=last_p, next_i);
            }
        }

        assert_eq!(story.text.as_ref(), model_text.as_str());
        assert_eq!(effective_byte_styles(&story), model_bytes);
        assert_eq!(effective_para_styles(&story), model_paras);
        assert_eq!(story.para_rows.iter().map(|&(_, style)| resolve_char(&story, style)).collect::<Vec<_>>(), model_ins);
        roundtrip_story(&story);
    }
}

#[test]
fn story_tokyo_and_kyou_reading_examples() {
    let tokyo = make_story(
        "東京",
        vec![Span {
            mark: 5,
            range: TextRange::new(0, 6),
            body: SpanBody::Reading(ReadingSpan {
                pairs: Box::from([
                    ReadingPair { base_len: 3, text: Arc::from("とう") },
                    ReadingPair { base_len: 3, text: Arc::from("きょう") },
                ]),
                layout: None, style: None, side: None, overhang: None,
            }),
        }],
        Some(6),
    );
    roundtrip_story(&tokyo);
    assert_eq!(tokyo.copy_reading_range(5, 6, 15).unwrap(), "きょう");

    let kyo_clip = tokyo.copy_range(3, 6).unwrap();
    assert_eq!(kyo_clip.story.text.as_ref(), "京");
    assert_eq!(kyo_clip.story.spans.len(), 1);
    assert_eq!(kyo_clip.story.spans[0].mark, 1);
    assert_eq!(kyo_clip.story.spans[0].range, TextRange::new(0, 3));
    assert_eq!(kyo_clip.story.copy_reading_range(1, 0, 9).unwrap(), "きょう");

    let split = tokyo.replace_range(3, 3, "X", None, &[]).unwrap();
    assert_eq!(split.text.as_ref(), "東X京");
    assert_eq!(split.spans.len(), 2);
    assert_eq!((split.spans[0].mark, split.spans[0].range), (5, TextRange::new(0, 3)));
    assert_eq!((split.spans[1].mark, split.spans[1].range), (6, TextRange::new(4, 3)));
    assert_eq!(split.next_mark, Some(7));
    roundtrip_story(&split);

    let edited_reading = tokyo.edit_reading(5, 1, "けい").unwrap();
    assert_eq!(edited_reading.copy_reading_range(5, 0, 12).unwrap(), "とうけい");
    assert_eq!(edited_reading.spans[0].range, TextRange::new(0, 6));
    roundtrip_story(&edited_reading);

    let kyou = make_story(
        "今日",
        vec![Span {
            mark: 2,
            range: TextRange::new(0, 6),
            body: SpanBody::Reading(ReadingSpan {
                pairs: Box::from([ReadingPair { base_len: 6, text: Arc::from("きょう") }]),
                layout: None, style: None, side: None, overhang: None,
            }),
        }],
        Some(3),
    );
    let cleared = kyou.replace_range(3, 6, "月", None, &[]).unwrap();
    assert_eq!(cleared.text.as_ref(), "今月");
    assert_eq!(cleared.spans.len(), 1);
    let SpanBody::Reading(r) = &cleared.spans[0].body else { panic!("expected reading") };
    assert_eq!(r.pairs.len(), 1);
    assert_eq!((r.pairs[0].base_len, r.pairs[0].text.as_ref()), (6, ""));
    roundtrip_story(&cleared);

    let broken = kyou.replace_range(3, 3, "\n", None, &[]).unwrap();
    assert_eq!(broken.text.as_ref(), "今\n日");
    assert_eq!(broken.spans.len(), 2);
    assert_eq!(broken.spans[0].range, TextRange::new(0, 3));
    assert_eq!(broken.spans[1].range, TextRange::new(4, 3));
    roundtrip_story(&broken);

    let whole_replaced = kyou.replace_range(0, 6, "明日", None, &[]).unwrap();
    assert!(whole_replaced.spans.is_empty());
    assert_eq!(whole_replaced.next_mark, Some(3));
    roundtrip_story(&whole_replaced);

    let three = make_story(
        "東京駅",
        vec![Span {
            mark: 1,
            range: TextRange::new(0, 9),
            body: SpanBody::Reading(ReadingSpan {
                pairs: Box::from([
                    ReadingPair { base_len: 3, text: Arc::from("とう") },
                    ReadingPair { base_len: 3, text: Arc::from("きょう") },
                    ReadingPair { base_len: 3, text: Arc::from("えき") },
                ]),
                layout: None, style: None, side: None, overhang: None,
            }),
        }],
        Some(2),
    );
    let mid_del = three.replace_range(3, 6, "", None, &[]).unwrap();
    assert_eq!(mid_del.spans.len(), 1);
    assert_eq!(mid_del.copy_reading_range(1, 0, 12).unwrap(), "とうえき");
    roundtrip_story(&mid_del);
}

#[test]
fn reading_input_parsing_and_story_range_edits() {
    use crate::authored::text_reading::*;
    use crate::authored::vector::{Fill, Paint, PaintEntry, Style};
    use crate::color::RgbColor;

    let tokyo_lens = base_grapheme_lens("東京");
    assert_eq!(tokyo_lens, vec![3, 3]);
    let ParsedReading::Pairs { pairs: tokyo_pairs, layout: tokyo_layout } =
        parse_reading_input("  とう　きょう ", &tokyo_lens).unwrap()
    else { panic!("expected pairs") };
    assert_eq!(tokyo_layout, ReadingLayout::Apart);
    assert_eq!(tokyo_pairs, vec![
        ReadingPair { base_len: 3, text: Arc::from("とう") },
        ReadingPair { base_len: 3, text: Arc::from("きょう") },
    ]);

    let ParsedReading::Pairs { pairs: kyou_pairs, layout: kyou_layout } =
        parse_reading_input("きょう", &base_grapheme_lens("今日")).unwrap()
    else { panic!("expected single pair") };
    assert_eq!(kyou_layout, ReadingLayout::Apart);
    assert_eq!(kyou_pairs, vec![ReadingPair { base_len: 6, text: Arc::from("きょう") }]);

    let ParsedReading::Pairs { pairs: phrase_pairs, layout: phrase_layout } =
        parse_reading_input("  New  York　", &base_grapheme_lens("新約")).unwrap()
    else { panic!("expected phrase pair") };
    assert_eq!(phrase_layout, ReadingLayout::Apart);
    assert_eq!(phrase_pairs, vec![ReadingPair { base_len: 6, text: Arc::from("New  York") }]);

    let ParsedReading::Pairs { pairs: mixed_pairs, layout: mixed_layout } =
        parse_reading_input("とう ㄊㄞˊ", &tokyo_lens).unwrap()
    else { panic!("expected ordinary pair for mixed scripts") };
    assert_eq!(mixed_layout, ReadingLayout::Apart);
    assert_eq!(mixed_pairs, vec![ReadingPair { base_len: 6, text: Arc::from("とう ㄊㄞˊ") }]);

    assert_eq!(parse_reading_input(" 　 ", &tokyo_lens), Ok(ParsedReading::Empty));
    assert_eq!(parse_reading_input("とう\nきょう", &tokyo_lens), Err(ReadingParseError::LineBreak));
    assert_eq!(parse_reading_input("とう\rきょう", &tokyo_lens), Err(ReadingParseError::LineBreak));
    assert_eq!(parse_reading_input("とう\u{2028}きょう", &tokyo_lens), Err(ReadingParseError::LineBreak));

    let ivs = "葛\u{E0100}飾";
    assert_eq!(base_grapheme_lens(ivs), vec![7, 3]);
    let ParsedReading::Pairs { pairs: ivs_pairs, .. } =
        parse_reading_input("かつ しか", &base_grapheme_lens(ivs)).unwrap()
    else { panic!("expected IVS pairs") };
    assert_eq!(ivs_pairs[0].base_len, 7);
    assert_eq!(ivs_pairs[1].base_len, 3);

    let comb = "か\u{3099}き";
    assert_eq!(base_grapheme_lens(comb), vec![6, 3]);
    let ParsedReading::Pairs { pairs: comb_pairs, .. } =
        parse_reading_input("か\u{3099} き", &base_grapheme_lens(comb)).unwrap()
    else { panic!("expected combining kana pairs") };
    assert_eq!((comb_pairs[0].base_len, comb_pairs[0].text.as_ref()), (6, "か\u{3099}"));
    assert_eq!((comb_pairs[1].base_len, comb_pairs[1].text.as_ref()), (3, "き"));

    let extra = "とう きょう えき";
    assert_eq!(
        parse_reading_input(extra, &tokyo_lens),
        Err(ReadingParseError::CountMismatch {
            readings: 3,
            chars: 2,
            highlight: ReadingMismatchHighlight::InputRange(extra.find("えき").unwrap(), extra.len()),
        })
    );
    assert_eq!(
        parse_reading_input("とう きょう", &base_grapheme_lens("東京駅")),
        Err(ReadingParseError::CountMismatch {
            readings: 2,
            chars: 3,
            highlight: ReadingMismatchHighlight::BaseRange(6, 9),
        })
    );

    let tw_lens = base_grapheme_lens("台灣");
    let ParsedReading::Pairs { pairs: tw_pairs, layout: tw_layout } =
        parse_reading_input("ˊㄊㄞ　ㄨㄢˉ", &tw_lens).unwrap()
    else { panic!("expected Zhuyin pairs") };
    assert_eq!(tw_layout, ReadingLayout::Zhuyin);
    assert_eq!(tw_pairs, vec![
        ReadingPair { base_len: 3, text: Arc::from("ㄊㄞˊ") },
        ReadingPair { base_len: 3, text: Arc::from("ㄨㄢ") },
    ]);
    let ParsedReading::Pairs { pairs: neutral_pairs, layout: neutral_layout } =
        parse_reading_input("ㄉㄜ˙", &base_grapheme_lens("的")).unwrap()
    else { panic!("expected neutral tone Zhuyin") };
    assert_eq!(neutral_layout, ReadingLayout::Zhuyin);
    assert_eq!(neutral_pairs[0].text.as_ref(), "˙ㄉㄜ");
    let ParsedReading::Pairs { pairs: ext_pairs, layout: ext_layout } =
        parse_reading_input("\u{31A0}ㄚˋ", &base_grapheme_lens("肉")).unwrap()
    else { panic!("expected extended Bopomofo") };
    assert_eq!(ext_layout, ReadingLayout::Zhuyin);
    assert_eq!(ext_pairs[0].text.as_ref(), "\u{31A0}ㄚˋ");

    assert_eq!(parse_reading_input("ㄊㄞˊㄨㄢ", &tw_lens), Err(ReadingParseError::SpaceBetweenReadings));
    assert_eq!(parse_reading_input("ㄊㄞˊ", &tw_lens), Err(ReadingParseError::SpaceBetweenReadings));
    assert!(matches!(parse_reading_input("ˊ", &base_grapheme_lens("台")), Err(ReadingParseError::BadTone { .. })));
    assert!(matches!(parse_reading_input("ㄊㄞˊˇ", &base_grapheme_lens("台")), Err(ReadingParseError::BadTone { .. })));
    assert!(matches!(parse_reading_input("ㄊㄞˊˉ", &base_grapheme_lens("台")), Err(ReadingParseError::BadTone { .. })));

    let base_story = Story::plain(
        "東京駅\n台灣",
        FontDescriptor::new(vec![Arc::from("Sans")]),
        CharStyle { size: Some(24.0), decoration: Some(1), ..CharStyle::new(0) },
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    ).unwrap();
    let with_kern = base_story.set_pair_kern(0, 3, 6, Some(Length::em(-0.05))).unwrap();
    let s1 = with_kern.set_reading_range(0, 6, &tokyo_pairs, tokyo_layout).unwrap();
    roundtrip_story(&s1);
    assert_eq!(s1.pair_kern_at(3), Some(Length::em(-0.05)), "unrelated spans survive");
    let r_span = s1.spans.iter().find(|sp| matches!(sp.body, SpanBody::Reading(_))).unwrap();
    let mark1 = r_span.mark;
    let SpanBody::Reading(r1) = &r_span.body else { unreachable!() };
    assert_eq!((r1.layout, r1.style, r1.side, r1.overhang), (None, None, None, None));
    assert_eq!(r1.pairs.len(), 2);

    assert_eq!(s1.set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from("とう") }], ReadingLayout::Apart).unwrap(), s1);
    assert!(s1.set_reading_range(6, 13, &[ReadingPair { base_len: 7, text: Arc::from("えき") }], ReadingLayout::Apart).is_err());

    let mut together = s1.clone();
    let mut spans = together.spans.to_vec();
    for sp in &mut spans {
        if let SpanBody::Reading(r) = &mut sp.body {
            r.layout = Some(ReadingLayout::Together);
            r.side = Some(ReadingSide::Under);
            r.overhang = Some(ReadingOverhang::None);
            let mut pairs = r.pairs.to_vec();
            pairs.push(ReadingPair { base_len: 3, text: Arc::from("えき") });
            r.pairs = pairs.into();
            sp.range.len = 9;
        }
    }
    together.spans = spans.into();
    let edited_text = together.set_reading_range(3, 6, &[ReadingPair { base_len: 3, text: Arc::from("けい") }], ReadingLayout::Apart).unwrap();
    roundtrip_story(&edited_text);
    let r_ed = edited_text.spans.iter().find(|sp| matches!(sp.body, SpanBody::Reading(_))).unwrap();
    assert_eq!(r_ed.mark, mark1, "text-only edit preserves mark");
    let SpanBody::Reading(red) = &r_ed.body else { unreachable!() };
    assert_eq!((red.layout, red.side, red.overhang), (Some(ReadingLayout::Together), Some(ReadingSide::Under), Some(ReadingOverhang::None)));
    assert_eq!(red.pairs[1].text.as_ref(), "けい");

    let switched_mid = edited_text.set_reading_range(3, 6, &[ReadingPair { base_len: 3, text: Arc::from("ㄐㄧㄥ") }], ReadingLayout::Zhuyin).unwrap();
    roundtrip_story(&switched_mid);
    let readings: Vec<_> = switched_mid.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    assert_eq!(readings.len(), 3, "switching middle pair to Zhuyin splits only that pair");
    assert_eq!(readings[0].mark, mark1, "first surviving piece keeps original mark");
    assert_ne!(readings[1].mark, mark1);
    assert_ne!(readings[2].mark, mark1);
    assert_ne!(readings[1].mark, readings[2].mark);
    let SpanBody::Reading(rl) = &readings[0].body else { unreachable!() };
    let SpanBody::Reading(rm) = &readings[1].body else { unreachable!() };
    let SpanBody::Reading(rr) = &readings[2].body else { unreachable!() };
    assert_eq!((rl.layout, rl.side, rl.overhang), (Some(ReadingLayout::Together), Some(ReadingSide::Under), Some(ReadingOverhang::None)));
    assert_eq!((rm.layout, rm.side, rm.overhang), (Some(ReadingLayout::Zhuyin), None, Some(ReadingOverhang::None)));
    assert_eq!((rr.layout, rr.side, rr.overhang), (Some(ReadingLayout::Together), Some(ReadingSide::Under), Some(ReadingOverhang::None)));

    let removed_mid = edited_text.remove_readings_in_range(3, 6).unwrap();
    roundtrip_story(&removed_mid);
    let rem_spans: Vec<_> = removed_mid.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    assert_eq!(rem_spans.len(), 2);
    assert_eq!((rem_spans[0].mark, rem_spans[0].range), (mark1, TextRange::new(0, 3)));
    assert_eq!(rem_spans[1].range, TextRange::new(6, 3));
    assert_ne!(rem_spans[1].mark, mark1);

    let with_tw = edited_text.set_reading_range(10, 16, &tw_pairs, ReadingLayout::Zhuyin).unwrap();
    roundtrip_story(&with_tw);
    let side_changed = with_tw.set_reading_side(0, 16, ReadingSide::Over).unwrap();
    roundtrip_story(&side_changed);
    let sc_spans: Vec<_> = side_changed.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    let SpanBody::Reading(sc0) = &sc_spans[0].body else { unreachable!() };
    let SpanBody::Reading(sc1) = &sc_spans[1].body else { unreachable!() };
    assert_eq!(sc0.side, None, "Over stores canonical absent default");
    assert_eq!(sc1.side, None, "Reading side skips Zhuyin");
    let under_again = side_changed.set_reading_side(0, 16, ReadingSide::Under).unwrap();
    let u_spans: Vec<_> = under_again.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    let SpanBody::Reading(u0) = &u_spans[0].body else { unreachable!() };
    let SpanBody::Reading(u1) = &u_spans[1].body else { unreachable!() };
    assert_eq!(u0.side, Some(ReadingSide::Under));
    assert_eq!(u1.side, None, "Reading side Under also skips Zhuyin");

    let red_paint = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::new(Default::default(), [1., 0., 0., 1.]).unwrap()), unknown: None })]));
    let mixed_base = s1.restyle_chars(3, 6, |c, _| { c.paint = Some(red_paint.clone()); }).unwrap();
    let sized = mixed_base.set_reading_size(0, 6, Some(14.0)).unwrap();
    roundtrip_story(&sized);
    let sz_spans: Vec<_> = sized.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    assert_eq!(sz_spans.len(), 2, "distinct base styles split reading span when fixing size");
    let SpanBody::Reading(sz0) = &sz_spans[0].body else { unreachable!() };
    let SpanBody::Reading(sz1) = &sz_spans[1].body else { unreachable!() };
    assert_eq!(sized.chars[sz0.style.unwrap() as usize].size, Some(14.0));
    assert_eq!(sized.chars[sz0.style.unwrap() as usize].decoration, None, "derived style clears decoration");
    assert_eq!(sized.chars[sz1.style.unwrap() as usize].paint, Some(red_paint));

    let resized_16 = sized.set_reading_size(0, 6, Some(16.0)).unwrap();
    roundtrip_story(&resized_16);
    let r16_0 = resized_16.spans.iter().find_map(|sp| match &sp.body { SpanBody::Reading(r) => Some(r), _ => None }).unwrap();
    assert_eq!(resized_16.reading_pair_size_px(r16_0.style, ReadingLayout::Apart, 0), 16.0);
    assert!((resized_16.reading_pair_size_px(None, ReadingLayout::Zhuyin, 0) - 7.2).abs() < 1e-9);
    let auto_reset = resized_16.set_reading_size(0, 6, None).unwrap();
    roundtrip_story(&auto_reset);
    assert!(auto_reset.spans.iter().filter_map(|sp| match &sp.body { SpanBody::Reading(r) => Some(r), _ => None }).all(|r| r.style.is_none()));
    assert_eq!(auto_reset.reading_pair_size_px(None, ReadingLayout::Apart, 0), 12.0);

    let cleared_all = with_tw.remove_readings_in_range(3, 13).unwrap();
    roundtrip_story(&cleared_all);
    let ca: Vec<_> = cleared_all.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).collect();
    assert_eq!(ca.len(), 2);
    assert_eq!(ca[0].range, TextRange::new(0, 3));
    assert_eq!(ca[1].range, TextRange::new(13, 3));

    let clip = s1.copy_range(0, 6).unwrap();
    let pasted = s1.paste_range(6, 6, &clip).unwrap();
    roundtrip_story(&pasted);
    let pasted_marks: Vec<u64> = pasted.spans.iter().filter(|sp| matches!(sp.body, SpanBody::Reading(_))).map(|sp| sp.mark).collect();
    assert_eq!(pasted_marks.len(), 2);
    assert_ne!(pasted_marks[0], pasted_marks[1], "pasting allocates fresh marks");

    let huge = "あ".repeat(MAX_STORY_TEXT / 3 + 10);
    let err = s1.set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from(huge) }], ReadingLayout::Apart).unwrap_err();
    assert!(is_story_length_limit_error(err), "unexpected error: {err}");
}

#[test]
fn story_span_rows_s7_0_through_s7_4_and_mark_counter() {
    let pair_zero = Length { unit: LengthUnit::Em, value: 0.0 };
    let s_pair = make_story(
        "AV",
        vec![Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Pair(PairSpan { seam: 1, kern: Some(pair_zero) }) }],
        Some(2),
    );
    let pair_comb = s_pair.replace_range(1, 1, "\u{0301}", None, &[]).unwrap();
    assert_eq!(pair_comb.spans.len(), 1);
    let SpanBody::Pair(p) = &pair_comb.spans[0].body else { panic!("expected pair") };
    assert_eq!((pair_comb.spans[0].range, p.seam, p.kern), (TextRange::new(0, 4), 3, Some(pair_zero)));
    roundtrip_story(&pair_comb);
    let pair_broken = s_pair.replace_range(1, 1, "x", None, &[]).unwrap();
    assert!(pair_broken.spans.is_empty());
    assert_eq!(pair_broken.next_mark, Some(2));
    assert!(s_pair.copy_range(0, 1).unwrap().story.spans.is_empty());
    assert_eq!(s_pair.copy_range(0, 2).unwrap().story.spans.len(), 1);

    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([OutlineSegment::Line([1.0, 0.0]), OutlineSegment::Line([0.0, 1.0])]),
        }]),
    };
    let s_treat = make_story(
        "abcd",
        vec![Span {
            mark: 3,
            range: TextRange::new(0, 4),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                advance: Some(Length { unit: LengthUnit::Px, value: 5.0 }),
                replacement: Some(TreatmentReplacement::Drawing { outline, advance: 1.0 }),
                opacity: Some(0.5),
                ..TreatmentSpan::default()
            })),
        }],
        Some(4),
    );
    let t_edited = s_treat.replace_range(2, 2, "Z", None, &[]).unwrap();
    assert_eq!(t_edited.spans[0].range, TextRange::new(0, 5));
    let SpanBody::Treatment(tb) = &t_edited.spans[0].body else { panic!("expected treatment") };
    assert!(tb.replacement.is_none());
    assert_eq!(tb.advance, Some(Length { unit: LengthUnit::Px, value: 5.0 }));
    roundtrip_story(&t_edited);
    let t_clip_head = s_treat.copy_range(0, 2).unwrap();
    let SpanBody::Treatment(th) = &t_clip_head.story.spans[0].body else { panic!("expected treatment") };
    assert!(th.replacement.is_none() && th.advance.is_none());
    let t_clip_tail = s_treat.copy_range(2, 4).unwrap();
    let SpanBody::Treatment(tt) = &t_clip_tail.story.spans[0].body else { panic!("expected treatment") };
    assert!(tt.replacement.is_none() && tt.advance == Some(Length { unit: LengthUnit::Px, value: 5.0 }));

    let s_each = make_story(
        "abcd",
        vec![Span {
            mark: 1,
            range: TextRange::new(0, 4),
            body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..TreatmentSpan::default() })),
        }],
        Some(2),
    );
    let pasted_conflict = s_each.paste_range(2, 2, &t_clip_head).unwrap();
    assert_eq!(pasted_conflict.spans.len(), 3);
    assert_eq!(pasted_conflict.spans.iter().map(|sp| sp.range).collect::<Vec<_>>(), [TextRange::new(0, 2), TextRange::new(2, 2), TextRange::new(4, 2)]);
    roundtrip_story(&pasted_conflict);

    let s_pen = make_story(
        "a東京",
        vec![Span {
            mark: 7,
            range: TextRange::new(1, 3),
            body: SpanBody::Pen(PenSpan { x: Some(12.0), dx: Some(Length { unit: LengthUnit::Px, value: 2.0 }), anchor: Some(PenAnchor::Center), ..PenSpan::default() }),
        }],
        Some(8),
    );
    let pen_shifted = s_pen.replace_range(0, 0, "ZZ", None, &[]).unwrap();
    assert_eq!(pen_shifted.spans[0].range, TextRange::new(3, 3));
    let pen_after = s_pen.replace_range(4, 7, "!", None, &[]).unwrap();
    assert_eq!(pen_after.spans[0].range, TextRange::new(1, 3));
    let pen_gone = s_pen.replace_range(1, 4, "X", None, &[]).unwrap();
    assert!(pen_gone.spans.is_empty());
    assert!(s_pen.copy_range(4, 7).unwrap().story.spans.is_empty());
    assert_eq!(s_pen.copy_range(1, 7).unwrap().story.spans[0].range, TextRange::new(0, 3));
    roundtrip_story(&pen_shifted);

    let s_fit = make_story(
        "hello",
        vec![Span { mark: 2, range: TextRange::new(0, 5), body: SpanBody::Fit(FitSpan { length: 80.0, adjust: Some(FitAdjust::Stretch) }) }],
        Some(3),
    );
    let fit_grown = s_fit.replace_range(2, 2, "XX", None, &[]).unwrap();
    assert_eq!(fit_grown.spans[0].range, TextRange::new(0, 7));
    assert!(s_fit.replace_range(2, 2, "\u{2028}", None, &[]).unwrap().spans.is_empty());
    assert!(s_fit.copy_range(0, 4).unwrap().story.spans.is_empty());
    assert_eq!(s_fit.copy_range(0, 5).unwrap().story.spans.len(), 1);
    roundtrip_story(&fit_grown);

    let s_up = make_story(
        "1234",
        vec![
            Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) },
            Span { mark: 2, range: TextRange::new(2, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) },
        ],
        Some(3),
    );
    let up_grown = s_up.replace_range(1, 1, "9", None, &[]).unwrap();
    assert_eq!(up_grown.spans.len(), 2);
    assert_eq!((up_grown.spans[0].range, up_grown.spans[1].range), (TextRange::new(0, 3), TextRange::new(3, 2)));
    assert_eq!(s_up.replace_range(1, 1, "\n", None, &[]).unwrap().spans.len(), 1);
    assert!(s_up.copy_range(0, 1).unwrap().story.spans.is_empty());
    let (cut_clip, cut_src) = s_up.cut_range(0, 2).unwrap();
    assert_eq!((cut_clip.story.spans.len(), cut_src.spans.len(), cut_src.next_mark), (1, 1, Some(3)));
    let repasted = cut_src.paste_range(0, 0, &cut_clip).unwrap();
    assert_eq!(repasted.spans.len(), 2);
    assert_eq!(repasted.next_mark, Some(4));
    roundtrip_story(&repasted);
}

#[test]
fn story_finding24_defaults_c23_remap_and_k9_seam() {
    let mut f0 = font("Defaulty");
    f0.weight = Some(400.0);
    f0.width = Some(1.0);
    f0.slant = Some(FontSlant::Upright);
    f0.face = Some(0);
    let mut f1 = font("ObliqueZero");
    f1.slant = Some(FontSlant::Oblique(0.0));

    let black_fill = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })]));
    let c_def = CharStyle {
        face: 0,
        size: Some(16.0),
        paint: Some(black_fill),
        language: Some(Arc::from("UND")),
        tracking: Some(Length { unit: LengthUnit::Em, value: 0.0 }),
        kerning: Some(Kerning::Metrics),
        baseline_shift: Some(Length { unit: LengthUnit::Px, value: 0.0 }),
        scale_x: Some(1.0),
        scale_y: Some(1.0),
        case: Some(TextCase::Normal),
        position: Some(TextPosition::Normal),
        synthesis: Some(0),
        decoration: Some(0),
        orientation: Some(GlyphOrientation::Mixed),
        features: Some(Box::default()),
        axes: Some(Box::default()),
        optical_size: Some(OpticalSize::Auto),
        overlap: Some(OverlapMode::Joined),
        digits: Some(DigitStyle::AsTyped),
        underline_side: Some(UnderlineSide::Auto),
        stand_in: Some(Box::new(StandIn {
            face: 1, size_ratio: 1.1, width_ratio: 1.0, axes: Box::default(),
            features: Box::default(), synthesis: 0, language: Some(Arc::from("EN-US")), case: None,
        })),
        ..CharStyle::default()
    };
    let p_def = ParagraphStyle {
        alignment: Some(TextAlign::Start),
        last_line: Some(TextAlign::Start),
        direction: Some(TextDirection::Auto),
        first_indent: Some(Length { unit: LengthUnit::Px, value: 0.0 }),
        spacing: Some([Length { unit: LengthUnit::Px, value: 0.0 }; 2]),
        auto_leading: Some(1.2),
        breaks: Some(LineBreaks::Ordinary),
        hyphens: Some(Hyphens::Off),
        mixed_sizes: Some(MixedSizeAlign::Baseline),
        upright_numbers: Some((0, false)),
        break_rules: Some(BreakRules::Auto),
        hanging_stops: Some(HangingStops::Off),
        punctuation_width: Some(PunctuationWidth::Auto),
        gap_beside_latin: Some(Length { unit: LengthUnit::Em, value: 0.0 }),
        korean_breaks: Some(KoreanBreaks::Words),
        justification: Some(Justification::Auto),
        ..ParagraphStyle::default()
    };
    let raw = Story {
        text: Arc::from("ab"),
        fonts: Box::from([f0, f1]),
        chars: Box::from([c_def]),
        paragraphs: Box::from([p_def]),
        runs: Box::from([(1, 0), (1, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: Box::default(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: Some(1),
    };
    let bytes = raw.canonical_encode().unwrap();
    let mut st = CheckState::default();
    let (decoded, _) = decode_story_parsed(&bytes, &mut st);
    let d = decoded.unwrap();
    assert_eq!(d.fonts[0], font("Defaulty"));
    assert_eq!(d.fonts[1].slant, Some(FontSlant::Oblique(0.0)));
    assert_eq!(d.runs.as_ref(), &[(2, 0)]);
    assert_eq!(d.writing, None);
    assert_eq!(d.next_mark, None);
    let dc = &d.chars[0];
    assert!(dc.size.is_none() && dc.paint.is_none() && dc.language.is_none() && dc.tracking.is_none());
    assert_eq!(dc.stand_in.as_ref().unwrap().language.as_deref(), Some("en-us"));
    let dp = &d.paragraphs[0];
    assert!(dp.alignment.is_none() && dp.auto_leading.is_none());
    assert_eq!(dp.mixed_sizes, Some(MixedSizeAlign::Baseline));
    assert_eq!(dp.gap_beside_latin, Some(Length { unit: LengthUnit::Em, value: 0.0 }));

    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Run,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
    });
    let run_grad_c = CharStyle {
        face: 0,
        paint: Some(Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: grad, unknown: None }, unknown: None })]))),
        ..CharStyle::default()
    };
    let k9 = Story {
        text: Arc::from("abcd"),
        fonts: Box::from([font("A")]),
        chars: Box::from([run_grad_c]),
        paragraphs: Box::from([ParagraphStyle::default()]),
        runs: Box::from([(2, 0), (2, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: Box::default(),
        writing: None,
        next_mark: None,
    };
    let k9_bytes = k9.canonical_encode().unwrap();
    let mut k9_st = CheckState::default();
    let k9_dec = decode_story_parsed(&k9_bytes, &mut k9_st).0.unwrap();
    assert_eq!(k9_dec.runs.as_ref(), &[(2, 0), (2, 0)]);

    let mut f_raw = Frame::box_frame(50.0, 20.0);
    f_raw.block_align = Some(BlockAlign::Start);
    f_raw.sizing = Some(BoxSizing::Fixed);
    f_raw.fit = Some(FrameFit { mode: FitMode::Fixed, min_ratio: 1.0, max_ratio: 1.0 });
    let f_bytes = f_raw.canonical_encode().unwrap();
    let mut fst = CheckState::default();
    let f_dec = decode_frame_parsed(&f_bytes, &mut fst).0.unwrap();
    assert_eq!(f_dec, canonical_frame(&f_raw));
    assert!(f_dec.block_align.is_none() && f_dec.sizing.is_none() && f_dec.fit.is_none());
}

#[test]
fn tree_group_move_ungroup_and_undo_keep_effective_placement() {
    let sb = make_story("Hi", vec![], None).canonical_encode().unwrap();
    let rb = make_result_bytes(1.0);
    let fb = make_frame_box(60.0, 30.0, None, None);
    let p1 = make_path(1, 10.0, 20.0, 30.0, 15.0);
    let p2 = make_path(2, 80.0, 10.0, 20.0, 20.0);
    let t3 = make_editable_text(3, 0, 1, fb, &[], translate(15.0, 25.0).compose(rotate(0.35)));
    let vo = build_vector(
        vec![Record::Path(p1), Record::Path(p2), Record::Text(Box::new(t3))],
        vec![Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))],
    );
    let doc = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = Editor::new(doc);
    let (layer, edit) = ed.document().create_vector_layer_edit("Tree", vo, None, 0).unwrap();
    ed.perform(edit).unwrap();

    let cur = |ed: &Editor| ed.document().scene().vector_layer(layer).unwrap().clone();
    let orig_t3 = cur(&ed).effective_placement(ItemId(3)).unwrap();
    let (g1_vo, g1) = cur(&ed).group_items(&BTreeSet::from([ItemId(1), ItemId(3)])).unwrap();
    let e = ed.document().vector_object_edit(layer, g1_vo).unwrap();
    ed.perform(e).unwrap();
    affine_close(cur(&ed).effective_placement(ItemId(3)).unwrap(), orig_t3, 1e-9);
    assert_eq!(cur(&ed).topmost_items(&BTreeSet::from([g1, ItemId(1), ItemId(3)])), vec![g1]);

    let placed = cur(&ed).place_item(g1, translate(40.0, -10.0).compose(rotate(-0.2)).compose(scale_xy(1.5, 1.5))).unwrap();
    let e = ed.document().vector_object_edit(layer, placed).unwrap();
    ed.perform(e).unwrap();
    let after_place_t3 = cur(&ed).effective_placement(ItemId(3)).unwrap();

    let (g2_vo, g2) = cur(&ed).group_items(&BTreeSet::from([g1, ItemId(2)])).unwrap();
    let moved_g2 = g2_vo.place_item(g2, translate(-12.0, 33.0).compose(rotate(0.4))).unwrap();
    let e = ed.document().vector_object_edit(layer, moved_g2).unwrap();
    ed.perform(e).unwrap();
    let before_reparent_t3 = cur(&ed).effective_placement(ItemId(3)).unwrap();

    let reparented = cur(&ed).move_items(&BTreeSet::from([ItemId(3)]), TreeTarget::RootIndex(0)).unwrap();
    affine_close(reparented.effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);
    let moved_back = reparented.move_items(&BTreeSet::from([ItemId(3)]), TreeTarget::InsideGroup { group: g1, index: 1 }).unwrap();
    affine_close(moved_back.effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);
    let moved_before = moved_back.move_items(&BTreeSet::from([ItemId(2)]), TreeTarget::Before(g1)).unwrap();
    let moved_after = moved_before.move_items(&BTreeSet::from([ItemId(2)]), TreeTarget::After(g1)).unwrap();
    affine_close(moved_after.effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);

    let with_clip = moved_after.set_item_clip(g1, Some(Arc::new((rect_geo(0., 0., 100., 100.), FillRule::NonZero)))).unwrap();
    assert!(!with_clip.can_ungroup(g1) && with_clip.ungroup_item(g1).is_err());
    let with_opacity = moved_after.set_group_opacity(g1, 0.5).unwrap();
    assert!(!with_opacity.can_ungroup(g1) && with_opacity.ungroup_item(g1).is_err());
    let with_steps = moved_after.set_item_steps(g1, Some(Arc::new(StepList {
        entries: Box::from([
            StepEntry::Contents { unknown: None },
            StepEntry::Map { op: Arc::new(StepOp::Affine(translate(5., 0.))), unknown: None },
        ]),
    }))).unwrap();
    assert!(!with_steps.can_ungroup(g1) && with_steps.ungroup_item(g1).is_err());
    assert!(moved_after.move_items(&BTreeSet::from([g2]), TreeTarget::InsideGroup { group: g1, index: 0 }).is_err());

    assert!(moved_after.can_ungroup(g1));
    let (ung1, kids1) = moved_after.ungroup_item(g1).unwrap();
    assert_eq!(kids1, vec![ItemId(1), ItemId(3)]);
    affine_close(ung1.effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);
    let (ung2, _) = ung1.ungroup_item(g2).unwrap();
    affine_close(ung2.effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);
    let e = ed.document().vector_object_edit(layer, ung2).unwrap();
    ed.perform(e).unwrap();

    assert!(ed.undo().unwrap());
    affine_close(cur(&ed).effective_placement(ItemId(3)).unwrap(), before_reparent_t3, 1e-9);
    assert!(ed.undo().unwrap());
    affine_close(cur(&ed).effective_placement(ItemId(3)).unwrap(), after_place_t3, 1e-9);
    assert!(ed.undo().unwrap());
    affine_close(cur(&ed).effective_placement(ItemId(3)).unwrap(), orig_t3, 1e-9);
}

#[test]
fn tree_finding5_group_and_ungroup_inside_cut_group_both_directions() {
    let sb = make_story("Cut", vec![], None).canonical_encode().unwrap();
    let rb = make_result_bytes(1.0);
    let body = make_balloon_body(1, [0., 0., 80., 50.], BalloonBodyKind::Ellipse);
    let balloon = make_balloon_path(1, body);
    let fb_linked = make_frame_box(
        80.0, 50.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.0) }]),
        None,
    );
    let t_linked = make_editable_text(2, 0, 1, fb_linked, &[1], translate(5., 7.));
    let fb_owned = make_frame_box(
        80.0, 50.0,
        Some(vec![Region {
            operands: Box::from([Operand::Owned { geometry: Arc::new(rect_geo(0., 0., 40., 20.)), rule: FillRule::NonZero, transform: Affine64::default() }]),
            padding: Padding::Disk(0.0),
        }]),
        None,
    );
    let t_owned = make_editable_text(3, 0, 1, fb_owned, &[], translate(10., 12.));

    let mut cut_group_text = GroupItem::new(ItemId(10));
    cut_group_text.clip = Some(Arc::new((rect_geo(-20., -20., 200., 200.), FillRule::NonZero)));
    cut_group_text.placement = translate(15., -8.);
    let mut inner_text_grp = GroupItem::new(ItemId(11));
    inner_text_grp.placement = translate(11., 4.).compose(rotate(0.25));
    let vo_text = build_vector(
        vec![
            Record::Path(balloon.clone()),
            Record::Group(cut_group_text),
            Record::Group(inner_text_grp),
            Record::Text(Box::new(t_linked.clone())),
            Record::Text(Box::new(t_owned)),
            Record::End,
            Record::End,
        ],
        vec![Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone()))],
    );
    let (vo_ung_t, _) = vo_text.ungroup_item(ItemId(11)).unwrap();
    let (vo_reg_t, inner_t2) = vo_ung_t.group_items(&BTreeSet::from([ItemId(2), ItemId(3)])).unwrap();
    assert!(vo_reg_t.can_ungroup(inner_t2));
    assert!(vo_reg_t.ungroup_item(inner_t2).is_ok());

    let mut cut_group_balloon = GroupItem::new(ItemId(20));
    cut_group_balloon.clip = Some(Arc::new((rect_geo(-10., -10., 160., 160.), FillRule::NonZero)));
    cut_group_balloon.placement = translate(8., 6.);
    let mut inner_b_grp = GroupItem::new(ItemId(21));
    inner_b_grp.placement = translate(14., -6.).compose(rotate(0.3));
    let vo_balloon = build_vector(
        vec![
            Record::Group(cut_group_balloon),
            Record::Group(inner_b_grp),
            Record::Path(balloon),
            Record::End,
            Record::End,
            Record::Text(Box::new(t_linked)),
        ],
        vec![Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))],
    );
    let (vo_ung_b, _) = vo_balloon.ungroup_item(ItemId(21)).unwrap();
    let (vo_reg_b, inner_b2) = vo_ung_b.group_items(&BTreeSet::from([ItemId(1)])).unwrap();
    assert!(vo_reg_b.can_ungroup(inner_b2));
    assert!(vo_reg_b.ungroup_item(inner_b2).is_ok());

    let bad_step = Arc::new(StepList {
        entries: Box::from([
            StepEntry::Contents { unknown: None },
            StepEntry::Map { op: Arc::new(StepOp::Affine(translate(3., 0.))), unknown: None },
        ]),
    });
    assert!(vo_reg_t.set_item_steps(inner_t2, Some(bad_step.clone())).is_err());
    assert!(vo_reg_b.set_item_steps(inner_b2, Some(bad_step)).is_err());
    assert!(vo_reg_t.set_item_clip(inner_t2, Some(Arc::new((rect_geo(0., 0., 50., 50.), FillRule::NonZero)))).is_err());
}

fn balloon_with_words(body: BalloonBody) -> VectorObject {
    let fb = make_frame_box(
        100.0, 60.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(4.0) }]),
        Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 2.0 }),
    );
    build_vector(
        vec![Record::Path(make_balloon_path(1, body)), Record::Text(Box::new(make_editable_text(2, 0, 1, fb, &[1], translate(5., 8.))))],
        vec![Slot::TextStory(Resource::from(make_story("Boom!", vec![], None).canonical_encode().unwrap())), Slot::TextResult(Resource::from(make_result_bytes(1.25)))],
    )
}

#[test]
fn large_balloons_turn_together_with_their_words() {
    for kind in [
        BalloonBodyKind::Ellipse,
        BalloonBodyKind::RoundedRect([8., 10., 6., 4.]),
        BalloonBodyKind::Cloud { reps: 10, depth: 0.2, phase: 0.0 },
        BalloonBodyKind::Drawn { geometry: Arc::new(rect_geo(612.5, 340.25, 1129.5, 641.25)), rule: FillRule::EvenOdd },
    ] {
        let mut body = make_balloon_body(1, [612.5, 340.25, 517., 301.], kind);
        (body.pin, body.scale) = ([640., 420.], 1.25);
        let balloon = balloon_with_words(body);
        let turned = |balloon: &VectorObject, turn: Affine64| {
            let turned = balloon.transform_items(&BTreeSet::from([ItemId(1)]), turn, true).unwrap();
            let [now, before] = [&turned, balloon].map(|object| object.effective_placement(ItemId(2)).unwrap());
            affine_close(now, turn.compose(before), 1e-9);
            assert!(turned.texts_to_lay_out(balloon).is_empty());
            turned
        };
        for angle in [-0.5, 0.5, 1.].map(|half| half * std::f64::consts::PI).into_iter().chain([0.7]) {
            turned(&balloon, translate(1730.5, 95.75).compose(rotate(angle)));
        }
        for quarter in [Affine64([0., -1., 1., 0., 0., 0.]), Affine64([0., 1., -1., 0., 0., 0.])] {
            let mut balloon = turned(&balloon, translate(50_000.3, -50_000.7));
            for _ in 0..20 { balloon = turned(&balloon, translate(50_640.3, -49_580.7).compose(quarter).compose(translate(-50_640.3, 49_580.7))); }
        }
    }
}

#[test]
fn moved_turned_flipped_and_pulled_balloons_stay_whole_with_upright_words() {
    let kinds = [
        BalloonBodyKind::Ellipse,
        BalloonBodyKind::RoundedRect([8., 10., 6., 4.]),
        BalloonBodyKind::Burst { reps: 8, depth: 0.25, phase: 0.1 },
        BalloonBodyKind::Cloud { reps: 10, depth: 0.2, phase: 0.0 },
        BalloonBodyKind::Wavy { reps: 6, depth: 0.15, phase: 0.2 },
        BalloonBodyKind::Drawn { geometry: Arc::new(rect_geo(0., 0., 40., 30.)), rule: FillRule::EvenOdd },
    ];
    for (idx, kind) in kinds.into_iter().enumerate() {
        let body = make_balloon_body(idx as u64 + 1, [10., 20., 80., 50.], kind);
        let (geo, _) = body.outline().unwrap();
        assert!(geo.subpaths().iter().all(|s| s.closed) && geo.anchor_count() >= 4);
    }

    let mut body = make_balloon_body(1, [0., 0., 100., 60.], BalloonBodyKind::RoundedRect([10., 10., 10., 10.]));
    body.scale = 1.25;
    let vo = balloon_with_words(body);

    let sim = translate(30., -15.).compose(rotate(0.4)).compose(scale_xy(1.2, 1.2));
    let moved = vo.transform_items(&BTreeSet::from([ItemId(1)]), sim, true).unwrap();
    assert!(moved.find(ItemId(1)).and_then(|p| moved.record(p)).and_then(Record::path).unwrap().balloon.is_some());
    affine_close(moved.effective_placement(ItemId(2)).unwrap(), sim.compose(translate(5., 8.)), 1e-9);

    let (grouped, gid) = moved.group_items(&BTreeSet::from([ItemId(1)])).unwrap();
    let moved_g = grouped.transform_items(&BTreeSet::from([gid]), translate(-10., 25.), true).unwrap();
    affine_close(moved_g.effective_placement(ItemId(2)).unwrap(), translate(-10., 25.).compose(sim).compose(translate(5., 8.)), 1e-9);

    let (grouped, gid) = vo.group_items(&BTreeSet::from([ItemId(1), ItemId(2)])).unwrap();
    let whole = |object: &VectorObject, pulled: bool| {
        let text = object.text_item(ItemId(2)).unwrap();
        let TextState::Editable { frame, result: Some(result), .. } = &text.state else { panic!("expected editable") };
        assert_eq!((text.links.as_ref(), result.fit, frame.fit.map(|f| f.mode)), (&[ItemId(1)][..], if pulled { 1. } else { 1.25 }, (!pulled).then_some(FitMode::Grow)));
        assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Linked { link: 0, part_key: 1 }));
        let bodies = &object.path_item(ItemId(1)).unwrap().balloon.as_ref().unwrap().bodies;
        assert_eq!(bodies.iter().map(|body| body.scale).collect::<Vec<_>>(), [if pulled { 1. } else { 1.25 }]);
    };
    for (affine, size) in [(scale_xy(-1., 1.), 1.), (scale_xy(1., -1.), 1.), (scale_xy(-2., 2.), 2.), (scale_xy(1.5, 0.8), 1.), (scale_xy(1., 3.), 1.), (scale_xy(-3., 1.2), 1.2), (scale_xy(0.4, -0.9), 0.9)] {
        for (before, ids) in [(&vo, vec![1]), (&vo, vec![1, 2]), (&grouped, vec![1]), (&grouped, vec![gid.0])] {
            let words = before.items_bounds(&BTreeSet::from([ItemId(2)])).unwrap();
            let after = before.transform_items(&ids.iter().copied().map(ItemId).collect(), affine, true).unwrap();
            whole(&after, !affine.is_similarity());
            let [a, b, c, d, x, y] = after.effective_placement(ItemId(2)).unwrap().0;
            affine_close(Affine64([a, b, c, d, 0., 0.]), scale_xy(size, size), 1e-9);
            let middle = [0.5 * (words[0] + words[2]), 0.5 * (words[1] + words[3])];
            let kept = [size * (middle[0] - 5.) + x, size * (middle[1] - 8.) + y];
            assert!((kept[0] - affine.map(middle)[0]).hypot(kept[1] - affine.map(middle)[1]) < 1e-6);
            if ids == [gid.0] { whole(&after.ungroup_item(gid).unwrap().0, !affine.is_similarity()); }
            assert_eq!(after.texts_to_lay_out(before), [ItemId(2)]);
            assert_eq!(after.slots().len(), before.slots().len(), "no layout is left behind");
        }
    }

    let caption = build_vector(
        vec![
            Record::Path(make_balloon_path(1, BalloonBody { scale: 1.25, ..make_balloon_body(1, [0., 0., 100., 60.], BalloonBodyKind::Ellipse) })),
            Record::Path(make_balloon_path(3, make_balloon_body(1, [300., 0., 100., 60.], BalloonBodyKind::Ellipse))),
            Record::Text(Box::new(make_editable_text(2, 0, 1, make_frame_box(
                100., 60.,
                Some(vec![Region { operands: Box::from([Operand::Linked { link: 1, part_key: 1 }]), padding: Padding::Disk(4.) }]),
                Some(FrameFit { mode: FitMode::Grow, min_ratio: 1., max_ratio: 2. }),
            ), &[3, 1], translate(5., 8.)))),
        ],
        vo.slots().to_vec(),
    );
    let beside = caption.transform_items(&BTreeSet::from([ItemId(3)]), scale_xy(1.5, 0.8), true).unwrap();
    for id in [1, 2] { assert_eq!(beside.record(beside.find(ItemId(id)).unwrap()), caption.record(caption.find(ItemId(id)).unwrap()), "a balloon that only stands in the table moves no words"); }
    assert!(beside.path_item(ItemId(3)).unwrap().balloon.is_some());

    for kind in [
        BalloonBodyKind::Drawn { geometry: Arc::new(rect_geo(0., 0., 1., 1.)), rule: FillRule::NonZero },
        BalloonBodyKind::Ellipse,
        BalloonBodyKind::RoundedRect([0.; 4]),
        BalloonBodyKind::Burst { reps: 8, depth: 0.3, phase: 0. },
    ] {
        let speck = build_vector(vec![Record::Path(make_balloon_path(1, make_balloon_body(1, [0., 0., 1., 1.], kind.clone())))], Vec::new());
        for (size, whole) in [(0.5, true), (1. / 1024., false)] {
            assert_eq!(speck.transform_items(&BTreeSet::from([ItemId(1)]), scale_xy(size, size), true).is_ok(), whole, "{kind:?} {size}");
            assert_eq!(speck.balloon_stays_whole(ItemId(1), scale_xy(size, size)), whole, "{kind:?} {size}");
        }
    }

    let shaped = vo.map_paths(&BTreeSet::from([ItemId(1)]), |p| {
        Ok(Some(PathItem { balloon: None, ..p.with_geometry(Arc::new(rect_geo(0., 0., 50., 50.))) }))
    }).unwrap().unwrap();
    let st = shaped.find(ItemId(2)).and_then(|p| shaped.record(p)).and_then(Record::text).unwrap();
    assert!(st.links.is_empty());
    assert!(vo.find(ItemId(1)).and_then(|p| vo.record(p)).and_then(Record::path).unwrap().balloon.is_some());
}

#[test]
fn fixing_the_size_of_a_grown_body_keeps_its_corners_and_its_pin() {
    let mut body = make_balloon_body(1, [20., 30., 100., 60.], BalloonBodyKind::RoundedRect([10., 14., 6., 2.]));
    (body.pin, body.scale, body.rotation) = ([20., 30.], 2., 0.4);
    let recipe = BalloonRecipe { next_key: 2, bodies: Box::from([body.clone()]), tails: Box::default() };
    let fixed = recipe.resize_body(1, baked_body_frame(&body)).unwrap().bodies[0].clone();
    assert_eq!((fixed.scale, fixed.kind.clone()), (1., BalloonBodyKind::RoundedRect([20., 28., 12., 4.])));
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
    assert!(near(fixed.pin, body.pin));
    let [before, after] = [&body, &fixed].map(|body| body.outline().unwrap().0);
    assert!(before.anchor_count() == after.anchor_count() && before.subpaths()[0].anchors().zip(after.subpaths()[0].anchors()).all(|(a, b)| near(a.point(), b.point())));
    let [x, y, w, h] = baked_body_frame(&body);
    let wider = recipe.resize_body(1, [x, y, 1.5 * w, h]).unwrap().bodies[0].clone();
    let from_middle = |body: &BalloonBody, [bx, by, bw, bh]: [f64; 4]| {
        let ([dx, dy], (sin, cos)) = ([body.pin[0] - bx - bw / 2., body.pin[1] - by - bh / 2.], body.rotation.sin_cos());
        [(cos * dx + sin * dy) / bw, (cos * dy - sin * dx) / bh]
    };
    assert!(near(from_middle(&wider, wider.frame), from_middle(&body, [x, y, w, h])), "the pin keeps its place in the shape");
}

#[test]
fn copies_subtrees_rebind_detach_refusals_and_cross_drawing_paste() {
    let sb = make_story("Copy", vec![], None).canonical_encode().unwrap();
    let rb = make_result_bytes(1.0);
    let img_a = test_img(10);
    let body = make_balloon_body(1, [0., 0., 60., 40.], BalloonBodyKind::Ellipse);
    let balloon = make_balloon_path(1, body);
    let fb = make_frame_box(
        60.0, 40.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.0) }]),
        None,
    );
    let mut text = make_editable_text(2, 0, 1, fb, &[1], translate(4., 6.));
    text.media = Box::from([2]);
    let mut grp = GroupItem::new(ItemId(3));
    grp.placement = translate(20., 30.);
    let vo = build_vector(
        vec![Record::Group(grp), Record::Path(balloon.clone()), Record::Text(Box::new(text)), Record::End],
        vec![Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone())), Slot::Image(img_a)],
    );

    let (fresh_both, copied_both) = vo.copy_items_into(&BTreeSet::from([ItemId(3)]), &vo, Some(translate(50., 0.))).unwrap();
    assert_eq!(fresh_both.len(), 1);
    let new_texts: Vec<_> = copied_both.records().filter_map(|(_, r)| r.text()).filter(|t| t.id != ItemId(2)).collect();
    assert_eq!(new_texts.len(), 1);
    assert_ne!(new_texts[0].links[0], ItemId(1));
    assert!(copied_both.contains(new_texts[0].links[0]));
    assert_eq!(new_texts[0].media.len(), 1);

    let (fresh_t, copied_t_only) = vo.copy_items_into(&BTreeSet::from([ItemId(2)]), &vo, None).unwrap();
    let new_tid = *fresh_t.iter().next().unwrap();
    let detached_t = copied_t_only.find(new_tid).and_then(|p| copied_t_only.record(p)).and_then(Record::text).unwrap();
    assert!(detached_t.links.is_empty());
    let TextState::Editable { frame, .. } = &detached_t.state else { panic!("expected editable") };
    assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Owned { .. }));

    assert!(vo.set_item_clip(ItemId(3), Some(Arc::new((rect_geo(0., 0., 90., 90.), FillRule::NonZero)))).is_err());
    let mut clipped_grp = GroupItem::new(ItemId(3));
    clipped_grp.placement = translate(20., 30.);
    clipped_grp.clip = Some(Arc::new((rect_geo(0., 0., 90., 90.), FillRule::NonZero)));
    let clipped_t = make_editable_text(2, 0, 1, make_frame_box(
        60.0, 40.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.0) }]),
        None,
    ), &[1], translate(4., 6.));
    let clipped_vo = build_vector(
        vec![Record::Group(clipped_grp), Record::Path(balloon.clone()), Record::Text(Box::new(clipped_t)), Record::End],
        vec![Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone()))],
    );
    assert!(clipped_vo.copy_items_into(&BTreeSet::from([ItemId(2)]), &clipped_vo, None).is_err());
    assert!(clipped_vo.copy_items_into(&BTreeSet::from([ItemId(1), ItemId(2)]), &clipped_vo, None).is_err());

    let mut cut_p_grp = GroupItem::new(ItemId(30));
    cut_p_grp.clip = Some(Arc::new((rect_geo(0., 0., 90., 90.), FillRule::NonZero)));
    let fb_b = make_frame_box(
        60.0, 40.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.0) }]),
        None,
    );
    let vo_cut_p = build_vector(
        vec![
            Record::Group(cut_p_grp),
            Record::Path(balloon),
            Record::End,
            Record::Text(Box::new(make_editable_text(31, 0, 1, fb_b, &[1], Affine64::default()))),
        ],
        vec![Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone()))],
    );
    assert!(vo_cut_p.copy_items_into(&BTreeSet::from([ItemId(1), ItemId(31)]), &vo_cut_p, None).is_err());

    let mut settled_t = make_editable_text(40, 0, 1, make_frame_box(20., 20., None, None), &[], Affine64::default());
    settled_t.state = TextState::Settled { playback: None };
    let vo_settled = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Text(Box::new(settled_t)),
            Record::Opaque(OpaqueRecord { kind: 25, id: 41, properties: Arc::from([]) }),
        ]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone()))]),
    );
    assert!(vo_settled.copy_items_into(&BTreeSet::from([ItemId(40)]), &vo_settled, None).is_err());
    assert!(vo_settled.copy_items_into(&BTreeSet::from([ItemId(41)]), &vo_settled, None).is_err());

    let shared_img_id = PortableId::random();
    let shared_tile_id = PortableId::random();
    let make_colliding_img = |fill: [u8; 4]| {
        let mut raw = (*crate::color::source::rgba8_source([4, 4], move |_, _| fill)).clone();
        for blob in raw.tiles.values_mut() { *blob = Arc::new(blob.alias(shared_tile_id)); }
        Image::with_id(shared_img_id, Arc::new(raw))
    };
    let img_dst = make_colliding_img([255, 0, 0, 255]);
    let img_src = make_colliding_img([0, 255, 0, 255]);
    let mut dst_t = make_editable_text(1, 0, 1, make_frame_box(40., 20., None, None), &[], Affine64::default());
    dst_t.media = Box::from([2]);
    let dst_vo = build_vector(
        vec![Record::Text(Box::new(dst_t))],
        vec![Slot::TextStory(Resource::from(sb.clone())), Slot::TextResult(Resource::from(rb.clone())), Slot::Image(img_dst)],
    );
    let mut src_t = make_editable_text(1, 0, 1, make_frame_box(40., 20., None, None), &[], translate(10., 0.));
    src_t.media = Box::from([2]);
    let src_vo = build_vector(
        vec![Record::Text(Box::new(src_t))],
        vec![Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb)), Slot::Image(img_src)],
    );
    let dst_doc = Document::new(PortableId::random(), 64, 64, DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = Editor::new(dst_doc);
    let (layer, e) = ed.document().create_vector_layer_edit("V", dst_vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let (paste_edit, pasted_ids) = ed.paste_vector_items_edit(&src_vo, &BTreeSet::from([ItemId(1)]), layer, None).unwrap();
    assert_eq!(pasted_ids.len(), 1);
    ed.perform(paste_edit).unwrap();
    let merged = ed.document().scene().vector_layer(layer).unwrap();
    let imgs: Vec<&Image> = merged.slots().iter().filter_map(|s| match s { Slot::Image(i) => Some(i), _ => None }).collect();
    assert_eq!(imgs.len(), 2);
    assert_ne!(imgs[0].id(), imgs[1].id());
    let cancel = AtomicBool::new(false);
    let cap = ed.capture(1, Default::default()).unwrap();
    let mut pkg = Vec::new();
    PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut pkg, &cancel).unwrap();
    let OpenOutcome::Candidate { artwork, .. } = open(ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg))).unwrap(), Default::default(), &cancel).unwrap() else { panic!("reopen") };
    assert!(Document::from_artwork(artwork).is_ok());
}

#[test]
fn limit_breaking_edits_preserve_object_and_counters() {
    let p = make_path(1, 0., 0., 10., 10.);
    let vo_max = VectorObject::from_records(vec![Record::Path(p.clone())]).with_next_item(u64::MAX);
    assert!(vo_max.group_items(&BTreeSet::from([ItemId(1)])).is_err());
    assert!(vo_max.copy_items_into(&BTreeSet::from([ItemId(1)]), &vo_max, None).is_err());
    assert_eq!(vo_max.next_item(), u64::MAX);

    let mut deep_recs = Vec::new();
    for i in 1..=64u64 { deep_recs.push(Record::Group(GroupItem::new(ItemId(i)))); }
    deep_recs.push(Record::Path(make_path(65, 0., 0., 10., 10.)));
    for _ in 0..64 { deep_recs.push(Record::End); }
    let vo_deep = VectorObject::from_records(deep_recs);
    let before_counter = vo_deep.next_item();
    assert!(vo_deep.group_items(&BTreeSet::from([ItemId(65)])).is_err());
    assert_eq!(vo_deep.next_item(), before_counter);

    let g_vo = VectorObject::from_records(vec![Record::Group(GroupItem::new(ItemId(1))), Record::Path(make_path(2, 0., 0., 5., 5.)), Record::End]);
    assert!(g_vo.set_group_opacity(ItemId(1), -0.1).is_err());
    assert!(g_vo.set_group_opacity(ItemId(1), 1.5).is_err());
    assert!(g_vo.set_group_opacity(ItemId(1), f64::NAN).is_err());
    assert!(g_vo.set_item_clip(ItemId(1), Some(Arc::new((open_line([0., 0.], [10., 0.]), FillRule::NonZero)))).is_err());

    let s_max_mark = make_story(
        "東京",
        vec![Span {
            mark: u64::MAX - 1,
            range: TextRange::new(0, 6),
            body: SpanBody::Reading(ReadingSpan {
                pairs: Box::from([
                    ReadingPair { base_len: 3, text: Arc::from("とう") },
                    ReadingPair { base_len: 3, text: Arc::from("きょう") },
                ]),
                layout: None, style: None, side: None, overhang: None,
            }),
        }],
        Some(u64::MAX),
    );
    assert!(s_max_mark.replace_range(3, 3, "X", None, &[]).is_err());
    assert_eq!(s_max_mark.next_mark, Some(u64::MAX));

    let s_plain = make_story("abc", vec![], Some(5));
    let huge = "x".repeat(MAX_STORY_TEXT + 1);
    assert!(s_plain.replace_range(0, 0, &huge, None, &[]).is_err());
    assert_eq!(s_plain.text.as_ref(), "abc");
    assert_eq!(s_plain.next_mark, Some(5));
}

#[test]
fn existing_path_commands_on_mixed_tree_and_path_only_layers() {
    let open_a = PathItem::new(ItemId(1), Arc::new(open_line([0., 0.], [20., 0.])), black_style());
    let open_b = PathItem::new(ItemId(2), Arc::new(open_line([20., 0.], [40., 0.])), black_style());
    let rect_c = make_path(3, 0., 20., 30., 30.);
    let rect_d = make_path(4, 60., 20., 30., 30.);
    let sb = make_story("Mix", vec![], None).canonical_encode().unwrap();
    let rb = make_result_bytes(1.0);
    let fb = make_frame_box(
        30.0, 30.0,
        Some(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 0 }]), padding: Padding::Disk(0.0) }]),
        None,
    );
    let text = make_editable_text(5, 0, 1, fb, &[3], translate(5., 25.));
    let mut grp = GroupItem::new(ItemId(6));
    grp.placement = translate(100., 0.);
    let in_grp = PathItem::new(ItemId(7), Arc::new(open_line([0., 0.], [15., 0.])), black_style());

    let mixed = build_vector(
        vec![
            Record::Path(open_a.clone()),
            Record::Path(open_b.clone()),
            Record::Text(Box::new(text)),
            Record::Path(rect_c.clone()),
            Record::Path(rect_d.clone()),
            Record::Group(grp),
            Record::Path(in_grp),
            Record::End,
        ],
        vec![Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))],
    );

    assert!(mixed.join_paths(&BTreeSet::from([ItemId(1), ItemId(7)]), 2.0).is_err());
    let (joined, jid) = mixed.join_paths(&BTreeSet::from([ItemId(1), ItemId(2)]), 2.0).unwrap().unwrap();
    assert_eq!(jid, ItemId(1));
    assert!(!joined.contains(ItemId(2)));

    assert!(mixed.compound_paths(&BTreeSet::from([ItemId(3), ItemId(7)])).is_err());
    let (comp, cid) = mixed.compound_paths(&BTreeSet::from([ItemId(3), ItemId(4)])).unwrap().unwrap();
    assert!(comp.find(ItemId(5)).and_then(|p| comp.record(p)).and_then(Record::text).unwrap().links.is_empty());
    let (rel, rel_ids) = comp.release_paths(&BTreeSet::from([cid])).unwrap().unwrap();
    assert_eq!(rel_ids.len(), 2);

    let split_cuts = BTreeMap::from([(ItemId(3), BTreeSet::from([AnchorRef { subpath: 0, anchor: 0 }, AnchorRef { subpath: 0, anchor: 2 }]))]);
    let (split_vo, split_ids) = mixed.split_paths(&split_cuts).unwrap().unwrap();
    assert_eq!(split_ids.len(), 2);
    assert!(split_vo.find(ItemId(5)).and_then(|p| split_vo.record(p)).and_then(Record::text).unwrap().links.is_empty());

    let mapped = mixed.map_paths(&BTreeSet::from([ItemId(3)]), |p| Ok(Some(p.reversed()?))).unwrap().unwrap();
    assert!(mapped.find(ItemId(5)).and_then(|p| mapped.record(p)).and_then(Record::text).unwrap().links.is_empty());

    let mut idx = VectorIndex::default();
    assert_eq!(idx.hit(&mixed, [15., 35.], 2.0), Some(ItemId(5)));
    assert_eq!(idx.hit(&mixed, [108., 0.], 2.0), Some(ItemId(7)));
    let in_rect = idx.within(&mixed, [-2., 18., 35., 55.]);
    assert!(in_rect.contains(&ItemId(3)) && in_rect.contains(&ItemId(5)));
    let pickable = mixed.pickable_topmost_items();
    assert!(pickable.contains(&ItemId(5)) && pickable.contains(&ItemId(6)) && !pickable.contains(&ItemId(7)));

    let arranged = mixed.arrange(&BTreeSet::from([ItemId(4)]), Arrange::Front);
    assert_eq!(arranged.records().next().and_then(|(_, r)| r.id()), Some(ItemId(4)));

    let eraser = Eraser { from: [15., 15.], to: [15., 55.], radius: 5.0 };
    let erased = mixed.erase_along(&mut idx, &[eraser], EraseMode::Touched).unwrap();
    assert!(erased.contains(ItemId(5)));
    assert!(erased.find(ItemId(5)).and_then(|p| erased.record(p)).and_then(Record::text).unwrap().links.is_empty());

    let select_layer = |ed: &mut Editor, h: crate::OccurrenceHandle| {
        let mut w = ed.document().working.clone();
        w.occurrence = Some(h);
        w.layer_selection = BTreeSet::from([h]);
        w.layer_anchor = Some(h);
        ed.perform(crate::Edit::Working(w)).unwrap();
    };
    let doc = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = Editor::new(doc);
    let (_, e1) = ed.document().create_vector_layer_edit("Base", rel, None, 0).unwrap();
    ed.perform(e1).unwrap();
    let (l2, e2) = ed.document().create_vector_layer_edit("Top", mixed.clone(), None, 0).unwrap();
    ed.perform(e2).unwrap();
    select_layer(&mut ed, l2);
    assert!(ed.document().vector_merge_down().is_some());

    let opaque_top = VectorObject::from_records(vec![Record::Opaque(OpaqueRecord { kind: 25, id: 1, properties: Arc::from([]) })]);
    let (l3, e3) = ed.document().create_vector_layer_edit("Opaque", opaque_top, None, 0).unwrap();
    ed.perform(e3).unwrap();
    select_layer(&mut ed, l3);
    assert!(ed.document().vector_merge_down().is_none());

    let plain_a = VectorObject::from_records(vec![Record::Path(open_a), Record::Path(open_b)]);
    let plain_b = VectorObject::from_records(vec![Record::Path(rect_c), Record::Path(rect_d)]);
    let (pj, _) = plain_a.join_paths(&BTreeSet::from([ItemId(1), ItemId(2)]), 2.0).unwrap().unwrap();
    assert_eq!(pj.path_count(), 1);
    let doc_plain = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed_p = Editor::new(doc_plain);
    let (_, ep1) = ed_p.document().create_vector_layer_edit("PA", plain_a, None, 0).unwrap();
    ed_p.perform(ep1).unwrap();
    let (lp2, ep2) = ed_p.document().create_vector_layer_edit("PB", plain_b, None, 0).unwrap();
    ed_p.perform(ep2).unwrap();
    select_layer(&mut ed_p, lp2);
    assert!(ed_p.document().vector_merge_down().is_some());
}

#[test]
fn story_plain_with_text_replace_text_and_box_or_ink_hit() {
    let empty_story = Story::plain(
        "",
        font("Sans"),
        plain_char(0, Some(18.0)),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    ).unwrap();
    assert_eq!(empty_story.text.as_ref(), "");
    assert!(empty_story.runs.is_empty());
    assert_eq!(empty_story.para_rows.len(), 1);
    roundtrip_story(&empty_story);

    let hi_story = Story::plain(
        "Hello\r\nWorld",
        font("Sans"),
        plain_char(0, Some(24.0)),
        ParagraphStyle { alignment: Some(TextAlign::Center), ..ParagraphStyle::default() },
        WritingMode::VerticalRl,
    ).unwrap();
    assert_eq!(hi_story.text.as_ref(), "Hello\nWorld");
    assert_eq!(hi_story.para_rows.len(), 2);
    assert_eq!(hi_story.writing, Some(WritingMode::VerticalRl));
    roundtrip_story(&hi_story);

    let empty_res = TextResult {
        consumed: TextRange::new(0, 0),
        faces: Box::default(),
        fragments: Box::default(),
        clusters: Box::default(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourceOutlines,
                composer: Arc::from(""),
                shaper: Arc::from(""),
                unicode: Arc::from(""),
                data_hash: None,
            },
            outlines: Box::default(),
            instances: Box::default(),
            ink: Box::default(),
            silhouette: Box::default(),
        },
        fit: 1.0,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let box_frame = Frame::box_frame(120.0, 40.0);
    let place = translate(30.0, 50.0);
    let (vo_empty, tid) = VectorObject::default()
        .with_text(&empty_story, &box_frame, &empty_res, &[], place)
        .unwrap();
    assert_eq!(vo_empty.slots().len(), 2);
    let mut idx = VectorIndex::default();
    assert_eq!(idx.hit(&vo_empty, [80.0, 70.0], 1.0), Some(tid));
    assert_eq!(idx.hit(&vo_empty, [10.0, 10.0], 1.0), None);

    let rot_place = translate(100.0, 100.0).compose(rotate(std::f64::consts::FRAC_PI_4));
    let vo_rot = vo_empty
        .replace_text(tid, &empty_story, &box_frame, &empty_res, &[], rot_place)
        .unwrap();
    assert_eq!(vo_rot.slots().len(), 2);
    let mid_rot = rot_place.map([60.0, 20.0]);
    let outside_rot = rot_place.map([60.0, -25.0]);
    assert_eq!(idx.hit(&vo_rot, mid_rot, 1.0), Some(tid));
    assert_eq!(idx.hit(&vo_rot, outside_rot, 1.0), None);

    let ink_outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([
                OutlineSegment::Line([160.0, 0.0]),
                OutlineSegment::Line([160.0, 20.0]),
                OutlineSegment::Line([0.0, 20.0]),
            ]),
        }]),
    };
    let ink_res = TextResult {
        consumed: TextRange::new(0, hi_story.text.len() as u64),
        faces: Box::default(),
        fragments: Box::default(),
        clusters: Box::default(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourceOutlines,
                composer: Arc::from(""),
                shaper: Arc::from(""),
                unicode: Arc::from(""),
                data_hash: None,
            },
            outlines: Box::from([ink_outline]),
            instances: Box::from([ResultInstance {
                outline: 0,
                glyph: None,
                cluster: None,
                transform: Affine64::default(),
            }]),
            ink: Box::from([ResultDraw::Shape {
                coverage: Box::from([CoverageRef::Instance(0)]),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                    paint: Paint::color(RgbColor::BLACK),
                    unknown: None,
                })])),
            }]),
            silhouette: Box::from([CoverageRef::Instance(0)]),
        },
        fit: 1.0,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let vo_ink = vo_empty
        .replace_text(tid, &hi_story, &box_frame, &ink_res, &[], place)
        .unwrap();
    assert_eq!(vo_ink.slots().len(), 2);
    assert_eq!(idx.hit(&vo_ink, [80.0, 85.0], 1.0), Some(tid));
    assert_eq!(idx.hit(&vo_ink, [180.0, 60.0], 1.0), Some(tid));
    assert_eq!(vo_ink.bounds(), Some([30.0, 50.0, 190.0, 70.0]));

    let bad_res = TextResult {
        consumed: TextRange::new(0, 999),
        ..ink_res
    };
    assert!(vo_ink.replace_text(tid, &hi_story, &box_frame, &bad_res, &[], place).is_err());
}

#[test]
fn ungroup_propagates_locked_and_refuses_locked_opaque_child() {
    let sb = make_story("Lock", vec![], None).canonical_encode().unwrap();
    let rb = make_result_bytes(1.0);
    let fb = make_frame_box(40., 20., None, None);
    let text = make_editable_text(3, 0, 1, fb, &[], Affine64::default());
    let mut locked_g = GroupItem::new(ItemId(1));
    locked_g.locked = true;
    let inner_g = GroupItem::new(ItemId(4));
    let vo = build_vector(
        vec![
            Record::Group(locked_g),
            Record::Path(make_path(2, 0., 0., 10., 10.)),
            Record::Text(Box::new(text)),
            Record::Group(inner_g),
            Record::Path(make_path(5, 20., 0., 10., 10.)),
            Record::End,
            Record::End,
        ],
        vec![Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))],
    );
    assert!(vo.can_ungroup(ItemId(1)));
    let (ungrouped, kids) = vo.ungroup_item(ItemId(1)).unwrap();
    assert_eq!(kids, vec![ItemId(2), ItemId(3), ItemId(4)]);
    assert!(ungrouped.find(ItemId(2)).and_then(|p| ungrouped.record(p)).and_then(Record::path).unwrap().locked);
    assert!(ungrouped.find(ItemId(3)).and_then(|p| ungrouped.record(p)).and_then(Record::text).unwrap().locked);
    assert!(ungrouped.find(ItemId(4)).and_then(|p| ungrouped.record(p)).and_then(Record::group).unwrap().locked);
    assert!(!ungrouped.find(ItemId(5)).and_then(|p| ungrouped.record(p)).and_then(Record::path).unwrap().locked);

    let mut locked_op = GroupItem::new(ItemId(10));
    locked_op.locked = true;
    let vo_op = VectorObject::from_records(vec![
        Record::Group(locked_op),
        Record::Opaque(OpaqueRecord { kind: 25, id: 11, properties: Arc::from([]) }),
        Record::End,
    ]);
    assert!(!vo_op.can_ungroup(ItemId(10)));
    assert!(vo_op.ungroup_item(ItemId(10)).is_err());
}

#[test]
fn large_selection_group_and_remove_runs_in_linear_time() {
    let count = 20_000u64;
    let geo = Arc::new(rect_geo(0., 0., 4., 4.));
    let style = black_style();
    let mut records = Vec::with_capacity(count as usize + 1);
    records.push(Record::Group(GroupItem::new(ItemId(1))));
    records.push(Record::End);
    let mut selected = BTreeSet::new();
    for i in 2..=(count + 1) {
        records.push(Record::Path(PathItem::new(ItemId(i), geo.clone(), style.clone())));
        selected.insert(ItemId(i));
    }
    let vo = VectorObject::from_records(records);
    let start = std::time::Instant::now();
    let (grouped, gid) = vo.group_items(&selected).unwrap();
    let removed = grouped.remove_items(&BTreeSet::from([gid])).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(removed.record_count(), 2);
    assert!(elapsed < std::time::Duration::from_secs(5), "linear rebuild_without took {elapsed:?}");
}

#[test]
fn patterned_balloon_bodies_follow_arc_length_frame_and_nonzero_rules() {
    use crate::authored::vector::region::{flatten_geometry, normalize_shape};
    let bounds_of = |geo: &PathGeometry, rule: FillRule| {
        let mut edge = 1u32;
        let flat = flatten_geometry(geo, rule, |p| p, 0.05, &mut edge);
        let rings = normalize_shape(&flat.rings, flat.rule);
        let b = rings.iter().flat_map(|r| r.points.iter()).fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |[x0, y0, x1, y1], &[x, y]| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]);
        (rings, b)
    };

    for kind in [
        BalloonBodyKind::Burst { reps: 10, depth: 0.0, phase: 0.0 },
        BalloonBodyKind::Cloud { reps: 10, depth: 0.0, phase: 0.0 },
        BalloonBodyKind::Wavy { reps: 10, depth: 0.0, phase: 0.0 },
    ] {
        let (geo, rule) = make_balloon_body(1, [0., 0., 200., 100.], kind).outline().unwrap();
        let (rings, _) = bounds_of(&geo, rule);
        assert_eq!(rings.len(), 1);
        assert!(rings[0].signed_area() > 10_000.0);
    }

    let cloud_10_1 = make_balloon_body(1, [0., 0., 1000., 100.], BalloonBodyKind::Cloud { reps: 20, depth: 0.9, phase: 0.0 });
    let (cg, cr) = cloud_10_1.outline().unwrap();
    let (crings, [cx0, cy0, cx1, cy1]) = bounds_of(&cg, cr);
    assert_eq!(crings.len(), 1);
    assert!(cx0 >= -0.5 && cx1 <= 1000.5 && cy0 >= -0.5 && cy1 <= 100.5, "10:1 cloud must stay inside frame: [{cx0}, {cy0}, {cx1}, {cy1}]");
    assert!(cy0 <= 1.0 && cy1 >= 99.0, "10:1 cloud must touch frame within 1%: y=[{cy0}, {cy1}]");

    let has_crossing = |rings: &[crate::authored::vector::region::Ring]| {
        let ccw = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let segs: Vec<([[f64; 2]; 2], [usize; 3])> = rings.iter().enumerate().flat_map(|(ri, r)| {
            let n = r.points.len();
            (0..n).map(move |i| ([r.points[i], r.points[(i + 1) % n]], [ri, i, n]))
        }).collect();
        for i in 0..segs.len() {
            let ([a, b], [r1, i1, n1]) = segs[i];
            for &([c, d], [r2, i2, _]) in &segs[i + 1..] {
                if r1 == r2 && (i2 == i1 + 1 || (i1 == 0 && i2 + 1 == n1)) { continue; }
                let (c1, c2, c3, c4) = (ccw(a, b, c), ccw(a, b, d), ccw(c, d, a), ccw(c, d, b));
                if c1 * c2 < 0.0 && c3 * c4 < 0.0 { return true; }
            }
        }
        false
    };

    for frame in [[0., 0., 100., 100.], [0., 0., 150., 50.]] {
        let wavy_extreme = make_balloon_body(1, frame, BalloonBodyKind::Wavy { reps: 3, depth: 0.99, phase: 0.0 });
        let (wg, wr) = wavy_extreme.outline().unwrap();
        assert_eq!(wr, FillRule::NonZero);
        let (wrings, [wx0, wy0, wx1, wy1]) = bounds_of(&wg, wr);
        assert!(!wrings.is_empty() && wrings.iter().all(|r| r.signed_area() > 0.0));
        assert!(!has_crossing(&wrings), "wavy n=3 d=0.99 nonzero output must have no crossings");
        let total_area: f64 = wrings.iter().map(|r| r.signed_area()).sum();
        assert!(total_area > 1000.0 && wx0 >= -0.5 && wx1 <= frame[2] + 0.5 && wy0 >= -0.5 && wy1 <= frame[3] + 0.5);
    }

    let wavy_cap = make_balloon_body(1, [0., 0., 150., 50.], BalloonBodyKind::Wavy { reps: 3, depth: 0.5, phase: 0.0 });
    let (wcg, wcr) = wavy_cap.outline().unwrap();
    let (wcrings, [wcx0, wcy0, wcx1, wcy1]) = bounds_of(&wcg, wcr);
    assert_eq!(wcrings.len(), 1);
    assert!(!has_crossing(&wcrings) && wcx0 >= -0.5 && wcx1 <= 150.5 && wcy0 >= -0.5 && wcy1 <= 50.5);

    let burst_3_1 = make_balloon_body(1, [0., 0., 300., 100.], BalloonBodyKind::Burst { reps: 16, depth: 0.25, phase: 0.0 });
    let (bg, br) = burst_3_1.outline().unwrap();
    let (brings, [bx0, by0, bx1, by1]) = bounds_of(&bg, br);
    assert_eq!(brings.len(), 1);
    assert!(bx0.abs() < 0.5 && (bx1 - 300.0).abs() < 0.5 && by0.abs() < 0.5 && (by1 - 100.0).abs() < 0.5);

    let cloud_n3_low = make_balloon_body(1, [0., 0., 1000., 100.], BalloonBodyKind::Cloud { reps: 3, depth: 0.2, phase: 0.0 }).outline().unwrap();
    let cloud_n3_high = make_balloon_body(1, [0., 0., 1000., 100.], BalloonBodyKind::Cloud { reps: 3, depth: 0.9, phase: 0.0 }).outline().unwrap();
    assert_ne!(cloud_n3_low.0, cloud_n3_high.0, "10:1 n=3 cloud at depth 0.2 and 0.9 must differ");
    let (_, [_, ly0, _, ly1]) = bounds_of(&cloud_n3_low.0, cloud_n3_low.1);
    let (_, [_, hy0, _, hy1]) = bounds_of(&cloud_n3_high.0, cloud_n3_high.1);
    assert!(ly0 >= -0.5 && ly1 <= 100.5 && hy0 >= -0.5 && hy1 <= 100.5);

    let huge_phase = 1e18_f64;
    let rem_phase = huge_phase.rem_euclid(std::f64::consts::TAU);
    let b_huge = make_balloon_body(1, [0., 0., 100., 100.], BalloonBodyKind::Burst { reps: 5, depth: 0.3, phase: huge_phase }).outline().unwrap();
    let b_rem = make_balloon_body(1, [0., 0., 100., 100.], BalloonBodyKind::Burst { reps: 5, depth: 0.3, phase: rem_phase }).outline().unwrap();
    let b_zero = make_balloon_body(1, [0., 0., 100., 100.], BalloonBodyKind::Burst { reps: 5, depth: 0.3, phase: 0.0 }).outline().unwrap();
    assert_eq!(b_huge.0, b_rem.0);
    assert_ne!(b_huge.0, b_zero.0);
    let b_neg = make_balloon_body(1, [0., 0., 100., 100.], BalloonBodyKind::Burst { reps: 5, depth: 0.3, phase: -1e-17 }).outline().unwrap();
    assert_eq!(b_neg.0, b_zero.0);

    let collapsed_burst = make_balloon_body(1, [0., 0., 100., 100.], BalloonBodyKind::Burst { reps: 3, depth: 0.99999, phase: 0.0 });
    assert!(collapsed_burst.outline().is_err(), "zero-area collapsed burst must be refused");
    let tiny_ellipse = make_balloon_body(1, [0., 0., 1e-4, 1e-4], BalloonBodyKind::Ellipse);
    assert!(tiny_ellipse.outline().is_err(), "zero-area tiny ellipse must be refused");
    let flat_drawn = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([50., 0.]), Anchor::corner([100., 0.])], true)]).unwrap();
    let collapsed_drawn = make_balloon_body(1, [0., 0., 100., 10.], BalloonBodyKind::Drawn { geometry: Arc::new(flat_drawn), rule: FillRule::NonZero });
    assert!(collapsed_drawn.outline().is_err(), "zero-area drawn body must be refused");
}

#[test]
fn a_slot_named_by_something_unknown_keeps_its_bytes_when_the_words_change() {
    let names_layout = Some(Arc::from([UnknownProperty { tag: tag_word(900, IGNORABLE | COPY_SAFE, ValueClass::Slots), value: Arc::from([1u8]) }]));
    let steps = || Some(Arc::new(StepList { entries: Box::from([StepEntry::Contents { unknown: names_layout.clone() }]) }));
    let story = make_story("Hi", vec![], None);
    for place in ["nowhere", "the text", "the steps of the text", "a paint of a path", "the steps of a group"] {
        let (mut path, mut group) = (make_path(1, 0., 0., 10., 10.), GroupItem::new(ItemId(3)));
        let mut text = make_editable_text(2, 0, 1, make_frame_box(60., 30., None, None), &[], translate(4., 6.));
        match place {
            "the text" => text.unknown = names_layout.clone(),
            "the steps of the text" => text.steps = steps(),
            "a paint of a path" => path.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: names_layout.clone() })])),
            "the steps of a group" => group.steps = steps(),
            _ => (),
        }
        let before = build_vector(
            vec![Record::Group(group), Record::Path(path), Record::End, Record::Text(Box::new(text))],
            vec![Slot::TextStory(Resource::from(story.canonical_encode().unwrap())), Slot::TextResult(Resource::from(make_result_bytes(1.)))],
        );
        let TextState::Editable { frame, result: Some(result), .. } = &before.text_item(ItemId(2)).unwrap().state else { panic!() };
        let mut result = (**result).clone();
        result.playback.stamp.composer = "next".into();
        let encoded = EncodedText::new(&story, frame, &result).unwrap();
        let update = TextUpdate { id: ItemId(2), story: None, frame: None, result: Arc::new(result), media: None, placement: None };
        let after = before.replace_texts(&[(update, encoded)], None).unwrap();
        assert_eq!(after.slots()[..2] == before.slots()[..2], place != "nowhere", "named by {place}");
        assert_eq!(after.slots().len(), if place == "nowhere" { 2 } else { 4 }, "named by {place}");
    }
}

#[test]
fn items_edited_in_place_are_the_redrawn_ones_of_a_layer_with_the_same_items() {
    let slots = || vec![
        Slot::TextStory(Resource::from(make_story("Hi", vec![], None).canonical_encode().unwrap())),
        Slot::TextResult(Resource::from(make_result_bytes(1.0))),
    ];
    let (first, second) = (make_path(1, 10., 20., 30., 15.), make_path(2, 80., 10., 20., 20.));
    let text = make_editable_text(3, 0, 1, make_frame_box(60., 30., None, None), &[], translate(15., 25.));
    let layer = build_vector(vec![Record::Path(first.clone()), Record::Path(second.clone()), Record::Text(Box::new(text.clone()))], slots());
    let edited = |after: &VectorObject| layer.items_edited_in_place(after).map(|items| items.into_iter().map(|id| id.0).collect::<Vec<_>>());
    let of = |id: u64| BTreeSet::from([ItemId(id)]);

    assert_eq!(edited(&layer.clone()), Some(vec![]));
    assert_eq!(edited(&layer.transform_items(&of(2), translate(5., 0.), true).unwrap()), Some(vec![2]));
    let placed = layer.place_item(ItemId(3), translate(40., 25.)).unwrap();
    assert_eq!(edited(&placed), Some(vec![3]));
    assert_eq!(edited(&placed.transform_items(&of(1), translate(0., 9.), true).unwrap()), Some(vec![1, 3]));

    let mut hidden = second.clone();
    hidden.hidden = true;
    assert_eq!(edited(&build_vector(vec![Record::Path(first), Record::Path(hidden), Record::Text(Box::new(text))], slots())), None, "an item that disappears leaves its place in the stack");
    assert_eq!(edited(&layer.arrange(&of(1), Arrange::Back)), None, "another order changes what covers what");
    assert_eq!(edited(&layer.group_items(&BTreeSet::from([ItemId(1), ItemId(2)])).unwrap().0), None);
    assert_eq!(edited(&layer.insert_back(vec![Record::Path(make_path(9, 0., 0., 5., 5.))])), None);
    assert_eq!(edited(&layer.with_transform(translate(1., 0.)).unwrap()), None);
}
