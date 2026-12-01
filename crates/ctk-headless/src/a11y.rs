use accesskit::{ActionRequest, Node, NodeId, TreeId, TreeInfo, TreeUpdate};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

struct AccessibilityShared {
    updates: Vec<TreeUpdate>,
    nodes: HashMap<NodeId, Node>,
    tree: Option<TreeInfo>,
    tree_id: TreeId,
    focus: NodeId,
    has_tree: bool,
    root_bounds: Option<[f64; 2]>,
    focused: bool,
    on_action: Option<Box<dyn Fn(ActionRequest) + Send + Sync>>,
}

impl Default for AccessibilityShared {
    fn default() -> Self {
        Self {
            updates: Vec::new(),
            nodes: HashMap::new(),
            tree: None,
            tree_id: TreeId::ROOT,
            focus: NodeId(0),
            has_tree: false,
            root_bounds: None,
            focused: false,
            on_action: None,
        }
    }
}

impl AccessibilityShared {
    fn apply_update(&mut self, update: TreeUpdate) {
        self.has_tree = true;
        if let Some(tree) = &update.tree {
            self.tree = Some(tree.clone());
        }
        self.tree_id = update.tree_id;
        self.focus = update.focus;
        for (id, node) in &update.nodes {
            self.nodes.insert(*id, node.clone());
        }
        if let Some(root) = self.tree.as_ref().map(|tree| tree.root) {
            if self.nodes.contains_key(&root) {
                let mut reachable = HashSet::with_capacity(self.nodes.len());
                let mut queue = VecDeque::new();
                reachable.insert(root);
                queue.push_back(root);
                while let Some(id) = queue.pop_front() {
                    if let Some(node) = self.nodes.get(&id) {
                        for &child in node.children() {
                            if reachable.insert(child) {
                                queue.push_back(child);
                            }
                        }
                    }
                }
                self.nodes.retain(|id, _| reachable.contains(id));
            }
        }
        self.updates.push(update);
    }

    fn materialized_tree(&self) -> Option<TreeUpdate> {
        if !self.has_tree {
            return None;
        }
        let mut nodes: Vec<(NodeId, Node)> = self
            .nodes
            .iter()
            .map(|(id, node)| (*id, node.clone()))
            .collect();
        nodes.sort_by_key(|(id, _)| id.0);
        Some(TreeUpdate {
            nodes,
            tree: self.tree.clone(),
            tree_id: self.tree_id,
            focus: self.focus,
        })
    }
}

#[derive(Clone, Default)]
pub struct HeadlessAccessibilityHandle {
    shared: Arc<Mutex<AccessibilityShared>>,
}

impl HeadlessAccessibilityHandle {
    pub fn bind(
        &self,
        initial: TreeUpdate,
        on_action: Box<dyn Fn(ActionRequest) + Send + Sync>,
    ) -> HeadlessAccessibility {
        {
            let mut guard = self.shared.lock().unwrap();
            guard.apply_update(initial);
            guard.on_action = Some(on_action);
        }
        HeadlessAccessibility {
            shared: self.shared.clone(),
        }
    }

    pub fn update_count(&self) -> usize {
        self.shared.lock().unwrap().updates.len()
    }

    pub fn latest_tree(&self) -> Option<TreeUpdate> {
        self.shared.lock().unwrap().materialized_tree()
    }

    pub fn updates(&self) -> Vec<TreeUpdate> {
        self.shared.lock().unwrap().updates.clone()
    }

    pub fn clear_updates(&self) {
        self.shared.lock().unwrap().updates.clear();
    }

    pub fn root_bounds(&self) -> Option<[f64; 2]> {
        self.shared.lock().unwrap().root_bounds
    }

    pub fn focused(&self) -> bool {
        self.shared.lock().unwrap().focused
    }

    pub fn send_action(&self, request: ActionRequest) -> bool {
        let guard = self.shared.lock().unwrap();
        if let Some(callback) = &guard.on_action {
            callback(request);
            true
        } else {
            false
        }
    }
}

pub struct HeadlessAccessibility {
    shared: Arc<Mutex<AccessibilityShared>>,
}

impl HeadlessAccessibility {
    pub fn update_tree(&mut self, update: TreeUpdate) {
        self.shared.lock().unwrap().apply_update(update);
    }

    pub fn set_root_bounds(&mut self, width: f64, height: f64) {
        self.shared.lock().unwrap().root_bounds = Some([width, height]);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.shared.lock().unwrap().focused = focused;
    }
}
