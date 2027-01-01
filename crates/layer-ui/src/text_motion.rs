use super::{filter_trial::ScenePreviewOwner, *};
use layer_core::{SceneSnapshot, authored::vector::{ItemId, VectorObject}};
use layer_render::EditedLayer;
use std::{collections::BTreeSet, sync::Arc};

pub(super) struct TextMotion { layer: OccurrenceHandle, resting: VectorObject, edited: VectorObject, items: Arc<BTreeSet<ItemId>>, pub(super) scene: SceneSnapshot }

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn sync_text_motion(&mut self) {
        let shown = self.text_motion.take().filter(|_| self.scene_preview_owner == Some(ScenePreviewOwner::TextMotion));
        let motion = self.dragged_text_layer().and_then(|(layer, resting)| self.text_motion_from(layer, resting, shown.as_ref()));
        match &motion {
            Some(TextMotion { layer, scene, .. }) if shown.is_none_or(|shown| !shown.scene.view().same_artwork(scene.view())) => {
                self.claim_scene_preview(ScenePreviewOwner::TextMotion, *layer, scene.clone());
            }
            Some(_) => (),
            None => self.release_scene_preview(ScenePreviewOwner::TextMotion),
        }
        let edited = motion.as_ref().map(|motion| EditedLayer { owner: motion.layer, items: motion.items.clone(), layer: motion.edited.clone() });
        self.engine.backend_mut().set_edited_layer(edited);
        self.text_motion = motion;
    }
    fn dragged_text_layer(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        self.effect_gesture.as_ref().and_then(effects::EffectGesture::text_layer_before)
            .or_else(|| self.balloons.layer_before_drag())
            .or_else(|| self.typing.layer_before_drag())
            .or_else(|| self.held_value_of_open_text())
            .or_else(|| self.text_edits.layer_before_preview().filter(|_| !self.tries_fonts()))
    }
    fn held_value_of_open_text(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        if !self.typing.open() { return None; }
        self.controls.active_settings.iter().find_map(|h| self.is_quiet_text_setting(&h.setting_id).then(|| h.open_text_before.clone()).flatten()).or_else(|| self.color_history.open_text_before_contact())
    }
    fn text_motion_from(&self, layer: OccurrenceHandle, resting: VectorObject, shown: Option<&TextMotion>) -> Option<TextMotion> {
        if self.scene_preview_owner.is_some_and(|owner| owner != ScenePreviewOwner::TextMotion) { return None; }
        let document = self.engine.document();
        let edited = document.scene().vector_layer(layer)?.clone();
        let changed = resting.items_edited_in_place(&edited)?;
        let shown = shown.filter(|shown| shown.layer == layer && shown.resting.same_root(&resting));
        let edited = shown.map(|shown| &shown.edited).filter(|shown| shown.items_edited_in_place(&edited).is_some_and(|items| items.is_empty())).cloned().unwrap_or(edited);
        let before = shown.map(|shown| &shown.items);
        let items = match before {
            Some(before) if changed.is_subset(before) => before.clone(),
            before => {
                let items: BTreeSet<_> = before.into_iter().flat_map(|before| before.iter().copied()).chain(changed).collect();
                let selected = document.working.vector_items.as_ref().filter(|selected| selected.layer == layer && *selected.items == items);
                selected.map_or_else(|| Arc::new(items), |selected| selected.items.clone())
            }
        };
        if items.is_empty() { return None; }
        let mut scene = document.scene().snapshot();
        let handle = scene.view().vector_handle(layer)?;
        *scene.artwork.vectors.get_mut(handle)? = resting.clone();
        Some(TextMotion { layer, resting, edited, items, scene })
    }
}
