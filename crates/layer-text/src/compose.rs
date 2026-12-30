use crate::analyze::{
    Paragraph, analyze_paragraph, build_char_style_lookup, story_paragraph_bounds,
};
use crate::annotations::resolve_reading_style;
use crate::api::{
    AssetTicket, ChoiceReason, ComposeError, ComposeInput, FontSource, GlyphPresentation, Outcome,
    Query, SubstitutionConsent, Work, check_supported,
};
use crate::area::AreaCache;
use crate::breaks::{FlowLayout, ParaMetrics, flow_story_opts, prepare_para_metrics};
use crate::display::ResolvedOrientation;
use crate::fonts::{FontSession, InstantiatedFace, PreflightOutcome};
use crate::metrics::face_line_metrics;
use crate::outlines::OutlineCache;
use crate::paint::paints_differ;
use crate::place::{AsmSink, assemble_proposal};
use crate::result_wire::encode_style_bytes;
use crate::treat::cell_size;
use crate::shape::{ShapeOutcome, ShapedParagraph, UnitKind, shape_paragraph};
use layer_core::authored::text::{
    CharStyle, FitMode, FontDescriptor, FrameFit, LineBreaks, Span, SpanBody, Story, Tag4,
    TreatmentReplacement, WritingMode, canon_f64,
};
use parley_engine::{Analysis, Analyzer};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::Arc;

type ShapedBatch = (Vec<Paragraph>, Vec<ShapedParagraph>, Vec<Option<[u64; 2]>>);

const MAX_CACHED_STORY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct FastHash(u64, u64);

impl FastHash {
    pub(crate) const fn new() -> Self {
        Self(0x243f_6a88_85a3_08d3, 0x1319_8a2e_0370_7344)
    }

    #[inline]
    pub(crate) fn u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(27);
        self.1 = (self.1 ^ v.wrapping_add(0x94d0_49bb_1331_11eb)).wrapping_mul(0xbf58_476d_1ce4_e5b9).rotate_left(31);
    }

    #[inline]
    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        let (chunks, rem) = b.as_chunks::<8>();
        for &c in chunks { self.u64(u64::from_le_bytes(c)); }
        if !rem.is_empty() {
            let mut tail = [0u8; 8];
            tail[..rem.len()].copy_from_slice(rem);
            self.u64(u64::from_le_bytes(tail));
        }
    }

    #[inline]
    pub(crate) fn finish(self) -> [u64; 2] {
        let mix = |mut x: u64| {
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        };
        [mix(self.0 ^ self.1.rotate_left(17)), mix(self.1 ^ self.0.rotate_left(41))]
    }
}

struct StyleKeys {
    tables: [Vec<Vec<u8>>; 3],
    char_place_hashes: Vec<[u64; 2]>,
}

struct CacheEntry<V> {
    value: V,
    last_gen: u64,
}

pub(crate) struct LayoutCache<K, V> {
    entries: HashMap<K, CacheEntry<V>>,
    generation: u64,
}

impl<K, V> Default for LayoutCache<K, V> {
    fn default() -> Self {
        Self { entries: HashMap::new(), generation: 0 }
    }
}

impl<K: Eq + Hash, V> LayoutCache<K, V> {
    pub(crate) fn clear(&mut self) { self.entries.clear(); }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let next = self.generation + 1;
        let entry = self.entries.get_mut(key)?;
        entry.last_gen = next;
        Some(&entry.value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        let next = self.generation + 1;
        self.entries.insert(key, CacheEntry { value, last_gen: next });
    }

    pub(crate) fn finish_pass(&mut self) {
        self.generation += 1;
        let keep_from = self.generation.saturating_sub(1);
        self.entries.retain(|_, e| e.last_gen >= keep_from);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize { self.entries.len() }
}

#[derive(Clone)]
struct CachedParagraph {
    para: Paragraph,
    shaped: ShapedParagraph,
    has_auto_opsz: bool,
    sizes_hash: u64,
}

fn shaped_has_auto_opsz(sp: &ShapedParagraph) -> bool {
    let f = |opt: &Option<Arc<InstantiatedFace>>| opt.as_ref().is_some_and(|i| i.auto_opsz);
    f(&sp.insertion_face)
        || sp.units.iter().any(|u| {
            f(&u.face) || matches!(&u.kind, UnitKind::Combined(c) if c.sub_units.iter().any(|su| f(&su.face)))
        })
        || sp.annotations.emphasis_by_style.values().any(|e| f(&e.unit.face))
        || sp.annotations.reading_pairs.iter().any(|rp| rp.units.iter().any(|u| f(&u.face)))
}

fn hash_blob(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

fn hash_place_char(c: &CharStyle) -> [u64; 2] {
    let mut h = FastHash::new();
    h.u64(c.size.map_or(0, |v| canon_f64(v).to_bits()));
    h.u64(
        u64::from(c.size.is_some())
            | (u64::from(c.decoration.unwrap_or(0)) << 8)
            | (u64::from(c.overlap.map_or(255, |o| o as u8)) << 16)
            | (u64::from(c.underline_side.map_or(255, |u| u as u8)) << 24),
    );
    match &c.paint {
        None => h.u64(0),
        Some(p) => { h.u64(1); h.bytes(&encode_style_bytes(p)); }
    }
    h.finish()
}

#[allow(clippy::too_many_arguments)]
fn hash_char_with_fonts(
    h: &mut Sha256,
    ah: &mut FastHash,
    sh: &mut FastHash,
    story: &Story,
    ci: usize,
    keys: &StyleKeys,
    shrink: f64,
    seen_sizes: &mut Vec<u64>,
) {
    let [font_bytes, char_bytes, _] = &keys.tables;
    h.update((ci as u64).to_le_bytes());
    if let Some(cb) = char_bytes.get(ci) { hash_blob(h, cb); }
    if let Some(&ph) = keys.char_place_hashes.get(ci) { ah.u64(ph[0]); ah.u64(ph[1]); }
    let Some(c) = story.chars.get(ci) else { return; };
    let base = c.size.unwrap_or(16.0) * shrink;
    let face_sz = c.stand_in.as_deref().map_or(base, |si| base * si.size_ratio);
    sh.u64(base.to_bits());
    let mut rank = |v: f64| -> u32 {
        let b = v.to_bits();
        seen_sizes.iter().position(|&x| x == b).unwrap_or_else(|| { seen_sizes.push(b); seen_sizes.len() - 1 }) as u32
    };
    h.update(rank(base).to_le_bytes());
    h.update(rank(face_sz).to_le_bytes());
    if let Some(fb) = font_bytes.get(c.face as usize) { hash_blob(h, fb); }
    if let Some(si) = &c.stand_in && let Some(fb) = font_bytes.get(si.face as usize) { hash_blob(h, fb); }
}

#[inline]
fn shift_offset(off: usize, delta: isize) -> usize {
    off.wrapping_add_signed(delta)
}

fn rebase_para(para: &mut Paragraph, new_p_idx: usize, new_p_start: usize) -> isize {
    let delta = new_p_start as isize - para.story_start as isize;
    para.index = new_p_idx;
    if delta != 0 {
        para.story_start = shift_offset(para.story_start, delta);
        para.story_end = shift_offset(para.story_end, delta);
        for s in &mut para.scalars {
            s.story_start = shift_offset(s.story_start, delta);
            s.story_end = shift_offset(s.story_end, delta);
        }
    }
    delta
}

#[inline]
fn scale_size(base: f64, old_base: f64, old_face: f64, st: &CharStyle) -> (f64, f64) {
    let face = if old_face != old_base {
        st.stand_in.as_deref().map_or(base, |si| base * si.size_ratio)
    } else {
        base
    };
    (base, face)
}

fn rescale_cached_paragraph(
    story: &Story,
    shrink: f64,
    para: &Paragraph,
    shaped: &mut ShapedParagraph,
    rescale_sizes: bool,
) {
    if rescale_sizes {
        let ins_st = &story.chars[para.insertion_style];
        let ins_base = ins_st.size.unwrap_or(16.0) * shrink;
        shaped.insertion_base_size = ins_base;
        shaped.insertion_face_size = ins_st.stand_in.as_deref().map_or(ins_base, |si| ins_base * si.size_ratio);
        for u in &mut shaped.units {
            if let UnitKind::Combined(comb) = &mut u.kind {
                let em = cell_size(story, u.story_start, u.story_end) * shrink;
                for su in &mut comb.sub_units {
                    let st = &story.chars[su.first_char_style];
                    (su.base_size, su.face_size) = scale_size(st.size.unwrap_or(16.0) * shrink, su.base_size, su.face_size, st);
                    if su.is_missing {
                        (su.h_advance_px, su.h_ascent_px, su.h_descent_px) =
                            (su.base_size * 0.6 * su.scale_x, su.base_size * 0.8 * su.scale_y, su.base_size * 0.2 * su.scale_y);
                    } else if let Some(ref inst) = su.face {
                        let upem = f64::from(inst.instance.units_per_em().max(1));
                        let raw_adv: i64 = su.glyphs.iter().map(|g| i64::from(g.x_advance)).sum();
                        let sc = if su.reduced_small_cap { 0.75 } else { 1.0 };
                        su.h_advance_px = (raw_adv as f64 / upem) * su.face_size * su.width_ratio * su.scale_x * sc;
                        let fm = face_line_metrics(Some(inst), su.face_size, su.scale_x, su.scale_y, WritingMode::HorizontalTb, ResolvedOrientation::Horizontal);
                        (su.h_ascent_px, su.h_descent_px) = (fm.ascent, fm.descent);
                    }
                }
                comb.layout_metrics(em, u.story_start, u.story_end);
                (u.base_size, u.face_size) = (em, em);
            } else {
                let st = &story.chars[u.first_char_style];
                (u.base_size, u.face_size) = scale_size(st.size.unwrap_or(16.0) * shrink, u.base_size, u.face_size, st);
            }
        }
        for (&c_idx, emph) in &mut shaped.annotations.emphasis_by_style {
            let st = &story.chars[c_idx];
            let mark_size = (st.size.unwrap_or(16.0) * shrink * 0.5).max(1.0);
            let u_base = (mark_size / shrink.max(1e-6)) * shrink;
            emph.mark_size = mark_size;
            (emph.unit.base_size, emph.unit.face_size) = scale_size(u_base, emph.unit.base_size, emph.unit.face_size, st);
        }
    }

    if !shaped.annotations.reading_pairs.is_empty() {
        let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
        for rp in &mut shaped.annotations.reading_pairs {
            let explicit = story.spans.iter().find_map(|sp| match &sp.body {
                SpanBody::Reading(r) if sp.mark == rp.mark => r.style,
                _ => None,
            });
            if let Ok(reading_style) = resolve_reading_style(story, para, explicit, rp.base_start, rp.base_end, rp.layout) {
                rp.reading_style = reading_style;
                if rescale_sizes {
                    let reading_em = rp.reading_style.size.unwrap_or(16.0) * shrink;
                    for ru in &mut rp.units {
                        (ru.base_size, ru.face_size) = scale_size(reading_em, ru.base_size, ru.face_size, &rp.reading_style);
                    }
                    rp.refresh_metrics(writing, shrink);
                }
            }
        }
    }
}

fn rebase_cached_paragraph(
    entry: &CachedParagraph,
    new_p_idx: usize,
    new_p_start: usize,
    story: &Story,
    shrink: f64,
    rescale_sizes: bool,
) -> (Paragraph, ShapedParagraph) {
    let mut para = entry.para.clone();
    let mut shaped = entry.shaped.clone();
    let delta = rebase_para(&mut para, new_p_idx, new_p_start);
    shaped.para_index = new_p_idx;
    if delta != 0 {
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
    if rescale_sizes || !shaped.annotations.reading_pairs.is_empty() {
        rescale_cached_paragraph(story, shrink, &para, &mut shaped, rescale_sizes);
    }
    (para, shaped)
}

pub struct ComposerState {
    analyzer: Analyzer,
    analysis: Analysis,
    font_session: FontSession,
    outline_cache: OutlineCache,
    area_cache: AreaCache,
    asm_cache: LayoutCache<[u64; 2], Arc<AsmSink>>,
    para_cache: LayoutCache<[u8; 32], CachedParagraph>,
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
            area_cache: AreaCache::default(),
            asm_cache: LayoutCache::default(),
            para_cache: LayoutCache::default(),
            last_inventory_version: 0,
            #[cfg(test)]
            last_shaped_paragraphs: 0,
        }
    }

    #[cfg(test)]
    pub fn last_shaped_paragraphs(&self) -> usize {
        self.last_shaped_paragraphs
    }

    #[cfg(test)]
    pub fn cache_lens(&self) -> (usize, usize) {
        (self.para_cache.len(), self.asm_cache.len())
    }

    #[cfg(test)]
    pub fn outline_cache_faces(&self) -> usize {
        self.outline_cache.face_count()
    }

    pub fn clear_caches(&mut self) {
        self.font_session.clear();
        self.outline_cache.clear();
        self.area_cache.clear();
        self.asm_cache.clear();
        self.para_cache.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn paragraph_cache_keys(
        story: &Story,
        p_start: usize,
        p_end: usize,
        para_style: usize,
        insertion_style: usize,
        runs: &[(usize, usize, usize)],
        keys: &StyleKeys,
        inventory_version: u64,
        consent: SubstitutionConsent,
        shrink: f64,
    ) -> ([u8; 32], [u64; 2], u64) {
        let Story { text, fonts: _, chars: _, paragraphs, runs: _, para_rows: _, spans, writing, next_mark: _ } = story;
        let mut h = Sha256::new();
        let mut ah = FastHash::new();
        let mut sh = FastHash::new();
        let mut seen_sizes = Vec::new();
        let shrink_bits = canon_f64(shrink).to_bits();
        ah.u64(shrink_bits);
        sh.u64(shrink_bits);

        h.update(inventory_version.to_le_bytes());
        h.update([consent as u8, writing.unwrap_or(WritingMode::HorizontalTb) as u8]);
        hash_blob(&mut h, text[p_start..p_end].as_bytes());
        h.update((para_style as u64).to_le_bytes());
        hash_blob(&mut h, &keys.tables[2][para_style]);
        let ps = &paragraphs[para_style];
        ah.u64(
            u64::from(ps.mixed_sizes.map_or(255, |m| m as u8))
                | (u64::from(ps.punctuation_width.map_or(255, |p| p as u8)) << 8),
        );
        hash_char_with_fonts(&mut h, &mut ah, &mut sh, story, insertion_style, keys, shrink, &mut seen_sizes);

        let first_run = runs.partition_point(|&(_, end, _)| end <= p_start);
        let mut before = None;
        for &(rs, re, ci) in &runs[first_run..] {
            if rs >= p_end {
                break;
            }
            let style = story.chars.get(ci);
            h.update([u8::from(before.zip(style).is_some_and(|(a, b)| paints_differ(a, b)))]);
            before = style;
            h.update(((rs.max(p_start) - p_start) as u64).to_le_bytes());
            h.update(((re.min(p_end) - p_start) as u64).to_le_bytes());
            hash_char_with_fonts(&mut h, &mut ah, &mut sh, story, ci, keys, shrink, &mut seen_sizes);
        }
        h.update([0xff]);

        for (span_index, Span { mark, range, body }) in spans.iter().enumerate() {
            let s = range.start as usize;
            let e = s.saturating_add(range.len as usize);
            if e <= p_start || s >= p_end {
                continue;
            }
            h.update((span_index as u64).to_le_bytes());
            h.update(mark.to_le_bytes());
            h.update((s.saturating_sub(p_start) as u64).to_le_bytes());
            h.update((p_start.saturating_sub(s) as u64).to_le_bytes());
            h.update((e.min(p_end).saturating_sub(p_start) as u64).to_le_bytes());
            h.update((e.saturating_sub(p_end) as u64).to_le_bytes());
            let (kind, body_bytes) = Story::encode_span_body(body);
            h.update([kind]);
            hash_blob(&mut h, &body_bytes);
            match body {
                SpanBody::Treatment(t) => {
                    if let Some(TreatmentReplacement::Glyph { face, .. }) = t.replacement
                        && let Some(fb) = keys.tables[0].get(face as usize)
                    {
                        hash_blob(&mut h, fb);
                    }
                }
                SpanBody::Reading(r) => {
                    if let Some(si) = r.style {
                        hash_char_with_fonts(&mut h, &mut ah, &mut sh, story, si as usize, keys, shrink, &mut seen_sizes);
                    }
                }
                SpanBody::Pair(_) | SpanBody::Pen(_) | SpanBody::Fit(_) | SpanBody::Upright(_) => {}
            }
        }
        let para_key: [u8; 32] = h.finalize().into();
        ah.bytes(&para_key);
        (para_key, ah.finish(), sh.finish()[0])
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_all(
        &mut self,
        input: &ComposeInput,
        bounds: &[(usize, usize)],
        runs: &[(usize, usize, usize)],
        style_keys: Option<&StyleKeys>,
        inv_ver: u64,
        shrink: f64,
        cached_paras: Option<&[Paragraph]>,
        fonts: &dyn FontSource,
        work: &mut Work<'_>,
    ) -> Result<ShapedBatch, Outcome> {
        let mut paragraphs: Vec<Paragraph> = Vec::with_capacity(bounds.len());
        let mut shaped: Vec<ShapedParagraph> = Vec::with_capacity(bounds.len());
        let mut para_keys: Vec<Option<[u64; 2]>> = Vec::with_capacity(bounds.len());
        let mut pending: BTreeSet<AssetTicket> = BTreeSet::new();
        let mut choices: Vec<ChoiceReason> = Vec::new();
        #[cfg(test)]
        let mut shaped_count = 0usize;

        for (p_idx, &(p_start, p_end)) in bounds.iter().enumerate() {
            if work.is_cancelled() {
                return Err(Outcome::Cancelled);
            }
            let (p_style_u64, ins_style_u64) = input.story.para_rows[p_idx];
            let Some(para_style) = usize::try_from(p_style_u64)
                .ok()
                .filter(|&i| i < input.story.paragraphs.len())
            else {
                return Err(Outcome::Failed(ComposeError::InvalidStory(
                    "Paragraph style index out of bounds",
                )));
            };
            let Some(insertion_style) = usize::try_from(ins_style_u64)
                .ok()
                .filter(|&i| i < input.story.chars.len())
            else {
                return Err(Outcome::Failed(ComposeError::InvalidStory(
                    "Insertion char style index out of bounds",
                )));
            };

            let cache_keys = style_keys.map(|sk| {
                Self::paragraph_cache_keys(
                    &input.story,
                    p_start,
                    p_end,
                    para_style,
                    insertion_style,
                    runs,
                    sk,
                    inv_ver,
                    input.consent,
                    shrink,
                )
            });

            let mut reused_para: Option<Paragraph> = None;
            if let Some((key, asm_key, sizes_hash)) = cache_keys
                && let Some(hit) = self.para_cache.get(&key)
            {
                let sizes_same = hit.sizes_hash == sizes_hash;
                if !hit.has_auto_opsz || sizes_same {
                    if let Err(err) = work.charge_scalars(hit.shaped.display.len() as u64) {
                        return Err(Outcome::Failed(err));
                    }
                    let (para, sp) =
                        rebase_cached_paragraph(hit, p_idx, p_start, &input.story, shrink, !sizes_same);
                    paragraphs.push(para);
                    shaped.push(sp);
                    para_keys.push(Some(asm_key));
                    continue;
                }
                let mut para = hit.para.clone();
                rebase_para(&mut para, p_idx, p_start);
                reused_para = Some(para);
            }

            let para = if let Some(existing) = reused_para.or_else(|| cached_paras.and_then(|ps| ps.get(p_idx)).cloned()) {
                existing
            } else {
                analyze_paragraph(
                    &input.story,
                    p_idx,
                    p_start,
                    p_end,
                    para_style,
                    insertion_style,
                    runs,
                    &mut self.analyzer,
                    &mut self.analysis,
                )
            };
            if work.is_cancelled() {
                return Err(Outcome::Cancelled);
            }

            #[cfg(test)]
            {
                shaped_count += 1;
            }

            match shape_paragraph(
                &input.story,
                &para,
                shrink,
                fonts,
                &mut self.font_session,
                input.previous.as_deref(),
                input.consent,
                work,
            ) {
                Ok(ShapeOutcome::Ready(sp)) => {
                    if let Some((key, _, sizes_hash)) = cache_keys {
                        let has_auto_opsz = shaped_has_auto_opsz(&sp);
                        self.para_cache.insert(
                            key,
                            CachedParagraph {
                                para: para.clone(),
                                shaped: sp.clone(),
                                has_auto_opsz,
                                sizes_hash,
                            },
                        );
                    }
                    paragraphs.push(para);
                    shaped.push(sp);
                    para_keys.push(cache_keys.map(|(_, asm_key, _)| asm_key));
                }
                Ok(ShapeOutcome::Pending(tickets)) => {
                    for t in tickets {
                        pending.insert(t);
                    }
                }
                Ok(ShapeOutcome::NeedChoice(reasons)) => choices.extend(reasons),
                Ok(ShapeOutcome::Cancelled) => return Err(Outcome::Cancelled),
                Err(err) => return Err(Outcome::Failed(err)),
            }
        }

        #[cfg(test)]
        {
            self.last_shaped_paragraphs = shaped_count;
        }

        if !pending.is_empty() {
            return Err(Outcome::NeedAssets(pending.into_iter().collect()));
        }
        if !choices.is_empty() {
            return Err(Outcome::NeedChoice(choices));
        }
        if work.is_cancelled() {
            return Err(Outcome::Cancelled);
        }
        Ok((paragraphs, shaped, para_keys))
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
            self.asm_cache.clear();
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

        let style_keys = (input.previous.is_none() && input.story.text.len() <= MAX_CACHED_STORY_BYTES)
            .then(|| StyleKeys {
                tables: input.story.shaping_style_tables(),
                char_place_hashes: input.story.chars.iter().map(hash_place_char).collect(),
            });
        let fit = input.frame.fit.unwrap_or(FrameFit {
            mode: FitMode::Fixed,
            min_ratio: 1.0,
            max_ratio: 1.0,
        });
        let story_len = input.story.text.len();
        let has_even_area = input.frame.kind == layer_core::authored::text::FrameKind::Area
            && input.story.paragraphs.iter().any(|p| p.breaks == Some(LineBreaks::Even));

        let (paragraphs, shaped, para_keys, flow, fit_ratio) = match fit.mode {
            FitMode::Fixed => {
                let (paragraphs, shaped, para_keys) = match self.shape_all(
                    input, &bounds, &runs, style_keys.as_ref(), inv_ver, 1.0, None, fonts, work,
                ) {
                    Ok(v) => v,
                    Err(out) => return out,
                };
                let mut flow = match flow_story_opts(
                    &input.story, &input.frame, input.placement, input.area_sources.as_deref(),
                    None, true, true, has_even_area, &paragraphs, &shaped, None, Some(&mut self.area_cache),
                    &mut self.outline_cache, work,
                ) {
                    Ok(f) => f,
                    Err(err) => return Outcome::Failed(err),
                };
                if has_even_area && flow.consumed_end < story_len {
                    let plain = match flow_story_opts(
                        &input.story, &input.frame, input.placement, input.area_sources.as_deref(),
                        None, true, true, false, &paragraphs, &shaped, None, Some(&mut self.area_cache),
                        &mut self.outline_cache, work,
                    ) {
                        Ok(f) => f,
                        Err(err) => return Outcome::Failed(err),
                    };
                    if plain.consumed_end > flow.consumed_end {
                        flow = plain;
                    }
                }
                (paragraphs, shaped, para_keys, flow, 1.0)
            }
            FitMode::Shrink => {
                let max_r = canon_f64(fit.max_ratio);
                let min_r = canon_f64(fit.min_ratio);
                let has_even = input.story.paragraphs.iter().any(|p| p.breaks == Some(LineBreaks::Even));
                let (paragraphs, max_shaped, max_keys) = match self.shape_all(
                    input, &bounds, &runs, style_keys.as_ref(), inv_ver, max_r, None, fonts, work,
                ) {
                    Ok(v) => v,
                    Err(out) => return out,
                };
                type ShrinkFitResult = Result<(f64, Vec<ShapedParagraph>, Vec<Option<[u64; 2]>>, FlowLayout), Outcome>;
                let mut min_shaped_cache: Option<Vec<ShapedParagraph>> = None;
                let run_shrink = |this: &mut Self, avoid: bool, min_cache: &mut Option<Vec<ShapedParagraph>>, w: &mut Work<'_>| -> ShrinkFitResult {
                    let run_flow = |s: &[ShapedParagraph], allow_em: bool, bal: bool, ac: &mut AreaCache, oc: &mut OutlineCache, w: &mut Work<'_>| {
                        flow_story_opts(
                            &input.story, &input.frame, input.placement, input.area_sources.as_deref(),
                            None, allow_em, bal, avoid, &paragraphs, s, None, Some(ac), oc, w,
                        ).map_err(Outcome::Failed)
                    };
                    let max_flow = run_flow(&max_shaped, false, !has_even, &mut this.area_cache, &mut this.outline_cache, w)?;
                    let (win_r, win_shaped, win_keys, mut win_flow, win_em) = if max_flow.consumed_end == story_len {
                        (max_r, max_shaped.clone(), max_keys.clone(), max_flow, false)
                    } else {
                        let min_shaped = match min_cache {
                            Some(cached) => cached.clone(),
                            None => {
                                let (_, s, _) = this.shape_all(
                                    input, &bounds, &runs, None, inv_ver, min_r, Some(&paragraphs), fonts, w,
                                )?;
                                *min_cache = Some(s.clone());
                                s
                            }
                        };
                        let min_flow = run_flow(&min_shaped, false, false, &mut this.area_cache, &mut this.outline_cache, w)?;
                        let search_shrink = |this: &mut Self, mut lo: f64, mut hi: f64, mut best: (f64, Vec<ShapedParagraph>, FlowLayout), allow_em: bool, w: &mut Work<'_>| -> Result<(f64, Vec<ShapedParagraph>, FlowLayout), Outcome> {
                            for _ in 0..12 {
                                if w.is_cancelled() {
                                    return Err(Outcome::Cancelled);
                                }
                                if hi - lo <= 1e-3 * hi.max(1.0) {
                                    break;
                                }
                                let mid = canon_f64(0.5 * (lo + hi)).clamp(min_r, max_r);
                                let (_, mid_shaped, _) = this.shape_all(
                                    input, &bounds, &runs, None, inv_ver, mid, Some(&paragraphs), fonts, w,
                                )?;
                                let mid_flow = flow_story_opts(
                                    &input.story, &input.frame, input.placement, input.area_sources.as_deref(),
                                    None, allow_em, false, avoid, &paragraphs, &mid_shaped, None, Some(&mut this.area_cache),
                                    &mut this.outline_cache, w,
                                ).map_err(Outcome::Failed)?;
                                if mid_flow.consumed_end == story_len {
                                    lo = mid;
                                    best = (mid, mid_shaped, mid_flow);
                                } else {
                                    hi = mid;
                                }
                            }
                            Ok(best)
                        };
                        if min_flow.consumed_end == story_len {
                            let (r, s, f) = search_shrink(this, min_r, max_r, (min_r, min_shaped, min_flow), false, w)?;
                            (r, s, Vec::new(), f, false)
                        } else {
                            let max_em = run_flow(&max_shaped, true, false, &mut this.area_cache, &mut this.outline_cache, w)?;
                            if max_em.consumed_end == story_len {
                                (max_r, max_shaped.clone(), max_keys.clone(), max_em, true)
                            } else {
                                let min_em = run_flow(&min_shaped, true, false, &mut this.area_cache, &mut this.outline_cache, w)?;
                                if min_em.consumed_end == story_len {
                                    let (r, s, f) = search_shrink(this, min_r, max_r, (min_r, min_shaped, min_em), true, w)?;
                                    (r, s, Vec::new(), f, true)
                                } else {
                                    (min_r, min_shaped, Vec::new(), min_em, true)
                                }
                            }
                        }
                    };
                    if has_even {
                        win_flow = run_flow(&win_shaped, win_em, true, &mut this.area_cache, &mut this.outline_cache, w)?;
                    }
                    Ok((win_r, win_shaped, win_keys, win_flow))
                };
                let (mut win_r, mut win_shaped, mut win_keys, mut win_flow) = match run_shrink(self, has_even_area, &mut min_shaped_cache, work) {
                    Ok(v) => v,
                    Err(out) => return out,
                };
                if has_even_area && win_flow.consumed_end < story_len {
                    let (pr, ps, pk, pf) = match run_shrink(self, false, &mut min_shaped_cache, work) {
                        Ok(v) => v,
                        Err(out) => return out,
                    };
                    if pf.consumed_end > win_flow.consumed_end {
                        (win_r, win_shaped, win_keys, win_flow) = (pr, ps, pk, pf);
                    }
                }
                (paragraphs, win_shaped, win_keys, win_flow, win_r)
            }
            FitMode::Grow => {
                let min_r = canon_f64(fit.min_ratio);
                let max_r = canon_f64(fit.max_ratio);
                let has_even = input.story.paragraphs.iter().any(|p| p.breaks == Some(LineBreaks::Even));
                let writing = input.story.writing.unwrap_or(WritingMode::HorizontalTb);
                let (paragraphs, shaped, para_keys) = match self.shape_all(
                    input, &bounds, &runs, style_keys.as_ref(), inv_ver, 1.0, None, fonts, work,
                ) {
                    Ok(v) => v,
                    Err(out) => return out,
                };
                let preps: Vec<ParaMetrics> = paragraphs
                    .iter()
                    .zip(shaped.iter())
                    .map(|(p, sp)| prepare_para_metrics(&input.story, p, sp, writing, true, &mut self.outline_cache))
                    .collect();
                let run_grow = |scale: f64, allow_em: bool, bal: bool, avoid: bool, ac: &mut AreaCache, oc: &mut OutlineCache, w: &mut Work<'_>| {
                    flow_story_opts(
                        &input.story, &input.frame, input.placement, input.area_sources.as_deref(),
                        Some(scale), allow_em, bal, avoid, &paragraphs, &shaped, Some(&preps), Some(ac), oc, w,
                    )
                };
                let grow_pass = |avoid: bool, ac: &mut AreaCache, oc: &mut OutlineCache, w: &mut Work<'_>| -> Result<(f64, FlowLayout, bool, bool), Outcome> {
                    let fits = |f: &FlowLayout| f.consumed_end == story_len && (!avoid || !f.has_single_letter_line);
                    let search_grow = |mut lo: f64, mut hi: f64, mut best: (f64, FlowLayout), allow_em: bool, ac: &mut AreaCache, oc: &mut OutlineCache, w: &mut Work<'_>| -> Result<(f64, FlowLayout), Outcome> {
                        for _ in 0..10 {
                            if w.is_cancelled() {
                                return Err(Outcome::Cancelled);
                            }
                            if hi - lo <= 2e-3 * hi.max(1.0) {
                                break;
                            }
                            let mid = canon_f64(0.5 * (lo + hi)).clamp(min_r, max_r);
                            let mid_flow = run_grow(mid, allow_em, false, avoid, ac, oc, w).map_err(Outcome::Failed)?;
                            if fits(&mid_flow) {
                                hi = mid;
                                best = (mid, mid_flow);
                            } else {
                                lo = mid;
                            }
                        }
                        Ok(best)
                    };
                    let min_flow = run_grow(min_r, false, false, avoid, ac, oc, w).map_err(Outcome::Failed)?;
                    if fits(&min_flow) {
                        return Ok((min_r, min_flow, false, true));
                    }
                    let max_flow = run_grow(max_r, false, false, avoid, ac, oc, w).map_err(Outcome::Failed)?;
                    if fits(&max_flow) {
                        let (r, f) = search_grow(min_r, max_r, (max_r, max_flow), false, ac, oc, w)?;
                        return Ok((r, f, false, true));
                    }
                    let min_em = run_grow(min_r, true, false, avoid, ac, oc, w).map_err(Outcome::Failed)?;
                    if fits(&min_em) {
                        return Ok((min_r, min_em, true, true));
                    }
                    let max_em = run_grow(max_r, true, false, avoid, ac, oc, w).map_err(Outcome::Failed)?;
                    if fits(&max_em) {
                        let (r, f) = search_grow(min_r, max_r, (max_r, max_em), true, ac, oc, w)?;
                        return Ok((r, f, true, true));
                    }
                    Ok((max_r, max_em, true, false))
                };
                let (mut r, mut flow, mut win_em, mut win_avoid) = match grow_pass(has_even_area, &mut self.area_cache, &mut self.outline_cache, work) {
                    Ok((r, f, em, ok)) => {
                        if has_even_area && !ok {
                            match grow_pass(false, &mut self.area_cache, &mut self.outline_cache, work) {
                                Ok((pr, pf, pem, _)) => (pr, pf, pem, false),
                                Err(out) => return out,
                            }
                        } else {
                            (r, f, em, has_even_area)
                        }
                    }
                    Err(out) => return out,
                };
                if has_even {
                    flow = match run_grow(r, win_em, true, win_avoid, &mut self.area_cache, &mut self.outline_cache, work) {
                        Ok(f) => f,
                        Err(err) => return Outcome::Failed(err),
                    };
                    if win_avoid && (flow.consumed_end < story_len || flow.has_single_letter_line) {
                        match grow_pass(false, &mut self.area_cache, &mut self.outline_cache, work) {
                            Ok((pr, _, pem, _)) => {
                                (r, win_em, win_avoid) = (pr, pem, false);
                                flow = match run_grow(r, win_em, true, win_avoid, &mut self.area_cache, &mut self.outline_cache, work) {
                                    Ok(f) => f,
                                    Err(err) => return Outcome::Failed(err),
                                };
                            }
                            Err(out) => return out,
                        }
                    }
                }
                (paragraphs, shaped, para_keys, flow, r)
            }
        };
        if work.is_cancelled() {
            return Outcome::Cancelled;
        }

        match assemble_proposal(
            &input.story,
            &paragraphs,
            &shaped,
            &para_keys,
            flow,
            fit_ratio,
            &mut self.asm_cache,
            &mut self.outline_cache,
        ) {
            Ok(proposal) => {
                self.para_cache.finish_pass();
                self.asm_cache.finish_pass();
                Outcome::Ready(Box::new(proposal))
            }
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

    fn load_library_woff2(rel: &str) -> Arc<[u8]> {
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library").join(rel);
        font_library::library().unpack(&std::fs::read(p).expect("library font")).expect("woff2").into()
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

    #[test]
    fn warm_assembly_cache_matches_cold_byte_for_byte_across_600w_modes_and_shapes() {
        use layer_core::authored::{
            Affine64,
            text::{BalloonBody, BalloonBodyKind, BlockAlign, Operand, Padding, Region, TextAlign, TextDirection},
            vector::{Anchor, FillRule, PathGeometry, Subpath},
        };
        let mut fonts = MemoryFontSource::new();
        for (rel, id, def) in [
            ("adwaita-sans/AdwaitaSans-Regular.ttf", "adwaita-sans", false),
            ("noto-sans-cjk/NotoSansCJK-VF-Subset.otf", "noto-sans-cjk", true),
            ("noto-sans-thai/NotoSansThai-VF.ttf", "noto-sans-thai", false),
        ] {
            fonts.add_font_bytes(load_kit_font(rel), 0, Some(id), FontOrigin::Library, def);
        }
        fonts.add_font_bytes(
            load_library_woff2("noto-kufi-arabic.woff2"),
            0,
            Some("noto-kufi-arabic"),
            FontOrigin::Library,
            true,
        );

        let check = |comp: &mut Composer, story: Arc<Story>, frame: Arc<Frame>, label: &str| {
            let Outcome::Ready(warm) = comp.compose(&ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("warm failed: {label}"); };
            let Outcome::Ready(cold) = Composer::new().compose(&ComposeInput::new(story, frame), &fonts, &mut Work::default()) else { panic!("cold failed: {label}"); };
            assert_eq!(crate::encode_text_result(&warm.result), crate::encode_text_result(&cold.result), "{label}");
            assert_eq!(warm.edit_map, cold.edit_map, "edit_map {label}");
        };
        let mk = |paras: &[String], fam: &str, lang: &str, writing: WritingMode, dir: Option<TextDirection>, align: TextAlign, breaks: LineBreaks, deco: Option<u8>| -> Arc<Story> {
            let text = paras.join("\n");
            let cs = CharStyle { face: 0, size: Some(15.0), language: Some(Arc::from(lang)), decoration: deco, ..CharStyle::new(0) };
            let ps = ParagraphStyle { direction: dir, alignment: Some(align), breaks: Some(breaks), ..ParagraphStyle::default() };
            Arc::new(Story {
                runs: if text.is_empty() { Vec::new() } else { vec![(text.len() as u64, 0)] }.into(),
                para_rows: vec![(0, 0); paras.len()].into(), text: Arc::from(text),
                fonts: vec![FontDescriptor::new(vec![Arc::from(fam)])].into(), chars: vec![cs].into(),
                paragraphs: vec![ps].into(), spans: Vec::new().into(), writing: Some(writing), next_mark: Some(1),
            })
        };
        let run = |base: Vec<String>, fam: &str, lang: &str, writing: WritingMode, dir: Option<TextDirection>, align: TextAlign, breaks: LineBreaks, deco: Option<u8>, frame: Arc<Frame>, tag: &str, short: &str, wrap: &str| {
            let mut comp = Composer::new();
            let mut cur = base;
            let s0 = mk(&cur, fam, lang, writing, dir, align, breaks, deco);
            check(&mut comp, Arc::clone(&s0), Arc::clone(&frame), &format!("{tag}:cold"));
            check(&mut comp, s0, Arc::clone(&frame), &format!("{tag}:warm"));
            for (name, idx, extra) in [("start-line", 0usize, short), ("start-wrap", 0, wrap), ("mid-wrap", cur.len() / 2, wrap), ("end-wrap", cur.len() - 1, wrap)] {
                cur[idx].push_str(extra);
                check(&mut comp, mk(&cur, fam, lang, writing, dir, align, breaks, deco), Arc::clone(&frame), &format!("{tag}:{name}"));
                assert_eq!(comp.last_shaped_paragraphs(), 1, "{tag}:{name}");
            }
        };

        let en: Vec<String> = (0..10).map(|i| format!("Paragraph {i} carries sixty plain English words across multiple wrapped lines so typing at the beginning middle or end exercises both line shifting and unchanged paragraph reuse cleanly in the composer assembly cache without breaking a single byte of canonical result wire output across every run and cluster and glyph outline index in the whole test document.")).collect();
        run(en.clone(), "Adwaita Sans", "en", WritingMode::HorizontalTb, None, TextAlign::Start, LineBreaks::Ordinary, Some(1), Arc::new(Frame::box_frame(380.0, 4000.0)), "600w-h", "!", " plus extra words forcing a new wrapped line right here.");
        let ja: Vec<String> = (0..10).map(|i| format!("第{i}段落は縦書きの長い日本語の文章を十個並べて、先頭や中央や末尾に入力したときに列の位置が左へ動いてもキャッシュされた段落の組み立て結果が完全に一致することを確かめるための十分な長さの本文です。さらに漢字と仮名と句読点と英数字12を混ぜて検証します。")).collect();
        run(ja, "Capy Sans CJK", "ja", WritingMode::VerticalRl, None, TextAlign::Start, LineBreaks::Ordinary, None, Arc::new(Frame::box_frame(4000.0, 380.0)), "600w-v", "。", "追加の長い文節を入れて新しい列へ折り返すことを確認します。");
        let rtl: Vec<String> = (0..10).map(|i| format!("الفقرة {i} تحتوي على كلمات عربية طويلة متعددة السطور لاختبار الكتابة من اليمين إلى اليسار عند التعديل في البداية أو الوسط أو النهاية مع الحفاظ على التطابق الكامل بايت ببايت في النتيجة النهائية داخل الصندوق العريض.")).collect();
        run(rtl, "Noto Kufi Arabic", "ar", WritingMode::HorizontalTb, Some(TextDirection::Rtl), TextAlign::Start, LineBreaks::Ordinary, None, Arc::new(Frame::box_frame(380.0, 4000.0)), "600w-rtl", "!", " extra words forcing wrap in rtl mode.");

        let (oval_geo, oval_rule) = BalloonBody { key: 1, frame: [0.0, 0.0, 620.0, 1200.0], rotation: 0.0, pin: [310.0, 600.0], scale: 1.0, kind: BalloonBodyKind::Ellipse }.outline().unwrap();
        let mut area = Frame::area(vec![Region { operands: vec![Operand::Owned { geometry: Arc::new(oval_geo), rule: oval_rule, transform: Affine64::default() }].into(), padding: Padding::Disk(10.0) }]);
        area.block_align = Some(BlockAlign::Center);
        run(en, "Adwaita Sans", "en", WritingMode::HorizontalTb, None, TextAlign::Center, LineBreaks::Even, None, Arc::new(area), "600w-oval", "!", " adding enough words to wrap and shift rows inside the oval.");

        let hole_geo = Arc::new(PathGeometry::new(vec![
            Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([440.0, 0.0]), Anchor::corner([440.0, 560.0]), Anchor::corner([0.0, 560.0])], true),
            Subpath::new(&[Anchor::corner([170.0, 110.0]), Anchor::corner([170.0, 260.0]), Anchor::corner([270.0, 260.0]), Anchor::corner([270.0, 110.0])], true),
        ]).unwrap());
        let hole = Frame::area(vec![Region { operands: vec![Operand::Owned { geometry: hole_geo, rule: FillRule::NonZero, transform: Affine64::default() }].into(), padding: Padding::Disk(8.0) }]);
        let hole_paras: Vec<String> = (0..6).map(|i| format!("Split shape paragraph {i} flows across the top, splits cleanly around the hole, and rejoins across the wide bottom span.")).collect();
        run(hole_paras, "Adwaita Sans", "en", WritingMode::HorizontalTb, None, TextAlign::Start, LineBreaks::Ordinary, None, Arc::new(hole), "hole-split", "!", " plus extra words shifting split rows around the hole.");
    }

    #[test]
    fn two_layout_cache_keeps_undo_redo_and_skips_over_64k() {
        let mut cache = LayoutCache::default();
        let k = |b: u8| [b; 32];
        cache.insert(k(1), 1u32);
        cache.insert(k(2), 2u32);
        cache.finish_pass();
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&k(1)), Some(&1));
        cache.insert(k(3), 3u32);
        cache.finish_pass();
        assert_eq!(cache.len(), 3);
        cache.insert(k(4), 4u32);
        cache.finish_pass();
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&k(2)), None);
        cache.finish_pass();
        cache.finish_pass();
        assert_eq!(cache.len(), 0);

        let latin = load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf");
        let mut fonts = MemoryFontSource::new();
        fonts.add_font_bytes(latin, 0, Some("adwaita-sans"), FontOrigin::Library, true);
        let base_paras: Vec<String> = (0..10)
            .map(|i| format!("Paragraph {i} contains enough English words to wrap nicely across several lines for undo and redo cache checks."))
            .collect();
        let make = |ps: &[String]| {
            let refs: Vec<&str> = ps.iter().map(String::as_str).collect();
            Arc::new(test_story(&refs, "Adwaita Sans", "en"))
        };
        let frame = Arc::new(Frame::box_frame(380.0, 2000.0));
        let mut comp = Composer::new();
        let s0 = make(&base_paras);
        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(Arc::clone(&s0), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("init"); };
        assert_eq!(comp.last_shaped_paragraphs(), 10);

        let mut p1 = base_paras.clone();
        p1[9].push('x');
        let s1 = make(&p1);
        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(Arc::clone(&s1), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("step 1"); };
        assert_eq!(comp.last_shaped_paragraphs(), 1);

        let mut p2 = p1.clone();
        p2[9].push('y');
        let s2 = make(&p2);
        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(Arc::clone(&s2), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("step 2"); };
        assert_eq!(comp.last_shaped_paragraphs(), 1);
        assert_eq!(comp.cache_lens(), (11, 11), "only the 9 unchanged paragraphs plus the last two versions of para 9 are kept");

        let Outcome::Ready(undo_res) = comp.compose(&ComposeInput::new(Arc::clone(&s1), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("undo"); };
        assert_eq!(comp.last_shaped_paragraphs(), 0, "1-step undo hits cached paragraph");
        let Outcome::Ready(cold_s1) = Composer::new().compose(&ComposeInput::new(Arc::clone(&s1), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("cold s1"); };
        assert_eq!(crate::encode_text_result(&undo_res.result), crate::encode_text_result(&cold_s1.result));

        let Outcome::Ready(redo_res) = comp.compose(&ComposeInput::new(Arc::clone(&s2), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("redo"); };
        assert_eq!(comp.last_shaped_paragraphs(), 0, "1-step redo hits cached paragraph");
        let Outcome::Ready(cold_s2) = Composer::new().compose(&ComposeInput::new(Arc::clone(&s2), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("cold s2"); };
        assert_eq!(crate::encode_text_result(&redo_res.result), crate::encode_text_result(&cold_s2.result));

        let mut p3 = p2.clone();
        p3[9].push('z');
        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(make(&p3), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("step 3 after redo"); };
        assert_eq!(comp.last_shaped_paragraphs(), 1);

        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(Arc::clone(&s2), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("undo 2"); };
        assert_eq!(comp.last_shaped_paragraphs(), 0);
        let mut p2_alt = p2.clone();
        p2_alt[9].push('q');
        let Outcome::Ready(_) = comp.compose(&ComposeInput::new(make(&p2_alt), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("type after undo"); };
        assert_eq!(comp.last_shaped_paragraphs(), 1);

        let mut huge_comp = Composer::new();
        let line = "word ".repeat(20);
        let huge_paras: Vec<&str> = (0..700).map(|_| line.as_str()).collect();
        let huge = Arc::new(test_story(&huge_paras, "Adwaita Sans", "en"));
        assert!(huge.text.len() > MAX_CACHED_STORY_BYTES);
        let Outcome::Ready(_) = huge_comp.compose(&ComposeInput::new(huge, Arc::new(Frame::box_frame(380.0, 200.0))), &fonts, &mut Work::default()) else { panic!("huge"); };
        assert_eq!(huge_comp.cache_lens(), (0, 0), "stories over 64 KiB are not cached");
    }

    #[test]
    fn random_300_rich_edits_warm_matches_cold_byte_for_byte() {
        use layer_core::authored::text::{
            Emphasis, EmphasisKind, EmphasisSide, HangingStops, PunctuationWidth, ReadingPair,
            ReadingSpan, TextAlign, TextDirection, TextRange, UprightMode, UprightSpan,
        };
        let mut fonts = MemoryFontSource::new();
        for (bytes, id) in [
            (load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf"), "adwaita-sans"),
            (load_kit_font("noto-sans-cjk/NotoSansCJK-VF-Subset.otf"), "noto-sans-cjk"),
            (load_library_woff2("noto-kufi-arabic.woff2"), "noto-kufi-arabic"),
            (Arc::from(include_bytes!("../tests/fonts/bitmap-emoji.ttf").as_slice()), "bitmap-emoji"),
        ] {
            fonts.add_font_bytes(bytes, 0, Some(id), FontOrigin::Library, true);
        }
        let descs: Box<[FontDescriptor]> = ["Adwaita Sans", "Capy Sans CJK", "Noto Kufi Arabic", "Bitmap Emoji"]
            .into_iter().map(|n| FontDescriptor::new(vec![Arc::from(n)])).collect();
        let c_ja = CharStyle { face: 1, size: Some(18.0), language: Some(Arc::from("ja")), ..CharStyle::new(1) };
        let c_ja_em = CharStyle {
            decoration: Some(1),
            emphasis: Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
            ..c_ja.clone()
        };
        let chars: Box<[CharStyle]> = vec![
            c_ja, c_ja_em,
            CharStyle { face: 0, size: Some(18.0), language: Some(Arc::from("en")), decoration: Some(1), ..CharStyle::new(0) },
            CharStyle { face: 2, size: Some(18.0), language: Some(Arc::from("ar")), ..CharStyle::new(2) },
            CharStyle { face: 3, size: Some(18.0), ..CharStyle::new(3) },
        ].into();
        let paras_st: Box<[ParagraphStyle]> = vec![
            ParagraphStyle { alignment: Some(TextAlign::Justify), last_line: Some(TextAlign::Start), hanging_stops: Some(HangingStops::WhenNeeded), punctuation_width: Some(PunctuationWidth::Auto), ..ParagraphStyle::default() },
            ParagraphStyle { direction: Some(TextDirection::Rtl), alignment: Some(TextAlign::Justify), last_line: Some(TextAlign::Start), ..ParagraphStyle::default() },
        ].into();

        let build = |p: &[String; 4], writing: WritingMode, swap: bool| -> Arc<Story> {
            let (mut text, mut runs, mut spans) = (String::new(), Vec::new(), Vec::new());
            let push = |t: &mut String, r: &mut Vec<(u64, u64)>, s: &str, ci: u64| {
                if !s.is_empty() { t.push_str(s); r.push((s.len() as u64, ci)); }
            };
            push(&mut text, &mut runs, &p[0], 0);
            let k_at = text.len() as u64;
            push(&mut text, &mut runs, "東京", 0);
            spans.push(Span {
                mark: 1, range: TextRange::new(k_at, "東京".len() as u64),
                body: SpanBody::Reading(ReadingSpan { pairs: vec![ReadingPair { base_len: "東京".len() as u64, text: Arc::from("とうきょう") }].into(), layout: None, style: None, side: None, overhang: None }),
            });
            push(&mut text, &mut runs, "強調。", 1);
            let up_at = text.len() as u64;
            push(&mut text, &mut runs, "12", 0);
            spans.push(Span { mark: 2, range: TextRange::new(up_at, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) });
            push(&mut text, &mut runs, "\t端の句読点、終わり。\n", 0);
            push(&mut text, &mut runs, &p[1], 2);
            push(&mut text, &mut runs, " ", 2);
            let tr_at = text.len() as u64;
            push(&mut text, &mut runs, "A", 2);
            spans.push(Span { mark: 3, range: TextRange::new(tr_at, 1), body: SpanBody::Treatment(Box::new(TreatmentSpan { offset: Some([Length::em(0.15), Length::em(-0.1)]), ..TreatmentSpan::default() })) });
            push(&mut text, &mut runs, " 😀 tail.\n", 4);
            push(&mut text, &mut runs, &p[2], 3);
            push(&mut text, &mut runs, "\n", 3);
            push(&mut text, &mut runs, &p[3], 2);
            let para_rows = if swap { vec![(1, 0), (0, 2), (1, 3), (0, 2)] } else { vec![(0, 0), (0, 2), (1, 3), (0, 2)] };
            Arc::new(Story {
                text: Arc::from(text), fonts: descs.clone(), chars: chars.clone(), paragraphs: paras_st.clone(),
                runs: runs.into(), para_rows: para_rows.into(), spans: spans.into(), writing: Some(writing), next_mark: Some(10),
            })
        };

        let mut comp = Composer::new();
        let mut st = (
            [
                "これは日本語の長い段落で、折り返しと句読点。".to_string(),
                "Justified underlined words with\ta tab and trailing punctuation.".to_string(),
                "كلمات عربية طويلة متعددة السطور مع تشكيل ومحاذاة كاملة داخل الصندوق.".to_string(),
                "Last paragraph with plain words, punctuation, and enough text to wrap cleanly.".to_string(),
            ],
            WritingMode::HorizontalTb, false, 260.0f64,
        );
        let mut hist = vec![st.clone()];
        let mut seed: u64 = 0x5eed_cafe_1234_5678;
        let mut next = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed };
        let ja_ins = ["あ", "。", "、", "「", "」", "漢", "\t", "12"];
        let en_ins = [" word", ",", ".", "!", "\t", " extra", "😀"];
        let ar_ins = [" كلمة", "،", " نص", " طويل"];
        let widths = [180.0, 220.0, 260.0, 320.0, 400.0];

        for step in 0..300usize {
            match next() % 12 {
                0..=2 => st.0[0].push_str(ja_ins[(next() as usize) % ja_ins.len()]),
                3..=4 => st.0[1].push_str(en_ins[(next() as usize) % en_ins.len()]),
                5..=6 => st.0[2].push_str(ar_ins[(next() as usize) % ar_ins.len()]),
                7 => st.0[3].push_str(en_ins[(next() as usize) % en_ins.len()]),
                8 => { let t = &mut st.0[(next() as usize) % 4]; if t.chars().count() > 6 { t.pop(); } }
                9 => st.3 = widths[(next() as usize) % widths.len()],
                10 if next().is_multiple_of(2) => st.1 = if st.1 == WritingMode::HorizontalTb { WritingMode::VerticalRl } else { WritingMode::HorizontalTb },
                10 => st.2 = !st.2,
                _ if hist.len() > 1 => { hist.pop(); st = hist.last().unwrap().clone(); }
                _ => {}
            }
            if hist.last() != Some(&st) { hist.push(st.clone()); if hist.len() > 8 { hist.remove(0); } }
            let story = build(&st.0, st.1, st.2);
            let frame = Arc::new(if st.1 == WritingMode::HorizontalTb { Frame::box_frame(st.3, 2000.0) } else { Frame::box_frame(2000.0, st.3) });
            let Outcome::Ready(warm) = comp.compose(&ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("warm {step}"); };
            let Outcome::Ready(cold) = Composer::new().compose(&ComposeInput::new(story, frame), &fonts, &mut Work::default()) else { panic!("cold {step}"); };
            assert_eq!(crate::encode_text_result(&warm.result), crate::encode_text_result(&cold.result), "wire {step}");
            assert_eq!(warm.edit_map, cold.edit_map, "edit_map {step}");
        }
    }

    #[test]
    fn cached_layout_matches_fresh_across_200_sizes_and_spacing_drags() {
        use layer_core::authored::{
            Affine64,
            text::{
                BalloonBody, BalloonBodyKind, BlockAlign, Emphasis, EmphasisKind, EmphasisSide,
                Operand, Padding, ReadingLayout, ReadingPair, ReadingSpan, Region, StandIn,
                TextAlign, TextDirection, TextRange, UprightMode, UprightSpan,
            },
            vector::{Fill, Paint, PaintEntry, Style},
        };
        use layer_core::color::{RgbColor, RgbSpace};

        let mut fonts = MemoryFontSource::new();
        fonts.add_font_bytes(load_library_woff2("arimo-regular.woff2"), 0, Some("arimo"), FontOrigin::Library, false);
        fonts.add_font_bytes(load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf"), 0, Some("adwaita-sans"), FontOrigin::Library, false);
        fonts.add_font_bytes(load_kit_font("noto-sans-cjk/NotoSansCJK-VF-Subset.otf"), 0, Some("noto-sans-cjk"), FontOrigin::Library, true);
        fonts.add_font_bytes(load_library_woff2("noto-kufi-arabic.woff2"), 0, Some("noto-kufi-arabic"), FontOrigin::Library, true);

        let check = |comp: &mut Composer, story: Arc<Story>, frame: Arc<Frame>, label: &str| {
            let Outcome::Ready(warm) = comp.compose(&ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)), &fonts, &mut Work::default()) else { panic!("warm {label}") };
            let Outcome::Ready(cold) = Composer::new().compose(&ComposeInput::new(story, frame), &fonts, &mut Work::default()) else { panic!("cold {label}") };
            assert_eq!(crate::encode_text_result(&warm.result), crate::encode_text_result(&cold.result), "wire {label}");
            assert_eq!(warm.edit_map, cold.edit_map, "edit_map {label}");
        };
        let sweep = |label: &str, expect_reuse: bool, frame: Arc<Frame>, make: &dyn Fn(f64) -> Arc<Story>| {
            let mut comp = Composer::new();
            for i in 0..200usize {
                let sz = 2.0 + i as f64 * 0.25;
                check(&mut comp, make(sz), Arc::clone(&frame), &format!("{label}:{i}:{sz}"));
                if i > 0 && expect_reuse {
                    assert_eq!(comp.last_shaped_paragraphs(), 0, "{label}:{i} reshaped");
                }
            }
            let (pc, ac) = comp.cache_lens();
            assert!(pc <= 2, "{label} para_cache grew to {pc}");
            assert!(ac <= 4, "{label} asm_cache grew to {ac}");
            assert!(comp.outline_cache_faces() <= 32, "{label} outline_cache grew to {}", comp.outline_cache_faces());
        };

        let latin_box = Arc::new(Frame::box_frame(260.0, 1200.0));
        let arimo = FontDescriptor::new(vec![Arc::from("Arimo")]);
        sweep("latin", true, Arc::clone(&latin_box), &|sz| {
            let text = "Bright clouds drift slowly.\nQuiet water shines.";
            let split = text.find("drift").unwrap();
            let c0 = CharStyle { face: 0, size: Some(sz), language: Some(Arc::from("en")), decoration: Some(1), ..CharStyle::new(0) };
            let c1 = CharStyle {
                size: Some(sz * 1.15),
                stand_in: Some(Box::new(StandIn { face: 0, size_ratio: 0.85, width_ratio: 1.0, axes: Box::default(), features: Box::default(), synthesis: 0, language: None, case: None })),
                ..c0.clone()
            };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![arimo.clone()].into(), chars: vec![c0, c1].into(),
                paragraphs: vec![ParagraphStyle::default()].into(),
                runs: vec![(split as u64, 0), ((text.len() - split) as u64, 1)].into(),
                para_rows: vec![(0, 0), (0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            })
        });

        let vert_box = Arc::new(Frame::box_frame(1200.0, 220.0));
        let cjk = FontDescriptor::new(vec![Arc::from("Capy Sans CJK")]);
        sweep("ja-vertical", true, Arc::clone(&vert_box), &|sz| {
            let text = "日本語12縦書きAB強調。";
            let d_at = text.find("12").unwrap() as u64;
            let cs = CharStyle {
                face: 0, size: Some(sz), language: Some(Arc::from("ja")),
                emphasis: Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
                ..CharStyle::new(0)
            };
            let ps = ParagraphStyle { upright_numbers: Some((2, true)), ..ParagraphStyle::default() };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![cjk.clone()].into(), chars: vec![cs].into(),
                paragraphs: vec![ps].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: vec![Span { mark: 1, range: TextRange::new(d_at, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) }].into(),
                writing: Some(WritingMode::VerticalRl), next_mark: Some(2),
            })
        });

        let arab = FontDescriptor::new(vec![Arc::from("Noto Kufi Arabic")]);
        sweep("arabic", true, Arc::clone(&latin_box), &|sz| {
            let text = "كلمات عربية طويلة متعددة السطور داخل الصندوق.";
            let cs = CharStyle { face: 0, size: Some(sz), language: Some(Arc::from("ar")), ..CharStyle::new(0) };
            let ps = ParagraphStyle { direction: Some(TextDirection::Rtl), alignment: Some(TextAlign::Justify), last_line: Some(TextAlign::Start), ..ParagraphStyle::default() };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![arab.clone()].into(), chars: vec![cs].into(),
                paragraphs: vec![ps].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            })
        });

        let adwaita = FontDescriptor::new(vec![Arc::from("Adwaita Sans")]);
        sweep("opsz", false, Arc::clone(&latin_box), &|sz| {
            let text = "Optical size changes with letter height across the range.";
            let cs = CharStyle { face: 0, size: Some(sz), language: Some(Arc::from("en")), ..CharStyle::new(0) };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![adwaita.clone()].into(), chars: vec![cs].into(),
                paragraphs: vec![ParagraphStyle::default()].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            })
        });

        sweep("readings", true, Arc::clone(&latin_box), &|sz| {
            let text = "東京と漢字と中文";
            let (s0, l0) = (0u64, "東京".len() as u64);
            let s1 = text.find("漢字").unwrap() as u64;
            let s2 = text.find("中文").unwrap() as u64;
            let c0 = CharStyle { face: 0, size: Some(sz), language: Some(Arc::from("ja")), ..CharStyle::new(0) };
            let c1 = CharStyle { size: Some((sz * 0.45).max(1.0)), ..c0.clone() };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![cjk.clone()].into(), chars: vec![c0, c1].into(),
                paragraphs: vec![ParagraphStyle::default()].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: vec![
                    Span { mark: 1, range: TextRange::new(s0, l0), body: SpanBody::Reading(ReadingSpan { pairs: vec![ReadingPair { base_len: "東".len() as u64, text: Arc::from("とう") }, ReadingPair { base_len: "京".len() as u64, text: Arc::from("きょう") }].into(), layout: Some(ReadingLayout::Apart), style: None, side: None, overhang: None }) },
                    Span { mark: 2, range: TextRange::new(s1, "漢字".len() as u64), body: SpanBody::Reading(ReadingSpan { pairs: vec![ReadingPair { base_len: "漢字".len() as u64, text: Arc::from("かんじ") }].into(), layout: Some(ReadingLayout::Together), style: Some(1), side: None, overhang: None }) },
                    Span { mark: 3, range: TextRange::new(s2, "中".len() as u64), body: SpanBody::Reading(ReadingSpan { pairs: vec![ReadingPair { base_len: "中".len() as u64, text: Arc::from("ㄓㄨㄥ") }].into(), layout: Some(ReadingLayout::Zhuyin), style: None, side: None, overhang: None }) },
                ].into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(4),
            })
        });

        let (oval_geo, oval_rule) = BalloonBody { key: 1, frame: [0.0, 0.0, 320.0, 260.0], rotation: 0.0, pin: [160.0, 130.0], scale: 1.0, kind: BalloonBodyKind::Ellipse }.outline().unwrap();
        let mut oval = Frame::area(vec![Region { operands: vec![Operand::Owned { geometry: Arc::new(oval_geo), rule: oval_rule, transform: Affine64::default() }].into(), padding: Padding::Disk(12.0) }]);
        oval.block_align = Some(BlockAlign::Center);
        sweep("even-oval", true, Arc::new(oval), &|sz| {
            let text = "Bright clouds drift slowly across the quiet water today.";
            let cs = CharStyle { face: 0, size: Some(sz), language: Some(Arc::from("en")), ..CharStyle::new(0) };
            let ps = ParagraphStyle { alignment: Some(TextAlign::Center), breaks: Some(LineBreaks::Even), ..ParagraphStyle::default() };
            Arc::new(Story {
                text: Arc::from(text), fonts: vec![arimo.clone()].into(), chars: vec![cs].into(),
                paragraphs: vec![ps].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            })
        });

        let mut comp = Composer::new();
        let red = Arc::new(Style { entries: vec![PaintEntry::Fill(Fill { paint: Paint::Color { color: RgbColor::new(RgbSpace::Srgb, [1.0, 0.0, 0.0, 1.0]).unwrap(), unknown: None }, unknown: None })].into() });
        for (idx, (tr, ld, paint, deco)) in [
            (0.0, 1.2, None, None),
            (0.08, 1.2, None, None),
            (0.16, 1.2, None, None),
            (0.16, 1.5, None, None),
            (0.16, 1.9, None, None),
            (0.16, 1.9, Some(Arc::clone(&red)), None),
            (0.16, 1.9, Some(Arc::clone(&red)), Some(1)),
        ].into_iter().enumerate() {
            let text = "Tracking, leading, color and underline skip shaping even in optical-size fonts.";
            let cs = CharStyle {
                face: 0, size: Some(20.0), language: Some(Arc::from("en")),
                tracking: Some(Length::em(tr)), leading: Some(Length::em(ld)),
                paint, decoration: deco, ..CharStyle::new(0)
            };
            let story = Arc::new(Story {
                text: Arc::from(text), fonts: vec![adwaita.clone()].into(), chars: vec![cs].into(),
                paragraphs: vec![ParagraphStyle::default()].into(), runs: vec![(text.len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            });
            check(&mut comp, story, Arc::clone(&latin_box), &format!("spacing-paint:{idx}"));
            if idx > 0 {
                assert_eq!(comp.last_shaped_paragraphs(), 0, "spacing-paint:{idx} reshaped");
            }
        }

        let mut split_comp = Composer::new();
        for (idx, (s0, s1)) in [(20.0, 30.0), (30.0, 30.0), (25.0, 30.0)].into_iter().enumerate() {
            let c0 = CharStyle { face: 0, size: Some(s0), language: Some(Arc::from("en")), ..CharStyle::new(0) };
            let c1 = CharStyle { size: Some(s1), ..c0.clone() };
            let story = Arc::new(Story {
                text: Arc::from("AVfi"), fonts: vec![arimo.clone()].into(), chars: vec![c0, c1].into(),
                paragraphs: vec![ParagraphStyle::default()].into(), runs: vec![(2, 0), (2, 1)].into(),
                para_rows: vec![(0, 0)].into(), spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb), next_mark: Some(1),
            });
            check(&mut split_comp, story, Arc::clone(&latin_box), &format!("run-split:{idx}"));
        }
    }
}
