//! Native projections of shared tool controls and color-wheel geometry.
use crate::display_color::{ColorPatch, ViewColor};
use crate::{
    number_control::NumberControl,
    workspace::{Workspace, selected},
};
use gtk::{glib, prelude::*, subclass::prelude::*};
use layer_ui::{
    ColorAction, ColorPanelLayout, ColorShape, ColorSlot, ColorState,
    ColorWheelGeometry, Theme, ToolSetItem, ToolSetView, UiAction,
    ToolActionGroup, UiState,
};

/// A body can be projected in a dock or a tool drawer without reparenting the
/// other view. Preview textures are shared by the existing immutable cache.
pub struct ToolSet {
    pub root: crate::dialog_content::DialogContent,
    group_rows: Rc<Cell<bool>>,
    panel: layer_ui::Panel,
    groups: gtk::FlowBox,
    divider: gtk::Separator,
    list: gtk::Box,
    pub group_buttons: RefCell<Vec<gtk::Button>>,
    pub buttons: RefCell<Vec<(ToolSetItem, gtk::Button, Option<gtk::Picture>)>>,
    view: Rc<RefCell<ToolSetView>>,
    theme: Cell<Option<Theme>>,
    swatch_tick: Rc<RefCell<Option<gtk::TickCallbackId>>>,
    context: gtk::PopoverMenu,
    chosen: Cell<Option<u32>>,
}
impl Drop for ToolSet {
    fn drop(&mut self) {
        self.context.unparent();
    }
}
thread_local! { static SWATCHES: RefCell<std::collections::HashMap<u32, (u64, Theme, gtk::gdk::Paintable)>> = Default::default(); }
fn poll_swatches(w: &Rc<Workspace>, rows: &[(u32, gtk::Picture)], theme: Theme) -> bool {
    let ink = if theme == Theme::Dark { gtk::gdk::RGBA::new(0.965, 0.961, 0.957, 1.) } else { gtk::gdk::RGBA::new(0.141, 0.122, 0.192, 1.) };
    SWATCHES.with_borrow_mut(|swatches| {
        let mut pending = false;
        for (id, picture) in rows {
            let known = swatches.get(id).filter(|(_, drawn, _)| *drawn == theme).map(|(request, ..)| *request);
            let Some(Ok(stamp)) = w.gpu.borrow_mut().as_mut().map(|gpu| gpu.session.brush_swatch(*id, known)) else { continue };
            let Some(stamp) = stamp else { pending = true; continue };
            pending |= stamp.pending;
            if !stamp.alpha.is_empty() {
                swatches.insert(*id, (stamp.request_id, theme, crate::previews::mask_swatch(stamp.width, stamp.height, stamp.alpha, ink)));
            }
            if let Some((_, drawn, swatch)) = swatches.get(id)
                && *drawn == theme && picture.paintable().as_ref() != Some(swatch) {
                picture.set_paintable(Some(swatch));
            }
        }
        pending
    })
}
impl ToolSet {
    pub fn new() -> Self {
        Self::for_panel(layer_ui::Panel::Brushes)
    }
    pub fn for_panel(panel: layer_ui::Panel) -> Self {
        let root = crate::dialog_content::new(gtk::Orientation::Vertical, layer_ui::PANEL_GROUP_SPACING as i32);
        let groups = gtk::FlowBox::builder()
            .homogeneous(false)
            .min_children_per_line(1)
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(2)
            .row_spacing(2)
            .build();
        groups.add_css_class("tool-groups");
        let group_rows = Rc::new(Cell::new(false));
        crate::dialog_content::on_resize(&root, glib::clone!(#[weak] groups, #[strong] group_rows, move |width| {
            let natural = std::iter::successors(groups.first_child(), |child| child.next_sibling())
                .filter(|child| child.is_visible()).map(|child| child.measure(gtk::Orientation::Horizontal, -1).1 as f32).collect::<Vec<_>>();
            let columns = layer_ui::tool_set_columns(width as f32, &natural, group_rows.get());
            let count = (columns.len() as u32).max(1);
            if count > groups.max_children_per_line() { groups.set_max_children_per_line(count); }
            if groups.min_children_per_line() != count { groups.set_min_children_per_line(count); }
            if groups.max_children_per_line() != count { groups.set_max_children_per_line(count); }
        }));
        let divider = gtk::Separator::builder().orientation(gtk::Orientation::Horizontal)
            .margin_start(4).margin_end(4).visible(false).build();
        divider.set_widget_name("tool-set-divider");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        root.append(&groups);
        root.append(&divider);
        root.append(&list);
        let context = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        context.set_widget_name("tool-set-brush-menu");
        context.set_parent(&root);
        Self {
            root,
            group_rows,
            panel,
            groups,
            divider,
            list,
            group_buttons: RefCell::default(),
            buttons: RefCell::default(),
            view: Rc::default(),
            theme: Cell::new(None),
            swatch_tick: Rc::default(),
            context,
            chosen: Cell::new(None),
        }
    }
    #[cfg(test)]
    pub(crate) fn context_menu(&self) -> gtk::PopoverMenu {
        self.context.clone()
    }
    fn brush_menu(&self, workspace: &Rc<Workspace>, button: &gtk::Button, id: u32) {
        let open = glib::clone!(#[weak] workspace, #[strong(rename_to = shown)] self.view, #[weak(rename_to = context)] self.context, #[upgrade_or] false, move |anchor: &gtk::Widget, x: f64, y: f64| {
            if shown.borrow().edit.is_none() { return false; }
            let Some(menu) = workspace.gpu.borrow().as_ref().and_then(|gpu| gpu.session.brush_menu(id).ok()) else { return false };
            workspace.populate_workspace_menu(&context, menu);
            if let Some(point) = context.parent().and_then(|root| anchor.compute_point(&root, &gtk::graphene::Point::new(x as f32, y as f32))) {
                crate::menu_presentation::configure(&context, layer_ui::MenuTarget::LayerRow, Some(gtk::gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
            }
            context.popup();
            true
        });
        let open = Rc::new(open);
        let click = gtk::GestureClick::new();
        click.set_button(gtk::gdk::BUTTON_SECONDARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(glib::clone!(#[strong] open, move |gesture, _, x, y| {
            if let Some(widget) = gesture.widget() && open(&widget, x, y) { gesture.set_state(gtk::EventSequenceState::Claimed); }
        }));
        button.add_controller(click);
        let hold = gtk::GestureLongPress::new();
        hold.set_touch_only(false);
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        hold.connect_pressed(move |gesture, x, y| {
            if crate::input::touch_or_pen(gesture) && let Some(widget) = gesture.widget() && open(&widget, x, y) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        button.add_controller(hold);
    }
    pub fn refresh_state(&self, workspace: &Rc<Workspace>, state: &UiState) {
        self.refresh(workspace, state.tool_panel(self.panel), state.theme, false);
    }
    pub fn refresh(&self, workspace: &Rc<Workspace>, view: &ToolSetView, theme: Theme, sets_column: bool) {
        let presentation = view.presentation(self.panel, sets_column);
        self.group_rows.set(presentation.groups_are_rows);
        self.list.set_visible(presentation.subtools_visible);
        let view = ToolSetView { edit: view.edit.clone(), groups: presentation.groups.to_vec(), subtools: presentation.subtools.to_vec() };
        let same = |a: &[ToolSetItem], b: &[ToolSetItem]| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.label == b.label
                        && a.action == b.action
                        && a.icon == b.icon
                        && a.preview == b.preview
                })
        };
        self.groups.set_visible(!view.groups.is_empty());
        self.divider.set_visible(self.groups.is_visible() && self.list.is_visible() && !view.subtools.is_empty());
        let previous = self.view.borrow();
        if !same(&previous.groups, &view.groups) {
            while let Some(child) = self.groups.first_child() {
                self.groups.remove(&child);
            }
            let mut buttons = self.group_buttons.borrow_mut();
            buttons.clear();
            for item in &view.groups {
                let button = workspace.action_button(&item.label, item.action.clone());
                button.add_css_class("flat");
                button.add_css_class("tool-group");
                let media = presentation.groups_are_rows;
                if media { button.set_widget_name(&format!("{}-{}", if self.panel == layer_ui::Panel::SculptSets { "sculpt-set" } else { "brush-set" }, item.icon)); }
                button.set_size_request(
                    presentation.group_min_width as i32,
                    presentation.group_height as i32,
                );
                let content = aligned_icon_label(&item.label, item.icon, 0.0);
                if let Some(label) = content.last_child().and_downcast::<gtk::Label>() {
                    if media { label.set_wrap(true); label.set_wrap_mode(gtk::pango::WrapMode::Word); label.set_width_chars(1); }
                    else { label.set_max_width_chars(-1); }
                }
                button.set_child(Some(&content));
                if let Some(grab) = layer_ui::BubbleGrab::for_choice(&item.action) {
                    workspace.register_tear(&button, grab);
                }
                self.groups.insert(&button, -1);
                buttons.push(button);
            }
        }
        let rebuild = !same(&previous.subtools, &view.subtools);
        if rebuild {
            while let Some(child) = self.list.first_child() {
                self.list.remove(&child);
            }
            let mut buttons = self.buttons.borrow_mut();
            buttons.clear();
            for item in &view.subtools {
                let button = if let UiAction::SelectBrush { id } = item.action {
                    let button = gtk::Button::with_label(&item.label);
                    workspace.bind_action_tooltip(&button, item.action.clone());
                    let (shown, action) = (self.view.clone(), item.action.clone());
                    button.connect_clicked(glib::clone!(#[weak] workspace, move |_| {
                        let tap = shown.borrow().subtools.iter()
                            .find(|item| item.action == action)
                            .map_or_else(|| action.clone(), |item| item.tap_action().clone());
                        workspace.dispatch(tap);
                    }));
                    self.brush_menu(workspace, &button, id);
                    button
                } else { workspace.action_button(&item.label, item.action.clone()) };
                button.add_css_class("flat");
                button.add_css_class("brush-choice");
                let preview = item.preview.map(|id| {
                    button.set_widget_name(&format!("brush-{id}"));
                    button.add_css_class("tool-preview-choice");
                    let preview = gtk::Picture::builder()
                        .can_shrink(true)
                        .content_fit(gtk::ContentFit::Fill)
                        .height_request(layer_ui::TOOL_PREVIEW_METRICS.preview_height as i32)
                        .build();
                    let content: PreviewRow = glib::Object::new();
                    preview.set_parent(&content);
                    let changed = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    changed.set_widget_name("tool-set-changed");
                    changed.add_css_class("brush-setting-dot");
                    changed.set_can_target(false);
                    changed.set_parent(&content);
                    preview_caption(item).set_parent(&content);
                    button.set_child(Some(&content));
                    preview
                });
                if preview.is_none() {
                    button.set_size_request(-1, presentation.plain_height as i32);
                    if let UiAction::Invoke { command } = item.action {
                        button.set_widget_name(&format!("tool-choice-{command:?}"));
                    }
                    button.set_child(Some(&tool_label(item)));
                }
                if let Some(grab) = layer_ui::BubbleGrab::for_choice(&item.action) {
                    workspace.register_tear(&button, grab);
                }
                self.list.append(&button);
                buttons.push((item.clone(), button, preview));
            }
        }
        for (button, item) in self.group_buttons.borrow().iter().zip(&view.groups) {
            selected(button, item.selected);
            show_availability(button, item);
            if item.disabled_reason.is_none() { button.set_tooltip_text(Some(&item.label)); }
        }
        let theme_changed = self.theme.replace(Some(theme)) != Some(theme);
        let mut own = Vec::new();
        for ((_, button, preview), item) in self.buttons.borrow().iter().zip(&view.subtools) {
            selected(button, item.selected);
            show_availability(button, item);
            if matches!(item.action, UiAction::SelectBrush { .. }) && view.edit.is_some() { button.add_css_class("customizable-target"); } else { button.remove_css_class("customizable-target"); }
            if let Some(dot) = button.child().and_then(|row| row.first_child()).and_then(|preview| preview.next_sibling()) {
                dot.set_opacity(if item.changed { 1. } else { 0. });
            }
            match (item.preview, preview) {
                (Some(id), Some(preview)) if id >= layer_ui::OWN_BRUSH_FIRST => own.push((id, preview.clone())),
                (Some(id), Some(preview)) if rebuild || theme_changed => preview.set_paintable(Some(&crate::previews::texture(id, theme))),
                _ => {}
            }
        }
        let chosen = view.subtools.iter().find(|item| item.selected).and_then(|item| match item.action { UiAction::SelectBrush { id } => Some(id), _ => None });
        if self.chosen.replace(chosen) != chosen || rebuild {
            let shown = self.buttons.borrow().iter().zip(&view.subtools).find(|(_, item)| item.selected).map(|((_, button, _), _)| button.clone());
            if let Some(button) = shown { reveal(&button); }
        }
        drop(previous);
        *self.view.borrow_mut() = view;
        if let Some(tick) = self.swatch_tick.take() { tick.remove(); }
        if poll_swatches(workspace, &own, theme) {
            let slot = self.swatch_tick.clone();
            let tick = self.list.add_tick_callback(glib::clone!(#[weak] workspace, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                if poll_swatches(&workspace, &own, theme) { return glib::ControlFlow::Continue; }
                slot.take();
                glib::ControlFlow::Break
            }));
            self.swatch_tick.replace(Some(tick));
        }
    }
}
fn reveal(button: &gtk::Button) {
    let laid_out = Cell::new(false);
    button.add_tick_callback(move |button, _| {
        if !laid_out.replace(true) { return glib::ControlFlow::Continue; }
        if let Some(scroller) = button.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>()
            && let Some(bounds) = button.compute_bounds(&scroller) {
            let adjustment = scroller.vadjustment();
            let (top, bottom) = (f64::from(bounds.y()), f64::from(bounds.y() + bounds.height()));
            if top < 0. { adjustment.set_value(adjustment.value() + top); }
            else if bottom > adjustment.page_size() { adjustment.set_value(adjustment.value() + bottom - adjustment.page_size()); }
        }
        glib::ControlFlow::Break
    });
}
fn show_availability(button: &gtk::Button, item: &ToolSetItem) {
    button.set_sensitive(item.enabled);
    button.set_tooltip_text(item.disabled_reason.as_deref());
    if item.enabled && item.disabled_reason.is_some() { button.add_css_class("unavailable-tool"); } else { button.remove_css_class("unavailable-tool"); }
}
fn tool_label(item: &ToolSetItem) -> gtk::Box {
    let row = icon_label(&item.label, item.icon);
    if let Some(label) = row.last_child().and_downcast::<gtk::Label>() { crate::panel_controls::two_lines(&label); }
    row
}
fn preview_caption(item: &ToolSetItem) -> gtk::Box {
    let height = layer_ui::PANEL_CONTROL_METRICS.control_height as i32;
    let row = gtk::Box::new(gtk::Orientation::Horizontal, layer_ui::PANEL_GROUP_SPACING as i32);
    row.set_can_target(false);
    let icon = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    icon.add_css_class("tool-caption-surface");
    icon.set_size_request(height, height);
    icon.set_halign(gtk::Align::Start);
    icon.set_valign(gtk::Align::Center);
    icon.set_homogeneous(true);
    icon.append(&crate::icons::image(&format!("layer-{}-symbolic", item.icon)));
    row.append(&icon);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    row.append(&spacer);
    let name = gtk::Label::new(Some(&item.label));
    name.add_css_class("tool-caption-surface");
    name.add_css_class("tool-caption-name");
    name.set_valign(gtk::Align::Center);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&name);
    row
}

pub(crate) fn connect_setting(input: &NumberControl, id: &'static str, preview: bool, send: impl Fn(UiAction) + 'static) {
    let send = Rc::new(send);
    if preview { input.connect_edit_phase(glib::clone!(#[strong] send, move |phase| send(UiAction::ToolSettingContact { id: id.into(), phase, value: None }))); }
    input.connect_reset_requested(glib::clone!(#[strong] send, move || send(UiAction::ResetToolSetting { id: id.into() })));
    input.connect_value_changed(move |input| send(UiAction::SetToolSetting { id: id.into(), value: input.value() as f32 }));
}

pub fn icon_label(text: &str, icon: &str) -> gtk::Box {
    aligned_icon_label(text, icon, 0.0)
}

pub(crate) fn aligned_icon_label(text: &str, icon: &str, xalign: f32) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, layer_ui::PANEL_GROUP_SPACING as i32);
    row.set_valign(gtk::Align::Center);
    row.append(&crate::icons::image(&format!("layer-{}-symbolic", icon)));
    let label = gtk::Label::new(Some(text));
    label.set_hexpand(true);
    label.set_xalign(xalign);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(1);
    row.append(&label);
    row
}
mod preview_row {
    use super::*;
    #[derive(Default)]
    pub struct PreviewRow;
    #[glib::object_subclass]
    impl ObjectSubclass for PreviewRow {
        const NAME: &'static str = "CapyPreviewRow";
        type Type = super::PreviewRow;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for PreviewRow {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() { child.unparent(); }
        }
    }
    impl WidgetImpl for PreviewRow {
        fn measure(&self, axis: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
            let obj = self.obj();
            let (minimum, natural, _, _) = obj.last_child().unwrap().measure(axis, size);
            if axis == gtk::Orientation::Horizontal { (minimum, natural, -1, -1) }
            else {
                let [minimum, natural] = layer_ui::TOOL_PREVIEW_METRICS.heights(natural as f32);
                (minimum.ceil() as i32, natural.ceil() as i32, -1, -1)
            }
        }
        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let obj = self.obj();
            let caption = obj.last_child().unwrap();
            let preview = obj.first_child().unwrap();
            let bounds = layer_ui::TOOL_PREVIEW_METRICS.layout(width as f32, height as f32,
                caption.measure(gtk::Orientation::Vertical, width).1 as f32);
            for (widget, bounds) in [(&preview, bounds[0]), (&caption, bounds[1])] {
                widget.allocate(width, bounds.height as i32, -1, Some(gtk::gsk::Transform::new()
                    .translate(&gtk::graphene::Point::new(bounds.x, bounds.y.floor()))));
            }
            if let Some(mark) = mark(&obj) {
                let [mark_width, mark_height] = [gtk::Orientation::Horizontal, gtk::Orientation::Vertical].map(|axis| mark.measure(axis, -1).0);
                let name = caption.last_child().and_then(|name| name.compute_bounds(&caption)).map_or(width as f32, |name| name.x());
                let x = name - layer_ui::PANEL_GROUP_SPACING / 2. - mark_width as f32;
                let y = bounds[1].y.floor() + (bounds[1].height - mark_height as f32) / 2.;
                mark.allocate(mark_width, mark_height, -1, Some(gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x.round(), y.round()))));
            }
        }
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            obj.snapshot_child(&obj.first_child().unwrap(), snapshot);
            obj.snapshot_child(&obj.last_child().unwrap(), snapshot);
            if let Some(mark) = mark(&obj) { obj.snapshot_child(&mark, snapshot); }
        }
    }
    fn mark(row: &super::PreviewRow) -> Option<gtk::Widget> {
        row.first_child().and_then(|preview| preview.next_sibling()).filter(|mark| Some(mark) != row.last_child().as_ref())
    }
}
glib::wrapper! {
    pub struct PreviewRow(ObjectSubclass<preview_row::PreviewRow>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

enum RowWidget {
    Static,
    Heading(gtk::Label),
    Number(NumberControl, Option<crate::brush_settings::PenButton>),
    Range(Rc<crate::range_control::RangeControl>),
    Extra(crate::tool_extra::ExtraField),
    Grid(crate::tool_extra::ExtraField, Vec<NumberControl>),
    Commands(Vec<(gtk::Widget, Option<gtk::Widget>)>),
    Dropdown(gtk::DropDown),
}

pub struct ToolSettings {
    pub root: gtk::Box,
    settings: gtk::Box,
    form: gtk::Box,
    modes: gtk::Box,
    mode_container: gtk::Box,
    extra: gtk::Box,
    picker: crate::color_picker::Settings,
    view: RefCell<Option<layer_ui::ToolPanelView>>,
    rows: RefCell<Vec<RowWidget>>,
    selection_actions: gtk::MenuButton,
    selection_menu: gtk::PopoverMenu,
    selection_bound: Cell<bool>,
    updating: Rc<Cell<bool>>,
}
impl ToolSettings {
    pub fn new() -> Self {
        let localization = crate::launch_localization();
        let root = body();
        root.add_css_class("tool-settings");
        let settings = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        let form = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        let picker = crate::color_picker::Settings::new();
        let mode_container=gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        let modes=gtk::Box::new(gtk::Orientation::Horizontal,0);
        modes.set_homogeneous(true);
        modes.set_widget_name("selection-mode-row");
        modes.add_css_class("linked");
        modes.add_css_class("selection-modes");
        modes.update_property(&[gtk::accessible::Property::Label(&ToolActionGroup::SelectionMode.localized_label(localization))]);
        mode_container.append(&modes);
        let selection_menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        crate::menu_presentation::configure(&selection_menu,layer_ui::MenuTarget::Button,None);
        let selection_actions = gtk::MenuButton::builder()
            .label(localization.text(layer_ui::MessageId::MENU_SELECT).as_ref())
            .popover(&selection_menu)
            .build();
        selection_actions.set_widget_name("selection-actions");
        mode_container.append(&selection_actions);
        root.append(&mode_container);
        let extra=gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        settings.append(&extra);
        settings.append(&form);
        root.append(&settings);
        root.append(&picker.root);
        Self {
            root, settings, form, picker, extra, modes, mode_container,
            view: RefCell::default(),
            rows: RefCell::default(),
            selection_actions,
            selection_menu,
            selection_bound: Cell::new(false),
            updating: Rc::new(Cell::new(false)),
        }
    }
    pub(crate) fn set_localization(&self, localization: std::sync::Arc<layer_ui::Localizer>) {
        self.modes.update_property(&[gtk::accessible::Property::Label(&ToolActionGroup::SelectionMode.localized_label(&localization))]);
        self.selection_actions.set_label(&localization.text(layer_ui::MessageId::MENU_SELECT));
        if let Some(view) = self.view.borrow().as_ref() {
            for (row, widget) in view.rows.iter().zip(self.rows.borrow().iter()) {
                if let (layer_ui::ToolPanelRow::Number(n), RowWidget::Number(input, _)) = (row, widget) { input.set_caption(&n.setting.label, "", localization.clone()); }
            }
        }
    }
    pub fn refresh(&self, workspace: &Rc<Workspace>, state: &UiState) {
        use layer_ui::ToolPanelRow as R;
        let view = state.tool_settings_panel();
        let sampler = view.rows.iter().find_map(|row| match row { R::Sampler { source, size } => Some((source.as_ref(), size)), _ => None });
        self.settings.set_visible(sampler.is_none());
        self.extra.set_visible(matches!(view.rows.iter().find(|row| !matches!(row, R::Modes { .. } | R::SelectMenu { .. })), Some(R::Option(_))));
        let modes = view.rows.iter().find_map(|row| match row { R::Modes { label, .. } => Some(label), _ => None });
        self.mode_container.set_visible(modes.is_some());
        if let Some(label) = modes { self.modes.update_property(&[gtk::accessible::Property::Label(label)]); }
        if let Some(label) = view.rows.iter().find_map(|row| match row { R::SelectMenu { label } => Some(label), _ => None }) {
            self.selection_actions.set_label(label);
            self.selection_actions.set_visible(true);
        } else { self.selection_actions.set_visible(false); }
        if !self.selection_bound.replace(true) {
            workspace.watch_popover(self.selection_menu.upcast_ref());
            self.selection_menu.connect_show(glib::clone!(
                #[weak]
                workspace,
                move |menu| {
                    let model = workspace
                        .gpu
                        .borrow()
                        .as_ref()
                        .map(|g| g.session.selection_menu(layer_ui::SelectionMenu::Selection));
                    if let Some(model) = model {
                        workspace.populate_workspace_menu(menu, model);
                    }
                }
            ));
        }
        self.picker.root.set_visible(sampler.is_some());
        if let Some((source, size)) = sampler { self.picker.refresh(workspace, source, size); return; }
        let same = self.view.borrow().as_ref().is_some_and(|old| old.same_schema(&view));
        let held = if same { None } else { self.hold_scroll() };
        self.updating.set(true);
        if !same { self.build(workspace, &view); }
        let old = self.view.take();
        let localization = workspace.localization();
        let refresh_number = |input: &NumberControl, pen: Option<&mut crate::brush_settings::PenButton>, old: &layer_ui::ToolPanelNumber, n: &layer_ui::ToolPanelNumber| {
            let control = &n.setting;
            if old.setting.label != control.label {
                input.set_caption(&control.label, "", localization.clone());
                input.set_tooltip_text(Some(&control.tooltip_localized(&localization)));
            }
            if let Some(pen) = pen { pen.refresh(control); }
            input.set_hint(&control.details.description);
            input.set_band(control.details.pen_range.map(|range| range.map(f64::from)));
            if old.setting.numeric != control.numeric {
                input.set_spec(control.numeric.clone());
                input.fit_spin_width();
            }
            input.set_value(control.value as f64);
        };
        let old_rows = old.as_ref().filter(|_| same).map_or(view.rows.as_slice(), |old| old.rows.as_slice());
        for (index, (row, widget)) in view.rows.iter().zip(self.rows.borrow_mut().iter_mut()).enumerate() {
            let previous = &old_rows[index];
            match (row, widget) {
                (R::Heading { text, .. }, RowWidget::Heading(title)) => title.set_text(text),
                (R::Number(n), RowWidget::Number(input, pen)) => refresh_number(input, pen.as_mut(), match previous { R::Number(old) => old, _ => n }, n),
                (R::Range { bounds, .. }, RowWidget::Range(range)) => {
                    for (i, n) in bounds.iter().enumerate() {
                        refresh_number(&range.inputs[i], None, match previous { R::Range { bounds, .. } => &bounds[i], _ => n }, n);
                    }
                    range.set_values([range.inputs[0].value(), range.inputs[1].value()]);
                }
                (R::Option(option), RowWidget::Extra(field)) => field.refresh(option),
                (R::Grid { choice, numbers }, RowWidget::Grid(field, inputs)) => {
                    field.refresh(choice);
                    for (i, (n, input)) in numbers.iter().zip(inputs.iter()).enumerate() {
                        refresh_number(input, None, match previous { R::Grid { numbers, .. } => numbers.get(i).unwrap_or(n), _ => n }, n);
                    }
                }
                (R::Dropdown { label, items, .. }, RowWidget::Dropdown(dropdown)) => {
                    crate::panel_controls::update_tool_commands(dropdown, items);
                    dropdown.update_property(&[gtk::accessible::Property::Label(label)]);
                    dropdown.set_tooltip_text(Some(label));
                    if let Some(caption) = dropdown.parent().and_then(|row| row.first_child()).and_downcast::<gtk::Label>() { caption.set_label(label); }
                    dropdown.set_sensitive(items.iter().any(|item| item.enabled));
                    dropdown.set_selected(items.iter().position(|item| item.selected).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
                }
                (R::Modes { items, .. } | R::Buttons { items, .. }, RowWidget::Commands(widgets)) => refresh_commands(items, widgets),
                (R::Check(item) | R::Button(item), RowWidget::Commands(widgets)) => refresh_commands(std::slice::from_ref(item), widgets),
                _ => {}
            }
        }
        self.view.replace(Some(view));
        self.updating.set(false);
        if let Some(held) = held { held.restore(&self.root); }
    }
    fn build(&self, workspace: &Rc<Workspace>, view: &layer_ui::ToolPanelView) {
        use layer_ui::ToolPanelRow as R;
        for row in self.rows.take() { if let RowWidget::Range(range) = row { range.retire(); } }
        for container in [&self.extra, &self.form, &self.modes] {
            while let Some(child) = container.first_child() { container.remove(&child); }
        }
        let localization = workspace.localization();
        let inline_labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let inline_values = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let dropdown_labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let context = view.context;
        let send = glib::clone!(#[weak] workspace, move |action: UiAction| workspace.dispatch(UiAction::ToolbarEdit { context, action: Box::new(action) }));
        let number = |n: &layer_ui::ToolPanelNumber| {
            let control = &n.setting;
            let input = if n.entry == layer_ui::ToolPanelEntry::Slider { NumberControl::panel(control.numeric.clone(), &control.label, localization.clone()) }
                else { NumberControl::labeled_inline(control.numeric.clone(), &control.label, &control.tooltip_localized(&localization), &inline_labels, &inline_values, localization.clone()) };
            input.fit_spin_width();
            if n.entry == layer_ui::ToolPanelEntry::Spin { input.set_slider_visible(false); }
            input.set_widget_name(&format!("tool-setting-{}", control.id));
            let pen = (!control.details.dynamics.is_empty() && n.entry == layer_ui::ToolPanelEntry::Slider).then(|| {
                let pen = crate::brush_settings::PenButton::new(control, 2, localization.clone(), Rc::new(glib::clone!(#[weak] workspace, move |action| workspace.dispatch(action))));
                pen.button.set_widget_name(&format!("tool-setting-inputs-{}", control.id));
                input.caption_suffix(&pen.button);
                pen
            });
            connect_setting(&input, control.id, control.preview, send.clone());
            (input, pen)
        };
        let mut in_form = false;
        let mut rows = Vec::with_capacity(view.rows.len());
        for row in &view.rows {
            let widget = match row {
                R::SelectMenu { .. } | R::Sampler { .. } => RowWidget::Static,
                R::Modes { items, .. } => {
                    let mut first: Option<gtk::ToggleButton> = None;
                    RowWidget::Commands(items.iter().map(|item| {
                        let button = gtk::ToggleButton::new();
                        button.set_size_request(layer_ui::PANEL_CONTROL_METRICS.control_height as i32, layer_ui::PANEL_CONTROL_METRICS.control_height as i32);
                        let image = crate::icons::image(&format!("layer-{}-symbolic", item.icon.unwrap_or("select")));
                        image.set_pixel_size(16);
                        button.set_child(Some(&image));
                        button.update_property(&[gtk::accessible::Property::Label(&item.name)]);
                        if let Some(first) = &first { button.set_group(Some(first)); } else { first = Some(button.clone()); }
                        let (updating, action) = (self.updating.clone(), item.action.clone());
                        button.connect_toggled(glib::clone!(#[weak] workspace, move |button| {
                            if !updating.get() && button.is_active() { workspace.dispatch(action.clone()); }
                        }));
                        button.set_widget_name(&format!("tool-action-{:?}", item.command));
                        self.modes.append(&button);
                        (button.upcast(), None)
                    }).collect())
                }
                R::Option(option) => {
                    let field = crate::tool_extra::ExtraField::new(workspace, option, None);
                    if in_form { self.form.append(&field.root); } else { self.extra.append(&field.root); }
                    RowWidget::Extra(field)
                }
                R::Heading { text, .. } => {
                    let title = gtk::Label::new(Some(text));
                    title.add_css_class("heading");
                    title.add_css_class("dim-label");
                    title.set_xalign(0.0);
                    title.set_margin_top(if self.form.first_child().is_some() {
                        crate::panel_controls::SPACING - crate::panel_controls::CONTROL_SPACING
                    } else { 0 });
                    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    self.form.append(&title);
                    RowWidget::Heading(title)
                }
                R::Number(n) => {
                    let (input, pen) = number(n);
                    self.form.append(&input);
                    RowWidget::Number(input, pen)
                }
                R::Range { id, label, bounds } => {
                    let weak = Rc::downgrade(workspace);
                    let actions = bounds.each_ref().map(|n| n.setting.id);
                    let range = crate::range_control::RangeControl::new(id, label, [&bounds[0].setting, &bounds[1].setting], move |index, value| {
                        if let Some(w) = weak.upgrade() {
                            w.dispatch(UiAction::ToolbarEdit { context, action: Box::new(UiAction::SetToolSetting { id: actions[index].into(), value: value as f32 }) });
                        }
                    }, localization.clone());
                    self.form.append(&range.root);
                    RowWidget::Range(range)
                }
                R::Grid { choice, numbers } => {
                    let field = crate::tool_extra::ExtraField::new(workspace, choice, None);
                    let row = crate::panel_controls::action_row(crate::panel_controls::COMPOUND_SPACING);
                    row.set_orientation(gtk::Orientation::Horizontal);
                    let column = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::COMPOUND_SPACING);
                    column.set_hexpand(true);
                    let inputs = numbers.iter().map(|n| { let (input, _) = number(n); column.append(&input); input }).collect();
                    row.append(&field.root); row.append(&column); self.form.append(&row);
                    RowWidget::Grid(field, inputs)
                }
                R::Dropdown { id, label, items } => {
                    let dropdown = crate::panel_controls::choice_dropdown();
                    crate::panel_controls::update_tool_commands(&dropdown, items);
                    dropdown.set_widget_name(&format!("tool-action-group-{id}"));
                    let (updating, actions) = (self.updating.clone(), items.iter().map(|item| item.action.clone()).collect::<Vec<_>>());
                    dropdown.connect_selected_notify(glib::clone!(#[weak] workspace, move |dropdown| {
                        if !updating.get() && let Some(action) = actions.get(dropdown.selected() as usize) { workspace.dispatch(action.clone()); }
                    }));
                    self.form.append(&crate::panel_controls::row(label, &dropdown, crate::panel_controls::CONTROL_SPACING, Some(&dropdown_labels)));
                    RowWidget::Dropdown(dropdown)
                }
                R::Check(item) | R::Button(item) => {
                    let widget = command_widget(workspace, item, matches!(row, R::Check(_)), None, &self.updating);
                    self.form.append(&widget.0);
                    RowWidget::Commands(vec![widget])
                }
                R::Buttons { row: kind, items } => {
                    let container = crate::panel_controls::action_row(crate::panel_controls::CONTROL_SPACING);
                    self.form.append(&container);
                    RowWidget::Commands(items.iter().map(|item| {
                        let widget = command_widget(workspace, item, false, Some(*kind), &self.updating);
                        container.append(&widget.0);
                        widget
                    }).collect())
                }
            };
            in_form |= !matches!(row, R::Modes { .. } | R::SelectMenu { .. } | R::Sampler { .. } | R::Option(_));
            rows.push(widget);
        }
        self.rows.replace(rows);
    }
    fn hold_scroll(&self) -> Option<HeldScroll> {
        let scroller = self.root.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>()?;
        let window = self.root.root();
        let focus = window.as_ref().and_then(|window| window.focus()).filter(|focus| focus.is_ancestor(&self.root));
        let name = focus.as_ref().and_then(|focus| std::iter::successors(Some(focus.clone()), |widget| widget.parent())
            .take_while(|widget| widget != self.root.upcast_ref::<gtk::Widget>())
            .find(|widget| widget.widget_name() != widget.type_().name()))
            .map(|widget| widget.widget_name());
        if let (Some(window), Some(_)) = (&window, &focus) { window.set_focus(None::<&gtk::Widget>); }
        Some(HeldScroll { offset: scroller.vadjustment().value(), scroller, focus: name })
    }
}

fn command_widget(workspace: &Rc<Workspace>, item: &layer_ui::ToolPanelCommand, checkable: bool, row: Option<layer_ui::ToolActionRow>,
    updating: &Rc<Cell<bool>>) -> (gtk::Widget, Option<gtk::Widget>) {
    let mut mark = None;
    let widget: gtk::Widget = if checkable {
        let check = crate::panel_controls::check(&item.label);
        check.set_tooltip_text(Some(&item.label));
        let (updating, action) = (updating.clone(), item.action.clone());
        check.connect_toggled(glib::clone!(#[weak] workspace, move |_| if !updating.get() { workspace.dispatch(action.clone()); }));
        check.upcast()
    } else {
        let button = workspace.action_button(&item.label, item.action.clone());
        let icon = item.icon.unwrap_or("select");
        if row.is_some_and(layer_ui::ToolActionRow::icon_only) {
            let image = crate::icons::image(&format!("layer-{icon}-symbolic"));
            image.set_pixel_size(16);
            button.set_child(Some(&image));
            button.add_css_class("tool-icon-action");
        } else {
            let content = icon_label(&item.label, icon);
            if item.command == layer_ui::CommandId::EditBrush {
                let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                dot.set_widget_name("tool-action-edit-changed");
                dot.add_css_class("brush-setting-dot");
                dot.set_valign(gtk::Align::Center);
                dot.set_can_target(false);
                content.insert_child_after(&dot, content.first_child().as_ref());
                mark = Some(dot.upcast());
            }
            if row == Some(layer_ui::ToolActionRow::Brush) && let Some(label) = content.last_child().and_downcast::<gtk::Label>() {
                label.set_max_width_chars(-1);
                button.set_hexpand(false);
            }
            button.set_child(Some(&content));
        }
        button.upcast()
    };
    widget.set_widget_name(&format!("tool-action-{:?}", item.command));
    (widget, mark)
}

fn refresh_commands(items: &[layer_ui::ToolPanelCommand], widgets: &[(gtk::Widget, Option<gtk::Widget>)]) {
    for (item, (widget, mark)) in items.iter().zip(widgets) {
        if let Some(check) = widget.downcast_ref::<gtk::CheckButton>() {
            if check.label().as_deref() != Some(&*item.label) { check.set_label(Some(&item.label)); }
            check.set_active(item.selected);
        } else if let Some(toggle) = widget.downcast_ref::<gtk::ToggleButton>() {
            toggle.set_active(item.selected);
            selected(toggle, item.selected);
        } else if let Some(label) = widget.downcast_ref::<gtk::Button>().and_then(|button| button.child()).and_then(|row| row.last_child()).and_downcast::<gtk::Label>()
            && label.text() != *item.label { label.set_text(&item.label); }
        widget.update_property(&[gtk::accessible::Property::Label(&item.name)]);
        widget.set_sensitive(item.enabled);
        widget.set_visible(item.visible);
        widget.set_tooltip_text(Some(&item.tooltip));
        if let Some(mark) = mark { mark.set_visible(item.changed); }
    }
}

struct HeldScroll {
    scroller: gtk::ScrolledWindow,
    offset: f64,
    focus: Option<glib::GString>,
}

impl HeldScroll {
    fn restore(self, root: &gtk::Box) {
        let (root, laid_out) = (root.clone(), Cell::new(false));
        self.scroller.clone().add_tick_callback(move |scroller, _| {
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            let adjustment = scroller.vadjustment();
            adjustment.set_value(self.offset.min(adjustment.upper() - adjustment.page_size()).max(adjustment.lower()));
            if let Some(widget) = self.focus.as_deref().and_then(|name| named(root.upcast_ref(), name)) {
                widget.grab_focus();
            }
            glib::ControlFlow::Break
        });
    }
}

fn named(widget: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if widget.widget_name() == name {
        return Some(widget.clone());
    }
    std::iter::successors(widget.first_child(), |child| child.next_sibling()).find_map(|child| named(&child, name))
}

pub fn size_grid(workspace: &Rc<Workspace>) -> (adw::WrapBox, Vec<(f32, gtk::Button)>) {
    let style = layer_ui::TileStyle::Small;
    let grid = adw::WrapBox::builder()
        .child_spacing(style.gap() as i32)
        .line_spacing(style.gap() as i32)
        .build();
    let widths = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    let buttons = layer_ui::brush_size_presets().map(|preset| {
        let button = workspace.action_button("", UiAction::SetBrushSize { value: preset.value });
        button.add_css_class("flat");
        button.add_css_class("size-preset");
        button.set_widget_name(&format!("size-preset-{}", preset.label));
        button.set_tooltip_text(Some(&format!("{} px", preset.label)));
        button.update_property(&[gtk::accessible::Property::Label(&format!("{} px", preset.label))]);
        let preview = gtk::Overlay::new();
        let dot = gtk::DrawingArea::builder().width_request(layer_ui::BRUSH_SIZE_TILE[0] as i32).height_request(layer_ui::BRUSH_SIZE_TILE[1] as i32).build();
        dot.set_draw_func(move |area, cr, width, height| {
            let color = area.color();
            let fade = gtk::cairo::LinearGradient::new(0., 0., 0., height as f64);
            for (position, alpha) in [(0.4, 1.), (0.65, 0.2), (1., 0.)] {
                fade.add_color_stop_rgba(position, color.red() as f64, color.green() as f64, color.blue() as f64, color.alpha() as f64 * alpha);
            }
            let _ = cr.set_source(&fade);
            cr.arc(width as f64 * 0.5, layer_ui::BRUSH_SIZE_TILE[0] as f64 * 0.5, preset.preview_diameter as f64 * 0.5, 0., std::f64::consts::TAU);
            let _ = cr.fill();
        });
        preview.set_child(Some(&dot));
        let label = gtk::Label::new(Some(&preset.label));
        label.add_css_class("size-label");
        label.set_valign(gtk::Align::End);
        label.set_margin_start(layer_ui::BRUSH_SIZE_LABEL_INSET as i32);
        label.set_margin_end(layer_ui::BRUSH_SIZE_LABEL_INSET as i32);
        label.set_margin_top(layer_ui::BRUSH_SIZE_LABEL_TOP as i32);
        label.set_margin_bottom(layer_ui::BRUSH_SIZE_LABEL_INSET as i32);
        label.set_can_target(false);
        preview.add_overlay(&label);
        preview.set_measure_overlay(&label, true);
        widths.add_widget(&preview);
        button.set_child(Some(&preview));
        grid.append(&button);
        (preset.value, button)
    }).collect();
    (grid, buttons)
}

pub struct SizePanel {
    pub root: gtk::Box,
    number: NumberControl,
    grid: adw::WrapBox,
    buttons: Vec<(f32, gtk::Button)>,
}
impl SizePanel {
    pub fn new(workspace: &Rc<Workspace>) -> Self {
        let root = body();
        root.set_spacing(crate::panel_controls::SPACING);
        let number = NumberControl::panel(layer_ui::NumericControl::brush_size(), &workspace.localization().text(layer_ui::MessageId::WORKSPACE_CONTROL_BRUSH_SIZE), workspace.localization().clone());
        number.set_widget_name("drawer-control-brush-size");
        number.connect_reset_requested(glib::clone!(#[weak] workspace, move || {
            workspace.dispatch(UiAction::ResetToolSetting { id: "size".into() });
        }));
        number.connect_value_changed(glib::clone!(
            #[weak]
            workspace,
            move |i| {
                workspace.dispatch(UiAction::SetBrushSize {
                    value: i.value() as f32,
                });
            }
        ));
        let (grid, buttons) = size_grid(workspace);
        root.append(&number);
        root.append(&grid);
        Self {
            root,
            number,
            grid,
            buttons,
        }
    }
    pub fn refresh(&self, workspace: &Workspace, state: &layer_ui::UiState) {
        let brush = &state.brush;
        let config = state.workspace.layout.panel(layer_ui::Panel::Sizes).unwrap();
        self.number.set_visible(config.shows(layer_ui::PanelControl::BrushSize));
        self.grid.set_visible(config.shows(layer_ui::PanelControl::SizePresets));
        self.number.set_caption(&workspace.localization().text(layer_ui::MessageId::WORKSPACE_CONTROL_BRUSH_SIZE), "", workspace.localization().clone());
        self.number.set_value(brush.diameter as f64);
        for (value, button) in &self.buttons {
            selected(button, *value == brush.diameter);
        }
    }
}

fn body() -> gtk::Box {
    let root = crate::panel_controls::column();
    let inset = layer_ui::PANEL_CONTENT_INSET as i32;
    root.set_margin_start(inset);
    root.set_margin_end(inset);
    root.set_margin_top(inset);
    root.set_margin_bottom(inset);
    root
}

// Shared allocations reserve the curved readout band and the optional HDR footer.
// Four 36px tiles (144px panel, 128px content) is the smallest supported width.
mod wheel_button {
    use super::*;
    #[derive(Default)]
    pub struct WheelButton {
        pub readout: Cell<bool>,
        pub rotation: Cell<f32>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for WheelButton {
        const NAME: &'static str = "CapyColorWheelButton";
        type Type = super::WheelButton;
        type ParentType = gtk::Button;
    }
    impl ObjectImpl for WheelButton {}
    impl WidgetImpl for WheelButton {
        fn state_flags_changed(&self, previous: &gtk::StateFlags) {
            self.parent_state_flags_changed(previous);
            if self.obj().state_flags().contains(gtk::StateFlags::PRELIGHT)
                != previous.contains(gtk::StateFlags::PRELIGHT) {
                self.obj().queue_draw();
            }
        }
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let o = self.obj();
            let center = gtk::graphene::Point::new(o.width() as f32 * 0.5, o.height() as f32 * 0.5);
            snapshot.save();
            snapshot.translate(&center);
            snapshot.rotate(self.rotation.get());
            snapshot.translate(&gtk::graphene::Point::new(-center.x(), -center.y()));
            self.parent_snapshot(snapshot);
            if o.has_css_class("color-swatch") && let Some(bounds) = o.compute_bounds(&*o) {
                let highlighted = o.has_css_class("selected-tool")
                    || o.state_flags().contains(gtk::StateFlags::PRELIGHT);
                let mut ink = o.color();
                if !highlighted { ink.set_alpha(ink.alpha() * 0.25); }
                snapshot.append_border(
                    &gtk::gsk::RoundedRect::from_rect(bounds, bounds.width().min(bounds.height()) * 0.5),
                    &[if highlighted { 2. } else { 1. }; 4], &[ink; 4],
                );
            }
            if self.readout.get() && let Some(wheel) = o.parent().and_downcast::<ColorWheel>() {
                crate::color_readout::draw(o.upcast_ref(), snapshot, &wheel.imp().color.borrow(), wheel.imp().view.get());
            }
            snapshot.restore();
        }
        fn contains(&self, x: f64, y: f64) -> bool {
            let o = self.obj();
            let (w, h) = (o.width() as f64, o.height() as f64);
            if self.readout.get() {
                ColorPanelLayout::readout_contains([0., 0., w as f32, h as f32], [x as f32, y as f32])
            } else {
                o.compute_bounds(&*o).is_some_and(|b| ColorPanelLayout::circle_contains(
                    [b.x(), b.y(), b.width(), b.height()], [x as f32, y as f32],
                ))
            }
        }
    }
    impl ButtonImpl for WheelButton {}
}
glib::wrapper! {
    pub struct WheelButton(ObjectSubclass<wheel_button::WheelButton>) @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}
impl WheelButton {
    pub(crate) fn swatch() -> (Self, ColorPatch) {
        let button: Self = glib::Object::new();
        button.add_css_class("flat");
        button.add_css_class("color-swatch");
        let sample = ColorPatch::new(true);
        sample.set_size_request(16, 16);
        button.set_child(Some(&sample));
        (button, sample)
    }
    pub(crate) fn set_selected(&self, active: bool) {
        if self.has_css_class("selected-tool") != active {
            selected(self, active);
            self.queue_draw();
        }
    }
}
#[path = "color_wheel_field.rs"]
mod field;

mod wheel {
    use super::*;
    type Disc = (u32, f32, ColorShape, layer_core::color::RgbSpace, ViewColor, f32, f32, gtk::gdk::Texture);
    #[derive(Default)]
    pub struct Wheel {
        pub color: RefCell<ColorState>,
        pub preview: Cell<bool>,
        pub resizing: Cell<bool>,
        pub surface_node: RefCell<Option<(f32, gtk::gsk::RenderNode)>>,
        pub(super) field: crate::color_preview_raster::PreviewRaster<super::field::Key, super::field::Request>,
        pub(super) field_path: RefCell<Option<super::field::FieldPath>>,
        pub intensity: RefCell<Option<crate::hdr_color_scale::HdrColorScale>>,
        pub hdr: Cell<bool>,
        pub bare: Cell<bool>,
        pub bare_range: Cell<(i32, i32)>,
        pub bubble_layout: Cell<Option<layer_ui::ColorBubbleLayout>>,
        // Background precedes foreground so their deliberate overlap also picks correctly.
        pub corners: RefCell<Vec<WheelButton>>,
        pub fit: Cell<Option<layer_ui::ColorPanelFit>>,
        pub view: Cell<ViewColor>,
        pub headroom: Cell<f32>,
        pub linear_field: RefCell<Option<super::field::LinearField>>,
        pub disc: RefCell<Option<Disc>>,
        pub ring: RefCell<Option<super::field::Guide>>,
        #[cfg(test)]
        pub field_render_ms: RefCell<Vec<f64>>,
        #[cfg(test)]
        pub snapshot_ms: RefCell<Vec<f64>>,
        #[cfg(test)]
        pub refresh_ms: RefCell<Vec<f64>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Wheel {
        const NAME: &'static str = "CapyColorWheel";
        type Type = super::ColorWheel;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Wheel {
        fn dispose(&self) {
            if let Some(intensity) = self.intensity.take() { intensity.unparent(); }
            for button in self.corners.borrow_mut().drain(..) {
                button.unparent();
            }
        }
    }
    impl WidgetImpl for Wheel {
        fn contains(&self, x: f64, y: f64) -> bool {
            let wheel = self.obj();
            let (size, [left, top]) = wheel.drawing_bounds();
            let (stage, origin) = wheel.stage_bounds();
            layer_ui::ColorStageContact::owns_point([left-origin[0], top-origin[1], size, size], stage,
                self.hdr.get(), [x as f32-origin[0], y as f32-origin[1]])
        }
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if self.bare.get() {
                return if orientation == gtk::Orientation::Vertical {
                    let height = |width: i32| layer_ui::BareColorWheel::new(width as f32,self.hdr.get()).map_or(0,|layout|layout.height.ceil() as i32);
                    let (low, high) = self.bare_range.get();
                    (height(low), height(if for_size < 0 { high } else { for_size.clamp(low, high) }), -1, -1)
                } else {
                    let (low, high) = self.bare_range.get();
                    (low, high, -1, -1)
                };
            }
            if let Some(fit) = self.fit.get() {
                return if orientation == gtk::Orientation::Vertical {
                    (fit.height.ceil() as i32, fit.height.ceil() as i32, -1, -1)
                } else { (fit.size.ceil() as i32, fit.size.ceil() as i32, -1, -1) };
            }
            if orientation == gtk::Orientation::Vertical {
                let height = ColorPanelLayout::height_for_width(if for_size < 0 { 226. } else { for_size as f32 }, self.hdr.get());
                (height.minimum as i32, height.natural as i32, -1, -1)
            } else {
                (128, 226, -1, -1)
            }
        }
        fn size_allocate(&self, _width: i32, _height: i32, baseline: i32) {
            let (size, [x, y]) = self.obj().stage_bounds();
            let Some(layout) = (if self.hdr.get() { ColorPanelLayout::with_hdr(size) } else { ColorPanelLayout::new(size) }) else {
                return;
            };
            let boxes = [
                layout.background,
                layout.foreground,
                layout.transparent,
                layout.shapes[0],
                layout.shapes[1],
                layout.swap,
                layout.readout,
                layout.edit,
            ];
            for (button, rotation) in self
                .corners
                .borrow()
                .iter()
                .skip(3)
                .zip(layout.shape_rotations)
            {
                button.imp().rotation.set(rotation);
            }
            for (button, [bx, by, w, h]) in self.corners.borrow().iter().zip(boxes) {
                button.allocate(
                    w.round() as i32,
                    h.round() as i32,
                    baseline,
                    Some(
                        gtk::gsk::Transform::new()
                            .translate(&gtk::graphene::Point::new(x + bx.round(), y + by.round())),
                    ),
                );
            }
            if let Some(intensity) = self.intensity.borrow().as_ref().filter(|i| i.is_visible()) {
                intensity.allocate(size.round() as i32, layout.height().ceil() as i32, baseline,
                    Some(gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x, y))));
            }
        }
        fn snapshot(&self, output: &gtk::Snapshot) {
            #[cfg(test)]
            let started = std::time::Instant::now();
            let (size, [x, y]) = self.obj().drawing_bounds();
            let content = gtk::Snapshot::new();
            let snapshot = &content;
            if let Some(geometry) = ColorWheelGeometry::new(size) {
                snapshot.save();
                snapshot.translate(&gtk::graphene::Point::new(x, y));
                if !self.resizing.get() || self.surface_node.borrow().is_none() {
                    let surfaces = gtk::Snapshot::new();
                    let bounds = gtk::graphene::Rect::new(0., 0., size, size);
                    let state = self.color.borrow();
                    let shape = state.shape;
                    let view = self.view.get();
                    let side = (size * self.obj().scale_factor() as f32).ceil() as u32;
                    let space = state.rgb_space();
                    let key = field::Key::new(side, &state, view, self.headroom.get());
                    let current = self.disc.borrow().as_ref().map(|d| (d.0,d.1,d.2,d.3,d.4,d.5,d.6));
                    let ring_ready = self.ring.borrow().as_ref().is_some_and(|(s, p, c, v, _)|
                        (*s, *p, *c, *v) == (side, shape, space, view));
                    let ready = current == Some(key.tuple());
                    self.obj().request_field(key, &state, ready && ring_ready);
                    if let Some(cache) = self.ring.borrow().as_ref() {
                        surfaces.append_texture(&cache.4, &bounds);
                    }
                    if let Some(cache) = self.disc.borrow().as_ref() {
                        match shape {
                            ColorShape::Circle => {
                                let radius = geometry.disc_radius();
                                surfaces.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(
                                    gtk::graphene::Rect::new(geometry.center[0] - radius, geometry.center[1] - radius,
                                        radius * 2., radius * 2.), radius));
                            }
                            ColorShape::Square => {
                                let [x, y, width] = geometry.square;
                                surfaces.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(
                                    gtk::graphene::Rect::new(x, y, width, width), (size * 0.02).min(6.)));
                            }
                            ColorShape::Triangle => {
                                let mut field_path = self.field_path.borrow_mut();
                                if field_path.as_ref().is_none_or(|p| p.size != size) {
                                    *field_path = Some(field::FieldPath::new(size, &geometry));
                                }
                                surfaces.push_fill(&field_path.as_ref().unwrap().path, gtk::gsk::FillRule::Winding);
                            }
                        }
                        surfaces.append_texture(&cache.7, &bounds);
                        surfaces.pop();
                    }
                    *self.surface_node.borrow_mut() = surfaces.to_node().map(|node| (size, node));
                }
                if let Some((original, node)) = self.surface_node.borrow().as_ref() {
                    snapshot.save();
                    snapshot.scale(size / original, size / original);
                    snapshot.append_node(node);
                    snapshot.restore();
                }
                draw_wheel(snapshot, &self.color.borrow(), &geometry, self.view.get(), self.headroom.get());
                snapshot.restore();
            }
            let mut child = self.obj().first_child();
            while let Some(widget) = child {
                if widget.is_visible() { self.obj().snapshot_child(&widget, snapshot); }
                child = widget.next_sibling();
            }
            crate::squircle::append_round(output, content);
            #[cfg(test)]
            self.snapshot_ms.borrow_mut().push(started.elapsed().as_secs_f64() * 1000.);
        }
    }
}
glib::wrapper! {
    pub struct ColorWheel(ObjectSubclass<wheel::Wheel>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
const BARE_WHEEL: (i32, i32) = (layer_ui::BareColorWheel::MIN as i32, layer_ui::BareColorWheel::MAX as i32);
fn reset_gestures(widget: &gtk::Widget) {
    let controllers = widget.observe_controllers();
    for i in 0..controllers.n_items() {
        if let Some(gesture) = controllers.item(i).and_downcast::<gtk::Gesture>() { gesture.reset(); }
    }
    let mut child = widget.first_child();
    while let Some(widget) = child { child = widget.next_sibling(); reset_gestures(&widget); }
}
impl ColorWheel {
    pub(crate) fn bare() -> Self {
        let wheel: Self = glib::Object::new();
        wheel.imp().bare.set(true);
        wheel.imp().bare_range.set(BARE_WHEEL);
        let intensity = crate::hdr_color_scale::HdrColorScale::new();
        intensity.hide_caption();
        intensity.set_visible(false);
        intensity.set_parent(&wheel);
        *wheel.imp().intensity.borrow_mut() = Some(intensity);
        wheel
    }
    pub(crate) fn set_bubble_layout(&self, layout: layer_ui::ColorBubbleLayout) {
        if self.imp().bubble_layout.replace(Some(layout)) != Some(layout) { self.queue_resize(); }
    }
    pub(crate) fn intensity(&self) -> Option<crate::hdr_color_scale::HdrColorScale> {
        self.imp().intensity.borrow().clone()
    }
    pub(crate) fn set_state(&self, state: &ColorState, view: ViewColor, headroom: f32, preview: bool, intensity_range: Option<[f32; 2]>) -> bool {
        let imp = self.imp();
        if imp.preview.replace(preview) != preview {
            imp.field.cancel();
            self.queue_draw();
        }
        let hdr = matches!(view, ViewColor::Mapped { .. });
        if let Some(intensity) = imp.intensity.borrow().as_ref() {
            intensity.set_visible(hdr);
            intensity.set_sensitive(state.slot != ColorSlot::Transparent);
            if hdr { intensity.refresh_color(state, view, headroom, preview, intensity_range); }
        }
        if imp.hdr.replace(hdr) != hdr { self.queue_resize(); }
        if !hdr { imp.linear_field.borrow_mut().take(); }
        let previous_headroom = imp.headroom.replace(headroom);
        let previous_view = imp.view.replace(view);
        if previous_view == view && previous_headroom == headroom && *imp.color.borrow() == *state {
            return false;
        }
        *imp.color.borrow_mut() = state.clone();
        imp.surface_node.borrow_mut().take();
        self.queue_draw();
        true
    }
    pub(crate) fn connect_pick(&self, send: impl Fn(ColorAction) + 'static) {
        let send = Rc::new(send);
        let part = Rc::new(Cell::new(None));
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = wheel)]
            self,
            #[strong]
            part,
            #[strong]
            send,
            move |gesture, x, y| {
                part.set(None);
                // Popovers are separate native surfaces but still descendants
                // in GTK's widget tree. Never pick through their buttons.
                let native_surface = wheel.native().and_then(|n| n.surface());
                if gesture
                    .current_event()
                    .and_then(|e| e.surface())
                    .is_some_and(|s| Some(s) != native_surface)
                    || wheel
                        .pick(x, y, gtk::PickFlags::DEFAULT)
                        .is_some_and(|w| w != wheel.clone().upcast::<gtk::Widget>())
                {
                    return;
                }
                let (size, [ox, oy]) = wheel.drawing_bounds();
                let point = [x as f32 - ox, y as f32 - oy];
                let hit = ColorWheelGeometry::new(size)
                    .and_then(|g| g.hit_shape(point, wheel.imp().color.borrow().shape));
                part.set(hit);
                if let Some(part) = hit {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    send(ColorAction::PickWheel { part, point, size });
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = wheel)]
            self,
            #[strong]
            part,
            move |gesture, dx, dy| {
                if let Some(part) = part.get()
                    && let Some((x, y)) = gesture.start_point()
                {
                    let (size, [ox, oy]) = wheel.drawing_bounds();
                    send(ColorAction::PickWheel {
                        part,
                        point: [(x + dx) as f32 - ox, (y + dy) as f32 - oy],
                        size,
                    });
                }
            }
        ));
        drag.connect_drag_end({
            let part = part.clone();
            move |_, _, _| part.set(None)
        });
        drag.connect_cancel(move |_, _| part.set(None));
        self.add_controller(drag);
    }
    fn connect_history(&self, workspace: &Rc<Workspace>) {
        let touches = Rc::new(crate::panel_touch::PanelTouches::default());
        let pressed = Rc::new(RefCell::new(None::<Option<gtk::gdk::EventSequence>>));
        let owner = Rc::downgrade(workspace);
        let contact = |owner: &std::rc::Weak<Workspace>, phase| {
            if let Some(w) = owner.upgrade() { w.dispatch(UiAction::ColorContact { phase }); }
        };
        let input = gtk::EventControllerLegacy::new();
        input.set_propagation_phase(gtk::PropagationPhase::Capture);
        input.connect_event(glib::clone!(#[weak(rename_to = wheel)] self, #[strong] touches, #[strong] pressed, #[strong] owner,
            #[upgrade_or] glib::Propagation::Proceed,
            move |_, event| {
                use gtk::gdk::EventType;
                let Some(w) = owner.upgrade() else { return glib::Propagation::Proceed };
                let at = event.position().and_then(|(x, y)| crate::input::widget_point(&wheel, x, y)).map(|p| [p.x(), p.y()]);
                let inside = at.is_some_and(|[x, y]| wheel.owns_point(x as f64, y as f64));
                let primary = event.downcast_ref::<gtk::gdk::ButtonEvent>().is_some_and(|b| b.button() == gtk::gdk::BUTTON_PRIMARY);
                let touch = crate::panel_touch::PanelTouches::phase(event).map(|phase| (phase, event.event_sequence()));
                let opened = pressed.borrow().clone();
                let finger_down = touch.as_ref().is_some_and(|(phase, _)| *phase == layer_ui::ContactPhase::Down);
                match (event.event_type(), touch, opened) {
                    (EventType::ButtonPress, _, None) if primary && inside => {
                        *pressed.borrow_mut() = Some(None);
                        contact(&owner, layer_ui::ContactPhase::Down);
                    }
                    (_, Some((layer_ui::ContactPhase::Down, sequence)), None) if inside => {
                        *pressed.borrow_mut() = Some(Some(sequence));
                        contact(&owner, layer_ui::ContactPhase::Down);
                    }
                    (EventType::ButtonRelease, _, Some(None)) if primary => {
                        pressed.borrow_mut().take();
                        contact(&owner, layer_ui::ContactPhase::Up);
                    }
                    (_, Some((phase @ (layer_ui::ContactPhase::Up | layer_ui::ContactPhase::Cancel), sequence)), Some(Some(opened)))
                        if sequence == opened =>
                    {
                        pressed.borrow_mut().take();
                        contact(&owner, phase);
                    }
                    _ => {}
                }
                if !touches.forward(&w, wheel.upcast_ref(), event, at, || inside.then_some(crate::panel_touch::Surface::Color)) {
                    return glib::Propagation::Proceed;
                }
                if finger_down {
                    reset_gestures(wheel.upcast_ref());
                }
                glib::Propagation::Stop
            }));
        self.add_controller(input);
        self.connect_unmap(move |wheel| {
            if let Some(w) = owner.upgrade() { touches.cancel(&w, wheel.upcast_ref()); }
            if pressed.borrow_mut().take().is_some() { contact(&owner, layer_ui::ContactPhase::Up); }
        });
    }
    fn owns_point(&self, x: f64, y: f64) -> bool {
        self.contains(x, y) && self.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|picked| {
            picked == *self.upcast_ref::<gtk::Widget>() || self.intensity().is_some_and(|i| picked == *i.upcast_ref::<gtk::Widget>())
        })
    }
    fn stage_bounds(&self) -> (f32, [f32; 2]) {
        if let Some(layout) = self.imp().bubble_layout.get() { return (layout.stage, [0.; 2]); }
        if self.imp().bare.get() {
            let Some(layout)=layer_ui::BareColorWheel::fit(self.width() as f32,self.height() as f32,self.imp().hdr.get()) else {return (0.,[0.;2]);};
            return (layout.stage,[(self.width() as f32-layout.wheel)*0.5-layout.inset,-layout.inset]);
        }
        if let Some(fit) = self.imp().fit.get() { return (fit.size, [(self.width() as f32 - fit.size) * 0.5, 0.]); }
        let width = self.width() as f32;
        let height = self.height() as f32;
        let Some(fit) = ColorPanelLayout::fit(width, Some(height), 0., self.imp().hdr.get()) else { return (0., [0.; 2]); };
        (fit.size, [(width - fit.size) * 0.5, (height - fit.height) * 0.5])
    }
    pub(crate) fn drawing_bounds(&self) -> (f32, [f32; 2]) {
        let (size, [x, y]) = self.stage_bounds();
        let Some(layout) = ColorPanelLayout::new(size) else {
            return (0., [x, y]);
        };
        (layout.wheel[2], [x + layout.wheel[0], y + layout.wheel[1]])
    }
}
pub struct ColorPanel {
    shape_descriptions: RefCell<[String; 3]>,
    localization: RefCell<std::sync::Arc<layer_ui::Localizer>>,
    pub root: gtk::Box,
    initialized: Cell<bool>,
    wheel: ColorWheel,
    swatches: Vec<(ColorSlot, WheelButton, ColorPatch)>,
    shape_buttons: [WheelButton; 2],
    readout: WheelButton,
    swap: WheelButton,
    intensity: crate::hdr_color_scale::HdrColorScale,
    edit_color: WheelButton,
}
impl ColorPanel {
    pub fn set_fit(&self, fit: layer_ui::ColorPanelFit) {
        if self.wheel.imp().fit.get().is_none_or(|old| old.size != fit.size || old.height != fit.height) {
            self.wheel.imp().fit.set(Some(fit));
            self.wheel.queue_resize();
        }
    }
    pub fn hdr(&self) -> bool { self.wheel.imp().hdr.get() }
    pub fn new() -> Self {
        let localization = crate::launch_localization().clone();
        let copy = layer_ui::NativeCopy::new(&localization).color;
        let shape_descriptions = [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle]
            .map(|shape| layer_ui::NativeCaption::ColorShape { shape }.message(&localization));
        let root = body();
        root.add_css_class("color-panel");
        let wheel: ColorWheel = glib::Object::new();
        wheel.set_hexpand(true);
        wheel.set_valign(gtk::Align::Fill);
        wheel.set_widget_name("color-wheel");
        root.append(&wheel);
        let intensity = crate::hdr_color_scale::HdrColorScale::new();
        intensity.set_parent(&wheel);
        *wheel.imp().intensity.borrow_mut() = Some(intensity.clone());
        let edit_color: WheelButton = glib::Object::new();
        edit_color.set_icon_name("document-edit-symbolic");
        edit_color.set_tooltip_text(Some(&copy.edit_menu));
        edit_color.update_property(&[gtk::accessible::Property::Label(&copy.edit)]);
        edit_color.add_css_class("flat");
        edit_color.add_css_class("color-utility");
        edit_color.add_css_class("color-swap");
        edit_color.set_widget_name("color-edit-button");
        let mut swatches = Vec::new();
        for (slot, label) in [
            (ColorSlot::Background, localization.text(layer_ui::MessageId::COMMANDS_BACKGROUND_COLOR)),
            (ColorSlot::Foreground, localization.text(layer_ui::MessageId::COMMANDS_FOREGROUND_COLOR)),
            (ColorSlot::Transparent, localization.text(layer_ui::MessageId::COMMANDS_TRANSPARENT_PAINT)),
        ] {
            let (button, sample) = WheelButton::swatch();
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
            button.set_widget_name(&format!("color-{slot:?}"));
            button.set_parent(&wheel);
            wheel.imp().corners.borrow_mut().push(button.clone());
            swatches.push((slot, button, sample));
        }
        let shape_buttons = std::array::from_fn(|i| {
            let button: WheelButton = glib::Object::new();
            button.add_css_class("flat");
            button.add_css_class("color-shape");
            button.set_widget_name(&format!("color-shape-{i}"));
            button.set_parent(&wheel);
            wheel.imp().corners.borrow_mut().push(button.clone());
            button
        });
        let swap: WheelButton = glib::Object::new();
        crate::icons::set_button(&swap, "layer-color-swap-symbolic");
        swap.add_css_class("flat");
        swap.add_css_class("color-utility");
        swap.add_css_class("color-swap");
        swap.set_widget_name("color-swap");
        swap.set_tooltip_text(Some(&copy.swap));
        swap.update_property(&[gtk::accessible::Property::Label(
            &copy.swap,
        )]);
        swap.set_parent(&wheel);
        wheel.imp().corners.borrow_mut().push(swap.clone());
        let readout: WheelButton = glib::Object::new();
        readout.imp().readout.set(true);
        readout.add_css_class("flat");
        readout.add_css_class("color-readout");
        readout.set_widget_name("color-readout");
        readout.set_parent(&wheel);
        wheel.imp().corners.borrow_mut().push(readout.clone());
        edit_color.set_parent(&wheel);
        wheel.imp().corners.borrow_mut().push(edit_color.clone());
        Self {
            localization: RefCell::new(localization), shape_descriptions: RefCell::new(shape_descriptions),
            root,
            wheel,
            initialized: Cell::new(false),
            swatches,
            shape_buttons,
            readout,
            swap,
            intensity,
            edit_color,
        }
    }
    pub fn bind(&self, workspace: &Rc<Workspace>) {
        self.intensity.connect_value_changed(glib::clone!(#[weak] workspace, move |i| {
            if i.updating() { return; }
            workspace.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops: i.value() as f32 } });
            // Rejected out-of-storage-range edits leave the native control at
            // the accepted value, including in retained color-panel drawers.
            let colors = workspace.gpu.borrow().as_ref().map(|g| g.session.state().display_colors().clone());
            if let Some(colors) = colors { i.refresh_color(&colors, workspace.view_color(), workspace.picker_headroom(), false, None); }
        }));
        self.edit_color.connect_clicked(glib::clone!(#[weak] workspace, move |_| {
            let slot = workspace.gpu.borrow().as_ref().map(|g| g.session.state().display_colors().slot);
            if let Some(slot) = slot { crate::color_editor::show(&workspace, slot); }
        }));
        for (slot, button, _) in &self.swatches {
            let slot = *slot;
            button.connect_clicked(glib::clone!(
                #[weak]
                workspace,
                move |_| workspace.dispatch(UiAction::Color {
                    action: ColorAction::Select { slot }
                })
            ));
            if slot == ColorSlot::Transparent {
                continue;
            }
            let edit = gtk::GestureClick::new();
            edit.set_button(1);
            edit.set_propagation_phase(gtk::PropagationPhase::Capture);
            edit.connect_pressed(glib::clone!(#[weak] workspace, move |g, count, _, _| {
                if count == 2 {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    crate::color_editor::show(&workspace, slot);
                }
            }));
            button.add_controller(edit);
            workspace.install_context(button, layer_ui::ContextTarget::ColorSlot { slot });
        }
        for (i, button) in self.shape_buttons.iter().enumerate() {
            button.connect_clicked(glib::clone!(
                #[weak]
                workspace,
                #[weak(rename_to = wheel)]
                self.wheel,
                move |_| {
                    let shape = wheel.imp().color.borrow().other_shapes()[i];
                    workspace.dispatch(UiAction::Color {
                        action: ColorAction::Shape { shape },
                    });
                }
            ));
        }
        self.readout.connect_clicked(glib::clone!(
            #[weak]
            workspace,
            move |_| workspace.dispatch(UiAction::Color {
                action: ColorAction::ToggleReadout
            })
        ));
        let swap = glib::clone!(
            #[weak]
            workspace,
            move || {
                workspace.dispatch(UiAction::Color {
                    action: ColorAction::Swap,
                });
            }
        );
        self.swap.connect_clicked({
            let swap = swap.clone();
            move |_| swap()
        });
        workspace.install_menu(&self.wheel, layer_ui::ContextTarget::ColorWheel);
        self.wheel.connect_history(workspace);
        let workspace = Rc::downgrade(workspace);
        self.wheel.connect_pick(move |action| {
            if let Some(workspace) = workspace.upgrade() { workspace.dispatch(UiAction::Color { action }); }
        });
    }
    pub(crate) fn set_localization(&self, localization: std::sync::Arc<layer_ui::Localizer>) {
        let copy = layer_ui::NativeCopy::new(&localization).color;
        *self.shape_descriptions.borrow_mut() = [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle]
            .map(|shape| layer_ui::NativeCaption::ColorShape { shape }.message(&localization));
        self.edit_color.set_tooltip_text(Some(&copy.edit_menu));
        self.edit_color.update_property(&[gtk::accessible::Property::Label(&copy.edit)]);
        self.swap.set_tooltip_text(Some(&copy.swap));
        self.swap.update_property(&[gtk::accessible::Property::Label(&copy.swap)]);
        for (slot, button, _) in &self.swatches {
            let message = match slot {
                ColorSlot::Background => layer_ui::MessageId::COMMANDS_BACKGROUND_COLOR,
                ColorSlot::Foreground => layer_ui::MessageId::COMMANDS_FOREGROUND_COLOR,
                _ => layer_ui::MessageId::COMMANDS_TRANSPARENT_PAINT,
            };
            let label = localization.text(message);
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
        }
        *self.localization.borrow_mut() = localization;
        self.initialized.set(false);
    }
    pub fn headroom(&self) -> f32 { self.wheel.imp().headroom.get() }
    pub fn set_resizing(&self, resizing: bool) {
        if self.wheel.imp().resizing.replace(resizing) != resizing {
            self.wheel.imp().field.cancel();
            self.intensity.set_resizing(resizing);
            self.wheel.queue_draw();
        }
    }
    pub fn refresh_preview(&self, state: &ColorState, view: ViewColor, headroom: f32) {
        self.refresh_color(state, view, headroom, true);
    }
    pub fn refresh(&self, state: &ColorState, view: ViewColor, headroom: f32) {
        self.refresh_color(state, view, headroom, false);
    }
    fn refresh_color(&self, state: &ColorState, view: ViewColor, headroom: f32, preview: bool) {
        #[cfg(test)]
        let started = std::time::Instant::now();
        self.edit_color.set_sensitive(state.slot != ColorSlot::Transparent);
        let changed = self.wheel.set_state(state, view, headroom, preview, None);
        if self.initialized.replace(true) && !changed {
            return;
        }
        let shape_descriptions = self.shape_descriptions.borrow();
        let localization = self.localization.borrow();
        for (button, shape) in self.shape_buttons.iter().zip(state.other_shapes()) {
            let (icon, description) = match shape {
                ColorShape::Circle => ("layer-color-circle-symbolic", &shape_descriptions[0]),
                ColorShape::Square => ("layer-color-square-symbolic", &shape_descriptions[1]),
                ColorShape::Triangle => ("layer-color-triangle-symbolic", &shape_descriptions[2]),
            };
            crate::icons::set_button(button, icon);
            button.set_tooltip_text(Some(description));
            button.update_property(&[gtk::accessible::Property::Label(description)]);
        }
        let description = state.picker_description_localized(view.space(), matches!(view, ViewColor::Mapped { .. }), &localization);
        self.readout.set_tooltip_text(Some(&description));
        self.readout
            .update_property(&[gtk::accessible::Property::Label(&description)]);
        self.readout.queue_draw();
        let front = self.swatches.iter().find(|(slot, _, _)| *slot == state.front_swatch()).unwrap();
        let rear = self.swatches.iter().find(|(slot, _, _)|
            matches!(slot, ColorSlot::Foreground | ColorSlot::Background) && *slot != front.0).unwrap();
        if front.1.prev_sibling().as_ref() != Some(rear.1.upcast_ref()) {
            front.1.insert_after(&self.wheel, Some(&rear.1));
        }
        for (slot, button, sample) in &self.swatches {
            button.set_selected(*slot == state.slot);
            let color = match slot { ColorSlot::Foreground => state.foreground, ColorSlot::Background => state.background, ColorSlot::Temporary => state.temporary, ColorSlot::Transparent => layer_core::color::RgbColor { linear_rgb: None, space: state.rgb_space(), rgba: [0.; 4] } };
            sample.set_display_color(color, view, headroom);
        }
        #[cfg(test)]
        self.wheel.imp().refresh_ms.borrow_mut().push(started.elapsed().as_secs_f64() * 1000.);
    }
}

fn draw_wheel(snapshot: &gtk::Snapshot, state: &ColorState, g: &ColorWheelGeometry, view: ViewColor, headroom: f32) {
    let hue = state.wheel_hue_color_in(state.wheel_components()[0], view.space());
    let color = state.preview_in(state.definition(), view.space());
    let radius = g.marker_radius();
    for (index, (point, rgb)) in [
        (state.wheel_hue_marker(g, state.wheel_components()[0]), hue),
        (state.wheel_marker(g), [color[0], color[1], color[2]]),
    ].into_iter().enumerate() {
        let bounds = gtk::graphene::Rect::new(point[0]-radius, point[1]-radius, radius*2.,radius*2.);
        snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(bounds, radius));
        if index == 1 && matches!(view, ViewColor::Mapped { .. }) {
            let mut p = state.definition().linear_in(state.rgb_space()).unwrap(); p[3] = 1.;
            crate::display_color::append_picker_solid(snapshot, view, headroom, state.rgb_space(), p, &bounds);
        } else { crate::display_color::append_solid(snapshot, view, [rgb[0],rgb[1],rgb[2],1.], &bounds); }
        snapshot.pop();
        crate::display_color::marker_outline(snapshot, point, radius);
    }
}
