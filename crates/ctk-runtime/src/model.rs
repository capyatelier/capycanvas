use crate::platform::LoopWaker;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::ops::ControlFlow;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Demand {
    Animate,
    Work,
    WaitUntil(Instant),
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
    pub input: Vec<M>,
    pub queued: Vec<M>,
}

pub struct Inbox<M> {
    rx: mpsc::Receiver<M>,
    carried: VecDeque<M>,
    waker: Option<Arc<dyn LoopWaker>>,
}

impl<M> Inbox<M> {
    pub fn new(rx: mpsc::Receiver<M>, waker: Arc<dyn LoopWaker>) -> Self {
        Self {
            waker: Some(waker),
            ..Self::blocking(rx)
        }
    }

    pub(crate) fn blocking(rx: mpsc::Receiver<M>) -> Self {
        Self {
            rx,
            carried: VecDeque::new(),
            waker: None,
        }
    }

    pub fn try_recv(&self) -> Option<M> {
        self.rx.try_recv().ok()
    }

    pub fn carry(&mut self, msg: M) {
        self.carried.push_back(msg);
    }

    pub fn has_carried(&self) -> bool {
        !self.carried.is_empty()
    }

    pub fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }
}

impl<M: ModelMsg> Inbox<M> {
    fn next_batch(&mut self, wait: Option<Duration>) -> Option<(Batch<M>, bool)> {
        let mut timed_out = false;
        let first = match self.waker {
            None if self.carried.is_empty() => match wait {
                None => Some(self.rx.recv().ok()?),
                Some(timeout) if timeout.is_zero() => match self.rx.try_recv() {
                    Ok(msg) => Some(msg),
                    Err(mpsc::TryRecvError::Empty) => {
                        timed_out = true;
                        None
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return None,
                },
                Some(timeout) => match self.rx.recv_timeout(timeout) {
                    Ok(msg) => Some(msg),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        timed_out = true;
                        None
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                },
            },
            _ => None,
        };
        let mut input = Vec::new();
        let mut queued = Vec::new();
        let mut shutdown = false;
        let carried = std::mem::take(&mut self.carried);
        for msg in carried
            .into_iter()
            .chain(first)
            .chain(std::iter::from_fn(|| self.rx.try_recv().ok()))
        {
            match msg.route() {
                Route::Input => input.push(msg),
                Route::Queued => queued.push(msg),
                Route::Shutdown => shutdown = true,
            }
        }
        (!shutdown).then(|| {
            (
                Batch {
                    input,
                    queued: coalesce(queued),
                },
                timed_out,
            )
        })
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
        if deadline_ns > self.now_ns {
            self.deadline_ns = Some(self.deadline_ns.map_or(deadline_ns, |d| d.min(deadline_ns)));
        }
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
    fn on_wait_timeout(&mut self, _deadline_ns: u64) {}
    fn shutdown(&mut self, inbox: &mut Inbox<Self::Msg>);
}

pub fn run<A: ModelApp>(app: &mut A, mut inbox: Inbox<A::Msg>) {
    let mut wait: Option<(u64, Duration)> = None;
    while let Some((batch, timed_out)) = inbox.next_batch(wait.map(|(_, d)| d)) {
        let prev_deadline = wait.take().map(|(deadline, _)| deadline);
        if timed_out && let Some(deadline_ns) = prev_deadline {
            app.on_wait_timeout(deadline_ns);
        }
        if app.handle(batch, &mut inbox).is_break() {
            break;
        }
        app.after_messages();
        let now_ns = app.now_ns();
        let period_ns = app.period_ns();
        let demand = app.demand(now_ns, period_ns);
        app.render(now_ns, period_ns, demand, &mut inbox);
        let next = app.next_wake(period_ns);
        if let Some(waker) = &inbox.waker {
            waker.wait_until(next.deadline_ns());
        } else {
            wait = next.deadline_ns().map(|deadline_ns| {
                (deadline_ns, Duration::from_nanos(deadline_ns.saturating_sub(app.now_ns())))
            });
        }
    }
    app.shutdown(&mut inbox);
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
    fn next_wake_keeps_the_soonest_future_deadline_and_never_a_due_one() {
        let mut idle = NextWake::after(1_000);
        idle.at(1_000);
        idle.at(400);
        assert_eq!(idle.deadline_ns(), None);

        let mut next = NextWake::after(1_000);
        next.at(3_000);
        next.at(900);
        next.at(2_000);
        assert_eq!(next.deadline_ns(), Some(2_000));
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
        shut_down: bool,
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
            next.at(self.now_ns);
            if self.demands.last() == Some(&Demand::Work) {
                next.at(self.now_ns + period_ns);
            }
            next
        }

        fn shutdown(&mut self, _inbox: &mut Inbox<Toy>) {
            self.shut_down = true;
        }
    }

    #[test]
    fn run_handles_input_first_coalesces_carries_waits_without_spinning_and_shuts_down() {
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
        let mut app = ToyApp::default();
        run(&mut app, Inbox::new(rx, waker.clone()));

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
            vec![None, Some(10_000), Some(11_000)]
        );
        assert!(app.shut_down);
    }

    #[test]
    fn blocking_run_waits_on_its_channel_runs_carried_work_and_ends_when_it_closes() {
        let (tx, rx) = mpsc::channel();
        for msg in [
            Toy::Slide { id: 1, value: 1 },
            Toy::Stroke(2),
            Toy::Slide { id: 1, value: 2 },
            Toy::Click(3),
        ] {
            tx.send(msg).unwrap();
        }
        drop(tx);
        let mut app = ToyApp::default();
        run(&mut app, Inbox::blocking(rx));

        assert_eq!(
            app.handled,
            vec![
                vec![
                    Toy::Stroke(2),
                    Toy::Slide { id: 1, value: 2 },
                    Toy::Click(3)
                ],
                vec![Toy::Hover(7)],
            ]
        );
        assert_eq!(app.demands, vec![Demand::Work, Demand::Work]);
        assert!(app.shut_down);
    }

    #[test]
    fn run_ends_after_handling_a_whole_batch_the_app_breaks_on() {
        let (tx, rx) = mpsc::channel();
        for msg in [Toy::Click(1), Toy::Stop, Toy::Click(3)] {
            tx.send(msg).unwrap();
        }
        drop(tx);
        let mut app = ToyApp::default();
        run(&mut app, Inbox::blocking(rx));

        assert_eq!(
            app.handled,
            vec![vec![Toy::Click(1), Toy::Stop, Toy::Click(3)]]
        );
        assert!(app.demands.is_empty());
        assert!(app.shut_down);
    }
}
