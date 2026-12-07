use super::*;

const ROWS: &str = include_str!("action_inventory.rows");
const FAILING_ROWS: usize = 15;
const UNREACHED_ROWS: usize = 322;

struct InventoryRow<'a> { id: &'a str, area: &'a str, element: &'a str, gesture: &'a str, sites: &'a str, scene: &'a str, locator: &'a str, expect: &'a str }

fn inventory_rows() -> Vec<InventoryRow<'static>> {
    ROWS.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).map(|line| {
        let f: Vec<&str> = line.split('|').map(str::trim).collect();
        assert_eq!(f.len(), 9, "row needs 9 fields: {line}");
        InventoryRow { id: f[0], area: f[1], element: f[2], gesture: f[3], sites: f[5], scene: f[6], locator: f[7], expect: f[8] }
    }).collect()
}

fn inventory_scene(key: &str) -> Option<(Arc<UiSnapshot>, [f32; 2])> {
    use layer_ui::SettingsPage as Page;
    let viewport = [1440.0, 900.0];
    let open = |setup: &[UiAction]| {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        for action in setup { session.dispatch(action.clone()).unwrap(); }
        (apply_host_measurements(&mut session, viewport, 1., 1), viewport)
    };
    let invoke = |command| UiAction::Invoke { command };
    let settings = |page| UiAction::OpenSettings { page };
    Some(match key {
        "workspace" => {
            let (base, viewport) = open(&[]);
            (snap_with_n_layers(&base, 8), viewport)
        }
        "appearance" => open(&[settings(Page::Appearance)]),
        "color" => open(&[settings(Page::Color)]),
        "touch" => open(&[settings(Page::Touch)]),
        "input" => open(&[settings(Page::Input)]),
        "shortcuts" => open(&[settings(Page::Shortcuts)]),
        "about" => open(&[settings(Page::About)]),
        "imagesize" => open(&[invoke(CommandId::ImageSize)]),
        "canvassize" => open(&[invoke(CommandId::CanvasSize)]),
        "search" => open(&[invoke(CommandId::SearchCommands)]),
        "managetoolbars" => open(&[invoke(CommandId::ManageToolbars)]),
        "newdrawing" => open(&[invoke(CommandId::NewDocument), UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } }]),
        "brush" | "calibration" => {
            let (_, snap, viewport) = form_scene(if key == "brush" { FormScene::BrushSettings } else { FormScene::Calibration });
            (snap, viewport)
        }
        "paper" => {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let layer = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
            session.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
            session.set_paper_library(Vec::new()).unwrap();
            session.dispatch(UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { layer } }).unwrap();
            (apply_host_measurements(&mut session, viewport, 1., 1), viewport)
        }
        "document" => {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let layer = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
            session.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
            (apply_host_measurements(&mut session, viewport, 1., 1), viewport)
        }
        "export" => {
            use layer_ui::{ExportDialogCapabilities, ExportDialogContext, ExportFormat, ExportPresets};
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            session.dispatch(invoke(CommandId::ExportDocument)).unwrap();
            let id = session.state().requests.last().unwrap().id;
            let source = session.capture_project_export(id).unwrap();
            let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png, ExportFormat::Jpeg], profile_import: false };
            session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
            (apply_host_measurements(&mut session, viewport, 1., 1), viewport)
        }
        _ => return None,
    })
}

fn locate(host: &WorkspaceHost, locator: &str) -> Option<[f32; 2]> {
    let (kind, rest) = locator.split_once(':')?;
    let (rest, offset) = rest.split_once('+').map_or((rest, [0.0, 0.0]), |(r, o)| {
        let (x, y) = o.split_once(',').unwrap();
        (r, [x.parse().unwrap(), y.parse().unwrap()])
    });
    let (pattern, nth) = rest.split_once('@').map_or((rest, 0), |(p, n)| (p, n.parse::<usize>().unwrap()));
    let tree = host.build_accessibility_tree();
    let matches = |value: Option<&str>| value.is_some_and(|v| match pattern.strip_suffix('*') { Some(prefix) => v.starts_with(prefix), None => v == pattern });
    tree.nodes.iter().filter(|(_, node)| match kind {
        "id" => matches(node.author_id()),
        _ => matches(node.label()),
    }).nth(nth).and_then(|(_, node)| node.bounds()).map(|b| [((b.x0 + b.x1) * 0.5) as f32 + offset[0], ((b.y0 + b.y1) * 0.5) as f32 + offset[1]])
}

fn inventory_gesture(text: &str) -> (ClaimDevice, ClaimGesture) {
    let (name, argument) = text.split_once(':').unwrap_or((text, ""));
    let vector = || {
        let (x, y) = argument.split_once(',').unwrap();
        [x.parse().unwrap(), y.parse().unwrap()]
    };
    match name {
        "tap" => (ClaimDevice::Mouse, ClaimGesture::Tap),
        "dtap" => (ClaimDevice::Mouse, ClaimGesture::DoubleTap),
        "hold" => (ClaimDevice::Finger, ClaimGesture::Hold),
        "secondary" => (ClaimDevice::Mouse, ClaimGesture::Secondary),
        "drag" => (ClaimDevice::Mouse, ClaimGesture::Drag(vector())),
        other => panic!("gesture {other}"),
    }
}

fn run_through_popup(rig: &ClaimRig, scene: ClaimScene, steps: &[&str], locator: &str) -> Option<ClaimSeen> {
    let viewport = rig.scene(scene).1;
    let mut host = rig.host(scene);
    host.set_accessibility_active(true);
    let mut now = 700_000_000;
    let settle = |host: &mut WorkspaceHost, now: &mut u64| for _ in 0..6 { *now += 50_000_000; let _ = host.build_scene(viewport, 1.0, Some(true), *now); };
    settle(&mut host, &mut now);
    for step in steps {
        let (gesture, target) = step.split_once('@').unwrap();
        let at = locate(&host, target)?;
        now += 300_000_000;
        match gesture {
            "tap" => { host.pointer_click(at, viewport, now); }
            "secondary" => { host.secondary_click(at, now); }
            other => panic!("prelude gesture {other}"),
        }
        settle(&mut host, &mut now);
    }
    let at = locate(&host, locator)?;
    let out = match host.menu_placement() {
        Some((_, menu)) => host.popup_pointer_click([at[0] - menu.x, at[1] - menu.y]),
        None => host.pointer_click(at, viewport, now + 300_000_000),
    };
    Some(ClaimSeen { actions: out.ui_actions().map(|a| format!("{a:?}").chars().take(90).collect()).collect(), ..ClaimSeen::default() })
}

fn effect_met(expect: &str, seen: &ClaimSeen) -> bool {
    match expect.split_once(':') {
        Some(("A", needle)) => seen.acted(needle),
        _ if expect == "M" => seen.menu_or_request(),
        _ => seen.actions.iter().any(|a| !a.starts_with("DragWorkspace")) || seen.menu_or_request(),
    }
}

fn key_for(name: &str) -> KeyPress {
    let keysym = match name {
        "Escape" => ctk::text_edit::KEYSYM_ESCAPE,
        "Return" => ctk::text_edit::KEYSYM_RETURN,
        "Menu" => ctk::text_edit::KEYSYM_MENU,
        other => panic!("key {other}"),
    };
    KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() }
}

#[test]
fn every_gtk_interaction_handler_has_the_same_effect_in_the_ctk_app() {
    ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
    let rows = inventory_rows();
    let base = |scene: &'static str| scene.split('>').next().unwrap();
    let mut keys: Vec<&str> = rows.iter().map(|r| base(r.scene)).filter(|s| *s != "-").collect();
    keys.sort();
    keys.dedup();
    let scenes: Vec<(ClaimScene, Arc<UiSnapshot>, [f32; 2])> = keys.iter().enumerate()
        .filter_map(|(i, key)| inventory_scene(key).map(|(snap, viewport)| (ClaimScene::Inventory(i), snap, viewport))).collect();
    let rig = ClaimRig { scenes, scale: 1.0, policy: ctk::GesturePolicy::logical(1.) };
    let mut failing = Vec::new();
    let mut unreached = Vec::new();
    for row in &rows {
        let Some(index) = keys.iter().position(|k| *k == base(row.scene)) else { unreached.push(format!("{} [{}] {}: {}", row.id, row.area, row.element, row.sites)); continue };
        let scene = ClaimScene::Inventory(index);
        let (snap, viewport) = rig.scene(scene);
        let report = |why: &str| format!("{} [{}] {} ({}): {} at {}", row.id, row.area, row.element, row.gesture, why, row.sites);
        if let Some(name) = row.gesture.strip_prefix("key:") {
            let mut host = rig.host(scene);
            let out = host.key_event(&key_for(name), 2_000_000_000);
            let seen = ClaimSeen { actions: out.ui_actions().map(|a| format!("{a:?}").chars().take(90).collect()).collect(), ..ClaimSeen::default() };
            if !effect_met(row.expect, &seen) { failing.push(report(&format!("no effect, saw {:?}", seen.actions))); }
            continue;
        }
        if row.scene.contains('>') {
            let steps: Vec<&str> = row.scene.split('>').skip(1).collect();
            match run_through_popup(&rig, scene, &steps, row.locator) {
                None => failing.push(report(&format!("not mounted ({})", row.locator))),
                Some(seen) => if !effect_met(row.expect, &seen) { failing.push(report(&format!("no effect ({}), saw {:?}", row.expect, seen.actions))); },
            }
            continue;
        }
        let mut probe = WorkspaceHost::new();
        probe.set_accessibility_active(true);
        probe.set_gesture_policy(rig.policy);
        probe.update_snapshot(snap, 0);
        let _ = probe.build_scene(viewport, 1.0, Some(true), 1);
        let _ = probe.build_scene(viewport, 1.0, Some(true), 600_000_000);
        let Some(at) = locate(&probe, row.locator) else { failing.push(report(&format!("not mounted ({})", row.locator))); continue };
        let (device, gesture) = inventory_gesture(row.gesture);
        let seen = rig.run(scene, device, gesture, at);
        if !effect_met(row.expect, &seen) { failing.push(report(&format!("no effect ({}), saw {:?} menu {}", row.expect, seen.actions, seen.menu))); }
    }
    println!("rows {} failing {} unreached {}", rows.len(), failing.len(), unreached.len());
    for line in &failing { println!("FAIL {line}"); }
    for line in &unreached { println!("UNREACHED {line}"); }
    assert_eq!((failing.len(), unreached.len()), (FAILING_ROWS, UNREACHED_ROWS), "pinned counts may only shrink; lower them when rows land");
}
