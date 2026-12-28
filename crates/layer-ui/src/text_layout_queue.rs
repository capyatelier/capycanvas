use super::*;
use super::text_typing::{Pictures, TextLayout, settled_placement};
use crate::font_replacements::{preload_fonts, replaced_fonts};
use layer_core::authored::{
    Affine64, Image, OccurrenceHandle,
    text::{BalloonRecipe, FitMode, Frame as TextFrame, StepList, Story, TextState},
    vector::{FillRule, ItemId, PathGeometry, Record, Slot, TextUpdate, VectorObject},
};
use layer_text::{Outcome, Proposal};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextEditMode {
    Preview,
    Commit,
    Shape(CommandId),
}

#[derive(Clone, PartialEq)]
struct TextRecordSnapshot {
    story: Arc<Story>,
    frame: Arc<TextFrame>,
    result: Arc<layer_core::authored::text::TextResult>,
    media: Vec<Image>,
    placement: Affine64,
    steps: Option<Arc<StepList>>,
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
    unchanged: Option<Box<TextToLayOut>>,
}

pub(super) struct EditLayoutJob {
    token: Arc<()>,
    texts: Vec<TextToLayOut>,
    revision: u64,
}

pub(super) struct EditLayoutReply {
    token: Arc<()>,
    revision: u64,
    outcome: EditLayoutOutcome,
}

struct ReadyText {
    item: ItemId,
    story: Arc<Story>,
    frame: Arc<TextFrame>,
    placement: Affine64,
    result: Arc<layer_core::authored::text::TextResult>,
    pictures: Pictures,
    unchanged: Option<Box<ReadyText>>,
}

impl ReadyText {
    fn written_to(&self, object: &VectorObject) -> Result<VectorObject, &'static str> {
        if self.frame.fit.is_some_and(|f| f.mode == FitMode::Grow)
            && object.text_item(self.item).is_some_and(|t| !t.links.is_empty())
        {
            object.grow_balloon_for_text(self.item, &self.story, &self.frame, &self.result, &self.pictures.images(), self.placement, &[])
        } else {
            object.replace_text(self.item, &self.story, &self.frame, &self.result, &self.pictures.images(), self.placement)
        }
    }
}

enum EditLayoutOutcome {
    Ready(Vec<ReadyText>),
    LacksFonts,
    NeedChoice,
    Cancelled,
    Failed,
}

#[cfg(test)]
impl EditLayoutReply {
    pub(super) fn lacks_fonts(&self) -> bool { matches!(self.outcome, EditLayoutOutcome::LacksFonts) }
}

impl TextToLayOut {
    fn run(self, revision: u64, layout: &dyn TextLayout) -> Result<ReadyText, EditLayoutOutcome> {
        let unchanged = match self.unchanged.map(|words| words.run(revision, layout)) {
            Some(Err(EditLayoutOutcome::LacksFonts)) => return Err(EditLayoutOutcome::LacksFonts),
            words => words.and_then(Result::ok).map(Box::new),
        };
        let story = replaced_fonts(&self.story, layout.fonts()).ok_or(EditLayoutOutcome::LacksFonts)?;
        let proposal = match super::text_balloon::compose_with_area(
            layout,
            &story,
            &self.frame,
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
        let placement = settled_placement(self.placement, self.first_baseline, auto_block.as_ref(), &edit_map);
        let frame = auto_block.map_or(self.frame.clone(), |grown| Arc::new(TextFrame { size: Some(grown.new_size), ..(*self.frame).clone() }));
        let pictures = self.pictures.next(media).map_err(|_| EditLayoutOutcome::Failed)?;
        Ok(ReadyText { item: self.item, story, frame, placement, result: Arc::new(result), pictures, unchanged })
    }
}

impl EditLayoutJob {
    pub(super) fn run(self, layout: &dyn TextLayout) -> EditLayoutReply {
        let Self { token, texts, revision } = self;
        let (mut ready, mut refused) = (Vec::with_capacity(texts.len()), None);
        for text in texts {
            match text.run(revision, layout) {
                Ok(text) => ready.push(text),
                Err(EditLayoutOutcome::LacksFonts) => return EditLayoutReply { token, revision, outcome: EditLayoutOutcome::LacksFonts },
                Err(outcome) => refused = refused.or(Some(outcome)),
            }
        }
        EditLayoutReply { token, revision, outcome: refused.filter(|_| ready.is_empty()).unwrap_or(EditLayoutOutcome::Ready(ready)) }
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

    fn with_lines(&self, object: VectorObject) -> Result<VectorObject, &'static str> {
        match self.unchanged.as_ref().filter(|_| self.shown_preview.is_none()) {
            Some(words) => words.written_to(&object),
            None => Ok(object),
        }
    }

    fn to_lay_out(&self, area_sources: Option<Arc<layer_text::AreaSources>>) -> TextToLayOut {
        let Self { change, base, pictures, shaped_picture, unchanged, .. } = self;
        let first = (*shaped_picture && unchanged.is_none()).then(|| Box::new(TextToLayOut {
            item: change.item,
            story: base.story.clone(),
            frame: base.frame.clone(),
            area_sources: None,
            placement: base.placement,
            first_baseline: None,
            pictures: Pictures::default(),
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
            unchanged: first,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum BalloonPendingEdit {
    Recipe(ItemId, BalloonRecipe),
    Clip(ItemId, Option<(PathGeometry, FillRule)>),
}

fn apply_balloon_pending_edit(base: &VectorObject, edit: BalloonPendingEdit, upd: TextUpdate) -> Result<VectorObject, &'static str> {
    let upd = [upd];
    match edit {
        BalloonPendingEdit::Recipe(pid, recipe) => base.edit_balloon(pid, recipe, &upd),
        BalloonPendingEdit::Clip(pid, clip) => base.set_balloon_clip(pid, clip, &upd),
    }
}

struct PendingTextEdit {
    token: Arc<()>,
    layer: OccurrenceHandle,
    texts: Vec<PendingText>,
    revision: u64,
    asked: u64,
    shown: u64,
    mode: TextEditMode,
    refresh_tools: bool,
    balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
    links_override: Option<Box<[ItemId]>>,
}

impl PendingTextEdit {
    fn is_for(&self, layer: OccurrenceHandle, items: impl IntoIterator<Item = ItemId>) -> bool {
        self.layer == layer && self.texts.iter().map(|text| text.change.item).eq(items)
    }
}

#[derive(Default)]
pub(super) struct TextEditQueue {
    pending: Option<PendingTextEdit>,
    preloaded: Vec<Arc<Story>>,
}

impl TextEditQueue {
    pub(super) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn has_pending_commit(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.mode == TextEditMode::Commit)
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
            | CommandId::AdjustLetters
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
            | UiAction::ColorContact { .. }
            | UiAction::SetToolSetting { .. }
            | UiAction::ToolSettingContact { .. }
            | UiAction::StepToolSetting { .. }
            | UiAction::ResetToolSetting { .. } => !self.letters.open(),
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
            | UiAction::GradientColorValue { .. } => true,
            _ => false,
        }
    }

    pub(super) fn preload_text_fonts(&mut self, layer: OccurrenceHandle, items: &[ItemId]) {
        if self.text_edits.pending.as_ref().is_some_and(|p| p.is_for(layer, items.iter().copied())) {
            return;
        }
        let Some(layout) = self.text_layout_ref().cloned() else { return };
        let stories: Vec<_> = items.iter().filter_map(|item| Some(self.editable_text_with_transforms(layer, *item)?.story)).collect();
        for story in &stories {
            if !self.text_edits.preloaded.iter().any(|known| Arc::ptr_eq(known, story)) { preload_fonts(story, layout.fonts()); }
        }
        self.text_edits.preloaded = stories;
    }

    fn pending_target_matches(&self, p: &PendingTextEdit) -> Option<VectorObject> {
        let doc = self.engine.document();
        if doc.is_locked(p.layer) {
            return None;
        }
        let current = doc.scene().vector_layer(p.layer)?;
        p.texts.iter().all(|text| text_record_snapshot(current, text.change.item).as_ref() == Some(text.expected_current())).then(|| current.clone())
    }

    pub(super) fn prune_stale_pending_text_edit(&mut self) {
        let stale = self.text_edits.pending.as_ref().is_some_and(|p| self.pending_target_matches(p).is_none());
        if stale {
            self.text_edits.pending = None;
        }
    }

    fn take_back_preview_for(&mut self, p: &mut PendingTextEdit) {
        if let Some((_, base_obj)) = &p.balloon_edit {
            if let Ok(edit) = self.engine.document().vector_object_edit(p.layer, base_obj.clone()) {
                let _ = self.engine.preview_edit(edit);
            }
            for text in &mut p.texts {
                text.shown_preview = None;
                text.ready_result = None;
            }
            p.shown = 0;
            return;
        }
        if p.texts.iter().all(|text| text.shown_preview.is_none()) { return; }
        p.shown = 0;
        let Some(mut current) = self.engine.document().scene().vector_layer(p.layer).cloned() else { return };
        for PendingText { change, base, shown_preview, ready_result, .. } in &mut p.texts {
            let Some(shown) = shown_preview.take() else { continue };
            *ready_result = None;
            if text_record_snapshot(&current, change.item).as_ref() == Some(&shown)
                && let Ok(before) = current.replace_text(change.item, &base.story, &base.frame, &base.result, &base.media, base.placement)
                    .and_then(|before| before.set_item_steps(change.item, base.steps.clone()))
            {
                current = before;
            }
        }
        if let Ok(edit) = self.engine.document().vector_object_edit(p.layer, current) { let _ = self.engine.preview_edit(edit); }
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
        self.queue_text_edits_inner(layer, vec![TextChange { item, story: Arc::new(story), frame, placement, first_baseline: None }], mode, refresh_tools, None, None)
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
        self.queue_text_edits_inner(layer, vec![TextChange { item, story: Arc::new(story), frame, placement, first_baseline: None }], mode, refresh_tools, None, Some(links))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_text_edit_with_balloon(
        &mut self,
        (layer, item): (OccurrenceHandle, ItemId),
        story: Story,
        frame: Arc<TextFrame>,
        placement: Affine64,
        mode: TextEditMode,
        refresh_tools: bool,
        balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
    ) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, vec![TextChange { item, story: Arc::new(story), frame, placement, first_baseline: None }], mode, refresh_tools, balloon_edit, None)
    }

    pub(super) fn queue_text_edits(&mut self, layer: OccurrenceHandle, changes: Vec<TextChange>, mode: TextEditMode, refresh_tools: bool) -> Result<bool, String> {
        self.queue_text_edits_inner(layer, changes, mode, refresh_tools, None, None)
    }

    fn queue_text_edits_inner(
        &mut self,
        layer: OccurrenceHandle,
        mut changes: Vec<TextChange>,
        mode: TextEditMode,
        refresh_tools: bool,
        balloon_edit: Option<(BalloonPendingEdit, VectorObject)>,
        links_override: Option<Box<[ItemId]>>,
    ) -> Result<bool, String> {
        let same_target = |p: &PendingTextEdit| !matches!(p.mode, TextEditMode::Shape(_)) && p.is_for(layer, changes.iter().map(|change| change.item));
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
            if p.texts.iter().map(|text| &text.change).eq(&changes) && !balloon_changed && !links_changed {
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
            if let Some((kind, base_obj)) = balloon_edit {
                let orig_base = p.balloon_edit.as_ref().map(|(_, b)| b.clone()).unwrap_or(base_obj);
                p.balloon_edit = Some((kind, orig_base));
                if let Some(text) = p.texts.first_mut() {
                    text.shown_preview = self
                        .engine
                        .document()
                        .scene()
                        .vector_layer(layer)
                        .and_then(|object| text_record_snapshot(object, text.change.item));
                }
            }
            p.revision += 1;
            p.mode = mode;
        } else {
            let current = self.engine.document().scene().vector_layer(layer);
            let Some(base_obj) = balloon_edit.as_ref().map(|(_, obj)| obj).or(current) else { return Ok(false) };
            let has_balloon = balloon_edit.is_some();
            let texts: Vec<_> = changes.into_iter().filter_map(|change| Some(PendingText {
                base: text_record_snapshot(base_obj, change.item)?,
                shaped_picture: base_obj.text_item(change.item).is_some_and(|text| text.maps_under_picture().is_some()),
                shown_preview: has_balloon.then(|| current.and_then(|object| text_record_snapshot(object, change.item))).flatten(),
                change,
                pictures: Pictures::default(),
                ready_result: None,
                unchanged: None,
            })).collect();
            if texts.is_empty() { return Ok(false); }
            self.text_edits.pending = Some(PendingTextEdit {
                token: Arc::new(()),
                layer,
                texts,
                revision: 1,
                asked: 0,
                shown: 0,
                mode,
                refresh_tools,
                balloon_edit,
                links_override,
            });
        }
        self.layer_interaction.changed = true;
        if refresh_tools { self.refresh_tools(); }
        self.refresh_document();
        self.refresh_commands();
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
        let Some(mut p) = self.text_edits.pending.take() else { return Ok(false) };
        if let Some((kind, base_obj)) = p.balloon_edit.take() {
            if let Ok(restore) = self.engine.document().vector_object_edit(p.layer, base_obj.clone()) {
                let _ = self.engine.preview_edit(restore);
            }
            let committed = if let Some(text) = p.texts.first_mut()
                && let Some(next) = text.ready_result.take()
                && let Ok(updated) = apply_balloon_pending_edit(
                    &base_obj,
                    kind,
                    TextUpdate {
                        id: text.change.item,
                        story: Some(next.story),
                        frame: Some(next.frame),
                        result: next.result,
                        media: Some(next.media),
                        placement: Some(next.placement),
                    },
                )
                && updated != base_obj
            {
                let edit = self.engine.document().vector_object_edit(p.layer, updated).map_err(error)?;
                self.layer_edit(edit)?;
                true
            } else {
                false
            };
            self.layer_interaction.changed = true;
            if p.refresh_tools { self.refresh_tools(); }
            self.refresh_document();
            self.refresh_commands();
            return Ok(committed);
        }
        let Some(current) = self.pending_target_matches(&p) else {
            self.layer_interaction.changed = true;
            if p.refresh_tools { self.refresh_tools(); }
            self.refresh_document();
            self.refresh_commands();
            return Ok(false);
        };
        let has_links = p.links_override.is_some();
        let ready: Vec<_> = p.texts.iter_mut().map(|text| text.ready_result.take().filter(|next| *next != text.base || has_links)).collect();
        let base_current = if p.texts.iter().any(|text| text.shown_preview.is_some()) {
            self.take_back_preview_for(&mut p);
            let Some(restored) = self.engine.document().scene().vector_layer(p.layer).cloned() else {
                return Ok(false);
            };
            restored
        } else {
            current
        };
        let links_override = p.links_override.as_deref();
        let updated = p.texts.iter().zip(ready).filter_map(|(text, next)| Some((text, next?))).try_fold(base_current.clone(), |object, (text, next)| {
            let object = text.with_lines(object)?;
            if let Some(links) = links_override {
                object.replace_linked_text(text.change.item, links, &next.story, &next.frame, &next.result, &next.media, next.placement)
            } else if next.frame.fit.is_some_and(|f| f.mode == FitMode::Grow)
                && object.text_item(text.change.item).is_some_and(|t| !t.links.is_empty())
            {
                object.grow_balloon_for_text(text.change.item, &next.story, &next.frame, &next.result, &next.media, next.placement, &[])
            } else {
                object.replace_text(text.change.item, &next.story, &next.frame, &next.result, &next.media, next.placement)
            }
        });
        let committed = if let Ok(updated) = updated && updated != base_current {
            let edit = self.engine.document().vector_object_edit(p.layer, updated).map_err(error)?;
            self.layer_edit(edit)?;
            true
        } else {
            false
        };
        self.layer_interaction.changed = true;
        if p.refresh_tools { self.refresh_tools(); }
        self.refresh_document();
        self.refresh_commands();
        Ok(committed)
    }

    pub(super) fn cancel_pending_text_edit(&mut self) -> bool {
        let Some(mut p) = self.text_edits.pending.take() else { return false };
        self.take_back_preview_for(&mut p);
        self.layer_interaction.changed = true;
        if p.refresh_tools { self.refresh_tools(); }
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
            && let Some(job) = self.take_edit_layout_job()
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
        let areas: Vec<_> = {
            let p = self.text_edits.pending.as_ref()?;
            if p.asked >= p.revision { return None; }
            let obj = p.balloon_edit.as_ref().map(|(_, b)| b).or_else(|| self.engine.document().scene().vector_layer(p.layer));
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
        Some(EditLayoutJob {
            token: p.token.clone(),
            texts: p.texts.iter().zip(areas).map(|(pt, area)| pt.to_lay_out(area)).collect(),
            revision: p.revision,
        })
    }

    pub(super) fn finish_edit_layout(&mut self, reply: EditLayoutReply) -> Result<UiChange, String> {
        let wanted = self.text_edits.pending.as_ref().is_some_and(|p| {
            Arc::ptr_eq(&p.token, &reply.token) && reply.revision > p.shown
        });
        if !wanted {
            return Ok(UiChange::default());
        }
        match reply.outcome {
            EditLayoutOutcome::Ready(mut ready) => {
                let (layer, refresh_tools, current, balloon_edit, links_override) = {
                    let p = self.text_edits.pending.as_mut().unwrap();
                    for next in &mut ready {
                        let Some(words) = next.unchanged.take() else { continue };
                        if let Some(text) = p.texts.iter_mut().find(|text| text.change.item == next.item) { text.unchanged = Some(words); }
                    }
                    let p = self.text_edits.pending.as_ref().unwrap();
                    if let Some((kind, base_obj)) = &p.balloon_edit {
                        (p.layer, p.refresh_tools, base_obj.clone(), Some(kind.clone()), None)
                    } else {
                        let Some(current) = self.pending_target_matches(p) else {
                            let refresh_tools = p.refresh_tools;
                            self.text_edits.pending = None;
                            self.layer_interaction.changed = true;
                            if refresh_tools { self.refresh_tools(); }
                            self.refresh_document();
                            self.refresh_commands();
                            return Ok(UiChange::default());
                        };
                        (p.layer, p.refresh_tools, current, None, p.links_override.clone())
                    }
                };
                let updated = if let Some(kind) = balloon_edit {
                    ready.first().ok_or("No text ready").and_then(|next| {
                        apply_balloon_pending_edit(
                            &current,
                            kind,
                            TextUpdate {
                                id: next.item,
                                story: Some(next.story.clone()),
                                frame: Some(next.frame.clone()),
                                result: next.result.clone(),
                                media: Some(next.pictures.images()),
                                placement: Some(next.placement),
                            },
                        )
                    })
                } else {
                    let texts = self.text_edits.pending.iter().flat_map(|p| &p.texts);
                    texts.filter_map(|text| Some((text, ready.iter().find(|next| next.item == text.change.item)?)))
                        .try_fold(current.clone(), |object, (text, next)| {
                            let object = text.with_lines(object)?;
                            if let Some(links) = links_override.as_deref() {
                                object.replace_linked_text(next.item, links, &next.story, &next.frame, &next.result, &next.pictures.images(), next.placement)
                            } else {
                                next.written_to(&object)
                            }
                        })
                };
                let Ok(updated) = updated else {
                    self.cancel_pending_text_edit();
                    return Ok(UiChange::default());
                };
                if let Some(PendingTextEdit { mode: TextEditMode::Shape(command), texts, .. }) = self.text_edits.pending.take_if(|p| matches!(p.mode, TextEditMode::Shape(_))) {
                    self.start_text_shape(command, layer, texts[0].change.item, updated)?;
                    return Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR | regions::BRUSH, true));
                }
                let same_as_current = updated == current;
                let commit_now = {
                    let p = self.text_edits.pending.as_mut().unwrap();
                    p.shown = reply.revision;
                    for next in ready {
                        let Some(text) = p.texts.iter_mut().find(|text| text.change.item == next.item) else { continue };
                        text.pictures = next.pictures;
                        text.ready_result = text_record_snapshot(&updated, next.item);
                    }
                    p.mode == TextEditMode::Commit && p.revision == reply.revision
                };
                if commit_now {
                    let _ = self.commit_ready_pending_text_edit()?;
                    let mut flags = regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR;
                    if refresh_tools { flags |= regions::BRUSH; }
                    return Ok(self.changed(flags, true));
                }
                if !same_as_current {
                    let edit = self.engine.document().vector_object_edit(layer, updated).map_err(error)?;
                    self.engine.preview_edit(edit).map_err(error)?;
                    for text in self.text_edits.pending.iter_mut().flat_map(|p| &mut p.texts) {
                        if text.ready_result.is_some() { text.shown_preview.clone_from(&text.ready_result); }
                    }
                }
                self.layer_interaction.changed = true;
                if refresh_tools { self.refresh_tools(); }
                if !refresh_tools
                    && !self.state.layers.is_empty()
                    && !self.selection_masks.quick()
                    && self.brush_settings.is_none()
                    && self.state.document_file.modified == self.files_modified()
                {
                    self.bump_layer_preview_revision(layer);
                    if self.text_properties() != self.letters.shown_properties {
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
            EditLayoutOutcome::Failed => {
                self.cancel_pending_text_edit();
                Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR, true))
            }
        }
    }
}
