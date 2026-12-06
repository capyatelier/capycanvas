use accesskit::{ActionRequest, Rect, TreeUpdate};
use accesskit_unix::Adapter;
use ctk_runtime::shell::{AccessibilityActions, AccessibilitySource};

pub struct AccessibilityBridge {
    adapter: Adapter,
    source: AccessibilitySource,
}

impl AccessibilityBridge {
    pub fn new(
        initial: TreeUpdate,
        on_action: impl Fn(ActionRequest) + Send + Sync + 'static,
    ) -> Self {
        Self::new_lazy(initial, Box::new(on_action), Box::new(|| {}))
    }

    pub(crate) fn new_lazy(
        initial: TreeUpdate,
        on_action: ctk_runtime::platform::AccessibilityAction,
        on_activate: ctk_runtime::platform::AccessibilityActivated,
    ) -> Self {
        let source = AccessibilitySource::new(initial, on_activate);
        let adapter = Adapter::new(source.clone(), AccessibilityActions::new(on_action), source.clone());
        Self { adapter, source }
    }

    pub fn update_tree(&mut self, update: TreeUpdate) {
        self.source.record(&update);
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
        self.source.is_active()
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
