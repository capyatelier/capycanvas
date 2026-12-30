use super::text_story::{check_font_descriptor, decode_font_descriptor, encode_font_descriptor};
use super::text_wire::{SetReader, WireReader, WireWriter, check_flags, check_outline, decode_outline, encode_outline, exact, outline_cost};
use super::vector_records::{self, PaintStreamContext};
use crate::authored::{
    text::*,
    vector::Slot,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AxisVal(u32);
impl AxisVal {
    fn new(x: f32) -> Self { Self(canon_f32(x).to_bits()) }
    fn f32(self) -> f32 { f32::from_bits(self.0) }
}
impl Ord for AxisVal {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.f32().total_cmp(&other.f32()) }
}
impl PartialOrd for AxisVal {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

type HintKey = ([u8; 32], u64, Box<[(Tag4, AxisVal)]>);

fn canonical_axes(axes: &[(Tag4, f32)]) -> Box<[(Tag4, AxisVal)]> {
    let mut v: Vec<(Tag4, AxisVal)> = axes.iter().map(|&(t, x)| (t, AxisVal::new(x))).collect();
    v.sort_by_key(|&(t, _)| t.0);
    v.into()
}

fn read_ref(w: &mut WireReader<'_>) -> CheckResult<ResultRef> {
    let base = w.range()?;
    let aux = w.opt(|w| Ok((w.u()?, w.range()?)))?;
    Ok(ResultRef { base, aux })
}

#[allow(dead_code)]
fn write_ref(w: &mut WireWriter, r: ResultRef) {
    w.range(r.base);
    match r.aux {
        Some((mark, aux)) => { w.bool(true); w.u(mark); w.range(aux); }
        None => w.bool(false),
    }
}

fn read_glyph(w: &mut WireReader<'_>) -> CheckResult<Option<GlyphProv>> {
    let Some((face, gid)) = w.opt(|w| Ok((w.u()?, w.u()?)))? else { return Ok(None); };
    Ok(Some(GlyphProv { face, gid: gid.min(u64::from(u32::MAX)) as u32 }))
}

fn check_glyph(g: &mut Option<GlyphProv>, r3_len: Option<usize>, state: &mut CheckState) -> CheckResult<()> {
    let Some(g) = g.as_mut() else { return Ok(()); };
    if r3_len.is_some_and(|n| g.face >= n as u64) { return Err(CheckError::invalid(50, "glyph face index outside R3")); }
    if u64::from(g.gid) > MAX_GLYPH_ID {
        state.settle(49, "glyph provenance gid exceeds 16,777,215");
        g.gid = MAX_GLYPH_ID as u32;
    }
    Ok(())
}

#[allow(dead_code)]
fn write_glyph(w: &mut WireWriter, g: Option<GlyphProv>) {
    match g {
        Some(g) => { w.bool(true); w.u(g.face); w.u(u64::from(g.gid)); }
        None => w.bool(false),
    }
}

fn cq(v: &mut f64) -> CheckResult<()> { if !v.is_finite() { return Err(CheckError::invalid(2, "nonfinite f64")); } *v = canon_f64(*v); Ok(()) }
fn cxy(p: &mut [f64; 2]) -> CheckResult<()> { cq(&mut p[0])?; cq(&mut p[1]) }
fn cm(m: &mut crate::authored::Affine64) -> CheckResult<()> { for v in &mut m.0 { cq(v)?; } Ok(()) }

const RESULT_TOO_LARGE: &str = "Text result exceeds 64 MiB admission";

#[derive(Default, Clone, Copy, Debug)]
pub struct InkBudget {
    pub draws_total: usize,
    pub shape_refs_total: usize,
    pub silhouette_refs_total: usize,
    pub expanded_ink: usize,
    pub contours_total: usize,
    pub segments_total: usize,
    pub style_bytes: usize,
}

impl InkBudget {
    pub fn add_draws(&mut self, n: usize) -> CheckResult<()> {
        self.draws_total = self.draws_total.saturating_add(n);
        if n > MAX_LIST || self.draws_total > MAX_LIST {
            return Err(CheckError::picture(6, "R8 draw count exceeds admission"));
        }
        self.expand(n)
    }

    fn expand(&mut self, n: usize) -> CheckResult<()> {
        self.expanded_ink = self.expanded_ink.saturating_add(n);
        if self.expanded_ink > MAX_EXPANDED_INK {
            return Err(CheckError::picture(6, "expanded ink exceeds 4,194,304"));
        }
        Ok(())
    }

    pub fn add_shape(&mut self, refs: usize, style_bytes: usize) -> CheckResult<()> {
        self.add_draws(1)?;
        self.add_shape_refs(refs)?;
        self.style_bytes = self.style_bytes.saturating_add(style_bytes);
        if self.style_bytes > MAX_RESULT_BYTES {
            return Err(CheckError::picture(6, RESULT_TOO_LARGE));
        }
        Ok(())
    }

    pub fn add_shape_refs(&mut self, n: usize) -> CheckResult<()> {
        check_cov_count(n, &mut self.shape_refs_total)
    }

    pub fn add_silhouette_refs(&mut self, n: usize) -> CheckResult<()> {
        check_cov_count(n, &mut self.silhouette_refs_total)
    }

    pub fn add_outline(&mut self, o: &mut TextOutline) -> CheckResult<usize> {
        check_outline(o, &mut self.contours_total, &mut self.segments_total, CheckOutcome::Picture, 56)
    }

    #[inline]
    pub fn add_expanded_cov(&mut self, outline_cost: usize) -> CheckResult<()> {
        self.expand(outline_cost.saturating_add(1))
    }

    pub fn check_group_depth(depth: u32) -> CheckResult<()> {
        if depth >= MAX_TEXT_DEPTH {
            return Err(CheckError::picture(6, "R8 group nesting exceeds 64"));
        }
        Ok(())
    }

    pub fn check_result_limits(&self, res: &TextResult, total_stops: usize) -> Result<(), &'static str> {
        if res.faces.len() > MAX_SMALL_TABLE
            || res.fragments.len() > MAX_LIST
            || res.clusters.len() > MAX_LIST
            || total_stops > MAX_LIST
            || res.playback.outlines.len() > MAX_LIST
            || res.playback.instances.len() > MAX_LIST
            || res.playback.silhouette.len() > MAX_LIST
        {
            return Err("Text result exceeds admission limit");
        }
        let faces: usize = res.faces.iter().map(|f| encode_font_descriptor(&f.descriptor).len() + f.axes.len() * 8 + 32).sum();
        let hints: usize = res.hints.iter().map(|h| h.axes.len() * 8 + h.scripts.len() * 4 + 64).sum();
        let upper = 1024 + faces + hints + self.style_bytes
            + (res.fragments.len() + res.clusters.len() + res.playback.instances.len() + self.draws_total) * 128
            + (total_stops + self.segments_total) * 32
            + (self.contours_total + res.playback.outlines.len()) * 16
            + (self.shape_refs_total + self.silhouette_refs_total) * 8;
        if upper > MAX_RESULT_BYTES && encode_result(res).len() > MAX_RESULT_BYTES {
            return Err(RESULT_TOO_LARGE);
        }
        Ok(())
    }
}

struct InkCtx<'a> {
    r3_len: Option<usize>,
    r5_len: Option<usize>,
    instances: &'a [ResultInstance],
    outline_costs: &'a [usize],
    budget: InkBudget,
    draw_kinds: Vec<u8>,
    image_refs: Vec<u64>,
    paint_max_media: Option<u64>,
    image_media_keys: Vec<u64>,
    seen_image_media: HashSet<u64>,
    checked_styles: HashSet<usize>,
    state: &'a mut CheckState,
}

fn check_cov_count(n: usize, total: &mut usize) -> CheckResult<()> {
    *total = total.saturating_add(n);
    if n > MAX_LIST || *total > MAX_LIST { return Err(CheckError::picture(6, "coverage reference count exceeds admission")); }
    Ok(())
}

fn check_cov_ref(
    r: CoverageRef, instances: &[ResultInstance], outline_costs: &[usize],
    budget: &mut InkBudget, image_refs: &mut Vec<u64>,
) -> CheckResult<()> {
    let cost = match r {
        CoverageRef::Instance(index) => {
            let inst = usize::try_from(index).ok().and_then(|i| instances.get(i))
                .ok_or_else(|| CheckError::invalid(50, "CoverageRef instance outside R7"))?;
            outline_costs.get(inst.outline as usize).copied().unwrap_or(0)
        }
        CoverageRef::Image(index) => { image_refs.push(index); 0 }
    };
    budget.add_expanded_cov(cost)
}

type AddRefs = fn(&mut InkBudget, usize) -> CheckResult<()>;

fn decode_cov_refs(
    w: &mut WireReader<'_>, add_refs: AddRefs, instances: &[ResultInstance], outline_costs: &[usize],
    budget: &mut InkBudget, image_refs: &mut Vec<u64>,
) -> CheckResult<Box<[CoverageRef]>> {
    let n = w.list_count(2, MAX_LIST)?;
    add_refs(budget, n)?;
    let mut cov = Vec::with_capacity(n);
    for _ in 0..n {
        let r = match (w.byte()?, w.u()?) {
            (0, i) => CoverageRef::Instance(i),
            (1, i) => CoverageRef::Image(i),
            _ => return Err(CheckError::picture(58, "unknown CoverageRef kind")),
        };
        check_cov_ref(r, instances, outline_costs, budget, image_refs)?;
        cov.push(r);
    }
    Ok(cov.into())
}

fn check_cov_refs(
    refs: &[CoverageRef], add_refs: AddRefs, instances: &[ResultInstance], outline_costs: &[usize],
    budget: &mut InkBudget, image_refs: &mut Vec<u64>,
) -> CheckResult<()> {
    add_refs(budget, refs.len())?;
    for &r in refs {
        check_cov_ref(r, instances, outline_costs, budget, image_refs)?;
    }
    Ok(())
}

fn check_draw_list_header(n: usize, ctx: &mut InkCtx<'_>) -> CheckResult<()> {
    ctx.budget.add_draws(n)
}

fn check_r8_image_cluster(cluster: Option<u64>, r5_len: Option<usize>) -> CheckResult<()> {
    if let Some(c) = cluster && r5_len.is_some_and(|l| c >= l as u64) {
        return Err(CheckError::invalid(50, "R8 image cluster outside R5"));
    }
    Ok(())
}

fn check_r8_group(opacity: &mut f64, depth: u32) -> CheckResult<()> {
    cq(opacity)?;
    if !(0.0..=1.0).contains(opacity) { return Err(CheckError::picture(56, "R8 group opacity out of range")); }
    InkBudget::check_group_depth(depth)
}

fn decode_draw_list(w: &mut WireReader<'_>, depth: u32, ctx: &mut InkCtx<'_>) -> CheckResult<Box<[ResultDraw]>> {
    let n = w.list_count(2, MAX_LIST)?;
    check_draw_list_header(n, ctx)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let (op, body) = (w.byte()?, w.blob()?);
        ctx.draw_kinds.push(op);
        let mut bw = WireReader::new(body);
        let draw = match op {
            0 => {
                let coverage = decode_cov_refs(&mut bw, InkBudget::add_shape_refs, ctx.instances, ctx.outline_costs, &mut ctx.budget, &mut ctx.image_refs)?;
                let paints_blob = bw.blob()?;
                bw.finish()?;
                let (paints, max_slot) = vector_records::decode_paint_stream(paints_blob, 0, PaintStreamContext::ResultPaint, usize::MAX, ctx.state)?;
                ctx.paint_max_media = ctx.paint_max_media.max(max_slot);
                ResultDraw::Shape { coverage, paints: Arc::new(paints) }
            }
            1 => {
                let (media_key, transform) = (bw.u()?, bw.matrix()?);
                let sampling = match bw.byte()? { 0 => ImageSampling::Nearest, 1 => ImageSampling::Linear, _ => return Err(CheckError::picture(56, "unknown R8 image sampling")) };
                let cluster = bw.opt(WireReader::u)?;
                check_r8_image_cluster(cluster, ctx.r5_len)?;
                let mut glyph = read_glyph(&mut bw)?;
                check_glyph(&mut glyph, ctx.r3_len, ctx.state)?;
                bw.finish()?;
                if ctx.seen_image_media.insert(media_key) { ctx.image_media_keys.push(media_key); }
                ResultDraw::Image { media_key, transform, sampling, cluster, glyph }
            }
            2 => {
                let mut opacity = bw.q()?;
                check_r8_group(&mut opacity, depth)?;
                let children = decode_draw_list(&mut bw, depth + 1, ctx)?;
                bw.finish()?;
                ResultDraw::Group { opacity, children }
            }
            _ => return Err(CheckError::picture(59, "unknown R8 draw opcode")),
        };
        out.push(draw);
    }
    Ok(out.into())
}

fn check_draw_list(draws: &mut [ResultDraw], depth: u32, ctx: &mut InkCtx<'_>) -> CheckResult<()> {
    check_draw_list_header(draws.len(), ctx)?;
    for d in draws.iter_mut() {
        match d {
            ResultDraw::Shape { coverage, paints } => {
                ctx.draw_kinds.push(0);
                check_cov_refs(coverage, InkBudget::add_shape_refs, ctx.instances, ctx.outline_costs, &mut ctx.budget, &mut ctx.image_refs)?;
                let ptr = Arc::as_ptr(paints) as usize;
                if !ctx.checked_styles.contains(&ptr) {
                    let (norm, max_slot) = vector_records::validate_style_in_memory(paints, PaintStreamContext::ResultPaint, ctx.state)?;
                    ctx.paint_max_media = ctx.paint_max_media.max(max_slot);
                    if let Some(style) = norm {
                        *paints = Arc::new(style);
                    } else {
                        ctx.checked_styles.insert(ptr);
                    }
                }
            }
            ResultDraw::Image { media_key, transform, cluster, glyph, .. } => {
                ctx.draw_kinds.push(1);
                cm(transform)?;
                check_r8_image_cluster(*cluster, ctx.r5_len)?;
                check_glyph(glyph, ctx.r3_len, ctx.state)?;
                if ctx.seen_image_media.insert(*media_key) { ctx.image_media_keys.push(*media_key); }
            }
            ResultDraw::Group { opacity, children } => {
                ctx.draw_kinds.push(2);
                check_r8_group(opacity, depth)?;
                check_draw_list(children, depth + 1, ctx)?;
            }
        }
    }
    Ok(())
}

fn decode_hints(data: &[u8], r3_keys: &HashSet<HintKey>, state: &mut CheckState) -> Vec<FaceHint> {
    let parse = || -> Option<(Vec<FaceHint>, bool)> {
        let mut w = WireReader::new(data);
        let count = w.list_count(37, MAX_SMALL_TABLE).ok()?;
        let mut active = Vec::new();
        let mut key_counts: HashMap<HintKey, usize> = HashMap::new();
        let mut dropped = false;
        for _ in 0..count {
            let digest = w.hash().ok()?;
            let face = w.u().ok()?;
            let axis_n = w.list_count(8, MAX_LIST).ok()?;
            let mut axes = Vec::with_capacity(axis_n);
            let mut seen_axes = HashSet::with_capacity(axis_n);
            let mut axes_ok = true;
            for _ in 0..axis_n {
                let tag = Tag4(w.take(4).ok()?.try_into().unwrap());
                let val = f32::from_le_bytes(w.take(4).ok()?.try_into().unwrap());
                if !tag.valid() || !val.is_finite() || !seen_axes.insert(tag) { axes_ok = false; }
                axes.push((tag, canon_f32(val)));
            }
            let class_b = w.byte().ok()?;
            let has_x = w.bool().ok()?;
            let x_height = if has_x { Some(f32::from_le_bytes(w.take(4).ok()?.try_into().unwrap())) } else { None };
            let script_n = w.list_count(4, MAX_LIST).ok()?;
            let mut scripts = Vec::with_capacity(script_n);
            let mut seen_scripts = HashSet::with_capacity(script_n);
            let mut scripts_ok = true;
            for _ in 0..script_n {
                let s = Tag4(w.take(4).ok()?.try_into().unwrap());
                if !s.is_script() || !seen_scripts.insert(s) { scripts_ok = false; }
                scripts.push(s);
            }
            let key = axes_ok.then(|| (digest, face, canonical_axes(&axes)));
            if let Some(k) = &key { *key_counts.entry(k.clone()).or_default() += 1; }
            let class = [
                FamilyClass::Unknown, FamilyClass::Serif, FamilyClass::Sans, FamilyClass::Monospace,
                FamilyClass::Handwriting, FamilyClass::Display, FamilyClass::Symbol, FamilyClass::Emoji,
            ].get(usize::from(class_b)).copied();
            let x_ok = x_height.is_none_or(|x| x.is_finite() && x > 0.);
            if let (Some(k), Some(class)) = (key, class) && x_ok && scripts_ok && r3_keys.contains(&k) {
                active.push((k, FaceHint { digest, face, axes: axes.into(), class, x_height: x_height.map(canon_f32), scripts: scripts.into() }));
            } else {
                dropped = true;
            }
        }
        w.finish().ok()?;
        let kept: Vec<_> = active.into_iter().filter(|(k, _)| {
            if key_counts.get(k) == Some(&1) { true } else { dropped = true; false }
        }).map(|(_, h)| h).collect();
        Some((kept, dropped))
    };
    match parse() {
        Some((kept, dropped)) => {
            if dropped { state.record(CheckError::ignore(61, "R11 row ignored")); }
            kept
        }
        None => {
            state.record(CheckError::ignore(64, "R11 ignored as unit"));
            Vec::new()
        }
    }
}

struct ReadingPairBounds {
    b_start: u64,
    b_end: u64,
    a_start: u64,
    a_end: u64,
}

struct ReadingMap {
    span_start: u64,
    span_end: u64,
    concat: String,
    pairs: Vec<ReadingPairBounds>,
}

enum MarkEntry {
    Other,
    Reading(ReadingMap),
}

fn build_reading_maps(story: &Story) -> HashMap<u64, MarkEntry> {
    let mut out = HashMap::with_capacity(story.spans.len());
    for sp in story.spans.iter() {
        let entry = match &sp.body {
            SpanBody::Reading(r) => {
                let mut concat = String::new();
                let mut pairs = Vec::with_capacity(r.pairs.len());
                let mut b_off = sp.range.start;
                for p in r.pairs.iter() {
                    let a_start = concat.len() as u64;
                    concat.push_str(&p.text);
                    pairs.push(ReadingPairBounds { b_start: b_off, b_end: b_off + p.base_len, a_start, a_end: concat.len() as u64 });
                    b_off += p.base_len;
                }
                MarkEntry::Reading(ReadingMap { span_start: sp.range.start, span_end: b_off, concat, pairs })
            }
            _ => MarkEntry::Other,
        };
        out.insert(sp.mark, entry);
    }
    out
}

fn check_str_range(text: &str, r: TextRange) -> bool {
    let Some(end) = r.end().and_then(|e| usize::try_from(e).ok()) else { return false; };
    end <= text.len() && text.is_char_boundary(r.start as usize) && text.is_char_boundary(end)
}

fn check_str_offset(text: &str, off: u64) -> bool {
    usize::try_from(off).ok().is_some_and(|i| i <= text.len() && text.is_char_boundary(i))
}

#[derive(Clone, Copy)]
struct RefCheck {
    base_ok: bool,
    aux_ok: bool,
    owner: Option<Option<u64>>,
}

fn check_ref_against_story(
    r: ResultRef,
    story: &Story,
    readings: &HashMap<u64, MarkEntry>,
    state: &mut CheckState,
) -> RefCheck {
    let base_ok = check_str_range(&story.text, r.base);
    if !base_ok { state.settle(47, "Ref base range out of S1 or splits scalar"); }
    let Some((mark, aux)) = r.aux else { return RefCheck { base_ok, aux_ok: true, owner: Some(None) }; };
    let map = match readings.get(&mark) {
        None => { state.settle(47, "Ref auxiliary mark absent from S7"); return RefCheck { base_ok, aux_ok: false, owner: None }; }
        Some(MarkEntry::Other) => { state.settle(48, "Ref auxiliary mark has no secondary string"); return RefCheck { base_ok, aux_ok: false, owner: None }; }
        Some(MarkEntry::Reading(map)) => map,
    };
    let aux_ok = check_str_range(&map.concat, aux);
    if !aux_ok { state.settle(47, "Ref auxiliary range out of reading string or splits scalar"); }
    if base_ok && aux_ok
        && let (Some(base_end), Some(aux_end)) = (r.base.end(), aux.end())
    {
        if r.base.start < map.span_start || base_end > map.span_end {
            state.settle(48, "Ref auxiliary base outside mark");
        } else {
            let first = map.pairs.binary_search_by_key(&r.base.start, |p| p.b_start).ok();
            let last = map.pairs.binary_search_by_key(&base_end, |p| p.b_end).ok();
            match (first, last) {
                (Some(i), Some(j)) if i <= j => {
                    if aux.start < map.pairs[i].a_start || aux_end > map.pairs[j].a_end {
                        state.settle(48, "Ref auxiliary outside corresponding pair reading interval");
                    }
                }
                _ => state.settle(48, "Ref base does not match consecutive reading pairs"),
            }
        }
    }
    RefCheck { base_ok, aux_ok, owner: Some(Some(mark)) }
}

fn check_image_refs(image_refs: &[u64], draw_kinds: &[u8]) -> CheckResult<()> {
    for &idx in image_refs {
        let Some(&kind) = usize::try_from(idx).ok().and_then(|i| draw_kinds.get(i)) else {
            return Err(CheckError::invalid(57, "CoverageRef image ordinal outside R8"));
        };
        if kind != 1 { return Err(CheckError::picture(58, "CoverageRef image names non-image draw")); }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct DecodedResult {
    pub full: Option<Arc<TextResult>>,
    pub playback: Arc<TextPlayback>,
    pub fit: Option<f64>,
    pub paint_max_media: Option<u64>,
    pub image_media_keys: Box<[u64]>,
    drawn: std::sync::OnceLock<Option<[f64; 4]>>,
}
impl DecodedResult {
    pub(crate) fn drawn_bounds(&self) -> Option<[f64; 4]> { *self.drawn.get_or_init(|| crate::authored::vector::drawn_bounds(&self.playback)) }
}

pub fn check_result_media(r: &DecodedResult, media: &[usize], slots: &[Slot]) -> CheckResult<()> {
    for &key in r.image_media_keys.iter() {
        let Some(&slot_idx) = usize::try_from(key).ok().and_then(|i| media.get(i)) else {
            return Err(CheckError::invalid(50, "R8 image media key outside V19"));
        };
        if !matches!(slots.get(slot_idx), Some(Slot::Image(_))) {
            return Err(CheckError::picture(56, "R8 image slot does not target capy.image/1"));
        }
    }
    if r.paint_max_media.is_some_and(|m| m >= media.len() as u64) {
        return Err(CheckError::invalid(50, "R8 paint media key outside V19"));
    }
    Ok(())
}

fn check_r1(r1: TextRange, state: &mut CheckState) {
    if r1.end().is_none() { state.settle(47, "R1 range overflow"); }
}

fn check_r2(stamp: &ResultStamp, state: &mut CheckState) {
    if stamp.mode == ResultMode::Native && stamp.composer.is_empty() { state.settle(49, "native R2 empty composer"); }
}

fn check_r3_axis(seen: &mut HashSet<Tag4>, tag: Tag4, v: &mut f32, state: &mut CheckState) -> CheckResult<()> {
    if !v.is_finite() { return Err(CheckError::invalid(2, "nonfinite f32")); }
    *v = canon_f32(*v);
    if !seen.insert(tag) { return Err(CheckError::invalid(50, "duplicate R3 axis tag")); }
    if !tag.valid() { state.settle(49, "invalid R3 axis Tag4"); }
    Ok(())
}

fn check_r3_synthesis(synthesis: u8, state: &mut CheckState) {
    if synthesis & !3 != 0 { state.settle(49, "unknown R3 synthesis mask"); }
}

fn record_r3_key(desc: Option<&FontDescriptor>, axes: &[(Tag4, f32)], r3_keys: &mut HashSet<HintKey>) {
    if let Some(d) = desc && let Some(digest) = d.digest {
        r3_keys.insert((digest, d.face.unwrap_or(0), canonical_axes(axes)));
    }
}

fn check_r4_fragment(f: &mut ResultFragment, prev_row: &mut Option<u64>, state: &mut CheckState) -> CheckResult<()> {
    cxy(&mut f.origin)?; cxy(&mut f.tangent)?; cq(&mut f.ascent)?; cq(&mut f.descent)?;
    if f.ascent < 0. || f.descent < 0. { state.settle(51, "negative R4 ascent or descent"); }
    let len2 = f.tangent[0] * f.tangent[0] + f.tangent[1] * f.tangent[1];
    if !len2.is_finite() || (len2 - 1.0).abs() > 1e-6 { state.settle(51, "R4 tangent not unit"); }
    match *prev_row {
        None if f.row != 0 => state.settle(51, "first R4 row not zero"),
        Some(pr) if f.row != pr && Some(f.row) != pr.checked_add(1) => state.settle(51, "R4 row progression invalid"),
        _ => {}
    }
    *prev_row = Some(f.row);
    Ok(())
}

fn check_r5_fragment(fragment: u64, r4_len: Option<usize>, prev_frag: &mut u64, state: &mut CheckState) -> CheckResult<()> {
    if r4_len.is_some_and(|l| fragment >= l as u64) { return Err(CheckError::invalid(50, "R5 fragment index outside R4")); }
    if fragment < *prev_frag { state.settle(52, "R5 fragment indices decrease"); }
    *prev_frag = fragment;
    Ok(())
}

fn check_r5_primary_face(primary_face: Option<u64>, r3_len: Option<usize>) -> CheckResult<()> {
    if let Some(f) = primary_face && r3_len.is_some_and(|l| f >= l as u64) {
        return Err(CheckError::invalid(50, "R5 primary face outside R3"));
    }
    Ok(())
}

fn check_r5_bidi(bidi_level: u8, state: &mut CheckState) {
    if bidi_level > 126 { state.settle(52, "R5 bidi level > 126"); }
}

fn check_r5_stops(stop_n: usize, total_stops: &mut usize) -> CheckResult<()> {
    *total_stops = total_stops.saturating_add(stop_n);
    if stop_n > MAX_LIST || *total_stops > MAX_LIST { return Err(CheckError::picture(6, "caret stop count exceeds admission")); }
    Ok(())
}

fn check_r7_outline(outline: u64, outlines_len: usize) -> CheckResult<()> {
    if outline >= outlines_len as u64 { return Err(CheckError::invalid(50, "R7 outline index outside R6")); }
    Ok(())
}

fn check_r7_cluster(cluster: Option<u64>, r5_len: Option<usize>) -> CheckResult<()> {
    if let Some(c) = cluster && r5_len.is_some_and(|l| c >= l as u64) {
        return Err(CheckError::invalid(50, "R7 cluster index outside R5"));
    }
    Ok(())
}

fn check_r10(v: &mut f64, state: &mut CheckState) -> CheckResult<()> {
    cq(v)?;
    if *v <= 0. { state.settle(53, "R10 nonpositive"); }
    Ok(())
}

fn validate_result_in_place(res: &mut TextResult, state: &mut CheckState) -> CheckResult<(Option<u64>, Box<[u64]>, InkBudget)> {
    check_r1(res.consumed, state);
    check_r2(&res.playback.stamp, state);

    let r3_len = Some(res.faces.len());
    if res.faces.len() > MAX_SMALL_TABLE { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    let mut r3_keys = HashSet::new();
    for f in res.faces.iter_mut() {
        check_font_descriptor(&mut f.descriptor, state)?;
        if f.axes.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
        let mut seen = HashSet::with_capacity(f.axes.len());
        for (tag, v) in f.axes.iter_mut() { check_r3_axis(&mut seen, *tag, v, state)?; }
        check_r3_synthesis(f.synthesis, state);
        record_r3_key(Some(&f.descriptor), &f.axes, &mut r3_keys);
        if !f.axes.is_sorted_by_key(|(t, _)| t.0) { f.axes.sort_by_key(|(t, _)| t.0); }
    }

    let r4_len = Some(res.fragments.len());
    if res.fragments.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    let mut prev_row = None;
    for f in res.fragments.iter_mut() { check_r4_fragment(f, &mut prev_row, state)?; }

    let r5_len = Some(res.clusters.len());
    if res.clusters.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    let (mut prev_frag, mut total_stops) = (0u64, 0usize);
    for c in res.clusters.iter_mut() {
        check_r5_fragment(c.fragment, r4_len, &mut prev_frag, state)?;
        check_r5_primary_face(c.primary_face, r3_len)?;
        check_r5_bidi(c.bidi_level, state);
        cxy(&mut c.origin)?; cxy(&mut c.advance)?;
        check_r5_stops(c.stops.len(), &mut total_stops)?;
        for s in c.stops.iter_mut() { cxy(&mut s.caret)?; }
    }

    if res.playback.outlines.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    let (mut tc, mut ts, mut outline_costs) = (0usize, 0usize, Vec::with_capacity(res.playback.outlines.len()));
    for o in res.playback.outlines.iter_mut() {
        outline_costs.push(check_outline(o, &mut tc, &mut ts, CheckOutcome::Picture, 56)?);
    }

    if res.playback.instances.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    for inst in res.playback.instances.iter_mut() {
        check_r7_outline(inst.outline, res.playback.outlines.len())?;
        check_glyph(&mut inst.glyph, r3_len, state)?;
        check_r7_cluster(inst.cluster, r5_len)?;
        cm(&mut inst.transform)?;
    }

    let (paint_max_media, image_media_keys, budget) = {
        let mut ctx = InkCtx {
            r3_len, r5_len, instances: &res.playback.instances, outline_costs: &outline_costs,
            budget: InkBudget::default(), draw_kinds: Vec::new(),
            image_refs: Vec::new(), paint_max_media: None, image_media_keys: Vec::new(),
            seen_image_media: HashSet::new(), checked_styles: HashSet::new(), state,
        };
        check_draw_list(&mut res.playback.ink, 0, &mut ctx)?;
        check_image_refs(&ctx.image_refs, &ctx.draw_kinds)?;
        let mut r9_image_refs = Vec::new();
        check_cov_refs(&res.playback.silhouette, InkBudget::add_silhouette_refs, ctx.instances, ctx.outline_costs, &mut ctx.budget, &mut r9_image_refs)?;
        check_image_refs(&r9_image_refs, &ctx.draw_kinds)?;
        (ctx.paint_max_media, ctx.image_media_keys.into_boxed_slice(), ctx.budget)
    };

    check_r10(&mut res.fit, state)?;
    res.hints = filter_usable_hints(&res.hints, &r3_keys).into();
    if !res.unknown_ignorable.is_empty() {
        let mut extras = res.unknown_ignorable.to_vec();
        extras.sort_by_key(|(n, _)| *n);
        if (10 + usize::from(!res.hints.is_empty())).saturating_add(extras.len()) > MAX_LIST {
            return Err(CheckError::picture(6, "set attribute count exceeds admission limit"));
        }
        let mut prev = 11u64;
        for (n, _) in &extras {
            if *n <= prev { return Err(CheckError::invalid(4, "set attribute numbers must be positive and strictly increasing")); }
            prev = *n;
            state.record(CheckError::ignore(9, "unknown ignorable top-level R attribute"));
        }
        res.unknown_ignorable = extras.into();
    }
    Ok((paint_max_media, image_media_keys, budget))
}

pub(crate) fn validate_result_in_memory(r: &TextResult, state: &mut CheckState) -> CheckResult<DecodedResult> {
    let mut res = r.clone();
    let (paint_max_media, image_media_keys, _) = validate_result_in_place(&mut res, state)?;
    let fit = Some(res.fit);
    let playback = Arc::new(res.playback.clone());
    let full = (!state.is_settled()).then(|| Arc::new(res));
    Ok(DecodedResult { full, playback, fit, paint_max_media, image_media_keys, drawn: Default::default() })
}

pub(crate) fn encode_validated_result(r: &TextResult) -> Result<crate::authored::Resource<[u8]>, &'static str> {
    let bytes = encode_result(r);
    if bytes.len() > MAX_RESULT_BYTES { return Err(RESULT_TOO_LARGE); }
    let mut st = CheckState::default();
    let dec = validate_result_in_memory(r, &mut st).map_err(|e| e.message)?;
    let res = crate::authored::Resource::from(bytes);
    res.set_parsed::<super::text_frame::CachedResult>((Arc::new(dec), st));
    Ok(res)
}

pub fn decode_result_independent(data: &[u8], state: &mut CheckState) -> CheckResult<DecodedResult> {
    if data.len() > MAX_RESULT_BYTES { return Err(CheckError::picture(6, "R exceeds 64 MiB")); }
    let mut set = SetReader::new(data);
    let mut raw: [Option<&[u8]>; 12] = [None; 12];
    let mut unknown_ignorable: Vec<(u64, Arc<[u8]>)> = Vec::new();
    while let Some((num, flags, val)) = set.next_attr()? {
        match num {
            1..=10 => { check_flags(flags, 0)?; raw[num as usize] = Some(val); }
            11 => { check_flags(flags, 1)?; raw[11] = Some(val); }
            _ if flags == 1 => { state.record(CheckError::ignore(9, "unknown ignorable top-level R attribute")); unknown_ignorable.push((num, Arc::from(val))); }
            _ => state.settle(10, "unknown required top-level R attribute"),
        }
    }

    let consumed = match raw[1] {
        Some(v) => { let r1 = exact(v, WireReader::range)?; check_r1(r1, state); Some(r1) }
        None => { state.settle(46, "R1 missing"); None }
    };
    let stamp = exact(raw[2].ok_or_else(|| CheckError::picture(56, "R2 missing"))?, |w| {
        let mode = [ResultMode::Native, ResultMode::SourceOutlines, ResultMode::SourcePixels]
            .get(usize::from(w.byte()?)).copied().ok_or_else(|| CheckError::picture(11, "unknown R2 mode"))?;
        let s = ResultStamp { mode, composer: w.str()?.into(), shaper: w.str()?.into(), unicode: w.str()?.into(), data_hash: w.opt(WireReader::hash)? };
        check_r2(&s, state);
        Ok(s)
    })?;

    let (mut faces, mut r3_len, mut r3_keys) = (None, None, HashSet::new());
    if let Some(v) = raw[3] {
        exact(v, |w| {
            let n = w.list_count(4, MAX_SMALL_TABLE)?;
            r3_len = Some(n);
            let (mut list, mut ok) = (Vec::with_capacity(n), true);
            for _ in 0..n {
                let (desc, axis_n) = (decode_font_descriptor(w.blob()?, state)?, w.list_count(8, MAX_LIST)?);
                let (mut axes, mut seen) = (Vec::with_capacity(axis_n), HashSet::with_capacity(axis_n));
                for _ in 0..axis_n {
                    let (tag, mut val) = (Tag4(w.take(4)?.try_into().unwrap()), w.h()?);
                    check_r3_axis(&mut seen, tag, &mut val, state)?;
                    axes.push((tag, val));
                }
                let synthesis = w.byte()?;
                check_r3_synthesis(synthesis, state);
                let reason = [MatchReason::Exact, MatchReason::Catalog, MatchReason::Name, MatchReason::Substitute, MatchReason::ScriptFallback].get(usize::from(w.byte()?)).copied();
                if reason.is_none() { state.settle(49, "unknown R3 match reason"); }
                record_r3_key(desc.as_ref(), &axes, &mut r3_keys);
                if let (Some(descriptor), Some(reason)) = (desc, reason) {
                    list.push(ActualFace { descriptor, axes: axes.into(), synthesis, reason });
                } else { ok = false; }
            }
            if ok { faces = Some(list); }
            Ok(())
        })?;
    } else { state.settle(46, "R3 missing"); }

    let (mut fragments, mut r4_len) = (None, None);
    if let Some(v) = raw[4] {
        exact(v, |w| {
            let n = w.list_count(53, MAX_LIST)?;
            r4_len = Some(n);
            let (mut list, mut prev_row) = (Vec::with_capacity(n), None);
            for _ in 0..n {
                let mut f = ResultFragment { source: read_ref(w)?, origin: w.xy()?, tangent: w.xy()?, ascent: w.q()?, descent: w.q()?, row: w.u()?, region: w.u()? };
                check_r4_fragment(&mut f, &mut prev_row, state)?;
                list.push(f);
            }
            fragments = Some(list);
            Ok(())
        })?;
    } else { state.settle(46, "R4 missing"); }

    let (mut clusters, mut r5_len) = (None, None);
    if let Some(v) = raw[5] {
        exact(v, |w| {
            let n = w.list_count(39, MAX_LIST)?;
            r5_len = Some(n);
            let (mut list, mut prev_frag, mut total_stops, mut ok) = (Vec::with_capacity(n), 0u64, 0usize, true);
            for _ in 0..n {
                let fragment = w.u()?;
                check_r5_fragment(fragment, r4_len, &mut prev_frag, state)?;
                let source = read_ref(w)?;
                let primary_face = w.opt(WireReader::u)?;
                check_r5_primary_face(primary_face, r3_len)?;
                let bidi_level = w.byte()?;
                check_r5_bidi(bidi_level, state);
                let (origin, advance) = (w.xy()?, w.xy()?);
                let stop_n = w.list_count(18, MAX_LIST)?;
                check_r5_stops(stop_n, &mut total_stops)?;
                let mut stops = Vec::with_capacity(stop_n);
                for _ in 0..stop_n {
                    let (offset, caret, aff) = (w.u()?, w.xy()?, w.byte()?);
                    let affinity = match aff { 0 => Some(CaretAffinity::Upstream), 1 => Some(CaretAffinity::Downstream), _ => { state.settle(52, "unknown caret affinity"); ok = false; None } };
                    if let Some(affinity) = affinity { stops.push(CaretStop { offset, caret, affinity }); }
                }
                if ok { list.push(ResultCluster { fragment, source, primary_face, bidi_level, origin, advance, stops: stops.into() }); }
            }
            if ok { clusters = Some(list); }
            Ok(())
        })?;
    } else { state.settle(46, "R5 missing"); }

    let (outlines, outline_costs) = exact(raw[6].ok_or_else(|| CheckError::picture(56, "R6 missing"))?, |w| {
        let (n, mut tc, mut ts) = (w.list_count(2, MAX_LIST)?, 0usize, 0usize);
        let (mut list, mut costs) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for _ in 0..n {
            let o = decode_outline(w, &mut tc, &mut ts, CheckOutcome::Picture, 56)?;
            costs.push(outline_cost(&o));
            list.push(o);
        }
        Ok((list, costs))
    })?;

    let instances = exact(raw[7].ok_or_else(|| CheckError::picture(56, "R7 missing"))?, |w| {
        let n = w.list_count(51, MAX_LIST)?;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            let outline = w.u()?;
            check_r7_outline(outline, outlines.len())?;
            let mut glyph = read_glyph(w)?;
            check_glyph(&mut glyph, r3_len, state)?;
            let cluster = w.opt(WireReader::u)?;
            check_r7_cluster(cluster, r5_len)?;
            let transform = w.matrix()?;
            list.push(ResultInstance { outline, glyph, cluster, transform });
        }
        Ok(list)
    })?;

    let (ink, draw_kinds, mut budget, paint_max_media, image_media_keys) = {
        let mut ctx = InkCtx {
            r3_len, r5_len, instances: &instances, outline_costs: &outline_costs,
            budget: InkBudget::default(), draw_kinds: Vec::new(),
            image_refs: Vec::new(), paint_max_media: None, image_media_keys: Vec::new(),
            seen_image_media: HashSet::new(), checked_styles: HashSet::new(), state,
        };
        let ink = exact(raw[8].ok_or_else(|| CheckError::picture(56, "R8 missing"))?, |w| decode_draw_list(w, 0, &mut ctx))?;
        check_image_refs(&ctx.image_refs, &ctx.draw_kinds)?;
        (ink, ctx.draw_kinds, ctx.budget, ctx.paint_max_media, ctx.image_media_keys.into_boxed_slice())
    };

    let silhouette = {
        let mut r9_image_refs = Vec::new();
        let cov = exact(raw[9].ok_or_else(|| CheckError::picture(56, "R9 missing"))?, |w| {
            decode_cov_refs(w, InkBudget::add_silhouette_refs, &instances, &outline_costs, &mut budget, &mut r9_image_refs)
        })?;
        check_image_refs(&r9_image_refs, &draw_kinds)?;
        cov
    };

    let fit = match raw[10] {
        Some(v) => { let mut val = exact(v, WireReader::q)?; check_r10(&mut val, state)?; Some(val) }
        None => { state.settle(46, "R10 missing"); None }
    };

    let hints = raw[11].map_or_else(Vec::new, |val| decode_hints(val, &r3_keys, state));
    let playback = Arc::new(TextPlayback { stamp, outlines: outlines.into(), instances: instances.into(), ink, silhouette });
    let full = if !state.is_settled() {
        match (consumed, faces, fragments, clusters, fit) {
            (Some(consumed), Some(faces), Some(fragments), Some(clusters), Some(fit)) => Some(Arc::new(TextResult {
                consumed, faces: faces.into(), fragments: fragments.into(), clusters: clusters.into(),
                playback: (*playback).clone(), fit, hints: hints.into(), unknown_ignorable: unknown_ignorable.into(),
            })),
            _ => None,
        }
    } else { None };
    Ok(DecodedResult { full, playback, fit, paint_max_media, image_media_keys, drawn: Default::default() })
}

pub fn check_result_links(result: &TextResult, story: &Story, frame: &Frame, state: &mut CheckState) {
    let readings = build_reading_maps(story);
    let r1 = result.consumed;
    let r1_end = if check_str_range(&story.text, r1) {
        if r1.start != 0 { state.settle(48, "R1 does not start at 0"); }
        r1.end()
    } else {
        state.settle(47, "R1 range outside S1 or splits scalar");
        None
    };
    let mut frag_chk = Vec::with_capacity(result.fragments.len());
    let mut prev_valid_reg: Option<(u64, u64)> = None;
    for frag in result.fragments.iter() {
        let chk = check_ref_against_story(frag.source, story, &readings, state);
        if chk.base_ok
            && let (Some(fe), Some(r1e)) = (frag.source.base.end(), r1_end)
            && (frag.source.base.start < r1.start || fe > r1e)
        {
            state.settle(48, "R4 base outside R1");
        }
        if frame.kind == FrameKind::Area {
            if frame.regions.as_ref().is_some_and(|regs| frag.region >= regs.len() as u64) {
                state.settle(47, "R4 region outside F10");
            } else {
                if let Some((pr, preg)) = prev_valid_reg
                    && (frag.region < preg || (frag.row == pr && frag.region != preg))
                {
                    state.settle(51, "R4 region progression invalid");
                }
                prev_valid_reg = Some((frag.row, frag.region));
            }
        } else if frag.region != 0 {
            state.settle(51, "R4 nonzero region on non-area frame");
        }
        frag_chk.push(chk);
    }
    for cl in result.clusters.iter() {
        let c_chk = check_ref_against_story(cl.source, story, &readings, state);
        if let Some(frag) = result.fragments.get(cl.fragment as usize) {
            let f_chk = frag_chk[cl.fragment as usize];
            if let (Some(f_owner), Some(c_owner)) = (f_chk.owner, c_chk.owner) {
                if f_owner != c_owner {
                    state.settle(52, "R5 and R4 address different strings or marks");
                } else {
                    if c_chk.base_ok && f_chk.base_ok
                        && let (Some(ce), Some(fe)) = (cl.source.base.end(), frag.source.base.end())
                        && (cl.source.base.start < frag.source.base.start || ce > fe)
                    {
                        state.settle(48, "R5 base outside R4 base");
                    }
                    if c_chk.aux_ok && f_chk.aux_ok
                        && let (Some((_, ca)), Some((_, fa))) = (cl.source.aux, frag.source.aux)
                        && let (Some(cae), Some(fae)) = (ca.end(), fa.end())
                        && (ca.start < fa.start || cae > fae)
                    {
                        state.settle(48, "R5 auxiliary outside R4 auxiliary");
                    }
                }
            }
        }
        let sel = match cl.source.aux {
            None => Some((story.text.as_ref(), cl.source.base, c_chk.base_ok)),
            Some((mark, aux)) => match readings.get(&mark) {
                Some(MarkEntry::Reading(m)) => Some((m.concat.as_str(), aux, c_chk.aux_ok)),
                _ => None,
            },
        };
        if let Some((s, sel_range, sel_ok)) = sel {
            for stop in cl.stops.iter() {
                if !check_str_offset(s, stop.offset) {
                    state.settle(47, "caret offset outside string or splits scalar");
                } else if sel_ok
                    && let Some(sel_end) = sel_range.end()
                    && (stop.offset < sel_range.start || stop.offset > sel_end)
                {
                    state.settle(48, "caret stop outside cluster interval");
                }
            }
        }
    }
    if result.playback.stamp.mode == ResultMode::Native && r1_end.is_some() && !r1.is_empty() {
        let has_base_frag = result.fragments.iter().any(|x| x.source.aux.is_none());
        let has_base_cl = result.clusters.iter().any(|x| x.source.aux.is_none());
        if !has_base_frag || !has_base_cl { state.settle(52, "nonempty native R1 lacks base fragment or cluster"); }
    }
    let r10 = result.fit;
    match frame.fit {
        None | Some(FrameFit { mode: FitMode::Fixed, .. }) => if r10 != 1.0 { state.settle(53, "R10 != 1 for fixed fit"); },
        Some(f12) => if r10 < f12.min_ratio || r10 > f12.max_ratio { state.settle(53, "R10 outside F12 interval"); },
    }
}

#[allow(dead_code)]
fn write_cov_refs(w: &mut WireWriter, refs: &[CoverageRef]) {
    w.u(refs.len() as u64);
    for r in refs {
        match *r {
            CoverageRef::Instance(i) => { w.byte(0); w.u(i); }
            CoverageRef::Image(i) => { w.byte(1); w.u(i); }
        }
    }
}

#[allow(dead_code)]
fn write_draw_list(w: &mut WireWriter, draws: &[ResultDraw]) {
    w.u(draws.len() as u64);
    for d in draws {
        match d {
            ResultDraw::Shape { coverage, paints } => {
                w.byte(0);
                w.blob_with(|b| { write_cov_refs(b, coverage); b.blob(&vector_records::encode_style(paints)); });
            }
            ResultDraw::Image { media_key, transform, sampling, cluster, glyph } => {
                w.byte(1);
                w.blob_with(|b| {
                    b.u(*media_key); b.matrix(*transform); b.byte(*sampling as u8);
                    match cluster { Some(c) => { b.bool(true); b.u(*c); } None => b.bool(false) }
                    write_glyph(b, *glyph);
                });
            }
            ResultDraw::Group { opacity, children } => {
                w.byte(2);
                w.blob_with(|b| { b.q(*opacity); write_draw_list(b, children); });
            }
        }
    }
}

pub fn encode_result(r: &TextResult) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.attr_with(1, 0, |b| b.range(r.consumed));
    let stamp = &r.playback.stamp;
    w.attr_with(2, 0, |b| {
        b.byte(stamp.mode as u8);
        b.str(&stamp.composer); b.str(&stamp.shaper); b.str(&stamp.unicode);
        match &stamp.data_hash { Some(h) => { b.bool(true); b.raw(h); } None => b.bool(false) }
    });
    w.attr_with(3, 0, |b| {
        b.u(r.faces.len() as u64);
        for f in r.faces.iter() {
            b.blob(&encode_font_descriptor(&f.descriptor));
            let mut axes = f.axes.to_vec();
            axes.sort_by_key(|(t, _)| t.0);
            b.u(axes.len() as u64);
            for (t, v) in axes { b.tag4(t); b.h(v); }
            b.byte(f.synthesis); b.byte(f.reason as u8);
        }
    });
    w.attr_with(4, 0, |b| {
        b.u(r.fragments.len() as u64);
        for f in r.fragments.iter() {
            write_ref(b, f.source); b.xy(f.origin); b.xy(f.tangent);
            b.q(f.ascent); b.q(f.descent); b.u(f.row); b.u(f.region);
        }
    });
    w.attr_with(5, 0, |b| {
        b.u(r.clusters.len() as u64);
        for c in r.clusters.iter() {
            b.u(c.fragment); write_ref(b, c.source);
            match c.primary_face { Some(f) => { b.bool(true); b.u(f); } None => b.bool(false) }
            b.byte(c.bidi_level); b.xy(c.origin); b.xy(c.advance);
            b.u(c.stops.len() as u64);
            for s in c.stops.iter() { b.u(s.offset); b.xy(s.caret); b.byte(s.affinity as u8); }
        }
    });
    w.attr_with(6, 0, |b| {
        b.u(r.playback.outlines.len() as u64);
        for o in r.playback.outlines.iter() { encode_outline(b, o); }
    });
    w.attr_with(7, 0, |b| {
        b.u(r.playback.instances.len() as u64);
        for inst in r.playback.instances.iter() {
            b.u(inst.outline); write_glyph(b, inst.glyph);
            match inst.cluster { Some(c) => { b.bool(true); b.u(c); } None => b.bool(false) }
            b.matrix(inst.transform);
        }
    });
    w.attr_with(8, 0, |b| write_draw_list(b, &r.playback.ink));
    w.attr_with(9, 0, |b| write_cov_refs(b, &r.playback.silhouette));
    w.attr_with(10, 0, |b| b.q(r.fit));
    let r3_keys: HashSet<HintKey> = r.faces.iter().filter_map(|f| {
        let digest = f.descriptor.digest?;
        Some((digest, f.descriptor.face.unwrap_or(0), canonical_axes(&f.axes)))
    }).collect();
    let usable_hints = filter_usable_hints(&r.hints, &r3_keys);
    if !usable_hints.is_empty() {
        w.attr_with(11, 1, |b| {
            b.u(usable_hints.len() as u64);
            for h in usable_hints {
                b.raw(&h.digest); b.u(h.face);
                b.u(h.axes.len() as u64);
                for &(t, v) in h.axes.iter() { b.tag4(t); b.h(v); }
                b.byte(h.class as u8);
                match h.x_height { Some(x) => { b.bool(true); b.h(x); } None => b.bool(false) }
                b.u(h.scripts.len() as u64);
                for &s in h.scripts.iter() { b.tag4(s); }
            }
        });
    }
    let mut extras: Vec<_> = r.unknown_ignorable.iter().collect();
    extras.sort_by_key(|(n, _)| *n);
    for (n, v) in extras { w.attr(*n, 1, v); }
    w.into_bytes()
}

fn filter_usable_hints(hints: &[FaceHint], r3_keys: &HashSet<HintKey>) -> Vec<FaceHint> {
    let mut usable: BTreeMap<HintKey, FaceHint> = BTreeMap::new();
    for h in hints {
        let mut seen_axes = HashSet::with_capacity(h.axes.len());
        let axes_ok = h.axes.iter().all(|&(t, v)| t.valid() && v.is_finite() && seen_axes.insert(t));
        let x_ok = h.x_height.is_none_or(|x| x.is_finite() && x > 0.);
        let mut seen_scripts = HashSet::with_capacity(h.scripts.len());
        let scripts_ok = h.scripts.iter().all(|&s| s.is_script() && seen_scripts.insert(s));
        if !axes_ok || !x_ok || !scripts_ok { continue; }
        let key = (h.digest, h.face, canonical_axes(&h.axes));
        if r3_keys.contains(&key) {
            usable.entry(key).or_insert_with(|| {
                let mut axes: Vec<_> = h.axes.iter().map(|&(t, v)| (t, canon_f32(v))).collect();
                axes.sort_by_key(|(t, _)| t.0);
                let mut scripts = h.scripts.to_vec();
                scripts.sort_by_key(|s| s.0);
                FaceHint { digest: h.digest, face: h.face, axes: axes.into(), class: h.class, x_height: h.x_height.map(canon_f32), scripts: scripts.into() }
            });
        }
    }
    usable.into_values().collect()
}
