//! GTK picker controls, double-press timing.
use crate::workspace::Workspace;
use gtk::{glib, prelude::*};
use layer_ui::{ColorPickerAction, DrawerAnchor, ToolbarControl, UiAction};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

pub struct Settings {
    pub root: gtk::Box,
    dropdowns: [gtk::DropDown; 2],
    rows: [gtk::Box; 2],
    labels: [gtk::Label; 2],
    choices: RefCell<[Vec<std::sync::Arc<str>>; 2]>,
    actions: Rc<RefCell<[Vec<UiAction>; 2]>>,
    owner: Rc<RefCell<Weak<Workspace>>>,
    updating: Rc<Cell<bool>>,
}
impl Settings {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, crate::panel_controls::CONTROL_SPACING);
        root.set_widget_name("color-picker-settings");
        let group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let owner: Rc<RefCell<Weak<Workspace>>> = Rc::default();
        let updating = Rc::new(Cell::new(false));
        let actions: Rc<RefCell<[Vec<UiAction>; 2]>> = Rc::default();
        let dropdowns = [0, 1].map(|index| {
            let dropdown = crate::panel_controls::dropdown(&[]);
            dropdown.set_widget_name(["color-picker-source", "color-picker-size"][index]);
            dropdown.connect_selected_notify(glib::clone!(#[strong] owner, #[strong] updating, #[strong] actions, move |d| {
                let action = actions.borrow()[index].get(d.selected() as usize).cloned();
                let workspace = owner.borrow().upgrade();
                if !updating.get() && let Some(w) = workspace && let Some(action) = action { w.dispatch(action); }
            }));
            dropdown
        });
        let rows = dropdowns.each_ref().map(|widget| {
            let row = crate::panel_controls::row("", widget, crate::panel_controls::CONTROL_SPACING, Some(&group));
            root.append(&row);
            row
        });
        let labels = rows.each_ref().map(|row| row.first_child().and_downcast::<gtk::Label>().unwrap());
        Self { root, dropdowns, rows, labels, choices: RefCell::default(), actions, owner, updating }
    }
    pub fn refresh(&self, w: &Rc<Workspace>, source: Option<&layer_ui::ToolPanelChoice>, size: &layer_ui::ToolPanelChoice) {
        *self.owner.borrow_mut() = Rc::downgrade(w);
        self.updating.set(true);
        self.rows[0].set_visible(source.is_some());
        for (index, choice) in [source, Some(size)].into_iter().enumerate() {
            let Some(choice) = choice else { continue };
            self.labels[index].set_text(&choice.label);
            self.dropdowns[index].update_property(&[gtk::accessible::Property::Label(&choice.label)]);
            let next: Vec<_> = choice.items.iter().map(|item| item.label.clone()).collect();
            if self.choices.borrow()[index] != next {
                self.dropdowns[index].set_model(Some(&gtk::StringList::new(&next.iter().map(AsRef::as_ref).collect::<Vec<_>>())));
                self.choices.borrow_mut()[index] = next;
            }
            self.actions.borrow_mut()[index] = choice.items.iter().map(|item| item.action.clone()).collect();
            self.dropdowns[index].set_selected(choice.items.iter().position(|item| item.selected).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        }
        self.updating.set(false);
    }
}
/// The picker has a single-press cancel action, so native double-press explicitly
/// opens its drawer instead of invoking the button a second time.
pub fn bind_button(
    w: &Rc<Workspace>,
    button: &gtk::Button,
    anchor: DrawerAnchor,
    control: ToolbarControl,
) {
    let label = w.gpu.borrow().as_ref().map(|g| g.session.color_picker_button_label(control));
    if let Some(label) = label {
        button.set_tooltip_text(Some(&label));
    }
    let pressed = Rc::new(Cell::new(None));
    let last = Rc::new(Cell::new(None::<(u32, Option<gtk::gdk::InputSource>)>));
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(glib::clone!(
        #[strong]
        pressed,
        move |g, _, _, _| {
            pressed.set(
                g.current_event()
                    .map(|e| (e.time(), e.device().map(|d| d.source()))),
            );
        }
    ));
    button.add_controller(click);
    button.connect_clicked(glib::clone!(
        #[weak]
        w,
        move |_| {
            if matches!(anchor, DrawerAnchor::Header { .. })
                && w.gpu
                    .borrow()
                    .as_ref()
                    .is_some_and(|g| g.session.state().customization.header_editing)
            {
                pressed.take();
                last.set(None);
                return;
            }
            let now = pressed.take();
            let previous = last.replace(now);
            let settings = gtk::Settings::for_display(&w.area.display());
            let double = now
                .zip(previous)
                .is_some_and(|((time, device), (old, old_device))| {
                    device == old_device
                        && time.wrapping_sub(old) <= settings.gtk_double_click_time().max(0) as u32
                });
            if !double {
                w.dispatch(control.action().unwrap());
                return;
            }
            last.set(None);
            w.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Settings { anchor } });
        }
    ));
}

pub(crate) fn finger_offset(w: &Workspace) -> f32 {
    let scale = w.area.scale_factor() as f32;
    let monitor = w
        .area
        .native()
        .and_then(|n| n.surface())
        .and_then(|s| s.display().monitor_at_surface(&s));
    layer_ui::finger_loupe_offset(monitor.map(|m| [m.geometry().height() as f32, m.height_mm() as f32]), scale)
}
