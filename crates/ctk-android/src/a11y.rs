use accesskit::{Affine, Node, NodeId, TreeUpdate};
use accesskit_android::{Adapter, PlatformAction, QueuedEvents};
use ctk_runtime::platform::{AccessibilityAction, AccessibilityActivated};
use ctk_runtime::shell::{AccessibilityActions, AccessibilitySource};

pub(crate) struct AccessibilityState {
    adapter: Adapter,
    source: AccessibilitySource,
    actions: AccessibilityActions,
    density: f64,
    root: Option<(NodeId, Node)>,
    pending: Vec<QueuedEvents>,
}

impl AccessibilityState {
    pub(crate) fn new(initial: TreeUpdate, action: AccessibilityAction, activated: AccessibilityActivated, density: f64) -> Self {
        let mut state = Self {
            adapter: Adapter::default(),
            source: AccessibilitySource::new(initial.clone(), activated),
            actions: AccessibilityActions::new(action),
            density: physical_density(density),
            root: None,
            pending: Vec::new(),
        };
        let initial = state.scaled(initial);
        state.source.record(&initial);
        state
    }

    pub(crate) fn source(&self) -> AccessibilitySource {
        self.source.clone()
    }

    fn scaled(&mut self, mut update: TreeUpdate) -> TreeUpdate {
        let Some(root) = update.tree.as_ref().map(|tree| tree.root).or(self.root.as_ref().map(|(id, _)| *id)) else {
            return update;
        };
        match update.nodes.iter_mut().find(|(id, _)| *id == root) {
            Some((_, node)) => {
                node.set_transform(Affine::scale(self.density));
                self.root = Some((root, node.clone()));
            }
            None => {
                if let Some((id, node)) = self.root.as_mut().filter(|(_, node)| node.transform() != Some(&Affine::scale(self.density))) {
                    node.set_transform(Affine::scale(self.density));
                    update.nodes.push((*id, node.clone()));
                }
            }
        }
        update
    }

    fn prepare(&mut self, update: TreeUpdate, density: f64) -> TreeUpdate {
        self.density = physical_density(density);
        self.scaled(update)
    }

    pub(crate) fn update(&mut self, update: TreeUpdate, density: f64) -> bool {
        let update = self.prepare(update, density);
        self.source.record(&update);
        let Some(events) = self.adapter.update_if_active(|| update) else { return false };
        self.pending.push(events);
        true
    }

    pub(crate) fn take_events(&mut self) -> Vec<QueuedEvents> {
        std::mem::take(&mut self.pending)
    }

    pub(crate) fn hover(&mut self, action: i32, x: f32, y: f32) -> Option<QueuedEvents> {
        self.adapter.on_hover_event(&mut self.source, action, x, y)
    }

    pub(crate) fn perform(&mut self, virtual_view_id: i32, action: &PlatformAction) -> Option<QueuedEvents> {
        self.adapter.perform_action(&mut self.actions, virtual_view_id, action)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn node_info<'local>(&mut self, env: &mut jni::JNIEnv<'local>, host: &jni::objects::JObject, virtual_view_id: i32) -> jni::objects::JObject<'local> {
        self.adapter.create_accessibility_node_info(&mut self.source, env, host, virtual_view_id)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn find_focus<'local>(&mut self, env: &mut jni::JNIEnv<'local>, host: &jni::objects::JObject, focus_type: i32) -> jni::objects::JObject<'local> {
        self.adapter.find_focus(&mut self.source, env, host, focus_type)
    }
}

fn physical_density(density: f64) -> f64 {
    if density.is_finite() && density > 0.0 { density } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::AccessibilityState;
    use accesskit::{Action, ActivationHandler, Node, NodeId, Point, Rect, Role, TreeId, TreeInfo, TreeUpdate};
    use accesskit_consumer::{FullNodeId, NodeRef, Tree, TreeChangeHandler, common_filter};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const HOVER_ENTER: i32 = 9;

    struct Unobserved;

    impl TreeChangeHandler for Unobserved {
        fn node_added(&mut self, _: &NodeRef) {}
        fn node_updated(&mut self, _: &NodeRef, _: &NodeRef) {}
        fn focus_moved(&mut self, _: Option<&NodeRef>, _: Option<&NodeRef>) {}
        fn node_removed(&mut self, _: &NodeRef) {}
    }

    fn tree(brush_label: &str) -> TreeUpdate {
        let mut window = Node::new(Role::Window);
        window.set_bounds(Rect::new(0.0, 0.0, 400.0, 300.0));
        window.set_children(vec![NodeId(2)]);
        let mut brush = Node::new(Role::Button);
        brush.set_bounds(Rect::new(10.0, 10.0, 110.0, 50.0));
        brush.set_label(brush_label);
        brush.add_action(Action::Click);
        TreeUpdate { nodes: vec![(NodeId(1), window), (NodeId(2), brush)], tree: Some(TreeInfo::new(NodeId(1))), tree_id: TreeId::ROOT, focus: NodeId(1) }
    }

    fn virtual_view_at(platform: &Tree, x: f64, y: f64) -> Option<NodeId> {
        let root = platform.state().root();
        let node = root.node_at_point(root.transform().inverse() * Point::new(x, y), &common_filter)?;
        let id: FullNodeId = node.id();
        platform.state().locate_node(id).map(|(local, _)| local)
    }

    #[test]
    fn a13_a_tree_update_becomes_android_virtual_views_at_physical_pixels() {
        let activations = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&activations);
        let mut state = AccessibilityState::new(tree("Brush"), Box::new(|_| {}), Box::new(move || { counted.fetch_add(1, Ordering::SeqCst); }), 2.0);
        assert!(!state.source().is_active());
        assert!(!state.update(tree("Pen"), 2.0), "an inactive adapter queues nothing");

        state.hover(HOVER_ENTER, 30.0, 30.0);
        assert!(state.source().is_active(), "touch exploration activates the adapter");
        assert_eq!(activations.load(Ordering::SeqCst), 1);

        let mut platform = Tree::new(state.source.clone().request_initial_tree().unwrap(), true);
        assert_eq!(virtual_view_at(&platform, 150.0, 80.0), Some(NodeId(2)), "physical (150, 80) is logical (75, 40) on the button");
        assert_eq!(virtual_view_at(&platform, 300.0, 200.0), Some(NodeId(1)));

        let unchanged = TreeUpdate { nodes: Vec::new(), tree: None, tree_id: TreeId::ROOT, focus: NodeId(1) };
        platform.update_and_process_changes(state.prepare(unchanged, 1.0), &mut Unobserved);
        assert_eq!(virtual_view_at(&platform, 60.0, 30.0), Some(NodeId(2)), "a density change rescales the unchanged tree");
        assert_eq!(virtual_view_at(&platform, 150.0, 80.0), Some(NodeId(1)));

        assert!(state.update(tree("Pencil"), 1.0), "a renamed button raises a content change");
        assert_eq!(state.take_events().len(), 1);
        assert!(state.take_events().is_empty());
    }
}
