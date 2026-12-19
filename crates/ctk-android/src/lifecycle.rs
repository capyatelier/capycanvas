use ctk_runtime::lifecycle::{Lifecycle, MemoryPressure};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

const ON_START: i32 = 1;
const ON_RESUME: i32 = 2;
const ON_PAUSE: i32 = 3;
const ON_STOP: i32 = 4;
const TRIM_MEMORY_RUNNING_MODERATE: i32 = 5;
const TRIM_MEMORY_RUNNING_LOW: i32 = 10;
const TRIM_MEMORY_RUNNING_CRITICAL: i32 = 15;
const TRIM_MEMORY_MODERATE: i32 = 60;
const TRIM_MEMORY_COMPLETE: i32 = 80;

pub(crate) fn from_activity(callback: i32) -> Option<Lifecycle> {
    match callback {
        ON_RESUME => Some(Lifecycle::Active),
        ON_START | ON_PAUSE => Some(Lifecycle::Inactive),
        ON_STOP => Some(Lifecycle::Hidden),
        _ => None,
    }
}

pub(crate) fn from_trim(level: i32) -> Option<MemoryPressure> {
    match level {
        TRIM_MEMORY_RUNNING_CRITICAL => Some(MemoryPressure::Critical),
        level if level >= TRIM_MEMORY_COMPLETE => Some(MemoryPressure::Critical),
        TRIM_MEMORY_RUNNING_MODERATE | TRIM_MEMORY_RUNNING_LOW | TRIM_MEMORY_MODERATE => Some(MemoryPressure::Moderate),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Attachment(Mutex<bool>);

impl Attachment {
    pub(crate) fn set(&self, attached: bool) {
        *self.0.lock().unwrap() = attached;
    }

    pub(crate) fn attached(&self) -> bool {
        *self.0.lock().unwrap()
    }

    pub(crate) fn present(&self, present: &mut dyn FnMut()) -> bool {
        let attached = self.0.lock().unwrap();
        if *attached {
            present();
        }
        *attached
    }
}

#[derive(Default)]
pub(crate) struct CurrentActivity(AtomicI32);

impl CurrentActivity {
    pub(crate) fn admits(&self, activity: i32) -> bool {
        self.0.fetch_max(activity, Ordering::AcqRel) <= activity
    }
}

pub(crate) fn presented(activity: Lifecycle, attached: bool) -> Lifecycle {
    if attached { activity } else { Lifecycle::Hidden }
}

pub(crate) struct WindowFocusState {
    window_focused: bool,
    published: bool,
}

impl Default for WindowFocusState {
    fn default() -> Self {
        Self { window_focused: true, published: true }
    }
}

impl WindowFocusState {
    pub(crate) fn set_focus(&mut self, focused: bool, lifecycle: Lifecycle) -> Option<bool> {
        self.window_focused = focused;
        self.sync(lifecycle)
    }

    pub(crate) fn sync(&mut self, lifecycle: Lifecycle) -> Option<bool> {
        let next = lifecycle == Lifecycle::Active && self.window_focused;
        (std::mem::replace(&mut self.published, next) != next).then_some(next)
    }

    fn send_if_changed(changed: Option<bool>, ui_tx: &ctk_runtime::state::ShellUiSender) {
        if let Some(effective) = changed {
            ui_tx.send(ctk_runtime::state::ShellUiMsg::WindowFocus(effective));
        }
    }

    pub(crate) fn publish_focus(&mut self, focused: bool, lifecycle: Lifecycle, ui_tx: &ctk_runtime::state::ShellUiSender) {
        Self::send_if_changed(self.set_focus(focused, lifecycle), ui_tx);
    }

    pub(crate) fn publish_lifecycle(&mut self, lifecycle: Lifecycle, ui_tx: &ctk_runtime::state::ShellUiSender) {
        Self::send_if_changed(self.sync(lifecycle), ui_tx);
    }
}

pub(crate) fn publishes_layout(changed: bool, attached: bool, physical: [u32; 2]) -> bool {
    changed && attached && !physical.contains(&0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn inp_r6_layers_detached_from_the_window_are_hidden_and_get_no_layout_until_they_return() {
        use super::{presented, publishes_layout};
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        assert_eq!([presented(Active, false), presented(Inactive, false)], [Hidden, Hidden], "a detached surface stops the compositor whatever the activity reports");
        assert_eq!([presented(Active, true), presented(Inactive, true), presented(Hidden, true)], [Active, Inactive, Hidden]);
        assert!(!publishes_layout(true, false, [1080, 2190]), "losing the surface configures no frame into the detached layers");
        assert!(publishes_layout(true, true, [1080, 2190]), "the reattached surface publishes a fresh layout");
        assert!(!publishes_layout(false, true, [1080, 2190]) && !publishes_layout(true, true, [0, 2190]));
    }

    #[test]
    fn inp_r6_detaching_waits_for_the_present_in_flight_and_refuses_every_later_present() {
        use super::Attachment;
        use std::sync::{Arc, Mutex, mpsc};
        let attachment = Arc::new(Attachment::default());
        let presents = Arc::new(Mutex::new(Vec::new()));
        let record = |presents: &Arc<Mutex<Vec<&'static str>>>, event| presents.lock().unwrap().push(event);
        assert!(!attachment.present(&mut || record(&presents, "before attach")), "layers present nothing before the surface first attaches");
        attachment.set(true);
        assert!(attachment.present(&mut || record(&presents, "attached")));
        let (entered, presenting) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let presenter = std::thread::spawn({
            let (attachment, presents) = (Arc::clone(&attachment), Arc::clone(&presents));
            move || attachment.present(&mut || {
                entered.send(()).unwrap();
                released.recv().unwrap();
                record(&presents, "in flight");
            })
        });
        presenting.recv().unwrap();
        let detacher = std::thread::spawn({
            let (attachment, presents) = (Arc::clone(&attachment), Arc::clone(&presents));
            move || {
                attachment.set(false);
                record(&presents, "detached");
            }
        });
        release.send(()).unwrap();
        assert!(presenter.join().unwrap());
        detacher.join().unwrap();
        assert!(!attachment.present(&mut || record(&presents, "after detach")), "no present reaches layers the window let go of");
        assert!(!attachment.attached());
        assert_eq!(*presents.lock().unwrap(), ["attached", "in flight", "detached"], "surfaceDestroyed returns only after the present in flight");
    }

    #[test]
    fn a_finished_activity_s_late_stop_and_surface_loss_leave_its_relaunched_successor_shown() {
        use super::{
            CurrentActivity, ON_PAUSE, ON_RESUME, ON_START, ON_STOP, from_activity, presented,
        };
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden};
        const ON_CREATE: i32 = 0;
        let current = CurrentActivity::default();
        let (mut lifecycle, mut attached) = (Hidden, false);
        let callbacks = [
            (1, Some(ON_CREATE), None),
            (1, Some(ON_START), None),
            (1, Some(ON_RESUME), None),
            (1, None, Some(true)),
            (1, Some(ON_PAUSE), None),
            (2, Some(ON_CREATE), None),
            (2, Some(ON_START), None),
            (2, Some(ON_RESUME), None),
            (2, None, Some(true)),
            (1, Some(ON_STOP), None),
            (1, None, Some(false)),
        ];
        for (activity, callback, surface) in callbacks {
            if !current.admits(activity) {
                continue;
            }
            if let Some(state) = callback.and_then(from_activity) {
                lifecycle = state;
            }
            if let Some(surface) = surface {
                attached = surface;
            }
        }
        assert_eq!(
            presented(lifecycle, attached),
            Active,
            "Android stops and destroys the finished activity after the relaunched one resumes"
        );
    }

    #[test]
    fn mob_2_activity_callbacks_become_window_lifecycle_states() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        assert_eq!([1, 2, 3, 4, 0].map(super::from_activity), [Some(Inactive), Some(Active), Some(Inactive), Some(Hidden), None]);
    }

    #[test]
    fn mob_2_only_critical_trims_are_critical_memory_pressure() {
        use ctk_runtime::lifecycle::MemoryPressure::{Critical, Moderate};
        assert_eq!([5, 10, 15, 20, 40, 60, 80].map(super::from_trim), [Some(Moderate), Some(Moderate), Some(Critical), None, None, Some(Moderate), Some(Critical)]);
    }

    #[test]
    fn window_focus_loss_without_activity_pause_publishes_unfocused_and_recovers() {
        use super::WindowFocusState;
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        use ctk_runtime::state::{ShellUiMsg, ShellUiSender};
        let (tx, rx) = std::sync::mpsc::channel();
        let ui_tx = ShellUiSender::from_channel(tx);
        let mut focus = WindowFocusState::default();
        let drain = || rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::WindowFocus(focused) => Some(focused),
            _ => None,
        }).collect::<Vec<_>>();

        focus.publish_focus(false, Active, &ui_tx);
        assert_eq!(drain(), [false],
            "losing window focus while resumed publishes WindowFocus(false) without waiting for onPause");
        focus.publish_focus(false, Active, &ui_tx);
        assert_eq!(drain(), []);
        focus.publish_focus(true, Active, &ui_tx);
        assert_eq!(drain(), [true]);
        focus.publish_lifecycle(Inactive, &ui_tx);
        assert_eq!(drain(), [false], "pausing also publishes WindowFocus(false)");
        focus.publish_focus(true, Inactive, &ui_tx);
        assert_eq!(drain(), [], "gaining focus while inactive stays unfocused");
        focus.publish_lifecycle(Active, &ui_tx);
        assert_eq!(drain(), [true]);
        focus.publish_lifecycle(Hidden, &ui_tx);
        assert_eq!(drain(), [false]);
    }
}
