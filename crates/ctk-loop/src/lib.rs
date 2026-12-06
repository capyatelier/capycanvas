use std::ops::ControlFlow;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub trait RuntimeClock: Send + Sync + 'static {
    fn now_ns(&self) -> u64;
}

impl RuntimeClock for fn() -> u64 {
    fn now_ns(&self) -> u64 {
        self()
    }
}

pub struct StdMonotonicClock;

impl RuntimeClock for StdMonotonicClock {
    fn now_ns(&self) -> u64 {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = *ORIGIN.get_or_init(Instant::now);
        origin
            .elapsed()
            .as_nanos()
            .min(u64::MAX as u128 - 1_000_000_000) as u64
            + 1_000_000_000
    }
}

pub trait LoopWaker: Send + Sync + 'static {
    fn wake(&self);
    fn wait_until(&self, deadline_ns: Option<u64>);
}

pub struct CondvarWaker {
    clock: Arc<dyn RuntimeClock>,
    signaled: Mutex<bool>,
    cv: Condvar,
}

impl CondvarWaker {
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self { clock, signaled: Mutex::new(false), cv: Condvar::new() }
    }
}

impl LoopWaker for CondvarWaker {
    fn wake(&self) {
        *self.signaled.lock().unwrap() = true;
        self.cv.notify_all();
    }

    fn wait_until(&self, deadline_ns: Option<u64>) {
        let mut signaled = self.signaled.lock().unwrap();
        while !*signaled {
            match deadline_ns {
                None => signaled = self.cv.wait(signaled).unwrap(),
                Some(deadline) => {
                    let now = self.clock.now_ns();
                    if now >= deadline {
                        break;
                    }
                    signaled = self.cv.wait_timeout(signaled, Duration::from_nanos(deadline - now)).unwrap().0;
                }
            }
        }
        *signaled = false;
    }
}

pub struct ChannelSender<T> {
    tx: mpsc::Sender<T>,
    waker: Arc<dyn LoopWaker>,
}

impl<T> Clone for ChannelSender<T> {
    fn clone(&self) -> Self {
        Self { tx: self.tx.clone(), waker: self.waker.clone() }
    }
}

impl<T> ChannelSender<T> {
    pub fn new(tx: mpsc::Sender<T>, waker: Arc<dyn LoopWaker>) -> Self {
        Self { tx, waker }
    }

    pub fn send(&self, msg: T) -> Result<(), mpsc::SendError<T>> {
        self.tx.send(msg)?;
        self.waker.wake();
        Ok(())
    }

    pub fn waker(&self) -> &Arc<dyn LoopWaker> {
        &self.waker
    }
}

pub fn channel<T>(waker: Arc<dyn LoopWaker>) -> (ChannelSender<T>, mpsc::Receiver<T>) {
    let (tx, rx) = mpsc::channel();
    (ChannelSender::new(tx, waker), rx)
}

pub trait ShellJoin: Send + 'static {
    fn join(self: Box<Self>);
}

impl ShellJoin for JoinHandle<()> {
    fn join(self: Box<Self>) {
        let _ = (*self).join();
    }
}

pub trait LoopBody: 'static {
    fn handle(&mut self) -> ControlFlow<()>;
    fn render(&mut self) -> Option<u64>;
}

pub const RUN_AGAIN: Option<u64> = Some(0);

pub type LoopStart = Box<dyn FnOnce() -> Option<Box<dyn LoopBody>> + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoopRole {
    Ui,
    Owner,
    Compositor,
    Canvas,
}

pub trait LoopHost: Send + Sync + 'static {
    fn waker(&self, clock: Arc<dyn RuntimeClock>) -> Arc<dyn LoopWaker>;
    fn start(&self, role: LoopRole, start: LoopStart, waker: Arc<dyn LoopWaker>) -> Result<Box<dyn ShellJoin>, String>;
}

pub fn run(body: &mut dyn LoopBody, waker: &dyn LoopWaker) {
    while body.handle().is_continue() {
        match body.render() {
            RUN_AGAIN => {}
            deadline_ns => waker.wait_until(deadline_ns),
        }
    }
}

pub struct ThreadLoopHost;

impl LoopHost for ThreadLoopHost {
    fn waker(&self, clock: Arc<dyn RuntimeClock>) -> Arc<dyn LoopWaker> {
        Arc::new(CondvarWaker::new(clock))
    }

    fn start(&self, role: LoopRole, start: LoopStart, waker: Arc<dyn LoopWaker>) -> Result<Box<dyn ShellJoin>, String> {
        let name = match role {
            LoopRole::Ui => "ctk-ui",
            LoopRole::Owner => "ctk-owner",
            LoopRole::Compositor => "ctk-comp",
            LoopRole::Canvas => "canvas-gpu",
        };
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if let Some(mut body) = start() {
                    run(body.as_mut(), waker.as_ref());
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Box::new(thread))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Counter {
        inbox: mpsc::Receiver<u32>,
        seen: mpsc::Sender<(String, u32)>,
        renders: u32,
    }

    impl LoopBody for Counter {
        fn handle(&mut self) -> ControlFlow<()> {
            match self.inbox.try_iter().find(|value| *value == 0) {
                Some(_) => ControlFlow::Break(()),
                None => ControlFlow::Continue(()),
            }
        }

        fn render(&mut self) -> Option<u64> {
            self.renders += 1;
            let name = std::thread::current().name().unwrap_or_default().to_owned();
            self.seen.send((name, self.renders)).unwrap();
            (self.renders == 1).then_some(0)
        }
    }

    #[test]
    fn thread_host_runs_a_body_on_its_own_thread_until_it_breaks_waking_on_sends_and_due_deadlines() {
        let host = ThreadLoopHost;
        let waker = host.waker(Arc::new(StdMonotonicClock));
        let (tx, inbox) = channel(waker.clone());
        let (seen, renders) = mpsc::channel();
        let join = host
            .start(LoopRole::Canvas, Box::new(move || Some(Box::new(Counter { inbox, seen, renders: 0 }) as Box<dyn LoopBody>)), waker)
            .unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(renders.recv_timeout(wait).unwrap(), ("canvas-gpu".to_owned(), 1));
        assert_eq!(renders.recv_timeout(wait).unwrap().1, 2);
        assert!(renders.recv_timeout(Duration::from_millis(50)).is_err());
        tx.send(7).unwrap();
        assert_eq!(renders.recv_timeout(wait).unwrap().1, 3);
        tx.send(0).unwrap();
        join.join();
        assert!(renders.try_recv().is_err());
    }
}
