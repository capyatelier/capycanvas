use crate::{LoopBody, LoopRole, LoopStart};
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct FrameScheduler {
    bodies: [RefCell<Option<Box<dyn LoopBody>>>; 4],
    deadlines: [Cell<Option<u64>>; 4],
    starts: RefCell<Vec<(LoopRole, LoopStart)>>,
}

impl FrameScheduler {
    pub fn start(&self, role: LoopRole, start: LoopStart) {
        self.starts.borrow_mut().push((role, start));
    }

    pub fn deliver(&self) {
        self.admit();
        for role in LoopRole::ALL {
            self.handle(role);
        }
    }

    pub fn frame(&self) -> Option<u64> {
        self.admit();
        self.handle(LoopRole::Ui);
        self.handle(LoopRole::Owner);
        self.render(LoopRole::Owner);
        self.handle(LoopRole::Ui);
        self.render(LoopRole::Ui);
        for role in [LoopRole::Compositor, LoopRole::Canvas] {
            self.handle(role);
            self.render(role);
        }
        self.next_deadline()
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.deadlines.iter().filter_map(Cell::get).min()
    }

    pub fn is_running(&self, role: LoopRole) -> bool {
        self.bodies[role.index()].borrow().is_some()
    }

    fn admit(&self) {
        loop {
            let starts = std::mem::take(&mut *self.starts.borrow_mut());
            if starts.is_empty() {
                return;
            }
            for (role, start) in starts {
                let body = start();
                self.deadlines[role.index()].set(body.as_ref().and(crate::RUN_AGAIN));
                let replaced = self.bodies[role.index()].replace(body);
                drop(replaced);
            }
        }
    }

    fn handle(&self, role: LoopRole) {
        let flow = match self.bodies[role.index()].borrow_mut().as_mut() {
            Some(body) => body.handle(),
            None => return,
        };
        if flow.is_break() {
            self.deadlines[role.index()].set(None);
            let ended = self.bodies[role.index()].take();
            drop(ended);
        }
    }

    fn render(&self, role: LoopRole) {
        let deadline = match self.bodies[role.index()].borrow_mut().as_mut() {
            Some(body) => body.render(),
            None => return,
        };
        self.deadlines[role.index()].set(deadline);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::ControlFlow;
    use std::sync::{Arc, Mutex};

    type Log = Arc<Mutex<Vec<String>>>;

    struct Step {
        role: LoopRole,
        log: Log,
        deadline: Option<u64>,
        handles_left: usize,
    }

    impl LoopBody for Step {
        fn handle(&mut self) -> ControlFlow<()> {
            self.log.lock().unwrap().push(format!("{:?}.handle", self.role));
            match self.handles_left.checked_sub(1) {
                Some(left) => {
                    self.handles_left = left;
                    ControlFlow::Continue(())
                }
                None => ControlFlow::Break(()),
            }
        }

        fn render(&mut self) -> Option<u64> {
            self.log.lock().unwrap().push(format!("{:?}.render", self.role));
            self.deadline
        }
    }

    fn start(scheduler: &FrameScheduler, log: &Log, role: LoopRole, deadline: Option<u64>, handles_left: usize) {
        let log = Arc::clone(log);
        scheduler.start(role, Box::new(move || Some(Box::new(Step { role, log, deadline, handles_left }) as Box<dyn LoopBody>)));
    }

    fn take(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    #[test]
    fn a_frame_drains_the_owner_snapshot_into_the_ui_before_it_renders_and_ends_broken_bodies() {
        let scheduler = FrameScheduler::default();
        let log = Log::default();
        start(&scheduler, &log, LoopRole::Canvas, Some(900), 9);
        start(&scheduler, &log, LoopRole::Ui, Some(700), 9);
        start(&scheduler, &log, LoopRole::Compositor, None, 9);
        start(&scheduler, &log, LoopRole::Owner, Some(800), 1);
        assert_eq!(scheduler.next_deadline(), None);
        assert_eq!(scheduler.frame(), Some(700));
        assert_eq!(
            take(&log),
            [
                "Ui.handle", "Owner.handle", "Owner.render", "Ui.handle", "Ui.render",
                "Compositor.handle", "Compositor.render", "Canvas.handle", "Canvas.render",
            ]
        );
        scheduler.deliver();
        assert_eq!(take(&log), ["Ui.handle", "Owner.handle", "Compositor.handle", "Canvas.handle"]);
        assert!(!scheduler.is_running(LoopRole::Owner));
        assert_eq!(scheduler.frame(), Some(700));
        assert!(!take(&log).iter().any(|step| step.starts_with("Owner")));
    }
}
