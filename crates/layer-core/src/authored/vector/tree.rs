use super::*;
use crate::authored::{Image, text::*, text_edits::is_plain_contents_steps};
use crate::package::{
    text_frame::{compose_checked, link_chain, validate_edited_texts, valid_affine},
    text_result::encode_result,
    vector_records::{MAX_RECORDS, validate_steps},
};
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

struct FlatTree {
    records: Vec<Record>,
    spans: HashMap<ItemId, (usize, usize), IdBuild>,
    parents: HashMap<ItemId, Option<ItemId>, IdBuild>,
    opaque_ends: HashMap<usize, usize, IdBuild>,
    opaque_contained: IdSet,
}

impl FlatTree {
    fn from_object(obj: &VectorObject) -> Self {
        let records: Vec<Record> = obj.records().map(|(_, r)| r.clone()).collect();
        let mut spans = HashMap::with_capacity_and_hasher(records.len(), IdBuild::default());
        let mut parents = HashMap::with_capacity_and_hasher(records.len(), IdBuild::default());
        let mut opaque_ends = HashMap::with_hasher(IdBuild::default());
        let mut opaque_contained = IdSet::with_hasher(IdBuild::default());
        let mut stack: Vec<(Option<ItemId>, usize, bool)> = Vec::new();
        let mut opaque_depth = 0u32;
        for (i, r) in records.iter().enumerate() {
            let parent = stack.last().and_then(|s| s.0);
            if let Some(id) = r.id() {
                parents.insert(id, parent);
                if opaque_depth > 0 { opaque_contained.insert(id); }
            }
            match r {
                Record::Path(p) => { spans.insert(p.id, (i, i)); }
                Record::Text(t) => { spans.insert(t.id, (i, i)); }
                Record::Group(g) => stack.push((Some(g.id), i, false)),
                Record::Opaque(o) if o.kind & PARENT != 0 => { stack.push((r.id(), i, true)); opaque_depth += 1; }
                Record::Opaque(_) => if let Some(id) = r.id() { spans.insert(id, (i, i)); },
                Record::End => if let Some((id, start, is_op)) = stack.pop() {
                    if let Some(id) = id { spans.insert(id, (start, i)); }
                    if is_op { opaque_ends.insert(start, i); opaque_depth = opaque_depth.saturating_sub(1); }
                },
            }
        }
        Self { records, spans, parents, opaque_ends, opaque_contained }
    }

    fn parent_affine(&self, mut cur: Option<ItemId>) -> Option<Affine64> {
        let mut acc = Affine64::default();
        while let Some(gid) = cur {
            let Record::Group(g) = &self.records[self.spans.get(&gid)?.0] else { return None; };
            let step = g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())?;
            acc = valid_affine(g.placement.compose(step.compose(acc)))?;
            cur = self.parents.get(&gid).copied().flatten();
        }
        Some(acc)
    }

    fn has_clipped_ancestor(&self, mut cur: Option<ItemId>) -> bool {
        while let Some(gid) = cur {
            if let Some(&(s, _)) = self.spans.get(&gid) && let Record::Group(g) = &self.records[s] && g.clip.is_some() { return true; }
            cur = self.parents.get(&gid).copied().flatten();
        }
        false
    }

    fn effective_placement(&self, id: ItemId) -> Option<Affine64> {
        let &(start, _) = self.spans.get(&id)?;
        let leaf = match &self.records[start] {
            Record::Path(_) => Affine64::default(),
            Record::Text(t) => t.placement,
            Record::Group(g) => g.placement,
            _ => return None,
        };
        valid_affine(self.parent_affine(*self.parents.get(&id)?)?.compose(leaf))
    }

    fn direct_children(&self, parent: Option<ItemId>) -> Vec<(usize, usize)> {
        let (mut i, end) = match parent {
            None => (0, self.records.len()),
            Some(gid) => match self.spans.get(&gid) { Some(&(s, e)) if s < e => (s + 1, e), _ => return Vec::new() },
        };
        let mut out = Vec::new();
        while i < end {
            let ce = match &self.records[i] {
                Record::Group(g) => self.spans[&g.id].1,
                Record::Opaque(o) if o.kind & PARENT != 0 => self.opaque_ends[&i],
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

fn rebuild_without(records: &[Record], removed: &[(usize, usize)], insert: Option<(usize, Vec<Record>)>) -> Vec<Record> {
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

fn close_geometry(geo: &PathGeometry) -> Result<Arc<PathGeometry>, &'static str> {
    if geo.subpaths().iter().all(|s| s.closed) { return Ok(Arc::new(geo.clone())); }
    Ok(Arc::new(PathGeometry::new(geo.subpaths().iter().map(|s| Subpath::new(&s.to_vec(), true)).collect())?))
}

fn finalize_tree(previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64) -> Result<VectorObject, &'static str> {
    finalize_tree_with_frame(previous, records, slots, counter, None)
}

fn finalize_tree_with_frame(
    previous: &VectorObject, records: Vec<Record>, slots: Vec<Slot>, counter: u64,
    pre_frame: Option<crate::package::text_frame::PreFrame>,
) -> Result<VectorObject, &'static str> {
    if records.len() > MAX_RECORDS { return Err("Vector object exceeds record admission"); }
    let next = VectorObject::with_slots(pack(records), Arc::from(slots))
        .with_next_item(counter.max(previous.next_item()))
        .with_loaded_anchor(previous.transform(), None, previous.anchor_unknown().clone(), None)?
        .resolve_texts_with_frame(pre_frame)?;
    next.validate_changed(previous)?;
    validate_edited_texts(previous, &next)?;
    Ok(next)
}

type PreparedText = (Resource<[u8]>, crate::package::text_frame::PreFrame, Resource<[u8]>);

fn prepare_text_parts(story: &Story, frame: &Frame, result: &TextResult) -> Result<PreparedText, &'static str> {
    let story_res = story.canonical_encode_resource()?;
    let (frame_bytes, parsed_frame, max_link) = frame.canonical_encode_parsed()?;
    let result_res = crate::package::text_result::encode_validated_result(result)?;
    Ok((story_res, (frame_bytes.into(), Arc::new(parsed_frame), max_link), result_res))
}

fn detach_texts(src: &VectorObject, records: &mut [Record], targets: &IdSet, slots: &mut Vec<Slot>, drop_links: bool) -> Result<(), &'static str> {
    if targets.is_empty() { return Ok(()); }
    let tree = ItemTree::from_chunks(src.chunks());
    for r in records {
        if let Record::Text(t) = r { detach_text_targets(src, &tree, t, targets, slots, drop_links)?; }
    }
    Ok(())
}

fn detach_text_targets(src: &VectorObject, tree: &ItemTree, text: &mut TextItem, targets: &IdSet, slots: &mut Vec<Slot>, drop_links: bool) -> Result<bool, &'static str> {
    if !text.links.iter().any(|id| targets.contains(id)) { return Ok(false); }
    let TextState::Editable { frame, result, .. } = &text.state else { return Err("Cannot detach an item linked by a settled text"); };
    let orig_place = src.find(text.id).and_then(|p| src.record(p)).and_then(Record::text).map_or(text.placement, |t| t.placement);
    let (mut next_frame, mut touched) = ((**frame).clone(), false);
    let mut resolve_op = |op: &mut Operand| -> Result<(), &'static str> {
        let Operand::Linked { link, part_key } = *op else { return Ok(()); };
        let Some(&tid) = usize::try_from(link).ok().and_then(|i| text.links.get(i)) else { return Ok(()); };
        if !targets.contains(&tid) { return Ok(()); }
        let path = src.find(tid).and_then(|p| src.record(p)).and_then(Record::path).ok_or("Linked target is not a path")?;
        let (rel, _, pa_b, _) = link_chain(tree, text.id, orig_place, tid).ok_or("Cannot detach link across nonlinear group steps")?;
        if path.clip.is_some() || pa_b.iter().any(|&gi| tree.groups[gi as usize].clip.is_some()) {
            return Err("Cannot detach a clipped linked region without recomposing");
        }
        let (geometry, rule) = if part_key == 0 { (close_geometry(&path.geometry)?, path.fill_rule) } else {
            let (g, r) = path.balloon.as_ref().and_then(|b| b.body(part_key)).ok_or("Linked balloon body is unavailable")?.outline()?;
            (Arc::new(g), r)
        };
        *op = Operand::Owned { geometry, rule, transform: rel };
        touched = true;
        Ok(())
    };
    for op in next_frame.regions.iter_mut().flat_map(|r| r.iter_mut()).flat_map(|r| r.operands.iter_mut())
        .chain(next_frame.exclusions.iter_mut().flat_map(|e| e.iter_mut()).map(|e| &mut e.operand))
    { resolve_op(op)?; }
    let has_growth = next_frame.regions.as_ref().is_some_and(|regs| regs.iter().any(|r| r.operands.iter().any(|o| matches!(*o, Operand::Linked { part_key, .. } if part_key > 0))));
    if !has_growth && next_frame.fit.is_some_and(|f| f.mode == FitMode::Grow) {
        next_frame.fit = None;
        touched = true;
        if let Some(res) = result.as_ref() && res.fit != 1.0 {
            let mut updated = (**res).clone();
            updated.fit = 1.0;
            let bytes = encode_result(&updated);
            if bytes.len() > MAX_RESULT_BYTES { return Err("Text result exceeds 64 MiB admission"); }
            text.result_slot = slots.len();
            slots.push(Slot::TextResult(Resource::from(bytes)));
        }
    }
    if drop_links {
        let mut used = vec![false; text.links.len()];
        for (link, _, _) in next_frame.linked_operands() { if let Ok(i) = usize::try_from(link) && i < used.len() { used[i] = true; } }
        let (mut remap, mut kept) = (vec![None; text.links.len()], Vec::new());
        for (i, &id) in text.links.iter().enumerate() {
            if !targets.contains(&id) || used[i] { remap[i] = Some(kept.len() as u64); kept.push(id); }
        }
        if kept.len() != text.links.len() {
            for op in next_frame.regions.iter_mut().flat_map(|r| r.iter_mut()).flat_map(|r| r.operands.iter_mut())
                .chain(next_frame.exclusions.iter_mut().flat_map(|e| e.iter_mut()).map(|e| &mut e.operand))
            {
                if let Operand::Linked { link, .. } = op && let Ok(i) = usize::try_from(*link) && let Some(Some(ni)) = remap.get(i) { *link = *ni; }
            }
            text.links = kept.into();
            touched = true;
        }
    }
    if touched { text.frame_bytes = next_frame.canonical_encode()?.into(); text.unknown = retained(&text.unknown, true); }
    Ok(touched)
}

fn transform_root_record(rec: &mut Record, delta: Affine64, scale_widths: bool, balloon_detach: &mut IdSet) -> Result<(), &'static str> {
    if delta.is_identity() { return Ok(()); }
    match rec {
        Record::Group(g) => { g.placement = valid_affine(delta.compose(g.placement)).ok_or("Invalid group placement")?; g.unknown = retained(&g.unknown, true); }
        Record::Text(t) => { t.placement = valid_affine(delta.compose(t.placement)).ok_or("Invalid text placement")?; t.unknown = retained(&t.unknown, true); }
        Record::Path(p) => { if p.balloon.as_ref().is_some_and(|b| b.transformed(delta).is_none()) { balloon_detach.insert(p.id); } *p = p.transformed(delta, scale_widths)?; }
        Record::Opaque(_) | Record::End => return Err("Cannot transform an opaque item"),
    }
    Ok(())
}

fn detach_unknown_outer(unknown: &Unknown, drop_slots: bool) -> Result<Unknown, &'static str> {
    let mut kept = Vec::new();
    for p in unknown.iter().flat_map(|u| u.iter()) {
        let class = p.tag >> 2 & 3;
        if matches!(class, 1 | 3) || (drop_slots && class == 2) {
            if p.tag & IGNORABLE == 0 { return Err("Copy the whole layer to include unknown required items"); }
        } else { kept.push(p.clone()); }
    }
    Ok((!kept.is_empty()).then(|| kept.into()))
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
    let pt = |m: Affine64, p: [f32; 2], b: &mut Option<[f64; 4]>| { let q = m.map([f64::from(p[0]), f64::from(p[1])]); *b = Some(union(*b, [q[0], q[1], q[0], q[1]])); };
    for inst in pb.instances.iter() {
        if let Some(o) = usize::try_from(inst.outline).ok().and_then(|i| pb.outlines.get(i)) {
            for c in o.contours.iter() {
                pt(inst.transform, c.start, &mut bounds);
                for seg in c.segments.iter() {
                    match *seg { OutlineSegment::Line(a) => pt(inst.transform, a, &mut bounds), OutlineSegment::Cubic(a, b, c) => { pt(inst.transform, a, &mut bounds); pt(inst.transform, b, &mut bounds); pt(inst.transform, c, &mut bounds); } }
                }
            }
        }
    }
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

fn drop_slots(records: &mut [Record], slots: &mut Vec<Slot>, gone: &BTreeSet<usize>) {
    let moved = |slot: &mut usize| *slot -= gone.range(..*slot).count();
    for record in records {
        if let Record::Text(text) = record {
            [&mut text.story_slot, &mut text.result_slot].into_iter().chain(text.media.iter_mut()).for_each(moved);
        }
    }
    let mut slot = 0..;
    slots.retain(|_| slot.next().is_none_or(|slot| !gone.contains(&slot)));
}

fn slot_referenced_elsewhere(records: &[Record], skip_idx: usize, anchor_unknown: &Unknown, slot: usize) -> bool {
    if unknown_references(anchor_unknown).1.is_some() {
        return true;
    }
    records.iter().enumerate().any(|(i, r)| {
        i != skip_idx
            && match r {
                Record::Text(t) => {
                    t.story_slot == slot
                        || t.result_slot == slot
                        || t.media.contains(&slot)
                        || unknown_references(&t.unknown).1.is_some()
                }
                Record::Path(p) => unknown_references(&p.unknown).1.is_some(),
                Record::Group(g) => unknown_references(&g.unknown).1.is_some(),
                Record::Opaque(o) => o.references().1.is_some(),
                Record::End => false,
            }
    })
}

impl VectorObject {
    pub fn has_tree_or_text(&self) -> bool { self.chunks().iter().any(|c| c.nesting.has_group || c.summary().newer_required) }

    pub fn topmost_items(&self, ids: &BTreeSet<ItemId>) -> Vec<ItemId> {
        if ids.is_empty() { return Vec::new(); }
        if !self.chunks().iter().any(|c| c.nesting.has_group) {
            return self.ordered(ids).into_iter().filter_map(|p| self.record(p)?.id()).collect();
        }
        let (mut out, mut sel_depth, mut op_depth, mut stack) = (Vec::new(), 0u32, 0u32, Vec::<(bool, bool)>::new());
        for (_, r) in self.records() {
            let pick = op_depth == 0 && sel_depth == 0 && r.id().is_some_and(|id| ids.contains(&id));
            if pick { out.push(r.id().unwrap()); }
            match r {
                Record::Group(_) => { if pick { sel_depth += 1; } stack.push((pick, false)); }
                Record::Opaque(o) if o.kind & PARENT != 0 => { if pick { sel_depth += 1; } op_depth += 1; stack.push((pick, true)); }
                Record::End => if let Some((p, op)) = stack.pop() {
                    if p { sel_depth -= 1; }
                    if op { op_depth -= 1; }
                },
                _ => {}
            }
        }
        out
    }

    pub fn pickable_topmost_items(&self) -> BTreeSet<ItemId> {
        if !self.has_tree_or_text() { return self.paths().filter(|(_, p)| p.pickable()).map(|(_, p)| p.id).collect(); }
        let (mut out, mut depth) = (BTreeSet::new(), 0u32);
        for (_, r) in self.records() {
            match r {
                Record::Path(p) if depth == 0 && p.pickable() => { out.insert(p.id); }
                Record::Text(t) if depth == 0 && !t.hidden && !t.locked => { out.insert(t.id); }
                Record::Group(g) => { if depth == 0 && !g.hidden && !g.locked { out.insert(g.id); } depth += 1; }
                Record::Opaque(o) if o.kind & PARENT != 0 => depth += 1,
                Record::End => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        out
    }

    pub fn effective_placement(&self, id: ItemId) -> Option<Affine64> { FlatTree::from_object(self).effective_placement(id) }

    pub fn outer_placement(&self, id: ItemId) -> Option<Affine64> {
        let flat = FlatTree::from_object(self);
        valid_affine(self.transform().compose(flat.parent_affine(*flat.parents.get(&id)?)?))
    }

    pub fn has_unset_texts(&self) -> bool { self.chunks().iter().any(|chunk| chunk.summary().has_unset_texts) }

    pub fn unset_texts(&self) -> Vec<(ItemId, [f64; 4])> {
        if !self.has_unset_texts() { return Vec::new(); }
        let flat = FlatTree::from_object(self);
        let unset = flat.records.iter().filter_map(Record::text).filter(|text| text.is_unset() && !flat.opaque_contained.contains(&text.id));
        unset.map(|text| {
            let room = text_unplaced_bounds(text, self.slots()).unwrap_or([0.; 4]);
            (text.id, flat.effective_placement(text.id).unwrap_or_default().map_bounds(room))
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
        let used = path.balloon.is_some() || path.clip.is_some() || self.has_tree_or_text() && self.records().filter_map(|(_, record)| record.text()).any(|text| text.links.contains(&id));
        (path.pickable() && !used).then_some(path)
    }

    fn add_text(&self, path: Option<ItemId>, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<(Self, ItemId), &'static str> {
        let placement = valid_affine(placement).ok_or("Invalid text placement")?;
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let (story_res, pre_frame, result_res) = prepare_text_parts(story, frame, result)?;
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
        let next = finalize_tree_with_frame(self, records, slots, id.0 + 1, Some(pre_frame))?;
        if next.find(id).and_then(|p| next.record(p)).and_then(Record::text).is_none_or(|t| t.state.is_settled()) {
            return Err("Text story, frame and result do not match");
        }
        Ok((next, id))
    }

    pub fn replace_text(&self, id: ItemId, story: &Story, frame: &Frame, result: &TextResult, media: &[Image], placement: Affine64) -> Result<Self, &'static str> {
        let placement = valid_affine(placement).ok_or("Invalid text placement")?;
        let (story_res, pre_frame, result_res) = prepare_text_parts(story, frame, result)?;
        let mut flat = FlatTree::from_object(self);
        if flat.opaque_contained.contains(&id) { return Err("Cannot edit text inside an opaque container"); }
        let idx = flat.spans.get(&id).ok_or("Text item not found")?.0;
        let Record::Text(existing) = &flat.records[idx] else { return Err("Item is not a text"); };
        let (old_s, old_r) = (existing.story_slot, existing.result_slot);
        let mut spare: BTreeSet<usize> = existing.media.iter().copied()
            .filter(|&slot| slot != old_s && slot != old_r && !slot_referenced_elsewhere(&flat.records, idx, self.anchor_unknown(), slot)).collect();
        let mut slots = self.slots().to_vec();
        let story_slot = if !slot_referenced_elsewhere(&flat.records, idx, self.anchor_unknown(), old_s) {
            slots[old_s] = Slot::TextStory(story_res);
            old_s
        } else {
            let s = slots.len();
            slots.push(Slot::TextStory(story_res));
            s
        };
        let result_slot = if old_r != story_slot && !slot_referenced_elsewhere(&flat.records, idx, self.anchor_unknown(), old_r) {
            slots[old_r] = Slot::TextResult(result_res);
            old_r
        } else {
            let r = slots.len();
            slots.push(Slot::TextResult(result_res));
            r
        };
        let pictures = media.iter().map(|image| {
            let slot = spare.pop_first().unwrap_or(slots.len());
            let picture = Slot::Image(image.clone());
            if slot < slots.len() { slots[slot] = picture } else { slots.push(picture) }
            slot
        }).collect();
        if let Record::Text(t) = &mut flat.records[idx] {
            t.story_slot = story_slot;
            t.result_slot = result_slot;
            t.media = pictures;
            t.frame_bytes = pre_frame.0.clone();
            let by = super::shape::origin_shift(t.placement, placement);
            t.placement = placement;
            t.steps = super::shape::steps_for_words(t, by, frame, result);
            t.state = TextState::Settled { playback: None };
            t.unknown = retained(&t.unknown, true);
        }
        if self.holds_only_known_items() { drop_slots(&mut flat.records, &mut slots, &spare); }
        let next = finalize_tree_with_frame(self, flat.records, slots, self.next_item(), Some(pre_frame))?;
        if next.find(id).and_then(|p| next.record(p)).and_then(Record::text).is_none_or(|t| t.state.is_settled()) {
            return Err("Text story, frame and result do not match");
        }
        Ok(next)
    }

    fn edit_item(&self, id: ItemId, edit: impl FnOnce(&mut Record) -> Result<(), &'static str>) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        let idx = flat.spans.get(&id).ok_or("Item not found")?.0;
        edit(&mut flat.records[idx])?;
        finalize_tree(self, flat.records, self.slots().to_vec(), self.next_item())
    }

    pub fn group_items(&self, ids: &BTreeSet<ItemId>) -> Result<(Self, ItemId), &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Err("Select items to group"); }
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|id| flat.opaque_contained.contains(id)) { return Err("Cannot group items inside an opaque container"); }
        let target_parent = *flat.parents.get(&topmost[0]).ok_or("Item not found")?;
        let target_inv = flat.parent_affine(target_parent).ok_or("Cannot group across nonlinear group steps")?.inverse().ok_or("Target group placement is singular")?;
        let group_id = self.allocate_id();
        let (first_start, mut spans, mut payload, mut balloon_detach) = (flat.spans[&topmost[0]].0, Vec::with_capacity(topmost.len()), vec![Record::Group(GroupItem::new(group_id))], IdSet::with_hasher(IdBuild::default()));
        for &id in &topmost {
            let &(s, e) = flat.spans.get(&id).ok_or("Item not found")?;
            let mut slice = flat.records[s..=e].to_vec();
            if flat.parents[&id] != target_parent {
                let delta = valid_affine(target_inv.compose(flat.parent_affine(flat.parents[&id]).ok_or("Cannot move across nonlinear group steps")?)).ok_or("Invalid relative placement")?;
                transform_root_record(&mut slice[0], delta, true, &mut balloon_detach)?;
            }
            spans.push((s, e));
            payload.extend(slice);
        }
        payload.push(Record::End);
        let mut out = rebuild_without(&flat.records, &spans, Some((first_start, payload)));
        let mut slots = self.slots().to_vec();
        detach_texts(self, &mut out, &balloon_detach, &mut slots, true)?;
        Ok((finalize_tree(self, out, slots, group_id.0 + 1)?, group_id))
    }

    pub fn can_ungroup(&self, id: ItemId) -> bool {
        let Some(Record::Group(g)) = self.find(id).and_then(|p| self.record(p)) else {
            return false;
        };
        if g.clip.is_some() || g.steps.is_some() || g.opacity != 1.0 {
            return false;
        }
        let flat = FlatTree::from_object(self);
        if flat.opaque_contained.contains(&id) {
            return false;
        }
        let no_prop_push = g.placement.is_identity() && !g.hidden && !g.locked;
        no_prop_push
            || !flat
                .direct_children(Some(id))
                .iter()
                .any(|&(s, _)| matches!(flat.records[s], Record::Opaque(_)))
    }

    pub fn ungroup_item(&self, id: ItemId) -> Result<(Self, Vec<ItemId>), &'static str> {
        if !self.can_ungroup(id) {
            return Err("Ungroup requires a group with no clip, no steps and full opacity");
        }
        let flat = FlatTree::from_object(self);
        let &(gs, ge) = flat.spans.get(&id).ok_or("Group not found")?;
        let Record::Group(g) = &flat.records[gs] else {
            return Err("Item is not a group");
        };
        let mut baked = Vec::with_capacity(ge - gs);
        let mut child_ids = Vec::new();
        let mut balloon_detach = IdSet::with_hasher(IdBuild::default());
        for (cs, ce) in flat.direct_children(Some(id)) {
            let mut slice = flat.records[cs..=ce].to_vec();
            if let Some(cid) = slice[0].id() {
                child_ids.push(cid);
            }
            transform_root_record(&mut slice[0], g.placement, true, &mut balloon_detach)?;
            if g.hidden {
                match &mut slice[0] {
                    Record::Path(p) => p.hidden = true,
                    Record::Text(t) => t.hidden = true,
                    Record::Group(cg) => cg.hidden = true,
                    _ => {}
                }
            }
            if g.locked {
                match &mut slice[0] {
                    Record::Path(p) => p.locked = true,
                    Record::Text(t) => t.locked = true,
                    Record::Group(cg) => cg.locked = true,
                    _ => {}
                }
            }
            baked.extend(slice);
        }
        let mut out = Vec::with_capacity(flat.records.len() - 2);
        out.extend_from_slice(&flat.records[..gs]);
        out.extend(baked);
        out.extend_from_slice(&flat.records[ge + 1..]);
        let mut slots = self.slots().to_vec();
        detach_texts(self, &mut out, &balloon_detach, &mut slots, true)?;
        Ok((finalize_tree(self, out, slots, self.next_item())?, child_ids))
    }

    pub fn move_items(&self, ids: &BTreeSet<ItemId>, target: TreeTarget) -> Result<Self, &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok(self.clone()); }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|id| flat.opaque_contained.contains(id)) { return Err("Cannot move items inside an opaque container"); }
        let mut moving_all = IdSet::with_hasher(IdBuild::default());
        for &id in &topmost { let (s, e) = flat.spans[&id]; flat.subtree_ids(s, e, &mut moving_all); }
        let (target_parent, insert_index) = match target {
            TreeTarget::RootIndex(idx) => (None, idx),
            TreeTarget::InsideGroup { group, index } => {
                if moving_all.contains(&group) { return Err("A group cannot move inside itself"); }
                let &(s, _) = flat.spans.get(&group).ok_or("Destination group not found")?;
                if !matches!(flat.records[s], Record::Group(_)) { return Err("Destination is not a group"); }
                (Some(group), index)
            }
            TreeTarget::Before(anchor) | TreeTarget::After(anchor) => {
                if moving_all.contains(&anchor) { return Err("Cannot move items relative to themselves"); }
                let parent = *flat.parents.get(&anchor).ok_or("Destination item not found")?;
                if flat.opaque_contained.contains(&anchor) { return Err("Cannot move into an opaque container"); }
                let pos = flat.direct_children(parent).iter().position(|&(s, _)| flat.records[s].id() == Some(anchor)).ok_or("Destination item not found")?;
                (parent, pos + usize::from(matches!(target, TreeTarget::After(_))))
            }
        };
        let target_inv = flat.parent_affine(target_parent).ok_or("Cannot move across nonlinear group steps")?.inverse().ok_or("Destination group placement is singular")?;
        let (mut moved_slices, mut moving_spans, mut balloon_detach) = (Vec::new(), Vec::with_capacity(topmost.len()), IdSet::with_hasher(IdBuild::default()));
        for &id in &topmost {
            let (s, e) = flat.spans[&id];
            moving_spans.push((s, e));
            let mut slice = flat.records[s..=e].to_vec();
            if flat.parents[&id] != target_parent {
                let delta = valid_affine(target_inv.compose(flat.parent_affine(flat.parents[&id]).ok_or("Cannot move across nonlinear group steps")?)).ok_or("Invalid relative placement")?;
                transform_root_record(&mut slice[0], delta, true, &mut balloon_detach)?;
            }
            moved_slices.extend(slice);
        }
        let sibs = flat.direct_children(target_parent);
        if insert_index > sibs.len() { return Err("Move target index out of range"); }
        let insert_at = if insert_index < sibs.len() { sibs[insert_index].0 } else { target_parent.map_or(flat.records.len(), |gid| flat.spans[&gid].1) };
        let mut out = rebuild_without(&flat.records, &moving_spans, Some((insert_at, moved_slices)));
        let mut slots = self.slots().to_vec();
        detach_texts(self, &mut out, &balloon_detach, &mut slots, true)?;
        finalize_tree(self, out, slots, self.next_item())
    }

    pub fn remove_items(&self, ids: &BTreeSet<ItemId>) -> Result<Self, &'static str> {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok(self.clone()); }
        if !self.has_tree_or_text() {
            return Ok(self.replace(self.positions(ids).into_iter().flat_map(|(c, is)| is.into_iter().map(move |i| (Position { chunk: c as u32, index: i as u32 }, None)))));
        }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|id| flat.opaque_contained.contains(id)) { return Err("Cannot remove items inside an opaque container"); }
        let (mut spans, mut removed_ids) = (Vec::with_capacity(topmost.len()), IdSet::with_hasher(IdBuild::default()));
        for &id in &topmost { let (s, e) = flat.spans[&id]; spans.push((s, e)); flat.subtree_ids(s, e, &mut removed_ids); }
        let mut out = rebuild_without(&flat.records, &spans, None);
        let mut slots = self.slots().to_vec();
        detach_texts(self, &mut out, &removed_ids, &mut slots, true)?;
        finalize_tree(self, out, slots, self.next_item())
    }

    pub(super) fn with_records_for(&self, id: ItemId, records: Vec<Record>, next_item: u64) -> Result<Self, &'static str> {
        let flat = FlatTree::from_object(self);
        if flat.opaque_contained.contains(&id) { return Err("Cannot replace an item inside an opaque container"); }
        let &span = flat.spans.get(&id).ok_or("Item not found")?;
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

    pub fn set_item_steps(&self, id: ItemId, steps: Option<Arc<StepList>>) -> Result<Self, &'static str> {
        let steps = steps.filter(|s| !is_plain_contents_steps(s));
        self.edit_item(id, |r| match r {
            Record::Text(t) => { if let Some(s) = &steps { validate_steps(s, true, t.media.len())?; } t.steps = steps; t.unknown = retained(&t.unknown, true); Ok(()) }
            Record::Group(g) => { if let Some(s) = &steps { validate_steps(s, false, 0)?; } g.steps = steps; g.unknown = retained(&g.unknown, true); Ok(()) }
            _ => Err("Steps apply to text and group items"),
        })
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

    pub(super) fn transform_tree_items(&self, ids: &BTreeSet<ItemId>, affine: Affine64, scale_widths: bool) -> Result<Self, &'static str> {
        let affine = valid_affine(affine).ok_or("Invalid transform")?;
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok(self.clone()); }
        let mut flat = FlatTree::from_object(self);
        if topmost.iter().any(|id| flat.opaque_contained.contains(id)) { return Err("Cannot transform items inside an opaque container"); }
        let (mut moving_ids, mut co_move_balloons, mut balloon_detach) = (IdSet::with_hasher(IdBuild::default()), IdSet::with_hasher(IdBuild::default()), IdSet::with_hasher(IdBuild::default()));
        for &id in &topmost { let (s, e) = flat.spans[&id]; flat.subtree_ids(s, e, &mut moving_ids); }
        let conjugate = |flat: &FlatTree, parent: Option<ItemId>| -> Result<Affine64, &'static str> {
            let pm = flat.parent_affine(parent).ok_or("Cannot transform across nonlinear group steps")?;
            valid_affine(pm.inverse().ok_or("Singular group placement")?.compose(affine).compose(pm)).ok_or("Invalid local transform")
        };
        let plans: Vec<(usize, Affine64)> = topmost.iter().map(|&id| {
            let local_m = conjugate(&flat, flat.parents[&id])?;
            let (s, e) = flat.spans[&id];
            match &flat.records[s] {
                Record::Path(p) if p.balloon.as_ref().is_some_and(|b| b.transformed(local_m).is_some()) => { co_move_balloons.insert(p.id); }
                Record::Group(_) if affine.is_similarity() => {
                    for r in &flat.records[s + 1..e] { if let Record::Path(p) = r && p.balloon.is_some() { co_move_balloons.insert(p.id); } }
                }
                _ => {}
            }
            Ok((s, local_m))
        }).collect::<Result<_, &'static str>>()?;
        let co_moves: Vec<(usize, Affine64)> = if co_move_balloons.is_empty() { Vec::new() } else {
            flat.records.iter().enumerate().filter_map(|(i, r)| {
                let Record::Text(t) = r else { return None };
                (!moving_ids.contains(&t.id) && !t.state.is_settled() && t.links.iter().any(|l| co_move_balloons.contains(l))).then_some((i, t.id))
            }).map(|(i, tid)| Ok((i, conjugate(&flat, flat.parents[&tid])?))).collect::<Result<_, &'static str>>()?
        };
        for (s, local_m) in plans {
            transform_root_record(&mut flat.records[s], local_m, scale_widths, &mut balloon_detach)?;
        }
        let mut slots = self.slots().to_vec();
        detach_texts(self, &mut flat.records, &balloon_detach, &mut slots, true)?;
        for (i, local_m) in co_moves {
            if let Record::Text(t) = &mut flat.records[i] { t.placement = valid_affine(local_m.compose(t.placement)).ok_or("Invalid text placement")?; t.unknown = retained(&t.unknown, true); }
        }
        finalize_tree(self, flat.records, slots, self.next_item())
    }

    pub(crate) fn arrange_tree_items(&self, ids: &BTreeSet<ItemId>, arrange: Arrange) -> Self {
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return self.clone(); }
        let flat = FlatTree::from_object(self);
        let selected: IdSet = topmost.iter().copied().collect();
        let parents: BTreeSet<Option<ItemId>> = topmost.iter().filter(|id| !flat.opaque_contained.contains(id)).map(|id| flat.parents[id]).collect();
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
        detach_texts(self, &mut flat.records, changed, &mut slots, drop_links)?;
        edit(&mut flat.records)?;
        finalize_tree(self, flat.records, slots, self.next_item())
    }

    pub fn copy_items_into(&self, ids: &BTreeSet<ItemId>, target: &VectorObject, affine: Option<Affine64>) -> Result<(BTreeSet<ItemId>, VectorObject), &'static str> {
        if !self.has_tree_or_text() && self.slots().is_empty() {
            let (fresh, records) = self.copy_paths_into(self.selected(ids), target, affine)?;
            return Ok((fresh, target.insert_front(records)));
        }
        let topmost = self.topmost_items(ids);
        if topmost.is_empty() { return Ok((BTreeSet::new(), target.clone())); }
        let flat = FlatTree::from_object(self);
        if topmost.iter().any(|id| flat.opaque_contained.contains(id)) { return Err("Copy the whole layer to include settled or opaque items"); }
        let (mut copied_ids, mut id_count) = (IdSet::with_hasher(IdBuild::default()), 0u64);
        for &id in &topmost {
            let (s, e) = flat.spans[&id];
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
            let (s, e) = flat.spans[&id];
            let clipped_parent = flat.has_clipped_ancestor(flat.parents[&id]);
            let delta = valid_affine(extra_m.compose(flat.parent_affine(flat.parents[&id]).ok_or("Cannot copy out of a nonlinear group step")?)).ok_or("Invalid copy placement")?;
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
            if !delta.is_identity() && let Record::Path(p) = &slice[0] && p.balloon.as_ref().is_some_and(|b| b.transformed(delta).is_none()) { detach_all.insert(p.id); }
            slices.push((slice, delta));
        }
        if linked_copied.iter().any(|id| clipped_paths.contains(id)) {
            return Err("Cannot copy a linked path out of its clipping group");
        }
        let (tree, mut copied_records) = (ItemTree::from_chunks(self.chunks()), Vec::new());
        for (mut slice, delta) in slices {
            for r in &mut slice {
                if let Record::Text(t) = r {
                    let before_slots = new_slots.len();
                    if !detach_all.is_empty() { detach_text_targets(self, &tree, t, &detach_all, &mut new_slots, true)?; }
                    let res_fresh = new_slots.len() > before_slots && t.result_slot >= before_slots;
                    t.story_slot = import_slot(t.story_slot, &mut new_slots)?;
                    if !res_fresh { t.result_slot = import_slot(t.result_slot, &mut new_slots)?; }
                    t.media = t.media.iter().map(|&slot| import_slot(slot, &mut new_slots)).collect::<Result<Vec<_>, _>>()?.into();
                    t.links = t.links.iter().map(|id| *id_map.get(id).unwrap_or(id)).collect();
                    if !self.same_root(target) { t.unknown = detach_unknown_outer(&t.unknown, !share_slots)?; }
                }
            }
            transform_root_record(&mut slice[0], delta, true, &mut IdSet::with_hasher(IdBuild::default()))?;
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
        copied_records.extend(target.records().map(|(_, r)| r.clone()));
        let fresh_topmost = topmost.into_iter().map(|id| id_map[&id]).collect();
        Ok((fresh_topmost, finalize_tree(target, copied_records, new_slots, target.next_item().saturating_add(id_count))?))
    }

    pub(crate) fn item_bounds(&self, id: ItemId) -> Option<[f64; 4]> {
        let flat = FlatTree::from_object(self);
        let s = flat.spans.get(&id)?.0;
        let pm = flat.parent_affine(flat.parents[&id])?;
        fn walk(flat: &FlatTree, s: usize, m: Affine64, slots: &[Slot]) -> Option<[f64; 4]> {
            match &flat.records[s] {
                Record::Path(p) if !p.hidden => Some(m.map_bounds(p.bounds())),
                Record::Text(t) if !t.hidden => text_local_bounds(t, slots).map(|b| m.map_bounds(b)),
                Record::Group(g) if !g.hidden => {
                    let step = g.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())?;
                    let gm = valid_affine(m.compose(g.placement).compose(step))?;
                    flat.direct_children(Some(g.id)).into_iter().filter_map(|(cs, _)| walk(flat, cs, gm, slots)).fold(None, |a, b| Some(union(a, b)))
                }
                _ => None,
            }
        }
        walk(&flat, s, self.transform().compose(pm), self.slots())
    }

    pub fn resolve_area_context(
        &self,
        text_id: ItemId,
        frame: &Frame,
        placement: Affine64,
        links: &[ItemId],
    ) -> Result<ResolvedAreaContext, &'static str> {
        let tree = ItemTree::from_chunks(self.chunks());
        let text_present = tree.parents.contains_key(&text_id);

        let collect_ancestor_cuts = |start_group: Option<u32>, start_affine: Affine64| -> Vec<AreaCut> {
            let mut cuts = Vec::new();
            let mut forward_maps = vec![map::PlaneMap::Affine(start_affine)];
            let mut affine_acc = Some(start_affine);
            let mut cur = start_group;
            while let Some(gi) = cur {
                let g = &tree.groups[gi as usize];
                if let Some(steps) = g.steps.as_deref() {
                    if let Some(maps) = map::PlaneMap::of(Some(steps)) {
                        forward_maps.extend(maps);
                    }
                    affine_acc = affine_acc
                        .and_then(|acc| g.linear_step().and_then(|s| valid_affine(s.compose(acc))));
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
                cur = g.parent;
            }
            cuts
        };

        let text_cuts = if text_present {
            collect_ancestor_cuts(tree.parents[&text_id], placement)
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
                link_chain(&tree, text_id, placement, target_id)
                    .ok_or("Link crosses nonlinear group step")?
            } else {
                let mut pa_b = Vec::new();
                let mut cur = *tree.parents.get(&target_id).ok_or("Linked target absent")?;
                while let Some(gi) = cur {
                    pa_b.push(gi);
                    cur = tree.groups[gi as usize].parent;
                }
                pa_b.reverse();
                let ta = valid_affine(placement).ok_or("Invalid text placement")?;
                let pa = compose_checked(&tree, &pa_b, Affine64::default())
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
            for (pos, &gi) in pa_b.iter().enumerate() {
                let g = &tree.groups[gi as usize];
                if let Some(clip) = g.clip.as_deref() {
                    let (geo, rule) = clip;
                    let mut clip_to_lca = g.placement;
                    for &outer in pa_b[..pos].iter().rev() {
                        let og = &tree.groups[outer as usize];
                        let step = og.linear_step().ok_or("Link crosses nonlinear group step")?;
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
