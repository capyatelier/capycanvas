use super::*;

impl Workspace {
    pub(crate) fn show_drawings(self: &Rc<Self>) {
        if self.gpu.borrow().as_ref().is_some_and(|gpu| gpu.session.phone_layout().is_some()) { self.phone.drawings(self); }
        else { self.documents.show_selector(self); }
    }
}

#[derive(Clone, Copy)]
enum Child { Chip(usize), Title, NativeGroup(usize), NativeButton(usize), Tool(usize, bool), Slider(usize), Settings }

type ReportedPhoneLayout = ([f32; 2], [u32; 2], bool);

pub(super) struct Phone {
    pub root: drawers::Columns,
    contact: RefCell<Option<(PhoneBarContact, gdk::Event)>>,
    held_menu: Cell<bool>,
    last_point: Cell<Option<[f32; 2]>>,
    origin_point: Cell<Option<[f32; 2]>>,
    tools: RefCell<Vec<(ToolbarTile, toolbar_components::TileWidget, ToolbarControl)>>,
    sliders: RefCell<Vec<Rc<toolbar_components::Component>>>,
    settings: RefCell<Option<toolbar_components::TileWidget>>,
    title: gtk::WindowHandle,
    children: RefCell<Vec<Child>>,
    native: [gtk::WindowControls; 2],
    buttons: RefCell<Vec<(usize, gtk::WindowControls)>>,
    decoration: RefCell<String>,
    reported: Cell<Option<ReportedPhoneLayout>>,
    loans: RefCell<Vec<(gtk::Widget, gtk::Widget, gtk::Box)>>,
}
impl Phone {
    pub fn new() -> Self {
        let root: drawers::Columns = glib::Object::new();
        root.imp().child_input.set(true);
        root.add_css_class("window-bar");
        root.add_css_class("phone-frame");
        root.add_css_class("header-medium");
        let title = gtk::WindowHandle::new();
        title.set_widget_name("phone-title-band");
        Self { root, contact: RefCell::default(), held_menu: Cell::default(), last_point: Cell::default(), origin_point: Cell::default(), tools: RefCell::default(), sliders: RefCell::default(), settings: RefCell::default(), title,
            children: RefCell::default(),
            native: [gtk::WindowControls::new(gtk::PackType::Start), gtk::WindowControls::new(gtk::PackType::End)],
            buttons: RefCell::default(), decoration: RefCell::default(), reported: Cell::new(None),
            loans: RefCell::default() }
    }
    pub fn bind(&self, w: &Rc<Workspace>) {
        self.bind_window_move(w);
        let held = Rc::new(Cell::new(false));
        let root = w.zen_capy.parent().unwrap();
        root.add_css_class("customizable-target");
        let (click, suppress) = customization::extend_button(w, &root, &w.zen_capy, None);
        let hold = gtk::GestureLongPress::new();
        hold.set_touch_only(false);
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        hold.connect_pressed(glib::clone!(#[weak] w, #[strong] held, #[strong] suppress, move |gesture, _, _| {
            if w.gpu.borrow().as_ref().is_some_and(|g| g.session.phone_layout().is_some()) {
                held.set(true);
                if let Some((active, _)) = w.phone.contact.borrow_mut().as_mut() { active.hold(); }
                suppress.set(true);
                gesture.set_state(gtk::EventSequenceState::Claimed);
                w.dispatch(UiAction::Phone { action: PhoneAction::CapyHold });
            }
        }));
        root.add_controller(hold.clone());
        hold.group_with(&click);
        gtk::Settings::for_display(&gtk::prelude::WidgetExt::display(&w.window))
            .connect_gtk_decoration_layout_notify(glib::clone!(#[weak] w, move |_| {
                glib::idle_add_local_once(glib::clone!(#[weak] w, move || w.refresh(regions::LAYOUT)));
            }));
        let release = gtk::EventControllerLegacy::new();
        release.set_propagation_phase(gtk::PropagationPhase::Capture);
        release.connect_event(glib::clone!(#[weak] w, #[strong] held, #[strong] hold, #[strong] click, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            if matches!(event.event_type(), gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel)
                && held.replace(false) {
                hold.reset();
                click.reset();
                let position = event.position().filter(|_| event.event_type() != gdk::EventType::TouchCancel)
                    .and_then(|(x, y)| w.window.compute_point(&w.surface, &gtk::graphene::Point::new(x as f32, y as f32)))
                    .map_or([-1.; 2], |p| [p.x(), p.y()]);
                w.dispatch(UiAction::Phone { action: PhoneAction::CapyDrop { position } });
            }
            glib::Propagation::Proceed
        }));
        w.window.add_controller(release);
    }
    fn cancel_contact(&self, w: &Workspace) {
        if let Some((mut active, _)) = self.contact.take() { active.cancel(); }
        self.last_point.set(None);
        self.origin_point.set(None);
        if self.held_menu.replace(false) { w.dismiss_context(); }
        w.surface.queue_allocate();
    }

    fn bind_window_move(&self, w: &Rc<Workspace>) {
        fn point(w: &Workspace, event: &gdk::Event) -> Option<[f32; 2]> {
            let (x,y) = event.position()?;
            let native = gtk::Native::for_surface(&event.surface()?)?;
            let (dx,dy) = native.surface_transform();
            let widget = native.dynamic_cast::<gtk::Widget>().ok()?;
            let point = widget.compute_point(&w.surface, &gtk::graphene::Point::new((x-dx) as f32,(y-dy) as f32))?;
            Some([point.x(),point.y()])
        }
        fn same_contact(press: &gdk::Event, event: &gdk::Event) -> bool {
            if press.event_type() == gdk::EventType::TouchBegin {
                matches!(event.event_type(), gdk::EventType::TouchUpdate | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel)
                    && press.event_sequence() == event.event_sequence()
            } else {
                press.device() == event.device() && press.device_tool() == event.device_tool()
            }
        }

        w.install_menu(&self.root, ContextTarget::PhoneToolbar);
        let hold = gtk::GestureLongPress::new();
        hold.set_touch_only(false);
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(glib::clone!(#[weak] w, #[strong] hold, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            let kind = event.event_type();
            let down = match kind {
                gdk::EventType::ButtonPress => event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|button| button.button() == 1),
                gdk::EventType::TouchBegin => true,
                _ => false,
            };
            if down {
                let pending = { w.phone.contact.borrow().is_some() };
                if pending {
                    w.phone.cancel_contact(&w);
                    return glib::Propagation::Proceed;
                }
                if w.visible_dialog().is_some() { return glib::Propagation::Proceed; }
                let Some(point) = point(&w,event) else { return glib::Propagation::Proceed; };
                let start = (|| {
                    let picked = w.surface.pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT)?;
                    let capy = w.zen_capy.parent()?;
                    if ![w.phone.root.upcast_ref::<gtk::Widget>(), &capy].iter()
                        .any(|root| picked == **root || picked.is_ancestor(*root)) { return None; }
                    let gpu = w.gpu.borrow();
                    let gpu = gpu.as_ref()?;
                    let layout = gpu.session.phone_layout()?;
                    let title = layout.title.width > 0. && layout.title.contains(point[0], point[1]);
                    if title && picked != w.phone.title && !picked.is_ancestor(&w.phone.title) { return None; }
                    let native = std::iter::successors(Some(picked), |widget| widget.parent()).any(|widget|
                        widget.is::<gtk::Button>() && widget.ancestor(gtk::WindowControls::static_type()).is_some());
                    PhoneBarContact::begin(&layout, point, native).map(|mut active| {
                        active.set_tools(gpu.session.state().workspace.layout.phone.as_deref().unwrap_or(&[]));
                        active
                    })
                })();
                if let Some(active) = start {
                    w.phone.contact.replace(Some((active, event.clone())));
                    w.phone.last_point.set(Some(point));
                    w.phone.origin_point.set(Some(point));
                }
                return glib::Propagation::Proceed;
            }

            let phase = match kind {
                gdk::EventType::MotionNotify => {
                    if !event.modifier_state().contains(gdk::ModifierType::BUTTON1_MASK)
                        && crate::input::pointer_kind(event) != PointerKind::Pen { return glib::Propagation::Proceed; }
                    ContactPhase::Move
                }
                gdk::EventType::TouchUpdate => ContactPhase::Move,
                gdk::EventType::ButtonRelease if event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|button| button.button() == 1) => ContactPhase::Up,
                gdk::EventType::TouchEnd => ContactPhase::Up,
                gdk::EventType::TouchCancel => ContactPhase::Cancel,
                gdk::EventType::ProximityOut if event.device_tool().is_some() => ContactPhase::Cancel,
                _ => return glib::Propagation::Proceed,
            };
            if !w.phone.contact.borrow().as_ref().is_some_and(|(_, press)| same_contact(press, event)) {
                return glib::Propagation::Proceed;
            }
            if phase == ContactPhase::Cancel {
                hold.reset();
                w.phone.cancel_contact(&w);
                return glib::Propagation::Stop;
            }
            let point = point(&w,event).or(w.phone.last_point.get());
            let Some(point) = point else {
                w.phone.cancel_contact(&w);
                return glib::Propagation::Stop;
            };
            w.phone.last_point.set(Some(point));
            if phase == ContactPhase::Move {
                let outcome = {
                    let mut pending = w.phone.contact.borrow_mut();
                    let (active, _) = pending.as_mut().unwrap();
                    let gpu = w.gpu.borrow();
                    gpu.as_ref().and_then(|gpu| gpu.session.phone_layout().map(|layout| {
                        let origin = w.phone.origin_point.get().unwrap_or(point);
                        let past_slop = w.window.drag_check_threshold(origin[0] as i32, origin[1] as i32, point[0] as i32, point[1] as i32);
                        active.motion(&layout, gpu.session.state().workspace.layout.phone.as_deref().unwrap_or(&[]), point, past_slop)
                    })).unwrap_or(PhoneBarOutcome::Cancel)
                };
                match outcome {
                    PhoneBarOutcome::Held => { w.surface.queue_allocate(); return glib::Propagation::Stop; }
                    PhoneBarOutcome::Dragging => {
                        if w.phone.held_menu.replace(false) { w.dismiss_context(); }
                        w.surface.queue_allocate();
                        return glib::Propagation::Stop;
                    }
                    PhoneBarOutcome::Cancel => {
                        w.phone.cancel_contact(&w);
                        return glib::Propagation::Stop;
                    }
                    PhoneBarOutcome::WindowMove => {
                        let (_, press) = w.phone.contact.take().unwrap();
                        w.phone.last_point.set(None);
                        w.phone.origin_point.set(None);
                        w.begin_window_move(&press);
                        return glib::Propagation::Stop;
                    }
                    _ => return glib::Propagation::Proceed,
                }
            }
            let (mut active, _) = w.phone.contact.take().unwrap();
            w.phone.last_point.set(None);
            w.phone.origin_point.set(None);
            let was_held = active.lifted().is_some() || w.phone.held_menu.get();
            let outcome = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.phone_layout().map(|layout|
                active.finish(&layout, gpu.session.state().workspace.layout.phone.as_deref().unwrap_or(&[]), point)
            )).unwrap_or(PhoneBarOutcome::Cancel);
            match outcome {
                PhoneBarOutcome::Move { tile, before } => {
                    if w.phone.held_menu.replace(false) { w.dismiss_context(); }
                    w.dispatch(UiAction::Phone { action: PhoneAction::MoveTool { tile, before } });
                }
                PhoneBarOutcome::Pending if w.phone.held_menu.replace(false) => w.finish_context_hold(),
                PhoneBarOutcome::Cancel if w.phone.held_menu.replace(false) => w.dismiss_context(),
                _ => {}
            }
            w.surface.queue_allocate();
            if was_held || matches!(outcome, PhoneBarOutcome::Move { .. } | PhoneBarOutcome::Cancel) {
                hold.reset();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }));
        w.window.add_controller(pointer);

        hold.connect_pressed(glib::clone!(#[weak] w, move |gesture, _, _| {
            let armed = w.phone.contact.borrow_mut().as_mut().map(|(active, press)| (active.arm(), press.clone()));
            if let Some((PhoneBarOutcome::Menu(tile), press)) = armed {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if matches!(crate::input::pointer_kind(&press), PointerKind::Touch | PointerKind::Pen)
                    && let Some([x,y]) = w.phone.origin_point.get() {
                    w.show_held_context(w.surface.upcast_ref(),
                        tile.map_or(ContextTarget::PhoneToolbar, |tile| ContextTarget::PhoneTile { tile }), x as f64, y as f64);
                    w.phone.held_menu.set(true);
                }
            }
            w.surface.queue_allocate();
        }));
        self.root.add_controller(hold);

        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        key.connect_key_pressed(glib::clone!(#[weak] w, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            let pending = { w.phone.contact.borrow().is_some() };
            if key == gdk::Key::Escape && pending {
                w.phone.cancel_contact(&w);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        w.window.add_controller(key);
        w.window.connect_is_active_notify(glib::clone!(#[weak] w, move |window| {
            let pending = { w.phone.contact.borrow().is_some() };
            if !window.is_active() && pending { w.phone.cancel_contact(&w); }
        }));
        w.window.connect_unmap(glib::clone!(#[weak] w, move |_| {
            let pending = { w.phone.contact.borrow().is_some() };
            if pending { w.phone.cancel_contact(&w); }
        }));
    }

    fn add(&self, child: &impl IsA<gtk::Widget>, role: Child) {
        child.set_parent(&self.root);
        self.root.imp().children.borrow_mut().push(child.clone().upcast());
        self.root.imp().geometry.borrow_mut().push(Bounds::default());
        self.children.borrow_mut().push(role);
    }
    fn remove(&self, child: &gtk::Widget) {
        let index = self.root.imp().children.borrow().iter().position(|widget| widget == child).unwrap();
        self.root.imp().children.borrow_mut().remove(index);
        self.root.imp().geometry.borrow_mut().remove(index);
        self.children.borrow_mut().remove(index);
        child.unparent();
    }
    fn detach(widget: &gtk::Widget) {
        if let Some(parent) = widget.parent().and_downcast::<gtk::Box>() { parent.remove(widget); }
        else if let Some(parent) = widget.parent().and_downcast::<gtk::Stack>() { parent.remove(widget); }
    }
    fn loan(&self, widget: &impl IsA<gtk::Widget>, destination: &gtk::Box) {
        if widget.parent().as_ref() == Some(destination.upcast_ref()) { return; }
        if let Some(parent) = widget.parent() {
            Self::detach(widget.upcast_ref());
            self.loans.borrow_mut().retain(|(w, _, _)| w != widget.upcast_ref());
            self.loans.borrow_mut().push((widget.clone().upcast(), parent, destination.clone()));
        }
        destination.append(widget);
    }
    pub fn restore_loans(&self) {
        for (widget, parent, destination) in self.loans.take() {
            if widget.parent().as_ref() != Some(destination.upcast_ref()) { continue; }
            Self::detach(&widget);
            if let Some(parent) = parent.downcast_ref::<gtk::Box>() { parent.append(&widget); }
            else if let Some(parent) = parent.downcast_ref::<gtk::Stack>() { parent.add_named(&widget, Some("full")); }
        }
    }
    pub fn main_menu(&self, w: &Rc<Workspace>, popup: &gtk::PopoverMenu) {
        let Some((extras, row)) = w.gpu.borrow().as_ref().map(|g| (g.session.main_menu_extras(),
            DocumentTabLabel::new(w.documents.selected(), &g.session.state().document_file, &w.localization()).menu_item(w.documents.len()))) else { return; };
        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        body.set_widget_name("capy-main-extra");
        if extras[0] {
            let drawing = gtk::Button::with_label(&row.label);
            drawing.add_css_class("flat");
            drawing.set_sensitive(row.enabled);
            drawing.connect_clicked(glib::clone!(#[weak] w, move |_| w.documents.show_selector(&w)));
            body.append(&drawing);
        }
        if extras[1] { self.loan(&w.workspaces.switcher, &body); }
        if extras.into_iter().any(|v| v) {
            let menu = popup.menu_model().and_downcast::<gtk::gio::Menu>().unwrap();
            let item = gtk::gio::MenuItem::new(None, None);
            item.set_attribute_value("custom", Some(&"capy-extra".to_variant()));
            menu.prepend_item(&item);
            popup.add_child(&body, "capy-extra");
        }
    }
    pub fn refresh(&self, w: &Rc<Workspace>, state: &UiState, structural: bool) {
        let viewport = [w.surface.width() as f32, w.surface.height() as f32];
        let Some(_) = state.phone_presentation(viewport) else {
            let pending = { self.contact.borrow().is_some() };
            if pending || self.held_menu.get() { self.cancel_contact(w); }
            self.root.imp().lifted.borrow_mut().take();
            if w.zen_capy.has_css_class("phone-capy") {
                self.restore_loans();
                w.zen_capy.remove_css_class("phone-capy");
                w.zen_capy.reset_property(gtk::AccessibleProperty::Label);
                w.system_status.set_visibility(w.window.is_fullscreen());
            }
            return;
        };
        let structural = structural || self.root.imp().children.borrow().is_empty();
        w.zen_capy.add_css_class("phone-capy");
        if self.root.imp().children.borrow().is_empty() {
            for i in 0..4 {
                let chip = gtk::WindowHandle::new();
                chip.set_widget_name(["phone-tools-chip", "phone-sliders-chip", "phone-bar-tools", "phone-bar-capy"][i]);
                if i < 2 { chip.add_css_class("header-bar"); }
                self.add(&chip, Child::Chip(i));
            }
            self.add(&self.title, Child::Title);
            for (side, group) in self.native.iter().enumerate() {
                group.set_widget_name(&format!("native-group-{side}"));
                group.add_css_class("phone-controls");
                group.connect_empty_notify(glib::clone!(#[weak] w, move |_| {
                    glib::idle_add_local_once(glib::clone!(#[weak] w, move || w.refresh(regions::LAYOUT)));
                }));
                self.add(group, Child::NativeGroup(side));
            }
        }
        if structural {
            let decoration = gtk::Settings::for_display(&gtk::prelude::WidgetExt::display(&w.window)).property::<String>("gtk-decoration-layout");
            if *self.decoration.borrow() != decoration {
                for (_, button) in self.buttons.take() {
                    self.remove(button.upcast_ref());
                }
                for (side, names) in decoration.split(':').take(2).enumerate() {
                    for (index, name) in names.split(',').filter(|s| !s.is_empty()).enumerate() {
                        let button = gtk::WindowControls::new(if side == 0 { gtk::PackType::Start } else { gtk::PackType::End });
                        button.set_decoration_layout(Some(&if side == 0 { format!("{name}:") } else { format!(":{name}") }));
                        button.set_widget_name(&format!("native-control-{side}-{index}"));
                        button.add_css_class("phone-controls");
                        self.add(&button, Child::NativeButton(side));
                        self.buttons.borrow_mut().push((side, button));
                    }
                }
                *self.decoration.borrow_mut() = decoration;
            }
            for group in self.native.iter().chain(self.buttons.borrow().iter().map(|(_, group)| group)) {
                let mut child = group.first_child();
                while let Some(button) = child {
                    child = button.next_sibling();
                    button.set_hexpand(true);
                    button.set_vexpand(true);
                }
            }
            let native = self.native.each_ref().map(|group| if group.is_empty() { 0. } else { group.measure(gtk::Orientation::Horizontal, -1).1 as f32 });
            let native_counts = [0, 1].map(|side| self.buttons.borrow().iter().filter(|(s, b)| *s == side && !b.is_empty()).count() as u32);
            let movable = !w.window.is_fullscreen();
            if (native, native_counts, movable) != (state.phone.native, state.phone.native_counts, state.phone.movable)
                && self.reported.replace(Some((native, native_counts, movable))) != Some((native, native_counts, movable)) {
                glib::idle_add_local_once(glib::clone!(#[weak] w, move || w.dispatch(UiAction::Phone { action: PhoneAction::Metrics { keyboard: 0., corners: [0.; 4], safe_area: [0.; 4], native, native_counts, insets: [0.; 4], movable } })));
            }
        }
        let tiles = state.workspace.layout.phone.as_deref().unwrap_or(&[]);
        let changed = self.tools.borrow().iter().map(|(tile, _, _)| tile).ne(tiles.iter());
        if changed {
            for (_, item, _) in self.tools.take() {
                self.remove(&item.root());
            }
            for (index, tile) in tiles.iter().enumerate() {
                let choice = tool_choice_localized(tile.control, &w.localization());
                let item = toolbar_components::TileWidget::new(w, None, tile, TileStyle::Medium, &choice);
                w.install_menu(&item.root(), ContextTarget::PhoneTile { tile: tile.id });
                item.button().set_widget_name(&format!("phone-tool-{}", tile.id));
                item.button().add_css_class("header-tool");
                item.button().add_css_class("in-bar");
                self.add(&item.root(), Child::Tool(index, tile.control == ToolbarControl::Divider));
                self.tools.borrow_mut().push((tile.clone(), item, tile.control));
            }
        }
        if changed || structural {
            for ((_, item, control), view) in self.tools.borrow_mut().iter_mut().zip(state.phone_tools()) {
                *control = view.resolved_control;
                item.refresh(w, &view, view.component.as_ref());
            }
        } else {
            for (tile, item, control) in self.tools.borrow().iter() {
                item.refresh_selection(tool_state(state, *control).1, tile.control.has_variants());
            }
        }
        if self.sliders.borrow().is_empty() {
            for (index, control) in PhoneLayout::SLIDERS.into_iter().enumerate() {
                let choice = tool_choice_localized(control, &w.localization());
                let slider = toolbar_components::Component::slider(w, control, TileStyle::Medium, &choice);
                self.add(&slider.root, Child::Slider(index));
                self.sliders.borrow_mut().push(slider);
            }
        }
        for slider in self.sliders.borrow().iter() {
            if let Some(view) = state.toolbar_component(slider.control) { slider.refresh(w, &view); }
        }
        let settings = state.phone_settings();
        if self.settings.borrow().is_none() {
            let item = toolbar_components::TileWidget::control_button(w, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::ToolSettings }, PhoneLayout::SETTINGS, TileStyle::Medium, &settings.choice);
            item.root().add_css_class("customizable-target");
            item.button().set_widget_name("phone-tool-settings");
            item.button().add_css_class("header-tool");
            self.add(&item.root(), Child::Settings);
            self.settings.replace(Some(item));
        }
        self.settings.borrow().as_ref().unwrap().refresh(w, &settings, None);
        if changed || structural { w.surface.queue_allocate(); }
    }
    pub fn workspaces(&self, w: &Rc<Workspace>) { w.dispatch(UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::Workspaces } }); }
    pub fn drawings(&self, w: &Rc<Workspace>) { w.dispatch(UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::Drawings } }); }
    pub fn button(&self, w: &Workspace, anchor: PhoneDrawerAnchor) -> Option<gtk::Button> {
        match anchor {
            PhoneDrawerAnchor::Capy => Some(w.zen_capy.clone()),
            PhoneDrawerAnchor::ToolSettings => self.settings.borrow().as_ref().map(|item| item.button()),
            PhoneDrawerAnchor::Tool(id) => self.tools.borrow().iter().find(|(tile, _, _)| tile.id == id).map(|(_, item, _)| item.button()),
        }
    }
    pub fn mark_origin(&self, w: &Workspace, anchor: Option<DrawerAnchor>, direction: Option<Edge>) {
        customization::drawer_origin(&w.zen_capy, direction.filter(|_| anchor == Some(DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Capy })));
        for (tile, item, _) in self.tools.borrow().iter() {
            customization::drawer_origin(&item.button(), direction.filter(|_| anchor == Some(DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile.id) })));
        }
        if let Some(item) = self.settings.borrow().as_ref() {
            customization::drawer_origin(&item.button(), direction.filter(|_| anchor == Some(DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::ToolSettings })));
        }
    }
    pub fn button_in_hit(button: &gtk::Button, visual: Bounds, hit: Bounds) {
        button.set_margin_start((visual.x.round() - hit.x.round()) as i32);
        button.set_margin_end(((hit.x + hit.width).round() - (visual.x + visual.width).round()) as i32);
        button.set_margin_top((visual.y.round() - hit.y.round()) as i32);
        button.set_margin_bottom(((hit.y + hit.height).round() - (visual.y + visual.height).round()) as i32);
    }
    pub fn allocate(&self, w: &Workspace, p: &PhoneLayout) {
        let invalid = self.contact.borrow().as_ref().is_some_and(|(contact, _)| !contact.valid(p, self.tools.borrow().iter().map(|(tile, _, _)| tile)));
        if invalid { self.cancel_contact(w); }
        let tool_bounds = {
            let active = self.contact.borrow();
            let lifted = active.as_ref().and_then(|(contact, _)| contact.lifted());
            let color = w.palette.get().map_or([48,48,48], |palette| palette.panel.0);
            self.root.imp().lifted.replace(lifted.map(|i| (self.tools.borrow()[i].1.root(),
                gdk::RGBA::new(color[0] as f32 / 255., color[1] as f32 / 255., color[2] as f32 / 255., 1.))));
            active.as_ref().map_or(p.tools, |(contact, _)| contact.geometry(p))
        };
        let vertical = p.edge != Edge::Top;
        for (index, (tile, item, _)) in self.tools.borrow().iter().enumerate() {
            if tile.control == ToolbarControl::Divider {
                item.root().set_can_target(true);
                if let Some(line) = item.button().child().and_downcast::<gtk::Separator>() {
                    crate::tiles::orient_divider(&line, if vertical { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
                }
            } else {
                Self::button_in_hit(&item.button(), tool_bounds[index], if self.root.imp().lifted.borrow().is_some() { tool_bounds[index] } else { p.tool_hits[index] });
            }
            let size = p.icon.round().max(1.) as i32;
            if let Some(content) = customization::tool_button_content(&item.button()) {
                if let Some(image) = content.downcast_ref::<gtk::Image>() {
                    if image.pixel_size() != size { image.set_pixel_size(size); }
                } else if let Some(pair) = content.downcast_ref::<crate::display_color::ColorPair>() { pair.set_size(size); }
            }
        }
        let tile = p.tile.round().max(1.) as i32;
        if let Some(item) = self.settings.borrow().as_ref() {
            Self::button_in_hit(&item.button(), p.settings, p.settings_hit);
            if let Some(image) = customization::tool_button_content(&item.button()).and_downcast::<gtk::Image>() { image.set_pixel_size(p.icon.round().max(1.) as i32); }
        }
        w.zen_capy.set_size_request(tile, tile);
        Self::button_in_hit(&w.zen_capy, p.capy, p.capy_target);
        if let Some(image) = w.zen_capy.child().and_downcast::<gtk::Image>() {
            let size = p.capy_icon.round().max(1.) as i32;
            if image.pixel_size() != size { image.set_pixel_size(size); }
        }
        let axis = if vertical { Axis::Vertical } else { Axis::Horizontal };
        for slider in self.sliders.borrow().iter() { slider.root.set_presentation(axis, TileStyle::Medium); }
        let mut changed = false;
        let mut geometry = self.root.imp().geometry.borrow_mut();
        let mut native_indices = [0; 2];
        for ((child, bounds), role) in self.root.imp().children.borrow().iter().zip(geometry.iter_mut()).zip(self.children.borrow().iter()) {
            let b = match *role {
                Child::Chip(index) => Some(if index < 2 { p.chips[index] } else { p.bars[index - 2] }),
                Child::Title => Some(p.title),
                Child::Settings => Some(p.settings_hit),
                Child::NativeGroup(side) => (!vertical).then_some(p.controls[side]),
                Child::NativeButton(side) => {
                    if !vertical || child.downcast_ref::<gtk::WindowControls>().unwrap().is_empty() { None }
                    else {
                        let index = native_indices[side];
                        native_indices[side] += 1;
                        p.native_control(side, index)
                    }
                }
                Child::Tool(index, divider) => Some(if self.root.imp().lifted.borrow().is_some() || divider { tool_bounds[index] } else { p.tool_hits[index] }),
                Child::Slider(index) => Some([p.size, p.strength][index]),
            };
            let b = b.filter(|b| b.width > 0. && b.height > 0.);
            changed |= child.is_child_visible() != b.is_some();
            child.set_child_visible(b.is_some());
            if let Some(b) = b && *bounds != b {
                *bounds = b;
                changed = true;
            }
        }
        if changed { self.root.queue_allocate(); }
    }
}
