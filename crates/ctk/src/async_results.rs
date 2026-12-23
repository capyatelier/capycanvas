#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
struct ResultCell {
    revision: AtomicU64,
    scope: AtomicU64,
}

impl ResultCell {
    fn observe(self: &Arc<Self>) {
        SCOPE.with_borrow_mut(|scope| if let Some(scope) = scope.as_mut() { scope.record(self) });
    }

    fn change(self: &Arc<Self>) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if !self.abandoned() { INVALIDATED.set(true); }
    }

    fn abandoned(self: &Arc<Self>) -> bool { Arc::strong_count(self) == 1 }
}

pub(crate) struct ResultRead {
    cell: Arc<ResultCell>,
    seen: u64,
}

impl ResultRead {
    pub(crate) fn unchanged(&self) -> bool { self.cell.revision.load(Ordering::Acquire) == self.seen }
}

struct Scope {
    id: u64,
    reads: Vec<ResultRead>,
}

impl Scope {
    fn record(&mut self, cell: &Arc<ResultCell>) {
        if cell.scope.swap(self.id, Ordering::AcqRel) != self.id {
            self.reads.push(ResultRead { cell: cell.clone(), seen: cell.revision.load(Ordering::Acquire) });
        }
    }
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
    static NEXT_SCOPE: Cell<u64> = const { Cell::new(0) };
    static INVALIDATED: Cell<bool> = const { Cell::new(false) };
}

struct RestoreScope(Option<Option<Scope>>);

impl Drop for RestoreScope {
    fn drop(&mut self) {
        if let Some(outer) = self.0.take() { SCOPE.with_borrow_mut(|scope| *scope = outer); }
    }
}

pub(crate) fn recording_reads(mut reads: Vec<ResultRead>, build: impl FnOnce()) -> Vec<ResultRead> {
    reads.clear();
    let id = NEXT_SCOPE.get().wrapping_add(1).max(1);
    NEXT_SCOPE.set(id);
    let restore = RestoreScope(Some(SCOPE.with_borrow_mut(|scope| scope.replace(Scope { id, reads }))));
    build();
    let reads = SCOPE.with_borrow_mut(Option::take).map_or_else(Vec::new, |scope| scope.reads);
    drop(restore);
    forward(&reads);
    reads
}

pub(crate) fn forward(reads: &[ResultRead]) {
    SCOPE.with_borrow_mut(|scope| if let Some(scope) = scope.as_mut() {
        for read in reads { scope.record(&read.cell); }
    });
}

pub fn take_invalidation() -> bool { INVALIDATED.replace(false) }

pub struct AsyncResult<V> {
    value: Option<V>,
    cell: Arc<ResultCell>,
}

impl<V> Default for AsyncResult<V> {
    fn default() -> Self { Self { value: None, cell: Arc::default() } }
}

impl<V: PartialEq> AsyncResult<V> {
    pub fn get(&self) -> Option<&V> {
        self.cell.observe();
        self.value.as_ref()
    }

    pub fn peek(&self) -> Option<&V> { self.value.as_ref() }

    pub fn set(&mut self, value: Option<V>) -> bool {
        let changed = self.value != value;
        if changed {
            self.value = value;
            self.cell.change();
        }
        changed
    }
}

impl<V> Drop for AsyncResult<V> {
    fn drop(&mut self) { self.cell.change(); }
}

const MIN_SWEEP: usize = 64;

pub struct AsyncResults<K, V> {
    values: HashMap<K, V>,
    cells: RefCell<HashMap<K, Arc<ResultCell>>>,
    sweep_at: Cell<usize>,
}

impl<K, V> Default for AsyncResults<K, V> {
    fn default() -> Self { Self { values: HashMap::new(), cells: RefCell::default(), sweep_at: Cell::new(MIN_SWEEP) } }
}

impl<K: Eq + Hash + Clone, V: PartialEq> AsyncResults<K, V> {
    pub fn get(&self, key: &K) -> Option<&V> {
        let mut cells = self.cells.borrow_mut();
        match cells.get(key) {
            Some(cell) => cell.observe(),
            None => {
                if cells.len() >= self.sweep_at.get() {
                    cells.retain(|_, cell| !cell.abandoned());
                    self.sweep_at.set((cells.len() * 2).max(MIN_SWEEP));
                }
                cells.entry(key.clone()).or_default().observe();
            }
        }
        self.values.get(key)
    }

    pub fn peek(&self, key: &K) -> Option<&V> { self.values.get(key) }

    pub fn insert(&mut self, key: K, value: V) -> bool {
        let changed = self.values.get(&key) != Some(&value);
        if changed {
            self.changed(&key);
            self.values.insert(key, value);
        }
        changed
    }

    pub fn remove(&mut self, key: &K) -> bool {
        let changed = self.values.remove(key).is_some();
        if changed { self.changed(key); }
        changed
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) -> bool {
        let cells = self.cells.get_mut();
        let before = self.values.len();
        self.values.retain(|key, value| {
            let kept = keep(key, value);
            if !kept && let Some(cell) = cells.get(key) { cell.change(); }
            kept
        });
        cells.retain(|_, cell| !cell.abandoned());
        self.values.len() != before
    }

    fn changed(&mut self, key: &K) {
        let cells = self.cells.get_mut();
        if let Some(cell) = cells.get(key) {
            cell.change();
            if cell.abandoned() { cells.remove(key); }
        }
    }
}

impl<K, V> Drop for AsyncResults<K, V> {
    fn drop(&mut self) {
        for cell in self.cells.get_mut().values() { cell.change(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miss_records_of_abandoned_readers_are_reclaimed_without_writes() {
        let store = AsyncResults::<u64, u64>::default();
        let mut mounted = recording_reads(Vec::new(), || { let _ = store.get(&u64::MAX); });
        let mut folder = Vec::new();
        for visit in 0..50u64 {
            folder = recording_reads(folder, || for key in visit * 100..visit * 100 + 100 { let _ = store.get(&key); });
            assert!(store.cells.borrow().len() <= 2 * 101 + MIN_SWEEP, "visit {visit}: {} cells", store.cells.borrow().len());
        }
        drop(folder);
        let mut store = store;
        let _ = take_invalidation();
        store.insert(3, 9);
        assert!(!take_invalidation(), "an abandoned miss asks for no frame");
        store.insert(u64::MAX, 9);
        assert!(take_invalidation(), "a still-mounted miss is still tracked");
        mounted = recording_reads(mounted, || {});
        assert!(mounted.is_empty());
        store.remove(&u64::MAX);
        assert!(!take_invalidation(), "an unmounted reader no longer asks for frames");
    }
}
