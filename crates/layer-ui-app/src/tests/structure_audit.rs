use super::*;
use std::collections::BTreeSet;
use std::fmt::Display;
use ClaimDevice::{Finger, Mouse, Pen};
use ClaimGesture::{Hold, Secondary, Tap};
use ClaimScene::Workspace;
use crate::header::HeaderPart as H;
use crate::workspace::WorkspacePart as W;
use ctk_scene::Rect;
use layer_ui::{ApplicationMenu, ContextMenu, ContextMenuItem, ContextTarget};

const MENU_PINS: [usize; 2] = [0, 6];
const DIALOG_PINS: [usize; 2] = [0, 12];
const PREFERENCE_PINS: [usize; 2] = [0, 0];
const PANEL_PINS: [usize; 2] = [0, 0];

const POLICY_GAP: f32 = 8.0;
const POLICY_ROW_EDGE: f32 = 0.25;
const POLICY_SCROLL_STEP: (f32, f32) = (0.0, 200.0);
const POLICY_DIALOG_VIEWPORT: (f32, f32) = (1440.0, 900.0);
const POLICY_PAGE_VIEWPORT: (f32, f32) = (1440.0, 4000.0);
const POLICY_PANEL_VIEWPORT: (f32, f32) = (1440.0, 1600.0);
const POLICY_SHORT_VIEWPORT: (f32, f32) = (1440.0, 480.0);
const POLICY_PROBE_HALF: f32 = 2.0;
const POLICY_PROBE_SIZE: f32 = 4.0;

const GTK_SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/layer-linux/src");

struct GtkSite { file: String, func: String, line: usize }

impl GtkSite {
    fn key(&self) -> String { format!("{}::{}", self.file, self.func) }
}

fn gtk_source_files(dir: &std::path::Path, prefix: &str, out: &mut Vec<(String, Vec<String>)>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" { gtk_source_files(&path, &format!("{prefix}{name}/"), out); }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            out.push((format!("{prefix}{name}"), std::fs::read_to_string(&path).unwrap().lines().map(str::to_owned).collect()));
        }
    }
}

fn declared_fn(line: &str) -> Option<String> {
    let mut words = line.split_whitespace().skip_while(|word| word.starts_with("pub") || matches!(*word, "async" | "const" | "unsafe" | "extern"));
    (words.next()? == "fn").then(|| words.next().unwrap_or("").chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect())
}

fn gtk_sites(needles: &[&str]) -> Vec<GtkSite> {
    let mut files = Vec::new();
    gtk_source_files(std::path::Path::new(GTK_SRC), "", &mut files);
    let mut found = Vec::new();
    for (file, lines) in files {
        let mut func = String::new();
        let mut skipping = false;
        for (index, line) in lines.iter().enumerate() {
            if skipping {
                skipping = line != "}";
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with("#[cfg(test)]") && lines.get(index + 1).is_some_and(|next| next.starts_with("mod ") && next.ends_with('{')) { skipping = true; continue; }
            if let Some(name) = declared_fn(trimmed) { func = name; }
            if !trimmed.starts_with("//") && needles.iter().any(|needle| line.contains(needle)) {
                found.push(GtkSite { file: file.clone(), func: func.clone(), line: index + 1 });
            }
        }
    }
    found
}

fn gtk_first_line(sites: &[GtkSite], key: &str) -> String {
    sites.iter().find(|site| site.key() == key).map_or_else(|| key.to_owned(), |site| format!("{}:{}", site.file, site.line))
}

struct Audit { area: &'static str, rows: usize, sites: usize, excluded: usize, failures: usize, unprobed: usize }

impl Audit {
    fn new(area: &'static str) -> Self { Self { area, rows: 0, sites: 0, excluded: 0, failures: 0, unprobed: 0 } }
    fn fail(&mut self, row: &str, gtk: &str, why: impl Display) {
        self.failures += 1;
        println!("AUDIT {} FAIL | {row} | {gtk} | {why}", self.area);
    }
    fn unprobed(&mut self, row: &str, gtk: &str, why: impl Display) {
        self.unprobed += 1;
        println!("AUDIT {} UNPROBED | {row} | {gtk} | {why}", self.area);
    }
    fn cover(&mut self, sites: &[GtkSite], covered: &BTreeSet<&str>, excluded: &[(&str, &str)]) {
        if sites.is_empty() { return; }
        let found: BTreeSet<String> = sites.iter().map(GtkSite::key).collect();
        self.sites = sites.len();
        self.excluded = excluded.len();
        for site in sites { println!("AUDIT {} SITE | {}:{} | {}", self.area, site.file, site.line, site.func); }
        for key in &found {
            if !covered.contains(key.as_str()) && !excluded.iter().any(|(site, _)| site == key) {
                self.fail("uncovered GTK site", &gtk_first_line(sites, key), "no row and no justified exclusion");
            }
        }
        for key in covered.iter().copied().chain(excluded.iter().map(|(site, _)| *site)) {
            if !found.contains(key) { self.fail("stale row", key, "GTK no longer has this site"); }
        }
    }
    fn finish(&self, [pinned_failures, pinned_unprobed]: [usize; 2]) {
        println!("AUDIT {} COVERAGE sites={} site_keys_excluded={} rows={} failures={} unprobed={}",
            self.area, self.sites, self.excluded, self.rows, self.failures, self.unprobed);
        assert!(self.failures <= pinned_failures && self.unprobed <= pinned_unprobed,
            "{}: {} failures (pinned {pinned_failures}), {} unprobed (pinned {pinned_unprobed}); the pins only shrink", self.area, self.failures, self.unprobed);
    }
}

fn centre(rect: Rect) -> [f32; 2] { [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5] }

fn rows_of(sections: &[Vec<ContextMenuItem>]) -> Vec<String> {
    sections.iter().flatten().map(|item| format!("{}|{}|{:?}|{:?}", item.label, item.enabled, item.selected, item.action)).collect()
}

fn specs_of(items: &[ctk::PopupItemSpec<UiAction>]) -> Vec<String> {
    items.iter().map(|item| {
        let selected = item.selected.map(ctk::ChoiceIndicator::active);
        format!("{}|{}|{:?}|{:?}", item.label, item.enabled || item.heading, selected, item.action)
    }).collect()
}

type DialogOpener = Box<dyn Fn(&mut UiSession<DummyRenderer>)>;

struct MenuCase { row: String, gtk: String, scene: ClaimScene, rect: Rect, device: ClaimDevice, gesture: ClaimGesture, key: String, model: Option<ContextMenu> }

fn run_menu_case(audit: &mut Audit, rig: &ClaimRig, case: &MenuCase) {
    audit.rows += 1;
    let host = rig.host(case.scene);
    let probes = claim_probe_points(&host, case.rect);
    let mut best: Option<ClaimSeen> = None;
    for (_, at) in &probes {
        let seen = rig.run(case.scene, case.device, case.gesture, *at);
        let opened = (seen.menu && seen.menu_key.contains(&case.key)) || (case.key == "LayerContext" && seen.layer_menu());
        if opened { best = Some(seen); break; }
        best.get_or_insert(seen);
    }
    let seen = best.unwrap();
    let label = format!("{} by {:?} {:?}", case.row, case.device, case.gesture);
    println!("AUDIT {} CASE | {label} | {} | {}", audit.area, case.gtk, case.key);
    if !(seen.menu && seen.menu_key.contains(&case.key)) && !(case.key == "LayerContext" && seen.layer_menu()) {
        let got = if seen.menu { seen.menu_key.clone() } else { format!("no menu; actions {:?}", seen.actions.iter().take(2).collect::<Vec<_>>()) };
        audit.fail(&label, &case.gtk, format!("ctk opens {got}, GTK opens {} ({} shared items)", case.key, case.model.as_ref().map_or(0, |model| model.sections.iter().map(Vec::len).sum())));
        return;
    }
    if let Some(model) = &case.model && (seen.menu && seen.menu_key.contains("Context") || seen.menu && !case.key.is_empty()) {
        let platform = Platform::Gtk;
        let localization = Localizer::shared(UiLanguage::English);
        let expected = crate::popup::menu_sections(model, platform, &localization);
        let flat: Vec<_> = expected.iter().flatten().cloned().collect();
        if specs_of(&seen.menu_items) != specs_of(&flat) {
            audit.fail(&label, &case.gtk, format!("rows differ: GTK {:?} ctk {:?}", rows_of(&model.sections), specs_of(&seen.menu_items)));
        }
    }
}

fn header_items(host: &WorkspaceHost) -> Vec<(u32, layer_ui::HeaderItem, Rect)> {
    let layout = host.latest_layout();
    layout.hits.iter().filter_map(|(rect, hit)| match layout.parts.header(*hit)? {
        H::Item { id, item } => Some((id, item, *rect)),
        _ => None,
    }).collect()
}

fn workspace_parts(host: &WorkspaceHost) -> Vec<(W, Rect)> {
    let layout = host.latest_layout();
    layout.hits.iter().filter_map(|(rect, hit)| layout.parts.workspace(*hit).map(|part| (part, *rect))).collect()
}

fn context_case(row: &str, gtk: &str, (scene, snap): (ClaimScene, &UiSnapshot), rect: Rect, device: ClaimDevice, gesture: ClaimGesture, target: ContextTarget) -> MenuCase {
    MenuCase { row: row.to_owned(), gtk: gtk.to_owned(), scene, rect, device, gesture, key: format!("{target:?}"), model: snap.context_menu(target) }
}

fn audit_scene(name: &'static str, platform: Platform, viewport: [f32; 2], setup: impl FnOnce(&mut UiSession<DummyRenderer>), publish: impl FnOnce(&mut UiSnapshot)) -> (ClaimScene, Arc<UiSnapshot>, [f32; 2]) {
    let mut session = test_session_with_preset(platform, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Illustrator);
    setup(&mut session);
    let mut snap = (*apply_host_measurements(&mut session, viewport, 1., 9)).clone();
    publish(&mut snap);
    (ClaimScene::Audit(name), Arc::new(snap), viewport)
}

fn owner_publications(snap: &mut UiSnapshot) {
    let layout = Arc::make_mut(&mut snap.layout);
    layout.workspace_ready = true;
    layout.workspace_switcher = (0..2).map(|i| layer_ui::WorkspaceChoice { id: format!("ws-{i}"), name: format!("Space {i}") }).collect();
    layout.workspace_id = Some("ws-0".into());
    let menu = |title: &str, item: &str| Some(Arc::new(ContextMenu { title: title.into(), sections: vec![vec![ContextMenuItem::command(item, UiAction::Invoke { command: CommandId::Settings })]] }));
    snap.workspace_switcher_menu = menu("Workspaces", "Space 2");
    snap.workspace_switcher_options = menu("Workspace options", "Space 3");
    let tabs: Vec<_> = (1..=3).map(|id| layer_ui::DocumentTab {
        id: id.to_string(), title: format!("Drawing {id}"), active: id == 1, modified: false, location: String::new(), width: 1024, height: 768,
    }).collect();
    Arc::make_mut(&mut snap.document).tabs = tabs;
    snap.drawing_selector_menu = menu("Drawings", "Drawing 2");
}

fn header_entries(session: &UiSession<DummyRenderer>) -> Vec<(u32, layer_ui::HeaderItem)> {
    session.state().workspace.layout.header.entries().map(|entry| (entry.id, entry.item)).collect()
}

fn full_header(session: &mut UiSession<DummyRenderer>) {
    for item in layer_ui::HeaderItem::COMPONENTS {
        if item.available_on(Platform::Gtk) && !header_entries(session).iter().any(|(_, present)| *present == item) {
            session.dispatch(layer_ui::HeaderAction::Add { zone: layer_ui::HeaderZone::Center, before: None, item }.action()).unwrap();
        }
    }
}

fn crowded_header(session: &mut UiSession<DummyRenderer>) {
    full_header(session);
    for _ in 0..4 {
        session.dispatch(layer_ui::HeaderAction::Add { zone: layer_ui::HeaderZone::Right, before: None, item: layer_ui::HeaderItem::Space }.action()).unwrap();
    }
}

fn bare_header(session: &mut UiSession<DummyRenderer>) {
    use layer_ui::HeaderItem as I;
    for (id, item) in header_entries(session) {
        if matches!(item, I::Menu | I::Capy | I::Workspaces | I::MenuLabels) {
            session.dispatch(layer_ui::HeaderAction::Remove { id }.action()).unwrap();
        }
    }
}

fn panel_parts(host: &WorkspaceHost) -> Vec<(Panel, crate::panels::PanelPart, Rect)> {
    let layout = host.latest_layout();
    layout.hits.iter().filter_map(|(rect, hit)| layout.parts.panel(*hit).map(|(panel, part)| (panel, part.clone(), *rect))).collect()
}

fn tapped_host(rig: &ClaimRig, scene: ClaimScene, at: [f32; 2]) -> WorkspaceHost {
    let mut host = rig.host(scene);
    let viewport = rig.scene(scene).1;
    host.pointer_click(at, viewport, 2_000_000_000);
    host.build_scene(viewport, 1.0, Some(true), 2_100_000_000);
    host
}

enum MenuStatus { Executed(&'static str), Unprobed(&'static str), Excluded(&'static str) }

fn print_model(key: &str, menu: &ContextMenu) {
    fn walk(key: &str, depth: usize, sections: &[Vec<ContextMenuItem>]) {
        for (index, section) in sections.iter().enumerate() {
            for item in section {
                println!("AUDIT menus ITEM | {key} | {}s{index} | {} | enabled {} | checked {:?} | heading {} | action {:?} | keys {}",
                    "  ".repeat(depth), item.label, item.enabled, item.selected, item.is_heading(),
                    item.action.as_ref().map(|action| format!("{action:?}").chars().take(70).collect::<String>()), item.bindings.len());
                walk(key, depth + 1, &item.sections);
            }
        }
    }
    println!("AUDIT menus MODEL | {key} | {}", menu.title);
    walk(key, 0, &menu.sections);
}

struct MenuRow { sites: &'static [&'static str], entry: &'static str, producer: &'static str, status: MenuStatus }

const MENU_ROWS: &[MenuRow] = &[
    MenuRow { sites: &["workspace.rs::chrome_menu"], entry: "header menu bar buttons File, Edit, Image, Layer, Select, Filter, View, Window: click", producer: "application_menu(m)", status: MenuStatus::Executed("menu bar cases") },
    MenuRow { sites: &["workspace_header.rs::bind", "workspace_header.rs::activate_overflow", "workspace_header.rs::new"], entry: "header recovery button when no Menu, Capy, Workspaces or MenuLabels entry exists; header overflow buttons", producer: "application_menu(Primary), header_overflow_menu", status: MenuStatus::Executed("recovery and overflow cases; the recovery button and the editing background menu fail") },
    MenuRow { sites: &["workspace_header.rs::overflow_popup"], entry: "header overflow popover rows", producer: "header_overflow_menu(geometry, zone)", status: MenuStatus::Executed("narrow header cases") },
    MenuRow { sites: &["workspace_header.rs::build_item", "workspace_switcher.rs::build", "workspace_switcher.rs::switcher_popup", "workspace_switcher.rs::options_popup", "workspace_manager.rs::new"],
        entry: "Workspaces header item click, options button, secondary click and hold on it", producer: "workspace_switcher_menu, workspace_switcher_options", status: MenuStatus::Executed("full and narrow header cases; secondary click and hold on the switcher fail") },
    MenuRow { sites: &["documents.rs::new_localized", "documents.rs::popup"], entry: "drawing selector button in a compact document strip", producer: "drawing_selector_menu", status: MenuStatus::Executed("narrow header cases") },
    MenuRow { sites: &["layers.rs::with_previews"], entry: "layer row secondary click and hold, blend button, add filter button, opacity popover", producer: "layer_menu, layer_blend_menu, layer_tools.add_filter", status: MenuStatus::Executed("layer cases") },
    MenuRow { sites: &["layers.rs::bind", "effects.rs::bind", "effects.rs::with_filter_types"], entry: "Add filter buttons in Layers and Properties", producer: "layer_tools.add_filter, layer_properties.add_filter", status: MenuStatus::Executed("panel menu cases") },
    MenuRow { sites: &["effects.rs::refresh"], entry: "property picker menu buttons", producer: "PropertyHeaderPart menus", status: MenuStatus::Unprobed("needs a layer with filter properties") },
    MenuRow { sites: &["tool_panels.rs::for_panel"], entry: "brush list row context menu", producer: "brush_menu(id)", status: MenuStatus::Executed("brush row cases; all three gestures fail") },
    MenuRow { sites: &["tool_panels.rs::new"], entry: "Selection panel Select button", producer: "selection_menu(Selection)", status: MenuStatus::Executed("selection tool case") },
    MenuRow { sites: &["workspace_customization.rs::new"], entry: "context popover host and tool picker popup", producer: "context_menu(target)", status: MenuStatus::Executed("context cases") },
    MenuRow { sites: &["canvas_bar.rs::new", "canvas_bar.rs::menu_button"], entry: "canvas bar more button and choice menus", producer: "canvas_bar_menu, canvas_bar_choice_menu", status: MenuStatus::Executed("crop tool canvas bar cases") },
    MenuRow { sites: &["zoom_readout.rs::new"], entry: "canvas zoom readout click", producer: "zoom_menu()", status: MenuStatus::Executed("zoom case") },
    MenuRow { sites: &["color_library.rs::new"], entry: "palette add button, palette and swatch context menus", producer: "color_library.menu(PaletteMenuTarget)", status: MenuStatus::Executed("palette cases") },
    MenuRow { sites: &["preferences.rs::new"], entry: "preference row reset menu: secondary click and hold", producer: "PreferencesView::row_menu", status: MenuStatus::Executed("preference cases") },
    MenuRow { sites: &["brush_settings.rs::new", "brush_settings.rs::build_pen"], entry: "brush settings more menu, row reset menus, pen add-setting menu", producer: "BrushMenuAction, brush row menus", status: MenuStatus::Unprobed("the more menu is executed in the dialogs table; row reset and pen add-setting menus need the settings rows") },
    MenuRow { sites: &["color_editor.rs::build"], entry: "colour editor format menus", producer: "ColorEditorDialogView formats", status: MenuStatus::Executed("dialogs table, format menu") },
    MenuRow { sites: &["new_drawing.rs::build", "paper_picker.rs::build"], entry: "New drawing resolution, preset, colour and paper menus", producer: "NewDrawingDialogView, PaperPickerDialogView", status: MenuStatus::Unprobed("the resolution menu is executed in the dialogs table; preset, colour and paper menus live in drawers that need pointer navigation") },
    MenuRow { sites: &["gradient_editor.rs::new", "number_control.rs::open_popover", "screen_view.rs::new", "toolbar_components.rs::show_preview"], entry: "gradient editor, numeric entry, screen view and brush preview popovers", producer: "widget-local content", status: MenuStatus::Unprobed("popover content, not a shared menu model") },
    MenuRow { sites: &["shortcut_page.rs::build"], entry: "keymap more menu", producer: "ShortcutPageView menus", status: MenuStatus::Executed("dialogs table, keymap menu") },
    MenuRow { sites: &["workspace_manager_dialog.rs::actions_popover", "workspace_manager_dialog.rs::actions_menu", "workspace_manager_row.rs::workspace_row"], entry: "workspace manager action menus and row reorder handle", producer: "WorkspaceView actions", status: MenuStatus::Unprobed("needs the workspace manager dialog") },
    MenuRow { sites: &["files/profile/library/manager.rs::render", "files/profile/picker.rs::build"], entry: "profile manager and picker menus", producer: "ProfileManagerView", status: MenuStatus::Unprobed("needs the profile manager dialog") },
    MenuRow { sites: &["tooltips.rs::show"], entry: "tooltip popover", producer: "none", status: MenuStatus::Excluded("not an interactive menu; tooltips are in the hover inventory") },
];

fn menu_cases(rig: &ClaimRig, audit: &mut Audit) -> Vec<MenuCase> {
    let (snap, _) = rig.scene(Workspace);
    let host = rig.host(Workspace);
    let mut cases: Vec<MenuCase> = Vec::new();
    for menu in ApplicationMenu::ALL {
        match host.target_rect(TargetQuery::Menu(menu)) {
            Some(rect) => cases.push(MenuCase { row: format!("menu bar {menu:?}"), gtk: "workspace.rs:1975".into(), scene: Workspace, rect, device: Mouse, gesture: Tap,
                key: format!("Application({menu:?})"), model: snap.application_menu(menu).cloned() }),
            None => { audit.rows += 1; audit.fail(&format!("menu bar {menu:?} opens on click"), "workspace.rs:1975", "ctk mounts no menu bar button for it"); }
        }
    }
    for (id, item, rect) in header_items(&host) {
        for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
            cases.push(context_case(&format!("header item {item:?} context menu"), "workspace_header.rs:855", (Workspace, &snap), rect, device, gesture, ContextTarget::Header { id: Some(id) }));
        }
    }
    let editing = ClaimScene::Audit("editing-header");
    let editing_host = rig.host(editing);
    let empty = header_parts(&editing_host).into_iter().find(|(part, _)| matches!(part, H::DragRegion { documents: false })).and_then(|(_, bar)| {
        let occupied: Vec<Rect> = header_parts(&editing_host).into_iter().filter(|(part, _)| !matches!(part, H::DragRegion { .. })).map(|(_, rect)| rect).collect();
        let y = bar.y + bar.height * 0.5;
        (bar.x as i32..(bar.x + bar.width) as i32).step_by(4).map(|x| x as f32)
            .find(|x| !occupied.iter().any(|rect| rect.contains([*x, y]) || rect.contains([*x + POLICY_GAP, y]) || rect.contains([*x - POLICY_GAP, y])))
            .map(|x| Rect::new(x - POLICY_PROBE_HALF, y - POLICY_PROBE_HALF, POLICY_PROBE_SIZE, POLICY_PROBE_SIZE))
    });
    match empty {
        Some(rect) => cases.push(context_case("header background context menu while editing the header", "workspace_header.rs:290", (editing, &rig.scene(editing).0), rect, Mouse, Secondary, ContextTarget::Header { id: None })),
        None => { audit.rows += 1; audit.fail("header background context menu while editing the header", "workspace_header.rs:290", "ctk mounts no header background while editing"); }
    }
    if let Some(rect) = host.target_rect(TargetQuery::Zen) {
        for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
            cases.push(context_case("Capy zen button context menu", "workspace.rs:1562", (Workspace, &snap), rect, device, gesture, ContextTarget::ZenMode));
        }
    }
    let mut seen_targets = BTreeSet::new();
    for (part, rect) in workspace_parts(&host) {
        let (row, gtk, target, holds) = match part {
            W::PanelTab { panel, .. } => ("panel tab", "workspace.rs:3597", ContextTarget::Panel { panel }, true),
            W::GroupGrip { group, .. } => ("group header", "workspace.rs:3611", ContextTarget::Group { group }, true),
            W::TabStripDrag { group } => ("group tab strip", "workspace.rs:3650", ContextTarget::Group { group }, true),
            W::CollapsedColumnGrip { column, .. } | W::CollapsedColumnBody { column, .. } => ("collapsed column", "workspace_columns.rs:204", ContextTarget::Column { column }, true),
            W::CollapsedColumnIcon { panel, .. } => ("collapsed column icon", "workspace_columns.rs:236", ContextTarget::Panel { panel }, true),
            W::GroupBody { panel, .. } if panel.kind() == layer_ui::PanelKind::Tiles => ("toolbar ribbon", "workspace_customization.rs:960", ContextTarget::Ribbon { panel }, false),
            W::GroupBody { panel, .. } => ("panel body", "workspace_customization.rs:529", ContextTarget::Panel { panel }, false),
            _ => continue,
        };
        if !seen_targets.insert(format!("{row}{target:?}")) { continue; }
        cases.push(context_case(&format!("{row} context menu"), gtk, (Workspace, &snap), rect, Mouse, Secondary, target));
        if holds {
            for device in [Finger, Pen] { cases.push(context_case(&format!("{row} context menu"), gtk, (Workspace, &snap), rect, device, Hold, target)); }
        }
    }
    for (panel, part, rect) in panel_parts(&host) {
        use crate::panels::PanelPart as P;
        match part {
            P::ToolbarTile { tile_id, .. } => {
                let target = ContextTarget::Tile { panel, tile: tile_id };
                if seen_targets.insert(format!("{target:?}")) {
                    for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                        cases.push(context_case("toolbar tile context menu", "toolbar_components.rs:30", (Workspace, &snap), rect, device, gesture, target));
                    }
                }
            }
            P::LayerRow { id: 101, geometry, .. } => {
                let row = geometry.at_hit(rect).row;
                for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                    cases.push(MenuCase { row: "layer row context menu".into(), gtk: "layers.rs:1630".into(), scene: Workspace, rect: row, device, gesture, key: "LayerContext".into(), model: None });
                }
            }
            P::LayerBlendButton { .. } => cases.push(MenuCase { row: "layer blend button".into(), gtk: "layers.rs:505".into(), scene: Workspace, rect, device: Mouse, gesture: Tap,
                key: "LayerBlend".into(), model: snap.document.layer_tools.blend_menu.clone() }),
            P::Menu { model, .. } if panel == Panel::Layers || panel == Panel::Properties => cases.push(MenuCase { row: format!("{panel:?} menu button {}", model.title), gtk: if panel == Panel::Layers { "layers.rs:1286".into() } else { "effects.rs:335".into() },
                scene: Workspace, rect, device: Mouse, gesture: Tap, key: "PanelContext".into(), model: Some((*model).clone()) }),
            _ => {}
        }
        let _ = rect;
    }
    for (panel, part, rect) in panel_parts(&host) {
        if let crate::panels::PanelPart::ToolChoice { action: UiAction::SelectBrush { .. }, .. } = part && panel == Panel::Brushes && seen_targets.insert("brush row".into()) {
            for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                cases.push(MenuCase { row: "brush row context menu".into(), gtk: "tool_panels.rs:119".into(), scene: Workspace, rect, device, gesture, key: "PanelContext".into(), model: None });
            }
        }
    }
    for slot in [layer_ui::ColorSlot::Foreground, layer_ui::ColorSlot::Background] {
        if let Some(rect) = host.target_rect(TargetQuery::ColorSlot(slot)) {
            for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                cases.push(context_case("colour slot context menu", "tool_panels.rs:1521", (Workspace, &snap), rect, device, gesture, ContextTarget::ColorSlot { slot }));
            }
        }
    }
    if let Some(rect) = host.target_rect(TargetQuery::ColorWheel) {
        cases.push(context_case("colour wheel context menu", "tool_panels.rs:1557", (Workspace, &snap), rect, Mouse, Secondary, ContextTarget::ColorWheel));
    }
    let palettes = ClaimScene::PalettesRoomy;
    let palette_host = rig.host(palettes);
    let mut first_swatch = true;
    for (_, part, rect) in panel_parts(&palette_host) {
        if matches!(part, crate::panels::PanelPart::PaletteSwatch { .. }) && std::mem::take(&mut first_swatch) {
            for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                cases.push(MenuCase { row: "palette swatch context menu".into(), gtk: "color_library.rs:667".into(), scene: palettes, rect, device, gesture, key: "PanelContext".into(), model: None });
            }
        }
    }
    cases
}

fn zoom_readout_case(rig: &ClaimRig, audit: &mut Audit) {
    audit.rows += 1;
    let host = rig.host(Workspace);
    let Some((_, rect)) = workspace_parts(&host).into_iter().find(|(part, _)| matches!(part, W::CanvasViewInfo)) else {
        audit.fail("canvas zoom readout is mounted", "zoom_readout.rs:135", "ctk mounts no zoom readout");
        return;
    };
    let opened = tapped_host(rig, Workspace, centre(rect));
    if !workspace_parts(&opened).iter().any(|(part, _)| matches!(part, W::ZoomSurface)) {
        audit.fail("canvas zoom readout click opens the zoom menu", "zoom_readout.rs:135", "ctk mounts no zoom surface after the click");
    }
}

fn header_parts(host: &WorkspaceHost) -> Vec<(H, Rect)> {
    let layout = host.latest_layout();
    layout.hits.iter().filter_map(|(rect, hit)| layout.parts.header(*hit).map(|part| (part, *rect))).collect()
}

fn header_scene_cases(rig: &ClaimRig, audit: &mut Audit, cases: &mut Vec<MenuCase>) {
    let reach = |scene, row: &str, gtk: &str, rect, device, gesture, key: String, model| MenuCase { row: row.to_owned(), gtk: gtk.to_owned(), scene, rect, device, gesture, key, model };
    let full = ClaimScene::Audit("full-header");
    let (snap, _) = rig.scene(full);
    let host = rig.host(full);
    let mut seen = BTreeSet::new();
    for (part, rect) in header_parts(&host) {
        match part {
            H::Item { id, item } if seen.insert(format!("{id}")) => {
                let row = format!("header item {item:?} context menu");
                for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                    cases.push(context_case(&row, "workspace_header.rs:855", (full, &snap), rect, device, gesture, ContextTarget::Header { id: Some(id) }));
                }
            }
            H::WorkspaceSwitch { .. } | H::WorkspaceCompact if seen.insert("switcher".into()) => {
                for (device, gesture) in [(Mouse, Secondary), (Finger, Hold), (Pen, Hold)] {
                    cases.push(reach(full, "Workspaces item context menu is the switcher options", "workspace_customization.rs:1666", rect, device, gesture, "WorkspaceOptions".into(), snap.workspace_switcher_options.as_deref().cloned()));
                }
            }
            H::WorkspaceOptions if seen.insert("options".into()) =>
                cases.push(reach(full, "workspace switcher options button", "workspace_switcher.rs:89", rect, Mouse, Tap, "WorkspaceOptions".into(), snap.workspace_switcher_options.as_deref().cloned())),
            H::MenuButton(layer_ui::ApplicationMenu::Primary) =>
                cases.push(reach(full, "Menu header item", "workspace_header.rs:735", rect, Mouse, Tap, "Application(Primary)".into(), snap.application_menu(layer_ui::ApplicationMenu::Primary).cloned())),
            _ => {}
        }
    }
    let parts = header_parts(&host);
    for (label, mounted) in [("Workspaces item", parts.iter().any(|(part, _)| matches!(part, H::WorkspaceSwitch { .. }))),
        ("Menu item", parts.iter().any(|(part, _)| matches!(part, H::MenuButton(layer_ui::ApplicationMenu::Primary))))] {
        audit.rows += 1;
        if !mounted { audit.fail(&format!("{label} is mounted when the header holds it"), "workspace_header.rs:661", "ctk mounts no part for it"); }
    }

    let bare = ClaimScene::Audit("bare-header");
    let bare_host = rig.host(bare);
    audit.rows += 1;
    let opens_primary = header_parts(&bare_host).into_iter().any(|(_, rect)| {
        claim_probe_points(&bare_host, rect).iter().any(|(_, at)| rig.run(bare, Mouse, Tap, *at).menu_key.contains("Application(Primary)"))
    });
    if !opens_primary {
        audit.fail("header recovery menu button when the header holds no Menu, Capy, Workspaces or MenuLabels item", "workspace_header.rs:949", "no ctk header part opens the Primary menu");
    }

    let narrow = ClaimScene::Audit("narrow-header");
    let (narrow_snap, _) = rig.scene(narrow);
    let narrow_host = rig.host(narrow);
    let geometry = crate::header::resolve_header_geometry(&narrow_snap, rig.scene(narrow).1[0]);
    let mounted: Vec<usize> = header_parts(&narrow_host).into_iter().filter_map(|(part, _)| if let H::Overflow { zone } = part { Some(zone) } else { None }).collect();
    for (zone, overflow) in geometry.overflow.iter().enumerate() {
        if overflow.is_some() {
            audit.rows += 1;
            if !mounted.contains(&zone) { audit.fail(&format!("header overflow button for zone {zone}"), "workspace_header.rs:168", "shared geometry shows it, ctk mounts none"); }
        }
    }
    for (part, rect) in header_parts(&narrow_host) {
        match part {
            H::Overflow { zone } => cases.push(reach(narrow, "header overflow button", "workspace_header.rs:168", rect, Mouse, Tap, format!("HeaderOverflow {{ zone: {zone} }}"), None)),
            H::DrawingTabCompact { .. } => cases.push(reach(narrow, "compact drawing selector", "documents.rs:199", rect, Mouse, Tap, "DrawingSelector".into(), narrow_snap.drawing_selector_menu.as_deref().cloned())),
            H::WorkspaceCompact => cases.push(reach(narrow, "compact Workspaces item opens the switcher", "workspace_header.rs:767", rect, Mouse, Tap, "WorkspaceSwitcher".into(), narrow_snap.workspace_switcher_menu.as_deref().cloned())),
            H::WorkspaceOptions => cases.push(reach(narrow, "workspace switcher options button", "workspace_switcher.rs:89", rect, Mouse, Tap, "WorkspaceOptions".into(), narrow_snap.workspace_switcher_options.as_deref().cloned())),
            _ => {}
        }
    }
}

fn tool_scene(name: &'static str, command: CommandId) -> (ClaimScene, Arc<UiSnapshot>, [f32; 2], Option<ContextMenu>) {
    let viewport = [POLICY_DIALOG_VIEWPORT.0, POLICY_DIALOG_VIEWPORT.1];
    let mut session = fresh_session();
    session.dispatch(UiAction::Invoke { command }).unwrap();
    let selection = session.selection_menu(layer_ui::SelectionMenu::Selection);
    (ClaimScene::Audit(name), settled_snapshot(&mut session, viewport), viewport, Some(selection))
}

fn settled_snapshot(session: &mut UiSession<DummyRenderer>, viewport: [f32; 2]) -> Arc<UiSnapshot> {
    let mut snap = apply_host_measurements(session, viewport, 1., 4);
    let mut host = WorkspaceHost::new();
    for round in 0..4u64 {
        host.update_snapshot(snap.clone(), round);
        let built = host.build_scene(viewport, 1.0, Some(true), 1 + round * 600_000_000);
        if built.actions.is_empty() { break; }
        for action in built.actions { let _ = session.dispatch(action); }
        snap = snap_from(session, Some(&snap), 10 + round);
    }
    snap
}

fn tool_cases(rig: &mut ClaimRig, audit: &mut Audit, cases: &mut Vec<MenuCase>) {
    let (scene, snap, viewport, selection) = tool_scene("lasso-tool", CommandId::Lasso);
    rig.scenes.push((scene, snap.clone(), viewport));
    let host = rig.host(scene);
    audit.rows += 1;
    match panel_parts(&host).into_iter().find(|(panel, part, _)| *panel == Panel::ToolSettings && matches!(part, crate::panels::PanelPart::Menu { model, .. } if Some(&model.title) == selection.as_ref().map(|menu| &menu.title))) {
        Some((_, _, rect)) => cases.push(MenuCase { row: "Selection panel Select button".into(), gtk: "tool_panels.rs:462".into(), scene, rect, device: Mouse, gesture: Tap, key: "PanelContext".into(), model: selection }),
        None => audit.fail("Selection panel Select button", "tool_panels.rs:462", "ctk mounts no Select menu button in the tool settings with a selection tool active"),
    }
    let (scene, snap, viewport, _) = tool_scene("crop-tool", CommandId::Crop);
    rig.scenes.push((scene, snap.clone(), viewport));
    let host = rig.host(scene);
    let layout = host.latest_layout();
    let bar_menus: Vec<(layer_ui::CanvasBarContext, layer_ui::CanvasBarMenuId, Rect)> = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| match part {
        crate::overlays::OverlayPart::CanvasBarMenu { context, id, enabled: true, .. } => Some((*context, *id, *rect)),
        _ => None,
    }).flatten()).collect();
    audit.rows += 1;
    if bar_menus.is_empty() { audit.fail("canvas bar menus with the Crop tool", "canvas_bar.rs:58", "ctk mounts no canvas bar menu button"); }
    for (context, id, rect) in bar_menus {
        cases.push(MenuCase { row: format!("canvas bar menu {id:?}"), gtk: "canvas_bar.rs:96".into(), scene, rect, device: Mouse, gesture: Tap, key: "CanvasBarMenu".into(), model: snap.canvas_bar_menu(context, id).cloned() });
    }
}

#[test]
fn every_gtk_menu_has_its_entry_point_model_and_rows_in_ctk() {
    let mut audit = Audit::new("menus");
    let sites = gtk_sites(&["PopoverMenu::from_model", "Popover::new()", "Popover::builder()", "MenuButton::new()", "MenuButton::builder()"]);
    let mut rig = claim_rig();
    rig.scenes.push(audit_scene("full-header", Platform::Gtk, [1800.0, 720.0], full_header, owner_publications));
    rig.scenes.push(audit_scene("editing-header", Platform::Gtk, [1440.0, 720.0], |session| { session.dispatch(layer_ui::HeaderAction::Edit { editing: true }.action()).unwrap(); }, |_| {}));
    rig.scenes.push(audit_scene("bare-header", Platform::Gtk, [1440.0, 720.0], bare_header, |_| {}));
    rig.scenes.push(audit_scene("narrow-header", Platform::Gtk, [700.0, 720.0], crowded_header, owner_publications));
    zoom_readout_case(&rig, &mut audit);
    let mut cases = menu_cases(&rig, &mut audit);
    header_scene_cases(&rig, &mut audit, &mut cases);
    tool_cases(&mut rig, &mut audit, &mut cases);
    for case in &cases { run_menu_case(&mut audit, &rig, case); }
    println!("AUDIT menus cases={}", cases.len());
    let mut printed = BTreeSet::new();
    for case in &cases {
        if let Some(model) = &case.model && printed.insert(case.key.clone()) { print_model(&case.key, model); }
    }
    for row in MENU_ROWS {
        let status = match &row.status {
            MenuStatus::Unprobed(why) => { audit.rows += 1; audit.unprobed(row.entry, &row.sites.join(" "), why); format!("unprobed: {why}") }
            MenuStatus::Executed(how) => format!("executed: {how}"),
            MenuStatus::Excluded(why) => format!("excluded: {why}"),
        };
        println!("AUDIT menus SITEROW | {} | {} | {} | {status}", row.entry, row.producer, row.sites.join(" "));
    }
    let covered: BTreeSet<&str> = MENU_ROWS.iter().filter(|row| !matches!(row.status, MenuStatus::Excluded(_))).flat_map(|row| row.sites.iter().copied()).collect();
    let excluded: Vec<(&str, &str)> = MENU_ROWS.iter().filter_map(|row| match row.status { MenuStatus::Excluded(why) => Some(row.sites.iter().map(move |site| (*site, why))), _ => None }).flatten().collect();
    audit.cover(&sites, &covered, &excluded);
    audit.finish(MENU_PINS);
}




use crate::dialogs::{DialogItem, OpenDialog};

fn dialog_name(dialog: &OpenDialog<'_>) -> &'static str {
    match dialog {
        OpenDialog::NewDrawing(..) => "NewDrawing", OpenDialog::Preferences(_) => "Preferences", OpenDialog::ToolPicker(_) => "ToolPicker",
        OpenDialog::ToolbarManager(_) => "ToolbarManager", OpenDialog::CanvasSize(_) => "CanvasSize", OpenDialog::ImageSize(_) => "ImageSize",
        OpenDialog::Export(_) => "Export", OpenDialog::Properties(_) => "Properties", OpenDialog::Workspace(_) => "Workspace",
        OpenDialog::ColorEditor(..) => "ColorEditor", OpenDialog::Refine(_) => "Refine", OpenDialog::Separation(_) => "Separation",
        OpenDialog::ImportPrompt(_) => "ImportPrompt", OpenDialog::Source(_) => "Source", OpenDialog::ColorChange(_) => "ColorChange",
        OpenDialog::ProfileManager(_) => "ProfileManager", OpenDialog::PalettePrompt(_) => "PalettePrompt", OpenDialog::ToolbarPrompt(_) => "ToolbarPrompt",
        OpenDialog::PaperPicker(_) => "PaperPicker",
    }
}

fn dialog_intent(dialog: &OpenDialog<'_>) -> layer_ui::DialogIntent {
    match dialog {
        OpenDialog::NewDrawing(view, _) => view.dialog, OpenDialog::Preferences(view) => view.dialog, OpenDialog::ToolPicker(view) => view.dialog,
        OpenDialog::ToolbarManager(view) => view.dialog, OpenDialog::CanvasSize(view) => view.dialog, OpenDialog::ImageSize(view) => view.dialog,
        OpenDialog::Export(view) => view.view.dialog, OpenDialog::Properties(view) => view.view.dialog, OpenDialog::Workspace(view) => view.dialog.unwrap_or(layer_ui::DialogIntent::editor(None)),
        OpenDialog::ColorEditor(view, _) => view.form.editor.dialog, OpenDialog::Refine(view) => view.dialog, OpenDialog::Separation(view) => view.dialog,
        OpenDialog::ImportPrompt(layer_ui::ImportPromptView::Interpret { dialog, .. }) => *dialog, OpenDialog::ImportPrompt(layer_ui::ImportPromptView::Package { summary, .. }) => summary.dialog, OpenDialog::Source(view) => view.dialog, OpenDialog::ColorChange(view) => view.dialog,
        OpenDialog::ProfileManager(view) => view.dialog, OpenDialog::PalettePrompt(view) => view.dialog, OpenDialog::ToolbarPrompt(view) => view.dialog,
        OpenDialog::PaperPicker(view) => view.picker.dialog,
    }
}

fn fresh_session() -> UiSession<DummyRenderer> {
    test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator)
}

fn open_dialog_name(snap: &UiSnapshot) -> Option<&'static str> {
    OpenDialog::of(snap).map(|dialog| dialog_name(&dialog))
        .or_else(|| snap.brush_settings.is_some().then_some("BrushSettings"))
        .or_else(|| (snap.pressure_calibration.is_some() || snap.tilt_calibration.is_some()).then_some("Calibration"))
}

fn dialog_actions(snap: &UiSnapshot) -> std::collections::BTreeMap<String, UiAction> {
    fn leaves(items: &[Vec<ContextMenuItem>], out: &mut Vec<UiAction>) {
        for item in items.iter().flatten() { out.extend(item.action.clone()); leaves(&item.sections, out); }
    }
    let mut actions = std::collections::BTreeMap::new();
    for command in CommandId::ALL { actions.insert(format!("{command:?}"), UiAction::Invoke { command }); }
    let mut menus: Vec<ContextMenu> = ApplicationMenu::ALL.iter().chain([&ApplicationMenu::Primary]).filter_map(|menu| snap.application_menu(*menu).cloned()).collect();
    for target in [ContextTarget::ZenMode, ContextTarget::Header { id: None }, ContextTarget::ColorWheel] { menus.extend(snap.context_menu(target)); }
    let mut found = Vec::new();
    for menu in &menus { leaves(&menu.sections, &mut found); }
    for action in found { actions.entry(format!("{action:?}")).or_insert(action); }
    actions
}

fn dialog_overlay_items(host: &WorkspaceHost) -> Vec<(DialogItem, layer_ui_kit::components::form::FormTarget)> {
    let layout = host.latest_layout();
    layout.hits.iter().filter_map(|(_, hit)| layout.parts.with_overlay(*hit, |part| match part {
        crate::overlays::OverlayPart::Form(form) => Some((form.item, form.target)),
        _ => None,
    }).flatten()).collect()
}

enum DialogStatus { Executed, Unprobed(&'static str), Excluded(&'static str) }

struct DialogRow { sites: &'static [&'static str], name: &'static str, entries: &'static str, ctk: &'static str, status: DialogStatus }

const DIALOG_ROWS: &[DialogRow] = &[
    DialogRow { sites: &["new_drawing.rs::build"], name: "New drawing", entries: "File > New, Capy menu, new-drawing shortcut, Presets button", ctk: "OpenDialog::NewDrawing", status: DialogStatus::Executed },
    DialogRow { sites: &["preferences.rs::new"], name: "Preferences", entries: "Settings header item, File menu Preferences, About, Keyboard shortcuts, One finger drag commands", ctk: "OpenDialog::Preferences", status: DialogStatus::Executed },
    DialogRow { sites: &["preferences.rs::export_keymap", "preferences.rs::import_keymap", "shortcut_page.rs::new", "shortcut_page.rs::refresh_keymap"], name: "Shortcut pages, keymap import and export", entries: "Preferences Shortcuts page", ctk: "dialogs/shortcuts.rs inside Preferences", status: DialogStatus::Unprobed("needs the Shortcuts page and a file chooser") },
    DialogRow { sites: &["canvas_size.rs::new"], name: "Canvas size", entries: "Image menu Canvas Size", ctk: "OpenDialog::CanvasSize", status: DialogStatus::Executed },
    DialogRow { sites: &["image_size.rs::new", "workspace.rs::with_project_localized"], name: "Image size, selection refine, frequency separation panels", entries: "Image menu Image Size, Select menu, Filter menu", ctk: "OpenDialog::ImageSize, Refine, Separation", status: DialogStatus::Executed },
    DialogRow { sites: &["preview_dialog.rs::new"], name: "Preview dialog frame", entries: "selection refine, frequency separation", ctk: "OpenDialog::Refine, Separation", status: DialogStatus::Executed },
    DialogRow { sites: &["workspace_customization.rs::new"], name: "Tool picker and toolbar manager", entries: "toolbar context menu New toolbar, Manage toolbars", ctk: "OpenDialog::ToolPicker, ToolbarManager", status: DialogStatus::Executed },
    DialogRow { sites: &["workspace_manager_dialog.rs::new", "workspace_manager_dialog.rs::prompt_dialog"], name: "Workspace manager and its prompts", entries: "Window menu, workspace options", ctk: "OpenDialog::Workspace", status: DialogStatus::Unprobed("opened through WorkspaceCommand from the owner") },
    DialogRow { sites: &["workspace_manager_storage.rs::recover_close"], name: "Workspace not saved prompt", entries: "closing a workspace that cannot save", ctk: "AlertPrompt::WorkspaceCloseRecovery", status: DialogStatus::Unprobed("needs a failing workspace store") },
    DialogRow { sites: &["color_editor.rs::build"], name: "Colour editor", entries: "colour slot click, wheel double click, palette swatch double click", ctk: "OpenDialog::ColorEditor", status: DialogStatus::Executed },
    DialogRow { sites: &["color_library.rs::import", "color_library.rs::export", "color_library.rs::remove_palette"], name: "Palette import, export and remove", entries: "palette add menu, palette context menu", ctk: "PaletteCommand host requests, OpenDialog::PalettePrompt", status: DialogStatus::Unprobed("needs a file chooser and the palette library") },
    DialogRow { sites: &["alert.rs::name_prompt"], name: "Name prompt", entries: "rename palette, toolbar, paper, layer", ctk: "OpenDialog::PalettePrompt, ToolbarPrompt, PaperPicker rename", status: DialogStatus::Unprobed("opened from the context menu actions of each owner") },
    DialogRow { sites: &["paper_picker.rs::build", "files/paper.rs::choose_tip_image", "files/paper.rs::choose_image", "files/paper.rs::rename"], name: "Paper picker", entries: "New drawing Paper, brush texture", ctk: "OpenDialog::PaperPicker", status: DialogStatus::Executed },
    DialogRow { sites: &["files/export.rs::run", "files/export/dialog.rs::choose", "files/export/presets.rs::preset_operation"], name: "Export", entries: "File > Export, export shortcut", ctk: "OpenDialog::Export", status: DialogStatus::Executed },
    DialogRow { sites: &["files/properties.rs::show"], name: "Document properties", entries: "File > Properties", ctk: "OpenDialog::Properties", status: DialogStatus::Unprobed("opened by the owner from DocumentRequest::Properties") },
    DialogRow { sites: &["files/open.rs::run", "files/open.rs::interpret_window", "files/open.rs::show_package"], name: "Open prompts: interpret profile, package", entries: "File > Open, drop a file", ctk: "OpenDialog::ImportPrompt", status: DialogStatus::Unprobed("opened by the owner from DocumentRequest::Open") },
    DialogRow { sites: &["files/source.rs::repair", "files/rasterize.rs::run"], name: "Source profile repair and rasterize", entries: "layer context menu", ctk: "OpenDialog::Source", status: DialogStatus::Unprobed("opened by the owner from DocumentRequest::RepairSourceProfile and RasterizeSource") },
    DialogRow { sites: &["files/color.rs::run", "files/color.rs::adopt"], name: "Change colour space", entries: "Image menu colour space commands", ctk: "OpenDialog::ColorChange", status: DialogStatus::Unprobed("opened by the owner from DocumentRequest::ChangeColor") },
    DialogRow { sites: &["files/profile/library/manager.rs::add", "files/profile/library/manager.rs::manage_for_window", "files/profile/picker.rs::load"], name: "Profile manager and picker", entries: "Preferences colour page Manage profiles", ctk: "OpenDialog::ProfileManager", status: DialogStatus::Executed },
    DialogRow { sites: &["files/place.rs::run", "files.rs::choose_file", "effects.rs::save_recording", "effects.rs::recording_error"], name: "Place, recording and generic file choosers and errors", entries: "File > Place, recording stop", ctk: "host services in layer-ui-owner", status: DialogStatus::Unprobed("platform file chooser and alert, owned by HostServices") },
    DialogRow { sites: &["files.rs::service_requests", "files/clipboard.rs::progress"], name: "Request error alert and progress alert", entries: "any failed file request, copy and paste progress", ctk: "snapshot.progress and host error banner", status: DialogStatus::Unprobed("owner-reported errors and progress") },
    DialogRow { sites: &["recovery.rs::offer"], name: "Recovery offer", entries: "launch after a crash", ctk: "AlertPrompt session recovery", status: DialogStatus::Unprobed("needs a recovered session") },
    DialogRow { sites: &["files/launch.rs::run", "unsupported_session.rs::window"], name: "Launch window and unsupported session window", entries: "application start", ctk: "layer-ui-app launch.rs and the launch cover", status: DialogStatus::Excluded("process-level windows, not part of the in-app navigation") },
    DialogRow { sites: &["workspace.rs::with_project_localized"], name: "Workspace project dialogs", entries: "see Image size row", ctk: "see Image size row", status: DialogStatus::Excluded("same site as the Image size row") },
];

#[test]
fn every_gtk_dialog_has_its_entry_points_and_page_in_ctk() {
    let mut audit = Audit::new("dialogs");
    let sites = gtk_sites(&["adw::Dialog::builder", "AlertDialog::builder", "AlertDialog::new", "FileDialog::builder", "ColorDialog", "SlideSheet::new(", "Sheet::new(",
        "ApplicationWindow::builder", "gtk::Window::builder", "gtk::Window::new", "PreviewDialog::new(", "CanvasSizeDialog::new", "ImageSizeDialog::new"]);
    let rig = claim_rig();
    let (snap, _) = rig.scene(Workspace);
    let actions = dialog_actions(&snap);
    let mut opened: std::collections::BTreeMap<&'static str, Vec<(String, UiAction)>> = std::collections::BTreeMap::new();
    for (name, action) in &actions {
        let mut session = fresh_session();
        let _ = session.dispatch(action.clone());
        if let Some(dialog) = open_dialog_name(&snap_from(&mut session, None, 1)) { opened.entry(dialog).or_default().push((name.clone(), action.clone())); }
    }
    for (dialog, entries) in &opened {
        println!("AUDIT dialogs ENTRY | {dialog} | {}", entries.iter().map(|(name, _)| name.chars().take(60).collect::<String>()).collect::<Vec<_>>().join(", "));
    }
    let mut openers: Vec<(&str, String, DialogOpener)> = opened.iter().map(|(dialog, entries)| {
        let action = entries[0].1.clone();
        (*dialog, entries[0].0.clone(), Box::new(move |session: &mut UiSession<DummyRenderer>| { let _ = session.dispatch(action.clone()); }) as Box<dyn Fn(&mut UiSession<DummyRenderer>)>)
    }).collect();
    openers.push(("NewDrawing", "NewDrawingAction::Open".into(), Box::new(|session| {
        session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
        session.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    })));
    openers.push(("ColorEditor", "ColorSlotMenu then ColorEditorDialogAction::Open".into(), Box::new(|session| {
        session.dispatch(UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }).unwrap();
        let request = session.state().requests.iter().find(|r| matches!(r.kind, layer_ui::HostRequestKind::ColorSlot { .. })).unwrap().id;
        session.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request } }).unwrap();
    })));
    openers.push(("Export", "ExportDocument request".into(), Box::new(|session| {
        session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
        let id = session.state().requests.last().unwrap().id;
        let source = session.capture_project_export(id).unwrap();
        let capabilities = layer_ui::ExportDialogCapabilities { formats: vec![layer_ui::ExportFormat::Jpeg, layer_ui::ExportFormat::Png], profile_import: false };
        session.begin_export_dialog(id, layer_ui::ExportDialogContext::new(source, capabilities, Vec::new()), layer_ui::ExportPresets::default()).unwrap();
    })));
    openers.push(("PaperPicker", "PaperPickerAction::Open".into(), Box::new(|session| {
        let layer = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
        session.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
        session.set_paper_library(Vec::new()).unwrap();
        session.dispatch(UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { layer } }).unwrap();
    })));
    openers.push(("ProfileManager", "SavedProfileAction::Manage".into(), Box::new(|session| {
        session.dispatch(UiAction::SavedProfile { action: layer_ui::saved_profiles::SavedProfileAction::Manage }).unwrap();
    })));
    let viewport = [POLICY_DIALOG_VIEWPORT.0, POLICY_DIALOG_VIEWPORT.1];
    for (dialog, entry, open) in &openers {
        audit.rows += 1;
        let mut session = fresh_session();
        open(&mut session);
        let snap = apply_host_measurements(&mut session, viewport, 1., 3);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        host.build_scene(viewport, 1.0, Some(true), 1);
        host.build_scene(viewport, 1.0, Some(true), 600_000_000);
        let items = dialog_overlay_items(&host);
        println!("AUDIT dialogs ROWS | {dialog} | {entry} | {}", items.iter().map(|(item, target)| format!("{item:?}/{target:?}")).collect::<Vec<_>>().join(" "));
        if open_dialog_name(&snap) != Some(*dialog) { audit.fail(&format!("{dialog} entry {entry}"), "page_dialog.rs", format!("the shared session opens {:?}", open_dialog_name(&snap))); continue; }
        if items.is_empty() && !matches!(*dialog, "BrushSettings" | "Calibration") { audit.fail(&format!("{dialog} page is presented"), "page_dialog.rs", "ctk mounts no dialog parts after the entry"); continue; }
        if let Some(open) = OpenDialog::of(&snap) {
            let header = dialog_intent(&open).header(open.subpage(false));
            let tree = host.build_accessibility_tree();
            for action in [header.start, header.end].into_iter().flatten() {
                let node = crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item: DialogItem::Header(action), target: layer_ui_kit::components::form::FormTarget::Activate }).node();
                if !items.iter().any(|(item, _)| *item == DialogItem::Header(action)) {
                    audit.fail(&format!("{dialog} header button {action:?}"), "page_dialog_metadata.rs:30", "the shared intent declares it, ctk mounts no such button");
                } else if !tree.nodes.iter().any(|(id, n)| Some(*id) == node && n.role() == accesskit::Role::Button) {
                    audit.fail(&format!("{dialog} header button {action:?} accessibility"), "page_dialog_metadata.rs:30", "ctk mounts the button without an accessibility node");
                }
            }
            if open.escape(false, None).is_none() { audit.fail(&format!("{dialog} Escape"), "page_dialog.rs", "ctk has no Escape action for the dialog"); }
        }
    }
    let dialog_menus: Vec<(&str, &str, DialogItem, DialogOpener)> = vec![
        ("New drawing resolution menu", "new_drawing.rs:421", DialogItem::Resolution, Box::new(|session| {
            session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
            session.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
        })),
        ("Colour editor format menu", "color_editor.rs:310", DialogItem::ColorForm(0), Box::new(|session| {
            session.dispatch(UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }).unwrap();
            let request = session.state().requests.iter().find(|r| matches!(r.kind, layer_ui::HostRequestKind::ColorSlot { .. })).unwrap().id;
            session.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request } }).unwrap();
        })),
        ("Brush settings more menu", "brush_settings.rs:357", DialogItem::Brush(crate::brush_settings::BrushItem::Menu), Box::new(|session| {
            let _ = session.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
        })),
        ("Shortcuts keymap menu", "shortcut_page.rs:717", DialogItem::ShortcutKeymap, Box::new(|session| {
            session.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Shortcuts }).unwrap();
        })),
    ];
    for (name, gtk, item, open) in &dialog_menus {
        audit.rows += 1;
        let mut session = fresh_session();
        open(&mut session);
        let snap = settled_snapshot(&mut session, viewport);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap, 0);
        host.build_scene(viewport, 1.0, Some(true), 1);
        host.build_scene(viewport, 1.0, Some(true), 600_000_000);
        let layout = host.latest_layout();
        let rect = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| match part {
            crate::overlays::OverlayPart::Form(form) if form.item == *item && form.target == layer_ui_kit::components::form::FormTarget::Activate => Some(*rect),
            _ => None,
        }).flatten());
        let Some(rect) = rect else { audit.fail(name, gtk, format!("ctk mounts no {item:?} control")); continue };
        host.pointer_click(centre(rect), viewport, 2_000_000_000);
        host.build_scene(viewport, 1.0, Some(true), 2_100_000_000);
        let opened = host.active_menu_popup().map(|popup| popup.items.len());
        println!("AUDIT dialogs MENU | {name} | {gtk} | {item:?} | menu rows {opened:?}");
        if opened.is_none() { audit.fail(name, gtk, format!("tapping {item:?} opens no menu")); }
    }
    for row in DIALOG_ROWS {
        let status = match &row.status {
            DialogStatus::Unprobed(why) => { audit.rows += 1; audit.unprobed(row.name, &row.sites.join(" "), why); format!("unprobed: {why}") }
            DialogStatus::Executed => { audit.rows += 1; "executed".to_owned() }
            DialogStatus::Excluded(why) => { audit.rows += 1; format!("excluded: {why}") }
        };
        println!("AUDIT dialogs SITEROW | {} | {} | {} | {} | {status}", row.name, row.entries, row.ctk, row.sites.join(" "));
    }
    let covered: BTreeSet<&str> = DIALOG_ROWS.iter().filter(|row| !matches!(row.status, DialogStatus::Excluded(_))).flat_map(|row| row.sites.iter().copied()).collect();
    let excluded: Vec<(&str, &str)> = DIALOG_ROWS.iter().filter_map(|row| match row.status { DialogStatus::Excluded(why) => Some(row.sites.iter().map(move |site| (*site, why))), _ => None }).flatten()
        .filter(|(site, _)| !covered.contains(site)).collect();
    audit.cover(&sites, &covered, &excluded);
    audit.finish(DIALOG_PINS);
}

fn preference_scene(page: layer_ui::SettingsPage) -> (ClaimScene, Arc<UiSnapshot>, [f32; 2]) {
    let name: &'static str = match page {
        layer_ui::SettingsPage::Appearance => "prefs-appearance", layer_ui::SettingsPage::Color => "prefs-color", layer_ui::SettingsPage::Touch => "prefs-touch",
        layer_ui::SettingsPage::Input => "prefs-input", layer_ui::SettingsPage::Shortcuts => "prefs-shortcuts", layer_ui::SettingsPage::About => "prefs-about",
    };
    audit_scene(name, Platform::Gtk, [POLICY_PAGE_VIEWPORT.0, POLICY_PAGE_VIEWPORT.1], move |session| { session.dispatch(UiAction::OpenSettings { page }).unwrap(); }, |_| {})
}

fn scroll_windows(host: &mut WorkspaceHost, viewport: [f32; 2], mut visit: impl FnMut(&mut WorkspaceHost, u64) -> bool) {
    let mut now = 700_000_000u64;
    let mut quiet = 0;
    for _ in 0..60 {
        host.build_scene(viewport, 1.0, Some(true), now);
        quiet = if visit(host, now) { 0 } else { quiet + 1 };
        if quiet >= 4 { break; }
        let body = host.latest_layout().hits.iter().find_map(|(rect, hit)| host.latest_layout().parts.with_overlay(*hit, |part| matches!(part, crate::overlays::OverlayPart::DialogBody(_))).filter(|ok| *ok).map(|_| *rect));
        let Some(body) = body else { break };
        now += 200_000_000;
        host.scroll_event(centre(body), [POLICY_SCROLL_STEP.0, POLICY_SCROLL_STEP.1], now);
        now += 200_000_000;
    }
}

fn scrolled_dialog_scan(host: &mut WorkspaceHost, viewport: [f32; 2]) -> (Vec<(DialogItem, layer_ui_kit::components::form::FormTarget)>, BTreeSet<String>) {
    let mut items: Vec<(DialogItem, layer_ui_kit::components::form::FormTarget)> = Vec::new();
    let mut texts = BTreeSet::new();
    scroll_windows(host, viewport, |host, now| {
        let known = items.len() + texts.len();
        let built = host.build_scene(viewport, 1.0, Some(true), now);
        texts.extend(built.scene.text_runs_in_view().map(|(run, _)| run.text.to_string()));
        items.extend(dialog_overlay_items(host));
        items.sort_by_key(|(item, target)| format!("{item:?}{target:?}"));
        items.dedup();
        items.len() + texts.len() != known
    });
    (items, texts)
}

fn reset_menu_failures(host: &mut WorkspaceHost, viewport: [f32; 2], rows: &[(layer_ui::PreferenceId, String)]) -> Vec<(String, String)> {
    let mut tried: BTreeSet<String> = BTreeSet::new();
    let mut failed = Vec::new();
    scroll_windows(host, viewport, |host, now| {
        let layout = host.latest_layout();
        let visible: Vec<(layer_ui::PreferenceId, Rect)> = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| match part {
            crate::overlays::OverlayPart::Form(form) => match (form.item, form.target) {
                (DialogItem::Preference(id), layer_ui_kit::components::form::FormTarget::Row) => Some((id, *rect)),
                _ => None,
            },
            _ => None,
        }).flatten()).collect();
        let body = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| matches!(part, crate::overlays::OverlayPart::DialogBody(_))).filter(|ok| *ok).map(|_| *rect));
        let mut progressed = false;
        for (id, rect) in visible {
            let rect = body.map_or(rect, |body| rect.intersect(body));
            if rect.height < POLICY_GAP { continue; }
            let Some((_, title)) = rows.iter().find(|(row, _)| *row == id) else { continue };
            if !tried.insert(format!("{id:?}")) { continue; }
            progressed = true;
            host.secondary_click([rect.x + rect.width * POLICY_ROW_EDGE, rect.y + rect.height * 0.5], now + 1_000_000);
            let key = host.active_menu_popup().map(|popup| format!("{:?}", popup.kind)).unwrap_or_default();
            if !key.contains(&format!("Preference {{ id: {id:?} }}")) { failed.push((title.clone(), if key.is_empty() { "no menu".into() } else { key })); }
            host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, now + 2_000_000);
        }
        progressed
    });
    for (id, title) in rows {
        if !tried.contains(&format!("{id:?}")) { failed.push((title.clone(), "row never became clickable".into())); }
    }
    failed
}

fn gtk_control(kind: &layer_ui::PreferenceKind) -> (String, String) {
    use layer_ui::{ChoicePresentation as C, NumericKind, PreferenceKind as K};
    match kind {
        K::Choice { presentation: C::Dropdown, .. } => ("ComboRow".into(), "activate".into()),
        K::Choice { presentation: C::ImageTiles { .. }, options, .. } => ("ImageSelector".into(), format!("options({})", options.len())),
        K::Choice { presentation: C::Circles { .. }, options, .. } => ("TransparencyChoice".into(), format!("options({})", options.len())),
        K::Swatches { swatches, .. } => ("SwatchSelector".into(), format!("options({})", swatches.len())),
        K::Number { control, .. } if control.kind == NumericKind::Number => ("SpinRow".into(), "field".into()),
        K::Number { .. } => ("NumberControl".into(), "number(slider, field, steps)".into()),
        K::Switch { .. } => ("SwitchRow".into(), "activate".into()),
        K::Info { .. } => ("ActionRow selectable value".into(), "activate".into()),
        K::Link { .. } => ("ActionRow LinkButton".into(), "activate".into()),
        K::Action { .. } => ("ActionRow Button".into(), "activate".into()),
    }
}

fn ctk_control(targets: &[layer_ui_kit::components::form::FormTarget]) -> String {
    use layer_ui_kit::components::form::FormTarget as T;
    let options = targets.iter().filter(|target| matches!(target, T::Option(_))).count();
    let has = |wanted: fn(&T) -> bool| targets.iter().any(wanted);
    if has(|t| matches!(t, T::Slider)) && has(|t| matches!(t, T::Field)) && has(|t| matches!(t, T::Step(_))) { "number(slider, field, steps)".into() }
    else if has(|t| matches!(t, T::Slider)) { "slider".into() }
    else if targets.iter().any(|target| matches!(target, T::Field)) { "field".into() }
    else if options > 0 { format!("options({options})") }
    else if targets.iter().any(|target| matches!(target, T::Activate)) { "activate".into() }
    else if targets.is_empty() { "unmounted".into() }
    else { "row".into() }
}

#[test]
fn every_gtk_preference_has_its_control_label_and_reset_in_ctk() {
    let mut audit = Audit::new("preferences");
    let mut total = 0;
    for page in layer_ui::SettingsPage::ALL {
        let (scene, snap, viewport) = preference_scene(page);
        let rig = ClaimRig { scenes: vec![(scene, snap.clone(), viewport)], scale: 1.0, policy: ctk::GesturePolicy::logical(1.) };
        let mut host = rig.host(scene);
        let (items, texts) = scrolled_dialog_scan(&mut host, viewport);
        let view = snap.preferences.as_ref().as_ref().unwrap();
        let resettable: Vec<(layer_ui::PreferenceId, String)> = view.pages.iter().filter(|candidate| candidate.id == page).flat_map(|p| &p.groups).flat_map(|g| &g.rows)
            .filter(|row| row.visible && row.enabled && row.reset.is_some()).map(|row| (row.id, row.title.clone())).collect();
        let mut menu_host = rig.host(scene);
        audit.rows += resettable.len();
        for (title, got) in reset_menu_failures(&mut menu_host, viewport, &resettable) {
            audit.fail(&format!("{title} reset menu by secondary click"), "preferences.rs:220", format!("ctk shows {got}, GTK shows the Reset to Default menu"));
        }
        let gtk_page = format!("preferences.rs:{}", match page { layer_ui::SettingsPage::Shortcuts => 1010, _ => 640 });
        for page_view in view.pages.iter().filter(|candidate| candidate.id == page) {
            println!("AUDIT preferences PAGE | {:?} | {} | {} rows in {} groups", page, page_view.title, page_view.groups.iter().map(|g| g.rows.len()).sum::<usize>(), page_view.groups.len());
            for group in &page_view.groups {
                for row in &group.rows {
                    audit.rows += 1;
                    total += 1;
                    let (gtk_widget, expected) = gtk_control(&row.kind);
                    let targets: Vec<_> = items.iter().filter(|(item, _)| *item == DialogItem::Preference(row.id)).map(|(_, target)| *target).collect();
                    let actual = ctk_control(&targets);
                    let range = match &row.kind {
                        layer_ui::PreferenceKind::Number { control, value } => format!("{}..{} step {} unit {:?} default {:?} value {}", control.min, control.max, control.step, control.unit, control.default_value, value),
                        layer_ui::PreferenceKind::Choice { options, selected, .. } => format!("options {} selected {}", options.join(" / "), selected),
                        layer_ui::PreferenceKind::Swatches { swatches, selected, .. } => format!("{} swatches selected {}", swatches.len(), selected),
                        layer_ui::PreferenceKind::Switch { active } => format!("active {active}"),
                        _ => String::new(),
                    };
                    println!("AUDIT preferences ROW | {:?} | {} | {:?} | group {} | {} | gtk {gtk_widget} | ctk {actual} | visible {} enabled {} reset {} | {range}",
                        page, row.title, row.id, group.title, format!("{:?}", row.kind).split(|c: char| !c.is_alphanumeric()).next().unwrap(), row.visible, row.enabled, row.reset.as_ref().map_or_else(|| "none".to_owned(), |reset| format!("{:?}", reset.value)));
                    if !row.visible { continue; }
                    let id = format!("{:?}", row.id);
                    if actual == "unmounted" && row.enabled { audit.fail(&format!("{} ({id})", row.title), &gtk_page, "visible in GTK, ctk mounts no control after scrolling the page"); continue; }
                    if actual != expected && row.enabled { audit.fail(&format!("{} ({id}) control", row.title), "preferences.rs:660", format!("GTK {gtk_widget} ({expected}), ctk {actual}")); }
                    if !texts.contains(row.title.as_str()) { audit.fail(&format!("{} ({id}) label", row.title), "preferences.rs:394", "ctk paints no text equal to the row title"); }
                }
            }
        }
    }
    println!("AUDIT preferences TOTAL rows {total}");
    audit.sites = 0;
    audit.finish(PREFERENCE_PINS);
}


fn tall_session() -> UiSession<DummyRenderer> {
    test_session_with_preset(Platform::Gtk, [1440, 1600], WorkspacePreset::Illustrator)
}

fn panel_scene(panel: Panel) -> Option<(ClaimScene, Arc<UiSnapshot>, [f32; 2])> {
    let name: &'static str = Box::leak(format!("panel-{panel:?}").into_boxed_str());
    let viewport = [POLICY_PANEL_VIEWPORT.0, POLICY_PANEL_VIEWPORT.1];
    let mut session = tall_session();
    let _ = session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: true } });
    let group = session.state().workspace.layout.panel_group(panel)?;
    session.dispatch(UiAction::SelectPanelTab { group, panel }).ok()?;
    Some((ClaimScene::Audit(name), apply_host_measurements(&mut session, viewport, 1., 9), viewport))
}

fn gtk_configuration_fields() -> Vec<String> {
    let text = std::fs::read_to_string(format!("{GTK_SRC}/workspace_customization.rs")).unwrap();
    let body = text.split("fn panel_field(").nth(1).and_then(|rest| rest.split("\n    }\n").next()).unwrap_or("");
    body.lines().filter_map(|line| line.trim().strip_prefix("PanelControl::")?.strip_suffix(" => {").map(str::to_owned)).collect()
}

fn configured_scene(panel: Panel, viewport: [f32; 2]) -> (ClaimScene, Arc<UiSnapshot>, [f32; 2]) {
    let name: &'static str = Box::leak(format!("configure-{panel:?}-{}", viewport[1]).into_boxed_str());
    audit_scene(name, Platform::Gtk, viewport, |session| {
        let _ = session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: true } });
        let _ = session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel } });
    }, |_| {})
}

fn configuration_rows(audit: &mut Audit) {
    let fields = gtk_configuration_fields();
    for panel in Panel::ALL {
        let expected: Vec<_> = layer_ui::PanelControl::available(panel).iter().filter(|control| fields.contains(&format!("{control:?}"))).collect();
        if expected.is_empty() { continue; }
        audit.rows += 1;
        let (scene, snap, viewport) = configured_scene(panel, [POLICY_DIALOG_VIEWPORT.0, POLICY_DIALOG_VIEWPORT.1]);
        let rig = ClaimRig { scenes: vec![(scene, snap, viewport)], scale: 1.0, policy: ctk::GesturePolicy::logical(1.) };
        let mut host = rig.host(scene);
        host.set_accessibility_active(true);
        host.build_scene(viewport, 1.0, Some(true), 700_000_000);
        let tree = host.build_accessibility_tree();
        let missing: Vec<_> = expected.iter().filter(|control| {
            let id = format!("configure-{panel:?}-{control:?}");
            !tree.nodes.iter().any(|(_, node)| node.author_id() == Some(id.as_str()))
        }).collect();
        println!("AUDIT panels CONFIGURE | {panel:?} | gtk fields {expected:?} | ctk missing {missing:?}");
        if !missing.is_empty() {
            audit.fail(&format!("{panel:?} configuration shows each control's live field"), "workspace_customization.rs:1333", format!("ctk shows no field for {missing:?}"));
        }
    }
    audit.rows += 1;
    let (scene, snap, viewport) = configured_scene(Panel::Toolbar, [POLICY_SHORT_VIEWPORT.0, POLICY_SHORT_VIEWPORT.1]);
    let rig = ClaimRig { scenes: vec![(scene, snap, viewport)], scale: 1.0, policy: ctk::GesturePolicy::logical(1.) };
    let host = rig.host(scene);
    let layout = host.latest_layout();
    let column = layout.expansion.as_ref().map(|(expansion, _)| {
        let c = expansion.configuration;
        Rect::new(expansion.bounds.x + c.x, expansion.bounds.y + c.y, c.width, c.height)
    });
    let scrolls = column.is_some_and(|column| layout.scroll_bindings.iter().any(|(_, binding)| binding.viewport_rect.intersect(column) == binding.viewport_rect && binding.max_scroll_y > 0.0));
    if !scrolls {
        audit.fail("the configuration column scrolls when its content is taller than the window", "workspace_customization.rs:867", "ctk binds no scroll area over the configuration column");
    }
}

#[test]
fn every_gtk_panel_and_toolbar_item_exists_in_ctk_and_acts_the_same() {
    use crate::panels::PanelPart as P;
    let mut audit = Audit::new("panels");
    let gtk_panel_sites = gtk_sites(&["Panel::"]);
    for panel in Panel::ALL {
        audit.rows += 1;
        let gtk = gtk_sites(&[&format!("Panel::{panel:?}")]);
        let gtk_ref = gtk.first().map_or_else(|| "no GTK mention".to_owned(), |site| format!("{}:{}", site.file, site.line));
        if gtk.is_empty() { audit.fail(&format!("{panel:?} is built by GTK"), &gtk_ref, "no GTK source mentions the panel"); }
        let Some((scene, snap, viewport)) = panel_scene(panel) else {
            audit.fail(&format!("{panel:?} is reachable through Window > panel visibility"), "session.rs:951", "SetPanelVisible then SelectPanelTab leaves it out of the layout");
            continue;
        };
        let rig = ClaimRig { scenes: vec![(scene, snap.clone(), viewport)], scale: 1.0, policy: ctk::GesturePolicy::logical(1.) };
        let host = rig.host(scene);
        let workspace = workspace_parts(&host);
        let body = workspace.iter().any(|(part, _)| matches!(part, W::GroupBody { panel: shown, .. } if *shown == panel));
        let tab = workspace.iter().any(|(part, _)| matches!(part, W::PanelTab { panel: shown, .. } if *shown == panel));
        let parts: Vec<String> = panel_parts(&host).into_iter().filter(|(owner, _, _)| *owner == panel).map(|(_, part, _)| format!("{part:?}").split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_owned()).collect();
        let mut kinds: BTreeSet<&str> = parts.iter().map(String::as_str).collect();
        kinds.remove("");
        println!("AUDIT panels ROW | {panel:?} | gtk {gtk_ref} | body {body} tab {tab} | ctk parts {kinds:?}");
        if !body { audit.fail(&format!("{panel:?} body is mounted when shown"), &gtk_ref, "ctk mounts no group body for it"); }
        if panel.kind() != layer_ui::PanelKind::Tiles && parts.is_empty() && !matches!(panel, Panel::Stats | Panel::Proof | Panel::Histogram | Panel::Waveform) {
            audit.fail(&format!("{panel:?} content is mounted"), &gtk_ref, "ctk mounts a body with no interactive part");
        }
    }
    println!("AUDIT panels GTK Panel:: mentions {}", gtk_panel_sites.len());
    configuration_rows(&mut audit);

    let rig = claim_rig();
    let (snap, _) = rig.scene(Workspace);
    let host = rig.host(Workspace);
    for (panel, part, rect) in panel_parts(&host) {
        if let P::ToolbarTile { tile_id, control } = part {
            audit.rows += 1;
            if control.slider().is_some() || matches!(control, layer_ui::ToolbarControl::Divider | layer_ui::ToolbarControl::ToolOptions { .. } | layer_ui::ToolbarControl::ColorPicker) { continue; }
            let view = snap.toolbar_tile(panel, tile_id, control);
            if let Some(view) = view {
                println!("AUDIT panels TILE | {panel:?} | {control:?} | label {} | tooltip {} | enabled {} | selected {} | variants {} | menu {} | double click {}",
                    view.choice.label, view.tooltip, view.enabled, view.choice.selected, view.has_variants, view.menu, view.double_click.is_some());
            }
            let opens = control.opens_menu();
            let anchor = layer_ui::DrawerAnchor::Tile { panel, tile: tile_id };
            let seen = rig.run(Workspace, Mouse, Tap, centre(rect));
            let label = format!("tile {control:?} in {panel:?}");
            let expected = if opens { format!("ToolVariants {{ anchor: {anchor:?} }}") } else { format!("ActivateTile {{ panel: {panel:?}, tile: {tile_id} }}") };
            let ok = if opens { seen.menu && seen.menu_key.contains(&expected) } else { seen.acted(&expected) };
            if !ok && view.is_some_and(|view| view.enabled) {
                audit.fail(&label, "workspace_customization.rs:150", format!("GTK click gives {expected}; ctk gave menu {:?} actions {:?}", seen.menu_key, seen.actions.iter().take(2).collect::<Vec<_>>()));
            }
        }
    }

    let mut a11y_host = rig.host(Workspace);
    a11y_host.set_accessibility_active(true);
    let viewport = rig.scene(Workspace).1;
    a11y_host.build_scene(viewport, 1.0, Some(true), 700_000_000);
    let tree = a11y_host.build_accessibility_tree();
    for (panel, part, _) in panel_parts(&a11y_host) {
        let P::ToolbarTile { tile_id, control } = part else { continue };
        let Some(view) = snap.toolbar_tile(panel, tile_id, control) else { continue };
        audit.rows += 1;
        let id = format!("tile-{}-{tile_id}", crate::a11y::panel_slug(panel));
        let label = format!("tile {control:?} in {panel:?} state");
        let Some(node) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some(id.as_str())).map(|(_, node)| node) else {
            audit.fail(&label, "toolbar_components.rs:80", "ctk exposes no accessibility node for the tile");
            continue;
        };
        let mut problems = Vec::new();
        if node.label() != Some(view.tooltip.as_str()) { problems.push(format!("accessible name {:?} where GTK uses {:?}", node.label(), view.tooltip)); }
        if node.is_disabled() != !(view.enabled || view.has_variants) { problems.push(format!("disabled {} where GTK sets sensitive {}", node.is_disabled(), view.enabled || view.has_variants)); }
        if node.state_description().is_some_and(|text| text == "Selected") != view.choice.selected { problems.push(format!("state {:?} where GTK selected is {}", node.state_description(), view.choice.selected)); }
        if !problems.is_empty() { audit.fail(&label, "toolbar_components.rs:80", problems.join("; ")); }
    }

    let localization = Localizer::shared(UiLanguage::English);
    for item in layer_ui::HeaderItem::COMPONENTS {
        let arm = gtk_sites(&[&format!("HeaderItem::{item:?} =>")]).first().map_or_else(|| "no build arm".to_owned(), |site| format!("{}:{}", site.file, site.line));
        println!("AUDIT panels HEADERITEM | {item:?} | {} | gtk {arm} | available on GTK {}", item.localized_label(&localization), item.available_on(Platform::Gtk));
    }
    let mut header_rig = claim_rig();
    let tools: Vec<layer_ui::ToolbarControl> = layer_ui::TOOLBAR_CONTROLS.iter().copied().chain(layer_ui::ToolSlotId::ALL.map(|slot| layer_ui::ToolbarControl::ToolSlot { slot })).collect();
    let add = tools.clone();
    header_rig.scenes.push(audit_scene("tool-header", Platform::Gtk, [1800.0, 720.0], move |session| {
        for control in &add {
            let _ = session.dispatch(layer_ui::HeaderAction::Add { zone: layer_ui::HeaderZone::Center, before: None, item: layer_ui::HeaderItem::Tool { control: *control } }.action());
        }
    }, |_| {}));
    let scene = ClaimScene::Audit("tool-header");
    let header_host = header_rig.host(scene);
    for (part, rect) in header_parts(&header_host) {
        if let H::Item { id, item: item @ (layer_ui::HeaderItem::Tool { .. } | layer_ui::HeaderItem::Settings) } = part {
            audit.rows += 1;
            let (expected, menu) = match item {
                layer_ui::HeaderItem::Settings => ("Invoke { command: Settings }".to_owned(), false),
                layer_ui::HeaderItem::Tool { control } if control.opens_menu() => (format!("ToolVariants {{ anchor: Header {{ id: {id} }} }}"), true),
                _ => (format!("ActivateHeaderItem {{ id: {id} }}"), false),
            };
            if matches!(item, layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::ColorPicker | layer_ui::ToolbarControl::Command { command: CommandId::Eyedropper } }) { continue; }
            let enabled = !matches!(item, layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command } } if header_rig.scene(scene).0.commands.iter().any(|state| state.id == command && !state.enabled));
            let seen = header_rig.run(scene, Mouse, Tap, centre(rect));
            let ok = !enabled || if menu { seen.menu && seen.menu_key.contains(&expected) } else { seen.acted(&expected) };
            if !ok { audit.fail(&format!("header item {item:?}"), "workspace_header.rs:716", format!("GTK click gives {expected}; ctk gave menu {:?} actions {:?}", seen.menu_key, seen.actions.iter().take(2).collect::<Vec<_>>())); }
        }
    }
    audit.finish(PANEL_PINS);
}





