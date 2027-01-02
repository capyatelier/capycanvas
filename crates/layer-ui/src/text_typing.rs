use super::*;
use super::{filter_trial::ScenePreviewOwner, text_convert::{PathsJob, PathsReply, TextToPaths}, text_layout_queue::{EditLayoutJob, EditLayoutReply, TextChange, TextEditMode}, text_letter_properties::TextPropertySnapshot, text_letters::{EditableTextItem, LetterBox, LetterGeometry, fill_style_for_color}, text_look::{self, TextLook, TextNow}, text_path::cut_off, text_waiting::{SetTexts, UnsetLayer, WaitingTexts, set_texts}, text_words::{Caret, TextMove, TextSpan, Words, text_name}, transform_frame::translation};
use layer_core::{Edit, Point, Revision, authored::{Affine64, Image, text::{CharStyle, Frame, FrameKind, BoxSizing, ParagraphStyle, ResultMode, Story, TextRange, TextResult, TextState, WritingMode}, text_edits::StoryClip, vector::{ItemId, Record, TextPlane, VectorObject, origin_shift}}};
use layer_render::CursorSegment;
use crate::{font_files::LibraryFonts, font_replacements::replaced_fonts, fonts::{FontGroup, FontPick, FontPreview, FontShelf, FontWords}};
use layer_text::{AutoBlockAdjustment, Candidates, CaretPos, ComposeInput, Composer, EditMap, FaceKey, FontSource, HitResult, Load, Outcome, Proposal, ProposalMedia, Query, SelectionRange, Work};
use std::{collections::{BTreeSet, VecDeque}, sync::{Arc, Mutex, OnceLock}, time::Duration};
use web_time::Instant;

#[path = "text_canvas.rs"]
mod canvas;
#[path = "text_reading.rs"]
mod reading;

pub use reading::ReadingFieldView;

pub(super) struct TypingCutTarget {
    pub(super) layer: Option<OccurrenceHandle>,
    pub(super) frame: Arc<Frame>,
    pub(super) links: Vec<ItemId>,
    pub(super) box_rect: Option<[f64; 4]>,
    pub(super) plane: TextPlane,
    pub(super) vertical: bool,
}

const PAUSE: Duration = Duration::from_secs(1);
const DROP_RECOVERY: Duration = Duration::from_millis(200);
const LIFTED_GAP: f32 = 12.;
const SELECTION_TINT: [u8; 3] = [53, 132, 228];
const SELECTION_OPACITY: f32 = 0.38;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TextAction {
    New,
    Edit,
    SendLetterBack,
    BringLetterForward,
    ResetLetter,
    Kern { to: TextMove, big: bool },
    SetKern { em: Option<f64> },
    Write { write: TextWrite },
    Paste { text: String },
    Step { to: TextMove, span: TextSpan, extend: bool },
    Erase { forward: bool, span: TextSpan },
    Reach { point: [f64; 2], reach: TextReach },
    Look { look: TextLook },
    Fonts {
        #[serde(default, skip_serializing_if = "Option::is_none")] beside: Option<[i32; 4]>,
        #[serde(default, skip_serializing_if = "Option::is_none")] layer: Option<u64>,
    },
    Font { pick: FontPick, #[serde(default, skip_serializing_if = "Option::is_none")] group: Option<FontGroup> },
    FavoriteFont { pick: FontPick, favorite: bool },
    AddFont,
    SelectAll,
    Copy,
    Cut,
    FinishMarked,
    Done,
    OpenReading,
    SetReadingInput { text: String },
    ReadingUndo,
    ReadingRedo,
    ReadingNext,
    ReadingPrevious,
    AcceptReading,
    CancelReading,
    RemoveReading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextReach { Caret, Extend, Word, Paragraph }

impl TextAction {
    pub(super) fn typed(key: &str, modifiers: Modifiers) -> Option<Self> {
        if modifiers.command || modifiers.alt { return None; }
        let write = |text: &str| Some(Self::Write { write: TextWrite::text(text) });
        let step = |to| Some(Self::Step { to, span: TextSpan::Letter, extend: modifiers.shift });
        match key {
            "F2" if !modifiers.shift => Some(Self::OpenReading),
            "Enter" => write(if modifiers.shift { TextWrite::LINE_BREAK } else { "\n" }),
            "Backspace" | "Delete" => Some(Self::Erase { forward: key == "Delete", span: TextSpan::Letter }),
            "ArrowLeft" => step(TextMove::Left),
            "ArrowRight" => step(TextMove::Right),
            "ArrowUp" => step(TextMove::Up),
            "ArrowDown" => step(TextMove::Down),
            _ => (key.chars().count() == 1).then(|| write(key)).flatten(),
        }
    }
    fn needs_layout(&self) -> bool {
        matches!(self, Self::Step { .. } | Self::Erase { .. } | Self::Reach { .. } | Self::Kern { .. } | Self::SetKern { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextTypingView {
    pub words: Arc<str>,
    pub anchor: u32,
    pub caret: u32,
    pub caret_rect: [f32; 4],
    pub composing: bool,
    #[serde(default)]
    pub vertical: bool,
    #[serde(default)]
    pub reset_seq: u64,
    pub bold: bool,
    pub italic: bool,
    pub taps: u64,
    pub reading: Option<ReadingFieldView>,
    pub holds_letters: bool,
    pub keyboard: bool,
}

pub trait TextLayout: Send + Sync {
    fn fonts(&self) -> &dyn FontSource;
    fn compose(&self, input: &ComposeInput, work: &mut Work<'_>, at_once: bool) -> Outcome;
}

pub struct Typesetter { composer: Mutex<Composer>, fonts: Arc<LibraryFonts> }
impl Typesetter {
    pub fn new(fonts: Arc<LibraryFonts>) -> Self { Self { composer: Mutex::default(), fonts } }
}
impl TextLayout for Typesetter {
    fn fonts(&self) -> &dyn FontSource { &*self.fonts }
    fn compose(&self, input: &ComposeInput, work: &mut Work<'_>, at_once: bool) -> Outcome {
        if at_once { return Composer::new().compose(input, &FontsAtHand(&*self.fonts), work); }
        let mut composer = self.composer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.fonts.take_dropped() { composer.clear_caches(); }
        composer.compose(input, &*self.fonts, work)
    }
}

fn plus(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] + b[0], a[1] + b[1]] }
fn minus(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] - b[0], a[1] - b[1]] }
pub(super) fn holds_only_texts(object: &VectorObject) -> bool {
    object.records().all(|(_, record)| matches!(record, Record::Text(_) | Record::Group(_) | Record::End)) && object.records().any(|(_, record)| record.text().is_some())
}
pub(super) fn text_box([width, height]: [f64; 2]) -> Frame { Frame { sizing: Some(BoxSizing::AutoBlock), ..Frame::box_frame(width, height) } }

#[derive(Clone, Default)]
pub(super) struct Pictures(Arc<[(ProposalMedia, Image)]>);
impl Pictures {
    pub fn next(&self, media: Vec<ProposalMedia>) -> Result<Self, String> {
        media.into_iter().map(|picture| {
            let image = match self.0.iter().find(|(known, _)| *known == picture) { Some((_, image)) => image.clone(), None => picture.to_image()? };
            Ok((picture, image))
        }).collect::<Result<_, String>>().map(Self)
    }
    pub fn images(&self) -> Vec<Image> { self.0.iter().map(|(_, image)| image.clone()).collect() }
}

#[derive(Clone)]
struct Laid { token: Arc<()>, words: Words, frame: Arc<Frame>, links: Option<Box<[ItemId]>>, placement: Affine64, slip: [f64; 2], result: Option<Arc<TextResult>>, pictures: Pictures, map: Arc<EditMap>, letters: Arc<OnceLock<LetterGeometry>>, revision: u64, step: u64 }
impl Laid {
    fn letters(&self) -> Option<&LetterGeometry> {
        let result = self.result.as_deref()?;
        Some(self.letters.get_or_init(|| LetterGeometry::new(&self.words.story, result)))
    }
    fn waits(&self) -> bool { self.result.as_ref().is_some_and(|result| result.waits()) }
    fn hit_test(&self, spot: [f64; 2]) -> HitResult { self.map.hit_test(self.result.as_deref(), spot) }
    fn same_text(&self, other: &Self) -> bool {
        self.words.story == other.words.story && self.frame == other.frame && self.links == other.links && self.placement == other.placement
    }
    fn written_to(&self, object: &VectorObject, item: ItemId) -> Result<VectorObject, &'static str> {
        let result = self.result.as_deref().ok_or("The words have no layout")?;
        if let Some(links) = self.links.as_deref() {
            object.replace_linked_text(item, links, &self.words.story, &self.frame, result, &self.pictures.images(), self.placement)
        } else if self.frame.fit.is_some_and(|f| f.mode == layer_core::authored::text::FitMode::Grow)
            && object.text_item(item).is_some_and(|t| !t.links.is_empty())
        {
            object.grow_balloon_for_text(item, &self.words.story, &self.frame, result, &self.pictures.images(), self.placement, &[])
        } else {
            object.replace_text(item, &self.words.story, &self.frame, result, &self.pictures.images(), self.placement)
        }
    }
}

pub(super) struct TypedProperties { pub layer: OccurrenceHandle, pub item: Option<ItemId>, pub story: Arc<Story>, pub frame: Arc<Frame>, pub result: Option<Arc<TextResult>>, pub range: (usize, usize), pub reading_range: Option<(usize, usize)> }
type EditableText = (Arc<Story>, Arc<Frame>, Option<Arc<TextResult>>, Affine64);

pub struct TextLayoutJob { layout: Arc<dyn TextLayout>, work: LayoutWork }
enum LayoutWork { Typed(Box<TypedText>), ReadingPreview(Box<reading::ReadingPreviewJob>), Edit(EditLayoutJob), Paths(PathsJob), Unset(Vec<UnsetLayer>) }
pub struct TextLayoutReply(LaidOut);
enum LaidOut { Typed(Option<Box<Laid>>), ReadingPreview(reading::ReadingPreviewReply), Edit(EditLayoutReply), Paths(PathsReply), Unset(SetTexts) }
#[cfg(test)]
impl TextLayoutReply {
    pub fn waits_for_fonts(&self) -> bool {
        match &self.0 {
            LaidOut::Typed(laid) => laid.is_none(),
            LaidOut::ReadingPreview(reply) => reply.laid.is_none(),
            LaidOut::Edit(edit) => edit.lacks_fonts(),
            LaidOut::Paths(_) => false,
            LaidOut::Unset(texts) => texts.lack_fonts(),
        }
    }
}

struct FontsAtHand<'a>(&'a dyn FontSource);
impl FontSource for FontsAtHand<'_> {
    fn candidates(&self, query: &Query) -> Candidates { Candidates { pending_index: None, ..self.0.candidates(query) } }
    fn load(&self, key: FaceKey) -> Load {
        match self.0.load(key) { Load::Pending(_) => Load::Unavailable, loaded => loaded }
    }
    fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> { self.0.covers(key, sequence) }
}

#[derive(Clone, Copy)]
struct PendingAutoKern {
    left_start: u64,
    seam_abs: u64,
    right_end: u64,
    is_rtl: bool,
    delta_em: f64,
}

fn worker_auto_pair_kern_em(
    layout: &dyn TextLayout,
    story: &Story,
    frame: &Arc<Frame>,
    area_sources: Option<&Arc<layer_text::AreaSources>>,
    placement: Affine64,
    prev_result: Option<&TextResult>,
    pk: PendingAutoKern,
) -> Option<f64> {
    let compose = |s: &Story| Ok::<_, std::convert::Infallible>(match super::text_balloon::compose_with_area(layout, &Arc::new(s.clone()), &mut frame.clone(), area_sources, placement, 0, false) {
        Outcome::Ready(p) => Some(p.result),
        _ => None,
    });
    layer_text::auto_pair_kerns_em(story, &[(pk.left_start, pk.seam_abs, pk.right_end)], prev_result, compose).ok()?.into_iter().next().flatten()
}

impl TextLayoutJob {
    pub fn run(self) -> TextLayoutReply {
        TextLayoutReply(match self.work {
            LayoutWork::Typed(text) => LaidOut::Typed(text.lay_out(&*self.layout).map(Box::new)),
            LayoutWork::ReadingPreview(job) => LaidOut::ReadingPreview(job.run(&*self.layout)),
            LayoutWork::Edit(job) => LaidOut::Edit(job.run(&*self.layout)),
            LayoutWork::Paths(job) => LaidOut::Paths(job.run()),
            LayoutWork::Unset(layers) => LaidOut::Unset(set_texts(&*self.layout, layers)),
        })
    }

    pub fn stopped(&self) -> Option<TextLayoutReply> {
        Some(TextLayoutReply(match &self.work {
            LayoutWork::Edit(job) => LaidOut::Edit(job.stopped()),
            LayoutWork::Paths(job) => LaidOut::Paths(job.stopped()),
            LayoutWork::Typed(_) | LayoutWork::ReadingPreview(_) | LayoutWork::Unset(_) => return None,
        }))
    }
}

pub(super) fn settled_placement(placement: Affine64, first_baseline: Option<[f64; 2]>, grown: Option<&AutoBlockAdjustment>, map: &EditMap) -> Affine64 {
    match first_baseline.zip(map.lines.first()) {
        Some((wanted, line)) => {
            let across = usize::from(map.writing == WritingMode::HorizontalTb);
            let mut shift = [0.; 2];
            shift[across] = wanted[across] - line.baseline_origin[across];
            placement.compose(translation(shift)).canonical()
        }
        None => grown.map_or(placement, |grown| grown.new_placement),
    }
}

#[derive(Clone)]
struct TypedText { token: Arc<()>, words: Words, frame: Arc<Frame>, links: Option<Box<[ItemId]>>, area_sources: Option<Arc<layer_text::AreaSources>>, placement: Affine64, first_baseline: Option<[f64; 2]>, slip: [f64; 2], pictures: Pictures, kern: Option<(PendingAutoKern, Option<Arc<TextResult>>)>, revision: u64, step: u64 }
impl TypedText {
    fn lay_out(mut self, layout: &dyn TextLayout) -> Option<Laid> {
        self.words.story = replaced_fonts(&self.words.story, layout.fonts())?;
        match self.compose(layout, false) { Outcome::NeedAssets(_) => None, outcome => Some(self.laid(outcome)) }
    }
    fn lay_out_at_once(mut self, layout: &dyn TextLayout) -> Laid {
        if let Some(story) = replaced_fonts(&self.words.story, layout.fonts()) { self.words.story = story; }
        let mut outcome = self.compose(layout, true);
        if let Outcome::Ready(proposal) = &mut outcome {
            let shown = &mut proposal.result;
            for letter in &mut shown.clusters { letter.primary_face = None; }
            *shown = TextResult { fragments: std::mem::take(&mut shown.fragments), clusters: std::mem::take(&mut shown.clusters), fit: shown.fit, ..TextResult::waiting(shown.consumed) };
            proposal.media.clear();
            proposal.auto_block = None;
        }
        self.laid(outcome)
    }
    fn compose(&mut self, layout: &dyn TextLayout, at_once: bool) -> Outcome {
        if let Some((kern, shown)) = self.kern.take() {
            let base = worker_auto_pair_kern_em(layout, &self.words.story, &self.frame, self.area_sources.as_ref(), self.placement, shown.as_deref(), kern).unwrap_or(0.);
            let em = ((base + kern.delta_em).clamp(-1., 1.) * 1000.).round() / 1000.;
            if let Ok(kerned) = self.words.story.set_pair_kern(kern.left_start, kern.seam_abs, kern.right_end, Some(layer_core::authored::text::Length::em(em))) {
                self.words.story = Arc::new(kerned);
            }
        }
        super::text_balloon::compose_with_area(layout, &self.words.story, &mut self.frame, self.area_sources.as_ref(), self.placement, self.revision, at_once)
    }
    fn laid(self, outcome: Outcome) -> Laid {
        let writing = self.words.story.writing.unwrap_or(WritingMode::HorizontalTb);
        let (mut frame, mut placement, mut slip) = (self.frame, self.placement, self.slip);
        let mut pictures = Pictures::default();
        let (result, map) = match outcome {
            Outcome::Ready(proposal) => {
                let Proposal { result, edit_map, media, auto_block } = *proposal;
                placement = settled_placement(self.placement, self.first_baseline, auto_block.as_ref(), &edit_map);
                slip = plus(slip, origin_shift(self.placement, placement));
                if let Some(grown) = auto_block { frame = Arc::new(Frame { size: Some(grown.new_size), ..(*frame).clone() }); }
                let drawn = self.pictures.next(media).map(|next| pictures = next);
                (drawn.ok().map(|()| Arc::new(result)), edit_map)
            }
            Outcome::NeedAssets(_) => (Some(Arc::new(TextResult::waiting(TextRange::new(0, self.words.text().len() as u64)))), EditMap::empty(writing)),
            Outcome::NeedChoice(_) | Outcome::Cancelled | Outcome::Failed(_) => (None, EditMap::empty(writing)),
        };
        Laid { token: self.token, words: self.words, frame, links: self.links, placement, slip, result, pictures, map: Arc::new(map), letters: Arc::default(), revision: self.revision, step: self.step }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place { layer: OccurrenceHandle, item: ItemId }

#[derive(Clone)]
struct Shown { place: Option<Place>, laid: Arc<Laid>, caret: Caret, revision: u64, foreign: bool }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextFollow { Stay, OffScreen, Words }

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind { Type, Erase, Style, Font, Whole }

struct Burst { kind: EditKind, at: Instant, start: u64, caret: SelectionRange }

struct DroppedWord { words: Words, at: Instant }

struct Visit {
    id: u32,
    place: Option<Place>,
    path: Option<Place>,
    balloon: Option<super::text_balloon::BalloonVisit>,
    outer: Affine64,
    words: Words,
    frame: Arc<Frame>,
    links: Option<Box<[ItemId]>>,
    placement: Affine64,
    first_baseline: Option<[f64; 2]>,
    slip: [f64; 2],
    pulled_sides: [bool; 2],
    token: Arc<()>,
    revision: u64,
    step: u64,
    burst: Option<Burst>,
    shown: Option<Shown>,
    undo: Vec<Shown>,
    redo: Vec<Shown>,
    waiting: VecDeque<TextAction>,
    history: usize,
    committed: Option<u64>,
    asked: u64,
    pending_kern: Option<PendingAutoKern>,
    keep_steps: bool,
    ime_reset: u64,
    dropped: Option<DroppedWord>,
    released_letters: Option<(u64, LetterBox)>,
    wants_keyboard: bool,
    follow: TextFollow,
}

impl Visit {
    fn typed_text(&self, area_sources: Option<Arc<layer_text::AreaSources>>) -> TypedText {
        let pictures = self.shown.as_ref().map(|shown| shown.laid.pictures.clone()).unwrap_or_default();
        let kern = self.pending_kern.map(|kern| (kern, self.shown.as_ref().and_then(|shown| shown.laid.result.clone())));
        TypedText { token: self.token.clone(), words: self.words.clone(), frame: self.frame.clone(), links: self.links.clone(), area_sources, placement: self.placement, first_baseline: self.first_baseline, slip: self.slip, pictures, kern, revision: self.revision, step: self.step }
    }
    fn settled(&self) -> bool { self.shown.as_ref().is_some_and(|shown| shown.revision == self.revision) }
    fn has_pending_edit(&self) -> bool {
        !self.settled()
            && !(self.place.is_none() && self.words.text().is_empty())
            && self.shown.as_ref().is_none_or(|shown| {
                shown.laid.words.story != self.words.story
                    || shown.laid.frame != self.frame
                    || shown.laid.links != self.links
                    || shown.laid.placement != self.placement
                    || self.pending_kern.is_some()
            })
    }
    fn waits(&self) -> bool { self.shown.as_ref().is_some_and(|shown| shown.laid.waits()) }
    fn map(&self) -> Option<&Arc<EditMap>> { self.shown.as_ref().map(|shown| &shown.laid.map) }
    fn note(&mut self, before: &Words, kind: EditKind, trying_fonts: bool) {
        self.follow = TextFollow::Words;
        if self.words.story == before.story {
            let settled = self.settled();
            if let Some(shown) = self.shown.as_mut().filter(|_| settled) { shown.caret = self.words.caret(); }
            if kind == EditKind::Type
                && let Some(burst) = self.burst.as_mut().filter(|burst| burst.kind == EditKind::Type && burst.caret == before.selection)
            {
                let (from, to) = self.words.selection.ordered();
                let (_, end) = before.selection.ordered();
                if from < to && from >= burst.start && to == end {
                    burst.caret = self.words.selection;
                }
            }
            return;
        }
        let now = Instant::now();
        let caret = before.selection.ordered().0 as usize;
        let continues_at_start = self.burst.as_ref().is_some_and(|burst| burst.kind == EditKind::Type && burst.start == caret as u64);
        let starts_word = !continues_at_start
            && before.text()[..caret].ends_with(char::is_whitespace)
            && self.words.text().get(caret..).is_some_and(|typed| typed.chars().next().is_some_and(|ch| !ch.is_whitespace()));
        let starting_composition = before.marked.is_none() && self.words.marked.is_some();
        let finishing_composition = before.marked.is_some() && self.words.marked.is_none();
        let joins = before.marked.is_some()
            || !starting_composition && kind != EditKind::Whole && !(kind == EditKind::Type && starts_word)
                && self.burst.as_ref().is_some_and(|burst| burst.kind == kind && burst.caret == before.selection
                    && (trying_fonts && matches!(kind, EditKind::Font | EditKind::Style) || now - burst.at < PAUSE));
        if !joins { self.step += 1; }
        self.revision += 1;
        self.redo.clear();
        self.pending_kern = None;
        let after_start = self.words.selection.ordered().0;
        let start = match self.burst.as_ref().filter(|_| joins) {
            Some(burst) => burst.start.min(after_start),
            None => before.selection.ordered().0.min(after_start),
        };
        let empty_delete = kind == EditKind::Type && !joins && self.words.text().len() < before.text().len() && self.words.marked.is_none();
        self.burst = (!finishing_composition && !empty_delete).then_some(Burst { kind, at: now, start, caret: self.words.selection });
    }
    fn finish_open_word(&mut self, restore_recent_drop: bool) -> bool {
        let clear_mark = |s: &mut Shown| if s.laid.words.marked.is_some() { s.laid = Arc::new(Laid { words: Words { marked: None, ..s.laid.words.clone() }, ..(*s.laid).clone() }); };
        if self.words.finish_marked() {
            (self.dropped, self.burst) = (None, None);
            self.ime_reset += 1;
            if let Some(shown) = self.shown.as_mut() {
                if shown.revision == self.revision { shown.caret = self.words.caret(); }
                clear_mark(shown);
            }
            return true;
        }
        if restore_recent_drop
            && let Some(dropped) = self.dropped.take().filter(|dropped| dropped.at.elapsed() <= DROP_RECOVERY)
        {
            self.words = dropped.words;
            self.words.finish_marked();
            self.burst = None;
            self.ime_reset += 1;
            self.revision += 1;
            if let Some(shown) = self.shown.as_mut().filter(|shown| shown.laid.words.story == self.words.story && !shown.laid.waits()) {
                (shown.revision, shown.caret, self.asked) = (self.revision, self.words.caret(), self.revision);
                clear_mark(shown);
            }
            return true;
        }
        false
    }
    fn absorb_foreign(&mut self, undo_len: usize) {
        if undo_len <= self.history { return; }
        if let Some(shown) = self.shown.clone() {
            for _ in self.history..undo_len {
                self.undo.push(Shown { foreign: true, ..shown.clone() });
            }
        }
        self.history = undo_len;
        self.redo.clear();
        self.committed = None;
    }
    fn return_to(&mut self, shown: Shown) {
        self.revision += 1;
        self.follow = TextFollow::OffScreen;
        self.token = Arc::default();
        let laid_out = shown.laid.revision > 0;
        self.asked = if laid_out && !shown.laid.waits() { self.revision } else { 0 };
        self.step += 1;
        self.pending_kern = None;
        (self.burst, self.committed, self.first_baseline) = (None, None, None);
        self.place = shown.place;
        self.words = Words { selection: shown.caret.selection, style: shown.caret.style.clone(), marked: None, goal: None, ..shown.laid.words.clone() };
        (self.frame, self.links, self.placement, self.slip, self.pulled_sides) = (shown.laid.frame.clone(), shown.laid.links.clone(), shown.laid.placement, shown.laid.slip, [false; 2]);
        self.shown = Some(Shown { revision: if laid_out { self.revision } else { 0 }, ..shown });
    }
    fn keep_shown_look(&mut self) -> bool {
        let Some(shown) = self.shown.as_mut().filter(|shown| {
            shown.laid.words.text() == self.words.text()
                && shown.laid.words.story.spans == self.words.story.spans
                && !shown.laid.waits()
        }) else { return false };
        self.words = Words { story: shown.laid.words.story.clone(), ..self.words.clone() };
        (self.frame, self.links, self.placement, self.slip, self.first_baseline, self.pulled_sides) = (shown.laid.frame.clone(), shown.laid.links.clone(), shown.laid.placement, shown.laid.slip, None, [false; 2]);
        shown.revision = self.revision;
        true
    }
}

struct Lift { before: [f32; 2], after: u64 }
struct FontTrial { before: Option<Words>, was: Option<Arc<str>>, undo: usize, picked: Option<(FontPick, Option<FontGroup>)>, view: Option<(Camera, u64)> }


pub(super) struct TextDraft { id: u32, story: Arc<Story>, caret: Caret, follow: TextFollow, frame: Arc<Frame>, placement: Affine64, slip: [f64; 2], first_baseline: Option<[f64; 2]>, pulled_sides: [bool; 2], waiting: usize, step: u64 }
struct TextPinch { base: Affine64, restore: Affine64, joined: bool, before: Option<(OccurrenceHandle, VectorObject)> }

#[derive(Default)]
pub(super) struct TextTyping {
    visit: Option<Visit>,
    reading: Option<reading::ReadingDraft>,
    layout: Option<Arc<dyn TextLayout>>,
    pub(super) shelf: FontShelf,
    trial: Option<FontTrial>,
    over_picture: Option<((u64, Revision), Arc<Laid>)>,
    fonts_for: Option<(OccurrenceHandle, Vec<ItemId>)>,
    font: Option<FontPick>,
    offered: Option<TextNow>,
    clip: Option<StoryClip>,
    next: Option<Words>,
    next_size: Option<f64>,
    press: Option<canvas::Press>,
    pinch: Option<TextPinch>,
    touched: bool,
    tapped: u64,
    lifted: Option<Lift>,
    taps: contact_gestures::TapSequence<Option<super::vector_moves::CanvasObjectPick>>,
    copied: Option<Arc<str>>,
    pub(super) steady_key: Option<TypingSteadyKey>,
    pub(super) shown_properties: Option<TextPropertySnapshot>,
    pub(super) waiting: WaitingTexts,
    pub(super) to_paths: Option<TextToPaths>,
}
impl TextTyping {
    pub(super) fn open(&self) -> bool { self.visit.is_some() }
    pub(super) fn visit_id(&self) -> Option<u32> { self.visit.as_ref().map(|v| v.id) }
    pub(super) fn pinching(&self) -> bool { self.pinch.is_some() }
    pub(super) fn press_pending(&self) -> bool { matches!(self.press, Some(canvas::Press::Pending { .. })) }
    pub(super) fn dragging(&self) -> bool {
        self.pinch.is_some() || matches!(
            self.press,
            Some(
                canvas::Press::Edge { dragged: true, .. }
                    | canvas::Press::Slide { dragged: true, .. }
                    | canvas::Press::Select { dragged: true, .. }
                    | canvas::Press::Letters { dragged: true, .. }
                    | canvas::Press::Draw { .. }
            )
        )
    }
    pub(super) fn cancel_press(&mut self) -> bool { self.press.take().is_some() }
    pub(super) fn clear_taps(&mut self) { self.taps.clear(); }
    pub(super) fn reading_allowed(&self) -> bool { self.open() && self.trial.is_none() && self.fonts_for.is_none() }
    pub(super) fn editing_placed(&self) -> bool { self.visit.as_ref().is_some_and(|v| v.place.is_some() || v.balloon.is_some_and(|b| !b.created_path)) }
    pub(super) fn composing(&self) -> bool { self.visit.as_ref().is_some_and(|visit| visit.words.marked.is_some()) }
    pub(super) fn preview_replaced(&mut self) { self.over_picture = None; }
}

pub(super) fn ends_typing(command: CommandId) -> bool {
    use shortcuts::ShortcutSection as S;
    command == CommandId::CloseDocument
        || !matches!(command, CommandId::Undo | CommandId::Redo | CommandId::NewText)
            && matches!(shortcuts::command_section(command), S::Edit | S::Select | S::Transform | S::Layer | S::Tools)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct TypingSteadyKey {
    place: Place,
    empty: bool,
    selected: bool,
    text_undo: bool,
    text_redo: bool,
    engine_undo: bool,
    engine_redo: bool,
    modified: bool,
    name: Option<Arc<str>>,
}

fn is_empty_write(write: &TextWrite) -> bool {
    write.commit.is_none()
        && write.preedit.as_deref().is_none_or(str::is_empty)
        && write.delete_before == 0
        && write.delete_after == 0
        && write.selection.is_none()
}

fn same_letter_layout(a_story: &Story, a_frame: &Frame, b_story: &Story, b_frame: &Frame) -> bool {
    if a_frame == b_frame && a_story == b_story { return true; }
    if (a_frame, &a_story.text, &a_story.fonts, &a_story.chars, &a_story.paragraphs, &a_story.runs, &a_story.para_rows, a_story.writing)
        != (b_frame, &b_story.text, &b_story.fonts, &b_story.chars, &b_story.paragraphs, &b_story.runs, &b_story.para_rows, b_story.writing)
    {
        return false;
    }
    #[derive(PartialEq)]
    enum LayoutSpan<'a> {
        Other(&'a layer_core::authored::text::SpanBody),
        Treatment(Option<layer_core::authored::text::Length>, Option<&'a layer_core::authored::text::TreatmentReplacement>),
    }
    fn key(sp: &layer_core::authored::text::Span) -> Option<(TextRange, LayoutSpan<'_>)> {
        match &sp.body {
            layer_core::authored::text::SpanBody::Treatment(t) => {
                (t.advance.is_some() || t.replacement.is_some()).then_some((sp.range, LayoutSpan::Treatment(t.advance, t.replacement.as_ref())))
            }
            other => Some((sp.range, LayoutSpan::Other(other))),
        }
    }
    a_story.spans.iter().filter_map(key).eq(b_story.spans.iter().filter_map(key))
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn install_text_layout(&mut self, layout: &Arc<dyn TextLayout>) {
        if self.typing.layout.is_none() { self.typing.layout = Some(layout.clone()); }
    }
    pub(super) fn text_layout_ref(&self) -> Option<&Arc<dyn TextLayout>> { self.typing.layout.as_ref() }
    pub fn take_copied_text(&mut self) -> Option<Arc<str>> { self.typing.copied.take() }
    pub fn uses_fonts(&mut self) -> bool { self.typing.visit.is_some() || self.typing.trial.is_some() || self.text_edits.has_pending() || self.texts_wait() }
    pub fn fonts_arrived(&mut self) {
        self.typing.waiting.fonts_arrived();
        self.text_edits.fonts_arrived();
        if let Some(visit) = self.typing.visit.as_mut().filter(|visit| !visit.settled() || visit.waits()) { visit.asked = 0; }
        if let Some(draft) = self.typing.reading.as_mut() { draft.asked_rev = 0; }
    }

    fn area_sources_for_visit(&self, visit: &Visit) -> Option<Arc<layer_text::AreaSources>> {
        if let Some(place) = visit.place {
            let object = self.engine.document().scene().vector_layer(place.layer)?;
            let text = object.text_item(place.item)?;
            let links = visit.links.as_deref().unwrap_or(&text.links);
            return super::text_balloon::area_sources_for(object, place.item, &visit.frame, visit.placement, links, None);
        }
        let bv = visit.balloon?;
        let object = self.engine.document().scene().vector_layer(bv.layer)?;
        super::text_balloon::area_sources_for(object, ItemId(0), &visit.frame, visit.placement, &[bv.path_id], None)
    }

    pub fn take_text_layout(&mut self) -> Option<TextLayoutJob> {
        let layout = self.typing.layout.clone()?;
        let preview = self.take_reading_preview_job().map(|job| LayoutWork::ReadingPreview(Box::new(job)));
        let area_sources = (preview.is_none() && self.typing.pinch.is_none()).then(|| self.typing.visit.as_ref().filter(|visit| (!visit.settled() || visit.waits()) && visit.asked != visit.revision).and_then(|visit| self.area_sources_for_visit(visit))).flatten();
        let typed = self.typing.pinch.is_none().then(|| self.typing.visit.as_mut().filter(|visit| (!visit.settled() || visit.waits()) && visit.asked != visit.revision).map(|visit| {
            visit.asked = visit.revision;
            LayoutWork::Typed(Box::new(visit.typed_text(area_sources)))
        })).flatten();
        let work = preview.or(typed).or_else(|| self.take_edit_layout_job().map(LayoutWork::Edit))
            .or_else(|| self.take_paths_job().map(LayoutWork::Paths))
            .or_else(|| self.next_unset_layers().map(LayoutWork::Unset))?;
        Some(TextLayoutJob { layout, work })
    }
    pub fn finish_text_layout(&mut self, TextLayoutReply(laid): TextLayoutReply) -> Result<UiChange, String> {
        let laid = match laid {
            LaidOut::Typed(Some(laid)) => *laid,
            LaidOut::Typed(None) => return Ok(UiChange::default()),
            LaidOut::ReadingPreview(reply) => {
                let shown = self.finish_reading_preview(reply);
                if shown { self.refresh_document(); }
                return Ok(if shown { self.changed(regions::DOCUMENT | regions::CANVAS_BAR, true) } else { UiChange::default() });
            }
            LaidOut::Edit(reply) => return self.finish_edit_layout(reply),
            LaidOut::Paths(reply) => {
                let shown = self.paths_arrived(reply)?;
                return Ok(if shown { self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR, true) } else { UiChange::default() });
            }
            LaidOut::Unset(texts) => {
                let shown = self.texts_arrived(texts)?;
                return Ok(if shown { self.changed(regions::DOCUMENT, true) } else { UiChange::default() });
            }
        };
        if self.typing.pinch.is_some() {
            if let Some(visit) = self.typing.visit.as_mut() { visit.asked = 0; }
            return Ok(UiChange::default());
        }
        let wanted = self.typing.visit.as_ref().is_some_and(|visit| Arc::ptr_eq(&laid.token, &visit.token)
            && visit.shown.as_ref().is_none_or(|shown| laid.revision > shown.revision || laid.revision == shown.revision && shown.laid.waits()));
        if !wanted { return Ok(UiChange::default()); }
        let quiet = self.quiet_preview_active();
        let history_before = quiet.then(|| (
            self.text_history_ready(false),
            self.text_history_ready(true),
            self.engine.can_undo(),
            self.engine.can_redo(),
        ));
        let synced = self.typing.steady_key.clone();
        self.show_text(laid)?;
        self.run_text()?;
        if let Some(before) = history_before {
            self.quiet_refresh_owed = true;
            let after = (
                self.text_history_ready(false),
                self.text_history_ready(true),
                self.engine.can_undo(),
                self.engine.can_redo(),
            );
            if after != before && self.refresh_commands() {
                return Ok(self.changed(regions::COMMANDS, true));
            }
            return Ok(UiChange {
                revision: self.state.revision,
                canvas_wake: true,
                presentation_wake: true,
                ..Default::default()
            });
        }
        let flushed = self.flush_quiet_refresh();
        if flushed != 0 {
            self.typing.steady_key = self.typing_steady_key();
            return Ok(self.changed(flushed, true));
        }
        let options_changed = self.offer_text_options();
        let now = self.typing_steady_key();
        if !options_changed
            && !self.state.layers.is_empty()
            && !self.selection_masks.quick()
            && self.brush_settings.is_none()
            && let Some(key) = synced
            && now.as_ref() == Some(&key)
        {
            self.bump_layer_preview_revision(key.place.layer);
            if self.text_properties() != self.typing.shown_properties {
                self.refresh_layer_properties();
            }
            let followed = self.show_words();
            return Ok(self.changed(regions::DOCUMENT | regions::CANVAS_BAR | followed, true));
        }
        self.refresh_document();
        self.refresh_commands();
        self.typing.steady_key = self.typing_steady_key();
        let followed = self.show_words();
        Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR | followed, true))
    }
    fn open_text(&mut self, (place, balloon): (Option<Place>, Option<super::text_balloon::BalloonVisit>), outer: Affine64, words: Words, frame: Arc<Frame>, placement: Affine64, result: Option<Arc<TextResult>>) -> Result<(), String> {
        let (token, revision) = (Arc::new(()), 1);
        let (map, laid_out) = result.as_ref().map_or_else(|| (EditMap::empty(words.story.writing.unwrap_or(WritingMode::HorizontalTb)), 0),
            |result| (EditMap::from_result_for_frame(&words.story, &frame, result), revision));
        let laid = Laid { token: token.clone(), words: words.clone(), frame: frame.clone(), links: None, placement, slip: [0.; 2], result, pictures: Pictures::default(), map: Arc::new(map), letters: Arc::default(), revision: laid_out, step: 0 };
        let shown = Some(Shown { place, caret: words.caret(), laid: Arc::new(laid), revision: laid_out, foreign: false });
        self.typing.visit = Some(Visit {
            id: crate::next_dialog_id(),
            place, path: None, balloon, outer, words, frame, links: None, placement, first_baseline: None, slip: [0.; 2], pulled_sides: [false; 2], token, revision, step: 0, burst: None, shown,
            undo: Vec::new(), redo: Vec::new(), waiting: VecDeque::new(), history: self.engine.undo_len(), committed: None, asked: 0,
            pending_kern: None, keep_steps: false, ime_reset: 0, dropped: None, released_letters: None, wants_keyboard: true, follow: TextFollow::Words,
        });
        self.layer_interaction.changed = true;
        if self.layer_interaction.tool != LayerCanvasTool::Text { self.object_tool(LayerCanvasTool::Text)?; }
        Ok(())
    }

    pub(super) fn default_text_size(&self) -> f64 {
        let [width, height] = self.engine.document().composition().size;
        (f64::from(width.min(height)) / 16.).round().max(8.)
    }
    pub(super) fn text_size(&self) -> f64 { self.typing.next_size.unwrap_or_else(|| self.default_text_size()) }
    fn next_text(&self) -> Result<Words, String> {
        let font = self.starting_font();
        if let Some(mut words) = self.typing.next.clone() {
            words.restyle_words(|chars, fonts| self.typing.shelf.dress(&font, chars, fonts))?;
            return Ok(words);
        }
        let (mut chars, mut fonts) = (CharStyle::new(0), Vec::new());
        self.typing.shelf.dress(&font, &mut chars, &mut fonts);
        let story = Story::plain("", fonts.pop().ok_or("No fonts are ready")?, chars, ParagraphStyle::default(), WritingMode::HorizontalTb)?;
        Ok(Words::new(Arc::new(story), 0))
    }
    fn begin_text(&mut self, at: [f64; 2], size: Option<[f64; 2]>) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        self.finish_text()?;
        let (_, _, _, shift) = self.new_layer_insertion(art_layers::NewPlacement::Above)?;
        let origin = shift.map(|v| -(v as f64));
        let words = self.fresh_words()?;
        let frame = size.map_or_else(Frame::point, text_box);
        let placement = translation([at[0] - origin[0], at[1] - origin[1]]);
        self.open_text((None, None), translation(origin), words, Arc::new(frame), placement, None)
    }
    fn fresh_words(&mut self) -> Result<Words, String> {
        let paint = fill_style_for_color(self.state.colors.definition());
        let letters = self.text_size();
        let mut words = self.next_text()?;
        words.restyle(|chars, _| (chars.size, chars.paint) = (Some(letters), Some(paint.clone())))?;
        Ok(words)
    }
    pub(super) fn open_text_on_path(&mut self, (layer, item): (OccurrenceHandle, ItemId), outer: Affine64, frame: Arc<Frame>) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        self.finish_text()?;
        let words = self.fresh_words()?;
        self.open_text((None, None), outer, words, frame, Affine64::default(), None)?;
        if let Some(visit) = &mut self.typing.visit { visit.path = Some(Place { layer, item }); }
        Ok(())
    }
    pub(super) fn open_text_in_balloon(&mut self, layer: OccurrenceHandle, path_id: ItemId, body_key: u64, created_path: bool, created_layer: bool) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        self.finish_text()?;
        let (outer, is_balloon, is_cloud) = {
            let scene = self.engine.document().scene();
            let object = scene.vector_layer(layer).ok_or("The vector layer was removed")?;
            let path = object.path_item(path_id).ok_or("The balloon path was removed")?;
            let outer = translation(scene.occurrence_offset64(layer)).compose(object.outer_placement(path_id).ok_or("The path has no place")?);
            let is_cloud = path.balloon.as_deref()
                .and_then(|r| r.body(body_key))
                .is_some_and(|b| matches!(b.kind, layer_core::authored::text::BalloonBodyKind::Cloud { .. }));
            (outer, path.balloon.is_some(), is_cloud)
        };
        let paint = fill_style_for_color(if is_balloon { layer_core::color::RgbColor::BLACK } else { self.state.colors.definition() });
        let letters = self.text_size();
        let mut words = self.next_text()?;
        words.restyle(|chars, _| (chars.size, chars.paint) = (Some(letters), Some(paint.clone())))?;
        let para = Self::balloon_paragraph_style();
        words.restyle_paragraphs(|p| {
            p.alignment = para.alignment;
            p.breaks = para.breaks;
        })?;
        let frame = self.balloon_area_frame(body_key, is_balloon, is_cloud);
        let balloon = Some(super::text_balloon::BalloonVisit { layer, path_id, body_key, created_path, created_layer });
        self.open_text((None, balloon), outer, words, frame, Affine64::default(), None)?;
        if created_path && let Some(visit) = &mut self.typing.visit { visit.follow = TextFollow::Stay; }
        Ok(())
    }
    pub(super) fn typing_path(&self) -> Option<(Arc<Frame>, TextPlane, bool)> {
        let visit = self.typing.visit.as_ref().filter(|visit| visit.on_path())?;
        let cut = visit.shown.as_ref().and_then(|shown| Some((shown.laid.result.as_ref()?, shown.laid.words.text()))).is_some_and(|(result, words)| cut_off(result, words));
        Some((visit.frame.clone(), self.typing_plane()?, cut))
    }
    pub(super) fn typing_cut_target(&self) -> Option<TypingCutTarget> {
        let visit = self.typing.visit.as_ref()?;
        let laid = &visit.shown.as_ref()?.laid;
        if !matches!(laid.frame.kind, FrameKind::Area | FrameKind::Box) { return None; }
        if !cut_off(laid.result.as_ref()?, laid.words.text()) { return None; }
        let vertical = visit.words.story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb;
        let (layer, links) = if let Some(place) = visit.place {
            let links = self.engine.document().scene().vector_layer(place.layer)
                .and_then(|o| o.text_item(place.item))
                .map(|t| t.links.to_vec())
                .unwrap_or_default();
            (Some(place.layer), links)
        } else {
            (visit.balloon.map(|bv| bv.layer), visit.balloon.map(|bv| vec![bv.path_id]).unwrap_or_default())
        };
        let box_rect = (laid.frame.kind == FrameKind::Box).then(|| {
            let [x0, y0, x1, y1] = visit.shown_bounds(laid, true);
            [x0, y0, x1 - x0, y1 - y0]
        });
        Some(TypingCutTarget { layer, frame: laid.frame.clone(), links, box_rect, plane: self.typing_plane()?, vertical })
    }
    fn shown_laid(&self) -> Option<&Arc<Laid>> {
        let preview = self.typing.reading.as_ref().and_then(|draft| draft.preview_laid.as_ref());
        preview.map(|(_, laid)| laid).or_else(|| self.typing.visit.as_ref()?.shown.as_ref().map(|shown| &shown.laid))
    }
    fn typing_plane(&self) -> Option<TextPlane> {
        let visit = self.typing.visit.as_ref()?;
        let shown = self.shown_laid()?;
        let to_canvas = visit.outer.compose(shown.placement);
        let doc_slip = visit.shown.as_ref().map_or(shown.slip, |s| s.laid.slip);
        let shaped = visit.place.and_then(|Place { layer, item }| {
            let object = self.engine.document().scene().vector_layer(layer)?;
            let text = object.text_item(item)?;
            if let Some(maps) = text.maps_under_picture() {
                let ([x0, y0, x1, y1], [x, y]) = (visit.shown_bounds(shown, false), shown.slip);
                return Some((maps, [x0 + x, y0 + y, x1 + x, y1 + y], shown.slip));
            }
            let maps = Some(text.maps()).filter(|maps| !maps.is_empty())?;
            Some((maps, object.text_room(item)?, minus(shown.slip, doc_slip)))
        });
        let (maps, room, by) = shaped.unwrap_or_default();
        Some(TextPlane::new(maps, room, to_canvas).from_corner(by))
    }
    pub(super) fn new_text(&mut self) -> Result<(), String> {
        let view = self.state.camera.input_transform();
        let [left, top, width, height] = self.state.camera.work_area;
        let center = view.map(Point { x: left + width * 0.5, y: top + height * 0.5 });
        let span = f64::from(width) * self.document_per_surface_pixel() * 2. / 3.;
        let size = self.text_size();
        self.begin_text([f64::from(center.x) - span * 0.5, f64::from(center.y) - size], Some([span, size * 1.5]))
    }
    fn editable_text(&self, layer: OccurrenceHandle, item: ItemId) -> Option<EditableText> {
        let object = self.engine.document().scene().vector_layer(layer)?;
        let Record::Text(text) = object.record(object.find(item)?)? else { return None };
        let TextState::Editable { story, frame, result } = text.state() else { return None };
        let native = result.clone().filter(|result| result.playback.stamp.mode == layer_core::authored::text::ResultMode::Native);
        Some((story.clone(), frame.clone(), native, text.placement))
    }
    pub(super) fn is_text(&self, layer: OccurrenceHandle, item: ItemId) -> bool {
        self.engine.document().scene().vector_layer(layer).and_then(|object| object.record(object.find(item)?)).is_some_and(|record| matches!(record, Record::Text(_)))
    }
    pub(super) fn edit_text(&mut self, layer: OccurrenceHandle, item: ItemId, at: Option<[f64; 2]>) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        if self.text_edits.pending_for(layer, item).is_some() {
            self.cancel_pending_text_edit();
        }
        self.finish_text()?;
        if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
        let Some((story, frame, result, placement)) = self.editable_text(layer, item) else {
            return if self.is_text(layer, item) { Err(self.localization().text(MessageId::TEXT_SHOWN_ONLY).to_string()) } else { Ok(()) };
        };
        if self.engine.document().working.occurrence != Some(layer) { self.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) })?; }
        self.select_vector_items(layer, BTreeSet::from([item]))?;
        let scene = self.engine.document().scene();
        let outer = scene.vector_layer(layer).and_then(|object| object.outer_placement(item)).ok_or("The text has no place")?;
        let outer = translation(scene.occurrence_offset64(layer)).compose(outer);
        let balloon_link = scene.vector_layer(layer).and_then(|object| super::text_balloon::balloon_for_text(object, item));
        let caret = story.text.len() as u64;
        let balloon = balloon_link.map(|(path_id, body_key)| super::text_balloon::BalloonVisit { layer, path_id, body_key, created_path: false, created_layer: false });
        self.open_text((Some(Place { layer, item }), balloon), outer, Words::new(story, caret), frame, placement, result)?;
        if let Some(point) = at { self.text_reach(point, TextReach::Caret)?; }
        Ok(())
    }

    pub(super) fn only_texts_selected(&self) -> bool {
        self.selected_vector_items().is_some_and(|selection| selection.items.iter().all(|item| self.is_text(selection.layer, *item)))
    }
    pub(super) fn texts_in_reach(&self, layer: OccurrenceHandle) -> Vec<ItemId> {
        let document = self.engine.document();
        let Some(object) = document.scene().vector_layer(layer) else { return Vec::new() };
        let picked = document.working.vector_items.as_ref().filter(|picked| picked.layer == layer).map(|picked| &picked.items);
        if !picked.map_or_else(|| holds_only_texts(object), |items| items.iter().all(|item| self.is_text(layer, *item))) { return Vec::new(); }
        object.records().filter_map(|(_, record)| Some(record.text()?.id)).filter(|item| picked.is_none_or(|items| items.contains(item))).collect()
    }
    pub(super) fn texts_to_set(&self, layer: OccurrenceHandle) -> Vec<(ItemId, EditableTextItem)> {
        if self.typing.open() { return Vec::new(); }
        self.texts_in_reach(layer).into_iter().filter_map(|item| Some((item, self.editable_text_with_transforms(layer, item)?))).collect()
    }
    pub(super) fn preload_shown_text_fonts(&mut self) {
        let Some(layer) = self.engine.document().working.occurrence else { return };
        let texts: Vec<_> = self.texts_to_set(layer).into_iter().map(|(item, _)| item).collect();
        if !texts.is_empty() { self.preload_text_fonts(layer, &texts); }
    }
    pub(super) fn selected_text(&self) -> Option<(OccurrenceHandle, ItemId)> {
        let selection = self.selected_vector_items().filter(|selection| selection.items.len() == 1)?;
        selection.items.first().map(|item| (selection.layer, *item)).filter(|(layer, item)| self.is_text(*layer, *item))
    }
    pub(super) fn selected_text_shown_only(&self) -> bool {
        self.selected_text().is_some_and(|(layer, item)| self.editable_text(layer, item).is_none())
    }
    pub(super) fn edit_selected_text(&mut self) -> Result<(), String> {
        if let Some((layer, pid, path, _)) = self.selected_single_balloon()
            && let Some(recipe) = path.balloon.as_deref()
        {
            let body_key = self.active_balloon_body_key(layer, pid, recipe);
            return self.open_or_edit_balloon_body(layer, pid, body_key, None);
        }
        self.selected_text().map_or(Ok(()), |(layer, item)| self.edit_text(layer, item, None))
    }

    pub(super) fn text_action(&mut self, action: TextAction) -> Result<UiChange, String> {
        let mut awaited = false;
        let restyles = matches!(action, TextAction::Look { .. } | TextAction::Font { .. });
        match action {
            TextAction::New => self.new_text()?,
            TextAction::Edit => self.edit_selected_text()?,
            TextAction::Done if self.take_back_letters()? => (),
            TextAction::SendLetterBack => self.edit_highlighted_letters(|story, geom, letters| story.step_treatment_order(letters, geom.letter_starts(), -1)),
            TextAction::BringLetterForward => self.edit_highlighted_letters(|story, geom, letters| story.step_treatment_order(letters, geom.letter_starts(), 1)),
            TextAction::ResetLetter => self.edit_highlighted_letters(text_letters::reset_letters),
            TextAction::Done if self.reading_open() => self.accept_reading()?,
            TextAction::Done => self.leave_text()?,
            TextAction::OpenReading => self.open_reading()?,
            TextAction::SetReadingInput { text } => self.set_reading_input(text)?,
            TextAction::ReadingUndo => self.reading_field_history(false),
            TextAction::ReadingRedo => self.reading_field_history(true),
            TextAction::ReadingNext => self.step_reading(true)?,
            TextAction::ReadingPrevious => self.step_reading(false)?,
            TextAction::AcceptReading => self.accept_reading()?,
            TextAction::CancelReading => self.cancel_reading(),
            TextAction::RemoveReading => self.remove_reading()?,
            TextAction::FinishMarked => {
                if !self.finish_open_word(true) {
                    return Ok(UiChange::default());
                }
                self.run_text()?;
                self.refresh_commands();
                return Ok(self.changed(regions::DOCUMENT | regions::COMMANDS, true));
            }
            TextAction::Font { pick, group } if self.typing.fonts_for.is_some() => self.dress_selected_text(pick, group)?,
            action => {
                let keep_pinch = matches!(&action, TextAction::Write { write } if is_empty_write(write));
                if self.typing.open() && self.pinch_owns_touch() && !keep_pinch {
                    let c = self.pinch_commit_for_command()?;
                    self.defer_publication(c);
                    self.settle_text()?;
                }
                self.remember_text(&action)?;
                if let Some(visit) = &mut self.typing.visit { visit.waiting.push_back(action); }
                self.run_text()?;
                awaited = self.typing.layout.is_some()
                    && self.typing.visit.as_ref().is_some_and(|visit| !visit.settled());
            }
        }
        if awaited {
            self.state.text_typing = self.text_typing_view();
            return Ok(UiChange::default());
        }
        if self.quiet_preview_active() {
            self.quiet_refresh_owed = true;
            if let Some(size) = self.typing.next_size {
                self.set_live_tool_size(size as f32);
            }
            return Ok(UiChange {
                revision: self.state.revision,
                canvas_wake: true,
                presentation_wake: true,
                ..Default::default()
            });
        }
        self.layer_interaction.changed = true;
        self.offer_text_options();
        if self.text_properties() != self.typing.shown_properties {
            self.refresh_document();
        }
        self.refresh_commands();
        let followed = if restyles || self.typing.visit.as_ref().is_some_and(|visit| visit.follow != TextFollow::Words) {
            self.show_words()
        } else {
            self.show_caret()
        };
        Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR | followed, true))
    }
    fn run_text(&mut self) -> Result<(), String> {
        while let Some(visit) = &mut self.typing.visit
            && visit.waiting.front().is_some_and(|action| visit.settled() || !action.needs_layout())
            && let Some(action) = visit.waiting.pop_front()
        {
            self.perform_text(action)?;
        }
        Ok(())
    }
    fn perform_text(&mut self, action: TextAction) -> Result<(), String> {
        let app_lang = self.localization().language().tag();
        let clip = matches!(action, TextAction::Paste { .. }).then(|| self.typing.clip.clone()).flatten();
        let reached = if let TextAction::Reach { point, .. } = action { self.typed_spot(point) } else { None };
        let keep_marked = self.typing.press_pending() || self.pinch_owns_touch();
        let Some(visit) = &mut self.typing.visit else { return Ok(()) };
        let map = visit.map().cloned().unwrap_or_else(|| Arc::new(EditMap::empty(WritingMode::HorizontalTb)));
        let before = visit.words.clone();
        let kind = match &action { TextAction::Write { .. } => EditKind::Type, TextAction::Erase { .. } => EditKind::Erase,
            TextAction::Font { .. } => EditKind::Font, TextAction::Look { look: TextLook::Size(_) } => EditKind::Style, _ => EditKind::Whole };
        match action {
            TextAction::Write { write } => {
                if write.ime_reset.is_some_and(|seq| seq < visit.ime_reset) {
                    return Ok(());
                }
                if is_empty_write(&write) {
                    if before.marked.is_some() {
                        if keep_marked { visit.finish_open_word(false); return Ok(()); }
                        visit.dropped = Some(DroppedWord { words: before.clone(), at: Instant::now() });
                    }
                } else {
                    visit.dropped = None;
                }
                visit.words.write(&write, app_lang)?;
                if visit.words.story != before.story { visit.wants_keyboard = true; }
            }
            TextAction::Paste { text } => {
                visit.dropped = None;
                match clip.filter(|clip| *clip.story.text == *layer_core::authored::text_edits::normalize_story_input(&text)) {
                    Some(clip) => visit.words.paste(&clip)?,
                    None => visit.words.write(&TextWrite::text(text), app_lang)?,
                }
            }
            TextAction::Step { to, span, extend } => {
                visit.finish_open_word(false);
                visit.words.step(&map, to, span, extend);
            }
            TextAction::Erase { forward, span } => {
                visit.dropped = None;
                visit.words.erase(&map, forward, span)?;
            }
            TextAction::Reach { reach, .. } => {
                visit.finish_open_word(false);
                let Some(spot) = reached else { return Ok(()) };
                let pos = visit.shown.as_ref().map_or(CaretPos::downstream(0), |shown| shown.laid.hit_test(spot).pos);
                let range = match reach {
                    TextReach::Word => Some(map.word_range_at(pos.offset)),
                    TextReach::Paragraph => Some(map.paragraph_range_at(pos.offset)),
                    TextReach::Caret | TextReach::Extend => None,
                };
                match range {
                    Some(range) => visit.words.select(range.start, CaretPos::upstream(range.start + range.len)),
                    None => visit.words.select(if reach == TextReach::Extend { visit.words.selection.anchor } else { pos.offset }, pos),
                }
            }
            TextAction::Look { look } => {
                visit.finish_open_word(false);
                look.apply(&mut visit.words, &self.typing.shelf)?;
            }
            TextAction::Font { pick, .. } => {
                visit.finish_open_word(false);
                visit.words.restyle_words(|chars, fonts| self.typing.shelf.dress(&pick, chars, fonts))?;
            }
            TextAction::SelectAll => {
                visit.finish_open_word(false);
                visit.words.select_all();
            }
            TextAction::Copy | TextAction::Cut => {
                visit.finish_open_word(false);
                if let Some(clip) = visit.words.copy()? {
                    if action == TextAction::Cut { visit.words.write(&TextWrite::text(""), app_lang)?; }
                    self.typing.copied = Some(clip.story.text.clone());
                    self.typing.clip = Some(clip);
                }
            }
            TextAction::Kern { to, big } => {
                visit.finish_open_word(false);
                let Some((left_start, seam_abs, right_end, explicit_em, is_rtl, writing)) = Self::visit_pair_kern_info(visit) else {
                    return Ok(());
                };
                let Some(sign) = Self::pair_kern_direction_sign(writing, is_rtl, to) else {
                    return Ok(());
                };
                let step = if big { super::text_letter_properties::PAIR_KERN_BIG_STEP_EM } else { super::text_letter_properties::PAIR_KERN_STEP_EM };
                if let Some(em) = explicit_em {
                    let next_em = (((em + sign * step).clamp(-1.0, 1.0)) * 1000.0).round() / 1000.0;
                    if let Ok(next) = visit.words.story.set_pair_kern(
                        left_start,
                        seam_abs,
                        right_end,
                        Some(layer_core::authored::text::Length::em(next_em)),
                    ) {
                        visit.words.story = Arc::new(next);
                        visit.pending_kern = None;
                    }
                } else {
                    let delta = sign * step;
                    match visit.pending_kern.as_mut() {
                        Some(pk) if pk.left_start == left_start && pk.seam_abs == seam_abs && pk.right_end == right_end && pk.is_rtl == is_rtl => {
                            pk.delta_em += delta;
                        }
                        _ => {
                            visit.pending_kern = Some(PendingAutoKern { left_start, seam_abs, right_end, is_rtl, delta_em: delta });
                        }
                    }
                    visit.step += 1;
                    visit.revision += 1;
                    visit.redo.clear();
                    visit.follow = TextFollow::Words;
                    return Ok(());
                }
            }
            TextAction::SetKern { em } => {
                visit.finish_open_word(false);
                let Some((left_start, seam_abs, right_end, _, _, _)) = Self::visit_pair_kern_info(visit) else {
                    return Ok(());
                };
                let len = em.map(|v| layer_core::authored::text::Length::em((v.clamp(-1.0, 1.0) * 1000.0).round() / 1000.0));
                if let Ok(next) = visit.words.story.set_pair_kern(left_start, seam_abs, right_end, len) {
                    visit.words.story = Arc::new(next);
                    visit.pending_kern = None;
                }
            }
            TextAction::New | TextAction::Edit | TextAction::SendLetterBack | TextAction::BringLetterForward | TextAction::ResetLetter | TextAction::FinishMarked | TextAction::Done | TextAction::Fonts { .. } | TextAction::FavoriteFont { .. } | TextAction::AddFont | TextAction::OpenReading | TextAction::SetReadingInput { .. } | TextAction::ReadingUndo | TextAction::ReadingRedo | TextAction::ReadingNext | TextAction::ReadingPrevious | TextAction::AcceptReading | TextAction::CancelReading | TextAction::RemoveReading => (),
        }
        visit.note(&before, kind, self.typing.trial.is_some());
        Ok(())
    }
    fn remember_text(&mut self, action: &TextAction) -> Result<(), String> {
        match action {
            TextAction::Look { look } => {
                if let TextLook::Size(size) = look { self.typing.next_size = Some(f64::from(*size)); }
                let mut next = self.next_text()?;
                look.apply(&mut next, &self.typing.shelf)?;
                self.typing.next = Some(next);
            }
            TextAction::Font { pick, group } => {
                self.typing.font = Some(pick.clone());
                if let Some(trial) = &mut self.typing.trial { trial.picked = Some((pick.clone(), *group)); }
            }
            _ => (),
        }
        Ok(())
    }
    pub(super) fn set_text_size(&mut self, size: f32) -> Result<UiChange, String> { self.text_action(TextAction::Look { look: TextLook::Size(size) }) }
    pub(super) fn settle_queued_text(&mut self) -> Result<(), String> {
        if self.typing.visit.as_ref().is_some_and(|visit| !visit.waiting.is_empty()) { self.settle_text()?; }
        Ok(())
    }
    pub(super) fn recolor_text(&mut self) -> Result<(), String> {
        self.settle_queued_text()?;
        let paint = fill_style_for_color(self.state.colors.definition());
        let Some(visit) = &mut self.typing.visit else { return Ok(()) };
        visit.finish_open_word(false);
        let before = visit.words.clone();
        visit.words.restyle(|chars, _| chars.paint = Some(paint.clone()))?;
        visit.note(&before, EditKind::Style, false);
        Ok(())
    }
    fn text_now(&self) -> Option<TextNow> {
        let font = self.font_name();
        Some(match &self.typing.visit {
            Some(visit) => TextNow::of(&visit.words, &self.typing.shelf, font, 16.0, visit.frame.size.is_some()),
            None => TextNow::of(&self.next_text().ok()?, &self.typing.shelf, font, self.text_size(), true),
        })
    }
    #[cfg(test)]
    pub(super) fn typing_font(&self) -> Option<Arc<str>> { self.font_in_use() }
    #[cfg(test)]
    pub(super) fn set_typing_selection(&mut self, selection: SelectionRange) {
        if let Some(v) = &mut self.typing.visit { v.words.selection = selection; if let Some(s) = &mut v.shown { s.caret = v.words.caret(); } }
    }
    fn starting_font(&self) -> FontPick {
        self.typing.font.clone().unwrap_or_else(|| self.typing.shelf.starting(&self.state.settings.fonts, self.localization().language()))
    }
    pub(super) fn choose_fonts_for(&mut self, layer: Option<u64>) {
        self.typing.fonts_for = self.engine.document().working.occurrence.filter(|at| layer == Some(occurrence_token(*at)))
            .map(|at| (at, self.texts_to_set(at).into_iter().map(|(item, _)| item).collect::<Vec<_>>())).filter(|(_, texts)| !texts.is_empty());
    }
    pub(super) fn tries_fonts(&self) -> bool { self.typing.fonts_for.is_some() }
    fn words_to_dress(&self) -> Option<Words> {
        if let Some(visit) = &self.typing.visit { return Some(visit.words.clone()); }
        let (layer, texts) = self.typing.fonts_for.as_ref()?;
        self.editable_text_with_transforms(*layer, *texts.first()?).map(|text| Words::new(text.story, 0))
    }
    fn dress_selected_text(&mut self, pick: FontPick, group: Option<FontGroup>) -> Result<(), String> {
        let Some((layer, texts)) = self.typing.fonts_for.clone() else { return Ok(()) };
        let changes = texts.into_iter().filter_map(|item| Some((item, self.editable_text_with_transforms(layer, item)?))).map(|(item, text)| {
            let mut words = Words::new(text.story, 0);
            words.restyle_words(|chars, fonts| self.typing.shelf.dress(&pick, chars, fonts))?;
            Ok(TextChange { item, story: words.story, frame: text.frame, placement: text.placement, first_baseline: None })
        }).collect::<Result<Vec<_>, String>>()?;
        self.queue_text_edits(layer, changes, TextEditMode::Preview, true)?;
        if let Some(trial) = &mut self.typing.trial { trial.picked = Some((pick, group)); }
        Ok(())
    }
    fn font_in_use(&self) -> Option<Arc<str>> {
        match self.words_to_dress() {
            Some(words) => words.font().and_then(|font| self.typing.shelf.worn(font)),
            None => Some(self.starting_font().font),
        }
    }
    fn font_name(&self) -> Arc<str> {
        let written = self.words_to_dress().and_then(|words| words.font()?.families.first().cloned());
        self.font_in_use().map(|id| self.typing.shelf.name(&id, self.localization().language())).or(written).unwrap_or_else(|| "".into())
    }

    fn font_words(&self) -> FontWords {
        let l = self.localization();
        let Some(words) = self.words_to_dress() else { return FontWords::of("", 0..0, None, l) };
        let (start, end) = words.selection.ordered();
        FontWords::of(words.text(), start as usize..end as usize, Some(words.style()), l).worn(words.style(), words.fonts())
    }
    pub(super) fn open_fonts(&mut self) -> u32 {
        let (words, was, language) = (self.font_words(), self.font_in_use(), self.localization().language());
        self.typing.shelf.open(words);
        let group = self.typing.shelf.place(was.as_deref(), &self.state.settings.fonts, language);
        let undo = self.typing.visit.as_ref().map_or(0, |visit| visit.undo.len());
        let view = self.lift_text();
        let moved = if view.is_some() { regions::CAMERA } else { 0 };
        self.typing.trial = Some(FontTrial { before: self.typing.visit.as_ref().map(|visit| visit.words.clone()), was, undo, picked: None, view });
        self.show_fonts_of(group);
        moved | self.update_settings_bar()
    }
    pub(super) fn close_fonts(&mut self) -> Result<u32, String> {
        let Some(FontTrial { before, was, undo, picked, view }) = self.typing.trial.take() else { return Ok(0) };
        if self.typing.fonts_for.take().is_some() { self.commit_pending_text_edit()?; }
        let view = view.filter(|(before, revision)| self.state.camera.revision == *revision && self.state.camera.viewport == before.viewport);
        let moved = self.update_settings_bar() | if view.is_some() { regions::CAMERA } else { 0 };
        if let Some((before, _)) = view { self.move_view(before); }
        let Some((pick, group)) = picked else { return Ok(moved) };
        if was.as_ref() == Some(&pick.font) {
            let unchanged = self.typing.visit.as_ref().zip(before.as_ref()).is_some_and(|(visit, before)| visit.words.story == before.story && visit.undo.len() > undo);
            if unchanged && self.text_history(false)?.is_some() && let Some(visit) = &mut self.typing.visit { visit.redo.clear(); }
            self.refresh_document();
            return Ok(moved | regions::DOCUMENT);
        }
        self.state.settings.fonts.used(pick, group);
        self.request(HostRequestKind::SaveSettings { settings: Box::new(self.state.settings.clone()) })?;
        Ok(moved | regions::HOST | regions::SETTINGS)
    }
    pub fn know_fonts(&mut self, fonts: &crate::fonts::KnownFonts) -> UiChange {
        if !self.typing.shelf.know(fonts) { return UiChange::default(); }
        self.fonts_arrived();
        if self.typing.trial.is_some() {
            let words = self.typing.shelf.words().clone();
            self.typing.shelf.open(words);
        }
        self.refresh_commands();
        if self.text_properties() == self.typing.shown_properties { return self.changed(regions::BRUSH | regions::COMMANDS, false); }
        self.refresh_document();
        self.changed(regions::BRUSH | regions::COMMANDS | regions::DOCUMENT, false)
    }
    pub fn wear_added_font(&mut self, id: Arc<str>) -> Result<UiChange, String> {
        if self.typing.trial.is_none() { return Ok(UiChange::default()); }
        self.show_fonts_of(FontGroup::Own);
        self.text_action(TextAction::Font { pick: FontPick::plain(id), group: None })
    }
    pub fn show_device_fonts(&mut self) -> UiChange {
        if self.typing.trial.is_none() || self.typing.shelf.count(FontGroup::Device, &self.state.settings.fonts) == 0 { return UiChange::default(); }
        self.show_fonts_of(FontGroup::Device);
        self.refresh_brush_settings();
        self.changed(regions::BRUSH, false)
    }
    pub fn font_sample(&self, preview: &FontPreview) -> Option<Arc<Story>> { self.typing.shelf.sample(preview) }
    pub(super) fn show_fonts_of(&mut self, group: FontGroup) {
        let shown = self.drawer_pickers.entry(DrawerPicker::Fonts).or_default();
        shown.set = Some(DrawerPickerSetKey::FontGroup { group });
        shown.query.clear();
    }
    pub(super) fn fonts_view(&self) -> DrawerPickerView {
        let l = self.localization();
        let (memory, shelf, language) = (&self.state.settings.fonts, &self.typing.shelf, l.language());
        let shown = self.drawer_pickers.get(&DrawerPicker::Fonts);
        let query = shown.map_or("", |shown| shown.query.trim());
        let groups = shelf.groups(memory, language);
        let group = match shown.and_then(|shown| shown.set.as_ref()) {
            Some(DrawerPickerSetKey::FontGroup { group }) if groups.iter().any(|(known, _)| known == group) => *group,
            _ => FontGroup::Comic,
        };
        let searching = !query.is_empty();
        let in_use = self.font_in_use();
        let rows = if searching { shelf.search(query, memory, l) } else { shelf.rows(group, memory, language) }.into_iter().map(|row| {
            let chosen_from = (!searching && !matches!(group, FontGroup::Recent | FontGroup::Own | FontGroup::Device)).then_some(group);
            let note = row.note.map(|note| note.text(l));
            DrawerPickerRow {
                key: DrawerPickerRowKey::Font { pick: row.pick.clone() }, location: note, section: 0, favorite: Some(row.favorite),
                item: ToolSetItem {
                    label: row.name, icon: "text", selected: in_use.as_ref() == Some(&row.pick.font),
                    action: UiAction::Text { action: TextAction::Font { pick: row.pick, group: chosen_from } },
                    tap_action: None, enabled: true, disabled_reason: None, tooltip: None, preview: None, changed: false,
                },
            }
        }).collect();
        let label = |group: FontGroup| if group == FontGroup::Device && shelf.asks_for_device() { MessageId::FONTS_USE_DEVICE } else { group.label() };
        let sets = groups.into_iter().map(|(known, start)| DrawerPickerSet {
            key: DrawerPickerSetKey::FontGroup { group: known }, label: l.text(label(known)), icon: known.icon(),
            count: shelf.count(known, memory), selected: !searching && known == group,
            start: match start {
                crate::fonts::GroupStart::Joined => DrawerPickerSetStart::Joined,
                crate::fonts::GroupStart::Line => DrawerPickerSetStart::Line,
                crate::fonts::GroupStart::Latin => DrawerPickerSetStart::Caption { text: l.text(MessageId::FONTS_LATIN_STYLES) },
            },
        }).collect();
        DrawerPickerView {
            picker: DrawerPicker::Fonts, title: l.text(MessageId::FONTS_TITLE),
            source: if searching { DrawerPickerSource::Search } else { DrawerPickerSource::Set { key: DrawerPickerSetKey::FontGroup { group } } },
            set_title: l.text(if searching { MessageId::WORKSPACE_PICKER_SEARCH_HINT } else { group.label() }),
            note: (!searching && group == FontGroup::Device).then(|| l.text(MessageId::FONTS_DEVICE_NOTE)),
            sample: shelf.sample_serial(), sets, rows, search_query: shown.map_or_else(String::new, |shown| shown.query.clone()),
        }
    }

    pub(super) fn typed_bounds(&self) -> Option<[f32; 4]> {
        let (visit, shown, plane) = (self.typing.visit.as_ref()?, self.shown_laid()?, self.typing_plane()?);
        let [x0, y0, x1, y1] = shown.map.text_bounds().unwrap_or_else(|| visit.shown_bounds(shown, true));
        let corners: Vec<_> = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].into_iter().filter_map(|corner| plane.map(corner)).collect();
        let fold = |axis: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|corner| corner[axis]).reduce(pick).unwrap_or_default() as f32;
        Some([fold(0, f64::min), fold(1, f64::min), fold(0, f64::max), fold(1, f64::max)])
    }
    fn typed_view(&self) -> Option<Bounds> {
        let [x0, y0, x1, y1] = self.typed_bounds().or_else(|| {
            let (layer, texts) = self.typing.fonts_for.as_ref()?;
            self.vector_items_bounds(*layer, &texts.iter().copied().collect())
        })?;
        let to_view = self.document_to_logical();
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| to_view(Point { x, y }));
        let fold = |axis: usize, pick: fn(f32, f32) -> f32| corners.iter().map(|corner| corner[axis]).reduce(pick).unwrap_or_default();
        let (x, y) = (fold(0, f32::min), fold(1, f32::min));
        Some(Bounds { x, y, width: (fold(0, f32::max) - x).max(1.), height: (fold(1, f32::max) - y).max(1.) })
    }
    pub(super) fn beside_text(&self) -> DrawerAnchor {
        let [width, height] = self.workspace_viewport();
        DrawerAnchor::button(self.typed_view().unwrap_or(Bounds { x: width * 0.5, y: height * 0.5, width: 1., height: 1. }))
    }
    pub(super) fn fonts_replace_keyboard(&self) -> bool { self.typing.trial.is_some() && self.phone_layout().is_some() }
    fn lift_text(&mut self) -> Option<(Camera, u64)> {
        let (phone, words) = (self.phone_layout()?, self.typed_view()?);
        let sheet = phone.sheet_layout(false);
        let (open, all, tiles) = (sheet.open, sheet.full_bounds, phone.grid);
        let across = match sheet.edge {
            Edge::Bottom => [all.x, all.x + all.width],
            Edge::Left => [open.x + open.width, all.x + all.width],
            _ => [all.x, open.x],
        };
        let down = if sheet.edge == Edge::Bottom { [tiles.y + tiles.height, open.y] } else { [all.y, all.y + all.height] };
        let shift = [([words.x, words.width], across), ([words.y, words.height], down)].map(|([at, size], [start, end])| {
            let (first, last) = (start + LIFTED_GAP, end - LIFTED_GAP - size);
            if first <= last { at.clamp(first, last) - at } else { (first + last) * 0.5 - at }
        });
        if shift == [0.; 2] { return None; }
        let (before, dpi) = (self.state.camera.clone(), self.surface_scale());
        self.move_view(Camera { translation: [before.translation[0] + shift[0] * dpi, before.translation[1] + shift[1] * dpi], ..before.clone() });
        Some((before, self.state.camera.revision))
    }
    pub(super) fn move_view(&mut self, camera: Camera) {
        self.state.camera = Camera { revision: self.state.camera.revision + 1, ..camera };
        self.sync_camera();
        self.canvas_bar_camera_moved();
        self.state.text_typing = self.text_typing_view();
    }
    fn typing_steady_key(&mut self) -> Option<TypingSteadyKey> {
        let v = self.typing.visit.as_ref()?;
        let place = v.place?;
        let name = self.engine.document().scene().occurrence(place.layer).map(|o| o.name.clone());
        Some(TypingSteadyKey {
            place,
            empty: v.words.text().is_empty(),
            selected: !v.words.selection.is_empty(),
            text_undo: self.text_history_ready(false).unwrap_or(false),
            text_redo: self.text_history_ready(true).unwrap_or(false),
            engine_undo: self.engine.can_undo(),
            engine_redo: self.engine.can_redo(),
            modified: self.live_save_status().unsaved(),
            name,
        })
    }
    pub(super) fn offer_text_options(&mut self) -> bool {
        if self.typing.offered == self.text_now() { return false; }
        if self.layer_interaction.tool == LayerCanvasTool::Text
            && !self.cropping()
            && !self.refining_edge()
            && !self.operation.active()
            && !self.guide_bar_tool()
        {
            self.state.tool_settings = self.text_settings();
            self.state.tool_extra = self.text_options();
            self.state.tool_extra.extend(self.perspective_face_option());
        } else {
            self.refresh_tools();
        }
        true
    }
    pub(super) fn text_settings(&mut self) -> Vec<ToolSetting> {
        self.typing.offered = self.text_now();
        self.typing.offered.as_ref().map(|now| text_look::size_setting(now, self.localization())).into_iter().collect()
    }
    pub(super) fn text_options(&mut self) -> Vec<ToolOption> {
        self.text_now().map_or_else(Vec::new, |now| text_look::options(&now, self.localization()))
    }
    pub(super) fn settle_letters_for_edit(&mut self) {
        if self.highlighted_letters().is_none() || self.typing.visit.as_ref().is_some_and(|v| !v.waiting.is_empty()) {
            let _ = self.settle_text();
        }
    }
    fn edit_highlighted_letters(&mut self, change: impl Fn(&Story, &LetterGeometry, TextRange) -> Result<Story, &'static str>) {
        self.settle_letters_for_edit();
        let Some(typed) = self.typing_property_target() else { return };
        let Some((geom, letters)) = self.highlighted_letters() else { return };
        let Ok(next) = change(&typed.story, geom, letters) else { return };
        if next == *typed.story { return; }
        self.apply_typing_property_edit(next, (*typed.frame).clone(), false);
    }
    fn text_reach(&mut self, point: [f64; 2], reach: TextReach) -> Result<(), String> {
        let Some(visit) = &mut self.typing.visit else { return Ok(()) };
        visit.follow = TextFollow::Words;
        visit.waiting.push_back(TextAction::Reach { point, reach });
        self.run_text()
    }

    pub(super) fn settle_text(&mut self) -> Result<(), String> {
        while self.typing.visit.as_ref().is_some_and(|visit| !visit.settled()) {
            let area_sources = self.typing.visit.as_ref().and_then(|visit| self.area_sources_for_visit(visit));
            let (Some(visit), Some(layout)) = (&self.typing.visit, self.typing.layout.clone()) else { return Ok(()) };
            let typed = visit.typed_text(area_sources);
            let laid = match typed.clone().lay_out(&*layout) {
                Some(laid) => laid,
                None if self.typing.visit.as_mut().is_some_and(Visit::keep_shown_look) => continue,
                None => typed.lay_out_at_once(&*layout),
            };
            self.show_text(laid)?;
            self.run_text()?;
        }
        Ok(())
    }
    fn show_text(&mut self, laid: Laid) -> Result<(), String> {
        let Some(mut visit) = self.typing.visit.take() else { return Ok(()) };
        let shown = self.write_text(&mut visit, laid);
        self.typing.visit = Some(visit);
        if !self.quiet_preview_active() {
            self.layer_interaction.changed = true;
        }
        shown
    }
    fn write_text(&mut self, visit: &mut Visit, laid: Laid) -> Result<(), String> {
        let revision = laid.revision;
        if visit.revision == revision {
            (visit.words.story, visit.frame, visit.placement, visit.slip) = (laid.words.story.clone(), laid.frame.clone(), laid.placement, laid.slip);
            (visit.pending_kern, visit.first_baseline, visit.pulled_sides) = (None, None, [false; 2]);
        }
        let caret = if visit.revision == revision { visit.words.caret() } else { laid.words.caret() };
        let unwritten = visit.place.is_none() && laid.words.text().is_empty();
        let unchanged = |shown: &Shown| shown.revision == revision || shown.laid.same_text(&laid) || shown.laid.revision == 0 && laid.step == 0;
        let Some(previous) = visit.shown.as_ref().filter(|shown| !unwritten && !unchanged(shown)).map(|shown| shown.laid.clone()) else {
            visit.shown = Some(Shown { place: visit.place, laid: Arc::new(laid), caret, revision, foreign: false });
            return Ok(());
        };
        let undo_len = self.engine.undo_len();
        if undo_len > visit.history {
            visit.absorb_foreign(undo_len);
        } else if undo_len < visit.history {
            visit.undo.clear();
            visit.redo.clear();
            visit.committed = None;
        }
        let joins = visit.committed.is_some_and(|step| step == laid.step || previous.words.marked.is_some());
        match visit.place {
            Some(place) => {
                let edit = self.text_change(place, &laid, &previous)?;
                if joins { self.engine.amend_edit(edit).map_err(error)? } else { self.layer_edit(edit)? }
            }
            None => visit.place = Some(self.insert_text(&laid, visit.path, visit.balloon, false)?),
        }
        if !joins { visit.undo.extend(visit.shown.take()); }
        visit.history = self.engine.undo_len();
        visit.undo.drain(..visit.undo.len().saturating_sub(visit.history));
        visit.committed = Some(laid.step);
        visit.shown = Some(Shown { place: visit.place, laid: Arc::new(laid), caret, revision, foreign: false });
        Ok(())
    }
    fn text_layer_name(&self, words: &str) -> String {
        text_name(words).unwrap_or_else(|| self.localization().text(MessageId::DOCUMENTS_TEXT_LAYER_NAME).to_string())
    }
    fn text_change(&self, place: Place, laid: &Laid, was: &Laid) -> Result<Edit, String> {
        let document = self.engine.document();
        let object = document.scene().vector_layer(place.layer).ok_or("The vector layer was removed")?;
        let shaped = object.text_item(place.item).is_some_and(|text| text.steps.is_some());
        let laid_out = self.editable_text(place.layer, place.item).is_some_and(|(_, _, result, _)| result.is_some());
        let before = if shaped && !laid_out && was.result.is_some() { Some(was.written_to(object, place.item)?) } else { None };
        let object = before.as_ref().unwrap_or(object);
        let moved = shaped.then(|| object.place_item(place.item, laid.placement.compose(translation(minus(was.slip, laid.slip))))).transpose()?;
        let object = laid.written_to(moved.as_ref().unwrap_or(object), place.item)?;
        let mut edits = vec![document.vector_object_edit(place.layer, object).map_err(error)?];
        let (old, name) = (self.text_layer_name(was.words.text()), self.text_layer_name(laid.words.text()));
        if let Some(mut layer) = document.scene().occurrence(place.layer).filter(|layer| old != name && *layer.name == *old).cloned() {
            layer.name = name.into();
            edits.push(self.occurrence_change(place.layer, layer)?);
        }
        Ok(Edit::Batch(edits))
    }
    fn words_over_picture(&self) -> Option<(Place, Arc<Laid>)> {
        let visit = self.typing.visit.as_ref()?;
        let place = visit.place?;
        if let Some((_, laid)) = self.typing.reading.as_ref().and_then(|draft| draft.preview_laid.as_ref())
            && self.scene_preview_owner.is_none_or(|owner| owner == ScenePreviewOwner::OpenText)
        {
            return Some((place, laid.clone()));
        }
        let shown = visit.shown.as_ref().filter(|shown| shown.laid.result.is_some() && !shown.laid.waits())?;
        let text = self.engine.document().scene().vector_layer(place.layer)?.text_item(place.item)?;
        let picture = matches!(text.state(), TextState::Editable { result: Some(result), .. } if result.mode() == ResultMode::SourcePixels);
        (picture && self.scene_preview_owner.is_none_or(|owner| owner == ScenePreviewOwner::OpenText)).then(|| (place, shown.laid.clone()))
    }
    pub(super) fn show_words_over_picture(&mut self) -> bool {
        let (wanted, stamp) = (self.words_over_picture(), self.document_stamp());
        if self.typing.over_picture.as_ref().map(|(at, laid)| (*at, Arc::as_ptr(laid))) == wanted.as_ref().map(|(_, laid)| (stamp, Arc::as_ptr(laid))) { return false; }
        let preview = wanted.as_ref().and_then(|(Place { layer, item }, laid)| {
            let mut candidate = self.engine.document().clone();
            let handle = candidate.scene().vector_handle(*layer)?;
            let object = candidate.artwork.vectors.get_mut(handle)?;
            *object = laid.written_to(object, *item).ok()?;
            Some((*layer, candidate.scene().snapshot()))
        });
        self.typing.over_picture = wanted.map(|(_, laid)| (stamp, laid));
        match preview {
            Some((above, scene)) => self.claim_scene_preview(ScenePreviewOwner::OpenText, above, scene),
            None => self.release_scene_preview(ScenePreviewOwner::OpenText),
        }
        self.layer_interaction.changed = true;
        true
    }
    fn insert_text(&mut self, laid: &Laid, path: Option<Place>, balloon: Option<super::text_balloon::BalloonVisit>, amend: bool) -> Result<Place, String> {
        let result = laid.result.as_deref().ok_or("The words have no layout")?;
        if let Some(bv) = balloon {
            let document = self.engine.document();
            let object = document.scene().vector_layer(bv.layer).ok_or("The vector layer was removed")?;
            let (object, item) = object.with_linked_text(&[bv.path_id], bv.path_id, &laid.words.story, &laid.frame, result, &laid.pictures.images(), laid.placement)?;
            let edit = document.vector_object_edit(bv.layer, object).map_err(error)?;
            if amend { self.engine.amend_edit(edit).map_err(error)?; } else { self.layer_edit(edit)?; }
            return Ok(Place { layer: bv.layer, item });
        }
        if let Some(Place { layer, item }) = path {
            let document = self.engine.document();
            let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
            let (object, item) = object.text_for_path(item, &laid.words.story, &laid.frame, result, &laid.pictures.images(), laid.placement)?;
            self.layer_edit(document.vector_object_edit(layer, object).map_err(error)?)?;
            return Ok(Place { layer, item });
        }
        let (object, item) = VectorObject::default().with_text(&laid.words.story, &laid.frame, result, &laid.pictures.images(), laid.placement)?;
        let layer = self.new_vector_layer(object, self.text_layer_name(laid.words.text()))?;
        Ok(Place { layer, item })
    }
    fn remove_text(&mut self, place: Place) -> Result<(), String> {
        let document = self.engine.document();
        let object = document.scene().vector_layer(place.layer).ok_or("The vector layer was removed")?.remove_items(&BTreeSet::from([place.item]))?;
        let edit = if object.records().next().is_some() { document.vector_object_edit(place.layer, object) } else { self.layer_deletion_edit(&BTreeSet::from([place.layer])) };
        self.layer_edit(edit.map_err(error)?)
    }

    pub(super) fn finish_open_word(&mut self, restore_recent_drop: bool) -> bool {
        let Some(visit) = self.typing.visit.as_mut() else { return false };
        if !visit.finish_open_word(restore_recent_drop) { return false; }
        self.layer_interaction.changed = true;
        self.state.text_typing = self.text_typing_view();
        true
    }

    pub(super) fn text_history_ready(&self, redo: bool) -> Option<bool> {
        let visit = self.typing.visit.as_ref()?;
        let undo_len = self.engine.undo_len();
        Some(if redo {
            !visit.redo.is_empty() && undo_len == visit.history
        } else {
            self.typing.reading.is_some()
                || visit.words.marked.is_some()
                || !visit.undo.is_empty()
                || (self.typing.press.is_none() && visit.has_pending_edit())
                || (undo_len > visit.history && visit.shown.is_some())
        })
    }
    pub(super) fn text_history(&mut self, redo: bool) -> Result<Option<bool>, String> {
        if !self.typing.open() { return Ok(None); }
        if !redo && self.typing.reading.is_some() {
            self.cancel_reading();
            return Ok(Some(false));
        }
        if redo && self.typing.reading.is_some() {
            self.cancel_reading();
        }
        if !redo && self.typing.visit.as_ref().is_some_and(|visit| visit.words.marked.is_some()) {
            let undo_len = self.engine.undo_len();
            let Some(visit) = self.typing.visit.as_mut() else { return Ok(Some(false)) };
            visit.dropped = None;
            visit.ime_reset += 1;
            let only_word = visit.committed == Some(visit.step) && undo_len == visit.history;
            if let Some(target) = visit.undo.pop_if(|target| only_word && visit.words.adds_only_marked_to(target.laid.words.text())) {
                self.engine.undo().map_err(error)?;
                visit.history = self.engine.undo_len();
                visit.return_to(Shown { foreign: false, ..target });
            } else {
                visit.words.drop_marked()?;
                visit.burst = None;
                visit.revision += 1;
                visit.follow = TextFollow::OffScreen;
                if let Some(shown) = visit.shown.as_mut().filter(|shown| shown.laid.words.story == visit.words.story && !shown.laid.waits()) {
                    shown.revision = visit.revision;
                    shown.caret = visit.words.caret();
                    visit.asked = visit.revision;
                }
            }
            self.layer_interaction.changed = true;
            return Ok(Some(true));
        }
        self.settle_text()?;
        let undo_len = self.engine.undo_len();
        let Some(visit) = self.typing.visit.as_mut() else { return Ok(Some(false)) };
        if undo_len > visit.history { visit.absorb_foreign(undo_len); }
        if visit.history != undo_len { return Ok(Some(false)); }
        let Some(target) = (if redo { visit.redo.pop() } else { visit.undo.pop() }) else { return Ok(Some(false)) };
        if redo { self.engine.redo() } else { self.engine.undo() }.map_err(error)?;
        visit.history = self.engine.undo_len();
        let foreign = target.foreign;
        if let Some(shown) = visit.shown.take() {
            let entry = Shown { foreign, ..shown };
            if redo { visit.undo.push(entry) } else { visit.redo.push(entry) }
        }
        visit.return_to(Shown { foreign: false, ..target });
        self.layer_interaction.changed = true;
        Ok(Some(true))
    }

    pub fn keep_typed_words(&mut self) -> UiChange {
        let finished = self.finish_open_word(true);
        if !finished && self.typing.visit.as_ref().is_none_or(Visit::settled) { return UiChange::default(); }
        if let Err(error) = self.settle_text() { self.notify(error); }
        self.refresh_document();
        self.changed(regions::DOCUMENT, true)
    }

    fn close_text(&mut self) -> Result<(Option<Place>, Option<super::text_balloon::BalloonVisit>), String> {
        if self.typing.open() && self.pinch_owns_touch() { let c = self.pinch_commit_for_command()?; self.defer_publication(c); }
        self.commit_or_drop_reading()?;
        self.finish_open_word(false);
        self.settle_text()?;
        let Some(visit) = self.typing.visit.take() else { return Ok((None, None)) };
        (self.typing.press, self.typing.pinch, self.layer_interaction.changed) = (None, None, true);
        self.typing.taps.clear();
        let balloon = visit.balloon;
        let created_balloon = balloon.is_some_and(|b| b.created_path);
        let Some((shown, place)) = visit.shown.and_then(|shown| shown.place.map(|place| (shown, place))) else { return Ok((None, balloon)) };
        let laid = &shown.laid;
        let blank = laid.words.blank();
        if visit.keep_steps {
            if blank { self.remove_text(place)?; }
            return Ok(((!blank).then_some(place), balloon));
        }
        let steps = if self.engine.undo_len() == visit.history && !visit.undo.iter().any(|shown| shown.foreign) { visit.undo.len() } else { 0 };
        if steps < 1 + usize::from(!blank && !created_balloon) {
            if blank { self.remove_text(place)?; }
            return Ok(((!blank).then_some(place), balloon));
        }
        if self.engine.undo().is_err() { return Ok((Some(place), balloon)); }
        for _ in 1..steps { self.engine.undo().map_err(error)?; }
        let first = &visit.undo[0];
        let out = match first.place {
            None if blank => None,
            None => Some(self.insert_text(laid, visit.path, balloon, created_balloon)?),
            Some(place) if blank => { self.remove_text(place)?; None }
            Some(place) => {
                if !first.laid.same_text(laid) {
                    let edit = self.text_change(place, laid, &first.laid)?;
                    self.layer_edit(edit)?;
                }
                Some(place)
            }
        };
        Ok((out, balloon))
    }
    pub(super) fn finish_text(&mut self) -> Result<(), String> { self.close_text().map(|_| ()) }
    pub(super) fn leave_text(&mut self) -> Result<(), String> {
        let (place, balloon) = self.close_text()?;
        if self.finger.object.is_some() {
            let change = self.release_finger_object(true)?;
            self.defer_publication(change);
            return Ok(());
        }
        self.object_tool(LayerCanvasTool::Move)?;
        if let Some(bv) = balloon
            && self.engine.document().scene().vector_layer(bv.layer)
                .and_then(|o| o.path_item(bv.path_id))
                .is_some_and(|p| p.balloon.is_some())
        {
            self.set_active_balloon_body(bv.layer, bv.path_id, bv.body_key);
            self.select_vector_items(bv.layer, BTreeSet::from([bv.path_id]))?;
            return Ok(());
        }
        if let Some(Place { layer, item }) = place { self.select_vector_items(layer, BTreeSet::from([item]))?; }
        Ok(())
    }

    pub(super) fn text_under(&self, point: [f64; 2], reach: f64) -> Option<(OccurrenceHandle, ItemId)> {
        let document = self.engine.document();
        let scene = document.scene();
        let active = document.working.occurrence;
        let pick_in = |layer: OccurrenceHandle| {
            let object = scene.vector_layer(layer).filter(|_| document.layer_is_visible(layer) && !document.is_locked(layer))?;
            let [ox, oy] = scene.occurrence_offset64(layer);
            let raw = self.with_vector_index(layer, |idx| idx.hit(object, [point[0] - ox, point[1] - oy], reach))?;
            let scope = if Some(layer) == active { self.vector_group_scope(layer) } else { Vec::new() };
            let item = object.direct_child_in_scope(raw, &scope)?;
            self.is_text(layer, item).then_some((layer, item))
        };
        active.and_then(pick_in)
            .or_else(|| scene.order().iter().copied().filter(|&layer| Some(layer) != active).find_map(pick_in))
    }
    fn pick_is_text_or_balloon(&self, pick: super::vector_moves::CanvasObjectPick) -> Option<(OccurrenceHandle, ItemId, Option<u64>)> {
        let super::vector_moves::CanvasObjectPick::Vector { layer, item, balloon_body } = pick else { return None };
        if self.is_text(layer, item) { return Some((layer, item, None)); }
        balloon_body.map(|(_, key)| (layer, item, Some(key)))
    }
    pub(super) fn object_tap_or_double_click(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        let tool = self.finger_object_tool();
        if !matches!(tool, LayerCanvasTool::Move | LayerCanvasTool::EditPoints) { return Ok(false); }
        let point = [f64::from(p.x), f64::from(p.y)];
        let (device, position) = (Self::vector_tap_device(event.tool), self.vector_tap_pos(&event));
        let deferred_tap = tool == LayerCanvasTool::Move && !self.trying() && !self.object_move_picks_on_down(event.tool);
        let opened = match event.phase {
            PenPhase::Down => {
                let (reach, spec, modifiers) = (self.vector_pick_reach(event.tool), self.vector_tap_spec(event.tool), self.interaction.modifiers);
                let blocked = modifiers.shift || modifiers.alt || self.choosing_text_path() || self.choosing_balloon_target()
                    || self.objects.placing() || self.operation.active();
                let active = self.engine.document().working.occurrence;
                let selected_wins = !deferred_tap && self.object_selected_wins(point, event.tool);
                let under = (!blocked)
                    .then(|| self.pick_canvas_object(point, reach, self.object_picks_all_layers()))
                    .flatten()
                    .filter(|&pick| !selected_wins || Some(pick.layer()) == active)
                    .filter(|&pick| deferred_tap || self.pick_is_text_or_balloon(pick).is_some());
                if under.is_none() { self.typing.taps.clear(); }
                under
                    .filter(|_| self.typing.taps.down(under, device, event.device_id, position, event.timestamp_ns, spec).is_some())
                    .and_then(|pick| self.pick_is_text_or_balloon(pick))
            }
            PenPhase::Move => { self.typing.taps.moved(device, event.device_id, position, event.timestamp_ns); None }
            PenPhase::Up => {
                let pending = self.typing.taps.pending_key().copied().flatten();
                let double = pending.filter(|_| self.typing.taps.up(device, event.device_id, position, event.timestamp_ns, true).is_some());
                if let Some(target) = double.and_then(|pick| self.pick_is_text_or_balloon(pick)) {
                    Some(target)
                } else {
                    if deferred_tap && let Some(picked) = pending.filter(|p| self.typing.taps.seed_key() == Some(&Some(*p))) {
                        return self.pick_object_tap(event, picked).map(|()| true);
                    }
                    None
                }
            }
            PenPhase::Cancel => { self.typing.taps.clear(); None }
            PenPhase::Hover => None,
        };
        let Some((layer, item, balloon_key)) = opened else { return Ok(false) };
        self.typing.touched = event.tool == layer_engine::ToolKind::Finger;
        self.layer_pen(PenEvent { phase: PenPhase::Cancel, ..event })?;
        if balloon_key.is_none() && self.is_text(layer, item) {
            self.edit_text(layer, item, Some(point))?;
        } else {
            self.open_or_edit_balloon_body(layer, item, balloon_key.unwrap_or(1), Some(point))?;
        }
        Ok(true)
    }
    fn pick_object_tap(&mut self, event: PenEvent, picked: super::vector_moves::CanvasObjectPick) -> Result<(), String> {
        let keep_taps = self.pick_is_text_or_balloon(picked).is_some();
        let taps = keep_taps.then(|| std::mem::take(&mut self.typing.taps));
        let released = self.layer_pen(PenEvent { phase: PenPhase::Cancel, ..event });
        if let Some(taps) = taps { self.typing.taps = taps; }
        released?;
        self.dismiss_notice();
        self.select_canvas_object_pick(picked)
    }
    fn visit_pair_kern_info(visit: &Visit) -> Option<(u64, u64, u64, Option<f64>, bool, WritingMode)> {
        if !visit.words.selection.is_empty() || visit.words.marked.is_some() { return None; }
        let offset = visit.words.selection.focus as usize;
        let story = &visit.words.story;
        let result = visit.shown.as_ref().filter(|s| s.revision == visit.revision).and_then(|s| s.laid.result.as_deref());
        let units = super::text_letters::atomic_story_ranges(story, result);
        let right_idx = units.iter().position(|&(s, _)| s == offset)?;
        if right_idx == 0 { return None; }
        let (ls, le) = units[right_idx - 1];
        let (rs, re) = units[right_idx];
        if le != offset || rs != offset { return None; }
        if story.text[ls..re].chars().any(|c| matches!(c, '\n' | '\r' | '\u{2028}')) { return None; }
        let em_size = super::text_letters::char_style_at(story, ls).size.unwrap_or(16.0).max(1e-6);
        let explicit_em = story.pair_kern_at(offset as u64).map(|len| layer_text::metrics::resolve_length(len, em_size) / em_size);
        let is_rtl = result.and_then(|res| {
            res.clusters.iter().find(|c| c.source.aux.is_none() && (c.source.base.start as usize) < re && (c.source.base.start + c.source.base.len) as usize > ls)
        }).is_some_and(|c| c.bidi_level % 2 == 1);
        let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
        Some((ls as u64, offset as u64, re as u64, explicit_em, is_rtl, writing))
    }

    pub(super) fn typing_pair_kern_snapshot(&self) -> Option<super::text_letter_properties::PairKernSnapshot> {
        let visit = self.typing.visit.as_ref()?;
        let place = visit.place?;
        let (left_start, seam_abs, right_end, explicit_em, _, _) = Self::visit_pair_kern_info(visit)?;
        Some(super::text_letter_properties::PairKernSnapshot {
            layer: place.layer,
            left_start,
            seam_abs,
            right_end,
            kern_em: explicit_em.unwrap_or(0.0),
            explicit: explicit_em.is_some(),
        })
    }

    pub(super) fn set_typing_pair_kern(&mut self, em: Option<f64>) -> Result<(), String> {
        if !self.typing.open() { return Ok(()); }
        let change = self.text_action(TextAction::SetKern { em })?;
        self.defer_publication(change);
        Ok(())
    }

    pub(super) fn font_shelf(&self) -> &FontShelf { &self.typing.shelf }

    pub(super) fn typing_balloon_visit(&self) -> Option<super::text_balloon::BalloonVisit> {
        self.typing.visit.as_ref().and_then(|v| v.balloon)
    }

    pub(super) fn reframe_typing_visit(&mut self) {
        if let Some(visit) = self.typing.visit.as_mut() {
            visit.revision += 1;
            visit.asked = 0;
            visit.follow = TextFollow::Words;
        }
    }

    pub(super) fn typing_property_target(&self) -> Option<TypedProperties> {
        let visit = self.typing.visit.as_ref()?;
        let (layer, item) = match (visit.place, visit.balloon) {
            (Some(place), _) => (place.layer, Some(place.item)),
            (None, Some(bv)) => (bv.layer, None),
            (None, None) => (self.engine.document().working.occurrence?, None),
        };
        let range = if visit.words.selection.is_empty() {
            (0, visit.words.story.text.len())
        } else {
            let (s, e) = visit.words.selection.ordered();
            (s as usize, e as usize)
        };
        let reading_range = reading::reading_target_range_at(&visit.words.story, visit.words.selection);
        let result = visit.shown.as_ref().and_then(|shown| shown.laid.result.clone());
        Some(TypedProperties { layer, item, story: visit.words.story.clone(), frame: visit.frame.clone(), result, range, reading_range })
    }

    pub(super) fn highlighted_letters(&self) -> Option<(&LetterGeometry, TextRange)> {
        let visit = self.typing.visit.as_ref().filter(|visit| visit.words.marked.is_none())?;
        let laid = &visit.shown.as_ref().filter(|shown| {
            same_letter_layout(&shown.laid.words.story, &shown.laid.frame, &visit.words.story, &visit.frame)
        })?.laid;
        let (start, end) = visit.words.selection.ordered();
        let letters = laid.letters()?;
        Some((letters, letters.whole_letters(TextRange::new(start, end - start))?))
    }

    pub(super) fn typing_flow_target(&self, layer: OccurrenceHandle) -> Option<(Arc<Frame>, Box<[ItemId]>)> {
        let visit = self.typing.visit.as_ref()?;
        let place = visit.place.filter(|p| p.layer == layer)?;
        let links = visit.links.clone().or_else(|| {
            Some(self.engine.document().scene().vector_layer(layer)?.text_item(place.item)?.links.clone())
        })?;
        Some((visit.frame.clone(), links))
    }

    pub(super) fn apply_typing_links(&mut self, next_frame: Frame, links: Box<[ItemId]>) {
        let Some(story) = self.typing.visit.as_mut().map(|v| { v.links = Some(links); (*v.words.story).clone() }) else { return };
        self.apply_typing_property_edit(story, next_frame, false);
    }
    pub(super) fn next_typed_letter(&self) -> Option<Story> { self.typing.visit.as_ref()?.words.next_letter() }
    pub(super) fn dress_next_typed_letter(&mut self, letter: &Story) {
        if let Some(visit) = &mut self.typing.visit { visit.words.dress_next_letter(letter); }
    }
    pub(super) fn apply_typing_property_edit(&mut self, next_story: Story, next_frame: Frame, preview: bool) {
        let Some(visit) = self.typing.visit.as_mut() else { return };
        visit.finish_open_word(false);
        let before = visit.words.clone();
        let frame_changed = *visit.frame != next_frame;
        visit.words.story = Arc::new(next_story);
        visit.frame = Arc::new(next_frame);
        if frame_changed || visit.words.story.writing != before.story.writing { visit.pulled_sides = [false; 2]; }
        if visit.words.story != before.story {
            visit.note(&before, EditKind::Style, self.typing.trial.is_some() || preview);
        } else if frame_changed {
            visit.step += 1;
            visit.reframed();
            visit.follow = TextFollow::Words;
        }
        if preview {
            if !self.quiet_preview_active() {
                self.offer_text_options();
            }
            return;
        }
        visit.burst = None;
        self.layer_interaction.changed = true;
        self.offer_text_options();
        self.refresh_document();
        self.refresh_commands();
    }
    pub fn sync_text_typing_view(&mut self) -> bool {
        let next = self.text_typing_view();
        let opened_or_tapped = next.as_ref().is_some_and(|next| {
            self.state.text_typing.as_ref().is_none_or(|prev| prev.taps != next.taps)
        });
        if opened_or_tapped {
            self.state.text_typing = next;
        }
        opened_or_tapped
    }

    pub(super) fn text_typing_view(&self) -> Option<TextTypingView> {
        let visit = self.typing.visit.as_ref()?;
        let ((words, selection), emphasis) = (visit.words.typed(), text_look::emphasis_of(&visit.words, &self.typing.shelf));
        let (map, plane) = (self.document_to_logical(), self.typing_plane()?);
        let vertical = visit.words.story.writing.is_some_and(|writing| writing != WritingMode::HorizontalTb);
        let edit = self.shown_laid().map(|shown| &shown.map);
        let shown_selection = visit.shown_selection();
        let marked_rect = visit.shown_marked().zip(edit).and_then(|((from, to), edit)| {
            let (sel_start, sel_end) = shown_selection.ordered();
            let (r_from, r_to) = if sel_start < sel_end && sel_start >= from && sel_end <= to {
                (sel_start, sel_end)
            } else {
                (from, to)
            };
            self.range_screen_bounds(edit, &plane, r_from, r_to)
        });
        let caret_rect = marked_rect.unwrap_or_else(|| {
            let ends = edit.and_then(|edit| canvas::caret_ends(edit, &plane, shown_selection.focus_pos())).unwrap_or_default()
                .map(|[x, y]| map(Point { x: x as f32, y: y as f32 }));
            let (x, y) = (ends[0][0].min(ends[1][0]), ends[0][1].min(ends[1][1]));
            [x, y, (ends[0][0] - ends[1][0]).abs().max(1.), (ends[0][1] - ends[1][1]).abs().max(1.)]
        });
        Some(TextTypingView {
            words, anchor: selection.anchor as u32, caret: selection.focus as u32,
            caret_rect,
            composing: visit.words.marked.is_some(), vertical, reset_seq: visit.ime_reset, bold: emphasis.bold, italic: emphasis.italic,
            taps: self.typing.tapped,
            reading: self.reading_field_view(),
            holds_letters: matches!(self.typing.press, Some(canvas::Press::Letters { .. })),
            keyboard: self.device_class() == DeviceClass::Desktop || visit.wants_keyboard,
        })
    }
}
