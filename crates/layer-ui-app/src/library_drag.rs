use ctk::{DropSlot, GridHit, PointerEvent};
use ctk_scene::Rect;
use layer_ui::{BrushLibraryAction, SetKey, UiAction, UiSnapshot};
use layer_ui_kit::components::row_drag::{RowDrag, RowStep};

use crate::brush_library::LibraryItem;
use crate::targets::ScenePartTables;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LibraryRow { Brush { id: u32, from: Option<SetKey> }, Set(SetKey) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DropHint { Beside { row: LibraryItem, after: bool }, Into(SetKey), Tool(Rect) }

#[derive(Clone, Debug)]
pub(crate) struct LibraryDrop { pub hint: DropHint, action: Option<BrushLibraryAction> }

pub(crate) type LibraryRowDrag = RowDrag<LibraryRow, LibraryDrop>;
pub(crate) type LibraryHit = GridHit<LibraryRow, LibraryDrop>;

pub(crate) fn drop_hint(drag: Option<&LibraryRowDrag>) -> Option<DropHint> { Some(drag?.target()?.hint) }

pub(crate) fn drop_tool_rect(drag: Option<&LibraryRowDrag>) -> Option<Rect> {
    if let DropHint::Tool(rect) = drop_hint(drag)? { Some(rect) } else { None }
}

impl LibraryDrop {
    pub fn brush_into(id: u32, set: SetKey, copy: bool) -> Self {
        Self { hint: DropHint::Into(set), action: Some(send_brush(id, set, None, copy)) }
    }

    pub fn brush_beside(id: u32, over: u32, set: SetKey, slot: DropSlot, copy: bool) -> Self {
        Self { hint: DropHint::Beside { row: LibraryItem::Brush(over), after: slot.after }, action: Some(send_brush(id, set, Some(slot.gap), copy)) }
    }

    pub fn brush_step(id: u32, over: u32, set: SetKey, slot: DropSlot, [from, total]: [usize; 2]) -> Self {
        let to_index = slot.reorder_index(from, total);
        Self {
            hint: DropHint::Beside { row: LibraryItem::Brush(over), after: slot.after },
            action: (to_index != from).then_some(BrushLibraryAction::ReorderBrush { id, set, to_index }),
        }
    }

    pub fn set_step(set: SetKey, over: SetKey, slot: DropSlot, [from, total]: [usize; 2]) -> Self {
        let to_index = slot.reorder_index(from, total);
        Self {
            hint: DropHint::Beside { row: LibraryItem::Set(over), after: slot.after },
            action: (to_index != from).then_some(BrushLibraryAction::ReorderSet { set, to_index }),
        }
    }
}

fn send_brush(id: u32, destination: SetKey, index: Option<usize>, copy: bool) -> BrushLibraryAction {
    let ids = [id].into();
    if copy { BrushLibraryAction::CopyBrushes { ids, destination, index } } else { BrushLibraryAction::MoveBrushes { ids, destination, index } }
}

pub(crate) fn show_under_hit(
    parts: &ScenePartTables, hits: &crate::hit::SceneHits, rect_of: impl Fn(ctk::LocalHit) -> Option<Rect>,
    snap: &UiSnapshot, set: SetKey, event: &PointerEvent,
) -> LibraryHit {
    parts.show_under_target(hits, rect_of, snap, set, event.pos).map_or(GridHit::Outside, |(tool, rect)| GridHit::Target(LibraryDrop {
        hint: DropHint::Tool(rect), action: Some(BrushLibraryAction::ShowSetUnder { set, tool: Some(tool) }),
    }))
}

pub(crate) fn step_action(drag: &LibraryRowDrag, step: RowStep<LibraryDrop>) -> Option<UiAction> {
    let action = match (step, drop_hint(Some(drag))) {
        (RowStep::Open, Some(DropHint::Into(set))) => BrushLibraryAction::SelectSet { set },
        (RowStep::Dropped(target), _) => target.action?,
        _ => return None,
    };
    Some(UiAction::BrushLibrary { action })
}
