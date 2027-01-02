use super::*;
use super::text_typing::{Pictures, TextLayout, settled_placement};
use crate::font_replacements::{keeps_fonts, preload_fonts, replaced_fonts};
use layer_core::authored::{
    Affine64, Image, OccurrenceHandle,
    text::{BalloonRecipe, Frame as TextFrame, StepList, Story, TextResult, TextState},
    vector::{EncodedText, FillRule, ItemId, PathGeometry, PathItem, Record, Slot, TextUpdate, VectorObject},
};
use layer_text::{Outcome, Proposal};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextEditMode {
    Preview,
    Commit,
    Shape(CommandId),
}

#[derive(Clone)]
struct TextRecordSnapshot {
    story: Arc<Story>,
    frame: Arc<TextFrame>,
    result: Arc<TextResult>,
    media: Vec<Image>,
    placement: Affine64,
    steps: Option<Arc<StepList>>,
    encoded: EncodedText,
}

impl PartialEq for TextRecordSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.encoded == other.encoded && self.media == other.media && self.placement == other.placement && self.steps == other.steps
    }
}

impl TextRecordSnapshot {
    fn update(&self, id: ItemId) -> (TextUpdate, EncodedText) {
        let update = TextUpdate { id, story: Some(self.story.clone()), frame: Some(self.frame.clone()), result: self.result.clone(), media: Some(self.media.clone()), placement: Some(self.placement) };
        (update, self.encoded.clone())
    }
}

fn text_record_snapshot(object: &VectorObject, item: ItemId) -> Option<TextRecordSnapshot> {
    let Record::Text(text) = object.record(object.find(item)?)? else { return None };
    let TextState::Editable { story, frame, result } = text.state() else { return None };
    let slots = object.slots();
    let media = text
        .media
        .iter()
        .filter_map(|&slot| match slots.get(slot) {
            Some(Slot::Image(image)) => Some(image.clone()),
            _ => None,
        })
        .collect();
    Some(TextRecordSnapshot {
        story: story.clone(),
        frame: frame.clone(),
        result: result.clone()?,
        media,
        placement: text.placement,
        steps: text.steps.clone(),
        encoded: object.encoded_text(item)?,
    })
}

#[derive(PartialEq)]
pub(super) struct TextChange {
    pub(super) item: ItemId,
    pub(super) story: Arc<Story>,
    pub(super) frame: Arc<TextFrame>,
    pub(super) placement: Affine64,
    pub(super) first_baseline: Option<[f64; 2]>,
}

struct TextToLayOut {
    item: ItemId,
    story: Arc<Story>,
    frame: Arc<TextFrame>,
    area_sources: Option<Arc<layer_text::AreaSources>>,
    placement: Affine64,
    first_baseline: Option<[f64; 2]>,
    pictures: Pictures,
    recorded: Option<Arc<TextResult>>,
    unchanged: Option<Box<TextToLayOut>>,
}

#[derive(Default)]
pub(super) struct EditLayoutJob {
    token: Arc<()>,
    texts: Vec<TextToLayOut>,
    revision: u64,
    balloon_edit: Option<BalloonPendingEdit>,
    replaced: Vec<VectorObject>,
}

pub(super) struct EditLayoutReply {
    token: Arc<()>,
    revision: u64,
    balloon_edit: Option<BalloonPendingEdit>,
    outcome: EditLayoutOutcome,
}

struct ReadyText {
    item: ItemId,
    story: Arc<Story>,
    frame: Arc<TextFrame>,
    placement: Affine64,
    result: Arc<TextResult>,
    pictures: Pictures,
    encoded: EncodedText,
    unchanged: Option<Box<ReadyText>>,
}

impl ReadyText {
    fn update(&self) -> (TextUpdate, EncodedText) {
        let update = TextUpdate { id: self.item, story: Some(self.story.clone()), frame: Some(self.frame.clone()), result: self.result.clone(), media: Some(self.pictures.images()), placement: Some(self.placement) };
        (update, self.encoded.clone())
    }
}

enum EditLayoutOutcome {
    Ready(Vec<ReadyText>, bool),
    LacksFonts,
    NeedChoice,
    Cancelled,
    Failed,
}

#[cfg(test)]
impl EditLayoutReply {
    pub(super) fn lacks_fonts(&self) -> bool {
        matches!(self.outcome, EditLayoutOutcome::LacksFonts | EditLayoutOutcome::Ready(_, true))
    }
}

impl TextToLayOut {
    fn run(mut self, revision: u64, layout: &dyn TextLayout) -> Result<ReadyText, EditLayoutOutcome> {
        let unchanged = match self.unchanged.map(|words| words.run(revision, layout)) {
            Some(Err(EditLayoutOutcome::LacksFonts)) => return Err(EditLayoutOutcome::LacksFonts),
            words => words.and_then(Result::ok).map(Box::new),
        };
        let story = if self.recorded.is_some() { self.story.clone() } else { replaced_fonts(&self.story, layout.fonts()).ok_or(EditLayoutOutcome::LacksFonts)? };
        let proposal = match super::text_balloon::compose_with_area(
            layout,
            &story,
            &mut self.frame,
            self.area_sources.as_ref(),
            self.placement,
            revision,
            false,
        ) {
            Outcome::Ready(proposal) => *proposal,
            Outcome::NeedAssets(_) => return Err(EditLayoutOutcome::LacksFonts),
            Outcome::NeedChoice(_) => return Err(EditLayoutOutcome::NeedChoice),
            Outcome::Cancelled => return Err(EditLayoutOutcome::Cancelled),
            Outcome::Failed(_) => return Err(EditLayoutOutcome::Failed),
        };
        let Proposal { result, auto_block, edit_map, media } = proposal;
        if self.recorded.is_some_and(|recorded| !keeps_fonts(&recorded, &result)) { return Err(EditLayoutOutcome::NeedChoice); }
        let placement = settled_placement(self.placement, self.first_baseline, auto_block.as_ref(), &edit_map);
        let frame = auto_block.map_or(self.frame.clone(), |grown| Arc::new(TextFrame { size: Some(grown.new_size), ..(*self.frame).clone() }));
        let pictures = self.pictures.next(media).map_err(|_| EditLayoutOutcome::Failed)?;
        let encoded = EncodedText::new(&story, &frame, &result).map_err(|_| EditLayoutOutcome::Failed)?;
        let result = encoded.result().ok_or(EditLayoutOutcome::Failed)?;
        Ok(ReadyText { item: self.item, story, frame, placement, result, pictures, encoded, unchanged })
    }
}

impl EditLayoutJob {
    pub(super) fn stopped(&self) -> EditLayoutReply { EditLayoutReply { token: self.token.clone(), revision: self.revision, balloon_edit: None, outcome: EditLayoutOutcome::Failed } }
    pub(super) fn run(self, layout: &dyn TextLayout) -> EditLayoutReply {
        let Self { token, texts, revision, balloon_edit, replaced } = self;
        let moved = matches!(balloon_edit, Some(BalloonPendingEdit::Moved(_)));
        drop(replaced);
        let (mut ready, mut refused, mut lacks_fonts) = (Vec::with_capacity(texts.len()), None, false);
        for text in texts {
            match text.run(revision, layout) {
                Ok(text) => ready.push(text),
                Err(EditLayoutOutcome::LacksFonts) if balloon_edit.is_some() => lacks_fonts |= !moved,
                Err(_) if balloon_edit.is_some() => (),
                Err(EditLayoutOutcome::LacksFonts) => return EditLayoutReply { token, revision, balloon_edit, outcome: EditLayoutOutcome::LacksFonts },
                Err(outcome) => refused = refused.or(Some(outcome)),
            }
        }
        let outcome = if balloon_edit.is_some() {
            EditLayoutOutcome::Ready(ready, lacks_fonts)
        } else {
            refused.filter(|_| ready.is_empty()).unwrap_or(EditLayoutOutcome::Ready(ready, false))
        };
        EditLayoutReply { token, revision, balloon_edit, outcome }
    }
}

struct PendingText {
    change: TextChange,
    base: TextRecordSnapshot,
    shown_preview: Option<TextRecordSnapshot>,
    pictures: Pictures,
    ready_result: Option<TextRecordSnapshot>,
    shaped_picture: bool,
    unchanged: Option<Box<ReadyText>>,
}

impl PendingText {
    fn expected_current(&self) -> &TextRecordSnapshot {
        self.shown_preview.as_ref().unwrap_or(&self.base)
    }

    fn to_lay_out(&self, area_sources: Option<Arc<layer_text::AreaSources>>, keeps_fonts: bool) -> TextToLayOut {
        let Self { change, base, pictures, shaped_picture, unchanged, .. } = self;
        let first = (*shaped_picture && unchanged.is_none()).then(|| Box::new(TextToLayOut {
            item: change.item,
            story: base.story.clone(),
            frame: base.frame.clone(),
            area_sources: None,
            placement: base.placement,
            first_baseline: None,
            pictures: Pictures::default(),
            recorded: None,
            unchanged: None,
        }));
        TextToLayOut {
            item: change.item,
            story: change.story.clone(),
            frame: change.frame.clone(),
            area_sources,
            placement: change.placement,
            first_baseline: change.first_baseline,
            pictures: pictures.clone(),
            recorded: keeps_fonts.then(|| base.result.clone()),
            unchanged: first,
        }
    }
}

fn written<'a>(object: &VectorObject, changes: impl Iterator<Item = (&'a PendingText, (TextUpdate, EncodedText))>, links: Option<&[ItemId]>, paths: &[PathItem]) -> Result<VectorObject, &'static str> {
    let object = object.replace_paths(paths)?;
    let (mut lines, mut updates) = (Vec::new(), Vec::new());
    for (text, update) in changes {
        lines.extend(text.unchanged.as_ref().filter(|_| text.shown_preview.is_none()).map(|words| words.update()));
        updates.push(update);
    }
    if lines.is_empty() { return object.replace_texts(&updates, links); }
    object.replace_texts(&lines, None)?.replace_texts(&updates, links)
}

#[derive(Clone, PartialEq)]
pub(super) enum BalloonPendingEdit {
    Recipe(ItemId, BalloonRecipe),
    Clip(ItemId, Option<(PathGeometry, FillRule)>),
    Moved(VectorObject),
}

fn apply_balloon_pending_edit(base: &VectorObject, edit: BalloonPendingEdit, texts: &[PendingText], ready: impl Fn(&PendingText) -> Option<(TextUpdate, EncodedText)>) -> Result<VectorObject, &'static str> {
    let updates = || texts.iter().map(|text| {
        let sized = text.change.frame.fit.is_none() && text.base.frame.fit.is_some();
        ready(text).map_or_else(|| TextUpdate {
            id: text.change.item,
            story: None,
            frame: sized.then(|| text.change.frame.clone()),
            result: if sized { Arc::new(TextResult { fit: 1., ..(*text.base.result).clone() }) } else { text.base.result.clone() },
            media: None,
            placement: None,
        }, |(update, _)| update)
    }).collect::<Vec<_>>();
    match edit {
        BalloonPendingEdit::Recipe(pid, recipe) => base.edit_balloon(pid, recipe, &updates()),
        BalloonPendingEdit::Clip(pid, clip) => base.set_balloon_clip(pid, clip, &updates()),
        BalloonPendingEdit::Moved(moved) => {
            let ready: Vec<_> = texts.iter().filter_map(ready).collect();
            if ready.is_empty() { Ok(moved) } else { moved.replace_texts(&ready, None) }
        }
    }
}

struct PendingTextEdit {
    token: Arc<()>,
    layer: OccurrenceHandle,
    texts: Vec<PendingText>,
    revision: u64,
    asked: u64,
    shown: u64,
    previewed: u64,
    mode: TextEditMode,
    refresh_tools: bool,
    balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
    links_override: Option<Box<[ItemId]>>,
    paths: Arc<[PathItem]>,
    base_paths: Vec<PathItem>,
    before_preview: Option<VectorObject>,
    known_current: Option<VectorObject>,
    written: Option<VectorObject>,
}

impl PendingTextEdit {
    fn knows(&self, current: &VectorObject) -> bool { self.known_current.as_ref().is_some_and(|known| known.same_root(current)) }

    fn moved(&self) -> Option<&VectorObject> {
        match &self.balloon_edit { Some((BalloonPendingEdit::Moved(moved), _)) => Some(moved), _ => None }
    }

    fn shows_preview(&self) -> bool { self.texts.iter().any(|text| text.shown_preview.is_some()) }

    fn restyles(&self, paths: &[PathItem]) -> bool { self.paths.iter().map(|path| path.id).eq(paths.iter().map(|path| path.id)) }

    fn is_for(&self, layer: OccurrenceHandle, items: impl IntoIterator<Item = ItemId>) -> bool {
        self.layer == layer && self.texts.iter().map(|text| text.change.item).eq(items)
    }

    fn has_change(&self) -> bool {
        if self.links_override.is_some() || !self.paths.is_empty() { return true; }
        let balloon_changed = self.balloon_edit.as_ref().is_some_and(|(kind, base_obj)| match kind {
            BalloonPendingEdit::Recipe(pid, recipe) => base_obj.path_item(*pid).and_then(|p| p.balloon.as_deref()) != Some(recipe),
            BalloonPendingEdit::Clip(pid, clip) => base_obj.path_item(*pid).is_some_and(|p| p.clip.as_deref() != clip.as_ref()),
            BalloonPendingEdit::Moved(moved) => !moved.same_root(base_obj),
        });
        balloon_changed || self.texts.iter().any(|text| {
            text.change.story != text.base.story
                || text.change.frame != text.base.frame
                || text.change.placement != text.base.placement
        })
    }
}

#[derive(Default)]
pub(super) struct TextEditQueue {
    pending: Option<PendingTextEdit>,
    preloaded: Vec<Arc<Story>>,
    replaced: Vec<VectorObject>,
}

impl TextEditQueue {
    pub(super) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn is_preview(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.mode == TextEditMode::Preview)
    }

    pub(super) fn has_pending_move(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.moved().is_some())
    }

    pub(super) fn layer_before_preview(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        let pending = self.pending.as_ref().filter(|pending| pending.mode == TextEditMode::Preview)?;
        let before = pending.balloon_edit.as_ref().map(|(_, before)| before).or(pending.before_preview.as_ref())?;
        Some((pending.layer, before.clone()))
    }

    pub(super) fn has_pending_commit(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.mode == TextEditMode::Commit && p.has_change())
    }

    pub(super) fn pending_balloon_base(&self, layer: OccurrenceHandle) -> Option<&VectorObject> {
        self.pending.as_ref().filter(|p| p.layer == layer && p.mode == TextEditMode::Preview)
            .and_then(|p| p.balloon_edit.as_ref().map(|(_, base)| base))
    }

    pub(super) fn pending_balloon_recipe(&self, layer: OccurrenceHandle, path_id: ItemId) -> Option<&BalloonRecipe> {
        self.pending.as_ref().filter(|p| p.layer == layer).and_then(|p| match p.balloon_edit.as_ref() {
            Some((BalloonPendingEdit::Recipe(pid, recipe), _)) if *pid == path_id => Some(recipe),
            _ => None,
        })
    }

    pub(super) fn pending_for(&self, layer: OccurrenceHandle, item: ItemId) -> Option<(&Arc<Story>, &Arc<TextFrame>, Affine64)> {
        let p = self.pending.as_ref().filter(|p| p.layer == layer)?;
        p.texts.iter().map(|text| &text.change).find(|change| change.item == item).map(|change| (&change.story, &change.frame, change.placement))
    }

    pub(super) fn fonts_arrived(&mut self) {
        self.preloaded.clear();
        if let Some(p) = self.pending.as_mut().filter(|p| p.shown != p.revision) { p.asked = 0; }
    }
}

pub(super) fn command_settles_pending_text_edit(command: CommandId) -> bool {
    use super::shortcuts::ShortcutSection as S;
    if matches!(
        command,
        CommandId::Undo
            | CommandId::Hand
            | CommandId::Zoom
            | CommandId::RotateView
    ) {
        return false;
    }
    matches!(
        super::shortcuts::command_section(command),
        S::File | S::Edit | S::Select | S::Transform | S::Layer | S::Tools | S::Painting
    )
}

fn effect_is_for_text(action: &EffectAction) -> bool {
    match action {
        EffectAction::Set { key, .. }
        | EffectAction::Reset { key, .. }
        | EffectAction::Number { key, .. }
        | EffectAction::UseCurrentColor { key, .. } => {
            super::text_letter_properties::is_text_property(key) && !super::text_properties::is_text_outline_property(key)
        }
        EffectAction::Gesture { action, .. } => effect_is_for_text(action),
        _ => false,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn action_settles_pending_text_edit(&self, action: &UiAction) -> bool {
        if !self.text_edits.has_pending() {
            return false;
        }
        match action {
            UiAction::Invoke { command } => command_settles_pending_text_edit(*command),
            UiAction::Effect { action } => !effect_is_for_text(action),
            UiAction::PropertyColorValue { target, .. } => {
                !super::text_letter_properties::is_text_property(&target.key) || super::text_properties::is_text_outline_property(&target.key)
            }
            UiAction::Color { .. }
            | UiAction::SetColor { .. }
            | UiAction::ColorContact { .. } => !self.recolors_texts(),
            UiAction::Balloon { action } => !matches!(action, super::text_balloon::BalloonAction::SetShape { .. } | super::text_balloon::BalloonAction::SetOutline { .. }),
            UiAction::Layer { .. }
            | UiAction::SelectLayer { .. }
            | UiAction::SetLayerVisibility { .. }
            | UiAction::SetLayerOpacity { .. }
            | UiAction::FileDrop { .. }
            | UiAction::Selection { .. }
            | UiAction::CanvasSize { .. }
            | UiAction::ImageSize { .. }
            | UiAction::SimplifyPaths { .. }
            | UiAction::FrequencySeparation { .. }
            | UiAction::Tonal { .. }
            | UiAction::ChooseSnappedShape { .. }
            | UiAction::GradientColorValue { .. }
            | UiAction::SetToolSetting { .. }
            | UiAction::ToolSettingContact { .. }
            | UiAction::StepToolSetting { .. }
            | UiAction::ResetToolSetting { .. } => true,
            _ => false,
        }
    }

    pub(super) fn preload_text_fonts(&mut self, layer: OccurrenceHandle, items: &[ItemId]) {
        if self.text_edits.pending.as_ref().is_some_and(|p| p.is_for(layer, items.iter().copied())) {
            return;
        }
        let Some(layout) = self.text_layout_ref().cloned() else { return };
        let stories: Vec<_> = items.iter().filter_map(|item| Some(self.editable_text_with_transforms(layer, *item)?.story)).collect();
        let known: std::collections::HashSet<_> = self.text_edits.preloaded.iter().map(Arc::as_ptr).collect();
        preload_fonts(stories.iter().filter(|story| !known.contains(&Arc::as_ptr(story))).map(|story| &**story), layout.fonts());
        self.text_edits.preloaded = stories;
    }

    fn pending_target_matches(&self, p: &PendingTextEdit) -> Option<VectorObject> {
        let doc = self.engine.document();
        if doc.is_locked(p.layer) {
            return None;
        }
        let current = doc.scene().vector_layer(p.layer)?;
        let expected = p.knows(current) || p.texts.iter().all(|text| text_record_snapshot(current, text.change.item).as_ref() == Some(text.expected_current()));
        expected.then(|| current.clone())
    }

    pub(super) fn prune_stale_pending_text_edit(&mut self) {
        let stale = self.text_edits.pending.as_ref().is_some_and(|p| self.pending_target_matches(p).is_none());
        if stale {
            self.text_edits.pending = None;
        }
    }

    fn take_back_preview_for(&mut self, p: &mut PendingTextEdit) {
        if let Some((_, base_obj)) = &p.balloon_edit {
            if self.engine.document().scene().vector_layer(p.layer).is_some_and(|live| !live.same_root(base_obj))
                && let Ok(edit) = self.engine.document().vector_object_edit(p.layer, base_obj.clone())
            {
                let _ = self.engine.preview_edit(edit);
            }
            for text in &mut p.texts {
                text.shown_preview = None;
                text.ready_result = None;
            }
            p.shown = 0;
            p.previewed = 0;
            p.known_current = None;
            return;
        }
        if !p.shows_preview() { return; }
        p.shown = 0;
        p.previewed = 0;
        self.text_edits.replaced.extend(p.written.take());
        let Some(current) = self.engine.document().scene().vector_layer(p.layer).cloned() else { return };
        let saved = p.before_preview.take().filter(|_| p.knows(&current));
        let (mut words, mut steps) = (Vec::new(), Vec::new());
        for PendingText { change: TextChange { item, .. }, base, shown_preview, ready_result, .. } in &mut p.texts {
            let Some(shown) = shown_preview.take() else { continue };
            *ready_result = None;
            if saved.is_some() || text_record_snapshot(&current, *item).as_ref() != Some(&shown) { continue; }
            words.push(base.update(*item));
            steps.push((*item, base.steps.clone()));
        }
        let before = saved.map_or_else(|| current.replace_texts(&words, None).and_then(|before| before.set_items_steps(steps)).and_then(|before| before.replace_paths(&p.base_paths)), Ok);
        if let Ok(edit) = before.map_err(str::to_string).and_then(|before| self.engine.document().vector_object_edit(p.layer, before).map_err(error)) { let _ = self.engine.preview_edit(edit); }
        self.text_edits.replaced.push(current);
    }

    fn take_back_pending_text_preview(&mut self) {
        let Some(mut p) = self.text_edits.pending.take() else { return };
        self.take_back_preview_for(&mut p);
        self.text_edits.pending = Some(p);
    }

    pub(super) fn queue_text_edit(
        &mut self,
        (layer, item): (OccurrenceHandle, ItemId),
        story: Story,
        frame: Arc<TextFrame>,
        placement: Affine64,
        mode: TextEditMode,
        refresh_tools: bool,
    ) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, vec![TextChange { item, story: Arc::new(story), frame, placement, first_baseline: None }], mode, refresh_tools, None, None, Arc::default())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_text_edit_with_links(
        &mut self,
        (layer, item): (OccurrenceHandle, ItemId),
        story: Story,
        frame: Arc<TextFrame>,
        placement: Affine64,
        mode: TextEditMode,
        refresh_tools: bool,
        links: Box<[ItemId]>,
    ) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, vec![TextChange { item, story: Arc::new(story), frame, placement, first_baseline: None }], mode, refresh_tools, None, Some(links), Arc::default())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_text_edits_with_balloon(
        &mut self,
        layer: OccurrenceHandle,
        changes: Vec<TextChange>,
        mode: TextEditMode,
        refresh_tools: bool,
        balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
    ) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, changes, mode, refresh_tools, balloon_edit, None, Arc::default())
    }

    pub(super) fn show_moved_object(&mut self, layer: OccurrenceHandle, original: VectorObject, moved: VectorObject, mode: TextEditMode) -> Result<(), String> {
        let changes: Vec<_> = moved.texts_to_lay_out(&original).into_iter().filter_map(|item| {
            let text = moved.text_item(item)?;
            let TextState::Editable { story, frame, .. } = text.state() else { return None };
            Some(TextChange { item, story: story.clone(), frame: frame.clone(), placement: text.placement, first_baseline: None })
        }).collect();
        if !self.text_edits.has_pending_move() {
            let edit = self.engine.document().vector_object_edit(layer, moved.clone()).map_err(error)?;
            if changes.is_empty() || self.text_layout_ref().is_none() { return self.layer_edit(edit); }
            self.engine.preview_edit(edit).map_err(error)?;
        }
        self.queue_text_edits_inner(layer, changes, mode, mode == TextEditMode::Commit, Some((BalloonPendingEdit::Moved(moved), original)), None, Arc::default()).map(|_| ())
    }

    pub(super) fn queue_text_edits(&mut self, layer: OccurrenceHandle, changes: Vec<TextChange>, mode: TextEditMode, refresh_tools: bool) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, changes, mode, refresh_tools, None, None, Arc::default())
    }

    pub(super) fn queue_text_edits_with_paths(&mut self, layer: OccurrenceHandle, changes: Vec<TextChange>, paths: Arc<[PathItem]>, mode: TextEditMode) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, changes, mode, false, None, None, paths)
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_text_edits_inner(
        &mut self,
        layer: OccurrenceHandle,
        mut changes: Vec<TextChange>,
        mode: TextEditMode,
        refresh_tools: bool,
        balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
        links_override: Option<Box<[ItemId]>>,
        paths: Arc<[PathItem]>,
    ) -> Result<bool, String> {
        let same_target = |p: &PendingTextEdit| !matches!(p.mode, TextEditMode::Shape(_)) && p.restyles(&paths) && p.is_for(layer, changes.iter().map(|change| change.item));
        if self.text_edits.pending.as_ref().is_some_and(same_target) {
            if self.text_edits.pending.as_ref().is_some_and(|p| p.mode == TextEditMode::Commit && p.shown == p.revision) {
                let _ = self.commit_ready_pending_text_edit()?;
            }
        } else if self.text_edits.pending.is_some() {
            self.settle_pending_text_edit()?;
            if self.text_edits.pending.is_some() {
                self.cancel_pending_text_edit();
            }
        }

        if let Some(p) = self.text_edits.pending.as_mut() {
            let balloon_changed = match (&p.balloon_edit, &balloon_edit) {
                (Some((a, _)), Some((b, _))) => a != b,
                (None, None) => false,
                _ => true,
            };
            let links_changed = p.links_override != links_override;
            p.refresh_tools |= refresh_tools;
            for (text, change) in p.texts.iter().zip(&mut changes) { change.first_baseline = change.first_baseline.or(text.change.first_baseline); }
            if p.texts.iter().map(|text| &text.change).eq(&changes) && !balloon_changed && !links_changed && p.paths == paths {
                if mode == TextEditMode::Commit {
                    p.mode = TextEditMode::Commit;
                    return self.commit_ready_pending_text_edit();
                }
                return Ok(false);
            }
            for (text, change) in p.texts.iter_mut().zip(changes) {
                text.change = change;
                text.ready_result = None;
            }
            p.links_override = links_override;
            p.paths = paths;
            if let Some((kind, base_obj)) = balloon_edit {
                let orig_base = p.balloon_edit.as_ref().map(|(_, b)| b.clone()).unwrap_or(base_obj);
                p.balloon_edit = Some((kind, orig_base));
            }
            p.revision += 1;
            p.mode = mode;
        } else {
            let current = self.engine.document().scene().vector_layer(layer);
            let Some(base_obj) = balloon_edit.as_ref().map(|(_, obj)| obj).or(current) else { return Ok(false) };
            let texts: Vec<_> = changes.into_iter().filter_map(|change| Some(PendingText {
                base: text_record_snapshot(base_obj, change.item)?,
                shaped_picture: base_obj.text_item(change.item).is_some_and(|text| text.maps_under_picture().is_some()),
                shown_preview: None,
                change,
                pictures: Pictures::default(),
                ready_result: None,
                unchanged: None,
            })).collect();
            if texts.is_empty() { return Ok(false); }
            let noop = !matches!(mode, TextEditMode::Shape(_))
                && balloon_edit.is_none()
                && links_override.is_none()
                && paths.is_empty()
                && texts.iter().all(|text| {
                    text.change.story == text.base.story
                        && text.change.frame == text.base.frame
                        && text.change.placement == text.base.placement
                        && text.base.result.playback.stamp.mode == layer_core::authored::text::ResultMode::Native
                });
            if noop { return Ok(false); }
            let base_paths = base_obj.selected(&paths.iter().map(|path| path.id).collect());
            let known_current = current.cloned();
            self.text_edits.pending = Some(PendingTextEdit {
                token: Arc::new(()),
                layer,
                texts,
                revision: 1,
                asked: 0,
                shown: 0,
                previewed: 0,
                mode,
                refresh_tools,
                balloon_edit,
                links_override,
                paths,
                base_paths,
                before_preview: None,
                known_current,
                written: None,
            });
        }
        if mode != TextEditMode::Preview {
            self.layer_interaction.changed = true;
            self.refresh_document();
            self.refresh_commands();
        } else {
            self.quiet_refresh_owed = true;
        }
        Ok(true)
    }

    pub(super) fn commit_pending_text_edit(&mut self) -> Result<bool, String> {
        let Some(p) = self.text_edits.pending.as_mut() else { return Ok(false) };
        p.mode = TextEditMode::Commit;
        self.commit_ready_pending_text_edit()
    }

    fn commit_ready_pending_text_edit(&mut self) -> Result<bool, String> {
        let ready = self.text_edits.pending.as_ref().is_some_and(|p| {
            p.mode == TextEditMode::Commit && p.shown == p.revision
        });
        if !ready {
            self.refresh_commands();
            return Ok(false);
        }
        let Some(p) = self.text_edits.pending.take() else { return Ok(false) };
        let committed = self.write_ready_text_edit(p).unwrap_or_else(|refusal| { self.notify_refused_text_edit(&refusal); false });
        self.layer_interaction.changed = true;
        self.refresh_document();
        self.refresh_commands();
        Ok(committed)
    }

    fn notify_refused_text_edit(&mut self, refusal: &str) {
        self.raise_message_notice(super::notices::refusal_message(refusal).unwrap_or(MessageId::COMMON_ACTION_FAILED));
    }

    fn write_ready_text_edit(&mut self, mut p: PendingTextEdit) -> Result<bool, String> {
        if let Some((kind, base_obj)) = p.balloon_edit.take() {
            if self.engine.document().scene().vector_layer(p.layer).is_some_and(|live| !live.same_root(&base_obj))
                && let Ok(restore) = self.engine.document().vector_object_edit(p.layer, base_obj.clone())
            {
                let _ = self.engine.preview_edit(restore);
            }
            let ready = |text: &PendingText| text.ready_result.as_ref().map(|r| r.update(text.change.item));
            let updated = apply_balloon_pending_edit(&base_obj, kind, &p.texts, ready)?;
            return self.commit_vector_object(p.layer, &base_obj, updated);
        }
        let Some(current) = self.pending_target_matches(&p) else { return Ok(false) };
        let has_links = p.links_override.is_some();
        let ready: Vec<_> = p.texts.iter_mut().map(|text| text.ready_result.take().filter(|next| *next != text.base || has_links)).collect();
        let prepared = p.written.take_if(|_| ready.iter().any(Option::is_some)).filter(|_| p.knows(&current));
        let base_current = if p.shows_preview() {
            self.take_back_preview_for(&mut p);
            let Some(restored) = self.engine.document().scene().vector_layer(p.layer).cloned() else {
                return Ok(false);
            };
            restored
        } else {
            current
        };
        let changes = p.texts.iter().zip(ready).filter_map(|(text, next)| Some((text, next?.update(text.change.item))));
        let updated = prepared.map_or_else(|| written(&base_current, changes, p.links_override.as_deref(), &p.paths), Ok)?;
        self.commit_vector_object(p.layer, &base_current, updated)
    }

    fn commit_vector_object(&mut self, layer: OccurrenceHandle, before: &VectorObject, updated: VectorObject) -> Result<bool, String> {
        if updated == *before { return Ok(false); }
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)?;
        Ok(true)
    }

    pub(super) fn cancel_pending_text_edit(&mut self) -> bool {
        let Some(mut p) = self.text_edits.pending.take() else { return false };
        self.take_back_preview_for(&mut p);
        self.layer_interaction.changed = true;
        self.refresh_document();
        self.refresh_commands();
        true
    }

    pub(super) fn undo_pending_text_edit(&mut self) -> bool {
        let Some(mode) = self.text_edits.pending.as_ref().map(|p| p.mode) else {
            return false;
        };
        self.cancel_pending_text_edit();
        mode != TextEditMode::Preview || self.tries_fonts()
    }

    pub(super) fn settle_pending_text_edit(&mut self) -> Result<(), String> {
        let Some(mode) = self.text_edits.pending.as_ref().map(|p| p.mode) else {
            return Ok(());
        };
        if matches!(mode, TextEditMode::Shape(_)) || mode == TextEditMode::Preview && !self.tries_fonts() {
            self.cancel_pending_text_edit();
            return Ok(());
        }
        if self.commit_pending_text_edit()? {
            return Ok(());
        }
        if let Some(p) = self.text_edits.pending.as_mut() {
            p.asked = 0;
        }
        while let Some(layout) = self.text_layout_ref().cloned()
            && let Some(job) = self.wanted_edit_layout()
        {
            let change = self.finish_edit_layout(job.run(&*layout))?;
            self.defer_publication(change);
        }
        if self.text_edits.pending.is_some() {
            self.prune_stale_pending_text_edit();
            self.take_back_pending_text_preview();
        }
        Ok(())
    }

    pub(super) fn take_edit_layout_job(&mut self) -> Option<EditLayoutJob> {
        let wanted = self.wanted_edit_layout();
        let replaced = std::mem::take(&mut self.text_edits.replaced);
        if replaced.is_empty() { return wanted; }
        Some(EditLayoutJob { replaced, ..wanted.unwrap_or_default() })
    }

    fn wanted_edit_layout(&mut self) -> Option<EditLayoutJob> {
        let areas: Vec<_> = {
            let p = self.text_edits.pending.as_ref()?;
            if p.asked >= p.revision { return None; }
            let obj = p.moved().or_else(|| p.balloon_edit.as_ref().map(|(_, b)| b)).or_else(|| self.engine.document().scene().vector_layer(p.layer));
            p.texts.iter().map(|pt| {
                obj.and_then(|object| {
                    let text = object.text_item(pt.change.item)?;
                    let links = p.links_override.as_deref().unwrap_or(&text.links);
                    let ov = p.balloon_edit.as_ref().map(|(kind, _)| kind);
                    super::text_balloon::area_sources_for(object, pt.change.item, &pt.change.frame, pt.change.placement, links, ov)
                })
            }).collect()
        };
        let p = self.text_edits.pending.as_mut()?;
        p.asked = p.revision;
        let reshapes = p.balloon_edit.is_some();
        Some(EditLayoutJob {
            token: p.token.clone(),
            texts: p.texts.iter().zip(areas).map(|(pt, area)| pt.to_lay_out(area, reshapes)).collect(),
            revision: p.revision,
            balloon_edit: p.balloon_edit.as_ref().map(|(kind, _)| kind.clone()),
            replaced: Vec::new(),
        })
    }

    pub(super) fn finish_edit_layout(&mut self, reply: EditLayoutReply) -> Result<UiChange, String> {
        self.show_edit_layout(reply).or_else(|refusal| {
            self.cancel_pending_text_edit();
            self.notify_refused_text_edit(&refusal);
            Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR, true))
        })
    }

    fn show_edit_layout(&mut self, reply: EditLayoutReply) -> Result<UiChange, String> {
        let lacks_fonts = matches!(reply.outcome, EditLayoutOutcome::Ready(_, true));
        let wanted = self.text_edits.pending.as_ref().is_some_and(|p| {
            Arc::ptr_eq(&p.token, &reply.token)
                && reply.revision > p.shown
                && (!lacks_fonts || reply.revision > p.previewed)
        });
        if !wanted {
            return Ok(UiChange::default());
        }
        match reply.outcome {
            EditLayoutOutcome::Ready(mut ready, lacks_fonts) => {
                let some_refused = self.text_edits.pending.as_ref().is_some_and(|p| p.balloon_edit.is_none() && ready.len() < p.texts.len() && self.pending_target_matches(p).is_some());
                if some_refused { self.take_back_pending_text_preview(); }
                let (layer, refresh_tools, current, balloon_edit, links_override, paths) = {
                    let p = self.text_edits.pending.as_mut().unwrap();
                    let mut words = ready.iter_mut().filter_map(|next| next.unchanged.take()).peekable();
                    for text in &mut p.texts {
                        if let Some(words) = words.next_if(|words| words.item == text.change.item) { text.unchanged = Some(words); }
                    }
                    let p = self.text_edits.pending.as_ref().unwrap();
                    if let Some((kind, base_obj)) = &p.balloon_edit {
                        (p.layer, p.refresh_tools, base_obj.clone(), reply.balloon_edit.or_else(|| Some(kind.clone())), None, Arc::default())
                    } else {
                        let Some(current) = self.pending_target_matches(p) else {
                            self.text_edits.pending = None;
                            self.layer_interaction.changed = true;
                            self.refresh_document();
                            self.refresh_commands();
                            return Ok(UiChange::default());
                        };
                        (p.layer, p.refresh_tools, current, None, p.links_override.clone(), p.paths.clone())
                    }
                };
                let updated = if let Some(kind) = balloon_edit {
                    let texts = self.text_edits.pending.as_ref().map_or(&[][..], |p| &p.texts);
                    apply_balloon_pending_edit(&current, kind, texts, |text| ready.iter().find(|next| next.item == text.change.item).map(ReadyText::update))
                } else {
                    let mut ready = ready.iter().peekable();
                    let texts = self.text_edits.pending.iter().flat_map(|p| &p.texts);
                    written(&current, texts.filter_map(|text| Some((text, ready.next_if(|next| next.item == text.change.item)?.update()))), links_override.as_deref(), &paths)
                }?;
                if let Some(PendingTextEdit { mode: TextEditMode::Shape(command), texts, .. }) = self.text_edits.pending.take_if(|p| matches!(p.mode, TextEditMode::Shape(_))) {
                    self.start_text_shape(command, layer, texts[0].change.item, updated)?;
                    return Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR | regions::BRUSH, true));
                }
                let same_as_shown = self.engine.document().scene().vector_layer(layer).is_some_and(|live| *live == updated);
                let commit_now = {
                    let p = self.text_edits.pending.as_mut().unwrap();
                    p.previewed = p.previewed.max(reply.revision);
                    if !lacks_fonts { p.shown = reply.revision; }
                    self.text_edits.replaced.extend(p.written.replace(updated.clone()));
                    let mut ready = ready.into_iter().peekable();
                    for text in &mut p.texts {
                        text.ready_result = None;
                        let Some(next) = ready.next_if(|next| next.item == text.change.item) else { continue };
                        text.pictures = next.pictures;
                        text.ready_result = text_record_snapshot(&updated, next.item);
                    }
                    !lacks_fonts && p.mode == TextEditMode::Commit && p.revision == reply.revision
                };
                if commit_now {
                    let _ = self.commit_ready_pending_text_edit()?;
                    let mut flags = regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR | self.flush_quiet_refresh();
                    if refresh_tools { flags |= regions::BRUSH; }
                    return Ok(self.changed(flags, true));
                }
                if !same_as_shown {
                    let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                    self.engine.preview_edit(edit).map_err(error)?;
                    if let Some(p) = &mut self.text_edits.pending {
                        if p.shows_preview() {
                            p.before_preview = p.before_preview.take().filter(|_| p.knows(&current));
                            self.text_edits.replaced.push(current);
                        } else { p.before_preview = Some(current); }
                        p.known_current = self.engine.document().scene().vector_layer(layer).cloned();
                        for text in &mut p.texts {
                            if text.ready_result.is_some() { text.shown_preview.clone_from(&text.ready_result); }
                        }
                    }
                }
                if self.text_edits.is_preview() && !self.tries_fonts() {
                    self.quiet_refresh_owed = true;
                    return Ok(UiChange {
                        revision: self.state.revision,
                        canvas_wake: !same_as_shown,
                        presentation_wake: true,
                        ..Default::default()
                    });
                }
                let flushed = self.flush_quiet_refresh();
                if flushed != 0 {
                    let mut flags = flushed;
                    if refresh_tools { flags |= regions::BRUSH; }
                    return Ok(self.changed(flags, true));
                }
                self.layer_interaction.changed = true;
                if !refresh_tools
                    && !self.state.layers.is_empty()
                    && !self.selection_masks.quick()
                    && self.brush_settings.is_none()
                    && self.state.document_file.modified == self.live_save_status().unsaved()
                {
                    self.bump_layer_preview_revision(layer);
                    if self.text_properties() != self.typing.shown_properties {
                        self.refresh_layer_properties();
                    }
                    return Ok(self.changed(regions::DOCUMENT | regions::CANVAS_BAR, true));
                }
                self.refresh_document();
                self.refresh_commands();
                let mut flags = regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR;
                if refresh_tools { flags |= regions::BRUSH; }
                Ok(self.changed(flags, true))
            }
            EditLayoutOutcome::LacksFonts | EditLayoutOutcome::NeedChoice | EditLayoutOutcome::Cancelled => Ok(UiChange::default()),
            EditLayoutOutcome::Failed if self.text_edits.pending.as_ref().is_some_and(|p| reply.revision < p.revision) => Ok(UiChange::default()),
            EditLayoutOutcome::Failed => {
                self.cancel_pending_text_edit();
                let flushed = self.flush_quiet_refresh();
                Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR | flushed, true))
            }
        }
    }
}
