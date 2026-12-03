use std::collections::HashMap;
use std::hash::Hash;
use std::num::NonZeroU64;

use accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Rect as AkRect, Role, Toggled, TreeId,
    TreeInfo, TreeUpdate,
};
use ctk_scene::Rect;

use crate::tree::WidgetId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FocusPriority(pub u8);

impl FocusPriority {
    pub const SEARCH: Self = Self(1);
    pub const INLINE_EDIT: Self = Self(2);
    pub const POPUP: Self = Self(3);
    pub const MODAL: Self = Self(4);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NodeOwners<K = usize> {
    owners: HashMap<NodeId, K>,
}

impl<K> Default for NodeOwners<K> {
    fn default() -> Self {
        Self {
            owners: HashMap::new(),
        }
    }
}

impl<K: Clone> NodeOwners<K> {
    pub(crate) fn owner_of(&self, node: NodeId) -> Option<K> {
        self.owners.get(&node).cloned()
    }
}

#[derive(Debug)]
pub(crate) struct BuiltTree<K = usize> {
    pub(crate) update: TreeUpdate,
    pub(crate) owners: NodeOwners<K>,
}

pub struct TreeBuilder<K = usize> {
    root_id: NodeId,
    fallback_focus: NodeId,
    requested_focus: Option<NodeId>,
    priority_focus: Option<(FocusPriority, NodeId)>,
    toolkit_name: Option<String>,
    toolkit_version: Option<String>,
    nodes: Vec<(NodeId, Node)>,
    index: HashMap<NodeId, usize>,
    children: HashMap<NodeId, Vec<NodeId>>,
    owners: HashMap<NodeId, K>,
    current_owner: Option<K>,
    deferred: Vec<(K, Option<NodeId>, NodeId, Node)>,
}

impl<K: Clone> TreeBuilder<K> {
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
            deferred: Vec::new(),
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
        if let Some(owner) = self.current_owner.clone() {
            self.owners.insert(id, owner);
        }
        true
    }

    fn add_child(&mut self, parent: NodeId, child: NodeId) {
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

    fn push_under(&mut self, parent: Option<NodeId>, id: NodeId, node: Node) {
        match parent {
            Some(parent) => self.push_child(parent, id, node),
            None => self.push_node(id, node),
        };
    }

    /// Holds an owned node until [`Self::emit_deferred`] places it; unplaced nodes are emitted
    /// after their component's own nodes.
    pub fn defer(&mut self, owner: K, parent: Option<NodeId>, id: NodeId, node: Node) {
        self.deferred.push((owner, parent, id, node));
    }

    /// Emits the deferred nodes of `owner` here, in declaration order.
    pub fn emit_deferred(&mut self, owner: &K)
    where
        K: PartialEq,
    {
        let (placed, kept) = std::mem::take(&mut self.deferred).into_iter().partition(|(o, ..)| o == owner);
        self.deferred = kept;
        self.emit_all(placed);
    }

    pub(crate) fn flush_deferred(&mut self) {
        let pending = std::mem::take(&mut self.deferred);
        self.emit_all(pending);
    }

    fn emit_all(&mut self, nodes: Vec<(K, Option<NodeId>, NodeId, Node)>) {
        for (owner, parent, id, node) in nodes {
            self.emit_keyed(owner, |t| t.push_under(parent, id, node));
        }
    }

    pub fn emit_keyed(&mut self, owner: K, emit: impl FnOnce(&mut Self)) {
        let prev = self.current_owner.replace(owner);
        emit(self);
        self.current_owner = prev;
    }

    pub(crate) fn finish(mut self, root_node: Node) -> BuiltTree<K> {
        self.flush_deferred();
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

pub fn viewport_ak_rect(vp: [f32; 2]) -> AkRect {
    AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1]))
}

pub fn index_in_range(node: NodeId, base: u64, len: u64) -> Option<usize> {
    (base..base.saturating_add(len)).contains(&node.0).then(|| (node.0 - base) as usize)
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

pub fn labeled_node(role: Role, author_id: impl Into<String>, label: impl Into<String>, bounds: Option<Rect>) -> Node {
    let mut node = Node::new(role);
    let author = author_id.into();
    if !author.is_empty() { node.set_author_id(author); }
    let label = label.into();
    if !label.is_empty() { node.set_label(label); }
    if let Some(r) = bounds { node.set_bounds(ak_rect(r)); }
    node
}

pub fn focusable_node(role: Role, author_id: impl Into<String>, label: impl Into<String>, bounds: Rect) -> Node {
    let mut node = labeled_node(role, author_id, label, Some(bounds));
    node.add_action(Action::Focus);
    node
}

pub fn container_node(role: Role, author_id: impl Into<String>, label: impl Into<String>, bounds: AkRect, children: Vec<NodeId>) -> Node {
    let mut node = labeled_node(role, author_id, label, None);
    node.set_bounds(bounds);
    node.set_children(children);
    node
}

pub fn toggle_button(author_id: impl Into<String>, label: impl Into<String>, bounds: Rect, on: bool, enabled: bool) -> Node {
    let mut node = labeled_node(Role::Button, author_id, label, Some(bounds));
    node.set_toggled(toggled(on));
    set_click_enabled(&mut node, enabled);
    node
}

pub fn slugify_camel(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len() + 4);
    for (idx, ch) in raw.char_indices() {
        if idx > 0 && ch.is_uppercase() { slug.push('_'); }
        slug.push(ch.to_ascii_lowercase());
    }
    slug
}

pub fn slugify_kebab(prefix: &str, text: &str) -> String {
    let mut slug = String::with_capacity(prefix.len() + text.len());
    slug.push_str(prefix);
    let start = slug.len();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() { slug.push(lower); }
        } else if slug.len() > start && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.len() > start && slug.ends_with('-') { slug.pop(); }
    slug
}

pub fn action_button(label: impl Into<String>, bounds: Rect) -> Node {
    let mut btn = labeled_node(Role::Button, "", label, Some(bounds));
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

pub fn keyed_node(base: u64, key: impl Hash) -> NodeId {
    let base = NonZeroU64::new(base).unwrap_or(NonZeroU64::MIN);
    WidgetId::keyed(WidgetId::from_raw(base), key).to_accesskit()
}

pub fn union_non_empty(acc: Rect, rect: Rect) -> Rect {
    if acc.is_empty() { rect } else { acc.union(rect) }
}

pub fn labeled_tab(author_id: impl Into<String>, label: impl Into<String>, bounds: AkRect) -> Node {
    let mut tab = Node::new(Role::Tab);
    tab.set_author_id(author_id);
    tab.set_label(label);
    tab.set_bounds(bounds);
    tab.add_action(Action::Click);
    tab.add_action(Action::Focus);
    tab
}

pub fn label_node(author_id: impl Into<String>, text: impl Into<String>, bounds: Rect) -> Node {
    let text = text.into();
    let mut node = Node::new(Role::Label);
    node.set_author_id(author_id);
    node.set_value(text.clone());
    node.set_label(text);
    node.set_bounds(ak_rect(bounds));
    node
}

pub struct SliderA11ySpec<'a> {
    pub author_id: &'a str,
    pub label: &'a str,
    pub hit_rect: Rect,
    pub track: Rect,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

pub fn slider_node(spec: &SliderA11ySpec<'_>) -> Node {
    let track_h = spec.track.height.max(16.0);
    let bounds = if spec.track.is_empty() {
        spec.hit_rect
    } else {
        Rect::new(spec.track.x, spec.track.y + (spec.track.height - track_h) * 0.5, spec.track.width, track_h)
    };
    let mut slider = Node::new(Role::Slider);
    slider.set_author_id(spec.author_id);
    slider.set_label(spec.label);
    slider.set_bounds(ak_rect(bounds));
    slider.set_numeric_value(spec.value);
    slider.set_min_numeric_value(spec.min);
    slider.set_max_numeric_value(spec.max);
    slider.set_numeric_value_step(spec.step.max(0.01));
    for act in [Action::SetValue, Action::Increment, Action::Decrement, Action::Focus] {
        slider.add_action(act);
    }
    slider
}

pub fn slider_input_node(author_id: impl Into<String>, label: &str, formatted_value: impl Into<String>, hit_rect: Rect) -> Node {
    let readout_w = 68.0_f32.min(hit_rect.width);
    let readout_h = (hit_rect.height * 0.5).max(16.0).min(hit_rect.height);
    let mut input = Node::new(Role::TextInput);
    input.set_author_id(author_id);
    input.set_label(format!("Edit {label}"));
    input.set_value(formatted_value);
    input.set_bounds(ak_rect(Rect::new(hit_rect.max_x() - readout_w, hit_rect.y, readout_w, readout_h)));
    input.add_action(Action::SetValue);
    input.add_action(Action::Focus);
    input
}

pub fn parse_scaled_number(text: &str, scale: f64, min: f32, max: f32) -> Option<f32> {
    let end = text.char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .map_or(text.len(), |(idx, _)| idx);
    let v = text[..end].parse::<f64>().ok()?;
    let unscaled = if scale.abs() > 1e-9 { v / scale } else { v };
    Some((unscaled as f32).clamp(min, max))
}

pub fn resolve_slider_action(
    req: &ActionRequest, live: f32, min: f32, max: f32, resolve_position: impl FnOnce(f32) -> f32,
) -> Option<f32> {
    match req.action {
        Action::SetValue => match req.data.as_ref()? {
            ActionData::NumericValue(v) => Some((*v as f32).clamp(min, max)),
            _ => None,
        },
        Action::Increment => Some(resolve_position(((live - min) / (max - min).max(1e-6) + 0.05).clamp(0.0, 1.0))),
        Action::Decrement => Some(resolve_position(((live - min) / (max - min).max(1e-6) - 0.05).clamp(0.0, 1.0))),
        _ => None,
    }
}
