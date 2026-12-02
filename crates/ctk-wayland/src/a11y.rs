use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Rect, TreeUpdate,
};
use accesskit_unix::Adapter;

struct BridgeActivation {
    latest: Arc<Mutex<TreeUpdate>>,
    active: Arc<AtomicBool>,
    on_activate: Arc<dyn Fn() + Send + Sync>,
}

impl ActivationHandler for BridgeActivation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.active.store(true, Ordering::Release);
        (self.on_activate)();
        Some(self.latest.lock().unwrap().clone())
    }
}

struct BridgeAction {
    callback: Arc<dyn Fn(ActionRequest) + Send + Sync>,
}

impl ActionHandler for BridgeAction {
    fn do_action(&mut self, request: ActionRequest) {
        (self.callback)(request);
    }
}

struct BridgeDeactivation {
    active: Arc<AtomicBool>,
}

impl DeactivationHandler for BridgeDeactivation {
    fn deactivate_accessibility(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

pub struct AccessibilityBridge {
    adapter: Adapter,
    latest: Arc<Mutex<TreeUpdate>>,
    active: Arc<AtomicBool>,
}

impl AccessibilityBridge {
    pub fn new(
        initial: TreeUpdate,
        on_action: impl Fn(ActionRequest) + Send + Sync + 'static,
    ) -> Self {
        Self::new_lazy(initial, on_action, || {})
    }

    pub(crate) fn new_lazy(
        initial: TreeUpdate,
        on_action: impl Fn(ActionRequest) + Send + Sync + 'static,
        on_activate: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let latest = Arc::new(Mutex::new(initial));
        let active = Arc::new(AtomicBool::new(false));
        let adapter = Adapter::new(
            BridgeActivation {
                latest: Arc::clone(&latest),
                active: Arc::clone(&active),
                on_activate: Arc::new(on_activate),
            },
            BridgeAction {
                callback: Arc::new(on_action),
            },
            BridgeDeactivation {
                active: Arc::clone(&active),
            },
        );
        Self {
            adapter,
            latest,
            active,
        }
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn update_tree(&mut self, update: TreeUpdate) {
        if update.tree.is_some() {
            *self.latest.lock().unwrap() = update.clone();
        }
        self.adapter.update_if_active(|| update);
    }

    pub fn set_root_bounds(&mut self, width: f64, height: f64) {
        let bounds = Rect::new(0.0, 0.0, width.max(1.0), height.max(1.0));
        self.adapter.set_root_window_bounds(bounds, bounds);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }
}

impl ctk_runtime::platform::AccessibilityPlatform for AccessibilityBridge {
    fn is_active(&self) -> bool {
        AccessibilityBridge::is_active(self)
    }
    fn update_tree(&mut self, update: TreeUpdate) {
        AccessibilityBridge::update_tree(self, update);
    }
    fn set_root_bounds(&mut self, width: f64, height: f64) {
        AccessibilityBridge::set_root_bounds(self, width, height);
    }
    fn set_focused(&mut self, focused: bool) {
        AccessibilityBridge::set_focused(self, focused);
    }
}
