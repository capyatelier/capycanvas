use crate::clock::{seconds_to_ns, uptime_ns};
use crate::native::{NativeWindow, OpenedWindow};
use crate::pencil::{self, PencilInput, PencilTouch};
use crate::shell::{self, NATIVE_FRAME, WindowState, with_state};
use crate::vsync::{FALLBACK_PERIOD_NS, Vsync, VsyncTarget};
use content_input::PenPhase;
use ctk::{EdgeInsets, PointerPhase, WindowCapabilities, WindowInsets};
use ctk_runtime::router::RouterInput;
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::ShellLaunchConfig;
use ctk_runtime::state::{FrameTarget, RefreshEstimate, ShellCmd};
use ctk_scene::CursorIcon;
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, available, define_class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSSet, NSString};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};
use objc2_ui_kit::{
    UIApplication, UIApplicationDelegate, UICoordinateSpace, UIEvent, UIGestureRecognizerState,
    UIHoverGestureRecognizer, UIResponder, UIScene, UISceneConnectionOptions, UISceneDelegate,
    UISceneSession, UITouch, UITouchType, UITraitEnvironment, UIUpdateActionPhase, UIUpdateLink, UIView,
    UIViewController, UIWindow, UIWindowScene, UIWindowSceneDelegate,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct ViewIvars {
    slots: RefCell<HashMap<usize, i32>>,
    next_slot: Cell<i32>,
    pencil: RefCell<PencilInput>,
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

        #[unsafe(method(pencilHovered:))]
        fn pencil_hovered(&self, recognizer: &UIHoverGestureRecognizer) {
            let received_ns = uptime_ns();
            let mut pencil = self.ivars().pencil.borrow_mut();
            if pencil.drawing() {
                return;
            }
            let state = recognizer.state();
            if state == UIGestureRecognizerState::Ended || state == UIGestureRecognizerState::Cancelled {
                let contact = pencil.contact();
                with_state(|state| state.route(RouterInput::ContactLeave { contact, time_ns: received_ns }));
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
                roll: if rolls { recognizer.rollAngle() } else { 0. },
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

impl CtkView {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars::default());
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let target: &AnyObject = &view;
        let hover = unsafe { UIHoverGestureRecognizer::initWithTarget_action(UIHoverGestureRecognizer::alloc(mtm), Some(target), Some(sel!(pencilHovered:))) };
        hover.setAllowedTouchTypes(&NSArray::from_retained_slice(&[NSNumber::new_isize(UITouchType::Pencil.0)]));
        view.addGestureRecognizer(&hover);
        view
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
        PencilTouch { roll: if observed.rolls() { touch.rollAngle() } else { 0. }, ..observed }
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

    fn slot(&self, touch: &UITouch, phase: PointerPhase) -> i32 {
        let key = touch as *const UITouch as usize;
        let mut slots = self.ivars().slots.borrow_mut();
        let slot = *slots.entry(key).or_insert_with(|| {
            let next = self.ivars().next_slot.get().wrapping_add(1).max(1);
            self.ivars().next_slot.set(next);
            next
        });
        if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
            slots.remove(&key);
        }
        slot
    }

    fn route(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>, phase: PointerPhase) {
        let mut fingers = Vec::new();
        for touch in touches.iter() {
            if touch.r#type() == UITouchType::Pencil {
                self.route_pencil(&touch, event, phase);
                continue;
            }
            let slot = self.slot(&touch, phase);
            let coalesced = (phase == PointerPhase::Move)
                .then(|| event.and_then(|event| event.coalescedTouchesForTouch(&touch)))
                .flatten()
                .filter(|samples| samples.count() > 0);
            let samples = coalesced.map_or_else(|| vec![touch.clone()], |samples| samples.to_vec());
            fingers.extend(samples.into_iter().map(|sample| {
                let point = sample.locationInView(Some(self));
                (slot, phase, [point.x as f32, point.y as f32], seconds_to_ns(sample.timestamp()))
            }));
        }
        if !fingers.is_empty() {
            with_state(|state| state.touches(fingers));
        }
    }
}

define_class!(
    #[unsafe(super(UIViewController, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleViewController"]
    struct ImmersiveController;

    impl ImmersiveController {
        #[unsafe(method(prefersStatusBarHidden))]
        fn prefers_status_bar_hidden(&self) -> bool {
            true
        }

        #[unsafe(method(prefersHomeIndicatorAutoHidden))]
        fn prefers_home_indicator_auto_hidden(&self) -> bool {
            true
        }
    }
);

impl ImmersiveController {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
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
    fn start(mtm: MainThreadMarker, view: &UIView, range: CAFrameRateRange, vsync: &Arc<Vsync>) -> Self {
        let target = UpdateTarget::alloc(mtm).set_ivars(UpdateIvars { vsync: Arc::clone(vsync), refresh: RefCell::default() });
        let target: Retained<UpdateTarget> = unsafe { msg_send![super(target), init] };
        let link = UIUpdateLink::updateLinkForView(view);
        link.setPreferredFrameRateRange(range);
        link.setWantsImmediatePresentation(true);
        link.setWantsLowLatencyEventDispatch(true);
        unsafe { link.addActionToPhase_target_selector(&UIUpdateActionPhase::afterEventDispatch(mtm), &target, sel!(update:)) };
        link.setRequiresContinuousUpdates(true);
        link.setEnabled(true);
        Self { link, _target: target }
    }
}

struct UIKitWindow {
    window: Retained<UIWindow>,
    view: Retained<CtkView>,
    updates: Option<ImmediateUpdates>,
}

impl NativeWindow for UIKitWindow {
    fn logical_size(&self) -> [f64; 2] {
        let bounds = self.view.bounds();
        [bounds.size.width, bounds.size.height]
    }

    fn scale(&self) -> f64 {
        unsafe { self.view.traitCollection().displayScale() }.max(1.0)
    }

    fn window_state(&self) -> WindowState {
        let safe = self.view.safeAreaInsets();
        let edges = |top: f64, right: f64, bottom: f64, left: f64| EdgeInsets { top: top as f32, right: right as f32, bottom: bottom as f32, left: left as f32 };
        WindowState {
            insets: WindowInsets { safe_area: edges(safe.top, safe.right, safe.bottom, safe.left), ..WindowInsets::default() },
            maximized: false,
            fullscreen: true,
            tiled: NATIVE_FRAME,
            capabilities: WindowCapabilities { window_menu: false, maximize: false, minimize: false },
        }
    }

    fn apply(&self, _command: &ShellCmd) {}

    fn set_cursor(&self, _icon: CursorIcon) {}

    fn start_move(&self) {}

    fn close(&self) {
        if let Some(updates) = &self.updates {
            updates.link.setEnabled(false);
        }
        self.window.setHidden(true);
    }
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
    window.makeKeyAndVisible();
    let host_layer = view.layer();
    let screen = scene.screen();
    let maximum = screen.maximumFramesPerSecond() as f32;
    let range = CAFrameRateRange { minimum: maximum.min(60.0), maximum, preferred: maximum };
    let (link, updates) = if available!(ios = 18.0) {
        (None, Some(ImmediateUpdates::start(mtm, &view, range, vsync)))
    } else {
        let target = VsyncTarget::new(Arc::clone(vsync));
        let target: &AnyObject = &target;
        let link: Retained<CADisplayLink> = unsafe { CADisplayLink::displayLinkWithTarget_selector(target, sel!(tick:)) };
        link.setPreferredFrameRateRange(range);
        (Some(link), None)
    };
    let (screen_bounds, scale) = (screen.bounds(), screen.scale());
    let extent = [(screen_bounds.size.width * scale).round() as u32, (screen_bounds.size.height * scale).round() as u32];
    Ok(OpenedWindow {
        native: Rc::new(UIKitWindow { window, view, updates }),
        host_layer,
        link,
        screen_extent: Some(extent),
        screen_ppi: None,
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
        fn scene_did_become_active(&self, _scene: &UIScene) {
            shell::lifecycle_changed(Lifecycle::Active);
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn scene_will_resign_active(&self, _scene: &UIScene) {
            shell::lifecycle_changed(Lifecycle::Inactive);
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn scene_did_enter_background(&self, _scene: &UIScene) {
            shell::lifecycle_changed(Lifecycle::Hidden);
        }

        #[unsafe(method(sceneWillEnterForeground:))]
        fn scene_will_enter_foreground(&self, _scene: &UIScene) {
            shell::lifecycle_changed(Lifecycle::Inactive);
        }

        #[unsafe(method(scene:willConnectToSession:options:))]
        fn scene_will_connect(&self, scene: &UIScene, _session: &UISceneSession, _options: &UISceneConnectionOptions) {
            let Ok(scene) = scene.retain().downcast::<UIWindowScene>() else { return };
            SCENE.with(|slot| slot.replace(Some(scene)));
            if let Some(launch) = LAUNCH.lock().unwrap().take() {
                let _ = std::thread::Builder::new().name("ctk-apple-launch".into()).spawn(launch);
            }
        }
    }

    unsafe impl UIWindowSceneDelegate for SceneDelegate {}
);

pub fn run_app(launch: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("The UIKit shell must start on the main thread")?;
    *LAUNCH.lock().unwrap() = Some(Box::new(launch));
    let _ = SceneDelegate::class();
    UIApplication::main(None, Some(&NSString::from_class(AppDelegate::class())), mtm)
}

pub fn terminate_app() {}
