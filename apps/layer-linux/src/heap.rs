use gtk::glib;
use layer_linux_common::heap::{QUIET, release_freed, wait_before_release};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub(crate) use layer_linux_common::heap::cap_arenas;

type Workspaces = RefCell<Vec<Rc<crate::workspace::Workspace>>>;

thread_local! {
    static LAST_ACTIVITY: Cell<Option<Instant>> = const { Cell::new(None) };
    static RELEASE_ARMED: Cell<bool> = const { Cell::new(false) };
    static WORKSPACES: RefCell<Weak<Workspaces>> = const { RefCell::new(Weak::new()) };
}

pub(crate) fn watch_contacts(workspaces: &Rc<Workspaces>) {
    WORKSPACES.set(Rc::downgrade(workspaces));
}

pub(crate) fn active() {
    LAST_ACTIVITY.set(Some(Instant::now()));
}

pub(crate) fn schedule_release() {
    if !RELEASE_ARMED.replace(true) {
        arm(QUIET);
    }
}

fn arm(delay: Duration) {
    glib::timeout_add_local_once(
        Duration::from_millis(delay.as_micros().div_ceil(1000) as u64),
        || {
            let contact = WORKSPACES.with_borrow(|workspaces| {
                workspaces.upgrade().is_some_and(|workspaces| {
                    workspaces
                        .borrow()
                        .iter()
                        .any(|workspace| workspace.input.contact())
                })
            });
            match wait_before_release(Instant::now(), LAST_ACTIVITY.get(), contact) {
                Some(delay) => arm(delay),
                None => {
                    RELEASE_ARMED.set(false);
                    let _ = release_freed();
                }
            }
        },
    );
}
