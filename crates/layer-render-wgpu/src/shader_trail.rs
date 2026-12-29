use layer_core::run_log::{self, Note, RunLog, codes};
use std::{collections::VecDeque, sync::{Arc, Mutex, atomic::{AtomicU64, Ordering::Relaxed}}, time::{Duration, Instant}};

const PATIENCE: Duration = Duration::from_secs(1);
const BATCHES: usize = 16;

pub(crate) struct Build { log: &'static RunLog, name: Arc<str>, noted: bool, started: Instant }
impl Build {
    pub fn begin(name: &str) -> Option<Self> {
        let log = run_log::running()?;
        let noted = log.follows_shaders();
        if noted { log.note_before(&[Note::BuildingShader(name)]); }
        Some(Self { log, name: name.into(), noted, started: Instant::now() })
    }
    pub fn end(self, failure: Option<&str>) -> Named {
        match failure {
            Some(message) => self.log.note(Note::RefusedShader(&self.name, &codes(message))),
            None if self.noted => self.log.note(Note::BuiltShader(&self.name, self.started.elapsed())),
            None => {}
        }
        Named { name: self.name, batch: AtomicU64::new(0) }
    }
}

pub(crate) struct Named { name: Arc<str>, batch: AtomicU64 }
impl Named {
    pub fn used(&self) {
        if self.batch.load(Relaxed) == TRAIL.batch.load(Relaxed) { return; }
        if TRAIL.used(self) && let Some(log) = run_log::running().filter(|log| log.follows_shaders()) {
            log.note(Note::FirstUse(&self.name));
        }
    }
}

struct Batches<I> { using: Vec<Arc<str>>, sent: VecDeque<(I, Vec<Arc<str>>)> }
struct Trail<I> { batch: AtomicU64, batches: Mutex<Batches<I>> }
static TRAIL: Trail<wgpu::SubmissionIndex> = Trail::new();

impl<I: PartialOrd> Trail<I> {
    const fn new() -> Self {
        Self { batch: AtomicU64::new(1), batches: Mutex::new(Batches { using: Vec::new(), sent: VecDeque::new() }) }
    }
    fn used(&self, shader: &Named) -> bool {
        let mut batches = self.batches.lock().unwrap();
        batches.using.push(shader.name.clone());
        shader.batch.swap(self.batch.load(Relaxed), Relaxed) == 0
    }
    fn sent(&self, index: I) {
        let mut batches = self.batches.lock().unwrap();
        self.batch.fetch_add(1, Relaxed);
        let names = std::mem::take(&mut batches.using);
        if batches.sent.len() == BATCHES { batches.sent.pop_front(); }
        batches.sent.push_back((index, names));
    }
    fn finished(&self, index: &I) {
        self.batches.lock().unwrap().sent.retain(|(sent, _)| sent > index);
    }
    fn unfinished(&self) -> Vec<Arc<str>> {
        let mut names = Vec::new();
        for name in self.batches.lock().unwrap().sent.iter().flat_map(|(_, names)| names) {
            if !names.contains(name) { names.push(name.clone()); }
        }
        names
    }
}

pub(crate) fn sent(index: &wgpu::SubmissionIndex) {
    if run_log::running().is_some() { TRAIL.sent(index.clone()); }
}

pub(crate) fn wait(index: Option<wgpu::SubmissionIndex>, mut poll: impl FnMut(wgpu::PollType) -> Result<wgpu::PollStatus, wgpu::PollError>,
    lost: impl FnOnce() -> Option<String>) -> Result<wgpu::PollStatus, wgpu::PollError> {
    let mut wait = |timeout| poll(wgpu::PollType::Wait { submission_index: index.clone(), timeout });
    let Some(log) = run_log::running() else { return wait(None); };
    let started = Instant::now();
    let mut status = wait(Some(PATIENCE));
    let busy = matches!(status, Err(wgpu::PollError::Timeout));
    if busy {
        let unfinished = TRAIL.unfinished();
        let mut notes = vec![Note::CardBusy(started.elapsed())];
        notes.extend(unfinished.iter().map(|name| Note::UnfinishedShader(name)));
        log.note_before(&notes);
        status = wait(None);
        log.note(Note::CardFinished(started.elapsed()));
    }
    if (busy || status.is_err()) && let Some(codes) = lost() { log.note(Note::CardLost(&codes)); }
    if let Some(index) = &index { TRAIL.finished(index); }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Named { Named { name: name.into(), batch: AtomicU64::new(0) } }

    #[test]
    fn a_stuck_card_names_the_shaders_of_every_batch_it_has_not_finished() {
        let trail = Trail::new();
        let (reduce, view, wash) = (named("display mip reduction"), named("viewport presentation"), named("watercolor wash"));
        assert!(trail.used(&reduce), "its first use is told apart");
        trail.used(&view);
        trail.sent(1);
        assert!(!trail.used(&view));
        trail.sent(2);
        trail.used(&wash);
        let names = |trail: &Trail<i32>| trail.unfinished().iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&trail), ["display mip reduction", "viewport presentation"], "a batch still being recorded is not on the card");
        trail.finished(&1);
        assert_eq!(names(&trail), ["viewport presentation"]);
        trail.sent(3);
        trail.finished(&3);
        assert_eq!(names(&trail), [""; 0]);
    }

    #[test]
    fn batches_nothing_reports_finished_do_not_pile_up() {
        let trail = Trail::new();
        for index in 0..BATCHES * 4 { trail.sent(index); }
        assert_eq!(trail.batches.lock().unwrap().sent.len(), BATCHES);
    }
}
