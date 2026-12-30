use super::*;
use crate::authored::{
    Image,
    text::{
        CoverageRef, GroupItem, ImageSampling, OutlineSegment, ResultDraw, ResultMode, StepEntry,
        StepList, StepOp, TextItem, TextPlayback, TextResult, TextState,
    },
};
use std::{collections::HashMap, ops::Range, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MaskId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SuffixId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BindingId(pub u32);

#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackRef {
    Result(Arc<TextResult>),
    Settled(Arc<TextPlayback>),
}

impl PlaybackRef {
    pub fn get(&self) -> &TextPlayback {
        match self {
            Self::Result(r) => &r.playback,
            Self::Settled(p) => p,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageBinding {
    pub image: Image,
    pub slot: usize,
    pub transform: Affine64,
    pub sampling: ImageSampling,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanStep {
    Affine(Affine64),
    Map(Arc<StepOp>),
}

impl PlanStep {
    fn to_plane_map(&self) -> Option<map::PlaneMap> {
        match self {
            Self::Affine(m) => Some(map::PlaneMap::Affine(*m)),
            Self::Map(op) => map::PlaneMap::new(op),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuffixNode {
    pub step: PlanStep,
    pub next: Option<SuffixId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mask {
    Empty,
    Path { geometry: Arc<PathGeometry>, rule: FillRule },
    PathStroke { geometry: Arc<PathGeometry>, stroke: Stroke },
    Instance { playback: PlaybackRef, index: u32 },
    ImageRegion(BindingId),
    Union(Range<u32>),
    ClosedStroke { mask: MaskId, stroke: Stroke },
    Intersect { mask: MaskId, cut: Arc<PathGeometry>, rule: FillRule },
    Map { mask: MaskId, step: PlanStep },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CutMask {
    pub geometry: Arc<PathGeometry>,
    pub rule: FillRule,
    pub suffix: Option<SuffixId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanOp {
    Begin { owner: ItemId, ordinal: Option<u32>, end: u32 },
    Paint {
        owner: ItemId,
        ordinal: Option<u32>,
        mask: MaskId,
        paint: Paint,
        stroke: Option<Stroke>,
        box_mask: MaskId,
        suffix: Option<SuffixId>,
    },
    Image { owner: ItemId, ordinal: Option<u32>, binding: BindingId, suffix: Option<SuffixId>, placement: Affine64 },
    End { cut: Option<CutMask>, opacity: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemEntry {
    pub id: ItemId,
    pub position: Position,
    pub parent: Option<ItemId>,
    pub sibling_rank: u32,
    pub hidden: bool,
    pub locked: bool,
    pub op_range: Range<u32>,
    pub children: Range<u32>,
    pub painted_mask: MaskId,
    pub r9_mask: Option<MaskId>,
    pub bounds: Option<[f64; 4]>,
}

#[derive(Clone, Debug)]
pub struct DrawPlan {
    pub object_transform: Affine64,
    pub bounds: Option<[f64; 4]>,
    pub ops: Box<[PlanOp]>,
    pub masks: Box<[Mask]>,
    pub mask_refs: Box<[MaskId]>,
    pub suffixes: Box<[SuffixNode]>,
    pub bindings: Box<[ImageBinding]>,
    pub items: Box<[ItemEntry]>,
    pub children: Box<[ItemId]>,
    pub roots: Box<[ItemId]>,
    index: HashMap<ItemId, u32, IdBuild>,
}

impl DrawPlan {
    pub fn item(&self, id: ItemId) -> Option<&ItemEntry> {
        self.index.get(&id).map(|&i| &self.items[i as usize])
    }

    pub fn suffix_steps(&self, mut id: Option<SuffixId>) -> Vec<PlanStep> {
        let mut out = Vec::new();
        while let Some(s) = id {
            let node = &self.suffixes[s.0 as usize];
            out.push(node.step.clone());
            id = node.next;
        }
        out
    }

    pub fn suffix_affine(&self, mut id: Option<SuffixId>) -> Option<Affine64> {
        let mut acc = Affine64::default();
        while let Some(s) = id {
            let node = &self.suffixes[s.0 as usize];
            let m = match &node.step {
                PlanStep::Affine(m) => *m,
                PlanStep::Map(op) => match op.as_ref() {
                    StepOp::Affine(m) => *m,
                    _ => return None,
                },
            };
            acc = crate::package::text_frame::valid_affine(m.compose(acc))?;
            id = node.next;
        }
        Some(acc)
    }

    pub fn suffix_maps(&self, id: Option<SuffixId>) -> Option<Vec<super::map::PlaneMap>> {
        suffix_maps_from(&self.suffixes, id)
    }

    pub fn mask(&self, id: MaskId) -> &Mask { &self.masks[id.0 as usize] }

    pub fn union_members(&self, range: Range<u32>) -> &[MaskId] {
        &self.mask_refs[range.start as usize..range.end as usize]
    }
}

enum NodeKind<'a> {
    Path(&'a PathItem),
    Text(&'a TextItem),
    Group(&'a GroupItem),
}

struct BuildNode<'a> {
    id: ItemId,
    pos: Position,
    parent: Option<usize>,
    sibling_rank: u32,
    hidden: bool,
    locked: bool,
    kind: NodeKind<'a>,
    children: Vec<usize>,
    after_cut_suffix: Option<SuffixId>,
    pending_suffix: Option<SuffixId>,
    step_suffixes: Vec<Option<SuffixId>>,
    r8_images: Vec<Option<BindingId>>,
    r9_mask: Option<MaskId>,
    initial_mask: MaskId,
    pending_painted: MaskId,
    painted_mask: MaskId,
    bounds: Option<[f64; 4]>,
}

struct PlanBuilder<'a> {
    object: &'a VectorObject,
    ops: Vec<PlanOp>,
    masks: Vec<Mask>,
    mask_refs: Vec<MaskId>,
    suffixes: Vec<SuffixNode>,
    bindings: Vec<ImageBinding>,
}

impl<'a> PlanBuilder<'a> {
    fn new(object: &'a VectorObject) -> Self {
        Self {
            object,
            ops: Vec::new(),
            masks: vec![Mask::Empty],
            mask_refs: Vec::new(),
            suffixes: Vec::new(),
            bindings: Vec::new(),
        }
    }

    fn push_mask(&mut self, mask: Mask) -> MaskId {
        if matches!(mask, Mask::Empty) { return MaskId(0); }
        let id = MaskId(self.masks.len() as u32);
        self.masks.push(mask);
        id
    }

    fn union(&mut self, parts: &[MaskId]) -> MaskId {
        let mut live = Vec::with_capacity(parts.len());
        for &m in parts {
            if m != MaskId(0) { live.push(m); }
        }
        match live.as_slice() {
            [] => MaskId(0),
            [single] => *single,
            _ => {
                let start = self.mask_refs.len() as u32;
                self.mask_refs.extend(live);
                let end = self.mask_refs.len() as u32;
                self.push_mask(Mask::Union(start..end))
            }
        }
    }

    fn map_mask(&mut self, mask: MaskId, step: PlanStep) -> MaskId {
        if mask == MaskId(0) { return MaskId(0); }
        if let PlanStep::Affine(m) = step && m.is_identity() { return mask; }
        self.push_mask(Mask::Map { mask, step })
    }

    fn intersect_mask(&mut self, mask: MaskId, cut: &(PathGeometry, FillRule)) -> MaskId {
        if mask == MaskId(0) { return MaskId(0); }
        self.push_mask(Mask::Intersect { mask, cut: Arc::new(cut.0.clone()), rule: cut.1 })
    }

    fn push_suffix(&mut self, step: PlanStep, next: Option<SuffixId>) -> Option<SuffixId> {
        if let PlanStep::Affine(m) = step && m.is_identity() { return next; }
        let id = SuffixId(self.suffixes.len() as u32);
        self.suffixes.push(SuffixNode { step, next });
        Some(id)
    }

    fn scan_step_suffixes(&mut self, steps: Option<&StepList>, outer: Option<SuffixId>) -> (Option<SuffixId>, Vec<Option<SuffixId>>) {
        let Some(list) = steps else { return (outer, Vec::new()); };
        let mut after = vec![None; list.entries.len()];
        let mut cur = outer;
        for (i, entry) in list.entries.iter().enumerate().rev() {
            after[i] = cur;
            if let StepEntry::Map { op, .. } = entry {
                cur = self.push_suffix(PlanStep::Map(op.clone()), cur);
            }
        }
        (cur, after)
    }

    fn index_r8_images(&mut self, text: &TextItem, playback: &TextPlayback) -> Vec<Option<BindingId>> {
        let mut out = Vec::new();
        let mut stack: Vec<(&[ResultDraw], usize)> = vec![(&playback.ink, 0)];
        while let Some((slice, idx)) = stack.last_mut() {
            if *idx >= slice.len() { stack.pop(); continue; }
            let draw = &slice[*idx];
            *idx += 1;
            match draw {
                ResultDraw::Shape { .. } => out.push(None),
                ResultDraw::Group { children, .. } => {
                    out.push(None);
                    stack.push((children, 0));
                }
                ResultDraw::Image { media_key, transform, sampling, .. } => {
                    let binding = usize::try_from(*media_key)
                        .ok()
                        .and_then(|k| text.media.get(k).copied())
                        .and_then(|slot| match self.object.slots().get(slot) {
                            Some(Slot::Image(image)) => {
                                let bid = BindingId(self.bindings.len() as u32);
                                self.bindings.push(ImageBinding { image: image.clone(), slot, transform: *transform, sampling: *sampling });
                                Some(bid)
                            }
                            _ => None,
                        });
                    out.push(binding);
                }
            }
        }
        out
    }

    fn coverage_mask(&mut self, refs: &[CoverageRef], pb: &PlaybackRef, r8_images: &[Option<BindingId>]) -> MaskId {
        let mut parts = Vec::with_capacity(refs.len());
        let inst_len = pb.get().instances.len();
        for &r in refs {
            match r {
                CoverageRef::Instance(i) => if usize::try_from(i).is_ok_and(|k| k < inst_len) {
                    parts.push(self.push_mask(Mask::Instance { playback: pb.clone(), index: i as u32 }));
                },
                CoverageRef::Image(j) => if let Some(Some(bid)) = usize::try_from(j).ok().and_then(|k| r8_images.get(k)) {
                    parts.push(self.push_mask(Mask::ImageRegion(*bid)));
                },
            }
        }
        self.union(&parts)
    }

    fn r8_painted_mask(&mut self, pb: &PlaybackRef, r8_images: &[Option<BindingId>]) -> MaskId {
        let mut parts = Vec::new();
        let mut stack: Vec<(&[ResultDraw], usize)> = vec![(&pb.get().ink, 0)];
        let mut ord = 0usize;
        while let Some((slice, idx)) = stack.last_mut() {
            if *idx >= slice.len() { stack.pop(); continue; }
            let draw = &slice[*idx];
            *idx += 1;
            let cur_ord = ord;
            ord += 1;
            match draw {
                ResultDraw::Shape { coverage, paints } => {
                    let base = self.coverage_mask(coverage, pb, r8_images);
                    for entry in paints.entries.iter() {
                        match entry {
                            PaintEntry::Fill(_) => parts.push(base),
                            PaintEntry::Stroke(s) if s.width > 0. => {
                                let sm = if base == MaskId(0) { MaskId(0) } else { self.push_mask(Mask::ClosedStroke { mask: base, stroke: s.clone() }) };
                                parts.push(sm);
                            }
                            _ => {}
                        }
                    }
                }
                ResultDraw::Image { .. } => if let Some(bid) = r8_images.get(cur_ord).copied().flatten() {
                    parts.push(self.push_mask(Mask::ImageRegion(bid)));
                },
                ResultDraw::Group { children, .. } => stack.push((children, 0)),
            }
        }
        self.union(&parts)
    }

    fn emit_r8(&mut self, owner: ItemId, pb: &PlaybackRef, r8_images: &[Option<BindingId>], r9_mask: MaskId, suffix: Option<SuffixId>) {
        enum Frame<'b> { List(&'b [ResultDraw], usize), Close(usize, f64) }
        let mut stack = vec![Frame::List(&pb.get().ink, 0)];
        let mut ord = 0u32;
        while let Some(top) = stack.last_mut() {
            match top {
                Frame::Close(begin_idx, opacity) => {
                    let (b, op) = (*begin_idx, *opacity);
                    stack.pop();
                    let end_idx = self.ops.len() as u32;
                    if let PlanOp::Begin { end, .. } = &mut self.ops[b] { *end = end_idx; }
                    self.ops.push(PlanOp::End { cut: None, opacity: op });
                }
                Frame::List(slice, idx) => {
                    if *idx >= slice.len() { stack.pop(); continue; }
                    let draw = &slice[*idx];
                    *idx += 1;
                    let cur_ord = ord;
                    ord += 1;
                    match draw {
                        ResultDraw::Shape { coverage, paints } => {
                            let base = self.coverage_mask(coverage, pb, r8_images);
                            for entry in paints.entries.iter() {
                                match entry {
                                    PaintEntry::Fill(f) => self.ops.push(PlanOp::Paint {
                                        owner, ordinal: Some(cur_ord), mask: base, paint: f.paint.clone(),
                                        stroke: None, box_mask: r9_mask, suffix,
                                    }),
                                    PaintEntry::Stroke(s) if s.width > 0. => {
                                        let sm = if base == MaskId(0) { MaskId(0) } else { self.push_mask(Mask::ClosedStroke { mask: base, stroke: s.clone() }) };
                                        self.ops.push(PlanOp::Paint {
                                            owner, ordinal: Some(cur_ord), mask: sm, paint: s.paint.clone(),
                                            stroke: Some(s.clone()), box_mask: r9_mask, suffix,
                                        });
                                    }
                                    _ => {}
                                }
                            }
                        }
                        ResultDraw::Image { .. } => if let Some(binding) = r8_images.get(cur_ord as usize).copied().flatten()
                            && let Some(placement) = self.image_placement(binding, suffix)
                        {
                            self.ops.push(PlanOp::Image { owner, ordinal: Some(cur_ord), binding, suffix, placement });
                        },
                        ResultDraw::Group { opacity, children } => {
                            let begin_idx = self.ops.len();
                            self.ops.push(PlanOp::Begin { owner, ordinal: Some(cur_ord), end: 0 });
                            stack.push(Frame::Close(begin_idx, *opacity));
                            stack.push(Frame::List(children, 0));
                        }
                    }
                }
            }
        }
    }

    fn compute_steps_painted(&mut self, initial: MaskId, pending_painted: MaskId, steps: Option<&StepList>) -> MaskId {
        let Some(list) = steps else { return pending_painted; };
        let mut current = initial;
        let mut pending = pending_painted;
        let mut pending_spliced = false;
        let mut emitted = Vec::new();
        for entry in list.entries.iter() {
            match entry {
                StepEntry::Map { op, .. } => {
                    current = self.map_mask(current, PlanStep::Map(op.clone()));
                    if !pending_spliced { pending = self.map_mask(pending, PlanStep::Map(op.clone())); }
                    let merged = self.union(&emitted);
                    emitted.clear();
                    if merged != MaskId(0) { emitted.push(self.map_mask(merged, PlanStep::Map(op.clone()))); }
                }
                StepEntry::Paint(PaintEntry::Fill(_)) => emitted.push(current),
                StepEntry::Paint(PaintEntry::Stroke(s)) if s.width > 0. => {
                    if current != MaskId(0) {
                        emitted.push(self.push_mask(Mask::ClosedStroke { mask: current, stroke: s.clone() }));
                    }
                }
                StepEntry::Contents { .. } => {
                    emitted.push(pending);
                    pending_spliced = true;
                }
                StepEntry::Paint(_) => {}
            }
        }
        self.union(&emitted)
    }

    fn suffix_maps(&self, id: Option<SuffixId>) -> Option<Vec<super::map::PlaneMap>> {
        suffix_maps_from(&self.suffixes, id)
    }

    fn image_placement(&self, binding: BindingId, suffix: Option<SuffixId>) -> Option<Affine64> {
        let image = &self.bindings[binding.0 as usize];
        let [min, max] = image.transform.bounds(image.image.extent);
        let place = super::shape::affine_at_middle(self.suffix_maps(suffix)?, [min[0], min[1], max[0], max[1]])?;
        Some(place.compose(image.transform))
    }

    fn map_bounds_through_suffix(&self, id: Option<SuffixId>, bounds: [f64; 4]) -> Option<[f64; 4]> {
        let maps = self.suffix_maps(id)?;
        match maps.as_slice() {
            [] => return Some(bounds),
            [super::map::PlaneMap::Affine(m)] => return Some(m.map_bounds(bounds)),
            _ => {}
        }
        let [x0, y0, x1, y1] = bounds;
        let span = (x1 - x0).abs().max((y1 - y0).abs()).max(1.0);
        let tol = span / 128.0;
        let mut ring = super::region::Ring::simple(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
        let mut interior: Vec<[f64; 2]> = Vec::with_capacity(9);
        for j in 1..4 {
            let v = j as f64 / 4.0;
            for i in 1..4 {
                let u = i as f64 / 4.0;
                interior.push([x0 + (x1 - x0) * u, y0 + (y1 - y0) * v]);
            }
        }
        for map in &maps {
            ring = map.map_ring(&ring, tol);
            interior = interior.into_iter().filter_map(|p| map.map(p)).collect();
        }
        super::shape::around(ring.points.into_iter().chain(interior))
    }

    fn suffix_stretch(&self, id: Option<SuffixId>, bounds: [f64; 4]) -> f64 {
        let Some(maps) = self.suffix_maps(id) else {
            return 1.0;
        };
        let mut cur = bounds;
        let mut total = 1.0f64;
        for map in &maps {
            let s = map.stretch(cur);
            if s.is_finite() && s > 0.0 {
                total *= s;
            }
            let [x0, y0, x1, y1] = cur;
            let ring = map.map_ring(
                &super::region::Ring::simple(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]),
                (x1 - x0).abs().max((y1 - y0).abs()).max(1.0) / 32.0,
            );
            if let Some(next) = super::shape::around(ring.points) {
                cur = next;
            }
        }
        total
    }

    fn playback_local_bounds(&self, pb: &TextPlayback, r8_images: &[Option<BindingId>]) -> Option<[f64; 4]> {
        let mut bounds = None;
        let pt = |m: Affine64, p: [f32; 2], b: &mut Option<[f64; 4]>| {
            let q = m.map([f64::from(p[0]), f64::from(p[1])]);
            *b = Some(union(*b, [q[0], q[1], q[0], q[1]]));
        };
        for inst in pb.instances.iter() {
            if let Some(o) = usize::try_from(inst.outline).ok().and_then(|i| pb.outlines.get(i)) {
                for c in o.contours.iter() {
                    pt(inst.transform, c.start, &mut bounds);
                    for seg in c.segments.iter() {
                        match *seg {
                            OutlineSegment::Line(a) => pt(inst.transform, a, &mut bounds),
                            OutlineSegment::Cubic(a, b, c) => {
                                pt(inst.transform, a, &mut bounds);
                                pt(inst.transform, b, &mut bounds);
                                pt(inst.transform, c, &mut bounds);
                            }
                        }
                    }
                }
            }
        }
        for bid in r8_images.iter().copied().flatten() {
            let b = &self.bindings[bid.0 as usize];
            let [min, max] = b.transform.bounds(b.image.extent);
            bounds = Some(union(bounds, [min[0], min[1], max[0], max[1]]));
        }
        bounds
    }

    fn emit_step_paint(&mut self, owner: ItemId, current: MaskId, entry: &PaintEntry, suffix: Option<SuffixId>) {
        match entry {
            PaintEntry::Fill(f) => self.ops.push(PlanOp::Paint {
                owner, ordinal: None, mask: current, paint: f.paint.clone(),
                stroke: None, box_mask: current, suffix,
            }),
            PaintEntry::Stroke(s) if s.width > 0. => {
                let sm = if current == MaskId(0) { MaskId(0) } else { self.push_mask(Mask::ClosedStroke { mask: current, stroke: s.clone() }) };
                self.ops.push(PlanOp::Paint {
                    owner, ordinal: None, mask: sm, paint: s.paint.clone(),
                    stroke: Some(s.clone()), box_mask: current, suffix,
                });
            }
            _ => {}
        }
    }
}

fn text_playback(text: &TextItem) -> Option<PlaybackRef> {
    match &text.state {
        TextState::Editable { result: Some(r), .. } => Some(PlaybackRef::Result(r.clone())),
        TextState::Settled { playback: Some(p) } => Some(PlaybackRef::Settled(p.clone())),
        _ => None,
    }
}

pub(crate) fn build_draw_plan(object: &VectorObject) -> DrawPlan {
    enum Open { Group(usize, bool, bool), Opaque }
    let mut nodes: Vec<BuildNode<'_>> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let mut opaque_depth = 0u32;

    for (pos, rec) in object.records() {
        if opaque_depth > 0 {
            match rec {
                Record::Opaque(o) if o.kind & PARENT != 0 => { stack.push(Open::Opaque); opaque_depth += 1; }
                Record::Group(_) => { stack.push(Open::Opaque); opaque_depth += 1; }
                Record::End => if let Some(Open::Opaque) = stack.pop() { opaque_depth -= 1; },
                _ => {}
            }
            continue;
        }
        let (parent, p_hid, p_lck) = match stack.last() {
            Some(&Open::Group(idx, h, l)) => (Some(idx), h, l),
            _ => (None, false, false),
        };
        match rec {
            Record::Path(p) => {
                let idx = nodes.len();
                nodes.push(BuildNode {
                    id: p.id, pos, parent, sibling_rank: 0, hidden: p_hid || p.hidden, locked: p_lck || p.locked,
                    kind: NodeKind::Path(p), children: Vec::new(), after_cut_suffix: None, pending_suffix: None,
                    step_suffixes: Vec::new(), r8_images: Vec::new(), r9_mask: None,
                    initial_mask: MaskId(0), pending_painted: MaskId(0), painted_mask: MaskId(0), bounds: None,
                });
                match parent { Some(pi) => nodes[pi].children.push(idx), None => roots.push(idx) }
            }
            Record::Text(t) => {
                let idx = nodes.len();
                nodes.push(BuildNode {
                    id: t.id, pos, parent, sibling_rank: 0, hidden: p_hid || t.hidden, locked: p_lck || t.locked,
                    kind: NodeKind::Text(t), children: Vec::new(), after_cut_suffix: None, pending_suffix: None,
                    step_suffixes: Vec::new(), r8_images: Vec::new(), r9_mask: None,
                    initial_mask: MaskId(0), pending_painted: MaskId(0), painted_mask: MaskId(0), bounds: None,
                });
                match parent { Some(pi) => nodes[pi].children.push(idx), None => roots.push(idx) }
            }
            Record::Group(g) => {
                let idx = nodes.len();
                let (h, l) = (p_hid || g.hidden, p_lck || g.locked);
                nodes.push(BuildNode {
                    id: g.id, pos, parent, sibling_rank: 0, hidden: h, locked: l,
                    kind: NodeKind::Group(g), children: Vec::new(), after_cut_suffix: None, pending_suffix: None,
                    step_suffixes: Vec::new(), r8_images: Vec::new(), r9_mask: None,
                    initial_mask: MaskId(0), pending_painted: MaskId(0), painted_mask: MaskId(0), bounds: None,
                });
                match parent { Some(pi) => nodes[pi].children.push(idx), None => roots.push(idx) }
                stack.push(Open::Group(idx, h, l));
            }
            Record::Opaque(o) if o.kind & PARENT != 0 => { stack.push(Open::Opaque); opaque_depth += 1; }
            Record::Opaque(_) => {}
            Record::End => { stack.pop(); }
        }
    }

    roots.reverse();
    for (rank, &ri) in roots.iter().enumerate() { nodes[ri].sibling_rank = rank as u32; }
    for n in &mut nodes { n.children.reverse(); }
    for i in 0..nodes.len() {
        let kids = nodes[i].children.clone();
        for (rank, ki) in kids.into_iter().enumerate() { nodes[ki].sibling_rank = rank as u32; }
    }

    let mut preorder = Vec::with_capacity(nodes.len());
    let mut walk_stack: Vec<usize> = roots.iter().rev().copied().collect();
    while let Some(ni) = walk_stack.pop() {
        preorder.push(ni);
        for &ci in nodes[ni].children.iter().rev() { walk_stack.push(ci); }
    }

    let mut builder = PlanBuilder::new(object);

    for &ni in &preorder {
        if nodes[ni].hidden { continue; }
        let outer = nodes[ni].parent.and_then(|pi| nodes[pi].pending_suffix);
        match nodes[ni].kind {
            NodeKind::Path(_) => {
                nodes[ni].after_cut_suffix = outer;
                nodes[ni].pending_suffix = outer;
            }
            NodeKind::Text(t) => {
                let after = builder.push_suffix(PlanStep::Affine(t.placement), outer);
                nodes[ni].after_cut_suffix = after;
                let mode2 = text_playback(t).is_some_and(|p| p.get().mode() == ResultMode::SourcePixels);
                let (pend, step_s) = builder.scan_step_suffixes((!mode2).then_some(t.steps.as_deref()).flatten(), after);
                nodes[ni].pending_suffix = pend;
                nodes[ni].step_suffixes = step_s;
            }
            NodeKind::Group(g) => {
                let after = builder.push_suffix(PlanStep::Affine(g.placement), outer);
                nodes[ni].after_cut_suffix = after;
                let (pend, step_s) = builder.scan_step_suffixes(g.steps.as_deref(), after);
                nodes[ni].pending_suffix = pend;
                nodes[ni].step_suffixes = step_s;
            }
        }
    }

    for &ni in preorder.iter().rev() {
        if nodes[ni].hidden { continue; }
        match nodes[ni].kind {
            NodeKind::Path(p) => {
                let fill_mask = builder.push_mask(Mask::Path { geometry: p.geometry.clone(), rule: p.fill_rule });
                let mut parts = Vec::new();
                for entry in p.style.entries.iter() {
                    match entry {
                        PaintEntry::Fill(_) => parts.push(fill_mask),
                        PaintEntry::Stroke(s) if s.width > 0. => {
                            parts.push(builder.push_mask(Mask::PathStroke { geometry: p.geometry.clone(), stroke: s.clone() }));
                        }
                        _ => {}
                    }
                }
                let mut painted = builder.union(&parts);
                if let Some(clip) = &p.clip { painted = builder.intersect_mask(painted, clip); }
                nodes[ni].initial_mask = fill_mask;
                nodes[ni].painted_mask = painted;
                nodes[ni].bounds = builder.map_bounds_through_suffix(nodes[ni].after_cut_suffix, p.bounds());
            }
            NodeKind::Text(t) => if let Some(pb) = text_playback(t) {
                let r8_imgs = builder.index_r8_images(t, pb.get());
                let r9 = builder.coverage_mask(&pb.get().silhouette, &pb, &r8_imgs);
                let r8_painted = builder.r8_painted_mask(&pb, &r8_imgs);
                let mode2 = pb.get().mode() == ResultMode::SourcePixels;
                let local_painted = if mode2 { r8_painted } else { builder.compute_steps_painted(r9, r8_painted, t.steps.as_deref()) };
                let placed = builder.map_mask(local_painted, PlanStep::Affine(t.placement));
                let local_b = builder.playback_local_bounds(pb.get(), &r8_imgs);
                let mut stroke_pad = 0.0f64;
                let mut draw_stack: Vec<&[ResultDraw]> = vec![&pb.get().ink];
                while let Some(slice) = draw_stack.pop() {
                    for d in slice {
                        match d {
                            ResultDraw::Shape { paints, .. } => {
                                stroke_pad = stroke_pad.max(paints.reach());
                            }
                            ResultDraw::Group { children, .. } => {
                                draw_stack.push(children);
                            }
                            ResultDraw::Image { .. } => {}
                        }
                    }
                }
                if !mode2 && let Some(steps) = &t.steps {
                    for e in steps.entries.iter() {
                        if let StepEntry::Paint(PaintEntry::Stroke(s)) = e { stroke_pad = stroke_pad.max(s.reach()); }
                    }
                }
                let padded = local_b.map(|[x0, y0, x1, y1]| [x0 - stroke_pad, y0 - stroke_pad, x1 + stroke_pad, y1 + stroke_pad]);
                let bent = padded.and_then(|b| builder.map_bounds_through_suffix(nodes[ni].pending_suffix, b));
                nodes[ni].bounds = r8_imgs.iter().flatten().fold(bent, |bounds, &binding| {
                    let Some(placement) = builder.image_placement(binding, nodes[ni].pending_suffix) else { return bounds; };
                    let [min, max] = placement.bounds(builder.bindings[binding.0 as usize].image.extent);
                    Some(union(bounds, [min[0], min[1], max[0], max[1]]))
                });
                nodes[ni].r8_images = r8_imgs;
                nodes[ni].r9_mask = Some(r9);
                nodes[ni].initial_mask = r9;
                nodes[ni].pending_painted = r8_painted;
                nodes[ni].painted_mask = placed;
            },
            NodeKind::Group(g) => {
                let kid_masks: Vec<MaskId> = nodes[ni].children.iter().map(|&ci| nodes[ci].painted_mask).collect();
                let init = builder.union(&kid_masks);
                let mut local = builder.compute_steps_painted(init, init, g.steps.as_deref());
                if let Some(clip) = &g.clip { local = builder.intersect_mask(local, clip); }
                let placed = builder.map_mask(local, PlanStep::Affine(g.placement));
                let mut kid_b = nodes[ni].children.iter().filter_map(|&ci| nodes[ci].bounds).fold(None, |a, b| Some(union(a, b)));
                if let Some(steps) = &g.steps {
                    let mut pad = 0.0f64;
                    for entry in steps.entries.iter() {
                        if let StepEntry::Paint(PaintEntry::Stroke(s)) = entry {
                            pad = pad.max(s.reach());
                        }
                    }
                    if pad > 0.0 && let Some(b) = kid_b {
                        let reach = pad * builder.suffix_stretch(nodes[ni].after_cut_suffix, b);
                        kid_b = Some([b[0] - reach, b[1] - reach, b[2] + reach, b[3] + reach]);
                    }
                }
                nodes[ni].bounds = kid_b;
                nodes[ni].initial_mask = init;
                nodes[ni].pending_painted = init;
                nodes[ni].painted_mask = placed;
            }
        }
    }

    let mut op_ranges: Vec<Range<u32>> = vec![0..0; nodes.len()];
    enum EmitFrame {
        Enter(usize),
        GroupSteps { ni: usize, step_idx: usize, current: MaskId },
        CloseGroup { ni: usize, begin_idx: Option<usize>, op_start: u32 },
    }
    let mut emit_stack: Vec<EmitFrame> = roots.iter().rev().map(|&ri| EmitFrame::Enter(ri)).collect();
    while let Some(frame) = emit_stack.pop() {
        match frame {
            EmitFrame::Enter(ni) => {
                if nodes[ni].hidden { continue; }
                let op_start = builder.ops.len() as u32;
                match nodes[ni].kind {
                    NodeKind::Path(p) => {
                        let suffix = nodes[ni].after_cut_suffix;
                        let fill_mask = nodes[ni].initial_mask;
                        let cut_begin = p.clip.as_ref().map(|_| {
                            let idx = builder.ops.len();
                            builder.ops.push(PlanOp::Begin { owner: p.id, ordinal: None, end: 0 });
                            idx
                        });
                        for entry in p.style.entries.iter() {
                            match entry {
                                PaintEntry::Fill(f) => builder.ops.push(PlanOp::Paint {
                                    owner: p.id, ordinal: None, mask: fill_mask, paint: f.paint.clone(),
                                    stroke: None, box_mask: fill_mask, suffix,
                                }),
                                PaintEntry::Stroke(s) if s.width > 0. => {
                                    let sm = builder.push_mask(Mask::PathStroke { geometry: p.geometry.clone(), stroke: s.clone() });
                                    builder.ops.push(PlanOp::Paint {
                                        owner: p.id, ordinal: None, mask: sm, paint: s.paint.clone(),
                                        stroke: Some(s.clone()), box_mask: fill_mask, suffix,
                                    });
                                }
                                _ => {}
                            }
                        }
                        if let (Some(bi), Some(clip)) = (cut_begin, &p.clip) {
                            let end_idx = builder.ops.len() as u32;
                            if let PlanOp::Begin { end, .. } = &mut builder.ops[bi] { *end = end_idx; }
                            builder.ops.push(PlanOp::End {
                                cut: Some(CutMask { geometry: Arc::new(clip.0.clone()), rule: clip.1, suffix }),
                                opacity: 1.0,
                            });
                        }
                        op_ranges[ni] = op_start..builder.ops.len() as u32;
                    }
                    NodeKind::Text(t) => {
                        if let Some(pb) = text_playback(t) {
                            let r9 = nodes[ni].r9_mask.unwrap_or(MaskId(0));
                            let pend_s = nodes[ni].pending_suffix;
                            let mode2 = pb.get().mode() == ResultMode::SourcePixels;
                            if mode2 || t.steps.is_none() {
                                builder.emit_r8(t.id, &pb, &nodes[ni].r8_images, r9, pend_s);
                            } else if let Some(steps) = &t.steps {
                                let mut cur_mask = r9;
                                for (si, entry) in steps.entries.iter().enumerate() {
                                    match entry {
                                        StepEntry::Map { op, .. } => cur_mask = builder.map_mask(cur_mask, PlanStep::Map(op.clone())),
                                        StepEntry::Paint(pe) => builder.emit_step_paint(t.id, cur_mask, pe, nodes[ni].step_suffixes[si]),
                                        StepEntry::Contents { .. } => builder.emit_r8(t.id, &pb, &nodes[ni].r8_images, r9, pend_s),
                                    }
                                }
                            }
                        }
                        op_ranges[ni] = op_start..builder.ops.len() as u32;
                    }
                    NodeKind::Group(g) => {
                        let need_scope = g.clip.is_some() || g.opacity != 1.0;
                        let begin_idx = need_scope.then(|| {
                            let idx = builder.ops.len();
                            builder.ops.push(PlanOp::Begin { owner: g.id, ordinal: None, end: 0 });
                            idx
                        });
                        emit_stack.push(EmitFrame::CloseGroup { ni, begin_idx, op_start });
                        if g.steps.is_some() {
                            emit_stack.push(EmitFrame::GroupSteps { ni, step_idx: 0, current: nodes[ni].initial_mask });
                        } else {
                            for &ci in nodes[ni].children.iter().rev() { emit_stack.push(EmitFrame::Enter(ci)); }
                        }
                    }
                }
            }
            EmitFrame::GroupSteps { ni, step_idx, mut current } => {
                let NodeKind::Group(g) = nodes[ni].kind else { unreachable!() };
                let steps = g.steps.as_ref().unwrap();
                let mut i = step_idx;
                while i < steps.entries.len() {
                    match &steps.entries[i] {
                        StepEntry::Map { op, .. } => current = builder.map_mask(current, PlanStep::Map(op.clone())),
                        StepEntry::Paint(pe) => builder.emit_step_paint(g.id, current, pe, nodes[ni].step_suffixes[i]),
                        StepEntry::Contents { .. } => {
                            if i + 1 < steps.entries.len() {
                                emit_stack.push(EmitFrame::GroupSteps { ni, step_idx: i + 1, current });
                            }
                            for &ci in nodes[ni].children.iter().rev() { emit_stack.push(EmitFrame::Enter(ci)); }
                            break;
                        }
                    }
                    i += 1;
                }
            }
            EmitFrame::CloseGroup { ni, begin_idx, op_start } => {
                let NodeKind::Group(g) = nodes[ni].kind else { unreachable!() };
                if let Some(bi) = begin_idx {
                    let end_idx = builder.ops.len() as u32;
                    if let PlanOp::Begin { end, .. } = &mut builder.ops[bi] { *end = end_idx; }
                    builder.ops.push(PlanOp::End {
                        cut: g.clip.as_ref().map(|c| CutMask {
                            geometry: Arc::new(c.0.clone()),
                            rule: c.1,
                            suffix: nodes[ni].after_cut_suffix,
                        }),
                        opacity: g.opacity,
                    });
                }
                op_ranges[ni] = op_start..builder.ops.len() as u32;
            }
        }
    }

    let mut children_flat = Vec::new();
    let mut items = Vec::with_capacity(nodes.len());
    let mut index = HashMap::with_capacity_and_hasher(nodes.len(), IdBuild::default());
    let mut plan_bounds = None;
    for (ni, n) in nodes.iter().enumerate() {
        if !n.hidden && n.parent.is_none() && let Some(b) = n.bounds { plan_bounds = Some(union(plan_bounds, b)); }
        let c_start = children_flat.len() as u32;
        children_flat.extend(n.children.iter().map(|&ci| nodes[ci].id));
        let c_end = children_flat.len() as u32;
        index.insert(n.id, items.len() as u32);
        items.push(ItemEntry {
            id: n.id,
            position: n.pos,
            parent: n.parent.map(|pi| nodes[pi].id),
            sibling_rank: n.sibling_rank,
            hidden: n.hidden,
            locked: n.locked,
            op_range: op_ranges[ni].clone(),
            children: c_start..c_end,
            painted_mask: n.painted_mask,
            r9_mask: n.r9_mask,
            bounds: n.bounds,
        });
    }
    let root_ids = roots.into_iter().map(|ri| nodes[ri].id).collect();
    DrawPlan {
        object_transform: object.transform(),
        bounds: plan_bounds,
        ops: builder.ops.into(),
        masks: builder.masks.into(),
        mask_refs: builder.mask_refs.into(),
        suffixes: builder.suffixes.into(),
        bindings: builder.bindings.into(),
        items: items.into(),
        children: children_flat.into(),
        roots: root_ids,
        index,
    }
}

pub type MaskCache = HashMap<(MaskId, u64), Arc<[region::PlacedRings]>>;

#[derive(Clone, Copy, Debug, Default)]
pub struct OutlineBudget {
    pub deadline: Option<web_time::Instant>,
    pub visible: Option<[f64; 4]>,
    pub incomplete: bool,
    pub step_only: bool,
}

const INSTANCE_FLATTEN_TOLERANCE: f64 = 0.25;

pub fn rings_bounds_opt(rings: &[region::Ring]) -> Option<[f64; 4]> {
    let mut bounds: Option<[f64; 4]> = None;
    for ring in rings {
        for &p in &ring.points {
            if p[0].is_finite() && p[1].is_finite() {
                bounds = Some(match bounds {
                    Some([x0, y0, x1, y1]) => [x0.min(p[0]), y0.min(p[1]), x1.max(p[0]), y1.max(p[1])],
                    None => [p[0], p[1], p[0], p[1]],
                });
            }
        }
    }
    bounds
}

fn suffix_maps_from(suffixes: &[SuffixNode], mut id: Option<SuffixId>) -> Option<Vec<map::PlaneMap>> {
    let mut out: Vec<map::PlaneMap> = Vec::new();
    while let Some(s) = id {
        let node = &suffixes[s.0 as usize];
        let step = node.step.to_plane_map()?;
        match (out.last_mut(), step) {
            (Some(map::PlaneMap::Affine(prev)), map::PlaneMap::Affine(next)) => {
                *prev = crate::package::text_frame::valid_affine(next.compose(*prev))?;
            }
            (_, step) => out.push(step),
        }
        id = node.next;
    }
    Some(out)
}

fn step_bounds(plane_map: &map::PlaneMap, bounds: [f64; 4]) -> [f64; 4] {
    let [x0, y0, x1, y1] = bounds;
    let span = (x1 - x0).abs().max((y1 - y0).abs()).max(1.0);
    let mapped = plane_map.map_ring(
        &region::Ring::simple(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]),
        span / 32.0,
    );
    rings_bounds_opt(&[mapped]).unwrap_or(bounds)
}

pub fn chain_stretch(maps: &[map::PlaneMap], bounds: [f64; 4]) -> f64 {
    let mut cur = bounds;
    let mut total = 1.0f64;
    for plane_map in maps {
        let s = plane_map.stretch(cur);
        if s.is_finite() && s > 0.0 {
            total *= s;
        }
        cur = step_bounds(plane_map, cur);
    }
    total.max(1e-6)
}

pub fn chain_is_simple(maps: &[map::PlaneMap], bounds: [f64; 4]) -> bool {
    let mut cur = bounds;
    for plane_map in maps {
        if !region::map_is_simple_on(plane_map, cur) {
            return false;
        }
        cur = step_bounds(plane_map, cur);
    }
    true
}

pub fn map_rings_through_chain(
    rings: &[region::Ring],
    maps: &[map::PlaneMap],
    final_tol: f64,
) -> Vec<region::Ring> {
    let mut cur = rings.to_vec();
    for (idx, plane_map) in maps.iter().enumerate() {
        if cur.is_empty() {
            break;
        }
        let rem_stretch = rings_bounds_opt(&cur).map_or(1.0, |b| chain_stretch(&maps[idx + 1..], b));
        let step_tol = (final_tol / rem_stretch.max(1.0)).max(1e-4);
        cur = region::map_region(&cur, plane_map, step_tol);
    }
    cur
}

fn place_instance(playback: &PlaybackRef, index: u32, tolerance: f64, next_edge: &mut u32) -> Option<region::PlacedRings> {
    let pb = playback.get();
    let inst = pb.instances.get(index as usize)?;
    if !inst.transform.has_area() {
        return None;
    }
    let outline = pb.outlines.get(usize::try_from(inst.outline).ok()?)?;
    let inst_scale = (INSTANCE_FLATTEN_TOLERANCE / tolerance.max(1e-6)) * inst.transform.max_scale();
    let shape = region::normalized_outline(outline, inst_scale)?;
    let edge_offset = *next_edge;
    *next_edge = next_edge.wrapping_add(shape.last_edge.saturating_add(1)).max(1);
    Some(region::PlacedRings { shape, transform: inst.transform, edge_offset })
}

struct ResolveCtx<'a> {
    plan: &'a DrawPlan,
    next_edge: &'a mut u32,
    cache: &'a mut MaskCache,
    budget: &'a mut OutlineBudget,
}

impl ResolveCtx<'_> {
    fn resolve(&mut self, mask: MaskId, tol: f64) -> Vec<region::Ring> {
        resolve_mask_rings(self.plan, mask, tol, self.next_edge, self.cache, self.budget)
    }

    fn stretched(&mut self, mask: MaskId, maps: &[map::PlaneMap], final_tol: f64, initial: Vec<region::Ring>, bounds: [f64; 4]) -> Vec<region::Ring> {
        let stretch = chain_stretch(maps, bounds);
        if stretch > 1.25 {
            self.resolve(mask, (final_tol / stretch).max(1e-5))
        } else {
            initial
        }
    }

    fn map_single(&mut self, mask: MaskId, maps: &[map::PlaneMap], final_tol: f64) -> Vec<region::Ring> {
        let initial = self.resolve(mask, final_tol);
        if initial.is_empty() || maps.is_empty() {
            return initial;
        }
        let base = match rings_bounds_opt(&initial) {
            Some(bounds) => self.stretched(mask, maps, final_tol, initial, bounds),
            None => initial,
        };
        map_rings_through_chain(&base, maps, final_tol)
    }

    fn collect_paths(&mut self, mask: MaskId, maps: &[map::PlaneMap], final_tol: f64, out: &mut Vec<Vec<region::Ring>>) {
        match self.plan.mask(mask) {
            Mask::Empty => {}
            Mask::Union(range) => {
                for &mid in self.plan.union_members(range.clone()) {
                    self.collect_paths(mid, maps, final_tol, out);
                }
            }
            Mask::Map { mask: inner, step } => {
                let Some(first) = step.to_plane_map() else {
                    return;
                };
                let mut combined = Vec::with_capacity(maps.len() + 1);
                if let (map::PlaneMap::Affine(a), Some(map::PlaneMap::Affine(b))) = (&first, maps.first()) {
                    let Some(merged) = crate::package::text_frame::valid_affine(b.compose(*a)) else {
                        return;
                    };
                    combined.push(map::PlaneMap::Affine(merged));
                    combined.extend_from_slice(&maps[1..]);
                } else {
                    combined.push(first);
                    combined.extend_from_slice(maps);
                }
                self.collect_paths(*inner, &combined, final_tol, out);
            }
            Mask::Intersect { mask: inner, cut, rule } => {
                let mut inner_paths = Vec::new();
                self.collect_paths(*inner, &[], final_tol, &mut inner_paths);
                if inner_paths.is_empty() {
                    return;
                }
                let bounds = inner_paths.iter().filter_map(|r| rings_bounds_opt(r)).fold(None, |a, b| Some(union(a, b)));
                let stretch = bounds.map_or(1.0, |b| chain_stretch(maps, b));
                let cut_tol = if stretch > 1.25 { (final_tol / stretch).max(1e-5) } else { final_tol };
                if stretch > 1.25 {
                    inner_paths.clear();
                    self.collect_paths(*inner, &[], cut_tol, &mut inner_paths);
                }
                let cut_shape = region::flatten_geometry(cut, *rule, |p| p, cut_tol, self.next_edge);
                let cut_rings = region::normalize_shape(&cut_shape.rings, cut_shape.rule);
                if cut_rings.is_empty() {
                    return;
                }
                for path in inner_paths {
                    let clipped = region::intersect_regions(&path, &cut_rings, FillRule::NonZero);
                    if !clipped.is_empty() {
                        let mapped = map_rings_through_chain(&clipped, maps, final_tol);
                        if !mapped.is_empty() {
                            out.push(mapped);
                        }
                    }
                }
            }
            Mask::Path { .. }
            | Mask::PathStroke { .. }
            | Mask::Instance { .. }
            | Mask::ImageRegion(_)
            | Mask::ClosedStroke { .. } => {
                let mapped = self.map_single(mask, maps, final_tol);
                if !mapped.is_empty() {
                    out.push(mapped);
                }
            }
        }
    }
}

pub fn resolve_mapped_mask(
    plan: &DrawPlan,
    mask: MaskId,
    maps: &[map::PlaneMap],
    final_tol: f64,
    next_edge: &mut u32,
    cache: &mut MaskCache,
    budget: &mut OutlineBudget,
) -> Vec<region::Ring> {
    if maps.is_empty() {
        return resolve_mask_rings(plan, mask, final_tol, next_edge, cache, budget);
    }
    let mut ctx = ResolveCtx { plan, next_edge, cache, budget };
    if matches!(
        plan.mask(mask),
        Mask::Path { .. }
            | Mask::PathStroke { .. }
            | Mask::Instance { .. }
            | Mask::ImageRegion(_)
            | Mask::ClosedStroke { .. }
    ) {
        return ctx.map_single(mask, maps, final_tol);
    }
    let initial = ctx.resolve(mask, final_tol);
    let Some(bounds) = rings_bounds_opt(&initial) else {
        return Vec::new();
    };
    if chain_is_simple(maps, bounds) {
        let base = ctx.stretched(mask, maps, final_tol, initial, bounds);
        if rings_bounds_opt(&base).is_none_or(|b| chain_is_simple(maps, b)) {
            return map_rings_through_chain(&base, maps, final_tol);
        }
    }
    let mut parts = Vec::new();
    ctx.collect_paths(mask, maps, final_tol, &mut parts);
    match parts.len() {
        0 => Vec::new(),
        1 => parts.pop().unwrap(),
        _ => region::union_normalized(&parts),
    }
}

pub fn resolve_mask_rings(
    plan: &DrawPlan,
    mask: MaskId,
    tolerance: f64,
    next_edge: &mut u32,
    cache: &mut MaskCache,
    budget: &mut OutlineBudget,
) -> Vec<region::Ring> {
    resolve_mask(plan, mask, tolerance, next_edge, cache, budget).iter().flat_map(region::PlacedRings::rings).collect()
}

pub fn resolve_mask(
    plan: &DrawPlan,
    mask: MaskId,
    tolerance: f64,
    next_edge: &mut u32,
    cache: &mut MaskCache,
    budget: &mut OutlineBudget,
) -> Arc<[region::PlacedRings]> {
    let key = (mask, tolerance.to_bits());
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let in_place = |rings| region::PlacedRings::in_place(rings).into_iter().collect::<Vec<_>>();
    let result = match plan.mask(mask) {
        Mask::Empty => Vec::new(),
        Mask::ImageRegion(bid) => {
            let Some(binding) = plan.bindings.get(bid.0 as usize) else {
                return Arc::default();
            };
            in_place(image_mask::image_coverage_rings(&binding.image, binding.sampling, binding.transform, tolerance, next_edge))
        }
        Mask::Path { geometry, rule } => {
            let shape = region::flatten_geometry(geometry, *rule, |p| p, tolerance, next_edge);
            in_place(region::normalize_shape(&shape.rings, shape.rule))
        }
        Mask::PathStroke { geometry, stroke } => {
            let tmp = PathItem::new(
                ItemId(1),
                geometry.clone(),
                Arc::new(Style::new(vec![PaintEntry::Stroke(stroke.clone())])),
            );
            let raw: Vec<region::Ring> = tmp
                .stroke_outline(stroke, tolerance)
                .into_iter()
                .map(region::Ring::simple)
                .collect();
            in_place(region::normalize_shape(&raw, FillRule::NonZero))
        }
        Mask::Instance { playback, index } => place_instance(playback, *index, tolerance, next_edge).into_iter().collect(),
        Mask::Union(range) => {
            let mut members = Vec::new();
            let mut stack: Vec<MaskId> = plan.union_members(range.clone()).iter().rev().copied().collect();
            while let Some(mid) = stack.pop() {
                match plan.mask(mid) {
                    Mask::Union(r) => stack.extend(plan.union_members(r.clone()).iter().rev()),
                    Mask::Instance { playback, index } => members.extend(place_instance(playback, *index, tolerance, next_edge)),
                    _ => members.extend_from_slice(&resolve_mask(plan, mid, tolerance, next_edge, cache, budget)),
                }
            }
            region::union_placed(members)
        }
        Mask::ClosedStroke { mask: inner, stroke } => {
            let base = resolve_mask_rings(plan, *inner, tolerance, next_edge, cache, budget);
            let (rings, complete) = match (budget.step_only, budget.deadline) {
                (true, Some(limit)) => region::stroke_rings_step(&base, stroke, tolerance, budget.visible, limit),
                _ => region::stroke_rings_budgeted(&base, stroke, tolerance, budget.visible, budget.deadline),
            };
            if !complete {
                budget.incomplete = true;
            }
            in_place(rings)
        }
        Mask::Intersect { mask: inner, cut, rule } => {
            let subj = resolve_mask_rings(plan, *inner, tolerance, next_edge, cache, budget);
            if subj.is_empty() {
                return Arc::default();
            }
            let cut_shape = region::flatten_geometry(cut, *rule, |p| p, tolerance, next_edge);
            in_place(region::intersect_regions(&subj, &cut_shape.rings, *rule))
        }
        Mask::Map { mask: inner, step } => {
            let Some(plane_map) = step.to_plane_map() else {
                return Arc::default();
            };
            match &plane_map {
                map::PlaneMap::Affine(m) => {
                    let inner_tol = tolerance / m.max_scale().max(1e-6);
                    let placed = resolve_mask(plan, *inner, inner_tol, next_edge, cache, budget);
                    placed.iter().map(|one| region::PlacedRings { transform: m.compose(one.transform), ..one.clone() }).collect()
                }
                _ => in_place(resolve_mapped_mask(plan, *inner, &[plane_map], tolerance, next_edge, cache, budget)),
            }
        }
    };
    let result: Arc<[region::PlacedRings]> = result.into();
    cache.insert(key, result.clone());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authored::{
        Resource,
        text::{
            FontDescriptor, Frame, OutlineContour, OutlineSegment, ParagraphStyle, ResultInstance,
            ResultStamp, Story, TextOutline, TextRange,
        },
    };
    use crate::color::RgbColor;
    use crate::package::text_result::encode_result;

    fn rect_geo(x: f64, y: f64, w: f64, h: f64) -> PathGeometry {
        let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(Anchor::corner);
        PathGeometry::new(vec![Subpath::new(&pts, true)]).unwrap()
    }

    fn fill_style(c: RgbColor) -> Arc<Style> {
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(c), unknown: None })]))
    }

    fn test_img(seed: u8) -> Image {
        Image::new(crate::color::source::rgba8_source([4, 4], move |x, y| [x as u8 * 50 + seed, y as u8 * 50, seed, 255]))
    }

    fn plain_story_bytes() -> Vec<u8> {
        let s = Story {
            text: Arc::from("A"),
            fonts: Box::from([FontDescriptor::new(vec![Arc::from("Sans")])]),
            chars: Box::from([crate::authored::text::CharStyle::new(0)]),
            paragraphs: Box::from([ParagraphStyle::default()]),
            runs: Box::from([(1, 0)]),
            para_rows: Box::from([(0, 0)]),
            spans: Box::default(),
            writing: None,
            next_mark: None,
        };
        s.canonical_encode().unwrap()
    }

    fn sample_outline() -> TextOutline {
        TextOutline {
            rule: FillRule::NonZero,
            contours: std::sync::Arc::from([OutlineContour {
                start: [0., 0.],
                segments: Box::from([OutlineSegment::Line([10., 0.]), OutlineSegment::Line([10., 10.]), OutlineSegment::Line([0., 10.])]),
            }]),
        }
    }

    fn make_playback(mode: ResultMode, ink: Vec<ResultDraw>, silhouette: Vec<CoverageRef>) -> Vec<u8> {
        let res = TextResult {
            consumed: TextRange::new(0, 1),
            faces: Box::default(),
            fragments: Box::default(),
            clusters: Box::default(),
            playback: TextPlayback {
                stamp: ResultStamp { mode, composer: Arc::from(""), shaper: Arc::from(""), unicode: Arc::from(""), data_hash: None },
                outlines: Box::from([sample_outline()]),
                instances: Box::from([ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() }]),
                ink: ink.into(),
                silhouette: silhouette.into(),
            },
            fit: 1.0,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        encode_result(&res)
    }

    #[test]
    fn cross_chunk_end_hidden_group_and_reverse_siblings() {
        let mut recs = vec![Record::Group(GroupItem::new(ItemId(1)))];
        for i in 2..=70u64 {
            recs.push(Record::Path(PathItem::new(ItemId(i), Arc::new(rect_geo(i as f64, 0., 5., 5.)), fill_style(RgbColor::BLACK))));
        }
        recs.push(Record::End);
        let mut hidden_g = GroupItem::new(ItemId(100));
        hidden_g.hidden = true;
        recs.push(Record::Group(hidden_g));
        recs.push(Record::Path(PathItem::new(ItemId(101), Arc::new(rect_geo(0., 0., 5., 5.)), fill_style(RgbColor::WHITE))));
        recs.push(Record::End);
        let vo = VectorObject::from_records(recs);
        assert!(vo.chunks().len() >= 2);
        let plan = vo.draw_plan();
        assert_eq!(plan.roots.as_ref(), &[ItemId(100), ItemId(1)]);
        assert!(plan.item(ItemId(100)).unwrap().hidden);
        assert!(plan.item(ItemId(101)).unwrap().hidden);
        assert!(plan.item(ItemId(100)).unwrap().op_range.is_empty());
        assert_eq!(plan.item(ItemId(100)).unwrap().painted_mask, MaskId(0));
        assert_eq!(plan.ops.len(), 69);
        let first_owner = match &plan.ops[0] { PlanOp::Paint { owner, .. } => *owner, _ => panic!("expected paint") };
        let last_owner = match &plan.ops[68] { PlanOp::Paint { owner, .. } => *owner, _ => panic!("expected paint") };
        assert_eq!((first_owner, last_owner), (ItemId(70), ItemId(2)));
        assert!(Arc::ptr_eq(&plan, &vo.draw_plan()));
    }

    #[test]
    fn mode2_skips_leaf_steps_and_empty_r9_stays_separate() {
        let sb = plain_story_bytes();
        let fb = Frame::box_frame(40., 20.).canonical_encode().unwrap();
        let shape = ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(0)]), paints: fill_style(RgbColor::BLACK) };
        let rb_m2 = make_playback(ResultMode::SourcePixels, vec![shape.clone()], vec![CoverageRef::Instance(0)]);
        let rb_empty = make_playback(ResultMode::SourceOutlines, vec![shape], vec![]);

        let steps = Arc::new(StepList {
            entries: Box::from([
                StepEntry::Map { op: Arc::new(StepOp::Affine(Affine64([1., 0., 0., 1., 10., 0.]))), unknown: None },
                StepEntry::Paint(PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::WHITE), 4.0))),
                StepEntry::Contents { unknown: None },
                StepEntry::Map { op: Arc::new(StepOp::Affine(Affine64([1., 0., 0., 1., 0., 20.]))), unknown: None },
            ]),
        });

        let mut t_m2 = TextItem::new(ItemId(1), 0, 1, fb.clone().into());
        t_m2.steps = Some(steps.clone());
        let mut t_empty = TextItem::new(ItemId(2), 0, 2, fb.clone().into());
        t_empty.steps = Some(steps.clone());

        let rb_normal = make_playback(
            ResultMode::SourceOutlines,
            vec![ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(0)]), paints: fill_style(RgbColor::BLACK) }],
            vec![CoverageRef::Instance(0)],
        );
        let mut t_steps = TextItem::new(ItemId(3), 0, 3, fb.into());
        t_steps.steps = Some(steps);
        t_steps.placement = Affine64([1., 0., 0., 1., 5., 5.]);

        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![
                Record::Text(Box::new(t_m2)),
                Record::Text(Box::new(t_empty)),
                Record::Text(Box::new(t_steps)),
            ]).chunks().to_vec(),
            Arc::from([
                Slot::TextStory(Resource::from(sb)),
                Slot::TextResult(Resource::from(rb_m2)),
                Slot::TextResult(Resource::from(rb_empty)),
                Slot::TextResult(Resource::from(rb_normal)),
            ]),
        ).resolve_texts().unwrap();

        let plan = vo.draw_plan();
        let m2_ops = &plan.ops[plan.item(ItemId(1)).unwrap().op_range.start as usize..plan.item(ItemId(1)).unwrap().op_range.end as usize];
        assert_eq!(m2_ops.len(), 1);
        let PlanOp::Paint { suffix, .. } = &m2_ops[0] else { panic!("expected paint") };
        assert!(plan.suffix_steps(*suffix).is_empty());

        let empty_ops = &plan.ops[plan.item(ItemId(2)).unwrap().op_range.start as usize..plan.item(ItemId(2)).unwrap().op_range.end as usize];
        assert_eq!(empty_ops.len(), 2);
        let PlanOp::Paint { mask: stroke_mask, .. } = &empty_ops[0] else { panic!("expected stroke") };
        assert_eq!(*stroke_mask, MaskId(0));
        assert_eq!(plan.item(ItemId(2)).unwrap().r9_mask, Some(MaskId(0)));
        assert_ne!(plan.item(ItemId(2)).unwrap().painted_mask, MaskId(0));

        let step_ops = &plan.ops[plan.item(ItemId(3)).unwrap().op_range.start as usize..plan.item(ItemId(3)).unwrap().op_range.end as usize];
        assert_eq!(step_ops.len(), 2);
        let (PlanOp::Paint { mask: k3_m, suffix: k3_s, .. }, PlanOp::Paint { suffix: k6_s, .. }) = (&step_ops[0], &step_ops[1]) else {
            panic!("expected K3 then K6 paint");
        };
        assert_eq!(plan.suffix_steps(*k3_s).len(), 2);
        assert_eq!(plan.suffix_steps(*k6_s).len(), 3);
        let Mask::ClosedStroke { mask: after_a, .. } = plan.mask(*k3_m) else { panic!("expected closed stroke") };
        assert!(matches!(plan.mask(*after_a), Mask::Map { .. }));
    }

    #[test]
    fn a_picture_in_bent_text_lies_at_its_middle_and_inside_the_bounds() {
        let transform = Affine64([10., 0., 0., 10., 0., 0.]);
        let picture = ResultDraw::Image { media_key: 0, transform, sampling: ImageSampling::Linear, cluster: None, glyph: None };
        let playback = make_playback(ResultMode::SourceOutlines, vec![picture], vec![]);
        let bend = Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.8, hd: 0., vd: 0., rect: [0., 0., 160., 40.] });
        let mut text = TextItem::new(ItemId(1), 0, 1, Frame::box_frame(160., 40.).canonical_encode().unwrap().into());
        text.media = Box::from([2]);
        let planned = |text: TextItem| {
            VectorObject::with_slots(
                VectorObject::from_records(vec![Record::Text(Box::new(text))]).chunks().to_vec(),
                Arc::from([Slot::TextStory(Resource::from(plain_story_bytes())), Slot::TextResult(Resource::from(playback.clone())), Slot::Image(test_img(7))]),
            )
            .resolve_texts()
            .unwrap()
            .draw_plan()
        };
        let placed = |plan: &DrawPlan| match plan.ops[0] {
            PlanOp::Image { placement, .. } => placement,
            ref other => panic!("expected a picture, got {other:?}"),
        };
        assert_eq!(placed(&planned(text.clone())), transform);

        text.steps = Some(Arc::new(StepList::new(vec![StepEntry::Map { op: bend.clone(), unknown: None }, StepEntry::Contents { unknown: None }])));
        let plan = planned(text);
        let [at, wanted] = [placed(&plan).map([2., 2.]), super::super::map::PlaneMap::new(&bend).unwrap().map([20., 20.]).unwrap()];
        assert!((at[0] - wanted[0]).hypot(at[1] - wanted[1]) < 1e-9, "{at:?} {wanted:?}");
        let [min, max] = placed(&plan).bounds([4, 4]);
        let [x0, y0, x1, y1] = plan.bounds.unwrap();
        assert!(x0 <= min[0] && y0 <= min[1] && max[0] <= x1 && max[1] <= y1, "{min:?} {max:?} outside {:?}", plan.bounds);
    }

    #[test]
    fn picture_letter_placement_horizon_and_coverage_follow_spec() {
        let arch = Arc::new(StepOp::Bend { style: 4, vertical: false, bend: 1.0, hd: 0., vd: 0., rect: [0., 0., 100., 100.] });
        let persp = Arc::new(StepOp::Perspective {
            rect: [0., 0., 50., 100.],
            corners: [[0., 0.], [100., 0.], [100., 200.], [0., 100.]],
        });
        let constant_grid = Arc::new(StepOp::Grid {
            rect: [0., 0., 100., 100.],
            u: Box::from([0., 1.]),
            v: Box::from([0., 1.]),
            controls: Box::from([[0., 0.]; 16]),
        });
        let run = |d: f64, ops: &[Arc<StepOp>]| {
            let transform = Affine64([25., 0., 0., 25., d, 0.]);
            let picture = ResultDraw::Image { media_key: 0, transform, sampling: ImageSampling::Linear, cluster: None, glyph: None };
            let playback = make_playback(ResultMode::SourceOutlines, vec![picture], vec![CoverageRef::Image(0)]);
            let mut text = TextItem::new(ItemId(1), 0, 1, Frame::box_frame(100., 100.).canonical_encode().unwrap().into());
            text.media = Box::from([2]);
            let mut entries: Vec<StepEntry> = ops.iter().map(|op| StepEntry::Map { op: op.clone(), unknown: None }).collect();
            entries.push(StepEntry::Contents { unknown: None });
            entries.push(StepEntry::Paint(PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })));
            text.steps = Some(Arc::new(StepList::new(entries)));
            let plan = VectorObject::with_slots(
                VectorObject::from_records(vec![Record::Text(Box::new(text))]).chunks().to_vec(),
                Arc::from([Slot::TextStory(Resource::from(plain_story_bytes())), Slot::TextResult(Resource::from(playback)), Slot::Image(test_img(7))]),
            )
            .resolve_texts()
            .unwrap()
            .draw_plan();
            let image_place = plan.ops.iter().find_map(|op| match op { PlanOp::Image { placement, .. } => Some(*placement), _ => None });
            let fill_mask = plan.ops.iter().find_map(|op| match op { PlanOp::Paint { mask, .. } => Some(*mask), _ => None }).unwrap();
            let rings = resolve_mask_rings(&plan, fill_mask, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
            (image_place, rings_bounds_opt(&rings))
        };
        let near = |got: [f64; 6], want: [f64; 6], tol: f64| {
            for (g, w) in got.into_iter().zip(want) {
                assert!((g - w).abs() <= tol, "got {got:?}, want {want:?}");
            }
        };

        near(run(0., std::slice::from_ref(&arch)).0.unwrap().0, [37.5, 0., 0., 25., -25., -50.], 1e-9);
        near(run(0., std::slice::from_ref(&persp)).0.unwrap().0, [100., 50., 0., 50., -100., -100.], 1e-9);
        near(run(0., &[arch, persp.clone()]).0.unwrap().0, [150., 0., 0., 50., -200., -100.], 1e-9);

        let (edge_img, _) = run(49.21875, std::slice::from_ref(&persp));
        near(edge_img.expect("49.21875 stays at horizon equality").0, [409600., 204800., 0., 3200., -806500., -409600.], 1e-6);

        let (past_img, past_fill) = run(50., &[persp]);
        assert!(past_img.is_none(), "shift 50 lies past the horizon");
        let bounds = past_fill.expect("coverage remains when picture letter is omitted");
        for (g, w) in bounds.into_iter().zip([100., 0., 12700., 12800.]) {
            assert!((g - w).abs() <= 1e-6, "coverage bounds {bounds:?}");
        }

        let (const_img, const_fill) = run(0., &[constant_grid]);
        assert!(const_img.is_none() && const_fill.is_none());
    }

    #[test]
    fn forward_ordinal_across_groups_and_same_r_with_different_v19() {
        let sb = plain_story_bytes();
        let fb = Frame::box_frame(40., 20.).canonical_encode().unwrap();
        let ink = vec![
            ResultDraw::Shape {
                coverage: Box::from([CoverageRef::Instance(0), CoverageRef::Image(2)]),
                paints: Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 2.0))])),
            },
            ResultDraw::Group {
                opacity: 0.5,
                children: Box::from([ResultDraw::Image {
                    media_key: 0,
                    transform: Affine64([1., 0., 0., 1., 3., 4.]),
                    sampling: ImageSampling::Linear,
                    cluster: None,
                    glyph: None,
                }]),
            },
        ];
        let rb = make_playback(ResultMode::SourceOutlines, ink, vec![CoverageRef::Instance(0), CoverageRef::Image(2)]);
        let shared_r = Slot::TextResult(Resource::from(rb));
        let mut t1 = TextItem::new(ItemId(1), 0, 1, fb.clone().into());
        t1.media = Box::from([2]);
        let mut t2 = TextItem::new(ItemId(2), 0, 1, fb.into());
        t2.media = Box::from([3]);

        let img_a = test_img(10);
        let img_b = test_img(90);
        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![Record::Text(Box::new(t1)), Record::Text(Box::new(t2))]).chunks().to_vec(),
            Arc::from([
                Slot::TextStory(Resource::from(sb)),
                shared_r,
                Slot::Image(img_a.clone()),
                Slot::Image(img_b.clone()),
            ]),
        ).resolve_texts().unwrap();

        let plan = vo.draw_plan();
        assert_eq!(plan.bindings.len(), 2);
        let slots: BTreeSet<usize> = plan.bindings.iter().map(|b| b.slot).collect();
        assert_eq!(slots, BTreeSet::from([2, 3]));
        assert_ne!(plan.bindings[0].image.id(), plan.bindings[1].image.id());

        let t1_range = plan.item(ItemId(1)).unwrap().op_range.clone();
        let t1_ops = &plan.ops[t1_range.start as usize..t1_range.end as usize];
        assert_eq!(t1_ops.len(), 4);
        let PlanOp::Paint { ordinal: Some(0), mask: stroke_mask, .. } = &t1_ops[0] else { panic!("expected stroke at ord 0") };
        let Mask::ClosedStroke { mask: u_mask, .. } = plan.mask(*stroke_mask) else { panic!("expected closed stroke") };
        let Mask::Union(u_range) = plan.mask(*u_mask) else { panic!("expected union") };
        let members = plan.union_members(u_range.clone());
        assert_eq!(members.len(), 2);
        let Mask::ImageRegion(bid_ref) = plan.mask(members[1]) else { panic!("expected image ref") };
        assert_eq!(plan.bindings[bid_ref.0 as usize].slot, 2);
        let PlanOp::Begin { ordinal: Some(1), end: 7, .. } = t1_ops[1] else { panic!("expected group begin") };
        let PlanOp::Image { ordinal: Some(2), binding: bid_draw, .. } = t1_ops[2] else { panic!("expected image draw") };
        assert_eq!(*bid_ref, bid_draw);
        let PlanOp::End { opacity, .. } = t1_ops[3] else { panic!("expected group end") };
        assert_eq!(opacity, 0.5);
    }

    #[test]
    fn tiny_non_collapsed_placements_keep_coverage_while_collapsed_and_nonfinite_drop() {
        let square_plan = |side: f32, transform: Affine64| {
            let outline = TextOutline {
                rule: FillRule::NonZero,
                contours: Arc::from([OutlineContour {
                    start: [0.0, 0.0],
                    segments: Box::from([
                        OutlineSegment::Line([side, 0.0]),
                        OutlineSegment::Line([side, side]),
                        OutlineSegment::Line([0.0, side]),
                    ]),
                }]),
            };
            let result = TextResult {
                consumed: TextRange::new(0, 1),
                faces: Box::default(),
                fragments: Box::default(),
                clusters: Box::default(),
                playback: TextPlayback {
                    stamp: ResultStamp {
                        mode: ResultMode::SourceOutlines,
                        composer: Arc::from("test/1"),
                        shaper: Arc::from(""),
                        unicode: Arc::from(""),
                        data_hash: None,
                    },
                    outlines: Box::from([outline]),
                    instances: Box::from([ResultInstance { outline: 0, glyph: None, cluster: None, transform }]),
                    ink: Box::from([ResultDraw::Shape {
                        coverage: Box::from([CoverageRef::Instance(0)]),
                        paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
                    }]),
                    silhouette: Box::from([CoverageRef::Instance(0)]),
                },
                fit: 1.0,
                hints: Box::default(),
                unknown_ignorable: Box::default(),
            };
            let sb = plain_story_bytes();
            let fb = Frame::box_frame(64., 64.).canonical_encode().unwrap();
            let rb = crate::package::text_result::encode_result(&result);
            let t = TextItem::new(ItemId(1), 0, 1, fb.into());
            let vo = VectorObject::with_slots(
                VectorObject::from_records(vec![Record::Text(Box::new(t))]).chunks().to_vec(),
                Arc::from([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]),
            ).resolve_texts().unwrap();
            let plan = vo.draw_plan();
            let PlanOp::Paint { mask, .. } = plan.ops[0] else { panic!("expected paint") };
            let (mut next_edge, mut cache, mut budget) = (1u32, MaskCache::default(), OutlineBudget::default());
            resolve_mask_rings(&plan, mask, 0.25, &mut next_edge, &mut cache, &mut budget)
        };

        for (side, scale) in [(32.0f32, 1.0f64), (2.0f32.powi(35), 2.0f64.powi(-30)), (2.0f32.powi(40), 2.0f64.powi(-35))] {
            let rings = square_plan(side, Affine64([scale, 0.0, 0.0, scale, 0.0, 0.0]));
            assert_eq!(rings.len(), 1, "side={side} scale={scale}");
            let b = rings_bounds_opt(&rings).expect("non-empty bounds");
            assert!((b[0] - 0.0).abs() < 1e-6 && (b[1] - 0.0).abs() < 1e-6 && (b[2] - 32.0).abs() < 1e-6 && (b[3] - 32.0).abs() < 1e-6, "bounds {b:?}");
        }
        let mirrored = square_plan(2.0f32.powi(35), Affine64([-2.0f64.powi(-30), 0.0, 0.0, 2.0f64.powi(-30), 32.0, 0.0]));
        assert_eq!(mirrored.len(), 1, "mirrored tiny placement keeps coverage");
        assert!(square_plan(32.0, Affine64([1.0, 2.0, 2.0, 4.0, 0.0, 0.0])).is_empty(), "exactly collapsed");
        assert!(square_plan(32.0, Affine64([0.0, 0.0, 0.0, 0.0, 0.0, 0.0])).is_empty(), "zero matrix");
        assert!(Affine64([2.0f64.powi(600), 0.0, 0.0, 2.0f64.powi(600), 0.0, 0.0]).has_area(), "finite non-collapsed placement whose product overflows f64 still has area");

        let img = test_img(10);
        let mut next = 1u32;
        let tiny_img = super::image_mask::image_coverage_rings(&img, ImageSampling::Nearest, Affine64([2.0f64.powi(-30), 0.0, 0.0, 2.0f64.powi(-30), 0.0, 0.0]), 0.25, &mut next);
        assert_eq!(tiny_img.len(), 1, "tiny image placement keeps coverage");
        assert!(super::image_mask::image_coverage_rings(&img, ImageSampling::Nearest, Affine64([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]), 0.25, &mut next).is_empty(), "collapsed image drops");
        assert!(super::image_mask::image_coverage_rings(&img, ImageSampling::Nearest, Affine64([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]), 0.25, &mut next).is_empty(), "nonfinite image drops");
    }

    #[test]
    fn folded_letters_keep_ink_while_single_path_dot_and_stem_cancel() {
        let folding_grid = Arc::new(StepOp::Grid {
            rect: [0., 0., 100., 100.],
            u: Box::from([0., 0.5, 1.]),
            v: Box::from([0., 1.]),
            controls: (0..4)
                .flat_map(|j| [0., 100. / 3., 200. / 3., 100., 200. / 3., 100. / 3., 0.].into_iter().map(move |x| [x, 100. * j as f64 / 3.]))
                .collect(),
        });
        let box_contour = |x0: f32, y0: f32, x1: f32, y1: f32| OutlineContour {
            start: [x0, y0],
            segments: Box::from([OutlineSegment::Line([x1, y0]), OutlineSegment::Line([x1, y1]), OutlineSegment::Line([x0, y1])]),
        };
        let make_text_obj = |outlines: Vec<TextOutline>, instances: Vec<ResultInstance>, steps: Vec<StepEntry>| {
            let refs: Box<[CoverageRef]> = (0..instances.len() as u64).map(CoverageRef::Instance).collect();
            let result = TextResult {
                consumed: TextRange::new(0, 1),
                faces: Box::default(),
                fragments: Box::default(),
                clusters: Box::default(),
                playback: TextPlayback {
                    stamp: ResultStamp { mode: ResultMode::SourceOutlines, composer: Arc::from("test/1"), shaper: Arc::from(""), unicode: Arc::from(""), data_hash: None },
                    outlines: outlines.into(),
                    instances: instances.into(),
                    ink: Box::from([ResultDraw::Shape { coverage: refs.clone(), paints: fill_style(RgbColor::BLACK) }]),
                    silhouette: refs,
                },
                fit: 1.0,
                hints: Box::default(),
                unknown_ignorable: Box::default(),
            };
            let mut text = TextItem::new(ItemId(1), 0, 1, Frame::box_frame(100., 100.).canonical_encode().unwrap().into());
            text.steps = Some(Arc::new(StepList::new(steps)));
            VectorObject::with_slots(
                VectorObject::from_records(vec![Record::Text(Box::new(text))]).chunks().to_vec(),
                Arc::from([
                    Slot::TextStory(Resource::from(plain_story_bytes())),
                    Slot::TextResult(Resource::from(encode_result(&result))),
                ]),
            )
            .resolve_texts()
            .unwrap()
        };
        let fold_fill_steps = vec![
            StepEntry::Map { op: folding_grid.clone(), unknown: None },
            StepEntry::Contents { unknown: None },
            StepEntry::Paint(PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })),
        ];

        for (label, w, x2) in [("adjacent", 50.0f32, 50.0f64), ("overlapping", 60.0f32, 40.0f64)] {
            let outline = TextOutline { rule: FillRule::NonZero, contours: Arc::from([box_contour(0., 0., w, 100.)]) };
            let instances = vec![
                ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() },
                ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64([1., 0., 0., 1., x2, 0.]) },
            ];
            let vo = make_text_obj(vec![outline], instances, fold_fill_steps.clone());
            let plan = vo.draw_plan();
            let PlanOp::Paint { mask: r8_mask, suffix: r8_suffix, .. } = plan.ops[0] else { panic!("expected contents fill") };
            let r8_maps = plan.suffix_maps(r8_suffix).unwrap();
            let r8_rings = resolve_mapped_mask(&plan, r8_mask, &r8_maps, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
            assert!(region::point_in_rings([50.0, 50.0], &r8_rings), "{label} contents lost ink at (50, 50)");
            let PlanOp::Paint { mask: after_fold_mask, .. } = plan.ops[1] else { panic!("expected post-fold fill") };
            let rings = resolve_mask_rings(&plan, after_fold_mask, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
            assert!(region::point_in_rings([50.0, 50.0], &rings), "{label} letters lost ink at (50, 50)");
        }

        let mut inner_g = GroupItem::new(ItemId(2));
        inner_g.clip = Some(Arc::new((rect_geo(0., 0., 100., 80.), FillRule::NonZero)));
        let mut outer_g = GroupItem::new(ItemId(1));
        outer_g.steps = Some(Arc::new(StepList::new(fold_fill_steps.clone())));
        let cut_vo = VectorObject::from_records(vec![
            Record::Group(outer_g),
            Record::Group(inner_g),
            Record::Path(PathItem::new(ItemId(3), Arc::new(rect_geo(0., 0., 50., 100.)), fill_style(RgbColor::BLACK))),
            Record::Path(PathItem::new(ItemId(4), Arc::new(rect_geo(50., 0., 50., 100.)), fill_style(RgbColor::BLACK))),
            Record::End,
            Record::End,
        ]);
        let cut_plan = cut_vo.draw_plan();
        let PlanOp::Paint { mask: cut_fill_mask, .. } = cut_plan.ops.last().unwrap() else { panic!("expected group fill") };
        let cut_rings = resolve_mask_rings(&cut_plan, *cut_fill_mask, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
        assert!(region::point_in_rings([50.0, 40.0], &cut_rings), "cut before fold must keep each path");
        assert!(!region::point_in_rings([50.0, 90.0], &cut_rings), "cut before fold must trim below y=80");

        let joined_stroke = Stroke { cap: Cap::Butt, join: Join::Miter, miter_limit: 4.0, ..Stroke::new(Paint::color(RgbColor::BLACK), 10.0) };
        let asym_vo = make_text_obj(
            vec![
                TextOutline { rule: FillRule::NonZero, contours: Arc::from([box_contour(0., 0., 50., 100.)]) },
                TextOutline { rule: FillRule::NonZero, contours: Arc::from([box_contour(50., 0., 80., 100.)]) },
            ],
            vec![
                ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() },
                ResultInstance { outline: 1, glyph: None, cluster: None, transform: Affine64::default() },
            ],
            vec![
                StepEntry::Paint(PaintEntry::Stroke(joined_stroke)),
                StepEntry::Map { op: folding_grid.clone(), unknown: None },
                StepEntry::Contents { unknown: None },
            ],
        );
        let asym_plan = asym_vo.draw_plan();
        let PlanOp::Paint { mask: stroke_mask, suffix: stroke_suffix, .. } = asym_plan.ops[0] else { panic!("expected stroke") };
        let stroke_rings = resolve_mapped_mask(&asym_plan, stroke_mask, &asym_plan.suffix_maps(stroke_suffix).unwrap(), 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
        assert!(region::point_in_rings([10.0, 0.0], &stroke_rings), "unfolded part of joined stroke stays inside");
        assert!(!region::point_in_rings([60.0, 0.0], &stroke_rings), "folded stroke around joined letters cancels as one path");
        assert!(!region::point_in_rings([99.0, 50.0], &stroke_rings), "joined stroke has no interior seam at x=50");

        let i_outline = TextOutline {
            rule: FillRule::NonZero,
            contours: Arc::from([box_contour(10., 0., 40., 100.), box_contour(60., 0., 90., 100.)]),
        };
        let i_vo = make_text_obj(
            vec![i_outline],
            vec![ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() }],
            fold_fill_steps,
        );
        let i_plan = i_vo.draw_plan();
        let PlanOp::Paint { mask: i_mask, .. } = i_plan.ops[1] else { panic!("expected post-fold fill") };
        for tol in [1.0, 0.25, 0.0625, 0.01] {
            let rings = resolve_mask_rings(&i_plan, i_mask, tol, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
            assert!(!region::point_in_rings([50.0, 50.0], &rings), "dot and stem must cancel at tol={tol}");
        }

        let z_fold = Arc::new(StepOp::Grid {
            rect: [0., 0., 96., 96.],
            u: Box::from([0., 0.25, 0.5, 1.]),
            v: Box::from([0., 1.]),
            controls: (0..4)
                .flat_map(|j| [0., 32., 64., 96., 64., 32., 0., 32., 64., 96.].into_iter().map(move |x| [x, 32. * j as f64]))
                .collect(),
        });
        let v_fold = Arc::new(StepOp::Grid {
            rect: [0., 0., 96., 96.],
            u: Box::from([0., 0.5, 1.]),
            v: Box::from([0., 1.]),
            controls: (0..4)
                .flat_map(|j| [0., 32., 64., 96., 64., 32., 0.].into_iter().map(move |x| [x, 32. * j as f64]))
                .collect(),
        });
        let u_contour = OutlineContour {
            start: [0., 0.],
            segments: Box::from([
                OutlineSegment::Line([16., 0.]),
                OutlineSegment::Line([16., 88.]),
                OutlineSegment::Line([48., 88.]),
                OutlineSegment::Line([48., 0.]),
                OutlineSegment::Line([72., 0.]),
                OutlineSegment::Line([72., 96.]),
                OutlineSegment::Line([0., 96.]),
            ]),
        };
        let two_step_vo = make_text_obj(
            vec![TextOutline { rule: FillRule::NonZero, contours: Arc::from([u_contour]) }],
            vec![ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() }],
            vec![
                StepEntry::Map { op: z_fold.clone(), unknown: None },
                StepEntry::Map { op: v_fold.clone(), unknown: None },
                StepEntry::Contents { unknown: None },
                StepEntry::Paint(PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })),
            ],
        );
        let (zm, vm) = (map::PlaneMap::new(&z_fold).unwrap(), map::PlaneMap::new(&v_fold).unwrap());
        let composed_count: i32 = [10., 68., 14.].into_iter().map(|x| {
            let p1 = zm.map([x, 48.]).unwrap();
            let p2 = vm.map(p1).unwrap();
            assert!((p2[0] - 80.).hypot(p2[1] - 48.) < 1e-12, "{p2:?}");
            let det = |m: Affine64| m.0[0] * m.0[3] - m.0[1] * m.0[2];
            (det(zm.jacobian([x, 48.]).unwrap()) * det(vm.jacobian(p1).unwrap())).signum() as i32
        }).sum();
        assert_eq!(composed_count, 1);
        let two_plan = two_step_vo.draw_plan();
        let PlanOp::Paint { mask: r8_m, suffix: r8_s, .. } = two_plan.ops[0] else { panic!("expected contents fill") };
        let r8_out = resolve_mapped_mask(&two_plan, r8_m, &two_plan.suffix_maps(r8_s).unwrap(), 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
        let PlanOp::Paint { mask: post_m, .. } = two_plan.ops[1] else { panic!("expected post-fold fill") };
        let post_out = resolve_mask_rings(&two_plan, post_m, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
        for rings in [&r8_out, &post_out] {
            assert!(region::point_in_rings([32.0, 48.0], rings));
            assert!(!region::point_in_rings([80.0, 48.0], rings));
        }

        let simple_bend = Arc::new(StepOp::Bend { style: 4, vertical: false, bend: 0.25, hd: 0., vd: 0., rect: [0., 0., 100., 100.] });
        let simple_vo = make_text_obj(
            vec![TextOutline { rule: FillRule::NonZero, contours: Arc::from([box_contour(0., 0., 55., 100.)]) }],
            vec![
                ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() },
                ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64([1., 0., 0., 1., 45., 0.]) },
            ],
            vec![StepEntry::Map { op: simple_bend, unknown: None }, StepEntry::Contents { unknown: None }],
        );
        let simple_plan = simple_vo.draw_plan();
        let PlanOp::Paint { mask: s_mask, suffix: s_suffix, .. } = simple_plan.ops[0] else { panic!("expected fill") };
        let s_maps = simple_plan.suffix_maps(s_suffix).unwrap();
        let mapped = resolve_mapped_mask(&simple_plan, s_mask, &s_maps, 0.25, &mut 1, &mut MaskCache::default(), &mut OutlineBudget::default());
        let (mut edge, mut cache, mut budget) = (1, MaskCache::default(), OutlineBudget::default());
        let initial = resolve_mask_rings(&simple_plan, s_mask, 0.25, &mut edge, &mut cache, &mut budget);
        let st = chain_stretch(&s_maps, rings_bounds_opt(&initial).unwrap());
        let base = if st > 1.25 { resolve_mask_rings(&simple_plan, s_mask, (0.25 / st).max(1e-5), &mut edge, &mut cache, &mut budget) } else { initial };
        assert_eq!(mapped, map_rings_through_chain(&base, &s_maps, 0.25));
    }
}
