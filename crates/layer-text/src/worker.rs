use crate::api::{ComposeInput, Composer, FontSource, Outcome, Work, WorkBudget};
use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextJobId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    TextEdit,
    ResizeDrag,
    StyleChange,
}

#[derive(Clone)]
pub struct PendingJob {
    pub item_id: TextJobId,
    pub revision: u64,
    pub kind: RequestKind,
    pub input: ComposeInput,
    pub cancel: Arc<AtomicBool>,
}

pub struct CompletedJob {
    pub item_id: TextJobId,
    pub revision: u64,
    pub outcome: Outcome,
}

pub struct WorkerSession {
    composer: Composer,
    latest_revision: HashMap<TextJobId, u64>,
    active_cancels: HashMap<TextJobId, Arc<AtomicBool>>,
    queue: VecDeque<PendingJob>,
    budget: WorkBudget,
}

impl Default for WorkerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerSession {
    pub fn new() -> Self {
        Self {
            composer: Composer::new(),
            latest_revision: HashMap::new(),
            active_cancels: HashMap::new(),
            queue: VecDeque::new(),
            budget: WorkBudget::default(),
        }
    }

    pub fn with_budget(mut self, budget: WorkBudget) -> Self {
        self.budget = budget;
        self
    }

    pub fn submit(
        &mut self,
        item_id: TextJobId,
        kind: RequestKind,
        input: ComposeInput,
    ) -> Arc<AtomicBool> {
        let rev = input.revision;
        if let Some(prev_cancel) = self.active_cancels.get(&item_id) {
            prev_cancel.store(true, Ordering::Relaxed);
        }
        self.latest_revision.insert(item_id, rev);
        if kind == RequestKind::ResizeDrag {
            self.queue
                .retain(|j| !(j.item_id == item_id && j.kind == RequestKind::ResizeDrag));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_cancels.insert(item_id, Arc::clone(&cancel));
        self.queue.push_back(PendingJob {
            item_id,
            revision: rev,
            kind,
            input,
            cancel: Arc::clone(&cancel),
        });
        cancel
    }

    pub fn cancel_item(&mut self, item_id: TextJobId) {
        if let Some(c) = self.active_cancels.remove(&item_id) {
            c.store(true, Ordering::Relaxed);
        }
        self.queue.retain(|j| j.item_id != item_id);
    }

    pub fn pending_count(&self) -> usize {
        self.queue.len()
    }

    pub fn step(&mut self, fonts: &dyn FontSource) -> Option<CompletedJob> {
        while let Some(job) = self.queue.pop_front() {
            if job.cancel.load(Ordering::Relaxed) {
                continue;
            }
            if self
                .latest_revision
                .get(&job.item_id)
                .is_some_and(|&latest| latest > job.revision)
            {
                continue;
            }
            let mut work = Work {
                budget: self.budget,
                cancel: Some(&job.cancel),
                ..Work::default()
            };
            let outcome = self.composer.compose(&job.input, fonts, &mut work);
            if job.cancel.load(Ordering::Relaxed)
                || self
                    .latest_revision
                    .get(&job.item_id)
                    .is_some_and(|&latest| latest > job.revision)
            {
                return Some(CompletedJob {
                    item_id: job.item_id,
                    revision: job.revision,
                    outcome: Outcome::Cancelled,
                });
            }
            return Some(CompletedJob {
                item_id: job.item_id,
                revision: job.revision,
                outcome,
            });
        }
        None
    }

    pub fn drain(&mut self, fonts: &dyn FontSource) -> Vec<CompletedJob> {
        let mut results = Vec::new();
        while let Some(done) = self.step(fonts) {
            results.push(done);
        }
        results
    }

    pub fn clear_caches(&mut self) {
        self.composer.clear_caches();
    }
}
