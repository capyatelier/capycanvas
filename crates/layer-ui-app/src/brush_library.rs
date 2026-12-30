use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Action, ActionData, ActionRequest, CustomAction, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_node};
use ctk::paint::{ButtonParent, MountedButton, MountedControl, MountedFocus, MountedHitShape};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_RETURN, KEYSYM_SPACE, KEYSYM_TAB, KEYSYM_UP, context_menu_key};
use ctk::widget::RevealAlign;
use ctk::{
    CursorRole, DialogScrollArea, DropSlot, GestureAxis, GestureIntent, GestureOffers, Interaction,
    KeyPress, LocalHit, MountId, PointerEvent, ReorderDrag, ReorderStep, ScrollSpec, ScrollView,
    SwipeReveal, TextField, TextFieldEvent, TextFieldKind, TextFieldView, Update, VirtualList,
    allows_drag_scroll, button_pointer_update, drop_slot, hash_key, in_scroll_hit_range,
};
use ctk_scene::{CursorIcon, Radii, Rect};
use layer_ui::{
    BubbleGrab, BrushLibraryAction, BrushSettingsAction, BrushSettingsView, BrushSwipeAction,
    BrushSwipePolicy, BrushSwipeTone, ContextMenu, DrawerPicker, DrawerPickerSource,
    DrawerPickerView, LayerDropPosition, LibraryBrushRow, LibrarySource, Localizer, MessageId,
    SetKey, ToolSlotId, ToolVariant, UiAction, UiSnapshot,
};
use layer_ui_kit::components::brush_library::{
    LibraryDesktopLayout, LibraryEmptyLayout, LibraryMainLayout, LibraryNarrowLayout,
    LibraryPhoneLayout, SingleColumnPickerLayout, default_row_width, default_set_width,
    library_narrow_rename_field_rect, library_set_rename_field_rect, narrow_chip_width,
    paint_library_button, paint_library_drag_overlay, paint_library_error_pill,
    library_set_start_height, paint_library_note, paint_library_set_row, paint_library_set_start, wrapped_library_set_row_height, FontRowSpec, RowTrailing, font_note_fits, font_picture_width, font_row_height, paint_font_row,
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
use layer_ui_kit::{CapyClass, CapyTextInput, CapyTheme};

use crate::brush_settings::BrushItem;
use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use crate::drawers::{ListReveal, SheetMotion};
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
    Back, Search, Recent, Set(SetKey), SetRename, NewSet,
    Brush(u32), BrushChevron(u32), BrushSwipeAction(u32, u8), SetSwipeAction(SetKey, u8),
    ToolSet(ToolSlotId), ToolRow(ToolVariant), ToolChevron(ToolVariant), FilterSet(u64), FilterRow(u64),
    FontSet(layer_ui::fonts::FontGroup), FontRow(u64), FontFavorite(u64),
}

fn picker_set_item(key: &layer_ui::DrawerPickerSetKey) -> LibraryItem {
    match key {
        layer_ui::DrawerPickerSetKey::Slot { slot } => LibraryItem::ToolSet(*slot),
        layer_ui::DrawerPickerSetKey::FilterCategory { category } => LibraryItem::FilterSet(hash_key(category.as_ref())),
        layer_ui::DrawerPickerSetKey::FontGroup { group } => LibraryItem::FontSet(*group),
    }
}

fn picker_row_item(key: &layer_ui::DrawerPickerRowKey) -> LibraryItem {
    match key {
        layer_ui::DrawerPickerRowKey::Tool { variant } => LibraryItem::ToolRow(*variant),
        layer_ui::DrawerPickerRowKey::Filter { id } => LibraryItem::FilterRow(hash_key(id.as_ref())),
        layer_ui::DrawerPickerRowKey::Font { pick } => LibraryItem::FontRow(hash_key(&*pick.font)),
    }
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
    ShowUnder { tool: layer_ui::Tool, rect: Rect },
}

#[derive(Clone, Debug)]
struct SwipeDrag<K> { reorder: ReorderDrag<K>, origin: f32, policy: BrushSwipePolicy }

#[derive(Clone, Debug)]
enum LibraryDrag {
    BrushSwipe(SwipeDrag<u32>),
    FontSwipe(SwipeDrag<u64>),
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

struct ChipSpec<'a> {
    key: u64,
    item: LibraryItem,
    label: &'a str,
    selected: bool,
    set_key: Option<SetKey>,
}

#[derive(Clone, Debug)]
struct NarrowChipCache {
    key: u64,
    recent: Option<(f32, f32)>,
    spans: Vec<(f32, f32)>,
    plus_x: Option<f32>,
    total_width: f32,
}

pub(crate) struct BrushLibraryHost {
    pub(crate) sets_scroll: ScrollView,
    pub(crate) rows_scroll: ScrollView,
    pub(crate) chips_scroll: ScrollView,
    pub(crate) search_open: bool,
    search: TextField,
    rename: TextField,
    renaming_set: Option<SetKey>,
    brush_swipe: SwipeReveal<u32>,
    font_swipe: SwipeReveal<u64>,
    font_rects: RefCell<Vec<(u64, Rect)>>,
    set_swipe: SwipeReveal<SetKey>,
    row_rects: RefCell<Vec<(usize, u32, Rect)>>,
    set_rects: RefCell<Vec<(usize, SetKey, Rect)>>,
    narrow_chips: RefCell<Option<NarrowChipCache>>,
    panel_bounds: Cell<Rect>,
    list_bounds: Cell<Rect>,
    chip_reveal: ListReveal<()>,
    set_reveal: ListReveal<SetKey>,
    group_reveal: ListReveal<()>,
    row_reveal: ListReveal<()>,
    mount: Cell<Option<MountId>>,
    scroll_by_source: HashMap<LibrarySource, f32>,
    picker_scroll: HashMap<(DrawerPicker, DrawerPickerSource), f32>,
    picker_sets_scroll: HashMap<DrawerPicker, f32>,
    picker_chips_scroll: HashMap<DrawerPicker, f32>,
    last_picker: Option<(DrawerPicker, DrawerPickerSource, bool, bool)>,
    open_picker: Option<Option<DrawerPicker>>,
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
            font_swipe: SwipeReveal::default(),
            font_rects: RefCell::new(Vec::new()),
            set_swipe: SwipeReveal::default(),
            row_rects: RefCell::new(Vec::new()),
            set_rects: RefCell::new(Vec::new()),
            narrow_chips: RefCell::new(None),
            panel_bounds: Cell::new(Rect::ZERO),
            list_bounds: Cell::new(Rect::ZERO),
            chip_reveal: ListReveal::default(),
            set_reveal: ListReveal::default(),
            group_reveal: ListReveal::default(),
            row_reveal: ListReveal::default(),
            mount: Cell::new(None),
            scroll_by_source: HashMap::new(),
            picker_scroll: HashMap::new(),
            picker_sets_scroll: HashMap::new(),
            picker_chips_scroll: HashMap::new(),
            last_picker: None,
            open_picker: None,
            last_source: None,
            drag: None,
        }
    }
}

impl BrushLibraryHost {
    pub(crate) fn scroll_views(&self) -> [&ScrollView; 3] { [&self.sets_scroll, &self.rows_scroll, &self.chips_scroll] }
    pub(crate) fn scroll_views_mut(&mut self) -> [&mut ScrollView; 3] {
        self.flush_reveals(SheetMotion::Settling);
        [&mut self.sets_scroll, &mut self.rows_scroll, &mut self.chips_scroll]
    }
    pub(crate) fn flush_reveals(&mut self, motion: SheetMotion) {
        self.chip_reveal.commit(&mut self.chips_scroll, motion);
        self.set_reveal.commit(&mut self.sets_scroll, motion);
        self.group_reveal.commit(&mut self.sets_scroll, motion);
        self.row_reveal.commit(&mut self.rows_scroll, motion);
    }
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

    fn close_all_swipes(&mut self) -> bool { self.brush_swipe.close() | self.set_swipe.close() | self.font_swipe.close() }

    pub(crate) fn show_under_rect(&self) -> Option<Rect> {
        match &self.drag { Some(LibraryDrag::SetReorder { drop: Some(LibraryDrop::ShowUnder { rect, .. }), .. }) => Some(*rect), _ => None }
    }

    fn drag_cursor_default(&self) -> CursorIcon {
        match &self.drag {
            Some(LibraryDrag::BrushReorder { .. } | LibraryDrag::SetReorder { .. }) => CursorRole::Handle { lifted: true }.icon(),
            _ => CursorIcon::Default,
        }
    }

    fn save_picker_scroll(&mut self) {
        let Some((picker, source, phone, narrow)) = self.last_picker.take() else { return };
        self.picker_scroll.insert((picker, source), self.rows_scroll.offset_y());
        if phone && picker == DrawerPicker::Filters {
            if narrow {
                self.picker_chips_scroll.insert(picker, self.chips_scroll.offset_y());
            } else {
                self.picker_sets_scroll.insert(picker, self.sets_scroll.offset_y());
            }
        }
    }

    pub(crate) fn sync(&mut self, view: Option<&BrushSettingsView>, focused: Option<NodeId>, font_size: f32, scale: f32) {
        self.flush_reveals(SheetMotion::Settling);
        let Some(view) = view else {
            self.save_picker_scroll();
            self.open_picker = None;
            self.scroll_by_source.clear();
            self.last_source = None;
            self.sets_scroll.sync_offset(0.0, None);
            self.rows_scroll.sync_offset(0.0, None);
            self.chips_scroll.sync_offset(0.0, None);
            self.chip_reveal.clear();
            self.set_reveal.clear();
            self.group_reveal.clear();
            self.row_reveal.clear();
            self.font_swipe.close();
            self.panel_bounds.set(Rect::ZERO);
            self.list_bounds.set(Rect::ZERO);
            self.close_fields();
            return;
        };
        if let Some(tp) = view.drawer_picker.as_deref() {
            let reveal = self.open_picker != Some(Some(tp.picker));
            self.open_picker = Some(Some(tp.picker));
            if tp.picker.has_search() {
                self.sync_search_state(&tp.search_query, reveal, focused, font_size, scale);
            } else {
                self.search_open = false;
                self.search.close();
            }
            self.rename.close();
            self.renaming_set = None;
            let remember_phone_filters = view.phone && tp.picker == DrawerPicker::Filters;
            let key = (tp.picker, tp.source.clone());
            let state_key = (tp.picker, tp.source.clone(), view.phone, view.narrow);
            let remembered_rows = self.picker_scroll.get(&key).copied();
            if self.last_picker.as_ref() != Some(&state_key) {
                self.save_picker_scroll();
                self.font_swipe.close();
                self.rows_scroll.sync_offset(remembered_rows.unwrap_or(0.0), None);
                if remember_phone_filters {
                    if view.narrow && let Some(chips_x) = self.picker_chips_scroll.get(&tp.picker).copied() {
                        self.chips_scroll.sync_offset(chips_x, None);
                    } else if !view.narrow && let Some(sets_y) = self.picker_sets_scroll.get(&tp.picker).copied() {
                        self.sets_scroll.sync_offset(sets_y, None);
                    }
                }
                self.last_picker = Some(state_key);
            }
            if reveal {
                let chips = !(remember_phone_filters && view.narrow && self.picker_chips_scroll.contains_key(&tp.picker));
                let rows = !(remember_phone_filters && remembered_rows.is_some());
                for (list, wanted) in [(&self.chip_reveal, chips), (&self.row_reveal, rows)] {
                    if wanted { list.request((), RevealAlign::Nearest) } else { list.clear() }
                }
                if tp.picker == DrawerPicker::Fonts { self.group_reveal.request((), crate::drawers::open_reveal_align(view.phone)); }
            }
            return;
        }
        self.save_picker_scroll();
        let Some(lib) = view.library.as_deref() else {
            self.save_scroll_for_brush();
            self.close_fields();
            return;
        };
        let current = lib.family.map(|family| DrawerPicker::Brush { family });
        let reveal = match (self.open_picker, current) {
            (None, _) => true,
            (Some(prev), Some(next)) => prev != Some(next),
            (Some(_), None) => false,
        };
        self.open_picker = Some(current);
        self.sync_search_state(&lib.search_query, reveal, focused, font_size, scale);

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
            let align = crate::drawers::open_reveal_align(view.phone);
            if let Some(selected) = lib.sets.iter().find(|s| s.selected) {
                self.set_reveal.request(selected.key, align);
            }
            self.chip_reveal.request((), RevealAlign::Nearest);
            self.row_reveal.request((), align);
        }
        if let Some(set) = started_rename {
            self.set_reveal.request(set, RevealAlign::Nearest);
            self.chip_reveal.request((), RevealAlign::Nearest);
        }
        self.brush_swipe.close_unless(|id, _| lib.brushes.iter().any(|b| b.id == *id));
        self.set_swipe.close_unless(|set, _| lib.sets.iter().any(|s| s.key == *set));
    }

    fn close_fields(&mut self) {
        self.search_open = false;
        self.search.close();
        self.rename.close();
        self.renaming_set = None;
    }

    fn sync_search_state(&mut self, query: &str, reveal: bool, focused: Option<NodeId>, font_size: f32, scale: f32) {
        if reveal {
            self.search_open = !query.is_empty();
        }
        let search_node = item_node(LibraryItem::Search, FormTarget::Field);
        if !self.search.is_open() || (focused != search_node && self.search.value() != query) {
            self.search.open(query, font_size, scale);
        }
        if let Some(node) = search_node {
            self.search.set_node(node);
        }
        self.search.set_scale(scale);
    }

    pub(crate) fn initial_focus_node(view: &BrushSettingsView) -> Option<NodeId> {
        if let Some(tp) = view.drawer_picker.as_deref() {
            return tp
                .rows
                .iter()
                .find(|r| r.item.selected)
                .or_else(|| tp.rows.first())
                .and_then(|r| item_node(picker_row_item(&r.key), FormTarget::Activate))
                .or_else(|| {
                    tp.sets
                        .iter()
                        .find(|s| s.selected)
                        .and_then(|s| item_node(picker_set_item(&s.key), FormTarget::Activate))
                });
        }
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
        bottom_clearance: [f32; 2],
    ) {
        self.mount.set(out.mount_id(&mount.owner()));
        self.panel_bounds.set(panel_bounds);
        self.list_bounds.set(Rect::ZERO);
        self.row_rects.borrow_mut().clear();
        self.set_rects.borrow_mut().clear();
        self.font_rects.borrow_mut().clear();
        let narrow = view.narrow;
        let (main, strip_vp, sets_vp) = if narrow {
            let l = LibraryNarrowLayout::compute(rect, theme);
            (l.main, Some(l.strip_viewport), None)
        } else if view.phone {
            let l = LibraryPhoneLayout::compute(rect, theme);
            (l.main, None, Some(l.sets_viewport))
        } else {
            let l = LibraryDesktopLayout::compute(rect, theme);
            (l.main, None, Some(l.sets_viewport))
        };
        if let Some(tp) = view.drawer_picker.as_deref() {
            if tp.picker.is_single_column() {
                self.paint_single_column_picker(frame_ctx, out, mount, rect, tp, loc, theme, view.phone, bottom_clearance[0].max(bottom_clearance[1]));
                return;
            }
            if let Some(vp) = strip_vp {
                let items: Vec<_> = tp.sets.iter().map(|s| ChipSpec {
                    key: hash_key(&s.key), item: picker_set_item(&s.key),
                    label: &s.label, selected: s.selected, set_key: None,
                }).collect();
                self.paint_chip_strip(
                    frame_ctx, out, mount, vp, theme, 0, None, None, CursorIcon::Default, &items,
                    |i, r| picker_set_a11y(&tp.sets[i], loc, r),
                );
            } else if let Some(vp) = sets_vp {
                self.paint_picker_sets(frame_ctx, out, mount, vp, tp, loc, theme, view.phone, bottom_clearance[0]);
            }
            if tp.picker == DrawerPicker::Fonts {
                self.paint_font_list(frame_ctx, out, mount, main, tp, loc, theme, bottom_clearance[1]);
            } else {
                self.paint_picker_list(frame_ctx, out, mount, main, tp, loc, theme, view.phone, bottom_clearance[1]);
            }
            return;
        }
        let Some(lib) = view.library.as_deref() else { return };
        if let Some(vp) = strip_vp {
            let fixed = fixed_set_prefix(lib);
            let (recent_label, new_set_label) = (loc.text(MessageId::BRUSH_LIBRARY_RECENT), loc.text(MessageId::BRUSH_LIBRARY_NEW_SET));
            let items: Vec<_> = lib.sets.iter().map(|s| ChipSpec {
                key: hash_key(s.key), item: LibraryItem::Set(s.key),
                label: &s.label, selected: s.selected, set_key: Some(s.key),
            }).collect();
            self.paint_chip_strip(
                frame_ctx, out, mount, vp, theme, fixed,
                Some((&recent_label, matches!(lib.source, LibrarySource::Recent))),
                Some(&new_set_label), self.drag_cursor_default(), &items,
                |i, r| set_row_a11y(&lib.sets[i], i, lib.sets.len(), fixed, r, loc),
            );
        } else if let Some(vp) = sets_vp {
            self.paint_desktop_sets(frame_ctx, out, mount, vp, lib, loc, theme, bottom_clearance[0]);
        }
        self.paint_main_pane(frame_ctx, out, mount, main, lib, loc, theme, narrow, view.phone, bottom_clearance[1]);
        self.paint_drag_overlay(out, theme);
    }

    fn resolve_swatch(&self, state: &crate::host::HostState, snap: Option<&UiSnapshot>, id: u32)
        -> Option<layer_ui_kit::components::controls::BrushSwatchTexture>
    {
        if state.panels.shared.brush_swatch_needs_request(id, |untinted| snap.map_or(0, |s| s.brush_swatch_generation(untinted))) {
            let reqs = &mut state.demand.borrow_mut().requested_brush_swatches;
            if !reqs.contains(&id) { reqs.push(id); }
        }
        state.panels.shared.brush_swatch(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_single_column_picker(
        &self,
        frame_ctx: &CapyCtx<'_>,
        out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect,
        tp: &DrawerPickerView,
        loc: &Localizer,
        theme: &CapyTheme,
        phone: bool,
        bottom_extra: f32,
    ) {
        self.list_bounds.set(vp);
        self.chip_reveal.clear();
        self.set_reveal.clear();
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let list_node = ctk::a11y::keyed_node(FloatingPanelId::BrushSettings.node().0, "brush-library-list");
        if out.declares_a11y() {
            out.a11y_owned(Some(dialog), list_node, owner, || {
                container_node(Role::List, "brush-library-list", tp.title.as_ref(), ak_rect(vp), Vec::new())
            });
        }
        let layout = SingleColumnPickerLayout::compute(&tp.rows, &theme.metrics);
        let content_h = layout.content_height + bottom_extra;
        let offset_y = reveal_scroll(&self.row_reveal, self.rows_scroll.offset_y(), vp.height, content_h, |_| {
            let idx = tp.rows.iter().position(|r| r.item.selected)?;
            layout.row_y.get(idx).map(|&y| (y, layout.row_height))
        });
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibraryRows, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key()));
        let pad = theme.metrics.drawer.padding;
        let row_w = (vp.width - pad * 2.0).max(0.0);
        let chev_tip = layer_ui::CommandId::ShowToolSettingsBar.localized_label(loc);
        self.rows_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            for (idx, row) in tp.rows.iter().enumerate() {
                let r = Rect::new(vp.x + pad, vp.y + layout.row_y[idx], row_w, layout.row_height);
                let visible = in_scroll_hit_range(r.translate(0.0, -offset_y), vp);
                if !visible {
                    if out.declares_a11y()
                        && let Some(node) = item_node(picker_row_item(&row.key), FormTarget::Activate)
                    {
                        out.a11y_owned_scrolled(Some(list_node), node, owner, r, vp, || picker_row_a11y(row, idx, loc, r));
                    }
                    continue;
                }
                let tip = row.item.disabled_reason.as_deref().unwrap_or(&row.item.label);
                let (hit, node) = mount.form_hit(form_part(picker_row_item(&row.key), FormTarget::Activate), tip);
                let offered = match &row.item.action {
                    UiAction::ChooseToolVariant { anchor, .. } => frame_ctx.frame().snapshot.is_some_and(|s| {
                        s.controls.find_action(layer_ui::ControlOffers::choose_variant_surface(*anchor), &row.item.action).is_some()
                    }),
                    _ => true,
                };
                let st = MountedButton { hit, node, enabled: row.item.enabled && offered }
                    .bind(out, owner, r, ButtonParent::Node(list_node), || picker_row_a11y(row, idx, loc, r))
                    .with(Interaction::SELECTED, row.item.selected);
                let chevron = match &row.key {
                    layer_ui::DrawerPickerRowKey::Tool { variant: variant @ ToolVariant::Command { command } }
                        if phone && tp.picker == layer_ui::DrawerPicker::Select && row.item.selected && row.item.enabled && offered
                            && layer_ui::SelectionTool::ALL.iter().any(|tool| tool.command() == *command) =>
                    {
                        Some(mount.form_hit(form_part(LibraryItem::ToolChevron(*variant), FormTarget::Activate), &chev_tip))
                    }
                    _ => None,
                };
                let trailing = chevron.as_ref().map_or(RowTrailing::None, |(hit, node)| RowTrailing::Chevron(out.interaction_for_owned(&owner, hit, Some(*node))));
                let chevron_rect = with_scroll_top_fade(out, r, vp, offset_y, |out| {
                    paint_library_set_row(out, theme, picker_row_item(&row.key), r, row.item.icon, &row.item.label, 1, trailing, st, false, false, false)
                });
                if let Some(((hit, node), rect)) = chevron.zip(chevron_rect) {
                    MountedButton { hit, node, enabled: true }
                        .bind(out, owner, rect, ButtonParent::Node(list_node), || ctk::a11y::action_button(chev_tip.as_ref(), rect));
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_picker_sets(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, tp: &DrawerPickerView, loc: &Localizer, theme: &CapyTheme, phone: bool, bottom_extra: f32,
    ) {
        let m = &theme.metrics;
        let dr = &m.drawer;
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let phone_fonts = phone && tp.picker == DrawerPicker::Fonts;
        let (pad, row_h, lines) = if phone_fonts { (m.spacing.sm, dr.set_row_height.max(layer_ui_kit::metrics::brush_library::PHONE_SET_ROW_HEIGHT), 2) } else { (dr.padding, dr.set_row_height, 1) };
        let w = (vp.width - pad * 2.0).max(0.0);
        let asks = |set: &layer_ui::DrawerPickerSet| tp.picker == DrawerPicker::Fonts && set.count == 0;
        let mut next = pad;
        let places: Vec<(f32, f32)> = tp.sets.iter().map(|set| {
            let top = next + library_set_start_height(&set.start, m);
            let height = if asks(set) { row_h.max(wrapped_library_set_row_height(out, m, w, &set.label)) } else { row_h };
            next = top + height + dr.set_row_gap;
            (top, height)
        }).collect();
        let content_h = places.last().map_or(pad, |(top, height)| top + height) + pad + bottom_extra;
        let oy = reveal_scroll(&self.group_reveal, self.sets_scroll.offset_y(), vp.height, content_h, |()| {
            tp.sets.iter().position(|set| set.selected).map(|at| places[at])
        });
        self.chip_reveal.clear();
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibrarySets, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key()));
        self.sets_scroll.paint_at(out, theme, area, oy, scroll_hit, |out, _| {
            for (set, &(top, height)) in tp.sets.iter().zip(&places) {
                let r = Rect::new(vp.x + pad, vp.y + top, w, height);
                paint_library_set_start(out, theme, &set.start, r, pad);
                let (hit, node) = mount.form_hit(form_part(picker_set_item(&set.key), FormTarget::Activate), &set.label);
                let st = bind_interactive_row(out, owner, dialog, hit, node, r, vp, CursorIcon::Default, || picker_set_a11y(set, loc, r))
                    .with(Interaction::SELECTED, set.selected);
                let count = (!phone_fonts && !asks(set)).then(|| set.count.to_string());
                with_scroll_top_fade(out, r, vp, oy, |out| {
                    paint_library_set_row(out, theme, picker_set_item(&set.key), r, set.icon, &set.label, if asks(set) { 4 } else { lines }, count.as_deref().map_or(RowTrailing::None, RowTrailing::Count), st, false, false, false);
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_font_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, tp: &DrawerPickerView, loc: &Localizer, theme: &CapyTheme, bottom_extra: f32,
    ) {
        let owner = mount.owner();
        let state = frame_ctx.state();
        let pad = theme.metrics.drawer.padding;
        let row_w = (vp.width - pad * 2.0).max(0.0);
        let vp = tp.note.as_deref().map_or(vp, |note| paint_library_note(out, theme, vp, font_picture_width(row_w), note));
        let note_below = tp.rows.iter().any(|row| row.location.as_deref()
            .is_some_and(|note| !font_note_fits(out, theme, row_w, &row.item.label, note, row.favorite == Some(true))));
        state.demand.borrow_mut().requested_font_pictures = crate::FontPictureDemand { sample: tp.sample, width: font_picture_width(row_w) as u32, rows: Vec::new() };
        let selected = tp.rows.iter().position(|row| row.item.selected);
        self.paint_virtual_list(
            frame_ctx, out, mount, vp, theme, tp.set_title.as_ref(), &loc.text(MessageId::FONTS_NO_MATCHES), tp.rows.len(), selected, bottom_extra, font_row_height(theme, note_below),
            |out, mount, list_node, idx, r, oy| {
                let row = &tp.rows[idx];
                let layer_ui::DrawerPickerRowKey::Font { pick } = &row.key else { return };
                let picture = state.panels.shared.font_picture(pick, tp.sample);
                if r.max_y() > vp.y + oy && r.y < vp.max_y() + oy {
                    state.demand.borrow_mut().requested_font_pictures.rows.push((pick.clone(), picture.map(|picture| {
                        if picture.sample == 0 { crate::FontPictureShown::ReadyMade } else { crate::FontPictureShown::Own }
                    })));
                }
                let item = picker_row_item(&row.key);
                let LibraryItem::FontRow(font) = item else { return };
                if let Some((world, _)) = out.resolve_hit_rect(r) { self.font_rects.borrow_mut().push((font, world)); }
                let presented = self.font_swipe.presented(out, &font, ctk::settle::CAROUSEL_SPRING);
                let swipe_offset = paint_swipe_tray(out, mount, theme, list_node, r, row.favorite_action(loc).as_slice(), presented, |_| LibraryItem::FontFavorite(font));
                let (hit, node) = mount.form_hit(form_part(item, FormTarget::Activate), &row.item.label);
                let body = r.translate(-swipe_offset, 0.0).intersect(r);
                let st = bind_interactive_row(out, owner, list_node, hit, node, body, vp, CursorIcon::Default, || picker_row_a11y(row, idx, loc, body))
                    .with(Interaction::SELECTED, row.item.selected);
                with_scroll_top_fade(out, r, vp, oy, |out| paint_font_row(out, theme, font, FontRowSpec {
                    rect: r, name: &row.item.label, note: row.location.as_deref(), note_below, favorite: row.favorite == Some(true),
                    picture: picture.map(|picture| (picture.texture, picture.size)), swipe_offset, state: st,
                }));
            },
            |idx, r| (item_node(picker_row_item(&tp.rows[idx].key), FormTarget::Activate), r, picker_row_a11y(&tp.rows[idx], idx, loc, r)),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_picker_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, tp: &DrawerPickerView, loc: &Localizer, theme: &CapyTheme, phone: bool, bottom_extra: f32,
    ) {
        let owner = mount.owner();
        let state = frame_ctx.state();
        let snap = frame_ctx.frame().snapshot;
        let empty_msg = loc.text(MessageId::TOOL_PICKER_NO_MATCHES);
        let selected = tp.rows.iter().position(|r| r.item.selected);
        let flush_horizontal = phone && tp.picker == layer_ui::DrawerPicker::Filters;
        self.paint_virtual_list(
            frame_ctx, out, mount, vp, theme, tp.set_title.as_ref(), &empty_msg, tp.rows.len(), selected, bottom_extra, preview_row_height(theme, vp),
            |out, mount, list_node, idx, r, oy| {
                let row = &tp.rows[idx];
                let swatch = match &row.key {
                    layer_ui::DrawerPickerRowKey::Font { .. } => None,
                    layer_ui::DrawerPickerRowKey::Tool { variant } => {
                        layer_ui::tool_preview_id(*variant).and_then(|id| self.resolve_swatch(state, snap, id))
                    }
                    layer_ui::DrawerPickerRowKey::Filter { id } => {
                        let reqs = &mut state.demand.borrow_mut().requested_filter_previews;
                        if !reqs.contains(id) { reqs.push(id.clone()); }
                        state.panels.shared.filter_preview_texture(id).map(layer_ui_kit::components::controls::BrushSwatchTexture::Filter)
                    }
                };
                let tip = row.item.disabled_reason.as_deref().or(row.item.tooltip.as_deref()).unwrap_or(&row.item.label);
                let item = picker_row_item(&row.key);
                let (hit, node) = mount.form_hit(form_part(item, FormTarget::Activate), tip);
                let st = MountedButton { hit, node, enabled: row.item.enabled }
                    .bind(out, owner, r, ButtonParent::Node(list_node), || picker_row_a11y(row, idx, loc, r))
                    .with(Interaction::SELECTED, row.item.selected);
                with_scroll_top_fade(out, r, vp, oy, |out| {
                    paint_brush_preview_row(out, theme, BrushPreviewRowSpec {
                        key: hash_key(("drawer-picker-row", &row.key)), rect: r, icon: row.item.icon,
                        label: &row.item.label, swatch, erase_cutout: false, changed: false,
                        unavailable: !row.item.enabled, state: st,
                        library: Some(BrushLibraryRowSpec {
                            subtitle: row.location.as_deref().unwrap_or(""), own: false, pinned: false,
                            accent_ring: false, chevron: None, swipe_offset: 0.0, lifted: false, flush_horizontal,
                            raise_preview: false,
                        }),
                    })
                });
            },
            |idx, r| (item_node(picker_row_item(&tp.rows[idx].key), FormTarget::Activate), r, picker_row_a11y(&tp.rows[idx], idx, loc, r)),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_desktop_sets(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme, bottom_extra: f32,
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
        let content_h = new_rel_y + row_h + m.drawer.padding + bottom_extra;
        self.chip_reveal.clear();
        let offset_y = reveal_scroll(&self.set_reveal, self.sets_scroll.offset_y(), vp.height, content_h, |t| {
            let idx = lib.sets.iter().position(|s| s.key == *t)?;
            let slot = if idx < fixed { idx } else { idx + 1 };
            Some((top_pad + slot as f32 * stride, row_h))
        });
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibrarySets, vp, content_h);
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
                    paint_library_set_row(out, theme, LibraryItem::Recent, recent_r, "layer-star-symbolic", &recent_label, 1, RowTrailing::None, st, false, false, false);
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
            let offscreen_rename = self.rename.is_open()
                .then(|| lib.renaming_set.and_then(|key| lib.sets.iter().position(|s| s.key == key)))
                .flatten()
                .filter(|&idx| !(idx < usize::from(fixed_vis) || (idx >= fixed && visible.contains(&(idx - fixed)))));
            for idx in (0..usize::from(fixed_vis)).chain(visible.clone().map(|rel| rel + fixed)).chain(offscreen_rename) {
                let set = &lib.sets[idx];
                let row_r = Rect::new(vp.x + pad_x, row_y(idx), row_w, row_h);
                if let Some((world, _)) = out.resolve_hit_rect(row_r) { self.set_rects.borrow_mut().push((idx, set.key, world)); }
                if lib.renaming_set == Some(set.key) && self.rename.is_open() {
                    let st = Interaction::NONE.with(Interaction::SELECTED, set.selected);
                    with_scroll_top_fade(out, row_r, vp, offset_y, |out| {
                        paint_library_set_row(out, theme, LibraryItem::Set(set.key), row_r, set.icon, "", 1, RowTrailing::None, st, false, false, false);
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
                        let count = set.count.to_string();
                        paint_library_set_row(out, theme, LibraryItem::Set(set.key), shifted, set.icon, &set.label, 1, RowTrailing::Count(&count), st, lifted, set.highlighted || drop_into, drop_into);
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
                    paint_library_set_row(out, theme, LibraryItem::NewSet, new_r, "layer-plus-symbolic", &new_set_label, 1, RowTrailing::None, st, false, false, false);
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

    fn narrow_chip_metrics(
        &self, out: &CapyPaintCtx<'_>, theme: &CapyTheme,
        recent_label: Option<&str>, fixed: usize, plus: bool, items: &[ChipSpec<'_>],
    ) -> NarrowChipCache {
        let dr = &theme.metrics.drawer;
        let mut key = hash_key((
            recent_label, fixed, plus, items.len(),
            theme.metrics.typography.body.size.to_bits(), dr.chip_strip_height.to_bits(),
            dr.chip_gap.to_bits(), dr.chip_pad_x.to_bits(), dr.plus_chip_width.to_bits(),
        ));
        for chip in items { key = hash_key((key, chip.key, chip.label)); }
        if let Some(cached) = self.narrow_chips.borrow().as_ref().filter(|c| c.key == key) { return cached.clone(); }
        let mut x = 0.0;
        let mut spans = Vec::with_capacity(items.len());
        let mut push_range = |slice: &[ChipSpec<'_>], x: &mut f32| {
            for chip in slice {
                let w = narrow_chip_width(out, theme, chip.label);
                spans.push((*x, w));
                *x += w + dr.chip_gap;
            }
        };
        push_range(&items[..fixed], &mut x);
        let recent = recent_label.map(|label| {
            let rx = x;
            let rw = narrow_chip_width(out, theme, label);
            x += rw + dr.chip_gap;
            (rx, rw)
        });
        push_range(&items[fixed..], &mut x);
        let (plus_x, total_width) = if plus {
            (Some(x), (x + dr.plus_chip_width).max(0.0))
        } else {
            (None, (x - dr.chip_gap).max(0.0))
        };
        let built = NarrowChipCache { key, recent, spans, plus_x, total_width };
        *self.narrow_chips.borrow_mut() = Some(built.clone());
        built
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_chip_strip(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, theme: &CapyTheme, fixed: usize,
        recent: Option<(&str, bool)>, plus_label: Option<&str>, cursor: CursorIcon,
        items: &[ChipSpec<'_>], a11y: impl Fn(usize, Rect) -> accesskit::Node,
    ) {
        let dr = &theme.metrics.drawer;
        let chips = self.narrow_chip_metrics(out, theme, recent.map(|(l, _)| l), fixed, plus_label.is_some(), items);
        self.set_reveal.clear();
        let target = if recent.is_some_and(|(_, sel)| sel) {
            chips.recent
        } else {
            items.iter().position(|c| c.selected).and_then(|i| chips.spans.get(i).copied())
        };
        let offset_x = reveal_scroll(&self.chip_reveal, self.chips_scroll.offset_y(), vp.width, chips.total_width, |_| target);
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
        if let (Some((recent_label, recent_selected)), Some((rx, rw))) = (recent, chips.recent) {
            let recent_r = Rect::new(vp.x + rx, vp.y, rw, vp.height);
            if let Some(st) = bind_scrolled_button(
                out, mount, LibraryItem::Recent, recent_label, recent_r, vp,
                rx + rw >= vis_min && rx <= vis_max, recent_selected,
                || recent_a11y(recent_label, recent_r, recent_selected),
            ) {
                paint_library_button(out, theme, LibraryItem::Recent, recent_r, Some(recent_label), None, st);
            }
        }
        let first = chips.spans.partition_point(|&(x, w)| x + w < vis_min);
        let mut vis_end = first;
        while vis_end < chips.spans.len() && chips.spans[vis_end].0 <= vis_max {
            let idx = vis_end;
            vis_end += 1;
            let ((sx, sw), chip) = (chips.spans[idx], &items[idx]);
            let r = Rect::new(vp.x + sx, vp.y, sw, vp.height);
            if let Some(set_key) = chip.set_key && let Some((world, _)) = out.resolve_hit_rect(r) {
                self.set_rects.borrow_mut().push((idx, set_key, world));
            }
            let (hit, node) = mount.form_hit(form_part(chip.item, FormTarget::Activate), chip.label);
            let st = bind_interactive_row(out, owner, dialog, hit, node, r, vp, cursor, || a11y(idx, r))
                .with(Interaction::SELECTED, chip.selected);
            paint_library_button(out, theme, chip.item, r, Some(chip.label), None, st);
        }
        emit_offscreen_a11y(out, owner, dialog, vp, items.len(), &(first..vis_end), |idx| {
            let (sx, sw) = chips.spans[idx];
            let r = Rect::new(vp.x + sx, vp.y, sw, vp.height);
            (item_node(items[idx].item, FormTarget::Activate), r, a11y(idx, r))
        });
        if let (Some(new_set_label), Some(px)) = (plus_label, chips.plus_x) {
            let plus_r = Rect::new(vp.x + px, vp.y, dr.plus_chip_width, vp.height);
            if let Some(st) = bind_scrolled_button(
                out, mount, LibraryItem::NewSet, new_set_label, plus_r, vp,
                px + dr.plus_chip_width >= vis_min && px <= vis_max, false,
                || ctk::a11y::action_button(new_set_label, plus_r),
            ) {
                paint_library_button(out, theme, LibraryItem::NewSet, plus_r, None, Some("layer-plus-symbolic"), st);
            }
        }
        out.end_scroll(guard);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_virtual_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, theme: &CapyTheme, title: &str, empty_msg: &str,
        count: usize, selected_index: Option<usize>, bottom_extra: f32, row_h: f32,
        mut paint_row: impl FnMut(&mut CapyPaintCtx<'_>, &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>, NodeId, usize, Rect, f32),
        offscreen_a11y: impl Fn(usize, Rect) -> (Option<NodeId>, Rect, accesskit::Node),
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        self.list_bounds.set(out.resolve_hit_rect(vp).map_or(vp, |(world, _)| world));
        if count == 0 {
            LibraryEmptyLayout::compute(out, theme, vp, empty_msg).paint_message(out, theme, empty_msg);
            return;
        }
        let (pad, row_gap) = (theme.metrics.drawer.padding, theme.metrics.drawer.brush_row_gap);
        let row_w = (vp.width - pad * 2.0).max(0.0);
        let list = VirtualList::new(count, row_h + row_gap, row_h);
        let list_node = ctk::a11y::keyed_node(FloatingPanelId::BrushSettings.node().0, "brush-library-list");
        if out.declares_a11y() {
            out.a11y_owned(Some(dialog), list_node, owner, || container_node(Role::List, "brush-library-list", title, ak_rect(vp), Vec::new()));
        }
        let content_h = padded_stacked_height(count, row_h, row_gap, pad) + bottom_extra;
        let offset_y = reveal_scroll(&self.row_reveal, self.rows_scroll.offset_y(), vp.height, content_h, |_| {
            selected_index.map(|i| (pad + i as f32 * (row_h + row_gap), row_h))
        });
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibraryRows, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key()));
        self.rows_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            let visible = list.rows(pad - offset_y, vp.height);            for idx in visible.clone() {
                paint_row(out, mount, list_node, idx, list.row(row_w, idx).translate(vp.x + pad, vp.y + pad), offset_y);
            }
            emit_offscreen_a11y(out, owner, list_node, vp, count, &visible, |idx| {
                offscreen_a11y(idx, list.row(row_w, idx).translate(vp.x + pad, vp.y + pad))
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_main_pane(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme, narrow: bool, phone: bool, bottom_extra: f32,
    ) {
        let layout = LibraryMainLayout::compute(
            rect,
            theme,
            narrow && lib.renaming_set.is_some() && self.rename.is_open(),
        );
        if let Some(bar_r) = layout.rename_bar {
            let field_r = library_narrow_rename_field_rect(theme, bar_r);
            self.paint_rename_field(out, mount, field_r, bar_r, lib, loc, theme);
        }
        layout.paint_divider(out, theme);
        self.paint_brush_list(frame_ctx, out, mount, layout.list_viewport, lib, loc, theme, phone, bottom_extra);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_brush_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme, phone: bool, bottom_extra: f32,
    ) {
        let owner = mount.owner();
        let empty_msg = match &lib.source {
            LibrarySource::Set { .. } => loc.text(MessageId::BRUSH_LIBRARY_EMPTY_SET),
            LibrarySource::Search { .. } => loc.text(MessageId::BRUSH_LIBRARY_NO_MATCHES),
            LibrarySource::Recent => loc.text(MessageId::BRUSH_LIBRARY_RECENT_EMPTY),
        };
        let state = frame_ctx.state();
        let snap = frame_ctx.frame().snapshot;
        let edit_tip = layer_ui::CommandId::EditBrush.localized_label(loc);
        let (can_reorder, row_cursor) = (lib.active_set().is_some(), self.drag_cursor_default());
        let selected = lib.brushes.iter().position(|b| b.active);
        self.paint_virtual_list(
            frame_ctx, out, mount, vp, theme, lib.set_title.as_ref(), &empty_msg, lib.brushes.len(), selected, bottom_extra, preview_row_height(theme, vp),
            |out, mount, list_node, idx, row_r, offset_y| {
                let row = &lib.brushes[idx];
                let swatch = self.resolve_swatch(state, snap, row.id);
                if let Some((world, _)) = out.resolve_hit_rect(row_r) {
                    self.row_rects.borrow_mut().push((idx, row.id, world));
                }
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
                            swipe_offset: swipe_off, lifted, flush_horizontal: false,
                            raise_preview: phone,
                        }),
                    })
                });
                let body_hit_r = row_r.translate(-swipe_off, 0.0).intersect(row_r);
                let _ = bind_interactive_row(out, owner, list_node, row_hit, row_node, body_hit_r, vp, row_cursor, || {
                    brush_row_a11y(row, idx, lib.brushes.len(), can_reorder, body_hit_r, edit_tip.as_ref(), loc)
                });
                if let Some(chev_r) = layout.chevron_rect {
                    MountedButton { hit: chev_hit, node: chev_node, enabled: true }
                        .bind(out, owner, chev_r, ButtonParent::Node(list_node), || ctk::a11y::action_button(edit_tip.as_ref(), chev_r));
                }
                if let Some(LibraryDrag::BrushReorder { drop: Some(LibraryDrop::BrushSlot { row_id, slot, .. }), .. }) = &self.drag && *row_id == row.id {
                    paint_layer_drop_hint(out, theme, row_r, row_r, drop_position(slot.after));
                }
            },
            |idx, r| {
                let row = &lib.brushes[idx];
                (item_node(LibraryItem::Brush(row.id), FormTarget::Activate), r, brush_row_a11y(row, idx, lib.brushes.len(), can_reorder, r, edit_tip.as_ref(), loc))
            },
        );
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

fn preview_row_height(theme: &CapyTheme, vp: Rect) -> f32 { brush_library_row_height(theme, (vp.width - theme.metrics.drawer.padding * 2.0).max(0.0)) }

fn picker_set_a11y(set: &layer_ui::DrawerPickerSet, loc: &Localizer, r: Rect) -> accesskit::Node {
    let id = match &set.key {
        layer_ui::DrawerPickerSetKey::Slot { slot } => format!("drawer-picker-set-{slot:?}"),
        layer_ui::DrawerPickerSetKey::FilterCategory { category } => format!("drawer-picker-set-{category}"),
        layer_ui::DrawerPickerSetKey::FontGroup { group } => format!("drawer-picker-set-{group:?}"),
    };
    let mut node = labeled_node(Role::Button, id, set.accessible_name(loc), Some(r));
    if set.selected { node.set_selected(true); }
    node
}

fn picker_row_a11y(row: &layer_ui::DrawerPickerRow, idx: usize, loc: &Localizer, r: Rect) -> accesskit::Node {
    let mut node = labeled_node(Role::ListItem, format!("drawer-picker-row-{idx}"), row.accessible_name(loc), Some(r));
    if row.item.selected { node.set_selected(true); }
    if !row.item.enabled { node.set_disabled(); }
    node
}

pub(crate) fn scroll_area<'a>(frame_ctx: &'a CapyCtx<'_>, key: OverlayScroll, viewport: Rect, content_height: f32) -> DialogScrollArea<'a, PropertyTarget, CapyClass> {
    DialogScrollArea { pool: &frame_ctx.state().allocator, key: PropertyTarget::Scroll(key.key()), class: CapyClass, viewport, content_height, scrollbars: frame_ctx.frame().scrollbars }
}

pub(crate) fn reveal_scroll<T>(reveal: &ListReveal<T>, offset: f32, viewport: f32, content: f32, locate: impl FnOnce(&T) -> Option<(f32, f32)>) -> f32 {
    if viewport <= 0.0 { return offset; }
    reveal.place(offset, viewport, content, locate).unwrap_or_else(|| offset.clamp(0.0, (content - viewport).max(0.0)))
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
    if out.declares_a11y() { out.a11y_owned_scrolled(Some(parent), node, owner, rect, clip, make_node); }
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
    ctx.state().presented_snapshot(ctx.layout())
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
    let inner = match &action {
        UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } } => action.as_ref(),
        other => other,
    };
    snap.brush.tool_panels.view(panel, &snap.brush.tool_set).groups.iter().find(|g| &g.action == inner).and_then(|g| g.set_key())
}

fn open_library_menu(
    ctx: &CapyEventCtx<'_>, item: LibraryItem, model: ContextMenu, anchor: Rect, hit: Option<LocalHit>, node: Option<NodeId>,
) -> Update<AppIntent> {
    let opener = hit.map(|h| h.mount).or_else(|| ctx.state().brush_settings.library.mount.get()).map(|m| (m, node));
    let upd = Update::intent(MenuSource::Frozen(AppPopupKey::BrushLibrary { item }, Arc::new(model)).open(anchor, opener));
    match node { Some(n) => upd.with_focus(n), None => upd }
}

fn open_font_menu(ctx: &CapyEventCtx<'_>, view: &BrushSettingsView, node: NodeId) -> Option<Update<AppIntent>> {
    let row = view.drawer_picker.as_deref()?.rows.iter().find(|row| item_node(picker_row_item(&row.key), FormTarget::Activate) == Some(node))?;
    let item @ LibraryItem::FontRow(font) = picker_row_item(&row.key) else { return None };
    let menu = row.menu(&presented_snap(ctx)?.settings.localization)?;
    let anchor = ctx.state().brush_settings.library.font_rects.borrow().iter().find(|(known, _)| *known == font).map_or(Rect::ZERO, |(_, rect)| *rect);
    Some(open_library_menu(ctx, item, menu, anchor, None, Some(node)))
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
    let had_query = view.library.as_deref().is_some_and(|l| !l.search_query.is_empty())
        || view.drawer_picker.as_deref().is_some_and(|p| !p.search_query.is_empty());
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

pub(crate) fn gesture_offers(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>, ev: &PointerEvent, _rect: Rect) -> Option<ctk::LeafOffers> {
    let FormPart { item: DialogItem::Brush(BrushItem::Library(item)), target: FormTarget::Activate } = part else { return None };
    let view = presented_snap(ctx)?.brush_settings.as_deref()?;
    if matches!(item, LibraryItem::ToolSet(_) | LibraryItem::ToolRow(_) | LibraryItem::ToolChevron(_) | LibraryItem::FilterSet(_) | LibraryItem::FilterRow(_) | LibraryItem::FontSet(_)) {
        return Some(GestureOffers::TAP.into());
    }
    if matches!(item, LibraryItem::FontRow(_)) {
        return Some(ctk::LeafOffers::from(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, false, true)));
    }
    let lib = view.library.as_deref()?;
    let set_fixed = |set| lib.sets.iter().position(|s| s.key == set).is_some_and(|i| i < fixed_set_prefix(lib));
    match item {
        LibraryItem::Brush(id) => {
            let mut offers = ctk::LeafOffers::from(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, true, true));
            if !ctx.state().brush_settings.library.brush_swipe.is_open(&id) {
                offers = offers.with_tap(ctk::TapBinding::CONTROL);
            }
            Some(offers)
        }
        LibraryItem::Set(set) => Some(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, !set_fixed(set), !view.narrow).into()),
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
        LibraryItem::ToolSet(slot) => {
            ctx.state_mut().brush_settings.library.search_open = false;
            act(BrushLibraryAction::SelectDrawerPickerSet { key: layer_ui::DrawerPickerSetKey::Slot { slot } })
        }
        LibraryItem::FilterSet(_) | LibraryItem::FontSet(_) => {
            let key = view.drawer_picker.as_deref()?.sets.iter().find(|s| picker_set_item(&s.key) == item)?.key.clone();
            ctx.state_mut().brush_settings.library.search_open = false;
            act(BrushLibraryAction::SelectDrawerPickerSet { key })
        }
        LibraryItem::FontFavorite(_) => {
            let action = font_row(view, item)?.favorite_action(loc)?.action;
            ctx.state_mut().brush_settings.library.font_swipe.close();
            Some(Update::intent(AppIntent::from(action)).with_rebuild())
        }
        LibraryItem::ToolChevron(_) => {
            Some(Update::intent(AppIntent::from(UiAction::Phone {
                action: layer_ui::PhoneAction::SelectionToolBar,
            })))
        }
        LibraryItem::ToolRow(_) | LibraryItem::FilterRow(_) | LibraryItem::FontRow(_) => {
            let row = ctx.snapshot()?.brush_settings.as_deref()?.drawer_picker.as_deref()?
                .rows.iter().find(|r| picker_row_item(&r.key) == item && r.item.enabled)?;
            let action = match layer_ui::ControlOffers::tool_choice_surface(&row.item.action) {
                Some(surface) => ctx.wrap_live_control(surface, row.item.action.clone())?,
                None => row.item.action.clone(),
            };
            Some(Update::intent(AppIntent::from(action)))
        }
        LibraryItem::Search | LibraryItem::SetRename => None,
    }
}

fn font_row(view: &BrushSettingsView, item: LibraryItem) -> Option<&layer_ui::DrawerPickerRow> {
    let (LibraryItem::FontRow(font) | LibraryItem::FontFavorite(font)) = item else { return None };
    view.drawer_picker.as_deref()?.rows.iter().find(|row| picker_row_item(&row.key) == LibraryItem::FontRow(font))
}

pub(crate) fn trying_fonts(snap: &UiSnapshot) -> Option<&DrawerPickerView> {
    snap.brush_settings.as_deref()?.drawer_picker.as_deref().filter(|picker| picker.picker == DrawerPicker::Fonts)
}

pub(crate) fn font_drawer_takes(fonts: &DrawerPickerView, focused: Option<NodeId>, by_key: bool, key: &KeyPress) -> bool {
    let items = fonts.sets.iter().map(|set| picker_set_item(&set.key)).chain(fonts.rows.iter().map(|row| picker_row_item(&row.key)));
    let holds = |node| items.map(|item| item_node(item, FormTarget::Activate)).any(|item| item == Some(node));
    focused.is_some_and(holds) && !key.modifiers.chorded() && (
        matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN | KEYSYM_TAB) || context_menu_key(key)
            || by_key && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
    )
}

pub(crate) fn holds_row_menu(snap: &UiSnapshot, item: LibraryItem) -> bool {
    if snap.brush_settings.as_deref().is_some_and(|view| font_row(view, item).is_some()) { return true; }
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
        LibraryItem::Search => Some(loc.text(view.drawer_picker.as_deref().map_or(MessageId::BRUSH_LIBRARY_SEARCH, |picker| picker.picker.search_hint())).to_string()),
        LibraryItem::Recent => Some(loc.text(MessageId::BRUSH_LIBRARY_RECENT).to_string()),
        LibraryItem::NewSet => Some(loc.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string()),
        LibraryItem::Brush(id) => lib.and_then(|l| l.brushes.iter().find(|r| r.id == id)).map(|r| {
            r.source_file.as_deref().map_or_else(|| r.label.to_string(), |f| format!("{} · {f}", r.label))
        }),
        LibraryItem::BrushChevron(_) => Some(layer_ui::CommandId::EditBrush.localized_label(loc).to_string()),
        LibraryItem::ToolChevron(_) => Some(layer_ui::CommandId::ShowToolSettingsBar.localized_label(loc).to_string()),
        LibraryItem::Set(set) => lib.and_then(|l| l.sets.iter().find(|s| s.key == set)).map(|s| s.label.to_string()),
        LibraryItem::ToolSet(_) | LibraryItem::FilterSet(_) | LibraryItem::FontSet(_) => view.drawer_picker.as_deref().and_then(|p| p.sets.iter().find(|s| picker_set_item(&s.key) == item)).map(|s| s.label.to_string()),
        LibraryItem::ToolRow(_) | LibraryItem::FilterRow(_) | LibraryItem::FontRow(_) => view.drawer_picker.as_deref().and_then(|p| p.rows.iter().find(|r| picker_row_item(&r.key) == item)).map(|r| r.item.disabled_reason.as_deref().or(r.item.tooltip.as_deref()).unwrap_or(&r.item.label).to_string()),
        _ => None,
    }
}

pub(crate) fn secondary(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, rect: Rect, pos: Option<[f32; 2]>) -> Update<AppIntent> {
    let part = hit.and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(f) => Some(*f), _ => None }).flatten());
    let Some(FormPart { item: DialogItem::Brush(BrushItem::Library(lib_item)), .. }) = part else { return Update::consumed() };
    let mut upd = cancel_drag(ctx).unwrap_or_else(Update::consumed);
    let Some(snap) = presented_snap(ctx) else { return upd };
    let loc = &snap.settings.localization;
    let anchor = pos.map_or(rect, ctk::overlay::pointer_anchor);
    let font = snap.brush_settings.as_deref().and_then(|view| font_row(view, lib_item)?.menu(loc));
    let lib = library_view(Some(snap));
    let menu = font.or_else(|| match (lib_item, lib?) {
        (LibraryItem::Brush(id), lib) => lib.brush_menu(id, loc),
        (LibraryItem::Set(set), lib) => lib.set_menu(set, loc),
        _ => None,
    });
    let Some(menu) = menu else { return upd };
    upd.merge(open_library_menu(ctx, lib_item, menu, anchor, hit, item_node(lib_item, FormTarget::Activate)));
    if pos.is_some() { upd.with_release() } else { upd }
}

fn text_event_to_update(item: LibraryItem, event: TextFieldEvent, view: &BrushSettingsView) -> Update<AppIntent> {
    if let (LibraryItem::Search, TextFieldEvent::Edited(query)) = (item, &event) {
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: query.clone() }))).with_rebuild();
    }
    let Some(lib) = view.library.as_deref() else { return Update::consumed() };
    match (item, event) {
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

    if let Some((item @ LibraryItem::FontRow(font), target)) = lib_item {
        if matches!(ev.gesture, Some(GestureIntent::Drag(_) | GestureIntent::Hold)) { return begin_font_swipe(ctx, font, ev); }
        return button_pointer_update(ev, || {
            let host = &mut ctx.state_mut().brush_settings.library;
            let was_swiped = host.font_swipe.is_open(&font);
            host.close_all_swipes();
            let anchor = hit.and_then(|h| ctx.rect_of(h)).unwrap_or_default();
            let upd = if was_swiped { Update::consumed().with_a11y_changed() } else { activate_item(ctx, item, target, hit, anchor).unwrap_or_else(Update::consumed) };
            with_item_focus(upd, item, FormTarget::Activate)
        });
    }

    if let Some((item, target)) = lib_item {
        return button_pointer_update(ev, || {
            if !matches!(item, LibraryItem::BrushSwipeAction(..) | LibraryItem::SetSwipeAction(..) | LibraryItem::FontFavorite(_)) {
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

fn begin_font_swipe(ctx: &mut CapyEventCtx<'_>, font: u64, ev: &PointerEvent) -> Update<AppIntent> {
    let host = &mut ctx.state_mut().brush_settings.library;
    host.font_swipe.close_unless(|open, _| *open == font);
    if !allows_drag_scroll(ev.source) || ev.gesture != Some(GestureIntent::Drag(GestureAxis::Horizontal)) { return Update::consumed(); }
    let rect = host.font_rects.borrow().iter().find(|(known, _)| *known == font).map(|(_, rect)| *rect).unwrap_or_default();
    let policy = BrushSwipePolicy::new(1, true, if rect.width > 0.0 { rect.width } else { default_row_width() });
    let origin = policy.offset(0.0, -host.font_swipe.grab(font)).max(0.0);
    host.drag = Some(LibraryDrag::FontSwipe(SwipeDrag { reorder: ReorderDrag::pickup(font, ev, rect), origin, policy }));
    Update::consumed().with_capture()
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
    if allows_drag_scroll(ev.source) && ev.gesture == Some(GestureIntent::Drag(GestureAxis::Horizontal)) && !view.narrow && policy.can_reveal() {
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
        horizontal: view.narrow, drop: None,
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

fn cancel_drag(ctx: &mut CapyEventCtx<'_>) -> Option<Update<AppIntent>> {
    let drag = ctx.state_mut().brush_settings.library.drag.take()?;
    let mut upd = Update::intent(AppIntent::ScheduleLibrarySpringLoad(None)).with_rebuild();
    if let LibraryDrag::BrushReorder { reorder, .. } = drag {
        let viewport = ctx.layout().viewport;
        if let Some(cancel) = ctx.state_mut().bubbles.interaction.cancel_pull_intent(reorder.point(), viewport) { upd.push_intent(cancel); }
    }
    Some(upd)
}

fn continue_drag(ctx: &mut CapyEventCtx<'_>, ev: &PointerEvent) -> Update<AppIntent> {
    if matches!(ctx.state().brush_settings.library.drag, Some(LibraryDrag::BrushReorder { pulled: true, .. })) {
        let layout = ctx.layout_arc();
        let (step, upd) = crate::bubbles::BubblesController::track_pull_in(ctx.state_mut(), &layout, ev);
        if !matches!(step, ctk::PullStep::Pending | ctk::PullStep::Following) { ctx.state_mut().brush_settings.library.drag = None; }
        return upd.with_rebuild();
    }
    let snap = presented_snap(ctx).cloned();
    let lib = library_view(snap.as_ref());
    if lib.is_none() && !matches!(ctx.state().brush_settings.library.drag, Some(LibraryDrag::FontSwipe(_))) {
        return cancel_drag(ctx).map_or_else(Update::ignored, Update::with_release);
    }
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
        LibraryDrag::FontSwipe(swipe) => {
            let host = &mut ctx.state_mut().brush_settings.library;
            let (keep, upd) = step_swipe(swipe, &mut host.font_swipe, ev);
            if keep { host.drag = Some(drag); }
            upd
        }
        LibraryDrag::BrushReorder { reorder, from_index, source_set, copy, pulled, drop, spring, .. } => {
            let Some(lib) = lib else { return Update::ignored() };
            let id = *reorder.source();
            let prev_spring = *spring;
            if !panel_bounds.contains(ev.pos) && external_chip.is_none() {
                let layout = ctx.layout_arc();
                let (step, mut upd) = crate::bubbles::BubblesController::track_pull_in(ctx.state_mut(), &layout, ev);
                if step != ctk::PullStep::Pending {
                    sync_spring_load(&mut upd, prev_spring, None);
                    if step == ctk::PullStep::Pulled {
                        (*pulled, *drop, *spring) = (true, None, None);
                        ctx.state_mut().brush_settings.library.drag = Some(drag);
                    }
                    return upd.with_rebuild();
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
            let Some(lib) = lib else { return Update::ignored() };
            let set = *reorder.source();
            let Some(step) = reorder.track(ev, || 0).intents_iter().next().copied() else {
                ctx.state_mut().brush_settings.library.drag = Some(drag);
                return Update::consumed();
            };
            *drop = snap.as_ref().filter(|_| !panel_bounds.contains(ev.pos))
                .and_then(|snap| ctx.parts().show_under_target(ctx.hits(), |hit| ctx.rect_of(hit), snap, set, ev.pos))
                .map(|(tool, rect)| LibraryDrop::ShowUnder { tool, rect });
            if drop.is_none() {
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
                    match *drop {
                        Some(LibraryDrop::SetSlot { slot, .. }) => {
                            let to_index = slot.reorder_index(*from_index, lib.sets.len());
                            if to_index != *from_index {
                                upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ReorderSet { set, to_index })));
                            }
                        }
                        Some(LibraryDrop::ShowUnder { tool, .. }) => upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::ShowSetUnder { set, tool: Some(tool) }))),
                        _ => {}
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
    if key.keysym == KEYSYM_ESCAPE && let Some(upd) = cancel_drag(ctx) { return upd.with_release(); }
    let focused = ctx.focused();
    let snap = latest_snap(ctx).cloned();
    let Some(view) = snap.as_ref().and_then(|s| s.brush_settings.as_deref()) else { return Update::ignored() };
    let lib = view.library.as_deref();
    let picker = view.drawer_picker.as_deref();
    let has_search = lib.is_some() || picker.is_some_and(|p| p.picker.has_search());
    let search_query = lib.map(|l| l.search_query.as_str()).or_else(|| picker.map(|p| p.search_query.as_str()));
    let Some(search_query) = search_query else { return Update::ignored() };

    if key.keysym == KEYSYM_ESCAPE {
        if lib.is_some_and(|l| l.renaming_set.is_some()) { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::CancelRenameSet))); }
        if ctx.state().brush_settings.library.search_open || !search_query.is_empty() {
            let host = &mut ctx.state_mut().brush_settings.library;
            host.search_open = false;
            let _ = host.search.set_text("");
            let mut upd = if !search_query.is_empty() {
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
    if has_search
        && key.modifiers.primary_chord()
        && matches!(key.keysym, 0x46 | 0x66)
        && let Some(search) = item_node(LibraryItem::Search, FormTarget::Field)
    {
        let scale = ctx.layout().scale.max(0.5);
        let font_size = layer_ui_kit::CAPY_METRICS.typography.body.size;
        let host = &mut ctx.state_mut().brush_settings.library;
        host.search_open = true;
        if !host.search.is_open() {
            host.search.open(search_query, font_size, scale);
        }
        return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: search_query.to_string() })))
            .with_focus(search)
            .with_rebuild()
            .with_ime_changed();
    }
    if crate::panels::activation_key(key)
        && let Some(node) = focused
        && let Some(upd) = click_node(ctx, node).or_else(|| crate::brush_settings::click(ctx, node))
    {
        return upd;
    }
    if let Some(fonts) = picker.filter(|picker| picker.picker == DrawerPicker::Fonts)
        && let Some(at) = fonts.rows.iter().position(|row| focused.is_some() && item_node(picker_row_item(&row.key), FormTarget::Activate) == focused)
    {
        if context_menu_key(key) { return open_font_menu(ctx, view, focused.unwrap()).unwrap_or_else(Update::ignored); }
        if key.modifiers.alt || key.modifiers.primary() || !matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN) { return Update::ignored(); }
        let next = if key.keysym == KEYSYM_UP { at.checked_sub(1) } else { Some(at + 1) };
        let Some(row) = next.and_then(|next| fonts.rows.get(next)) else { return Update::consumed() };
        ctx.state().brush_settings.library.row_reveal.request((), RevealAlign::Nearest);
        return with_item_focus(Update::intent(AppIntent::from(row.item.action.clone())).with_rebuild(), picker_row_item(&row.key), FormTarget::Activate);
    }
    let Some(lib) = lib else { return Update::ignored() };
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
    let view = snap.brush_settings.as_deref()?;
    let lib = view.library.as_deref();
    if lib.is_none() && view.drawer_picker.is_none() { return None; }
    match req.action {
        Action::Click => click_node(ctx, req.target_node),
        Action::ShowContextMenu => match lib {
            Some(lib) => open_node_context_menu(ctx, lib, &snap.settings.localization, req.target_node),
            None => open_font_menu(ctx, view, req.target_node),
        },
        Action::CustomAction => {
            let lib = lib?;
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

fn padded_stacked_height(count: usize, row_h: f32, gap: f32, pad: f32) -> f32 {
    pad * 2.0 + count as f32 * row_h + count.saturating_sub(1) as f32 * gap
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
    fn button_menus_open_as_button_menus_pointing_at_their_button_and_context_gestures_as_context_menus() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use crate::panels::PanelPart;
        use layer_ui::{CustomizationAction, Panel, PhoneAction};
        use layer_ui_kit::CapyMenu;
        use layer_ui_kit::components::form::FormPart;

        enum Opener { Form(BrushItem), Panel(Panel, Option<u64>, fn(&PanelPart) -> bool, bool), SetChip }
        let menu_button: fn(&PanelPart) -> bool = |part| matches!(part, PanelPart::Menu { key, source, .. }
            if key.popup == CapyMenu::Button || matches!(source.key(), crate::popup::AppPopupKey::CanvasBarMenu { .. }));
        let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
        for (platform, size) in [(Platform::Android, [411, 891]), (Platform::Gtk, [1600, 960])] {
            let viewport = size.map(|v| v as f32);
            let show = |panel| if platform == Platform::Android {
                vec![UiAction::Phone { action: PhoneAction::Panel { panel } }]
            } else {
                vec![UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: true } }]
            };
            for (label, open, opener, class) in [
                ("brush drawer +", vec![UiAction::Invoke { command: CommandId::BrushLibrary }], Opener::Form(BrushItem::Add), CapyMenu::Button),
                ("brush editor more", vec![UiAction::Invoke { command: CommandId::EditBrush }], Opener::Form(BrushItem::Menu), CapyMenu::Button),
                ("Layers +", show(Panel::Layers), Opener::Panel(Panel::Layers, None, menu_button, false), CapyMenu::Button),
                ("Layers footer more", show(Panel::Layers), Opener::Panel(Panel::Layers, None, |part| matches!(part, PanelPart::LayerFooterMore { .. }), false), CapyMenu::Button),
                ("layer row secondary click", show(Panel::Layers), Opener::Panel(Panel::Layers, None, |part| matches!(part, PanelPart::LayerRow { .. }), true), CapyMenu::Context),
                ("Palettes +", show(Panel::Palettes), Opener::Panel(Panel::Palettes, Some(crate::panels::palettes::palette_selector_key()), menu_button, false), CapyMenu::Button),
                ("tool settings menu button", [vec![UiAction::Invoke { command: CommandId::Fill }], show(Panel::ToolSettings)].concat(), Opener::Panel(Panel::ToolSettings, None, menu_button, false), CapyMenu::Button),
                ("set chip secondary click", vec![UiAction::Invoke { command: CommandId::BrushLibrary }], Opener::SetChip, CapyMenu::Context),
            ].into_iter().filter(|(_, _, opener, _)| platform == Platform::Gtk || !matches!(opener, Opener::Panel(Panel::ToolSettings, ..))) {
                let case = format!("{platform:?} {label}");
                let mut session = test_session_with_preset(platform, size, WorkspacePreset::Painter);
                session.set_viewport(viewport, size).unwrap();
                for action in open { session.dispatch(action).unwrap(); }
                let mut host = WorkspaceHost::with_platform(platform);
                host.set_accessibility_active(true);
                host.set_reduced_motion(true);
                host.update_snapshot(apply_host_measurements(&mut session, viewport, 1.0, 1), 0);
                let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000);
                let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
                let form = |item: DialogItem| {
                    let node = OverlayPart::Form(FormPart { item, target: FormTarget::Activate }).node().unwrap();
                    let tree = host.build_accessibility_tree();
                    let b = tree.nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds())
                        .unwrap_or_else(|| panic!("{case}: opener shown"));
                    ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
                };
                let outcome = match opener {
                    Opener::Form(item) => host.pointer_click(center(form(DialogItem::Brush(item))), viewport, 2_000_000_000),
                    Opener::Panel(panel, reveal, pick, secondary) => {
                        let find = |host: &WorkspaceHost, pick: &dyn Fn(&PanelPart) -> bool| {
                            let layout = host.latest_layout();
                            layout.hits.iter().find_map(|(rect, hit)| layout.parts.panel(*hit).is_some_and(|(p, part)| p == panel && pick(&part)).then_some(*rect))
                                .unwrap_or_else(|| panic!("{case}: button shown"))
                        };
                        if let Some(local) = reveal {
                            let _ = host.pointer_click(center(find(&host, &|part| matches!(part, PanelPart::LocalButton { key } if *key == local))), viewport, 1_500_000_000);
                            let _ = host.build_scene(viewport, 1.0, Some(false), 1_600_000_000);
                        }
                        let at = center(find(&host, &|part| pick(part)));
                        if secondary { host.secondary_click(at, 2_000_000_000) } else { host.pointer_click(at, viewport, 2_000_000_000) }
                    }
                    Opener::SetChip => {
                        let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets[0].key;
                        let at = center(form(DialogItem::Brush(BrushItem::Library(LibraryItem::Set(set)))));
                        host.secondary_click(at, 2_000_000_000)
                    }
                };
                if host.active_menu_popup().is_none() {
                    for action in outcome.into_ui_actions() { session.dispatch(action).unwrap(); }
                    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1.0, 2), 2_100_000_000);
                    let _ = host.build_scene(viewport, 1.0, Some(false), 2_200_000_000);
                }
                let popup = host.active_menu_popup().unwrap_or_else(|| panic!("{case}: opens a menu")).clone();
                let ctk::PopupKind::Menu { menu, .. } = &popup.kind else { panic!("{case}: opens a menu") };
                assert_eq!(menu.menu_class(), class, "{case}");
                if class == CapyMenu::Button {
                    let _ = host.build_scene(viewport, 1.0, Some(false), 3_000_000_000);
                    let scene = host.menu_scene(Some(false), 1.0).unwrap();
                    assert!(scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Popover { outline, .. }
                        if outline.pointer.is_some_and(|p| !p.bounds().intersect(popup.anchor_rect.expand(2.0)).is_empty()))),
                        "{case}: the menu points at its button");
                }
            }
        }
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
        assert!(view.bounds.height <= layer_ui::DrawerScale::dialog().brush_dialog_height(), "floating Brushes height must fit the dialog height: {:?}", view.bounds);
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

        host.set_brush_swatch(eraser, 1, 1003, 160, 40, false);
        host.set_brush_swatch(own_eraser, 1, 1201, 160, 40, false);
        host.set_brush_swatch(charcoal, 1, 1027, 160, 40, false);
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

        let charcoal_set = lib.sets.iter().find(|s| s.key == SetKey::Builtin(ToolGroup::Charcoal)).unwrap().key;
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
        session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 7);
        host.update_snapshot(snap.clone(), 3_500_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 4_100_000_000);
        let vtree = host.build_accessibility_tree();
        let mb = vtree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("settings-bar-vector-eraser-mode-1"))
            .and_then(|(_, n)| n.bounds())
            .expect("vector eraser mode 1 is on the settings bar");
        let mode_out = host.pointer_click([((mb.x0 + mb.x1) * 0.5) as f32, ((mb.y0 + mb.y1) * 0.5) as f32], viewport, 4_500_000_000);
        let erase_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::Invoke { command: CommandId::EraseWholePaths });
        assert!(mode_out.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if Some(*source) == erase_ref
        )));

        let body_style = layer_ui_kit::CAPY_METRICS.typography.body;
        let narrow_row_text_w = 340.0 - layer_ui_kit::CAPY_METRICS.drawer.padding * 4.0
            - layer_ui_kit::CAPY_METRICS.icon.md
            - layer_ui_kit::CAPY_METRICS.spacing.sm;
        let _font_lock = crate::tests::lock_non_english_fonts();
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
    fn brush_rows_and_category_buttons_shrink_on_touch_contact_and_return_when_a_gesture_wins() {
        fn press_then_move(host: &mut WorkspaceHost, viewport: [f32; 2], (what, node): (impl std::fmt::Debug, accesskit::NodeId), travel: [f32; 2], down_t: u64) {
            let rest = host.build_scene(viewport, 1.0, Some(true), down_t - 100_000_000);
            assert!(rest.motion.declared_scales().is_empty(), "{what:?} rests unscaled");
            let tree = host.build_accessibility_tree();
            let b = tree.nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds()).unwrap_or_else(|| panic!("{what:?} is on screen"));
            let pt = [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32];
            let down = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, pt, viewport, down_t).with_device_ns(down_t));
            assert!(down.needs_rebuild, "{what:?}");
            let pressed = host.build_scene(viewport, 1.0, Some(true), down_t);
            assert_eq!(pressed.motion.declared_scales().len(), 1, "{what:?} shrinks on contact");
            assert!(pressed.motion.declared_scales()[0].target < 1.0, "{what:?}");
            let (move_t, to) = (down_t + 30_000_000, [pt[0] + travel[0], pt[1] + travel[1]]);
            let moved = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Move, to, viewport, move_t).with_device_ns(move_t));
            assert!(moved.needs_rebuild, "{what:?}");
            let returning = host.build_scene(viewport, 1.0, Some(true), move_t);
            assert_eq!(returning.motion.declared_scales().len(), 1, "{what:?}");
            assert_eq!(returning.motion.declared_scales()[0].target, 1.0, "{what:?} returns when a gesture wins");
            let _ = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Up, to, viewport, move_t + 16_000_000).with_device_ns(move_t + 16_000_000));
        }
        fn node_where(host: &mut WorkspaceHost, matches: impl Fn(&accesskit::Node) -> bool) -> accesskit::NodeId {
            host.build_accessibility_tree().nodes.iter().find(|(_, n)| matches(n)).map(|(id, _)| *id).unwrap()
        }

        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        session.set_viewport(viewport, [1200, 800]).unwrap();
        let show = |session: &mut layer_ui::UiSession<_>, panel| {
            session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetPanelVisible { panel, visible: true } }).unwrap();
        };
        show(&mut session, layer_ui::Panel::Brushes);
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);
        let mut down_t = 1_000_000_000;
        let group_chip = node_where(&mut host, |n| n.author_id() == Some("tool-group-1"));
        press_then_move(&mut host, viewport, ("Tool Set category chip", group_chip), [0.0, -48.0], down_t);

        session.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
        show(&mut session, layer_ui::Panel::FilterTypes);
        show(&mut session, layer_ui::Panel::Adjustments);
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), down_t + 500_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), down_t + 510_000_000);
        let adjustment = &snap.document.adjustments[0].label;
        let panel_rows = [
            ("Tool Set tool row", node_where(&mut host, |n| n.author_id() == Some("tool-subtool-1"))),
            ("Filter Type row", node_where(&mut host, |n| n.author_id() == Some("filter-type-tone"))),
            ("Adjustments row", node_where(&mut host, |n| n.role() == accesskit::Role::Button && n.label() == Some(&**adjustment))),
        ];
        for (what, node) in panel_rows {
            down_t += 1_000_000_000;
            press_then_move(&mut host, viewport, (what, node), [0.0, -48.0], down_t);
        }

        let opener = host.target_rect(crate::TargetQuery::HeaderTool(
            layer_ui::ToolbarControl::Command { command: CommandId::Eraser },
        )).unwrap();
        let opener_pt = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
        down_t += 1_000_000_000;
        for t in [down_t, down_t + 50_000_000] {
            for a in host.pointer_click(opener_pt, viewport, t).into_ui_actions() { session.dispatch(a).unwrap(); }
            snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
            host.update_snapshot(snap.clone(), t + 10_000_000);
            let _ = host.build_scene(viewport, 1.0, Some(true), t + 20_000_000);
        }
        let lib = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
        let set = LibraryItem::Set(lib.sets[super::fixed_set_prefix(lib)].key);
        for (item, travel) in [
            (LibraryItem::Brush(lib.brushes[0].id), [-48.0, 0.0]),
            (LibraryItem::Recent, [0.0, -48.0]),
            (set, [0.0, -48.0]),
            (LibraryItem::NewSet, [0.0, -48.0]),
        ] {
            down_t += 1_000_000_000;
            press_then_move(&mut host, viewport, (item, item_node(item, FormTarget::Activate).unwrap()), travel, down_t);
        }

        let mut narrow = (*snap).clone();
        std::sync::Arc::make_mut(narrow.brush_settings.as_mut().unwrap()).narrow = true;
        down_t += 1_000_000_000;
        host.update_snapshot(std::sync::Arc::new(narrow), down_t);
        let _ = host.build_scene(viewport, 1.0, Some(true), down_t + 10_000_000);
        for item in [LibraryItem::Recent, set] {
            down_t += 1_000_000_000;
            press_then_move(&mut host, viewport, (item, item_node(item, FormTarget::Activate).unwrap()), [-48.0, 0.0], down_t);
        }
    }

    #[test]
    fn fill_and_shape_drawer_shares_host_without_plus_and_isolates_search_and_scroll() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use layer_ui::{DrawerPicker, FigureShape, HeaderItem, ToolSlotId, ToolVariant, ToolbarControl};
        use layer_ui_kit::components::form::FormPart;

        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let fill_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } } => Some(e.id),
            _ => None,
        }).unwrap();
        let brush_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } } => Some(e.id),
            _ => None,
        }).unwrap();
        let _ = apply_host_measurements(&mut session, viewport, 1.0, 0);
        session.dispatch(UiAction::ActivateHeaderItem { id: fill_id }).unwrap();
        session.dispatch(UiAction::ActivateHeaderItem { id: fill_id }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        assert_eq!(snap.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::FillAndShape));

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap.clone(), 0);
        let built = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let fill_preview_id = layer_ui::tool_preview_id(ToolVariant::Command { command: CommandId::Fill }).unwrap();
        assert!(built.panels.requested_brush_swatches.contains(&fill_preview_id), "Fill row requests bundled tool preview");
        host.set_brush_swatch(fill_preview_id, 1, 7001, 400, 162, false);
        assert!(ctk::async_results::take_invalidation());
        let tree = host.build_accessibility_tree();
        let node_bounds = |tree: &accesskit::TreeUpdate, item: DialogItem, target: FormTarget| {
            let nid = OverlayPart::Form(FormPart { item, target }).node()?;
            tree.nodes.iter().find(|(id, _)| *id == nid).and_then(|(_, n)| n.bounds())
        };
        assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Add), FormTarget::Activate).is_none());
        assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::Recent)), FormTarget::Activate).is_none());
        assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::NewSet)), FormTarget::Activate).is_none());
        let search_b = node_bounds(&tree, DialogItem::Brush(BrushItem::SearchToggle), FormTarget::Activate).expect("search button");
        let shape_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolSet(ToolSlotId::Figure))), FormTarget::Activate).expect("Shape set");
        let fill_row_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Fill }))), FormTarget::Activate).expect("Fill row");
        assert!(shape_b.x1 <= fill_row_b.x0 + 1.0, "two-column layout keeps sets rail left of rows");
        let fill_row_h = (fill_row_b.y1 - fill_row_b.y0) as f32;

        let click_shape = host.pointer_click([((shape_b.x0 + shape_b.x1) * 0.5) as f32, ((shape_b.y0 + shape_b.y1) * 0.5) as f32], viewport, 1_100_000_000);
        for a in click_shape.into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 1_200_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_300_000_000);
        let tree = host.build_accessibility_tree();
        let rect_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Figure { shape: FigureShape::Rectangle }))), FormTarget::Activate).expect("Rectangle row");
        let click_rect = host.pointer_click([((rect_b.x0 + rect_b.x1) * 0.5) as f32, ((rect_b.y0 + rect_b.y1) * 0.5) as f32], viewport, 1_400_000_000);
        assert!(click_rect.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::ChooseToolVariant { variant: ToolVariant::Figure { shape: FigureShape::Rectangle }, .. })
        )));
        for a in click_rect.into_ui_actions() { session.dispatch(a).unwrap(); }

        for (keysym, utf8, shape, t) in [
            (ctk::text_edit::KEYSYM_RETURN, "\r", FigureShape::Ellipse, 1_420_000_000u64),
            (0x20, " ", FigureShape::Polygon, 1_450_000_000),
        ] {
            let row_node = OverlayPart::Form(FormPart {
                item: DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Figure { shape }))),
                target: FormTarget::Activate,
            }).node().unwrap();
            let _ = host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: row_node,
                data: None,
            }, t);
            let key_out = host.key_press(
                &ctk::KeyPress { keysym, utf8: utf8.into(), modifiers: ctk::KeyModifiers::default() },
                ctk::KeyPhase::Down(None),
                t + 10_000_000,
            );
            assert!(key_out.ui_actions().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                    if matches!(action.as_ref(), UiAction::ChooseToolVariant { variant: ToolVariant::Figure { shape: picked }, .. } if *picked == shape)
            )));
        }

        let open_search = host.pointer_click([((search_b.x0 + search_b.x1) * 0.5) as f32, ((search_b.y0 + search_b.y1) * 0.5) as f32], viewport, 1_500_000_000);
        for a in open_search.into_ui_actions() { session.dispatch(a).unwrap(); }
        let ime_out = host.ime_event(&ImeEvent { commit: Some("rad".into()), ..ImeEvent::default() }, 1_600_000_000);
        for a in ime_out.into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
        let picker = snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap();
        assert_eq!(picker.search_query, "rad");
        assert!(picker.rows.iter().all(|r| r.location.is_some()), "search results carry set subtitle");
        host.update_snapshot(snap.clone(), 1_650_000_000);
        let search_built = host.build_scene(viewport, 1.0, Some(true), 1_660_000_000);
        assert!(search_built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "Gradient")));

        session.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
        let brush_snap = apply_host_measurements(&mut session, viewport, 1.0, 4);
        assert_eq!(brush_snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap().search_query, "");
        host.update_snapshot(brush_snap, 1_700_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_500_000_000);
        let btree = host.build_accessibility_tree();
        assert!(node_bounds(&btree, DialogItem::Brush(BrushItem::Library(LibraryItem::Search)), FormTarget::Field).is_none());
        assert!(node_bounds(&btree, DialogItem::Brush(BrushItem::Add), FormTarget::Activate).is_some());
        let first_brush_id = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[0].id;
        let brush_row_b = node_bounds(&btree, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(first_brush_id))), FormTarget::Activate).expect("brush row");
        assert!((fill_row_h - (brush_row_b.y1 - brush_row_b.y0) as f32).abs() < 1.5, "Fill, Shape & Ruler row matches brush preview row height");

        let phone_vp = [390.0_f32, 844.0_f32];
        let mut phone_session = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Painter);
        let mut phone_layout = WorkspacePreset::Painter.layout(Platform::Android);
        phone_layout
            .insert_phone_tools(WorkspacePreset::Painter, None, &[ToolbarControl::ToolSlot { slot: ToolSlotId::Bucket }])
            .unwrap();
        phone_session
            .dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(layer_ui::WorkspaceState { layout: phone_layout, ..layer_ui::WorkspaceState::default() }),
            })
            .unwrap();
        let init_snap = apply_host_measurements(&mut phone_session, phone_vp, 1.0, 0);
        let bucket_id = init_snap
            .phone_bar
            .as_deref()
            .unwrap()
            .tiles
            .iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: ToolSlotId::Bucket }))
            .unwrap()
            .id;
        phone_session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Tool { tile: bucket_id } }).unwrap();
        phone_session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Tool { tile: bucket_id } }).unwrap();
        let phone_snap = apply_host_measurements(&mut phone_session, phone_vp, 1.0, 1);
        let mut phone_host = WorkspaceHost::with_platform(Platform::Android);
        phone_host.set_accessibility_active(true);
        phone_host.update_snapshot(phone_snap, 0);
        let _ = phone_host.build_scene(phone_vp, 1.0, Some(true), 2_000_000_000);
        let ptree = phone_host.build_accessibility_tree();
        let pshape = node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolSet(ToolSlotId::Figure))), FormTarget::Activate).expect("phone Shape rail row");
        let pfill = node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Fill }))), FormTarget::Activate).expect("phone Fill row");
        assert!(pshape.x1 <= pfill.x0 + 1.0, "phone two-column layout puts set rail left of rows");
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::NewSet)), FormTarget::Activate).is_none());
        let pruler = node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolSet(ToolSlotId::Ruler))), FormTarget::Activate);
        assert!(pruler.is_some(), "all phone rail sets emit a11y nodes");
    }

    #[test]
    fn select_drawer_renders_single_column_with_section_gaps_without_search_or_plus() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use ctk::text_edit::KEYSYM_RETURN;
        use layer_ui::{DrawerPicker, HeaderItem, PhoneAction, Theme, ToolSlotId, ToolVariant, ToolbarControl, WorkspaceState};
        use layer_ui_kit::components::brush_library::picker_drawer_height;
        use layer_ui_kit::components::form::FormPart;

        let viewport = [1200.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 900], WorkspacePreset::Painter);
        let select_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Select } } => Some(e.id),
            _ => None,
        }).unwrap();
        let _ = apply_host_measurements(&mut session, viewport, 1.0, 0);
        session.dispatch(UiAction::ActivateHeaderItem { id: select_id }).unwrap();
        session.dispatch(UiAction::ActivateHeaderItem { id: select_id }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        assert_eq!(snap.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let node_bounds = |tree: &accesskit::TreeUpdate, item: DialogItem, target: FormTarget| {
            let nid = OverlayPart::Form(FormPart { item, target }).node()?;
            tree.nodes.iter().find(|(id, _)| *id == nid).and_then(|(_, n)| n.bounds())
        };

        for (theme_pref, dark, t) in [(Theme::Light, false, 0u64), (Theme::Dark, true, 1_500_000_000)] {
            session.dispatch(UiAction::SetTheme { theme: Some(theme_pref) }).unwrap();
            snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
            host.update_snapshot(snap.clone(), t);
            let built = host.build_scene(viewport, 1.0, Some(dark), t + 1_000_000_000);
            let tree = host.build_accessibility_tree();

            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::SearchToggle), FormTarget::Activate).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Add), FormTarget::Activate).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::Search)), FormTarget::Field).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::Recent)), FormTarget::Activate).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::NewSet)), FormTarget::Activate).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolSet(ToolSlotId::Fill))), FormTarget::Activate).is_none());

            let lasso_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Lasso }))), FormTarget::Activate).expect("Lasso row");
            let poly_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::PolygonSelect }))), FormTarget::Activate).expect("Polygon row");
            let auto_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::AutoSelect }))), FormTarget::Activate).expect("Auto row");
            let crop_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Crop }))), FormTarget::Activate).expect("Crop row");
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::EditPoints }))), FormTarget::Activate).is_none());
            assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::CorrectLine }))), FormTarget::Activate).is_none());
            assert!((lasso_b.x0 - crop_b.x0).abs() < 1.0);
            assert!((lasso_b.x1 - crop_b.x1).abs() < 1.0);

            let drawer_rect = host.target_rect(crate::TargetQuery::Drawer).expect("Select drawer rect");
            let scale = layer_ui::DrawerScale::from_tile_height(48.0);
            let scaled_m = layer_ui_kit::CAPY_METRICS.for_drawer(scale);
            let picker_rows = &snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().rows;
            let expected_h = picker_drawer_height(picker_rows, &scaled_m);
            assert!((drawer_rect.height - expected_h).abs() < 1.5, "got {} expected {expected_h}", drawer_rect.height);
            assert!((drawer_rect.width - scale.select_drawer_width()).abs() < 1.5);
            let section_gap = (scaled_m.drawer.set_row_height * 0.5).round();
            assert!(((auto_b.y0 - poly_b.y1) as f32 - section_gap).abs() < 1.5);

            let title_x = built.scene.display_list.commands.iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "Select" && run.rect.x >= drawer_rect.x => Some(run.rect.x),
                _ => None,
            }).expect("Select title");
            assert!((title_x - (drawer_rect.x + 2.0 * scaled_m.drawer.padding)).abs() < 1.5);

            let palette = if dark { layer_ui_kit::CapyTheme::dark_default().palette } else { layer_ui_kit::CapyTheme::light_default().palette };
            let divider_count = built.scene.display_list.commands.iter().filter(|c| matches!(
                c,
                ctk_scene::DrawCmd::QuadSdf { rect, fill, .. }
                    if (rect.height - 1.0).abs() < 0.1
                        && rect.width > 120.0
                        && rect.x >= drawer_rect.x
                        && rect.max_x() <= drawer_rect.max_x() + 1.0
                        && rect.y >= lasso_b.y0 as f32
                        && rect.y <= crop_b.y1 as f32
                        && *fill == palette.border.0
            )).count();
            assert_eq!(divider_count, 0, "section breaks use a gap alone with no lines");
        }

        let ctrl_f = host.key_press(
            &ctk::KeyPress {
                keysym: 0x66,
                utf8: "f".into(),
                modifiers: ctk::KeyModifiers { ctrl: true, ..Default::default() },
            },
            ctk::KeyPhase::Down(None),
            2_600_000_000,
        );
        assert!(ctrl_f.ui_actions().next().is_none());
        let tree = host.build_accessibility_tree();
        assert!(node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::Search)), FormTarget::Field).is_none());

        let rect_b = node_bounds(&tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::RectangleSelect }))), FormTarget::Activate).expect("Rectangle row");
        let click_rect = host.pointer_click([((rect_b.x0 + rect_b.x1) * 0.5) as f32, ((rect_b.y0 + rect_b.y1) * 0.5) as f32], viewport, 2_700_000_000);
        for a in click_rect.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert_eq!(session.state().layer_tools.tool, layer_ui::LayerCanvasTool::Selection { kind: layer_ui::SelectionTool::Rectangle });

        for (keysym, utf8, cmd, t) in [
            (KEYSYM_RETURN, "\r", CommandId::PolygonSelect, 2_750_000_000u64),
            (0x20, " ", CommandId::EllipseSelect, 2_820_000_000),
        ] {
            let row_node = OverlayPart::Form(FormPart {
                item: DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: cmd }))),
                target: FormTarget::Activate,
            }).node().unwrap();
            let _ = host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: row_node,
                data: None,
            }, t);
            let key_out = host.key_press(
                &ctk::KeyPress { keysym, utf8: utf8.into(), modifiers: ctk::KeyModifiers::default() },
                ctk::KeyPhase::Down(None),
                t + 20_000_000,
            );
            assert!(key_out.ui_actions().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                    if matches!(action.as_ref(), UiAction::ChooseToolVariant { variant: ToolVariant::Command { command }, .. } if *command == cmd)
            )));
        }

        session.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
        snap = apply_host_measurements(&mut session, viewport, 1.0, 3);
        host.update_snapshot(snap.clone(), 2_900_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 3_900_000_000);
        let vec_tree = host.build_accessibility_tree();
        let paths_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Move }))), FormTarget::Activate).expect("Select paths row");
        let edit_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::EditPoints }))), FormTarget::Activate).expect("Edit points row");
        let correct_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::CorrectLine }))), FormTarget::Activate).expect("Correct line row");
        let vec_lasso_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Lasso }))), FormTarget::Activate).expect("Lasso row");
        let vec_paint_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::SelectionBrush }))), FormTarget::Activate).expect("Paint selection row");
        let vec_crop_b = node_bounds(&vec_tree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Crop }))), FormTarget::Activate).expect("Crop row");
        let section_gap = (layer_ui_kit::CAPY_METRICS.for_drawer(layer_ui::DrawerScale::from_tile_height(48.0)).drawer.set_row_height * 0.5).round();
        assert!(paths_b.y1 <= edit_b.y0 + 3.0);
        assert!(edit_b.y1 <= correct_b.y0 + 3.0);
        assert!(((vec_lasso_b.y0 - correct_b.y1) as f32 - section_gap).abs() < 1.5);
        assert!(((vec_crop_b.y0 - vec_paint_b.y1) as f32 - section_gap).abs() < 1.5);

        let phone_vp = [390.0_f32, 844.0_f32];
        let mut phone_session = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Painter);
        let mut phone_layout = WorkspacePreset::Painter.layout(Platform::Android);
        phone_layout.insert_phone_tools(WorkspacePreset::Painter, None, &[ToolbarControl::Command { command: CommandId::Select }]).unwrap();
        phone_session.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout: phone_layout, ..WorkspaceState::default() }),
        }).unwrap();
        let init_snap = apply_host_measurements(&mut phone_session, phone_vp, 1.0, 0);
        let phone_tile = init_snap
            .phone_bar
            .as_deref()
            .unwrap()
            .tiles
            .iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Select }))
            .unwrap()
            .id;
        let _ = apply_host_measurements(&mut phone_session, phone_vp, 1.0, 0);
        phone_session.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
        phone_session.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
        let phone_snap = apply_host_measurements(&mut phone_session, phone_vp, 1.0, 1);
        let mut phone_host = WorkspaceHost::with_platform(Platform::Android);
        phone_host.set_accessibility_active(true);
        phone_host.update_snapshot(phone_snap.clone(), 0);
        let _ = phone_host.build_scene(phone_vp, 1.0, Some(false), 2_000_000_000);
        let ptree = phone_host.build_accessibility_tree();
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::SearchToggle), FormTarget::Activate).is_none());
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Add), FormTarget::Activate).is_none());
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::Lasso }))), FormTarget::Activate).is_some());
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(ToolVariant::Command { command: CommandId::RectangleSelect }))), FormTarget::Activate).is_some());
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolChevron(ToolVariant::Command { command: CommandId::Lasso }))), FormTarget::Activate).is_some());
        assert!(node_bounds(&ptree, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolChevron(ToolVariant::Command { command: CommandId::RectangleSelect }))), FormTarget::Activate).is_none());
        let portrait_rect = phone_host.target_rect(crate::TargetQuery::Drawer).expect("phone portrait Select drawer");
        let portrait_open = phone_host.resolved_layout().unwrap().phone.as_ref().unwrap().sheet_layout(false).open;
        assert!((portrait_rect.height - portrait_open.height).abs() < 1.5);

        let land_vp = [844.0_f32, 390.0_f32];
        phone_session.set_viewport(land_vp, [844, 390]).unwrap();
        phone_session.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
        let land_snap = apply_host_measurements(&mut phone_session, land_vp, 1.0, 2);
        phone_host.update_snapshot(land_snap, 2_100_000_000);
        let _ = phone_host.build_scene(land_vp, 1.0, Some(false), 3_500_000_000);
        let land_rect = phone_host.target_rect(crate::TargetQuery::Drawer).expect("phone landscape Select drawer");
        let land_open = phone_host.resolved_layout().unwrap().phone.as_ref().unwrap().sheet_layout(false).open;
        assert!((land_rect.width - land_open.width).abs() < 1.5);
    }

    #[test]
    fn brush_settings_entrance_keeps_settled_back_and_close_targets_clickable_across_frames() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use layer_ui_kit::components::form::FormPart;
        let node_bounds = |host: &WorkspaceHost, item: DialogItem, target: FormTarget| -> accesskit::Rect {
            let node = OverlayPart::Form(FormPart { item, target }).node().expect("dialog button node");
            host.build_accessibility_tree()
                .nodes
                .into_iter()
                .find(|(id, _)| *id == node)
                .and_then(|(_, n)| n.bounds())
                .expect("mounted dialog button bounds")
        };

        let vp = [1400.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Painter);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let snap0 = apply_host_measurements(&mut session, vp, 1.0, 1);
        host.update_snapshot(snap0, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        let snap_brush = apply_host_measurements(&mut session, vp, 1.0, 2);
        host.update_snapshot(snap_brush, 10_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 10_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let back_bounds = node_bounds(&host, DialogItem::Brush(BrushItem::Library(LibraryItem::Back)), FormTarget::Activate);
        let back_pt = [((back_bounds.x0 + back_bounds.x1) * 0.5) as f32, ((back_bounds.y0 + back_bounds.y1) * 0.5) as f32];

        let _ = host.build_scene(vp, 1.0, Some(true), 60_000_000);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        let down = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, back_pt, vp, 60_000_001);
        let _ = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, back_pt, vp, 76_000_000);
        let back_action = down.into_ui_actions().find(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }));
        assert!(back_action.is_some(), "Back click from entrance a11y bounds must activate Back after 50 ms spring advance (pt={back_pt:?})");

        session.dispatch(back_action.unwrap()).unwrap();
        let snap_lib = apply_host_measurements(&mut session, vp, 1.0, 3);
        host.update_snapshot(snap_lib, 76_000_001);
        let _ = host.build_scene(vp, 1.0, Some(true), 76_000_001);
        host.record_submitted_scene(4);
        host.ack_scene_presented(4);
        let close_bounds = node_bounds(&host, DialogItem::Brush(BrushItem::Close), FormTarget::Activate);
        let close_pt = [((close_bounds.x0 + close_bounds.x1) * 0.5) as f32, ((close_bounds.y0 + close_bounds.y1) * 0.5) as f32];

        let _ = host.build_scene(vp, 1.0, Some(true), 126_000_000);
        host.record_submitted_scene(5);
        host.ack_scene_presented(5);
        let down = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, close_pt, vp, 126_000_001);
        let _ = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, close_pt, vp, 142_000_000);
        assert!(
            down.into_ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close })),
            "Close click from Library a11y bounds must activate Close after 50 ms spring advance (pt={close_pt:?})"
        );
    }

    #[test]
    fn picker_drawer_scroll_lists_keep_bottom_inset_equal_to_side_inset() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use layer_ui::{DrawerPicker, HeaderItem, Panel, ToolbarControl};
        use layer_ui_kit::components::form::FormPart;

        let node_bounds = |host: &WorkspaceHost, item: DialogItem, target: FormTarget| {
            let tree = host.build_accessibility_tree();
            let nid = OverlayPart::Form(FormPart { item, target }).node()?;
            tree.nodes.iter().find(|(id, _)| *id == nid).and_then(|(_, n)| n.bounds())
        };

        let vp = [1200.0_f32, 520.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 520], WorkspacePreset::Painter);
        let filters_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } } => Some(e.id),
            _ => None,
        }).unwrap();
        let brush_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } } => Some(e.id),
            _ => None,
        }).unwrap();
        let _ = apply_host_measurements(&mut session, vp, 1.0, 0);
        session.dispatch(UiAction::ActivateHeaderItem { id: filters_id }).unwrap();
        let snap = apply_host_measurements(&mut session, vp, 1.0, 1);
        assert_eq!(snap.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
        let last_set_key = snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().sets.last().unwrap().key.clone();

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 1_000_000_000);
        let sets_target = host.direct_scroll_targets().into_iter()
            .find(|t| t.key == OverlayScroll::BrushLibrarySets.key())
            .expect("sets scroll target");
        assert!(sets_target.max_scroll_y > 0.0, "sets rail must scroll at short viewport");
        host.sync_scroll_offset(sets_target.key, sets_target.max_scroll_y);
        let _ = host.build_scene(vp, 1.0, Some(true), 1_050_000_000);
        let last_set = node_bounds(&host, DialogItem::Brush(BrushItem::Library(super::picker_set_item(&last_set_key))), FormTarget::Activate)
            .expect("last set row bounds");
        let left_inset = last_set.x0 as f32 - sets_target.viewport_rect.x;
        let bottom_inset = sets_target.viewport_rect.max_y() - last_set.y1 as f32;
        assert!((bottom_inset - left_inset).abs() < 0.5, "picker sets bottom inset {bottom_inset} != side inset {left_inset}");

        session.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
        let brush_snap = apply_host_measurements(&mut session, vp, 1.0, 2);
        let last_brush_id = brush_snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap().brushes.last().unwrap().id;
        host.update_snapshot(brush_snap, 1_100_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000_000_000);
        let rows_target = host.direct_scroll_targets().into_iter()
            .find(|t| t.key == OverlayScroll::BrushLibraryRows.key())
            .expect("rows scroll target");
        assert!(rows_target.max_scroll_y > 0.0, "brush rows must scroll at short viewport");
        host.sync_scroll_offset(rows_target.key, rows_target.max_scroll_y);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_050_000_000);
        let last_brush = node_bounds(&host, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(last_brush_id))), FormTarget::Activate)
            .expect("last brush row bounds");
        let row_left = last_brush.x0 as f32 - rows_target.viewport_rect.x;
        let row_bottom = rows_target.viewport_rect.max_y() - last_brush.y1 as f32;
        assert!((row_bottom - row_left).abs() < 0.5, "brush rows bottom inset {row_bottom} != side inset {row_left}");
    }

    #[test]
    fn brush_set_rename_keeps_typing_when_scrolled_out_and_ends_when_deleted() {
        let vp = [1200.0_f32, 420.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 420], WorkspacePreset::Painter);
        let _ = apply_host_measurements(&mut session, vp, 1.0, 0);
        session.dispatch(UiAction::Invoke { command: CommandId::NewBrushSet }).unwrap();
        let target_set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set.unwrap();
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { set: target_set, name: "Custom 0".into() } }).unwrap();
        for i in 1..16 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
            let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set.unwrap();
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { set, name: format!("Custom {i}") } }).unwrap();
        }
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BeginRenameSet { set: target_set } }).unwrap();
        let mut snap = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 100_000_000);
        assert!(host.ime_state().enabled, "set rename opens focused");

        let sets_key = OverlayScroll::BrushLibrarySets.key();
        let max = host.latest_layout().scroll_bindings.get(&sets_key).expect("sets scroll").max_scroll_y;
        assert!(max > 150.0);
        host.sync_scroll_offset(sets_key, max);
        let built = host.build_scene(vp, 1.0, Some(true), 300_000_000);
        assert!(built.actions.iter().all(|a| !matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { .. } | BrushLibraryAction::CancelRenameSet })),
            "scrolling away must not commit or cancel set rename: {:?}", built.actions);
        assert!(host.ime_state().enabled, "brush set rename must keep typing when scrolled out");
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("X".into()), ..Default::default() }, 400_000_000);
        assert!(host.ime_state().surrounding_text.ends_with('X'));

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::DeleteSet { set: target_set } }).unwrap();
        snap = apply_host_measurements(&mut session, vp, 1.0, 3);
        host.update_snapshot(snap, 500_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 600_000_000);
        assert!(!host.ime_state().enabled, "deleting the renamed set must end the edit");
    }
}
