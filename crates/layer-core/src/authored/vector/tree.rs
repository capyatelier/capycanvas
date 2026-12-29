use super::*;
use crate::authored::{Image, text::*, text_edits::is_plain_contents_steps};
use crate::package::{
    text_frame::{CachedResult, PreFrame, check_edited_texts, validate_edited_texts, valid_affine},
    text_result::encode_validated_result,
    vector_records::{MAX_RECORDS, validate_steps},
};
use super::balloon::{TextWords, baked_body_frame, commit_with_words, ungrown_slot};
use super::shape::line_bands;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub struct AreaCut {
    pub geometry: Arc<PathGeometry>,
    pub rule: FillRule,
    pub forward_maps: Vec<map::PlaneMap>,
    pub inverse_affine: Option<Affine64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkedAreaShape {
    pub geometry: Arc<PathGeometry>,
    pub rule: FillRule,
    pub body: Option<BalloonBody>,
    pub transform: Affine64,
    pub own_cuts: Vec<AreaCut>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedAreaContext {
    pub linked: BTreeMap<(u64, u64), LinkedAreaShape>,
    pub text_cuts: Vec<AreaCut>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeTarget { RootIndex(usize), InsideGroup { group: ItemId, index: usize }, Before(ItemId), After(ItemId) }

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TREE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FINALIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn count_tree_work<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    TREE_BUILDS.with(|c| c.set(0));
    FINALIZE_CALLS.with(|c| c.set(0));
    let out = f();
    (out, TREE_BUILDS.with(std::cell::Cell::get), FINALIZE_CALLS.with(std::cell::Cell::get))
}

#[cfg(any(test, feature = "test-support"))]
pub fn count_tree_builds<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let (out, builds, _) = count_tree_work(f);
    (out, builds)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NodeMeta {
    pub(crate) parent: Option<ItemId>,
    pub(crate) start: Position,
    pub(crate) end: Position,
    pub(crate) span: (usize, usize),
    pub(crate) opaque_contained: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupMeta {
    pub(crate) affine: Option<Affine64>,
    pub(crate) hidden: bool,
    pub(crate) pickable: bool,
    pub(crate) can_ungroup: bool,
    pub(crate) bounds: Option<[f64; 4]>,
}

#[derive(Debug)]
pub(crate) struct TreeMap {
    pub(crate) nodes: HashMap<ItemId, NodeMeta, IdBuild>,
    pub(crate) groups: HashMap<ItemId, GroupMeta, IdBuild>,
    opaque_ends: HashMap<usize, usize, IdBuild>,
    pickable: HashMap<Option<ItemId>, Vec<ItemId>, IdBuild>,
    pub(crate) linked_targets: IdSet,
}

impl TreeMap {
    pub(crate) fn build(obj: &VectorObject) -> Self {
        #[cfg(any(test, feature = "test-support"))]
        TREE_BUILDS.with(|c| c.set(c.get() + 1));
        struct Frame {
            id: Option<ItemId>, start: Position, start_idx: usize, parent: Option<ItemId>,
            affine: Option<Affine64>, bounds: Option<[f64; 4]>,
            opaque: bool, opaque_contained: bool, hidden: bool, pickable: bool, can_ungroup: bool, no_prop_push: bool,
        }
        let mut nodes = HashMap::with_capacity_and_hasher(obj.record_count(), IdBuild::default());
        let mut groups = HashMap::with_hasher(IdBuild::default());
        let mut opaque_ends = HashMap::with_hasher(IdBuild::default());
        let mut pickable: HashMap<Option<ItemId>, Vec<ItemId>, IdBuild> = HashMap::with_hasher(IdBuild::default());
        let mut linked_targets = IdSet::with_hasher(IdBuild::default());
        let (mut stack, mut opaque_depth, slots) = (Vec::<Frame>::new(), 0u32, obj.slots());
        for (idx, (pos, rec)) in obj.records().enumerate() {
            let parent = stack.last().and_then(|f| f.id);
            let parent_affine = stack.last().map_or(Some(Affine64::default()), |f| f.affine);
            let opaque_contained = opaque_depth > 0;
            match rec {
                Record::Path(p) => {
                    nodes.insert(p.id, NodeMeta { parent, start: pos, end: pos, span: (idx, idx), opaque_contained });
                    if !opaque_contained && p.pickable() { pickable.entry(parent).or_default().push(p.id); }
                    if !p.hidden && let Some(m) = parent_affine && let Some(f) = stack.last_mut() {
                        f.bounds = Some(union(f.bounds, m.map_bounds(p.bounds())));
                    }
                }
                Record::Text(t) => {
                    nodes.insert(t.id, NodeMeta { parent, start: pos, end: pos, span: (idx, idx), opaque_contained });
                    linked_targets.extend(t.links.iter().copied());
                    if !opaque_contained && !t.hidden && !t.locked { pickable.entry(parent).or_default().push(t.id); }
                    if !t.hidden && let Some(m) = parent_affine && let Some(tb) = text_local_bounds(t, slots) && let Some(f) = stack.last_mut() {
                        f.bounds = Some(union(f.bounds, m.map_bounds(tb)));
                    }
                }
                Record::Group(g) => {
                    if !opaque_contained && !g.hidden && !g.locked { pickable.entry(parent).or_default().push(g.id); }
                    let step = g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step());
                    let affine = parent_affine.and_then(|pm| step.and_then(|st| valid_affine(pm.compose(g.placement).compose(st))));
                    stack.push(Frame {
                        id: Some(g.id), start: pos, start_idx: idx, parent, affine, bounds: None,
                        opaque: false, opaque_contained, hidden: g.hidden, pickable: !g.hidden && !g.locked,
                        can_ungroup: !opaque_contained && g.clip.is_none() && g.steps.is_none() && g.opacity == 1.0,
                        no_prop_push: g.placement.is_identity() && !g.hidden && !g.locked,
                    });
                }
                Record::Opaque(o) => {
                    if let Some(f) = stack.last_mut() && !f.no_prop_push { f.can_ungroup = false; }
                    if o.kind & PARENT != 0 {
                        opaque_depth += 1;
                        stack.push(Frame {
                            id: rec.id(), start: pos, start_idx: idx, parent, affine: None, bounds: None,
                            opaque: true, opaque_contained, hidden: true, pickable: false, can_ungroup: false, no_prop_push: false,
                        });
                    } else if let Some(id) = rec.id() {
                        nodes.insert(id, NodeMeta { parent, start: pos, end: pos, span: (idx, idx), opaque_contained });
                    }
                }
                Record::End => if let Some(f) = stack.pop() {
                    if let Some(id) = f.id {
                        nodes.insert(id, NodeMeta { parent: f.parent, start: f.start, end: pos, span: (f.start_idx, idx), opaque_contained: f.opaque_contained });
                    }
                    if f.opaque {
                        opaque_ends.insert(f.start_idx, idx);
                        opaque_depth = opaque_depth.saturating_sub(1);
                    } else if let Some(gid) = f.id {
                        let bounds = (!f.hidden && f.affine.is_some()).then_some(f.bounds).flatten();
                        groups.insert(gid, GroupMeta { affine: f.affine, hidden: f.hidden, pickable: f.pickable, can_ungroup: f.can_ungroup, bounds });
                        if let Some(b) = bounds && let Some(pf) = stack.last_mut() { pf.bounds = Some(union(pf.bounds, b)); }
                    }
                },
            }
        }
        Self { nodes, groups, opaque_ends, pickable, linked_targets }
    }

    pub(crate) fn parent_affine(&self, parent: Option<ItemId>) -> Option<Affine64> {
        match parent { None => Some(Affine64::default()), Some(gid) => self.groups.get(&gid)?.affine }
    }

    pub(crate) fn direct_child_in_scope(&self, id: ItemId, target: Option<ItemId>) -> Option<ItemId> {
        let mut cur = id;
        let first = self.nodes.get(&cur)?;
        if first.opaque_contained { return None; }
        let mut parent = first.parent;
        loop {
            if parent == target { return Some(cur); }
            cur = parent?;
            parent = self.nodes.get(&cur)?.parent;
        }
    }

    pub(crate) fn ancestor_hidden(&self, mut parent: Option<ItemId>) -> bool {
        while let Some(gid) = parent {
            if self.groups.get(&gid).is_some_and(|g| g.hidden) { return true; }
            parent = self.nodes.get(&gid).and_then(|n| n.parent);
        }
        false
    }

    pub(crate) fn pickable_in(&self, scope: &[ItemId]) -> &[ItemId] {
        self.pickable.get(&scope.last().copied()).map_or(&[], Vec::as_slice)
    }

    pub(super) fn ancestors(&self, id: ItemId) -> Option<Vec<ItemId>> {
        let mut out = Vec::new();
        let mut cur = self.nodes.get(&id)?.parent;
        while let Some(gid) = cur {
            out.push(gid);
            cur = self.nodes.get(&gid)?.parent;
        }
        out.reverse();
        Some(out)
    }
}

pub(super) fn group_at<'a>(obj: &'a VectorObject, tree: &TreeMap, gid: ItemId) -> Option<&'a GroupItem> {
    obj.record(tree.nodes.get(&gid)?.start)?.group()
}

fn compose_group_chain(obj: &VectorObject, tree: &TreeMap, branch: &[ItemId], leaf: Affine64) -> Option<Affine64> {
    let mut acc = valid_affine(leaf)?;
    for &gid in branch.iter().rev() {
        let g = group_at(obj, tree, gid)?;
        let step = g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())?;
        acc = valid_affine(g.placement.compose(step.compose(acc)))?;
    }
    Some(acc)
}

pub(super) fn link_chain_in(
    obj: &VectorObject, tree: &TreeMap, text_id: ItemId, text_placement: Affine64, target_id: ItemId,
) -> Option<(Affine64, Affine64, Vec<ItemId>, Option<ItemId>)> {
    let (ta, pa) = (tree.ancestors(text_id)?, tree.ancestors(target_id)?);
    let common = ta.iter().zip(&pa).take_while(|(a, b)| a == b).count();
    let lca = common.checked_sub(1).map(|i| ta[i]);
    let (ta_b, pa_b) = (&ta[common..], pa[common..].to_vec());
    let (t_aff, p_aff) = (compose_group_chain(obj, tree, ta_b, text_placement)?, compose_group_chain(obj, tree, &pa_b, Affine64::default())?);
    Some((valid_affine(t_aff.inverse()?.compose(p_aff))?, t_aff, pa_b, lca))
}

pub(super) struct FlatTree { pub(super) records: Vec<Record>, pub(super) tree: Arc<TreeMap> }

impl FlatTree {
    pub(super) fn from_object(obj: &VectorObject) -> Self {
        Self { records: obj.records().map(|(_, r)| r.clone()).collect(), tree: obj.tree_map() }
    }
    pub(super) fn span(&self, id: ItemId) -> Option<(usize, usize)> { self.tree.nodes.get(&id).map(|n| n.span) }
    pub(super) fn parent(&self, id: ItemId) -> Option<Option<ItemId>> { self.tree.nodes.get(&id).map(|n| n.parent) }
    pub(super) fn opaque_contained(&self, id: ItemId) -> bool { self.tree.nodes.get(&id).is_some_and(|n| n.opaque_contained) }
    pub(super) fn parent_affine(&self, cur: Option<ItemId>) -> Option<Affine64> { self.tree.parent_affine(cur) }
    pub(super) fn has_clipped_ancestor(&self, mut cur: Option<ItemId>) -> bool {
        while let Some(gid) = cur {
            if let Some((s, _)) = self.span(gid) && let Record::Group(g) = &self.records[s] && g.clip.is_some() { return true; }
            cur = self.parent(gid).flatten();
        }
        false
    }
    fn direct_children(&self, parent: Option<ItemId>) -> Vec<(usize, usize)> {
        let (mut i, end) = match parent {
            None => (0, self.records.len()),
            Some(gid) => match self.span(gid) { Some((s, e)) if s < e => (s + 1, e), _ => return Vec::new() },
        };
        let mut out = Vec::new();
        while i < end {
            let ce = match &self.records[i] {
                Record::Group(g) => self.tree.nodes[&g.id].span.1,
                Record::Opaque(o) if o.kind & PARENT != 0 => self.tree.opaque_ends[&i],
                _ => i,
            };
            out.push((i, ce));
            i = ce + 1;
        }
        out
    }
    fn subtree_ids(&self, start: usize, end: usize, out: &mut IdSet) {
        out.extend(self.records[start..=end].iter().filter_map(Record::id));
    }
}

pub(super) fn rebuild_without(records: &[Record], removed: &[(usize, usize)], insert: Option<(usize, Vec<Record>)>) -> Vec<Record> {
    let mut sorted;
    let spans = if removed.is_sorted_by_key(|&(start, _)| start) {
        removed
    } else {
        sorted = removed.to_vec();
        sorted.sort_unstable_by_key(|&(start, _)| start);
        &sorted
    };
    let mut out = Vec::with_capacity(records.len() + insert.as_ref().map_or(0, |v| v.1.len()));
    let mut ins = insert;
    let mut rem = 0usize;
    let mut i = 0usize;
    while i < records.len() {
        if ins.as_ref().is_some_and(|(at, _)| *at == i) {
            out.extend(ins.take().unwrap().1);
        }
        while rem < spans.len() && spans[rem].0 < i {
            rem += 1;
        }
        if let Some(&(_, end)) = spans.get(rem).filter(|&&(start, _)| start == i) {
            rem += 1;
            i = end + 1;
        } else {
            out.push(records[i].clone());
            i += 1;
        }
    }
    if let Some((_, tail)) = ins {
        out.extend(tail);
    }
    out
}

pub(super) fn close_geometry(geo: &PathGeometry) -> Result<Arc<PathGeometry>, &'static str> {
    if geo.subpaths().iter().all(|s| s.closed) { return Ok(Arc::new(geo.clone())); }
    Ok(Arc::new(PathGeometry::new(geo.subpaths().iter().map(|s| Subpath::new(&s.to_vec(), true)).collect())?))
}

pub(super) fn finalize_tree(previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64) -> Result<VectorObject, &'static str> {
    finalize_tree_with_frames(previous, records, slots, counter, Vec::new())
}

fn finalize_move(previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64) -> Result<VectorObject, &'static str> {
    let next = assemble(previous, records, slots, counter, Vec::new())?;
    let mut kept = Vec::new();
    check_edited_texts(previous, &next, |text, _| {
        if let TextState::Editable { result: Some(result), .. } = &text.state { kept.push((text.id, result.clone())); }
        Ok(())
    })?;
    if kept.is_empty() { return Ok(next); }
    let words: Vec<_> = kept.iter().map(|(id, result)| TextWords { id: *id, story: None, frame: None, result, media: None, placement: None, encoded: None }).collect();
    commit_with_words(previous, FlatTree::from_object(&next).records, next.slots().to_vec(), counter, &words)
}

fn upright(affine: Affine64, before: Affine64, around: [f64; 2]) -> Option<Affine64> {
    let (after, [mx, my], [a, b, c, d, _, _]) = (affine.compose(before), affine.mirror(), affine.0);
    let (sin, cos) = (b * mx - c * my).atan2(a * mx + d * my).sin_cos();
    let most = affine.max_scale();
    let size = 1f64.max((a * d - b * c).abs() / most).min(most);
    let [e, f, g, h, _, _] = before.0;
    let turned = Affine64([cos * size, sin * size, -sin * size, cos * size, 0., 0.]).compose(Affine64([e, f * mx * my, g * mx * my, h, 0., 0.]));
    let (at, from) = (after.map(around), turned.map(around));
    let [a, b, c, d, _, _] = turned.0;
    valid_affine(after.inverse()?.compose(Affine64([a, b, c, d, at[0] - from[0], at[1] - from[1]])))
}

fn fix_grown_size(text: &mut TextItem, uses: &mut SlotUses, slots: &mut Vec<Slot>) -> Result<Vec<(ItemId, u64)>, &'static str> {
    let bodies = text.region_links().filter(|&(_, key)| key > 0).collect();
    let TextState::Editable { frame, result, .. } = &mut text.state else { return Ok(Vec::new()) };
    if !frame.fit.is_some_and(|f| f.mode == FitMode::Grow) { return Ok(Vec::new()); }
    *frame = Arc::new(Frame { fit: None, ..(**frame).clone() });
    text.frame_bytes = frame.canonical_encode()?.into();
    let Some(ungrown) = result.as_ref().filter(|result| result.fit != 1.).map(|result| ungrown_slot(result)).transpose()? else { return Ok(bodies) };
    uses.release(text);
    if uses.is_free(text.result_slot) { slots[text.result_slot] = ungrown; } else {
        text.result_slot = slots.len();
        slots.push(ungrown);
    }
    uses.hold(text);
    Ok(bodies)
}

fn turn_words(text: &mut TextItem, by: Affine64) -> Result<(), &'static str> {
    text.placement = valid_affine(text.placement.compose(by)).ok_or("Invalid text placement")?;
    let TextState::Editable { frame, .. } = &text.state else { return Ok(()) };
    let mut frame = (**frame).clone();
    let back = by.inverse().ok_or("Invalid text placement")?;
    let regions = frame.regions.iter_mut().flat_map(|r| r.iter_mut()).flat_map(|r| r.operands.iter_mut());
    let exclusions = frame.exclusions.iter_mut().flat_map(|e| e.iter_mut()).map(|e| &mut e.operand);
    let mut owns = false;
    for operand in regions.chain(exclusions) {
        if let Operand::Owned { transform, .. } = operand { (*transform, owns) = (valid_affine(back.compose(*transform)).ok_or("Invalid text placement")?, true); }
    }
    if owns { text.frame_bytes = frame.canonical_encode()?.into(); }
    Ok(())
}

pub(super) fn finalize_tree_with_frames(
    previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64, pre_frames: Vec<PreFrame>,
) -> Result<VectorObject, &'static str> {
    let next = assemble(previous, records, slots, counter, pre_frames)?;
    validate_edited_texts(previous, &next)?;
    Ok(next)
}

fn assemble(
    previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64, pre_frames: Vec<PreFrame>,
) -> Result<VectorObject, &'static str> {
    #[cfg(any(test, feature = "test-support"))]
    FINALIZE_CALLS.with(|c| c.set(c.get() + 1));
    if records.len() > MAX_RECORDS { return Err("Vector object exceeds record admission"); }
    let next = VectorObject::with_slots(pack(records), Arc::from(slots))
        .with_next_item(counter.max(previous.next_item()))
        .with_loaded_anchor(previous.transform(), None, previous.anchor_unknown().clone(), None)?
        .resolve_texts_with_frames(pre_frames)?;
    next.validate_changed(previous)?;
    Ok(next)
}

fn encoded_frame(frame: &Frame) -> Result<PreFrame, &'static str> {
    let (bytes, parsed, max_link) = frame.canonical_encode_parsed()?;
    Ok((bytes.into(), Arc::new(parsed), max_link))
}

#[derive(Clone, PartialEq)]
pub struct EncodedText { story: Resource<[u8]>, frame: PreFrame, result: Resource<[u8]> }

impl EncodedText {
    pub fn new(story: &Story, frame: &Frame, result: &TextResult) -> Result<Self, &'static str> {
        let encoded = Self { story: story.canonical_encode_resource()?, frame: encoded_frame(frame)?, result: encode_validated_result(result)? };
        if let Some((result, _)) = encoded.result.parsed::<CachedResult>() { result.drawn_bounds(); }
        Ok(encoded)
    }

    pub fn result(&self) -> Option<Arc<TextResult>> { self.result.parsed::<CachedResult>()?.0.full.clone() }
}

fn detach_texts(src: &VectorObject, tree: &TreeMap, records: &mut [Record], targets: &IdSet, slots: &mut Vec<Slot>, drop_links: bool) -> Result<(), &'static str> {
    if targets.is_empty() { return Ok(()); }
    let mut uses = SlotUses::of(records, src.anchor_unknown(), slots.len());
    for r in records {
        if let Record::Text(t) = r { uses.reuse_result(t, slots, |t, slots| detach_text_targets(src, tree, t, targets, slots, drop_links))?; }
    }
    Ok(())
}

fn detach_text_targets(src: &VectorObject, tree: &TreeMap, text: &mut TextItem, targets: &IdSet, slots: &mut Vec<Slot>, drop_links: bool) -> Result<bool, &'static str> {
    if !text.links.iter().any(|id| targets.contains(id)) { return Ok(false); }
    super::balloon::rewrite_text_links(src, tree, text, slots, super::balloon::LinkRewrite { refresh_result: true, drop_links }, |id| targets.contains(&id), |pid, _| {
        Ok(if targets.contains(&pid) { super::balloon::LinkAction::Detach } else { super::balloon::LinkAction::Keep })
    })
}

fn transform_root_record(rec: &mut Record, delta: Affine64, scale_widths: bool) -> Result<(), &'static str> {
    if delta.is_identity() { return Ok(()); }
    match rec {
        Record::Group(g) => { g.placement = valid_affine(delta.compose(g.placement)).ok_or("Invalid group placement")?; g.unknown = retained(&g.unknown, true); }
        Record::Text(t) => { t.placement = valid_affine(delta.compose(t.placement)).ok_or("Invalid text placement")?; t.unknown = retained(&t.unknown, true); }
        Record::Path(p) => *p = p.transformed(delta, scale_widths)?,
        Record::Opaque(_) | Record::End => return Err("Cannot transform an opaque item"),
    }
    Ok(())
}

pub(super) fn detach_unknown_outer(unknown: &Unknown, drop_slots: bool) -> Result<Unknown, &'static str> {
    let mut kept = Vec::new();
    for p in unknown.iter().flat_map(|u| u.iter()) {
        let class = p.tag >> 2 & 3;
        if matches!(class, 1 | 3) || (drop_slots && class == 2) {
            if p.tag & IGNORABLE == 0 { return Err("Copy the whole layer to include unknown required items"); }
        } else { kept.push(p.clone()); }
    }
    Ok((!kept.is_empty()).then(|| kept.into()))
}

pub(crate) fn drawn_bounds(playback: &TextPlayback) -> Option<[f64; 4]> {
    let mut bounds = None;
    let pt = |m: Affine64, p: [f32; 2], b: &mut Option<[f64; 4]>| { let q = m.map([f64::from(p[0]), f64::from(p[1])]); *b = Some(union(*b, [q[0], q[1], q[0], q[1]])); };
    for inst in playback.instances.iter() {
        if let Some(o) = usize::try_from(inst.outline).ok().and_then(|i| playback.outlines.get(i)) {
            for c in o.contours.iter() {
                pt(inst.transform, c.start, &mut bounds);
                for seg in c.segments.iter() {
                    match *seg { OutlineSegment::Line(a) => pt(inst.transform, a, &mut bounds), OutlineSegment::Cubic(a, b, c) => { pt(inst.transform, a, &mut bounds); pt(inst.transform, b, &mut bounds); pt(inst.transform, c, &mut bounds); } }
                }
            }
        }
    }
    bounds
}

pub(crate) fn text_unplaced_bounds(text: &TextItem, slots: &[Slot]) -> Option<[f64; 4]> {
    let mut bounds = None;
    if let TextState::Editable { frame, result, .. } = &text.state {
        match frame.kind {
            FrameKind::Box => if let Some([w, h]) = frame.size {
                bounds = Some(union(bounds, [0.0, 0.0, w, h]));
            },
            FrameKind::Area => if let Some(regs) = &frame.regions {
                for op in regs.iter().flat_map(|r| r.operands.iter()) {
                    if let Operand::Owned { geometry, transform, .. } = op {
                        bounds = Some(union(bounds, transform.map_bounds(geometry.hull())));
                    }
                }
            },
            FrameKind::Path => if let Some(curve) = &frame.curve {
                bounds = Some(union(bounds, curve.hull()));
            },
            FrameKind::Point => if let Some(res) = result.as_ref() {
                for frag in res.fragments.iter() {
                    let [ox, oy] = frag.origin;
                    bounds = Some(union(bounds, [ox, oy - frag.ascent, ox + 1.0, oy + frag.descent]));
                }
                if res.waits() && let Some(lines) = line_bands(res) { bounds = Some(union(bounds, lines)); }
            },
        }
    }
    let pb = match &text.state {
        TextState::Editable { result: Some(r), .. } => &r.playback,
        TextState::Settled { playback: Some(p) } => p.as_ref(),
        _ => return bounds,
    };
    let known = match slots.get(text.result_slot) { Some(Slot::TextResult(bytes)) => bytes.parsed::<CachedResult>(), _ => None };
    let drawn = known.map_or_else(|| drawn_bounds(pb), |(result, _)| result.drawn_bounds());
    if let Some(drawn) = drawn { bounds = Some(union(bounds, drawn)); }
    fn walk_images(draws: &[ResultDraw], media: &[usize], slots: &[Slot], bounds: &mut Option<[f64; 4]>) {
        for d in draws {
            match d {
                ResultDraw::Image { media_key, transform, .. } => if let Some(Slot::Image(img)) = usize::try_from(*media_key).ok().and_then(|k| media.get(k)).and_then(|&s| slots.get(s)) {
                    let [min, max] = transform.bounds(img.extent); *bounds = Some(union(*bounds, [min[0], min[1], max[0], max[1]]));
                },
                ResultDraw::Group { children, .. } => walk_images(children, media, slots, bounds),
                ResultDraw::Shape { .. } => {}
            }
        }
    }
    walk_images(&pb.ink, &text.media, slots, &mut bounds);
    bounds
}

pub(crate) fn text_local_bounds(text: &TextItem, slots: &[Slot]) -> Option<[f64; 4]> {
    let room = text_unplaced_bounds(text, slots)?;
    match text.outline(room) {
        Some(outline) => super::shape::around(outline.into_iter().map(|p| text.placement.map(p))),
        None => Some(text.placement.map_bounds(room)),
    }
}

pub(super) fn drop_slots(records: &mut [Record], slots: &mut Vec<Slot>, gone: &BTreeSet<usize>) {
    let sorted: Vec<usize> = gone.iter().copied().collect();
    let moved = |slot: &mut usize| *slot -= sorted.partition_point(|gone| *gone < *slot);
    for record in records {
        if let Record::Text(text) = record {
            [&mut text.story_slot, &mut text.result_slot].into_iter().chain(text.media.iter_mut()).for_each(moved);
        }
    }
    let mut slot = 0..;
    slots.retain(|_| slot.next().is_none_or(|slot| !gone.contains(&slot)));
}

pub(super) struct SlotUses { by_texts: Vec<u32>, by_unknown: bool }

impl SlotUses {
    pub(super) fn of(records: &[Record], anchor_unknown: &Unknown, slots: usize) -> Self {
        let unknown = |record: &Record| match record {
            Record::Text(text) => unknown_text_references(text),
            Record::Path(path) => path.references(),
            Record::Group(group) => group_references(group),
            Record::Opaque(opaque) => opaque.references(),
            Record::End => (0, None),
        }.1.is_some();
        let mut uses = Self { by_texts: vec![0; slots], by_unknown: unknown_references(anchor_unknown).1.is_some() || records.iter().any(unknown) };
        records.iter().filter_map(Record::text).for_each(|text| uses.hold(text));
        uses
    }
    fn slots(text: &TextItem) -> impl Iterator<Item = usize> { [text.story_slot, text.result_slot].into_iter().chain(text.media.iter().copied()) }
    pub(super) fn hold(&mut self, text: &TextItem) {
        for slot in Self::slots(text) {
            if slot >= self.by_texts.len() { self.by_texts.resize(slot + 1, 0); }
            self.by_texts[slot] += 1;
        }
    }
    pub(super) fn release(&mut self, text: &TextItem) {
        for slot in Self::slots(text) { self.by_texts[slot] -= 1; }
    }
    pub(super) fn is_free(&self, slot: usize) -> bool { !self.by_unknown && self.by_texts[slot] == 0 }
    pub(super) fn reuse_result<T>(&mut self, text: &mut TextItem, slots: &mut Vec<Slot>, rewrite: impl FnOnce(&mut TextItem, &mut Vec<Slot>) -> Result<T, &'static str>) -> Result<T, &'static str> {
        self.release(text);
        let (before, end) = (text.result_slot, slots.len());
        let done = rewrite(text, slots)?;
        if self.is_free(before) && text.result_slot == end && slots.len() == end + 1 {
            slots.swap_remove(before);
            text.result_slot = before;
        }
        self.hold(text);
        Ok(done)
    }
}

pub(super) fn write_text(
    record: &mut Record, uses: &mut SlotUses, slots: &mut Vec<Slot>, spare_all: &mut BTreeSet<usize>, words: &TextWords<'_>,
) -> Result<Option<PreFrame>, &'static str> {
    let &TextWords { story, frame, result, media, placement, encoded, .. } = words;
    let Record::Text(text) = record else { return Err("Item is not a text"); };
    let placement = placement.map(|p| valid_affine(p).ok_or("Invalid text placement")).transpose()?;
    let (story_res, pre_frame, result_res) = match encoded.cloned() {
        Some(EncodedText { story, frame, result }) => (Some(story), Some(frame), result),
        None => (story.map(Story::canonical_encode_resource).transpose()?, frame.map(encoded_frame).transpose()?, encode_validated_result(result)?),
    };
    uses.release(text);
    let (old_story, old_result) = (text.story_slot, text.result_slot);
    let mut spare: BTreeSet<usize> = media.iter().flat_map(|_| text.media.iter().copied())
        .filter(|&slot| slot != old_story && slot != old_result && uses.is_free(slot)).collect();
    let mut put = |slot: Option<usize>, content| match slot {
        Some(slot) => { slots[slot] = content; slot }
        None => { slots.push(content); slots.len() - 1 }
    };
    if let Some(story) = story_res { text.story_slot = put(Some(old_story).filter(|slot| uses.is_free(*slot)), Slot::TextStory(story)); }
    text.result_slot = put(Some(old_result).filter(|slot| *slot != text.story_slot && uses.is_free(*slot)), Slot::TextResult(result_res));
    if let Some(media) = media { text.media = media.iter().map(|image| put(spare.pop_first(), Slot::Image(image.clone()))).collect(); }
    spare_all.extend(spare);
    if let Some((bytes, ..)) = &pre_frame { text.frame_bytes = bytes.clone(); }
    if let Some(placement) = placement {
        let by = super::shape::origin_shift(text.placement, placement);
        text.placement = placement;
        if let Some(frame) = frame { text.steps = super::shape::steps_for_words(text, by, frame, result); }
    }
    text.state = TextState::Settled { playback: None };
    text.unknown = retained(&text.unknown, true);
    uses.hold(text);
    Ok(pre_frame)
}

impl VectorObject {
    pub fn has_tree_or_text(&self) -> bool { self.chunks().iter().any(|c| c.nesting.has_group || c.summary().newer_required) }
    pub fn has_groups(&self) -> bool { self.chunks().iter().any(|c| c.nesting.has_group) }

    pub fn texts(&self) -> impl Iterator<Item = &TextItem> {
        self.chunks().iter().filter(|c| c.summary().has_texts).flat_map(|c| c.records().iter()).filter_map(Record::text)
    }

    pub fn texts_to_lay_out(&self, before: &Self) -> Vec<ItemId> {
        if !self.has_links() { return Vec::new(); }
        self.texts().filter(|text| before.text_item(text.id)
            .is_some_and(|old| !same_frozen_slot(before.slots().get(old.result_slot), self.slots().get(text.result_slot)))).map(|text| text.id).collect()
    }

    pub fn has_links(&self) -> bool { self.has_tree_or_text() && !self.tree_map().linked_targets.is_empty() }

    pub fn parent_of(&self, id: ItemId) -> Option<Option<ItemId>> {
        if !self.has_groups() { return self.find(id).map(|_| None); }
        self.tree_map().nodes.get(&id).map(|n| n.parent)
    }

    pub fn same_parent(&self, a: ItemId, b: ItemId) -> bool {
        if !self.has_groups() { return true; }
        let tree = self.tree_map();
        tree.nodes.get(&a).map(|n| n.parent) == tree.nodes.get(&b).map(|n| n.parent)
    }

    pub fn subtree_balloon_ids(&self, ids: &BTreeSet<ItemId>) -> BTreeSet<ItemId> {
        if ids.is_empty() { return BTreeSet::new(); }
        if !self.has_groups() {
            return self.selected_paths(ids).into_iter().filter(|(_, p)| p.balloon.is_some()).map(|(_, p)| p.id).collect();
        }
        let tree = self.tree_map();
        let mut out = BTreeSet::new();
        for id in self.topmost_items(ids) {
            let Some(&node) = tree.nodes.get(&id) else { continue };
            for (_, rec) in self.records_range(node.start, node.end) {
                if let Record::Path(p) = rec && p.balloon.is_some() { out.insert(p.id); }
            }
        }
        out
    }

    pub fn is_group(&self, id: ItemId) -> bool {
        self.has_groups() && self.tree_map().groups.contains_key(&id)
    }

    pub fn valid_group_scope(&self, scope: &[ItemId]) -> Vec<ItemId> {
        if scope.is_empty() || !self.has_groups() { return Vec::new(); }
        let (tree, mut out, mut parent) = (self.tree_map(), Vec::with_capacity(scope.len()), None);
        for &gid in scope {
            let valid = tree.nodes.get(&gid).is_some_and(|n| !n.opaque_contained && n.parent == parent)
                && tree.groups.get(&gid).is_some_and(|g| g.pickable);
            if !valid { break; }
            out.push(gid);
            parent = Some(gid);
        }
        out
    }

    pub fn direct_child_in_scope(&self, id: ItemId, scope: &[ItemId]) -> Option<ItemId> {
        if scope.is_empty() && !self.has_groups() { return self.find(id).map(|_| id); }
        self.tree_map().direct_child_in_scope(id, scope.last().copied())
    }

    pub fn direct_children_in_scope(&self, ids: &BTreeSet<ItemId>, scope: &[ItemId]) -> BTreeSet<ItemId> {
        if ids.is_empty() { return BTreeSet::new(); }
        if scope.is_empty() && !self.has_groups() { return ids.clone(); }
        let (tree, target) = (self.tree_map(), scope.last().copied());
        ids.iter().filter_map(|&id| tree.direct_child_in_scope(id, target)).collect()
    }

    pub fn has_pickable_in_scope(&self, scope: &[ItemId]) -> bool {
        if scope.is_empty() && !self.has_tree_or_text() {
            return self.paths().any(|(_, p)| p.pickable());
        }
        !self.tree_map().pickable_in(scope).is_empty()
    }

    pub fn pickable_children_in_scope(&self, scope: &[ItemId]) -> BTreeSet<ItemId> {
        if scope.is_empty() && !self.has_tree_or_text() {
            return self.paths().filter(|(_, p)| p.pickable()).map(|(_, p)| p.id).collect();
        }
        self.tree_map().pickable_in(scope).iter().copied().collect()
    }

    pub fn subtree_paths_with_transforms(&self, ids: &BTreeSet<ItemId>) -> Vec<(Position, &PathItem, Affine64)> {
        if ids.is_empty() { return Vec::new(); }
        if !self.has_tree_or_text() { return self.selected_paths(ids).into_iter().map(|(pos, p)| (pos, p, self.transform())).collect(); }
        let tree = self.tree_map();
        let (mut out, mut stack) = (Vec::new(), Vec::<(bool, Option<Affine64>)>::new());
        for id in self.topmost_items(ids) {
            let Some(&node) = tree.nodes.get(&id) else { continue };
            if tree.ancestor_hidden(node.parent) { continue; }
            let Some(base) = tree.parent_affine(node.parent).and_then(|pm| valid_affine(self.transform().compose(pm))) else { continue };
            stack.clear();
            for (pos, rec) in self.records_range(node.start, node.end) {
                let (hid, cur_m) = stack.last().copied().unwrap_or((false, Some(base)));
                match rec {
                    Record::Path(p) if !hid && !p.hidden => if let Some(m) = cur_m { out.push((pos, p, m)); },
                    Record::Group(g) => stack.push((hid || g.hidden, cur_m.and_then(|m| valid_affine(m.compose(g.placement).compose(g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())?))))),
                    Record::Opaque(o) if o.kind & PARENT != 0 => stack.push((true, None)),
                    Record::End => { stack.pop(); }
                    _ => {}
                }
            }
        }
        out
    }

    pub fn edit_paths_tree(&self, changes: BTreeMap<Position, Option<PathItem>>) -> Result<Self, &'static str> {
        if changes.is_empty() { return Ok(self.clone()); }
        if !self.has_tree_or_text() { return Ok(self.replace(changes.into_iter().map(|(pos, p)| (pos, p.map(Record::Path))))); }
        let (mut by_id, mut detached) = (HashMap::with_capacity_and_hasher(changes.len(), IdBuild::default()), IdSet::with_hasher(IdBuild::default()));
        for (pos, rep) in changes {
            let old = self.record(pos).and_then(Record::path).ok_or("Path not found")?;
            if rep.as_ref().is_none_or(|n| n.geometry != old.geometry || n.fill_rule != old.fill_rule || n.clip != old.clip || n.balloon != old.balloon) { detached.insert(old.id); }
            by_id.insert(old.id, rep);
        }
        self.detach_and_apply_path_edit(&detached, true, |records| {
            let mut out = Vec::with_capacity(records.len());
            for r in records.drain(..) {
                if let Record::Path(p) = &r && let Some(rep) = by_id.remove(&p.id) { out.extend(rep.map(Record::Path)); } else { out.push(r); }
            }
            *records = out;
            Ok(())
        })
    }

    pub fn topmost_items(&self, ids: &BTreeSet<ItemId>) -> Vec<ItemId> {
        if ids.is_empty() { return Vec::new(); }
        if !self.has_groups() {
            return self.ordered(ids).into_iter().filter_map(|p| self.record(p)?.id()).collect();
        }
        let tree = self.tree_map();
        let mut found: Vec<(Position, ItemId)> = ids.iter().filter_map(|&id| {
            let node = tree.nodes.get(&id)?;
            if node.opaque_contained { return None; }
            let mut anc = node.parent;
            while let Some(gid) = anc {
                if ids.contains(&gid) { return None; }
                anc = tree.nodes.get(&gid).and_then(|n| n.parent);
            }
            Some((node.start, id))
        }).collect();
        found.sort_unstable_by_key(|&(pos, _)| pos);
        found.into_iter().map(|(_, id)| id).collect()
    }

    pub fn pickable_topmost_items(&self) -> BTreeSet<ItemId> { self.pickable_children_in_scope(&[]) }

    pub fn balloon_stays_whole(&self, id: ItemId, by: Affine64) -> bool {
        let Some((path, placed)) = self.path_item(id).zip(self.effective_placement(id)) else { return true };
        placed.inverse().is_none_or(|back| path.transformed(back.compose(by).compose(placed), true).is_ok())
    }
    pub fn effective_placement(&self, id: ItemId) -> Option<Affine64> {
        let tree = self.tree_map();
        let node = tree.nodes.get(&id)?;
        let leaf = match self.record(node.start)? {
            Record::Path(_) => Affine64::default(),
            Record::Text(t) => t.placement,
            Record::Group(g) => g.placement,
            _ => return None,
        };
        valid_affine(tree.parent_affine(node.parent)?.compose(leaf))
    }

    pub fn outer_placement(&self, id: ItemId) -> Option<Affine64> {
        if !self.has_groups() { return self.find(id).map(|_| self.transform()); }
        self.outer_placement_in(&self.tree_map(), id)
    }
    fn outer_placement_in(&self, tree: &TreeMap, id: ItemId) -> Option<Affine64> {
        valid_affine(self.transform().compose(tree.parent_affine(tree.nodes.get(&id)?.parent)?))
    }

    pub fn path_placements(&self, paths: &[PathItem]) -> Vec<Affine64> {
        let tree = self.has_groups().then(|| self.tree_map());
        paths.iter().map(|path| tree.as_ref().and_then(|tree| self.outer_placement_in(tree, path.id)).unwrap_or_else(|| self.transform())).collect()
    }

    pub fn has_unset_texts(&self) -> bool { self.chunks().iter().any(|chunk| chunk.summary().has_unset_texts) }

    pub fn unset_texts(&self) -> Vec<(ItemId, [f64; 4])> {
        if !self.has_unset_texts() { return Vec::new(); }
        let tree = self.tree_map();
        self.records().filter_map(|(_, r)| r.text()).filter(|t| t.is_unset() && tree.nodes.get(&t.id).is_some_and(|n| !n.opaque_contained)).map(|t| {
            let room = text_unplaced_bounds(t, self.slots()).unwrap_or([0.; 4]);
            (t.id, self.effective_placement(t.id).unwrap_or_default().map_bounds(room))
        }).collect()
    }

    pub fn with_text(&self, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<(Self, ItemId), &'static str> {
        self.add_text(None, story, frame, result, media, placement)
    }

    pub fn text_for_path(&self, path: ItemId, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<(Self, ItemId), &'static str> {
        self.add_text(Some(path), story, frame, result, media, placement)
    }

    pub fn path_for_text(&self, id: ItemId) -> Option<&PathItem> {
        let path = self.record(self.find(id)?)?.path()?;
        let used = path.balloon.is_some() || path.clip.is_some() || self.has_tree_or_text() && self.tree_map().linked_targets.contains(&id);
        (path.pickable() && !used).then_some(path)
    }

    fn add_text(&self, path: Option<ItemId>, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<(Self, ItemId), &'static str> {
        let placement = valid_affine(placement).ok_or("Invalid text placement")?;
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let EncodedText { story: story_res, frame: pre_frame, result: result_res } = EncodedText::new(story, frame, result)?;
        let id = self.allocate_id();
        let mut slots = self.slots().to_vec();
        let story_slot = slots.len();
        slots.push(Slot::TextStory(story_res));
        let result_slot = slots.len();
        slots.push(Slot::TextResult(result_res));
        let mut text = TextItem::new(id, story_slot, result_slot, pre_frame.0.clone());
        text.placement = placement;
        text.media = (slots.len()..slots.len() + media.len()).collect();
        slots.extend(media.iter().cloned().map(Slot::Image));
        let text = Record::Text(Box::new(text));
        let mut records: Vec<Record> = Vec::with_capacity(self.record_count() + 1);
        if path.is_none() { records.push(text.clone()); }
        records.extend(self.records().map(|(_, r)| r.clone()));
        if let Some(path) = path {
            self.path_for_text(path).ok_or("A text cannot replace this path")?;
            let at = records.iter().position(|record| record.path().is_some_and(|other| other.id == path)).ok_or("Item not found")?;
            records[at] = text;
        }
        let next = finalize_tree_with_frames(self, records, slots, id.0 + 1, vec![pre_frame])?;
        if next.find(id).and_then(|p| next.record(p)).and_then(Record::text).is_none_or(|t| t.state.is_settled()) {
            return Err("Text story, frame and result do not match");
        }
        Ok((next, id))
    }

    pub fn replace_text(&self, id: ItemId, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<Self, &'static str> {
        let flat = FlatTree::from_object(self);
        if flat.opaque_contained(id) { return Err("Cannot edit text inside an opaque container"); }
        commit_with_words(self, flat.records, self.slots().to_vec(), self.next_item(), &[TextWords { id, story: Some(story), frame: Some(frame), result, media: Some(media), placement: Some(placement), encoded: None }])
    }

    pub fn encoded_text(&self, id: ItemId) -> Option<EncodedText> {
        let text = self.text_item(id)?;
        let TextState::Editable { frame, .. } = &text.state else { return None };
        let (Slot::TextStory(story), Slot::TextResult(result)) = (self.slots().get(text.story_slot)?, self.slots().get(text.result_slot)?) else { return None };
        let last_link = frame.linked_operands().map(|(link, ..)| link).max();
        Some(EncodedText { story: story.clone(), frame: (text.frame_bytes.clone(), frame.clone(), last_link), result: result.clone() })
    }

    fn edit_item(&self, id: ItemId, edit: impl FnOnce(&mut Record) -> Result<(), &'static str>) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        let idx = flat.span(id).ok_or("Item not found")?.0;
        edit(&mut flat.records[idx])?;
        finalize_tree(self, flat.records, self.slots().to_vec(), self.next_item())
    }

    pub fn group_items(&self, ids: &BTreeSet<ItemId>) -> Result<(Self, ItemId), &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Err("Select items to group"); }
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|&id| flat.opaque_contained(id)) { return Err("Cannot group items inside an opaque container"); }
        let target_parent = flat.parent(topmost[0]).ok_or("Item not found")?;
        let target_inv = flat.parent_affine(target_parent).ok_or("Cannot group across nonlinear group steps")?.inverse().ok_or("Target group placement is singular")?;
        let group_id = self.allocate_id();
        let (first_start, mut spans, mut payload) = (flat.span(topmost[0]).ok_or("Item not found")?.0, Vec::with_capacity(topmost.len()), vec![Record::Group(GroupItem::new(group_id))]);
        for &id in &topmost {
            let (s, e) = flat.span(id).ok_or("Item not found")?;
            let mut slice = flat.records[s..=e].to_vec();
            let p = flat.parent(id).ok_or("Item not found")?;
            if p != target_parent {
                let delta = valid_affine(target_inv.compose(flat.parent_affine(p).ok_or("Cannot move across nonlinear group steps")?)).ok_or("Invalid relative placement")?;
                transform_root_record(&mut slice[0], delta, true)?;
            }
            spans.push((s, e));
            payload.extend(slice);
        }
        payload.push(Record::End);
        let out = rebuild_without(&flat.records, &spans, Some((first_start, payload)));
        Ok((finalize_move(self, out, self.slots().to_vec(), group_id.0 + 1)?, group_id))
    }

    pub fn can_ungroup(&self, id: ItemId) -> bool {
        self.has_groups() && self.tree_map().groups.get(&id).is_some_and(|g| g.can_ungroup)
    }

    pub fn ungroup_item(&self, id: ItemId) -> Result<(Self, Vec<ItemId>), &'static str> {
        if !self.can_ungroup(id) {
            return Err("Ungroup requires a group with no clip, no steps and full opacity");
        }
        self.ungroup_items_ordered(&BTreeSet::from([id]))
    }

    pub fn ungroup_items(&self, ids: &BTreeSet<ItemId>) -> Result<(Self, BTreeSet<ItemId>), &'static str> {
        let (next, parts) = self.ungroup_items_ordered(ids)?;
        Ok((next, parts.into_iter().collect()))
    }

    fn ungroup_items_ordered(&self, ids: &BTreeSet<ItemId>) -> Result<(Self, Vec<ItemId>), &'static str> {
        let (mut to_ungroup, mut kept) = (IdSet::with_hasher(IdBuild::default()), IdSet::with_hasher(IdBuild::default()));
        for id in self.topmost_items(ids) {
            if self.can_ungroup(id) { to_ungroup.insert(id); } else { kept.insert(id); }
        }
        if to_ungroup.is_empty() {
            return Err("Ungroup requires a group with no clip, no steps and full opacity");
        }
        let flat = FlatTree::from_object(self);
        let mut out = Vec::with_capacity(flat.records.len().saturating_sub(to_ungroup.len() * 2));
        let mut selected = Vec::new();
        let mut i = 0;
        while i < flat.records.len() {
            if let Record::Group(g) = &flat.records[i] && to_ungroup.contains(&g.id) {
                let (_, ge) = flat.span(g.id).ok_or("Group not found")?;
                for (cs, ce) in flat.direct_children(Some(g.id)) {
                    let mut first = flat.records[cs].clone();
                    if let Some(cid) = first.id() { selected.push(cid); }
                    transform_root_record(&mut first, g.placement, true)?;
                    if g.hidden {
                        match &mut first {
                            Record::Path(p) => p.hidden = true,
                            Record::Text(t) => t.hidden = true,
                            Record::Group(cg) => cg.hidden = true,
                            _ => {}
                        }
                    }
                    if g.locked {
                        match &mut first {
                            Record::Path(p) => p.locked = true,
                            Record::Text(t) => t.locked = true,
                            Record::Group(cg) => cg.locked = true,
                            _ => {}
                        }
                    }
                    out.push(first);
                    out.extend_from_slice(&flat.records[cs + 1..=ce]);
                }
                i = ge + 1;
            } else {
                if let Some(id) = flat.records[i].id() && kept.contains(&id) { selected.push(id); }
                out.push(flat.records[i].clone());
                i += 1;
            }
        }
        Ok((finalize_move(self, out, self.slots().to_vec(), self.next_item())?, selected))
    }

    pub fn move_items(&self, ids: &BTreeSet<ItemId>, target: TreeTarget) -> Result<Self, &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok(self.clone()); }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|&id| flat.opaque_contained(id)) { return Err("Cannot move items inside an opaque container"); }
        let mut moving_all = IdSet::with_hasher(IdBuild::default());
        for &id in &topmost { let (s, e) = flat.span(id).ok_or("Item not found")?; flat.subtree_ids(s, e, &mut moving_all); }
        let (target_parent, insert_index) = match target {
            TreeTarget::RootIndex(idx) => (None, idx),
            TreeTarget::InsideGroup { group, index } => {
                if moving_all.contains(&group) { return Err("A group cannot move inside itself"); }
                let (s, _) = flat.span(group).ok_or("Destination group not found")?;
                if !matches!(flat.records[s], Record::Group(_)) { return Err("Destination is not a group"); }
                (Some(group), index)
            }
            TreeTarget::Before(anchor) | TreeTarget::After(anchor) => {
                if moving_all.contains(&anchor) { return Err("Cannot move items relative to themselves"); }
                let parent = flat.parent(anchor).ok_or("Destination item not found")?;
                if flat.opaque_contained(anchor) { return Err("Cannot move into an opaque container"); }
                let pos = flat.direct_children(parent).iter().position(|&(s, _)| flat.records[s].id() == Some(anchor)).ok_or("Destination item not found")?;
                (parent, pos + usize::from(matches!(target, TreeTarget::After(_))))
            }
        };
        let target_inv = flat.parent_affine(target_parent).ok_or("Cannot move across nonlinear group steps")?.inverse().ok_or("Destination group placement is singular")?;
        let (mut moved_slices, mut moving_spans) = (Vec::new(), Vec::with_capacity(topmost.len()));
        for &id in &topmost {
            let (s, e) = flat.span(id).ok_or("Item not found")?;
            moving_spans.push((s, e));
            let mut slice = flat.records[s..=e].to_vec();
            let p = flat.parent(id).ok_or("Item not found")?;
            if p != target_parent {
                let delta = valid_affine(target_inv.compose(flat.parent_affine(p).ok_or("Cannot move across nonlinear group steps")?)).ok_or("Invalid relative placement")?;
                transform_root_record(&mut slice[0], delta, true)?;
            }
            moved_slices.extend(slice);
        }
        let sibs = flat.direct_children(target_parent);
        if insert_index > sibs.len() { return Err("Move target index out of range"); }
        let insert_at = if insert_index < sibs.len() { sibs[insert_index].0 } else { target_parent.map_or(flat.records.len(), |gid| flat.span(gid).unwrap().1) };
        let out = rebuild_without(&flat.records, &moving_spans, Some((insert_at, moved_slices)));
        finalize_move(self, out, self.slots().to_vec(), self.next_item())
    }

    pub fn remove_items(&self, ids: &BTreeSet<ItemId>) -> Result<Self, &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok(self.clone()); }
        if !self.has_tree_or_text() {
            return Ok(self.replace(self.positions(ids).into_iter().flat_map(|(c, is)| is.into_iter().map(move |i| (Position { chunk: c as u32, index: i as u32 }, None)))));
        }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|&id| flat.opaque_contained(id)) { return Err("Cannot remove items inside an opaque container"); }
        let (mut spans, mut removed_ids) = (Vec::with_capacity(topmost.len()), IdSet::with_hasher(IdBuild::default()));
        for &id in &topmost { let (s, e) = flat.span(id).ok_or("Item not found")?; spans.push((s, e)); flat.subtree_ids(s, e, &mut removed_ids); }
        let mut out = rebuild_without(&flat.records, &spans, None);
        let mut slots = self.slots().to_vec();
        detach_texts(self, &flat.tree, &mut out, &removed_ids, &mut slots, true)?;
        finalize_tree(self, out, slots, self.next_item())
    }

    pub(super) fn with_records_for(&self, id: ItemId, records: Vec<Record>, next_item: u64) -> Result<Self, &'static str> {
        let flat = FlatTree::from_object(self);
        if flat.opaque_contained(id) { return Err("Cannot replace an item inside an opaque container"); }
        let span = flat.span(id).ok_or("Item not found")?;
        let out = rebuild_without(&flat.records, &[span], Some((span.0, records)));
        finalize_tree(self, out, self.slots().to_vec(), next_item)
    }

    pub fn place_item(&self, id: ItemId, placement: Affine64) -> Result<Self, &'static str> {
        let placement = valid_affine(placement).ok_or("Invalid item placement")?;
        self.edit_item(id, |r| match r {
            Record::Text(t) => { t.placement = placement; t.unknown = retained(&t.unknown, true); Ok(()) }
            Record::Group(g) => { g.placement = placement; g.unknown = retained(&g.unknown, true); Ok(()) }
            _ => Err("Placement applies to text and group items"),
        })
    }

    pub fn set_item_steps(&self, id: ItemId, steps: Option<Arc<StepList>>) -> Result<Self, &'static str> { self.set_items_steps([(id, steps)]) }

    pub fn set_items_steps(&self, items: impl IntoIterator<Item = (ItemId, Option<Arc<StepList>>)>) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        for (id, steps) in items {
            let steps = steps.filter(|s| !is_plain_contents_steps(s));
            let at = flat.span(id).ok_or("Item not found")?.0;
            let (held, unknown) = match &mut flat.records[at] {
                Record::Text(text) => { if let Some(steps) = &steps { validate_steps(steps, true, text.media.len())?; } (&mut text.steps, &mut text.unknown) }
                Record::Group(group) => { if let Some(steps) = &steps { validate_steps(steps, false, 0)?; } (&mut group.steps, &mut group.unknown) }
                _ => return Err("Steps apply to text and group items"),
            };
            (*held, *unknown) = (steps, retained(unknown, true));
        }
        finalize_tree(self, flat.records, self.slots().to_vec(), self.next_item())
    }

    pub fn set_item_clip(&self, id: ItemId, clip: Option<Arc<(PathGeometry, FillRule)>>) -> Result<Self, &'static str> {
        if let Some(c) = &clip {
            if c.0.anchor_count() > crate::package::vector_records::MAX_PATH_ANCHORS { return Err("Clip exceeds anchor admission"); }
            if !c.0.subpaths().iter().all(|s| s.closed) { return Err("Clip must be closed"); }
        }
        self.edit_item(id, |r| match r {
            Record::Path(p) => { p.clip = clip; p.unknown = retained(&p.unknown, true); Ok(()) }
            Record::Group(g) => { g.clip = clip; g.unknown = retained(&g.unknown, true); Ok(()) }
            _ => Err("Clips apply to path and group items"),
        })
    }

    pub fn set_group_opacity(&self, id: ItemId, opacity: f64) -> Result<Self, &'static str> {
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) { return Err("Invalid group opacity"); }
        self.edit_item(id, |r| match r {
            Record::Group(g) => { g.opacity = canon_f64(opacity); g.unknown = retained(&g.unknown, true); Ok(()) }
            _ => Err("Opacity applies to group items"),
        })
    }

    pub(super) fn transform_each_tree_item(&self, moves: impl IntoIterator<Item = (ItemId, Affine64)>, scale_widths: bool) -> Result<Self, &'static str> {
        let mut by_id: HashMap<ItemId, Affine64, IdBuild> = HashMap::with_hasher(IdBuild::default());
        for (id, affine) in moves {
            by_id.insert(id, valid_affine(affine).ok_or("Invalid transform")?);
        }
        if by_id.is_empty() { return Ok(self.clone()); }
        let ids: BTreeSet<ItemId> = by_id.keys().copied().collect();
        let topmost = self.topmost_items(&ids);
        if topmost.is_empty() || topmost.iter().all(|id| by_id[id].is_identity()) { return Ok(self.clone()); }
        let mut flat = FlatTree::from_object(self);
        if topmost.iter().any(|&id| flat.opaque_contained(id)) { return Err("Cannot transform items inside an opaque container"); }
        let mut moving_ids = IdSet::with_hasher(IdBuild::default());
        let mut co_move_balloons: HashMap<ItemId, Affine64, IdBuild> = HashMap::with_hasher(IdBuild::default());
        for &id in &topmost { let (s, e) = flat.span(id).ok_or("Item not found")?; flat.subtree_ids(s, e, &mut moving_ids); }
        let conjugate = |flat: &FlatTree, parent: Option<ItemId>, affine: Affine64| -> Result<Affine64, &'static str> {
            let pm = flat.parent_affine(parent).ok_or("Cannot transform across nonlinear group steps")?;
            valid_affine(pm.inverse().ok_or("Singular group placement")?.compose(affine).compose(pm)).ok_or("Invalid local transform")
        };
        let mut plans = Vec::with_capacity(topmost.len());
        for &id in &topmost {
            let affine = by_id[&id];
            if affine.is_identity() { continue; }
            let local_m = conjugate(&flat, flat.parent(id).ok_or("Item not found")?, affine)?;
            let (s, e) = flat.span(id).ok_or("Item not found")?;
            for r in &flat.records[s..=e] { if let Record::Path(p) = r && p.balloon.is_some() { co_move_balloons.insert(p.id, affine); } }
            plans.push((s, local_m));
        }
        let mut co_moves = Vec::new();
        if !co_move_balloons.is_empty() {
            for (i, r) in flat.records.iter().enumerate() {
                let Record::Text(t) = r else { continue };
                if t.state.is_settled() { continue; }
                let Some(&affine) = t.region_links().find_map(|(id, _)| co_move_balloons.get(&id)) else { continue };
                let parent = flat.parent(t.id).ok_or("Item not found")?;
                let local_m = if moving_ids.contains(&t.id) { None } else { Some(conjugate(&flat, parent, affine)?) };
                let by = if affine.is_turn_and_even_scale() { None } else {
                    let [x0, y0, x1, y1] = text_unplaced_bounds(t, self.slots()).unwrap_or_default();
                    let before = flat.parent_affine(parent).ok_or("Cannot transform across nonlinear group steps")?.compose(t.placement);
                    Some(upright(affine, before, [0.5 * (x0 + x1), 0.5 * (y0 + y1)]).ok_or("Invalid text placement")?)
                };
                co_moves.push((i, local_m, by, !affine.is_similarity()));
            }
        }
        for (s, local_m) in plans {
            transform_root_record(&mut flat.records[s], local_m, scale_widths)?;
        }
        let (mut slots, mut grown) = (self.slots().to_vec(), Vec::new());
        let mut uses = co_moves.iter().any(|&(.., pulled)| pulled).then(|| SlotUses::of(&flat.records, self.anchor_unknown(), slots.len()));
        for (i, local_m, by, pulled) in co_moves {
            if let Some(local_m) = local_m { transform_root_record(&mut flat.records[i], local_m, scale_widths)?; }
            let Record::Text(t) = &mut flat.records[i] else { continue };
            if let Some(uses) = uses.as_mut().filter(|_| pulled) { grown.extend(fix_grown_size(t, uses, &mut slots)?); }
            if let Some(by) = by { turn_words(t, by)?; }
        }
        for (id, key) in grown {
            let at = flat.span(id).ok_or("Item not found")?.0;
            if let Record::Path(p) = &flat.records[at] && let Some(recipe) = &p.balloon && let Some(body) = recipe.body(key).filter(|body| body.scale != 1.) {
                flat.records[at] = Record::Path(p.with_balloon(recipe.resize_body(key, baked_body_frame(body))?)?);
            }
        }
        finalize_move(self, flat.records, slots, self.next_item())
    }

    pub(crate) fn arrange_tree_items(&self, ids: &BTreeSet<ItemId>, arrange: Arrange) -> Self {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return self.clone(); }
        let flat = FlatTree::from_object(self);
        let selected: IdSet = topmost.iter().copied().collect();
        let parents: BTreeSet<Option<ItemId>> = topmost.iter().filter(|&&id| !flat.opaque_contained(id)).filter_map(|&id| flat.parent(id)).collect();
        let mut overrides = HashMap::new();
        for parent in parents {
            let sibs = flat.direct_children(parent);
            let is_sel = |&(s, _): &(usize, usize)| flat.records[s].id().is_some_and(|id| selected.contains(&id));
            let mut next = sibs.clone();
            match arrange {
                Arrange::Front => { let (sel, rest): (Vec<_>, Vec<_>) = sibs.iter().copied().partition(is_sel); next = sel.into_iter().chain(rest).collect(); }
                Arrange::Back => { let (sel, rest): (Vec<_>, Vec<_>) = sibs.iter().copied().partition(is_sel); next = rest.into_iter().chain(sel).collect(); }
                Arrange::Forward => for i in 1..next.len() { if is_sel(&next[i]) && !is_sel(&next[i - 1]) { next.swap(i - 1, i); } },
                Arrange::Backward => for i in (0..next.len().saturating_sub(1)).rev() { if is_sel(&next[i]) && !is_sel(&next[i + 1]) { next.swap(i, i + 1); } },
            }
            if next != sibs { overrides.insert(parent, next); }
        }
        if overrides.is_empty() { return self.clone(); }
        fn emit(flat: &FlatTree, parent: Option<ItemId>, overrides: &HashMap<Option<ItemId>, Vec<(usize, usize)>>, out: &mut Vec<Record>) {
            for (s, e) in overrides.get(&parent).cloned().unwrap_or_else(|| flat.direct_children(parent)) {
                match &flat.records[s] {
                    Record::Group(g) => { out.push(Record::Group(g.clone())); emit(flat, Some(g.id), overrides, out); out.push(Record::End); }
                    _ => out.extend_from_slice(&flat.records[s..=e]),
                }
            }
        }
        let mut out = Vec::with_capacity(flat.records.len());
        emit(&flat, None, &overrides, &mut out);
        finalize_tree(self, out, self.slots().to_vec(), self.next_item()).unwrap_or_else(|_| self.clone())
    }

    pub(crate) fn detach_and_apply_path_edit(&self, changed: &IdSet, drop_links: bool, edit: impl FnOnce(&mut Vec<Record>) -> Result<(), &'static str>) -> Result<Self, &'static str> {
        let (mut flat, mut slots) = (FlatTree::from_object(self), self.slots().to_vec());
        detach_texts(self, &flat.tree, &mut flat.records, changed, &mut slots, drop_links)?;
        edit(&mut flat.records)?;
        finalize_tree(self, flat.records, slots, self.next_item())
    }

    pub fn copy_items_into(&self, ids: &BTreeSet<ItemId>, target: &VectorObject, affine: Option<Affine64>) -> Result<(BTreeSet<ItemId>, VectorObject), &'static str> {
        self.copy_items_into_parent(ids, target, affine, None)
    }

    pub fn copy_items_into_parent(&self, ids: &BTreeSet<ItemId>, target: &VectorObject, affine: Option<Affine64>, target_parent: Option<ItemId>) -> Result<(BTreeSet<ItemId>, VectorObject), &'static str> {
        if target_parent.is_none() && !self.has_tree_or_text() && self.slots().is_empty() {
            let (fresh, records) = self.copy_paths_into(self.selected(ids), target, affine)?;
            return Ok((fresh, target.insert_front(records)));
        }
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok((BTreeSet::new(), target.clone())); }
        let flat = FlatTree::from_object(self);
        let target_flat = target_parent.map(|_| FlatTree::from_object(target));
        let (target_inv, target_insert_at) = match (target_parent, &target_flat) {
            (Some(gid), Some(tf)) => {
                if tf.opaque_contained(gid) { return Err("Cannot copy into an opaque container"); }
                let (gs, _) = tf.span(gid).ok_or("Destination group not found")?;
                if !matches!(tf.records[gs], Record::Group(_)) { return Err("Destination is not a group"); }
                let inv = tf.parent_affine(Some(gid)).ok_or("Cannot copy into nonlinear group steps")?.inverse().ok_or("Destination group placement is singular")?;
                (inv, Some(gs + 1))
            }
            _ => (Affine64::default(), None),
        };
        if topmost.iter().any(|&id| flat.opaque_contained(id)) { return Err("Copy the whole layer to include settled or opaque items"); }
        let (mut copied_ids, mut id_count) = (IdSet::with_hasher(IdBuild::default()), 0u64);
        for &id in &topmost {
            let (s, e) = flat.span(id).ok_or("Item not found")?;
            for r in &flat.records[s..=e] {
                match r {
                    Record::Opaque(_) => return Err("Copy the whole layer to include settled or opaque items"),
                    Record::Text(t) if t.state.is_settled() => return Err("Copy the whole layer to include settled or opaque items"),
                    Record::Path(_) | Record::Text(_) | Record::Group(_) => { copied_ids.insert(r.id().unwrap()); id_count += 1; }
                    Record::End => {}
                }
            }
        }
        if u64::MAX - target.next_item() < id_count { return Err("No vector item identities remain"); }
        let extra_m = match affine { Some(m) => valid_affine(m).ok_or("Invalid copy transform")?, None => Affine64::default() };
        let (mut new_slots, share_slots, mut slot_map) = (target.slots().to_vec(), self.same_root(target) || self.shares_slots(target), HashMap::new());
        let mut import_slot = |old: usize, dst: &mut Vec<Slot>| -> Result<usize, &'static str> {
            if share_slots { return Ok(old); }
            if let Some(&ni) = slot_map.get(&old) { return Ok(ni); }
            let s = self.slots().get(old).ok_or("Missing source slot")?;
            let ni = dst.iter().position(|d| same_frozen_slot(Some(d), Some(s))).unwrap_or_else(|| { let i = dst.len(); dst.push(s.clone()); i });
            slot_map.insert(old, ni);
            Ok(ni)
        };
        let (mut id_map, mut alloc) = (HashMap::with_capacity_and_hasher(copied_ids.len(), IdBuild::default()), target.allocate_ids());
        let (mut slices, mut detach_all, mut clipped_paths, mut linked_copied) = (
            Vec::with_capacity(topmost.len()), IdSet::with_hasher(IdBuild::default()),
            IdSet::with_hasher(IdBuild::default()), IdSet::with_hasher(IdBuild::default()),
        );
        for &id in &topmost {
            let (s, e) = flat.span(id).ok_or("Item not found")?;
            let p = flat.parent(id).ok_or("Item not found")?;
            let clipped_parent = flat.has_clipped_ancestor(p);
            let delta = valid_affine(target_inv.compose(extra_m).compose(flat.parent_affine(p).ok_or("Cannot copy out of a nonlinear group step")?)).ok_or("Invalid copy placement")?;
            let slice = flat.records[s..=e].to_vec();
            for r in &slice {
                if let Some(old_id) = r.id() { id_map.insert(old_id, alloc.next().ok_or("No vector item identities remain")?); }
                if clipped_parent && let Record::Path(p) = r { clipped_paths.insert(p.id); }
                if let Record::Text(t) = r {
                    if let TextState::Editable { frame, .. } = &t.state && (frame.regions.is_some() || frame.exclusions.is_some()) {
                        if clipped_parent { return Err("Cannot copy a clipped region text without its clipping group"); }
                        for (link, _, _) in frame.linked_operands() {
                            if let Some(&tid) = usize::try_from(link).ok().and_then(|i| t.links.get(i)) && copied_ids.contains(&tid) { linked_copied.insert(tid); }
                        }
                    }
                    detach_all.extend(t.links.iter().copied().filter(|l| !copied_ids.contains(l)));
                }
            }
            slices.push((slice, delta));
        }
        if linked_copied.iter().any(|id| clipped_paths.contains(id)) {
            return Err("Cannot copy a linked path out of its clipping group");
        }
        let mut copied_records = Vec::new();
        for (mut slice, delta) in slices {
            for r in &mut slice {
                if let Record::Text(t) = r {
                    let before_slots = new_slots.len();
                    if !detach_all.is_empty() { detach_text_targets(self, &flat.tree, t, &detach_all, &mut new_slots, true)?; }
                    let res_fresh = new_slots.len() > before_slots && t.result_slot >= before_slots;
                    t.story_slot = import_slot(t.story_slot, &mut new_slots)?;
                    if !res_fresh { t.result_slot = import_slot(t.result_slot, &mut new_slots)?; }
                    t.media = t.media.iter().map(|&slot| import_slot(slot, &mut new_slots)).collect::<Result<Vec<_>, _>>()?.into();
                    t.links = t.links.iter().map(|id| *id_map.get(id).unwrap_or(id)).collect();
                    if !self.same_root(target) { t.unknown = detach_unknown_outer(&t.unknown, !share_slots)?; }
                }
            }
            transform_root_record(&mut slice[0], delta, true)?;
            for r in &mut slice {
                match r {
                    Record::Text(t) => t.id = id_map[&t.id],
                    Record::Path(p) => { if !self.same_root(target) { *p = p.detached(!share_slots); p.unknown = detach_unknown_outer(&p.unknown, !share_slots)?; } p.id = id_map[&p.id]; p.unknown = retained(&p.unknown, true); }
                    Record::Group(g) => { if !self.same_root(target) { g.unknown = detach_unknown_outer(&g.unknown, !share_slots)?; } g.id = id_map[&g.id]; g.unknown = retained(&g.unknown, true); }
                    _ => {}
                }
            }
            copied_records.extend(slice);
        }
        let final_records = if let Some(at) = target_insert_at {
            let tf = target_flat.as_ref().unwrap();
            let mut out = Vec::with_capacity(tf.records.len() + copied_records.len());
            out.extend_from_slice(&tf.records[..at]);
            out.extend(copied_records);
            out.extend_from_slice(&tf.records[at..]);
            out
        } else {
            copied_records.extend(target.records().map(|(_, r)| r.clone()));
            copied_records
        };
        let fresh_topmost = topmost.into_iter().map(|id| id_map[&id]).collect();
        Ok((fresh_topmost, finalize_tree(target, final_records, new_slots, target.next_item().saturating_add(id_count))?))
    }

    pub fn item_bounds(&self, id: ItemId) -> Option<[f64; 4]> {
        if !self.has_tree_or_text() {
            return self.record(self.find(id)?)?.path().filter(|p| !p.hidden).map(|p| self.transform().map_bounds(p.bounds()));
        }
        self.item_bounds_in(&self.tree_map(), id)
    }

    pub(crate) fn item_bounds_in(&self, tree: &TreeMap, id: ItemId) -> Option<[f64; 4]> {
        let node = tree.nodes.get(&id)?;
        let pm = tree.parent_affine(node.parent)?;
        if self.transform().is_identity() {
            return match self.record(node.start)? {
                Record::Path(p) if !p.hidden => Some(pm.map_bounds(p.bounds())),
                Record::Text(t) if !t.hidden => text_local_bounds(t, self.slots()).map(|b| pm.map_bounds(b)),
                Record::Group(_) => tree.groups.get(&id)?.bounds,
                _ => None,
            };
        }
        let base = valid_affine(self.transform().compose(pm))?;
        let (mut bounds, mut stack) = (None, Vec::<(bool, Option<Affine64>)>::new());
        for (_, rec) in self.records_range(node.start, node.end) {
            let (hid, cur_m) = stack.last().copied().unwrap_or((false, Some(base)));
            match rec {
                Record::Path(p) if !hid && !p.hidden => if let Some(m) = cur_m { bounds = Some(union(bounds, m.map_bounds(p.bounds()))); },
                Record::Text(t) if !hid && !t.hidden => if let Some(m) = cur_m && let Some(tb) = text_local_bounds(t, self.slots()) { bounds = Some(union(bounds, m.map_bounds(tb))); },
                Record::Group(g) => stack.push((hid || g.hidden, cur_m.and_then(|m| valid_affine(m.compose(g.placement).compose(g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())?))))),
                Record::Opaque(o) if o.kind & PARENT != 0 => stack.push((true, None)),
                Record::End => { stack.pop(); }
                _ => {}
            }
        }
        bounds
    }

    pub fn resolve_area_context(
        &self,
        text_id: ItemId,
        frame: &Frame,
        placement: Affine64,
        links: &[ItemId],
    ) -> Result<ResolvedAreaContext, &'static str> {
        let tree = self.tree_map();
        let text_present = tree.nodes.contains_key(&text_id);

        let collect_ancestor_cuts = |start_group: Option<ItemId>, start_affine: Affine64| -> Vec<AreaCut> {
            let mut cuts = Vec::new();
            let mut forward_maps = vec![map::PlaneMap::Affine(start_affine)];
            let mut affine_acc = Some(start_affine);
            let mut cur = start_group;
            while let Some(gid) = cur {
                let Some(g) = group_at(self, &tree, gid) else { break };
                if let Some(steps) = g.steps.as_deref() {
                    if let Some(maps) = map::PlaneMap::of(Some(steps)) {
                        forward_maps.extend(maps);
                    }
                    affine_acc = affine_acc
                        .and_then(|acc| steps.linear_step().and_then(|s| valid_affine(s.compose(acc))));
                }
                if let Some(clip) = g.clip.as_deref() {
                    let (geo, rule) = clip;
                    cuts.push(AreaCut {
                        geometry: Arc::new(geo.clone()),
                        rule: *rule,
                        forward_maps: forward_maps.clone(),
                        inverse_affine: affine_acc.and_then(|m| m.inverse()),
                    });
                }
                forward_maps.push(map::PlaneMap::Affine(g.placement));
                affine_acc = affine_acc.and_then(|acc| valid_affine(g.placement.compose(acc)));
                cur = tree.nodes.get(&gid).and_then(|n| n.parent);
            }
            cuts
        };

        let text_cuts = if text_present {
            collect_ancestor_cuts(tree.nodes[&text_id].parent, placement)
        } else {
            Vec::new()
        };

        let mut linked = BTreeMap::new();
        for (link_idx, part_key, _is_region) in frame.linked_operands() {
            if linked.contains_key(&(link_idx, part_key)) {
                continue;
            }
            let target_id = usize::try_from(link_idx)
                .ok()
                .and_then(|i| links.get(i).copied())
                .ok_or("Linked operand index out of bounds")?;
            let path = self
                .find(target_id)
                .and_then(|p| self.record(p))
                .and_then(Record::path)
                .ok_or("Linked target is not a path")?;
            let (rel, text_to_lca, pa_b, lca) = if text_present {
                link_chain_in(self, &tree, text_id, placement, target_id)
                    .ok_or("Link crosses nonlinear group step")?
            } else {
                let pa_b = tree.ancestors(target_id).ok_or("Linked target absent")?;
                let ta = valid_affine(placement).ok_or("Invalid text placement")?;
                let pa = compose_group_chain(self, &tree, &pa_b, Affine64::default())
                    .ok_or("Link crosses nonlinear group step")?;
                let rel = valid_affine(ta.inverse().ok_or("Singular placement")?.compose(pa))
                    .ok_or("Invalid link transform")?;
                (rel, ta, pa_b, None)
            };

            let (geometry, rule, body) = if part_key == 0 {
                (close_geometry(&path.geometry)?, path.fill_rule, None)
            } else {
                let b = path
                    .balloon
                    .as_ref()
                    .and_then(|rec| rec.body(part_key))
                    .ok_or("Linked balloon body unavailable")?;
                let (g, r) = b.outline()?;
                (Arc::new(g), r, Some(b.clone()))
            };

            let mut own_cuts = Vec::new();
            if let Some(clip) = path.clip.as_deref() {
                let (geo, rule) = clip;
                let inv = rel.inverse().ok_or("Singular link transform")?;
                own_cuts.push(AreaCut {
                    geometry: Arc::new(geo.clone()),
                    rule: *rule,
                    forward_maps: vec![map::PlaneMap::Affine(inv)],
                    inverse_affine: Some(rel),
                });
            }
            let text_to_lca_inv = text_to_lca.inverse().ok_or("Singular ancestor transform")?;
            for (pos, &gid) in pa_b.iter().enumerate() {
                let g = group_at(self, &tree, gid).ok_or("Ancestor group missing")?;
                if let Some(clip) = g.clip.as_deref() {
                    let (geo, rule) = clip;
                    let mut clip_to_lca = g.placement;
                    for &outer in pa_b[..pos].iter().rev() {
                        let og = group_at(self, &tree, outer).ok_or("Ancestor group missing")?;
                        let step = og.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())
                            .ok_or("Link crosses nonlinear group step")?;
                        clip_to_lca = valid_affine(og.placement.compose(step.compose(clip_to_lca)))
                            .ok_or("Invalid ancestor transform")?;
                    }
                    let clip_to_frame = valid_affine(text_to_lca_inv.compose(clip_to_lca))
                        .ok_or("Invalid clip transform")?;
                    let frame_to_clip = clip_to_frame.inverse().ok_or("Singular clip transform")?;
                    own_cuts.push(AreaCut {
                        geometry: Arc::new(geo.clone()),
                        rule: *rule,
                        forward_maps: vec![map::PlaneMap::Affine(frame_to_clip)],
                        inverse_affine: Some(clip_to_frame),
                    });
                }
            }
            if lca.is_some() {
                own_cuts.extend(collect_ancestor_cuts(lca, text_to_lca));
            }

            linked.insert(
                (link_idx, part_key),
                LinkedAreaShape { geometry, rule, body, transform: rel, own_cuts },
            );
        }

        Ok(ResolvedAreaContext { linked, text_cuts })
    }
}
