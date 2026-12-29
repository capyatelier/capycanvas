use crate::clock::uptime_ns;
use crate::pacing::seconds_to_ns;
use crate::native::{NativeWindow, OpenedWindow};
use crate::fingers::FingerInput;
use crate::gestures::{GesturePart, GestureStage, GestureStep, TrackpadGesture};
use ctk_runtime::router::{ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use crate::pencil::{self, PencilInput, PencilTouch};
use crate::placement::{CanvasPlacement, Refresh, TurnOwner, animated_rotation_endpoint};
use crate::shell::{self, NATIVE_FRAME, WindowState, with_state};
use crate::system_overlays::{DeferredEdges, DeviceIdiom, StatusBarStyle, SystemOverlayPolicy};
use crate::pacing::FALLBACK_PERIOD_NS;
use crate::text_input::{self, CaretSlide, KeyCode};
use ctk::{KeyModifiers, TextFieldKind};
use ctk_runtime::ime::KeyboardRequest;
use std::ops::Range;
use crate::vsync::{Vsync, VsyncTarget};
use content_input::{PenPhase, PencilGesture, PencilPreferredAction, PencilSettings};
use ctk::{EdgeInsets, MouseButton, PointerPhase, WindowCapabilities};
use ctk_runtime::router::RouterInput;
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::{FormFactor, ShellLaunchConfig};
use ctk_runtime::state::{DisplayRotation, FrameTarget, RefreshEstimate, ShellCmd, SystemBars};
use ctk_scene::CursorIcon;
use objc2::Message;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, available, define_class, msg_send, sel};
use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSComparisonResult, NSDictionary, NSError, NSInteger, NSItemProvider, NSNumber, NSObject, NSObjectProtocol,
    NSRange, NSSet, NSString, NSURL,
};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};
use block2::RcBlock;
use ctk_runtime::services::{Completion, DataKinds, DragSession, DropPhase, FileChoice, FileChooserMode, FileChooserRequest, PhotoRepresentationPicker, ServiceError};
use objc2::runtime::ProtocolObject;
use objc2_ui_kit::{
    UIDevice, UIDocumentPickerDelegate, UIDocumentPickerViewController, UIDragDropSession, UIDropInteraction, UIDropInteractionDelegate, UIDropOperation, UIDropProposal, UIDropSession, UIInteraction, UIScribbleInteraction, UIScribbleInteractionDelegate,
    UIApplication, UIApplicationDelegate, UICoordinateSpace, UIEvent, UIGestureRecognizerState,
    UIHoverGestureRecognizer, UIGestureRecognizer, UIPanGestureRecognizer, UIPencilHoverPose, UIPencilInteraction, UIPencilInteractionDelegate, UIPencilInteractionPhase,
    UIPencilInteractionSqueeze, UIPencilInteractionTap, UIPencilPreferredAction, UIPinchGestureRecognizer, UIRectEdge, UIRotationGestureRecognizer, UIResponder, UIScene, UISceneConnectionOptions, UISceneDelegate,
    UISceneSession, UIStatusBarAnimation, UIStatusBarStyle, UITouch, UITouchType, UITraitEnvironment, UIUpdateActionPhase, UIUpdateLink, UIUserInterfaceIdiom, UIView, UIViewAutoresizing,
    UIViewController, UIWindow, UIWindowScene, UIWindowSceneDelegate,
    NSWritingDirection, UIKeyInput, UIKeyModifierFlags, UIKeyboardType, UIPress, UIPressesEvent, UIReturnKeyType,
    UITextAutocapitalizationType, UITextAutocorrectionType, UITextInput, UITextInputDelegate, UITextInputStringTokenizer,
    UITextInputTokenizer, UITextInputTraits, UITextLayoutDirection, UITextPosition, UITextRange, UITextSelectionRect,
    UITextSpellCheckingType, UITextStorageDirection,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const SECONDARY_BUTTON: isize = 1 << 1;
const DISPLAY_GAMUT_P3: isize = 1;
const SCROLL_TYPES_DISCRETE: isize = 1 << 0;
const SCROLL_TYPES_CONTINUOUS: isize = 1 << 1;
const KEYBOARD_WILL_CHANGE_FRAME: &str = "UIKeyboardWillChangeFrameNotification";
const KEYBOARD_WILL_HIDE: &str = "UIKeyboardWillHideNotification";

#[derive(Default)]
pub(crate) struct ViewIvars {
    keyboard: Cell<f64>,
    pointer_button: Cell<Option<MouseButton>>,
    gesture: RefCell<TrackpadGesture>,
    fingers: RefCell<FingerInput>,
    pencil: RefCell<PencilInput>,
    drops: RefCell<Option<Retained<DropTarget>>>,
    scribble: RefCell<Option<Retained<ScribbleGate>>>,
    pencil_gestures: RefCell<Option<Retained<PencilGestures>>>,
    canvas_host: RefCell<Option<Retained<UIView>>>,
    placed: Cell<Option<CanvasPlacement>>,
    turn: RefCell<TurnOwner>,
}

define_class!(
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleTouchView"]
    #[ivars = ViewIvars]
    pub(crate) struct CtkView;

    impl CtkView {
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            shell::layout_changed();
        }

        #[unsafe(method(keyboardFrameChanged:))]
        fn keyboard_frame_changed(&self, notification: &AnyObject) {
            let name: Retained<NSString> = unsafe { msg_send![notification, name] };
            let overlap = if name.to_string() == KEYBOARD_WILL_HIDE { 0. } else { self.keyboard_overlap(notification) };
            if self.ivars().keyboard.replace(overlap) != overlap {
                shell::layout_changed();
            }
        }

        #[unsafe(method(traitCollectionDidChange:))]
        fn trait_collection_did_change(&self, previous: Option<&AnyObject>) {
            let _: () = unsafe { msg_send![super(self), traitCollectionDidChange: previous] };
            crate::services::system_changed();
        }

        #[unsafe(method(safeAreaInsetsDidChange))]
        fn safe_area_insets_did_change(&self) {
            let _: () = unsafe { msg_send![super(self), safeAreaInsetsDidChange] };
            shell::layout_changed();
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.route(touches, event, PointerPhase::Down);
        }

        #[unsafe(method(touchesMoved:withEvent:))]
        fn touches_moved(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.route(touches, event, PointerPhase::Move);
        }

        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.route(touches, event, PointerPhase::Up);
        }

        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.route(touches, event, PointerPhase::Cancel);
        }

        #[unsafe(method(touchesEstimatedPropertiesUpdated:))]
        fn touches_estimated_properties_updated(&self, touches: &NSSet<UITouch>) {
            let received_ns = uptime_ns();
            let mut pencil = self.ivars().pencil.borrow_mut();
            for touch in touches.iter() {
                if let Some(batch) = pencil.update(&self.pencil_touch(&touch), received_ns) {
                    with_state(|state| state.contact(batch));
                }
            }
        }

        #[unsafe(method(pointerHovered:))]
        fn pointer_hovered(&self, recognizer: &UIHoverGestureRecognizer) {
            let point = recognizer.locationInView(Some(self));
            let time_ns = uptime_ns();
            match recognizer.state() {
                UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed => {
                    with_state(|state| state.pointer_move([point.x as f32, point.y as f32], text_input::no_modifiers(), time_ns));
                }
                UIGestureRecognizerState::Ended | UIGestureRecognizerState::Cancelled => {
                    with_state(|state| state.pointer_leave(time_ns));
                }
                _ => {}
            }
        }

        #[unsafe(method(trackpadPinched:))]
        fn trackpad_pinched(&self, recognizer: &UIPinchGestureRecognizer) {
            let factor = recognizer.scale() as f32;
            recognizer.setScale(1.);
            self.trackpad(recognizer, GesturePart::Scale, factor, 0.);
        }

        #[unsafe(method(trackpadRotated:))]
        fn trackpad_rotated(&self, recognizer: &UIRotationGestureRecognizer) {
            let rotation = recognizer.rotation() as f32;
            recognizer.setRotation(0.);
            self.trackpad(recognizer, GesturePart::Rotate, 1., rotation);
        }

        #[unsafe(method(trackpadScrolled:))]
        fn trackpad_scrolled(&self, recognizer: &UIPanGestureRecognizer) {
            self.route_pan_scroll(recognizer, ScrollSource::Touchpad);
        }

        #[unsafe(method(wheelScrolled:))]
        fn wheel_scrolled(&self, recognizer: &UIPanGestureRecognizer) {
            self.route_pan_scroll(recognizer, ScrollSource::Wheel);
        }

        #[unsafe(method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:))]
        fn recognizes_simultaneously(&self, _recognizer: &UIGestureRecognizer, _other: &UIGestureRecognizer) -> bool {
            true
        }

        #[unsafe(method(pencilHovered:))]
        fn pencil_hovered(&self, recognizer: &UIHoverGestureRecognizer) {
            let received_ns = uptime_ns();
            let mut pencil = self.ivars().pencil.borrow_mut();
            let state = recognizer.state();
            if state == UIGestureRecognizerState::Ended || state == UIGestureRecognizerState::Cancelled {
                pencil.leave_hover();
                if !pencil.drawing() {
                    let contact = pencil.contact();
                    with_state(|state| state.route(RouterInput::ContactLeave { contact, time_ns: received_ns }));
                }
                return;
            }
            if pencil.drawing() {
                return;
            }
            if state != UIGestureRecognizerState::Began && state != UIGestureRecognizerState::Changed {
                return;
            }
            let Some(scale) = with_state(|state| f64::from(state.scale())) else { return };
            if let Some(frame) = self.tilt_frame() {
                pencil.align(frame);
            }
            let point = recognizer.locationInView(Some(self));
            let rolls = recognizer.respondsToSelector(sel!(rollAngle));
            let hover = PencilTouch {
                location: [point.x, point.y],
                altitude: recognizer.altitudeAngle(),
                azimuth: recognizer.azimuthAngleInView(Some(self)),
                roll: if rolls { pencil::uikit_roll(recognizer.rollAngle()) } else { 0. },
                distance: recognizer.zOffset() as f32,
                time_ns: received_ns,
                ..PencilTouch::default()
            };
            if let Some(batch) = pencil.hover(&hover, scale, received_ns) {
                with_state(|state| state.contact(batch));
            }
        }
    }

    unsafe impl NSObjectProtocol for CtkView {}
);

#[derive(Default)]
struct TextInputIvars {
    permitted: Cell<bool>,
    input_delegate: RefCell<Option<Weak<ProtocolObject<dyn UITextInputDelegate>>>>,
    tokenizer: RefCell<Option<Retained<UITextInputStringTokenizer>>>,
    slide: Cell<Option<CaretSlide>>,
}

define_class!(
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleTextInputView"]
    #[ivars = TextInputIvars]
    struct TextInputView;

    impl TextInputView {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            self.ivars().permitted.get()
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            if action == sel!(paste:) {
                crate::pasteboard::can_paste(DataKinds::TEXT, crate::services::current_app_type())
            } else {
                unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] }
            }
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            crate::pasteboard::begin_system_paste(DataKinds::TEXT, crate::services::current_app_type());
            route_paste_keys();
        }

        #[unsafe(method(pointInside:withEvent:))]
        fn point_inside(&self, _point: CGPoint, _event: Option<&UIEvent>) -> bool {
            false
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if edit_presses(self.mtm(), presses, true) {
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            edit_presses(self.mtm(), presses, false);
            let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            edit_presses(self.mtm(), presses, false);
            let _: () = unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
        }
    }

    unsafe impl NSObjectProtocol for TextInputView {}

    unsafe impl UITextInputTraits for TextInputView {
        #[unsafe(method(keyboardType))]
        fn keyboard_type(&self) -> UIKeyboardType {
            match self.purpose() {
                TextFieldKind::Number => UIKeyboardType::DecimalPad,
                TextFieldKind::Text | TextFieldKind::Multiline | TextFieldKind::Search => UIKeyboardType::Default,
            }
        }

        #[unsafe(method(returnKeyType))]
        fn return_key_type(&self) -> UIReturnKeyType {
            match self.purpose() {
                TextFieldKind::Search => UIReturnKeyType::Search,
                TextFieldKind::Multiline => UIReturnKeyType::Default,
                TextFieldKind::Text | TextFieldKind::Number => UIReturnKeyType::Done,
            }
        }

        #[unsafe(method(autocorrectionType))]
        fn autocorrection_type(&self) -> UITextAutocorrectionType {
            UITextAutocorrectionType::No
        }

        #[unsafe(method(autocapitalizationType))]
        fn autocapitalization_type(&self) -> UITextAutocapitalizationType {
            match self.purpose() {
                TextFieldKind::Multiline => UITextAutocapitalizationType::Sentences,
                TextFieldKind::Text | TextFieldKind::Search | TextFieldKind::Number => UITextAutocapitalizationType::None,
            }
        }

        #[unsafe(method(spellCheckingType))]
        fn spell_checking_type(&self) -> UITextSpellCheckingType {
            UITextSpellCheckingType::No
        }
    }

    unsafe impl UIKeyInput for TextInputView {
        #[unsafe(method(hasText))]
        fn has_text(&self) -> bool {
            self.document_len() > 0
        }

        #[unsafe(method(insertText:))]
        fn insert_text(&self, text: &NSString) {
            self.replace(text.to_string(), None);
        }

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            with_state(|state| {
                let input = text_input::delete_backward(state.ime());
                state.text_input([input]);
            });
        }
    }

    unsafe impl UITextInput for TextInputView {
        #[unsafe(method_id(textInRange:))]
        fn text_in_range(&self, range: &UITextRange) -> Option<Retained<NSString>> {
            with_state(|state| NSString::from_str(&state.ime().document_text(bounds(range))))
        }

        #[unsafe(method(replaceRange:withText:))]
        fn replace_range_with_text(&self, range: &UITextRange, text: &NSString) {
            self.replace(text.to_string(), Some(bounds(range)));
        }

        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<UITextRange>> {
            with_state(|state| state.ime().selected_range_utf16()).map(|range| text_range(self.mtm(), range))
        }

        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&UITextRange>) {
            let Some(range) = range else { return };
            with_state(|state| state.text_input([text_input::select_range(bounds(range))]));
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            with_state(|state| state.ime().marked_range_utf16()).flatten().map(|range| text_range(self.mtm(), range))
        }

        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(&self) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
            None
        }

        #[unsafe(method(setMarkedTextStyle:))]
        fn set_marked_text_style(&self, _style: Option<&NSDictionary<NSAttributedStringKey, AnyObject>>) {}

        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text(&self, text: Option<&NSString>, selected: NSRange) {
            let text = text.map(NSString::to_string).unwrap_or_default();
            with_state(|state| {
                let inputs = text_input::marked_text(state.ime(), text, selected.location..selected.end(), None);
                state.text_input(inputs);
            });
        }

        #[unsafe(method(setAttributedMarkedText:selectedRange:))]
        fn set_attributed_marked_text(&self, marked_text: Option<&NSAttributedString>, selected: NSRange) {
            let (text, runs) = marked_text.map(|marked| (marked.string().to_string(), text_input::attributed_marked_runs(marked))).unwrap_or_default();
            with_state(|state| {
                let inputs = text_input::marked_clauses(state.ime(), text, selected.location..selected.end(), &runs, None);
                state.text_input(inputs);
            });
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            with_state(|state| state.text_input([text_input::unmark_text()]));
        }

        #[unsafe(method_id(beginningOfDocument))]
        fn beginning_of_document(&self) -> Retained<UITextPosition> {
            text_position(self.mtm(), 0)
        }

        #[unsafe(method_id(endOfDocument))]
        fn end_of_document(&self) -> Retained<UITextPosition> {
            text_position(self.mtm(), self.document_len())
        }

        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn text_range_from_position(&self, from: &UITextPosition, to: &UITextPosition) -> Option<Retained<UITextRange>> {
            let (from, to) = (index(from), index(to));
            Some(text_range(self.mtm(), from.min(to)..from.max(to)))
        }

        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_from_position_offset(&self, position: &UITextPosition, offset: NSInteger) -> Option<Retained<UITextPosition>> {
            self.offset_position(index(position), offset)
        }

        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_from_position_in_direction(
            &self, position: &UITextPosition, direction: UITextLayoutDirection, offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            self.offset_position(index(position), if backward(direction) { -offset } else { offset })
        }

        #[unsafe(method(comparePosition:toPosition:))]
        fn compare_position(&self, position: &UITextPosition, other: &UITextPosition) -> NSComparisonResult {
            index(position).cmp(&index(other)).into()
        }

        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset_from_position(&self, from: &UITextPosition, to: &UITextPosition) -> NSInteger {
            index(to) as NSInteger - index(from) as NSInteger
        }

        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<ProtocolObject<dyn UITextInputDelegate>>> {
            self.ivars().input_delegate.borrow().as_ref().and_then(Weak::load)
        }

        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&ProtocolObject<dyn UITextInputDelegate>>) {
            self.ivars().input_delegate.replace(delegate.map(Weak::from));
        }

        #[unsafe(method_id(tokenizer))]
        fn tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
            let tokenizer = self.ivars().tokenizer.borrow_mut().get_or_insert_with(|| unsafe {
                UITextInputStringTokenizer::initWithTextInput(UITextInputStringTokenizer::alloc(self.mtm()), self)
            }).clone();
            ProtocolObject::from_retained(tokenizer)
        }

        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn position_within_range(&self, range: &UITextRange, direction: UITextLayoutDirection) -> Option<Retained<UITextPosition>> {
            let range = bounds(range);
            Some(text_position(self.mtm(), if backward(direction) { range.start } else { range.end }))
        }

        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn character_range_by_extending_position(&self, position: &UITextPosition, direction: UITextLayoutDirection) -> Option<Retained<UITextRange>> {
            let at = index(position);
            let range = if backward(direction) { at.saturating_sub(1)..at } else { at..(at + 1).min(self.document_len()) };
            Some(text_range(self.mtm(), range))
        }

        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn base_writing_direction(&self, _position: &UITextPosition, _direction: UITextStorageDirection) -> NSWritingDirection {
            NSWritingDirection::Natural
        }

        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_base_writing_direction(&self, _direction: NSWritingDirection, _range: &UITextRange) {}

        #[unsafe(method(firstRectForRange:))]
        fn first_rect_for_range(&self, _range: &UITextRange) -> CGRect {
            self.caret_rect()
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect_for_position(&self, _position: &UITextPosition) -> CGRect {
            self.caret_rect()
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects_for_range(&self, _range: &UITextRange) -> Retained<NSArray<UITextSelectionRect>> {
            NSArray::new()
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position_to_point(&self, _point: CGPoint) -> Option<Retained<UITextPosition>> {
            with_state(|state| state.ime().selected_range_utf16().end).map(|at| text_position(self.mtm(), at))
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_position_to_point_within_range(&self, _point: CGPoint, range: &UITextRange) -> Option<Retained<UITextPosition>> {
            Some(text_position(self.mtm(), bounds(range).start))
        }

        #[unsafe(method(beginFloatingCursorAtPoint:))]
        fn begin_floating_cursor(&self, point: CGPoint) {
            self.ivars().slide.set(Some(CaretSlide::new([point.x, point.y])));
        }

        #[unsafe(method(updateFloatingCursorAtPoint:))]
        fn update_floating_cursor(&self, point: CGPoint) {
            let Some(mut slide) = self.ivars().slide.get() else { return };
            let keys = slide.moved([point.x, point.y]);
            self.ivars().slide.set(Some(slide));
            with_state(|state| state.text_input(keys));
        }

        #[unsafe(method(endFloatingCursor))]
        fn end_floating_cursor(&self) {
            self.ivars().slide.set(None);
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range_at_point(&self, _point: CGPoint) -> Option<Retained<UITextRange>> {
            None
        }
    }
);

define_class!(
    #[unsafe(super(UITextPosition, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleTextPosition"]
    #[ivars = usize]
    struct TextPosition;

    unsafe impl NSObjectProtocol for TextPosition {}
);

define_class!(
    #[unsafe(super(UITextRange, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleTextRange"]
    #[ivars = [usize; 2]]
    struct TextRange;

    impl TextRange {
        #[unsafe(method_id(start))]
        fn start(&self) -> Retained<UITextPosition> {
            text_position(self.mtm(), self.ivars()[0])
        }

        #[unsafe(method_id(end))]
        fn end(&self) -> Retained<UITextPosition> {
            text_position(self.mtm(), self.ivars()[1])
        }

        #[unsafe(method(isEmpty))]
        fn is_empty(&self) -> bool {
            self.ivars()[0] == self.ivars()[1]
        }
    }

    unsafe impl NSObjectProtocol for TextRange {}
);

fn text_position(mtm: MainThreadMarker, at: usize) -> Retained<UITextPosition> {
    let position: Retained<TextPosition> = unsafe { msg_send![super(TextPosition::alloc(mtm).set_ivars(at)), init] };
    Retained::into_super(position)
}

fn text_range(mtm: MainThreadMarker, range: Range<usize>) -> Retained<UITextRange> {
    let text_range: Retained<TextRange> = unsafe { msg_send![super(TextRange::alloc(mtm).set_ivars([range.start, range.end])), init] };
    Retained::into_super(text_range)
}

fn index(position: &UITextPosition) -> usize {
    let object: &AnyObject = position.as_ref();
    object.downcast_ref::<TextPosition>().map_or(0, |position| *position.ivars())
}

fn bounds(range: &UITextRange) -> Range<usize> {
    let object: &AnyObject = range.as_ref();
    object.downcast_ref::<TextRange>().map_or(0..0, |range| range.ivars()[0]..range.ivars()[1])
}

fn backward(direction: UITextLayoutDirection) -> bool {
    direction == UITextLayoutDirection::Left || direction == UITextLayoutDirection::Up
}

fn editing() -> bool {
    with_state(|state| state.ime().enabled()).unwrap_or(false)
}

fn press_key(mtm: MainThreadMarker, press: &UIPress, pressed: bool) -> bool {
    let Some(key) = press.key(mtm) else { return false };
    let usage = key.keyCode().0 as i64;
    let code = KeyCode::Hid(usage);
    let (text, base) = (key.characters().to_string(), key.charactersIgnoringModifiers().to_string());
    let flags = key.modifierFlags();
    let modifiers = text_input::hid_key_modifiers(
        [
            flags.contains(UIKeyModifierFlags::Control),
            flags.contains(UIKeyModifierFlags::Shift),
            flags.contains(UIKeyModifierFlags::Alternate),
            flags.contains(UIKeyModifierFlags::Command),
        ],
        usage,
        pressed,
    );
    with_state(|state| state.key(code, &text, &base, modifiers, pressed, false)).unwrap_or(false)
}

fn canvas_paste_kinds() -> DataKinds {
    DataKinds::APP | DataKinds::PNG | DataKinds::SVG | DataKinds::FILES | DataKinds::TEXT
}

fn route_paste_keys() {
    let time_ns = uptime_ns();
    with_state(|state| {
        for key in text_input::paste_key_events() {
            state.route(RouterInput::Key { key, time_ns });
        }
    });
}

fn system_paste_press(mtm: MainThreadMarker, press: &UIPress, pressed: bool, accept: DataKinds) -> bool {
    if !pressed {
        return false;
    }
    press.key(mtm).is_some_and(|key| {
        let code = KeyCode::Hid(key.keyCode().0 as i64);
        let base = key.charactersIgnoringModifiers().to_string();
        text_input::is_system_paste_key(code, &base, key_modifiers(key.modifierFlags()))
            && crate::pasteboard::can_paste(accept, crate::services::current_app_type())
            && with_state(|state| state.own_key(code)).is_some()
    })
}

fn route_presses(mtm: MainThreadMarker, presses: &NSSet<UIPress>, pressed: bool) -> bool {
    if editing() {
        return true;
    }
    presses.iter().fold(false, |unhandled, press| {
        let system_paste = system_paste_press(mtm, &press, pressed, canvas_paste_kinds());
        unhandled | system_paste | (!system_paste && !press_key(mtm, &press, pressed))
    })
}

fn edit_presses(mtm: MainThreadMarker, presses: &NSSet<UIPress>, pressed: bool) -> bool {
    let composing = with_state(|state| state.ime().marked_range_utf16().is_some()).unwrap_or(false);
    presses.iter().fold(false, |unhandled, press| {
        let text_system = system_paste_press(mtm, &press, pressed, DataKinds::TEXT)
            || press.key(mtm).is_some_and(|key| {
                let code = KeyCode::Hid(key.keyCode().0 as i64);
                pressed && text_input::editing_key_goes_to_text_system(code, key_modifiers(key.modifierFlags()), composing)
                    && with_state(|state| state.own_key(code)).is_some()
            });
        unhandled | text_system | (!text_system && !press_key(mtm, &press, pressed))
    })
}

fn key_modifiers(flags: UIKeyModifierFlags) -> KeyModifiers {
    KeyModifiers {
        shift: flags.contains(UIKeyModifierFlags::Shift),
        ctrl: flags.contains(UIKeyModifierFlags::Control),
        alt: flags.contains(UIKeyModifierFlags::Alternate),
        logo: flags.contains(UIKeyModifierFlags::Command),
        ..text_input::no_modifiers()
    }
}

impl TextInputView {
    fn purpose(&self) -> TextFieldKind {
        with_state(|state| state.ime().state().purpose).unwrap_or_default()
    }

    fn document_len(&self) -> usize {
        with_state(|state| state.ime().document_utf16_len()).unwrap_or(0)
    }

    fn offset_position(&self, at: usize, offset: NSInteger) -> Option<Retained<UITextPosition>> {
        let target = at.checked_add_signed(offset).filter(|target| *target <= self.document_len())?;
        Some(text_position(self.mtm(), target))
    }

    fn caret_rect(&self) -> CGRect {
        let caret = with_state(|state| state.ime().state().cursor_rect).unwrap_or_default();
        CGRect::new(CGPoint::new(f64::from(caret.x), f64::from(caret.y)), objc2_core_foundation::CGSize::new(f64::from(caret.width), f64::from(caret.height)))
    }

    fn replace(&self, text: String, range: Option<Range<usize>>) {
        with_state(|state| {
            let inputs = text_input::insert_text(state.ime(), text, range);
            state.text_input(inputs);
        });
    }

    fn notify_text_will_change(&self, text_changed: bool) {
        let Some(delegate) = self.ivars().input_delegate.borrow().as_ref().and_then(Weak::load) else { return };
        let input = ProtocolObject::<dyn UITextInput>::from_ref(self);
        delegate.selectionWillChange(Some(input));
        if text_changed {
            delegate.textWillChange(Some(input));
        }
    }

    fn notify_text_did_change(&self, text_changed: bool) {
        let Some(delegate) = self.ivars().input_delegate.borrow().as_ref().and_then(Weak::load) else { return };
        let input = ProtocolObject::<dyn UITextInput>::from_ref(self);
        if text_changed {
            delegate.textDidChange(Some(input));
        }
        delegate.selectionDidChange(Some(input));
    }

    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TextInputIvars::default());
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setAutoresizingMask(UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight);
        view
    }

    fn set_editing(&self, editing: bool) {
        self.ivars().permitted.set(editing);
        if editing {
            self.reloadInputViews();
            self.becomeFirstResponder();
        } else {
            self.resignFirstResponder();
        }
    }
}

impl CtkView {
    fn sample_canvas(&self, size: Option<[f64; 2]>) -> CanvasPlacement {
        let size = size.unwrap_or_else(|| { let b = self.bounds(); [b.size.width, b.size.height] });
        let scale = unsafe { self.traitCollection().displayScale() }.max(1.0);
        let rotation = self.window().and_then(|w| w.windowScene())
            .and_then(|s| interface_rotation(unsafe { msg_send![&*s, interfaceOrientation] }))
            .or_else(|| self.ivars().placed.get().and_then(|p| p.rotation));
        CanvasPlacement::new(size, scale, rotation)
    }

    fn end_turn(&self, token: Option<&Rc<()>>) -> bool { self.ivars().turn.borrow_mut().end(token) }

    fn place_canvas(&self, layers: &crate::layers::LayerTree, p: CanvasPlacement, target_ab: Option<[f64; 2]>) {
        self.ivars().placed.set(Some(p));
        let Some(host) = self.ivars().canvas_host.borrow().clone() else { return };
        let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(p.bounds_size[0], p.bounds_size[1]));
        let center = CGPoint::new(p.center[0], p.center[1]);
        let sync = block2::StackBlock::new(|| {
            if host.bounds() != bounds { host.setBounds(bounds); }
            layers.resize(p.bounds_size, p.scale, p.quarter_turns());
            if target_ab.is_none() {
                host.setCenter(center);
                let [a, b, c, d] = p.transform;
                host.setTransform(CGAffineTransform { a, b, c, d, tx: 0.0, ty: 0.0 });
            }
        });
        let _: () = unsafe { msg_send![objc2::class!(UIView), performWithoutAnimation: &*sync] };
        if let Some(target_ab) = target_ab {
            let key = NSString::from_str("transform.rotation.z");
            let angle: Option<Retained<NSNumber>> = unsafe { msg_send![&host.layer(), valueForKeyPath: &*key] };
            let end = animated_rotation_endpoint(angle.map_or(0.0, |n| n.doubleValue()), target_ab, p.quarter_turns());
            host.setCenter(center);
            let _: () = unsafe { msg_send![&host.layer(), setValue: &*NSNumber::numberWithDouble(end), forKeyPath: &*key] };
        }
    }

    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars::default());
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let target: &AnyObject = &view;
        let hover = unsafe { UIHoverGestureRecognizer::initWithTarget_action(UIHoverGestureRecognizer::alloc(mtm), Some(target), Some(sel!(pencilHovered:))) };
        hover.setAllowedTouchTypes(&NSArray::from_retained_slice(&[NSNumber::new_isize(UITouchType::Pencil.0)]));
        view.addGestureRecognizer(&hover);
        view.add_pointer_recognizers(mtm, target);
        let drops = DropTarget::new(mtm);
        let interaction = UIDropInteraction::initWithDelegate(UIDropInteraction::alloc(mtm), ProtocolObject::from_ref(&*drops));
        view.addInteraction(ProtocolObject::from_ref(&*interaction));
        view.ivars().drops.replace(Some(drops));
        let scribble = ScribbleGate::new(mtm);
        let interaction = UIScribbleInteraction::initWithDelegate(UIScribbleInteraction::alloc(mtm), ProtocolObject::from_ref(&*scribble));
        view.addInteraction(ProtocolObject::from_ref(&*interaction));
        view.ivars().scribble.replace(Some(scribble));
        if device_idiom(UIDevice::currentDevice(mtm).userInterfaceIdiom()) == DeviceIdiom::Pad {
            let gestures = PencilGestures::new(mtm);
            let interaction = UIPencilInteraction::initWithDelegate(UIPencilInteraction::alloc(mtm), ProtocolObject::from_ref(&*gestures));
            view.addInteraction(ProtocolObject::from_ref(&*interaction));
            view.ivars().pencil_gestures.replace(Some(gestures));
        }
        view.observe_keyboard();
        view
    }

    fn observe_keyboard(&self) {
        let Some(center) = AnyClass::get(c"NSNotificationCenter") else { return };
        let center: Retained<AnyObject> = unsafe { msg_send![center, defaultCenter] };
        for name in [KEYBOARD_WILL_CHANGE_FRAME, KEYBOARD_WILL_HIDE] {
            let _: () = unsafe {
                msg_send![&*center, addObserver: self, selector: sel!(keyboardFrameChanged:), name: &*NSString::from_str(name), object: Option::<&AnyObject>::None]
            };
        }
    }

    fn stop_observing_keyboard(&self) {
        let Some(center) = AnyClass::get(c"NSNotificationCenter") else { return };
        let center: Retained<AnyObject> = unsafe { msg_send![center, defaultCenter] };
        let _: () = unsafe { msg_send![&*center, removeObserver: self] };
    }

    fn keyboard_overlap(&self, notification: &AnyObject) -> f64 {
        let info: Option<Retained<NSDictionary<NSString, AnyObject>>> = unsafe { msg_send![notification, userInfo] };
        let frame = info.and_then(|info| info.objectForKey(&NSString::from_str("UIKeyboardFrameEndUserInfoKey")));
        let (Some(frame), Some(screen)) = (frame, self.window().and_then(|window| window.windowScene()).map(|scene| scene.screen())) else { return 0. };
        let frame: CGRect = unsafe { msg_send![&*frame, CGRectValue] };
        let frame = self.convertRect_fromCoordinateSpace(frame, &screen.coordinateSpace());
        let bounds = self.bounds();
        crate::insets::keyboard_overlap(
            [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height],
            [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height],
        )
    }

    fn tilt_frame(&self) -> Option<[[f32; 2]; 2]> {
        let native = self.window()?.windowScene()?.screen().fixedCoordinateSpace();
        let origin = self.convertPoint_fromCoordinateSpace(CGPoint::new(0., 0.), &native);
        let axis = |x, y| {
            let point = self.convertPoint_fromCoordinateSpace(CGPoint::new(x, y), &native);
            [(point.x - origin.x) as f32, (point.y - origin.y) as f32]
        };
        Some([axis(1., 0.), axis(0., 1.)])
    }

    fn pencil_touch(&self, touch: &UITouch) -> PencilTouch {
        let point = touch.preciseLocationInView(Some(self));
        let observed = PencilTouch {
            location: [point.x, point.y],
            pressure: pencil::pressure(touch.force(), touch.maximumPossibleForce()),
            altitude: touch.altitudeAngle(),
            azimuth: touch.azimuthAngleInView(Some(self)),
            time_ns: seconds_to_ns(touch.timestamp()),
            update: touch.estimationUpdateIndex().map(|index| index.unsignedLongLongValue()),
            estimated: touch.estimatedProperties().0 as u8,
            expecting: touch.estimatedPropertiesExpectingUpdates().0 as u8,
            ..PencilTouch::default()
        };
        let rolls = touch.respondsToSelector(sel!(rollAngle));
        PencilTouch { roll: if rolls { pencil::uikit_roll(touch.rollAngle()) } else { 0. }, ..observed }
    }

    fn route_pencil(&self, touch: &UITouch, event: Option<&UIEvent>, phase: PointerPhase) {
        let phase = match phase {
            PointerPhase::Down => PenPhase::Down,
            PointerPhase::Move => PenPhase::Move,
            PointerPhase::Up => PenPhase::Up,
            PointerPhase::Cancel | PointerPhase::Leave => PenPhase::Cancel,
        };
        let Some(scale) = with_state(|state| f64::from(state.scale())) else { return };
        let observe = |touches: Option<Retained<NSArray<UITouch>>>| touches.map(|touches| touches.iter().map(|touch| self.pencil_touch(&touch)).collect::<Vec<_>>());
        let coalesced = observe(event.and_then(|event| event.coalescedTouchesForTouch(touch)))
            .filter(|touches| !touches.is_empty())
            .unwrap_or_else(|| vec![self.pencil_touch(touch)]);
        let predicted = observe(event.and_then(|event| event.predictedTouchesForTouch(touch))).unwrap_or_default();
        let mut pencil = self.ivars().pencil.borrow_mut();
        if phase == PenPhase::Down && let Some(frame) = self.tilt_frame() {
            pencil.align(frame);
        }
        let key = touch as *const UITouch as usize;
        pencil.touches(key, phase, &coalesced, &predicted, scale, uptime_ns(), |batch| {
            with_state(|state| state.contact(batch));
        });
    }

    fn add_pointer_recognizers(&self, mtm: MainThreadMarker, target: &AnyObject) {
        let pointer = NSArray::from_retained_slice(&[NSNumber::new_isize(UITouchType::IndirectPointer.0)]);
        let hover = unsafe { UIHoverGestureRecognizer::initWithTarget_action(UIHoverGestureRecognizer::alloc(mtm), Some(target), Some(sel!(pointerHovered:))) };
        hover.setAllowedTouchTypes(&pointer);
        self.addGestureRecognizer(&hover);
        let recognizers: [(&AnyClass, Sel, &NSArray<NSNumber>, Option<isize>); 4] = [
            (UIPinchGestureRecognizer::class(), sel!(trackpadPinched:), &pointer, None),
            (UIRotationGestureRecognizer::class(), sel!(trackpadRotated:), &pointer, None),
            (UIPanGestureRecognizer::class(), sel!(trackpadScrolled:), &NSArray::new(), Some(SCROLL_TYPES_CONTINUOUS)),
            (UIPanGestureRecognizer::class(), sel!(wheelScrolled:), &NSArray::new(), Some(SCROLL_TYPES_DISCRETE)),
        ];
        for (class, action, touch_types, scroll_mask) in recognizers {
            let recognizer: Retained<UIGestureRecognizer> = unsafe { msg_send![msg_send![class, alloc], initWithTarget: target, action: action] };
            recognizer.setAllowedTouchTypes(touch_types);
            recognizer.setCancelsTouchesInView(false);
            let _: () = unsafe { msg_send![&*recognizer, setDelegate: target] };
            if let Some(mask) = scroll_mask {
                let _: () = unsafe { msg_send![&*recognizer, setAllowedScrollTypesMask: mask] };
            }
            self.addGestureRecognizer(&recognizer);
        }
    }

    fn route_pan_scroll(&self, recognizer: &UIPanGestureRecognizer, source: ScrollSource) {
        let moved = recognizer.translationInView(Some(self));
        recognizer.setTranslation_inView(CGPoint::new(0., 0.), Some(self));
        let phase = match recognizer.state() {
            UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed => ScrollPhase::Update,
            UIGestureRecognizerState::Ended => ScrollPhase::End,
            _ => ScrollPhase::Cancel,
        };
        let motion = ScrollMotion {
            source,
            delta: ScrollDelta::Pixels([-moved.x as f32, -moved.y as f32]),
            phase,
            host_momentum: false,
        };
        let point = recognizer.locationInView(Some(self));
        with_state(|state| state.scroll([point.x as f32, point.y as f32], motion, text_input::no_modifiers(), uptime_ns()));
    }

    fn trackpad(&self, recognizer: &UIGestureRecognizer, part: GesturePart, factor: f32, rotation_radians: f32) {
        let stage = match recognizer.state() {
            UIGestureRecognizerState::Began => GestureStage::Began,
            UIGestureRecognizerState::Changed => GestureStage::Changed,
            UIGestureRecognizerState::Ended => GestureStage::Ended,
            _ => GestureStage::Cancelled,
        };
        let Some(scale_factor) = with_state(|state| state.scale()) else { return };
        let point = recognizer.locationInView(Some(self));
        let step = GestureStep {
            part, stage, factor, rotation_radians, origin_logical: [point.x as f32, point.y as f32],
            scale_factor, time_ns: uptime_ns(), explicit_end: true,
        };
        for pinch in self.ivars().gesture.borrow_mut().step(step).into_iter().flatten() {
            with_state(|state| state.route(pinch));
        }
    }

    fn points(&self, touch: &UITouch, event: Option<&UIEvent>, phase: PointerPhase) -> Vec<([f32; 2], u64)> {
        let point = |sample: &UITouch| {
            let point = sample.locationInView(Some(self));
            ([point.x as f32, point.y as f32], seconds_to_ns(sample.timestamp()))
        };
        (phase == PointerPhase::Move)
            .then(|| event.and_then(|event| event.coalescedTouchesForTouch(touch)))
            .flatten()
            .filter(|samples| samples.count() > 0)
            .map_or_else(|| vec![point(touch)], |samples| samples.iter().map(|sample| point(&sample)).collect())
    }

    fn route_pointer(&self, touch: &UITouch, event: Option<&UIEvent>, phase: PointerPhase) {
        let modifiers = event.map_or_else(text_input::no_modifiers, |event| key_modifiers(unsafe { msg_send![event, modifierFlags] }));
        let pressed = match phase {
            PointerPhase::Down => {
                let buttons: isize = event.map_or(0, |event| unsafe { msg_send![event, buttonMask] });
                let button = if buttons & SECONDARY_BUTTON != 0 { MouseButton::Secondary } else { MouseButton::Primary };
                self.ivars().pointer_button.set(Some(button));
                Some((button, true))
            }
            PointerPhase::Move => None,
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => self.ivars().pointer_button.take().map(|button| (button, false)),
        };
        let points = self.points(touch, event, phase);
        with_state(|state| for (position, time_ns) in points {
            match pressed {
                Some((button, pressed)) => state.pointer_button(button, pressed, position, modifiers, time_ns),
                None => state.pointer_move(position, modifiers, time_ns),
            }
        });
    }

    fn route(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>, phase: PointerPhase) {
        let mut fingers = Vec::new();
        for touch in touches.iter() {
            if touch.r#type() == UITouchType::Pencil {
                self.route_pencil(&touch, event, phase);
                continue;
            }
            if touch.r#type() == UITouchType::IndirectPointer {
                self.route_pointer(&touch, event, phase);
                continue;
            }
            fingers.push((&*touch as *const UITouch as usize, self.points(&touch, event, phase)));
        }
        let lifted = matches!(phase, PointerPhase::Up | PointerPhase::Cancel);
        let frame = self.ivars().fingers.borrow_mut().frame(lifted, fingers);
        if !frame.is_empty() {
            with_state(|state| state.touches(frame.into_iter().map(|sample| (sample.slot, phase, sample.position, sample.time_ns)).collect()));
        }
    }
}

#[derive(Default)]
struct DropIvars {
    drag: RefCell<DragSession>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleScribbleGate"]
    struct ScribbleGate;

    unsafe impl NSObjectProtocol for ScribbleGate {}

    unsafe impl UIScribbleInteractionDelegate for ScribbleGate {
        #[unsafe(method(scribbleInteraction:shouldBeginAtLocation:))]
        fn should_begin(&self, _interaction: &UIScribbleInteraction, _location: CGPoint) -> bool {
            editing()
        }
    }
);

impl ScribbleGate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkApplePencilGestures"]
    struct PencilGestures;

    unsafe impl NSObjectProtocol for PencilGestures {}

    unsafe impl UIPencilInteractionDelegate for PencilGestures {
        #[unsafe(method(pencilInteraction:didReceiveTap:))]
        fn tapped(&self, _interaction: &UIPencilInteraction, tap: &UIPencilInteractionTap) {
            send_pencil_gesture(self.mtm(), PencilGesture::DoubleTap, hover_position(tap.hoverPose()));
        }

        #[unsafe(method(pencilInteraction:didReceiveSqueeze:))]
        fn squeezed(&self, _interaction: &UIPencilInteraction, squeeze: &UIPencilInteractionSqueeze) {
            if squeeze.phase() == UIPencilInteractionPhase::Ended {
                send_pencil_gesture(self.mtm(), PencilGesture::Squeeze, hover_position(squeeze.hoverPose()));
            }
        }
    }
);

impl PencilGestures {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

fn pencil_preferred_action(action: UIPencilPreferredAction) -> PencilPreferredAction {
    match action {
        UIPencilPreferredAction::SwitchEraser => PencilPreferredAction::SwitchEraser,
        UIPencilPreferredAction::SwitchPrevious => PencilPreferredAction::SwitchPrevious,
        UIPencilPreferredAction::ShowColorPalette => PencilPreferredAction::ShowColorPalette,
        UIPencilPreferredAction::ShowInkAttributes => PencilPreferredAction::ShowInkAttributes,
        UIPencilPreferredAction::ShowContextualPalette => PencilPreferredAction::ShowToolPalette,
        UIPencilPreferredAction::RunSystemShortcut => PencilPreferredAction::RunSystemShortcut,
        _ => PencilPreferredAction::Ignore,
    }
}

fn read_pencil_settings(mtm: MainThreadMarker) -> Option<PencilSettings> {
    if device_idiom(UIDevice::currentDevice(mtm).userInterfaceIdiom()) != DeviceIdiom::Pad {
        return None;
    }
    Some(PencilSettings {
        double_tap: pencil_preferred_action(UIPencilInteraction::preferredTapAction(mtm)),
        squeeze: pencil_preferred_action(UIPencilInteraction::preferredSqueezeAction(mtm)),
    })
}

pub(crate) fn report_pencil_settings(mtm: MainThreadMarker) {
    if let Some(settings) = read_pencil_settings(mtm) {
        with_state(|state| state.pencil_settings(settings));
    }
}

fn hover_position(pose: Option<Retained<UIPencilHoverPose>>) -> Option<[f32; 2]> {
    let point = pose?.location();
    let pos = [point.x as f32, point.y as f32];
    pos.iter().all(|v| v.is_finite()).then_some(pos)
}

fn send_pencil_gesture(mtm: MainThreadMarker, gesture: PencilGesture, position_logical: Option<[f32; 2]>) {
    if let Some(settings) = read_pencil_settings(mtm) {
        with_state(|state| state.pencil_gesture(settings, gesture, position_logical));
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleDropTarget"]
    #[ivars = DropIvars]
    struct DropTarget;

    unsafe impl NSObjectProtocol for DropTarget {}

    unsafe impl UIDropInteractionDelegate for DropTarget {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn can_handle(&self, _interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) -> bool {
            session.hasItemsConformingToTypeIdentifiers(&NSArray::from_retained_slice(&[NSString::from_str(crate::drop::DROPPED_DATA)]))
        }

        #[unsafe(method(dropInteraction:sessionDidEnter:))]
        fn entered(&self, interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) {
            self.ivars().drag.replace(crate::drop::files());
            self.route(interaction, session, DropPhase::Enter);
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn updated(&self, interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) -> Retained<UIDropProposal> {
            let operation = if self.route(interaction, session, DropPhase::Move) { UIDropOperation::Copy } else { UIDropOperation::Forbidden };
            UIDropProposal::initWithDropOperation(UIDropProposal::alloc(MainThreadMarker::from(self)), operation)
        }

        #[unsafe(method(dropInteraction:sessionDidExit:))]
        fn exited(&self, interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) {
            self.route(interaction, session, DropPhase::Leave);
            self.ivars().drag.take();
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn perform_drop(&self, interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) {
            let drag = self.ivars().drag.take();
            if !drag.accepts() { return; }
            let position = location(interaction, session);
            let providers: Vec<_> = session.items().iter().map(|item| item.itemProvider()).collect();
            let gathered = Arc::new(Mutex::new(crate::drop::Kept::new(providers.len())));
            for (item, provider) in providers.into_iter().enumerate() {
                let (gathered, drag) = (Arc::clone(&gathered), drag.clone());
                let kept = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
                    let file = unsafe { url.as_ref() }.and_then(|url| url.path())
                        .and_then(|path| crate::drop::keep(std::path::Path::new(&path.to_string())).ok());
                    if let Some(files) = gathered.lock().unwrap().answer(item, file) {
                        let input = drag.input(DropPhase::Drop, position, Some(files), uptime_ns());
                        dispatch2::DispatchQueue::main().exec_async(move || { with_state(|state| state.route(RouterInput::Drop(input))); });
                    }
                });
                let _ = unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(crate::drop::DROPPED_DATA), &kept) };
            }
        }
    }
);

impl DropTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropIvars::default());
        unsafe { msg_send![super(this), init] }
    }

    fn route(&self, interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>, phase: DropPhase) -> bool {
        let drag = self.ivars().drag.borrow().clone();
        let input = drag.input(phase, location(interaction, session), None, uptime_ns());
        with_state(|state| state.route(RouterInput::Drop(input)));
        drag.accepts()
    }
}

fn location(interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) -> [f32; 2] {
    interaction.view().map_or([0., 0.], |view| {
        let point = session.locationInView(&view);
        [point.x as f32, point.y as f32]
    })
}

fn device_idiom(idiom: UIUserInterfaceIdiom) -> DeviceIdiom {
    match idiom {
        UIUserInterfaceIdiom::Unspecified => DeviceIdiom::Unspecified,
        UIUserInterfaceIdiom::Pad => DeviceIdiom::Pad,
        _ => DeviceIdiom::Other,
    }
}

pub fn is_ipad() -> bool {
    dispatch2::run_on_main(|mtm| device_idiom(UIDevice::currentDevice(mtm).userInterfaceIdiom()) == DeviceIdiom::Pad)
}

fn ui_rect_edge(edges: DeferredEdges) -> UIRectEdge {
    let mut rect_edge = UIRectEdge::None;
    if edges.contains(DeferredEdges::TOP) { rect_edge |= UIRectEdge::Top; }
    if edges.contains(DeferredEdges::LEFT) { rect_edge |= UIRectEdge::Left; }
    if edges.contains(DeferredEdges::BOTTOM) { rect_edge |= UIRectEdge::Bottom; }
    if edges.contains(DeferredEdges::RIGHT) { rect_edge |= UIRectEdge::Right; }
    rect_edge
}

fn ui_status_bar_style(style: StatusBarStyle) -> UIStatusBarStyle {
    match style {
        StatusBarStyle::Default => UIStatusBarStyle::Default,
        StatusBarStyle::LightContent => UIStatusBarStyle::LightContent,
        StatusBarStyle::DarkContent => UIStatusBarStyle::DarkContent,
    }
}

fn is_rotation_transform(transform: CGAffineTransform) -> bool {
    transform.b.abs() > 1e-3
        || transform.c.abs() > 1e-3
        || (transform.a < -0.5
            && transform.d < -0.5
            && (transform.a * transform.d - transform.b * transform.c - 1.0).abs() < 1e-2)
}

struct ImmersiveIvars {
    system_bars: Cell<Option<SystemBars>>,
}

define_class!(
    #[unsafe(super(UIViewController, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleViewController"]
    #[ivars = ImmersiveIvars]
    struct ImmersiveController;

    impl ImmersiveController {
        #[unsafe(method(prefersStatusBarHidden))]
        fn prefers_status_bar_hidden(&self) -> bool {
            self.overlay_policy().prefers_status_bar_hidden
        }

        #[unsafe(method(preferredStatusBarStyle))]
        fn preferred_status_bar_style(&self) -> UIStatusBarStyle {
            ui_status_bar_style(self.overlay_policy().preferred_status_bar_style)
        }

        #[unsafe(method(preferredStatusBarUpdateAnimation))]
        fn preferred_status_bar_update_animation(&self) -> UIStatusBarAnimation {
            UIStatusBarAnimation::Fade
        }

        #[unsafe(method(prefersHomeIndicatorAutoHidden))]
        fn prefers_home_indicator_auto_hidden(&self) -> bool {
            self.overlay_policy().prefers_home_indicator_auto_hidden
        }

        #[unsafe(method(preferredScreenEdgesDeferringSystemGestures))]
        fn preferred_screen_edges_deferring_system_gestures(&self) -> UIRectEdge {
            ui_rect_edge(self.overlay_policy().deferred_screen_edges)
        }

        #[unsafe(method(viewDidAppear:))]
        fn view_did_appear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewDidAppear: animated] };
            self.refresh_system_overlays();
        }

        #[unsafe(method(viewWillTransitionToSize:withTransitionCoordinator:))]
        fn view_will_transition_to_size(&self, size: CGSize, coordinator: &AnyObject) {
            let target: CGAffineTransform = unsafe { msg_send![coordinator, targetTransform] };
            let view = is_rotation_transform(target).then(|| self.ctk_view()).flatten();
            let token = view.as_ref().map(|v| v.ivars().turn.borrow_mut().begin());
            let _: () = unsafe { msg_send![super(self), viewWillTransitionToSize: size, withTransitionCoordinator: coordinator] };
            let (Some(view), Some(token)) = (view, token) else { return };
            let dest = [size.width, size.height];
            let ab = [target.a, target.b];
            let (v1, t1) = (view.clone(), Rc::clone(&token));
            let alongside = RcBlock::new(move |_: *mut AnyObject| {
                if !v1.ivars().turn.borrow().is_current(&t1) { return; }
                if let Some(w) = shell::native_window() {
                    v1.place_canvas(w.layers(), v1.sample_canvas(Some(dest)), Some(ab));
                    with_state(|state| state.publish_layout(uptime_ns()));
                }
            });
            let completion = RcBlock::new(move |_: *mut AnyObject| {
                if view.end_turn(Some(&token)) { shell::layout_changed(); }
            });
            let _: bool = unsafe { msg_send![coordinator, animateAlongsideTransition: &*alongside, completion: &*completion] };
        }

        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            if action == sel!(paste:) {
                crate::pasteboard::can_paste(canvas_paste_kinds(), crate::services::current_app_type())
            } else {
                unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] }
            }
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            crate::pasteboard::begin_system_paste(canvas_paste_kinds(), crate::services::current_app_type());
            route_paste_keys();
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if route_presses(self.mtm(), presses, true) {
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if route_presses(self.mtm(), presses, false) {
                let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if route_presses(self.mtm(), presses, false) {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
            }
        }
    }
);

impl ImmersiveController {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ImmersiveIvars { system_bars: Cell::new(None) });
        unsafe { msg_send![super(this), init] }
    }

    fn ctk_view(&self) -> Option<Retained<CtkView>> {
        self.viewIfLoaded().and_then(|v| v.downcast::<CtkView>().ok())
    }

    fn set_system_bars(&self, bars: SystemBars) -> Option<bool> {
        let previous = self.ivars().system_bars.get();
        if previous == Some(bars) {
            return None;
        }
        self.ivars().system_bars.set(Some(bars));
        Some(previous.map_or(bars.status_visible, |prev| prev.status_visible != bars.status_visible))
    }

    fn overlay_policy(&self) -> SystemOverlayPolicy {
        let trait_idiom = device_idiom(unsafe { self.traitCollection().userInterfaceIdiom() });
        let fallback = device_idiom(UIDevice::currentDevice(self.mtm()).userInterfaceIdiom());
        SystemOverlayPolicy::for_idiom(DeviceIdiom::resolve(trait_idiom, fallback))
            .with_system_bars(self.ivars().system_bars.get())
    }

    fn refresh_system_overlays(&self) {
        self.refresh_system_overlays_animated(false);
    }

    fn refresh_system_overlays_animated(&self, animated: bool) {
        let controller = self.retain();
        let update = move || controller.setNeedsStatusBarAppearanceUpdate();
        if animated {
            let block = RcBlock::new(update);
            let _: () = unsafe {
                msg_send![objc2::class!(UIView), animateWithDuration: 0.2_f64, animations: &*block]
            };
        } else {
            update();
        }
        self.setNeedsUpdateOfHomeIndicatorAutoHidden();
        self.setNeedsUpdateOfScreenEdgesDeferringSystemGestures();
    }
}

fn for_each_scene_controller(scene: &UIWindowScene, mut apply: impl FnMut(&ImmersiveController)) {
    for window in scene.windows().iter() {
        if let Some(controller) = window.rootViewController()
            && let Ok(controller) = controller.downcast::<ImmersiveController>()
        {
            apply(&controller);
        }
    }
}

struct NativeInput {
    controller: Retained<ImmersiveController>,
    text: Retained<TextInputView>,
}

impl NativeInput {
    fn will_change(&self, text_changed: bool) {
        if self.text.isFirstResponder() {
            self.text.notify_text_will_change(text_changed);
        }
    }

    fn request(&self, keyboard: Option<KeyboardRequest>, reset: bool, document_changed: bool, text_changed: bool) {
        if keyboard != Some(KeyboardRequest::Hide) && self.text.isFirstResponder() && (reset || document_changed) {
            self.text.notify_text_did_change(text_changed);
        }
        if let Some(request) = keyboard {
            let editing = request == KeyboardRequest::Show;
            self.text.set_editing(editing);
            if !editing { self.controller.becomeFirstResponder(); }
        }
    }

    fn close(&self) {
        self.text.set_editing(false);
        self.text.ivars().input_delegate.take();
        self.text.ivars().tokenizer.take();
        self.text.removeFromSuperview();
    }
}

struct UpdateIvars {
    vsync: Arc<Vsync>,
    refresh: RefCell<RefreshEstimate>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleUpdateTarget"]
    #[ivars = UpdateIvars]
    struct UpdateTarget;

    impl UpdateTarget {
        #[unsafe(method(update:))]
        fn update(&self, link: &UIUpdateLink) {
            let Some(info) = link.currentUpdateInfo() else { return };
            let expected_present_ns = seconds_to_ns(info.estimatedPresentationTime());
            let period_ns = self.ivars().refresh.borrow_mut().observe(expected_present_ns).unwrap_or(FALLBACK_PERIOD_NS);
            let deadline_ns = seconds_to_ns(info.completionDeadlineTime()).min(expected_present_ns);
            self.ivars().vsync.frame(FrameTarget { expected_present_ns, deadline_ns, period_ns });
        }
    }
);

struct ImmediateUpdates {
    link: Retained<UIUpdateLink>,
    _target: Retained<UpdateTarget>,
}

impl ImmediateUpdates {
    fn start(mtm: MainThreadMarker, scene: &UIWindowScene, range: CAFrameRateRange, vsync: &Arc<Vsync>) -> Self {
        let target = UpdateTarget::alloc(mtm).set_ivars(UpdateIvars { vsync: Arc::clone(vsync), refresh: RefCell::default() });
        let target: Retained<UpdateTarget> = unsafe { msg_send![super(target), init] };
        let link = UIUpdateLink::updateLinkForWindowScene(scene);
        link.setPreferredFrameRateRange(range);
        link.setWantsImmediatePresentation(true);
        unsafe { link.addActionToPhase_target_selector(&UIUpdateActionPhase::afterEventDispatch(mtm), &target, sel!(update:)) };
        link.setRequiresContinuousUpdates(true);
        link.setEnabled(true);
        Self { link, _target: target }
    }

    fn stop(&self) {
        self.link.setEnabled(false);
        self.link.setRequiresContinuousUpdates(false);
    }
}

impl Drop for ImmediateUpdates {
    fn drop(&mut self) { self.stop(); }
}

struct UIKitWindow {
    updates: Option<ImmediateUpdates>,
    input: NativeInput,
    layers: crate::layers::LayerTree,
    view: Retained<CtkView>,
    window: Retained<UIWindow>,
    closed: Cell<bool>,
}

fn interface_rotation(orientation: isize) -> Option<DisplayRotation> {
    match orientation {
        1 => Some(DisplayRotation::R0),
        3 => Some(DisplayRotation::R90),
        2 => Some(DisplayRotation::R180),
        4 => Some(DisplayRotation::R270),
        _ => None,
    }
}

impl UIKitWindow {
    fn status_bar_height(&self) -> f32 {
        let Some(scene) = self.window.windowScene() else { return 0.0 };
        let manager: Option<Retained<AnyObject>> = unsafe { msg_send![&*scene, statusBarManager] };
        let Some(manager) = manager else { return 0.0 };
        let frame: CGRect = unsafe { msg_send![&*manager, statusBarFrame] };
        if frame.size.height.is_finite() && frame.size.height > 0.0 {
            frame.size.height as f32
        } else {
            0.0
        }
    }
}

impl Drop for UIKitWindow {
    fn drop(&mut self) { self.close(); }
}

impl NativeWindow for UIKitWindow {
    fn layers(&self) -> &crate::layers::LayerTree { &self.layers }

    fn refresh_canvas(&self) -> bool {
        let sampled = self.view.sample_canvas(None);
        let action = self.view.ivars().turn.borrow().refresh(self.view.ivars().placed.get(), sampled);
        if action == Refresh::Place { self.view.place_canvas(&self.layers, sampled, None); }
        action != Refresh::Skip
    }

    fn logical_size(&self) -> [f64; 2] {
        self.view.ivars().placed.get().unwrap().size
    }

    fn scale(&self) -> f64 {
        self.view.ivars().placed.get().unwrap().scale
    }

    fn display_density(&self) -> ctk::DisplayDensity {
        let idiom = DeviceIdiom::resolve(
            device_idiom(unsafe { self.view.traitCollection().userInterfaceIdiom() }),
            device_idiom(UIDevice::currentDevice(self.view.mtm()).userInterfaceIdiom()),
        );
        let ppi = match idiom {
            DeviceIdiom::Pad => ctk::DisplayDensity::IOS_PAD_LOGICAL_PPI,
            _ => ctk::DisplayDensity::IOS_PHONE_LOGICAL_PPI,
        };
        ctk::DisplayDensity::from_logical_ppi(ppi)
    }

    fn window_state(&self) -> WindowState {
        let safe = self.view.safeAreaInsets();
        let placed = self.view.ivars().placed.get().unwrap();
        let (size, rotation) = (placed.size, placed.rotation);
        let landscape = size[0] > size[1];
        let edges = |top: f64, right: f64, bottom: f64, left: f64| EdgeInsets { top: top as f32, right: right as f32, bottom: bottom as f32, left: left as f32 };
        let safe_area = edges(safe.top, safe.right, safe.bottom, safe.left);
        let keyboard = self.view.ivars().keyboard.get() as f32;
        let status_bar_h = self.status_bar_height();
        let orientation = rotation.map_or(if landscape { 3 } else { 1 }, |r| [1, 3, 2, 4][r.quarter_turns() as usize]);
        let smallest = match self.window.windowScene() {
            Some(scene) => {
                let screen = scene.screen().bounds();
                screen.size.width.min(screen.size.height) as f32
            }
            None => size[0].min(size[1]) as f32,
        };
        let phone = FormFactor::from_smallest_display_width(smallest) == FormFactor::Phone;
        let insets = crate::insets::uikit_window_insets(phone, orientation, landscape, safe_area, keyboard, status_bar_h);
        WindowState {
            insets,
            maximized: false,
            fullscreen: true,
            tiled: NATIVE_FRAME,
            capabilities: WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false },
            rotation,
        }
    }

    fn apply(&self, command: &ShellCmd) {
        if let ShellCmd::SetSystemBars(bars) = *command
            && let Some(visibility_changed) = self.input.controller.set_system_bars(bars)
        {
            self.input.controller.refresh_system_overlays_animated(true);
            if visibility_changed {
                shell::layout_changed();
            }
        }
    }

    fn set_cursor(&self, _icon: CursorIcon) {}

    fn set_titlebar_band(&self, _band: f32) {}

    fn start_move(&self) {}

    fn accessibility_view(&self) -> *mut std::ffi::c_void {
        Retained::as_ptr(&self.view).cast_mut().cast()
    }

    fn close(&self) {
        if self.closed.replace(true) { return; }
        self.view.end_turn(None);
        if let Some(updates) = &self.updates { updates.stop(); }
        self.view.stop_observing_keyboard();
        self.input.close();
        self.layers.detach();
        if let Some(host) = self.view.ivars().canvas_host.take() { host.removeFromSuperview(); }
        self.window.setHidden(true);
        self.window.setRootViewController(None);
    }

    fn text_input_will_change(&self, text_changed: bool) {
        self.input.will_change(text_changed);
    }

    fn text_input_changed(&self, keyboard: Option<KeyboardRequest>, reset: bool, document_changed: bool, text_changed: bool) {
        self.input.request(keyboard, reset, document_changed, text_changed);
    }

    fn display_sample(&self) -> crate::display::DisplaySample {
        let Some(screen) = self.window.windowScene().map(|scene| scene.screen()) else { return Default::default() };
        let gamut: isize = unsafe { msg_send![&*self.view.traitCollection(), displayGamut] };
        crate::display::DisplaySample::new(screen.currentEDRHeadroom(), screen.potentialEDRHeadroom(), gamut == DISPLAY_GAMUT_P3)
    }

    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) {
        let mtm = MainThreadMarker::from(&*self.window);
        let (picker, placeholder) = match &request.mode {
            FileChooserMode::Open { multiple } => {
                let types = crate::services::content_types(&crate::services::chooser_extensions(&request.filters));
                let picker: Retained<UIDocumentPickerViewController> =
                    unsafe { msg_send![UIDocumentPickerViewController::alloc(mtm), initForOpeningContentTypes: &*types, asCopy: false] };
                picker.setAllowsMultipleSelection(*multiple);
                (picker, None)
            }
            FileChooserMode::OpenFolder => {
                let types = crate::services::folder_content_types();
                let picker: Retained<UIDocumentPickerViewController> =
                    unsafe { msg_send![UIDocumentPickerViewController::alloc(mtm), initForOpeningContentTypes: &*types, asCopy: false] };
                picker.setAllowsMultipleSelection(false);
                (picker, None)
            }
            FileChooserMode::Save { name } => match crate::services::save_placeholder(&crate::services::save_name(name, &request.filters)) {
                Ok(placeholder) => {
                    let urls = NSArray::from_retained_slice(&[crate::services::file_url(&placeholder)]);
                    (UIDocumentPickerViewController::initForExportingURLs_asCopy(UIDocumentPickerViewController::alloc(mtm), &urls, false), Some(placeholder))
                }
                Err(error) => return done(Err(ServiceError::Failed(error.to_string()))),
            },
        };
        if let Some(folder) = request.folder.as_ref().and_then(|folder| folder.local_path()) {
            picker.setDirectoryURL(Some(&crate::services::file_url(folder)));
        }
        let delegate = DocumentPicker::new(mtm, done, placeholder);
        picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        PICKER.with(|slot| slot.replace(Some(Retained::into_super(delegate))));
        if let Some(controller) = self.window.rootViewController() {
            let _: () = unsafe {
                msg_send![&*controller, presentViewController: &*picker, animated: true, completion: Option::<&block2::DynBlock<dyn Fn()>>::None]
            };
        }
    }

    fn choose_photos(&self, pick: PhotoRepresentationPicker, done: Completion<FileChoice>) {
        let (Some(configuration), Some(filter), Some(controller)) =
            (AnyClass::get(c"PHPickerConfiguration"), AnyClass::get(c"PHPickerFilter"), AnyClass::get(c"PHPickerViewController"))
        else {
            return done(Err(ServiceError::Unsupported));
        };
        let configuration: Retained<AnyObject> = unsafe { msg_send![configuration, new] };
        let images: Retained<AnyObject> = unsafe { msg_send![filter, imagesFilter] };
        let picker: Retained<UIViewController> = unsafe {
            let _: () = msg_send![&*configuration, setFilter: &*images];
            let _: () = msg_send![&*configuration, setSelectionLimit: 0 as NSInteger];
            let _: () = msg_send![&*configuration, setPreferredAssetRepresentationMode: PICKER_CURRENT_REPRESENTATION];
            let alloc: objc2::rc::Allocated<UIViewController> = msg_send![controller, alloc];
            msg_send![alloc, initWithConfiguration: &*configuration]
        };
        let delegate = PhotoPicker::new(MainThreadMarker::from(&*self.window), pick, done);
        let _: () = unsafe { msg_send![&*picker, setDelegate: &*delegate] };
        PICKER.with(|slot| slot.replace(Some(Retained::into_super(delegate))));
        if let Some(root) = self.window.rootViewController() {
            let _: () = unsafe {
                msg_send![&*root, presentViewController: &*picker, animated: true, completion: Option::<&block2::DynBlock<dyn Fn()>>::None]
            };
        }
    }

    fn share_files(&self, paths: Vec<PathBuf>, done: Completion<()>) {
        let Some(cls) = objc2::runtime::AnyClass::get(c"UIActivityViewController") else { return done(Err(ServiceError::Unsupported)); };
        let urls: Vec<_> = paths.iter().map(|p| crate::services::file_url(p)).collect();
        let items = NSArray::from_retained_slice(&urls);
        let sheet: Retained<AnyObject> = unsafe {
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![cls, alloc];
            msg_send![alloc, initWithActivityItems: &*items, applicationActivities: Option::<&AnyObject>::None]
        };
        let popover: Option<Retained<objc2::runtime::AnyObject>> = unsafe { msg_send![&*sheet, popoverPresentationController] };
        if let Some(popover) = popover {
            let bounds = self.view.bounds();
            let rect = CGRect::new(CGPoint::new(bounds.size.width * 0.5, bounds.size.height * 0.5), CGSize::new(1.0, 1.0));
            let _: () = unsafe { msg_send![&*popover, setSourceView: Some(&*self.view)] };
            let _: () = unsafe { msg_send![&*popover, setSourceRect: rect] };
        }
        if let Some(controller) = self.window.rootViewController() {
            let _: () = unsafe { msg_send![&*controller, presentViewController: &*sheet, animated: true, completion: Option::<&block2::DynBlock<dyn Fn()>>::None] };
            done(Ok(()));
        } else {
            done(Err(ServiceError::Failed("The window closed".into())));
        }
    }
}

struct PickerIvars {
    done: Cell<Option<Completion<FileChoice>>>,
    placeholder: Option<PathBuf>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleDocumentPicker"]
    #[ivars = PickerIvars]
    struct DocumentPicker;

    unsafe impl NSObjectProtocol for DocumentPicker {}

    unsafe impl UIDocumentPickerDelegate for DocumentPicker {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn picked(&self, _picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let urls: Vec<String> = urls.iter().filter_map(|url| crate::services::accessed_url(&url)).collect();
            self.finish(crate::services::picked(&urls));
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, _picker: &UIDocumentPickerViewController) {
            self.finish(FileChoice::Cancelled);
        }
    }
);

impl DocumentPicker {
    fn new(mtm: MainThreadMarker, done: Completion<FileChoice>, placeholder: Option<PathBuf>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PickerIvars { done: Cell::new(Some(done)), placeholder });
        unsafe { msg_send![super(this), init] }
    }

    fn finish(&self, choice: FileChoice) {
        if let Some(folder) = self.ivars().placeholder.as_ref().and_then(|placeholder| placeholder.parent()) {
            let _ = std::fs::remove_dir_all(folder);
        }
        if let Some(done) = self.ivars().done.take() {
            done(Ok(choice));
        }
        refresh_scene_overlays();
    }
}

const PICKER_CURRENT_REPRESENTATION: NSInteger = 1;

#[link(name = "PhotosUI", kind = "framework")]
unsafe extern "C" {}

struct PhotoPickerIvars {
    done: Cell<Option<Completion<FileChoice>>>,
    pick: PhotoRepresentationPicker,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkApplePhotoPicker"]
    #[ivars = PhotoPickerIvars]
    struct PhotoPicker;

    unsafe impl NSObjectProtocol for PhotoPicker {}

    impl PhotoPicker {
        #[unsafe(method(picker:didFinishPicking:))]
        fn picked(&self, picker: &UIViewController, results: &NSArray<AnyObject>) {
            let _: () = unsafe { msg_send![picker, dismissViewControllerAnimated: true, completion: Option::<&block2::DynBlock<dyn Fn()>>::None] };
            refresh_scene_overlays();
            let Some(done) = self.ivars().done.take() else { return };
            let pick = self.ivars().pick;
            let providers: Vec<Retained<NSItemProvider>> = results.iter().map(|result| unsafe { msg_send![&*result, itemProvider] }).collect();
            if providers.is_empty() {
                return done(Ok(FileChoice::Cancelled));
            }
            let gathered = Arc::new(Mutex::new(crate::services::PickedPhotos::new(providers.len(), done)));
            for (item, provider) in providers.into_iter().enumerate() {
                let representations = crate::services::item_representations(&provider);
                let chosen = crate::services::chosen_photo_type(&representations, pick);
                let (gathered, suggested) = (Arc::clone(&gathered), provider.suggestedName().map(|name| name.to_string()));
                let kept = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
                    let file = unsafe { url.as_ref() }.and_then(|url| url.path())
                        .and_then(|path| crate::services::keep_photo(std::path::Path::new(&path.to_string()), suggested.as_deref()).ok());
                    gathered.lock().unwrap().answer(item, file);
                });
                let _ = unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(chosen), &kept) };
            }
        }
    }
);

impl PhotoPicker {
    fn new(mtm: MainThreadMarker, pick: PhotoRepresentationPicker, done: Completion<FileChoice>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PhotoPickerIvars { done: Cell::new(Some(done)), pick });
        unsafe { msg_send![super(this), init] }
    }
}

fn refresh_scene_overlays() {
    SCENE.with(|slot| {
        if let Some(scene) = slot.borrow().as_ref() {
            for_each_scene_controller(scene, ImmersiveController::refresh_system_overlays);
        }
    });
}

thread_local! {
    static PICKER: RefCell<Option<Retained<NSObject>>> = const { RefCell::new(None) };
}

fn open_url_contexts(contexts: &NSSet<AnyObject>) {
    let urls: Vec<String> = contexts.iter().filter_map(|context| {
        let url: Option<Retained<NSURL>> = unsafe { msg_send![&*context, URL] };
        url.and_then(|url| crate::services::accessed_url(&url))
    }).collect();
    crate::services::OPENED.lock().unwrap().opened(urls.iter().filter_map(|url| crate::drop::file(url)).collect());
}

fn flush_in_background(mtm: MainThreadMarker) {
    let task = Arc::new(AtomicUsize::new(0));
    let end = {
        let task = Arc::clone(&task);
        move || {
            let id = task.swap(0, Ordering::AcqRel);
            if id != 0 && let Some(mtm) = MainThreadMarker::new() {
                let _: () = unsafe { msg_send![&*UIApplication::sharedApplication(mtm), endBackgroundTask: id] };
            }
        }
    };
    let expired = RcBlock::new(end.clone());
    let name = NSString::from_str("Finish background work");
    let id: usize = unsafe {
        msg_send![&*UIApplication::sharedApplication(mtm), beginBackgroundTaskWithName: &*name, expirationHandler: &*expired]
    };
    task.store(id, Ordering::Release);
    shell::suspend(Box::new(move || dispatch2::DispatchQueue::main().exec_async(end)));
}

thread_local! {
    static SCENE: RefCell<Option<Retained<UIWindowScene>>> = const { RefCell::new(None) };
}

pub(crate) fn open_window(mtm: MainThreadMarker, _config: &ShellLaunchConfig, vsync: &Arc<Vsync>) -> Result<OpenedWindow, String> {
    let scene = SCENE.with(|scene| scene.borrow().clone()).ok_or("No window scene is connected")?;
    let window = UIWindow::initWithWindowScene(UIWindow::alloc(mtm), &scene);
    let bounds = window.bounds();
    let view = CtkView::new(mtm, bounds);
    view.setMultipleTouchEnabled(true);
    let controller = ImmersiveController::new(mtm);
    controller.setView(Some(&view));
    window.setRootViewController(Some(&controller));
    let canvas_host = UIView::initWithFrame(UIView::alloc(mtm), CGRect::ZERO);
    canvas_host.setUserInteractionEnabled(false);
    canvas_host.setAutoresizingMask(UIViewAutoresizing::empty());
    view.addSubview(&canvas_host);
    let text = TextInputView::new(mtm, view.bounds());
    view.addSubview(&text);
    let input = NativeInput { controller, text };
    let view_scale = unsafe { view.traitCollection().displayScale() }.max(1.0);
    let layers = crate::layers::LayerTree::new(mtm, &canvas_host.layer(), &view.layer(), view_scale);
    view.ivars().canvas_host.replace(Some(canvas_host));
    window.makeKeyAndVisible();
    input.controller.refresh_system_overlays();
    input.controller.becomeFirstResponder();
    let screen = scene.screen();
    let maximum = screen.maximumFramesPerSecond() as f32;
    let range = CAFrameRateRange { minimum: maximum.min(60.0), maximum, preferred: maximum };
    let (link, updates) = if available!(ios = 18.0) {
        (None, Some(ImmediateUpdates::start(mtm, &scene, range, vsync)))
    } else {
        let target = VsyncTarget::new(Arc::clone(vsync));
        let target: &AnyObject = &target;
        let link: Retained<CADisplayLink> = unsafe { CADisplayLink::displayLinkWithTarget_selector(target, sel!(tick:)) };
        link.setPreferredFrameRateRange(range);
        (Some(link), None)
    };
    let (screen_bounds, scale) = (screen.bounds(), screen.scale());
    let extent = [(screen_bounds.size.width * scale).round() as u32, (screen_bounds.size.height * scale).round() as u32];
    let initial_orientation: isize = unsafe { msg_send![&*scene, interfaceOrientation] };
    view.ivars().placed.set(Some(CanvasPlacement::new([bounds.size.width, bounds.size.height], view_scale, interface_rotation(initial_orientation))));
    Ok(OpenedWindow {
        native: Rc::new(UIKitWindow { updates, input, layers, view, window, closed: Cell::new(false) }),
        link,
        screen_extent: Some(extent),
        screen_ppi: None,
        form_factor: FormFactor::from_smallest_display_width(screen_bounds.size.width.min(screen_bounds.size.height) as f32),
    })
}

type Launch = Box<dyn FnOnce() + Send>;

static LAUNCH: Mutex<Option<Launch>> = Mutex::new(None);

define_class!(
    #[unsafe(super(UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleAppDelegate"]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl UIApplicationDelegate for AppDelegate {
        #[unsafe(method(application:didFinishLaunchingWithOptions:))]
        fn did_finish_launching(&self, _application: &UIApplication, _options: Option<&NSDictionary>) -> bool {
            true
        }

        #[unsafe(method(applicationDidReceiveMemoryWarning:))]
        fn did_receive_memory_warning(&self, _application: &UIApplication) {
            shell::memory_pressure();
        }
    }
);

define_class!(
    #[unsafe(super(UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleSceneDelegate"]
    struct SceneDelegate;

    unsafe impl NSObjectProtocol for SceneDelegate {}

    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(sceneDidBecomeActive:))]
        fn scene_did_become_active(&self, scene: &UIScene) {
            if let Ok(scene) = scene.retain().downcast::<UIWindowScene>() {
                for_each_scene_controller(&scene, ImmersiveController::refresh_system_overlays);
            }
            report_pencil_settings(MainThreadMarker::from(self));
            shell::layout_changed();
            shell::lifecycle_changed(Lifecycle::Active);
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn scene_will_resign_active(&self, _scene: &UIScene) {
            shell::lifecycle_changed(Lifecycle::Inactive);
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn scene_did_enter_background(&self, scene: &UIScene) {
            if let Ok(scene) = scene.retain().downcast::<UIWindowScene>() {
                for_each_scene_controller(&scene, |c| { if let Some(v) = c.ctk_view() { v.end_turn(None); } });
            }
            flush_in_background(MainThreadMarker::from(self));
        }

        #[unsafe(method(sceneWillEnterForeground:))]
        fn scene_will_enter_foreground(&self, _scene: &UIScene) {
            shell::layout_changed();
            shell::lifecycle_changed(Lifecycle::Inactive);
        }

        #[unsafe(method(scene:willConnectToSession:options:))]
        fn scene_will_connect(&self, scene: &UIScene, _session: &UISceneSession, options: &UISceneConnectionOptions) {
            let contexts: Option<Retained<NSSet<AnyObject>>> = unsafe { msg_send![options, URLContexts] };
            if let Some(contexts) = contexts {
                open_url_contexts(&contexts);
            }
            let Ok(scene) = scene.retain().downcast::<UIWindowScene>() else { return };
            SCENE.with(|slot| slot.replace(Some(scene)));
            if let Some(launch) = LAUNCH.lock().unwrap().take() {
                let _ = std::thread::Builder::new().name("ctk-apple-launch".into()).spawn(launch);
            }
        }
    }

    unsafe impl UIWindowSceneDelegate for SceneDelegate {}

    impl SceneDelegate {
        #[unsafe(method(scene:openURLContexts:))]
        fn scene_open_url_contexts(&self, _scene: &UIScene, contexts: &NSSet<AnyObject>) {
            open_url_contexts(contexts);
        }

        #[unsafe(method(windowScene:didUpdateCoordinateSpace:interfaceOrientation:traitCollection:))]
        fn window_scene_did_update_coordinate_space(
            &self,
            _window_scene: &UIWindowScene,
            _previous_coordinate_space: &AnyObject,
            _previous_interface_orientation: NSInteger,
            _previous_trait_collection: &AnyObject,
        ) {
            shell::layout_changed();
        }
    }
);

pub fn run_app(launch: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("The UIKit shell must start on the main thread")?;
    crate::errors::report_to_unified_log();
    *LAUNCH.lock().unwrap() = Some(Box::new(launch));
    let _ = SceneDelegate::class();
    UIApplication::main(None, Some(&NSString::from_class(AppDelegate::class())), mtm)
}

pub fn terminate_app() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(deprecated)]
    fn immersive_controller_overrides_match_system_overlay_policy() {
        let mtm = MainThreadMarker::new().expect("run UIKit controller tests on the main thread (--test-threads=1)");
        let controller = ImmersiveController::new(mtm);
        let vc: &UIViewController = &controller;
        let expected = SystemOverlayPolicy::for_idiom(device_idiom(UIDevice::currentDevice(mtm).userInterfaceIdiom()));
        let hides_status_bar = vc.prefersStatusBarHidden();
        assert_eq!(hides_status_bar, expected.prefers_status_bar_hidden);
        assert!(hides_status_bar);
        assert_eq!(vc.prefersHomeIndicatorAutoHidden(), expected.prefers_home_indicator_auto_hidden);
        assert!(vc.prefersHomeIndicatorAutoHidden());
        let deferred = vc.preferredScreenEdgesDeferringSystemGestures();
        assert_eq!(deferred, ui_rect_edge(expected.deferred_screen_edges));
        assert!(!deferred.contains(UIRectEdge::Bottom));
        assert!(vc.respondsToSelector(sel!(viewDidAppear:)));
        assert_eq!(vc.preferredStatusBarUpdateAnimation(), UIStatusBarAnimation::Fade);
        assert_eq!(controller.set_system_bars(SystemBars { status_visible: true, light_icons: true }), Some(true));
        assert!(!vc.prefersStatusBarHidden());
        assert_eq!(vc.preferredStatusBarStyle(), UIStatusBarStyle::LightContent);
        assert_eq!(controller.set_system_bars(SystemBars { status_visible: true, light_icons: false }), Some(false));
        assert_eq!(vc.preferredStatusBarStyle(), UIStatusBarStyle::DarkContent);
        assert_eq!(controller.set_system_bars(SystemBars { status_visible: false, light_icons: false }), Some(true));
        assert!(vc.prefersStatusBarHidden());
        controller.refresh_system_overlays();
    }

    #[test]
    fn ui_rect_edge_maps_ipad_and_phone_policies() {
        assert_eq!(ui_rect_edge(SystemOverlayPolicy::for_idiom(DeviceIdiom::Pad).deferred_screen_edges), UIRectEdge::Top);
        assert_eq!(ui_rect_edge(SystemOverlayPolicy::for_idiom(DeviceIdiom::Other).deferred_screen_edges), UIRectEdge::None);
        assert_eq!(ui_rect_edge(DeferredEdges::TOP.union(DeferredEdges::LEFT)), UIRectEdge::Top | UIRectEdge::Left);
    }
}
