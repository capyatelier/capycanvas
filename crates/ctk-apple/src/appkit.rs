use crate::pacing::seconds_to_ns;
use crate::native::{NativeWindow, OpenedWindow};
use crate::shell::{self, NATIVE_FRAME, WindowState, with_state};
use crate::text_input::{self, KeyCode, NOT_FOUND};
use ctk_runtime::ime::KeyboardRequest;
use crate::vsync::{Vsync, VsyncTarget};
use ctk::{DoubleClickPolicy, EdgeInsets, KeyModifiers, MouseButton, PointerPhase, WindowCapabilities, WindowInsets};
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::router::{ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use ctk_runtime::platform::ShellLaunchConfig;
use ctk_runtime::state::ShellCmd;
use ctk_scene::CursorIcon;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use ctk_runtime::router::RouterInput;
use ctk_runtime::services::{DragSession, DropPhase};
use crate::clock::uptime_ns;
use crate::display::DisplaySample;
use crate::gestures::{GesturePart, GestureStage, GestureStep, TrackpadGesture};
use crate::fingers::posted_finger;
use crate::pencil::{PencilInput, PencilTouch};
use content_input::{DeviceIdentity, PenPhase, ToolKind};
use ctk_runtime::services::{Completion, FileChoice, FileChooserMode, FileChooserRequest, ServiceError};
use block2::RcBlock;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSDisplayGamut, NSApplicationDelegate, NSApplicationTerminateReply, NSBackingStoreType, NSModalResponseOK,
    NSButton, NSOpenPanel, NSSavePanel, NSCursor, NSViewFrameDidChangeNotification, NSDragOperation, NSDraggingInfo, NSEvent, NSPasteboardTypeFileURL,
    NSEventModifierFlags, NSEventPhase, NSEventSubtype, NSPointingDeviceType, NSResponder, NSTextInputClient, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow,
    NSTouchPhase, NSTouchType, NSTouchTypeMask, NSWindowButton, NSWindowDelegate, NSWindowOcclusionState, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize,
    NSString, NSUInteger, NSURL,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct ViewIvars {
    last_press: RefCell<Option<Retained<NSEvent>>>,
    cursor_hidden: Cell<bool>,
    drag: RefCell<DragSession>,
    key_down: RefCell<Option<Retained<NSEvent>>>,
    tablet: RefCell<PencilInput>,
    gesture: RefCell<TrackpadGesture>,
    trackpad: RefCell<Vec<(Retained<AnyObject>, u64)>>,
    trackpad_slot: Cell<u64>,
    finger: Cell<bool>,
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

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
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
            if !self.tablet_hover(event) {
                self.pointer_moved(event);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().finger.get() {
                self.finger(event, PointerPhase::Move);
            } else if !self.tablet(event, PenPhase::Move) {
                self.pointer_moved(event);
            }
        }

        #[unsafe(method(tabletPoint:))]
        fn tablet_point(&self, event: &NSEvent) {
            self.tablet(event, PenPhase::Move);
        }

        #[unsafe(method(tabletProximity:))]
        fn tablet_proximity(&self, event: &NSEvent) {
            let eraser = event.pointingDeviceType() == NSPointingDeviceType::Eraser;
            let mut tablet = self.ivars().tablet.borrow_mut();
            tablet.set_tool(if eraser { ToolKind::Eraser } else { ToolKind::Pen });
            if event.isEnteringProximity() {
                tablet.identify(DeviceIdentity {
                    vendor: u16::try_from(event.vendorID()).ok(),
                    serial: event.pointingDeviceSerialNumber() as u64,
                    hardware_id: event.uniqueID(),
                    ..DeviceIdentity::default()
                });
            }
            if !event.isEnteringProximity() {
                tablet.leave_hover();
                let contact = tablet.contact();
                drop(tablet);
                with_state(|state| state.route(RouterInput::ContactLeave { contact, time_ns: seconds_to_ns(event.timestamp()) }));
            }
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify_with_event(&self, event: &NSEvent) {
            self.gesture(event, GesturePart::Scale, (1. + event.magnification()) as f32, 0.);
        }

        #[unsafe(method(rotateWithEvent:))]
        fn rotate_with_event(&self, event: &NSEvent) {
            self.gesture(event, GesturePart::Rotate, 1., -event.rotation().to_radians());
        }

        #[unsafe(method(touchesBeganWithEvent:))]
        fn touches_began(&self, event: &NSEvent) {
            self.trackpad(event, NSTouchPhase::Began, PointerPhase::Down);
        }

        #[unsafe(method(touchesMovedWithEvent:))]
        fn touches_moved(&self, event: &NSEvent) {
            self.trackpad(event, NSTouchPhase::Moved, PointerPhase::Move);
        }

        #[unsafe(method(touchesEndedWithEvent:))]
        fn touches_ended(&self, event: &NSEvent) {
            self.trackpad(event, NSTouchPhase::Ended, PointerPhase::Up);
        }

        #[unsafe(method(touchesCancelledWithEvent:))]
        fn touches_cancelled(&self, event: &NSEvent) {
            self.trackpad(event, NSTouchPhase::Cancelled, PointerPhase::Cancel);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.button_dragged(event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.button_dragged(event);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().last_press.replace(Some(event.retain()));
            if self.tablet(event, PenPhase::Down) {
                return;
            }
            if posted_finger(event_source_pid(event), i64::from(std::process::id()), event.subtype().0) {
                self.ivars().finger.set(true);
                self.finger(event, PointerPhase::Down);
            } else {
                self.pointer_button(event, MouseButton::Primary, true);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            if self.ivars().finger.replace(false) {
                self.finger(event, PointerPhase::Up);
            } else if !self.tablet(event, PenPhase::Up) {
                self.pointer_button(event, MouseButton::Primary, false);
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.side_button(event, MouseButton::Secondary, true);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.side_button(event, MouseButton::Secondary, false);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.side_button(event, other_button(event), true);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            self.side_button(event, other_button(event), false);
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

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let code = KeyCode::Mac(event.keyCode());
            let (editing, composing) = with_state(|state| (state.ime().enabled(), state.ime().marked_range_utf16().is_some())).unwrap_or((false, false));
            if editing && text_input::editing_key_goes_to_text_system(code, modifiers(event), composing) {
                self.ivars().key_down.replace(Some(event.retain()));
                self.interpretKeyEvents(&NSArray::from_retained_slice(&[event.retain()]));
                if self.ivars().key_down.take().is_some() {
                    with_state(|state| state.own_key(code));
                }
                return;
            }
            self.route_key(event, true);
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            self.route_key(event, false);
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            let key = ctk::KeyEvent::Modifiers(modifiers(event));
            with_state(|state| state.route(RouterInput::Key { key, time_ns: seconds_to_ns(event.timestamp()) }));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let delta = [-event.scrollingDeltaX(), -event.scrollingDeltaY()];
            let motion = if event.hasPreciseScrollingDeltas() {
                let (momentum, phase_flags) = (event.momentumPhase(), event.phase());
                let lifted = NSEventPhase::Ended | NSEventPhase::Cancelled;
                let phase = if momentum.intersects(lifted) {
                    ScrollPhase::MomentumEnd
                } else if !momentum.is_empty() {
                    ScrollPhase::Momentum
                } else if phase_flags.contains(NSEventPhase::Cancelled) {
                    ScrollPhase::Cancel
                } else if phase_flags.contains(NSEventPhase::Ended) {
                    ScrollPhase::End
                } else {
                    ScrollPhase::Update
                };
                ScrollMotion {
                    source: ScrollSource::Touchpad,
                    delta: ScrollDelta::Pixels(delta.map(|d| d as f32)),
                    phase,
                    host_momentum: true,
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

    unsafe impl NSTextInputClient for CtkView {
        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            with_state(|state| state.ime().marked_range_utf16().is_some()).unwrap_or(false)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            with_state(|state| state.ime().marked_range_utf16()).flatten().map_or(NSRange::new(NOT_FOUND, 0), ns_range)
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            with_state(|state| ns_range(state.ime().selected_range_utf16())).unwrap_or(NSRange::new(NOT_FOUND, 0))
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, string: &AnyObject, selected_range: NSRange, replacement_range: NSRange) {
            let replacement = replacement_range.location..replacement_range.end();
            let text = plain_text(string);
            let runs = string
                .downcast_ref::<NSAttributedString>()
                .map(text_input::attributed_marked_runs)
                .unwrap_or_default();
            let active = text_input::active_clause_range(
                selected_range.location..selected_range.end(),
                ctk_runtime::ime::utf16_len(&text),
                &runs,
            );
            with_state(|state| {
                let inputs = text_input::marked_text(state.ime(), text, active, Some(replacement));
                state.text_input(inputs);
            });
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            with_state(|state| state.text_input([text_input::unmark_text()]));
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes_for_marked_text(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::from_retained_slice(&[
                NSString::from_str("NSUnderline"),
                NSString::from_str("NSMarkedClauseSegment"),
                NSString::from_str("NSBackgroundColor"),
                NSString::from_str("NSUnderlineColor"),
            ])
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring_for_proposed_range(&self, range: NSRange, actual_range: *mut NSRange) -> Option<Retained<NSAttributedString>> {
            with_state(|state| text_input::document_substring(state.ime(), range.location..range.end())).flatten().map(|(text, actual)| {
                if !actual_range.is_null() {
                    unsafe { *actual_range = ns_range(actual); }
                }
                NSAttributedString::from_nsstring(&NSString::from_str(&text))
            })
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index_for_point(&self, _point: NSPoint) -> NSUInteger {
            NOT_FOUND
        }

        #[unsafe(method(drawsVerticallyForCharacterAtIndex:))]
        fn draws_vertically_for_character_at_index(&self, _char_index: NSUInteger) -> bool {
            with_state(|state| state.ime().state().vertical).unwrap_or(false)
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect_for_character_range(&self, _range: NSRange, _actual_range: *mut NSRange) -> NSRect {
            let caret = with_state(|state| state.ime().state().cursor_rect).unwrap_or_default();
            let local = NSRect::new(
                NSPoint::new(f64::from(caret.x), f64::from(caret.y)),
                NSSize::new(f64::from(caret.width), f64::from(caret.height)),
            );
            let in_window = self.convertRect_toView(local, None);
            self.window().map_or(in_window, |window| window.convertRectToScreen(in_window))
        }

        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, replacement_range: NSRange) {
            self.ivars().key_down.take();
            let replacement = replacement_range.location..replacement_range.end();
            with_state(|state| {
                let inputs = text_input::insert_text(state.ime(), plain_text(string), Some(replacement));
                state.text_input(inputs);
            });
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command_by_selector(&self, _selector: Sel) {
            if let Some(event) = self.ivars().key_down.take() {
                self.route_key(&event, true);
            }
        }
    }

    unsafe impl NSWindowDelegate for CtkView {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            shell::request_close();
            false
        }

        #[unsafe(method(windowDidChangeScreen:))]
        fn window_did_change_screen(&self, _notification: &NSNotification) {
            shell::layout_changed();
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
            shell::layout_changed();
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            self.lifecycle_changed();
            shell::layout_changed();
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            shell::layout_changed();
        }

        #[unsafe(method(titlebarButtonMoved:))]
        fn titlebar_button_moved(&self, _notification: &NSNotification) {
            dispatch2::DispatchQueue::main().exec_async(shell::layout_changed);
        }
    }
);

fn ns_range(range: std::ops::Range<usize>) -> NSRange {
    NSRange::new(range.start, range.end - range.start)
}

fn plain_text(string: &AnyObject) -> String {
    if let Some(attributed) = string.downcast_ref::<NSAttributedString>() {
        attributed.string().to_string()
    } else {
        string.downcast_ref::<NSString>().map(NSString::to_string).unwrap_or_default()
    }
}

const TABLET_CONTACT: usize = 1;
const FINGER_SLOT: i32 = 1;
const EVENT_SOURCE_UNIX_PROCESS_ID: u32 = 41;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventGetIntegerValueField(event: *const std::ffi::c_void, field: u32) -> i64;
}

fn event_source_pid(event: &NSEvent) -> i64 {
    let event: *const std::ffi::c_void = unsafe { msg_send![event, CGEvent] };
    if event.is_null() { 0 } else { unsafe { CGEventGetIntegerValueField(event, EVENT_SOURCE_UNIX_PROCESS_ID) } }
}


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
        ..text_input::no_modifiers()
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
    fn route_key(&self, event: &NSEvent, pressed: bool) {
        let text = event.characters().map(|text| text.to_string()).unwrap_or_default();
        let base = event.charactersIgnoringModifiers().map(|text| text.to_string()).unwrap_or_default();
        let (code, modifiers, repeat) = (KeyCode::Mac(event.keyCode()), modifiers(event), pressed && event.isARepeat());
        with_state(|state| state.key(code, &text, &base, modifiers, pressed, repeat));
    }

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

    fn tablet_touch(&self, event: &NSEvent) -> PencilTouch {
        let [x, y] = self.location(event);
        let tilt = event.tilt();
        crate::pencil::tablet_touch([f64::from(x), f64::from(y)], event.pressure(), [tilt.x, tilt.y], f64::from(event.rotation()), seconds_to_ns(event.timestamp()))
    }

    fn tablet(&self, event: &NSEvent, phase: PenPhase) -> bool {
        let drawing = self.ivars().tablet.borrow().drawing();
        let pen = event.subtype() == NSEventSubtype::TabletPoint;
        if !(drawing || (pen && phase == PenPhase::Down)) {
            return false;
        }
        let Some(scale) = with_state(|state| f64::from(state.scale())) else { return true };
        let touch = self.tablet_touch(event);
        let mut tablet = self.ivars().tablet.borrow_mut();
        tablet.touches(TABLET_CONTACT, phase, &[touch], &[], scale, uptime_ns(), |batch| {
            with_state(|state| state.contact(batch));
        });
        true
    }

    fn tablet_hover(&self, event: &NSEvent) -> bool {
        if event.subtype() != NSEventSubtype::TabletPoint {
            return false;
        }
        let Some(scale) = with_state(|state| f64::from(state.scale())) else { return true };
        let batch = self.ivars().tablet.borrow_mut().hover(&self.tablet_touch(event), scale, uptime_ns());
        if let Some(batch) = batch {
            with_state(|state| state.contact(batch));
        }
        true
    }

    fn pen_moved(&self, event: &NSEvent) -> bool {
        self.tablet(event, PenPhase::Move) || self.tablet_hover(event)
    }

    fn button_dragged(&self, event: &NSEvent) {
        let pen = event.subtype() == NSEventSubtype::TabletPoint && self.ivars().tablet.borrow().holds_side_button();
        if !(pen && self.pen_moved(event)) {
            self.pointer_moved(event);
        }
    }

    fn side_button(&self, event: &NSEvent, button: MouseButton, pressed: bool) {
        let position = self.location(event);
        let over_ui = with_state(|state| state.hits_ui(position)).unwrap_or(false);
        let pen = event.subtype() == NSEventSubtype::TabletPoint
            && self.ivars().tablet.borrow_mut().take_side_button(button == MouseButton::Secondary, pressed, over_ui);
        if !(pen && self.pen_moved(event)) {
            self.pointer_button(event, button, pressed);
        }
    }

    fn gesture(&self, event: &NSEvent, part: GesturePart, factor: f32, rotation_radians: f32) {
        let phase = event.phase();
        let stage = if phase.contains(NSEventPhase::Began) {
            GestureStage::Began
        } else if phase.contains(NSEventPhase::Cancelled) {
            GestureStage::Cancelled
        } else if phase.contains(NSEventPhase::Ended) {
            GestureStage::Ended
        } else {
            GestureStage::Changed
        };
        let Some(scale_factor) = with_state(|state| state.scale()) else { return };
        let step = GestureStep {
            part, stage, factor, rotation_radians, origin_logical: self.location(event),
            scale_factor, time_ns: seconds_to_ns(event.timestamp()), explicit_end: false,
        };
        for pinch in self.ivars().gesture.borrow_mut().step(step).into_iter().flatten() {
            with_state(|state| state.route(pinch));
        }
    }

    fn trackpad(&self, event: &NSEvent, matching: NSTouchPhase, phase: PointerPhase) {
        let time_ns = seconds_to_ns(event.timestamp());
        for touch in event.touchesMatchingPhase_inView(matching, Some(self)) {
            if touch.r#type() != NSTouchType::Indirect {
                continue;
            }
            let identity = touch.identity();
            let slot = {
                let mut live = self.ivars().trackpad.borrow_mut();
                let index = live.iter().position(|(known, _)| unsafe { msg_send![&**known, isEqual: &*identity] });
                match (phase, index) {
                    (PointerPhase::Down, None) => {
                        let slot = self.ivars().trackpad_slot.get();
                        self.ivars().trackpad_slot.set(slot + 1);
                        live.push((identity, slot));
                        slot
                    }
                    (PointerPhase::Up | PointerPhase::Cancel, Some(index)) => live.swap_remove(index).1,
                    (_, Some(index)) => live[index].1,
                    (_, None) => continue,
                }
            };
            let (at, size) = (touch.normalizedPosition(), touch.deviceSize());
            let position_logical = [(at.x * size.width) as f32, ((1. - at.y) * size.height) as f32];
            with_state(|state| state.route(RouterInput::TrackpadTouch { slot, phase, position_logical, scale: state.scale(), time_ns }));
        }
    }

    fn finger(&self, event: &NSEvent, phase: PointerPhase) {
        let sample = (FINGER_SLOT, phase, self.location(event), seconds_to_ns(event.timestamp()));
        with_state(|state| state.touches(vec![sample]));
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
        if let Some(window) = self.window() {
            shell::lifecycle_changed(window_lifecycle(&window));
        }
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

fn window_lifecycle(window: &NSWindow) -> Lifecycle {
    let visible = !window.isMiniaturized() && window.occlusionState().contains(NSWindowOcclusionState::Visible);
    match (visible, window.isKeyWindow()) {
        (false, _) => Lifecycle::Hidden,
        (true, true) => Lifecycle::Active,
        (true, false) => Lifecycle::Inactive,
    }
}

fn chosen_urls(urls: &NSArray<NSURL>) -> Vec<String> {
    urls.iter().filter_map(|url| url.absoluteString().map(|url| url.to_string())).collect()
}

struct AppKitWindow {
    window: Retained<NSWindow>,
    view: Retained<CtkView>,
    layers: crate::layers::LayerTree,
    titlebar_band: Cell<Option<f64>>,
    button_gap: Cell<Option<f64>>,
}

impl AppKitWindow {
    fn fullscreen(&self) -> bool {
        self.window.styleMask().contains(NSWindowStyleMask::FullScreen)
    }

    fn titlebar_buttons(&self) -> EdgeInsets {
        if self.fullscreen() {
            return EdgeInsets::default();
        }
        let buttons: Vec<_> = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton].into_iter()
            .filter_map(|kind| self.window.standardWindowButton(kind))
            .collect();
        if let Some(band) = self.titlebar_band.get() {
            self.place_titlebar_buttons(&buttons, band);
        }
        crate::insets::titlebar_buttons(buttons.iter()
            .filter(|button| !button.isHidden())
            .map(|button| {
                let frame = self.view.convertRect_fromView(button.convertRect_toView(button.bounds(), None), None);
                [frame.origin.x, frame.origin.x + frame.size.width]
            }))
    }

    fn place_titlebar_buttons(&self, buttons: &[Retained<NSButton>], band: f64) {
        let (Some(first), Some(second)) = (buttons.first(), buttons.get(1)) else { return };
        let Some(row) = (unsafe { first.superview() }) else { return };
        let Some(container) = (unsafe { row.superview() }) else { return };
        let size = first.frame().size;
        let native_gap = second.frame().origin.x - (first.frame().origin.x + size.width);
        let Some(gap) = self.button_gap.get().or((native_gap >= 0.).then_some(native_gap)) else { return };
        self.button_gap.set(Some(gap));
        let pad = crate::insets::titlebar_padding(band, size.height);
        let mut frame = container.frame();
        frame.size.height = band;
        frame.origin.y = self.window.frame().size.height - band;
        if container.frame() != frame {
            container.setFrame(frame);
        }
        let y = if row.isFlipped() { pad } else { row.frame().size.height - pad - size.height };
        let mut moved = false;
        for (index, button) in buttons.iter().enumerate() {
            let origin = NSPoint::new(pad + index as f64 * (size.width + gap), y);
            if button.frame().origin != origin {
                button.setFrameOrigin(origin);
                moved = true;
            }
        }
        if moved {
            row.updateTrackingAreas();
        }
    }

    fn titlebar_double_click(&self) {
        let defaults: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSUserDefaults), standardUserDefaults] };
        let action: Option<Retained<NSString>> = unsafe { msg_send![&defaults, stringForKey: &*NSString::from_str("AppleActionOnDoubleClick")] };
        match action.map(|action| action.to_string()).as_deref() {
            Some("Minimize") => self.window.miniaturize(None),
            Some("None") => {}
            _ => self.window.zoom(None),
        }
    }
}

impl NativeWindow for AppKitWindow {
    fn layers(&self) -> &crate::layers::LayerTree { &self.layers }

    fn logical_size(&self) -> [f64; 2] {
        let bounds = self.view.bounds();
        [bounds.size.width, bounds.size.height]
    }

    fn scale(&self) -> f64 {
        self.window.backingScaleFactor()
    }

    fn window_state(&self) -> WindowState {
        WindowState {
            insets: WindowInsets { titlebar_controls: self.titlebar_buttons(), ..WindowInsets::default() },
            maximized: self.window.isZoomed(),
            fullscreen: self.fullscreen(),
            tiled: NATIVE_FRAME,
            capabilities: WindowCapabilities { window_menu: false, maximize: true, minimize: true, close: true },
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
            ShellCmd::ToggleMaximize => self.titlebar_double_click(),
            ShellCmd::SetFullscreen(fullscreen) if *fullscreen != self.fullscreen() => self.window.toggleFullScreen(None),
            ShellCmd::SetLogicalSize([width, height]) => self.window.setContentSize(NSSize::new(f64::from(*width), f64::from(*height))),
            ShellCmd::SetTitle(title) => self.window.setTitle(&NSString::from_str(title)),
            _ => {}
        }
    }

    fn set_cursor(&self, icon: CursorIcon) {
        self.view.show_cursor(icon);
    }

    fn set_titlebar_band(&self, band: f32) {
        self.titlebar_band.set(Some(f64::from(band)));
    }

    fn start_move(&self) {
        if let Some(event) = self.view.ivars().last_press.borrow().clone() {
            self.window.performWindowDragWithEvent(&event);
        }
    }

    fn accessibility_view(&self) -> *mut std::ffi::c_void {
        Retained::as_ptr(&self.view).cast_mut().cast()
    }

    fn close(&self) {
        self.view.show_cursor(CursorIcon::Default);
        self.window.setDelegate(None);
        self.layers.detach();
        self.window.close();
    }

    fn text_input_changed(&self, keyboard: Option<KeyboardRequest>, reset: bool, _document_changed: bool, _text_changed: bool) {
        let Some(context) = self.view.inputContext() else { return };
        if keyboard == Some(KeyboardRequest::Hide) || reset {
            context.discardMarkedText();
        }
        context.invalidateCharacterCoordinates();
    }

    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) {
        let mtm = MainThreadMarker::from(&*self.window);
        let filters = &request.filters;
        let (panel, urls): (Retained<NSSavePanel>, Box<dyn Fn() -> Vec<String>>) = match &request.mode {
            FileChooserMode::Open { multiple } => {
                let open = NSOpenPanel::openPanel(mtm);
                open.setAllowsMultipleSelection(*multiple);
                open.setCanChooseDirectories(false);
                open.setCanChooseFiles(true);
                let chosen = open.clone();
                (Retained::into_super(open), Box::new(move || chosen_urls(&chosen.URLs())))
            }
            FileChooserMode::OpenFolder => {
                let open = NSOpenPanel::openPanel(mtm);
                open.setAllowsMultipleSelection(false);
                open.setCanChooseDirectories(true);
                open.setCanChooseFiles(false);
                let chosen = open.clone();
                (Retained::into_super(open), Box::new(move || chosen_urls(&chosen.URLs())))
            }
            FileChooserMode::Save { name } => {
                let save = NSSavePanel::savePanel(mtm);
                save.setNameFieldStringValue(&NSString::from_str(&crate::services::save_name(name, filters)));
                save.setCanCreateDirectories(true);
                let chosen = save.clone();
                (save, Box::new(move || chosen.URL().and_then(|url| url.absoluteString()).map(|url| url.to_string()).into_iter().collect()))
            }
        };
        if !matches!(request.mode, FileChooserMode::OpenFolder) {
            let types = crate::services::content_types(&crate::services::chooser_extensions(filters));
            let _: () = unsafe { msg_send![&*panel, setAllowedContentTypes: &*types] };
        }
        panel.setMessage(Some(&NSString::from_str(&request.title)));
        panel.setPrompt(Some(&NSString::from_str(&request.accept_label)));
        if let Some(folder) = request.folder.as_ref().and_then(|folder| folder.local_path()) {
            panel.setDirectoryURL(Some(&crate::services::file_url(folder)));
        }
        let done = std::cell::Cell::new(Some(done));
        let finished = RcBlock::new(move |response: isize| {
            if let Some(done) = done.take() {
                let urls = if response == NSModalResponseOK { urls() } else { Vec::new() };
                done(Ok(crate::services::picked(&urls)));
            }
        });
        let _: () = unsafe { msg_send![&*panel, beginSheetModalForWindow: &*self.window, completionHandler: &*finished] };
    }

    fn share_files(&self, paths: Vec<std::path::PathBuf>, done: Completion<()>) {
        if paths.is_empty() {
            done(Err(ServiceError::Failed("No shareable local files".into())));
            return;
        }
        let Some(class) = AnyClass::get(c"NSSharingServicePicker") else {
            done(Err(ServiceError::Unsupported));
            return;
        };
        let urls: Vec<Retained<NSURL>> = paths.iter().map(|p| crate::services::file_url(p)).collect();
        let items = NSArray::from_retained_slice(&urls);
        let picker: Retained<AnyObject> = unsafe {
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![alloc, initWithItems: &*items]
        };
        let bounds = self.view.bounds();
        let anchor = NSRect::new(
            NSPoint::new(bounds.size.width * 0.5, bounds.size.height * 0.5),
            NSSize::new(1.0, 1.0),
        );
        let edge: NSUInteger = 1;
        let _: () = unsafe {
            msg_send![&*picker, showRelativeToRect: anchor, ofView: &*self.view, preferredEdge: edge]
        };
        done(Ok(()));
    }

    fn lifecycle(&self) -> Lifecycle {
        window_lifecycle(&self.window)
    }

    fn display_sample(&self) -> DisplaySample {
        self.window.screen().map_or_else(DisplaySample::default, |screen| DisplaySample::new(
            screen.maximumExtendedDynamicRangeColorComponentValue(),
            screen.maximumPotentialExtendedDynamicRangeColorComponentValue(),
            screen.canRepresentDisplayGamut(NSDisplayGamut::P3),
        ))
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleAppDelegate"]
    struct AppDelegate;

    impl AppDelegate {
        #[unsafe(method(workspaceWillSleep:))]
        fn workspace_will_sleep(&self, _notification: &NSNotification) {
            shell::lifecycle_changed(Lifecycle::Suspended);
        }

        #[unsafe(method(workspaceDidWake:))]
        fn workspace_did_wake(&self, _notification: &NSNotification) {
            shell::native_lifecycle_changed();
        }
    }

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            if shell::is_open() {
                shell::request_close();
                NSApplicationTerminateReply::TerminateCancel
            } else {
                NSApplicationTerminateReply::TerminateNow
            }
        }

        #[unsafe(method(application:openURLs:))]
        fn application_open_urls(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
            crate::services::OPENED.lock().unwrap().opened(chosen_urls(urls).iter().filter_map(|url| crate::drop::file(url)).collect());
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), init] };
        if let Some(workspace) = objc2::runtime::AnyClass::get(c"NSWorkspace") {
            let center: Retained<NSObject> = unsafe { msg_send![workspace, sharedWorkspace] };
            let center: Retained<NSObject> = unsafe { msg_send![&*center, notificationCenter] };
            for (selector, name) in [(sel!(workspaceWillSleep:), "NSWorkspaceWillSleepNotification"), (sel!(workspaceDidWake:), "NSWorkspaceDidWakeNotification")] {
                let _: () = unsafe {
                    msg_send![&*center, addObserver: &*this, selector: selector, name: &*NSString::from_str(name), object: Option::<&NSObject>::None]
                };
            }
        }
        this
    }
}

thread_local! {
    static APP_DELEGATE: RefCell<Option<Retained<AppDelegate>>> = const { RefCell::new(None) };
}

pub(crate) fn open_window(mtm: MainThreadMarker, config: &ShellLaunchConfig, vsync: &Arc<Vsync>) -> Result<OpenedWindow, String> {
    let size = config.initial_size.map(|n| f64::from(n.max(1)));
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size[0], size[1]));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), content, style, NSBackingStoreType::Buffered, false)
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&config.title));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setContentMinSize(NSSize::new(f64::from(config.min_size[0]), f64::from(config.min_size[1])));
    let view = CtkView::new(mtm, content);
    view.setWantsLayer(true);
    view.setAllowedTouchTypes(NSTouchTypeMask::Indirect);
    window.setContentView(Some(&view));
    window.setDelegate(Some(ProtocolObject::from_ref(&*view)));
    let center: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    for button in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton].into_iter().filter_map(|kind| window.standardWindowButton(kind)) {
        button.setPostsFrameChangedNotifications(true);
        let _: () = unsafe {
            msg_send![&center, addObserver: &*view, selector: sel!(titlebarButtonMoved:), name: NSViewFrameDidChangeNotification, object: &*button]
        };
    }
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
    let layers = crate::layers::LayerTree::new(mtm, &host_layer, &host_layer, window.backingScaleFactor());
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
        native: Rc::new(AppKitWindow { window, view, layers, titlebar_band: Cell::new(None), button_gap: Cell::new(None) }),
        link: Some(link),
        screen_extent,
        screen_ppi: None,
        form_factor: ctk_runtime::platform::FormFactor::Desktop,
    })
}

pub fn run_app(launch: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("The AppKit shell must start on the main thread")?;
    crate::errors::report_to_unified_log();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    APP_DELEGATE.with(|slot| slot.replace(Some(delegate)));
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
