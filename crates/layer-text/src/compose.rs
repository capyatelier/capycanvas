use crate::analyze::{
    Paragraph, analyze_paragraph, build_char_style_lookup, story_paragraph_bounds,
};
use crate::api::{
    ComposeError, ComposeInput, FontSource, GlyphPresentation, Outcome, Query,
    SubstitutionConsent, Work, check_supported,
};
use crate::breaks::flow_story;
use crate::fonts::{FontSession, PreflightOutcome};
use crate::outlines::OutlineCache;
use crate::place::assemble_proposal;
use crate::shape::{ShapeOutcome, ShapedParagraph, UnitKind, shape_paragraph};
use layer_core::authored::text::{
    FontDescriptor, SpanBody, Story, Tag4, TreatmentReplacement, WritingMode,
};
use parley_engine::{Analysis, Analyzer};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, VecDeque};

const DEFAULT_PARA_CACHE_LIMIT: usize = 256;

#[derive(Clone)]
struct CachedParagraph {
    para: Paragraph,
    shaped: ShapedParagraph,
}

fn hash_blob(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

fn hash_char_with_fonts(
    h: &mut Sha256,
    story: &Story,
    ci: usize,
    font_bytes: &[Vec<u8>],
    char_bytes: &[Vec<u8>],
) {
    h.update((ci as u64).to_le_bytes());
    if let Some(cb) = char_bytes.get(ci) {
        hash_blob(h, cb);
    }
    if let Some(c) = story.chars.get(ci) {
        if let Some(fb) = font_bytes.get(c.face as usize) {
            hash_blob(h, fb);
        }
        if let Some(si) = &c.stand_in
            && let Some(fb) = font_bytes.get(si.face as usize)
        {
            hash_blob(h, fb);
        }
    }
}

#[inline]
fn shift_offset(off: usize, delta: isize) -> usize {
    off.wrapping_add_signed(delta)
}

fn rebase_cached_paragraph(
    entry: &CachedParagraph,
    new_p_idx: usize,
    new_p_start: usize,
) -> (Paragraph, ShapedParagraph) {
    let mut para = entry.para.clone();
    let mut shaped = entry.shaped.clone();
    let delta = new_p_start as isize - para.story_start as isize;
    para.index = new_p_idx;
    shaped.para_index = new_p_idx;
    if delta != 0 {
        para.story_start = shift_offset(para.story_start, delta);
        para.story_end = shift_offset(para.story_end, delta);
        for s in &mut para.scalars {
            s.story_start = shift_offset(s.story_start, delta);
            s.story_end = shift_offset(s.story_end, delta);
        }
        for dc in &mut shaped.display {
            dc.story_start = shift_offset(dc.story_start, delta);
            dc.story_end = shift_offset(dc.story_end, delta);
        }
        for u in &mut shaped.units {
            u.story_start = shift_offset(u.story_start, delta);
            u.story_end = shift_offset(u.story_end, delta);
            for stop in &mut u.internal_stops {
                *stop = shift_offset(*stop, delta);
            }
            if let UnitKind::Combined(comb) = &mut u.kind {
                for sub in &mut comb.sub_units {
                    sub.story_start = shift_offset(sub.story_start, delta);
                    sub.story_end = shift_offset(sub.story_end, delta);
                }
                for (stop, _) in &mut comb.stop_x_offsets {
                    *stop = shift_offset(*stop, delta);
                }
            }
        }
        for rp in &mut shaped.annotations.reading_pairs {
            rp.base_start = shift_offset(rp.base_start, delta);
            rp.base_end = shift_offset(rp.base_end, delta);
        }
    }
    (para, shaped)
}

pub struct ComposerState {
    analyzer: Analyzer,
    analysis: Analysis,
    font_session: FontSession,
    outline_cache: OutlineCache,
    para_cache: HashMap<[u8; 32], CachedParagraph>,
    para_lru: VecDeque<[u8; 32]>,
    para_cache_limit: usize,
    last_inventory_version: u64,
    #[cfg(test)]
    last_shaped_paragraphs: usize,
}

impl Default for ComposerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ComposerState {
    pub fn new() -> Self {
        Self {
            analyzer: Analyzer::new(),
            analysis: Analysis::new(),
            font_session: FontSession::new(),
            outline_cache: OutlineCache::new(),
            para_cache: HashMap::new(),
            para_lru: VecDeque::new(),
            para_cache_limit: DEFAULT_PARA_CACHE_LIMIT,
            last_inventory_version: 0,
            #[cfg(test)]
            last_shaped_paragraphs: 0,
        }
    }

    #[cfg(test)]
    pub fn last_shaped_paragraphs(&self) -> usize {
        self.last_shaped_paragraphs
    }

    pub fn clear_caches(&mut self) {
        self.font_session.clear();
        self.outline_cache.clear();
        self.para_cache.clear();
        self.para_lru.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn paragraph_cache_key(
        story: &Story,
        p_start: usize,
        p_end: usize,
        para_style: usize,
        insertion_style: usize,
        runs: &[(usize, usize, usize)],
        font_bytes: &[Vec<u8>],
        char_bytes: &[Vec<u8>],
        para_bytes: &[Vec<u8>],
        inventory_version: u64,
        consent: SubstitutionConsent,
    ) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(inventory_version.to_le_bytes());
        h.update([consent as u8, story.writing.unwrap_or(WritingMode::HorizontalTb) as u8]);
        hash_blob(&mut h, story.text[p_start..p_end].as_bytes());
        h.update((para_style as u64).to_le_bytes());
        hash_blob(&mut h, &para_bytes[para_style]);
        hash_char_with_fonts(&mut h, story, insertion_style, font_bytes, char_bytes);

        let first_run = runs.partition_point(|&(_, end, _)| end <= p_start);
        for &(rs, re, ci) in &runs[first_run..] {
            if rs >= p_end {
                break;
            }
            h.update(((rs.max(p_start) - p_start) as u64).to_le_bytes());
            h.update(((re.min(p_end) - p_start) as u64).to_le_bytes());
            hash_char_with_fonts(&mut h, story, ci, font_bytes, char_bytes);
        }
        h.update([0xff]);

        for (span_index, sp) in story.spans.iter().enumerate() {
            let s = sp.range.start as usize;
            let e = s.saturating_add(sp.range.len as usize);
            if e <= p_start || s >= p_end {
                continue;
            }
            h.update((span_index as u64).to_le_bytes());
            h.update(sp.mark.to_le_bytes());
            h.update((s.saturating_sub(p_start) as u64).to_le_bytes());
            h.update((p_start.saturating_sub(s) as u64).to_le_bytes());
            h.update((e.min(p_end).saturating_sub(p_start) as u64).to_le_bytes());
            h.update((e.saturating_sub(p_end) as u64).to_le_bytes());
            let (kind, body_bytes) = Story::encode_span_body(&sp.body);
            h.update([kind]);
            hash_blob(&mut h, &body_bytes);
            match &sp.body {
                SpanBody::Treatment(t) => {
                    if let Some(TreatmentReplacement::Glyph { face, .. }) = t.replacement
                        && let Some(fb) = font_bytes.get(face as usize)
                    {
                        hash_blob(&mut h, fb);
                    }
                }
                SpanBody::Reading(r) => {
                    if let Some(si) = r.style {
                        hash_char_with_fonts(&mut h, story, si as usize, font_bytes, char_bytes);
                    }
                }
                _ => {}
            }
        }
        h.finalize().into()
    }

    fn insert_para_cache(&mut self, key: [u8; 32], entry: CachedParagraph) {
        if self.para_cache.contains_key(&key) {
            return;
        }
        if self.para_lru.len() >= self.para_cache_limit
            && let Some(evict) = self.para_lru.pop_front()
        {
            self.para_cache.remove(&evict);
        }
        self.para_lru.push_back(key);
        self.para_cache.insert(key, entry);
    }

    pub fn compose(
        &mut self,
        input: &ComposeInput,
        fonts: &dyn FontSource,
        work: &mut Work<'_>,
    ) -> Outcome {
        if work.is_cancelled() {
            return Outcome::Cancelled;
        }
        if let Err(err) = check_supported(&input.story, &input.frame) {
            return Outcome::Failed(err);
        }

        let probe_q = Query {
            descriptor: input
                .story
                .fonts
                .first()
                .cloned()
                .unwrap_or_else(|| FontDescriptor::new(vec!["sans-serif".into()])),
            axes: Vec::new(),
            language: "und".to_string(),
            script: Tag4(*b"Zyyy"),
            sequence: String::new(),
            presentation: GlyphPresentation::Text,
            allow_fallback: true,
            require_verified: false,
        };
        let inv_ver = fonts.candidates(&probe_q).inventory_version;
        if inv_ver != self.last_inventory_version {
            self.para_cache.clear();
            self.para_lru.clear();
            self.font_session.clear_lookup_cache();
            self.last_inventory_version = inv_ver;
        }

        match self
            .font_session
            .preflight_story(&input.story, fonts, input.consent)
        {
            Ok(PreflightOutcome::Ready) => {}
            Ok(PreflightOutcome::Pending(tickets)) => return Outcome::NeedAssets(tickets),
            Ok(PreflightOutcome::NeedChoice(reasons)) => return Outcome::NeedChoice(reasons),
            Err(err) => return Outcome::Failed(err),
        }

        let bounds = story_paragraph_bounds(&input.story.text);
        if input.story.para_rows.len() != bounds.len() {
            return Outcome::Failed(ComposeError::InvalidStory(
                "Paragraph row count does not match LFs",
            ));
        }
        let runs = match build_char_style_lookup(&input.story) {
            Ok(r) => r,
            Err(err) => return Outcome::Failed(err),
        };

        let can_cache = input.previous.is_none();
        let [font_bytes, char_bytes, para_bytes] = if can_cache {
            input.story.encoded_style_tables()
        } else {
            Default::default()
        };

        let mut paragraphs: Vec<Paragraph> = Vec::with_capacity(bounds.len());
        let mut shaped: Vec<ShapedParagraph> = Vec::with_capacity(bounds.len());
        let mut pending = BTreeSet::new();
        let mut choices = Vec::new();
        #[cfg(test)]
        let mut shaped_count = 0usize;

        for (p_idx, &(p_start, p_end)) in bounds.iter().enumerate() {
            if work.is_cancelled() {
                return Outcome::Cancelled;
            }
            let (p_style_u64, ins_style_u64) = input.story.para_rows[p_idx];
            let Some(para_style) = usize::try_from(p_style_u64)
                .ok()
                .filter(|&i| i < input.story.paragraphs.len())
            else {
                return Outcome::Failed(ComposeError::InvalidStory(
                    "Paragraph style index out of bounds",
                ));
            };
            let Some(insertion_style) = usize::try_from(ins_style_u64)
                .ok()
                .filter(|&i| i < input.story.chars.len())
            else {
                return Outcome::Failed(ComposeError::InvalidStory(
                    "Insertion char style index out of bounds",
                ));
            };

            let cache_key = can_cache.then(|| {
                Self::paragraph_cache_key(
                    &input.story,
                    p_start,
                    p_end,
                    para_style,
                    insertion_style,
                    &runs,
                    &font_bytes,
                    &char_bytes,
                    &para_bytes,
                    inv_ver,
                    input.consent,
                )
            });

            if let Some(key) = cache_key
                && let Some(hit) = self.para_cache.get(&key)
            {
                if let Err(err) = work.charge_scalars(hit.shaped.display.len() as u64) {
                    return Outcome::Failed(err);
                }
                let (para, sp) = rebase_cached_paragraph(hit, p_idx, p_start);
                paragraphs.push(para);
                shaped.push(sp);
                continue;
            }

            let para = analyze_paragraph(
                &input.story,
                p_idx,
                p_start,
                p_end,
                para_style,
                insertion_style,
                &runs,
                &mut self.analyzer,
                &mut self.analysis,
            );
            if work.is_cancelled() {
                return Outcome::Cancelled;
            }

            #[cfg(test)]
            {
                shaped_count += 1;
            }

            match shape_paragraph(
                &input.story,
                &para,
                1.0,
                fonts,
                &mut self.font_session,
                input.previous.as_deref(),
                input.consent,
                work,
            ) {
                Ok(ShapeOutcome::Ready(sp)) => {
                    if let Some(key) = cache_key {
                        self.insert_para_cache(
                            key,
                            CachedParagraph {
                                para: para.clone(),
                                shaped: sp.clone(),
                            },
                        );
                    }
                    paragraphs.push(para);
                    shaped.push(sp);
                }
                Ok(ShapeOutcome::Pending(tickets)) => {
                    for t in tickets {
                        pending.insert(t);
                    }
                }
                Ok(ShapeOutcome::NeedChoice(reasons)) => choices.extend(reasons),
                Ok(ShapeOutcome::Cancelled) => return Outcome::Cancelled,
                Err(err) => return Outcome::Failed(err),
            }
        }

        #[cfg(test)]
        {
            self.last_shaped_paragraphs = shaped_count;
        }

        if !pending.is_empty() {
            return Outcome::NeedAssets(pending.into_iter().collect());
        }
        if !choices.is_empty() {
            return Outcome::NeedChoice(choices);
        }
        if work.is_cancelled() {
            return Outcome::Cancelled;
        }

        let flow = match flow_story(
            &input.story,
            &input.frame,
            input.placement,
            &paragraphs,
            &shaped,
            &mut self.outline_cache,
            work,
        ) {
            Ok(f) => f,
            Err(err) => return Outcome::Failed(err),
        };
        if work.is_cancelled() {
            return Outcome::Cancelled;
        }

        match assemble_proposal(
            &input.story,
            &paragraphs,
            &shaped,
            flow,
            &mut self.outline_cache,
        ) {
            Ok(proposal) => Outcome::Ready(Box::new(proposal)),
            Err(err) => Outcome::Failed(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Candidates, Composer, FaceKey, FontOrigin, Load};
    use crate::fonts::MemoryFontSource;
    use layer_core::authored::text::{CharStyle, Frame, Length, ParagraphStyle, Span, TreatmentSpan};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingFontSource {
        inner: MemoryFontSource,
        candidate_calls: AtomicUsize,
    }

    impl FontSource for CountingFontSource {
        fn candidates(&self, query: &Query) -> Candidates {
            self.candidate_calls.fetch_add(1, Ordering::Relaxed);
            self.inner.candidates(query)
        }

        fn load(&self, key: FaceKey) -> Load {
            self.inner.load(key)
        }
    }

    fn test_story(paragraphs: &[&str], family: &str, lang: &str) -> Story {
        let text = paragraphs.join("\n");
        let desc = FontDescriptor::new(vec![Arc::from(family)]);
        let cs = CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from(lang)),
            ..CharStyle::new(0)
        };
        let para_rows = vec![(0u64, 0u64); paragraphs.len()];
        let runs = if text.is_empty() {
            Vec::new()
        } else {
            vec![(text.len() as u64, 0u64)]
        };
        Story {
            text: Arc::from(text),
            fonts: vec![desc].into(),
            chars: vec![cs].into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: runs.into(),
            para_rows: para_rows.into(),
            spans: Vec::new().into(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: Some(1),
        }
    }

    fn load_kit_font(rel: &str) -> Arc<[u8]> {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../layer-ui-kit/fonts")
            .join(rel);
        Arc::from(std::fs::read(path).expect("kit font readable"))
    }

    #[test]
    fn typing_one_letter_in_ten_paragraphs_shapes_only_one_paragraph() {
        let latin = load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf");
        let mut fonts = MemoryFontSource::new();
        fonts.add_font_bytes(latin, 0, Some("adwaita-sans"), FontOrigin::Library, true);

        let base_paras: Vec<String> = (0..10)
            .map(|i| format!("Paragraph {i} contains sixty words when repeated across ten distinct blocks of readable prose for typing speed."))
            .collect();
        let refs: Vec<&str> = base_paras.iter().map(String::as_str).collect();
        let story0 = test_story(&refs, "Adwaita Sans", "en");
        let frame = Arc::new(Frame::box_frame(420.0, 2000.0));

        let mut composer = Composer::new();
        let Outcome::Ready(_) = composer.compose(
            &ComposeInput::new(Arc::new(story0), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("initial compose failed");
        };
        assert_eq!(composer.last_shaped_paragraphs(), 10);

        let mut last_edited = base_paras.clone();
        last_edited[9].push('x');
        let last_refs: Vec<&str> = last_edited.iter().map(String::as_str).collect();
        let story_last = Arc::new(test_story(&last_refs, "Adwaita Sans", "en"));
        let Outcome::Ready(cached_last) = composer.compose(
            &ComposeInput::new(Arc::clone(&story_last), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("last-para compose failed");
        };
        assert_eq!(composer.last_shaped_paragraphs(), 1);
        let Outcome::Ready(fresh_last) = Composer::new().compose(
            &ComposeInput::new(story_last, Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("fresh last-para compose failed");
        };
        assert_eq!(
            crate::encode_text_result(&cached_last.result),
            crate::encode_text_result(&fresh_last.result),
        );

        let mut first_edited = base_paras.clone();
        first_edited[0].push('z');
        let first_refs: Vec<&str> = first_edited.iter().map(String::as_str).collect();
        let mut story_first = test_story(&first_refs, "Adwaita Sans", "en");
        let p5_off = story_first.text.find("Paragraph 5").unwrap() as u64;
        story_first.spans = vec![Span {
            mark: 1,
            range: layer_core::authored::text::TextRange::new(p5_off, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                offset: Some([Length::px(2.0), Length::px(-1.0)]),
                ..TreatmentSpan::default()
            })),
        }]
        .into();
        let story_first = Arc::new(story_first);

        let mut story_first_base = test_story(&refs, "Adwaita Sans", "en");
        let p5_base_off = story_first_base.text.find("Paragraph 5").unwrap() as u64;
        story_first_base.spans = vec![Span {
            mark: 1,
            range: layer_core::authored::text::TextRange::new(p5_base_off, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                offset: Some([Length::px(2.0), Length::px(-1.0)]),
                ..TreatmentSpan::default()
            })),
        }]
        .into();
        let mut comp_span = Composer::new();
        let Outcome::Ready(_) = comp_span.compose(
            &ComposeInput::new(Arc::new(story_first_base), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("span base compose failed");
        };
        assert_eq!(comp_span.last_shaped_paragraphs(), 10);

        let Outcome::Ready(cached_first) = comp_span.compose(
            &ComposeInput::new(Arc::clone(&story_first), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("first-para compose failed");
        };
        assert_eq!(comp_span.last_shaped_paragraphs(), 1);
        let Outcome::Ready(fresh_first) = Composer::new().compose(
            &ComposeInput::new(story_first, Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("fresh first-para compose failed");
        };
        assert_eq!(
            crate::encode_text_result(&cached_first.result),
            crate::encode_text_result(&fresh_first.result),
        );
    }

    #[test]
    fn japanese_fallback_looks_up_candidates_per_font_and_script_not_per_letter() {
        let latin = load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf");
        let cjk = load_kit_font("noto-sans-cjk/NotoSansCJK-VF-Subset.otf");
        let mut inner = MemoryFontSource::new();
        inner.add_font_bytes(latin, 0, Some("adwaita-sans"), FontOrigin::Library, false);
        inner.add_font_bytes(cjk, 0, Some("noto-sans-cjk"), FontOrigin::Library, true);
        let counting = CountingFontSource {
            inner,
            candidate_calls: AtomicUsize::new(0),
        };

        let ja_para = "これは日本語の長い文章です。漢字とひらがなとカタカナが混ざった六十語くらいの段落を書いて、文字ごとにフォント候補を探さないことを確認します。さらに続けて文字数を増やし、五十文字以上でもスクリプトごとに一度しか候補を引かないことを確かめます。";
        let story = Arc::new(test_story(&[ja_para], "Adwaita Sans", "ja"));
        let frame = Arc::new(Frame::box_frame(420.0, 1000.0));
        let mut composer = Composer::new();
        let Outcome::Ready(_) = composer.compose(
            &ComposeInput::new(story, frame),
            &counting,
            &mut Work::default(),
        ) else {
            panic!("ja compose failed");
        };
        let calls = counting.candidate_calls.load(Ordering::Relaxed);
        assert!(
            calls <= 16,
            "expected candidates() once per font and script, got {calls} for {} chars",
            ja_para.chars().count()
        );
    }

    #[test]
    fn rebasing_cached_paragraph_preserves_reading_upright_emphasis_tab_and_pair_kern() {
        use layer_core::authored::text::{
            Emphasis, EmphasisKind, EmphasisSide, PairSpan, ReadingPair, ReadingSpan, TextRange,
            UprightMode, UprightSpan,
        };

        let latin = load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf");
        let cjk = load_kit_font("noto-sans-cjk/NotoSansCJK-VF-Subset.otf");
        let mut fonts = MemoryFontSource::new();
        fonts.add_font_bytes(cjk, 0, Some("noto-sans-cjk"), FontOrigin::Library, true);
        fonts.add_font_bytes(latin, 0, Some("adwaita-sans"), FontOrigin::Library, false);

        let build = |p0: &str| -> Arc<Story> {
            let p4 = "漢字12\tAB";
            let paras = [p0, "第二段落", "第三段落", "第四段落", p4, "第六段落"];
            let text = paras.join("\n");
            let p4_start = text.find(p4).unwrap();
            let kanji_len = "漢字".len();
            let digits_start = p4_start + kanji_len;
            let ab_start = text.find("AB").unwrap();

            let desc = FontDescriptor::new(vec![Arc::from("Noto Sans CJK")]);
            let plain_cs = CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ja")),
                ..CharStyle::new(0)
            };
            let emph_cs = CharStyle {
                emphasis: Some(Emphasis {
                    kind: EmphasisKind::Dot,
                    side: EmphasisSide::Auto,
                }),
                ..plain_cs.clone()
            };
            let para_style = ParagraphStyle {
                upright_numbers: Some((2, true)),
                ..ParagraphStyle::default()
            };

            let runs = vec![
                (p4_start as u64, 0u64),
                (p4.len() as u64, 1u64),
                ((text.len() - (p4_start + p4.len())) as u64, 0u64),
            ];
            let spans = vec![
                Span {
                    mark: 1,
                    range: TextRange::new(p4_start as u64, kanji_len as u64),
                    body: SpanBody::Reading(ReadingSpan {
                        pairs: vec![
                            ReadingPair {
                                base_len: "漢".len() as u64,
                                text: Arc::from("かん"),
                            },
                            ReadingPair {
                                base_len: "字".len() as u64,
                                text: Arc::from("じ"),
                            },
                        ]
                        .into(),
                        layout: None,
                        style: None,
                        side: None,
                        overhang: None,
                    }),
                },
                Span {
                    mark: 2,
                    range: TextRange::new(digits_start as u64, 2),
                    body: SpanBody::Upright(UprightSpan {
                        mode: UprightMode::Combine,
                    }),
                },
                Span {
                    mark: 3,
                    range: TextRange::new(ab_start as u64, 2),
                    body: SpanBody::Pair(PairSpan {
                        seam: 1,
                        kern: Some(Length::em(0.25)),
                    }),
                },
            ];

            Arc::new(Story {
                text: Arc::from(text),
                fonts: vec![desc].into(),
                chars: vec![plain_cs, emph_cs].into(),
                paragraphs: vec![para_style].into(),
                runs: runs.into(),
                para_rows: vec![(0, 0); paras.len()].into(),
                spans: spans.into(),
                writing: Some(WritingMode::VerticalRl),
                next_mark: Some(4),
            })
        };

        let frame = Arc::new(Frame::box_frame(400.0, 400.0));
        let mut composer = Composer::new();
        let Outcome::Ready(_) = composer.compose(
            &ComposeInput::new(build("第一段落"), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("initial vertical compose failed");
        };
        assert_eq!(composer.last_shaped_paragraphs(), 6);

        let edited = build("第一段落あ");
        let Outcome::Ready(cached) = composer.compose(
            &ComposeInput::new(Arc::clone(&edited), Arc::clone(&frame)),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("edited vertical compose failed");
        };
        assert_eq!(composer.last_shaped_paragraphs(), 1);

        let Outcome::Ready(fresh) = Composer::new().compose(
            &ComposeInput::new(edited, frame),
            &fonts,
            &mut Work::default(),
        ) else {
            panic!("fresh vertical compose failed");
        };
        assert_eq!(
            crate::encode_text_result(&cached.result),
            crate::encode_text_result(&fresh.result),
        );
    }
}
