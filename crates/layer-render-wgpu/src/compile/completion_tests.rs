use super::*;

const CLASSES:[Class;7]=[Class::Required,Class::StartupBrush,Class::Validation,Class::Ordered,Class::Visible,Class::Anticipated,Class::Background];

#[test]
fn every_compile_class_completes_but_wakes_only_real_waiters_and_required_failures() {
    let mut missing=Vec::new();
    for class in CLASSES {for failed in [false,true] {for (generation,wait) in [(None,true),(Some(0),true),(Some(0),false)] {
        let mut queue=Queue::<()>::new(1);
        let owner=queue.owner();
        let called=Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count=called.clone();
        queue.owners.get_mut(&owner).unwrap().wake=Some(Arc::new(move||{count.fetch_add(1,std::sync::atomic::Ordering::Relaxed);}));
        queue.submit(Key::Job(1),Demand {owner,generation,class,wait},false,||());
        let job=queue.take(Instant::now(),true).unwrap();
        let wakes=queue.finish(job.key,job.class,job.independent,if failed {Err(Failed::Durable("compile failure".into()))}else {Ok(())});
        assert!(!queue.entries.contains_key(&Key::Job(1)));
        assert_eq!(queue.check(owner).is_err(),failed && class.required());
        for (_,wake) in wakes {wake();}
        let actual=called.load(std::sync::atomic::Ordering::Relaxed);
        let expected=usize::from(wait || failed && class.required());
        if actual!=expected {missing.push((class,failed,generation,wait,actual,expected));}
    }}}
    assert!(missing.is_empty(),"compile completion wake classes differ: {missing:?}");
}

#[test]
fn an_optional_warming_failure_neither_wakes_nor_fails_its_owner() {
    for classes in [[Class::Background,Class::Visible],[Class::Visible,Class::Background]] {
        let mut queue=Queue::<()>::new(1);
        let owner=queue.owner();
        queue.owners.get_mut(&owner).unwrap().wake=Some(Arc::new(||{}));
        for class in classes {queue.submit(Key::Job(1),Demand {owner,generation:Some(0),class,wait:false},false,||());}
        let job=queue.take(Instant::now(),true).unwrap();
        assert!(queue.finish(job.key,job.class,job.independent,Err(Failed::Durable("compile failure".into()))).is_empty(),"{classes:?}");
        assert!(queue.check(owner).is_ok(),"{classes:?}");
    }
}

#[test]
fn stale_generations_and_retired_compile_owners_receive_no_completion() {
    for class in CLASSES {for retire in [false,true] {
        let mut queue=Queue::<()>::new(1);let owner=queue.owner();
        queue.owners.get_mut(&owner).unwrap().wake=Some(Arc::new(||panic!("a retired demand woke")));
        queue.submit(Key::Job(1),Demand {owner,generation:Some(0),class,wait:class == Class::StartupBrush},false,||());
        let job=queue.take(Instant::now(),true).unwrap();
        if retire {queue.owners.remove(&owner);}else {queue.owners.get_mut(&owner).unwrap().generation+=1;}
        assert!(queue.finish(job.key,job.class,job.independent,Err(Failed::Durable("stale failure".into()))).is_empty());
        assert!(queue.check(owner).is_ok());
        assert!(!queue.entries.contains_key(&Key::Job(1)));
    }}
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn compile_completion_before_wake_registration_remains_observable() {
    for failed in [false,true] {
        let scope=super::tests::scope(1);
        let (notify,completed)=std::sync::mpsc::channel();
        scope.set_wake(Arc::new(move||{let _=notify.send(());}));
        while completed.try_recv().is_ok() {}
        let id=scope.enqueue(Class::Required,move||if failed {Err("durable error".into())}else {Ok(())});
        completed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(scope.job_ready(id));assert_eq!(scope.check().is_err(),failed);
        let (notify,late)=std::sync::mpsc::channel();
        scope.set_wake(Arc::new(move||{let _=notify.send(());}));
        late.recv_timeout(Duration::from_secs(2)).expect("late registration must observe durable completion");
        assert!(scope.job_ready(id));assert_eq!(scope.check().is_err(),failed);
    }
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn queued_recipe_completed_by_another_executor_wakes_its_owner() {
    let scope=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    scope.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let batch=scope.batch();
    let recipe=Deferred::new(||31u32);
    assert!(!scope.require([&recipe],Class::Visible));
    pollster::block_on(scope.prepare_all([&recipe])).unwrap();
    assert!(recipe.ready());
    drop(batch);
    completed.recv_timeout(Duration::from_secs(2)).expect("the completed queued recipe must notify its owner");
    assert_eq!(*recipe.compile(),31);
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_failed_required_recipe_stays_unavailable_without_failing_early_or_late_owners() {
    let owner=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    owner.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let recipe=Deferred::<u32>::new(||panic!("durable recipe failure"));
    assert!(!owner.require([&recipe],Class::Required));
    completed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(recipe.error().unwrap().contains("durable recipe failure"));
    let late=owner.0.coordinator.scope().unwrap();
    let (notify,observed)=std::sync::mpsc::channel();
    late.set_wake(Arc::new(move||{let _=notify.send(());}));
    while observed.try_recv().is_ok() {}
    assert!(!late.require([&recipe],Class::Required));
    assert!(observed.recv_timeout(Duration::from_millis(100)).is_err(),"a known failure is not new work for the late owner");
    assert!(owner.check().is_ok() && late.check().is_ok());
    assert!(!late.outstanding(),"a failed recipe is never queued again");
    let healthy=Deferred::new(||5u32);
    assert!(!late.require([&healthy],Class::Required));
    observed.recv_timeout(Duration::from_secs(2)).expect("the owner keeps compiling other recipes");
    assert!(healthy.ready());
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn stale_compile_generations_ignore_already_failed_recipes() {
    let owner=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    owner.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let recipe=Deferred::<u32>::new(||panic!("obsolete compile failure"));
    owner.require([&recipe],Class::Required);
    completed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(recipe.error().is_some());
    let late=owner.0.coordinator.scope().unwrap();
    let (notify,observed)=std::sync::mpsc::channel();
    late.set_wake(Arc::new(move||{let _=notify.send(());}));
    while observed.try_recv().is_ok() {}
    let obsolete=late.generation();late.advance();
    late.warm(&recipe,Class::Background,obsolete);
    assert!(late.check().is_ok(),"a stale compile demand must not fail the current owner");
    assert!(observed.try_recv().is_err(),"a stale compile demand must not wake the current owner");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_queued_recipe_keeps_its_external_compile_failure() {
    let scope=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    scope.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let batch=scope.batch();
    let recipe=Deferred::<u32>::new(||panic!("original external compile failure"));
    assert!(!scope.require([&recipe],Class::Required));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(||scope.blocking(||recipe.compile()))).is_err());
    assert!(recipe.error().unwrap().contains("original external compile failure"));
    drop(batch);
    completed.recv_timeout(Duration::from_secs(2)).expect("a failed queued recipe must notify its owner");
    assert!(recipe.error().unwrap().contains("original external compile failure"));
    assert!(!recipe.ready() && scope.check().is_ok());
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn optional_known_compile_errors_stay_durable_without_failing_or_waking_the_host() {
    let owner=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    owner.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let recipe=Deferred::<u32>::new(||panic!("optional durable failure"));
    owner.require([&recipe],Class::Required);
    completed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(recipe.error().unwrap().contains("optional durable failure"));
    for class in [Class::Anticipated,Class::Background] {
        let optional=owner.0.coordinator.scope().unwrap();
        let (notify,observed)=std::sync::mpsc::channel();
        optional.set_wake(Arc::new(move||{let _=notify.send(());}));
        while observed.try_recv().is_ok() {}
        optional.warm(&recipe,class,optional.generation());
        assert!(optional.check().is_ok(),"{class:?} warming failed its owner");
        assert!(observed.try_recv().is_err(),"{class:?} warming dirtied a host without required work");
    }
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn compilation_turning_idle_wakes_owners_whose_work_waits_for_it() {
    for other_owner_turns_idle in [false,true] {
        let waiting=super::tests::scope(1);
        let toggling=if other_owner_turns_idle {waiting.0.coordinator.scope().unwrap()}else {waiting.clone()};
        let (notify,woken)=std::sync::mpsc::channel();
        waiting.set_wake(Arc::new(move||{let _=notify.send(());}));
        while woken.try_recv().is_ok() {}
        toggling.idle(false,false);
        assert!(!waiting.is_idle());
        assert!(woken.try_recv().is_err(),"compilation turning busy wakes nobody");
        toggling.idle(true,false);
        assert!(waiting.is_idle());
        woken.try_recv().expect("compilation turning idle wakes the owners that wait for it");
        toggling.idle(true,true);
        assert!(woken.try_recv().is_err(),"only the turn to idle wakes owners");
    }
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn an_owner_compiles_while_a_recipe_it_awaits_is_queued_or_running() {
    let scope=super::tests::scope(1);
    let (notify,completed)=std::sync::mpsc::channel();
    scope.set_wake(Arc::new(move||{let _=notify.send(());}));
    while completed.try_recv().is_ok() {}
    let batch=scope.batch();
    scope.warm(&Deferred::new(||1u32),Class::Visible,scope.generation());
    scope.enqueue(Class::Anticipated,||Ok(()));
    assert!(!scope.outstanding(),"speculative warming is not awaited");
    let recipe=Deferred::new(||2u32);
    assert!(!scope.require([&recipe],Class::Required));
    assert!(scope.outstanding());
    drop(batch);
    completed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(recipe.ready());
    assert!(!scope.outstanding());
}

#[cfg(not(target_arch="wasm32"))]
fn flaky_recipe(failures: u32) -> (Deferred<u32>, Arc<std::sync::atomic::AtomicU32>) {
    let attempts=Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted=attempts.clone();
    let recipe=Deferred::pipeline(move|_| if counted.fetch_add(1,std::sync::atomic::Ordering::Relaxed)<failures {
        crate::Compilation::Failed(crate::deferred::Failure {message:"Compiler encountered an internal error".into(),transient:true})
    } else {crate::Compilation::Ready(7)});
    (recipe,attempts)
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_background_compile_that_fails_once_retries_after_a_backoff_and_succeeds() {
    let scope=super::tests::scope(1);
    let (recipe,attempts)=flaky_recipe(1);
    let started=Instant::now();
    scope.warm(&recipe,Class::Background,scope.generation());
    while !recipe.ready() {
        assert!(recipe.error().is_none() && scope.check().is_ok(),"a transient failure must not fail the recipe or its owner");
        assert!(started.elapsed()<Duration::from_secs(20),"the failed compile was never retried");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(started.elapsed()>=retry_delay(1),"the retry waited {:?}",started.elapsed());
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed),2);
    assert_eq!(*recipe.compile(),7);
    assert!(scope.check().is_ok());
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_required_compile_that_keeps_failing_gives_up_and_fails_only_that_recipe() {
    let mut queue=Queue::<()>::new(1);
    let owner=queue.owner();
    queue.submit(Key::Job(1),Demand {owner,generation:None,class:Class::Required,wait:true},false,||());
    for attempt in 1..native::COMPILE_ATTEMPTS {
        let job=queue.take(Instant::now()+Duration::from_secs(3600),true).expect("the retry is scheduled");
        assert!(queue.finish(job.key,job.class,job.independent,Err(Failed::Retry {message:"internal".into(),attempt,work:()})).is_empty());
        assert!(queue.take(Instant::now(),true).is_none(),"attempt {attempt} retried before its backoff");
        assert!(queue.wake_in(Instant::now()).is_some_and(|wait| wait<=retry_delay(attempt)),"compile threads sleep until the retry");
        assert!(queue.check(owner).is_ok());
        assert_eq!(queue.pending(owner),1,"attempt {attempt} still counts as pending");
    }
    let job=queue.take(Instant::now()+Duration::from_secs(3600),true).unwrap();
    queue.finish(job.key,job.class,job.independent,Err(Failed::Durable("internal".into())));
    assert!(!queue.entries.contains_key(&Key::Job(1)));
    assert_eq!(queue.pending(owner),0,"the final failure counts as done");
    assert!(queue.check(owner).unwrap_err().to_string().contains("internal"));
}
