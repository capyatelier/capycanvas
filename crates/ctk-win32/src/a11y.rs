use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Role, TreeUpdate};
use accesskit_windows::{
    Adapter, HWND as AkHwnd, LPARAM as AkLparam, LRESULT as AkLresult, WPARAM as AkWparam,
};
use ctk_runtime::platform::AccessibilityPlatform;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::protocol::apply_dpi_scale_to_tree_update;

pub(crate) const WM_APP_A11Y: u32 = WM_APP + 2;

pub(crate) enum A11yMsg {
    UpdateTree(TreeUpdate),
    SetFocused(bool),
}

type ActionCallback = Arc<dyn Fn(ActionRequest) + Send + Sync>;

pub(crate) struct Win32A11yHub {
    hwnd: AtomicUsize,
    scale_bits: AtomicU64,
    active: AtomicBool,
    latest: Mutex<Option<TreeUpdate>>,
    root_id: Mutex<Option<NodeId>>,
    root_node: Mutex<Option<Node>>,
    on_action: Mutex<Option<ActionCallback>>,
    on_activate: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    tx: Mutex<Option<mpsc::Sender<A11yMsg>>>,
}

impl Default for Win32A11yHub {
    fn default() -> Self {
        Self {
            hwnd: AtomicUsize::new(0),
            scale_bits: AtomicU64::new(1.0f64.to_bits()),
            active: AtomicBool::new(false),
            latest: Mutex::new(None),
            root_id: Mutex::new(None),
            root_node: Mutex::new(None),
            on_action: Mutex::new(None),
            on_activate: Mutex::new(None),
            tx: Mutex::new(None),
        }
    }
}

impl Win32A11yHub {
    pub(crate) fn bind_window(&self, hwnd: HWND, scale: f64, tx: mpsc::Sender<A11yMsg>) {
        self.hwnd.store(hwnd.0 as usize, Ordering::Release);
        self.scale_bits.store(scale.to_bits(), Ordering::Release);
        *self.tx.lock().unwrap() = Some(tx);
    }

    fn set_scale(&self, scale: f64) {
        self.scale_bits.store(scale.to_bits(), Ordering::Release);
    }

    fn scale(&self) -> f64 {
        f64::from_bits(self.scale_bits.load(Ordering::Acquire))
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    fn post_wake(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(raw as *mut _)),
                    WM_APP_A11Y,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    fn bind_ui_callbacks(
        &self,
        initial: TreeUpdate,
        on_action: Box<dyn Fn(ActionRequest) + Send + Sync>,
        on_activate: Box<dyn Fn() + Send + Sync>,
    ) {
        let mut scaled = initial;
        let root_id = apply_dpi_scale_to_tree_update(&mut scaled, None, self.scale());
        if let Some(root) = root_id {
            *self.root_id.lock().unwrap() = Some(root);
            if let Some((_, node)) = scaled.nodes.iter().find(|(id, _)| *id == root) {
                *self.root_node.lock().unwrap() = Some(node.clone());
            }
        }
        *self.latest.lock().unwrap() = Some(scaled.clone());
        *self.on_action.lock().unwrap() = Some(Arc::from(on_action));
        let activate_cb: Arc<dyn Fn() + Send + Sync> = Arc::from(on_activate);
        *self.on_activate.lock().unwrap() = Some(Arc::clone(&activate_cb));
        if self.is_active() {
            activate_cb();
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(A11yMsg::UpdateTree(scaled));
        }
        self.post_wake();
    }

    fn record_and_send_update(&self, mut update: TreeUpdate) {
        let known_root = *self.root_id.lock().unwrap();
        let root_id = apply_dpi_scale_to_tree_update(&mut update, known_root, self.scale());
        if let Some(root) = root_id {
            *self.root_id.lock().unwrap() = Some(root);
            if let Some((_, node)) = update.nodes.iter().find(|(id, _)| *id == root) {
                *self.root_node.lock().unwrap() = Some(node.clone());
            }
        }
        if update.tree.is_some() {
            *self.latest.lock().unwrap() = Some(update.clone());
        } else if let Some(latest) = self.latest.lock().unwrap().as_mut() {
            latest.focus = update.focus;
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(A11yMsg::UpdateTree(update));
        }
        self.post_wake();
    }

    fn send_focus(&self, focused: bool) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(A11yMsg::SetFocused(focused));
        }
        self.post_wake();
    }

    fn detach_window(&self) {
        self.hwnd.store(0, Ordering::Release);
        *self.tx.lock().unwrap() = None;
    }
}

struct HubActionHandler {
    hub: Arc<Win32A11yHub>,
}

impl ActionHandler for HubActionHandler {
    fn do_action(&mut self, request: ActionRequest) {
        let cb = self.hub.on_action.lock().unwrap().clone();
        if let Some(cb) = cb {
            cb(request);
        }
    }
}

struct HubActivationHandler {
    hub: Arc<Win32A11yHub>,
}

impl ActivationHandler for HubActivationHandler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.hub.active.store(true, Ordering::Release);
        let activate = self.hub.on_activate.lock().unwrap().clone();
        if let Some(cb) = activate {
            cb();
        }
        let mut latest = self.hub.latest.lock().unwrap().clone()?;
        let known_root = *self.hub.root_id.lock().unwrap();
        apply_dpi_scale_to_tree_update(&mut latest, known_root, self.hub.scale());
        Some(latest)
    }
}

pub(crate) struct Win32AccessibilityBridge {
    hub: Arc<Win32A11yHub>,
}

impl Win32AccessibilityBridge {
    pub(crate) fn new(
        hub: Arc<Win32A11yHub>,
        initial: TreeUpdate,
        on_action: Box<dyn Fn(ActionRequest) + Send + Sync>,
        on_activate: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        hub.bind_ui_callbacks(initial, on_action, on_activate);
        Self { hub }
    }
}

impl AccessibilityPlatform for Win32AccessibilityBridge {
    fn is_active(&self) -> bool {
        self.hub.is_active()
    }

    fn update_tree(&mut self, update: TreeUpdate) {
        self.hub.record_and_send_update(update);
    }

    fn set_root_bounds(&mut self, _width: f64, _height: f64) {}

    fn set_focused(&mut self, focused: bool) {
        self.hub.send_focus(focused);
    }
}

pub(crate) struct Win32ShellA11y {
    adapter: Adapter,
    hub: Arc<Win32A11yHub>,
    rx: mpsc::Receiver<A11yMsg>,
}

impl Win32ShellA11y {
    pub(crate) fn new(hwnd: HWND, scale: f64, hub: Arc<Win32A11yHub>) -> Self {
        let (tx, rx) = mpsc::channel();
        hub.bind_window(hwnd, scale, tx);
        let initially_focused = unsafe { GetFocus() } == hwnd;
        let adapter = Adapter::new(
            AkHwnd(hwnd.0),
            initially_focused,
            HubActionHandler {
                hub: Arc::clone(&hub),
            },
        );
        Self { adapter, hub, rx }
    }

    pub(crate) fn handle_wm_getobject(
        &mut self,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<impl Into<AkLresult> + use<>> {
        let mut activation = HubActivationHandler {
            hub: Arc::clone(&self.hub),
        };
        self.adapter
            .handle_wm_getobject(AkWparam(wparam.0), AkLparam(lparam.0), &mut activation)
    }

    pub(crate) fn update_scale(&mut self, scale: f64) -> Vec<accesskit_windows::QueuedEvents> {
        self.hub.set_scale(scale);
        let root_id = *self.hub.root_id.lock().unwrap();
        let root_node = self.hub.root_node.lock().unwrap().clone();
        let (Some(root_id), Some(mut node)) = (root_id, root_node) else {
            return Vec::new();
        };
        let mut update = TreeUpdate {
            nodes: vec![(root_id, {
                node.set_transform(accesskit::Affine::scale(scale.max(0.5)));
                node
            })],
            tree: None,
            tree_id: accesskit::TreeId::ROOT,
            focus: root_id,
        };
        if let Some(latest) = self.hub.latest.lock().unwrap().as_mut() {
            update.focus = latest.focus;
            apply_dpi_scale_to_tree_update(latest, Some(root_id), scale);
        }
        let mut out = Vec::new();
        if let Some(events) = self.adapter.update_if_active(|| update) {
            out.push(events);
        }
        out
    }

    pub(crate) fn update_focus(
        &mut self,
        focused: bool,
    ) -> Option<accesskit_windows::QueuedEvents> {
        self.adapter.update_window_focus_state(focused)
    }

    pub(crate) fn drain_pending(&mut self) -> Vec<accesskit_windows::QueuedEvents> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                A11yMsg::UpdateTree(mut update) => {
                    let known_root = *self.hub.root_id.lock().unwrap();
                    apply_dpi_scale_to_tree_update(&mut update, known_root, self.hub.scale());
                    if let Some(events) = self.adapter.update_if_active(|| update) {
                        out.push(events);
                    }
                }
                A11yMsg::SetFocused(focused) => {
                    if let Some(events) = self.adapter.update_window_focus_state(focused) {
                        out.push(events);
                    }
                }
            }
        }
        out
    }

    pub(crate) fn ensure_placeholder_root(&mut self, title: &str) {
        let mut latest = self.hub.latest.lock().unwrap();
        if latest.is_none() {
            let root = NodeId(1);
            let mut node = Node::new(Role::Window);
            node.set_label(title);
            *latest = Some(TreeUpdate {
                nodes: vec![(root, node)],
                tree: Some(accesskit::TreeInfo::new(root)),
                tree_id: accesskit::TreeId::ROOT,
                focus: root,
            });
        }
    }
}

impl Drop for Win32ShellA11y {
    fn drop(&mut self) {
        self.hub.detach_window();
    }
}
