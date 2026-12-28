use crate::*;
use crate::compat_tests::{fixture_root, included_fixture};
use layer_ui::{
    CommandId, DockLayout, DockNode, DockTarget, Edge, HEADER_HEIGHT, HeaderItem, HeaderZone, Panel, PanelConfig, PanelKind, Platform,
    STATUS_HEIGHT, ToolSlotId, ToolbarControl, WorkspacePreset, durable_layout,
};
use serde_json::{Value, json};

const GALLERY: ToolbarControl = ToolbarControl::Command { command: CommandId::Gallery };
pub(crate) const DRAG: ToolbarControl = ToolbarControl::Command { command: CommandId::OneFingerDrag };
const FILL: ToolbarControl = ToolbarControl::ToolSlot { slot: ToolSlotId::Fill };
const FIGURE: ToolbarControl = ToolbarControl::ToolSlot { slot: ToolSlotId::Figure };
const TEXT: ToolbarControl = ToolbarControl::ToolSlot { slot: ToolSlotId::Text };
const SLIDERS: [ToolbarControl; 2] = [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider];
const VIEW: [f32; 2] = [1600., 1000.];

pub(crate) struct Released {
    release: String,
    preset: WorkspacePreset,
    platform: Platform,
    pub(crate) entity: Entity,
}
impl Released {
    fn name(&self) -> String {
        format!("{} {:?} {:?}", self.release, self.preset, self.platform)
    }
    fn upgraded(&self, custom: bool, change: impl FnOnce(&mut DockLayout)) -> DockLayout {
        let mut layout = layout(&self.entity).clone();
        change(&mut layout);
        self.reopened(custom, &durable_layout(&layout))
    }
    fn reopened(&self, custom: bool, saved: &DockLayout) -> DockLayout {
        let saved: DockLayout = serde_json::from_str(&serde_json::to_string(saved).unwrap()).unwrap();
        let mut entity = self.entity.clone();
        let ItemContent::Workspace { history, baseline } = &mut entity.content else { panic!() };
        history.revisions.get_mut(&history.current).unwrap().layout = saved.clone();
        if custom {
            entity.id = new_id();
            **baseline = saved;
        }
        entity.upgrade(self.platform);
        layout(&entity).clone()
    }
}
pub(crate) fn released(release: &str, preset: WorkspacePreset, platform: Platform) -> Released {
    let (id, _) = DEFAULT_WORKSPACES.iter().find(|(_, included)| *included == preset).unwrap();
    let file = |platform| fixture_root().join(release).join(included_fixture(id, platform));
    let path = if platform == Platform::WebApple && !file(platform).exists() { file(Platform::Web) } else { file(platform) };
    let entity = serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))).unwrap();
    Released { release: release.into(), preset, platform, entity }
}
fn every_released() -> Vec<Released> {
    let mut releases: Vec<_> = std::fs::read_dir(fixture_root()).unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap()).filter(|name| name != "expected").collect();
    releases.sort();
    releases.iter().flat_map(|release| WorkspacePreset::ALL.into_iter()
        .flat_map(move |preset| Platform::ALL.into_iter().map(move |platform| released(release, preset, platform)))).collect()
}
pub(crate) fn layout(entity: &Entity) -> &DockLayout {
    let ItemContent::Workspace { history, .. } = &entity.content else { panic!() };
    history.layout()
}
fn controls(panel: &PanelConfig) -> Vec<ToolbarControl> {
    panel.tiles().iter().map(|tile| tile.control).collect()
}
fn sliders(layout: &DockLayout) -> Panel {
    layout.panels.iter().find(|panel| controls(panel) == SLIDERS).unwrap().id
}
fn shown(layout: &DockLayout, panel: Panel) -> bool {
    layout.panel_group(panel).is_some()
}
fn titled(layout: &DockLayout, control: ToolbarControl) -> Option<u32> {
    layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control }).map(|entry| entry.id)
}
pub(crate) fn remove(layout: &mut DockLayout, control: ToolbarControl) {
    if let Some(id) = titled(layout, control) {
        return layout.header.remove(id).unwrap();
    }
    let (panel, tile) = layout.panels.iter()
        .find_map(|panel| panel.tiles().iter().find(|tile| tile.control == control).map(|tile| (panel.id, tile.id))).unwrap();
    layout.remove_tool(panel, tile).unwrap();
}
fn groups(layout: &DockLayout) -> Vec<(u32, Vec<Panel>)> {
    fn visit(node: &DockNode, groups: &mut Vec<(u32, Vec<Panel>)>) {
        match node {
            DockNode::Tabs { id, panels, .. } => groups.push((*id, panels.clone())),
            DockNode::Split { first, second, .. } => { visit(first, groups); visit(second, groups); }
        }
    }
    let mut groups = Vec::new();
    for root in layout.bands.iter().map(|band| &band.root).chain(layout.floating.iter().map(|floating| &floating.root)) {
        visit(root, &mut groups);
    }
    groups
}
#[track_caller]
fn assert_kept(before: &DockLayout, after: &DockLayout, case: &str) {
    fn within<T: PartialEq>(before: &[T], after: &[T]) -> bool {
        let mut after = after.iter();
        before.iter().all(|item| after.any(|next| next == item))
    }
    for panel in &before.panels {
        let next = after.panel(panel.id).unwrap_or_else(|_| panic!("{case}: {:?} is gone", panel.id));
        assert!(within(panel.tiles(), next.tiles()), "{case}: tools changed in {:?}", panel.id);
        assert_eq!((panel.tile_style, panel.hide_tab), (next.tile_style, next.hide_tab), "{case}");
    }
    for zone in HeaderZone::ALL {
        assert!(within(&before.header.zones[zone.index()], &after.header.zones[zone.index()]), "{case}: title bar changed");
    }
    assert!(within(&groups(before), &groups(after)), "{case}: panels moved");
    assert_eq!((&before.floating, &before.collapsed, &before.column_stacks), (&after.floating, &after.collapsed, &after.column_stacks), "{case}");
    assert_eq!((&before.phone, &before.phone_grid, &before.bubbles, &before.bar_settings), (&after.phone, &after.phone_grid, &after.bubbles, &after.bar_settings), "{case}");
}

#[test]
fn untouched_released_workspaces_become_todays_starting_layouts() {
    for released in every_released() {
        for custom in [false, true] {
            let case = format!("{} custom {custom}", released.name());
            let mut entity = released.entity.clone();
            if custom { entity.id = new_id(); }
            entity.upgrade(released.platform);
            let (ItemContent::Workspace { baseline: saved, .. }, ItemContent::Workspace { baseline, .. }) = (&released.entity.content, &entity.content) else { panic!() };
            assert_eq!(baseline, saved, "{case}: the saved starting layout stays as evidence");
            let upgraded = layout(&entity).clone();
            upgraded.validate().unwrap();
            assert_kept(layout(&released.entity), &upgraded, &case);
            assert!(upgraded.has_tool(GALLERY), "{case}");
            let starting = EntityHead::from(entity).starting_layout(released.platform).unwrap();
            assert!(!upgraded.starting_layout_available(&starting, false), "{case}: Restore Starting Layout has nothing to restore");
            if custom && released.release == "1.0.15" { continue; }
            let today = released.preset.layout(released.platform);
            assert!(!upgraded.starting_layout_available(&today, false), "{case}: differs from today's starting layout");
            let shape = |layout: &DockLayout| {
                let resolved = layout.workspace(1440., 900., HEADER_HEIGHT, STATUS_HEIGHT);
                let groups: Vec<_> = resolved.groups.iter().map(|group| (group.active, group.bounds)).collect();
                (resolved.work_area, resolved.collapsed.len(), groups)
            };
            assert_eq!(shape(&upgraded), shape(&today), "{case}");
        }
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % count.max(1)
    }
    fn edit(&mut self, layout: &DockLayout) -> Option<DockLayout> {
        let mut next = layout.clone();
        let panel = layout.panels[self.below(layout.panels.len())].id;
        let edge = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom][self.below(4)];
        let groups = groups(layout);
        let group = groups.get(self.below(groups.len()))?.0;
        let toolbars: Vec<_> = layout.panels.iter().filter(|panel| panel.id.kind() == PanelKind::Tiles).collect();
        let toolbar = toolbars.get(self.below(toolbars.len()))?;
        let command = [CommandId::Undo, CommandId::Pen, CommandId::NewDocument, CommandId::Eraser, CommandId::Zoom][self.below(5)];
        match self.below(9) {
            0 => next.set_panel_visible(panel, !shown(layout, panel)).ok()?,
            1 => drop(next.move_panel(VIEW, panel, DockTarget::Split { group, edge }).ok()?),
            2 => drop(next.move_panel(VIEW, panel, DockTarget::Tab { group, index: None }).ok()?),
            3 => drop(next.move_panel(VIEW, panel, DockTarget::Float { position: [300., 300.] }).ok()?),
            4 => drop(next.move_panel(VIEW, panel, DockTarget::Edge { edge, outer: self.below(2) == 0 }).ok()?),
            5 => next.insert_tools(toolbar.id, None, &[ToolbarControl::Command { command }]).ok()?,
            6 => next.remove_tool(toolbar.id, toolbar.tiles().get(self.below(toolbar.tiles().len()))?.id).ok()?,
            7 => {
                let entries: Vec<_> = layout.header.entries().map(|entry| entry.id).collect();
                next.header.remove(*entries.get(self.below(entries.len()))?).ok()?;
            }
            _ => next.delete_toolbar(toolbar.id).ok()?,
        }
        next.validate().ok()?;
        Some(durable_layout(&next))
    }
}

#[test]
fn upgrading_edited_workspaces_only_adds_and_happens_once() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for released in every_released() {
        for case in 0..30 {
            let mut edited = layout(&released.entity).clone();
            for _ in 0..1 + random.below(12) {
                if let Some(next) = random.edit(&edited) { edited = next; }
            }
            for custom in [false, true] {
                let case = format!("{} custom {custom} edit {case}", released.name());
                let upgraded = released.reopened(custom, &edited);
                upgraded.validate().unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_kept(&edited, &upgraded, &case);
                assert_eq!(released.reopened(custom, &upgraded), upgraded, "{case}: reopening changes nothing");
                let mut admitted = upgraded.clone();
                admitted.retain_admitted();
                assert_eq!(admitted, upgraded, "{case}");
            }
        }
    }
}

#[test]
fn what_a_painter_removed_or_hid_stays_that_way() {
    use Platform::{Gtk, Ios};
    use WorkspacePreset::{Illustrator as Paint, Painter as Sketch, Photographer as Photo};
    let own_sliders = |layout: &mut DockLayout| {
        layout.delete_toolbar(sliders(layout)).unwrap();
        let own = layout.add_toolbar(None, "Mine", &SLIDERS).unwrap();
        layout.set_panel_visible(own, false).unwrap();
    };
    for custom in [false, true] {
        let tablet = released("1.1.0", Paint, Ios).upgraded(custom, |layout| layout.set_panel_visible(sliders(layout), false).unwrap());
        assert!(tablet.has_tool(GALLERY) && !shown(&tablet, sliders(&tablet)), "sliders hidden on a tablet");
        let redocked = released("1.1.0", Paint, Ios).upgraded(custom, |layout| {
            layout.set_panel_visible(sliders(layout), false).unwrap();
            layout.set_panel_visible(Panel::Toolbar, false).unwrap();
            layout.set_panel_visible(Panel::Toolbar, true).unwrap();
            layout.move_panel(VIEW, Panel::Toolbar, DockTarget::Edge { edge: Edge::Right, outer: true }).unwrap();
        });
        assert!(redocked.has_tool(GALLERY) && !shown(&redocked, sliders(&redocked)), "sliders hidden before the toolbar moved to another edge");
        let own = released("1.1.0", Paint, Gtk).upgraded(custom, own_sliders);
        assert!(own.has_tool(GALLERY) && !shown(&own, sliders(&own)), "the painter's own hidden slider toolbar");
        let elsewhere = released("1.1.0", Paint, Gtk).upgraded(custom, |layout| layout.set_panel_visible(sliders(layout), true).unwrap());
        assert_eq!(elsewhere.group_panels(elsewhere.panel_group(Panel::Toolbar).unwrap()).unwrap(), [Panel::Toolbar]);
        let bands = |layout: &DockLayout| layout.bands.iter().map(|band| (band.edge, band.extent)).collect::<Vec<_>>();
        let mut shown_first = layout(&released("1.1.0", Paint, Gtk).entity).clone();
        shown_first.set_panel_visible(sliders(&shown_first), true).unwrap();
        assert_eq!(bands(&elsewhere), bands(&shown_first), "sliders already shown elsewhere don't move");
        assert!(titled(&released("1.1.0", Sketch, Gtk).upgraded(custom, |layout| remove(layout, FILL)), FILL).is_none());
        assert!(!released("1.1.0", Paint, Gtk).upgraded(custom, |layout| remove(layout, DRAG)).has_tool(DRAG));
        assert!(!released("1.1.0", Paint, Gtk).upgraded(custom, |layout| remove(layout, FIGURE)).has_tool(TEXT), "Text goes beside Figure or nowhere");
        for preset in [Sketch, Paint, Photo] {
            let released = released("1.1.0", preset, Gtk);
            let mut without = released.upgraded(custom, |_| ());
            remove(&mut without, GALLERY);
            assert_eq!(released.reopened(custom, &without), without, "Gallery removed after the upgrade");
            let mut beta = serde_json::to_value(&without).unwrap();
            beta.as_object_mut().unwrap().remove("upgrades").unwrap();
            assert!(!released.reopened(custom, &serde_json::from_value(beta).unwrap()).has_tool(GALLERY), "Gallery removed in the beta");
        }
    }
    let sculpt = ToolbarControl::Command { command: CommandId::Sculpt };
    let old = released("1.0.15", Sketch, Gtk).upgraded(false, |layout| remove(layout, sculpt));
    assert!(titled(&old, FILL).is_some() && titled(&old, GALLERY).is_some() && titled(&old, sculpt).is_none());
    for (preset, control) in [(Sketch, FILL), (Paint, DRAG)] {
        let copy = released("1.0.15", preset, Gtk).upgraded(true, |_| ());
        assert!(copy.has_tool(GALLERY) && titled(&copy, control).is_none() && !copy.has_tool(DRAG), "a copy can't show whether its painter removed it");
    }
    let changed = |layout: &mut DockLayout| layout.insert_tools(Panel::Toolbar, None, &[DRAG]).unwrap();
    let unknown = released("1.1.0", Paint, Gtk);
    let mut saved = layout(&unknown.entity).clone();
    changed(&mut saved);
    assert_eq!(unknown.upgraded(true, changed), saved, "a custom workspace that no included one matches");
}

#[test]
fn damaged_layouts_still_open_as_they_were() {
    let set = |pointer: &str, value: Value| {
        let pointer = pointer.to_owned();
        Box::new(move |layout: &mut Value| {
            let (parent, field) = pointer.rsplit_once('/').unwrap();
            layout.pointer_mut(parent).unwrap()[field] = value.clone();
        }) as Box<dyn Fn(&mut Value)>
    };
    let full = Box::new(|layout: &mut Value| {
        let mut full: DockLayout = serde_json::from_value(layout.clone()).unwrap();
        while full.header.add(HeaderZone::Left, None, &[HeaderItem::Space]).is_ok() {}
        *layout = serde_json::to_value(full).unwrap();
    }) as Box<dyn Fn(&mut Value)>;
    let without = |panel: Panel| Box::new(move |layout: &mut Value| {
        let mut next: DockLayout = serde_json::from_value(layout.clone()).unwrap();
        let _ = next.delete_toolbar(panel).or_else(|_| next.set_panel_visible(panel, false));
        *layout = serde_json::to_value(next).unwrap();
    }) as Box<dyn Fn(&mut Value)>;
    let damage = [
        ("tool IDs used up", set("/next_tile_id", json!(u32::MAX))), ("group IDs used up", set("/next_id", json!(u32::MAX))),
        ("title bar IDs used up", set("/header/next_id", json!(u32::MAX - 1))), ("title bar full", full),
        ("commands missing", without(Panel::Commands)), ("tools missing", without(Panel::Toolbar)),
        ("unreadable count", set("/upgrades", json!("later"))), ("unreadable Gallery marker", set("/gallery_placed", json!({"later": 1}))),
    ];
    for released in every_released() {
        for (name, damage) in &damage {
            let mut value = serde_json::to_value(layout(&released.entity)).unwrap();
            damage(&mut value);
            let saved: DockLayout = serde_json::from_value(value).unwrap();
            let case = format!("{} {name}", released.name());
            saved.validate().unwrap_or_else(|error| panic!("{case}: {error}"));
            for custom in [false, true] {
                let opened = released.reopened(custom, &saved);
                opened.validate().unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_kept(&saved, &opened, &case);
            }
        }
        let mut later = serde_json::to_value(layout(&released.entity)).unwrap();
        later["upgrades"] = json!(99);
        let later: DockLayout = serde_json::from_value(later).unwrap();
        let mut filled = later.clone();
        filled.resolve_settings_defaults(released.preset);
        assert_eq!(released.reopened(false, &later), filled, "{}: a later build's count is kept", released.name());
    }
}

#[test]
fn keep_canvas_upright_upgrades_presets_custom_workspaces_explicit_false_and_package_round_trip() {
    use WorkspacePreset::{Illustrator as Paint, Painter as Sketch, Photographer as Photo};
    for released in every_released() {
        let expected = match released.preset {
            Sketch => false,
            Paint | Photo => true,
        };
        for custom in [false, true] {
            let mut entity = released.entity.clone();
            if custom {
                entity.id = new_id();
            }
            entity.upgrade(released.platform);
            let upgraded = layout(&entity);
            assert_eq!(
                upgraded.keep_canvas_upright,
                Some(expected),
                "{} custom={custom}",
                released.name(),
            );
            assert_eq!(upgraded.keep_canvas_upright(), expected);
        }
    }

    let paint = released("1.1.0", Paint, Platform::Android);
    let kept_false = paint.upgraded(false, |l| l.keep_canvas_upright = Some(false));
    assert_eq!(kept_false.keep_canvas_upright, Some(false), "explicit false on Paint survives upgrade");
    let custom_false = paint.upgraded(true, |l| l.keep_canvas_upright = Some(false));
    assert_eq!(custom_false.keep_canvas_upright, Some(false), "explicit false on custom Paint survives upgrade");

    let mut bad_json = serde_json::to_value(layout(&paint.entity)).unwrap();
    bad_json["keep_canvas_upright"] = json!("not-a-bool");
    let decoded: DockLayout = serde_json::from_value(bad_json).unwrap();
    assert_eq!(decoded.keep_canvas_upright, None);
    let repaired = paint.reopened(false, &decoded);
    assert_eq!(repaired.keep_canvas_upright, Some(true));

    let mut entity = paint.entity.clone();
    entity.upgrade(Platform::Android);
    let ItemContent::Workspace { history, baseline } = &mut entity.content else { panic!() };
    let mut edit = layer_ui::LayoutEdit::starting(history.layout());
    let mut toggled = history.layout().clone();
    toggled.keep_canvas_upright = Some(false);
    edit.append(&toggled, layer_ui::LayoutChange::KeepCanvasUpright);
    *history = edit.into_history();
    **baseline = Paint.layout(Platform::Android);
    let exported = export_package(&entity).unwrap();
    let imported = import_package(&exported, PackageKind::WorkspaceBackup, 100).unwrap();
    assert_eq!(layout(&imported).keep_canvas_upright, Some(false));
    let ItemContent::Workspace { history: imp_hist, baseline: imp_base } = &imported.content else { panic!() };
    assert_eq!(imp_hist.head().current.description, layer_ui::LayoutChange::KeepCanvasUpright);
    assert_eq!(imp_base.keep_canvas_upright, Some(true));
}
