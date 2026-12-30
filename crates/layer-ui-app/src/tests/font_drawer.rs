use super::*;
use crate::{FontPictureShown, FontPictureTexture, brush_library::LibraryItem, brush_settings::BrushItem, dialogs::DialogItem};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_UP};
use layer_ui::{BrushLibraryAction, MessageId, device_fonts::DeviceFace, font_files::LibraryFonts, DrawerPicker, DrawerPickerRowKey, DrawerPickerSetKey, DrawerPickerView, TextAction, fonts::FontGroup};
use layer_ui_kit::components::form::{FormPart, FormTarget};

const DESKTOP: [u32; 2] = [1280, 620];
const SMALL_PHONE: [u32; 2] = [360, 740];

struct Drawer { session: UiSession<DummyRenderer>, host: WorkspaceHost, viewport: [f32; 2], generation: u64 }

impl Drawer {
    fn open(size: [u32; 2], language: UiLanguage, words: &str) -> Self {
        let viewport = size.map(|side| side as f32);
        let phone = size == SMALL_PHONE;
        let platform = if phone { Platform::Android } else { Platform::Gtk };
        let screen = phone.then_some(layer_ui::ScreenInfo { extent: size, ppi: Some(160) });
        let mut session = UiSession::blank_on_screen(DummyRenderer::default(), size, platform, Localizer::shared(language), screen, layer_core::MemoryBudget::process()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, size).unwrap();
        for action in [TextAction::New, TextAction::Paste { text: words.into() }, TextAction::Fonts { beside: Some([600, 60, 120, 32]), layer: None }] {
            session.dispatch(UiAction::Text { action }).unwrap();
        }
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let mut drawer = Self { session, host, viewport, generation: 0 };
        drawer.show();
        drawer
    }
    fn now(&self) -> u64 { self.generation * 1_000_000_000 }
    fn show(&mut self) -> crate::BuiltScene {
        self.generation += 1;
        let snapshot = apply_host_measurements(&mut self.session, self.viewport, 1.0, self.generation);
        self.host.update_snapshot(snapshot, self.now());
        let _ = self.host.build_scene(self.viewport, 1.0, Some(false), self.now());
        self.host.build_scene(self.viewport, 1.0, Some(false), self.now() + 900_000_000)
    }
    fn view(&self) -> Arc<DrawerPickerView> {
        self.session.state().brush_settings.as_ref().and_then(|view| view.drawer_picker.clone()).filter(|picker| picker.picker == DrawerPicker::Fonts).expect("the font drawer is open")
    }
    fn act(&mut self, outcome: crate::UiEventOutcome) -> usize {
        let actions: Vec<_> = outcome.into_ui_actions().collect();
        for action in &actions { self.session.dispatch(action.clone()).unwrap(); }
        self.show();
        actions.iter().filter(|action| matches!(action, UiAction::Text { .. })).count()
    }
    fn text(&mut self, action: TextAction) { self.session.dispatch(UiAction::Text { action }).unwrap(); }
    fn named(&self, author: &str) -> accesskit::NodeId {
        self.host.build_accessibility_tree().nodes.iter().find(|(_, node)| node.author_id() == Some(author)).unwrap_or_else(|| panic!("no {author}")).0
    }
    fn phone_close(&self) -> accesskit::NodeId {
        let close = self.session.localization().text(MessageId::COMMON_CLOSE);
        self.host.build_accessibility_tree().nodes.iter().find(|(_, node)| node.label() == Some(&*close)).expect("a way to close").0
    }
    fn node(item: LibraryItem) -> accesskit::NodeId { form(BrushItem::Library(item)) }
    fn row(&self, at: usize) -> accesskit::NodeId {
        let DrawerPickerRowKey::Font { pick } = &self.view().rows[at].key else { panic!("a font") };
        Self::node(LibraryItem::FontRow(ctk::hash_key(&*pick.font)))
    }
    fn group(group: FontGroup) -> accesskit::NodeId { Self::node(LibraryItem::FontSet(group)) }
    fn bounds(&self, node: accesskit::NodeId) -> Option<ctk_scene::Rect> {
        self.host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).and_then(|(_, node)| node.bounds())
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    }
    fn label(&self, node: accesskit::NodeId) -> String {
        self.host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).and_then(|(_, node)| node.label().map(str::to_owned)).expect("a name")
    }
    fn middle(&self, node: accesskit::NodeId) -> [f32; 2] {
        let r = self.bounds(node).expect("on screen");
        [r.x + r.width * 0.5, r.y + r.height * 0.5]
    }
    fn tap(&mut self, node: accesskit::NodeId) -> usize {
        let (at, now) = (self.middle(node), self.now() + 950_000_000);
        let tapped = self.host.pointer_click(at, self.viewport, now);
        self.act(tapped)
    }
    fn press(&mut self, keysym: u32) -> usize {
        let key = KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
        let pressed = self.host.key_event(&key, self.now() + 950_000_000);
        self.act(pressed)
    }
    fn worn(&self) -> String { self.view().rows.iter().find(|row| row.item.selected).map(|row| row.item.label.to_string()).unwrap_or_default() }
}

fn form(item: BrushItem) -> accesskit::NodeId {
    crate::overlays::OverlayPart::Form(FormPart { item: DialogItem::Brush(item), target: FormTarget::Activate }).node().unwrap()
}

#[test]
fn tapping_a_font_changes_the_words_and_leaves_the_drawer_open_with_the_row_in_place() {
    let _fonts = lock_font_epoch();
    for viewport in [DESKTOP, SMALL_PHONE] {
        let mut drawer = Drawer::open(viewport, UiLanguage::English, "Boom!");
        let names: Vec<_> = drawer.view().rows.iter().map(|row| row.item.label.clone()).collect();
        for at in [1, 2] {
            assert_eq!(drawer.tap(drawer.row(at)), 1);
            assert_eq!(drawer.worn(), *names[at]);
            assert_eq!(drawer.view().rows.iter().map(|row| row.item.label.clone()).collect::<Vec<_>>(), names);
        }
        drawer.tap(Drawer::group(FontGroup::Titles));
        assert!(drawer.view().sets.iter().any(|set| set.selected && set.key == DrawerPickerSetKey::FontGroup { group: FontGroup::Titles }));
        assert_eq!(drawer.tap(drawer.row(0)), 1);
        assert_eq!(drawer.worn(), *drawer.view().rows[0].item.label);
    }
}

#[test]
fn up_and_down_in_the_font_list_wear_the_neighbour_and_keep_it_in_view() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    drawer.tap(drawer.row(0));
    let last = drawer.view().rows.len() - 1;
    for at in 1..=last {
        assert_eq!(drawer.press(KEYSYM_DOWN), 1);
        assert_eq!(drawer.worn(), *drawer.view().rows[at].item.label);
        assert_eq!(drawer.host.focused_a11y_node(), Some(drawer.row(at)));
        assert!(drawer.bounds(drawer.row(at)).is_some_and(|row| row.height > 60.), "row {at} is whole");
    }
    assert_eq!(drawer.press(KEYSYM_DOWN), 0);
    assert_eq!(drawer.press(KEYSYM_UP), 1);
    assert_eq!(drawer.worn(), *drawer.view().rows[last - 1].item.label);
}

#[test]
fn a_font_becomes_a_favorite_by_its_menu_and_by_a_swipe() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    let name = drawer.view().rows[1].item.label.to_string();
    let _ = drawer.host.secondary_click(drawer.middle(drawer.row(1)), drawer.now() + 950_000_000);
    let menu = drawer.host.active_menu_popup().expect("a right click opens the menu");
    assert_eq!(menu.items.iter().map(|item| item.label.clone()).collect::<Vec<_>>(), ["Add to Favorites"]);
    let add = menu.items[0].action.clone().unwrap();
    let _ = drawer.host.close_menu_popup();
    drawer.session.dispatch(add).unwrap();
    drawer.show();
    assert_eq!(drawer.label(drawer.row(1)), format!("{name}, favorite"));
    drawer.tap(Drawer::group(FontGroup::Recent));
    assert_eq!(*drawer.view().rows[0].item.label, name);

    let mut drawer = Drawer::open(SMALL_PHONE, UiLanguage::English, "Boom!");
    let (at, start) = (drawer.middle(drawer.row(1)), drawer.now() + 950_000_000);
    let _ = drawer.host.touch_event(1, ContactPhase::Down, at, drawer.viewport, start);
    for step in 1..=12 { let _ = drawer.host.touch_event(1, ContactPhase::Move, [at[0] - 8. * step as f32, at[1]], drawer.viewport, start + step * 16_000_000); }
    let _ = drawer.host.touch_event(1, ContactPhase::Up, [at[0] - 96., at[1]], drawer.viewport, start + 400_000_000);
    drawer.show();
    let DrawerPickerRowKey::Font { pick } = drawer.view().rows[1].key.clone() else { panic!("a font") };
    assert_eq!(drawer.tap(Drawer::node(LibraryItem::FontFavorite(ctk::hash_key(&*pick.font)))), 1);
    assert_eq!(drawer.view().rows[1].favorite, Some(true));
}

#[test]
fn no_name_is_cut_off_and_close_stays_in_reach_on_the_smallest_phone_in_any_language() {
    let mut cut = std::collections::BTreeSet::new();
    for (language, viewport) in UiLanguage::ALL.into_iter().flat_map(|language| [(language, SMALL_PHONE), (language, DESKTOP)]) {
        let _fonts = if language == UiLanguage::English { None } else { Some(lock_non_english_fonts()) };
        ctk::with_shared_measurer(|measurer| { measurer.fonts().set_locale(language.tag()); measurer.sync_fonts(); });
        let mut drawer = Drawer::open(viewport, language, "Boom! 도망쳐");
        let fonts = LibraryFonts::new(&[]);
        fonts.offer_device();
        drawer.session.know_fonts(&fonts.known());
        drawer.show();
        let groups: Vec<_> = drawer.view().sets.iter().map(|set| set.key.clone()).collect();
        for group in groups {
            if group == (DrawerPickerSetKey::FontGroup { group: FontGroup::Device }) {
                fonts.know_device(["Asa", "Komik"].iter().filter_map(|name| DeviceFace::named(name, name, "Regular", name)).collect());
                drawer.session.know_fonts(&fonts.known());
            }
            drawer.session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: group.clone() } }).unwrap();
            let built = drawer.show();
            let view = drawer.view();
            let texts: std::collections::HashSet<&str> = view.sets.iter().map(|set| &*set.label)
                .chain(view.rows.iter().flat_map(|row| std::iter::once(&*row.item.label).chain(row.location.as_deref()))).chain(view.note.as_deref()).collect();
            for command in &built.scene.display_list.commands {
                let DrawCmd::TextRun(run) = command else { continue };
                if !texts.contains(&*run.text) { continue; }
                let lines = run.max_lines.unwrap_or(1);
                let style = ctk_scene::TextStyle { font_size: run.font_size, font_weight: run.font_weight, family: run.family, wrap: run.wrap, tabular_nums: run.tabular_nums, line_height: run.line_height };
                let request = ctk_scene::TextMeasureRequest::new(&run.text, style).with_max_width((lines > 1).then_some(run.rect.width));
                let wanted = ctk::with_shared_measurer(|measurer| measurer.measure(request));
                if wanted.width > run.rect.width + 0.5 || wanted.height > run.rect.height + 0.5 { cut.insert(format!("{language:?} {viewport:?}: {} needs {wanted:?} in {:?}", run.text, run.rect)); }
            }
            assert!(viewport == DESKTOP || drawer.bounds(drawer.phone_close()).is_some_and(|close| close.x >= 0. && close.max_x() <= drawer.viewport[0] && close.y >= 0.), "{language:?} {group:?}");
        }
    }
    assert!(cut.is_empty(), "{cut:#?}");
}

#[test]
fn pictures_are_asked_for_the_rows_in_view_and_drawn_no_larger_than_they_are() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    drawer.tap(Drawer::group(FontGroup::Titles));
    let demand = drawer.show().panels.requested_font_pictures.clone();
    let view = drawer.view();
    assert_eq!(demand.sample, view.sample);
    let in_view = (0..view.rows.len()).filter(|&at| drawer.bounds(drawer.row(at)).is_some()).count();
    assert!((3..view.rows.len()).contains(&in_view) && demand.rows.len() == in_view, "{:?} asked, {in_view} in view, {} rows", demand.rows.iter().map(|(pick, _)| &pick.font).collect::<Vec<_>>(), view.rows.len());
    assert!(demand.rows.iter().all(|(_, shown)| shown.is_none()));
    let (pick, _) = demand.rows[0].clone();
    let picture = |drawer: &mut Drawer| drawer.show().scene.display_list.commands.iter().find_map(|command| match command {
        DrawCmd::Image { texture_id: 77, rect, .. } => Some(*rect),
        _ => None,
    });
    for (sample, size, shown) in [(0, [90., 36.], FontPictureShown::ReadyMade), (view.sample, [4000., 36.], FontPictureShown::Own)] {
        drawer.host.set_font_picture(ctk::hash_key(&pick), FontPictureTexture { sample, texture: 77, size });
        let rect = picture(&mut drawer).expect("the picture is drawn");
        assert!(rect.width <= size[0] && rect.height <= 36.5 && rect.width <= drawer.bounds(drawer.row(0)).unwrap().width);
        assert!((rect.width / rect.height - size[0] / size[1]).abs() < 0.1, "{rect:?}");
        assert!(drawer.show().panels.requested_font_pictures.rows.contains(&(pick.clone(), Some(shown))));
    }
}

#[test]
fn escape_leaves_the_search_before_the_drawer_and_plus_asks_for_a_font_file() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    let pressed = drawer.host.pointer_click(drawer.middle(form(BrushItem::Add)), drawer.viewport, drawer.now() + 950_000_000);
    assert!(pressed.ui_actions().any(|action| matches!(action, UiAction::Text { action: TextAction::AddFont })));
    drawer.tap(form(BrushItem::SearchToggle));
    assert!(drawer.bounds(form(BrushItem::Add)).is_none(), "the field takes the place of +");
    drawer.session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "helvetica".into() } }).unwrap();
    drawer.show();
    assert!(drawer.view().rows.iter().any(|row| row.location.as_deref() == Some("Like Helvetica")));
    drawer.press(KEYSYM_ESCAPE);
    assert!(drawer.view().search_query.is_empty());
    drawer.press(KEYSYM_ESCAPE);
    assert!(drawer.session.state().customization.drawer.is_none());
}

#[test]
fn the_font_button_opens_the_drawer_beside_itself_and_while_typing_beside_the_words() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    drawer.press(KEYSYM_ESCAPE);
    assert!(drawer.session.state().customization.drawer.is_none());
    assert!(drawer.session.state().text_typing.is_some(), "the first Escape closes the drawer only");
    for typing in [true, false] {
        if !typing {
            for action in [UiAction::Text { action: TextAction::Done }, UiAction::Invoke { command: CommandId::Text }] { drawer.session.dispatch(action).unwrap(); }
        }
        drawer.show();
        let button = drawer.host.build_accessibility_tree().nodes.iter().find(|(_, node)| node.role() == accesskit::Role::Button && node.label() == Some("Comic Neue")).map(|(id, _)| *id).expect("the font's name is a button");
        let bounds = drawer.bounds(button).unwrap();
        drawer.tap(button);
        let Some(layer_ui::DrawerAnchor::Button { bounds: [x, y, ..] }) = drawer.session.state().customization.drawer.as_ref().map(|drawer| drawer.anchor) else { panic!("the drawer opens") };
        assert_eq!((x as f32 - bounds.x).abs() < 2. && (y as f32 - bounds.y).abs() < 2., !typing, "{x} {y} {bounds:?}");
        drawer.press(KEYSYM_ESCAPE);
    }
}

#[test]
fn on_a_computer_the_drawer_leaves_the_words_in_view() {
    let _fonts = lock_font_epoch();
    for (viewport, tall) in [([1600, 1000], 700.), ([1280, 860], 600.), (DESKTOP, 400.)] {
        let mut drawer = Drawer::open(viewport, UiLanguage::English, "Boom!");
        drawer.press(KEYSYM_ESCAPE);
        let words = [viewport[0] as i32 / 6, viewport[1] as i32 / 2 - 30, 170, 60];
        drawer.session.dispatch(UiAction::Text { action: TextAction::Fonts { beside: Some(words), layer: None } }).unwrap();
        drawer.show();
        let Some(layer_ui::DrawerAnchor::Button { bounds }) = drawer.session.state().customization.drawer.as_ref().map(|drawer| drawer.anchor) else { panic!("the drawer opens") };
        let [x, y, width, height] = bounds.map(|side| side as f32);
        let list = drawer.bounds(crate::a11y::TOOL_DRAWER_NODE_ID).expect("the drawer is on screen");
        assert!(list.x >= x + width || list.max_x() <= x || list.y >= y + height || list.max_y() <= y, "{viewport:?}: {list:?} covers {bounds:?}");
        assert!(list.height >= tall, "{viewport:?}: {list:?}");
    }
}

#[test]
fn letters_go_on_into_the_words_while_a_font_has_the_focus() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom");
    drawer.tap(drawer.row(1));
    for (keysym, letter) in [(0x21, "!"), (0x20, " ")] {
        let typed = drawer.host.key_event(&KeyPress { keysym, utf8: letter.into(), modifiers: KeyModifiers::default() }, drawer.now() + 950_000_000);
        drawer.act(typed);
    }
    assert_eq!(drawer.session.state().text_typing.as_ref().map(|typing| typing.words.to_string()).as_deref(), Some("Boom! "));
}

#[test]
fn on_a_phone_the_drawer_takes_the_place_of_the_keyboard_and_the_words_stay_above_it() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open(SMALL_PHONE, UiLanguage::English, "Boom!");
    assert!(!drawer.host.ime_state().enabled && drawer.session.state().settings_bar.is_none());
    let sheet = drawer.host.resolved_layout().unwrap().phone.as_ref().unwrap().sheet_layout(false).open;
    let caret = drawer.session.state().text_typing.as_ref().unwrap().caret_rect;
    assert!(caret[1] > 0. && caret[1] + caret[3] <= sheet.y, "{caret:?} is above {sheet:?}");
    drawer.press(KEYSYM_ESCAPE);
    assert!(drawer.session.state().customization.drawer.is_none());
    assert!(drawer.host.ime_state().enabled && drawer.session.state().settings_bar.is_some(), "the keyboard and the typing bar come back");
}

#[test]
fn escape_and_back_close_what_lies_over_the_words_before_they_end_the_text() {
    use crate::{UiEventOutcome, WorkspaceHost, host::BackGesture};
    use layer_ui::{ColorEditorDialogAction, ColorSlot, CustomizationAction, HostRequestKind, PhoneAction};
    let _fonts = lock_font_epoch();
    type Open = fn(&mut Drawer);
    fn fonts(drawer: &mut Drawer) { drawer.text(TextAction::Fonts { beside: Some([600, 60, 120, 32]), layer: None }); }
    fn more(drawer: &mut Drawer) { drawer.tap(drawer.named("settings-bar-more")); }
    fn style(drawer: &mut Drawer) { more(drawer); drawer.tap(drawer.named("settings-bar-popover-text-style")); }
    fn color_editor(drawer: &mut Drawer) {
        drawer.session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
        let request = drawer.session.state().requests.iter().find(|asked| matches!(asked.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
        drawer.session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    }
    fn color_column(drawer: &mut Drawer) {
        let group = drawer.session.state().workspace.layout.panel_group(Panel::Color).unwrap();
        drawer.session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = drawer.session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        for action in [CustomizationAction::SetColumnDrawers { column, drawers: true }, CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Color }] {
            drawer.session.dispatch(UiAction::Customize { action }).unwrap();
        }
    }
    fn align(drawer: &mut Drawer) { drawer.tap(drawer.named("settings-bar-text-align")); }
    fn letters(drawer: &mut Drawer) {
        let button = drawer.named("settings-bar-text-letters");
        drawer.tap(button);
        let tree = drawer.host.build_accessibility_tree();
        let shown = tree.nodes.iter().find(|(id, _)| *id == button).map(|(_, node)| (node.label().map(str::to_owned), node.toggled()));
        assert_eq!(shown, Some((Some("Letters".into()), Some(accesskit::Toggled::True))));
    }
    fn fonts_over_letters(drawer: &mut Drawer) { letters(drawer); fonts(drawer); }
    fn phone_action(drawer: &mut Drawer, action: PhoneAction) { drawer.session.dispatch(UiAction::Phone { action }).unwrap(); }
    let desktop: [(&str, usize, Open); 8] = [
        ("nothing", 0, |_| ()), ("fonts", 1, fonts), ("menu", 1, more), ("style in the menu", 2, style),
        ("align", 1, align), ("color editor", 1, color_editor), ("letters", 1, letters), ("fonts over letters", 2, fonts_over_letters),
    ];
    let phone: [(&str, usize, Open); 7] = [
        ("nothing", 0, |_| ()), ("fonts", 1, fonts), ("app menu", 1, |drawer| phone_action(drawer, PhoneAction::Menu)),
        ("properties", 1, |drawer| drawer.text(TextAction::Properties)),
        ("color", 1, |drawer| phone_action(drawer, PhoneAction::Panel { panel: Panel::Color })), ("letters", 1, letters), ("fonts over letters", 2, fonts_over_letters),
    ];
    let escape = |host: &mut WorkspaceHost, now| host.key_event(&KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, now);
    let back = |host: &mut WorkspaceHost, now| host.handle_back_gesture(BackGesture::Committed, now);
    type Leave = fn(&mut WorkspaceHost, u64) -> UiEventOutcome;
    let ways: [(&str, Leave); 2] = [("Escape", escape), ("Back", back)];
    for (key, leave) in ways {
        let mut dragging = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
        let mut snapshot = apply_host_measurements(&mut dragging.session, dragging.viewport, 1.0, 2);
        let typing = snapshot.text_typing.as_ref().clone().map(|view| layer_ui::TextTypingView { holds_letters: true, ..view });
        Arc::make_mut(&mut snapshot).text_typing = Arc::new(typing);
        let now = dragging.now() + 950_000_000;
        dragging.host.update_snapshot(snapshot, now);
        let actions: Vec<_> = leave(&mut dragging.host, now).into_ui_actions().collect();
        assert!(matches!(actions[..], [UiAction::Text { action: TextAction::Letters { on: false } }]), "{key} lets go of the letters before the drawer closes: {actions:?}");

        let column: (&str, usize, Open) = ("color column", 1, color_column);
        let on_desktop = desktop.iter().chain((key == "Escape").then_some(&column)).map(|case| (DESKTOP, case));
        for (viewport, (name, surfaces, open)) in on_desktop.chain(phone.iter().map(|case| (SMALL_PHONE, case))) {
            let mut drawer = Drawer::open(viewport, UiLanguage::English, "Boom!");
            fonts(&mut drawer);
            drawer.show();
            open(&mut drawer);
            drawer.show();
            for closed in 0..=*surfaces {
                assert!(drawer.session.state().text_typing.is_some(), "{key}, {viewport:?}, {name}: the typing goes on after {closed}");
                let now = drawer.now() + 950_000_000;
                let left = leave(&mut drawer.host, now);
                assert!(left.consumed || key == "Escape");
                for pressed in [true, false].into_iter().filter(|_| !left.consumed) {
                    drawer.session.input(layer_ui::UiInput::Key { key: "Escape".into(), latin: None, pressed, repeat: false, modifiers: Default::default(), editing: false, divider: None }).unwrap();
                }
                drawer.act(left);
            }
            let state = drawer.session.state();
            assert!(state.text_typing.is_none(), "{key}, {viewport:?}, {name}: the last one ends the typing");
            assert!(state.customization.drawer.is_none() && state.customization.column_drawers.is_empty() && state.active_phone_sheet().is_none(), "{key}, {viewport:?}, {name}");
        }
    }

    let mut drawer = Drawer::open(DESKTOP, UiLanguage::English, "Boom!");
    let held = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
    drawer.press(KEYSYM_ESCAPE);
    let now = drawer.now() + 950_000_000;
    let held = drawer.host.key_press(&held, ctk::KeyPhase::Repeat, now);
    assert_eq!(drawer.act(held), 0, "a held Escape closes one thing");
}
