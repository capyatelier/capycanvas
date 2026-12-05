use super::*;
use crate::input::reset_controllers;
use crate::panel_touch::{PanelTouches, Surface};

pub(super) fn install(list: &gtk::ScrolledWindow, owner: Rc<RefCell<Weak<Workspace>>>, rows: Rc<RefCell<HashMap<usize, Row>>>) {
    let contacts = Rc::new(PanelTouches::default());
    let input = gtk::EventControllerLegacy::new();
    input.set_propagation_phase(gtk::PropagationPhase::Capture);
    input.connect_event(glib::clone!(#[weak] list, #[strong] contacts, #[strong] owner, #[strong] rows,
        #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            let Some(w) = owner.borrow().upgrade() else { return glib::Propagation::Proceed; };
            let point = event.position().and_then(|(x, y)| crate::input::widget_point(&list, x, y));
            let was_claimed = contacts.claimed.get();
            let taken = contacts.forward(&w, list.upcast_ref(), event, point.map(|p| [p.x(), p.y()]), || {
                let point = point?;
                rows.borrow().values().find(|row| row.bound.get() && list.compute_point(&row.swipe, &point)
                    .is_some_and(|p| p.x() >= 0. && p.y() >= 0. && p.x() < row.swipe.width() as f32 && p.y() < row.swipe.height() as f32))
                    .map(|row| Surface::Layer(row.id.get()))
            });
            if taken && !was_claimed {
                let swipes: Vec<_> = rows.borrow().values().map(|row| row.swipe.clone()).collect();
                for swipe in swipes { swipe.reset(); reset_controllers(swipe.upcast_ref()); }
            }
            if taken { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        }));
    list.add_controller(input);
    list.connect_unmap(glib::clone!(#[strong] contacts, #[strong] owner, move |list| {
        if let Some(w) = owner.borrow().upgrade() { contacts.cancel(&w, list.upcast_ref()); }
    }));
}
