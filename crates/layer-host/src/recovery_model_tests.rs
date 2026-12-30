use super::{ClaimedWindow, CopyOps, ListCheck, Pending, RecoveryWindow, RestoredCopy, SweepTarget, WindowHost};
use layer_core::package::session_store::{HeadMark, SessionStore, SweepClaim, holds_checkpoint_io};
use layer_core::package::storage_budget::{StorageBudget, StorageFacts};
use layer_core::package::store_io::{DirectoryEntry, FileAccess, FileFuture, FileTransport, Removal, StoreFile};
use layer_core::tile_io::{RangeReader, ReadCache, ReadCompletion};
use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
use layer_core::{Document, DocumentNames, Edit, Editor, PortableId, ProjectLimits};
use layer_ui::session_recovery::{RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing, SessionManifest};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

const MAX_WINDOWS: usize = 2;
const MAX_DRAWINGS: usize = 2;
const MAX_EDITS: u8 = 2;
const MAX_FAILURES: u8 = 1;
const MAX_RESTARTS: u8 = 2;
const MAX_TICKETS: u8 = 4;
const MAX_INTERLEAVES: u8 = 1;
const MAX_DEPTH: u8 = 6;
const ORPHAN_DEPTH: u8 = 3;

fn run_sync<F: Future>(fut: F) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
            return out;
        }
    }
}

const WIN_KEYS: [&str; MAX_WINDOWS] = ["w0", "w1"];
const DRAW_KEYS: [&str; MAX_DRAWINGS] = ["d0", "d1"];
const APP_ENDED: &str = "__APP_ENDED__";

fn draw_idx(key: &str) -> usize {
    DRAW_KEYS.iter().position(|&k| k == key).expect("known drawing key")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum CutKind {
    Refused,
    Unconfirmed,
    AppEnds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct WriteCut {
    at: usize,
    kind: CutKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slot {
    seq: u64,
    rev: u8,
    steps: u8,
    mark: Option<u8>,
}

impl Slot {
    fn from_mark(seq: u64, rev: u8, steps: u8, mark: Option<HeadMark>) -> Self {
        Self { seq, rev, steps, mark: mark.map(|HeadMark::Unneeded| 1) }
    }
    fn head_mark(&self) -> Option<HeadMark> {
        self.mark.map(|_| HeadMark::Unneeded)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct CopyDisk {
    durable_slots: [Option<Slot>; 2],
    visible_slots: [Option<Slot>; 2],
    durable_revs: u16,
    visible_revs: u16,
    durable_retiring: bool,
    visible_retiring: bool,
    durable_retired: bool,
    visible_retired: bool,
    corrupt_durable: bool,
    corrupt_visible: bool,
}

impl CopyDisk {
    fn best_visible(&self) -> Result<Option<&Slot>, &'static str> {
        if self.corrupt_visible {
            return Err("corrupt head");
        }
        Ok(self.visible_slots.iter().flatten().max_by_key(|s| s.seq))
    }

    fn is_minimal_terminal(&self) -> bool {
        self.visible_retired
            && self.visible_slots.iter().all(Option::is_none)
            && self.visible_revs == 0
            && !self.visible_retiring
            && !self.corrupt_visible
    }

    fn has_any_bytes(&self) -> bool {
        !self.is_minimal_terminal()
            && (self.visible_retired
                || self.visible_slots.iter().any(Option::is_some)
                || self.visible_revs != 0
                || self.visible_retiring
                || self.corrupt_visible)
    }

    fn is_deletable(&self) -> bool {
        if !self.has_any_bytes() {
            return false;
        }
        if self.visible_retired || self.visible_retiring {
            return true;
        }
        match self.best_visible() {
            Ok(None) => true,
            Ok(Some(slot)) => slot.head_mark() == Some(HeadMark::Unneeded),
            Err(_) => false,
        }
    }

    fn durable_marked_for(&self, rev: u8, steps: u8) -> bool {
        self.durable_slots.iter().all(|slot| {
            slot.as_ref().is_some_and(|s| {
                s.rev == rev && s.steps == steps && s.head_mark() == Some(HeadMark::Unneeded)
            })
        })
    }

    fn normalized(&self, seq_shift: u64) -> Self {
        let shift_slot = |slot: &Option<Slot>| {
            slot.as_ref().map(|s| Slot { seq: s.seq.saturating_sub(seq_shift), ..s.clone() })
        };
        Self {
            durable_slots: [shift_slot(&self.durable_slots[0]), shift_slot(&self.durable_slots[1])],
            visible_slots: [shift_slot(&self.visible_slots[0]), shift_slot(&self.visible_slots[1])],
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ListDisk {
    durable: Option<SessionManifest>,
    visible: Option<SessionManifest>,
    busy_opaque: bool,
}

impl ListDisk {
    fn is_unflushed(&self) -> bool {
        self.visible != self.durable
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Disk {
    lists: [ListDisk; MAX_WINDOWS],
    copies: [CopyDisk; MAX_DRAWINGS],
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct DrawingOracle {
    confirmed: Option<(u8, u8)>,
    written: BTreeSet<(u8, u8)>,
    owed_by: [bool; MAX_WINDOWS],
}

impl DrawingOracle {
    fn is_owed(&self) -> bool {
        self.owed_by.iter().any(|&b| b)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Oracle {
    drawings: [DrawingOracle; MAX_DRAWINGS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct EditorState {
    id: u64,
    rev: u8,
    steps: u8,
    saved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ModelCapture {
    id: u64,
    key_idx: usize,
    rev: u8,
    steps: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ModelRestored {
    rev: u8,
    steps: u8,
}

#[derive(Clone)]
struct ModelEnv {
    disk: Disk,
    guards: [Option<u8>; MAX_DRAWINGS],
    window_locks: [bool; MAX_WINDOWS],
    list_gate: Option<u8>,
    bindings: [BTreeMap<u64, usize>; MAX_WINDOWS],
    closing: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    mark_queued: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    store_seq: [[u64; MAX_DRAWINGS]; MAX_WINDOWS],
    store_unflushed: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    writes: usize,
    cut: Option<WriteCut>,
    app_ended: bool,
    interleave_win: Option<usize>,
    host_calls: usize,
    pause_at_call: Option<usize>,
    violation: Option<String>,
    oracle: Oracle,
    shared_lists: bool,
}

impl ModelEnv {
    fn new(disk: Disk, oracle: Oracle, shared_lists: bool) -> Self {
        Self {
            disk,
            guards: [None; MAX_DRAWINGS],
            window_locks: [false; MAX_WINDOWS],
            list_gate: None,
            bindings: Default::default(),
            closing: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            mark_queued: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            store_seq: [[0; MAX_DRAWINGS]; MAX_WINDOWS],
            store_unflushed: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            writes: 0,
            cut: None,
            app_ended: false,
            interleave_win: None,
            host_calls: 0,
            pause_at_call: None,
            violation: None,
            oracle,
            shared_lists,
        }
    }

    fn note_violation(&mut self, msg: impl Into<String>) {
        if self.violation.is_none() {
            self.violation = Some(msg.into());
        }
    }

    fn do_write(
        &mut self,
        apply_visible: impl FnOnce(&mut Self),
        apply_durable: impl FnOnce(&mut Self),
    ) -> Result<(), String> {
        if self.app_ended {
            return Err(APP_ENDED.into());
        }
        self.writes += 1;
        match self.cut {
            Some(WriteCut { at, kind: CutKind::Refused }) if at == self.writes => {
                Err("write refused".into())
            }
            Some(WriteCut { at, kind: CutKind::Unconfirmed }) if at == self.writes => {
                apply_visible(self);
                Err("write unconfirmed".into())
            }
            Some(WriteCut { at, kind: CutKind::AppEnds }) if at == self.writes => {
                apply_visible(self);
                self.app_ended = true;
                Err(APP_ENDED.into())
            }
            _ => {
                apply_visible(self);
                apply_durable(self);
                Ok(())
            }
        }
    }

    fn bind(&mut self, w: usize, id: u64, d: usize) -> Result<(), String> {
        if let Some(&current) = self.bindings[w].get(&id) {
            if current != d {
                return Err("Drawing storage identity changed".into());
            }
            return Ok(());
        }
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.bindings[w].insert(id, d);
        Ok(())
    }

    fn adopt_binding(&mut self, w: usize, id: u64, d: usize) -> Result<(), String> {
        if self.closing[w][d] || self.bindings[w].get(&id).is_some_and(|&prev| self.closing[w][prev]) {
            return Err("This drawing is closing".into());
        }
        self.bindings[w].insert(id, d);
        Ok(())
    }

    fn transfer_binding(&mut self, w: usize, from: u64, to: u64) {
        let Some(&d) = self.bindings[w].get(&from) else { return };
        if self.closing[w][d] || self.bindings[w].get(&to).is_some_and(|&prev| self.closing[w][prev]) {
            return;
        }
        self.bindings[w].remove(&from);
        self.bindings[w].insert(to, d);
    }

    fn release_binding(&mut self, w: usize, id: u64) {
        if self.bindings[w].get(&id).is_some_and(|&d| self.closing[w][d]) {
            return;
        }
        self.bindings[w].remove(&id);
    }

    fn release_key(&mut self, w: usize, d: usize) {
        self.bindings[w].retain(|_, &mut bound| bound != d);
        self.closing[w][d] = false;
        self.mark_queued[w][d] = false;
    }

    fn write_list(&mut self, w: usize, manifest: &SessionManifest) -> Result<(), String> {
        if let Some(prev) = &self.disk.lists[w].visible
            && prev != manifest
            && manifest.generation <= prev.generation
        {
            return Err("Stale session publication".into());
        }
        let prev_keys: BTreeSet<String> = self.disk.lists[w]
            .durable
            .iter()
            .chain(self.disk.lists[w].visible.iter())
            .flat_map(|m| m.drawings.iter().map(|d| d.key.clone()))
            .collect();
        let next_keys: BTreeSet<String> = manifest.drawings.iter().map(|d| d.key.clone()).collect();
        for dropped in prev_keys.difference(&next_keys) {
            let d = draw_idx(dropped);
            let other_durable = self.shared_lists
                && self.disk.lists[1 - w]
                    .durable
                    .as_ref()
                    .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == *dropped));
            if !other_durable {
                let copy = &self.disk.copies[d];
                let ok = match copy.best_visible() {
                    Ok(None) => !copy.corrupt_visible,
                    Ok(Some(slot)) => copy.durable_marked_for(slot.rev, slot.steps),
                    Err(_) => copy.durable_retiring,
                };
                if !ok {
                    self.note_violation(format!(
                        "Inv3: w{w} dropped d{d} from W without confirmed mark, other confirmed list, or empty copy"
                    ));
                }
            }
        }
        let cloned = manifest.clone();
        self.do_write(
            move |env| {
                env.disk.lists[w].visible = Some(cloned.clone());
            },
            |env| {
                env.disk.lists[w].durable = env.disk.lists[w].visible.clone();
            },
        )
    }

    fn confirm_list(&mut self, idx: usize) -> Result<(), String> {
        if !self.disk.lists[idx].is_unflushed() {
            return Ok(());
        }
        self.do_write(
            |_| {},
            |env| {
                env.disk.lists[idx].durable = env.disk.lists[idx].visible.clone();
            },
        )
    }

    fn write_capture(&mut self, w: usize, cap: ModelCapture) -> Result<bool, String> {
        let d = cap.key_idx;
        if self.closing[w][d] {
            return Ok(false);
        }
        if self.guards[d] != Some(w as u8) {
            self.note_violation(format!("Inv2: w{w} wrote d{d} without holding guard {:?}", self.guards[d]));
            return Err("Missing guard".into());
        }
        let durable_names_d = self.disk.lists[w]
            .durable
            .as_ref()
            .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]));
        if !durable_names_d {
            self.note_violation(format!("Inv3: w{w} wrote rev {} to d{d} without confirmed W naming it", cap.rev));
            return Err("Unconfirmed W".into());
        }
        if self.disk.copies[d].visible_retired {
            return Err("Retired copy".into());
        }
        let seq = if self.store_unflushed[w][d] {
            self.store_seq[w][d]
        } else {
            self.disk.copies[d].best_visible().ok().flatten().map_or(0, |s| s.seq)
        };
        let next_seq = seq + 1;
        let slot_idx = (next_seq % 2) as usize;
        let slot = Slot::from_mark(next_seq, cap.rev, cap.steps, None);
        self.do_write(
            |env| {
                env.disk.copies[d].visible_revs |= 1u16 << cap.rev;
            },
            |env| {
                env.disk.copies[d].durable_revs |= 1u16 << cap.rev;
            },
        )?;
        let prev_vis = self.disk.copies[d].visible_slots[slot_idx].clone();
        let slot_res = self.do_write(
            |env| {
                env.disk.copies[d].visible_slots[slot_idx] = Some(slot.clone());
                env.disk.copies[d].corrupt_visible = false;
                env.oracle.drawings[d].written.insert((cap.rev, cap.steps));
            },
            |env| {
                env.disk.copies[d].durable_slots[slot_idx] = Some(slot.clone());
                env.disk.copies[d].corrupt_durable = false;
            },
        );
        match slot_res {
            Ok(()) => {
                self.store_seq[w][d] = next_seq;
                self.store_unflushed[w][d] = false;
                Ok(true)
            }
            Err(e) => {
                if self.disk.copies[d].visible_slots[slot_idx] != prev_vis {
                    self.store_seq[w][d] = seq;
                    self.store_unflushed[w][d] = true;
                }
                Err(e)
            }
        }
    }

    fn restore_copy(&mut self, w: usize, binding: u64, d: usize) -> Result<Option<(ModelRestored, bool)>, String> {
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.bind(w, binding, d)?;
        if self.disk.copies[d].visible_retired {
            return Err("Retired copy".into());
        }
        let best = self.disk.copies[d].best_visible().map_err(str::to_owned)?.cloned();
        let Some(slot) = best else {
            return Ok(None);
        };
        if self.disk.copies[d].visible_revs & (1u16 << slot.rev) == 0 {
            self.note_violation(format!("Takeover/GC lost data for visible rev {} of d{d}", slot.rev));
            return Err("Missing rev data".into());
        }
        if slot.seq > 0 {
            let idx = (slot.seq % 2) as usize;
            let needs_flush = self.disk.copies[d].visible_slots[idx] != self.disk.copies[d].durable_slots[idx];
            if needs_flush {
                match self.do_write(
                    |_| {},
                    |env| {
                        env.disk.copies[d].durable_slots[idx] = env.disk.copies[d].visible_slots[idx].clone();
                        env.disk.copies[d].durable_revs |= 1u16 << slot.rev;
                    },
                ) {
                    Ok(()) => {
                        self.store_seq[w][d] = slot.seq;
                        self.store_unflushed[w][d] = false;
                        let kept = self.disk.copies[d]
                            .visible_slots
                            .iter()
                            .flatten()
                            .fold(0u16, |m, s| m | (1u16 << s.rev));
                        self.disk.copies[d].visible_revs &= kept;
                        self.disk.copies[d].durable_revs &= kept;
                    }
                    Err(e) if e == APP_ENDED => return Err(e),
                    Err(_) => {
                        self.store_seq[w][d] = slot.seq - 1;
                        self.store_unflushed[w][d] = true;
                    }
                }
            } else {
                self.store_seq[w][d] = slot.seq;
                self.store_unflushed[w][d] = false;
            }
        }
        if self.disk.copies[d].visible_retiring {
            self.do_write(
                |env| env.disk.copies[d].visible_retiring = false,
                |env| env.disk.copies[d].durable_retiring = false,
            )?;
        }
        Ok(Some((ModelRestored { rev: slot.rev, steps: slot.steps }, false)))
    }

    fn close_copy(&mut self, w: usize, d: usize, mark: bool) -> Result<(), String> {
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.closing[w][d] = true;
        self.mark_queued[w][d] = true;
        if !mark {
            return Ok(());
        }
        let result = self.mark_unneeded_inner(w, d);
        if result.is_err() {
            self.closing[w][d] = false;
            self.mark_queued[w][d] = false;
        }
        result
    }

    fn mark_unneeded_inner(&mut self, w: usize, d: usize) -> Result<(), String> {
        if self.disk.copies[d].visible_retired {
            return Ok(());
        }
        match self.disk.copies[d].best_visible().map(|opt| opt.cloned()) {
            Ok(Some(slot)) => {
                let mut base = if self.store_unflushed[w][d] {
                    self.store_seq[w][d]
                } else {
                    slot.seq
                };
                if slot.seq > 0 && !self.store_unflushed[w][d] {
                    let idx = (slot.seq % 2) as usize;
                    if self.disk.copies[d].visible_slots[idx] != self.disk.copies[d].durable_slots[idx] {
                        match self.do_write(
                            |_| {},
                            |env| {
                                env.disk.copies[d].durable_slots[idx] = env.disk.copies[d].visible_slots[idx].clone();
                            },
                        ) {
                            Ok(()) => {}
                            Err(e) if e == APP_ENDED => return Err(e),
                            Err(_) => {
                                base = slot.seq - 1;
                            }
                        }
                    }
                }
                if self.disk.copies[d].visible_retiring {
                    self.do_write(
                        |env| env.disk.copies[d].visible_retiring = false,
                        |env| env.disk.copies[d].durable_retiring = false,
                    )?;
                }
                let s1 = Slot::from_mark(base + 1, slot.rev, slot.steps, Some(HeadMark::Unneeded));
                let s2 = Slot::from_mark(base + 2, slot.rev, slot.steps, Some(HeadMark::Unneeded));
                let i1 = ((base + 1) % 2) as usize;
                let i2 = ((base + 2) % 2) as usize;
                self.store_seq[w][d] = base;
                self.store_unflushed[w][d] = true;
                self.do_write(
                    |env| env.disk.copies[d].visible_slots[i1] = Some(s1.clone()),
                    |env| env.disk.copies[d].durable_slots[i1] = Some(s1.clone()),
                )?;
                self.store_seq[w][d] = base + 1;
                self.do_write(
                    |env| env.disk.copies[d].visible_slots[i2] = Some(s2.clone()),
                    |env| env.disk.copies[d].durable_slots[i2] = Some(s2.clone()),
                )?;
                self.store_seq[w][d] = base + 2;
                self.store_unflushed[w][d] = false;
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(_) => {
                if !self.disk.copies[d].visible_retiring {
                    self.do_write(
                        |env| env.disk.copies[d].visible_retiring = true,
                        |env| env.disk.copies[d].durable_retiring = true,
                    )?;
                }
                Ok(())
            }
        }
    }

    fn confirmed_list_names(&mut self, w: usize, strict: bool) -> Result<ListCheck, String> {
        let mut names = BTreeSet::new();
        for idx in 0..MAX_WINDOWS {
            if idx == w || !self.shared_lists {
                continue;
            }
            if self.window_locks[idx] && self.disk.lists[idx].busy_opaque {
                if strict {
                    return Ok(ListCheck::Busy);
                } else {
                    continue;
                }
            }
            self.confirm_list(idx)?;
            if let Some(m) = &self.disk.lists[idx].visible {
                names.extend(m.drawings.iter().map(|dr| dr.key.clone()));
            }
        }
        Ok(ListCheck::Names(names))
    }

    fn destroy_claimed(&mut self, w: usize, d: usize) -> Result<(), String> {
        if self.guards[d] != Some(w as u8) {
            self.note_violation(format!("Inv5: w{w} destroyed d{d} without holding its guard {:?}", self.guards[d]));
        }
        if self.list_gate != Some(w as u8) {
            self.note_violation(format!("Inv5: w{w} destroyed d{d} without holding the list gate"));
        }
        if !self.disk.copies[d].is_deletable() {
            self.note_violation(format!("Inv5: w{w} destroyed non-deletable copy d{d}"));
        }
        for idx in 0..MAX_WINDOWS {
            if idx != w && !self.shared_lists {
                continue;
            }
            if self.disk.lists[idx]
                .durable
                .as_ref()
                .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
            {
                self.note_violation(format!("Inv5: sweep deleted d{d} while durable list w{idx} still names it"));
            }
            if self.disk.lists[idx]
                .visible
                .as_ref()
                .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
            {
                self.note_violation(format!("Inv5: sweep deleted d{d} while visible list w{idx} still names it"));
            }
        }
        if self.oracle.drawings[d].is_owed() && self.oracle.drawings[d].confirmed.is_some() {
            self.note_violation(format!(
                "Inv5: sweep deleted owed d{d} (confirmed {:?})",
                self.oracle.drawings[d].confirmed
            ));
        }
        if !self.disk.copies[d].visible_retired {
            self.do_write(
                |env| env.disk.copies[d].visible_retired = true,
                |env| env.disk.copies[d].durable_retired = true,
            )?;
        }
        if self.disk.copies[d].visible_retiring {
            self.do_write(
                |env| env.disk.copies[d].visible_retiring = false,
                |env| env.disk.copies[d].durable_retiring = false,
            )?;
        }
        for slot_idx in 0..2 {
            if self.disk.copies[d].visible_slots[slot_idx].is_some() {
                self.do_write(
                    |env| env.disk.copies[d].visible_slots[slot_idx] = None,
                    |env| env.disk.copies[d].durable_slots[slot_idx] = None,
                )?;
            }
        }
        if self.disk.copies[d].visible_revs != 0 || self.disk.copies[d].corrupt_visible {
            self.do_write(
                |env| {
                    env.disk.copies[d].visible_revs = 0;
                    env.disk.copies[d].corrupt_visible = false;
                },
                |env| {
                    env.disk.copies[d].durable_revs = 0;
                    env.disk.copies[d].corrupt_durable = false;
                },
            )?;
        }
        Ok(())
    }
}

struct PausePoint {
    env: Arc<Mutex<ModelEnv>>,
    w: usize,
    paused: bool,
}

impl PausePoint {
    fn new(env: Arc<Mutex<ModelEnv>>, w: usize) -> Self {
        Self { env, w, paused: false }
    }
}

impl Future for PausePoint {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.paused {
            return Poll::Ready(());
        }
        let should_pause = {
            let mut env = self.env.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if env.interleave_win == Some(self.w) {
                env.host_calls += 1;
                env.pause_at_call == Some(env.host_calls)
            } else {
                false
            }
        };
        if should_pause {
            self.paused = true;
            return Poll::Pending;
        }
        Poll::Ready(())
    }
}

struct ModelGuard {
    env: Arc<Mutex<ModelEnv>>,
    w: u8,
    d: usize,
}

impl Drop for ModelGuard {
    fn drop(&mut self) {
        let mut env = self.env.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if env.guards[self.d] == Some(self.w) {
            env.guards[self.d] = None;
        }
    }
}

struct ModelListGate {
    env: Arc<Mutex<ModelEnv>>,
    w: u8,
}

impl Drop for ModelListGate {
    fn drop(&mut self) {
        let mut env = self.env.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if env.list_gate == Some(self.w) {
            env.list_gate = None;
        }
    }
}

struct ModelSweepClaim {
    env: Arc<Mutex<ModelEnv>>,
    w: usize,
    d: usize,
    _guard: ModelGuard,
}

impl SweepTarget for ModelSweepClaim {
    fn is_deletable(&self) -> Pending<'_, Result<bool, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, self.d);
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            Ok(locked.disk.copies[d].is_deletable())
        })
    }

    fn destroy(self) -> Pending<'static, Result<(), String>> {
        Box::pin(async move {
            let _guard = self._guard;
            PausePoint::new(self.env.clone(), self.w).await;
            self.env.lock().unwrap().destroy_claimed(self.w, self.d)
        })
    }
}

struct ModelHost {
    env: Arc<Mutex<ModelEnv>>,
    w: usize,
}

impl CopyOps for ModelHost {
    type Capture = (SessionDrawing, ModelCapture);
    type Restored = ModelRestored;

    fn check_captures(&self, live: &[SessionDrawing], captures: &[Self::Capture]) -> Result<(), String> {
        let env = self.env.lock().unwrap();
        let mut seen = BTreeSet::new();
        for (drawing, _) in captures {
            if !live.contains(drawing) || !seen.insert(drawing.key.as_str()) {
                return Err("Duplicate or non-live capture".into());
            }
        }
        for drawing in live {
            if env.bindings[self.w].get(&drawing.id) != Some(&draw_idx(&drawing.key)) {
                return Err("Unbound live drawing".into());
            }
        }
        Ok(())
    }

    fn write_captures<'a>(&'a self, live: &'a [SessionDrawing], captures: Vec<Self::Capture>, clean_exit: bool) -> Pending<'a, Result<(), String>> {
        let env = self.env.clone();
        let w = self.w;
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let mut locked = env.lock().unwrap();
            let mut saved = BTreeSet::new();
            for (drawing, cap) in captures {
                match locked.write_capture(w, cap) {
                    Ok(true) => { saved.insert(drawing.key); }
                    Ok(false) => {}
                    Err(error) => return Err(error),
                }
            }
            if clean_exit && live.iter().any(|d| !saved.contains(&d.key)) {
                return Err("The latest drawing changes were not saved before closing".into());
            }
            Ok(())
        })
    }

    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<RestoredCopy<Self::Restored>, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().restore_copy(w, binding, d)
        })
    }

    fn close_copy<'a>(&'a self, key: &'a str, mark: bool) -> Pending<'a, Result<(), String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().close_copy(w, d, mark)
        })
    }

    fn finish_restore(&self, binding: u64, live: Option<u64>) {
        let mut env = self.env.lock().unwrap();
        match live {
            Some(live) => env.transfer_binding(self.w, binding, live),
            None => env.release_binding(self.w, binding),
        }
    }

    fn release_key(&self, key: &str) {
        let d = draw_idx(key);
        self.env.lock().unwrap().release_key(self.w, d);
    }

    fn live_binding_keys(&self) -> BTreeSet<String> {
        self.env.lock().unwrap().bindings[self.w].values().map(|&d| DRAW_KEYS[d].to_owned()).collect()
    }
}

impl WindowHost for ModelHost {
    type Guard = ModelGuard;
    type Copies = Self;
    type SweepClaim = ModelSweepClaim;
    type ListGate = ModelListGate;
    fn copies(&self) -> &Self { self }

    fn acquire_guard<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<Self::Guard>, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let mut locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            if locked.guards[d].is_none() {
                locked.guards[d] = Some(w as u8);
                Ok(Some(ModelGuard { env: env.clone(), w: w as u8, d }))
            } else {
                Ok(None)
            }
        })
    }

    fn write_list<'a>(&'a self, manifest: &'a SessionManifest) -> Pending<'a, Result<(), String>> {
        let env = self.env.clone();
        let w = self.w;
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().write_list(w, manifest)
        })
    }

    fn sweep_candidates<'a>(&'a self) -> Pending<'a, Result<Vec<String>, String>> {
        let env = self.env.clone();
        let w = self.w;
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            let keys = (0..MAX_DRAWINGS)
                .filter(|&d| locked.disk.copies[d].has_any_bytes())
                .map(|d| DRAW_KEYS[d].to_owned())
                .collect();
            Ok(keys)
        })
    }

    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim<Self::SweepClaim>, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let mut locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            if !locked.disk.copies[d].has_any_bytes() {
                return Ok(SweepClaim::Missing);
            }
            if locked.guards[d].is_some() {
                return Ok(SweepClaim::Busy);
            }
            locked.guards[d] = Some(w as u8);
            Ok(SweepClaim::Claimed(ModelSweepClaim {
                env: env.clone(),
                w,
                d,
                _guard: ModelGuard { env: env.clone(), w: w as u8, d },
            }))
        })
    }

    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<Self::ListGate>, String>> {
        let env = self.env.clone();
        let w = self.w;
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let mut locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            if locked.list_gate.is_none() {
                locked.list_gate = Some(w as u8);
                Ok(Some(ModelListGate { env: env.clone(), w: w as u8 }))
            } else {
                Ok(None)
            }
        })
    }

    fn confirmed_list_names<'a>(&'a self, _gate: &'a Self::ListGate, strict: bool) -> Pending<'a, Result<ListCheck, String>> {
        let env = self.env.clone();
        let w = self.w;
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().confirmed_list_names(w, strict)
        })
    }
}

async fn open_window_async(env: Arc<Mutex<ModelEnv>>, w: usize) -> Result<RecoveryWindow<ModelHost>, String> {
    PausePoint::new(env.clone(), w).await;
    let manifest = {
        let mut locked = env.lock().unwrap();
        if locked.app_ended {
            return Err(APP_ENDED.into());
        }
        if locked.window_locks[w] {
            return Err("Window busy".into());
        }
        locked.window_locks[w] = true;
        if let Err(e) = locked.confirm_list(w) {
            locked.window_locks[w] = false;
            return Err(e);
        }
        locked.disk.lists[w].visible.clone().unwrap_or_default()
    };
    let mut guards = BTreeMap::new();
    for drawing in &manifest.drawings {
        let d = draw_idx(&drawing.key);
        let mut locked = env.lock().unwrap();
        if locked.guards[d].is_some() {
            locked.window_locks[w] = false;
            return Err("Guard busy at start".into());
        }
        locked.guards[d] = Some(w as u8);
        guards.insert(drawing.key.clone(), ModelGuard { env: env.clone(), w: w as u8, d });
    }
    let unclean = if manifest.clean_exit {
        BTreeSet::new()
    } else {
        manifest.drawings.iter().map(|d| d.key.clone()).collect()
    };
    let claimed = ClaimedWindow {
        host: ModelHost { env: env.clone(), w },
        key: WIN_KEYS[w].to_owned(),
        manifest,
        confirmed: true,
        guards,
        unclean,
        causes: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let result = RecoveryWindow::start(claimed, None).await;
    if result.is_err() {
        env.lock().unwrap().window_locks[w] = false;
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BaseAction {
    Start(usize),
    BeginRestore(usize, usize),
    FinishRestore(usize, usize),
    RetryChoice(usize, usize),
    DiscardChoice(usize, usize),
    EditCheckpoint(usize, usize, bool),
    Close(usize, usize),
    Quit(usize),
    Sweep(usize),
}

impl BaseAction {
    fn window(self) -> usize {
        match self {
            Self::Start(w)
            | Self::BeginRestore(w, _)
            | Self::FinishRestore(w, _)
            | Self::RetryChoice(w, _)
            | Self::DiscardChoice(w, _)
            | Self::EditCheckpoint(w, _, _)
            | Self::Close(w, _)
            | Self::Quit(w)
            | Self::Sweep(w) => w,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Interruption {
    Other(BaseAction),
    OtherAppEnds(BaseAction, usize),
    LateJob(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Step {
    Do { action: BaseAction, cut: Option<WriteCut> },
    Interleaved { action: BaseAction, at_call: usize, by: Interruption },
    CrashProcess,
    CrashPower(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct NormManifest {
    gen_offset: u64,
    active_key: Option<u8>,
    clean_exit: bool,
    drawings: Vec<u8>,
    restoring: Vec<u8>,
    blocked: Vec<u8>,
}

fn norm_manifest(m: &SessionManifest, min_gen: u64) -> NormManifest {
    let key_of = |id: u64| m.drawings.iter().find(|d| d.id == id).map(|d| draw_idx(&d.key) as u8);
    NormManifest {
        gen_offset: m.generation.saturating_sub(min_gen),
        active_key: key_of(m.active),
        clean_exit: m.clean_exit,
        drawings: m.drawings.iter().map(|d| draw_idx(&d.key) as u8).collect(),
        restoring: m.restoring.iter().filter_map(|r| key_of(r.id)).collect(),
        blocked: m.blocked.iter().filter_map(|&id| key_of(id)).collect(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct NormWindow {
    manifest: NormManifest,
    durable: bool,
    guards: BTreeSet<u8>,
    pending_release: BTreeSet<u8>,
    sweep_retry: BTreeSet<u8>,
    unclean: BTreeSet<u8>,
    next_step: u8,
    ticket_for: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Snapshot {
    lists_visible: [Option<NormManifest>; MAX_WINDOWS],
    lists_durable: [Option<NormManifest>; MAX_WINDOWS],
    busy_opaque: [bool; MAX_WINDOWS],
    copies: [CopyDisk; MAX_DRAWINGS],
    oracle: Oracle,
    windows: [Option<NormWindow>; MAX_WINDOWS],
    editors: [[Option<(u8, u8, bool)>; MAX_DRAWINGS]; MAX_WINDOWS],
    guards: [Option<u8>; MAX_DRAWINGS],
    window_locks: [bool; MAX_WINDOWS],
    list_gate: Option<u8>,
    bindings: [BTreeSet<u8>; MAX_WINDOWS],
    closing: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    store_seq: [[u64; MAX_DRAWINGS]; MAX_WINDOWS],
    store_unflushed: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    failures_used: u8,
    restarts_used: u8,
    edits_used: [u8; MAX_DRAWINGS],
    tickets_used: u8,
    interleaves_used: u8,
}

fn verify_recovery_after_crash(disk: &Disk, oracle: &Oracle, shared_lists: bool, trace: &[Step]) {
    let env = Arc::new(Mutex::new(ModelEnv::new(disk.clone(), oracle.clone(), shared_lists)));
    let mut recovered: [Option<(u8, u8)>; MAX_DRAWINGS] = [None; MAX_DRAWINGS];
    let mut windows = Vec::new();
    for w in 0..MAX_WINDOWS {
        if let Ok(mut win) = run_sync(open_window_async(env.clone(), w)) {
            let mut live_keys: Vec<String> = Vec::new();
            let mut next_id = 10u64;
            for _ in 0..8 {
                let refs: Vec<&str> = live_keys.iter().map(String::as_str).collect();
                match win.next(&refs) {
                    RecoveryStep::Attempt(drawing) => {
                        let ticket = run_sync(win.begin(&drawing.key))
                            .unwrap_or_else(|e| panic!("recovery begin failed: {e}\ntrace: {trace:?}"));
                        match run_sync(win.restore(&ticket)) {
                            Ok(Some((dr, restored, _))) => {
                                let d = draw_idx(&dr.key);
                                recovered[d] = Some((restored.rev, restored.steps));
                                let id = next_id;
                                next_id += 1;
                                run_sync(win.end(&ticket, Ok(id))).unwrap();
                                live_keys.push(dr.key);
                            }
                            Ok(None) => {
                                run_sync(win.end_unsaved(&ticket)).unwrap();
                            }
                            Err(cause) => {
                                run_sync(win.end(&ticket, Err(cause))).unwrap();
                            }
                        }
                    }
                    RecoveryStep::Choose(choices) => {
                        let Some((drawing, _)) = choices.into_iter().next() else { break };
                        run_sync(win.choose(&drawing.key, RestoreChoice::Retry)).unwrap();
                    }
                    RecoveryStep::Busy => panic!("stuck in RecoveryStep::Busy\ntrace: {trace:?}"),
                    RecoveryStep::Done => break,
                }
            }
            windows.push(win);
        }
    }
    if let Some(v) = env.lock().unwrap().violation.clone() {
        panic!("invariant violation during recovery verification: {v}\ntrace: {trace:?}");
    }
    for d in 0..MAX_DRAWINGS {
        let rec = &oracle.drawings[d];
        if let Some((r_rev, r_steps)) = recovered[d] {
            assert!(
                rec.written.contains(&(r_rev, r_steps)),
                "d{d} recovered phantom ({r_rev},{r_steps}) not in written {:?}\ntrace: {trace:?}",
                rec.written
            );
        }
        if rec.is_owed() && let Some((c_rev, c_steps)) = rec.confirmed {
            let Some((r_rev, r_steps)) = recovered[d] else {
                panic!(
                    "owed drawing d{d} (confirmed ({c_rev},{c_steps})) was NOT recovered!\ndisk: {disk:?}\ntrace: {trace:?}"
                );
            };
            assert!(
                r_rev >= c_rev && r_steps >= c_steps && (r_rev > c_rev || r_steps == c_steps),
                "owed drawing d{d} loaded ({r_rev},{r_steps}) vs confirmed ({c_rev},{c_steps})\ndisk: {disk:?}\ntrace: {trace:?}"
            );
        }
    }
    drop(windows);
}

fn power_outcomes(disk: &Disk) -> Vec<(u8, Disk)> {
    let mut unflushed = Vec::new();
    for (w, list) in disk.lists.iter().enumerate() {
        if list.is_unflushed() {
            unflushed.push((0u8, w, 0usize));
        }
    }
    for (d, c) in disk.copies.iter().enumerate() {
        if c.visible_slots[0] != c.durable_slots[0] {
            unflushed.push((1, d, 0));
        }
        if c.visible_slots[1] != c.durable_slots[1] {
            unflushed.push((1, d, 1));
        }
        if c.visible_revs != c.durable_revs
            || c.visible_retiring != c.durable_retiring
            || c.visible_retired != c.durable_retired
            || c.corrupt_visible != c.corrupt_durable
        {
            unflushed.push((2, d, 0));
        }
    }
    assert!(unflushed.len() <= 8, "power_outcomes overflow: {} unflushed items", unflushed.len());
    let count = 1usize << unflushed.len();
    let mut out = Vec::with_capacity(count);
    for mask in 0..count {
        let mut next = disk.clone();
        for (bit, &(kind, idx, sub)) in unflushed.iter().enumerate() {
            let keep = (mask >> bit) & 1 == 1;
            match kind {
                0 => {
                    if keep {
                        next.lists[idx].durable = next.lists[idx].visible.clone();
                    } else {
                        next.lists[idx].visible = next.lists[idx].durable.clone();
                    }
                }
                1 => {
                    if keep {
                        next.copies[idx].durable_slots[sub] = next.copies[idx].visible_slots[sub].clone();
                    } else {
                        next.copies[idx].visible_slots[sub] = next.copies[idx].durable_slots[sub].clone();
                    }
                }
                _ => {
                    if keep {
                        next.copies[idx].durable_revs = next.copies[idx].visible_revs;
                        next.copies[idx].durable_retiring = next.copies[idx].visible_retiring;
                        next.copies[idx].durable_retired = next.copies[idx].visible_retired;
                        next.copies[idx].corrupt_durable = next.copies[idx].corrupt_visible;
                    } else {
                        next.copies[idx].visible_revs = next.copies[idx].durable_revs;
                        next.copies[idx].visible_retiring = next.copies[idx].durable_retiring;
                        next.copies[idx].visible_retired = next.copies[idx].durable_retired;
                        next.copies[idx].corrupt_visible = next.copies[idx].corrupt_durable;
                    }
                }
            }
        }
        out.push((mask as u8, next));
    }
    out
}

struct LiveRun {
    env: Arc<Mutex<ModelEnv>>,
    windows: [Option<RecoveryWindow<ModelHost>>; MAX_WINDOWS],
    tickets: [Option<(usize, RestoreTicket)>; MAX_WINDOWS],
    editors: [[Option<EditorState>; MAX_DRAWINGS]; MAX_WINDOWS],
    next_id: u64,
    failures_used: u8,
    restarts_used: u8,
    edits_used: [u8; MAX_DRAWINGS],
    tickets_used: u8,
    interleaves_used: u8,
    last_writes: usize,
    last_host_calls: usize,
}

impl LiveRun {
    fn new(disk: Disk, oracle: Oracle, shared_lists: bool) -> Self {
        Self {
            env: Arc::new(Mutex::new(ModelEnv::new(disk, oracle, shared_lists))),
            windows: [None, None],
            tickets: [None, None],
            editors: [[None; MAX_DRAWINGS]; MAX_WINDOWS],
            next_id: 1,
            failures_used: 0,
            restarts_used: 0,
            edits_used: [0; MAX_DRAWINGS],
            tickets_used: 0,
            interleaves_used: 0,
            last_writes: 0,
            last_host_calls: 0,
        }
    }

    fn replay(initial_disk: &Disk, initial_oracle: &Oracle, trace: &[Step], shared_lists: bool) -> Self {
        let mut run = Self::new(initial_disk.clone(), initial_oracle.clone(), shared_lists);
        for (idx, &step) in trace.iter().enumerate() {
            run.apply(step, trace, idx + 1 == trace.len());
        }
        run
    }

    fn fork(&self) -> Self {
        let new_env = Arc::new(Mutex::new(self.env.lock().unwrap().clone()));
        let windows = std::array::from_fn(|w| {
            self.windows[w].as_ref().map(|win| RecoveryWindow {
                host: ModelHost { env: new_env.clone(), w },
                key: win.key.clone(),
                recovery: win.recovery.clone(),
                guards: win
                    .guards
                    .keys()
                    .map(|k| (k.clone(), ModelGuard { env: new_env.clone(), w: w as u8, d: draw_idx(k) }))
                    .collect(),
                unclean: win.unclean.clone(),
                durable: win.durable,
                pending_release: win.pending_release.clone(),
                sweep_retry: win.sweep_retry.clone(),
                warnings: win.warnings.clone(),
            })
        });
        Self {
            env: new_env,
            windows,
            tickets: self.tickets.clone(),
            editors: self.editors,
            next_id: self.next_id,
            failures_used: self.failures_used,
            restarts_used: self.restarts_used,
            edits_used: self.edits_used,
            tickets_used: self.tickets_used,
            interleaves_used: self.interleaves_used,
            last_writes: self.last_writes,
            last_host_calls: self.last_host_calls,
        }
    }

    fn live_keys_of(&self, w: usize) -> Vec<String> {
        (0..MAX_DRAWINGS)
            .filter(|&d| self.editors[w][d].is_some())
            .map(|d| DRAW_KEYS[d].to_owned())
            .collect()
    }

    fn kill_window(&mut self, w: usize) {
        self.windows[w] = None;
        self.tickets[w] = None;
        self.editors[w] = [None; MAX_DRAWINGS];
        let mut env = self.env.lock().unwrap();
        env.window_locks[w] = false;
        if env.list_gate == Some(w as u8) {
            env.list_gate = None;
        }
        for g in &mut env.guards {
            if *g == Some(w as u8) {
                *g = None;
            }
        }
        env.bindings[w].clear();
        env.closing[w] = [false; MAX_DRAWINGS];
        env.mark_queued[w] = [false; MAX_DRAWINGS];
        env.store_unflushed[w] = [false; MAX_DRAWINGS];
        env.app_ended = false;
    }

    fn snapshot(&self) -> Snapshot {
        let env = self.env.lock().unwrap();
        let mut lists_visible: [Option<NormManifest>; MAX_WINDOWS] = [None, None];
        let mut lists_durable: [Option<NormManifest>; MAX_WINDOWS] = [None, None];
        let mut busy_opaque = [false; MAX_WINDOWS];
        let mut windows: [Option<NormWindow>; MAX_WINDOWS] = [None, None];
        for w in 0..MAX_WINDOWS {
            busy_opaque[w] = env.disk.lists[w].busy_opaque;
            let min_gen = env.disk.lists[w]
                .visible
                .iter()
                .chain(env.disk.lists[w].durable.iter())
                .chain(self.windows[w].iter().map(|win| win.manifest()))
                .map(|m| m.generation)
                .min()
                .unwrap_or(0);
            lists_visible[w] = env.disk.lists[w].visible.as_ref().map(|m| norm_manifest(m, min_gen));
            lists_durable[w] = env.disk.lists[w].durable.as_ref().map(|m| norm_manifest(m, min_gen));
            if let Some(win) = &self.windows[w] {
                let live_keys = self.live_keys_of(w);
                let refs: Vec<&str> = live_keys.iter().map(String::as_str).collect();
                let next_step = match win.next(&refs) {
                    RecoveryStep::Attempt(dr) => 1 + draw_idx(&dr.key) as u8,
                    RecoveryStep::Choose(ch) => 10 + ch.len() as u8,
                    RecoveryStep::Busy => 20,
                    RecoveryStep::Done => 0,
                };
                windows[w] = Some(NormWindow {
                    manifest: norm_manifest(win.manifest(), min_gen),
                    durable: win.durable,
                    guards: win.guards.keys().map(|k| draw_idx(k) as u8).collect(),
                    pending_release: win.pending_release.iter().map(|k| draw_idx(k) as u8).collect(),
                    sweep_retry: win.sweep_retry.iter().map(|k| draw_idx(k) as u8).collect(),
                    unclean: win.unclean.iter().map(|k| draw_idx(k) as u8).collect(),
                    next_step,
                    ticket_for: self.tickets[w].as_ref().map(|(d, _)| *d as u8),
                });
            }
        }
        let mut copies: [CopyDisk; MAX_DRAWINGS] = Default::default();
        let mut store_seq = [[0u64; MAX_DRAWINGS]; MAX_WINDOWS];
        for d in 0..MAX_DRAWINGS {
            let min_seq = env.disk.copies[d]
                .visible_slots
                .iter()
                .chain(env.disk.copies[d].durable_slots.iter())
                .flatten()
                .map(|s| s.seq)
                .chain((0..MAX_WINDOWS).map(|w| env.store_seq[w][d]))
                .filter(|&s| s > 0)
                .min()
                .unwrap_or(0);
            let shift = if min_seq > 2 { (min_seq - 2) & !1 } else { 0 };
            copies[d] = env.disk.copies[d].normalized(shift);
            for w in 0..MAX_WINDOWS {
                store_seq[w][d] = env.store_seq[w][d].saturating_sub(shift);
            }
        }
        let mut editors = [[None; MAX_DRAWINGS]; MAX_WINDOWS];
        let mut bindings = [BTreeSet::new(), BTreeSet::new()];
        for w in 0..MAX_WINDOWS {
            for d in 0..MAX_DRAWINGS {
                editors[w][d] = self.editors[w][d].map(|e| (e.rev, e.steps, e.saved));
            }
            bindings[w] = env.bindings[w].values().map(|&d| d as u8).collect();
        }
        Snapshot {
            lists_visible,
            lists_durable,
            busy_opaque,
            copies,
            oracle: env.oracle.clone(),
            windows,
            editors,
            guards: env.guards,
            window_locks: env.window_locks,
            list_gate: env.list_gate,
            bindings,
            closing: env.closing,
            store_seq,
            store_unflushed: env.store_unflushed,
            failures_used: self.failures_used,
            restarts_used: self.restarts_used,
            edits_used: self.edits_used,
            tickets_used: self.tickets_used,
            interleaves_used: self.interleaves_used,
        }
    }

    fn check_window_invariants(&self, trace: &[Step]) {
        let env = self.env.lock().unwrap();
        if let Some(v) = &env.violation {
            panic!("invariant violation: {v}\ntrace: {trace:?}");
        }
        for w in 0..MAX_WINDOWS {
            let Some(win) = &self.windows[w] else { continue };
            let listed: BTreeSet<String> = win.manifest().drawings.iter().map(|d| d.key.clone()).collect();
            let guarded: BTreeSet<String> = win.guards.keys().cloned().collect();
            for key in &listed {
                assert!(guarded.contains(key), "Inv4: w{w} listed {key} without guard\ntrace: {trace:?}");
                assert_eq!(env.guards[draw_idx(key)], Some(w as u8), "Inv2: guard mismatch for {key}\ntrace: {trace:?}");
            }
            if win.durable {
                assert_eq!(guarded, listed, "confirmed w{w} holds extra guards\ntrace: {trace:?}");
                assert!(win.pending_release.is_empty(), "confirmed w{w} kept pending_release\ntrace: {trace:?}");
            } else {
                for key in &win.pending_release {
                    assert!(guarded.contains(key), "Inv4: unconfirmed w{w} dropped guard for {key}\ntrace: {trace:?}");
                }
            }
            if let Some(durable_m) = &env.disk.lists[w].durable {
                for dr in &durable_m.drawings {
                    assert!(guarded.contains(&dr.key), "Inv4: w{w} dropped guard for durable {}\ntrace: {trace:?}", dr.key);
                }
            }
        }
    }

    fn run_interruption(&mut self, by: Interruption, trace: &[Step]) {
        match by {
            Interruption::Other(action) => self.run_action(action, None, None, true, trace),
            Interruption::OtherAppEnds(action, at) => {
                self.run_action(action, Some(WriteCut { at, kind: CutKind::AppEnds }), None, false, trace)
            }
            Interruption::LateJob(w, d) => {
                let mut env = self.env.lock().unwrap();
                if !env.mark_queued[w][d] {
                    return;
                }
                let before = env.disk.copies[d].clone();
                let res = env.write_capture(w, ModelCapture { id: 99, key_idx: d, rev: 9, steps: 9 });
                if res != Ok(false) || env.disk.copies[d] != before {
                    env.note_violation(format!(
                        "Inv2: late checkpoint wrote to d{d} during close of w{w} ({res:?})"
                    ));
                }
                if env.restore_copy(w, 99, d).is_ok() {
                    env.note_violation(format!(
                        "Inv2: restore_copy succeeded on d{d} during close of w{w}"
                    ));
                }
                if env.adopt_binding(w, 99, d).is_ok() {
                    env.note_violation(format!(
                        "Inv2: adopt_binding succeeded on d{d} during close of w{w}"
                    ));
                }
                if let Some(ed) = self.editors[w][d] {
                    env.transfer_binding(w, ed.id, 999);
                    if env.bindings[w].get(&ed.id) != Some(&d) {
                        env.note_violation(format!(
                            "Inv2: transfer_binding moved frozen binding for d{d} in w{w}"
                        ));
                    }
                }
            }
        }
    }

    fn poll_with_interleave<T>(
        &mut self,
        w: usize,
        interleave: Option<(usize, Interruption)>,
        trace: &[Step],
        mut fut: Pin<Box<dyn Future<Output = T> + '_>>,
    ) -> T {
        if let Some((at_call, by)) = interleave {
            {
                let mut env = self.env.lock().unwrap();
                env.interleave_win = Some(w);
                env.host_calls = 0;
                env.pause_at_call = Some(at_call);
            }
            let mut cx = Context::from_waker(Waker::noop());
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(out) => {
                    let mut env = self.env.lock().unwrap();
                    self.last_host_calls = env.host_calls;
                    env.interleave_win = None;
                    env.pause_at_call = None;
                    out
                }
                Poll::Pending => {
                    {
                        let mut env = self.env.lock().unwrap();
                        env.interleave_win = None;
                        env.pause_at_call = None;
                    }
                    self.run_interruption(by, trace);
                    run_sync(fut)
                }
            }
        } else {
            {
                let mut env = self.env.lock().unwrap();
                env.interleave_win = Some(w);
                env.host_calls = 0;
                env.pause_at_call = None;
            }
            let out = run_sync(fut);
            let mut env = self.env.lock().unwrap();
            self.last_host_calls = env.host_calls;
            env.interleave_win = None;
            out
        }
    }

    fn run_action(
        &mut self,
        action: BaseAction,
        cut: Option<WriteCut>,
        interleave: Option<(usize, Interruption)>,
        charge_failure: bool,
        trace: &[Step],
    ) {
        let w = action.window();
        if let Some(c) = cut {
            if charge_failure {
                self.failures_used += 1;
            }
            if c.kind == CutKind::AppEnds {
                self.restarts_used += 1;
            }
        }
        if interleave.is_some() {
            self.interleaves_used += 1;
        }
        {
            let mut env = self.env.lock().unwrap();
            env.writes = 0;
            env.cut = cut;
            env.app_ended = false;
        }
        match action {
            BaseAction::Start(w) => {
                if self.windows[w].is_some() {
                    return;
                }
                let env = self.env.clone();
                let res = self.poll_with_interleave(w, interleave, trace, Box::pin(open_window_async(env, w)));
                if let Ok(win) = res {
                    self.windows[w] = Some(win);
                }
            }
            BaseAction::BeginRestore(w, d) => {
                let Some(mut win) = self.windows[w].take() else { return };
                self.tickets_used += 1;
                let res = {
                    let key = DRAW_KEYS[d];
                    let fut = Box::pin(async move {
                        let out = win.begin(key).await;
                        (win, out)
                    });
                    self.poll_with_interleave(w, interleave, trace, fut)
                };
                self.windows[w] = Some(res.0);
                if let Ok(ticket) = res.1 {
                    self.tickets[w] = Some((d, ticket));
                }
            }
            BaseAction::FinishRestore(w, d) => {
                let Some((td, ticket)) = self.tickets[w].take() else { return };
                if td != d {
                    self.tickets[w] = Some((td, ticket));
                    return;
                }
                let Some(mut win) = self.windows[w].take() else { return };
                let id = self.next_id;
                self.next_id += 1;
                let fut = Box::pin(async move {
                    let restored = win.restore(&ticket).await;
                    let out = match restored {
                        Ok(Some((dr, r, _))) => {
                            let _ = win.end(&ticket, Ok(id)).await;
                            Some((draw_idx(&dr.key), r))
                        }
                        Ok(None) => {
                            let _ = win.end_unsaved(&ticket).await;
                            None
                        }
                        Err(e) => {
                            let _ = win.end(&ticket, Err(e)).await;
                            None
                        }
                    };
                    (win, out)
                });
                let (win, out) = self.poll_with_interleave(w, interleave, trace, fut);
                self.windows[w] = Some(win);
                if let Some((rd, r)) = out {
                    self.editors[w][rd] = Some(EditorState { id, rev: r.rev, steps: r.steps, saved: false });
                }
            }
            BaseAction::RetryChoice(w, d) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let key = DRAW_KEYS[d];
                let fut = Box::pin(async move {
                    let _ = win.choose(key, RestoreChoice::Retry).await;
                    win
                });
                let win = self.poll_with_interleave(w, interleave, trace, fut);
                self.windows[w] = Some(win);
            }
            BaseAction::DiscardChoice(w, d) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let prev_owed = {
                    let mut env = self.env.lock().unwrap();
                    let prev = (env.oracle.drawings[d].owed_by[w], env.oracle.drawings[d].confirmed);
                    env.oracle.drawings[d].owed_by[w] = false;
                    if !env.oracle.drawings[d].is_owed() {
                        env.oracle.drawings[d].confirmed = None;
                    }
                    prev
                };
                let key = DRAW_KEYS[d];
                let fut = Box::pin(async move {
                    let res = win.choose(key, RestoreChoice::Discard).await;
                    (win, res)
                });
                let (win, res) = self.poll_with_interleave(w, interleave, trace, fut);
                let closed = res.is_ok() || win.pending_release.contains(key);
                self.windows[w] = Some(win);
                if closed {
                    self.editors[w][d] = None;
                } else {
                    let mut env = self.env.lock().unwrap();
                    env.oracle.drawings[d].owed_by[w] = prev_owed.0;
                    env.oracle.drawings[d].confirmed = prev_owed.1;
                }
            }
            BaseAction::EditCheckpoint(w, d, save) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let was_new = self.editors[w][d].is_none();
                let ed = match self.editors[w][d] {
                    Some(prev) => EditorState {
                        id: prev.id,
                        rev: (prev.rev + 1).min(MAX_EDITS),
                        steps: prev.steps + 1,
                        saved: save,
                    },
                    None => {
                        let id = self.next_id;
                        self.next_id += 1;
                        if self.env.lock().unwrap().bind(w, id, d).is_err() {
                            self.windows[w] = Some(win);
                            return;
                        }
                        EditorState { id, rev: 1, steps: 1, saved: save }
                    }
                };
                self.editors[w][d] = Some(ed);
                self.edits_used[d] = self.edits_used[d].saturating_add(1);
                let mut live = Vec::new();
                for di in 0..MAX_DRAWINGS {
                    if let Some(e) = self.editors[w][di] {
                        live.push(SessionDrawing { id: e.id, key: DRAW_KEYS[di].to_owned() });
                    }
                }
                let dr = SessionDrawing { id: ed.id, key: DRAW_KEYS[d].to_owned() };
                let cap = (dr, ModelCapture { id: ed.id, key_idx: d, rev: ed.rev, steps: ed.steps });
                let active = ed.id;
                let fut = Box::pin(async move {
                    let res = win.checkpoint(live, active, false, vec![cap]).await;
                    (win, res)
                });
                let (win, res) = self.poll_with_interleave(w, interleave, trace, fut);
                let has_guard = win.guards.contains_key(DRAW_KEYS[d]);
                self.windows[w] = Some(win);
                if res.is_ok() {
                    let mut env = self.env.lock().unwrap();
                    env.oracle.drawings[d].confirmed = Some((ed.rev, ed.steps));
                    env.oracle.drawings[d].owed_by[w] = true;
                } else if was_new && !has_guard {
                    self.editors[w][d] = None;
                    self.env.lock().unwrap().release_binding(w, ed.id);
                }
            }
            BaseAction::Close(w, d) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let prev_owed = {
                    let mut env = self.env.lock().unwrap();
                    let prev = (env.oracle.drawings[d].owed_by[w], env.oracle.drawings[d].confirmed);
                    env.oracle.drawings[d].owed_by[w] = false;
                    if !env.oracle.drawings[d].is_owed() {
                        env.oracle.drawings[d].confirmed = None;
                    }
                    prev
                };
                let key = DRAW_KEYS[d];
                let fut = Box::pin(async move {
                    let res = win.close(key).await;
                    (win, res)
                });
                let (win, res) = self.poll_with_interleave(w, interleave, trace, fut);
                let closed = res.is_ok() || win.pending_release.contains(key);
                self.windows[w] = Some(win);
                if closed {
                    self.editors[w][d] = None;
                } else {
                    let mut env = self.env.lock().unwrap();
                    env.oracle.drawings[d].owed_by[w] = prev_owed.0;
                    env.oracle.drawings[d].confirmed = prev_owed.1;
                }
            }
            BaseAction::Quit(w) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let mut live = Vec::new();
                let mut caps = Vec::new();
                for d in 0..MAX_DRAWINGS {
                    if let Some(ed) = self.editors[w][d] {
                        let dr = SessionDrawing { id: ed.id, key: DRAW_KEYS[d].to_owned() };
                        live.push(dr.clone());
                        caps.push((dr, ModelCapture { id: ed.id, key_idx: d, rev: ed.rev, steps: ed.steps }));
                    }
                }
                let active = live.first().map_or(0, |d| d.id);
                let fut = Box::pin(async move {
                    let res = win.checkpoint(live, active, true, caps).await;
                    (win, res)
                });
                let (win, res) = self.poll_with_interleave(w, interleave, trace, fut);
                let can_close = {
                    let env = self.env.lock().unwrap();
                    if res.is_ok() {
                        true
                    } else {
                        (0..MAX_DRAWINGS).all(|d| {
                            let Some(ed) = self.editors[w][d] else { return true };
                            if ed.saved {
                                return true;
                            }
                            let durable_listed = env.disk.lists[w]
                                .durable
                                .as_ref()
                                .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]));
                            let durable_copy = env.disk.copies[d]
                                .durable_slots
                                .iter()
                                .flatten()
                                .max_by_key(|s| s.seq)
                                .is_some_and(|s| s.rev == ed.rev && s.steps == ed.steps);
                            durable_listed && durable_copy
                        })
                    }
                };
                if res.is_ok() {
                    let mut env = self.env.lock().unwrap();
                    for d in 0..MAX_DRAWINGS {
                        if let Some(ed) = self.editors[w][d] {
                            env.oracle.drawings[d].confirmed = Some((ed.rev, ed.steps));
                            env.oracle.drawings[d].owed_by[w] = true;
                        }
                    }
                }
                if can_close {
                    drop(win);
                    self.kill_window(w);
                } else {
                    self.windows[w] = Some(win);
                }
            }
            BaseAction::Sweep(w) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let fut = Box::pin(async move {
                    win.sweep(true).await;
                    win
                });
                let win = self.poll_with_interleave(w, interleave, trace, fut);
                self.windows[w] = Some(win);
            }
        }
        let ended = {
            let mut env = self.env.lock().unwrap();
            self.last_writes = env.writes;
            env.cut = None;
            env.app_ended
        };
        if ended {
            self.kill_window(w);
        }
    }

    fn apply(&mut self, step: Step, trace: &[Step], check: bool) {
        match step {
            Step::Do { action, cut } => self.run_action(action, cut, None, true, trace),
            Step::Interleaved { action, at_call, by } => {
                self.run_action(action, None, Some((at_call, by)), true, trace);
            }
            Step::CrashProcess => {
                self.restarts_used += 1;
                for w in 0..MAX_WINDOWS {
                    self.kill_window(w);
                }
            }
            Step::CrashPower(mask) => {
                self.restarts_used += 1;
                let outcomes = power_outcomes(&self.env.lock().unwrap().disk);
                let (_, chosen) = outcomes.into_iter().find(|(m, _)| *m == mask).unwrap_or_else(|| {
                    (0, self.env.lock().unwrap().disk.clone())
                });
                self.env.lock().unwrap().disk = chosen;
                for w in 0..MAX_WINDOWS {
                    self.kill_window(w);
                }
            }
        }
        if check {
            self.check_window_invariants(trace);
        }
    }

    fn base_actions_for(&self, w: usize) -> Vec<BaseAction> {
        let mut actions = Vec::new();
        let env = self.env.lock().unwrap();
        if self.windows[w].is_none() {
            if w == 0 || self.windows[0].is_some() || env.disk.lists[1].visible.is_some() {
                actions.push(BaseAction::Start(w));
            }
            return actions;
        }
        let win = self.windows[w].as_ref().unwrap();
        if let Some((d, _)) = &self.tickets[w] {
            actions.push(BaseAction::FinishRestore(w, *d));
            return actions;
        }
        let live_keys = self.live_keys_of(w);
        let refs: Vec<&str> = live_keys.iter().map(String::as_str).collect();
        match win.next(&refs) {
            RecoveryStep::Attempt(dr) => {
                if self.tickets_used < MAX_TICKETS {
                    actions.push(BaseAction::BeginRestore(w, draw_idx(&dr.key)));
                }
            }
            RecoveryStep::Choose(choices) => {
                for (dr, _) in choices {
                    let d = draw_idx(&dr.key);
                    actions.push(BaseAction::RetryChoice(w, d));
                    actions.push(BaseAction::DiscardChoice(w, d));
                }
            }
            RecoveryStep::Busy | RecoveryStep::Done => {}
        }
        let listed: BTreeSet<String> = win.manifest().drawings.iter().map(|d| d.key.clone()).collect();
        for d in 0..MAX_DRAWINGS {
            if self.edits_used[d] < MAX_EDITS {
                let owned_by_other = env.guards[d].is_some_and(|g| g as usize != w)
                    || self.editors[1 - w][d].is_some();
                let key_taken = self.editors[w][d].is_none()
                    && (env.disk.copies[d].visible_retired
                        || env.disk.copies[d].durable_retired
                        || (0..MAX_WINDOWS).any(|ow| {
                            env.disk.lists[ow]
                                .visible
                                .as_ref()
                                .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
                                || env.disk.lists[ow]
                                    .durable
                                    .as_ref()
                                    .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
                        }));
                if !owned_by_other && !key_taken && !env.closing[w][d] && (d == 0 || self.edits_used[0] > 0) {
                    actions.push(BaseAction::EditCheckpoint(w, d, false));
                    if self.edits_used[d] == 1 {
                        actions.push(BaseAction::EditCheckpoint(w, d, true));
                    }
                }
            }
            if listed.contains(DRAW_KEYS[d]) && !env.closing[w][d] {
                actions.push(BaseAction::Close(w, d));
            }
        }
        if !listed.is_empty() || !win.durable || self.editors[w].iter().any(Option::is_some) {
            actions.push(BaseAction::Quit(w));
        }
        if env.disk.copies.iter().any(CopyDisk::has_any_bytes) {
            actions.push(BaseAction::Sweep(w));
        }
        actions
    }

    fn expand_into(
        &self,
        trace: &[Step],
        visited: &mut HashSet<Snapshot>,
        queue: &mut VecDeque<Vec<Step>>,
    ) {
        let can_fail = self.failures_used < MAX_FAILURES;
        let can_restart = self.restarts_used < MAX_RESTARTS;
        let can_interleave = self.interleaves_used < MAX_INTERLEAVES;

        let mut push_step = |step: Step| -> (usize, usize) {
            let mut next_trace = trace.to_vec();
            next_trace.push(step);
            let mut next_run = self.fork();
            next_run.apply(step, &next_trace, true);
            let (writes, calls) = (next_run.last_writes, next_run.last_host_calls);
            if visited.insert(next_run.snapshot()) {
                queue.push_back(next_trace);
            }
            (writes, calls)
        };

        for w in 0..MAX_WINDOWS {
            let other_w = 1 - w;
            let other_actions = if can_interleave { self.base_actions_for(other_w) } else { Vec::new() };
            for action in self.base_actions_for(w) {
                let (writes, calls) = push_step(Step::Do { action, cut: None });
                if can_fail {
                    for n in 1..=writes {
                        push_step(Step::Do { action, cut: Some(WriteCut { at: n, kind: CutKind::Refused }) });
                        push_step(Step::Do { action, cut: Some(WriteCut { at: n, kind: CutKind::Unconfirmed }) });
                        if can_restart {
                            push_step(Step::Do { action, cut: Some(WriteCut { at: n, kind: CutKind::AppEnds }) });
                        }
                    }
                }
                if can_interleave && calls > 1 {
                    for at_call in 2..=calls {
                        if let BaseAction::Close(cw, cd) = action {
                            push_step(Step::Interleaved {
                                action,
                                at_call,
                                by: Interruption::LateJob(cw, cd),
                            });
                        }
                        for &other in &other_actions {
                            if let (BaseAction::EditCheckpoint(aw, ad, _), BaseAction::EditCheckpoint(ow, od, _)) =
                                (action, other)
                                && ad == od
                                && self.editors[aw][ad].is_none()
                                && self.editors[ow][od].is_none()
                            {
                                continue;
                            }
                            if matches!(
                                other,
                                BaseAction::Start(_)
                                    | BaseAction::EditCheckpoint(_, _, false)
                                    | BaseAction::Close(_, _)
                                    | BaseAction::Quit(_)
                                    | BaseAction::Sweep(_)
                            ) {
                                push_step(Step::Interleaved {
                                    action,
                                    at_call,
                                    by: Interruption::Other(other),
                                });
                                if matches!(action, BaseAction::Sweep(_))
                                    && let BaseAction::EditCheckpoint(ow, od, false) = other
                                    && can_restart
                                    && self.editors[ow][od].is_none()
                                {
                                    push_step(Step::Interleaved {
                                        action,
                                        at_call,
                                        by: Interruption::OtherAppEnds(other, 2),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        let any_open = self.windows.iter().any(Option::is_some);
        if any_open && can_restart {
            push_step(Step::CrashProcess);
            let outcomes = power_outcomes(&self.env.lock().unwrap().disk);
            for (mask, _) in outcomes {
                push_step(Step::CrashPower(mask));
            }
        }
    }
}

struct ExploreStats {
    states: usize,
    max_depth: u8,
    seconds: f64,
}

fn explore(initial_disk: Disk, initial_oracle: Oracle, shared_lists: bool, depth_limit: u8) -> ExploreStats {
    let start = Instant::now();
    let mut visited: HashSet<Snapshot> = HashSet::new();
    let mut queue: VecDeque<Vec<Step>> = VecDeque::new();
    let initial = LiveRun::new(initial_disk.clone(), initial_oracle.clone(), shared_lists);
    visited.insert(initial.snapshot());
    queue.push_back(Vec::new());
    let mut max_depth = 0u8;

    while let Some(trace) = queue.pop_front() {
        let depth = trace.len() as u8;
        if depth > max_depth {
            max_depth = depth;
        }
        let run = LiveRun::replay(&initial_disk, &initial_oracle, &trace, shared_lists);
        let crashed = matches!(
            trace.last(),
            Some(
                Step::CrashProcess
                    | Step::CrashPower(_)
                    | Step::Do { cut: Some(WriteCut { kind: CutKind::AppEnds, .. }), .. }
                    | Step::Interleaved { by: Interruption::OtherAppEnds(_, _), .. }
            )
        );
        if crashed {
            let env = run.env.lock().unwrap();
            verify_recovery_after_crash(&env.disk, &env.oracle, shared_lists, &trace);
            if matches!(
                trace.last(),
                Some(
                    Step::Do { cut: Some(WriteCut { kind: CutKind::AppEnds, .. }), .. }
                        | Step::Interleaved { by: Interruption::OtherAppEnds(_, _), .. }
                )
            ) {
                for (_, p_disk) in power_outcomes(&env.disk) {
                    verify_recovery_after_crash(&p_disk, &env.oracle, shared_lists, &trace);
                }
            }
        }
        if depth >= depth_limit {
            continue;
        }
        run.expand_into(&trace, &mut visited, &mut queue);
    }
    ExploreStats {
        states: visited.len(),
        max_depth,
        seconds: start.elapsed().as_secs_f64(),
    }
}

#[test]
fn exhaustive_window_state_space_preserves_every_invariant_across_process_and_power_cuts() {
    let mut opaque_disk = Disk::default();
    for list in &mut opaque_disk.lists {
        list.busy_opaque = true;
    }
    let mut orphan_disk = Disk::default();
    let orphan_slot = Slot::from_mark(1, 1, 1, None);
    orphan_disk.copies[1].visible_slots[1] = Some(orphan_slot.clone());
    orphan_disk.copies[1].durable_slots[1] = Some(orphan_slot);
    orphan_disk.copies[1].visible_revs = 1u16 << 1;
    orphan_disk.copies[1].durable_revs = 1u16 << 1;
    let mut orphan_oracle = Oracle::default();
    orphan_oracle.drawings[1].written.insert((1, 1));

    let shared = explore(Disk::default(), Oracle::default(), true, MAX_DEPTH);
    let opaque = explore(opaque_disk, Oracle::default(), true, MAX_DEPTH);
    let orphan = explore(orphan_disk, orphan_oracle, true, ORPHAN_DEPTH);
    eprintln!(
        "model-check shared: {} states, depth {}, {:.2}s; opaque-busy: {} states, depth {}, {:.2}s; orphan: {} states, depth {}, {:.2}s",
        shared.states,
        shared.max_depth,
        shared.seconds,
        opaque.states,
        opaque.max_depth,
        opaque.seconds,
        orphan.states,
        orphan.max_depth,
        orphan.seconds,
    );
    assert!(shared.states >= 38_000, "shared-list model explored only {} states", shared.states);
    assert!(opaque.states >= 45_000, "opaque-busy model explored only {} states", opaque.states);
    assert!(orphan.states >= 300, "orphan-copy model explored only {} states", orphan.states);
}

#[derive(Clone, Default)]
struct MemMember {
    visible: Vec<u8>,
    durable: Option<Vec<u8>>,
    dirty: bool,
}

#[derive(Clone, Default)]
struct MemDisk {
    files: BTreeMap<String, MemMember>,
    writes: usize,
    last_head_flush: usize,
    cut: Option<WriteCut>,
}

#[derive(Clone, Default)]
struct MemTransport(Arc<Mutex<MemDisk>>);

impl MemTransport {
    fn copy(&self) -> Self {
        Self(Arc::new(Mutex::new(self.0.lock().unwrap().clone())))
    }

    fn restart(&self, keep_unflushed: bool) {
        let mut disk = self.0.lock().unwrap();
        if keep_unflushed {
            for m in disk.files.values_mut() {
                m.durable = Some(m.visible.clone());
                m.dirty = false;
            }
        } else {
            disk.files.retain(|_, m| m.durable.is_some());
            for m in disk.files.values_mut() {
                m.visible = m.durable.clone().unwrap();
                m.dirty = false;
            }
        }
        disk.cut = None;
    }
}

struct MemFile {
    disk: MemTransport,
    name: String,
}

impl RangeReader for MemFile {
    fn read(&self, offset: u64, length: usize, crc: Option<u32>, completion: ReadCompletion) {
        let disk = self.disk.0.lock().unwrap();
        let result = disk
            .files
            .get(&self.name)
            .and_then(|m| m.visible.get(offset as usize..offset as usize + length))
            .ok_or_else(|| "Incomplete read".to_string())
            .and_then(|bytes| {
                layer_core::tile_io::verify_crc(bytes, crc)?;
                Ok(Arc::<[u8]>::from(bytes))
            });
        drop(disk);
        completion.complete(result);
    }
}

impl StoreFile for MemFile {
    fn len(&self) -> FileFuture<'_, u64> {
        Box::pin(async { Ok(self.disk.0.lock().unwrap().files[&self.name].visible.len() as u64) })
    }
    fn read_at(&self, offset: u64, length: usize) -> FileFuture<'_, Arc<[u8]>> {
        Box::pin(async move {
            let disk = self.disk.0.lock().unwrap();
            disk.files[&self.name]
                .visible
                .get(offset as usize..offset as usize + length)
                .map(Arc::from)
                .ok_or_else(|| "Incomplete read".into())
        })
    }
    fn write_at<'a>(&'a self, offset: u64, bytes: &'a [u8]) -> FileFuture<'a, ()> {
        Box::pin(async move {
            let mut disk = self.disk.0.lock().unwrap();
            disk.writes += 1;
            if let Some(WriteCut { at, kind: CutKind::Refused }) = disk.cut && at == disk.writes {
                return Err("write refused".into());
            }
            let m = disk.files.get_mut(&self.name).unwrap();
            let end = offset as usize + bytes.len();
            if m.visible.len() < end {
                m.visible.resize(end, 0);
            }
            m.visible[offset as usize..end].copy_from_slice(bytes);
            m.dirty |= !bytes.is_empty();
            Ok(())
        })
    }
    fn flush(&self) -> FileFuture<'_, ()> {
        Box::pin(async move {
            let mut disk = self.disk.0.lock().unwrap();
            disk.writes += 1;
            if self.name.starts_with("head.") {
                disk.last_head_flush = disk.writes;
            }
            let fail = matches!(disk.cut, Some(WriteCut { at, kind: CutKind::Unconfirmed | CutKind::AppEnds }) if at == disk.writes);
            if fail {
                return Err("flush failed".into());
            }
            let m = disk.files.get_mut(&self.name).unwrap();
            if std::mem::take(&mut m.dirty) {
                m.durable = Some(m.visible.clone());
            }
            Ok(())
        })
    }
}

impl FileTransport for MemTransport {
    fn storage_facts(&self) -> FileFuture<'_, StorageFacts> {
        Box::pin(async {
            Ok(StorageFacts {
                scope: "model-conformance".into(),
                available_bytes: Some(1 << 40),
                epoch: StorageBudget::process().sample_epoch(),
            })
        })
    }
    fn open<'a>(&'a self, name: &'a str, access: FileAccess) -> FileFuture<'a, Arc<dyn StoreFile>> {
        Box::pin(async move {
            let mut disk = self.0.lock().unwrap();
            if disk.files.contains_key(name) == (access == FileAccess::Create) {
                return Err("file open conflict".into());
            }
            disk.files.entry(name.into()).or_default();
            Ok(Arc::new(MemFile { disk: self.clone(), name: name.into() }) as Arc<dyn StoreFile>)
        })
    }
    fn list<'a>(&'a self, directory: &'a str) -> FileFuture<'a, Vec<DirectoryEntry>> {
        Box::pin(async move {
            let disk = self.0.lock().unwrap();
            Ok(disk
                .files
                .keys()
                .filter_map(|name| {
                    let (parent, leaf) = name.rsplit_once('/').unwrap_or(("", name));
                    (parent == directory).then(|| DirectoryEntry { name: leaf.into(), directory: false })
                })
                .collect())
        })
    }
    fn remove<'a>(&'a self, name: &'a str) -> FileFuture<'a, Removal> {
        Box::pin(async move {
            let mut disk = self.0.lock().unwrap();
            disk.writes += 1;
            if let Some(WriteCut { at, kind: CutKind::Refused }) = disk.cut && at == disk.writes {
                return Err("remove refused".into());
            }
            disk.files.remove(name);
            Ok(Removal { scope: "model-conformance".into(), bytes: 0 })
        })
    }
}

fn real_capture(rev: u8, steps: u8) -> layer_core::package::session::EditorCapture {
    let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let target = document.working.target.unwrap();
    let make = |m: u8| {
        let tile = RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()), &vec![m; 256 * 256 * 4]).unwrap());
        RasterRevision::backed(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] }, tile)].into(), ..Default::default() })
    };
    *document.target_raster_mut(target).unwrap() = make(0);
    let mut editor = Editor::new(document);
    for s in 1..=steps {
        editor.perform(Edit::SetRaster { target, revision: make(rev * 10 + s) }).unwrap();
    }
    editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap()
}

fn count_undo_steps(mut editor: Editor) -> u8 {
    let mut steps = 0u8;
    while editor.undo().unwrap() {
        steps += 1;
    }
    steps
}

#[test]
fn stand_in_matches_real_session_store_across_writes_marks_takeover_and_destroy() {
    let cancel = AtomicBool::new(false);
    let open_real = |disk: &MemTransport| {
        let path = PathBuf::from(format!("mem-conform-{}", PortableId::random()));
        pollster::block_on(SessionStore::open_transport(path, Arc::new(disk.clone()), Arc::new(()), ReadCache::process()))
    };
    let read_real = |disk: &MemTransport| -> (bool, bool, Option<(u8, u8)>) {
        let readable = pollster::block_on(holds_checkpoint_io(disk)).unwrap_or(false);
        let claim = pollster::block_on(SessionStore::claim_sweep_transport(
            PathBuf::from(format!("mem-check-{}", PortableId::random())),
            Arc::new(disk.clone()),
            Arc::new(()),
        ))
        .unwrap();
        let deletable = match claim {
            SweepClaim::Claimed(store) => pollster::block_on(store.is_deletable()).unwrap_or(false),
            _ => false,
        };
        let loaded = open_real(disk).ok().and_then(|mut s| {
            pollster::block_on(s.load(ProjectLimits::default(), &cancel))
                .ok()
                .flatten()
                .map(|open| {
                    let rev = open.metadata.value["rev"].as_u64().unwrap() as u8;
                    let steps = count_undo_steps(open.editor);
                    (rev, steps)
                })
        });
        (readable, deletable, loaded)
    };
    let read_model = |copy: &CopyDisk| -> (bool, bool, Option<(u8, u8)>) {
        let readable = !copy.visible_retired
            && match copy.best_visible() {
                Ok(Some(slot)) => slot.mark.is_none(),
                Ok(None) => false,
                Err(_) => !copy.visible_retiring,
            };
        let deletable = copy.is_deletable();
        let loaded = if copy.visible_retired {
            None
        } else {
            copy.best_visible().ok().flatten().map(|s| (s.rev, s.steps))
        };
        (readable, deletable, loaded)
    };

    let real_disk = MemTransport::default();
    let mut real_store = open_real(&real_disk).unwrap();
    let mut model = ModelEnv::new(Disk::default(), Oracle::default(), true);
    model.guards[0] = Some(0);
    let m_list = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "d0".into() }], 1, false)
        .unwrap();
    model.disk.lists[0].visible = Some(m_list.clone());
    model.disk.lists[0].durable = Some(m_list);

    let cp1 = real_capture(1, 1);
    pollster::block_on(real_store.checkpoint(&cp1, serde_json::json!({ "rev": 1 }).into(), &cancel)).unwrap();
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 1, steps: 1 }).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after rev 1 checkpoint");

    let mut real_store = open_real(&real_disk).unwrap();
    let cp2 = real_capture(2, 2);
    pollster::block_on(real_store.checkpoint(&cp2, serde_json::json!({ "rev": 2 }).into(), &cancel)).unwrap();
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 2, steps: 2 }).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after rev 2 checkpoint");

    for cut_kind in [CutKind::Refused, CutKind::Unconfirmed] {
        let probe_real = real_disk.copy();
        probe_real.0.lock().unwrap().writes = 0;
        let mut s = open_real(&probe_real).unwrap();
        pollster::block_on(s.mark_unneeded()).unwrap();
        drop(s);
        let real_writes = probe_real.0.lock().unwrap().writes;

        for at in 1..=real_writes {
            let rd = real_disk.copy();
            let mut s = open_real(&rd).unwrap();
            rd.0.lock().unwrap().writes = 0;
            rd.0.lock().unwrap().cut = Some(WriteCut { at, kind: cut_kind });
            let mark_res = pollster::block_on(s.mark_unneeded());
            rd.0.lock().unwrap().cut = None;
            if mark_res.is_err() {
                let cp_after = real_capture(5, 5);
                pollster::block_on(s.checkpoint(&cp_after, serde_json::json!({ "rev": 5 }).into(), &cancel)).unwrap();
                drop(s);
                for keep in [true, false] {
                    let copy_rd = rd.copy();
                    copy_rd.restart(keep);
                    assert_eq!(
                        read_real(&copy_rd).2,
                        Some((5, 5)),
                        "checkpoint after failed mark ({cut_kind:?} @{at}, keep={keep}) must not be overruled by stale mark slot"
                    );
                }
                continue;
            }
            drop(s);
            for keep in [true, false] {
                let copy_rd = rd.copy();
                copy_rd.restart(keep);
                let (offered, deletable, loaded) = read_real(&copy_rd);
                assert!(!offered, "mark cut ({cut_kind:?} @{at}, keep={keep}) succeeded so marked copy is not offered");
                assert!(deletable, "mark cut ({cut_kind:?} @{at}, keep={keep}) succeeded so copy is deletable");
                assert_eq!(loaded, Some((2, 2)), "mark cut ({cut_kind:?} @{at}, keep={keep}) keeps rev 2 & 2 steps");
            }
        }
    }

    let mut real_store = open_real(&real_disk).unwrap();
    pollster::block_on(real_store.mark_unneeded()).unwrap();
    model.close_copy(0, 0, true).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after mark_unneeded both deletable & rev 2 readable");
    assert!(read_real(&real_disk).1, "marked copy is deletable");

    let mut real_store = open_real(&real_disk).unwrap();
    let cp3 = real_capture(3, 3);
    pollster::block_on(real_store.checkpoint(&cp3, serde_json::json!({ "rev": 3 }).into(), &cancel)).unwrap();
    model.closing[0][0] = false;
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 3, steps: 3 }).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "checkpoint clears mark in both");
    assert!(!read_real(&real_disk).1, "re-checkpointed copy is no longer deletable");

    let unflushed_real = real_disk.copy();
    let mut s = open_real(&unflushed_real).unwrap();
    let cp4 = real_capture(4, 4);
    let head_flush_at = {
        let probe = unflushed_real.copy();
        let mut ps = open_real(&probe).unwrap();
        probe.0.lock().unwrap().writes = 0;
        probe.0.lock().unwrap().last_head_flush = 0;
        pollster::block_on(ps.checkpoint(&cp4, serde_json::json!({ "rev": 4 }).into(), &cancel)).unwrap();
        drop(ps);
        probe.0.lock().unwrap().last_head_flush
    };
    unflushed_real.0.lock().unwrap().writes = 0;
    unflushed_real.0.lock().unwrap().cut = Some(WriteCut { at: head_flush_at, kind: CutKind::Unconfirmed });
    assert!(pollster::block_on(s.checkpoint(&cp4, serde_json::json!({ "rev": 4 }).into(), &cancel)).is_err());
    drop(s);
    let mut model_unflushed = ModelEnv::new(model.disk.clone(), Oracle::default(), true);
    model_unflushed.guards[0] = Some(0);
    model_unflushed.store_seq[0][0] = model.store_seq[0][0];
    model_unflushed.cut = Some(WriteCut { at: 2, kind: CutKind::Unconfirmed });
    assert!(model_unflushed.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 4, steps: 4 }).is_err());
    model_unflushed.cut = None;
    unflushed_real.0.lock().unwrap().cut = None;

    for keep in [true, false] {
        let rd = unflushed_real.copy();
        rd.restart(keep);
        let mut md = model_unflushed.disk.copies[0].clone();
        if !keep {
            md.visible_slots = md.durable_slots.clone();
            md.visible_revs = md.durable_revs;
        }
        assert_eq!(read_real(&rd), read_model(&md), "unflushed checkpoint restart keep={keep}");
    }

    let takeover_real = unflushed_real.copy();
    takeover_real.0.lock().unwrap().writes = 0;
    takeover_real.0.lock().unwrap().cut = Some(WriteCut { at: 1, kind: CutKind::Unconfirmed });
    let mut ts = open_real(&takeover_real).expect("takeover opens even when flush fails");
    let loaded_real = pollster::block_on(ts.load(ProjectLimits::default(), &cancel)).unwrap().unwrap();
    assert_eq!((loaded_real.metadata.value["rev"].as_u64().unwrap() as u8, count_undo_steps(loaded_real.editor)), (4, 4));
    drop(ts);
    let mut model_takeover = ModelEnv::new(model_unflushed.disk.clone(), Oracle::default(), true);
    model_takeover.guards[0] = Some(0);
    model_takeover.cut = Some(WriteCut { at: 1, kind: CutKind::Unconfirmed });
    let loaded_model = model_takeover.restore_copy(0, 1, 0).unwrap().unwrap().0;
    assert_eq!((loaded_model.rev, loaded_model.steps), (4, 4));
    takeover_real.restart(false);
    let mut md_lost = model_takeover.disk.copies[0].clone();
    md_lost.visible_slots = md_lost.durable_slots.clone();
    md_lost.visible_revs = md_lost.durable_revs;
    assert_eq!(read_real(&takeover_real), read_model(&md_lost), "failed takeover flush preserves older durable head on power loss");

    let mut real_store = open_real(&real_disk).unwrap();
    pollster::block_on(real_store.mark_unneeded()).unwrap();
    drop(real_store);
    model.close_copy(0, 0, true).unwrap();
    model.disk.lists[0].visible = Some(SessionManifest::default());
    model.disk.lists[0].durable = Some(SessionManifest::default());
    model.oracle.drawings[0].owed_by = [false; MAX_WINDOWS];
    model.list_gate = Some(0);

    let probe_destroy = real_disk.copy();
    probe_destroy.0.lock().unwrap().writes = 0;
    let SweepClaim::Claimed(ps) = pollster::block_on(SessionStore::claim_sweep_transport(
        PathBuf::from(format!("mem-dprobe-{}", PortableId::random())),
        Arc::new(probe_destroy.clone()),
        Arc::new(()),
    ))
    .unwrap() else { panic!("claimed") };
    pollster::block_on(ps.destroy()).unwrap();
    let destroy_writes = probe_destroy.0.lock().unwrap().writes;
    for at in 1..=destroy_writes {
        for kind in [CutKind::Refused, CutKind::Unconfirmed] {
            let rd = real_disk.copy();
            rd.0.lock().unwrap().writes = 0;
            rd.0.lock().unwrap().cut = Some(WriteCut { at, kind });
            let SweepClaim::Claimed(s) = pollster::block_on(SessionStore::claim_sweep_transport(
                PathBuf::from(format!("mem-dcut-{}", PortableId::random())),
                Arc::new(rd.clone()),
                Arc::new(()),
            ))
            .unwrap() else { panic!("claimed") };
            let _ = pollster::block_on(s.destroy());
            rd.0.lock().unwrap().cut = None;
            for keep in [true, false] {
                let copy_rd = rd.copy();
                copy_rd.restart(keep);
                let SweepClaim::Claimed(s2) = pollster::block_on(SessionStore::claim_sweep_transport(
                    PathBuf::from(format!("mem-dfinish-{}", PortableId::random())),
                    Arc::new(copy_rd.clone()),
                    Arc::new(()),
                ))
                .unwrap() else { panic!("claimed") };
                if pollster::block_on(s2.is_deletable()).unwrap() {
                    pollster::block_on(s2.destroy()).unwrap();
                }
                assert_eq!(read_real(&copy_rd), (false, false, None), "destroy cut ({kind:?} @{at}, keep={keep}) finishes cleanly on retry");
            }
        }
    }

    let claim = pollster::block_on(SessionStore::claim_sweep_transport(
        PathBuf::from(format!("mem-destroy-{}", PortableId::random())),
        Arc::new(real_disk.clone()),
        Arc::new(()),
    ))
    .unwrap();
    let SweepClaim::Claimed(store) = claim else { panic!("claimed for destroy") };
    pollster::block_on(store.destroy()).unwrap();
    model.destroy_claimed(0, 0).unwrap();
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after destroy both retired & non-deletable");
    assert_eq!(read_real(&real_disk), (false, false, None));
}
