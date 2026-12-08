use super::*;
use std::{path::Path, os::fd::AsRawFd};

struct SessionJob(u64);
impl Drop for SessionJob { fn drop(&mut self) { unsafe { capy_session_free(self.0) }; } }
impl SessionJob {
    fn run(&self) {
        assert_eq!(unsafe { capy_session_work(self.0, None, std::ptr::null_mut()) }, 0, "{:?}", self.error());
    }
    fn error(&self) -> Option<String> {
        let text = unsafe { capy_session_error(self.0) };
        if text==0 { return None; }
        let error = handles::take_text(text).to_string_lossy().into_owned();

        Some(error)
    }
}
fn open(app: &App, path: &Path, adopt: bool) -> SessionJob {
    let sessions = CString::new(path.parent().unwrap().parent().unwrap().to_str().unwrap()).unwrap();
    let scene = CString::new(path.file_name().unwrap().to_str().unwrap()).unwrap();
    SessionJob(unsafe { capy_apple_session_open(app.0, sessions.as_ptr(), scene.as_ptr(), adopt) })
}
fn claim(app: &App, path: &Path, adopt: bool) -> Option<String> {
    let task = open(app, path, adopt);
    assert_ne!(task.0, 0, "{:?}", app.borrow().error);
    task.run();
    assert_eq!(unsafe { capy_apple_session_adopt(app.0, task.0) }, 0, "{:?}", app.borrow().error);
    task.error()
}
fn restore(app: &App, path: &Path, observe: Option<SessionDestinationObserver>, context: *mut std::ffi::c_void) -> Vec<String> {
    let index = path.join("window.json");
    let restoring = || layer_ui::SessionManifest::read(&index).unwrap().unwrap().restoring.len();
    let mut errors = Vec::new();
    loop {
        let task = SessionJob(unsafe { capy_apple_session_restore_next(app.0) });
        if task.0 == 0 { assert_eq!(app.borrow().error, None); return errors; }
        let prepared = unsafe { capy_session_work(task.0, observe, context) } == 0;
        assert_eq!(restoring(), 1, "The attempt must be published before its drawing is read");
        if prepared { assert_eq!(unsafe { capy_apple_session_adopt(app.0, task.0) }, 0, "{:?}", app.borrow().error); }
        else { errors.push(task.error().unwrap()); }
        assert_eq!(unsafe { capy_session_restore_finished(task.0) }, 0, "{:?}", task.error());
        assert_eq!(restoring(), 0);
    }
}
fn choices(app: &App) -> Vec<serde_json::Value> {
    let text = unsafe { capy_apple_session_choices(app.0) };
    assert_ne!(text, 0, "{:?}", app.borrow().error);
    serde_json::from_slice(handles::take_text(text).to_bytes()).unwrap()
}
fn choose(app: &App, key: &str, later: bool) {
    let key = CString::new(key).unwrap();
    assert_eq!(unsafe { capy_apple_session_choose(app.0, key.as_ptr(), later) }, 0, "{:?}", app.borrow().error);
}
fn stored_files(path: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn visit(root: &Path, path: &Path, files: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() { visit(root, &entry.path(), files); }
            else if entry.file_name() != ".lock" {
                files.insert(entry.path().strip_prefix(root).unwrap().to_owned(), std::fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut files = Default::default();
    visit(path, path, &mut files);
    files
}
fn assert_stored_files_preserved(root: &Path, files: &std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>) {
    fn contains(path: &Path, files: &std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>) -> bool {
        if files.iter().all(|(relative, bytes)| std::fs::read(path.join(relative)).is_ok_and(|found| found == *bytes)) { return true; }
        std::fs::read_dir(path).unwrap().any(|entry| {
            let entry = entry.unwrap();
            entry.file_type().unwrap().is_dir() && contains(&entry.path(), files)
        })
    }
    assert!(!files.is_empty());
    assert!(contains(root, files), "The complete original session files must remain byte-for-byte intact");
}
fn launch(platform: u32, path: &Path) -> App {
    launch_observed(platform, path, None, false)
}
fn launch_observed(platform: u32, path: &Path, observe: Option<SessionDestinationObserver>, adopt: bool) -> App {
    launch_report(platform, path, observe, adopt).0
}
fn launch_report(platform: u32, path: &Path, observe: Option<SessionDestinationObserver>, adopt: bool) -> (App, Option<String>) {
    let (app, warning, _) = launch_with_failures(platform, path, observe, adopt);
    (app, warning)
}
fn launch_with_failures(platform: u32, path: &Path, observe: Option<SessionDestinationObserver>, adopt: bool) -> (App, Option<String>, Vec<serde_json::Value>) {
    launch_with_observer_context(platform, path, observe, adopt, std::ptr::null_mut())
}
fn launch_with_observer_context(platform: u32, path: &Path, observe: Option<SessionDestinationObserver>, adopt: bool,
    context: *mut std::ffi::c_void) -> (App, Option<String>, Vec<serde_json::Value>) {
    let app = App::unbound(platform);
    app.borrow().host.session.renderer_mut().0 = Some(native_renderer());
    app.draw_until_idle();
    let warning = claim(&app, path, adopt);
    let errors = restore(&app, path, observe, context);
    let failures = choices(&app);
    assert!(failures.iter().all(|failure| failure["error"].as_str().is_some_and(|error| !error.is_empty())));
    assert!(errors.iter().all(|error| failures.iter().any(|failure| failure["error"] == error.as_str())));
    app.draw_until_idle();
    let report = warning.into_iter().chain(failures.iter().map(|failure| failure["error"].as_str().unwrap().to_owned())).reduce(|first, next| format!("{first}\n\n{next}"));
    (app, report, failures)
}
#[derive(Default)]
struct OriginalObservation {
    uris: Vec<String>,
    destinations: Vec<u64>,
}
unsafe extern "C" fn observe_original(uri: *const std::ffi::c_char, context: *mut std::ffi::c_void) -> u64 {
    let uri = unsafe { CStr::from_ptr(uri) }.to_str().unwrap();
    let Some(path) = uri.strip_prefix("file://") else { return 0; };
    let Ok(file) = std::fs::File::open(path) else { return 0; };
    let destination = unsafe { capy_session_destination_read(file.as_raw_fd()) };
    if !context.is_null() {
        let observed = unsafe { &mut *context.cast::<OriginalObservation>() };
        observed.uris.push(uri.to_owned());
        observed.destinations.push(destination);
    }
    destination
}
#[test]
fn apple_saved_session_checks_original_before_clean_close() {
    for platform in [0, 1] {
        let root = std::env::temp_dir().join(format!("capy-apple-original-{}", layer_core::PortableId::random()));
        let path = root.join("packed").join("session");
        let original = root.join("drawing.capy");
        let uri = CString::new(format!("file://{}", original.display())).unwrap();
        let app = launch(platform, &path);
        app.stroke();
        app.draw_until_idle();
        let pixels = app.pixels();
        let save = ProjectJob::new(&app, false);
        let file = std::fs::File::create(&original).unwrap();
        assert_eq!(unsafe { capy_project_write(save.0, file.as_raw_fd()) }, 0);
        file.sync_all().unwrap();
        assert_eq!(unsafe { capy_apple_project_saved(app.0, save.0, c"drawing.capy".as_ptr(), uri.as_ptr()) }, 0);
        checkpoint(&app, 0, true);
        drop((save, file, app));
        let mut observed = OriginalObservation::default();
        let restored = launch_with_observer_context(platform, &path, Some(observe_original), false,
            (&mut observed as *mut OriginalObservation).cast()).0;
        assert_eq!(observed.uris, vec![uri.to_str().unwrap().to_owned()]);
        assert_eq!(observed.destinations.len(), 1);
        assert_ne!(observed.destinations[0], 0);
        assert!(handles::take::<CapySessionDestination>(observed.destinations[0]).is_none(),
            "Session work must consume the observed destination generation exactly once");
        let file = std::fs::File::open(&original).unwrap();
        let replacement = unsafe { capy_session_destination_read(file.as_raw_fd()) };
        assert_ne!(replacement, 0);
        assert_ne!(replacement, observed.destinations[0]);
        assert!(handles::take::<CapySessionDestination>(observed.destinations[0]).is_none());
        unsafe { capy_session_destination_free(replacement) };
        drop(file);
        assert_eq!(restored.pixels(), pixels);
        assert_eq!(restored.state()["document_file"]["modified"], false);
        checkpoint(&restored, 0, true);
        drop(restored);
        let unavailable = launch(platform, &path);
        assert_eq!(unavailable.pixels(), pixels);
        assert_eq!(unavailable.state()["document_file"]["modified"], true);
        assert_eq!(unavailable.state()["document_file"]["location"]["uri"], uri.to_str().unwrap());
        checkpoint(&unavailable, 0, false);
        drop(unavailable);
        let mut bytes = std::fs::read(&original).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&original, bytes).unwrap();
        let changed = launch_observed(platform, &path, Some(observe_original), false);
        assert_eq!(changed.pixels(), pixels);
        assert_eq!(changed.state()["document_file"]["modified"], true);
        assert_eq!(changed.state()["document_file"]["recovered"], true);
        drop(changed);
        std::fs::remove_file(&original).unwrap();
        let missing = launch_observed(platform, &path, Some(observe_original), false);
        assert_eq!(missing.pixels(), pixels);
        assert_eq!(missing.state()["document_file"]["modified"], true);
        drop(missing);
        std::fs::remove_dir_all(root).unwrap();
    }
}
fn capture(app: &App, exclusion: u64, clean: bool) -> SessionJob {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while unsafe { capy_apple_prepare_recovery(app.0, 2_000_000_000) } == 1 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let task = SessionJob(unsafe { capy_apple_session_capture(app.0, exclusion, clean, true) });
    assert!(!(task.0==0), "{:?}", app.borrow().error);
    task
}
fn checkpoint(app: &App, exclusion: u64, clean: bool) -> SessionJob {
    let task = capture(app, exclusion, clean);
    task.run();
    assert!(unsafe { capy_session_committed(task.0) });
    task
}
fn painted_session(name: &str) -> (std::path::PathBuf, Vec<u8>) {
    let path = std::env::temp_dir().join(format!("capy-apple-{name}-{}", layer_core::PortableId::random())).join("packed").join("scene");
    let app = launch(1, &path);
    app.stroke(); app.draw_until_idle();
    let painted = app.pixels();
    checkpoint(&app, 0, true);
    (path, painted)
}
fn claimed(path: &Path) -> App {
    let app = App::unbound(1);
    app.borrow().host.session.renderer_mut().0 = Some(native_renderer());
    app.draw_until_idle();
    assert_eq!(claim(&app, path, false), None);
    app
}
fn new_drawing(app: &App) -> ProjectJob {
    app.invoke("new_document");
    let project = ProjectJob::create(app, [96, 64]);
    assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Untitled".as_ptr(), c"".as_ptr()) }, 0);
    app.draw_until_idle();
    project
}
fn restore_one(app: &App) -> SessionJob {
    let attempt = SessionJob(unsafe { capy_apple_session_restore_next(app.0) });
    assert_ne!(attempt.0, 0, "{:?}", app.borrow().error);
    attempt.run();
    assert_eq!(unsafe { capy_apple_session_adopt(app.0, attempt.0) }, 0, "{:?}", app.borrow().error);
    assert_eq!(unsafe { capy_session_restore_finished(attempt.0) }, 0, "{:?}", attempt.error());
    attempt
}
fn header_editing(app: &App, editing: bool) {
    app.action(json!({"type":"customize","action":{"type":"header","action":{"type":"edit","editing":editing}}}));
    app.draw_until_idle();
}
#[test]
fn apple_startup_capture_keeps_its_own_store_when_a_later_restore_could_reuse_its_id() {
    let (path, painted) = painted_session("startup-capture");
    let index = path.join("window.json");
    let key = layer_ui::SessionManifest::read(&index).unwrap().unwrap().drawings[0].key.clone();
    let app = claimed(&path);
    header_editing(&app, true);
    let delayed = capture(&app, 0, false);
    header_editing(&app, false);
    let attempt = restore_one(&app);
    assert_eq!(app.borrow().window.documents.order().len(), 2, "A captured startup drawing is no longer replaceable");
    delayed.run();
    drop((attempt, delayed, app));
    let reopened = launch(1, &path);
    let restored = layer_ui::SessionManifest::read(&index).unwrap().unwrap().drawings.iter().find(|drawing| drawing.key == key).unwrap().id;
    super::document_tabs::switch(&reopened, restored, false);
    assert_eq!(reopened.pixels(), painted);
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn apple_frozen_collection_keeps_a_drawing_opened_after_its_capture() {
    let (path, _) = painted_session("frozen-collection");
    let app = claimed(&path);
    let frozen = capture(&app, 0, false);
    let project = new_drawing(&app);
    app.stroke(); app.draw_until_idle();
    let painted = app.pixels();
    let attempt = restore_one(&app);
    frozen.run();
    checkpoint(&app, 0, true);
    drop((attempt, frozen, project, app));
    let manifest = layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap();
    let opened = &manifest.drawings.iter().find(|drawing| drawing.id == manifest.active).unwrap().key;
    assert!(!path.join(opened).join(".retired").exists(), "Only an explicit removal retires a drawing's copy");
    let reopened = launch(1, &path);
    assert_eq!(reopened.borrow().window.documents.order().len(), 3);
    assert_eq!(reopened.pixels(), painted);
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn apple_orderly_close_ends_an_open_restore_and_the_next_start_attempts_it_again() {
    for prepared_first in [false, true] {
        let (path, painted) = painted_session("close-during-restore");
        let index = path.join("window.json");
        let app = claimed(&path);
        let attempt = SessionJob(unsafe { capy_apple_session_restore_next(app.0) });
        assert_ne!(attempt.0, 0, "{:?}", app.borrow().error);
        if prepared_first { attempt.run(); }
        checkpoint(&app, 0, true);
        let closed = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert!(closed.restoring.is_empty() && closed.blocked.is_empty() && closed.clean_exit);
        if prepared_first { assert_eq!(unsafe { capy_apple_session_adopt(app.0, attempt.0) }, -1); }
        else { assert_eq!(unsafe { capy_session_work(attempt.0, None, std::ptr::null_mut()) }, -1); }
        assert_eq!(unsafe { capy_session_restore_finished(attempt.0) }, 0, "{:?}", attempt.error());
        assert_eq!(layer_ui::SessionManifest::read(&index).unwrap().unwrap(), closed);
        assert_eq!(app.borrow().window.documents.order().len(), 1);
        drop((attempt, app));
        let (reopened, warning, failures) = launch_with_failures(1, &path, None, false);
        assert_eq!((warning, failures), (None, Vec::new()));
        assert_eq!(reopened.pixels(), painted);
        drop(reopened);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn apple_timed_checkpoint_defers_pending_package_tiles_until_forced() {
    use std::io::Seek;
    for platform in [0, 1] {
        let source = fixtures::drawing_app(platform, [96, 64]);
        fixtures::drag(&source, 1, 1, [24., 24.], [72., 40.]);
        let save = ProjectJob::new(&source, false);
        let mut file = fixtures::tempfile();
        assert_eq!(unsafe { capy_project_write(save.0, file.as_raw_fd()) }, 0, "{:?}", save.error());
        file.rewind().unwrap();
        let root = std::env::temp_dir().join(format!("capy-apple-pending-checkpoint-{}", layer_core::PortableId::random()));
        let path = root.join("packed").join("scene");
        let app = App::unbound(platform);
        app.borrow().host.session.renderer_mut().0 = Some(native_renderer());
        app.draw_until_idle();
        let stores = layer_host::session_stores::SessionStores::native(path.clone(), std::sync::Arc::new(|| {}));
        app.with(|native| stores.attach_window(&native.window, &native.host).unwrap());
        let project = ProjectJob::new(&app, true);
        assert_eq!(unsafe { capy_project_read(project.0, file.as_raw_fd(), c"Drawing.capy".as_ptr()) }, 0, "{:?}", project.error());
        assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Drawing.capy".as_ptr(), c"".as_ptr()) }, 0, "{:?}", app.borrow().error);
        assert_eq!(claim(&app, &path, false), None);
        assert!(app.document().memory().package_pending());
        let timed = SessionJob(unsafe { capy_apple_session_capture(app.0, 0, false, false) });
        assert_ne!(timed.0, 0, "{:?}", app.borrow().error);
        timed.run();
        assert!(!unsafe { capy_session_committed(timed.0) });
        let forced = SessionJob(unsafe { capy_apple_session_capture(app.0, 0, false, true) });
        assert_ne!(forced.0, 0, "{:?}", app.borrow().error);
        forced.run();
        assert!(unsafe { capy_session_committed(forced.0) });
        drop((forced, timed, project, app, stores, save, source));
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn presented_pixel(app: &App) -> [u8; 4] {
    let host = &app.borrow().host;
    let view = host.session.state().camera.view();
    let renderer = host.session.engine().backend().0.as_ref().unwrap();
    let device = renderer.device();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("session presented pixel"),
        size: wgpu::Extent3d { width: view.width_px, height: view.height_px, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(renderer,
        wgpu::TextureFormat::Rgba8UnormSrgb, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
    pollster::block_on(presenter.prepare(renderer)).unwrap();
    presenter.present(renderer, &texture.create_view(&Default::default()), view,
        host.session.state().palette.surround_linear).unwrap();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("session presented pixel readback"), size: wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0,
        origin: wgpu::Origin3d { x: view.width_px / 2, y: view.height_px / 2, z: 0 },
        aspect: wgpu::TextureAspect::All }, wgpu::TexelCopyBufferInfo { buffer: &buffer,
        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT), rows_per_image: Some(1) } },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 });
    renderer.queue().submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| { send.send(result).unwrap(); });
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(30)) }).unwrap();
    receive.recv_timeout(std::time::Duration::from_secs(30)).unwrap().unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    let pixel = mapped[..4].try_into().unwrap();
    drop(mapped); buffer.unmap(); pixel
}

#[test]
fn apple_fill_selection_survives_background_checkpoint_undo_redo_and_restart() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-fill-restart-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        let blank = app.pixels();
        app.invoke("add_layer");
        app.action(json!({"type":"set_layer_opacity","opacity":0.42}));
        app.action(json!({"type":"set_color","rgba":[0.1,0.3,0.9,1]}));
        app.invoke("select_all");
        app.invoke("fill_selection");
        let extent = app.document().composition().size;
        let center = ((extent[1] / 2 * extent[0] + extent[0] / 2) * 4) as usize;
        let sample = |pixels: &[u8]| <[u8; 4]>::try_from(&pixels[center..center + 4]).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let painted = loop {
            app.draw_frame();
            let pixels = app.pixels();
            let pixel = sample(&pixels);
            if i32::from(pixel[2]) > i32::from(pixel[0]) + 20 { break pixels; }
            assert!(std::time::Instant::now() < deadline, "platform {platform}: fill is not blue: {pixel:?}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        checkpoint(&app, 0, false);
        assert!(app.pixels() == painted, "platform {platform}: background checkpoint changed the fill");
        for (command, expected) in [("undo", &blank), ("redo", &painted)] {
            app.invoke(command);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                app.draw_frame();
                let actual = app.pixels();
                if actual == *expected { break; }
                assert!(std::time::Instant::now() < deadline,
                    "platform {platform}: {command} expected {:?}, got {:?}", sample(expected), sample(&actual));
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        app.invoke("deselect");
        checkpoint(&app, 0, false);
        let document = app.document().with_memory(Default::default());
        assert_eq!(app.state()["layers"].as_array().unwrap().len(), 3);
        drop(app);
        let restored = launch(platform, &path);
        assert_eq!(restored.state()["layers"].as_array().unwrap().len(), 3);
        assert_saved_document(&restored.document(), &document);
        let actual = restored.pixels();
        assert!(actual == painted,
            "platform {platform}: restart expected {:?}, restored {:?}", sample(&painted), sample(&actual));
        drop(restored);
        let first_presented = App::unbound(platform);
        let gpu = native_renderer();
        let staged = layer_host::GpuContext::of(&gpu).rasterizer(Default::default(), &Default::default(), false).unwrap();
        first_presented.borrow().host.session.renderer_mut().0 = Some(staged);
        let now = first_presented.frame_time(2_000_000_000);
        first_presented.borrow().host.prepare_canvas_frame(now, now, true).unwrap();
        assert!(!first_presented.borrow().host.startup.complete);
        assert_eq!(claim(&first_presented, &path, false), None);
        assert_eq!(restore(&first_presented, &path, None, std::ptr::null_mut()), Vec::<String>::new());
        let prepared = first_presented.pixels();
        assert!(prepared == painted, "platform {platform}: adopted prepared drawing is not blue");
        let before = presented_pixel(&first_presented);
        assert!(i32::from(before[2]) > i32::from(before[0]) + 20,
            "platform {platform}: prepared viewport is not blue: {before:?}");
        let now = first_presented.frame_time(2_000_000_000);
        first_presented.borrow().host.prepare_canvas_frame(now, now, false).unwrap();
        let backdrop = presented_pixel(&first_presented);
        first_presented.draw_until_idle();
        let viewport = presented_pixel(&first_presented);
        eprintln!("platform={platform} prepared={before:?} first={backdrop:?} settled={viewport:?}");
        assert_eq!(backdrop, before, "platform {platform}: the first frame must show the prepared drawing");
        assert_eq!(viewport, before, "platform {platform}: first presentation must retain the prepared viewport");
        let presented = first_presented.pixels();
        assert!(presented == painted,
            "platform {platform}: first presented frame expected {:?}, restored {:?}", sample(&painted), sample(&presented));
        drop(first_presented);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn apple_unreadable_sessions_preserve_copies_and_allow_editing_checkpointing_and_retry() {
    for platform in [0, 1] {
        for peer in [false, true] {
            let path = std::env::temp_dir().join(format!("capy-apple-unreadable-{}", layer_core::PortableId::random())).join("packed").join("scene");
            let app = launch(platform, &path);
            app.stroke(); app.draw_until_idle();
            let painted = app.pixels();
            if peer {
                app.invoke("new_document");
                let project = ProjectJob::create(&app, [96, 64]);
                assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Untitled".as_ptr(), c"".as_ptr()) }, 0);
                app.draw_until_idle();
            }
            checkpoint(&app, 0, true);
            drop(app);
            let index = path.join("window.json");
            let original = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
            let drawing = &original.drawings[0];
            let drawing_path = path.join(&drawing.key);
            let head_path = drawing_path.join("head.json");
            let original_heads = ["head.0", "head.1"].map(|name| std::fs::read(drawing_path.join(name)).ok());
            let store = pollster::block_on(layer_core::package::session_store::SessionStore::open(&drawing_path)).unwrap();
            let generation = store.generation().unwrap();
            drop(store);
            let metadata_path = drawing_path.join("generations").join(format!("{generation}.json"));
            let original_metadata = std::fs::read(&metadata_path).unwrap();
            let mut metadata: serde_json::Value = serde_json::from_slice(&original_metadata).unwrap();
            metadata["session"]["current"]["working"].as_object_mut().unwrap().remove("view_origin").unwrap();
            let incompatible = serde_json::to_vec(&metadata).unwrap();
            let head = serde_json::json!({"current": {"id": generation, "sha256": layer_ui::DestinationFingerprint::read(incompatible.as_slice()).unwrap().sha256}, "previous": null});
            let incompatible_head = serde_json::to_vec(&head).unwrap();
            std::fs::write(&metadata_path, &incompatible).unwrap();
            for name in ["head.0", "head.1"] {let file = drawing_path.join(name);if file.exists() {std::fs::remove_file(file).unwrap();}}
            std::fs::write(&head_path, &incompatible_head).unwrap();
            let (app, initial_failure, failures) = launch_with_failures(platform, &path, None, false);
            assert!(initial_failure.as_ref().is_some_and(|error| error.contains("view_origin")));
            assert_eq!(failures.iter().map(|failure| failure["key"].as_str().unwrap()).collect::<Vec<_>>(), vec![drawing.key.as_str()]);
            let failed = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
            assert!(failed.blocked.is_empty());
            assert!(failed.drawings.iter().any(|row| row.key == drawing.key));
            assert_eq!(app.borrow().window.documents.order().len(), 1);
            app.invoke("add_layer"); app.draw_until_idle();
            let live = app.document().with_memory(Default::default());
            checkpoint(&app, 0, true);
            let saved = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
            assert_ne!(saved.drawings.iter().find(|row| row.key == drawing.key).unwrap().id, app.borrow().window.documents.selected());
            assert_eq!(std::fs::read(&metadata_path).unwrap(), incompatible);
            assert_eq!(std::fs::read(&head_path).unwrap(), incompatible_head);
            drop(app);
            let (app, restarted_failure) = launch_report(platform, &path, None, false);
            assert_eq!(restarted_failure, initial_failure, "A known drawing failure must not become an unexplained interrupted restart");
            assert_saved_document(&app.document(), &live);
            checkpoint(&app, 0, false);
            choose(&app, &drawing.key, false);
            let failed_retry = restore(&app, &path, None, std::ptr::null_mut());
            assert!(failed_retry.len() == 1 && failed_retry[0].contains("view_origin"));
            assert_eq!(choices(&app).len(), 1);
            checkpoint(&app, 0, false);
            std::fs::write(&metadata_path, &original_metadata).unwrap();
            std::fs::remove_file(&head_path).unwrap();
            for (name, bytes) in ["head.0", "head.1"].into_iter().zip(original_heads) {if let Some(bytes) = bytes {std::fs::write(drawing_path.join(name), bytes).unwrap();}}
            choose(&app, &drawing.key, false);
            assert_eq!(restore(&app, &path, None, std::ptr::null_mut()), Vec::<String>::new());
            assert!(choices(&app).is_empty());
            app.draw_until_idle();
            assert_saved_document(&app.document(), &live);
            assert_eq!(app.borrow().window.documents.order().len(), 2);
            assert!(layer_ui::SessionManifest::read(&index).unwrap().unwrap().blocked.is_empty());
            let recovered = *app.borrow().window.documents.order().last().unwrap();
            assert_ne!(recovered, app.borrow().window.documents.selected());
            checkpoint(&app, 0, true);
            drop(app);
            let restored = launch(platform, &path);
            assert_eq!(restored.borrow().window.documents.order().len(), 2);
            super::document_tabs::switch(&restored, recovered, false);
            assert_eq!(restored.pixels(), painted);
            assert!(restored.borrow().host.session.engine().can_undo());
            drop(restored);
            std::fs::remove_dir_all(path).unwrap();
        }
    }
}

#[test]
fn apple_closing_new_work_keeps_unrestored_session_copies() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-unrestored-close-{}", layer_core::PortableId::random())).join("packed").join("scene");
        std::fs::create_dir_all(path.join("preserved")).unwrap();
        let head = path.join("preserved/head.json");
        std::fs::write(&head, b"unsupported head").unwrap();
        let manifest = layer_ui::SessionManifest::default().stage(vec![layer_ui::SessionDrawing { id: 1, key: "preserved".into() }], 1).unwrap();
        manifest.begin_restore(1).unwrap().publish(&path.join("window.json")).unwrap();
        let app = launch(platform, &path);
        app.stroke(); app.draw_until_idle();
        checkpoint(&app, 0, false);
        checkpoint(&app, u64::MAX, true);
        let preserved = layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap();
        assert_eq!(preserved.drawings.len(), 1);
        assert_eq!(preserved.drawings[0].key, "preserved");
        assert_eq!(preserved.blocked, vec![preserved.drawings[0].id]);
        assert_eq!(std::fs::read(&head).unwrap(), b"unsupported head");
        drop(app);
        let app = launch(platform, &path);
        checkpoint(&app, 0, true);
        assert_eq!(layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap().drawings.len(), 1);
        app.stroke(); app.draw_until_idle();
        checkpoint(&app, 0, true);
        assert_eq!(layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap().drawings.len(), 2);
        assert_eq!(std::fs::read(&head).unwrap(), b"unsupported head");
        drop(app);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn apple_closing_window_keeps_failed_drawing_and_next_start_attempts_it_again() {
    for platform in [0, 1] {
        let sessions = std::env::temp_dir().join(format!("capy-apple-failed-close-{}", layer_core::PortableId::random())).join("packed");
        let path = sessions.join("closed");
        let app = launch(platform, &path);
        app.stroke(); app.draw_until_idle();
        let painted = app.pixels();
        checkpoint(&app, 0, true);
        drop(app);
        let index = path.join("window.json");
        let key = layer_ui::SessionManifest::read(&index).unwrap().unwrap().drawings[0].key.clone();
        let store = path.join(&key);
        let heads = ["head.0", "head.1"].map(|name| std::fs::read(store.join(name)).ok());
        for name in ["head.0", "head.1"] { let _ = std::fs::remove_file(store.join(name)); }
        std::fs::write(store.join("head.json"), b"{}").unwrap();
        let (app, _, failures) = launch_with_failures(platform, &path, None, false);
        assert_eq!(failures.iter().map(|failure| failure["key"].as_str().unwrap()).collect::<Vec<_>>(), vec![key.as_str()]);
        app.stroke(); app.draw_until_idle();
        checkpoint(&app, 0, false);
        assert_eq!(layer_ui::SessionManifest::read(&index).unwrap().unwrap().drawings.len(), 2);
        let failed_files = stored_files(&store);
        checkpoint(&app, u64::MAX, true);
        let closed = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert_eq!(closed.drawings.iter().map(|drawing| drawing.key.as_str()).collect::<Vec<_>>(), vec![key.as_str()]);
        assert_eq!(stored_files(&store), failed_files);
        drop(app);
        std::fs::remove_file(store.join("head.json")).unwrap();
        for (name, bytes) in ["head.0", "head.1"].into_iter().zip(heads) { if let Some(bytes) = bytes { std::fs::write(store.join(name), bytes).unwrap(); } }
        let (next, warning, failures) = launch_with_failures(platform, &sessions.join("next"), None, true);
        assert_eq!((warning, failures), (None, Vec::new()));
        assert!(!path.exists());
        assert_eq!(next.borrow().window.documents.order().len(), 1);
        assert_eq!(next.pixels(), painted);
        assert!(next.borrow().host.session.engine().can_undo());
        drop(next);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn apple_explicit_failed_entry_discard_preserves_live_history_and_other_failed_copy() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-failed-discard-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        let blank = app.pixels();
        app.stroke(); app.draw_until_idle();
        let painted = app.pixels();
        assert_ne!(painted, blank);
        let document = app.document().with_memory(Default::default());
        checkpoint(&app, 0, true);
        drop(app);
        let index = path.join("window.json");
        let saved = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        let live = saved.active;
        let discarded = saved.drawings.iter().map(|drawing| drawing.id).max().unwrap() + 1;
        let retained = discarded + 1;
        let failed = vec![
            layer_ui::SessionDrawing { id: discarded, key: "discarded-failed".into() },
            layer_ui::SessionDrawing { id: retained, key: "retained-failed".into() },
        ];
        for drawing in &failed {
            std::fs::create_dir_all(path.join(&drawing.key)).unwrap();
            std::fs::write(path.join(&drawing.key).join("head.json"), b"{}").unwrap();
            std::fs::write(path.join(&drawing.key).join("preserved.bin"), drawing.key.as_bytes()).unwrap();
        }
        saved.stage(failed, live).unwrap().publish(&index).unwrap();
        let (app, warning, failures) = launch_with_failures(platform, &path, None, false);
        assert!(warning.is_some());
        assert_eq!(failures.iter().map(|failure| failure["id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![discarded, retained]);
        let retained_failure = failures.iter().find(|failure| failure["id"] == retained).unwrap().clone();
        let failed = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert!(failed.blocked.is_empty());
        assert_eq!(app.borrow().window.documents.order(), &[live]);
        let retained_files = stored_files(&path.join("retained-failed"));
        let key = c"discarded-failed";
        let discard = SessionJob(unsafe { capy_apple_session_discard(app.0, key.as_ptr()) });
        assert_ne!(discard.0, 0, "{:?}", app.borrow().error);
        discard.run();
        assert!(unsafe { capy_session_committed(discard.0) });
        drop(discard);
        assert_eq!(choices(&app), vec![retained_failure.clone()]);
        let committed = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert_eq!(committed.active, live);
        assert!(committed.blocked.is_empty());
        assert_eq!(committed.drawings.iter().map(|drawing| drawing.id).collect::<Vec<_>>(), vec![live, retained]);
        assert_eq!(stored_files(&path.join("retained-failed")), retained_files);
        assert_saved_document(app.borrow().host.session.engine().document(), &document);
        assert_eq!(app.pixels(), painted);
        app.invoke("undo"); app.draw_until_idle();
        assert_eq!(app.pixels(), blank);
        app.invoke("redo"); app.draw_until_idle();
        assert_eq!(app.pixels(), painted);
        assert_saved_document(app.borrow().host.session.engine().document(), &document);
        drop(app);
        let (reopened, warning, failures) = launch_with_failures(platform, &path, None, false);
        assert!(warning.is_some());
        assert_eq!(failures.iter().map(|failure| failure["id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![retained]);
        assert_eq!(failures, vec![retained_failure]);
        let reopened_manifest = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert_eq!(reopened_manifest.drawings, committed.drawings);
        assert!(reopened_manifest.blocked.is_empty());
        assert_eq!(reopened_manifest.active, live);
        assert_eq!(stored_files(&path.join("retained-failed")), retained_files);
        assert_eq!(reopened.pixels(), painted);
        assert_saved_document(reopened.borrow().host.session.engine().document(), &document);
        reopened.invoke("undo"); reopened.draw_until_idle();
        assert_eq!(reopened.pixels(), blank);
        reopened.invoke("redo"); reopened.draw_until_idle();
        assert_eq!(reopened.pixels(), painted);
        drop(reopened);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn apple_shared_image_objects_keep_f64_poses_pixels_and_history_across_workers_and_restart() {
    use std::io::Seek;
    let packages: [(&str, &[u8]); 3] = [
        ("builtin", include_bytes!("../../../../crates/layer-core/tests/fixtures/shared-image-f64-builtin.capy")),
        ("icc", include_bytes!("../../../../crates/layer-core/tests/fixtures/shared-image-f64-icc.capy")),
        ("nearest", include_bytes!("../../../../crates/layer-core/tests/fixtures/shared-image-f64-nearest.capy")),
    ];
    for platform in [0, 1] {
        for (name, bytes) in packages {
            let path = std::env::temp_dir().join(format!("capy-apple-objects-{}", layer_core::PortableId::random())).join("packed").join("scene");
            let app = launch(platform, &path);
            let open = ProjectJob::new(&app, true);
            assert_eq!(unsafe { capy_project_read_bytes(open.0, bytes.as_ptr(), bytes.len(), c"Objects.capy".as_ptr()) }, 0, "{:?}", open.error());
            assert_eq!(unsafe { capy_apple_project_adopt(app.0, open.0, c"Objects.capy".as_ptr(), c"".as_ptr()) }, 0);
            app.draw_until_prepared(true);
            let expected = app.document().clone();
            let objects: Vec<_> = expected.artwork.objects.iter().map(|(_, _, object)| object).collect();
            assert_eq!(objects.len(), 3);
            assert!(objects.iter().all(|object| object.image.same_owner(&objects[0].image)));
            assert!(objects.iter().any(|object| object.affine.0[4].to_bits() == 16777217.125f64.to_bits()));
            assert!(expected.artwork.paint.iter().all(|(_, _, paint)| paint.base.as_ref().unwrap().image.same_owner(&objects[0].image)));
            assert_eq!(expected.scene().order().iter().filter(|handle| expected.scene().object_layer(**handle).is_some()).count(), 3);
            let owner = expected.scene().order().iter().copied().find(|handle|
                expected.scene().occurrence(*handle).unwrap().name.as_ref() == "Images").unwrap();
            let visible = app.pixels();
            assert!(visible.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0), "{platform} {name}: object pixels");
            app.layer_action(json!({"op":"visibility","id":layer_ui::occurrence_token(owner),"value":false}));
            app.draw_until_idle();
            let hidden = app.pixels();
            assert!(hidden.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0), "{platform} {name}: only objects were visible");
            for (command, pixels) in [("undo", &visible), ("redo", &hidden), ("undo", &visible)] {
                app.invoke(command); app.draw_until_idle(); assert_eq!(&app.pixels(), pixels);
            }
            let mut file = fixtures::tempfile();
            let save = ProjectJob::new(&app, false);
            assert_eq!(unsafe { capy_project_write(save.0, file.as_raw_fd()) }, 0, "{:?}", save.error());
            file.rewind().unwrap();
            let reopened = App::new(platform);
            reopened.borrow().host.session.renderer_mut().0 = Some(native_renderer());
            reopened.draw_until_idle();
            let read = ProjectJob::new(&reopened, true);
            assert_eq!(unsafe { capy_project_read(read.0, file.as_raw_fd(), c"Objects.capy".as_ptr()) }, 0, "{:?}", read.error());
            assert_eq!(unsafe { capy_apple_project_adopt(reopened.0, read.0, c"Objects.capy".as_ptr(), c"".as_ptr()) }, 0);
            reopened.draw_until_prepared(true);
            assert_saved_document(&reopened.document(), &expected);
            assert_eq!(reopened.pixels(), visible);
            assert_eq!(unsafe { capy_apple_suspend_renderer(reopened.0) }, 0);
            let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(expected.composition().color).unwrap();
            reopened.with(|native|native.metal.install_renderer(&mut native.host, gpu.into()).unwrap());
            reopened.draw_until_prepared(true);
            assert_eq!(reopened.pixels(), visible);
            checkpoint(&app, 0, true);
            drop((read, reopened, save, open, app));
            let restored = launch(platform, &path);
            assert_saved_document(&restored.document(), &expected);
            assert_eq!(restored.pixels(), visible);
            restored.invoke("redo"); restored.draw_until_idle(); assert_eq!(restored.pixels(), hidden);
            restored.invoke("undo"); restored.draw_until_idle(); assert_eq!(restored.pixels(), visible);
            drop(restored);
            std::fs::remove_dir_all(path).unwrap();
        }
    }
}

#[test]
fn apple_session_restart_preserves_pixels_history_selection_and_close_membership() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-session-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        app.invoke("zoom_in");
        app.invoke("rotate_right");
        app.draw_until_idle();
        let camera = app.state()["camera"].clone();
        let blank = app.pixels();
        app.stroke();
        app.draw_until_idle();
        let painted = app.pixels();
        app.invoke("select_all");
        app.draw_until_idle();
        let working = app.document().working.clone();
        let file = app.state()["document_file"].clone();
        checkpoint(&app, 0, true);
        let first_key = layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap().drawings[0].key.clone();
        drop(app);
        let restored = launch(platform, &path);
        assert_eq!(restored.pixels(), painted);
        assert_eq!(restored.document().working, working);
        assert_eq!(restored.state()["document_file"]["modified"], file["modified"]);
        assert_eq!(restored.state()["document_file"]["recovered"], false);
        for axis in [0, 1] {
            assert!((restored.state()["camera"]["translation"][axis].as_f64().unwrap() - camera["translation"][axis].as_f64().unwrap()).abs() < 0.001);
        }
        for key in ["zoom", "rotation", "flipped"] { assert_eq!(restored.state()["camera"][key], camera[key]); }
        restored.invoke("undo");
        restored.draw_until_idle();
        restored.invoke("undo");
        restored.draw_until_idle();
        assert_eq!(restored.pixels(), blank);
        restored.invoke("redo");
        restored.draw_until_idle();
        assert_eq!(restored.pixels(), painted);
        checkpoint(&restored, 0, false);
        drop(restored);
        let recovered = launch(platform, &path);
        assert_eq!(recovered.state()["document_file"]["recovered"], true);
        let save = ProjectJob::new(&recovered, false);
        let file = fixtures::tempfile();
        assert_eq!(unsafe { capy_project_write(save.0, file.as_raw_fd()) }, 0);
        assert_eq!(unsafe { capy_apple_project_saved(recovered.0, save.0, c"Saved.capy".as_ptr(), c"file:///session-fixture.capy".as_ptr()) }, 0);
        assert_eq!(recovered.state()["document_file"]["recovered"], false);
        checkpoint(&recovered, u64::MAX, true);
        drop((save, recovered));
        let fresh = launch(platform, &path);
        assert!(!fresh.borrow().host.session.engine().can_undo());
        fresh.stroke(); fresh.draw_until_idle();
        checkpoint(&fresh, 0, true);
        assert_ne!(layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap().drawings[0].key, first_key);
        drop(fresh);
        std::fs::remove_dir_all(path).unwrap();
    }
}
#[test]
fn apple_session_stale_startup_appends_without_overwriting_new_input() {
    for (platform, interrupted_publication) in [0, 1].into_iter().flat_map(|platform| [false, true].map(|failure| (platform, failure))) {
        let path = std::env::temp_dir().join(format!("capy-apple-session-stale-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        app.invoke("add_layer");
        app.draw_until_idle();
        let saved = app.document().with_memory(Default::default());
        checkpoint(&app, 0, false);
        drop(app);
        let app = App::unbound(platform);
        app.borrow().host.session.renderer_mut().0 = Some(native_renderer());
        app.draw_until_idle();
        let task = open(&app, &path, false);
        assert!(!(task.0==0));
        app.invoke("add_layer");
        app.stroke(); app.draw_until_idle();
        let selected = app.borrow().window.documents.selected();
        let pixels = app.pixels();
        let current = app.document().with_memory(Default::default());
        task.run();
        assert_eq!(unsafe { capy_apple_session_adopt(app.0, task.0) }, 0, "{:?}", app.borrow().error);
        let attempt = SessionJob(unsafe { capy_apple_session_restore_next(app.0) });
        assert_ne!(attempt.0, 0, "{:?}", app.borrow().error);
        attempt.run();
        assert_eq!(unsafe { capy_apple_session_adopt(app.0, attempt.0) }, 0, "{:?}", app.borrow().error);
        if interrupted_publication {
            let index = path.join("window.json");
            let held = path.join("held-window.json");
            std::fs::rename(&index, &held).unwrap();
            std::fs::create_dir(&index).unwrap();
            assert_eq!(unsafe { capy_session_restore_finished(attempt.0) }, -1);
            assert!(attempt.error().is_some());
            std::fs::remove_dir(&index).unwrap();
            std::fs::rename(&held, &index).unwrap();
        } else {
            assert_eq!(unsafe { capy_session_restore_finished(attempt.0) }, 0, "{:?}", attempt.error());
        }
        assert_eq!(unsafe { capy_apple_session_restore_next(app.0) }, 0);
        assert_eq!(app.borrow().window.documents.selected(), selected);
        assert_eq!(app.borrow().window.documents.order().len(), 2);
        assert_project_document(&app.document(), &current);
        assert_eq!(app.pixels(), pixels);
        assert!(app.borrow().host.session.engine().can_undo());
        checkpoint(&app, 0, true);
        let restored_id = *app.borrow().window.documents.order().iter().find(|id| **id != selected).unwrap();
        super::document_tabs::switch(&app, restored_id, false);
        assert_saved_document(&app.document(), &saved);
        super::document_tabs::switch(&app, selected, false);
        checkpoint(&app, 0, true);
        drop((attempt, task, app));
        let reopened = launch(platform, &path);
        assert_eq!(reopened.borrow().window.documents.selected(), selected);
        assert_eq!(reopened.borrow().window.documents.order().len(), 2);
        assert_eq!(reopened.pixels(), pixels);
        assert!(reopened.borrow().host.session.engine().can_undo());
        drop(reopened);
        std::fs::remove_dir_all(path).unwrap();
    }
}
#[test]
fn apple_session_failed_peer_checkpoint_keeps_closing_drawing_indexed() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-session-close-failure-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        app.invoke("new_document");
        let project = ProjectJob::create(&app, [96, 64]);
        assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Untitled".as_ptr(), c"".as_ptr()) }, 0);
        app.draw_until_idle();
        checkpoint(&app, 0, false);
        let manifest = layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap();
        assert_eq!(manifest.drawings.len(), 2);
        let closing = manifest.drawings[0].id;
        let peer = manifest.drawings.iter().find(|drawing| drawing.id == manifest.active).unwrap();
        app.invoke("add_layer");
        app.draw_until_idle();
        let generation = path.join(&peer.key).join("generations");
        let held = path.join(&peer.key).join("held-generations");
        std::fs::rename(&generation, &held).unwrap();
        std::fs::write(&generation, b"blocked").unwrap();
        let task = SessionJob(unsafe { capy_apple_session_capture(app.0, closing, false, true) });
        assert_ne!(task.0, 0);
        assert_eq!(unsafe { capy_session_work(task.0, None, std::ptr::null_mut()) }, -1);
        assert!(!unsafe { capy_session_committed(task.0) });
        let retained = layer_ui::SessionManifest::read(&path.join("window.json")).unwrap().unwrap();
        assert_eq!(retained.drawings, manifest.drawings);
        assert!(["head.0", "head.1"].into_iter().any(|name| path.join(&manifest.drawings[0].key).join(name).is_file()));
        std::fs::remove_file(&generation).unwrap();
        std::fs::rename(&held, &generation).unwrap();
        checkpoint(&app, 0, true);
        drop((task, project, app));
        std::fs::remove_dir_all(path).unwrap();
    }
}
#[test]
fn apple_new_window_adopts_the_newest_unlocked_session_with_drawings() {
    let sessions = std::env::temp_dir().join(format!("capy-apple-sessions-{}", layer_core::PortableId::random())).join("packed");
    let pause = || std::thread::sleep(std::time::Duration::from_millis(20));
    let older = launch(1, &sessions.join("older"));
    older.stroke(); older.draw_until_idle();
    checkpoint(&older, 0, false);
    drop(older);
    pause();
    let newer = launch(1, &sessions.join("newer"));
    newer.stroke();
    newer.draw_until_idle();
    let painted = newer.pixels();
    checkpoint(&newer, 0, false);
    drop(newer);
    pause();
    let closed = launch(1, &sessions.join("closed"));
    checkpoint(&closed, u64::MAX, true);
    drop(closed);
    pause();
    let busy = launch(1, &sessions.join("busy"));
    checkpoint(&busy, 0, false);
    let unadopted = launch(1, &sessions.join("unadopted"));
    assert!(sessions.join("newer").is_dir());
    drop(unadopted);
    let adopted = launch_observed(1, &sessions.join("adopted"), None, true);
    assert_eq!(adopted.pixels(), painted);
    assert!(!sessions.join("newer").exists());
    assert!(sessions.join("busy").is_dir() && sessions.join("closed").is_dir());
    checkpoint(&adopted, 0, true);
    drop(adopted);
    let restored = launch_observed(1, &sessions.join("adopted"), None, true);
    assert_eq!(restored.pixels(), painted);
    assert!(sessions.join("older").is_dir());
    let second = launch_observed(1, &sessions.join("second"), None, true);
    assert!(!sessions.join("older").exists());
    checkpoint(&second, u64::MAX, true);
    drop(second);
    let fresh = launch_observed(1, &sessions.join("fresh"), None, true);
    assert_eq!(layer_ui::SessionManifest::read(&sessions.join("fresh/window.json")).unwrap(), None);
    assert!(sessions.join("busy/window.json").is_file() && sessions.join("adopted/window.json").is_file());
    drop((fresh, restored, busy));
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn apple_scene_adoption_preserves_own_unindexed_drawing_heads() {
    for platform in [0, 1] {
        for missing in [false, true] {
            let sessions = std::env::temp_dir().join(format!("capy-apple-unindexed-{}", layer_core::PortableId::random())).join("packed");
            let own = sessions.join("own");
            let app = launch(platform, &own);
            app.stroke(); app.draw_until_idle(); checkpoint(&app, 0, false);
            drop(app);
            if missing { std::fs::remove_file(own.join("window.json")).unwrap(); }
            else { std::fs::write(own.join("window.json"), serde_json::to_vec(&layer_ui::SessionManifest::default()).unwrap()).unwrap(); }
            let preserved = stored_files(&own);
            let other = launch(platform, &sessions.join("other"));
            other.invoke("add_layer"); other.draw_until_idle(); checkpoint(&other, 0, true);
            drop(other);
            let app = launch_observed(platform, &own, None, true);
            assert_stored_files_preserved(&sessions, &preserved);
            app.invoke("add_layer"); app.draw_until_idle(); checkpoint(&app, 0, true);
            assert_stored_files_preserved(&sessions, &preserved);
            drop(app);
            let reopened = launch(platform, &own);
            checkpoint(&reopened, 0, true);
            assert_stored_files_preserved(&sessions, &preserved);
            drop(reopened);
            std::fs::remove_dir_all(sessions).unwrap();
        }
    }
}

#[test]
fn apple_invalid_window_membership_preserves_all_files_and_allows_new_checkpoints() {
    for platform in [0, 1] {
        for corruption in ["truncated", "active", "duplicate", "missing"] {
            let sessions = std::env::temp_dir().join(format!("capy-apple-invalid-membership-{}", layer_core::PortableId::random())).join("packed");
            let path = sessions.join("own");
            let app = launch(platform, &path);
            app.stroke(); app.draw_until_idle(); checkpoint(&app, 0, true);
            drop(app);
            let index = path.join("window.json");
            let mut manifest: Value = serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
            match corruption {
                "active" => manifest["active"] = json!(999),
                "duplicate" => {
                    let duplicate = manifest["drawings"][0].clone();
                    manifest["drawings"].as_array_mut().unwrap().push(duplicate);
                }
                "missing" => { manifest.as_object_mut().unwrap().remove("drawings"); }
                _ => {},
            }
            let bytes = if corruption == "truncated" { b"{\"generation\":".to_vec() } else { serde_json::to_vec(&manifest).unwrap() };
            std::fs::write(&index, &bytes).unwrap();
            let mut preserved = stored_files(&path);
            preserved.remove(Path::new("window.json"));
            let fresh = launch_observed(platform, &path, None, true);
            assert_stored_files_preserved(&sessions, &preserved);
            assert!(std::fs::read_dir(&path).unwrap().map(|entry| entry.unwrap().path()).any(|list| list.file_name().unwrap().to_string_lossy().starts_with("preserved-") && std::fs::read(list).unwrap() == bytes));
            assert!(!fresh.borrow().host.session.engine().can_undo());
            fresh.stroke(); fresh.draw_until_idle();
            let pixels = fresh.pixels();
            checkpoint(&fresh, 0, true);
            assert_stored_files_preserved(&sessions, &preserved);
            drop(fresh);
            let reopened = launch(platform, &path);
            assert_eq!(reopened.pixels(), pixels);
            assert!(reopened.borrow().host.session.engine().can_undo());
            checkpoint(&reopened, 0, true);
            assert_stored_files_preserved(&sessions, &preserved);
            drop(reopened);
            std::fs::remove_dir_all(sessions).unwrap();
        }
    }
}

#[test]
fn apple_recovery_reports_each_known_failure_separately_from_interrupted_attempts() {
    for platform in [0, 1] {
        let sessions = std::env::temp_dir().join(format!("capy-apple-restore-reasons-{}", layer_core::PortableId::random())).join("packed");
        let path = sessions.join("known");
        for (key, bytes) in [("invalid-json", b"not json".as_slice()), ("missing-head-field", b"{}".as_slice())] {
            std::fs::create_dir_all(path.join(key)).unwrap();
            std::fs::write(path.join(key).join("head.json"), bytes).unwrap();
        }
        let drawings = vec![layer_ui::SessionDrawing { id: 1, key: "invalid-json".into() },
            layer_ui::SessionDrawing { id: 2, key: "missing-head-field".into() }];
        layer_ui::SessionManifest::default().stage(drawings, 1).unwrap().publish(&path.join("window.json")).unwrap();
        let (app, _, failures) = launch_with_failures(platform, &path, None, false);
        let error = |key: &str| failures.iter().find(|failure| failure["key"] == key).unwrap()["error"].as_str().unwrap().to_owned();
        assert!(error("invalid-json").contains("expected ident"), "Missing first drawing's exact decode error: {failures:?}");
        assert!(error("missing-head-field").contains("missing field"), "Missing second drawing's exact decode error: {failures:?}");
        checkpoint(&app, 0, true);
        drop(app);
        let (app, _, reopened) = launch_with_failures(platform, &path, None, false);
        assert_eq!(reopened, failures);
        drop(app);
        let interrupted = sessions.join("interrupted");
        std::fs::create_dir_all(&interrupted).unwrap();
        let manifest = layer_ui::SessionManifest::default().stage(vec![layer_ui::SessionDrawing { id: 1, key: "interrupted-drawing".into() }], 1).unwrap().begin_restore(1).unwrap();
        manifest.publish(&interrupted.join("window.json")).unwrap();
        let (app, interrupted_failure) = launch_report(platform, &interrupted, None, false);
        assert!(interrupted_failure.unwrap().to_ascii_lowercase().contains("interrupted"));
        drop(app);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn apple_restored_window_reserves_failed_ids_before_creating_another_drawing() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-reserved-restore-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        app.stroke(); app.draw_until_idle(); checkpoint(&app, 0, true);
        drop(app);
        let index = path.join("window.json");
        let original = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        let failed = original.drawings[0].id + 1;
        let damaged = path.join("failed-drawing");
        std::fs::create_dir_all(&damaged).unwrap();
        let head = damaged.join("head.json");
        std::fs::write(&head, b"{}").unwrap();
        original.stage(vec![layer_ui::SessionDrawing { id: failed, key: "failed-drawing".into() }], original.active).unwrap().publish(&index).unwrap();
        let app = launch(platform, &path);
        app.invoke("new_document");
        let project = ProjectJob::create(&app, [96, 64]);
        assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Untitled".as_ptr(), c"".as_ptr()) }, 0);
        app.draw_until_idle();
        assert_ne!(app.borrow().window.documents.selected(), failed);
        checkpoint(&app, 0, true);
        assert_eq!(std::fs::read(&head).unwrap(), b"{}");
        let saved = layer_ui::SessionManifest::read(&index).unwrap().unwrap();
        assert!(saved.drawings.contains(&layer_ui::SessionDrawing { id: failed, key: "failed-drawing".into() }));
        assert_eq!(saved.drawings.len(), 3);
        drop((project, app));
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn apple_unrelated_cleanup_failure_does_not_block_restoration_or_new_checkpoints() {
    for platform in [0, 1] {
        let path = std::env::temp_dir().join(format!("capy-apple-cleanup-warning-{}", layer_core::PortableId::random())).join("packed").join("scene");
        let app = launch(platform, &path);
        app.stroke(); app.draw_until_idle();
        let pixels = app.pixels();
        checkpoint(&app, 0, true);
        drop(app);
        let orphan = path.join("unreferenced-copy");
        std::fs::create_dir_all(orphan.join("resources")).unwrap();
        std::fs::create_dir_all(orphan.join("generations")).unwrap();
        std::fs::write(orphan.join(".lock"), b"").unwrap();
        std::fs::write(orphan.join(".retiring"), b"invalid").unwrap();
        let (app, warning) = launch_report(platform, &path, None, false);
        assert_eq!(warning, None);
        assert_eq!(app.pixels(), pixels);
        for _ in 0..2 {
            app.invoke("add_layer"); app.draw_until_idle();
            assert_eq!(checkpoint(&app, 0, true).error(), None);
            assert!(orphan.join(".retired").is_file());
        }
        let document = app.document().with_memory(Default::default());
        drop(app);
        let app = launch(platform, &path);
        assert_saved_document(&app.document(), &document);
        drop(app);
        std::fs::remove_dir_all(path).unwrap();
    }
}
