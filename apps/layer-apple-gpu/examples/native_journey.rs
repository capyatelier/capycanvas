#[cfg(target_os = "macos")]
fn main() {
    if let Err(err) = ctk_apple::run_app(journey::run) {
        eprintln!("native_journey: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod journey {
    use layer_ui_owner::GpuApp;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenuDelegate, NSTouch, NSTouchPhase, NSTouchType, NSView};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGDataProvider, CGImage, CGWindowImageOption, CGWindowListOption};
    use objc2_foundation::{NSPoint, NSProcessInfo, NSSet, NSSize, NSString};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    define_class!(
        #[unsafe(super(NSTouch))]
        #[name = "JourneyTouch"]
        #[ivars = (usize, f64)]
        struct JourneyTouch;

        impl JourneyTouch {
            #[unsafe(method(type))]
            fn kind(&self) -> NSTouchType { NSTouchType::Indirect }

            #[unsafe(method_id(identity))]
            fn identity(&self) -> Retained<AnyObject> {
                NSString::from_str(&format!("trackpad finger number {}", self.ivars().0)).into()
            }

            #[unsafe(method(normalizedPosition))]
            fn normalized_position(&self) -> NSPoint { NSPoint::new(self.ivars().1 + self.ivars().0 as f64 * 0.1, 0.5) }

            #[unsafe(method(deviceSize))]
            fn device_size(&self) -> NSSize { NSSize::new(453.0, 283.0) }
        }
    );

    define_class!(
        #[unsafe(super(NSEvent))]
        #[name = "JourneyTouches"]
        #[ivars = (usize, f64)]
        struct JourneyTouches;

        impl JourneyTouches {
            #[unsafe(method(timestamp))]
            fn timestamp(&self) -> f64 { NSProcessInfo::processInfo().systemUptime() }

            #[unsafe(method_id(touchesMatchingPhase:inView:))]
            fn touches(&self, _phase: NSTouchPhase, _view: Option<&NSView>) -> Retained<NSSet<NSTouch>> {
                let &(fingers, x) = self.ivars();
                let touches: Vec<Retained<NSTouch>> = (0..fingers).map(|finger| {
                    let touch = JourneyTouch::alloc().set_ivars((finger, x));
                    let touch: Retained<JourneyTouch> = unsafe { msg_send![super(touch), init] };
                    touch.into_super()
                }).collect();
                NSSet::from_retained_slice(&touches)
            }
        }
    );

    fn trackpad(fingers: usize, x: f64, send: fn(&NSView, &NSEvent)) {
        dispatch2::run_on_main(move |mtm: MainThreadMarker| {
            let window = NSApplication::sharedApplication(mtm).windows().firstObject().expect("journey window");
            let event = JourneyTouches::alloc().set_ivars((fingers, x));
            let event: Retained<JourneyTouches> = unsafe { msg_send![super(event), init] };
            send(&window.contentView().expect("content view"), &event);
        });
        std::thread::sleep(Duration::from_millis(16));
    }

    fn scrub(fingers: usize) {
        trackpad(fingers, 0.2, |view, event| view.touchesBeganWithEvent(event));
        for x in [0.3, 0.4, 0.5, 0.4, 0.3, 0.2, 0.3, 0.4, 0.5] {
            trackpad(fingers, x, |view, event| view.touchesMovedWithEvent(event));
        }
        trackpad(fingers, 0.5, |view, event| view.touchesEndedWithEvent(event));
    }

    fn wait_for(what: &str, timeout: Duration, mut ready: impl FnMut() -> bool) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while !ready() {
            if Instant::now() > deadline {
                return Err(format!("timed out waiting for {what}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn post(kind: NSEventType, position: [f32; 2]) {
        dispatch2::run_on_main(move |mtm: MainThreadMarker| {
            let app = NSApplication::sharedApplication(mtm);
            let window = app.windows().firstObject().expect("journey window");
            let height = window.contentView().expect("content view").bounds().size.height;
            let location = NSPoint::new(f64::from(position[0]), height - f64::from(position[1]));
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, location, NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(), None, 0, 1, 1.0,
            ).expect("synthetic mouse event");
            app.postEvent_atStart(&event, false);
        });
        std::thread::sleep(Duration::from_millis(16));
    }

    fn click(position: [f32; 2]) {
        post(NSEventType::LeftMouseDown, position);
        post(NSEventType::LeftMouseUp, position);
    }

    fn perform_menu_item(title: &'static str) -> bool {
        dispatch2::run_on_main(move |mtm: MainThreadMarker| {
            let bar = NSApplication::sharedApplication(mtm).mainMenu()?;
            (0..bar.numberOfItems()).find_map(|top| {
                let menu = bar.itemAtIndex(top)?.submenu()?;
                menu.delegate()?.menuNeedsUpdate(&menu);
                let index = menu.indexOfItemWithTitle(&NSString::from_str(title));
                (index >= 0).then(|| menu.performActionForItemAtIndex(index))
            })
        })
        .is_some()
    }

    fn capture(path: &Path) -> Result<(), String> {
        let (pixels, width, height) = dispatch2::run_on_main(|mtm: MainThreadMarker| {
            let window = NSApplication::sharedApplication(mtm).windows().firstObject()?;
            let null = CGRect::new(CGPoint::new(f64::INFINITY, f64::INFINITY), CGSize::new(0.0, 0.0));
            #[allow(deprecated)]
            let image = objc2_core_graphics::CGWindowListCreateImage(null, CGWindowListOption::OptionIncludingWindow, window.windowNumber() as u32, CGWindowImageOption::BoundsIgnoreFraming)?;
            let (width, height, row) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)), CGImage::bytes_per_row(Some(&image)));
            let data = CGDataProvider::data(CGImage::data_provider(Some(&image)).as_deref())?.to_vec();
            let mut rgba = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                for px in data[y * row..y * row + width * 4].as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            }
            Some((rgba, width as u32, height as u32))
        }).ok_or("window capture failed")?;
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header().and_then(|mut w| w.write_image_data(&pixels)).map_err(|e| e.to_string())
    }

    fn center(rect: [f32; 4]) -> [f32; 2] {
        [rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0]
    }

    fn steps(app: &GpuApp, out: &Path) -> Result<(), String> {
        app.wait_configured(Duration::from_secs(30))?;
        wait_for("launch gallery", Duration::from_secs(60), || app.target_rect(layer_ui_app::TargetQuery::GalleryNew).is_some()
            && app.query_owner().is_ok_and(|q| q.startup_complete && q.workspace_ready && !q.workspace_busy))?;
        app.dispatch(layer_ui::UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CreateQuick { preset: None } })?;
        wait_for("new drawing", Duration::from_secs(60), || app.target_rect(layer_ui_app::TargetQuery::GalleryNew).is_none()
            && app.query_owner().is_ok_and(|q| q.paint_ready && q.workspace_ready))?;
        let paint = "builtin:workspace:illustrator";
        app.dispatch(layer_ui::UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::Switch { id: paint.into() } })?;
        wait_for("Paint workspace", Duration::from_secs(30), || app.query_owner()
            .is_ok_and(|q| q.workspace_id.as_deref() == Some(paint) && q.paint_ready && q.workspace_ready && !q.workspace_busy))?;
        std::thread::sleep(Duration::from_millis(500));
        let owner = app.query_owner()?;
        println!("layout {:?}", app.layout());
        println!("work area {:?} canvas {:?} zoom {} frames {} error {:?}", owner.work_area_logical, owner.active_canvas, owner.camera_zoom, owner.frames_rendered, owner.host_error);
        capture(&out.join("launch.png"))?;
        let swap = app.target_rect(layer_ui_app::TargetQuery::ColorSwap).ok_or("color swap target")?;
        let color = owner.color_linear_srgb;
        click(center(swap));
        wait_for("color swap", Duration::from_secs(5), || app.query_owner().is_ok_and(|q| q.color_linear_srgb != color))?;
        println!("chrome click swapped the colors");
        let blend = app.target_rect(layer_ui_app::TargetQuery::LayerBlend).ok_or("layer blend target")?;
        click(center(blend));
        wait_for("blend menu popup", Duration::from_secs(5), || app.menu_popup_mapped())?;
        std::thread::sleep(Duration::from_millis(300));
        capture(&out.join("menu.png"))?;
        println!("chrome click opened the blend mode menu");
        click(center(blend));
        wait_for("blend menu close", Duration::from_secs(5), || !app.menu_popup_mapped())?;
        let before = app.query_owner()?.document_revision;
        let area = app.query_owner()?.work_area_logical;
        let start = [(area[0] + area[2] * 0.35) as f32, (area[1] + area[3] * 0.4) as f32];
        if app.blocks_canvas(start) {
            return Err(format!("stroke start {start:?} is covered by chrome"));
        }
        post(NSEventType::LeftMouseDown, start);
        for step in 1..=30 {
            let t = step as f32 / 30.0;
            post(NSEventType::LeftMouseDragged, [start[0] + 260.0 * t, start[1] + 90.0 * (t * 6.0).sin()]);
        }
        post(NSEventType::LeftMouseUp, [start[0] + 260.0, start[1]]);
        wait_for("stroke commit", Duration::from_secs(10), || app.query_owner().is_ok_and(|q| q.document_revision > before))?;
        std::thread::sleep(Duration::from_millis(500));
        capture(&out.join("stroke.png"))?;
        let stroked = app.query_owner()?.document_revision;
        println!("mouse stroke changed document revision {before} -> {stroked}");
        scrub(2);
        std::thread::sleep(Duration::from_millis(500));
        if app.query_owner()?.document_revision != stroked {
            return Err("two trackpad fingers changed the drawing".into());
        }
        for fingers in [3, 4] {
            let painted = app.query_owner()?.document_revision;
            scrub(fingers);
            wait_for("trackpad scrub", Duration::from_secs(10), || app.query_owner().is_ok_and(|q| q.document_revision != painted))?;
            std::thread::sleep(Duration::from_millis(500));
            capture(&out.join(format!("scrub-{fingers}.png")))?;
            println!("{fingers} trackpad fingers cleared the layer");
            let cleared = app.query_owner()?.document_revision;
            if !perform_menu_item("Undo") {
                return Err("the scrub left nothing to undo".into());
            }
            wait_for("undo of the scrub", Duration::from_secs(10), || app.query_owner().is_ok_and(|q| q.document_revision != cleared))?;
        }
        let stroked = app.query_owner()?.document_revision;
        if !perform_menu_item("Undo") {
            return Err("the menu bar has no enabled Undo item".into());
        }
        wait_for("menu bar undo", Duration::from_secs(10), || app.query_owner().is_ok_and(|q| q.document_revision != stroked))?;
        std::thread::sleep(Duration::from_millis(300));
        capture(&out.join("undo.png"))?;
        println!("menu bar Edit > Undo changed document revision {stroked} -> {}", app.query_owner()?.document_revision);
        Ok(())
    }

    pub fn run() {
        let out = std::env::var_os("CAPY_JOURNEY_OUT").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let app = layer_apple_gpu::launch_app(layer_apple_gpu::APP_ID, [1280, 860]).expect("launch");
        let result = steps(&app, &out);
        app.close();
        match result {
            Ok(()) => println!("native journey passed"),
            Err(err) => println!("native journey failed: {err}"),
        }
        ctk_apple::terminate_app();
    }
}
