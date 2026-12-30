use super::*;
use crate::{FontPictureShown, FontPictureTexture, brush_library::LibraryItem, brush_settings::BrushItem, dialogs::DialogItem};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_UP};
use layer_ui::{BrushLibraryAction, MessageId, device_fonts::DeviceFace, font_files::LibraryFonts, DrawerPicker, DrawerPickerRowKey, DrawerPickerSetKey, DrawerPickerView, TextAction, TextLayout, Typesetter, fonts::FontGroup};
use layer_ui_kit::components::form::{FormPart, FormTarget};

const DESKTOP: [u32; 2] = [1280, 620];
const SMALL_PHONE: [u32; 2] = [360, 740];

struct Drawer { session: UiSession<DummyRenderer>, host: WorkspaceHost, viewport: [f32; 2], generation: u64 }

impl Drawer {
    fn open(size: [u32; 2], language: UiLanguage, words: &str) -> Self {
        Self::open_inner(size, language, words, false, false)
    }
    fn open_with_layout(size: [u32; 2], language: UiLanguage, words: &str, tablet: bool) -> Self {
        Self::open_inner(size, language, words, true, tablet)
    }
    fn open_inner(size: [u32; 2], language: UiLanguage, words: &str, with_layout: bool, tablet: bool) -> Self {
        let viewport = size.map(|side| side as f32);
        let phone = size == SMALL_PHONE;
        let platform = if phone || tablet { Platform::Android } else { Platform::Gtk };
        let screen = (phone || tablet).then_some(layer_ui::ScreenInfo { extent: size, ppi: Some(160) });
        let mut session = UiSession::blank_on_screen(DummyRenderer::default(), size, platform, Localizer::shared(language), screen, layer_core::MemoryBudget::process()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, size).unwrap();
        if with_layout {
            let layout: Arc<dyn TextLayout> = Arc::new(Typesetter::new(Arc::new(LibraryFonts::new(&[]))));
            session.install_text_layout(&layout);
        }
        for action in [TextAction::New, TextAction::Paste { text: words.into() }, TextAction::Fonts { beside: Some([600, 60, 120, 32]), layer: None }] {
            session.dispatch(UiAction::Text { action }).unwrap();
        }
        while let Some(job) = session.take_text_layout() {
            let _ = session.finish_text_layout(job.run());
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
        let Some(layer_ui::DrawerAnchor::Button { bounds: [x, y, ..], .. }) = drawer.session.state().customization.drawer.as_ref().map(|drawer| drawer.anchor) else { panic!("the drawer opens") };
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
        let Some(layer_ui::DrawerAnchor::Button { bounds, .. }) = drawer.session.state().customization.drawer.as_ref().map(|drawer| drawer.anchor) else { panic!("the drawer opens") };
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
        ("settings", 1, more),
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

#[test]
fn phone_text_settings_sheet_replaces_keyboard_restores_on_word_tap_and_reaches_every_row_at_360x740() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open_with_layout(SMALL_PHONE, UiLanguage::English, "Hello world", false);
    drawer.press(KEYSYM_ESCAPE);
    assert!(drawer.session.state().text_typing.is_some());
    assert!(drawer.host.ime_state().enabled, "keyboard active while typing on phone");

    let more_node = drawer.named("settings-bar-more");
    assert!(drawer.bounds(more_node).is_some(), "three dots replace Aa on phone typing bar");
    drawer.tap(more_node);
    assert_eq!(
        drawer.session.state().active_phone_sheet(),
        Some(layer_ui::PhoneSheetKind::Bar { slot: layer_ui::CanvasBarSlot::Settings }),
        "tapping ... opens SettingsBar phone sheet"
    );
    assert!(!drawer.host.ime_state().enabled, "phone text settings sheet replaces the on-screen keyboard");

    let bar = drawer.session.state().settings_bar.clone().expect("typing bar");
    let applicable: Vec<String> = bar.entries.iter().filter(|e| e.item.is_some()).map(|e| e.id.clone()).collect();
    assert!(applicable.len() >= 15, "applicable text controls appear in phone sheet: {applicable:?}");
    for omitted in ["text_leading", "text_pair_kerning", "text_last_line", "text_reading_side"] {
        assert!(!applicable.iter().any(|id| id == omitted), "inapplicable '{omitted}' omitted on phone");
    }

    let first_eye = format!("settings-bar-eye-{}", applicable[0]);
    let last_eye = format!("settings-bar-eye-{}", applicable.last().unwrap());
    assert!(drawer.bounds(drawer.named(&first_eye)).is_some(), "first row mounted");
    let sheet_bounds = drawer.host.resolved_layout().unwrap().phone.as_ref().unwrap().sheet_layout(false).open;
    let mid = [sheet_bounds.x + sheet_bounds.width * 0.5, sheet_bounds.y + sheet_bounds.height * 0.5];
    let mut reached_last = false;
    for _ in 0..30 {
        if let Some(b) = drawer.bounds(drawer.named(&last_eye))
            && b.y >= sheet_bounds.y && b.max_y() <= sheet_bounds.y + sheet_bounds.height + 1.0
        {
            reached_last = true;
            break;
        }
        let now = drawer.now() + 950_000_000;
        let _ = drawer.host.scroll_event(mid, [0.0, 120.0], now);
        drawer.show();
    }
    assert!(reached_last, "last row '{last_eye}' must be reachable by scrolling at 360x740");

    let caret_rect = drawer.session.state().text_typing.as_ref().unwrap().caret_rect;
    let word_spot = [(caret_rect[0] - 60.0).max(24.0), (caret_rect[1] + caret_rect[3] * 0.5).min(sheet_bounds.y - 24.0)];
    let built_sheet = drawer.show();
    let dismissal = built_sheet.scene.hit_regions.canvas_plan().expect("sheet content dismissal").clone();
    assert!(!built_sheet.scene.hit_regions.opaque_at(word_spot), "word tap lies outside phone sheet");
    assert!(!dismissal.touch.blocks_canvas && !dismissal.mouse.blocks_canvas && !dismissal.pen.blocks_canvas, "KeepClear phone sheet passes outside tap through to words");
    let now = drawer.now() + 960_000_000;
    let down_ev = ctk::PointerEvent::from_source(ctk::PointerSource::Touch { id: 7 }, ctk::PointerPhase::Down, word_spot, drawer.viewport, now + 10_000_000)
        .with_device_ns(now + 10_000_000);
    assert!(!drawer.host.dispatch_pointer(down_ev).consumed, "word touch down passes through host");
    let down_reply = drawer.session.input(layer_ui::UiInput::Pointer {
        id: 7, phase: layer_ui::ContactPhase::Down, kind: layer_ui::PointerKind::Touch,
        button: layer_ui::PointerButton::Primary, position: word_spot, time_ns: now + 10_000_000,
    }).unwrap();
    assert!(down_reply.paint, "word touch down is admitted to canvas text input while KeepClear phone sheet is open");
    let dismiss = drawer.host.dismiss_surfaces(&dismissal.touch.surface_up, now + 30_000_000);
    drawer.act(dismiss);
    let up_reply = drawer.session.input(layer_ui::UiInput::Pointer {
        id: 7, phase: layer_ui::ContactPhase::Up, kind: layer_ui::PointerKind::Touch,
        button: layer_ui::PointerButton::Primary, position: word_spot, time_ns: now + 30_000_000,
    }).unwrap();
    assert!(up_reply.paint, "word touch up completes canvas text contact");
    drawer.show();
    assert_eq!(drawer.session.state().active_phone_sheet(), None, "tapping words dismisses phone sheet");
    assert!(drawer.session.state().text_typing.is_some(), "typing stays open after sheet dismissal");
    assert!(drawer.host.ime_state().enabled, "on-screen keyboard returns when sheet closes");

    drawer.session.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    drawer.session.dispatch(UiAction::Invoke { command: CommandId::DrawingBrush }).unwrap();
    drawer.session.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    drawer.show();
    drawer.tap(drawer.named("settings-bar-more"));
    let tool_dismissal = drawer.show().scene.hit_regions.canvas_plan().expect("tool sheet dismissal").clone();
    assert!(tool_dismissal.touch.blocks_canvas && tool_dismissal.mouse.blocks_canvas && tool_dismissal.pen.blocks_canvas, "ordinary tool phone sheet still consumes outside taps");
}

#[test]
fn typing_drawer_height_is_capped_at_half_free_canvas_and_six_rows_on_desktop_and_tablet() {
    let _fonts = lock_font_epoch();
    let measure_drawer = |size: [u32; 2], keyboard: f32, tablet: bool| -> (ctk_scene::Rect, ctk_scene::Rect, usize) {
        let mut drawer = Drawer::open_with_layout(size, UiLanguage::English, "Hello", tablet);
        drawer.press(KEYSYM_ESCAPE);
        if keyboard > 0.0 {
            drawer.session.dispatch(UiAction::Phone {
                action: layer_ui::PhoneAction::Metrics {
                    native: size.map(|v| v as f32),
                    native_counts: [0, 0],
                    insets: [0.; 4],
                    corners: [0.; 4],
                    safe_area: [0.; 4],
                    gesture_insets: [0.; 4],
                    bars_visible: false,
                    status_bar_top: 0.,
                    movable: false,
                    keyboard,
                },
            }).unwrap();
            drawer.show();
        }
        drawer.tap(drawer.named("settings-bar-more"));
        let bar = drawer.bounds(drawer.named("settings-bar")).expect("typing bar bounds");
        let rows = drawer.session.state().settings_bar.as_ref().unwrap().entries.iter().filter(|e| e.item.is_some()).count();
        let built = drawer.show();
        let pop = built.chrome.as_ref()
            .and_then(|(_, facts, _)| facts.settings_bar_popover)
            .map(layer_ui_kit::bounds_to_rect)
            .or(drawer.host.latest_layout().settings_bar_popover)
            .expect("typing drawer bounds");
        (bar, pop, rows)
    };

    let (desk_bar, desk_pop, desk_rows) = measure_drawer([1280, 820], 0.0, false);
    assert!(desk_rows >= 20, "desktop drawer has all text rows ({desk_rows})");
    assert!(desk_pop.max_y() <= desk_bar.y + 1.0, "desktop drawer {desk_pop:?} clears typing bar {desk_bar:?}");
    assert!(desk_pop.height <= 420.0 && desk_pop.height >= 280.0, "desktop drawer height (~half free canvas): {desk_pop:?}");

    let (tab_bar, tab_pop, tab_rows) = measure_drawer([1000, 700], 280.0, true);
    assert!(tab_rows >= 20, "tablet drawer has all text rows ({tab_rows})");
    assert!(tab_pop.max_y() <= tab_bar.y + 1.0, "tablet drawer {tab_pop:?} clears typing bar {tab_bar:?}");
    assert!(tab_pop.height >= 260.0 && tab_pop.height <= 360.0, "tablet drawer keeps ~6 rows above bar/keyboard: {tab_pop:?}");
    assert!(tab_pop.x >= 350.0, "tablet leaves clear canvas beside drawer: {tab_pop:?}");

    let mut drawer = Drawer::open_with_layout([1280, 820], UiLanguage::English, "Hello", false);
    drawer.press(KEYSYM_ESCAPE);
    drawer.tap(drawer.named("settings-bar-more"));
    let first_pop = drawer.host.latest_layout().settings_bar_popover.expect("popover bounds");
    let (_, cached_builds) = crate::tests::capture_mounted_builds(|| drawer.show());
    assert!(!cached_builds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)));
    assert_eq!(drawer.host.latest_layout().settings_bar_popover, Some(first_pop));

    let mut merged = crate::panel_ctx::PanelRenderOutput::default();
    merged.merge_from(
        &crate::panel_ctx::PanelRenderOutput { settings_bar_popover: Some(first_pop), ..Default::default() },
        [40.0, -24.0],
        None,
    );
    assert_eq!(merged.settings_bar_popover, Some(first_pop.translate(40.0, -24.0)));

    drawer.session.dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetSettingsBarPosition { position: layer_ui::SettingsBarPosition::BottomRight },
    }).unwrap();
    drawer.generation += 1;
    let t0 = drawer.now();
    let snap = apply_host_measurements(&mut drawer.session, drawer.viewport, 1.0, drawer.generation);
    drawer.host.update_snapshot(snap, t0);
    let _ = drawer.host.build_scene(drawer.viewport, 1.0, Some(false), t0);
    let pop_mid = drawer.host.latest_layout().settings_bar_popover.expect("popover during settle");
    let (_, builds_after) = crate::tests::capture_mounted_builds(|| {
        drawer.host.build_scene(drawer.viewport, 1.0, Some(false), t0 + 48_000_000)
    });
    assert!(!builds_after.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)));
    let pop_later = drawer.host.latest_layout().settings_bar_popover.expect("translated popover bounds");
    assert!((pop_later.x - pop_mid.x).abs() > 1.0 && (pop_later.width - pop_mid.width).abs() < 0.01 && (pop_later.height - pop_mid.height).abs() < 0.01);

    drawer.press(KEYSYM_ESCAPE);
    assert_eq!(drawer.host.latest_layout().settings_bar_popover, None, "popover bounds clear on close");

    drawer.session.dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetSettingsBarPosition { position: layer_ui::SettingsBarPosition::TopCenter },
    }).unwrap();
    drawer.show();
    drawer.tap(drawer.named("settings-bar-more"));
    let top_bar = drawer.bounds(drawer.named("settings-bar")).expect("top bar bounds");
    let top_pop = drawer.host.latest_layout().settings_bar_popover.expect("top popover bounds");
    assert!(top_pop.y >= top_bar.max_y() - 1.0, "top drawer {top_pop:?} opens below top bar {top_bar:?}");
}

#[test]
fn keep_clear_drawer_lets_finger_pen_mouse_and_two_finger_gestures_work_on_canvas() {
    let _fonts = lock_font_epoch();
    let mut drawer = Drawer::open_with_layout([1280, 820], UiLanguage::English, "Middle words", false);
    drawer.press(KEYSYM_ESCAPE);
    drawer.session.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    drawer.session.dispatch(UiAction::Text { action: TextAction::Look { look: layer_ui::TextLook::Size(64.0) } }).unwrap();
    drawer.session.dispatch(UiAction::Text { action: TextAction::Step { to: layer_ui::TextMove::End, span: layer_ui::TextSpan::All, extend: false } }).unwrap();
    drawer.session.dispatch(UiAction::Text { action: TextAction::Letters { on: true } }).unwrap();
    while let Some(job) = drawer.session.take_text_layout() { let _ = drawer.session.finish_text_layout(job.run()); }
    drawer.show();
    drawer.tap(drawer.named("settings-bar-more"));
    let built = drawer.show();
    if let Some((event, facts, viewport)) = built.chrome {
        assert!(!facts.popup_open, "KeepClear drawer reports popup_open = false");
        let _ = drawer.session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap();
    } else {
        let _ = drawer.session.input(layer_ui::UiInput::Chrome {
            event: layer_ui::ChromeEvent::Refresh,
            facts: layer_ui::ChromeFacts { popup_open: drawer.host.popup_open(), settings_bar_popover: drawer.host.latest_layout().settings_bar_popover.map(layer_ui_kit::rect_to_bounds), ..Default::default() },
            viewport: drawer.viewport,
        }).unwrap();
    }
    assert!(!drawer.host.popup_open(), "KeepClear drawer does not block canvas");
    assert!(!built.scene.hit_regions.has_active_popup(&[]), "KeepClear drawer registers surface-only without transient catcher");
    assert!(drawer.host.latest_layout().settings_bar_popover.is_some());
    drawer.host.set_canvas_cursor_hint(ctk_scene::CursorIcon::Text);
    assert_eq!(drawer.host.desired_cursor(), ctk_scene::CursorIcon::Text);

    let caret_r = drawer.session.state().text_typing.as_ref().unwrap().caret_rect;
    let y = caret_r[1] + caret_r[3] * 0.5;
    let start_x = caret_r[0];
    let mut clock = drawer.now() + 2_000_000_000;
    for (idx, (kind, src)) in [
        (layer_ui::PointerKind::Touch, ctk::PointerSource::Touch { id: 11 }),
        (layer_ui::PointerKind::Pen, ctk::PointerSource::Pen { tool_id: 1 }),
        (layer_ui::PointerKind::Mouse, ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }),
    ].into_iter().enumerate() {
        let from = [start_x - idx as f32 * 2.0, y];
        let to = [from[0] - 12.0, y];
        let steps = [
            (ctk::PointerPhase::Down, layer_ui::ContactPhase::Down, from),
            (ctk::PointerPhase::Move, layer_ui::ContactPhase::Move, [(from[0] + to[0]) * 0.5, y]),
            (ctk::PointerPhase::Move, layer_ui::ContactPhase::Move, to),
            (ctk::PointerPhase::Up, layer_ui::ContactPhase::Up, to),
        ];
        for (hp, sp, pos) in steps {
            clock += 16_000_000;
            let ev = ctk::PointerEvent::from_source(src, hp, pos, drawer.viewport, clock).with_device_ns(clock);
            let out = drawer.host.dispatch_pointer(ev);
            assert!(!out.consumed, "{kind:?} on canvas must not be swallowed while KeepClear drawer is open");
            let reply = drawer.session.input(layer_ui::UiInput::Pointer {
                id: 100 + idx as u64, phase: sp, kind, button: layer_ui::PointerButton::Primary, position: pos, time_ns: clock,
            }).unwrap();
            assert!(reply.paint, "{kind:?} {sp:?} must be admitted to canvas text input while KeepClear drawer stays open");
        }
        assert!(drawer.host.latest_layout().settings_bar_popover.is_some(), "{kind:?} keeps drawer open");
    }

    let cam_before = drawer.session.state().camera.clone();
    let p1 = [240.0, 220.0];
    let p2 = [360.0, 220.0];
    for &(id, phase, pos) in &[
        (201, layer_ui::ContactPhase::Down, p1), (202, layer_ui::ContactPhase::Down, p2),
        (201, layer_ui::ContactPhase::Move, [p1[0] + 60.0, p1[1] + 40.0]), (202, layer_ui::ContactPhase::Move, [p2[0] + 60.0, p2[1] + 40.0]),
        (201, layer_ui::ContactPhase::Up, [p1[0] + 60.0, p1[1] + 40.0]), (202, layer_ui::ContactPhase::Up, [p2[0] + 60.0, p2[1] + 40.0]),
    ] {
        clock += 16_000_000;
        let _ = drawer.session.input(layer_ui::UiInput::Pointer {
            id, phase, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: pos, time_ns: clock,
        }).unwrap();
    }
    let after_pan = drawer.session.state().camera.translation;
    assert_ne!(after_pan, cam_before.translation, "two-finger pan works while KeepClear drawer is open");
    let zoom_before = drawer.session.state().camera.zoom;
    for &(id, phase, pos) in &[
        (203, layer_ui::ContactPhase::Down, [260.0, 220.0]), (204, layer_ui::ContactPhase::Down, [340.0, 220.0]),
        (203, layer_ui::ContactPhase::Move, [180.0, 220.0]), (204, layer_ui::ContactPhase::Move, [420.0, 220.0]),
        (203, layer_ui::ContactPhase::Up, [180.0, 220.0]), (204, layer_ui::ContactPhase::Up, [420.0, 220.0]),
    ] {
        clock += 16_000_000;
        let _ = drawer.session.input(layer_ui::UiInput::Pointer {
            id, phase, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: pos, time_ns: clock,
        }).unwrap();
    }
    assert!(drawer.session.state().camera.zoom > zoom_before * 1.1, "two-finger pinch zooms while KeepClear drawer is open");
    assert!(drawer.host.latest_layout().settings_bar_popover.is_some());

    drawer.session.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    drawer.show();
    assert_eq!(drawer.host.latest_layout().settings_bar_popover, None, "Done closes KeepClear drawer");

    let sketch = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
    drawer.session.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout: sketch, ..Default::default() }),
    }).unwrap();
    drawer.session.dispatch(UiAction::Invoke { command: CommandId::DrawingBrush }).unwrap();
    drawer.show();
    drawer.tap(drawer.named("settings-bar-more"));
    let ordinary = drawer.show();
    assert!(drawer.host.popup_open(), "ordinary tool drawer stays transient and blocking");
    assert!(ordinary.scene.hit_regions.has_active_popup(&[]), "ordinary tool drawer keeps transient catcher");
}

#[test]
fn selection_bar_opts_in_to_shared_drawer_alongside_settings_bar_on_desktop_and_phone() {
    let _fonts = lock_font_epoch();
    let opt_in_selection = |session: &mut UiSession<DummyRenderer>, snap: &mut Arc<layer_ui::UiSnapshot>| {
        let Some(base) = snap.canvas_bar.as_ref().as_ref().cloned() else { return };
        let key = "filter/selection";
        let saved = session.state().workspace.layout.bar_settings.get(key).map(Vec::as_slice);
        let mut raw_items: Vec<(String, layer_ui::CanvasBarItem, bool)> = Vec::new();
        for (idx, mut item) in base.items.iter().cloned().enumerate() {
            let id = item.menu.map_or_else(|| format!("sel-{idx}"), |m| m.id().to_owned());
            item.setting = Some(layer_ui::CanvasBarSetting {
                id: id.clone(), face: layer_ui::CanvasBarFace::Action, row: layer_ui::CanvasBarRow::Bottom, dot_roles: Vec::new(),
            });
            let visible = item.menu != Some(layer_ui::CanvasBarMenu::Mask);
            raw_items.push((id, item, visible));
        }
        let defaults: Vec<(&str, bool)> = raw_items.iter().map(|(id, _, vis)| (id.as_str(), *vis)).collect();
        let resolved = layer_ui::resolve_bar_entries(saved, &defaults);
        let entries: Vec<_> = resolved.into_iter().map(|entry| {
            let item = raw_items.iter().find(|(id, _, _)| *id == entry.id).map(|(_, it, _)| it.clone());
            layer_ui::SettingsBarEntry { id: entry.id, visible: entry.visible, item, reset: None }
        }).collect();
        let items: Vec<_> = entries.iter().filter(|e| e.visible).filter_map(|e| e.item.clone()).collect();
        let mut sel = layer_ui::CanvasBarView {
            key: Some(key.into()),
            mode: layer_ui::BarMode::KeepClear,
            items,
            entries,
            resettable: saved.is_some(),
            anchor: Some([180.0, 180.0, 520.0, 380.0]),
            ..base
        };
        if sel.label.is_none() { sel.label = Some("Selection".into()); }
        Arc::make_mut(snap).canvas_bar = Arc::new(Some(sel));
    };

    for (size, platform, is_phone) in [([1280u32, 820], Platform::Gtk, false), (SMALL_PHONE, Platform::Android, true)] {
        let viewport = size.map(|v| v as f32);
        let screen = is_phone.then_some(layer_ui::ScreenInfo { extent: size, ppi: Some(160) });
        let mut session = UiSession::blank_on_screen(DummyRenderer::default(), size, platform, Localizer::shared(UiLanguage::English), screen, layer_core::MemoryBudget::process()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, size).unwrap();
        if !is_phone {
            let sketch = layer_ui::WorkspacePreset::Painter.layout(platform);
            session.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(layer_ui::WorkspaceState { layout: sketch, ..Default::default() }),
            }).unwrap();
        }
        session.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
        if is_phone {
            session.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
        }
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let mut rev = 0u64;
        let show = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, rev: &mut u64, with_sel: bool, phone_sheet: Option<layer_ui::CanvasBarSlot>| {
            *rev += 1;
            let now = *rev * 1_000_000_000;
            let mut snap = apply_host_measurements(session, viewport, 1.0, *rev);
            if with_sel && session.canvas_bar_presentation().is_some_and(|p| p.layout.is_none()) {
                let theme = layer_ui_kit::CapyTheme::light_default();
                for _ in 0..3 {
                    if let Some(bar) = session.state().settings_bar.as_ref() {
                        let measure = layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, session.localization());
                        let _ = session.dispatch(UiAction::MeasureCanvasBar { measure });
                    }
                    if let Some(shown) = session.canvas_bar_presentation().copied() {
                        let _ = session.dispatch(UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold });
                    }
                    if let Some(bar) = session.state().canvas_bar.as_ref() {
                        let measure = layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, session.localization());
                        let _ = session.dispatch(UiAction::MeasureCanvasBar { measure });
                    }
                }
                *rev += 1;
                snap = apply_host_measurements(session, viewport, 1.0, *rev);
            }
            if with_sel {
                opt_in_selection(session, &mut snap);
                let s = Arc::make_mut(&mut snap);
                if let Some(sel) = s.canvas_bar.as_ref().as_ref()
                    && let Some(p) = &mut Arc::make_mut(&mut s.workspace_update).canvas_bar
                    && let Some(layout) = &mut p.layout
                {
                    layout.items = layout.items.min(sel.items.len());
                }
            }
            if let Some(slot) = phone_sheet {
                let s = Arc::make_mut(&mut snap);
                let kind = layer_ui::PhoneSheetKind::Bar { slot };
                s.active_phone_sheet = Some(kind);
                Arc::make_mut(&mut s.layout).phone.sheet = Some(kind);
                let preset = if s.bar_view(slot).is_some_and(|b| b.mode.is_keep_clear()) {
                    layer_ui::SurfacePreset::Passes
                } else {
                    layer_ui::SurfacePreset::BlocksAll
                };
                let mut open = s.open_surfaces.to_vec();
                open.retain(|e| !matches!(e.kind, layer_ui::SurfaceKind::PhoneBarSheet { .. }));
                open.push(layer_ui::OpenSurface {
                    entry: layer_ui::SurfaceEntry::new(layer_ui::SurfaceId::session(*rev + 100), preset)
                        .with_steered_by(layer_ui::SteerKeys::two(
                            layer_ui::steer_phone_bar(),
                            layer_ui::steer_bar_strip(slot),
                        )),
                    kind: layer_ui::SurfaceKind::PhoneBarSheet { slot, serial: s.layout.phone.sheet_serial },
                });
                s.open_surfaces = Arc::from(open);
            }
            host.update_snapshot(snap, now);
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
            host.build_scene(viewport, 1.0, Some(false), now + 900_000_000)
        };
        let named = |host: &WorkspaceHost, author: &str| {
            host.build_accessibility_tree().nodes.iter().find(|(_, n)| n.author_id() == Some(author))
                .unwrap_or_else(|| panic!("no {author} (phone={is_phone})")).0
        };
        let center_of = |host: &WorkspaceHost, author: &str| {
            let tree = host.build_accessibility_tree();
            let (_, n) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author))
                .unwrap_or_else(|| panic!("no {author} (phone={is_phone})"));
            let b = n.bounds().unwrap_or_else(|| panic!("no bounds for {author} (phone={is_phone})"));
            [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
        };

        let _ = show(&mut session, &mut host, &mut rev, true, None);
        let more_pos = center_of(&host, "canvas-bar-more");
        let open_out = host.pointer_click(more_pos, viewport, rev * 1_000_000_000 + 950_000_000);
        let phone_slot = is_phone.then_some(layer_ui::CanvasBarSlot::Command);
        if is_phone {
            let acts: Vec<_> = open_out.into_ui_actions().collect();
            assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::SettingsBar { context: Some(c), .. } } if c.kind == layer_ui::CanvasBarKind::Selection)), "phone canvas-bar-more emitted {acts:?}");
        }
        let open_built = show(&mut session, &mut host, &mut rev, true, phone_slot);
        if is_phone {
            assert!(!host.build_accessibility_tree().nodes.iter().any(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("phone-sheet-try-"))), "KeepClear phone sheet omits filter trial footer");
            let d = open_built.scene.hit_regions.canvas_plan().expect("phone selection dismissal");
            assert!(!d.touch.blocks_canvas && !d.mouse.blocks_canvas && !d.pen.blocks_canvas, "Selection KeepClear phone sheet passes canvas contact through");
        } else {
            assert!(host.latest_layout().settings_bar_popover.is_some(), "Selection More opens shared drawer");
            assert!(!host.popup_open(), "Selection KeepClear drawer leaves canvas open");
        }

        let copy_pos = center_of(&host, "settings-bar-popover-copy");
        let _ = host.pointer_click(copy_pos, viewport, rev * 1_000_000_000 + 950_000_000);
        let _ = show(&mut session, &mut host, &mut rev, true, phone_slot);
        assert!(host.active_menu_popup().is_some(), "named menu Copy opens submenu instead of executing single action (phone={is_phone})");
        let esc = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        let _ = host.key_event(&esc, rev * 1_000_000_000 + 960_000_000);
        let _ = show(&mut session, &mut host, &mut rev, true, phone_slot);
        assert!(host.active_menu_popup().is_none(), "Escape closes submenu (phone={is_phone})");

        let eye_pos = center_of(&host, "settings-bar-eye-mask");
        let pin_actions: Vec<_> = host.pointer_click(eye_pos, viewport, rev * 1_000_000_000 + 970_000_000).into_ui_actions().collect();
        assert!(pin_actions.iter().any(|a| matches!(a, UiAction::Customize { action: layer_ui::CustomizationAction::SetBarSettings { key, .. } } if key == "filter/selection")));
        for a in pin_actions { session.dispatch(a).unwrap(); }
        let _ = show(&mut session, &mut host, &mut rev, true, phone_slot);

        let grip_node = named(&host, "settings-bar-grip-copy");
        let a11y_out = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::CustomAction,
            target_tree: accesskit::TreeId::ROOT,
            target_node: grip_node,
            data: Some(accesskit::ActionData::CustomAction(crate::panels::tool_settings::BAR_A11Y_MOVE_DOWN)),
        }, rev * 1_000_000_000 + 980_000_000);
        let reorder_actions: Vec<_> = a11y_out.into_ui_actions().collect();
        assert!(reorder_actions.iter().any(|a| matches!(a, UiAction::Customize { action: layer_ui::CustomizationAction::SetBarSettings { key, .. } } if key == "filter/selection")));
        for a in reorder_actions { session.dispatch(a).unwrap(); }
        let _ = show(&mut session, &mut host, &mut rev, true, phone_slot);

        let reset_pos = center_of(&host, "settings-bar-reset");
        let reset_actions: Vec<_> = host.pointer_click(reset_pos, viewport, rev * 1_000_000_000 + 990_000_000).into_ui_actions().collect();
        assert!(reset_actions.iter().any(|a| matches!(a, UiAction::Customize { action: layer_ui::CustomizationAction::ResetBarSettings { key } } if key == "filter/selection")));
        for a in reset_actions { session.dispatch(a).unwrap(); }
        let _ = show(&mut session, &mut host, &mut rev, true, phone_slot);

        let work = host.resolved_layout().unwrap().work_area;
        let pop = host.latest_layout().settings_bar_popover;
        let canvas_pt = if pop.is_some_and(|p| p.contains([work.x + 24.0, work.y + 24.0])) {
            [work.x + work.width - 24.0, work.y + 24.0]
        } else {
            [work.x + 24.0, work.y + 24.0]
        };
        let canvas_touch = ctk::PointerEvent::from_source(
            ctk::PointerSource::Touch { id: 5 }, ctk::PointerPhase::Down, canvas_pt, viewport, rev * 1_000_000_000 + 995_000_000,
        );
        assert!(!host.dispatch_pointer(canvas_touch).consumed, "canvas touch passes through while Selection KeepClear drawer is open (phone={is_phone})");

        if is_phone {
            let settings_built = show(&mut session, &mut host, &mut rev, true, Some(layer_ui::CanvasBarSlot::Settings));
            let sd = settings_built.scene.hit_regions.canvas_plan().expect("settings sheet dismissal");
            assert!(sd.touch.blocks_canvas, "switching to Settings bar phone sheet restores blocking dismissal");
            session.dispatch(UiAction::Invoke { command: CommandId::Deselect }).unwrap();
            let _ = show(&mut session, &mut host, &mut rev, false, None);
            assert!(!host.build_accessibility_tree().nodes.iter().any(|(_, n)| n.author_id() == Some("settings-bar-popover-copy")));
        } else {
            let settings_more = center_of(&host, "settings-bar-more");
            let _ = host.pointer_click(settings_more, viewport, rev * 1_000_000_000 + 996_000_000);
            let _ = show(&mut session, &mut host, &mut rev, true, None);
            assert!(host.popup_open() && host.latest_layout().settings_bar_popover.is_some(), "switching to Settings bar drawer opens blocking ordinary drawer");

            let _ = host.key_event(&esc, rev * 1_000_000_000 + 997_000_000);
            let _ = show(&mut session, &mut host, &mut rev, true, None);
            let more_pos = center_of(&host, "canvas-bar-more");
            let _ = host.pointer_click(more_pos, viewport, rev * 1_000_000_000 + 998_000_000);
            let _ = show(&mut session, &mut host, &mut rev, true, None);
            assert!(host.latest_layout().settings_bar_popover.is_some());
            session.dispatch(UiAction::Invoke { command: CommandId::Deselect }).unwrap();
            let _ = show(&mut session, &mut host, &mut rev, false, None);
            assert_eq!(host.latest_layout().settings_bar_popover, None, "Deselect closes Selection drawer");
        }
    }
}

#[test]
fn phone_landscape_command_bar_more_steers_command_sheet_per_slot() {
    let _fonts = lock_font_epoch();
    let size = [900u32, 412];
    let viewport = size.map(|v| v as f32);
    let screen = Some(layer_ui::ScreenInfo { extent: size, ppi: Some(160) });
    let mut session = UiSession::blank_on_screen(
        DummyRenderer::default(), size, Platform::Android, Localizer::shared(UiLanguage::English), screen, layer_core::MemoryBudget::process(),
    ).unwrap();
    let _ = session.finish_workspace_startup();
    session.set_host_attention(true);
    session.set_viewport(viewport, size).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
    let mut host = WorkspaceHost::with_platform(Platform::Android);
    host.set_accessibility_active(true);

    let _ = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let theme = layer_ui_kit::CapyTheme::light_default();
    for _ in 0..3 {
        if let Some(bar) = session.state().canvas_bar.as_ref() {
            let measure = layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, session.localization());
            let _ = session.dispatch(UiAction::MeasureCanvasBar { measure });
        }
        if let Some(shown) = session.canvas_bar_presentation().copied() {
            let _ = session.dispatch(UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold });
        }
    }
    let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
    let mut sel = snap.canvas_bar.as_ref().as_ref().expect("Selection canvas bar").clone();
    sel.key = Some(Arc::from("filter/selection"));
    sel.mode = layer_ui::BarMode::KeepClear;
    if sel.label.is_none() { sel.label = Some("Selection".into()); }
    let s = Arc::make_mut(&mut snap);
    s.canvas_bar = Arc::new(Some(sel));
    if let Some(p) = &mut Arc::make_mut(&mut s.workspace_update).canvas_bar
        && let Some(layout) = &mut p.layout
    {
        layout.items = 1;
        layout.bounds = layer_ui::Bounds { x: 24.0, y: 12.0, width: 180.0, height: 44.0 };
    }
    let kind = layer_ui::PhoneSheetKind::Bar { slot: layer_ui::CanvasBarSlot::Command };
    s.active_phone_sheet = Some(kind);
    Arc::make_mut(&mut s.layout).phone.sheet = Some(kind);
    let declared_sheet = layer_ui::OpenSurface {
        entry: layer_ui::SurfaceEntry::new(layer_ui::SurfaceId::session(102), layer_ui::SurfacePreset::Passes)
            .with_steered_by(layer_ui::SteerKeys::two(
                layer_ui::steer_phone_bar(),
                layer_ui::steer_bar_strip(layer_ui::CanvasBarSlot::Command),
            )),
        kind: layer_ui::SurfaceKind::PhoneBarSheet { slot: layer_ui::CanvasBarSlot::Command, serial: s.layout.phone.sheet_serial },
    };
    let mut open = s.open_surfaces.to_vec();
    open.retain(|e| !matches!(e.kind, layer_ui::SurfaceKind::PhoneBarSheet { .. }));
    open.push(declared_sheet);
    s.open_surfaces = Arc::from(open);
    host.update_snapshot(snap, 1_000_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(false), 1_900_000_000);

    let tree = host.build_accessibility_tree();
    let (_, more_node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-bar-more")).expect("landscape command bar more button");
    let b = more_node.bounds().expect("canvas-bar-more bounds");
    let pt = [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32];
    let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut scroll_offsets = Vec::new();
    host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
    let press = host.latest_layout().hits.resolve_press(pt, &scroll_offsets, Some(mouse));
    let (routed, _) = press.hit().expect("Command More button must win hit test");
    assert_eq!(
        press.steer(),
        Some(ctk_scene::SteerTarget::keep(layer_ui::steer_bar_strip(layer_ui::CanvasBarSlot::Command))),
        "Command More button carries Command slot steer key matching session's declaration",
    );
    assert!(declared_sheet.entry.steered_by.contains(layer_ui::steer_bar_strip(layer_ui::CanvasBarSlot::Command)));
    assert_eq!(
        host.latest_layout().parts.with_overlay(routed.target, |p| {
            matches!(p, crate::overlays::OverlayPart::CanvasBarMenu { id: layer_ui::CanvasBarMenuId::More, .. })
        }),
        Some(true),
        "hit belongs to landscape command bar More button",
    );
    let down = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, pt, viewport, 1_950_000_000));
    assert!(down.consumed, "Command More press must not miss");
    assert!(down.surfaces_dismissed.is_empty(), "pressing Command More in landscape must keep Command phone sheet open on Down: {:?}", down.surfaces_dismissed);
}

#[test]
fn zero_row_filter_settings_bars_open_more_on_desktop_and_phone() {
    let _fonts = lock_font_epoch();
    for (size, platform, is_phone) in [([1280u32, 820], Platform::Gtk, false), (SMALL_PHONE, Platform::Android, true)] {
        let viewport = size.map(|v| v as f32);
        let screen = is_phone.then_some(layer_ui::ScreenInfo { extent: size, ppi: Some(160) });
        let mut session = UiSession::blank_on_screen(
            DummyRenderer::default(), size, platform, Localizer::shared(UiLanguage::English), screen, layer_core::MemoryBudget::process(),
        ).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, size).unwrap();
        if !is_phone {
            let sketch = layer_ui::WorkspacePreset::Painter.layout(platform);
            session.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(layer_ui::WorkspaceState { layout: sketch, ..Default::default() }),
            }).unwrap();
        }
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let mut rev = 0u64;
        let show = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, rev: &mut u64| {
            *rev += 1;
            let now = *rev * 1_000_000_000;
            let snap = apply_host_measurements(session, viewport, 1.0, *rev);
            host.update_snapshot(snap, now);
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
            host.build_scene(viewport, 1.0, Some(false), now + 900_000_000)
        };
        let center_of = |host: &WorkspaceHost, author: &str| {
            let tree = host.build_accessibility_tree();
            let (_, n) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author))
                .unwrap_or_else(|| panic!("no {author} (phone={is_phone})"));
            let b = n.bounds().unwrap_or_else(|| panic!("no bounds for {author} (phone={is_phone})"));
            [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
        };

        for filter in ["invert", "desaturate", "brightness_to_opacity"] {
            session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: filter.into() } }).unwrap();
            let bar = session.state().settings_bar.clone().expect("filter settings bar");
            assert!(bar.entries.is_empty(), "{filter} has zero rows");
            assert!(bar.has_drawer(), "{filter} still opens More");
            let _ = show(&mut session, &mut host, &mut rev);
            let more_pos = center_of(&host, "settings-bar-more");
            let clicked = host.pointer_click(more_pos, viewport, rev * 1_000_000_000 + 950_000_000);
            for a in clicked.into_ui_actions() { session.dispatch(a).unwrap(); }
            let _ = show(&mut session, &mut host, &mut rev);
            if is_phone {
                assert_eq!(
                    session.state().active_phone_sheet(),
                    Some(layer_ui::PhoneSheetKind::Bar { slot: layer_ui::CanvasBarSlot::Settings }),
                    "{filter}: phone More opens Bar sheet",
                );
                session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::DismissSheet { sheet: None } }).unwrap();
            } else {
                assert!(host.latest_layout().settings_bar_popover.is_some(), "{filter}: desktop More opens drawer");
                let tree = host.build_accessibility_tree();
                assert!(
                    tree.nodes.iter().any(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("settings-bar-position-"))),
                    "{filter}: desktop drawer keeps Position control",
                );
                let esc = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
                let _ = host.key_event(&esc, rev * 1_000_000_000 + 960_000_000);
            }
            let _ = show(&mut session, &mut host, &mut rev);
            let cancel_pos = center_of(&host, "settings-bar-filter-cancel");
            let cancelled = host.pointer_click(cancel_pos, viewport, rev * 1_000_000_000 + 970_000_000);
            for a in cancelled.into_ui_actions() { session.dispatch(a).unwrap(); }
            let _ = show(&mut session, &mut host, &mut rev);
        }
    }
}

#[test]
fn keep_clear_command_drawer_survives_session_suppression_and_reanchors_on_reveal() {
    let _fonts = lock_font_epoch();
    let size = [1280u32, 820];
    let viewport = size.map(|v| v as f32);
    let mut session = UiSession::blank_on_screen(
        DummyRenderer::default(), size, Platform::Gtk, Localizer::shared(UiLanguage::English), None, layer_core::MemoryBudget::process(),
    ).unwrap();
    let _ = session.finish_workspace_startup();
    session.set_host_attention(true);
    session.set_viewport(viewport, size).unwrap();
    let sketch = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
    session.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout: sketch, ..Default::default() }),
    }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::ZoomOut }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::ZoomOut }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
    assert_eq!(
        session.state().canvas_bar.as_ref().expect("near-object selection bar").placement,
        layer_ui::CanvasBarPlacement::NearObject,
    );

    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.set_accessibility_active(true);
    let mut rev = 0u64;
    let opt_in = |snap: &mut Arc<layer_ui::UiSnapshot>, key: Option<&str>, mode: layer_ui::BarMode| {
        let Some(base) = snap.canvas_bar.as_ref().as_ref().cloned() else { return };
        let entries: Vec<_> = base.items.iter().cloned().enumerate().map(|(idx, mut item)| {
            let id = item.menu.map_or_else(|| format!("sel-{idx}"), |m| m.id().to_owned());
            item.setting = Some(layer_ui::CanvasBarSetting {
                id: id.clone(), face: layer_ui::CanvasBarFace::Action, row: layer_ui::CanvasBarRow::Bottom, dot_roles: Vec::new(),
            });
            layer_ui::SettingsBarEntry { id, visible: true, item: Some(item), reset: None }
        }).collect();
        let items: Vec<_> = entries.iter().filter_map(|e| e.item.clone()).collect();
        Arc::make_mut(snap).canvas_bar = Arc::new(Some(layer_ui::CanvasBarView {
            key: key.map(Into::into),
            mode,
            items,
            entries,
            ..base
        }));
    };
    let show = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, rev: &mut u64, key: Option<&str>, mode: layer_ui::BarMode, reveal: bool| {
        if reveal && let Some(bar) = session.state().canvas_bar.clone() {
            let theme = layer_ui_kit::CapyTheme::light_default();
            for _ in 0..3 {
                if let Some(shown) = session.canvas_bar_presentation().copied() {
                    let _ = session.dispatch(UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold });
                }
                let measure = layer_ui_kit::components::header::canvas_bar_measure(&bar, &theme, session.localization());
                let _ = session.dispatch(UiAction::MeasureCanvasBar { measure });
            }
        }
        *rev += 1;
        let now = *rev * 1_000_000_000;
        let mut snap = apply_host_measurements(session, viewport, 1.0, *rev);
        opt_in(&mut snap, key, mode);
        host.update_snapshot(snap, now);
        let _ = host.build_scene(viewport, 1.0, Some(false), now);
        host.build_scene(viewport, 1.0, Some(false), now + 900_000_000)
    };

    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, true);
    let more_b = host.build_accessibility_tree().nodes.iter()
        .find(|(_, n)| n.author_id() == Some("canvas-bar-more"))
        .and_then(|(_, n)| n.bounds()).expect("selection more bounds");
    let more_pos = [(more_b.x0 + more_b.x1) as f32 * 0.5, (more_b.y0 + more_b.y1) as f32 * 0.5];
    let _ = host.pointer_click(more_pos, viewport, rev * 1_000_000_000 + 950_000_000);
    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, false);
    let pop_before = host.latest_layout().settings_bar_popover.expect("Selection KeepClear drawer open");

    let mut clock = rev * 1_000_000_000 + 960_000_000;
    let p1 = [500.0, 260.0];
    let p2 = [620.0, 260.0];
    for &(id, phase, pos) in &[
        (301, layer_ui::ContactPhase::Down, p1), (302, layer_ui::ContactPhase::Down, p2),
        (301, layer_ui::ContactPhase::Move, [p1[0] + 180.0, p1[1] + 90.0]), (302, layer_ui::ContactPhase::Move, [p2[0] + 180.0, p2[1] + 90.0]),
    ] {
        clock += 16_000_000;
        let _ = session.input(layer_ui::UiInput::Pointer {
            id, phase, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: pos, time_ns: clock,
        }).unwrap();
    }
    assert!(session.canvas_bar_presentation().is_some_and(|p| p.suppressed && p.layout.is_none()), "pan suppresses near-object bar");
    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, false);
    assert_eq!(host.latest_layout().settings_bar_popover, Some(pop_before), "KeepClear drawer stays open in place during suppression");

    for &(id, pos) in &[(301, [p1[0] + 180.0, p1[1] + 90.0]), (302, [p2[0] + 180.0, p2[1] + 90.0])] {
        clock += 16_000_000;
        let _ = session.input(layer_ui::UiInput::Pointer {
            id, phase: layer_ui::ContactPhase::Up, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: pos, time_ns: clock,
        }).unwrap();
    }
    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, true);
    let pop_after = host.latest_layout().settings_bar_popover.expect("KeepClear drawer stays open after reveal");
    assert!(
        (pop_after.x - pop_before.x).abs() > 20.0 || (pop_after.y - pop_before.y).abs() > 20.0,
        "KeepClear drawer reanchors to revealed bar: {pop_before:?} -> {pop_after:?}",
    );

    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::Standard, false);
    assert_eq!(host.latest_layout().settings_bar_popover, None, "mode change closes KeepClear drawer");

    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, false);
    let more_b2 = host.build_accessibility_tree().nodes.iter()
        .find(|(_, n)| n.author_id() == Some("canvas-bar-more"))
        .and_then(|(_, n)| n.bounds()).expect("selection more bounds 2");
    let _ = host.pointer_click([(more_b2.x0 + more_b2.x1) as f32 * 0.5, (more_b2.y0 + more_b2.y1) as f32 * 0.5], viewport, rev * 1_000_000_000 + 950_000_000);
    let _ = show(&mut session, &mut host, &mut rev, Some("filter/selection"), layer_ui::BarMode::KeepClear, false);
    assert!(host.latest_layout().settings_bar_popover.is_some());
    let _ = show(&mut session, &mut host, &mut rev, None, layer_ui::BarMode::KeepClear, false);
    assert_eq!(host.latest_layout().settings_bar_popover, None, "losing key closes KeepClear drawer");
}
