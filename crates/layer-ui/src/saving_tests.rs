use super::*;
use crate::{gallery::{FolderId, GalleryEntryId}, session::{document_files::DocumentFiles, session_recovery::SessionCamera}};
use layer_core::{authored::PortableId, raster::{RasterData, RasterRevision, RasterWatercolor}, DocumentNames};
use std::{mem::replace, rc::Rc};
use SavePurpose::{Copy as CopyOnly, Plain};
use SaveStatus::{CleanNew as N, CleanSaved as C, Doubt as D, Saving as W, Unsaved as U};
use Step::*;

const X: usize = 0;
const Y: usize = 1;
const ALIAS_OF_X: usize = 2;
const SOMEONE_ELSE: usize = 2;
const MOVED_AWAY: usize = 3;
const A: u8 = 0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Reopen, New, Paste,
    Edit, Back, Amend, Wet, Settle, Rollback,
    Save, SaveAs, SaveCopy, SaveOver(SavePurpose, usize), Pick,
    Verified, Untouched, Uncertain, Gone, Stale, Moved, OldStays, RemovalUncertain, Trashed, PutBack,
    Leave, Copy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Canvas { checkpoint: u8, picture: u8 }

#[derive(Clone, Copy, Debug, PartialEq)]
struct Steps { canvases: [Canvas; 10], count: usize, at: usize }
impl Steps {
    fn first(canvas: Canvas) -> Self { Self { canvases: std::array::from_fn(|at| if at == 0 { canvas } else { Canvas::default() }), count: 1, at: 0 } }
    fn now(&self) -> Canvas { self.canvases[self.at] }
    fn edit(&mut self, canvas: Canvas) {
        self.at += 1;
        self.count = self.at + 1;
        self.canvases[self.at] = canvas;
        self.canvases[self.count..].fill(Canvas::default());
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Why { Gone, PerhapsWritten, Unnamed }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Facts { clean: Option<Canvas>, home: Option<usize>, first: Option<usize>, verified: Option<u8>, intended: u32, doubt: Option<Why> }
impl Facts {
    fn at_file(file: usize, canvas: Canvas) -> Self { Self { clean: Some(canvas), home: Some(file), verified: Some(canvas.picture), ..Self::default() } }
    fn perhaps_written(&mut self, file: usize, picture: u8) {
        if self.home.is_none() { self.first = Some(file); }
        self.intended |= 1 << picture;
        self.doubt = Some(Why::PerhapsWritten);
    }
    fn gone(&mut self) { (self.intended, self.doubt) = (0, Some(if self.verified.is_some() { Why::Gone } else { Why::Unnamed })); }
    fn unnamed(&mut self) { (self.verified, self.intended, self.doubt) = (None, 0, Some(Why::Unnamed)); }
    fn may_replace(&self, file: usize) -> u32 {
        if self.home.or(self.first) == Some(file) { self.verified.map_or(0, |picture| 1 << picture) | self.intended } else { 0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Job { key: SaveKey, purpose: SavePurpose, target: usize, picked: bool, found: bool, rights: u32, frozen: Option<Canvas>, protected: bool, landed: bool }

#[derive(Clone, Copy, Debug)]
struct Drawing {
    open: bool, steps: Steps, wet: bool, painted: u8, editor: u64,
    facts: Facts, job: Option<Job>, ended: Option<Job>, copy: Option<(Steps, Facts)>, stamp: Option<(u64, Steps)>,
}
impl Drawing {
    fn shown(&self) -> SaveStatus {
        if self.job.is_some() { return W; }
        if self.facts.doubt.is_some() { return D; }
        if self.wet || self.facts.clean != Some(self.steps.now()) { return U; }
        if self.facts.home.is_some() { C } else { N }
    }
}

#[derive(Clone, Copy, Debug)]
struct File { holds: Option<u8>, writer: usize }

struct Bench { pictures: Vec<Document>, places: [Place; 3], gallery: bool }
impl Bench {
    fn new(gallery: bool) -> Self {
        let mut document = Document::new(PortableId::random(), 16, 16, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let paint = document.artwork.paint.iter().next().unwrap().0;
        let pictures = (0..640u64).map(|index| {
            let (editor, picture) = (index / 32, (index % 32) as u8);
            let watercolor = Some(RasterWatercolor { wet_edge: picture.into(), burnt_edge: 0., edge_width: 0. });
            document.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(RasterData { tiles: Default::default(), watercolor });
            (document.owner, document.revision) = (editor, u64::from(picture) + 1);
            document.clone()
        }).collect();
        let outside = |name: &str| Place::Outside(DocumentLocation { uri: format!("/{name}"), name: name.into() });
        let inside = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("y.capy".into()) };
        let y = if gallery { Place::Gallery { reference: inside, path: None } } else { outside("y.capy") };
        Self { pictures, places: [outside("x.capy"), y, outside("shared/x.capy")], gallery }
    }
    fn work(&self, drawing: &Drawing) -> Work<'_> {
        let Canvas { checkpoint, picture } = drawing.steps.now();
        Work { checkpoint: checkpoint.into(), document: &self.pictures[drawing.editor as usize * 32 + usize::from(picture)], unsettled: drawing.wet }
    }
    fn stamp(&self, drawing: &Drawing) -> EditorStamp {
        let Steps { canvases, at, count } = drawing.steps;
        let Work { checkpoint, document, .. } = self.work(drawing);
        let checkpoints = |canvases: &[Canvas]| canvases.iter().map(|canvas| canvas.checkpoint.into()).collect();
        EditorStamp { editor: drawing.editor, checkpoint, paint: SavedRasters::content_of(&document.artwork), undo: checkpoints(&canvases[..at]), redo: checkpoints(&canvases[at + 1..count]) }
    }
    fn capy(&self, picture: u8) -> DestinationFingerprint { DestinationFingerprint { bytes: picture.into(), sha256: "0".repeat(64) } }
}

#[derive(Clone)]
struct World<'a> {
    bench: &'a Bench, files: [File; 2], drawings: [Drawing; 2],
    code: [Saving; 2], stored: [Option<Rc<(SessionDocumentState, EditorStamp)>>; 2], seen: [SaveStatus; 2],
}

fn ensure(holds: bool, broken: impl FnOnce() -> String) -> Result<(), String> { if holds { Ok(()) } else { Err(broken()) } }

impl<'a> World<'a> {
    fn new(bench: &'a Bench) -> Self {
        let canvas = Canvas { checkpoint: 0, picture: A };
        let (steps, facts) = (Steps::first(canvas), Facts::at_file(X, canvas));
        let drawing = Drawing { open: false, steps, wet: false, painted: 0, editor: 0, facts, job: None, ended: None, copy: None, stamp: None };
        let files = [File { holds: Some(A), writer: SOMEONE_ELSE }, File { holds: None, writer: SOMEONE_ELSE }];
        let mut world = Self { bench, files, drawings: [0, 1].map(|editor| Drawing { editor, ..drawing }), code: Default::default(), stored: [None, None], seen: [C; 2] };
        assert!((0..2).all(|d| world.take(d, Reopen).unwrap()));
        world
    }
    fn file(&self, place: usize) -> File { self.files[place % 2] }
    fn begin(&mut self, d: usize, step: Step) -> bool {
        let Drawing { open, facts, copy, editor, job, ended, .. } = self.drawings[d];
        if open && step != Reopen { return false; }
        let held = facts.home.and_then(|home| Some((home, self.file(home).holds?)));
        let (steps, facts, source) = match (copy, held) {
            _ if step != Reopen => {
                let canvas = self.paint(d, None);
                self.drawings[d].copy = None;
                let (clean, source) = if step == New { (Some(canvas), BeginSource::Clean) } else { (None, BeginSource::Unowned) };
                (Steps::first(canvas), Facts { clean, ..Facts::default() }, source)
            }
            (Some((steps, facts)), _) if open => (steps, facts, BeginSource::Restored(Box::new(self.stored[d].as_deref().unwrap().0.clone()))),
            (_, Some((home, picture))) => {
                let kept = copy.map(|(steps, _)| steps).filter(|steps| steps.now().picture == picture);
                let steps = kept.unwrap_or_else(|| Steps::first(Canvas { checkpoint: 0, picture }));
                let (place, fingerprint) = (self.bench.places[home].clone(), self.bench.capy(picture));
                (steps, Facts::at_file(home, steps.now()), BeginSource::Bound { place, fingerprint })
            }
            (Some((steps, _)), None) => (steps, Facts::default(), BeginSource::Unowned),
            (None, None) => return false,
        };
        let drawing = &mut self.drawings[d];
        *drawing = Drawing { open: true, wet: false, steps, facts, editor: editor + 2, job: None, ended: job.or(ended), ..*drawing };
        self.code[d] = Saving::begin(&self.bench.work(drawing), source, self.bench.gallery);
        true
    }
    fn paint(&mut self, d: usize, amended: Option<u8>) -> Canvas {
        let painted = &mut self.drawings[d].painted;
        *painted += 1;
        Canvas { checkpoint: amended.unwrap_or(*painted), picture: *painted * 2 - 1 + d as u8 }
    }
    fn work(&mut self, d: usize, step: Step) -> bool {
        let steps = self.drawings[d].steps;
        match step {
            Edit => { let canvas = self.paint(d, None); self.drawings[d].steps.edit(canvas); }
            Amend if steps.at > 0 => self.drawings[d].steps.canvases[steps.at] = self.paint(d, Some(steps.now().checkpoint)),
            Back if steps.at > 0 => self.drawings[d].steps.at -= 1,
            Back if steps.count > 1 => self.drawings[d].steps.at += 1,
            _ => return false,
        }
        true
    }
    fn save(&mut self, d: usize, step: Step) -> Result<bool, String> {
        let (drawing, code) = (&mut self.drawings[d], &mut self.code[d]);
        let (shown, home) = (drawing.shown(), drawing.facts.home.or(drawing.facts.first));
        let other = if drawing.facts.home == Some(Y) { X } else { Y };
        let (purpose, target, picked) = match step {
            Save => (Plain, home.unwrap_or(Y), home.is_none()),
            SaveAs => (SavePurpose::SaveAs, other, true),
            SaveOver(purpose, place) => (purpose, place, true),
            _ => (CopyOnly, other, true),
        };
        let allowed = shown != W && (step != Save || shown != C);
        let offered = code.status(&self.bench.work(drawing)).can_plain_save();
        ensure(step != Save || offered == allowed, || format!("Save is offered: {offered}, the drawing is {shown:?}"))?;
        if !allowed && shown == C { return Ok(false); }
        let key = if allowed { code.alloc_key(drawing.editor, 1) } else { SaveKey { editor: drawing.editor, epoch: 1, token: u64::MAX } };
        let reserved = code.save(key, SaveStep::Reserve { purpose, target: (!picked).then(|| self.bench.places[target].clone()) });
        ensure(reserved.is_ok() == allowed, || format!("a Save began: {reserved:?}, the drawing is {shown:?}"))?;
        ensure(drawing.ended.is_none_or(|job| job.key != key), || "two Saves share a key".into())?;
        let (found, rights) = (self.files[target % 2].holds.is_some(), drawing.facts.may_replace(target));
        if allowed { drawing.job = Some(Job { key, purpose, target, picked, found, rights, frozen: None, protected: false, landed: false }); }
        self.freeze(d).map(|()| allowed)
    }
    fn freeze(&mut self, d: usize) -> Result<(), String> {
        let drawing = &mut self.drawings[d];
        let work = self.bench.work(drawing);
        let Some(job) = drawing.job.as_mut().filter(|job| job.frozen.is_none() && !drawing.wet) else { return Ok(()) };
        job.frozen = Some(drawing.steps.now());
        self.code[d].save(job.key, SaveStep::Freeze(Point::of(work.checkpoint, &work.document.artwork)))
    }
    fn write(&mut self, d: usize, lands: bool) -> bool {
        let Some(mut job) = self.drawings[d].job else { return false };
        let Some(frozen) = job.frozen.filter(|_| !job.landed) else { return job.landed };
        let known = self.file(job.target).holds.is_none_or(|holds| job.rights & (1 << holds) != 0);
        if !known && !job.picked && self.file(Y).holds.is_none() { (job.target, job.found) = (Y, false); }
        let admitted = match self.file(job.target).holds {
            Some(_) => job.protected && (known || job.picked && job.found),
            None => !job.found,
        };
        if !admitted { return false; }
        job.landed = lands;
        if lands { self.files[job.target % 2] = File { holds: Some(frozen.picture), writer: d }; }
        self.drawings[d].job = Some(job);
        true
    }
    fn tell(&mut self, d: usize, place: usize, outcome: FileOutcome, last: bool) -> Result<(), String> {
        let (job, place) = (self.drawings[d].job, Some(self.bench.places[place].clone()));
        let credited = matches!(outcome, FileOutcome::Verified(_)) && last && self.drawings[d].facts.home.is_some();
        if let Some(Job { key, .. }) = job {
            let strayed = self.code[1 - d].answer(Some(key), place.clone(), outcome.clone(), last)?;
            ensure(!strayed.accepted, || "an answer for one drawing was taken by the other".into())?;
        }
        let effect = self.code[d].answer(job.map(|job| job.key), place, outcome, last)?;
        ensure(effect.accepted && effect.verified == credited, || format!("the answer had the effect {effect:?}"))?;
        if last { (self.drawings[d].job, self.drawings[d].ended) = (None, job.or(self.drawings[d].ended)); }
        Ok(())
    }
    fn look_at_own_file(&mut self, d: usize, job: Job) -> Result<(), String> {
        let facts = &mut self.drawings[d].facts;
        let home = facts.home.unwrap();
        let holds = self.files[home % 2].holds;
        let outcome = match job.frozen.filter(|frozen| holds == Some(frozen.picture)) {
            _ if holds.is_some() && holds == facts.verified => FileOutcome::Untouched,
            Some(frozen) => { *facts = Facts::at_file(home, frozen); FileOutcome::Verified(self.bench.capy(frozen.picture)) }
            None => { facts.unnamed(); FileOutcome::UnnamedDoubt }
        };
        self.tell(d, home, outcome, true)
    }
    fn answer(&mut self, d: usize, step: Step) -> Result<bool, String> {
        let written = matches!(step, Verified | Uncertain) && self.write(d, step == Verified || d == 0);
        let facts = &mut self.drawings[d].facts;
        let Some(job) = self.drawings[d].job.filter(|job| written || (step != Uncertain && !job.landed)) else { return Ok(false) };
        let (own, master) = (facts.home == Some(job.target), job.purpose != CopyOnly);
        let last = facts.home.is_none() || job.purpose == Plain;
        let missing = step == Verified && job.found && self.files[job.target % 2].holds.is_none();
        match (step, job.frozen) {
            (Verified, Some(frozen)) if written => {
                if own || master { *facts = Facts::at_file(job.target, frozen); }
                self.tell(d, job.target, FileOutcome::Verified(self.bench.capy(frozen.picture)), own || master || last)?;
            }
            (Uncertain, Some(frozen)) => {
                if own || (facts.home.is_none() && master) { facts.perhaps_written(job.target, frozen.picture); }
                self.tell(d, job.target, FileOutcome::Unverified(vec![self.bench.capy(frozen.picture)]), last)?;
            }
            _ if missing => {
                if own { facts.gone(); }
                self.tell(d, job.target, FileOutcome::Gone, last)?;
            }
            _ => self.tell(d, job.target, FileOutcome::Untouched, last)?,
        }
        if self.drawings[d].job.is_some() { self.look_at_own_file(d, job)?; }
        Ok(true)
    }
    fn stale(&mut self, d: usize) -> Result<bool, String> {
        let Some(job) = self.drawings[d].ended else { return Ok(false) };
        for code in &mut self.code {
            let written = FileOutcome::Verified(self.bench.capy(job.frozen.map_or(A, |frozen| frozen.picture)));
            let effect = code.answer(Some(job.key), Some(self.bench.places[job.target].clone()), written, true)?;
            ensure(!effect.accepted, || "an answer to an ended Save was taken".into())?;
        }
        Ok(true)
    }
    fn change_outside(&mut self, d: usize, step: Step) -> Result<bool, String> {
        let Drawing { facts: Facts { home: Some(home), .. }, job, .. } = self.drawings[d] else { return Ok(false) };
        let (to, file) = (1 - home % 2, self.file(home));
        let written = |d: usize| self.drawings[d].job.is_some_and(|job| job.landed && job.target % 2 == home % 2);
        if written(d) || (step != Gone && written(1 - d)) { return Ok(false); }
        if step == Gone {
            self.files[home % 2] = File { holds: None, writer: SOMEONE_ELSE };
            self.drawings[d].facts.gone();
            if let Some(job) = self.drawings[d].job.as_mut().filter(|job| job.target == home) { job.found = false; }
            return self.tell(d, home, FileOutcome::Gone, job.is_none()).map(|()| true);
        }
        if step != Trashed && self.file(to).holds.is_some() { return Ok(false); }
        if step != Trashed { self.files[to] = file; }
        if matches!(step, Moved | Trashed) { self.files[home % 2] = File { holds: None, writer: MOVED_AWAY }; }
        for told in 0..2 {
            if step != OldStays { self.withdraw_rights_in_the_stored_copy(told, home); }
            let Drawing { open: true, facts, .. } = &mut self.drawings[told] else { continue };
            if facts.home != Some(home) { continue; }
            let outcome = match step {
                Moved => { facts.home = Some(to); FileOutcome::MovedTo(self.bench.places[to].clone()) }
                Trashed => { *facts = Facts::default(); FileOutcome::Removed }
                OldStays => FileOutcome::Untouched,
                _ => { facts.unnamed(); FileOutcome::UnnamedDoubt }
            };
            let effect = self.code[told].answer(None, Some(self.bench.places[home].clone()), outcome, true)?;
            ensure(effect.accepted, || "a proved change of its file was refused".into())?;
        }
        Ok(true)
    }
    fn withdraw_rights_in_the_stored_copy(&mut self, d: usize, home: usize) {
        let Some((_, facts)) = self.drawings[d].copy.as_mut().filter(|(_, facts)| facts.home == Some(home)) else { return };
        facts.unnamed();
        let (stored, _) = Rc::make_mut(self.stored[d].as_mut().unwrap());
        (stored.destination, stored.doubt, stored.unpublished) = (None, None, true);
    }
    fn copy(&mut self, d: usize) -> bool {
        let drawing = &mut self.drawings[d];
        if drawing.wet { return false; }
        let (mut facts, mut files) = (drawing.facts, DocumentFiles::default());
        files.saving = self.code[d].clone();
        let camera = SessionCamera { center: [0.; 2], zoom: 1., rotation: 0., flipped: [false; 2], zoom_locked: false, rotation_locked: false };
        let mut state = files.session_state(&Default::default(), camera, [false; 2], None);
        if let Some(Job { frozen: Some(frozen), target, purpose, protected, .. }) = &mut drawing.job {
            (*protected, state.unpublished) = (true, true);
            if facts.home == Some(*target) || (facts.home.is_none() && *purpose != CopyOnly) {
                facts.perhaps_written(*target, frozen.picture);
                let written = (0..32).filter(|picture| facts.intended & (1 << picture) != 0).map(|picture| self.bench.capy(picture)).collect();
                state.doubt = Some(DestinationDoubt { target: self.bench.places[*target].target(), reason: DoubtReason::Unverified { written } });
            } else if facts.home.is_none() {
                facts.clean = None;
            } else if facts.doubt.is_none() {
                facts.unnamed();
            }
        }
        (drawing.copy, self.stored[d]) = (Some((drawing.steps, facts)), Some(Rc::new((state, self.bench.stamp(drawing)))));
        drawing.stamp = Some((drawing.editor, drawing.steps));
        if d == 0 { self.write(d, true); }
        true
    }
    fn leave(&mut self, d: usize) -> Result<bool, String> {
        let (bench, drawing) = (self.bench, &mut self.drawings[d]);
        let [own, others] = [d, 1 - d].map(|d| self.stored[d].as_deref().map(|(_, stamp)| stamp));
        let (work, now, owed) = (bench.work(drawing), bench.stamp(drawing), drawing.steps.count > 1);
        let goes = match drawing.shown() {
            C if owed => drawing.stamp == Some((drawing.editor, drawing.steps)),
            N | C => !owed,
            _ => false,
        };
        let trimmed = [EditorStamp { undo: vec![], ..now.clone() }, EditorStamp { redo: vec![], ..now.clone() }];
        for stamp in trimmed.iter().chain(others).filter(|stamp| owed && **stamp != now) {
            ensure(self.code[d].leave(&work, &now, LeaveProof::Kept(stamp.clone())).is_err(), || format!("left {now:?} with the proof for {stamp:?}"))?;
        }
        let saved = self.code[d].leave(&work, &now, LeaveProof::SavedOnly);
        ensure(saved.is_ok() == matches!(drawing.shown(), N | C), || format!("without a place for steps: {saved:?}"))?;
        let proof = own.filter(|_| owed).cloned().map_or(LeaveProof::NothingOwed, LeaveProof::Kept);
        let left = self.code[d].leave(&work, &now, proof);
        ensure(left.is_ok() == goes, || format!("leaves: {left:?}, the text says {goes}"))?;
        drawing.open = !goes;
        if goes && !owed { drawing.copy = None; }
        Ok(goes)
    }
    fn take(&mut self, d: usize, step: Step) -> Result<bool, String> {
        if !self.drawings[d].open && !matches!(step, Reopen | New | Paste) { return Ok(false); }
        let taken = match step {
            Reopen | New | Paste => self.begin(d, step),
            Edit | Back | Amend => self.work(d, step),
            Wet | Rollback => replace(&mut self.drawings[d].wet, step == Wet) != (step == Wet),
            Settle => replace(&mut self.drawings[d].wet, false) && self.work(d, Edit) && self.freeze(d).map(|()| true)?,
            Save | SaveAs | SaveCopy | SaveOver(..) => self.save(d, step)?,
            Pick => {
                let job = self.drawings[d].job.as_mut().unwrap();
                (job.target, job.picked, job.found, job.rights) = (Y, true, self.files[Y].holds.is_some(), 0);
                true
            }
            Stale | Verified if step == Stale || self.drawings[d].job.is_none() => self.stale(d)?,
            Verified | Untouched | Uncertain => self.answer(d, step)?,
            PutBack => replace(&mut self.files[X], File { holds: Some(A), writer: SOMEONE_ELSE }).holds.is_none(),
            Leave => self.leave(d)?,
            Copy => self.copy(d),
            _ => self.change_outside(d, step)?,
        };
        (0..2).try_for_each(|of| self.check(d, step, of).map_err(|broken| format!("drawing {}: {broken}", of + 1)))?;
        Ok(taken)
    }
    fn check(&mut self, d: usize, step: Step, of: usize) -> Result<(), String> {
        let drawing = &self.drawings[of];
        let home = drawing.facts.home.map(|home| self.file(home));
        let kept = home.is_some_and(|file| file.holds == Some(drawing.steps.now().picture) || file.writer != of);
        if !drawing.open {
            let copied = drawing.copy.is_some_and(|(steps, _)| steps == drawing.steps);
            return ensure(copied || (drawing.steps.count == 1 && (home.is_none() || kept)), || "work or steps are lost".into());
        }
        let (code, text) = (&mut self.code[of], drawing.shown());
        let status = code.status(&self.bench.work(drawing));
        let before = replace(&mut self.seen[of], status);
        ensure(status == text, || format!("shows {status:?}, the text says {text:?}"))?;
        ensure(status != C || kept, || "shows no changes, but its file holds another picture".into())?;
        ensure(status != C || home.is_some_and(|file| file.writer != MOVED_AWAY), || "shows no changes at a place its file has left".into())?;
        let told = d == of || matches!(step, Moved | RemovalUncertain | Trashed);
        ensure(before == status || told, || "changed by a step of the other drawing".into())?;
        let settles = matches!(step, Verified | Edit | Back | Amend | Rollback | Reopen | New | Paste);
        ensure(!matches!(before, U | D) || status.unsaved() || settles, || format!("{before:?} ended without a Save"))?;
        let own = drawing.facts.home.map(|home| self.bench.places[home].target());
        ensure(code.bound_target() == own, || format!("belongs to {:?}, the text says {own:?}", code.bound_target()))?;
        let known = code.known_fingerprints().iter().fold(0u32, |known, file| known | 1 << file.bytes);
        let allowed = drawing.facts.home.map_or(0, |home| drawing.facts.may_replace(home));
        ensure(known == allowed, || format!("may replace the pictures {known:b}, the text says {allowed:b}"))?;
        let nameless = matches!(code.doubt, Some(Doubt::Unnamed));
        ensure(own.is_none() || (known == 0) == nameless, || format!("knows the pictures {known:b} of its file, without a name: {nameless}"))?;
        let running = code.save.as_ref().map(|save| (save.key, save.frozen.as_ref().map(|point| point.checkpoint)));
        let asked = drawing.job.map(|job| (job.key, job.frozen.map(|frozen| u64::from(frozen.checkpoint))));
        ensure(running == asked, || format!("runs the Save {running:?}, asked was {asked:?}"))
    }
    fn walk(&self, choices: &[(usize, Step)], length: usize, walked: &mut u64, taken: &mut Vec<(usize, Step)>) -> Result<(), String> {
        for &(d, step) in choices {
            taken.push((d, step));
            *walked += 1;
            let mut next = self.clone();
            next.take(d, step)?;
            if length > 1 { next.walk(choices, length - 1, walked, taken)?; }
            taken.pop();
        }
        Ok(())
    }
}

fn walk_all(bench: &Bench, steps: &[Step], length: usize) -> u64 {
    let choices: Vec<_> = (0..2).flat_map(|d| steps.iter().map(move |step| (d, *step))).collect();
    let (world, mut walked) = (World::new(bench), 0);
    if world.walk(&choices, length, &mut walked, &mut Vec::new()).is_ok() { return walked; }
    let mut taken = Vec::new();
    let broken = (1..=length).find_map(|shortest| world.walk(&choices, shortest, &mut 0, &mut taken).err()).unwrap();
    let words: Vec<_> = taken.iter().map(|(d, step)| format!("drawing {}: {step:?}", d + 1)).collect();
    panic!("{broken}\n  after {}", words.join(", then "));
}

#[test]
fn six_changes_of_two_drawings_in_every_order() {
    assert_eq!(walk_all(&Bench::new(false), &[Reopen, Edit, Save, Verified, Leave, Copy], 6), 3_257_436);
}

#[test]
fn every_kind_of_the_six_changes_in_every_order() {
    let steps = [Reopen, New, Paste, Edit, Back, Amend, Save, SaveAs, SaveCopy, Verified, Untouched, Uncertain, Gone, Moved, Trashed, Stale, Leave, Copy];
    assert_eq!(walk_all(&Bench::new(true), &steps, 4), 1_727_604);
}

type Story<'a> = (&'a str, &'a [(usize, Step, SaveStatus)], [Option<u8>; 2]);

#[test]
fn longer_stories_end_as_the_text_says() {
    let (over_x, over_alias, as_alias) = (SaveOver(CopyOnly, X), SaveOver(CopyOnly, ALIAS_OF_X), SaveOver(SavePurpose::SaveAs, ALIAS_OF_X));
    let stories: &[Story] = &[
        ("wet paint never settles", &[(0, Wet, U), (0, Save, W), (0, Untouched, U), (0, Rollback, C)], [Some(A), None]),
        ("wet paint settles during the Save", &[(0, Wet, U), (0, Save, W), (0, Settle, W), (0, Copy, W), (0, Verified, C)], [Some(1), None]),
        ("gone, picker, cancel", &[(0, Edit, U), (0, Save, W), (0, Gone, W), (0, Pick, W), (0, Untouched, D), (0, Back, D)], [None, None]),
        ("gone, picker, saved", &[(0, Edit, U), (0, Save, W), (0, Gone, W), (0, Pick, W), (0, Verified, C)], [None, Some(1)]),
        ("proof of the Save before", &[(0, Edit, U), (0, Save, W), (0, Copy, W), (0, Verified, C), (0, Edit, U), (0, Save, W), (0, Verified, U)], [Some(1), None]),
        ("newer copy during the Save", &[(1, Edit, U), (1, Save, W), (1, Copy, W), (1, Edit, W), (1, Copy, W), (1, Verified, U), (1, Back, C)], [Some(2), None]),
        ("two writers, the first wins", &[(0, Edit, U), (1, Edit, U), (0, Save, W), (1, Save, W), (0, Copy, W), (1, Copy, W), (1, Verified, C), (0, Verified, C)], [Some(1), Some(2)]),
        ("two writers, the second wins", &[(0, Edit, U), (1, Edit, U), (0, Save, W), (1, Save, W), (1, Copy, W), (1, Verified, C), (0, Copy, W), (0, Verified, C)], [Some(2), Some(1)]),
        ("replaced in a file dialog", &[(0, Edit, U), (0, SaveAs, W), (0, Verified, C), (0, Edit, U), (0, SaveAs, W), (0, Copy, W), (0, Verified, C), (1, Edit, U), (1, Save, W), (1, Copy, W), (1, Verified, U), (1, Back, C)], [Some(3), Some(1)]),
        ("copy onto the own file", &[(0, Edit, U), (0, over_x, W), (0, Copy, W), (0, Verified, C), (0, Edit, U), (0, Save, W), (0, Copy, W), (0, Verified, C)], [Some(3), None]),
        ("copy onto the own file by another address", &[(0, Edit, U), (0, over_alias, W), (0, Copy, W), (0, Verified, C), (0, Edit, U), (0, Save, W), (0, Copy, W), (0, Verified, C)], [Some(3), None]),
        ("such a copy without an answer", &[(0, Edit, U), (0, over_alias, W), (0, Copy, W), (0, Uncertain, C)], [Some(1), None]),
        ("Save As over the own file by another address", &[(0, Edit, U), (0, as_alias, W), (0, Copy, W), (0, Verified, C), (0, Edit, U), (0, Save, W), (0, Copy, W), (0, Verified, C)], [Some(3), None]),
        ("moved, but the old one stays", &[(0, OldStays, C), (0, Edit, U), (0, Save, W), (0, Copy, W), (0, Verified, C)], [Some(1), Some(A)]),
        ("moved, perhaps the old one stays", &[(0, RemovalUncertain, D), (0, Save, W), (0, Copy, W), (0, Verified, D)], [Some(A), Some(A)]),
        ("moved with a doubt", &[(1, Edit, U), (1, Save, W), (1, Copy, W), (1, Uncertain, D), (1, Moved, D), (1, Save, W), (1, Copy, W), (1, Verified, C)], [None, Some(2)]),
        ("into Trash with changes", &[(0, Edit, U), (0, Trashed, U), (0, Back, U), (0, Save, W), (0, Verified, C)], [None, Some(A)]),
        ("restart after the file was written", &[(0, Edit, U), (0, Save, W), (0, Copy, W), (0, Reopen, D), (0, Stale, D), (0, Save, W), (0, Copy, W), (0, Verified, C)], [Some(1), None]),
        ("restart before the file was written", &[(1, Edit, U), (1, Save, W), (1, Copy, W), (1, Reopen, D), (1, Stale, D), (1, Save, W), (1, Copy, W), (1, Verified, C)], [Some(2), None]),
        ("first file perhaps written", &[(0, Trashed, U), (0, Save, W), (0, Copy, W), (0, Uncertain, D), (0, Copy, D), (0, Reopen, D)], [None, Some(A)]),
        ("first file by Save As perhaps written", &[(0, Trashed, U), (0, as_alias, W), (0, Copy, W), (0, Uncertain, D), (0, Copy, D), (0, Reopen, D)], [Some(A), None]),
        ("a right that was lost stays lost", &[(0, Edit, U), (0, SaveCopy, W), (0, Copy, W), (0, Reopen, D), (0, Gone, D), (0, Save, W), (0, Uncertain, D)], [Some(1), Some(1)]),
        ("the old file is put back during the Save", &[(1, Edit, U), (1, Save, W), (1, Copy, W), (1, Moved, W), (1, PutBack, W), (1, Verified, C)], [Some(2), Some(A)]),
        ("the file is renamed during the Save", &[(1, Edit, U), (1, Save, W), (1, Copy, W), (1, Moved, W), (1, Verified, U), (1, Save, W), (1, Copy, W), (1, Verified, C)], [None, Some(2)]),
    ];
    for bench in [Bench::new(false), Bench::new(true)] {
        for (story, steps, files) in stories {
            let mut world = World::new(&bench);
            for (index, &(d, step, shown)) in steps.iter().enumerate() {
                assert_eq!(world.take(d, step), Ok(true), "{story}: {index} {step:?}");
                assert_eq!(world.seen[d], shown, "{story}: {index} {step:?}");
            }
            assert_eq!(world.files.map(|file| file.holds), *files, "{story}");
        }
    }
}

#[test]
fn older_copies_give_no_right_to_replace_what_they_cannot_name() {
    let bench = Bench::new(false);
    let mut world = World::new(&bench);
    world.take(0, Copy).unwrap();
    let kept = world.stored[0].as_ref().unwrap().0.clone();
    let foreign = Some(DestinationDoubt { target: bench.places[Y].target(), reason: DoubtReason::Unverified { written: vec![bench.capy(1)] } });
    let gallery = Some(Bench::new(true).places[Y].origin());
    for old in [
        SessionDocumentState { destination: None, ..kept.clone() },
        SessionDocumentState { destination: None, location: None, gallery, ..kept.clone() },
        SessionDocumentState { doubt: foreign, ..kept },
    ] {
        let work = bench.work(&world.drawings[0]);
        let mut code = Saving::begin(&work, BeginSource::Restored(Box::new(old)), false);
        assert!(code.has_file() && code.status(&work) == D && code.known_fingerprints().is_empty());
    }
}
