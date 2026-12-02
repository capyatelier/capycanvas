use std::collections::HashMap;

use accesskit::{
    Action, ActionRequest, Node, NodeId, Rect as AkRect, Role, Toggled, TreeId, TreeInfo,
    TreeUpdate,
};
use ctk_scene::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FocusPriority(pub u8);

impl FocusPriority {
    pub const SEARCH: Self = Self(1);
    pub const INLINE_EDIT: Self = Self(2);
    pub const POPUP: Self = Self(3);
    pub const MODAL: Self = Self(4);
}

pub trait Region<EmitCtx: ?Sized, ActionCtx: ?Sized, Msg> {
    fn emit(&self, ctx: &EmitCtx, tree: &mut TreeBuilder);

    fn action(&mut self, ctx: &mut ActionCtx, req: &ActionRequest) -> Option<Msg> {
        let _ = (ctx, req);
        None
    }
}

impl<T: Region<E, A, M> + ?Sized, E: ?Sized, A: ?Sized, M> Region<E, A, M> for &mut T {
    fn emit(&self, ctx: &E, tree: &mut TreeBuilder) {
        (**self).emit(ctx, tree);
    }

    fn action(&mut self, ctx: &mut A, req: &ActionRequest) -> Option<M> {
        (**self).action(ctx, req)
    }
}

impl<T: Region<E, A, M> + ?Sized, E: ?Sized, A: ?Sized, M> Region<E, A, M> for Box<T> {
    fn emit(&self, ctx: &E, tree: &mut TreeBuilder) {
        (**self).emit(ctx, tree);
    }

    fn action(&mut self, ctx: &mut A, req: &ActionRequest) -> Option<M> {
        (**self).action(ctx, req)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeOwners {
    owners: HashMap<NodeId, usize>,
}

impl NodeOwners {
    pub fn owner_of(&self, node: NodeId) -> Option<usize> {
        self.owners.get(&node).copied()
    }

    pub fn route_action<R, E, A, M>(
        &self,
        regions: &mut [R],
        ctx: &mut A,
        req: &ActionRequest,
    ) -> Option<M>
    where
        R: Region<E, A, M>,
        E: ?Sized,
        A: ?Sized,
    {
        if let Some(owner) = self.owner_of(req.target_node) {
            return regions.get_mut(owner)?.action(ctx, req);
        }
        regions.iter_mut().find_map(|r| r.action(ctx, req))
    }
}

#[derive(Debug)]
pub struct BuiltTree {
    pub update: TreeUpdate,
    pub owners: NodeOwners,
}

pub struct TreeBuilder {
    root_id: NodeId,
    fallback_focus: NodeId,
    requested_focus: Option<NodeId>,
    priority_focus: Option<(FocusPriority, NodeId)>,
    toolkit_name: Option<String>,
    toolkit_version: Option<String>,
    nodes: Vec<(NodeId, Node)>,
    index: HashMap<NodeId, usize>,
    children: HashMap<NodeId, Vec<NodeId>>,
    owners: HashMap<NodeId, usize>,
    current_owner: Option<usize>,
}

impl TreeBuilder {
    pub fn new(root_id: NodeId, fallback_focus: NodeId) -> Self {
        Self {
            root_id,
            fallback_focus,
            requested_focus: None,
            priority_focus: None,
            toolkit_name: None,
            toolkit_version: None,
            nodes: Vec::new(),
            index: HashMap::new(),
            children: HashMap::new(),
            owners: HashMap::new(),
            current_owner: None,
        }
    }

    pub fn with_toolkit(mut self, name: impl Into<String>, version: impl Into<String>) -> Self {
        self.toolkit_name = Some(name.into());
        self.toolkit_version = Some(version.into());
        self
    }

    pub fn with_requested_focus(mut self, focus: Option<NodeId>) -> Self {
        self.requested_focus = focus;
        self
    }

    pub fn request_focus(&mut self, priority: FocusPriority, node: NodeId) {
        if self.priority_focus.is_none_or(|(cur, _)| priority >= cur) {
            self.priority_focus = Some((priority, node));
        }
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.index.contains_key(&id)
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.index.get(&id).map(|&idx| &self.nodes[idx].1)
    }

    pub fn push_node(&mut self, id: NodeId, node: Node) -> bool {
        if self.index.contains_key(&id) {
            return false;
        }
        let idx = self.nodes.len();
        self.nodes.push((id, node));
        self.index.insert(id, idx);
        if let Some(owner) = self.current_owner {
            self.owners.insert(id, owner);
        }
        true
    }

    pub fn add_child(&mut self, parent: NodeId, child: NodeId) {
        self.children.entry(parent).or_default().push(child);
    }

    pub fn push_child(&mut self, parent: NodeId, id: NodeId, node: Node) -> bool {
        if self.push_node(id, node) {
            self.add_child(parent, id);
            true
        } else {
            false
        }
    }

    pub fn emit_region(&mut self, owner: usize, emit: impl FnOnce(&mut Self)) {
        let prev = self.current_owner.replace(owner);
        emit(self);
        self.current_owner = prev;
    }

    pub fn emit_regions<R, E, A, M>(&mut self, regions: &[R], ctx: &E)
    where
        R: Region<E, A, M>,
        E: ?Sized,
        A: ?Sized,
    {
        for (owner, region) in regions.iter().enumerate() {
            self.emit_region(owner, |tree| region.emit(ctx, tree));
        }
    }

    pub fn finish(mut self, root_node: Node) -> BuiltTree {
        self.current_owner = None;
        self.push_node(self.root_id, root_node);
        for (parent_id, extra) in self.children {
            if let Some(&idx) = self.index.get(&parent_id) {
                let node = &mut self.nodes[idx].1;
                if node.children().is_empty() {
                    node.set_children(extra);
                } else {
                    let mut merged = node.children().to_vec();
                    merged.extend(extra);
                    node.set_children(merged);
                }
            }
        }
        let focus = self
            .priority_focus
            .map(|(_, id)| id)
            .or_else(|| self.requested_focus.filter(|id| self.index.contains_key(id)))
            .unwrap_or(self.fallback_focus);
        let mut tree = TreeInfo::new(self.root_id);
        tree.toolkit_name = self.toolkit_name;
        tree.toolkit_version = self.toolkit_version;
        BuiltTree {
            update: TreeUpdate {
                nodes: self.nodes,
                tree: Some(tree),
                tree_id: TreeId::ROOT,
                focus,
            },
            owners: NodeOwners {
                owners: self.owners,
            },
        }
    }
}

pub fn ak_rect(r: Rect) -> AkRect {
    AkRect::new(f64::from(r.x), f64::from(r.y), f64::from(r.max_x()), f64::from(r.max_y()))
}

pub fn rect_from_ak(r: AkRect) -> Rect {
    Rect::new(r.x0 as f32, r.y0 as f32, (r.x1 - r.x0) as f32, (r.y1 - r.y0) as f32)
}

pub fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

pub fn set_click_enabled(node: &mut Node, enabled: bool) {
    if enabled {
        node.add_action(Action::Click);
        node.add_action(Action::Focus);
    } else {
        node.set_disabled();
    }
}

pub fn action_button(label: impl Into<String>, bounds: Rect) -> Node {
    let mut btn = Node::new(Role::Button);
    btn.set_label(label);
    btn.set_bounds(ak_rect(bounds));
    btn.add_action(Action::Click);
    btn.add_action(Action::Focus);
    btn
}

pub fn labeled_button(author_id: impl Into<String>, label: impl Into<String>, bounds: Rect) -> Node {
    let mut btn = action_button(label, bounds);
    btn.set_author_id(author_id);
    btn
}

pub fn text_run_node(text: String, bounds: Rect) -> Node {
    let lengths: Vec<u8> = text.chars().map(|c| c.len_utf8() as u8).collect();
    let mut run = Node::new(Role::TextRun);
    run.set_value(text);
    run.set_character_lengths(lengths);
    run.set_bounds(ak_rect(bounds));
    run
}
