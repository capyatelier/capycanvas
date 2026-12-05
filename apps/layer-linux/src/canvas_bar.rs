//! Native projection of the shared canvas action bar: a glass panel beside the
//! selection, transform box or placed image. Contents, placement and edit
//! validation come from shared Rust; this widget only measures and presents.
use crate::workspace::{
    Workspace,
    toolbar_components::{Field, action_button, segment_buttons},
};
use gtk::{glib, prelude::*};
use layer_ui::{
    Bounds, CANVAS_BAR_REAPPEAR_MS, CanvasBarItem, CanvasBarLayout, CanvasBarMeasure,
    CanvasBarPresentation, CanvasBarView, ToolOption, UiAction,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const GAP: i32 = layer_ui::TILE_GAP as i32;

pub struct CanvasBar {
    pub root: gtk::Box,
    label: gtk::Label,
    items: gtk::Box,
    more: gtk::MenuButton,
    completion: gtk::Box,
    menu: gtk::PopoverMenu,
    view: RefCell<Option<CanvasBarView>>,
    fields: RefCell<Vec<(gtk::Widget, Option<Field>)>>,
    updating: Cell<bool>,
    layout: Cell<Option<CanvasBarLayout>>,
    suppressed: Cell<bool>,
    hold: Cell<Option<(layer_ui::CanvasBarContext, u32)>>,
    reappear: RefCell<Option<glib::SourceId>>,
}

fn same_schema(a: &CanvasBarView, b: &CanvasBarView) -> bool {
    let same = |x: &[CanvasBarItem], y: &[CanvasBarItem]| {
        x.len() == y.len()
            && x.iter().zip(y).all(|(x, y)| {
                x.menu == y.menu && x.separated == y.separated && x.icon_only == y.icon_only && x.option.same_schema(&y.option)
            })
    };
    a.context == b.context && same(&a.items, &b.items) && same(&a.completion, &b.completion)
}

impl CanvasBar {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        root.set_widget_name("canvas-action-bar");
        root.add_css_class("dock-panel");
        root.add_css_class("canvas-action-bar");
        root.set_visible(false);
        root.update_property(&[gtk::accessible::Property::Label("Canvas actions")]);
        let label = gtk::Label::new(None);
        label.add_css_class("canvas-action-bar-label");
        label.set_visible(false);
        let items = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        let more = gtk::MenuButton::new();
        more.set_child(Some(&crate::icons::image("layer-more-symbolic")));
        more.set_widget_name("canvas-bar-more");
        more.set_tooltip_text(Some("More"));
        more.update_property(&[gtk::accessible::Property::Label("More")]);
        more.add_css_class("flat");
        more.set_focus_on_click(false);
        more.set_can_focus(false);
        let completion = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        root.append(&label);
        root.append(&items);
        root.append(&more);
        root.append(&completion);
        let menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        crate::menu_presentation::configure(&menu,layer_ui::MenuTarget::CanvasBar,None);
        more.set_popover(Some(&menu));
        Self {
            root,
            label,
            items,
            more,
            completion,
            menu,
            view: RefCell::new(None),
            fields: RefCell::new(Vec::new()),
            updating: Cell::new(false),
            layout: Cell::new(None),
            suppressed: Cell::new(false),
            hold: Cell::new(None),
            reappear: RefCell::new(None),
        }
    }

    pub fn bind(&self, workspace: &Rc<Workspace>) {
        workspace.watch_popover(self.menu.upcast_ref());
        self.menu.connect_show(glib::clone!(
            #[weak]
            workspace,
            move |_| workspace.populate_canvas_bar_menu()
        ));
    }

    pub fn fill_menu(&self, workspace: &Rc<Workspace>, menu: layer_ui::ContextMenu) {
        workspace.populate_workspace_menu(&self.menu, menu);
    }

    #[cfg(test)]
    pub fn menu_open(&self) -> bool {
        self.menu.is_visible()
    }

    pub fn context_menu_request(&self) -> Option<(layer_ui::CanvasBarContext, usize)> {
        let view = self.view.borrow();
        let view = view.as_ref()?;
        Some((view.context, self.layout.get().map_or(0, |l| l.items)))
    }

    /// Allocated bounds in workspace coordinates, kept while suppressed so
    /// hiding and showing never reallocates the workspace.
    pub fn bounds(&self) -> Option<Bounds> {
        self.view
            .borrow()
            .is_some()
            .then(|| self.layout.get().map(|l| l.bounds))
            .flatten()
    }

    /// Bounds while the bar can be seen and touched.
    pub fn visible_bounds(&self) -> Option<Bounds> {
        self.bounds().filter(|_| !self.suppressed.get())
    }

    fn present(&self) {
        let shown = !self.suppressed.get();
        self.root.set_opacity(if shown { 1. } else { 0. });
        self.root.set_can_target(shown);
    }

    pub fn refresh(&self, workspace: &Rc<Workspace>, view: Option<&CanvasBarView>) {
        let rebuild = match (self.view.borrow().as_ref(), view) {
            (Some(old), Some(new)) => !same_schema(old, new),
            (None, None) => false,
            _ => true,
        };
        self.updating.set(true);
        if rebuild {
            self.rebuild(workspace, view);
        }
        if let Some(view) = view {
            self.label.set_label(view.label.as_deref().unwrap_or_default());
            self.label.set_visible(view.label.is_some());
            let localization = workspace.localization();
            let more = localization.text(layer_ui::MessageId::COMMON_MORE);
            self.more.set_tooltip_text(Some(&more));
            self.more.update_property(&[gtk::accessible::Property::Label(&more)]);
            for ((_, field), item) in self.fields.borrow().iter().zip(view.items.iter().chain(&view.completion)) {
                if let Some(field) = field {
                    if let (Field::Menu(button, image, text), Some(dropdown)) = (field, item.dropdown()) {
                        button.set_sensitive(dropdown.enabled);
                        button.set_tooltip_text(Some(dropdown.tooltip));
                        button.update_property(&[gtk::accessible::Property::Label(dropdown.label)]);
                        let current = crate::icons::name(image);
                        let icon = current.as_deref().and_then(|s| s.strip_prefix("layer-")).and_then(|s| s.strip_suffix("-symbolic"));
                        if icon != dropdown.icon {
                            crate::icons::set(image, dropdown.icon.map(|id| format!("layer-{id}-symbolic")).as_deref());
                        }
                        if text.text() != dropdown.caption { text.set_text(dropdown.caption); }
                        text.set_visible(!item.icon_only);
                        continue;
                    }
                    field.update(&item.option, &localization);
                    if let Field::Action(button) = field
                        && let Some(label) = button.child().and_then(|row| row.last_child()).and_downcast::<gtk::Label>()
                    {
                        label.set_text(&item.label);
                    }
                }
            }
        }
        self.updating.set(false);
        *self.view.borrow_mut() = view.cloned();
        self.measure(workspace);
    }

    fn rebuild(&self, workspace: &Rc<Workspace>, view: Option<&CanvasBarView>) {
        self.menu.popdown();
        for container in [&self.items, &self.completion] {
            while let Some(child) = container.first_child() {
                container.remove(&child);
            }
        }
        self.fields.borrow_mut().clear();
        let Some(view) = view else {
            return;
        };
        self.label.set_label(view.label.as_deref().unwrap_or_default());
        self.label.set_visible(view.label.is_some());
        for (container, items) in [(&self.items, &view.items), (&self.completion, &view.completion)] {
            for item in items {
                let (widget, field) = build(workspace, view.context, item);
                let widget = if item.separated {
                    let group = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
                    group.append(&crate::tiles::divider_slot(gtk::Orientation::Horizontal));
                    group.append(&widget);
                    group.upcast()
                } else {
                    widget
                };
                container.append(&widget);
                self.fields.borrow_mut().push((widget, field));
            }
        }
    }

    fn measure(&self, workspace: &Rc<Workspace>) {
        let Some(view) = self.view.borrow().clone() else {
            self.apply(workspace, None);
            return;
        };
        let width = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).1 as f32;
        let fields = self.fields.borrow();
        for (field, _) in fields.iter() {
            field.set_visible(true);
        }
        let (items, completion) = fields.split_at(view.items.len());
        let height = fields
            .iter()
            .map(|(w, _)| w)
            .chain([self.more.upcast_ref::<gtk::Widget>()])
            .map(|w| w.measure(gtk::Orientation::Vertical, -1).1)
            .max()
            .unwrap_or(0) as f32;
        let measure = CanvasBarMeasure {
            context: view.context,
            label: if view.label.is_some() { width(self.label.upcast_ref()) } else { 0. },
            items: items.iter().map(|(w, _)| width(w)).collect(),
            completion: completion.iter().map(|(w, _)| width(w)).collect(),
            more: width(self.more.upcast_ref()),
            height,
            gap: GAP as f32,
            padding: 0.,
        };
        for (index, (field, _)) in fields.iter().enumerate() {
            field.set_visible(index >= view.items.len() || self.layout.get().is_none_or(|layout| index < layout.items));
        }
        drop(fields);
        let result = workspace.gpu.borrow_mut().as_mut()
            .map(|g| g.session.dispatch(UiAction::MeasureCanvasBar { measure }));
        if let Some(result) = result { workspace.changed(result); }
    }

    pub fn apply(&self, workspace: &Rc<Workspace>, presentation: Option<&CanvasBarPresentation>) {
        let presentation = presentation.filter(|p| self.view.borrow().as_ref().is_some_and(|v| v.context == p.context));
        let layout = presentation.and_then(|p| p.layout);
        let allocation = layout.or_else(|| presentation
            .filter(|p| self.hold.get().is_some_and(|(context, _)| context == p.context))
            .and_then(|_| self.layout.get()));
        if self.layout.get() == allocation
            && self.hold.get() == presentation.map(|p| (p.context, p.hold))
            && self.suppressed.get() == layout.is_none()
            && self.root.is_visible() == allocation.is_some() {
            return;
        }
        let visible_bounds = self.visible_bounds();
        if let Some(presentation) = presentation {
            if layout.is_some() {
                self.hold.set(Some((presentation.context, presentation.hold)));
                if let Some(source) = self.reappear.borrow_mut().take() { source.remove(); }
                self.suppressed.set(false);
            } else {
                self.hold(workspace, presentation.context, presentation.hold);
                if !self.suppressed.replace(true) { self.menu.popdown(); }
            }
        } else {
            self.hold.set(None);
            self.suppressed.set(true);
            if let Some(source) = self.reappear.borrow_mut().take() { source.remove(); }
        }
        if let Some(layout) = layout {
            let items = self.view.borrow().as_ref().map_or(0, |v| v.items.len());
            for (index, (field, _)) in self.fields.borrow().iter().take(items).enumerate() {
                field.set_visible(index < layout.items);
            }
        }
        let changed = self.layout.replace(allocation) != allocation;
        self.root.set_visible(allocation.is_some());
        self.present();
        if changed || self.visible_bounds() != visible_bounds {
            workspace.place_notice();
        }
        if changed {
            workspace.queue_surface_allocate();
        }
    }

    fn hold(&self, workspace: &Rc<Workspace>, context: layer_ui::CanvasBarContext, hold: u32) {
        if self.hold.replace(Some((context, hold))) == Some((context, hold)) {
            return;
        }
        if let Some(source) = self.reappear.borrow_mut().take() {
            source.remove();
        }
        if !self.suppressed.replace(true) {
            self.menu.popdown();
            self.present();
        }
        if hold % 2 == 1 {
            return;
        }
        let source = glib::timeout_add_local_once(
            std::time::Duration::from_millis(CANVAS_BAR_REAPPEAR_MS.into()),
            glib::clone!(
                #[weak]
                workspace,
                move || {
                    let bar = &workspace.canvas_bar;
                    bar.reappear.borrow_mut().take();
                    workspace.dispatch(UiAction::RevealCanvasBar { context, hold });
                }
            ),
        );
        *self.reappear.borrow_mut() = Some(source);
    }
}

fn build(
    workspace: &Rc<Workspace>,
    context: layer_ui::CanvasBarContext,
    item: &CanvasBarItem,
) -> (gtk::Widget, Option<Field>) {
    let send = glib::clone!(
        #[weak]
        workspace,
        move |action: UiAction| {
            if !workspace.canvas_bar.updating.get() {
                workspace.dispatch(UiAction::CanvasBarEdit { context, action: Box::new(action) });
            }
        }
    );
    let unfocused = |widget: &gtk::Widget| {
        widget.set_focus_on_click(false);
        widget.set_can_focus(false);
    };
    if let Some(dropdown) = item.dropdown()
        && let Some(id) = dropdown.menu.dropdown_id()
    {
        let (button, image, text) = menu_button(workspace, context, id, dropdown.label, item.icon_only);
        let kind = if item.menu.is_some() { "menu" } else { "choice" };
        button.set_widget_name(&format!("canvas-bar-{kind}-{id}"));
        unfocused(button.upcast_ref());
        return (button.clone().upcast(), Some(Field::Menu(button, image, text)));
    }
    match &item.option {
        ToolOption::Action { state, checkable } => {
            let button = action_button(state, *checkable, (!item.icon_only).then_some(&*item.label), send);
            button.set_widget_name(&format!("canvas-bar-{:?}", state.id));
            unfocused(button.upcast_ref());
            button.add_css_class(if item.accent { "suggested-action" } else { "flat" });
            if !item.icon_only {
                button.add_css_class("text-tile");
            }
            (button.clone().upcast(), Some(Field::Action(button)))
        }
        ToolOption::Choice { id, label, segmented: true, items, .. } => {
            let segments = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            segments.set_widget_name(&format!("canvas-bar-choice-{id}"));
            segments.set_valign(gtk::Align::Center);
            let buttons = segment_buttons(&segments, label, items, true, send);
            buttons.iter().for_each(|button| unfocused(button.upcast_ref()));
            (segments.upcast(), Some(Field::Segments(buttons)))
        }
        ToolOption::Choice { .. } | ToolOption::Checklist { .. } | ToolOption::Gradient(_) | ToolOption::Numeric(_) | ToolOption::Range { .. } => (gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast(), None),
    }
}

/// A dropdown whose popover the shared bar menu `id` fills when it opens.
fn menu_button(
    workspace: &Rc<Workspace>,
    context: layer_ui::CanvasBarContext,
    id: &'static str,
    label: &str,
    tile: bool,
) -> (gtk::MenuButton, gtk::Image, gtk::Label) {
    let button = gtk::MenuButton::new();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button.set_tooltip_text(Some(label));
    button.set_always_show_arrow(!tile);
    button.add_css_class("flat");
    let (image, text) = (gtk::Image::new(), gtk::Label::new(None));
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&image);
    content.append(&text);
    if tile {
        content.set_halign(gtk::Align::Center);
        button.set_child(Some(&crate::workspace::tool_group_overlay(Some(content.upcast_ref()))));
    } else {
        button.add_css_class("text-tile");
        button.set_child(Some(&content));
    }
    let popover = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
    crate::menu_presentation::configure(&popover,layer_ui::MenuTarget::CanvasBar,None);
    button.set_popover(Some(&popover));
    workspace.watch_popover(popover.upcast_ref());
    popover.connect_show(glib::clone!(
        #[weak]
        workspace,
        move |popover| workspace.populate_canvas_bar_choice(popover, context, id)
    ));
    (button, image, text)
}
