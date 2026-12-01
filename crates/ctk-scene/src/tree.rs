use crate::display::{DisplayList, DrawCmd};
use crate::geometry::{Constraints, Point, Rect, Size};
use crate::property::{ClipId, EffectId, TransformId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

pub trait Widget {
    fn measure(&mut self, ctx: &mut LayoutCtx<'_>, node: NodeId, constraints: Constraints) -> Size;
    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, node: NodeId, size: Size);
    fn paint(&self, ctx: &mut PaintCtx<'_>, node: NodeId, bounds: Rect);

    fn is_relayout_boundary(&self, constraints: Constraints) -> bool {
        constraints.is_tight()
    }

    fn is_repaint_boundary(&self) -> bool {
        false
    }
}

struct NodeData {
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    depth: u32,
    constraints: Constraints,
    size: Size,
    local_origin: Point,
    world_rect: Rect,
    prev_world_rect: Rect,
    needs_layout: bool,
    needs_paint: bool,
    is_relayout_boundary: bool,
    is_repaint_boundary: bool,
    transform: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
    cached_commands: Vec<DrawCmd>,
    widget: Option<Box<dyn Widget>>,
}

pub struct LayoutCtx<'a> {
    nodes: &'a mut [NodeData],
}

impl<'a> LayoutCtx<'a> {
    pub fn children(&self, node: NodeId) -> &[NodeId] {
        &self.nodes[node.0 as usize].children
    }

    pub fn measure_child(&mut self, child: NodeId, constraints: Constraints) -> Size {
        let idx = child.0 as usize;
        let mut widget = self.nodes[idx]
            .widget
            .take()
            .expect("re-entrant measure on active node");
        self.nodes[idx].constraints = constraints;
        self.nodes[idx].is_relayout_boundary =
            self.nodes[idx].parent.is_none() || widget.is_relayout_boundary(constraints);
        let size = constraints.constrain(widget.measure(self, child, constraints));
        self.nodes[idx].size = size;
        widget.layout(self, child, size);
        self.nodes[idx].needs_layout = false;
        self.nodes[idx].widget = Some(widget);
        size
    }

    pub fn set_child_origin(&mut self, child: NodeId, origin: Point) {
        self.nodes[child.0 as usize].local_origin = origin;
    }

    pub fn child_size(&self, child: NodeId) -> Size {
        self.nodes[child.0 as usize].size
    }
}

pub struct PaintCtx<'a> {
    nodes: &'a [NodeData],
    commands: &'a mut Vec<DrawCmd>,
}

impl<'a> PaintCtx<'a> {
    pub fn push(&mut self, cmd: DrawCmd) {
        self.commands.push(cmd);
    }

    pub fn children(&self, node: NodeId) -> &'a [NodeId] {
        &self.nodes[node.0 as usize].children
    }

    pub fn paint_children(&mut self, node: NodeId) {
        let children = &self.nodes[node.0 as usize].children;
        for &child in children {
            self.paint_child(child);
        }
    }

    pub fn node_transform(&self, node: NodeId) -> TransformId {
        self.nodes[node.0 as usize].transform
    }

    pub fn node_clip(&self, node: NodeId) -> Option<ClipId> {
        self.nodes[node.0 as usize].clip
    }

    pub fn node_effect(&self, node: NodeId) -> EffectId {
        self.nodes[node.0 as usize].effect
    }

    pub fn paint_child(&mut self, child: NodeId) {
        let data = &self.nodes[child.0 as usize];
        if data.is_repaint_boundary {
            self.commands.extend(data.cached_commands.iter().cloned());
        } else if let Some(widget) = data.widget.as_deref() {
            widget.paint(self, child, data.world_rect);
        }
    }
}

pub struct SceneTree {
    nodes: Vec<NodeData>,
    root: Option<NodeId>,
    dirty_layout: Vec<NodeId>,
    dirty_paint: Vec<NodeId>,
}

impl Default for SceneTree {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneTree {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            dirty_layout: Vec::new(),
            dirty_paint: Vec::new(),
        }
    }

    pub fn add_root(&mut self, widget: Box<dyn Widget>) -> NodeId {
        let is_repaint_boundary = widget.is_repaint_boundary();
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(NodeData {
            parent: None,
            children: Vec::new(),
            depth: 0,
            constraints: Constraints::unbounded(),
            size: Size::ZERO,
            local_origin: Point::ZERO,
            world_rect: Rect::ZERO,
            prev_world_rect: Rect::ZERO,
            needs_layout: true,
            needs_paint: true,
            is_relayout_boundary: true,
            is_repaint_boundary,
            transform: TransformId(0),
            clip: None,
            effect: EffectId(0),
            cached_commands: Vec::new(),
            widget: Some(widget),
        });
        self.root = Some(id);
        self.dirty_layout.push(id);
        self.dirty_paint.push(id);
        id
    }

    pub fn add_child(&mut self, parent: NodeId, widget: Box<dyn Widget>) -> NodeId {
        let parent_depth = self.nodes[parent.0 as usize].depth;
        let is_repaint_boundary = widget.is_repaint_boundary();
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(NodeData {
            parent: Some(parent),
            children: Vec::new(),
            depth: parent_depth + 1,
            constraints: Constraints::unbounded(),
            size: Size::ZERO,
            local_origin: Point::ZERO,
            world_rect: Rect::ZERO,
            prev_world_rect: Rect::ZERO,
            needs_layout: true,
            needs_paint: true,
            is_relayout_boundary: false,
            is_repaint_boundary,
            transform: self.nodes[parent.0 as usize].transform,
            clip: self.nodes[parent.0 as usize].clip,
            effect: self.nodes[parent.0 as usize].effect,
            cached_commands: Vec::new(),
            widget: Some(widget),
        });
        self.nodes[parent.0 as usize].children.push(id);
        self.mark_needs_layout(parent);
        id
    }

    pub fn set_properties(
        &mut self,
        node: NodeId,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) {
        let data = &mut self.nodes[node.0 as usize];
        data.transform = transform;
        data.clip = clip;
        data.effect = effect;
    }

    pub fn world_rect(&self, node: NodeId) -> Rect {
        self.nodes[node.0 as usize].world_rect
    }

    pub fn size(&self, node: NodeId) -> Size {
        self.nodes[node.0 as usize].size
    }

    pub fn is_relayout_boundary(&self, node: NodeId) -> bool {
        self.nodes[node.0 as usize].is_relayout_boundary
    }

    pub fn mark_needs_layout(&mut self, node: NodeId) {
        let mut current = node;
        loop {
            let idx = current.0 as usize;
            if self.nodes[idx].needs_layout && self.nodes[idx].is_relayout_boundary {
                return;
            }
            self.nodes[idx].needs_layout = true;
            if self.nodes[idx].is_relayout_boundary {
                if !self.dirty_layout.contains(&current) {
                    self.dirty_layout.push(current);
                }
                return;
            }
            match self.nodes[idx].parent {
                Some(parent) => current = parent,
                None => {
                    if !self.dirty_layout.contains(&current) {
                        self.dirty_layout.push(current);
                    }
                    return;
                }
            }
        }
    }

    pub fn mark_needs_paint(&mut self, node: NodeId) {
        let mut current = node;
        loop {
            let idx = current.0 as usize;
            self.nodes[idx].needs_paint = true;
            if self.nodes[idx].is_repaint_boundary || self.nodes[idx].parent.is_none() {
                if !self.dirty_paint.contains(&current) {
                    self.dirty_paint.push(current);
                }
                return;
            }
            current = self.nodes[idx].parent.unwrap();
        }
    }

    pub fn flush_layout(&mut self, root_constraints: Constraints) {
        let Some(root) = self.root else {
            return;
        };
        if self.nodes[root.0 as usize].constraints != root_constraints {
            self.nodes[root.0 as usize].constraints = root_constraints;
            self.mark_needs_layout(root);
        }
        if self.dirty_layout.is_empty() {
            return;
        }
        let mut queue = std::mem::take(&mut self.dirty_layout);
        queue.sort_by_key(|id| self.nodes[id.0 as usize].depth);

        for id in queue {
            let idx = id.0 as usize;
            if !self.nodes[idx].needs_layout {
                continue;
            }
            let constraints = if Some(id) == self.root {
                root_constraints
            } else {
                self.nodes[idx].constraints
            };
            let mut ctx = LayoutCtx {
                nodes: &mut self.nodes,
            };
            ctx.measure_child(id, constraints);
            let parent_origin = self.nodes[idx]
                .parent
                .map_or(Point::ZERO, |p| self.nodes[p.0 as usize].world_rect.origin());
            self.update_world_rects(id, parent_origin);
        }
    }

    fn update_world_rects(&mut self, node: NodeId, parent_origin: Point) {
        let idx = node.0 as usize;
        let origin = Point::new(
            parent_origin.x + self.nodes[idx].local_origin.x,
            parent_origin.y + self.nodes[idx].local_origin.y,
        );
        let new_rect = Rect::from_origin_size(origin, self.nodes[idx].size);
        let changed = new_rect != self.nodes[idx].world_rect;
        self.nodes[idx].world_rect = new_rect;
        if changed {
            self.mark_needs_paint(node);
        }
        let children = self.nodes[idx].children.clone();
        for child in children {
            self.update_world_rects(child, origin);
        }
    }

    pub fn flush_paint(&mut self, viewport: Size, scale: f32) -> (DisplayList, Vec<Rect>) {
        let mut dirty_rects = Vec::new();
        let Some(root) = self.root else {
            return (DisplayList::new(viewport, scale), dirty_rects);
        };

        if !self.dirty_paint.is_empty() {
            let mut queue = std::mem::take(&mut self.dirty_paint);
            queue.sort_by(|a, b| {
                self.nodes[b.0 as usize]
                    .depth
                    .cmp(&self.nodes[a.0 as usize].depth)
            });

            for id in queue {
                let idx = id.0 as usize;
                if !self.nodes[idx].needs_paint {
                    continue;
                }
                let old_rect = self.nodes[idx].prev_world_rect;
                let new_rect = self.nodes[idx].world_rect;
                let combined = old_rect.union(new_rect);
                if !combined.is_empty() {
                    dirty_rects.push(combined);
                }
                self.nodes[idx].prev_world_rect = new_rect;
                self.nodes[idx].needs_paint = false;

                if self.nodes[idx].is_repaint_boundary || Some(id) == self.root {
                    let mut cmds = Vec::new();
                    if let Some(widget) = self.nodes[idx].widget.as_deref() {
                        let mut ctx = PaintCtx {
                            nodes: &self.nodes,
                            commands: &mut cmds,
                        };
                        widget.paint(&mut ctx, id, new_rect);
                    }
                    self.nodes[idx].cached_commands = cmds;
                    if let Some(parent) = self.nodes[idx].parent {
                        self.mark_ancestor_composite(parent);
                    }
                }
            }
        }

        if self.nodes[root.0 as usize].needs_paint {
            let idx = root.0 as usize;
            let new_rect = self.nodes[idx].world_rect;
            let mut cmds = Vec::new();
            if let Some(widget) = self.nodes[idx].widget.as_deref() {
                let mut ctx = PaintCtx {
                    nodes: &self.nodes,
                    commands: &mut cmds,
                };
                widget.paint(&mut ctx, root, new_rect);
            }
            self.nodes[idx].cached_commands = cmds;
            self.nodes[idx].needs_paint = false;
            self.nodes[idx].prev_world_rect = new_rect;
        }

        let mut list = DisplayList::new(viewport, scale);
        list.commands = self.nodes[root.0 as usize].cached_commands.clone();
        (list, dirty_rects)
    }

    fn mark_ancestor_composite(&mut self, start: NodeId) {
        let mut current = start;
        loop {
            let idx = current.0 as usize;
            self.nodes[idx].needs_paint = true;
            if self.nodes[idx].is_repaint_boundary || self.nodes[idx].parent.is_none() {
                let new_rect = self.nodes[idx].world_rect;
                let mut cmds = Vec::new();
                if let Some(widget) = self.nodes[idx].widget.as_deref() {
                    let mut ctx = PaintCtx {
                        nodes: &self.nodes,
                        commands: &mut cmds,
                    };
                    widget.paint(&mut ctx, current, new_rect);
                }
                self.nodes[idx].cached_commands = cmds;
                self.nodes[idx].needs_paint = false;
            }
            match self.nodes[idx].parent {
                Some(parent) => current = parent,
                None => return,
            }
        }
    }
}
