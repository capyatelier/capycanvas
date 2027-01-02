use super::{text_layout_queue::{TextChange, TextEditMode}, text_letters::EditableTextItem, text_shape::on_path, text_typing::text_box, *};
use layer_core::authored::{Affine64, text::{Frame, FrameKind, Story, TextAlign, TextDirection, TextState, WritingMode}, vector::ItemId};
use layer_text::{EditMap, LineEditInfo};
use layer_core::authored::vector::VectorObject;
use std::sync::Arc;

pub(super) const CONVERSIONS: [CommandId; 3] = [CommandId::ConvertToPointText, CommandId::ConvertToTextBox, CommandId::ConvertToPaths];

pub(super) const LETTERS_AT_ONCE: usize = 1_000;

type Item = (OccurrenceHandle, ItemId);
type Made = Result<(VectorObject, Vec<ItemId>), &'static str>;

pub(super) struct TextToPaths { token: Arc<()>, owner: u64, at: Item, was: VectorObject, asked: bool, made: Option<Made> }

pub(super) struct PathsJob { token: Arc<()>, item: ItemId, object: VectorObject }
pub(super) struct PathsReply { token: Arc<()>, made: Made }
impl PathsJob {
    pub(super) fn run(self) -> PathsReply { PathsReply { token: self.token, made: self.object.text_to_paths(self.item) } }
    pub(super) fn stopped(&self) -> PathsReply { PathsReply { token: self.token.clone(), made: Err("Text layout worker stopped") } }
}

struct Lines { place: Affine64, reach: [f64; 2], writing: WritingMode }

fn turned([x, y]: [f64; 2]) -> Affine64 { Affine64([x, y, -y, x, 0., 0.]) }
fn moved([x, y]: [f64; 2]) -> Affine64 { Affine64([1., 0., 0., 1., x, y]) }

fn lead(story: &Story, line: &LineEditInfo) -> f64 {
    let paragraph = story.para_rows.first().and_then(|(style, _)| story.paragraphs.get(*style as usize));
    let right_to_left = match paragraph.and_then(|paragraph| paragraph.direction) {
        Some(TextDirection::Rtl) => true,
        Some(TextDirection::Ltr) => false,
        _ => line.paragraph_level == 1,
    };
    let first = f64::from(u8::from(right_to_left));
    match paragraph.and_then(|paragraph| paragraph.alignment) {
        Some(TextAlign::Center) => 0.5,
        Some(TextAlign::Left) => 0.,
        Some(TextAlign::Right) => 1.,
        Some(TextAlign::End) => 1. - first,
        Some(TextAlign::Start | TextAlign::Justify) | None => first,
    }
}

fn with_breaks(story: &Story, map: &EditMap) -> Result<Story, &'static str> {
    let wraps = map.lines.windows(2).filter(|pair| (pair[0].row, pair[0].region) != (pair[1].row, pair[1].region)).map(|pair| pair[1].source_range.start);
    let mut wraps: Vec<usize> = wraps.chain((map.overset.len > 0).then_some(map.overset.start)).map(|at| at as usize).filter(|at| *at > 0 && !story.text[..*at].ends_with(['\n', '\u{2028}'])).collect();
    wraps.sort_unstable();
    wraps.dedup();
    wraps.into_iter().rev().try_fold(story.clone(), |story, at| story.replace_range(at, at, "\u{2028}", None, &[]))
}

impl Lines {
    fn of(now: &EditableTextItem, map: &EditMap) -> Option<Self> {
        let first = map.lines.first()?;
        let writing = now.story.writing.unwrap_or(WritingMode::HorizontalTb);
        let axis = usize::from(writing != WritingMode::HorizontalTb);
        if now.frame.kind == FrameKind::Path {
            let words = first.clusters.iter().rposition(|letter| !letter.is_whitespace).map_or(0, |last| last + 1);
            let length = first.clusters[..words].iter().map(|letter| letter.advance[0].hypot(letter.advance[1])).sum();
            let along = if axis == 1 { [first.tangent[1], -first.tangent[0]] } else { first.tangent };
            return Some(Self { place: moved(first.baseline_origin).compose(turned(along)), reach: [0., length], writing });
        }
        let reach = match now.frame.size.filter(|_| now.frame.kind == FrameKind::Box) {
            Some(size) => [0., size[axis]],
            None => {
                let starts = if now.frame.kind == FrameKind::Point { [0.; 2] } else { [f64::INFINITY, f64::NEG_INFINITY] };
                map.lines.iter().fold(starts, |[low, high], line| [low.min(line.baseline_origin[axis] + line.inline_start), high.max(line.baseline_origin[axis] + line.inline_end)])
            }
        };
        let mut origin = first.baseline_origin;
        origin[axis] = 0.;
        Some(Self { place: moved(origin), reach, writing })
    }
    fn along(&self, by: f64) -> Affine64 { self.place.compose(moved(if self.writing == WritingMode::HorizontalTb { [by, 0.] } else { [0., by] })) }
}

impl<R: CanvasRenderer> UiSession<R> {
    fn text_to_convert(&self, command: CommandId) -> Result<Item, Option<MessageId>> {
        let (layer, item) = self.selected_text().ok_or(Some(MessageId::COMMANDS_SELECT_A_TEXT))?;
        let document = self.engine.document();
        if document.is_locked(layer) { return Err(Some(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED)); }
        let object = document.scene().vector_layer(layer).ok_or(None)?;
        let text = object.text_item(item).ok_or(None)?;
        if text.is_unset() { return Err(None); }
        if command == CommandId::ConvertToPaths { return if object.text_is_curves(item) { Ok((layer, item)) } else { Err(Some(MessageId::TEXT_DRAWN_AS_PICTURES)) }; }
        let TextState::Editable { frame, .. } = text.state() else { return Err(Some(MessageId::TEXT_SHOWN_ONLY)) };
        match (command, frame.kind) {
            (CommandId::ConvertToPointText, FrameKind::Point) => Err(Some(MessageId::TEXT_ALREADY_POINT_TEXT)),
            (CommandId::ConvertToTextBox, FrameKind::Box) => Err(Some(MessageId::TEXT_ALREADY_TEXT_BOX)),
            _ if on_path(text) && text.steps.is_some() => Err(Some(MessageId::TEXT_RESET_SHAPE_FIRST)),
            _ => Ok((layer, item)),
        }
    }
    pub(super) fn text_convert_refusal(&self, command: CommandId) -> Result<(), Option<MessageId>> { self.text_to_convert(command).map(|_| ()) }

    pub(super) fn convert_text(&mut self, command: CommandId) -> Result<(), String> {
        self.settle_pending_text_edit()?;
        let (layer, item) = self.text_to_convert(command).map_err(|_| "This text cannot be converted")?;
        if command == CommandId::ConvertToPaths { self.text_to_paths((layer, item)); self.refresh_commands(); return Ok(()); }
        let now = self.editable_text_with_transforms(layer, item).ok_or("The words have no layout")?;
        let map = EditMap::from_result(&now.story, &now.result);
        let lines = Lines::of(&now, &map).ok_or("The words have no lines")?;
        let (lead, [from, to], on_a_path) = (lead(&now.story, &map.lines[0]), lines.reach, now.frame.kind == FrameKind::Path);
        let (story, frame, start) = if command == CommandId::ConvertToPointText {
            (if on_a_path { (*now.story).clone() } else { with_breaks(&now.story, &map)? }, Frame::point(), if now.frame.kind == FrameKind::Point { 0. } else { from + (to - from) * lead })
        } else {
            let free = if on_a_path { (self.path_window(&now.frame).ok_or("The path has no length")? - to).max(0.) } else { 0. };
            let long = to - from + free;
            ((*now.story).clone(), text_box(if lines.writing == WritingMode::HorizontalTb { [long, 1.] } else { [1., long] }), from - free * lead)
        };
        let change = TextChange { item, story: Arc::new(story), frame: Arc::new(frame), placement: now.placement.compose(lines.along(start)), first_baseline: Some([0.; 2]) };
        self.queue_text_edits(layer, vec![change], TextEditMode::Commit, true).map(|_| ())
    }

    fn text_to_paths(&mut self, at: Item) {
        let document = self.engine.document();
        self.typing.to_paths = document.scene().vector_layer(at.0).filter(|object| object.text_is_curves(at.1))
            .map(|object| TextToPaths { token: Arc::new(()), owner: document.owner, at, was: object.clone(), asked: false, made: None });
    }
    pub(super) fn take_paths_job(&mut self) -> Option<PathsJob> {
        let text = self.typing.to_paths.as_mut().filter(|text| !text.asked)?;
        text.asked = true;
        Some(PathsJob { token: text.token.clone(), item: text.at.1, object: text.was.clone() })
    }
    pub(super) fn paths_arrived(&mut self, PathsReply { token, made }: PathsReply) -> Result<bool, String> {
        let Some(text) = self.typing.to_paths.as_mut().filter(|text| Arc::ptr_eq(&text.token, &token)) else { return Ok(false) };
        text.made = Some(made);
        self.show_text_paths()
    }
    pub(super) fn show_text_paths(&mut self) -> Result<bool, String> {
        let made = self.typing.to_paths.as_ref().is_some_and(|text| text.made.is_some());
        if !made || self.trying() || self.typing.open() || self.document_idle_reason().is_some() { return Ok(false); }
        let Some(TextToPaths { owner, at: (layer, item), was, made: Some(made), .. }) = self.typing.to_paths.take() else { return Ok(false) };
        let document = self.engine.document();
        if document.owner != owner || document.is_locked(layer) { return Ok(false); }
        if !document.scene().vector_layer(layer).is_some_and(|now| now.same_root(&was)) { self.text_to_paths((layer, item)); return Ok(false); }
        let (object, paths) = made?;
        let picked = self.selected_text() == Some((layer, item));
        let edit = document.vector_object_edit(layer, object).map_err(error)?;
        self.layer_edit(edit)?;
        if picked {
            self.select_vector_items(layer, paths.into_iter().collect())?;
            self.object_tool(LayerCanvasTool::EditPoints)?;
        }
        self.refresh_document();
        self.refresh_commands();
        Ok(true)
    }
    pub(super) fn finish_text_paths(&mut self) -> Result<(), String> {
        let Some(text) = self.typing.to_paths.as_mut() else { return Ok(()) };
        if text.made.is_none() && text.was.text_letters(text.at.1) > LETTERS_AT_ONCE {
            self.typing.to_paths = None;
            self.raise_message_notice(MessageId::TEXT_PATHS_STOPPED);
            return Ok(());
        }
        if text.made.is_none() { text.made = Some(text.was.text_to_paths(text.at.1)); }
        self.show_text_paths().map(|_| ())
    }
}
