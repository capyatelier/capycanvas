use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use gtk::{gdk, prelude::*};
use layer_ui::{ContactPhase, UiInput};
use crate::workspace::Workspace;

#[derive(Clone, Copy)]
pub(crate) enum Surface { Color, Layer(u64) }

#[derive(Clone, Copy)]
struct Contact { id: u64, at: [f32; 2], target: Surface }
impl Contact {
    fn send(self, w: &Rc<Workspace>, widget: &gtk::Widget, phase: ContactPhase, time_ns: u64) -> bool {
        let Self { id, at, target } = self;
        let surface = widget.as_ptr() as usize as u64;
        let position = at.map(|v| v * widget.scale_factor() as f32);
        w.interact(match target {
            Surface::Color => UiInput::ColorTouch { surface, id, phase, position, time_ns },
            Surface::Layer(row) => UiInput::LayerTouch { surface, id, phase, position, time_ns, row: Some(row) },
        }).handled
    }
}

#[derive(Default)]
pub(crate) struct PanelTouches {
    contacts: RefCell<HashMap<gdk::EventSequence, Contact>>,
    next: Cell<u64>,
    pub(crate) claimed: Cell<bool>,
}
impl PanelTouches {
    pub(crate) fn phase(event: &gdk::Event) -> Option<ContactPhase> {
        match event.event_type() {
            gdk::EventType::TouchBegin => Some(ContactPhase::Down), gdk::EventType::TouchUpdate => Some(ContactPhase::Move),
            gdk::EventType::TouchEnd => Some(ContactPhase::Up), gdk::EventType::TouchCancel => Some(ContactPhase::Cancel), _ => None,
        }
    }
    pub(crate) fn forward(&self, w: &Rc<Workspace>, widget: &gtk::Widget, event: &gdk::Event, at: Option<[f32; 2]>, hit: impl FnOnce() -> Option<Surface>) -> bool {
        let Some(phase) = Self::phase(event) else { return false };
        let sequence = event.event_sequence();
        let contact = {
            let mut contacts = self.contacts.borrow_mut();
            if phase == ContactPhase::Down {
                let (Some(at), Some(target)) = (at, hit()) else { return false };
                let id = self.next.get() + 1;
                self.next.set(id);
                contacts.insert(sequence.clone(), Contact { id, at, target });
            }
            let Some(contact) = contacts.get_mut(&sequence) else { return false };
            if let Some(at) = at { contact.at = at; }
            *contact
        };
        let taken = contact.send(w, widget, phase, w.input.timestamp(event.time())) || self.claimed.get();
        if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) { self.contacts.borrow_mut().remove(&sequence); }
        self.claimed.set(taken && !self.contacts.borrow().is_empty());
        taken
    }
    pub(crate) fn cancel(&self, w: &Rc<Workspace>, widget: &gtk::Widget) {
        let retired = std::mem::take(&mut *self.contacts.borrow_mut());
        self.claimed.set(false);
        for contact in retired.into_values() { contact.send(w, widget, ContactPhase::Cancel, 0); }
    }
}
