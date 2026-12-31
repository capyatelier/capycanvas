use ctk::{GridHit, PointerEvent};
use ctk_scene::Rect;
use layer_ui::{BrushLibraryAction, LayerDropPosition, LibraryKey, SetKey, UiAction, UiSnapshot};
use layer_ui_kit::components::row_drag::{RowDrag, RowStep};

use crate::brush_library::LibraryItem;
use crate::targets::ScenePartTables;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LibraryRow { Brush { id: u32, from: Option<SetKey> }, Set(SetKey), Library(LibraryKey) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DropHint { Row(LibraryItem, LayerDropPosition), Tool(Rect) }

#[derive(Clone, Debug)]
pub(crate) struct LibraryDrop { pub hint: DropHint, pub action: Option<BrushLibraryAction> }

#[derive(Clone, Copy, Debug, Hash)]
pub(crate) enum Opens { Set(SetKey), Library(LibraryKey) }

#[derive(Clone, Debug, Default)]
pub(crate) struct Landing { pub drop: Option<LibraryDrop>, pub opens: Option<Opens> }

pub(crate) type LibraryRowDrag = RowDrag<LibraryRow, LibraryDrop>;

impl LibraryRow {
    pub fn brush(self) -> Option<u32> { if let Self::Brush { id, .. } = self { Some(id) } else { None } }
    pub fn set(self) -> Option<SetKey> { if let Self::Set(set) = self { Some(set) } else { None } }
}

pub(crate) fn drop_hint(drag: Option<&LibraryRowDrag>) -> Option<DropHint> { Some(drag?.target()?.hint) }

pub(crate) fn drop_tool_rect(drag: Option<&LibraryRowDrag>) -> Option<Rect> {
    if let DropHint::Tool(rect) = drop_hint(drag)? { Some(rect) } else { None }
}

impl From<LibraryDrop> for Landing {
    fn from(drop: LibraryDrop) -> Self { Self { drop: Some(drop), opens: None } }
}

impl Landing {
    pub fn brushes_into(ids: std::sync::Arc<[u32]>, set: SetKey, copy: bool) -> Self {
        LibraryDrop {
            hint: DropHint::Row(LibraryItem::Set(set), LayerDropPosition::Into),
            action: Some(BrushLibraryAction::send_brushes(ids, set, None, copy)),
        }.into()
    }

    pub fn show_under(
        parts: &ScenePartTables, hits: &crate::hit::SceneHits, rect_of: impl Fn(ctk::LocalHit) -> Option<Rect>,
        snap: &UiSnapshot, sets: &[SetKey], event: &PointerEvent,
    ) -> Option<Self> {
        let (tool, rect) = parts.show_under_target(hits, rect_of, snap, sets, event.pos)?;
        Some(LibraryDrop { hint: DropHint::Tool(rect), action: Some(snap.brush.library_destinations.show_under(sets, Some(tool))) }.into())
    }

    pub fn hit(&self) -> GridHit<LibraryRow, LibraryDrop> {
        match (self.drop.clone(), self.opens) {
            (target, Some(opens)) => GridHit::Opens { target, key: ctk::hash_key(opens) },
            (Some(target), None) => GridHit::Target(target),
            (None, None) => GridHit::Outside,
        }
    }

    pub fn action(&self, step: RowStep<LibraryDrop>) -> Option<UiAction> {
        let action = match (step, self.opens) {
            (RowStep::Open, Some(Opens::Set(set))) => BrushLibraryAction::SelectSet { set },
            (RowStep::Open, Some(Opens::Library(library))) => BrushLibraryAction::OpenForDrop { library },
            (RowStep::Dropped(target), _) => target.action?,
            _ => return None,
        };
        Some(UiAction::BrushLibrary { action })
    }
}
