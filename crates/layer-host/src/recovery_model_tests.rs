use super::{ClaimedWindow, CopyOps, ListCheck, Pending, RecoveryWindow, ReopenQuery, SweepHost, SweepTarget, WindowHost};
use crate::session_stores::CloseEnd;
use layer_core::package::session_store::{CopyOffer, HeadMark, Refusal, SessionStore, StoreHint, SweepClaim, holds_checkpoint_io, store_hint_io};
use layer_core::package::storage_budget::{StorageBudget, StorageFacts};
use layer_core::package::store_io::{DirectoryEntry, FileAccess, FileFuture, FileTransport, Removal, StoreFile};
use layer_core::tile_io::{RangeReader, ReadCache, ReadCompletion};
use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
use layer_core::{Document, DocumentNames, Edit, Editor, PortableId, ProjectLimits};
use layer_ui::session_recovery::{MAX_SESSION_DRAWINGS, MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing, SessionManifest};
use layer_ui::{DestinationFingerprint, DocumentLocation, DocumentOrigin};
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
const MAX_REOPENS: u8 = 2;
const MAX_DEPTH: u8 = 7;
const ORPHAN_DEPTH: u8 = 5;
const KEEP_DEPTH: u8 = 6;
const QUEUED_DEPTH: u8 = 5;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ModelMark {
    Unneeded,
    Saved { file_id: u8, at_ms: u64 },
    Discarded { at_ms: u64 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ModelStacks {
    content: u8,
    undo: [u8; 4],
    undo_len: u8,
    redo: [u8; 4],
    redo_len: u8,
}

impl ModelStacks {
    fn from_slices(content: u8, undo: &[u8], redo: &[u8]) -> Self {
        let mut s = Self { content, undo: [0; 4], undo_len: undo.len() as u8, redo: [0; 4], redo_len: redo.len() as u8 };
        for (i, &v) in undo.iter().enumerate() { s.undo[i] = v; }
        for (i, &v) in redo.iter().enumerate() { s.redo[i] = v; }
        s
    }

    fn has_steps(self) -> bool {
        self.undo_len > 0 || self.redo_len > 0
    }

    fn with_edit(mut self, token: u8) -> Self {
        if (self.undo_len as usize) < 4 {
            self.undo[self.undo_len as usize] = token;
            self.undo_len += 1;
        }
        self.redo = [0; 4];
        self.redo_len = 0;
        self.content = token;
        self
    }

    fn with_undo(mut self) -> Self {
        if self.undo_len > 0 && (self.redo_len as usize) < 4 {
            self.undo_len -= 1;
            let popped = self.undo[self.undo_len as usize];
            self.undo[self.undo_len as usize] = 0;
            self.redo[self.redo_len as usize] = popped;
            self.redo_len += 1;
            self.content = if self.undo_len > 0 { self.undo[(self.undo_len - 1) as usize] } else { 0 };
        }
        self
    }

    fn digest(self) -> u64 {
        let mut h = self.content as u64;
        h = h.wrapping_mul(131).wrapping_add(self.undo_len as u64);
        for v in self.undo { h = h.wrapping_mul(131).wrapping_add(v as u64); }
        h = h.wrapping_mul(131).wrapping_add(self.redo_len as u64);
        for v in self.redo { h = h.wrapping_mul(131).wrapping_add(v as u64); }
        h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SavedFile {
    content: u8,
    file_id: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ExpectedPutAway {
    rev: u8,
    stacks: ModelStacks,
    file: SavedFile,
    place: u8,
    settled: bool,
}

fn model_gen(rev: u8, stacks: ModelStacks, place: u8) -> PortableId {
    let hi = (1u64 << 16) | ((rev as u64) << 8) | (place as u64);
    let lo = stacks.digest();
    format!("{hi:016x}{lo:016x}").parse().unwrap()
}

fn model_fp(file_id: u8) -> DestinationFingerprint {
    DestinationFingerprint { bytes: file_id as u64 + 1, sha256: format!("{file_id:064x}") }
}

fn model_loc(place: u8) -> DocumentLocation {
    DocumentLocation { uri: format!("model:file-{place}.capy"), name: format!("file-{place}.capy") }
}

fn saved_file_for(content: u8) -> SavedFile {
    SavedFile { content, file_id: content.max(1) }
}

fn edit_token(d: usize, rev: u8) -> u8 {
    (((d as u8) + 1) << 4) | (rev & 0x07)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slot {
    seq: u64,
    rev: u8,
    stacks: ModelStacks,
    place: u8,
    mark: Option<ModelMark>,
}

impl Slot {
    fn new(seq: u64, rev: u8, stacks: ModelStacks, place: u8, mark: Option<ModelMark>) -> Self {
        Self { seq, rev, stacks, place, mark }
    }
    fn generation(&self) -> PortableId {
        model_gen(self.rev, self.stacks, self.place)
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
    durable_preview: bool,
    visible_preview: bool,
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
            && !self.visible_preview
            && !self.corrupt_visible
    }

    fn has_any_bytes(&self) -> bool {
        !self.is_minimal_terminal()
            && (self.visible_retired
                || self.visible_slots.iter().any(Option::is_some)
                || self.visible_revs != 0
                || self.visible_retiring
                || self.visible_preview
                || self.corrupt_visible)
    }

    fn store_hint(&self) -> StoreHint {
        if !self.has_any_bytes() {
            return StoreHint::Keep;
        }
        if self.visible_retired || self.visible_retiring {
            return StoreHint::Deletable;
        }
        match self.best_visible() {
            Ok(None) if self.visible_revs == 0 => StoreHint::Deletable,
            Ok(None) => StoreHint::Keep,
            Ok(Some(slot)) => match slot.mark {
                Some(ModelMark::Unneeded) => StoreHint::Unneeded,
                Some(ModelMark::Saved { file_id, at_ms }) => {
                    let fp = model_fp(file_id);
                    StoreHint::Saved { generation: slot.generation(), at_ms, bytes: fp.bytes, sha256: fp.sha256 }
                }
                Some(ModelMark::Discarded { at_ms }) => StoreHint::Discarded { generation: slot.generation(), at_ms },
                None => StoreHint::Keep,
            },
            Err(_) => StoreHint::Keep,
        }
    }

    fn is_deletable(&self) -> bool {
        matches!(self.store_hint(), StoreHint::Deletable | StoreHint::Unneeded)
    }

    fn durable_marked_for(&self, rev: u8, stacks: ModelStacks) -> bool {
        self.durable_slots.iter().all(|slot| {
            slot.as_ref().is_some_and(|s| s.rev == rev && s.stacks == stacks && s.mark.is_some())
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
    saved_files: [Option<SavedFile>; MAX_DRAWINGS],
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct DrawingOracle {
    confirmed: Option<(u8, ModelStacks)>,
    written: BTreeSet<(u8, ModelStacks)>,
    owed_by: [bool; MAX_WINDOWS],
    put_away: Option<ExpectedPutAway>,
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
    stacks: ModelStacks,
    saved: bool,
    place: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ModelCapture {
    id: u64,
    key_idx: usize,
    rev: u8,
    stacks: ModelStacks,
    place: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ModelKeep {
    rev: u8,
    stacks: ModelStacks,
    place: u8,
    file_id: u8,
    at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ModelPutAway {
    id: u64,
    d: usize,
    keep: ModelKeep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ModelRestored {
    rev: u8,
    stacks: ModelStacks,
    place: u8,
    file_id: Option<u8>,
}

#[derive(Clone)]
struct ModelEnv {
    disk: Disk,
    guards: [Option<u8>; MAX_DRAWINGS],
    window_locks: [bool; MAX_WINDOWS],
    list_gate: Option<u8>,
    bindings: [BTreeMap<u64, usize>; MAX_WINDOWS],
    put_aways: [Vec<ModelPutAway>; MAX_WINDOWS],
    removed_from_w: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    closing: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    mark_queued: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    store_seq: [[u64; MAX_DRAWINGS]; MAX_WINDOWS],
    store_unflushed: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    next_binding_id: u64,
    entry_binding: [[Option<u64>; MAX_DRAWINGS]; MAX_WINDOWS],
    entry_owned: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    live_writer: [Option<u64>; MAX_DRAWINGS],
    held_picture: [Option<u64>; MAX_DRAWINGS],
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
            put_aways: Default::default(),
            removed_from_w: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            closing: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            mark_queued: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            store_seq: [[0; MAX_DRAWINGS]; MAX_WINDOWS],
            store_unflushed: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            next_binding_id: 1,
            entry_binding: [[None; MAX_DRAWINGS]; MAX_WINDOWS],
            entry_owned: [[false; MAX_DRAWINGS]; MAX_WINDOWS],
            live_writer: [None; MAX_DRAWINGS],
            held_picture: [None; MAX_DRAWINGS],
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

    fn ensure_entry(&mut self, w: usize, d: usize, owned: bool) -> u64 {
        let bid = match self.entry_binding[w][d] {
            Some(bid) => bid,
            None => {
                let bid = self.next_binding_id;
                self.next_binding_id += 1;
                self.entry_binding[w][d] = Some(bid);
                bid
            }
        };
        if owned {
            self.entry_owned[w][d] = true;
        }
        bid
    }

    fn claim_writer(&mut self, w: usize, d: usize) -> Result<u64, String> {
        let bid = self.ensure_entry(w, d, false);
        if self.live_writer[d].is_some_and(|live| live != bid) {
            return Err("Recovery drawing is already open".into());
        }
        self.live_writer[d] = Some(bid);
        Ok(bid)
    }

    fn forget_entry(&mut self, w: usize, d: usize) {
        if !self.closing[w][d] && !self.bindings[w].values().any(|&bd| bd == d) {
            let old = self.entry_binding[w][d].take();
            let owned = std::mem::take(&mut self.entry_owned[w][d]);
            if old.is_some() && self.live_writer[d] == old && (owned || self.held_picture[d] != old) {
                self.live_writer[d] = None;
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
        self.ensure_entry(w, d, true);
        self.bindings[w].insert(id, d);
        Ok(())
    }

    fn adopt_binding(&mut self, w: usize, id: u64, d: usize) -> Result<(), String> {
        if self.closing[w][d] || self.bindings[w].get(&id).is_some_and(|&prev| self.closing[w][prev]) {
            return Err("This drawing is closing".into());
        }
        self.ensure_entry(w, d, true);
        let prev = self.bindings[w].insert(id, d);
        if let Some(prev) = prev {
            self.forget_entry(w, prev);
        }
        Ok(())
    }

    fn transfer_binding(&mut self, w: usize, from: u64, to: u64) -> Result<(), String> {
        let Some(&d) = self.bindings[w].get(&from) else { return Err("Drawing storage binding is missing".into()); };
        if self.closing[w][d] || self.bindings[w].get(&to).is_some_and(|&prev| self.closing[w][prev]) {
            return Err("This drawing is closing".into());
        }
        if self.bindings[w].contains_key(&to) {
            return Err("Drawing storage identity is already in use".into());
        }
        self.bindings[w].remove(&from);
        self.bindings[w].insert(to, d);
        Ok(())
    }

    fn release_binding(&mut self, w: usize, id: u64) {
        if self.bindings[w].get(&id).is_some_and(|&d| self.closing[w][d]) {
            return;
        }
        if let Some(d) = self.bindings[w].remove(&id) {
            self.forget_entry(w, d);
        }
    }

    fn release_key(&mut self, w: usize, d: usize) {
        self.bindings[w].retain(|_, &mut bound| bound != d);
        self.closing[w][d] = false;
        self.mark_queued[w][d] = false;
        self.forget_entry(w, d);
    }

    fn put_away(&mut self, w: usize, from: u64, to: u64, keep: ModelKeep) -> Result<usize, String> {
        let Some(&d) = self.bindings[w].get(&from) else { return Err("Drawing storage binding is missing".into()); };
        self.transfer_binding(w, from, to)?;
        self.put_aways[w].push(ModelPutAway { id: to, d, keep });
        Ok(d)
    }

    fn write_list(&mut self, w: usize, manifest: &SessionManifest) -> Result<(), String> {
        if let Some(prev) = &self.disk.lists[w].visible
            && prev != manifest
            && manifest.generation <= prev.generation
        {
            return Err("Stale session publication".into());
        }
        for dr in &manifest.drawings {
            let d = draw_idx(&dr.key);
            if self.removed_from_w[w][d] {
                self.note_violation(format!(
                    "Inv6: w{w} wrote d{d} back into W after confirmed removal without a new opening claiming it"
                ));
            }
        }
        let prev_durable_keys: BTreeSet<String> = self.disk.lists[w]
            .durable
            .iter()
            .flat_map(|m| m.drawings.iter().map(|d| d.key.clone()))
            .collect();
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
                    Ok(Some(slot)) => copy.durable_marked_for(slot.rev, slot.stacks),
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
        )?;
        for dropped in prev_durable_keys.difference(&next_keys) {
            self.removed_from_w[w][draw_idx(dropped)] = true;
        }
        Ok(())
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
        self.claim_writer(w, d)?;
        let seq = if self.store_unflushed[w][d] {
            self.store_seq[w][d]
        } else {
            self.disk.copies[d].best_visible().ok().flatten().map_or(0, |s| s.seq)
        };
        let next_seq = seq + 1;
        let slot_idx = (next_seq % 2) as usize;
        let slot = Slot::new(next_seq, cap.rev, cap.stacks, cap.place, None);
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
                env.oracle.drawings[d].written.insert((cap.rev, cap.stacks));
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

    fn restore_copy(&mut self, w: usize, binding: u64, d: usize) -> Result<Option<ModelRestored>, String> {
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.bind(w, binding, d)?;
        self.claim_writer(w, d)?;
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
        Ok(Some(ModelRestored { rev: slot.rev, stacks: slot.stacks, place: slot.place, file_id: None }))
    }

    fn reopen_copy(&mut self, w: usize, binding: u64, d: usize, expected_gen: PortableId, file: &DestinationFingerprint) -> Result<Option<ModelRestored>, String> {
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.bind(w, binding, d)?;
        self.claim_writer(w, d)?;
        if self.disk.copies[d].visible_retired {
            return Ok(None);
        }
        let Some(slot) = self.disk.copies[d].best_visible().map_err(str::to_owned)?.cloned() else {
            return Ok(None);
        };
        if self.disk.copies[d].visible_revs & (1u16 << slot.rev) == 0 {
            self.note_violation(format!("reopen lost data for visible rev {} of d{d}", slot.rev));
            return Err("Missing rev data".into());
        }
        let Some(ModelMark::Saved { file_id, .. }) = slot.mark else {
            return Ok(None);
        };
        if slot.generation() != expected_gen || model_fp(file_id) != *file || !slot.stacks.has_steps() {
            return Ok(None);
        }
        self.removed_from_w[w][d] = false;
        Ok(Some(ModelRestored { rev: slot.rev, stacks: slot.stacks, place: slot.place, file_id: Some(file_id) }))
    }

    fn close_copy(&mut self, w: usize, d: usize, end: CloseEnd<ModelKeep>) -> Result<(), String> {
        if self.closing[w][d] {
            return Err("This drawing is closing".into());
        }
        self.closing[w][d] = true;
        self.mark_queued[w][d] = true;
        let result = match end {
            CloseEnd::Release => Ok(()),
            CloseEnd::Unneeded => self.mark_unneeded_inner(w, d),
            CloseEnd::Keep(keep) => self.checkpoint_marked_inner(w, d, *keep),
            CloseEnd::Discard { .. } => unreachable!("the model discards only through the question"),
        };
        if result.is_err() {
            self.closing[w][d] = false;
            self.mark_queued[w][d] = false;
        }
        result
    }

    fn checkpoint_marked_inner(&mut self, w: usize, d: usize, keep: ModelKeep) -> Result<(), String> {
        if self.guards[d] != Some(w as u8) {
            self.note_violation(format!("Inv2: w{w} wrote Keep to d{d} without holding guard {:?}", self.guards[d]));
            return Err("Missing guard".into());
        }
        let durable_names_d = self.disk.lists[w]
            .durable
            .as_ref()
            .is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]));
        if !durable_names_d {
            self.note_violation(format!("Inv3: w{w} wrote Keep rev {} to d{d} without confirmed W naming it", keep.rev));
            return Err("Unconfirmed W".into());
        }
        if self.disk.copies[d].visible_retired {
            return Err("Retired copy".into());
        }
        self.claim_writer(w, d)?;
        let mut base = if self.store_unflushed[w][d] {
            self.store_seq[w][d]
        } else {
            self.disk.copies[d].best_visible().ok().flatten().map_or(0, |s| s.seq)
        };
        if self.disk.copies[d].visible_retiring {
            self.do_write(
                |env| env.disk.copies[d].visible_retiring = false,
                |env| env.disk.copies[d].durable_retiring = false,
            )?;
        }
        let same_rev = !self.store_unflushed[w][d]
            && self.disk.copies[d].best_visible().ok().flatten().is_some_and(|s| s.rev == keep.rev && s.stacks == keep.stacks && s.place == keep.place);
        if !same_rev {
            self.do_write(
                |env| env.disk.copies[d].visible_revs |= 1u16 << keep.rev,
                |env| env.disk.copies[d].durable_revs |= 1u16 << keep.rev,
            )?;
        } else if base > 0 {
            let idx = (base % 2) as usize;
            if self.disk.copies[d].visible_slots[idx] != self.disk.copies[d].durable_slots[idx] {
                match self.do_write(
                    |_| {},
                    |env| env.disk.copies[d].durable_slots[idx] = env.disk.copies[d].visible_slots[idx].clone(),
                ) {
                    Ok(()) => {}
                    Err(e) if e == APP_ENDED => return Err(e),
                    Err(_) => { base -= 1; }
                }
            }
        }
        let mark = Some(ModelMark::Saved { file_id: keep.file_id, at_ms: keep.at_ms });
        let s1 = Slot::new(base + 1, keep.rev, keep.stacks, keep.place, mark);
        let s2 = Slot::new(base + 2, keep.rev, keep.stacks, keep.place, mark);
        let i1 = ((base + 1) % 2) as usize;
        let i2 = ((base + 2) % 2) as usize;
        self.store_seq[w][d] = base;
        self.store_unflushed[w][d] = true;
        self.do_write(
            |env| {
                env.disk.copies[d].visible_slots[i1] = Some(s1.clone());
                env.disk.copies[d].corrupt_visible = false;
                env.oracle.drawings[d].written.insert((keep.rev, keep.stacks));
            },
            |env| {
                env.disk.copies[d].durable_slots[i1] = Some(s1.clone());
                env.disk.copies[d].corrupt_durable = false;
            },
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

    fn mark_unneeded_inner(&mut self, w: usize, d: usize) -> Result<(), String> {
        if self.disk.copies[d].visible_retired {
            return Ok(());
        }
        if self.live_writer[d].is_some_and(|live| self.entry_binding[w][d] != Some(live)) {
            return Err("Recovery drawing is already open".into());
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
                let s1 = Slot::new(base + 1, slot.rev, slot.stacks, slot.place, Some(ModelMark::Unneeded));
                let s2 = Slot::new(base + 2, slot.rev, slot.stacks, slot.place, Some(ModelMark::Unneeded));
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
            Ok(None) if self.disk.copies[d].visible_revs == 0 => Ok(()),
            Ok(None) | Err(_) => {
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
        if self.disk.copies[d].visible_revs != 0 || self.disk.copies[d].visible_preview || self.disk.copies[d].corrupt_visible {
            self.do_write(
                |env| {
                    env.disk.copies[d].visible_revs = 0;
                    env.disk.copies[d].visible_preview = false;
                    env.disk.copies[d].corrupt_visible = false;
                },
                |env| {
                    env.disk.copies[d].durable_revs = 0;
                    env.disk.copies[d].durable_preview = false;
                    env.disk.copies[d].corrupt_durable = false;
                },
            )?;
        }
        Ok(())
    }

    fn write_preview_claimed(&mut self, w: usize, d: usize) -> Result<(), String> {
        if self.guards[d] != Some(w as u8) {
            self.note_violation(format!("Preview: w{w} wrote preview to d{d} without guard {:?}", self.guards[d]));
        }
        if self.list_gate != Some(w as u8) {
            self.note_violation(format!("Preview: w{w} wrote preview to d{d} without list gate"));
        }
        if !matches!(self.disk.copies[d].store_hint(), StoreHint::Discarded { .. }) {
            self.note_violation(format!("Preview: w{w} wrote preview to non-discarded d{d}"));
        }
        for idx in 0..MAX_WINDOWS {
            if idx != w && !self.shared_lists { continue; }
            if self.disk.lists[idx].visible.as_ref().is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
                || self.disk.lists[idx].durable.as_ref().is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
            {
                self.note_violation(format!("Preview: w{w} wrote preview to listed d{d}"));
            }
        }
        let before = (self.disk.copies[d].visible_slots.clone(), self.disk.copies[d].durable_slots.clone());
        let res = self.do_write(
            |env| env.disk.copies[d].visible_preview = true,
            |env| env.disk.copies[d].durable_preview = true,
        );
        if (self.disk.copies[d].visible_slots.clone(), self.disk.copies[d].durable_slots.clone()) != before {
            self.note_violation(format!("Preview: w{w} changed head of d{d}"));
        }
        res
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

    fn discarded_at(&self) -> Pending<'_, Result<Option<u64>, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, self.d);
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let locked = env.lock().unwrap();
            if locked.app_ended { return Err(APP_ENDED.into()); }
            Ok(match locked.disk.copies[d].store_hint() { StoreHint::Discarded { at_ms, .. } => Some(at_ms), _ => None })
        })
    }

    fn write_preview<'a>(&'a self, _preview: &'a layer_core::package::preview::Preview) -> Pending<'a, Result<(), String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, self.d);
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            self.env.lock().unwrap().write_preview_claimed(w, d)
        })
    }
}

struct ModelHost {
    env: Arc<Mutex<ModelEnv>>,
    w: usize,
}

impl CopyOps for ModelHost {
    type Capture = (SessionDrawing, ModelCapture);
    type Keep = ModelKeep;
    type Restored = ModelRestored;

    fn restored_place(restored: &Self::Restored) -> (Option<DocumentLocation>, Option<DocumentOrigin>) {
        (Some(model_loc(restored.place)), None)
    }

    fn check_captures(&self, live: &[SessionDrawing], captures: &[Self::Capture]) -> Result<(), String> {
        let env = self.env.lock().unwrap();
        let mut seen = BTreeSet::new();
        for (drawing, _) in captures {
            if !live.contains(drawing) || !seen.insert(drawing.key.as_str()) {
                return Err("Duplicate or non-live capture".into());
            }
        }
        for drawing in live {
            if !env.bindings[self.w].values().any(|&bound| bound == draw_idx(&drawing.key)) {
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
            let (mut saved, mut first_error) = (BTreeSet::new(), None);
            for (drawing, cap) in captures {
                let wrote = if !locked.bindings[w].values().any(|&bound| bound == cap.key_idx) {
                    Err("Unbound live drawing".into())
                } else {
                    locked.write_capture(w, cap)
                };
                match wrote {
                    Ok(true) => { saved.insert(drawing.key); }
                    Ok(false) => {}
                    Err(error) if error == APP_ENDED => return Err(error),
                    Err(error) => { first_error.get_or_insert(error); }
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
            if clean_exit && live.iter().any(|d| !saved.contains(&d.key)) {
                return Err("The latest drawing changes were not saved before closing".into());
            }
            Ok(())
        })
    }

    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<Option<Self::Restored>, Refusal>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().restore_copy(w, binding, d).map_err(Refusal::from)
        })
    }

    fn duplicate_copy<'a>(&'a self, _: u64, _: &'a str, _: CopyOffer) -> Pending<'a, Result<Self::Restored, Refusal>> {
        unreachable!("the model never refuses a whole drawing")
    }

    fn reopen_copy<'a>(&'a self, binding: u64, key: &'a str, expected_gen: PortableId, file: &'a DestinationFingerprint) -> Pending<'a, Result<Option<Self::Restored>, String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        let file = file.clone();
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().reopen_copy(w, binding, d, expected_gen, &file)
        })
    }

    fn close_copy<'a>(&'a self, key: &'a str, end: CloseEnd<Self::Keep>) -> Pending<'a, Result<(), String>> {
        let env = self.env.clone();
        let (w, d) = (self.w, draw_idx(key));
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            env.lock().unwrap().close_copy(w, d, end)
        })
    }

    fn put_aways(&self, min_id: u64) -> Vec<(u64, String, Self::Keep)> {
        let locked = self.env.lock().unwrap();
        locked.put_aways[self.w]
            .iter()
            .filter(|p| p.id >= min_id)
            .map(|p| (p.id, DRAW_KEYS[p.d].to_owned(), p.keep))
            .collect()
    }

    fn finish_put_away(&self, id: u64) {
        let mut env = self.env.lock().unwrap();
        if let Some(pos) = env.put_aways[self.w].iter().position(|p| p.id == id) {
            let d = env.put_aways[self.w].remove(pos).d;
            env.oracle.drawings[d].owed_by[self.w] = false;
            if !env.oracle.drawings[d].is_owed() {
                env.oracle.drawings[d].confirmed = None;
            }
            if let Some(expected) = &mut env.oracle.drawings[d].put_away {
                expected.settled = true;
            }
        }
        env.release_binding(self.w, id);
    }

    fn finish_restore(&self, binding: u64, live: Option<u64>) {
        let mut env = self.env.lock().unwrap();
        match live {
            Some(live) => { let _ = env.transfer_binding(self.w, binding, live); }
            None => env.release_binding(self.w, binding),
        }
    }

    fn has_key(&self, key: &str) -> bool {
        let d = draw_idx(key);
        self.env.lock().unwrap().entry_binding[self.w][d].is_some()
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

    fn unlisted_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> {
        let env = self.env.clone();
        let w = self.w;
        let skip = skip.clone();
        Box::pin(async move {
            PausePoint::new(env.clone(), w).await;
            let locked = env.lock().unwrap();
            if locked.app_ended {
                return Err(APP_ENDED.into());
            }
            let heads = (0..MAX_DRAWINGS)
                .filter(|&d| !skip.contains(DRAW_KEYS[d]) && locked.disk.copies[d].has_any_bytes())
                .map(|d| (DRAW_KEYS[d].to_owned(), locked.disk.copies[d].store_hint()))
                .collect();
            Ok(heads)
        })
    }

    fn place_still_holds(&self, location: Option<&DocumentLocation>, _origin: Option<&DocumentOrigin>, query: &ReopenQuery) -> bool {
        let Some(loc) = location else { return false };
        let Some(place) = (0..MAX_DRAWINGS as u8).find(|&p| model_loc(p) == *loc) else { return false };
        self.env.lock().unwrap().disk.saved_files[place as usize].is_some_and(|sf| model_fp(sf.file_id) == query.file)
    }
}

impl SweepHost for ModelHost {
    type SweepClaim = ModelSweepClaim;
    type ListGate = ModelListGate;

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
            if locked.guards[d].is_some() || locked.live_writer[d].is_some() {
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
enum ReopenEnd {
    Adopt,
    CancelBeforeInsert,
    CancelAfterInsert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BaseAction {
    Start(usize),
    BeginRestore(usize, usize),
    FinishRestore(usize, usize),
    RetryChoice(usize, usize),
    DiscardChoice(usize, usize),
    QueueCheckpoint(usize, usize, bool),
    QueueClose(usize, usize),
    CommitPutAway(usize, usize),
    QueueReopen(usize, usize),
    RunLane(usize),
    FinishReopen(usize, usize, ReopenEnd),
    HoldPicture(usize, usize),
    WritePreview(usize, usize, u64),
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
            | Self::QueueCheckpoint(w, _, _)
            | Self::QueueClose(w, _)
            | Self::CommitPutAway(w, _)
            | Self::QueueReopen(w, _)
            | Self::RunLane(w)
            | Self::FinishReopen(w, _, _)
            | Self::HoldPicture(w, _)
            | Self::WritePreview(w, _, _)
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
    OwnerCommitPutAway(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum QueuedJob {
    Checkpoint {
        req_id: u64,
        live: Vec<(u64, usize)>,
        active: u64,
        captures: Vec<ModelCapture>,
        edited_d: usize,
        was_new: bool,
        cutoff: u64,
    },
    CloseUnneeded {
        req_id: u64,
        d: usize,
        binding: u64,
        cutoff: u64,
    },
    Settle {
        req_id: u64,
        d: usize,
        cutoff: u64,
    },
    Reopen {
        req_id: u64,
        d: usize,
        file_id: u8,
        place: u8,
        cutoff: u64,
    },
}

impl QueuedJob {
    fn req_id(&self) -> u64 {
        match self {
            Self::Checkpoint { req_id, .. }
            | Self::CloseUnneeded { req_id, .. }
            | Self::Settle { req_id, .. }
            | Self::Reopen { req_id, .. } => *req_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum NormQueuedJob {
    Checkpoint {
        live: Vec<u8>,
        caps: Vec<(u8, u8, ModelStacks)>,
        edited_d: u8,
        was_new: bool,
        cutoff_count: u8,
    },
    CloseUnneeded {
        d: u8,
        cutoff_count: u8,
    },
    Settle {
        d: u8,
        cutoff_count: u8,
    },
    Reopen {
        d: u8,
        file_id: u8,
        place: u8,
        cutoff_count: u8,
    },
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
    first_sweep_due: bool,
    guards: BTreeSet<u8>,
    pending_release: BTreeSet<u8>,
    sweep_retry: BTreeSet<u8>,
    unclean: BTreeSet<u8>,
    next_step: u8,
    ticket_for: Option<u8>,
    reopen_tickets: BTreeSet<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct NormEditor {
    rev: u8,
    stacks: ModelStacks,
    saved: bool,
    place: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct NormPutAway {
    d: u8,
    rev: u8,
    stacks: ModelStacks,
    file_id: u8,
    place: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Snapshot {
    lists_visible: [Option<NormManifest>; MAX_WINDOWS],
    lists_durable: [Option<NormManifest>; MAX_WINDOWS],
    busy_opaque: [bool; MAX_WINDOWS],
    copies: [CopyDisk; MAX_DRAWINGS],
    saved_files: [Option<SavedFile>; MAX_DRAWINGS],
    oracle: Oracle,
    windows: [Option<NormWindow>; MAX_WINDOWS],
    editors: [[Option<NormEditor>; MAX_DRAWINGS]; MAX_WINDOWS],
    lane: [Vec<NormQueuedJob>; MAX_WINDOWS],
    guards: [Option<u8>; MAX_DRAWINGS],
    window_locks: [bool; MAX_WINDOWS],
    list_gate: Option<u8>,
    bindings: [BTreeSet<u8>; MAX_WINDOWS],
    put_aways: [Vec<NormPutAway>; MAX_WINDOWS],
    removed_from_w: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    closing: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    store_seq: [[u64; MAX_DRAWINGS]; MAX_WINDOWS],
    store_unflushed: [[bool; MAX_DRAWINGS]; MAX_WINDOWS],
    held_picture: [bool; MAX_DRAWINGS],
    writer_leaked: [bool; MAX_DRAWINGS],
    failures_used: u8,
    restarts_used: u8,
    edits_used: [u8; MAX_DRAWINGS],
    tickets_used: u8,
    reopens_used: u8,
    interleaves_used: u8,
}

fn verify_recovery_after_crash(disk: &Disk, oracle: &Oracle, shared_lists: bool, trace: &[Step]) {
    let env = Arc::new(Mutex::new(ModelEnv::new(disk.clone(), oracle.clone(), shared_lists)));
    let mut recovered: [Option<(u8, ModelStacks)>; MAX_DRAWINGS] = [None; MAX_DRAWINGS];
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
                                recovered[d] = Some((restored.rev, restored.stacks));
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
                    RecoveryStep::Done => break,
                }
            }
            windows.push(win);
        }
    }
    if let Some(v) = env.lock().unwrap().violation.clone() {
        panic!("invariant violation during recovery verification: {v}\ntrace: {trace:?}");
    }
    windows.truncate(1);
    env.lock().unwrap().window_locks[1..].fill(false);
    for d in 0..MAX_DRAWINGS {
        let rec = &oracle.drawings[d];
        if let Some((r_rev, r_stacks)) = recovered[d] {
            assert!(
                rec.written.contains(&(r_rev, r_stacks)),
                "d{d} recovered phantom ({r_rev},{r_stacks:?}) not in written {:?}\ntrace: {trace:?}",
                rec.written
            );
        }
        if rec.is_owed() && let Some((c_rev, c_stacks)) = rec.confirmed {
            let Some((r_rev, r_stacks)) = recovered[d] else {
                panic!(
                    "owed drawing d{d} (confirmed ({c_rev},{c_stacks:?})) was NOT recovered!\ndisk: {disk:?}\ntrace: {trace:?}"
                );
            };
            assert!(
                r_rev > c_rev || (r_rev == c_rev && r_stacks == c_stacks),
                "owed drawing d{d} loaded ({r_rev},{r_stacks:?}) vs confirmed ({c_rev},{c_stacks:?})\ndisk: {disk:?}\ntrace: {trace:?}"
            );
        }
        if let Some(expected) = rec.put_away {
            if let Some((r_rev, r_stacks)) = recovered[d] {
                if expected.settled {
                    assert_eq!((r_rev, r_stacks), (expected.rev, expected.stacks), "put-away d{d} still listed in W must recover exact revision and stacks\ntrace: {trace:?}");
                }
            } else if expected.settled && let Some(win) = windows.first_mut() {
                let query = ReopenQuery { file: model_fp(expected.file.file_id), location: Some(model_loc(expected.place)), origin: None, gallery_entries: BTreeSet::new() };
                let reopened = run_sync(win.reopen(query));
                let Some((ticket, restored)) = reopened else {
                    panic!("put-away d{d} (rev {}, stacks {:?}) was NOT reachable by reopen!\ndisk: {disk:?}\ntrace: {trace:?}", expected.rev, expected.stacks);
                };
                assert_eq!(restored.stacks.content, expected.file.content, "reopen content mismatched saved file for d{d}\ntrace: {trace:?}");
                assert_eq!((restored.rev, restored.stacks, restored.file_id), (expected.rev, expected.stacks, Some(expected.file.file_id)), "reopen after crash mismatched d{d}\ntrace: {trace:?}");
                run_sync(win.end_unsaved(&ticket)).unwrap();
            }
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
            || c.visible_preview != c.durable_preview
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
                        next.copies[idx].durable_preview = next.copies[idx].visible_preview;
                        next.copies[idx].corrupt_durable = next.copies[idx].corrupt_visible;
                    } else {
                        next.copies[idx].visible_revs = next.copies[idx].durable_revs;
                        next.copies[idx].visible_retiring = next.copies[idx].durable_retiring;
                        next.copies[idx].visible_retired = next.copies[idx].durable_retired;
                        next.copies[idx].visible_preview = next.copies[idx].durable_preview;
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
    reopen_tickets: [Vec<(usize, RestoreTicket, ModelRestored)>; MAX_WINDOWS],
    editors: [[Option<EditorState>; MAX_DRAWINGS]; MAX_WINDOWS],
    lane: [VecDeque<QueuedJob>; MAX_WINDOWS],
    next_id: u64,
    next_held_id: [u64; MAX_WINDOWS],
    last_put_away: [u64; MAX_WINDOWS],
    next_req_id: u64,
    pending_requests: [BTreeSet<u64>; MAX_WINDOWS],
    answered_requests: [BTreeSet<u64>; MAX_WINDOWS],
    failures_used: u8,
    restarts_used: u8,
    edits_used: [u8; MAX_DRAWINGS],
    tickets_used: u8,
    reopens_used: u8,
    interleaves_used: u8,
    last_writes: usize,
    last_host_calls: usize,
    at_clock: u64,
}

impl LiveRun {
    fn new(disk: Disk, oracle: Oracle, shared_lists: bool) -> Self {
        Self {
            env: Arc::new(Mutex::new(ModelEnv::new(disk, oracle, shared_lists))),
            windows: [None, None],
            tickets: [None, None],
            reopen_tickets: [Vec::new(), Vec::new()],
            editors: [[None; MAX_DRAWINGS]; MAX_WINDOWS],
            lane: [VecDeque::new(), VecDeque::new()],
            next_id: 1,
            next_held_id: [MAX_SESSION_DRAWING_ID; MAX_WINDOWS],
            last_put_away: [u64::MAX; MAX_WINDOWS],
            next_req_id: 1,
            pending_requests: [BTreeSet::new(), BTreeSet::new()],
            answered_requests: [BTreeSet::new(), BTreeSet::new()],
            failures_used: 0,
            restarts_used: 0,
            edits_used: [0; MAX_DRAWINGS],
            tickets_used: 0,
            reopens_used: 0,
            interleaves_used: 0,
            last_writes: 0,
            last_host_calls: 0,
            at_clock: 1,
        }
    }

    fn replay_from(initial: &LiveRun, trace: &[Step]) -> Self {
        let mut run = initial.fork();
        for (idx, &step) in trace.iter().enumerate() {
            run.apply(step, trace, idx + 1 == trace.len());
        }
        run
    }

    fn alloc_held_id(&mut self, w: usize) -> u64 {
        let id = self.next_held_id[w];
        self.next_held_id[w] = self.next_held_id[w].saturating_sub(1).max(1);
        id
    }

    fn enqueue(&mut self, w: usize, make: impl FnOnce(u64) -> QueuedJob) {
        let req_id = self.next_req_id;
        self.next_req_id += 1;
        assert!(self.pending_requests[w].insert(req_id));
        self.lane[w].push_back(make(req_id));
    }

    fn mark_answered(&mut self, w: usize, req_id: u64, trace: &[Step]) {
        assert!(
            self.pending_requests[w].remove(&req_id),
            "request {req_id} on w{w} was not pending\ntrace: {trace:?}"
        );
        assert!(
            self.answered_requests[w].insert(req_id),
            "request {req_id} on w{w} was answered more than once\ntrace: {trace:?}"
        );
    }

    fn commit_put_away(&mut self, w: usize, d: usize) {
        let Some(ed) = self.editors[w][d] else { return };
        if !ed.saved || !ed.stacks.has_steps() {
            return;
        }
        let saved_file = {
            let env = self.env.lock().unwrap();
            if !env.window_locks[w] {
                return;
            }
            env.disk.saved_files[ed.place as usize]
        };
        let Some(sf) = saved_file else { return };
        if sf.content != ed.stacks.content {
            return;
        }
        let held_id = self.alloc_held_id(w);
        self.at_clock += 1;
        let keep = ModelKeep {
            rev: ed.rev,
            stacks: ed.stacks,
            place: ed.place,
            file_id: sf.file_id,
            at_ms: self.at_clock,
        };
        let committed = {
            let mut env = self.env.lock().unwrap();
            if env.put_away(w, ed.id, held_id, keep).is_ok() {
                env.oracle.drawings[d].put_away = Some(ExpectedPutAway {
                    rev: ed.rev,
                    stacks: ed.stacks,
                    file: sf,
                    place: ed.place,
                    settled: false,
                });
                true
            } else {
                false
            }
        };
        if committed {
            self.editors[w][d] = None;
            self.last_put_away[w] = held_id;
            self.enqueue(w, |req_id| QueuedJob::Settle { req_id, d, cutoff: held_id });
        }
    }

    fn reopen_must_succeed(&self, w: usize, d: usize, file_id: u8, place: u8, cutoff: u64) -> bool {
        let env = self.env.lock().unwrap();
        if env.app_ended || env.list_gate.is_some() {
            return false;
        }
        let Some(expected) = env.oracle.drawings[d].put_away else { return false };
        if expected.file.file_id != file_id || expected.place != place {
            return false;
        }
        let Some(win) = &self.windows[w] else { return false };
        let in_eligible_put_away = env.put_aways[w].iter().any(|p| p.d == d && p.id >= cutoff);
        let already_saved_on_disk = !env.disk.copies[d].visible_retired
            && !env.disk.copies[d].corrupt_visible
            && matches!(
                env.disk.copies[d].store_hint(),
                StoreHint::Saved { bytes, sha256, .. }
                    if bytes == model_fp(file_id).bytes && sha256 == model_fp(file_id).sha256
            );
        if !in_eligible_put_away && !already_saved_on_disk {
            return false;
        }
        if self.reopen_tickets[w].iter().any(|(rd, ..)| *rd == d) {
            return false;
        }
        let stuck_live = win.manifest().drawings.iter().any(|dr| dr.key == DRAW_KEYS[d])
            || env.bindings[w].values().any(|&bd| bd == d);
        if !in_eligible_put_away && stuck_live {
            return false;
        }
        if in_eligible_put_away
            && !win.member(DRAW_KEYS[d])
            && win.manifest().drawings.len() + super::KEEP_FREE_SLOTS > MAX_SESSION_DRAWINGS
        {
            return false;
        }
        let guard_free = match env.guards[d] {
            None => true,
            Some(owner) => owner as usize == w && (in_eligible_put_away || win.pending_release.contains(DRAW_KEYS[d])),
        };
        if !guard_free {
            return false;
        }
        if env.shared_lists {
            let other = 1 - w;
            if env.window_locks[other] && env.disk.lists[other].busy_opaque {
                return false;
            }
            if env.disk.lists[other].visible.as_ref().is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
                || env.disk.lists[other].durable.as_ref().is_some_and(|m| m.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]))
            {
                return false;
            }
        }
        true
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
                first_sweep_due: win.first_sweep_due,
                pending_release: win.pending_release.clone(),
                sweep_retry: win.sweep_retry.clone(),
                unclaimed: Vec::new(),
                warnings: win.warnings.clone(),
                put_away_cutoff: win.put_away_cutoff,
                yield_sweep: Arc::new(std::sync::atomic::AtomicUsize::new(win.yield_sweep.load(std::sync::atomic::Ordering::Acquire))),
            })
        });
        Self {
            env: new_env,
            windows,
            tickets: self.tickets.clone(),
            reopen_tickets: self.reopen_tickets.clone(),
            editors: self.editors,
            lane: self.lane.clone(),
            next_id: self.next_id,
            next_held_id: self.next_held_id,
            last_put_away: self.last_put_away,
            next_req_id: self.next_req_id,
            pending_requests: self.pending_requests.clone(),
            answered_requests: self.answered_requests.clone(),
            failures_used: self.failures_used,
            restarts_used: self.restarts_used,
            edits_used: self.edits_used,
            tickets_used: self.tickets_used,
            reopens_used: self.reopens_used,
            interleaves_used: self.interleaves_used,
            last_writes: self.last_writes,
            last_host_calls: self.last_host_calls,
            at_clock: self.at_clock,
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
        self.reopen_tickets[w].clear();
        self.editors[w] = [None; MAX_DRAWINGS];
        self.lane[w].clear();
        self.last_put_away[w] = u64::MAX;
        self.pending_requests[w].clear();
        self.answered_requests[w].clear();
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
        env.put_aways[w].clear();
        env.removed_from_w[w] = [false; MAX_DRAWINGS];
        env.closing[w] = [false; MAX_DRAWINGS];
        env.mark_queued[w] = [false; MAX_DRAWINGS];
        env.store_unflushed[w] = [false; MAX_DRAWINGS];
        for d in 0..MAX_DRAWINGS {
            env.forget_entry(w, d);
        }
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
                    RecoveryStep::Done => 0,
                };
                windows[w] = Some(NormWindow {
                    manifest: norm_manifest(win.manifest(), min_gen),
                    durable: win.durable,
                    first_sweep_due: win.first_sweep_due,
                    guards: win.guards.keys().map(|k| draw_idx(k) as u8).collect(),
                    pending_release: win.pending_release.iter().map(|k| draw_idx(k) as u8).collect(),
                    sweep_retry: win.sweep_retry.iter().map(|k| draw_idx(k) as u8).collect(),
                    unclean: win.unclean.iter().map(|k| draw_idx(k) as u8).collect(),
                    next_step,
                    ticket_for: self.tickets[w].as_ref().map(|(d, _)| *d as u8),
                    reopen_tickets: self.reopen_tickets[w].iter().map(|(d, ..)| *d as u8).collect(),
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
        let mut put_aways = [Vec::new(), Vec::new()];
        let mut lane = [Vec::new(), Vec::new()];
        for w in 0..MAX_WINDOWS {
            for d in 0..MAX_DRAWINGS {
                editors[w][d] = self.editors[w][d].map(|e| NormEditor { rev: e.rev, stacks: e.stacks, saved: e.saved, place: e.place });
            }
            bindings[w] = env.bindings[w].values().map(|&d| d as u8).collect();
            put_aways[w] = env.put_aways[w]
                .iter()
                .map(|p| NormPutAway {
                    d: p.d as u8,
                    rev: p.keep.rev,
                    stacks: p.keep.stacks,
                    file_id: p.keep.file_id,
                    place: p.keep.place,
                })
                .collect();
            let count_for = |cutoff: u64| env.put_aways[w].iter().filter(|p| p.id >= cutoff).count() as u8;
            lane[w] = self.lane[w]
                .iter()
                .map(|job| match job {
                    QueuedJob::Checkpoint { live, captures, edited_d, was_new, cutoff, .. } => NormQueuedJob::Checkpoint {
                        live: live.iter().map(|&(_, d)| d as u8).collect(),
                        caps: captures.iter().map(|c| (c.key_idx as u8, c.rev, c.stacks)).collect(),
                        edited_d: *edited_d as u8,
                        was_new: *was_new,
                        cutoff_count: count_for(*cutoff),
                    },
                    QueuedJob::CloseUnneeded { d, cutoff, .. } => NormQueuedJob::CloseUnneeded { d: *d as u8, cutoff_count: count_for(*cutoff) },
                    QueuedJob::Settle { d, cutoff, .. } => NormQueuedJob::Settle { d: *d as u8, cutoff_count: count_for(*cutoff) },
                    QueuedJob::Reopen { d, file_id, place, cutoff, .. } => NormQueuedJob::Reopen {
                        d: *d as u8,
                        file_id: *file_id,
                        place: *place,
                        cutoff_count: count_for(*cutoff),
                    },
                })
                .collect();
        }
        let held_picture = std::array::from_fn(|d| env.held_picture[d].is_some());
        let writer_leaked = std::array::from_fn(|d| {
            env.live_writer[d].is_some()
                && !(0..MAX_WINDOWS).any(|w| env.entry_binding[w][d] == env.live_writer[d])
        });
        Snapshot {
            lists_visible,
            lists_durable,
            busy_opaque,
            copies,
            saved_files: env.disk.saved_files,
            oracle: env.oracle.clone(),
            windows,
            editors,
            lane,
            guards: env.guards,
            window_locks: env.window_locks,
            list_gate: env.list_gate,
            bindings,
            put_aways,
            removed_from_w: env.removed_from_w,
            closing: env.closing,
            store_seq,
            store_unflushed: env.store_unflushed,
            held_picture,
            writer_leaked,
            failures_used: self.failures_used,
            restarts_used: self.restarts_used,
            edits_used: self.edits_used,
            tickets_used: self.tickets_used,
            reopens_used: self.reopens_used,
            interleaves_used: self.interleaves_used,
        }
    }

    fn check_window_invariants(&self, trace: &[Step]) {
        let env = self.env.lock().unwrap();
        if let Some(v) = &env.violation {
            panic!("invariant violation: {v}\ntrace: {trace:?}");
        }
        for w in 0..MAX_WINDOWS {
            assert_eq!(
                self.pending_requests[w].len(),
                self.lane[w].len(),
                "pending request count diverged from lane len on w{w}\ntrace: {trace:?}"
            );
            for job in &self.lane[w] {
                assert!(self.pending_requests[w].contains(&job.req_id()));
                assert!(!self.answered_requests[w].contains(&job.req_id()));
            }
            let Some(win) = &self.windows[w] else { continue };
            let listed: BTreeSet<String> = win.manifest().drawings.iter().map(|d| d.key.clone()).collect();
            let guarded: BTreeSet<String> = win.guards.keys().cloned().collect();
            for key in &listed {
                assert!(guarded.contains(key), "Inv4: w{w} listed {key} without guard\ntrace: {trace:?}");
                assert_eq!(env.guards[draw_idx(key)], Some(w as u8), "Inv2: guard mismatch for {key}\ntrace: {trace:?}");
            }
            for d in 0..MAX_DRAWINGS {
                if env.removed_from_w[w][d] {
                    assert!(!listed.contains(DRAW_KEYS[d]), "Inv6: w{w} manifest re-listed removed d{d}\ntrace: {trace:?}");
                    if let Some(vis) = &env.disk.lists[w].visible {
                        assert!(!vis.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]), "Inv6: w{w} visible W re-listed removed d{d}\ntrace: {trace:?}");
                    }
                    if let Some(dur) = &env.disk.lists[w].durable {
                        assert!(!dur.drawings.iter().any(|dr| dr.key == DRAW_KEYS[d]), "Inv6: w{w} durable W re-listed removed d{d}\ntrace: {trace:?}");
                    }
                }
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
        for d in 0..MAX_DRAWINGS {
            let owned_by_entry = (0..MAX_WINDOWS).any(|w| env.entry_binding[w][d].is_some());
            if !owned_by_entry {
                assert!(
                    env.live_writer[d].is_none(),
                    "after a closing that succeeded, a surviving picture kept d{d}'s writer open\ntrace: {trace:?}"
                );
            }
        }
    }

    fn run_interruption(&mut self, by: Interruption, trace: &[Step]) {
        match by {
            Interruption::Other(action) => self.run_action(action, None, None, true, trace),
            Interruption::OtherAppEnds(action, at) => {
                self.run_action(action, Some(WriteCut { at, kind: CutKind::AppEnds }), None, false, trace)
            }
            Interruption::OwnerCommitPutAway(w, d) => self.commit_put_away(w, d),
            Interruption::LateJob(w, d) => {
                let mut env = self.env.lock().unwrap();
                if !env.mark_queued[w][d] {
                    return;
                }
                let before = env.disk.copies[d].clone();
                let res = env.write_capture(w, ModelCapture { id: 99, key_idx: d, rev: 9, stacks: ModelStacks::from_slices(9, &[9], &[]), place: d as u8 });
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
                if let Some(ed) = self.editors[w][d]
                    && env.transfer_binding(w, ed.id, 999).is_ok()
                {
                    env.note_violation(format!(
                        "Inv2: transfer_binding moved frozen binding for d{d} in w{w}"
                    ));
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
                    self.editors[w][rd] = Some(EditorState { id, rev: r.rev, stacks: r.stacks, saved: false, place: r.place });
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
                    self.env.lock().unwrap().oracle.drawings[d].put_away = None;
                } else {
                    let mut env = self.env.lock().unwrap();
                    env.oracle.drawings[d].owed_by[w] = prev_owed.0;
                    env.oracle.drawings[d].confirmed = prev_owed.1;
                }
            }
            BaseAction::QueueCheckpoint(w, d, save) => {
                if self.windows[w].is_none() {
                    return;
                }
                let was_new = self.editors[w][d].is_none();
                let ed = match self.editors[w][d] {
                    Some(prev) => {
                        let rev = prev.rev + 1;
                        let tok = edit_token(d, rev);
                        let stacks = if save {
                            prev.stacks.with_edit(tok).with_edit(tok | 0x08).with_undo()
                        } else {
                            prev.stacks.with_edit(tok)
                        };
                        EditorState { id: prev.id, rev, stacks, saved: save, place: prev.place }
                    }
                    None => {
                        let id = self.next_id;
                        self.next_id += 1;
                        if self.env.lock().unwrap().bind(w, id, d).is_err() {
                            return;
                        }
                        self.env.lock().unwrap().removed_from_w[w][d] = false;
                        let tok = edit_token(d, 1);
                        let stacks = if save {
                            ModelStacks::default().with_edit(tok).with_edit(tok | 0x08).with_undo()
                        } else {
                            ModelStacks::default().with_edit(tok)
                        };
                        EditorState { id, rev: 1, stacks, saved: save, place: d as u8 }
                    }
                };
                self.editors[w][d] = Some(ed);
                self.edits_used[d] = self.edits_used[d].saturating_add(1);
                if save {
                    self.env.lock().unwrap().disk.saved_files[ed.place as usize] = Some(saved_file_for(ed.stacks.content));
                }
                let mut live = Vec::new();
                for (di, editor) in self.editors[w].iter().enumerate() {
                    if let Some(e) = editor {
                        live.push((e.id, di));
                    }
                }
                let cap = ModelCapture { id: ed.id, key_idx: d, rev: ed.rev, stacks: ed.stacks, place: ed.place };
                let cutoff = self.last_put_away[w];
                self.enqueue(w, |req_id| QueuedJob::Checkpoint {
                    req_id,
                    live,
                    active: ed.id,
                    captures: vec![cap],
                    edited_d: d,
                    was_new,
                    cutoff,
                });
            }
            BaseAction::QueueClose(w, d) => {
                if self.windows[w].is_none() {
                    return;
                }
                let Some(ed) = self.editors[w][d] else { return };
                let held_id = self.alloc_held_id(w);
                if self.env.lock().unwrap().transfer_binding(w, ed.id, held_id).is_err() {
                    return;
                }
                self.editors[w][d] = None;
                let cutoff = self.last_put_away[w];
                self.enqueue(w, |req_id| QueuedJob::CloseUnneeded { req_id, d, binding: held_id, cutoff });
            }
            BaseAction::CommitPutAway(w, d) => {
                self.commit_put_away(w, d);
            }
            BaseAction::QueueReopen(w, d) => {
                if self.windows[w].is_none() {
                    return;
                }
                let Some(expected) = self.env.lock().unwrap().oracle.drawings[d].put_away else { return };
                self.reopens_used += 1;
                let cutoff = self.last_put_away[w];
                self.enqueue(w, |req_id| QueuedJob::Reopen {
                    req_id,
                    d,
                    file_id: expected.file.file_id,
                    place: expected.place,
                    cutoff,
                });
            }
            BaseAction::RunLane(w) => {
                let Some(job) = self.lane[w].pop_front() else { return };
                let req_id = job.req_id();
                let Some(mut win) = self.windows[w].take() else {
                    self.mark_answered(w, req_id, trace);
                    return;
                };
                match job {
                    QueuedJob::Checkpoint { live, active, captures, edited_d, was_new, cutoff, .. } => {
                        win.set_put_away_cutoff(cutoff);
                        let live_drawings: Vec<SessionDrawing> = live
                            .iter()
                            .map(|&(id, di)| SessionDrawing { id, key: DRAW_KEYS[di].to_owned() })
                            .collect();
                        let cap_pairs: Vec<(SessionDrawing, ModelCapture)> = captures
                            .iter()
                            .map(|&c| (SessionDrawing { id: c.id, key: DRAW_KEYS[c.key_idx].to_owned() }, c))
                            .collect();
                        let edited_cap = captures.first().copied();
                        let fut = Box::pin(async move {
                            let res = win.checkpoint(live_drawings, active, false, cap_pairs).await;
                            (win, res)
                        });
                        let (win, res) = self.poll_with_interleave(w, interleave, trace, fut);
                        let has_guard = win.guards.contains_key(DRAW_KEYS[edited_d]);
                        let still_listed = win.manifest().drawings.iter().any(|dr| dr.key == DRAW_KEYS[edited_d]);
                        self.windows[w] = Some(win);
                        self.mark_answered(w, req_id, trace);
                        if res.is_ok() {
                            if let Some(cap) = edited_cap {
                                let mut env = self.env.lock().unwrap();
                                if still_listed {
                                    env.oracle.drawings[edited_d].confirmed = Some((cap.rev, cap.stacks));
                                    env.oracle.drawings[edited_d].owed_by[w] = true;
                                }
                                if self.editors[w][edited_d].is_some() {
                                    env.oracle.drawings[edited_d].put_away = None;
                                }
                            }
                        } else if was_new && !has_guard
                            && let Some(cap) = edited_cap
                            && self.editors[w][edited_d].is_some_and(|e| e.id == cap.id)
                        {
                            self.editors[w][edited_d] = None;
                            self.env.lock().unwrap().release_binding(w, cap.id);
                        }
                    }
                    QueuedJob::CloseUnneeded { d, binding, cutoff, .. } => {
                        win.set_put_away_cutoff(cutoff);
                        let prev_oracle = {
                            let mut env = self.env.lock().unwrap();
                            let prev = (env.oracle.drawings[d].owed_by[w], env.oracle.drawings[d].confirmed, env.oracle.drawings[d].put_away);
                            env.oracle.drawings[d].owed_by[w] = false;
                            if !env.oracle.drawings[d].is_owed() {
                                env.oracle.drawings[d].confirmed = None;
                            }
                            env.oracle.drawings[d].put_away = None;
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
                        self.env.lock().unwrap().release_binding(w, binding);
                        self.mark_answered(w, req_id, trace);
                        if !closed {
                            let mut env = self.env.lock().unwrap();
                            env.oracle.drawings[d].owed_by[w] = prev_oracle.0;
                            env.oracle.drawings[d].confirmed = prev_oracle.1;
                            env.oracle.drawings[d].put_away = prev_oracle.2;
                        }
                    }
                    QueuedJob::Settle { d, cutoff, .. } => {
                        win.set_put_away_cutoff(cutoff);
                        let key = DRAW_KEYS[d];
                        let fut = Box::pin(async move {
                            let res = win.settle(Some(key)).await;
                            (win, res)
                        });
                        let (win, _) = self.poll_with_interleave(w, interleave, trace, fut);
                        self.windows[w] = Some(win);
                        self.mark_answered(w, req_id, trace);
                    }
                    QueuedJob::Reopen { d, file_id, place, cutoff, .. } => {
                        self.windows[w] = Some(win);
                        let must_succeed = cut.is_none() && interleave.is_none() && self.reopen_must_succeed(w, d, file_id, place, cutoff);
                        let mut win = self.windows[w].take().unwrap();
                        win.set_put_away_cutoff(cutoff);
                        let query = ReopenQuery { file: model_fp(file_id), location: Some(model_loc(place)), origin: None, gallery_entries: BTreeSet::new() };
                        let fut = Box::pin(async move {
                            let reopened = win.reopen(query).await;
                            (win, reopened)
                        });
                        let (win, reopened) = self.poll_with_interleave(w, interleave, trace, fut);
                        self.windows[w] = Some(win);
                        self.mark_answered(w, req_id, trace);
                        match reopened {
                            Some((ticket, restored)) => {
                                let rd = draw_idx(ticket.key());
                                let env = self.env.lock().unwrap();
                                let expected = env.oracle.drawings[rd].put_away.unwrap_or_else(|| {
                                    panic!("Reopen returned d{rd} without expected put_away\ntrace: {trace:?}")
                                });
                                let saved_file = env.disk.saved_files[expected.place as usize].unwrap_or_else(|| {
                                    panic!("Reopen returned d{rd} without saved file on disk\ntrace: {trace:?}")
                                });
                                assert_eq!(
                                    restored.stacks.content, saved_file.content,
                                    "Reopen content must match saved file content\ntrace: {trace:?}"
                                );
                                assert_eq!(
                                    (restored.rev, restored.stacks, restored.file_id),
                                    (expected.rev, expected.stacks, Some(saved_file.file_id)),
                                    "Reopen must restore exact put-away revision and ordered undo/redo stacks\ntrace: {trace:?}"
                                );
                                drop(env);
                                self.reopen_tickets[w].push((rd, ticket, restored));
                            }
                            None => {
                                assert!(
                                    !must_succeed,
                                    "Reopen lookup for d{d} should have succeeded but returned None\ntrace: {trace:?}"
                                );
                            }
                        }
                    }
                }
            }
            BaseAction::FinishReopen(w, d, end_kind) => {
                let Some(mut win) = self.windows[w].take() else { return };
                let Some(pos) = self.reopen_tickets[w].iter().position(|(rd, ..)| *rd == d) else {
                    self.windows[w] = Some(win);
                    return;
                };
                let (rd, ticket, restored) = self.reopen_tickets[w].remove(pos);
                let id = self.next_id;
                self.next_id += 1;
                let fut = Box::pin(async move {
                    let adopted = match end_kind {
                        ReopenEnd::Adopt | ReopenEnd::CancelAfterInsert => {
                            let _ = win.end(&ticket, Ok(id)).await;
                            true
                        }
                        ReopenEnd::CancelBeforeInsert => {
                            let _ = win.end_unsaved(&ticket).await;
                            false
                        }
                    };
                    (win, adopted)
                });
                let (win, adopted) = self.poll_with_interleave(w, interleave, trace, fut);
                self.windows[w] = Some(win);
                if adopted {
                    self.editors[w][rd] = Some(EditorState { id, rev: restored.rev, stacks: restored.stacks, saved: true, place: restored.place });
                    let mut env = self.env.lock().unwrap();
                    env.oracle.drawings[rd].put_away = None;
                    env.oracle.drawings[rd].confirmed = Some((restored.rev, restored.stacks));
                    env.oracle.drawings[rd].owed_by[w] = true;
                }
            }
            BaseAction::HoldPicture(w, d) => {
                let mut env = self.env.lock().unwrap();
                if let Some(bid) = env.entry_binding[w][d] {
                    env.held_picture[d] = Some(bid);
                }
            }
            BaseAction::Quit(w) => {
                let Some(mut win) = self.windows[w].take() else { return };
                win.set_put_away_cutoff(self.last_put_away[w]);
                let mut live = Vec::new();
                let mut caps = Vec::new();
                for d in 0..MAX_DRAWINGS {
                    if let Some(ed) = self.editors[w][d] {
                        let dr = SessionDrawing { id: ed.id, key: DRAW_KEYS[d].to_owned() };
                        live.push(dr.clone());
                        caps.push((dr, ModelCapture { id: ed.id, key_idx: d, rev: ed.rev, stacks: ed.stacks, place: ed.place }));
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
                                .is_some_and(|s| s.rev == ed.rev && s.stacks == ed.stacks);
                            durable_listed && durable_copy
                        })
                    }
                };
                if res.is_ok() {
                    let mut env = self.env.lock().unwrap();
                    for d in 0..MAX_DRAWINGS {
                        if let Some(ed) = self.editors[w][d] {
                            env.oracle.drawings[d].confirmed = Some((ed.rev, ed.stacks));
                            env.oracle.drawings[d].owed_by[w] = true;
                        }
                    }
                }
                if can_close {
                    assert!(self.pending_requests[w].is_empty(), "Quit closed w{w} with unanswered requests\ntrace: {trace:?}");
                    drop(win);
                    self.kill_window(w);
                } else {
                    self.windows[w] = Some(win);
                }
            }
            BaseAction::WritePreview(w, d, at_ms) => {
                let Some(win) = self.windows[w].take() else { return };
                let key = DRAW_KEYS[d];
                let preview = layer_core::package::preview::Preview::from_rgba([1, 1], vec![10, 20, 30, 255].into()).unwrap();
                let fut = Box::pin(async move {
                    let _ = win.write_discarded_preview(key, at_ms, &preview).await;
                    win
                });
                let win = self.poll_with_interleave(w, interleave, trace, fut);
                self.windows[w] = Some(win);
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
                let mut env = self.env.lock().unwrap();
                env.live_writer = [None; MAX_DRAWINGS];
                env.held_picture = [None; MAX_DRAWINGS];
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
                let mut env = self.env.lock().unwrap();
                env.live_writer = [None; MAX_DRAWINGS];
                env.held_picture = [None; MAX_DRAWINGS];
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
        if !self.lane[w].is_empty() {
            actions.push(BaseAction::RunLane(w));
        }
        let lane_empty = self.lane[w].is_empty();
        let can_queue = self.lane[w].len() < 2;
        if lane_empty {
            if let Some((d, _)) = &self.tickets[w] {
                actions.push(BaseAction::FinishRestore(w, *d));
            }
            for (rd, ..) in &self.reopen_tickets[w] {
                actions.push(BaseAction::FinishReopen(w, *rd, ReopenEnd::Adopt));
                actions.push(BaseAction::FinishReopen(w, *rd, ReopenEnd::CancelBeforeInsert));
                actions.push(BaseAction::FinishReopen(w, *rd, ReopenEnd::CancelAfterInsert));
            }
            if self.tickets[w].is_none() {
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
                    RecoveryStep::Done => {}
                }
            }
        }
        let listed: BTreeSet<String> = win.manifest().drawings.iter().map(|d| d.key.clone()).collect();
        for d in 0..MAX_DRAWINGS {
            if let StoreHint::Discarded { at_ms, .. } = env.disk.copies[d].store_hint()
                && !env.disk.copies[d].visible_preview
            {
                actions.push(BaseAction::WritePreview(w, d, at_ms));
            }
            if let Some(bid) = env.entry_binding[w][d]
                && env.held_picture[d] != Some(bid)
            {
                actions.push(BaseAction::HoldPicture(w, d));
            }
            if can_queue && self.tickets[w].is_none() && self.reopen_tickets[w].is_empty() && self.edits_used[d] < MAX_EDITS {
                let owned_by_other = env.guards[d].is_some_and(|g| g as usize != w)
                    || self.editors[1 - w][d].is_some();
                let key_taken = self.editors[w][d].is_none()
                    && (env.disk.copies[d].visible_retired
                        || env.disk.copies[d].durable_retired
                        || env.oracle.drawings[d].put_away.is_some()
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
                    actions.push(BaseAction::QueueCheckpoint(w, d, false));
                    if self.edits_used[d] == 1 {
                        actions.push(BaseAction::QueueCheckpoint(w, d, true));
                    }
                }
            }
            if can_queue && self.tickets[w].is_none() && self.reopen_tickets[w].is_empty() && !env.closing[w][d] {
                if self.editors[w][d].is_some() && listed.contains(DRAW_KEYS[d]) {
                    actions.push(BaseAction::QueueClose(w, d));
                }
                if self.editors[w][d].is_some_and(|e| e.saved && e.stacks.has_steps()) {
                    actions.push(BaseAction::CommitPutAway(w, d));
                }
            }
            if can_queue
                && self.reopens_used < MAX_REOPENS
                && env.oracle.drawings[d].put_away.is_some()
                && self.editors[w][d].is_none()
                && !self.reopen_tickets[w].iter().any(|(rd, ..)| *rd == d)
                && !self.lane[w].iter().any(|j| matches!(j, QueuedJob::Reopen { d: qd, .. } if *qd == d))
            {
                actions.push(BaseAction::QueueReopen(w, d));
            }
        }
        if lane_empty && self.tickets[w].is_none() && self.reopen_tickets[w].is_empty() && (!listed.is_empty() || !win.durable || self.editors[w].iter().any(Option::is_some)) {
            actions.push(BaseAction::Quit(w));
        }
        if lane_empty && self.tickets[w].is_none() && self.reopen_tickets[w].is_empty() && env.disk.copies.iter().any(CopyDisk::has_any_bytes) {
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
                if can_interleave && calls >= 1 {
                    if matches!(action, BaseAction::RunLane(_)) {
                        for at_call in 1..=calls {
                            for (d, editor) in self.editors[w].iter().enumerate() {
                                if editor.is_some_and(|e| e.saved && e.stacks.has_steps()) {
                                    push_step(Step::Interleaved {
                                        action,
                                        at_call,
                                        by: Interruption::OwnerCommitPutAway(w, d),
                                    });
                                }
                            }
                        }
                    }
                    if calls > 1 {
                        for at_call in 2..=calls {
                            if matches!(action, BaseAction::RunLane(_))
                                && let Some(QueuedJob::CloseUnneeded { d, .. } | QueuedJob::Settle { d, .. }) = self.lane[w].front()
                            {
                                push_step(Step::Interleaved {
                                    action,
                                    at_call,
                                    by: Interruption::LateJob(w, *d),
                                });
                            }
                            for &other in &other_actions {
                                if matches!(
                                    other,
                                    BaseAction::Start(_)
                                        | BaseAction::RunLane(_)
                                        | BaseAction::WritePreview(..)
                                        | BaseAction::Quit(_)
                                        | BaseAction::Sweep(_)
                                ) {
                                    push_step(Step::Interleaved {
                                        action,
                                        at_call,
                                        by: Interruption::Other(other),
                                    });
                                    if matches!(action, BaseAction::Sweep(_))
                                        && matches!(other, BaseAction::RunLane(ow) if matches!(self.lane[ow].front(), Some(QueuedJob::Checkpoint { was_new: true, .. })))
                                        && can_restart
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

fn explore_from(initial: LiveRun, shared_lists: bool, depth_limit: u8) -> ExploreStats {
    let start = Instant::now();
    let mut visited: HashSet<Snapshot> = HashSet::new();
    let mut queue: VecDeque<Vec<Step>> = VecDeque::new();
    visited.insert(initial.snapshot());
    queue.push_back(Vec::new());
    let mut max_depth = 0u8;

    while let Some(trace) = queue.pop_front() {
        let depth = trace.len() as u8;
        if depth > max_depth {
            max_depth = depth;
        }
        let run = LiveRun::replay_from(&initial, &trace);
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

fn explore(initial_disk: Disk, initial_oracle: Oracle, shared_lists: bool, depth_limit: u8) -> ExploreStats {
    explore_from(LiveRun::new(initial_disk, initial_oracle, shared_lists), shared_lists, depth_limit)
}

fn two_open_saved_run() -> LiveRun {
    let mut run = LiveRun::new(Disk::default(), Oracle::default(), true);
    let mut trace = Vec::new();
    for step in [
        Step::Do { action: BaseAction::Start(0), cut: None },
        Step::Do { action: BaseAction::QueueCheckpoint(0, 0, true), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::QueueCheckpoint(0, 1, true), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
    ] {
        trace.push(step);
        run.apply(step, &trace, true);
    }
    run.edits_used = [1, 1];
    run
}

#[test]
fn owner_commit_during_waiting_checkpoint_and_context_wait() {
    let mut run = two_open_saved_run();
    let mut trace = Vec::new();
    let q = Step::Do { action: BaseAction::QueueCheckpoint(0, 1, false), cut: None };
    trace.push(q);
    run.apply(q, &trace, true);
    let inter = Step::Interleaved {
        action: BaseAction::RunLane(0),
        at_call: 1,
        by: Interruption::OwnerCommitPutAway(0, 0),
    };
    trace.push(inter);
    run.apply(inter, &trace, true);
    let settle_d0 = Step::Do { action: BaseAction::RunLane(0), cut: None };
    trace.push(settle_d0);
    run.apply(settle_d0, &trace, true);
    assert!(!run.windows[0].as_ref().unwrap().manifest().drawings.iter().any(|d| d.key == "d0"));
    assert!(run.windows[0].as_ref().unwrap().manifest().drawings.iter().any(|d| d.key == "d1"));
    {
        let env = run.env.lock().unwrap();
        for (_, p_disk) in power_outcomes(&env.disk) {
            verify_recovery_after_crash(&p_disk, &env.oracle, true, &trace);
        }
    }

    let mut ctx_run = two_open_saved_run();
    let mut ctx_trace = Vec::new();
    let c0 = Step::Do { action: BaseAction::CommitPutAway(0, 0), cut: None };
    ctx_trace.push(c0);
    ctx_run.apply(c0, &ctx_trace, true);
    let inter_ctx = Step::Interleaved {
        action: BaseAction::RunLane(0),
        at_call: 1,
        by: Interruption::OwnerCommitPutAway(0, 1),
    };
    ctx_trace.push(inter_ctx);
    ctx_run.apply(inter_ctx, &ctx_trace, true);
    assert_eq!(ctx_run.env.lock().unwrap().put_aways[0].len(), 1, "Settle(d0) must leave newer d1 in put_aways");
    let settle_d1 = Step::Do { action: BaseAction::RunLane(0), cut: None };
    ctx_trace.push(settle_d1);
    ctx_run.apply(settle_d1, &ctx_trace, true);
    assert!(ctx_run.env.lock().unwrap().put_aways[0].is_empty());
    let env = ctx_run.env.lock().unwrap();
    for (_, p_disk) in power_outcomes(&env.disk) {
        verify_recovery_after_crash(&p_disk, &env.oracle, true, &ctx_trace);
    }
}

#[test]
fn exhaustive_window_state_space_preserves_every_invariant_across_process_and_power_cuts() {
    let mut opaque_disk = Disk::default();
    for list in &mut opaque_disk.lists {
        list.busy_opaque = true;
    }
    let mut orphan_disk = Disk::default();
    let orphan_stacks = ModelStacks::from_slices(0x21, &[0x21], &[]);
    let orphan_slot = Slot::new(1, 1, orphan_stacks, 1, None);
    orphan_disk.copies[1].visible_slots[1] = Some(orphan_slot.clone());
    orphan_disk.copies[1].durable_slots[1] = Some(orphan_slot);
    orphan_disk.copies[1].visible_revs = 1u16 << 1;
    orphan_disk.copies[1].durable_revs = 1u16 << 1;
    let mut orphan_oracle = Oracle::default();
    orphan_oracle.drawings[1].written.insert((1, orphan_stacks));

    let mut keep_disk = Disk::default();
    let keep_s0 = ModelStacks::from_slices(0x12, &[0x11, 0x12], &[0x1a]);
    let keep_s1 = ModelStacks::from_slices(0x22, &[0x21, 0x22], &[0x2a]);
    let keep_f0 = saved_file_for(keep_s0.content);
    let keep_f1 = saved_file_for(keep_s1.content);
    for (d, (rev, stacks, sf, at_ms)) in [(0, (1, keep_s0, keep_f0, 1)), (1, (2, keep_s1, keep_f1, 2))] {
        let s1 = Slot::new(1, rev, stacks, d as u8, Some(ModelMark::Saved { file_id: sf.file_id, at_ms }));
        let s2 = Slot::new(2, rev, stacks, d as u8, Some(ModelMark::Saved { file_id: sf.file_id, at_ms }));
        keep_disk.copies[d].visible_slots = [Some(s2.clone()), Some(s1.clone())];
        keep_disk.copies[d].durable_slots = [Some(s2), Some(s1)];
        keep_disk.copies[d].visible_revs = 1u16 << rev;
        keep_disk.copies[d].durable_revs = 1u16 << rev;
        keep_disk.saved_files[d] = Some(sf);
    }
    let mut keep_oracle = Oracle::default();
    keep_oracle.drawings[0].written.insert((1, keep_s0));
    keep_oracle.drawings[0].put_away = Some(ExpectedPutAway { rev: 1, stacks: keep_s0, file: keep_f0, place: 0, settled: true });
    keep_oracle.drawings[1].written.insert((2, keep_s1));
    keep_oracle.drawings[1].put_away = Some(ExpectedPutAway { rev: 2, stacks: keep_s1, file: keep_f1, place: 1, settled: true });

    let mut conc_disk = Disk::default();
    let listed_stacks = ModelStacks::from_slices(0x11, &[0x11], &[]);
    let listed_slot = Slot::new(1, 1, listed_stacks, 0, None);
    conc_disk.copies[0].visible_slots[1] = Some(listed_slot.clone());
    conc_disk.copies[0].durable_slots[1] = Some(listed_slot);
    conc_disk.copies[0].visible_revs = 1u16 << 1;
    conc_disk.copies[0].durable_revs = 1u16 << 1;
    let listed_manifest = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "d0".into() }], 1, false)
        .unwrap();
    conc_disk.lists[0].visible = Some(listed_manifest.clone());
    conc_disk.lists[0].durable = Some(listed_manifest);
    let kept1_a = Slot::new(1, 2, keep_s1, 1, Some(ModelMark::Saved { file_id: keep_f1.file_id, at_ms: 2 }));
    let kept1_b = Slot::new(2, 2, keep_s1, 1, Some(ModelMark::Saved { file_id: keep_f1.file_id, at_ms: 2 }));
    conc_disk.copies[1].visible_slots = [Some(kept1_b.clone()), Some(kept1_a.clone())];
    conc_disk.copies[1].durable_slots = [Some(kept1_b), Some(kept1_a)];
    conc_disk.copies[1].visible_revs = 1u16 << 2;
    conc_disk.copies[1].durable_revs = 1u16 << 2;
    conc_disk.saved_files[1] = Some(keep_f1);
    let mut conc_oracle = Oracle::default();
    conc_oracle.drawings[0].written.insert((1, listed_stacks));
    conc_oracle.drawings[0].confirmed = Some((1, listed_stacks));
    conc_oracle.drawings[0].owed_by[0] = true;
    conc_oracle.drawings[1].written.insert((2, keep_s1));
    conc_oracle.drawings[1].put_away = Some(ExpectedPutAway { rev: 2, stacks: keep_s1, file: keep_f1, place: 1, settled: true });

    let shared = explore(Disk::default(), Oracle::default(), true, MAX_DEPTH);
    let opaque = explore(opaque_disk, Oracle::default(), true, MAX_DEPTH);
    let orphan = explore(orphan_disk, orphan_oracle, true, ORPHAN_DEPTH);
    let keep_reopen = explore(keep_disk, keep_oracle, true, KEEP_DEPTH);
    let concurrent = explore(conc_disk, conc_oracle, true, KEEP_DEPTH);
    let queued_race = explore_from(two_open_saved_run(), true, QUEUED_DEPTH);
    eprintln!(
        "model-check shared: {} states, depth {}, {:.2}s; opaque-busy: {} states, depth {}, {:.2}s; orphan: {} states, depth {}, {:.2}s; keep-reopen: {} states, depth {}, {:.2}s; concurrent: {} states, depth {}, {:.2}s; queued-race: {} states, depth {}, {:.2}s",
        shared.states,
        shared.max_depth,
        shared.seconds,
        opaque.states,
        opaque.max_depth,
        opaque.seconds,
        orphan.states,
        orphan.max_depth,
        orphan.seconds,
        keep_reopen.states,
        keep_reopen.max_depth,
        keep_reopen.seconds,
        concurrent.states,
        concurrent.max_depth,
        concurrent.seconds,
        queued_race.states,
        queued_race.max_depth,
        queued_race.seconds,
    );
    assert!(shared.states >= 10_000, "shared-list model explored only {} states", shared.states);
    assert!(opaque.states >= 10_000, "opaque-busy model explored only {} states", opaque.states);
    assert!(orphan.states >= 100, "orphan-copy model explored only {} states", orphan.states);
    assert!(keep_reopen.states >= 500, "keep-reopen model explored only {} states", keep_reopen.states);
    assert!(concurrent.states >= 500, "concurrent-ticket model explored only {} states", concurrent.states);
    assert!(queued_race.states >= 500, "queued-race model explored only {} states", queued_race.states);
}

#[test]
fn concurrent_start_and_two_reopen_tickets_end_in_any_order_and_crash_offers_both() {
    let s0 = ModelStacks::from_slices(0x12, &[0x11, 0x12], &[0x1a]);
    let s1 = ModelStacks::from_slices(0x22, &[0x21, 0x22], &[0x2a]);
    let f0 = saved_file_for(s0.content);
    let f1 = saved_file_for(s1.content);
    let mut disk = Disk::default();
    for (d, (rev, stacks, sf, at_ms)) in [(0, (1, s0, f0, 1)), (1, (2, s1, f1, 2))] {
        let a = Slot::new(1, rev, stacks, d as u8, Some(ModelMark::Saved { file_id: sf.file_id, at_ms }));
        let b = Slot::new(2, rev, stacks, d as u8, Some(ModelMark::Saved { file_id: sf.file_id, at_ms }));
        disk.copies[d].visible_slots = [Some(b.clone()), Some(a.clone())];
        disk.copies[d].durable_slots = [Some(b), Some(a)];
        disk.copies[d].visible_revs = 1u16 << rev;
        disk.copies[d].durable_revs = 1u16 << rev;
        disk.saved_files[d] = Some(sf);
    }
    let mut oracle = Oracle::default();
    oracle.drawings[0].written.insert((1, s0));
    oracle.drawings[0].put_away = Some(ExpectedPutAway { rev: 1, stacks: s0, file: f0, place: 0, settled: true });
    oracle.drawings[1].written.insert((2, s1));
    oracle.drawings[1].put_away = Some(ExpectedPutAway { rev: 2, stacks: s1, file: f1, place: 1, settled: true });

    for reverse_end in [false, true] {
        let mut run = LiveRun::new(disk.clone(), oracle.clone(), true);
        let mut trace = Vec::new();
        for step in [
            Step::Do { action: BaseAction::Start(0), cut: None },
            Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
            Step::Do { action: BaseAction::QueueReopen(0, 1), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
        ] {
            trace.push(step);
            run.apply(step, &trace, true);
        }
        assert_eq!(run.reopen_tickets[0].len(), 2, "two reopen tickets open at once");
        assert_eq!(run.windows[0].as_ref().unwrap().manifest().restoring.len(), 2);

        {
            let env = run.env.lock().unwrap();
            let restart_env = Arc::new(Mutex::new(ModelEnv::new(env.disk.clone(), env.oracle.clone(), true)));
            let win = run_sync(open_window_async(restart_env, 0)).unwrap();
            match win.next(&[]) {
                RecoveryStep::Choose(choices) => assert_eq!(choices.len(), 2, "crash with two open attempts offers both"),
                other => panic!("expected Choose with 2 entries, got {other:?}"),
            }
            for (_, p_disk) in power_outcomes(&env.disk) {
                verify_recovery_after_crash(&p_disk, &env.oracle, true, &trace);
            }
        }

        let order = if reverse_end { [1, 0] } else { [0, 1] };
        for d in order {
            let step = Step::Do { action: BaseAction::FinishReopen(0, d, ReopenEnd::Adopt), cut: None };
            trace.push(step);
            run.apply(step, &trace, true);
        }
        assert!(run.windows[0].as_ref().unwrap().manifest().restoring.is_empty());
        assert_eq!(run.editors[0][0].map(|e| (e.rev, e.stacks)), Some((1, s0)));
        assert_eq!(run.editors[0][1].map(|e| (e.rev, e.stacks)), Some((2, s1)));
    }
}

#[test]
fn close_keep_slot_two_then_w_refused_and_reopen_cancel_both_sides() {
    for cut_kind in [CutKind::Refused, CutKind::Unconfirmed] {
        let mut run = LiveRun::new(Disk::default(), Oracle::default(), true);
        let mut trace = Vec::new();
        for step in [
            Step::Do { action: BaseAction::Start(0), cut: None },
            Step::Do { action: BaseAction::QueueCheckpoint(0, 0, false), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
            Step::Do { action: BaseAction::QueueCheckpoint(0, 0, true), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
            Step::Do { action: BaseAction::CommitPutAway(0, 0), cut: None },
        ] {
            trace.push(step);
            run.apply(step, &trace, true);
        }
        let expected_stacks = run.env.lock().unwrap().oracle.drawings[0].put_away.unwrap().stacks;
        assert!(run.editors[0][0].is_none(), "CommitPutAway drops editor immediately");
        let probe = {
            let mut forked = run.fork();
            let s = Step::Do { action: BaseAction::RunLane(0), cut: None };
            forked.apply(s, &trace, true);
            forked.last_writes
        };
        assert!(probe >= 3, "Settle(keep) performs slot 1, slot 2, and W writes; got {probe}");
        let slot2_step = Step::Do { action: BaseAction::RunLane(0), cut: Some(WriteCut { at: probe - 1, kind: cut_kind }) };
        trace.push(slot2_step);
        run.apply(slot2_step, &trace, true);
        assert_eq!(run.env.lock().unwrap().put_aways[0].len(), 1, "slot 2 failure leaves entry in window put_aways");
        {
            let env = run.env.lock().unwrap();
            for (_, p_disk) in power_outcomes(&env.disk) {
                verify_recovery_after_crash(&p_disk, &env.oracle, true, &trace);
            }
        }

        let retry_writes = {
            let mut forked = run.fork();
            let mut win = forked.windows[0].take().unwrap();
            forked.env.lock().unwrap().writes = 0;
            let _ = run_sync(win.settle(Some("d0")));
            forked.windows[0] = Some(win);
            forked.env.lock().unwrap().writes
        };
        {
            let mut win = run.windows[0].take().unwrap();
            {
                let mut env = run.env.lock().unwrap();
                env.writes = 0;
                env.cut = Some(WriteCut { at: retry_writes, kind: CutKind::Refused });
            }
            let warning = run_sync(win.settle(Some("d0"))).expect("K marked + W refused returns Ok with warning");
            assert!(warning.is_some());
            run.env.lock().unwrap().cut = None;
            run.windows[0] = Some(win);
        }
        assert!(run.env.lock().unwrap().put_aways[0].is_empty(), "K marked removes entry from put_aways even when W refuses");
        assert!(run.windows[0].as_ref().unwrap().pending_release.contains("d0"));
        {
            let env = run.env.lock().unwrap();
            for (_, p_disk) in power_outcomes(&env.disk) {
                verify_recovery_after_crash(&p_disk, &env.oracle, true, &trace);
            }
        }

        for step in [
            Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
            Step::Do { action: BaseAction::FinishReopen(0, 0, ReopenEnd::CancelBeforeInsert), cut: None },
        ] {
            trace.push(step);
            run.apply(step, &trace, true);
        }
        assert!(run.editors[0][0].is_none(), "cancel before insertion creates no editor");
        assert!(matches!(run.env.lock().unwrap().disk.copies[0].store_hint(), StoreHint::Saved { .. }), "mark stays after cancel before insertion");

        for step in [
            Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
            Step::Do { action: BaseAction::RunLane(0), cut: None },
            Step::Do { action: BaseAction::FinishReopen(0, 0, ReopenEnd::CancelAfterInsert), cut: None },
        ] {
            trace.push(step);
            run.apply(step, &trace, true);
        }
        assert_eq!(run.editors[0][0].map(|e| (e.rev, e.stacks)), Some((2, expected_stacks)), "cancel after insertion keeps adopted editor with exact stacks");
        {
            let env = run.env.lock().unwrap();
            for (_, p_disk) in power_outcomes(&env.disk) {
                verify_recovery_after_crash(&p_disk, &env.oracle, true, &trace);
            }
        }
    }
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
            copy.best_visible().ok().flatten().map(|s| (s.rev, s.stacks.undo_len))
        };
        (readable, deletable, loaded)
    };

    let stacks_of = |rev: u8, n: u8| {
        let mut s = ModelStacks::default();
        for i in 1..=n { s = s.with_edit(rev * 10 + i); }
        s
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
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 1, stacks: stacks_of(1, 1), place: 0 }).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after rev 1 checkpoint");

    let mut real_store = open_real(&real_disk).unwrap();
    let cp2 = real_capture(2, 2);
    pollster::block_on(real_store.checkpoint(&cp2, serde_json::json!({ "rev": 2 }).into(), &cancel)).unwrap();
    let s2 = stacks_of(2, 2);
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 2, stacks: s2, place: 0 }).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after rev 2 checkpoint");

    let saved_file = saved_file_for(s2.content);
    let saved_fp = model_fp(saved_file.file_id);
    let saved_mark = HeadMark::Saved { at_ms: 99, bytes: saved_fp.bytes, sha256: saved_fp.sha256.clone() };
    let mut real_store = open_real(&real_disk).unwrap();
    pollster::block_on(real_store.checkpoint_marked(&cp2, serde_json::json!({ "rev": 2 }).into(), saved_mark.clone(), &cancel)).unwrap();
    model.close_copy(0, 0, CloseEnd::Keep(Box::new(ModelKeep { rev: 2, stacks: s2, place: 0, file_id: saved_file.file_id, at_ms: 99 }))).unwrap();
    model.closing[0][0] = false;
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after Saved mark neither offered nor deletable");
    assert!(matches!(pollster::block_on(store_hint_io(&real_disk)).unwrap(), StoreHint::Saved { at_ms: 99, bytes, sha256, .. } if bytes == saved_fp.bytes && sha256 == saved_fp.sha256));
    assert!(matches!(model.disk.copies[0].store_hint(), StoreHint::Saved { at_ms: 99, bytes, sha256, .. } if bytes == saved_fp.bytes && sha256 == saved_fp.sha256));
    let mut strict_store = open_real(&real_disk).unwrap();
    let strict_loaded = pollster::block_on(strict_store.load(ProjectLimits::default(), &cancel)).unwrap().unwrap();
    assert_eq!((strict_loaded.metadata.value["rev"].as_u64().unwrap() as u8, count_undo_steps(strict_loaded.editor)), (2, 2));
    assert_eq!(strict_store.mark(), Some(&saved_mark));
    drop(strict_store);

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
    model.close_copy(0, 0, CloseEnd::Unneeded).unwrap();
    drop(real_store);
    assert_eq!(read_real(&real_disk), read_model(&model.disk.copies[0]), "after mark_unneeded both deletable & rev 2 readable");
    assert!(read_real(&real_disk).1, "marked copy is deletable");

    let mut real_store = open_real(&real_disk).unwrap();
    let cp3 = real_capture(3, 3);
    pollster::block_on(real_store.checkpoint(&cp3, serde_json::json!({ "rev": 3 }).into(), &cancel)).unwrap();
    model.closing[0][0] = false;
    model.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 3, stacks: stacks_of(3, 3), place: 0 }).unwrap();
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
    assert!(model_unflushed.write_capture(0, ModelCapture { id: 1, key_idx: 0, rev: 4, stacks: stacks_of(4, 4), place: 0 }).is_err());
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
    let loaded_model = model_takeover.restore_copy(0, 1, 0).unwrap().unwrap();
    assert_eq!((loaded_model.rev, loaded_model.stacks.undo_len), (4, 4));
    takeover_real.restart(false);
    let mut md_lost = model_takeover.disk.copies[0].clone();
    md_lost.visible_slots = md_lost.durable_slots.clone();
    md_lost.visible_revs = md_lost.durable_revs;
    assert_eq!(read_real(&takeover_real), read_model(&md_lost), "failed takeover flush preserves older durable head on power loss");

    let mut real_store = open_real(&real_disk).unwrap();
    pollster::block_on(real_store.mark_unneeded()).unwrap();
    drop(real_store);
    model.close_copy(0, 0, CloseEnd::Unneeded).unwrap();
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

#[test]
fn held_picture_across_close_and_cancelled_reopen_still_reopens_copy() {
    let mut run = two_open_saved_run();
    let mut trace = Vec::new();
    for step in [
        Step::Do { action: BaseAction::HoldPicture(0, 0), cut: None },
        Step::Do { action: BaseAction::CommitPutAway(0, 0), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::HoldPicture(0, 0), cut: None },
        Step::Do { action: BaseAction::FinishReopen(0, 0, ReopenEnd::CancelBeforeInsert), cut: None },
        Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::FinishReopen(0, 0, ReopenEnd::Adopt), cut: None },
        Step::Do { action: BaseAction::HoldPicture(0, 0), cut: None },
        Step::Do { action: BaseAction::CommitPutAway(0, 0), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::QueueReopen(0, 0), cut: None },
        Step::Do { action: BaseAction::RunLane(0), cut: None },
        Step::Do { action: BaseAction::FinishReopen(0, 0, ReopenEnd::Adopt), cut: None },
    ] {
        trace.push(step);
        run.apply(step, &trace, true);
    }
    assert!(run.editors[0][0].is_some());
}

#[test]
fn stand_in_matches_real_session_stores_with_held_picture() {
    let root = std::env::temp_dir().join(format!("capy-model-held-{}", PortableId::random()));
    std::fs::create_dir_all(&root).unwrap();
    let stores = crate::session_stores::SessionStores::native(root.clone(), Arc::new(|| {}));
    let mut document = Document::new(PortableId::random(), 64, 64, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let target = document.working.target.unwrap();
    let tile = RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()), &vec![55; 256 * 256 * 4]).unwrap());
    *document.target_raster_mut(target).unwrap() = RasterRevision::backed(RasterData {
        tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] }, tile)].into(),
        ..Default::default()
    });
    let mut session = layer_ui::UiSession::new(crate::Renderer::default(), document, [256; 2], layer_ui::Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let fp = DestinationFingerprint::read(&b"model-held-pic"[..]).unwrap();
    let binding = stores.install_storage(1, &session).unwrap();
    let key = binding.key().to_owned();
    let mut cap = session.capture_session().unwrap();
    cap.state.destination = Some(fp.clone());
    cap.state.unpublished = false;
    let mut stamp = session.session_stamp();
    stamp.state = cap.state.clone();
    assert!(matches!(pollster::block_on(stores.checkpoint(1, cap.clone(), stamp, true).unwrap()), Ok(crate::session_stores::StoreResult::Checkpoint(_))));
    let held_picture = session.engine().document().clone();

    let keep = crate::session_stores::KeepCapture { capture: Arc::new(cap), file: fp.clone(), at_ms: 100 };
    assert_eq!(stores.put_away(1, MAX_SESSION_DRAWING_ID, keep).unwrap(), key);
    let (_, _, prepared) = stores.put_aways(0).pop().unwrap();
    assert!(matches!(pollster::block_on(stores.close_copy(&key, CloseEnd::Keep(Box::new(prepared))).unwrap()), Ok(crate::session_stores::StoreResult::MarkedUnneeded)));
    stores.finish_put_away(MAX_SESSION_DRAWING_ID);
    stores.release_key(&key);

    let generation = match layer_core::package::session_store::store_hint(&root.join(&key)).unwrap() {
        StoreHint::Saved { generation, .. } => generation,
        other => panic!("expected Saved hint, got {other:?}"),
    };
    let reopened = pollster::block_on(CopyOps::reopen_copy(&stores, MAX_SESSION_DRAWING_ID - 1, &key, generation, &fp));
    assert!(
        matches!(reopened, Ok(Some(ref r)) if r.editor.can_undo()),
        "real SessionStores reopen while picture clone is held must succeed, got {:?}",
        reopened.as_ref().map(|o| o.is_some())
    );
    drop((held_picture, session, stores));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn discarded_preview_job_changes_no_head_and_drops_when_gone_or_taken() {
    let stacks = ModelStacks::from_slices(0x11, &[0x11], &[]);
    let at_ms = 5_000;
    let mut disk = Disk::default();
    let s1 = Slot::new(1, 1, stacks, 0, Some(ModelMark::Discarded { at_ms }));
    let s2 = Slot::new(2, 1, stacks, 0, Some(ModelMark::Discarded { at_ms }));
    disk.copies[0].visible_slots = [Some(s2.clone()), Some(s1.clone())];
    disk.copies[0].durable_slots = [Some(s2), Some(s1)];
    disk.copies[0].visible_revs = 1u16 << 1;
    disk.copies[0].durable_revs = 1u16 << 1;
    let mut oracle = Oracle::default();
    oracle.drawings[0].written.insert((1, stacks));

    let stats = explore(disk.clone(), oracle.clone(), true, ORPHAN_DEPTH);
    assert!(stats.states >= 100, "discarded-preview model explored only {} states", stats.states);

    let mut run = LiveRun::new(disk, oracle, true);
    let mut trace = Vec::new();
    for step in [
        Step::Do { action: BaseAction::Start(0), cut: None },
        Step::Do { action: BaseAction::WritePreview(0, 0, at_ms + 1), cut: None },
    ] {
        trace.push(step);
        run.apply(step, &trace, true);
    }
    assert!(!run.env.lock().unwrap().disk.copies[0].visible_preview, "mismatched at_ms drops preview");
    let before_slots = run.env.lock().unwrap().disk.copies[0].visible_slots.clone();
    let step = Step::Do { action: BaseAction::WritePreview(0, 0, at_ms), cut: None };
    trace.push(step);
    run.apply(step, &trace, true);
    let env = run.env.lock().unwrap();
    assert!(env.disk.copies[0].visible_preview && env.disk.copies[0].durable_preview);
    assert_eq!(env.disk.copies[0].visible_slots, before_slots, "write_preview changes no head");
}
