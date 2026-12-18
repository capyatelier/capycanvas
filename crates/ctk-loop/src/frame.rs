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
    due: bool,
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
        self.body.is_some() && self.handles < HANDLES_PER_TURN && (self.due || self.woken.load(Ordering::Acquire))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Animation,
    Task,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextTurn {
    Frame,
    Timer(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Post,
    Frame(FrameKind),
    Timer(u64),
    CancelTimer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    #[default]
    Idle,
    Posted,
    Owed,
}

pub struct FrameRequests {
    visible: bool,
    pending: Option<FrameKind>,
    delivery: Delivery,
    timer: Option<u64>,
}

impl Default for FrameRequests {
    fn default() -> Self {
        Self { visible: true, pending: None, delivery: Delivery::Idle, timer: None }
    }
}

impl FrameRequests {
    pub fn wake(&mut self) -> Option<Trigger> {
        match self.delivery {
            Delivery::Idle => {
                self.delivery = Delivery::Posted;
                Some(Trigger::Post)
            }
            Delivery::Posted => None,
            Delivery::Owed => self.request().map(Trigger::Frame),
        }
    }

    pub fn begin_turn(&mut self) -> Delivery {
        std::mem::replace(&mut self.delivery, Delivery::Posted)
    }

    pub fn end_turn(&mut self, before: Delivery, pending: bool) -> Option<Trigger> {
        self.delivery = if before == Delivery::Posted { Delivery::Posted } else { Delivery::Idle };
        if pending { self.wake() } else { None }
    }

    pub fn post_failed(&mut self) -> Option<Trigger> {
        self.delivery = Delivery::Owed;
        self.request().map(Trigger::Frame)
    }

    pub fn frame_failed(&mut self, kind: FrameKind) -> Option<Trigger> {
        self.pending = None;
        (kind == FrameKind::Animation).then(|| {
            self.pending = Some(FrameKind::Task);
            Trigger::Frame(FrameKind::Task)
        })
    }

    pub fn timer_fired(&mut self) {
        self.timer = None;
    }

    pub fn timer_failed(&mut self) -> Option<Trigger> {
        self.timer = None;
        self.request().map(Trigger::Frame)
    }

    pub fn arm(&mut self, next: Option<u64>, due_by_ns: u64, period_ns: u64) -> Vec<Trigger> {
        let wanted = next.map(|deadline| self.next_turn(deadline, due_by_ns, period_ns));
        let timer = match wanted { Some(NextTurn::Timer(at)) => Some(at), None => self.timer, Some(NextTurn::Frame) => None };
        let mut triggers = Vec::new();
        if self.timer != timer {
            if self.timer.take().is_some() { triggers.push(Trigger::CancelTimer); }
            if let Some(at) = timer {
                self.timer = Some(at);
                triggers.push(Trigger::Timer(at));
            }
        }
        if wanted == Some(NextTurn::Frame) { triggers.extend(self.request().map(Trigger::Frame)); }
        triggers
    }

    pub fn request(&mut self) -> Option<FrameKind> {
        if self.pending.is_some() {
            return None;
        }
        let kind = if self.visible { FrameKind::Animation } else { FrameKind::Task };
        self.pending = Some(kind);
        Some(kind)
    }

    pub fn settle(&mut self) {
        self.pending = None;
    }

    pub fn set_visible(&mut self, visible: bool) -> Option<(FrameKind, FrameKind)> {
        if std::mem::replace(&mut self.visible, visible) == visible {
            return None;
        }
        let cancelled = self.pending.take()?;
        self.request().map(|scheduled| (cancelled, scheduled))
    }

    pub fn due_by(&self, frame_ns: u64, period_ns: u64) -> u64 {
        frame_ns.saturating_add(self.lead_ns(period_ns))
    }

    pub fn next_turn(&self, deadline_ns: u64, due_by_ns: u64, period_ns: u64) -> NextTurn {
        let lead = self.lead_ns(period_ns);
        if deadline_ns <= due_by_ns.saturating_add(lead) {
            NextTurn::Frame
        } else {
            NextTurn::Timer(deadline_ns - lead)
        }
    }

    fn lead_ns(&self, period_ns: u64) -> u64 {
        if self.visible { period_ns } else { 0 }
    }
}

pub struct FramePeriod {
    last_ns: u64,
    period_ns: u64,
}

impl FramePeriod {
    pub const fn new(period_ns: u64) -> Self {
        Self { last_ns: 0, period_ns }
    }

    pub fn observe(&mut self, time_ns: u64) -> u64 {
        let last = std::mem::replace(&mut self.last_ns, time_ns);
        let delta = time_ns.saturating_sub(last);
        if last != 0 && (4_000_000..=50_000_000).contains(&delta) {
            self.period_ns = (self.period_ns * 7 + delta) / 8;
        }
        self.period_ns
    }

    pub fn period_ns(&self) -> u64 {
        self.period_ns
    }

    pub fn restart(&mut self) {
        self.last_ns = 0;
    }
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
            due: false,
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
        self.handle_turn(None)
    }

    pub fn handle_due(&self, due_by_ns: u64) -> bool {
        self.handle_turn(Some(due_by_ns))
    }

    fn handle_turn(&self, due_by_ns: Option<u64>) -> bool {
        self.begin_turn(due_by_ns);
        while let Some((index, step)) = self.next_step(None) {
            self.run(index, step);
        }
        self.entries.borrow().iter().any(|entry| entry.dirty)
    }

    pub fn frame(&self, now_ns: u64) -> Option<u64> {
        self.begin_turn(Some(now_ns));
        while let Some((index, step)) = self.next_step(Some(now_ns)) {
            self.run(index, step);
        }
        self.entries
            .borrow()
            .iter()
            .filter_map(|entry| if entry.dirty { crate::RUN_AGAIN } else { entry.deadline_ns })
            .min()
    }

    fn begin_turn(&self, frame_ns: Option<u64>) {
        for entry in self.entries.borrow_mut().iter_mut() {
            entry.handles = 0;
            entry.renders = 0;
            entry.due = frame_ns.zip(entry.deadline_ns).is_some_and(|(now_ns, deadline_ns)| deadline_ns <= now_ns);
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
                    if std::mem::take(&mut entry.due) {
                        entry.deadline_ns = None;
                        entry.dirty = true;
                    }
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
    use std::sync::atomic::AtomicBool;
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
        stop: Arc<AtomicBool>,
    }

    impl LoopBody for Ticker {
        fn handle(&mut self) -> Handled {
            self.log.lock().unwrap().push("ticker.handle".into());
            if self.stop.load(Ordering::Acquire) { Handled::Stop } else { Handled::Idle }
        }

        fn render(&mut self) -> Option<u64> {
            self.log.lock().unwrap().push("ticker.render".into());
            self.deadlines.pop_front().flatten()
        }
    }

    fn ticker(world: &World, deadlines: impl Into<VecDeque<Option<u64>>>) -> (u64, Arc<dyn LoopWaker>, Arc<AtomicBool>) {
        let (id, waker) = world.scheduler.register(LoopStage(0));
        let (log, stop, deadlines) = (world.log.clone(), Arc::new(AtomicBool::new(false)), deadlines.into());
        let body_stop = stop.clone();
        world.scheduler.start(id, Box::new(move || Some(Box::new(Ticker { log, deadlines, stop: body_stop }) as Box<dyn LoopBody>)));
        (id, waker, stop)
    }

    fn exit_counter(exits: &Arc<AtomicUsize>) -> ExitNotice {
        let exits = exits.clone();
        Box::new(move || {
            exits.fetch_add(1, Ordering::Relaxed);
        })
    }

    #[test]
    fn a_due_deadline_is_handled_once_before_its_render_and_run_again_waits_for_the_next_frame() {
        let world = World::new();
        let _ticker = ticker(&world, [Some(50), crate::RUN_AGAIN, None]);
        assert_eq!(world.scheduler.frame(10), Some(50));
        assert_eq!(world.take(), ["ticker.render"]);
        assert_eq!(world.scheduler.frame(40), Some(50));
        assert!(world.take().is_empty());
        assert_eq!(world.scheduler.frame(50), crate::RUN_AGAIN);
        assert_eq!(world.take(), ["ticker.handle", "ticker.render"]);
        assert_eq!(world.scheduler.frame(60), None);
        assert_eq!(world.take(), ["ticker.handle", "ticker.render"]);
        assert_eq!(world.scheduler.frame(70), None);
        assert!(world.take().is_empty());
    }

    #[test]
    fn a_timer_deadline_never_renders_while_visible_and_its_due_handle_damage_renders_in_the_next_animation_frame() {
        let world = World::new();
        let mut requests = FrameRequests::default();
        let period = 100;
        let _ticker = ticker(&world, [Some(1_150), Some(1_450), None]);
        assert_eq!(world.scheduler.frame(requests.due_by(1_000, period)), Some(1_150));
        assert_eq!(world.take(), ["ticker.render"]);
        assert_eq!(requests.next_turn(1_150, requests.due_by(1_000, period), period), NextTurn::Frame);
        assert_eq!(world.scheduler.frame(requests.due_by(1_100, period)), Some(1_450));
        assert_eq!(world.take(), ["ticker.handle", "ticker.render"]);
        assert_eq!(requests.next_turn(1_450, requests.due_by(1_100, period), period), NextTurn::Timer(1_350));
        assert!(world.scheduler.handle_due(requests.due_by(1_350, period)));
        assert_eq!(world.take(), ["ticker.handle"]);
        assert_eq!(requests.request(), Some(FrameKind::Animation));
        requests.settle();
        assert_eq!(world.scheduler.frame(requests.due_by(1_400, period)), None);
        assert_eq!(world.take(), ["ticker.render"]);
    }

    #[test]
    fn a_stopped_body_leaves_with_its_exit_notices_and_later_notices_run_at_once() {
        let world = World::new();
        let (id, waker, stop) = ticker(&world, [None]);
        assert_eq!(world.scheduler.frame(10), None);
        let exits = Arc::new(AtomicUsize::new(0));
        world.scheduler.on_exit(id, exit_counter(&exits));
        waker.wake();
        assert!(!world.scheduler.deliver());
        assert_eq!(exits.load(Ordering::Relaxed), 0);
        stop.store(true, Ordering::Release);
        waker.wake();
        assert!(!world.scheduler.deliver());
        assert_eq!(exits.load(Ordering::Relaxed), 1);
        world.scheduler.on_exit(id, exit_counter(&exits));
        assert_eq!(exits.load(Ordering::Relaxed), 2);
        waker.wake();
        assert!(!world.scheduler.has_pending());
    }

    thread_local! {
        static TEARDOWN: FrameScheduler = FrameScheduler::new(Arc::new(|| {}));
    }

    struct ScheduledExit(u64);

    impl crate::ShellJoin for ScheduledExit {
        fn join(self: Box<Self>) {}

        fn on_exit(self: Box<Self>, done: ExitNotice) {
            TEARDOWN.with(|scheduler| scheduler.on_exit(self.0, done));
        }
    }

    #[test]
    fn a_teardown_runs_each_step_after_the_previous_loop_exits_and_releases_last() {
        let log = Log::default();
        let loops: Vec<_> = (0..2).map(|_| TEARDOWN.with(|scheduler| {
            let (id, waker) = scheduler.register(LoopStage(0));
            let (log, stop) = (log.clone(), Arc::new(AtomicBool::new(false)));
            let body_stop = stop.clone();
            scheduler.start(id, Box::new(move || Some(Box::new(Ticker { log, deadlines: VecDeque::new(), stop: body_stop }) as Box<dyn LoopBody>)));
            (id, waker, stop)
        })).collect();
        TEARDOWN.with(FrameScheduler::deliver);
        let order = Log::default();
        let step = |name: &'static str| {
            let order = order.clone();
            move || order.lock().unwrap().push(name.into())
        };
        let join = |index: usize| Some(Box::new(ScheduledExit(loops[index].0)) as Box<dyn crate::ShellJoin>);
        crate::Teardown::default().then(step("signal")).after(join(0)).then(step("close shell")).after(join(1))
            .then(step("release gpu")).start(Box::new(step("done")));
        assert_eq!(*order.lock().unwrap(), ["signal"]);
        for (index, expected) in [(0, vec!["signal", "close shell"]), (1, vec!["signal", "close shell", "release gpu", "done"])] {
            loops[index].2.store(true, Ordering::Release);
            loops[index].1.wake();
            TEARDOWN.with(FrameScheduler::deliver);
            assert_eq!(*order.lock().unwrap(), expected);
        }
    }

    #[test]
    fn test_4_web_frame_period_follows_animation_frame_gaps_ignores_stalls_and_restarts_after_hiding() {
        let mut period = FramePeriod::new(16_666_667);
        assert_eq!(period.observe(1_000_000_000), 16_666_667);
        assert_eq!(period.observe(1_008_333_333), 15_625_000);
        assert_eq!(period.observe(1_208_333_333), 15_625_000);
        assert_eq!(period.observe(1_210_333_333), 15_625_000);
        period.restart();
        assert_eq!(period.observe(1_500_000_000), 15_625_000);
        assert_eq!(period.observe(1_508_333_333), 14_713_541);
        assert_eq!(period.period_ns(), 14_713_541);
    }

    #[test]
    fn t2_wakes_inside_and_after_a_callback_settle_to_one_delivery() {
        let mut requests = FrameRequests::default();
        assert_eq!(requests.wake(), Some(Trigger::Post));
        assert_eq!(requests.wake(), None, "a second wake joins the posted delivery");
        assert_eq!(requests.wake(), None, "a wake from inside the delivery callback joins it too");
        assert_eq!(requests.end_turn(Delivery::Idle, true), Some(Trigger::Post), "work left after the callback posts exactly one delivery");
        assert_eq!(requests.end_turn(Delivery::Idle, false), None, "an idle callback posts nothing");
        let posted = requests.begin_turn();
        assert_eq!(requests.wake(), None, "a frame callback holds its own wakes");
        assert_eq!(requests.end_turn(posted, true), Some(Trigger::Post), "and posts once when it ends with work");
        let posted = requests.begin_turn();
        assert_eq!(requests.end_turn(posted, true), None, "a delivery still posted from before the callback carries the work");
    }

    #[test]
    fn t2_a_failed_post_or_frame_registration_falls_back_to_a_trigger_that_still_runs_the_turn() {
        let mut requests = FrameRequests::default();
        assert_eq!(requests.wake(), Some(Trigger::Post));
        assert_eq!(requests.post_failed(), Some(Trigger::Frame(FrameKind::Animation)), "a lost post owes its delivery to a frame");
        assert_eq!(requests.wake(), None, "a wake while the delivery is owed joins that frame");
        assert_eq!(requests.frame_failed(FrameKind::Animation), Some(Trigger::Frame(FrameKind::Task)), "a refused animation frame becomes a task");
        assert_eq!(requests.frame_failed(FrameKind::Task), None);
        assert_eq!(requests.wake(), Some(Trigger::Frame(FrameKind::Animation)), "a frame refused twice leaves the owed delivery to the next wake's frame");
        requests.settle();
        let before = requests.begin_turn();
        assert_eq!(before, Delivery::Owed, "that frame owes the delivery");
        assert_eq!(requests.end_turn(before, false), None);
        assert_eq!(requests.wake(), Some(Trigger::Post), "and once it delivers, the next wake posts again");
        assert_eq!(requests.arm(Some(10_000), 1_000, 100), vec![Trigger::Timer(9_900)]);
        assert_eq!(requests.timer_failed(), Some(Trigger::Frame(FrameKind::Animation)), "a refused timer runs the turn in a frame instead");
    }

    #[test]
    fn t2_a_job_whose_posts_all_fail_runs_in_the_fallback_frame_and_the_frames_stop() {
        let mut requests = FrameRequests::default();
        let mut jobs = 1;
        let mut trigger = requests.wake();
        for _ in 0..64 {
            trigger = match trigger {
                Some(Trigger::Post) => requests.post_failed(),
                Some(Trigger::Frame(_)) => {
                    requests.settle();
                    let before = requests.begin_turn();
                    if before == Delivery::Owed { jobs = 0; }
                    requests.end_turn(before, jobs > 0)
                }
                None => break,
                Some(other) => panic!("no timer is armed, so {other:?} is not expected"),
            };
        }
        assert_eq!((jobs, trigger), (0, None), "the frame a failed post falls back to runs the job, and no further frame follows");
    }

    #[test]
    fn t2_a_timer_is_armed_once_for_the_current_deadline_and_replaced_when_it_moves() {
        let mut requests = FrameRequests::default();
        assert_eq!(requests.arm(Some(10_000), 1_000, 100), vec![Trigger::Timer(9_900)]);
        assert_eq!(requests.arm(Some(10_000), 1_100, 100), Vec::new(), "the same deadline keeps its armed timer");
        assert_eq!(requests.arm(Some(20_000), 1_200, 100), vec![Trigger::CancelTimer, Trigger::Timer(19_900)], "a moved deadline replaces the timer");
        assert_eq!(requests.arm(None, 1_300, 100), Vec::new(), "an idle turn keeps the armed timer: at worst one surplus wake, never a lost one");
        assert_eq!(requests.arm(Some(30_000), 1_500, 100), vec![Trigger::CancelTimer, Trigger::Timer(29_900)], "the next deadline replaces it");
        assert_eq!(requests.arm(Some(1_650), 1_600, 100), vec![Trigger::CancelTimer, Trigger::Frame(FrameKind::Animation)],
            "a deadline within the next frame cancels the timer and asks for the frame");
        assert_eq!(requests.arm(Some(1_650), 1_600, 100), Vec::new(), "the pending frame is not requested twice");
        requests.settle();
        assert_eq!(requests.arm(Some(40_000), 1_700, 100), vec![Trigger::Timer(39_900)]);
        requests.timer_fired();
        assert_eq!(requests.arm(Some(40_000), 39_900, 100), vec![Trigger::Frame(FrameKind::Animation)], "a fired timer is not cancelled again");
    }

    #[test]
    fn hiding_replaces_a_pending_animation_frame_with_a_task_and_showing_swaps_it_back() {
        let mut requests = FrameRequests::default();
        assert_eq!(requests.request(), Some(FrameKind::Animation));
        assert_eq!(requests.request(), None);
        assert_eq!(requests.set_visible(false), Some((FrameKind::Animation, FrameKind::Task)));
        assert_eq!(requests.set_visible(false), None);
        requests.settle();
        assert_eq!(requests.request(), Some(FrameKind::Task));
        assert_eq!(requests.set_visible(true), Some((FrameKind::Task, FrameKind::Animation)));
        requests.settle();
        assert_eq!(requests.set_visible(false), None);
        assert_eq!(requests.request(), Some(FrameKind::Task));
    }

    #[test]
    fn hidden_timed_deadlines_arm_a_timer_while_immediate_work_arms_a_task() {
        let mut requests = FrameRequests::default();
        let period = 16_666_667;
        let now = 1_000_000_000;
        assert_eq!(requests.set_visible(false), None);
        let due_by = requests.due_by(now, period);
        assert_eq!(due_by, now);
        assert_eq!(requests.next_turn(now + period, due_by, period), NextTurn::Timer(now + period));
        assert_eq!(requests.arm(Some(now + period), due_by, period), vec![Trigger::Timer(now + period)]);
        assert_eq!(requests.arm(crate::RUN_AGAIN, due_by, period), vec![Trigger::CancelTimer, Trigger::Frame(FrameKind::Task)]);
        requests.settle();
        assert_eq!(requests.set_visible(true), None);
        let visible_due = requests.due_by(now, period);
        assert_eq!(requests.arm(Some(now + 1), visible_due, period), vec![Trigger::Frame(FrameKind::Animation)]);
    }
}
