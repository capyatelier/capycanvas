use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Action, ActionData, ActionRequest, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_node, toggled};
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
    BubbleGrab, BrushKindCounts, BrushLibraryAction, BrushPreviewSize, BrushSettingsAction,
    BrushSettingsView, BrushSwipeAction, BrushSwipePolicy, BrushSwipeTone, ContextMenu,
    ContextMenuItem, LayerDropPosition, LibraryBrushRow, LibrarySource, Localizer, MessageId,
    SetKey, ToolVariant, UiAction, UiSnapshot,
};
use layer_ui_kit::components::brush_library::{
    LibraryDesktopLayout, LibraryEmptyLayout, LibraryMainLayout, LibraryNarrowLayout,
    LibrarySelectionBarLayout, LibrarySetHeaderLayout, brush_row_grip_hit_width,
    default_row_width, default_set_width, library_set_row_show_again_layout, narrow_chip_width,
    paint_library_button, paint_library_drag_overlay, paint_library_error_pill,
    paint_library_set_row,
};
use layer_ui_kit::components::controls::{
    BrushLibraryRowSpec, BrushPreviewRowSpec, paint_brush_preview_row,
};
use layer_ui_kit::components::form::{FormPart, FormTarget};
use layer_ui_kit::components::header::ids::FloatingPanelId;
use layer_ui_kit::components::header::overlays::{FloatingBodyMount, OverlayPart};
use layer_ui_kit::components::layer_row::paint_layer_drop_hint;
use layer_ui_kit::components::swipe::{SwipeTone, SwipeTray};
use layer_ui_kit::metrics::brush_library as bl;
use layer_ui_kit::{CapyButton, CapyClass, CapyTextInput, CapyTheme};

use crate::brush_settings::BrushItem;
use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::panels::{AppIntent, LibrarySpringTarget, PanelPart};
use crate::popup::{AppPopupKey, MenuSource};
use crate::property_nodes::PropertyTarget;
use crate::retained::CapyPaintCtx;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryItem {
    Back, ToolPicker, Search, Recent, Set(SetKey), SetRename, SetMenu, SetShowAgain(SetKey), NewSet,
    Brush(u32), BrushChevron(u32), BrushShowAgain(u32), BrushSwipeAction(u32, u8), SetSwipeAction(SetKey, u8),
    SelectMove, SelectCopy, SelectExport, SelectDelete, SelectDone, EmptyAddBrushes,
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
    ToolPicker,
}

#[derive(Clone, Debug)]
struct SwipeDrag<K> { reorder: ReorderDrag<K>, origin: f32, policy: BrushSwipePolicy }

#[derive(Clone, Debug)]
enum LibraryDrag {
    BrushSwipe(SwipeDrag<u32>),
    SetSwipe(SwipeDrag<SetKey>),
    BrushReorder {
        reorder: ReorderDrag<u32>, ids: Arc<[u32]>, id_set: HashSet<u32>, kinds: BrushKindCounts,
        from_index: Option<usize>, label: String, source_set: Option<SetKey>, copy: bool,
        can_pull: bool, pulled: bool, drop: Option<LibraryDrop>, spring: Option<LibrarySpringTarget>, refusal: Option<String>,
    },
    SetReorder {
        reorder: ReorderDrag<SetKey>, from_index: usize, label: String, horizontal: bool,
        drop: Option<LibraryDrop>, spring: Option<LibrarySpringTarget>, refusal: Option<String>,
    },
}

#[derive(Clone, Debug)]
struct NarrowChipCache { key: u64, recent_w: f32, spans: Vec<(f32, f32)>, plus_x: f32, total_width: f32 }

pub(crate) struct BrushLibraryHost {
    pub(crate) sets_scroll: ScrollView,
    pub(crate) rows_scroll: ScrollView,
    pub(crate) chips_scroll: ScrollView,
    search: TextField,
    rename: TextField,
    renaming_set: Option<SetKey>,
    brush_swipe: SwipeReveal<u32>,
    set_swipe: SwipeReveal<SetKey>,
    last_clicked_row: Option<u32>,
    visible_swatches: RefCell<Vec<u32>>,
    row_rects: RefCell<Vec<(usize, u32, Rect)>>,
    set_rects: RefCell<Vec<(usize, SetKey, Rect)>>,
    narrow_chips: RefCell<Option<NarrowChipCache>>,
    panel_bounds: Cell<Rect>,
    list_bounds: Cell<Rect>,
    pending_chip_reveal: Cell<bool>,
    revealed_chip_offset: Cell<Option<(f32, f32)>>,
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
            search: TextField::new(TextFieldKind::Search),
            rename: TextField::new(TextFieldKind::Text),
            renaming_set: None,
            brush_swipe: SwipeReveal::default(),
            set_swipe: SwipeReveal::default(),
            last_clicked_row: None,
            visible_swatches: RefCell::new(Vec::new()),
            row_rects: RefCell::new(Vec::new()),
            set_rects: RefCell::new(Vec::new()),
            narrow_chips: RefCell::new(None),
            panel_bounds: Cell::new(Rect::ZERO),
            list_bounds: Cell::new(Rect::ZERO),
            pending_chip_reveal: Cell::new(false),
            revealed_chip_offset: Cell::new(None),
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
        self.flush_chip_reveal();
        [&mut self.sets_scroll, &mut self.rows_scroll, &mut self.chips_scroll]
    }
    pub(crate) fn flush_chip_reveal(&mut self) {
        if let Some((offset, max)) = self.revealed_chip_offset.take() {
            self.chips_scroll.sync_offset(offset, Some(max));
        }
    }
    pub(crate) fn is_swatch_visible(&self, id: u32) -> bool { self.visible_swatches.borrow().contains(&id) }
    pub(crate) fn has_active_drag(&self) -> bool { self.drag.is_some() }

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

    fn reveal_active(&mut self, view: &BrushSettingsView, lib: &layer_ui::BrushLibraryView) {
        let theme = CapyTheme::dark_default();
        let m = &theme.metrics;
        let header_h = layer_ui_kit::components::header::overlays::FloatingPanel::<DialogItem, PropertyTarget>::brush_header_height(&theme);
        let body = Rect::new(0.0, 0.0, view.bounds.width, (view.bounds.height - header_h - 1.0).max(0.0));
        let compact = view.narrow || view.phone;
        let show_selection_bar = lib.select_mode || !lib.selected_ids.is_empty();
        let main = if compact {
            self.pending_chip_reveal.set(true);
            LibraryNarrowLayout::compute(body, &theme).main
        } else {
            let desktop = LibraryDesktopLayout::compute(body, &theme);
            let vp_h = desktop.sets_viewport.height;
            if vp_h > 0.0 && let Some(idx) = lib.sets.iter().position(|s| s.selected) {
                let row_h = bl::SET_ROW_HEIGHT;
                let stride = row_h + bl::SET_ROW_GAP;
                let sets_rel_y = m.spacing.xs + stride;
                let content_h = sets_rel_y + lib.sets.len() as f32 * stride + m.spacing.xs + row_h + m.spacing.md;
                let y = sets_rel_y + idx as f32 * stride;
                let offset = self.sets_scroll.offset_y();
                let delta = ctk::widget::reveal_delta(y, row_h, offset, vp_h);
                self.sets_scroll.sync_offset(offset + delta, Some((content_h - vp_h).max(0.0)));
            }
            desktop.main
        };
        let list_vp_h = LibraryMainLayout::compute(main, show_selection_bar, !compact || lib.renaming_set.is_some()).list_viewport.height;
        if list_vp_h > 0.0 && let Some(idx) = lib.brushes.iter().position(|b| b.active) {
            let row_h = match lib.preview_size {
                BrushPreviewSize::Compact => bl::BRUSH_ROW_COMPACT,
                BrushPreviewSize::Large => bl::BRUSH_ROW_LARGE,
            };
            let stride = row_h + bl::BRUSH_ROW_GAP;
            let pad_y = m.spacing.sm;
            let content_h = VirtualList::new(lib.brushes.len(), stride, row_h).height() + pad_y * 2.0;
            let y = pad_y + idx as f32 * stride;
            let offset = self.rows_scroll.offset_y();
            let delta = ctk::widget::reveal_delta(y, row_h, offset, list_vp_h);
            self.rows_scroll.sync_offset(offset + delta, Some((content_h - list_vp_h).max(0.0)));
        }
    }

    fn close_all_swipes(&mut self) -> bool { self.brush_swipe.close() | self.set_swipe.close() }

    fn drag_cursor_for_set(&self, lib: &layer_ui::BrushLibraryView, set: SetKey, loc: &Localizer) -> CursorIcon {
        match &self.drag {
            Some(LibraryDrag::BrushReorder { kinds, .. }) => {
                if lib.drop_refusal_for_counts(*kinds, set, loc).is_some() { CursorIcon::NotAllowed } else { CursorRole::Handle { lifted: true }.icon() }
            }
            Some(LibraryDrag::SetReorder { .. }) => CursorRole::Handle { lifted: true }.icon(),
            _ => CursorIcon::Default,
        }
    }

    fn drag_cursor_default(&self) -> CursorIcon {
        match &self.drag {
            Some(LibraryDrag::BrushReorder { .. } | LibraryDrag::SetReorder { .. }) => CursorRole::Handle { lifted: true }.icon(),
            _ => CursorIcon::Default,
        }
    }

    pub(crate) fn sync(&mut self, view: Option<&BrushSettingsView>, focused: Option<NodeId>, font_size: f32, scale: f32) {
        let Some(view) = view else {
            self.open_family = None;
            self.scroll_by_source.clear();
            self.last_source = None;
            self.sets_scroll.sync_offset(0.0, None);
            self.rows_scroll.sync_offset(0.0, None);
            self.chips_scroll.sync_offset(0.0, None);
            self.pending_chip_reveal.set(false);
            self.revealed_chip_offset.set(None);
            self.list_bounds.set(Rect::ZERO);
            self.search.close();
            self.rename.close();
            self.renaming_set = None;
            self.drag = None;
            self.visible_swatches.borrow_mut().clear();
            return;
        };
        let Some(lib) = view.library.as_deref() else {
            self.save_scroll_for_brush();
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
        let search_node = item_node(LibraryItem::Search, FormTarget::Field);
        if !self.search.is_open() || (focused != search_node && self.search.value() != lib.search_query) {
            self.search.open(&lib.search_query, font_size, scale);
        }
        if let Some(node) = search_node { self.search.set_node(node); }
        self.search.set_scale(scale);

        if lib.renaming_set != self.renaming_set {
            self.renaming_set = lib.renaming_set;
            if let Some(set) = lib.renaming_set {
                let initial = lib.sets.iter().find(|s| s.key == set).map_or(lib.set_title.as_ref(), |s| s.label.as_ref());
                self.rename.open(initial, font_size, scale);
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
            self.last_clicked_row = None;
        }
        if reveal {
            self.reveal_active(view, lib);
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
        item_node(LibraryItem::Search, FormTarget::Field)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        panel_bounds: Rect, rect: Rect, view: &BrushSettingsView, loc: &Localizer, theme: &CapyTheme, style: &ctk::DialogStyle,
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
            self.paint_search_field(out, mount, layout.search, rect, loc, theme);
            self.paint_narrow_chips(frame_ctx, out, mount, layout.strip_viewport, lib, loc, theme);
            layout.paint_chrome(out, theme);
            self.paint_main_pane(frame_ctx, out, mount, layout.main, lib, loc, theme, true);
        } else {
            let layout = LibraryDesktopLayout::compute(rect, theme);
            layout.paint_chrome(out, theme, style, view.anchored);
            self.paint_search_field(out, mount, layout.search, layout.sidebar, loc, theme);
            self.paint_desktop_sets(frame_ctx, out, mount, layout.sets_viewport, lib, loc, theme);
            self.paint_main_pane(frame_ctx, out, mount, layout.main, lib, loc, theme, false);
        }
        self.paint_drag_overlay(out, theme);
    }

    fn paint_search_field(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, clip: Rect, loc: &Localizer, theme: &CapyTheme,
    ) {
        let placeholder = loc.text(MessageId::BRUSH_LIBRARY_SEARCH);
        let (hit, node) = mount.form_hit(form_part(LibraryItem::Search, FormTarget::Field), &placeholder);
        let owner = mount.owner();
        let world = MountedControl { hit, spec: MountedFocus::Text.control(node, CursorIcon::Text), shape: MountedHitShape::Rect }
            .bind(out, owner, rect, clip);
        let state = out.interaction_for_owned(&owner, &hit, Some(node));
        self.search.set_node(node);
        self.search.place(world);
        TextFieldView { class: CapyTextInput::Field, field: &self.search, rect, state, placeholder: Some(&placeholder), invalid: false }
            .paint(out, theme);
        if out.declares_a11y() {
            let dialog = mount.dialog();
            out.a11y_owned(Some(dialog), node, owner, || self.search.accessibility("brush-library-search", &placeholder, rect, false));
            out.a11y_owned(Some(node), ctk::a11y::text_run_id(node), owner, || self.search.text_run(rect));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_desktop_sets(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let m = &theme.metrics;
        let (pad_x, row_h, stride) = (m.spacing.md, bl::SET_ROW_HEIGHT, bl::SET_ROW_HEIGHT + bl::SET_ROW_GAP);
        let sets_list = VirtualList::new(lib.sets.len(), stride, row_h);
        let (top_pad, sets_rel_y) = (m.spacing.xs, m.spacing.xs + stride);
        let new_rel_y = sets_rel_y + lib.sets.len() as f32 * stride + m.spacing.xs;
        let area = DialogScrollArea {
            pool: &frame_ctx.state().allocator, key: PropertyTarget::Scroll(OverlayScroll::BrushLibrarySets.key()),
            class: CapyClass, viewport: vp, content_height: new_rel_y + row_h + m.spacing.md, scrollbars: frame_ctx.frame().scrollbars,
        };
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key()));
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let (recent_label, new_set_label, show_again_label) = (
            loc.text(MessageId::BRUSH_LIBRARY_RECENT), loc.text(MessageId::BRUSH_LIBRARY_NEW_SET), loc.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN),
        );
        self.sets_scroll.paint(out, theme, area, scroll_hit, |out, _| {
            let offset_y = self.sets_scroll.offset_y();
            let row_w = (vp.width - pad_x * 2.0).max(0.0);
            let recent_r = Rect::new(vp.x + pad_x, vp.y + top_pad, row_w, row_h);
            let recent_selected = matches!(lib.source, LibrarySource::Recent);
            if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::Recent, &recent_label, recent_r, vp, in_scroll_hit_range(recent_r.translate(0.0, -offset_y), vp), recent_selected, || recent_a11y(&recent_label, recent_r, recent_selected)) {
                paint_library_set_row(out, theme, recent_r, "layer-star-symbolic", &recent_label, None, st, false, false, false);
            }

            let visible = sets_list.rows(sets_rel_y - offset_y, vp.height);
            for idx in visible.clone() {
                let set = &lib.sets[idx];
                let row_r = sets_list.row(row_w, idx).translate(vp.x + pad_x, vp.y + sets_rel_y);
                if let Some((world, _)) = out.resolve_hit_rect(row_r) { self.set_rects.borrow_mut().push((idx, set.key, world)); }
                let presented = self.set_swipe.presented(out, &set.key, ctk::settle::CAROUSEL_SPRING);
                let swipe_off = paint_swipe_tray(
                    out, mount, theme, dialog, row_r, &set.swipe_actions, false, presented,
                    |ai| LibraryItem::SetSwipeAction(set.key, ai as u8),
                );
                let shifted = row_r.translate(-swipe_off, 0.0);
                let lifted = matches!(&self.drag, Some(LibraryDrag::SetReorder { reorder, .. }) if *reorder.source() == set.key);
                let drop_into = matches!(&self.drag, Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::IntoSet { set: s }), refusal: None, .. }) if *s == set.key);
                let (hit, node) = mount.form_hit(form_part(LibraryItem::Set(set.key), FormTarget::Activate), &set.label);
                let mut body_r = shifted;
                if set.hidden && swipe_off == 0.0 {
                    let (next_body, btn_r) = library_set_row_show_again_layout(out, theme, shifted, &show_again_label);
                    body_r = next_body;
                    let (sa_hit, sa_node) = mount.form_hit(form_part(LibraryItem::SetShowAgain(set.key), FormTarget::Activate), &show_again_label);
                    let sa_st = MountedButton { hit: sa_hit, node: sa_node, enabled: true }
                        .bind(out, owner, btn_r, ButtonParent::Node(dialog), || ctk::a11y::action_button(show_again_label.as_ref(), btn_r));
                    paint_library_button(out, theme, CapyButton::Standard, btn_r, Some(&show_again_label), None, sa_st);
                }
                let st = bind_interactive_row(out, owner, dialog, hit, node, body_r, vp, self.drag_cursor_for_set(lib, set.key, loc), || set_row_a11y(set, body_r))
                    .with(Interaction::SELECTED, set.selected);
                let count = (!set.hidden).then_some(set.count);
                let paint_inner = |out: &mut CapyPaintCtx<'_>| {
                    paint_library_set_row(out, theme, shifted, set.icon, &set.label, count, st, set.hidden || lifted, set.highlighted || drop_into, drop_into);
                };
                if swipe_off > 0.0 { out.with_clip(row_r, Radii::ZERO, paint_inner); } else { paint_inner(out); }
                if let Some(LibraryDrag::SetReorder { drop: Some(LibraryDrop::SetSlot { target, slot }), .. }) = &self.drag && *target == set.key {
                    paint_layer_drop_hint(out, theme, row_r, row_r, drop_position(slot.after));
                }
            }
            emit_offscreen_a11y(out, owner, dialog, vp, lib.sets.len(), &visible, |idx| {
                let set = &lib.sets[idx];
                let r = sets_list.row(row_w, idx).translate(vp.x + pad_x, vp.y + sets_rel_y);
                (item_node(LibraryItem::Set(set.key), FormTarget::Activate), r, set_row_a11y(set, r))
            });

            let new_r = Rect::new(vp.x + pad_x, vp.y + new_rel_y, row_w, row_h);
            if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::NewSet, &new_set_label, new_r, vp, in_scroll_hit_range(new_r.translate(0.0, -offset_y), vp), false, || ctk::a11y::action_button(new_set_label.as_ref(), new_r)) {
                paint_library_set_row(out, theme, new_r, "layer-plus-symbolic", &new_set_label, None, st, false, false, false);
            }
        });
    }

    fn narrow_chip_metrics(&self, out: &CapyPaintCtx<'_>, theme: &CapyTheme, recent_label: &str, lib: &layer_ui::BrushLibraryView) -> NarrowChipCache {
        let mut key = hash_key((recent_label, lib.sets.len(), theme.metrics.typography.body.size.to_bits()));
        for set in &lib.sets { key = hash_key((key, set.key, set.label.as_ref())); }
        if let Some(cached) = self.narrow_chips.borrow().as_ref().filter(|c| c.key == key) { return cached.clone(); }
        let recent_w = narrow_chip_width(out, theme, recent_label);
        let mut x = recent_w + bl::CHIP_GAP;
        let mut spans = Vec::with_capacity(lib.sets.len());
        for set in &lib.sets {
            let w = narrow_chip_width(out, theme, &set.label);
            spans.push((x, w));
            x += w + bl::CHIP_GAP;
        }
        let built = NarrowChipCache { key, recent_w, spans, plus_x: x, total_width: (x + bl::PLUS_CHIP_WIDTH).max(0.0) };
        *self.narrow_chips.borrow_mut() = Some(built.clone());
        built
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_narrow_chips(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (recent_label, new_set_label) = (loc.text(MessageId::BRUSH_LIBRARY_RECENT), loc.text(MessageId::BRUSH_LIBRARY_NEW_SET));
        let chips = self.narrow_chip_metrics(out, theme, &recent_label, lib);
        let mut offset_x = self.chips_scroll.offset_y();
        if self.pending_chip_reveal.replace(false) && vp.width > 0.0 {
            let target = if matches!(lib.source, LibrarySource::Recent) {
                Some((0.0, chips.recent_w))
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
        let (vis_min, vis_max) = (offset_x - bl::CHIP_GAP, offset_x + vp.width + bl::CHIP_GAP);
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
        let recent_r = Rect::new(vp.x, vp.y, chips.recent_w, vp.height);
        let recent_selected = matches!(lib.source, LibrarySource::Recent);
        if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::Recent, &recent_label, recent_r, vp, chips.recent_w >= vis_min && 0.0 <= vis_max, recent_selected, || recent_a11y(&recent_label, recent_r, recent_selected)) {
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
            let st = bind_interactive_row(out, owner, dialog, hit, node, r, vp, self.drag_cursor_for_set(lib, set.key, loc), || set_row_a11y(set, r))
                .with(Interaction::SELECTED, set.selected);
            paint_library_button(out, theme, CapyButton::Chip, r, Some(&set.label), None, st);
        }
        emit_offscreen_a11y(out, owner, dialog, vp, lib.sets.len(), &(first..vis_end), |idx| {
            let ((sx, sw), set) = (chips.spans[idx], &lib.sets[idx]);
            let r = Rect::new(vp.x + sx, vp.y, sw, vp.height);
            (item_node(LibraryItem::Set(set.key), FormTarget::Activate), r, set_row_a11y(set, r))
        });

        let plus_r = Rect::new(vp.x + chips.plus_x, vp.y, bl::PLUS_CHIP_WIDTH, vp.height);
        if let Some(st) = bind_scrolled_button(out, mount, LibraryItem::NewSet, &new_set_label, plus_r, vp, chips.plus_x + bl::PLUS_CHIP_WIDTH >= vis_min && chips.plus_x <= vis_max, false, || ctk::a11y::action_button(new_set_label.as_ref(), plus_r)) {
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
        let show_selection_bar = lib.select_mode || !lib.selected_ids.is_empty();
        let layout = LibraryMainLayout::compute(rect, show_selection_bar, !narrow || lib.renaming_set.is_some());
        if let Some(bar_r) = layout.bar {
            if show_selection_bar { self.paint_selection_bar(out, mount, bar_r, lib, loc, theme); }
            else { self.paint_set_header(out, mount, bar_r, lib, loc, theme); }
            layout.paint_divider(out, theme);
        }
        self.paint_brush_list(frame_ctx, out, mount, layout.list_viewport, lib, loc, theme);
    }

    fn paint_set_header(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let count_text = lib.set_count.to_string();
        let layout = LibrarySetHeaderLayout::compute(out, theme, rect, lib.active_set().is_some(), &count_text, &lib.set_title);
        if let Some(btn_r) = layout.more_button {
            let more_label = loc.text(MessageId::COMMON_MORE);
            let (hit, node) = mount.form_hit(form_part(LibraryItem::SetMenu, FormTarget::Activate), &more_label);
            let st = MountedButton { hit, node, enabled: true }.bind(out, owner, btn_r, ButtonParent::Node(dialog), || {
                let mut n = ctk::a11y::action_button(more_label.as_ref(), btn_r);
                n.set_has_popup(accesskit::HasPopup::Menu);
                n
            });
            paint_library_button(out, theme, CapyButton::Ghost, btn_r, None, Some("layer-more-symbolic"), st);
        }
        layout.paint_count(out, theme, &count_text);

        if lib.renaming_set.is_some() && lib.renaming_set == lib.active_set() && self.rename.is_open() {
            let field_r = layout.rename_field;
            let rename_tip = loc.text(MessageId::BRUSH_MENU_RENAME);
            let (hit, node) = mount.form_hit(form_part(LibraryItem::SetRename, FormTarget::Field), &rename_tip);
            let world = MountedControl { hit, spec: MountedFocus::Text.control(node, CursorIcon::Text), shape: MountedHitShape::Rect }
                .bind(out, owner, field_r, rect);
            let st = out.interaction_for_owned(&owner, &hit, Some(node));
            let val = self.rename.value();
            let err = lib.set_name_check.as_ref().and_then(|c| c.error(&val));
            self.rename.set_node(node);
            self.rename.place(world);
            TextFieldView { class: CapyTextInput::Field, field: &self.rename, rect: field_r, state: st, placeholder: None, invalid: err.is_some() }
                .paint(out, theme);
            if let Some(error) = err { paint_library_error_pill(out, theme, field_r, error, rect.width); }
            if out.declares_a11y() {
                out.a11y_owned(Some(dialog), node, owner, || self.rename.accessibility("brush-library-set-rename", &lib.set_title, field_r, err.is_some()));
                out.a11y_owned(Some(node), ctk::a11y::text_run_id(node), owner, || self.rename.text_run(field_r));
            }
        } else {
            if lib.set_own && lib.active_set().is_some() {
                let target = layout.rename_hit;
                let (hit, node) = mount.form_hit(form_part(LibraryItem::SetRename, FormTarget::Activate), &loc.text(MessageId::BRUSH_MENU_RENAME));
                MountedControl { hit, spec: MountedFocus::Button.control(node, CursorIcon::Text), shape: MountedHitShape::Rect }
                    .bind(out, owner, target, rect);
                if out.declares_a11y() {
                    out.a11y_owned(Some(dialog), node, owner, || ctk::a11y::action_button(lib.set_title.as_ref(), target));
                }
            }
            layout.paint_title(out, theme, lib.set_title.as_ref());
        }
    }

    fn paint_selection_bar(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let (move_lbl, copy_lbl, export_lbl, del_lbl, done_lbl) = (
            loc.text(MessageId::BRUSH_LIBRARY_MOVE_TO),
            loc.text(MessageId::BRUSH_LIBRARY_COPY_TO),
            loc.text(if lib.share_preferred { MessageId::BRUSH_LIBRARY_SHARE_SELECTED } else { MessageId::BRUSH_LIBRARY_EXPORT_SELECTED }),
            loc.text(MessageId::BRUSH_MENU_DELETE),
            loc.text(MessageId::COMMON_DONE),
        );
        let has_sel = !lib.selected_ids.is_empty();
        let layout = LibrarySelectionBarLayout::compute(out, theme, rect, &move_lbl, &copy_lbl, &export_lbl, &del_lbl, &done_lbl);
        for (item, r, label, enabled, class, popup) in [
            (LibraryItem::SelectDone, layout.done, done_lbl.as_ref(), true, CapyButton::Standard, false),
            (LibraryItem::SelectDelete, layout.delete, del_lbl.as_ref(), lib.has_own_selected, CapyButton::Destructive, false),
            (LibraryItem::SelectExport, layout.export, export_lbl.as_ref(), has_sel, CapyButton::Standard, false),
            (LibraryItem::SelectCopy, layout.copy, copy_lbl.as_ref(), has_sel, CapyButton::Standard, true),
            (LibraryItem::SelectMove, layout.move_btn, move_lbl.as_ref(), has_sel, CapyButton::Standard, true),
        ] {
            let (hit, node) = mount.form_hit(form_part(item, FormTarget::Activate), label);
            let st = MountedButton { hit, node, enabled }.bind(out, owner, r, ButtonParent::Node(dialog), || {
                let mut n = ctk::a11y::action_button(label, r);
                if !enabled { n.set_disabled(); }
                if popup { n.set_has_popup(accesskit::HasPopup::Menu); }
                n
            }).with(Interaction::DISABLED, !enabled);
            paint_library_button(out, theme, class, r, Some(label), None, st);
        }
        layout.paint_count(out, theme, lib.selected_count_label.as_str());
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
            let add_label = lib.active_set().map(|_| loc.text(MessageId::BRUSH_LIBRARY_ADD_BRUSHES));
            let empty = LibraryEmptyLayout::compute(out, theme, vp, &msg, add_label.as_deref());
            empty.paint_message(out, theme, &msg);
            if let (Some(btn_r), Some(label)) = (empty.add_button, add_label.as_deref()) {
                let (hit, node) = mount.form_hit(form_part(LibraryItem::EmptyAddBrushes, FormTarget::Activate), label);
                let st = MountedButton { hit, node, enabled: true }
                    .bind(out, owner, btn_r, ButtonParent::Node(dialog), || ctk::a11y::action_button(label, btn_r));
                paint_library_button(out, theme, CapyButton::Standard, btn_r, Some(label), None, st);
            }
            return;
        }

        let row_h = match lib.preview_size { BrushPreviewSize::Compact => bl::BRUSH_ROW_COMPACT, BrushPreviewSize::Large => bl::BRUSH_ROW_LARGE };
        let (pad_x, pad_y) = (theme.metrics.spacing.md, theme.metrics.spacing.sm);
        let list = VirtualList::new(lib.brushes.len(), row_h + bl::BRUSH_ROW_GAP, row_h);
        let state = frame_ctx.state();
        let generation = frame_ctx.frame().snapshot.map_or(0, |s| s.brush.toolbar_context_generation);
        let list_node = ctk::a11y::keyed_node(FloatingPanelId::BrushSettings.node().0, "brush-library-list");
        if out.declares_a11y() {
            out.a11y_owned(Some(dialog), list_node, owner, || container_node(Role::List, "brush-library-list", lib.set_title.as_ref(), ak_rect(vp), Vec::new()));
        }
        let area = DialogScrollArea {
            pool: &state.allocator, key: PropertyTarget::Scroll(OverlayScroll::BrushLibraryRows.key()),
            class: CapyClass, viewport: vp, content_height: list.height() + pad_y * 2.0, scrollbars: frame_ctx.frame().scrollbars,
        };
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key()));
        let (edit_tip, show_again_label) = (layer_ui::CommandId::EditBrush.localized_label(loc), loc.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN));
        let (can_reorder, multi_select, row_cursor) = (lib.active_set().is_some(), lib.select_mode || !lib.selected_ids.is_empty(), self.drag_cursor_default());

        self.rows_scroll.paint(out, theme, area, scroll_hit, |out, _| {
            let visible = list.rows(pad_y - self.rows_scroll.offset_y(), vp.height);
            let row_w = (vp.width - pad_x * 2.0).max(0.0);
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
                    out, mount, theme, list_node, row_r, &row.swipe_actions, !lib.select_mode, presented,
                    |ai| LibraryItem::BrushSwipeAction(row.id, ai as u8),
                );
                let tip_text = row.source_file.as_deref().map_or_else(|| row.label.to_string(), |f| format!("{} · {f}", row.label));
                let (row_hit, row_node) = mount.form_hit(form_part(LibraryItem::Brush(row.id), FormTarget::Activate), &tip_text);
                let row_st = out.interaction_for_owned(&owner, &row_hit, Some(row_node))
                    .with(Interaction::SELECTED, if multi_select { row.selected } else { row.active });
                let (chev_hit, chev_node) = mount.form_hit(form_part(LibraryItem::BrushChevron(row.id), FormTarget::Activate), &edit_tip);
                let chev_st = out.interaction_for_owned(&owner, &chev_hit, Some(chev_node));
                let show_again = row.hidden.then(|| {
                    let (sa_hit, sa_node) = mount.form_hit(form_part(LibraryItem::BrushShowAgain(row.id), FormTarget::Activate), &show_again_label);
                    (sa_hit, sa_node, out.interaction_for_owned(&owner, &sa_hit, Some(sa_node)))
                });
                let lifted = matches!(&self.drag, Some(LibraryDrag::BrushReorder { id_set, .. }) if id_set.contains(&row.id));
                let layout = paint_brush_preview_row(out, theme, BrushPreviewRowSpec {
                    key: hash_key(("brush-library-row", row.id)), rect: row_r, icon: row.icon, label: &row.label,
                    swatch: state.panels.shared.brush_swatch(row.id), changed: row.changed, unavailable: false, state: row_st,
                    library: Some(BrushLibraryRowSpec {
                        subtitle: row.location.as_deref().unwrap_or(""), own: row.own, pinned: row.pinned, hidden: row.hidden,
                        accent_ring: row.highlighted, select_mode: multi_select.then_some(row.selected),
                        grip: can_reorder && !multi_select, chevron: (row.active && !multi_select && !row.hidden && swipe_off == 0.0).then_some(chev_st),
                        show_again: show_again.as_ref().map(|(_, _, st)| (show_again_label.as_ref(), *st)),
                        swipe_offset: swipe_off, lifted,
                    }),
                });
                let mut body_hit_r = row_r.translate(-swipe_off, 0.0).intersect(row_r);
                if let Some(chev_r) = layout.chevron_rect {
                    body_hit_r.width = (chev_r.x - body_hit_r.x).max(0.0);
                    MountedButton { hit: chev_hit, node: chev_node, enabled: true }
                        .bind(out, owner, chev_r, ButtonParent::Node(list_node), || ctk::a11y::action_button(edit_tip.as_ref(), chev_r));
                }
                if let (Some((sa_hit, sa_node, _)), Some(sa_r)) = (show_again, layout.show_again_rect) {
                    body_hit_r.width = (sa_r.x - body_hit_r.x).max(0.0);
                    MountedButton { hit: sa_hit, node: sa_node, enabled: true }
                        .bind(out, owner, sa_r, ButtonParent::Node(list_node), || ctk::a11y::action_button(show_again_label.as_ref(), sa_r));
                }
                let _ = bind_interactive_row(out, owner, list_node, row_hit, row_node, body_hit_r, vp, row_cursor, || brush_row_a11y(row, body_hit_r, multi_select, edit_tip.as_ref()));
                if let Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::BrushSlot { row_id, slot, .. }), refusal: None, .. }) = &self.drag && *row_id == row.id {
                    paint_layer_drop_hint(out, theme, row_r, row_r, drop_position(slot.after));
                }
            }
            emit_offscreen_a11y(out, owner, list_node, vp, lib.brushes.len(), &visible, |idx| {
                let row = &lib.brushes[idx];
                let r = list.row(row_w, idx).translate(vp.x + pad_x, vp.y + pad_y);
                (item_node(LibraryItem::Brush(row.id), FormTarget::Activate), r, brush_row_a11y(row, r, multi_select, edit_tip.as_ref()))
            });
        });
    }

    fn paint_drag_overlay(&self, out: &mut CapyPaintCtx<'_>, theme: &CapyTheme) {
        let (pos, label, refusal) = match &self.drag {
            Some(LibraryDrag::BrushReorder { reorder, label, ids, pulled, refusal, .. }) if !*pulled => {
                (reorder.point(), if ids.len() > 1 { format!("{label} (+{})", ids.len() - 1) } else { label.clone() }, refusal.as_deref())
            }
            Some(LibraryDrag::SetReorder { reorder, label, refusal, .. }) => (reorder.point(), label.clone(), refusal.as_deref()),
            _ => return,
        };
        paint_library_drag_overlay(out, theme, pos, &label, refusal);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_swipe_tray(
    out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
    theme: &CapyTheme, parent: NodeId, row_r: Rect, actions: &[BrushSwipeAction], can_select: bool, presented: f32,
    item_for: impl Fn(usize) -> LibraryItem,
) -> f32 {
    let policy = BrushSwipePolicy::for_brush_actions(actions, can_select, row_r.width);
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

fn set_row_a11y(set: &layer_ui::LibrarySetRow, rect: Rect) -> accesskit::Node {
    let mut n = labeled_node(Role::Button, format!("brush-library-set-{}", set.key), &set.accessible_name, Some(rect));
    n.add_action(Action::ShowContextMenu);
    if set.selected { n.set_selected(true); }
    n
}

fn brush_row_a11y(row: &LibraryBrushRow, rect: Rect, multi_select: bool, edit_tip: &str) -> accesskit::Node {
    let mut n = labeled_node(Role::ListItem, format!("brush-library-row-{}", row.id), &row.accessible_name, Some(rect));
    n.add_action(Action::Click);
    n.add_action(Action::Focus);
    n.add_action(Action::ShowContextMenu);
    if multi_select {
        n.set_toggled(toggled(row.selected));
    } else if row.active {
        n.set_selected(true);
        if !row.hidden {
            n.set_description(edit_tip);
        }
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

fn tool_picker_rect_from_layout(ctx: &CapyEventCtx<'_>) -> Option<Rect> {
    let mount = ctx.state().brush_settings.library.mount.get()?;
    let hit = ctx.parts().overlay_hit(mount, &OverlayPart::Form(form_part(LibraryItem::ToolPicker, FormTarget::Activate)))?;
    ctx.rect_of(hit)
}

fn external_tool_set_chip_at(ctx: &CapyEventCtx<'_>, pos: [f32; 2]) -> Option<SetKey> {
    let snap = presented_snap(ctx)?;
    let (routed, _) = ctx.hits().hit_path(pos, &[]).find(|(routed, _)| {
        ctx.parts().with_panel(routed.target, |_, part| matches!(part, PanelPart::ToolChoice { .. })) == Some(true)
    })?;
    let (panel, PanelPart::ToolChoice { action, .. }) = ctx.parts().panel(routed.target)? else { return None };
    snap.brush.tool_panels.view(panel, &snap.brush.tool_set).groups.iter().find(|g| g.action == action).and_then(|g| g.set_key())
}

fn brush_drag_target_menu(lib: &layer_ui::BrushLibraryView, ids: &[u32], copy: bool, loc: &Localizer) -> ContextMenu {
    let sub = lib.destination_submenu(ids, copy, loc);
    ContextMenu { title: sub.label, sections: sub.sections }
}

fn set_drag_target_menu(lib: &layer_ui::BrushLibraryView, set: SetKey, loc: &Localizer) -> ContextMenu {
    let items: Vec<ContextMenuItem> = lib.tools.iter().map(|opt| {
        let mut item = ContextMenuItem::command(opt.label.to_string(), lib_action(BrushLibraryAction::MoveSet { set, tool: opt.tool }));
        item.icon = Some(Arc::from(opt.icon));
        if opt.tool == lib.tool { item.enabled = false; }
        else if let Some(reason) = lib.move_set_refusal_reason(set, opt.tool, loc) { item.enabled = false; item.hint = reason; }
        item
    }).collect();
    ContextMenu { title: loc.text(MessageId::BRUSH_LIBRARY_MOVE_TO_TOOL).to_string(), sections: vec![items] }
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

fn sync_spring_load(upd: &mut Update<AppIntent>, prev: Option<LibrarySpringTarget>, next: Option<LibrarySpringTarget>) {
    if prev != next {
        upd.push_intent(AppIntent::ScheduleLibrarySpringLoad(next));
    }
}

pub(crate) type SpringLoadMenu = (MenuSource, Option<(MountId, Option<NodeId>)>);

pub(crate) fn fire_spring_load(state: &mut HostState) -> Option<SpringLoadMenu> {
    let drag = state.brush_settings.library.drag.take()?;
    let snap = state.layout.snapshot.as_deref().or(state.snapshot.as_deref())?;
    let lib = library_view(Some(snap))?;
    let loc = &snap.settings.localization;
    let menu = match drag {
        LibraryDrag::BrushReorder { ids, copy, .. } => brush_drag_target_menu(lib, &ids, copy, loc),
        LibraryDrag::SetReorder { reorder, .. } => set_drag_target_menu(lib, *reorder.source(), loc),
        other => { state.brush_settings.library.drag = Some(other); return None; }
    };
    let opener = state.brush_settings.library.mount.get().map(|m| (m, item_node(LibraryItem::ToolPicker, FormTarget::Activate)));
    Some((MenuSource::Frozen(AppPopupKey::BrushLibrary { item: LibraryItem::ToolPicker }, Arc::new(menu)), opener))
}

pub(crate) fn fire_set_spring_load(state: &mut HostState, set: SetKey) -> Option<UiAction> {
    match state.brush_settings.library.drag.as_mut() {
        Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::IntoSet { set: dest }), refusal: None, spring, .. }) if *dest == set => {
            *spring = None;
            Some(lib_action(BrushLibraryAction::SelectSet { set }))
        }
        _ => None,
    }
}

pub(crate) fn gesture_offers(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>, ev: &PointerEvent, rect: Rect) -> Option<GestureOffers> {
    let FormPart { item: DialogItem::Brush(BrushItem::Library(item)), target: FormTarget::Activate } = part else { return None };
    let view = presented_snap(ctx)?.brush_settings.as_deref()?;
    let lib = view.library.as_deref()?;
    match item {
        LibraryItem::Brush(_) if !allows_drag_scroll(ev.source) => Some(GestureOffers::TAP | GestureOffers::DRAG),
        LibraryItem::Brush(_) => {
            let on_grip = !lib.select_mode && lib.selected_ids.is_empty() && lib.active_set().is_some()
                && ev.pos[0] <= rect.x + brush_row_grip_hit_width();
            Some(if on_grip { GestureOffers::TAP | GestureOffers::DRAG | GestureOffers::HOLD }
                 else { GestureOffers::TAP | GestureOffers::HORIZONTAL | GestureOffers::HOLD_DRAG })
        }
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
        LibraryItem::ToolPicker => Some(open_library_menu(ctx, item, view.library.as_deref()?.tool_picker_menu(), anchor, hit, node)),
        LibraryItem::Recent => act(BrushLibraryAction::SelectRecent),
        LibraryItem::Set(set) => {
            let lib = view.library.as_deref()?;
            if lib.active_set() == Some(set) && let Some(menu) = lib.set_menu(set, loc) {
                Some(open_library_menu(ctx, item, menu, anchor, hit, node))
            } else {
                act(BrushLibraryAction::SelectSet { set })
            }
        }
        LibraryItem::SetRename if target == FormTarget::Activate => act(BrushLibraryAction::BeginRenameSet { set: view.library.as_deref()?.active_set()? }),
        LibraryItem::SetMenu => {
            let lib = view.library.as_deref()?;
            Some(open_library_menu(ctx, item, lib.set_menu(lib.active_set()?, loc)?, anchor, hit, node))
        }
        LibraryItem::SetShowAgain(set) => act(BrushLibraryAction::ShowSet { set }),
        LibraryItem::NewSet => act(BrushLibraryAction::NewSet { tool: view.library.as_deref()?.tool }),
        LibraryItem::BrushChevron(id) => {
            ctx.state_mut().brush_settings.library.save_scroll_for_brush();
            act(BrushLibraryAction::OpenBrush { id })
        }
        LibraryItem::BrushShowAgain(id) => act(BrushLibraryAction::ShowBrush { id }),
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
        LibraryItem::SelectMove | LibraryItem::SelectCopy => {
            let lib = view.library.as_deref()?;
            if lib.selected_ids.is_empty() { return Some(Update::consumed()); }
            Some(open_library_menu(ctx, item, brush_drag_target_menu(lib, &lib.selected_ids, item == LibraryItem::SelectCopy, loc), anchor, hit, node))
        }
        LibraryItem::SelectExport => {
            let lib = view.library.as_deref()?;
            if lib.selected_ids.is_empty() {
                Some(Update::consumed())
            } else {
                act(BrushLibraryAction::RequestExport {
                    target: layer_ui::BrushExportTarget::Brushes {
                        ids: lib.selected_ids.clone(),
                        name: lib.set_title.to_string(),
                    },
                })
            }
        }
        LibraryItem::SelectDelete => {
            let lib = view.library.as_deref()?;
            let wanted: HashSet<u32> = lib.selected_ids.iter().copied().collect();
            let own: Vec<u32> = lib.brushes.iter().filter(|r| r.own && wanted.contains(&r.id)).map(|r| r.id).collect();
            if own.is_empty() { Some(Update::consumed()) } else { act(BrushLibraryAction::DeleteBrushes { ids: own }) }
        }
        LibraryItem::SelectDone => act(BrushLibraryAction::SetSelectMode { active: false }),
        LibraryItem::EmptyAddBrushes => act(BrushLibraryAction::OpenAddBrushes { set: view.library.as_deref()?.active_set()? }),
        LibraryItem::Brush(id) => {
            let lib = view.library.as_deref()?;
            let row = lib.brushes.iter().find(|r| r.id == id)?;
            if lib.select_mode { return act(BrushLibraryAction::ToggleRowSelection { id }); }
            if row.active {
                ctx.state_mut().brush_settings.library.save_scroll_for_brush();
                return act(BrushLibraryAction::OpenBrush { id });
            }
            Some(Update::intent(AppIntent::from(UiAction::SelectBrush { id })))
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
        LibraryItem::ToolPicker => Some(loc.text(MessageId::BRUSH_LIBRARY_BROWSE_TOOLS).to_string()),
        LibraryItem::Search => Some(loc.text(MessageId::BRUSH_LIBRARY_SEARCH).to_string()),
        LibraryItem::Recent => Some(loc.text(MessageId::BRUSH_LIBRARY_RECENT).to_string()),
        LibraryItem::NewSet => Some(loc.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string()),
        LibraryItem::Brush(id) => lib.and_then(|l| l.brushes.iter().find(|r| r.id == id)).map(|r| {
            r.source_file.as_deref().map_or_else(|| r.label.to_string(), |f| format!("{} · {f}", r.label))
        }),
        LibraryItem::BrushChevron(_) => Some(layer_ui::CommandId::EditBrush.localized_label(loc).to_string()),
        LibraryItem::Set(set) => lib.and_then(|l| l.sets.iter().find(|s| s.key == set)).map(|s| s.label.to_string()),
        LibraryItem::SetMenu => Some(loc.text(MessageId::COMMON_MORE).to_string()),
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
    let policy = BrushSwipePolicy::for_brush_actions(&row.swipe_actions, !lib.select_mode, if row_rect.width > 0.0 { row_rect.width } else { default_row_width() });
    let origin_probe = policy.offset(0.0, -host.brush_swipe.offset(&id)).max(0.0);
    let on_grip = !lib.select_mode && lib.selected_ids.is_empty() && lib.active_set().is_some()
        && ev.pos[0] <= row_rect.x + brush_row_grip_hit_width();
    if allows_drag_scroll(ev.source) && ev.gesture == Some(GestureIntent::Drag(GestureAxis::Horizontal)) && !on_grip && (policy.can_reveal() || policy.can_swipe_right(origin_probe)) {
        let origin = policy.offset(0.0, -host.brush_swipe.grab(id)).max(0.0);
        host.drag = Some(LibraryDrag::BrushSwipe(SwipeDrag { reorder: ReorderDrag::pickup(id, ev, row_rect), origin, policy }));
        return Update::consumed().with_capture();
    }
    host.brush_swipe.close();
    let ids: Arc<[u32]> = if row.selected && lib.selected_ids.len() > 1 { Arc::from(lib.selected_ids.as_slice()) } else { Arc::from([id]) };
    let id_set: HashSet<u32> = ids.iter().copied().collect();
    let kinds = lib.selected_kind_counts(&ids);
    let can_pull = ids.len() == 1;
    let panel_bounds = host.panel_bounds.get();
    host.drag = Some(LibraryDrag::BrushReorder {
        reorder: ReorderDrag::pickup(id, ev, row_rect), ids, id_set, kinds, from_index: Some(from_index),
        label: row.label.to_string(), source_set: lib.active_set(), copy: ev.modifiers.alt, can_pull, pulled: false, drop: None, spring: None, refusal: None,
    });
    if can_pull {
        ctx.state_mut().bubbles.interaction.press_pull(BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } }, ev, panel_bounds);
    }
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
    host.drag = Some(LibraryDrag::SetReorder {
        reorder: ReorderDrag::pickup(set, ev, set_rect), from_index, label: row.label.to_string(),
        horizontal: view.narrow || view.phone, drop: None, spring: None, refusal: None,
    });
    with_item_focus(Update::consumed().with_capture().with_pointer_cursor_capture().with_rebuild(), LibraryItem::Set(set), FormTarget::Activate)
}

fn step_swipe<K: Eq + Hash + Copy>(
    swipe: &mut SwipeDrag<K>, reveal: &mut SwipeReveal<K>, ev: &PointerEvent,
) -> (bool, bool, Update<AppIntent>) {
    let key = *swipe.reorder.source();
    match swipe.reorder.track(ev, || 0).intents_iter().next().copied() {
        Some(ReorderStep::Moved(pos)) => {
            reveal.track(key, swipe.policy.offset(swipe.origin, pos[0] - swipe.reorder.press()[0]));
            (true, false, Update::consumed().with_rebuild())
        }
        Some(ReorderStep::Dropped(pos)) => {
            let offset = swipe.policy.offset(swipe.origin, pos[0] - swipe.reorder.press()[0]);
            let (target, toggled) = swipe.policy.release_with_select(swipe.origin, offset, true);
            reveal.settle(key, target);
            (false, toggled, Update::consumed().with_release().with_a11y_changed())
        }
        Some(ReorderStep::Cancelled) => {
            let (target, _) = swipe.policy.release_with_select(swipe.origin, reveal.offset(&key), false);
            reveal.settle(key, target);
            (false, false, Update::consumed().with_release().with_a11y_changed())
        }
        None => (true, false, Update::consumed()),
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
    let loc = &snap.settings.localization;
    let picker_rect = tool_picker_rect_from_layout(ctx);
    let external_chip = external_tool_set_chip_at(ctx, ev.pos);
    let panel_bounds = ctx.state().brush_settings.library.panel_bounds.get();
    let list_bounds = ctx.state().brush_settings.library.list_bounds.get();
    let Some(mut drag) = ctx.state_mut().brush_settings.library.drag.take() else { return Update::ignored() };

    match &mut drag {
        LibraryDrag::BrushSwipe(swipe) => {
            let id = *swipe.reorder.source();
            let host = &mut ctx.state_mut().brush_settings.library;
            let (keep, toggled, mut upd) = step_swipe(swipe, &mut host.brush_swipe, ev);
            if keep { host.drag = Some(drag); }
            if toggled {
                upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::EnterSelectWith { id })));
            }
            upd
        }
        LibraryDrag::SetSwipe(swipe) => {
            let host = &mut ctx.state_mut().brush_settings.library;
            let (keep, _, upd) = step_swipe(swipe, &mut host.set_swipe, ev);
            if keep { host.drag = Some(drag); }
            upd
        }
        LibraryDrag::BrushReorder { reorder, ids, kinds, from_index, source_set, copy, can_pull, pulled, drop, spring, refusal, .. } => {
            let prev_spring = *spring;
            if *can_pull && (*pulled || (!panel_bounds.contains(ev.pos) && external_chip.is_none())) {
                let layout = ctx.layout_arc();
                let (step, mut upd) = crate::bubbles::BubblesController::track_pull_in(ctx.state_mut(), &layout, ev);
                match step {
                    ctk::PullStep::Pulled => {
                        *pulled = true;
                        sync_spring_load(&mut upd, prev_spring, None);
                        (*drop, *spring, *refusal) = (None, None, None);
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
            (*drop, *refusal) = (None, None);
            let mut next_spring = None;
            if let Some(chip_set) = external_chip {
                *drop = Some(LibraryDrop::IntoSet { set: chip_set });
                *refusal = lib.drop_refusal_for_counts(*kinds, chip_set, loc);
            } else if let Some(pr) = picker_rect && pr.contains(ev.pos) {
                *drop = Some(LibraryDrop::ToolPicker);
                next_spring = Some(LibrarySpringTarget::ToolPicker(pr));
            } else if let Some(dest) = ctx.state().brush_settings.library.set_rects.borrow().iter().find(|(_, _, r)| r.contains(ev.pos)).map(|(_, s, _)| *s) {
                *drop = Some(LibraryDrop::IntoSet { set: dest });
                *refusal = lib.drop_refusal_for_counts(*kinds, dest, loc);
                if refusal.is_none() && lib.active_set() != Some(dest) {
                    next_spring = Some(LibrarySpringTarget::Set(dest));
                }
            } else if list_bounds.contains(ev.pos) && let Some(dest) = lib.active_set() {
                let same_set = Some(dest) == *source_set;
                if !same_set || !*copy {
                    *refusal = if same_set { None } else { lib.drop_refusal_for_counts(*kinds, dest, loc) };
                    if refusal.is_none() {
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
                    if *can_pull { ctx.state_mut().bubbles.interaction.cancel_pull(); }
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    if refusal.is_none() {
                        match *drop {
                            Some(LibraryDrop::BrushSlot { set, slot, .. }) if Some(set) == *source_set && !*copy && ids.len() == 1 => {
                                let from = from_index.unwrap_or(0);
                                let to_index = slot.reorder_index(from, lib.brushes.len());
                                if to_index != from {
                                    upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ReorderBrush { id: ids[0], set, to_index })));
                                }
                            }
                            Some(LibraryDrop::BrushSlot { set, slot, .. }) => {
                                let action = if *copy {
                                    BrushLibraryAction::CopyBrushes { ids: Arc::clone(ids), destination: set, index: Some(slot.gap) }
                                } else {
                                    BrushLibraryAction::MoveBrushes { ids: Arc::clone(ids), destination: set, index: Some(slot.gap) }
                                };
                                upd.push_intent(AppIntent::from(lib_action(action)));
                            }
                            Some(LibraryDrop::IntoSet { set }) => {
                                let action = if *copy { BrushLibraryAction::CopyBrushes { ids: Arc::clone(ids), destination: set, index: None } }
                                             else { BrushLibraryAction::MoveBrushes { ids: Arc::clone(ids), destination: set, index: None } };
                                upd.push_intent(AppIntent::from(lib_action(action)));
                            }
                            Some(LibraryDrop::ToolPicker) => if let Some(pr) = picker_rect {
                                let menu = brush_drag_target_menu(lib, ids, *copy, loc);
                                upd.merge(open_library_menu(ctx, LibraryItem::ToolPicker, menu, pr, None, item_node(LibraryItem::ToolPicker, FormTarget::Activate)));
                            },
                            _ => {}
                        }
                    }
                    upd
                }
                ReorderStep::Cancelled => {
                    if *can_pull { ctx.state_mut().bubbles.interaction.cancel_pull(); }
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    upd
                }
            }
        }
        LibraryDrag::SetReorder { reorder, from_index, horizontal, drop, spring, refusal, .. } => {
            let set = *reorder.source();
            let prev_spring = *spring;
            let Some(step) = reorder.track(ev, || 0).intents_iter().next().copied() else {
                ctx.state_mut().brush_settings.library.drag = Some(drag);
                return Update::consumed();
            };
            (*drop, *refusal) = (None, None);
            let mut next_spring = None;
            if let Some(pr) = picker_rect && pr.contains(ev.pos) {
                *drop = Some(LibraryDrop::ToolPicker);
                next_spring = Some(LibrarySpringTarget::ToolPicker(pr));
            } else {
                let sets = ctx.state().brush_settings.library.set_rects.borrow();
                if let Some(slot) = drop_slot(sets.iter().map(|&(idx, _, r)| (idx, r)), ev.pos, *horizontal)
                    && let Some(target) = sets.iter().find(|(idx, _, _)| *idx == slot.item).map(|(_, key, _)| *key)
                {
                    *drop = Some(LibraryDrop::SetSlot { target, slot });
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
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    match *drop {
                        Some(LibraryDrop::ToolPicker) => if let Some(pr) = picker_rect {
                            let menu = set_drag_target_menu(lib, set, loc);
                            upd.merge(open_library_menu(ctx, LibraryItem::ToolPicker, menu, pr, None, item_node(LibraryItem::ToolPicker, FormTarget::Activate)));
                        },
                        Some(LibraryDrop::SetSlot { slot, .. }) => {
                            let to_index = slot.reorder_index(*from_index, lib.sets.len());
                            if to_index != *from_index {
                                upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ReorderSet { set, to_index })));
                            }
                        }
                        _ => {}
                    }
                    upd
                }
                ReorderStep::Cancelled => {
                    let mut upd = Update::consumed().with_release().with_rebuild();
                    sync_spring_load(&mut upd, prev_spring, None);
                    upd
                }
            }
        }
    }
}

fn handle_brush_row_click(ctx: &mut CapyEventCtx<'_>, lib: &layer_ui::BrushLibraryView, id: u32, ev: &PointerEvent) -> Update<AppIntent> {
    let host = &mut ctx.state_mut().brush_settings.library;
    if lib.select_mode || ev.modifiers.primary() {
        host.last_clicked_row = Some(id);
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::ToggleRowSelection { id })));
    }
    if ev.modifiers.shift
        && let Some(anchor) = host.last_clicked_row
        && let (Some(a), Some(b)) = (lib.brushes.iter().position(|r| r.id == anchor), lib.brushes.iter().position(|r| r.id == id))
    {
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SelectRows {
            ids: lib.brushes[a.min(b)..=a.max(b)].iter().map(|r| r.id).collect(),
        })));
    }
    host.last_clicked_row = Some(id);
    if ev.is_double_click() || lib.brushes.iter().any(|r| r.id == id && r.active) {
        host.save_scroll_for_brush();
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::OpenBrush { id })));
    }
    let mut upd = Update::intent(AppIntent::from(UiAction::SelectBrush { id }));
    if !lib.selected_ids.is_empty() {
        upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::SelectRows { ids: Vec::new() })));
    }
    upd
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    let focused = ctx.focused();
    let snap = latest_snap(ctx).cloned();
    let Some(view) = snap.as_ref().and_then(|s| s.brush_settings.as_deref()) else { return Update::ignored() };
    let Some(lib) = view.library.as_deref() else { return Update::ignored() };

    if key.keysym == KEYSYM_ESCAPE {
        if let Some(drag) = ctx.state_mut().brush_settings.library.drag.take() {
            let mut upd = Update::intent(AppIntent::ScheduleLibrarySpringLoad(None)).with_release().with_rebuild();
            if let LibraryDrag::BrushReorder { reorder, can_pull: true, .. } = drag {
                let viewport = ctx.layout().viewport;
                if let Some(cancel) = ctx.state_mut().bubbles.interaction.cancel_pull_intent(reorder.point(), viewport) {
                    upd.push_intent(cancel);
                }
            }
            return upd;
        }
        if lib.renaming_set.is_some() { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::CancelRenameSet))); }
        if !lib.search_query.is_empty() { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: String::new() }))); }
        if lib.select_mode || !lib.selected_ids.is_empty() { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSelectMode { active: false }))); }
        return Update::intent(AppIntent::from(UiAction::BrushSettings { action: BrushSettingsAction::Close }));
    }

    if let Some(item) = focused.and_then(|node| ctx.state().brush_settings.library.field_for_node(node)) {
        let upd = ctx.state_mut().brush_settings.library.field_mut(item).key(key);
        return upd.flat_map(|e| text_event_to_update(item, e, view));
    }
    if key.modifiers.primary_chord() && matches!(key.keysym, 0x46 | 0x66)
        && let Some(search) = item_node(LibraryItem::Search, FormTarget::Field)
    {
        return Update::consumed().with_focus(search);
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
            let ids = if row.selected && lib.selected_ids.len() > 1 { lib.selected_ids.clone() } else { vec![row.id] };
            return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepBrushes { ids, set, delta })));
        }
        if let Some(set) = lib.sets.iter().find(|s| item_node(LibraryItem::Set(s.key), FormTarget::Activate) == Some(node)) {
            return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::StepSet { set: set.key, delta })));
        }
    }
    if crate::panels::activation_key(key) && let Some(node) = focused && let Some(upd) = click_node(ctx, node) {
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

    use crate::tests::{apply_host_measurements, test_session_with_preset};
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
}
