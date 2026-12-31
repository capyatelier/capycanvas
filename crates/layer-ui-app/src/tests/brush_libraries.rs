use accesskit::{Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_RETURN, KEYSYM_UP};
use layer_core::DefaultBrushPreset;
use layer_ui_kit::components::form::FormTarget;
use layer_ui::{BrushLibraryAction as A, BrushLibraryView, LibraryKey, LibraryRename, LibrarySideRow, SetKey, ToolGroup};

use crate::brush_library::LibraryItem;
use crate::panel_ctx::scroll_keys::OverlayScroll;

use super::*;

const HOLD: u64 = ctk::LONG_PRESS_NS + 50_000_000;

struct Rig { contacts: ContactRig, rocks: SetKey, waves: SetKey, coast: LibraryKey }

impl std::ops::Deref for Rig {
    type Target = ContactRig;
    fn deref(&self) -> &ContactRig { &self.contacts }
}

impl std::ops::DerefMut for Rig {
    fn deref_mut(&mut self) -> &mut ContactRig { &mut self.contacts }
}

fn library(session: &mut UiSession<DummyRenderer>, action: A) { session.dispatch(UiAction::BrushLibrary { action }).unwrap(); }

fn new_set(session: &mut UiSession<DummyRenderer>, name: &str, brush: DefaultBrushPreset) -> SetKey {
    library(session, A::NewSet { tool: layer_ui::Tool::Brush });
    let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
    library(session, A::RenameSet { set, name: name.into() });
    library(session, A::CopyBrushes { ids: [brush as u32].into(), destination: set, index: None });
    set
}

impl Rig {
    fn on(platform: Platform, viewport: [f32; 2], source: ctk::PointerSource) -> Self {
        let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Painter);
        library(&mut session, A::OpenLibrary);
        let [rocks, waves] = [("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)].map(|(name, brush)| new_set(&mut session, name, brush));
        library(&mut session, A::NewLibrary { sets: vec![rocks, waves] });
        let coast = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_library().unwrap();
        library(&mut session, A::RenameLibrary { library: coast, name: "Coast".into() });
        library(&mut session, A::ReorderLibrary { library: coast, to_index: 0 });
        session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
        session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
        library(&mut session, A::OpenLibrary);
        let mut rig = Self { contacts: ContactRig::sized(session, platform, viewport, source), rocks, waves, coast };
        rig.wait(500_000_000);
        rig.wait(500_000_000);
        rig
    }

    fn desktop(source: ctk::PointerSource) -> Self { Self::on(Platform::Gtk, ContactRig::VIEWPORT, source) }
    fn view(&self) -> &BrushLibraryView { self.snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap() }

    fn side(&self) -> Vec<String> {
        let view = self.view();
        view.rows.iter().map(|row| match *row {
            LibrarySideRow::Recent => "Recent".to_owned(),
            LibrarySideRow::Heading(index) => format!("{} {}", if view.headings[index].folded { "▸" } else { "▾" }, view.headings[index].label),
            LibrarySideRow::Set(index) => view.sets[index].label.to_string(),
        }).collect()
    }

    fn accessible(&self, item: LibraryItem) -> Option<accesskit::Node> {
        self.host.build_accessibility_tree().nodes.into_iter().find(|(id, _)| *id == library_node(item)).map(|(_, node)| node)
    }

    fn rect(&self, item: LibraryItem) -> ctk_scene::Rect { node_bounds(&self.host, library_node(item)) }
    fn center(&self, item: LibraryItem) -> [f32; 2] { let r = self.rect(item); [r.x + r.width * 0.5, r.y + r.height * 0.5] }
    fn edge(&self, item: LibraryItem, below: bool) -> [f32; 2] { let r = self.rect(item); [r.x + r.width * 0.5, if below { r.max_y() - 2.0 } else { r.y + 2.0 }] }

    fn tap(&mut self, at: [f32; 2]) -> Vec<UiAction> {
        let mut actions = self.contact(ContactPhase::Down, at);
        actions.extend(self.contact(ContactPhase::Up, at));
        self.wait(500_000_000);
        actions
    }

    fn open_menu(&mut self, at: [f32; 2]) {
        if self.source == MOUSE {
            self.now += 20_000_000;
            let out = self.contacts.host.secondary_click(at, self.contacts.now);
            self.apply(out);
        } else {
            self.contact(ContactPhase::Down, at);
            self.wait(HOLD);
            self.contact(ContactPhase::Up, at);
        }
        self.wait(500_000_000);
    }

    fn menu(&self) -> Vec<String> { self.host.active_menu_popup().map(|menu| menu.items.iter().map(|item| item.label.to_string()).filter(|label| !label.is_empty()).collect()).unwrap_or_default() }

    fn choose(&mut self, label: &str) -> Vec<UiAction> {
        let menu = self.host.active_menu_popup().expect("an open menu");
        let row = menu.items.iter().find(|item| &*item.label == label).unwrap_or_else(|| panic!("{label} in {:?}", self.menu())).rect;
        self.now += 20_000_000;
        let out = self.contacts.host.popup_pointer_click(self.host.menu_row_center(row));
        let actions = self.apply(out);
        self.wait(500_000_000);
        actions
    }

    fn key(&mut self, keysym: u32, utf8: &str, alt: bool) -> Vec<UiAction> {
        self.now += 20_000_000;
        let key = ctk::KeyPress { keysym, utf8: utf8.into(), modifiers: ctk::KeyModifiers { alt, ..Default::default() } };
        let out = self.contacts.host.key_event(&key, self.contacts.now);
        self.apply(out)
    }

    fn type_text(&mut self, text: &str) { for c in text.chars() { self.key(c as u32, &c.to_string(), false); } }

    fn perform(&mut self, node: NodeId, action: Action, data: Option<ActionData>) -> Vec<UiAction> {
        self.now += 20_000_000;
        let out = self.contacts.host.apply_accessibility_action(ActionRequest { action, target_tree: TreeId::ROOT, target_node: node, data }, self.contacts.now);
        self.apply(out)
    }

    fn drop_on(&mut self, from: LibraryItem, to: [f32; 2]) {
        let from = self.center(from);
        self.drag(from, to);
        self.contact(ContactPhase::Up, to);
        self.wait(500_000_000);
    }

    fn scroll_of(item: LibraryItem) -> ctk::ScrollAreaKey {
        if matches!(item, LibraryItem::Brush(_)) { OverlayScroll::BrushLibraryRows.key() } else { OverlayScroll::BrushLibrarySets.key() }
    }

    fn list_of(&self, item: LibraryItem) -> ctk_scene::Rect { self.host.latest_layout().scroll_bindings.get(&Self::scroll_of(item)).unwrap().viewport_rect }

    fn shows(&self, item: LibraryItem) -> bool {
        let (layout, list) = (self.host.latest_layout(), self.list_of(item));
        let part = crate::overlays::OverlayPart::Form(crate::brush_library::form_part(item, if item == LibraryItem::Rename { FormTarget::Field } else { FormTarget::Activate }));
        layout.hits.iter().any(|(row, hit)| layout.parts.with_overlay(*hit, |at| *at == part) == Some(true) && row.y >= list.y - 0.5 && row.max_y() <= list.max_y() + 0.5)
    }

    fn scroll_to(&mut self, item: LibraryItem, offset: f32) {
        self.contacts.host.sync_scroll_offset(Self::scroll_of(item), offset);
        self.wait(20_000_000);
    }

    fn step(&mut self, action: A) {
        library(&mut self.contacts.session, action);
        self.wait(500_000_000);
        self.wait(500_000_000);
    }

    fn sets_of(&self, library: LibraryKey) -> Vec<&str> {
        self.snap.brush.library_destinations.sets.iter().filter(|set| set.library == library).map(|set| &*set.label).collect()
    }
}

fn library_node(item: LibraryItem) -> NodeId {
    let target = if matches!(item, LibraryItem::Rename | LibraryItem::Search) { FormTarget::Field } else { FormTarget::Activate };
    crate::brush_library::item_node(item, target).unwrap()
}

fn builtin(group: ToolGroup) -> LibraryItem { LibraryItem::Set(SetKey::Builtin(group)) }

#[test]
fn headings_fold_with_a_click_and_the_title_picks_the_library_shown() {
    for source in [MOUSE, PEN, TOUCH] {
        let mut rig = Rig::desktop(source);
        assert_eq!(rig.side()[..6], ["Recent", "▾ Coast", "Rocks", "Waves", "▾ Capy Library", "Pencil"], "{source:?}");
        let coast = LibraryItem::Heading(rig.coast);
        let heading = rig.accessible(coast).unwrap();
        assert_eq!((heading.label(), heading.is_expanded()), (Some("Coast"), Some(true)));

        let at = rig.center(coast);
        rig.tap(at);
        assert_eq!(rig.side()[..3], ["Recent", "▸ Coast", "▾ Capy Library"], "{source:?}: a click folds");
        assert_eq!(rig.accessible(coast).unwrap().is_expanded(), Some(false));
        rig.tap(at);
        assert_eq!(rig.side()[1..4], ["▾ Coast", "Rocks", "Waves"], "{source:?}: a second click opens");

        let title = rig.center(LibraryItem::Title);
        rig.tap(title);
        assert_eq!(rig.menu(), ["All Libraries", "Coast", "Capy Library"], "{source:?}");
        rig.choose("Coast");
        assert_eq!((rig.view().eyebrow.as_ref(), rig.side()), ("Coast", vec!["Recent".to_owned(), "Rocks".into(), "Waves".into()]));
        rig.open_menu(title);
        assert_eq!(rig.menu(), ["Rename…", "Export…", "Merge into Capy Library", "Delete Library"], "{source:?}: the title has its library's menu");
        rig.choose("Merge into Capy Library");
        assert_eq!(rig.view().eyebrow.as_ref(), "Brushes");
        assert!(rig.view().headings.is_empty());
        assert!(rig.accessible(LibraryItem::Heading(LibraryKey::Main)).is_none(), "one library leaves no trace");
        rig.tap(title);
        assert!(rig.menu().is_empty(), "{source:?}: one library has no title menu");
    }
}

#[test]
fn a_library_is_renamed_where_its_name_shows() {
    let mut rig = Rig::desktop(MOUSE);
    let heading = rig.center(LibraryItem::Heading(rig.coast));
    for (name, end) in [("Sea", KEYSYM_RETURN), ("Lake", KEYSYM_ESCAPE)] {
        rig.open_menu(heading);
        rig.choose("Rename…");
        assert_eq!(rig.view().renaming, Some(LibraryRename::Library(rig.coast)));
        assert_eq!(rig.host.focused_a11y_node(), Some(library_node(LibraryItem::Rename)));
        rig.type_text(name);
        rig.key(end, "", false);
        assert!(rig.view().renaming.is_none());
        assert_eq!(rig.view().destinations.library(rig.coast).unwrap().label.as_ref(), "Sea");
    }
    rig.open_menu(heading);
    rig.choose("Rename…");
    rig.type_text("CAPY LIBRARY");
    rig.key(KEYSYM_RETURN, "", false);
    assert!(rig.view().renaming.is_some(), "a taken name keeps the field open");
    rig.key(KEYSYM_ESCAPE, "", false);

    let title = rig.center(LibraryItem::Title);
    rig.tap(title);
    rig.choose("Sea");
    rig.open_menu(title);
    rig.choose("Rename…");
    let field = rig.rect(LibraryItem::Rename);
    assert!(field.contains(title), "the name field stands where the title was: {field:?}");
    rig.type_text("Shore");
    rig.key(KEYSYM_RETURN, "", false);
    assert_eq!(rig.view().eyebrow.as_ref(), "Shore");

    rig.open_menu(title);
    rig.choose("Rename…");
    let coast = rig.coast;
    let action = rig.view().destinations.delete_library(coast);
    let out = crate::UiEventOutcome { ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::BrushLibrary { action }))], ..Default::default() };
    rig.apply(out);
    assert!(rig.view().renaming.is_none() && rig.view().headings.is_empty());
    assert_ne!(rig.host.focused_a11y_node(), Some(library_node(LibraryItem::Rename)));
}

#[test]
fn sets_brushes_and_libraries_drop_where_the_line_shows() {
    for source in [MOUSE, PEN, TOUCH] {
        let mut rig = Rig::desktop(source);
        let (coast, rocks, waves, main) = (rig.coast, rig.rocks, rig.waves, LibraryKey::Main);
        let to = rig.edge(LibraryItem::Set(waves), false);
        rig.drop_on(builtin(ToolGroup::Pencil), to);
        assert_eq!(rig.sets_of(coast), ["Rocks", "Pencil", "Waves"], "{source:?}: between the sets of another library");
        let to = rig.center(LibraryItem::Heading(coast));
        rig.drop_on(builtin(ToolGroup::Pen), to);
        assert_eq!(rig.sets_of(coast), ["Rocks", "Pencil", "Waves", "Pen"], "{source:?}: onto a heading, at the end");
        let to = rig.edge(LibraryItem::Set(rocks), true);
        rig.drop_on(LibraryItem::Set(waves), to);
        assert_eq!(rig.sets_of(coast), ["Rocks", "Waves", "Pencil", "Pen"], "{source:?}: inside a library");

        let to = rig.center(LibraryItem::Set(waves));
        let set = rig.view().active_set().unwrap();
        let brush = rig.view().brushes[1].id;
        assert_ne!(set, waves);
        rig.drop_on(LibraryItem::Brush(brush), to);
        assert_eq!(rig.view().active_set(), Some(set), "{source:?}: the list stays where it was");
        assert!(rig.view().brushes.iter().all(|row| row.id != brush), "{source:?}: the brush left its set");
        assert!(rig.snap.host.notice.as_ref().is_some_and(|notice| notice.text.contains("Waves") && !notice.actions.is_empty()), "{source:?}: a message names the set");

        let to = rig.edge(LibraryItem::Heading(coast), false);
        rig.drop_on(LibraryItem::Heading(main), to);
        assert_eq!(rig.view().destinations.libraries.iter().map(|library| library.key).collect::<Vec<_>>(), [main, coast], "{source:?}: a library moves whole");
    }
}

#[test]
fn a_folded_heading_opens_under_a_held_set_and_closes_when_nothing_landed() {
    for source in [MOUSE, PEN, TOUCH] {
        for lands in [true, false] {
            let mut rig = Rig::desktop(source);
            let coast = rig.coast;
            let heading = rig.center(LibraryItem::Heading(coast));
            rig.tap(heading);
            assert!(rig.view().headings[0].folded);
            let from = rig.center(builtin(ToolGroup::Pencil));
            rig.drag(from, heading);
            assert!(rig.view().headings[0].folded, "{source:?}: passing over a heading leaves it closed");
            rig.wait(ctk::SPRING_LOAD_NS + 1);
            assert!(!rig.view().headings[0].folded, "{source:?}: resting on it opens it");
            if lands {
                let to = rig.edge(LibraryItem::Set(rig.rocks), true);
                rig.contact(ContactPhase::Move, to);
                rig.contact(ContactPhase::Up, to);
                assert_eq!(rig.sets_of(coast), ["Rocks", "Pencil", "Waves"], "{source:?}");
            } else {
                rig.escape();
                assert_eq!(rig.sets_of(coast), ["Rocks", "Waves"], "{source:?}");
            }
            rig.wait(500_000_000);
            assert_eq!(rig.view().headings[0].folded, !lands, "{source:?} lands={lands}");
        }
    }
}

#[test]
fn keyboard_and_screen_reader_reach_what_a_drag_and_a_right_click_do() {
    let mut rig = Rig::desktop(MOUSE);
    let coast = library_node(LibraryItem::Heading(rig.coast));
    rig.perform(coast, Action::Focus, None);
    let moved = |rig: &Rig| rig.view().destinations.libraries[0].key == rig.coast;
    for (keysym, first) in [(KEYSYM_DOWN, false), (KEYSYM_UP, true), (KEYSYM_DOWN, false)] {
        rig.key(keysym, "", true);
        assert_eq!((moved(&rig), rig.host.focused_a11y_node()), (first, Some(coast)));
    }
    rig.perform(coast, Action::CustomAction, Some(ActionData::CustomAction(crate::brush_library::A11Y_MOVE_UP)));
    assert!(moved(&rig) && rig.host.focused_a11y_node() == Some(coast));
    for (action, folded) in [(Action::Collapse, true), (Action::Collapse, true), (Action::Expand, false)] {
        rig.perform(coast, action, None);
        assert_eq!(rig.view().headings[0].folded, folded, "{action:?}");
    }
    rig.key(KEYSYM_RETURN, "", false);
    assert!(rig.view().headings[0].folded, "Enter folds the focused heading");
    rig.perform(coast, Action::ShowContextMenu, None);
    assert_eq!(rig.menu()[0], "Rename…");
    rig.escape();
    let waves = LibraryItem::Set(rig.waves);
    for (item, chosen) in [(LibraryItem::Heading(rig.coast), None), (LibraryItem::Recent, None), (waves, Some(rig.waves))] {
        let row = rig.accessible(item).unwrap();
        assert!(row.supports_action(Action::Click) && row.supports_action(Action::Focus), "{item:?}");
        rig.perform(library_node(item), Action::Focus, None);
        assert_eq!(rig.host.focused_a11y_node(), Some(library_node(item)), "{item:?}");
        rig.perform(library_node(item), Action::Click, None);
        assert!(!rig.view().headings[0].folded, "{item:?}");
        if item != LibraryItem::Heading(rig.coast) { assert_eq!(rig.view().active_set(), chosen); }
    }
}

#[test]
fn a_narrow_drawer_shows_libraries_as_chips_before_their_sets() {
    for source in [MOUSE, PEN, TOUCH] {
        let mut rig = Rig::on(Platform::Gtk, [580., 800.], source);
        let coast = LibraryItem::Heading(rig.coast);
        assert!(rig.snap.brush_settings.as_ref().unwrap().narrow);
        let title = rig.center(LibraryItem::Title);
        rig.tap(title);
        rig.choose("Coast");
        assert!(rig.accessible(LibraryItem::Set(rig.rocks)).is_some());
        assert!(rig.view().headings.is_empty(), "shown alone, only its sets are chips");
        rig.tap(title);
        rig.choose("All Libraries");
        let main = LibraryItem::Heading(LibraryKey::Main);
        assert!(rig.rect(coast).max_x() <= rig.rect(LibraryItem::Set(rig.rocks)).x, "{source:?}: the chip stands before its sets");
        let at = rig.center(coast);
        rig.tap(at);
        assert!(rig.view().headings[0].folded && rig.rect(coast).max_x() <= rig.rect(main).x, "{source:?}");
        let at = rig.center(coast);
        rig.open_menu(at);
        assert_eq!(rig.menu(), ["Rename…", "Export…", "Merge into Capy Library", "Delete Library"], "{source:?}");
    }
}

#[test]
fn a_phone_folds_holds_and_moves_like_the_desktop_and_leaves_the_keyboard_down() {
    for source in [TOUCH, PEN] {
        let mut rig = Rig::on(Platform::Android, [411., 891.], source);
        let (coast, rocks) = (rig.coast, rig.rocks);
        rig.contacts.host.sync_scroll_offset(OverlayScroll::BrushLibrarySets.key(), 0.0);
        rig.wait(20_000_000);
        let heading = rig.center(LibraryItem::Heading(coast));
        rig.tap(heading);
        assert!(rig.view().headings[0].folded);
        rig.tap(heading);
        rig.open_menu(heading);
        assert_eq!(rig.menu(), ["Rename…", "Share…", "Merge into Capy Library", "Delete Library"], "{source:?}");
        rig.choose("Rename…");
        rig.type_text("Reef");
        rig.wait(20_000_000);
        assert_eq!(rig.accessible(LibraryItem::Rename).unwrap().value(), Some("Reef"), "{source:?}: letters show while they are typed");
        rig.key(KEYSYM_ESCAPE, "", false);
        rig.wait(500_000_000);
        let to = rig.edge(LibraryItem::Set(rocks), true);
        rig.drop_on(builtin(ToolGroup::Pencil), to);
        assert_eq!(rig.sets_of(coast), ["Rocks", "Pencil", "Waves"], "{source:?}");
        open_set_list(&mut rig);
        assert_ne!(rig.host.focused_a11y_node(), Some(crate::set_list::search_node()));
        assert!(!rig.host.text_input_active());
        let at = row(&rig, "Waves", Role::ListItem);
        rig.tap(at);
        assert!(rig.snap.brush.set_list.is_none());
    }
}

#[test]
fn a_set_tapped_in_the_part_a_phone_drawer_grew_by_opens_and_keeps_the_drawer() {
    for source in [TOUCH, PEN] {
        let mut rig = Rig::on(Platform::Android, [411., 891.], source);
        library(&mut rig.contacts.session, A::SelectSet { set: SetKey::Builtin(ToolGroup::Pencil) });
        rig.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
        let brush = |control: &layer_ui::ToolbarControl| *control == ContactRig::BRUSH || matches!(control, layer_ui::ToolbarControl::Command { command: CommandId::Pencil | CommandId::Brush });
        let tile = rig.session.state().effective_phone_grid().tiles.iter().find(|tile| tile.kind.control().as_ref().is_some_and(brush)).unwrap().id;
        while rig.drawer().is_none() { rig.session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Tool { tile } }).unwrap(); }
        for _ in 0..3 { rig.wait(500_000_000); }
        let low = rig.host.target_rect(TargetQuery::Drawer).unwrap();
        let grip = [low.x + low.width * 0.5, low.y + 8.0];
        rig.contact(ContactPhase::Down, grip);
        for step in 1..=8 { rig.contact(ContactPhase::Move, [grip[0], grip[1] - 40.0 * step as f32]); }
        rig.contact(ContactPhase::Up, [grip[0], grip[1] - 320.0]);
        for _ in 0..3 { rig.wait(500_000_000); }
        let set = LibraryItem::Set(rig.rocks);
        rig.scroll_to(set, 0.0);
        let at = rig.center(set);
        assert!(at[1] < low.y, "{source:?}: {at:?} was above the drawer before it grew from {low:?}");
        rig.tap(at);
        assert!(rig.drawer().is_some(), "{source:?}");
        assert_eq!(rig.view().active_set(), Some(rig.rocks), "{source:?}");
    }
}

#[test]
fn a_row_deleted_in_another_window_while_it_is_held_drops_nowhere() {
    use layer_ui::BrushLibraryOp;
    for source in [MOUSE, TOUCH] {
        for (holds_set, alone) in [(true, true), (false, true), (false, false)] {
            let mut rig = Rig::desktop(source);
            let (rocks, waves, coast) = (rig.rocks, rig.waves, rig.coast);
            if !alone { rig.step(A::CopyBrushes { ids: [DefaultBrushPreset::Pencil as u32].into(), destination: rocks, index: None }); }
            rig.step(A::SelectSet { set: rocks });
            let brushes: Vec<u32> = rig.view().brushes.iter().map(|row| row.id).collect();
            if !alone { for &id in &brushes { rig.step(A::Choose { row: layer_ui::GroupRow::Brush(id), extend: false }); } }
            let (held, gone) = if holds_set {
                (LibraryItem::Set(rocks), BrushLibraryOp::DeleteSet { set: rocks, brushes: brushes.clone() })
            } else {
                (LibraryItem::Brush(brushes[0]), BrushLibraryOp::DeleteBrush { id: brushes[0] })
            };
            let (from, over) = (rig.center(held), rig.edge(LibraryItem::Set(waves), true));
            rig.drag(from, over);
            let saved = rig.session.editing_state();
            let (mut tools, mut slots) = (saved.tools, saved.tool_slots);
            gone.apply(&mut tools, &mut slots, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
            rig.contacts.session.apply_tools_reload(tools, slots).unwrap();
            rig.contact(ContactPhase::Move, over);
            let told = |rig: &Rig| rig.snap.host.notice.as_ref().map(|notice| notice.text.to_string());
            let before = (rig.sets_of(coast).join(", "), told(&rig));
            let to = rig.edge(LibraryItem::Set(waves), true);
            rig.contact(ContactPhase::Move, to);
            rig.contact(ContactPhase::Up, to);
            rig.wait(500_000_000);
            let case = format!("{source:?} set={holds_set} alone={alone}");
            let after = (rig.sets_of(coast).join(", "), told(&rig));
            rig.step(A::SelectSet { set: waves });
            let here = rig.view().brushes.len();
            if alone { assert_eq!((here, after), (1, before), "{case}"); } else { assert_eq!((here, after.1.as_deref()), (2, Some("Moved Pencil Copy to Waves")), "{case}"); }
        }
    }
}

fn open_set_list(rig: &mut Rig) {
    let brush = rig.view().brushes[0].id;
    let at = rig.center(LibraryItem::Brush(brush));
    rig.open_menu(at);
    rig.choose("Move to Set…");
    assert!(rig.snap.brush.set_list.is_some());
}

fn row(rig: &Rig, label: &str, role: Role) -> [f32; 2] {
    let tree = A11yTree(rig.host.build_accessibility_tree());
    let row = tree.by_prefix_and_label("set-list-", label).1;
    assert_eq!(row.role(), role);
    rect_center(row.bounds().unwrap())
}

#[test]
fn a_brush_moves_to_a_set_picked_from_the_list_and_the_brush_in_use_stays() {
    for source in [MOUSE, PEN, TOUCH] {
        let mut rig = Rig::desktop(source);
        let (used, waves) = (rig.session.state().brush.preset, rig.waves);
        let brush = rig.view().brushes[0].id;
        open_set_list(&mut rig);
        let at = row(&rig, "Coast", Role::Heading);
        rig.tap(at);
        assert!(rig.snap.brush.set_list.is_some(), "{source:?}: a heading is only a heading");
        let at = row(&rig, "Pencil", Role::ListItem);
        rig.tap(at);
        assert!(rig.snap.brush.set_list.is_some(), "{source:?}: its own set can't be picked");
        let at = row(&rig, "Waves", Role::ListItem);
        rig.tap(at);
        assert!(rig.snap.brush.set_list.is_none());
        assert_eq!(rig.session.state().brush.preset, used, "{source:?}");
        library(&mut rig.contacts.session, A::SelectSet { set: waves });
        rig.wait(1);
        assert!(rig.view().brushes.iter().any(|row| row.id == brush), "{source:?}");
    }
}

#[test]
fn the_set_list_filters_steps_and_closes_from_the_keyboard() {
    let mut rig = Rig::desktop(MOUSE);
    let brush = rig.view().brushes[0].id;
    let opener = library_node(LibraryItem::Brush(brush));
    open_set_list(&mut rig);
    let shown = |rig: &Rig| rig.snap.brush.set_list.as_ref().unwrap().rows.iter().map(|row| row.label.to_string()).collect::<Vec<_>>();
    assert_eq!(shown(&rig)[0], "New Set");
    assert_eq!(rig.host.scroll_offset(OverlayScroll::SetList.key()), 0.0);
    rig.key(KEYSYM_RETURN, "", false);
    assert!(rig.snap.brush.set_list.is_some(), "Enter without a match does not pick New Set");
    rig.type_text("coas");
    assert_eq!(shown(&rig), ["New Set", "Coast", "Rocks", "Waves"]);
    rig.key(KEYSYM_DOWN, "", false);
    rig.key(KEYSYM_DOWN, "", false);
    rig.key(KEYSYM_UP, "", false);
    rig.now += 20_000_000;
    let out = rig.contacts.host.ime_event(&ImeEvent { preedit: Some("ん".into()), ..ImeEvent::default() }, rig.contacts.now);
    rig.apply(out);
    let out = rig.contacts.host.ime_event(&ImeEvent { commit: Some("ん".into()), ..ImeEvent::default() }, rig.contacts.now);
    rig.apply(out);
    assert_eq!((rig.snap.brush.set_list.as_ref().unwrap().query.as_str(), shown(&rig)), ("coasん", vec!["New Set".to_owned()]));
    rig.key(KEYSYM_ESCAPE, "", false);
    assert!(rig.snap.brush.set_list.is_none() && rig.snap.brush_settings.is_some(), "Escape closes the list, not the drawer");
    assert_eq!(rig.host.focused_a11y_node(), Some(opener));

    open_set_list(&mut rig);
    rig.type_text("rock");
    rig.key(KEYSYM_RETURN, "", false);
    assert!(rig.snap.brush.set_list.is_none());
    assert!(rig.snap.host.notice.as_ref().is_some_and(|notice| notice.text.contains("Rocks")));

    open_set_list(&mut rig);
    rig.type_text("zzzz");
    assert_eq!(shown(&rig), ["New Set"]);
    rig.key(KEYSYM_RETURN, "", false);
    assert!(rig.snap.brush.set_list.is_none());
    assert!(rig.view().renaming_set().is_some());
    rig.key(KEYSYM_ESCAPE, "", false);
    let rig_brush = rig.view().brushes[0].id;
    assert_ne!(rig_brush, brush);

    open_set_list(&mut rig);
    let rig = &mut rig.contacts;
    let list = rig.host.build_scene(rig.viewport, 1., Some(true), rig.now).scene.hit_regions.popover().expect("the list closes on a press outside").id;
    let out = rig.host.dismiss_surfaces(&[list], rig.now);
    rig.apply(out);
    assert!(rig.snap.brush.set_list.is_none() && !rig.host.dismiss_surfaces(&[list], rig.now).consumed);
}

#[test]
fn deleting_a_set_while_it_is_renamed_ends_the_field() {
    let mut rig = Rig::desktop(MOUSE);
    let at = rig.center(LibraryItem::Set(rig.rocks));
    rig.open_menu(at);
    rig.choose("Rename…");
    assert_eq!(rig.view().renaming_set(), Some(rig.rocks));
    let (rocks, brushes) = (rig.rocks, rig.snap.brush.library_destinations.set(rig.rocks).unwrap().brushes.clone());
    let out = crate::UiEventOutcome { ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::BrushLibrary { action: A::DeleteSet { set: rocks, brushes } }))], ..Default::default() };
    rig.apply(out);
    assert!(rig.view().renaming.is_none());
    assert_ne!(rig.host.focused_a11y_node(), Some(library_node(LibraryItem::Rename)));
}

const PLAIN: ctk::KeyModifiers = ctk::KeyModifiers { ctrl: false, shift: false, alt: false, logo: false, primary_modifier: ctk::PrimaryModifier::Control };
const CTRL: ctk::KeyModifiers = ctk::KeyModifiers { ctrl: true, ..PLAIN };
const SHIFT: ctk::KeyModifiers = ctk::KeyModifiers { shift: true, ..PLAIN };

impl Rig {
    fn click_with(&mut self, item: LibraryItem, modifiers: ctk::KeyModifiers) {
        let at = self.center(item);
        for phase in [ctk::PointerPhase::Down, ctk::PointerPhase::Up] {
            self.now += 20_000_000;
            let mut event = ctk::PointerEvent::from_source(self.source, phase, at, self.viewport, self.now);
            event.modifiers = modifiers;
            let out = self.host.dispatch_pointer(event);
            self.apply(out);
        }
        self.wait(500_000_000);
    }

    fn swipe(&mut self, item: LibraryItem, travel: f32) {
        let from = self.center(item);
        self.contact(ContactPhase::Down, from);
        for part in [0.5, 1.0] { self.contact(ContactPhase::Move, [from[0] + travel * part, from[1]]); }
        self.contact(ContactPhase::Up, [from[0] + travel, from[1]]);
        self.wait(500_000_000);
    }

    fn chosen_sets(&self) -> Vec<&str> { self.view().sets.iter().filter(|row| row.chosen).map(|row| &*row.label).collect() }
    fn chosen_brushes(&self) -> Vec<u32> { self.view().brushes.iter().filter(|row| row.chosen).map(|row| row.id).collect() }
    fn selected(&self, item: LibraryItem) -> bool { self.accessible(item).unwrap().is_selected() == Some(true) }
}

#[test]
fn ctrl_and_shift_choose_rows_and_a_plain_click_or_escape_lets_go() {
    let mut rig = Rig::desktop(MOUSE);
    let (rocks, waves, pencil) = (LibraryItem::Set(rig.rocks), LibraryItem::Set(rig.waves), builtin(ToolGroup::Pencil));
    rig.click_with(rocks, CTRL);
    assert_eq!(rig.chosen_sets(), ["Rocks"], "only the row picked");
    assert!(rig.selected(rocks) && !rig.selected(pencil));
    rig.click_with(waves, PLAIN);
    rig.click_with(rocks, CTRL);
    assert_eq!(rig.chosen_sets(), ["Rocks", "Waves"], "and the one clicked just before");
    rig.click_with(waves, SHIFT);
    assert_eq!(rig.chosen_sets(), ["Rocks", "Waves"], "from the row clicked last");
    let at = rig.center(waves);
    rig.open_menu(at);
    assert_eq!(rig.menu(), ["Duplicate 2 Sets", "Move 2 Sets to Library", "Tool", "Delete 2 Sets"]);
    rig.escape();
    assert_eq!(rig.chosen_sets(), ["Rocks", "Waves"], "Escape closes the menu first");
    rig.escape();
    assert_eq!((rig.view().choosing, rig.chosen_sets()), (false, vec!["Waves"]));

    rig.click_with(rocks, CTRL);
    rig.click_with(pencil, PLAIN);
    assert_eq!((rig.view().choosing, rig.chosen_sets()), (false, vec!["Pencil"]));
    rig.click_with(rocks, CTRL);
    rig.click_with(waves, PLAIN);
    assert_eq!((rig.view().choosing, rig.view().active_set()), (false, Some(rig.waves)));

    rig.click_with(pencil, PLAIN);
    let ids: Vec<u32> = rig.view().brushes.iter().map(|row| row.id).collect();
    let in_use = rig.view().brushes.iter().find(|row| row.active).unwrap().id;
    let other = LibraryItem::Brush(*ids.iter().find(|&&id| id != in_use).unwrap());
    rig.click_with(other, CTRL);
    assert_eq!((rig.chosen_brushes().len(), rig.chosen_brushes().contains(&in_use)), (1, false));
    assert!(rig.selected(other));
    rig.click_with(LibraryItem::Brush(in_use), PLAIN);
    assert!(!rig.view().choosing, "the brush in use lets go before it opens its settings");
    rig.click_with(other, CTRL);
    rig.click_with(other, PLAIN);
    assert_eq!((rig.view().choosing, LibraryItem::Brush(rig.snap.brush.brush.preset)), (false, other));
    rig.click_with(LibraryItem::Brush(in_use), CTRL);
    assert_eq!(rig.chosen_brushes().len(), 2, "the brush clicked just before");
}

#[test]
fn a_right_swipe_chooses_rows_and_one_of_them_carries_all() {
    for source in [PEN, TOUCH] {
        let mut rig = Rig::desktop(source);
        let (rocks, waves) = (LibraryItem::Set(rig.rocks), LibraryItem::Set(rig.waves));
        rig.swipe(rocks, 12.0);
        assert!(!rig.view().choosing, "{source:?}: a short pull does nothing");
        for item in [builtin(ToolGroup::Pencil), rocks, waves, builtin(ToolGroup::Pencil)] { rig.swipe(item, 90.0); }
        assert_eq!(rig.chosen_sets(), ["Rocks", "Waves"], "{source:?}: a second swipe takes a row out");
        rig.swipe(rocks, -90.0);
        assert_eq!(rig.chosen_sets(), ["Rocks", "Waves"], "{source:?}: a left swipe only shows the actions");
        let to = rig.center(LibraryItem::Heading(LibraryKey::Main));
        rig.drop_on(waves, to);
        assert!(rig.sets_of(rig.coast).is_empty(), "{source:?}: both went");
        assert_eq!(rig.sets_of(LibraryKey::Main).into_iter().rev().take(2).collect::<Vec<_>>(), ["Waves", "Rocks"], "{source:?}");
    }
}

#[test]
fn several_brushes_drop_onto_a_set_and_into_one_opened_under_them() {
    for source in [MOUSE, PEN, TOUCH] {
        for opens in [false, true] {
            let mut rig = Rig::desktop(source);
            let ids: Vec<u32> = rig.view().brushes.iter().map(|row| row.id).collect();
            let in_use = rig.view().brushes.iter().find(|row| row.active).unwrap().id;
            let others: Vec<u32> = ids.iter().copied().filter(|&id| id != in_use).take(2).collect();
            let group: Vec<u32> = ids.iter().copied().filter(|id| *id == in_use || others.contains(id)).collect();
            for &id in &group {
                if source == MOUSE { rig.click_with(LibraryItem::Brush(id), CTRL); } else { rig.swipe(LibraryItem::Brush(id), 90.0); }
            }
            assert_eq!(rig.chosen_brushes(), group, "{source:?}");
            let (from, waves) = (rig.center(LibraryItem::Brush(others[0])), LibraryItem::Set(rig.waves));
            let mut to = rig.center(waves);
            rig.drag(from, to);
            if opens {
                rig.wait(ctk::SPRING_LOAD_NS + 1);
                assert_eq!(rig.view().active_set(), Some(rig.waves), "{source:?}");
                to = rig.edge(LibraryItem::Brush(rig.view().brushes[0].id), false);
                rig.contact(ContactPhase::Move, to);
            }
            rig.contact(ContactPhase::Up, to);
            rig.wait(500_000_000);
            if !opens { rig.click_with(waves, PLAIN); }
            let now: Vec<u32> = rig.view().brushes.iter().map(|row| row.id).collect();
            let at = usize::from(!opens);
            assert_eq!((now.len(), &now[at..at + 3]), (4, &group[..]), "{source:?} opens={opens}");
        }
    }
}

#[test]
fn a_set_that_opened_under_a_held_brush_was_not_clicked() {
    let mut rig = Rig::desktop(MOUSE);
    let (from, to) = (rig.center(LibraryItem::Brush(rig.view().brushes[0].id)), rig.center(LibraryItem::Set(rig.waves)));
    rig.drag(from, to);
    rig.wait(ctk::SPRING_LOAD_NS + 1);
    rig.escape();
    rig.contact(ContactPhase::Up, to);
    rig.wait(500_000_000);
    assert_eq!(rig.view().active_set(), Some(rig.waves));
    rig.click_with(LibraryItem::Set(rig.rocks), CTRL);
    assert_eq!(rig.chosen_sets(), ["Rocks"]);
}

#[test]
fn recent_stays_above_the_list() {
    for (platform, size, source) in [(Platform::Gtk, ContactRig::VIEWPORT, MOUSE), (Platform::Android, [411., 891.], TOUCH)] {
        let mut rig = Rig::on(platform, size, source);
        for name in ["Reef", "Sand", "Fog", "Moss", "Bark", "Clay", "Rust", "Wool"] {
            new_set(&mut rig.contacts.session, name, DefaultBrushPreset::GPen);
        }
        rig.wait(500_000_000);
        let key = OverlayScroll::BrushLibrarySets.key();
        let before = rig.rect(LibraryItem::Recent);
        let list = rig.host.latest_layout().scroll_bindings.get(&key).unwrap().viewport_rect;
        assert!(before.max_y() <= list.y, "{platform:?}: {before:?} {list:?}");
        rig.contacts.host.sync_scroll_offset(key, 10_000.0);
        rig.wait(20_000_000);
        assert_eq!(rig.rect(LibraryItem::Recent), before, "{platform:?}");
        let at = rig.center(LibraryItem::Recent);
        rig.tap(at);
        assert_eq!(rig.view().source, layer_ui::LibrarySource::Recent, "{platform:?}");
    }
}

#[test]
fn recent_scrolls_with_the_sets_where_no_whole_set_fits_under_it() {
    let key = OverlayScroll::BrushLibrarySets.key();
    for (height, stays) in [(900., true), (200., true), (180., false)] {
        let rig = Rig::on(Platform::Gtk, [1200., height], MOUSE);
        let list = rig.host.latest_layout().scroll_bindings.get(&key).unwrap().viewport_rect;
        let above = rig.accessible(LibraryItem::Recent).and_then(|node| node.bounds()).is_some_and(|recent| recent.y1 <= f64::from(list.y));
        assert_eq!(above, stays, "{height}: {list:?}");
    }
}

#[test]
fn both_lists_scroll_to_what_a_step_made_or_brought_back() {
    let mut rig = Rig::on(Platform::Gtk, [1200., 460.], MOUSE);
    let added = ["Reef", "Sand", "Fog", "Moss", "Bark", "Clay"].map(|name| LibraryItem::Set(new_set(&mut rig.contacts.session, name, DefaultBrushPreset::GPen)));
    let (rocks, last) = (rig.rocks, *added.last().unwrap());
    let LibraryItem::Set(clay) = last else { unreachable!() };
    rig.wait(500_000_000);
    rig.scroll_to(last, 0.0);
    assert!(!rig.shows(last), "the list is longer than its view");

    rig.step(A::NewSet { tool: layer_ui::Tool::Brush });
    let set = rig.view().renaming_set().unwrap();
    assert!(rig.shows(LibraryItem::Rename), "a set being named");
    rig.step(A::RenameSet { set, name: "Rain".into() });

    rig.step(A::DeleteSet { set: clay, brushes: rig.snap.brush.library_destinations.sets.iter().find(|row| row.key == clay).unwrap().brushes.clone() });
    rig.step(A::SelectSet { set: rocks });
    rig.scroll_to(last, 0.0);
    rig.contacts.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Undo }).unwrap();
    rig.wait(500_000_000);
    assert!(rig.view().active_set() == Some(clay) && rig.shows(last), "a set that came back");

    rig.step(A::SelectSet { set: rocks });
    for _ in 0..8 { rig.step(A::CopyBrushes { ids: [DefaultBrushPreset::Pencil as u32].into(), destination: rocks, index: None }); }
    let copy_id = rig.view().brushes.last().unwrap().id;
    let copy = LibraryItem::Brush(copy_id);
    assert!(!rig.shows(copy), "copying brushes stays put without scrolling");
    rig.contacts.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Menu { id: copy_id, action: layer_ui::BrushMenuAction::Delete } }).unwrap();
    rig.wait(500_000_000);
    rig.contacts.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Undo }).unwrap();
    rig.wait(500_000_000);
    assert!(rig.shows(copy), "a brush that came back");
    rig.scroll_to(copy, 0.0);
    assert!(!rig.shows(copy));
}

#[test]
fn a_click_on_a_row_leaves_its_list_in_place_and_a_choice_made_elsewhere_comes_into_view() {
    for source in [MOUSE, TOUCH] {
        let mut rig = Rig::on(Platform::Gtk, [1200., 460.], source);
        rig.step(A::SelectSet { set: SetKey::Builtin(ToolGroup::Pen) });
        let brushes: Vec<u32> = rig.view().brushes.iter().map(|row| row.id).collect();
        let far = *brushes.last().unwrap();
        for (near, elsewhere, far) in [
            (LibraryItem::Brush(brushes[1]), UiAction::SelectBrush { id: far }, LibraryItem::Brush(far)),
            (LibraryItem::Set(rig.waves), UiAction::SelectLibrarySet { set: SetKey::Builtin(ToolGroup::Texture) }, builtin(ToolGroup::Texture)),
        ] {
            rig.scroll_to(near, 0.0);
            let (list, row) = (rig.list_of(near), rig.rect(near));
            let half = row.y - list.y + row.height * 0.5;
            rig.scroll_to(near, half);
            assert!(!rig.shows(near) && !rig.shows(far), "{source:?} {near:?}");
            rig.tap([row.x + row.width * 0.5, list.y + row.height * 0.25]);
            let chosen = match near { LibraryItem::Brush(id) => rig.session.state().brush.preset == id, _ => rig.view().active_set() == Some(rig.waves) };
            assert!(chosen, "{source:?} {near:?}");
            assert_eq!(rig.host.scroll_offset(Rig::scroll_of(near)), half, "{source:?} {near:?}");
            rig.contacts.session.dispatch(elsewhere).unwrap();
            rig.wait(500_000_000);
            assert!(rig.shows(far), "{source:?} {far:?}");
        }
    }
}
