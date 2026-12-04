use crate::number_control::NumberControl;
use crate::workspace::Workspace;
use adw::prelude::*;
use gtk::glib;
use layer_ui::{BrushRowMenuItem, BrushSettingsAction, BrushSettingsSection, BrushSettingsView, MessageId, UiAction};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

const EYE_WIDTH: i32 = 28;
const EYE_GAP: i32 = 8;
const HEADING_GAP: i32 = 20;
const HEADING_SPACE: i32 = 4;
const RAIL_WIDTH: i32 = 168;
const PAGE_WIDTH: i32 = 360;
const PEN_CURVE_WIDTH: i32 = 280;

struct Row {
    id: &'static str,
    inputs: (gtk::Box, Vec<layer_ui::PenInput>),
    pen: gtk::MenuButton,
    dynamics: Vec<(&'static str, NumberControl)>,
    control: NumberControl,
    dot: gtk::Button,
    eye: gtk::ToggleButton,
}

type TipEntry = (std::sync::Arc<str>, bool, Option<usize>);

#[derive(Default, PartialEq)]
struct Schema {
    preset: u32,
    pinned: Vec<&'static str>,
    shown: Vec<BrushSettingsSection>,
    rows: Vec<(&'static str, layer_ui::NumericKind)>,
    choices: Vec<&'static str>,
    colors: Vec<&'static str>,
    tip: Option<(layer_ui::BrushTipShape, Vec<TipEntry>, bool)>,
    pen: Vec<(layer_ui::PenInput, Vec<&'static str>, Vec<&'static str>)>,
    unused: Vec<layer_ui::PenInput>,
}

struct Section {
    section: BrushSettingsSection,
    row: gtk::ListBoxRow,
    label: gtk::Label,
    dot: gtk::Box,
    chip: gtk::Button,
    chip_dot: gtk::Box,
}

type PadImage = Rc<RefCell<Option<(gtk::cairo::ImageSurface, [f32; 4])>>>;

#[derive(Default)]
struct PadCapture {
    points: Vec<layer_ui::PadPoint>,
    is_pen: bool,
    measured_tilt: bool,
    barrel_twist: bool,
    start_event_ms: Option<u32>,
    start_monotonic_us: u64,
    last_pressure: f32,
}

impl PadCapture {
    fn reset(&mut self, event: Option<&gtk::gdk::Event>) {
        self.points.clear();
        let tool = event.and_then(|e| e.device_tool());
        self.is_pen = tool.is_some();
        let axes = tool.as_ref().map_or(gtk::gdk::AxisFlags::empty(), |t| t.axes());
        self.barrel_twist = axes.contains(gtk::gdk::AxisFlags::ROTATION);
        self.measured_tilt = axes.contains(gtk::gdk::AxisFlags::XTILT)
            || axes.contains(gtk::gdk::AxisFlags::YTILT);
        self.start_event_ms = event
            .map(|e| e.time())
            .filter(|&time| time != gtk::gdk::CURRENT_TIME);
        self.start_monotonic_us = glib::monotonic_time().max(0) as u64;
        self.last_pressure = 1.0;
    }

    fn push(&mut self, event: Option<&gtk::gdk::Event>, x: f64, y: f64) {
        if self.points.len() >= layer_ui::MAX_PAD_POINTS {
            return;
        }
        let axis = |use_: gtk::gdk::AxisUse| event.and_then(|e| e.axis(use_)).map(|v| v as f32);
        let pressure = if self.is_pen {
            axis(gtk::gdk::AxisUse::Pressure)
                .unwrap_or(self.last_pressure)
                .clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.last_pressure = pressure;
        let tilt = [
            axis(gtk::gdk::AxisUse::Xtilt).unwrap_or(0.0) * std::f32::consts::FRAC_PI_2,
            axis(gtk::gdk::AxisUse::Ytilt).unwrap_or(0.0) * std::f32::consts::FRAC_PI_2,
        ];
        if tilt != [0.0, 0.0] {
            self.measured_tilt = true;
        }
        let twist = axis(gtk::gdk::AxisUse::Rotation).unwrap_or(0.0) * std::f32::consts::TAU;
        let now_us = glib::monotonic_time().max(0) as u64;
        let event_ms = event
            .map(|e| e.time())
            .filter(|&time| time != gtk::gdk::CURRENT_TIME);
        let elapsed_us = match (self.start_event_ms, event_ms) {
            (Some(start_ms), Some(ms)) => {
                u64::from((ms.wrapping_sub(start_ms) as i32).max(0) as u32) * 1_000
            }
            _ => now_us.saturating_sub(self.start_monotonic_us),
        };
        let prev = self.points.last().map_or(0, |p| p.elapsed_micros);
        let elapsed_micros = (elapsed_us.min(u64::from(u32::MAX)) as u32).max(prev);
        self.points.push(layer_ui::PadPoint {
            x: x as f32,
            y: y as f32,
            pressure,
            tilt,
            twist,
            elapsed_micros,
        });
    }

    fn action(&self, points: Vec<layer_ui::PadPoint>) -> BrushSettingsAction {
        BrushSettingsAction::PadStroke {
            points,
            is_pen: self.is_pen,
            measured_tilt: self.measured_tilt,
            barrel_twist: self.barrel_twist,
        }
    }
}

pub struct BrushSettingsDialog {
    pub(crate) dialog: adw::Dialog,
    workspace: RefCell<Weak<Workspace>>,
    shown: Cell<bool>,
    naming: Rc<Cell<bool>>,
    updating: Rc<Cell<bool>>,
    name: gtk::Label,
    eyebrow: gtk::Label,
    changes: gtk::Label,
    actions: gtk::Box,
    action_buttons: RefCell<Vec<(BrushSettingsAction, gtk::Button)>>,
    main: gtk::Box,
    rail: gtk::Box,
    divider: gtk::Separator,
    list: gtk::ScrolledWindow,
    sections: gtk::ListBox,
    chips_scroller: gtk::ScrolledWindow,
    chips: gtk::Box,
    page: gtk::Box,
    search: gtk::SearchEntry,
    resize: crate::dialog_content::DialogContent,
    menu: gtk::PopoverMenu,
    row_menu: gtk::PopoverMenu,
    undo: gtk::Button,
    redo: gtk::Button,
    pad: gtk::DrawingArea,
    pad_hint: gtk::Label,
    pad_image: PadImage,
    pad_request: Cell<Option<u64>>,
    pad_tick: RefCell<Option<gtk::TickCallbackId>>,
    pad_points: Rc<RefCell<PadCapture>>,
    scroller: gtk::ScrolledWindow,
    scroll_body: gtk::Box,
    form: gtk::Box,
    more: gtk::Button,
    empty: gtk::Label,
    rows: RefCell<Vec<Row>>,
    choices: RefCell<Vec<(&'static str, crate::tool_extra::ExtraField, gtk::Button)>>,
    schema: RefCell<Schema>,
    shown_page: RefCell<Option<(BrushSettingsSection, String)>>,
    section_rows: RefCell<Vec<Section>>,
    kind: gtk::DropDown,
    kind_line: gtk::Box,
    kind_slots: [gtk::Box; 2],
    kind_label: gtk::Label,
    kind_dot: gtk::Button,
    kind_actions: RefCell<Vec<UiAction>>,
    curves: RefCell<Vec<(layer_ui::PenInput, crate::curve_editor::CurveEditor)>>,
    amounts: RefCell<Vec<(&'static str, NumberControl)>>,
    colors: RefCell<Vec<(&'static str, Rc<crate::color_editor::ColorButton>, gtk::Button)>>,
}

fn send(workspace: &Weak<Workspace>, action: UiAction) {
    if let Some(w) = workspace.upgrade() {
        w.dispatch(action);
    }
}

fn dot_mark() -> gtk::Box {
    let mark = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    mark.add_css_class("brush-setting-dot");
    mark.set_halign(gtk::Align::Center);
    mark.set_valign(gtk::Align::Center);
    mark
}

fn report_pad(pad: &gtk::DrawingArea, workspace: Weak<Workspace>) {
    let pad = pad.downgrade();
    glib::idle_add_local_once(move || {
        let Some(pad) = pad.upgrade().filter(|pad| pad.width() > 0 && pad.height() > 0) else { return };
        let size = [pad.width() as f32, pad.height() as f32];
        send(&workspace, UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size, scale: pad.scale_factor() as f32 } });
    });
}

fn change_dot() -> gtk::Button {
    let dot = gtk::Button::new();
    dot.set_child(Some(&dot_mark()));
    dot.add_css_class("flat");
    dot.add_css_class("brush-setting-changed");
    dot.set_valign(gtk::Align::Center);
    dot.set_focus_on_click(false);
    dot.set_child_visible(false);
    dot
}

fn set_dot(dot: &gtk::Button, changed: bool, tooltip: &str) {
    dot.set_child_visible(changed);
    dot.set_tooltip_text(Some(tooltip));
    dot.update_property(&[gtk::accessible::Property::Label(tooltip)]);
}

fn spacer() -> gtk::Box {
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_size_request(EYE_WIDTH, -1);
    spacer
}

fn uppercase(label: &gtk::Label) {
    let attributes = gtk::pango::AttrList::new();
    attributes.insert(gtk::pango::AttrInt::new_text_transform(gtk::pango::TextTransform::Uppercase));
    attributes.insert(gtk::pango::AttrInt::new_letter_spacing(gtk::pango::SCALE / 2));
    label.set_attributes(Some(&attributes));
}

impl BrushSettingsDialog {
    pub fn new() -> Self {
        let dialog = adw::Dialog::builder()
            .content_width(880)
            .content_height(680)
            .build();
        dialog.set_widget_name("brush-settings");
        let eyebrow = gtk::Label::new(None);
        eyebrow.add_css_class("brush-settings-eyebrow");
        uppercase(&eyebrow);
        let changes = gtk::Label::new(None);
        changes.set_widget_name("brush-settings-changes");
        changes.add_css_class("brush-settings-eyebrow");
        let eyebrow_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        eyebrow_line.append(&eyebrow);
        eyebrow_line.append(&changes);
        let name = gtk::Label::new(None);
        name.set_widget_name("brush-settings-name");
        name.add_css_class("heading");
        name.set_xalign(0.);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
        titles.set_widget_name("brush-settings-titles");
        titles.set_valign(gtk::Align::Center);
        titles.set_margin_start(4);
        titles.append(&eyebrow_line);
        titles.append(&name);
        let header = adw::HeaderBar::new();
        header.set_show_start_title_buttons(false);
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        header.pack_start(&titles);
        let kind_label = gtk::Label::new(None);
        kind_label.add_css_class("dim-label");
        let kind = gtk::DropDown::from_strings(&[]);
        kind.set_widget_name("brush-settings-type");
        let kind_dot = change_dot();
        let kind_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        kind_line.append(&kind_label);
        kind_line.append(&kind);
        kind_line.append(&kind_dot);
        kind_line.set_visible(false);
        let header_kind = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header_kind.set_margin_start(12);
        header_kind.append(&kind_line);
        header.pack_start(&header_kind);
        let menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        crate::menu_presentation::configure(&menu, layer_ui::MenuTarget::Button, None);
        let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").popover(&menu).build();
        more.set_widget_name("brush-settings-more");
        more.add_css_class("flat");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let undo = gtk::Button::from_icon_name("edit-undo-symbolic");
        undo.set_widget_name("brush-settings-undo");
        let redo = gtk::Button::from_icon_name("edit-redo-symbolic");
        redo.set_widget_name("brush-settings-redo");
        for button in [&undo, &redo] { button.add_css_class("flat"); }
        let rule = gtk::Separator::new(gtk::Orientation::Vertical);
        rule.add_css_class("brush-settings-header-rule");
        header.pack_end(&more);
        header.pack_end(&actions);
        header.pack_end(&rule);
        header.pack_end(&redo);
        header.pack_end(&undo);
        let pad = gtk::DrawingArea::new();
        pad.set_widget_name("brush-settings-pad");
        pad.add_css_class("brush-settings-pad");
        pad.set_size_request(-1, 148);
        pad.set_hexpand(true);
        pad.set_overflow(gtk::Overflow::Hidden);
        let pad_hint = gtk::Label::new(None);
        pad_hint.set_widget_name("brush-settings-pad-hint");
        pad_hint.add_css_class("caption");
        pad_hint.add_css_class("brush-settings-pad-hint");
        pad_hint.set_can_target(false);
        pad_hint.set_valign(gtk::Align::End);
        pad_hint.set_halign(gtk::Align::End);
        pad_hint.set_margin_end(12);
        pad_hint.set_margin_bottom(8);
        let pad_overlay = gtk::Overlay::new();
        pad_overlay.set_child(Some(&pad));
        pad_overlay.add_overlay(&pad_hint);
        pad_overlay.set_margin_start(10);
        pad_overlay.set_margin_end(10);
        pad_overlay.set_margin_top(8);
        pad_overlay.set_margin_bottom(8);
        let search = gtk::SearchEntry::new();
        search.set_widget_name("brush-settings-search");
        search.set_max_width_chars(8);
        let sections = gtk::ListBox::new();
        sections.set_widget_name("brush-settings-sections");
        sections.add_css_class("navigation-sidebar");
        sections.set_selection_mode(gtk::SelectionMode::Single);
        let list = crate::input::pen_scroller(gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&sections)
            .vexpand(true)
            .build());
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 6);
        rail.set_widget_name("brush-settings-rail");
        rail.add_css_class("brush-settings-rail");
        let rail_kind = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rail.append(&rail_kind);
        rail.append(&search);
        rail.append(&list);
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chips.set_widget_name("brush-settings-chips");
        let chips_scroller = crate::input::pen_scroller(gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&chips)
            .visible(false)
            .build());
        chips_scroller.add_css_class("brush-settings-chip-row");
        let form = gtk::Box::new(gtk::Orientation::Vertical, 0);
        form.set_widget_name("brush-settings-form");
        form.set_margin_start(16);
        form.set_margin_end(20);
        form.set_margin_top(8);
        form.set_margin_bottom(24);
        let more_line = gtk::Button::new();
        more_line.set_widget_name("brush-settings-more-settings");
        more_line.add_css_class("flat");
        more_line.add_css_class("brush-settings-more-line");
        more_line.set_halign(gtk::Align::Start);
        more_line.set_margin_start(EYE_WIDTH + EYE_GAP);
        more_line.set_margin_top(HEADING_SPACE);
        let more_label = gtk::Label::new(None);
        more_label.set_wrap(true);
        more_label.set_xalign(0.);
        more_line.set_child(Some(&more_label));
        let empty = gtk::Label::new(None);
        empty.add_css_class("dim-label");
        empty.set_margin_top(24);
        empty.set_visible(false);
        let scroll_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        scroll_body.set_focusable(true);
        scroll_body.append(&form);
        scroll_body.append(&empty);
        let scroller = crate::input::pen_scroller(gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&scroll_body)
            .vexpand(true)
            .hexpand(true)
            .build());
        scroller.set_widget_name("brush-settings-scroller");
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.set_widget_name("brush-settings-page");
        page.append(&chips_scroller);
        page.append(&scroller);
        let divider = gtk::Separator::new(gtk::Orientation::Vertical);
        let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        main.set_vexpand(true);
        main.append(&rail);
        main.append(&divider);
        main.append(&page);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&pad_overlay);
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        body.append(&main);
        let view = adw::ToolbarView::new();
        view.set_widget_name("brush-settings-content");
        view.add_top_bar(&header);
        view.set_content(Some(&body));
        let row_menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        row_menu.set_widget_name("brush-setting-menu");
        row_menu.set_parent(&body);
        let resize = crate::dialog_content::new(gtk::Orientation::Vertical, 0);
        resize.append(&view);
        resize.set_widget_name("dialog-panes");
        dialog.set_child(Some(&resize));
        crate::page_dialog::configure(&dialog, crate::page_dialog::Metadata::new().header(&view, &header).title(&name, "label").hide(&titles));
        let this = Self {
            dialog,
            workspace: RefCell::new(Weak::new()),
            shown: Cell::new(false),
            naming: Rc::default(),
            updating: Rc::new(Cell::new(false)),
            name,
            eyebrow,
            changes,
            actions,
            action_buttons: RefCell::default(),
            main,
            rail,
            divider,
            list,
            sections,
            chips_scroller,
            chips,
            page,
            search,
            resize,
            menu,
            row_menu,
            undo,
            redo,
            pad,
            pad_hint,
            pad_image: Rc::default(),
            pad_request: Cell::new(None),
            pad_tick: RefCell::default(),
            pad_points: Rc::default(),
            scroller,
            scroll_body,
            form,
            more: more_line,
            empty,
            rows: RefCell::default(),
            choices: RefCell::default(),
            schema: RefCell::default(),
            shown_page: RefCell::default(),
            section_rows: RefCell::default(),
            kind,
            kind_line,
            kind_slots: [header_kind, rail_kind],
            kind_label,
            kind_dot,
            kind_actions: RefCell::default(),
            curves: RefCell::default(),
            amounts: RefCell::default(),
            colors: RefCell::default(),
        };
        this.set_single(false);
        this
    }

    fn set_single(&self, single: bool) {
        self.main.set_orientation(if single { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        self.rail.set_size_request(if single { -1 } else { RAIL_WIDTH }, -1);
        if single { self.rail.remove_css_class("pane"); } else { self.rail.add_css_class("pane"); }
        self.list.set_visible(!single);
        self.divider.set_visible(!single);
        self.chips_scroller.set_visible(single);
        let slot = &self.kind_slots[usize::from(single)];
        if self.kind_line.parent().as_ref() != Some(slot.upcast_ref()) {
            if let Some(parent) = self.kind_line.parent().and_downcast::<gtk::Box>() { parent.remove(&self.kind_line); }
            slot.append(&self.kind_line);
        }
        self.show_kind_slots();
        for label in [&self.eyebrow, &self.changes] {
            label.set_ellipsize(if single { gtk::pango::EllipsizeMode::End } else { gtk::pango::EllipsizeMode::None });
        }
    }

    fn show_kind_slots(&self) {
        for slot in &self.kind_slots { slot.set_visible(slot.first_child().is_some_and(|line| line.get_visible())); }
    }

    pub fn bind(self: &Rc<Self>, w: &Rc<Workspace>) {
        *self.workspace.borrow_mut() = Rc::downgrade(w);
        let this = Rc::downgrade(self);
        w.on_localization(glib::clone!(#[strong] this, move |localization| {
            let Some(this) = this.upgrade() else { return false };
            let title = localization.text(MessageId::BRUSH_SETTINGS_TITLE);
            this.dialog.set_title(&title);
            this.eyebrow.set_text(&title);
            this.search.set_placeholder_text(Some(&localization.text(MessageId::BRUSH_SETTINGS_SEARCH)));
            this.undo.set_tooltip_text(Some(&localization.text(MessageId::COMMAND_UNDO)));
            this.redo.set_tooltip_text(Some(&localization.text(MessageId::COMMAND_REDO)));
            this.empty.set_text(&localization.text(MessageId::BRUSH_SETTINGS_NO_MATCH));
            true
        }));
        crate::dialog_content::on_resize(&self.resize, glib::clone!(#[strong] this, move |width| {
            let Some(this) = this.upgrade() else { return };
            let Some(w) = this.workspace.borrow().upgrade() else { return };
            let minimum = [RAIL_WIDTH as f32, this.page.measure(gtk::Orientation::Horizontal, -1).0.max(PAGE_WIDTH) as f32];
            let single = w.gpu.borrow().as_ref().map(|gpu| gpu.session.state()
                .editor_single_pane([w.window.width() as f32, w.window.height() as f32], width as f32, minimum));
            if let Some(single) = single && this.chips_scroller.get_visible() != single {
                this.set_single(single);
            }
        }));
        self.dialog.connect_closed(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            if this.shown.replace(false) {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Close });
            }
        }));
        self.sections.connect_row_activated(glib::clone!(#[strong] this, move |_, row| {
            let Some(this) = this.upgrade() else { return };
            let section = this.section_rows.borrow().iter().find(|shown| shown.row == *row).map(|shown| shown.section);
            if let Some(section) = section {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Section { section } });
            }
        }));
        self.more.connect_clicked(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            let Some(section) = this.shown_page.borrow().as_ref().map(|(section, _)| *section) else { return };
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::More { section } });
        }));
        self.kind.connect_selected_notify(glib::clone!(#[strong] this, move |kind| {
            let Some(this) = this.upgrade() else { return };
            if this.updating.get() { return; }
            let action = this.kind_actions.borrow().get(kind.selected() as usize).cloned();
            if let Some(action) = action { send(&this.workspace.borrow(), action); }
        }));
        self.kind_dot.connect_clicked(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "brush_type".into() } });
        }));
        self.search.set_key_capture_widget(Some(&self.rail));
        self.search.connect_search_changed(glib::clone!(#[strong] this, move |search| {
            let Some(this) = this.upgrade() else { return };
            if this.updating.get() { return; }
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Search { query: search.text().into() } });
        }));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let search = self.search.clone();
        keys.connect_key_pressed(glib::clone!(#[weak] w, #[upgrade_or] glib::Propagation::Proceed, move |_, key, keycode, modifiers| {
            if key.to_lower() == gtk::gdk::Key::f && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                search.grab_focus();
                return glib::Propagation::Stop;
            }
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
        self.pad.set_draw_func(move |_, cr, width, height| {
            let Some((surface, color)) = image.borrow().as_ref().cloned() else { return };
            let [r, g, b, a] = color.map(f64::from);
            cr.scale(f64::from(width) / f64::from(surface.width()), f64::from(height) / f64::from(surface.height()));
            cr.set_source_rgba(r, g, b, a);
            cr.mask_surface(&surface, 0., 0.).ok();
        });
        self.pad.connect_resize(glib::clone!(#[strong] this, move |pad, _, _| {
            if let Some(this) = this.upgrade() { report_pad(pad, this.workspace.borrow().clone()); }
        }));
        self.pad.connect_scale_factor_notify(glib::clone!(#[strong] this, move |pad| {
            if let Some(this) = this.upgrade() { report_pad(pad, this.workspace.borrow().clone()); }
        }));
        let drag = gtk::GestureDrag::new();
        drag.set_button(0);
        let capture = self.pad_points.clone();
        drag.connect_drag_begin(move |gesture, x, y| {
            let event = gesture.current_event();
            let mut capture = capture.borrow_mut();
            capture.reset(event.as_ref());
            capture.push(event.as_ref(), x, y);
        });
        let capture = self.pad_points.clone();
        drag.connect_drag_update(glib::clone!(#[strong] this, move |gesture, dx, dy| {
            let Some(this) = this.upgrade() else { return };
            let Some((x, y)) = gesture.start_point() else { return };
            let event = gesture.current_event();
            let mut capture = capture.borrow_mut();
            capture.push(event.as_ref(), x + dx, y + dy);
            if this.pad_tick.borrow().is_none() && capture.points.len() > 1 {
                let action = capture.action(capture.points.clone());
                drop(capture);
                send(&this.workspace.borrow(), UiAction::BrushSettings { action });
            }
        }));
        let capture = self.pad_points.clone();
        drag.connect_drag_end(glib::clone!(#[strong] this, move |gesture, dx, dy| {
            let Some(this) = this.upgrade() else { return };
            let event = gesture.current_event();
            let mut capture = capture.borrow_mut();
            if let Some((x, y)) = gesture.start_point() {
                capture.push(event.as_ref(), x + dx, y + dy);
            }
            let points = std::mem::take(&mut capture.points);
            if points.len() > 1 {
                let action = capture.action(points);
                drop(capture);
                send(&this.workspace.borrow(), UiAction::BrushSettings { action });
            }
        }));
        self.pad.add_controller(drag);
    }

    pub fn refresh(&self, w: &Rc<Workspace>, state: &layer_ui::UiState) {
        let Some(view) = &state.brush_settings else {
            self.shown_page.replace(None);
            if self.shown.replace(false) {
                crate::page_dialog::close_dialog(&self.dialog);
            }
            return;
        };
        self.updating.set(true);
        self.name.set_text(&view.title);
        self.changes.set_text(&view.changes_text);
        self.changes.set_visible(!view.changes_text.is_empty());
        self.undo.set_sensitive(view.can_undo);
        self.redo.set_sensitive(view.can_redo);
        self.pad_hint.set_text(&w.localization().text(MessageId::BRUSH_SETTINGS_PAD_HINT));
        self.pad_hint.set_visible(!view.pad_drawn);
        if self.refresh_pad(w, view.pad_color) && self.pad_tick.borrow().is_none() {
            let tick = self.pad.add_tick_callback(glib::clone!(#[weak] w, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                let color = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.state().brush_settings.as_ref().map(|view| view.pad_color));
                if color.is_some_and(|color| w.brush_settings.refresh_pad(&w, color)) { return glib::ControlFlow::Continue; }
                w.brush_settings.pad_tick.take();
                glib::ControlFlow::Break
            }));
            self.pad_tick.replace(Some(tick));
        }
        self.refresh_actions(view);
        self.refresh_type(view);
        self.refresh_sections(view);
        if self.search.text().as_str() != view.query {
            self.search.set_text(&view.query);
        }
        self.refresh_form(w, state, view);
        self.updating.set(false);
        if !self.shown.replace(true) {
            self.dialog.set_focus(Some(&self.scroll_body));
            crate::page_dialog::present_intent(&self.dialog, &w.window, view.dialog);
            self.scroll_body.grab_focus();
        }
        if view.naming && !self.naming.replace(true) {
            self.ask_name(w, &view.title);
        }
    }

    fn refresh_type(&self, view: &BrushSettingsView) {
        self.kind_line.set_visible(view.brush_type.is_some());
        self.show_kind_slots();
        let Some(kind) = &view.brush_type else { return };
        let actions = kind.options.iter().map(|option| option.action.clone()).collect::<Vec<_>>();
        if *self.kind_actions.borrow() != actions {
            let labels = kind.options.iter().map(|option| option.label.to_string()).collect::<Vec<_>>();
            self.kind.set_model(Some(&gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>())));
            self.kind_actions.replace(actions);
        }
        if let Some(index) = kind.options.iter().position(|option| option.selected) { self.kind.set_selected(index as u32); }
        self.kind_label.set_text(&kind.label);
        self.kind.update_property(&[gtk::accessible::Property::Label(&kind.label)]);
        set_dot(&self.kind_dot, kind.changed, &kind.default_tooltip);
    }

    fn refresh_actions(&self, view: &BrushSettingsView) {
        let mut buttons = self.action_buttons.borrow_mut();
        if !buttons.iter().map(|(action, _)| action).eq(view.actions.iter().map(|button| &button.action)) {
            while let Some(child) = self.actions.first_child() { self.actions.remove(&child); }
            buttons.clear();
            for item in &view.actions {
                let button = gtk::Button::new();
                button.set_child(Some(&crate::icons::image(&format!("layer-{}-symbolic", item.icon))));
                button.add_css_class("flat");
                button.set_widget_name(&format!("brush-settings-{}", action_id(&item.action)));
                let (action, workspace) = (item.action.clone(), self.workspace.borrow().clone());
                button.connect_clicked(move |_| send(&workspace, UiAction::BrushSettings { action: action.clone() }));
                self.actions.append(&button);
                buttons.push((item.action.clone(), button));
            }
        }
        for ((_, button), item) in buttons.iter().zip(&view.actions) {
            button.set_tooltip_text(Some(&item.label));
            button.update_property(&[gtk::accessible::Property::Label(&item.label)]);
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
    pub(crate) fn pad_ink(&self) -> Option<[f32; 4]> {
        let mut binding = self.pad_image.borrow_mut();
        let (surface, _) = binding.as_mut()?;
        let (width, height, stride) = (surface.width() as usize, surface.height() as usize, surface.stride() as usize);
        let data = surface.data().ok()?;
        let mut ink: Option<[usize; 4]> = None;
        for y in 0..height {
            for (x, _) in data[y * stride..y * stride + width].iter().enumerate().filter(|(_, alpha)| **alpha > 4) {
                let bounds = ink.get_or_insert([x, y, x, y]);
                *bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            }
        }
        ink.map(|[left, top, right, bottom]| [left as f32 / width as f32, top as f32 / height as f32, (right + 1) as f32 / width as f32, (bottom + 1) as f32 / height as f32])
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
        pen_glyphs(inputs, &setting.inputs, 3);
        if setting.inputs.is_empty() {
            let add = crate::icons::image("layer-pen-symbolic");
            add.set_pixel_size(14);
            add.add_css_class("brush-setting-pen-add");
            inputs.append(&add);
        }
    }

    fn refresh_sections(&self, view: &BrushSettingsView) {
        let mut rows = self.section_rows.borrow_mut();
        let same = rows.len() == view.sections.len() && rows.iter().zip(&view.sections).all(|(shown, group)| shown.section == group.section);
        if !same {
            while let Some(child) = self.sections.first_child() { self.sections.remove(&child); }
            while let Some(child) = self.chips.first_child() { self.chips.remove(&child); }
            rows.clear();
            for group in &view.sections {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let label = gtk::Label::new(None);
                label.set_xalign(0.);
                label.set_hexpand(true);
                let dot = dot_mark();
                line.append(&label);
                line.append(&dot);
                let row = gtk::ListBoxRow::new();
                row.set_widget_name(&format!("brush-settings-section-{}", section_id(group.section)));
                row.set_child(Some(&line));
                self.sections.append(&row);
                let chip_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                let chip_dot = dot_mark();
                chip_line.append(&gtk::Label::new(None));
                chip_line.append(&chip_dot);
                let chip = gtk::Button::new();
                chip.set_widget_name(&format!("brush-settings-chip-{}", section_id(group.section)));
                chip.add_css_class("brush-settings-chip");
                chip.set_child(Some(&chip_line));
                let (section, workspace) = (group.section, self.workspace.borrow().clone());
                chip.connect_clicked(move |_| send(&workspace, UiAction::BrushSettings { action: BrushSettingsAction::Section { section } }));
                self.chips.append(&chip);
                rows.push(Section { section: group.section, row, label, dot, chip, chip_dot });
            }
        }
        let current = view.query.is_empty().then_some(view.section);
        for (shown, group) in rows.iter().zip(&view.sections) {
            shown.label.set_text(&group.label);
            if let Some(label) = shown.chip.child().and_then(|line| line.first_child()).and_downcast::<gtk::Label>() { label.set_text(&group.label); }
            shown.dot.set_visible(group.changed);
            shown.chip_dot.set_visible(group.changed);
            if current == Some(group.section) { shown.chip.add_css_class("selected"); } else { shown.chip.remove_css_class("selected"); }
        }
        match rows.iter().find(|shown| current == Some(shown.section)) {
            Some(shown) if !shown.row.is_selected() => self.sections.select_row(Some(&shown.row)),
            None => self.sections.unselect_all(),
            _ => {}
        }
    }

    fn refresh_form(&self, w: &Rc<Workspace>, state: &layer_ui::UiState, view: &BrushSettingsView) {
        let schema = Schema {
            preset: view.preset,
            pinned: view.pinned.iter().map(|row| row.setting.id).collect(),
            shown: view.shown.iter().map(|group| group.section).collect(),
            rows: view.shown.iter().flat_map(|group| group.rows.iter().map(|row| (row.setting.id, row.setting.numeric.kind))).collect(),
            choices: view.shown.iter().flat_map(|group| group.choices.iter().filter_map(layer_ui::BrushSettingsChoice::id)).collect(),
            colors: view.shown.iter().flat_map(|group| group.colors.iter().map(|color| color.id)).collect(),
            tip: view.tip_well.as_ref().filter(|_| shows(view, BrushSettingsSection::Tip)).map(|tip| (tip.shape,
                tip.tiles.iter().map(|tile| (tile.id.clone(), tile.selected, tile.order_index)).collect(), tip.order.is_some())),
            pen: if shows(view, BrushSettingsSection::Pen) { view.pen.active.iter().map(|input| (input.input,
                input.bindings.iter().map(|binding| binding.dynamic_id).collect(), input.addable.iter().map(|add| add.setting_id).collect())).collect() } else { Vec::new() },
            unused: if shows(view, BrushSettingsSection::Pen) { view.pen.unused.iter().map(|unused| unused.input).collect() } else { Vec::new() },
        };
        self.empty.set_visible(view.shown.is_empty());
        if *self.schema.borrow() != schema {
            self.build_form(w, state, view);
            *self.schema.borrow_mut() = schema;
        }
        let page = Some((view.section, view.query.clone()));
        if *self.shown_page.borrow() != page {
            self.shown_page.replace(page);
            self.scroller.vadjustment().set_value(0.);
        }
        if let Some(label) = self.more.child().and_downcast::<gtk::Label>() { label.set_text(view.more.as_deref().unwrap_or_default()); }
        self.more.set_visible(view.more.is_some());
        let mut rows = self.rows.borrow_mut();
        for setting in view.pinned.iter().chain(view.shown.iter().flat_map(|group| &group.rows)) {
            let Some(row) = rows.iter_mut().find(|row| row.id == setting.setting.id) else { continue };
            row.control.set_spec(setting.setting.numeric.clone());
            row.control.set_value(f64::from(setting.setting.value));
            set_dot(&row.dot, setting.changed, &setting.default_tooltip);
            if let Some(shown) = setting.in_tool_panel { row.eye.set_active(shown); }
            row.eye.set_tooltip_text(Some(&setting.panel_tooltip));
            row.eye.update_property(&[gtk::accessible::Property::Label(&setting.panel_tooltip)]);
            row.control.set_band(setting.pen_range.map(|range| range.map(f64::from)));
            if row.inputs.1 != setting.inputs { Self::refresh_inputs(&mut row.inputs, setting); }
            row.pen.set_tooltip_text(Some(&setting.pen_tooltip));
            for (dynamic_id, amount) in &row.dynamics {
                if let Some(dynamic) = setting.dynamics.iter().find(|dynamic| dynamic.setting.id == *dynamic_id) {
                    amount.set_value(f64::from(dynamic.setting.value));
                }
            }
        }
        for input in &view.pen.active {
            if let Some((_, editor)) = self.curves.borrow().iter().find(|(shown, _)| *shown == input.input) { editor.update(&input.curve, &w.localization()); }
            for binding in &input.bindings {
                if let Some((_, amount)) = self.amounts.borrow().iter().find(|(id, _)| *id == binding.dynamic_id) { amount.set_value(f64::from(binding.amount.value)); }
            }
        }
        for color in view.shown.iter().flat_map(|group| &group.colors) {
            if let Some((_, button, dot)) = self.colors.borrow().iter().find(|(id, ..)| *id == color.id) {
                button.set_color(color.color, w.view_color());
                set_dot(dot, color.changed, &color.default_tooltip);
            }
        }
        for choice in view.shown.iter().flat_map(|group| &group.choices).chain(view.tip_well.as_ref().and_then(|tip| tip.order.as_ref())) {
            let Some(id) = choice.id() else { continue };
            if let Some((_, field, dot)) = self.choices.borrow_mut().iter_mut().find(|(choice_id, ..)| *choice_id == id) {
                field.refresh(&choice.option);
                set_dot(dot, choice.changed, &choice.default_tooltip);
            }
        }
    }

    fn build_form(&self, w: &Rc<Workspace>, state: &layer_ui::UiState, view: &BrushSettingsView) {
        while let Some(child) = self.form.first_child() { self.form.remove(&child); }
        self.rows.borrow_mut().clear();
        self.choices.borrow_mut().clear();
        self.curves.borrow_mut().clear();
        self.amounts.borrow_mut().clear();
        self.colors.borrow_mut().clear();
        let context = state.toolbar_context();
        let labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        if !view.pinned.is_empty() {
            let pinned = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
            pinned.set_widget_name("brush-settings-pinned");
            for setting in &view.pinned { self.build_row(w, &pinned, setting); }
            self.form.append(&pinned);
            let rule = gtk::Separator::new(gtk::Orientation::Horizontal);
            rule.set_margin_top(10);
            rule.set_margin_bottom(6);
            self.form.append(&rule);
        }
        for (index, group) in view.shown.iter().enumerate() {
            let heading = gtk::Label::new(Some(&group.label));
            heading.add_css_class("heading");
            heading.set_xalign(0.);
            heading.set_margin_top(if index == 0 { HEADING_SPACE } else { HEADING_GAP });
            heading.set_margin_bottom(HEADING_SPACE);
            heading.set_widget_name(&format!("brush-settings-heading-{}", section_id(group.section)));
            self.form.append(&heading);
            let section = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
            self.form.append(&section);
            if let Some(tip) = view.tip_well.as_ref().filter(|_| group.section == BrushSettingsSection::Tip && view.query.is_empty()) {
                self.build_tip(w, &section, tip, context, &labels);
            }
            for color in &group.colors { self.build_color(w, &section, color, &labels); }
            let (toggles, choices): (Vec<_>, Vec<_>) = group.choices.iter().partition(|choice| matches!(choice.option, layer_ui::ToolOption::Checklist { .. }));
            for choice in choices { self.build_choice(w, &section, choice, context, Some(&labels)); }
            for setting in &group.rows { self.build_row(w, &section, setting); }
            for choice in toggles { self.build_choice(w, &section, choice, context, None); }
            if group.section == BrushSettingsSection::Pen && view.query.is_empty() { self.build_pen(w, &section, &view.pen); }
        }
        self.form.append(&self.more);
    }

    fn build_tip(&self, w: &Rc<Workspace>, section: &gtk::Box, tip: &layer_ui::BrushTipWellView, context: layer_ui::ToolbarContext, labels: &gtk::SizeGroup) {
        let weak = Rc::downgrade(w);
        let caption_line = |id: &str, caption: &str, control: &gtk::Widget, dot: &gtk::Button| {
            let label = gtk::Label::new(Some(caption));
            label.set_xalign(0.);
            let head = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
            head.append(&spacer());
            let named = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            named.append(&label);
            named.append(dot);
            head.append(&named);
            let body = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
            body.append(&spacer());
            control.set_hexpand(true);
            body.append(control);
            let row = gtk::Box::new(gtk::Orientation::Vertical, HEADING_SPACE);
            row.set_widget_name(&format!("brush-setting-row-{id}"));
            row.append(&head);
            row.append(&body);
            section.append(&row);
        };
        let shapes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shapes.add_css_class("linked");
        shapes.set_halign(gtk::Align::Start);
        let mut first: Option<gtk::ToggleButton> = None;
        for option in &tip.shape_options {
            let button = gtk::ToggleButton::with_label(&option.label);
            button.set_widget_name(&format!("brush-tip-shape-{}", serde_json::to_value(option.shape).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default()));
            button.set_active(option.selected);
            if let Some(first) = &first { button.set_group(Some(first)); } else { first = Some(button.clone()); }
            let (action, weak, updating) = (option.action.clone(), weak.clone(), self.updating.clone());
            button.connect_toggled(move |button| if button.is_active() && !updating.get() { send(&weak, action.clone()); });
            shapes.append(&button);
        }
        let dot = change_dot();
        set_dot(&dot, tip.shape_changed, &tip.shape_default_tooltip);
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "tip".into() } })));
        caption_line("tip_shape", &tip.shape_label, shapes.upcast_ref(), &dot);
        if tip.shape != layer_ui::BrushTipShape::Round {
            let well = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(4).row_spacing(4)
                .max_children_per_line(12).homogeneous(true).build();
            well.set_widget_name("brush-tip-well");
            let ink = if w.gpu.borrow().as_ref().is_some_and(|gpu| gpu.session.state().theme == layer_ui::Theme::Dark) {
                gtk::gdk::RGBA::new(0.965, 0.961, 0.957, 1.) } else { gtk::gdk::RGBA::new(0.141, 0.122, 0.192, 1.) };
            for (index, tile) in tip.tiles.iter().enumerate() {
                let picture = gtk::Picture::builder().width_request(36).height_request(36).can_shrink(true).build();
                let pixels = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.tip_preview(&tile.id));
                if let Some(pixels) = pixels.filter(|pixels| pixels.len() == (tip.preview_size * tip.preview_size) as usize) {
                    picture.set_paintable(Some(&crate::previews::mask_swatch(tip.preview_size, tip.preview_size, pixels.to_vec(), ink)));
                }
                let content = gtk::Overlay::new();
                content.set_child(Some(&picture));
                if let Some(index) = tile.order_index {
                    let badge = gtk::Label::new(Some(&(index + 1).to_string()));
                    badge.add_css_class("brush-tip-order");
                    badge.set_halign(gtk::Align::End);
                    badge.set_valign(gtk::Align::Start);
                    content.add_overlay(&badge);
                }
                let button = gtk::Button::builder().child(&content).tooltip_text(&*tile.label).build();
                button.set_widget_name(&format!("brush-tip-tile-{index}"));
                button.add_css_class("brush-tip-tile");
                if tile.selected { button.add_css_class("selected"); }
                button.update_property(&[gtk::accessible::Property::Label(&tile.label)]);
                let (action, weak) = (tile.action.clone(), weak.clone());
                button.connect_clicked(move |_| send(&weak, action.clone()));
                well.insert(&button, -1);
            }
            if let Some(import) = &tip.import {
                let button = gtk::Button::with_label("+");
                button.set_widget_name("brush-tip-import");
                button.add_css_class("brush-tip-tile");
                button.set_tooltip_text(Some(&import.label));
                button.update_property(&[gtk::accessible::Property::Label(&import.label)]);
                let (action, weak) = (import.action.clone(), weak.clone());
                button.connect_clicked(move |_| send(&weak, action.clone()));
                well.insert(&button, -1);
            }
            caption_line("tip_images", &tip.images_label, well.upcast_ref(), &change_dot());
        }
        if let Some(order) = &tip.order { self.build_choice(w, section, order, context, Some(labels)); }
    }

    fn build_color(&self, w: &Rc<Workspace>, section: &gtk::Box, color: &layer_ui::BrushSettingsColor, labels: &gtk::SizeGroup) {
        let (id, weak) = (color.id, Rc::downgrade(w));
        let button = crate::color_editor::ColorButton::new();
        button.widget.set_widget_name(&format!("brush-setting-color-{id}"));
        button.widget.set_halign(gtk::Align::Start);
        button.bind(w, move |w, color| w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: id.into(), color } }));
        let dot = change_dot();
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } })));
        let label = gtk::Label::new(Some(&color.label));
        label.set_xalign(0.);
        reset_on_double_click(label.upcast_ref(), weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
        let line = labeled_line(id, &label, &dot, button.widget.upcast_ref(), labels);
        install_row_menu(w, &line, id);
        section.append(&line);
        self.colors.borrow_mut().push((id, button, dot));
    }

    fn build_pen(&self, w: &Rc<Workspace>, section: &gtk::Box, pen: &layer_ui::BrushPenSectionView) {
        let weak = Rc::downgrade(w);
        let indent = |widget: &gtk::Widget| widget.set_margin_start(EYE_WIDTH + EYE_GAP);
        let note = gtk::Label::new(Some(&pen.note));
        note.add_css_class("dim-label");
        note.add_css_class("caption");
        note.set_wrap(true);
        note.set_xalign(0.);
        indent(note.upcast_ref());
        section.append(&note);
        let localization = w.localization();
        for input in &pen.active {
            let key = serde_json::to_value(input.input).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default();
            let heading = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            heading.set_widget_name(&format!("brush-pen-input-{key}"));
            heading.set_margin_top(HEADING_GAP / 2);
            indent(heading.upcast_ref());
            let glyph = crate::icons::image(input.icon);
            glyph.add_css_class("dim-label");
            heading.append(&glyph);
            let title = gtk::Label::new(Some(&input.label));
            title.add_css_class("heading");
            heading.append(&title);
            section.append(&heading);
            let editor = crate::curve_editor::CurveEditor::new(w, input.curve_target.clone(), &format!("brush-pen-{key}"), &input.label, &input.curve);
            indent(editor.root.upcast_ref());
            editor.root.set_halign(gtk::Align::Start);
            editor.root.set_size_request(PEN_CURVE_WIDTH, -1);
            section.append(&editor.root);
            self.curves.borrow_mut().push((input.input, editor));
            for binding in &input.bindings {
                let amount = NumberControl::panel(binding.amount.numeric.clone(), &binding.label, localization.clone());
                amount.fit_spin_width();
                amount.set_hexpand(true);
                amount.set_widget_name(&format!("brush-pen-amount-{}", binding.dynamic_id));
                crate::tool_panels::connect_setting(&amount, binding.dynamic_id, binding.amount.preview, glib::clone!(#[strong] weak, move |action| send(&weak, action)));
                let remove = gtk::Button::from_icon_name("window-close-symbolic");
                remove.add_css_class("flat");
                remove.set_valign(gtk::Align::Center);
                remove.set_widget_name(&format!("brush-pen-remove-{}", binding.dynamic_id));
                let (action, weak) = (binding.remove.clone(), weak.clone());
                remove.connect_clicked(move |_| send(&weak, action.clone()));
                let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
                line.append(&spacer());
                line.append(&amount);
                line.append(&remove);
                section.append(&line);
                self.amounts.borrow_mut().push((binding.dynamic_id, amount));
            }
            if !input.addable.is_empty() {
                let model = gtk::gio::Menu::new();
                let actions = gtk::gio::SimpleActionGroup::new();
                for (index, add) in input.addable.iter().enumerate() {
                    let action = gtk::gio::SimpleAction::new(&format!("add-{index}"), None);
                    let (dispatch, weak) = (add.action.clone(), weak.clone());
                    action.connect_activate(move |_, _| send(&weak, dispatch.clone()));
                    actions.add_action(&action);
                    model.append(Some(&add.label), Some(&format!("pen.add-{index}")));
                }
                let add = gtk::MenuButton::builder().label(&*pen.add_setting_label).menu_model(&model).build();
                add.insert_action_group("pen", Some(&actions));
                add.set_widget_name(&format!("brush-pen-add-{key}"));
                add.set_halign(gtk::Align::Start);
                indent(add.upcast_ref());
                section.append(&add);
            }
        }
        if !pen.unused.is_empty() {
            let line = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(10).row_spacing(0)
                .min_children_per_line(1).max_children_per_line(16).build();
            line.set_widget_name("brush-pen-more-inputs");
            line.set_margin_top(HEADING_SPACE);
            indent(line.upcast_ref());
            let title = gtk::Label::new(Some(&pen.more_inputs_label));
            title.add_css_class("dim-label");
            line.append(&title);
            for unused in &pen.unused {
                let button = gtk::Button::with_label(&unused.label);
                button.add_css_class("flat");
                button.add_css_class("brush-settings-more-line");
                let (action, weak) = (unused.action.clone(), weak.clone());
                button.connect_clicked(move |_| send(&weak, action.clone()));
                line.append(&button);
            }
            section.append(&line);
        }
    }

    fn build_choice(&self, w: &Rc<Workspace>, section: &gtk::Box, choice: &layer_ui::BrushSettingsChoice, context: layer_ui::ToolbarContext, labels: Option<&gtk::SizeGroup>) {
        let Some(id) = choice.id() else { return };
        let field = crate::tool_extra::ExtraField::new(w, &choice.option, context);
        let dot = change_dot();
        let weak = Rc::downgrade(w);
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| send(&weak, UiAction::ResetToolSetting { id: id.into() })));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
        line.set_widget_name(&format!("brush-setting-row-{id}"));
        line.append(&spacer());
        if let Some(labels) = labels {
            if let Some(caption) = field.root.first_child() {
                labels.add_widget(&caption);
                field.root.insert_child_after(&dot, Some(&caption));
                reset_on_double_click(&caption, weak, UiAction::ResetToolSetting { id: id.into() });
            }
            if let Some(bar) = field.root.last_child().filter(|bar| bar.has_css_class("selection-modes")) { bar.set_halign(gtk::Align::Start); }
            field.root.set_hexpand(true);
            line.append(&field.root);
        } else {
            let check = gtk::Box::new(gtk::Orientation::Horizontal, crate::panel_controls::COMPOUND_SPACING);
            check.append(&field.root);
            check.append(&dot);
            line.append(&check);
        }
        install_row_menu(w, &line, id);
        section.append(&line);
        self.choices.borrow_mut().push((id, field, dot));
    }

    fn build_row(&self, w: &Rc<Workspace>, section: &gtk::Box, setting: &layer_ui::BrushSettingRow) {
        let localization = w.localization();
        let control = NumberControl::panel(setting.setting.numeric.clone(), &setting.setting.label, localization.clone());
        control.fit_spin_width();
        control.set_hexpand(true);
        control.set_widget_name(&format!("brush-setting-{}", setting.setting.id));
        let id = setting.setting.id;
        let weak = Rc::downgrade(w);
        crate::tool_panels::connect_setting(&control, id, setting.setting.preview, glib::clone!(#[strong] weak, move |action| send(&weak, match action {
            UiAction::ResetToolSetting { id } => UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id } },
            action => action,
        })));
        let dot = change_dot();
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
        }));
        let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        suffix.add_css_class("brush-setting-suffix");
        let inputs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        inputs.add_css_class("dim-label");
        inputs.set_valign(gtk::Align::Center);
        let pen = gtk::MenuButton::new();
        pen.add_css_class("flat");
        pen.add_css_class("brush-setting-pen");
        pen.set_valign(gtk::Align::Center);
        pen.set_widget_name(&format!("brush-setting-pen-{id}"));
        pen.set_child(Some(&inputs));
        pen.set_visible(!setting.dynamics.is_empty());
        let menu = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        menu.set_margin_start(12);
        menu.set_margin_end(12);
        menu.set_margin_top(10);
        menu.set_margin_bottom(12);
        menu.set_size_request(280, -1);
        menu.add_css_class("brush-setting-dynamics");
        let title = gtk::Label::new(Some(&localization.text(MessageId::BRUSH_SETTINGS_PEN_DYNAMICS)));
        title.add_css_class("heading");
        title.set_xalign(0.);
        let subtitle = gtk::Label::new(Some(&setting.setting.label));
        subtitle.add_css_class("dim-label");
        subtitle.add_css_class("caption");
        subtitle.set_xalign(0.);
        subtitle.set_margin_bottom(HEADING_SPACE);
        menu.append(&title);
        menu.append(&subtitle);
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
        eye.add_css_class("flat");
        eye.add_css_class("brush-setting-eye");
        eye.set_valign(gtk::Align::Start);
        eye.set_focus_on_click(false);
        eye.set_widget_name(&format!("brush-setting-eye-{id}"));
        eye.connect_active_notify(|eye| eye.set_icon_name(if eye.is_active() { "view-reveal-symbolic" } else { "view-conceal-symbolic" }));
        eye.set_icon_name("view-conceal-symbolic");
        eye.set_active(setting.in_tool_panel.unwrap_or(true));
        eye.set_sensitive(setting.in_tool_panel.is_some());
        let updating = self.updating.clone();
        eye.connect_toggled(glib::clone!(#[strong] weak, move |_| {
            if !updating.get() {
                send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } });
            }
        }));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
        line.set_widget_name(&format!("brush-setting-row-{id}"));
        line.append(&eye);
        line.append(&control);
        install_row_menu(w, &line, id);
        section.append(&line);
        let mut inputs = (inputs, Vec::new());
        Self::refresh_inputs(&mut inputs, setting);
        self.rows.borrow_mut().push(Row { id, inputs, pen, dynamics, control, dot, eye });
    }

    fn show_row_menu(&self, w: &Rc<Workspace>, widget: &gtk::Widget, id: &str, x: f64, y: f64) {
        let items = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.state().brush_settings.as_ref().and_then(|view| view.row(id).map(|row| row.menu.clone())
            .or_else(|| view.choice(id).map(|choice| choice.menu.clone())))).unwrap_or_default();
        let Some(point) = self.row_menu.parent().and_then(|parent| widget.compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))).filter(|_| !items.is_empty()) else { return };
        let model = gtk::gio::Menu::new();
        let actions = gtk::gio::SimpleActionGroup::new();
        for (index, item) in items.into_iter().enumerate() {
            let name = format!("item-{index}");
            let action = gtk::gio::SimpleAction::new(&name, None);
            let label = match item {
                BrushRowMenuItem::Action { label, action: dispatch } => {
                    action.connect_activate(glib::clone!(#[weak] w, move |_, _| {
                        w.brush_settings.row_menu.popdown();
                        w.dispatch(dispatch.clone());
                    }));
                    label
                }
                BrushRowMenuItem::PenDynamics { label } => {
                    let id = id.to_string();
                    action.connect_activate(glib::clone!(#[weak] w, move |_, _| {
                        w.brush_settings.row_menu.popdown();
                        let pen = w.brush_settings.rows.borrow().iter().find(|row| row.id == id).map(|row| row.pen.clone());
                        if let Some(pen) = pen { pen.popup(); }
                    }));
                    label
                }
            };
            model.append(Some(&label), Some(&format!("row.{name}")));
            actions.add_action(&action);
        }
        self.row_menu.insert_action_group("row", Some(&actions));
        self.row_menu.set_menu_model(Some(&model));
        crate::menu_presentation::configure(&self.row_menu, layer_ui::MenuTarget::PreferenceReset,
            Some(gtk::gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
        self.row_menu.popup();
    }
}

pub(crate) fn pen_glyphs(glyphs: &gtk::Box, inputs: &[layer_ui::PenInput], room: usize) {
    while let Some(child) = glyphs.first_child() { glyphs.remove(&child); }
    let shown = if inputs.len() > room { room - 1 } else { inputs.len() };
    for input in &inputs[..shown] {
        let icon = crate::icons::image(input.icon());
        icon.set_pixel_size(14);
        glyphs.append(&icon);
    }
    if inputs.len() > shown {
        let more = gtk::Label::new(Some(&format!("+{}", inputs.len() - shown)));
        more.add_css_class("caption");
        glyphs.append(&more);
    }
}

fn labeled_line(id: &str, label: &gtk::Label, dot: &gtk::Button, control: &gtk::Widget, labels: &gtk::SizeGroup) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
    line.set_widget_name(&format!("brush-setting-row-{id}"));
    line.append(&spacer());
    labels.add_widget(label);
    let named = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    named.append(label);
    named.append(dot);
    line.append(&named);
    line.append(control);
    line
}

fn shows(view: &BrushSettingsView, section: BrushSettingsSection) -> bool {
    view.query.is_empty() && view.shown.iter().any(|group| group.section == section)
}

fn action_id(action: &BrushSettingsAction) -> String {
    serde_json::to_value(action).ok().and_then(|value| value.get("type").and_then(|kind| kind.as_str()).map(str::to_string)).unwrap_or_default()
}

fn section_id(section: BrushSettingsSection) -> String {
    serde_json::to_value(section).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default()
}

fn reset_on_double_click(label: &gtk::Widget, workspace: Weak<Workspace>, action: UiAction) {
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_PRIMARY);
    click.connect_pressed(move |gesture, count, _, _| {
        if count == 2 {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            send(&workspace, action.clone());
        }
    });
    label.add_controller(click);
}

fn install_row_menu(w: &Rc<Workspace>, line: &gtk::Box, id: &'static str) {
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_SECONDARY);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(glib::clone!(#[weak] w, move |gesture, _, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let Some(widget) = gesture.widget() { w.brush_settings.show_row_menu(&w, &widget, id, x, y); }
    }));
    line.add_controller(click);
    let hold = gtk::GestureLongPress::new();
    hold.set_touch_only(false);
    hold.set_propagation_phase(gtk::PropagationPhase::Capture);
    hold.connect_pressed(glib::clone!(#[weak] w, move |gesture, x, y| {
        if !crate::input::touch_or_pen(gesture) { return; }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let Some(widget) = gesture.widget() { w.brush_settings.show_row_menu(&w, &widget, id, x, y); }
    }));
    line.add_controller(hold);
}
