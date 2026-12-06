use crate::{ExitNotice, Handled, LoopBody, LoopStage, LoopStart, LoopWaker};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const HANDLES_PER_TURN: u8 = 4;
const RENDERS_PER_TURN: u8 = 2;

pub type TurnRequest = Arc<dyn Fn() + Send + Sync>;

pub struct FrameScheduler {
    entries: RefCell<Vec<Entry>>,
    added: RefCell<Vec<Entry>>,
    starts: RefCell<VecDeque<(u64, LoopStart)>>,
    next_id: Cell<u64>,
    request: TurnRequest,
}

struct Entry {
    id: u64,
    stage: LoopStage,
    woken: Arc<AtomicBool>,
    body: Option<Box<dyn LoopBody>>,
    dirty: bool,
    deadline_ns: Option<u64>,
    handles: u8,
    renders: u8,
    exits: Vec<ExitNotice>,
}

impl Entry {
    fn end(self, body: Option<Box<dyn LoopBody>>) {
        drop(body);
        for exit in self.exits {
            exit();
        }
    }

    fn handleable(&self) -> bool {
        self.body.is_some() && self.handles < HANDLES_PER_TURN && self.woken.load(Ordering::Acquire)
    }

    fn renderable(&self, now_ns: u64) -> bool {
        self.body.is_some()
            && match self.renders {
                0 => self.dirty || self.deadline_ns.is_some_and(|deadline| deadline <= now_ns),
                renders => self.dirty && renders < RENDERS_PER_TURN,
            }
    }
}

struct ScheduledWaker {
    woken: Arc<AtomicBool>,
    request: TurnRequest,
}

impl LoopWaker for ScheduledWaker {
    fn wake(&self) {
        self.woken.store(true, Ordering::Release);
        (self.request)();
    }

    fn wait_until(&self, _deadline_ns: Option<u64>) {}
}

#[derive(Clone, Copy)]
enum Step {
    Handle,
    Render,
}

enum Outcome {
    Handled(Handled),
    Rendered(Option<u64>),
}

impl FrameScheduler {
    pub fn new(request: TurnRequest) -> Self {
        Self {
            entries: RefCell::default(),
            added: RefCell::default(),
            starts: RefCell::default(),
            next_id: Cell::new(1),
            request,
        }
    }

    pub fn register(&self, stage: LoopStage) -> (u64, Arc<dyn LoopWaker>) {
        let id = self.next_id.replace(self.next_id.get() + 1);
        let woken = Arc::new(AtomicBool::new(false));
        self.added.borrow_mut().push(Entry {
            id,
            stage,
            woken: woken.clone(),
            body: None,
            dirty: false,
            deadline_ns: None,
            handles: 0,
            renders: 0,
            exits: Vec::new(),
        });
        (id, Arc::new(ScheduledWaker { woken, request: self.request.clone() }))
    }

    pub fn start(&self, id: u64, start: LoopStart) {
        self.starts.borrow_mut().push_back((id, start));
        (self.request)();
    }

    pub fn on_exit(&self, id: u64, done: ExitNotice) {
        let mut entries = self.entries.borrow_mut();
        let mut added = self.added.borrow_mut();
        match entries.iter_mut().chain(added.iter_mut()).find(|entry| entry.id == id) {
            Some(entry) => entry.exits.push(done),
            None => {
                drop((entries, added));
                done();
            }
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.starts.borrow().is_empty()
            || self.entries.borrow().iter().any(|entry| entry.body.is_some() && entry.woken.load(Ordering::Acquire))
    }

    pub fn deliver(&self) -> bool {
        self.begin_turn();
        while let Some((index, step)) = self.next_step(None) {
            self.run(index, step);
        }
        self.entries.borrow().iter().any(|entry| entry.dirty)
    }

    pub fn frame(&self, now_ns: u64) -> Option<u64> {
        self.begin_turn();
        while let Some((index, step)) = self.next_step(Some(now_ns)) {
            self.run(index, step);
        }
        self.entries
            .borrow()
            .iter()
            .filter_map(|entry| if entry.dirty { crate::RUN_AGAIN } else { entry.deadline_ns })
            .min()
    }

    fn begin_turn(&self) {
        for entry in self.entries.borrow_mut().iter_mut() {
            entry.handles = 0;
            entry.renders = 0;
        }
    }

    fn next_step(&self, frame_ns: Option<u64>) -> Option<(usize, Step)> {
        self.admit();
        let entries = self.entries.borrow();
        if let Some(index) = entries.iter().position(Entry::handleable) {
            return Some((index, Step::Handle));
        }
        let now_ns = frame_ns?;
        entries.iter().position(|entry| entry.renderable(now_ns)).map(|index| (index, Step::Render))
    }

    fn run(&self, index: usize, step: Step) {
        let Some(mut body) = self.entries.borrow_mut().get_mut(index).and_then(|entry| {
            match step {
                Step::Handle => {
                    entry.woken.store(false, Ordering::Release);
                    entry.handles += 1;
                }
                Step::Render => {
                    entry.dirty = false;
                    entry.renders += 1;
                }
            }
            entry.body.take()
        }) else {
            return;
        };
        let outcome = match step {
            Step::Handle => Outcome::Handled(body.handle()),
            Step::Render => Outcome::Rendered(body.render()),
        };
        if matches!(outcome, Outcome::Handled(Handled::Stop)) {
            let ended = self.entries.borrow_mut().remove(index);
            ended.end(Some(body));
            return;
        }
        let mut entries = self.entries.borrow_mut();
        let entry = &mut entries[index];
        match outcome {
            Outcome::Handled(handled) => entry.dirty |= handled == Handled::Changed,
            Outcome::Rendered(deadline_ns) => entry.deadline_ns = deadline_ns,
        }
        entry.body = Some(body);
    }

    fn admit(&self) {
        loop {
            self.merge_added();
            let Some((id, start)) = self.starts.borrow_mut().pop_front() else { return };
            let body = start();
            self.merge_added();
            let mut entries = self.entries.borrow_mut();
            let index = entries.iter().position(|entry| entry.id == id);
            match (index, body) {
                (Some(index), Some(body)) => {
                    entries[index].body = Some(body);
                    entries[index].dirty = true;
                }
                (Some(index), None) => {
                    let ended = entries.remove(index);
                    drop(entries);
                    ended.end(None);
                }
                (None, body) => {
                    drop(entries);
                    drop(body);
                }
            }
        }
    }

    fn merge_added(&self) {
        let added = std::mem::take(&mut *self.added.borrow_mut());
        let mut entries = self.entries.borrow_mut();
        for entry in added {
            let index = entries.partition_point(|existing| existing.stage <= entry.stage);
            entries.insert(index, entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChannelSender, channel};
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Mutex, mpsc};

    type Log = Arc<Mutex<Vec<String>>>;

    #[derive(Clone, Copy, PartialEq)]
    enum Msg {
        Input,
        Action,
        Snapshot,
        Scene,
        Offer,
        Committed,
    }

    struct Rule {
        on: Msg,
        send: Msg,
        to: ChannelSender<Msg>,
        in_handle: bool,
    }

    struct Body {
        name: &'static str,
        inbox: mpsc::Receiver<Msg>,
        rules: Vec<Rule>,
        received: Vec<Msg>,
        log: Log,
        changes: bool,
    }

    impl Body {
        fn forward(&self, msg: Msg, in_handle: bool) {
            for rule in self.rules.iter().filter(|rule| rule.on == msg && rule.in_handle == in_handle) {
                rule.to.send(rule.send).unwrap();
            }
        }
    }

    impl LoopBody for Body {
        fn handle(&mut self) -> Handled {
            self.log.lock().unwrap().push(format!("{}.handle", self.name));
            let fresh: Vec<_> = self.inbox.try_iter().collect();
            for msg in &fresh {
                self.forward(*msg, true);
            }
            self.received.extend(fresh);
            if self.changes { Handled::Changed } else { Handled::Idle }
        }

        fn render(&mut self) -> Option<u64> {
            self.log.lock().unwrap().push(format!("{}.render", self.name));
            for msg in std::mem::take(&mut self.received) {
                self.forward(msg, false);
            }
            None
        }
    }

    struct World {
        scheduler: FrameScheduler,
        requests: Arc<AtomicUsize>,
        log: Log,
    }

    impl World {
        fn new() -> Self {
            let requests = Arc::new(AtomicUsize::new(0));
            let counted = requests.clone();
            let request: TurnRequest = Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
            });
            Self { scheduler: FrameScheduler::new(request), requests, log: Log::default() }
        }

        fn add(&self, stage: u16) -> (u64, ChannelSender<Msg>, mpsc::Receiver<Msg>) {
            let (id, waker) = self.scheduler.register(LoopStage(stage));
            let (tx, rx) = channel(waker);
            (id, tx, rx)
        }

        fn start(&self, name: &'static str, id: u64, inbox: mpsc::Receiver<Msg>, rules: Vec<Rule>, changes: bool) {
            let log = self.log.clone();
            self.scheduler.start(id, Box::new(move || {
                Some(Box::new(Body { name, inbox, rules, received: Vec::new(), log, changes }) as Box<dyn LoopBody>)
            }));
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.log.lock().unwrap())
        }
    }

    fn rule(on: Msg, send: Msg, to: &ChannelSender<Msg>, in_handle: bool) -> Rule {
        Rule { on, send, to: to.clone(), in_handle }
    }

    #[test]
    fn a_frame_renders_models_before_views_and_commits_the_compositor_after_the_content_it_paired_with() {
        let world = World::new();
        let (content, content_tx, content_rx) = world.add(400);
        let (view, view_tx, view_rx) = world.add(200);
        let (model, model_tx, model_rx) = world.add(100);
        let (comp, comp_tx, comp_rx) = world.add(300);
        world.start("content", content, content_rx, vec![rule(Msg::Offer, Msg::Committed, &comp_tx, false)], true);
        world.start("comp", comp, comp_rx, vec![rule(Msg::Scene, Msg::Offer, &content_tx, false)], true);
        world.start(
            "view",
            view,
            view_rx,
            vec![rule(Msg::Input, Msg::Action, &model_tx, true), rule(Msg::Snapshot, Msg::Scene, &comp_tx, false)],
            true,
        );
        world.start("model", model, model_rx, vec![rule(Msg::Action, Msg::Snapshot, &view_tx, false)], true);
        assert!(world.scheduler.deliver());
        assert_eq!(world.scheduler.frame(10), None);
        assert_eq!(world.take(), ["model.render", "view.render", "comp.render", "content.render"]);

        view_tx.send(Msg::Input).unwrap();
        assert!(world.scheduler.deliver());
        assert_eq!(world.take(), ["view.handle", "model.handle"]);
        assert_eq!(world.scheduler.frame(20), None);
        assert_eq!(
            world.take(),
            [
                "model.render", "view.handle", "view.render", "comp.handle", "comp.render",
                "content.handle", "content.render", "comp.handle", "comp.render",
            ]
        );
        assert!(!world.scheduler.has_pending());
    }

    #[test]
    fn an_idle_body_stays_unscheduled_until_input_then_renders_once_and_a_later_idle_delivery_keeps_its_frame() {
        let world = World::new();
        let (view, view_tx, view_rx) = world.add(200);
        let (quiet, quiet_tx, quiet_rx) = world.add(300);
        world.start("view", view, view_rx, Vec::new(), true);
        world.start("quiet", quiet, quiet_rx, Vec::new(), false);
        assert!(world.scheduler.deliver());
        assert_eq!(world.scheduler.frame(10), None);
        world.take();
        let requests = world.requests.load(Ordering::Relaxed);

        assert!(!world.scheduler.has_pending());
        assert!(!world.scheduler.deliver());
        assert_eq!(world.scheduler.frame(20), None);
        assert!(world.take().is_empty());

        quiet_tx.send(Msg::Input).unwrap();
        assert!(!world.scheduler.deliver());
        assert_eq!(world.take(), ["quiet.handle"]);

        view_tx.send(Msg::Input).unwrap();
        assert!(world.scheduler.deliver());
        quiet_tx.send(Msg::Input).unwrap();
        assert!(world.scheduler.deliver());
        assert_eq!(world.take(), ["view.handle", "quiet.handle"]);
        assert_eq!(world.requests.load(Ordering::Relaxed), requests + 3);
        assert_eq!(world.scheduler.frame(30), None);
        assert_eq!(world.take(), ["view.render"]);
        assert_eq!(world.scheduler.frame(40), None);
        assert!(world.take().is_empty());
    }

    struct Ticker {
        log: Log,
        deadlines: VecDeque<Option<u64>>,
        handles_left: usize,
    }

    impl LoopBody for Ticker {
        fn handle(&mut self) -> Handled {
            self.log.lock().unwrap().push("ticker.handle".into());
            self.handles_left -= 1;
            if self.handles_left == 0 { Handled::Stop } else { Handled::Changed }
        }

        fn render(&mut self) -> Option<u64> {
            self.log.lock().unwrap().push("ticker.render".into());
            self.deadlines.pop_front().flatten()
        }
    }

    #[test]
    fn a_deadline_renders_once_due_run_again_waits_for_the_next_frame_and_a_stopped_body_leaves_with_its_exit_notices() {
        let world = World::new();
        let (id, waker) = world.scheduler.register(LoopStage(0));
        let log = world.log.clone();
        world.scheduler.start(id, Box::new(move || {
            Some(Box::new(Ticker { log, deadlines: [Some(50), crate::RUN_AGAIN, None].into(), handles_left: 2 }) as Box<dyn LoopBody>)
        }));
        assert_eq!(world.scheduler.frame(10), Some(50));
        assert_eq!(world.take(), ["ticker.render"]);
        assert_eq!(world.scheduler.frame(40), Some(50));
        assert!(world.take().is_empty());
        assert_eq!(world.scheduler.frame(50), crate::RUN_AGAIN);
        assert_eq!(world.scheduler.frame(60), None);
        assert_eq!(world.take(), ["ticker.render", "ticker.render"]);

        let exits = Arc::new(AtomicUsize::new(0));
        let notice = |exits: &Arc<AtomicUsize>| {
            let exits = exits.clone();
            Box::new(move || {
                exits.fetch_add(1, Ordering::Relaxed);
            }) as ExitNotice
        };
        world.scheduler.on_exit(id, notice(&exits));
        waker.wake();
        assert!(world.scheduler.deliver());
        assert_eq!(exits.load(Ordering::Relaxed), 0);
        waker.wake();
        assert!(!world.scheduler.deliver());
        assert_eq!(exits.load(Ordering::Relaxed), 1);
        world.scheduler.on_exit(id, notice(&exits));
        assert_eq!(exits.load(Ordering::Relaxed), 2);
        assert_eq!(world.take(), ["ticker.handle", "ticker.handle"]);
        waker.wake();
        assert!(!world.scheduler.has_pending());
        assert_eq!(world.scheduler.frame(70), None);
        assert!(world.take().is_empty());
    }
}
