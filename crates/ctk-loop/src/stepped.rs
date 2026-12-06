#![allow(clippy::missing_const_for_thread_local)]

use crate::{
    ExitNotice, FrameScheduler, JobLane, LoopHost, LoopSlot, LoopStage, LoopStart, LoopWaker, RuntimeClock, ShellJoin,
    ThreadLoopHost, TurnRequest,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::ThreadId;

type Registered = (u64, Arc<dyn LoopWaker>);

enum Step {
    Turn,
    WakeAll,
    Register(LoopStage, mpsc::Sender<Registered>),
    Start(u64, LoopStart),
    OnExit(u64, ExitNotice),
    Settle(mpsc::Sender<Option<u64>>),
    Quit,
}

struct Stepper {
    scheduler: FrameScheduler,
    wakers: RefCell<Vec<Arc<dyn LoopWaker>>>,
}

impl Stepper {
    fn register(&self, stage: LoopStage) -> Registered {
        let (id, waker) = self.scheduler.register(stage);
        self.wakers.borrow_mut().push(waker.clone());
        (id, waker)
    }

    fn wake_all(&self) {
        for waker in self.wakers.borrow().iter() {
            waker.wake();
        }
    }
}

thread_local! {
    static STEPPER: RefCell<Option<Rc<Stepper>>> = const { RefCell::new(None) };
}

const STOPPED: &str = "The stepped loop host has stopped";

pub struct SteppedLoopHost {
    steps: mpsc::Sender<Step>,
    stepper: ThreadId,
    clock: Arc<dyn RuntimeClock>,
    threads: ThreadLoopHost,
}

impl SteppedLoopHost {
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Result<Self, String> {
        let (steps, inbox) = mpsc::channel();
        let turns = steps.clone();
        let request: TurnRequest = Arc::new(move || {
            let _ = turns.send(Step::Turn);
        });
        let stepper_clock = clock.clone();
        let stepper = std::thread::Builder::new()
            .name("ctk-stepped".into())
            .spawn(move || step_loops(&inbox, request, stepper_clock.as_ref()))
            .map_err(|error| error.to_string())?;
        Ok(Self { steps, stepper: stepper.thread().id(), clock: clock.clone(), threads: ThreadLoopHost::with_condvars(clock) })
    }

    pub fn wake_all(&self) {
        let _ = self.steps.send(Step::WakeAll);
    }

    pub fn settle(&self) -> Option<u64> {
        let (reply, settled) = mpsc::channel();
        self.steps.send(Step::Settle(reply)).ok()?;
        settled.recv().ok().flatten()
    }
}

impl Drop for SteppedLoopHost {
    fn drop(&mut self) {
        let _ = self.steps.send(Step::Quit);
    }
}

impl LoopHost for SteppedLoopHost {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        self.clock.clone()
    }

    fn register(&self, stage: LoopStage, _name: &'static str) -> Result<LoopSlot, String> {
        let (id, waker) = if std::thread::current().id() == self.stepper {
            STEPPER.with(|slot| slot.borrow().as_ref().map(|stepper| stepper.register(stage))).ok_or(STOPPED)?
        } else {
            let (reply, registered) = mpsc::channel();
            self.steps.send(Step::Register(stage, reply)).map_err(|_| STOPPED)?;
            registered.recv().map_err(|_| STOPPED)?
        };
        let steps = self.steps.clone();
        Ok(LoopSlot::new(waker, move |start| {
            steps.send(Step::Start(id, start)).map_err(|_| STOPPED.to_string())?;
            Ok(Box::new(SteppedJoin { id, steps }) as Box<dyn ShellJoin>)
        }))
    }

    fn job_lane(&self, name: &str) -> Result<JobLane, String> {
        self.threads.job_lane(name)
    }

    fn exit_signal(&self) -> (ExitNotice, Box<dyn ShellJoin>) {
        self.threads.exit_signal()
    }
}

struct SteppedJoin {
    id: u64,
    steps: mpsc::Sender<Step>,
}

impl ShellJoin for SteppedJoin {
    fn join(self: Box<Self>) {
        let (exited, joined) = mpsc::channel();
        self.on_exit(Box::new(move || {
            let _ = exited.send(());
        }));
        let _ = joined.recv();
    }

    fn on_exit(self: Box<Self>, done: ExitNotice) {
        if let Err(mpsc::SendError(Step::OnExit(_, done))) = self.steps.send(Step::OnExit(self.id, done)) {
            done();
        }
    }
}

fn step_loops(inbox: &mpsc::Receiver<Step>, request: TurnRequest, clock: &dyn RuntimeClock) {
    let stepper = Rc::new(Stepper { scheduler: FrameScheduler::new(request), wakers: RefCell::default() });
    STEPPER.with(|slot| slot.replace(Some(stepper.clone())));
    let scheduler = &stepper.scheduler;
    let due = |next: Option<u64>| next.is_some_and(|deadline| deadline <= clock.now_ns());
    let mut next = None;
    let mut settles: Vec<mpsc::Sender<Option<u64>>> = Vec::new();
    loop {
        let mut step = inbox.try_recv().ok();
        if step.is_none() && !scheduler.has_pending() && !due(next) {
            for settle in settles.drain(..) {
                let _ = settle.send(next);
            }
            step = inbox.recv().ok();
            if step.is_none() {
                break;
            }
        }
        while let Some(received) = step {
            match received {
                Step::Turn => {}
                Step::WakeAll => stepper.wake_all(),
                Step::Register(stage, reply) => {
                    let _ = reply.send(stepper.register(stage));
                }
                Step::Start(id, start) => scheduler.start(id, start),
                Step::OnExit(id, done) => scheduler.on_exit(id, done),
                Step::Settle(reply) => settles.push(reply),
                Step::Quit => {
                    STEPPER.with(|slot| slot.take());
                    return;
                }
            }
            step = inbox.try_recv().ok();
        }
        if scheduler.deliver() || due(next) {
            next = scheduler.frame(clock.now_ns());
        }
    }
    STEPPER.with(|slot| slot.take());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Handled, LoopBody};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Clock(AtomicU64);

    impl RuntimeClock for Clock {
        fn now_ns(&self) -> u64 {
            self.0.load(Ordering::Acquire)
        }
    }

    struct Animation {
        renders: Arc<Mutex<Vec<u64>>>,
        clock: Arc<Clock>,
        inbox: mpsc::Receiver<()>,
    }

    impl LoopBody for Animation {
        fn handle(&mut self) -> Handled {
            if self.inbox.try_iter().count() > 0 { Handled::Changed } else { Handled::Idle }
        }

        fn render(&mut self) -> Option<u64> {
            let now = self.clock.now_ns();
            let mut renders = self.renders.lock().unwrap();
            renders.push(now);
            (renders.len() < 3).then_some(now + 1_000)
        }
    }

    struct Relay {
        inbox: mpsc::Receiver<u32>,
        next: crate::ChannelSender<u32>,
        handled: Arc<AtomicU64>,
    }

    impl LoopBody for Relay {
        fn handle(&mut self) -> Handled {
            let mut stop = false;
            for token in self.inbox.try_iter() {
                self.handled.fetch_add(1, Ordering::AcqRel);
                match token {
                    u32::MAX => stop = true,
                    0 => {}
                    token => self.next.send(token - 1).unwrap(),
                }
            }
            if stop { Handled::Stop } else { Handled::Idle }
        }

        fn render(&mut self) -> Option<u64> {
            None
        }
    }

    #[test]
    fn test_3_settle_returns_only_after_every_woken_loop_ran_and_a_stopped_loop_has_exited() {
        let host = SteppedLoopHost::new(Arc::new(Clock(AtomicU64::new(0)))).unwrap();
        let (first, second) = (host.register(LoopStage(100), "first").unwrap(), host.register(LoopStage(200), "second").unwrap());
        let (to_first, first_inbox) = crate::channel(first.waker.clone());
        let (to_second, second_inbox) = crate::channel(second.waker.clone());
        let handled = Arc::new(AtomicU64::new(0));
        let start = |slot: LoopSlot, inbox, next| {
            let handled = handled.clone();
            slot.start(Box::new(move || Some(Box::new(Relay { inbox, next, handled }) as Box<dyn LoopBody>))).unwrap()
        };
        let first_join = start(first, first_inbox, to_second.clone());
        let _second_join = start(second, second_inbox, to_first.clone());
        to_first.send(9).unwrap();
        assert_eq!(host.settle(), None);
        assert_eq!(handled.load(Ordering::Acquire), 10);
        let exited = Arc::new(AtomicU64::new(0));
        let exit = exited.clone();
        first_join.on_exit(Box::new(move || {
            exit.store(1, Ordering::Release);
        }));
        to_first.send(u32::MAX).unwrap();
        host.settle();
        assert_eq!(exited.load(Ordering::Acquire), 1);
    }

    #[test]
    fn test_3_stepped_loops_render_only_when_virtual_time_reaches_their_deadline() {
        let clock = Arc::new(Clock(AtomicU64::new(10_000)));
        let host = SteppedLoopHost::new(clock.clone()).unwrap();
        let slot = host.register(LoopStage(0), "animation").unwrap();
        let (input, inbox) = crate::channel(slot.waker.clone());
        let renders = Arc::new(Mutex::new(Vec::new()));
        let (body_renders, body_clock) = (renders.clone(), clock.clone());
        let _join = slot.start(Box::new(move || {
            Some(Box::new(Animation { renders: body_renders, clock: body_clock, inbox }) as Box<dyn LoopBody>)
        })).unwrap();
        assert_eq!(host.settle(), Some(11_000));
        assert_eq!(*renders.lock().unwrap(), [10_000]);
        clock.0.store(10_999, Ordering::Release);
        host.wake_all();
        assert_eq!(host.settle(), Some(11_000));
        assert_eq!(*renders.lock().unwrap(), [10_000]);
        clock.0.store(11_500, Ordering::Release);
        host.wake_all();
        assert_eq!(host.settle(), Some(12_500));
        input.send(()).unwrap();
        assert_eq!(host.settle(), None);
        assert_eq!(*renders.lock().unwrap(), [10_000, 11_500, 11_500]);
    }
}
