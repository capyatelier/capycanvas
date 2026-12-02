use crate::number_control::NumberControl;
use crate::workspace::Workspace;
use adw::prelude::*;
use gtk::glib;
use layer_ui::{BrushSettingsAction, BrushSettingsSection, BrushSettingsView, MessageId, UiAction};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

struct Row {
    id: &'static str,
    inputs: (gtk::Box, Vec<layer_ui::PenInput>),
    pen: gtk::MenuButton,
    dynamics: Vec<(&'static str, NumberControl)>,
    control: NumberControl,
    dot: gtk::Button,
    eye: gtk::ToggleButton,
}

#[derive(Default, PartialEq)]
struct Schema {
    preset: u32,
    shown: Vec<BrushSettingsSection>,
    rows: Vec<(&'static str, layer_ui::NumericKind)>,
    choices: Vec<&'static str>,
}

pub struct BrushSettingsDialog {
    pub(crate) dialog: adw::Dialog,
    workspace: RefCell<Weak<Workspace>>,
    shown: Cell<bool>,
    naming: Rc<Cell<bool>>,
    updating: Rc<Cell<bool>>,
    sections: gtk::ListBox,
    search: gtk::SearchEntry,
    title: adw::WindowTitle,
    content_page: adw::NavigationPage,
    split: adw::NavigationSplitView,
    resize: crate::dialog_content::DialogContent,
    sidebar_view: adw::ToolbarView,
    content_view: adw::ToolbarView,
    menu: gtk::PopoverMenu,
    undo: gtk::Button,
    redo: gtk::Button,
    pad: gtk::DrawingArea,
    pad_hint: gtk::Label,
    pad_image: Rc<RefCell<Option<(gtk::cairo::ImageSurface, [f32; 4])>>>,
    pad_request: Cell<Option<u64>>,
    pad_tick: RefCell<Option<gtk::TickCallbackId>>,
    pad_points: Rc<RefCell<Vec<[f32; 3]>>>,
    form: gtk::Box,
    empty: gtk::Label,
    rows: RefCell<Vec<Row>>,
    choices: RefCell<Vec<(&'static str, crate::tool_extra::ExtraField, gtk::Button)>>,
    schema: RefCell<Schema>,
    section_rows: RefCell<Vec<(BrushSettingsSection, gtk::ListBoxRow, gtk::Label, gtk::Label)>>,
}

fn send(workspace: &Weak<Workspace>, action: UiAction) {
    if let Some(w) = workspace.upgrade() {
        w.dispatch(action);
    }
}

fn change_dot() -> gtk::Button {
    let dot = gtk::Button::with_label("•");
    dot.add_css_class("flat");
    dot.add_css_class("brush-setting-changed");
    dot.set_valign(gtk::Align::Center);
    dot.set_focus_on_click(false);
    dot
}

impl BrushSettingsDialog {
    pub fn new() -> Self {
        let dialog = adw::Dialog::builder()
            .content_width(880)
            .content_height(680)
            .build();
        dialog.set_widget_name("brush-settings");
        let search = gtk::SearchEntry::new();
        search.set_widget_name("brush-settings-search");
        search.set_margin_start(6);
        search.set_margin_end(6);
        search.set_margin_bottom(6);
        let sections = gtk::ListBox::new();
        sections.set_widget_name("brush-settings-sections");
        sections.add_css_class("navigation-sidebar");
        sections.set_selection_mode(gtk::SelectionMode::Single);
        let sidebar_view = adw::ToolbarView::new();
        let sidebar_header = adw::HeaderBar::new();
        sidebar_view.add_top_bar(&sidebar_header);
        sidebar_view.add_top_bar(&search);
        sidebar_view.set_content(Some(&crate::input::pen_scroller(gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&sections)
            .vexpand(true)
            .build())));
        let title = adw::WindowTitle::new("", "");
        let header = adw::HeaderBar::new();
        header.set_show_start_title_buttons(false);
        header.set_title_widget(Some(&title));
        let menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        crate::menu_presentation::configure(&menu, layer_ui::MenuTarget::Button, None);
        let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").popover(&menu).build();
        more.set_widget_name("brush-settings-more");
        more.add_css_class("flat");
        header.pack_end(&more);
        let undo = gtk::Button::from_icon_name("edit-undo-symbolic");
        undo.set_widget_name("brush-settings-undo");
        let redo = gtk::Button::from_icon_name("edit-redo-symbolic");
        redo.set_widget_name("brush-settings-redo");
        for button in [&undo, &redo] { button.add_css_class("flat"); }
        header.pack_start(&undo);
        header.pack_start(&redo);
        let pad = gtk::DrawingArea::new();
        pad.set_widget_name("brush-settings-pad");
        pad.set_content_height(132);
        pad.set_hexpand(true);
        pad.add_css_class("brush-settings-pad");
        let pad_hint = gtk::Label::new(None);
        pad_hint.add_css_class("dim-label");
        pad_hint.add_css_class("caption");
        pad_hint.set_can_target(false);
        pad_hint.set_valign(gtk::Align::End);
        pad_hint.set_halign(gtk::Align::Start);
        pad_hint.set_margin_start(12);
        pad_hint.set_margin_bottom(8);
        let pad_overlay = gtk::Overlay::new();
        pad_overlay.set_child(Some(&pad));
        pad_overlay.add_overlay(&pad_hint);
        let form = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        form.set_widget_name("brush-settings-form");
        form.set_margin_start(18);
        form.set_margin_end(18);
        form.set_margin_top(12);
        form.set_margin_bottom(18);
        let empty = gtk::Label::new(None);
        empty.add_css_class("dim-label");
        empty.set_margin_top(24);
        empty.set_visible(false);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&pad_overlay);
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let scroll_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        scroll_body.append(&empty);
        scroll_body.append(&form);
        body.append(&crate::input::pen_scroller(gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&scroll_body)
            .vexpand(true)
            .build()));
        let content_view = adw::ToolbarView::new();
        content_view.set_widget_name("brush-settings-content");
        content_view.add_top_bar(&header);
        content_view.set_content(Some(&body));
        let content_page = adw::NavigationPage::new(&content_view, "");
        let sidebar_page = adw::NavigationPage::new(&sidebar_view, "");
        let split = adw::NavigationSplitView::builder()
            .sidebar(&sidebar_page)
            .content(&content_page)
            .min_sidebar_width(180.0)
            .max_sidebar_width(220.0)
            .sidebar_width_fraction(0.24)
            .vexpand(true)
            .build();
        let resize = crate::dialog_content::new(gtk::Orientation::Vertical, 0);
        resize.append(&split);
        resize.set_widget_name("dialog-panes");
        dialog.set_child(Some(&resize));
        crate::page_dialog::configure(&dialog, crate::page_dialog::Metadata::new().root_header(&sidebar_header).navigation_header(&header));
        Self {
            dialog,
            workspace: RefCell::new(Weak::new()),
            shown: Cell::new(false),
            naming: Rc::default(),
            updating: Rc::new(Cell::new(false)),
            sections,
            search,
            title,
            content_page,
            split,
            resize,
            sidebar_view,
            content_view,
            menu,
            undo,
            redo,
            pad,
            pad_hint,
            pad_image: Rc::default(),
            pad_request: Cell::new(None),
            pad_tick: RefCell::default(),
            pad_points: Rc::default(),
            form,
            empty,
            rows: RefCell::default(),
            choices: RefCell::default(),
            schema: RefCell::default(),
            section_rows: RefCell::default(),
        }
    }

    pub fn bind(self: &Rc<Self>, w: &Rc<Workspace>) {
        *self.workspace.borrow_mut() = Rc::downgrade(w);
        let this = Rc::downgrade(self);
        w.on_localization(glib::clone!(#[strong] this, move |localization| {
            let Some(this) = this.upgrade() else { return false };
            let title = localization.text(MessageId::BRUSH_SETTINGS_TITLE);
            this.dialog.set_title(&title);
            if let Some(page) = this.split.sidebar() { page.set_title(&title); }
            this.search.set_placeholder_text(Some(&localization.text(MessageId::BRUSH_SETTINGS_SEARCH)));
            this.undo.set_tooltip_text(Some(&localization.text(MessageId::COMMAND_UNDO)));
            this.redo.set_tooltip_text(Some(&localization.text(MessageId::COMMAND_REDO)));
            this.empty.set_text(&localization.text(MessageId::BRUSH_SETTINGS_NO_MATCH));
            true
        }));
        crate::dialog_content::on_resize(&self.resize, glib::clone!(#[strong] this, move |width| {
            let Some(this) = this.upgrade() else { return };
            let Some(w) = this.workspace.borrow().upgrade() else { return };
            let minimum = [this.sidebar_view.measure(gtk::Orientation::Horizontal, -1).0 as f32,
                this.content_view.measure(gtk::Orientation::Horizontal, -1).0 as f32];
            let single = w.gpu.borrow().as_ref().map(|gpu| gpu.session.state()
                .editor_single_pane([w.window.width() as f32, w.window.height() as f32], width as f32, minimum));
            if let Some(single) = single && this.split.is_collapsed() != single {
                this.split.set_collapsed(single);
            }
        }));
        self.split.connect_show_content_notify(glib::clone!(#[strong] this, move |split| {
            let Some(this) = this.upgrade() else { return };
            if split.is_collapsed() && !split.shows_content() && !this.updating.get() && this.shown.get() {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Sections });
            }
        }));
        self.dialog.connect_closed(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            if this.shown.replace(false) {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Close });
            }
        }));
        self.sections.connect_row_selected(glib::clone!(#[strong] this, move |_, row| {
            let Some(this) = this.upgrade() else { return };
            if this.updating.get() { return; }
            let Some(row) = row else { return };
            let section = this.section_rows.borrow().iter().find(|(_, r, _, _)| r == row).map(|(section, ..)| *section);
            if let Some(section) = section {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Section { section } });
            }
        }));
        self.search.connect_search_changed(glib::clone!(#[strong] this, move |search| {
            let Some(this) = this.upgrade() else { return };
            if this.updating.get() { return; }
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Search { query: search.text().into() } });
        }));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(#[weak] w, #[upgrade_or] glib::Propagation::Proceed, move |_, key, keycode, modifiers| {
            let editing = crate::input::editing_focus(&w.window);
            if w.interact(crate::input::key_input(key, keycode, true, modifiers, editing, None)).handled { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        }));
        keys.connect_key_released(glib::clone!(#[weak] w, move |_, key, keycode, modifiers| {
            w.interact(crate::input::key_input(key, keycode, false, modifiers, crate::input::editing_focus(&w.window), None));
        }));
        self.dialog.add_controller(keys);
        for (button, action) in [(&self.undo, BrushSettingsAction::Undo), (&self.redo, BrushSettingsAction::Redo)] {
            button.connect_clicked(glib::clone!(#[strong] this, move |_| {
                let Some(this) = this.upgrade() else { return };
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: action.clone() });
            }));
        }
        self.menu.connect_show(glib::clone!(#[weak] w, move |menu| {
            let model = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.state().brush_settings.as_ref().map(|view| view.menu.clone()));
            if let Some(model) = model { w.populate_workspace_menu(menu, model); }
        }));
        let image = self.pad_image.clone();
        let points = self.pad_points.clone();
        self.pad.set_draw_func(move |area, cr, width, height| {
            let (width, height) = (f64::from(width), f64::from(height));
            cr.set_source_rgb(0.985, 0.98, 0.97);
            cr.paint().ok();
            if let Some((surface, color)) = image.borrow().as_ref() {
                let [r, g, b, a] = color.map(f64::from);
                let scale = (width / f64::from(surface.width())).min(height / f64::from(surface.height()));
                let (x, y) = ((width - f64::from(surface.width()) * scale) * 0.5, (height - f64::from(surface.height()) * scale) * 0.5);
                cr.save().ok();
                cr.translate(x, y);
                cr.scale(scale, scale);
                cr.set_source_rgba(r, g, b, a);
                cr.mask_surface(surface, 0., 0.).ok();
                cr.restore().ok();
            }
            let drawing = points.borrow();
            if drawing.len() > 1 {
                cr.set_source_rgba(0.2, 0.2, 0.22, 0.45);
                cr.set_line_width(1.5);
                for (index, &[x, y, _]) in drawing.iter().enumerate() {
                    let (x, y) = (x as f64 * width, y as f64 * height);
                    if index == 0 { cr.move_to(x, y) } else { cr.line_to(x, y) }
                }
                cr.stroke().ok();
            }
            let _ = area;
        });
        let drag = gtk::GestureDrag::new();
        drag.set_button(0);
        let pad = self.pad.clone();
        let points = self.pad_points.clone();
        let push = move |pad: &gtk::DrawingArea, x: f64, y: f64, pressure: f64| {
            let (width, height) = (f64::from(pad.width().max(1)), f64::from(pad.height().max(1)));
            let mut points = points.borrow_mut();
            if points.len() < layer_ui::MAX_PAD_POINTS {
                points.push([(x / width) as f32, (y / height) as f32, pressure.clamp(0., 1.) as f32]);
            }
            pad.queue_draw();
        };
        let pressure = |gesture: &gtk::GestureDrag| gesture.current_event().and_then(|event| event.axis(gtk::gdk::AxisUse::Pressure)).unwrap_or(1.);
        let push_down = push.clone();
        let points = self.pad_points.clone();
        drag.connect_drag_begin(glib::clone!(#[weak] pad, move |gesture, x, y| {
            points.borrow_mut().clear();
            push_down(&pad, x, y, pressure(gesture));
        }));
        let push_motion = push.clone();
        drag.connect_drag_update(glib::clone!(#[weak] pad, move |gesture, dx, dy| {
            if let Some((x, y)) = gesture.start_point() {
                push_motion(&pad, x + dx, y + dy, pressure(gesture));
            }
        }));
        let points = self.pad_points.clone();
        drag.connect_drag_end(glib::clone!(#[strong] this, #[weak] pad, move |_, _, _| {
            let Some(this) = this.upgrade() else { return };
            let stroke = std::mem::take(&mut *points.borrow_mut());
            pad.queue_draw();
            if stroke.len() > 1 {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::PadStroke { points: stroke } });
            }
        }));
        self.pad.add_controller(drag);
    }

    pub fn refresh(&self, w: &Rc<Workspace>, state: &layer_ui::UiState) {
        let Some(view) = &state.brush_settings else {
            if self.shown.replace(false) {
                crate::page_dialog::close_dialog(&self.dialog);
            }
            return;
        };
        self.updating.set(true);
        self.title.set_title(&view.title);
        self.title.set_subtitle(&view.changes_text);
        self.undo.set_sensitive(view.can_undo);
        self.redo.set_sensitive(view.can_redo);
        self.pad_hint.set_text(&w.localization().text(MessageId::BRUSH_SETTINGS_PAD_HINT));
        self.pad_hint.set_visible(!view.pad_drawn);
        self.pad.set_content_height((f64::from(self.pad.width().max(480)) / f64::from(view.pad_aspect)).round().clamp(96., 220.) as i32);
        if self.refresh_pad(w, view.pad_color) && self.pad_tick.borrow().is_none() {
            let tick = self.pad.add_tick_callback(glib::clone!(#[weak] w, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                let color = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.state().brush_settings.as_ref().map(|view| view.pad_color));
                if color.is_some_and(|color| w.brush_settings.refresh_pad(&w, color)) { return glib::ControlFlow::Continue; }
                w.brush_settings.pad_tick.take();
                glib::ControlFlow::Break
            }));
            self.pad_tick.replace(Some(tick));
        }
        self.refresh_sections(view);
        if self.search.text().as_str() != view.query {
            self.search.set_text(&view.query);
        }
        if let Some(group) = view.group(view.section) {
            self.content_page.set_title(&group.label);
        }
        if self.split.shows_content() != view.section_requested {
            self.split.set_show_content(view.section_requested);
        }
        self.refresh_form(w, state, view);
        self.updating.set(false);
        if !self.shown.replace(true) {
            crate::page_dialog::present_intent(&self.dialog, &w.window, view.dialog);
        }
        if view.naming && !self.naming.replace(true) {
            self.ask_name(w, &view.title);
        }
    }

    fn ask_name(&self, w: &Rc<Workspace>, name: &str) {
        let localization = w.localization();
        let (dialog, entry) = crate::alert::name_prompt(&localization, &localization.text(MessageId::BRUSH_SETTINGS_RENAME_TITLE), name, "brush-settings-name",
            glib::clone!(#[weak] w, #[upgrade_or] Ok(()), move |name| w.gpu.borrow().as_ref().map_or(Ok(()), |gpu| gpu.session.check_brush_name(name))));
        let (workspace, naming, window) = (self.workspace.borrow().clone(), self.naming.clone(), w.window.clone());
        glib::MainContext::default().spawn_local(async move {
            let intent = layer_ui::DialogIntent::alert_editor(Some(layer_ui::DialogPrimary::Action), false);
            let saved = crate::alert::choose_intent(dialog, &window, intent, Some("save"), &[]).await == "save";
            naming.set(false);
            send(&workspace, UiAction::BrushSettings { action: if saved { BrushSettingsAction::Rename { name: entry.text().into() } } else { BrushSettingsAction::CancelRename } });
        });
    }

    #[cfg(test)]
    pub(crate) fn pad_polling(&self) -> bool {
        self.pad_tick.borrow().is_some()
    }

    #[cfg(test)]
    pub(crate) fn shown_pad(&self) -> Option<u64> {
        self.pad_request.get().filter(|_| self.pad_image.borrow().is_some())
    }

    #[cfg(test)]
    pub(crate) fn pad_alpha_span(&self) -> f32 {
        let mut binding = self.pad_image.borrow_mut();
        let Some((surface, _)) = binding.as_mut() else { return 0. };
        let (width, height, stride) = (surface.width() as usize, surface.height() as usize, surface.stride() as usize);
        let Ok(data) = surface.data() else { return 0. };
        let (mut min_x, mut max_x) = (width, 0usize);
        for y in 0..height {
            let row = &data[y * stride..y * stride + width];
            for (x, &a) in row.iter().enumerate() {
                if a > 4 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        if max_x <= min_x || width == 0 { 0. } else { (max_x - min_x) as f32 / width as f32 }
    }

    fn refresh_pad(&self, w: &Rc<Workspace>, pad_color: [f32; 4]) -> bool {
        let result = w.gpu.borrow_mut().as_mut().map(|gpu| gpu.session.brush_pad_stamp(self.pad_request.get()));
        let Some(Ok(result)) = result else { return false };
        let Some(stamp) = result else { return true };
        let pending = stamp.pending;
        if let Some((request, _, surface)) = crate::workspace::toolbar_components::stamp_image(stamp) {
            self.pad_request.set(Some(request));
            self.pad_image.replace(Some((surface, pad_color)));
        } else if let Some((_, color)) = self.pad_image.borrow_mut().as_mut() {
            *color = pad_color;
        }
        self.pad.queue_draw();
        pending
    }

    fn refresh_inputs((inputs, shown): &mut (gtk::Box, Vec<layer_ui::PenInput>), setting: &layer_ui::BrushSettingRow) {
        shown.clone_from(&setting.inputs);
        while let Some(child) = inputs.first_child() { inputs.remove(&child); }
        if setting.inputs.is_empty() {
            let add = crate::icons::image("layer-pen-symbolic");
            add.set_pixel_size(14);
            add.add_css_class("brush-setting-pen-add");
            inputs.append(&add);
            return;
        }
        let shown = if setting.inputs.len() > 3 { 2 } else { setting.inputs.len() };
        for input in &setting.inputs[..shown] {
            let icon = crate::icons::image(input.icon());
            icon.set_pixel_size(14);
            inputs.append(&icon);
        }
        if setting.inputs.len() > shown {
            let more = gtk::Label::new(Some(&format!("+{}", setting.inputs.len() - shown)));
            more.add_css_class("caption");
            inputs.append(&more);
        }
    }

    fn refresh_sections(&self, view: &BrushSettingsView) {
        let mut rows = self.section_rows.borrow_mut();
        let same = rows.len() == view.sections.len() && rows.iter().zip(&view.sections).all(|((s, ..), g)| *s == g.section);
        if !same {
            while let Some(child) = self.sections.first_child() { self.sections.remove(&child); }
            rows.clear();
            for group in &view.sections {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let label = gtk::Label::new(Some(&group.label));
                label.set_xalign(0.);
                label.set_hexpand(true);
                let dot = gtk::Label::new(Some("•"));
                dot.add_css_class("brush-setting-changed");
                line.append(&label);
                line.append(&dot);
                let row = gtk::ListBoxRow::new();
                row.set_widget_name(&format!("brush-settings-section-{}", serde_json::to_value(group.section).unwrap().as_str().unwrap()));
                row.set_child(Some(&line));
                self.sections.append(&row);
                rows.push((group.section, row, label, dot));
            }
        }
        for ((_, row, label, dot), group) in rows.iter().zip(&view.sections) {
            label.set_text(&group.label);
            dot.set_visible(group.changed);
            if view.query.is_empty() && group.section == view.section && !row.is_selected() {
                self.sections.select_row(Some(row));
            }
        }
        if !view.query.is_empty() {
            self.sections.unselect_all();
        }
    }

    fn refresh_form(&self, w: &Rc<Workspace>, state: &layer_ui::UiState, view: &BrushSettingsView) {
        let schema = Schema {
            preset: view.preset,
            shown: view.shown.iter().map(|group| group.section).collect(),
            rows: view.shown.iter().flat_map(|group| group.rows.iter().map(|row| (row.setting.id, row.setting.numeric.kind))).collect(),
            choices: view.shown.iter().flat_map(|group| group.choices.iter().filter_map(|choice| match &choice.option {
                layer_ui::ToolOption::Choice { id, .. } | layer_ui::ToolOption::Checklist { id, .. } => Some(*id),
                _ => None,
            })).collect(),
        };
        self.empty.set_visible(view.shown.is_empty());
        if *self.schema.borrow() != schema {
            self.build_form(w, state, view);
            *self.schema.borrow_mut() = schema;
        }
        let mut rows = self.rows.borrow_mut();
        for group in &view.shown {
            for setting in &group.rows {
                let Some(row) = rows.iter_mut().find(|row| row.id == setting.setting.id) else { continue };
                row.control.set_spec(setting.setting.numeric.clone());
                row.control.set_value(f64::from(setting.setting.value));
                row.dot.set_visible(setting.changed);
                row.dot.set_tooltip_text(Some(&setting.default_tooltip));
                if let Some(shown) = setting.in_tool_panel { row.eye.set_active(shown); }
                row.control.set_band(setting.pen_range.map(|range| range.map(f64::from)));
                if row.inputs.1 != setting.inputs { Self::refresh_inputs(&mut row.inputs, setting); }
                row.pen.set_tooltip_text(Some(&setting.pen_tooltip));
                for (dynamic_id, amount) in &row.dynamics {
                    if let Some(dynamic) = setting.dynamics.iter().find(|dynamic| dynamic.setting.id == *dynamic_id) {
                        amount.set_value(f64::from(dynamic.setting.value));
                    }
                }
            }
            for choice in &group.choices {
                let (layer_ui::ToolOption::Choice { id, .. } | layer_ui::ToolOption::Checklist { id, .. }) = &choice.option else { continue };
                if let Some((_, field, dot)) = self.choices.borrow_mut().iter_mut().find(|(choice_id, ..)| choice_id == id) {
                    field.refresh(&choice.option);
                    dot.set_visible(choice.changed);
                }
            }
        }
    }

    fn build_form(&self, w: &Rc<Workspace>, state: &layer_ui::UiState, view: &BrushSettingsView) {
        while let Some(child) = self.form.first_child() { self.form.remove(&child); }
        self.rows.borrow_mut().clear();
        self.choices.borrow_mut().clear();
        let context = state.toolbar_context();
        let localization = w.localization();
        let show = localization.text(MessageId::BRUSH_SETTINGS_SHOW_IN_TOOL_PANEL);
        let eyes = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let searching = !view.query.is_empty();
        for group in &view.shown {
            if searching {
                let heading = gtk::Label::new(Some(&group.label));
                heading.add_css_class("heading");
                heading.add_css_class("dim-label");
                heading.set_xalign(0.);
                heading.set_margin_top(if self.form.first_child().is_some() { crate::panel_controls::SPACING } else { 0 });
                self.form.append(&heading);
            }
            for choice in &group.choices {
                let (layer_ui::ToolOption::Choice { id, .. } | layer_ui::ToolOption::Checklist { id, .. }) = &choice.option else { continue };
                let field = crate::tool_extra::ExtraField::new(w, &choice.option, context);
                let dot = change_dot();
                let choice_id = *id;
                let weak = Rc::downgrade(w);
                dot.connect_clicked(move |_| send(&weak, UiAction::ResetToolSetting { id: choice_id.into() }));
                if matches!(choice.option, layer_ui::ToolOption::Checklist { .. }) {
                    let line = gtk::Box::new(gtk::Orientation::Horizontal, crate::panel_controls::COMPOUND_SPACING);
                    line.append(&field.root);
                    line.append(&dot);
                    self.form.append(&line);
                } else {
                    if let Some(caption) = field.root.first_child() {
                        field.root.insert_child_after(&dot, Some(&caption));
                    }
                    self.form.append(&field.root);
                }
                self.choices.borrow_mut().push((*id, field, dot));
            }
            for setting in &group.rows {
                let control = NumberControl::panel(setting.setting.numeric.clone(), &setting.setting.label, localization.clone());
                control.fit_spin_width();
                control.set_hexpand(true);
                control.set_widget_name(&format!("brush-setting-{}", setting.setting.id));
                let id = setting.setting.id;
                let weak = Rc::downgrade(w);
                crate::tool_panels::connect_setting(&control, id, setting.setting.preview, glib::clone!(#[strong] weak, move |action| send(&weak, action)));
                let dot = change_dot();
                dot.connect_clicked(glib::clone!(#[strong] weak, move |_| {
                    send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
                }));
                let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                let inputs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                inputs.add_css_class("dim-label");
                inputs.set_valign(gtk::Align::Center);
                let pen = gtk::MenuButton::new();
                pen.add_css_class("flat");
                pen.add_css_class("brush-setting-pen");
                pen.set_widget_name(&format!("brush-setting-pen-{id}"));
                pen.set_child(Some(&inputs));
                pen.set_visible(!setting.dynamics.is_empty());
                let menu = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
                menu.set_margin_start(6);
                menu.set_margin_end(6);
                menu.set_margin_top(6);
                menu.set_margin_bottom(6);
                menu.set_size_request(280, -1);
                menu.add_css_class("brush-setting-dynamics");
                let labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
                let values = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
                let dynamics = setting.dynamics.iter().map(|dynamic| {
                    let amount = NumberControl::labeled_inline(dynamic.setting.numeric.clone(), &dynamic.setting.label, &dynamic.setting.label, &labels, &values, localization.clone());
                    amount.fit_spin_width();
                    amount.set_widget_name(&format!("brush-setting-{}", dynamic.setting.id));
                    let dynamic_id = dynamic.setting.id;
                    crate::tool_panels::connect_setting(&amount, dynamic_id, dynamic.setting.preview, glib::clone!(#[strong] weak, move |action| send(&weak, action)));
                    menu.append(&amount);
                    (dynamic_id, amount)
                }).collect::<Vec<_>>();
                let popover = gtk::Popover::new();
                popover.set_child(Some(&menu));
                pen.set_popover(Some(&popover));
                suffix.append(&pen);
                suffix.append(&dot);
                control.caption_suffix(&suffix);
                let eye = gtk::ToggleButton::new();
                eye.set_icon_name("view-conceal-symbolic");
                eye.add_css_class("flat");
                eye.add_css_class("brush-setting-eye");
                eye.connect_active_notify(|eye| eye.set_icon_name(if eye.is_active() { "view-reveal-symbolic" } else { "view-conceal-symbolic" }));
                eye.set_valign(gtk::Align::Center);
                eye.set_tooltip_text(Some(&show));
                eye.update_property(&[gtk::accessible::Property::Label(&show)]);
                eye.set_widget_name(&format!("brush-setting-eye-{id}"));
                let updating = self.updating.clone();
                eye.connect_toggled(glib::clone!(#[strong] weak, move |_| {
                    if !updating.get() {
                        send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } });
                    }
                }));
                let line = gtk::Box::new(gtk::Orientation::Horizontal, crate::panel_controls::CONTROL_SPACING);
                line.append(&control);
                if setting.in_tool_panel.is_some() {
                    eyes.add_widget(&eye);
                    line.append(&eye);
                } else {
                    let always = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    eyes.add_widget(&always);
                    line.append(&always);
                }
                self.form.append(&line);
                let mut inputs = (inputs, Vec::new());
                Self::refresh_inputs(&mut inputs, setting);
                self.rows.borrow_mut().push(Row { id, inputs, pen, dynamics, control, dot, eye });
            }
        }
    }
}
