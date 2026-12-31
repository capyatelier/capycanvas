use crate::{Deferred, GpuRasterError};
use std::{cell::Cell, collections::HashMap, sync::Arc, time::Duration};
use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(not(target_arch = "wasm32"))]
use native as platform;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::Coordinator;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{retire, retire_device_services};
#[cfg(not(target_arch = "wasm32"))]
pub use native::{finish_shader_compiler_shutdown, stop_shader_compilers};
#[cfg(target_arch = "wasm32")]
use web as platform;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::Coordinator;
#[cfg(target_arch = "wasm32")]
pub use web::CompileFrameDriver;

#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileFrameWake {
    NextFrame,
    At(u64),
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    Required,
    StartupBrush,
    Validation,
    Ordered,
    Visible,
    Anticipated,
    Background,
}
impl Class {
    fn required(self) -> bool {
        self < Self::Ordered
    }
    fn immediate(self) -> bool {
        self < Self::Visible
    }
}

thread_local! { #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))] static EXECUTING: Cell<bool> = const { Cell::new(false) }; }
struct Permit(bool);
impl Drop for Permit {
    fn drop(&mut self) {
        EXECUTING.set(self.0);
    }
}
pub(crate) fn execute<T>(work: impl FnOnce() -> T) -> T {
    let _permit = Permit(EXECUTING.replace(true));
    work()
}
pub(crate) fn assert_execution() {
    debug_assert!(
        EXECUTING.get(),
        "Cold recipe compiled outside the compilation coordinator"
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait Resource: Send + Sync + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + 'static> Resource for T {}
#[cfg(target_arch = "wasm32")]
pub(crate) trait Resource: 'static {}
#[cfg(target_arch = "wasm32")]
impl<T: 'static> Resource for T {}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait Task: FnOnce() -> Result<(), String> + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: FnOnce() -> Result<(), String> + Send + 'static> Task for T {}
#[cfg(target_arch = "wasm32")]
pub(crate) trait Task: FnOnce() -> Result<(), String> + 'static {}
#[cfg(target_arch = "wasm32")]
impl<T: FnOnce() -> Result<(), String> + 'static> Task for T {}

struct Lease {
    coordinator: Arc<Coordinator>,
    id: u64,
}
#[derive(Clone)]
pub(crate) struct Scope(Arc<Lease>);
#[derive(Clone)]
pub struct Activity(std::sync::Weak<Lease>);
impl Activity {
    pub fn input(&self) {
        if let Some(lease) = self.0.upgrade() {
            Scope(lease).input();
        }
    }
    pub fn idle(&self, idle: bool, speculative_idle: bool) {
        if let Some(lease) = self.0.upgrade() {
            Scope(lease).idle(idle, speculative_idle);
        }
    }
}
impl Coordinator {
    pub fn scope(self: &Arc<Self>) -> Option<Scope> {
        self.with_queue(|queue| {
            if queue.stopped {
                return None;
            }
            Some(Scope(Arc::new(Lease {
                coordinator: self.clone(),
                id: queue.owner(),
            })))
        })
    }
}

impl Scope {
    pub fn drive(&self) {
        self.0.coordinator.drive();
    }
    fn with_queue<T>(&self, work: impl FnOnce(&mut Queue<platform::Work>) -> T) -> T {
        self.0.coordinator.with_queue(work)
    }
    pub fn input(&self) {
        self.with_queue(Queue::input);
    }
    pub fn idle(&self, idle: bool, speculative_idle: bool) {
        let (changed, wakes) = self.with_queue(|q| {
            let was_idle = q.idle();
            let o = q.owners.get_mut(&self.0.id).unwrap();
            if (o.idle, o.speculative_idle) == (idle, speculative_idle) {
                return (false, Vec::new());
            }
            o.idle = idle;
            o.speculative_idle = speculative_idle;
            (true, if !was_idle && q.idle() { q.wakes() } else { Vec::new() })
        });
        if changed {
            self.0.coordinator.notify();
        }
        wake_owners(wakes, |owner, error| self.with_queue(|q| { q.fail(owner, error); }));
    }
    pub fn is_idle(&self) -> bool {
        self.with_queue(|q| q.idle())
    }
    pub fn delay(&self) -> Duration {
        self.with_queue(|q| q.delay(Instant::now()))
    }
    pub fn generation(&self) -> u64 {
        self.with_queue(|q| q.owners[&self.0.id].generation)
    }
    pub fn advance(&self) -> u64 {
        let generation = self.with_queue(|q| {
            let o = q.owners.get_mut(&self.0.id).unwrap();
            o.generation += 1;
            let g = o.generation;
            q.refresh();
            g
        });
        self.0.coordinator.drain();
        generation
    }
    pub fn require<'a, T: Resource>(
        &self,
        recipes: impl IntoIterator<Item = &'a Deferred<T>>,
        class: Class,
    ) -> bool {
        self.require_with_generation(recipes, class, None)
    }
    pub fn require_generation<'a, T: Resource>(
        &self,
        recipes: impl IntoIterator<Item = &'a Deferred<T>>,
        class: Class,
        generation: u64,
    ) -> bool {
        self.require_with_generation(recipes, class, Some(generation))
    }
    fn require_with_generation<'a, T: Resource>(
        &self,
        recipes: impl IntoIterator<Item = &'a Deferred<T>>,
        class: Class,
        generation: Option<u64>,
    ) -> bool {
        recipes.into_iter().fold(true, |ready, recipe| {
            if recipe.ready() {
                return ready;
            }
            self.request(recipe, class, generation, true);
            false
        })
    }
    pub fn warm<T: Resource>(&self, recipe: &Deferred<T>, class: Class, generation: u64) {
        if !recipe.ready() {
            self.request(recipe, class, Some(generation), false);
        }
    }
    fn request<T: Resource>(&self, recipe: &Deferred<T>, class: Class, generation: Option<u64>, wait: bool) {
        let changed=self.with_queue(|q| {
            let demand=Demand {owner:self.0.id,generation,class,wait};
            q.live(&demand) && recipe.error().is_none()
                && q.submit(Key::Recipe(recipe.identity()),demand,recipe.is_independent(),||platform::pipeline(recipe.clone()))
        });
        if changed {self.0.coordinator.notify_one();}
    }
    pub fn enqueue(&self, class: Class, work: impl Task) -> u64 {
        self.submit(class, platform::task(work))
    }
    #[cfg(target_arch = "wasm32")]
    pub fn enqueue_async(
        &self,
        class: Class,
        work: impl FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>>>>
        + 'static,
    ) -> u64 {
        self.submit(class, platform::asynchronous(work))
    }
    fn submit(&self, class: Class, work: platform::Work) -> u64 {
        let id = self.with_queue(|q| {
            let id = q.next();
            q.submit(
                Key::Job(id),
                Demand {
                    owner: self.0.id,
                    generation: None,
                    class,
                    wait: class.required(),
                },
                false,
                || work,
            );
            id
        });
        self.0.coordinator.notify_one();
        id
    }
    pub fn batch(&self) -> Batch {
        self.with_queue(|q| q.owners.get_mut(&self.0.id).unwrap().paused += 1);
        Batch(Arc::downgrade(&self.0))
    }
    pub fn pending(&self) -> usize {
        self.with_queue(|q| q.pending(self.0.id))
    }
    pub fn pending_class(&self, class: Class) -> usize {
        self.with_queue(|q| q.pending_class(self.0.id, class))
    }
    pub fn finished(&self) -> u64 {
        self.with_queue(|q| q.finished)
    }
    pub fn outstanding(&self) -> bool {
        self.with_queue(|q| q.outstanding(self.0.id))
    }
    pub fn job_ready(&self, id: u64) -> bool {
        self.with_queue(|q| !q.entries.contains_key(&Key::Job(id)))
    }
    pub fn check(&self) -> Result<(), GpuRasterError> {
        self.with_queue(|q| q.check(self.0.id))
    }
    pub fn activity(&self) -> Activity {
        Activity(Arc::downgrade(&self.0))
    }
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.with_queue(|q| q.owners.get_mut(&self.0.id).unwrap().wake = Some(wake.clone()));
        wake_owners([(self.0.id,wake)],|owner,error|self.with_queue(|q|{q.fail(owner,error);}));
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn blocking<T>(&self, work: impl FnOnce() -> T) -> T {
        self.0.coordinator.blocking(work)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn has_work(&self, allow_optional: bool) -> bool {
        self.with_queue(|q| {
            q.selected(Instant::now(), allow_optional).is_some()
                || allow_optional && q.optional != 0
        })
    }
    #[cfg(target_arch = "wasm32")]
    pub fn step(
        &self,
        allow_optional: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), GpuRasterError>>>> {
        self.0.coordinator.step(allow_optional)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn enable_frame_pacing(&self, wake: Arc<dyn Fn() + Send + Sync>) -> CompileFrameDriver {
        self.0.coordinator.enable_frame_pacing(wake)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn set_hidden(&self, hidden: bool) {
        self.0.coordinator.set_hidden(hidden);
    }
    pub async fn prepare_all<'a, T: Resource>(
        &self,
        recipes: impl IntoIterator<Item = &'a Deferred<T>>,
    ) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.check().map_err(|error|error.to_string())?;
            self.blocking(|| {
                for p in recipes {
                    self.check().map_err(|error|error.to_string())?;
                    if let Some(error) = p.error() {
                        return Err(error.into());
                    }
                    p.compile();
                }
                Ok(())
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let recipes: Vec<_> = recipes.into_iter().cloned().collect();
            self.require(&recipes, Class::Required);
            while !recipes.iter().all(Deferred::ready) {
                if let Some(error) = recipes.iter().find_map(Deferred::error) {
                    return Err(error.into());
                }
                self.step(false).await.map_err(|e| e.to_string())?;
                self.check().map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }
}
pub(crate) struct Batch(std::sync::Weak<Lease>);
impl Drop for Batch {
    fn drop(&mut self) {
        if let Some(lease) = self.0.upgrade() {
            lease
                .coordinator
                .with_queue(|q| q.owners.get_mut(&lease.id).unwrap().paused -= 1);
            lease.coordinator.notify();
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.coordinator.with_queue(|q| {
            q.owners.remove(&self.id);
            q.refresh();
        });
        self.coordinator.drain();
    }
}

#[derive(Clone, Default)]
pub(crate) struct Needs {
    pub render: Vec<Deferred<wgpu::RenderPipeline>>,
    pub compute: Vec<Deferred<wgpu::ComputePipeline>>,
    pub styles: Vec<layer_render::DabStyle>,
}
impl Needs {
    pub fn ready(&self) -> bool {
        self.render.iter().all(Deferred::ready) && self.compute.iter().all(Deferred::ready)
    }
    pub fn progress(&self) -> (u16, u16) {
        let done = self.render.iter().filter(|recipe| recipe.ready()).count() + self.compute.iter().filter(|recipe| recipe.ready()).count();
        (done as u16, (self.render.len() + self.compute.len()) as u16)
    }
    pub fn failed(&self) -> bool {
        self.error().is_some()
    }
    pub fn error(&self) -> Option<String> {
        self.render.iter().find_map(|recipe| recipe.error().map(str::to_owned))
            .or_else(|| self.compute.iter().find_map(|recipe| recipe.error().map(str::to_owned)))
    }
    pub fn covers(&self, style: &layer_render::DabStyle) -> bool {
        self.styles.contains(style) && self.ready()
    }
    pub fn require(&self, scope: &Scope, class: Class) -> bool {
        scope.require(&self.render, class) & scope.require(&self.compute, class)
    }
    pub fn admit(&self, scope: &Scope, class: Class) -> Result<bool, GpuRasterError> {
        let ready = self.require(scope, class);
        self.error().map_or(Ok(ready), |error| Err(GpuRasterError::Effect(error)))
    }
    pub fn require_generation(&self, scope: &Scope, class: Class, generation: u64) -> bool {
        scope.require_generation(&self.render, class, generation)
            & scope.require_generation(&self.compute, class, generation)
    }
    pub fn warm(&self, scope: &Scope, class: Class, generation: u64) {
        for recipe in &self.render { scope.warm(recipe, class, generation); }
        for recipe in &self.compute { scope.warm(recipe, class, generation); }
    }
    pub async fn prepare(&self, scope: &Scope) -> Result<(), String> {
        scope.prepare_all(&self.render).await?;
        scope.prepare_all(&self.compute).await
    }
}

fn report(message: std::fmt::Arguments<'_>) {
    error_sink::report_error(message);
}

fn wake_owners(wakes:impl IntoIterator<Item=(u64,Arc<dyn Fn()+Send+Sync>)>,mut fail:impl FnMut(u64,String)) {
    for (owner,wake) in wakes {
        if let Err(payload)=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||wake())) {
            fail(owner,crate::panic_message(&*payload));
        }
    }
}

pub(super) fn workers(parallelism: usize) -> usize {
    (parallelism * 3).div_ceil(8).clamp(1, if cfg!(target_os = "ios") { 2 } else { 6 })
}
#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
fn browser_queue<W>(hardware_concurrency: Option<f64>) -> Queue<W> {
    Queue::new(workers(hardware_concurrency.map_or(1, |threads| threads as usize)))
}
#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
const STILL_IN_FLIGHT: usize = 2;
#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
const QUIET_TURNS_FOR_IDLE_ADMIT: u8 = 2;
pub(super) const QUIET: Duration = Duration::from_millis(200);
pub(super) const BACKGROUND_QUIET: Duration = Duration::from_secs(1);
pub(super) fn retry_delay(attempt: u32) -> Duration {
    Duration::from_secs(2) * 2u32.pow(attempt.saturating_sub(1))
}
pub(super) enum Failed<W> {
    Durable(String),
    #[cfg_attr(target_arch = "wasm32", expect(dead_code))]
    Retry { message: String, attempt: u32, work: W },
}
struct Owner {
    generation: u64,
    idle: bool,
    speculative_idle: bool,
    paused: usize,
    error: Option<String>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}
impl Default for Owner {
    fn default() -> Self {
        Self {
            generation: 0,
            idle: true,
            speculative_idle: true,
            paused: 0,
            error: None,
            wake: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Recipe(usize),
    Job(u64),
    #[cfg(not(target_arch = "wasm32"))]
    Save,
}
#[derive(Clone, Copy)]
struct Demand {
    owner: u64,
    generation: Option<u64>,
    class: Class,
    wait: bool,
}
struct Entry<W> {
    work: Option<W>,
    demands: Vec<Demand>,
    class: Class,
    sequence: u64,
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    queued_present: u64,
    independent: bool,
    running: bool,
    not_before: Option<Instant>,
}
struct Running<W> {
    key: Key,
    class: Class,
    independent: bool,
    work: W,
}
struct Queue<W> {
    entries: HashMap<Key, Entry<W>>,
    owners: HashMap<u64, Owner>,
    sequence: u64,
    finished: u64,
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    present_count: u64,
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    still_from: Option<Instant>,
    last_activity: Option<Instant>,
    required: usize,
    ordered: usize,
    optional: usize,
    workers: usize,
    stopped: bool,
    blocking: usize,
}
impl<W> Queue<W> {
    fn new(workers: usize) -> Self {
        Self {
            entries: HashMap::new(),
            owners: HashMap::new(),
            sequence: 0,
            finished: 0,
            #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
            present_count: 0,
            #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
            still_from: None,
            last_activity: None,
            required: 0,
            ordered: 0,
            optional: 0,
            workers,
            stopped: false,
            blocking: 0,
        }
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn note_present(&mut self, now: Instant) {
        self.present_count = self.present_count.saturating_add(1);
        self.still_from = Some(now + BACKGROUND_QUIET);
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn note_input(&mut self, now: Instant) {
        self.still_from = self.still_from.map(|still| still.max(now + QUIET));
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn await_next_present(&mut self, queued_after: u64) {
        for entry in self.entries.values_mut().filter(|entry| entry.sequence > queued_after) {
            entry.queued_present = self.present_count;
        }
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn in_flight(&self) -> usize {
        self.required + self.optional
    }
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }
    fn owner(&mut self) -> u64 {
        let id = self.next();
        self.owners.insert(id, Owner::default());
        id
    }
    fn input(&mut self) {
        #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
        self.note_input(Instant::now());
        self.active();
    }
    fn active(&mut self) {
        self.last_activity = Some(Instant::now());
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn still(&self, now: Instant) -> bool {
        self.still_from.is_some_and(|still| still <= now)
    }
    fn remaining(&self, class: Class, now: Instant) -> Duration {
        let quiet = if class == Class::Visible {
            QUIET
        } else {
            BACKGROUND_QUIET
        };
        self.last_activity.map_or(Duration::ZERO, |activity| {
            (activity + quiet).saturating_duration_since(now)
        })
    }
    fn idle(&self) -> bool {
        self.owners.values().all(|owner| owner.idle)
    }
    fn wakes(&self) -> Vec<(u64, Arc<dyn Fn() + Send + Sync>)> {
        self.owners.iter().filter_map(|(&id, owner)| owner.wake.clone().map(|wake| (id, wake))).collect()
    }
    fn allows(&self, class: Class, now: Instant) -> bool {
        class.immediate()
            || self.idle()
                && (class == Class::Visible
                    || self.owners.values().all(|owner| owner.speculative_idle))
                && self.remaining(class, now).is_zero()
    }
    fn live(&self, demand: &Demand) -> bool {
        demand.owner == 0
            || self
                .owners
                .get(&demand.owner)
                .is_some_and(|owner| demand.generation.is_none_or(|g| g == owner.generation))
    }
    fn submit(
        &mut self,
        key: Key,
        demand: Demand,
        independent: bool,
        work: impl FnOnce() -> W,
    ) -> bool {
        if self.stopped {return false;}
        let sequence = self.next();
        #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
        let queued_present = self.present_count;
        let mut changed = false;
        let entry = self.entries.entry(key).or_insert_with(|| {
            changed = true;
            Entry {
                work: Some(work()),
                demands: Vec::new(),
                class: demand.class,
                sequence,
                #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
                queued_present,
                independent,
                running: false,
                not_before: None,
            }
        });
        if !entry.demands.iter().any(|d| {
            d.owner == demand.owner
                && d.generation == demand.generation
                && d.class == demand.class
                && d.wait == demand.wait
        }) {
            entry.demands.push(demand);
            changed = true;
        }
        if demand.class < entry.class {
            entry.class = demand.class;
            entry.sequence = sequence;
            #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
            {
                entry.queued_present = queued_present;
            }
            changed = true;
        }
        changed
    }

    fn refresh(&mut self) {
        let owners = &self.owners;
        self.entries.retain(|_, entry| {
            entry.demands.retain(|d| {
                d.owner == 0
                    || owners
                        .get(&d.owner)
                        .is_some_and(|o| d.generation.is_none_or(|g| g == o.generation))
            });
            if let Some(class) = entry.demands.iter().map(|d| d.class).min()
                && class != entry.class
            {
                self.sequence += 1;
                entry.class = class;
                entry.sequence = self.sequence;
            }
            entry.running || !entry.demands.is_empty()
        });
    }
    fn selected(&self, now: Instant, allow_optional: bool) -> Option<Key> {
        if self.stopped {
            return None;
        }
        self.entries
            .iter()
            .filter(|(_, e)| {
                e.work.is_some()
                    && !e.running
                    && e.not_before.is_none_or(|retry| retry <= now)
                    && e.demands.iter().any(|d| {
                        self.live(d)
                            && d.class == e.class
                            && (d.owner == 0 || self.owners[&d.owner].paused == 0)
                    })
                    && (allow_optional || e.class.required())
                    && self.allows(e.class, now)
            })
            .min_by_key(|(_, e)| (e.class, e.sequence))
            .map(|(key, _)| *key)
    }
    #[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
    fn admit(&mut self, now: Instant, allow_optional: bool) -> Vec<Running<W>> {
        std::iter::from_fn(|| self.take(now, allow_optional)).collect()
    }
    fn admissible(&self, now: Instant, allow_optional: bool) -> Option<Key> {
        let key = self.selected(now, allow_optional)?;
        let entry = &self.entries[&key];
        let blocked = if entry.class.required() {
            self.ordered != 0
                || self.required >= self.workers
                || !entry.independent && self.required != 0
        } else {
            self.required != 0
                || self.optional != 0
                || self.blocking != 0
                || self.entries.values().any(|e| {
                    e.class.required() && e.work.is_some() && e.demands.iter().any(|d| self.live(d))
                })
        };
        (!blocked).then_some(key)
    }
    fn take(&mut self, now: Instant, allow_optional: bool) -> Option<Running<W>> {
        self.refresh();
        let key = self.admissible(now, allow_optional)?;
        let entry = self.entries.get_mut(&key).unwrap();
        entry.running = true;
        if entry.class.required() {
            self.required += 1;
            self.ordered += usize::from(!entry.independent);
        } else {
            self.optional += 1;
        }
        Some(Running {
            key,
            class: entry.class,
            independent: entry.independent,
            work: entry.work.take().unwrap(),
        })
    }
    fn finish(
        &mut self,
        key: Key,
        class: Class,
        independent: bool,
        result: Result<(), Failed<W>>,
    ) -> Vec<(u64, std::sync::Arc<dyn Fn() + Send + Sync>)> {
        self.finished += 1;
        if class.required() {
            self.required -= 1;
            self.ordered -= usize::from(!independent);
            self.active();
        } else {
            self.optional -= 1;
        }
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.class.required())
        {
            self.active();
        }
        let error = match result {
            Ok(()) => None,
            Err(Failed::Durable(message)) => {
                report(format_args!("Shader preparation failed: {message}"));
                Some(message)
            }
            Err(Failed::Retry { message, attempt, work }) => {
                let live = self.entries.get(&key).is_some_and(|entry| entry.demands.iter().any(|d| self.live(d)));
                if let Some(entry) = self.entries.get_mut(&key).filter(|_| live) {
                    let delay = retry_delay(attempt);
                    report(format_args!("Shader compile failed on attempt {attempt}, retrying in {delay:?}: {message}"));
                    entry.running = false;
                    entry.work = Some(work);
                    entry.not_before = Some(Instant::now() + delay);
                    return Vec::new();
                }
                Some(message)
            }
        };
        let Some(mut entry) = self.entries.remove(&key) else {
            return Vec::new();
        };
        entry.demands.sort_by_key(|demand| demand.class);
        let mut wakes = Vec::new();
        for demand in entry.demands {
            if !self.live(&demand) {
                continue;
            }
            let failed = !matches!(key, Key::Recipe(_)) && error.clone().is_some_and(|error| self.failure_wakes(&demand, error));
            if (demand.wait || failed)
                && let Some(wake) = self.owners.get(&demand.owner).and_then(|owner| owner.wake.clone())
            {
                wakes.push((demand.owner, wake));
            }
        }
        wakes
    }
    fn pending(&self, owner: u64) -> usize {
        self.entries
            .values()
            .filter(|e| {
                (e.work.is_some() || e.running)
                    && e.demands
                        .iter()
                        .any(|d| d.owner == owner && d.wait && d.class.required() && self.live(d))
            })
            .count()
    }
    fn pending_class(&self, owner: u64, class: Class) -> usize {
        self.entries
            .values()
            .filter(|e| {
                (e.work.is_some() || e.running)
                    && e.demands
                        .iter()
                        .any(|d| d.owner == owner && d.wait && d.class == class && self.live(d))
            })
            .count()
    }
    fn outstanding(&self, owner: u64) -> bool {
        self.entries.values().any(|e| {
            (e.work.is_some() || e.running)
                && e.demands.iter().any(|d| {
                    d.owner == owner && d.wait && self.live(d)
                })
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn drained(&self, now: Instant) -> bool {
        self.required == 0
            && self.optional == 0
            && self.blocking == 0
            && !self
                .entries
                .values()
                .any(|e| e.work.is_some() && self.allows(e.class, now) && e.demands.iter().any(|d| self.live(d)))
    }
    fn delay(&self, now: Instant) -> Duration {
        self.entries
            .values()
            .filter(|e| {
                e.work.is_some() && !e.class.immediate() && e.demands.iter().any(|d| self.live(d))
            })
            .map(|e| self.remaining(e.class, now))
            .min()
            .unwrap_or_else(|| self.remaining(Class::Background, now))
    }
    fn wake_in(&self, now: Instant) -> Option<Duration> {
        let speculative = self.owners.values().all(|owner| owner.speculative_idle);
        let retry = self.entries
            .values()
            .filter(|e| e.work.is_some() && e.demands.iter().any(|d| self.live(d)))
            .filter_map(|e| e.not_before.map(|retry| retry.saturating_duration_since(now)))
            .filter(|remaining| !remaining.is_zero())
            .min();
        let quiet = self.entries
            .values()
            .filter(|e| {
                e.work.is_some()
                    && !e.class.immediate()
                    && (e.class == Class::Visible || speculative)
                    && e.demands.iter().any(|d| self.live(d))
            })
            .map(|e| self.remaining(e.class, now))
            .filter(|remaining| !remaining.is_zero())
            .min()
            .filter(|_| self.idle());
        quiet.into_iter().chain(retry).min()
    }
    fn fail(&mut self,owner:u64,error:String)->bool {
        let Some(owner)=self.owners.get_mut(&owner) else {return false;};
        if owner.error.is_some() {return false;}
        owner.error=Some(error);true
    }
    fn failure_wakes(&mut self,demand:&Demand,error:String)->bool {demand.class.required() && self.fail(demand.owner,error)}
    fn check(&self, owner: u64) -> Result<(), GpuRasterError> {
        self.owners
            .get(&owner)
            .and_then(|o| o.error.as_ref())
            .map_or(Ok(()), |e| Err(GpuRasterError::Effect(e.clone())))
    }
}

#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
#[derive(Default)]
struct FramePacer {
    paced: bool,
    hidden: bool,
    active_driver: Option<u64>,
    next_driver_id: u64,
    admitted_present: u64,
    last_frame_serial: Option<u64>,
    stepped_sequence: u64,
    quiet_turns: u8,
    wake_frame: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
impl FramePacer {
    fn enable<W>(&mut self, queue: &Queue<W>, wake: Arc<dyn Fn() + Send + Sync>) -> u64 {
        self.next_driver_id += 1;
        let id = self.next_driver_id;
        (self.active_driver, self.paced, self.admitted_present, self.last_frame_serial, self.quiet_turns, self.wake_frame) =
            (Some(id), true, queue.present_count, None, 0, Some(wake));
        id
    }
    fn disable(&mut self, id: u64) -> bool {
        if self.active_driver != Some(id) { return false; }
        (self.active_driver, self.paced, self.last_frame_serial, self.quiet_turns, self.wake_frame) =
            (None, false, None, 0, None);
        true
    }
    fn is_unpaced(&self) -> bool { !self.paced || self.hidden }
    fn set_hidden<W>(&mut self, queue: &Queue<W>, hidden: bool) -> bool {
        if self.hidden == hidden { return false; }
        self.hidden = hidden;
        if !hidden {
            self.admitted_present = queue.present_count;
            self.last_frame_serial = None;
            self.quiet_turns = 0;
        }
        true
    }
    fn note_present<W>(&mut self, queue: &mut Queue<W>, now: Instant) {
        queue.note_present(now);
        self.quiet_turns = 0;
    }
    fn has_new_present<W>(&self, queue: &Queue<W>, key: Key) -> bool {
        queue.present_count > self.admitted_present
            && queue.present_count > queue.entries[&key].queued_present
    }
    fn slots<W>(queue: &Queue<W>, key: Key, now: Instant) -> usize {
        if queue.entries[&key].class.required() && queue.still(now) { STILL_IN_FLIGHT } else { 1 }
    }
    fn can_advance<W>(&self, queue: &Queue<W>, now: Instant) -> bool {
        queue
            .admissible(now, true)
            .is_some_and(|key| queue.in_flight() < Self::slots(queue, key, now) || self.has_new_present(queue, key))
    }
    fn wake_delay<W>(&self, queue: &Queue<W>, now: Instant) -> Option<Duration> {
        (queue.in_flight() == 0).then(|| queue.wake_in(now)).flatten()
    }
    fn frame_waker<W>(&self, queue: &Queue<W>, now: Instant) -> Option<Arc<dyn Fn() + Send + Sync>> {
        (!self.is_unpaced() && (self.can_advance(queue, now) || self.wake_delay(queue, now).is_some()))
            .then(|| self.wake_frame.clone())
            .flatten()
    }
    fn admit_for_frame<W>(
        &mut self,
        queue: &mut Queue<W>,
        now: Instant,
        serial: u64,
        allow_optional: bool,
        present_pending: bool,
    ) -> Option<Running<W>> {
        if self.is_unpaced() || self.last_frame_serial == Some(serial) { return None; }
        queue.refresh();
        if present_pending { queue.await_next_present(self.stepped_sequence); }
        self.stepped_sequence = queue.sequence;
        let Some(key) = queue.admissible(now, allow_optional) else {
            self.quiet_turns = 0;
            return None;
        };
        let slots = Self::slots(queue, key, now);
        if !self.has_new_present(queue, key) {
            if present_pending || slots == 1 && queue.in_flight() != 0 {
                self.quiet_turns = 0;
                return None;
            }
            if queue.in_flight() >= slots { return None; }
            self.last_frame_serial = Some(serial);
            self.quiet_turns = self.quiet_turns.saturating_add(1);
            if self.quiet_turns < QUIET_TURNS_FOR_IDLE_ADMIT {
                return None;
            }
        }
        let job = queue.take(now, allow_optional)?;
        self.last_frame_serial = Some(serial);
        self.admitted_present = queue.present_count;
        if slots == 1 { self.quiet_turns = 0; }
        Some(job)
    }
    fn next_frame_wake<W>(&self, queue: &Queue<W>, now: Instant, now_ns: u64) -> CompileFrameWake {
        if self.is_unpaced() { return CompileFrameWake::Idle; }
        if self.can_advance(queue, now) { return CompileFrameWake::NextFrame; }
        self.wake_delay(queue, now).map_or(CompileFrameWake::Idle, |delay| {
            CompileFrameWake::At(now_ns.saturating_add(delay.as_nanos().min(u64::MAX as u128) as u64))
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod web_pacer {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct StartedCompile {
        pub recipe: usize,
        pub required: bool,
        class: Class,
        independent: bool,
    }

    pub struct WebCompileScheduler {
        queue: Queue<()>,
        pacer: FramePacer,
        owner: u64,
        driver_id: u64,
    }

    impl WebCompileScheduler {
        pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
            let mut queue = browser_queue(Some(8.));
            let owner = queue.owner();
            let mut pacer = FramePacer::default();
            let driver_id = pacer.enable(&queue, wake);
            Self { queue, pacer, owner, driver_id }
        }

        pub fn slots(&self) -> usize { self.queue.workers }

        pub fn replace_driver(&mut self, wake: Arc<dyn Fn() + Send + Sync>) -> u64 {
            let previous = self.driver_id;
            self.driver_id = self.pacer.enable(&self.queue, wake);
            previous
        }

        pub fn disable_driver(&mut self, id: u64) -> bool {
            self.pacer.disable(id)
        }

        pub fn note_present(&mut self, now: Instant) {
            self.pacer.note_present(&mut self.queue, now);
            self.wake_if_needed(now);
        }

        pub fn input(&mut self, now: Instant) { self.queue.note_input(now); }

        pub fn declare_required(&mut self, recipe: usize, now: Instant) {
            let demand = Demand { owner: self.owner, generation: None, class: Class::Required, wait: true };
            if self.queue.submit(Key::Recipe(recipe), demand, true, || ()) {
                self.wake_if_needed(now);
            }
        }

        pub fn declare_optional(&mut self, recipe: usize, now: Instant) {
            let generation = self.queue.owners[&self.owner].generation;
            let demand = Demand { owner: self.owner, generation: Some(generation), class: Class::Visible, wait: false };
            if self.queue.submit(Key::Recipe(recipe), demand, true, || ()) {
                self.wake_if_needed(now);
            }
        }

        pub fn set_hidden(&mut self, hidden: bool, now: Instant) -> Vec<StartedCompile> {
            let changed = self.pacer.set_hidden(&self.queue, hidden);
            if self.pacer.is_unpaced() {
                return self.admit_unpaced(now);
            }
            if changed {
                self.wake_if_needed(now);
            }
            Vec::new()
        }

        pub fn admit_unpaced(&mut self, now: Instant) -> Vec<StartedCompile> {
            if !self.pacer.is_unpaced() {
                return Vec::new();
            }
            self.queue.admit(now, true).into_iter().map(Self::started).collect()
        }

        pub fn step_frame(
            &mut self,
            serial: u64,
            now: Instant,
            now_ns: u64,
            present_pending: bool,
        ) -> (Option<StartedCompile>, CompileFrameWake) {
            let started = self
                .pacer
                .admit_for_frame(&mut self.queue, now, serial, true, present_pending)
                .map(Self::started);
            let wake = self.pacer.next_frame_wake(&self.queue, now, now_ns);
            (started, wake)
        }

        pub fn finish(&mut self, job: StartedCompile, now: Instant) -> Vec<StartedCompile> {
            self.queue.finish(Key::Recipe(job.recipe), job.class, job.independent, Ok(()));
            if self.pacer.is_unpaced() {
                return self.admit_unpaced(now);
            }
            self.wake_if_needed(now);
            Vec::new()
        }

        pub fn pending_required(&self) -> usize { self.queue.pending(self.owner) }
        pub fn in_flight(&self) -> usize { self.queue.in_flight() }

        fn started(job: Running<()>) -> StartedCompile {
            let Key::Recipe(recipe) = job.key else { unreachable!() };
            StartedCompile { recipe, required: job.class.required(), class: job.class, independent: job.independent }
        }

        fn wake_if_needed(&self, now: Instant) {
            if let Some(waker) = self.pacer.frame_waker(&self.queue, now) {
                waker();
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native_tests.rs"]
mod native_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

#[cfg(test)]
mod admission_tests;

#[cfg(test)]
mod completion_tests;
