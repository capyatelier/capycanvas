use crate::a11y::WebAccessibility;
use crate::clock::{event_ns, now_ns};
use crate::host::{self, FrameLoopHost};
use crate::layout::{
    LayoutPublishKey, SAFE_AREA_PROBES, VisualViewport, insets_from_probe_sizes, keyboard_inset, opens_a_virtual_keyboard, pin_holds,
    resolved_rotation, safe_area_probe_styles, should_publish_layout, visible_bottom,
};
use crate::pointer::{
    RawWebPointerEvent, RawWebPointerSample, WebPointerKind, WebPointerNormalizer, logical_from_client,
};
use crate::surface_policy::{
    SurfaceEvent, SurfacePointerKind, apply_editable_text_surface, apply_non_text_surface, classify_event_target,
    should_prevent_default,
};
use crate::wheel_pinch::{PinchStep, RawWheelPinchEvent, WebWheelPinch, WheelDecision};
use ctk_loop::{ExitNotice, Handled, LoopBody, LoopWaker, ShellJoin};
use content_input::{Axes, DeviceFeatures, InputDevice};
use ctk::{KeyModifiers, ModifierReports, MouseButton};
use crate::ime::{
    CompositionDrop, DomText, FieldWindow, ShowFocus, TapFocus, TextareaBox, WebTextInput, FIELD_LETTER_SQUEEZE, caret_inside,
    composition_cursor, diff_field_edit, keyboard_attributes, modifier_keysym, paragraph_window, should_blur_before_focus, textarea_layout,
};
use ctk_runtime::ime::{ImeComposer, KeyboardRequest};
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::{
    AccessibilityFactory, CompositorPlatform, LoopHost, RuntimePlatform, SHELL_STAGE, SharedFonts, ShellHandle,
    ShellLaunchConfig, ShellReady, SpawnedShell,
};
use ctk_runtime::router::{ContactInput, InputTimestamp, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use ctk_runtime::services::{DataKinds, DragSession, DropPhase, PlatformServices, SystemSettings};
use ctk_runtime::shell::{FrameCallbackGate, InWindowShell, PopupLayers, ShellLink};
use ctk_runtime::state::{
    CompSender, DisplayRotation, GesturePhase, PopupSlot, RuntimeCore, ShellCmd, ShellLayout, ShellUiSender, SurfaceSize,
};
use ctk::{EdgeInsets, TiledEdges, WindowCapabilities, WindowInsets};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = web_sys::MouseEvent)]
    type PreciseMouseEvent;
    #[wasm_bindgen(method, getter, js_name = clientX)]
    fn client_x(this: &PreciseMouseEvent) -> f64;
    #[wasm_bindgen(method, getter, js_name = clientY)]
    fn client_y(this: &PreciseMouseEvent) -> f64;

    #[wasm_bindgen(extends = web_sys::PointerEvent)]
    type PrecisePointerEvent;
    #[wasm_bindgen(method, js_name = getCoalescedEvents)]
    fn coalesced_events(this: &PrecisePointerEvent) -> js_sys::Array;
    #[wasm_bindgen(method, js_name = getPredictedEvents)]
    fn predicted_events(this: &PrecisePointerEvent) -> js_sys::Array;
    #[wasm_bindgen(method, getter, js_name = altitudeAngle)]
    fn altitude_angle(this: &PrecisePointerEvent) -> f64;
    #[wasm_bindgen(method, getter, js_name = azimuthAngle)]
    fn azimuth_angle(this: &PrecisePointerEvent) -> f64;

    #[wasm_bindgen(extends = web_sys::InputEvent)]
    type RichInputEvent;
    #[wasm_bindgen(method, js_name = getTargetRanges)]
    fn target_ranges(this: &RichInputEvent) -> js_sys::Array;
}

const LAYERS: [&str; 2] = ["content", "tooltip"];

struct ResizeWatch {
    observer: web_sys::ResizeObserver,
    _callback: Closure<dyn FnMut(js_sys::Array)>,
}

impl Drop for ResizeWatch {
    fn drop(&mut self) {
        self.observer.disconnect();
    }
}

pub(crate) struct Listener {
    pub(crate) target: web_sys::EventTarget,
    pub(crate) name: &'static str,
    pub(crate) closure: Closure<dyn FnMut(web_sys::Event)>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback(self.name, self.closure.as_ref().unchecked_ref());
    }
}

#[derive(Default)]
struct Exit {
    stopped: bool,
    waiting: Option<ExitNotice>,
}

struct WebShellExit;

impl ShellJoin for WebShellExit {
    fn join(self: Box<Self>) {}

    fn on_exit(self: Box<Self>, done: ExitNotice) {
        let done = EXIT.with(|exit| {
            let mut exit = exit.borrow_mut();
            if exit.stopped { Some(done) } else { exit.waiting.replace(done).and(None) }
        });
        if let Some(done) = done {
            done();
        }
    }
}

fn stop_shell() {
    let shell = SHELL.with(|shell| shell.borrow_mut().take());
    drop(shell);
    host::clear_shell_hooks();
    COMMANDS.with(|commands| commands.borrow_mut().clear());
    let waiting = EXIT.with(|exit| {
        let mut exit = exit.borrow_mut();
        exit.stopped = true;
        exit.waiting.take()
    });
    if let Some(done) = waiting {
        done();
    }
}

thread_local! {
    static SHELL: RefCell<Option<WebShell>> = const { RefCell::new(None) };
    static COMMANDS: RefCell<VecDeque<ShellCmd>> = const { RefCell::new(VecDeque::new()) };
    static EXIT: RefCell<Exit> = RefCell::default();
    static KEY_HANDLED: Cell<bool> = const { Cell::new(false) };
}

pub struct WebPlatform {
    parent_id: String,
}

impl WebPlatform {
    pub fn new(parent_id: impl Into<String>) -> Self {
        Self { parent_id: parent_id.into() }
    }
}

pub struct WebEmbedded;

impl WebEmbedded {
    pub fn content_canvas(&self) -> Option<web_sys::HtmlCanvasElement> {
        SHELL.with(|shell| shell.borrow().as_ref().map(|shell| shell.layers[0].clone()))
    }
}

type AnimationFrameCallback = (i32, Closure<dyn FnMut(f64)>);

struct WebShell {
    root: web_sys::HtmlElement,
    layers: [web_sys::HtmlCanvasElement; 2],
    input: InWindowShell,
    scale: f64,
    physical: [u32; 2],
    css_size: [f64; 2],
    pinned_width: Option<f64>,
    pointer_down_kind: SurfacePointerKind,
    published: Option<LayoutPublishKey>,
    layout_frame: Option<AnimationFrameCallback>,
    refocus_frame: Option<AnimationFrameCallback>,
    serial: u32,
    pointers: WebPointerNormalizer,
    has_coalesced: bool,
    has_predicted: bool,
    cursors: ctk::CursorDecision,
    cursor_device: ctk::CursorDevice,
    keyboard: crate::browser::KeyboardPlatform,
    host_scroll_momentum: bool,
    blurs_before_refocus: bool,
    control_click: bool,
    text: web_sys::HtmlTextAreaElement,
    ime: ImeComposer,
    tap_focus: TapFocus,
    composing_dom: bool,
    composition_drop: CompositionDrop,
    composition_origin: usize,
    composition_data: String,
    composition_cursor: Option<std::ops::Range<usize>>,
    synced_field: FieldWindow,
    synced_textarea_box: Option<TextareaBox>,
    synced_purpose: Option<ctk::TextFieldKind>,
    handled_before_input: bool,
    services: Arc<crate::services::WebServices>,
    drag: Option<DragSession>,
    gesture_rotation: f32,
    gesture_scale: f32,
    wheel_pinch: WebWheelPinch,
    modifier_reports: ModifierReports,
    safe_area: Option<[web_sys::HtmlElement; 2]>,
    _listeners: Vec<Listener>,
    _resize: Option<ResizeWatch>,
    leave_guard: Option<Listener>,
    back_history: crate::back_history::WebBackHistory,
    commands_waker: Arc<dyn LoopWaker>,
    router_deadline_ns: Option<u64>,
}

impl RuntimePlatform<WebEmbedded> for WebPlatform {
    fn loop_host(&self) -> Arc<dyn LoopHost> {
        Arc::new(FrameLoopHost)
    }

    fn shared_fonts(&self) -> SharedFonts {
        SharedFonts::Resident
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        Box::new(|initial, action, activated| Box::new(WebAccessibility::new(initial, action, activated)))
    }

    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<WebEmbedded>, String> {
        let document = web_sys::window().and_then(|window| window.document()).ok_or("No document")?;
        let root: web_sys::HtmlElement = document
            .get_element_by_id(&self.parent_id)
            .ok_or_else(|| format!("No element #{}", self.parent_id))?
            .dyn_into()
            .map_err(|_| "The shell parent is not an HTML element")?;
        document.set_title(&config.title);
        let style = root.style();
        for (name, value) in [("position", "fixed"), ("left", "0"), ("top", "0"), ("overflow", "clip")] {
            let _ = style.set_property(name, value);
        }
        apply_non_text_surface(&style);
        let layers = LAYERS.map(|name| layer(&document, &root, name));
        let text = text_target(&document, &root);
        let (link, bind) = ShellLink::new(shared, comp_tx, ui_tx);
        let frame_gate = Arc::new(FrameCallbackGate::default());
        let has_coalesced = pointer_event_has_method("getCoalescedEvents");
        let has_predicted = pointer_event_has_method("getPredictedEvents");
        let features = DeviceFeatures(
            (if has_coalesced { DeviceFeatures::HISTORY.0 } else { 0 })
                | (if has_predicted { DeviceFeatures::PREDICTION.0 } else { 0 })
                | DeviceFeatures::HOVER.0
                | DeviceFeatures::ERASER.0,
        );
        let pen = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0 | Axes::TILT.0 | Axes::TWIST.0), features, 2));
        let scale = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio()).max(0.5);
        EXIT.with(|exit| *exit.borrow_mut() = Exit::default());
        #[expect(clippy::arc_with_non_send_sync, reason = "The browser runs the app, its loops and its GPU on one thread")]
        let services = Arc::new(crate::services::WebServices::new(crate::languages::browser_languages()));
        let safe_area = safe_area_probes(&document, &root);
        let resize = observe_resize(&root, safe_area.as_ref());
        let commands = FrameLoopHost.register(SHELL_STAGE, "shell commands")?;
        let waker = commands.waker.clone();
        SHELL.with(|shell| *shell.borrow_mut() = Some(WebShell {
            root: root.clone(),
            layers,
            input: InWindowShell::new(link, Arc::new(WebPopupLayers)),
            scale,
            physical: [0, 0],
            css_size: [0.0, 0.0],
            pinned_width: None,
            pointer_down_kind: SurfacePointerKind::Mouse,
            published: None,
            layout_frame: None,
            refocus_frame: None,
            serial: 0,
            pointers: WebPointerNormalizer::new(pen),
            has_coalesced,
            has_predicted,
            cursors: ctk::CursorDecision::uniform(ctk_scene::CursorIcon::Default),
            cursor_device: ctk::CursorDevice::Pointer,
            keyboard: crate::browser::browser_keyboard_platform(),
            host_scroll_momentum: crate::browser::browser_host_scroll_momentum(),
            blurs_before_refocus: crate::browser::browser_blurs_before_refocus(),
            control_click: false,
            services: services.clone(),
            drag: None,
            gesture_rotation: 0.0,
            gesture_scale: 1.0,
            wheel_pinch: WebWheelPinch::new(crate::browser::browser_wheel_pinch_decoder()),
            modifier_reports: ModifierReports::default(),
            safe_area,
            _listeners: listen(&root, &document, &text),
            text,
            ime: ImeComposer::default(),
            tap_focus: TapFocus::default(),
            composing_dom: false,
            composition_drop: CompositionDrop::default(),
            composition_origin: 0,
            composition_data: String::new(),
            composition_cursor: None,
            synced_field: FieldWindow::default(),
            synced_textarea_box: None,
            synced_purpose: None,
            handled_before_input: false,
            _resize: resize,
            leave_guard: None,
            back_history: crate::back_history::WebBackHistory::from_existing_entry(has_back_marker()),
            commands_waker: waker.clone(),
            router_deadline_ns: None,
        }));
        with_shell(|shell| shell.sample_layout(None, true));
        let gate = frame_gate.clone();
        host::set_shell_hooks(
            std::rc::Rc::new(|| {
                with_shell(WebShell::flush_touches);
            }),
            std::rc::Rc::new(move || {
                with_shell(|shell| gate.frame(&shell.input.link.comp_tx));
            }),
            std::rc::Rc::new(|| {
                with_shell(|shell| {
                    shell.input.link.sync_sink();
                    shell.sync_router_deadline();
                    let effect = shell.back_history.sync_after_back();
                    shell.apply_history(effect);
                });
            }),
        );
        commands.start(Box::new(|| Some(Box::new(ShellCommands { last_deadline: None }) as Box<dyn LoopBody>)))?;
        waker.wake();
        Ok((
            ShellReady {
                embedded: WebEmbedded,
                compositor: Box::new(WebCompositor { frame_gate }),
                shell: Arc::new(WebShellHandle(waker)),
                services,
                initial_scale: scale,
                form_factor: crate::browser::browser_form_factor(),
            },
            bind,
            Box::new(WebShellExit),
        ))
    }
}

fn layer(document: &web_sys::Document, root: &web_sys::HtmlElement, name: &str) -> web_sys::HtmlCanvasElement {
    let canvas: web_sys::HtmlCanvasElement = document.create_element("canvas").expect("canvas").unchecked_into();
    canvas.set_class_name(&format!("ctk-{name}"));
    let style = canvas.style();
    for (property, value) in [("position", "absolute"), ("left", "0"), ("top", "0"), ("pointer-events", "none")] {
        let _ = style.set_property(property, value);
    }
    apply_non_text_surface(&style);
    let _ = style.set_property("display", if name == "content" { "block" } else { "none" });
    let _ = root.append_child(&canvas);
    canvas
}

fn page_has_focus() -> bool {
    web_sys::window().and_then(|window| window.document()).is_none_or(|document| document.has_focus().unwrap_or(true))
}

fn text_target(document: &web_sys::Document, root: &web_sys::HtmlElement) -> web_sys::HtmlTextAreaElement {
    let text: web_sys::HtmlTextAreaElement = document.create_element("textarea").expect("textarea").unchecked_into();
    for (name, value) in [("autocomplete", "off"), ("autocorrect", "off"), ("spellcheck", "false"), ("tabindex", "-1")] {
        let _ = text.set_attribute(name, value);
    }
    let style = text.style();
    for (property, value) in [
        ("position", "absolute"), ("left", "0"), ("top", "0"), ("width", "1px"), ("height", "1px"), ("opacity", "0"),
        ("padding", "0"), ("border", "0"), ("margin", "0"), ("resize", "none"), ("overflow", "hidden"), ("font-size", "16px"),
        ("line-height", "1"), ("white-space", "pre"), ("overflow-wrap", "normal"),
        ("transform-origin", "0 0"), ("transform", &format!("scaleX({FIELD_LETTER_SQUEEZE})")),
        ("pointer-events", "none"), ("caret-color", "transparent"), ("background", "transparent"), ("color", "transparent"),
    ] {
        let _ = style.set_property(property, value);
    }
    apply_non_text_surface(&style);
    let _ = root.append_child(&text);
    text
}

pub(crate) fn root_element() -> Option<web_sys::HtmlElement> {
    SHELL.with(|shell| shell.try_borrow().ok()?.as_ref().map(|shell| shell.root.clone()))
}

fn safe_area_probes(document: &web_sys::Document, root: &web_sys::HtmlElement) -> Option<[web_sys::HtmlElement; 2]> {
    let probes = [
        document.create_element("div").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?,
        document.create_element("div").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?,
    ];
    for (probe, sides) in probes.iter().zip(SAFE_AREA_PROBES) {
        let style = probe.style();
        for (name, value) in safe_area_probe_styles(sides) {
            let _ = style.set_property(name, value);
        }
        apply_non_text_surface(&style);
        if root.append_child(probe).is_err() {
            for probe in &probes {
                probe.remove();
            }
            return None;
        }
    }
    Some(probes)
}

fn browser_fullscreen_query() -> Option<web_sys::MediaQueryList> {
    web_sys::window()?.match_media("(display-mode: fullscreen)").ok().flatten()
}

fn with_shell<R>(work: impl FnOnce(&mut WebShell) -> R) -> Option<R> {
    SHELL.with(|shell| shell.try_borrow_mut().ok()?.as_mut().map(work))
}

fn deliver_tap_and_focus() {
    host::deliver_tap();
    with_shell(WebShell::finish_tap_focus);
}

fn listen(root: &web_sys::HtmlElement, document: &web_sys::Document, text: &web_sys::HtmlTextAreaElement) -> Vec<Listener> {
    let window = web_sys::window().expect("window");
    let options = web_sys::AddEventListenerOptions::new();
    options.set_passive(false);
    let mut listeners = Vec::new();
    let mut on = |target: &web_sys::EventTarget, name: &'static str, handler: fn(&mut WebShell, web_sys::Event)| {
        let closure = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            with_shell(|shell| handler(shell, event));
        });
        let _ = target.add_event_listener_with_callback_and_add_event_listener_options(name, closure.as_ref().unchecked_ref(), &options);
        listeners.push(Listener { target: target.clone(), name, closure });
    };
    for name in ["pointerdown", "pointermove", "pointercancel", "pointerleave", "lostpointercapture"] {
        on(root, name, WebShell::pointer);
    }
    on(root, "wheel", WebShell::wheel);
    for name in ["dragenter", "dragover", "dragleave", "drop"] {
        on(root, name, WebShell::drag);
    }
    for name in ["gesturestart", "gesturechange", "gestureend"] {
        on(root, name, WebShell::gesture);
    }
    on(document, "fullscreenchange", |shell, _| shell.sample_layout(None, true));
    if let Some(query) = browser_fullscreen_query() {
        on(&query, "change", |shell, _| shell.sample_layout(None, true));
    }
    on(&window, "orientationchange", |shell, _| shell.schedule_layout_sample());
    if let Some(viewport) = window.visual_viewport() {
        for name in ["resize", "scroll"] {
            on(&viewport, name, |shell, _| shell.schedule_layout_sample());
        }
    }
    if let Some(orientation) = js_sys::Reflect::get(&window, &"screen".into())
        .ok()
        .and_then(|screen| js_sys::Reflect::get(&screen, &"orientation".into()).ok())
        .and_then(|orientation| orientation.dyn_into::<web_sys::EventTarget>().ok())
    {
        on(&orientation, "change", |shell, _| shell.schedule_layout_sample());
    }
    on(&window, "languagechange", |shell, _| {
        let current = shell.services.system_settings().current();
        shell.services.system_settings().publish(SystemSettings { languages: crate::languages::browser_languages(), ..(*current).clone() });
    });
    on(&window, "popstate", |shell, _| shell.on_popstate());
    for name in ["touchstart", "touchmove", "contextmenu", "mousedown"] {
        on(root, name, WebShell::surface_event);
    }
    on(document, "selectstart", WebShell::surface_event);
    for name in ["compositionstart", "compositionupdate", "compositionend"] {
        on(text, name, WebShell::composition);
    }
    on(text, "beforeinput", WebShell::before_input);
    on(text, "input", WebShell::on_input);
    on(document, "selectionchange", |shell, event| {
        if shell.composing_dom {
            shell.sync_composition_selection(event.time_stamp());
        } else {
            shell.follow_keyboard_caret(event.time_stamp());
        }
    });
    on(document, "keyup", |shell, event| { shell.key(event, false); });
    on(&window, "focus", |shell, _| {
        shell.input.route(RouterInput::WindowFocus { focused: true, scale: shell.scale as f32, time: InputTimestamp::same(now_ns()) });
        if shell.composition_drop.page_focused() {
            shell.drop_composition();
        } else if shell.ime.enabled() {
            shell.focus_text();
            shell.sync_textarea_from_ime();
        }
    });
    on(&window, "blur", |shell, _| {
        let now = now_ns();
        let ended = shell.wheel_pinch.on_focus_lost();
        shell.finish_wheel_pinch(ended);
        shell.tap_focus.on_window_blur();
        shell.cancel_active_pen(now);
        shell.input.route(RouterInput::WindowFocus { focused: false, scale: shell.scale as f32, time: InputTimestamp::same(now) });
        shell.sync_router_deadline();
    });
    let pages: [(&web_sys::EventTarget, &'static str); 5] =
        [(document, "visibilitychange"), (document, "freeze"), (document, "resume"), (&window, "pagehide"), (&window, "pageshow")];
    for (target, name) in pages {
        on(target, name, |shell, event| shell.page_lifecycle(&event.type_()));
    }
    let pointerup = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        if with_shell(|shell| shell.pointer_up(event)).unwrap_or(false) {
            deliver_tap_and_focus();
        }
    });
    let _ = root.add_event_listener_with_callback_and_add_event_listener_options("pointerup", pointerup.as_ref().unchecked_ref(), &options);
    listeners.push(Listener { target: root.clone().into(), name: "pointerup", closure: pointerup });
    let keydown = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        let press = with_shell(|shell| shell.key(event.clone(), true)).unwrap_or(false);
        if press {
            KEY_HANDLED.set(false);
            host::deliver_sync();
            if KEY_HANDLED.take() {
                event.prevent_default();
            }
        }
    });
    let _ = document.add_event_listener_with_callback_and_add_event_listener_options("keydown", keydown.as_ref().unchecked_ref(), &options);
    listeners.push(Listener { target: document.clone().into(), name: "keydown", closure: keydown });
    listeners
}

fn visual_viewport() -> Option<VisualViewport> {
    let viewport = web_sys::window()?.visual_viewport()?;
    Some(VisualViewport { offset_top: viewport.offset_top(), height: viewport.height(), scale: viewport.scale() })
}

fn leave_guard() -> Option<Listener> {
    let target: web_sys::EventTarget = web_sys::window()?.into();
    let closure = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
        event.prevent_default();
        let _ = js_sys::Reflect::set(&event, &"returnValue".into(), &"".into());
    });
    target.add_event_listener_with_callback("beforeunload", closure.as_ref().unchecked_ref()).ok()?;
    Some(Listener { target, name: "beforeunload", closure })
}

fn pointer_event_has_method(name: &str) -> bool {
    js_sys::Reflect::get(&js_sys::global(), &"PointerEvent".into())
        .and_then(|ctor| js_sys::Reflect::get(&ctor, &"prototype".into()))
        .and_then(|prototype| js_sys::Reflect::get(&prototype, &name.into()))
        .is_ok_and(|value| value.is_function())
}

fn observes_device_pixels() -> bool {
    js_sys::Reflect::get(&js_sys::global(), &"ResizeObserverEntry".into())
        .and_then(|entry| js_sys::Reflect::get(&entry, &"prototype".into()))
        .and_then(|prototype| js_sys::Reflect::has(&prototype, &"devicePixelContentBoxSize".into()))
        .unwrap_or(false)
}

fn observe_resize(
    root: &web_sys::HtmlElement,
    safe_area: Option<&[web_sys::HtmlElement; 2]>,
) -> Option<ResizeWatch> {
    let device_pixels = observes_device_pixels();
    let root_element: web_sys::Element = root.clone().into();
    let closure = Closure::<dyn FnMut(js_sys::Array)>::new(move |entries: js_sys::Array| {
        let mut saw_entry = false;
        let mut observed = None;
        for entry in entries.iter() {
            let Ok(entry) = entry.dyn_into::<web_sys::ResizeObserverEntry>() else { continue };
            saw_entry = true;
            if entry.target() == root_element {
                let rect = entry.content_rect();
                let scale = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio()).max(0.5);
                let device = device_pixels
                    .then(|| entry.device_pixel_content_box_size().get(0).dyn_into::<web_sys::ResizeObserverSize>().ok())
                    .flatten();
                let physical = device.map_or(
                    [(rect.width() * scale).round() as u32, (rect.height() * scale).round() as u32],
                    |size| [size.inline_size().round() as u32, size.block_size().round() as u32],
                );
                observed = Some((physical, scale, [rect.width(), rect.height()]));
            }
        }
        if saw_entry {
            with_shell(|shell| shell.sample_layout(observed, false));
        }
    });
    let observer = web_sys::ResizeObserver::new(closure.as_ref().unchecked_ref()).ok()?;
    if device_pixels {
        let options = web_sys::ResizeObserverOptions::new();
        options.set_box(web_sys::ResizeObserverBoxOptions::DevicePixelContentBox);
        observer.observe_with_options(root, &options);
    } else {
        observer.observe(root);
    }
    for probe in safe_area.into_iter().flatten() {
        observer.observe(probe);
    }
    Some(ResizeWatch { observer, _callback: closure })
}

impl Drop for WebShell {
    fn drop(&mut self) {
        if let Some((handle, _)) = self.layout_frame.take()
            && let Some(window) = web_sys::window()
        {
            let _ = window.cancel_animation_frame(handle);
        }
        if let Some((handle, _)) = self.refocus_frame.take()
            && let Some(window) = web_sys::window()
        {
            let _ = window.cancel_animation_frame(handle);
        }
        for canvas in &self.layers {
            canvas.remove();
        }
        for probe in self.safe_area.iter().flatten() {
            probe.remove();
        }
    }
}

impl WebShell {
    fn schedule_layout_sample(&mut self) {
        if self.layout_frame.is_some() {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        let closure = Closure::<dyn FnMut(f64)>::new(|_| {
            with_shell(|shell| {
                shell.layout_frame = None;
                shell.sample_layout(None, false);
            });
        });
        if let Ok(handle) = window.request_animation_frame(closure.as_ref().unchecked_ref()) {
            self.layout_frame = Some((handle, closure));
        }
    }

    fn sample_layout(&mut self, observed: Option<([u32; 2], f64, [f64; 2])>, force: bool) {
        let root = self.root.get_bounding_client_rect();
        let visible_below_canvas = visible_bottom(root.bottom(), visual_viewport()) - root.bottom();
        let released = self.pinned_width.is_some_and(|pinned| !pin_holds(pinned, self.ime.enabled(), root.width(), visible_below_canvas));
        if released {
            self.pinned_width = None;
            let _ = self.root.style().remove_property("height");
        }
        let (physical, scale, css_size) = match observed.filter(|_| !released) {
            Some(observed) => observed,
            None => {
                let scale = web_sys::window().map_or(self.scale, |window| window.device_pixel_ratio()).max(0.5);
                let rect = self.root.get_bounding_client_rect();
                let width = if rect.width() > 0.0 { rect.width() } else { f64::from(self.root.client_width().max(1)) };
                let height = if rect.height() > 0.0 { rect.height() } else { f64::from(self.root.client_height().max(1)) };
                let same_css = self.published.is_some()
                    && scale.to_bits() == self.scale.to_bits()
                    && (width - self.css_size[0]).abs() < 0.01
                    && (height - self.css_size[1]).abs() < 0.01;
                let physical = if same_css {
                    self.physical
                } else {
                    [(width * scale).round() as u32, (height * scale).round() as u32]
                };
                (physical, scale, [width, height])
            }
        };
        let physical = physical.map(|n| n.max(1));
        let rotation = resolved_rotation(self.published, physical, display_orientation());
        let safe_area = self.safe_area();
        let keyboard = keyboard_inset(self.root.get_bounding_client_rect().bottom(), visual_viewport());
        let key = LayoutPublishKey::new(physical, scale, rotation, safe_area, keyboard);
        if !should_publish_layout(self.published, key, force) {
            return;
        }
        if let Some((handle, _)) = self.layout_frame.take()
            && let Some(window) = web_sys::window()
        {
            let _ = window.cancel_animation_frame(handle);
        }
        if let Some((handle, _)) = self.refocus_frame.take()
            && let Some(window) = web_sys::window()
        {
            let _ = window.cancel_animation_frame(handle);
        }
        let size_changed = physical != self.physical || scale.to_bits() != self.scale.to_bits();
        self.physical = physical;
        self.scale = scale;
        self.css_size = css_size;
        self.published = Some(key);
        if size_changed {
            self.pointers.set_physical_size(physical, scale);
            let canvas = &self.layers[0];
            canvas.set_width(physical[0]);
            canvas.set_height(physical[1]);
            let style = canvas.style();
            let _ = style.set_property("width", &format!("{}px", f64::from(physical[0]) / scale));
            let _ = style.set_property("height", &format!("{}px", f64::from(physical[1]) / scale));
        }
        self.publish_layout(WindowInsets { safe_area, keyboard, ..WindowInsets::default() }, rotation);
    }

    fn publish_layout(&mut self, insets: WindowInsets, rotation: Option<DisplayRotation>) {
        self.serial = self.serial.wrapping_add(1).max(1);
        let document = web_sys::window().and_then(|window| window.document());
        let fullscreen = document.as_ref().is_some_and(|document| document.fullscreen_element().is_some());
        let layout = ShellLayout {
            size: SurfaceSize::Physical(self.physical),
            scale: self.scale,
            refresh_hz: 1_000_000_000.0 / host::period_ns() as f64,
            maximized: true,
            fullscreen,
            browser_fullscreen: !fullscreen && browser_fullscreen_query().is_some_and(|query| query.matches()),
            insets,
            tiled: TiledEdges::default(),
            capabilities: WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false },
            activated: document.as_ref().is_some_and(|document| document.has_focus().unwrap_or(true)),
            configured: true,
            rotation,
            screen: crate::browser::screen_metrics(self.scale),
            display_density: ctk::DisplayDensity::from_logical_ppi(ctk::DisplayDensity::WEB_LOGICAL_PPI),
            ..ShellLayout::default()
        };
        self.input.publish_layout(layout, self.serial, false, now_ns());
    }

    fn safe_area(&self) -> EdgeInsets {
        let (Some(probes), Some(window)) = (&self.safe_area, web_sys::window()) else {
            return EdgeInsets::default();
        };
        let sizes = probes.each_ref().map(|probe| {
            let Some(style) = window.get_computed_style(probe).ok().flatten() else {
                return [0.0, 0.0];
            };
            [
                crate::formats::css_px(&style.get_property_value("width").unwrap_or_default()),
                crate::formats::css_px(&style.get_property_value("height").unwrap_or_default()),
            ]
        });
        insets_from_probe_sizes(sizes)
    }

    fn drag(&mut self, event: web_sys::Event) {
        let Ok(event) = event.dyn_into::<web_sys::DragEvent>() else { return };
        let Some(transfer) = event.data_transfer() else { return };
        if !transfer.types().iter().any(|kind| kind.as_string().as_deref() == Some("Files")) { return; }
        event.prevent_default();
        let Some(position) = self.mouse_logical(event.as_ref()) else { return };
        let time_ns = event_ns(event.time_stamp());
        match event.type_().as_str() {
            "dragleave" => {
                if let Some(session) = self.drag.take() {
                    self.input.route(RouterInput::Drop(session.input(DropPhase::Leave, position, None, time_ns)));
                }
            }
            "drop" => {
                let session = self.drag.take().unwrap_or_else(|| DragSession::new(DataKinds::FILES));
                let list = transfer.files();
                let files: Vec<_> = (0..list.as_ref().map_or(0, web_sys::FileList::length))
                    .filter_map(|index| list.as_ref()?.get(index))
                    .map(|file| crate::files::from_file(file, None))
                    .collect();
                self.input.route(RouterInput::Drop(session.input(DropPhase::Drop, position, Some(files), time_ns)));
            }
            kind => {
                let phase = if self.drag.is_none() || kind == "dragenter" { DropPhase::Enter } else { DropPhase::Move };
                let session = self.drag.get_or_insert_with(|| DragSession::new(DataKinds::FILES)).clone();
                self.input.route(RouterInput::Drop(session.input(phase, position, None, time_ns)));
                transfer.set_drop_effect(if session.accepts() { "copy" } else { "none" });
            }
        }
    }

    fn gesture(&mut self, event: web_sys::Event) {
        event.prevent_default();
        let number = |name: &str| js_sys::Reflect::get(&event, &name.into()).ok().and_then(|value| value.as_f64());
        let scale = number("scale").map(|v| v as f32).filter(|v| v.is_finite() && *v > 0.0);
        let rotation = number("rotation").map(|v| v as f32);
        let origin_logical = match (number("clientX"), number("clientY")) {
            (Some(x), Some(y)) => logical_from_client([x, y], self.root_origin()),
            _ => None,
        };
        let time_ns = crate::pointer::checked_event_ns(event.time_stamp()).unwrap_or_else(now_ns);
        let mut rot_step = |r: Option<f32>| r.map_or(0.0, |r| {
            let step = crate::formats::safari_rotation_step(self.gesture_rotation, r);
            self.gesture_rotation = r;
            step
        });
        let (phase, extra_update) = match event.type_().as_str() {
            "gesturestart" => {
                (self.gesture_rotation, self.gesture_scale) = (rotation.unwrap_or(0.0), scale.unwrap_or(1.0));
                (GesturePhase::Begin, scale.filter(|s| (*s - 1.0).abs() > 1e-6).map(|s| (Some(s), 0.0)))
            }
            "gesturechange" => {
                if let Some(s) = scale { self.gesture_scale = s; }
                (GesturePhase::Update, Some((scale.or(Some(0.0)), rot_step(rotation))))
            }
            _ => {
                let step = rot_step(rotation);
                let moved = scale.is_some_and(|s| (s - self.gesture_scale).abs() > 1e-6) || step != 0.0;
                (GesturePhase::End, moved.then_some((scale.or(Some(self.gesture_scale)), step)))
            }
        };
        let ended = self.wheel_pinch.on_safari_gesture(phase);
        self.finish_wheel_pinch(ended);
        let make = |phase, gesture_scale, rotation_radians| RouterInput::Pinch {
            phase, origin_logical, delta_logical: [0.0, 0.0], scale_factor: self.scale as f32,
            gesture_scale, rotation_radians, time_ns, explicit_end: true,
        };
        match phase {
            GesturePhase::Begin => {
                self.input.route(make(GesturePhase::Begin, Some(1.0), 0.0));
                if let Some((s, r)) = extra_update { self.input.route(make(GesturePhase::Update, s, r)); }
            }
            GesturePhase::Update => if let Some((s, r)) = extra_update { self.input.route(make(GesturePhase::Update, s, r)); },
            GesturePhase::End | GesturePhase::Cancel => {
                if let Some((s, r)) = extra_update { self.input.route(make(GesturePhase::Update, s, r)); }
                self.input.route(make(phase, None, 0.0));
            }
        }
    }

    fn set_fullscreen(&self, fullscreen: bool) {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else { return };
        if fullscreen == document.fullscreen_element().is_some() { return; }
        let _ = if fullscreen { self.root.request_fullscreen() } else { document.exit_fullscreen(); Ok(()) };
    }

    fn page_lifecycle(&mut self, event: &str) {
        let visible = web_sys::window()
            .and_then(|window| window.document())
            .is_none_or(|document| document.visibility_state() == web_sys::VisibilityState::Visible);
        self.lifecycle(crate::formats::page_lifecycle(event, visible));
    }

    fn lifecycle(&mut self, state: Lifecycle) {
        if !state.presents() {
            let ended = self.wheel_pinch.on_focus_lost();
            self.finish_wheel_pinch(ended);
            self.cancel_active_pen(now_ns());
        }
        self.input.route(RouterInput::Lifecycle { state, scale: self.scale as f32, time: InputTimestamp::same(now_ns()) });
        host::set_visible(state.presents());
    }

    fn root_origin(&self) -> [f64; 2] {
        let rect = self.root.get_bounding_client_rect();
        [rect.left(), rect.top()]
    }

    fn mouse_logical(&self, event: &web_sys::MouseEvent) -> Option<[f32; 2]> {
        let precise: &PreciseMouseEvent = event.unchecked_ref();
        logical_from_client([precise.client_x(), precise.client_y()], self.root_origin())
    }

    fn raw_pointer_event(&self, kind: WebPointerKind, event: &web_sys::PointerEvent, include_predicted: bool, receipt_ns: u64) -> RawWebPointerEvent {
        let coalesced = if self.has_coalesced && kind == WebPointerKind::Move {
            event
                .unchecked_ref::<PrecisePointerEvent>()
                .coalesced_events()
                .iter()
                .filter_map(|value| value.dyn_into::<web_sys::PointerEvent>().ok())
                .map(|sub| raw_pointer_sample(&sub))
                .collect()
        } else {
            Vec::new()
        };
        let predicted = if include_predicted && self.has_predicted && kind == WebPointerKind::Move {
            event
                .unchecked_ref::<PrecisePointerEvent>()
                .predicted_events()
                .iter()
                .filter_map(|value| value.dyn_into::<web_sys::PointerEvent>().ok())
                .map(|sub| raw_pointer_sample(&sub))
                .collect()
        } else {
            Vec::new()
        };
        RawWebPointerEvent {
            kind,
            sample: raw_pointer_sample(event),
            root_origin_xy: self.root_origin(),
            scale: self.scale,
            coalesced,
            predicted,
            receipt_ns,
        }
    }

    fn cancel_active_pen(&mut self, receipt_ns: u64) {
        let Some(batch) = self.pointers.cancel_active_pen(receipt_ns) else { return };
        self.input.route(RouterInput::Contact(ContactInput {
            batch,
            scale: self.scale as f32,
            modifiers: KeyModifiers::default(),
            press_grant: None,
        }));
    }

    fn surface_event(&mut self, event: web_sys::Event) {
        let Some(surface_event) = SurfaceEvent::from_dom(&event.type_()) else { return };
        let target = classify_event_target(&event, &self.root, &self.text, self.ime.enabled());
        if should_prevent_default(surface_event, target) {
            event.prevent_default();
        }
    }

    fn pointer_up(&mut self, event: web_sys::Event) -> bool {
        let Ok(pointer) = event.clone().dyn_into::<web_sys::PointerEvent>() else { return false };
        let pointer_kind = SurfacePointerKind::from_dom(&pointer.pointer_type());
        let virtual_keyboard = opens_a_virtual_keyboard(pointer_kind);
        let deliver = virtual_keyboard || pointer.button() == 0;
        self.pointer(event);
        if deliver {
            self.tap_focus.begin_pointer_up(pointer.pointer_id(), virtual_keyboard);
        }
        deliver
    }

    fn finish_tap_focus(&mut self) {
        if self.tap_focus.end_pointer_up(self.ime.enabled()) {
            self.sync_textarea_from_ime();
            self.focus_for_keyboard();
        }
    }

    fn pointer(&mut self, event: web_sys::Event) {
        let Ok(event) = event.dyn_into::<web_sys::PointerEvent>() else { return };
        let kind = event.type_();
        if kind != "lostpointercapture" {
            let ended = self.wheel_pinch.on_pointer(event.ctrl_key(), matches!(kind.as_str(), "pointerdown" | "pointercancel"));
            self.finish_wheel_pinch(ended);
        }
        if kind == "pointerdown" {
            let pointer_kind = SurfacePointerKind::from_dom(&event.pointer_type());
            self.pointer_down_kind = pointer_kind;
            self.tap_focus.on_pointer_down(event.pointer_id(), opens_a_virtual_keyboard(pointer_kind));
            let target = classify_event_target(event.as_ref(), &self.root, &self.text, self.ime.enabled());
            if should_prevent_default(SurfaceEvent::PointerDown(pointer_kind), target) {
                event.prevent_default();
            }
        } else if kind == "pointercancel" || (kind == "lostpointercapture" && event.pointer_type() == "pen") {
            self.tap_focus.on_pointer_cancel(event.pointer_id());
        }
        let device = match event.pointer_type().as_str() {
            "mouse" => Some(ctk::CursorDevice::Pointer),
            "pen" => Some(crate::formats::pen_cursor_device(event.pointer_id())),
            _ => None,
        };
        if let Some(device) = device.filter(|device| *device != self.cursor_device) {
            self.cursor_device = device;
            self.apply_cursor();
        }
        match event.pointer_type().as_str() {
            "mouse" => self.mouse(&kind, &event),
            "pen" => self.pen(&kind, &event),
            _ => {
                if kind == "lostpointercapture" {
                    return;
                }
                self.touch(&kind, &event);
            }
        }
    }

    fn apply_cursor(&mut self) {
        let icon = self.cursors.for_device(self.cursor_device);
        let _ = self.root.style().set_property("cursor", icon.css_name());
        *self.input.link.core.telemetry.current_cursor.lock().unwrap() = icon;
    }

    fn mouse(&mut self, kind: &str, event: &web_sys::PointerEvent) {
        let Some(position) = self.mouse_logical(event.as_ref()) else { return };
        let (scale, modifiers, time_ns) = (self.scale as f32, modifiers(self.keyboard, event), event_ns(event.time_stamp()));
        let held = ctk_runtime::router::MouseButtons(crate::browser::held_mouse_buttons(event.buttons(), self.control_click));
        match kind {
            "pointermove" if event.buttons() != 0 => {
                let drag = self.raw_pointer_event(WebPointerKind::Move, event, false, now_ns());
                self.pointers.route_mouse_drag(&mut self.input, &drag, modifiers, held);
            }
            "pointermove" => self.input.mouse_move(position, scale, modifiers, Some(held), time_ns),
            "pointerdown" | "pointerup" => {
                let pressed = kind == "pointerdown";
                if pressed {
                    let _ = self.root.set_pointer_capture(event.pointer_id());
                    self.control_click = crate::browser::control_click_is_secondary(self.keyboard, event.button(), event.ctrl_key());
                }
                let button = match event.button() {
                    1 => MouseButton::Middle,
                    2 => MouseButton::Secondary,
                    0 if self.control_click => MouseButton::Secondary,
                    0 => MouseButton::Primary,
                    _ => MouseButton::Other,
                };
                if !pressed {
                    self.control_click = false;
                }
                self.input.mouse_button(button, pressed, position, scale, modifiers, time_ns)
            }
            "pointerleave" => self.input.route(RouterInput::PointerLeave { scale, time_ns }),
            "pointercancel" | "lostpointercapture" if event.buttons() != 0 => {
                self.input.route(RouterInput::PointerCancel { scale, time: InputTimestamp::same(time_ns) })
            }
            _ => {}
        }
    }

    fn touch(&mut self, kind: &str, event: &web_sys::PointerEvent) {
        let Some(pointer_kind) = WebPointerKind::from_dom(kind) else { return };
        let raw = self.raw_pointer_event(pointer_kind, event, false, now_ns());
        self.pointers.route_touch(&mut self.input, &raw);
        host::wake();
    }

    fn flush_touches(&mut self) {
        self.input.touch_frame();
        self.sync_router_deadline();
    }

    fn next_deadline_ns(&self) -> Option<u64> {
        match (self.input.router.next_deadline_ns(), self.wheel_pinch.next_deadline_ns()) {
            (Some(router), Some(pinch)) => Some(router.min(pinch)),
            (router, pinch) => router.or(pinch),
        }
    }

    fn finish_wheel_pinch(&mut self, step: Option<PinchStep>) {
        if let Some(step) = step {
            self.input.route(step.into_router_input());
            self.sync_router_deadline();
        }
    }

    fn tick_wheel_pinch(&mut self, now_ns: u64) {
        if let Some(step) = self.wheel_pinch.tick(now_ns) {
            self.input.route(step.into_router_input());
        }
    }

    fn sync_router_deadline(&mut self) {
        let next = self.next_deadline_ns();
        if next != self.router_deadline_ns {
            self.router_deadline_ns = next;
            self.commands_waker.wake();
        }
    }

    fn pen(&mut self, kind: &str, event: &web_sys::PointerEvent) {
        let Some(pointer_kind) = WebPointerKind::from_dom(kind) else { return };
        let raw = self.raw_pointer_event(pointer_kind, event, true, now_ns());
        if let Some(pointer_id) = self.pointers.route_pen(&mut self.input, &raw, modifiers(self.keyboard, event)) {
            let _ = self.root.set_pointer_capture(pointer_id);
        }
    }

    fn wheel(&mut self, event: web_sys::Event) {
        let Ok(event) = event.dyn_into::<web_sys::WheelEvent>() else { return };
        event.prevent_default();
        let delta_x = event.delta_x();
        let delta_y = event.delta_y();
        let delta_mode = event.delta_mode();
        let Some(position) = self.mouse_logical(event.as_ref()) else { return };
        let momentum = js_sys::Reflect::get(&event, &"momentum".into()).ok().and_then(|value| value.as_bool());
        let raw = RawWheelPinchEvent {
            position_logical: position,
            delta_x,
            delta_y,
            delta_mode,
            ctrl_key: event.ctrl_key(),
            shift_key: event.shift_key(),
            alt_key: event.alt_key(),
            meta_key: event.meta_key(),
            buttons: event.buttons(),
            momentum,
            scale_factor: self.scale as f32,
            receipt_ns: now_ns(),
        };
        match self.wheel_pinch.on_wheel(raw, self.input.router.has_active_touches()) {
            WheelDecision::Pinch(steps) => {
                for step in steps.iter() { self.input.route(step.into_router_input()); }
                self.sync_router_deadline();
                return;
            }
            WheelDecision::Suppress { ended_pinch } => {
                self.finish_wheel_pinch(ended_pinch);
                return;
            }
            WheelDecision::Scroll { ended_pinch } => self.finish_wheel_pinch(ended_pinch),
        }
        let delta = [delta_x as f32, delta_y as f32];
        let is_momentum = momentum == Some(true);
        let motion = match delta_mode {
            web_sys::WheelEvent::DOM_DELTA_LINE => ScrollMotion::wheel(delta.map(|lines| (lines * 40.0).round() as i32)),
            web_sys::WheelEvent::DOM_DELTA_PAGE => ScrollMotion::wheel(delta.map(|pages| (pages * 120.0 * 3.0).round() as i32)),
            _ => ScrollMotion {
                source: ScrollSource::Unknown,
                delta: ScrollDelta::Pixels(delta),
                phase: if is_momentum { ScrollPhase::Momentum } else { ScrollPhase::Unknown },
                host_momentum: is_momentum || self.host_scroll_momentum,
            },
        };
        let modifiers = held_modifiers(self.keyboard, [event.ctrl_key(), event.shift_key(), event.alt_key(), event.meta_key()]);
        self.input.scroll(position, self.scale as f32, motion, modifiers, event_ns(event.time_stamp()));
    }

    fn sync_textarea(&mut self, window: FieldWindow) {
        if self.text.value() != window.text {
            self.text.set_value(&window.text);
        }
        let start = window.selection.start as u32;
        let end = window.selection.end as u32;
        if self.text.selection_start().ok().flatten() != Some(start)
            || self.text.selection_end().ok().flatten() != Some(end)
        {
            let _ = self.text.set_selection_range(start, end);
        }
        self.synced_field = window;
    }

    fn sync_textarea_from_ime(&mut self) {
        if !self.ime.enabled() || self.composing_dom || self.composition_drop.waits() || self.ime.state().composing {
            return;
        }
        let state = self.ime.state();
        let window = paragraph_window(&state.surrounding_text, state.cursor_byte, state.anchor_byte);
        if window != self.synced_field {
            self.sync_textarea(window);
        }
    }

    fn sync_composition_selection(&mut self, time_stamp: f64) {
        if !self.composing_dom || self.composition_data.is_empty() {
            return;
        }
        let start = self.text.selection_start().ok().flatten().unwrap_or(0) as usize;
        let end = self.text.selection_end().ok().flatten().unwrap_or(start as u32) as usize;
        let cursor = Some(composition_cursor(self.composition_origin, &self.composition_data, start, end));
        if cursor != self.composition_cursor {
            self.composition_cursor = cursor.clone();
            let data = self.composition_data.clone();
            self.text_inputs(DomText::CompositionUpdate { data: &data, cursor }.convert(), time_stamp);
        }
    }

    fn follow_keyboard_caret(&mut self, time_stamp: f64) {
        if !self.ime.enabled() || self.composition_drop.waits() {
            return;
        }
        let start = self.text.selection_start().ok().flatten().unwrap_or(0) as usize;
        let end = self.text.selection_end().ok().flatten().unwrap_or(start as u32) as usize;
        let edit = self.synced_field.caret_moved_by_keyboard(&self.text.value(), start..end, self.ime.selected_range_utf16());
        self.text_inputs(edit.map(WebTextInput::Edit), time_stamp);
        self.sync_textarea_from_ime();
    }

    fn drop_composition(&mut self) {
        let _ = self.text.blur();
        let state = self.ime.state();
        let window = paragraph_window(&state.surrounding_text, state.cursor_byte, state.anchor_byte);
        self.sync_textarea(window);
        self.schedule_refocus(2);
    }

    fn composition(&mut self, event: web_sys::Event) {
        if self.composition_drop.waits() {
            return;
        }
        let Ok(event) = event.dyn_into::<web_sys::CompositionEvent>() else { return };
        let kind = event.type_();
        if kind == "compositionstart" {
            self.composing_dom = true;
            self.handled_before_input = false;
            self.composition_origin = self.text.selection_start().ok().flatten().unwrap_or(0) as usize;
            self.composition_data.clear();
            self.composition_cursor = None;
            return;
        }
        let ended = kind == "compositionend";
        if ended {
            if !std::mem::replace(&mut self.composing_dom, false) {
                return;
            }
            self.composition_data.clear();
            self.composition_cursor = None;
        } else {
            self.composing_dom = true;
        }
        let data = event.data().unwrap_or_default();
        if !ended {
            self.composition_data = data.clone();
            self.composition_cursor = None;
        }
        let dom = if ended {
            DomText::CompositionEnd(&data)
        } else {
            DomText::CompositionUpdate { data: &data, cursor: None }
        };
        self.text_inputs(dom.convert(), event.time_stamp());
        if ended {
            let state = self.ime.state();
            let window = paragraph_window(&state.surrounding_text, state.cursor_byte, state.anchor_byte);
            self.sync_textarea(window);
        }
    }

    fn cancel_refocus(&mut self) {
        if let Some((handle, _)) = self.refocus_frame.take()
            && let Some(window) = web_sys::window()
        {
            let _ = window.cancel_animation_frame(handle);
        }
    }

    fn textarea_is_focused(&self) -> bool {
        let text: &web_sys::Element = self.text.as_ref();
        web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.active_element())
            .is_some_and(|active| active == *text)
    }

    fn focus_for_keyboard(&mut self) {
        let virtual_keyboard = opens_a_virtual_keyboard(self.pointer_down_kind);
        if virtual_keyboard {
            let canvas_bottom = self.root.get_bounding_client_rect().bottom();
            let viewport_unshrunk = visible_bottom(canvas_bottom, visual_viewport()) >= canvas_bottom - 0.5;
            if viewport_unshrunk {
                let _ = self.root.style().remove_property("height");
                let root = self.root.get_bounding_client_rect();
                self.pinned_width = Some(root.width());
                let _ = self.root.style().set_property("height", &format!("{}px", root.height()));
            }
            if should_blur_before_focus(
                self.blurs_before_refocus,
                true,
                self.textarea_is_focused(),
                viewport_unshrunk,
                self.ime.preedit().is_empty(),
            ) {
                let _ = self.text.blur();
            }
        }
        self.focus_text();
    }

    fn focus_text(&mut self) {
        self.cancel_refocus();
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = self.text.focus_with_options(&options);
    }

    fn schedule_refocus(&mut self, frames: u8) {
        self.cancel_refocus();
        let Some(window) = web_sys::window() else { return };
        let closure = Closure::<dyn FnMut(f64)>::new(move |_| {
            with_shell(|shell| {
                shell.refocus_frame = None;
                if !shell.ime.enabled() {
                    return;
                }
                if frames > 1 {
                    shell.schedule_refocus(frames - 1);
                } else if page_has_focus() {
                    shell.focus_text();
                    shell.sync_textarea_from_ime();
                }
            });
        });
        if let Ok(handle) = window.request_animation_frame(closure.as_ref().unchecked_ref()) {
            self.refocus_frame = Some((handle, closure));
        }
    }

    fn before_input(&mut self, event: web_sys::Event) {
        let Ok(event) = event.dyn_into::<web_sys::InputEvent>() else { return };
        self.handled_before_input = false;
        let input_type = event.input_type();
        let data = event.data().or_else(|| {
            event.data_transfer().and_then(|dt| dt.get_data("text/plain").ok()).filter(|s| !s.is_empty())
        });
        let field_len = ctk_runtime::ime::utf16_len(&self.synced_field.text);
        let target_range = input_target_range(&event, field_len);
        let cancelable = event.cancelable();
        let edits = DomText::BeforeInput {
            input_type: &input_type,
            data: data.as_deref(),
            target_range,
            selection: self.synced_field.selection.clone(),
            field_len,
            composing: event.is_composing(),
            cancelable,
            primary_modifier: self.keyboard.primary_modifier(),
        }
        .convert();
        if !edits.is_empty() {
            if cancelable {
                event.prevent_default();
            }
            self.handled_before_input = true;
            self.text_inputs(edits, event.time_stamp());
            self.sync_textarea_from_ime();
        }
    }

    fn on_input(&mut self, event: web_sys::Event) {
        if self.composition_drop.waits() {
            return;
        }
        let composing = event.dyn_ref::<web_sys::InputEvent>().is_some_and(web_sys::InputEvent::is_composing) || self.composing_dom;
        if composing {
            self.sync_composition_selection(event.time_stamp());
            return;
        }
        if std::mem::take(&mut self.handled_before_input) {
            let state = self.ime.state();
            let window = paragraph_window(&state.surrounding_text, state.cursor_byte, state.anchor_byte);
            self.sync_textarea(window);
            return;
        }
        let after_text = self.text.value();
        let start = self.text.selection_start().ok().flatten().unwrap_or(0) as usize;
        let end = self.text.selection_end().ok().flatten().unwrap_or(start as u32) as usize;
        let edits = diff_field_edit(&self.synced_field, &after_text, start..end);
        self.text_inputs(edits, event.time_stamp());
        let state = self.ime.state();
        let window = paragraph_window(&state.surrounding_text, state.cursor_byte, state.anchor_byte);
        self.sync_textarea(window);
    }

    fn key(&mut self, event: web_sys::Event, pressed: bool) -> bool {
        let Ok(event) = event.dyn_into::<web_sys::KeyboardEvent>() else { return false };
        if pressed {
            self.handled_before_input = false;
        }
        let key = event.key();
        let code = event.code();
        let ended = self.wheel_pinch.on_key(&key, &code, pressed, event.ctrl_key());
        self.finish_wheel_pinch(ended);
        let mut modifiers = held_modifiers(self.keyboard, [event.ctrl_key(), event.shift_key(), event.alt_key(), event.meta_key()]);
        if let Some(keysym) = modifier_keysym(&key) {
            modifiers = self.modifier_reports.held_after(keysym, pressed, modifiers);
        }
        let converted = DomText::Key {
            key: &key,
            code: &code,
            pressed,
            repeat: event.repeat(),
            composing: event.is_composing() || event.key_code() == 229,
            editing: self.ime.enabled(),
            modifiers,
        }
        .convert();
        let press = converted.iter().any(|input| matches!(input, WebTextInput::Key(ctk::KeyEvent::Press { .. })));
        self.text_inputs(converted, event.time_stamp());
        press
    }

    fn text_inputs(&mut self, inputs: impl IntoIterator<Item = WebTextInput>, time_stamp: f64) {
        let time_ns = event_ns(time_stamp);
        for input in inputs {
            let routed = match input {
                WebTextInput::Edit(edit) => self.ime.edit(edit).map(|ime| RouterInput::Ime { ime, time_ns }),
                WebTextInput::Key(key) => Some(RouterInput::Key { key, time_ns }),
            };
            if let Some(input) = routed {
                self.input.route(input);
            }
        }
    }

    fn set_ime(&mut self, state: ctk::ImeCursorState) {
        let caret_inside = caret_inside(self.ime.preedit(), self.composition_cursor.as_ref());
        let layout = textarea_layout(state.cursor_rect, state.vertical, caret_inside, [self.css_size[0] as f32, self.css_size[1] as f32]);
        if self.synced_textarea_box != Some(layout) {
            let style = self.text.style();
            for (property, value) in [
                ("left", format!("{}px", layout.left)),
                ("top", format!("{}px", layout.top)),
                ("width", format!("{}px", layout.width)),
                ("height", format!("{}px", layout.height)),
                ("font-size", format!("{}px", layout.font_size)),
                ("line-height", format!("{}px", layout.font_size)),
                ("writing-mode", layout.writing_mode.to_owned()),
            ] {
                let _ = style.set_property(property, &value);
            }
            self.synced_textarea_box = Some(layout);
        }
        if self.synced_purpose != Some(state.purpose) {
            for (name, value) in keyboard_attributes(state.purpose) {
                let _ = self.text.set_attribute(name, value);
            }
            self.synced_purpose = Some(state.purpose);
        }
        let sync = self.ime.set_state(state);
        let window = (self.ime.enabled() && !self.ime.state().composing).then(|| {
            let s = self.ime.state();
            paragraph_window(&s.surrounding_text, s.cursor_byte, s.anchor_byte)
        });
        match sync.keyboard {
            Some(KeyboardRequest::Show) => {
                self.composition_drop = CompositionDrop::default();
                self.handled_before_input = false;
                apply_editable_text_surface(&self.text.style());
                if let Some(window) = window {
                    self.sync_textarea(window);
                }
                if self.tap_focus.on_ime_show(opens_a_virtual_keyboard(self.pointer_down_kind)) == ShowFocus::Now {
                    self.focus_for_keyboard();
                }
            }
            Some(KeyboardRequest::Hide) => {
                self.tap_focus.on_ime_hide();
                self.cancel_refocus();
                self.composition_drop = CompositionDrop::default();
                self.composing_dom = false;
                self.handled_before_input = false;
                self.schedule_layout_sample();
                let _ = self.text.blur();
                self.sync_textarea(FieldWindow::default());
                apply_non_text_surface(&self.text.style());
            }
            None if sync.reset && self.ime.enabled() => {
                self.composing_dom = false;
                self.handled_before_input = false;
                if self.composition_drop.begin(page_has_focus()) {
                    self.drop_composition();
                }
            }
            None => {
                if self.ime.enabled() && !self.composing_dom && !self.composition_drop.waits()
                    && let Some(window) = window
                    && window != self.synced_field
                {
                    self.sync_textarea(window);
                }
            }
        }
    }

    fn drain_commands(&mut self) -> bool {
        while let Some(command) = COMMANDS.with(|commands| commands.borrow_mut().pop_front()) {
            match command {
                ShellCmd::OpenPopup(spec) => self.input.open_popup(spec, self.scale),
                ShellCmd::ClosePopup { slot, generation } => {
                    if self.input.close_popup(slot, Some(generation), false) {
                        self.place_popup(slot, None);
                    }
                }
                ShellCmd::SetCursor(decision) => {
                    self.cursors = decision;
                    self.apply_cursor();
                }
                ShellCmd::SetTitle(title) => {
                    if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                        document.set_title(&title.text);
                    }
                }
                ShellCmd::SetImeState(state) => self.set_ime(state),
                ShellCmd::SetFullscreen(fullscreen) => self.set_fullscreen(fullscreen),
                ShellCmd::RequestClose => self.input.link.request_close(),
                ShellCmd::CloseWindow => return true,
                ShellCmd::SetUnsavedWork(unsaved) => self.leave_guard = if unsaved { self.leave_guard.take().or_else(leave_guard) } else { None },
                ShellCmd::SetBackNavigable(navigable) => {
                    let effect = self.back_history.set_navigable(navigable);
                    self.apply_history(effect);
                }
                ShellCmd::BackUnhandled => {
                    let effect = self.back_history.on_unhandled();
                    self.apply_history(effect);
                }
                _ => {}
            }
        }
        false
    }

    fn apply_history(&mut self, effect: crate::back_history::HistoryEffect) {
        if !apply_history_effect(effect) {
            self.back_history.reconcile_failed(effect, has_back_marker());
        }
    }

    fn on_popstate(&mut self) {
        match self.back_history.on_popstate(has_back_marker()) {
            crate::back_history::PopstateOutcome::Ignored(effect) => {
                self.apply_history(effect);
            }
            crate::back_history::PopstateOutcome::NavigateBack => {
                self.input.route(RouterInput::BackGesture {
                    phase: ctk_runtime::router::BackGesturePhase::CommittedImmediate,
                    time_ns: now_ns(),
                });
                host::wake();
            }
        }
    }
    fn place_popup(&self, slot: PopupSlot, rect: Option<ctk_scene::Rect>) {
        let style = self.layers[popup_layer(slot)].style();
        let Some(rect) = rect else {
            let _ = style.set_property("display", "none");
            return;
        };
        for (property, value) in [("left", rect.x), ("top", rect.y), ("width", rect.width), ("height", rect.height)] {
            let _ = style.set_property(property, &format!("{value}px"));
        }
        let _ = style.set_property("display", "block");
    }
}

fn popup_layer(slot: PopupSlot) -> usize {
    let PopupSlot::Tooltip = slot;
    1
}

fn apply_history_effect(effect: crate::back_history::HistoryEffect) -> bool {
    match effect {
        crate::back_history::HistoryEffect::None => true,
        crate::back_history::HistoryEffect::Push => {
            let Some(history) = web_sys::window().and_then(|window| js_sys::Reflect::get(&window, &"history".into()).ok()) else {
                return false;
            };
            let Ok(push) = js_sys::Reflect::get(&history, &"pushState".into()) else {
                return false;
            };
            let Ok(func) = push.dyn_into::<js_sys::Function>() else {
                return false;
            };
            let state = js_sys::Object::new();
            if js_sys::Reflect::set(&state, &"__ctk_back".into(), &wasm_bindgen::JsValue::TRUE).is_err() {
                return false;
            }
            func.call2(&history, &state, &wasm_bindgen::JsValue::from_str("")).is_ok()
        }
        crate::back_history::HistoryEffect::Pop => {
            if !has_back_marker() {
                return false;
            }
            let Some(history) = web_sys::window().and_then(|window| js_sys::Reflect::get(&window, &"history".into()).ok()) else {
                return false;
            };
            let Ok(back) = js_sys::Reflect::get(&history, &"back".into()) else {
                return false;
            };
            let Ok(func) = back.dyn_into::<js_sys::Function>() else {
                return false;
            };
            func.call0(&history).is_ok()
        }
    }
}

fn has_back_marker() -> bool {
    web_sys::window()
        .and_then(|window| js_sys::Reflect::get(&window, &"history".into()).ok())
        .and_then(|history| js_sys::Reflect::get(&history, &"state".into()).ok())
        .and_then(|state| js_sys::Reflect::get(&state, &"__ctk_back".into()).ok())
        .and_then(|flag| flag.as_bool())
        .unwrap_or(false)
}

fn display_orientation() -> Option<(DisplayRotation, bool)> {
    let window = web_sys::window()?;
    let get = |obj: &wasm_bindgen::JsValue, key: &str| js_sys::Reflect::get(obj, &key.into()).ok();
    let parse = |val: Option<wasm_bindgen::JsValue>| {
        let angle = val?.as_f64().filter(|a| a.is_finite())?;
        Some(DisplayRotation::from_quarter_turns((angle.round() as i32).div_euclid(90).rem_euclid(4) as u32))
    };
    if let Some(orientation) = get(&window, "screen").and_then(|s| get(&s, "orientation")).filter(|o| o.is_object())
        && let Some(rotation) = parse(get(&orientation, "angle"))
    {
        let landscape = get(&orientation, "type")
            .and_then(|v| v.as_string())
            .map_or(!rotation.quarter_turns().is_multiple_of(2), |t| t.starts_with("landscape"));
        return Some((rotation, landscape));
    }
    let rotation = parse(get(&window, "orientation"))?;
    Some((rotation, !rotation.quarter_turns().is_multiple_of(2)))
}

struct WebPopupLayers;

impl PopupLayers for WebPopupLayers {
    fn place(&self, slot: PopupSlot, rect_logical: ctk_scene::Rect, _scale: f64) {
        SHELL.with(|shell| shell.borrow().as_ref().map(|shell| shell.place_popup(slot, Some(rect_logical))));
    }
}

struct ShellCommands {
    last_deadline: Option<u64>,
}

impl LoopBody for ShellCommands {
    fn handle(&mut self) -> Handled {
        let state = with_shell(|shell| {
            let now = now_ns();
            shell.tick_wheel_pinch(now);
            shell.input.route(RouterInput::Tick { time_ns: now });
            let stop = shell.drain_commands();
            let deadline = shell.next_deadline_ns();
            shell.router_deadline_ns = deadline;
            (stop, deadline)
        });
        let Some((false, deadline)) = state else {
            stop_shell();
            return Handled::Stop;
        };
        if std::mem::replace(&mut self.last_deadline, deadline) != deadline {
            Handled::Changed
        } else {
            Handled::Idle
        }
    }

    fn render(&mut self) -> Option<u64> {
        let deadline = with_shell(|shell| {
            let now = now_ns();
            shell.tick_wheel_pinch(now);
            shell.input.route(RouterInput::Tick { time_ns: now });
            let next = shell.next_deadline_ns();
            shell.router_deadline_ns = next;
            next
        }).flatten();
        self.last_deadline = deadline;
        deadline
    }
}

fn raw_pointer_sample(event: &web_sys::PointerEvent) -> RawWebPointerSample {
    let mouse: &web_sys::MouseEvent = event.as_ref();
    let precise: &PreciseMouseEvent = mouse.unchecked_ref();
    let pen: &PrecisePointerEvent = event.unchecked_ref();
    RawWebPointerSample {
        pointer_id: event.pointer_id(),
        pointer_type: event.pointer_type(),
        client_xy: [precise.client_x(), precise.client_y()],
        button: event.button(),
        buttons: event.buttons(),
        pressure: event.pressure(),
        tilt_deg: [event.tilt_x(), event.tilt_y()],
        altitude_azimuth: [pen.altitude_angle(), pen.azimuth_angle()],
        twist_deg: event.twist(),
        time_stamp_ms: event.time_stamp(),
    }
}

fn modifiers(keyboard: crate::browser::KeyboardPlatform, event: &web_sys::PointerEvent) -> KeyModifiers {
    held_modifiers(keyboard, [event.ctrl_key(), event.shift_key(), event.alt_key(), event.meta_key()])
}

fn held_modifiers(keyboard: crate::browser::KeyboardPlatform, [ctrl, shift, alt, logo]: [bool; 4]) -> KeyModifiers {
    KeyModifiers { ctrl, shift, alt, logo, primary_modifier: keyboard.primary_modifier() }
}

struct WebShellHandle(Arc<dyn LoopWaker>);

impl ShellHandle for WebShellHandle {
    fn send(&self, cmd: ShellCmd) {
        COMMANDS.with(|commands| commands.borrow_mut().push_back(cmd));
        self.0.wake();
    }

    fn stop(&self) {
        stop_shell();
    }

    fn note_key_handled(&self) {
        KEY_HANDLED.set(true);
    }
}

struct WebCompositor {
    frame_gate: Arc<FrameCallbackGate>,
}

impl WebCompositor {
    fn surface(instance: &wgpu::Instance, layer: usize) -> Result<wgpu::Surface<'static>, String> {
        let canvas = SHELL.with(|shell| shell.borrow().as_ref().map(|shell| shell.layers[layer].clone())).ok_or("The web shell is gone")?;
        instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(|error| error.to_string())
    }
}

impl CompositorPlatform for WebCompositor {
    fn create_popup_surface(&self, instance: &wgpu::Instance, slot: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
        Self::surface(instance, popup_layer(slot))
    }

    fn crops_swapchain(&self) -> bool {
        false
    }

    fn prefers_first_surface_format(&self) -> bool {
        true
    }

    fn request_main_frame_callback(&self) {
        if self.frame_gate.request() {
            host::request_frame();
        }
    }

    fn set_popup_viewport(&self, _slot: PopupSlot, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}

    fn request_popup_presentation_feedback(&self, _slot: PopupSlot, _seq: u64) -> bool {
        false
    }

    fn flush_main_commit(&self) {
        host::main_presented();
    }

    fn flush(&self) {}
}

fn input_target_range(event: &web_sys::InputEvent, field_utf16_len: usize) -> Option<std::ops::Range<usize>> {
    if !js_sys::Reflect::get(event, &"getTargetRanges".into()).ok().is_some_and(|v| v.is_function()) {
        return None;
    }
    let ranges = event.unchecked_ref::<RichInputEvent>().target_ranges();
    if ranges.length() != 1 {
        return None;
    }
    let range = ranges.get(0);
    let start_node = js_sys::Reflect::get(&range, &"startContainer".into()).ok()?;
    let end_node = js_sys::Reflect::get(&range, &"endContainer".into()).ok()?;
    if start_node != end_node {
        return None;
    }
    let node_type = js_sys::Reflect::get(&start_node, &"nodeType".into()).ok()?.as_f64()?;
    if node_type as u16 != 3 {
        return None;
    }
    let start = js_sys::Reflect::get(&range, &"startOffset".into()).ok()?.as_f64()? as usize;
    let end = js_sys::Reflect::get(&range, &"endOffset".into()).ok()?.as_f64()? as usize;
    (start <= end && end <= field_utf16_len).then_some(start..end)
}
