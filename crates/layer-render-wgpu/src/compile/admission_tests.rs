use super::*;

fn declare(queue: &mut Queue<()>, owner: u64, key: usize, class: Class) {
    queue.submit(
        Key::Recipe(key),
        Demand {
            owner,
            generation: (!class.required()).then_some(queue.owners[&owner].generation),
            class,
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
    let mut queue = Queue::<()>::new(IN_FLIGHT);
    let owner = queue.owner();
    let now = Instant::now();
    for key in 0..IN_FLIGHT * 2 {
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
    declare(&mut queue, owner, IN_FLIGHT * 2, Class::Background);
    let mut running = queue.admit(now, true);
    assert_eq!(
        running.len(),
        IN_FLIGHT,
        "one admission fills every slot across required classes"
    );
    assert!(running.iter().all(|job| job.class.required()));
    assert!(queue.admit(now, true).is_empty());
    let mut admitted = IN_FLIGHT;
    while admitted < IN_FLIGHT * 2 {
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
        [Key::Recipe(IN_FLIGHT * 2)]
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
