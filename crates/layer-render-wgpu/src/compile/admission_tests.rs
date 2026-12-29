use super::*;

fn declare(queue: &mut Queue<()>, owner: u64, key: usize, class: Class) {
    queue.submit(
        Key::Recipe(key),
        Demand {
            owner,
            generation: (!class.required()).then_some(queue.owners[&owner].generation),
            class,
            wait: class.required(),
        },
        true,
        || (),
    );
}

#[test]
fn quiet_intervals_and_every_active_owner_control_optional_admission() {
    let mut queue = Queue::<()>::new(2);
    let first = queue.owner();
    let second = queue.owner();
    let now = Instant::now();
    queue.last_activity = Some(now);
    for class in [Class::Required, Class::Validation, Class::Ordered] {
        assert!(queue.allows(class, now));
    }
    for class in [Class::Visible, Class::Anticipated, Class::Background] {
        assert!(!queue.allows(class, now + QUIET - Duration::from_nanos(1)));
        assert_eq!(queue.allows(class, now + QUIET), class == Class::Visible);
        assert!(queue.allows(class, now + BACKGROUND_QUIET));
    }
    queue.owners.get_mut(&second).unwrap().speculative_idle = false;
    assert!(queue.allows(Class::Visible, now + BACKGROUND_QUIET));
    assert!(!queue.allows(Class::Anticipated, now + BACKGROUND_QUIET));
    queue.owners.get_mut(&first).unwrap().idle = false;
    assert!(!queue.allows(Class::Visible, now + BACKGROUND_QUIET));
    assert!(queue.allows(Class::Required, now));
    assert!(queue.allows(Class::Ordered, now));
}

#[test]
fn ordered_runs_immediately_after_required_without_idle_or_blocking_required() {
    let mut queue = Queue::<()>::new(2);
    let owner = queue.owner();
    let now = Instant::now();
    queue.last_activity = Some(now);
    queue.owners.get_mut(&owner).unwrap().idle = false;
    queue.owners.get_mut(&owner).unwrap().speculative_idle = false;
    declare(&mut queue, owner, 1, Class::Visible);
    declare(&mut queue, owner, 2, Class::Ordered);
    declare(&mut queue, owner, 3, Class::Required);
    assert_eq!(queue.pending(owner), 1);
    let req = queue.take(now, true).unwrap();
    assert_eq!(req.key, Key::Recipe(3));
    assert!(queue.take(now, true).is_none());
    queue.finish(req.key, req.class, true, Ok(()));
    assert_eq!(queue.pending(owner), 0);
    let ord = queue.take(now, true).unwrap();
    assert_eq!(ord.key, Key::Recipe(2));
    assert_eq!(ord.class, Class::Ordered);
    declare(&mut queue, owner, 4, Class::Required);
    let urgent = queue.take(now, true).unwrap();
    assert_eq!(urgent.key, Key::Recipe(4));
    queue.finish(urgent.key, urgent.class, true, Ok(()));
    queue.finish(ord.key, ord.class, true, Ok(()));
    assert!(queue.take(now, true).is_none());
}

#[test]
fn quiet_only_compiles_name_when_they_become_eligible_after_required_work() {
    let start = Instant::now();
    let after = |classes: &[Class], idle: bool, speculative: bool| {
        let mut queue = Queue::<()>::new(2);
        let owner = queue.owner();
        declare(&mut queue, owner, 0, Class::Required);
        let required = queue.take(start, true).unwrap();
        for (key, &class) in classes.iter().enumerate() {
            declare(&mut queue, owner, key + 1, class);
        }
        queue.finish(required.key, required.class, true, Ok(()));
        queue.last_activity = Some(start);
        let state = queue.owners.get_mut(&owner).unwrap();
        (state.idle, state.speculative_idle) = (idle, speculative);
        queue
    };
    let mut stranded = Vec::new();
    for classes in [&[Class::Visible][..], &[Class::Anticipated], &[Class::Background], &[Class::Background, Class::Visible]] {
        for (idle, speculative) in [(true, true), (true, false), (false, true), (false, false)] {
            for elapsed in [Duration::ZERO, QUIET / 2, QUIET, BACKGROUND_QUIET / 2, BACKGROUND_QUIET] {
                let now = start + elapsed;
                if after(classes, idle, speculative).take(now, true).is_some() {
                    continue;
                }
                let wake = after(classes, idle, speculative).wake_in(now);
                let eventually = after(classes, idle, speculative).take(now + BACKGROUND_QUIET * 4, true).is_some();
                let woken = wake.is_some_and(|delay| {
                    after(classes, idle, speculative).take(now + delay, true).is_some()
                        && after(classes, idle, speculative).take(now + delay - Duration::from_nanos(1), true).is_none()
                });
                if woken != eventually || wake.is_some() != eventually {
                    stranded.push((classes, idle, speculative, elapsed, wake));
                }
            }
        }
    }
    assert!(stranded.is_empty(), "quiet-only compiles that time alone admits must name that time: {stranded:?}");
}

#[test]
fn required_work_uses_reserved_capacity_during_one_optional_compile() {
    let mut queue = Queue::<()>::new(2);
    let owner = queue.owner();
    let now = Instant::now();
    declare(&mut queue, owner, 1, Class::Background);
    let optional = queue.take(now, true).unwrap();
    declare(&mut queue, owner, 2, Class::Anticipated);
    assert!(queue.take(now, true).is_none());
    declare(&mut queue, owner, 3, Class::Required);
    let required = queue.take(now, true).unwrap();
    assert_eq!(required.key, Key::Recipe(3));
    declare(&mut queue, owner, 1, Class::Required);
    assert_eq!(queue.pending(owner), 2);
    queue.finish(required.key, required.class, true, Ok(()));
    assert!(queue.take(now + BACKGROUND_QUIET, true).is_none());
    queue.finish(optional.key, optional.class, true, Ok(()));
    assert_eq!(
        queue.take(now + BACKGROUND_QUIET * 2, true).unwrap().key,
        Key::Recipe(2)
    );
}

#[test]
fn browser_admission_keeps_every_freed_slot_busy_instead_of_waiting_for_a_batch() {
    let mut queue = browser_queue::<()>(Some(8.));
    let slots = queue.workers;
    assert_eq!(slots, 3, "a tablet with eight processor threads compiles three shaders at once");
    assert_eq!(browser_queue::<()>(None).workers, 1);
    let owner = queue.owner();
    let now = Instant::now();
    for key in 0..slots * 2 {
        declare(
            &mut queue,
            owner,
            key,
            if key % 3 == 0 {
                Class::Validation
            } else {
                Class::Required
            },
        );
    }
    declare(&mut queue, owner, slots * 2, Class::Background);
    let mut running = queue.admit(now, true);
    assert_eq!(
        running.len(),
        slots,
        "one admission fills every slot across required classes"
    );
    assert!(running.iter().all(|job| job.class.required()));
    assert!(queue.admit(now, true).is_empty());
    let mut admitted = slots;
    while admitted < slots * 2 {
        let done = running.remove(0);
        queue.finish(done.key, done.class, done.independent, Ok(()));
        let refill = queue.admit(now, true);
        assert_eq!(
            refill.len(),
            1,
            "each finished compile frees exactly one slot at once"
        );
        admitted += 1;
        running.extend(refill);
    }
    for done in running.drain(..) {
        queue.finish(done.key, done.class, done.independent, Ok(()));
    }
    let background = queue.admit(Instant::now() + BACKGROUND_QUIET, true);
    assert_eq!(
        background.iter().map(|job| job.key).collect::<Vec<_>>(),
        [Key::Recipe(slots * 2)]
    );
}

#[test]
fn selector_matches_fifo_model_across_promotions_cancellation_and_owner_drop() {
    #[derive(Clone, Copy)]
    enum Action {
        Declare(usize, usize, Class),
        Advance(usize),
        Drop(usize),
        Take,
    }
    #[derive(Clone, Copy)]
    struct Request {
        owner: usize,
        key: usize,
        class: Class,
        generation: u64,
    }
    let actions = [
        Action::Declare(0, 0, Class::Background),
        Action::Declare(1, 0, Class::Visible),
        Action::Declare(0, 0, Class::Required),
        Action::Declare(1, 1, Class::Validation),
        Action::Declare(0, 2, Class::Anticipated),
        Action::Advance(0),
        Action::Drop(1),
        Action::Take,
    ];
    for encoded in 0..actions.len().pow(5) {
        let mut queue = Queue::<()>::new(4);
        let owners = [queue.owner(), queue.owner()];
        let mut generations = [0; 2];
        let mut alive = [true; 2];
        let mut requests = Vec::<Request>::new();
        let mut entered = HashMap::<usize, (Class, usize)>::new();
        let now = Instant::now();
        let mut encoded = encoded;
        for sequence in 0..5 {
            let action = actions[encoded % actions.len()];
            encoded /= actions.len();
            match action {
                Action::Declare(owner, key, class) if alive[owner] => {
                    declare(&mut queue, owners[owner], key, class);
                    requests.push(Request {
                        owner,
                        key,
                        class,
                        generation: generations[owner],
                    });
                }
                Action::Advance(owner) if alive[owner] => {
                    generations[owner] += 1;
                    queue.owners.get_mut(&owners[owner]).unwrap().generation += 1;
                }
                Action::Drop(owner) => {
                    alive[owner] = false;
                    queue.owners.remove(&owners[owner]);
                }
                _ => {}
            }
            requests.retain(|r| {
                alive[r.owner] && (r.class.required() || r.generation == generations[r.owner])
            });
            entered.retain(|key, _| requests.iter().any(|r| r.key == *key));
            for request in &requests {
                let class = requests
                    .iter()
                    .filter(|r| r.key == request.key)
                    .map(|r| r.class)
                    .min()
                    .unwrap();
                let state = entered.entry(request.key).or_insert((class, sequence));
                if state.0 != class {
                    *state = (class, sequence);
                }
            }
            queue.refresh();
            let expected = entered
                .iter()
                .min_by_key(|(_, order)| **order)
                .map(|(key, _)| Key::Recipe(*key));
            assert_eq!(queue.selected(now, true), expected);
            if matches!(action, Action::Take)
                && let Some(job) = queue.take(now, true)
            {
                queue.finish(job.key, job.class, true, Ok(()));
                queue.last_activity = None;
                let Key::Recipe(key) = job.key else {
                    unreachable!()
                };
                requests.retain(|r| r.key != key);
                entered.remove(&key);
            }
        }
    }
}

#[test]
fn shared_inflight_warming_wakes_only_the_promoted_real_waiter() {
    let mut queue = Queue::<()>::new(2);
    let warm = queue.owner();
    let waiter = queue.owner();
    for owner in [warm, waiter] {
        queue.owners.get_mut(&owner).unwrap().wake = Some(Arc::new(|| {}));
    }
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner: warm,
            generation: Some(0),
            class: Class::Validation,
            wait: false,
        },
        true,
        || (),
    );
    let job = queue.take(Instant::now(), true).unwrap();
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner: waiter,
            generation: None,
            class: Class::Required,
            wait: true,
        },
        true,
        || panic!("shared recipe was recreated"),
    );
    queue.owners.get_mut(&waiter).unwrap().generation += 1;
    assert_eq!(queue.pending(waiter), 1);
    let owners = queue
        .finish(job.key, job.class, job.independent, Ok(()))
        .into_iter()
        .map(|(owner, _)| owner)
        .collect::<Vec<_>>();
    assert_eq!(owners, [waiter]);
    assert_eq!(queue.pending(waiter), 0);
}

#[test]
fn cancelled_warming_generation_does_not_wake_its_owner() {
    let mut queue = Queue::<()>::new(2);
    let owner = queue.owner();
    queue.owners.get_mut(&owner).unwrap().wake = Some(Arc::new(|| {}));
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner,
            generation: Some(0),
            class: Class::Validation,
            wait: false,
        },
        true,
        || (),
    );
    let job = queue.take(Instant::now(), true).unwrap();
    queue.owners.get_mut(&owner).unwrap().generation += 1;
    queue.refresh();
    assert!(
        queue
            .finish(job.key, job.class, job.independent, Ok(()))
            .is_empty()
    );
}

#[test]
fn validation_warming_does_not_reopen_readiness_but_real_promotion_does() {
    let mut queue = Queue::<()>::new(2);
    let owner = queue.owner();
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner,
            generation: Some(0),
            class: Class::Validation,
            wait: false,
        },
        true,
        || (),
    );
    assert_eq!(
        queue.pending(owner),
        0,
        "speculative validation must not revoke completed startup"
    );
    let job = queue.take(Instant::now(), true).unwrap();
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner,
            generation: None,
            class: Class::Validation,
            wait: true,
        },
        true,
        || panic!("shared recipe was recreated"),
    );
    assert_eq!(
        queue.pending(owner),
        1,
        "a real validation gate must remain pending"
    );
    queue.finish(job.key, job.class, job.independent, Ok(()));
    assert_eq!(queue.pending(owner), 0);
}

#[test]
fn web_compile_pacer_starts_at_most_one_per_frame_with_required_priority() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::AcqRel);
    }));
    let start = Instant::now();
    let mut now_ns = 1_000_000_000u64;
    let period_ns = 16_666_667u64;

    let slots = scheduler.slots();
    scheduler.declare_optional(100, start);
    for recipe in 0..slots {
        scheduler.declare_required(recipe, start);
    }
    assert!(wakes.load(Ordering::Acquire) > 0);

    scheduler.note_present(start);
    let (first, wake) = scheduler.step_frame(1, start, now_ns, false);
    let first = first.expect("first required compile starts on presented frame 1");
    assert_eq!(first.recipe, 0);
    assert!(first.required);
    assert_eq!(wake, CompileFrameWake::Idle);

    let (duplicate, duplicate_wake) = scheduler.step_frame(1, start, now_ns, false);
    assert_eq!(duplicate, None);
    assert_eq!(duplicate_wake, CompileFrameWake::Idle);

    let mut started = vec![first];
    for frame in 2..=slots as u64 {
        now_ns += period_ns;
        let now = start + Duration::from_nanos(period_ns * (frame - 1));
        let wakes_before = wakes.load(Ordering::Acquire);
        scheduler.note_present(now);
        assert!(wakes.load(Ordering::Acquire) > wakes_before);
        let (job, next) = scheduler.step_frame(frame, now, now_ns, false);
        let job = job.expect("one required compile starts per presented frame");
        assert!(job.required);
        assert_eq!(job.recipe, (frame - 1) as usize);
        started.push(job);
        assert_eq!(next, CompileFrameWake::Idle);
    }

    for job in started {
        assert!(scheduler.finish(job, start + Duration::from_millis(100)).is_empty());
    }
    let after_required = start + Duration::from_millis(100);
    now_ns += period_ns;
    scheduler.note_present(after_required);
    let (before_quiet, wake) = scheduler.step_frame(slots as u64 + 1, after_required, now_ns, false);
    assert_eq!(before_quiet, None);
    assert!(matches!(wake, CompileFrameWake::At(deadline) if deadline > now_ns));

    let after_quiet = Instant::now() + QUIET + Duration::from_millis(5);
    now_ns += (QUIET + Duration::from_millis(5)).as_nanos() as u64;
    let (optional, wake) = scheduler.step_frame(slots as u64 + 2, after_quiet, now_ns, false);
    let optional = optional.expect("optional compile starts after required work and quiet delay");
    assert_eq!(optional.recipe, 100);
    assert!(!optional.required);
    assert_eq!(wake, CompileFrameWake::Idle);
}

#[test]
fn web_compile_pacer_does_not_admit_on_unpresented_submit_turn_and_waits_for_post_request_present() {
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(|| {}));
    let start = Instant::now();
    let period_ns = 16_666_667u64;

    for _ in 0..3 {
        scheduler.note_present(start);
    }

    scheduler.declare_optional(50, start);
    for recipe in 1..=3 {
        scheduler.declare_required(recipe, start);
    }

    let (unpresented, wake) = scheduler.step_frame(10, start, 10 * period_ns, false);
    assert_eq!(unpresented, None, "turn with submits but no present after request must admit nothing");
    assert_eq!(wake, CompileFrameWake::NextFrame);

    scheduler.note_present(start);
    let (first, wake) = scheduler.step_frame(11, start, 11 * period_ns, false);
    let first = first.expect("first compile admits after post-request present");
    assert_eq!(first.recipe, 1);
    assert_eq!(wake, CompileFrameWake::Idle);

    let (same_present, _) = scheduler.step_frame(11, start, 11 * period_ns, false);
    assert_eq!(same_present, None);

    assert!(scheduler.finish(first, start).is_empty());

    let (first_quiet, wake) = scheduler.step_frame(12, start, 12 * period_ns, false);
    assert_eq!(first_quiet, None, "first unpresented turn after a compile admits nothing");
    assert_eq!(wake, CompileFrameWake::NextFrame);

    let (second_quiet, wake) = scheduler.step_frame(13, start, 13 * period_ns, false);
    let second_quiet = second_quiet.expect("two quiet turns admit one compile so idle queues never stall");
    assert_eq!(second_quiet.recipe, 2);
    assert_eq!(wake, CompileFrameWake::Idle);
    assert!(scheduler.finish(second_quiet, start).is_empty());

    let (blocked, wake) = scheduler.step_frame(14, start, 14 * period_ns, true);
    assert_eq!(blocked, None);
    assert_eq!(wake, CompileFrameWake::NextFrame);

    let (after_blocked_quiet_1, _) = scheduler.step_frame(15, start, 15 * period_ns, false);
    assert_eq!(after_blocked_quiet_1, None, "present_pending must reset quiet turns");

    scheduler.note_present(start);
    let (third, wake) = scheduler.step_frame(16, start, 16 * period_ns, false);
    let third = third.expect("present admits third compile");
    assert_eq!(third.recipe, 3);
    assert_eq!(wake, CompileFrameWake::Idle);
    assert!(scheduler.finish(third, start).is_empty());

    scheduler.note_present(start);
    scheduler.declare_required(50, start);
    let (promoted_before_present, wake) = scheduler.step_frame(17, start, 17 * period_ns, false);
    assert_eq!(promoted_before_present, None, "promoted optional recipe must wait for a post-promotion present");
    assert_eq!(wake, CompileFrameWake::NextFrame);

    scheduler.note_present(start);
    let (promoted_after_present, _) = scheduler.step_frame(18, start, 18 * period_ns, false);
    assert_eq!(promoted_after_present.map(|j| j.recipe), Some(50));
}

#[test]
fn web_compile_pacer_starts_one_per_present_while_every_frame_publishes_another_picture() {
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(|| {}));
    let now = Instant::now();
    for recipe in 1..=3 {
        scheduler.declare_required(recipe, now);
    }
    let started = [1u64, 2, 3, 4].map(|serial| {
        scheduler.note_present(now);
        scheduler.step_frame(serial, now, serial * 16_666_667, true).0.map(|job| job.recipe)
    });
    assert_eq!(started, [None, Some(1), Some(2), Some(3)]);
}

#[test]
fn web_compile_pacer_blocking_compile_delays_next_start_and_non_blocking_ramps_to_in_flight() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut blocking = web_pacer::WebCompileScheduler::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::AcqRel);
    }));
    let now = Instant::now();
    for recipe in 0..4 {
        blocking.declare_required(recipe, now);
    }

    let mut started_frames = Vec::new();
    for serial in 1..=4u64 {
        blocking.note_present(now);
        let (job, wake) = blocking.step_frame(serial, now, serial * 16_666_667, false);
        let job = job.expect("blocking compile starts on presented frame");
        started_frames.push((serial, job.recipe));
        assert_eq!(wake, CompileFrameWake::Idle);
        assert_eq!(blocking.in_flight(), 1);
        let wakes_before = wakes.load(Ordering::Acquire);
        assert!(blocking.finish(job, now).is_empty());
        assert_eq!(blocking.in_flight(), 0);
        if serial < 4 {
            assert!(wakes.load(Ordering::Acquire) > wakes_before);
            assert_eq!(blocking.step_frame(serial, now, serial * 16_666_667, false).0, None);
        }
    }
    assert_eq!(started_frames, vec![(1, 0), (2, 1), (3, 2), (4, 3)]);

    let chrome_wakes = Arc::new(AtomicUsize::new(0));
    let counter = chrome_wakes.clone();
    let mut non_blocking = web_pacer::WebCompileScheduler::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::AcqRel);
    }));
    let slots = non_blocking.slots();
    let total = slots + 4;
    for recipe in 0..total {
        non_blocking.declare_required(recipe, now);
    }
    let mut in_flight_jobs = Vec::new();
    for serial in 1..=(slots as u64) {
        let wakes_before = chrome_wakes.load(Ordering::Acquire);
        non_blocking.note_present(now);
        assert!(chrome_wakes.load(Ordering::Acquire) > wakes_before);
        let (job, wake) = non_blocking.step_frame(serial, now, serial * 16_666_667, false);
        in_flight_jobs.push(job.expect("non-blocking compiles ramp one per presented frame up to the slots"));
        assert_eq!(non_blocking.in_flight(), serial as usize);
        assert_eq!(wake, CompileFrameWake::Idle);
    }
    non_blocking.note_present(now);
    assert_eq!(
        non_blocking.step_frame((slots + 1) as u64, now, 500_000_000, false),
        (None, CompileFrameWake::Idle)
    );

    let mut serial = (slots + 2) as u64;
    while non_blocking.pending_required() > in_flight_jobs.len() {
        let wakes_before = chrome_wakes.load(Ordering::Acquire);
        let finished = in_flight_jobs.remove(0);
        assert!(non_blocking.finish(finished, now).is_empty());
        non_blocking.note_present(now);
        assert!(chrome_wakes.load(Ordering::Acquire) > wakes_before);
        let (next_job, _) = non_blocking.step_frame(serial, now, serial * 16_666_667, false);
        in_flight_jobs.push(next_job.expect("freed slot admits one job on next presented frame"));
        assert_eq!(non_blocking.in_flight(), slots);
        serial += 1;
    }
    for job in in_flight_jobs {
        assert!(non_blocking.finish(job, now).is_empty());
    }
    assert_eq!(non_blocking.pending_required(), 0);
}

#[test]
fn web_compile_pacer_idle_requests_frame_hidden_admits_unpaced_and_launch_completes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::AcqRel);
    }));
    let now = Instant::now();

    for recipe in 0..5 {
        scheduler.declare_required(recipe, now);
    }
    assert!(wakes.load(Ordering::Acquire) > 0);
    let mut completed_launch = 0usize;
    let mut serial = 1u64;
    while completed_launch < 5 {
        let (job, wake) = scheduler.step_frame(serial, now, serial * 16_666_667, false);
        assert!(scheduler.in_flight() <= 1, "launch quiet turns must keep at most one compile in flight");
        if let Some(job) = job {
            assert_eq!(wake, CompileFrameWake::Idle);
            assert!(scheduler.finish(job, now).is_empty());
            completed_launch += 1;
        } else {
            assert_eq!(wake, CompileFrameWake::NextFrame);
        }
        serial += 1;
        assert!(serial <= 12, "launch must complete via quiet turns before first surface present");
    }
    assert_eq!(scheduler.pending_required(), 0);

    for recipe in 10..10 + scheduler.slots() {
        scheduler.declare_required(recipe, now);
    }
    let unpaced = scheduler.set_hidden(true, now);
    assert_eq!(unpaced.len(), scheduler.slots());
    for job in unpaced {
        assert!(scheduler.finish(job, now).is_empty());
    }
    assert_eq!(scheduler.pending_required(), 0);

    assert!(scheduler.set_hidden(false, now).is_empty());
    scheduler.declare_required(20, now);
    scheduler.declare_required(21, now);
    scheduler.note_present(now);
    let (resumed, wake) = scheduler.step_frame(serial, now, 220_000_000, false);
    assert_eq!(resumed.map(|job| job.recipe), Some(20));
    assert_eq!(wake, CompileFrameWake::Idle);

    let first_driver = scheduler.replace_driver(Arc::new(|| {}));
    assert!(!scheduler.disable_driver(first_driver));
    scheduler.note_present(now);
    let (still_paced, _) = scheduler.step_frame(serial + 1, now, 240_000_000, false);
    assert_eq!(still_paced.map(|job| job.recipe), Some(21));
}

#[test]
fn web_compile_pacer_quiet_turns_wait_until_in_flight_settles() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::AcqRel);
    }));
    let now = Instant::now();
    let period_ns = 16_666_667u64;

    for recipe in 0..4 {
        scheduler.declare_required(recipe, now);
    }
    assert!(wakes.load(Ordering::Acquire) > 0);

    assert_eq!(scheduler.step_frame(1, now, period_ns, false), (None, CompileFrameWake::NextFrame));
    let (first, first_wake) = scheduler.step_frame(2, now, 2 * period_ns, false);
    let first = first.expect("second quiet turn with nothing in flight admits first compile");
    assert_eq!(first.recipe, 0);
    assert_eq!(scheduler.in_flight(), 1);

    let mut idle_wakes = vec![first_wake];
    for serial in 3..=8u64 {
        let (admitted, wake) = scheduler.step_frame(serial, now, serial * period_ns, false);
        assert_eq!(admitted, None, "quiet turn {serial} with a compile in flight must admit nothing");
        assert_eq!(scheduler.in_flight(), 1);
        idle_wakes.push(wake);
    }
    assert!(idle_wakes.into_iter().all(|wake| wake == CompileFrameWake::Idle));

    let wakes_before = wakes.load(Ordering::Acquire);
    assert!(scheduler.finish(first, now).is_empty());
    assert_eq!(scheduler.in_flight(), 0);
    assert!(wakes.load(Ordering::Acquire) > wakes_before);

    assert_eq!(
        scheduler.step_frame(9, now, 9 * period_ns, false),
        (None, CompileFrameWake::NextFrame)
    );
    let (second, wake) = scheduler.step_frame(10, now, 10 * period_ns, false);
    let second = second.expect("quiet turn pair after settle admits next compile");
    assert_eq!(second.recipe, 1);
    assert_eq!(wake, CompileFrameWake::Idle);
    assert_eq!(scheduler.in_flight(), 1);

    let wakes_before = wakes.load(Ordering::Acquire);
    scheduler.note_present(now);
    assert!(wakes.load(Ordering::Acquire) > wakes_before);
    let (on_present, wake) = scheduler.step_frame(11, now, 11 * period_ns, false);
    let on_present = on_present.expect("present-keyed admission still admits while another compile is in flight");
    assert_eq!(on_present.recipe, 2);
    assert_eq!(wake, CompileFrameWake::Idle);
    assert_eq!(scheduler.in_flight(), 2);

    for serial in 12..=14u64 {
        assert_eq!(
            scheduler.step_frame(serial, now, serial * period_ns, false),
            (None, CompileFrameWake::Idle)
        );
    }

    assert!(scheduler.finish(second, now).is_empty());
    assert_eq!(scheduler.in_flight(), 1);
    for serial in 15..=17u64 {
        assert_eq!(
            scheduler.step_frame(serial, now, serial * period_ns, false),
            (None, CompileFrameWake::Idle)
        );
    }

    let wakes_before = wakes.load(Ordering::Acquire);
    assert!(scheduler.finish(on_present, now).is_empty());
    assert_eq!(scheduler.in_flight(), 0);
    assert!(wakes.load(Ordering::Acquire) > wakes_before);

    assert_eq!(
        scheduler.step_frame(18, now, 18 * period_ns, false),
        (None, CompileFrameWake::NextFrame)
    );
    let (last, wake) = scheduler.step_frame(19, now, 19 * period_ns, false);
    let last = last.expect("quiet turn pair after last in-flight compile settles admits final recipe");
    assert_eq!(last.recipe, 3);
    assert_eq!(wake, CompileFrameWake::Idle);
    assert!(scheduler.finish(last, now).is_empty());
    assert_eq!(scheduler.pending_required(), 0);
}

#[test]
fn web_compile_pacer_starts_two_at_once_when_neither_the_picture_nor_the_pointer_moves() {
    let mut scheduler = web_pacer::WebCompileScheduler::new(Arc::new(|| {}));
    let start = Instant::now();
    for recipe in 0..9 {
        scheduler.declare_required(recipe, start);
    }
    let (mut serial, mut running) = (0, Vec::new());
    let mut starts = |scheduler: &mut web_pacer::WebCompileScheduler, now: Instant, pending: [bool; 3]| {
        while scheduler.in_flight() > 1 {
            scheduler.finish(running.remove(0), now);
        }
        pending.map(|present_pending| {
            serial += 1;
            let (started, _) = scheduler.step_frame(serial, now, 0, present_pending);
            running.extend(started);
            started.map(|job| job.recipe)
        })
    };
    let turns = [false; 3];

    let mut now = start + BACKGROUND_QUIET;
    assert_eq!(starts(&mut scheduler, now, turns), [None, Some(0), None]);
    scheduler.input(now);
    now += BACKGROUND_QUIET;
    assert_eq!(starts(&mut scheduler, now, turns), [None; 3], "one at a time until a picture is shown");

    scheduler.note_present(now);
    assert_eq!(starts(&mut scheduler, now, turns), [Some(1), None, None]);
    now += BACKGROUND_QUIET - Duration::from_millis(1);
    assert_eq!(starts(&mut scheduler, now, turns), [None; 3], "the picture may still move");
    now += Duration::from_millis(1);
    assert_eq!(starts(&mut scheduler, now, [true, true, true]), [None; 3], "a frame that waits to be shown goes first");
    assert_eq!(starts(&mut scheduler, now, turns), [None, Some(2), None]);
    assert_eq!(starts(&mut scheduler, now, turns), [Some(3), None, None], "a free place is taken on the next turn");

    scheduler.input(now);
    assert_eq!(starts(&mut scheduler, now, turns), [None; 3], "after input nothing starts beside a running compile");
    now += QUIET;
    assert_eq!(starts(&mut scheduler, now, turns), [None, Some(4), None]);
}
