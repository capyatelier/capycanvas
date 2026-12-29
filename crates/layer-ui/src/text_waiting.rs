use super::*;
use crate::font_replacements::replaced_fonts;
use layer_core::{Edit, Point, RecordChange, Revision, authored::{OccurrenceHandle, text::{Story, TextState}, vector::{ItemId, Record, VectorObject}}};
use layer_text::{Outcome, ProposalMedia};
use std::{collections::{HashMap, HashSet}, sync::Arc, time::Duration};
use web_time::Instant;

const TURN: Duration = Duration::from_millis(16);
const TEXTS_A_TURN: usize = 256;

struct WaitingText { layer: OccurrenceHandle, item: ItemId, room: [f64; 4], visible: bool }

pub(super) struct UnsetLayer { layer: OccurrenceHandle, object: VectorObject, items: Vec<ItemId> }

enum Tried { Set, Gone, Refused(Arc<Story>), LacksFonts }

struct SetLayer { layer: OccurrenceHandle, was: VectorObject, object: VectorObject, tried: Vec<(ItemId, Tried)> }

pub(super) struct SetTexts(Vec<SetLayer>);
#[cfg(test)]
impl SetTexts {
    pub fn lack_fonts(&self) -> bool { self.0.iter().flat_map(|layer| &layer.tried).any(|(_, tried)| matches!(tried, Tried::LacksFonts)) }
}

#[derive(Default)]
pub(super) struct WaitingTexts {
    seen: Option<(u64, Revision)>,
    texts: Vec<WaitingText>,
    refused: HashMap<(OccurrenceHandle, ItemId), Arc<Story>>,
    lacking_fonts: HashSet<(OccurrenceHandle, ItemId)>,
    fonts_came: bool,
    asked: bool,
    arrived: Option<SetTexts>,
}

impl WaitingTexts {
    pub fn fonts_arrived(&mut self) {
        self.lacking_fonts.clear();
        self.fonts_came = true;
    }
}

fn set(object: &VectorObject, item: ItemId, layout: &dyn TextLayout) -> Result<VectorObject, Tried> {
    let Some(Record::Text(text)) = object.find(item).and_then(|at| object.record(at)) else { return Err(Tried::Gone) };
    let TextState::Editable { story, frame, .. } = text.state() else { return Err(Tried::Gone) };
    let refused = || Tried::Refused(story.clone());
    let replaced = replaced_fonts(story, layout.fonts()).ok_or(Tried::LacksFonts)?;
    let area_sources = super::text_balloon::area_sources_for(object, item, frame, text.placement, &text.links, None);
    let mut frame = frame.clone();
    let proposal = match super::text_balloon::compose_with_area(layout, &replaced, &mut frame, area_sources.as_ref(), text.placement, 0, false) {
        Outcome::Ready(proposal) => proposal,
        Outcome::NeedAssets(_) => return Err(Tried::LacksFonts),
        Outcome::NeedChoice(_) | Outcome::Cancelled | Outcome::Failed(_) => return Err(refused()),
    };
    let (frame, placement) = proposal.auto_block.map_or_else(|| ((*frame).clone(), text.placement), |grown| (layer_core::authored::text::Frame { size: Some(grown.new_size), ..(*frame).clone() }, grown.new_placement));
    let pictures = proposal.media.iter().map(ProposalMedia::to_image).collect::<Result<Vec<_>, _>>().map_err(|_| refused())?;
    if frame.fit.is_some_and(|f| f.mode == layer_core::authored::text::FitMode::Grow) && !text.links.is_empty() {
        object.grow_balloon_for_text(item, &replaced, &frame, &proposal.result, &pictures, placement, &[]).map_err(|_| refused())
    } else {
        object.replace_text(item, &replaced, &frame, &proposal.result, &pictures, placement).map_err(|_| refused())
    }
}

pub(super) fn set_texts(layout: &dyn TextLayout, layers: Vec<UnsetLayer>) -> SetTexts {
    let until = Instant::now() + TURN;
    let mut out: Vec<SetLayer> = Vec::with_capacity(layers.len());
    for UnsetLayer { layer, object: was, items } in layers {
        let mut set_layer = SetLayer { layer, object: was.clone(), was, tried: Vec::with_capacity(items.len()) };
        for item in items {
            if Instant::now() >= until && !(out.is_empty() && set_layer.tried.is_empty()) { break; }
            let tried = match set(&set_layer.object, item, layout) {
                Ok(object) => { set_layer.object = object; Tried::Set }
                Err(tried) => tried,
            };
            set_layer.tried.push((item, tried));
        }
        out.push(set_layer);
        if Instant::now() >= until { break; }
    }
    SetTexts(out)
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn document_stamp(&self) -> (u64, Revision) { let document = self.engine.document(); (document.owner, document.revision) }

    fn find_unset_texts(&mut self) {
        let stamp = self.document_stamp();
        let waiting = &mut self.typing.waiting;
        if waiting.seen == Some(stamp) { return; }
        if waiting.seen.is_some_and(|(owner, _)| owner != stamp.0) { (waiting.refused, waiting.lacking_fonts) = Default::default(); }
        waiting.seen = Some(stamp);
        waiting.texts.clear();
        let scene = self.engine.document().scene();
        for &layer in scene.order() {
            let Some(object) = scene.vector_layer(layer).filter(|object| object.has_unset_texts()) else { continue };
            let ([x, y], visible) = (scene.occurrence_offset64(layer), scene.visible(layer));
            for (item, [x0, y0, x1, y1]) in object.unset_texts() {
                let same = |story: &Arc<Story>| object.find(item).and_then(|at| object.record(at)).and_then(Record::text)
                    .is_some_and(|text| matches!(text.state(), TextState::Editable { story: now, .. } if now == story));
                if waiting.refused.get(&(layer, item)).is_some_and(same) { continue; }
                waiting.texts.push(WaitingText { layer, item, room: [x0 + x, y0 + y, x1 + x, y1 + y], visible });
            }
        }
    }

    pub(super) fn texts_wait(&mut self) -> bool {
        self.find_unset_texts();
        !self.typing.waiting.texts.is_empty()
    }

    pub(super) fn next_unset_layers(&mut self) -> Option<Vec<UnsetLayer>> {
        if self.typing.waiting.asked || self.typing.waiting.arrived.is_some() { return None; }
        if !self.texts_wait() { return None; }
        let view = self.state.camera.input_transform();
        let [width, height] = self.state.camera.viewport.map(|v| v as f32);
        let corners = [[0., 0.], [width, 0.], [width, height], [0., height]].map(|[x, y]| view.map(Point { x, y })).map(|p| [f64::from(p.x), f64::from(p.y)]);
        let side = |axis: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|p| p[axis]).reduce(pick).unwrap_or_default();
        let seen = [side(0, f64::min), side(1, f64::min), side(0, f64::max), side(1, f64::max)];
        let place = |text: &WaitingText| match text {
            WaitingText { visible: false, .. } => 2,
            WaitingText { room: [x0, y0, x1, y1], .. } => u8::from(*x0 > seen[2] || *y0 > seen[3] || *x1 < seen[0] || *y1 < seen[1]),
        };
        let waiting = &mut self.typing.waiting;
        let ready = |text: &&WaitingText| !waiting.lacking_fonts.contains(&(text.layer, text.item));
        let first = waiting.texts.iter().filter(ready).map(place).min()?;
        let scene = self.engine.document().scene();
        let mut layers: Vec<UnsetLayer> = Vec::new();
        for text in waiting.texts.iter().filter(ready).filter(|text| place(text) == first).take(TEXTS_A_TURN) {
            if let Some(last) = layers.last_mut().filter(|last| last.layer == text.layer) { last.items.push(text.item); continue; }
            layers.push(UnsetLayer { layer: text.layer, object: scene.vector_layer(text.layer)?.clone(), items: vec![text.item] });
        }
        (waiting.asked, waiting.fonts_came) = (true, false);
        Some(layers)
    }

    pub(super) fn texts_arrived(&mut self, texts: SetTexts) -> Result<bool, String> {
        (self.typing.waiting.asked, self.typing.waiting.arrived) = (false, Some(texts));
        self.show_arrived_texts()
    }

    pub(super) fn show_arrived_texts(&mut self) -> Result<bool, String> {
        if self.typing.waiting.arrived.is_none() || self.trying() || self.tonal_tools.draft.is_some() || self.document_idle_reason().is_some() { return Ok(false); }
        let Some(SetTexts(layers)) = self.typing.waiting.arrived.take() else { return Ok(false) };
        let known = self.typing.waiting.seen == Some(self.document_stamp());
        let document = self.engine.document();
        let (mut edits, mut done) = (Vec::new(), HashSet::new());
        for SetLayer { layer, was, object, tried } in layers {
            let Some(handle) = document.scene().vector_handle(layer).filter(|_| document.scene().vector_layer(layer).is_some_and(|now| now.same_root(&was))) else { continue };
            for (item, tried) in tried {
                let waiting = &mut self.typing.waiting;
                match tried {
                    Tried::LacksFonts if waiting.fonts_came => continue,
                    Tried::LacksFonts => { waiting.lacking_fonts.insert((layer, item)); continue; }
                    Tried::Refused(story) => { waiting.refused.insert((layer, item), story); }
                    Tried::Set | Tried::Gone => (),
                }
                done.insert((layer, item));
            }
            if !object.same_root(&was) { edits.push(Edit::Vector(RecordChange::replace(&document.artwork.vectors, handle, Some(object))?)); }
        }
        self.typing.waiting.texts.retain(|text| !done.contains(&(text.layer, text.item)));
        if edits.is_empty() { return Ok(false); }
        self.engine.preview_edit(Edit::Batch(edits)).map_err(error)?;
        if known { self.typing.waiting.seen = Some(self.document_stamp()); }
        self.refresh_document();
        Ok(true)
    }
}
