mod system;
pub use system::{AndroidMemory, android_facts, system_facts};
#[cfg(target_os = "android")]
pub use system::read_android_memory_with;

use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, atomic::{AtomicBool, AtomicU64, Ordering}}};
use web_time::Instant;

const MIB: u64 = 1024 * 1024;
pub const MEMORY_OWNER_KINDS: usize = 10;
pub const MEMORY_CLASSES: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryFacts {
    pub total_bytes: Option<u64>,
    pub host_default_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub low_memory_bytes: Option<u64>,
    pub process_limit_bytes: Option<u64>,
    pub process_used_bytes: Option<u64>,
    pub tablet: bool,
    pub override_bytes: Option<u64>,
    pub pressure: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceMemoryFacts {
    pub budget_bytes: Option<u64>,
    pub heap_bytes: Option<u64>,
    pub usage_bytes: Option<u64>,
    pub fixed_bytes: u64,
    pub allocated_bytes: u64,
    pub unified: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MemoryDevice(u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum MemoryOwnerKind { Scene, Objects, Mips, DecodedSamples, RasterPool, Staging, ParkedTabs, Authored, History, Other }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum MemoryClass { Pinned, Visible, Warm }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryReport {
    pub ram_bytes: u64,
    pub gpu_bytes: u64,
    pub pinned_ram_bytes: u64,
    pub pinned_gpu_bytes: u64,
    pub demand_ram_bytes: u64,
    pub demand_gpu_bytes: u64,
    pub optional_gpu_bytes: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryGrant { pub ram_bytes: u64, pub gpu_bytes: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverageFailure { Refused, Cancelled }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryOwnerTotals {
    pub owners: usize,
    pub ram_bytes: u64,
    pub gpu_bytes: u64,
    pub pinned_ram_bytes: u64,
    pub pinned_gpu_bytes: u64,
    pub granted_ram_bytes: u64,
    pub granted_gpu_bytes: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryDeviceSnapshot {
    pub device: MemoryDevice,
    pub unified: bool,
    pub heap_bytes: Option<u64>,
    pub limit_bytes: u64,
    pub physical_bytes: u64,
    pub slack_bytes: u64,
    pub pinned_bytes: u64,
    pub granted_bytes: u64,
    pub pinned_debt_bytes: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryBudgetSnapshot {
    pub ram_total_bytes: Option<u64>,
    pub ram_limit_bytes: u64,
    pub ram_physical_bytes: u64,
    pub ram_pinned_bytes: u64,
    pub ram_granted_bytes: u64,
    pub pinned_debt_bytes: u64,
    pub refusals: u64,
    pub reserved_bytes: u64,
    pub pressure: bool,
    pub rows: [[MemoryOwnerTotals; MEMORY_CLASSES]; MEMORY_OWNER_KINDS],
    pub devices: Vec<MemoryDeviceSnapshot>,
}
#[derive(Default)]
struct Grants { ram: AtomicU64, gpu: AtomicU64, working_limit: AtomicU64, requested: AtomicU64, answered: AtomicU64, wake: OnceLock<Arc<dyn Fn() -> bool + Send + Sync>> }
impl Grants { fn reclaim_unanswered(&self) -> bool { self.answered.load(Ordering::Acquire) < self.requested.load(Ordering::Acquire) } }
#[derive(Default)]
struct PendingReport { version: AtomicU64, values: [AtomicU64; 7] }
impl PendingReport {
    fn publish(&self, report: MemoryReport) -> bool {
        let version=self.version.load(Ordering::Acquire);
        if version&1!=0 || version>u64::MAX-2 || self.version.compare_exchange(version,version+1,Ordering::AcqRel,Ordering::Relaxed).is_err() {return false;}
        std::sync::atomic::fence(Ordering::Release);
        let values=[report.ram_bytes,report.gpu_bytes,report.pinned_ram_bytes,report.pinned_gpu_bytes,report.demand_ram_bytes,report.demand_gpu_bytes,report.optional_gpu_bytes];
        for (field,value) in self.values.iter().zip(values) {field.store(value,Ordering::Relaxed);}
        self.version.store(version+2,Ordering::Release);true
    }
    fn read(&self) -> Option<(u64,MemoryReport)> {
        let version=self.version.load(Ordering::Acquire);if version&1!=0 {return None;}
        let values=self.values.each_ref().map(|value|value.load(Ordering::Relaxed));
        std::sync::atomic::fence(Ordering::Acquire);
        if self.version.load(Ordering::Relaxed)!=version {return None;}
        Some((version,MemoryReport {ram_bytes:values[0],gpu_bytes:values[1],pinned_ram_bytes:values[2],pinned_gpu_bytes:values[3],demand_ram_bytes:values[4],demand_gpu_bytes:values[5],optional_gpu_bytes:values[6]}))
    }
}
struct OwnerRecord {
    kind: MemoryOwnerKind,
    class: MemoryClass,
    device: Option<MemoryDevice>,
    report: MemoryReport,
    working: BTreeSet<(u64, u64)>,
    grants: Arc<Grants>,
    pending: Arc<PendingReport>,
    applied: u64,
}
impl OwnerRecord {
    fn held_gpu(&self) -> u64 { self.report.pinned_gpu_bytes.max(self.working.last().map_or(0, |&(gpu_bytes, _)| gpu_bytes)) }
    fn reserved_gpu(&self) -> u64 { self.held_gpu() - self.report.pinned_gpu_bytes }
    fn gpu_wanted(&self, level: usize) -> u64 {
        if level == MEMORY_CLASSES { self.report.optional_gpu_bytes.max(self.report.demand_gpu_bytes) }
        else if self.class as usize == level { self.report.demand_gpu_bytes } else { 0 }
    }
}
#[derive(Default)]
struct State {
    facts: MemoryFacts,
    override_bytes: Option<u64>,
    ram_limit: u64,
    ram_target: u64,
    ram_required: u64,
    last_ram_ms: u64,
    ram_updates: u64,
    ram_readings: u64,
    initialized: bool,
    last_growth: u64,
    available_samples: [u64; 3],
    sample_count: usize,
    pressure_trip: bool,
    next: u64,
    devices: BTreeMap<MemoryDevice, SampledDevice>,
    retired_devices: BTreeSet<MemoryDevice>,
    owners: BTreeMap<u64, OwnerRecord>,
    reservations: BTreeMap<u64, Reserved>,
    import_reserved: u64,
    waiters: Vec<Waiter>,
    reclaims: Vec<Reclaim>,
    owed: Option<Vec<Arc<dyn Fn() -> bool + Send + Sync>>>,
}
enum WaitKind { Working { owner: u64, gpu_bytes: u64, limit: u64 }, Ram(u64), Reading(u64) }
struct Waiter { kind: WaitKind, wake: Arc<dyn Fn() + Send + Sync> }
struct Reclaim { waiter: u64, owner: u64, epoch: u64 }
struct Reclaiming<'a> { budget: &'a MemoryBudget, waiter: u64 }
impl Drop for Reclaiming<'_> {
    fn drop(&mut self) { self.budget.0.state.lock().unwrap().reclaims.retain(|reclaim| reclaim.waiter != self.waiter); }
}
#[derive(Default)]
struct BudgetCache { limit: AtomicU64, headroom: AtomicU64, refusals: AtomicU64 }
#[derive(Default)]
struct Manager { state: Mutex<State>, cache: BudgetCache, watchers: Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>, changes: AtomicU64 }
pub struct MemoryWatch { _wake: Arc<dyn Fn() + Send + Sync> }
#[derive(Clone)]
pub struct MemoryBudget(Arc<Manager>);
impl Default for MemoryBudget { fn default() -> Self { Self::new() } }
#[derive(Clone)]
pub struct MemoryOwner(Arc<Owner>);
#[derive(Clone)]
pub struct MemoryRoom { budget: MemoryBudget, grants: Arc<Grants> }
impl MemoryRoom {
    pub fn flush(&self) {self.budget.flush_reports();}
    pub fn apply_reports_quietly(&self)->bool {
        let mut state=self.budget.0.state.lock().unwrap();
        if state.apply_reports() {let wakes=state.rebalance(&self.budget.0.cache);state.owed.get_or_insert_default().extend(wakes);}
        state.owed.is_some()
    }
    pub fn published_gpu_working_limit(&self)->u64 {self.grants.working_limit.load(Ordering::Acquire)}
    pub fn gpu_grant(&self)->u64 {self.grants.gpu.load(Ordering::Acquire)}
    pub fn changes(&self)->u64 {self.budget.0.changes.load(Ordering::Acquire)}
    pub fn reclaim_unanswered(&self)->bool {self.grants.reclaim_unanswered()}
}
struct Owner { budget: MemoryBudget, id: u64, grants: Arc<Grants>, pending: Arc<PendingReport> }
impl Drop for Owner {
    fn drop(&mut self) {
        let mut state = self.budget.0.state.lock().unwrap();
        state.owners.remove(&self.id);
        state.remove_retired_devices();
        self.budget.rebalance(state);
    }
}
impl std::fmt::Debug for MemoryOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_tuple("MemoryOwner").field(&self.grant()).finish() }
}
impl MemoryOwner {
    pub fn set_wake(&self, wake:Arc<dyn Fn() -> bool + Send + Sync>) {
        let result=self.0.grants.wake.set(wake);debug_assert!(result.is_ok(),"Memory owner wake is already registered");
    }
    pub fn publish(&self, report: MemoryReport) -> bool {
        let published=self.0.pending.publish(report);
        if published {self.0.budget.changed();}
        published
    }
    pub fn report(&self, report: MemoryReport) { self.0.budget.transact(|ledger| ledger.install(self, report)); }
    pub fn report_pinned_gpu(&self, total: &AtomicU64) {
        self.0.budget.transact(|ledger| {
            let bytes = total.load(Ordering::Acquire);
            ledger.install(self, MemoryReport { gpu_bytes: bytes, pinned_gpu_bytes: bytes, ..Default::default() });
        });
    }
    pub fn report_ram(&self, [ram, pinned, demand]: &[AtomicU64; 3]) {
        self.0.budget.transact(|ledger| {
            let [ram_bytes, pinned_ram_bytes, demand_ram_bytes] = [ram, pinned, demand].map(|bytes| bytes.load(Ordering::Acquire));
            ledger.install(self, MemoryReport { ram_bytes, pinned_ram_bytes, demand_ram_bytes, ..Default::default() });
        });
    }
    pub fn reclaim_epoch(&self) -> u64 { self.0.grants.requested.load(Ordering::Acquire) }
    pub fn reclaim_unanswered(&self) -> bool { self.0.grants.reclaim_unanswered() }
    pub fn reclaimed(&self, epoch: u64) {
        if self.0.grants.answered.load(Ordering::Acquire) >= epoch || self.0.grants.answered.fetch_max(epoch,Ordering::AcqRel) >= epoch {return;}
        let mut state=self.0.budget.0.state.lock().unwrap();
        state.reclaims.retain(|reclaim|reclaim.owner!=self.0.id || reclaim.epoch>epoch);
        if state.apply_reports() {self.0.budget.rebalance(state);} else {drop(state);self.0.budget.changed();}
    }
    pub fn reported(&self) -> MemoryReport { self.0.budget.0.state.lock().unwrap().owners[&self.0.id].report }
    pub fn admit_working_through(&self,gpu_bytes:u64,wake:Option<Arc<dyn Fn() + Send + Sync>>)->Option<MemoryReservation> {
        let budget=&self.0.budget;
        let mut state=budget.0.state.lock().unwrap();
        let changed=state.apply_reports();
        if !state.fits_working(self.0.id,gpu_bytes) {
            if let Some(wake)=wake {
                let limit=state.gpu_working_limit(self.0.id);
                state.waiters.retain(|waiter| !matches!(waiter.kind, WaitKind::Working { owner, .. } if owner == self.0.id) || !Arc::ptr_eq(&waiter.wake, &wake));
                state.waiters.push(Waiter { kind: WaitKind::Working { owner: self.0.id, gpu_bytes, limit }, wake });
                budget.rebalance(state);
            } else if changed {budget.rebalance(state);}
            return None;
        }
        state.next=state.next.checked_add(1).expect("Memory owner identity exhausted");
        let id=state.next;
        state.set_reserved(id,Reserved::Working {owner:self.0.id,gpu_bytes});budget.rebalance(state);
        Some(MemoryReservation(Arc::new(Reservation {budget:budget.clone(),id,bytes:AtomicU64::new(gpu_bytes),
            active:AtomicBool::new(true),_owner:Some(self.clone())})))
    }
    pub fn fits_working_through(&self,gpu_bytes:u64)->bool {self.0.budget.0.state.lock().unwrap().fits_working(self.0.id,gpu_bytes)}
    pub fn grant(&self) -> MemoryGrant {
        MemoryGrant { ram_bytes: self.0.grants.ram.load(Ordering::Acquire), gpu_bytes: self.0.grants.gpu.load(Ordering::Acquire) }
    }
    pub fn working(&self)->u64 {self.0.budget.0.state.lock().unwrap().owners[&self.0.id].reserved_gpu()}
    pub fn room(&self)->MemoryRoom {MemoryRoom {budget:self.0.budget.clone(),grants:self.0.grants.clone()}}
    pub fn changes(&self)->u64 {self.0.budget.0.changes.load(Ordering::Acquire)}
    pub fn flush(&self) {self.0.budget.flush_reports();}
    pub fn gpu_working_limit(&self)->u64 {
        let budget=&self.0.budget;
        let mut state=budget.0.state.lock().unwrap();
        let changed=state.apply_reports();
        let limit=state.gpu_working_limit(self.0.id);
        if changed {budget.rebalance(state);}
        limit
    }
}
#[derive(Clone,Copy)]
enum Reserved { Import(u64), Working {owner:u64,gpu_bytes:u64} }
#[derive(Clone)]
pub struct MemoryReservation(Arc<Reservation>);
impl PartialEq for MemoryReservation {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}
pub struct MemoryLedger<'a> { state: &'a mut State, budget: &'a MemoryBudget, changed: bool }
impl MemoryLedger<'_> {
    pub fn report(&mut self, owner: &MemoryOwner, report: MemoryReport) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&owner.0.budget.0, &self.budget.0) { return Err("Memory owner belongs to another budget"); }
        self.install(owner, report);
        Ok(())
    }
    fn install(&mut self, owner: &MemoryOwner, mut report: MemoryReport) {
        report.ram_bytes = report.ram_bytes.max(report.pinned_ram_bytes);
        report.gpu_bytes = report.gpu_bytes.max(report.pinned_gpu_bytes);
        let record = self.state.owners.get_mut(&owner.0.id).unwrap();
        self.changed |= record.report != report;
        record.report = report;record.applied = record.pending.version.load(Ordering::Acquire);
    }
    pub fn commit(&mut self, reservation: &MemoryReservation, owner: &MemoryOwner) -> Result<bool, &'static str> {
        if !Arc::ptr_eq(&reservation.0.budget.0, &self.budget.0) || !Arc::ptr_eq(&owner.0.budget.0, &self.budget.0) { return Err("Memory reservation belongs to another budget"); }
        match self.state.reservations.get(&reservation.0.id) {
            None => return Ok(false),
            Some(Reserved::Working {owner:id,..}) if *id != owner.0.id => return Err("Working reservation belongs to another owner"),
            Some(_) => {}
        }
        self.state.release(reservation.0.id);
        reservation.0.bytes.store(0, Ordering::Release);
        reservation.0.active.store(false, Ordering::Release);
        self.changed = true;
        Ok(true)
    }
}
struct Reservation { budget: MemoryBudget, id: u64, bytes: AtomicU64, active: AtomicBool, _owner:Option<MemoryOwner> }
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.budget.0.state.lock().unwrap();
        if state.release(self.id).is_some() { self.budget.rebalance(state); }
    }
}
impl std::fmt::Debug for MemoryReservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_tuple("MemoryReservation").field(&self.reserved_bytes()).finish() }
}
impl MemoryReservation {
    pub fn reserved_bytes(&self) -> u64 { self.0.bytes.load(Ordering::Acquire) }
    pub fn active(&self) -> bool { self.0.active.load(Ordering::Acquire) }
    pub fn covered(&self) -> bool {
        let mut state=self.0.budget.0.state.lock().unwrap();
        let changed=state.apply_reports();let covered=state.covered(self.0.id);
        if changed {self.0.budget.rebalance(state);}
        covered
    }
    pub async fn covering(&self, cancel: &AtomicBool) -> Result<(), CoverageFailure> {
        let budget=&self.0.budget;
        let waker=Arc::new(Mutex::new(std::task::Waker::noop().clone()));
        let wake:Arc<dyn Fn() + Send + Sync>={let waker=waker.clone();Arc::new(move||{let waker=waker.lock().unwrap().clone();waker.wake()})};
        crate::cancellable::wake_on_cancel(cancel,&wake);
        let _watch=budget.watch(wake);
        let reclaiming=Reclaiming {budget,waiter:budget.request_reclaims(self.0.id)};
        std::future::poll_fn(|context| {
            context.waker().clone_into(&mut waker.lock().unwrap());
            if cancel.load(Ordering::Acquire) {return std::task::Poll::Ready(Err(CoverageFailure::Cancelled));}
            budget.flush_reports();
            budget.0.state.lock().unwrap().coverage(self.0.id,reclaiming.waiter).map_or(std::task::Poll::Pending,std::task::Poll::Ready)
        }).await
    }
    pub fn merge(&self, other: MemoryReservation) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&self.0.budget.0,&other.0.budget.0) {return Err("Memory reservations belong to different budgets");}
        if Arc::ptr_eq(&self.0,&other.0) {return if self.active() {Ok(())}else {Err("Memory reservation is already complete")};}
        let mut state=self.0.budget.0.state.lock().unwrap();
        let Some(first)=state.reservations.get(&self.0.id).copied() else {return Err("Memory reservation is already complete");};
        let Some(second)=state.reservations.get(&other.0.id).copied() else {return Err("Memory reservation is already complete");};
        let (Reserved::Import(first),Reserved::Import(second))=(first,second) else {return Err("Working reservations cannot be merged");};
        let bytes=first.checked_add(second).ok_or("Memory reservation size overflow")?;
        state.release(other.0.id);state.set_reserved(self.0.id,Reserved::Import(bytes));
        self.0.bytes.store(bytes,Ordering::Release);other.0.bytes.store(0,Ordering::Release);other.0.active.store(false,Ordering::Release);
        self.0.budget.rebalance(state);Ok(())
    }
    pub fn resize(&self, bytes: u64) -> bool {
        let mut state = self.0.budget.0.state.lock().unwrap();
        let changed = state.apply_reports();
        let Some(Reserved::Import(previous)) = state.reservations.get(&self.0.id).copied() else {
            if changed { self.0.budget.rebalance(state); }
            return false;
        };
        if bytes.saturating_sub(previous) > state.import_headroom() {
            self.0.budget.refused();
            if changed { self.0.budget.rebalance(state); }
            return false;
        }
        state.set_reserved(self.0.id, Reserved::Import(bytes));
        self.0.bytes.store(bytes, Ordering::Release);
        self.0.budget.rebalance(state);
        true
    }
    pub fn commit(self, owner: &MemoryOwner, report: MemoryReport) -> Result<(), &'static str> {
        self.0.budget.transact(|ledger| {
            ledger.changed = ledger.state.apply_reports();
            if !ledger.commit(&self, owner)? { return Err("Memory reservation is already complete"); }
            ledger.report(owner, report)
        })
    }
}
impl std::fmt::Debug for MemoryBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("MemoryBudget").field("limit", &self.ram_limit_bytes()).field("headroom", &self.import_headroom_bytes()).finish() }
}
#[cfg(test)]
std::thread_local! {pub(crate) static REBALANCES: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};}
impl MemoryBudget {
    pub fn transact<T>(&self, apply: impl FnOnce(&mut MemoryLedger<'_>) -> T) -> T {
        let mut state = self.0.state.lock().unwrap();
        let mut ledger = MemoryLedger { state: &mut state, budget: self, changed: false };
        let result = apply(&mut ledger);
        let changed = ledger.changed;
        if changed { self.rebalance(state); }
        result
    }
    fn rebalance(&self, mut state: MutexGuard<'_, State>) {
        #[cfg(test)] REBALANCES.with(|count| count.set(count.get() + 1));
        let mut wakes = state.owed.take().unwrap_or_default();
        wakes.extend(state.rebalance(&self.0.cache));
        let waiters = std::mem::take(&mut state.waiters);
        let (ready, waiting): (Vec<_>, Vec<_>) = waiters.into_iter().partition(|waiter|state.settled(waiter));
        state.waiters = waiting;
        drop(state);
        for wake in wakes { wake(); }
        for waiter in ready { (waiter.wake)(); }
        self.changed();
    }
    pub fn watch(&self, wake: Arc<dyn Fn() + Send + Sync>) -> MemoryWatch {
        self.0.watchers.lock().unwrap().push(Arc::downgrade(&wake));
        MemoryWatch { _wake: wake }
    }
    fn changed(&self) {
        self.0.changes.fetch_add(1,Ordering::AcqRel);
        let watchers:Vec<_>={let mut watchers=self.0.watchers.lock().unwrap();watchers.retain(|watcher|watcher.strong_count()!=0);watchers.iter().filter_map(Weak::upgrade).collect()};
        for watcher in watchers { watcher(); }
    }
    pub fn new() -> Self { Self::with_facts(MemoryFacts::default()) }
    pub fn with_facts(facts: MemoryFacts) -> Self { let budget = Self(Arc::new(Manager::default())); budget.update_ram(facts, 0); budget }
    pub fn process() -> Self {
        static PROCESS: OnceLock<MemoryBudget> = OnceLock::new();
        PROCESS.get_or_init(||Self::with_facts(system_facts())).clone()
    }
    pub fn now_ms() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }
    pub fn update_ram(&self, facts: MemoryFacts, now_ms: u64) {
        let mut state = self.0.state.lock().unwrap();
        let reserved = reserve(facts);
        let band = reserved / 4;
        let ours = state.ram_physical(false);
        let share = state.override_bytes.or(facts.override_bytes).unwrap_or_else(|| facts.total_bytes.map_or(facts.host_default_bytes.unwrap_or(384 * MIB), |total| fraction(total, if facts.tablet {45} else {60}, 100)));
        if let Some(available) = facts.available_bytes {
            state.available_samples.rotate_right(1);
            state.available_samples[0] = available;
            state.sample_count = (state.sample_count + 1).min(3);
        }
        let samples = &state.available_samples[..state.sample_count];
        let low = samples.iter().min().copied();
        let high = samples.iter().max().copied();
        let sustained = state.sample_count == 3 && high.is_some_and(|available| available < reserved);
        let headroom = high.map_or(share, |available| ours.saturating_add(available).saturating_sub(reserved).saturating_sub(band));
        let process = facts.process_limit_bytes.map_or(u64::MAX, |limit| match facts.process_used_bytes {
            Some(used) => ours.saturating_add(limit.saturating_sub(used)), None => limit,
        });
        let ceiling = share.min(process).max(384 * MIB);
        let target = ceiling.min(headroom).max(384 * MIB);
        if !state.initialized {
            state.ram_limit = target;
            state.last_growth = now_ms;
        } else if facts.pressure || sustained {
            if !state.pressure_trip {
                state.ram_limit = target.min(fraction(state.ram_limit, 3, 4)).max(384 * MIB);
                state.last_growth = now_ms;
                state.pressure_trip = true;
            } else if target < state.ram_limit {
                state.ram_limit = target;
                state.last_growth = now_ms;
            }
        } else {
            state.pressure_trip = false;
            if target < fraction(state.ram_limit, 9, 10) {
                state.ram_limit = target;
                state.last_growth = now_ms;
            } else if now_ms.saturating_sub(state.last_growth) >= 5000 && state.ram_limit < target
                && low.is_some_and(|available| available >= reserved.saturating_add(band)) {
                state.ram_limit = target.min(state.ram_limit.saturating_add((state.ram_limit / 10).max(1)));
                state.last_growth = now_ms;
            }
        }
        state.ram_limit = state.ram_limit.min(ceiling);
        state.ram_target = target.min(ceiling);
        let above_reserve = facts.available_bytes.filter(|&available| available >= reserved)
            .map_or(0, |available| ours.saturating_add(available).saturating_sub(reserved));
        state.ram_required = above_reserve.max(384 * MIB).min(ceiling);
        state.last_ram_ms = now_ms;
        state.ram_updates = state.ram_updates.wrapping_add(1);
        state.ram_readings = state.ram_readings.wrapping_add(1);
        state.initialized = facts.available_bytes.is_some() || facts.total_bytes.is_some() || facts.host_default_bytes.is_some() || state.override_bytes.or(facts.override_bytes).is_some();
        state.facts = facts;
        self.rebalance(state);
    }
    pub fn raise_required_limit(&self) -> Option<u64> {
        let mut state = self.0.state.lock().unwrap();
        if state.out_of_ram() || state.ram_limit >= state.ram_required { return None; }
        let seen = state.ram_updates;
        state.apply_reports();
        state.ram_limit = state.ram_required;
        state.last_growth = state.last_ram_ms;
        state.ram_updates = seen.wrapping_add(1);
        self.rebalance(state);
        Some(seen)
    }
    pub fn release_required_brake(&self, wait_until: Option<u64>) -> Option<u64> {
        if let Some(seen) = self.raise_required_limit() { return Some(seen); }
        let state = self.0.state.lock().unwrap();
        let (seen, reserved) = (state.ram_updates, reserve(state.facts));
        let settled_low = state.sample_count == 3 && state.available_samples.iter().all(|&available| available < reserved.saturating_add(reserved / 4));
        if state.out_of_ram() || state.ram_limit >= state.ram_target || settled_low { return None; }
        wait_until.is_none_or(|until| seen < until).then_some(seen)
    }
    pub fn ram_reading(&self) -> Option<u64> {
        let state = self.0.state.lock().unwrap();
        state.facts.available_bytes.is_some().then_some(state.ram_readings)
    }
    pub fn wait_ram_reading(&self, seen: u64, wake: Option<&Arc<dyn Fn() + Send + Sync>>) -> bool { self.wait_ram_kind(WaitKind::Reading(seen), wake) }
    pub fn wait_ram_update(&self, seen: u64, wake: Option<&Arc<dyn Fn() + Send + Sync>>) -> bool { self.wait_ram_kind(WaitKind::Ram(seen), wake) }
    fn wait_ram_kind(&self, kind: WaitKind, wake: Option<&Arc<dyn Fn() + Send + Sync>>) -> bool {
        let mut state = self.0.state.lock().unwrap();
        let ready = match kind { WaitKind::Ram(seen) => state.ram_updates != seen, WaitKind::Reading(seen) => state.ram_readings != seen, _ => true };
        if ready { return false; }
        if let Some(wake) = wake {
            state.waiters.retain(|waiter| std::mem::discriminant(&waiter.kind) != std::mem::discriminant(&kind) || !Arc::ptr_eq(&waiter.wake, wake));
            state.waiters.push(Waiter { kind, wake: wake.clone() });
        }
        true
    }
    pub fn set_ram_override(&self, bytes: Option<u64>) {
        let facts = {
            let mut state = self.0.state.lock().unwrap();
            state.override_bytes = bytes;
            state.facts
        };
        self.update_ram(facts, Self::now_ms());
    }
    pub fn note_pressure(&self) {
        let facts = MemoryFacts { pressure: true, ..self.0.state.lock().unwrap().facts };
        self.update_ram(facts, Self::now_ms());
    }
    pub fn out_of_memory(&self) {
        let mut state = self.0.state.lock().unwrap();
        if state.pressure_trip { return; }
        state.ram_limit = (state.ram_limit / 2).max(384 * MIB);
        state.ram_target = state.ram_target.min(state.ram_limit);
        state.ram_required = state.ram_required.min(state.ram_limit);
        state.last_growth = Self::now_ms();
        state.pressure_trip = true;
        state.ram_updates = state.ram_updates.wrapping_add(1);
        self.rebalance(state);
    }
    pub fn register_device(&self, facts: DeviceMemoryFacts) -> MemoryDevice {
        let mut state = self.0.state.lock().unwrap();
        state.next = state.next.checked_add(1).expect("Memory owner identity exhausted");
        let id = MemoryDevice(state.next);
        let sampled = state.sampled(id, facts);
        state.devices.insert(id, sampled);
        self.rebalance(state);
        id
    }
    pub fn update_device(&self, device: MemoryDevice, facts: DeviceMemoryFacts) {
        let mut state = self.0.state.lock().unwrap();
        state.apply_reports();
        let sampled = state.sampled(device, facts);
        if let Some(current) = state.devices.get_mut(&device) { *current = sampled; }
        self.rebalance(state);
    }
    pub fn update_offer(&self, device: MemoryDevice, budget_bytes: Option<u64>) {
        let mut state = self.0.state.lock().unwrap();
        let Some(sampled) = state.devices.get_mut(&device).filter(|sampled| sampled.facts.budget_bytes != budget_bytes) else { return; };
        sampled.facts.budget_bytes = budget_bytes;
        sampled.limit_bytes = device_limit(sampled.facts, sampled.ours_bytes);
        self.rebalance(state);
    }
    pub fn unregister_device(&self, device: MemoryDevice) {
        let mut state = self.0.state.lock().unwrap();
        state.retired_devices.insert(device);
        state.remove_retired_devices();
        self.rebalance(state);
    }
    pub fn register_owner(&self, kind: MemoryOwnerKind, class: MemoryClass, device: Option<MemoryDevice>) -> MemoryOwner {
        let mut state = self.0.state.lock().unwrap();
        state.next = state.next.checked_add(1).expect("Memory owner identity exhausted");
        let id = state.next;
        let grants = Arc::new(Grants::default());let pending=Arc::new(PendingReport::default());
        state.owners.insert(id, OwnerRecord { kind, class, device, report: MemoryReport::default(), working: Default::default(), grants: grants.clone(), pending: pending.clone(), applied:0 });
        MemoryOwner(Arc::new(Owner { budget: self.clone(), id, grants, pending }))
    }
    pub fn flush_reports(&self) {
        let mut state=self.0.state.lock().unwrap();
        if state.apply_reports() || state.owed.is_some() {self.rebalance(state);}
    }
    fn request_reclaims(&self, reservation: u64) -> u64 {
        self.flush_reports();
        let (waiter,requests)={
            let mut state=self.0.state.lock().unwrap();
            state.next=state.next.checked_add(1).expect("Memory owner identity exhausted");
            let waiter=state.next;
            let requests:Vec<_>=if state.covered(reservation) {Vec::new()} else {state.owners.iter().filter_map(|(&owner,record)| {
                let [occupied,granted]=state.ram_terms(record);
                record.grants.wake.get().filter(|_|occupied>granted).map(|wake|(Reclaim {waiter,owner,epoch:record.grants.requested.fetch_add(1,Ordering::AcqRel)+1},wake.clone()))
            }).collect()};
            let wakes=requests.into_iter().map(|(reclaim,wake)|{let owner=reclaim.owner;state.reclaims.push(reclaim);(owner,wake)}).collect::<Vec<_>>();
            (waiter,wakes)
        };
        let declined:Vec<_>=requests.into_iter().filter(|(_,wake)|!wake()).map(|(owner,_)|owner).collect();
        if !declined.is_empty() {self.0.state.lock().unwrap().reclaims.retain(|reclaim|reclaim.waiter!=waiter || !declined.contains(&reclaim.owner));}
        waiter
    }
    pub fn facts(&self) -> MemoryFacts { self.0.state.lock().unwrap().facts }
    pub fn ram_limit_bytes(&self) -> u64 { self.0.cache.limit.load(Ordering::Acquire) }
    pub fn import_headroom_bytes(&self) -> u64 { self.0.cache.headroom.load(Ordering::Acquire) }
    fn refused(&self) { let _ = self.0.cache.refusals.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| Some(count.saturating_add(1))); }
    pub fn admit_import(&self, bytes: u64) -> Option<MemoryReservation> {
        let mut state = self.0.state.lock().unwrap();
        let changed = state.apply_reports();
        if bytes > state.import_headroom() {
            self.refused();
            if changed { self.rebalance(state); }
            return None;
        }
        Some(self.reserve_import(state, bytes))
    }
    pub fn admit_covered_import(&self, bytes: u64) -> Option<MemoryReservation> {
        let mut state = self.0.state.lock().unwrap();
        let changed = state.apply_reports();
        if bytes > state.import_headroom().min(state.free_ram(0)) {
            if changed { self.rebalance(state); }
            return None;
        }
        Some(self.reserve_import(state, bytes))
    }
    fn reserve_import(&self, mut state: MutexGuard<'_, State>, bytes: u64) -> MemoryReservation {
        state.next = state.next.checked_add(1).expect("Memory owner identity exhausted");
        let id = state.next;
        state.set_reserved(id, Reserved::Import(bytes));
        self.rebalance(state);
        MemoryReservation(Arc::new(Reservation { budget: self.clone(), id, bytes: AtomicU64::new(bytes), active: AtomicBool::new(true), _owner:None }))
    }
    pub fn snapshot(&self) -> MemoryBudgetSnapshot {
        let state = self.0.state.lock().unwrap();
        let mut snapshot = MemoryBudgetSnapshot { ram_total_bytes: state.facts.total_bytes, ram_limit_bytes: state.ram_limit, ram_physical_bytes: state.ram_physical(false),
            ram_pinned_bytes: state.ram_physical(true).saturating_add(state.import_reserved),
            reserved_bytes: state.owners.values().fold(state.import_reserved,|sum,owner|sum.saturating_add(owner.reserved_gpu())),
            pressure:state.facts.pressure || state.facts.available_bytes.is_some_and(|available|available<reserve(state.facts)), refusals: self.0.cache.refusals.load(Ordering::Relaxed), ..Default::default() };
        for owner in state.owners.values() {
            let row = &mut snapshot.rows[owner.kind as usize][owner.class as usize];
            let report = owner.report;
            let grant = MemoryGrant { ram_bytes: owner.grants.ram.load(Ordering::Acquire), gpu_bytes: owner.grants.gpu.load(Ordering::Acquire) };
            row.owners += 1;
            row.ram_bytes = row.ram_bytes.saturating_add(report.ram_bytes);
            row.gpu_bytes = row.gpu_bytes.saturating_add(report.gpu_bytes);
            row.pinned_ram_bytes = row.pinned_ram_bytes.saturating_add(report.pinned_ram_bytes);
            row.pinned_gpu_bytes = row.pinned_gpu_bytes.saturating_add(report.pinned_gpu_bytes);
            row.granted_ram_bytes = row.granted_ram_bytes.saturating_add(grant.ram_bytes);
            row.granted_gpu_bytes = row.granted_gpu_bytes.saturating_add(grant.gpu_bytes);
            snapshot.ram_granted_bytes = snapshot.ram_granted_bytes.saturating_add(grant.ram_bytes)
                .saturating_add(if state.unified(owner.device) { grant.gpu_bytes } else { 0 });
        }
        snapshot.ram_granted_bytes = snapshot.ram_granted_bytes.saturating_add(state.import_reserved);
        snapshot.pinned_debt_bytes = snapshot.ram_pinned_bytes.saturating_sub(state.ram_limit);
        let (mut unified_debt, mut discrete_debt) = (0u64, 0u64);
        for (&device, sampled) in &state.devices {
            let facts = sampled.facts;
            let physical = state.device_physical(device);
            let (pinned, granted) = state.owners.values().filter(|owner| owner.device == Some(device)).fold((0u64,0u64), |(pinned,granted),owner| (
                pinned.saturating_add(owner.report.pinned_gpu_bytes), granted.saturating_add(owner.grants.gpu.load(Ordering::Acquire))));
            let limit = sampled.limit_bytes.min(if facts.unified { state.ram_limit } else { u64::MAX });
            let debt = pinned.saturating_sub(limit);
            if facts.unified { unified_debt = unified_debt.saturating_add(debt); } else { discrete_debt = discrete_debt.saturating_add(debt); }
            snapshot.devices.push(MemoryDeviceSnapshot { device, unified: facts.unified, heap_bytes: facts.heap_bytes, limit_bytes: limit,
                physical_bytes: physical, slack_bytes: sampled.slack_bytes, pinned_bytes: pinned, granted_bytes: granted, pinned_debt_bytes: debt });
        }
        snapshot.pinned_debt_bytes = snapshot.pinned_debt_bytes.max(unified_debt).saturating_add(discrete_debt);
        snapshot
    }
}
fn fraction(bytes: u64, numerator: u64, denominator: u64) -> u64 { (u128::from(bytes) * u128::from(numerator) / u128::from(denominator)) as u64 }
fn reserve(facts: MemoryFacts) -> u64 {
    facts.low_memory_bytes.unwrap_or_else(|| fraction(facts.total_bytes.unwrap_or(0), if facts.tablet {15} else {10},100).max(if facts.tablet {768 * MIB} else {1024 * MIB}))
}
#[derive(Clone, Copy)]
struct SampledDevice { facts: DeviceMemoryFacts, ours_bytes: u64, limit_bytes: u64, slack_bytes: u64 }
fn device_limit(facts: DeviceMemoryFacts, ours: u64) -> u64 {
    let ceiling = facts.budget_bytes.map_or_else(|| facts.heap_bytes.map_or(u64::MAX, |bytes| bytes / 2), |bytes| fraction(bytes,80,100));
    ceiling.saturating_sub(facts.fixed_bytes.max(facts.usage_bytes.unwrap_or(0).saturating_sub(ours)))
}
fn resident_caps(free: u64, owners: impl Iterator<Item = (usize, usize, u64, [u64; 2])>) -> Vec<(usize, u64)> {
    let owners: Vec<_> = owners.collect();
    let mut caps: Vec<_> = owners.iter().map(|&(i, _, occupied, _)| (i, occupied)).collect();
    let mut remaining = free;
    for level in 0..=MEMORY_CLASSES {
        let optional = level == MEMORY_CLASSES;
        let requests: Vec<_> = owners.iter().enumerate().filter(|(_, owner)| optional || owner.1 == level)
            .map(|(index, &(_, _, _, targets))| (index, targets[usize::from(optional)].saturating_sub(caps[index].1))).collect();
        for (index, grant) in distribute(remaining, &requests) { caps[index].1 = caps[index].1.saturating_add(grant); remaining -= grant; }
    }
    caps
}
pub fn distribute(available: u64, requests: &[(usize, u64)]) -> Vec<(usize, u64)> {
    let mut grants = vec![0u64; requests.len()];
    let mut remaining = available;
    loop {
        let count = requests.iter().zip(&grants).filter(|((_, demand), grant)| demand > *grant).count() as u64;
        if count == 0 || remaining == 0 { break; }
        let share = (remaining / count).max(1);
        for ((_, demand), grant) in requests.iter().zip(&mut grants) {
            let added = demand.saturating_sub(*grant).min(share).min(remaining);
            *grant += added;
            remaining -= added;
        }
    }
    requests.iter().zip(grants).map(|((id,_), grant)| (*id,grant)).collect()
}
impl State {
    fn apply_reports(&mut self) -> bool {
        let mut changed=false;
        for owner in self.owners.values_mut() {
            if let Some((version,mut report))=owner.pending.read() && version!=owner.applied {
                report.ram_bytes=report.ram_bytes.max(report.pinned_ram_bytes);report.gpu_bytes=report.gpu_bytes.max(report.pinned_gpu_bytes);
                owner.report=report;owner.applied=version;changed=true;
            }
        }
        changed
    }

    fn reserved(&self) -> u64 {self.owners.values().filter(|owner|self.unified(owner.device)).fold(self.import_reserved,|sum,owner|sum.saturating_add(owner.reserved_gpu()))}
    fn release(&mut self,id:u64)->Option<Reserved> {
        let reserved=self.reservations.remove(&id)?;
        match reserved {
            Reserved::Import(bytes)=>self.import_reserved-=bytes,
            Reserved::Working {owner,gpu_bytes}=>{self.owners.get_mut(&owner).unwrap().working.remove(&(gpu_bytes,id));}
        }
        Some(reserved)
    }
    fn set_reserved(&mut self,id:u64,reserved:Reserved) {
        self.release(id);
        match reserved {
            Reserved::Import(bytes)=>self.import_reserved+=bytes,
            Reserved::Working {owner,gpu_bytes}=>{self.owners.get_mut(&owner).unwrap().working.insert((gpu_bytes,id));}
        }
        self.reservations.insert(id,reserved);
    }
    fn settled(&self, waiter: &Waiter) -> bool {
        match waiter.kind {
            WaitKind::Ram(seen) => self.ram_updates != seen,
            WaitKind::Reading(seen) => self.ram_readings != seen,
            WaitKind::Working { owner, gpu_bytes, limit } => {
                if !self.owners.contains_key(&owner) { return true; }
                let now = self.gpu_working_limit(owner);
                now < limit || gpu_bytes > self.gpu_ceiling(owner) || self.fits_working(owner, gpu_bytes)
            }
        }
    }
    fn sampled(&self,device:MemoryDevice,facts:DeviceMemoryFacts)->SampledDevice {
        let owned=self.owned_gpu(device);
        let ours_bytes=owned.max(facts.allocated_bytes);
        SampledDevice {facts,ours_bytes,limit_bytes:device_limit(facts,ours_bytes),slack_bytes:facts.allocated_bytes.saturating_sub(owned)}
    }
    fn gpu_ceiling(&self,id:u64)->u64 {
        let Some(device)=self.owners[&id].device.and_then(|device|self.devices.get(&device)) else {return 0;};
        if device.facts.unified {device.limit_bytes.min(self.ram_limit)} else {device.limit_bytes}
    }
    fn owned_gpu(&self,device:MemoryDevice)->u64 {
        self.owners.values().filter(|owner|owner.device==Some(device)).fold(0,|sum,owner|sum.saturating_add(owner.report.gpu_bytes))
    }
    fn device_physical(&self,device:MemoryDevice)->u64 {self.owned_gpu(device).saturating_add(self.devices[&device].slack_bytes)}
    fn out_of_ram(&self) -> bool {
        self.facts.pressure || self.pressure_trip || self.facts.available_bytes.is_none()
            || self.sample_count == 3 && self.available_samples.iter().all(|&available| available < reserve(self.facts))
    }
    fn unified_slack(&self)->u64 {self.devices.values().filter(|device|device.facts.unified).fold(0u64,|sum,device|sum.saturating_add(device.slack_bytes))}
    fn gpu_working_limit(&self,id:u64)->u64 {
        let Some((device,sampled))=self.owners[&id].device.and_then(|device|self.devices.get(&device).map(|sampled|(device,sampled))) else {return 0;};
        let occupied=|owner:&OwnerRecord|owner.held_gpu().max(owner.report.gpu_bytes);
        let held=self.owners.iter().filter(|(other,owner)|owner.device==Some(device) && **other!=id).fold(0u64,|held,(_,owner)|held.saturating_add(occupied(owner)));
        let limit=sampled.limit_bytes.saturating_sub(held);
        let limit=if sampled.facts.unified {limit.min(self.free_ram(sampled.slack_bytes).saturating_add(occupied(&self.owners[&id])))} else {limit};
        limit.max(self.owners[&id].held_gpu())
    }
    fn fits_working(&self,id:u64,gpu_bytes:u64)->bool {
        let owner=&self.owners[&id];
        let added=gpu_bytes.saturating_sub(owner.held_gpu());
        added==0 || gpu_bytes<=self.gpu_working_limit(id) && (!self.unified(owner.device) || added<=self.import_headroom())
    }
    fn import_headroom(&self) -> u64 { self.ram_limit.saturating_sub(self.ram_physical(true)).saturating_sub(self.reserved()) }
    fn ram_terms(&self, owner: &OwnerRecord) -> [u64; 2] {
        let unified=|bytes:u64|if self.unified(owner.device) {bytes}else {0};
        let floor=owner.report.pinned_ram_bytes.saturating_add(unified(owner.held_gpu()));
        [floor.max(owner.report.ram_bytes.saturating_add(unified(owner.report.gpu_bytes))),
            owner.grants.ram.load(Ordering::Acquire).saturating_add(unified(owner.grants.gpu.load(Ordering::Acquire)))]
    }
    fn occupied_ram(&self) -> u64 { self.owners.values().fold(self.unified_slack(),|sum,owner|sum.saturating_add(self.ram_terms(owner)[0])) }
    fn free_ram(&self, reusable: u64) -> u64 { self.ram_limit.saturating_sub(self.import_reserved).saturating_sub(self.occupied_ram().saturating_sub(reusable)) }
    fn covered(&self, id: u64) -> bool {
        let Some(Reserved::Import(bytes))=self.reservations.get(&id).copied() else {return true;};
        self.ram_limit.saturating_sub(self.import_reserved.saturating_sub(bytes)).saturating_sub(self.occupied_ram())>=bytes
    }
    fn coverage(&mut self, reservation: u64, waiter: u64) -> Option<Result<(), CoverageFailure>> {
        if !matches!(self.reservations.get(&reservation),Some(Reserved::Import(_))) {return Some(Err(CoverageFailure::Refused));}
        if self.covered(reservation) {return Some(Ok(()));}
        self.reclaims.retain(|reclaim|reclaim.waiter!=waiter || self.owners.contains_key(&reclaim.owner));
        (!self.reclaims.iter().any(|reclaim|reclaim.waiter==waiter)).then_some(Err(CoverageFailure::Refused))
    }
    fn remove_retired_devices(&mut self) {
        self.devices.retain(|device,_| !self.retired_devices.contains(device) || self.owners.values().any(|owner|owner.device == Some(*device)));
        self.retired_devices.retain(|device| self.devices.contains_key(device));
    }
    fn unified(&self, device: Option<MemoryDevice>) -> bool { device.and_then(|device| self.devices.get(&device)).is_some_and(|device| device.facts.unified) }
    fn ram_physical(&self, pinned: bool) -> u64 {
        self.owners.values().fold(if pinned {0}else {self.unified_slack()}, |bytes,owner| bytes.saturating_add(if pinned {owner.report.pinned_ram_bytes}else {owner.report.ram_bytes})
            .saturating_add(if self.unified(owner.device) {if pinned {owner.report.pinned_gpu_bytes}else {owner.report.gpu_bytes}}else {0}))
    }
    fn rebalance(&self, cache: &BudgetCache) -> Vec<Arc<dyn Fn() -> bool + Send + Sync>> {
        cache.limit.store(self.ram_limit, Ordering::Release);
        let headroom=self.import_headroom();
        cache.headroom.store(headroom, Ordering::Release);
        let owners: Vec<_> = self.owners.values().collect();
        let held: Vec<_> = owners.iter().map(|owner|owner.held_gpu()).collect();
        let mut gpu = held.clone();let mut required = held.clone();
        for (&device, sampled) in &self.devices {
            let on = |owner: &OwnerRecord| owner.device == Some(device);
            let limit = sampled.limit_bytes;
            let mut remaining = limit.saturating_sub(owners.iter().enumerate().filter(|(_,owner)|on(owner)).fold(0u64, |sum,(i,_)|sum.saturating_add(held[i])));
            for level in 0..=MEMORY_CLASSES {
                if level==MEMORY_CLASSES { for (i,_) in owners.iter().enumerate().filter(|(_,owner)|on(owner)) { required[i]=gpu[i]; } }
                let requests:Vec<_> = owners.iter().enumerate().filter(|(_,owner)|on(owner))
                    .map(|(i,owner)|(i,owner.gpu_wanted(level).saturating_sub(gpu[i]))).collect();
                for (i,grant) in distribute(remaining,&requests) { gpu[i]=gpu[i].saturating_add(grant); remaining-=grant; }
            }
            let occupied = |i: usize| held[i].max(owners[i].report.gpu_bytes);
            let free = limit.saturating_sub(owners.iter().enumerate().filter(|(_,owner)|on(owner)).fold(sampled.slack_bytes, |sum,(i,_)|sum.saturating_add(occupied(i))));
            for (i,cap) in resident_caps(free, owners.iter().enumerate().filter(|(_,owner)|on(owner)).map(|(i,owner)|(i,owner.class as usize,occupied(i),[required[i],gpu[i]]))) {
                gpu[i]=gpu[i].min(cap);required[i]=required[i].min(gpu[i]);
            }
        }
        let base: Vec<_> = owners.iter().enumerate().map(|(i,owner)|(owner.report.pinned_ram_bytes,
            if self.unified(owner.device) {held[i]}else {gpu[i]})).collect();
        let mut ram: Vec<_> = base.iter().map(|(ram,_)|*ram).collect();
        let mut unified: Vec<_> = base.iter().map(|(_,gpu)|*gpu).collect();
        let mut remaining = headroom;
        let mut required_shared = vec![0u64; owners.len()];
        for level in 0..=MEMORY_CLASSES {
            let optional = level==MEMORY_CLASSES;
            if optional { for (i,owner) in owners.iter().enumerate() { required_shared[i]=ram[i].saturating_add(if self.unified(owner.device) {unified[i]}else {0}); } }
            let mut requests=Vec::new();
            for (i,owner) in owners.iter().enumerate().filter(|(_,owner)|optional || owner.class as usize==level) {
                if !optional {requests.push((2*i,owner.report.demand_ram_bytes.saturating_sub(ram[i])));}
                if self.unified(owner.device) {requests.push((2*i+1,(if optional {gpu[i]}else {required[i]}).saturating_sub(unified[i])));}
            }
            for (id,grant) in distribute(remaining,&requests) {
                if id%2==0 {ram[id/2]=ram[id/2].saturating_add(grant);} else {unified[id/2]=unified[id/2].saturating_add(grant);}
                remaining-=grant;
            }
        }
        let shared = |i: usize, owner: &OwnerRecord| if self.unified(owner.device) {[base[i].0.saturating_add(base[i].1), owner.report.ram_bytes.saturating_add(owner.report.gpu_bytes), ram[i].saturating_add(unified[i])]}
            else {[base[i].0, owner.report.ram_bytes, ram[i]]};
        let occupied = |i: usize| {let [held,physical,_]=shared(i,owners[i]);held.max(physical)};
        let free = self.ram_limit.saturating_sub(self.import_reserved).saturating_sub((0..owners.len()).fold(self.unified_slack(),|sum,i|sum.saturating_add(occupied(i))));
        for (i,cap) in resident_caps(free, owners.iter().enumerate().map(|(i,owner)|(i,owner.class as usize,occupied(i),[required_shared[i],shared(i,owner)[2]]))) {
            let excess=ram[i].saturating_add(if self.unified(owners[i].device) {unified[i]}else {0}).saturating_sub(cap);
            let gpu_cut=if self.unified(owners[i].device) {excess.min(unified[i].saturating_sub(base[i].1))}else {0};
            unified[i]-=gpu_cut;ram[i]=ram[i].saturating_sub(excess-gpu_cut).max(base[i].0);
        }
        let mut wakes = Vec::new();
        for (i,owner) in owners.iter().enumerate() {
            let changed=owner.grants.ram.swap(ram[i],Ordering::AcqRel)!=ram[i];
            let gpu_changed=owner.grants.gpu.swap(unified[i],Ordering::AcqRel)!=unified[i];
            if (changed || gpu_changed) && let Some(wake)=owner.grants.wake.get() {wakes.push(wake.clone());}
        }
        for (id,owner) in &self.owners {
            let limit=self.gpu_working_limit(*id);
            if owner.grants.working_limit.swap(limit,Ordering::AcqRel)<limit && let Some(wake)=owner.grants.wake.get() && !wakes.iter().any(|woken|Arc::ptr_eq(woken,wake)) {wakes.push(wake.clone());}
        }
        wakes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1024 * MIB;
    fn facts() -> MemoryFacts { MemoryFacts {total_bytes:Some(16*GIB),available_bytes:Some(12*GIB),..Default::default()} }
    fn device(unified: bool) -> DeviceMemoryFacts { DeviceMemoryFacts {budget_bytes:Some(4*GIB),unified,..Default::default()} }
    fn owner(budget:&MemoryBudget,class:MemoryClass,device:Option<MemoryDevice>,ram:u64,gpu:u64)->MemoryOwner {
        let owner=budget.register_owner(MemoryOwnerKind::Scene,class,device);
        owner.report(MemoryReport {demand_ram_bytes:ram,demand_gpu_bytes:gpu,..Default::default()});owner
    }
    fn resident_bytes_reach_another_owner_only_after_their_release(unified:bool) {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(2*GIB),..facts()});
        let device=budget.register_device(device(unified));
        let snapshot=budget.snapshot();
        let limit=if unified {snapshot.ram_limit_bytes.min(snapshot.devices[0].limit_bytes)}else {snapshot.devices[0].limit_bytes};
        let giver=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        giver.report(MemoryReport {gpu_bytes:limit*3/4,pinned_gpu_bytes:limit/8,demand_gpu_bytes:limit/4,..Default::default()});
        let taker=owner(&budget,MemoryClass::Visible,Some(device),0,limit);
        assert!(giver.reported().gpu_bytes+taker.grant().gpu_bytes<=limit,
            "bytes still resident in one owner were granted to another: resident {} granted {} limit {limit}",giver.reported().gpu_bytes,taker.grant().gpu_bytes);
        giver.report(MemoryReport {gpu_bytes:limit/4,pinned_gpu_bytes:limit/8,demand_gpu_bytes:limit/4,..Default::default()});
        assert!(taker.grant().gpu_bytes>=limit/2,"released bytes reach the other owner: granted {} limit {limit}",taker.grant().gpu_bytes);
    }
    #[test]
    fn discrete_resident_bytes_reach_another_owner_only_after_their_release() {resident_bytes_reach_another_owner_only_after_their_release(false);}
    #[test]
    fn unified_resident_bytes_reach_another_owner_only_after_their_release() {resident_bytes_reach_another_owner_only_after_their_release(true);}
    #[test]
    fn unified_renderer_limit_keeps_own_gpu_charges_inside_ram_headroom() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(512*MIB),..facts()});
        let device=budget.register_device(device(true));
        let current=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        current.report(MemoryReport {gpu_bytes:128*MIB,pinned_gpu_bytes:128*MIB,..Default::default()});
        let cpu=owner(&budget,MemoryClass::Warm,None,0,0);
        let working=current.admit_working_through(192*MIB,None).unwrap();
        assert!(cpu.publish(MemoryReport {ram_bytes:64*MIB,pinned_ram_bytes:64*MIB,..Default::default()}));
        assert_eq!(current.gpu_working_limit(),448*MIB,
            "the public query must apply newly published RAM pins before returning the renderer limit");
        let headroom=budget.import_headroom_bytes();
        assert_eq!(headroom,256*MIB);
        let held=working.reserved_bytes();
        assert!(current.admit_working_through(held+headroom+1,None).is_none(),
            "Core admission must refuse new unified GPU work above RAM headroom");
        assert_eq!(current.gpu_working_limit(),headroom+held,
            "the renderer limit must include its own held GPU bytes once and leave other owners' RAM protected");
    }
    #[test]
    fn gpu_working_limit_excludes_other_owners_resident_pins_and_working() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(8*GIB),..facts()});
        let device=budget.register_device(device(false));
        let current=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let other=owner(&budget,MemoryClass::Warm,Some(device),0,0);
        other.report(MemoryReport {gpu_bytes:2*GIB,pinned_gpu_bytes:128*MIB,..Default::default()});
        let limit=budget.snapshot().devices[0].limit_bytes;
        assert_eq!(current.gpu_working_limit(),limit-2*GIB,"resident retention is not another owner's room until it is released");
        other.report(MemoryReport {gpu_bytes:128*MIB,pinned_gpu_bytes:128*MIB,..Default::default()});
        assert_eq!(current.gpu_working_limit(),limit-128*MIB);
        let reservation=other.admit_working_through(192*MIB,None).unwrap();
        assert_eq!(current.gpu_working_limit(),limit-192*MIB);
        assert_eq!(other.gpu_working_limit(),limit);
        drop(reservation);
        assert_eq!(current.gpu_working_limit(),limit-128*MIB);
    }
    #[test]
    fn bytes_admitted_through_a_total_count_once_when_their_owner_reports_them_pinned() {
        for unified in [false,true] {
            let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(8*GIB),..facts()});
            let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),unified,..Default::default()});
            let display=owner(&budget,MemoryClass::Visible,Some(device),0,0);
            let limit=budget.snapshot().devices[0].limit_bytes;
            let through=limit-64*MIB;
            let _cover=display.admit_working_through(through,None).unwrap();
            display.report(MemoryReport {gpu_bytes:through,pinned_gpu_bytes:through,demand_gpu_bytes:through,..Default::default()});
            assert_eq!(display.gpu_working_limit(),limit,"unified={unified}: admitted bytes that are now pinned are not room for more");
            assert!(!display.fits_working_through(limit+1),"unified={unified}: an owner never fits past its device");
            assert!(display.fits_working_through(limit),"unified={unified}: the rest of the device stays available");
        }
    }
    #[test]
    fn slack_in_allocated_blocks_is_room_for_working_but_not_for_caches_or_imports() {
        for unified in [false,true] {
            let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
            let facts=DeviceMemoryFacts {budget_bytes:Some(5*GIB/4),unified,..Default::default()};
            let device=budget.register_device(facts);
            let display=owner(&budget,MemoryClass::Visible,Some(device),0,4*GIB);
            let held=|resident:u64,slack:u64| {
                display.report(MemoryReport {gpu_bytes:resident,pinned_gpu_bytes:256*MIB,demand_gpu_bytes:4*GIB,..Default::default()});
                budget.update_device(device,DeviceMemoryFacts {allocated_bytes:resident+slack,..facts});
                let snapshot=budget.snapshot();
                assert_eq!([snapshot.devices[0].physical_bytes,snapshot.ram_physical_bytes],[GIB,if unified {GIB}else {0}],"unified={unified}: slack stays counted as the app's own");
                (display.gpu_working_limit(),display.grant().gpu_bytes,budget.admit_covered_import(512*MIB).is_some())
            };
            let (full,evicted)=(held(GIB,0),held(256*MIB,768*MIB));
            assert_eq!(evicted.0,full.0,"unified={unified}: evicting leaves its bytes to required work");
            assert_eq!(evicted.0,GIB,"unified={unified}");
            assert_eq!(evicted.1,256*MIB,"unified={unified}: a cache does not grow into slack");
            assert_eq!((full.2,evicted.2),(!unified,!unified),"unified={unified}: slack holds no room for an import");
        }
    }
    #[test]
    fn a_changed_offer_moves_the_limit_alone_and_an_unchanged_one_does_nothing() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(16*GIB),..facts()});
        let device=budget.register_device(Default::default());
        let display=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        display.report(MemoryReport {gpu_bytes:200*MIB,demand_gpu_bytes:4*GIB,..Default::default()});
        let sampled=DeviceMemoryFacts {budget_bytes:Some(1000*MIB),usage_bytes:Some(400*MIB),allocated_bytes:300*MIB,..Default::default()};
        budget.update_device(device,sampled);
        let read=||{let device=&budget.snapshot().devices[0];(device.limit_bytes,device.slack_bytes)};
        assert_eq!(read(),(700*MIB,100*MIB));
        display.report(MemoryReport {gpu_bytes:350*MIB,demand_gpu_bytes:4*GIB,..Default::default()});
        budget.update_offer(device,Some(500*MIB));
        assert_eq!(read(),(300*MIB,100*MIB),"what others use stays as the last full reading found it");
        let rebalanced=REBALANCES.with(std::cell::Cell::get);
        budget.update_offer(device,Some(500*MIB));
        assert_eq!(REBALANCES.with(std::cell::Cell::get),rebalanced,"a repeated signal recomputes nothing");
        budget.update_offer(device,Some(0));
        assert_eq!(read().0,0);
        budget.update_offer(device,Some(1000*MIB));
        assert_eq!(read().0,700*MIB,"an offer that returns brings the limit back");
    }
    #[test]
    fn a_device_limit_holds_between_samples_whatever_the_app_releases_or_allocates() {
        for unified in [false,true] {
            let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(16*GIB),..facts()});
            let others=GIB/2;
            let sampled=|ours:u64|DeviceMemoryFacts {budget_bytes:Some(10*GIB),usage_bytes:Some(ours+others),allocated_bytes:ours,unified,..Default::default()};
            let device=budget.register_device(sampled(0));
            let (raster,shown)=(owner(&budget,MemoryClass::Visible,Some(device),0,0),owner(&budget,MemoryClass::Visible,Some(device),0,0));
            let hold=|owner:&MemoryOwner,bytes:u64|owner.report(MemoryReport {gpu_bytes:bytes,demand_gpu_bytes:bytes,..Default::default()});
            hold(&raster,6*GIB);hold(&shown,GIB);
            budget.update_device(device,sampled(7*GIB));
            let limit=8*GIB-others;
            assert_eq!(budget.snapshot().devices[0].limit_bytes,limit,"unified={unified}");
            assert!(!raster.fits_working_through(limit),"unified={unified}: the other owner still holds its bytes");
            for (held,event) in [(0,"releasing"),(2*GIB,"allocating")] {
                hold(&shown,held);
                assert_eq!(budget.snapshot().devices[0].limit_bytes,limit,"unified={unified}: {event} moved the limit");
                assert_eq!(raster.gpu_working_limit(),limit-held,"unified={unified}: {event} gives and takes exactly its bytes");
            }
            hold(&shown,0);
            assert!(raster.fits_working_through(limit),"unified={unified}: released bytes are room for required work");
        }
    }
    #[test]
    fn a_device_sample_counts_published_bytes_as_the_apps_own() {
        let budget=MemoryBudget::with_facts(facts());
        let sampled=|usage:u64|DeviceMemoryFacts {budget_bytes:Some(1000*MIB),usage_bytes:Some(usage),..Default::default()};
        let device=budget.register_device(sampled(0));
        let raster=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        assert!(raster.publish(MemoryReport {gpu_bytes:300*MIB,demand_gpu_bytes:300*MIB,..Default::default()}));
        budget.update_device(device,sampled(300*MIB));
        budget.flush_reports();
        assert_eq!(raster.gpu_working_limit(),800*MIB);
    }
    #[test]
    fn an_exhausted_device_limit_keeps_each_owners_pinned_floor_for_required_work() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(8*GIB),..facts()});
        for facts in [DeviceMemoryFacts {budget_bytes:Some(GIB),usage_bytes:Some(2*GIB),..Default::default()},
            DeviceMemoryFacts {budget_bytes:Some(0),unified:true,..Default::default()}] {
            let device=budget.register_device(facts);
            let current=owner(&budget,MemoryClass::Visible,Some(device),0,0);
            current.report(MemoryReport {gpu_bytes:4*MIB,pinned_gpu_bytes:20*MIB,..Default::default()});
            let snapshot=budget.snapshot();
            assert_eq!(snapshot.devices.iter().find(|row|row.device==device).unwrap().limit_bytes,0);
            assert_eq!(current.gpu_working_limit(),20*MIB,"{facts:?} leaves required work its own pinned floor");
            budget.unregister_device(device);
        }
    }
    #[test]
    fn a_discrete_device_without_budget_or_heap_has_no_ceiling_of_its_own() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(8*GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {usage_bytes:Some(0),..Default::default()});
        let current=owner(&budget,MemoryClass::Visible,Some(device),0,GIB);
        current.report(MemoryReport {gpu_bytes:4*MIB,pinned_gpu_bytes:20*MIB,demand_gpu_bytes:GIB,..Default::default()});
        assert_eq!(budget.snapshot().devices[0].limit_bytes,u64::MAX);
        assert_eq!(current.grant().gpu_bytes,GIB,"unknown device memory is not zero device memory");
        assert!(current.gpu_working_limit()>=GIB);
    }
    #[test]
    fn accepted_work_reserves_capacity_without_reporting_phantom_pins() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(device(true));
        let cache=owner(&budget,MemoryClass::Warm,Some(device),GIB,GIB);
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let reservation=work.admit_working_through(192*MIB,None).unwrap();
        let snapshot=budget.snapshot();
        assert_eq!(snapshot.ram_physical_bytes,0);assert_eq!(snapshot.ram_pinned_bytes,0);
        assert_eq!(snapshot.devices[0].pinned_bytes,0);
        assert_eq!(snapshot.reserved_bytes,192*MIB);
        assert_eq!(work.grant(),MemoryGrant {ram_bytes:0,gpu_bytes:192*MIB});
        assert!(snapshot.ram_granted_bytes<=GIB);
        assert!(cache.grant().ram_bytes+cache.grant().gpu_bytes<=GIB-192*MIB);
        work.report(MemoryReport {gpu_bytes:64*MIB,pinned_gpu_bytes:64*MIB,..Default::default()});
        let partial=budget.snapshot();assert_eq!(partial.reserved_bytes,128*MIB);assert_eq!(partial.ram_physical_bytes,64*MIB);
        assert_eq!(work.grant(),MemoryGrant {ram_bytes:0,gpu_bytes:192*MIB});
        reservation.commit(&work,MemoryReport {gpu_bytes:192*MIB,pinned_gpu_bytes:192*MIB,..Default::default()}).unwrap();
        let snapshot=budget.snapshot();
        assert_eq!(snapshot.ram_physical_bytes,192*MIB);assert_eq!(snapshot.ram_pinned_bytes,192*MIB);
        assert_eq!(snapshot.reserved_bytes,0);
        assert!(snapshot.ram_granted_bytes<=GIB,"allocation consumes its obligation, never both charges");
        assert_eq!(work.grant(),MemoryGrant {ram_bytes:0,gpu_bytes:192*MIB});
    }

    #[test]
    fn working_through_a_total_reserves_only_what_pins_and_working_do_not_hold() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),..Default::default()});
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        work.report(MemoryReport {gpu_bytes:32*MIB,pinned_gpu_bytes:32*MIB,..Default::default()});
        let first=work.admit_working_through(96*MIB,None).unwrap();
        assert_eq!(work.working(),64*MIB);
        let second=work.admit_working_through(128*MIB,None).unwrap();
        assert_eq!(work.working(),96*MIB);
        drop(first);
        assert_eq!(work.working(),96*MIB,"the higher total still holds");
        drop(second);
        assert_eq!(work.working(),0);
        assert!(work.admit_working_through(GIB,None).is_none(),"the device limit refuses the rest");
    }

    fn optional_bytes_take_only_room_no_other_owner_demands(unified:bool) {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(8*GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(2*GIB),unified,..Default::default()});
        let limit=budget.snapshot().devices[0].limit_bytes;
        let painting=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        painting.report(MemoryReport {gpu_bytes:400*MIB,pinned_gpu_bytes:64*MIB,demand_gpu_bytes:600*MIB,..Default::default()});
        let warm=owner(&budget,MemoryClass::Warm,Some(device),0,0);
        warm.report(MemoryReport {gpu_bytes:300*MIB,demand_gpu_bytes:300*MIB,..Default::default()});
        let display=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        display.report(MemoryReport {gpu_bytes:200*MIB,pinned_gpu_bytes:64*MIB,demand_gpu_bytes:200*MIB,optional_gpu_bytes:u64::MAX,..Default::default()});
        assert_eq!(painting.grant().gpu_bytes,600*MIB,"optional room never shrinks another owner's demand");
        assert_eq!(warm.grant().gpu_bytes,300*MIB,"optional room comes after every class of demand");
        assert_eq!(display.grant().gpu_bytes,limit-900*MIB,"optional room fills what no owner demands");
        display.report(MemoryReport {gpu_bytes:limit-900*MIB,pinned_gpu_bytes:64*MIB,demand_gpu_bytes:200*MIB,optional_gpu_bytes:u64::MAX,..Default::default()});
        painting.report(MemoryReport {gpu_bytes:400*MIB,pinned_gpu_bytes:64*MIB,demand_gpu_bytes:800*MIB,..Default::default()});
        assert_eq!(display.grant().gpu_bytes,limit-1100*MIB,"optional room shrinks first under demand");
        assert_eq!(painting.grant().gpu_bytes,600*MIB,"optional bytes still resident are not yet free");
        display.report(MemoryReport {gpu_bytes:limit-1100*MIB,pinned_gpu_bytes:64*MIB,demand_gpu_bytes:200*MIB,optional_gpu_bytes:u64::MAX,..Default::default()});
        assert_eq!(painting.grant().gpu_bytes,800*MIB,"released optional bytes reach the demand");
        assert_eq!(warm.grant().gpu_bytes,300*MIB);
    }
    #[test]
    fn discrete_optional_bytes_take_only_room_no_other_owner_demands() {optional_bytes_take_only_room_no_other_owner_demands(false);}
    #[test]
    fn unified_optional_bytes_take_only_room_no_other_owner_demands() {optional_bytes_take_only_room_no_other_owner_demands(true);}

    #[test]
    fn a_headroom_change_wakes_only_owners_whose_grant_changed() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(4*GIB),..facts()});
        let device=budget.register_device(device(true));
        let display=owner(&budget,MemoryClass::Visible,Some(device),0,256*MIB);
        let reads=owner(&budget,MemoryClass::Warm,None,64*MIB,0);
        let woken=Arc::new(AtomicU64::new(0));
        for owner in [&display,&reads] {let woken=woken.clone();owner.set_wake(Arc::new(move||{woken.fetch_add(1,Ordering::SeqCst);true}));}
        let (grants,headroom)=([display.grant(),reads.grant()],budget.import_headroom_bytes());
        display.report(MemoryReport {gpu_bytes:128*MIB,pinned_gpu_bytes:128*MIB,demand_gpu_bytes:256*MIB,..Default::default()});
        assert_eq!([display.grant(),reads.grant()],grants,"the pin stays inside both grants");
        assert_ne!(budget.import_headroom_bytes(),headroom,"a unified pin moves the import headroom");
        assert_eq!(woken.load(Ordering::SeqCst),0,"a headroom change woke owners whose grants did not change");
    }
    #[test]
    fn a_release_that_raises_an_owners_grant_and_working_limit_wakes_it_once() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),..Default::default()});
        let display=owner(&budget,MemoryClass::Visible,Some(device),0,GIB);
        let raster=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        raster.report(MemoryReport {gpu_bytes:640*MIB,pinned_gpu_bytes:640*MIB,demand_gpu_bytes:640*MIB,..Default::default()});
        let woken=Arc::new(AtomicU64::new(0));
        {let woken=woken.clone();display.set_wake(Arc::new(move||{woken.fetch_add(1,Ordering::SeqCst);true}));}
        let (grant,limit)=(display.grant().gpu_bytes,display.room().published_gpu_working_limit());
        raster.report(MemoryReport::default());
        assert!(display.grant().gpu_bytes>grant && display.room().published_gpu_working_limit()>limit,"the release raises the display's grant and working limit");
        assert_eq!(woken.load(Ordering::SeqCst),1,"one release wakes the display once");
    }
    #[test]
    fn a_refused_working_admission_wakes_once_when_another_owner_releases() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),..Default::default()});
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let other=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let held=other.admit_working_through(640*MIB,None).unwrap();
        let wakes=Arc::new(AtomicU64::new(0));
        let wake:Arc<dyn Fn()+Send+Sync>={let wakes=wakes.clone();Arc::new(move||{wakes.fetch_add(1,Ordering::SeqCst);})};
        assert!(work.admit_working_through(256*MIB,Some(wake.clone())).is_none());
        assert!(work.admit_working_through(256*MIB,Some(wake)).is_none());
        other.report(MemoryReport {gpu_bytes:MIB,demand_gpu_bytes:MIB,..Default::default()});
        budget.flush_reports();
        assert_eq!(wakes.load(Ordering::SeqCst),0,"no release, no wake");
        drop(held);
        assert_eq!(wakes.load(Ordering::SeqCst),1,"the release wakes the refused admission once");
        other.report(MemoryReport::default());
        assert_eq!(wakes.load(Ordering::SeqCst),1);
        assert!(work.admit_working_through(256*MIB,None).is_some());
    }

    #[test]
    fn a_working_fit_query_matches_admission_without_reserving() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),..Default::default()});
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let other=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let held=other.admit_working_through(640*MIB,None).unwrap();
        assert!(!work.fits_working_through(512*MIB) && work.admit_working_through(512*MIB,None).is_none());
        let before=budget.snapshot();
        assert!(work.fits_working_through(64*MIB));
        assert_eq!(before,budget.snapshot(),"a fit query reserves nothing");
        drop(held);
        assert!(work.fits_working_through(512*MIB) && work.admit_working_through(512*MIB,None).is_some());
    }

    #[test]
    fn denied_working_admission_leaves_no_reservation_or_physical_pin() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(device(true));
        let first=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let later=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let held=first.admit_working_through(768*MIB,None).unwrap();
        let before=budget.snapshot();
        for _ in 0..10 {assert!(later.admit_working_through(512*MIB,None).is_none());}
        assert_eq!(before,budget.snapshot());
        let imported=budget.admit_import(256*MIB).unwrap();
        assert!(later.admit_working_through(1,None).is_none());
        assert_eq!(budget.snapshot().ram_pinned_bytes,256*MIB,"only the existing import is pinned");
        drop(held);drop(imported);
        assert!(later.admit_working_through(512*MIB,None).is_some());
    }

    #[test]
    fn discrete_work_uses_its_device_capacity_and_keeps_ram_available() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(device(false));
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let reserved=work.admit_working_through(2*GIB,None).unwrap();
        assert!(budget.admit_import(GIB).is_some());
        assert!(work.admit_working_through(4*GIB,None).is_none());
        assert_eq!(budget.snapshot().devices[0].pinned_bytes,0);
        drop(reserved);assert!(work.admit_working_through(2*GIB,None).is_some());
    }

    #[test]
    fn grant_wakes_can_complete_pressure_work_and_reenter_the_budget() {
        let budget = MemoryBudget::with_facts(facts());
        let cache = owner(&budget, MemoryClass::Warm, None, u64::MAX, 0);
        let locked = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicU64::new(0));
        let manager = Arc::downgrade(&budget.0);
        let observed = locked.clone();
        let completed = calls.clone();
        cache.set_wake(Arc::new(move || {
            completed.fetch_add(1, Ordering::Relaxed);
            let budget = MemoryBudget(manager.upgrade().unwrap());
            if budget.0.state.try_lock().is_err() {
                observed.store(true, Ordering::Relaxed);
                return true;
            }
            budget.flush_reports();
            let _ = budget.snapshot();
            true
        }));
        let report = |bytes| MemoryReport { ram_bytes: bytes, pinned_ram_bytes: bytes,
            demand_ram_bytes: u64::MAX, ..Default::default() };
        cache.report(report(MIB));
        budget.update_ram(MemoryFacts { override_bytes: Some(2 * GIB), ..facts() }, 1000);
        assert!(cache.publish(report(2 * MIB)));
        budget.flush_reports();
        let reservation = budget.admit_import(64 * MIB).unwrap();
        assert!(reservation.resize(128 * MIB));
        let second = budget.admit_import(64 * MIB).unwrap();
        reservation.merge(second).unwrap();
        assert!(cache.publish(report(3 * MIB)));
        assert!(reservation.resize(193 * MIB));
        let authored = budget.register_owner(MemoryOwnerKind::Authored, MemoryClass::Pinned, None);
        reservation.commit(&authored, report(64 * MIB)).unwrap();
        let reservation = budget.admit_import(MIB).unwrap();
        drop(reservation);
        drop(authored);
        cache.report(report(0));
        budget.set_ram_override(Some(GIB));
        assert!(calls.load(Ordering::Relaxed) >= 8);
        assert!(!locked.load(Ordering::Relaxed), "grant wakes must run after releasing the budget lock");
    }
    #[test]
    fn cloned_handles_and_windows_charge_one_physical_owner_until_final_drop() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);
        let first=owner(&budget,MemoryClass::Visible,None,GIB,0);
        first.report(MemoryReport {ram_bytes:700*MIB,demand_ram_bytes:GIB,..Default::default()});
        let second_window=first.clone();
        assert_eq!(budget.snapshot().ram_physical_bytes,700*MIB);
        assert_eq!(budget.snapshot().rows[MemoryOwnerKind::Scene as usize][MemoryClass::Visible as usize].owners,1);
        drop(first);assert_eq!(budget.snapshot().ram_physical_bytes,700*MIB);
        let other=owner(&budget,MemoryClass::Visible,None,GIB,0);
        other.report(MemoryReport {ram_bytes:500*MIB,demand_ram_bytes:GIB,..Default::default()});
        assert_eq!(budget.snapshot().ram_physical_bytes,1200*MIB);
        drop(second_window);assert_eq!(budget.snapshot().ram_physical_bytes,500*MIB);
        drop(other);assert_eq!(budget.snapshot().ram_physical_bytes,0);
    }
    #[test]
    fn unified_gpu_is_counted_once_in_ram_while_discrete_devices_are_independent() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);
        let unified=budget.register_device(device(true));let discrete=budget.register_device(device(false));
        let first=owner(&budget,MemoryClass::Visible,Some(unified),GIB,2*GIB);
        first.report(MemoryReport {ram_bytes:100*MIB,gpu_bytes:200*MIB,demand_ram_bytes:GIB,demand_gpu_bytes:2*GIB,..Default::default()});
        let second=owner(&budget,MemoryClass::Visible,Some(discrete),GIB,2*GIB);
        second.report(MemoryReport {ram_bytes:300*MIB,gpu_bytes:400*MIB,demand_ram_bytes:GIB,demand_gpu_bytes:2*GIB,..Default::default()});
        let snapshot=budget.snapshot();assert_eq!(snapshot.ram_physical_bytes,600*MIB);
        assert_eq!(snapshot.ram_granted_bytes,4*GIB);
        assert_eq!(snapshot.devices[0].physical_bytes,200*MIB);assert_eq!(snapshot.devices[1].physical_bytes,400*MIB);
        assert_eq!(first.grant(),MemoryGrant {ram_bytes:GIB,gpu_bytes:2*GIB});
        assert_eq!(second.grant(),MemoryGrant {ram_bytes:GIB,gpu_bytes:2*GIB});
        budget.unregister_device(unified);
        assert_eq!(budget.snapshot().ram_physical_bytes,600*MIB);
        assert_eq!(budget.snapshot().devices.len(),2);
        drop(first);
        assert_eq!(budget.snapshot().ram_physical_bytes,300*MIB);
        assert_eq!(budget.snapshot().devices.len(),1);
        drop(second);budget.unregister_device(discrete);assert!(budget.snapshot().devices.is_empty());
    }
    #[test]
    fn grants_preserve_visible_priority_and_share_one_process_limit() {
        let budget=MemoryBudget::new();
        budget.update_ram(MemoryFacts {override_bytes:Some(GIB),..facts()},0);
        let first=owner(&budget,MemoryClass::Visible,None,u64::MAX,0);
        let second=owner(&budget,MemoryClass::Visible,None,u64::MAX,0);
        let warm=owner(&budget,MemoryClass::Warm,None,u64::MAX,0);
        assert_eq!(first.grant().ram_bytes,GIB/2);assert_eq!(second.grant().ram_bytes,GIB/2);assert_eq!(warm.grant().ram_bytes,0);
        drop(second);assert_eq!(first.grant().ram_bytes,GIB);assert_eq!(warm.grant().ram_bytes,0);
        first.report(MemoryReport {demand_ram_bytes:300*MIB,..Default::default()});
        assert_eq!(warm.grant().ram_bytes,GIB-300*MIB);
    }
    struct ControllerTrace { limits: Vec<u64>, quarter_cuts: u64 }
    impl ControllerTrace {
        fn steady_score(&self) -> [u64; 4] {
            let values = self.limits.iter().skip(600).map(|bytes| bytes / MIB).collect::<Vec<_>>();
            assert!(!values.is_empty());
            [values.iter().sum::<u64>() / values.len() as u64,
                *values.iter().min().unwrap(), *values.iter().max().unwrap(), self.quarter_cuts]
        }
    }
    fn xorshift(rng: &mut u64) -> u64 {
        *rng ^= (*rng).wrapping_shl(13);
        *rng ^= *rng >> 7;
        *rng ^= (*rng).wrapping_shl(17);
        *rng
    }
    fn controller_noise(rng: &mut u64, other_bytes: u64, percent: u64) -> i128 {
        let span = 2 * percent * other_bytes / 100 + 1;
        i128::from(xorshift(rng) % span) - i128::from(percent * other_bytes / 100)
    }
    fn controller_samples(other_mib: u64, noise_percent: u64, seconds: u64,
        external_change: impl Fn(u64) -> (u64, bool)) -> ControllerTrace
    {
        let budget = MemoryBudget::new();
        let cache = owner(&budget, MemoryClass::Visible, None, 8 * GIB, 0);
        let mut resident = 0;
        let mut previous = 0;
        let mut rng = 0x9E3779B97F4A7C15;
        let mut trace = ControllerTrace { limits: Vec::new(), quarter_cuts: 0 };
        for second in 0..seconds {
            let other_bytes = other_mib * MIB;
            let noise = controller_noise(&mut rng, other_bytes, noise_percent);
            let (extra, pressure) = external_change(second);
            let available = (i128::from(8 * GIB) - i128::from(other_bytes) - noise
                - i128::from(extra) - i128::from(resident)).max(0) as u64;
            assert_eq!(budget.snapshot().ram_physical_bytes, resident);
            budget.update_ram(MemoryFacts { total_bytes: Some(8 * GIB),
                available_bytes: Some(available), tablet: true, pressure, ..Default::default() }, second * 1000);
            let limit = budget.ram_limit_bytes();
            assert_eq!(cache.grant().ram_bytes, limit);
            if previous != 0 && limit < previous && limit <= previous * 3 / 4 {
                trace.quarter_cuts += 1;
            }
            previous = limit;
            resident = if resident < limit { resident + (limit - resident) / 2 } else { limit };
            cache.report(MemoryReport { ram_bytes: resident, demand_ram_bytes: 8 * GIB, ..Default::default() });
            trace.limits.push(limit);
        }
        trace
    }
    const MOVINK_TOTAL: u64 = 8_070_660 * 1024;
    const MOVINK_THRESHOLD: u64 = 216 * MIB;
    const MOVINK_CACHED_CHROME: u64 = (165_236 + 1_145_252) * 1024;
    fn movink(available: u64, low_memory: bool) -> MemoryFacts {
        android_facts(MemoryFacts { total_bytes: Some(MOVINK_TOTAL), available_bytes: Some(1_224_712 * 1024), tablet: true, ..Default::default() },
            Some(AndroidMemory { total_bytes: MOVINK_TOTAL, available_bytes: available, threshold_bytes: MOVINK_THRESHOLD, low_memory }))
    }
    #[test]
    fn android_low_memory_cuts_the_budget_until_a_calm_sample() {
        let budget = MemoryBudget::with_facts(movink(MOVINK_CACHED_CHROME, false));
        let steady = budget.ram_limit_bytes();
        budget.update_ram(movink(MOVINK_CACHED_CHROME, true), 1000);
        assert_eq!(budget.ram_limit_bytes(), steady * 3 / 4);
        for second in 2..30 {
            budget.update_ram(movink(MOVINK_CACHED_CHROME, true), second * 1000);
            assert_eq!(budget.ram_limit_bytes(), steady * 3 / 4, "held pressure does not regrow at {second} s");
        }
    }
    #[test]
    fn android_kills_of_cached_apps_let_a_first_picture_and_the_share_in() {
        let lmkd_floor = MOVINK_THRESHOLD + 128 * MIB;
        let mut cached_apps = 3_321_165_824u64;
        let budget = MemoryBudget::with_facts(movink(MOVINK_CACHED_CHROME, false));
        let gpu = budget.register_device(DeviceMemoryFacts { heap_bytes: Some(MOVINK_TOTAL), unified: true, ..Default::default() });
        let display = owner(&budget, MemoryClass::Visible, Some(gpu), 0, 0);
        let samples = owner(&budget, MemoryClass::Warm, None, 8 * GIB, 0);
        let picture = 600 * MIB;
        let (mut pinned, mut decoded, mut available, mut ready) = (0, 0, MOVINK_CACHED_CHROME, None);
        for second in 0..600 {
            let held = pinned + decoded;
            if pinned < picture && let Some(step) = display.admit_working_through((pinned + 64 * MIB).min(picture), None) {
                pinned = (pinned + 64 * MIB).min(picture);
                step.commit(&display, MemoryReport { gpu_bytes: pinned, pinned_gpu_bytes: pinned, demand_gpu_bytes: picture, ..Default::default() }).unwrap();
                if pinned == picture { ready.get_or_insert(second); }
            }
            decoded = samples.grant().ram_bytes;
            samples.report(MemoryReport { ram_bytes: decoded, demand_ram_bytes: 8 * GIB, ..Default::default() });
            available = (available + held).saturating_sub(pinned + decoded);
            let killed = lmkd_floor.saturating_sub(available).min(cached_apps);
            cached_apps -= killed;
            available += killed;
            assert!(available >= MOVINK_THRESHOLD, "the budget pushed Android below its low-memory line at {second} s");
            budget.update_ram(movink(available, false), second * 1000);
        }
        assert!(ready.is_some_and(|second| second < 10), "the first picture was admitted at {ready:?} s under a {} MiB limit", budget.ram_limit_bytes() / MIB);
        assert_eq!(budget.ram_limit_bytes(), fraction(MOVINK_TOTAL, 45, 100), "memory Android freed from cached apps reaches the tablet share");
    }
    #[test]
    fn mob_2_system_memory_pressure_cuts_the_budget_once_until_a_calm_sample() {
        let budget = MemoryBudget::with_facts(facts());
        let steady = budget.ram_limit_bytes();
        budget.note_pressure();
        budget.note_pressure();
        assert_eq!(budget.ram_limit_bytes(), steady * 3 / 4, "repeated pressure cuts a quarter once");
        budget.update_ram(facts(), 0);
        assert!(!budget.0.state.lock().unwrap().pressure_trip, "the next calm sample clears the trip");
    }
    #[test]
    fn sustained_pressure_does_not_regrow_the_budget() {
        let trace = controller_samples(3584, 0, 638, |second| (0, (600..632).contains(&second)));
        let before = trace.limits[599];
        let cut = trace.limits[600];
        assert_eq!([before / MIB, cut / MIB], [3360, 2520]);
        assert_eq!(cut, before * 3 / 4);
        assert_eq!(trace.quarter_cuts, 1);
        assert!(trace.limits[601..632].iter().all(|&limit| limit == cut));
        let grown = cut + cut / 10;
        assert_eq!(trace.limits[632], grown);
        assert!(trace.limits[633..637].iter().all(|&limit| limit == grown));
        assert_eq!(trace.limits[637], grown + grown / 10);
    }
    #[test]
    fn isolated_low_samples_do_not_collapse_the_budget() {
        let budget = MemoryBudget::new();
        let cache = owner(&budget, MemoryClass::Visible, None, 8 * GIB, 0);
        let tablet = |available| MemoryFacts { total_bytes: Some(8 * GIB),
            available_bytes: Some(available), tablet: true, ..Default::default() };
        budget.update_ram(tablet(6 * GIB), 0);
        let initial = budget.ram_limit_bytes();
        assert_eq!(initial / MIB, 3686);
        for second in 1..=600 {
            cache.report(MemoryReport { ram_bytes: 0, demand_ram_bytes: 8 * GIB, ..Default::default() });
            budget.update_ram(tablet(if second % 30 == 0 { GIB } else { 6 * GIB }), second * 1000);
            assert_eq!(budget.snapshot().ram_physical_bytes, 0);
            assert_eq!(cache.grant().ram_bytes, initial, "sample {second}");
            assert_eq!(budget.ram_limit_bytes(), initial, "sample {second}");
        }
    }
    #[test]
    fn closed_loop_controls_match_scored_limits() {
        for (others, noise, expected) in [
            (3584, 0, [3360, 3360, 3360, 0]),
            (4608, 2, [2174, 2174, 2174, 0]),
            (2560, 2, [3686, 3686, 3686, 0]),
        ] {
            let trace = controller_samples(others, noise, 1800, |_| (0, false));
            assert_eq!(trace.steady_score(), expected, "others={others}, noise={noise}");
        }
    }
    #[test]
    fn noisy_closed_loop_matches_scored_limits() {
        for (noise, expected) in [(2, [3145, 3145, 3145, 1]), (5, [3206, 2433, 3250, 2])] {
            let trace = controller_samples(3584, noise, 1800, |_| (0, false));
            assert_eq!(trace.steady_score(), expected, "noise={noise}");
        }
    }
    #[test]
    fn one_sample_external_loss_keeps_scored_limit() {
        let trace = controller_samples(3584, 0, 400,
            |second| (if second == 200 { 800 * MIB } else { 0 }, false));
        let lowest = trace.limits[200..230].iter().map(|bytes| bytes / MIB).min().unwrap();
        assert_eq!([trace.limits[199] / MIB, lowest, trace.limits[230] / MIB,
            trace.limits[320] / MIB], [3360; 4]);
        assert_eq!(trace.quarter_cuts, 0);
    }
    #[test]
    fn sustained_external_loss_reaches_scored_limit() {
        let trace = controller_samples(3584, 0, 400,
            |second| (if second >= 200 { 2 * GIB } else { 0 }, false));
        let before = trace.limits[199] / MIB;
        let first = (200..400).find(|&second| trace.limits[second] / MIB < before * 9 / 10).unwrap();
        assert_eq!([before, (first - 200) as u64, trace.limits[399] / MIB], [3360, 2, 1024]);
    }
    #[test]
    fn process_and_user_caps_apply_below_the_controller_band() {
        for process_cap in [false, true] {
            let budget = MemoryBudget::with_facts(facts());
            let cap = fraction(budget.ram_limit_bytes(), 99, 100);
            let facts = if process_cap { MemoryFacts { process_limit_bytes: Some(cap), ..facts() } }
                else { MemoryFacts { override_bytes: Some(cap), ..facts() } };
            budget.update_ram(facts, 1000);
            assert_eq!(budget.ram_limit_bytes(), cap);
        }
    }
    #[test]
    fn the_errors_of_one_out_of_memory_incident_halve_the_limit_once() {
        let facts=MemoryFacts {host_default_bytes:Some(2*GIB),..Default::default()};
        let budget=MemoryBudget::with_facts(facts);
        budget.register_device(device(true));
        for _ in 0..3 {budget.out_of_memory();}
        assert_eq!(budget.ram_limit_bytes(),GIB,"one incident halves once");
        budget.update_ram(facts,60_000);
        budget.out_of_memory();
        assert_eq!(budget.ram_limit_bytes(),512*MIB,"a later incident halves again");
    }
    #[test]
    fn out_of_memory_halves_the_unified_limit_to_the_floor_and_it_does_not_regrow() {
        let budget=MemoryBudget::with_facts(MemoryFacts {host_default_bytes:Some(2*GIB),..Default::default()});
        budget.register_device(device(true));
        assert_eq!(budget.ram_limit_bytes(),2*GIB);
        budget.out_of_memory();
        assert_eq!(budget.ram_limit_bytes(),GIB);
        assert!(budget.snapshot().devices[0].limit_bytes<=GIB);
        budget.update_ram(MemoryFacts {host_default_bytes:Some(2*GIB),..Default::default()},60_000);
        assert_eq!(budget.ram_limit_bytes(),GIB,"no regrowth without available-memory evidence");
        for _ in 0..4 {budget.update_ram(MemoryFacts {host_default_bytes:Some(2*GIB),..Default::default()},60_000);budget.out_of_memory();}
        assert_eq!(budget.ram_limit_bytes(),384*MIB);
    }
    #[test]
    fn pressure_and_configuration_cannot_reduce_the_final_target_below_the_floor() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(512*MIB),..facts()});
        budget.update_ram(MemoryFacts {pressure:true,..facts()},1000);
        assert_eq!(budget.ram_limit_bytes(),384*MIB);
        budget.set_ram_override(Some(64*MIB));
        budget.update_ram(MemoryFacts {available_bytes:Some(0),process_limit_bytes:Some(32*MIB),pressure:true,..facts()},2000);
        assert_eq!(budget.ram_limit_bytes(),384*MIB);
        let owner=owner(&budget,MemoryClass::Pinned,None,0,0);
        owner.report(MemoryReport {ram_bytes:512*MIB,pinned_ram_bytes:512*MIB,..Default::default()});
        assert_eq!(budget.snapshot().pinned_debt_bytes,128*MIB);
        assert!(budget.admit_import(1).is_none());
    }
    #[test]
    fn lowered_limit_preserves_pinned_owner_and_reports_debt() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);
        let gpu=budget.register_device(device(true));
        let stroke=owner(&budget,MemoryClass::Pinned,Some(gpu),0,0);
        stroke.report(MemoryReport {ram_bytes:500*MIB,gpu_bytes:800*MIB,pinned_ram_bytes:500*MIB,pinned_gpu_bytes:800*MIB,..Default::default()});
        budget.update_ram(MemoryFacts {override_bytes:Some(384*MIB),..facts()},1000);
        assert_eq!(stroke.grant(),MemoryGrant {ram_bytes:500*MIB,gpu_bytes:800*MIB});
        let snapshot=budget.snapshot();assert_eq!(snapshot.ram_pinned_bytes,1300*MIB);
        assert_eq!(snapshot.pinned_debt_bytes,916*MIB);assert!(budget.admit_import(1).is_none());
    }
    #[test]
    fn lowered_cache_grants_stop_at_reported_pins() {
        for class in [MemoryClass::Visible,MemoryClass::Warm] {
            let budget=MemoryBudget::new();budget.update_ram(facts(),0);
            let gpu=budget.register_device(device(true));
            let cache=owner(&budget,class,Some(gpu),0,128*MIB);
            cache.report(MemoryReport {gpu_bytes:128*MIB,pinned_gpu_bytes:128*MIB,demand_gpu_bytes:256*MIB,..Default::default()});
            assert_eq!(cache.grant().gpu_bytes,256*MIB);
            budget.update_device(gpu,DeviceMemoryFacts {budget_bytes:Some(64*MIB),..device(true)});
            assert_eq!(cache.grant().gpu_bytes,128*MIB);
            let snapshot=budget.snapshot();let device=snapshot.devices.iter().find(|row|row.device==gpu).unwrap();
            assert!(device.physical_bytes<=device.granted_bytes.max(device.pinned_bytes));
            assert!(device.granted_bytes>=device.pinned_bytes);
        }
    }
    #[test]
    fn import_above_512_mib_is_admitted_and_refusal_does_not_change_existing_reports() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);
        let artwork=owner(&budget,MemoryClass::Pinned,None,0,0);
        artwork.report(MemoryReport {ram_bytes:GIB,pinned_ram_bytes:GIB,..Default::default()});
        assert!(budget.admit_import(700*MIB).is_some());
        let before=budget.snapshot();assert!(budget.admit_import(16*GIB).is_none());let after=budget.snapshot();
        assert_eq!(before.rows,after.rows);assert_eq!(before.ram_physical_bytes,after.ram_physical_bytes);assert_eq!(after.refusals,before.refusals+1);
    }
    #[test]
    fn unknown_and_partial_facts_use_configured_or_host_default_limits() {
        for (facts, expected) in [
            (MemoryFacts::default(),384*MIB),
            (MemoryFacts {host_default_bytes:Some(GIB),..Default::default()},GIB),
            (MemoryFacts {total_bytes:Some(16*GIB),..Default::default()},fraction(16*GIB,60,100)),
            (MemoryFacts {total_bytes:Some(8*GIB),tablet:true,..Default::default()},fraction(8*GIB,45,100)),
            (MemoryFacts {process_limit_bytes:Some(128*MIB),..Default::default()},384*MIB),
            (MemoryFacts {host_default_bytes:Some(64*MIB),override_bytes:Some(128*MIB),process_limit_bytes:Some(32*MIB),process_used_bytes:Some(31*MIB),..Default::default()},384*MIB),
            (MemoryFacts {available_bytes:Some(0),..Default::default()},384*MIB),
        ] {
            let budget=MemoryBudget::with_facts(facts);assert_eq!(budget.ram_limit_bytes(),expected);
            assert_eq!(budget.import_headroom_bytes(),expected);
        }
        let budget=MemoryBudget::with_facts(MemoryFacts {process_limit_bytes:Some(0),..facts()});
        assert_eq!(budget.ram_limit_bytes(),384*MIB);
    }
    #[test]
    fn process_headroom_does_not_subtract_owned_pinned_memory_twice() {
        let budget=MemoryBudget::new();let artwork=owner(&budget,MemoryClass::Pinned,None,0,0);
        artwork.report(MemoryReport {ram_bytes:2*GIB,pinned_ram_bytes:2*GIB,..Default::default()});
        budget.update_ram(MemoryFacts {process_limit_bytes:Some(4*GIB),process_used_bytes:Some(3*GIB),..facts()},0);
        assert_eq!(budget.snapshot().ram_limit_bytes,3*GIB);assert!(budget.admit_import(GIB).is_some());assert!(budget.admit_import(GIB+1).is_none());
    }
    #[test]
    fn operation_reservations_are_atomic_across_concurrent_imports() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let barrier=Arc::new(std::sync::Barrier::new(3));
        std::thread::scope(|scope| {
            let first={let budget=budget.clone();let barrier=barrier.clone();scope.spawn(move||{barrier.wait();budget.admit_import(700*MIB)})};
            let second={let budget=budget.clone();let barrier=barrier.clone();scope.spawn(move||{barrier.wait();budget.admit_import(700*MIB)})};
            barrier.wait();
            let reservations=[first.join().unwrap(),second.join().unwrap()];
            assert_eq!(reservations.iter().filter(|token|token.is_some()).count(),1);
            assert_eq!(budget.snapshot().reserved_bytes,700*MIB);assert_eq!(budget.snapshot().refusals,1);
            drop(reservations);assert_eq!(budget.snapshot().reserved_bytes,0);
        });
    }
    #[test]
    fn evictable_cache_bytes_yield_to_a_pinned_import_reservation() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let cache=owner(&budget,MemoryClass::Warm,None,900*MIB,0);
        cache.report(MemoryReport {ram_bytes:900*MIB,demand_ram_bytes:900*MIB,..Default::default()});
        let artwork=owner(&budget,MemoryClass::Pinned,None,0,0);
        artwork.report(MemoryReport {ram_bytes:100*MIB,pinned_ram_bytes:100*MIB,..Default::default()});
        let token=budget.admit_import(700*MIB).unwrap();
        assert_eq!(budget.snapshot().ram_physical_bytes,1000*MIB);
        assert_eq!(budget.snapshot().ram_pinned_bytes,800*MIB);
        assert_eq!(cache.grant().ram_bytes,224*MIB);
        drop(token);assert_eq!(cache.grant().ram_bytes,900*MIB);
    }
    struct Count(AtomicU64);
    impl std::task::Wake for Count {fn wake(self:Arc<Self>) {self.0.fetch_add(1,Ordering::SeqCst);}}
    impl Count {fn get(&self)->u64 {self.0.load(Ordering::SeqCst)}}
    fn import_beside_a_warm_owner(wake:Option<Arc<dyn Fn() -> bool + Send + Sync>>)->(MemoryBudget,MemoryOwner,MemoryReservation) {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let cache=budget.register_owner(MemoryOwnerKind::Other,MemoryClass::Warm,None);
        if let Some(wake)=wake {cache.set_wake(wake);}
        cache.report(MemoryReport {ram_bytes:900*MIB,demand_ram_bytes:900*MIB,..Default::default()});
        let token=budget.admit_import(700*MIB).unwrap();
        (budget,cache,token)
    }
    fn accepting(requests:&Arc<AtomicU64>)->Option<Arc<dyn Fn() -> bool + Send + Sync>> {
        let requests=requests.clone();Some(Arc::new(move||{requests.fetch_add(1,Ordering::SeqCst);true}))
    }
    fn counted()->(Arc<Count>,std::task::Waker) {let count=Arc::new(Count(AtomicU64::new(0)));let waker=std::task::Waker::from(count.clone());(count,waker)}
    #[test]
    fn an_import_that_no_owner_accepts_to_reclaim_for_is_refused_at_once() {
        use std::{future::Future,task::{Context,Poll,Waker}};
        for wake in [None,Some(Arc::new(||false) as Arc<dyn Fn() -> bool + Send + Sync>)] {
            let declines=wake.is_some();
            let (_budget,_cache,token)=import_beside_a_warm_owner(wake);
            let cancel=AtomicBool::new(false);
            let mut waiting=std::pin::pin!(token.covering(&cancel));
            assert_eq!(waiting.as_mut().poll(&mut Context::from_waker(Waker::noop())),Poll::Ready(Err(CoverageFailure::Refused)),
                "an import waiting on a warm owner that cannot answer must be refused, not wait forever (owner declines: {declines})");
        }
    }
    #[test]
    fn an_owner_that_accepts_a_reclaim_and_releases_covers_the_import() {
        use std::{future::Future,task::{Context,Poll}};
        let requests=Arc::new(AtomicU64::new(0));
        let (budget,cache,token)=import_beside_a_warm_owner(accepting(&requests));
        let asked=requests.load(Ordering::SeqCst);
        let cancel=AtomicBool::new(false);let read=AtomicBool::new(false);
        let physical=||budget.snapshot().ram_physical_bytes+if read.load(Ordering::SeqCst) {700*MIB}else {0};
        let mut import=std::pin::pin!(async {let covered=token.covering(&cancel).await;read.store(covered.is_ok(),Ordering::SeqCst);covered});
        let (wakes,waker)=counted();let mut context=Context::from_waker(&waker);
        assert!(import.as_mut().poll(&mut context).is_pending());
        assert_eq!(requests.load(Ordering::SeqCst),asked+1,"the waiting import asks the warm owner to reclaim");
        assert!(physical()<=GIB,"an import must not read into bytes another owner still holds: physical {} limit {GIB}",physical());
        assert!(cache.publish(MemoryReport {ram_bytes:cache.grant().ram_bytes,demand_ram_bytes:900*MIB,..Default::default()}));
        assert!(wakes.get()>0,"a published release wakes the waiting import");
        assert_eq!(import.as_mut().poll(&mut context),Poll::Ready(Ok(())));
        assert!(physical()<=GIB,"physical {} limit {GIB}",physical());
    }
    #[test]
    fn an_owner_that_accepts_a_reclaim_but_cannot_release_refuses_the_import() {
        use std::{future::Future,task::{Context,Poll}};
        let requests=Arc::new(AtomicU64::new(0));
        let (_budget,cache,token)=import_beside_a_warm_owner(accepting(&requests));
        let earlier=cache.reclaim_epoch();
        let cancel=AtomicBool::new(false);
        let mut waiting=std::pin::pin!(token.covering(&cancel));
        let (wakes,waker)=counted();let mut context=Context::from_waker(&waker);
        assert!(waiting.as_mut().poll(&mut context).is_pending());
        cache.report(MemoryReport {ram_bytes:500*MIB,demand_ram_bytes:900*MIB,..Default::default()});
        cache.reclaimed(earlier);
        assert!(waiting.as_mut().poll(&mut context).is_pending(),"a partial release from a pass that began before the request does not answer it");
        let woken=wakes.get();
        cache.reclaimed(cache.reclaim_epoch());
        assert!(wakes.get()>woken,"the owner's answer wakes the import");
        assert_eq!(waiting.as_mut().poll(&mut context),Poll::Ready(Err(CoverageFailure::Refused)));
        assert!(!cache.reclaim_unanswered());
    }
    #[test]
    fn an_import_whose_covering_release_is_still_being_disposed_waits_for_it_instead_of_being_refused() {
        use std::{future::Future,task::{Context,Poll}};
        let requests=Arc::new(AtomicU64::new(0));
        let (budget,cache,token)=import_beside_a_warm_owner(accepting(&requests));
        let disposing=budget.register_owner(MemoryOwnerKind::Other,MemoryClass::Pinned,None);
        let cancel=AtomicBool::new(false);
        let mut waiting=std::pin::pin!(token.covering(&cancel));
        let (_wakes,waker)=counted();let mut context=Context::from_waker(&waker);
        assert!(waiting.as_mut().poll(&mut context).is_pending());
        disposing.report(MemoryReport {ram_bytes:600*MIB,pinned_ram_bytes:600*MIB,..Default::default()});
        cache.report(MemoryReport {ram_bytes:300*MIB,demand_ram_bytes:900*MIB,..Default::default()});
        assert!(waiting.as_mut().poll(&mut context).is_pending(),"an import refused while the bytes its accepted reclaim moved out are still being disposed");
        disposing.report(MemoryReport::default());
        assert_eq!(waiting.as_mut().poll(&mut context),Poll::Ready(Ok(())),"the disposed bytes cover the import");
    }
    #[test]
    fn cancelling_an_import_wakes_and_ends_its_coverage_wait() {
        use std::{future::Future,task::{Context,Poll}};
        let requests=Arc::new(AtomicU64::new(0));
        let (_budget,_cache,token)=import_beside_a_warm_owner(accepting(&requests));
        let cancel=AtomicBool::new(false);
        let mut waiting=std::pin::pin!(token.covering(&cancel));
        let (wakes,waker)=counted();let mut context=Context::from_waker(&waker);
        assert!(waiting.as_mut().poll(&mut context).is_pending());
        let woken=wakes.get();
        std::thread::scope(|scope|scope.spawn(||crate::cancel(&cancel)).join().unwrap());
        assert!(wakes.get()>woken,"cancelling wakes the waiting import without any ledger change");
        assert_eq!(waiting.as_mut().poll(&mut context),Poll::Ready(Err(CoverageFailure::Cancelled)));
    }
    #[test]
    fn a_coverage_wake_that_reenters_the_ledger_does_not_deadlock() {
        use std::{future::Future,task::{Context,Wake,Waker}};
        struct Reentering {cache:MemoryOwner,wakes:AtomicU64}
        impl Wake for Reentering {
            fn wake(self:Arc<Self>) {self.wake_by_ref();}
            fn wake_by_ref(self:&Arc<Self>) {
                if self.wakes.fetch_add(1,Ordering::SeqCst)==0 {self.cache.report(MemoryReport {ram_bytes:800*MIB,demand_ram_bytes:900*MIB,..Default::default()});}
            }
        }
        let (done,finished)=std::sync::mpsc::channel();
        std::thread::spawn(move||{
            let requests=Arc::new(AtomicU64::new(0));
            let (_budget,cache,token)=import_beside_a_warm_owner(accepting(&requests));
            let cancel=AtomicBool::new(false);
            let reentering=Arc::new(Reentering {cache:cache.clone(),wakes:AtomicU64::new(0)});
            let waker=Waker::from(reentering.clone());
            let mut waiting=std::pin::pin!(token.covering(&cancel));
            assert!(waiting.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
            assert!(cache.publish(MemoryReport {ram_bytes:850*MIB,demand_ram_bytes:900*MIB,..Default::default()}));
            done.send(reentering.wakes.load(Ordering::SeqCst)).unwrap();
        });
        let wakes=finished.recv_timeout(std::time::Duration::from_secs(10)).expect("a coverage wake that re-enters the ledger must not deadlock");
        assert!(wakes>=2,"the re-entered ledger change wakes the import again: {wakes} wakes");
    }
    #[test]
    fn dropping_a_waiting_import_withdraws_its_wait_and_its_reclaim_request() {
        use std::{future::Future,task::Context};
        let requests=Arc::new(AtomicU64::new(0));
        let (budget,cache,token)=import_beside_a_warm_owner(accepting(&requests));
        let cancel=AtomicBool::new(false);
        let (wakes,waker)=counted();
        let mut waiting=Box::pin(token.covering(&cancel));
        assert!(waiting.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
        drop(waiting);
        cache.report(MemoryReport {ram_bytes:cache.grant().ram_bytes,demand_ram_bytes:900*MIB,..Default::default()});
        assert_eq!(wakes.get(),0,"a dropped wait is never woken");
        assert!(budget.0.state.lock().unwrap().reclaims.is_empty(),"a dropped wait leaves no reclaim request open");
        drop(token);
        assert_eq!(budget.snapshot().reserved_bytes,0);
    }
    #[test]
    fn a_working_limit_decrease_or_owner_teardown_wakes_its_working_waiter() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(GIB),..Default::default()});
        let work=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let other=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let _held=other.admit_working_through(640*MIB,None).unwrap();
        let wakes=Arc::new(AtomicU64::new(0));
        let wake:Arc<dyn Fn()+Send+Sync>={let wakes=wakes.clone();Arc::new(move||{wakes.fetch_add(1,Ordering::SeqCst);})};
        assert!(work.admit_working_through(256*MIB,Some(wake.clone())).is_none());
        assert_eq!(wakes.load(Ordering::SeqCst),0);
        budget.update_device(device,DeviceMemoryFacts {budget_bytes:Some(900*MIB),..Default::default()});
        assert_eq!(wakes.load(Ordering::SeqCst),1,"a lower working limit wakes the waiting admission");
        assert!(work.admit_working_through(128*MIB,Some(wake)).is_none());
        drop(work);
        assert_eq!(wakes.load(Ordering::SeqCst),2,"tearing down the owner wakes its waiting admission");
    }
    #[test]
    fn reservation_clones_resize_and_convert_to_one_physical_owner() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let token=budget.admit_import(700*MIB).unwrap();let retained=token.clone();assert!(token.active());
        assert!(!token.resize(2*GIB));assert_eq!(token.reserved_bytes(),700*MIB);
        assert!(token.resize(600*MIB));assert_eq!(retained.reserved_bytes(),600*MIB);
        let artwork=owner(&budget,MemoryClass::Pinned,None,0,0);
        token.commit(&artwork,MemoryReport {ram_bytes:600*MIB,pinned_ram_bytes:600*MIB,..Default::default()}).unwrap();
        assert_eq!(retained.reserved_bytes(),0);assert!(!retained.active());assert!(!retained.resize(MIB));
        assert_eq!(budget.snapshot().reserved_bytes,0);assert_eq!(budget.snapshot().ram_pinned_bytes,600*MIB);
        assert!(retained.commit(&artwork,MemoryReport::default()).is_err());
        assert_eq!(budget.snapshot().ram_pinned_bytes,600*MIB);
    }
    #[test]
    fn startup_budget_has_a_limit_before_any_sampler_tick() {
        let budget=MemoryBudget::with_facts(facts());
        assert_eq!(budget.ram_limit_bytes(),fraction(16*GIB,60,100));
        assert!(budget.admit_import(700*MIB).is_some());
        let facts=system_facts();
        if facts.process_limit_bytes != Some(0) { assert!(MemoryBudget::process().ram_limit_bytes()>0); }
    }
    #[test]
    fn driver_budget_and_heap_fallback_subtract_only_fixed_bytes() {
        assert_eq!(device_limit(DeviceMemoryFacts {budget_bytes:Some(1000),usage_bytes:Some(600),fixed_bytes:50,..Default::default()},400),600);
        assert_eq!(device_limit(DeviceMemoryFacts {heap_bytes:Some(1000),fixed_bytes:100,..Default::default()},0),400);
        assert_eq!(device_limit(DeviceMemoryFacts::default(),0),u64::MAX);
        let budget=MemoryBudget::new();let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(1000),..Default::default()});
        let first=owner(&budget,MemoryClass::Visible,Some(device),0,1000);assert_eq!(first.grant().gpu_bytes,800);
        budget.update_device(device,DeviceMemoryFacts {budget_bytes:Some(100),..Default::default()});assert_eq!(first.grant().gpu_bytes,80);
    }
    #[test]
    fn saturated_reports_and_unknown_gpu_do_not_overflow_or_drop_pins() {
        let budget=MemoryBudget::new();budget.update_ram(MemoryFacts {total_bytes:Some(u64::MAX),available_bytes:Some(u64::MAX),..Default::default()},0);
        let device=budget.register_device(DeviceMemoryFacts {unified:true,..Default::default()});
        let first=owner(&budget,MemoryClass::Pinned,Some(device),0,0);
        first.report(MemoryReport {ram_bytes:u64::MAX,gpu_bytes:u64::MAX,pinned_ram_bytes:u64::MAX,pinned_gpu_bytes:u64::MAX,..Default::default()});
        let second=owner(&budget,MemoryClass::Warm,None,u64::MAX,0);
        assert_eq!(first.grant().ram_bytes,u64::MAX);assert_eq!(first.grant().gpu_bytes,u64::MAX);assert_eq!(second.grant().ram_bytes,0);
        let snapshot=budget.snapshot();assert_eq!(snapshot.ram_physical_bytes,u64::MAX);assert_eq!(snapshot.ram_pinned_bytes,u64::MAX);
        assert_eq!(snapshot.devices[0].pinned_debt_bytes,u64::MAX.saturating_sub(snapshot.ram_limit_bytes));
    }
    #[test]
    fn unified_device_debt_remains_visible_when_the_ram_pool_fits() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(100*MIB),unified:true,..Default::default()});
        let owner=owner(&budget,MemoryClass::Pinned,Some(device),0,0);
        owner.report(MemoryReport {gpu_bytes:200*MIB,pinned_gpu_bytes:200*MIB,..Default::default()});
        let snapshot=budget.snapshot();assert_eq!(snapshot.ram_pinned_bytes,200*MIB);
        assert_eq!(snapshot.pinned_debt_bytes,120*MIB);assert_eq!(snapshot.devices[0].pinned_debt_bytes,120*MIB);
    }
    #[test]
    fn cached_grants_are_available_while_the_manager_is_locked() {
        let budget=MemoryBudget::new();budget.update_ram(facts(),0);let owner=owner(&budget,MemoryClass::Visible,None,GIB,0);
        let _held=budget.0.state.lock().unwrap();assert_eq!(owner.grant().ram_bytes,GIB);
        assert!(budget.ram_limit_bytes()>GIB);assert!(budget.import_headroom_bytes()>GIB);
        assert!(budget.import_headroom_bytes()<u64::MAX);
    }
    #[test]
    fn published_reports_never_take_the_budget_lock_and_flush_as_coherent_snapshots() {
        let budget=MemoryBudget::with_facts(facts());let owner=owner(&budget,MemoryClass::Visible,None,GIB,0);
        let report=MemoryReport {ram_bytes:100*MIB,gpu_bytes:200*MIB,pinned_ram_bytes:50*MIB,pinned_gpu_bytes:80*MIB,demand_ram_bytes:2*GIB,demand_gpu_bytes:3*GIB,optional_gpu_bytes:4*GIB};
        {let _held=budget.0.state.lock().unwrap();assert!(owner.publish(report));assert_eq!(owner.grant().ram_bytes,GIB);}
        budget.flush_reports();let row=budget.snapshot().rows[MemoryOwnerKind::Scene as usize][MemoryClass::Visible as usize];
        assert_eq!((row.ram_bytes,row.gpu_bytes,row.pinned_ram_bytes,row.pinned_gpu_bytes),(100*MIB,200*MIB,50*MIB,80*MIB));
        assert_eq!(owner.grant().ram_bytes,2*GIB);
        owner.0.pending.version.store(3,Ordering::Release);owner.0.pending.values[0].store(900*MIB,Ordering::Relaxed);
        assert!(!owner.publish(MemoryReport::default()));budget.flush_reports();assert_eq!(budget.snapshot().ram_physical_bytes,100*MIB);
        for (field,value) in owner.0.pending.values.iter().zip([300*MIB,600*MIB,150*MIB,240*MIB,GIB,2*GIB]) {field.store(value,Ordering::Relaxed);}
        owner.0.pending.version.store(4,Ordering::Release);budget.flush_reports();
        let row=budget.snapshot().rows[MemoryOwnerKind::Scene as usize][MemoryClass::Visible as usize];
        assert_eq!((row.ram_bytes,row.gpu_bytes,row.pinned_ram_bytes,row.pinned_gpu_bytes),(300*MIB,600*MIB,150*MIB,240*MIB));
        assert!(owner.publish(report));owner.report(MemoryReport::default());budget.flush_reports();assert_eq!(budget.snapshot().ram_physical_bytes,0);
    }
    #[test]
    fn merging_reservations_preserves_existing_charge_and_invalidates_other_aliases() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let first=budget.admit_import(600*MIB).unwrap();let second=budget.admit_import(400*MIB).unwrap();let alias=second.clone();
        first.merge(second).unwrap();assert_eq!(first.reserved_bytes(),1000*MIB);assert_eq!(budget.snapshot().reserved_bytes,1000*MIB);
        assert!(!alias.active());assert_eq!(alias.reserved_bytes(),0);drop(alias);assert_eq!(budget.snapshot().reserved_bytes,1000*MIB);
        first.merge(first.clone()).unwrap();assert_eq!(budget.snapshot().reserved_bytes,1000*MIB);drop(first);assert_eq!(budget.snapshot().reserved_bytes,0);
    }
    #[test]
    fn operation_admission_and_resize_apply_pending_pins_before_checking_headroom() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let owner=owner(&budget,MemoryClass::Pinned,None,0,0);let token=budget.admit_import(100*MIB).unwrap();
        assert!(owner.publish(MemoryReport {ram_bytes:800*MIB,pinned_ram_bytes:800*MIB,..Default::default()}));
        assert!(budget.admit_import(200*MIB).is_none());assert!(!token.resize(300*MIB));assert_eq!(token.reserved_bytes(),100*MIB);
        assert_eq!(budget.snapshot().ram_pinned_bytes,900*MIB);
    }
    #[test]
    fn zero_byte_operation_reservation_stays_active_until_conversion() {
        let budget=MemoryBudget::new();let token=budget.admit_import(0).unwrap();assert!(token.active());assert_eq!(token.reserved_bytes(),0);
        let owner=owner(&budget,MemoryClass::Pinned,None,0,0);let clone=token.clone();token.commit(&owner,MemoryReport::default()).unwrap();assert!(!clone.active());
    }
    #[test]
    fn internal_override_survives_fresh_sampler_facts() {
        let budget=MemoryBudget::new();budget.set_ram_override(Some(600*MIB));budget.update_ram(facts(),0);
        assert_eq!(budget.snapshot().ram_limit_bytes,600*MIB);
        budget.update_ram(facts(),1000);assert_eq!(budget.snapshot().ram_limit_bytes,600*MIB);
    }
    #[test]
    fn an_unchanged_report_does_not_rebalance_the_ledger() {
        let budget=MemoryBudget::with_facts(facts());
        let device=budget.register_device(device(false));
        let report=MemoryReport {gpu_bytes:64*MIB,pinned_gpu_bytes:32*MIB,demand_gpu_bytes:128*MIB,..Default::default()};
        let owner=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        owner.report(report);
        let rebalances=||REBALANCES.with(std::cell::Cell::get);
        let before=rebalances();
        owner.report(report);
        assert_eq!(rebalances(),before,"an unchanged report keeps the balanced grants");
        owner.report(MemoryReport {pinned_gpu_bytes:48*MIB,..report});
        assert_eq!(rebalances(),before+1,"a changed report rebalances once");
    }
    struct Held { handles: Vec<MemoryReservation>, owner: Option<usize>, bytes: u64 }
    fn pick(held:&[Held],import:Option<bool>,roll:u64)->Option<usize> {
        let matching:Vec<_>=held.iter().enumerate().filter(|(_,entry)|import.is_none_or(|import|entry.owner.is_none()==import)).map(|(at,_)|at).collect();
        (!matching.is_empty()).then(||matching[roll as usize%matching.len()])
    }
    #[test]
    fn the_ledger_sums_equal_the_live_reservations_after_every_kind_of_step() {
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(4*GIB),..facts()});
        let gpu=budget.register_device(device(false));
        let register=|on|(Some(budget.register_owner(MemoryOwnerKind::Scene,MemoryClass::Visible,on)),on);
        let mut owners:Vec<(Option<MemoryOwner>,Option<MemoryDevice>)>=[Some(gpu),Some(gpu),None].map(register).into();
        let (mut held,mut pins,mut unified,mut seen,mut rng)=(Vec::<Held>::new(),vec![0u64;owners.len()],false,BTreeSet::new(),0x9E3779B97F4A7C15);
        for step in 0..3000 {
            let mut below=|bound:u64|xorshift(&mut rng)%bound;
            let live:Vec<_>=owners.iter().enumerate().filter(|(_,owner)|owner.0.is_some()).map(|(index,_)|index).collect();
            let index=live[below(live.len() as u64) as usize];
            let (owner,on)=(owners[index].0.as_ref().unwrap(),owners[index].1);
            match below(24) {
                0..=9 => {
                    let bytes=below(GIB);
                    let reservation=owner.admit_working_through(bytes,None);
                    seen.insert(if reservation.is_none() {"refused admission"} else {"admission through a total"});
                    held.extend(reservation.map(|reservation|Held {handles:vec![reservation],owner:Some(index),bytes}));
                }
                10..=11 => {
                    let bytes=below(512*MIB);
                    held.extend(budget.admit_import(bytes).map(|reservation|Held {handles:vec![reservation],owner:None,bytes}));
                }
                12..=13 => if on.is_some() {
                    pins[index]=below(512*MIB);
                    owner.report(MemoryReport {gpu_bytes:pins[index],pinned_gpu_bytes:pins[index],..Default::default()});
                    if held.iter().any(|entry|entry.owner==Some(index) && entry.bytes>pins[index]) {seen.insert("pins reported under a reservation");}
                }
                14..=15 => if let Some(at)=pick(&held,None,below(u64::MAX)) && let destination=held[at].owner.unwrap_or(index) && let Some(owner)=&owners[destination].0 {
                    held.swap_remove(at).handles.pop().unwrap().commit(owner,MemoryReport::default()).unwrap();
                    pins[destination]=0;
                    seen.insert("commit");
                }
                16..=17 => if let Some(entry)=pick(&held,None,below(u64::MAX)).map(|at|&mut held[at]) {
                    entry.handles.push(entry.handles[0].clone());
                    seen.insert("clone");
                }
                18..=20 => if let Some(at)=pick(&held,None,below(u64::MAX)) {
                    held[at].handles.pop();
                    if held[at].handles.is_empty() {held.swap_remove(at);seen.insert("last handle dropped");}
                }
                21 => if let Some(entry)=pick(&held,Some(true),below(u64::MAX)).map(|at|&mut held[at]) {
                    let bytes=below(512*MIB);
                    if entry.handles[0].resize(bytes) {entry.bytes=bytes;seen.insert("import resize");}
                }
                22 => if let Some(other)=pick(&held,Some(true),below(u64::MAX)).map(|at|held.swap_remove(at)) {
                    match pick(&held,Some(true),below(u64::MAX)) {
                        Some(at) => {
                            held[at].handles[0].merge(other.handles[0].clone()).unwrap();
                            held[at].bytes+=other.bytes;
                            seen.insert("import merge");
                        }
                        None => held.push(other),
                    }
                }
                _ => if below(2)==0 {
                    if held.iter().any(|entry|entry.owner==Some(index)) {seen.insert("owner dropped while its work is reserved");}
                    owners[index].0=None;
                    owners.push(register(on));pins.push(0);
                } else {
                    unified = !unified;
                    budget.update_device(gpu,device(unified));
                    seen.insert("unified flipped");
                }
            }
            let snapshot=budget.snapshot();
            let (mut working,mut imports)=(vec![0u64;owners.len()],0);
            for entry in &held {
                assert_eq!(entry.handles[0].reserved_bytes(),entry.bytes,"step {step}");
                let Some(owner)=entry.owner else {imports+=entry.bytes;continue;};
                working[owner]=working[owner].max(entry.bytes.saturating_sub(pins[owner]));
            }
            let reserved=working.iter().sum::<u64>();
            assert_eq!(snapshot.reserved_bytes,imports+reserved,"step {step}");
            for ((owner,_),working) in owners.iter().zip(working) {
                if let Some(owner)=owner {assert_eq!(owner.working(),working,"step {step}");}
            }
            let shared=if unified {reserved}else {0};
            let pinned=snapshot.rows[MemoryOwnerKind::Scene as usize][MemoryClass::Visible as usize].pinned_ram_bytes
                +if unified {snapshot.devices[0].pinned_bytes}else {0};
            assert_eq!(snapshot.ram_pinned_bytes,pinned+imports,"step {step}");
            assert_eq!(budget.import_headroom_bytes(),snapshot.ram_limit_bytes.saturating_sub(pinned+imports+shared),"step {step}");
        }
        for kind in ["admission through a total","refused admission","pins reported under a reservation","commit","clone","last handle dropped",
            "import resize","import merge","owner dropped while its work is reserved","unified flipped"] {
            assert!(seen.contains(kind),"the sequence never reached: {kind}");
        }
    }
    #[test]
    fn one_page_admissions_stay_fast_however_many_reservations_are_held() {
        const PAGE:u64=256*1024;
        const PAGES:u64=40_000;
        let budget=MemoryBudget::with_facts(MemoryFacts {override_bytes:Some(GIB),..facts()});
        let device=budget.register_device(DeviceMemoryFacts {budget_bytes:Some(2*PAGES*PAGE),..Default::default()});
        let display=owner(&budget,MemoryClass::Visible,Some(device),0,0);
        let started=Instant::now();
        let pages:Vec<_>=(1..=PAGES).map(|page|display.admit_working_through(page*PAGE,None).unwrap()).collect();
        assert_eq!(display.working(),PAGES*PAGE);
        drop(pages);
        let elapsed=started.elapsed();
        assert!(elapsed.as_secs()<10,"admitting and releasing {PAGES} pages took {elapsed:?}");
    }
    #[test]
    fn a_required_claim_releases_a_braked_limit_after_a_dip_while_optional_classes_and_pressure_keep_their_rules() {
        let p43s = |avail: u64, free_commit: u64, pressure: bool| MemoryFacts {
            total_bytes: Some(7939 * MIB), available_bytes: Some(avail),
            process_limit_bytes: Some(9250 * MIB + free_commit), process_used_bytes: Some(9250 * MIB),
            pressure, ..Default::default()
        };
        let braked = |dip_avail: u64, pinned_mib: u64| {
            let budget = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB, false));
            let held = owner(&budget, MemoryClass::Pinned, None, 0, 0);
            held.report(MemoryReport { ram_bytes: pinned_mib * MIB, pinned_ram_bytes: pinned_mib * MIB, ..Default::default() });
            budget.update_ram(p43s(dip_avail, 253 * MIB, false), 11_341);
            budget.update_ram(p43s(2750 * MIB, 1350 * MIB, false), 14_614);
            (budget, held)
        };

        let budget = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB, false));
        let gpu = budget.register_device(DeviceMemoryFacts { budget_bytes: Some(3969 * MIB), unified: true, ..Default::default() });
        let scene = owner(&budget, MemoryClass::Visible, Some(gpu), 0, 0);
        let raster = budget.register_owner(MemoryOwnerKind::RasterPool, MemoryClass::Visible, Some(gpu));
        let warm = owner(&budget, MemoryClass::Warm, None, 2 * GIB, 0);
        scene.report(MemoryReport { gpu_bytes: 475 * MIB, pinned_gpu_bytes: 475 * MIB, demand_gpu_bytes: 475 * MIB, ..Default::default() });
        raster.report(MemoryReport { gpu_bytes: 115 * MIB, pinned_gpu_bytes: 115 * MIB, demand_gpu_bytes: 115 * MIB, ..Default::default() });
        budget.update_ram(p43s(2750 * MIB, 253 * MIB, false), 11_341);
        raster.report(MemoryReport { gpu_bytes: 128 * MIB, pinned_gpu_bytes: 128 * MIB, demand_gpu_bytes: 128 * MIB, ..Default::default() });
        budget.update_ram(p43s(2750 * MIB, 1350 * MIB, false), 14_614);
        assert_eq!((budget.ram_limit_bytes(), warm.grant().ram_bytes), (843 * MIB, 240 * MIB));
        assert!(raster.admit_working_through(128 * MIB + 259 * MIB, None).is_none());
        let seen = budget.release_required_brake(None).expect("rule 1 raises braked limit");
        assert!(!budget.wait_ram_update(seen, None));
        assert_eq!(budget.ram_limit_bytes(), 1953 * MIB);
        assert!(raster.admit_working_through(128 * MIB + 259 * MIB, None).is_some());

        let (optional, _pinned) = braked(2750 * MIB, 590);
        let opt_warm = owner(&optional, MemoryClass::Warm, None, 2 * GIB, 0);
        assert_eq!(optional.ram_limit_bytes(), 843 * MIB);
        optional.update_ram(p43s(2750 * MIB, 1350 * MIB, false), 16_341);
        assert_eq!(optional.ram_limit_bytes(), 843 * MIB + (843 * MIB) / 10);
        assert_eq!(opt_warm.grant().ram_bytes, optional.ram_limit_bytes() - 590 * MIB);

        let (dip, _pinned) = braked(900 * MIB, 590);
        let seen0 = dip.release_required_brake(None).expect("latest recovery raises braked limit immediately");
        assert!(!dip.wait_ram_update(seen0, None));
        assert_eq!(dip.ram_limit_bytes(), 1940 * MIB);

        let active_dip = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB, false));
        let _active_pinned = owner(&active_dip, MemoryClass::Pinned, None, 0, 0);
        _active_pinned.report(MemoryReport { ram_bytes: 590 * MIB, pinned_ram_bytes: 590 * MIB, ..Default::default() });
        active_dip.update_ram(p43s(900 * MIB, 0, false), 11_341);
        active_dip.update_ram(p43s(900 * MIB, 1350 * MIB, false), 14_614);
        let seen0 = active_dip.release_required_brake(None).expect("active dip waits for recovery");
        let until = seen0 + 3;
        let wakes = Arc::new(AtomicU64::new(0));
        let wake: Arc<dyn Fn() + Send + Sync> = { let w = wakes.clone(); Arc::new(move || { w.fetch_add(1, Ordering::SeqCst); }) };
        assert!(active_dip.wait_ram_update(seen0, Some(&wake)));
        assert_eq!(active_dip.ram_limit_bytes(), 590 * MIB);
        active_dip.update_ram(p43s(2750 * MIB, 1350 * MIB, false), 15_614);
        assert_eq!((wakes.load(Ordering::SeqCst), active_dip.wait_ram_update(seen0, Some(&wake))), (1, false));
        let seen1 = active_dip.release_required_brake(Some(until)).expect("recovered reading raises immediately");
        assert!(!active_dip.wait_ram_update(seen1, None));
        assert_eq!(active_dip.ram_limit_bytes(), 1940 * MIB);

        let osc = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB, false));
        let _osc_pinned = owner(&osc, MemoryClass::Pinned, None, 0, 0);
        _osc_pinned.report(MemoryReport { ram_bytes: 590 * MIB, pinned_ram_bytes: 590 * MIB, ..Default::default() });
        osc.update_ram(p43s(900 * MIB, 0, false), 11_341);
        osc.update_ram(p43s(900 * MIB, 1350 * MIB, false), 14_614);
        let osc_until = osc.release_required_brake(None).unwrap() + 3;
        for (i, avail) in [900 * MIB, 900 * MIB, 900 * MIB].into_iter().enumerate() {
            osc.update_ram(p43s(avail, 1350 * MIB, false), 15_000 + i as u64 * 1000);
            assert!(osc.release_required_brake(Some(osc_until)).is_none());
        }

        let steady_low = MemoryBudget::with_facts(p43s(1100 * MIB, 1557 * MIB, false));
        let sl_pinned = owner(&steady_low, MemoryClass::Pinned, None, 0, 0);
        sl_pinned.report(MemoryReport { ram_bytes: 900 * MIB, pinned_ram_bytes: 900 * MIB, ..Default::default() });
        steady_low.update_ram(p43s(1100 * MIB, 0, false), 15_000);
        steady_low.update_ram(p43s(1100 * MIB, 1557 * MIB, false), 16_000);
        assert_eq!(steady_low.ram_limit_bytes(), 384 * MIB);
        assert!(steady_low.release_required_brake(None).is_some(), "a stroke may use what is free above the reserve");
        assert_eq!((steady_low.ram_limit_bytes(), steady_low.release_required_brake(None)), (976 * MIB, None));

        let second = MemoryBudget::with_facts(p43s(1387 * MIB, 1000 * MIB, false));
        let painted = owner(&second, MemoryClass::Pinned, None, 0, 0);
        let caches = owner(&second, MemoryClass::Warm, None, 2 * GIB, 0);
        painted.report(MemoryReport { ram_bytes: 476 * MIB, pinned_ram_bytes: 476 * MIB, ..Default::default() });
        for (i, avail) in [1369 * MIB, 1367 * MIB].into_iter().enumerate() { second.update_ram(p43s(avail, 985 * MIB, false), 12_000 + i as u64 * 1000); }
        assert!(second.ram_limit_bytes() <= 583 * MIB, "caches keep their distance from the reserve");
        assert!(second.release_required_brake(None).is_some());
        assert_eq!(second.ram_limit_bytes(), (476 + 1367 - 1024) * MIB);
        assert_eq!(second.release_required_brake(None), None);
        second.update_ram(p43s(1367 * MIB, 985 * MIB, false), 14_000);
        assert_eq!((second.ram_limit_bytes(), caches.grant().ram_bytes), (565 * MIB, (565 - 476) * MIB));

        let (pressured, _pinned) = braked(2750 * MIB, 590);
        pressured.update_ram(p43s(3340 * MIB, 1557 * MIB, true), 15_000);
        assert_eq!(pressured.release_required_brake(None), None);

        let (sustained, _pinned) = braked(900 * MIB, 900);
        for t in [15_000, 16_000, 17_000] { sustained.update_ram(p43s(900 * MIB, 1557 * MIB, false), t); }
        assert_eq!(sustained.release_required_brake(None), None);

        let oom = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB, false));
        let _oom_pinned = owner(&oom, MemoryClass::Pinned, None, 0, 0);
        _oom_pinned.report(MemoryReport { ram_bytes: 590 * MIB, pinned_ram_bytes: 590 * MIB, ..Default::default() });
        oom.update_ram(p43s(900 * MIB, 0, false), 11_341);
        oom.update_ram(p43s(900 * MIB, 1350 * MIB, false), 14_614);
        let oom_seen = oom.release_required_brake(None).unwrap();
        let oom_wakes = Arc::new(AtomicU64::new(0));
        let oom_wake: Arc<dyn Fn() + Send + Sync> = { let w = oom_wakes.clone(); Arc::new(move || { w.fetch_add(1, Ordering::SeqCst); }) };
        assert!(oom.wait_ram_update(oom_seen, Some(&oom_wake)));
        oom.out_of_memory();
        assert_eq!((oom_wakes.load(Ordering::SeqCst), oom.release_required_brake(Some(oom_seen + 3))), (1, None));

        let no_avail = MemoryBudget::with_facts(MemoryFacts { host_default_bytes: Some(2 * GIB), ..Default::default() });
        no_avail.out_of_memory();
        no_avail.update_ram(MemoryFacts { host_default_bytes: Some(2 * GIB), ..Default::default() }, 60_000);
        assert_eq!(no_avail.release_required_brake(None), None);
    }
    #[test]
    fn a_pre_release_dip_does_not_block_ram_required_after_two_recovered_readings() {
        let p43s = |avail: u64, free_commit: u64| MemoryFacts {
            total_bytes: Some(7939 * MIB), available_bytes: Some(avail),
            process_limit_bytes: Some(9250 * MIB + free_commit), process_used_bytes: Some(9250 * MIB),
            ..Default::default()
        };
        let budget = MemoryBudget::with_facts(p43s(3340 * MIB, 1557 * MIB));
        let held = owner(&budget, MemoryClass::Pinned, None, 0, 0);
        held.report(MemoryReport { ram_bytes: 590 * MIB, pinned_ram_bytes: 590 * MIB, ..Default::default() });
        budget.update_ram(p43s(900 * MIB, 0), 10_000);
        budget.update_ram(p43s(2750 * MIB, 1350 * MIB), 11_000);
        budget.update_ram(p43s(2750 * MIB, 1350 * MIB), 12_000);
        assert!(budget.ram_limit_bytes() < 650 * MIB);
        assert!(budget.raise_required_limit().is_some());
        assert_eq!(budget.ram_limit_bytes(), 1940 * MIB);
    }
}

#[cfg(test)]
mod unified_unknown_tests {
    use super::*;
    #[test]
    fn browser_gpu_without_driver_facts_shares_the_ram_limit() {
        let budget = MemoryBudget::with_facts(MemoryFacts {host_default_bytes: Some(512 * MIB), ..Default::default()});
        let device = budget.register_device(DeviceMemoryFacts {unified:true, ..Default::default()});
        let owner = budget.register_owner(MemoryOwnerKind::Scene, MemoryClass::Visible, Some(device));
        owner.report(MemoryReport {demand_gpu_bytes: 1024 * MIB, ..Default::default()});
        assert_eq!(owner.grant().gpu_bytes, 512 * MIB);
        assert_eq!(budget.snapshot().devices[0].limit_bytes, 512 * MIB);
        owner.report(MemoryReport {demand_ram_bytes: 1024 * MIB, demand_gpu_bytes: 1024 * MIB, ..Default::default()});
        assert_eq!(owner.grant().gpu_bytes + owner.grant().ram_bytes, 512 * MIB);
    }
}
