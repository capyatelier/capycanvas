use crate::number_control::NumberControl;
use crate::workspace::{PanelColumns, Workspace};
use adw::prelude::*;
use gtk::glib;
use layer_ui::{
    Bounds, BrushRowMenuItem, BrushSettingsAction, BrushSettingsSection, BrushSettingsView,
    ContactPhase, MessageId, UiAction,
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

const EYE_WIDTH: i32 = 28;
const EYE_GAP: i32 = 8;
const ROW_GAP: i32 = 12;
const HEADING_GAP: i32 = 24;
const HEADING_SPACE: i32 = 4;
const RAIL_WIDTH: i32 = layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH as i32;
const STRIP_HEIGHT: i32 = layer_ui::BRUSH_SETTINGS_STRIP_HEIGHT as i32;
const PEN_CURVE_WIDTH: i32 = 280;
const TITLE_WIDTH: i32 = 156;
const KIND_WIDTH: i32 = 112;
const KIND_SLOT_WIDTH: i32 = 176;
const ITEM_GAP: i32 = 4;
const GROUP_GAP: i32 = 8;
const MORE_PADDING: i32 = 6;
const DRAG_THRESHOLD: f64 = 4.0;

struct Row {
    id: &'static str,
    pen: PenButton,
    control: NumberControl,
    dot: gtk::Button,
    eye: gtk::ToggleButton,
}

type TipEntry = (std::sync::Arc<str>, bool, Option<usize>);
type TextureEntry = (std::sync::Arc<str>, bool);

pub(crate) struct PenButton {
    pub(crate) button: gtk::MenuButton,
    glyphs: gtk::Box,
    shown: Option<Vec<layer_ui::PenInput>>,
    room: usize,
    amounts: Vec<(&'static str, NumberControl)>,
}

impl PenButton {
    pub(crate) fn new(
        setting: &layer_ui::ToolSetting,
        room: usize,
        localization: std::sync::Arc<layer_ui::Localizer>,
        send: Rc<dyn Fn(UiAction)>,
    ) -> Self {
        let glyphs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        glyphs.add_css_class("dim-label");
        glyphs.set_valign(gtk::Align::Center);
        let button = gtk::MenuButton::new();
        button.add_css_class("flat");
        button.add_css_class("brush-setting-pen");
        button.set_valign(gtk::Align::Center);
        button.set_child(Some(&glyphs));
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
        let subtitle = gtk::Label::new(Some(&setting.label));
        subtitle.add_css_class("dim-label");
        subtitle.add_css_class("caption");
        subtitle.set_xalign(0.);
        subtitle.set_margin_bottom(HEADING_SPACE);
        menu.append(&title);
        menu.append(&subtitle);
        let labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let values = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let amounts = setting
            .details
            .dynamics
            .iter()
            .map(|dynamic| {
                let amount = NumberControl::labeled_inline(
                    dynamic.setting.numeric.clone(),
                    &dynamic.setting.label,
                    &dynamic.setting.details.description,
                    &labels,
                    &values,
                    localization.clone(),
                );
                amount.fit_spin_width();
                amount.set_widget_name(&format!("brush-setting-{}", dynamic.setting.id));
                let send = send.clone();
                crate::tool_panels::connect_setting(&amount, dynamic.setting.id, dynamic.setting.preview, move |action| send(action));
                menu.append(&amount);
                (dynamic.setting.id, amount)
            })
            .collect();
        let popover = gtk::Popover::new();
        popover.set_child(Some(&menu));
        button.set_popover(Some(&popover));
        let mut pen = Self { button, glyphs, shown: None, room, amounts };
        pen.refresh(setting);
        pen
    }

    pub(crate) fn refresh(&mut self, setting: &layer_ui::ToolSetting) {
        let details = &setting.details;
        self.button.set_visible(!details.dynamics.is_empty());
        self.button.set_tooltip_text(Some(&details.pen_tooltip));
        if self.shown.as_ref() != Some(&details.inputs) {
            pen_glyphs(&self.glyphs, &details.inputs, self.room);
            if details.inputs.is_empty() {
                let add = crate::icons::image("layer-pen-symbolic");
                add.set_pixel_size(14);
                add.add_css_class("brush-setting-pen-add");
                self.glyphs.append(&add);
            }
            self.shown = Some(details.inputs.clone());
        }
        for (id, amount) in &self.amounts {
            if let Some(dynamic) = details.dynamics.iter().find(|dynamic| dynamic.setting.id == *id) {
                amount.set_value(f64::from(dynamic.setting.value));
            }
        }
    }
}

#[derive(Default, PartialEq)]
struct Schema {
    preset: u32,
    available: bool,
    dark: bool,
    shown: Vec<BrushSettingsSection>,
    rows: Vec<(&'static str, layer_ui::NumericKind)>,
    choices: Vec<&'static str>,
    colors: Vec<&'static str>,
    tip: Option<(layer_ui::BrushTipShape, Vec<TipEntry>, bool)>,
    texture: Option<(Vec<TextureEntry>, bool)>,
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
type MeasuredPanel = ([f32; 2], [f32; 2], bool);

pub struct BrushSettingsPanel {
    pub root: PanelColumns,
    panel_box: gtk::Box,
    header: gtk::Box,
    titles: gtk::Box,
    workspace: RefCell<Weak<Workspace>>,
    bounds: Cell<Option<Bounds>>,
    pending_bounds: Cell<Option<Bounds>>,
    measured: Cell<Option<MeasuredPanel>>,
    available: Cell<bool>,
    phone: Cell<bool>,
    single: Cell<bool>,
    naming: Rc<Cell<bool>>,
    naming_preset: Rc<Cell<Option<u32>>>,
    own: Rc<Cell<bool>>,
    updating: Rc<Cell<bool>>,
    name: gtk::Label,
    name_stack: gtk::Stack,
    name_entry: gtk::Entry,
    name_error: gtk::Label,
    eyebrow: gtk::Label,
    changes: gtk::Label,
    spacer: gtk::Box,
    history: gtk::Box,
    rule: gtk::Separator,
    menu_button: gtk::MenuButton,
    close: gtk::Button,
    body_sep: gtk::Separator,
    main: gtk::Box,
    rail: gtk::Box,
    divider: gtk::Separator,
    list: gtk::ScrolledWindow,
    sections: gtk::ListBox,
    chips_scroller: gtk::ScrolledWindow,
    chips: gtk::Box,
    search: gtk::SearchEntry,
    menu: gtk::PopoverMenu,
    row_menu: gtk::PopoverMenu,
    undo: gtk::Button,
    redo: gtk::Button,
    pad: gtk::DrawingArea,
    pad_image: PadImage,
    pad_request: Cell<Option<u64>>,
    pad_tick: RefCell<Option<gtk::TickCallbackId>>,
    scroller: gtk::ScrolledWindow,
    scroll_body: gtk::Box,
    form: gtk::Box,
    more: gtk::Button,
    more_label: gtk::Label,
    more_icon: gtk::Image,
    pitch: RefCell<gtk::SizeGroup>,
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

impl BrushSettingsPanel {
    pub fn new() -> Self {
        let eyebrow = gtk::Label::new(None);
        eyebrow.add_css_class("brush-settings-eyebrow");
        eyebrow.set_xalign(0.);
        uppercase(&eyebrow);
        let changes = gtk::Label::new(None);
        changes.set_widget_name("brush-settings-changes");
        changes.add_css_class("brush-settings-eyebrow");
        changes.set_xalign(0.);
        changes.set_hexpand(true);
        changes.set_width_chars(1);
        changes.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let eyebrow_line = gtk::Box::new(gtk::Orientation::Horizontal, ITEM_GAP);
        eyebrow_line.append(&eyebrow);
        eyebrow_line.append(&changes);
        let name = gtk::Label::new(None);
        name.set_widget_name("brush-settings-name");
        name.add_css_class("brush-settings-name");
        name.set_xalign(0.);
        name.set_width_chars(1);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let name_entry = gtk::Entry::new();
        name_entry.set_width_chars(1);
        name_entry.set_widget_name("brush-settings-name-entry");
        name_entry.add_css_class("brush-settings-name-entry");
        let name_stack = gtk::Stack::new();
        name_stack.set_vhomogeneous(true);
        name_stack.add_named(&name, Some("label"));
        name_stack.add_named(&name_entry, Some("entry"));
        let name_error = gtk::Label::new(None);
        name_error.set_widget_name("brush-settings-name-error");
        name_error.add_css_class("brush-settings-name-error");
        name_error.set_wrap(true);
        name_error.set_max_width_chars(32);
        name_error.set_xalign(0.);
        name_error.set_halign(gtk::Align::Start);
        name_error.set_valign(gtk::Align::Start);
        name_error.set_can_target(false);
        name_error.set_visible(false);
        let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
        titles.set_widget_name("brush-settings-titles");
        titles.set_valign(gtk::Align::Center);
        titles.set_size_request(TITLE_WIDTH, -1);
        titles.append(&eyebrow_line);
        titles.append(&name_stack);

        let kind_label = gtk::Label::new(None);
        kind_label.add_css_class("dim-label");
        kind_label.add_css_class("brush-settings-type-label");
        let kind = gtk::DropDown::from_strings(&[]);
        kind.set_widget_name("brush-settings-type");
        kind.set_size_request(KIND_WIDTH, -1);
        kind.set_valign(gtk::Align::Center);
        let kind_dot = change_dot();
        let kind_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        kind_line.set_widget_name("brush-settings-type-slot");
        kind_line.set_valign(gtk::Align::Center);
        kind_line.append(&kind_label);
        kind_line.append(&kind);
        kind_line.append(&kind_dot);
        let header_kind = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header_kind.set_valign(gtk::Align::Center);
        header_kind.set_size_request(KIND_SLOT_WIDTH, -1);
        header_kind.append(&kind_line);

        let header_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header_spacer.set_hexpand(true);

        let undo = gtk::Button::from_icon_name("edit-undo-symbolic");
        undo.set_widget_name("brush-settings-undo");
        let redo = gtk::Button::from_icon_name("edit-redo-symbolic");
        redo.set_widget_name("brush-settings-redo");
        let menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        crate::menu_presentation::configure(&menu, layer_ui::MenuTarget::Button, None);
        let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").popover(&menu).build();
        more.set_widget_name("brush-settings-more");
        more.add_css_class("flat");
        more.add_css_class("brush-settings-header-button");
        more.set_valign(gtk::Align::Center);
        let close = crate::icons::button("layer-window-close-symbolic");
        close.set_widget_name("brush-settings-close");
        for button in [&undo, &redo, &close] {
            button.add_css_class("flat");
            button.add_css_class("brush-settings-header-button");
            button.set_valign(gtk::Align::Center);
        }
        let history = gtk::Box::new(gtk::Orientation::Horizontal, ITEM_GAP);
        history.set_valign(gtk::Align::Center);
        history.append(&undo);
        history.append(&redo);
        let rule = gtk::Separator::new(gtk::Orientation::Vertical);
        rule.add_css_class("brush-settings-header-rule");
        rule.set_valign(gtk::Align::Center);
        rule.set_margin_start(GROUP_GAP / 2);
        rule.set_margin_end(GROUP_GAP / 2);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, ITEM_GAP);
        header.set_widget_name("brush-settings-header");
        header.add_css_class("brush-settings-header");
        header.set_cursor_from_name(Some("grab"));
        header.append(&titles);
        header.append(&header_kind);
        header.append(&header_spacer);
        header.append(&history);
        header.append(&rule);
        header.append(&more);
        header.append(&close);

        let pad = gtk::DrawingArea::new();
        pad.set_widget_name("brush-settings-pad");
        pad.add_css_class("brush-settings-pad");
        pad.set_size_request(-1, STRIP_HEIGHT);
        pad.set_hexpand(true);
        pad.set_can_target(false);
        pad.set_overflow(gtk::Overflow::Hidden);
        pad.set_margin_start(12);
        pad.set_margin_end(12);
        pad.set_margin_top(0);
        pad.set_margin_bottom(10);

        let search = gtk::SearchEntry::new();
        search.set_widget_name("brush-settings-search");
        search.set_width_chars(1);
        search.set_max_width_chars(1);
        search.set_hexpand(true);
        let sections = gtk::ListBox::new();
        sections.set_widget_name("brush-settings-sections");
        sections.add_css_class("navigation-sidebar");
        sections.set_selection_mode(gtk::SelectionMode::Single);
        let list = crate::input::pen_scroller(
            gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(false)
                .child(&sections)
                .vexpand(true)
                .build(),
        );
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
        rail.set_widget_name("brush-settings-rail");
        rail.add_css_class("brush-settings-rail");
        rail.set_hexpand(false);
        let rail_kind = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rail.append(&rail_kind);
        rail.append(&search);
        rail.append(&list);

        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chips.set_widget_name("brush-settings-chips");
        let chips_scroller = crate::input::pen_scroller(
            gtk::ScrolledWindow::builder()
                .vscrollbar_policy(gtk::PolicyType::Never)
                .hscrollbar_policy(gtk::PolicyType::External)
                .child(&chips)
                .visible(false)
                .build(),
        );
        chips_scroller.add_css_class("brush-settings-chip-row");

        let form = gtk::Box::new(gtk::Orientation::Vertical, 0);
        form.set_widget_name("brush-settings-form");
        form.set_margin_start(12);
        form.set_margin_end(12);
        form.set_margin_top(8);
        form.set_margin_bottom(16);

        let more_line = gtk::Button::new();
        more_line.set_widget_name("brush-settings-more-settings");
        more_line.add_css_class("flat");
        more_line.add_css_class("brush-settings-more-line");
        more_line.set_halign(gtk::Align::Start);
        more_line.set_margin_start(EYE_WIDTH + EYE_GAP - MORE_PADDING);
        let more_label = gtk::Label::new(None);
        more_label.set_xalign(0.);
        more_label.add_css_class("dim-label");
        let more_icon = gtk::Image::from_icon_name("pan-down-symbolic");
        more_icon.add_css_class("dim-label");
        let pitch = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        pitch.add_widget(&more_line);
        let more_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        more_content.set_valign(gtk::Align::Center);
        more_content.append(&more_label);
        more_content.append(&more_icon);
        more_line.set_child(Some(&more_content));

        let empty = gtk::Label::new(None);
        empty.add_css_class("dim-label");
        empty.set_margin_top(24);
        empty.set_visible(false);

        let scroll_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        scroll_body.set_focusable(true);
        scroll_body.append(&form);
        scroll_body.append(&empty);

        let scroller = crate::input::pen_scroller(
            gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&scroll_body)
                .vexpand(true)
                .hexpand(true)
                .build(),
        );
        scroller.set_widget_name("brush-settings-scroller");

        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.set_widget_name("brush-settings-page");
        page.set_hexpand(true);
        page.append(&chips_scroller);
        page.append(&scroller);

        let divider = gtk::Separator::new(gtk::Orientation::Vertical);
        let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        main.set_vexpand(true);
        main.append(&rail);
        main.append(&divider);
        main.append(&page);

        let body_sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        let panel_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::Dialog)
            .build();
        panel_box.set_widget_name("brush-settings-content");
        panel_box.set_overflow(gtk::Overflow::Hidden);
        panel_box.append(&header);
        panel_box.append(&pad);
        panel_box.append(&body_sep);
        panel_box.append(&main);

        let row_menu = gtk::PopoverMenu::from_model(None::<&gtk::gio::MenuModel>);
        row_menu.set_widget_name("brush-setting-menu");
        row_menu.set_parent(&panel_box);

        let layers = gtk::Overlay::new();
        layers.set_hexpand(true);
        layers.set_vexpand(true);
        layers.set_child(Some(&panel_box));
        layers.add_overlay(&name_error);

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.append(&layers);
        let root = PanelColumns::new(&container);
        root.add_css_class("floating-panel");
        root.add_css_class("utility-panel");
        root.add_css_class("brush-settings-panel");
        root.set_widget_name("brush-settings");
        root.set_visible(false);

        let this = Self {
            root,
            panel_box,
            header,
            titles,
            workspace: RefCell::new(Weak::new()),
            bounds: Cell::new(None),
            pending_bounds: Cell::new(None),
            measured: Cell::new(None),
            available: Cell::new(true),
            phone: Cell::new(false),
            single: Cell::new(false),
            naming: Rc::default(),
            naming_preset: Rc::default(),
            own: Rc::default(),
            updating: Rc::new(Cell::new(false)),
            name,
            name_stack,
            name_entry,
            name_error,
            eyebrow,
            changes,
            spacer: header_spacer,
            history,
            rule,
            menu_button: more,
            close,
            body_sep,
            main,
            rail,
            divider,
            list,
            sections,
            chips_scroller,
            chips,
            search,
            menu,
            row_menu,
            undo,
            redo,
            pad,
            pad_image: Rc::default(),
            pad_request: Cell::new(None),
            pad_tick: RefCell::default(),
            scroller,
            scroll_body,
            form,
            more: more_line,
            more_label,
            more_icon,
            pitch: RefCell::new(pitch),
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
        this.apply_layout_mode(false, false, true);
        this
    }

    pub fn bounds(&self) -> Option<Bounds> {
        self.bounds.get()
    }

    fn apply_layout_mode(&self, single: bool, phone: bool, available: bool) {
        self.single.set(single);
        self.phone.set(phone);
        self.available.set(available);
        if phone {
            self.root.add_css_class("brush-settings-phone");
        } else {
            self.root.remove_css_class("brush-settings-phone");
        }
        self.header.set_cursor_from_name((!phone).then_some("grab"));
        self.pad.set_visible(available);
        self.body_sep.set_visible(available);
        self.main.set_visible(available);
        self.history.set_visible(available);
        self.rule.set_visible(available);
        self.menu_button.set_visible(available);
        if !available {
            self.titles.set_size_request(-1, -1);
            self.titles.set_hexpand(true);
            self.spacer.set_visible(false);
            self.kind_slots[0].set_visible(false);
            self.kind_slots[1].set_visible(false);
            return;
        }
        self.spacer.set_visible(!single);
        self.titles.set_size_request(if single { -1 } else { TITLE_WIDTH }, -1);
        self.titles.set_hexpand(single);
        self.main.set_orientation(if single { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        self.rail.set_size_request(if single { -1 } else { RAIL_WIDTH }, -1);
        if single {
            self.rail.remove_css_class("pane");
        } else {
            self.rail.add_css_class("pane");
        }
        self.list.set_visible(!single);
        self.divider.set_visible(!single);
        self.chips_scroller.set_visible(single);
        let slot = &self.kind_slots[usize::from(single)];
        if self.kind_line.parent().as_ref() != Some(slot.upcast_ref()) {
            if let Some(parent) = self.kind_line.parent().and_downcast::<gtk::Box>() {
                parent.remove(&self.kind_line);
            }
            slot.append(&self.kind_line);
        }
        self.show_kind_slots();
        for label in [&self.eyebrow, &self.changes] {
            label.set_ellipsize(if single { gtk::pango::EllipsizeMode::End } else { gtk::pango::EllipsizeMode::None });
        }
    }

    fn show_kind_slots(&self) {
        if !self.available.get() {
            self.kind_slots[0].set_visible(false);
            self.kind_slots[1].set_visible(false);
            return;
        }
        let single = self.single.get();
        self.kind_slots[0].set_visible(!single);
        self.kind_slots[1].set_visible(single && self.kind_line.is_child_visible());
    }

    pub fn bind(self: &Rc<Self>, w: &Rc<Workspace>) {
        *self.workspace.borrow_mut() = Rc::downgrade(w);
        let this = Rc::downgrade(self);
        w.on_localization(glib::clone!(#[strong] this, move |localization| {
            let Some(this) = this.upgrade() else { return false };
            let title = localization.text(MessageId::BRUSH_SETTINGS_TITLE);
            this.eyebrow.set_text(&title);
            this.panel_box.update_property(&[gtk::accessible::Property::Label(&title)]);
            let search = localization.text(MessageId::BRUSH_SETTINGS_SEARCH);
            this.search.set_placeholder_text(Some(&search));
            this.search.set_tooltip_text(Some(&search));
            for (button, label, tooltip) in [
                (&this.undo, MessageId::COMMAND_UNDO, MessageId::BRUSH_SETTINGS_UNDO),
                (&this.redo, MessageId::COMMAND_REDO, MessageId::BRUSH_SETTINGS_REDO),
            ] {
                button.set_tooltip_text(Some(&localization.text(tooltip)));
                button.update_property(&[gtk::accessible::Property::Label(&localization.text(label))]);
            }
            let more = localization.text(MessageId::COMMON_MORE);
            this.menu_button.set_tooltip_text(Some(&more));
            this.menu_button.update_property(&[gtk::accessible::Property::Label(&more)]);
            let close = localization.text(MessageId::COMMON_CLOSE);
            this.close.set_tooltip_text(Some(&close));
            this.close.update_property(&[gtk::accessible::Property::Label(&close)]);
            this.empty.set_text(&localization.text(MessageId::BRUSH_SETTINGS_NO_MATCH));
            true
        }));

        let focus_click = gtk::GestureClick::new();
        focus_click.set_button(0);
        focus_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        focus_click.connect_pressed(glib::clone!(#[strong] this, move |_, _, _, _| {
            let Some(this) = this.upgrade() else { return };
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } });
        }));
        self.root.add_controller(focus_click);

        let panel_focus = gtk::EventControllerFocus::new();
        panel_focus.connect_enter(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } });
        }));
        panel_focus.connect_leave(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            if this.menu_button.is_active()
                || this.row_menu.is_visible()
                || this.rows.borrow().iter().any(|row| row.pen.button.is_active())
            {
                return;
            }
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: false } });
        }));
        self.root.add_controller(panel_focus);

        let drag = gtk::GestureDrag::new();
        drag.set_button(gtk::gdk::BUTTON_PRIMARY);
        let drag_origin = Rc::new(Cell::new(None::<[f32; 2]>));
        let drag_active = Rc::new(Cell::new(false));
        drag.connect_drag_begin(glib::clone!(#[strong] this, #[strong] drag_origin, #[strong] drag_active, move |gesture, _, _| {
            let Some(this) = this.upgrade() else { return };
            if this.phone.get() || this.naming.get() {
                return;
            }
            if let Some((x, y)) = gesture.current_event().and_then(|event| event.position()) {
                drag_origin.set(Some([x as f32, y as f32]));
                drag_active.set(false);
            }
        }));
        drag.connect_drag_update(glib::clone!(#[strong] this, #[weak] w, #[strong] drag_origin, #[strong] drag_active, move |gesture, dx, dy| {
            let Some(this) = this.upgrade() else { return };
            if this.phone.get() {
                return;
            }
            let Some(origin) = drag_origin.get() else { return };
            let viewport = [w.surface.width() as f32, w.surface.height() as f32];
            if !drag_active.get() {
                if dx.hypot(dy) < DRAG_THRESHOLD {
                    return;
                }
                drag_active.set(true);
                gesture.set_state(gtk::EventSequenceState::Claimed);
                w.dispatch(UiAction::BrushSettings {
                    action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: origin, viewport },
                });
            }
            let position = gesture.current_event().and_then(|event| event.position());
            let (phase, position) = match position {
                Some((x, y)) => (ContactPhase::Move, [x as f32, y as f32]),
                None => (ContactPhase::Cancel, [0.; 2]),
            };
            w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase, position, viewport } });
        }));
        drag.connect_drag_end(glib::clone!(#[strong] this, #[weak] w, #[strong] drag_origin, #[strong] drag_active, move |gesture, _, _| {
            drag_origin.set(None);
            if !drag_active.replace(false) {
                return;
            }
            let Some(_) = this.upgrade() else { return };
            let viewport = [w.surface.width() as f32, w.surface.height() as f32];
            let position = gesture.current_event().and_then(|event| event.position());
            let (phase, position) = match position {
                Some((x, y)) => (ContactPhase::Up, [x as f32, y as f32]),
                None => (ContactPhase::Cancel, [0.; 2]),
            };
            w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase, position, viewport } });
            w.brush_settings.present_motion(&w);
        }));
        drag.connect_cancel(glib::clone!(#[weak] w, #[strong] drag_origin, #[strong] drag_active, move |_, _| {
            drag_origin.set(None);
            if drag_active.replace(false) {
                w.dispatch(UiAction::BrushSettings {
                    action: BrushSettingsAction::Drag {
                        phase: ContactPhase::Cancel,
                        position: [0.; 2],
                        viewport: [w.surface.width() as f32, w.surface.height() as f32],
                    },
                });
                w.brush_settings.present_motion(&w);
            }
        }));
        self.header.add_controller(drag);

        let rename = gtk::GestureClick::new();
        rename.set_button(gtk::gdk::BUTTON_PRIMARY);
        rename.connect_released(glib::clone!(#[strong] this, move |gesture, _, _, _| {
            let Some(this) = this.upgrade() else { return };
            if this.available.get() && this.own.get() && !this.naming.get() {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::BeginRename });
            }
        }));
        self.name.add_controller(rename);
        self.name_entry.connect_changed(glib::clone!(#[strong] this, #[weak] w, move |entry| {
            let Some(this) = this.upgrade() else { return };
            let Some(id) = this.naming_preset.get().filter(|_| this.naming.get()) else { return };
            let check = w.gpu.borrow().as_ref().map_or(Ok(()), |gpu| gpu.session.check_brush_name(id, &entry.text()));
            this.show_name_error(check.err());
        }));
        self.name_entry.connect_activate(glib::clone!(#[strong] this, #[weak] w, move |entry| {
            let Some(this) = this.upgrade() else { return };
            let Some(id) = this.naming_preset.get() else { return };
            let check = w.gpu.borrow().as_ref().map_or(Ok(()), |gpu| gpu.session.check_brush_name(id, &entry.text()));
            match check {
                Ok(()) => this.finish_naming(true),
                Err(reason) => this.show_name_error(Some(reason)),
            }
        }));
        let escape = gtk::EventControllerKey::new();
        escape.connect_key_pressed(glib::clone!(#[strong] this, move |_, key, _, _| {
            let Some(this) = this.upgrade() else { return glib::Propagation::Proceed };
            if key != gtk::gdk::Key::Escape || !this.naming.get() { return glib::Propagation::Proceed; }
            this.finish_naming(false);
            glib::Propagation::Stop
        }));
        self.name_entry.add_controller(escape);
        let away = gtk::EventControllerFocus::new();
        away.connect_leave(glib::clone!(#[strong] this, #[weak] w, move |_| {
            let Some(this) = this.upgrade() else { return };
            let valid = this.naming_preset.get().is_some_and(|id| {
                w.gpu.borrow().as_ref().is_none_or(|gpu| gpu.session.check_brush_name(id, &this.name_entry.text()).is_ok())
            });
            this.finish_naming(valid);
        }));
        self.name_entry.add_controller(away);

        self.close.connect_clicked(glib::clone!(#[strong] this, move |_| {
            let Some(this) = this.upgrade() else { return };
            send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Close });
        }));
        self.sections.connect_row_activated(glib::clone!(#[strong] this, move |_, row| {
            let Some(this) = this.upgrade() else { return };
            let section = this.section_rows.borrow().iter().find(|shown| shown.row == *row).map(|shown| shown.section);
            if let Some(section) = section {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: BrushSettingsAction::Section { section } });
            }
        }));
        self.more.connect_clicked(glib::clone!(#[strong] this, #[weak] w, move |_| {
            let Some(this) = this.upgrade() else { return };
            let action = w.gpu.borrow().as_ref().and_then(|gpu| {
                gpu.session.state().brush_settings.as_ref().and_then(|view| view.more.as_ref().map(|more| more.action.clone()))
            });
            if let Some(action) = action {
                send(&this.workspace.borrow(), UiAction::BrushSettings { action });
            }
        }));
        self.kind.connect_selected_notify(glib::clone!(#[strong] this, move |kind| {
            let Some(this) = this.upgrade() else { return };
            if this.updating.get() { return; }
            let action = this.kind_actions.borrow().get(kind.selected() as usize).cloned();
            if let Some(action) = action {
                send(&this.workspace.borrow(), action);
            }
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
        let find_key = gtk::EventControllerKey::new();
        find_key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let search = self.search.clone();
        find_key.connect_key_pressed(move |_, key, _, modifiers| {
            if key.to_lower() == gtk::gdk::Key::f && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                search.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.root.add_controller(find_key);
        for (button, action) in [(&self.undo, BrushSettingsAction::Undo), (&self.redo, BrushSettingsAction::Redo)] {
            button.connect_clicked(glib::clone!(#[strong] this, move |_| {
                let Some(this) = this.upgrade() else { return };
                send(&this.workspace.borrow(), UiAction::BrushSettings { action: action.clone() });
            }));
        }
        self.menu.connect_show(glib::clone!(#[weak] w, move |menu| {
            let model = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.state().brush_settings.as_ref().map(|view| view.menu.clone()));
            if let Some(model) = model {
                w.populate_workspace_menu(menu, model);
            }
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
            if let Some(this) = this.upgrade() {
                report_pad(pad, this.workspace.borrow().clone());
            }
        }));
        self.pad.connect_scale_factor_notify(glib::clone!(#[strong] this, move |pad| {
            if let Some(this) = this.upgrade() {
                report_pad(pad, this.workspace.borrow().clone());
            }
        }));
    }

    pub fn refresh(&self, w: &Rc<Workspace>, state: &layer_ui::UiState) {
        let Some(view) = &state.brush_settings else {
            self.shown_page.replace(None);
            self.bounds.set(None);
            self.pending_bounds.set(None);
            self.measured.set(None);
            self.close_name_field();
            self.naming.set(false);
            if let Some(tick) = self.pad_tick.take() {
                tick.remove();
            }
            self.root.set_visible(false);
            return;
        };
        let was_visible = self.root.is_visible();
        let moved = self.bounds.replace(Some(view.bounds)) != Some(view.bounds);
        if moved {
            self.pending_bounds.set(Some(view.bounds));
            w.queue_workspace_frame();
            w.surface.queue_draw();
        }
        self.updating.set(true);
        self.apply_layout_mode(view.narrow || view.phone, view.phone, view.available);
        self.close.set_tooltip_text(Some(&view.close_tooltip));
        self.close.update_property(&[gtk::accessible::Property::Label(&view.close_tooltip)]);
        self.panel_box.update_property(&[gtk::accessible::Property::Modal(view.dialog.modal)]);
        if !view.available {
            self.name.set_text(&view.empty_message);
            self.name.add_css_class("dim-label");
            self.name.set_tooltip_text(None);
            self.name.set_cursor_from_name(None);
            self.changes.set_text("");
            self.own.set(false);
            self.close_name_field();
            self.naming.set(false);
            self.updating.set(false);
            self.root.set_visible(true);
            w.surface.queue_allocate();
            return;
        }
        self.name.remove_css_class("dim-label");
        self.name.set_text(&view.title);
        self.name.set_tooltip_text(Some(&view.name_tooltip));
        self.name.set_cursor_from_name(view.own.then_some("text"));
        self.own.set(view.own);
        let changes_label = if view.changes_text.is_empty() {
            String::new()
        } else {
            format!("· {}", view.changes_text)
        };
        self.changes.set_text(&changes_label);
        self.undo.set_sensitive(view.can_undo);
        self.redo.set_sensitive(view.can_redo);
        if self.refresh_pad(w, view.pad_color) && self.pad_tick.borrow().is_none() {
            let tick = self.pad.add_tick_callback(glib::clone!(#[weak] w, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                let color = w.gpu.borrow().as_ref().and_then(|gpu| {
                    gpu.session.state().brush_settings.as_ref().filter(|view| view.available).map(|view| view.pad_color)
                });
                if color.is_some_and(|color| w.brush_settings.refresh_pad(&w, color)) {
                    return glib::ControlFlow::Continue;
                }
                w.brush_settings.pad_tick.take();
                glib::ControlFlow::Break
            }));
            self.pad_tick.replace(Some(tick));
        }
        self.refresh_type(view);
        self.refresh_sections(view);
        if self.search.text().as_str() != view.query {
            self.search.set_text(&view.query);
        }
        self.refresh_form(w, state, view);
        self.updating.set(false);
        self.root.set_visible(true);
        if !was_visible {
            self.scroll_body.grab_focus();
            w.surface.queue_allocate();
        }
        if view.naming && (!self.naming.replace(true) || self.naming_preset.get() != Some(view.preset)) {
            self.naming_preset.set(Some(view.preset));
            self.name_entry.set_text(&view.title);
            self.name_stack.set_visible_child_name("entry");
            let entry = self.name_entry.clone();
            glib::idle_add_local_once(move || {
                entry.grab_focus();
                entry.select_region(0, -1);
            });
        } else if !view.naming && self.naming.replace(false) {
            self.naming_preset.set(None);
            self.close_name_field();
        }
    }

    pub(super) fn measure(&self, w: &Rc<Workspace>) {
        if !self.root.is_visible() || self.bounds.get().is_none() {
            return;
        }
        let viewport = [w.surface.width() as f32, w.surface.height() as f32];
        if viewport[0] <= 0. || viewport[1] <= 0. {
            return;
        }
        let available = self.available.get();
        let extent = if available {
            [layer_ui::BRUSH_SETTINGS_WIDTH, layer_ui::BRUSH_SETTINGS_HEIGHT]
        } else {
            let width = self.bounds.get().map_or(layer_ui::BRUSH_SETTINGS_WIDTH, |b| b.width).max(200.) as i32;
            let height = self.header.measure(gtk::Orientation::Vertical, width).1 as f32;
            [width as f32, height.max(48.)]
        };
        let key = (extent, viewport, available);
        if self.measured.replace(Some(key)) != Some(key) {
            w.measure(UiAction::BrushSettings {
                action: BrushSettingsAction::Measure { extent, viewport },
            });
            let measured = w.gpu.borrow().as_ref().and_then(|gpu| {
                gpu.session.state().brush_settings.as_ref().map(|v| (v.bounds, v.narrow || v.phone, v.phone, v.available))
            });
            if let Some((bounds, single, phone, available)) = measured {
                self.bounds.set(Some(bounds));
                self.pending_bounds.set(None);
                if self.single.get() != single || self.phone.get() != phone || self.available.get() != available {
                    self.apply_layout_mode(single, phone, available);
                }
            }
        }
    }

    pub(super) fn present_motion(&self, w: &Workspace) {
        if let Some(bounds) = self.pending_bounds.take() {
            crate::workspace::allocate_at(self.root.upcast_ref(), bounds);
            w.surface.queue_draw();
        }
    }

    fn show_name_error(&self, reason: Option<String>) {
        match reason {
            Some(reason) => {
                if let Some(field) = self.name_error.parent().and_then(|layers| self.name_entry.compute_bounds(&layers)) {
                    self.name_error.set_margin_start(field.x() as i32);
                    self.name_error.set_margin_top((field.y() + field.height()) as i32 + HEADING_SPACE);
                }
                self.name_error.set_text(&reason);
                self.name_entry.add_css_class("error");
                self.name_error.set_visible(true);
            }
            None => {
                self.name_entry.remove_css_class("error");
                self.name_error.set_visible(false);
            }
        }
    }

    fn close_name_field(&self) {
        self.show_name_error(None);
        self.name_stack.set_visible_child_name("label");
    }

    fn finish_naming(&self, save: bool) {
        if !self.naming.replace(false) { return; }
        let id = self.naming_preset.take();
        let name = self.name_entry.text().to_string();
        self.close_name_field();
        send(
            &self.workspace.borrow(),
            UiAction::BrushSettings {
                action: match id {
                    Some(id) if save => BrushSettingsAction::Rename { id, name },
                    _ => BrushSettingsAction::CancelRename,
                },
            },
        );
    }

    fn refresh_type(&self, view: &BrushSettingsView) {
        self.kind_line.set_child_visible(view.brush_type.is_some());
        self.kind_line.set_sensitive(view.brush_type.is_some());
        self.show_kind_slots();
        let Some(kind) = &view.brush_type else { return };
        let actions = kind.options.iter().map(|option| option.action.clone()).collect::<Vec<_>>();
        if *self.kind_actions.borrow() != actions {
            let labels = kind.options.iter().map(|option| option.label.to_string()).collect::<Vec<_>>();
            self.kind.set_model(Some(&gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>())));
            self.kind_actions.replace(actions);
        }
        if let Some(index) = kind.options.iter().position(|option| option.selected) {
            self.kind.set_selected(index as u32);
        }
        self.kind_label.set_text(&kind.label);
        self.kind.set_tooltip_text(Some(&kind.description));
        self.kind_label.set_tooltip_text(Some(&kind.description));
        self.kind.update_property(&[
            gtk::accessible::Property::Label(&kind.label),
            gtk::accessible::Property::Description(&kind.description),
        ]);
        set_dot(&self.kind_dot, kind.changed, &kind.default_tooltip);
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
        ink.map(|[left, top, right, bottom]| [
            left as f32 / width as f32,
            top as f32 / height as f32,
            (right + 1) as f32 / width as f32,
            (bottom + 1) as f32 / height as f32,
        ])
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

    fn refresh_sections(&self, view: &BrushSettingsView) {
        let mut rows = self.section_rows.borrow_mut();
        let same = rows.len() == view.sections.len()
            && rows.iter().zip(&view.sections).all(|(shown, group)| shown.section == group.section);
        if !same {
            while let Some(child) = self.sections.first_child() {
                self.sections.remove(&child);
            }
            while let Some(child) = self.chips.first_child() {
                self.chips.remove(&child);
            }
            rows.clear();
            for group in &view.sections {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let label = gtk::Label::new(None);
                label.set_xalign(0.);
                label.set_hexpand(true);
                label.set_wrap(true);
                label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                label.set_width_chars(1);
                label.set_max_width_chars(1);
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
            shown.row.set_tooltip_text(Some(&group.description));
            shown.chip.set_tooltip_text(Some(&group.description));
            if let Some(label) = shown.chip.child().and_then(|line| line.first_child()).and_downcast::<gtk::Label>() {
                label.set_text(&group.label);
            }
            shown.dot.set_visible(group.changed);
            shown.chip_dot.set_visible(group.changed);
            if current == Some(group.section) {
                shown.chip.add_css_class("selected");
            } else {
                shown.chip.remove_css_class("selected");
            }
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
            available: view.available,
            dark: state.theme == layer_ui::Theme::Dark,
            shown: view.shown.iter().map(|group| group.section).collect(),
            rows: view.shown.iter().flat_map(|group| group.rows.iter().map(|row| (row.setting.id, row.setting.numeric.kind))).collect(),
            choices: view.shown.iter().flat_map(|group| group.choices.iter().filter_map(layer_ui::BrushSettingsChoice::id)).collect(),
            colors: view.shown.iter().flat_map(|group| group.colors.iter().map(|color| color.id)).collect(),
            tip: view.tip_well.as_ref().filter(|_| shows(view, BrushSettingsSection::Tip)).map(|tip| (
                tip.shape,
                tip.tiles.iter().map(|tile| (tile.id.clone(), tile.selected, tile.order_index)).collect(),
                tip.order.is_some(),
            )),
            texture: view.texture_well.as_ref().filter(|_| shows(view, BrushSettingsSection::Texture)).map(|texture| (
                texture.tiles.iter().map(|tile| (tile.preview_key.clone(), tile.selected)).collect(),
                texture.changed,
            )),
            pen: if shows(view, BrushSettingsSection::Pen) {
                view.pen.active.iter().map(|input| (
                    input.input,
                    input.bindings.iter().map(|binding| binding.dynamic_id).collect(),
                    input.addable.iter().map(|add| add.setting_id).collect(),
                )).collect()
            } else {
                Vec::new()
            },
            unused: if shows(view, BrushSettingsSection::Pen) {
                view.pen.unused.iter().map(|unused| unused.input).collect()
            } else {
                Vec::new()
            },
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
        if let Some(more) = &view.more {
            self.more_label.set_text(&more.label);
            self.more_icon.set_icon_name(Some(if more.open { "pan-up-symbolic" } else { "pan-down-symbolic" }));
            self.more.set_tooltip_text(Some(&more.tooltip));
            self.more.update_property(&[
                gtk::accessible::Property::Label(&more.label),
                gtk::accessible::Property::Description(&more.tooltip),
            ]);
        }
        self.more.set_visible(view.more.is_some());
        let mut rows = self.rows.borrow_mut();
        for setting in view.shown.iter().flat_map(|group| &group.rows) {
            let Some(row) = rows.iter_mut().find(|row| row.id == setting.setting.id) else { continue };
            row.control.set_spec(setting.setting.numeric.clone());
            row.control.set_value(f64::from(setting.setting.value));
            set_dot(&row.dot, setting.changed, &setting.default_tooltip);
            if let Some(shown) = setting.in_tool_panel {
                row.eye.set_active(shown);
            }
            row.eye.set_tooltip_text(Some(&setting.panel_tooltip));
            row.eye.update_property(&[gtk::accessible::Property::Label(&setting.panel_tooltip)]);
            row.control.set_band(setting.setting.details.pen_range.map(|range| range.map(f64::from)));
            row.pen.refresh(&setting.setting);
        }
        for input in &view.pen.active {
            if let Some((_, editor)) = self.curves.borrow().iter().find(|(shown, _)| *shown == input.input) {
                editor.update(&input.curve, &w.localization());
            }
            for binding in &input.bindings {
                if let Some((_, amount)) = self.amounts.borrow().iter().find(|(id, _)| *id == binding.dynamic_id) {
                    amount.set_value(f64::from(binding.amount.value));
                }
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
        if let Some(parent) = self.more.parent().and_downcast::<gtk::Box>() {
            parent.remove(&self.more);
        }
        while let Some(child) = self.form.first_child() {
            self.form.remove(&child);
        }
        self.rows.borrow_mut().clear();
        self.choices.borrow_mut().clear();
        self.curves.borrow_mut().clear();
        self.amounts.borrow_mut().clear();
        self.colors.borrow_mut().clear();
        let context = state.toolbar_context();
        let labels = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        self.pitch.borrow().remove_widget(&self.more);
        self.pitch.replace(gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical));
        self.pitch.borrow().add_widget(&self.more);
        let mut last = None;
        for (index, group) in view.shown.iter().enumerate() {
            let heading = gtk::Label::new(Some(&group.label));
            heading.add_css_class("heading");
            heading.set_xalign(0.);
            heading.set_margin_start(EYE_WIDTH + EYE_GAP);
            heading.set_margin_top(if index == 0 { HEADING_SPACE } else { HEADING_GAP });
            heading.set_margin_bottom(HEADING_SPACE);
            heading.set_tooltip_text(Some(&group.description));
            heading.set_widget_name(&format!("brush-settings-heading-{}", section_id(group.section)));
            self.form.append(&heading);
            let section = gtk::Box::new(gtk::Orientation::Vertical, ROW_GAP);
            self.form.append(&section);
            let (head_rows, tail_rows) = group.rows.split_at((group.leading_rows as usize).min(group.rows.len()));
            for setting in head_rows {
                self.build_row(w, &section, setting);
            }
            if let Some(tip) = view.tip_well.as_ref().filter(|_| group.section == BrushSettingsSection::Tip && view.query.is_empty()) {
                self.build_tip(w, &section, tip, context, &labels);
            }
            if let Some(texture) = view.texture_well.as_ref().filter(|_| group.section == BrushSettingsSection::Texture && view.query.is_empty()) {
                self.build_texture(w, &section, texture);
            }
            for color in &group.colors {
                self.build_color(w, &section, color, &labels);
            }
            let (toggles, choices): (Vec<_>, Vec<_>) = group.choices.iter().partition(|choice| matches!(choice.option, layer_ui::ToolOption::Checklist { .. }));
            for choice in choices {
                self.build_choice(w, &section, choice, context, Some(&labels));
            }
            for setting in tail_rows {
                self.build_row(w, &section, setting);
            }
            for choice in toggles {
                self.build_choice(w, &section, choice, context, None);
            }
            if group.section == BrushSettingsSection::Pen && view.query.is_empty() {
                self.build_pen(w, &section, &view.pen);
            }
            last = Some(section);
        }
        last.as_ref().unwrap_or(&self.form).append(&self.more);
    }

    fn build_tip(&self, w: &Rc<Workspace>, section: &gtk::Box, tip: &layer_ui::BrushTipWellView, context: layer_ui::ToolbarContext, labels: &gtk::SizeGroup) {
        let weak = Rc::downgrade(w);
        let shapes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shapes.add_css_class("linked");
        shapes.set_halign(gtk::Align::Start);
        let mut first: Option<gtk::ToggleButton> = None;
        for option in &tip.shape_options {
            let button = gtk::ToggleButton::with_label(&option.label);
            button.set_tooltip_text(Some(&option.tooltip));
            button.set_widget_name(&format!(
                "brush-tip-shape-{}",
                serde_json::to_value(option.shape).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default()
            ));
            button.set_active(option.selected);
            if let Some(first) = &first {
                button.set_group(Some(first));
            } else {
                first = Some(button.clone());
            }
            let (action, weak, updating) = (option.action.clone(), weak.clone(), self.updating.clone());
            button.connect_toggled(move |button| {
                if button.is_active() && !updating.get() {
                    send(&weak, action.clone());
                }
            });
            shapes.append(&button);
        }
        let dot = change_dot();
        set_dot(&dot, tip.shape_changed, &tip.shape_default_tooltip);
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "tip".into() } });
        }));
        caption_line(section, "tip_shape", &tip.shape_label, &tip.shape_description, shapes.upcast_ref(), &dot);
        if tip.shape != layer_ui::BrushTipShape::Round {
            let ink = if w.gpu.borrow().as_ref().is_some_and(|gpu| gpu.session.state().theme == layer_ui::Theme::Dark) {
                gtk::gdk::RGBA::new(0.965, 0.961, 0.957, 1.)
            } else {
                gtk::gdk::RGBA::new(0.141, 0.122, 0.192, 1.)
            };
            let tiles = tip.tiles.iter().map(|tile| {
                let pixels = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.tip_preview(&tile.id))
                    .filter(|pixels| pixels.len() == (tip.preview_size * tip.preview_size) as usize);
                WellTile {
                    label: &tile.label,
                    selected: tile.selected,
                    order: tile.order_index,
                    action: &tile.action,
                    paintable: pixels.map(|pixels| crate::previews::mask_swatch(tip.preview_size, tip.preview_size, pixels.to_vec(), ink)),
                }
            }).collect();
            let well = image_well("brush-tip", tiles, tip.import.as_ref().map(|import| (&*import.label, &import.action)), &weak);
            caption_line(section, "tip_images", &tip.images_label, &tip.images_description, well.upcast_ref(), &change_dot());
        }
        if let Some(order) = &tip.order {
            self.build_choice(w, section, order, context, Some(labels));
        }
    }

    fn build_texture(&self, w: &Rc<Workspace>, section: &gtk::Box, texture: &layer_ui::BrushTextureWellView) {
        let weak = Rc::downgrade(w);
        let tiles = texture.tiles.iter().map(|tile| {
            let pixels = w.gpu.borrow().as_ref().and_then(|gpu| gpu.session.texture_preview(&tile.preview_key))
                .filter(|pixels| pixels.len() == (texture.preview_size * texture.preview_size) as usize);
            WellTile {
                label: &tile.label,
                selected: tile.selected,
                order: None,
                action: &tile.action,
                paintable: pixels.map(|pixels| {
                    gtk::gdk::MemoryTexture::new(
                        texture.preview_size as i32,
                        texture.preview_size as i32,
                        gtk::gdk::MemoryFormat::G8,
                        &glib::Bytes::from(&*pixels),
                        texture.preview_size as usize,
                    ).upcast()
                }),
            }
        }).collect();
        let well = image_well("brush-texture", tiles, texture.import.as_ref().map(|import| (&*import.label, &import.action)), &weak);
        let dot = change_dot();
        set_dot(&dot, texture.changed, &texture.default_tooltip);
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "texture".into() } });
        }));
        caption_line(section, "texture_image", &texture.label, &texture.description, well.upcast_ref(), &dot);
    }

    fn build_color(&self, w: &Rc<Workspace>, section: &gtk::Box, color: &layer_ui::BrushSettingsColor, labels: &gtk::SizeGroup) {
        let (id, weak) = (color.id, Rc::downgrade(w));
        let button = crate::color_editor::ColorButton::new();
        button.widget.set_widget_name(&format!("brush-setting-color-{id}"));
        button.widget.set_halign(gtk::Align::Start);
        button.bind(w, move |w, color| w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: id.into(), color } }));
        let dot = change_dot();
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            send(&weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
        }));
        let label = gtk::Label::new(Some(&color.label));
        label.set_xalign(0.);
        reset_on_double_click(label.upcast_ref(), weak, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
        button.widget.set_valign(gtk::Align::Center);
        button.widget.set_tooltip_text(Some(&color.description));
        let line = labeled_line(id, &label, &dot, button.widget.upcast_ref(), labels);
        line.set_tooltip_text(Some(&color.description));
        self.pitch.borrow().add_widget(&line);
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
            heading.set_margin_top(HEADING_GAP - ROW_GAP);
            heading.set_tooltip_text(Some(&input.description));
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
                amount.set_hint(&binding.amount.details.description);
                crate::tool_panels::connect_setting(&amount, binding.dynamic_id, binding.amount.preview, glib::clone!(#[strong] weak, move |action| send(&weak, action)));
                let remove = gtk::Button::from_icon_name("window-close-symbolic");
                remove.add_css_class("flat");
                remove.add_css_class("brush-pen-remove");
                remove.set_valign(gtk::Align::Center);
                remove.set_margin_start(6);
                remove.set_tooltip_text(Some(&binding.remove_tooltip));
                remove.update_property(&[gtk::accessible::Property::Label(&binding.remove_tooltip)]);
                remove.set_widget_name(&format!("brush-pen-remove-{}", binding.dynamic_id));
                let (action, weak) = (binding.remove.clone(), weak.clone());
                remove.connect_clicked(move |_| send(&weak, action.clone()));
                amount.track_suffix(&remove);
                let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
                line.set_widget_name(&format!("brush-pen-row-{}", binding.dynamic_id));
                line.append(&spacer());
                line.append(&amount);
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
                add.set_tooltip_text(Some(&input.add_tooltip));
                add.insert_action_group("pen", Some(&actions));
                add.set_widget_name(&format!("brush-pen-add-{key}"));
                add.set_halign(gtk::Align::Start);
                indent(add.upcast_ref());
                section.append(&add);
            }
        }
        if !pen.unused.is_empty() {
            let line = adw::WrapBox::builder().child_spacing(6).line_spacing(0).build();
            line.set_widget_name("brush-pen-more-inputs");
            line.set_margin_top(HEADING_GAP - ROW_GAP);
            indent(line.upcast_ref());
            let title = gtk::Label::new(Some(&pen.more_inputs_label));
            title.add_css_class("dim-label");
            title.set_valign(gtk::Align::Center);
            title.set_margin_end(6);
            line.append(&title);
            for unused in &pen.unused {
                let button = gtk::Button::with_label(&unused.label);
                button.add_css_class("flat");
                button.add_css_class("brush-settings-more-line");
                button.set_tooltip_text(Some(&unused.description));
                let (action, weak) = (unused.action.clone(), weak.clone());
                button.connect_clicked(move |_| send(&weak, action.clone()));
                line.append(&button);
            }
            section.append(&line);
        }
    }

    fn build_choice(&self, w: &Rc<Workspace>, section: &gtk::Box, choice: &layer_ui::BrushSettingsChoice, context: layer_ui::ToolbarContext, labels: Option<&gtk::SizeGroup>) {
        let Some(id) = choice.id() else { return };
        let field = crate::tool_extra::ExtraField::new(w, &choice.option, Some(context));
        let dot = change_dot();
        let weak = Rc::downgrade(w);
        dot.connect_clicked(glib::clone!(#[strong] weak, move |_| send(&weak, UiAction::ResetToolSetting { id: id.into() })));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, EYE_GAP);
        line.set_widget_name(&format!("brush-setting-row-{id}"));
        line.set_tooltip_text(Some(&choice.description));
        line.append(&spacer());
        field.root.set_valign(gtk::Align::Center);
        if let Some(labels) = labels {
            if let Some(caption) = field.root.first_child() {
                labels.add_widget(&caption);
                caption.set_tooltip_text(Some(&choice.description));
                field.root.insert_child_after(&dot, Some(&caption));
                reset_on_double_click(&caption, weak, UiAction::ResetToolSetting { id: id.into() });
            }
            if let Some(bar) = field.root.last_child().filter(|bar| bar.has_css_class("selection-modes")) {
                bar.set_halign(gtk::Align::Start);
            }
            field.root.set_hexpand(true);
            line.append(&field.root);
        } else {
            let check = gtk::Box::new(gtk::Orientation::Horizontal, crate::panel_controls::COMPOUND_SPACING);
            check.set_valign(gtk::Align::Center);
            check.append(&field.root);
            check.append(&dot);
            line.append(&check);
        }
        self.pitch.borrow().add_widget(&line);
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
        let pen = PenButton::new(&setting.setting, 3, localization.clone(), Rc::new(glib::clone!(#[strong] weak, move |action| send(&weak, action))));
        pen.button.set_widget_name(&format!("brush-setting-pen-{id}"));
        control.set_hint(&setting.setting.details.description);
        suffix.append(&pen.button);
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
        line.set_tooltip_text(Some(&setting.setting.details.description));
        line.append(&eye);
        line.append(&control);
        self.pitch.borrow().add_widget(&line);
        install_row_menu(w, &line, id);
        section.append(&line);
        self.rows.borrow_mut().push(Row { id, pen, control, dot, eye });
    }

    fn show_row_menu(&self, w: &Rc<Workspace>, widget: &gtk::Widget, id: &str, x: f64, y: f64) {
        let items = w.gpu.borrow().as_ref().and_then(|gpu| {
            gpu.session.state().brush_settings.as_ref().and_then(|view| {
                view.row(id).map(|row| row.menu.clone()).or_else(|| view.choice(id).map(|choice| choice.menu.clone()))
            })
        }).unwrap_or_default();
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
                        let pen = w.brush_settings.rows.borrow().iter().find(|row| row.id == id).map(|row| row.pen.button.clone());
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
        crate::menu_presentation::configure(
            &self.row_menu,
            layer_ui::MenuTarget::PreferenceReset,
            Some(gtk::gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)),
        );
        self.row_menu.popup();
    }
}

pub(crate) fn pen_glyphs(glyphs: &gtk::Box, inputs: &[layer_ui::PenInput], room: usize) {
    while let Some(child) = glyphs.first_child() {
        glyphs.remove(&child);
    }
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

fn caption_line(section: &gtk::Box, id: &str, caption: &str, description: &str, control: &gtk::Widget, dot: &gtk::Button) {
    let label = gtk::Label::new(Some(caption));
    label.set_xalign(0.);
    label.set_tooltip_text(Some(description));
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
    row.set_tooltip_text(Some(description));
    row.append(&head);
    row.append(&body);
    section.append(&row);
}

struct WellTile<'a> {
    label: &'a str,
    selected: bool,
    order: Option<usize>,
    action: &'a UiAction,
    paintable: Option<gtk::gdk::Paintable>,
}

fn image_well(name: &str, tiles: Vec<WellTile<'_>>, import: Option<(&str, &UiAction)>, weak: &Weak<Workspace>) -> gtk::FlowBox {
    let well = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(4)
        .row_spacing(4)
        .max_children_per_line(12)
        .homogeneous(true)
        .build();
    well.set_widget_name(&format!("{name}-well"));
    for (index, tile) in tiles.into_iter().enumerate() {
        let picture = gtk::Image::new();
        picture.set_pixel_size(36);
        picture.set_paintable(tile.paintable.as_ref());
        let content = gtk::Overlay::new();
        content.set_child(Some(&picture));
        if let Some(order) = tile.order {
            let badge = gtk::Label::new(Some(&(order + 1).to_string()));
            badge.add_css_class("brush-tip-order");
            badge.set_halign(gtk::Align::End);
            badge.set_valign(gtk::Align::Start);
            content.add_overlay(&badge);
        }
        let button = gtk::Button::builder().child(&content).tooltip_text(tile.label).halign(gtk::Align::Center).build();
        button.set_widget_name(&format!("{name}-tile-{index}"));
        button.add_css_class("brush-tip-tile");
        if tile.selected {
            button.add_css_class("selected");
        }
        button.update_property(&[gtk::accessible::Property::Label(tile.label)]);
        let (action, weak) = (tile.action.clone(), weak.clone());
        button.connect_clicked(move |_| send(&weak, action.clone()));
        well.insert(&button, -1);
    }
    if let Some((label, action)) = import {
        let button = gtk::Button::with_label("+");
        button.set_halign(gtk::Align::Center);
        button.set_widget_name(&format!("{name}-import"));
        button.add_css_class("brush-tip-tile");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        let (action, weak) = (action.clone(), weak.clone());
        button.connect_clicked(move |_| send(&weak, action.clone()));
        well.insert(&button, -1);
    }
    well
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
        if let Some(widget) = gesture.widget() {
            w.brush_settings.show_row_menu(&w, &widget, id, x, y);
        }
    }));
    line.add_controller(click);
    let hold = gtk::GestureLongPress::new();
    hold.set_touch_only(false);
    hold.set_propagation_phase(gtk::PropagationPhase::Capture);
    hold.connect_pressed(glib::clone!(#[weak] w, move |gesture, x, y| {
        if !crate::input::touch_or_pen(gesture) {
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let Some(widget) = gesture.widget() {
            w.brush_settings.show_row_menu(&w, &widget, id, x, y);
        }
    }));
    line.add_controller(hold);
}
