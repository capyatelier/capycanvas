use crate::pacing::seconds_to_ns;
use crate::native::{NativeWindow, OpenedWindow};
use crate::shell::{self, NATIVE_FRAME, WindowState, with_state};
use crate::vsync::{Vsync, VsyncTarget};
use ctk::{DoubleClickPolicy, KeyModifiers, MouseButton, WindowCapabilities, WindowInsets};
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::router::{ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use ctk_runtime::platform::ShellLaunchConfig;
use ctk_runtime::state::ShellCmd;
use ctk_scene::CursorIcon;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use ctk_runtime::router::RouterInput;
use ctk_runtime::services::{DragSession, DropPhase};
use crate::clock::uptime_ns;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSCursor, NSDragOperation, NSDraggingInfo, NSEvent, NSPasteboardTypeFileURL,
    NSEventModifierFlags, NSEventPhase, NSResponder, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow,
    NSWindowDelegate, NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct ViewIvars {
    last_press: RefCell<Option<Retained<NSEvent>>>,
    cursor_hidden: Cell<bool>,
    drag: RefCell<DragSession>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleView"]
    #[ivars = ViewIvars]
    pub(crate) struct CtkView;

    impl CtkView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            shell::layout_changed();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_properties_changed(&self) {
            shell::layout_changed();
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            if let Some(icon) = with_state(|state| state.pointer_entered()) {
                self.show_cursor(icon);
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            if let Some(icon) = with_state(|state| state.pointer_entered()) {
                self.show_cursor(icon);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            self.show_cursor(CursorIcon::Default);
            let time_ns = seconds_to_ns(event.timestamp());
            with_state(|state| state.pointer_leave(time_ns));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().last_press.replace(Some(event.retain()));
            self.pointer_button(event, MouseButton::Primary, true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.pointer_button(event, MouseButton::Primary, false);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.pointer_button(event, MouseButton::Secondary, true);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.pointer_button(event, MouseButton::Secondary, false);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.pointer_button(event, other_button(event), true);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            self.pointer_button(event, other_button(event), false);
        }

        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let types = sender.draggingPasteboard().types().map_or_else(Vec::new, |types| types.iter().map(|kind| kind.to_string()).collect());
            self.ivars().drag.replace(crate::drop::started(&types));
            self.drag(sender, DropPhase::Enter)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag(sender, DropPhase::Move)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _sender: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            let input = self.ivars().drag.take().input(DropPhase::Leave, [0., 0.], None, uptime_ns());
            with_state(|state| state.route(RouterInput::Drop(input)));
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let drag = self.ivars().drag.take();
            let accepts = drag.accepts();
            if accepts {
                let files: Vec<_> = sender.draggingPasteboard().pasteboardItems().map_or_else(Vec::new, |items| items.iter()
                    .filter_map(|item| item.stringForType(unsafe { NSPasteboardTypeFileURL }))
                    .filter_map(|url| crate::drop::file(&url.to_string())).collect());
                let input = drag.input(DropPhase::Drop, self.drag_location(sender), Some(files), uptime_ns());
                with_state(|state| state.route(RouterInput::Drop(input)));
            }
            accepts
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            if !event.momentumPhase().is_empty() {
                return;
            }
            let delta = [-event.scrollingDeltaX(), -event.scrollingDeltaY()];
            let motion = if event.hasPreciseScrollingDeltas() {
                let ended = event.phase().intersects(NSEventPhase::Ended | NSEventPhase::Cancelled);
                ScrollMotion {
                    source: ScrollSource::Touchpad,
                    delta: ScrollDelta::Pixels(delta.map(|d| d as f32)),
                    phase: if ended { ScrollPhase::End } else { ScrollPhase::Update },
                }
            } else {
                ScrollMotion::wheel(delta.map(|lines| (lines * 120.0).round() as i32))
            };
            let position = self.location(event);
            let modifiers = modifiers(event);
            let time_ns = seconds_to_ns(event.timestamp());
            with_state(|state| state.scroll(position, motion, modifiers, time_ns));
        }
    }

    unsafe impl NSObjectProtocol for CtkView {}

    unsafe impl NSWindowDelegate for CtkView {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            shell::request_close();
            false
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn window_did_enter_full_screen(&self, _notification: &NSNotification) {
            shell::layout_changed();
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn window_did_exit_full_screen(&self, _notification: &NSNotification) {
            shell::layout_changed();
        }

        #[unsafe(method(windowDidMiniaturize:))]
        fn window_did_miniaturize(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
        }

        #[unsafe(method(windowDidDeminiaturize:))]
        fn window_did_deminiaturize(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn window_did_change_occlusion_state(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
        }
    }
);

fn other_button(event: &NSEvent) -> MouseButton {
    if event.buttonNumber() == 2 { MouseButton::Middle } else { MouseButton::Other }
}

fn modifiers(event: &NSEvent) -> KeyModifiers {
    let flags = event.modifierFlags();
    KeyModifiers {
        ctrl: flags.contains(NSEventModifierFlags::Control),
        shift: flags.contains(NSEventModifierFlags::Shift),
        alt: flags.contains(NSEventModifierFlags::Option),
        logo: flags.contains(NSEventModifierFlags::Command),
    }
}

fn system_cursor(icon: CursorIcon) -> Retained<NSCursor> {
    match icon {
        CursorIcon::Pointer => NSCursor::pointingHandCursor(),
        CursorIcon::Text => NSCursor::IBeamCursor(),
        CursorIcon::Crosshair => NSCursor::crosshairCursor(),
        CursorIcon::Grab => NSCursor::openHandCursor(),
        CursorIcon::Grabbing | CursorIcon::Move => NSCursor::closedHandCursor(),
        CursorIcon::ZoomIn => NSCursor::zoomInCursor(),
        CursorIcon::ZoomOut => NSCursor::zoomOutCursor(),
        CursorIcon::ColResize | CursorIcon::EwResize | CursorIcon::EResize | CursorIcon::WResize => NSCursor::columnResizeCursor(),
        CursorIcon::RowResize | CursorIcon::NsResize | CursorIcon::NResize | CursorIcon::SResize => NSCursor::rowResizeCursor(),
        CursorIcon::NotAllowed => NSCursor::operationNotAllowedCursor(),
        _ => NSCursor::arrowCursor(),
    }
}

impl CtkView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars::default());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn location(&self, event: &NSEvent) -> [f32; 2] {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        [point.x as f32, point.y as f32]
    }

    fn drag_location(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> [f32; 2] {
        let point = self.convertPoint_fromView(sender.draggingLocation(), None);
        [point.x as f32, point.y as f32]
    }

    fn drag(&self, sender: &ProtocolObject<dyn NSDraggingInfo>, phase: DropPhase) -> NSDragOperation {
        let drag = self.ivars().drag.borrow().clone();
        if drag.wanted() {
            let input = drag.input(phase, self.drag_location(sender), None, uptime_ns());
            with_state(|state| state.route(RouterInput::Drop(input)));
        }
        if drag.accepts() { NSDragOperation::Copy } else { NSDragOperation::None }
    }

    fn pointer_moved(&self, event: &NSEvent) {
        let position = self.location(event);
        let modifiers = modifiers(event);
        let time_ns = seconds_to_ns(event.timestamp());
        with_state(|state| state.pointer_move(position, modifiers, time_ns));
    }

    fn pointer_button(&self, event: &NSEvent, button: MouseButton, pressed: bool) {
        let position = self.location(event);
        let modifiers = modifiers(event);
        let time_ns = seconds_to_ns(event.timestamp());
        with_state(|state| state.pointer_button(button, pressed, position, modifiers, time_ns));
    }

    fn lifecycle_changed(&self) {
        let Some(window) = self.window() else { return };
        let visible = !window.isMiniaturized() && window.occlusionState().contains(NSWindowOcclusionState::Visible);
        shell::lifecycle_changed(match (visible, window.isKeyWindow()) {
            (false, _) => Lifecycle::Hidden,
            (true, true) => Lifecycle::Active,
            (true, false) => Lifecycle::Inactive,
        });
    }

    fn show_cursor(&self, icon: CursorIcon) {
        let hide = icon == CursorIcon::Hidden;
        if self.ivars().cursor_hidden.replace(hide) != hide {
            if hide { NSCursor::hide() } else { NSCursor::unhide() }
        }
        if !hide {
            system_cursor(icon).set();
        }
    }
}

struct AppKitWindow {
    window: Retained<NSWindow>,
    view: Retained<CtkView>,
}

impl AppKitWindow {
    fn fullscreen(&self) -> bool {
        self.window.styleMask().contains(NSWindowStyleMask::FullScreen)
    }
}

impl NativeWindow for AppKitWindow {
    fn logical_size(&self) -> [f64; 2] {
        let bounds = self.view.bounds();
        [bounds.size.width, bounds.size.height]
    }

    fn scale(&self) -> f64 {
        self.window.backingScaleFactor()
    }

    fn window_state(&self) -> WindowState {
        WindowState {
            insets: WindowInsets::default(),
            maximized: self.window.isZoomed(),
            fullscreen: self.fullscreen(),
            tiled: NATIVE_FRAME,
            capabilities: WindowCapabilities { window_menu: false, maximize: true, minimize: true },
        }
    }

    fn double_click(&self) -> DoubleClickPolicy {
        DoubleClickPolicy { interval_ns: seconds_to_ns(NSEvent::doubleClickInterval()), ..DoubleClickPolicy::default() }
    }

    fn apply(&self, command: &ShellCmd) {
        match command {
            ShellCmd::Minimize => self.window.miniaturize(None),
            ShellCmd::Maximize if !self.window.isZoomed() => self.window.zoom(None),
            ShellCmd::Unmaximize if self.window.isZoomed() => self.window.zoom(None),
            ShellCmd::ToggleMaximize => self.window.zoom(None),
            ShellCmd::SetFullscreen(fullscreen) if *fullscreen != self.fullscreen() => self.window.toggleFullScreen(None),
            ShellCmd::SetLogicalSize([width, height]) => self.window.setContentSize(NSSize::new(f64::from(*width), f64::from(*height))),
            ShellCmd::SetTitle(title) => self.window.setTitle(&NSString::from_str(title)),
            _ => {}
        }
    }

    fn set_cursor(&self, icon: CursorIcon) {
        self.view.show_cursor(icon);
    }

    fn start_move(&self) {
        if let Some(event) = self.view.ivars().last_press.borrow().clone() {
            self.window.performWindowDragWithEvent(&event);
        }
    }

    fn close(&self) {
        self.view.show_cursor(CursorIcon::Default);
        self.window.setDelegate(None);
        self.window.close();
    }
}

pub(crate) fn open_window(mtm: MainThreadMarker, config: &ShellLaunchConfig, vsync: &Arc<Vsync>) -> Result<OpenedWindow, String> {
    let size = config.initial_size.map(|n| f64::from(n.max(1)));
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size[0], size[1]));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), content, style, NSBackingStoreType::Buffered, false)
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&config.title));
    window.setContentMinSize(NSSize::new(f64::from(config.min_size[0]), f64::from(config.min_size[1])));
    let view = CtkView::new(mtm, content);
    view.setWantsLayer(true);
    window.setContentView(Some(&view));
    window.setDelegate(Some(ProtocolObject::from_ref(&*view)));
    let tracking = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::CursorUpdate
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, tracking, Some(&view), None)
    };
    view.addTrackingArea(&area);
    view.registerForDraggedTypes(&objc2_foundation::NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
    let host_layer = view.layer().ok_or("The AppKit view has no backing layer")?;
    let target = VsyncTarget::new(Arc::clone(vsync));
    let link = unsafe { view.displayLinkWithTarget_selector(&target, sel!(tick:)) };
    let screen_extent = window.screen().map(|screen| {
        let frame = screen.frame();
        let scale = screen.backingScaleFactor();
        [(frame.size.width * scale).round() as u32, (frame.size.height * scale).round() as u32]
    });
    window.center();
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&view));
    NSApplication::sharedApplication(mtm).activate();
    Ok(OpenedWindow {
        native: Rc::new(AppKitWindow { window, view }),
        host_layer,
        link: Some(link),
        screen_extent,
        screen_ppi: None,
        form_factor: ctk_runtime::platform::FormFactor::Desktop,
    })
}

pub fn run_app(launch: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("The AppKit shell must start on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    NSEvent::setMouseCoalescingEnabled(false);
    std::thread::Builder::new().name("ctk-apple-launch".into()).spawn(launch).map_err(|e| e.to_string())?;
    app.run();
    Ok(())
}

pub fn terminate_app() {
    dispatch2::DispatchQueue::main().exec_async(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    });
}
