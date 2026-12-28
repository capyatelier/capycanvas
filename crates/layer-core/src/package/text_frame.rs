use super::text_wire::{SetReader, WireReader, WireWriter, check_flags, enum_of, exact};
use super::vector_records;
use crate::authored::{
    text::*,
    vector::{FillRule, Subpath},
};
use std::{collections::HashSet, sync::Arc};

pub(crate) fn has_nonconstant_segment(subpath: &Subpath) -> bool {
    subpath.len() >= 2
        && subpath.segments().any(|s| s.control[0] != s.from || s.control[1] != s.from || s.to != s.from)
}

fn px_frac(data: &[u8]) -> CheckResult<Length> {
    exact(data, |w| {
        let (u, v) = w.length_raw()?;
        match LengthUnit::from_byte(u) {
            Some(unit @ (LengthUnit::Px | LengthUnit::Fraction)) => Ok(Length { unit, value: v }),
            _ => Err(CheckError::settled(41, "disallowed length unit in F")),
        }
    })
}

fn decode_operand(w: &mut WireReader<'_>, max_link: &mut Option<u64>) -> CheckResult<Operand> {
    match w.byte()? {
        0 => {
            let geo = w.geometry_prefix(
                CheckError::settled(43, "empty operand geometry"),
                CheckError::settled(6, "operand anchor limit"),
                CheckError::settled(21, "unsupported operand geometry"),
                Some(CheckError::settled(8, "unknown anchor kind in F")),
            )?;
            let rule = match w.byte()? {
                0 => FillRule::NonZero,
                1 => FillRule::EvenOdd,
                _ => return Err(CheckError::settled(21, "unknown operand fill rule")),
            };
            let transform = w.matrix()?;
            if !check_invertible(transform) { return Err(CheckError::settled(43, "singular operand transform")); }
            if !geo.subpaths().iter().all(|s| s.closed) { return Err(CheckError::settled(43, "open owned operand")); }
            Ok(Operand::Owned { geometry: Arc::new(geo), rule, transform })
        }
        1 => {
            let (link, part_key) = (w.u()?, w.u()?);
            *max_link = (*max_link).max(Some(link));
            Ok(Operand::Linked { link, part_key })
        }
        _ => Err(CheckError::settled(8, "unknown operand kind")),
    }
}

fn decode_frame_inner(data: &[u8]) -> CheckResult<(Frame, Option<u64>)> {
    if data.len() > MAX_FRAME_BYTES { return Err(CheckError::settled(6, "frame exceeds 16 MiB")); }
    let mut set = SetReader::new(data);
    let mut present = 0u16;
    let (mut kind, mut size, mut curve, mut start, mut end) = (None, None, None, None, None);
    let (mut path_flags, mut path_align, mut block_align, mut sizing) = (None, None, None, None);
    let mut regions: Option<Box<[Region]>> = None;
    let mut exclusions: Option<Box<[Exclusion]>> = None;
    let mut fit: Option<FrameFit> = None;
    let (mut total_operands, mut max_link) = (0usize, None::<u64>);

    while let Some((num, flags, val)) = set.next_attr()? {
        if num <= 12 { check_flags(flags, 0)?; present |= 1u16 << num; }
        match num {
            1 => kind = Some(enum_of(val, &[FrameKind::Point, FrameKind::Box, FrameKind::Path, FrameKind::Area])?),
            2 => {
                let xy = exact(val, WireReader::xy)?;
                if xy[0] <= 0. || xy[1] <= 0. { return Err(CheckError::settled(41, "F2 nonpositive side")); }
                size = Some(xy);
            }
            3 => exact(val, |w| {
                let g = w.geometry_prefix(
                    CheckError::settled(67, "empty F3 curve"),
                    CheckError::settled(6, "F3 anchor limit"),
                    CheckError::settled(21, "unsupported F3 geometry"),
                    Some(CheckError::settled(8, "unknown anchor kind in F")),
                )?;
                if g.subpaths().len() != 1 || !has_nonconstant_segment(&g.subpaths()[0]) {
                    return Err(CheckError::settled(67, "F3 requires one nonconstant subpath"));
                }
                curve = Some(Arc::new(g));
                Ok(())
            })?,
            4 => start = Some(px_frac(val)?),
            5 => end = Some(px_frac(val)?),
            6 => {
                let m = exact(val, WireReader::byte)?;
                if m & !3 != 0 { return Err(CheckError::settled(8, "unknown F6 flag")); }
                path_flags = Some(m);
            }
            7 => path_align = Some(enum_of(val, &[PathAlign::Baseline, PathAlign::Ascender, PathAlign::Descender, PathAlign::Center])?),
            8 => block_align = Some(enum_of(val, &[BlockAlign::Start, BlockAlign::Center, BlockAlign::End, BlockAlign::Justify])?),
            9 => sizing = Some(enum_of(val, &[BoxSizing::Fixed, BoxSizing::AutoBlock])?),
            10 => exact(val, |w| {
                let n_reg = w.list_count(2, MAX_LIST)?;
                if n_reg == 0 { return Err(CheckError::settled(29, "F10 regions empty")); }
                let mut regs = Vec::with_capacity(n_reg);
                for _ in 0..n_reg {
                    let n_ops = w.list_count(1, MAX_LIST)?;
                    if n_ops == 0 { return Err(CheckError::settled(43, "empty F10 region")); }
                    total_operands = total_operands.saturating_add(n_ops);
                    if total_operands > MAX_LIST { return Err(CheckError::settled(6, "frame operand limit exceeded")); }
                    let mut ops = Vec::with_capacity(n_ops);
                    for _ in 0..n_ops { ops.push(decode_operand(w, &mut max_link)?); }
                    let pad = match w.byte()? {
                        0 => {
                            let e = [w.q()?, w.q()?, w.q()?, w.q()?];
                            if e.iter().any(|&v| v < 0.) { return Err(CheckError::settled(43, "negative F10 padding")); }
                            Padding::Edges(e)
                        }
                        1 => {
                            let r = w.q()?;
                            if r < 0. { return Err(CheckError::settled(43, "negative F10 disk padding")); }
                            Padding::Disk(r)
                        }
                        _ => return Err(CheckError::settled(8, "unknown F10 padding kind")),
                    };
                    regs.push(Region { operands: ops.into(), padding: pad });
                }
                regions = Some(regs.into());
                Ok(())
            })?,
            11 => exact(val, |w| {
                let n_ex = w.list_count(9, MAX_LIST)?;
                total_operands = total_operands.saturating_add(n_ex);
                if total_operands > MAX_LIST { return Err(CheckError::settled(6, "frame operand limit exceeded")); }
                let mut exs = Vec::with_capacity(n_ex);
                for _ in 0..n_ex {
                    let operand = decode_operand(w, &mut max_link)?;
                    let dist = w.q()?;
                    if dist < 0. { return Err(CheckError::settled(43, "negative F11 distance")); }
                    exs.push(Exclusion { operand, distance: dist });
                }
                exclusions = Some(exs.into());
                Ok(())
            })?,
            12 => fit = Some(exact(val, |w| {
                let mode = match w.byte()? { 0 => FitMode::Fixed, 1 => FitMode::Grow, 2 => FitMode::Shrink, _ => return Err(CheckError::settled(8, "unknown F12 mode")) };
                let (min_ratio, max_ratio) = (w.q()?, w.q()?);
                if min_ratio <= 0. || max_ratio <= 0. || min_ratio > max_ratio { return Err(CheckError::settled(45, "invalid F12 ratios")); }
                match mode {
                    FitMode::Fixed if min_ratio != 1. || max_ratio != 1. => return Err(CheckError::settled(45, "Fixed requires 1,1")),
                    FitMode::Grow if min_ratio < 1. || max_ratio < 1. => return Err(CheckError::settled(45, "Grow requires ratios >= 1")),
                    FitMode::Shrink if min_ratio > 1. || max_ratio > 1. => return Err(CheckError::settled(45, "Shrink requires ratios <= 1")),
                    _ => {}
                }
                Ok(FrameFit { mode, min_ratio, max_ratio })
            })?),
            _ => return Err(CheckError::settled(8, "unknown F attribute")),
        }
    }

    if let Some(end_l) = end {
        let start_l = start.unwrap_or(Length { unit: LengthUnit::Px, value: 0. });
        if end_l.unit == start_l.unit && end_l.value < start_l.value {
            return Err(CheckError::settled(42, "F5 before F4 in same unit"));
        }
    }

    let kind = kind.ok_or_else(|| CheckError::settled(29, "F1 missing"))?;
    let (allowed, required): (u16, u16) = match kind {
        FrameKind::Point => (1 << 1, 1 << 1),
        FrameKind::Box => ((1 << 1) | (1 << 2) | (1 << 8) | (1 << 9) | (1 << 11) | (1 << 12), (1 << 1) | (1 << 2)),
        FrameKind::Path => ((1 << 1) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 7), (1 << 1) | (1 << 3)),
        FrameKind::Area => ((1 << 1) | (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12), (1 << 1) | (1 << 10)),
    };
    if present & !allowed != 0 { return Err(CheckError::settled(41, "F field forbidden for F1 kind")); }
    if required & !present != 0 { return Err(CheckError::settled(29, "required F field missing")); }

    if let Some(f) = fit {
        if sizing == Some(BoxSizing::AutoBlock) && f.mode != FitMode::Fixed {
            return Err(CheckError::settled(45, "auto-block requires fixed fit"));
        }
        if f.mode == FitMode::Grow {
            if kind != FrameKind::Area { return Err(CheckError::settled(45, "Grow requires area frame")); }
            let has_pos = regions.as_ref().is_some_and(|regs| regs.iter().any(|r| r.operands.iter().any(|o| matches!(*o, Operand::Linked { part_key, .. } if part_key > 0))));
            if !has_pos { return Err(CheckError::settled(45, "Grow requires positive linked body in F10")); }
        }
    }

    Ok((Frame { kind, size, curve, start, end, path_flags, path_align, block_align, sizing, regions, exclusions, fit }, max_link))
}

pub(crate) fn decode_frame_parsed(data: &[u8], state: &mut CheckState) -> (Option<Frame>, Option<u64>) {
    match decode_frame_inner(data) {
        Ok((f, max_link)) => (Some(f), max_link),
        Err(err) => { state.settle(err.rule, err.message); (None, None) }
    }
}

pub(crate) type CachedStory = (Option<Arc<Story>>, Option<u64>, CheckState);
type CachedFrame = (Option<Arc<Frame>>, Option<u64>, CheckState);
pub(crate) type CachedResult = (Arc<super::text_result::DecodedResult>, CheckState);

#[derive(Default)]
pub(crate) struct TextParseCache {
    stories: std::collections::HashMap<crate::authored::PortableId, CachedStory>,
    frames: std::collections::HashMap<Arc<[u8]>, CachedFrame>,
    results: std::collections::HashMap<crate::authored::PortableId, CachedResult>,
    links: std::collections::HashMap<(crate::authored::PortableId, crate::authored::PortableId, Arc<[u8]>), CheckState>,
}

#[allow(dead_code)]
fn encode_operand(w: &mut WireWriter, op: &Operand) {
    match op {
        Operand::Owned { geometry, rule, transform } => {
            w.byte(0);
            w.raw(&vector_records::encode_geometry(geometry));
            w.byte(*rule as u8);
            w.matrix(*transform);
        }
        Operand::Linked { link, part_key } => { w.byte(1); w.u(*link); w.u(*part_key); }
    }
}

#[allow(dead_code)]
pub(crate) fn encode_frame(f: &Frame) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.attr(1, 0, &[f.kind as u8]);
    if let Some(xy) = f.size { w.attr_with(2, 0, |b| b.xy(xy)); }
    if let Some(geo) = &f.curve { w.attr(3, 0, &vector_records::encode_geometry(geo)); }
    if let Some(l) = f.start { w.attr_with(4, 0, |b| b.length(l)); }
    if let Some(l) = f.end { w.attr_with(5, 0, |b| b.length(l)); }
    if let Some(fl) = f.path_flags { w.attr(6, 0, &[fl]); }
    if let Some(a) = f.path_align { w.attr(7, 0, &[a as u8]); }
    if let Some(a) = f.block_align { w.attr(8, 0, &[a as u8]); }
    if let Some(s) = f.sizing { w.attr(9, 0, &[s as u8]); }
    if let Some(regs) = &f.regions {
        w.attr_with(10, 0, |b| {
            b.u(regs.len() as u64);
            for r in regs.iter() {
                b.u(r.operands.len() as u64);
                for op in r.operands.iter() { encode_operand(b, op); }
                match r.padding {
                    Padding::Edges(e) => { b.byte(0); for v in e { b.q(v); } }
                    Padding::Disk(d) => { b.byte(1); b.q(d); }
                }
            }
        });
    }
    if let Some(exs) = &f.exclusions {
        w.attr_with(11, 0, |b| {
            b.u(exs.len() as u64);
            for e in exs.iter() { encode_operand(b, &e.operand); b.q(e.distance); }
        });
    }
    if let Some(fit) = f.fit {
        w.attr_with(12, 0, |b| { b.byte(fit.mode as u8); b.q(fit.min_ratio); b.q(fit.max_ratio); });
    }
    w.into_bytes()
}

fn decode_balloon_inner(data: &[u8]) -> CheckResult<(BalloonRecipe, [u8; 16])> {
    let bad = || CheckError::ignore(23, "unusable balloon recipe");
    let mut w = WireReader::new(data);
    if w.byte()? != 5 { return Err(bad()); }
    let next_key = w.u()?;
    if next_key == 0 { return Err(bad()); }
    let n_bodies = w.list_count(67, MAX_LIST)?;
    if n_bodies == 0 { return Err(bad()); }
    let (mut all_keys, mut body_keys, mut bodies) = (HashSet::with_capacity(n_bodies), HashSet::with_capacity(n_bodies), Vec::with_capacity(n_bodies));
    for _ in 0..n_bodies {
        let key = w.u()?;
        if key == 0 || key >= next_key || !all_keys.insert(key) { return Err(bad()); }
        body_keys.insert(key);
        let kind_b = w.byte()?;
        let frame = w.rect_raw()?;
        if !(frame[2] > 0. && frame[3] > 0.) { return Err(bad()); }
        let (rotation, pin, scale, params) = (w.q()?, w.xy()?, w.q()?, w.blob()?);
        if scale <= 0. { return Err(bad()); }
        let kind = exact(params, |pw| match kind_b {
            0 => Ok(BalloonBodyKind::Ellipse),
            1 => {
                let r = [pw.q()?, pw.q()?, pw.q()?, pw.q()?];
                if r.iter().any(|&v| v < 0.) || r[0] + r[1] > frame[2] || r[1] + r[2] > frame[3] || r[2] + r[3] > frame[2] || r[3] + r[0] > frame[3] { return Err(bad()); }
                Ok(BalloonBodyKind::RoundedRect(r))
            }
            2..=4 => {
                let (reps, depth, phase) = (pw.u()?, pw.q()?, pw.q()?);
                if reps < 3 || reps > MAX_LIST as u64 || !(0.0..1.0).contains(&depth) { return Err(bad()); }
                Ok(match kind_b { 2 => BalloonBodyKind::Burst { reps, depth, phase }, 3 => BalloonBodyKind::Cloud { reps, depth, phase }, _ => BalloonBodyKind::Wavy { reps, depth, phase } })
            }
            5 => {
                let geo = pw.geometry_prefix(bad(), bad(), bad(), Some(bad()))?;
                if !geo.subpaths().iter().all(|s| s.closed) { return Err(bad()); }
                let rule = pw.rule(CheckOutcome::Ignore, 23)?;
                Ok(BalloonBodyKind::Drawn { geometry: Arc::new(geo), rule })
            }
            _ => Err(bad()),
        })?;
        bodies.push(BalloonBody { key, frame, rotation, pin, scale, kind });
    }
    let n_tails = w.list_count(21, MAX_LIST)?;
    let mut tails = Vec::with_capacity(n_tails);
    for _ in 0..n_tails {
        let key = w.u()?;
        if key == 0 || key >= next_key || !all_keys.insert(key) { return Err(bad()); }
        let (kind_b, body_key, attach) = (w.byte()?, w.u()?, w.q()?);
        if !body_keys.contains(&body_key) || !(0.0..1.0).contains(&attach) { return Err(bad()); }
        let centerline = w.geometry_prefix(bad(), bad(), bad(), Some(bad()))?;
        if centerline.subpaths().len() != 1 || centerline.subpaths()[0].closed || !has_nonconstant_segment(&centerline.subpaths()[0]) { return Err(bad()); }
        let (base_width, params) = (w.q()?, w.blob()?);
        if base_width <= 0. { return Err(bad()); }
        let kind = exact(params, |pw| match kind_b {
            0 => Ok(BalloonTailKind::Pointed),
            1 => Ok(BalloonTailKind::Round),
            2 => {
                let (count, last_fraction) = (pw.u()?, pw.q()?);
                if count == 0 || count > MAX_LIST as u64 || last_fraction <= 0. || last_fraction > 1. { return Err(bad()); }
                Ok(BalloonTailKind::Bubbles { count, last_fraction })
            }
            3 => {
                let (other_body, other_attach, other_width) = (pw.u()?, pw.q()?, pw.q()?);
                if other_body == body_key || !body_keys.contains(&other_body) || !(0.0..1.0).contains(&other_attach) || other_width <= 0. { return Err(bad()); }
                Ok(BalloonTailKind::Link { other_body, other_attach, other_width })
            }
            _ => Err(bad()),
        })?;
        tails.push(BalloonTail { key, body_key, attach, centerline: Arc::new(centerline), base_width, kind });
    }
    let print: [u8; 16] = w.take(16)?.try_into().unwrap();
    w.finish()?;
    Ok((BalloonRecipe { next_key, bodies: bodies.into(), tails: tails.into() }, print))
}

pub(crate) fn decode_balloon(data: &[u8]) -> Option<(BalloonRecipe, [u8; 16])> { decode_balloon_inner(data).ok() }

pub(crate) fn encode_balloon(recipe: &BalloonRecipe, print: [u8; 16]) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.byte(5);
    w.u(recipe.next_key);
    w.u(recipe.bodies.len() as u64);
    for b in recipe.bodies.iter() {
        w.u(b.key);
        let kind_b = match b.kind {
            BalloonBodyKind::Ellipse => 0, BalloonBodyKind::RoundedRect(_) => 1,
            BalloonBodyKind::Burst { .. } => 2, BalloonBodyKind::Cloud { .. } => 3,
            BalloonBodyKind::Wavy { .. } => 4, BalloonBodyKind::Drawn { .. } => 5,
        };
        w.byte(kind_b);
        for v in b.frame { w.q(v); }
        w.q(b.rotation); w.xy(b.pin); w.q(b.scale);
        w.blob_with(|pw| match &b.kind {
            BalloonBodyKind::Ellipse => {}
            BalloonBodyKind::RoundedRect(r) => for &v in r { pw.q(v); },
            BalloonBodyKind::Burst { reps, depth, phase } | BalloonBodyKind::Cloud { reps, depth, phase } | BalloonBodyKind::Wavy { reps, depth, phase } => {
                pw.u(*reps); pw.q(*depth); pw.q(*phase);
            }
            BalloonBodyKind::Drawn { geometry, rule } => { pw.raw(&vector_records::encode_geometry(geometry)); pw.byte(*rule as u8); }
        });
    }
    w.u(recipe.tails.len() as u64);
    for t in recipe.tails.iter() {
        w.u(t.key);
        let kind_b = match t.kind {
            BalloonTailKind::Pointed => 0, BalloonTailKind::Round => 1,
            BalloonTailKind::Bubbles { .. } => 2, BalloonTailKind::Link { .. } => 3,
        };
        w.byte(kind_b); w.u(t.body_key); w.q(t.attach);
        w.raw(&vector_records::encode_geometry(&t.centerline));
        w.q(t.base_width);
        w.blob_with(|pw| match t.kind {
            BalloonTailKind::Pointed | BalloonTailKind::Round => {}
            BalloonTailKind::Bubbles { count, last_fraction } => { pw.u(count); pw.q(last_fraction); }
            BalloonTailKind::Link { other_body, other_attach, other_width } => { pw.u(other_body); pw.q(other_attach); pw.q(other_width); }
        });
    }
    w.raw(&print);
    w.into_bytes()
}

pub(crate) fn valid_affine(m: crate::authored::Affine64) -> Option<crate::authored::Affine64> {
    let m = m.canonical(); (m.0.iter().all(|v| v.is_finite()) && m.validate().is_ok()).then_some(m)
}

pub(crate) fn compose_checked(tree: &crate::authored::vector::ItemTree, branch: &[u32], leaf: crate::authored::Affine64) -> Option<crate::authored::Affine64> {
    let mut acc = valid_affine(leaf)?;
    for &gi in branch.iter().rev() { let g = &tree.groups[gi as usize]; acc = valid_affine(g.placement.compose(g.linear_step()?.compose(acc)))?; }
    Some(acc)
}

pub(crate) fn link_chain(tree: &crate::authored::vector::ItemTree, text_id: crate::authored::vector::ItemId, text_placement: crate::authored::Affine64, target_id: crate::authored::vector::ItemId)
    -> Option<(crate::authored::Affine64, crate::authored::Affine64, Vec<u32>, Option<u32>)>
{
    let (ta_b, pa_b, lca) = tree.lca_branches(text_id, target_id)?;
    let (ta, pa) = (compose_checked(tree, &ta_b, text_placement)?, compose_checked(tree, &pa_b, crate::authored::Affine64::default())?);
    Some((valid_affine(ta.inverse()?.compose(pa))?, ta, pa_b, lca))
}

pub(crate) type PreFrame = (Arc<[u8]>, Arc<Frame>, Option<u64>);

pub(crate) fn resolve_vector_texts_with_reader(
    chunks: &mut [crate::authored::Resource<crate::authored::vector::VectorChunk>],
    slots: &mut [crate::authored::vector::Slot],
    mut reader: Option<&mut super::resources::ResourceReader<'_>>,
    pre_frames: Vec<PreFrame>,
) -> Result<bool, super::resources::VectorFault> {
    use super::resources::{WRAPPERS, VectorFault};
    use super::text_result::{check_result_links, check_result_media, decode_result_independent};
    use super::text_story::decode_story_parsed;
    use crate::authored::{
        Resource,
        vector::{IdBuild, IdSet, ItemId, ItemTree, Record, Slot, VectorChunk},
    };
    use std::collections::{BTreeMap, HashMap};

    let mut texts: Vec<(usize, usize)> = Vec::new();
    let mut linked_targets = IdSet::with_hasher(IdBuild::default());
    for (ci, chunk) in chunks.iter().enumerate() {
        if !chunk.summary().newer_required { continue; }
        for (ri, rec) in chunk.records().iter().enumerate() {
            if let Record::Text(t) = rec {
                texts.push((ci, ri));
                linked_targets.extend(t.links.iter().copied());
            }
        }
    }
    if texts.is_empty() { return Ok(false); }

    let tree = (!linked_targets.is_empty()).then(|| ItemTree::from_chunks(chunks));
    let mut path_balloons: HashMap<ItemId, (Option<Arc<BalloonRecipe>>, bool), IdBuild> =
        HashMap::with_capacity_and_hasher(linked_targets.len(), IdBuild::default());
    if !linked_targets.is_empty() {
        for chunk in chunks.iter() {
            for rec in chunk.records() {
                if let Record::Path(p) = rec && linked_targets.contains(&p.id) {
                    let bad_balloon = p.balloon.is_none()
                        && p.unknown.iter().flat_map(|u| u.iter()).any(|u| u.tag == vector_records::LIVE_SHAPE && u.value.first() == Some(&5));
                    path_balloons.insert(p.id, (p.balloon.clone(), bad_balloon));
                }
            }
        }
    }

    struct Pending {
        ci: usize, ri: usize, state: CheckState, story: Option<Arc<Story>>, frame: Option<Arc<Frame>>,
        result: Option<Arc<TextResult>>, playback: Arc<TextPlayback>, fit: Option<f64>, links: Box<[ItemId]>,
    }
    let mut pending = Vec::with_capacity(texts.len());
    let mut local_cache = TextParseCache::default();
    local_cache.frames.extend(pre_frames.into_iter().map(|(bytes, frame, max_link)| (bytes, (Some(frame), max_link, CheckState::default()))));

    for (ci, ri) in texts {
        let Record::Text(t) = &chunks[ci].records()[ri] else { unreachable!() };
        if let Some(tree) = &tree {
            for &target_id in t.links.iter() {
                if !tree.parents.contains_key(&target_id) {
                    return Err(VectorFault::Content("V22 target ID absent from object".into()));
                }
            }
        }
        let mut state = CheckState::default();
        if let Some(r) = reader.as_deref_mut() {
            r.promote_text_slot(slots, t.story_slot, "capy.text-story/1", MAX_STORY_BYTES)?;
        }
        let (story, story_id) = match slots.get(t.story_slot) {
            Some(Slot::TextStory(bytes)) => {
                let id = bytes.id();
                let missing = !reader.as_deref().map_or(&local_cache, |r| &r.text_cache).stories.contains_key(&id);
                if missing {
                    if let Some(r) = reader.as_deref_mut() {
                        let n = bytes.len() as u64;
                        r.charge(n).map_err(VectorFault::Package)?;
                        r.decoded += n;
                    }
                    let cached = if let Some(hit) = bytes.parsed::<CachedStory>() {
                        hit.clone()
                    } else {
                        let mut st = CheckState::default();
                        let (s, max_media) = decode_story_parsed(bytes, &mut st);
                        let entry = (s.map(Arc::new), max_media, st);
                        bytes.set_parsed(entry.clone());
                        entry
                    };
                    reader.as_deref_mut().map_or(&mut local_cache, |r| &mut r.text_cache)
                        .stories.insert(id, cached);
                }
                let (s, max_media, st) = &reader.as_deref().map_or(&local_cache, |r| &r.text_cache).stories[&id];
                state.merge(*st);
                if max_media.is_some_and(|m| m >= t.media.len() as u64) {
                    state.settle(30, "S paint media index outside V19");
                }
                if state.is_settled() { (None, None) } else { (s.clone(), Some(id)) }
            }
            Some(Slot::Resource(res))
                if res.kind.as_ref() == "capy.text-story/1"
                    && (res.encoding.as_ref() == "raw" || WRAPPERS.contains(&res.encoding.as_ref()))
                    && res.extra_fields.is_empty() =>
            {
                state.settle(6, "V15 story exceeds admission");
                (None, None)
            }
            _ => return Err(VectorFault::Picture("V15 slot is not capy.text-story/1".into())),
        };
        let frame_missing = !reader.as_deref().map_or(&local_cache, |r| &r.text_cache).frames.contains_key(&t.frame_bytes);
        if frame_missing {
            if let Some(r) = reader.as_deref_mut() {
                let n = t.frame_bytes.len() as u64;
                r.charge(n).map_err(VectorFault::Package)?;
                r.decoded += n;
            }
            let mut st = CheckState::default();
            let (f, max_link) = decode_frame_parsed(&t.frame_bytes, &mut st);
            reader.as_deref_mut().map_or(&mut local_cache, |r| &mut r.text_cache)
                .frames.insert(t.frame_bytes.clone(), (f.map(Arc::new), max_link, st));
        }
        let frame = {
            let (f, max_link, st) = &reader.as_deref().map_or(&local_cache, |r| &r.text_cache).frames[&t.frame_bytes];
            state.merge(*st);
            if max_link.is_some_and(|m| m >= t.links.len() as u64) {
                state.settle(30, "F operand V22 index out of range");
            }
            if state.is_settled() { None } else { f.clone() }
        };
        if let Some(r) = reader.as_deref_mut() {
            r.promote_text_slot(slots, t.result_slot, "capy.text-result/1", MAX_RESULT_BYTES)?;
        }
        let (result, playback, fit) = match slots.get(t.result_slot) {
            Some(Slot::TextResult(bytes)) => {
                let rid = bytes.id();
                let missing = !reader.as_deref().map_or(&local_cache, |r| &r.text_cache).results.contains_key(&rid);
                if missing {
                    if let Some(r) = reader.as_deref_mut() {
                        let n = bytes.len() as u64;
                        r.charge(n).map_err(VectorFault::Package)?;
                        r.decoded += n;
                    }
                    let cached = if let Some(hit) = bytes.parsed::<CachedResult>() {
                        hit.clone()
                    } else {
                        let mut st = CheckState::default();
                        let dec = Arc::new(decode_result_independent(bytes, &mut st).map_err(VectorFault::from_check)?);
                        let entry = (dec, st);
                        bytes.set_parsed(entry.clone());
                        entry
                    };
                    reader.as_deref_mut().map_or(&mut local_cache, |r| &mut r.text_cache)
                        .results.insert(rid, cached);
                }
                let (full_cloned, playback, fit, st) = {
                    let (dec, st) = &reader.as_deref().map_or(&local_cache, |r| &r.text_cache).results[&rid];
                    check_result_media(dec, &t.media, slots).map_err(VectorFault::from_check)?;
                    (dec.full.clone(), dec.playback.clone(), dec.fit, *st)
                };
                state.merge(st);
                let mut full = full_cloned;
                if !state.is_settled()
                    && let (Some(rf), Some(sf), Some(ff), Some(sid)) = (&full, &story, &frame, story_id)
                {
                    let lk = (rid, sid, t.frame_bytes.clone());
                    let lst = *reader.as_deref_mut().map_or(&mut local_cache, |r| &mut r.text_cache)
                        .links.entry(lk).or_insert_with(|| {
                            let mut lst = CheckState::default();
                            check_result_links(rf, sf, ff, &mut lst);
                            lst
                        });
                    state.merge(lst);
                    if state.is_settled() { full = None; }
                } else if state.is_settled() {
                    full = None;
                }
                (full, playback, fit)
            }
            _ => return Err(VectorFault::Picture("V16 slot is not capy.text-result/1".into())),
        };
        if !state.is_settled() && let (Some(f), Some(tree)) = (&frame, &tree) {
            for (link, part_key, _) in f.linked_operands() {
                if let Some(&target_id) = usize::try_from(link).ok().and_then(|i| t.links.get(i)) {
                    match path_balloons.get(&target_id) {
                        Some((balloon, bad_balloon)) => {
                            if *bad_balloon || (part_key > 0 && balloon.as_ref().and_then(|b| b.body(part_key)).is_none()) {
                                state.settle(44, "V22 balloon recipe or body key unusable");
                            }
                            if link_chain(tree, t.id, t.placement, target_id).is_none() {
                                state.settle(44, "link V17 chain cannot be resolved in common plane");
                            }
                        }
                        None => state.settle(44, "V22 target is not a Path"),
                    }
                }
            }
        }
        pending.push(Pending { ci, ri, state, story, frame, result, playback, fit, links: t.links.clone() });
    }

    for p in pending.iter_mut() {
        if !p.state.is_settled()
            && let Some(f) = &p.frame
            && f.fit.is_some_and(|fit| fit.mode == FitMode::Grow)
        {
            for (link, part_key, in_regions) in f.linked_operands() {
                if in_regions && part_key > 0
                    && let Some(&target_id) = usize::try_from(link).ok().and_then(|i| p.links.get(i))
                    && let Some((Some(recipe), _)) = path_balloons.get(&target_id)
                    && let Some(body) = recipe.body(part_key)
                    && p.fit.is_some_and(|r10| body.scale != r10)
                {
                    p.state.settle(45, "balloon body scale disagrees with owner R10");
                }
            }
        }
    }
    let mut grow_claims: HashMap<(ItemId, u64), Vec<usize>> = HashMap::new();
    for (idx, p) in pending.iter().enumerate() {
        if !p.state.is_settled()
            && let Some(f) = &p.frame
            && f.fit.is_some_and(|fit| fit.mode == FitMode::Grow)
        {
            let mut claimed = HashSet::new();
            for (link, part_key, in_regions) in f.linked_operands() {
                if in_regions && part_key > 0
                    && let Some(&target_id) = usize::try_from(link).ok().and_then(|i| p.links.get(i))
                    && claimed.insert((target_id, part_key))
                {
                    grow_claims.entry((target_id, part_key)).or_default().push(idx);
                }
            }
        }
    }
    for claimants in grow_claims.values().filter(|v| v.len() > 1) {
        for &idx in claimants { pending[idx].state.settle(45, "competing growth owners"); }
    }

    let mut by_chunk: BTreeMap<usize, Vec<(usize, TextState)>> = BTreeMap::new();
    for p in pending {
        let resolved = if p.state.is_settled() {
            TextState::Settled { playback: Some(p.playback) }
        } else if let (Some(story), Some(frame), Some(result)) = (p.story, p.frame, p.result) {
            TextState::Editable { story, frame, result: Some(result) }
        } else {
            return Err(VectorFault::Content("Invalid text state".into()));
        };
        let same = match (chunks[p.ci].records()[p.ri].text().map(|t| &t.state), &resolved) {
            (Some(TextState::Settled { playback: Some(a) }), TextState::Settled { playback: Some(b) }) => Arc::ptr_eq(a, b),
            (
                Some(TextState::Editable { story: sa, frame: fa, result: Some(ra) }),
                TextState::Editable { story: sb, frame: fb, result: Some(rb) },
            ) => Arc::ptr_eq(sa, sb) && (Arc::ptr_eq(fa, fb) || fa == fb) && Arc::ptr_eq(ra, rb),
            _ => false,
        };
        if !same { by_chunk.entry(p.ci).or_default().push((p.ri, resolved)); }
    }
    if by_chunk.is_empty() { return Ok(false); }
    for (ci, updates) in by_chunk {
        let old = &chunks[ci];
        let mut records = old.records().to_vec();
        for (ri, state) in updates {
            if let Record::Text(t) = &mut records[ri] { t.state = state; }
        }
        let next = VectorChunk::new(records);
        if let Some(raw) = old.wire_bytes_if_ready(old.id()) { next.set_wire_bytes(raw); }
        chunks[ci] = Resource::with_id(old.id(), Arc::new(next));
    }
    Ok(true)
}

pub(crate) fn validate_edited_texts(previous: &crate::authored::vector::VectorObject, next: &crate::authored::vector::VectorObject) -> Result<(), &'static str> {
    check_edited_texts(previous, next, |_, reason| Err(reason))
}

pub(crate) fn check_edited_texts(
    previous: &crate::authored::vector::VectorObject, next: &crate::authored::vector::VectorObject,
    mut changed: impl FnMut(&TextItem, &'static str) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    use crate::authored::{Affine64, vector::{ItemId, ItemTree, PathGeometry, Record, VectorObject, same_frozen_slot}};
    enum Shape<'a> { Outline(&'a PathGeometry, FillRule), Body(&'a BalloonBody) }
    type Cut<'a> = (FillRule, &'a PathGeometry, Option<Affine64>, Vec<(Option<Affine64>, Vec<Arc<StepOp>>)>);
    struct Resolved<'a> { in_regions: bool, target: Option<(ItemId, u64)>, rel: Affine64, shape: Shape<'a>, cuts: Vec<Cut<'a>> }
    fn ops_of(steps: Option<&Arc<StepList>>) -> Vec<Arc<StepOp>> {
        steps.iter().flat_map(|s| s.entries.iter()).filter_map(|e| match e { StepEntry::Map { op, .. } => Some(op.clone()), _ => None }).collect()
    }
    fn ancestor_cuts<'a>(tree: &'a ItemTree, start: Option<u32>, ta: Affine64, out: &mut Vec<Cut<'a>>) -> Option<()> {
        let (mut fwd, mut folded, mut cur, mut chain) = (ta, false, start, Vec::new());
        while let Some(gi) = cur {
            let g = &tree.groups[gi as usize];
            let ops = ops_of(g.steps.as_ref());
            match (folded, g.linear_step()) {
                (false, Some(step)) => {
                    if !ops.is_empty() { chain.push((None, ops)); }
                    fwd = valid_affine(step.compose(fwd))?;
                }
                (false, None) => { folded = true; chain.push((Some(fwd), ops)); }
                (true, _) => if !ops.is_empty() { chain.push((None, ops)); },
            }
            if let Some(c) = &g.clip { out.push((c.1, &c.0, if folded { None } else { Some(fwd.inverse()?) }, chain.clone())); }
            if folded {
                if !g.placement.is_identity() {
                    match chain.last_mut() {
                        Some((Some(m), o)) if o.is_empty() => *m = valid_affine(g.placement.compose(*m))?,
                        _ => chain.push((Some(g.placement), Vec::new())),
                    }
                }
            } else {
                fwd = valid_affine(g.placement.compose(fwd))?;
            }
            cur = g.parent;
        }
        Some(())
    }
    fn resolve<'a>(obj: &'a VectorObject, text: &TextItem, frame: &'a Frame, tree: &'a ItemTree) -> Option<Vec<Resolved<'a>>> {
        let ops = frame.regions.iter().flat_map(|r| r.iter()).flat_map(|r| r.operands.iter()).map(|o| (o, true))
            .chain(frame.exclusions.iter().flat_map(|e| e.iter()).map(|e| (&e.operand, false)));
        let mut text_cuts = Vec::new();
        ancestor_cuts(tree, *tree.parents.get(&text.id)?, valid_affine(text.placement)?, &mut text_cuts)?;
        ops.map(|(op, in_regions)| match op {
            Operand::Owned { geometry, rule, transform } => Some(Resolved { in_regions, target: None, rel: *transform, shape: Shape::Outline(geometry, *rule), cuts: text_cuts.clone() }),
            Operand::Linked { link, part_key } => {
                let target = *usize::try_from(*link).ok().and_then(|i| text.links.get(i))?;
                let path = obj.path_item(target)?;
                let (rel, ta, pa_b, _) = link_chain(tree, text.id, text.placement, target)?;
                let ta_inv = ta.inverse()?;
                let shape = if *part_key == 0 { Shape::Outline(&path.geometry, path.fill_rule) } else { Shape::Body(path.balloon.as_ref()?.body(*part_key)?) };
                let mut cuts: Vec<Cut<'a>> = path.clip.as_ref().map(|c| (c.1, &c.0, Some(rel), Vec::new())).into_iter().collect();
                let mut pa_ops = Vec::new();
                for i in (0..pa_b.len()).rev() {
                    let g = &tree.groups[pa_b[i] as usize];
                    pa_ops.extend(ops_of(g.steps.as_ref()));
                    if let Some(c) = &g.clip {
                        let c_chain = if pa_ops.is_empty() { Vec::new() } else { vec![(None, pa_ops.clone())] };
                        cuts.push((c.1, &c.0, Some(valid_affine(ta_inv.compose(compose_checked(tree, &pa_b[..i], g.placement)?))?), c_chain));
                    }
                }
                cuts.extend(text_cuts.iter().cloned());
                Some(Resolved { in_regions, target: Some((target, *part_key)), rel, shape, cuts })
            }
        }).collect()
    }
    let near = |t: Affine64, inv: Affine64, ma: Affine64, pa: [f64; 2], pb: [f64; 2], step: f64, vec: bool| {
        let q = if vec { t.map_vector(pa) } else { t.map(pa) };
        (0..2).all(|r| {
            let (c0, c1) = (inv.0[r], inv.0[r + 2]);
            let lin = (c0.abs() + c1.abs()) * ma.0[..4].iter().map(|v| v.abs()).sum::<f64>() * (pa[0].abs() + pa[1].abs());
            let tr = if vec { 0.0 } else { (c0 * ma.0[4]).abs() + (c1 * ma.0[5]).abs() + inv.0[r + 4].abs() };
            (q[r] - pb[r]).abs() <= step + 16.0 * f64::EPSILON * (lin + tr + pb[r].abs() + 1.0)
        })
    };
    let geo_same = |ga: &PathGeometry, ma: Affine64, gb: &PathGeometry, mb: Affine64| {
        if ma == mb { return ga == gb; }
        let Some(inv) = mb.inverse() else { return false; };
        let (t, step) = (inv.compose(ma), if ga != gb { 1.0 / 512.0 } else { 0.0 });
        ga.subpaths().len() == gb.subpaths().len() && ga.subpaths().iter().zip(gb.subpaths()).all(|(sa, sb)| {
            sa.closed == sb.closed && sa.len() == sb.len() && sa.anchors().zip(sb.anchors()).all(|(a, b)| a.kind == b.kind
                && [(a.point(), b.point(), false), (a.in_handle(), b.in_handle(), true), (a.out_handle(), b.out_handle(), true)].into_iter().all(|(pa, pb, v)| near(t, inv, ma, pa, pb, step, v)))
        })
    };
    let geo_closed_eq = |ga: &PathGeometry, gb: &PathGeometry| {
        ga.subpaths().len() == gb.subpaths().len() && ga.subpaths().iter().zip(gb.subpaths()).all(|(sa, sb)| {
            sb.closed && sa.len() == sb.len() && sa.anchors().zip(sb.anchors()).all(|(a, b)| a == b)
        })
    };
    let body_same = |ba: &BalloonBody, ma: Affine64, bb: &BalloonBody, mb: Affine64| {
        if ma == mb { return ba == bb; }
        let Some(inv) = mb.inverse() else { return false; };
        let t = inv.compose(ma);
        let axes = |b: &BalloonBody| {
            let (c, (s, k)) = ([b.frame[0] + b.frame[2] * 0.5, b.frame[1] + b.frame[3] * 0.5], b.rotation.sin_cos());
            (c, [k * b.frame[2] * 0.5, s * b.frame[2] * 0.5], [-s * b.frame[3] * 0.5, k * b.frame[3] * 0.5], s, k)
        };
        let ((ca, ua, va, sa, ka), (cb, ub, vb, sb, kb)) = (axes(ba), axes(bb));
        if (ba.scale - bb.scale).abs() > 1e-12 || [(ca, cb, false), (ba.pin, bb.pin, false), (ua, ub, true), (va, vb, true)].into_iter().any(|(a, b, v)| !near(t, inv, ma, a, b, 0., v)) { return false; }
        match (&ba.kind, &bb.kind) {
            (BalloonBodyKind::Ellipse, BalloonBodyKind::Ellipse) => true,
            (BalloonBodyKind::RoundedRect(ra), BalloonBodyKind::RoundedRect(rb)) => {
                let st = (t.0[0] * ka + t.0[2] * sa).hypot(t.0[1] * ka + t.0[3] * sa);
                ra.iter().zip(rb).all(|(&x, &y)| (x * st - y).abs() <= 16.0 * f64::EPSILON * (x * st + y + 1.0))
            }
            (BalloonBodyKind::Burst { reps: r1, depth: d1, phase: p1 }, BalloonBodyKind::Burst { reps: r2, depth: d2, phase: p2 })
            | (BalloonBodyKind::Cloud { reps: r1, depth: d1, phase: p1 }, BalloonBodyKind::Cloud { reps: r2, depth: d2, phase: p2 })
            | (BalloonBodyKind::Wavy { reps: r1, depth: d1, phase: p1 }, BalloonBodyKind::Wavy { reps: r2, depth: d2, phase: p2 }) => r1 == r2 && (d1 - d2).abs() <= 1e-12 && (p1 - p2).abs() <= 1e-12,
            (BalloonBodyKind::Drawn { geometry: ga, rule: ra }, BalloonBodyKind::Drawn { geometry: gb, rule: rb }) => {
                let rot = |c: [f64; 2], s: f64, k: f64| Affine64([k, s, -s, k, c[0] - k * c[0] + s * c[1], c[1] - s * c[0] - k * c[1]]);
                ra == rb && geo_same(ga, ma.compose(rot(ca, sa, ka)), gb, mb.compose(rot(cb, sb, kb)))
            }
            _ => false,
        }
    };
    let same_frame_shell = |a: &Frame, b: &Frame| {
        let regs_ok = match (&a.regions, &b.regions) {
            (None, None) => true,
            (Some(ra), Some(rb)) => ra.len() == rb.len() && ra.iter().zip(rb.iter()).all(|(x, y)| x.padding == y.padding && x.operands.len() == y.operands.len()),
            _ => false,
        };
        let exs_ok = match (&a.exclusions, &b.exclusions) {
            (None, None) => true,
            (Some(ea), Some(eb)) => ea.len() == eb.len() && ea.iter().zip(eb.iter()).all(|(x, y)| x.distance == y.distance),
            _ => false,
        };
        let fit_ok = a.fit == b.fit || (a.fit.is_some_and(|f| f.mode == FitMode::Grow)
            && b.fit.is_none_or(|f| f.mode == FitMode::Fixed && f.min_ratio == 1. && f.max_ratio == 1.));
        a.kind == b.kind && a.size == b.size && a.curve == b.curve && a.start == b.start && a.end == b.end
            && a.path_flags == b.path_flags && a.path_align == b.path_align && a.block_align == b.block_align
            && a.sizing == b.sizing && regs_ok && exs_ok && fit_ok
    };
    if !previous.chunks().iter().any(|c| c.summary().newer_required) { return Ok(()); }
    let (mut prev_tree, mut next_tree) = (None::<ItemTree>, None::<ItemTree>);
    for (_, rec) in previous.records() {
        let Some(prev_t) = rec.text() else { continue };
        let TextState::Editable { frame: prev_frame, .. } = &prev_t.state else { continue };
        let Some(new_t) = next.find(prev_t.id).and_then(|p| next.record(p)).and_then(Record::text) else { continue };
        let TextState::Editable { frame: new_frame, .. } = &new_t.state else { return Err("Edit would settle an editable text item"); };
        if !same_frozen_slot(previous.slots().get(prev_t.result_slot), next.slots().get(new_t.result_slot))
            || (prev_frame.regions.is_none() && prev_frame.exclusions.is_none() && new_frame.regions.is_none() && new_frame.exclusions.is_none()) { continue; }
        if !same_frame_shell(prev_frame, new_frame) { changed(new_t, "Edit changed linked frame settings without a new result")?; continue; }
        let (pt, nt) = (prev_tree.get_or_insert_with(|| ItemTree::from_chunks(previous.chunks())), next_tree.get_or_insert_with(|| ItemTree::from_chunks(next.chunks())));
        let (Some(before), Some(after)) = (resolve(previous, prev_t, prev_frame, pt), resolve(next, new_t, new_frame, nt)) else { return Err("Linked target placement cannot be resolved"); };
        if before.len() != after.len() || !before.iter().zip(&after).all(|(a, b)| {
            let cuts_ok = a.cuts.len() == b.cuts.len() && a.cuts.iter().zip(&b.cuts).all(|((ra, ga, ma, xa), (rb, gb, mb, xb))| ra == rb && xa == xb && match (ma, mb) {
                (Some(ma), Some(mb)) => geo_same(ga, *ma, gb, *mb),
                (None, None) => ga == gb,
                _ => false,
            });
            a.in_regions == b.in_regions && cuts_ok && match (a.target, b.target) {
                (Some(ta), Some(tb)) => ta == tb && match (&a.shape, &b.shape) {
                    (Shape::Outline(ga, ra), Shape::Outline(gb, rb)) => ra == rb && geo_same(ga, a.rel, gb, b.rel),
                    (Shape::Body(ba), Shape::Body(bb)) => body_same(ba, a.rel, bb, b.rel),
                    _ => false,
                },
                (None, None) => match (&a.shape, &b.shape) {
                    (Shape::Outline(ga, ra), Shape::Outline(gb, rb)) => ra == rb && a.rel == b.rel && ga == gb,
                    _ => false,
                },
                (Some(_), None) => a.rel == b.rel && match (&a.shape, &b.shape) {
                    (Shape::Outline(ga, ra), Shape::Outline(gb, rb)) => ra == rb && geo_closed_eq(ga, gb),
                    (Shape::Body(ba), Shape::Outline(gb, rb)) => ba.outline().is_ok_and(|(ga, ra)| ra == *rb && ga == **gb),
                    _ => false,
                },
                (None, Some(_)) => false,
            }
        }) { changed(new_t, "Edit changed a linked target without a matching move or new result")?; }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn resolve_vector_texts(
    chunks: &mut [crate::authored::Resource<crate::authored::vector::VectorChunk>],
    slots: &[crate::authored::vector::Slot],
) -> super::values::DecodeResult<()> {
    let mut slots = slots.to_vec();
    resolve_vector_texts_with_reader(chunks, &mut slots, None, Vec::new())
        .map(|_| ())
        .map_err(super::resources::VectorFault::into_decode_error)
}
