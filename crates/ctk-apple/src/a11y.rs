use accesskit::TreeUpdate;
use std::sync::Mutex;

#[derive(Default)]
struct Pending {
    updates: Vec<TreeUpdate>,
    focused: Option<bool>,
    scheduled: bool,
}

#[derive(Default)]
pub(crate) struct MainQueue(Mutex<Pending>);

impl MainQueue {
    fn push(&self, apply: impl FnOnce(&mut Pending)) -> bool {
        let mut pending = self.0.lock().unwrap();
        apply(&mut pending);
        !std::mem::replace(&mut pending.scheduled, true)
    }

    pub(crate) fn push_update(&self, update: TreeUpdate) -> bool {
        self.push(|pending| pending.updates.push(update))
    }

    pub(crate) fn push_focus(&self, focused: bool) -> bool {
        self.push(|pending| pending.focused = Some(focused))
    }

    pub(crate) fn drain(&self) -> (Vec<TreeUpdate>, Option<bool>) {
        let mut pending = self.0.lock().unwrap();
        pending.scheduled = false;
        (std::mem::take(&mut pending.updates), pending.focused.take())
    }
}

#[cfg(target_vendor = "apple")]
pub(crate) use platform::AppleAccessibility;

#[cfg(target_vendor = "apple")]
mod platform {
    use super::MainQueue;
    use accesskit::TreeUpdate;
    use ctk_runtime::platform::{AccessibilityAction, AccessibilityActivated, AccessibilityPlatform};
    use ctk_runtime::shell::{AccessibilityActions, AccessibilitySource};
    use dispatch2::DispatchQueue;
    use std::cell::RefCell;
    use std::sync::Arc;

    #[cfg(target_os = "macos")]
    type Adapter = accesskit_macos::SubclassingAdapter;
    #[cfg(target_os = "ios")]
    type Adapter = accesskit_ios::SubclassingAdapter;

    thread_local! {
        static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    }

    fn install(source: AccessibilitySource, actions: AccessibilityActions) {
        let Some(view) = crate::shell::accessibility_view() else { return };
        #[cfg(target_os = "macos")]
        let adapter = unsafe { Adapter::new(view, source, actions) };
        #[cfg(target_os = "ios")]
        let adapter = unsafe { Adapter::new(view, source.clone(), actions, source) };
        ADAPTER.with(|slot| *slot.borrow_mut() = Some(adapter));
    }

    fn drain(queue: &MainQueue) {
        let (updates, focused) = queue.drain();
        let events = ADAPTER.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(adapter) = slot.as_mut() else { return Vec::new() };
            #[cfg(target_os = "macos")]
            let focus = focused.and_then(|focused| adapter.update_view_focus_state(focused));
            #[cfg(target_os = "ios")]
            let focus = focused.and(None);
            updates.into_iter().filter_map(|update| adapter.update_if_active(|| update)).chain(focus).collect()
        });
        for queued in events {
            queued.raise();
        }
    }

    pub(crate) struct AppleAccessibility {
        source: AccessibilitySource,
        queue: Arc<MainQueue>,
    }

    impl AppleAccessibility {
        pub(crate) fn new(initial: TreeUpdate, action: AccessibilityAction, activated: AccessibilityActivated) -> Self {
            let source = AccessibilitySource::new(initial, activated);
            let installing = source.clone();
            let actions = AccessibilityActions::new(action);
            DispatchQueue::main().exec_async(move || install(installing, actions));
            Self { source, queue: Arc::default() }
        }

        fn schedule(&self, needed: bool) {
            if needed {
                let queue = Arc::clone(&self.queue);
                DispatchQueue::main().exec_async(move || drain(&queue));
            }
        }
    }

    impl AccessibilityPlatform for AppleAccessibility {
        fn is_active(&self) -> bool {
            self.source.is_active()
        }

        fn update_tree(&mut self, update: TreeUpdate) {
            self.source.record(&update);
            self.schedule(self.queue.push_update(update));
        }

        fn set_root_bounds(&mut self, _width: f64, _height: f64) {}

        fn set_focused(&mut self, focused: bool) {
            self.schedule(self.queue.push_focus(focused));
        }
    }

    impl Drop for AppleAccessibility {
        fn drop(&mut self) {
            DispatchQueue::main().exec_async(|| ADAPTER.with(|slot| drop(slot.borrow_mut().take())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MainQueue;
    use accesskit::{ActivationHandler, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
    use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler, common_filter};
    use ctk_runtime::shell::AccessibilitySource;
    use std::sync::Arc;

    struct Unobserved;

    impl TreeChangeHandler for Unobserved {
        fn node_added(&mut self, _: &NodeRef) {}
        fn node_updated(&mut self, _: &NodeRef, _: &NodeRef) {}
        fn focus_moved(&mut self, _: Option<&NodeRef>, _: Option<&NodeRef>) {}
        fn node_removed(&mut self, _: &NodeRef) {}
    }

    fn labelled(role: Role, label: &str, children: &[u64]) -> Node {
        let mut node = Node::new(role);
        node.set_label(label);
        node.set_children(children.iter().copied().map(NodeId).collect::<Vec<_>>());
        node
    }

    fn update(nodes: Vec<(u64, Node)>, full: bool, focus: u64) -> TreeUpdate {
        TreeUpdate { nodes: nodes.into_iter().map(|(id, node)| (NodeId(id), node)).collect(), tree: full.then(|| TreeInfo::new(NodeId(1))), tree_id: TreeId::ROOT, focus: NodeId(focus) }
    }

    fn exposed(platform: &Tree) -> Vec<String> {
        platform.state().root().filtered_children(common_filter).map(|node| node.label().unwrap_or_default()).collect()
    }

    #[test]
    fn a14_tree_updates_from_the_ui_thread_reach_the_apple_adapter_in_order_as_its_element_set() {
        let initial = update(vec![(1, labelled(Role::Window, "Capy Canvas", &[2, 3])), (2, labelled(Role::Button, "Brush", &[])), (3, labelled(Role::Button, "Eraser", &[]))], true, 1);
        let mut source = AccessibilitySource::new(initial, Box::new(|| {}));
        let queue = Arc::new(MainQueue::default());
        let from_ui = Arc::clone(&queue);
        let scheduled = std::thread::spawn(move || {
            [
                from_ui.push_update(update(vec![(2, labelled(Role::Button, "Pen", &[]))], false, 2)),
                from_ui.push_update(update(vec![(1, labelled(Role::Window, "Capy Canvas", &[3, 2, 4])), (4, labelled(Role::Slider, "Size", &[]))], false, 4)),
                from_ui.push_focus(true),
            ]
        }).join().unwrap();
        assert_eq!(scheduled, [true, false, false], "one main-thread drain serves every update queued before it runs");

        let mut platform = Tree::new(source.request_initial_tree().unwrap(), true);
        assert!(source.is_active());
        assert_eq!(exposed(&platform), ["Brush", "Eraser"]);
        let (updates, focused) = queue.drain();
        assert_eq!((updates.len(), focused), (2, Some(true)));
        for update in updates {
            platform.update_and_process_changes(update, &mut Unobserved);
        }
        assert_eq!(exposed(&platform), ["Eraser", "Pen", "Size"]);
        assert_eq!(platform.state().focus().and_then(|node| node.label()), Some("Size".into()));
        assert!(queue.push_update(update(Vec::new(), false, 4)), "after a drain the next update schedules again");
    }
}
