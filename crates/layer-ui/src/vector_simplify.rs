use super::*;
use layer_core::authored::OccurrenceHandle;
use layer_core::authored::vector::{ItemId, PathItem, Position, VectorObject};
use std::collections::BTreeSet;
use std::sync::Arc;

const DEFAULT_TOLERANCE: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SimplifyPathsAction {
    Tolerance { tolerance: f32 },
    Apply,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SimplifyPathsView {
    pub id: u32,
    pub dialog: crate::DialogIntent,
    pub title: Arc<str>,
    pub label: Arc<str>,
    pub tolerance: f32,
    pub numeric: NumericControl,
}

pub(super) struct SimplifyDraft {
    layer: OccurrenceHandle,
    items: Arc<BTreeSet<ItemId>>,
    original: VectorObject,
    positions: Vec<Position>,
    latest: Vec<(Position, PathItem)>,
    revision: u64,
    pub(super) view: SimplifyPathsView,
    unpublished: Option<Option<u64>>,
}

impl SimplifyDraft {
    pub(super) fn unpublished(&self) -> bool {
        self.unpublished.is_some()
    }
}

fn simplify_numeric() -> NumericControl {
    NumericControl {
        kind: NumericKind::Slider,
        ..NumericControl::number(0.25, 40.0, 0.25, 2).unit("px")
    }
}

fn simplified_selection(
    original: &VectorObject,
    positions: &[Position],
    tolerance: f64,
) -> (Vec<PathItem>, Vec<(Position, PathItem)>) {
    let mut preview = Vec::with_capacity(positions.len());
    let mut changes = Vec::new();
    for &position in positions {
        let Some(path) = original.record(position).and_then(layer_core::authored::vector::Record::path) else { continue };
        match layer_engine::simplify_path(path, tolerance) {
            Some(edited) => {
                preview.push(edited.clone());
                changes.push((position, edited));
            }
            None => preview.push(path.clone()),
        }
    }
    (preview, changes)
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn simplify_paths_view(&self) -> Option<SimplifyPathsView> {
        self.vector_simplify.as_ref().map(|draft| draft.view.clone())
    }

    pub(super) fn open_simplify_paths(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        let Some(layer) = self.editing_vector_layer() else {
            return Err(self.localization().text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER).to_string());
        };
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(selection) = self.selected_vector_items().filter(|s| s.layer == layer) else {
            return Err(self.localization().text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER).to_string());
        };
        let document = self.engine.document();
        let original = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
        let positions: Vec<Position> = original.selected_paths(&selection.items).into_iter().map(|(pos, _)| pos).collect();
        if positions.is_empty() {
            return Err(self.localization().text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER).to_string());
        }
        let revision = document.revision;
        let items = selection.items.clone();
        let (preview, changes) = simplified_selection(&original, &positions, f64::from(DEFAULT_TOLERANCE));
        let l = self.localization();
        let view = SimplifyPathsView {
            id: crate::next_dialog_id(),
            dialog: crate::DialogIntent::canvas_panel(true),
            title: l.text(MessageId::COMMANDS_SIMPLIFY_TITLE),
            label: l.text(MessageId::COMMANDS_SIMPLIFY_TOLERANCE),
            tolerance: DEFAULT_TOLERANCE,
            numeric: simplify_numeric(),
        };
        self.vector_simplify = Some(SimplifyDraft {
            layer,
            items: items.clone(),
            original,
            positions,
            latest: changes,
            revision,
            view,
            unpublished: None,
        });
        self.preview_vector_paths(layer, items, preview.into());
        self.state.layer_tools.simplify_paths = self.simplify_paths_view();
        if self.phone_layout().is_some() {
            let closed = self.close_phone_sheets_except(Some(crate::PhoneSheetKind::CanvasPanel(
                crate::PhoneCanvasPanel::Simplify,
            )));
            if closed != 0 {
                self.defer_publication(crate::UiChange { regions: closed, ..Default::default() });
            }
        }
        Ok(())
    }

    pub(super) fn simplify_paths_action(&mut self, action: SimplifyPathsAction) -> Result<(), String> {
        match action {
            SimplifyPathsAction::Tolerance { tolerance } => {
                let draft = self.vector_simplify.as_mut().ok_or("Simplify is not open")?;
                draft.view.numeric.validate(tolerance, &*draft.view.label).map_err(|reason| reason.message(&self.state.localization))?;
                if draft.view.tolerance != tolerance {
                    let (preview, changes) = simplified_selection(&draft.original, &draft.positions, f64::from(tolerance));
                    draft.view.tolerance = tolerance;
                    draft.latest = changes;
                    draft.unpublished = Some(None);
                    let (layer, items) = (draft.layer, draft.items.clone());
                    self.preview_vector_paths(layer, items, preview.into());
                    self.state.layer_tools.simplify_paths = self.simplify_paths_view();
                }
                Ok(())
            }
            SimplifyPathsAction::Apply => {
                self.require_document_idle()?;
                let draft = self.close_simplify_paths().ok_or("Simplify is not open")?;
                if draft.latest.is_empty() {
                    return Ok(());
                }
                let document = self.engine.document();
                if document.is_locked(draft.layer) {
                    return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
                }
                let current = document.scene().vector_layer(draft.layer).ok_or("The vector layer was removed")?;
                if !current.same_root(&draft.original) {
                    return Ok(());
                }
                let updated = draft.original.with_paths(draft.latest).map_err(str::to_string)?;
                if updated == draft.original {
                    return Ok(());
                }
                let edit = document.vector_object_edit(draft.layer, updated).map_err(|e| e.to_string())?;
                self.layer_edit(edit)
            }
            SimplifyPathsAction::Cancel => {
                self.close_simplify_paths();
                Ok(())
            }
        }
    }

    pub(super) fn advance_simplify_paths(&mut self, now_ns: u64) -> u32 {
        let revision = self.engine.document().revision;
        let Some(draft) = self.vector_simplify.as_mut() else {
            return 0;
        };
        if draft.revision != revision {
            self.close_simplify_paths();
            return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS;
        }
        let Some(changed) = &mut draft.unpublished else {
            return 0;
        };
        if now_ns.saturating_sub(*changed.get_or_insert(now_ns)) < super::selection_refine::SETTLE_NS {
            return 0;
        }
        draft.unpublished = None;
        regions::DOCUMENT | regions::BRUSH
    }

    pub(super) fn close_simplify_paths(&mut self) -> Option<SimplifyDraft> {
        let draft = self.vector_simplify.take()?;
        self.end_path_preview();
        self.state.layer_tools.simplify_paths = None;
        Some(draft)
    }
}
