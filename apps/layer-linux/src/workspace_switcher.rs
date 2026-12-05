//! Configurable header choices use normal workspace switching and ownership.
use super::*;
use layer_workspace::DEFAULT_WORKSPACES;

pub(super) struct Popup {
    widget: glib::WeakRef<gtk::PopoverMenu>,
    compact: bool,
    published: layer_ui::ContextMenu,
}

fn menu_changes(previous: &layer_ui::ContextMenu, next: &layer_ui::ContextMenu) -> (bool, bool) {
    fn sections(previous: &[Vec<layer_ui::ContextMenuItem>], next: &[Vec<layer_ui::ContextMenuItem>]) -> (bool, bool) {
        if previous.len() != next.len() { return (true, true); }
        let mut changed = (false, false);
        for (previous, next) in previous.iter().zip(next) {
            if previous.len() != next.len() { return (true, true); }
            for (previous, next) in previous.iter().zip(next) {
                let children = sections(&previous.sections, &next.sections);
                changed.1 |= children.1 || previous.label != next.label || previous.bindings != next.bindings;
                changed.0 |= children.0 || previous.enabled != next.enabled || previous.selected != next.selected || previous.action != next.action;
            }
        }
        (changed.0 || changed.1, changed.1)
    }
    let changed = sections(&previous.sections, &next.sections);
    let title = previous.title != next.title;
    (changed.0 || title, changed.1 || title)
}

fn sync_menu(previous: &gtk::gio::Menu, next: &gtk::gio::MenuModel) {
    let attributes = ["label", "action", "target", "icon", "custom", "accel"];
    let links = [gtk::gio::MENU_LINK_SECTION, gtk::gio::MENU_LINK_SUBMENU];
    let same_items = previous.n_items() == next.n_items() && (0..next.n_items()).all(|index| {
        attributes.iter().all(|name| previous.item_attribute_value(index, name, None) == next.item_attribute_value(index, name, None))
            && links.iter().all(|name| previous.item_link(index, name).is_some() == next.item_link(index, name).is_some())
    });
    if !same_items {
        previous.remove_all();
        for index in 0..next.n_items() { previous.append_item(&gtk::gio::MenuItem::from_model(next, index)); }
        return;
    }
    for index in 0..next.n_items() {
        for name in links {
            if let (Some(previous), Some(next)) = (previous.item_link(index, name).and_downcast::<gtk::gio::Menu>(), next.item_link(index, name)) {
                sync_menu(&previous, &next);
            }
        }
    }
}

fn menu_label(widget: &gtk::Widget) -> Option<glib::GString> {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() { return Some(label.text()); }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if let Some(label) = menu_label(&widget) { return Some(label); }
    }
    None
}

fn menu_rows(widget: &gtk::Widget, rows: &mut Vec<(gtk::Widget, glib::GString)>) {
    let count = rows.len();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        menu_rows(&widget, rows);
    }
    if rows.len() == count && widget.is_mapped() && widget.is_focusable()
        && let Some(label) = menu_label(widget) { rows.push((widget.clone(), label)); }
}

pub(super) fn build() -> (gtk::Box, gtk::Box, gtk::MenuButton) {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    root.set_widget_name("workspace-switcher");
    root.add_css_class("workspace-switcher");
    root.add_css_class("choice-well");
    root.set_valign(gtk::Align::Center);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let scroll = crate::input::pen_scroller(
        gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .max_content_width(layer_ui::WORKSPACE_SWITCHER_MAX_CONTENT_WIDTH as i32)
            .child(&buttons)
            .build(),
    );
    root.append(&scroll);
    let options = gtk::MenuButton::builder()
        .child(&crate::icons::image("layer-more-small-symbolic"))
        .build();
    options.set_widget_name("workspace-switcher-options");
    options.add_css_class("workspace-options");
    root.append(&options);
    (root, buttons, options)
}

impl NativeWorkspaces {
    pub fn switcher_popup(&self, w: &Rc<Workspace>) -> gtk::PopoverMenu {
        let popup = gtk::PopoverMenu::from_model(gtk::gio::MenuModel::NONE);
        crate::menu_presentation::configure(&popup,layer_ui::MenuTarget::Button,None);
        popup.set_widget_name("workspace-switcher-popup");
        self.populate_switcher_menu(w, &popup, true, true);
        self.track_popup(&popup, true);
        w.watch_popover(popup.upcast_ref());
        popup
    }

    fn options_popup(&self, w: &Rc<Workspace>) -> gtk::PopoverMenu {
        let popup = gtk::PopoverMenu::from_model(gtk::gio::MenuModel::NONE);
        crate::menu_presentation::configure(&popup,layer_ui::MenuTarget::Button,None);
        popup.set_widget_name("workspace-switcher-options-popup");
        popup.add_css_class("workspace-visibility-menu");
        self.populate_switcher_menu(w, &popup, false, true);
        self.track_popup(&popup, false);
        w.watch_popover(popup.upcast_ref());
        popup
    }

    fn populate_switcher_menu(&self, w: &Rc<Workspace>, popup: &gtk::PopoverMenu, compact: bool, layout: bool) {
        let view = self.view();
        let states: std::collections::HashMap<_, _> = view.switcher_options.sections.iter().flatten().filter_map(|item| {
            let Some(UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::ShowInSwitcher { id, .. } }) = &item.action else { return None; };
            Some((id.clone(), (item.selected.unwrap_or(false), item.enabled)))
        }).collect();
        let menu = if compact { view.switcher_menu } else { view.switcher_options };
        let page = popup.visible_submenu();
        let focused = gtk::prelude::GtkWindowExt::focus(&w.window).filter(|widget| widget.is_ancestor(popup));
        let mut rows = Vec::new();
        if layout { menu_rows(popup.upcast_ref(), &mut rows); }
        let focus_row = focused.as_ref().and_then(|focused| rows.iter().position(|(row, _)| row == focused))
            .map(|index| (index, rows[index].1.clone()));
        if !layout {
            w.workspace_switcher_menu_model(popup, menu);
            crate::text_language::visit(popup.upcast_ref(), &mut |widget| {
                if let Some(check) = widget.downcast_ref::<gtk::CheckButton>()
                    && let Some((selected, enabled)) = check.widget_name().strip_prefix("workspace-visibility-").and_then(|id| states.get(id))
                {
                    check.set_active(*selected);
                    check.update_state(&[gtk::accessible::State::Disabled(!enabled)]);
                    check.set_opacity(if *enabled { 1. } else { 0.5 });
                }
            });
            if let Some(focused) = focused.filter(|widget| widget.is_sensitive()) { focused.grab_focus(); }
            return;
        }
        let (model, checks) = w.workspace_switcher_menu_model(popup, menu);
        if let Some(previous) = popup.menu_model().and_downcast::<gtk::gio::Menu>() { sync_menu(&previous, model.upcast_ref()); }
        else { popup.set_menu_model(Some(&model)); }
        let mut menus = Vec::new();
        crate::text_language::visit(popup.upcast_ref(), &mut |widget| {
            if let Some(menu) = widget.downcast_ref::<gtk::PopoverMenu>() { menus.push(menu.clone()); }
        });
        let mut existing = std::collections::HashSet::new();
        crate::text_language::visit(popup.upcast_ref(), &mut |widget| { if widget.is::<gtk::CheckButton>() { existing.insert(widget.widget_name()); } });
        for (id, check) in checks {
            if !existing.contains(&check.widget_name()) { for menu in &menus { if menu.add_child(&check, &id) { break; } } }
        }
        crate::text_language::visit(popup.upcast_ref(), &mut |widget| {
            if let Some(check) = widget.downcast_ref::<gtk::CheckButton>()
                && let Some((selected, enabled)) = check.widget_name().strip_prefix("workspace-visibility-").and_then(|id| states.get(id))
            { check.set_active(*selected); check.update_state(&[gtk::accessible::State::Disabled(!enabled)]); check.set_opacity(if *enabled { 1. } else { 0.5 }); }
        });
        if compact { popup.set_visible_submenu(page.as_deref()); }
        if let Some((index, label)) = focus_row {
            rows.clear();
            menu_rows(popup.upcast_ref(), &mut rows);
            if let Some((row, _)) = rows.get(index).filter(|(row, text)| row.is_sensitive() && *text == label) {
                row.grab_focus();
            }
        }
    }

    fn track_popup(&self, popup: &gtk::PopoverMenu, compact: bool) {
        let view = self.view();
        let menu = if compact { view.switcher_menu } else { view.switcher_options };
        let mut popups = self.switch_popups.borrow_mut();
        popups.retain(|binding| binding.widget.upgrade().is_some_and(|widget| widget != *popup));
        popups.push(Popup { widget: popup.downgrade(), compact, published: menu });
    }

    fn refresh_switcher_popups(&self, w: &Rc<Workspace>, view: &WorkspaceView) {
        self.switch_popups.borrow_mut().retain_mut(|binding| {
            let Some(popup) = binding.widget.upgrade() else { return false; };
            if !popup.is_visible() { return true; }
            let menu = if binding.compact { &view.switcher_menu } else { &view.switcher_options };
            let (changed, layout) = menu_changes(&binding.published, menu);
            if changed {
                self.populate_switcher_menu(w, &popup, binding.compact, layout);
                binding.published = menu.clone();
            }
            true
        });
    }

    pub(crate) fn show_options(&self, w: &Rc<Workspace>, widget: &gtk::Widget, x: f64, y: f64, held: bool) {
        let popup = &self.switch_context;
        self.populate_switcher_menu(w, popup, false, true);
        self.track_popup(popup, false);
        popup.set_autohide(!held);
        let mut picked = widget.pick(x, y, gtk::PickFlags::DEFAULT);
        let source = loop {
            let Some(current) = picked else { break None; };
            if current.is_focusable() { break Some(current); }
            if current == *widget { break None; }
            picked = current.parent();
        };
        *self.switch_context_focus.borrow_mut() = source.or_else(|| gtk::prelude::GtkWindowExt::focus(&w.window)
            .filter(|focus| focus == widget || focus.is_ancestor(widget))
            .or_else(|| widget.is_focusable().then(|| widget.clone())))
            .map(|focus| focus.downgrade());
        w.popup_at(popup.upcast_ref(),widget,[x as f32,y as f32],layer_ui::MenuTarget::WorkspaceOptions);
    }

    pub(crate) fn finish_options_hold(&self, cancelled: bool) {
        let popup = &self.switch_context;
        if popup.is_visible() && !popup.is_autohide() {
            popup.popdown();
            popup.set_autohide(true);
            if !cancelled { popup.popup(); }
        }
    }

    pub(crate) fn install_switcher_context(&self, w: &Rc<Workspace>, widget: &impl IsA<gtk::Widget>) {
        widget.add_css_class("customizable-target");
        let click = gtk::GestureClick::new();
        click.set_button(3);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(glib::clone!(#[weak] w, move |gesture, _, x, y| {
            let Some(widget) = gesture.widget() else { return; };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            w.workspaces.show_options(&w, &widget, x, y, false);
        }));
        widget.add_controller(click);
        let hold = gtk::GestureLongPress::new();
        hold.set_touch_only(false);
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        hold.connect_pressed(glib::clone!(#[weak] w, move |gesture, x, y| {
            if !crate::input::touch_or_pen(gesture) { return; }
            let Some(widget) = gesture.widget() else { return; };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            w.workspaces.show_options(&w, &widget, x, y, true);
        }));
        widget.add_controller(hold);
        let release = gtk::EventControllerLegacy::new();
        release.set_propagation_phase(gtk::PropagationPhase::Capture);
        release.connect_event(glib::clone!(#[weak] w, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            if matches!(event.event_type(), gdk::EventType::TouchEnd | gdk::EventType::TouchCancel | gdk::EventType::ButtonRelease) {
                w.workspaces.finish_options_hold(event.event_type() == gdk::EventType::TouchCancel);
            }
            glib::Propagation::Proceed
        }));
        widget.add_controller(release);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak] w, #[upgrade_or] glib::Propagation::Proceed, move |controller, key, _, modifiers| {
            if key == gdk::Key::Menu || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK)) {
                if let Some(widget) = controller.widget() {
                    w.workspaces.show_options(&w, &widget, 0., widget.height() as f64, false);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        widget.add_controller(keys);
    }

    pub(super) fn bind_switcher(&self, w: &Rc<Workspace>) {
        *self.switch_owner.borrow_mut() = Rc::downgrade(w);
        self.switch_context.set_widget_name("workspace-switcher-options-context");
        self.switch_context.add_css_class("workspace-visibility-menu");
        crate::menu_presentation::configure(&self.switch_context,layer_ui::MenuTarget::WorkspaceOptions,None);
        self.switch_context.connect_closed(glib::clone!(#[weak] w, move |_| {
            if let Some(source) = w.workspaces.switch_context_focus.take().and_then(|source| source.upgrade())
                .filter(|source| source.is_mapped())
                && w.window.visible_dialog().is_none() { source.grab_focus(); }
        }));
        self.switch_options.set_create_popup_func(glib::clone!(#[weak] w, move |button| {
            if w.gpu.borrow().as_ref().is_some_and(|g| g.session.phone_layout().is_some()) {
                button.set_popover(gtk::Popover::NONE);
                button.set_active(false);
                w.phone.workspaces(&w);
                return;
            }
            button.set_popover(Some(&w.workspaces.options_popup(&w)));
        }));
        self.install_switcher_context(w, &self.switcher);
        self.update_switcher();
    }
    pub(super) fn update_switcher(&self) {
        let Some(w) = self.switch_owner.borrow().upgrade() else {
            return;
        };
        let view = self.view();
        self.refresh_switcher_popups(&w, &view);
        self.switch_options.set_tooltip_text(Some(&view.switcher_options_label));
        self.switch_options.update_property(&[gtk::accessible::Property::Label(&view.switcher_options_label)]);
        let ids: Vec<_> = view
            .switcher_display
            .iter()
            .map(|row| row.id.clone())
            .collect();
        let active = view.id.clone();
        let mut buttons = self.switch_buttons.borrow_mut();
        if buttons.iter().map(|(id, _)| id).ne(ids.iter()) {
            let body = &self.switch_body;
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
            buttons.clear();
            for id in &ids {
                let button = gtk::ToggleButton::new();
                let suffix = DEFAULT_WORKSPACES
                    .iter()
                    .find(|(key, _)| *key == id)
                    // Test/accessibility identity follows the stable workspace
                    // ID, not a display label that can be shortened or renamed.
                    .map(|(key, _)| key.rsplit(':').next().unwrap().to_string())
                    .unwrap_or_else(|| id.clone());
                button.set_widget_name(&format!("workspace-switch-{suffix}"));
                button.set_group(buttons.first().map(|(_, b)| b));
                let label = gtk::Label::new(None);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(14);
                button.set_child(Some(&label));
                bind_button(&w, &button, id.clone());
                body.append(&button);
                buttons.push((id.clone(), button));
            }
            if active.is_some()
                && ids.first() == active.as_ref()
                && let Some(scroll) = self
                    .switcher
                    .first_child()
                    .and_downcast::<gtk::ScrolledWindow>()
            {
                scroll.hadjustment().set_value(0.);
            }
        }
        for ((id, button), row) in buttons.iter().zip(&view.switcher_display) {
            let name = &row.title;
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_text(name);
            }
            button.set_tooltip_text(Some(&format!("Switch to {name} workspace")));
            button.update_property(&[gtk::accessible::Property::Label(name)]);
            button.set_active(active.as_ref() == Some(id));
        }
        self.switcher.set_visible(view.ready);
        self.switcher
            .set_sensitive(self.controller.borrow().is_some() && view.ready);
    }

    fn switch_to(&self, w: &Rc<Workspace>, id: String) {
        // Both presentations reflect the workspace actually adopted, even if
        // the requested switch fails or focuses a different window.
        self.update_switcher();
        let view = self.view();
        if !view.ready
            || view.busy
            || !self.accepts_input(w)
            || view.id.as_deref() == Some(id.as_str())
        {
            return;
        }
        self.send(w, WorkspaceInput::Switch { id });
    }
}

fn bind_button(w: &Rc<Workspace>, button: &gtk::ToggleButton, id: String) {
    button.connect_clicked(glib::clone!(
        #[weak]
        w,
        move |_| w.workspaces.switch_to(&w, id.clone())
    ));
}
