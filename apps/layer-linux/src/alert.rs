//! Await a native alert without transferring an owned dialog reference to C.
//! libadwaita-rs 0.9.2's choose wrapper uses into_glib_ptr for a borrowed C
//! parameter, retaining the dialog after dismissal. Signal ownership here is
//! explicit, and dropping an unfinished future closes its dialog.
use adw::prelude::*;
use gtk::glib;
use std::{
    cell::RefCell,
    rc::Rc,
    task::{Poll, Waker},
};

#[derive(Default)]
struct Response {
    value: Option<glib::GString>,
    waker: Option<Waker>,
}
struct Wait {
    dialog: adw::AlertDialog,
    handler: Option<glib::SignalHandlerId>,
    completed: bool,
}
impl Drop for Wait {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            self.dialog.disconnect(handler);
        }
        if !self.completed {
            crate::page_dialog::force_close(&self.dialog);
        }
    }
}

pub fn name_prompt(localization: &layer_ui::Localizer, heading: &str, initial: &str, entry_name: &str, check: impl Fn(&str) -> Result<(), String> + 'static) -> (adw::AlertDialog, gtk::Entry) {
    let common = layer_ui::CommonCopy::new(localization);
    let dialog = adw::AlertDialog::builder().heading(heading).build();
    dialog.add_responses(&[("cancel", common.cancel.as_ref()), ("save", common.save.as_ref())]);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    let entry = gtk::Entry::builder().text(initial).activates_default(true).build();
    entry.set_widget_name(entry_name);
    entry.connect_changed(glib::clone!(#[weak] dialog, move |entry| {
        let checked = check(&entry.text());
        crate::page_dialog::set_response_enabled(&dialog, "save", checked.is_ok());
        entry.set_tooltip_text(checked.err().as_deref());
    }));
    dialog.set_extra_child(Some(&entry));
    (dialog, entry)
}

pub async fn choose_intent(dialog: adw::AlertDialog, parent: &impl IsA<gtk::Widget>, intent: layer_ui::DialogIntent, primary: Option<&str>, secondary: &[&str]) -> glib::GString {
    let metadata = crate::page_dialog::Metadata::responses(primary, &dialog.close_response(), secondary).intent(intent);
    let state = Rc::new(RefCell::new(Response::default()));
    let handler = dialog.connect_response(None, {
        let state = state.clone();
        move |_, response| {
            let waker = {
                let mut state = state.borrow_mut();
                if state.value.is_none() {
                    state.value = Some(response.into());
                }
                state.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    });
    let mut wait = Wait {
        dialog,
        handler: Some(handler),
        completed: false,
    };
    crate::page_dialog::present_with(&wait.dialog, parent, intent.role, metadata);
    let response = std::future::poll_fn(|cx| {
        let mut state = state.borrow_mut();
        if let Some(value) = state.value.take() {
            Poll::Ready(value)
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    })
    .await;
    wait.completed = true;
    response
}
