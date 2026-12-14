use std::collections::HashMap;
use std::hash::Hash;
use std::num::NonZeroU64;

use accesskit::{
    Action, ActionData, ActionRequest, Live, Node, NodeId, Orientation, Rect as AkRect, Role, Toggled, TreeId,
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

    pub(crate) fn emits(&self, owner: &K) -> bool where K: PartialEq {
        self.owners.values().any(|emitter| emitter == owner)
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

    pub fn finish_update(self, root_node: Node) -> TreeUpdate { self.finish(root_node).update }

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
        number_set_items(&mut self.nodes, &self.index);
        imply_live_regions(&mut self.nodes);
        let focus = self
            .priority_focus
            .map(|(_, id)| id)
            .or_else(|| [self.requested_focus, Some(self.fallback_focus)].into_iter().flatten().find(|id| self.index.contains_key(id)))
            .unwrap_or(self.root_id);
        debug_assert_eq!(unreachable_nodes(&self.nodes, self.root_id), [], "accessibility nodes unreachable from the root");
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

fn set_item_roles(container: Role) -> &'static [Role] {
    match container {
        Role::List => &[Role::ListItem],
        Role::ListBox => &[Role::ListBoxOption],
        Role::Menu | Role::MenuBar => &[Role::MenuItem, Role::MenuItemCheckBox, Role::MenuItemRadio],
        Role::TabList => &[Role::Tab],
        Role::RadioGroup => &[Role::RadioButton],
        Role::Grid => &[Role::Cell],
        Role::Tree => &[Role::TreeItem],
        _ => &[],
    }
}

fn number_set_items(nodes: &mut [(NodeId, Node)], index: &HashMap<NodeId, usize>) {
    for container in 0..nodes.len() {
        let roles = set_item_roles(nodes[container].1.role());
        if roles.is_empty() { continue; }
        let items: Vec<usize> = nodes[container].1.children().iter()
            .filter_map(|child| index.get(child).copied())
            .filter(|&item| roles.contains(&nodes[item].1.role()))
            .collect();
        if items.is_empty() { continue; }
        if nodes[container].1.size_of_set().is_none() {
            nodes[container].1.set_size_of_set(items.len());
        }
        for (position, &item) in items.iter().enumerate() {
            if nodes[item].1.position_in_set().is_none() {
                nodes[item].1.set_position_in_set(position);
            }
        }
    }
}

fn imply_live_regions(nodes: &mut [(NodeId, Node)]) {
    for (_, node) in nodes {
        let implied = match node.role() {
            Role::Status => Live::Polite,
            Role::Alert => Live::Assertive,
            _ => continue,
        };
        if node.live().is_none() {
            node.set_live(implied);
        }
    }
}

pub fn hide_beneath(update: &mut TreeUpdate, cover: NodeId) {
    let Some(root) = update.tree.as_ref().map(|tree| tree.root) else { return };
    let parents: HashMap<NodeId, NodeId> = update.nodes.iter().flat_map(|(id, node)| node.children().iter().map(move |child| (*child, *id))).collect();
    if !parents.contains_key(&cover) { return; }
    let mut child = cover;
    while let Some(&parent) = parents.get(&child) {
        if let Some((_, node)) = update.nodes.iter_mut().find(|(id, _)| *id == parent) {
            let above = node.children().iter().position(|id| *id == child).map_or_else(Vec::new, |at| node.children()[at..].to_vec());
            node.set_children(above);
        }
        if parent == root { break; }
        child = parent;
    }
    let hidden: std::collections::HashSet<_> = unreachable_nodes(&update.nodes, root).into_iter().collect();
    update.nodes.retain(|(id, _)| !hidden.contains(id));
    if hidden.contains(&update.focus) { update.focus = cover; }
}

fn unreachable_nodes(nodes: &[(NodeId, Node)], root: NodeId) -> Vec<NodeId> {
    let index: HashMap<_, _> = nodes.iter().map(|(id, node)| (*id, node)).collect();
    let (mut seen, mut stack) = (std::collections::HashSet::from([root]), vec![root]);
    while let Some(id) = stack.pop() {
        stack.extend(index.get(&id).map_or(&[][..], |node| node.children()).iter().filter(|child| seen.insert(**child)));
    }
    nodes.iter().map(|(id, _)| *id).filter(|id| !seen.contains(id)).collect()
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
        node.remove_action(Action::Click);
        node.remove_action(Action::Focus);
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

pub fn splitter_node(author_id: impl Into<String>, bounds: Rect, separates_columns: bool) -> Node {
    let mut node = focusable_node(Role::Splitter, author_id, "", bounds);
    node.set_orientation(if separates_columns { Orientation::Vertical } else { Orientation::Horizontal });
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

pub fn text_run_id(input: NodeId) -> NodeId { keyed_node(input.0, "text-run") }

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

impl SliderA11ySpec<'_> {
    pub fn bounds(&self) -> Rect {
        if self.track.is_empty() { return self.hit_rect; }
        let height = self.track.height.max(16.0);
        Rect::new(self.track.x, self.track.y + (self.track.height - height) * 0.5, self.track.width, height)
    }
}

pub fn slider_node(spec: &SliderA11ySpec<'_>) -> Node {
    let mut slider = Node::new(Role::Slider);
    slider.set_author_id(spec.author_id);
    slider.set_label(spec.label);
    slider.set_bounds(ak_rect(spec.bounds()));
    slider.set_numeric_value(spec.value);
    slider.set_min_numeric_value(spec.min);
    slider.set_max_numeric_value(spec.max);
    slider.set_numeric_value_step(spec.step);
    slider.set_orientation(if spec.track.height > spec.track.width { Orientation::Vertical } else { Orientation::Horizontal });
    for act in [Action::SetValue, Action::Increment, Action::Decrement, Action::Focus] {
        slider.add_action(act);
    }
    slider
}

pub fn value_input_node(author_id: impl Into<String>, label: impl Into<String>, value: impl Into<String>, bounds: Rect, enabled: bool) -> Node {
    let mut input = labeled_node(Role::TextInput, author_id, label, Some(bounds));
    input.set_value(value);
    if enabled { input.add_action(Action::SetValue); input.add_action(Action::Focus); } else { input.set_disabled(); }
    input
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderAction {
    Set(f64),
    Step(i8),
}

impl SliderAction {
    pub fn from_request(request: &ActionRequest) -> Option<Self> {
        match (request.action, request.data.as_ref()) {
            (Action::SetValue, Some(ActionData::NumericValue(value))) if value.is_finite() => Some(Self::Set(*value)),
            (Action::Increment, None) => Some(Self::Step(1)),
            (Action::Decrement, None) => Some(Self::Step(-1)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a3_set_items_are_numbered_and_sliders_report_their_orientation() {
        let mut tree = TreeBuilder::<usize>::new(NodeId(1), NodeId(1));
        tree.push_child(NodeId(1), NodeId(2), Node::new(Role::List));
        for (id, role) in [(3, Role::ListItem), (4, Role::Label), (5, Role::ListItem), (6, Role::ListItem)] {
            tree.push_child(NodeId(2), NodeId(id), Node::new(role));
        }
        let mut explicit = Node::new(Role::Tab);
        explicit.set_position_in_set(4);
        let mut tabs = Node::new(Role::TabList);
        tabs.set_size_of_set(9);
        tree.push_child(NodeId(1), NodeId(7), tabs);
        tree.push_child(NodeId(7), NodeId(8), explicit);
        let spec = |track: Rect| SliderA11ySpec { author_id: "size", label: "Size", hit_rect: track, track, value: 1.0, min: 0.0, max: 2.0, step: 1.0 };
        tree.push_child(NodeId(1), NodeId(9), slider_node(&spec(Rect::new(0.0, 0.0, 120.0, 8.0))));
        tree.push_child(NodeId(1), NodeId(10), slider_node(&spec(Rect::new(0.0, 0.0, 8.0, 120.0))));
        let update = tree.finish_update(Node::new(Role::Window));
        let node = |id: u64| &update.nodes.iter().find(|(node, _)| node.0 == id).unwrap().1;
        let position = |id: u64| node(id).position_in_set();
        assert_eq!(node(2).size_of_set(), Some(3), "the container carries the set size");
        assert_eq!([position(3), position(5), position(6)], [Some(0), Some(1), Some(2)], "positions are zero-based");
        assert_eq!(position(4), None, "only the container's item roles count");
        assert_eq!((position(8), node(7).size_of_set()), (Some(4), Some(9)), "a component's own numbering wins");
        assert_eq!((node(9).orientation(), node(10).orientation()), (Some(Orientation::Horizontal), Some(Orientation::Vertical)));
    }

    #[test]
    fn a8_status_and_alert_nodes_are_live_regions_unless_the_component_says_otherwise() {
        let mut tree = TreeBuilder::<usize>::new(NodeId(1), NodeId(1));
        tree.push_child(NodeId(1), NodeId(2), labeled_node(Role::Status, "canvas-notice", "Saved", None));
        tree.push_child(NodeId(1), NodeId(3), labeled_node(Role::Alert, "error", "Disk full", None));
        let mut quiet = labeled_node(Role::Status, "readout", "100%", None);
        quiet.set_live(Live::Off);
        tree.push_child(NodeId(1), NodeId(4), quiet);
        tree.push_child(NodeId(1), NodeId(5), labeled_node(Role::Label, "caption", "Size", None));
        let update = tree.finish_update(Node::new(Role::Window));
        let live = |id: u64| update.nodes.iter().find(|(node, _)| node.0 == id).unwrap().1.live();
        assert_eq!([live(2), live(3), live(4), live(5)], [Some(Live::Polite), Some(Live::Assertive), Some(Live::Off), None]);
    }
}
