#[test]
fn frame_barrier_resolves_when_completed_and_fails_when_retired() {
    let value = Arc::new(BarrierSlot::default());
    let request = BarrierRequest { value: value.clone() };
    request.value.complete(Ok(()));
    drop(request);
    pollster::block_on(FrameBarrier(value).resolve()).unwrap();

    let value = Arc::new(BarrierSlot::default());
    drop(BarrierRequest { value: value.clone() });
    assert!(pollster::block_on(FrameBarrier(value).resolve()).is_err());
}

use super::*;
use crate::composed::{ComposedDamage, PresentLayer};
use crate::surface::OutputScale;

struct InvalidateOnWake(Arc<FrameReport>, AtomicU64);
impl WakeHost for InvalidateOnWake {
    fn wake_canvas(&self) {
        let attempt = self.1.swap(0, Ordering::AcqRel);
        if attempt != 0 { self.0.invalidated_live_attempt.fetch_max(attempt, Ordering::AcqRel); }
    }
    fn chrome_ready(&self, _: u64) {}
    fn brush_stamp(&self, _: u64) {}
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
}

pub(super) struct NoopWake;
impl WakeHost for NoopWake {
    fn wake_canvas(&self) {}
    fn chrome_ready(&self, _: u64) {}
    fn brush_stamp(&self, _: u64) {}
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
}

struct ChannelWake(mpsc::Sender<Box<dyn FnOnce() + Send>>);
impl WakeHost for ChannelWake {
    fn wake_canvas(&self) {}
    fn chrome_ready(&self, _: u64) {}
    fn brush_stamp(&self, _: u64) {}
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { let _ = self.0.send(work); }
}

#[test]
fn diagnostics_retains_the_last_published_timings_while_the_worker_replaces_them() {
    let (worker, _commands, _, _) = channels(Default::default());
    worker.telemetry.lock().unwrap().cpu.push(2.);
    assert_eq!(worker.telemetry().cpu.ordered(), [2.]);
    let mut pending = worker.telemetry.lock().unwrap();
    pending.cpu.push(5.);
    assert_eq!(worker.telemetry().cpu.ordered(), [2.]);
    drop(pending);
    assert_eq!(worker.telemetry().cpu.ordered(), [2., 5.]);
}

pub(super) fn test_waker() -> Arc<dyn LoopWaker> {
    Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::test_now_ns as fn() -> u64)))
}
fn channels(color: layer_core::color::DocumentColor) -> (RenderWorker, mpsc::Receiver<Command>, mpsc::Receiver<ChromeUpdate>, mpsc::Sender<Reply>) {
    RenderWorker::channels(CanvasPlatform::test(), color, Arc::new(NoopWake), test_waker())
}

struct ReadyPreparation {
    remaining: usize,
    steps: usize,
}
impl ReadyPreparation {
    fn ready(&self) -> bool { self.remaining != 0 }
    fn step(&mut self) {
        assert!(self.ready());
        self.remaining -= 1;
        self.steps += 1;
    }
}

fn inbox() -> (mpsc::Sender<Command>, CommandInbox) {
    let (commands, receiver) = mpsc::channel();
    (commands, CommandInbox::new(receiver, Arc::new(PreparationSignal::new(test_waker()))))
}

#[test]
fn a_due_frame_goes_before_derived_commands_queued_ahead_of_it_and_paint_keeps_its_order() {
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let frame = |order| {
        let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
        overlay_packet(&mut renderer, &document).unwrap();
        let mut frame = queued_frame(&commands);
        frame.input_order = order;
        Command::Frame(frame, None)
    };
    let (commands, receiver) = inbox();
    for command in [Command::Navigator(None), Command::Thumbnail(3, layer_render::ThumbnailTarget::QuickMask), Command::Telemetry(true)] {
        commands.send(command).unwrap();
    }
    assert!(!receiver.frame_due());
    for command in [frame(1), Command::RetireStrokeSources, Command::Navigator(None), frame(2), Command::DisplayRate(7)] {
        commands.send(command).unwrap();
    }
    assert!(receiver.frame_due());
    let order: Vec<String> = std::iter::from_fn(|| receiver.try_recv().ok())
        .map(|command| match command {
            Command::Frame(frame, _) => format!("frame {}", frame.input_order),
            Command::RetireStrokeSources => "retire".into(),
            Command::DisplayRate(rate) => format!("rate {rate}"),
            Command::Navigator(_) => "navigator".into(),
            Command::Telemetry(_) => "telemetry".into(),
            Command::Thumbnail(..) => "thumbnail".into(),
            _ => "other".into(),
        })
        .collect();
    assert_eq!(order, ["telemetry", "frame 1", "retire", "frame 2", "rate 7", "navigator", "thumbnail", "navigator"]);
}

#[test]
fn ready_preparation_finishes_each_cpu_step_without_a_receiver_wait() {
    const STEPS: usize = 37;
    let (_commands, receiver) = inbox();
    let mut renderer = ReadyPreparation { remaining: STEPS, steps: 0 };
    for _ in 0..STEPS {
        assert!(matches!(preparation_command(&receiver, renderer.ready(), &FrameReport::default()), PreparationCommand::Ready));
        renderer.step();
    }
    assert_eq!(renderer.steps, STEPS);
    assert!(matches!(preparation_command(&receiver, renderer.ready(), &FrameReport::default()), PreparationCommand::Wait));
}

#[test]
fn input_queued_during_ready_preparation_waits_at_most_one_cpu_step() {
    const STEPS: usize = 37;
    const INPUT_AT: usize = 11;
    let (commands, receiver) = inbox();
    let mut renderer = ReadyPreparation { remaining: STEPS, steps: 0 };
    let mut handled_at = None;
    for _ in 0..STEPS {
        if renderer.steps == INPUT_AT { commands.send(Command::DisplayRate(7)).unwrap(); }
        renderer.step();
        match preparation_command(&receiver, renderer.ready(), &FrameReport::default()) {
            PreparationCommand::Command(Command::DisplayRate(7)) => handled_at = Some(renderer.steps),
            PreparationCommand::Ready => assert!(renderer.ready()),
            PreparationCommand::Wait => assert!(!renderer.ready()),
            _ => panic!("preparation lost its input channel or command"),
        }
    }
    assert_eq!(handled_at, Some(INPUT_AT + 1));
    assert_eq!(renderer.steps, STEPS);
    assert!(matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

#[test]
fn preparation_waits_without_ready_work_and_prioritizes_queued_commands() {
    let (commands, receiver) = inbox();
    assert!(matches!(preparation_command(&receiver, false, &FrameReport::default()), PreparationCommand::Wait));
    commands.send(Command::DisplayRate(7)).unwrap();
    assert!(matches!(preparation_command(&receiver, false, &FrameReport::default()), PreparationCommand::Command(Command::DisplayRate(7))));
    commands.send(Command::DisplayRate(9)).unwrap();
    drop(commands);
    assert!(matches!(preparation_command(&receiver, true, &FrameReport::default()), PreparationCommand::Command(Command::DisplayRate(9))));
    assert!(matches!(preparation_command(&receiver, true, &FrameReport::default()), PreparationCommand::Closed));
    assert!(matches!(preparation_command(&receiver, false, &FrameReport::default()), PreparationCommand::Closed));
}

#[test]
fn a_command_the_worker_drains_during_its_wake_counts_as_handled() {
    struct EagerWorker(std::sync::Mutex<CommandInbox>, Arc<FrameReport>);
    impl LoopWaker for EagerWorker {
        fn wake(&self) { while matches!(preparation_command(&self.0.lock().unwrap(), false, &self.1), PreparationCommand::Command(_)) {} }
        fn wait_until(&self, _: Option<u64>) {}
    }
    let (tx, receiver) = mpsc::channel();
    let report = Arc::new(FrameReport::default());
    let inbox = CommandInbox::new(receiver, Arc::new(PreparationSignal::new(test_waker())));
    let commands = ChannelSender::new(tx, Arc::new(EagerWorker(std::sync::Mutex::new(inbox), report.clone())) as Arc<dyn LoopWaker>);
    report.send(&commands, Command::Wake).unwrap();
    assert_eq!((report.sent.load(Ordering::Acquire), report.handled.load(Ordering::Acquire)), (1, 1));
}

struct CountingWaker(AtomicUsize);
impl LoopWaker for CountingWaker {
    fn wake(&self) { self.0.fetch_add(1, Ordering::AcqRel); }
    fn wait_until(&self, _: Option<u64>) {}
}
fn stepping_body(wait: &WorkerWait, run: impl Future<Output = Result<(), String>> + 'static) -> WorkerLoop {
    WorkerLoop { run: Some(Box::pin(run)), waker: std::task::Waker::noop().clone(), wait: wait.clone(), finish: Some(Box::new(|_, _| {})), exited: Arc::default() }
}

#[test]
fn each_demand_class_ends_its_poll_within_the_step_budget_and_only_runnable_work_runs_again_at_once() {
    let soon = crate::platform::test_now_ns() + 1_000_000_000;
    for (demand, steps, expected) in [
        (Demand::Runnable, STEP_BUDGET as usize, Some(ctk_loop::RUN_AGAIN)),
        (Demand::Due(soon), 1, Some(Some(soon))),
        (Demand::Blocked(Input::FrameSlot), 1, Some(None)),
        (Demand::Idle, 1, Some(None)),
    ] {
        let wait = WorkerWait::new(Arc::new(crate::platform::test_now_ns as fn() -> u64));
        let iterations = Rc::new(Cell::new(0));
        let (counted, waiting) = (iterations.clone(), wait.clone());
        let mut body = stepping_body(&wait, async move { loop { counted.set(counted.get() + 1); waiting.park(demand).await; } });
        for poll in 1..=3 {
            let deadline = body.render();
            assert_eq!(iterations.get(), steps * poll, "{demand:?}: poll {poll} runs a bounded number of steps");
            assert_eq!(Some(deadline), expected, "{demand:?} arms the runtime-clock deadline it was given");
        }
    }
}

#[test]
fn a_poll_takes_at_most_its_step_budget_of_commands_however_many_are_queued() {
    let (commands, receiver) = mpsc::channel::<Command>();
    let inbox = Rc::new(CommandInbox::new(receiver, Arc::new(PreparationSignal::new(test_waker()))));
    for rate in 0..1000 { commands.send(Command::DisplayRate(rate)).unwrap(); }
    let wait = WorkerWait::new(Arc::new(crate::platform::test_now_ns as fn() -> u64));
    let taken = Rc::new(Cell::new(0));
    let (counted, waiting, reading) = (taken.clone(), wait.clone(), inbox.clone());
    let mut body = stepping_body(&wait, async move {
        let report = FrameReport::default();
        loop {
            let demand = match preparation_command(&reading, false, &report) {
                PreparationCommand::Command(_) => { counted.set(counted.get() + 1); Demand::Runnable },
                _ => Demand::Idle,
            };
            waiting.park(demand).await;
        }
    });
    for poll in 1..=3 {
        assert_eq!(body.render(), ctk_loop::RUN_AGAIN, "a poll with commands left yields for the next opportunity");
        assert!(taken.get() <= poll * STEP_BUDGET as usize, "poll {poll} took {} commands", taken.get());
        assert!(inbox.queued.borrow().len() <= STEP_BUDGET as usize, "the inbox moves at most a window of commands out of the channel");
    }
    while body.render() == ctk_loop::RUN_AGAIN {}
    assert_eq!(taken.get(), 1000, "every command is taken across bounded polls");
}

#[test]
fn views_waiting_behind_each_other_collapse_to_the_newest_and_keep_their_place_between_other_commands() {
    let (commands, inbox) = inbox();
    let view = |x: f32| ViewState { width_px: 320, height_px: 240, document_to_surface: [1., 0., 0., 1., x, 0.] };
    let present = |x: f32| Command::Present(Some(Presentation { view: view(x),
        geometry: Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. }, cursor: Vec::new(), picker: None }));
    for command in [present(1.), present(2.), Command::Present(None), Command::DisplayRate(60), present(3.)] { commands.send(command).unwrap(); }
    assert!(matches!(inbox.try_recv(), Ok(Command::Present(Some(shown))) if shown.view == view(2.)));
    assert!(matches!(inbox.try_recv(), Ok(Command::DisplayRate(60))));
    assert!(matches!(inbox.try_recv(), Ok(Command::Present(Some(shown))) if shown.view == view(3.)));
    assert!(matches!(inbox.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

#[test]
fn a_derived_command_is_served_within_the_reserve_while_preparation_completions_keep_arriving() {
    let (commands, inbox) = inbox();
    commands.send(Command::Navigator(None)).unwrap();
    commands.send(Command::DisplayRate(60)).unwrap();
    assert!(matches!(inbox.try_recv().unwrap(), Command::DisplayRate(60)), "the control command goes ahead of the derived one");
    for selection in 1..=SERVICE_RESERVE {
        inbox.preparation.notify();
        match inbox.try_recv().unwrap() {
            Command::Navigator(_) => return,
            Command::PreparationReady => {},
            _ => unreachable!(),
        }
        assert!(selection < SERVICE_RESERVE, "a completion before every selection kept the navigator waiting past the reserve");
    }
}

#[test]
fn a_new_view_or_undo_is_served_before_the_completions_that_keep_arriving() {
    for visible in [Command::Present(None), Command::StampDisplay(layer_render::StampDisplay { hidden: Some(layer_core::StrokeId(1)) })] {
        let (commands, inbox) = inbox();
        for command in [Command::Navigator(None), Command::DisplayRate(60), visible] { commands.send(command).unwrap(); }
        inbox.preparation.notify();
        assert!(matches!(inbox.try_recv(), Ok(Command::DisplayRate(60))), "what was sent before the new picture keeps its place");
        inbox.preparation.notify();
        assert!(inbox.try_recv().unwrap().changes_the_picture());
        assert!(matches!(inbox.try_recv(), Ok(Command::PreparationReady)));
        assert!(matches!(inbox.try_recv(), Ok(Command::Navigator(None))));
    }
}

#[test]
fn a_derived_command_is_served_within_the_reserve_while_ordinary_commands_keep_arriving() {
    for derived in 1..=3u64 { for supply in [0usize, 1, 7, 8, 9, 50] {
        let (commands, receiver) = mpsc::channel::<Command>();
        let inbox = CommandInbox::new(receiver, Arc::new(PreparationSignal::new(test_waker())));
        for generation in 0..derived { commands.send(Command::Thumbnail(generation, layer_render::ThumbnailTarget::QuickMask)).unwrap(); }
        for rate in 0..supply as u32 { commands.send(Command::DisplayRate(rate)).unwrap(); }
        let (mut served, mut selections, mut rate) = (Vec::new(), 0, supply as u32);
        while served.len() < derived as usize {
            selections += 1;
            commands.send(Command::DisplayRate(rate)).unwrap();
            rate += 1;
            match inbox.try_recv().unwrap() {
                Command::Thumbnail(generation, _) => served.push((generation, selections)),
                Command::DisplayRate(_) => {},
                _ => unreachable!(),
            }
            assert!(selections <= (derived as usize) * (SERVICE_RESERVE as usize + 1),
                "derived={derived} supply={supply}: a derived command waits at most the reserve behind ordinary ones, served {served:?}");
        }
        assert!(served.windows(2).all(|pair| pair[0].0 < pair[1].0), "derived={derived} supply={supply}: derived commands keep their order: {served:?}");
    }}
}

#[test]
fn t3_a_completion_latched_before_or_after_the_worker_parks_is_consumed_by_exactly_one_step_and_a_stale_one_by_none() {
    for before_arming in [true, false] {
        let kind = if before_arming { "a completion before arming" } else { "a completion after arming" };
        let waker = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let (commands, receiver) = mpsc::channel::<Command>();
        let signal = Arc::new(PreparationSignal::new(waker.clone()));
        let inbox = Rc::new(CommandInbox::new(receiver, signal.clone()));
        let wait = WorkerWait::new(Arc::new(crate::platform::test_now_ns as fn() -> u64));
        let (consumed, steps) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let (taken, stepped, waiting, reading) = (consumed.clone(), steps.clone(), wait.clone(), inbox.clone());
        let mut body = stepping_body(&wait, async move {
            let report = FrameReport::default();
            loop {
                stepped.set(stepped.get() + 1);
                let demand = match preparation_command(&reading, false, &report) {
                    PreparationCommand::Command(Command::PreparationReady) => { taken.set(taken.get() + 1); Demand::Runnable },
                    PreparationCommand::Closed => return Ok(()),
                    _ => Demand::Blocked(Input::Gpu),
                };
                waiting.park(demand).await;
            }
        });
        if before_arming { signal.notify(); }
        assert_eq!(body.render(), None, "{kind}: the worker parks once nothing is left");
        if !before_arming {
            assert_eq!(consumed.get(), 0, "{kind}: nothing is consumed before the completion");
            signal.notify();
            assert_eq!(waker.0.load(Ordering::Acquire), 1, "{kind}: a completion after arming wakes the parked worker once");
            assert_eq!(body.render(), None);
        }
        assert_eq!(consumed.get(), 1, "{kind}: exactly one step consumes the completion");
        let settled = steps.get();
        assert_eq!(body.render(), None);
        assert_eq!((consumed.get(), steps.get()), (1, settled + 1), "{kind}: a bare wake runs one fresh step and finds no completion to repeat");
        let replaced = Arc::new(PreparationSignal::new(waker.clone()));
        replaced.notify();
        assert_eq!(body.render(), None);
        assert_eq!(consumed.get(), 1, "{kind}: a completion latched for a replaced generation does no work in this one");
        drop(commands);
        assert_eq!(body.render(), ctk_loop::RUN_AGAIN, "{kind}: a closed inbox ends the worker");
        signal.notify();
        assert_eq!(body.render(), None, "{kind}: a completion after cancellation reaches no step");
        assert_eq!(consumed.get(), 1);
    }
}

#[test]
fn the_canvas_body_polls_its_gpu_work_only_in_render_and_stops_once_it_finishes() {
    let wait = WorkerWait::new(Arc::new(crate::platform::test_now_ns as fn() -> u64));
    let (polls, finished) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(false)));
    let (counted, waiting, done) = (polls.clone(), wait.clone(), finished.clone());
    let mut body = WorkerLoop {
        run: Some(Box::pin(async move { counted.set(1); waiting.until(Some(7)).await; counted.set(2); Ok(()) })),
        waker: std::task::Waker::noop().clone(),
        wait,
        finish: Some(Box::new(move |result, _| done.set(result.is_ok()))),
        exited: Arc::default(),
    };
    assert_eq!(body.handle(), ctk_loop::Handled::Changed);
    assert_eq!(polls.get(), 0);
    assert_eq!(body.render(), Some(7));
    assert_eq!(body.handle(), ctk_loop::Handled::Changed);
    assert_eq!(polls.get(), 1);
    assert_eq!(body.render(), ctk_loop::RUN_AGAIN);
    assert_eq!(polls.get(), 2);
    assert!(finished.get());
    assert_eq!(body.handle(), ctk_loop::Handled::Stop);
}

#[test]
fn an_overdue_picture_behind_a_blocked_frame_slot_parks_the_worker_until_the_slot_completion_wakes_it() {
    let (_commands, inbox) = inbox();
    let inbox = Rc::new(inbox);
    let wait = WorkerWait::new(Arc::new(crate::platform::test_now_ns as fn() -> u64));
    let now = crate::platform::test_now_ns() + 1_000_000_000;
    let overdue = now - 50_000_000;
    let held = Outlook { frame: true, slot_blocked: true, ..Default::default() };
    let state = move |slot_free: bool| DemandState::worker(now, Outlook { slot_blocked: !slot_free,
        presentation: Some(layer_render_wgpu::Deadline { at: overdue, need: (!slot_free).then_some(Input::FrameSlot) }), ..held },
        WorkerFacts { head: Head::of(slot_free, true, None), ..Default::default() });
    let (iterations, finished) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(None)));
    let (counted, waiting, receiver, done) = (iterations.clone(), wait.clone(), inbox.clone(), finished.clone());
    let mut body = WorkerLoop {
        run: Some(Box::pin(async move {
            let report = FrameReport::default();
            let mut slot_free = false;
            loop {
                counted.set(counted.get() + 1);
                match preparation_command(&receiver, false, &report) {
                    PreparationCommand::Command(Command::PreparationReady) => slot_free = true,
                    PreparationCommand::Wait => {},
                    _ => return Err("the worker received something other than its completion wake".into()),
                }
                match layer_render_wgpu::classify(&state(slot_free)) {
                    Demand::Runnable => return Ok(()),
                    demand => waiting.park(demand).await,
                }
            }
        })),
        waker: std::task::Waker::noop().clone(),
        wait,
        finish: Some(Box::new(move |result, _| done.set(Some(result)))),
        exited: Arc::default(),
    };
    assert_eq!(body.render(), None, "an overdue picture the worker cannot act on parks it on the slot's completion");
    assert_eq!(iterations.get(), 1, "the overdue deadline runs no step it cannot act on");
    inbox.preparation.notify();
    assert_eq!(body.render(), ctk_loop::RUN_AGAIN, "the frame slot's completion lets the held frame submit");
    assert_eq!(iterations.get(), 2);
    assert_eq!(finished.take(), Some(Ok(())));
}

#[test]
fn a_readback_wakes_its_waiter_when_the_worker_replies_or_drops_the_request() {
    let poll = |readback: &mut std::pin::Pin<Box<dyn Future<Output = Result<ReadbackImage, String>>>>, woken: &Arc<AtomicUsize>| {
        let waker = ctk_loop::task_waker(Arc::new(CountingWaker(woken.clone())));
        readback.as_mut().poll(&mut std::task::Context::from_waker(&waker))
    };
    struct CountingWaker(Arc<AtomicUsize>);
    impl LoopWaker for CountingWaker {
        fn wake(&self) { self.0.fetch_add(1, Ordering::AcqRel); }
        fn wait_until(&self, _: Option<u64>) {}
    }
    let woken = Arc::new(AtomicUsize::new(0));
    let (reply, readback) = Readback::channel();
    let mut received: std::pin::Pin<Box<dyn Future<Output = _>>> = Box::pin(readback.received());
    assert!(poll(&mut received, &woken).is_pending());
    let image = ReadbackImage { request_id: 3, width: 1, height: 1, stride: 4, bytes: vec![1, 2, 3, 4] };
    reply.send(Ok(image.clone()));
    drop(reply);
    assert_eq!(woken.load(Ordering::Acquire), 1);
    assert!(matches!(poll(&mut received, &woken), Poll::Ready(Ok(received)) if received == image));
    let (reply, readback) = Readback::channel();
    let mut stopped: std::pin::Pin<Box<dyn Future<Output = _>>> = Box::pin(readback.received());
    assert!(poll(&mut stopped, &woken).is_pending());
    drop(reply);
    assert_eq!(woken.load(Ordering::Acquire), 2);
    assert!(matches!(poll(&mut stopped, &woken), Poll::Ready(Err(_))));
}

#[test]
fn preparation_notifications_coalesce_until_the_next_completion() {
    let (_commands, receiver) = inbox();
    for _ in 0..128 { receiver.preparation.notify(); }
    assert!(matches!(receiver.try_recv(), Ok(Command::PreparationReady)));
    assert!(matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)));
    receiver.preparation.notify();
    assert!(matches!(receiver.try_recv(), Ok(Command::PreparationReady)));
    receiver.preparation.notify();
    assert!(matches!(receiver.try_recv(), Ok(Command::PreparationReady)));
}

#[test]
fn stop_retires_the_owner_without_waiting_for_its_worker_or_accepting_late_replies() {
    let (local_tx, local_rx) = mpsc::channel();
    let (mut renderer, commands, _chrome, reply) = RenderWorker::channels(CanvasPlatform::test(), Default::default(), Arc::new(ChannelWake(local_tx.clone())), test_waker());
    let status = renderer.chrome_status().clone();
    let (exit, wait) = mpsc::channel();
    let (observed, stopped) = mpsc::channel();
    let acknowledged = Arc::new(AtomicBool::new(false));
    let worker_acknowledged = acknowledged.clone();
    renderer.thread = Some(WorkerThread { exited: Arc::default(), join: Box::new(std::thread::spawn(move || {
        assert!(matches!(commands.recv().unwrap(), Command::Stop));
        reply.send(Reply::DisplayHeadroom(4.)).unwrap();
        observed.send(()).unwrap();
        local_tx.send(Box::new(move || { exit.send(()).unwrap(); })).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).expect("host must keep servicing input during retirement");
        worker_acknowledged.store(true, Ordering::Release);
    })) });
    let retirement = renderer.stop();
    assert!(!retirement.is_complete());
    assert!(!status.accepting.load(Ordering::Acquire));
    stopped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(renderer.ready().is_err());
    assert_eq!(renderer.display_headroom, 1.);
    assert!(renderer.send(Command::Wake).is_err());
    assert!(!renderer.worker_is_retired());
    let (replacement, _commands, _chrome, replacement_reply) = channels(Default::default());
    assert_ne!(renderer.proof_owner, replacement.proof_owner);
    assert!(replacement_reply.send(Reply::DisplayHeadroom(4.)).is_ok());
    while !retirement.is_complete() {
        local_rx.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert!(renderer.worker_is_retired());
    assert!(acknowledged.load(Ordering::Acquire));
    assert_eq!(renderer.display_headroom, 1.);
}

fn overlay_packet(renderer: &mut RenderWorker, document: &layer_core::Document) -> Result<(), BackendError> {
    renderer.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    renderer.submit(FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    })
}

fn queued_frame(commands: &mpsc::Receiver<Command>) -> Box<Frame> {
    loop {
        match commands.try_recv() {
            Ok(Command::Frame(frame, _)) => return frame,
            Ok(Command::Wake) => (),
            _ => panic!("expected a Frame without standalone overlay commands"),
        }
    }
}

#[test]
fn nonink_overlay_changes_wait_for_frame_submission() {
    let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let crop = layer_render::CropOverlay { to_crop: layer_core::Affine::IDENTITY, dim: 0.75 };
    renderer.set_crop_overlay(Some(crop));
    assert!(commands.try_recv().is_err(), "an overlay setter can overtake a deferred Frame");
    let selection = layer_core::Selection::full();
    let overlay = layer_render::SelectionOverlay { active: true, editing: None, color: [0.5; 4], protected: false, saved_protected: true };
    renderer.set_selection_overlay(Some(overlay));
    renderer.set_selection_outline(Some(&selection)).unwrap();
    let paper = layer_render::PaperOverlay { paper: document.nearest_paper_binding(None).unwrap(), opacity: 0.6, moving: true };
    renderer.set_paper_overlay(Some(paper.clone()));
    renderer.set_clipping_preview(true, false);
    use layer_core::authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Subpath};
    let paths: Arc<[PathItem]> = [PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([2., 3.])], false)]).unwrap()), Arc::default())].into();
    let owner = document.scene().order()[0];
    renderer.set_vector_preview(Some(layer_render::VectorPreview { owner, paths: paths.clone(), revision: 7 }));
    let items = Arc::new([ItemId(1)].into());
    renderer.set_vector_motion(Some(layer_render::VectorMotion { owner, items: Arc::clone(&items), transform: Default::default() }));
    renderer.set_vector_motion_paths(Some(paths.clone()));
    let edited = layer_render::EditedLayer { owner, items: Arc::clone(&items), layer: Default::default() };
    renderer.set_edited_layer(Some(edited.clone()));
    let selected = layer_core::authored::VectorItemSelection { layer: owner, items };
    renderer.set_vector_selection(Some(&selected));
    renderer.set_working_layer(Some(owner));
    assert!(commands.try_recv().is_err(), "non-ink setters bypassed the Frame");
    overlay_packet(&mut renderer, &document).unwrap();
    let first = queued_frame(&commands);
    assert_eq!(first.overlays.crop, Some(crop));
    assert_eq!(first.overlays.selection, Some(selection));
    assert_eq!(first.overlays.selection_overlay, Some(overlay));
    assert_eq!(first.overlays.paper, Some(paper));
    assert_eq!(first.overlays.paper_generation, 1);
    assert_eq!(first.overlays.clipping, [true, false]);
    assert!(Arc::ptr_eq(&first.overlays.vector_preview.as_ref().unwrap().paths, &paths));
    assert_eq!(first.overlays.vector_motion.as_ref().unwrap().owner, owner);
    assert!(Arc::ptr_eq(first.overlays.vector_motion_paths.as_ref().unwrap(), &paths));
    assert_eq!(first.overlays.edited_layer, Some(edited));
    assert_eq!((first.overlays.vector_selection.as_ref(), first.overlays.working_layer), (Some(&selected), Some(owner)));
    renderer.set_crop_overlay(None);
    renderer.set_selection_overlay(None);
    renderer.set_paper_overlay(None);
    renderer.set_vector_preview(None);
    renderer.set_vector_motion(None);
    renderer.set_vector_motion_paths(None);
    renderer.set_edited_layer(None);
    renderer.set_vector_selection(None);
    renderer.set_working_layer(None);
    renderer.set_clipping_preview(false, true);
    assert!(commands.try_recv().is_err());
    overlay_packet(&mut renderer, &document).unwrap();
    let second = queued_frame(&commands);
    assert_eq!(first.overlays.crop, Some(crop));
    assert_eq!(first.overlays.paper_generation, 1);
    assert!(first.overlays.selection.is_some() && first.overlays.vector_motion.is_some());
    assert_eq!(second.overlays.crop, None);
    assert_eq!(second.overlays.paper_generation, 2);
    assert!(second.overlays.selection.is_none() && second.overlays.selection_overlay.is_none());
    assert!(second.overlays.vector_preview.is_none() && second.overlays.vector_motion.is_none());
    assert!(second.overlays.vector_motion_paths.is_none() && second.overlays.edited_layer.is_none() && second.overlays.vector_selection.is_none() && second.overlays.working_layer.is_none());
    assert_eq!(second.overlays.clipping, [false, true]);
}

#[test]
fn backpressure_preserves_pending_overlays_and_unchanged_frames_share_them() {
    let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    renderer.in_flight.store(2, Ordering::Release);
    let crop = layer_render::CropOverlay { to_crop: layer_core::Affine::IDENTITY, dim: 0.4 };
    renderer.set_crop_overlay(Some(crop));
    assert!(overlay_packet(&mut renderer, &document).is_err());
    assert!(commands.try_recv().is_err());
    renderer.in_flight.store(0, Ordering::Release);
    overlay_packet(&mut renderer, &document).unwrap();
    let first = queued_frame(&commands);
    renderer.set_crop_overlay(Some(crop));
    renderer.set_clipping_preview(false, false);
    renderer.set_vector_preview(None);
    renderer.set_vector_motion(None);
    overlay_packet(&mut renderer, &document).unwrap();
    let second = queued_frame(&commands);
    assert_eq!(second.overlays.crop, Some(crop));
    assert!(Arc::ptr_eq(&first.overlays, &second.overlays));
}

#[test]
fn pending_presentation_keeps_picker_changes_even_when_the_view_and_cursor_are_unchanged() {
    let view = ViewState { width_px: 320, height_px: 240, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geometry = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    let mut previous = Presentation { view, geometry, cursor: Vec::new(), picker: None };
    let mut picker = layer_render::ColorPickerOverlay { sample_color_only: false, center: [160., 120.],
        sample: [160., 180.], scale: 2., radius: 69., classic: false, layer: false, original: [0., 0., 0., 1.], candidate: [1.; 4] };
    assert!(!previous.matches(view, geometry, &[], Some(picker)));
    previous.picker = Some(picker);
    assert!(previous.matches(view, geometry, &[], Some(picker)));
    picker.candidate = [0.3, 0.5, 0.8, 1.];
    assert!(!previous.matches(view, geometry, &[], Some(picker)));
    previous.picker = Some(picker);
    picker.center[0] += 10.;
    assert!(!previous.matches(view, geometry, &[], Some(picker)));
    assert!(!previous.matches(view, geometry, &[], None));
    previous.picker = None;
    assert!(previous.matches(view, geometry, &[], None));
    assert!(!previous.matches(view, Geometry { scale: OutputScale::new(2.), ..geometry }, &[], None));
}

fn presenting_frame(presentation: Presentation) -> Command {
    let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    overlay_packet(&mut renderer, &document).unwrap();
    let mut frame = queued_frame(&commands);
    frame.view = presentation.view;
    Command::Frame(frame, Some(presentation))
}

#[test]
fn deferred_artwork_cannot_replay_an_older_picker_after_a_newer_presentation() {
    let view = ViewState { width_px: 320, height_px: 240, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let picker = layer_render::ColorPickerOverlay { sample_color_only: false, center: [160., 120.], sample: [160., 180.],
        scale: 2., radius: 69., classic: false, layer: false, original: [0., 0., 0., 1.], candidate: [1.; 4] };
    let presentation = |shown: bool| Presentation { view, geometry: Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. },
        cursor: Vec::new(), picker: shown.then_some(picker) };
    for shown in [false, true] {
        let mut artwork = presenting_frame(presentation(!shown));
        let received = artwork.take_presentation().unwrap();
        assert_eq!(received.picker.is_some(), !shown);
        let mut pending = VecDeque::from([artwork]);
        let mut newer = Command::Present(Some(presentation(shown)));
        let latest = newer.take_presentation().unwrap();
        assert_eq!(latest.picker.is_some(), shown);
        let mut resumed = pending.pop_front().unwrap();
        assert!(resumed.take_presentation().is_none());
        assert!(newer.take_presentation().is_none());
        assert!(matches!(resumed, Command::Frame(frame, None) if frame.view == view));
    }
}

#[test]
fn deferred_presenting_frame_after_hdr_invalidation_waits_for_a_new_view() {
    let view = ViewState { width_px: 320, height_px: 240, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut artwork = presenting_frame(Presentation { view, geometry: Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. },
        cursor: Vec::new(), picker: None });
    let mut last_view = artwork.take_presentation().map(|presentation| presentation.view);
    let mut pending = VecDeque::from([artwork]);
    assert!(presentation_needed(last_view, true, |_| false));
    last_view = None;
    let ready = pending.pop_front().unwrap();
    assert!(matches!(ready, Command::Frame(frame, None) if frame.present));
    assert!(!presentation_needed(last_view, true, |_| panic!("HDR invalidated the view before artwork became ready")));
    assert!(!presentation_needed(last_view, false, |_| panic!("the old frame must not restore its paint-space view")));
    assert!(presentation_needed(Some(view), false, |_| true));
}

fn visible_chrome() -> ChromeHandoff {
    let mut chrome = ChromeHandoff::default();
    chrome.ready();
    assert!(chrome.grant(0));
    assert_eq!(chrome.publish(), Some(0));
    assert!(chrome.initial_applied());
    chrome
}

fn chrome_request(revision: u64) -> ChromePresentation {
    ChromePresentation { revision, surround: [0.; 4], backdrops: Vec::new(),
        style: layer_render_wgpu::BackdropBlurStyle {levels:0, offset:0.}, backdrop_hold:false, overviews:Vec::new() }
}

#[test]
fn chrome_requests_give_queued_ink_its_admission_turn_before_representing() {
    let mut input = 0;
    let ink = input_frame_order(&mut input, 1, false);
    let mut requests = ChromeRequests::default();
    requests.request(chrome_request(7), ink);
    assert!(requests.take_ready().is_none());
    requests.considered(ink);
    assert_eq!(requests.take_ready().unwrap().revision, 7);
    assert!(requests.take_ready().is_none());
}

#[test]
fn chrome_requests_protect_zero_dab_terminals_but_bypass_nonink_work() {
    let mut input = 0;
    let mut requests = ChromeRequests::default();
    assert_eq!(input_frame_order(&mut input, 0, false), 0);
    requests.request(chrome_request(1), input);
    assert_eq!(requests.take_ready().unwrap().revision, 1);
    let terminal = input_frame_order(&mut input, 0, true);
    requests.request(chrome_request(2), terminal);
    assert!(requests.take_ready().is_none());
    requests.considered(0);
    assert!(requests.take_ready().is_none());
    requests.considered(terminal);
    assert_eq!(requests.take_ready().unwrap().revision, 2);
}

#[test]
fn chrome_requests_accept_a_frame_considered_before_the_request() {
    let mut requests = ChromeRequests::default();
    requests.considered(2);
    requests.considered(1);
    requests.request(chrome_request(7), 2);
    assert_eq!(requests.take_ready().unwrap().revision, 7);
}

#[test]
fn chrome_requests_join_ready_navigation_and_ink_frames() {
    let mut requests = ChromeRequests::default();
    requests.request(chrome_request(7), 1);
    requests.considered(1);
    assert_eq!(requests.take_ready().unwrap().revision, 7);
    assert!(requests.take_ready().is_none());
}

#[test]
fn ready_navigation_is_admitted_before_receipt_returns() {
    let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    overlay_packet(&mut renderer, &document).unwrap();
    let mut frame = queued_frame(&commands);
    assert_eq!(frame.input_order, 0);
    assert!(frame.present);
    frame.view.document_to_surface[0] = 2.;
    assert!(frame.chrome.revision < 7);
    let expected = (frame.view.document_to_surface, 7);
    let mut requests = ChromeRequests::default();
    requests.request(chrome_request(7), 0);
    let mut chrome = visible_chrome();
    let mut pending = VecDeque::new();
    let mut admitted = Vec::new();
    assert_eq!(admit_frame(Some(frame), &mut pending, |frame| {
        chrome.request(frame.chrome.revision);
        while let Some(request) = requests.take_ready() {
            chrome.request(request.revision);
        }
        assert_eq!(chrome.publish(), Some(7));
        admitted.push((frame.view.document_to_surface, chrome.published));
        Ok::<_, ()>(true)
    }).unwrap(), 1);
    assert_eq!(admitted, [expected]);
    assert!(pending.is_empty());
    assert!(requests.take_ready().is_none());
}

#[test]
fn waiting_frame_queues_once_and_is_admitted_when_ready() {
    let (mut renderer, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    overlay_packet(&mut renderer, &document).unwrap();
    let frame = queued_frame(&commands);
    let expected = frame.view.document_to_surface;
    let mut pending = VecDeque::new();
    let mut attempts = 0;
    assert_eq!(admit_frame(Some(frame), &mut pending, |_| {
        attempts += 1;
        Ok::<_, ()>(false)
    }).unwrap(), 0);
    assert_eq!(attempts, 1);
    assert_eq!(pending.len(), 1);
    let mut admitted = Vec::new();
    assert_eq!(admit_frame(None, &mut pending, |frame| {
        attempts += 1;
        admitted.push(frame.view.document_to_surface);
        Ok::<_, ()>(true)
    }).unwrap(), 1);
    assert_eq!(attempts, 2);
    assert_eq!(admitted, [expected]);
    assert!(pending.is_empty());
}

#[test]
fn chrome_progress_keeps_unready_frames_pending_and_ready_frames_first() {
    let mut pending = VecDeque::new();
    assert_eq!(admit_frame(Some(2), &mut pending, |_| Ok::<_, ()>(false)).unwrap(), 0);
    let mut requests = ChromeRequests::default();
    requests.considered(0);
    requests.request(chrome_request(7), 0);
    let mut chrome = visible_chrome();
    let request = requests.take_ready().unwrap();
    assert!(chrome.request(request.revision));
    assert_eq!(chrome.publish(), Some(7));
    let mut presents = vec![(1, chrome.published)];
    assert_eq!(pending, [2]);
    assert_eq!(admit_frame(None, &mut pending, |camera| {
        assert_eq!(chrome.publish(), None);
        presents.push((*camera, chrome.published));
        Ok::<_, ()>(true)
    }).unwrap(), 1);
    assert_eq!(presents, [(1, 7), (2, 7)]);
    assert!(pending.is_empty());
    assert!(requests.take_ready().is_none());
}

#[test]
fn canvas_work_preserves_its_unfinished_predecessor() {
    let mut pending = VecDeque::new();
    assert_eq!(admit_frame(Some(1), &mut pending, |_| Ok::<_, ()>(false)).unwrap(), 0);
    let mut prepared = Vec::new();
    assert_eq!(admit_frame(Some(2), &mut pending, |frame| {
        prepared.push(*frame);
        Ok::<_, ()>(*frame == 2)
    }).unwrap(), 0);
    assert_eq!(prepared, [1]);
    assert_eq!(pending, [1, 2]);
    let mut drawn = Vec::new();
    assert_eq!(admit_frame(Some(3), &mut pending, |frame| {
        drawn.push(*frame);
        Ok::<_, ()>(true)
    }).unwrap(), 3);
    assert_eq!(drawn, [1, 2, 3]);
    assert!(pending.is_empty());
}

#[test]
fn chrome_requests_keep_a_fixed_first_boundary_and_only_the_latest_successor() {
    let mut requests = ChromeRequests::default();
    for revision in 1..=1000 { requests.request(chrome_request(revision), revision); }
    assert!(requests.take_ready().is_none());
    requests.considered(1);
    assert_eq!(requests.take_ready().unwrap().revision, 1);
    assert!(requests.take_ready().is_none());
    requests.considered(1000);
    assert_eq!(requests.take_ready().unwrap().revision, 1000);
    assert!(requests.take_ready().is_none());
}

#[test]
fn chrome_requests_coalesce_the_same_input_boundary_and_ignore_older_requests() {
    let mut requests = ChromeRequests::default();
    requests.request(chrome_request(7), 2);
    requests.request(chrome_request(8), 2);
    requests.request(chrome_request(4), 1);
    requests.considered(2);
    assert_eq!(requests.take_ready().unwrap().revision, 8);
    assert!(requests.take_ready().is_none());
}

#[test]
fn chrome_first_present_uses_the_exact_grant_before_newer_or_deferred_requests() {
    let mut chrome = ChromeHandoff::default();
    chrome.request(3);
    assert!(!chrome.can_present());
    chrome.ready();
    assert!(chrome.grant(7));
    assert!(!chrome.request(8));
    assert!(!chrome.request(7));
    assert!(!chrome.request(4));
    assert_eq!(chrome.requested, 7);
    assert!(chrome.needs_publication());
    assert_eq!(chrome.publish(), Some(7));
    assert!(!chrome.can_present());
    assert!(chrome.initial_applied());
    assert!(chrome.request(8));
    assert_eq!(chrome.publish(), Some(8));
}

#[test]
fn a_view_only_frame_waits_for_an_empty_queue_while_ink_may_queue_behind_one() {
    let (mut renderer, _commands, _chrome, _reply) = channels(Default::default());
    renderer.initialized = true;
    assert!(renderer.platform.frames_in_flight >= 2);
    renderer.in_flight.store(1, Ordering::Release);
    assert!(renderer.ready().unwrap(), "ink queues behind a frame in flight");
    renderer.view_only = true;
    assert!(!renderer.ready().unwrap(), "a view waits until the frame in flight is taken and shown");
    renderer.in_flight.store(0, Ordering::Release);
    assert!(renderer.ready().unwrap());
    renderer.platform.frames_in_flight = 3;
    renderer.in_flight.store(1, Ordering::Release);
    assert!(renderer.ready().unwrap(), "a view leaves one slot free for ink");
    renderer.in_flight.store(2, Ordering::Release);
    assert!(!renderer.ready().unwrap());
}

#[test]
fn ready_chrome_grant_is_not_blocked_by_queued_canvas_frames() {
    let (mut renderer, commands, chrome, _reply) = channels(Default::default());
    renderer.initialized = true;
    renderer.in_flight.store(renderer.platform.frames_in_flight, Ordering::Release);
    assert!(!renderer.ready().unwrap());
    assert!(!renderer.grant_ready_chrome().unwrap());
    renderer.presented_chrome.value.store(CHROME_READY, Ordering::Release);
    assert!(renderer.grant_ready_chrome().unwrap());
    assert!(matches!(chrome.try_recv().unwrap(), ChromeUpdate::Initial(p) if p.revision == 0));
    assert!(matches!(commands.try_recv().unwrap(), Command::Wake));
    renderer.chrome = 1;
    assert!(!renderer.grant_ready_chrome().unwrap());
    assert!(chrome.try_recv().is_err());
}

#[test]
fn chrome_initial_revision_zero_still_requires_the_first_commit() {
    let mut chrome = ChromeHandoff::default();
    chrome.request(0);
    assert!(!chrome.can_present());
    assert!(!chrome.initial_applied());
    chrome.ready();
    assert!(!chrome.can_present());
    assert!(chrome.grant(0));
    assert!(!chrome.initial_applied());
    assert!(chrome.needs_publication());
    assert_eq!(chrome.publish(), Some(0));
    assert!(!chrome.can_present());
    assert!(chrome.initial_applied());
    assert!(!chrome.initial_applied());
}

#[test]
fn chrome_status_distinguishes_startup_visibility_and_retirement() {
    use crate::glass::ChromeState;
    let status = ChromeStatus::new(9);
    assert_eq!(status.state(), ChromeState::Preparing(9));
    status.value.store(CHROME_READY, Ordering::Release);
    assert_eq!(status.state(), ChromeState::Ready(9));
    status.publish(23);
    assert_eq!(status.state(), ChromeState::Visible(9, 23));
    status.value.store(CHROME_RETIRED, Ordering::Release);
    assert_eq!(status.state(), ChromeState::Retired(9));
    assert_eq!(ChromeStatus::new(10).state(), ChromeState::Preparing(10));
}

#[test]
fn chrome_requests_cannot_be_replaced_by_an_older_deferred_frame() {
    let mut chrome = ChromeHandoff::default();
    chrome.request(7);
    chrome.request(4);
    assert_eq!(chrome.requested, 7);
}

#[test]
#[ignore = "hardware GPU, no window: workspace presenter startup and replacement"]
fn workspace_presenter_prepares_chrome_before_first_panel_parameters() {
    fn prepared(renderer: &mut WgpuRasterizer, kind: &str) {
        for (format, color) in [
            (wgpu::TextureFormat::Rgba8UnormSrgb, layer_render_wgpu::SdrSurfaceColor::Srgb),
            (wgpu::TextureFormat::Rgba16Float, layer_render_wgpu::SdrSurfaceColor::WindowsScrgb),
        ] {
            let mut presenter = workspace_presenter(renderer, format, color, true).unwrap();
            assert!(!presenter.chrome_ready(), "{kind}/{format:?}: cold chrome must prepare asynchronously");
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while !presenter.prepare_chrome(renderer) {
                assert!(std::time::Instant::now() < deadline, "{kind}/{format:?}: chrome preparation timed out");
                renderer.device().poll(wgpu::PollType::Poll).unwrap();
                renderer.poll_startup().unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(presenter.pipelines_ready(renderer) && presenter.chrome_ready());
            presenter.set_backdrop(renderer, &[layer_render_wgpu::BackdropRegion::rounded(
                [96., 24., 144., 160.], [18.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE,
            )], Default::default(), false);
            assert!(presenter.pipelines_ready(renderer) && presenter.chrome_ready(),
                "{kind}/{format:?}: the first backdrop reuses prepared pipelines");
            assert!(presenter.prepare_chrome(renderer));
        }
    }
    let reference = WgpuRasterizer::new_native_headless(Default::default()).expect("hardware GPU required");
    assert_ne!(reference.adapter().get_info().device_type, wgpu::DeviceType::Cpu);
    let mut renderer = WgpuRasterizer::from_wgpu_native_staged(reference.adapter().clone(),
        reference.device().clone(), reference.queue().clone(), Default::default()).unwrap();
    prepared(&mut renderer, "initial/HDR replacement");
    let mut candidate = renderer.color_candidate_staged(layer_core::color::DocumentColor {
        space: layer_core::color::RgbSpace::DisplayP3, ..Default::default()
    }).unwrap();
    prepared(&mut candidate, "color candidate");
    drop(candidate);
    drop(renderer);
    drop(reference);
    layer_render_wgpu::finish_shader_compiler_shutdown();
}

#[test]
fn chrome_requests_coalesce_into_one_publication() {
    let mut chrome = visible_chrome();
    chrome.request(1);
    chrome.request(2);
    assert_eq!(chrome.published, 0, "an unacquired buffer cannot acknowledge either request");
    let mut presents = Vec::new();
    for _ in 0..3 {
        if chrome.needs_publication() { presents.push(chrome.publish()); }
    }
    assert_eq!(presents, [Some(2)]);
    assert!(chrome.can_present());
}

#[test]
fn a_worker_reply_wakes_the_canvas_that_waits_for_it() {
    let status = Arc::new(ChromeStatus::new(0));
    let (sender, replies) = mpsc::channel();
    let mailbox = Replies { sender, wake: Arc::new(NoopWake), status: status.clone() };
    let seen = status.wakes();
    let mut waiting = std::pin::pin!(status.clone().wake_after(seen));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(waiting.as_mut().poll(&mut context).is_pending());
    mailbox.send(Reply::ThumbnailCancelled(3)).unwrap();
    assert!(matches!(replies.try_recv(), Ok(Reply::ThumbnailCancelled(3))));
    assert!(waiting.as_mut().poll(&mut context).is_ready(), "the reply wakes the waiting canvas");
}

#[test]
fn switch_transition_failure_is_ready_before_its_wake() {
    let transition = CanvasTransition::default();
    let (commands, receiver) = ctk_loop::channel(test_waker());
    transition.listen(commands);
    assert!(transition.take().is_none());
    drop(TransitionReply(transition.clone(), None));
    assert!(matches!(receiver.try_recv(), Ok(Command::Wake)));
    assert!(matches!(transition.take(), Some(None)));
    assert!(receiver.try_recv().is_err());
}

#[test]
fn switch_transition_completion_before_attach_wakes_the_incoming_worker() {
    let transition = CanvasTransition::default();
    TransitionReply(transition.clone(), None).finish(None);
    let (commands, receiver) = ctk_loop::channel(test_waker());
    transition.listen(commands);
    assert!(matches!(receiver.try_recv(), Ok(Command::Wake)));
    assert!(matches!(transition.take(), Some(None)));
}

#[test]
fn switch_transition_forwards_an_unfinished_switch_without_waiting() {
    let first = CanvasTransition::default();
    let next = CanvasTransition::default();
    let (commands, receiver) = ctk_loop::channel(test_waker());
    next.listen(commands);
    let old_parent = Arc::new(ParentReleased::default());
    let next_parent = Arc::new(ParentReleased::default());
    first.state.lock().unwrap().forward = Some(TransitionReply(next.clone(), Some(ParentRelease(next_parent.clone()))));
    assert!(first.take().is_none());
    assert!(next.take().is_none());
    assert!(!old_parent.done.load(Ordering::Acquire));
    assert!(!next_parent.done.load(Ordering::Acquire));
    drop(TransitionReply(first, Some(ParentRelease(old_parent.clone()))));
    assert!(old_parent.done.load(Ordering::Acquire));
    assert!(next_parent.done.load(Ordering::Acquire));
    assert!(matches!(receiver.try_recv(), Ok(Command::Wake)));
    assert!(matches!(next.take(), Some(None)));
    assert!(receiver.try_recv().is_err());
}

#[test]
fn switch_transition_receipt_does_not_wait_for_the_producer_lock() {
    let transition = CanvasTransition::default();
    let state = transition.state.lock().unwrap();
    assert!(transition.take().is_none());
    drop(state);
    TransitionReply(transition.clone(), None).finish(None);
    assert!(matches!(transition.take(), Some(None)));
}

#[test]
fn switch_transition_parent_release_wakes_its_async_retirement() {
    use std::{future::Future, task::{Context, Poll, Wake, Waker}};
    struct WakeCount(AtomicUsize);
    impl Wake for WakeCount { fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::Release); } }
    let released = Arc::new(ParentReleased::default());
    let parent = ParentRelease(released.clone());
    let wake = Arc::new(WakeCount(AtomicUsize::new(0)));
    let waker = Waker::from(wake.clone());
    let mut context = Context::from_waker(&waker);
    let mut wait = std::pin::pin!(released.wait());
    assert_eq!(wait.as_mut().poll(&mut context), Poll::Pending);
    drop(parent);
    assert_eq!(wake.0.load(Ordering::Acquire), 1);
    assert_eq!(wait.as_mut().poll(&mut context), Poll::Ready(()));
}

#[test]
fn launch_frame_requires_its_gpu_completion_and_parent_commit() {
    for gpu_first in [false, true] {
        let mut frame = LaunchFrame::default();
        frame.request(Some(LaunchRequest::new(7, 3)));
        assert!(frame.submit(Some(4), true, None).is_none());
        assert!(frame.submit(Some(3), false, None).is_none());
        let completion = frame.submit(Some(3), true, None).unwrap();
        assert!(frame.take_presented().is_none());
        if gpu_first { completion.gpu_completed(); } else { completion.parent_committed(); }
        assert!(frame.take_presented().is_none());
        if gpu_first { completion.parent_committed(); } else { completion.gpu_completed(); }
        assert_eq!(frame.take_presented().map(|receipt| receipt.frame), Some(7));
        assert!(frame.take_presented().is_none());
    }
}

#[test]
fn a_launch_frame_wakes_its_parked_worker_when_its_last_half_completes_in_either_order() {
    for gpu_first in [false, true] {
        let (_commands, inbox) = inbox();
        let mut frame = LaunchFrame::default();
        frame.request(Some(LaunchRequest::new(7, 3)));
        let signal = inbox.preparation.clone();
        let completion = frame.submit(Some(3), true, Some(Arc::new(move || signal.notify()))).unwrap();
        if gpu_first { completion.gpu_completed(); } else { completion.parent_committed(); }
        assert!(matches!(inbox.try_recv(), Err(mpsc::TryRecvError::Empty)), "one half alone leaves the worker parked");
        if gpu_first { completion.parent_committed(); } else { completion.gpu_completed(); }
        assert!(matches!(inbox.try_recv(), Ok(Command::PreparationReady)), "the last half wakes the parked worker without a poll");
        assert_eq!(frame.take_presented().map(|receipt| receipt.frame), Some(7));
    }
}

#[test]
fn retired_launch_submission_cannot_complete_its_replacement() {
    let mut frame = LaunchFrame::default();
    let previous = LaunchRequest::new(7, 3);
    frame.request(Some(previous.clone()));
    frame.submit(Some(3), true, None).unwrap();
    let current = LaunchRequest::new(2, 4);
    frame.request(Some(current.clone()));
    frame.submit(Some(4), true, None).unwrap();
    previous.completion.gpu_completed();
    previous.completion.parent_committed();
    assert!(!current.matches(&previous));
    assert!(frame.take_presented().is_none());
    current.completion.parent_committed();
    assert!(frame.take_presented().is_none());
    current.completion.gpu_completed();
    let receipt = frame.take_presented().unwrap();
    assert_eq!(receipt.frame, 2);
    assert!(current.matches(&receipt));
    assert!(!previous.matches(&receipt));
}

#[test]
fn cancelled_launch_ticket_needs_a_new_submission_even_when_its_digest_is_unchanged() {
    let mut frame = LaunchFrame::default();
    let previous = LaunchRequest::new(7, 3);
    frame.request(Some(previous.clone()));
    frame.submit(Some(3), true, None).unwrap();
    frame.request(None);
    previous.completion.gpu_completed();
    previous.completion.parent_committed();
    assert!(frame.take_presented().is_none());
    let current = LaunchRequest::new(7, 3);
    assert!(!current.matches(&previous));
    frame.request(Some(current.clone()));
    assert!(frame.take_presented().is_none());
    frame.submit(Some(3), true, None).unwrap();
    current.completion.gpu_completed();
    assert!(frame.take_presented().is_none());
    current.completion.parent_committed();
    let receipt = frame.take_presented().unwrap();
    assert!(current.matches(&receipt));
    assert!(!previous.matches(&receipt));
}

#[test]
fn launch_receipt_waits_for_the_new_view_even_when_its_frame_dependencies_are_cold() {
    let request = LaunchRequest::new(7, 3);
    let command = Command::LaunchFrame(Some(request.clone()));
    let mut pending = VecDeque::new();
    let mut view = 1;
    assert_eq!(admit_frame(Some(2), &mut pending, |_| Ok::<_, ()>(false)).unwrap(), 0);
    assert!(!command.ready_after_frames(!pending.is_empty()));
    assert!(!pending.is_empty());
    assert_eq!(view, 1);
    let mut launch = LaunchFrame::default();
    assert!(launch.submit(Some(3), true, None).is_none());
    assert_eq!(admit_frame(None, &mut pending, |next| {
        view = *next;
        Ok::<_, ()>(true)
    }).unwrap(), 1);
    assert!(pending.is_empty());
    assert!(command.ready_after_frames(!pending.is_empty()));
    launch.request(Some(request));
    let completion = launch.submit(Some(3), true, None).unwrap();
    completion.gpu_completed();
    completion.parent_committed();
    assert_eq!(view, 2);
    assert_eq!(launch.take_presented().unwrap().frame, 7);
    assert!(Command::LaunchFrame(None).ready_after_frames(true));
}

#[test]
fn shared_preparation_keeps_the_gpu_worker_frame_queued_without_submitting() {
    #[derive(Default)]
    struct PreparedRenderer { ready: bool, submissions: usize }
    impl CanvasRenderer for PreparedRenderer {
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        type Error = BackendError;
        fn submission_turn(&mut self, packet: FramePacket<'_>, _: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<Self::Error> {
            if self.ready { layer_render::SubmissionTurn::Ready(layer_render::ReadySubmission::new(0, packet)) } else { layer_render::SubmissionTurn::Held }
        }
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &AssetId) {}
        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            assert_eq!(packet.time_seconds, 7.);
            assert!(!packet.restore_rasters.is_empty());
            self.submissions += 1;
            Ok(())
        }
    }
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    overlay_packet(&mut worker, &document).unwrap();
    let mut frame = queued_frame(&commands);frame.time_seconds = 7.;
    frame.restore_rasters = document.scene().targets().filter_map(|target|document.scene().raster(target).map(|root|(target, root.clone()))).collect();
    let scene = frame.scene.clone();let mut renderer = PreparedRenderer::default();let mut pending = VecDeque::new();
    let draw = |renderer: &mut PreparedRenderer, frame: &mut Box<Frame>| match renderer.submit_when_ready(frame.packet(), frame.transform_preview.as_ref()) {
        std::task::Poll::Pending => Ok(false),
        std::task::Poll::Ready(result) => result.map(|_|true),
    };
    assert_eq!(admit_frame(Some(frame), &mut pending, |frame|draw(&mut renderer, frame)).unwrap(), 0);
    assert_eq!(renderer.submissions, 0);assert_eq!(pending.len(), 1);
    assert!(Arc::ptr_eq(&pending.front().unwrap().scene, &scene));
    renderer.ready = true;
    assert_eq!(admit_frame(None, &mut pending, |frame|draw(&mut renderer, frame)).unwrap(), 1);
    assert_eq!(renderer.submissions, 1);assert!(pending.is_empty());
}

#[test]
fn a_frame_refused_for_memory_drops_its_contact_and_the_worker_paints_the_next() {
    use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};
    #[derive(Default)]
    struct Refusing { refuse: bool, contacts: Vec<layer_core::StrokeId>, drawn: layer_render::DrawnInk, refused: Option<layer_render::Refusal> }
    impl CanvasRenderer for Refusing {
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        type Error = BackendError;
        fn is_memory_refusal(error: &Self::Error) -> bool { *error == MEMORY_REFUSED }
        fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { self.refused.take() }
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &AssetId) {}
        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            if self.refuse && !packet.dabs.is_empty() { self.refused = Some(self.drawn.refusal(packet.operation())); return Err(MEMORY_REFUSED); }
            self.drawn.record(packet);
            for batch in packet.dab_batches.iter().filter(|batch| batch.dab_count != 0) {
                if self.contacts.last() != Some(&batch.stroke_id) { self.contacts.push(batch.stroke_id); }
            }
            for (_, _, source) in packet.scene.artwork().paint.iter().filter(|(_, _, source)| packet.commit_rasters && source.raster.try_data().is_none()) {
                source.raster.publish(Ok(Default::default())).unwrap();
            }
            Ok(())
        }
    }
    for drew in [false, true] {
        let (mut worker, commands, _chrome, _reply) = channels(Default::default());
        worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
        let (report, in_flight) = (worker.report.clone(), worker.in_flight.clone());
        let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let view = ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let (mut input, consumer) = input_queue(64);
        let mut engine = CanvasEngine::new(worker, document, consumer, view, ViewTransform { revision: 0, surface_to_document: [1., 0., 0., 1., 0., 0.] }).unwrap();
        engine.set_brush(layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)).unwrap();
        let pen = |sequence: u64, phase: PenPhase, x: f32| PenEvent { device_id: 1, sequence, timestamp_ns: sequence * 1_000_000, view_revision: 0,
            surface_position: layer_core::Point { x, y: 12. }, pressure: 1., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY };
        let (mut renderer, mut pending) = (Refusing::default(), VecDeque::new());
        let draw = |renderer: &mut Refusing, pending: &mut VecDeque<Box<Frame>>| loop {
            let frame = match commands.try_recv() { Ok(Command::Frame(frame, _)) => Some(frame), Ok(_) => continue, Err(_) => None };
            let last = frame.is_none();
            let admitted = admit_frame(frame, pending, |frame| if frame.withdraw_refused(&report, None) { Ok(true) } else {
                match submit_frame(renderer, frame, &report, &mut Default::default()) {
                    std::task::Poll::Pending => Ok(false),
                    std::task::Poll::Ready(result) => result.map(|_| true),
                }
            }).expect("a memory refusal leaves the worker running");
            in_flight.fetch_sub(admitted, Ordering::AcqRel);
            if last { break; }
        };
        input.push(pen(1, PenPhase::Down, 4.)).unwrap();input.push(pen(2, PenPhase::Up, 20.)).unwrap();
        engine.render_frame().unwrap();draw(&mut renderer, &mut pending);
        let (document, checkpoint) = (engine.document().clone(), engine.checkpoint());
        assert!(engine.can_undo() && renderer.contacts.len() == 1, "the first contact commits");
        input.push(pen(3, PenPhase::Down, 6.)).unwrap();
        if drew { input.push(pen(4, PenPhase::Move, 12.)).unwrap(); }
        engine.render_frame_at(1_000_000_000).unwrap();
        if drew { draw(&mut renderer, &mut pending); }
        input.push(if drew { pen(5, PenPhase::Up, 18.) } else { pen(4, PenPhase::Move, 12.) }).unwrap();engine.render_frame_at(1_016_000_000).unwrap();
        assert_eq!(in_flight.load(Ordering::Acquire), 2 - usize::from(drew), "drew {drew}: the contact has a frame queued behind the one that will be refused");
        for (sequence, phase, x) in [(5, PenPhase::Up, 18.), (6, PenPhase::Down, 8.), (7, PenPhase::Up, 24.)].into_iter().skip(usize::from(drew)) { input.push(pen(sequence, phase, x)).unwrap(); }
        renderer.refuse = true;draw(&mut renderer, &mut pending);renderer.refuse = false;
        assert_eq!((in_flight.load(Ordering::Acquire), pending.len(), renderer.contacts.len()), (0, 0, 1 + usize::from(drew)), "drew {drew}: the refused frame and the frame queued behind it are dropped undrawn");
        let mut told = 0;
        for frame in 2..12 {
            let refusals = engine.metrics().stroke_memory_refusals;
            engine.render_frame_at(frame * 1_000_000_000).unwrap();
            told += usize::from(engine.metrics().stroke_memory_refusals != refusals);
            draw(&mut renderer, &mut pending);
        }
        assert_eq!(told, 1, "drew {drew}: the UI thread is told of the refusal once");
        assert!(!engine.has_pending_input() && !engine.has_active_stroke() && !engine.has_pending_document_edits(), "the refused contact's remaining samples are consumed");
        assert_eq!(renderer.contacts.len(), 2 + usize::from(drew), "drew {drew}: the same renderer paints the next contact");
        for _ in 0..=usize::from(drew) { assert!(engine.undo().unwrap(), "drew {drew}: a contact that drew before its refusal commits what it drew"); }
        assert!(engine.document().artwork == document.artwork && engine.checkpoint() == checkpoint && !engine.backend().has_pending_submission(),
            "drew {drew}: undoing returns to the drawing before the refused contact");
    }
}

#[test]
fn a_dropped_frame_fails_only_the_roots_no_earlier_frame_carries() {
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    let mut document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let landing = layer_core::raster::RasterRevision::pending();
    document.apply(layer_core::Edit::SetRaster { target: document.working.target.unwrap(), revision: landing.clone() }).unwrap();
    overlay_packet(&mut worker, &document).unwrap();
    let carrier = queued_frame(&commands);
    overlay_packet(&mut worker, &document).unwrap();
    drop(queued_frame(&commands));
    assert!(landing.try_data().is_none(), "a later frame cannot fail a root an earlier frame still carries");
    drop(carrier);
    assert!(landing.failed(), "the frame that carries the root resolves it when it is abandoned");
}

#[test]
fn an_undrawn_stroke_refused_after_it_lifted_fails_its_root_when_the_ui_takes_the_refusal() {
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    let mut document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let target = document.working.target.unwrap();
    let lifted = layer_core::raster::RasterRevision::pending();
    document.apply(layer_core::Edit::SetRaster { target, revision: lifted.clone() }).unwrap();
    let style = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), layer_core::StrokeTool::Brush);
    let end = DabBatch { preview_end: None, stroke_id: layer_core::StrokeId(7), target, kind: layer_render::DabBatchKind::Persistent,
        stroke_start: false, stroke_end: true, held_preview: false, first_dab: 0, dab_count: 0, first_stroke_dab: 0, style, damage: Default::default() };
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    worker.submit(FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: std::slice::from_ref(&end), restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let carrier = queued_frame(&commands);
    worker.report.refuse(Refusal { number: 0, stroke: layer_core::StrokeId(7), drawn: 0, hits: 0, steps: false });
    assert!(lifted.try_data().is_none(), "the queued stroke end still carries the root");
    assert_eq!(worker.take_refused_stroke(), Some(layer_render::Refusal { stroke: layer_core::StrokeId(7), drawn: 0, hits: 0 }));
    assert!(lifted.failed(), "the refused stroke's root has failed by the time the UI recovers from the refusal");
    drop(carrier);
}

#[test]
fn a_surface_validation_failure_names_the_device_error_behind_it() {
    let watch = layer_host::DeviceWatch::default();
    watch.report_lost("Canvas GPU stopped (Unknown): counter sample buffer refused");
    assert_eq!(surface_validation_failure(&watch), "Canvas surface validation failed: Canvas GPU stopped (Unknown): counter sample buffer refused");
}

#[test]
fn trimming_a_refused_stroke_keeps_the_ink_of_the_stroke_that_survives() {
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let target = document.working.target.unwrap();
    let style = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), layer_core::StrokeTool::Brush);
    let dabs = [layer_render::Dab::second_tip(layer_core::Point { x: 4., y: 4. }, [2.; 2], [1., 0.], 0, 0.); 2];
    let batch = |stroke: u64, first_dab: u32| DabBatch { preview_end: None, stroke_id: layer_core::StrokeId(stroke), target, kind: layer_render::DabBatchKind::Persistent,
        stroke_start: first_dab == 0, stroke_end: first_dab == 0, held_preview: false, first_dab, dab_count: 1, first_stroke_dab: 0, style: style.clone(), damage: Default::default() };
    let survivor = layer_render::InkMark { stroke: layer_core::StrokeId(8), through_ns: 40 };
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    worker.set_ink(InkFrame { mark: Some(survivor), canvas_update: true, final_stroke: Some(layer_core::StrokeId(7)) });
    worker.submit(FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &dabs, dab_batches: &[batch(7, 0), batch(8, 1)], restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut carrier = queued_frame(&commands);
    assert_eq!(carrier.refuse(&worker.report, layer_render::Refusal { stroke: layer_core::StrokeId(7), drawn: 0, hits: 0 }), std::task::Poll::Ready(true));
    assert_eq!(carrier.ink, InkFrame { mark: Some(survivor), canvas_update: true, final_stroke: None });
}

#[test]
fn a_refused_stroke_fails_only_its_own_root_and_not_a_refresh_in_the_same_packet() {
    use layer_core::authored::{Occurrence, OccurrenceContent, PaintSource, PortableId};
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    let mut document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let refreshed = document.working.target.unwrap();
    let source = document.artwork.paint.insert(PortableId::random(), PaintSource { domain: document.composition().size,
        base: None, raster: Default::default(), operations: Default::default() }).unwrap();
    let occurrence = document.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(source), "Ink")).unwrap();
    document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.insert(0, occurrence);
    let working = document.working.clone();
    document = layer_core::Document::from_artwork(document.artwork.clone()).unwrap();
    document.working = working;
    let stroked = SourceTarget::Paint(source);
    let [refresh, lifted] = [layer_core::raster::RasterRevision::pending(), layer_core::raster::RasterRevision::pending()];
    document.apply(layer_core::Edit::SetRaster { target: refreshed, revision: refresh.clone() }).unwrap();
    document.apply(layer_core::Edit::SetRaster { target: stroked, revision: lifted.clone() }).unwrap();
    let style = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), layer_core::StrokeTool::Brush);
    let end = DabBatch { preview_end: None, stroke_id: layer_core::StrokeId(7), target: stroked, kind: layer_render::DabBatchKind::Persistent,
        stroke_start: false, stroke_end: true, held_preview: false, first_dab: 0, dab_count: 0, first_stroke_dab: 0, style, damage: Default::default() };
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    worker.submit(FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: std::slice::from_ref(&end), restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let carrier = queued_frame(&commands);
    worker.report.refuse(Refusal { number: 0, stroke: layer_core::StrokeId(7), drawn: 0, hits: 0, steps: false });
    assert_eq!(worker.take_refused_stroke(), Some(layer_render::Refusal { stroke: layer_core::StrokeId(7), drawn: 0, hits: 0 }));
    assert!(lifted.failed(), "the refused stroke's own root fails");
    assert!(refresh.try_data().is_none(), "a refresh of another layer in the same packet keeps its own owner");
    let mut carrier = carrier;
    assert_eq!(carrier.refuse(&worker.report, layer_render::Refusal { stroke: layer_core::StrokeId(7), drawn: 0, hits: 0 }), std::task::Poll::Ready(false));
    let mut carrier_roots = PendingRasters::default();
    carrier_roots.0.append(&mut carrier.pending_rasters.0);
    drop(carrier);
    assert!(refresh.try_data().is_none(), "abandoning the refused carrier leaves the refresh to a later frame");
    worker.submit(FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut later = queued_frame(&commands);
    later.pending_rasters.take(&mut carrier_roots, later.scene.view(), later.stamp_publication.as_ref());
    assert!(later.pending_rasters.0.iter().any(|(raster, _)| *raster == refresh), "the next frame that captures the refresh carries it");
    drop(later);
    assert!(refresh.failed(), "the refresh fails with the frame that last carried it");
}

#[test]
fn a_contact_queued_behind_a_refused_stroke_end_keeps_its_dabs_and_the_refused_stroke_keeps_what_it_drew() {
    use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};
    #[derive(Default)]
    struct Refusing { refuse: bool, drawn: Vec<(layer_core::StrokeId, u32)>, ink: layer_render::DrawnInk, refused: Option<layer_render::Refusal> }
    impl CanvasRenderer for Refusing {
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        type Error = BackendError;
        fn is_memory_refusal(error: &Self::Error) -> bool { *error == MEMORY_REFUSED }
        fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { self.refused.take() }
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &AssetId) {}
        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            if self.refuse && !packet.dabs.is_empty() { self.refuse = false; self.refused = Some(self.ink.refusal(packet.operation())); return Err(MEMORY_REFUSED); }
            self.ink.record(packet);
            self.drawn.extend(packet.dab_batches.iter().filter(|batch| batch.dab_count != 0).map(|batch| (batch.stroke_id, batch.dab_count)));
            for (_, _, source) in packet.scene.artwork().paint.iter().filter(|(_, _, source)| packet.commit_rasters && source.raster.try_data().is_none()) {
                source.raster.publish(Ok(Default::default())).unwrap();
            }
            Ok(())
        }
    }
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    let (report, in_flight) = (worker.report.clone(), worker.in_flight.clone());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let view = ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let (mut input, consumer) = input_queue(64);
    let mut engine = CanvasEngine::new(worker, document, consumer, view, ViewTransform { revision: 0, surface_to_document: [1., 0., 0., 1., 0., 0.] }).unwrap();
    engine.set_brush(layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)).unwrap();
    let pen = |sequence: u64, phase: PenPhase, x: f32| PenEvent { device_id: 1, sequence, timestamp_ns: sequence * 1_000_000, view_revision: 0,
        surface_position: layer_core::Point { x, y: 12. }, pressure: 1., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY };
    let (mut renderer, mut pending) = (Refusing::default(), VecDeque::new());
    let draw = |renderer: &mut Refusing, pending: &mut VecDeque<Box<Frame>>| loop {
        let frame = match commands.try_recv() { Ok(Command::Frame(frame, _)) => Some(frame), Ok(_) => continue, Err(_) => None };
        let last = frame.is_none();
        let admitted = admit_frame(frame, pending, |frame| if frame.withdraw_refused(&report, None) { Ok(true) } else {
            match submit_frame(renderer, frame, &report, &mut Default::default()) {
                std::task::Poll::Pending => Ok(false),
                std::task::Poll::Ready(result) => result.map(|_| true),
            }
        }).expect("a memory refusal leaves the worker running");
        in_flight.fetch_sub(admitted, Ordering::AcqRel);
        if last { break; }
    };
    let dabs = |renderer: &Refusing, stroke: layer_core::StrokeId| renderer.drawn.iter().filter(|(id, _)| *id == stroke).map(|(_, count)| count).sum::<u32>();
    input.push(pen(1, PenPhase::Down, 4.)).unwrap();input.push(pen(2, PenPhase::Up, 20.)).unwrap();
    engine.render_frame().unwrap();draw(&mut renderer, &mut pending);
    let checkpoint = engine.checkpoint();
    input.push(pen(3, PenPhase::Down, 6.)).unwrap();input.push(pen(4, PenPhase::Move, 12.)).unwrap();
    engine.render_frame_at(1_000_000_000).unwrap();draw(&mut renderer, &mut pending);
    let refused = renderer.drawn.last().unwrap().0;
    let drew = dabs(&renderer, refused);
    for (sequence, phase, x) in [(5, PenPhase::Up, 18.), (6, PenPhase::Down, 8.), (7, PenPhase::Move, 16.)] { input.push(pen(sequence, phase, x)).unwrap(); }
    engine.render_frame().unwrap();engine.render_frame().unwrap();
    assert_eq!(in_flight.load(Ordering::Acquire), 2, "the refused contact's stroke end and the next contact's first dabs are both queued");
    renderer.refuse = true;draw(&mut renderer, &mut pending);
    assert!(!renderer.refuse, "the stroke end's frame is refused");
    let next = renderer.drawn.last().map(|(id, _)| *id).filter(|id| *id != refused).expect("the next contact's queued dabs are drawn");
    let queued = dabs(&renderer, next);
    input.push(pen(8, PenPhase::Up, 24.)).unwrap();
    let mut told = 0;
    for frame in 2..10 {
        let refusals = engine.metrics().stroke_memory_refusals;
        engine.render_frame_at(frame * 1_000_000_000).unwrap();
        told += usize::from(engine.metrics().stroke_memory_refusals != refusals);
        draw(&mut renderer, &mut pending);
    }
    assert_eq!(told, 1, "the painter is told once");
    assert!(!engine.has_pending_input() && !engine.has_active_stroke() && !engine.has_pending_document_edits(), "both contacts finish");
    assert_eq!(dabs(&renderer, refused), drew, "the refused contact keeps exactly the dabs it drew");
    assert!(dabs(&renderer, next) >= queued, "the next contact keeps every dab it queued");
    assert!(engine.undo().unwrap() && engine.undo().unwrap() && engine.checkpoint() == checkpoint, "each contact is one history entry");
}

fn timed_packet(document: &layer_core::Document) -> FramePacket<'_> {
    FramePacket {
        time_seconds: 0., view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
        document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: false, commit_rasters: true,
        composite_all: false, blend_space: Default::default(),
    }
}

#[test]
fn a_frame_held_in_present_times_only_its_own_work_for_the_start_lead() {
    let mut harness = QuietWorker::start([256, 256], false);
    let (clock, monotonic_ns) = (harness.worker.clock.clone(), harness.worker.platform.monotonic_ns);
    let (period, latch) = (50_000_000, 2_000_000);
    let vblank = monotonic_ns() + period;
    clock.set_present_timing(PresentTiming::Vsync);
    clock.observe(vblank, period);
    clock.observe_target(vblank, vblank - latch, period);
    harness.present_ms.store(40, Ordering::Release);
    for frame in 1..=3 {
        let now = monotonic_ns();
        harness.worker.aim_frame(now, Some(crate::pacing::Scheduled { start_ns: now, lead: crate::pacing::Lead { stroke: false, ns: clock.lead(period, false) }, refresh_ns: clock.grid().unwrap().after_lead(now, clock.lead(period, false)) }), false);
        harness.view.document_to_surface[4] = frame as f32;
        harness.submit_doc(&[], false);
        harness.presented_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while clock.lead(period, false) == latch + period && std::time::Instant::now() < deadline {
        let _ = harness.worker.ready();
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(5));
    }
    let work = clock.lead(period, false) - latch;
    harness.stop();
    assert!(work != period && work < 40_000_000, "a frame held 40 ms in present measured {work} ns of work");
}

fn first_preview_at_the_gpu_worker_boundary(pattern: bool, fit: bool) {
    let extent = [1100, 700];
    let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames {paint:"First stroke".into(),paper:"Paper".into()});
    let target = document.working.target.unwrap();
    if pattern {
        let SourceTarget::Paint(handle) = target else {unreachable!()};
        document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, |x,y| [
                if (x/5+y/7)%2==0 {40}else {220}, if (x/13+y/17)%2==0 {40}else {220},
                if (x/2+y/3)%2==0 {40}else {220}, 255]).into()));
    }
    let view = if fit {ViewState {width_px:330,height_px:210,document_to_surface:[0.2976,0.,0.,0.2976,1.,1.]}}
        else {ViewState {width_px:extent[0],height_px:extent[1],document_to_surface:[1.,0.,0.,1.,0.,0.]}};
    let (mut worker, commands, _chrome, _reply) = channels(document.composition().color);
    let (in_flight, report) = (worker.in_flight.clone(), worker.report.clone());
    let mut next_frame=|reset| {
        overlay_packet(&mut worker,&document).unwrap();
        let mut frame=queued_frame(&commands);frame.extent=extent;frame.view=view;frame.reset=reset;frame.composite=reset;frame
    };
    let mut renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    renderer.resize_surface(view.width_px,view.height_px).unwrap();
    let execute = |renderer:&mut WgpuRasterizer, frame:Box<Frame>| {
        let deadline=std::time::Instant::now()+layer_core::raster::CAPTURE_TIMEOUT;
        let mut frame=Some(frame);let mut pending=VecDeque::new();
        loop {
            renderer.poll_pending(view).unwrap();
            let admitted=admit_frame(frame.take(),&mut pending,|frame| {
                if !renderer.can_submit() {return Ok(false);}
                match submit_frame(renderer,frame,&report,&mut Default::default()) {
                    std::task::Poll::Pending=>Ok(false),
                    std::task::Poll::Ready(result)=>result.map(|_|true),
                }
            }).unwrap();
            if admitted!=0 {in_flight.fetch_sub(admitted,Ordering::Release);}
            renderer.wait_idle().unwrap();
            if pending.is_empty() {return;}
            assert!(std::time::Instant::now()<deadline,"GPU worker frame dependencies must become ready");
            std::thread::yield_now();
        }
    };
    execute(&mut renderer,next_frame(true));
    let deadline=std::time::Instant::now()+layer_core::raster::CAPTURE_TIMEOUT;
    while !renderer.settled() {
        execute(&mut renderer,next_frame(false));
        assert!(std::time::Instant::now()<deadline,"initial worker picture must settle");
    }
    let before=renderer.readback_srgb_rgba8().unwrap();
    let dab=Dab {center:layer_core::Point {x:200.,y:300.},radii:[60.;2],rotation:[1.,0.],dilution: 0.0, motion:[0.;2],
        color_rgba_linear:[0.9,0.02,0.1,0.8],flow:1.,hardness:1.,texture_sign:[1.;2],material:[0.,0.,1.,0.],
        previous:[0.;4],contact:[0.;4],previous_contact:[0.;4],live:Default::default()};
    let style=layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),layer_core::StrokeTool::Brush);
    for kind in [layer_render::DabBatchKind::Preview,layer_render::DabBatchKind::Persistent] {
        let mut frame=next_frame(false);frame.dabs=vec![dab].into();
        frame.batches=vec![DabBatch {preview_end:None,stroke_id:layer_core::StrokeId(1),target,kind,
            stroke_start:true,stroke_end:true,held_preview:false,first_dab:0,dab_count:1,first_stroke_dab:0,style:style.clone(),damage:dab.bounds()}];
        execute(&mut renderer,frame);
    }
    assert_ne!(renderer.readback_srgb_rgba8().unwrap(),before,"the admitted first stroke must change the worker's artwork");
}

#[test]
fn gpu_worker_first_preview_stroke_blank_native() {first_preview_at_the_gpu_worker_boundary(false,false);}
#[test]
fn gpu_worker_first_preview_stroke_blank_fit() {first_preview_at_the_gpu_worker_boundary(false,true);}
#[test]
fn gpu_worker_first_preview_stroke_pattern_native() {first_preview_at_the_gpu_worker_boundary(true,false);}
#[test]
fn gpu_worker_first_preview_stroke_pattern_fit() {first_preview_at_the_gpu_worker_boundary(true,true);}

#[test]
fn canvas_transition_coalesces_into_submitted_frame_without_extra_command() {
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let report = worker.report.clone();
    let in_flight = worker.in_flight.clone();
    let mut session = layer_ui::UiSession::blank_localized(
        worker,
        [640, 480],
        layer_ui::Platform::Gtk,
        layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )
    .unwrap();
    let drain = || {
        let mut out = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if matches!(command, Command::Frame(..)) {
                in_flight.fetch_sub(1, Ordering::Release);
            }
            out.push(command);
        }
        out
    };
    let _ = drain();
    report.showing_drawing.store(true, Ordering::Release);
    report.showing_navigator.store(true, Ordering::Release);
    session.frame(1_000_000_000, 1_000_000_000).unwrap();
    let _ = drain();

    in_flight.store(CanvasPlatform::test().frames_in_flight, Ordering::Release);
    session.frame(1_050_000_000, 1_050_000_000).unwrap();
    let backpressured = drain();
    assert!(!backpressured.iter().any(|command| matches!(command, Command::Frame(..))));
    assert!(backpressured.iter().any(|command| matches!(
        command,
        Command::CanvasTransition(fade) if fade.drawing.is_none() && fade.navigator.is_some_and(|a| (a - 8. / 27.).abs() < 1e-6)
    )));
    in_flight.store(0, Ordering::Release);

    session.pen(layer_engine::PenEvent {
        device_id: 1,
        sequence: 1,
        timestamp_ns: 1_075_000_000,
        view_revision: session.state().camera.revision,
        surface_position: layer_core::Point { x: 320., y: 240. },
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase: layer_engine::PenPhase::Down,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    session.frame(1_075_000_000, 1_075_000_000).unwrap();
    let queued = drain();
    let mut frames = Vec::new();
    let mut transitions = Vec::new();
    for command in queued {
        match command {
            Command::Frame(frame, _) => frames.push(frame),
            Command::CanvasTransition(fade) => transitions.push(fade),
            _ => {}
        }
    }
    assert_eq!(frames.len(), 1);
    assert!(transitions.is_empty());
    assert_eq!(
        frames[0].canvas_transition,
        layer_render::CanvasFade {
            drawing: None,
            navigator: Some(0.125),
        }
    );

    let (mut nav_worker, nav_commands, _nav_chrome, _nav_reply) = channels(Default::default());
    nav_worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let nav_report = nav_worker.report.clone();
    let nav_in_flight = nav_worker.in_flight.clone();
    let mut nav_session = layer_ui::UiSession::blank_localized(
        nav_worker,
        [640, 480],
        layer_ui::Platform::Gtk,
        layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )
    .unwrap();
    let drain_nav = || {
        let mut out = Vec::new();
        while let Ok(command) = nav_commands.try_recv() {
            if matches!(command, Command::Frame(..)) {
                nav_in_flight.fetch_sub(1, Ordering::Release);
            }
            out.push(command);
        }
        out
    };
    let _ = drain_nav();
    nav_report.showing_drawing.store(true, Ordering::Release);
    nav_session.frame(1_000_000_000, 1_000_000_000).unwrap();
    let _ = drain_nav();
    nav_report.showing_navigator.store(true, Ordering::Release);
    nav_session.frame(1_200_000_000, 1_200_000_000).unwrap();
    let _ = drain_nav();
    nav_session.pen(layer_engine::PenEvent {
        device_id: 1,
        sequence: 1,
        timestamp_ns: 1_275_000_000,
        view_revision: nav_session.state().camera.revision,
        surface_position: layer_core::Point { x: 360., y: 260. },
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase: layer_engine::PenPhase::Down,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    nav_session.frame(1_275_000_000, 1_275_000_000).unwrap();
    let nav_queued = drain_nav();
    let nav_frames: Vec<_> = nav_queued
        .iter()
        .filter_map(|command| match command {
            Command::Frame(frame, _) => Some(frame.canvas_transition),
            _ => None,
        })
        .collect();
    assert_eq!(
        nav_frames,
        vec![layer_render::CanvasFade {
            drawing: None,
            navigator: Some(0.125),
        }]
    );
    assert!(!nav_queued.iter().any(|command| matches!(command, Command::CanvasTransition(..))));
}

#[test]
fn render_worker_forwards_stamp_publication_and_display_and_tracks_settling() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        1536,
        1536,
        layer_core::DocumentNames {
            paint: "Paint".into(),
            paper: "Paper".into(),
        },
    );
    let target = document.working.target.unwrap();
    let unpublished = layer_core::raster::RasterRevision::pending();
    let (mut worker, commands, _chrome, _reply) = channels(document.composition().color);
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    let style = layer_render::DabStyle::for_brush(
        &layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush),
        layer_core::StrokeTool::Brush,
    );
    assert!(style.is_stamp());
    let dabs: Vec<Dab> = (0..6)
        .flat_map(|row| {
            (0..6).map(move |col| Dab {
                center: layer_core::Point {
                    x: 128. + col as f32 * 256.,
                    y: 128. + row as f32 * 256.,
                },
                radii: [24.; 2],
                rotation: [1., 0.],
                dilution: 0.0, motion: [0.; 2],
                color_rgba_linear: [0.8, 0.2, 0.1, 1.0],
                flow: 1.0,
                hardness: 0.8,
                texture_sign: [1.; 2],
                material: [0., 0., 1., 0.],
                previous: [0.; 4],
                contact: [0.; 4],
                previous_contact: [0.; 4],
                live: Default::default(),
            })
        })
        .collect();
    let batch = DabBatch {
        preview_end: None,
        stroke_id: layer_core::StrokeId(1),
        target,
        kind: layer_render::DabBatchKind::Persistent,
        stroke_start: true,
        stroke_end: true,
        held_preview: false,
        first_dab: 0,
        dab_count: dabs.len() as u32,
        first_stroke_dab: 0,
        style,
        damage: layer_core::Rect {
            min: layer_core::Point { x: 0., y: 0. },
            max: layer_core::Point { x: 1536., y: 1536. },
        },
    };
    let packet = FramePacket {
        document_extent: [1536, 1536],
        view: ViewState {
            width_px: 1536,
            height_px: 1536,
            document_to_surface: [1., 0., 0., 1., 0., 0.],
        },
        dabs: &dabs,
        dab_batches: &[batch],
        stamp_publication: Some((target, &unpublished)),
        ..timed_packet(&document)
    };
    assert_eq!(
        worker.submit_when_ready(packet, None),
        std::task::Poll::Ready(Ok(()))
    );
    assert!(worker.has_pending_submission());
    let display = layer_render::StampDisplay {
        hidden: Some(layer_core::StrokeId(1)),
    };
    worker.set_stamp_display(display);
    worker.set_stamp_display(display);
    unpublished.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    assert!(!worker.has_pending_submission());
    let drained: Vec<_> = commands.try_iter().collect();
    assert!(drained.iter().any(|c| matches!(c, Command::Frame(frame, _) if frame.stamp_publication.as_ref().is_some_and(|(t, r)| *t == target && r.identity() == unpublished.identity()))));
    assert_eq!(drained.iter().filter(|c| matches!(c, Command::StampDisplay(d) if *d == display)).count(), 1);
}

#[test]
fn gtk_one_page_stroke_early_undo_keeps_settled_prefix_capturable_until_worker_publishes() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        256,
        256,
        layer_core::DocumentNames {
            paint: "Paint".into(),
            paper: "Paper".into(),
        },
    );
    let target = document.working.target.unwrap();
    let s0_id = document.target_raster(target).unwrap().identity();
    let (mut worker, commands, _chrome, _reply) = channels(document.composition().color);
    let report = worker.report.clone();
    let in_flight = worker.in_flight.clone();
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    let mut session = layer_ui::UiSession::new(worker, document, [256, 256], layer_ui::Platform::Gtk).unwrap();
    session
        .dispatch(layer_ui::UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::Feedback,
                value: layer_ui::PreferenceValue::Bool(false),
            },
        })
        .unwrap();
    session
        .dispatch(layer_ui::UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 })
        .unwrap();
    session.dispatch(layer_ui::UiAction::SetBrushSize { value: 24.0 }).unwrap();
    let doc_snap = session.engine().document().clone();
    let brush_snap = session.engine().brush().clone();
    session.renderer_mut().prepare_startup(doc_snap, brush_snap, false).unwrap();
    session.renderer_mut().startup.brush_ready = true;
    session.frame(10_000_000, 10_000_000).unwrap();
    for _ in commands.try_iter() {}
    in_flight.store(0, Ordering::Release);
    report.settled.store(true, Ordering::Release);

    let [a, b, c, d, x0, y0] = session.camera().document_to_surface();
    let rev = session.camera().revision;
    session.pen(layer_engine::PenEvent {
        device_id: 1,
        sequence: 1,
        timestamp_ns: 20_000_000,
        view_revision: rev,
        phase: layer_engine::PenPhase::Down,
        tool: layer_engine::ToolKind::Pen,
        surface_position: layer_core::Point { x: a * 64.0 + c * 64.0 + x0, y: b * 64.0 + d * 64.0 + y0 },
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    session.pen(layer_engine::PenEvent {
        device_id: 1,
        sequence: 2,
        timestamp_ns: 30_000_000,
        view_revision: rev,
        phase: layer_engine::PenPhase::Up,
        tool: layer_engine::ToolKind::Pen,
        surface_position: layer_core::Point { x: a * 128.0 + c * 64.0 + x0, y: b * 128.0 + d * 64.0 + y0 },
        pressure: 0.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    session.frame(30_000_000, 30_000_000).unwrap();

    let (held_frame, pub_rev) = commands
        .try_iter()
        .find_map(|cmd| match cmd {
            Command::Frame(frame, _) => {
                let rev = frame.stamp_publication.as_ref()?.1.clone();
                Some((frame, rev))
            }
            _ => None,
        })
        .expect("one-page terminal stroke frame carries stamp publication");
    assert!(pub_rev.try_data().is_none());
    assert_eq!(session.engine().document().target_raster(target).unwrap().identity(), s0_id);

    session
        .dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Undo })
        .unwrap();
    assert!(!session.recovery_document().busy);
    assert!(session.capture_session().is_ok());
    assert!(session.command(layer_ui::CommandId::Redo).enabled);

    let descriptor = session.engine().document().composition().color.paint_descriptor();
    let pixels = [40u8, 80, 120, 255].repeat((layer_core::raster::TILE_SIZE * layer_core::raster::TILE_SIZE) as usize);
    let painted = layer_core::raster::RasterTile::backed(layer_core::raster::TileBlob::encode(descriptor, &pixels).unwrap());
    let key = layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [0, 0] };
    pub_rev.publish(Ok(layer_core::raster::RasterData { tiles: [(key, painted)].into_iter().collect(), watercolor: None })).unwrap();
    drop(held_frame);
    in_flight.store(0, Ordering::Release);
    session.frame(46_000_000, 46_000_000).unwrap();
    assert_eq!(session.engine().document().target_raster(target).unwrap().identity(), s0_id);
    assert_eq!(session.engine().undo_len(), 0);
    assert_eq!(session.engine().redo_len(), 1);
    assert!(session.capture_session().is_ok());
}

#[test]
fn frames_idle_waits_for_worker_settled_pending_work_and_settling_submission() {
    let (mut worker, _commands, _chrome, _reply) = channels(Default::default());
    assert!(!worker.frames_idle(), "unsettled worker is not idle before reporting settled");

    worker.report.settled.store(true, Ordering::Release);
    assert!(worker.frames_idle());

    worker.report.pending_work.store(true, Ordering::Release);
    assert!(!worker.frames_idle(), "worker with pending display work is not idle");
    worker.report.pending_work.store(false, Ordering::Release);
    assert!(worker.frames_idle());

    worker.report.settled.store(false, Ordering::Release);
    assert!(!worker.frames_idle(), "worker with unsettled display or presentation is not idle");
    worker.report.settled.store(true, Ordering::Release);
    assert!(worker.frames_idle());

    worker.settling_roots.push(layer_core::raster::RasterRevision::pending());
    assert!(!worker.frames_idle(), "worker with a pending cooperative merge is not idle");
    worker.settling_roots.clear();
    assert!(worker.frames_idle());

    worker.in_flight.store(1, Ordering::Release);
    assert!(!worker.frames_idle(), "worker with an in-flight frame is not idle");
    worker.in_flight.store(0, Ordering::Release);
    assert!(worker.frames_idle());
}

#[test]
fn a_launch_frame_that_became_ready_stays_due_until_requested_and_a_withdrawn_one_until_cancelled() {
    let (mut worker, commands, _chrome, _reply) = channels(Default::default());
    assert!(!worker.launch_request_due(None));
    assert!(worker.launch_request_due(Some(7)), "a launch frame that became ready since the owner's last frame is due");
    worker.request_launch_frame(Some(7), 1).unwrap();
    assert!(matches!(commands.try_recv(), Ok(Command::LaunchFrame(Some(_)))));
    assert!(!worker.launch_request_due(Some(7)));
    assert!(worker.launch_request_due(Some(8)), "a changed launch frame is due again");
    assert!(worker.launch_request_due(None), "a launch frame that is no longer ready is due to be withdrawn");
}

#[test]
fn frames_idle_waits_until_the_worker_has_handled_every_sent_command() {
    let (worker, commands, _chrome, _reply) = channels(Default::default());
    worker.report.settled.store(true, Ordering::Release);
    worker.send(Command::Wake).unwrap();
    assert!(!worker.frames_idle(), "a command the worker has not handled keeps it busy");
    let commands = CommandInbox::new(commands, Arc::new(PreparationSignal::new(test_waker())));
    let receive = || matches!(preparation_command(&commands, false, &worker.report), PreparationCommand::Command(_));
    assert!(receive());
    assert!(!worker.frames_idle(), "a command being handled keeps the worker busy");
    assert!(!receive());
    assert!(worker.frames_idle(), "an empty queue after handling makes the worker idle");
}

#[test]
fn frames_drawn_does_not_wait_for_the_renderer_to_settle() {
    let (mut worker, _commands, _chrome, _reply) = channels(Default::default());
    worker.report.pending_work.store(true, Ordering::Release);
    worker.report.settling.store(true, Ordering::Release);
    worker.settling_roots.push(layer_core::raster::RasterRevision::pending());
    assert!(!worker.frames_idle());
    assert!(worker.frames_drawn(), "a worker with no frame in flight has drawn its frames while refinement, presentation shaders or merges are still pending");

    worker.in_flight.store(1, Ordering::Release);
    assert!(!worker.frames_drawn(), "an in-flight frame is not drawn");
}

#[test]
fn async_region_reply_demands_frame_work_until_consumed() {
    let (mut worker, _commands, _chrome, reply) = channels(Default::default());
    let generation = worker.region_generation;
    assert_eq!(worker.next_frame(), FrameDemand::Wait);

    reply
        .send(Reply::Region(
            generation,
            Err("region cancelled".into()),
        ))
        .unwrap();
    let _ = worker.ready();
    assert_eq!(worker.next_frame(), FrameDemand::Work);
    assert!(worker.take_region().is_some());
    assert_eq!(worker.next_frame(), FrameDemand::Wait);
}

type PresentedTexels = Arc<std::sync::Mutex<Option<Vec<[[u8; 4]; 2]>>>>;

fn read_texel<const BYTES: usize>(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, [x, y]: [u32; 2]) -> [u8; BYTES] {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("presented texel"), size: BYTES as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: None, rows_per_image: None } },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buffer.slice(..).get_mapped_range().unwrap()[..BYTES].try_into().unwrap()
}

struct HdrScreen {
    output: HdrOutput,
    color: std::sync::Mutex<(u64, layer_color::screen::ScreenColor)>,
    shown: std::sync::Mutex<f32>,
}
struct HdrParent(mpsc::Sender<()>, Arc<HdrScreen>);
impl CanvasParent for HdrParent {
    fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        Ok(Box::new(QuietSurface {
            presented: self.0.clone(), pause_before_sleep: Arc::default(), present_ms: Arc::default(), initial_applied: false,
            initial_pending: AtomicBool::new(false), native_initial_callback: true, texels: Arc::default(), hdr: Some(self.1.clone()),
        }))
    }
}

struct QuietSurface {
    presented: mpsc::Sender<()>,
    pause_before_sleep: Arc<AtomicUsize>,
    present_ms: Arc<AtomicU64>,
    initial_applied: bool,
    initial_pending: AtomicBool,
    native_initial_callback: bool,
    texels: PresentedTexels,
    hdr: Option<Arc<HdrScreen>>,
}
impl CanvasSurface for QuietSurface {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        Some(wgpu::TextureFormat::Rgba8UnormSrgb)
    }
    fn on_offscreen_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, [width, height]: [u32; 2]) {
        if let Some(texels) = self.texels.lock().unwrap().as_mut() {
            texels.push([[0, 0], [width / 4, height / 2]].map(|texel| read_texel(device, queue, texture, texel)));
        }
        if let Some(hdr) = &self.hdr {
            let [low, high, ..]: [u8; 8] = read_texel(device, queue, texture, [width / 2, height / 2]);
            *hdr.shown.lock().unwrap() = layer_core::color::f16::from_le_bytes([low, high]).to_f32();
        }
    }
    fn on_offscreen_present(&mut self, _: [u32; 2]) {
        std::thread::sleep(Duration::from_millis(self.present_ms.load(Ordering::Acquire)));
        if self.native_initial_callback && self.initial_pending.swap(false, Ordering::AcqRel) {
            self.initial_applied = true;
        }
        let _ = self.presented.send(());
    }
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
    fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
    fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { Ok(self.hdr.as_ref().map(|hdr| hdr.output)) }
    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
    fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { Ok(crate::display_color::ViewColor::Srgb) }
    fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
    fn take_initial_commit(&mut self) -> bool { std::mem::take(&mut self.initial_applied) }
    fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { self.hdr.as_ref().map(|hdr| *hdr.color.lock().unwrap()).unwrap_or_default() }
    fn feedback_pending(&self) -> bool {
        let remaining = self.pause_before_sleep.load(Ordering::Acquire);
        if remaining > 0 && self.pause_before_sleep.compare_exchange(remaining, remaining - 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
    fn watching_display(&self) -> bool { false }
    fn set_clock(&mut self, _: Arc<FrameClock>) {}
    fn has_viewport(&self) -> bool { true }
    fn geometry(&mut self, _: Geometry) -> bool { false }
    fn initial_commit(&self) { self.initial_pending.store(true, Ordering::Release); }
    fn launch_frame(&self, completion: Arc<LaunchCompletion>) { completion.parent_committed(); }
    fn feedback(&mut self, _: u64, _: FrameFeedback) {}
    fn set_viewport_crop(&mut self, _: [u32; 2], _: OutputScale) {}
}
struct QuietParent(mpsc::Sender<()>, Arc<AtomicUsize>, Arc<AtomicU64>, bool, Arc<AtomicUsize>, PresentedTexels);
impl CanvasParent for QuietParent {
    fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        self.4.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(QuietSurface {
            presented: self.0.clone(),
            pause_before_sleep: self.1.clone(),
            present_ms: self.2.clone(),
            initial_applied: false,
            initial_pending: AtomicBool::new(false),
            native_initial_callback: self.3,
            texels: self.5.clone(),
            hdr: None,
        }))
    }
}

#[test]
fn inp_r6_a_switch_hands_the_parked_canvas_surface_to_the_incoming_worker() {
    struct LocalWake(mpsc::Sender<Box<dyn FnOnce() + Send>>, mpsc::Sender<()>);
    impl WakeHost for LocalWake {
        fn wake_canvas(&self) { let _ = self.1.send(()); }
        fn chrome_ready(&self, _: u64) { let _ = self.1.send(()); }
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { let _ = self.0.send(work); }
    }
    let wait = Duration::from_secs(30);
    let (presented, _) = mpsc::channel();
    let opened = Arc::new(AtomicUsize::new(0));
    let parent: Arc<dyn CanvasParent> = Arc::new(QuietParent(presented, Arc::default(), Arc::default(), false, opened.clone(), Arc::default()));
    let (local, local_work) = mpsc::channel();
    let (woke, woken) = mpsc::channel();
    let wake: Arc<dyn WakeHost> = Arc::new(LocalWake(local, woke));
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let start = |transition| {
        let platform = CanvasPlatform::test();
        let mut worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
            platform, parent.clone(), None, wake.clone(), Default::default(), localization.clone(), transition, None).unwrap();
        while !worker.ready().unwrap() { woken.recv_timeout(wait).unwrap(); }
        worker
    };
    let mut parked = start(None);
    let transition = CanvasTransition::new([1, 1]);
    let retired = Rc::new(Cell::new(false));
    parked.stop_for_switch(transition.clone()).on_complete({ let retired = retired.clone(); move || retired.set(true) });
    while !retired.get() { local_work.recv_timeout(wait).unwrap()(); }
    let mut incoming = start(Some(transition));
    assert_eq!(opened.load(Ordering::Acquire), 1, "the incoming worker reuses the parked canvas surface instead of opening a second one on its window");
    drop(incoming.stop());
}

struct GpuReportingLayer {
    opened: mpsc::Sender<wgpu::Device>,
    failed: mpsc::Sender<String>,
}

impl ComposedLayer for GpuReportingLayer {
    fn composes(&self) -> bool { false }
    fn latest(&self) -> Option<ComposedFrame> { None }
    fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
    fn present_with(&self, _: Arc<dyn PresentLayer>) {}
    fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> { Box::new(UncoveredOverlay) }
    fn canvas_gpu_opened(&self, _: &wgpu::Adapter, device: &wgpu::Device, _: &wgpu::Queue) { let _ = self.opened.send(device.clone()); }
    fn canvas_gpu_failed(&self, error: &str) { let _ = self.failed.send(error.to_owned()); }
}

fn start_reporting_worker(parent: impl CanvasParent + 'static) -> (RenderWorker, mpsc::Receiver<wgpu::Device>, mpsc::Receiver<String>) {
    let (opened, opened_rx) = mpsc::channel();
    let (failed, failed_rx) = mpsc::channel();
    let platform = CanvasPlatform::test();
    let worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
        platform, parent, None, Arc::new(NoopWake), Default::default(),
        layer_ui::Localizer::shared(layer_ui::UiLanguage::English), None, Some(Arc::new(GpuReportingLayer { opened, failed }))).unwrap();
    (worker, opened_rx, failed_rx)
}

#[test]
fn a_canvas_surface_that_cannot_be_created_reports_its_own_message_to_the_compositor() {
    struct FailingParent;
    impl CanvasParent for FailingParent {
        fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Err("The window surface could not be created".into())
        }
    }
    let (_worker, opened, failed) = start_reporting_worker(FailingParent);
    assert_eq!(failed.recv_timeout(Duration::from_secs(30)).as_deref(), Ok("The window surface could not be created"));
    assert!(opened.try_recv().is_err());
}

#[test]
fn a_canvas_that_opens_its_gpu_hands_the_compositor_that_device() {
    let (presented, _) = mpsc::channel();
    let (mut worker, opened, failed) = start_reporting_worker(QuietParent(presented, Arc::default(), Arc::default(), false, Arc::default(), Arc::default()));
    let device = opened.recv_timeout(Duration::from_secs(30)).expect("the canvas reports the device it opened");
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let process_gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    assert!(process_gpu.factory.device() == &device, "the compositor draws on the process GPU the canvas opened");
    assert!(failed.try_recv().is_err());
    drop(worker.stop());
}

struct QuietWorker {
    worker: RenderWorker,
    document: layer_core::Document,
    target: SourceTarget,
    extent: [u32; 2],
    view: ViewState,
    presented_rx: mpsc::Receiver<()>,
    woke_rx: mpsc::Receiver<()>,
    pause_before_sleep: Arc<AtomicUsize>,
    present_ms: Arc<AtomicU64>,
    canvas_frames: Arc<std::sync::Mutex<Vec<isize>>>,
    texels: PresentedTexels,
}

impl QuietWorker {
    fn start(extent: [u32; 2], prepare_regions: bool) -> Self {
        Self::start_with_viewport(extent, extent, prepare_regions, CanvasPlatform::test())
    }

    fn start_with_platform(extent: [u32; 2], prepare_regions: bool, platform: CanvasPlatform) -> Self {
        Self::start_with_viewport(extent, extent, prepare_regions, platform)
    }

    fn start_with_viewport(extent: [u32; 2], viewport: [u32; 2], prepare_regions: bool, platform: CanvasPlatform) -> Self {
        Self::start_with_first_present(extent, viewport, prepare_regions, platform, 0, None, |_| {})
    }

    fn start_until_chrome_ready(extent: [u32; 2], viewport: [u32; 2], prepare_regions: bool, platform: CanvasPlatform,
        epoch: u64, native_initial_callback: bool, chrome: Option<Arc<dyn ComposedLayer>>) -> Self {
        struct SignalWake(mpsc::Sender<()>, Arc<std::sync::Mutex<Vec<isize>>>);
        impl WakeHost for SignalWake {
            fn wake_canvas(&self) { let _ = self.0.send(()); }
            fn chrome_ready(&self, _: u64) { let _ = self.0.send(()); }
            fn brush_stamp(&self, _: u64) { let _ = self.0.send(()); }
            fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
            fn canvas_frame_queued(&self) { self.1.lock().unwrap().push(1); }
            fn canvas_frames_submitted(&self, frames: usize) { self.1.lock().unwrap().push(-(frames as isize)); }
        }

        let mut document = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Photo".into(), paper: "Paper".into() },
        );
        let target = document.working.target.unwrap();
        let SourceTarget::Paint(handle) = target else { unreachable!() };
        let half = extent[0] / 2;
        document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, move |x, y| {
                if (x + y) % 97 == 0 { [20, 20, 20, 255] }
                else if x < half { [200, 40, 40, 255] }
                else { [40, 40, 200, 255] }
            }).into(),
        ));
        let color = document.composition().color;
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let (presented_tx, presented_rx) = mpsc::channel();
        let (woke_tx, woke_rx) = mpsc::channel();
        let pause_before_sleep = Arc::new(AtomicUsize::new(0));
        let present_ms = Arc::new(AtomicU64::new(0));
        let canvas_frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let texels = PresentedTexels::default();
        let mut worker = RenderWorker::new_with_host(
            &ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)),
            ctk_loop::LoopStage(0),
            platform,
            QuietParent(presented_tx, pause_before_sleep.clone(), present_ms.clone(), native_initial_callback, Arc::default(), texels.clone()),
            None,
            Arc::new(SignalWake(woke_tx, canvas_frames.clone())),
            color,
            localization,
            None,
            chrome,
        ).unwrap();
        worker.geometry = Some(Geometry { epoch, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
        let view = ViewState { width_px: viewport[0], height_px: viewport[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let setup_deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !worker.ready().unwrap() {
            assert!(woke_rx.recv_timeout(setup_deadline.saturating_duration_since(std::time::Instant::now())).is_ok());
        }
        let startup_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        worker.prepare_startup(document.clone(), startup_brush, false).unwrap();
        loop {
            let _ = worker.ready().unwrap();
            if worker.startup.canvas_ready { break; }
            assert!(woke_rx.recv_timeout(setup_deadline.saturating_duration_since(std::time::Instant::now())).is_ok());
        }
        if prepare_regions {
            let source = layer_render::RegionSource::Scene {
                snapshot: document.snapshot(),
                scope: layer_core::SceneScope::Raw(target),
            };
            let refinement = layer_render::RegionRefinement {
                close_gaps: true,
                edges: layer_render::RegionEdges::LineMiddle,
                smooth_edges: false,
            };
            worker.prepare_regions(Some(&layer_render::RegionPreparation {
                source,
                reference_count: None,
                paper: None,
                tolerance: 0.,
                refinement,
                enclosed: false,
            }));
        }
        let mut harness = Self {
            worker,
            document,
            target,
            extent,
            view,
            presented_rx,
            woke_rx,
            pause_before_sleep,
            present_ms,
            canvas_frames,
            texels,
        };
        harness.submit_doc(&[], true);
        let chrome_status = harness.worker.chrome_status().clone();
        loop {
            let _ = harness.worker.ready().unwrap();
            if chrome_status.value.load(Ordering::Acquire) == CHROME_READY { break; }
            let remaining = setup_deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                let status = chrome_status.value.load(Ordering::Acquire);
                let dep = harness.worker.pending_dependency().unwrap().recv_timeout(Duration::from_secs(2)).ok();
                harness.stop();
                panic!("worker did not reach CHROME_READY: chrome={status} dep={dep:?}");
            }
            if harness.worker.in_flight.load(Ordering::Acquire) == 0
                && harness.worker.can_submit()
                && harness.worker.next_frame() == FrameDemand::Work
            {
                harness.submit_doc(&[], false);
            }
            let _ = harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(10)));
            while harness.woke_rx.try_recv().is_ok() {}
        }
        harness
    }

    fn start_with_first_present(extent: [u32; 2], viewport: [u32; 2], prepare_regions: bool, platform: CanvasPlatform,
        epoch: u64, chrome: Option<Arc<dyn ComposedLayer>>, on_first_present: impl FnOnce(&mut Self)) -> Self {
        let setup_deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut harness = Self::start_until_chrome_ready(extent, viewport, prepare_regions, platform, epoch, epoch == 0, chrome);
        harness.worker.start_chrome(0).unwrap();
        assert!(harness.presented_rx.recv_timeout(setup_deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "initial chrome did not present");
        on_first_present(&mut harness);
        harness.worker.send(Command::Wake).unwrap();
        loop {
            let _ = harness.worker.ready().unwrap();
            if harness.worker.frames_idle() && harness.worker.next_frame() != FrameDemand::Work { break; }
            let remaining = setup_deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                let in_fl = harness.worker.in_flight.load(Ordering::Acquire);
                let next = harness.worker.next_frame();
                harness.stop();
                panic!("initial document did not settle: in_fl={in_fl} next={next:?}");
            }
            if harness.worker.in_flight.load(Ordering::Acquire) == 0
                && harness.worker.can_submit()
                && harness.worker.next_frame() == FrameDemand::Work
            {
                harness.submit_doc(&[], false);
            }
            let _ = harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(10)));
            while harness.woke_rx.try_recv().is_ok() {}
        }
        while harness.presented_rx.try_recv().is_ok() {}
        while harness.woke_rx.try_recv().is_ok() {}
        harness
    }

    fn submit_doc(&mut self, restore: &[(SourceTarget, layer_core::raster::RasterRevision)], reset: bool) {
        self.worker.submit(FramePacket {
            time_seconds: 0.,
            view: self.view,
            document_extent: self.extent,
            scene: self.document.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: restore,
            stamp_publication: None,
            reset_layers: reset,
            commit_rasters: true,
            composite_all: reset,
            blend_space: Default::default(),
        }).unwrap();
    }

    fn stop(mut self) {
        self.pause_before_sleep.store(0, Ordering::Release);
        let retirement = self.worker.stop();
        let stop_until = std::time::Instant::now() + Duration::from_secs(5);
        while !retirement.is_complete() && std::time::Instant::now() < stop_until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn test_1_a_held_frame_defers_document_work_but_not_the_commits_and_wakes_it_waits_on() {
    for command in [Command::Stop, Command::CanvasTransition(Default::default()), Command::Hidden(true), Command::Wake, Command::PreparationReady] {
        assert!(!command.waits_behind_a_held_frame());
    }
    for command in [Command::FinishStartupCatalog, Command::RetireStrokeSources, Command::DisplayRate(60)] {
        assert!(command.waits_behind_a_held_frame());
    }
}

#[test]
fn a_new_view_is_shown_before_the_commands_behind_it() {
    let harness = QuietWorker::start([256, 256], false);
    harness.present_ms.store(300, Ordering::Release);
    harness.worker.send(Command::Present(None)).unwrap();
    for _ in 0..3 {
        harness.worker.send(Command::Wake).unwrap();
        harness.worker.send(Command::Present(None)).unwrap();
    }
    let shown = (0..4).filter(|_| harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok()).count();
    harness.stop();
    assert_eq!(shown, 4, "commands behind a view kept it from the screen");
}

struct PresentGate {
    state: std::sync::Mutex<(bool, u64)>,
    resume: std::sync::Condvar,
}

impl Default for PresentGate {
    fn default() -> Self {
        Self { state: std::sync::Mutex::new((false, 0)), resume: std::sync::Condvar::new() }
    }
}

impl PresentGate {
    fn arm_pause(&self) {
        self.state.lock().unwrap().0 = true;
    }

    fn step(&self) {
        let mut state = self.state.lock().unwrap();
        state.1 += 1;
        self.resume.notify_all();
    }

    fn release(&self) {
        self.state.lock().unwrap().0 = false;
        self.resume.notify_all();
    }

    fn wait_if_paused(&self) {
        let mut state = self.resume.wait_while(self.state.lock().unwrap(), |(paused, steps)| *paused && *steps == 0).unwrap();
        state.1 = state.1.saturating_sub(1);
    }
}

struct GatedQuietParent(QuietParent, Arc<PresentGate>);

impl CanvasParent for GatedQuietParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        struct GatedSurface(Box<dyn CanvasSurface>, Arc<PresentGate>);
        impl CanvasSurface for GatedSurface {
            fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { self.0.offscreen_format() }
            fn on_offscreen_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, extent: [u32; 2]) {
                self.0.on_offscreen_frame(device, queue, texture, extent);
            }
            fn on_offscreen_present(&mut self, extent: [u32; 2]) {
                self.0.on_offscreen_present(extent);
                self.1.wait_if_paused();
            }
            fn compositor_gpu(&mut self) -> Result<Option<String>, String> { self.0.compositor_gpu() }
            fn target(&self) -> wgpu::SurfaceTargetUnsafe { self.0.target() }
            fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { self.0.describe_hdr() }
            fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { self.0.compositor_describes_wide_color() }
            fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { self.0.describe_sdr() }
            fn dispatch(&mut self) -> Result<(), String> { self.0.dispatch() }
            fn take_initial_commit(&mut self) -> bool { self.0.take_initial_commit() }
            fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { self.0.screen_color() }
            fn feedback_pending(&self) -> bool { self.0.feedback_pending() }
            fn watching_display(&self) -> bool { self.0.watching_display() }
            fn set_clock(&mut self, clock: Arc<FrameClock>) { self.0.set_clock(clock); }
            fn has_viewport(&self) -> bool { self.0.has_viewport() }
            fn geometry(&mut self, geometry: Geometry) -> bool { self.0.geometry(geometry) }
            fn initial_commit(&self) { self.0.initial_commit(); }
            fn launch_frame(&self, completion: Arc<LaunchCompletion>) { self.0.launch_frame(completion); }
            fn feedback(&mut self, frame: u64, feedback: FrameFeedback) { self.0.feedback(frame, feedback); }
            fn set_viewport_crop(&mut self, extent: [u32; 2], scale: OutputScale) { self.0.set_viewport_crop(extent, scale); }
        }
        Ok(Box::new(GatedSurface(self.0.create_surface(clock)?, self.1.clone())))
    }
}

struct SettlingCaptureFixture {
    worker: RenderWorker,
    document: layer_core::Document,
    target: SourceTarget,
    brush: layer_core::BrushSnapshot,
    extent: [u32; 2],
    viewport: [u32; 2],
    unpublished: layer_core::raster::RasterRevision,
    presented_rx: mpsc::Receiver<()>,
    woke_rx: mpsc::Receiver<()>,
    texels: PresentedTexels,
    gate: Arc<PresentGate>,
    total_pages: usize,
}

impl SettlingCaptureFixture {
    fn start(initial_view: ViewState, cols: u32, rows: u32) -> Self {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey};
        struct SignalWake(mpsc::Sender<()>);
        impl WakeHost for SignalWake {
            fn wake_canvas(&self) { let _ = self.0.send(()); }
            fn chrome_ready(&self, _: u64) { let _ = self.0.send(()); }
            fn brush_stamp(&self, _: u64) { let _ = self.0.send(()); }
            fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
        }
        let total_pages = (cols * rows) as usize;
        let extent = [cols * TILE_SIZE, rows * TILE_SIZE];
        let viewport = [256, 256];
        let mut document = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let target = document.working.target.unwrap();
        let descriptor = RasterPlane::Color.descriptor(document.composition().color);
        let mut tile_visible = vec![0u8; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
        for y in 0..TILE_SIZE as usize {
            for x in 0..TILE_SIZE as usize {
                let off = (y * TILE_SIZE as usize + x) * 4;
                let px = if x < 128 { [200, 40, 40, 255] } else { [40, 40, 200, 255] };
                tile_visible[off..off + 4].copy_from_slice(&px);
            }
        }
        let visible_tile = RasterTile::backed(TileBlob::encode(descriptor, &tile_visible).unwrap());
        let mut initial_tiles = std::collections::BTreeMap::new();
        initial_tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, visible_tile);
        let SourceTarget::Paint(handle) = target else { unreachable!() };
        document.artwork.paint.get_mut(handle).unwrap().raster = RasterRevision::backed(RasterData { tiles: initial_tiles.into(), watercolor: None });

        let platform = CanvasPlatform::test();
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let (presented_tx, presented_rx) = mpsc::channel();
        let (woke_tx, woke_rx) = mpsc::channel();
        let texels = PresentedTexels::default();
        let gate = Arc::new(PresentGate::default());
        let parent = GatedQuietParent(
            QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), texels.clone()),
            gate.clone(),
        );
        let mut worker = RenderWorker::new_with_host(
            &ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)),
            ctk_loop::LoopStage(0),
            platform,
            parent,
            None,
            Arc::new(SignalWake(woke_tx)),
            document.composition().color,
            localization,
            None,
            None,
        ).unwrap();
        worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
        let setup_deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !worker.ready().unwrap() {
            assert!(woke_rx.recv_timeout(setup_deadline.saturating_duration_since(std::time::Instant::now())).is_ok());
        }
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        worker.prepare_startup(document.clone(), brush.clone(), false).unwrap();
        while !worker.paint_ready(&document, &brush, false) {
            assert!(std::time::Instant::now() < setup_deadline);
            let _ = worker.ready().unwrap();
            let _ = woke_rx.recv_timeout(Duration::from_millis(10));
        }
        let submit_blank = |worker: &mut RenderWorker, doc: &layer_core::Document, reset: bool| {
            worker.submit(FramePacket {
                time_seconds: 0.0,
                view: initial_view,
                document_extent: extent,
                scene: doc.scene(),
                inspect_mask: None,
                selection_overlays: None,
                dabs: &[],
                dab_batches: &[],
                restore_rasters: &[],
                stamp_publication: None,
                reset_layers: reset,
                commit_rasters: true,
                composite_all: false,
                blend_space: Default::default(),
            }).unwrap();
        };
        submit_blank(&mut worker, &document, true);
        let chrome_status = worker.chrome_status().clone();
        while chrome_status.value.load(Ordering::Acquire) != CHROME_READY {
            assert!(std::time::Instant::now() < setup_deadline);
            let _ = worker.ready().unwrap();
            if worker.in_flight.load(Ordering::Acquire) == 0 && worker.can_submit() && worker.next_frame() == FrameDemand::Work {
                submit_blank(&mut worker, &document, false);
            }
            let _ = woke_rx.recv_timeout(Duration::from_millis(10));
        }
        worker.start_chrome(0).unwrap();
        assert!(presented_rx.recv_timeout(setup_deadline.saturating_duration_since(std::time::Instant::now())).is_ok());
        worker.send(Command::Wake).unwrap();
        while !(worker.frames_idle() && worker.next_frame() != FrameDemand::Work) {
            assert!(std::time::Instant::now() < setup_deadline);
            let _ = worker.ready().unwrap();
            if worker.in_flight.load(Ordering::Acquire) == 0 && worker.can_submit() && worker.next_frame() == FrameDemand::Work {
                submit_blank(&mut worker, &document, false);
            }
            let _ = woke_rx.recv_timeout(Duration::from_millis(10));
        }
        while presented_rx.try_recv().is_ok() {}
        *texels.lock().unwrap() = Some(Vec::new());

        let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let make_dab = |x: f32, y: f32, radius: f32, color: [f32; 4]| Dab {
            center: layer_core::Point { x, y },
            radii: [radius; 2],
            rotation: [1.0, 0.0],
            dilution: 0.0,
            motion: [0.0; 2],
            color_rgba_linear: color,
            flow: 1.0,
            hardness: 1.0,
            texture_sign: [1.0; 2],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4],
            contact: [0.0; 4],
            previous_contact: [0.0; 4],
            live: Default::default(),
        };
        let mut dabs = Vec::with_capacity(total_pages);
        dabs.push(make_dab(192.0, 128.0, 48.0, [0.02, 0.9, 0.02, 1.0]));
        for ty in 0..rows {
            for tx in 0..cols {
                if tx == 0 && ty == 0 { continue; }
                dabs.push(make_dab(tx as f32 * TILE_SIZE as f32 + 128.0, ty as f32 * TILE_SIZE as f32 + 128.0, 8.0, [0.02, 0.9, 0.02, 1.0]));
            }
        }
        let unpublished = RasterRevision::pending();
        let batch = DabBatch {
            preview_end: None,
            stroke_id: layer_core::StrokeId(1),
            target,
            kind: layer_render::DabBatchKind::Persistent,
            stroke_start: true,
            stroke_end: true,
            held_preview: false,
            first_dab: 0,
            dab_count: dabs.len() as u32,
            first_stroke_dab: 0,
            style,
            damage: layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: extent[0] as f32, y: extent[1] as f32 } },
        };
        gate.arm_pause();
        worker.submit(FramePacket {
            time_seconds: 0.0,
            view: initial_view,
            document_extent: extent,
            scene: document.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &dabs,
            dab_batches: &[batch],
            restore_rasters: &[],
            stamp_publication: Some((target, &unpublished)),
            reset_layers: false,
            commit_rasters: true,
            composite_all: false,
            blend_space: Default::default(),
        }).unwrap();
        assert!(presented_rx.recv_timeout(Duration::from_secs(30)).is_ok(), "pen-up frame must present while settling begins");
        assert!(worker.has_pending_submission(), "multi-chunk stamp stroke must enter settling on pen-up");
        assert!(unpublished.try_data().is_none());
        texels.lock().unwrap().as_mut().unwrap().clear();
        Self { worker, document, target, brush, extent, viewport, unpublished, presented_rx, woke_rx, texels, gate, total_pages }
    }

    fn wait_presented_sample(&self, predicate: impl Fn([u8; 4]) -> bool) -> Option<([u8; 4], bool, bool)> {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { return None; }
            if self.presented_rx.recv_timeout(remaining).is_err() { return None; }
            let sample = self.texels.lock().unwrap().as_ref().unwrap().last().copied().map(|[_, px]| px);
            let settling = self.worker.has_pending_submission();
            let unpublished_none = self.unpublished.try_data().is_none();
            if let Some(px) = sample && predicate(px) {
                return Some((px, settling, unpublished_none));
            }
            if !settling {
                self.gate.step();
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if self.presented_rx.recv_timeout(remaining).is_ok() {
                    let sample = self.texels.lock().unwrap().as_ref().unwrap().last().copied().map(|[_, px]| px);
                    if let Some(px) = sample && predicate(px) {
                        return Some((px, self.worker.has_pending_submission(), self.unpublished.try_data().is_none()));
                    }
                }
                return None;
            }
            self.gate.step();
        }
    }
}

impl Drop for SettlingCaptureFixture {
    fn drop(&mut self) {
        self.gate.release();
        let retirement = self.worker.stop();
        let stop_until = std::time::Instant::now() + Duration::from_secs(5);
        while !retirement.is_complete() && std::time::Instant::now() < stop_until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_pan_and_undo_while_context_capture_waits_for_a_settling_stroke_show_before_the_stroke_finishes() {
    let initial_view = ViewState { width_px: 256, height_px: 256, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut fixture = SettlingCaptureFixture::start(initial_view, 28, 28);

    let control_view = ViewState { width_px: fixture.viewport[0], height_px: fixture.viewport[1], document_to_surface: [1., 0., 0., 1., -16., 0.] };
    fixture.worker.poll_pending(control_view).unwrap();
    fixture.gate.step();
    assert!(fixture.presented_rx.recv_timeout(Duration::from_secs(30)).is_ok(), "control pan before capture_context must present during settling");
    assert!(fixture.worker.has_pending_submission() && fixture.unpublished.try_data().is_none());
    fixture.texels.lock().unwrap().as_mut().unwrap().clear();

    let barrier = fixture.worker.await_frames().unwrap();
    let panned_view = ViewState { width_px: fixture.viewport[0], height_px: fixture.viewport[1], document_to_surface: [1., 0., 0., 1., -128., 0.] };
    fixture.worker.poll_pending(panned_view).unwrap();
    fixture.gate.step();
    let pan = fixture.wait_presented_sample(|px| px[1] > 150 && px[0] < 100 && px[2] < 100);
    let barrier_pending_after_pan = barrier.0.value.get().is_none();
    assert!(
        matches!(pan, Some((_, true, true))) && barrier_pending_after_pan,
        "panned view must present before the settling stroke and barrier finish (pan={pan:?} barrier_pending={barrier_pending_after_pan})"
    );

    fixture.texels.lock().unwrap().as_mut().unwrap().clear();
    fixture.worker.set_stamp_display(layer_render::StampDisplay { hidden: Some(layer_core::StrokeId(1)) });
    fixture.gate.step();
    let undo = fixture.wait_presented_sample(|px| px[2] > 150 && px[0] < 100 && px[1] < 100);
    let barrier_pending_after_undo = barrier.0.value.get().is_none();
    assert!(
        matches!(undo, Some((_, true, true))) && barrier_pending_after_undo,
        "undo StampDisplay must present before the settling stroke and barrier finish (undo={undo:?} barrier_pending={barrier_pending_after_undo})"
    );

    fixture.gate.release();
    pollster::block_on(barrier.resolve()).unwrap();
    assert!(!fixture.worker.has_pending_submission());
    let finished = fixture.unpublished.try_data().expect("stroke must publish before capture resolves").expect("stroke publication must succeed");
    assert_eq!(finished.tiles.len(), fixture.total_pages);
}

#[test]
fn a_deferred_frame_followed_by_stamp_display_behind_context_capture_matches_without_capture() {
    let run_case = |with_capture: bool, reset_layers: bool| -> [u8; 4] {
        let view = ViewState { width_px: 256, height_px: 256, document_to_surface: [1., 0., 0., 1., -128., 0.] };
        let mut fixture = SettlingCaptureFixture::start(view, 8, 4);
        let barrier = if with_capture {
            Some(fixture.worker.await_frames().unwrap())
        } else {
            fixture.gate.release();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while fixture.worker.has_pending_submission() || fixture.unpublished.try_data().is_none() {
                assert!(std::time::Instant::now() < deadline);
                let _ = fixture.worker.ready().unwrap();
                let _ = fixture.woke_rx.recv_timeout(Duration::from_millis(5));
            }
            None
        };

        let mut second_doc = fixture.document.clone();
        if !reset_layers {
            let SourceTarget::Paint(handle) = fixture.target else { unreachable!() };
            second_doc.artwork.paint.get_mut(handle).unwrap().raster = fixture.unpublished.clone();
        }
        let style = layer_render::DabStyle::for_brush(&fixture.brush, layer_core::StrokeTool::Brush);
        let dabs = [Dab {
            center: layer_core::Point { x: 192.0, y: 128.0 },
            radii: [48.0; 2],
            rotation: [1.0, 0.0],
            dilution: 0.0,
            motion: [0.0; 2],
            color_rgba_linear: [0.9, 0.02, 0.9, 1.0],
            flow: 1.0,
            hardness: 1.0,
            texture_sign: [1.0; 2],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4],
            contact: [0.0; 4],
            previous_contact: [0.0; 4],
            live: Default::default(),
        }];
        let unpublished2 = layer_core::raster::RasterRevision::pending();
        let batch = DabBatch {
            preview_end: None,
            stroke_id: layer_core::StrokeId(2),
            target: fixture.target,
            kind: layer_render::DabBatchKind::Persistent,
            stroke_start: true,
            stroke_end: true,
            held_preview: false,
            first_dab: 0,
            dab_count: 1,
            first_stroke_dab: 0,
            style,
            damage: layer_core::Rect { min: layer_core::Point { x: 128.0, y: 64.0 }, max: layer_core::Point { x: 256.0, y: 192.0 } },
        };
        fixture.worker.submit(FramePacket {
            time_seconds: 0.0,
            view,
            document_extent: fixture.extent,
            scene: second_doc.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &dabs,
            dab_batches: &[batch],
            restore_rasters: &[],
            stamp_publication: Some((fixture.target, &unpublished2)),
            reset_layers,
            commit_rasters: true,
            composite_all: false,
            blend_space: Default::default(),
        }).unwrap();
        fixture.worker.set_stamp_display(layer_render::StampDisplay { hidden: Some(layer_core::StrokeId(2)) });

        fixture.gate.release();
        if let Some(barrier) = barrier {
            pollster::block_on(barrier.resolve()).unwrap();
        }
        let mut after_second_doc = second_doc.clone();
        let SourceTarget::Paint(handle) = fixture.target else { unreachable!() };
        after_second_doc.artwork.paint.get_mut(handle).unwrap().raster = unpublished2.clone();
        let settle_deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !(fixture.worker.frames_idle()
            && !fixture.worker.has_pending_submission()
            && fixture.worker.next_frame() != FrameDemand::Work)
        {
            assert!(std::time::Instant::now() < settle_deadline);
            let _ = fixture.worker.ready().unwrap();
            if fixture.worker.in_flight.load(Ordering::Acquire) == 0
                && fixture.worker.can_submit()
                && fixture.worker.next_frame() == FrameDemand::Work
            {
                fixture.worker.submit(FramePacket {
                    time_seconds: 0.0,
                    view,
                    document_extent: fixture.extent,
                    scene: after_second_doc.scene(),
                    inspect_mask: None,
                    selection_overlays: None,
                    dabs: &[],
                    dab_batches: &[],
                    restore_rasters: &[],
                    stamp_publication: None,
                    reset_layers: false,
                    commit_rasters: true,
                    composite_all: false,
                    blend_space: Default::default(),
                }).unwrap();
            }
            let _ = fixture.woke_rx.recv_timeout(Duration::from_millis(5));
        }
        while fixture.presented_rx.try_recv().is_ok() {}
        fixture.texels.lock().unwrap().as_mut().unwrap().clear();
        fixture.worker.send(Command::Present(None)).unwrap();
        assert!(fixture.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok());
        fixture.texels.lock().unwrap().as_ref().unwrap().last().copied().unwrap()[1]
    };

    for reset_layers in [false, true] {
        let without_capture = run_case(false, reset_layers);
        let with_capture = run_case(true, reset_layers);
        assert_eq!(with_capture, without_capture, "deferred Frame(reset_layers={reset_layers}) followed by StampDisplay must match without capture");
        if reset_layers {
            assert!(with_capture[2] > 150 && with_capture[0] < 100 && with_capture[1] < 100, "reset_layers=true must show base blue with Stroke 2 hidden (got {with_capture:?})");
        } else {
            assert!(with_capture[1] > 150 && with_capture[0] < 100 && with_capture[2] < 100, "reset_layers=false must show Stroke 1 green with Stroke 2 hidden (got {with_capture:?})");
        }
    }
}

#[test]
fn a_launch_frame_requested_just_before_a_still_frame_is_presented() {
    let mut harness = QuietWorker::start([256, 256], false);
    harness.present_ms.store(300, Ordering::Release);
    harness.worker.send(Command::Present(None)).unwrap();
    let owner = harness.document.scene().owner();
    harness.worker.request_launch_frame(Some(7), owner).unwrap();
    harness.submit_doc(&[], false);
    let held = harness.presented_rx.recv_timeout(Duration::from_secs(5));
    harness.present_ms.store(0, Ordering::Release);
    let mut shown = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while shown.is_empty() && std::time::Instant::now() < deadline {
        harness.worker.ready().unwrap();
        shown = harness.worker.take_launch_presented();
        std::thread::sleep(Duration::from_millis(1));
    }
    harness.stop();
    assert!(held.is_ok() && shown == [7], "a still frame queued behind the launch request must not drop the launch frame's present");
}

#[test]
fn a_new_paper_whose_relief_bakes_last_still_reports_the_canvas_ready() {
    let mut harness = QuietWorker::start([256, 256], false);
    harness.document.set_paper_relief(150.);
    let mut stalled = None;
    for texture in layer_core::paper::built_in_papers().iter().filter_map(|paper| paper.texture.clone()).take(2) {
        harness.document.set_paper_texture(Some(texture));
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        harness.worker.prepare_startup(harness.document.clone(), brush, false).unwrap();
        harness.submit_doc(&[], true);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while stalled.is_none() {
            let _ = harness.worker.ready().unwrap();
            if harness.worker.startup.canvas_ready && harness.worker.startup.brush_ready { break; }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() || harness.woke_rx.recv_timeout(remaining).is_err() { stalled = Some(harness.worker.startup); }
        }
    }
    harness.stop();
    assert_eq!(stalled, None, "the worker fell idle without reporting the canvas it had finished preparing");
}

#[test]
fn every_queued_canvas_frame_is_reported_submitted_once_the_worker_has_drawn_it() {
    let mut harness = QuietWorker::start([256, 256], false);
    harness.canvas_frames.lock().unwrap().clear();
    for offset in 1..=3 {
        harness.view.document_to_surface[4] = offset as f32;
        harness.submit_doc(&[], false);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !harness.worker.frames_drawn() && std::time::Instant::now() < deadline {
            let _ = harness.worker.ready();
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(5));
        }
    }
    let reports = harness.canvas_frames.lock().unwrap().clone();
    harness.stop();
    let mut queued = 0;
    for report in &reports {
        queued += report;
        assert!(queued >= 0, "a frame is reported submitted only after it was queued: {reports:?}");
    }
    assert_eq!(reports.iter().filter(|&&report| report == 1).count(), 3, "each frame sent to the worker is reported queued: {reports:?}");
    assert_eq!(queued, 0, "every drawn frame is reported submitted, so the UI stops yielding: {reports:?}");
}

#[test]
fn a_stopped_worker_reports_its_undrawn_frames_so_the_ui_stops_yielding_to_them() {
    struct Recorded(Arc<std::sync::Mutex<Vec<isize>>>);
    impl WakeHost for Recorded {
        fn wake_canvas(&self) {}
        fn chrome_ready(&self, _: u64) {}
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
        fn canvas_frame_queued(&self) { self.0.lock().unwrap().push(1); }
        fn canvas_frames_submitted(&self, frames: usize) { self.0.lock().unwrap().push(-(frames as isize)); }
    }
    let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 64, 64,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    let platform = CanvasPlatform::test();
    let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
        platform, QuietParent(mpsc::channel().0, Arc::default(), Arc::default(), true, Arc::default(), Arc::default()), None, Arc::new(Recorded(reports.clone())),
        document.composition().color, layer_ui::Localizer::shared(layer_ui::UiLanguage::English), None, None).unwrap();
    worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let view = ViewState { width_px: 64, height_px: 64, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    worker.submit(FramePacket {
        time_seconds: 0., view, document_extent: [64, 64], scene: document.scene(), inspect_mask: None, selection_overlays: None,
        dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: true, commit_rasters: true,
        composite_all: true, blend_space: Default::default(),
    }).unwrap();
    drop(worker.stop());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while reports.lock().unwrap().iter().all(|&report| report > 0) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let reports = reports.lock().unwrap().clone();
    assert_eq!(reports.iter().filter(|&&report| report == 1).count(), 1, "the frame reached the worker's queue: {reports:?}");
    assert_eq!(reports.iter().sum::<isize>(), 0, "a frame the stopped worker never drew no longer counts as due: {reports:?}");
}

#[test]
fn diagnostics_publish_timings_while_a_held_present_keeps_the_next_frame_queued() {
    let mut harness = QuietWorker::start([256, 256], false);
    harness.worker.set_telemetry_enabled(true);
    harness.submit_doc(&[], true);
    let settle = std::time::Instant::now() + Duration::from_secs(5);
    while harness.worker.telemetry().cpu.count == 0 && std::time::Instant::now() < settle {
        let _ = harness.worker.ready();
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(5));
    }
    let idle = harness.worker.telemetry().cpu.count;
    harness.present_ms.store(6, Ordering::Release);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut submitted = 0;
    while submitted < 40 && std::time::Instant::now() < deadline {
        let _ = harness.worker.ready().unwrap();
        if harness.worker.can_submit() {
            submitted += 1;
            harness.view.document_to_surface[4] = submitted as f32;
            harness.submit_doc(&[], false);
        } else {
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(1));
        }
    }
    let streaming = harness.worker.telemetry().cpu.count;
    harness.stop();
    assert!(idle > 0 && streaming >= idle + 30, "timings published while frames streamed: idle {idle}, streaming {streaming}");
}

#[test]
fn worker_completes_region_without_polling() {
    let mut harness = QuietWorker::start([1024, 512], true);
    let source = layer_render::RegionSource::Scene {
        snapshot: harness.document.snapshot(),
        scope: layer_core::SceneScope::Raw(harness.target),
    };
    let refinement = layer_render::RegionRefinement {
        close_gaps: true,
        edges: layer_render::RegionEdges::LineMiddle,
        smooth_edges: false,
    };
    let mut failed = None;
    for (request_id, position) in [(1, [120, 200]), (2, [780, 200])] {
        harness.pause_before_sleep.store(8, Ordering::Release);
        assert!(harness.worker.request_region(layer_render::RegionTask::Mask(layer_render::RegionRequest { trail: None,
            source: source.clone(),
            reference_count: None,
            paper: None,
            enclosure: None,
            contiguous: true,
            selection: None,
            fill: None,
            fill_areas: None,
            colour_mode: Default::default(),
            request_id,
            position,
            tolerance: 0.,
            refinement,
            limit: None,
        })).unwrap());
        let phase_deadline = std::time::Instant::now() + Duration::from_secs(5);
        let output = loop {
            let _ = harness.worker.ready().unwrap();
            if let Some(result) = harness.worker.take_region() {
                break Some(result.unwrap());
            }
            let remaining = phase_deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() || harness.woke_rx.recv_timeout(remaining).is_err() {
                failed = Some(format!("worker stalled on region {request_id} with no polling"));
                break None;
            }
        };
        let Some(output) = output else { break; };
        let layer_render::RegionOutput::Mask(mask) = output else { panic!("expected mask") };
        assert_ne!(mask.pixels.bounds(), [0; 4]);
    }
    harness.stop();
    if let Some(message) = failed {
        panic!("{message}");
    }
}

#[test]
fn worker_completes_photo_thumbnail_without_polling() {
    let mut harness = QuietWorker::start([2048, 1024], false);
    let target = layer_render::ThumbnailTarget::Source(harness.target);
    harness.worker.request_thumbnail(7, target).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut image = None;
    loop {
        let _ = harness.worker.ready().unwrap();
        if let Some(result) = harness.worker.take_thumbnail() {
            image = Some(result.unwrap());
            break;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() || harness.woke_rx.recv_timeout(remaining).is_err() {
            break;
        }
    }
    harness.stop();
    let image = image.expect("worker stalled preparing photo thumbnail with no polling");
    assert_eq!(image.request_id, 7);
    assert_eq!([image.width, image.height], [32, 32]);
}

#[test]
fn worker_completes_thumbnail_while_frame_in_flight_with_no_admissible_frame() {
    let mut harness = QuietWorker::start([256, 256], false);
    harness.worker.in_flight.fetch_add(1, Ordering::AcqRel);
    let target = layer_render::ThumbnailTarget::Source(harness.target);
    harness.worker.request_thumbnail(9, target).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut image = None;
    loop {
        let _ = harness.worker.ready().unwrap();
        if let Some(result) = harness.worker.take_thumbnail() {
            image = Some(result.unwrap());
            break;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() || harness.woke_rx.recv_timeout(remaining).is_err() {
            break;
        }
    }
    harness.worker.in_flight.fetch_sub(1, Ordering::AcqRel);
    harness.stop();
    let image = image.expect("thumbnail should run when no frame is admissible even if a frame is in flight");
    assert_eq!(image.request_id, 9);
    assert_eq!([image.width, image.height], [32, 32]);
}

#[test]
fn oversized_saved_selection_thumbnail_cancels_by_id_without_stopping_worker() {
    let mut harness = QuietWorker::start([256, 256], false);
    let extent = [16_384, 16_384];
    let mut doc = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let paint_target = doc.working.target.unwrap();
    let selection = layer_core::Selection::polygon(vec![
        layer_core::Point { x: 0., y: 0. },
        layer_core::Point { x: extent[0] as f32, y: 0. },
        layer_core::Point { x: extent[0] as f32, y: extent[1] as f32 },
        layer_core::Point { x: 0., y: extent[1] as f32 },
    ]).unwrap();
    let saved = layer_core::authored::RecordChange::insert(
        &doc.artwork.selections,
        layer_core::authored::SavedSelection { selection },
    );
    let saved_handle = saved.handle;
    let occurrence = layer_core::authored::RecordChange::insert(
        &doc.artwork.occurrences,
        layer_core::authored::Occurrence::new(
            layer_core::authored::OccurrenceContent::Selection(saved_handle),
            "Huge selection",
        ),
    );
    let stack = doc.composition().result;
    let mut membership = doc.artwork.stacks.get(stack).unwrap().clone();
    membership.entries.insert(0, occurrence.handle);
    let membership = layer_core::authored::RecordChange::replace(&doc.artwork.stacks, stack, Some(membership)).unwrap();
    doc.apply(layer_core::Edit::Batch(vec![
        layer_core::Edit::SavedSelection(saved),
        layer_core::Edit::Occurrence(occurrence),
        layer_core::Edit::Stack(membership),
    ])).unwrap();
    harness.document = doc;
    harness.target = paint_target;
    harness.extent = extent;
    let scale = 256. / extent[0] as f32;
    harness.view = ViewState { width_px: 256, height_px: 256, document_to_surface: [scale, 0., 0., scale, 0., 0.] };
    harness.submit_doc(&[], true);
    let settle_deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let _ = harness.worker.ready().unwrap();
        if harness.worker.frames_idle() && harness.worker.next_frame() != FrameDemand::Work { break; }
        if harness.worker.in_flight.load(Ordering::Acquire) == 0
            && harness.worker.can_submit()
            && harness.worker.next_frame() == FrameDemand::Work
        {
            harness.submit_doc(&[], false);
            continue;
        }
        let remaining = settle_deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "large document did not settle");
        let _ = harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(50)));
        while harness.woke_rx.try_recv().is_ok() {}
    }
    let selection_target = layer_render::ThumbnailTarget::Source(SourceTarget::Selection(saved_handle));
    let paint_thumb = layer_render::ThumbnailTarget::Source(paint_target);
    harness.worker.request_thumbnail(1, selection_target).unwrap();
    harness.worker.request_thumbnail(2, paint_thumb).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut cancelled = Vec::new();
    let mut completed = Vec::new();
    while cancelled.is_empty() || completed.is_empty() {
        let _ = harness.worker.ready().expect("thumbnail overflow must not stop the GPU worker");
        while let Some(id) = harness.worker.take_cancelled_thumbnail() {
            cancelled.push(id);
        }
        while let Some(result) = harness.worker.take_thumbnail() {
            completed.push(result.unwrap());
        }
        if !cancelled.is_empty() && !completed.is_empty() { break; }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for thumbnails: cancelled={cancelled:?}, completed={}", completed.len());
        let _ = harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(50)));
        while harness.woke_rx.try_recv().is_ok() {}
    }
    harness.stop();
    assert_eq!(cancelled, vec![1]);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].request_id, 2);
    assert_eq!([completed[0].width, completed[0].height], [32, 32]);
}

#[test]
fn thumbnail_device_loss_still_stops_worker() {
    assert!(!thumbnail_error_stops_worker(&layer_render_wgpu::GpuRasterError::SizeOverflow, false));
    assert!(!thumbnail_error_stops_worker(
        &layer_render_wgpu::GpuRasterError::ThumbnailUnavailable(layer_render::ThumbnailTarget::QuickMask),
        false,
    ));
    assert!(thumbnail_error_stops_worker(&layer_render_wgpu::GpuRasterError::SizeOverflow, true));
    assert!(thumbnail_error_stops_worker(
        &layer_render_wgpu::GpuRasterError::WaitFailed("GPU device service retired".into()),
        false,
    ));
}

#[test]
fn the_host_demand_reaches_the_owner_with_its_deadline_and_every_change_wakes_it() {
    let (worker, _commands, _chrome, _reply) = channels(Default::default());
    let wake: Arc<dyn WakeHost> = Arc::new(NoopWake);
    let status = worker.presented_chrome.clone();
    let at = web_time::Instant::now() + Duration::from_millis(50);
    let initial = status.wakes();
    for (step, (demand, changed)) in [(FrameDemand::Work, true), (FrameDemand::Work, false), (FrameDemand::WaitUntil(at), true),
        (FrameDemand::WaitUntil(at), false), (FrameDemand::WaitUntil(at + Duration::from_millis(1)), true), (FrameDemand::Wait, true), (FrameDemand::Wait, false)]
        .into_iter().enumerate() {
        let before = status.wakes();
        assert_eq!(publish_host_demand(&worker.report, demand, &wake, &status), changed, "step {step}: {demand:?}");
        assert_eq!(status.wakes(), before + u64::from(changed), "step {step}: a change wakes the owner once");
        assert_eq!(worker.next_frame(), demand, "step {step}: the owner sees the worker's demand, deadline included");
    }
    assert_eq!(status.wakes(), initial + 4);
}

#[test]
fn worker_drives_background_region_cache_when_idle_without_polling() {
    for (frames_in_flight, release_after_gpu) in [(2, false), (1, true)] {
        let mut platform = CanvasPlatform::test();
        platform.frames_in_flight = frames_in_flight;
        platform.release_after_gpu = release_after_gpu;
        let mut harness = QuietWorker::start_with_platform([2048, 1024], false, platform);
        harness.worker.shader_idle(true, true);
        let source = layer_render::RegionSource::Scene {
            snapshot: harness.document.snapshot(),
            scope: layer_core::SceneScope::Raw(harness.target),
        };
        let refinement = layer_render::RegionRefinement {
            close_gaps: true,
            edges: layer_render::RegionEdges::LineMiddle,
            smooth_edges: false,
        };
        harness.worker.prepare_regions(Some(&layer_render::RegionPreparation {
            source: source.clone(),
            reference_count: None,
            paper: None,
            tolerance: 0.,
            refinement,
            enclosed: false,
        }));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut submitted = 0usize;
        let mut saw_compile_wait = false;
        let mut resumed_after_compile = false;
        let mut settled_at = None;
        while std::time::Instant::now() < deadline {
            let _ = harness.worker.ready().unwrap();
            let demand = harness.worker.next_frame();
            if demand == FrameDemand::Work && harness.worker.can_submit() {
                if saw_compile_wait {
                    resumed_after_compile = true;
                }
                harness.submit_doc(&[], false);
                submitted += 1;
                settled_at = None;
                continue;
            }
            if demand == FrameDemand::Wait && harness.worker.in_flight.load(Ordering::Acquire) == 0 {
                if submitted > 0 && !saw_compile_wait {
                    saw_compile_wait = true;
                }
                if resumed_after_compile {
                    let quiet_since = *settled_at.get_or_insert_with(std::time::Instant::now);
                    if quiet_since.elapsed() >= Duration::from_millis(400) {
                        break;
                    }
                }
            }
            if demand == FrameDemand::Work {
                harness.worker.park();
                if harness.worker.can_submit() {
                    continue;
                }
            }
            let wait = if settled_at.is_some() {
                Duration::from_millis(400)
            } else {
                deadline.saturating_duration_since(std::time::Instant::now())
            };
            if harness.woke_rx.recv_timeout(wait).is_ok() {
                while harness.woke_rx.try_recv().is_ok() {}
            } else if settled_at.is_some() {
                break;
            }
        }
        let final_demand = harness.worker.next_frame();
        harness.stop();
        assert!(
            submitted >= 3,
            "frames_in_flight={frames_in_flight} release_after_gpu={release_after_gpu}: expected >=3 idle prewarm frames, got submitted={submitted} saw_compile_wait={saw_compile_wait} resumed={resumed_after_compile} final_demand={final_demand:?}"
        );
        assert_eq!(final_demand, FrameDemand::Wait);
    }
}

#[test]
fn worker_ignores_stale_region_generation_and_serves_replacement_after_cancel() {
    let mut harness = QuietWorker::start([64, 64], false);
    let make_request = |request_id: u64, position: [u32; 2]| {
        layer_render::RegionTask::Mask(layer_render::RegionRequest { trail: None,
            fill_areas: None,
            colour_mode: Default::default(),
            fill: None,
            reference_count: None,
            paper: None,
            enclosure: None,
            request_id,
            contiguous: true,
            selection: None,
            source: layer_render::RegionSource::Scene {
                snapshot: harness.document.snapshot(),
                scope: layer_core::SceneScope::Raw(harness.target),
            },
            position,
            tolerance: 0.1,
            refinement: Default::default(),
            limit: None,
        })
    };
    let stale_generation = harness.worker.region_generation;
    assert!(harness.worker.request_region(make_request(1, [8, 8])).unwrap());
    harness.worker.cancel_region();
    harness
        .worker
        .send(Command::Region(stale_generation, make_request(1, [8, 8])))
        .unwrap();
    assert!(harness.worker.request_region(make_request(2, [16, 16])).unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut result = None;
    while std::time::Instant::now() < deadline {
        if let Some(reply) = harness.worker.take_region() {
            result = Some(reply);
            break;
        }
        if harness.worker.next_frame() == FrameDemand::Work && harness.worker.can_submit() {
            harness.submit_doc(&[], false);
            continue;
        }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(50));
    }
    harness.stop();
    let output = result.expect("replacement region reply arrived").expect("replacement region succeeded");
    assert_eq!(output.request_id(), 2);
}

#[test]
fn cold_photo_thumbnail_does_not_demand_host_frames() {
    let mut harness = QuietWorker::start_with_viewport([4096, 2048], [256, 256], false, CanvasPlatform::test());
    let settle_deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut quiet_since = None;
    while std::time::Instant::now() < settle_deadline {
        let _ = harness.worker.ready().unwrap();
        let demand = harness.worker.next_frame();
        if demand == FrameDemand::Work && harness.worker.can_submit() {
            harness.submit_doc(&[], false);
            quiet_since = None;
            continue;
        }
        if demand == FrameDemand::Wait && harness.worker.in_flight.load(Ordering::Acquire) == 0 {
            let since = *quiet_since.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() >= Duration::from_millis(200) {
                break;
            }
        } else {
            quiet_since = None;
        }
        let wait = Duration::from_millis(200);
        if harness.woke_rx.recv_timeout(wait).is_ok() {
            while harness.woke_rx.try_recv().is_ok() {}
        }
    }
    while harness.woke_rx.try_recv().is_ok() {}
    let target = layer_render::ThumbnailTarget::Source(harness.target);
    let started = std::time::Instant::now();
    harness.worker.request_thumbnail(11, target).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut image = None;
    let mut host_frames = 0usize;
    while std::time::Instant::now() < deadline {
        let _ = harness.worker.ready().unwrap();
        if let Some(result) = harness.worker.take_thumbnail() {
            image = Some(result.unwrap());
            break;
        }
        if harness.worker.next_frame() == FrameDemand::Work && harness.worker.can_submit() {
            harness.submit_doc(&[], false);
            host_frames += 1;
            continue;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(50))).is_ok() {
            while harness.woke_rx.try_recv().is_ok() {}
        }
    }
    let elapsed = started.elapsed();
    let final_demand = harness.worker.next_frame();
    harness.stop();
    let image = image.expect("cold photo thumbnail must finish");
    assert_eq!(image.request_id, 11);
    assert_eq!([image.width, image.height], [32, 32]);
    assert_eq!(host_frames, 0, "worker thumbnail preparation demanded {host_frames} host frames in {elapsed:?}");
    assert_eq!(final_demand, FrameDemand::Wait);
}

#[test]
fn worker_drains_cold_display_decode_and_wakes_host_frame() {
    let mut harness = QuietWorker::start_with_viewport([2048, 1024], [256, 256], false, CanvasPlatform::test());
    harness.view.document_to_surface = [1., 0., 0., 1., -1536., -512.];
    harness.submit_doc(&[], false);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut presented = false;
    let mut follow_up_frames = 0usize;
    while std::time::Instant::now() < deadline {
        let _ = harness.worker.ready().unwrap();
        while harness.presented_rx.try_recv().is_ok() {
            presented = true;
        }
        if harness.worker.next_frame() == FrameDemand::Work && harness.worker.can_submit() {
            harness.submit_doc(&[], false);
            follow_up_frames += 1;
            continue;
        }
        if presented
            && harness.worker.in_flight.load(Ordering::Acquire) == 0
            && harness.worker.next_frame() == FrameDemand::Wait
        {
            break;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if harness.woke_rx.recv_timeout(remaining.min(Duration::from_millis(50))).is_ok() {
            while harness.woke_rx.try_recv().is_ok() {}
        }
    }
    let final_demand = harness.worker.next_frame();
    harness.stop();
    assert!(presented, "panned cold photo view must present after its decode finishes");
    assert!(follow_up_frames >= 1, "display waiting on a cold decode must wake a host follow-up frame");
    assert_eq!(final_demand, FrameDemand::Wait);
}

#[test]
fn queued_worker_frames_hide_the_previous_wash_capture() {
    let (mut worker, _commands, _chrome, _reply) = channels(Default::default());
    let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
    let revision = layer_core::raster::RasterRevision::pending().identity();
    let proof = layer_render::WetLayerStatus { target, stroke: layer_core::StrokeId(1), current_capture: Some(revision) };
    worker.report.wet.lock().unwrap().wet = vec![proof];
    for (queued, settling) in [(1, false), (0, true), (0, false)] {
        worker.in_flight.store(queued, Ordering::Release);
        worker.report.settling.store(settling, Ordering::Release);
        let current_capture = (queued == 0 && !settling).then_some(revision);
        assert_eq!(worker.wet_status().wet, [layer_render::WetLayerStatus { current_capture, ..proof }]);
    }
}

#[test]
fn a_frame_queued_behind_a_refused_stroke_presents_the_resident_layer_and_later_edits_draw() {
    let extent = [96, 64];
    let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let target = document.working.target.unwrap();
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let (mut worker, commands, _chrome, _reply) = channels(document.composition().color);
    let (in_flight, report) = (worker.in_flight.clone(), worker.report.clone());
    let mut next_frame = |document: &layer_core::Document, reset: bool| {
        overlay_packet(&mut worker, document).unwrap();
        let mut frame = queued_frame(&commands);
        frame.extent = extent; frame.view = view; frame.reset = reset; frame.composite = reset;
        frame
    };
    let mut renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    renderer.resize_surface(view.width_px, view.height_px).unwrap();
    let execute = |renderer: &mut WgpuRasterizer, frame: Box<Frame>| -> Result<(), layer_render_wgpu::GpuRasterError> {
        let deadline = std::time::Instant::now() + layer_core::raster::CAPTURE_TIMEOUT;
        let (mut frame, mut pending) = (Some(frame), VecDeque::new());
        loop {
            renderer.poll_pending(view)?;
            let admitted = admit_frame(frame.take(), &mut pending, |frame| {
                if !renderer.can_submit() { return Ok(false); }
                match submit_frame(renderer, frame, &report, &mut Default::default()) {
                    std::task::Poll::Pending => Ok(false),
                    std::task::Poll::Ready(result) => result.map(|_| true),
                }
            })?;
            if admitted != 0 { in_flight.fetch_sub(admitted, Ordering::Release); }
            renderer.wait_idle()?;
            if pending.is_empty() { return Ok(()); }
            assert!(std::time::Instant::now() < deadline, "GPU worker frame dependencies must become ready");
            std::thread::yield_now();
        }
    };
    let mut settle = |renderer: &mut WgpuRasterizer, document: &layer_core::Document, reset: bool| {
        let deadline = std::time::Instant::now() + layer_core::raster::CAPTURE_TIMEOUT;
        execute(renderer, next_frame(document, reset)).expect("a frame whose layer root a memory refusal failed keeps the worker running");
        while !renderer.settled() {
            execute(renderer, next_frame(document, false)).unwrap();
            assert!(std::time::Instant::now() < deadline, "the drawing settles");
        }
        renderer.readback_srgb_rgba8().unwrap()
    };
    let resident = settle(&mut renderer, &document, true);
    let committed = document.scene().raster(target).unwrap().clone();
    let refused = layer_core::raster::RasterRevision::pending();
    document.apply(layer_core::Edit::SetRaster { target, revision: refused.clone() }).unwrap();
    refused.publish(Err("Not enough memory to submit the raster edit".into())).unwrap();
    assert_eq!(settle(&mut renderer, &document, false), resident, "the layer shows its resident pixels until the refusal is recovered");
    document.apply(layer_core::Edit::SetRaster { target, revision: committed }).unwrap();
    assert_eq!(settle(&mut renderer, &document, false), resident, "recovery restores the committed layer");
    let descriptor = document.composition().color.paint_descriptor();
    let ink = layer_core::raster::TileBlob::encode(descriptor, &[0, 0, 0, 255].repeat((layer_core::raster::TILE_SIZE * layer_core::raster::TILE_SIZE) as usize)).unwrap();
    let key = layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [0, 0] };
    let later = layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData { tiles: [(key, layer_core::raster::RasterTile::backed(ink))].into_iter().collect(), watercolor: None });
    document.apply(layer_core::Edit::SetRaster { target, revision: later }).unwrap();
    assert_ne!(settle(&mut renderer, &document, false), resident, "a later edit draws after the refusal");
}

#[test]
fn a_color_candidate_prepares_beside_the_inbox_while_a_capture_is_served() {
    let mut harness = QuietWorker::start([256, 256], false);
    let project = harness.document.clone();
    harness.worker.prepare_color(project, EvaluationContext::default(), layer_core::BrushSnapshot::default(), harness.view).unwrap();
    let capture = harness.worker.request_capture(crate::display_color::ViewColor::Srgb).unwrap();
    assert!(capture.wait().is_ok(), "a capture queued behind a color preparation is served");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let prepared = loop {
        if let Some(result) = harness.worker.poll_prepared_color() { break result; }
        assert!(std::time::Instant::now() < deadline, "the color candidate never finished preparing");
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
    };
    assert_eq!(prepared, Ok(()), "the stepped candidate prepares without the old two-millisecond polls");
    harness.stop();
}

fn bound_worker(color: layer_core::color::DocumentColor) -> (Worker, Arc<PreparationSignal>) {
    clocked_worker(color, Arc::new(crate::platform::test_now_ns as fn() -> u64))
}

fn unstarted_worker(color: layer_core::color::DocumentColor, runtime: Arc<dyn RuntimeClock>) -> Worker {
    let (presented, _) = mpsc::channel();
    let parent = QuietParent(presented, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let host = WorkerHost { platform: CanvasPlatform::test(), parent: Box::new(parent), transition: None, chrome: None, runtime };
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    pollster::block_on(Worker::new(host, Arc::new(NoopWake), Arc::default(), Arc::new(ChromeStatus::new(0)), WorkerSlots::default(), color, &localization)).unwrap()
}

fn clocked_worker(color: layer_core::color::DocumentColor, runtime: Arc<dyn RuntimeClock>) -> (Worker, Arc<PreparationSignal>) {
    let mut worker = unstarted_worker(color, runtime);
    let preparation = Arc::new(PreparationSignal::new(test_waker()));
    worker.bind_preparation(preparation.clone());
    (worker, preparation)
}

#[test]
fn astra8_a_head_held_on_its_compile_is_not_retried_by_unrelated_wakes_and_enters_after_the_compile_notice() {
    let mut document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let color = layer_core::color::DocumentColor { space: layer_core::color::RgbSpace::ProPhoto, depth: layer_core::color::SampleDepth::F32 };
    let root = document.artwork.root;
    document.artwork.compositions.get_mut(root).unwrap().color = color;
    let mut worker = unstarted_worker(color, Arc::new(crate::platform::test_now_ns as fn() -> u64));
    let startup_deadline = std::time::Instant::now() + Duration::from_secs(30);
    while worker.renderer.compiling_shaders() {
        assert!(std::time::Instant::now() < startup_deadline, "initial presenter compiles did not finish");
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(1));
    }
    let preparation = Arc::new(PreparationSignal::new(test_waker()));
    worker.bind_preparation(preparation.clone());
    let (mut owner, commands, _chrome, _reply) = channels(color);
    overlay_packet(&mut owner, &document).unwrap();
    let mut pending = VecDeque::from([queued_frame(&commands)]);
    let startup = layer_render_wgpu::StartupProgress::COMPLETE;
    let report = FrameReport::default();
    let mut timing = crate::timing::Timing::new(worker.renderer.device(), Some(Arc::default()), CanvasPlatform::test());
    let paused = worker.renderer.hold_compiles();
    let mut wake = |worker: &mut Worker, pending: &mut VecDeque<Box<Frame>>| {
        admit_frame(None, pending, |frame| worker.draw_ready_frame(frame, &startup, &report, &mut timing)).unwrap()
    };
    assert_eq!(wake(&mut worker, &mut pending), 0, "the first attempt meets the cold pipeline");
    for _ in 0..2 {
        worker.renderer.wait_idle().unwrap();
        assert_eq!(wake(&mut worker, &mut pending), 0);
    }
    assert_eq!(worker.head(&pending[0], &startup, false), Head::Held(Input::Compile), "the held head names its compile");
    let (notices, attempts) = (preparation.notices.load(Ordering::Acquire), worker.renderer.lane_generation());
    let retries_on_notices = |worker: &Worker, during: &str| {
        let (retries, noticed) = (worker.renderer.lane_generation() - attempts, preparation.notices.load(Ordering::Acquire) - notices);
        assert!(retries <= noticed, "{during}: {retries} retries ran on {noticed} preparation notices");
    };
    for rate in [60, 120] {
        CanvasRenderer::set_display_rate(&mut worker.renderer, rate);
        assert_eq!(wake(&mut worker, &mut pending), 0);
        retries_on_notices(&worker, &format!("a DisplayRate({rate}) wake"));
    }
    drop(paused);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while wake(&mut worker, &mut pending) == 0 {
        retries_on_notices(&worker, "waiting for the compile");
        assert!(std::time::Instant::now() < deadline, "the compile never notified the parked worker");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(pending.is_empty(), "the head enters once its pipelines compile");
}

#[test]
fn a_resized_window_counts_its_new_buffers_before_the_frame_is_shown() {
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let color = document.composition().color;
    let (mut worker, _preparation) = bound_worker(color);
    let (mut owner, commands, _chrome, _reply) = channels(color);
    let report = FrameReport::default();
    let mut timing = crate::timing::Timing::new(worker.renderer.device(), Some(Arc::default()), CanvasPlatform::test());
    let mut images = |[width, height]: [u32; 2]| {
        overlay_packet(&mut owner, &document).unwrap();
        let mut frame = queued_frame(&commands);
        (frame.view.width_px, frame.view.height_px, frame.present) = (width, height, false);
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !worker.draw_ready_frame(&mut frame, &layer_render_wgpu::StartupProgress::COMPLETE, &report, &mut timing).unwrap() {
            assert!(std::time::Instant::now() < deadline, "the frame draws");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!worker.surface_configured, "nothing is presented");
        worker.presenter.charged_surface_bytes() / u64::from(width * height * 4)
    };
    let buffers = images([256, 128]);
    assert!(buffers > 0, "the window counts its buffers");
    assert_eq!(images([1024, 512]), buffers, "a resized window counts its new buffers");
}

#[test]
fn only_a_detail_present_times_its_render_cpu_and_its_drawn_gpu_work() {
    use crate::frame_record::{BenchFlags, FrameRecorder, ShownSource};
    let mut harness = QuietWorker::start([64, 64], false);
    let recorder = Arc::new(FrameRecorder::idle());
    harness.worker.clock.set_recorder(Some(recorder.clone()));
    let drawn = |harness: &QuietWorker| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !harness.worker.frames_drawn() {
            assert!(std::time::Instant::now() < deadline, "the worker draws its frames");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let mut rows = Vec::new();
    for (detail, x) in [(false, 1.), (true, 2.)] {
        drawn(&harness);
        recorder.arm(1, 1, 4, BenchFlags { detail, profile: false });
        harness.view.document_to_surface[4] = x;
        harness.submit_doc(&[], false);
        let draw = harness.worker.last_draw().to_string();
        drawn(&harness);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !recorder.complete(ShownSource::GpuDone) {
            assert!(std::time::Instant::now() < deadline, "the present's GPU work completes");
            std::thread::sleep(Duration::from_millis(1));
        }
        let drain = recorder.drain(ShownSource::GpuDone);
        let header = crate::frame_record::BENCH_FRAMES_HEADER.trim_end().split(',').collect::<Vec<_>>();
        let at = |name: &str| header.iter().position(|column| *column == name).unwrap();
        let row = drain.frames_csv.lines().map(|row| row.split(',').collect::<Vec<_>>()).find(|row| row[at("frame")] == draw).expect("the drawn frame is presented");
        rows.push((row[at("render_cpu_ms")].is_empty(), row[at("gpu_ms")].parse::<f64>().is_ok()));
    }
    let timestamps = harness.worker.surface_probe_info().expect("the worker records its adapter as it opens").timestamp_queries;
    harness.stop();
    assert_eq!(rows, [(true, false), (false, timestamps)], "a minimal present samples no render CPU and times no GPU work");
}

#[test]
fn a_present_records_its_submission_before_its_gpu_completion_and_its_display() {
    use crate::frame_record::{BenchFlags, FrameRecorder};
    let mut harness = QuietWorker::start([64, 64], false);
    let recorder = Arc::new(FrameRecorder::idle());
    harness.worker.clock.set_recorder(Some(recorder.clone()));
    recorder.arm(1, 1, 4, BenchFlags::default());
    *harness.texels.lock().unwrap() = Some(Vec::new());
    harness.present_ms.store(2, Ordering::Release);
    harness.view.document_to_surface[4] = 1.;
    harness.submit_doc(&[], false);
    harness.presented_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let shown = FrameFeedback { present_id: 1, ..FrameFeedback::new(Default::default()) };
    harness.worker.clock.presented((harness.worker.platform.monotonic_ns)(), 16_666_667, &shown);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !recorder.complete(crate::frame_record::ShownSource::GpuDone) {
        assert!(std::time::Instant::now() < deadline, "the present's GPU completion arrives");
        std::thread::sleep(Duration::from_millis(1));
    }
    let drain = recorder.drain(crate::frame_record::ShownSource::GpuDone);
    harness.stop();
    let column = |name: &str| {
        let at = crate::frame_record::BENCH_FRAMES_HEADER.trim_end().split(',').position(|column| column == name).unwrap();
        drain.frames_csv.lines().map(|row| row.split(',').nth(at).unwrap().parse::<u64>().unwrap()).collect::<Vec<_>>()
    };
    let (submit, done, shown) = (column("submit_ns"), column("gpu_done_ns"), column("shown_ns"));
    assert_eq!(column("present_id"), [1], "{}", drain.frames_csv);
    assert!(done[0] >= submit[0] && shown[0] >= submit[0], "the GPU finished at {} and the display showed it at {} before its submission at {}", done[0], shown[0], submit[0]);
}

struct SetClock(Arc<std::sync::atomic::AtomicU64>);

impl RuntimeClock for SetClock {
    fn now_ns(&self) -> u64 { self.0.load(Ordering::Acquire) }
}

#[test]
fn an_idle_sdr_worker_holding_a_color_candidate_past_its_timeout_wakes_on_the_deadline_alone_and_fails_the_request() {
    let runtime = Arc::new(std::sync::atomic::AtomicU64::new(1_000_000_000));
    let (mut worker, _preparation) = clocked_worker(Default::default(), Arc::new(SetClock(runtime.clone())));
    let (mut owner, commands, _chrome, _reply) = channels(Default::default());
    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let view = ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    owner.prepare_color(document, EvaluationContext::default(), layer_core::BrushSnapshot::default(), view).unwrap();
    let Ok(Command::PrepareColor(request)) = commands.try_recv() else { panic!("the owner sends its color request") };
    worker.prepare_color(*request, false);
    assert_eq!(worker.revisit(worker.stamp(), false), Some(61_000_000_000), "an otherwise idle SDR worker revisits at the candidate's timeout on its runtime clock");
    runtime.store(61_000_000_000, Ordering::Release);
    worker.advance_color();
    assert_eq!(owner.poll_prepared_color(), Some(Err("Color renderer preparation timed out".into())), "the deadline's wake alone fails the request");
}

#[test]
fn a_worker_step_submits_at_most_one_queued_capture_and_delivers_at_most_one_readback() {
    let (mut worker, _preparation) = bound_worker(Default::default());
    let (owner, commands, _chrome, _reply) = channels(Default::default());
    let view = ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    worker.set_view(view, Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. }).unwrap();
    let readbacks: Vec<_> = (0..100).map(|_| owner.request_capture(crate::display_color::ViewColor::Srgb).unwrap()).collect();
    for command in commands.try_iter() {
        if let Command::Capture(color, reply) = command { worker.captures.push_back(PendingCapture { color, reply, presenter: None }); }
    }
    let paused = worker.renderer.hold_compiles();
    pollster::block_on(worker.advance_captures());
    drop(paused);
    let mut results: Vec<Option<Result<ReadbackImage, String>>> = readbacks.iter().map(|_| None).collect();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while results.iter().any(Option::is_none) {
        let (queued, flying) = (worker.captures.len(), worker.capture_flights.len());
        pollster::block_on(worker.advance_captures());
        let handled = queued - worker.captures.len();
        assert!(handled <= 1, "one step took {handled} captures from the queue");
        assert!(worker.capture_flights.len() + 1 >= flying, "one step delivered {} readbacks", flying - worker.capture_flights.len());
        let mut sent = 0;
        for (result, readback) in results.iter_mut().zip(&readbacks).filter(|(result, _)| result.is_none()) {
            if let Ok(image) = readback.0.try_recv() { *result = Some(image); sent += 1; }
        }
        assert!(sent <= handled + 1, "one step replied to {sent} captures");
        let delivered = results.iter().flatten().count();
        if !worker.captures_runnable() {
            worker.renderer.wait_idle().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(std::time::Instant::now() < deadline, "{delivered} of 100 captures were delivered");
    }
    let failures: Vec<_> = results.into_iter().flatten().filter_map(Result::err).collect();
    assert!(failures.is_empty(), "every capture reads back: {failures:?}");
}

const COMPOSED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const COMPOSED_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

#[derive(Default)]
struct PublishedLayer {
    idle: AtomicBool,
    hidden: AtomicBool,
    fallbacks: std::sync::Mutex<Vec<(layer_render_wgpu::BackdropRegion, [f32; 4])>>,
    chrome: std::sync::Mutex<Option<Arc<crate::composed::ComposedChromeState>>>,
    frame: std::sync::Mutex<Option<ComposedFrame>>,
    present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    committed: std::sync::Mutex<Vec<[u32; 2]>>,
}

impl PublishedLayer {
    fn publish(&self, texture: &wgpu::Texture, geometry: u64) {
        self.publish_extent(texture, geometry, [texture.width(), texture.height()], 1.0);
    }

    fn publish_extent(&self, texture: &wgpu::Texture, geometry: u64, physical: [u32; 2], scale: f64) {
        self.publish_covered(texture, geometry, physical, scale, false);
    }

    fn publish_covered(&self, texture: &wgpu::Texture, geometry: u64, physical: [u32; 2], scale: f64, covers_canvas: bool) {
        self.publish_flags(texture, geometry, physical, scale, covers_canvas, false);
    }

    fn publish_flags(&self, texture: &wgpu::Texture, geometry: u64, physical: [u32; 2], scale: f64, covers_canvas: bool, hides_content: bool) {
        {
            let mut frame = self.frame.lock().unwrap();
            let revision = frame.as_ref().map_or(1, |frame| frame.revision + 1);
            let glass_fallbacks = self.fallbacks.lock().unwrap().clone();
            *frame = Some(ComposedFrame { texture: texture.clone(), elevated: Vec::new(), geometry, turned_at: 0, physical, scale, corner_radius: 15.0, revision, coverage: Vec::new(), glass_fallbacks, chrome: self.chrome.lock().unwrap().clone(), covers_canvas, hides_content, feedback: 0, lease: None });
        }
        let present = self.present.lock().unwrap().clone();
        if let Some(present) = present { present(); }
    }
}

struct UncoveredOverlay;

impl ComposedOverlay for UncoveredOverlay {
    fn targets(&self, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> bool { true }
    fn bind(&mut self, _: &wgpu::Device, _: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> { None }
    fn to_buffer(&self, rect: [u32; 4], _: &wgpu::Texture) -> [u32; 4] { rect }
}

impl ComposedLayer for PublishedLayer {
    fn composes(&self) -> bool { true }
    fn canvas_idle(&self) -> bool { self.idle.load(Ordering::Acquire) }
    fn canvas_hidden(&self) -> bool { self.hidden.load(Ordering::Acquire) }
    fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
    fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
    fn commit(&self, _: &ComposedFrame, physical: [u32; 2]) { self.committed.lock().unwrap().push(physical); }
    fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
    fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> { Box::new(UncoveredOverlay) }
    fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
    fn canvas_gpu_failed(&self, _: &str) {}
}

#[test]
fn a_composed_canvas_starts_and_presents_each_ui_frame_over_its_own_pixels() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome"), size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let harness = QuietWorker::start_with_first_present([128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    for geometry in [0, 1] {
        chrome.publish(&texture, geometry);
        assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok(), "UI frame {geometry} presents through the idle canvas");
    }
    while harness.presented_rx.try_recv().is_ok() {}
    chrome.publish_extent(&texture, 2, [96, 64], 1.0);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_err(), "active canvas waits instead of pairing resized UI over old canvas pixels");
    chrome.idle.store(true, Ordering::Release);
    chrome.publish_extent(&texture, 2, [96, 64], 1.0);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok(), "idle canvas presents resized UI alone instead of stalling");
    harness.stop();
}

#[test]
fn a_covered_gallery_frame_presents_ui_alone_while_uncovered_and_pending_work_present_canvas() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let make_tex = |w: u32, h: u32| gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let full = make_tex(128, 128);
    let small = make_tex(96, 64);
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&full, 0);
    let mut harness = QuietWorker::start_with_first_present([128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    while harness.presented_rx.try_recv().is_ok() {}

    let read_inside = |harness: &QuietWorker| {
        let samples = harness.texels.lock().unwrap().take().unwrap();
        samples.last().copied().expect("presented frame texel")[1]
    };
    let drawing_picture = |[r, g, b, _]: [u8; 4]| r > 150 && g < 100 && b < 100;

    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_covered(&full, 0, [128, 128], 1.0, false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok());
    let uncovered = read_inside(&harness);
    assert!(drawing_picture(uncovered), "uncovered frame draws the live canvas: {uncovered:?}");

    chrome.hidden.store(true, Ordering::Release);
    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_covered(&full, 0, [128, 128], 1.0, true);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok());
    assert_eq!(read_inside(&harness), [0, 0, 0, 255], "covered Gallery frame skips the drawing underlay at equal size");

    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_covered(&small, 1, [96, 64], 1.0, true);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok(), "covered Gallery presents resized UI alone over retained 128x128 view");
    assert_eq!(read_inside(&harness), [0, 0, 0, 255]);

    chrome.publish_covered(&small, 1, [96, 64], 1.0, false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_err(), "uncovering restores geometry waiting on mismatched extent");

    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_covered(&full, 0, [128, 128], 1.0, false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok());
    let restored = read_inside(&harness);
    assert!(drawing_picture(restored), "uncovering restores the first matching canvas: {restored:?}");

    chrome.hidden.store(false, Ordering::Release);
    chrome.publish_covered(&small, 1, [96, 64], 1.0, true);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_err(), "owner switching to Canvas vetoes covered UI-alone shortcut");

    chrome.hidden.store(true, Ordering::Release);
    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_covered(&full, 0, [128, 128], 1.0, true);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok());
    assert_eq!(read_inside(&harness), [0, 0, 0, 255]);

    *harness.texels.lock().unwrap() = Some(Vec::new());
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok(), "pending drawing submission still presents behind covered Gallery");
    let pending = read_inside(&harness);
    assert!(drawing_picture(pending), "pending drawing work draws live canvas: {pending:?}");

    harness.stop();
}

#[test]
fn a_composed_canvas_shows_the_ui_before_its_first_document_frame() {
    struct Idle;
    impl WakeHost for Idle {
        fn wake_canvas(&self) {}
        fn chrome_ready(&self, _: u64) {}
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
    }
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("launch cover"), size: wgpu::Extent3d { width: 96, height: 64, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let (presented, presented_rx) = mpsc::channel();
    let platform = CanvasPlatform::test();
    let chrome = Arc::new(PublishedLayer::default());
    let mut worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
        platform, QuietParent(presented, Arc::default(), Arc::default(), false, Arc::default(), Arc::default()), None, Arc::new(Idle), Default::default(), localization, None, Some(chrome.clone())).unwrap();
    chrome.publish_flags(&texture, 0, [96, 64], 1.0, false, true);
    assert!(presented_rx.recv_timeout(Duration::from_secs(30)).is_ok(), "the launch cover presents before the canvas has a document");
    drop(worker.stop());
}

#[test]
fn a_composed_ui_alone_frame_keeps_the_rounded_window_corners_transparent_and_draws_glass_without_a_canvas() {
    struct Woken(mpsc::Sender<()>);
    impl WakeHost for Woken {
        fn wake_canvas(&self) { let _ = self.0.send(()); }
        fn chrome_ready(&self, _: u64) {}
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
    }
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("launch cover"), size: wgpu::Extent3d { width: 96, height: 64, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let (presented, presented_rx) = mpsc::channel();
    let (woken, woken_rx) = mpsc::channel();
    let texels = PresentedTexels::new(std::sync::Mutex::new(Some(Vec::new())));
    let platform = CanvasPlatform::test();
    let chrome = Arc::new(PublishedLayer::default());
    let region = layer_render_wgpu::BackdropRegion::rounded([8., 16., 48., 32.], [4.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE);
    let mut worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
        platform, QuietParent(presented, Arc::default(), Arc::default(), false, Arc::default(), texels.clone()), None, Arc::new(Woken(woken)), Default::default(), localization, None, Some(chrome.clone())).unwrap();
    *chrome.fallbacks.lock().unwrap() = vec![(region, [0.5, 0.5, 0.5, 1.])];
    chrome.publish_flags(&texture, 0, [96, 64], 1.0, false, true);
    assert!(presented_rx.recv_timeout(Duration::from_secs(30)).is_ok(), "the first UI frame presents before the canvas has a document");
    let [corner, inside] = texels.lock().unwrap().take().unwrap()[0];
    assert_eq!(corner[3], 0, "the first frame of a floating window leaves the area outside its rounded corner transparent: {corner:?}");
    assert!(inside[..3].iter().all(|v| v.abs_diff(128) <= 1) && inside[3] == 255,
        "the first frame already shows the body of still glass whose canvas is not drawn yet: {inside:?}");
    while !worker.glass_ready() {
        woken_rx.recv_timeout(Duration::from_secs(30)).expect("the owner hears that glass can be drawn");
    }
    let still = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("glass still"), size: texture.size(), mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    gpu.factory.queue().write_texture(still.as_image_copy(), &[200, 80, 40, 255].repeat(96 * 64),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(96 * 4), rows_per_image: None }, still.size());
    *chrome.chrome.lock().unwrap() = Some(Arc::new(crate::composed::ComposedChromeState { blurs_artwork: false,
        revision: 1, surround: [0., 0., 0., 1.], backdrops: vec![region], elevated_backdrops: Vec::new(), style: Default::default(),
        still: Some((still, [0., 0., 96., 64.])),
    }));
    while presented_rx.try_recv().is_ok() {}
    *texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_flags(&texture, 0, [96, 64], 1.0, false, true);
    assert!(presented_rx.recv_timeout(Duration::from_secs(30)).is_ok());
    drop(worker.stop());
    let [_, glass] = *texels.lock().unwrap().take().unwrap().last().unwrap();
    assert!(glass.iter().zip([200, 80, 40, 255]).all(|(got, want)| got.abs_diff(want) <= 1), "glass blurs the still while the drawing has no canvas: {glass:?}");
}

struct ArtworkGlassWorker {
    worker: Worker,
    chrome: Arc<PublishedLayer>,
    presented: mpsc::Receiver<()>,
    texels: PresentedTexels,
    report: Arc<FrameReport>,
    status: Arc<ChromeStatus>,
    clock: Arc<BrowserWorkerClock>,
    now: u64,
    ui: wgpu::Texture,
    still: wgpu::Texture,
    region: layer_render_wgpu::BackdropRegion,
}

impl ArtworkGlassWorker {
    const PAINT: [u8; 4] = [36, 200, 60, 255];
    const STILL: [u8; 4] = [200, 80, 40, 255];
    const EXTENT: [u32; 2] = [96, 64];

    fn new() -> Self {
        let color = layer_core::color::DocumentColor::default();
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let chrome = Arc::new(PublishedLayer::default());
        let (presented_tx, presented) = mpsc::channel();
        let texels = PresentedTexels::new(std::sync::Mutex::new(Some(Vec::new())));
        let (owner, _commands, _chrome_rx, _reply) = channels(color);
        let status = Arc::new(ChromeStatus::new(0));
        let now = 1_000_000_000;
        let clock = BrowserWorkerClock::new(now, BROWSER_PERIOD_NS);
        let host = WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), texels.clone())),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: clock.clone(),
        };
        let mut worker = pollster::block_on(Worker::new(
            host, Arc::new(NoopWake), Arc::default(), status.clone(),
            WorkerSlots { report: owner.report.clone(), ..WorkerSlots::default() }, color, &localization,
        )).unwrap();
        worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
        let texture = |label, usage| worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
            label: Some(label), size: wgpu::Extent3d { width: Self::EXTENT[0], height: Self::EXTENT[1], depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: COMPOSED_FORMAT, usage, view_formats: &[],
        });
        let (ui, still) = (texture("panels", COMPOSED_USAGE), texture("glass still", COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST));
        worker.renderer.queue().write_texture(still.as_image_copy(), &Self::STILL.repeat((Self::EXTENT[0] * Self::EXTENT[1]) as usize),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(Self::EXTENT[0] * 4), rows_per_image: None }, still.size());
        let region = layer_render_wgpu::BackdropRegion::rounded([8., 16., 48., 32.], [4.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE);
        Self { report: owner.report.clone(), worker, chrome, presented, texels, status, clock, now, ui, still, region }
    }

    fn publish(&self, revision: u64, still: bool) {
        *self.chrome.chrome.lock().unwrap() = Some(Arc::new(crate::composed::ComposedChromeState {
            blurs_artwork: true, revision, surround: [0., 0., 0., 1.], backdrops: vec![self.region], elevated_backdrops: Vec::new(),
            style: Default::default(), still: still.then(|| (self.still.clone(), [0., 0., 96., 64.])),
        }));
        self.chrome.publish_flags(&self.ui, 0, Self::EXTENT, 1.0, false, still);
    }

    fn next_serial(&mut self) -> u64 {
        self.clock.end();
        self.now += BROWSER_PERIOD_NS;
        self.clock.begin(self.now, true);
        self.clock.host_frame().unwrap().serial
    }

    fn flush(&mut self) -> (usize, usize, Option<[u8; 4]>) {
        *self.texels.lock().unwrap() = Some(Vec::new());
        self.worker.flush_present(false, &self.report, &AtomicUsize::new(0)).unwrap();
        let glass = self.texels.lock().unwrap().take().unwrap().last().map(|[_, glass]| *glass);
        (std::iter::from_fn(|| self.presented.try_recv().ok()).count(), self.chrome.committed.lock().unwrap().len(), glass)
    }

    fn compile_until(&mut self, ready: impl Fn(&mut Worker) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !ready(&mut self.worker) {
            assert!(std::time::Instant::now() < deadline, "pipelines did not compile");
            self.worker.renderer.drive_shader_compilation();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn prepare_live(&mut self) {
        pollster::block_on(self.worker.presenter.prepare(&self.worker.renderer)).unwrap();
        self.compile_until(|w| w.presenter.prepare_chrome(&w.renderer));
        self.worker.chrome.first = FirstChrome::Visible;
    }

    fn publish_mode(&self, revision: u64, opaque: bool, hides_content: bool) {
        *self.chrome.chrome.lock().unwrap() = Some(Arc::new(crate::composed::ComposedChromeState {
            blurs_artwork: !opaque, revision, surround: [0.025, 0.025, 0.025, 1.0],
            backdrops: if opaque { Vec::new() } else { vec![self.region] }, elevated_backdrops: Vec::new(),
            style: Default::default(), still: (!opaque && hides_content).then(|| (self.still.clone(), [0., 0., Self::EXTENT[0] as f32, Self::EXTENT[1] as f32])),
        }));
        self.chrome.publish_flags(&self.ui, 0, Self::EXTENT, 1.0, false, hides_content);
    }

    fn submit_until(&mut self, packet: FramePacket<'_>, done: impl Fn(&WgpuRasterizer) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            assert!(std::time::Instant::now() < deadline, "renderer did not reach expected state");
            if self.worker.renderer.can_submit() { let _ = self.worker.renderer.submit_when_ready(packet, None); }
            self.worker.renderer.wait_idle().unwrap();
            if done(&self.worker.renderer) { break; }
        }
    }

    fn sample_glass(&mut self) -> (bool, u64) {
        let woken = self.status.wakes();
        self.worker.prepare_and_report_glass(&self.report);
        (self.report.glass_ready.load(Ordering::Acquire), self.status.wakes() - woken)
    }

    fn go_cold(&mut self) -> impl Sized + use<> {
        let paused = self.worker.renderer.hold_compiles();
        self.worker.presenter = layer_render_wgpu::ViewportPresenter::for_surface_cold(
            &self.worker.renderer, self.worker.config.format, self.worker.view_color.surface(),
        ).unwrap();
        paused
    }

    fn draw_paint(&mut self) -> ViewState {
        let [width, height] = Self::EXTENT;
        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), width, height,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
        let SourceTarget::Paint(paint) = doc.scene().source_target(doc.scene().order()[0]).unwrap() else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
            layer_core::color::source::rgba8_source(Self::EXTENT, |_, _| Self::PAINT).into(),
        ));
        let view = ViewState { width_px: width, height_px: height, document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let packet = FramePacket {
            time_seconds: 0., view, document_extent: Self::EXTENT, scene: doc.scene(), inspect_mask: None, selection_overlays: None,
            dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: true, commit_rasters: true,
            composite_all: true, blend_space: Default::default(),
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !self.worker.renderer.showing_drawing() {
            assert!(std::time::Instant::now() < deadline, "the drawing did not show");
            if self.worker.renderer.can_submit() { let _ = self.worker.renderer.submit_when_ready(packet, None); }
            self.worker.renderer.wait_idle().unwrap();
        }
        view
    }
}

fn close_to(got: Option<[u8; 4]>, want: [u8; 4], tolerance: u8) -> bool {
    got.is_some_and(|got| got.iter().zip(want).all(|(got, want)| got.abs_diff(want) <= tolerance))
}

fn compiles_within_two_frames(present_due: bool) -> bool {
    let now = web_time::Instant::now();
    let mut scheduler = layer_render_wgpu::web_pacer::WebCompileScheduler::new(Arc::new(|| {}));
    scheduler.declare_required(0, now);
    (1..=2).any(|serial| scheduler.step_frame(serial, now, 0, present_due).0.is_some())
}

#[test]
fn panels_that_blur_artwork_hold_until_their_picture_or_the_live_canvas_can_be_drawn() {
    let mut glass = ArtworkGlassWorker::new();
    let paused = glass.go_cold();
    glass.worker.presenter.prepare_chrome(&glass.worker.renderer);
    glass.publish(1, true);
    glass.next_serial();
    let frame1 = glass.chrome.latest().unwrap();
    assert_eq!(glass.worker.select_composed_route(glass.chrome.as_ref(), &frame1, Some(DrawableTarget::default())), ComposedRoute::Ui { draw_held_base: false });
    assert_eq!(glass.worker.prepare_composed_route(glass.chrome.as_ref(), &frame1, Some(DrawableTarget::default())), ComposedRoute::Hold);
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "a frame waiting for its pipelines leaves the browser frame to compilation");
    assert_eq!(glass.flush(), (0, 0, None), "a cold picture neither presents nor acknowledges its panels");
    drop(paused);
    glass.compile_until(|worker| worker.presenter.ui_pipelines_ready(&worker.renderer, true, true, false, false, false));
    assert!(!compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "a drawable picture keeps its browser frame");
    let (presents, commits, texel) = glass.flush();
    assert_eq!((presents, commits, glass.worker.shown_chrome), (1, 1, 1));
    assert!(close_to(texel, ArtworkGlassWorker::STILL, 2), "the panels blur their picture: {texel:?}");

    glass.publish(2, true);
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "a browser frame that already presented reserves nothing more");
    glass.next_serial();
    assert!(!compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "the next browser frame is kept for the new panels");
    assert_eq!(glass.flush().0, 1);

    *glass.chrome.chrome.lock().unwrap() = Some(Arc::new(crate::composed::ComposedChromeState {
        blurs_artwork: true, revision: 99, surround: [0., 0., 0., 1.], backdrops: vec![glass.region], elevated_backdrops: Vec::new(),
        style: Default::default(), still: Some((glass.still.clone(), [0., 0., 96., 64.])),
    }));
    glass.chrome.publish_flags(&glass.ui, 0, ArtworkGlassWorker::EXTENT, 1.0, false, false);
    glass.next_serial();
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "a bare still with transparent UI must reserve no Web frame");
    assert_eq!(glass.flush(), (0, 2, None), "a bare still without hides_content must hold instead of clearing outside glass");

    *glass.chrome.chrome.lock().unwrap() = None;
    glass.chrome.publish_flags(&glass.ui, 0, ArtworkGlassWorker::EXTENT, 1.0, false, false);
    glass.next_serial();
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "genuinely transparent startup UI must reserve no Web frame");
    assert_eq!(glass.flush(), (0, 2, None), "genuinely transparent startup UI must hold before a live base exists");

    glass.publish(3, false);
    glass.next_serial();
    assert_eq!(glass.worker.select_composed_route(glass.chrome.as_ref(), &glass.chrome.latest().unwrap(), Some(DrawableTarget::default())), ComposedRoute::Hold);
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "panels with nothing to blur leave the browser frame to compilation");
    assert_eq!(glass.flush(), (0, 2, None), "panels with nothing to blur are neither drawn nor acknowledged");
    glass.publish(4, false);
    let final_rev = glass.chrome.latest().unwrap().revision;
    glass.next_serial();
    assert_eq!(glass.flush(), (0, 2, None));

    let view = glass.draw_paint();
    glass.worker.last_view = Some(view);
    glass.worker.pending_present = true;
    glass.compile_until(|worker| worker.presenter.pipelines_ready(&worker.renderer) && worker.presenter.chrome_ready()
        && worker.presenter.canvas_glass_ready(&worker.renderer, false, false));
    glass.compile_until(|worker| {
        worker.prepare_initial_chrome();
        worker.renderer.wait_idle().unwrap();
        worker.chrome.first == FirstChrome::Ready
    });
    glass.next_serial();
    assert!(compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "a drawable canvas whose panels are not granted yet reserves nothing");
    assert_eq!(glass.flush(), (0, 2, None), "the held panels wait for the grant");
    assert!(glass.worker.chrome.grant(glass.worker.chrome.requested));
    assert!(!compiles_within_two_frames(glass.worker.present_blocked_for_compile()), "the granted canvas keeps its browser frame for the unchanged panels");
    let (presents, commits, texel) = glass.flush();
    assert_eq!((presents, commits, glass.worker.shown_chrome), (1, 3, final_rev), "the held panels present once over the live canvas");
    assert!(close_to(texel, ArtworkGlassWorker::PAINT, 16), "the panels blur the live artwork: {texel:?}");
}

#[test]
fn a_replaced_presenter_reports_its_glass_lost_and_ready_again_with_one_wake_for_each_change() {
    let mut glass = ArtworkGlassWorker::new();
    glass.compile_until(|worker| worker.presenter.prepare_chrome(&worker.renderer) && worker.presenter.glass_ready());
    let (ready, _) = glass.sample_glass();
    assert!(ready);
    assert_eq!(glass.sample_glass(), (true, 0), "an unchanged report wakes nobody");
    let paused = glass.go_cold();
    assert_eq!(glass.sample_glass(), (false, 1), "a replaced presenter reports its glass lost");
    assert_eq!(glass.sample_glass(), (false, 0));
    drop(paused);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match glass.sample_glass() {
            (true, woken) => break assert_eq!(woken, 1, "glass ready again wakes once"),
            (false, woken) => assert_eq!(woken, 0),
        }
        assert!(std::time::Instant::now() < deadline, "the replaced presenter never compiled its glass");
        glass.worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_composed_canvas_crops_bucketed_ui_alone_and_waits_before_presenting_resized_ui() {
    let events = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    struct RecordingSurface {
        events: Arc<std::sync::Mutex<Vec<String>>>,
        presented: mpsc::Sender<()>,
    }
    impl CanvasSurface for RecordingSurface {
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { Some(wgpu::TextureFormat::Rgba8UnormSrgb) }
        fn on_offscreen_present(&mut self, extent: [u32; 2]) {
            self.events.lock().unwrap().push(format!("present:{extent:?}"));
            let _ = self.presented.send(());
        }
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { Ok(None) }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { Ok(crate::display_color::ViewColor::Srgb) }
        fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
        fn take_initial_commit(&mut self) -> bool { false }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { (0, Default::default()) }
        fn feedback_pending(&self) -> bool { false }
        fn watching_display(&self) -> bool { false }
        fn set_clock(&mut self, _: Arc<FrameClock>) {}
        fn has_viewport(&self) -> bool { true }
        fn geometry(&mut self, geometry: Geometry) -> bool {
            self.events.lock().unwrap().push(format!("geom:{}:r{}", geometry.epoch, geometry.corner_radius));
            true
        }
        fn initial_commit(&self) {}
        fn launch_frame(&self, _: Arc<LaunchCompletion>) {}
        fn feedback(&mut self, _: u64, _: FrameFeedback) {}
        fn set_viewport_crop(&mut self, physical: [u32; 2], scale: OutputScale) {
            self.events.lock().unwrap().push(format!("crop:{physical:?}@{}", scale.factor()));
        }
    }
    struct RecordingParent(Arc<std::sync::Mutex<Vec<String>>>, mpsc::Sender<()>);
    impl CanvasParent for RecordingParent {
        fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(RecordingSurface { events: Arc::clone(&self.0), presented: self.1.clone() }))
        }
    }
    struct RecordingLayer {
        inner: PublishedLayer,
        events: Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl ComposedLayer for RecordingLayer {
        fn composes(&self) -> bool { true }
        fn latest(&self) -> Option<ComposedFrame> { self.inner.latest() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn commit(&self, frame: &ComposedFrame, physical: [u32; 2]) {
            self.events.lock().unwrap().push(format!("ack:{}:{physical:?}", frame.geometry));
        }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { self.inner.present_with(present); }
        fn overlay(&self, d: &wgpu::Device, f: wgpu::TextureFormat, c: layer_render_wgpu::SdrSurfaceColor, t: u32) -> Box<dyn ComposedOverlay> {
            self.inner.overlay(d, f, c, t)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }
    struct Idle;
    impl WakeHost for Idle {
        fn wake_canvas(&self) {}
        fn chrome_ready(&self, _: u64) {}
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let bucketed_texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("bucketed launch cover"), size: wgpu::Extent3d { width: 256, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let (presented, presented_rx) = mpsc::channel();
    let platform = CanvasPlatform::test();
    let chrome = Arc::new(RecordingLayer { inner: PublishedLayer::default(), events: Arc::clone(&events) });
    let mut worker = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0),
        platform, RecordingParent(Arc::clone(&events), presented), None, Arc::new(Idle), Default::default(), localization, None, Some(chrome.clone())).unwrap();
    chrome.inner.publish_flags(&bucketed_texture, 1, [180, 100], 1.5, false, true);
    assert!(presented_rx.recv_timeout(Duration::from_secs(30)).is_ok());
    assert_eq!(
        *events.lock().unwrap(),
        vec!["geom:1:r15", "crop:[180, 100]@1.5", "ack:1:[180, 100]", "present:[180, 100]"],
        "ui-alone must apply corner geometry, crop the bucketed buffer to exact physical extent, and ack atomically before present"
    );
    drop(worker.stop());
}

#[test]
fn reopened_standalone_navigator_clears_stale_image_and_publishes_refresh_on_idle_canvas() {
    let mut harness = QuietWorker::start([128, 128], false);
    let slot = harness.worker.navigator_handle();
    let target = NavigatorTarget {
        generation: 1,
        extent: [64, 64],
        placement: layer_render_wgpu::OverviewPlacement {
            bounds: [0., 0., 64., 64.],
            clip: None,
            work_area: [[0., 0.], [64., 0.], [64., 64.], [0., 64.]],
            outline_linear: [1.; 3],
            scale: 1.,
            opacity: 1.,
        },
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let drive_work = |harness: &mut QuietWorker| {
        loop {
            let _ = harness.worker.ready().unwrap();
            let waiting = harness.worker.next_frame() == FrameDemand::Work;
            if harness.worker.in_flight.load(Ordering::Acquire) == 0 && harness.worker.can_submit() && waiting {
                harness.submit_doc(&[], false);
            }
            if harness.worker.frames_idle() && !waiting && harness.worker.report.settled.load(Ordering::Acquire) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "worker settled");
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
            while harness.woke_rx.try_recv().is_ok() {}
        }
    };

    harness.worker.set_navigator(Some(target)).unwrap();
    while slot.lock().unwrap().is_none() {
        drive_work(&mut harness);
        if slot.lock().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "initial standalone Navigator published");
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
        }
    }
    let first = slot.lock().unwrap().clone().unwrap();
    assert!(harness.worker.showing_navigator());
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    harness.worker.set_navigator(None).unwrap();
    while slot.lock().unwrap().is_some() || harness.worker.showing_navigator() {
        assert!(std::time::Instant::now() < deadline, "hiding standalone Navigator clears outward slot");
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }

    let descriptor = harness.document.composition().color.paint_descriptor();
    let green = layer_core::raster::TileBlob::encode(descriptor, &[0, 255, 0, 255].repeat((layer_core::raster::TILE_SIZE * layer_core::raster::TILE_SIZE) as usize)).unwrap();
    let key = layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [0, 0] };
    let edited = layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData { tiles: [(key, layer_core::raster::RasterTile::backed(green))].into_iter().collect(), watercolor: None });
    harness.document.apply(layer_core::Edit::SetRaster { target: harness.target, revision: edited.clone() }).unwrap();
    harness.submit_doc(&[(harness.target, edited)], false);
    drive_work(&mut harness);
    assert!(harness.presented_rx.try_recv().is_ok(), "edited main canvas presented");
    assert!(slot.lock().unwrap().is_none(), "hidden Navigator stays empty across edits");
    assert!(!harness.worker.showing_navigator());
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    harness.worker.set_navigator(Some(target)).unwrap();
    while harness.worker.next_frame() != FrameDemand::Work {
        assert!(std::time::Instant::now() < deadline, "reopening standalone Navigator wakes idle canvas");
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }
    assert!(slot.lock().unwrap().is_none(), "reopening standalone Navigator must not publish stale pre-edit texture");
    assert!(!harness.worker.showing_navigator());

    drive_work(&mut harness);
    while slot.lock().unwrap().is_none() {
        assert!(std::time::Instant::now() < deadline, "standalone Navigator publishes refreshed texture on idle canvas");
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }
    let reopened = slot.lock().unwrap().clone().unwrap();
    assert!(reopened.revision > first.revision);
    assert_ne!(reopened.texture, first.texture);
    assert!(harness.worker.showing_navigator());
    assert!(harness.presented_rx.try_recv().is_err(), "reopened standalone Navigator must publish without needing a main present");
    harness.stop();
}

#[test]
fn surface_presentation_front_buffers_only_settled_or_inking_canvas_frames() {
    let v0 = ViewState { width_px: 1920, height_px: 1200, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let v1 = ViewState { document_to_surface: [1., 0., 0., 1., 24., -12.], ..v0 };
    let v2 = ViewState { document_to_surface: [1., 0., 0., 1., 48., -24.], ..v0 };
    let now = web_time::Instant::now();
    let (fifo, shared) = (wgpu::PresentMode::Fifo, wgpu::PresentMode::SharedDemandRefresh);
    let mut presentation = SurfacePresentation::new(fifo, wgpu::TextureUsages::RENDER_ATTACHMENT, true);

    assert_eq!(presentation.ui_mode(true), fifo, "a new worker presents the open flight buffered");
    assert_eq!(presentation.mode(None, v0, true, false), fifo, "the dissolve into a new drawing stays buffered");
    assert_eq!(presentation.mode(Some(v0), v1, true, false), fifo, "a camera move before settling keeps settling");
    assert!(presentation.settling());
    presentation.settle();
    assert!(!presentation.settling());
    assert_eq!(presentation.mode(Some(v1), v1, true, false), shared, "the settled drawing waits for the pen front-buffered");

    assert_eq!(presentation.mode(Some(v1), v2, true, false), fifo);
    assert_eq!(presentation.mode(Some(v2), v2, true, false), fifo, "navigation stays buffered across pauses");
    presentation.settle();
    assert_eq!(presentation.mode(Some(v2), v2, true, false), fifo, "only ink leaves navigation");
    presentation.request_ink(now);
    assert_eq!(presentation.mode(Some(v2), v2, true, false), shared);

    assert_eq!(presentation.mode(Some(v2), v2, false, false), fifo, "the close flight leaves the front buffer at its first frame");
    assert_eq!(presentation.mode(Some(v2), v2, false, false), fifo, "the gallery presents buffered");
    assert_eq!(presentation.ui_mode(false), fifo, "the idle gallery presents buffered");
    assert!(!presentation.settling(), "the gallery never settles into the front buffer");
    presentation.request_ink(now);
    assert_eq!(presentation.mode(Some(v2), v2, false, false), fifo, "nothing front-buffers while the gallery shows");
    assert_eq!(presentation.mode(Some(v2), v2, true, false), fifo, "the open flight from the gallery presents buffered");
    assert!(presentation.settling(), "the drawing settles again once the open flight stops");
    presentation.settle();
    assert_eq!(presentation.mode(Some(v2), v2, true, false), shared);

    presentation.request_ink(now);
    assert_eq!(presentation.ui_mode(true), fifo, "a flight that starts while ink is front-buffered presents buffered");
    assert!(presentation.settling());
    assert_eq!(presentation.mode(Some(v2), v2, true, false), fifo, "composed flight frames stay buffered until the screen settles");
    presentation.request_ink(now);
    assert_eq!(presentation.mode(Some(v2), v2, true, false), shared, "a stroke front-buffers at once");

    let mut non_shared = SurfacePresentation::new(fifo, wgpu::TextureUsages::RENDER_ATTACHMENT, false);
    assert!(!non_shared.settling());
    non_shared.settle();
    non_shared.request_ink(now);
    assert_eq!(non_shared.mode(None, v0, true, false), fifo);
    assert_eq!(non_shared.ui_mode(true), fifo);
}

#[test]
fn frame_requests_ink_tracks_dabs_and_new_vector_previews() {
    let empty = Overlays::default();
    assert!(!frame_requests_ink(&[], None, &empty));
    assert!(!frame_requests_ink(&[], Some(&empty), &empty));

    let dab = Dab {
        center: layer_core::Point { x: 10., y: 20. },
        radii: [4.; 2],
        rotation: [1., 0.],
        dilution: 0.0, motion: [0.; 2],
        color_rgba_linear: [0., 0., 0., 1.],
        flow: 1.,
        hardness: 1.,
        texture_sign: [1.; 2],
        material: [0., 0., 1., 0.],
        previous: [0.; 4],
        contact: [0.; 4],
        previous_contact: [0.; 4],
        live: Default::default(),
    };
    assert!(frame_requests_ink(&[dab], Some(&empty), &empty));

    let document = layer_ui::new_drawing(64, 64, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let owner = document.scene().order()[0];
    use layer_core::authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Subpath};
    let paths: Arc<[PathItem]> = [PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([2., 3.])], false)]).unwrap()),
        Arc::default(),
    )].into();
    let preview = |revision| Overlays {
        vector_preview: Some(layer_render::VectorPreview { owner, paths: paths.clone(), revision }),
        ..Overlays::default()
    };
    let rev1 = preview(1);
    let rev2 = preview(2);
    assert!(frame_requests_ink(&[], Some(&empty), &rev1));
    assert!(!frame_requests_ink(&[], Some(&rev1), &rev1));
    assert!(frame_requests_ink(&[], Some(&rev1), &rev2));
    assert!(!frame_requests_ink(&[], Some(&rev2), &empty));
}

#[test]
fn a_composed_canvas_presents_matching_geometry_ui_and_pending_canvas_presents_immediately() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome"), size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let mut harness = QuietWorker::start_with_first_present([128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    while harness.presented_rx.try_recv().is_ok() {}
    harness.worker.clock.observe(1_000_000_000, 120_000_000);

    harness.worker.geometry = Some(Geometry { epoch: 2, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(40)).is_err(), "canvas waits for UI laid out for geometry epoch 2");
    chrome.publish(&texture, 2);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(120)).is_ok(), "matching UI geometry epoch presents before the 2-refresh quiet window");

    harness.view.document_to_surface[4] += 1.;
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    while harness.presented_rx.try_recv().is_ok() {}
    let (proof_tx, proof_rx) = mpsc::channel();
    harness.worker.set_proof(None, false, false, move |result| { let _ = proof_tx.send(result); });
    assert_eq!(proof_rx.recv_timeout(Duration::from_secs(5)).unwrap(), Ok(()));
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(120)).is_ok(), "a pending canvas present does not wait for the chrome quiet window");

    harness.view.document_to_surface[4] += 1.;
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    while harness.presented_rx.try_recv().is_ok() {}
    chrome.publish(&texture, 2);
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_err(), "a UI-only frame waits through the canvas quiet window");
    assert!(harness.presented_rx.recv_timeout(Duration::from_millis(400)).is_ok(), "a UI-only frame presents once the canvas goes quiet");
    harness.stop();
}

#[test]
fn composed_first_frame_handoff_applies_resize_presentation_in_both_orders() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    )).unwrap();
    let make_tex = |extent: [u32; 2]| gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed handoff chrome"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let (tex1, tex2) = (make_tex([129, 129]), make_tex([160, 120]));

    for ui_first in [true, false] {
        let chrome = Arc::new(PublishedLayer::default());
        chrome.publish_flags(&tex1, 1, [129, 129], 1.0, false, true);
        let mut harness = QuietWorker::start_until_chrome_ready(
            [160, 129], [129, 129], false, CanvasPlatform::test(), 1, true, Some(chrome.clone()),
        );
        while harness.presented_rx.try_recv().is_ok() {}
        chrome.committed.lock().unwrap().clear();
        *harness.texels.lock().unwrap() = Some(Vec::new());

        let submit_resized_green = |harness: &mut QuietWorker| {
            let SourceTarget::Paint(handle) = harness.target else { unreachable!() };
            harness.document.artwork.paint.get_mut(handle).unwrap().base = Some(
                layer_core::authored::PaintBase::new(layer_core::color::source::rgba8_source(harness.extent, |_, _| [40, 200, 40, 255]).into()),
            );
            harness.worker.geometry = Some(Geometry { epoch: 2, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
            harness.view = ViewState { width_px: 160, height_px: 120, document_to_surface: [1., 0., 0., 1., 0., 0.] };
            harness.submit_doc(&[], true);
            if harness.worker.can_submit() {
                harness.submit_doc(&[], false);
            }
        };

        if ui_first {
            chrome.publish_flags(&tex2, 2, [160, 120], 1.0, false, true);
            assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "ui_first: loading chrome must present ui-alone");
            while harness.presented_rx.try_recv().is_ok() {}
            chrome.committed.lock().unwrap().clear();
            harness.worker.start_chrome(0).unwrap();
            let premature = harness.presented_rx.recv_timeout(Duration::from_millis(40)).is_ok();
            if premature { harness.stop(); panic!("ui_first: mismatched chrome must not present"); }
            submit_resized_green(&mut harness);
        } else {
            submit_resized_green(&mut harness);
            harness.worker.start_chrome(0).unwrap();
            let premature = harness.presented_rx.recv_timeout(Duration::from_millis(40)).is_ok();
            if premature { harness.stop(); panic!("canvas_first: mismatched chrome must not present"); }
            chrome.publish(&tex2, 2);
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let visible = crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 0);
        let settled = |harness: &mut QuietWorker| {
            let _ = harness.worker.ready().unwrap();
            harness.worker.chrome_status().state() == visible
                && harness.worker.in_flight.load(Ordering::Acquire) == 0
                && harness.worker.presented_receipt().is_some()
                && harness.texels.lock().unwrap().as_ref().is_some_and(|samples| {
                    samples.iter().any(|&[_, center]| center[1] > 180 && center[0] < 80 && center[2] < 80)
                })
        };
        while !settled(&mut harness) {
            if std::time::Instant::now() >= deadline {
                let (state, in_flight) = (harness.worker.chrome_status().state(), harness.worker.in_flight.load(Ordering::Acquire));
                let (committed, texels) = (chrome.committed.lock().unwrap().clone(), harness.texels.lock().unwrap().clone());
                harness.stop();
                panic!("ui_first={ui_first}: handoff deadlocked: state={state:?} in_flight={in_flight} committed={committed:?} texels={texels:?}");
            }
            if harness.worker.chrome_status().state() == visible
                && harness.worker.in_flight.load(Ordering::Acquire) == 0
                && harness.worker.can_submit()
                && harness.worker.next_frame() == FrameDemand::Work
            {
                harness.submit_doc(&[], false);
            }
            let _ = harness.presented_rx.recv_timeout(Duration::from_millis(10));
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
        }
        assert!(chrome.committed.lock().unwrap().contains(&[160, 120]), "ui_first={ui_first}: expected composed commit at [160, 120]");
        harness.stop();
    }
}

#[test]
fn a_camera_move_during_the_first_frame_handoff_still_shows_the_drawing() {
    let extent = [4096; 2];
    for camera_first in [true, false] {
        for document_to_surface in [[1., 0., 0., 1., -3900., -3900.], [0.03, 0., 0., 0.03, -60., 0.]] {
            let mut harness = QuietWorker::start_until_chrome_ready(extent, [128; 2], false, CanvasPlatform::test(), 0, true, None);
            *harness.texels.lock().unwrap() = Some(Vec::new());
            harness.view.document_to_surface = document_to_surface;
            if camera_first { harness.submit_doc(&[], false); }
            harness.worker.start_chrome(0).unwrap();
            if !camera_first { harness.submit_doc(&[], false); }
            let visible = crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 0);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                let _ = harness.worker.ready().unwrap();
                let (state, in_flight) = (harness.worker.chrome_status().state(), harness.worker.in_flight.load(Ordering::Acquire));
                let shown = harness.texels.lock().unwrap().as_ref().is_some_and(|samples| samples.last().is_some_and(|&[_, center]| center[2] > 150 && center[0] < 90));
                if state == visible && in_flight == 0 && shown { break; }
                if in_flight == 0 && harness.worker.can_submit() && harness.worker.next_frame() == FrameDemand::Work { harness.submit_doc(&[], false); }
                if std::time::Instant::now() >= deadline {
                    harness.stop();
                    panic!("camera_first={camera_first} {document_to_surface:?}: the drawing never appeared at the new camera: state={state:?} in_flight={in_flight} shown={shown}");
                }
                let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
            }
            harness.stop();
        }
    }
}

#[test]
fn drawing_presented_waits_for_showing_drawing_present_and_resets_on_document_switch() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE,
        view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let mut harness = QuietWorker::start_with_first_present(
        [128, 128],
        [128, 128],
        false,
        CanvasPlatform::test(),
        0,
        Some(chrome.clone()),
        |_| {},
    );
    let first_doc = (harness.document.owner, harness.document.artwork.id);
    assert!(harness.worker.showing_drawing());
    assert_eq!(harness.worker.presented_receipt(), Some(PresentedReceipt { document: first_doc, complete: true }), "the whole first drawing is on screen");

    let mut second = layer_core::Document::new(
        layer_core::PortableId::random(),
        128,
        128,
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let paint_node = second.scene().order()[0];
    let layer_core::SourceTarget::Paint(paint) = second.scene().source_target(paint_node).unwrap() else {
        panic!("expected paint layer");
    };
    let source = layer_core::color::source::rgba8_source([128, 128], |_, _| [200, 60, 40, 255]);
    second.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(source.into()));
    let second_doc = (second.owner, second.artwork.id);
    harness.document = second;
    harness.worker.geometry = Some(Geometry { epoch: 2, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    harness.submit_doc(&[], true);

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while harness.worker.presented_receipt().is_some() {
        assert!(std::time::Instant::now() < deadline, "new document before matching chrome must clear presented_receipt");
        let _ = harness.worker.ready().unwrap();
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }
    assert_eq!(harness.worker.presented_receipt(), None, "the outgoing drawing's receipt never counts for the incoming one");

    chrome.publish(&texture, 2);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while harness.worker.presented_receipt().is_none_or(|r| r.document != second_doc)
        || !harness.worker.showing_drawing()
    {
        assert!(std::time::Instant::now() < deadline, "new document must present once chrome matches geometry");
        let _ = harness.worker.ready().unwrap();
        if harness.worker.in_flight.load(Ordering::Acquire) == 0
            && harness.worker.can_submit()
            && harness.worker.next_frame() == FrameDemand::Work
        {
            harness.submit_doc(&[], false);
        }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }
    assert!(harness.worker.showing_drawing());
    assert!(harness.presented_rx.try_recv().is_ok());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while harness.worker.presented_receipt() != Some(PresentedReceipt { document: second_doc, complete: true }) {
        assert!(std::time::Instant::now() < deadline, "the incoming drawing reports complete once its visible tiles are presented");
        let _ = harness.worker.ready().unwrap();
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
    }
    harness.stop();
}

#[test]
fn a_composed_switch_keeps_the_outgoing_picture_until_the_incoming_drawing_presents() {
    struct Signal(mpsc::Sender<()>);
    impl WakeHost for Signal {
        fn wake_canvas(&self) { let _ = self.0.send(()); }
        fn chrome_ready(&self, _: u64) { let _ = self.0.send(()); }
        fn brush_stamp(&self, _: u64) {}
        fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
    }
    let extent = [200, 120];
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let mut outgoing = QuietWorker::start_with_first_present(extent, extent, false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    assert!(outgoing.worker.presented_receipt().is_some());
    let texels = outgoing.texels.clone();
    *texels.lock().unwrap() = Some(Vec::new());
    chrome.publish(&texture, 0);
    assert!(outgoing.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let transition = CanvasTransition::new(outgoing.worker.surface_probe_info().expect("the outgoing canvas reports its buffer").buffer_extent);
    drop(outgoing.worker.stop_for_switch(transition.clone()));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);

    let mut document = layer_core::Document::new(layer_core::PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
    let layer_core::SourceTarget::Paint(paint) = document.scene().source_target(document.scene().order()[0]).unwrap() else { panic!("expected paint layer") };
    document.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |_, _| [40, 200, 40, 255]).into()));
    let platform = CanvasPlatform::test();
    let (woke, woken) = mpsc::channel();
    let mut incoming = RenderWorker::new_with_host(&ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)), ctk_loop::LoopStage(0), platform,
        QuietParent(mpsc::channel().0, Arc::default(), Arc::default(), false, Arc::default(), texels.clone()), None, Arc::new(Signal(woke)),
        document.composition().color, localization, Some(transition), Some(chrome.clone())).unwrap();
    incoming.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    while !incoming.ready().unwrap() {
        assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "the incoming worker starts");
    }
    incoming.prepare_startup(document.clone(), layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut reset = true;
    while incoming.presented_receipt().is_none() {
        assert!(std::time::Instant::now() < deadline, "the incoming drawing presents");
        let _ = incoming.ready().unwrap();
        incoming.grant_ready_chrome().unwrap();
        if incoming.startup.canvas_ready && incoming.in_flight.load(Ordering::Acquire) == 0 && incoming.can_submit()
            && (reset || incoming.next_frame() == FrameDemand::Work) {
            incoming.submit(FramePacket {
                time_seconds: 0., view, document_extent: extent, scene: document.scene(), inspect_mask: None, selection_overlays: None,
                dabs: &[], dab_batches: &[], restore_rasters: &[], stamp_publication: None, reset_layers: reset, commit_rasters: true,
                composite_all: reset, blend_space: Default::default(),
            }).unwrap();
            reset = false;
        }
        chrome.publish(&texture, 0);
        let _ = woken.recv_timeout(Duration::from_millis(10));
    }
    drop(incoming.stop());
    let texels = texels.lock().unwrap().take().unwrap();
    let outgoing_picture = |[r, g, b, _]: [u8; 4]| r > 150 && g < 100 && b < 100;
    let incoming_picture = |[r, g, b, _]: [u8; 4]| g > 150 && r < 100 && b < 100;
    let shown = texels.iter().position(|[_, texel]| incoming_picture(*texel)).unwrap_or_else(|| panic!("the incoming drawing presents: {texels:?}"));
    assert!(shown > 1, "the UI presents while the incoming drawing prepares: {texels:?}");
    assert!(texels[..shown].iter().all(|[_, texel]| outgoing_picture(*texel)), "every present before the incoming drawing shows the outgoing picture: {texels:?}");
}

#[test]
fn navigator_only_refresh_does_not_stall_composed_chrome_presents() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome nav test"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let mut harness = QuietWorker::start_with_first_present(
        [128, 128],
        [128, 128],
        false,
        CanvasPlatform::test(),
        0,
        Some(chrome.clone()),
        |_| {},
    );
    let slot = harness.worker.navigator_handle();
    let target = NavigatorTarget {
        generation: 1,
        extent: [64, 64],
        placement: layer_render_wgpu::OverviewPlacement {
            bounds: [0., 0., 64., 64.],
            clip: None,
            work_area: [[0., 0.], [64., 0.], [64., 64.], [0., 64.]],
            outline_linear: [1.; 3],
            scale: 1.,
            opacity: 1.,
        },
    };
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}
    harness.worker.clock.observe(1_000_000_000, 120_000_000);
    std::thread::sleep(Duration::from_millis(260));
    chrome.publish(&texture, 0);
    assert!(
        harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_ok(),
        "baseline idle canvas must already be past the 240ms quiet window before Navigator refresh"
    );
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    harness.worker.set_navigator(Some(target)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while slot.lock().unwrap().is_none() {
        let _ = harness.worker.ready().unwrap();
        if harness.worker.in_flight.load(Ordering::Acquire) == 0
            && harness.worker.can_submit()
            && harness.worker.next_frame() == FrameDemand::Work
        {
            harness.submit_doc(&[], false);
        }
        assert!(std::time::Instant::now() < deadline, "standalone Navigator must publish");
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(5));
    }
    assert!(harness.presented_rx.try_recv().is_err(), "Navigator-only refresh must not trigger a main present");

    chrome.publish(&texture, 0);
    assert!(
        harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_ok(),
        "composed UI frame after Navigator-only refresh must present immediately without waiting for the 240ms canvas quiet window"
    );
    harness.stop();
}

#[test]
fn ui_frames_present_at_once_while_startup_brush_is_still_compiling() {
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed chrome startup brush test"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    chrome.publish(&texture, 0);
    let mut harness = QuietWorker::start_with_first_present(
        [128, 128],
        [128, 128],
        false,
        CanvasPlatform::test(),
        0,
        Some(chrome.clone()),
        |_| {},
    );
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}
    harness.worker.clock.observe(1_000_000_000, 120_000_000);
    std::thread::sleep(Duration::from_millis(260));
    chrome.publish(&texture, 0);
    assert!(
        harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_ok(),
        "baseline idle canvas must be past the 240ms quiet window"
    );
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    harness.worker.finish_startup_catalog();
    let pencil = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    harness.worker.prepare_startup(harness.document.clone(), pencil, false).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut saw_unready = false;
    let mut presented_while_compiling = false;
    while !harness.worker.startup.complete {
        let _ = harness.worker.ready().unwrap();
        assert_ne!(
            harness.worker.next_frame(),
            FrameDemand::Work,
            "StartupBrush work must not demand a host canvas frame"
        );
        if !harness.worker.startup.brush_ready {
            saw_unready = true;
            if !presented_while_compiling {
                chrome.publish(&texture, 0);
                assert!(
                    harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_ok(),
                    "UI frame must present at once while StartupBrush is still compiling"
                );
                presented_while_compiling = true;
            }
        }
        assert!(std::time::Instant::now() < deadline, "StartupBrush must complete without host canvas frames: {:?}", harness.worker.startup);
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(5));
        while harness.woke_rx.try_recv().is_ok() {}
    }
    assert!(saw_unready && presented_while_compiling, "test must observe UI present before StartupBrush finishes");
    assert!(harness.worker.startup.brush_ready);
    assert_ne!(harness.worker.next_frame(), FrameDemand::Work);

    chrome.publish(&texture, 0);
    assert!(
        harness.presented_rx.recv_timeout(Duration::from_millis(80)).is_ok(),
        "UI frame after StartupBrush completes must present immediately without resetting the quiet window"
    );
    harness.stop();
}

#[test]
fn composed_chrome_frame_never_uses_another_revisions_still_backdrops() {
    use crate::composed::ComposedChromeState;
    struct OwnedChromeLayer {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
        ui_wakes: Arc<AtomicUsize>,
    }
    impl OwnedChromeLayer {
        fn new() -> Self {
            Self {
                frame: std::sync::Mutex::new(None),
                present: std::sync::Mutex::new(None),
                ui_wakes: Arc::new(AtomicUsize::new(0)),
            }
        }
        fn publish_with(&self, texture: &wgpu::Texture, geometry: u64, chrome: Arc<ComposedChromeState>) {
            {
                let mut slot = self.frame.lock().unwrap();
                let revision = slot.as_ref().map_or(1, |f| f.revision + 1);
                *slot = Some(ComposedFrame {
                    texture: texture.clone(),
                    elevated: Vec::new(),
                    geometry,
                    turned_at: 0,
                    physical: [texture.width(), texture.height()],
                    scale: 1.0,
                    corner_radius: 0.0,
                    revision,
                    coverage: Vec::new(),
                    glass_fallbacks: Vec::new(),
                    chrome: Some(chrome),
                    covers_canvas: false,
                    hides_content: false,
                    feedback: 0,
                    lease: None,
                });
            }
            if let Some(present) = self.present.lock().unwrap().clone() { present(); }
        }
    }
    impl ComposedLayer for OwnedChromeLayer {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn wake_ui(&self) { self.ui_wakes.fetch_add(1, Ordering::AcqRel); }
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("composed pairing chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        texture.as_image_copy(),
        &vec![0u8; 128 * 128 * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: None },
        texture.size(),
    );

    let glass_region = layer_render_wgpu::BackdropRegion::rounded(
        [0., 0., 128., 128.],
        [8.; 4],
        layer_render_wgpu::BackdropRegion::SQUIRCLE,
    )
    .with_contrast([0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04]);
    let state_rev1 = Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0., 0., 0., 1.],
        backdrops: vec![glass_region],
        elevated_backdrops: Vec::new(),
        style: Default::default(),
        still: None,
    });
    let state_rev2 = Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 2,
        surround: [0., 0., 0., 1.],
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
        style: Default::default(),
        still: None,
    });

    let chrome = Arc::new(OwnedChromeLayer::new());
    chrome.publish_with(&texture, 0, Arc::clone(&state_rev1));
    let mut harness = QuietWorker::start_with_first_present(
        [128, 128],
        [128, 128],
        false,
        CanvasPlatform::test(),
        0,
        Some(chrome.clone()),
        |_| {},
    );
    while harness.presented_rx.try_recv().is_ok() {}
    *harness.texels.lock().unwrap() = Some(Vec::new());

    harness.worker.chrome = 2;
    harness.worker.backdrops = Vec::new();
    harness.worker.present_chrome().unwrap();
    harness.view.document_to_surface[4] += 1.;
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());

    let texels_under_rev1 = harness.texels.lock().unwrap().take().unwrap();
    let [_, sample_rev1] = *texels_under_rev1.last().expect("presented sample under frame 1");
    assert!(
        sample_rev1[1] > 140 && sample_rev1[2] > 140,
        "stale ChromeUpdate rev 2 stripped rev 1 still glass before frame 2 arrived: {sample_rev1:?}"
    );
    assert_eq!(
        harness.worker.chrome_status().state(),
        crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 1)
    );

    while harness.presented_rx.try_recv().is_ok() {}
    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish_with(&texture, 0, Arc::clone(&state_rev2));
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let texels_under_rev2 = harness.texels.lock().unwrap().take().unwrap();
    let [_, sample_rev2] = *texels_under_rev2.last().expect("presented sample under frame 2");
    assert!(
        sample_rev2[0] > 170 && sample_rev2[1] < 70 && sample_rev2[2] < 70,
        "frame 2 did not switch atomically to rev 2 empty still backdrops: {sample_rev2:?}"
    );
    let expected_rev2 = crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 2);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while harness.worker.chrome_status().state() != expected_rev2 {
        assert!(std::time::Instant::now() < deadline, "frame 2 did not publish rev 2 status ({:?})", harness.worker.chrome_status().state());
        std::thread::sleep(Duration::from_millis(5));
    }
    let wakes_before_steady = chrome.ui_wakes.load(Ordering::Acquire);
    while harness.presented_rx.try_recv().is_ok() {}
    chrome.publish_with(&texture, 0, Arc::clone(&state_rev2));
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    assert_eq!(chrome.ui_wakes.load(Ordering::Acquire), wakes_before_steady, "unchanged composed present must not spuriously wake UI");
    harness.stop();
}

#[test]
fn startup_chrome_grants_visibility_and_moving_masks_do_not_wake_owner() {
    use crate::composed::ComposedChromeState;
    struct MovingMaskLayer {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl MovingMaskLayer {
        fn new() -> Self {
            Self { frame: std::sync::Mutex::new(None), present: std::sync::Mutex::new(None) }
        }
        fn publish_masks(&self, texture: &wgpu::Texture, chrome: Arc<ComposedChromeState>) {
            {
                let mut slot = self.frame.lock().unwrap();
                let revision = slot.as_ref().map_or(1, |f| f.revision + 1);
                *slot = Some(ComposedFrame {
                    texture: texture.clone(),
                    elevated: Vec::new(),
                    geometry: 0,
                    turned_at: 0,
                    physical: [texture.width(), texture.height()],
                    scale: 1.0,
                    corner_radius: 0.0,
                    revision,
                    coverage: Vec::new(),
                    glass_fallbacks: Vec::new(),
                    chrome: Some(chrome),
                    covers_canvas: false,
                    hides_content: false,
                    feedback: 0,
                    lease: None,
                });
            }
            if let Some(present) = self.present.lock().unwrap().clone() { present(); }
        }
    }
    impl ComposedLayer for MovingMaskLayer {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn wake_ui(&self) {}
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    )).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("moving mask chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        texture.as_image_copy(), &vec![0u8; 128 * 128 * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: None }, texture.size(),
    );

    let make_state = |revision: u64, x: f32, surround: [f32; 4]| {
        let r = layer_render_wgpu::BackdropRegion::rounded([x, 16., 48., 96.], [8.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE)
            .with_contrast([0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04]);
        Arc::new(ComposedChromeState { blurs_artwork: false, revision, surround, backdrops: vec![r], elevated_backdrops: Vec::new(), style: Default::default(), still: None })
    };

    let layer = Arc::new(MovingMaskLayer::new());
    layer.publish_masks(&texture, make_state(1, 0., [0.1, 0.1, 0.1, 1.]));
    let harness = QuietWorker::start_with_first_present(
        [128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(layer.clone()), |_| {},
    );
    assert_eq!(
        harness.worker.chrome_status().state(),
        crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 1),
        "startup chrome must reach FirstChrome::Visible without ScaledStillBackdrops"
    );
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    for step in 1..=6u32 {
        layer.publish_masks(&texture, make_state(1, step as f32 * 8., [0.1, 0.1, 0.1, 1.]));
        assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "step {step} must present moving mask");
        assert_eq!(
            harness.worker.chrome_status().state(),
            crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 1),
            "step {step} must keep style revision 1"
        );
    }
    assert!(
        harness.woke_rx.try_recv().is_err(),
        "moving masks with stable style revision must trigger zero notify_chrome_ready owner wakes"
    );

    layer.publish_masks(&texture, make_state(2, 48., [0.8, 0.8, 0.8, 1.]));
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let want_rev2 = crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 2);
    while harness.worker.chrome_status().state() != want_rev2 {
        assert!(std::time::Instant::now() < deadline, "style revision 2 did not reach owner: {:?}", harness.worker.chrome_status().state());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(harness.woke_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "style revision bump wakes owner");
    harness.stop();
}

#[test]
fn composed_chrome_pairing_handles_both_orders_resize_and_split_epoch() {
    use crate::composed::ComposedChromeState;
    struct OrderLayer {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl OrderLayer {
        fn new() -> Self { Self { frame: std::sync::Mutex::new(None), present: std::sync::Mutex::new(None) } }
        fn publish(&self, texture: &wgpu::Texture, geometry: u64, chrome: Arc<ComposedChromeState>) {
            {
                let mut slot = self.frame.lock().unwrap();
                let revision = slot.as_ref().map_or(1, |f| f.revision + 1);
                *slot = Some(ComposedFrame {
                    texture: texture.clone(), elevated: Vec::new(), geometry, turned_at: 0, physical: [texture.width(), texture.height()],
                    scale: 1.0, corner_radius: 0.0, revision, coverage: Vec::new(), glass_fallbacks: Vec::new(),
                    chrome: Some(chrome), covers_canvas: false, hides_content: false, feedback: 0, lease: None,
                });
            }
            if let Some(present) = self.present.lock().unwrap().clone() { present(); }
        }
    }
    impl ComposedLayer for OrderLayer {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let make_tex = |w: u32, h: u32| {
        let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("order pairing chrome"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
        });
        gpu.factory.queue().write_texture(
            tex.as_image_copy(), &vec![0u8; (w * h * 4) as usize],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None }, tex.size(),
        );
        tex
    };
    let tex_a = make_tex(128, 128);
    let tex_b = make_tex(160, 128);
    let glass = |w: f32| layer_render_wgpu::BackdropRegion::rounded(
        [0., 0., w, 128.], [8.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE,
    ).with_contrast([0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04]);

    let chrome = Arc::new(OrderLayer::new());
    chrome.publish(&tex_a, 0, Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1, surround: [0., 0., 0., 1.], backdrops: Vec::new(), elevated_backdrops: Vec::new(), style: Default::default(),
        still: None,
    }));
    let mut harness = QuietWorker::start_with_first_present([128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    while harness.presented_rx.try_recv().is_ok() {}
    *harness.texels.lock().unwrap() = Some(Vec::new());

    chrome.publish(&tex_a, 0, Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 2, surround: [0., 0., 0., 1.], backdrops: vec![glass(128.)], elevated_backdrops: Vec::new(), style: Default::default(),
        still: None,
    }));
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let [_, with_glass] = *harness.texels.lock().unwrap().take().unwrap().last().unwrap();
    assert!(with_glass[1] > 140 && with_glass[2] > 140, "ChromeFrame-first rev 2 must apply its own glass immediately: {with_glass:?}");

    *harness.texels.lock().unwrap() = Some(Vec::new());
    harness.worker.chrome = 1;
    harness.worker.backdrops = Vec::new();
    harness.worker.present_chrome().unwrap();
    harness.view.document_to_surface[4] += 1.;
    harness.submit_doc(&[], false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let [_, after_late_update] = *harness.texels.lock().unwrap().take().unwrap().last().unwrap();
    assert!(after_late_update[1] > 140 && after_late_update[2] > 140, "late ChromeUpdate rev 1 must not clobber presented rev 2 glass: {after_late_update:?}");

    while harness.presented_rx.try_recv().is_ok() {}
    harness.worker.geometry = Some(Geometry { epoch: 2, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    harness.view.width_px = 160;
    chrome.publish(&tex_b, 2, Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 3, surround: [0., 0., 0., 1.], backdrops: vec![glass(160.)], elevated_backdrops: Vec::new(), style: Default::default(),
        still: None,
    }));
    harness.submit_doc(&[], false);
    let expected_rev3 = crate::glass::ChromeState::Visible(harness.worker.chrome_status().owner, 3);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while harness.worker.chrome_status().state() != expected_rev3 {
        assert!(std::time::Instant::now() < deadline, "resize + geometry epoch 2 did not present rev 3");
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.stop();
}

#[test]
fn composed_same_size_document_switch_refreshes_glass_without_stale_previous_document() {
    use crate::composed::ComposedChromeState;
    struct DocLayer {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl DocLayer {
        fn new() -> Self { Self { frame: std::sync::Mutex::new(None), present: std::sync::Mutex::new(None) } }
        fn publish(&self, texture: &wgpu::Texture, geometry: u64, chrome: Arc<ComposedChromeState>) {
            {
                let mut slot = self.frame.lock().unwrap();
                let revision = slot.as_ref().map_or(1, |f| f.revision + 1);
                *slot = Some(ComposedFrame {
                    texture: texture.clone(), elevated: Vec::new(), geometry, turned_at: 0, physical: [texture.width(), texture.height()],
                    scale: 1.0, corner_radius: 0.0, revision, coverage: Vec::new(), glass_fallbacks: Vec::new(),
                    chrome: Some(chrome), covers_canvas: false, hides_content: false, feedback: 0, lease: None,
                });
            }
            if let Some(present) = self.present.lock().unwrap().clone() { present(); }
        }
    }
    impl ComposedLayer for DocLayer {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(), &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    )).unwrap();
    let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("doc switch chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        tex.as_image_copy(), &vec![0u8; 128 * 128 * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: None }, tex.size(),
    );

    let glass = layer_render_wgpu::BackdropRegion::rounded(
        [0., 0., 128., 128.], [8.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE,
    );
    let chrome = Arc::new(DocLayer::new());
    chrome.publish(&tex, 0, Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1, surround: [0., 0., 0., 1.], backdrops: vec![glass], elevated_backdrops: Vec::new(), style: Default::default(),
        still: None,
    }));
    let mut harness = QuietWorker::start_with_first_present([128, 128], [128, 128], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    let doc_a = harness.document.clone();
    while harness.presented_rx.try_recv().is_ok() {}
    *harness.texels.lock().unwrap() = Some(Vec::new());
    chrome.publish(&tex, 0, Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 2, surround: [0., 0., 0., 1.], backdrops: vec![glass], elevated_backdrops: Vec::new(), style: Default::default(),
        still: None,
    }));
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "doc A chrome present did not arrive");
    let [_, doc_a_sample] = *harness.texels.lock().unwrap().take().unwrap().last().unwrap();
    assert!(doc_a_sample[0] > doc_a_sample[1].saturating_add(50), "doc A glass should reflect red doc A: {doc_a_sample:?}");

    let doc_b = layer_core::authored::PortableId::random();
    let mut next_doc = layer_core::Document::new(
        doc_b, 128, 128, layer_core::DocumentNames { paint: "Photo".into(), paper: "Paper".into() },
    );
    let SourceTarget::Paint(handle) = next_doc.working.target.unwrap() else { unreachable!() };
    next_doc.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
        layer_core::color::source::rgba8_source([128, 128], |_, _| [40, 200, 40, 255]).into(),
    ));
    let switch_to = |harness: &mut QuietWorker, next_doc: layer_core::Document| -> [u8; 4] {
        harness.document = next_doc;
        harness.target = harness.document.working.target.unwrap();
        while harness.presented_rx.try_recv().is_ok() {}
        *harness.texels.lock().unwrap() = Some(Vec::new());
        harness.submit_doc(&[], true);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut presented_new = false;
        loop {
            assert!(std::time::Instant::now() < deadline, "same-size doc switch did not present");
            let _ = harness.worker.ready().unwrap();
            if presented_new && harness.worker.presented_receipt().is_some() && harness.worker.frames_idle() && harness.worker.next_frame() != FrameDemand::Work {
                break;
            }
            if harness.presented_rx.try_recv().is_ok() && harness.worker.presented_receipt().is_some() {
                presented_new = true;
                if harness.worker.frames_idle() && harness.worker.next_frame() != FrameDemand::Work { break; }
            }
            if harness.worker.in_flight.load(Ordering::Acquire) == 0
                && harness.worker.can_submit()
                && harness.worker.next_frame() == FrameDemand::Work
            {
                harness.submit_doc(&[], false);
            }
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
        }
        harness.texels.lock().unwrap().take().unwrap().last().copied().expect("presented sample")[1]
    };

    let doc_b_sample = switch_to(&mut harness, next_doc);
    assert!(
        doc_b_sample[1] > doc_b_sample[0].saturating_add(80),
        "same-size doc B must refresh blurred glass to green doc B instead of showing stale red doc A: {doc_b_sample:?}"
    );

    let doc_a2_sample = switch_to(&mut harness, doc_a);
    assert!(
        doc_a2_sample[0] > doc_a2_sample[1].saturating_add(50),
        "returning to doc A must refresh blurred glass to red doc A instead of showing stale green doc B: {doc_a2_sample:?}"
    );
    harness.stop();
}

#[test]
fn a_brush_preview_whose_paper_bakes_after_startup_arrives_without_canvas_frames() {
    let mut harness = QuietWorker::start([256, 256], false);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.;
    brush.grain = Some(layer_core::BrushGrain {
        texture: Some(AssetId(layer_core::paper::paper_asset_id("sand").into())),
        ..layer_core::BrushGrain::paper(1.)
    });
    let points: Vec<_> = (0..=16).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 16. + i as f32 * 14., y: 64. }, pressure: 1., tilt: [0.; 2], twist: 0., elapsed_micros: i * 4000,
    }).collect();
    let stroke = layer_core::Stroke::new(layer_core::StrokeId(1), harness.target, layer_core::StrokeTool::Brush, brush.clone(), Arc::from(points)).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, harness.document.composition().color.space, &mut dabs);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    assert!(style.is_stamp());
    let request = layer_render::BrushStampRequest {
        style, dabs, bounds: layer_core::Rect::from_extent([256, 128]), shape_strength: None, size: [256, 128], colored_ground: None,
        pad: false,
    };
    assert!(harness.worker.request_brush_stamp(3, &request).unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let image = loop {
        if let Some(image) = harness.worker.take_brush_stamp() { break image; }
        if harness.woke_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_err() {
            harness.stop();
            panic!("the brush preview never arrived while its paper waited to bake");
        }
    };
    harness.stop();
    assert_eq!(image.unwrap().request_id, 3);
}

#[test]
fn a_chunked_pad_strip_arrives_during_60hz_canvas_frames_without_making_frames_late() {
    let mut harness = QuietWorker::start([256, 256], false);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    (brush.diameter, brush.spacing) = (120., 0.05);
    let points: Vec<_> = (0..=40).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 160. + i as f32 * 59., y: 160. }, pressure: 1., tilt: [0.; 2], twist: 0., elapsed_micros: i * 4000,
    }).collect();
    let stroke = layer_core::Stroke::new(layer_core::StrokeId(1), harness.target, layer_core::StrokeTool::Brush, brush.clone(), Arc::from(points)).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, harness.document.composition().color.space, &mut dabs);
    let request = layer_render::BrushStampRequest {
        style: layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush), dabs,
        bounds: layer_core::Rect::from_extent([2680, 320]), shape_strength: None, size: [536, 64], colored_ground: None, pad: true,
    };
    assert!(harness.worker.request_brush_stamp(1, &request).unwrap());
    let warm_deadline = std::time::Instant::now() + Duration::from_secs(15);
    while harness.worker.take_brush_stamp().is_none() {
        assert!(harness.woke_rx.recv_timeout(warm_deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "warm strip timed out");
    }
    while harness.presented_rx.try_recv().is_ok() {}
    while harness.woke_rx.try_recv().is_ok() {}

    let (period, start) = (Duration::from_micros(16_667), std::time::Instant::now());
    let (mut next_tick, mut frames, mut max_lat, mut arrived) = (start, 0u32, Duration::ZERO, None);
    harness.worker.set_brush_stamp_moving(true);
    assert!(harness.worker.request_brush_stamp(2, &request).unwrap());
    while arrived.is_none() && start.elapsed() < Duration::from_secs(2) {
        let now = std::time::Instant::now();
        if now < next_tick {
            let _ = harness.woke_rx.recv_timeout(next_tick - now);
            arrived = harness.worker.take_brush_stamp().map(|r| (start.elapsed(), r.unwrap()));
            continue;
        }
        frames += 1;
        harness.view.document_to_surface[4] = ((frames % 15) + 1) as f32;
        let sent = std::time::Instant::now();
        harness.submit_doc(&[], false);
        let wait_until = sent + Duration::from_millis(200);
        loop {
            let rem = wait_until.saturating_duration_since(std::time::Instant::now());
            assert!(!rem.is_zero(), "frame {frames} stalled");
            if harness.presented_rx.recv_timeout(rem.min(Duration::from_millis(2))).is_ok() {
                max_lat = max_lat.max(sent.elapsed());
                break;
            }
            if let Some(r) = harness.worker.take_brush_stamp() { arrived = Some((start.elapsed(), r.unwrap())); }
        }
        next_tick += period;
        if let Some(r) = harness.worker.take_brush_stamp() { arrived = Some((start.elapsed(), r.unwrap())); }
    }
    harness.stop();
    let (elapsed, image) = arrived.expect("strip must arrive during 60 Hz frames");
    assert_eq!(image.request_id, 2);
    assert!(frames >= 1 && elapsed < Duration::from_secs(1) && max_lat < period, "frames={frames} elapsed={elapsed:?} max_lat={max_lat:?}");
}

#[test]
fn cancel_brush_stamp_replaces_in_flight_strip_with_new_request() {
    let mut harness = QuietWorker::start([256, 256], false);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    (brush.diameter, brush.spacing) = (120., 0.05);
    let points: Vec<_> = (0..=40).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 160. + i as f32 * 59., y: 160. }, pressure: 1., tilt: [0.; 2], twist: 0., elapsed_micros: i * 4000,
    }).collect();
    let stroke = layer_core::Stroke::new(layer_core::StrokeId(1), harness.target, layer_core::StrokeTool::Brush, brush.clone(), Arc::from(points)).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, harness.document.composition().color.space, &mut dabs);
    let request = layer_render::BrushStampRequest {
        style: layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush), dabs,
        bounds: layer_core::Rect::from_extent([2680, 320]), shape_strength: None, size: [536, 64], colored_ground: None, pad: true,
    };
    assert!(harness.worker.request_brush_stamp(10, &request).unwrap());
    harness.worker.cancel_brush_stamp();
    assert!(harness.worker.request_brush_stamp(11, &request).unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut seen = Vec::new();
    while !seen.contains(&11) {
        if let Some(image) = harness.worker.take_brush_stamp() { seen.push(image.unwrap().request_id); continue; }
        assert!(harness.woke_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "replacement timed out; seen={seen:?}");
    }
    harness.stop();
    assert!(!seen.contains(&10), "cancelled request still delivered: {seen:?}");
}

struct BrowserWorkerClock(std::sync::Mutex<(u64, HostFrame)>);
impl BrowserWorkerClock {
    fn new(now_ns: u64, period_ns: u64) -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::new((now_ns, HostFrame { serial: 0, timestamp_ns: 0, period_ns, active: false, visible: true }))))
    }
    fn begin(&self, now_ns: u64, visible: bool) {
        let mut g = self.0.lock().unwrap();
        g.0 = now_ns;
        g.1 = HostFrame { serial: g.1.serial + 1, timestamp_ns: now_ns, period_ns: g.1.period_ns, active: true, visible };
    }
    fn end(&self) { self.0.lock().unwrap().1.active = false; }
}
impl RuntimeClock for BrowserWorkerClock {
    fn now_ns(&self) -> u64 { self.0.lock().unwrap().0 }
    fn host_frame(&self) -> Option<HostFrame> { Some(self.0.lock().unwrap().1) }
}

struct SharedCountingWaker(Arc<AtomicUsize>);
impl LoopWaker for SharedCountingWaker {
    fn wake(&self) { self.0.fetch_add(1, Ordering::AcqRel); }
    fn wait_until(&self, _: Option<u64>) {}
}

struct ManualLoopHost {
    clock: Arc<BrowserWorkerClock>,
    threads: ctk_loop::ThreadLoopHost,
    starts: Arc<std::sync::Mutex<Vec<ctk_loop::LoopStart>>>,
    wakes: Arc<AtomicUsize>,
}
struct ManualJoin;
impl ShellJoin for ManualJoin {
    fn join(self: Box<Self>) {}
    fn on_exit(self: Box<Self>, done: ctk_loop::ExitNotice) { done(); }
}
impl LoopHost for ManualLoopHost {
    fn clock(&self) -> Arc<dyn RuntimeClock> { self.clock.clone() }
    fn register(&self, _: LoopStage, _: &'static str) -> Result<ctk_loop::LoopSlot, String> {
        let starts = self.starts.clone();
        let wakes = self.wakes.clone();
        Ok(ctk_loop::LoopSlot::new(Arc::new(SharedCountingWaker(wakes)), move |start| {
            starts.lock().unwrap().push(start);
            Ok(Box::new(ManualJoin))
        }))
    }
    fn job_lane(&self, name: &str) -> Result<ctk_loop::JobLane, String> { self.threads.job_lane(name) }
    fn exit_signal(&self) -> (ctk_loop::ExitNotice, Box<dyn ShellJoin>) { self.threads.exit_signal() }
}

struct BrowserWorker { worker: RenderWorker, body: Box<dyn LoopBody> }
impl BrowserWorker {
    fn drive_until(&mut self, phase: &str, mut done: impl FnMut(&mut RenderWorker) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done(&mut self.worker) {
            assert!(std::time::Instant::now() < deadline, "manual worker timed out in {phase}");
            let _ = (self.body.handle(), self.body.render(), self.worker.ready());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn stop(mut self) {
        drop(self.worker.stop());
        while self.body.handle() != Handled::Stop { let _ = self.body.render(); }
    }
}

const BROWSER_PERIOD_NS: u64 = 8_333_333;

struct BrowserScene {
    host: ManualLoopHost,
    presented_tx: mpsc::Sender<()>,
    presented_rx: mpsc::Receiver<()>,
    texels: PresentedTexels,
    loc: Arc<layer_ui::Localizer>,
    document: layer_core::Document,
    view: ViewState,
    now: u64,
}
impl BrowserScene {
    fn new() -> Self {
        let now = 1_000_000_000u64;
        let clock = BrowserWorkerClock::new(now, BROWSER_PERIOD_NS);
        let host = ManualLoopHost { threads: ctk_loop::ThreadLoopHost::with_condvars(clock.clone()), clock, starts: Arc::default(), wakes: Arc::default() };
        let (presented_tx, presented_rx) = mpsc::channel();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let document = layer_ui::new_drawing(128, 128, &loc).unwrap();
        let view = ViewState { width_px: 128, height_px: 128, document_to_surface: [1., 0., 0., 1., 0., 0.] };
        Self { host, presented_tx, presented_rx, texels: PresentedTexels::default(), loc, document, view, now }
    }
    fn serial(&mut self, visible: bool) {
        self.host.clock.end();
        self.now += BROWSER_PERIOD_NS;
        self.host.clock.begin(self.now, visible);
    }
    fn presents(&self) -> usize { std::iter::from_fn(|| self.presented_rx.try_recv().ok()).count() }
    fn render_next(&mut self, w: &mut BrowserWorker, visible: bool) -> (Option<u64>, usize) { self.serial(visible); (w.body.render(), self.presents()) }
    fn spawn(&self, transition: Option<CanvasTransition>, chrome: Option<Arc<dyn ComposedLayer>>) -> BrowserWorker {
        self.spawn_on(QuietParent(self.presented_tx.clone(), Arc::default(), Arc::default(), true, Arc::default(), self.texels.clone()), transition, chrome)
    }
    fn spawn_on(&self, parent: impl CanvasParent + 'static, transition: Option<CanvasTransition>, chrome: Option<Arc<dyn ComposedLayer>>) -> BrowserWorker {
        let mut platform = CanvasPlatform::test();
        platform.frames_in_flight = 2;
        let mut worker = RenderWorker::new_with_host(
            &self.host, LoopStage(0), platform, parent,
            None, Arc::new(NoopWake), self.document.composition().color, self.loc.clone(), transition, chrome,
        ).unwrap();
        worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
        BrowserWorker { worker, body: self.host.starts.lock().unwrap().remove(0)().expect("worker body") }
    }
    fn submit_to(doc: &layer_core::Document, w: &mut RenderWorker, view: ViewState, dabs: &[Dab], batches: &[DabBatch], reset: bool) {
        w.submit(FramePacket {
            time_seconds: 0., view, document_extent: doc.composition().size, scene: doc.scene(),
            inspect_mask: None, selection_overlays: None, dabs, dab_batches: batches, restore_rasters: &[],
            stamp_publication: None, reset_layers: reset, commit_rasters: true, composite_all: reset, blend_space: Default::default(),
        }).unwrap();
    }
    fn resubmit_if_due(doc: &layer_core::Document, w: &mut RenderWorker, view: ViewState) {
        if w.in_flight.load(Ordering::Acquire) == 0 && w.can_submit() && w.next_frame() == FrameDemand::Work { Self::submit_to(doc, w, view, &[], &[], false); }
    }
    fn shift(&mut self, w: &mut BrowserWorker) {
        self.view.document_to_surface[4] += 1.;
        Self::submit_to(&self.document, &mut w.worker, self.view, &[], &[], false);
    }
    fn dab(&self, w: &mut BrowserWorker, stroke_id: u64, center: [f32; 2], rgba: [f32; 4]) {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        let dab = Dab {
            center: layer_core::Point { x: center[0], y: center[1] }, radii: [24.; 2], rotation: [1., 0.], dilution: 0.0, motion: [0.; 2],
            color_rgba_linear: rgba, flow: 1., hardness: 1., texture_sign: [1.; 2], material: [0., 0., 1., 0.],
            previous: [0.; 4], contact: [0.; 4], previous_contact: [0.; 4], live: Default::default(),
        };
        let batch = DabBatch {
            preview_end: None, stroke_id: layer_core::StrokeId(stroke_id), target: self.document.working.target.unwrap(),
            kind: layer_render::DabBatchKind::Persistent, stroke_start: true, stroke_end: true, held_preview: false, first_dab: 0, dab_count: 1,
            first_stroke_dab: 0, style: layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush),
            damage: layer_core::Rect::from_extent(self.document.composition().size),
        };
        Self::submit_to(&self.document, &mut w.worker, self.view, &[dab], &[batch], false);
    }
    fn prepare_doc(&mut self, w: &mut BrowserWorker, reset: bool) {
        if !reset { self.view.document_to_surface[4] += 1.; }
        let (doc, view) = (&self.document, self.view);
        w.drive_until("init", |worker| worker.ready().unwrap());
        w.worker.prepare_startup(doc.clone(), layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
        w.worker.finish_startup_catalog().unwrap();
        w.drive_until("startup", |worker| worker.startup.canvas_ready && worker.startup.brush_ready);
        Self::submit_to(doc, &mut w.worker, view, &[], &[], reset);
        let status = w.worker.chrome_status().clone();
        w.drive_until("chrome_ready", |worker| {
            if status.value.load(Ordering::Acquire) == CHROME_READY { return true; }
            Self::resubmit_if_due(doc, worker, view);
            false
        });
        w.worker.start_chrome(0).unwrap();
    }
    fn settle(&mut self, w: &mut BrowserWorker) {
        self.present_until(w, "settle", |worker| worker.frames_idle() && worker.next_frame() != FrameDemand::Work);
    }
    fn present_until(&mut self, w: &mut BrowserWorker, phase: &str, mut done: impl FnMut(&mut RenderWorker) -> bool) {
        let (doc, view, clock, now) = (&self.document, self.view, &self.host.clock, &mut self.now);
        w.drive_until(phase, |worker| {
            if done(worker) { return true; }
            *now += BROWSER_PERIOD_NS;
            clock.begin(*now, true);
            Self::resubmit_if_due(doc, worker, view);
            false
        });
        let _ = self.presents();
    }
    fn park_for_switch(&mut self, w: &mut BrowserWorker, transition: CanvasTransition) -> usize {
        self.shift(w);
        let _retirement = w.worker.stop_for_switch(transition);
        while w.body.handle() != Handled::Stop { let _ = w.body.render(); }
        self.presents()
    }
}

#[test]
fn an_hdr_window_shows_highlights_above_white_as_far_as_the_screen_or_its_system_allows() {
    use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
    let color = layer_core::color::DocumentColor { space: layer_core::color::RgbSpace::Srgb, depth: layer_core::color::SampleDepth::F32 };
    let screen = |headroom: f32| ScreenColor::Described(CompositorDescription {
        primaries: Chromaticities::BT2020, target: Chromaticities::BT2020, transfer: Transfer::Pq, reference_white: 203., target_peak: Some(203. * headroom),
    });
    for (output, before, headroom, after) in [
        (HdrOutput::ScreenHeadroom(layer_render_wgpu::SdrSurfaceColor::ExtendedLinearSrgb), screen(4.), 4., Some(screen(1.))),
        (HdrOutput::SystemMapped(layer_render_wgpu::SdrSurfaceColor::ExtendedSrgb), ScreenColor::Unreported, SYSTEM_MAPPED_HEADROOM, None),
    ] {
        let mut s = BrowserScene::new();
        let root = s.document.artwork.root;
        s.document.artwork.compositions.get_mut(root).unwrap().color = color;
        let hdr = Arc::new(HdrScreen { output, color: std::sync::Mutex::new((1, before)), shown: Default::default() });
        let shown = || *hdr.shown.lock().unwrap();
        let mut w = s.spawn_on(HdrParent(s.presented_tx.clone(), hdr.clone()), None, None);
        w.worker.set_hdr_view(Some(Default::default()), false).unwrap();
        s.prepare_doc(&mut w, true);
        s.dab(&mut w, 1, [64.; 2], [4., 4., 4., 1.]);
        s.settle(&mut w);
        assert!(shown() > 1.5, "{output:?}: a highlight at four times white shows at {} times", shown());
        assert_eq!(w.worker.display_headroom, headroom, "{output:?}: the app hears how far above white the window shows");
        w.worker.set_hdr_view(Some(Default::default()), true).unwrap();
        s.present_until(&mut w, "the SDR preview", |_| shown() <= 1.01);
        w.worker.set_hdr_view(Some(Default::default()), false).unwrap();
        s.present_until(&mut w, "HDR after the preview", |_| shown() > 1.5);
        if let Some(after) = after {
            *hdr.color.lock().unwrap() = (2, after);
            s.present_until(&mut w, "a screen without headroom", |worker| shown() <= 1.01 && worker.display_headroom == 1.);
        }
        w.stop();
    }
}

#[test]
fn hdr_presentation_view_selects_exact_headroom_and_mode_across_outputs_and_proof() {
    use layer_render_wgpu::{HdrViewMode as M, SdrSurfaceColor as S};
    assert_eq!(HdrPresentation { output: None, headroom: 4., preview_sdr: false }.view(), (M::Shoulder, 1.));
    assert_eq!(HdrPresentation { output: None, headroom: 4., preview_sdr: true }.view(), (M::SdrRendition, 1.));
    for step in [1., 1.02, 4., 1.] {
        let p = HdrPresentation { output: Some(HdrOutput::ScreenHeadroom(S::ExtendedLinearSrgb)), headroom: step, preview_sdr: false };
        assert_eq!(p.view(), (M::Shoulder, step));
    }
    assert_eq!(
        HdrPresentation { output: Some(HdrOutput::ScreenHeadroom(S::ExtendedLinearSrgb)), headroom: 4., preview_sdr: true }.view(),
        (M::SdrRendition, 1.),
    );
    assert_eq!(
        HdrPresentation { output: Some(HdrOutput::SystemMapped(S::ExtendedSrgb)), headroom: 4., preview_sdr: false }.view(),
        (M::Compositor, 1.),
    );
    assert_eq!(
        HdrPresentation { output: Some(HdrOutput::SystemMapped(S::ExtendedSrgb)), headroom: 4., preview_sdr: true }.view(),
        (M::SdrRendition, 1.),
    );
}

#[test]
fn hdr_host_reports_exact_headroom_and_mode_without_output_across_headroom_steps_and_capture() {
    use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
    use layer_core::color::{DocumentColor, RgbColor, RgbSpace, SampleDepth, hdr::SdrRendition};

    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
    let base = RgbColor::new(RgbSpace::Srgb, [1., 84. / 255., 63. / 255., 1.]).unwrap().linear_in(RgbSpace::Srgb).unwrap();
    let red_plus_2 = [base[0] * 4., base[1] * 4., base[2] * 4., 1.];

    let capture = |w: &mut BrowserWorker| -> ReadbackImage {
        let cap = w.worker.request_capture(crate::display_color::ViewColor::Srgb).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(image) = cap.0.try_recv() { return image.unwrap(); }
            assert!(std::time::Instant::now() < deadline, "capture timed out");
            let _ = w.body.render();
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    {
        let mut s = BrowserScene::new();
        let root = s.document.artwork.root;
        s.document.artwork.compositions.get_mut(root).unwrap().color = color;
        let mut w = s.spawn(None, None);
        w.worker.set_hdr_view(Some(SdrRendition::default()), false).unwrap();
        s.prepare_doc(&mut w, true);
        s.dab(&mut w, 1, [64.; 2], red_plus_2);
        s.settle(&mut w);
        assert_eq!(w.worker.display_headroom, 1.0);
        let img_shoulder = capture(&mut w);
        let px_idx = 64 * img_shoulder.stride as usize + 64 * 4;
        let px = &img_shoulder.bytes[px_idx..px_idx + 3];
        for c in 0..3 {
            assert!(px[c].abs_diff([253, 83, 62][c]) <= 1, "capture follows shoulder at 1x: {px:?}");
        }
        w.worker.set_hdr_view(Some(SdrRendition::default()), true).unwrap();
        s.settle(&mut w);
        let img_sdr = capture(&mut w);
        let px_sdr_idx = 64 * img_sdr.stride as usize + 64 * 4;
        let px_sdr = &img_sdr.bytes[px_sdr_idx..px_sdr_idx + 3];
        assert!(px_sdr[1].abs_diff(px[1]) > 20, "capture follows Proof SDR: sdr={px_sdr:?} shoulder={px:?}");
        w.stop();
    }

    let screen = |headroom: f32| ScreenColor::Described(CompositorDescription {
        primaries: Chromaticities::of(RgbSpace::Srgb), target: Chromaticities::of(RgbSpace::Srgb),
        transfer: Transfer::Linear, reference_white: 203., target_peak: Some(203. * headroom),
    });
    let mut s = BrowserScene::new();
    let root = s.document.artwork.root;
    s.document.artwork.compositions.get_mut(root).unwrap().color = color;
    let hdr = Arc::new(HdrScreen {
        output: HdrOutput::ScreenHeadroom(layer_render_wgpu::SdrSurfaceColor::ExtendedLinearSrgb),
        color: std::sync::Mutex::new((1, screen(1.))),
        shown: Default::default(),
    });
    let mut w = s.spawn_on(HdrParent(s.presented_tx.clone(), hdr.clone()), None, None);
    w.worker.set_hdr_view(Some(SdrRendition::default()), false).unwrap();
    s.prepare_doc(&mut w, true);
    s.dab(&mut w, 1, [64.; 2], red_plus_2);
    s.settle(&mut w);
    for (rev, step) in [(1u64, 1.0f32), (2, 1.02), (3, 4.0), (4, 1.0)] {
        *hdr.color.lock().unwrap() = (rev, screen(step));
        s.present_until(&mut w, "headroom step", |worker| (worker.display_headroom - step).abs() < 1e-5);
        assert!((w.worker.display_headroom - step).abs() < 1e-5, "step {step}: headroom={}", w.worker.display_headroom);
    }
    w.worker.set_hdr_view(Some(SdrRendition::default()), true).unwrap();
    s.settle(&mut w);
    assert_eq!(w.worker.display_headroom, 1.0);
    w.stop();
}

#[test]
fn hdr_headroom_request_tracks_visibility_proof_depth_gallery_and_wakes_idle_screen() {
    use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth, hdr::SdrRendition};

    struct GalleryChrome {
        hidden: AtomicBool,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl ComposedLayer for GalleryChrome {
        fn composes(&self) -> bool { false }
        fn canvas_hidden(&self) -> bool { self.hidden.load(Ordering::Acquire) }
        fn latest(&self) -> Option<ComposedFrame> { None }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn commit(&self, _: &ComposedFrame, _: [u32; 2]) {}
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> { Box::new(UncoveredOverlay) }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    type WakeSlot = Arc<std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;
    struct TrackedHdrSurface {
        inner: QuietSurface,
        requests: Arc<std::sync::Mutex<Vec<bool>>>,
        wake: WakeSlot,
    }
    impl CanvasSurface for TrackedHdrSurface {
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { self.inner.offscreen_format() }
        fn on_offscreen_frame(&mut self, d: &wgpu::Device, q: &wgpu::Queue, t: &wgpu::Texture, e: [u32; 2]) { self.inner.on_offscreen_frame(d, q, t, e); }
        fn on_offscreen_present(&mut self, e: [u32; 2]) { self.inner.on_offscreen_present(e); }
        fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) { *self.wake.lock().unwrap() = Some(wake); }
        fn set_hdr_headroom_active(&mut self, active: bool) { self.requests.lock().unwrap().push(active); }
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { self.inner.compositor_gpu() }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { self.inner.target() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { self.inner.describe_hdr() }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { self.inner.compositor_describes_wide_color() }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { self.inner.describe_sdr() }
        fn dispatch(&mut self) -> Result<(), String> { self.inner.dispatch() }
        fn take_initial_commit(&mut self) -> bool { self.inner.take_initial_commit() }
        fn screen_color(&self) -> (u64, ScreenColor) { self.inner.screen_color() }
        fn feedback_pending(&self) -> bool { self.inner.feedback_pending() }
        fn watching_display(&self) -> bool { self.inner.watching_display() }
        fn set_clock(&mut self, clock: Arc<FrameClock>) { self.inner.set_clock(clock); }
        fn has_viewport(&self) -> bool { self.inner.has_viewport() }
        fn geometry(&mut self, g: Geometry) -> bool { self.inner.geometry(g) }
        fn initial_commit(&self) { self.inner.initial_commit(); }
        fn launch_frame(&self, c: Arc<LaunchCompletion>) { self.inner.launch_frame(c); }
        fn feedback(&mut self, id: u64, f: FrameFeedback) { self.inner.feedback(id, f); }
        fn set_viewport_crop(&mut self, p: [u32; 2], s: OutputScale) { self.inner.set_viewport_crop(p, s); }
    }
    struct TrackedHdrParent {
        presented: mpsc::Sender<()>,
        hdr: Arc<HdrScreen>,
        requests: Arc<std::sync::Mutex<Vec<bool>>>,
        wake: WakeSlot,
    }
    impl CanvasParent for TrackedHdrParent {
        fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(TrackedHdrSurface {
                inner: QuietSurface {
                    presented: self.presented.clone(), pause_before_sleep: Arc::default(), present_ms: Arc::default(),
                    initial_applied: false, initial_pending: AtomicBool::new(false), native_initial_callback: true,
                    texels: Arc::default(), hdr: Some(self.hdr.clone()),
                },
                requests: self.requests.clone(),
                wake: self.wake.clone(),
            }))
        }
    }

    let screen = |headroom: f32| ScreenColor::Described(CompositorDescription {
        primaries: Chromaticities::of(RgbSpace::Srgb), target: Chromaticities::of(RgbSpace::Srgb),
        transfer: Transfer::Linear, reference_white: 203., target_peak: Some(203. * headroom),
    });
    let mut s = BrowserScene::new();
    let root = s.document.artwork.root;
    s.document.artwork.compositions.get_mut(root).unwrap().color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
    let hdr = Arc::new(HdrScreen {
        output: HdrOutput::ScreenHeadroom(layer_render_wgpu::SdrSurfaceColor::ExtendedLinearSrgb),
        color: std::sync::Mutex::new((1, screen(4.))),
        shown: Default::default(),
    });
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let wake = Arc::new(std::sync::Mutex::new(None));
    let chrome = Arc::new(GalleryChrome { hidden: AtomicBool::new(false), present: Default::default() });
    let mut w = s.spawn_on(
        TrackedHdrParent { presented: s.presented_tx.clone(), hdr: hdr.clone(), requests: requests.clone(), wake: wake.clone() },
        None,
        Some(chrome.clone()),
    );
    w.worker.set_hdr_view(Some(SdrRendition::default()), false).unwrap();
    s.prepare_doc(&mut w, true);
    s.dab(&mut w, 1, [64.; 2], [4., 4., 4., 1.]);
    s.settle(&mut w);
    let last_req = || requests.lock().unwrap().last().copied();
    assert_eq!(last_req(), Some(true), "visible float artwork with Proof Off requests HDR");

    w.worker.set_hdr_view(Some(SdrRendition::default()), true).unwrap();
    s.settle(&mut w);
    assert_eq!(last_req(), Some(false), "Proof SDR/Print/gamut warning releases HDR request");

    w.worker.set_hdr_view(Some(SdrRendition::default()), false).unwrap();
    s.settle(&mut w);
    assert_eq!(last_req(), Some(true), "returning to Proof Off re-requests HDR");

    w.worker.set_hdr_view(None, false).unwrap();
    s.settle(&mut w);
    assert_eq!(last_req(), Some(false), "integer drawing releases HDR request");

    w.worker.set_hdr_view(Some(SdrRendition::default()), false).unwrap();
    s.settle(&mut w);
    assert_eq!(last_req(), Some(true), "float drawing re-requests HDR");

    chrome.hidden.store(true, Ordering::Release);
    if let Some(present) = chrome.present.lock().unwrap().clone() { present(); }
    s.present_until(&mut w, "gallery hides canvas", |_| last_req() == Some(false));

    chrome.hidden.store(false, Ordering::Release);
    if let Some(present) = chrome.present.lock().unwrap().clone() { present(); }
    s.present_until(&mut w, "gallery closes", |_| last_req() == Some(true));

    w.worker.set_hidden(true);
    s.present_until(&mut w, "app hidden", |_| last_req() == Some(false));

    w.worker.set_hidden(false);
    s.present_until(&mut w, "app visible", |_| last_req() == Some(true));

    s.settle(&mut w);
    let wakes_before = s.host.wakes.load(Ordering::Acquire);
    *hdr.color.lock().unwrap() = (2, screen(7.99988));
    (wake.lock().unwrap().as_ref().expect("display wake registered"))();
    assert!(s.host.wakes.load(Ordering::Acquire) > wakes_before, "display update wakes the paced worker while idle");
    s.present_until(&mut w, "idle headroom climb", |worker| (worker.display_headroom - 7.99988).abs() < 1e-4);
    w.stop();
}

#[test]
fn a_deferred_browser_present_records_the_newest_drawn_ink_once() {
    let mut s = BrowserScene::new();
    s.serial(true);
    let mut w = s.spawn(None, None);
    s.prepare_doc(&mut w, true);
    s.settle(&mut w);
    let recorder = Arc::new(crate::frame_record::FrameRecorder::idle());
    w.worker.set_recorder(Some(recorder.clone()));
    recorder.arm(7, 2, 16, crate::frame_record::BenchFlags::default());
    let ink = |ms: u64| InkFrame { mark: Some(layer_render::InkMark { stroke: layer_core::StrokeId(1), through_ns: ms * 1_000_000 }), canvas_update: true, final_stroke: None };

    s.serial(true);
    for (ms, at) in [(1, [0., 0.]), (2, [32., 64.])] {
        w.worker.set_ink(ink(ms));
        s.dab(&mut w, 1, at, [0., 1., 0., 1.]);
    }
    while w.body.render() == ctk_loop::RUN_AGAIN {}
    assert_eq!(s.presents(), 1);
    w.worker.set_ink(ink(3));
    s.dab(&mut w, 1, [0., 0.], [1., 0., 0., 1.]);
    assert_eq!((w.body.render(), s.presents()), (Some(s.now + 1), 0), "the drawn frame waits for the next browser frame");
    w.worker.set_ink(InkFrame::default());
    s.shift(&mut w);
    assert_eq!(s.render_next(&mut w, true).1, 1);

    let drain = recorder.drain(crate::frame_record::ShownSource::GpuDone);
    let rows: Vec<Vec<String>> = drain.frames_csv.lines().map(|row| row.split(',').map(str::to_owned).collect()).collect();
    assert_eq!(rows.iter().map(|row| (&*row[0], &*row[1], &*row[4], &*row[5], &*row[6])).collect::<Vec<_>>(),
        [("7", "2", "presented", "1", "2000000"), ("7", "2", "presented", "1", "3000000")],
        "one row per present, each with the newest ink its image draws: {}", drain.frames_csv);
    w.stop();
}

#[test]
fn browser_worker_coalesces_frames_flushes_at_boundaries_and_carries_serial_across_switch() {
    let mut s = BrowserScene::new();
    let dominant = |px: [u8; 4], ch: usize| (0..3).all(|i| i == ch || px[ch] > px[i].saturating_add(100));
    s.serial(true);
    let mut w = s.spawn(None, None);
    s.prepare_doc(&mut w, true);
    s.settle(&mut w);

    s.serial(true);
    *s.texels.lock().unwrap() = Some(Vec::new());
    s.dab(&mut w, 1, [0., 0.], [0., 1., 0., 1.]);
    s.dab(&mut w, 2, [32., 64.], [0., 0., 1., 1.]);
    while w.body.render() == ctk_loop::RUN_AGAIN {}
    let captured = s.texels.lock().unwrap().take().unwrap();
    assert_eq!(s.presents(), 1, "two queued frames in one browser frame must present once");
    assert!(captured.len() == 1 && dominant(captured[0][0], 1) && dominant(captured[0][1], 2), "dabs missing: {captured:?}");

    *s.texels.lock().unwrap() = Some(Vec::new());
    s.dab(&mut w, 3, [0., 0.], [1., 0., 0., 1.]);
    assert_eq!((w.body.render(), s.presents()), (Some(s.now + 1), 0), "third frame in spent serial must defer without spinning");
    assert_eq!(s.render_next(&mut w, true).1, 1);
    assert!(dominant(s.texels.lock().unwrap().take().unwrap()[0][0], 0));

    s.serial(true);
    s.shift(&mut w);
    for rate in 0..40u32 { w.worker.set_display_rate(60 + (rate % 2)); }
    assert_eq!((w.body.render(), s.presents()), (ctk_loop::RUN_AGAIN, 1), "service break must flush ready frame");
    while w.body.render() == ctk_loop::RUN_AGAIN {}
    assert_eq!(s.presents(), 0);

    s.serial(true);
    s.shift(&mut w);
    for rate in 0..31u32 { w.worker.set_display_rate(60 + (rate % 2)); }
    s.shift(&mut w);
    assert_eq!((w.body.render(), s.presents()), (ctk_loop::RUN_AGAIN, 1), "yield on step budget must flush drawn frame");
    assert_eq!((w.body.render(), s.presents()), (Some(s.now + 1), 0));
    assert_eq!(s.render_next(&mut w, true).1, 1);

    s.serial(true);
    w.worker.present_frames = false;
    s.shift(&mut w);
    let _ = w.body.render();
    assert_eq!(s.presents(), 0, "frame.present == false must stay respected");
    w.worker.present_frames = true;

    s.serial(true);
    s.shift(&mut w);
    let (cap_tx, cap_rx) = mpsc::channel();
    w.worker.capture_artwork(Box::new(move |_| { let _ = cap_tx.send(()); }));
    let _ = w.body.render();
    assert!(s.presents() == 1 && cap_rx.try_recv().is_ok(), "ready frame must flush before CaptureArtwork awaits");

    s.serial(true);
    let transition = CanvasTransition::new([128, 128]);
    assert_eq!(s.park_for_switch(&mut w, transition.clone()), 1, "ready frame must flush before Park exits");
    let mut incoming1 = s.spawn(Some(transition), None);
    s.prepare_doc(&mut incoming1, false);
    let _ = incoming1.body.render();
    assert_eq!(s.presents(), 0, "immediate transition adoption must carry presented_serial");
    assert_eq!(s.render_next(&mut incoming1, true).1, 1);
    s.settle(&mut incoming1);

    let transition2 = CanvasTransition::new([128, 128]);
    let mut incoming2 = s.spawn(Some(transition2.clone()), None);
    s.serial(true);
    s.prepare_doc(&mut incoming2, false);
    s.serial(true);
    assert_eq!(s.park_for_switch(&mut incoming1, transition2), 1);
    let _ = incoming2.body.render();
    assert_eq!(s.presents(), 0, "lazy transition adoption in Worker::present must carry presented_serial");
    assert_eq!(s.render_next(&mut incoming2, true).1, 1);
    incoming2.stop();
}

#[test]
fn browser_composed_chrome_defers_spent_serial_without_spinning_when_visible_or_hidden() {
    let mut s = BrowserScene::new();
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(&CanvasPlatform::test().create_instance(), &s.loc,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance))).unwrap();
    let texture = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("late chrome browser test"), size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    let push_chrome = |w: &mut BrowserWorker, s: &BrowserScene, hides: bool| {
        chrome.publish_flags(&texture, 0, [128, 128], 1.0, false, hides);
        (w.body.render(), s.presents())
    };
    chrome.publish_flags(&texture, 0, [128, 128], 1.0, false, true);
    let mut w = s.spawn(None, Some(chrome.clone()));
    s.serial(true);
    w.drive_until("composed_init", |worker| worker.ready().unwrap());
    let _ = w.body.render();
    assert_eq!(s.presents(), 1, "initial UI-only chrome presents once");
    assert_eq!(push_chrome(&mut w, &s, true), (Some(s.now + 1), 0), "late UI-only chrome must not spin Runnable");
    assert!(matches!(s.render_next(&mut w, true), (wake, 1) if wake != ctk_loop::RUN_AGAIN));

    s.serial(true);
    s.prepare_doc(&mut w, true);
    s.settle(&mut w);
    std::thread::sleep(Duration::from_millis(30));
    s.now += 30_000_000;
    s.serial(true);
    assert_eq!(push_chrome(&mut w, &s, false).1, 1);
    assert_eq!(push_chrome(&mut w, &s, false), (Some(s.now + 1), 0), "expired chrome quiet deadline in spent serial must not spin Runnable");

    assert_eq!(s.render_next(&mut w, false).1, 1);
    assert_eq!(push_chrome(&mut w, &s, false), (Some(s.now + BROWSER_PERIOD_NS), 0), "hidden spent serial must pace deferred chrome by one period");
    assert_eq!(s.render_next(&mut w, true).1, 1);
    w.stop();
}

#[test]
fn chrome_presents_continue_while_worker_processes_split_wet_preview() {
    use crate::composed::ComposedChromeState;
    struct SliderChrome {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl SliderChrome {
        fn new() -> Self {
            Self { frame: std::sync::Mutex::new(None), present: std::sync::Mutex::new(None) }
        }
        fn publish(&self, tex: &wgpu::Texture, rev: u64) {
            *self.frame.lock().unwrap() = Some(ComposedFrame {
                texture: tex.clone(),
                elevated: Vec::new(),
                geometry: 0,
                turned_at: 0,
                physical: [tex.width(), tex.height()],
                scale: 1.,
                corner_radius: 0.,
                revision: rev,
                coverage: Vec::new(),
                glass_fallbacks: Vec::new(),
                chrome: Some(Arc::new(ComposedChromeState { blurs_artwork: false,
                    revision: rev,
                    surround: [0., 0., 0., 1.],
                    backdrops: Vec::new(),
                    elevated_backdrops: Vec::new(),
                    style: Default::default(),
                    still: None,
                })),
                covers_canvas: false,
                hides_content: false,
                feedback: 0,
                lease: None,
            });
            if let Some(p) = self.present.lock().unwrap().clone() {
                p();
            }
        }
    }
    impl ComposedLayer for SliderChrome {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    )).unwrap();
    let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("slider chrome"),
        size: wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        tex.as_image_copy(), &vec![0u8; 256 * 256 * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256 * 4), rows_per_image: None }, tex.size(),
    );
    let chrome = Arc::new(SliderChrome::new());
    chrome.publish(&tex, 1);
    let mut harness = QuietWorker::start_with_first_present([256, 256], [256, 256], false, CanvasPlatform::test(), 0, Some(chrome.clone()), |_| {});
    while harness.presented_rx.try_recv().is_ok() {}

    let mut oil = layer_core::default_brush(layer_core::DefaultBrushPreset::HogFlat);
    oil.diameter = 120.0;
    oil.stabilization.strength = 0.0;
    let points: Vec<_> = (0..=12).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 40. + i as f32 * 14., y: 128. },
        pressure: 0.85, tilt: [0.; 2], twist: 0., elapsed_micros: i * 8_000,
    }).collect();
    let stroke = layer_core::Stroke::new(layer_core::StrokeId::transient(10), harness.target, layer_core::StrokeTool::Brush, oil.clone(), Arc::from(points)).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, harness.document.composition().color.space, &mut dabs);
    let shared: Arc<[Dab]> = Arc::from(dabs.as_slice());
    let style = layer_render::DabStyle::for_brush(&oil, layer_core::StrokeTool::Brush);
    let total = shared.len();
    assert!(total >= 6);
    let chunk_size = (total / 3).max(1);
    let mut chrome_rev = 2u64;
    let mut chrome_presents = 0usize;
    let mut start = 0usize;
    while start < total {
        let end = (start + chunk_size).min(total);
        let commit = end == total;
        harness.worker.set_live_edit_frame(Some(layer_render::LiveEditFrame {
            attempt: layer_core::StrokeId::transient(10),
            candidate: 1, scene: 0, ordinal: 0, carried_before: false,
            target: harness.target,
            mode: layer_render::LiveEditFrameMode::Preview,
            sub_range: None,
            tile_size: None,
            step_work: 0,
        }));
        harness.worker.set_shared_dabs(Some(Arc::clone(&shared)));
        let batch = DabBatch {
            preview_end: None,
            stroke_id: layer_core::StrokeId::transient(10),
            target: harness.target,
            kind: layer_render::DabBatchKind::Preview,
            stroke_start: start == 0,
            stroke_end: commit,
            held_preview: false,
            first_dab: start as u32,
            dab_count: (end - start) as u32,
            first_stroke_dab: start as u64,
            style: style.clone(),
            damage: layer_core::Rect::from_extent([256, 256]),
        };
        harness.worker.submit(FramePacket {
            time_seconds: 0.,
            view: harness.view,
            document_extent: harness.extent,
            scene: harness.document.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &shared,
            dab_batches: &[batch],
            restore_rasters: &[],
            stamp_publication: None,
            reset_layers: false,
            commit_rasters: commit,
            composite_all: false,
            blend_space: Default::default(),
        }).unwrap();
        for _ in 0..3 {
            chrome.publish(&tex, chrome_rev);
            chrome_rev += 1;
            if harness.presented_rx.recv_timeout(Duration::from_secs(3)).is_ok() {
                chrome_presents += 1;
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !harness.worker.can_submit() {
            assert!(std::time::Instant::now() < deadline);
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
        }
        start = end;
    }
    assert!(chrome_presents >= 6, "chrome presents must continue during split wet preview chunks: {chrome_presents}");
    harness.stop();
}

#[test]
fn live_edit_r3_escape_at_both_worker_barriers_blocks_publication() {
    struct GateChrome {
        frame: std::sync::Mutex<Option<ComposedFrame>>,
        present: std::sync::Mutex<Option<Arc<dyn PresentLayer>>>,
    }
    impl GateChrome {
        fn new() -> Self { Self { frame: std::sync::Mutex::new(None), present: std::sync::Mutex::new(None) } }
        fn clear(&self) { *self.frame.lock().unwrap() = None; }
        fn publish(&self, tex: &wgpu::Texture, revision: u64) {
            *self.frame.lock().unwrap() = Some(ComposedFrame {
                texture: tex.clone(),
                elevated: Vec::new(),
                geometry: 0,
                turned_at: 0,
                physical: [tex.width(), tex.height()],
                scale: 1.,
                corner_radius: 0.,
                revision,
                coverage: Vec::new(),
                glass_fallbacks: Vec::new(),
                chrome: Some(Arc::new(crate::composed::ComposedChromeState { blurs_artwork: false,
                    revision,
                    surround: [0., 0., 0., 1.],
                    backdrops: Vec::new(),
                    elevated_backdrops: Vec::new(),
                    style: Default::default(),
                    still: None,
                })),
                covers_canvas: false,
                hides_content: false,
                feedback: 0,
                lease: None,
            });
            if let Some(p) = self.present.lock().unwrap().clone() { p(); }
        }
    }
    impl ComposedLayer for GateChrome {
        fn composes(&self) -> bool { true }
        fn owns_chrome(&self) -> bool { true }
        fn latest(&self) -> Option<ComposedFrame> { self.frame.lock().unwrap().clone() }
        fn damage_since(&self, _: u64, _: &ComposedFrame) -> ComposedDamage { ComposedDamage::default() }
        fn present_with(&self, present: Arc<dyn PresentLayer>) { *self.present.lock().unwrap() = Some(present); }
        fn overlay(&self, _: &wgpu::Device, _: wgpu::TextureFormat, _: layer_render_wgpu::SdrSurfaceColor, _: u32) -> Box<dyn ComposedOverlay> {
            Box::new(UncoveredOverlay)
        }
        fn canvas_gpu_opened(&self, _: &wgpu::Adapter, _: &wgpu::Device, _: &wgpu::Queue) {}
        fn canvas_gpu_failed(&self, _: &str) {}
    }

    let document = layer_ui::new_drawing(128, 128, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let target = document.working.target.unwrap();
    let before_rev = document.target_raster(target).unwrap().clone();
    let color = document.composition().color;
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let chrome = Arc::new(GateChrome::new());
    let (mut owner, commands, _chrome_rx, _reply) = channels(color);
    let report = owner.report.clone();
    let wake = Arc::new(InvalidateOnWake(report.clone(), AtomicU64::new(0)));
    let host = WorkerHost {
        platform: CanvasPlatform::test(),
        parent: Box::new(parent),
        transition: None,
        chrome: Some(chrome.clone()),
        runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
    };
    let mut worker = pollster::block_on(Worker::new(
        host, wake.clone(), Arc::default(), Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() }, color, &localization,
    )).unwrap();
    let preparation = Arc::new(PreparationSignal::new(test_waker()));
    worker.bind_preparation(preparation);
    let tex = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("r3-gate-chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    worker.renderer.queue().write_texture(
        tex.as_image_copy(), &vec![0u8; 128 * 128 * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: None }, tex.size(),
    );
    let view = ViewState { width_px: 128, height_px: 128, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    worker.set_view(view, Geometry { epoch: 0, position: [0, 0], scale: OutputScale::new(1.), corner_radius: 0. }).unwrap();
    worker.chrome.first = FirstChrome::Visible;
    chrome.publish(&tex, 1);

    owner.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    let startup = layer_render_wgpu::StartupProgress::COMPLETE;
    let mut timing = crate::timing::Timing::new(worker.renderer.device(), Some(Arc::default()), CanvasPlatform::test());
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    brush.tip = layer_core::BrushTip::AnalyticEllipse;
    brush.grain = None;
    brush.diameter = 48.0;
    brush.color_rgba_linear = [0.0, 1.0, 0.0, 1.0];
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let green_dab = Dab {
        center: layer_core::Point { x: 64.0, y: 64.0 },
        radii: [24.0, 24.0],
        rotation: [1.0, 0.0],
        dilution: 0.0, motion: [0.0; 2],
        color_rgba_linear: [0.0, 1.0, 0.0, 1.0],
        flow: 1.0,
        hardness: 1.0,
        texture_sign: [1.0, 1.0],
        material: [0.0; 4],
        previous: [0.0; 4],
        contact: [1.0, 0.0, 0.0, 0.0],
        previous_contact: [0.0; 4],
        live: Default::default(),
    };

    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[], dab_batches: &[],
        restore_rasters: &[], stamp_publication: None, reset_layers: true,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut init_pending = VecDeque::from([queued_frame(&commands)]);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while admit_frame(None, &mut init_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap() == 0 {
        assert!(std::time::Instant::now() < deadline);
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    while !worker.presenter.pipelines_ready(&worker.renderer) || !worker.presenter.chrome_ready() {
        assert!(std::time::Instant::now() < deadline);
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    owner.in_flight.store(0, Ordering::Release);
    while presented_rx.try_recv().is_ok() {}
    let submissions_before_b1 = worker.renderer.metrics().submissions;

    let attempt_b1 = layer_core::StrokeId::transient(10);
    let startup_blocked = layer_render_wgpu::StartupProgress { canvas_ready: true, brush_ready: false, ..Default::default() };
    owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
        attempt: attempt_b1, candidate: 10, scene: 0, ordinal: 0, carried_before: false, target,
        mode: layer_render::LiveEditFrameMode::Preview, sub_range: None, tile_size: None, step_work: 4096,
    }));
    let batch_b1 = DabBatch {
        preview_end: None, stroke_id: attempt_b1, target, kind: layer_render::DabBatchKind::Preview,
        stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0, dab_count: 1, first_stroke_dab: 0,
        style: style.clone(), damage: layer_core::Rect::from_extent([128, 128]),
    };
    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[green_dab], dab_batches: &[batch_b1],
        restore_rasters: &[(target, before_rev.clone())], stamp_publication: None, reset_layers: false,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut b1_pending = VecDeque::from([queued_frame(&commands)]);
    assert_eq!(admit_frame(None, &mut b1_pending, |f| worker.draw_ready_frame(f, &startup_blocked, &report, &mut timing)).unwrap(), 0);
    assert_eq!(b1_pending.len(), 1);
    owner.cancel_active_stamp(target, attempt_b1);
    assert!(matches!(commands.try_recv(), Ok(Command::CancelActiveStamp(_, id)) if id == attempt_b1));
    worker.live_candidates.note_invalidated(attempt_b1.0);
    assert!(b1_pending[0].live_preview_attempt() == Some(attempt_b1));
    assert_eq!(admit_frame(None, &mut b1_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap(), 1);
    owner.in_flight.store(0, Ordering::Release);
    assert!(b1_pending.is_empty());
    assert_eq!(worker.renderer.metrics().submissions, submissions_before_b1, "Escape at Barrier 1 must drop pending preview without restoring before or submitting");
    assert!(presented_rx.try_recv().is_err(), "Escape at Barrier 1 must not present");
    assert!(report.take_live_edit_outcome().is_none());

    chrome.clear();
    let attempt_b2 = layer_core::StrokeId::transient(20);
    let mut b2_drawn = false;
    let mut last_outcome = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !b2_drawn && std::time::Instant::now() < deadline {
        owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
            attempt: attempt_b2, candidate: 20, scene: 0, ordinal: 0, carried_before: false, target,
            mode: layer_render::LiveEditFrameMode::Preview, sub_range: None, tile_size: None, step_work: 4096,
        }));
        let batch_b2 = DabBatch {
            preview_end: None, stroke_id: attempt_b2, target, kind: layer_render::DabBatchKind::Preview,
            stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0, dab_count: 1, first_stroke_dab: 0,
            style: style.clone(), damage: layer_core::Rect::from_extent([128, 128]),
        };
        owner.submit(FramePacket {
            time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
            inspect_mask: None, selection_overlays: None, dabs: &[green_dab], dab_batches: &[batch_b2],
            restore_rasters: &[], stamp_publication: None, reset_layers: false,
            commit_rasters: true, composite_all: true, blend_space: Default::default(),
        }).unwrap();
        let mut b2_pending = VecDeque::from([queued_frame(&commands)]);
        while !b2_pending.is_empty() && std::time::Instant::now() < deadline {
            worker.settle(true);
            if admit_frame(None, &mut b2_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap() == 1 {
                owner.in_flight.store(0, Ordering::Release);
                break;
            }
            worker.renderer.drive_shader_compilation();
            std::thread::sleep(Duration::from_millis(2));
        }
        last_outcome = report.take_live_edit_outcome();
        if last_outcome.is_some_and(|o| o.kind == layer_render::LiveEditOutcomeKind::Rendered && o.receipt.attempt == attempt_b2) {
            b2_drawn = true;
        } else {
            worker.settle(false);
            worker.renderer.drive_shader_compilation();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(b2_drawn, "attempt 20 must finish drawing before testing publication barrier: last_outcome={last_outcome:?}");
    assert_eq!(worker.rendered_live_preview, Some(attempt_b2));
    assert!(presented_rx.try_recv().is_err());

    owner.cancel_active_stamp(target, attempt_b2);
    assert!(matches!(commands.try_recv(), Ok(Command::CancelActiveStamp(_, id)) if id == attempt_b2));
    chrome.publish(&tex, 2);
    worker.pending_present = true;
    worker.publish_chrome(0).unwrap();
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_err(), "Escape at Barrier 2 must block publication even with pending chrome present");
    assert!(!report.push_live_edit_outcomes(&mut worker.live_candidates, [layer_render::LiveEditOutcome { receipt: layer_render::LiveEditReceipt { attempt: attempt_b2, candidate: 20, ..Default::default() }, kind: layer_render::LiveEditOutcomeKind::Rendered }], true));
    assert_eq!(worker.live_candidates.nonempty.presented, 0);
    assert_eq!(worker.live_candidates.on_present(true), (None, None));

    let attempt_restore = layer_core::StrokeId::transient(21);
    owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
        attempt: attempt_restore, candidate: 0, scene: 0, ordinal: 0, carried_before: false, target,
        mode: layer_render::LiveEditFrameMode::Restore, sub_range: None, tile_size: None, step_work: 0,
    }));
    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[], dab_batches: &[],
        restore_rasters: &[(target, before_rev.clone())], stamp_publication: None, reset_layers: false,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut restore_pending = VecDeque::from([queued_frame(&commands)]);
    assert_eq!(admit_frame(None, &mut restore_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap(), 1);
    owner.in_flight.store(0, Ordering::Release);
    assert!(presented_rx.try_recv().is_ok(), "Restore after Escape must present cleanly");
    assert_eq!(worker.rendered_live_preview, None);

    let attempt_discarded = layer_core::StrokeId::transient(25);
    owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
        attempt: attempt_discarded, candidate: 25, scene: 0, ordinal: 0, carried_before: false, target,
        mode: layer_render::LiveEditFrameMode::Preview, sub_range: None, tile_size: None, step_work: 4096,
    }));
    let batch_discarded = DabBatch {
        preview_end: None, stroke_id: attempt_discarded, target, kind: layer_render::DabBatchKind::Preview,
        stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0, dab_count: 1, first_stroke_dab: 0,
        style: style.clone(), damage: layer_core::Rect::from_extent([128, 128]),
    };
    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[green_dab], dab_batches: &[batch_discarded],
        restore_rasters: &[], stamp_publication: None, reset_layers: false,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    wake.1.store(attempt_discarded.0, Ordering::Release);
    let mut discarded_pending = VecDeque::from([queued_frame(&commands)]);
    assert_eq!(admit_frame(None, &mut discarded_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap(), 1);
    owner.in_flight.store(0, Ordering::Release);
    assert_eq!(wake.1.load(Ordering::Acquire), 0, "Escape must land between submit and the publication check");
    assert_eq!(worker.rendered_live_preview, Some(attempt_discarded), "a discarded submit still owns the composite");
    let _ = report.take_live_edit_outcome();
    chrome.publish(&tex, 3);
    worker.pending_present = true;
    worker.publish_chrome(0).unwrap();
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_err(), "a chrome present must not publish a discarded submit");
    let attempt_restore = layer_core::StrokeId::transient(26);
    owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
        attempt: attempt_restore, candidate: 0, scene: 0, ordinal: 0, carried_before: false, target,
        mode: layer_render::LiveEditFrameMode::Restore, sub_range: None, tile_size: None, step_work: 0,
    }));
    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[], dab_batches: &[],
        restore_rasters: &[(target, before_rev.clone())], stamp_publication: None, reset_layers: false,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut restore_pending = VecDeque::from([queued_frame(&commands)]);
    assert_eq!(admit_frame(None, &mut restore_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap(), 1);
    owner.in_flight.store(0, Ordering::Release);
    assert!(presented_rx.try_recv().is_ok());

    let attempt_valid = layer_core::StrokeId::transient(30);
    owner.set_live_edit_frame(Some(layer_render::LiveEditFrame {
        attempt: attempt_valid, candidate: 30, scene: 0, ordinal: 0, carried_before: false, target,
        mode: layer_render::LiveEditFrameMode::Preview, sub_range: None, tile_size: None, step_work: 4096,
    }));
    let batch_valid = DabBatch {
        preview_end: None, stroke_id: attempt_valid, target, kind: layer_render::DabBatchKind::Preview,
        stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0, dab_count: 1, first_stroke_dab: 0,
        style, damage: layer_core::Rect::from_extent([128, 128]),
    };
    owner.submit(FramePacket {
        time_seconds: 0.0, view, document_extent: [128, 128], scene: document.scene(),
        inspect_mask: None, selection_overlays: None, dabs: &[green_dab], dab_batches: &[batch_valid],
        restore_rasters: &[], stamp_publication: None, reset_layers: false,
        commit_rasters: true, composite_all: true, blend_space: Default::default(),
    }).unwrap();
    let mut valid_pending = VecDeque::from([queued_frame(&commands)]);
    assert_eq!(admit_frame(None, &mut valid_pending, |f| worker.draw_ready_frame(f, &startup, &report, &mut timing)).unwrap(), 1);
    assert!(presented_rx.try_recv().is_ok(), "valid uncancelled live preview must finish and present");
    assert_eq!(worker.live_candidates.nonempty.presented, 1);
    assert!(report.take_live_edit_outcome().is_some_and(|o| o.kind == layer_render::LiveEditOutcomeKind::Rendered
        && (o.receipt.attempt, o.receipt.candidate) == (attempt_valid, 30)));
}

#[test]
fn cold_gallery_frame_with_elevated_masks_waits_for_blur_pipelines_before_presenting() {
    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let chrome = Arc::new(PublishedLayer::default());
    chrome.idle.store(true, Ordering::Release);
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let (owner, _commands, _chrome_rx, _reply) = channels(color);
    let report = owner.report.clone();
    let host = WorkerHost {
        platform: CanvasPlatform::test(),
        parent: Box::new(parent),
        transition: None,
        chrome: Some(chrome.clone()),
        runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
    };
    let mut worker = pollster::block_on(Worker::new(
        host, Arc::new(NoopWake), Arc::default(), Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() }, color, &localization,
    )).unwrap();
    let tex = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("cold-gallery-chrome"),
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT, usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    let elevated = layer_render_wgpu::BackdropRegion {
        bounds: [16.0, 16.0, 64.0, 64.0],
        radii: [8.0; 4],
        shape: [1.0, 0.0, 0.0, 0.0],
        contrast: [0.0; 4],
        contrast_options: [0.0; 4],
        probe: [16.0, 16.0, 64.0, 64.0],
        clip_rect: [-1.0; 4],
        clip_radii: [0.0; 4],
        clip_shape: [0; 4],
        mesh_id: 0,
    };
    *chrome.chrome.lock().unwrap() = Some(Arc::new(crate::composed::ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.1, 0.1, 0.1, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: vec![vec![elevated]],
    }));
    let paused = worker.renderer.hold_compiles();
    worker.presenter = layer_render_wgpu::ViewportPresenter::for_surface_cold(
        &worker.renderer,
        worker.config.format,
        worker.view_color.surface(),
    ).unwrap();
    worker.presenter.prepare_chrome(&worker.renderer);
    chrome.publish(&tex, 0);
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, 0, "cold first gallery frame must wait for blur and quarter pipelines before advancing shown_chrome");
    assert!(presented_rx.try_recv().is_err(), "cold first gallery frame must not acquire or present before blur pipelines are ready");
    drop(paused);

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !worker.presenter.elevated_glass_ready(&worker.renderer) {
        assert!(std::time::Instant::now() < deadline, "blur and quarter pipelines did not compile in time");
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, 1, "gallery frame advances shown_chrome once blur pipelines are ready");
    assert!(presented_rx.try_recv().is_ok(), "gallery frame presents once blur pipelines are ready");
}

#[test]
fn startup_progress_updates_send_no_brush_catalogue_and_publish_deltas_on_change() {
    let mut s = BrowserScene::new();
    s.serial(true);
    let mut w = s.spawn(None, None);
    w.drive_until("init", |worker| worker.ready().unwrap());

    let mut pixels = vec![0u8; 16 * 16];
    for y in 4..12 {
        for x in 4..12 {
            pixels[y * 16 + x] = 255;
        }
    }
    let tip_a = AssetId::from("tip://000000000000000000000000000000aa");
    w.worker.prepare_asset(&tip_a, HostImage {
        width: 16,
        height: 16,
        stride: 16,
        format: layer_render::PixelFormat::R8Unorm,
        bytes: &pixels,
    }).unwrap();
    let mut saw_tip_delta = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !saw_tip_delta {
        assert!(std::time::Instant::now() < deadline, "custom tip delta timed out");
        let _ = w.body.render();
        while let Ok(reply) = w.worker.replies.try_recv() {
            if let Reply::BrushSources(deltas) = reply {
                for delta in deltas {
                    match delta {
                        BrushSourceDelta::Upsert(id, source) => {
                            if id == tip_a {
                                saw_tip_delta = true;
                            }
                            w.worker.brush_sources.insert(id, source);
                        }
                        BrushSourceDelta::Remove(id) => {
                            w.worker.brush_sources.remove(&id);
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let outline_a = Arc::clone(&w.worker.brush_sources[&tip_a].outline);
    assert!(!outline_a.is_empty());

    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    w.worker.prepare_startup(s.document.clone(), brush, false).unwrap();
    w.worker.finish_startup_catalog().unwrap();
    let mut startup_replies = 0usize;
    let mut reemitted_tip_a = 0usize;
    let mut brush_ready = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !brush_ready {
        assert!(std::time::Instant::now() < deadline, "startup timed out");
        let _ = w.body.render();
        while let Ok(reply) = w.worker.replies.try_recv() {
            match reply {
                Reply::Startup(generation, progress) if generation == w.worker.startup_generation => {
                    startup_replies += 1;
                    w.worker.startup = progress;
                    brush_ready = progress.brush_ready;
                }
                Reply::BrushSources(deltas) => {
                    for delta in deltas {
                        match delta {
                            BrushSourceDelta::Upsert(id, source) => {
                                if id == tip_a {
                                    reemitted_tip_a += 1;
                                }
                                w.worker.brush_sources.insert(id, source);
                            }
                            BrushSourceDelta::Remove(id) => {
                                w.worker.brush_sources.remove(&id);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(startup_replies > 0);
    assert_eq!(reemitted_tip_a, 0);
    assert!(Arc::ptr_eq(&w.worker.brush_sources[&tip_a].outline, &outline_a));
    w.stop();
}

#[test]
fn selecting_a_resident_custom_tip_shares_pixels_without_owner_copy_or_outline_trace() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        128,
        128,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let (worker, commands, _chrome, _reply) = channels(document.composition().color);
    let mut session = layer_ui::UiSession::new(worker, document, [256, 256], layer_ui::Platform::Gtk).unwrap();

    let mut raw = vec![0u8; 16 * 16];
    for y in 4..12 {
        for x in 4..12 {
            raw[y * 16 + x] = 255;
        }
    }
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &raw);
    let pixels: Arc<[u8]> = Arc::from(raw);
    let asset_name = layer_core::tip_masks::tip_asset_id(&tip_id);
    let asset = AssetId::from(asset_name.as_str());

    let paintbrush = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let pencil = layer_core::DefaultBrushPreset::Pencil as u32;
    session.dispatch(layer_ui::UiAction::SelectBrush { id: paintbrush }).unwrap();
    session.dispatch(layer_ui::UiAction::BrushSettings {
        action: layer_ui::BrushSettingsAction::SelectTipImage {
            target: layer_ui::TipTarget::Primary,
            asset: asset_name,
        },
    }).unwrap();
    session.dispatch(layer_ui::UiAction::SelectBrush { id: pencil }).unwrap();
    session.apply_parked_paper_sync(layer_ui::paper_library::PaperSync::TipLoaded {
        id: tip_id,
        kind: layer_core::tip_masks::PictureKind::Gray,
        width: 16,
        height: 16,
        pixels: Arc::clone(&pixels),
    });
    for _ in commands.try_iter() {}

    session.dispatch(layer_ui::UiAction::SelectBrush { id: paintbrush }).unwrap();

    let sent = commands.try_iter().find_map(|command| match command {
        Command::Asset(id, source) if id == asset => Some(source),
        _ => None,
    });
    let sent = sent.expect("selecting a brush with a resident custom tip must queue Command::Asset");
    assert!(
        Arc::ptr_eq(&sent.bytes, &pixels),
        "owner must pass the resident Arc<[u8]> without copying tip pixels"
    );
    assert!(
        session.renderer_mut().tip_outline(&asset).is_none(),
        "owner must not trace the tip outline on brush selection"
    );
}

#[test]
fn worker_traces_project_asset_outline_once_and_preserves_pixel_arc() {
    let mut s = BrowserScene::new();
    s.serial(true);
    let mut w = s.spawn(None, None);
    w.drive_until("init", |worker| worker.ready().unwrap());

    let mut raw = vec![0u8; 16 * 16];
    for y in 4..12 {
        for x in 4..12 {
            raw[y * 16 + x] = 255;
        }
    }
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &raw);
    let pixels: Arc<[u8]> = Arc::from(raw);
    let asset = AssetId::from(layer_core::tip_masks::tip_asset_id(&tip_id).as_str());
    let source = layer_core::ProjectAsset::from_packed(
        [16, 16],
        layer_render::PixelFormat::R8Unorm,
        Arc::clone(&pixels),
    ).unwrap();

    w.worker.prepare_project_asset(&asset, source).unwrap();
    assert!(w.worker.tip_outline(&asset).is_none());

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while w.worker.tip_outline(&asset).is_none() {
        assert!(std::time::Instant::now() < deadline, "worker tip outline timed out");
        let _ = w.body.render();
        while let Ok(reply) = w.worker.replies.try_recv() {
            if let Reply::BrushSources(deltas) = reply {
                for delta in deltas {
                    match delta {
                        BrushSourceDelta::Upsert(id, source) => {
                            w.worker.brush_sources.insert(id, source);
                        }
                        BrushSourceDelta::Remove(id) => {
                            w.worker.brush_sources.remove(&id);
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(!w.worker.tip_outline(&asset).unwrap().is_empty());
    assert_eq!(w.worker.tip_bounds(&asset), Some(layer_render::TipBounds { extent: [16; 2], min: [4; 2], max: [12; 2] }));
    assert!(Arc::ptr_eq(&w.worker.brush_sources[&asset].image.bytes, &pixels));
    w.stop();
}

#[test]
fn tab_switch_ui_only_frames_blur_held_canvas_wait_for_cold_pipelines_and_preserve_incompatible_surface() {
    use crate::composed::ComposedChromeState;
    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [128u32, 128];
    let panel = layer_render_wgpu::BackdropRegion::rounded(
        [0., 0., 128., 128.],
        [8.; 4],
        layer_render_wgpu::BackdropRegion::SQUIRCLE,
    )
    .with_contrast([0.985383, -0.32, 0.32, 0.0], [0.6, 1., 0., 0.]);
    let gray_fallback = (panel, [0.2627, 0.2627, 0.2627, 1.0]);

    let make_doc = |rgb: [u8; 4]| {
        let mut doc = layer_core::Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let SourceTarget::Paint(paint) = doc.scene().source_target(doc.scene().order()[0]).unwrap() else {
            unreachable!()
        };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, move |_, _| rgb).into(),
        ));
        doc
    };

    let make_chrome_tex = |device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2]| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tab-switch-chrome"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COMPOSED_FORMAT,
            usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            tex.as_image_copy(),
            &vec![0u8; (size[0] * size[1] * 4) as usize],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None },
            tex.size(),
        );
        tex
    };

    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let tex_full = make_chrome_tex(gpu.factory.device(), gpu.factory.queue(), extent);
    let tex_small = make_chrome_tex(gpu.factory.device(), gpu.factory.queue(), [96, 64]);

    let chrome = Arc::new(PublishedLayer::default());
    *chrome.fallbacks.lock().unwrap() = vec![gray_fallback];
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: vec![panel],
        elevated_backdrops: Vec::new(),
    }));
    chrome.publish(&tex_full, 0);

    let mut outgoing = QuietWorker::start_with_first_present(
        extent,
        extent,
        false,
        CanvasPlatform::test(),
        0,
        Some(chrome.clone()),
        |_| {},
    );
    let switch_extent = outgoing.worker.switch_extent().expect("outgoing switch extent");
    assert_eq!(switch_extent, extent);
    let transition = CanvasTransition::with_intent(switch_extent, CanvasSwitchIntent::TabSwitch);
    let retire = outgoing.worker.stop_for_switch(transition.clone());
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !transition.state.lock().unwrap().ready {
        assert!(std::time::Instant::now() < deadline, "outgoing park did not complete");
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(retire);
    while outgoing.presented_rx.try_recv().is_ok() {}
    let presented_rx = &outgoing.presented_rx;
    let texels = outgoing.texels.clone();
    *texels.lock().unwrap() = Some(Vec::new());

    let (unused_tx, _unused_rx) = mpsc::channel();
    let parent = QuietParent(unused_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let (owner, _commands, _chrome_rx, _reply) = channels(color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: Some(transition),
            chrome: Some(chrome.clone()),
            runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();

    let held_copy = worker.presenter.capture_held(worker.renderer.device(), worker.renderer.queue());
    assert!(held_copy.is_some(), "pre-show capture_held must carry held_A before B presents");
    worker.presenter.adopt_held(held_copy);

    let paused = worker.renderer.hold_compiles();
    worker.presenter = layer_render_wgpu::ViewportPresenter::for_surface_cold(
        &worker.renderer,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    let red_doc = make_doc([220, 36, 36, 255]);
    let mut seed_r = *gpu.factory.rasterizer(color).unwrap();
    let seed_view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let seed_packet = FramePacket {
        time_seconds: 0.,
        view: seed_view,
        document_extent: extent,
        scene: red_doc.scene(),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        restore_rasters: &[],
        stamp_publication: None,
        reset_layers: true,
        commit_rasters: true,
        composite_all: true,
        blend_space: Default::default(),
    };
    while !seed_r.showing_drawing() {
        if seed_r.can_submit() {
            let _ = seed_r.submit_when_ready(seed_packet, None);
        }
        seed_r.wait_idle().unwrap();
    }
    let mut seed_presenter = layer_render_wgpu::ViewportPresenter::for_surface(
        &seed_r,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    pollster::block_on(seed_presenter.prepare(&seed_r)).unwrap();
    let seed_tex = seed_r.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("seed-held"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: worker.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    seed_presenter
        .present(&seed_r, &seed_tex.create_view(&Default::default()), seed_view, [0.025, 0.025, 0.025, 1.0])
        .unwrap();
    let held_red = seed_presenter.capture_held(seed_r.device(), seed_r.queue()).unwrap();
    worker.presenter.adopt_held(Some(held_red.clone()));
    assert!(
        worker.presenter.has_compatible_held(&worker.renderer, extent, 0, 0),
        "held red canvas must be compatible with worker device and extent"
    );

    chrome.publish(&tex_full, 0);
    let cold_frame = chrome.latest().unwrap();
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &cold_frame, Some(DrawableTarget::default())),
        ComposedRoute::Ui { draw_held_base: true },
        "compatible held canvas must select Ui(true)"
    );
    assert_eq!(
        worker.prepare_composed_route(chrome.as_ref(), &cold_frame, Some(DrawableTarget::default())),
        ComposedRoute::Hold,
        "cold pipelines must turn Ui(true) into Hold"
    );
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(
        presented_rx.try_recv().is_err(),
        "cold transition/backdrop pipelines must wait without acquiring black or flat fallback"
    );
    drop(paused);

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !worker.presenter.ui_pipelines_ready(&worker.renderer, false, true, false, true, true) {
        assert!(std::time::Instant::now() < deadline, "held UI pipelines did not compile");
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "held UI-only frame must present once pipelines are ready");
    let [_, ui_px] = texels.lock().unwrap().as_ref().unwrap().last().copied().expect("held UI sample");
    assert!(
        ui_px[0] > ui_px[2].saturating_add(30),
        "UI-only tab-switch frame must blur red held canvas instead of drawing flat gray fallback: {ui_px:?}"
    );

    chrome.publish_extent(&tex_small, 1, [96, 64], 1.0);
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &chrome.latest().unwrap(), Some(DrawableTarget::default())),
        ComposedRoute::Hold,
        "incompatible held extent on switch must select Hold"
    );
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(
        presented_rx.try_recv().is_err(),
        "incompatible held extent on switch must preserve previous surface instead of acquiring blank UI frame"
    );

    let elevated = layer_render_wgpu::BackdropRegion::rounded(
        [16., 16., 64., 64.],
        [8.; 4],
        layer_render_wgpu::BackdropRegion::SQUIRCLE,
    );
    let paused2 = worker.renderer.hold_compiles();
    worker.presenter = layer_render_wgpu::ViewportPresenter::for_surface_cold(
        &worker.renderer,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    worker.presenter.adopt_held(Some(held_red));
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 2,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: vec![panel],
        elevated_backdrops: vec![vec![elevated]],
    }));
    chrome.publish(&tex_full, 0);
    let elevated_frame = chrome.latest().unwrap();
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &elevated_frame, Some(DrawableTarget::default())),
        ComposedRoute::Ui { draw_held_base: true },
        "elevated layer with held canvas selects Ui(true)"
    );
    assert_eq!(
        worker.prepare_composed_route(chrome.as_ref(), &elevated_frame, Some(DrawableTarget::default())),
        ComposedRoute::Hold,
        "uncompiled elevated layer must turn Ui(true) into Hold"
    );
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(
        presented_rx.try_recv().is_err(),
        "incoming chrome with uncompiled elevated layer must wait before acquire"
    );
    drop(paused2);
}

#[test]
fn switch_handoff_gates_partial_cold_coverage_delays_initial_completion_carries_pre_show_a_to_c_and_cancels_on_unchanged_revision_gallery() {
    use crate::composed::ComposedChromeState;
    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [128u32, 128];

    let mut doc_a = layer_core::Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let SourceTarget::Paint(paint_a) = doc_a.scene().source_target(doc_a.scene().order()[0]).unwrap() else {
        unreachable!()
    };
    doc_a.artwork.paint.get_mut(paint_a).unwrap().base = Some(layer_core::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |_, _| [220, 36, 36, 255]).into(),
    ));

    let mut doc_b = layer_core::Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let SourceTarget::Paint(paint_b) = doc_b.scene().source_target(doc_b.scene().order()[0]).unwrap() else {
        unreachable!()
    };
    doc_b.artwork.paint.get_mut(paint_b).unwrap().base = Some(layer_core::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |_, _| [36, 200, 60, 255]).into(),
    ));

    let mut s = BrowserScene::new();
    s.document = doc_a;
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("handoff-chrome"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        tex.as_image_copy(),
        &vec![0u8; (extent[0] * extent[1] * 4) as usize],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: None },
        tex.size(),
    );

    let chrome = Arc::new(PublishedLayer::default());
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
    }));
    chrome.publish(&tex, 0);

    s.serial(true);
    let mut w_a = s.spawn(None, Some(chrome.clone()));
    s.prepare_doc(&mut w_a, true);
    s.settle(&mut w_a);
    assert_eq!(w_a.worker.switch_extent(), Some(extent));

    let t_ab = CanvasTransition::with_intent(w_a.worker.switch_extent().unwrap(), CanvasSwitchIntent::TabSwitch);
    let _ = s.park_for_switch(&mut w_a, t_ab.clone());
    let mut w_b = s.spawn(Some(t_ab), Some(chrome.clone()));
    w_b.drive_until("b_init", |worker| worker.ready().unwrap());
    assert_eq!(w_b.worker.switch_extent(), Some(extent));
    s.serial(true);
    chrome.publish(&tex, 0);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_b.body.render() == ctk_loop::RUN_AGAIN {}
    let b_ui = s.texels.lock().unwrap().take().unwrap();
    assert!(!b_ui.is_empty() && b_ui.last().unwrap()[1][0] > 180 && b_ui.last().unwrap()[1][1] < 80,
        "B pre-show UI frame must draw held red A: {b_ui:?}");

    let t_bc = CanvasTransition::with_intent(w_b.worker.switch_extent().unwrap(), CanvasSwitchIntent::TabSwitch);
    let _retire_b = w_b.worker.stop_for_switch(t_bc.clone());
    while w_b.body.handle() != Handled::Stop { let _ = w_b.body.render(); }
    let mut w_c = s.spawn(Some(t_bc), Some(chrome.clone()));
    w_c.drive_until("c_init", |worker| worker.ready().unwrap());
    s.serial(true);
    chrome.publish(&tex, 0);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_c.body.render() == ctk_loop::RUN_AGAIN {}
    let c_ui = s.texels.lock().unwrap().take().unwrap();
    assert!(!c_ui.is_empty() && c_ui.last().unwrap()[1][0] > 180 && c_ui.last().unwrap()[1][1] < 80,
        "A->B->C before B draws must carry red A into C: {c_ui:?}");

    let t_cd = CanvasTransition::with_intent(w_c.worker.switch_extent().unwrap(), CanvasSwitchIntent::SurfaceOnly);
    let _retire_c = w_c.worker.stop_for_switch(t_cd.clone());
    while w_c.body.handle() != Handled::Stop { let _ = w_c.body.render(); }
    let mut w_d = s.spawn(Some(t_cd), Some(chrome.clone()));
    w_d.drive_until("d_init", |worker| worker.ready().unwrap());
    s.serial(true);
    chrome.publish(&tex, 0);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_d.body.render() == ctk_loop::RUN_AGAIN {}
    let d_transparent = s.texels.lock().unwrap().take().unwrap();
    assert!(
        d_transparent.is_empty(),
        "SurfaceOnly replacement must hold the inherited surface instead of clearing black under stale transparent paint chrome: {d_transparent:?}"
    );

    chrome.hidden.store(true, Ordering::Release);
    s.serial(true);
    chrome.publish(&tex, 0);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_d.body.render() == ctk_loop::RUN_AGAIN {}
    let d_hidden_stale = s.texels.lock().unwrap().take().unwrap();
    assert!(
        d_hidden_stale.is_empty(),
        "DiscardBlankTab entering Gallery must keep holding the inherited surface while stale transparent paint chrome is still latest: {d_hidden_stale:?}"
    );

    s.serial(true);
    chrome.publish_flags(&tex, 0, extent, 1.0, false, true);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_d.body.render() == ctk_loop::RUN_AGAIN {}
    let d_flight = s.texels.lock().unwrap().take().unwrap();
    assert!(
        !d_flight.is_empty() && d_flight.last().unwrap()[1][0] < 30,
        "self-contained Gallery flight (hides_content) must present without held red A: {d_flight:?}"
    );
    chrome.hidden.store(false, Ordering::Release);

    let t_de = CanvasTransition::with_intent(w_d.worker.switch_extent().unwrap(), CanvasSwitchIntent::SurfaceOnly);
    let _retire_d = w_d.worker.stop_for_switch(t_de.clone());
    while w_d.body.handle() != Handled::Stop { let _ = w_d.body.render(); }
    let mut w_e = s.spawn(Some(t_de), Some(chrome.clone()));
    w_e.drive_until("e_init", |worker| worker.ready().unwrap());
    s.serial(true);
    chrome.publish(&tex, 0);
    *s.texels.lock().unwrap() = Some(Vec::new());
    while w_e.body.render() == ctk_loop::RUN_AGAIN {}
    let e_stale = s.texels.lock().unwrap().take().unwrap();
    assert!(
        e_stale.is_empty(),
        "SurfaceOnly with transparent paint chrome must not clear black before incoming canvas is ready: {e_stale:?}"
    );
    s.serial(true);
    s.prepare_doc(&mut w_e, true);
    s.settle(&mut w_e);
    w_e.stop();

    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let (owner, _commands, _chrome_rx, _reply) = channels(color);
    let report = owner.report.clone();
    let chrome_partial = Arc::new(PublishedLayer::default());
    *chrome_partial.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
    }));
    chrome_partial.publish(&tex, 0);
    let partial_transition = CanvasTransition::with_intent(extent, CanvasSwitchIntent::TabSwitch);
    let dummy_parent = QuietParent(mpsc::channel().0, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let dummy_surface = dummy_parent.create_surface(Arc::default()).unwrap();
    TransitionReply(partial_transition.clone(), None).finish(Some(NativeTransition {
        surface: WorkerSurface::Offscreen { format: COMPOSED_FORMAT, texture: None },
        instance: CanvasPlatform::test().create_instance(),
        child: dummy_surface,
        held: None,
        intent: CanvasSwitchIntent::TabSwitch,
        parents: Vec::new(),
        presented_serial: None,
    }));
    let mut partial_worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: Some(partial_transition),
            chrome: Some(chrome_partial.clone()),
            runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !partial_worker.presenter.prepare_chrome(&partial_worker.renderer) {
        assert!(std::time::Instant::now() < deadline);
        partial_worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    partial_worker.last_view = Some(view);
    partial_worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let backdrop_scope = layer_core::SceneScope::Members(doc_b.scene().constant_backdrop().into());
    let backdrop_packet = FramePacket {
        time_seconds: 0.,
        view,
        document_extent: extent,
        scene: doc_b.scene().with_scope(&backdrop_scope),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        restore_rasters: &[],
        stamp_publication: None,
        reset_layers: true,
        commit_rasters: true,
        composite_all: true,
        blend_space: Default::default(),
    };
    while !partial_worker.renderer.has_presentable_frame() {
        assert!(std::time::Instant::now() < deadline);
        if partial_worker.renderer.can_submit() {
            let _ = partial_worker.renderer.submit_when_ready(backdrop_packet, None);
        }
        partial_worker.renderer.wait_idle().unwrap();
    }
    assert!(partial_worker.renderer.has_presentable_frame() && !partial_worker.renderer.showing_drawing());
    partial_worker.pending_present = true;
    partial_worker.prepare_initial_chrome();
    assert!(
        partial_worker.initial_completion.is_none(),
        "switch handoff must delay initial_completion while B has only partial cold coverage"
    );
    partial_worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(
        presented_rx.try_recv().is_err(),
        "switch handoff with no compatible hold must not present surround-only before showing_drawing"
    );

    let full_packet = FramePacket { scene: doc_b.scene(), reset_layers: false, ..backdrop_packet };
    while !partial_worker.renderer.showing_drawing() {
        assert!(std::time::Instant::now() < deadline);
        if partial_worker.renderer.can_submit() {
            let _ = partial_worker.renderer.submit_when_ready(full_packet, None);
        }
        partial_worker.renderer.wait_idle().unwrap();
    }
    partial_worker.prepare_initial_chrome();
    assert!(partial_worker.initial_completion.is_some(), "initial_completion arms once B reaches showing_drawing");

    let mut cancel_worker = partial_worker;
    cancel_worker.awaiting_switch_handoff = true;
    cancel_worker.shown_chrome = chrome_partial.latest().unwrap().revision;
    chrome_partial.idle.store(true, Ordering::Release);
    cancel_worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(
        !cancel_worker.awaiting_switch_handoff,
        "canvas_idle must cancel switch handoff even when chrome revision is unchanged"
    );
}

#[test]
fn preview_then_transparent_revision_holds_until_live_across_glass_and_opaque() {
    let doc = solid_paint_doc(ArtworkGlassWorker::EXTENT, [20, 210, 40, 255]);
    let view = ViewState { width_px: ArtworkGlassWorker::EXTENT[0], height_px: ArtworkGlassWorker::EXTENT[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let scope = layer_core::SceneScope::Members(doc.scene().constant_backdrop().into());
    let backdrop = FramePacket { scene: doc.scene().with_scope(&scope), ..solid_packet(&doc, view, ArtworkGlassWorker::EXTENT) };
    let full = FramePacket { reset_layers: false, ..solid_packet(&doc, view, ArtworkGlassWorker::EXTENT) };
    for opaque in [false, true] {
        let mut g = Box::new(ArtworkGlassWorker::new());
        g.prepare_live();
        g.publish_mode(1, opaque, true);
        g.compile_until(|w| w.presenter.ui_pipelines_ready(&w.renderer, !opaque, !opaque, false, false, false));
        g.next_serial();
        assert_eq!(g.flush().0, 1, "opaque={opaque}: self-contained preview must commit");

        g.worker.last_view = Some(view);
        g.submit_until(backdrop, |r| r.has_presentable_frame());
        assert!(g.worker.renderer.has_presentable_frame() && !g.worker.renderer.showing_drawing());
        g.publish_mode(2, opaque, false);
        g.worker.pending_present = true;
        g.next_serial();
        assert!(!g.worker.present_blocked_for_compile(), "opaque={opaque}: transparent revision without showing drawing must not reserve Web frame");
        assert_eq!(g.flush(), (0, 1, None), "opaque={opaque}: transparent revision after preview must hold without ack");

        g.submit_until(full, |r| r.showing_drawing());
        g.worker.pending_present = true;
        g.next_serial();
        let (presents, commits, px) = g.flush();
        assert_eq!((presents, commits), (1, 2), "opaque={opaque}: live drawing commits once covering");
        assert!(px.is_some_and(|p| p[1] > 150 && p[0] < 80), "opaque={opaque}: live pixels must be green, got {px:?}");
    }
}

#[test]
fn blocked_transparent_revision_commits_once_on_idle() {
    let doc = solid_paint_doc(ArtworkGlassWorker::EXTENT, [20, 210, 40, 255]);
    let view = ViewState { width_px: ArtworkGlassWorker::EXTENT[0], height_px: ArtworkGlassWorker::EXTENT[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let scope = layer_core::SceneScope::Members(doc.scene().constant_backdrop().into());
    let mut g = Box::new(ArtworkGlassWorker::new());
    g.prepare_live();
    g.publish_mode(1, true, true);
    g.next_serial();
    assert_eq!(g.flush().0, 1);

    g.worker.last_view = Some(view);
    g.submit_until(FramePacket { scene: doc.scene().with_scope(&scope), ..solid_packet(&doc, view, ArtworkGlassWorker::EXTENT) }, |r| r.has_presentable_frame());
    g.publish_mode(2, true, false);
    g.worker.pending_present = true;
    g.next_serial();
    assert!(!g.worker.present_blocked_for_compile());
    assert_eq!(g.flush(), (0, 1, None));

    g.chrome.idle.store(true, Ordering::Release);
    g.next_serial();
    assert_eq!(g.flush().0, 1, "going idle must commit the previously blocked transparent revision once");
    assert_eq!(g.chrome.committed.lock().unwrap().len(), 2);
    assert!(!g.worker.chrome_unshown());
}

#[test]
fn post_takeover_uncovered_pan_zoom_and_stroke_present_while_second_document_waits() {
    let big = [4096u32, 4096];
    let make_big = |rgba| {
        let mut d = layer_core::Document::new(layer_core::PortableId::random(), big[0], big[1], layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
        let SourceTarget::Paint(p) = d.scene().source_target(d.scene().order()[0]).unwrap() else { unreachable!() };
        d.artwork.paint.get_mut(p).unwrap().base = Some(layer_core::PaintBase::new(layer_core::color::source::rgba8_source([64, 64], move |_, _| rgba).into()));
        d
    };
    let (doc1, doc2) = (make_big([20, 210, 40, 255]), make_big([210, 40, 20, 255]));
    let gpen = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    let mut g = Box::new(ArtworkGlassWorker::new());
    g.prepare_live();
    g.worker.renderer.prepare_startup(&doc1, &gpen, false).unwrap();
    g.compile_until(|w| w.renderer.poll_startup().unwrap().brush_ready);

    let view_at = |m| ViewState { width_px: ArtworkGlassWorker::EXTENT[0], height_px: ArtworkGlassWorker::EXTENT[1], document_to_surface: m };
    let (corner, pan, zoom, stroke_v, partial2) = (
        view_at([1., 0., 0., 1., 0., 0.]), view_at([1., 0., 0., 1., -3800., -3800.]),
        view_at([2., 0., 0., 2., -4000., -4000.]), view_at([1., 0., 0., 1., -2048., -2048.]), view_at([1., 0., 0., 1., -3200., -3200.]),
    );
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    g.submit_until(solid_packet(&doc1, corner, big), |r| r.live_view_ready(corner, false));
    assert!(!g.worker.renderer.live_view_ready(pan, false), "uncovered holes without a floor must not report live_view_ready");
    g.worker.set_view(pan, geom).unwrap();
    g.publish_mode(1, true, false);
    g.next_serial();
    assert!(!g.worker.present_blocked_for_compile(), "uncovered holes must reserve no Web frame");
    assert_eq!(g.flush(), (0, 0, None), "pre-takeover uncovered holes must hold transparent revision");

    g.worker.set_view(corner, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1, "covered view takes over the surface");
    assert!(g.worker.owns_active_surface());

    for (label, view) in [("pan", pan), ("zoom", zoom)] {
        assert!(!g.worker.renderer.live_view_ready(view, false));
        g.worker.set_view(view, geom).unwrap();
        g.next_serial();
        assert_eq!(g.flush().0, 1, "post-takeover {label} into uncovered cells without floor must present");
    }

    assert!(!g.worker.renderer.live_view_ready(stroke_v, false));
    let dab = layer_render::Dab::second_tip(layer_core::Point { x: 2100., y: 2100. }, [6.; 2], [1., 0.], 0, 0.);
    let batch = DabBatch {
        preview_end: None, stroke_id: layer_core::StrokeId(1), target: doc1.working.target.unwrap(),
        kind: layer_render::DabBatchKind::Persistent, stroke_start: true, stroke_end: false, held_preview: false,
        first_dab: 0, dab_count: 1, first_stroke_dab: 0, style: layer_render::DabStyle::for_brush(&gpen, layer_core::StrokeTool::Brush), damage: Default::default(),
    };
    let (mut owner, cmds, _, _) = channels(layer_core::color::DocumentColor::default());
    (owner.geometry, owner.initialized, owner.startup.canvas_ready) = (Some(geom), true, true);
    owner.submit(FramePacket { dabs: &[dab], dab_batches: &[batch], reset_layers: false, composite_all: false, ..solid_packet(&doc1, stroke_v, big) }).unwrap();
    let mut frame = loop {
        match cmds.try_recv() {
            Ok(Command::Frame(f, p)) => { if let Some(p) = p { g.worker.pending_presentation = Some(p); } break f; }
            Ok(Command::Wake) => (),
            _ => panic!("expected stroke Frame"),
        }
    };
    let mut timing = crate::timing::Timing::new(g.worker.renderer.device(), Some(Arc::default()), CanvasPlatform::test());
    g.next_serial();
    assert!(g.worker.draw(&mut frame, 0, &g.report, &mut timing).unwrap());
    assert_eq!(g.flush().0, 1, "post-takeover stroke into uncovered cells without floor must present");

    assert!(!g.worker.renderer.live_view_ready(partial2, false));
    g.worker.set_view(partial2, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1, "another post-takeover partial frame must keep presenting");

    g.submit_until(solid_packet(&doc2, corner, big), |r| r.live_view_ready(corner, false));
    assert!(!g.worker.owns_active_surface() && !g.worker.renderer.live_view_ready(pan, false));
    g.worker.set_view(pan, geom).unwrap();
    g.publish_mode(2, true, false);
    g.next_serial();
    assert_eq!(g.flush().0, 0, "new document takeover on same worker must wait for coverage");
    g.worker.set_view(corner, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1, "new document takes over once covering its view");
    assert!(g.worker.owns_active_surface());
}

#[test]
fn presented_receipt_tracks_camera_quality_settlement_reused_id_and_blank_paper() {
    let mut g = Box::new(ArtworkGlassWorker::new());
    g.prepare_live();
    let big = [4096u32, 4096];
    let shared_id = layer_core::PortableId::random();
    let make_doc = |id, rgba| {
        let mut d = layer_core::Document::new(id, big[0], big[1], layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
        let SourceTarget::Paint(p) = d.scene().source_target(d.scene().order()[0]).unwrap() else { unreachable!() };
        d.artwork.paint.get_mut(p).unwrap().base = Some(layer_core::PaintBase::new(layer_core::color::source::rgba8_source([64, 64], move |_, _| rgba).into()));
        d
    };
    let doc1 = make_doc(shared_id, [20, 190, 40, 255]);
    let mut doc2 = make_doc(shared_id, [190, 20, 40, 255]);
    if doc2.owner == doc1.owner { doc2.owner += 1; }
    let doc1_key = (doc1.owner, doc1.artwork.id);
    let doc2_key = (doc2.owner, doc2.artwork.id);
    let view_at = |m| ViewState { width_px: ArtworkGlassWorker::EXTENT[0], height_px: ArtworkGlassWorker::EXTENT[1], document_to_surface: m };
    let (corner, pan, off_paper) = (
        view_at([1., 0., 0., 1., 0., 0.]),
        view_at([1., 0., 0., 1., -3800., -3800.]),
        view_at([1., 0., 0., 1., 10_000., 10_000.]),
    );
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };

    g.submit_until(solid_packet(&doc1, corner, big), |r| r.live_view_ready(corner, false));
    g.worker.presenter.commit_present(false);
    g.worker.sync_presented_receipt(&g.worker.report, true);
    assert_eq!(g.worker.report.presented_receipt(), None, "rejected present and settlement never install a receipt from None");

    g.worker.set_view(corner, geom).unwrap();
    g.publish_mode(1, true, false);
    g.next_serial();
    assert_eq!(g.flush().0, 1);
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc1_key, complete: true }));

    assert!(!g.worker.renderer.live_view_ready(pan, false));
    g.worker.set_view(pan, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1);
    assert!(g.worker.owns_active_surface(), "post-takeover uncovered commit keeps ownership");
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc1_key, complete: false }), "post-takeover uncovered commit keeps document identity with complete=false");

    g.worker.set_view(corner, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1);
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc1_key, complete: true }));
    let _ = g.worker.report.set_presented_receipt(Some(PresentedReceipt { document: doc1_key, complete: false }));
    g.worker.last_view = Some(pan);
    g.worker.sync_presented_receipt(&g.worker.report, true);
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc1_key, complete: false }), "settlement on a different camera never promotes");
    g.worker.last_view = Some(corner);
    g.worker.sync_presented_receipt(&g.worker.report, true);
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc1_key, complete: true }), "settlement on matching camera promotes without extra present");

    g.worker.presenter.clear_held(true);
    g.worker.sync_presented_receipt(&g.worker.report, true);
    assert_eq!(g.worker.report.presented_receipt(), None, "discarded presenter clears receipt");

    g.worker.set_view(corner, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1);
    assert_eq!(g.worker.report.presented_receipt().map(|r| r.document), Some(doc1_key));

    g.submit_until(solid_packet(&doc2, corner, big), |r| r.live_view_ready(corner, false));
    g.worker.sync_presented_receipt(&g.worker.report, true);
    assert_eq!(g.worker.report.presented_receipt(), None, "reused artwork ID with new owner clears previous receipt");
    g.worker.set_view(corner, geom).unwrap();
    g.next_serial();
    assert_eq!(g.flush().0, 1);
    assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: doc2_key, complete: true }));

    let blank = layer_core::Document::new(layer_core::PortableId::random(), 256, 256, layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
    let blank_key = (blank.owner, blank.artwork.id);
    for (label, view) in [("blank paper", corner), ("off-paper", off_paper)] {
        g.submit_until(solid_packet(&blank, view, [256, 256]), |r| r.live_view_ready(view, false));
        assert!(g.worker.renderer.showing_whole_drawing(), "{label} must be whole");
        g.worker.set_view(view, geom).unwrap();
        g.next_serial();
        assert_eq!(g.flush().0, 1, "{label} must present");
        assert_eq!(g.worker.report.presented_receipt(), Some(PresentedReceipt { document: blank_key, complete: true }), "{label} receipt");
    }
}

#[test]
fn idle_sdr_worker_services_final_chrome_across_quiet_boundary_without_spinning_waits() {
    use crate::composed::ComposedChromeState;

    let color = layer_core::color::DocumentColor::default();
    let extent = [128u32, 128];
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("sdr-quiet-chrome"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let green: Vec<u8> = [20u8, 210, 40, 255].repeat((extent[0] * extent[1]) as usize);
    gpu.factory.queue().write_texture(
        tex.as_image_copy(),
        &green,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: None },
        tex.size(),
    );

    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), true, Arc::default(), Arc::default());
    let (owner, _commands, _chrome_rx, _reply) = channels(color);
    let report = owner.report.clone();
    let chrome = Arc::new(PublishedLayer::default());
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
    }));
    chrome.publish_flags(&tex, 0, extent, 1.0, false, true);

    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
        },
        Arc::new(NoopWake),
        Arc::new(FrameClock::default()),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { navigator: Arc::default(), report: report.clone(), probe: Arc::default() },
        color,
        &localization,
    ))
    .unwrap();
    pollster::block_on(worker.presenter.prepare(&worker.renderer)).unwrap();
    assert!(worker.hdr.output.is_none() && !worker.child.watching_display());
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());

    chrome.publish_flags(&tex, 0, extent, 1.0, false, true);
    let final_rev = chrome.latest().unwrap().revision;
    let quiet = worker.canvas_quiet_after();
    worker.last_canvas_draw = Some(web_time::Instant::now() - quiet.saturating_sub(Duration::from_millis(4)));
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(worker.shown_chrome < final_rev, "final chrome update must defer before the two-refresh boundary");
    assert!(worker.deferred_chrome_deadline.is_some());

    std::thread::sleep(Duration::from_millis(12));
    let stamp = worker.stamp();
    assert!(
        worker.chrome_quiet_due_at(stamp) || worker.revisit(stamp, false).is_some(),
        "crossing the two-refresh boundary between flush and idle must keep a wake for the final chrome update"
    );
    assert!(worker.chrome_quiet_due_at(stamp));
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, final_rev, "servicing once must present the final chrome revision");
    assert!(worker.deferred_chrome_deadline.is_none());
    let after = worker.stamp();
    assert!(!worker.chrome_quiet_due_at(after) && worker.revisit(after, false).is_none());

    worker.last_view = None;
    chrome.publish(&tex, 0);
    let held_rev = chrome.latest().unwrap().revision;
    worker.last_canvas_draw = Some(web_time::Instant::now() - quiet - Duration::from_millis(5));
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_ne!(worker.shown_chrome, held_rev, "surface hold keeps unshown transparent chrome held");
    assert!(worker.deferred_chrome_deadline.is_none());
    let held_stamp = worker.stamp();
    assert!(
        !worker.chrome_quiet_due_at(held_stamp) && worker.revisit(held_stamp, false).is_none(),
        "surface holds must not spin on expired chrome quiet timers"
    );

    let _batch = worker.renderer.hold_compiles();
    worker.presenter = layer_render_wgpu::ViewportPresenter::for_surface_cold(
        &worker.renderer,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    let elevated_region = layer_render_wgpu::BackdropRegion::rounded(
        [8., 8., 64., 64.],
        [8.; 4],
        layer_render_wgpu::BackdropRegion::SQUIRCLE,
    );
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: held_rev + 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: vec![vec![elevated_region]],
    }));
    chrome.publish_flags(&tex, 0, extent, 1.0, false, true);
    let compile_rev = chrome.latest().unwrap().revision;
    worker.last_canvas_draw = Some(web_time::Instant::now() - quiet - Duration::from_millis(5));
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_ne!(worker.shown_chrome, compile_rev, "cold elevated glass pipeline keeps unshown chrome in WaitCompile");
    assert!(worker.deferred_chrome_deadline.is_none());
    let compile_stamp = worker.stamp();
    assert!(
        !worker.chrome_quiet_due_at(compile_stamp) && worker.revisit(compile_stamp, false).is_none(),
        "compile waits must not spin on expired chrome quiet timers"
    );
    drop(_batch);

    let e2e_chrome = Arc::new(PublishedLayer::default());
    *e2e_chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
    }));
    e2e_chrome.publish(&tex, 0);
    let mut harness = QuietWorker::start_with_first_present(
        extent,
        extent,
        false,
        CanvasPlatform::test(),
        0,
        Some(e2e_chrome.clone()),
        |_| {},
    );
    while harness.presented_rx.try_recv().is_ok() {}
    harness.view.document_to_surface[4] += 1.;
    harness.submit_doc(&[], false);
    let first_present = harness.presented_rx.recv_timeout(Duration::from_secs(5));
    if first_present.is_err() {
        harness.stop();
        panic!("canvas frame did not present");
    }
    while harness.presented_rx.try_recv().is_ok() {}
    e2e_chrome.publish(&tex, 0);
    let final_present = harness.presented_rx.recv_timeout(Duration::from_secs(2));
    harness.stop();
    assert!(
        final_present.is_ok(),
        "idle native SDR worker must present a final chrome update after quiet expires with no further input"
    );
}

#[test]
fn rapid_a_to_b_to_a_within_50ms_never_presents_black_or_flat_glass_during_initial_commit() {
    use crate::composed::ComposedChromeState;

    struct DelayedInitialSurface {
        inner: Box<dyn CanvasSurface>,
        pending: AtomicBool,
        allow_ack: Arc<AtomicBool>,
        samples: Arc<std::sync::Mutex<Vec<[[u8; 4]; 2]>>>,
    }
    impl CanvasSurface for DelayedInitialSurface {
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { self.inner.compositor_gpu() }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { self.inner.target() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { self.inner.describe_hdr() }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { self.inner.compositor_describes_wide_color() }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { self.inner.describe_sdr() }
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { self.inner.offscreen_format() }
        fn on_offscreen_frame(&mut self, d: &wgpu::Device, q: &wgpu::Queue, t: &wgpu::Texture, [width, height]: [u32; 2]) {
            let canvas_px = read_texel(d, q, t, [width * 3 / 4, height / 2]);
            let panel_px = read_texel(d, q, t, [width / 4, height / 2]);
            self.samples.lock().unwrap().push([canvas_px, panel_px]);
            self.inner.on_offscreen_frame(d, q, t, [width, height]);
        }
        fn on_offscreen_present(&mut self, e: [u32; 2]) { self.inner.on_offscreen_present(e); }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { self.inner.screen_color() }
        fn feedback_pending(&self) -> bool { self.inner.feedback_pending() }
        fn watching_display(&self) -> bool { self.inner.watching_display() }
        fn set_clock(&mut self, c: Arc<FrameClock>) { self.inner.set_clock(c); }
        fn has_viewport(&self) -> bool { self.inner.has_viewport() }
        fn geometry(&mut self, g: Geometry) -> bool { self.inner.geometry(g) }
        fn dispatch(&mut self) -> Result<(), String> { self.inner.dispatch() }
        fn synchronize(&mut self) -> Result<(), String> { self.inner.synchronize() }
        fn initial_commit(&self) {
            self.pending.store(true, Ordering::Release);
            self.inner.initial_commit();
        }
        fn take_initial_commit(&mut self) -> bool {
            self.allow_ack.load(Ordering::Acquire) && self.pending.swap(false, Ordering::AcqRel)
        }
        fn launch_frame(&self, c: Arc<LaunchCompletion>) { self.inner.launch_frame(c); }
        fn feedback(&mut self, i: u64, f: FrameFeedback) { self.inner.feedback(i, f); }
        fn set_viewport_crop(&mut self, e: [u32; 2], s: OutputScale) { self.inner.set_viewport_crop(e, s); }
    }
    struct DelayedInitialParent(QuietParent, Arc<AtomicBool>, Arc<std::sync::Mutex<Vec<[[u8; 4]; 2]>>>);
    impl CanvasParent for DelayedInitialParent {
        fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(DelayedInitialSurface {
                inner: self.0.create_surface(clock)?,
                pending: AtomicBool::new(false),
                allow_ack: self.1.clone(),
                samples: self.2.clone(),
            }))
        }
    }

    let extent = [128u32, 128];
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let mut doc_a = layer_core::Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let SourceTarget::Paint(paint_a) = doc_a.scene().source_target(doc_a.scene().order()[0]).unwrap() else {
        unreachable!()
    };
    doc_a.artwork.paint.get_mut(paint_a).unwrap().base = Some(layer_core::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |_, _| [220, 48, 32, 255]).into(),
    ));

    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("rapid-aba-chrome"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.factory.queue().write_texture(
        tex.as_image_copy(),
        &vec![0u8; (extent[0] * extent[1] * 4) as usize],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: None },
        tex.size(),
    );

    let panel = layer_render_wgpu::BackdropRegion::rounded(
        [16., 32., 48., 64.],
        [8.; 4],
        layer_render_wgpu::BackdropRegion::SQUIRCLE,
    );
    let flat_fallback_linear = [
        layer_core::color::srgb_decode(67.0 / 255.0),
        layer_core::color::srgb_decode(67.0 / 255.0),
        layer_core::color::srgb_decode(67.0 / 255.0),
        1.0,
    ];
    let chrome = Arc::new(PublishedLayer::default());
    *chrome.fallbacks.lock().unwrap() = vec![(panel, flat_fallback_linear)];
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: vec![panel],
        elevated_backdrops: Vec::new(),
    }));
    chrome.publish(&tex, 0);

    let allow_ack = Arc::new(AtomicBool::new(true));
    let samples = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = BrowserScene::new();
    s.document = doc_a.clone();
    s.serial(true);
    let mut platform = CanvasPlatform::test();
    platform.frames_in_flight = 2;
    let mut a_worker = RenderWorker::new_with_host(
        &s.host,
        LoopStage(0),
        platform,
        DelayedInitialParent(
            QuietParent(s.presented_tx.clone(), Arc::default(), Arc::default(), false, Arc::default(), Arc::default()),
            allow_ack.clone(),
            samples.clone(),
        ),
        None,
        Arc::new(NoopWake),
        Default::default(),
        s.loc.clone(),
        None,
        Some(chrome.clone()),
    )
    .unwrap();
    a_worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let mut w_a = BrowserWorker {
        worker: a_worker,
        body: s.host.starts.lock().unwrap().remove(0)().expect("a worker body"),
    };
    s.prepare_doc(&mut w_a, true);
    s.settle(&mut w_a);

    samples.lock().unwrap().clear();
    let t_ab = CanvasTransition::with_intent(w_a.worker.switch_extent().unwrap(), CanvasSwitchIntent::TabSwitch);
    let _retire_a = s.park_for_switch(&mut w_a, t_ab.clone());

    let mut w_b = s.spawn(Some(t_ab), Some(chrome.clone()));
    w_b.drive_until("b_init", |worker| worker.ready().unwrap());
    s.serial(true);
    chrome.publish(&tex, 0);
    while w_b.body.render() == ctk_loop::RUN_AGAIN {}
    s.serial(true);
    chrome.publish(&tex, 0);
    while w_b.body.render() == ctk_loop::RUN_AGAIN {}
    let b_count = samples.lock().unwrap().len();
    assert!(b_count >= 1, "B must present held A on inherited surface before switch back");

    let t_ba = CanvasTransition::with_intent(w_b.worker.switch_extent().unwrap(), CanvasSwitchIntent::TabSwitch);
    let _retire_b = w_b.worker.stop_for_switch(t_ba.clone());
    while w_b.body.handle() != Handled::Stop { let _ = w_b.body.render(); }

    allow_ack.store(false, Ordering::Release);
    let mut w_a2 = s.spawn(Some(t_ba), Some(chrome.clone()));
    w_a2.drive_until("a2_init", |worker| worker.ready().unwrap());

    std::thread::sleep(Duration::from_millis(40));
    s.serial(true);
    chrome.publish(&tex, 0);
    while w_a2.body.render() == ctk_loop::RUN_AGAIN {}
    let pre_show_count = samples.lock().unwrap().len();
    assert!(pre_show_count > b_count, "A2 must present held A before live A draws");

    let status = w_a2.worker.chrome_status().clone();
    s.prepare_doc(&mut w_a2, true);
    s.serial(true);
    while w_a2.body.render() == ctk_loop::RUN_AGAIN {}
    let submitted_count = samples.lock().unwrap().len();
    assert!(submitted_count > pre_show_count, "A2 must present its first live A frame (entering FirstChrome::Submitted)");
    assert!(
        !matches!(status.state(), crate::glass::ChromeState::Visible(_, _)),
        "A2 must still be in FirstChrome::Submitted before initial_commit completes"
    );

    std::thread::sleep(Duration::from_millis(40));
    s.serial(true);
    chrome.publish(&tex, 0);
    while w_a2.body.render() == ctk_loop::RUN_AGAIN {}

    let frames_through_submitted = samples.lock().unwrap().clone();
    for (idx, [canvas_px, panel_px]) in frames_through_submitted.iter().enumerate() {
        assert!(
            canvas_px[0] > 180 && canvas_px[1] < 80,
            "rapid A->B->A frame {idx} flashed black/wrong canvas: canvas={canvas_px:?} panel={panel_px:?}"
        );
        assert!(
            panel_px[0] > panel_px[2].saturating_add(20),
            "rapid A->B->A frame {idx} flashed flat glass fallback instead of blurred red A: canvas={canvas_px:?} panel={panel_px:?}"
        );
    }

    allow_ack.store(true, Ordering::Release);
    s.serial(true);
    chrome.publish(&tex, 0);
    w_a2.drive_until("a2_visible", |_| matches!(status.state(), crate::glass::ChromeState::Visible(_, _)));
    while w_a2.body.render() == ctk_loop::RUN_AGAIN {}

    let all_frames = samples.lock().unwrap().clone();
    assert!(all_frames.len() > submitted_count, "A2 must resume presenting chrome once FirstChrome::Visible completes");
    for (idx, [canvas_px, panel_px]) in all_frames.iter().enumerate() {
        assert!(
            canvas_px[0] > 180 && canvas_px[1] < 80,
            "rapid A->B->A post-visible frame {idx} flashed black/wrong canvas: canvas={canvas_px:?} panel={panel_px:?}"
        );
        assert!(
            panel_px[0] > panel_px[2].saturating_add(20),
            "rapid A->B->A post-visible frame {idx} flashed flat glass fallback: canvas={canvas_px:?} panel={panel_px:?}"
        );
    }
    w_a2.stop();
}


#[test]
fn tab_switch_fade_paces_60_90_120_hz_through_idle_coalesces_input_and_emits_no_fade_host_demand() {
    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [64u32, 64];
    let make_doc = |rgb: [u8; 4]| {
        let mut doc = layer_core::Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let SourceTarget::Paint(paint) = doc.scene().source_target(doc.scene().order()[0]).unwrap() else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, move |_, _| rgb).into(),
        ));
        doc
    };
    let doc_a = make_doc([240, 20, 20, 255]);
    let doc_b = make_doc([20, 40, 240, 255]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };

    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let mut seed_r = *gpu.factory.rasterizer(color).unwrap();
    fn make_packet<'a>(doc: &'a layer_core::Document, view: ViewState, extent: [u32; 2]) -> FramePacket<'a> {
        FramePacket {
            time_seconds: 0.,
            view,
            document_extent: extent,
            scene: doc.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: &[],
            stamp_publication: None,
            reset_layers: true,
            commit_rasters: true,
            composite_all: true,
            blend_space: Default::default(),
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !seed_r.showing_drawing() {
        assert!(std::time::Instant::now() < deadline);
        if seed_r.can_submit() {
            let _ = seed_r.submit_when_ready(make_packet(&doc_a, view, extent), None);
        }
        seed_r.wait_idle().unwrap();
    }
    let held_for = |format: wgpu::TextureFormat, color_enc: layer_render_wgpu::SdrSurfaceColor| {
        let mut seed_presenter = layer_render_wgpu::ViewportPresenter::for_surface(&seed_r, format, color_enc).unwrap();
        pollster::block_on(seed_presenter.prepare(&seed_r)).unwrap();
        let seed_tex = seed_r.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("pace-seed"),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        seed_presenter.present(&seed_r, &seed_tex.create_view(&Default::default()), view, [0.; 4]).unwrap();
        seed_presenter.capture_held(seed_r.device(), seed_r.queue()).unwrap()
    };

    for (hz, min_ticks, max_ticks) in [(60u32, 9usize, 11usize), (90, 13, 16), (120, 17, 20)] {
        let now = Arc::new(AtomicU64::new(1_000_000_000));
        let (presented_tx, presented_rx) = mpsc::channel();
        let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
        let (owner, _commands, _chrome, _reply) = channels(color);
        let report = owner.report.clone();
        let mut worker = pollster::block_on(Worker::new(
            WorkerHost {
                platform: CanvasPlatform::test(),
                parent: Box::new(parent),
                transition: None,
                chrome: None,
                runtime: Arc::new(SetClock(now.clone())),
            },
            Arc::new(NoopWake),
            Arc::default(),
            Arc::new(ChromeStatus::new(0)),
            WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
            color,
            &localization,
        ))
        .unwrap();
        worker.chrome = visible_chrome();
        worker.display_rate_hz = hz;
        worker.set_view(view, geom).unwrap();
        let held_a = held_for(worker.config.format, worker.view_color.surface());
        worker.presenter.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        let mut first = true;
        while !worker.renderer.showing_drawing() || !worker.renderer.settled() {
            if worker.renderer.can_submit() {
                let mut pkt = make_packet(&doc_b, view, extent);
                if !first {
                    pkt.reset_layers = false;
                    pkt.composite_all = false;
                }
                first = false;
                let _ = worker.renderer.submit_when_ready(pkt, None);
            }
            worker.renderer.wait_idle().unwrap();
        }
        while !worker.presenter.prepare_chrome(&worker.renderer) {
            worker.renderer.drive_shader_compilation();
            std::thread::sleep(Duration::from_millis(2));
        }
        worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
        assert!(presented_rx.try_recv().is_ok(), "{hz}Hz: initial fade frame must present");
        assert!(worker.presenter.tab_switch_fading());
        let _ = worker.publish_demand(&report, worker.stamp());
        assert!(
            !report.pending_work.load(Ordering::Acquire) && report.due.lock().unwrap().is_none(),
            "{hz}Hz: fade must not emit host demand"
        );

        let mut fade_presents = 0usize;
        let mut guard = 0usize;
        while let Some(next_ns) = worker.revisit(worker.stamp(), false) {
            let cur = now.load(Ordering::Acquire);
            assert!(next_ns > cur, "{hz}Hz: revisit must return strictly future deadline: {next_ns} <= {cur}");
            now.store(next_ns, Ordering::Release);
            worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
            assert!(presented_rx.try_recv().is_ok(), "{hz}Hz: deadline wake must present a frame");
            fade_presents += 1;
            let _ = worker.publish_demand(&report, worker.stamp());
            assert!(
                !report.pending_work.load(Ordering::Acquire) && report.due.lock().unwrap().is_none(),
                "{hz}Hz tick {fade_presents}: fade-only tick must not publish host demand"
            );
            guard += 1;
            assert!(guard < 40, "{hz}Hz: fade did not settle");
        }
        assert!(
            (min_ticks..=max_ticks).contains(&fade_presents),
            "{hz}Hz: expected {min_ticks}..={max_ticks} fade ticks, got {fade_presents}"
        );
        assert!(!worker.presenter.tab_switch_fading(), "{hz}Hz: fade must be finished");
        assert!(report.settled.load(Ordering::Acquire), "{hz}Hz: worker must settle after final pure-B frame");
        now.fetch_add(50_000_000, Ordering::AcqRel);
        worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
        assert!(presented_rx.try_recv().is_err(), "{hz}Hz: pure B must be presented only once");
    }

    let now = Arc::new(AtomicU64::new(5_000_000_000));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let (owner, _commands, _chrome, _reply) = channels(color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: None,
            runtime: Arc::new(SetClock(now.clone())),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    worker.chrome = visible_chrome();
    worker.display_rate_hz = 60;
    worker.set_view(view, geom).unwrap();
    let held_a = held_for(worker.config.format, worker.view_color.surface());
    worker.presenter.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() {
            let _ = worker.renderer.submit_when_ready(solid_packet(&doc_b, view, extent), None);
        }
        worker.renderer.wait_idle().unwrap();
    }
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());

    let period = worker.fade_period_ns();
    now.store(5_000_000_000 + period / 2, Ordering::Release);
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "input frame coalesced with fade must present");
    let shifted = worker.revisit(worker.stamp(), false).expect("coalesced fade keeps pacing");
    assert_eq!(
        shifted,
        5_000_000_000 + period / 2 + period,
        "input present must shift next fade deadline by one period from the coalesced present"
    );

    now.store(5_090_000_000, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "missed ticks must coalesce into a single present");
    assert!(presented_rx.try_recv().is_err());
    let after_skip = worker.revisit(worker.stamp(), false).expect("fade continues after skipped ticks");
    assert_eq!(after_skip, 5_090_000_000 + period);

    now.store(5_300_000_000, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "jumping past end presents pure B once");
    assert!(!worker.presenter.tab_switch_fading());
    assert_eq!(worker.revisit(worker.stamp(), false), None);

    let host_clock = BrowserWorkerClock::new(6_000_000_000, 16_666_667);
    host_clock.begin(6_000_000_000, true);
    let (h_tx, h_rx) = mpsc::channel();
    let h_parent = QuietParent(h_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let mut h_worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(h_parent),
            transition: None,
            chrome: None,
            runtime: host_clock.clone(),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    h_worker.chrome = visible_chrome();
    h_worker.set_view(view, geom).unwrap();
    h_worker.presenter.adopt_held(Some(held_a.with_crossfade_distinct(true)));
    while !h_worker.renderer.showing_drawing() {
        if h_worker.renderer.can_submit() {
            let _ = h_worker.renderer.submit_when_ready(make_packet(&doc_b, view, extent), None);
        }
        h_worker.renderer.wait_idle().unwrap();
    }
    while !h_worker.presenter.prepare_chrome(&h_worker.renderer) {
        h_worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    h_worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(h_rx.try_recv().is_ok());
    assert!(h_worker.host_present_spent());
    let wake_ns = h_worker.revisit(h_worker.stamp(), false).expect("host-paced fade requests next serial");
    assert_eq!(wake_ns, 6_000_000_001);
    h_worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(h_rx.try_recv().is_err(), "spent host serial must not double-present");
    host_clock.begin(6_016_000_000, true);
    h_worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(h_rx.try_recv().is_ok(), "next active host serial presents even with slight early jitter");
}

#[test]
fn tab_switch_fade_suppresses_deadlines_when_blocked_hidden_detached_or_unready_and_wakes_on_reduced_motion_and_gallery() {
    use crate::composed::ComposedChromeState;
    assert!(
        !Command::ReducedMotion(true).waits_behind_a_held_frame(),
        "Command::ReducedMotion must pass through the initial hold"
    );

    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [64u32, 64];
    let make_doc = |rgb: [u8; 4]| {
        let mut doc = layer_core::Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let SourceTarget::Paint(paint) = doc.scene().source_target(doc.scene().order()[0]).unwrap() else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, move |_, _| rgb).into(),
        ));
        doc
    };
    let doc_a = make_doc([240, 20, 20, 255]);
    let doc_b = make_doc([20, 40, 240, 255]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };

    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &CanvasPlatform::test().create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    ))
    .unwrap();
    let chrome_tex = gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("fade-gate-chrome"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let chrome = Arc::new(PublishedLayer::default());
    *chrome.chrome.lock().unwrap() = Some(Arc::new(ComposedChromeState { blurs_artwork: false,
        revision: 1,
        surround: [0.025, 0.025, 0.025, 1.0],
        still: None,
        style: Default::default(),
        backdrops: Vec::new(),
        elevated_backdrops: Vec::new(),
    }));
    chrome.publish(&chrome_tex, 0);

    let mut seed_r = *gpu.factory.rasterizer(color).unwrap();
    fn make_packet<'a>(doc: &'a layer_core::Document, view: ViewState, extent: [u32; 2]) -> FramePacket<'a> {
        FramePacket {
            time_seconds: 0.,
            view,
            document_extent: extent,
            scene: doc.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: &[],
            stamp_publication: None,
            reset_layers: true,
            commit_rasters: true,
            composite_all: true,
            blend_space: Default::default(),
        }
    }
    while !seed_r.showing_drawing() {
        if seed_r.can_submit() {
            let _ = seed_r.submit_when_ready(make_packet(&doc_a, view, extent), None);
        }
        seed_r.wait_idle().unwrap();
    }
    struct DetachableParent(QuietParent, Arc<AtomicBool>);
    struct DetachableSurface(Box<dyn CanvasSurface>, Arc<AtomicBool>);
    impl CanvasSurface for DetachableSurface {
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { self.0.compositor_gpu() }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { self.0.target() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { self.0.describe_hdr() }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { self.0.compositor_describes_wide_color() }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { self.0.describe_sdr() }
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { self.0.offscreen_format() }
        fn on_offscreen_frame(&mut self, d: &wgpu::Device, q: &wgpu::Queue, t: &wgpu::Texture, e: [u32; 2]) { self.0.on_offscreen_frame(d, q, t, e); }
        fn on_offscreen_present(&mut self, e: [u32; 2]) { self.0.on_offscreen_present(e); }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { self.0.screen_color() }
        fn feedback_pending(&self) -> bool { self.0.feedback_pending() }
        fn watching_display(&self) -> bool { self.0.watching_display() }
        fn set_clock(&mut self, c: Arc<FrameClock>) { self.0.set_clock(c); }
        fn has_viewport(&self) -> bool { self.0.has_viewport() }
        fn drawable_target(&self) -> Option<DrawableTarget> { self.1.load(Ordering::Acquire).then_some(DrawableTarget::default()) }
        fn geometry(&mut self, g: Geometry) -> bool { self.0.geometry(g) }
        fn dispatch(&mut self) -> Result<(), String> { self.0.dispatch() }
        fn synchronize(&mut self) -> Result<(), String> { self.0.synchronize() }
        fn initial_commit(&self) { self.0.initial_commit(); }
        fn take_initial_commit(&mut self) -> bool { self.0.take_initial_commit() }
        fn launch_frame(&self, c: Arc<LaunchCompletion>) { self.0.launch_frame(c); }
        fn feedback(&mut self, i: u64, f: FrameFeedback) { self.0.feedback(i, f); }
        fn set_viewport_crop(&mut self, e: [u32; 2], s: OutputScale) { self.0.set_viewport_crop(e, s); }
    }
    impl CanvasParent for DetachableParent {
        fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(DetachableSurface(self.0.create_surface(clock)?, self.1.clone())))
        }
    }

    let now = Arc::new(AtomicU64::new(1_000_000_000));
    let attached = Arc::new(AtomicBool::new(true));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = DetachableParent(
        QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default()),
        attached.clone(),
    );
    let (owner, _commands, _chrome, _reply) = channels(color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(SetClock(now.clone())),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    let mut seed_presenter = layer_render_wgpu::ViewportPresenter::for_surface(
        &seed_r,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    pollster::block_on(seed_presenter.prepare(&seed_r)).unwrap();
    let seed_tex = seed_r.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("gate-seed"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: worker.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    seed_presenter.present(&seed_r, &seed_tex.create_view(&Default::default()), view, [0.; 4]).unwrap();
    let held_a = seed_presenter.capture_held(seed_r.device(), seed_r.queue()).unwrap();
    worker.chrome = visible_chrome();
    worker.display_rate_hz = 60;
    worker.set_view(view, geom).unwrap();
    worker.presenter.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() {
            let _ = worker.renderer.submit_when_ready(solid_packet(&doc_b, view, extent), None);
        }
        worker.renderer.wait_idle().unwrap();
    }
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(worker.presenter.tab_switch_fading());
    assert!(worker.revisit(worker.stamp(), false).is_some());

    now.store(1_050_000_000, Ordering::Release);
    assert_eq!(
        worker.revisit(worker.stamp(), true),
        None,
        "blocked pending frame must suppress expired fade revisit so classify cannot spin"
    );
    let blocked_facts = WorkerFacts {
        work: worker.fade_tick_due_at(1_050_000_000, true),
        submission: false,
        head: Head::Held(Input::Decode),
        visible: true,
        presenting: false,
        polls: [None, worker.revisit(worker.stamp(), true)],
    };
    assert_eq!(
        layer_render_wgpu::classify(&DemandState::worker(1_050_000_000, Outlook::default(), blocked_facts)),
        Demand::Blocked(Input::Decode),
        "blocked frame during active fade must park Blocked, not spin Runnable"
    );

    worker.hidden = true;
    assert_eq!(worker.revisit(worker.stamp(), false), None, "hidden worker must suppress fade deadline");
    worker.hidden = false;

    attached.store(false, Ordering::Release);
    assert_eq!(worker.revisit(worker.stamp(), false), None, "detached surface must suppress fade deadline");
    attached.store(true, Ordering::Release);

    worker.clock.set_present_timing(PresentTiming::VsyncOnArrival);
    let pending_id = worker.clock.presenting(1_050_000_000, true);
    assert!(pending_id > 0 && worker.clock.presentation_pending());
    assert_eq!(
        worker.revisit(worker.stamp(), false),
        None,
        "native presentation backpressure must suppress fade deadline"
    );
    worker.clock.release_presentations();

    let doc_b_reloaded = layer_core::Document::from_artwork(doc_b.artwork.clone()).unwrap();
    worker
        .renderer
        .prepare_startup(&doc_b_reloaded, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false)
        .unwrap();
    assert!(!worker.renderer.showing_drawing());
    assert!(
        worker.live_view().is_none(),
        "temporary loss of showing_drawing mid-fade must block Canvas path to preserve blended surface"
    );
    let latest_chrome = chrome.latest().unwrap();
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &latest_chrome, Some(DrawableTarget::default())),
        ComposedRoute::Hold,
        "temporary loss of readiness mid-fade must Hold instead of flashing held A"
    );
    assert_eq!(worker.revisit(worker.stamp(), false), None, "unready mid-fade must not arm timer");

    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() {
            let _ = worker.renderer.submit_when_ready(make_packet(&doc_b_reloaded, view, extent), None);
        }
        worker.renderer.wait_idle().unwrap();
    }
    assert!(worker.presenter.set_reduced_motion(true));
    worker.sync_tab_switch_fading();
    worker.pending_present |= worker.last_view.is_some_and(|v| worker.presenter.needs_present(&worker.renderer, v, worker.surround));
    assert!(worker.pending_present, "mid-fade reduced motion toggle must mark pending_present");
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(!worker.presenter.tab_switch_fading());

    now.store(2_000_000_000, Ordering::Release);
    worker.presenter.set_reduced_motion(false);
    worker.presenter.adopt_held(Some(held_a.with_crossfade_distinct(true)));
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(worker.presenter.tab_switch_fading());
    chrome.idle.store(true, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(!worker.presenter.tab_switch_fading(), "Gallery/idle mid-fade must cancel fade");
    assert_eq!(worker.revisit(worker.stamp(), false), None);
}

fn solid_paint_doc(extent: [u32; 2], rgb: [u8; 4]) -> layer_core::Document {
    let mut doc = layer_core::Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let SourceTarget::Paint(paint) = doc.scene().source_target(doc.scene().order()[0]).unwrap() else { unreachable!() };
    doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, move |_, _| rgb).into(),
    ));
    doc
}

fn wait_for_slots(owner: &RenderWorker, worker: &mut Worker) {
    worker.renderer.wait_idle().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while owner.in_flight.load(Ordering::Acquire) != 0 {
        assert!(std::time::Instant::now() < deadline, "finished frames return their slots");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn solid_packet<'a>(doc: &'a layer_core::Document, view: ViewState, extent: [u32; 2]) -> FramePacket<'a> {
    FramePacket {
        time_seconds: 0.,
        view,
        document_extent: extent,
        scene: doc.scene(),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        restore_rasters: &[],
        stamp_publication: None,
        reset_layers: true,
        commit_rasters: true,
        composite_all: true,
        blend_space: Default::default(),
    }
}

#[test]
fn fade_with_glass_panel_settles_without_second_pure_b_present_and_gates_expired_settle_deadlines() {
    use layer_render_wgpu::{Demand, DemandState, Head, Input, Outlook, WorkerFacts};

    let extent = [128u32, 128];
    let doc_a = solid_paint_doc(extent, [220, 32, 32, 255]);
    let doc_b = solid_paint_doc(extent, [32, 80, 220, 255]);
    let color = doc_a.composition().color;
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 1, position: [0, 0], scale: OutputScale::new(1.0), corner_radius: 0.0 };
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let panel = [layer_render_wgpu::BackdropRegion::rounded([16., 16., 64., 64.], [8.; 4], layer_render_wgpu::BackdropRegion::SQUIRCLE)];

    let now = Arc::new(AtomicU64::new(1_000_000_000));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let (owner, _commands, _chrome, _reply) = channels(color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: None,
            runtime: Arc::new(SetClock(now.clone())),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    worker.chrome = visible_chrome();
    worker.display_rate_hz = 60;
    worker.set_view(view, geom).unwrap();
    worker.presenter.set_backdrop(&worker.renderer, &panel, Default::default(), false);

    let held_a = {
        while !worker.renderer.showing_drawing() {
            if worker.renderer.can_submit() {
                let _ = worker.renderer.submit_when_ready(solid_packet(&doc_a, view, extent), None);
            }
            worker.renderer.wait_idle().unwrap();
        }
        let mut seed_presenter = layer_render_wgpu::ViewportPresenter::for_surface(
            &worker.renderer,
            worker.config.format,
            worker.view_color.surface(),
        )
        .unwrap();
        pollster::block_on(seed_presenter.prepare(&worker.renderer)).unwrap();
        let surf2 = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("held-a-same-dev"),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: worker.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target2 = surf2.create_view(&Default::default());
        seed_presenter.present(&worker.renderer, &target2, view, [0., 0., 0., 1.]).unwrap();
        seed_presenter.capture_held(worker.renderer.device(), worker.renderer.queue()).unwrap()
    };
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut submitted_b = false;
    while !submitted_b || !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit()
            && matches!(
                worker.renderer.submit_when_ready(solid_packet(&doc_b, view, extent), None),
                std::task::Poll::Ready(Ok(_))
            )
        {
            submitted_b = true;
        }
        worker.renderer.wait_idle().unwrap();
    }
    worker.renderer.wait_idle().unwrap();
    worker.presenter.adopt_held(Some(held_a.with_crossfade_distinct(true)));
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(worker.presenter.tab_switch_fading());
    assert!(!worker.presenter.backdrop_settling(), "fade invalidation must not mark glass as camera-moving");

    let mut guard = 0usize;
    while let Some(next_ns) = worker.revisit(worker.stamp(), false) {
        now.store(next_ns, Ordering::Release);
        worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
        assert!(presented_rx.try_recv().is_ok());
        guard += 1;
        assert!(guard < 40, "fade with glass panel must finish cleanly");
    }
    assert!(!worker.presenter.tab_switch_fading(), "fade must finish");
    assert!(!worker.presenter.backdrop_settling(), "pure B must not owe a glass settle pass");
    assert!(!worker.pending_present, "pure B must clear pending_present");
    assert!(!worker.chrome_unshown() && !worker.chrome.changed());

    worker.presented_at = Some(web_time::Instant::now() - Duration::from_secs(1));
    let stamp = worker.stamp();
    assert_eq!(worker.revisit(stamp, false), None, "pure B with glass panel must have no settle deadline");
    let idle_facts = WorkerFacts {
        work: worker.fade_tick_due_at(stamp.ns, false),
        submission: false,
        head: Head::Absent,
        visible: true,
        presenting: false,
        polls: [None, worker.revisit(stamp, false)],
    };
    assert_eq!(
        layer_render_wgpu::classify(&DemandState::worker(stamp.ns, Outlook::default(), idle_facts)),
        Demand::Idle,
        "worker must go idle after pure B with glass panel"
    );
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_err(), "pure B must not be presented a second time");

    let panned = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 4., 0.] };
    worker.set_view(panned, geom).unwrap();
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(worker.presenter.backdrop_settling(), "camera pan must still request glass settle");
    worker.presented_at = Some(web_time::Instant::now() - Duration::from_secs(1));
    let blocked_stamp = worker.stamp();
    assert_eq!(
        worker.revisit(blocked_stamp, true),
        None,
        "expired glass settle deadline must be suppressed while a pending frame is blocked"
    );
    let blocked_facts = WorkerFacts {
        work: false,
        submission: false,
        head: Head::Held(Input::Decode),
        visible: true,
        presenting: false,
        polls: [None, worker.revisit(blocked_stamp, true)],
    };
    assert_eq!(
        layer_render_wgpu::classify(&DemandState::worker(blocked_stamp.ns, Outlook::default(), blocked_facts)),
        Demand::Blocked(Input::Decode),
        "decode-blocked pending frame with expired glass settle must park Blocked, not spin Runnable"
    );
}

#[test]
fn invalidated_live_preview_excludes_expired_fade_tick_until_replacement_commits_rasters() {
    use layer_render_wgpu::{Demand, DemandState, Head, Outlook, WorkerFacts};

    let extent = [128u32, 128];
    let doc_a = solid_paint_doc(extent, [220, 32, 32, 255]);
    let doc_b = solid_paint_doc(extent, [32, 80, 220, 255]);
    let color = doc_a.composition().color;
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 1, position: [0, 0], scale: OutputScale::new(1.0), corner_radius: 0.0 };
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);

    let now = Arc::new(AtomicU64::new(1_000_000_000));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let (owner, _commands, _chrome, _reply) = channels(color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: None,
            runtime: Arc::new(SetClock(now.clone())),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    worker.chrome = visible_chrome();
    worker.display_rate_hz = 60;
    worker.set_view(view, geom).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() {
            let _ = worker.renderer.submit_when_ready(solid_packet(&doc_a, view, extent), None);
        }
        worker.renderer.wait_idle().unwrap();
    }
    let mut seed_presenter = layer_render_wgpu::ViewportPresenter::for_surface(
        &worker.renderer,
        worker.config.format,
        worker.view_color.surface(),
    )
    .unwrap();
    pollster::block_on(seed_presenter.prepare(&worker.renderer)).unwrap();
    let surf = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("held-a-live-preview"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: worker.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target = surf.create_view(&Default::default());
    seed_presenter.present(&worker.renderer, &target, view, [0., 0., 0., 1.]).unwrap();
    let held_a = seed_presenter.capture_held(worker.renderer.device(), worker.renderer.queue()).unwrap();
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut submitted_b = false;
    while !submitted_b || !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit()
            && matches!(
                worker.renderer.submit_when_ready(solid_packet(&doc_b, view, extent), None),
                std::task::Poll::Ready(Ok(_))
            )
        {
            submitted_b = true;
        }
        worker.renderer.wait_idle().unwrap();
    }
    worker.renderer.wait_idle().unwrap();
    worker.presenter.adopt_held(Some(held_a.with_crossfade_distinct(true)));
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok());
    assert!(worker.presenter.tab_switch_fading());

    worker.rendered_live_preview = Some(layer_core::StrokeId(9));
    report.invalidated_live_attempt.store(9, Ordering::Release);
    now.fetch_add(50_000_000, Ordering::AcqRel);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_err(), "invalidated live preview must not present");

    let stamp = worker.stamp();
    assert!(!worker.fade_tick_due_at(stamp.ns, false), "invalidated live preview must exclude expired fade tick");
    assert_eq!(worker.revisit(stamp, false), None, "invalidated live preview must not schedule fade revisit");
    let facts = WorkerFacts {
        work: worker.fade_tick_due_at(stamp.ns, false),
        submission: false,
        head: Head::Absent,
        visible: true,
        presenting: worker.pending_present,
        polls: [None, worker.revisit(stamp, false)],
    };
    assert_eq!(
        layer_render_wgpu::classify(&DemandState::worker(stamp.ns, Outlook::default(), facts)),
        Demand::Idle,
        "worker must go idle while invalidated live preview awaits replacement"
    );

    worker.rendered_live_preview = None;
    assert!(worker.fade_tick_due_at(stamp.ns, false), "fade scheduling must resume once replacement commits rasters");
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "resumed fade must present after replacement commits");
}

#[test]
fn chrome_only_presents_do_not_consume_ipad_ink_presentation_slots() {
    static TEST_CLOCK_NS: AtomicU64 = AtomicU64::new(1_000_000_000);
    fn fixed_now_ns() -> u64 { TEST_CLOCK_NS.load(Ordering::Acquire) }

    struct FeedbackSurface {
        inner: Box<dyn CanvasSurface>,
        feedbacks: Arc<std::sync::Mutex<VecDeque<FrameFeedback>>>,
    }
    impl CanvasSurface for FeedbackSurface {
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { self.inner.compositor_gpu() }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { self.inner.target() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { self.inner.describe_hdr() }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { self.inner.compositor_describes_wide_color() }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { self.inner.describe_sdr() }
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { self.inner.offscreen_format() }
        fn on_offscreen_frame(&mut self, d: &wgpu::Device, q: &wgpu::Queue, t: &wgpu::Texture, e: [u32; 2]) { self.inner.on_offscreen_frame(d, q, t, e); }
        fn on_offscreen_present(&mut self, e: [u32; 2]) { self.inner.on_offscreen_present(e); }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { self.inner.screen_color() }
        fn feedback_pending(&self) -> bool { self.inner.feedback_pending() }
        fn watching_display(&self) -> bool { self.inner.watching_display() }
        fn set_clock(&mut self, c: Arc<FrameClock>) { self.inner.set_clock(c); }
        fn has_viewport(&self) -> bool { self.inner.has_viewport() }
        fn geometry(&mut self, g: Geometry) -> bool { self.inner.geometry(g) }
        fn dispatch(&mut self) -> Result<(), String> { self.inner.dispatch() }
        fn synchronize(&mut self) -> Result<(), String> { self.inner.synchronize() }
        fn initial_commit(&self) { self.inner.initial_commit(); }
        fn take_initial_commit(&mut self) -> bool { self.inner.take_initial_commit() }
        fn launch_frame(&self, c: Arc<LaunchCompletion>) { self.inner.launch_frame(c); }
        fn feedback(&mut self, _: u64, frame: FrameFeedback) { self.feedbacks.lock().unwrap().push_back(frame); }
        fn set_viewport_crop(&mut self, e: [u32; 2], s: OutputScale) { self.inner.set_viewport_crop(e, s); }
    }
    struct FeedbackParent {
        inner: QuietParent,
        feedbacks: Arc<std::sync::Mutex<VecDeque<FrameFeedback>>>,
    }
    impl CanvasParent for FeedbackParent {
        fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(FeedbackSurface {
                inner: self.inner.create_surface(clock)?,
                feedbacks: self.feedbacks.clone(),
            }))
        }
    }

    let period: u64 = 8_333_333;
    let mut now: u64 = 1_000_000_000;
    TEST_CLOCK_NS.store(now, Ordering::Release);

    let color = layer_core::color::DocumentColor::default();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [64u32, 64];
    let mut doc = layer_core::Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    doc.set_paper_color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.12, 0.47, 0.86, 1.0]).unwrap());
    let repaint = |base: &layer_core::Document, rgb: [f32; 3]| {
        let mut next = base.clone();
        next.set_paper_color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [rgb[0], rgb[1], rgb[2], 1.0]).unwrap());
        next.revision += 1;
        next
    };
    let doc_a = repaint(&doc, [0.86, 0.16, 0.16]);
    let doc_b = repaint(&doc_a, [0.16, 0.78, 0.31]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };

    let feedbacks = Arc::new(std::sync::Mutex::new(VecDeque::new()));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = FeedbackParent {
        inner: QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default()),
        feedbacks: feedbacks.clone(),
    };
    let platform = CanvasPlatform {
        ink: InkPresentation::RetainedOnArrival,
        monotonic_ns: fixed_now_ns,
        ..CanvasPlatform::test()
    };
    let chrome = Arc::new(PublishedLayer::default());
    let (mut owner, commands, _chrome_rx, _reply) =
        RenderWorker::channels(platform, color, Arc::new(NoopWake), test_waker());
    let clock = owner.clock.clone();
    let report = owner.report.clone();
    let runtime_now = Arc::new(AtomicU64::new(now));
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform,
            parent: Box::new(parent),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(SetClock(runtime_now.clone())),
        },
        Arc::new(NoopWake),
        clock.clone(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    let chrome_tex = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("ipad-chrome-slot-test"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE,
        view_formats: &[],
    });
    chrome.publish(&chrome_tex, 0);
    worker.chrome = visible_chrome();
    worker.set_view(view, geom).unwrap();
    owner.geometry = Some(geom);
    owner.initialized = true;
    owner.startup.canvas_ready = true;
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut timing = crate::timing::Timing::new(worker.renderer.device(), Some(Arc::default()), platform);

    let advance_tick = |now: &mut u64| {
        *now += period;
        TEST_CLOCK_NS.store(*now, Ordering::Release);
        runtime_now.store(*now, Ordering::Release);
        clock.tick(*now + period, *now + period, period);
    };

    let deliver_frame = |owner: &mut RenderWorker, worker: &mut Worker, scene_doc: &layer_core::Document, timing: &mut crate::timing::Timing| {
        owner.submit(solid_packet(scene_doc, view, extent)).unwrap();
        let mut frame = loop {
            match commands.try_recv() {
                Ok(Command::Frame(frame, presentation)) => {
                    if let Some(presentation) = presentation {
                        worker.pending_presentation = Some(presentation);
                    }
                    break frame;
                }
                Ok(Command::Wake) => (),
                _ => panic!("expected a Frame without standalone overlay commands"),
            }
        };
        let _ = worker.draw(&mut frame, 0, &report, timing).unwrap();
        worker.release_frames(&report, &owner.in_flight, 1);
        wait_for_slots(owner, worker);
    };

    clock.tick(now + period, now + period, period);
    while !worker.renderer.showing_drawing() || !worker.presenter.pipelines_ready(&worker.renderer) {
        deliver_frame(&mut owner, &mut worker, &doc, &mut timing);
    }
    worker.flush_present(false, &report, &owner.in_flight).unwrap();
    while presented_rx.try_recv().is_ok() {}
    while let Some(fb) = feedbacks.lock().unwrap().pop_front() {
        clock.reported(now + period, now + period, period, &fb);
    }
    assert_eq!(worker.presented_view, Some(view));

    worker.last_canvas_draw = Some(web_time::Instant::now() - Duration::from_millis(50));
    let mut glass_queue: VecDeque<(u64, FrameFeedback)> = VecDeque::new();
    for step in 1..=12u64 {
        advance_tick(&mut now);
        chrome.publish(&chrome_tex, 0);
        worker.flush_present(false, &report, &owner.in_flight).unwrap();
        assert!(presented_rx.try_recv().is_ok(), "step {step}: chrome frame must present");
        let fb = feedbacks.lock().unwrap().pop_back().expect("chrome feedback");
        assert_eq!(fb.presentation, 0, "step {step}: chrome-only present must not acquire an ink presentation slot");
        glass_queue.push_back((now + 2 * period, fb));
        while glass_queue.front().is_some_and(|&(glass, _)| glass <= now) {
            let (glass, done) = glass_queue.pop_front().unwrap();
            clock.reported(glass, glass, period, &done);
        }
        assert!(
            owner.admits(),
            "step {step}: chrome-only presents must not block VsyncOnArrival canvas admission (glass queue len={})",
            glass_queue.len(),
        );
    }
    for (glass, done) in glass_queue.drain(..) {
        clock.reported(glass, glass, period, &done);
    }

    advance_tick(&mut now);
    assert!(owner.admits());
    deliver_frame(&mut owner, &mut worker, &doc_a, &mut timing);
    assert!(presented_rx.try_recv().is_ok());
    let fb_a = feedbacks.lock().unwrap().pop_back().expect("canvas frame A feedback");
    assert_ne!(fb_a.presentation, 0, "stationary canvas frame A must track ink presentation");

    advance_tick(&mut now);
    assert!(owner.admits(), "one waiting canvas frame must still admit the next");
    owner.geometry = Some(Geometry { epoch: 2, ..geom });
    deliver_frame(&mut owner, &mut worker, &doc_b, &mut timing);
    assert!(presented_rx.try_recv().is_err(), "stationary B must wait for chrome matching geometry epoch 2");
    assert!(feedbacks.lock().unwrap().is_empty(), "parked B must not emit feedback before matching chrome");
    assert!(!worker.pending_present, "ComposedPresent::Wait must park pending_present");

    chrome.publish(&chrome_tex, 2);
    worker.flush_present(false, &report, &owner.in_flight).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "matching chrome epoch 2 must present parked B immediately");
    let fb_b = feedbacks.lock().unwrap().pop_back().expect("canvas frame B feedback");
    assert_ne!(fb_b.presentation, 0, "parked stationary canvas frame B must keep its ink presentation slot");

    advance_tick(&mut now);
    assert!(!owner.admits(), "two waiting canvas frames (A and matched B) must hold C until A hits glass");
    clock.reported(now, now, period, &fb_a);
    assert!(owner.admits(), "resolving A must admit C");
    clock.reported(now + period, now + period, period, &fb_b);

    worker.last_canvas_draw = Some(web_time::Instant::now() - Duration::from_millis(50));
    advance_tick(&mut now);
    chrome.publish(&chrome_tex, 2);
    worker.flush_present(false, &report, &owner.in_flight).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "chrome-only repeat after B must present");
    let fb_repeat = feedbacks.lock().unwrap().pop_back().expect("chrome repeat feedback");
    assert_eq!(fb_repeat.presentation, 0, "chrome-only repeat after B handoff must have presentation id 0");
}

#[test]
fn a_drawing_nobody_sees_sends_no_more_frames_than_its_slots_until_the_gpu_finishes_them() {
    let extent = [1024u32, 1024];
    let doc = solid_paint_doc(extent, [30, 120, 220, 255]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    let platform = CanvasPlatform::test();
    let (presented_tx, _presented_rx) = mpsc::channel();
    let (mut owner, commands, _chrome_rx, _reply) = channels(doc.composition().color);
    let report = owner.report.clone();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform,
            parent: Box::new(QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default())),
            transition: None,
            chrome: None,
            runtime: Arc::new(crate::platform::test_now_ns as fn() -> u64),
        },
        Arc::new(NoopWake),
        owner.clock.clone(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: report.clone(), ..WorkerSlots::default() },
        doc.composition().color,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    ))
    .unwrap();
    worker.chrome = visible_chrome();
    worker.set_view(view, geom).unwrap();
    owner.geometry = Some(geom);
    owner.initialized = true;
    owner.startup.canvas_ready = true;
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut timing = crate::timing::Timing::new(worker.renderer.device(), Some(Arc::default()), platform);
    let finished = Arc::new(AtomicUsize::new(0));
    let mut sent = 0;
    let mut send = |owner: &mut RenderWorker, worker: &mut Worker, packet: FramePacket<'_>| {
        owner.submit(packet).unwrap();
        let mut frame = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|command| match command {
            Command::Frame(frame, _) => Some(frame),
            _ => None,
        }).unwrap();
        worker.draw(&mut frame, 0, &report, &mut timing).unwrap();
        let done = finished.clone();
        worker.renderer.on_gpu_done(move || { done.fetch_add(1, Ordering::AcqRel); });
        worker.release_frames(&report, &owner.in_flight, 1);
        sent += 1;
        sent - finished.load(Ordering::Acquire)
    };

    let paper = layer_core::SceneScope::Members(doc.scene().constant_backdrop().into());
    let unshown = FramePacket { scene: doc.scene().with_scope(&paper), ..solid_packet(&doc, view, extent) };
    for frame in 0..200 {
        if !owner.admits() { wait_for_slots(&owner, &mut worker); }
        let panned = ViewState { document_to_surface: [1., 0., 0., 1., -(frame as f32), 0.], ..view };
        let unfinished = send(&mut owner, &mut worker, FramePacket { view: panned, ..unshown });
        assert!(unfinished <= platform.frames_in_flight, "frame {frame}: {unfinished} frames that never reach the screen piled up on the GPU");
    }
    assert!(!worker.renderer.showing_drawing());
    wait_for_slots(&owner, &mut worker);

    let shown = FramePacket { reset_layers: false, ..solid_packet(&doc, view, extent) };
    while !worker.owns_active_surface() {
        send(&mut owner, &mut worker, shown);
        wait_for_slots(&owner, &mut worker);
    }
    send(&mut owner, &mut worker, shown);
    assert_eq!(owner.in_flight.load(Ordering::Acquire), 0, "once the drawing is on screen, a sent frame frees its slot at once");

    for (hidden, release_after_gpu) in [(true, false), (false, true)] {
        (worker.hidden, worker.platform.release_after_gpu) = (hidden, release_after_gpu);
        let earlier_work = occupy_gpu(&worker.renderer);
        send(&mut owner, &mut worker, shown);
        while owner.in_flight.load(Ordering::Acquire) != 0 { std::thread::sleep(Duration::from_millis(1)); }
        let finished = worker.renderer.device().poll(wgpu::PollType::Wait { submission_index: Some(earlier_work), timeout: Some(Duration::ZERO) });
        assert!(finished.is_ok(), "only the GPU can free the slot of a frame that no display holds back (hidden {hidden}): {finished:?}");
    }
}

fn occupy_gpu(renderer: &WgpuRasterizer) -> wgpu::SubmissionIndex {
    let [from, to] = [(); 2].map(|()| renderer.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("busy GPU"), size: 64 << 20, usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    }));
    let mut encoder = renderer.device().create_command_encoder(&Default::default());
    for _ in 0..400 { encoder.copy_buffer_to_buffer(&from, 0, &to, 0, from.size()); }
    renderer.queue().submit([encoder.finish()])
}

#[test]
fn ui_redraws_over_the_canvas_leave_the_front_buffer_until_the_screen_is_still() {
    let (fifo, shared) = (wgpu::PresentMode::Fifo, wgpu::PresentMode::SharedDemandRefresh);
    let extent = [64u32, 64];
    let doc = solid_paint_doc(extent, [30, 120, 220, 255]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    let (presented_tx, presented_rx) = mpsc::channel();
    let chrome = Arc::new(PublishedLayer::default());
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default())),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(SetClock(Arc::new(AtomicU64::new(1_000_000_000)))),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots::default(),
        doc.composition().color,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    ))
    .unwrap();
    worker.presentation = SurfacePresentation::new(fifo, worker.config.usage, true);
    let texture = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("front-buffer-chrome-test"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COMPOSED_FORMAT,
        usage: COMPOSED_USAGE,
        view_formats: &[],
    });
    chrome.publish(&texture, 0);
    worker.chrome = visible_chrome();
    worker.set_view(view, geom).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() {
            let _ = worker.renderer.submit_when_ready(solid_packet(&doc, view, extent), None);
        }
        worker.renderer.wait_idle().unwrap();
    }
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    let report = FrameReport::default();
    let ago = |ms| web_time::Instant::now() - Duration::from_millis(ms);
    let flush = |worker: &mut Worker| {
        worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
        assert!(presented_rx.try_recv().is_ok(), "a due frame must present");
        worker.config.present_mode
    };
    worker.pending_present = true;
    assert_eq!(flush(&mut worker), fifo);

    worker.presented_at = Some(ago(1_000));
    assert_eq!(flush(&mut worker), shared, "the still canvas waits for the pen front-buffered");

    for redraw in ["hover", "tooltip", "drawer"] {
        chrome.publish(&texture, 0);
        assert_eq!(flush(&mut worker), fifo, "a {redraw} redraw must not land in the image the display is reading");
    }
    worker.presented_at = Some(ago(1_000));
    assert_eq!(flush(&mut worker), shared, "the front buffer returns once the UI is still");

    worker.presentation.request_ink(web_time::Instant::now());
    chrome.publish(&texture, 0);
    assert_eq!(flush(&mut worker), shared, "a UI change during a stroke must not swap the surface under the pen");

    let mut redraw_after = |ink_ms, over_canvas: bool| {
        worker.presentation.request_ink(ago(ink_ms));
        worker.cursor = over_canvas.then_some(CursorSegment { from: [8., 8.], to: [24., 24.], distance: 0., marker: 1., scale: 1. }).into_iter().collect();
        chrome.publish(&texture, 0);
        flush(&mut worker)
    };
    assert_eq!(redraw_after(500, true), shared, "a thumbnail refresh between strokes keeps the surface ready for the pen");
    assert_eq!(redraw_after(500, false), fifo, "the UI leaves the front buffer as soon as the brush leaves the canvas");
    assert_eq!(redraw_after(2_000, true), fifo, "the UI leaves the front buffer once the sketching stops");
}

#[test]
fn a_color_change_keeps_the_front_buffer_receiving_only_finished_frames() {
    let (mut worker, _preparation) = bound_worker(Default::default());
    let (mut owner, commands, _chrome, _reply) = channels(Default::default());
    worker.config.present_mode = wgpu::PresentMode::SharedDemandRefresh;
    worker.configure_surface();
    assert!(worker.presenter.retains_target());

    let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let view = ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    owner.prepare_color(document, EvaluationContext::default(), layer_core::BrushSnapshot::default(), view).unwrap();
    let Ok(Command::PrepareColor(request)) = commands.try_recv() else { panic!("the owner sends its color request") };
    worker.prepare_color(*request, false);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while worker.prepared_color.is_none() {
        assert!(std::time::Instant::now() < deadline, "the color candidate never finished preparing");
        worker.advance_color();
        std::thread::sleep(Duration::from_millis(1));
    }
    worker.adopt_color(1, false).unwrap();
    assert!(worker.surface_configured && worker.presenter.retains_target(), "the new presenter draws to the surface that is already on the display");
}

#[test]
fn tab_switch_holds_incoming_navigator_publication_until_canvas_handoff_presents() {
    let extent = [128u32, 128];
    let doc_b = solid_paint_doc(extent, [32, 80, 220, 255]);
    let color = doc_b.composition().color;
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = Geometry { epoch: 1, position: [0, 0], scale: OutputScale::new(1.0), corner_radius: 0.0 };
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);

    let now = Arc::new(AtomicU64::new(1_000_000_000));
    let (presented_tx, presented_rx) = mpsc::channel();
    let parent = QuietParent(presented_tx, Arc::default(), Arc::default(), false, Arc::default(), Arc::default());
    let (owner, _commands, _chrome, _reply) = channels(color);
    let report = owner.report.clone();
    let nav_slot: NavigatorSlot = Arc::default();
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(parent),
            transition: None,
            chrome: None,
            runtime: Arc::new(SetClock(now)),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { navigator: nav_slot.clone(), report: report.clone(), ..WorkerSlots::default() },
        color,
        &localization,
    ))
    .unwrap();
    worker.chrome = visible_chrome();
    worker.display_rate_hz = 60;
    worker.awaiting_switch_handoff = true;
    worker.set_view(view, geom).unwrap();
    worker.navigator.target = Some(NavigatorTarget {
        generation: 7,
        extent: [64, 64],
        placement: layer_render_wgpu::OverviewPlacement {
            bounds: [0.0, 0.0, 64.0, 64.0],
            clip: None,
            work_area: [[0.0, 0.0], [64.0, 0.0], [64.0, 64.0], [0.0, 64.0]],
            outline_linear: [1.0, 1.0, 1.0],
            scale: 1.0,
            opacity: 1.0,
        },
    });
    worker.sync_navigator_visibility();
    pollster::block_on(worker.presenter.prepare(&worker.renderer)).unwrap();
    let deadline = web_time::Instant::now() + Duration::from_secs(10);
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        assert!(web_time::Instant::now() < deadline, "timed out preparing main presenter chrome");
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut submitted = false;
    while !submitted || !worker.renderer.showing_drawing() || !worker.renderer.showing_navigator() {
        assert!(web_time::Instant::now() < deadline, "timed out waiting for B drawing and navigator");
        if worker.renderer.can_submit()
            && matches!(
                worker.renderer.submit_when_ready(solid_packet(&doc_b, view, extent), None),
                std::task::Poll::Ready(Ok(_))
            )
        {
            submitted = true;
        }
        worker.renderer.wait_idle().unwrap();
    }
    assert!(worker.renderer.showing_navigator());
    loop {
        worker.present_navigator().unwrap();
        if nav_slot.lock().unwrap().is_some()
            || worker.navigator.presenter.as_ref().is_some_and(|p| p.pipelines_ready(&worker.renderer))
        {
            break;
        }
        assert!(web_time::Instant::now() < deadline, "timed out preparing Navigator overview presenter");
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.present_navigator().unwrap();
    assert!(
        nav_slot.lock().unwrap().is_none(),
        "incoming worker must not publish B's Navigator overview before B's canvas handoff presents"
    );

    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert!(presented_rx.try_recv().is_ok(), "canvas handoff must present B's first frame");
    let published = nav_slot
        .lock()
        .unwrap()
        .clone()
        .expect("Navigator overview must publish as soon as B's canvas handoff presents");
    assert_eq!(published.generation, 7, "published Navigator must carry its target generation");
    assert_eq!(published.document_extent, extent, "published Navigator must carry its rendered document extent");
}

#[test]
fn stale_startup_reply_is_ignored_and_presenter_replacement_bumps_generation() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    let (mut worker, _commands, _chrome, replies) = channels(document.composition().color);
    worker.prepare_startup(document.clone(), brush.clone(), false).unwrap();
    let gen1 = worker.startup_generation;
    worker.prepare_startup(document, brush, false).unwrap();
    let gen2 = worker.startup_generation;
    assert_ne!(gen1, gen2);
    replies.send(Reply::Startup(gen1, layer_render_wgpu::StartupProgress::COMPLETE)).unwrap();
    worker.ready().unwrap();
    assert!(!worker.startup.canvas_ready && !worker.startup.brush_ready);
    replies.send(Reply::Startup(gen2, layer_render_wgpu::StartupProgress { canvas_ready: true, brush_ready: false, ..Default::default() })).unwrap();
    worker.ready().unwrap();
    assert!(worker.startup.canvas_ready && !worker.startup.brush_ready);

    struct DummyWaker;
    impl ctk_loop::LoopWaker for DummyWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
    let (detached_worker, detached) = RenderWorker::detached(Default::default(), Arc::new(NoopWake), Arc::new(DummyWaker));
    let g0 = detached_worker.presenter_generation();
    detached.set_glass_ready(true);
    detached.replace_presenter();
    assert_eq!(detached_worker.presenter_generation(), g0 + 1);
    assert!(detached_worker.glass_ready());
}

#[test]
fn live_colors_proxy_requests_once_per_brush_and_receives_progress() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let paintbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    let airbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Airbrush);
    struct DummyWaker;
    impl ctk_loop::LoopWaker for DummyWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
    let (mut worker, mut detached) = RenderWorker::detached(document.composition().color, Arc::new(NoopWake), Arc::new(DummyWaker));
    worker.prepare_startup(document.clone(), paintbrush.clone(), false).unwrap();
    detached.handle_commands();
    let gen1 = worker.startup_generation;
    detached.report_startup(layer_render_wgpu::StartupProgress {
        canvas_ready: true,
        brush_ready: true,
        live_colors_ready: false,
        complete: true,
        ..Default::default()
    });
    worker.ready().unwrap();
    assert!(!worker.live_colors_ready());
    assert!(!worker.live_colors_ready());
    assert!(!worker.live_colors_ready());
    detached.handle_commands();
    assert_eq!(detached.take_live_colors_requests(), vec![gen1]);

    detached.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
    worker.ready().unwrap();
    assert!(worker.live_colors_ready());
    detached.handle_commands();
    assert!(detached.take_live_colors_requests().is_empty());

    worker.prepare_startup(document.clone(), airbrush, false).unwrap();
    detached.handle_commands();
    let gen2 = worker.startup_generation;
    assert_ne!(gen1, gen2);
    assert!(!worker.live_colors_ready());
    assert!(!worker.live_colors_ready());
    detached.handle_commands();
    assert_eq!(detached.take_live_colors_requests(), vec![gen2]);
    detached.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
    worker.ready().unwrap();
    assert!(worker.live_colors_ready());

    let mut harness = QuietWorker::start([128, 128], false);
    harness.worker.shader_idle(false, false);
    harness.worker.prepare_startup(document, paintbrush, false).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !harness.worker.startup.brush_ready {
        assert!(std::time::Instant::now() < deadline, "worker brush readiness timed out");
        harness.worker.ready().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    harness.worker.live_colors_ready();
    while !harness.worker.startup.live_colors_ready {
        assert!(std::time::Instant::now() < deadline, "live colors promotion timed out");
        harness.worker.ready().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(harness.worker.live_colors_ready());
    harness.stop();
}

#[test]
fn live_snap_stroke_runs_from_pen_down_to_committed_selection_with_answers_during_stroke() {
    let extent = [256u32, 192];
    let mut harness = QuietWorker::start(extent, false);
    assert!(harness.worker.snap_selection_available(extent));
    assert!(!harness.worker.object_weights_loaded());
    harness.worker.load_object_weights(Arc::from(&b"not a network"[..])).unwrap();
    assert!(harness.worker.object_weights_loaded());

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut failed = false;
    while std::time::Instant::now() < deadline {
        if harness.worker.take_object_weights_failure() {
            failed = true;
            break;
        }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(50));
    }
    assert!(failed, "invalid selection model bytes must wake UI and report failure");
    assert!(!harness.worker.object_weights_loaded(), "failed load must reset object_weights_loaded");
    assert!(!harness.worker.take_object_weights_failure(), "failure flag clears once taken");

    let mut document = harness.document;
    let SourceTarget::Paint(handle) = document.working.target.unwrap() else { unreachable!() };
    document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let d = (x as f32 - 96.0).hypot(y as f32 - 96.0);
            if d <= 44.0 { [215, 110, 62, 255] } else { [36, 56, 92, 255] }
        }).into(),
    ));

    let weights = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/selection.bin"),
    )
    .unwrap();
    let mut session = layer_ui::UiSession::new(harness.worker, document, extent, layer_ui::Platform::Gtk).unwrap();
    session.renderer_mut().load_object_weights(weights.into()).unwrap();
    for command in [
        layer_ui::CommandId::SelectionBrush,
        layer_ui::CommandId::SelectionSnap,
        layer_ui::CommandId::ActualPixels,
    ] {
        session.dispatch(layer_ui::UiAction::Invoke { command }).unwrap();
    }
    let mut tick = 1u64;
    let pump = |session: &mut layer_ui::UiSession<RenderWorker>, woke: &mpsc::Receiver<()>, tick: &mut u64| {
        *tick += 1;
        let ns = *tick * 16_000_000;
        let _ = session.frame(ns, ns).unwrap();
        let _ = woke.recv_timeout(Duration::from_millis(20));
    };
    let doc_snap = session.engine().document().clone();
    let brush_snap = session.engine().brush().clone();
    session.renderer_mut().prepare_startup(doc_snap, brush_snap, false).unwrap();
    let settle_deadline = std::time::Instant::now() + Duration::from_secs(30);
    pump(&mut session, &harness.woke_rx, &mut tick);
    while !session.renderer_mut().showing_drawing()
        || !session.engine().backend().paint_ready(session.engine().document(), session.engine().brush(), false)
    {
        assert!(std::time::Instant::now() < settle_deadline, "initial canvas frame never presented");
        pump(&mut session, &harness.woke_rx, &mut tick);
    }

    let pen = |session: &mut layer_ui::UiSession<RenderWorker>, seq: u64, phase: layer_engine::PenPhase, pos: [f32; 2]| {
        let m = session.state().camera.document_to_surface();
        let sp = layer_core::Point { x: m[0] * pos[0] + m[2] * pos[1] + m[4], y: m[1] * pos[0] + m[3] * pos[1] + m[5] };
        session.pen(layer_engine::PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: seq * 16_000_000,
            view_revision: session.state().camera.revision,
            surface_position: sp,
            pressure: 1.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
    };

    pen(&mut session, 1, layer_engine::PenPhase::Down, [84.0, 96.0]);
    pen(&mut session, 2, layer_engine::PenPhase::Move, [96.0, 96.0]);
    pump(&mut session, &harness.woke_rx, &mut tick);
    let first_look_id = session.renderer_mut().look_request_id.expect("first look requested while pen is down");

    let live_deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut moved_again = false;
    let mut second_look_id = None;
    while std::time::Instant::now() < live_deadline {
        pump(&mut session, &harness.woke_rx, &mut tick);
        if !moved_again && session.renderer_mut().looks.is_empty() && session.renderer_mut().snap_loading_progress().is_none() {
            pen(&mut session, 3, layer_engine::PenPhase::Move, [108.0, 96.0]);
            moved_again = true;
            pump(&mut session, &harness.woke_rx, &mut tick);
        }
        if let Some(id) = session.renderer_mut().look_request_id && id != first_look_id {
            second_look_id = Some(id);
            break;
        }
    }
    assert!(
        second_look_id.is_some(),
        "first look must finish and trigger a follow-up look while the pen is still down"
    );
    assert!(session.engine().document().working.selection.is_none(), "not yet committed while pen is down");

    pen(&mut session, 4, layer_engine::PenPhase::Up, [108.0, 96.0]);
    let commit_deadline = std::time::Instant::now() + Duration::from_secs(60);
    while session.engine().document().working.selection.is_none()
        || session.stroke_lifecycle() != layer_ui::StrokeLifecycle::Idle
    {
        assert!(std::time::Instant::now() < commit_deadline, "snap stroke never committed after lift");
        pump(&mut session, &harness.woke_rx, &mut tick);
    }

    let sel = session.engine().document().working.selection.clone().expect("committed selection");
    assert_eq!(session.engine().undo_len(), 1, "one undo step");
    assert_eq!(session.renderer_mut().snap_loading_progress(), None);
    assert!(sel.coverage_at(layer_core::Point { x: 96.5, y: 96.5 }) > 0.9, "center of disc selected");
    assert!(sel.coverage_at(layer_core::Point { x: 10.5, y: 10.5 }) < 0.1, "background top-left excluded");
    assert!(sel.coverage_at(layer_core::Point { x: 240.5, y: 180.5 }) < 0.1, "background bottom-right excluded");
    let (mut inter, mut union) = (0usize, 0usize);
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let got = sel.coverage_at(layer_core::Point { x: x as f32 + 0.5, y: y as f32 + 0.5 }) > 0.5;
            let want = (x as f32 - 96.0).hypot(y as f32 - 96.0) <= 44.0;
            if got && want { inter += 1; }
            if got || want { union += 1; }
        }
    }
    let iou = inter as f64 / union.max(1) as f64;
    let retirement = session.renderer_mut().stop();
    let stop_until = std::time::Instant::now() + Duration::from_secs(5);
    while !retirement.is_complete() && std::time::Instant::now() < stop_until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(iou > 0.85, "committed selection IoU {iou:.4} against synthetic disc too low");
}

#[test]
fn selection_paint_settle_advances_on_worker_without_per_step_session_polls() {
    let extent = [2048u32, 2048];
    let harness = QuietWorker::start_with_viewport(extent, [256, 256], false, CanvasPlatform::test());
    let mut document = harness.document;
    let SourceTarget::Paint(handle) = document.working.target.unwrap() else { unreachable!() };
    document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let small = (x as f32 - 100.0).hypot(y as f32 - 100.0) <= 44.0;
            let large = (x as f32 - 1024.0).hypot(y as f32 - 1024.0) <= 320.0;
            if small || large { [220, 90, 55, 255] } else { [35, 55, 95, 255] }
        }).into(),
    ));
    let mut session = layer_ui::UiSession::new(harness.worker, document.clone(), [256, 256], layer_ui::Platform::Gtk).unwrap();
    let mut tick = 1u64;
    let settle_deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !session.renderer_mut().showing_drawing() {
        assert!(std::time::Instant::now() < settle_deadline, "initial canvas frame never presented");
        tick += 1;
        let ns = tick * 16_000_000;
        let _ = session.frame(ns, ns).unwrap();
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
    }

    let run_square = |session: &mut layer_ui::UiSession<RenderWorker>, id: u64, region: [u32; 4], center: [f32; 2], radius: f32| -> usize {
        let [rx, ry, rw, rh] = region;
        let side = if rw.max(rh) <= 256 { 256 } else { 384 };
        let [gw, gh] = layer_render::small_shape(rw, rh, side / 4);
        let mut cells = vec![0.0f32; (gw * gh) as usize];
        let mut marks = vec![0u8; (gw * gh) as usize];
        for cy in 0..gh {
            let py = ry as f32 + (cy as f32 + 0.5) * (rh as f32 / gh as f32);
            for cx in 0..gw {
                let px = rx as f32 + (cx as f32 + 0.5) * (rw as f32 / gw as f32);
                let d = (radius + 6.0) - (px - center[0]).hypot(py - center[1]);
                cells[(cy * gw + cx) as usize] = (d * 0.25).clamp(-6.0, 6.0);
                if (px - center[0]).hypot(py - center[1]) <= radius * 0.35 {
                    marks[(cy * gw + cx) as usize] = 1;
                }
            }
        }
        let mut style = layer_render::DabStyle::for_brush(
            session.engine().brush(),
            layer_core::StrokeTool::Brush,
        );
        style.execution = layer_core::BrushExecution::Dry;
        style.selection = None;
        let update = layer_render::SelectionPaint {
            id,
            before: Arc::new(layer_core::Selection::empty()),
            mode: layer_render::SelectionPaintMode::Add,
            opacity: 1.0,
            gray: 0.5,
            style,
            gradient: None,
            dabs: Vec::new(),
            enclosed: None,
            area: Some(Arc::new(layer_render::PaintArea {
                region,
                side,
                cells: Arc::from(cells),
                settle: Some(layer_render::PaintSettle {
                    source: layer_render::RegionSource::Scene {
                        snapshot: session.engine().document().snapshot(),
                        scope: layer_core::authored::SceneScope::All,
                    },
                    marks: Arc::from(marks),
                    antialias: true,
                }),
            })),
            finish: true,
            restart: false,
        };
        while harness.woke_rx.try_recv().is_ok() {}
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut polls = 0usize;
        let mut applied = false;
        let result = loop {
            polls += 1;
            if !applied {
                applied = session.renderer_mut().paint_selection(&update).unwrap();
            }
            if applied && let Some(res) = session.renderer_mut().take_selection_paint() {
                break res.unwrap();
            }
            assert!(std::time::Instant::now() < deadline, "square {region:?} settle timed out after {polls} polls");
            harness.woke_rx.recv_timeout(Duration::from_secs(5)).expect("worker never woke host for selection paint");
            while harness.woke_rx.try_recv().is_ok() {}
        };
        assert!(result.changed);
        assert!(
            layer_core::Selection::pixels(result.pixels)
                .coverage_at(layer_core::Point { x: center[0] + 0.5, y: center[1] + 0.5 })
                > 0.9
        );
        polls
    };

    let warm = run_square(&mut session, 900, [20, 20, 160, 160], [100.0, 100.0], 44.0);
    let polls_160 = run_square(&mut session, 901, [20, 20, 160, 160], [100.0, 100.0], 44.0);
    let polls_2048 = run_square(&mut session, 902, [0, 0, 2048, 2048], [1024.0, 1024.0], 320.0);
    eprintln!("session polls: warm={warm}, 160px={polls_160}, 2048px={polls_2048}");
    let retirement = session.renderer_mut().stop();
    let stop_until = std::time::Instant::now() + Duration::from_secs(5);
    while !retirement.is_complete() && std::time::Instant::now() < stop_until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(polls_160 <= 4, "160 px square needed {polls_160} session polls (expected <= 4)");
    assert!(polls_2048 <= 4, "2048 px square needed {polls_2048} session polls (expected <= 4)");
}

#[test]
fn outline_map_reply_demands_frame_work_and_session_holds_map_after_one_frame() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        256,
        256,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let (mut worker, commands, _chrome, reply) = channels(document.composition().color);
    let report = worker.report.clone();
    let in_flight = worker.in_flight.clone();
    worker.snapshot_gpu = Some(
        WgpuRasterizer::new_native_headless(document.composition().color)
            .unwrap()
            .snapshot_gpu(),
    );
    worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
    let mut session = layer_ui::UiSession::new(worker, document, [256, 256], layer_ui::Platform::Gtk).unwrap();
    let doc_snap = session.engine().document().clone();
    let brush_snap = session.engine().brush().clone();
    session.renderer_mut().prepare_startup(doc_snap, brush_snap, false).unwrap();
    session.renderer_mut().startup.brush_ready = true;

    for command in [layer_ui::CommandId::Lasso, layer_ui::CommandId::SelectionSnap, layer_ui::CommandId::ActualPixels] {
        session.dispatch(layer_ui::UiAction::Invoke { command }).unwrap();
    }
    session.frame(10_000_000, 10_000_000).unwrap();
    for _ in commands.try_iter() {}
    in_flight.store(0, Ordering::Release);
    report.settled.store(true, Ordering::Release);

    let wish = session.renderer_mut().outline_map_wish.clone().expect("lasso snap sets outline map wish");
    let generation = session.renderer_mut().outline_map_generation;
    assert_eq!(session.renderer_mut().next_frame(), FrameDemand::Wait);

    let map = layer_render::OutlineMap {
        source: wish.source,
        map: Arc::new(
            layer_render::EdgeMap::new(
                vec![180; 768 * 768],
                768,
                768,
                [wish.region[0] as f32, wish.region[1] as f32],
                [768. / wish.region[2] as f32, 768. / wish.region[3] as f32],
            )
            .unwrap(),
        ),
    };
    reply.send(Reply::OutlineMap(generation, map)).unwrap();
    let _ = session.renderer_mut().ready();
    assert_eq!(
        session.renderer_mut().next_frame(),
        FrameDemand::Work,
        "an arrived outline map reply must demand a canvas frame while at rest"
    );

    session.frame(20_000_000, 20_000_000).unwrap();
    in_flight.store(0, Ordering::Release);
    assert!(
        session.renderer_mut().outline_map_wish.is_none(),
        "one frame later the session holds the map and clears its wish"
    );
    assert_eq!(session.renderer_mut().next_frame(), FrameDemand::Wait);
}

#[test]
fn late_outline_map_for_old_wish_is_dropped_and_pause_keeps_generation() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        256,
        256,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let (mut worker, _commands, _chrome, reply) = channels(document.composition().color);
    let source = layer_render::RegionSource::Scene {
        snapshot: document.snapshot(),
        scope: layer_core::SceneScope::All,
    };
    let wish_a = layer_render::OutlineMapWish { source: source.clone(), region: [0, 0, 256, 256], paused: false };
    let wish_a_paused = layer_render::OutlineMapWish { paused: true, ..wish_a.clone() };
    let wish_b = layer_render::OutlineMapWish { source: source.clone(), region: [16, 16, 200, 200], paused: false };

    worker.prepare_outline_map(Some(&wish_a));
    let gen_a = worker.outline_map_generation;
    worker.prepare_outline_map(Some(&wish_a_paused));
    assert_eq!(worker.outline_map_generation, gen_a, "pausing must preserve outline map generation");

    worker.prepare_outline_map(Some(&wish_b));
    let gen_b = worker.outline_map_generation;
    assert_ne!(gen_b, gen_a, "changing wish target must advance generation");

    let make_map = |region: [u32; 4]| layer_render::OutlineMap {
        source: source.clone(),
        map: Arc::new(
            layer_render::EdgeMap::new(
                vec![200; 16 * 16],
                16,
                16,
                [region[0] as f32, region[1] as f32],
                [16. / region[2] as f32, 16. / region[3] as f32],
            )
            .unwrap(),
        ),
    };
    reply.send(Reply::OutlineMap(gen_a, make_map(wish_a.region))).unwrap();
    let _ = worker.ready();
    assert_eq!(worker.next_frame(), FrameDemand::Wait, "late map A must not demand frame work");
    assert!(worker.take_outline_map().is_none(), "late map A after wish for B must not be delivered");

    reply.send(Reply::OutlineMap(gen_b, make_map(wish_b.region))).unwrap();
    let _ = worker.ready();
    assert_eq!(worker.next_frame(), FrameDemand::Work, "current map B must demand frame work");
    let delivered = worker.take_outline_map().expect("current map B is delivered");
    assert!(delivered.map.covers_region(wish_b.region));
    assert_eq!(worker.next_frame(), FrameDemand::Wait);
}

#[test]
fn look_requests_keep_generation_until_cleared_and_queue_in_order() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        256,
        256,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let (mut worker, _commands, _chrome, reply) = channels(document.composition().color);
    let source = layer_render::RegionSource::Scene {
        snapshot: document.snapshot(),
        scope: layer_core::SceneScope::All,
    };
    let req_a = layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source: source.clone(),
        region: [0, 0, 128, 128],
        side: 256,
        points: Arc::from([]),
        marks: Arc::from([]),
        previous: None,
    };
    let req_b = layer_render::LookRequest { id: 2, ..req_a.clone() };

    worker.prepare_look(Some(&req_a));
    let gen_a = worker.look_generation;
    worker.prepare_look(Some(&req_b));
    assert_eq!(worker.look_generation, gen_a);

    reply.send(Reply::Look(gen_a, layer_render::Look::refused(&req_a))).unwrap();
    reply.send(Reply::Look(gen_a, layer_render::Look::refused(&req_b))).unwrap();
    let _ = worker.ready();
    assert_eq!(worker.next_frame(), FrameDemand::Work);
    assert_eq!(worker.take_look().map(|l| l.id), Some(1));
    assert_eq!(worker.next_frame(), FrameDemand::Work);
    assert_eq!(worker.take_look().map(|l| l.id), Some(2));
    assert_eq!(worker.next_frame(), FrameDemand::Wait);

    worker.prepare_look(None);
    assert_ne!(worker.look_generation, gen_a);
    reply.send(Reply::Look(gen_a, layer_render::Look::refused(&req_a))).unwrap();
    let _ = worker.ready();
    assert_eq!(worker.next_frame(), FrameDemand::Wait);
    assert!(worker.take_look().is_none());
}

#[test]
fn stopped_native_client_drops_outline_wish_and_reply() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        128,
        128,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let source = layer_render::RegionSource::Scene {
        snapshot: document.snapshot(),
        scope: layer_core::SceneScope::All,
    };
    let wish = layer_render::OutlineMapWish { source: source.clone(), region: [0, 0, 128, 128], paused: false };
    let make_map = || layer_render::OutlineMap {
        source: source.clone(),
        map: Arc::new(
            layer_render::EdgeMap::new(vec![200; 16 * 16], 16, 16, [0., 0.], [16. / 128., 16. / 128.]).unwrap(),
        ),
    };

    for via_error in [false, true] {
        let (mut worker, _commands, _chrome, reply) = channels(document.composition().color);
        worker.prepare_outline_map(Some(&wish));
        let generation = worker.outline_map_generation;
        reply.send(Reply::OutlineMap(generation, make_map())).unwrap();
        let _ = worker.ready();
        assert!(worker.outline_map_wish.is_some());
        assert!(worker.outline_map.is_some());
        assert_eq!(worker.next_frame(), FrameDemand::Work);

        if via_error {
            reply.send(Reply::Error("device lost".into())).unwrap();
            assert!(worker.ready().is_err());
        } else {
            drop(worker.stop());
        }
        assert!(worker.outline_map_wish.is_none(), "via_error={via_error}: stopped client must drop outline wish");
        assert!(worker.outline_map.is_none(), "via_error={via_error}: stopped client must drop outline reply");
        assert_ne!(
            worker.next_frame(),
            FrameDemand::Work,
            "via_error={via_error}: stopped client must not demand a pickup frame for a retired outline map"
        );
    }
}

#[test]
fn rotation_route_selection_and_rejected_present_preserve_all_commit_invariants() {
    #[derive(Default)]
    struct GateCounts {
        initial_commits: AtomicUsize,
        geometries: AtomicUsize,
        launch_frames: AtomicUsize,
        feedbacks: AtomicUsize,
        presents: AtomicUsize,
    }

    struct GatedSurface {
        attached: Arc<AtomicBool>,
        reject_next: Arc<AtomicBool>,
        counts: Arc<GateCounts>,
        has_vp: Arc<AtomicBool>,
    }

    impl CanvasSurface for GatedSurface {
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { Some(wgpu::TextureFormat::Rgba8UnormSrgb) }
        fn on_offscreen_present(&mut self, _: [u32; 2]) { self.counts.presents.fetch_add(1, Ordering::AcqRel); }
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { Ok(None) }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { Ok(crate::display_color::ViewColor::Srgb) }
        fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
        fn take_initial_commit(&mut self) -> bool { false }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { Default::default() }
        fn feedback_pending(&self) -> bool { false }
        fn watching_display(&self) -> bool { false }
        fn set_clock(&mut self, _: Arc<FrameClock>) {}
        fn drawable_target(&self) -> Option<DrawableTarget> { self.attached.load(Ordering::Acquire).then_some(DrawableTarget::default()) }
        fn has_viewport(&self) -> bool { self.has_vp.load(Ordering::Acquire) }
        fn geometry(&mut self, _: Geometry) -> bool { self.counts.geometries.fetch_add(1, Ordering::AcqRel); false }
        fn initial_commit(&self) { self.counts.initial_commits.fetch_add(1, Ordering::AcqRel); }
        fn launch_frame(&self, _: Arc<LaunchCompletion>) { self.counts.launch_frames.fetch_add(1, Ordering::AcqRel); }
        fn feedback(&mut self, _: u64, _: FrameFeedback) { self.counts.feedbacks.fetch_add(1, Ordering::AcqRel); }
        fn set_viewport_crop(&mut self, _: [u32; 2], _: OutputScale) {}
        fn present_if_permitted(&mut self, expected: DrawableTarget, handoff: &mut dyn FnMut(&mut dyn CanvasSurface) -> Result<(), String>) -> Option<Result<bool, String>> {
            if self.reject_next.load(Ordering::Acquire) || self.drawable_target() != Some(expected) {
                return Some(Ok(false));
            }
            Some(handoff(self).map(|()| true))
        }
    }

    struct GatedParent {
        attached: Arc<AtomicBool>,
        reject_next: Arc<AtomicBool>,
        counts: Arc<GateCounts>,
        has_vp: Arc<AtomicBool>,
    }
    impl CanvasParent for GatedParent {
        fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(GatedSurface {
                attached: Arc::clone(&self.attached),
                reject_next: Arc::clone(&self.reject_next),
                counts: Arc::clone(&self.counts),
                has_vp: Arc::clone(&self.has_vp),
            }))
        }
    }

    let extent = [64u32, 64];
    let doc = solid_paint_doc(extent, [40, 140, 220, 255]);
    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = |epoch| Geometry { epoch, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    let attached = Arc::new(AtomicBool::new(true));
    let reject_next = Arc::new(AtomicBool::new(false));
    let counts = Arc::new(GateCounts::default());
    let has_vp = Arc::new(AtomicBool::new(true));
    let chrome = Arc::new(PublishedLayer::default());
    let report = Arc::new(FrameReport::default());
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(GatedParent { attached: Arc::clone(&attached), reject_next: Arc::clone(&reject_next), counts: Arc::clone(&counts), has_vp: Arc::clone(&has_vp) }),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(SetClock(Arc::new(AtomicU64::new(1_000_000_000)))),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: Arc::clone(&report), ..WorkerSlots::default() },
        doc.composition().color,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )).unwrap();
    let tex = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("rot-route-chrome"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    worker.chrome = visible_chrome();
    worker.set_view(view, geom(1)).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() { let _ = worker.renderer.submit_when_ready(solid_packet(&doc, view, extent), None); }
        worker.renderer.wait_idle().unwrap();
    }
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }

    chrome.publish(&tex, 1);
    let f1 = chrome.latest().unwrap();
    let dt0 = Some(DrawableTarget::default());
    assert!(matches!(worker.select_composed_route(chrome.as_ref(), &f1, dt0), ComposedRoute::Canvas(_)));
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f1, None), ComposedRoute::Hold, "detached target must hold");
    worker.set_view(view, geom(2)).unwrap();
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f1, dt0), ComposedRoute::Geometry, "newer camera over older chrome must wait");
    worker.set_view(view, geom(1)).unwrap();
    chrome.publish(&tex, 2);
    let f2_kb = chrome.latest().unwrap();
    assert!(matches!(worker.select_composed_route(chrome.as_ref(), &f2_kb, dt0), ComposedRoute::Canvas(_)), "keyboard slide (turned_at=0 <= cam=1 <= chrome=2) must compose without waiting for owner");
    let mut f2_turn = f2_kb.clone();
    f2_turn.turned_at = 2;
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f2_turn, dt0), ComposedRoute::Geometry, "180 turn at same extent must reject pre-turn camera (1 < turned_at 2)");
    let mut f3_aba = f2_turn.clone();
    f3_aba.geometry = 3;
    f3_aba.turned_at = 3;
    worker.set_view(view, geom(2)).unwrap();
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f3_aba, dt0), ComposedRoute::Geometry, "A->B->A must reject intermediate camera 2 < turned_at 3");
    worker.set_view(view, geom(3)).unwrap();
    assert!(matches!(worker.select_composed_route(chrome.as_ref(), &f3_aba, dt0), ComposedRoute::Canvas(_)), "matching post-turn camera 3 composes");
    worker.set_view(view, geom(1)).unwrap();

    let mut sp = SurfacePresentation::new(wgpu::PresentMode::Fifo, worker.config.usage, true);
    sp.settle();
    assert_eq!(sp.mode(Some(view), view, true, false), wgpu::PresentMode::SharedDemandRefresh);
    assert_eq!(sp.mode(Some(view), view, true, true), wgpu::PresentMode::Fifo, "unchanged-size 180 flip must leave SharedDemandRefresh");

    chrome.publish(&tex, 1);
    worker.chrome.first = FirstChrome::Granted;
    worker.launch_frame.request(Some(LaunchRequest::new(1, worker.renderer.active_document().unwrap().0)));
    reject_next.store(true, Ordering::Release);
    worker.pending_present = true;
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, 0, "rejected live present must not advance shown_chrome");
    assert_eq!(counts.initial_commits.load(Ordering::Acquire), 0);
    assert_eq!(counts.geometries.load(Ordering::Acquire), 0);
    assert_eq!(counts.launch_frames.load(Ordering::Acquire), 0);
    assert_eq!(counts.feedbacks.load(Ordering::Acquire), 0);
    assert_eq!(counts.presents.load(Ordering::Acquire), 0);
    assert!(chrome.committed.lock().unwrap().is_empty(), "rejected live present must not commit chrome hits");
    assert!(report.presented_receipt().is_none(), "rejected live present must not earn open receipt");

    reject_next.store(false, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    let rev1 = chrome.latest().unwrap().revision;
    assert_eq!(worker.shown_chrome, rev1);
    assert_eq!(counts.initial_commits.load(Ordering::Acquire), 1);
    assert_eq!(counts.geometries.load(Ordering::Acquire), 1);
    assert_eq!(counts.launch_frames.load(Ordering::Acquire), 1);
    assert_eq!(counts.feedbacks.load(Ordering::Acquire), 1);
    assert_eq!(counts.presents.load(Ordering::Acquire), 1);
    assert_eq!(chrome.committed.lock().unwrap().len(), 1);
    assert!(report.presented_receipt().is_some());

    let held_from_gen1 = worker.presenter.capture_held(worker.renderer.device(), worker.renderer.queue()).expect("captured gen-1 held paper");
    worker.presenter.adopt_held(Some(held_from_gen1.with_crossfade_distinct(true)));
    worker.chrome.first = FirstChrome::Visible;
    worker.presented_view = None;
    worker.last_view = None;
    chrome.publish(&tex, 2);
    let mut f2_ipad_turn = chrome.latest().unwrap();
    f2_ipad_turn.turned_at = 2;
    let mut f2_no_turn = f2_ipad_turn.clone();
    f2_no_turn.turned_at = 1;
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &f2_no_turn, dt0),
        ComposedRoute::Ui { draw_held_base: true },
        "same-bound held paper still bridges tab switch"
    );
    assert_eq!(
        worker.select_composed_route(chrome.as_ref(), &f2_ipad_turn, dt0),
        ComposedRoute::Hold,
        "180 turn with buffer_turns=0 before tab takeover must not show pre-turn held paper under turned chrome"
    );
    worker.set_view(view, geom(1)).unwrap();

    chrome.idle.store(true, Ordering::Release);
    chrome.publish_covered(&tex, 1, extent, 1.0, true);
    let ui_rev = chrome.latest().unwrap().revision;
    reject_next.store(true, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, rev1, "rejected UI-only present must not advance shown_chrome");
    assert_eq!(chrome.committed.lock().unwrap().len(), 1, "rejected UI-only present must not commit chrome hits");
    reject_next.store(false, Ordering::Release);
    worker.flush_present(false, &report, &AtomicUsize::new(0)).unwrap();
    assert_eq!(worker.shown_chrome, ui_rev, "subsequent matching UI-only frame commits once");
    assert_eq!(chrome.committed.lock().unwrap().len(), 2);

    has_vp.store(true, Ordering::Release);
    let padded_view = ViewState { width_px: 48, height_px: 48, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    assert!(worker.acquire_target(padded_view, DrawableTarget::default(), wgpu::PresentMode::Fifo).unwrap().is_some(), "padded allocation >= expected must be accepted");
    has_vp.store(false, Ordering::Release);
    worker.surface_configured = true;
    worker.config.width = 48;
    worker.config.height = 48;
    assert!(worker.acquire_target(padded_view, DrawableTarget::default(), wgpu::PresentMode::Fifo).unwrap().is_none(), "exact-extent acquisition mismatch must be rejected");
    assert!(!worker.surface_configured, "mismatched acquisition must mark surface unconfigured");

    worker.set_view(view, geom(1)).unwrap();
    worker.presentation = SurfacePresentation::new(wgpu::PresentMode::Fifo, worker.config.usage, true);
    worker.presentation.request_ink(web_time::Instant::now());
    worker.presented_view = Some(view);
    worker.presenter.set_committed_generation(1);
    chrome.idle.store(false, Ordering::Release);
    chrome.publish(&tex, 2);
    let f2_epoch_only = chrome.latest().unwrap();
    worker.set_view(view, geom(2)).unwrap();
    worker.present_to_surface(view, DrawableTarget::default(), Some((chrome.clone(), f2_epoch_only)), FrameAim::default(), None, None).unwrap();
    assert_eq!(
        worker.presentation.current(),
        wgpu::PresentMode::SharedDemandRefresh,
        "epoch-only keyboard update during active shared ink must not switch to navigation"
    );
    chrome.publish(&tex, 3);
    let mut f3_turn = chrome.latest().unwrap();
    f3_turn.turned_at = 3;
    worker.set_view(view, geom(3)).unwrap();
    worker.present_to_surface(view, DrawableTarget::default(), Some((chrome.clone(), f3_turn)), FrameAim::default(), None, None).unwrap();
    assert_eq!(
        worker.presentation.current(),
        wgpu::PresentMode::Fifo,
        "real turn at unchanged extent must leave SharedDemandRefresh"
    );
}

#[test]
fn android_placement_key_gating_and_pure_turn_buffer_reuse() {
    use std::sync::Mutex;
    struct TargetSurface {
        target: Arc<Mutex<Option<DrawableTarget>>>,
        reconfigures: Arc<AtomicUsize>,
        presents: Arc<AtomicUsize>,
        wake_set: Arc<AtomicBool>,
    }

    impl CanvasSurface for TargetSurface {
        fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { Some(wgpu::TextureFormat::Rgba8UnormSrgb) }
        fn on_offscreen_present(&mut self, _: [u32; 2]) { self.presents.fetch_add(1, Ordering::AcqRel); }
        fn on_surface_configured(&mut self) { self.reconfigures.fetch_add(1, Ordering::AcqRel); }
        fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
        fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
        fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { Ok(None) }
        fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
        fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { Ok(crate::display_color::ViewColor::Srgb) }
        fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
        fn take_initial_commit(&mut self) -> bool { false }
        fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { Default::default() }
        fn feedback_pending(&self) -> bool { false }
        fn watching_display(&self) -> bool { false }
        fn set_clock(&mut self, _: Arc<FrameClock>) {}
        fn drawable_target(&self) -> Option<DrawableTarget> { *self.target.lock().unwrap() }
        fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
            self.wake_set.store(true, Ordering::Release);
            wake();
        }
        fn has_viewport(&self) -> bool { false }
        fn geometry(&mut self, _: Geometry) -> bool { false }
        fn initial_commit(&self) {}
        fn launch_frame(&self, _: Arc<LaunchCompletion>) {}
        fn feedback(&mut self, _: u64, _: FrameFeedback) {}
        fn set_viewport_crop(&mut self, _: [u32; 2], _: OutputScale) {}
    }

    struct TargetParent {
        target: Arc<Mutex<Option<DrawableTarget>>>,
        reconfigures: Arc<AtomicUsize>,
        presents: Arc<AtomicUsize>,
        wake_set: Arc<AtomicBool>,
    }

    impl CanvasParent for TargetParent {
        fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
            Ok(Box::new(TargetSurface {
                target: Arc::clone(&self.target),
                reconfigures: Arc::clone(&self.reconfigures),
                presents: Arc::clone(&self.presents),
                wake_set: Arc::clone(&self.wake_set),
            }))
        }
    }

    let doc = solid_paint_doc([64, 48], [30, 120, 210, 255]);
    let target = Arc::new(Mutex::new(Some(DrawableTarget { generation: 5, quarter_turns: 0 })));
    let reconfigures = Arc::new(AtomicUsize::new(0));
    let presents = Arc::new(AtomicUsize::new(0));
    let wake_set = Arc::new(AtomicBool::new(false));

    let chrome = Arc::new(PublishedLayer::default());
    let report = Arc::new(FrameReport::default());
    let mut worker = pollster::block_on(Worker::new(
        WorkerHost {
            platform: CanvasPlatform::test(),
            parent: Box::new(TargetParent {
                target: Arc::clone(&target),
                reconfigures: Arc::clone(&reconfigures),
                presents: Arc::clone(&presents),
                wake_set: Arc::clone(&wake_set),
            }),
            transition: None,
            chrome: Some(chrome.clone()),
            runtime: Arc::new(SetClock(Arc::new(AtomicU64::new(1_000_000_000)))),
        },
        Arc::new(NoopWake),
        Arc::default(),
        Arc::new(ChromeStatus::new(0)),
        WorkerSlots { report: Arc::clone(&report), ..WorkerSlots::default() },
        doc.composition().color,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )).unwrap();
    assert!(wake_set.load(Ordering::Acquire), "worker must register reissue wake on surface");

    let view0 = ViewState { width_px: 64, height_px: 48, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let view1 = ViewState { width_px: 48, height_px: 64, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let geom = |epoch| Geometry { epoch, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. };
    let tex0 = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("m3-chrome-0"), size: wgpu::Extent3d { width: 64, height: 48, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    let tex1 = worker.renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("m3-chrome-1"), size: wgpu::Extent3d { width: 48, height: 64, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: COMPOSED_FORMAT, usage: COMPOSED_USAGE, view_formats: &[],
    });
    worker.chrome = visible_chrome();
    worker.set_view(view0, geom(5)).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() { let _ = worker.renderer.submit_when_ready(solid_packet(&doc, view0, [64, 48]), None); }
        worker.renderer.wait_idle().unwrap();
    }
    while !worker.presenter.prepare_chrome(&worker.renderer) {
        worker.renderer.drive_shader_compilation();
        std::thread::sleep(Duration::from_millis(2));
    }

    let dt5 = DrawableTarget { generation: 5, quarter_turns: 0 };
    chrome.publish(&tex0, 4);
    let f4 = chrome.latest().unwrap();
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f4, Some(dt5)), ComposedRoute::Hold, "canvas route must reject frame.geometry < placement key");
    chrome.idle.store(true, Ordering::Release);
    assert_eq!(worker.select_composed_route(chrome.as_ref(), &f4, Some(dt5)), ComposedRoute::Hold, "UI route must reject frame.geometry < placement key");
    chrome.idle.store(false, Ordering::Release);

    chrome.publish(&tex0, 6);
    let f6_kb = chrome.latest().unwrap();
    assert!(matches!(worker.select_composed_route(chrome.as_ref(), &f6_kb, Some(dt5)), ComposedRoute::Canvas(_)), "keyboard frame.geometry > key must pass without revocation");
    assert!(worker.present_to_surface(view0, dt5, Some((chrome.clone(), f6_kb)), FrameAim::default(), None, None).unwrap());
    assert_eq!([worker.config.width, worker.config.height], [64, 48]);
    assert!(worker.surface_configured);

    let dt7 = DrawableTarget { generation: 7, quarter_turns: 1 };
    *target.lock().unwrap() = Some(dt7);
    chrome.publish(&tex1, 7);
    let mut f7_turn = chrome.latest().unwrap();
    f7_turn.turned_at = 7;
    worker.set_view(view1, geom(7)).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() { let _ = worker.renderer.submit_when_ready(solid_packet(&doc, view1, [48, 64]), None); }
        worker.renderer.wait_idle().unwrap();
    }
    let before_present = presents.load(Ordering::Acquire);
    let before_reconfigures = reconfigures.load(Ordering::Acquire);
    let before_committed = chrome.committed.lock().unwrap().len();
    let before_shown = worker.shown_chrome;
    assert!(
        worker.acquire_target(view1, dt5, wgpu::PresentMode::Fifo).unwrap().is_none(),
        "stale target dt5 with swapped view1 must stop in acquire_target before configuring",
    );
    assert_eq!(reconfigures.load(Ordering::Acquire), before_reconfigures, "stale acquire must not reconfigure surface");
    assert_eq!([worker.config.width, worker.config.height], [64, 48], "stale acquire must not reconfigure surface sideways");
    assert!(worker.surface_configured, "stale acquire must leave surface configured");
    assert!(
        !worker.present_to_surface(view1, dt5, Some((chrome.clone(), f7_turn.clone())), FrameAim::default(), None, None).unwrap(),
        "stale target dt5 with swapped view1 must stop before reconfiguring sideways",
    );
    assert_eq!(reconfigures.load(Ordering::Acquire), before_reconfigures, "stale target must not reconfigure surface");
    assert_eq!([worker.config.width, worker.config.height], [64, 48], "stale target must not reconfigure surface sideways");
    assert!(worker.surface_configured, "stale target must leave surface configured");
    assert_eq!(presents.load(Ordering::Acquire), before_present);
    assert_eq!(chrome.committed.lock().unwrap().len(), before_committed);
    assert_eq!(worker.shown_chrome, before_shown);

    let chrome_dyn: Arc<dyn ComposedLayer> = chrome.clone();
    worker.present_ui_alone(&chrome_dyn, &f7_turn, dt5, false).unwrap();
    assert_eq!(reconfigures.load(Ordering::Acquire), before_reconfigures, "stale UI-alone target must not reconfigure surface");
    assert_eq!([worker.config.width, worker.config.height], [64, 48]);
    assert_eq!(presents.load(Ordering::Acquire), before_present);
    assert_eq!(chrome.committed.lock().unwrap().len(), before_committed);
    assert_eq!(worker.shown_chrome, before_shown);

    assert!(
        !worker.present_to_surface(view0, dt5, None, FrameAim::default(), None, None).unwrap(),
        "stale leased target dt5 must stop early after target moved to dt7",
    );
    assert_eq!(reconfigures.load(Ordering::Acquire), before_reconfigures);
    assert_eq!(presents.load(Ordering::Acquire), before_present);

    let configured_before_turn = worker.surface_configured;
    assert!(worker.present_to_surface(view1, dt7, Some((chrome.clone(), f7_turn.clone())), FrameAim::default(), None, None).unwrap());
    assert!(configured_before_turn && worker.surface_configured);
    assert_eq!([worker.config.width, worker.config.height], [64, 48], "pure 90-degree turn must keep natural 64x48 buffer allocation");
    assert_eq!(reconfigures.load(Ordering::Acquire), before_reconfigures);
    assert_eq!(chrome.committed.lock().unwrap().len(), before_committed + 1);

    let dt8 = DrawableTarget { generation: 8, quarter_turns: 3 };
    let dt9 = DrawableTarget { generation: 9, quarter_turns: 1 };
    let mut f8_turn = f7_turn.clone();
    f8_turn.geometry = 8;
    f8_turn.turned_at = 8;
    f8_turn.revision = f7_turn.revision + 1;
    let mut f9_turn = f8_turn.clone();
    f9_turn.geometry = 9;
    f9_turn.turned_at = 9;
    f9_turn.revision = f8_turn.revision + 1;
    let shown_after_dt7 = worker.shown_chrome;
    let presents_after_dt7 = presents.load(Ordering::Acquire);
    let committed_after_dt7 = chrome.committed.lock().unwrap().len();
    let receipt_after_dt7 = report.presented_receipt();

    for (label, switched) in [("late 1->3", vec![dt8]), ("late 1->3->1", vec![dt8, dt9])] {
        *target.lock().unwrap() = Some(dt7);
        let acquired = worker.acquire_target(view1, dt7, wgpu::PresentMode::Fifo).unwrap().expect("acquire while dt7 matches");
        for next in switched {
            *target.lock().unwrap() = Some(next);
        }
        assert!(
            !worker.publish_inner(acquired, dt7, Some((chrome.clone(), f7_turn.clone())), FrameAim::default(), None, None).unwrap(),
            "{label}: target switch after acquire must reject at default final check",
        );
        assert_eq!(presents.load(Ordering::Acquire), presents_after_dt7, "{label}: no stale present");
        assert_eq!(chrome.committed.lock().unwrap().len(), committed_after_dt7, "{label}: no stale chrome commit");
        assert_eq!(worker.shown_chrome, shown_after_dt7, "{label}: no stale shown_chrome");
        assert_eq!(report.presented_receipt(), receipt_after_dt7, "{label}: no stale receipt");
    }

    *target.lock().unwrap() = Some(dt9);
    worker.set_view(view1, geom(9)).unwrap();
    while !worker.renderer.showing_drawing() {
        if worker.renderer.can_submit() { let _ = worker.renderer.submit_when_ready(solid_packet(&doc, view1, [48, 64]), None); }
        worker.renderer.wait_idle().unwrap();
    }
    assert!(worker.present_to_surface(view1, dt9, Some((chrome.clone(), f9_turn.clone())), FrameAim::default(), None, None).unwrap());
    assert_eq!(presents.load(Ordering::Acquire), presents_after_dt7 + 1, "matching frame commits immediately");
    assert_eq!(chrome.committed.lock().unwrap().len(), committed_after_dt7 + 1);
    assert_eq!(worker.shown_chrome, f9_turn.revision);

    chrome.idle.store(true, Ordering::Release);
    chrome.publish_covered(&tex1, 9, [48, 64], 1.0, true);
    let f9_idle = chrome.latest().unwrap();
    worker.present_ui_alone(&chrome_dyn, &f9_idle, dt9, false).unwrap();
    assert_eq!(presents.load(Ordering::Acquire), presents_after_dt7 + 2, "matching idle Gallery frame commits immediately");
    assert_eq!(chrome.committed.lock().unwrap().len(), committed_after_dt7 + 2);
    assert_eq!(worker.shown_chrome, f9_idle.revision);
}

#[test]
fn command_waiting_checks_ready_deferred_head_when_inbox_is_empty() {
    let (commands, receiver) = inbox();
    let mut deferred = VecDeque::new();
    assert!(!receiver.command_waiting(&deferred, true, false));

    deferred.push_back(Command::OutlineMap(1, None));
    assert!(
        receiver.command_waiting(&deferred, true, false),
        "empty inbox with a ready deferred command must count as a waiting command"
    );
    assert!(
        !receiver.command_waiting(&deferred, false, false),
        "held deferred queue must not count as ready"
    );

    deferred.clear();
    deferred.push_back(Command::LaunchFrame(Some(LaunchRequest::new(7, 3))));
    assert!(
        !receiver.command_waiting(&deferred, true, true),
        "deferred head not ready while frames are pending must return false"
    );
    assert!(
        receiver.command_waiting(&deferred, true, false),
        "deferred LaunchFrame becomes waiting once pending frames clear"
    );

    commands.send(Command::DisplayRate(60)).unwrap();
    assert!(receiver.command_waiting(&deferred, false, true), "inbox command always counts as waiting");
    deferred.clear();
    assert!(receiver.command_waiting(&deferred, true, false));
}

#[test]
fn a_layer_change_while_a_strokes_last_frame_waits_keeps_the_canvas_and_pixels() {
    use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

    type TilePixels = ([u32; 2], Vec<u8>);

    fn run_case(switch_early: bool) -> (Vec<u8>, Vec<TilePixels>) {
        let extent = [2048, 1536];
        let mut document = layer_ui::new_drawing(extent[0], extent[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let lower = document.working.occurrence.unwrap();
        let target = document.working.target.unwrap();
        let color = document.composition().color;
        let backed_tile = layer_core::raster::TileBlob::encode(
            color.paint_descriptor(),
            &[40u8, 80, 120, 255].repeat((layer_core::raster::TILE_SIZE * layer_core::raster::TILE_SIZE) as usize),
        ).unwrap();
        let held_tile = layer_core::raster::RasterTile::pending(color.paint_descriptor());
        let corner = [7, 5];
        let initial = layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData {
            tiles: [(layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: corner }, held_tile.clone())].into_iter().collect(),
            watercolor: None,
        });
        document.apply(layer_core::Edit::SetRaster { target, revision: initial }).unwrap();
        let paint = layer_core::RecordChange::insert(
            &document.artwork.paint,
            layer_core::authored::PaintSource { domain: extent, raster: Default::default(), base: None, operations: Arc::default() },
        );
        let occ = layer_core::RecordChange::insert(
            &document.artwork.occurrences,
            layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Paint(paint.handle), "Upper"),
        );
        let upper = occ.handle;
        let stack = document.composition().result;
        let mut entries = document.artwork.stacks.get(stack).unwrap().clone();
        entries.entries.insert(document.content_insertion(None, 0).0, upper);
        document.apply(layer_core::Edit::Batch(vec![
            layer_core::Edit::Paint(paint),
            layer_core::Edit::Occurrence(occ),
            layer_core::Edit::Stack(layer_core::RecordChange::replace(&document.artwork.stacks, stack, Some(entries)).unwrap()),
        ])).unwrap();
        document.apply(document.select_occurrence_edit(lower).unwrap()).unwrap();

        let view = ViewState { width_px: 1792, height_px: 1280, document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let (mut worker, commands, _chrome, _reply) = channels(color);
        worker.geometry = Some(Geometry { epoch: 0, position: [0; 2], scale: OutputScale::ONE, corner_radius: 0. });
        let (in_flight, report) = (worker.in_flight.clone(), worker.report.clone());
        let (mut input, consumer) = input_queue(256);
        let mut engine = CanvasEngine::new(worker, document, consumer, view, ViewTransform { revision: 0, surface_to_document: [1., 0., 0., 1., 0., 0.] }).unwrap();
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 500.;
        brush.flow = 0.4;
        brush.color_rgba_linear = [0.85, 0.15, 0.1, 1.];
        engine.set_brush(brush).unwrap();

        let mut renderer = WgpuRasterizer::new_native_headless(color).expect("hardware GPU required");
        renderer.resize_surface(view.width_px, view.height_px).unwrap();
        let mut pending: VecDeque<Box<Frame>> = VecDeque::new();

        let retired_commands = std::cell::Cell::new(0usize);
        let step_once = |renderer: &mut WgpuRasterizer, pending: &mut VecDeque<Box<Frame>>, allow_frames: bool| {
            let mut next_frame = None;
            while let Ok(cmd) = commands.try_recv() {
                match cmd {
                    Command::RetireStrokeSources => {
                        retired_commands.set(retired_commands.get() + 1);
                        renderer.retire_stroke_sources();
                    }
                    Command::Frame(frame, _) => {
                        if allow_frames {
                            let admitted = admit_frame(Some(frame), pending, |frame| {
                                if !renderer.can_submit() { return Ok(false); }
                                match submit_frame(renderer, frame, &report, &mut Default::default()) {
                                    std::task::Poll::Pending => Ok(false),
                                    std::task::Poll::Ready(result) => result.map(|_| true),
                                }
                            }).expect("canvas worker must keep running");
                            if admitted != 0 { in_flight.fetch_sub(admitted, Ordering::AcqRel); }
                            break;
                        }
                        next_frame = Some(frame);
                        break;
                    }
                    _ => {}
                }
            }
            if let Some(frame) = next_frame {
                pending.push_back(frame);
            }
            renderer.poll_pending(view).expect("poll_pending must succeed");
            if allow_frames && !pending.is_empty() {
                let admitted = admit_frame(None, pending, |frame| {
                    if !renderer.can_submit() { return Ok(false); }
                    match submit_frame(renderer, frame, &report, &mut Default::default()) {
                        std::task::Poll::Pending => Ok(false),
                        std::task::Poll::Ready(result) => result.map(|_| true),
                    }
                }).expect("canvas worker must keep running");
                if admitted != 0 { in_flight.fetch_sub(admitted, Ordering::AcqRel); }
            }
        };

        let drain_pending = |renderer: &mut WgpuRasterizer, pending: &mut VecDeque<Box<Frame>>| {
            let deadline = std::time::Instant::now() + layer_core::raster::CAPTURE_TIMEOUT;
            loop {
                step_once(renderer, pending, true);
                renderer.wait_idle().unwrap();
                if pending.is_empty() && renderer.can_submit() && !renderer.has_pending_submission() {
                    if let Ok(cmd) = commands.try_recv() {
                        match cmd {
                            Command::RetireStrokeSources => {
                                retired_commands.set(retired_commands.get() + 1);
                                renderer.retire_stroke_sources();
                            }
                            Command::Frame(frame, _) => { pending.push_back(frame); continue; }
                            _ => continue,
                        }
                    }
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "frame dependencies must settle");
                std::thread::yield_now();
            }
        };

        let pen = |sequence: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
            device_id: 1, sequence, timestamp_ns: sequence * 8_000_000, view_revision: 0,
            surface_position: layer_core::Point { x, y }, pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };

        engine.render_frame().unwrap();
        drain_pending(&mut renderer, &mut pending);

        let mut seq = 1u64;
        for (phase, x, y) in [
            (PenPhase::Down, 128., 128.),
            (PenPhase::Move, 768., 128.),
            (PenPhase::Move, 1408., 128.),
            (PenPhase::Move, 1408., 512.),
            (PenPhase::Move, 768., 512.),
            (PenPhase::Move, 128., 512.),
            (PenPhase::Move, 128., 896.),
            (PenPhase::Move, 768., 896.),
            (PenPhase::Move, 1408., 896.),
        ] {
            input.push(pen(seq, phase, x, y)).unwrap();
            seq += 1;
        }
        engine.render_frame().unwrap();
        drain_pending(&mut renderer, &mut pending);
        assert!(renderer.metrics().coverage_pages > 16, "first batch must exceed WARM_COVERAGE_PAGES: {}", renderer.metrics().coverage_pages);
        retired_commands.set(0);

        for (phase, x, y) in [
            (PenPhase::Move, 128., 128.),
            (PenPhase::Move, 1408., 128.),
            (PenPhase::Move, 1408., 512.),
            (PenPhase::Move, 128., 512.),
            (PenPhase::Move, 128., 896.),
            (PenPhase::Move, 1408., 896.),
            (PenPhase::Up, 1900., 1400.),
        ] {
            input.push(pen(seq, phase, x, y)).unwrap();
            seq += 1;
        }
        engine.render_frame().unwrap();
        let last_root = engine.document().target_raster(target).unwrap().clone();
        assert!(last_root.try_data().is_none(), "stroke end publication is pending");

        let end_frame = loop {
            match commands.try_recv().expect("stroke end frame queued") {
                Command::Frame(frame, _) => break frame,
                Command::RetireStrokeSources => renderer.retire_stroke_sources(),
                _ => {}
            }
        };
        let admitted = admit_frame(Some(end_frame), &mut pending, |frame| {
            if !renderer.can_submit() { return Ok(false); }
            match submit_frame(&mut renderer, frame, &report, &mut Default::default()) {
                std::task::Poll::Pending => Ok(false),
                std::task::Poll::Ready(result) => result.map(|_| true),
            }
        }).expect("first poll of waiting end frame must defer, not fail");
        assert_eq!(admitted, 0, "the pending corner tile holds the stroke end frame for restore");
        assert_eq!(pending.len(), 1);

        if switch_early {
            engine.set_active_layer(upper).unwrap();
            engine.set_paint_color(layer_core::color::RgbColor::from_linear(layer_core::color::RgbSpace::Srgb, [0.1, 0.7, 0.2, 1.]).unwrap());
            step_once(&mut renderer, &mut pending, false);
        }

        held_tile.publish(Ok(backed_tile)).unwrap();

        let deadline = std::time::Instant::now() + layer_core::raster::CAPTURE_TIMEOUT;
        loop {
            step_once(&mut renderer, &mut pending, true);
            renderer.wait_idle().unwrap();
            engine.poll_completed_stroke();
            if pending.is_empty() && renderer.can_submit() && !renderer.has_pending_submission() && last_root.host_backed() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "stroke end must settle and publish");
            std::thread::yield_now();
        }
        engine.poll_completed_stroke();
        drain_pending(&mut renderer, &mut pending);
        assert!(retired_commands.get() > 0, "stroke sources must retire once publication resolves");
        let data = last_root.try_data().unwrap().expect("stroke publication must succeed");
        let mut tiles: Vec<([u32; 2], Vec<u8>)> = data.tiles.iter()
            .filter(|(k, _)| k.plane == layer_core::raster::RasterPlane::Color)
            .map(|(k, t)| (k.coordinate, t.try_backing().unwrap().unwrap().decode_on_worker().unwrap()))
            .collect();
        tiles.sort_by_key(|(c, _)| *c);
        assert!(!tiles.is_empty());
        (renderer.readback_srgb_rgba8().unwrap(), tiles)
    }

    let (expected_view, expected_tiles) = run_case(false);
    let (actual_view, actual_tiles) = run_case(true);
    assert_eq!(actual_tiles, expected_tiles, "saved layer pixels must equal the run without an early layer change");
    assert_eq!(actual_view, expected_view, "rendered picture must equal the run without an early layer change");
}

#[test]
fn clock_owner_6_render_thread_color_preparation_uses_stopped_warp_phase_2_5_under_levels() {
    use layer_core::authored::{EffectApplication, Occurrence, OccurrenceContent, PaintBase, PortableId};
    use layer_core::{Document, DocumentNames, EffectInstance, EffectValue};

    let extent = [32, 32];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let paint_occ = doc.working.occurrence.unwrap();
    let OccurrenceContent::Paint(paint_h) = doc.scene().occurrence(paint_occ).unwrap().content else { unreachable!() };
    let source = layer_core::color::source::rgba8_source(extent, |x, y| {
        if ((x / 4) + (y / 4)) % 2 == 0 { [230, 30, 40, 255] } else { [20, 60, 230, 255] }
    });
    doc.artwork.paint.get_mut(paint_h).unwrap().base = Some(PaintBase::new(source.into()));

    let warp_prog = layer_core::bundled_effect_catalog().get("domain_warp").unwrap().program();
    let mut warp_inst = EffectInstance::new(warp_prog.clone());
    warp_inst.set("animate", EffectValue::Toggle(true)).unwrap();
    warp_inst.set("time", EffectValue::Number(0.)).unwrap();
    warp_inst.set("speed", EffectValue::Number(0.)).unwrap();
    let warp_h = doc.artwork.effects.insert(PortableId::random(), EffectApplication::new(warp_prog, warp_inst.values, extent)).unwrap();
    let warp_occ = doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(warp_h), "Warp")).unwrap();

    let levels_prog = layer_core::bundled_effect_catalog().get("levels").unwrap().program();
    let levels_inst = EffectInstance::new(levels_prog.clone());
    let levels_h = doc.artwork.effects.insert(PortableId::random(), EffectApplication::new(levels_prog, levels_inst.values, extent)).unwrap();
    let levels_occ = doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(levels_h), "Levels")).unwrap();

    let root = doc.composition().result;
    let entries = &mut doc.artwork.stacks.get_mut(root).unwrap().entries;
    entries.insert(0, warp_occ);
    entries.insert(0, levels_occ);
    let doc = Document::from_artwork(doc.artwork).unwrap();

    let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let ctx_2_5 = EvaluationContext { elapsed: 5.0, phases: vec![(warp_h, 2.5)].into() };
    let ctx_0 = EvaluationContext { elapsed: 5.0, phases: vec![(warp_h, 0.0)].into() };

    let render_ref = |ctx: &EvaluationContext| -> Vec<u8> {
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        r.resize_surface(extent[0], extent[1]).unwrap();
        r.prepare_startup(&doc, &layer_core::BrushSnapshot::default(), false).unwrap();
        r.finish_startup_catalog();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !r.poll_startup().unwrap().brush_ready {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let scene = doc.scene().with_context(ctx);
        let restored: Vec<_> = scene.targets().filter_map(|t| scene.raster(t).map(|rv| (t, rv.clone()))).collect();
        let packet = FramePacket {
            commit_rasters: true,
            time_seconds: ctx.elapsed,
            view,
            document_extent: extent,
            scene,
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: &restored,
            stamp_publication: None,
            reset_layers: true,
            composite_all: true,
            blend_space: doc.composition().blend,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let std::task::Poll::Ready(res) = r.submit_when_ready(packet, None) {
                res.unwrap();
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        r.wait_idle().unwrap();
        r.readback_srgb_rgba8().unwrap()
    };

    let expected = render_ref(&ctx_2_5);
    let authored = render_ref(&ctx_0);
    assert_ne!(expected, authored, "stopped warp at phase 2.5 must differ visually from phase 0.0");

    let (mut worker, _preparation) = bound_worker(doc.composition().color);
    let (mut owner, commands, _chrome, _reply) = channels(doc.composition().color);
    owner.prepare_color(doc.clone(), ctx_2_5, layer_core::BrushSnapshot::default(), view).unwrap();
    let Ok(Command::PrepareColor(request)) = commands.try_recv() else { panic!("expected PrepareColor") };
    worker.prepare_color(*request, false);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        worker.advance_color();
        if let Some(res) = owner.poll_prepared_color() {
            res.unwrap();
            break;
        }
        assert!(std::time::Instant::now() < deadline, "color preparation timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.adopt_color(1, false).unwrap();
    worker.renderer.wait_idle().unwrap();
    let actual = worker.renderer.readback_srgb_rgba8().unwrap();
    assert_eq!(actual, expected, "render_thread color preparation must draw warp at phase 2.5");
}

#[test]
fn render_worker_tracks_settling_roots_for_pooled_contact_and_zero_dab_up() {
    let document = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        1024,
        1024,
        layer_core::DocumentNames {
            paint: "Paint".into(),
            paper: "Paper".into(),
        },
    );
    let target = document.working.target.unwrap();
    let (mut worker, commands, _chrome, _reply) = channels(document.composition().color);
    worker.geometry = Some(Geometry {
        epoch: 0,
        position: [0; 2],
        scale: OutputScale::ONE,
        corner_radius: 0.0,
    });
    let mut gpen = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    gpen.diameter = layer_engine::POOLED_ABOVE_PX + 1.0;
    let mut style = layer_render::DabStyle::for_brush(&gpen, layer_core::StrokeTool::Brush);
    style.pooled_contact = true;
    assert!(!style.is_stamp() && style.uses_stamp_storage());

    let dab = Dab {
        center: layer_core::Point { x: 512.0, y: 512.0 },
        radii: [1024.5; 2],
        rotation: [1.0, 0.0],
        dilution: 0.0,
        motion: [0.0; 2],
        color_rgba_linear: [0.85, 0.15, 0.1, 1.0],
        flow: 1.0,
        hardness: 1.0,
        texture_sign: [1.0; 2],
        material: [0.0; 4],
        previous: [0.0; 4],
        contact: [0.0; 4],
        previous_contact: [0.0; 4],
        live: Default::default(),
    };

    for (stroke_id, dabs, stroke_start) in [
        (layer_core::StrokeId(1), std::slice::from_ref(&dab), true),
        (layer_core::StrokeId(2), &[][..], false),
    ] {
        let unpublished = layer_core::raster::RasterRevision::pending();
        let batch = DabBatch {
            preview_end: None,
            stroke_id,
            target,
            kind: layer_render::DabBatchKind::Persistent,
            stroke_start,
            stroke_end: true,
            held_preview: false,
            first_dab: 0,
            dab_count: dabs.len() as u32,
            first_stroke_dab: 0,
            style: style.clone(),
            damage: layer_core::Rect {
                min: layer_core::Point { x: 0.0, y: 0.0 },
                max: layer_core::Point { x: 1024.0, y: 1024.0 },
            },
        };
        let packet = FramePacket {
            document_extent: [1024, 1024],
            view: ViewState {
                width_px: 1024,
                height_px: 1024,
                document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            },
            dabs,
            dab_batches: &[batch],
            stamp_publication: Some((target, &unpublished)),
            ..timed_packet(&document)
        };
        assert_eq!(
            worker.submit_when_ready(packet, None),
            std::task::Poll::Ready(Ok(()))
        );
        assert!(
            worker.has_pending_submission(),
            "pooled contact stroke_id={stroke_id:?} dabs={} must populate settling_roots",
            dabs.len()
        );
        let display = layer_render::StampDisplay { hidden: Some(stroke_id) };
        worker.set_stamp_display(display);
        worker.set_stamp_display(display);
        unpublished.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
        assert!(!worker.has_pending_submission());
        let drained: Vec<_> = commands.try_iter().collect();
        assert!(drained.iter().any(|c| matches!(
            c,
            Command::Frame(frame, _)
                if frame.stamp_publication.as_ref().is_some_and(|(t, r)| *t == target && r.identity() == unpublished.identity())
        )));
        assert_eq!(
            drained.iter().filter(|c| matches!(c, Command::StampDisplay(d) if *d == display)).count(),
            1
        );
    }
}

#[test]
fn pooled_contact_giant_then_pencil_real_pixels_undo_save_reopen_and_loss() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };

    let extent = [512u32, 512];
    let doc = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames {
            paint: "Paint".into(),
            paper: "Paper".into(),
        },
    );
    let target = doc.working.target.unwrap();
    let view = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let transform = ViewTransform {
        revision: 1,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let mut renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    renderer.resize_surface(extent[0], extent[1]).unwrap();
    let (mut input, mut eng) = {
        let (tx, rx) = input_queue(256);
        (tx, CanvasEngine::new(renderer, doc, rx, view, transform).unwrap())
    };
    eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

    let pump = |e: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            e.render_frame().unwrap();
            e.backend_mut().wait_idle().unwrap();
            let _ = e.poll_stamp_publication().unwrap();
            if !e.has_pending_input() && !e.has_pending_document_edits() && !e.has_active_stroke() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "engine failed to settle");
            std::thread::sleep(Duration::from_millis(2));
        }
        e.render_frame().unwrap();
        e.backend_mut().wait_idle().unwrap();
    };
    let center_px = |e: &mut CanvasEngine<WgpuRasterizer>| -> [u8; 4] {
        let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
        let idx = ((256 * extent[0] + 256) * 4) as usize;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    };
    let mk_ev = |seq: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        sequence: seq,
        timestamp_ns: seq * 8_000_000,
        device_id: 1,
        tool: ToolKind::Pen,
        phase,
        surface_position: layer_core::Point { x, y },
        pressure: 1.0,
        distance: 0.0,
        tilt_radians: [0.0, 0.0],
        twist_radians: 0.0,
        view_revision: 1,
        flags: SampleFlags::PRIMARY,
    };

    pump(&mut eng);
    let blank = center_px(&mut eng);

    let mut giant = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    giant.diameter = layer_engine::POOLED_ABOVE_PX + 1.0;
    giant.color_rgba_linear = [0.85, 0.1, 0.1, 1.0];
    giant.stabilization.strength = 0.0;
    giant.taper.mode = layer_core::TaperMode::Off;
    eng.set_brush(giant.clone()).unwrap();
    let d1 = mk_ev(1, PenPhase::Down, 256.0, 256.0);
    eng.capture_queued_contact(d1);
    input.push(d1).unwrap();
    input.push(mk_ev(2, PenPhase::Up, 260.0, 256.0)).unwrap();

    let mut pencil = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    pencil.diameter = 120.0;
    pencil.color_rgba_linear = [0.05, 0.15, 0.9, 1.0];
    pencil.stabilization.strength = 0.0;
    pencil.taper.mode = layer_core::TaperMode::Off;
    eng.set_brush(pencil).unwrap();
    let d2 = mk_ev(3, PenPhase::Down, 220.0, 256.0);
    eng.capture_queued_contact(d2);
    input.push(d2).unwrap();
    input.push(mk_ev(4, PenPhase::Move, 256.0, 256.0)).unwrap();
    input.push(mk_ev(5, PenPhase::Up, 292.0, 256.0)).unwrap();

    pump(&mut eng);
    assert_eq!(eng.undo_len(), 2);
    let over_giant = center_px(&mut eng);
    assert!(over_giant[2] > over_giant[0] && over_giant[3] > 200, "blue Pencil must paint over red giant: {over_giant:?}");

    assert!(eng.undo().unwrap());
    pump(&mut eng);
    let giant_only = center_px(&mut eng);
    assert!(giant_only[0] > 200 && giant_only[2] < 120, "undo must restore red giant: {giant_only:?}");

    assert!(eng.undo().unwrap());
    pump(&mut eng);
    assert_eq!(center_px(&mut eng), blank, "second undo must restore blank");

    assert!(eng.redo().unwrap());
    pump(&mut eng);
    assert_eq!(center_px(&mut eng), giant_only, "redo must restore published giant");

    let capture = eng.capture_artwork(1).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut bytes = Vec::new();
    layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)
        .unwrap()
        .write(&mut bytes, &cancel)
        .unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
        layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap()
    else {
        panic!("expected saved artwork");
    };
    let reopened = layer_core::Document::from_artwork(artwork).unwrap();
    let mut r2 = WgpuRasterizer::new_native_headless(reopened.composition().color).unwrap();
    r2.resize_surface(extent[0], extent[1]).unwrap();
    let (_tx2, mut eng2) = {
        let (tx, rx) = input_queue(32);
        (tx, CanvasEngine::new(r2, reopened, rx, view, transform).unwrap())
    };
    pump(&mut eng2);
    assert_eq!(center_px(&mut eng2), giant_only, "saved and reopened giant must match");

    let durable_rev = eng.document().target_raster(target).unwrap().identity();
    let mut green_giant = giant;
    green_giant.color_rgba_linear = [0.05, 0.9, 0.1, 1.0];
    eng.set_brush(green_giant).unwrap();
    let d3 = mk_ev(6, PenPhase::Down, 256.0, 256.0);
    eng.capture_queued_contact(d3);
    input.push(d3).unwrap();
    input.push(mk_ev(7, PenPhase::Move, 264.0, 256.0)).unwrap();
    eng.render_frame().unwrap();
    eng.discard_unsubmitted_input();
    pump(&mut eng);
    assert_eq!(eng.document().target_raster(target).unwrap().identity(), durable_rev);
    assert_eq!(center_px(&mut eng), giant_only, "loss before publication must leave only durable giant paint");
}

#[test]
fn pooled_contact_live_color_change_red_to_blue_matches_ordinary_undo_save_and_reopen() {
    use layer_core::StrokeInk;
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    struct OrdinaryPath(WgpuRasterizer);
    impl CanvasRenderer for OrdinaryPath {
        type Error = <WgpuRasterizer as CanvasRenderer>::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { self.0.wet_status() }
        fn end_wash(&mut self, target: SourceTarget, pending: layer_core::raster::RasterIdentity) { self.0.end_wash(target, pending); }
        fn set_display_rate(&mut self, hertz: u32) { self.0.set_display_rate(hertz); }
        fn is_preparation_pending(error: &Self::Error) -> bool { WgpuRasterizer::is_preparation_pending(error) }
        fn is_memory_refusal(error: &Self::Error) -> bool { WgpuRasterizer::is_memory_refusal(error) }
        fn is_renderer_unavailable(error: &Self::Error) -> bool { WgpuRasterizer::is_renderer_unavailable(error) }
        fn document_color(&self) -> layer_core::color::DocumentColor { self.0.document_color() }
        fn supports_tiled_sources(&self) -> bool { false }
        fn supports_raster_damage(&self) -> bool { self.0.supports_raster_damage() }
        fn submission_turn(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<Self::Error> {
            self.0.submission_turn(packet, preview)
        }
        fn submit_ready(&mut self, ready: layer_render::ReadySubmission, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            self.0.submit_ready(ready, packet)
        }
        fn submit_when_ready(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> std::task::Poll<Result<(), Self::Error>> {
            self.0.submit_when_ready(packet, preview)
        }
        fn poll_pending(&mut self, view: ViewState) -> Result<(), Self::Error> { self.0.poll_pending(view) }
        fn has_pending_submission(&self) -> bool { self.0.has_pending_submission() }
        fn set_stamp_display(&mut self, display: layer_render::StampDisplay) { self.0.set_stamp_display(display); }
        fn cancel_active_stamp(&mut self, target: SourceTarget, stroke_id: layer_core::StrokeId) { self.0.cancel_active_stamp(target, stroke_id); }
        fn set_working_layer(&mut self, layer: Option<layer_core::OccurrenceHandle>) { self.0.set_working_layer(layer); }
        fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { self.0.take_refused_stroke() }
        fn can_submit(&self) -> bool { self.0.can_submit() }
        fn can_capture_raster(&self) -> bool { self.0.can_capture_raster() }
        fn next_frame(&self) -> layer_render::FrameDemand { self.0.next_frame() }
        fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error> { self.0.resize_surface(width, height) }
        fn prepare_asset(&mut self, asset: &AssetId, image: HostImage<'_>) -> Result<(), Self::Error> { self.0.prepare_asset(asset, image) }
        fn release_asset(&mut self, asset: &AssetId) { self.0.release_asset(asset); }
        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> { self.0.submit(packet) }
        fn retire_stroke_sources(&mut self) { self.0.retire_stroke_sources(); }
        fn take_retouch_miss(&mut self) -> Option<layer_core::StrokeId> { self.0.take_retouch_miss() }
    }

    let extent = [768u32, 512];
    let make_doc = || {
        layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames {
                paint: "Paint".into(),
                paper: "Paper".into(),
            },
        )
    };
    let doc_pooled = make_doc();
    let doc_ord = make_doc();
    let view = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let transform = ViewTransform {
        revision: 1,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    let mut r_pooled = WgpuRasterizer::new_native_headless(doc_pooled.composition().color).unwrap();
    r_pooled.resize_surface(extent[0], extent[1]).unwrap();
    let (mut in_pooled, mut eng_pooled) = {
        let (tx, rx) = input_queue(256);
        (tx, CanvasEngine::new(r_pooled, doc_pooled, rx, view, transform).unwrap())
    };
    eng_pooled
        .set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() })
        .unwrap();

    let mut r_ord = WgpuRasterizer::new_native_headless(doc_ord.composition().color).unwrap();
    r_ord.resize_surface(extent[0], extent[1]).unwrap();
    let (mut in_ord, mut eng_ord) = {
        let (tx, rx) = input_queue(256);
        (tx, CanvasEngine::new(OrdinaryPath(r_ord), doc_ord, rx, view, transform).unwrap())
    };
    eng_ord
        .set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() })
        .unwrap();

    let pump_pooled = |e: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            e.render_frame().unwrap();
            e.backend_mut().wait_idle().unwrap();
            let _ = e.poll_stamp_publication().unwrap();
            if !e.has_pending_input()
                && !e.has_pending_document_edits()
                && !e.has_active_stroke()
                && !matches!(
                    e.frame_demand(),
                    layer_render::FrameDemand::Work | layer_render::FrameDemand::Animate
                )
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "pooled engine failed to settle");
            std::thread::sleep(Duration::from_millis(2));
        }
        e.render_frame().unwrap();
        e.backend_mut().wait_idle().unwrap();
    };
    let pump_ord = |e: &mut CanvasEngine<OrdinaryPath>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            e.render_frame().unwrap();
            e.backend_mut().0.wait_idle().unwrap();
            let _ = e.poll_stamp_publication().unwrap();
            if !e.has_pending_input()
                && !e.has_pending_document_edits()
                && !e.has_active_stroke()
                && !matches!(
                    e.frame_demand(),
                    layer_render::FrameDemand::Work | layer_render::FrameDemand::Animate
                )
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "ordinary engine failed to settle");
            std::thread::sleep(Duration::from_millis(2));
        }
        e.render_frame().unwrap();
        e.backend_mut().0.wait_idle().unwrap();
    };
    let mk_ev = |seq: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        sequence: seq,
        timestamp_ns: seq * 8_000_000,
        device_id: 1,
        tool: ToolKind::Pen,
        phase,
        surface_position: layer_core::Point { x, y },
        pressure: 1.0,
        distance: 0.0,
        tilt_radians: [0.0, 0.0],
        twist_radians: 0.0,
        view_revision: 1,
        flags: SampleFlags::PRIMARY,
    };

    pump_pooled(&mut eng_pooled);
    pump_ord(&mut eng_ord);
    let blank = eng_pooled.backend_mut().readback_srgb_rgba8().unwrap();

    let red = [0.88f32, 0.12, 0.10, 1.0];
    let blue = [0.08f32, 0.24, 0.90, 1.0];
    let red_color = RgbColor::from_linear(RgbSpace::Srgb, red).unwrap();
    let blue_color = RgbColor::from_linear(RgbSpace::Srgb, blue).unwrap();

    let mut giant = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    giant.diameter = layer_engine::POOLED_ABOVE_PX + 1.0;
    giant.opacity = 0.75;
    giant.flow = 0.55;
    giant.color_rgba_linear = red;
    giant.stabilization.strength = 0.0;
    giant.taper.mode = layer_core::TaperMode::Off;

    eng_pooled.set_brush(giant.clone()).unwrap();
    eng_pooled.set_paint_color(red_color);
    eng_ord.set_brush(giant.clone()).unwrap();
    eng_ord.set_paint_color(red_color);

    let subs_pooled = eng_pooled.backend().metrics().submissions;
    let subs_ord = eng_ord.backend().0.metrics().submissions;
    let d1 = mk_ev(1, PenPhase::Down, 180.0, 256.0);
    let m1 = mk_ev(2, PenPhase::Move, 260.0, 256.0);
    eng_pooled.capture_queued_contact(d1);
    in_pooled.push(d1).unwrap();
    in_pooled.push(m1).unwrap();
    eng_ord.capture_queued_contact(d1);
    in_ord.push(d1).unwrap();
    in_ord.push(m1).unwrap();

    let prefix_deadline = std::time::Instant::now() + Duration::from_secs(30);
    while eng_pooled.has_pending_input()
        || eng_pooled.backend().metrics().submissions == subs_pooled
        || eng_pooled.backend().has_pending_submission()
        || eng_ord.has_pending_input()
        || eng_ord.backend().0.metrics().submissions == subs_ord
        || eng_ord.backend().0.has_pending_submission()
    {
        eng_pooled.render_frame().unwrap();
        eng_pooled.backend_mut().wait_idle().unwrap();
        eng_ord.render_frame().unwrap();
        eng_ord.backend_mut().0.wait_idle().unwrap();
        assert!(std::time::Instant::now() < prefix_deadline, "prefix frames did not submit");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(eng_pooled.has_active_stroke() && !eng_pooled.has_pending_document_edits());
    assert!(eng_ord.has_active_stroke() && !eng_ord.has_pending_document_edits());

    let blue_ink = StrokeInk {
        color: blue,
        ..StrokeInk::from_brush(&giant)
    };
    let m2 = mk_ev(3, PenPhase::Move, 520.0, 256.0);
    let u = mk_ev(4, PenPhase::Up, 580.0, 256.0);
    in_pooled.push(m2).unwrap();
    eng_pooled.queue_ink_change(m2, blue_ink);
    in_pooled.push(u).unwrap();
    in_ord.push(m2).unwrap();
    eng_ord.queue_ink_change(m2, blue_ink);
    in_ord.push(u).unwrap();

    pump_pooled(&mut eng_pooled);
    pump_ord(&mut eng_ord);

    assert_eq!(eng_pooled.undo_len(), 1);
    assert_eq!(eng_ord.undo_len(), 1);
    assert_eq!(eng_pooled.take_used_colors().collect::<Vec<_>>(), vec![blue_color]);
    assert_eq!(eng_ord.take_used_colors().collect::<Vec<_>>(), vec![blue_color]);

    let pooled_rgba = eng_pooled.backend_mut().readback_srgb_rgba8().unwrap();
    let ord_rgba = eng_ord.backend_mut().0.readback_srgb_rgba8().unwrap();
    assert_eq!(pooled_rgba.len(), ord_rgba.len());
    let mut max_diff = 0i32;
    let mut worst_px = 0usize;
    for (i, (a, b)) in pooled_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ord_rgba.as_chunks::<4>().0.iter())
        .enumerate()
    {
        let d = (0..4).map(|c| (i32::from(a[c]) - i32::from(b[c])).abs()).max().unwrap();
        if d > max_diff {
            max_diff = d;
            worst_px = i;
        }
    }
    assert!(
        max_diff <= 1,
        "pooled red->blue differs from ordinary by {max_diff} at px {worst_px}: pooled={:?} ord={:?}",
        &pooled_rgba[worst_px * 4..worst_px * 4 + 4],
        &ord_rgba[worst_px * 4..worst_px * 4 + 4],
    );
    let mid = ((256 * extent[0] + 384) * 4) as usize;
    assert!(
        pooled_rgba[mid] > 80 && pooled_rgba[mid + 2] > 120 && pooled_rgba[mid + 3] > 180,
        "expected blended red+blue pixels at center, got {:?}",
        &pooled_rgba[mid..mid + 4],
    );

    let capture = eng_pooled.capture_artwork(1).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut bytes = Vec::new();
    layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)
        .unwrap()
        .write(&mut bytes, &cancel)
        .unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
        layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap()
    else {
        panic!("expected saved artwork");
    };
    let reopened = layer_core::Document::from_artwork(artwork).unwrap();
    let mut r_reopen = WgpuRasterizer::new_native_headless(reopened.composition().color).unwrap();
    r_reopen.resize_surface(extent[0], extent[1]).unwrap();
    let (_tx_reopen, mut eng_reopen) = {
        let (tx, rx) = input_queue(32);
        (tx, CanvasEngine::new(r_reopen, reopened, rx, view, transform).unwrap())
    };
    pump_pooled(&mut eng_reopen);
    assert_eq!(
        eng_reopen.backend_mut().readback_srgb_rgba8().unwrap(),
        pooled_rgba,
        "saved and reopened red->blue giant stroke must match"
    );

    assert!(eng_pooled.undo().unwrap());
    pump_pooled(&mut eng_pooled);
    assert_eq!(
        eng_pooled.backend_mut().readback_srgb_rgba8().unwrap(),
        blank,
        "one Undo must restore the blank canvas"
    );
}

#[test]
fn pooled_contact_memory_refusal_at_promotion_keeps_prefix_used_color_and_next_stroke() {
    use layer_core::StrokeInk;
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let doc_extent = [2048u32, 2048];
    let extent = [512u32, 512];
    let doc = layer_core::Document::new(
        layer_core::authored::PortableId::random(),
        doc_extent[0],
        doc_extent[1],
        layer_core::DocumentNames {
            paint: "Paint".into(),
            paper: "Paper".into(),
        },
    );
    let view = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let transform = ViewTransform {
        revision: 1,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(2 << 30),
        override_bytes: Some(2 << 30),
        ..Default::default()
    });
    let roomy = layer_core::DeviceMemoryFacts {
        budget_bytes: Some(512 << 20),
        ..Default::default()
    };
    let mut renderer = *WgpuRasterizer::new_native_headless_in(
        doc.composition().color,
        roomy,
        budget.clone(),
    )
    .unwrap();
    let device = renderer.renderer_factory().memory_device();
    renderer.resize_surface(extent[0], extent[1]).unwrap();
    let (mut input, mut eng) = {
        let (tx, rx) = input_queue(256);
        (tx, CanvasEngine::new(renderer, doc, rx, view, transform).unwrap())
    };
    eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

    let pump = |e: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            e.render_frame().unwrap();
            e.backend_mut().wait_idle().unwrap();
            let _ = e.poll_stamp_publication().unwrap();
            if !e.has_pending_input()
                && !e.has_pending_document_edits()
                && !e.has_active_stroke()
                && !matches!(
                    e.frame_demand(),
                    layer_render::FrameDemand::Work | layer_render::FrameDemand::Animate
                )
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "engine failed to settle");
            std::thread::sleep(Duration::from_millis(2));
        }
        e.render_frame().unwrap();
        e.backend_mut().wait_idle().unwrap();
    };
    let center_px = |e: &mut CanvasEngine<WgpuRasterizer>| -> [u8; 4] {
        let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
        let idx = ((256 * doc_extent[0] + 256) * 4) as usize;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    };
    let mk_ev = |seq: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        sequence: seq,
        timestamp_ns: seq * 8_000_000,
        device_id: 1,
        tool: ToolKind::Pen,
        phase,
        surface_position: layer_core::Point { x, y },
        pressure: 1.0,
        distance: 0.0,
        tilt_radians: [0.0, 0.0],
        twist_radians: 0.0,
        view_revision: 1,
        flags: SampleFlags::PRIMARY,
    };

    pump(&mut eng);

    let red = [0.88f32, 0.12, 0.10, 1.0];
    let blue = [0.08f32, 0.24, 0.90, 1.0];
    let green = [0.10f32, 0.82, 0.18, 1.0];
    let red_color = RgbColor::from_linear(RgbSpace::Srgb, red).unwrap();
    let green_color = RgbColor::from_linear(RgbSpace::Srgb, green).unwrap();

    let mut giant = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    giant.diameter = layer_engine::POOLED_ABOVE_PX + 1.0;
    giant.opacity = 0.85;
    giant.flow = 1.0;
    giant.color_rgba_linear = red;
    giant.stabilization.filter = layer_core::InputFilter::Causal;
    giant.stabilization.strength = 0.0;
    giant.taper.mode = layer_core::TaperMode::Off;
    eng.set_brush(giant.clone()).unwrap();
    eng.set_paint_color(red_color);

    let subs_before = eng.backend().metrics().submissions;
    let d1 = mk_ev(1, PenPhase::Down, 180.0, 256.0);
    let m1a = mk_ev(2, PenPhase::Move, 260.0, 256.0);
    let m1b = mk_ev(3, PenPhase::Move, 260.0, 256.0);
    eng.capture_queued_contact(d1);
    input.push(d1).unwrap();
    input.push(m1a).unwrap();
    input.push(m1b).unwrap();
    let prefix_deadline = std::time::Instant::now() + Duration::from_secs(30);
    while eng.has_pending_input()
        || eng.backend().metrics().submissions == subs_before
        || eng.backend().has_pending_submission()
    {
        eng.render_frame().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        assert!(std::time::Instant::now() < prefix_deadline, "red prefix frame did not submit");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(eng.has_active_stroke() && !eng.has_pending_document_edits());
    assert_eq!(eng.metrics().stroke_memory_refusals, 0);
    let red_prefix_rgba = eng.backend_mut().readback_srgb_rgba8().unwrap();
    let red_center = center_px(&mut eng);
    assert!(
        red_center[0] > 200 && red_center[0] > red_center[2].saturating_add(30) && red_center[3] == 255,
        "red prefix must draw before promotion refusal: {red_center:?}"
    );

    budget.flush_reports();
    let snap = budget
        .snapshot()
        .devices
        .into_iter()
        .find(|d| d.device == device)
        .unwrap();
    budget.update_device(
        device,
        layer_core::DeviceMemoryFacts {
            fixed_bytes: snap.limit_bytes,
            ..roomy
        },
    );
    budget.flush_reports();

    let blue_ink = StrokeInk {
        color: blue,
        ..StrokeInk::from_brush(&giant)
    };
    let m2 = mk_ev(4, PenPhase::Move, 420.0, 256.0);
    let u1 = mk_ev(5, PenPhase::Up, 480.0, 256.0);
    input.push(m2).unwrap();
    eng.queue_ink_change(m2, blue_ink);
    input.push(u1).unwrap();

    let refusal_deadline = std::time::Instant::now() + Duration::from_secs(30);
    while eng.metrics().stroke_memory_refusals == 0 {
        eng.render_frame().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        let _ = eng.poll_stamp_publication().unwrap();
        assert!(
            std::time::Instant::now() < refusal_deadline,
            "promotion under exhausted budget did not trigger memory refusal"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(eng.metrics().stroke_memory_refusals, 1);

    budget.update_device(device, roomy);
    budget.flush_reports();
    pump(&mut eng);

    assert_eq!(eng.undo_len(), 1);
    assert_eq!(
        eng.take_used_colors().collect::<Vec<_>>(),
        vec![red_color],
        "Used color must be the last color really drawn (red), not the refused blue"
    );
    let after_refusal_rgba = eng.backend_mut().readback_srgb_rgba8().unwrap();
    let (max_diff, worst_px) = after_refusal_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(red_prefix_rgba.as_chunks::<4>().0.iter())
        .enumerate()
        .map(|(i, (a, b))| {
            let d = (0..4)
                .map(|c| (i32::from(a[c]) - i32::from(b[c])).abs())
                .max()
                .unwrap();
            (d, i)
        })
        .max_by_key(|&(d, _)| d)
        .unwrap_or((0, 0));
    assert!(
        max_diff <= 1,
        "paint drawn before promotion refusal must stay unchanged (max_diff={max_diff} at px {worst_px}: before={:?} after={:?}, center before={red_center:?} after={:?})",
        &red_prefix_rgba[worst_px * 4..worst_px * 4 + 4],
        &after_refusal_rgba[worst_px * 4..worst_px * 4 + 4],
        center_px(&mut eng),
    );

    let mut next_brush = giant;
    next_brush.color_rgba_linear = green;
    next_brush.opacity = 1.0;
    next_brush.flow = 1.0;
    eng.set_brush(next_brush).unwrap();
    eng.set_paint_color(green_color);
    let d2 = mk_ev(6, PenPhase::Down, 256.0, 256.0);
    eng.capture_queued_contact(d2);
    input.push(d2).unwrap();
    input.push(mk_ev(7, PenPhase::Up, 264.0, 256.0)).unwrap();
    pump(&mut eng);

    assert_eq!(eng.metrics().stroke_memory_refusals, 1);
    assert_eq!(eng.undo_len(), 2);
    assert_eq!(eng.take_used_colors().collect::<Vec<_>>(), vec![green_color]);
    let after_next = center_px(&mut eng);
    assert!(
        after_next[1] > 180 && after_next[1] > after_next[0] && after_next[3] > 200,
        "next stroke after refusal must paint cleanly: {after_next:?}"
    );
}

#[test]
fn pen_down_during_sharpening_then_nothing_or_cancel_still_sharpens() {
    let extent = [1024u32, 512];
    let harness = QuietWorker::start(extent, false);
    let report = harness.worker.report.clone();
    let mut session = layer_ui::UiSession::new(harness.worker, harness.document, extent, layer_ui::Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ActualPixels }).unwrap();
    let layer_id = layer_ui::occurrence_token(session.engine().document().working.occurrence.unwrap());
    let doc_snap = session.engine().document().clone();
    let brush_snap = session.engine().brush().clone();
    session.renderer_mut().prepare_startup(doc_snap, brush_snap, false).unwrap();

    let mut tick = 1u64;
    let pump_until_settled = |session: &mut layer_ui::UiSession<RenderWorker>, tick: &mut u64, require_ready: bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let ready = !require_ready
                || session.engine().backend().paint_ready(session.engine().document(), session.engine().brush(), false);
            if !ready || session.frame_demand() != FrameDemand::Wait {
                *tick += 1;
                let ns = *tick * 16_000_000;
                let _ = session.frame(ns, ns).unwrap();
            }
            let ready = !require_ready
                || session.engine().backend().paint_ready(session.engine().document(), session.engine().brush(), false);
            if ready
                && session.renderer_mut().showing_drawing()
                && session.renderer_mut().frames_idle()
                && session.renderer_mut().next_frame() == FrameDemand::Wait
                && session.frame_demand() == FrameDemand::Wait
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "canvas failed to sharpen and settle: ready={ready} showing={} idle={} handled={}/{} in_flight={} pending={} settled={} worker={:?} session={:?}",
                session.renderer_mut().showing_drawing(),
                session.renderer_mut().frames_idle(),
                report.handled.load(Ordering::Acquire),
                report.sent.load(Ordering::Acquire),
                session.renderer_mut().undrawn_frames(),
                report.pending_work.load(Ordering::Acquire),
                report.settled.load(Ordering::Acquire),
                session.renderer_mut().next_frame(),
                session.frame_demand(),
            );
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
        }
    };
    pump_until_settled(&mut session, &mut tick, true);

    let send_pen = |session: &mut layer_ui::UiSession<RenderWorker>, seq: u64, phase: layer_engine::PenPhase, flags: layer_engine::SampleFlags, pos: [f32; 2]| {
        let m = session.state().camera.document_to_surface();
        let sp = layer_core::Point { x: m[0] * pos[0] + m[2] * pos[1] + m[4], y: m[1] * pos[0] + m[3] * pos[1] + m[5] };
        session.pen(layer_engine::PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: seq * 16_000_000,
            view_revision: session.state().camera.revision,
            surface_position: sp,
            pressure: 1.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags,
        });
    };

    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::Lock { id: layer_id, value: true } }).unwrap();
    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ZoomOut }).unwrap();
    tick += 1;
    let ns = tick * 16_000_000;
    let _ = session.frame(ns, ns).unwrap();
    let draw_before = session.renderer_mut().last_draw();
    assert!(draw_before > 0);
    send_pen(&mut session, 1, layer_engine::PenPhase::Down,
        layer_engine::SampleFlags(layer_engine::SampleFlags::PRIMARY.0 | layer_engine::SampleFlags::PREDICTED.0), [512., 256.]);
    send_pen(&mut session, 2, layer_engine::PenPhase::Down,
        layer_engine::SampleFlags(layer_engine::SampleFlags::PRIMARY.0 | layer_engine::SampleFlags::CORRECTION.0), [512., 256.]);
    assert_eq!(report.yield_cutoff.load(Ordering::Acquire), 0);

    send_pen(&mut session, 3, layer_engine::PenPhase::Down, layer_engine::SampleFlags::PRIMARY, [512., 256.]);
    assert_eq!(report.yield_cutoff.load(Ordering::Acquire), draw_before);
    pump_until_settled(&mut session, &mut tick, false);
    assert!(session.renderer_mut().last_draw() > draw_before);
    send_pen(&mut session, 4, layer_engine::PenPhase::Up, layer_engine::SampleFlags::PRIMARY, [512., 256.]);
    pump_until_settled(&mut session, &mut tick, false);

    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::Lock { id: layer_id, value: false } }).unwrap();
    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ActualPixels }).unwrap();
    tick += 1;
    let ns = tick * 16_000_000;
    let _ = session.frame(ns, ns).unwrap();
    let draw_cancel = session.renderer_mut().last_draw();
    assert!(draw_cancel > draw_before);
    send_pen(&mut session, 5, layer_engine::PenPhase::Down, layer_engine::SampleFlags::PRIMARY, [512., 256.]);
    assert_eq!(report.yield_cutoff.load(Ordering::Acquire), draw_cancel);
    send_pen(&mut session, 6, layer_engine::PenPhase::Cancel, layer_engine::SampleFlags::PRIMARY, [512., 256.]);
    pump_until_settled(&mut session, &mut tick, false);
    assert!(session.renderer_mut().last_draw() > draw_cancel);

    let retirement = session.renderer_mut().stop();
    let stop_until = std::time::Instant::now() + Duration::from_secs(5);
    while !retirement.is_complete() && std::time::Instant::now() < stop_until {
        std::thread::sleep(Duration::from_millis(5));
    }
}
