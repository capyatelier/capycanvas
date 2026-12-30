use crate::CornerCurve;
use crate::display::{ShapeKind, rect_contains_shape};
use crate::geometry::{Radii, Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    pub const ROOT: Self = Self(0);
    pub(crate) const fn from_raw(raw: u32) -> Self { Self(raw) }
    pub(crate) const fn raw(self) -> u32 { self.0 }
}

pub const PRESS_TRANSFORM_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TransformId(u32);

impl TransformId {
    pub const ROOT: Self = Self(0);

    pub const fn press_slot(slot: usize) -> Self {
        debug_assert!(slot < PRESS_TRANSFORM_SLOTS);
        Self(1 + slot as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransformIdAllocator {
    next: u32,
}

impl Default for TransformIdAllocator {
    fn default() -> Self { Self::new() }
}

impl TransformIdAllocator {
    pub const fn new() -> Self { Self { next: 1 + PRESS_TRANSFORM_SLOTS as u32 } }

    pub fn alloc(&mut self) -> TransformId {
        let id = TransformId(self.next);
        self.next += 1;
        id
    }

    pub const fn slot_count(&self) -> usize { self.next as usize }

    pub fn seed_tree(&self, target: &mut TransformTree) {
        let count = self.slot_count();
        if target.nodes.len() < count {
            let extra = count - target.nodes.len();
            target.nodes.reserve(extra);
            target.world_scales.reserve(extra);
            while target.nodes.len() < count {
                target.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformNode {
    pub parent: Option<TransformId>,
    pub translation: [f32; 2],
    pub scale: [f32; 2],
    moving: bool,
    world_offset: [f32; 2],
    world_moving: bool,
}

impl Default for TransformNode {
    fn default() -> Self { Self::identity() }
}

impl TransformNode {
    const fn identity() -> Self {
        Self { parent: None, translation: [0.0, 0.0], scale: [1.0, 1.0], moving: false, world_offset: [0.0, 0.0], world_moving: false }
    }
}

#[derive(Clone, Debug)]
pub struct TransformTree {
    nodes: Vec<TransformNode>,
    world_scales: Vec<[f32; 2]>,
    resolve_state: Vec<u8>,
}

impl PartialEq for TransformTree {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.world_scales == other.world_scales
    }
}

impl Default for TransformTree {
    fn default() -> Self { Self::new() }
}

impl TransformTree {
    pub fn new() -> Self {
        let count = 1 + PRESS_TRANSFORM_SLOTS;
        let mut nodes = Vec::with_capacity(count);
        nodes.push(TransformNode::identity());
        for _ in 0..PRESS_TRANSFORM_SLOTS {
            nodes.push(TransformNode { parent: Some(TransformId::ROOT), ..TransformNode::identity() });
        }
        Self { nodes, world_scales: vec![[1.0, 1.0]; count], resolve_state: Vec::new() }
    }

    pub fn copy_from(&mut self, src: &Self) {
        self.nodes.clear();
        self.nodes.extend_from_slice(&src.nodes);
        self.world_scales.clear();
        self.world_scales.extend_from_slice(&src.world_scales);
    }

    pub fn push(&mut self, parent: Option<TransformId>, translation: [f32; 2], scale: [f32; 2]) -> TransformId {
        let id = TransformId(self.nodes.len() as u32);
        self.nodes.push(TransformNode { parent, translation, scale, world_offset: translation, ..TransformNode::identity() });
        self.world_scales.push(scale);
        id
    }

    pub fn get(&self, id: TransformId) -> Option<&TransformNode> { self.nodes.get(id.0 as usize) }
    pub fn get_mut(&mut self, id: TransformId) -> Option<&mut TransformNode> { self.nodes.get_mut(id.0 as usize) }

    pub fn set_translation(&mut self, id: TransformId, translation: [f32; 2]) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.translation = translation; }
    }

    pub fn set_scale(&mut self, id: TransformId, scale: [f32; 2]) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.scale = scale; }
    }

    pub fn set_moving(&mut self, id: TransformId, moving: bool) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.moving = moving; }
    }

    pub fn set_node(&mut self, id: TransformId, parent: Option<TransformId>, translation: [f32; 2], scale: [f32; 2]) {
        while self.nodes.len() <= id.0 as usize {
            self.push(None, [0.0, 0.0], [1.0, 1.0]);
        }
        let node = &mut self.nodes[id.0 as usize];
        node.parent = parent;
        node.translation = translation;
        node.scale = scale;
    }

    fn apply_parent(&mut self, index: usize, parent: Option<usize>) {
        let (parent_offset, parent_scale, parent_moving) = parent
            .map_or(([0.0, 0.0], [1.0, 1.0], false), |p| (self.nodes[p].world_offset, self.world_scales[p], self.nodes[p].world_moving));
        let node = &mut self.nodes[index];
        node.world_offset = [
            parent_offset[0] + node.translation[0] * parent_scale[0],
            parent_offset[1] + node.translation[1] * parent_scale[1],
        ];
        node.world_moving = parent_moving || node.moving;
        self.world_scales[index] = [parent_scale[0] * node.scale[0], parent_scale[1] * node.scale[1]];
    }

    pub fn resolve(&mut self) {
        let count = self.nodes.len();
        self.world_scales.resize(count, [1.0, 1.0]);
        if self.nodes.iter().enumerate().all(|(i, n)| n.parent.is_none_or(|p| (p.0 as usize) < i)) {
            for i in 0..count {
                self.apply_parent(i, self.nodes[i].parent.map(|p| p.0 as usize));
            }
            return;
        }
        let mut state = std::mem::take(&mut self.resolve_state);
        state.clear();
        state.resize(count, 0);
        for i in 0..count {
            self.resolve_index(i, &mut state);
        }
        self.resolve_state = state;
    }

    fn resolve_index(&mut self, index: usize, state: &mut [u8]) {
        if state[index] != 0 { return; }
        state[index] = 1;
        let parent = match self.nodes[index].parent {
            Some(pid) if (pid.0 as usize) < self.nodes.len() && pid.0 as usize != index => {
                let pi = pid.0 as usize;
                self.resolve_index(pi, state);
                Some(pi)
            }
            _ => None,
        };
        self.apply_parent(index, parent);
        state[index] = 2;
    }

    pub fn world_offset(&self, id: TransformId) -> [f32; 2] {
        self.nodes.get(id.0 as usize).map_or([0.0, 0.0], |n| n.world_offset)
    }

    pub fn is_moving(&self, id: TransformId) -> bool {
        self.nodes.get(id.0 as usize).is_some_and(|n| n.world_moving)
    }

    pub fn world_scale(&self, id: TransformId) -> [f32; 2] {
        self.world_scales.get(id.0 as usize).copied().unwrap_or([1.0, 1.0])
    }

    pub fn effective_scale(&self, id: TransformId) -> f32 {
        let [sx, sy] = self.world_scale(id);
        (sx + sy) * 0.5
    }

    pub fn transform_rect(&self, id: TransformId, rect: Rect) -> Rect {
        let (offset, scale) = (self.world_offset(id), self.world_scale(id));
        Rect::new(rect.x * scale[0] + offset[0], rect.y * scale[1] + offset[1], rect.width * scale[0], rect.height * scale[1])
    }

    pub fn len(&self) -> usize { self.nodes.len() }
    pub fn is_empty(&self) -> bool { self.nodes.is_empty() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipId(u32);

impl ClipId {
    pub const fn index(self) -> usize { self.0 as usize }
    pub(crate) const fn from_index(index: usize) -> Self { Self(index as u32) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipIdAllocator {
    next: u32,
}

impl Default for ClipIdAllocator {
    fn default() -> Self { Self::new() }
}

impl ClipIdAllocator {
    pub const fn new() -> Self { Self { next: 0 } }

    pub fn alloc(&mut self) -> ClipId {
        let id = ClipId(self.next);
        self.next += 1;
        id
    }

    pub const fn slot_count(&self) -> usize { self.next as usize }

    pub fn seed_tree(&self, target: &mut ClipTree) {
        let count = self.slot_count();
        if target.nodes.len() < count {
            target.nodes.resize(count, ClipNode::EMPTY);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipOffset(u32);

impl ClipOffset {
    pub const fn is_zero(self) -> bool { self.0 == 0 }
    pub const fn rebase(self, id: ClipId) -> ClipId { ClipId(id.0 + self.0) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipShape {
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
}

impl ClipShape {
    pub const fn rect(rect: Rect) -> Self { Self { rect, radii: Radii::ZERO, shape: ShapeKind::Squircle } }

    pub fn transform(self, scale: f32, [x, y]: [f32; 2]) -> Self {
        Self { rect: self.rect.scale(scale).translate(x, y), radii: self.radii.scale(scale), ..self }
    }

    pub fn contains(self, point: [f32; 2], curve: CornerCurve) -> bool {
        rect_contains_shape(self.rect, self.shape, self.radii, point, curve)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipNode {
    pub parent: Option<ClipId>,
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
    pub transform: TransformId,
}

impl ClipNode {
    pub fn outline(&self) -> ClipShape { ClipShape { rect: self.rect, radii: self.radii, shape: self.shape } }

    const EMPTY: Self = Self {
        parent: None,
        rect: Rect::ZERO,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    };
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipTree {
    nodes: Vec<ClipNode>,
}

impl ClipTree {
    pub fn new() -> Self { Self { nodes: Vec::new() } }

    pub fn copy_from(&mut self, src: &Self) {
        self.nodes.clear();
        self.nodes.extend_from_slice(&src.nodes);
    }

    pub fn push(&mut self, node: ClipNode) -> ClipId {
        let id = ClipId(self.nodes.len() as u32);
        self.nodes.push(node);
        id
    }

    pub fn truncate(&mut self, len: usize) { self.nodes.truncate(len); }

    pub fn get(&self, id: ClipId) -> Option<&ClipNode> { self.nodes.get(id.0 as usize) }
    pub fn get_mut(&mut self, id: ClipId) -> Option<&mut ClipNode> { self.nodes.get_mut(id.0 as usize) }

    pub fn set_bounds(&mut self, id: ClipId, rect: Rect, radii: Radii) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) {
            node.rect = rect;
            node.radii = radii;
        }
    }

    pub fn set_rect(&mut self, id: ClipId, rect: Rect) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.rect = rect; }
    }

    pub fn set_radii(&mut self, id: ClipId, radii: Radii) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.radii = radii; }
    }

    pub fn set_node(&mut self, id: ClipId, node: ClipNode) {
        if self.nodes.len() <= id.0 as usize {
            self.nodes.resize(id.0 as usize + 1, ClipNode::EMPTY);
        }
        self.nodes[id.0 as usize] = node;
    }

    pub fn resolved(&self, id: ClipId, transforms: &TransformTree) -> Option<(Rect, Radii)> {
        self.resolved_shaped(id, transforms).map(|(rect, radii, _)| (rect, radii))
    }

    pub fn resolved_shaped(&self, id: ClipId, transforms: &TransformTree) -> Option<(Rect, Radii, ShapeKind)> {
        let node = self.get(id)?;
        let mut rect = transforms.transform_rect(node.transform, node.rect);
        let radii = node.radii.scale(transforms.effective_scale(node.transform));
        let (mut parent, mut depth) = (node.parent, 0usize);
        while let Some(pid) = parent {
            if depth >= self.nodes.len() { break; }
            depth += 1;
            let Some(pnode) = self.get(pid) else { break };
            rect = rect.intersect(transforms.transform_rect(pnode.transform, pnode.rect));
            parent = pnode.parent;
        }
        Some((rect, radii, node.shape))
    }

    pub fn len(&self) -> usize { self.nodes.len() }
    pub fn is_empty(&self) -> bool { self.nodes.is_empty() }
    pub fn nodes(&self) -> &[ClipNode] { &self.nodes }

    pub fn ids(&self) -> impl ExactSizeIterator<Item = ClipId> {
        (0..self.nodes.len()).map(|i| ClipId(i as u32))
    }

    pub fn splice(&mut self, clips: &[ClipNode]) -> ClipOffset {
        let offset = ClipOffset(self.nodes.len() as u32);
        for clip in clips {
            self.push(ClipNode { parent: clip.parent.map(|p| offset.rebase(p)), ..*clip });
        }
        offset
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EffectId(u32);

impl EffectId {
    pub const ROOT: Self = Self(0);
    const LOCAL: u32 = 1 << 31;

    pub const fn local(index: usize) -> Self { Self(Self::LOCAL | index as u32) }

    pub const fn local_index(self) -> Option<usize> {
        if self.0 & Self::LOCAL == 0 { None } else { Some((self.0 & !Self::LOCAL) as usize) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectOffset(u32);

impl EffectOffset {
    pub const fn rebase(self, id: EffectId) -> EffectId {
        if id.0 & EffectId::LOCAL == 0 { id } else { EffectId(self.0 + (id.0 & !EffectId::LOCAL)) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectNode {
    parent: Option<EffectId>,
    opacity: f32,
    effective_opacity: f32,
}

impl Default for EffectNode {
    fn default() -> Self { Self { parent: None, opacity: 1.0, effective_opacity: 1.0 } }
}

#[derive(Clone, Debug)]
pub struct EffectTree {
    nodes: Vec<EffectNode>,
    resolve_state: Vec<u8>,
}

impl PartialEq for EffectTree {
    fn eq(&self, other: &Self) -> bool { self.nodes == other.nodes }
}

impl Default for EffectTree {
    fn default() -> Self { Self::new() }
}

impl EffectTree {
    pub fn new() -> Self { Self { nodes: vec![EffectNode::default()], resolve_state: Vec::new() } }

    pub fn copy_from(&mut self, src: &Self) {
        self.nodes.clear();
        self.nodes.extend_from_slice(&src.nodes);
    }

    pub fn push(&mut self, parent: Option<EffectId>, opacity: f32) -> EffectId {
        let id = EffectId(self.nodes.len() as u32);
        let clamped = opacity.clamp(0.0, 1.0);
        self.nodes.push(EffectNode { parent, opacity: clamped, effective_opacity: clamped });
        id
    }

    pub fn get(&self, id: EffectId) -> Option<&EffectNode> { self.nodes.get(id.0 as usize) }

    pub fn splice(&mut self, local: &[(EffectId, f32)]) -> EffectOffset {
        let offset = EffectOffset(self.nodes.len() as u32);
        for &(parent, opacity) in local { self.push(Some(offset.rebase(parent)), opacity); }
        offset
    }

    pub fn set_opacity(&mut self, id: EffectId, opacity: f32) {
        if let Some(node) = self.nodes.get_mut(id.0 as usize) { node.opacity = opacity.clamp(0.0, 1.0); }
    }

    pub fn resolve(&mut self) {
        let count = self.nodes.len();
        if self.nodes.iter().enumerate().all(|(i, n)| n.parent.is_none_or(|p| (p.0 as usize) < i)) {
            for i in 0..count {
                let po = self.nodes[i].parent.map_or(1.0, |p| self.nodes[p.0 as usize].effective_opacity);
                let node = &mut self.nodes[i];
                node.effective_opacity = (po * node.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            }
            return;
        }
        let mut state = std::mem::take(&mut self.resolve_state);
        state.clear();
        state.resize(count, 0);
        for i in 0..count {
            self.resolve_index(i, &mut state);
        }
        self.resolve_state = state;
    }

    fn resolve_index(&mut self, index: usize, state: &mut [u8]) {
        if state[index] != 0 { return; }
        state[index] = 1;
        let po = match self.nodes[index].parent {
            Some(pid) if (pid.0 as usize) < self.nodes.len() && pid.0 as usize != index => {
                let pi = pid.0 as usize;
                self.resolve_index(pi, state);
                self.nodes[pi].effective_opacity
            }
            _ => 1.0,
        };
        let node = &mut self.nodes[index];
        node.effective_opacity = (po * node.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        state[index] = 2;
    }

    pub fn effective_opacity(&self, id: EffectId) -> f32 {
        self.nodes.get(id.0 as usize).map_or(1.0, |n| n.effective_opacity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollId(u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollOffset(u32);

impl ScrollOffset {
    pub const fn is_zero(self) -> bool { self.0 == 0 }
    pub const fn rebase(self, id: ScrollId) -> ScrollId { ScrollId(id.0 + self.0) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SyncedScrollOffset {
    pub base: [f32; 2],
    pub pending_delta: [f32; 2],
    pub active_delta: [f32; 2],
}

impl SyncedScrollOffset {
    pub const fn new(base: [f32; 2]) -> Self {
        Self { base, pending_delta: [0.0, 0.0], active_delta: [0.0, 0.0] }
    }

    pub fn current(&self) -> [f32; 2] {
        [
            self.base[0] + self.pending_delta[0] + self.active_delta[0],
            self.base[1] + self.pending_delta[1] + self.active_delta[1],
        ]
    }

    pub fn apply_compositor_delta(&mut self, delta: [f32; 2]) -> [f32; 2] {
        self.active_delta = [self.active_delta[0] + delta[0], self.active_delta[1] + delta[1]];
        self.current()
    }

    pub fn pull_delta_for_main(&mut self) -> [f32; 2] {
        self.pending_delta[0] += self.active_delta[0];
        self.pending_delta[1] += self.active_delta[1];
        self.active_delta = [0.0, 0.0];
        self.pending_delta
    }

    pub fn reconcile_main_ack(&mut self, acked_base: [f32; 2]) {
        self.base = acked_base;
        self.pending_delta = [0.0, 0.0];
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollNode {
    pub offset: SyncedScrollOffset,
    pub content_size: Size,
    pub viewport_size: Size,
    pub transform: TransformId,
}

impl ScrollNode {
    pub fn max_scroll(&self) -> [f32; 2] {
        [
            (self.content_size.width - self.viewport_size.width).max(0.0),
            (self.content_size.height - self.viewport_size.height).max(0.0),
        ]
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScrollTree {
    nodes: Vec<ScrollNode>,
}

impl ScrollTree {
    pub fn new() -> Self { Self { nodes: Vec::new() } }

    pub fn copy_from(&mut self, src: &Self) {
        self.nodes.clear();
        self.nodes.extend_from_slice(&src.nodes);
    }

    pub fn push(&mut self, node: ScrollNode) -> ScrollId {
        let id = ScrollId(self.nodes.len() as u32);
        self.nodes.push(node);
        id
    }

    pub fn get(&self, id: ScrollId) -> Option<&ScrollNode> { self.nodes.get(id.0 as usize) }
    pub fn get_mut(&mut self, id: ScrollId) -> Option<&mut ScrollNode> { self.nodes.get_mut(id.0 as usize) }

    pub fn scroll_by(&mut self, id: ScrollId, delta: [f32; 2], transforms: &mut TransformTree) -> [f32; 2] {
        let Some(node) = self.nodes.get_mut(id.0 as usize) else { return [0.0, 0.0] };
        let current = node.offset.apply_compositor_delta(delta);
        transforms.set_translation(node.transform, [-current[0], -current[1]]);
        transforms.resolve();
        current
    }

    pub fn len(&self) -> usize { self.nodes.len() }
    pub fn is_empty(&self) -> bool { self.nodes.is_empty() }
    pub fn nodes(&self) -> &[ScrollNode] { &self.nodes }
    pub fn truncate(&mut self, len: usize) { self.nodes.truncate(len); }

    pub fn splice(&mut self, scrolls: &[ScrollNode]) -> ScrollOffset {
        let offset = ScrollOffset(self.nodes.len() as u32);
        self.nodes.extend_from_slice(scrolls);
        offset
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptimisticContact {
    widget_id: NodeId,
    contact_gen: u64,
    origin: [f32; 2],
    pub(crate) optimistic_value: f32,
    release_pending_seq: Option<u64>,
}

impl OptimisticContact {
    pub const fn begin(widget_id: NodeId, contact_gen: u64, origin: [f32; 2], optimistic_value: f32) -> Self {
        Self { widget_id, contact_gen, origin, optimistic_value, release_pending_seq: None }
    }
    pub fn update(&mut self, value: f32) { self.optimistic_value = value; }
    pub fn release(&mut self, action_seq: u64) { self.release_pending_seq = Some(action_seq); }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        matches!(self.release_pending_seq, Some(seq) if acked_action_seq >= seq)
    }
}
