use crate::platform::{Handled, LoopBody, LoopWaker};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::ops::ControlFlow;
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Demand {
    Animate,
    Work,
    WaitUntil(u64),
    Wait,
}

impl Demand {
    pub fn sooner(self, other: Self) -> Self {
        match (self, other) {
            (Self::Animate, _) | (_, Self::Animate) => Self::Animate,
            (Self::Work, _) | (_, Self::Work) => Self::Work,
            (Self::WaitUntil(a), Self::WaitUntil(b)) => Self::WaitUntil(a.min(b)),
            (Self::Wait, demand) | (demand, Self::Wait) => demand,
        }
    }
}

pub enum Route {
    Input,
    Queued,
    Shutdown,
}

pub enum Coalesce<K> {
    Barrier,
    Ordered,
    MergeUntilOrdered(K),
    MergeUntilBarrier(K),
    MergeAdjacent(K),
}

pub trait ModelMsg: Sized {
    type Key: Eq + Hash;

    fn route(&self) -> Route;
    fn coalesce(&self) -> Coalesce<Self::Key>;
    fn merge(&mut self, later: Self);
    fn splits_input_boundary(&self) -> bool {
        false
    }
}

pub fn coalesce<M: ModelMsg>(batch: Vec<M>) -> Vec<M> {
    if batch.len() <= 1 {
        return batch;
    }
    let mut out = Vec::with_capacity(batch.len());
    let mut ordered_slots = HashMap::new();
    let mut barrier_slots = HashMap::new();
    let mut adjacent_slot = HashMap::new();
    for msg in batch {
        let class = msg.coalesce();
        if !matches!(&class, Coalesce::MergeAdjacent(key) if adjacent_slot.contains_key(key)) {
            adjacent_slot.clear();
        }
        match class {
            Coalesce::MergeUntilOrdered(key) => {
                merge_or_push(&mut out, &mut ordered_slots, key, msg)
            }
            Coalesce::MergeUntilBarrier(key) => {
                merge_or_push(&mut out, &mut barrier_slots, key, msg)
            }
            Coalesce::MergeAdjacent(key) => {
                ordered_slots.clear();
                barrier_slots.clear();
                merge_or_push(&mut out, &mut adjacent_slot, key, msg)
            }
            Coalesce::Ordered => {
                ordered_slots.clear();
                out.push(msg);
            }
            Coalesce::Barrier => {
                ordered_slots.clear();
                barrier_slots.clear();
                out.push(msg);
            }
        }
    }
    out
}

fn merge_or_push<M: ModelMsg>(
    out: &mut Vec<M>,
    slots: &mut HashMap<M::Key, usize>,
    key: M::Key,
    msg: M,
) {
    match slots.entry(key) {
        Entry::Occupied(slot) => out[*slot.get()].merge(msg),
        Entry::Vacant(slot) => {
            slot.insert(out.len());
            out.push(msg);
        }
    }
}

pub struct Batch<M> {
    pub complete_until_ns: Option<u64>,
    pub before_input: Vec<M>,
    pub input: Vec<M>,
    pub queued: Vec<M>,
}

pub struct Inbox<M> {
    rx: mpsc::Receiver<M>,
    carried: VecDeque<M>,
    waker: Arc<dyn LoopWaker>,
}

impl<M> Inbox<M> {
    pub fn new(rx: mpsc::Receiver<M>, waker: Arc<dyn LoopWaker>) -> Self {
        Self { rx, carried: VecDeque::new(), waker }
    }

    pub fn try_recv(&self) -> Option<M> {
        self.rx.try_recv().ok()
    }

    pub fn next_pending(&mut self) -> Option<M> {
        self.carried.pop_front().or_else(|| self.rx.try_recv().ok())
    }

    pub fn carry(&mut self, msg: M) {
        self.carried.push_back(msg);
    }

    pub fn has_carried(&self) -> bool {
        !self.carried.is_empty()
    }

    pub fn wake(&self) {
        self.waker.wake();
    }
}

impl<M: ModelMsg> Inbox<M> {
    fn next_batch(&mut self, now_ns: u64) -> Option<Batch<M>> {
        let mut before_input = Vec::new();
        let mut input = Vec::new();
        let mut queued = Vec::new();
        let mut shutdown = false;
        let carried = std::mem::take(&mut self.carried);
        let mut stream = carried
            .into_iter()
            .chain(std::iter::from_fn(|| self.rx.try_recv().ok()));
        while let Some(msg) = stream.next() {
            if !queued.is_empty() && msg.splits_input_boundary() {
                if before_input.is_empty() && input.is_empty() {
                    before_input = coalesce(std::mem::take(&mut queued));
                } else {
                    self.carried.push_back(msg);
                    self.carried.extend(stream);
                    self.wake();
                    break;
                }
            }
            match msg.route() {
                Route::Input => input.push(msg),
                Route::Queued => queued.push(msg),
                Route::Shutdown => shutdown = true,
            }
        }
        if shutdown {
            let mut rest = VecDeque::with_capacity(
                before_input.len() + input.len() + queued.len() + self.carried.len(),
            );
            rest.extend(before_input);
            rest.extend(input);
            rest.extend(queued);
            rest.append(&mut self.carried);
            self.carried = rest;
            return None;
        }
        let complete_until_ns = self.carried.is_empty().then_some(now_ns);
        Some(Batch { complete_until_ns, before_input, input, queued: coalesce(queued) })
    }
}

pub struct NextWake {
    now_ns: u64,
    deadline_ns: Option<u64>,
}

impl NextWake {
    pub fn after(now_ns: u64) -> Self {
        Self {
            now_ns,
            deadline_ns: None,
        }
    }

    pub fn at(&mut self, deadline_ns: u64) {
        let deadline_ns = deadline_ns.max(self.now_ns.saturating_add(1));
        self.deadline_ns = Some(self.deadline_ns.map_or(deadline_ns, |d| d.min(deadline_ns)));
    }

    pub fn deadline_ns(&self) -> Option<u64> {
        self.deadline_ns
    }
}

pub trait ModelApp {
    type Msg: ModelMsg;

    fn handle(&mut self, batch: Batch<Self::Msg>, inbox: &mut Inbox<Self::Msg>) -> ControlFlow<()>;
    fn after_messages(&mut self);
    fn now_ns(&self) -> u64;
    fn period_ns(&self) -> u64;
    fn demand(&mut self, now_ns: u64, period_ns: u64) -> Demand;
    fn render(&mut self, now_ns: u64, period_ns: u64, demand: Demand, inbox: &mut Inbox<Self::Msg>);
    fn next_wake(&mut self, period_ns: u64) -> NextWake;
    fn shutdown(&mut self, inbox: &mut Inbox<Self::Msg>) -> Closing;
}

pub type Closing = ControlFlow<(), Option<u64>>;

pub struct ModelLoop<A: ModelApp> {
    app: A,
    inbox: Inbox<A::Msg>,
    closing: Option<Option<u64>>,
}

impl<A: ModelApp> ModelLoop<A> {
    pub fn new(app: A, inbox: Inbox<A::Msg>) -> Self {
        Self { app, inbox, closing: None }
    }

    pub fn app(&self) -> &A {
        &self.app
    }

    pub fn app_mut(&mut self) -> &mut A {
        &mut self.app
    }

    pub fn has_carried(&self) -> bool {
        self.closing.is_none() && self.inbox.has_carried()
    }
}

impl<A: ModelApp + 'static> LoopBody for ModelLoop<A> {
    fn handle(&mut self) -> Handled {
        if self.closing.is_none() {
            let flow = match self.inbox.next_batch(self.app.now_ns()) {
                Some(batch) => self.app.handle(batch, &mut self.inbox),
                None => ControlFlow::Break(()),
            };
            if flow.is_continue() {
                self.app.after_messages();
                return Handled::Changed;
            }
        }
        match self.app.shutdown(&mut self.inbox) {
            ControlFlow::Continue(deadline_ns) => {
                self.closing = Some(deadline_ns);
                Handled::Changed
            }
            ControlFlow::Break(()) => Handled::Stop,
        }
    }

    fn render(&mut self) -> Option<u64> {
        if let Some(deadline_ns) = self.closing {
            return deadline_ns;
        }
        let now_ns = self.app.now_ns();
        let period_ns = self.app.period_ns();
        let demand = self.app.demand(now_ns, period_ns);
        self.app.render(now_ns, period_ns, demand, &mut self.inbox);
        self.app.next_wake(period_ns).deadline_ns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Debug, PartialEq)]
    enum Toy {
        Stroke(u32),
        Slide { id: u8, value: u32 },
        Click(u32),
        Hover(u32),
        Fetch(Vec<u32>),
        Drag { id: u8, value: u32 },
        Resize(u32),
        Stop,
        Quit,
    }

    #[derive(PartialEq, Eq, Hash)]
    enum ToyKey {
        Slide(u8),
        Hover,
        Fetch,
        Drag(u8),
    }

    impl ModelMsg for Toy {
        type Key = ToyKey;

        fn route(&self) -> Route {
            match self {
                Toy::Stroke(_) => Route::Input,
                Toy::Quit => Route::Shutdown,
                _ => Route::Queued,
            }
        }

        fn coalesce(&self) -> Coalesce<ToyKey> {
            match self {
                Toy::Slide { id, .. } => Coalesce::MergeUntilOrdered(ToyKey::Slide(*id)),
                Toy::Click(_) => Coalesce::Ordered,
                Toy::Hover(_) => Coalesce::MergeUntilBarrier(ToyKey::Hover),
                Toy::Fetch(_) => Coalesce::MergeUntilBarrier(ToyKey::Fetch),
                Toy::Drag { id, .. } => Coalesce::MergeAdjacent(ToyKey::Drag(*id)),
                _ => Coalesce::Barrier,
            }
        }

        fn merge(&mut self, later: Self) {
            match (self, later) {
                (Toy::Fetch(ids), Toy::Fetch(more)) => ids.extend(more),
                (slot, later) => *slot = later,
            }
        }
    }

    #[test]
    fn coalesce_keeps_latest_continuous_values_and_preserves_barriers() {
        let out = coalesce(vec![
            Toy::Slide { id: 1, value: 10 },
            Toy::Hover(1),
            Toy::Slide { id: 2, value: 20 },
            Toy::Slide { id: 1, value: 11 },
            Toy::Fetch(vec![1]),
            Toy::Hover(2),
            Toy::Click(5),
            Toy::Slide { id: 1, value: 12 },
            Toy::Fetch(vec![2]),
            Toy::Hover(3),
            Toy::Resize(7),
            Toy::Hover(4),
            Toy::Fetch(vec![3]),
        ]);
        assert_eq!(
            out,
            vec![
                Toy::Slide { id: 1, value: 11 },
                Toy::Hover(3),
                Toy::Slide { id: 2, value: 20 },
                Toy::Fetch(vec![1, 2]),
                Toy::Click(5),
                Toy::Slide { id: 1, value: 12 },
                Toy::Resize(7),
                Toy::Hover(4),
                Toy::Fetch(vec![3]),
            ]
        );
    }

    #[test]
    fn coalesce_merges_adjacent_runs_only_and_bars_other_merges_across_them() {
        let out = coalesce(vec![
            Toy::Drag { id: 1, value: 1 },
            Toy::Drag { id: 1, value: 2 },
            Toy::Drag { id: 2, value: 3 },
            Toy::Drag { id: 1, value: 4 },
            Toy::Slide { id: 1, value: 10 },
            Toy::Hover(1),
            Toy::Drag { id: 1, value: 5 },
            Toy::Slide { id: 1, value: 11 },
            Toy::Hover(2),
            Toy::Drag { id: 1, value: 6 },
            Toy::Drag { id: 1, value: 7 },
            Toy::Click(8),
            Toy::Drag { id: 1, value: 9 },
        ]);
        assert_eq!(
            out,
            vec![
                Toy::Drag { id: 1, value: 2 },
                Toy::Drag { id: 2, value: 3 },
                Toy::Drag { id: 1, value: 4 },
                Toy::Slide { id: 1, value: 10 },
                Toy::Hover(1),
                Toy::Drag { id: 1, value: 5 },
                Toy::Slide { id: 1, value: 11 },
                Toy::Hover(2),
                Toy::Drag { id: 1, value: 7 },
                Toy::Click(8),
                Toy::Drag { id: 1, value: 9 },
            ]
        );
    }

    #[test]
    fn next_wake_keeps_the_soonest_deadline_and_clamps_due_ones_past_now() {
        assert_eq!(NextWake::after(1_000).deadline_ns(), None);

        let mut due = NextWake::after(1_000);
        due.at(1_000);
        assert_eq!(due.deadline_ns(), Some(1_001));
        due.at(400);
        assert_eq!(due.deadline_ns(), Some(1_001));

        let mut next = NextWake::after(1_000);
        next.at(3_000);
        next.at(2_000);
        assert_eq!(next.deadline_ns(), Some(2_000));
        next.at(900);
        assert_eq!(next.deadline_ns(), Some(1_001));
    }

    struct ScriptWaker {
        tx: Mutex<mpsc::Sender<Toy>>,
        script: Mutex<VecDeque<Vec<Toy>>>,
        waits: Mutex<Vec<Option<u64>>>,
    }

    impl LoopWaker for ScriptWaker {
        fn wake(&self) {}

        fn wait_until(&self, deadline_ns: Option<u64>) {
            self.waits.lock().unwrap().push(deadline_ns);
            let batch = self.script.lock().unwrap().pop_front();
            let tx = self.tx.lock().unwrap();
            for msg in batch.unwrap_or_else(|| vec![Toy::Quit]) {
                tx.send(msg).unwrap();
            }
        }
    }

    #[derive(Default)]
    struct ToyApp {
        now_ns: u64,
        handled: Vec<Vec<Toy>>,
        demands: Vec<Demand>,
        shutdowns: usize,
    }

    impl ModelApp for ToyApp {
        type Msg = Toy;

        fn handle(&mut self, batch: Batch<Toy>, inbox: &mut Inbox<Toy>) -> ControlFlow<()> {
            if batch.queued.contains(&Toy::Click(3)) {
                inbox.carry(Toy::Hover(7));
            }
            let stop = batch.queued.contains(&Toy::Stop);
            self.handled
                .push(batch.input.into_iter().chain(batch.queued).collect());
            if stop {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        }

        fn after_messages(&mut self) {
            self.now_ns += 1_000;
        }

        fn now_ns(&self) -> u64 {
            self.now_ns
        }

        fn period_ns(&self) -> u64 {
            8_000
        }

        fn demand(&mut self, _now_ns: u64, _period_ns: u64) -> Demand {
            if self.handled.last().is_some_and(|batch| !batch.is_empty()) {
                Demand::Work
            } else {
                Demand::Wait
            }
        }

        fn render(
            &mut self,
            _now_ns: u64,
            _period_ns: u64,
            demand: Demand,
            _inbox: &mut Inbox<Toy>,
        ) {
            self.demands.push(demand);
        }

        fn next_wake(&mut self, period_ns: u64) -> NextWake {
            let mut next = NextWake::after(self.now_ns);
            if self.demands.last() == Some(&Demand::Work) {
                next.at(self.now_ns + period_ns);
            }
            next
        }

        fn shutdown(&mut self, _inbox: &mut Inbox<Toy>) -> Closing {
            self.shutdowns += 1;
            if self.shutdowns == 1 { ControlFlow::Continue(Some(20_000)) } else { ControlFlow::Break(()) }
        }
    }

    #[test]
    fn run_handles_input_first_coalesces_carries_waits_without_spinning_and_closes_over_later_turns() {
        let (tx, rx) = mpsc::channel();
        let waker = Arc::new(ScriptWaker {
            tx: Mutex::new(tx),
            script: Mutex::new(VecDeque::from([
                vec![
                    Toy::Slide { id: 1, value: 1 },
                    Toy::Stroke(1),
                    Toy::Slide { id: 1, value: 2 },
                    Toy::Stroke(2),
                    Toy::Click(3),
                ],
                vec![Toy::Slide { id: 2, value: 5 }],
                vec![Toy::Click(8), Toy::Quit, Toy::Click(9)],
            ])),
            waits: Mutex::new(Vec::new()),
        });
        let mut body = ModelLoop::new(ToyApp::default(), Inbox::new(rx, waker.clone()));
        ctk_loop::run(&mut body, waker.as_ref());
        let app = body.app;

        assert_eq!(
            app.handled,
            vec![
                vec![],
                vec![
                    Toy::Stroke(1),
                    Toy::Stroke(2),
                    Toy::Slide { id: 1, value: 2 },
                    Toy::Click(3),
                ],
                vec![Toy::Hover(7), Toy::Slide { id: 2, value: 5 }],
            ]
        );
        assert_eq!(app.demands, vec![Demand::Wait, Demand::Work, Demand::Work]);
        assert_eq!(
            *waker.waits.lock().unwrap(),
            vec![None, Some(10_000), Some(11_000), Some(20_000)]
        );
        assert_eq!(app.shutdowns, 2);
    }

    struct Closer {
        drained: Arc<Mutex<Vec<Toy>>>,
        shutdowns: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ModelApp for Closer {
        type Msg = Toy;

        fn handle(&mut self, _: Batch<Toy>, _: &mut Inbox<Toy>) -> ControlFlow<()> {
            ControlFlow::Continue(())
        }
        fn after_messages(&mut self) {}
        fn now_ns(&self) -> u64 {
            0
        }
        fn period_ns(&self) -> u64 {
            0
        }
        fn demand(&mut self, _: u64, _: u64) -> Demand {
            Demand::Wait
        }
        fn render(&mut self, _: u64, _: u64, _: Demand, _: &mut Inbox<Toy>) {}
        fn next_wake(&mut self, _: u64) -> NextWake {
            NextWake::after(0)
        }
        fn shutdown(&mut self, inbox: &mut Inbox<Toy>) -> Closing {
            self.drained.lock().unwrap().extend(std::iter::from_fn(|| inbox.next_pending()));
            if self.shutdowns.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                ControlFlow::Continue(Some(20_000))
            } else {
                ControlFlow::Break(())
            }
        }
    }

    #[test]
    fn a_closing_model_keeps_its_batch_for_shutdown_and_times_out_on_a_frame_host_without_input() {
        use crate::platform::LoopStage;
        let scheduler = ctk_loop::FrameScheduler::new(Arc::new(|| {}));
        let (id, waker) = scheduler.register(LoopStage(0));
        let (tx, rx) = ctk_loop::channel(waker.clone());
        let (drained, shutdowns) = (Arc::new(Mutex::new(Vec::new())), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let app = Closer { drained: drained.clone(), shutdowns: shutdowns.clone() };
        scheduler.start(id, Box::new(move || Some(Box::new(ModelLoop::new(app, Inbox::new(rx, waker))) as Box<dyn LoopBody>)));
        assert_eq!(scheduler.frame(0), None);
        for msg in [Toy::Click(5), Toy::Quit, Toy::Stroke(6)] {
            tx.send(msg).unwrap();
        }
        assert!(scheduler.deliver());
        assert_eq!(*drained.lock().unwrap(), [Toy::Stroke(6), Toy::Click(5)]);
        assert_eq!(scheduler.frame(10), Some(20_000));
        assert_eq!(scheduler.frame(19_999), Some(20_000));
        assert_eq!(shutdowns.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(scheduler.frame(20_000), None);
        assert_eq!(shutdowns.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert!(!scheduler.has_pending());
        drop(tx);
    }

    #[test]
    fn run_ends_after_handling_a_whole_batch_the_app_breaks_on() {
        let (tx, rx) = mpsc::channel();
        for msg in [Toy::Click(1), Toy::Stop, Toy::Click(3)] {
            tx.send(msg).unwrap();
        }
        let waker = Arc::new(ScriptWaker {
            tx: Mutex::new(tx),
            script: Mutex::new(VecDeque::new()),
            waits: Mutex::new(Vec::new()),
        });
        let mut body = ModelLoop::new(ToyApp::default(), Inbox::new(rx, waker.clone()));
        ctk_loop::run(&mut body, waker.as_ref());
        let app = body.app;

        assert_eq!(
            app.handled,
            vec![vec![Toy::Click(1), Toy::Stop, Toy::Click(3)]]
        );
        assert!(app.demands.is_empty());
        assert_eq!(app.shutdowns, 2);
    }

    #[test]
    fn next_batch_splits_at_input_boundary_without_collapsing_across_it() {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum SplitMsg {
            Move(u32),
            Up(u32),
            Down(u32),
            Step(u32),
        }
        impl ModelMsg for SplitMsg {
            type Key = u8;
            fn route(&self) -> Route {
                match self {
                    Self::Down(_) => Route::Input,
                    _ => Route::Queued,
                }
            }
            fn coalesce(&self) -> Coalesce<u8> {
                match self {
                    Self::Move(_) => Coalesce::MergeUntilOrdered(1),
                    _ => Coalesce::Ordered,
                }
            }
            fn merge(&mut self, later: Self) {
                *self = later;
            }
            fn splits_input_boundary(&self) -> bool {
                matches!(self, Self::Down(_))
            }
        }
        let (tx, rx) = mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct CountWaker(Arc<std::sync::atomic::AtomicUsize>);
        impl LoopWaker for CountWaker {
            fn wake(&self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            fn wait_until(&self, _: Option<u64>) {}
        }
        let mut inbox = Inbox::new(rx, Arc::new(CountWaker(wakes.clone())));
        for msg in [
            SplitMsg::Move(1),
            SplitMsg::Move(2),
            SplitMsg::Up(3),
            SplitMsg::Down(4),
            SplitMsg::Step(5),
            SplitMsg::Move(6),
            SplitMsg::Down(7),
            SplitMsg::Move(8),
        ] {
            tx.send(msg).unwrap();
        }
        let first = inbox.next_batch(10).unwrap();
        assert_eq!(first.complete_until_ns, None, "input is left for the next batch");
        assert_eq!(first.before_input, vec![SplitMsg::Move(2), SplitMsg::Up(3)]);
        assert_eq!(first.input, vec![SplitMsg::Down(4)]);
        assert_eq!(first.queued, vec![SplitMsg::Step(5), SplitMsg::Move(6)]);
        assert!(inbox.has_carried());
        assert!(wakes.load(std::sync::atomic::Ordering::SeqCst) >= 1);

        let second = inbox.next_batch(20).unwrap();
        assert_eq!(second.complete_until_ns, Some(20));
        assert!(second.before_input.is_empty());
        assert_eq!(second.input, vec![SplitMsg::Down(7)]);
        assert_eq!(second.queued, vec![SplitMsg::Move(8)]);
        assert!(!inbox.has_carried());
    }

    #[test]
    fn next_batch_keeps_geometry_in_input_order_and_splits_queued_commands() {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum TraceMsg {
            Move(u32),
            Up(u32),
            Geometry(u32),
            Command(u32),
        }
        impl ModelMsg for TraceMsg {
            type Key = u8;
            fn route(&self) -> Route {
                match self {
                    Self::Move(_) | Self::Up(_) | Self::Geometry(_) => Route::Input,
                    Self::Command(_) => Route::Queued,
                }
            }
            fn coalesce(&self) -> Coalesce<u8> {
                Coalesce::Ordered
            }
            fn merge(&mut self, later: Self) {
                *self = later;
            }
            fn splits_input_boundary(&self) -> bool {
                matches!(self, Self::Geometry(_))
            }
        }
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let (tx, rx) = mpsc::channel();
        let mut inbox = Inbox::new(rx, Arc::new(NoopWaker));
        for msg in [TraceMsg::Move(1), TraceMsg::Geometry(2), TraceMsg::Move(3), TraceMsg::Up(4)] {
            tx.send(msg).unwrap();
        }
        let batch = inbox.next_batch(0).unwrap();
        assert!(batch.before_input.is_empty());
        assert_eq!(
            batch.input,
            vec![TraceMsg::Move(1), TraceMsg::Geometry(2), TraceMsg::Move(3), TraceMsg::Up(4)]
        );
        assert!(batch.queued.is_empty());
        assert!(!inbox.has_carried());

        for msg in [
            TraceMsg::Command(10),
            TraceMsg::Geometry(11),
            TraceMsg::Move(12),
            TraceMsg::Up(13),
        ] {
            tx.send(msg).unwrap();
        }
        let batch = inbox.next_batch(0).unwrap();
        assert_eq!(batch.before_input, vec![TraceMsg::Command(10)]);
        assert_eq!(batch.input, vec![TraceMsg::Geometry(11), TraceMsg::Move(12), TraceMsg::Up(13)]);
        assert!(batch.queued.is_empty());
        assert!(!inbox.has_carried());

        for msg in [
            TraceMsg::Move(20),
            TraceMsg::Command(21),
            TraceMsg::Geometry(22),
            TraceMsg::Move(23),
            TraceMsg::Up(24),
        ] {
            tx.send(msg).unwrap();
        }
        let first = inbox.next_batch(0).unwrap();
        assert!(first.before_input.is_empty());
        assert_eq!(first.input, vec![TraceMsg::Move(20)]);
        assert_eq!(first.queued, vec![TraceMsg::Command(21)]);
        assert!(inbox.has_carried());

        let second = inbox.next_batch(0).unwrap();
        assert!(second.before_input.is_empty());
        assert_eq!(second.input, vec![TraceMsg::Geometry(22), TraceMsg::Move(23), TraceMsg::Up(24)]);
        assert!(second.queued.is_empty());
        assert!(!inbox.has_carried());
    }
}
