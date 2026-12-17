use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Action, ActionData, ActionRequest, CustomAction, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_node};
use ctk::paint::{ButtonParent, MountedButton, MountedControl, MountedFocus, MountedHitShape};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_LEFT, KEYSYM_UP, context_menu_key};
use ctk::{
    CursorRole, DialogScrollArea, DropSlot, GestureAxis, GestureIntent, GestureOffers, Interaction,
    KeyPress, LocalHit, MountId, PointerEvent, ReorderDrag, ReorderStep, ScrollSpec, ScrollView,
    SwipeReveal, TextField, TextFieldEvent, TextFieldKind, TextFieldView, Update, VirtualList,
    allows_drag_scroll, button_pointer_update, drop_slot, hash_key, in_scroll_hit_range,
};
use ctk_scene::{CursorIcon, Radii, Rect};
use layer_ui::{
    BubbleGrab, BrushLibraryAction, BrushSettingsAction, BrushSettingsView, BrushSwipeAction,
    BrushSwipePolicy, BrushSwipeTone, ContextMenu, LayerDropPosition, LibraryBrushRow,
    LibrarySource, Localizer, MessageId, SetKey, ToolVariant, UiAction, UiSnapshot,
};
use layer_ui_kit::components::brush_library::{
    LibraryDesktopLayout, LibraryEmptyLayout, LibraryMainLayout, LibraryNarrowLayout,
    default_row_width, default_set_width, library_narrow_rename_field_rect,
    library_set_rename_field_rect, narrow_chip_width, paint_library_button,
    paint_library_drag_overlay, paint_library_error_pill, paint_library_set_row,
};
use layer_ui_kit::components::controls::{
    BrushLibraryRowSpec, BrushPreviewRowSpec, brush_library_row_height, paint_brush_preview_row,
    with_scroll_top_fade,
};
use layer_ui_kit::components::form::{FormPart, FormTarget};
use layer_ui_kit::components::header::ids::FloatingPanelId;
use layer_ui_kit::components::header::overlays::{FloatingBodyMount, OverlayPart};
use layer_ui_kit::components::layer_row::paint_layer_drop_hint;
use layer_ui_kit::components::swipe::{SwipeTone, SwipeTray};
use layer_ui_kit::{CapyButton, CapyClass, CapyTextInput, CapyTheme};

use crate::brush_settings::BrushItem;
use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::panels::{AppIntent, PanelPart};
use crate::popup::{AppPopupKey, MenuSource};
use crate::property_nodes::PropertyTarget;
use crate::retained::CapyPaintCtx;

const A11Y_MOVE_UP: i32 = 1;
const A11Y_MOVE_DOWN: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryItem {
    Back, Search, Recent, Set(SetKey), SetRename, NewSet, VectorMode(u8),
    Brush(u32), BrushChevron(u32), BrushSwipeAction(u32, u8), SetSwipeAction(SetKey, u8),
}

fn is_eraser_library(lib: &layer_ui::BrushLibraryView) -> bool { lib.family == Some(layer_ui::BrushSetFamily::Eraser) }
fn fixed_set_prefix(lib: &layer_ui::BrushLibraryView) -> usize { usize::from(is_eraser_library(lib) && !lib.sets.is_empty()) }
fn select_brush_action(lib: &layer_ui::BrushLibraryView, id: u32) -> UiAction {
    if is_eraser_library(lib) { UiAction::SelectEraserBrush { id } } else { UiAction::SelectBrush { id } }
}
fn open_brush_action(lib: &layer_ui::BrushLibraryView, id: u32) -> UiAction {
    lib_action(if is_eraser_library(lib) { BrushLibraryAction::OpenEraserBrush { id } } else { BrushLibraryAction::OpenBrush { id } })
}

pub(crate) fn form_part(item: LibraryItem, target: FormTarget) -> FormPart<DialogItem> {
    FormPart { item: DialogItem::Brush(BrushItem::Library(item)), target }
}

pub(crate) fn item_node(item: LibraryItem, target: FormTarget) -> Option<NodeId> {
    crate::overlays::OverlayPart::Form(form_part(item, target)).node()
}

fn lib_action(action: BrushLibraryAction) -> UiAction { UiAction::BrushLibrary { action } }

fn swipe_tone(tone: BrushSwipeTone) -> SwipeTone {
    match tone { BrushSwipeTone::Standard => SwipeTone::Neutral, BrushSwipeTone::Destructive => SwipeTone::Destructive }
}

fn drop_position(after: bool) -> LayerDropPosition {
    if after { LayerDropPosition::Below } else { LayerDropPosition::Above }
}

#[derive(Clone, Copy, Debug)]
enum LibraryDrop {
    BrushSlot { set: SetKey, row_id: u32, slot: DropSlot },
    SetSlot { target: SetKey, slot: DropSlot },
    IntoSet { set: SetKey },
}

#[derive(Clone, Debug)]
struct SwipeDrag<K> { reorder: ReorderDrag<K>, origin: f32, policy: BrushSwipePolicy }

#[derive(Clone, Debug)]
enum LibraryDrag {
    BrushSwipe(SwipeDrag<u32>),
    SetSwipe(SwipeDrag<SetKey>),
    BrushReorder {
        reorder: ReorderDrag<u32>, from_index: Option<usize>, label: String,
        source_set: Option<SetKey>, copy: bool, pulled: bool,
        drop: Option<LibraryDrop>, spring: Option<SetKey>,
    },
    SetReorder {
        reorder: ReorderDrag<SetKey>, from_index: usize, label: String, horizontal: bool,
        drop: Option<LibraryDrop>,
    },
}

#[derive(Clone, Debug)]
struct NarrowChipCache { key: u64, recent_x: f32, recent_w: f32, spans: Vec<(f32, f32)>, plus_x: f32, total_width: f32 }

pub(crate) struct BrushLibraryHost {
    pub(crate) sets_scroll: ScrollView,
    pub(crate) rows_scroll: ScrollView,
    pub(crate) chips_scroll: ScrollView,
    pub(crate) search_open: bool,
    search: TextField,
    rename: TextField,
    renaming_set: Option<SetKey>,
    brush_swipe: SwipeReveal<u32>,
    set_swipe: SwipeReveal<SetKey>,
    visible_swatches: RefCell<Vec<u32>>,
    row_rects: RefCell<Vec<(usize, u32, Rect)>>,
    set_rects: RefCell<Vec<(usize, SetKey, Rect)>>,
    narrow_chips: RefCell<Option<NarrowChipCache>>,
    panel_bounds: Cell<Rect>,
    list_bounds: Cell<Rect>,
    pending_chip_reveal: Cell<bool>,
    revealed_chip_offset: Cell<Option<(f32, f32)>>,
    pending_set_reveal: Cell<Option<SetKey>>,
    revealed_set_offset: Cell<Option<(f32, f32)>>,
    pending_row_reveal: Cell<bool>,
    revealed_row_offset: Cell<Option<(f32, f32)>>,
    mount: Cell<Option<MountId>>,
    scroll_by_source: HashMap<LibrarySource, f32>,
    open_family: Option<Option<layer_ui::BrushSetFamily>>,
    last_source: Option<LibrarySource>,
    drag: Option<LibraryDrag>,
}

impl Default for BrushLibraryHost {
    fn default() -> Self {
        Self {
            sets_scroll: ScrollView::new(OverlayScroll::BrushLibrarySets.key()),
            rows_scroll: ScrollView::new(OverlayScroll::BrushLibraryRows.key()),
            chips_scroll: ScrollView::new(OverlayScroll::BrushLibraryChips.key()),
            search_open: false,
            search: TextField::new(TextFieldKind::Search),
            rename: TextField::new(TextFieldKind::Text),
            renaming_set: None,
            brush_swipe: SwipeReveal::default(),
            set_swipe: SwipeReveal::default(),
            visible_swatches: RefCell::new(Vec::new()),
            row_rects: RefCell::new(Vec::new()),
            set_rects: RefCell::new(Vec::new()),
            narrow_chips: RefCell::new(None),
            panel_bounds: Cell::new(Rect::ZERO),
            list_bounds: Cell::new(Rect::ZERO),
            pending_chip_reveal: Cell::new(false),
            revealed_chip_offset: Cell::new(None),
            pending_set_reveal: Cell::new(None),
            revealed_set_offset: Cell::new(None),
            pending_row_reveal: Cell::new(false),
            revealed_row_offset: Cell::new(None),
            mount: Cell::new(None),
            scroll_by_source: HashMap::new(),
            open_family: None,
            last_source: None,
            drag: None,
        }
    }
}

impl BrushLibraryHost {
    pub(crate) fn scroll_views(&self) -> [&ScrollView; 3] { [&self.sets_scroll, &self.rows_scroll, &self.chips_scroll] }
    pub(crate) fn scroll_views_mut(&mut self) -> [&mut ScrollView; 3] {
        self.flush_reveals();
        [&mut self.sets_scroll, &mut self.rows_scroll, &mut self.chips_scroll]
    }
    pub(crate) fn flush_reveals(&mut self) {
        if let Some((offset, max)) = self.revealed_chip_offset.take() {
            self.chips_scroll.sync_offset(offset, Some(max));
        }
        if let Some((offset, max)) = self.revealed_set_offset.take() {
            self.sets_scroll.sync_offset(offset, Some(max));
        }
        if let Some((offset, max)) = self.revealed_row_offset.take() {
            self.rows_scroll.sync_offset(offset, Some(max));
        }
    }
    pub(crate) fn is_swatch_visible(&self, id: u32) -> bool { self.visible_swatches.borrow().contains(&id) }
    pub(crate) fn has_active_drag(&self) -> bool { self.drag.is_some() }
    pub(crate) fn search_field(&self) -> &TextField { &self.search }

    fn field_for_node(&self, node: NodeId) -> Option<LibraryItem> {
        if item_node(LibraryItem::Search, FormTarget::Field) == Some(node) && self.search.is_open() { return Some(LibraryItem::Search); }
        if item_node(LibraryItem::SetRename, FormTarget::Field) == Some(node) && self.rename.is_open() { return Some(LibraryItem::SetRename); }
        None
    }

    pub(crate) fn active_field(&self, node: NodeId) -> Option<&TextField> {
        match self.field_for_node(node)? { LibraryItem::Search => Some(&self.search), _ => Some(&self.rename) }
    }

    pub(crate) fn active_field_mut(&mut self, node: NodeId) -> Option<&mut TextField> {
        match self.field_for_node(node)? { LibraryItem::Search => Some(&mut self.search), _ => Some(&mut self.rename) }
    }

    fn field_mut(&mut self, item: LibraryItem) -> &mut TextField {
        if item == LibraryItem::Search { &mut self.search } else { &mut self.rename }
    }

    pub(crate) fn save_scroll_for_brush(&mut self) {
        if let Some(source) = self.last_source.clone() {
            self.scroll_by_source.insert(source, self.rows_scroll.offset_y());
        }
    }

    fn close_all_swipes(&mut self) -> bool { self.brush_swipe.close() | self.set_swipe.close() }

    fn drag_cursor_default(&self) -> CursorIcon {
        match &self.drag {
            Some(LibraryDrag::BrushReorder { .. } | LibraryDrag::SetReorder { .. }) => CursorRole::Handle { lifted: true }.icon(),
            _ => CursorIcon::Default,
        }
    }

    pub(crate) fn sync(&mut self, view: Option<&BrushSettingsView>, focused: Option<NodeId>, font_size: f32, scale: f32) {
        self.flush_reveals();
        let Some(view) = view else {
            self.open_family = None;
            self.scroll_by_source.clear();
            self.last_source = None;
            self.sets_scroll.sync_offset(0.0, None);
            self.rows_scroll.sync_offset(0.0, None);
            self.chips_scroll.sync_offset(0.0, None);
            self.pending_chip_reveal.set(false);
            self.revealed_chip_offset.set(None);
            self.pending_set_reveal.set(None);
            self.revealed_set_offset.set(None);
            self.pending_row_reveal.set(false);
            self.revealed_row_offset.set(None);
            self.panel_bounds.set(Rect::ZERO);
            self.list_bounds.set(Rect::ZERO);
            self.search_open = false;
            self.search.close();
            self.rename.close();
            self.renaming_set = None;
            self.drag = None;
            self.visible_swatches.borrow_mut().clear();
            return;
        };
        let Some(lib) = view.library.as_deref() else {
            self.save_scroll_for_brush();
            self.search_open = false;
            self.search.close();
            self.rename.close();
            self.renaming_set = None;
            self.drag = None;
            self.visible_swatches.borrow_mut().clear();
            return;
        };
        let reveal = match (self.open_family, lib.family) {
            (None, _) => true,
            (Some(prev), Some(next)) => prev != Some(next),
            (Some(_), None) => false,
        };
        self.open_family = Some(lib.family);
        if !lib.search_query.is_empty() {
            self.search_open = true;
        }
        let search_node = item_node(LibraryItem::Search, FormTarget::Field);
        if !self.search.is_open() || (focused != search_node && self.search.value() != lib.search_query) {
            self.search.open(&lib.search_query, font_size, scale);
        }
        if let Some(node) = search_node { self.search.set_node(node); }
        self.search.set_scale(scale);

        let mut started_rename = None;
        if lib.renaming_set != self.renaming_set {
            self.renaming_set = lib.renaming_set;
            if let Some(set) = lib.renaming_set {
                let initial = lib.sets.iter().find(|s| s.key == set).map_or(lib.set_title.as_ref(), |s| s.label.as_ref());
                self.rename.open(initial, font_size, scale);
                started_rename = Some(set);
            } else {
                self.rename.close();
            }
        }
        if let Some(node) = item_node(LibraryItem::SetRename, FormTarget::Field) { self.rename.set_node(node); }
        self.rename.set_scale(scale);

        if self.last_source.as_ref() != Some(&lib.source) {
            if let Some(prev) = self.last_source.clone() {
                self.scroll_by_source.insert(prev, self.rows_scroll.offset_y());
            }
            let restored = self.scroll_by_source.get(&lib.source).copied().unwrap_or(0.0);
            self.rows_scroll.sync_offset(restored, None);
            self.last_source = Some(lib.source.clone());
        }
        if reveal {
            if let Some(selected) = lib.sets.iter().find(|s| s.selected) {
                self.pending_set_reveal.set(Some(selected.key));
            }
            self.pending_chip_reveal.set(true);
            self.pending_row_reveal.set(true);
        }
        if let Some(set) = started_rename {
            self.pending_set_reveal.set(Some(set));
            self.pending_chip_reveal.set(true);
        }
        self.brush_swipe.close_unless(|id, _| lib.brushes.iter().any(|b| b.id == *id));
        self.set_swipe.close_unless(|set, _| lib.sets.iter().any(|s| s.key == *set));
    }

    pub(crate) fn initial_focus_node(view: &BrushSettingsView) -> Option<NodeId> {
        let lib = view.library.as_deref()?;
        if let Some(row) = lib.brushes.iter().find(|r| r.highlighted || r.active) {
            return item_node(LibraryItem::Brush(row.id), FormTarget::Activate);
        }
        if let Some(set) = lib.active_set() {
            return item_node(LibraryItem::Set(set), FormTarget::Activate);
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        panel_bounds: Rect, rect: Rect, view: &BrushSettingsView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let Some(lib) = view.library.as_deref() else { return };
        self.mount.set(out.mount_id(&mount.owner()));
        self.panel_bounds.set(panel_bounds);
        self.list_bounds.set(Rect::ZERO);
        self.row_rects.borrow_mut().clear();
        self.set_rects.borrow_mut().clear();
        self.visible_swatches.borrow_mut().clear();
        if view.narrow || view.phone {
            let layout = LibraryNarrowLayout::compute(rect, theme);
            self.paint_narrow_chips(frame_ctx, out, mount, layout.strip_viewport, lib, loc, theme);
            self.paint_main_pane(frame_ctx, out, mount, layout.main, lib, loc, theme, true);
        } else {
            let layout = LibraryDesktopLayout::compute(rect, theme);
            self.paint_desktop_sets(frame_ctx, out, mount, layout.sets_viewport, lib, loc, theme);
            self.paint_main_pane(frame_ctx, out, mount, layout.main, lib, loc, theme, false);
        }
        self.paint_drag_overlay(out, theme);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_desktop_sets(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let m = &theme.metrics;
        let pad_x = m.drawer.padding;
        let row_h = m.drawer.set_row_height;
        let row_gap = m.drawer.set_row_gap;
        let stride = row_h + row_gap;
        let fixed = fixed_set_prefix(lib);
        let tail_len = lib.sets.len().saturating_sub(fixed);
        let sets_list = VirtualList::new(tail_len, stride, row_h);
        let top_pad = m.drawer.padding;
        let recent_rel_y = top_pad + fixed as f32 * stride;
        let sets_rel_y = top_pad + (fixed + 1) as f32 * stride;
        let new_rel_y = top_pad + (lib.sets.len() + 1) as f32 * stride + row_gap;
        let content_h = new_rel_y + row_h + m.drawer.padding;
        let mut offset_y = self.sets_scroll.offset_y();
        self.pending_chip_reveal.set(false);
        if let Some(target) = self.pending_set_reveal.take()
            && vp.height > 0.0
            && let Some(idx) = lib.sets.iter().position(|s| s.key == target)
        {
            let max = (content_h - vp.height).max(0.0);
            let slot = if idx < fixed { idx } else { idx + 1 };
            let y = top_pad + slot as f32 * stride;
            let delta = ctk::widget::reveal_delta(y, row_h, offset_y, vp.height);
            offset_y = (offset_y + delta).clamp(0.0, max);
            self.revealed_set_offset.set(Some((offset_y, max)));
        }
        let area = DialogScrollArea {
            pool: &frame_ctx.state().allocator, key: PropertyTarget::Scroll(OverlayScroll::BrushLibrarySets.key()),
            class: CapyClass, viewport: vp, content_height: content_h, scrollbars: frame_ctx.frame().scrollbars,
        };
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key()));
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let (recent_label, new_set_label) = (
            loc.text(MessageId::BRUSH_LIBRARY_RECENT), loc.text(MessageId::BRUSH_LIBRARY_NEW_SET),
        );
        let row_cursor = self.drag_cursor_default();
        self.sets_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            let row_w = (vp.width - pad_x * 2.0).max(0.0);
            let row_y = |idx: usize| vp.y + top_pad + (idx + usize::from(idx >= fixed)) as f32 * stride;
            let recent_r = Rect::new(vp.x + pad_x, vp.y + recent_rel_y, row_w, row_h);
            let recent_selected = matches!(lib.source, LibrarySource::Recent);
            if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::Recent, &recent_label, recent_r, vp, in_scroll_hit_range(recent_r.translate(0.0, -offset_y), vp), recent_selected, || recent_a11y(&recent_label, recent_r, recent_selected)) {
                with_scroll_top_fade(out, recent_r, vp, offset_y, |out| {
                    paint_library_set_row(out, theme, recent_r, "layer-star-symbolic", &recent_label, None, st, false, false, false);
                });
            }

            let visible = sets_list.rows(sets_rel_y - offset_y, vp.height);
            let fixed_vis = fixed > 0 && in_scroll_hit_range(Rect::new(vp.x + pad_x, row_y(0), row_w, row_h).translate(0.0, -offset_y), vp);
            if fixed > 0 && !fixed_vis && out.declares_a11y() {
                let r = Rect::new(vp.x + pad_x, row_y(0), row_w, row_h);
                if let Some(node) = item_node(LibraryItem::Set(lib.sets[0].key), FormTarget::Activate) {
                    out.a11y_owned_scrolled(Some(dialog), node, owner, r, vp, || set_row_a11y(&lib.sets[0], 0, lib.sets.len(), fixed, r, loc));
                }
            }
            for idx in (0..usize::from(fixed_vis)).chain(visible.clone().map(|rel| rel + fixed)) {
                let set = &lib.sets[idx];
                let row_r = Rect::new(vp.x + pad_x, row_y(idx), row_w, row_h);
                if let Some((world, _)) = out.resolve_hit_rect(row_r) { self.set_rects.borrow_mut().push((idx, set.key, world)); }
                if lib.renaming_set == Some(set.key) && self.rename.is_open() {
                    let st = Interaction::NONE.with(Interaction::SELECTED, set.selected);
                    with_scroll_top_fade(out, row_r, vp, offset_y, |out| {
                        paint_library_set_row(out, theme, row_r, set.icon, "", None, st, false, false, false);
                        let field_r = library_set_rename_field_rect(theme, row_r);
                        self.paint_rename_field(out, mount, field_r, vp, lib, loc, theme);
                    });
                    continue;
                }
                let presented = self.set_swipe.presented(out, &set.key, ctk::settle::CAROUSEL_SPRING);
                let swipe_off = paint_swipe_tray(
                    out, mount, theme, dialog, row_r, &set.swipe_actions, presented,
                    |ai| LibraryItem::SetSwipeAction(set.key, ai as u8),
                );
                let shifted = row_r.translate(-swipe_off, 0.0);
                let lifted = matches!(&self.drag, Some(LibraryDrag::SetReorder { reorder, .. }) if *reorder.source() == set.key);
                let drop_into = matches!(&self.drag, Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::IntoSet { set: s }), .. }) if *s == set.key);
                let (hit, node) = mount.form_hit(form_part(LibraryItem::Set(set.key), FormTarget::Activate), &set.label);
                let st = bind_interactive_row(out, owner, dialog, hit, node, shifted, vp, row_cursor, || set_row_a11y(set, idx, lib.sets.len(), fixed, shifted, loc))
                    .with(Interaction::SELECTED, set.selected);
                with_scroll_top_fade(out, row_r, vp, offset_y, |out| {
                    let paint_inner = |out: &mut CapyPaintCtx<'_>| {
                        paint_library_set_row(out, theme, shifted, set.icon, &set.label, Some(set.count), st, lifted, set.highlighted || drop_into, drop_into);
                    };
                    if swipe_off > 0.0 { out.with_clip(row_r, Radii::ZERO, paint_inner); } else { paint_inner(out); }
                });
                if let Some(LibraryDrag::SetReorder { drop: Some(LibraryDrop::SetSlot { target, slot }), .. }) = &self.drag && *target == set.key {
                    paint_layer_drop_hint(out, theme, row_r, row_r, drop_position(slot.after));
                }
            }
            emit_offscreen_a11y(out, owner, dialog, vp, tail_len, &visible, |rel| {
                let idx = rel + fixed;
                let set = &lib.sets[idx];
                let r = Rect::new(vp.x + pad_x, row_y(idx), row_w, row_h);
                (item_node(LibraryItem::Set(set.key), FormTarget::Activate), r, set_row_a11y(set, idx, lib.sets.len(), fixed, r, loc))
            });

            let new_r = Rect::new(vp.x + pad_x, vp.y + new_rel_y, row_w, row_h);
            if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::NewSet, &new_set_label, new_r, vp, in_scroll_hit_range(new_r.translate(0.0, -offset_y), vp), false, || ctk::a11y::action_button(new_set_label.as_ref(), new_r)) {
                with_scroll_top_fade(out, new_r, vp, offset_y, |out| {
                    paint_library_set_row(out, theme, new_r, "layer-plus-symbolic", &new_set_label, None, st, false, false, false);
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rename_field(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        field_r: Rect, clip: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let rename_tip = loc.text(MessageId::BRUSH_MENU_RENAME);
        let (hit, node) = mount.form_hit(form_part(LibraryItem::SetRename, FormTarget::Field), &rename_tip);
        let world = MountedControl { hit, spec: MountedFocus::Text.control(node, CursorIcon::Text), shape: MountedHitShape::Rect }
            .bind(out, owner, field_r, clip);
        let st = out.interaction_for_owned(&owner, &hit, Some(node));
        let val = self.rename.value();
        let err = lib.set_name_check.as_ref().and_then(|c| c.error(&val));
        self.rename.set_node(node);
        self.rename.place(world);
        TextFieldView { class: CapyTextInput::Field, field: &self.rename, rect: field_r, state: st, placeholder: None, invalid: err.is_some() }
            .paint(out, theme);
        if let Some(error) = err { paint_library_error_pill(out, theme, field_r, error, clip.width); }
        if out.declares_a11y() {
            let bounds = world.unwrap_or(field_r);
            out.a11y_owned_scrolled(Some(dialog), node, owner, field_r, clip, || self.rename.accessibility("brush-library-set-rename", &lib.set_title, bounds, err.is_some()));
            out.a11y_owned_scrolled(Some(node), ctk::a11y::text_run_id(node), owner, field_r, clip, || self.rename.text_run(bounds));
        }
    }

    fn narrow_chip_metrics(&self, out: &CapyPaintCtx<'_>, theme: &CapyTheme, recent_label: &str, lib: &layer_ui::BrushLibraryView) -> NarrowChipCache {
        let dr = &theme.metrics.drawer;
        let fixed = fixed_set_prefix(lib);
        let mut key = hash_key((
            recent_label,
            fixed,
            lib.sets.len(),
            theme.metrics.typography.body.size.to_bits(),
            dr.chip_strip_height.to_bits(),
            dr.chip_gap.to_bits(),
            dr.chip_pad_x.to_bits(),
            dr.plus_chip_width.to_bits(),
        ));
        for set in &lib.sets { key = hash_key((key, set.key, set.label.as_ref())); }
        if let Some(cached) = self.narrow_chips.borrow().as_ref().filter(|c| c.key == key) { return cached.clone(); }
        let mut x = 0.0;
        let mut spans = Vec::with_capacity(lib.sets.len());
        for set in &lib.sets[..fixed] {
            let w = narrow_chip_width(out, theme, &set.label);
            spans.push((x, w));
            x += w + dr.chip_gap;
        }
        let recent_x = x;
        let recent_w = narrow_chip_width(out, theme, recent_label);
        x += recent_w + dr.chip_gap;
        for set in &lib.sets[fixed..] {
            let w = narrow_chip_width(out, theme, &set.label);
            spans.push((x, w));
            x += w + dr.chip_gap;
        }
        let built = NarrowChipCache { key, recent_x, recent_w, spans, plus_x: x, total_width: (x + dr.plus_chip_width).max(0.0) };
        *self.narrow_chips.borrow_mut() = Some(built.clone());
        built
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_narrow_chips(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let dr = &theme.metrics.drawer;
        let fixed = fixed_set_prefix(lib);
        let (recent_label, new_set_label) = (loc.text(MessageId::BRUSH_LIBRARY_RECENT), loc.text(MessageId::BRUSH_LIBRARY_NEW_SET));
        let chips = self.narrow_chip_metrics(out, theme, &recent_label, lib);
        let mut offset_x = self.chips_scroll.offset_y();
        self.pending_set_reveal.set(None);
        if self.pending_chip_reveal.replace(false) && vp.width > 0.0 {
            let target = if matches!(lib.source, LibrarySource::Recent) {
                Some((chips.recent_x, chips.recent_w))
            } else {
                lib.sets.iter().position(|s| s.selected).and_then(|idx| chips.spans.get(idx).copied())
            };
            if let Some((x, w)) = target {
                let max = (chips.total_width - vp.width).max(0.0);
                let delta = ctk::widget::reveal_delta(x, w, offset_x, vp.width);
                offset_x = (offset_x + delta).clamp(0.0, max);
                self.revealed_chip_offset.set(Some((offset_x, max)));
            }
        }
        let (vis_min, vis_max) = (offset_x - dr.chip_gap, offset_x + vp.width + dr.chip_gap);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryChips.key()));
        let guard = out.begin_scroll(
            &frame_ctx.state().allocator,
            ScrollSpec {
                key: PropertyTarget::Scroll(OverlayScroll::BrushLibraryChips.key()),
                viewport: vp, content_height: chips.total_width, offset_y: offset_x, axis: GestureAxis::Horizontal,
            },
            |_, _| scroll_hit,
        );
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let recent_r = Rect::new(vp.x + chips.recent_x, vp.y, chips.recent_w, vp.height);
        let recent_selected = matches!(lib.source, LibrarySource::Recent);
        if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::Recent, &recent_label, recent_r, vp, chips.recent_x + chips.recent_w >= vis_min && chips.recent_x <= vis_max, recent_selected, || recent_a11y(&recent_label, recent_r, recent_selected)) {
            paint_library_button(out, theme, CapyButton::Chip, recent_r, Some(&recent_label), None, st);
        }

        let first = chips.spans.partition_point(|&(x, w)| x + w < vis_min);
        let mut vis_end = first;
        while vis_end < chips.spans.len() && chips.spans[vis_end].0 <= vis_max {
            let idx = vis_end;
            vis_end += 1;
            let ((sx, sw), set) = (chips.spans[idx], &lib.sets[idx]);
            let r = Rect::new(vp.x + sx, vp.y, sw, vp.height);
            if let Some((world, _)) = out.resolve_hit_rect(r) { self.set_rects.borrow_mut().push((idx, set.key, world)); }
            let (hit, node) = mount.form_hit(form_part(LibraryItem::Set(set.key), FormTarget::Activate), &set.label);
            let st = bind_interactive_row(out, owner, dialog, hit, node, r, vp, self.drag_cursor_default(), || set_row_a11y(set, idx, lib.sets.len(), fixed, r, loc))
                .with(Interaction::SELECTED, set.selected);
            paint_library_button(out, theme, CapyButton::Chip, r, Some(&set.label), None, st);
        }
        emit_offscreen_a11y(out, owner, dialog, vp, lib.sets.len(), &(first..vis_end), |idx| {
            let ((sx, sw), set) = (chips.spans[idx], &lib.sets[idx]);
            let r = Rect::new(vp.x + sx, vp.y, sw, vp.height);
            (item_node(LibraryItem::Set(set.key), FormTarget::Activate), r, set_row_a11y(set, idx, lib.sets.len(), fixed, r, loc))
        });

        let plus_r = Rect::new(vp.x + chips.plus_x, vp.y, dr.plus_chip_width, vp.height);
        if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::NewSet, &new_set_label, plus_r, vp, chips.plus_x + dr.plus_chip_width >= vis_min && chips.plus_x <= vis_max, false, || ctk::a11y::action_button(new_set_label.as_ref(), plus_r)) {
            paint_library_button(out, theme, CapyButton::Chip, plus_r, None, Some("layer-plus-symbolic"), st);
        }
        out.end_scroll(guard);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_main_pane(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme, narrow: bool,
    ) {
        let layout = LibraryMainLayout::compute(
            rect,
            theme,
            narrow && lib.renaming_set.is_some() && self.rename.is_open(),
            lib.vector_modes.len(),
        );
        if let Some(bar_r) = layout.rename_bar {
            let field_r = library_narrow_rename_field_rect(theme, bar_r);
            self.paint_rename_field(out, mount, field_r, bar_r, lib, loc, theme);
        }
        if let Some(bar_r) = layout.vector_modes_bar {
            let (owner, dialog) = (mount.owner(), mount.dialog());
            for (idx, mode) in lib.vector_modes.iter().enumerate() {
                let r = LibraryMainLayout::vector_mode_rect(bar_r, theme, idx);
                let (hit, node) = mount.form_hit(form_part(LibraryItem::VectorMode(idx as u8), FormTarget::Activate), &mode.label);
                let st = MountedButton { hit, node, enabled: mode.enabled }
                    .bind(out, owner, r, ButtonParent::Node(dialog), || {
                        let mut n = ctk::a11y::action_button(mode.label.as_ref(), r);
                        if mode.selected { n.set_selected(true); }
                        n
                    })
                    .with(Interaction::SELECTED, mode.selected);
                paint_library_set_row(out, theme, r, mode.icon, &mode.label, None, st, false, false, false);
            }
        }
        layout.paint_divider(out, theme);
        self.paint_brush_list(frame_ctx, out, mount, layout.list_viewport, lib, loc, theme);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_brush_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        self.list_bounds.set(out.resolve_hit_rect(vp).map_or(vp, |(world, _)| world));
        if lib.brushes.is_empty() {
            let msg = match &lib.source {
                LibrarySource::Set { .. } => loc.text(MessageId::BRUSH_LIBRARY_EMPTY_SET),
                LibrarySource::Search { .. } => loc.text(MessageId::BRUSH_LIBRARY_NO_MATCHES),
                LibrarySource::Recent => loc.text(MessageId::BRUSH_LIBRARY_RECENT_EMPTY),
            };
            let empty = LibraryEmptyLayout::compute(out, theme, vp, &msg);
            empty.paint_message(out, theme, &msg);
            return;
        }

        let row_gap = theme.metrics.drawer.brush_row_gap;
        let (pad_x, pad_y) = (theme.metrics.drawer.padding, theme.metrics.drawer.padding);
        let row_w = (vp.width - pad_x * 2.0).max(0.0);
        let row_h = brush_library_row_height(theme, row_w);
        let list = VirtualList::new(lib.brushes.len(), row_h + row_gap, row_h);
        let state = frame_ctx.state();
        let generation = frame_ctx.frame().snapshot.map_or(0, |s| s.brush.toolbar_context_generation);
        let list_node = ctk::a11y::keyed_node(FloatingPanelId::BrushSettings.node().0, "brush-library-list");
        if out.declares_a11y() {
            out.a11y_owned(Some(dialog), list_node, owner, || container_node(Role::List, "brush-library-list", lib.set_title.as_ref(), ak_rect(vp), Vec::new()));
        }
        let content_h = list.height() + pad_y * 2.0;
        let mut offset_y = self.rows_scroll.offset_y();
        if self.pending_row_reveal.replace(false)
            && vp.height > 0.0
            && let Some(idx) = lib.brushes.iter().position(|b| b.active)
        {
            let max = (content_h - vp.height).max(0.0);
            let y = pad_y + idx as f32 * (row_h + row_gap);
            let delta = ctk::widget::reveal_delta(y, row_h, offset_y, vp.height);
            offset_y = (offset_y + delta).clamp(0.0, max);
            self.revealed_row_offset.set(Some((offset_y, max)));
        }
        let area = DialogScrollArea {
            pool: &state.allocator, key: PropertyTarget::Scroll(OverlayScroll::BrushLibraryRows.key()),
            class: CapyClass, viewport: vp, content_height: content_h, scrollbars: frame_ctx.frame().scrollbars,
        };
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key()));
        let edit_tip = layer_ui::CommandId::EditBrush.localized_label(loc);
        let (can_reorder, row_cursor) = (lib.active_set().is_some(), self.drag_cursor_default());

        self.rows_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            let visible = list.rows(pad_y - offset_y, vp.height);
            for idx in visible.clone() {
                let row = &lib.brushes[idx];
                self.visible_swatches.borrow_mut().push(row.id);
                if state.panels.shared.brush_swatch_needs_request(row.id, generation) {
                    let mut reqs = state.requested_brush_swatches.borrow_mut();
                    if !reqs.contains(&row.id) { reqs.push(row.id); }
                }
                let row_r = list.row(row_w, idx).translate(vp.x + pad_x, vp.y + pad_y);
                if let Some((world, _)) = out.resolve_hit_rect(row_r) { self.row_rects.borrow_mut().push((idx, row.id, world)); }
                let presented = self.brush_swipe.presented(out, &row.id, ctk::settle::CAROUSEL_SPRING);
                let swipe_off = paint_swipe_tray(
                    out, mount, theme, list_node, row_r, &row.swipe_actions, presented,
                    |ai| LibraryItem::BrushSwipeAction(row.id, ai as u8),
                );
                let tip_text = row.source_file.as_deref().map_or_else(|| row.label.to_string(), |f| format!("{} · {f}", row.label));
                let (row_hit, row_node) = mount.form_hit(form_part(LibraryItem::Brush(row.id), FormTarget::Activate), &tip_text);
                let row_st = out.interaction_for_owned(&owner, &row_hit, Some(row_node))
                    .with(Interaction::SELECTED, row.active);
                let (chev_hit, chev_node) = mount.form_hit(form_part(LibraryItem::BrushChevron(row.id), FormTarget::Activate), &edit_tip);
                let chev_st = out.interaction_for_owned(&owner, &chev_hit, Some(chev_node));
                let lifted = matches!(&self.drag, Some(LibraryDrag::BrushReorder { reorder, .. }) if *reorder.source() == row.id);
                let swatch = state.panels.shared.brush_swatch(row.id);
                let erase_cutout = is_eraser_library(lib)
                    && !matches!(swatch, Some(layer_ui_kit::components::controls::BrushSwatchTexture::Bundled(_)) if row.tool == layer_ui::Tool::Eraser);
                let layout = with_scroll_top_fade(out, row_r, vp, offset_y, |out| {
                    paint_brush_preview_row(out, theme, BrushPreviewRowSpec {
                        key: hash_key(("brush-library-row", row.id)), rect: row_r, icon: row.icon, label: &row.label,
                        swatch, erase_cutout, changed: row.changed, unavailable: false, state: row_st,
                        library: Some(BrushLibraryRowSpec {
                            subtitle: row.location.as_deref().unwrap_or(""), own: row.own, pinned: row.pinned,
                            accent_ring: row.highlighted,
                            chevron: (row.active && swipe_off == 0.0).then_some(chev_st),
                            swipe_offset: swipe_off, lifted,
                        }),
                    })
                });
                let body_hit_r = row_r.translate(-swipe_off, 0.0).intersect(row_r);
                let _ = bind_interactive_row(out, owner, list_node, row_hit, row_node, body_hit_r, vp, row_cursor, || brush_row_a11y(row, idx, lib.brushes.len(), can_reorder, body_hit_r, edit_tip.as_ref(), loc));
                if let Some(chev_r) = layout.chevron_rect {
                    MountedButton { hit: chev_hit, node: chev_node, enabled: true }
                        .bind(out, owner, chev_r, ButtonParent::Node(list_node), || ctk::a11y::action_button(edit_tip.as_ref(), chev_r));
                }
                if let Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::BrushSlot { row_id, slot, .. }), .. }) = &self.drag && *row_id == row.id {
                    paint_layer_drop_hint(out, theme, row_r, row_r, drop_position(slot.after));
                }
            }
            emit_offscreen_a11y(out, owner, list_node, vp, lib.brushes.len(), &visible, |idx| {
                let row = &lib.brushes[idx];
                let r = list.row(row_w, idx).translate(vp.x + pad_x, vp.y + pad_y);
                (item_node(LibraryItem::Brush(row.id), FormTarget::Activate), r, brush_row_a11y(row, idx, lib.brushes.len(), can_reorder, r, edit_tip.as_ref(), loc))
            });
        });
    }

    fn paint_drag_overlay(&self, out: &mut CapyPaintCtx<'_>, theme: &CapyTheme) {
        let (pos, label) = match &self.drag {
            Some(LibraryDrag::BrushReorder { reorder, label, pulled, .. }) if !*pulled => (reorder.point(), label.as_str()),
            Some(LibraryDrag::SetReorder { reorder, label, .. }) => (reorder.point(), label.as_str()),
            _ => return,
        };
        paint_library_drag_overlay(out, theme, pos, label);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_swipe_tray(
    out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
    theme: &CapyTheme, parent: NodeId, row_r: Rect, actions: &[BrushSwipeAction], presented: f32,
    item_for: impl Fn(usize) -> LibraryItem,
) -> f32 {
    let policy = BrushSwipePolicy::for_actions(actions, row_r.width);
    let swipe_off = policy.offset(0.0, -presented);
    let tray = SwipeTray::new(row_r, policy.reveal_width(), swipe_off, actions.len());
    if tray.is_shown() {
        let owner = mount.owner();
        for (ai, sa) in actions.iter().enumerate() {
            let vis = tray.visible_slot(ai);
            if vis.is_empty() { continue; }
            let (hit, node) = mount.form_hit(form_part(item_for(ai), FormTarget::Activate), sa.label.as_ref());
            let st = MountedButton { hit, node, enabled: sa.enabled }
                .bind(out, owner, vis, ButtonParent::Node(parent), || ctk::a11y::action_button(sa.label.as_ref(), vis));
            tray.paint(out, theme, ai, sa.label.as_ref(), swipe_tone(sa.tone), st);
        }
    }
    swipe_off
}

#[allow(clippy::too_many_arguments)]
fn bind_scrolled_button(
    out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
    item: LibraryItem, label: &str, rect: Rect, vp: Rect, visible: bool, selected: bool,
    make_node: impl FnOnce() -> accesskit::Node,
) -> Option<Interaction> {
    let (owner, dialog) = (mount.owner(), mount.dialog());
    if visible {
        let (hit, node) = mount.form_hit(form_part(item, FormTarget::Activate), label);
        return Some(MountedButton { hit, node, enabled: true }.bind(out, owner, rect, ButtonParent::Node(dialog), make_node).with(Interaction::SELECTED, selected));
    }
    if out.declares_a11y() && let Some(node) = item_node(item, FormTarget::Activate) {
        out.a11y_owned_scrolled(Some(dialog), node, owner, rect, vp, make_node);
    }
    None
}

fn emit_offscreen_a11y(
    out: &mut CapyPaintCtx<'_>, owner: ComponentKey, parent: NodeId, vp: Rect, len: usize,
    visible: &std::ops::Range<usize>, make: impl Fn(usize) -> (Option<NodeId>, Rect, accesskit::Node),
) {
    if !out.declares_a11y() { return; }
    for idx in 0..len.min(64) {
        if visible.contains(&idx) { continue; }
        let (node, rect, built) = make(idx);
        if let Some(node) = node { out.a11y_owned_scrolled(Some(parent), node, owner, rect, vp, || built); }
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_interactive_row(
    out: &mut CapyPaintCtx<'_>, owner: ComponentKey, parent: NodeId, hit: LocalHit, node: NodeId,
    rect: Rect, clip: Rect, cursor: CursorIcon, make_node: impl FnOnce() -> accesskit::Node,
) -> Interaction {
    MountedControl { hit, spec: MountedFocus::Button.control(node, cursor), shape: MountedHitShape::Rect }.bind(out, owner, rect, clip);
    if out.declares_a11y() { out.a11y_owned(Some(parent), node, owner, make_node); }
    out.interaction_for_owned(&owner, &hit, Some(node))
}

fn recent_a11y(label: &str, rect: Rect, selected: bool) -> accesskit::Node {
    let mut n = labeled_node(Role::Button, "brush-library-recent", label, Some(rect));
    if selected { n.set_selected(true); }
    n
}

fn add_reorder_a11y(n: &mut accesskit::Node, index: usize, total: usize, loc: &Localizer) {
    if index > 0 {
        n.push_custom_action(CustomAction {
            id: A11Y_MOVE_UP,
            description: loc.text(MessageId::NATIVE_HEADER_MOVE_UP).to_string(),
        });
    }
    if index + 1 < total {
        n.push_custom_action(CustomAction {
            id: A11Y_MOVE_DOWN,
            description: loc.text(MessageId::NATIVE_HEADER_MOVE_DOWN).to_string(),
        });
    }
    if !n.custom_actions().is_empty() {
        n.add_action(Action::CustomAction);
    }
}

fn set_row_a11y(set: &layer_ui::LibrarySetRow, index: usize, total: usize, fixed: usize, rect: Rect, loc: &Localizer) -> accesskit::Node {
    let mut n = labeled_node(Role::Button, format!("brush-library-set-{}", set.key), &set.accessible_name, Some(rect));
    n.add_action(Action::ShowContextMenu);
    if index >= fixed {
        add_reorder_a11y(&mut n, index - fixed, total - fixed, loc);
    }
    if set.selected { n.set_selected(true); }
    n
}

fn brush_row_a11y(row: &LibraryBrushRow, index: usize, total: usize, can_reorder: bool, rect: Rect, edit_tip: &str, loc: &Localizer) -> accesskit::Node {
    let mut n = labeled_node(Role::ListItem, format!("brush-library-row-{}", row.id), &row.accessible_name, Some(rect));
    n.add_action(Action::Click);
    n.add_action(Action::Focus);
    n.add_action(Action::ShowContextMenu);
    if can_reorder { add_reorder_a11y(&mut n, index, total, loc); }
    if row.active {
        n.set_selected(true);
        n.set_description(edit_tip);
    }
    n
}

fn presented_snap<'a>(ctx: &'a CapyEventCtx<'_>) -> Option<&'a UiSnapshot> {
    ctx.layout().snapshot.as_deref().or(ctx.state().snapshot.as_deref())
}

fn latest_snap<'a>(ctx: &'a CapyEventCtx<'_>) -> Option<&'a UiSnapshot> {
    ctx.state().snapshot.as_deref().or(ctx.layout().snapshot.as_deref())
}

fn library_view(snap: Option<&UiSnapshot>) -> Option<&layer_ui::BrushLibraryView> {
    snap?.brush_settings.as_deref()?.library.as_deref()
}

fn external_tool_set_chip_at(ctx: &CapyEventCtx<'_>, pos: [f32; 2]) -> Option<SetKey> {
    let snap = presented_snap(ctx)?;
    let (routed, _) = ctx.hits().hit_path(pos, &[]).find(|(routed, _)| {
        ctx.parts().with_panel(routed.target, |_, part| matches!(part, PanelPart::ToolChoice { .. })) == Some(true)
    })?;
    let (panel, PanelPart::ToolChoice { action, .. }) = ctx.parts().panel(routed.target)? else { return None };
    snap.brush.tool_panels.view(panel, &snap.brush.tool_set).groups.iter().find(|g| g.action == action).and_then(|g| g.set_key())
}

fn open_library_menu(
    ctx: &CapyEventCtx<'_>, item: LibraryItem, model: ContextMenu, anchor: Rect, hit: Option<LocalHit>, node: Option<NodeId>,
) -> Update<AppIntent> {
    let opener = hit.map(|h| h.mount).or_else(|| ctx.state().brush_settings.library.mount.get()).map(|m| (m, node));
    let upd = Update::intent(MenuSource::Frozen(AppPopupKey::BrushLibrary { item }, Arc::new(model)).open(anchor, opener));
    match node { Some(n) => upd.with_focus(n), None => upd }
}

fn open_node_context_menu(ctx: &CapyEventCtx<'_>, lib: &layer_ui::BrushLibraryView, loc: &Localizer, node: NodeId) -> Option<Update<AppIntent>> {
    if let Some(row) = lib.brushes.iter().find(|r| item_node(LibraryItem::Brush(r.id), FormTarget::Activate) == Some(node))
        && let Some(menu) = lib.brush_menu(row.id, loc)
    {
        let anchor = ctx.state().brush_settings.library.row_rects.borrow().iter().find(|(_, id, _)| *id == row.id).map_or(Rect::ZERO, |(_, _, r)| *r);
        return Some(open_library_menu(ctx, LibraryItem::Brush(row.id), menu, anchor, None, Some(node)));
    }
    if let Some(set) = lib.sets.iter().find(|s| item_node(LibraryItem::Set(s.key), FormTarget::Activate) == Some(node))
        && let Some(menu) = lib.set_menu(set.key, loc)
    {
        let anchor = ctx.state().brush_settings.library.set_rects.borrow().iter().find(|(_, k, _)| *k == set.key).map_or(Rect::ZERO, |(_, _, r)| *r);
        return Some(open_library_menu(ctx, LibraryItem::Set(set.key), menu, anchor, None, Some(node)));
    }
    None
}

fn sync_spring_load(upd: &mut Update<AppIntent>, prev: Option<SetKey>, next: Option<SetKey>) {
    if prev != next {
        upd.push_intent(AppIntent::ScheduleLibrarySpringLoad(next));
    }
}

pub(crate) fn fire_set_spring_load(state: &mut HostState, set: SetKey) -> Option<UiAction> {
    match state.brush_settings.library.drag.as_mut() {
        Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::IntoSet { set: dest }), spring, .. }) if *dest == set => {
            *spring = None;
            Some(lib_action(BrushLibraryAction::SelectSet { set }))
        }
        _ => None,
    }
}

pub(crate) fn toggle_search(ctx: &mut CapyEventCtx<'_>, _snap: &UiSnapshot, view: &BrushSettingsView) -> Update<AppIntent> {
    let scale = ctx.layout().scale.max(0.5);
    let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
    let open = !ctx.state().brush_settings.library.search_open;
    let host = &mut ctx.state_mut().brush_settings.library;
    host.search_open = open;
    if open {
        if !host.search.is_open() {
            host.search.open("", font_size, scale);
        }
        let upd = Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: String::new() })))
            .with_rebuild()
            .with_ime_changed();
        return with_item_focus(upd, LibraryItem::Search, FormTarget::Field);
    }
    let had_query = view.library.as_deref().is_some_and(|lib| !lib.search_query.is_empty());
    let _ = host.search.set_text("");
    let mut upd = if had_query {
        Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: String::new() })))
    } else {
        Update::consumed()
    };
    if let Some(toggle) = crate::overlays::OverlayPart::Form(FormPart {
        item: DialogItem::Brush(BrushItem::SearchToggle),
        target: FormTarget::Activate,
    }).node() {
        upd = upd.with_focus(toggle);
    }
    upd.with_rebuild().with_ime_changed()
}

pub(crate) fn gesture_offers(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>, ev: &PointerEvent, _rect: Rect) -> Option<GestureOffers> {
    let FormPart { item: DialogItem::Brush(BrushItem::Library(item)), target: FormTarget::Activate } = part else { return None };
    let view = presented_snap(ctx)?.brush_settings.as_deref()?;
    let lib = view.library.as_deref()?;
    let set_fixed = |set| lib.sets.iter().position(|s| s.key == set).is_some_and(|i| i < fixed_set_prefix(lib));
    match item {
        LibraryItem::Brush(_) if !allows_drag_scroll(ev.source) => Some(GestureOffers::TAP | GestureOffers::DRAG),
        LibraryItem::Brush(_) => Some(GestureOffers::TAP | GestureOffers::HORIZONTAL | GestureOffers::HOLD_DRAG),
        LibraryItem::Set(set) if set_fixed(set) && allows_drag_scroll(ev.source) && !(view.narrow || view.phone) => Some(GestureOffers::TAP | GestureOffers::HORIZONTAL),
        LibraryItem::Set(set) if set_fixed(set) => Some(GestureOffers::TAP),
        LibraryItem::Set(_) if !allows_drag_scroll(ev.source) => Some(GestureOffers::TAP | GestureOffers::DRAG),
        LibraryItem::Set(_) if view.narrow || view.phone => Some(GestureOffers::TAP | GestureOffers::HOLD_DRAG),
        LibraryItem::Set(_) => Some(GestureOffers::TAP | GestureOffers::HORIZONTAL | GestureOffers::HOLD_DRAG),
        _ => None,
    }
}

pub(crate) fn activate_item(
    ctx: &mut CapyEventCtx<'_>, item: LibraryItem, target: FormTarget, hit: Option<LocalHit>, anchor: Rect,
) -> Option<Update<AppIntent>> {
    let snap = presented_snap(ctx)?;
    let view = snap.brush_settings.as_deref()?;
    let loc = &snap.settings.localization;
    let node = item_node(item, target);
    let act = |action: BrushLibraryAction| Some(Update::intent(AppIntent::from(lib_action(action))));
    match item {
        LibraryItem::Back => act(BrushLibraryAction::BackToLibrary),
        LibraryItem::Recent => {
            ctx.state_mut().brush_settings.library.search_open = false;
            act(BrushLibraryAction::SelectRecent)
        }
        LibraryItem::Set(set) => {
            let lib = view.library.as_deref()?;
            if lib.active_set() == Some(set) && let Some(menu) = lib.set_menu(set, loc) {
                Some(open_library_menu(ctx, item, menu, anchor, hit, node))
            } else {
                ctx.state_mut().brush_settings.library.search_open = false;
                act(BrushLibraryAction::SelectSet { set })
            }
        }
        LibraryItem::NewSet => act(BrushLibraryAction::NewSet { tool: view.library.as_deref()?.tool }),
        LibraryItem::VectorMode(idx) => {
            let mode = view.library.as_deref()?.vector_modes.get(idx as usize)?;
            Some(Update::intent(AppIntent::from(mode.action.clone())))
        }
        LibraryItem::BrushChevron(id) => {
            let action = open_brush_action(view.library.as_deref()?, id);
            ctx.state_mut().brush_settings.library.save_scroll_for_brush();
            Some(Update::intent(AppIntent::from(action)))
        }
        LibraryItem::BrushSwipeAction(id, index) => {
            let action = view.library.as_deref()?.brushes.iter().find(|r| r.id == id)?.swipe_actions.get(index as usize)?.action.clone();
            ctx.state_mut().brush_settings.library.brush_swipe.close();
            Some(Update::intent(AppIntent::from(action)).with_rebuild())
        }
        LibraryItem::SetSwipeAction(set, index) => {
            let action = view.library.as_deref()?.sets.iter().find(|r| r.key == set)?.swipe_actions.get(index as usize)?.action.clone();
            ctx.state_mut().brush_settings.library.set_swipe.close();
            Some(Update::intent(AppIntent::from(action)).with_rebuild())
        }
        LibraryItem::Brush(id) => {
            let lib = view.library.as_deref()?;
            let row = lib.brushes.iter().find(|r| r.id == id)?;
            if row.active {
                let action = open_brush_action(lib, id);
                ctx.state_mut().brush_settings.library.save_scroll_for_brush();
                return Some(Update::intent(AppIntent::from(action)));
            }
            Some(Update::intent(AppIntent::from(select_brush_action(lib, id))))
        }
        LibraryItem::Search | LibraryItem::SetRename => None,
    }
}

pub(crate) fn holds_row_menu(snap: &UiSnapshot, item: LibraryItem) -> bool {
    let Some(lib) = library_view(Some(snap)) else { return false };
    match item {
        LibraryItem::Brush(id) => lib.brushes.iter().any(|r| r.id == id),
        LibraryItem::Set(set) => lib.sets.iter().any(|s| s.key == set),
        _ => false,
    }
}

pub(crate) fn tooltip(view: &BrushSettingsView, item: LibraryItem, loc: &Localizer) -> Option<String> {
    let lib = view.library.as_deref();
    match item {
        LibraryItem::Back => Some(view.back_tooltip.to_string()),
        LibraryItem::Search => Some(loc.text(MessageId::BRUSH_LIBRARY_SEARCH).to_string()),
        LibraryItem::Recent => Some(loc.text(MessageId::BRUSH_LIBRARY_RECENT).to_string()),
        LibraryItem::NewSet => Some(loc.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string()),
        LibraryItem::VectorMode(idx) => lib.and_then(|l| l.vector_modes.get(idx as usize)).map(|m| m.label.to_string()),
        LibraryItem::Brush(id) => lib.and_then(|l| l.brushes.iter().find(|r| r.id == id)).map(|r| {
            r.source_file.as_deref().map_or_else(|| r.label.to_string(), |f| format!("{} · {f}", r.label))
        }),
        LibraryItem::BrushChevron(_) => Some(layer_ui::CommandId::EditBrush.localized_label(loc).to_string()),
        LibraryItem::Set(set) => lib.and_then(|l| l.sets.iter().find(|s| s.key == set)).map(|s| s.label.to_string()),
        _ => None,
    }
}

pub(crate) fn secondary(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, rect: Rect, pos: Option<[f32; 2]>) -> Update<AppIntent> {
    let part = hit.and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(f) => Some(*f), _ => None }).flatten());
    let Some(FormPart { item: DialogItem::Brush(BrushItem::Library(lib_item)), .. }) = part else { return Update::consumed() };
    ctx.state_mut().brush_settings.library.drag = None;
    let Some(snap) = presented_snap(ctx) else { return Update::consumed() };
    let Some(lib) = library_view(Some(snap)) else { return Update::consumed() };
    let loc = &snap.settings.localization;
    let anchor = pos.map_or(rect, ctk::overlay::pointer_anchor);
    let menu = match lib_item {
        LibraryItem::Brush(id) => lib.brush_menu(id, loc),
        LibraryItem::Set(set) => lib.set_menu(set, loc),
        _ => None,
    };
    let Some(menu) = menu else { return Update::consumed() };
    let upd = open_library_menu(ctx, lib_item, menu, anchor, hit, item_node(lib_item, FormTarget::Activate));
    if pos.is_some() { upd.with_release() } else { upd }
}

fn text_event_to_update(item: LibraryItem, event: TextFieldEvent, view: &BrushSettingsView) -> Update<AppIntent> {
    let Some(lib) = view.library.as_deref() else { return Update::consumed() };
    match (item, event) {
        (LibraryItem::Search, TextFieldEvent::Edited(query)) => {
            Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query }))).with_rebuild()
        }
        (LibraryItem::SetRename, TextFieldEvent::Edited(_)) => Update::consumed().with_rebuild(),
        (LibraryItem::SetRename, TextFieldEvent::Submitted(name)) => {
            let Some(set) = lib.renaming_set else { return Update::consumed() };
            if lib.set_name_check.as_ref().and_then(|c| c.error(&name)).is_some() { Update::consumed().with_rebuild() }
            else { Update::intent(AppIntent::from(lib_action(BrushLibraryAction::RenameSet { set, name }))) }
        }
        (LibraryItem::SetRename, TextFieldEvent::Blurred(name)) => {
            let Some(set) = lib.renaming_set else { return Update::consumed() };
            if lib.set_name_check.as_ref().and_then(|c| c.error(&name)).is_some() {
                Update::intent(AppIntent::from(lib_action(BrushLibraryAction::CancelRenameSet)))
            } else {
                Update::intent(AppIntent::from(lib_action(BrushLibraryAction::RenameSet { set, name })))
            }
        }
        _ => Update::consumed(),
    }
}

fn route_field_update(ctx: &CapyEventCtx<'_>, item: LibraryItem, upd: Update<TextFieldEvent>) -> Update<AppIntent> {
    let snap = latest_snap(ctx).cloned();
    upd.flat_map(|e| snap.as_ref().and_then(|s| s.brush_settings.as_deref()).map_or_else(Update::consumed, |v| text_event_to_update(item, e, v)))
}

fn with_item_focus(upd: Update<AppIntent>, item: LibraryItem, target: FormTarget) -> Update<AppIntent> {
    match item_node(item, target) { Some(n) => upd.with_focus(n), None => upd }
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    for item in [LibraryItem::Search, LibraryItem::SetRename] {
        if ctx.state().brush_settings.library.field_mut_is_selecting(item) {
            let upd = ctx.state_mut().brush_settings.library.field_mut(item).pointer(ev, false);
            return route_field_update(ctx, item, upd);
        }
    }
    if ctx.state().brush_settings.library.drag.is_some() {
        return continue_drag(ctx, ev);
    }

    let lib_item = hit
        .and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(f) => Some(*f), _ => None }).flatten())
        .and_then(|p| match p.item { DialogItem::Brush(BrushItem::Library(item)) => Some((item, p.target)), _ => None });

    if let Some((item @ (LibraryItem::Search | LibraryItem::SetRename), FormTarget::Field)) = lib_item {
        ctx.state_mut().brush_settings.library.close_all_swipes();
        let upd = ctx.state_mut().brush_settings.library.field_mut(item).pointer(ev, true);
        return with_item_focus(route_field_update(ctx, item, upd), item, FormTarget::Field);
    }

    if let Some((LibraryItem::Brush(id), FormTarget::Activate)) = lib_item {
        if matches!(ev.gesture, Some(GestureIntent::Drag(_) | GestureIntent::Hold)) { return begin_brush_drag(ctx, id, ev); }
        return button_pointer_update(ev, || {
            let Some(snap) = presented_snap(ctx).cloned() else { return Update::consumed() };
            let Some(lib) = library_view(Some(&snap)) else { return Update::consumed() };
            let host = &mut ctx.state_mut().brush_settings.library;
            let was_swiped = host.brush_swipe.is_open(&id);
            host.close_all_swipes();
            let upd = if was_swiped { Update::consumed().with_a11y_changed() } else { handle_brush_row_click(ctx, lib, id, ev) };
            with_item_focus(upd, LibraryItem::Brush(id), FormTarget::Activate)
        });
    }

    if let Some((LibraryItem::Set(set), FormTarget::Activate)) = lib_item {
        if matches!(ev.gesture, Some(GestureIntent::Drag(_) | GestureIntent::Hold)) { return begin_set_drag(ctx, set, ev); }
        return button_pointer_update(ev, || {
            let host = &mut ctx.state_mut().brush_settings.library;
            let was_swiped = host.set_swipe.is_open(&set);
            host.close_all_swipes();
            let upd = if was_swiped {
                Update::consumed().with_a11y_changed()
            } else {
                let anchor = hit.and_then(|h| ctx.rect_of(h)).unwrap_or_default();
                activate_item(ctx, LibraryItem::Set(set), FormTarget::Activate, hit, anchor).unwrap_or_else(Update::consumed)
            };
            with_item_focus(upd, LibraryItem::Set(set), FormTarget::Activate)
        });
    }

    if let Some((item, target)) = lib_item {
        return button_pointer_update(ev, || {
            if !matches!(item, LibraryItem::BrushSwipeAction(..) | LibraryItem::SetSwipeAction(..)) {
                ctx.state_mut().brush_settings.library.close_all_swipes();
            }
            let anchor = hit.and_then(|h| ctx.rect_of(h)).unwrap_or_default();
            activate_item(ctx, item, target, hit, anchor).unwrap_or_else(Update::consumed)
        });
    }

    button_pointer_update(ev, || {
        if ctx.state_mut().brush_settings.library.close_all_swipes() { Update::consumed().with_a11y_changed() } else { Update::consumed() }
    })
}

impl BrushLibraryHost {
    fn field_mut_is_selecting(&self, item: LibraryItem) -> bool {
        if item == LibraryItem::Search { self.search.is_selecting() } else { self.rename.is_selecting() }
    }
}

fn begin_brush_drag(ctx: &mut CapyEventCtx<'_>, id: u32, ev: &PointerEvent) -> Update<AppIntent> {
    let Some(snap) = presented_snap(ctx).cloned() else { return Update::consumed() };
    let Some(lib) = library_view(Some(&snap)) else { return Update::consumed() };
    let Some((from_index, row)) = lib.brushes.iter().enumerate().find(|(_, r)| r.id == id) else { return Update::consumed() };
    let host = &mut ctx.state_mut().brush_settings.library;
    host.set_swipe.close();
    host.brush_swipe.close_unless(|open, _| *open == id);
    let row_rect = host.row_rects.borrow().iter().find(|(_, r, _)| *r == id).map(|(_, _, rect)| *rect).unwrap_or_default();
    let policy = BrushSwipePolicy::for_actions(&row.swipe_actions, if row_rect.width > 0.0 { row_rect.width } else { default_row_width() });
    if allows_drag_scroll(ev.source) && ev.gesture == Some(GestureIntent::Drag(GestureAxis::Horizontal)) && policy.can_reveal() {
        let origin = policy.offset(0.0, -host.brush_swipe.grab(id)).max(0.0);
        host.drag = Some(LibraryDrag::BrushSwipe(SwipeDrag { reorder: ReorderDrag::pickup(id, ev, row_rect), origin, policy }));
        return Update::consumed().with_capture();
    }
    host.brush_swipe.close();
    let panel_bounds = host.panel_bounds.get();
    host.drag = Some(LibraryDrag::BrushReorder {
        reorder: ReorderDrag::pickup(id, ev, row_rect), from_index: Some(from_index),
        label: row.label.to_string(), source_set: lib.active_set(), copy: ev.modifiers.alt,
        pulled: false, drop: None, spring: None,
    });
    ctx.state_mut().bubbles.interaction.press_pull(BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } }, ev, panel_bounds);
    with_item_focus(Update::consumed().with_capture().with_pointer_cursor_capture().with_rebuild(), LibraryItem::Brush(id), FormTarget::Activate)
}

fn begin_set_drag(ctx: &mut CapyEventCtx<'_>, set: SetKey, ev: &PointerEvent) -> Update<AppIntent> {
    let Some(snap) = presented_snap(ctx).cloned() else { return Update::consumed() };
    let Some(view) = snap.brush_settings.as_deref() else { return Update::consumed() };
    let Some(lib) = view.library.as_deref() else { return Update::consumed() };
    let Some((from_index, row)) = lib.sets.iter().enumerate().find(|(_, s)| s.key == set) else { return Update::consumed() };
    let host = &mut ctx.state_mut().brush_settings.library;
    host.brush_swipe.close();
    host.set_swipe.close_unless(|open, _| *open == set);
    let set_rect = host.set_rects.borrow().iter().find(|(_, s, _)| *s == set).map(|(_, _, rect)| *rect).unwrap_or_default();
    let policy = BrushSwipePolicy::for_actions(&row.swipe_actions, if set_rect.width > 0.0 { set_rect.width } else { default_set_width() });
    if allows_drag_scroll(ev.source) && ev.gesture == Some(GestureIntent::Drag(GestureAxis::Horizontal)) && !(view.narrow || view.phone) && policy.can_reveal() {
        let origin = policy.offset(0.0, -host.set_swipe.grab(set)).max(0.0);
        host.drag = Some(LibraryDrag::SetSwipe(SwipeDrag { reorder: ReorderDrag::pickup(set, ev, set_rect), origin, policy }));
        return Update::consumed().with_capture();
    }
    host.set_swipe.close();
    if from_index < fixed_set_prefix(lib) {
        return Update::consumed();
    }
    host.drag = Some(LibraryDrag::SetReorder {
        reorder: ReorderDrag::pickup(set, ev, set_rect), from_index, label: row.label.to_string(),
        horizontal: view.narrow || view.phone, drop: None,
    });
    with_item_focus(Update::consumed().with_capture().with_pointer_cursor_capture().with_rebuild(), LibraryItem::Set(set), FormTarget::Activate)
}

fn step_swipe<K: Eq + Hash + Copy>(
    swipe: &mut SwipeDrag<K>, reveal: &mut SwipeReveal<K>, ev: &PointerEvent,
) -> (bool, Update<AppIntent>) {
    let key = *swipe.reorder.source();
    match swipe.reorder.track(ev, || 0).intents_iter().next().copied() {
        Some(ReorderStep::Moved(pos)) => {
            reveal.track(key, swipe.policy.offset(swipe.origin, pos[0] - swipe.reorder.press()[0]));
            (true, Update::consumed().with_rebuild())
        }
        Some(ReorderStep::Dropped(pos)) => {
            let offset = swipe.policy.offset(swipe.origin, pos[0] - swipe.reorder.press()[0]);
            reveal.settle(key, swipe.policy.release(swipe.origin, offset, true));
            (false, Update::consumed().with_release().with_a11y_changed())
        }
        Some(ReorderStep::Cancelled) => {
            reveal.settle(key, swipe.policy.release(swipe.origin, reveal.offset(&key), false));
            (false, Update::consumed().with_release().with_a11y_changed())
        }
        None => (true, Update::consumed()),
    }
}

fn continue_drag(ctx: &mut CapyEventCtx<'_>, ev: &PointerEvent) -> Update<AppIntent> {
    let Some(snap) = presented_snap(ctx).cloned() else {
        ctx.state_mut().brush_settings.library.drag = None;
        return Update::intent(AppIntent::ScheduleLibrarySpringLoad(None)).with_release();
    };
    let Some(lib) = library_view(Some(&snap)) else {
        ctx.state_mut().brush_settings.library.drag = None;
        return Update::intent(AppIntent::ScheduleLibrarySpringLoad(None)).with_release();
    };
    let external_chip = external_tool_set_chip_at(ctx, ev.pos);
    let panel_bounds = ctx.state().brush_settings.library.panel_bounds.get();
    let list_bounds = ctx.state().brush_settings.library.list_bounds.get();
    let Some(mut drag) = ctx.state_mut().brush_settings.library.drag.take() else { return Update::ignored() };

    match &mut drag {
        LibraryDrag::BrushSwipe(swipe) => {
            let host = &mut ctx.state_mut().brush_settings.library;
            let (keep, upd) = step_swipe(swipe, &mut host.brush_swipe, ev);
            if keep { host.drag = Some(drag); }
            upd
        }
        LibraryDrag::SetSwipe(swipe) => {
            let host = &mut ctx.state_mut().brush_settings.library;
            let (keep, upd) = step_swipe(swipe, &mut host.set_swipe, ev);
            if keep { host.drag = Some(drag); }
            upd
        }
        LibraryDrag::BrushReorder { reorder, from_index, source_set, copy, pulled, drop, spring, .. } => {
            let id = *reorder.source();
            let prev_spring = *spring;
            if *pulled || (!panel_bounds.contains(ev.pos) && external_chip.is_none()) {
                let layout = ctx.layout_arc();
                let (step, mut upd) = crate::bubbles::BubblesController::track_pull_in(ctx.state_mut(), &layout, ev);
                match step {
                    ctk::PullStep::Pulled => {
                        *pulled = true;
                        sync_spring_load(&mut upd, prev_spring, None);
                        (*drop, *spring) = (None, None);
                        ctx.state_mut().brush_settings.library.drag = Some(drag);
                        return upd.with_rebuild();
                    }
                    ctk::PullStep::Following => { ctx.state_mut().brush_settings.library.drag = Some(drag); return upd; }
                    ctk::PullStep::Released | ctk::PullStep::Cancelled | ctk::PullStep::Clicked => {
                        sync_spring_load(&mut upd, prev_spring, None);
                        return upd.with_rebuild();
                    }
                    ctk::PullStep::Pending => {}
                }
            }

            *copy = ev.modifiers.alt;
            let Some(step) = reorder.track(ev, || 0).intents_iter().next().copied() else {
                ctx.state_mut().brush_settings.library.drag = Some(drag);
                return Update::consumed();
            };
            *drop = None;
            let mut next_spring = None;
            if let Some(chip_set) = external_chip {
                *drop = Some(LibraryDrop::IntoSet { set: chip_set });
            } else if let Some(dest) = ctx.state().brush_settings.library.set_rects.borrow().iter().find(|(_, _, r)| r.contains(ev.pos)).map(|(_, s, _)| *s) {
                *drop = Some(LibraryDrop::IntoSet { set: dest });
                if lib.active_set() != Some(dest) {
                    next_spring = Some(dest);
                }
            } else if list_bounds.contains(ev.pos) && let Some(dest) = lib.active_set() {
                let same_set = Some(dest) == *source_set;
                if !same_set || !*copy {
                    let rows = ctx.state().brush_settings.library.row_rects.borrow();
                    if let Some(slot) = drop_slot(rows.iter().map(|&(idx, _, r)| (idx, r)), ev.pos, false)
                        && let Some(row_id) = rows.iter().find(|(idx, _, _)| *idx == slot.item).map(|(_, id, _)| *id)
                    {
                        *drop = Some(LibraryDrop::BrushSlot { set: dest, row_id, slot });
                    } else if !same_set {
                        *drop = Some(LibraryDrop::IntoSet { set: dest });
                    }
                }
            }

            match step {
                ReorderStep::Moved(_) => {
                    let mut upd = Update::consumed().with_rebuild();
                    *spring = next_spring;
                    sync_spring_load(&mut upd, prev_spring, next_spring);
                    ctx.state_mut().brush_settings.library.drag = Some(drag);
                    upd
                }
                ReorderStep::Dropped(_) => {
                    ctx.state_mut().bubbles.interaction.cancel_pull();
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    match *drop {
                        Some(LibraryDrop::BrushSlot { set, slot, .. }) if Some(set) == *source_set && !*copy => {
                            let from = from_index.unwrap_or(0);
                            let to_index = slot.reorder_index(from, lib.brushes.len());
                            if to_index != from {
                                upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ReorderBrush { id, set, to_index })));
                            }
                        }
                        Some(LibraryDrop::BrushSlot { set, slot, .. }) => {
                            let action = if *copy {
                                BrushLibraryAction::CopyBrushes { ids: Arc::from([id]), destination: set, index: Some(slot.gap) }
                            } else {
                                BrushLibraryAction::MoveBrushes { ids: Arc::from([id]), destination: set, index: Some(slot.gap) }
                            };
                            upd.push_intent(AppIntent::from(lib_action(action)));
                        }
                        Some(LibraryDrop::IntoSet { set }) => {
                            let action = if *copy { BrushLibraryAction::CopyBrushes { ids: Arc::from([id]), destination: set, index: None } }
                                         else { BrushLibraryAction::MoveBrushes { ids: Arc::from([id]), destination: set, index: None } };
                            upd.push_intent(AppIntent::from(lib_action(action)));
                        }
                        _ => {}
                    }
                    upd
                }
                ReorderStep::Cancelled => {
                    ctx.state_mut().bubbles.interaction.cancel_pull();
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    upd
                }
            }
        }
        LibraryDrag::SetReorder { reorder, from_index, horizontal, drop, .. } => {
            let set = *reorder.source();
            let Some(step) = reorder.track(ev, || 0).intents_iter().next().copied() else {
                ctx.state_mut().brush_settings.library.drag = Some(drag);
                return Update::consumed();
            };
            *drop = None;
            {
                let fixed = fixed_set_prefix(lib);
                let sets = ctx.state().brush_settings.library.set_rects.borrow();
                if let Some(slot) = drop_slot(sets.iter().filter(|(idx, _, _)| *idx >= fixed).map(|&(idx, _, r)| (idx, r)), ev.pos, *horizontal)
                    && let Some(target) = sets.iter().find(|(idx, _, _)| *idx == slot.item).map(|(_, key, _)| *key)
                {
                    *drop = Some(LibraryDrop::SetSlot { target, slot });
                }
            }

            match step {
                ReorderStep::Moved(_) => {
                    ctx.state_mut().brush_settings.library.drag = Some(drag);
                    Update::consumed().with_rebuild()
                }
                ReorderStep::Dropped(_) => {
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    if let Some(LibraryDrop::SetSlot { slot, .. }) = *drop {
                        let to_index = slot.reorder_index(*from_index, lib.sets.len());
                        if to_index != *from_index {
                            upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ReorderSet { set, to_index })));
                        }
                    }
                    upd
                }
                ReorderStep::Cancelled => Update::consumed().with_release().with_rebuild(),
            }
        }
    }
}

fn handle_brush_row_click(ctx: &mut CapyEventCtx<'_>, lib: &layer_ui::BrushLibraryView, id: u32, ev: &PointerEvent) -> Update<AppIntent> {
    if ev.is_double_click() || lib.brushes.iter().any(|r| r.id == id && r.active) {
        ctx.state_mut().brush_settings.library.save_scroll_for_brush();
        return Update::intent(AppIntent::from(open_brush_action(lib, id)));
    }
    Update::intent(AppIntent::from(select_brush_action(lib, id)))
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    let focused = ctx.focused();
    let snap = latest_snap(ctx).cloned();
    let Some(view) = snap.as_ref().and_then(|s| s.brush_settings.as_deref()) else { return Update::ignored() };
    let Some(lib) = view.library.as_deref() else { return Update::ignored() };

    if key.keysym == KEYSYM_ESCAPE {
        if let Some(drag) = ctx.state_mut().brush_settings.library.drag.take() {
            let mut upd = Update::intent(AppIntent::ScheduleLibrarySpringLoad(None)).with_release().with_rebuild();
            if let LibraryDrag::BrushReorder { reorder, .. } = drag {
                let viewport = ctx.layout().viewport;
                if let Some(cancel) = ctx.state_mut().bubbles.interaction.cancel_pull_intent(reorder.point(), viewport) {
                    upd.push_intent(cancel);
                }
            }
            return upd;
        }
        if lib.renaming_set.is_some() { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::CancelRenameSet))); }
        if ctx.state().brush_settings.library.search_open || !lib.search_query.is_empty() {
            let host = &mut ctx.state_mut().brush_settings.library;
            host.search_open = false;
            let _ = host.search.set_text("");
            let mut upd = if !lib.search_query.is_empty() {
                Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: String::new() })))
            } else {
                Update::consumed()
            };
            if let Some(toggle) = crate::overlays::OverlayPart::Form(FormPart {
                item: DialogItem::Brush(BrushItem::SearchToggle),
                target: FormTarget::Activate,
            }).node() {
                upd = upd.with_focus(toggle);
            }
            return upd.with_rebuild().with_ime_changed();
        }
        return Update::intent(AppIntent::from(UiAction::BrushSettings { action: BrushSettingsAction::Close }));
    }

    if let Some(item) = focused.and_then(|node| ctx.state().brush_settings.library.field_for_node(node)) {
        let upd = ctx.state_mut().brush_settings.library.field_mut(item).key(key);
        return upd.flat_map(|e| text_event_to_update(item, e, view));
    }
    if key.modifiers.primary_chord() && matches!(key.keysym, 0x46 | 0x66)
        && let Some(search) = item_node(LibraryItem::Search, FormTarget::Field)
    {
        let scale = ctx.layout().scale.max(0.5);
        let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
        let host = &mut ctx.state_mut().brush_settings.library;
        host.search_open = true;
        if !host.search.is_open() {
            host.search.open(&lib.search_query, font_size, scale);
        }
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: lib.search_query.clone() })))
            .with_focus(search)
            .with_rebuild()
            .with_ime_changed();
    }
    if context_menu_key(key) && let Some(node) = focused
        && let Some(upd) = open_node_context_menu(ctx, lib, &snap.as_ref().unwrap().settings.localization, node)
    {
        return upd;
    }
    if key.modifiers.alt && !key.modifiers.primary() && matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN)
        && let Some(node) = focused
    {
        let delta = if key.keysym == KEYSYM_UP { -1 } else { 1 };
        if let Some(set) = lib.active_set()
            && let Some(row) = lib.brushes.iter().find(|r| item_node(LibraryItem::Brush(r.id), FormTarget::Activate) == Some(node))
        {
            return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepBrushes { ids: vec![row.id], set, delta })));
        }
        if let Some((idx, set)) = lib.sets.iter().enumerate().find(|(_, s)| item_node(LibraryItem::Set(s.key), FormTarget::Activate) == Some(node))
            && idx >= fixed_set_prefix(lib)
        {
            return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepSet { set: set.key, delta })));
        }
    }
    if lib.renaming_set.is_none()
        && !key.modifiers.chorded()
        && !key.utf8.is_empty()
        && key.utf8 != " "
        && key.utf8.chars().all(|c| !c.is_control())
        && let Some(search) = item_node(LibraryItem::Search, FormTarget::Field)
    {
        let scale = ctx.layout().scale.max(0.5);
        let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
        let query = format!("{}{}", lib.search_query, key.utf8);
        let host = &mut ctx.state_mut().brush_settings.library;
        host.search_open = true;
        if !host.search.is_open() {
            host.search.open(&query, font_size, scale);
        } else {
            let _ = host.search.set_text(&query);
        }
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query })))
            .with_focus(search)
            .with_rebuild()
            .with_ime_changed();
    }
    if crate::panels::activation_key(key) && let Some(node) = focused
        && let Some(upd) = click_node(ctx, node).or_else(|| crate::brush_settings::click(ctx, node))
    {
        return upd;
    }
    Update::ignored()
}

pub(crate) fn is_back_shortcut(key: &KeyPress) -> bool {
    key.modifiers.alt && !key.modifiers.primary() && !key.modifiers.shift && key.keysym == KEYSYM_LEFT
}

pub(crate) fn ime(ctx: &mut CapyEventCtx<'_>, ime: &ctk::ImeEvent) -> Update<AppIntent> {
    let Some(item) = ctx.focused().and_then(|node| ctx.state().brush_settings.library.field_for_node(node)) else {
        return Update::ignored();
    };
    let upd = ctx.state_mut().brush_settings.library.field_mut(item).ime(ime);
    route_field_update(ctx, item, upd)
}

pub(crate) fn focus_lost(ctx: &mut CapyEventCtx<'_>, node: NodeId) -> Update<AppIntent> {
    let Some(item) = ctx.state().brush_settings.library.field_for_node(node) else { return Update::ignored() };
    let upd = ctx.state_mut().brush_settings.library.field_mut(item).blur(node);
    if item == LibraryItem::Search { return Update::consumed(); }
    route_field_update(ctx, item, upd)
}

pub(crate) fn click_node(ctx: &mut CapyEventCtx<'_>, node: NodeId) -> Option<Update<AppIntent>> {
    let mount = ctx.state().brush_settings.library.mount.get()?;
    let (hit, OverlayPart::Form(form)) = ctx.parts().overlay_find_node(mount, node)? else { return None };
    let form = *form;
    let DialogItem::Brush(BrushItem::Library(item)) = form.item else { return None };
    let anchor = ctx.rect_of(hit).unwrap_or_default();
    activate_item(ctx, item, form.target, Some(hit), anchor)
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let snap = presented_snap(ctx).cloned()?;
    let lib = snap.brush_settings.as_deref()?.library.as_deref()?;
    match req.action {
        Action::Click => click_node(ctx, req.target_node),
        Action::ShowContextMenu => open_node_context_menu(ctx, lib, &snap.settings.localization, req.target_node),
        Action::CustomAction => {
            let Some(ActionData::CustomAction(action_id)) = req.data else { return None };
            let delta = match action_id {
                A11Y_MOVE_UP => -1,
                A11Y_MOVE_DOWN => 1,
                _ => return None,
            };
            if let Some(set) = lib.active_set()
                && let Some(row) = lib.brushes.iter().find(|r| item_node(LibraryItem::Brush(r.id), FormTarget::Activate) == Some(req.target_node))
            {
                return Some(Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepBrushes { ids: vec![row.id], set, delta }))).with_focus(req.target_node));
            }
            if let Some((idx, set)) = lib.sets.iter().enumerate().find(|(_, s)| item_node(LibraryItem::Set(s.key), FormTarget::Activate) == Some(req.target_node))
                && idx >= fixed_set_prefix(lib)
            {
                return Some(Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepSet { set: set.key, delta }))).with_focus(req.target_node));
            }
            None
        }
        Action::SetValue => {
            let ActionData::Value(text) = req.data.as_ref()? else { return None };
            if item_node(LibraryItem::Search, FormTarget::Field) == Some(req.target_node) {
                let _ = ctx.state_mut().brush_settings.library.search.set_text(text);
                return Some(Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: text.to_string() }))));
            }
            if item_node(LibraryItem::SetRename, FormTarget::Field) == Some(req.target_node) {
                let _ = ctx.state_mut().brush_settings.library.rename.set_text(text);
                return Some(Update::consumed().with_rebuild());
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use ctk::text_edit::{ImeEvent, KEYSYM_RETURN, KeyModifiers, KeyPress};
    use layer_ui::{BrushLibraryAction, CommandId, Platform, Tool, UiAction, WorkspacePreset};
    use layer_ui_kit::components::form::FormTarget;

    use super::{LibraryItem, form_part, item_node};
    use crate::overlays::OverlayPart;
    use crate::panel_ctx::scroll_keys::OverlayScroll;
    use crate::tests::{OutcomeActions, apply_host_measurements, test_session_with_preset};
    use crate::{AppOutputOp, SessionCommand, WorkspaceHost};

    #[test]
    fn inline_set_rename_commits_text_and_enter_before_build_scene() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
        let open_snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        assert!(open_snap.brush_settings.as_deref().and_then(|v| v.library.as_deref()).is_some());

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(open_snap, 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
        let rename_snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        let new_set = rename_snap
            .brush_settings
            .as_deref()
            .and_then(|v| v.library.as_deref())
            .and_then(|l| l.renaming_set)
            .expect("NewSet opens inline set rename");

        host.update_snapshot(rename_snap, 2_000_000_000);
        assert!(host.ime_state().enabled);

        let ime_out = host.ime_event(
            &ImeEvent { commit: Some("Studio Inks".into()), ..ImeEvent::default() },
            2_100_000_000,
        );
        assert!(ime_out.consumed);

        let enter_out = host.key_event(
            &KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() },
            2_200_000_000,
        );
        assert!(enter_out.consumed);
        assert!(
            enter_out.ops.iter().any(|op| matches!(
                op,
                AppOutputOp::Action(SessionCommand::Ui(UiAction::BrushLibrary {
                    action: BrushLibraryAction::RenameSet { set, name }
                })) if *set == new_set && name == "Studio Inks"
            )),
            "expected RenameSet for {new_set:?}, got {:?}",
            enter_out.ops,
        );
    }

    #[test]
    fn new_set_inline_rename_scrolls_row_into_sidebar_viewport_before_typing() {
        let viewport = [1200.0_f32, 540.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 540], WorkspacePreset::Painter);
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);

        let tool_r = host
            .target_rect(crate::TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command {
                command: CommandId::DrawingBrush,
            }))
            .unwrap();
        let tool_pt = [tool_r.x + tool_r.width * 0.5, tool_r.y + tool_r.height * 0.5];
        for a in host.pointer_click(tool_pt, viewport, 50_000_000).into_ui_actions() {
            session.dispatch(a).unwrap();
        }
        if session.state().customization.drawer.is_none() {
            for a in host.pointer_click(tool_pt, viewport, 90_000_000).into_ui_actions() {
                session.dispatch(a).unwrap();
            }
        }
        for i in 0..8 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
            let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set.unwrap();
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { set, name: format!("Extra Set {i}") } }).unwrap();
        }
        let first_set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets[0].key;
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: first_set } }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 100_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 800_000_000);

        let sidebar_vp = host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, h)| {
                host.latest_layout().parts.with_overlay(*h, |part| {
                    (*part == OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key())).then_some(*r)
                }).flatten()
            })
            .expect("sidebar scroll viewport");
        let sidebar_center = [sidebar_vp.x + sidebar_vp.width * 0.5, sidebar_vp.y + sidebar_vp.height * 0.5];
        for step in 0..10 {
            host.scroll_event(sidebar_center, [0.0, -400.0], 850_000_000 + step * 16_000_000);
        }
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_100_000_000);

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
        let rename_snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
        let new_set = rename_snap
            .brush_settings
            .as_deref()
            .and_then(|v| v.library.as_deref())
            .and_then(|l| l.renaming_set)
            .expect("NewSet starts inline rename");
        host.update_snapshot(rename_snap, 1_200_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_250_000_000);

        let rename_node = item_node(LibraryItem::SetRename, FormTarget::Field).unwrap();
        let tree = host.build_accessibility_tree();
        let field_bounds = tree
            .nodes
            .iter()
            .find_map(|(id, node)| (*id == rename_node).then(|| node.bounds()).flatten())
            .expect("rename field must be mounted in accessibility tree after build_scene");
        assert!(
            field_bounds.y0 as f32 >= sidebar_vp.y - 0.5 && field_bounds.y1 as f32 <= sidebar_vp.max_y() + 0.5,
            "rename field ({field_bounds:?}) must sit fully inside sidebar viewport ({sidebar_vp:?})"
        );
        let rename_hit = host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, h)| {
                host.latest_layout().parts.with_overlay(*h, |part| {
                    (*part == OverlayPart::Form(form_part(LibraryItem::SetRename, FormTarget::Field))).then_some(*r)
                }).flatten()
            })
            .expect("rename field must be hit-testable inside sidebar viewport");
        assert!(
            rename_hit.y >= sidebar_vp.y - 0.5 && rename_hit.max_y() <= sidebar_vp.max_y() + 0.5,
            "rename hit rect ({rename_hit:?}) must sit fully inside sidebar viewport ({sidebar_vp:?})"
        );

        let ime_out = host.ime_event(
            &ImeEvent { commit: Some("Bottom Set".into()), ..ImeEvent::default() },
            1_300_000_000,
        );
        assert!(ime_out.consumed);
        let enter_out = host.key_event(
            &KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() },
            1_350_000_000,
        );
        assert!(enter_out.ops.iter().any(|op| matches!(
            op,
            AppOutputOp::Action(SessionCommand::Ui(UiAction::BrushLibrary {
                action: BrushLibraryAction::RenameSet { set, name }
            })) if *set == new_set && name == "Bottom Set"
        )));
    }

    #[test]
    fn screen_reader_move_up_and_down_actions_reorder_sets_and_brushes_and_preserve_focus() {
        use accesskit::{Action, ActionData, ActionRequest, TreeId};
        use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_UP};
        use layer_ui::MessageId;

        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000);

        let loc = snap.settings.localization.clone();
        let move_up_label = loc.text(MessageId::NATIVE_HEADER_MOVE_UP).to_string();
        let move_down_label = loc.text(MessageId::NATIVE_HEADER_MOVE_DOWN).to_string();
        let lib = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        let first_set = lib.sets[0].key;
        let second_set = lib.sets[1].key;
        let first_brush = lib.brushes[0].id;
        let second_brush = lib.brushes[1].id;

        let set0_node = super::item_node(super::LibraryItem::Set(first_set), super::FormTarget::Activate).unwrap();
        let set1_node = super::item_node(super::LibraryItem::Set(second_set), super::FormTarget::Activate).unwrap();
        let brush0_node = super::item_node(super::LibraryItem::Brush(first_brush), super::FormTarget::Activate).unwrap();

        let tree = host.build_accessibility_tree();
        fn node_of(tree: &accesskit::TreeUpdate, id: accesskit::NodeId) -> &accesskit::Node {
            tree.nodes.iter().find(|(nid, _)| *nid == id).map(|(_, n)| n).unwrap()
        }
        let set0_a11y = node_of(&tree, set0_node);
        assert!(set0_a11y.supports_action(Action::CustomAction));
        assert_eq!(set0_a11y.custom_actions().len(), 1);
        assert_eq!(set0_a11y.custom_actions()[0].id, super::A11Y_MOVE_DOWN);
        assert_eq!(set0_a11y.custom_actions()[0].description, move_down_label);
        let set1_a11y = node_of(&tree, set1_node);
        assert!(set1_a11y.custom_actions().iter().any(|a| a.id == super::A11Y_MOVE_UP && a.description == move_up_label));
        assert!(set1_a11y.custom_actions().iter().any(|a| a.id == super::A11Y_MOVE_DOWN && a.description == move_down_label));

        let step_set_out = host.apply_accessibility_action(ActionRequest {
            action: Action::CustomAction,
            target_tree: TreeId::ROOT,
            target_node: set0_node,
            data: Some(ActionData::CustomAction(super::A11Y_MOVE_DOWN)),
        }, 2_000_000);
        for action in step_set_out.into_ui_actions() { session.dispatch(action).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 2_100_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_200_000);
        let lib_after_set = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        assert_eq!(lib_after_set.sets[1].key, first_set);
        assert_eq!(host.focused_a11y_node(), Some(set0_node));

        let alt_up_out = host.key_event(&KeyPress {
            keysym: KEYSYM_UP,
            utf8: String::new(),
            modifiers: KeyModifiers { alt: true, ..KeyModifiers::default() },
        }, 2_500_000);
        for action in alt_up_out.into_ui_actions() { session.dispatch(action).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
        host.update_snapshot(snap.clone(), 2_600_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_700_000);
        assert_eq!(snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap().sets[0].key, first_set);
        assert_eq!(host.focused_a11y_node(), Some(set0_node));

        let brush_out = host.apply_accessibility_action(ActionRequest {
            action: Action::CustomAction,
            target_tree: TreeId::ROOT,
            target_node: brush0_node,
            data: Some(ActionData::CustomAction(super::A11Y_MOVE_DOWN)),
        }, 3_000_000);
        for action in brush_out.into_ui_actions() { session.dispatch(action).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 4);
        host.update_snapshot(snap.clone(), 3_100_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 3_200_000);
        let lib_after_brush = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        assert_eq!(lib_after_brush.brushes[0].id, second_brush);
        assert_eq!(lib_after_brush.brushes[1].id, first_brush);
        assert_eq!(host.focused_a11y_node(), Some(brush0_node));

        let alt_down_out = host.key_event(&KeyPress {
            keysym: KEYSYM_DOWN,
            utf8: String::new(),
            modifiers: KeyModifiers { alt: true, ..KeyModifiers::default() },
        }, 3_500_000);
        assert!(alt_down_out.ui_actions().any(|a| matches!(
            a,
            UiAction::BrushLibrary { action: BrushLibraryAction::StepBrushes { ids, delta: 1, .. } } if ids == &[first_brush]
        )));
    }

    #[test]
    fn phone_long_press_opens_same_menus_as_right_click_on_set_chips_and_brush_rows() {
        use layer_ui::ContactPhase;

        let viewport = [412.0_f32, 915.0_f32];
        let mut session = test_session_with_preset(Platform::Android, [412, 915], WorkspacePreset::Painter);
        session.set_viewport(viewport, [412, 915]).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000);

        let loc = snap.settings.localization.clone();
        let lib = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        let unselected_set = lib.sets.iter().find(|s| !s.selected).expect("unselected phone chip").key;
        let first_brush = lib.brushes[0].id;
        let expected_set_menu = lib.set_menu(unselected_set, &loc).expect("set menu");
        let expected_brush_menu = lib.brush_menu(first_brush, &loc).expect("brush menu");

        let chip_node = super::item_node(super::LibraryItem::Set(unselected_set), super::FormTarget::Activate).unwrap();
        let brush_node = super::item_node(super::LibraryItem::Brush(first_brush), super::FormTarget::Activate).unwrap();
        let tree = host.build_accessibility_tree();
        let center = |node_id| {
            let b = tree.nodes.iter().find(|(id, _)| *id == node_id).and_then(|(_, n)| n.bounds()).expect("node bounds");
            [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32]
        };

        let chip_pt = center(chip_node);
        let _ = host.touch_event(1, ContactPhase::Down, chip_pt, viewport, 10_000_000);
        let _ = host.tick_timers(10_000_000 + 700_000_000);
        let set_popup = host.active_menu_popup().expect("long press on phone set chip opens menu");
        assert!(set_popup.items.iter().map(|i| (&i.label, &i.action)).eq(
            expected_set_menu.sections.iter().flatten().map(|i| (&i.label, &i.action))
        ));
        let _ = host.touch_event(1, ContactPhase::Up, chip_pt, viewport, 720_000_000);
        let _ = host.close_menu_popup();

        let brush_pt = center(brush_node);
        let _ = host.touch_event(2, ContactPhase::Down, brush_pt, viewport, 800_000_000);
        let _ = host.tick_timers(800_000_000 + 700_000_000);
        let brush_popup = host.active_menu_popup().expect("long press on phone brush row opens menu");
        assert!(brush_popup.items.iter().map(|i| (&i.label, &i.action)).eq(
            expected_brush_menu.sections.iter().flatten().map(|i| (&i.label, &i.action))
        ));
        let _ = host.touch_event(2, ContactPhase::Up, brush_pt, viewport, 1_520_000_000);
    }

    #[test]
    fn new_brush_set_command_after_closing_tall_drawer_reveals_rename_in_floating_window() {
        let viewport = [1600.0_f32, 960.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1600, 960], WorkspacePreset::Painter);
        session.set_viewport(viewport, [1600, 960]).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);

        let opener = host.target_rect(crate::TargetQuery::HeaderTool(
            layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush },
        )).unwrap();
        let opener_pt = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
        for a in host.pointer_click(opener_pt, viewport, 50_000_000).into_ui_actions() { session.dispatch(a).unwrap(); }
        if session.state().customization.drawer.is_none() {
            for a in host.pointer_click(opener_pt, viewport, 90_000_000).into_ui_actions() { session.dispatch(a).unwrap(); }
        }
        let existing = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets.len();
        for _ in existing..17 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: layer_ui::Tool::Pen } }).unwrap();
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CancelRenameSet }).unwrap();
        }
        assert_eq!(session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets.len(), 17);
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 100_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 800_000_000);
        let tall_drawer = host.target_rect(crate::TargetQuery::Drawer).unwrap();
        assert!(tall_drawer.height > 700.0, "tall drawer height before closing: {tall_drawer:?}");

        session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
        host.update_snapshot(snap.clone(), 850_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_500_000_000);
        assert!(snap.brush_settings.is_none());

        session.dispatch(UiAction::Invoke { command: CommandId::NewBrushSet }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 4);
        let view = snap.brush_settings.as_deref().unwrap();
        assert!(!view.anchored, "NewBrushSet opens floating Brushes window");
        assert!(view.bounds.height <= 620.0, "floating Brushes height must be <= 620: {:?}", view.bounds);
        host.update_snapshot(snap.clone(), 1_600_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_650_000_000);

        let rename_node = super::item_node(super::LibraryItem::SetRename, super::FormTarget::Field).unwrap();
        let tree = host.build_accessibility_tree();
        let rename_b = tree.nodes.iter().find(|(id, _)| *id == rename_node).and_then(|(_, n)| n.bounds()).expect("floating rename field a11y bounds");
        let sidebar_vp = host.latest_layout().scroll_bindings
            .get(&crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibrarySets.key())
            .expect("floating sidebar scroll binding")
            .viewport_rect;
        assert!(
            rename_b.y0 as f32 >= sidebar_vp.y - 0.5 && rename_b.y1 as f32 <= sidebar_vp.max_y() + 0.5,
            "floating rename field ({rename_b:?}) must sit inside visible sidebar ({sidebar_vp:?})"
        );
    }

    #[test]
    fn erasers_drawer_orders_eraser_before_recent_emits_cutout_only_for_non_staged_and_switches_vector_modes() {
        use ctk_scene::DrawCmd;
        use layer_core::DefaultBrushPreset;
        use layer_ui::{BrushSetFamily, SetKey, ToolGroup, ToolbarControl};

        let viewport = [1200.0_f32, 800.0_f32];
        let charcoal = DefaultBrushPreset::Charcoal as u32;
        let eraser = DefaultBrushPreset::Eraser as u32;

        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        session.set_viewport(viewport, [1200, 800]).unwrap();
        session.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Duplicate }).unwrap();
        let own_eraser = session.state().brush.preset;
        session.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);

        let opener = host.target_rect(crate::TargetQuery::HeaderTool(
            ToolbarControl::Command { command: CommandId::Eraser },
        )).unwrap();
        let pt = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
        for a in host.pointer_click(pt, viewport, 50_000_000).into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 60_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 70_000_000);
        for a in host.pointer_click(pt, viewport, 100_000_000).into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 3);

        let lib = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        assert_eq!(lib.family, Some(BrushSetFamily::Eraser));
        assert_eq!(lib.sets[0].key, SetKey::Builtin(ToolGroup::Eraser));

        host.set_brush_swatch(eraser, 1, 1003, 160, 40);
        host.set_brush_swatch(own_eraser, 1, 1201, 160, 40);
        host.set_brush_swatch(charcoal, 1, 1027, 160, 40);
        host.update_snapshot(snap.clone(), 120_000_000);

        for (idx, dark) in [true, false].into_iter().enumerate() {
            let built = host.build_scene(viewport, 1.0, Some(dark), 800_000_000 + idx as u64 * 50_000_000);
            let tree = host.build_accessibility_tree();
            let bounds_of = |item: LibraryItem| {
                let nid = item_node(item, FormTarget::Activate).unwrap();
                tree.nodes.iter().find(|(id, _)| *id == nid).and_then(|(_, n)| n.bounds()).expect("node bounds")
            };
            let eraser_set_b = bounds_of(LibraryItem::Set(SetKey::Builtin(ToolGroup::Eraser)));
            let recent_b = bounds_of(LibraryItem::Recent);
            let second_set_b = bounds_of(LibraryItem::Set(lib.sets[1].key));
            assert!(eraser_set_b.y1 <= recent_b.y0 + 0.5 && recent_b.y1 <= second_set_b.y0 + 0.5);

            let eraser_node_id = item_node(LibraryItem::Set(SetKey::Builtin(ToolGroup::Eraser)), FormTarget::Activate).unwrap();
            let eraser_node = &tree.nodes.iter().find(|(id, _)| *id == eraser_node_id).unwrap().1;
            assert!(eraser_node.custom_actions().is_empty());
            let second_node_id = item_node(LibraryItem::Set(lib.sets[1].key), FormTarget::Activate).unwrap();
            let second_node = &tree.nodes.iter().find(|(id, _)| *id == second_node_id).unwrap().1;
            assert!(!second_node.custom_actions().iter().any(|a| a.id == super::A11Y_MOVE_UP));

            let cutout_for = |tex: u64| {
                built.scene.display_list.commands.iter().find_map(|c| match c {
                    DrawCmd::Image { texture_id, cutout, .. } if *texture_id == tex => Some(*cutout),
                    _ => None,
                })
            };
            assert_eq!(cutout_for(1003), Some(false), "staged native eraser must not be double-cut");
            assert_eq!(cutout_for(1201), Some(true), "unbundled mask eraser uses cutout");
        }

        let charcoal_set = lib.sets.iter().find(|s| s.key == SetKey::Builtin(ToolGroup::Pastel)).unwrap().key;
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: charcoal_set } }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 4);
        host.update_snapshot(snap.clone(), 1_000_000_000);
        let built = host.build_scene(viewport, 1.0, Some(true), 1_100_000_000);
        let charcoal_cutout = built.scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::Image { texture_id: 1027, cutout, .. } => Some(*cutout),
            _ => None,
        });
        assert_eq!(charcoal_cutout, Some(true), "borrowed built-in brush in Erasers uses cutout");

        let tree = host.build_accessibility_tree();
        let charcoal_nid = item_node(LibraryItem::Brush(charcoal), FormTarget::Activate).unwrap();
        let b = tree.nodes.iter().find(|(id, _)| *id == charcoal_nid).and_then(|(_, n)| n.bounds()).unwrap();
        let pick_out = host.pointer_click([((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32], viewport, 1_500_000_000);
        assert!(pick_out.ui_actions().any(|a| matches!(a, UiAction::SelectEraserBrush { id } if *id == charcoal)));
        for a in pick_out.into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 5);
        host.update_snapshot(snap.clone(), 1_600_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_700_000_000);

        let open_out = host.pointer_click([((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32], viewport, 2_500_000_000);
        assert!(open_out.ui_actions().any(|a| matches!(
            a,
            UiAction::BrushLibrary { action: BrushLibraryAction::OpenEraserBrush { id } } if *id == charcoal
        )));
        for a in open_out.into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 6);
        host.set_brush_pad(Some(9988));
        host.update_snapshot(snap.clone(), 2_600_000_000);
        let pad_built = host.build_scene(viewport, 1.0, Some(false), 3_200_000_000);
        assert!(pad_built.scene.display_list.commands.iter().any(|c| matches!(
            c, DrawCmd::Image { texture_id: 9988, cutout: true, .. }
        )), "editor pad uses cutout when erasing");

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 7);
        host.update_snapshot(snap.clone(), 3_500_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 4_100_000_000);
        let vtree = host.build_accessibility_tree();
        let mode1_nid = item_node(LibraryItem::VectorMode(1), FormTarget::Activate).unwrap();
        let mb = vtree.nodes.iter().find(|(id, _)| *id == mode1_nid).and_then(|(_, n)| n.bounds()).unwrap();
        let mode_out = host.pointer_click([((mb.x0 + mb.x1) * 0.5) as f32, ((mb.y0 + mb.y1) * 0.5) as f32], viewport, 4_500_000_000);
        assert!(mode_out.ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::EraseWholePaths })));

        let body_style = layer_ui_kit::CAPY_METRICS.typography.body;
        let narrow_row_text_w = 340.0 - layer_ui_kit::CAPY_METRICS.drawer.padding * 4.0
            - layer_ui_kit::CAPY_METRICS.icon.md
            - layer_ui_kit::CAPY_METRICS.spacing.sm;
        for lang in layer_ui::UiLanguage::ALL {
            let loc = layer_ui::Localizer::shared(lang);
            for cmd in [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection] {
                let label = cmd.localized_label(&loc);
                let w = ctk::with_shared_measurer(|m| {
                    m.measure(ctk_scene::TextMeasureRequest::new(&label, body_style.into())).width.ceil()
                });
                assert!(
                    w <= narrow_row_text_w,
                    "vector eraser mode {cmd:?} ({label:?}, {w}px) exceeds narrow drawer row text width ({narrow_row_text_w}px) in {lang:?}",
                );
            }
        }
    }

    #[test]
    fn brush_library_row_shrinks_on_touch_contact_and_returns_when_scroll_wins() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        session.set_viewport(viewport, [1200, 800]).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);

        let opener = host.target_rect(crate::TargetQuery::HeaderTool(
            layer_ui::ToolbarControl::Command { command: CommandId::Eraser },
        )).unwrap();
        let opener_pt = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
        for t in [50_000_000u64, 100_000_000] {
            for a in host.pointer_click(opener_pt, viewport, t).into_ui_actions() { session.dispatch(a).unwrap(); }
            snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
            host.update_snapshot(snap.clone(), t + 10_000_000);
            let _ = host.build_scene(viewport, 1.0, Some(true), t + 20_000_000);
        }
        let first_id = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap().brushes[0].id;
        let rest = host.build_scene(viewport, 1.0, Some(true), 900_000_000);
        assert!(rest.motion.declared_scales().is_empty());

        let tree = host.build_accessibility_tree();
        let nid = item_node(LibraryItem::Brush(first_id), FormTarget::Activate).unwrap();
        let b = tree.nodes.iter().find(|(id, _)| *id == nid).and_then(|(_, n)| n.bounds()).unwrap();
        let pt = [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32];

        let down_t = 1_000_000_000u64;
        let down = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, pt, viewport, down_t).with_device_ns(down_t));
        assert!(down.needs_rebuild);
        let pressed = host.build_scene(viewport, 1.0, Some(true), down_t);
        assert_eq!(pressed.motion.declared_scales().len(), 1);
        assert!(pressed.motion.declared_scales()[0].target < 1.0);

        let scroll_t = down_t + 30_000_000;
        let moved = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Move, [pt[0], pt[1] - 48.0], viewport, scroll_t).with_device_ns(scroll_t));
        assert!(moved.needs_rebuild);
        let returning = host.build_scene(viewport, 1.0, Some(true), scroll_t);
        assert_eq!(returning.motion.declared_scales().len(), 1);
        assert_eq!(returning.motion.declared_scales()[0].target, 1.0);
        let _ = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Up, [pt[0], pt[1] - 48.0], viewport, scroll_t + 16_000_000).with_device_ns(scroll_t + 16_000_000));
    }
}
