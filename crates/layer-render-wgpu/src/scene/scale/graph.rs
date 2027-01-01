use super::*;
use std::collections::{HashMap, HashSet};
use super::super::vectors::{Moving, VectorItems};

pub(super) type Node = Arc<Expression>;

pub(super) enum Expression {
    Color([u32; 4]),
    Objects {content:object_spatial::Content,preview:bool},
    Vector { owner: OccurrenceHandle, offset: [u64; 2], items: VectorItems },
    VectorPreview { owner: OccurrenceHandle },
    VectorMotion { owner: OccurrenceHandle },
    Source { id: SourceTarget, frame: SourceFrame, extent: [u32; 2], outside: u32, pigment_only: bool, tone: u32 },
    Opacity { input: Node, opacity: u32 },
    Combine { front: Node, back: Node, blend: u32, flags: u32 },
    Effect { input: Node, chain: Vec<(OccurrenceHandle, u64)>, masks: Vec<Option<Node>>, radius: Option<u32> },
}
#[derive(PartialEq, Eq, Hash)]
enum Fields<'a> {
    Color(&'a [u32; 4]),
    Objects(&'a object_spatial::Content, bool),
    Vector(OccurrenceHandle, &'a [u64; 2], &'a VectorItems),
    VectorPreview(OccurrenceHandle),
    VectorMotion(OccurrenceHandle),
    Source(SourceTarget, SourceFrame, [u32; 2], u32, bool, u32),
    Opacity(u32),
    Combine(u32, u32),
    Effect(&'a [(OccurrenceHandle, u64)], usize, Option<u32>),
}
static DETACHED: std::sync::LazyLock<Node> = std::sync::LazyLock::new(|| Arc::new(Expression::Color([0; 4])));
impl PartialEq for Expression {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) { return true; }
        let (mut a, mut b) = (self, other);
        let mut pending: Vec<(&Self, &Self)> = Vec::new();
        loop {
            if !std::ptr::eq(a, b) {
                if a.fields() != b.fields() { return false; }
                let mut next = None;
                for pair in a.links().zip(b.links()) {
                    match pair {
                        (Some(la), Some(lb)) => {
                            if !Arc::ptr_eq(la, lb) {
                                let pair = (la.as_ref(), lb.as_ref());
                                if next.is_none() { next = Some(pair); } else { pending.push(pair); }
                            }
                        }
                        (None, None) => {}
                        _ => return false,
                    }
                }
                if let Some(pair) = next { (a, b) = pair; continue; }
            }
            let Some(pair) = pending.pop() else { return true; };
            (a, b) = pair;
        }
    }
}
impl Eq for Expression {}
const HASHED_NODES: usize = 16;
impl std::hash::Hash for Expression {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let mut pending: [Option<&Self>; HASHED_NODES] = [None; HASHED_NODES];
        pending[0] = Some(self);
        let (mut head, mut tail) = (0usize, 1usize);
        while head < tail {
            let node = pending[head].unwrap();
            head += 1;
            node.fields().hash(state);
            if tail < HASHED_NODES {
                for child in node.children() {
                    pending[tail] = Some(child.as_ref());
                    tail += 1;
                    if tail == HASHED_NODES { break; }
                }
            }
        }
    }
}
impl Drop for Expression {
    fn drop(&mut self) {
        let mut orphans = Vec::new();
        self.detach(&mut orphans);
        while let Some(node) = orphans.pop() {
            if let Some(mut owned) = Arc::into_inner(node) { owned.detach(&mut orphans); }
        }
    }
}
impl Expression {
    fn fields(&self) -> Fields<'_> {
        match self {
            Self::Color(color) => Fields::Color(color),
            Self::Objects { content, preview } => Fields::Objects(content, *preview),
            Self::Vector { owner, offset, items } => Fields::Vector(*owner, offset, items),
            Self::VectorPreview { owner } => Fields::VectorPreview(*owner),
            Self::VectorMotion { owner } => Fields::VectorMotion(*owner),
            Self::Source { id, frame, extent, outside, pigment_only, tone } => Fields::Source(*id, *frame, *extent, *outside, *pigment_only, *tone),
            Self::Opacity { opacity, .. } => Fields::Opacity(*opacity),
            Self::Combine { blend, flags, .. } => Fields::Combine(*blend, *flags),
            Self::Effect { chain, masks, radius, .. } => Fields::Effect(chain, masks.len(), *radius),
        }
    }
    fn links(&self) -> impl DoubleEndedIterator<Item = Option<&Node>> {
        let (first, second, masks): (Option<&Node>, Option<&Node>, &[Option<Node>]) = match self {
            Self::Opacity { input, .. } => (Some(input), None, &[]),
            Self::Combine { front, back, .. } => (Some(front), Some(back), &[]),
            Self::Effect { input, masks, .. } => (Some(input), None, masks),
            _ => (None, None, &[]),
        };
        first.into_iter().chain(second).map(Some).chain(masks.iter().map(Option::as_ref))
    }
    pub(super) fn children(&self) -> impl DoubleEndedIterator<Item = &Node> { self.links().flatten() }
    fn detach(&mut self, orphans: &mut Vec<Node>) {
        let detach = |node: &mut Node| std::mem::replace(node, DETACHED.clone());
        match self {
            Self::Opacity { input, .. } => orphans.push(detach(input)),
            Self::Combine { front, back, .. } => orphans.extend([detach(front), detach(back)]),
            Self::Effect { input, masks, .. } => {
                orphans.push(detach(input));
                orphans.extend(masks.iter_mut().filter_map(Option::take));
            }
            _ => {}
        }
    }
    pub(super) fn descendants(&self) -> impl Iterator<Item = &Expression> {
        let mut pending = vec![self];
        std::iter::from_fn(move || {
            let node = pending.pop()?;
            pending.extend(node.children().rev().map(AsRef::as_ref));
            Some(node)
        })
    }
    pub(super) fn post_order<T>(&self, mut fold: impl FnMut(&Expression, &[T]) -> T) -> T {
        let mut values = Vec::new();
        let mut pending = vec![(self, false)];
        while let Some((node, ready)) = pending.pop() {
            if ready {
                let at = values.len() - node.children().count();
                let value = fold(node, &values[at..]);
                values.truncate(at);
                values.push(value);
            } else {
                pending.push((node, true));
                pending.extend(node.children().rev().map(|child| (child.as_ref(), false)));
            }
        }
        values.pop().unwrap()
    }
    fn color(value: [f32; 4]) -> Node { Arc::new(Self::Color(value.map(f32::to_bits))) }
    fn content(node:&Node)->Node {
        node.post_order(|node, content: &[Option<Node>]| {
            let normal = |child: &Node, content: &Option<Node>| content.clone().unwrap_or_else(|| child.clone());
            match node {
                Self::Opacity {opacity,..}=>content[0].as_ref().map(|input|Arc::new(Self::Opacity {input:input.clone(),opacity:*opacity})),
                Self::Combine {front,back,blend,flags}=>(content[0].is_some() || content[1].is_some())
                    .then(||Arc::new(Self::Combine {front:normal(front,&content[0]),back:normal(back,&content[1]),blend:*blend,flags:*flags})),
                Self::Effect {input,chain,masks,..}=>{
                    let mut content=content.iter();
                    let input=normal(input,content.next().unwrap());
                    Some(Arc::new(Self::Effect {input,chain:chain.clone(),masks:masks.iter().map(|mask|mask.as_ref().map(|mask|normal(mask,content.next().unwrap()))).collect(),radius:None}))
                }
                _=>None,
            }
        }).unwrap_or_else(|| node.clone())
    }

    pub(super) fn is_clear(node: &Node) -> bool { matches!(node.as_ref(), Self::Color(c) if *c == [0; 4]) }
    fn combine(front: Node, back: Node, blend: layer_core::LayerBlend, flags: u32) -> Node {
        if flags == 0 {
            if Self::is_clear(&front) { return back; }
            if blend == layer_core::LayerBlend::Normal && Self::is_clear(&back) { return front; }
        }
        Arc::new(Self::Combine { front, back, blend: blend as u32, flags })
    }
    fn over(nodes: &[Node]) -> Node {
        if nodes.is_empty() { return Self::color([0.; 4]); }
        if nodes.len() == 1 { return nodes[0].clone(); }
        let split = nodes.len().next_power_of_two() / 2;
        Self::combine(Self::over(&nodes[split..]), Self::over(&nodes[..split]), layer_core::LayerBlend::Normal, 0)
    }
    fn opacity(input: Node, opacity: f32) -> Node {
        if let Self::Color(c) = input.as_ref() { return Self::color(c.map(|v| f32::from_bits(v) * opacity)); }
        if opacity == 1. { input } else { Arc::new(Self::Opacity { input, opacity: opacity.to_bits() }) }
    }
    pub(super) fn support(&self, scene: SceneView<'_>, extent: [u32; 2], level:u32) -> DocRect {
        self.post_order(|node, inputs: &[DocRect]| match node {
            Self::Color(color) => if color[3] == 0 { DocRect::default() } else { PixelRect::full(extent).into() },
            Self::Source { frame, extent, .. } => DocRect::from(PixelRect::full(*extent)).translated(frame.origin()),
            Self::Objects {content,..} => content.bounds_at(level),
            Self::Vector { owner, .. } => super::super::vectors::Vectors::bounds(scene, *owner),
            Self::VectorPreview { .. } | Self::VectorMotion { .. } => DocRect::from(PixelRect::full(extent)),
            Self::Opacity { .. } => inputs[0],
            Self::Combine { flags, .. } => {
                if flags & 32 != 0 { inputs[0] }
                else if flags & 16 != 0 { inputs[1] }
                else { inputs[0].union(inputs[1]) }
            },
            Self::Effect { chain, .. } => chain.iter().fold(inputs[0], |support, (handle, _)| {
                let effect = scene.effect(*handle).unwrap();
                if effect.program.kind == layer_core::EffectKind::Generator { PixelRect::full(extent).into() }
                else {
                    let support = crate::effects::input_support(effect, support, PixelRect::full(extent).into(), level);
                    crate::effects::pass_input_support(effect, effect.program.passes.len(), support, level).unwrap_or(support)
                }
            }),
        })
    }
    pub(super) fn cost(&self) -> (u32, u32) { self.cost_with(|_| false) }
    pub(super) fn cost_with(&self, mut empty_source: impl FnMut(SourceTarget) -> bool) -> (u32, u32) {
        let (work, scratch, _) = self.post_order(|node, inputs| node.cost_of_with(inputs, &mut empty_source));
        (work, scratch)
    }
    fn is_empty(&self, mut empty_source: impl FnMut(SourceTarget) -> bool) -> bool {
        self.post_order(|node, inputs| node.cost_of_with(inputs, &mut empty_source)).2
    }
    fn cost_of_with(&self, inputs: &[(u32, u32, bool)], empty_source: &mut impl FnMut(SourceTarget) -> bool) -> (u32, u32, bool) {
        match self {
            Self::Color(c) => (0, 0, *c == [0; 4]),
            Self::Objects {content,..} => (content.len() as u32*2, 3, false),
            Self::Vector { .. } | Self::VectorPreview { .. } | Self::VectorMotion { .. } => (2, 3, false),
            Self::Source { id, frame, .. } => {
                if empty_source(*id) { return (0, 0, true); }
                let work = u32::from(!frame.aligned());
                (work, work, false)
            }
            Self::Opacity { .. } => inputs[0],
            Self::Combine { blend, flags, .. } => {
                let [(a, x, front_clear), (b, y, back_clear)] = [inputs[0], inputs[1]];
                if *flags == 0 && front_clear { return (b, y, back_clear); }
                if *blend == 0 && *flags == 0 && back_clear { return (a, x, false); }
                (a + b + 1, x.max(y).max(x.min(y) + 1).max(3), false)
            }
            Self::Effect { .. } => {
                let (work, scratch, _) = inputs[0];
                let masks = &inputs[1..];
                let (mask_work, mask_scratch) = masks.iter().fold((0, 0), |(w, s), (work, scratch, _)| (w + work, s.max(*scratch)));
                (work + 1 + mask_work, scratch.max(mask_scratch + masks.len() as u32 + 3), false)
            }
        }
    }
    pub(super) fn reads(&self) -> (BTreeSet<SourceTarget>, BTreeSet<OccurrenceHandle>) {
        let mut reads: (BTreeSet<SourceTarget>, BTreeSet<OccurrenceHandle>) = Default::default();
        for node in self.descendants() {
            match node {
                Self::Source { id, .. } => { reads.0.insert(*id); }
                Self::Effect { chain, .. } => reads.1.extend(chain.iter().map(|(handle, ..)| *handle)),
                _ => {}
            }
        }
        reads
    }
    pub(super) fn placed_sources(&self) -> BTreeSet<(SourceTarget, SourceFrame, [u32; 2])> {
        self.descendants().filter_map(|node| match node {
            Self::Source { id, frame, extent, .. } => Some((*id, *frame, *extent)),
            _ => None,
        }).collect()
    }
    pub(super) fn moves_other_than(node: &Node, live: &[Moving]) -> bool {
        node.descendants().any(|node| matches!(node, Self::Vector { items, .. } if items.moving().is_some_and(|moving| !live.contains(moving))))
    }
    fn visit(node: &Node, all: &mut HashSet<Node>) {
        let mut pending = vec![node];
        while let Some(node) = pending.pop() {
            if all.insert(node.clone()) { pending.extend(node.children()); }
        }
    }
    fn intern(node:&Node,table:&mut HashSet<Node>)->Node {
        let mut interned:Vec<Node>=Vec::new();
        let mut pending=vec![(node,false)];
        while let Some((node,ready))=pending.pop() {
            if !ready {
                if let Some(existing)=table.get(node) {interned.push(existing.clone());}
                else {pending.push((node,true));pending.extend(node.children().rev().map(|child|(child,false)));}
                continue;
            }
            let at=interned.len()-node.children().count();
            let mut children=interned.split_off(at).into_iter();
            let rebuilt=match node.as_ref() {
                Self::Opacity {opacity,..}=>Arc::new(Self::Opacity {input:children.next().unwrap(),opacity:*opacity}),
                Self::Combine {blend,flags,..}=>Arc::new(Self::Combine {front:children.next().unwrap(),back:children.next().unwrap(),blend:*blend,flags:*flags}),
                Self::Effect {chain,masks,radius,..}=>Arc::new(Self::Effect {input:children.next().unwrap(),chain:chain.clone(),
                    masks:masks.iter().map(|mask|mask.as_ref().map(|_|children.next().unwrap())).collect(),radius:*radius}),
                _=>node.clone(),
            };
            table.insert(rebuilt.clone());
            interned.push(rebuilt);
        }
        interned.pop().unwrap()
    }
}

struct Authored {
    compositions: layer_core::authored::Store<layer_core::authored::Composition>,
    stacks: layer_core::authored::Store<layer_core::authored::Stack>,
    occurrences: layer_core::authored::Store<layer_core::authored::Occurrence>,
    objects: layer_core::authored::Store<layer_core::authored::ImageObject>,
    vectors: layer_core::authored::Store<layer_core::authored::vector::VectorObject>,
    effects: layer_core::authored::Store<layer_core::authored::EffectApplication>,
}
impl PartialEq for Authored {
    fn eq(&self, other: &Self) -> bool {
        self.compositions.same_root(&other.compositions) && self.stacks.same_root(&other.stacks) && self.occurrences.same_root(&other.occurrences)
            && self.objects.same_root(&other.objects) && self.vectors.same_root(&other.vectors) && self.effects.same_root(&other.effects)
    }
}
#[derive(PartialEq)]
struct Inputs {
    scene: (u64, u64, [u64; 2]),
    authored: Authored,
    scope: Option<layer_core::authored::SceneScope>,
    inspect_mask: Option<OccurrenceHandle>,
    blend_space: layer_core::BlendSpace,
    plan: display_mips::Plan,
    active: Option<OccurrenceHandle>,
    sources: Vec<(SourceTarget, SourceFrame, [u32; 2], u32)>,
    object_moving: Option<OccurrenceHandle>,
    motion_split: Option<super::super::MotionSplit>,
    moving: Option<(OccurrenceHandle, Moving)>,
    prepared: Option<(super::super::MotionSplit, (OccurrenceHandle, Moving), DocRect)>,
}
impl Inputs {
    fn new(packet: FramePacket<'_>, sources: &Sources, plan: display_mips::Plan, active: Option<OccurrenceHandle>) -> Self {
        let scene = packet.scene;let artwork = scene.artwork();
        let outside = |id: SourceTarget| match id {
            SourceTarget::Coverage(handle) => artwork.coverage.get(handle).map_or(0, |coverage| coverage.default_coverage.to_bits()),
            _ => 0,
        };
        let mut framed: Vec<_> = sources.entries.keys().map(|id| (*id, source_frame(Some(sources), scene, *id), scene.target_extent(*id), outside(*id))).collect();
        framed.sort_unstable_by_key(|(id, ..)| *id);
        Self {
            scene: (scene.owner(), scene.revision(), scene.offset().map(f64::to_bits)),
            authored: Authored { compositions: artwork.compositions.clone(), stacks: artwork.stacks.clone(), occurrences: artwork.occurrences.clone(),
                objects: artwork.objects.clone(), vectors: artwork.vectors.clone(), effects: artwork.effects.clone() },
            scope: scene.scope().cloned(),
            inspect_mask: packet.inspect_mask, blend_space: packet.blend_space, plan, active, sources: framed, object_moving: sources.object_moving,
            motion_split: sources.motion_split.clone(), moving: sources.moving.clone(), prepared: sources.prepared.clone(),
        }
    }
}

pub(super) struct Parts {pub(super) nodes:[Node;3],pub(super) scopes:crate::scene::vectors::ActiveSplit}

#[derive(Default)]
pub(super) struct Graph {
    pub root: Option<Node>,
    pub content: Option<Node>,
    pub parts: Option<Parts>,
    empty_halves: [bool; 2],
    pub pivot_candidates: Option<Vec<(OccurrenceHandle, SourceTarget)>>,
    pub motion: Option<[Node; 2]>,
    pub prepared: Option<[Node; 2]>,
    cached: HashSet<Node>,
    interned: HashSet<Node>,
    effects: HashMap<OccurrenceHandle, (metadata::Metadata, u64)>,
    revision: u64,
    blend_space: layer_core::BlendSpace,
    objects:object_spatial::SpatialIndex,
    active: Option<OccurrenceHandle>,
    inputs: Option<Inputs>,
}
impl Graph {
    pub fn objects(&self)->&object_spatial::SpatialIndex {&self.objects}
    pub fn blend_space(&self)->layer_core::BlendSpace {self.blend_space}
    pub fn without_pixels(&self) -> Self {
        Self { root: self.root.clone(), content:self.content.clone(), parts: self.parts.as_ref().map(|parts|Parts {nodes:parts.nodes.clone(),scopes:parts.scopes.clone()}), empty_halves: self.empty_halves, pivot_candidates: None, motion: None, prepared: None, cached: HashSet::new(), interned: self.interned.clone(), effects: self.effects.clone(),
            revision: self.revision, blend_space: self.blend_space, objects:self.objects.clone(), active: self.active, inputs: None }
    }
    pub fn prepare(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, sources: &Sources, plan: display_mips::Plan, _held: bool) -> Result<(), GpuRasterError> {
        self.rebuild(r, packet, sources, plan)?;
        self.empty_halves = self.parts.as_ref().map_or([false; 2], |parts| [&parts.nodes[0], &parts.nodes[2]]
            .map(|node| node.is_empty(|id| sources.is_known_empty_paint(r, id, None))));
        Ok(())
    }
    pub(super) fn halves(&self) -> [Option<&Node>; 2] {
        self.parts.as_ref().map_or([None; 2], |parts| [(0, &parts.nodes[0]), (1, &parts.nodes[2])].map(|(half, node)| (!self.empty_halves[half]).then_some(node)))
    }
    fn rebuild(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, sources: &Sources, plan: display_mips::Plan) -> Result<(), GpuRasterError> {
        let multi_preview = r.transform_preview.as_ref().is_some_and(|preview| {
            let mut owners = preview.targets.iter().filter_map(|entry| packet.scene.source_owner(entry.target));
            owners.next().is_some_and(|first| owners.any(|owner| owner != first))
        });
        let mut stroked = packet.dab_batches.iter().map(|batch| packet.scene.source_owner(batch.target));
        let active = if multi_preview {
            None
        } else {
            match stroked.next() {
                Some(Some(owner)) if stroked.all(|other| other == Some(owner)) => Some(owner),
                _ => r.pivot.or(self.active),
            }
        };
        let inputs = Inputs::new(packet, sources, plan, active);
        if self.inputs.as_ref() == Some(&inputs) { return Ok(()); }
        #[cfg(test)] crate::test_support::PassCounts {graph_prepares:1,..Default::default()}.record();
        self.inputs = None;
        self.objects.prepare(packet.scene);
        self.blend_space=packet.blend_space;
        self.effects.retain(|id, _| packet.scene.effect(*id).is_some());
        for &handle in packet.scene.order().iter().filter(|handle| packet.scene.effect(**handle).is_some()) {
            let metadata = metadata::Metadata::new(packet.scene, handle);
            if self.effects.get(&handle).is_none_or(|(old, _)| *old != metadata) {
                self.revision += 1;
                self.effects.insert(handle, (metadata, self.revision));
            }
        }
        self.motion.take();
        let mut halves = |split: &super::super::MotionSplit, moving: &(OccurrenceHandle, Moving)| -> Result<[Node; 3], GpuRasterError> {
            let (owner, items) = moving;
            let has_above = packet.scene.visible(*owner)
                && packet.scene.vector_layer(*owner).is_some_and(|object| super::super::vectors::has_above(object, &items.0));
            let mut wrap = |node: Node| {
                let node = if Expression::is_clear(&node) { node } else { Arc::new(Expression::Combine { front: node, back: Expression::color([0.; 4]), blend: 0, flags: 0 }) };
                Expression::intern(&node, &mut self.interned)
            };
            let upper = compose_with(FramePacket { scene: packet.scene.with_scope(&split.0), ..packet }, Some(sources), Some(&self.effects), plan.level as u32, r.device.working_space(), None, None, false)?;
            let root_above = wrap(upper.clone());
            let above = if has_above {
                let owner_above = Arc::new(Expression::Vector { owner: *owner, offset: packet.scene.occurrence_offset64(*owner).map(f64::to_bits), items: VectorItems::Above(items.clone()) });
                wrap(Expression::combine(upper, owner_above, layer_core::LayerBlend::Normal, 0))
            } else {
                root_above.clone()
            };
            let below = wrap(compose_with(FramePacket { scene: packet.scene.with_scope(&split.1), ..packet }, Some(sources), Some(&self.effects), plan.level as u32, r.device.working_space(), None, Some(moving), false)?);
            Ok([above, below, root_above])
        };
        let motion = sources.motion_split.as_ref().zip(sources.moving.as_ref()).map(|(split, moving)| halves(split, moving)).transpose()?;
        self.motion = motion.as_ref().map(|[above, below, _]| [above.clone(), below.clone()]);
        self.prepared = sources.prepared.as_ref().filter(|_| self.motion.is_none()).map(|(split, moving, _)| halves(split, moving).map(|[above, below, _]| [above, below])).transpose()?;
        self.active = active;
        let (root, parts) = match motion {
            Some([_, below, root_above]) => (Expression::combine(root_above, below, layer_core::LayerBlend::Normal, 0), None),
            None => split_root(packet, Some(sources), Some(&self.effects), plan.level as u32, r.device.working_space(), Some(&mut self.objects), sources.moving.as_ref(), self.active)?,
        };
        let root = Expression::intern(&root, &mut self.interned);
        let parts = parts.map(|parts| Parts { nodes: parts.nodes.map(|node| Expression::intern(&node, &mut self.interned)), ..parts });
        let content = if self.root.as_ref() == Some(&root) { self.content.clone() } else {
            let whole = if parts.is_some() { compose(packet, Some(sources), Some(&self.effects), plan.level as u32, r.device.working_space(), Some(&mut self.objects), sources.moving.as_ref())? } else { root.clone() };
            Some(Expression::intern(&Expression::content(&whole), &mut self.interned))
        };
        let mut all = HashSet::new();
        Expression::visit(&root, &mut all);
        for node in self.motion.iter().flatten().chain(self.prepared.iter().flatten()) { Expression::visit(node, &mut all); }
        let unmoved: Vec<Node> = all.iter().filter_map(|node| match node.as_ref() {
            Expression::Vector { owner, offset, items: VectorItems::Without(_) | VectorItems::Below(_) } => Some(Expression::intern(&Arc::new(Expression::Vector { owner: *owner, offset: *offset, items: VectorItems::All }), &mut self.interned)),
            _ => None,
        }).collect();
        all.extend(unmoved);
        self.interned = all.clone();
        if let Some(node) = &content { Expression::visit(node, &mut self.interned); }
        let halves: HashSet<&Node> = parts.iter().flat_map(|parts| [&parts.nodes[0], &parts.nodes[2]]).chain(self.motion.iter().flatten()).chain(self.prepared.iter().flatten()).collect();
        self.cached = all.into_iter().filter(|n| !Arc::ptr_eq(n, &root)
            && (matches!(n.as_ref(), Expression::Objects {..} | Expression::Vector { .. } | Expression::Effect { .. }) || halves.contains(n))
            && !matches!(n.as_ref(), Expression::Combine { front, .. } if matches!(front.as_ref(), Expression::VectorPreview { .. } | Expression::VectorMotion { .. }))).collect();
        self.content = content;
        self.root = Some(root);
        self.parts = parts.filter(|_| !super::refinement::objects_or_vectors(packet.scene));
        self.pivot_candidates = self.parts.as_ref().and_then(|parts| {
            let (reduced, effects) = self.root.as_ref()?.reads();
            if !effects.is_empty() || !super::bounded(packet.scene) || super::effect_radius(packet.scene, plan.level) != Some(0) {
                return None;
            }
            let inside: BTreeSet<SourceTarget> = [&parts.nodes[0], &parts.nodes[2]].into_iter()
                .filter(|node| self.cached.contains(*node) && !Expression::is_clear(node))
                .flat_map(|node| node.reads().0).collect();
            Some(packet.scene.order().iter().copied().flat_map(|handle| {
                let paint = packet.scene.source_target(handle).filter(|id| reduced.contains(id) && !inside.contains(id));
                let mask = packet.scene.mask(handle).map(|(mask, _)| SourceTarget::Coverage(mask.source))
                    .filter(|id| reduced.contains(id) && !inside.contains(id));
                paint.into_iter().chain(mask).map(move |id| (handle, id))
            }).collect())
        });
        self.inputs = Some(inputs);
        Ok(())
    }
    pub fn caches(&self, node: &Node) -> bool { self.cached.contains(node) }
    pub(super) fn fused_transform(&self, r: &WgpuRasterizer, root: &Node) -> bool {
        let mut node = root;
        loop {
            if !Arc::ptr_eq(node, root) && self.caches(node) { return false; }
            node = match node.as_ref() {
                Expression::Source { id, .. } => return r.transforms.as_ref().is_some_and(|t| t.display_source(*id)),
                Expression::Opacity { input, .. } => input,
                Expression::Combine { front, back, blend: 0, flags: 0 } if matches!(back.as_ref(), Expression::Color(_)) && !self.caches(back) => front,
                _ => return false,
            };
        }
    }
    pub fn active(&self) -> Option<OccurrenceHandle> { self.parts.as_ref().and(self.active) }
    pub fn storage_bytes(&self) -> u64 { self.objects.storage_bytes() }

}


#[expect(clippy::too_many_arguments, reason = "The split root composes each part with the full root's inputs")]
pub(super) fn split_root(
    packet: FramePacket<'_>, sources: Option<&Sources>, effects: Option<&HashMap<OccurrenceHandle, (metadata::Metadata, u64)>>,
    level: u32, space: layer_core::color::RgbSpace, mut objects: Option<&mut object_spatial::SpatialIndex>, moving: Option<&(OccurrenceHandle, Moving)>,
    active: Option<OccurrenceHandle>,
) -> Result<(Node, Option<Parts>), GpuRasterError> {
    let Some(split_scopes) = active.filter(|_| packet.inspect_mask.is_none()).and_then(|owner| crate::scene::active_split(packet.scene, owner)) else {
        return compose(packet, sources, effects, level, space, objects, moving).map(|root| (root, None));
    };
    let mut part = |scope| compose(FramePacket { scene: packet.scene.with_scope(scope), ..packet }, sources, effects, level, space, objects.as_deref_mut(), moving);
    let nodes = [part(&split_scopes[0])?, part(&split_scopes[1])?, part(&split_scopes[2])?];
    let root = Expression::combine(nodes[0].clone(), Expression::combine(nodes[1].clone(), nodes[2].clone(), layer_core::LayerBlend::Normal, 0), layer_core::LayerBlend::Normal, 0);
    let pivot = !Expression::is_clear(&nodes[1]);
    Ok((root, pivot.then_some(Parts { nodes, scopes: split_scopes })))
}

pub(super) fn compose(
    packet: FramePacket<'_>, sources: Option<&Sources>, effects: Option<&HashMap<OccurrenceHandle, (metadata::Metadata, u64)>>,
    level: u32, space: layer_core::color::RgbSpace, objects:Option<&mut object_spatial::SpatialIndex>, moving: Option<&(OccurrenceHandle, Moving)>,
) -> Result<Node, GpuRasterError> {
    compose_with(packet, sources, effects, level, space, objects, moving, true)
}

#[expect(clippy::too_many_arguments, reason = "Graph composition binds scene packet, sources, effects, level, color space, objects and motion placement")]
fn compose_with(
    packet: FramePacket<'_>, sources: Option<&Sources>, effects: Option<&HashMap<OccurrenceHandle, (metadata::Metadata, u64)>>,
    level: u32, space: layer_core::color::RgbSpace, objects:Option<&mut object_spatial::SpatialIndex>, moving: Option<&(OccurrenceHandle, Moving)>,
    inline_above: bool,
) -> Result<Node, GpuRasterError> {
    let presented = layer_core::paper::separate_paper(packet.scene).map(|(paper, _)| paper);
    let mut builder = Builder { packet, sources, effects, level, space, objects, presented, moving, inline_above };
    let output = stack::compose(&mut builder, packet.scene, None, packet.scene.effect_input())?;
    let mut root = Expression::over(&output);
    if let Some(handle) = packet.inspect_mask
        && packet.scene.mask(handle).is_some_and(|(mask, _)| mask.enabled) {
        root = Expression::combine(builder.source(handle, true), root, layer_core::LayerBlend::Normal, 64);
    }
    Ok(root)
}

struct Builder<'a> {
    packet: FramePacket<'a>,
    sources: Option<&'a Sources>,
    effects: Option<&'a HashMap<OccurrenceHandle, (metadata::Metadata, u64)>>,
    level: u32,
    space: layer_core::color::RgbSpace,
    objects:Option<&'a mut object_spatial::SpatialIndex>,
    presented: Option<OccurrenceHandle>,
    moving: Option<&'a (OccurrenceHandle, Moving)>,
    inline_above: bool,
}
impl Builder<'_> {
    fn source(&self, handle: OccurrenceHandle, mask: bool) -> Node {
        let scene = self.packet.scene;
        let id = if mask { SourceTarget::Coverage(scene.mask(handle).unwrap().0.source) } else { scene.source_target(handle).unwrap() };
        if self.sources.is_some_and(|sources| !sources.entries.contains_key(&id)) { return Expression::color([0.; 4]); }
        let outside = scene.mask(handle).filter(|_| mask).map_or(0., |(use_, source)| if use_.inverted { 1. - source.default_coverage } else { source.default_coverage });
        Arc::new(Expression::Source { id, frame: source_frame(self.sources, scene, id), extent: scene.target_extent(id), outside: outside.to_bits(), pigment_only: false, tone: crate::color_tone(scene, id) })
    }

}
impl stack::Compositor for Builder<'_> {
    type Image = Vec<Node>;
    fn clear(&mut self) -> Result<Self::Image, GpuRasterError> { Ok(Vec::new()) }
    fn discard(&mut self, _: Self::Image) {}
    fn duplicate(&mut self, image: &Self::Image) -> Result<Self::Image, GpuRasterError> { Ok(image.clone()) }
    fn fade(&mut self, front: Self::Image, back: Self::Image, index: OccurrenceHandle) -> Result<Self::Image, GpuRasterError> {
        let layer = self.packet.scene.occurrence(index).unwrap();
        let back = Expression::over(&back);
        let front = Expression::over(&front);
        let (front, back) = if layer.mask.as_ref().is_some_and(|m| m.enabled) {
            let change = Expression::combine(front, Expression::opacity(back.clone(), -1.), layer_core::LayerBlend::Normal, 128);
            let masked = Expression::combine(change, self.source(index, true), layer_core::LayerBlend::Normal, 32);
            (Expression::opacity(masked, layer.opacity), back)
        } else { (Expression::opacity(front, layer.opacity), Expression::opacity(back, 1. - layer.opacity)) };
        Ok(vec![Expression::combine(front, back, layer_core::LayerBlend::Normal, 128)])
    }
    fn layer(&mut self, index: OccurrenceHandle) -> Result<Self::Image, GpuRasterError> {
        let layer = self.packet.scene.occurrence(index).unwrap();
        let output = if layer.kind() == LayerKind::Group {
            stack::compose(self, self.packet.scene, Some(index), None)?
        } else if let Some(color) = self.packet.scene.effect(index).filter(|_| bounded(self.packet.scene)).and_then(|effect| effect.constant_color()) {
            let [r, g, b, a] = color.linear_in(self.space).map_err(GpuRasterError::Color)?;
            if a == 0. { Vec::new() }
            else { vec![Expression::color(self.packet.blend_space.composite(self.space, [r * a, g * a, b * a, a]))] }
        } else if layer.kind() == LayerKind::Effect {
            self.effect(&[index], Vec::new())?
        } else if self.packet.scene.object_layer(index).is_some() {
            let content=if let Some(cache)=&mut self.objects {cache.content(self.packet.scene,index)}
                else {object_spatial::SpatialIndex::default().content(self.packet.scene,index)}.unwrap();
            vec![Arc::new(Expression::Objects {content,preview:self.sources.is_some_and(|sources|sources.object_moving==Some(index))})]
        } else if let Some(object) = self.packet.scene.vector_layer(index) {
            let offset = self.packet.scene.occurrence_offset64(index).map(f64::to_bits);
            let moving = self.moving.filter(|(owner, _)| *owner == index).map(|(_, items)| items);
            let has_above = self.inline_above && moving.is_some_and(|items| super::super::vectors::has_above(object, &items.0));
            let base = Arc::new(Expression::Vector {
                owner: index,
                offset,
                items: match moving {
                    None => VectorItems::All,
                    Some(items) if has_above => VectorItems::Below(items.clone()),
                    Some(items) => VectorItems::Without(items.clone()),
                },
            });
            let mut stacked = Expression::combine(Arc::new(Expression::VectorMotion { owner: index }), base, layer_core::LayerBlend::Normal, 0);
            if has_above && let Some(items) = moving {
                let above = Arc::new(Expression::Vector { owner: index, offset, items: VectorItems::Above(items.clone()) });
                stacked = Expression::combine(above, stacked, layer_core::LayerBlend::Normal, 0);
            }
            vec![Expression::combine(Arc::new(Expression::VectorPreview { owner: index }), stacked, layer_core::LayerBlend::Normal, 0)]
        } else { vec![self.source(index, false)] };
        if layer.mask.as_ref().is_some_and(|m| m.enabled) {
            Ok(vec![Expression::combine(Expression::over(&output), self.source(index, true), layer_core::LayerBlend::Normal, 32)])
        } else { Ok(output) }
    }
    fn blend(&mut self, front: Self::Image, mut back: Self::Image, index: OccurrenceHandle, clipped: bool) -> Result<Self::Image, GpuRasterError> {
        let layer = self.packet.scene.occurrence(index).unwrap();
        let front = if layer.opacity == 1. { front } else { vec![Expression::opacity(Expression::over(&front), layer.opacity)] };
        if layer.blend == layer_core::LayerBlend::Normal && !clipped {
            back.extend(front);
            Ok(back)
        } else {
            Ok(vec![Expression::combine(Expression::over(&front), Expression::over(&back), layer.blend, if clipped { 16 } else { 0 })])
        }
    }
    fn effect(&mut self, indices: &[OccurrenceHandle], input: Self::Image) -> Result<Self::Image, GpuRasterError> {
        let radius = indices.iter().try_fold(0u32, |radius, i| radius.checked_add(
            crate::effects::damage_radius(self.packet.scene.effect(*i).unwrap(), self.level)?));
        let chain = indices.iter().map(|i| (*i, self.effects.map_or(0, |effects| effects[i].1))).collect();
        let masks = indices.iter().map(|i| {
            let layer = self.packet.scene.occurrence(*i).unwrap();
            (self.packet.scene.effect(*i).unwrap().program.kind == layer_core::EffectKind::Adjustment
                && layer.mask.as_ref().is_some_and(|m| m.enabled)).then(|| self.source(*i, true))
        }).collect();
        Ok(vec![Arc::new(Expression::Effect { input: Expression::over(&input), chain, masks, radius })])
    }
    fn has_content(&self, index: OccurrenceHandle) -> bool {
        let layer = self.packet.scene.occurrence(index).unwrap();
        matches!(layer.kind(), LayerKind::Group | LayerKind::Paint | LayerKind::Effect) || self.packet.scene.object_layer(index).is_some() || self.packet.scene.vector_layer(index).is_some()
    }
    fn presented_backdrop(&self) -> Option<OccurrenceHandle> { self.presented }
}

impl Cache {
    pub(super) fn evaluated_from(&self,target:&Target,bounds:PixelRect,frame:&SignatureFrame)->Option<BTreeSet<[u32;2]>> {
        let bounds=bounds.intersect(target.plan.bounds);
        if self.pixels.root().is_some_and(|window|window.view==target.view) {return Some(self.shown_from(bounds,frame));}
        self.pages.lock().unwrap().evaluated_from(&target.view,bounds,frame,self.required_input_level())
    }
}
impl Evaluator<'_> {
    pub(super) fn evaluate_root(&mut self, node: &Node, target: Root) -> Result<Value, GpuRasterError> {
        if target==Root::Store || self.accepted.declaring() {return self.evaluate_page(node,self.class)?.map_err(crate::frame_demand::Waiting::error);}
        let region=self.region.in_frame(self.cache.plan.extent);
        let key=self.cache.page_key(node.clone(),region);
        let mut write=if self.cache.gesture.is_some() {pages::Write::keyless(key,region)}
            else {self.cache.pages.lock().unwrap().prepare_write(key,region,pages::Accuracy::Display,self.cache.required_input_level())?};
        let window=self.cache.pixels.root().ok_or(GpuRasterError::NotReady)?;
        let output=Target {view:window.view.clone(),slot:Some(Slot::Root),plan:window.plan};
        let fused=(window.texture.format()==wgpu::TextureFormat::Rgba32Float || matches!(node.as_ref(),Expression::Combine {..})).then(||output.clone());
        let outer=std::mem::replace(&mut self.approximate,false);
        let value=self.evaluate_uncached(node,fused)?;
        if super::refinement::exact_at_view_level(self.packet.scene,self.cache.plan.level) && !self.approximate && !self.approximates(node) {write.accuracy=pages::Accuracy::Exact;}
        self.approximate|=outer;
        let value=self.materialize(value,Some(output))?;
        self.unit.window.push(write);
        Ok(value)
    }
    fn evaluate_page(&mut self,node:&Node,class:Class)->Result<Result<Value,crate::residency::Blocked>,GpuRasterError> {
        match self.begin_page(node,class)? {
            PageStart::Ready(value)=>Ok(Ok(value)),
            PageStart::Blocked(blocked)=>Ok(Err(blocked)),
            PageStart::Uncached=>self.evaluate_uncached(node,None).map(Ok),
            PageStart::Evaluate(page,direct)=>{let value=self.evaluate_uncached(node,direct)?;self.end_page(*page,value).map(Ok)},
        }
    }
    fn begin_page(&mut self,node:&Node,class:Class)->Result<PageStart,GpuRasterError> {
        if self.accepted.declaring() {return Ok(PageStart::Uncached);}
        let region=self.region.in_frame(self.cache.plan.extent);
        let required_input_level=self.cache.required_input_level();
        let mut key=self.cache.page_key(node.clone(),region);
        let exact_at_view=super::refinement::exact_at_view_level(self.packet.scene,self.cache.plan.level);
        let presented=super::refinement::presented_accuracy(self.r,self.packet.scene,self.cache.plan.level,self.preview,self.cache.approximates(self.r,self.packet));
        let mark_visible=key.level==self.cache.plan.level && !key.plan().bounds.intersect(self.cache.plan.bounds).is_empty() && self.cache.shows(&key.expression);
        if let Some((image,exact))=self.cache.pages.lock().unwrap().get_with_accuracy(&key,region,required_input_level,presented,self.class,mark_visible) {
            self.approximate|=!exact;
            self.unit.reads.push(image.clone());
            return Ok(PageStart::Ready(Target {view:image.view.clone(),slot:Some(Slot::Root),plan:image.plan}.value()));
        }
        let reduction=self.cache.pages.lock().unwrap().reduction(&key,required_input_level,self.class)
            .map(|(inputs,accuracy)|(inputs,if exact_at_view {pages::Accuracy::Display}else {accuracy}))
            .filter(|(_,accuracy)|*accuracy==pages::Accuracy::Exact || presented==pages::Accuracy::Display);
        if matches!(&reduction,Some((_,pages::Accuracy::Exact))) {key.format=wgpu::TextureFormat::Rgba32Float;}
        if reduction.is_none() && self.cache.contact_borrows_display(node) {return Ok(PageStart::Uncached);}
        let image=match self.cache.claim_page(self.scene,self.r,key.clone(),class)? {Ok(image)=>image,Err(blocked)=>return Ok(PageStart::Blocked(blocked))};
        self.unit.reads.push(image.clone());
        if let Some((inputs,accuracy))=reduction {
            let write=self.cache.pages.lock().unwrap().prepare_write(key.clone(),image.plan.bounds,accuracy,required_input_level)?;
            for (_,input) in inputs {
                let covered=input.plan.bounds.intersect(image.plan.bounds);
                let [x,y,width,height]=display_mips::texel_rect(covered.window_local(image.plan.bounds),image.plan.level);
                let sources=[input.view.clone(),self.r.empty_view.clone(),self.r.empty_view.clone(),self.r.empty_view.clone()];
                let mut values=[0;24];
                values[..8].copy_from_slice(&[x,y,width,height,input.plan.bounds.width(),input.plan.bounds.height(),2,((input.plan.level as u32)<<8)|8]);
                values[14]=((x*2) as f32).to_bits();values[15]=((y*2) as f32).to_bits();
                self.scene.jobs.push(Job::Reduce {output:image.view.clone(),sources,values,size:[width,height],kernel:Reduction::Pages,format:image.texture.format()});
                self.unit.reads.push(input);
            }
            self.approximate|=accuracy==pages::Accuracy::Display;
            self.unit.pages.push(write);
            return Ok(PageStart::Ready(Target {view:image.view.clone(),slot:Some(Slot::Root),plan:image.plan}.value()));
        }
        let write=self.cache.pages.lock().unwrap().prepare_write(key.clone(),region,pages::Accuracy::Display,required_input_level)?;
        let output=Target {view:image.view.clone(),slot:Some(Slot::Root),plan:image.plan};
        let direct=(image.texture.format()==wgpu::TextureFormat::Rgba32Float || matches!(node.as_ref(),Expression::Vector {..} | Expression::Combine {..})).then(||output.clone());
        let outer=std::mem::replace(&mut self.approximate,false);
        Ok(PageStart::Evaluate(Box::new(PageWrite {node:node.clone(),write,output,exact_at_view,outer}),direct))
    }
    fn end_page(&mut self,page:PageWrite,value:Value)->Result<Value,GpuRasterError> {
        let PageWrite {node,mut write,output,exact_at_view,outer}=page;
        if exact_at_view && !self.approximate && !self.approximates(&node) {write.accuracy=pages::Accuracy::Exact;}
        self.approximate|=outer;
        let value=self.materialize(value,Some(output))?;
        self.unit.pages.push(write);
        Ok(value)
    }

    fn approximates(&self,node:&Node)->bool {super::cell_plan::Footprint::approximate(node,self.packet.scene,self.cache.plan.level,self.cache.detail(self.r,self.packet))}
    fn repaints(&mut self,node:&Node,owner:OccurrenceHandle,output:&Target)->bool {
        let region=self.region.in_frame(self.cache.plan.extent);
        let key=self.cache.page_key(node.clone(),region);
        let store=self.cache.pages.lock().unwrap();
        let Some((previous,exact))=store.superseded(&key,&output.view,region,self.cache.required_input_level()) else {return false;};
        let continues=previous.scene().vector_layer(owner).is_some_and(|previous|self.scene.vectors.changes_from(self.packet.scene,owner,previous));
        self.approximate|=continues && !exact;
        continues
    }
    pub(super) fn evaluate_uncached(&mut self,node:&Node,output:Option<Target>)->Result<Value,GpuRasterError> {
        let contact=self.cache.contact_target();
        let (mut scratch,mut clear)=(HashMap::new(),HashSet::new());
        node.post_order(|node,inputs|{
            let cost=node.cost_of_with(inputs,&mut |id|self.scene.scale_sources.is_known_empty_paint(self.r,id,contact));
            scratch.insert(std::ptr::from_ref(node),cost.1);
            if cost.2 {clear.insert(std::ptr::from_ref(node));}
            cost
        });
        let mut steps=vec![Step::Uncached(node.clone(),output)];
        let mut values=Vec::new();
        while let Some(step)=steps.pop() {
            if let Err(error)=self.step(step,&mut steps,&mut values,&scratch,&clear) {self.unwind(error,&mut steps,&mut values)?;}
        }
        Ok(values.pop().unwrap())
    }
    fn step(&mut self,step:Step,steps:&mut Vec<Step>,values:&mut Vec<Value>,scratch:&HashMap<*const Expression,u32>,clear:&HashSet<*const Expression>)->Result<(),GpuRasterError> {
        match step {
            Step::Into(node)=>{
                if clear.contains(&Arc::as_ptr(&node)) {
                    values.push(Value::Color([0.;4]));
                    return Ok(());
                }
                let region=self.region.in_frame(self.cache.plan.extent);
                if self.cache.graph.caches(&node) && !self.cache.contact_reads(&node)
                    && DocRect::from(region)==self.region && self.cache.page_key(node.clone(),region).plan().bounds==region {
                    match self.begin_page(&node,self.class.max(Class::Prefetch))? {
                        PageStart::Ready(value)=>{values.push(value);return Ok(());},
                        PageStart::Evaluate(page,direct)=>{steps.extend([Step::Page(page),Step::Uncached(node,direct)]);return Ok(());},
                        PageStart::Blocked(_)|PageStart::Uncached=>{},
                    }
                }
                steps.push(Step::Uncached(node,None));
            }
            Step::Uncached(node,output)=>{
                steps.push(Step::Finish {outer:std::mem::replace(&mut self.approximate,false),values:values.len()});
                match node.as_ref() {
                    Expression::Color(c)=>values.push(Value::Color(c.map(f32::from_bits))),
                    Expression::Objects {content,preview}=>values.push(self.objects(content,*preview,output)?),
                    Expression::Vector {owner,items,..}=>{let append=matches!(items,VectorItems::All) && output.as_ref().is_some_and(|output|self.repaints(&node,*owner,output));values.push(self.vector(*owner,items,output,append)?)},
                    Expression::VectorPreview {owner}=>values.push(self.vector_preview(*owner,output)?),
                    Expression::VectorMotion {owner}=>values.push(self.vector_motion(*owner,output)?),
                    Expression::Source {id,frame,extent,outside,..}=>values.push(self.source(*id,*frame,*extent,f32::from_bits(*outside))?),
                    Expression::Opacity {input,opacity}=>steps.extend([Step::Opacity(f32::from_bits(*opacity)),Step::Into(input.clone())]),
                    Expression::Combine {front,back,blend,flags}=>{
                        let back_first=scratch[&Arc::as_ptr(front)]<scratch[&Arc::as_ptr(back)];
                        let (first,second)=if back_first {(back,front)}else {(front,back)};
                        steps.extend([Step::Operand {second:second.clone(),back_first,blend:*blend,flags:*flags,output},Step::Into(first.clone())]);
                    }
                    Expression::Effect {input,chain,masks,..}=>match self.begin_effect(input,chain,masks,output)? {
                        Ok(value)=>values.push(value),
                        Err(pending)=>steps.extend([Step::Effect(pending),Step::Into(input.clone())]),
                    },
                }
            }
            Step::Finish {outer,..}=>self.approximate|=outer,
            Step::Page(page)=>{let value=values.pop().unwrap();values.push(self.end_page(*page,value)?);},
            Step::Opacity(opacity)=>{let value=values.pop().unwrap();values.push(value.with_opacity(opacity));},
            Step::Operand {second,back_first,blend,flags,output}=>steps.extend([Step::Combine {back_first,blend,flags,output},Step::Into(second)]),
            Step::Combine {back_first,blend,flags,output}=>{
                let second=values.pop().unwrap();let first=values.pop().unwrap();
                let (front,back)=if back_first {(second,first)}else {(first,second)};
                values.push(match (front,back) {
                    (Value::Color(c),back) if flags==0 && c==[0.;4]=>if output.is_some() {self.materialize(back,output)?}else {back},
                    (front,Value::Color(c)) if blend==0 && flags==0 && c==[0.;4]=>if output.is_some() {self.materialize(front,output)?}else {front},
                    (front,back)=>self.draw(front,back,layer_core::LayerBlend::ALL[blend as usize],flags,0,output)?,
                });
            }
            Step::Effect(mut pending)=>{
                self.effect_operand(&mut pending,values.pop().unwrap())?;
                match Self::next_mask(&mut pending) {
                    Some(mask)=>steps.extend([Step::Effect(pending),Step::Into(mask)]),
                    None=>values.push(self.finish_effect(*pending)?),
                }
            }
        }
        Ok(())
    }
    fn unwind(&mut self,error:GpuRasterError,steps:&mut Vec<Step>,values:&mut Vec<Value>)->Result<(),GpuRasterError> {
        while let Some(step)=steps.pop() {
            match step {
                Step::Effect(pending) if pending.awaits_input()=>self.region=pending.region(),
                Step::Finish {outer,values:depth}=>{
                    values.truncate(depth);
                    self.approximate|=outer;
                    if matches!(error,GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished) {
                        self.unit.waiting=true;
                        values.push(Value::Color([0.;4]));
                        return Ok(());
                    }
                }
                _=>{}
            }
        }
        Err(error)
    }
}

enum PageStart {Ready(Value),Blocked(crate::residency::Blocked),Uncached,Evaluate(Box<PageWrite>,Option<Target>)}
struct PageWrite {node:Node,write:pages::Write,output:Target,exact_at_view:bool,outer:bool}
enum Step {
    Into(Node),
    Uncached(Node,Option<Target>),
    Finish {outer:bool,values:usize},
    Page(Box<PageWrite>),
    Opacity(f32),
    Operand {second:Node,back_first:bool,blend:u32,flags:u32,output:Option<Target>},
    Combine {back_first:bool,blend:u32,flags:u32,output:Option<Target>},
    Effect(Box<super::effects::PendingEffect>),
}


#[cfg(test)]
mod reuse_tests {
    use super::*;
    use super::super::tests::{paint_mut, paint_occurrence, insert_occurrence, effect_occurrence};
    use layer_core::{color::source::rgba8_source, authored::Attachment};
    use crate::test_support::{packet, float_pixels as pixels};
    use super::super::tests::{document_at, add_fill, coverage_mask, set_effect_value, display_pixels, submit_published};
    use layer_core::{EffectValue, Point, Selection};
    use layer_core::color::RgbColor;

    fn retained_branch_pages(cache:&Cache)->Vec<pages::RetainedPage> {
        cache.pages.lock().unwrap().retained_pages().into_iter().filter(|page|page.key.source.is_none()
            && page.key.level==cache.plan.level && !page.written.is_empty()
            && Some(&page.key.expression)!=cache.graph.root.as_ref() && Some(&page.key.expression)!=cache.graph.content.as_ref()
            && cache.graph.caches(&page.key.expression)).collect()
    }

    #[test]
    fn fill_edits_recompose_without_reusing_old_pixels() {
        let mut doc = document_at([517, 259]);
        let paint = doc.scene().order()[0];
        doc.artwork.occurrences.get_mut(paint).unwrap().opacity = 0.37;
        let color = |rgb, alpha| RgbColor::from_linear(doc.composition().color.space, [rgb, 0.27, 0.61, alpha]).unwrap();
        let initial = color(0.13, 0.43);
        let unchanged=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("exposure").program()),"Unchanged paint");
        doc.artwork.occurrences.get_mut(unchanged).unwrap().attachment=Attachment::Effect;
        insert_occurrence(&mut doc,unchanged,0);
        let fill = add_fill(&mut doc, initial);
        coverage_mask(&mut doc, fill, [0, 0], Some(Selection::polygon(vec![
            Point { x: 0., y: 0. }, Point { x: 301., y: 0. },
            Point { x: 301., y: 259. }, Point { x: 0., y: 259. },
        ]).unwrap()));
        let mut renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let extent = doc.composition().size;
        let mut previous_pixels: Option<Vec<[f32; 4]>> = None;
        for (red, alpha) in [(0.13, 0.43), (0.83, 0.71), (0.31, 0.19)] {
            let value = RgbColor::from_linear(doc.composition().color.space, [red, 0.27, 0.61, alpha]).unwrap();
            set_effect_value(&mut doc, fill, "color", EffectValue::Color(value));
            let mut frame = crate::test_support::packet(doc.scene(), extent);
            frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
            submit_published(&mut renderer, frame);
            assert!(renderer.scale_display.as_ref().unwrap().storage_bytes()<=crate::memory::CACHE_BYTES);
            let actual = display_pixels(&renderer);
            let mut fresh = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            submit_published(&mut fresh, frame);
            let expected = display_pixels(&fresh);
            assert!(crate::test_support::max_error(&actual, &expected) < 2e-5,
                "recycled validity must not expose old masked/translucent Fill pixels");
            if let Some(previous) = previous_pixels {
                assert!(crate::test_support::max_error(&actual, &previous) > 0.01, "visible Fill edits must change pixels");
            }
            previous_pixels = Some(actual);
        }
    }
#[test]
fn native_level_retained_branches_batch_live_graph_pages_and_keep_islands_separate() {
    for count in [6, 16, 19] { for name in ["threshold", "brightness_to_opacity"] {
        let extent = [count * PAGE_SIZE - 13, 117];
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y| [(x * 17) as u8, (y * 23) as u8, 129, 173]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let filter = effect_occurrence(&mut doc, layer_core::EffectInstance::new(crate::tests::fixture(name).program()), name); doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
        insert_occurrence(&mut doc, filter, 0);
        let photo = paint_occurrence(&mut doc, "photo", Some(rgba8_source(extent, |x, y| [(x * 29) as u8, (y * 31) as u8, 173, 255])));
        insert_occurrence(&mut doc, photo, 2);
        let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
        let frame = packet(doc.scene(), extent); crate::memory::memory_tests::legacy_scene_frame(&mut r, frame); submit_published(&mut r, frame); r.wait_idle().unwrap();
        let reference = display_pixels(&r);
        let mut scene = r.scene.take().unwrap(); let mut cache = r.scale_display.take().unwrap();
        r.document_damage.clear(); r.transform_damage.clear();
        assert_eq!(cache.plan.level, 0); assert_eq!(cache.plan.bounds, PixelRect::full(extent));
        assert!(retained_branch_pages(&cache).iter().any(|page|matches!(page.key.expression.as_ref(),Expression::Effect {..})));
        for sparse in [false, true] {
            if !sparse {tests::evict_composite_pages(&cache,&[PixelRect::full(extent)]);}
            if sparse {
                tests::evict_composite_pages(&cache,&[[0,0],[count-1,0]].map(page_rect));
            }
            let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default()); let mut commands = RegionRecords::new(&r);
            let work = r.metrics.composited_pixels;
            {let mut work=crate::test_support::work(false);cache.render_graph(&mut scene, &mut r, frame,
                &mut Encoding { encoder: &mut encoder, commands: &mut commands, retained:0, budget:&mut work }, Destination::View).unwrap();}
            scene.encode_jobs(&mut r, &mut encoder).unwrap();
            let passes = encoder.pass_count(); let pages = if sparse { 2 } else { count };
            let batches = if sparse { 2 } else { count.div_ceil(SOURCE_SLOTS as u32) };
            assert!(passes <= u64::from(batches + pages.div_ceil(32) + 1),
                "{name} count={count} sparse={sparse}: physical passes={passes} must batch branch pages, not materialize each page");
            assert!(r.metrics.composited_pixels - work <= u64::from(pages * PAGE_SIZE * extent[1]));
            r.uploads.finish(&encoder); encoder.submit(&r.queue);
            let actual = pixels(&r, cache.texture());
            for (i, (actual, expected)) in actual.iter().zip(&reference).enumerate() {
                assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits), "{name} count={count} sparse={sparse} pixel={i}");
            }
        }
        r.scene = Some(scene); r.scale_display = Some(cache);
    }}
}

}

#[cfg(test)]
mod object_reuse_tests {
    use super::*;
    use layer_core::{Edit, authored::*};
    fn collection(root:&Node,owner:OccurrenceHandle)->Node {
        let mut nodes=HashSet::new();Expression::visit(root,&mut nodes);
        assert!(nodes.len()<4*1024+8,"Sibling image layers produce a linear number of expressions");
        nodes.into_iter().find(|node|matches!(node.as_ref(),Expression::Objects {content,..} if content.owner()==owner)).unwrap()
    }
    #[test]
    fn paint_only_edits_reuse_the_object_collection_branch_and_object_edits_replace_it() {
        let (mut doc,owner,handles)=object_spatial::tests::document();
        let mut cache=object_spatial::SpatialIndex::default();
        let build=|doc:&layer_core::Document,cache:&mut object_spatial::SpatialIndex| {
            collection(&compose(crate::test_support::packet(doc.scene(),doc.composition().size),None,None,0,doc.composition().color.space,Some(cache),None).unwrap(),owner)
        };
        let before=build(&doc,&mut cache);
        let paint=doc.artwork.paint.iter().next().unwrap().0;
        let mut source=doc.artwork.paint.get(paint).unwrap().clone();source.domain=[257,256];
        doc.apply(Edit::Paint(RecordChange::replace(&doc.artwork.paint,paint,Some(source)).unwrap())).unwrap();
        let painted=build(&doc,&mut cache);
        assert!(before==painted);
        let packet=crate::test_support::packet(doc.scene(),doc.composition().size);
        let mut planning=cache.clone();
        let planned=collection(&compose(packet,None,None,2,doc.composition().color.space,Some(&mut planning),None).unwrap(),owner);
        assert!(before==planned,"requested levels retain the same collection index after a paint edit");
        if let (Expression::Objects {content:a,..},Expression::Objects {content:b,..})=(before.as_ref(),painted.as_ref()) {
            assert!(Arc::ptr_eq(&a.keys(),&b.keys()));
            assert_eq!(b.query_at(DocRect {min:[-4,-4],max:[12,12]},0).len(),1);
        } else {unreachable!()}
        doc.apply(doc.set_image_object_affine_edit(handles[1],Affine64([1.,0.,0.,1.,128.,0.])).unwrap()).unwrap();
        assert!(before!=build(&doc,&mut cache));
        let mut occurrence=doc.scene().occurrence(owner).unwrap().clone();occurrence.offset[0]=256;
        doc.apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,owner,Some(occurrence)).unwrap())).unwrap();
        let moved=build(&doc,&mut cache);assert!(before!=moved);
    }

    #[test]
    fn expression_eq_and_hash_agree_on_nested_branched_and_deep_trees() {
        use std::hash::{Hash, Hasher};
        let hash_of = |node: &Node| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            node.hash(&mut hasher);
            hasher.finish()
        };
        let leaf = |v: f32| Expression::color([v, 0.0, 0.0, 1.0]);
        let pair_a = Arc::new(Expression::Combine { front: leaf(0.25), back: leaf(0.75), blend: 1, flags: 0 });
        let pair_b = Arc::new(Expression::Combine { front: leaf(0.25), back: leaf(0.75), blend: 1, flags: 0 });
        let pair_c = Arc::new(Expression::Combine { front: leaf(0.25), back: leaf(0.50), blend: 1, flags: 0 });
        assert!(pair_a == pair_b);
        assert_eq!(hash_of(&pair_a), hash_of(&pair_b));
        assert!(pair_a != pair_c);

        // Deep chain exceeding HASHED_NODES (16) must stay equal and consistent in hash.
        let deep = |opacity: f32, leaf_v: f32| (0..24).fold(leaf(leaf_v), |acc, i| {
            Arc::new(Expression::Opacity { input: acc, opacity: (opacity - i as f32 * 0.01).to_bits() })
        });
        let deep_a = deep(0.9, 0.1);
        let deep_b = deep(0.9, 0.1);
        let deep_c = deep(0.9, 0.2);
        assert!(deep_a == deep_b);
        assert_eq!(hash_of(&deep_a), hash_of(&deep_b));
        assert!(deep_a != deep_c);

        // Same fields with different masked children on Effect must compare unequal.
        let eff_a = Arc::new(Expression::Effect { input: pair_a.clone(), chain: Vec::new(), masks: vec![Some(leaf(0.1))], radius: Some(0) });
        let eff_b = Arc::new(Expression::Effect { input: pair_a.clone(), chain: Vec::new(), masks: vec![Some(leaf(0.1))], radius: Some(0) });
        let eff_c = Arc::new(Expression::Effect { input: pair_a.clone(), chain: Vec::new(), masks: vec![Some(leaf(0.9))], radius: Some(0) });
        assert!(eff_a == eff_b);
        assert_eq!(hash_of(&eff_a), hash_of(&eff_b));
        assert!(eff_a != eff_c);
    }
}
