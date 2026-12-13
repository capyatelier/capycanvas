use layer_core::authored::{
    Artwork, Occurrence, OccurrenceContent, PaintSource, PortableId, Stack,
};
use layer_core::color::{DocumentColor, LayerColorMode};
use layer_core::raster::{TILE_SIZE, RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
use layer_core::{Document, LayerBlend};
use layer_ui::{Camera, CommandId, LayerAction, UiAction};
use layer_ui_driver::remote_input::RemoteInput;
use layer_ui_owner::GpuApp;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EXTENT: [u32; 2] = [800, 600];

fn filled_rect_raster(rect: [u32; 4], color: [u8; 4]) -> RasterRevision {
    let desc = DocumentColor::default().paint_descriptor();
    let mut data = RasterData::default();
    let tx0 = rect[0] / TILE_SIZE;
    let ty0 = rect[1] / TILE_SIZE;
    let tx1 = (rect[2].saturating_sub(1)) / TILE_SIZE;
    let ty1 = (rect[3].saturating_sub(1)) / TILE_SIZE;
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let mut pixels = vec![0u8; (TILE_SIZE * TILE_SIZE * 4) as usize];
            let ox = tx * TILE_SIZE;
            let oy = ty * TILE_SIZE;
            let x0 = rect[0].saturating_sub(ox).min(TILE_SIZE);
            let y0 = rect[1].saturating_sub(oy).min(TILE_SIZE);
            let x1 = rect[2].saturating_sub(ox).min(TILE_SIZE);
            let y1 = rect[3].saturating_sub(oy).min(TILE_SIZE);
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * TILE_SIZE + x) * 4) as usize;
                    pixels[i..i + 4].copy_from_slice(&color);
                }
            }
            let tile = RasterTile::backed(TileBlob::encode(desc, &pixels).unwrap());
            data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] }, tile);
        }
    }
    RasterRevision::backed(data)
}

fn multilayer_project() -> Document {
    let mut artwork = Artwork::new(EXTENT).unwrap();
    let mut add_paint = |name: &str, rect: [u32; 4], color: [u8; 4]| {
        let paint = artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    color_mode: LayerColorMode::FullColor,
                    domain: EXTENT,
                    raster: filled_rect_raster(rect, color),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        artwork
            .occurrences
            .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(paint), name))
            .unwrap()
    };

    let untouched = add_paint("Untouched", [40, 460, 140, 560], [110, 110, 120, 255]);
    let red = add_paint("Red", [100, 120, 260, 280], [230, 55, 55, 255]);
    let green = add_paint("Green", [300, 140, 460, 300], [45, 195, 85, 255]);
    let blue = add_paint("Blue", [500, 160, 660, 320], [50, 115, 235, 255]);

    let group_stack = artwork
        .stacks
        .insert(PortableId::random(), Stack { entries: vec![blue] })
        .unwrap();
    let mut group_occ = Occurrence::new(OccurrenceContent::Stack(group_stack), "Blue Group");
    group_occ.blend = LayerBlend::PassThrough;
    let group = artwork.occurrences.insert(PortableId::random(), group_occ).unwrap();

    let root = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root).unwrap().entries = vec![group, green, red, untouched];
    Document::from_artwork(artwork).unwrap()
}

fn wait_ready(app: &GpuApp) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Ok(q) = app.query_owner()
            && q.startup_complete
            && q.frames_rendered > 0
            && q.workspace_ready
            && !q.workspace_busy
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("app never became ready");
}

fn wait_settled(app: &GpuApp) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        app.sync_ui();
        if let Ok(q) = app.query_owner()
            && q.frames_idle
            && !q.pending_document_edits
            && !q.workspace_busy
            && !q.compiling_shaders
        {
            std::thread::sleep(Duration::from_millis(120));
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("canvas never settled");
}

fn wait_revision_change(app: &GpuApp, before: u64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Ok(q) = app.query_owner()
            && q.document_revision != before
            && !q.pending_document_edits
        {
            wait_settled(app);
            return q.document_revision;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("document revision stayed at {before}");
}

fn doc_to_desktop(app: &GpuApp, origin: [f32; 2], doc: [f32; 2]) -> [f32; 2] {
    let q = app.query_owner().unwrap();
    let cam: Camera = serde_json::from_value(q.camera_json).unwrap();
    let m = cam.document_to_surface();
    let scale = app.layout().scale.max(1.0) as f32;
    let sx = (m[0] * doc[0] + m[2] * doc[1] + m[4]) / scale;
    let sy = (m[1] * doc[0] + m[3] * doc[1] + m[5]) / scale;
    [origin[0] + sx, origin[1] + sy]
}

fn drag_events(from: [f32; 2], to: [f32; 2], steps: usize) -> Value {
    let mut events = vec![json!({"point": from}), json!({"wait_ms": 60}), json!({"down": true})];
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        events.push(json!({"point": [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]}));
    }
    events.push(json!({"wait_ms": 60}));
    events.push(json!({"down": false}));
    Value::Array(events)
}

fn chord(input: &mut RemoteInput, mods: &[u32], key: u32) {
    let mut events = Vec::new();
    for &m in mods {
        events.push(json!({"key": m, "down": true}));
    }
    events.push(json!({"key": key, "down": true}));
    events.push(json!({"key": key, "down": false}));
    for &m in mods.iter().rev() {
        events.push(json!({"key": m, "down": false}));
    }
    input.perform(Value::Array(events));
}

fn capture(input: &mut RemoteInput, theme: &str, name: &str) {
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        input.perform(json!([{"wait_ms": 250}, {"capture": format!("{theme}-{name}")}]));
    }
}

fn layer_id(app: &GpuApp, label: &str) -> u64 {
    app.query_owner()
        .unwrap()
        .layer_labels
        .into_iter()
        .find(|(_, name)| name == label)
        .unwrap_or_else(|| panic!("missing layer {label:?}"))
        .0
}

#[test]
#[ignore = "private Mutter; workspace-motion.sh gpu-wayland --native-test=native_multilayer_transform_and_merge_smoke"]
fn native_multilayer_transform_and_merge_smoke() {
    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let app = crate::launch_drawing("art.capycanvas.MultiLayerSmoke", [1280, 800]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    wait_ready(&app);
    app.open_project(multilayer_project()).unwrap();
    wait_settled(&app);

    let mut input = RemoteInput::new().settle_ms(80).timeout_secs(30);
    input.ready();
    std::thread::sleep(Duration::from_millis(250));

    app.clear_observed_pointer();
    input.perform(json!([{"point": [799.0, 499.0]}, {"point": [800.0, 500.0]}]));
    std::thread::sleep(Duration::from_millis(120));
    let local = app.observed_pointer().expect("pointer inside private window");
    let origin = [800.0 - local[0], 500.0 - local[1]];

    let red = layer_id(&app, "Red");
    let green = layer_id(&app, "Green");
    let group = layer_id(&app, "Blue Group");

    app.dispatch(UiAction::Layer { action: LayerAction::Select { id: red, mask: false } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: green } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: group } }).unwrap();
    wait_settled(&app);
    capture(&mut input, &theme, "01-selected");

    const CTRL: u32 = 0xffe3;
    const SHIFT: u32 = 0xffe1;
    const RETURN: u32 = 0xff0d;
    const DELETE: u32 = 0xffff;

    let rev_before = app.query_owner().unwrap().document_revision;
    chord(&mut input, &[CTRL], 0x0074);
    wait_settled(&app);

    let tr = doc_to_desktop(&app, origin, [660.0, 120.0]);
    let tr_scaled = doc_to_desktop(&app, origin, [700.0, 100.0]);
    input.perform(drag_events(tr, tr_scaled, 10));
    wait_settled(&app);

    let top_center = doc_to_desktop(&app, origin, [400.0, 100.0]);
    let rot_from = [top_center[0], top_center[1] - 25.0];
    let rot_to = [top_center[0] + 65.0, top_center[1] + 5.0];
    input.perform(drag_events(rot_from, rot_to, 10));
    wait_settled(&app);
    capture(&mut input, &theme, "02-transform-preview");

    chord(&mut input, &[], RETURN);
    let rev_applied = wait_revision_change(&app, rev_before);
    capture(&mut input, &theme, "03-transform-applied");

    chord(&mut input, &[CTRL], 0x007a);
    let rev_undone = wait_revision_change(&app, rev_applied);
    capture(&mut input, &theme, "04-undo");

    chord(&mut input, &[CTRL, SHIFT], 0x005a);
    let rev_redone = wait_revision_change(&app, rev_undone);
    capture(&mut input, &theme, "05-redo");

    chord(&mut input, &[CTRL], 0x0074);
    wait_settled(&app);
    app.dispatch(UiAction::Invoke { command: CommandId::TransformWarp }).unwrap();
    wait_settled(&app);
    let warp_from = doc_to_desktop(&app, origin, [309.0, 115.0]);
    let warp_to = doc_to_desktop(&app, origin, [405.0, 215.0]);
    input.perform(drag_events(warp_from, warp_to, 10));
    wait_settled(&app);
    capture(&mut input, &theme, "06-warp-preview");

    chord(&mut input, &[], RETURN);
    let rev_warped = wait_revision_change(&app, rev_redone);

    app.dispatch(UiAction::Layer { action: LayerAction::Select { id: red, mask: false } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: green } }).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    wait_settled(&app);

    let sel_from = doc_to_desktop(&app, origin, [140.0, 150.0]);
    let sel_to = doc_to_desktop(&app, origin, [430.0, 300.0]);
    input.perform(drag_events(sel_from, sel_to, 10));
    let rev_selected = wait_revision_change(&app, rev_warped);

    app.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    wait_settled(&app);
    let move_from = doc_to_desktop(&app, origin, [285.0, 225.0]);
    let move_to = doc_to_desktop(&app, origin, [345.0, 315.0]);
    input.perform(drag_events(move_from, move_to, 10));
    let rev_moved = wait_revision_change(&app, rev_selected);
    capture(&mut input, &theme, "07-selection-move");

    chord(&mut input, &[], DELETE);
    let rev_deleted = wait_revision_change(&app, rev_moved);
    capture(&mut input, &theme, "08-delete");

    chord(&mut input, &[CTRL], 0x0064);
    let rev_deselected = wait_revision_change(&app, rev_deleted);
    app.dispatch(UiAction::Layer { action: LayerAction::Select { id: red, mask: false } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: green } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: group } }).unwrap();
    wait_settled(&app);
    let before_merge_count = app.query_owner().unwrap().layer_labels.len();
    assert_eq!(before_merge_count, 5, "expected 5 layers before Merge Selected");

    chord(&mut input, &[CTRL], 0x0065);
    let _rev_merged = wait_revision_change(&app, rev_deselected);
    let after_merge_labels = app.query_owner().unwrap().layer_labels;
    assert_eq!(after_merge_labels.len(), 2, "expected merged layer + Untouched, got {after_merge_labels:?}");
    capture(&mut input, &theme, "09-merged");

    input.finish();
    app.close();
}

fn find_hit_center(app: &GpuApp, area: layer_ui::Bounds, needle: &str, step_x: f32, step_y: f32) -> Option<[f32; 2]> {
    let mut points = Vec::new();
    let mut y = area.y + step_y * 0.5;
    while y < area.y + area.height {
        let mut x = area.x + step_x * 0.5;
        while x < area.x + area.width {
            points.push([x, y]);
            x += step_x;
        }
        y += step_y;
    }
    let hits = app.query_hits(points.clone());
    hits.into_iter().zip(points).find_map(|(desc, pt)| {
        let text = desc?;
        if !text.contains(needle) {
            return None;
        }
        let open = text.rfind('[')?;
        let close = text.rfind(']')?;
        let vals: Vec<f32> = text[open + 1..close]
            .split(',')
            .filter_map(|s| s.trim().parse::<f32>().ok())
            .collect();
        if vals.len() == 4 {
            Some([vals[0] + vals[2] * 0.5, vals[1] + vals[3] * 0.5])
        } else {
            Some(pt)
        }
    })
}

fn click_desktop(input: &mut RemoteInput, origin: [f32; 2], local: [f32; 2]) {
    let pt = [origin[0] + local[0], origin[1] + local[1]];
    input.perform(json!([
        {"point": pt},
        {"wait_ms": 50},
        {"down": true},
        {"wait_ms": 40},
        {"down": false}
    ]));
}

fn wait_snapshot<T>(app: &GpuApp, label: &str, mut pred: impl FnMut(&layer_ui::UiSnapshot) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        app.sync_ui();
        if let Some(snap) = app.shared.model.snapshot.load().as_ref().as_ref()
            && let Some(val) = pred(snap)
        {
            return val;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {label}");
}

#[test]
#[ignore = "private Mutter; workspace-motion.sh gpu-wayland --native-test=native_brush_library_and_stroke"]
fn native_brush_library_and_stroke() {
    use layer_ui::{ApplicationMenu, LibraryPage};
    use layer_ui_app::TargetQuery;

    let app = crate::launch_drawing("art.capycanvas.BrushLibrarySmoke", [1400, 900]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    app.maximize();
    wait_ready(&app);
    wait_settled(&app);

    let mut input = RemoteInput::new().settle_ms(80).timeout_secs(30);
    input.ready();
    std::thread::sleep(Duration::from_millis(250));

    app.clear_observed_pointer();
    input.perform(json!([{"point": [799.0, 499.0]}, {"point": [800.0, 500.0]}]));
    std::thread::sleep(Duration::from_millis(120));
    let local = app.observed_pointer().expect("pointer inside private window");
    let origin = [800.0 - local[0], 500.0 - local[1]];

    app.clear_popup_frames();
    let win_menu = app.target_rect(TargetQuery::Menu(ApplicationMenu::Window)).expect("Window menu");
    click_desktop(&mut input, origin, [win_menu[0] + win_menu[2] * 0.5, win_menu[1] + win_menu[3] * 0.5]);

    let deadline = Instant::now() + Duration::from_secs(10);
    let menu_row = loop {
        app.sync_ui();
        if app.menu_popup_mapped()
            && app.popup_frames().iter().any(|f| f.is_menu)
            && let Some(r) = app.target_rect(TargetQuery::PopupRow("Brush Library…"))
        {
            break r;
        }
        assert!(Instant::now() < deadline, "Window menu did not map Brush Library…");
        std::thread::sleep(Duration::from_millis(20));
    };
    wait_settled(&app);
    click_desktop(&mut input, origin, [menu_row[0] + menu_row[2] * 0.5, menu_row[1] + menu_row[3] * 0.5]);

    let (panel_bounds, first_brush) = wait_snapshot(&app, "Library page open", |s| {
        let v = s.brush_settings.as_deref()?;
        let lib = v.library.as_deref()?;
        (v.page == LibraryPage::Library && !lib.brushes.is_empty()).then(|| (v.bounds, lib.brushes[0].id))
    });
    wait_settled(&app);

    let chev_needle = format!("BrushChevron({first_brush})");
    let chev_pt = find_hit_center(&app, panel_bounds, &chev_needle, 12.0, 12.0)
        .expect("BrushChevron hit in Library window");
    click_desktop(&mut input, origin, chev_pt);

    let brush_bounds = wait_snapshot(&app, "Brush page drilled in", |s| {
        let v = s.brush_settings.as_deref()?;
        (v.page == LibraryPage::Brush && v.can_back && v.preset == first_brush).then_some(v.bounds)
    });
    wait_settled(&app);

    let header_strip = layer_ui::Bounds { height: 72.0, ..brush_bounds };
    let back_pt = find_hit_center(&app, header_strip, "Library(Back)", 8.0, 8.0)
        .expect("Back button hit in Brush Settings header");
    click_desktop(&mut input, origin, back_pt);

    wait_snapshot(&app, "Back to Library page", |s| {
        let v = s.brush_settings.as_deref()?;
        (v.page == LibraryPage::Library && v.library.is_some()).then_some(())
    });
    wait_settled(&app);

    const ESCAPE: u32 = 0xff1b;
    chord(&mut input, &[], ESCAPE);
    wait_snapshot(&app, "Library closed via Escape", |s| s.brush_settings.is_none().then_some(()));
    wait_settled(&app);

    let before_rev = app.query_owner().unwrap().document_revision;
    let before_img = app.readback_canvas().expect("canvas readback before stroke");
    let area = app.query_owner().unwrap().work_area_logical;
    let start = [origin[0] + (area[0] + area[2] * 0.35) as f32, origin[1] + (area[1] + area[3] * 0.5) as f32];
    let end = [origin[0] + (area[0] + area[2] * 0.65) as f32, origin[1] + (area[1] + area[3] * 0.5) as f32];
    input.perform(drag_events(start, end, 12));
    let _after_rev = wait_revision_change(&app, before_rev);
    let after_img = app.readback_canvas().expect("canvas readback after stroke");
    assert_ne!(before_img.bytes, after_img.bytes, "real Wayland stroke must change canvas pixels");

    input.finish();
    app.close();
}
