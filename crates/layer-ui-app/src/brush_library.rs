use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use accesskit::{Action, ActionData, ActionRequest, CustomAction, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_node};
use ctk::paint::{ButtonParent, MountedButton, MountedControl, MountedFocus, MountedHitShape};
use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_RETURN, KEYSYM_SPACE, KEYSYM_TAB, KEYSYM_UP, context_menu_key};
use ctk::widget::RevealAlign;
use ctk::{
    CursorRole, DialogScrollArea, GestureAxis, GestureOffers, Interaction,
    KeyPress, LocalHit, MountId, PointerEvent, ScrollSpec, ScrollView,
    SwipeReveal, TextField, TextFieldEvent, TextFieldKind, TextFieldView, Update, VirtualList,
    button_pointer_update, claims_swipe, drop_slot, hash_key, in_scroll_hit_range,
};
use ctk_scene::{CursorIcon, Radii, Rect};
use layer_ui::{
    BubbleGrab, BrushLibraryAction, BrushSettingsAction, BrushSettingsView, BrushSwipeAction,
    BrushSwipeTone, ContextMenu, DrawerPicker, DrawerPickerSetKey, DrawerPickerSource,
    DrawerPickerView, GroupRow, LayerDropPosition, LayerSwipePolicy, LibraryBrushRow, LibraryHeading, LibraryKey, LibraryRename, LibrarySetRow, LibrarySideRow,
    LibrarySource, Localizer, MessageId, RowMark, RowSteps, SetKey, ToolSlotId, ToolVariant, UiAction, UiSnapshot,
};
use layer_ui_kit::components::brush_library::{
    LibraryDesktopLayout, LibraryEmptyLayout, LibraryMainLayout, LibraryNarrowLayout,
    LibraryPhoneLayout, SingleColumnPickerLayout,
    ChipFace, LibraryRow as RowLook, RowCue, RowLead,
    library_narrow_rename_field_rect, library_row_rename_field_rect, paint_library_error_pill,
    library_set_start_height, paint_library_note, paint_library_set_start, wrapped_library_set_row_height, FontRowSpec, RowTrailing, font_note_fits, font_picture_width, font_row_height, paint_font_row,
};
use layer_ui_kit::components::controls::{
    BrushLibraryRowSpec, BrushPreviewRowSpec, brush_library_row_height, paint_chip_drop_hint, paint_brush_preview_row,
    with_scroll_top_fade,
};
use layer_ui_kit::components::field::FieldMount;
use layer_ui_kit::components::form::{FormPart, FormTarget};
use layer_ui_kit::components::header::ids::FloatingPanelId;
use layer_ui_kit::components::header::overlays::{FloatingBodyMount, OverlayPart};
use layer_ui_kit::components::layer_row::paint_layer_drop_hint;
use layer_ui_kit::components::row_drag::{RowGrab, RowStep};
use layer_ui_kit::components::swipe::{SwipeTone, SwipeTray};
use layer_ui_kit::metrics::brush_library::ROW_GHOST;
use layer_ui_kit::{CapyButton, CapyClass, CapyTextInput, CapyTheme};

use crate::brush_settings::BrushItem;
use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use layer_ui_kit::components::list_reveal::{ListReveal, SheetMotion};
use crate::host::{CapyCtx, CapyEventCtx};
use crate::library_drag::{DropHint, Landing, LibraryDrop, LibraryRow, LibraryRowDrag, Opens, drop_hint, drop_tool_rect};
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::panels::AppIntent;
use crate::panels::tool_set::choice_set;
use crate::popup::{AppPopupKey, MenuSource};
use crate::property_nodes::PropertyTarget;
use crate::retained::CapyPaintCtx;

pub(crate) const A11Y_MOVE_UP: i32 = 1;
const A11Y_MOVE_DOWN: i32 = 2;

type RowSpan = [LibraryItem; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryItem {
    Back, Title, Search, Recent, Heading(LibraryKey), Set(SetKey), Rename,
    Brush(u32), BrushChevron(u32), BrushSwipeAction(u32, u8), SetSwipeAction(SetKey, u8),
    ToolSet(ToolSlotId), ToolRow(ToolVariant), ToolChevron(ToolVariant), FilterSet(u64), FilterRow(u64),
    FontSet(layer_ui::fonts::FontGroup), FontRow(u64), FontFavorite(u64),
}

impl LibraryItem {
    fn row(self) -> Self {
        match self {
            Self::BrushChevron(id) | Self::BrushSwipeAction(id, _) => Self::Brush(id),
            Self::SetSwipeAction(set, _) => Self::Set(set),
            item => item,
        }
    }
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

fn side_item(lib: &layer_ui::BrushLibraryView, row: LibrarySideRow) -> LibraryItem {
    match row {
        LibrarySideRow::Recent => LibraryItem::Recent,
        LibrarySideRow::Heading(index) => LibraryItem::Heading(lib.headings[index].key),
        LibrarySideRow::Set(index) => LibraryItem::Set(lib.sets[index].key),
    }
}

fn rename_item(target: LibraryRename) -> LibraryItem {
    match target { LibraryRename::Set(set) => LibraryItem::Set(set), LibraryRename::Library(library) => LibraryItem::Heading(library) }
}

fn lifted_item(row: LibraryRow) -> LibraryItem {
    match row {
        LibraryRow::Brush { id, .. } => LibraryItem::Brush(id),
        LibraryRow::Set(set) => LibraryItem::Set(set),
        LibraryRow::Library(library) => LibraryItem::Heading(library),
    }
}

fn side_index(lib: &layer_ui::BrushLibraryView, item: LibraryItem) -> Option<usize> {
    lib.rows.iter().position(|&row| side_item(lib, row) == item)
}

fn marked(state: Interaction, mark: RowMark) -> Interaction {
    state.with(Interaction::HOVER, state.is_hovered() || mark == RowMark::Open).with(Interaction::SELECTED, mark == RowMark::Accent)
}

struct SideRow<'a> {
    item: LibraryItem, lead: RowLead, label: Arc<str>, mark: RowMark, inner: bool, steps: RowSteps,
    set: Option<&'a LibrarySetRow>, heading: Option<&'a LibraryHeading>,
}

fn side_row<'a>(lib: &'a layer_ui::BrushLibraryView, row: LibrarySideRow, indent: bool, loc: &Localizer) -> SideRow<'a> {
    match row {
        LibrarySideRow::Recent => SideRow {
            item: LibraryItem::Recent, lead: RowLead::Icon("layer-star-symbolic"), label: loc.text(MessageId::BRUSH_LIBRARY_RECENT), mark: lib.recent_mark,
            inner: false, steps: RowSteps::default(), set: None, heading: None,
        },
        LibrarySideRow::Heading(index) => {
            let heading = &lib.headings[index];
            SideRow {
                item: side_item(lib, row), lead: RowLead::Fold(!heading.folded), label: heading.label.clone(), mark: heading.mark, inner: false,
                steps: heading.steps, set: None, heading: Some(heading),
            }
        }
        LibrarySideRow::Set(index) => {
            let set = &lib.sets[index];
            SideRow {
                item: side_item(lib, row), lead: RowLead::Icon(set.icon), label: set.label.clone(), mark: set.mark, inner: indent && !lib.headings.is_empty(),
                steps: set.steps, set: Some(set), heading: None,
            }
        }
    }
}

impl SideRow<'_> {
    fn chip(&self) -> ChipSpec<'_> {
        let face = match self.lead {
            RowLead::Fold(open) => ChipFace::Heading { name: &self.label, open },
            _ => ChipFace::Name(&self.label),
        };
        ChipSpec { item: self.item, label: &self.label, face, mark: self.mark }
    }
}

struct ChipSpec<'a> { item: LibraryItem, label: &'a str, face: ChipFace<'a>, mark: RowMark }

pub(crate) struct BrushLibraryHost {
    pub(crate) sets_scroll: ScrollView,
    pub(crate) rows_scroll: ScrollView,
    pub(crate) chips_scroll: ScrollView,
    pub(crate) search: ctk::SearchToggle,
    pub(crate) rename: TextField,
    renaming: Option<LibraryRename>,
    swipe: SwipeReveal<LibraryItem, LayerSwipePolicy>,
    chip_reveal: ListReveal<RowSpan>,
    set_reveal: ListReveal<RowSpan>,
    revealed: u64,
    stepped_row: Option<(LibraryItem, usize)>,
    group_reveal: ListReveal<()>,
    row_reveal: ListReveal<Option<RowSpan>>,
    mount: Cell<Option<MountId>>,
    scroll_by_source: HashMap<LibrarySource, f32>,
    picker_scroll: HashMap<(DrawerPicker, DrawerPickerSource), f32>,
    picker_sets_scroll: HashMap<DrawerPicker, f32>,
    picker_chips_scroll: HashMap<DrawerPicker, f32>,
    last_picker: Option<(DrawerPicker, DrawerPickerSource, bool, bool)>,
    open_picker: Option<Option<DrawerPicker>>,
    last_source: Option<LibrarySource>,
    drag: Option<LibraryRowDrag>,
}

impl Default for BrushLibraryHost {
    fn default() -> Self {
        Self {
            sets_scroll: ScrollView::new(OverlayScroll::BrushLibrarySets.key()),
            rows_scroll: ScrollView::new(OverlayScroll::BrushLibraryRows.key()),
            chips_scroll: ScrollView::new(OverlayScroll::BrushLibraryChips.key()),
            search: ctk::SearchToggle::default(),
            rename: TextField::new(TextFieldKind::Text),
            renaming: None,
            swipe: SwipeReveal::default(),
            chip_reveal: ListReveal::default(),
            set_reveal: ListReveal::default(),
            revealed: 0,
            stepped_row: None,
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
    pub(crate) fn has_active_drag(&self) -> bool { self.drag.is_some() || self.swipe.is_held() }
    pub(crate) fn title_field(&self, lib: &layer_ui::BrushLibraryView) -> Option<&TextField> {
        (lib.names_title() && self.rename.is_open()).then_some(&self.rename)
    }
    #[cfg(test)]
    pub(crate) fn has_open_swipe(&self) -> bool { self.swipe.open_key().is_some() }

    fn field_for_node(&self, node: NodeId) -> Option<LibraryItem> {
        if item_node(LibraryItem::Search, FormTarget::Field) == Some(node) && self.search.field().is_open() { return Some(LibraryItem::Search); }
        if item_node(LibraryItem::Rename, FormTarget::Field) == Some(node) && self.rename.is_open() { return Some(LibraryItem::Rename); }
        None
    }

    pub(crate) fn active_field(&self, node: NodeId) -> Option<&TextField> {
        match self.field_for_node(node)? { LibraryItem::Search => Some(self.search.field()), _ => Some(&self.rename) }
    }

    pub(crate) fn active_field_mut(&mut self, node: NodeId) -> Option<&mut TextField> {
        match self.field_for_node(node)? { LibraryItem::Search => Some(self.search.field_mut()), _ => Some(&mut self.rename) }
    }

    fn field_mut(&mut self, item: LibraryItem) -> &mut TextField {
        if item == LibraryItem::Search { self.search.field_mut() } else { &mut self.rename }
    }

    pub(crate) fn save_scroll_for_brush(&mut self) {
        if let Some(source) = self.last_source.clone() {
            self.scroll_by_source.insert(source, self.rows_scroll.offset_y());
        }
    }

    pub(crate) fn show_under_rect(&self) -> Option<Rect> { drop_tool_rect(self.drag.as_ref()) }

    fn lifts(&self, item: LibraryItem) -> bool { self.drag.as_ref().is_some_and(|drag| drag.rows().iter().any(|&row| lifted_item(row) == item)) }

    fn drag_cursor_default(&self) -> CursorIcon {
        if self.drag.is_some() { CursorRole::Handle { lifted: true }.icon() } else { CursorIcon::Default }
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
            self.swipe.cancel();
            self.close_fields();
            return;
        };
        if let Some(tp) = view.drawer_picker.as_deref() {
            let reveal = self.open_picker != Some(Some(tp.picker));
            self.open_picker = Some(Some(tp.picker));
            if tp.picker.has_search() {
                self.sync_search(&tp.search_query, reveal, focused, font_size, scale);
            } else {
                self.search.close();
            }
            self.rename.close();
            self.renaming = None;
            let remember_phone_filters = view.phone && tp.picker == DrawerPicker::Filters;
            let key = (tp.picker, tp.source.clone());
            let state_key = (tp.picker, tp.source.clone(), view.phone, view.narrow);
            let remembered_rows = self.picker_scroll.get(&key).copied();
            if self.last_picker.as_ref() != Some(&state_key) {
                self.save_picker_scroll();
                self.swipe.cancel();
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
                match tp.sets.iter().find(|set| set.selected).filter(|_| chips) {
                    Some(set) => self.chip_reveal.request([picker_set_item(&set.key); 2], RevealAlign::Nearest),
                    None => self.chip_reveal.clear(),
                }
                if rows { self.row_reveal.request(None, RevealAlign::Nearest) } else { self.row_reveal.clear() }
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
        self.sync_search(&lib.search_query, reveal, focused, font_size, scale);

        let mut started_rename = None;
        if lib.renaming != self.renaming {
            self.renaming = lib.renaming;
            started_rename = lib.renaming.map(rename_item);
            if started_rename.is_some() { self.rename.open(lib.renaming_name(), font_size, scale); } else { self.rename.close(); }
        }
        if let Some(node) = item_node(LibraryItem::Rename, FormTarget::Field) { self.rename.set_node(node); }
        self.rename.set_scale(scale);

        if self.last_source.as_ref() != Some(&lib.source) {
            if let Some(prev) = self.last_source.clone() {
                self.scroll_by_source.insert(prev, self.rows_scroll.offset_y());
            }
            let restored = self.scroll_by_source.get(&lib.source).copied().unwrap_or(0.0);
            self.rows_scroll.sync_offset(restored, None);
            self.last_source = Some(lib.source.clone());
        }
        let align = if reveal { crate::drawers::open_reveal_align(view.phone) } else { RevealAlign::Nearest };
        if let Some(row) = lib.row_looked_at().filter(|_| reveal) {
            self.reveal_side([side_item(lib, lib.rows[row]); 2], align);
            self.row_reveal.request(None, align);
        }
        let stepped = self.stepped_row.filter(|(item, from)| side_index(lib, *item).is_some_and(|at| at != *from)).map(|(item, _)| item);
        if stepped.is_some() || self.stepped_row.is_some_and(|(item, _)| focused.and_then(|node| node_row(view, node)) != Some(item)) {
            self.stepped_row = None;
        }
        if let Some(item) = started_rename.or(stepped) { self.reveal_side([item; 2], RevealAlign::Nearest); }
        if self.drag.is_none() && std::mem::replace(&mut self.revealed, lib.reveal.epoch) != lib.reveal.epoch {
            if let Some(span) = lib.revealed_rows() { self.reveal_side(span.map(|row| side_item(lib, lib.rows[row])), align); }
            if let Some(span) = lib.revealed_brushes() { self.row_reveal.request(Some(span.map(|row| LibraryItem::Brush(lib.brushes[row].id))), align); }
        }
        self.swipe.close_unless(|item, _| match *item {
            LibraryItem::Brush(id) => lib.brushes.iter().any(|row| row.id == id),
            LibraryItem::Set(set) => lib.sets.iter().any(|row| row.key == set),
            _ => false,
        });
    }

    fn reveal_side(&self, span: RowSpan, align: RevealAlign) {
        self.set_reveal.request(span, align);
        self.chip_reveal.request(span, RevealAlign::Nearest);
    }

    fn close_fields(&mut self) {
        self.search.close();
        self.rename.close();
        self.renaming = None;
    }

    fn sync_search(&mut self, query: &str, entered: bool, focused: Option<NodeId>, font_size: f32, scale: f32) {
        let Some(node) = item_node(LibraryItem::Search, FormTarget::Field) else { return };
        self.search.sync(query, entered, (node, focused == Some(node)), font_size, scale);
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
        if let Some(row) = lib.brushes.iter().find(|r| r.active) {
            return item_node(LibraryItem::Brush(row.id), FormTarget::Activate);
        }
        item_node(side_item(lib, lib.rows[lib.row_looked_at()?]), FormTarget::Activate)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        rect: Rect, view: &BrushSettingsView, loc: &Localizer, theme: &CapyTheme,
        bottom_clearance: [f32; 2],
    ) {
        self.mount.set(out.mount_id(&mount.owner()));
        let narrow = view.narrow;
        let libraries = view.drawer_picker.is_none() && view.library.as_deref().is_some_and(|lib| lib.destinations.has_libraries());
        let (main, strip_vp, sets_vp) = if narrow {
            let l = LibraryNarrowLayout::compute(rect, theme);
            (l.main, Some(l.strip_viewport), None)
        } else if view.phone {
            let l = LibraryPhoneLayout::compute(rect, libraries);
            (l.main, None, Some(l.sets_viewport))
        } else {
            let l = LibraryDesktopLayout::compute(rect, theme, libraries);
            (l.main, None, Some(l.sets_viewport))
        };
        if let Some(tp) = view.drawer_picker.as_deref() {
            if tp.picker.is_single_column() {
                self.paint_single_column_picker(frame_ctx, out, mount, rect, tp, loc, theme, view.phone, bottom_clearance[0].max(bottom_clearance[1]));
                return;
            }
            if let Some(vp) = strip_vp {
                let chips: Vec<_> = tp.sets.iter().map(|s| ChipSpec {
                    item: picker_set_item(&s.key), label: &s.label, face: ChipFace::Name(&s.label), mark: if s.selected { RowMark::Accent } else { RowMark::Plain },
                }).collect();
                self.paint_chip_strip(frame_ctx, out, mount, vp, theme, &chips, |i, r| picker_set_a11y(&tp.sets[i], loc, r));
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
            let rows: Vec<_> = lib.rows.iter().map(|&row| side_row(lib, row, false, loc)).collect();
            let chips: Vec<_> = rows.iter().map(SideRow::chip).collect();
            self.paint_chip_strip(frame_ctx, out, mount, vp, theme, &chips, |i, r| side_row_a11y(&rows[i], r, loc));
        } else if let Some(vp) = sets_vp {
            self.paint_desktop_sets(frame_ctx, out, mount, vp, lib, loc, theme, view.phone, bottom_clearance[0]);
        }
        self.paint_main_pane(frame_ctx, out, mount, main, lib, loc, theme, narrow, view.phone, bottom_clearance[1]);
        if let Some(drag) = &self.drag { drag.paint_ghost(out, theme, ROW_GHOST); }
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
        let offset_y = self.row_reveal.scroll(self.rows_scroll.offset_y(), vp.height, content_h, |_| {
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
                let part = form_part(picker_row_item(&row.key), FormTarget::Activate);
                let (hit, node) = mount.form_hit_no_tip(part);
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
                let look = RowLook { trailing, ..RowLook::new(r, RowLead::Icon(row.item.icon), &row.item.label, st) };
                if let Some(tip) = row.item.disabled_reason.as_deref().or_else(|| look.cuts_label(out, theme).then_some(&*row.item.label)) {
                    mount.declare_form_tip(part, tip);
                }
                let chevron_rect = with_scroll_top_fade(out, r, vp, offset_y, |out| {
                    look.paint(out, theme, picker_row_item(&row.key))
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
        let oy = self.group_reveal.scroll(self.sets_scroll.offset_y(), vp.height, content_h, |()| {
            tp.sets.iter().position(|set| set.selected).map(|at| places[at])
        });
        self.chip_reveal.clear();
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibrarySets, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key()));
        self.sets_scroll.paint_at(out, theme, area, oy, scroll_hit, |out, _| {
            for (set, &(top, height)) in tp.sets.iter().zip(&places) {
                let r = Rect::new(vp.x + pad, vp.y + top, w, height);
                paint_library_set_start(out, theme, &set.start, r, pad);
                let part = form_part(picker_set_item(&set.key), FormTarget::Activate);
                let (hit, node) = mount.form_hit_no_tip(part);
                let st = bind_interactive_row(out, owner, dialog, hit, node, r, vp, CursorIcon::Default, || picker_set_a11y(set, loc, r))
                    .with(Interaction::SELECTED, set.selected);
                let count = (!phone_fonts && !asks(set)).then(|| set.count.to_string());
                let row_lines = if asks(set) { 4 } else { lines };
                let look = RowLook {
                    lines: row_lines, trailing: count.as_deref().map_or(RowTrailing::None, RowTrailing::Note),
                    ..RowLook::new(r, RowLead::Icon(set.icon), &set.label, st)
                };
                if row_lines == 1 && look.cuts_label(out, theme) { mount.declare_form_tip(part, &set.label); }
                with_scroll_top_fade(out, r, vp, oy, |out| {
                    look.paint(out, theme, picker_set_item(&set.key));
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
        let selected = |_: &Option<RowSpan>| tp.rows.iter().position(|row| row.item.selected).map(|at| [at; 2]);
        let group = match &tp.source {
            DrawerPickerSource::Set { key: DrawerPickerSetKey::FontGroup { group } } => Some(*group),
            _ => None,
        };
        self.paint_virtual_list(
            frame_ctx, out, mount, vp, theme, tp.set_title.as_ref(), &loc.text(MessageId::FONTS_NO_MATCHES), tp.rows.len(), selected, bottom_extra, font_row_height(theme, note_below),
            |out, mount, list_node, idx, r, oy| {
                let row = &tp.rows[idx];
                let layer_ui::DrawerPickerRowKey::Font { pick } = &row.key else { return };
                let preview = pick.clone().seen_in(group);
                let picture = state.panels.shared.font_picture(&preview, tp.sample);
                if r.max_y() > vp.y + oy && r.y < vp.max_y() + oy {
                    state.demand.borrow_mut().requested_font_pictures.rows.push((preview, picture.map(|picture| {
                        if picture.sample == 0 { crate::FontPictureShown::ReadyMade } else { crate::FontPictureShown::Own }
                    })));
                }
                let item = picker_row_item(&row.key);
                let LibraryItem::FontRow(font) = item else { return };
                let presented = self.swipe.presented(out, &item, ctk::settle::CAROUSEL_SPRING);
                let swipe_offset = paint_swipe_tray(out, mount, theme, list_node, r, row.favorite_action(loc).as_slice(), false, presented, |_| LibraryItem::FontFavorite(font));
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
        let selected = |_: &Option<RowSpan>| tp.rows.iter().position(|r| r.item.selected).map(|at| [at; 2]);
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
                let item = picker_row_item(&row.key);
                let part = form_part(item, FormTarget::Activate);
                let (hit, node) = mount.form_hit_no_tip(part);
                let st = MountedButton { hit, node, enabled: row.item.enabled }
                    .bind(out, owner, r, ButtonParent::Node(list_node), || picker_row_a11y(row, idx, loc, r))
                    .with(Interaction::SELECTED, row.item.selected);
                let layout = with_scroll_top_fade(out, r, vp, oy, |out| {
                    paint_brush_preview_row(out, theme, BrushPreviewRowSpec {
                        key: hash_key(("drawer-picker-row", &row.key)), rect: r, icon: row.item.icon,
                        label: &row.item.label, swatch, erase_cutout: false, changed: false,
                        unavailable: !row.item.enabled, state: st,
                        library: Some(BrushLibraryRowSpec {
                            place: [row.location.as_deref().unwrap_or(""); 2], pinned: false,
                            chevron: None, swipe_offset: 0.0, lifted: false, flush_horizontal,
                            raise_preview: false,
                        }),
                    })
                });
                if let Some(tip) = row.item.disabled_reason.as_deref().or(row.item.tooltip.as_deref()).or(layout.cut.then_some(&*row.item.label)) {
                    mount.declare_form_tip(part, tip);
                }
            },
            |idx, r| (item_node(picker_row_item(&tp.rows[idx].key), FormTarget::Activate), r, picker_row_a11y(&tp.rows[idx], idx, loc, r)),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_desktop_sets(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme, phone: bool, bottom_extra: f32,
    ) {
        let dr = &theme.metrics.drawer;
        let (pad, gap, row_h) = (dr.padding, dr.set_row_gap, dr.set_row_height);
        let width = (vp.width - pad * 2.0).max(0.0);
        let recent = Rect::new(vp.x + pad, vp.y + pad, width, row_h);
        let stays = usize::from(vp.max_y() - recent.max_y() >= gap + row_h);
        let (vp, top) = if stays == 1 {
            self.paint_side_row(out, mount, &side_row(lib, LibrarySideRow::Recent, false, loc), recent, vp, 0.0, loc, theme);
            (Rect::new(vp.x, recent.max_y(), vp.width, vp.max_y() - recent.max_y()), gap)
        } else {
            (vp, pad)
        };
        let rows = &lib.rows[stays..];
        let list = VirtualList::new(rows.len(), row_h + gap, row_h);
        let row_rect = |index: usize| list.row(width, index).translate(vp.x + pad, vp.y + top);
        let content_h = rows.len().checked_sub(1).map_or(0.0, |last| row_rect(last).max_y() - vp.y) + pad + bottom_extra;
        self.chip_reveal.clear();
        let offset_y = self.set_reveal.scroll(self.sets_scroll.offset_y(), vp.height, content_h, |span| {
            let [first, last] = span.map(|item| Some(row_rect(side_index(lib, item)?.checked_sub(stays)?)));
            Some((first?.y - vp.y, last?.max_y() - first?.y))
        });
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibrarySets, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibrarySets.key()));
        let (owner, dialog) = (mount.owner(), mount.dialog());
        self.sets_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            let visible = list.rows(top - offset_y, vp.height);
            let renamed = lib.renaming.filter(|_| self.rename.is_open()).and_then(|target| side_index(lib, rename_item(target))?.checked_sub(stays));
            for index in visible.clone().chain(renamed.filter(|index| !visible.contains(index))) {
                let (row, rect) = (side_row(lib, rows[index], !phone, loc), row_rect(index));
                if renamed == Some(index) {
                    with_scroll_top_fade(out, rect, vp, offset_y, |out| {
                        RowLook { inner: row.inner, ..RowLook::new(rect, row.lead, "", marked(Interaction::NONE, row.mark)) }.paint(out, theme, row.item);
                        let field = library_row_rename_field_rect(theme, rect, RowLook::title_start(theme, row.inner, row.lead));
                        self.paint_rename_field(out, mount, field, vp, lib, loc, theme);
                    });
                } else {
                    self.paint_side_row(out, mount, &row, rect, vp, offset_y, loc, theme);
                }
            }
            let first_and_last = (0..rows.len()).filter(|&index| index < 64 || index + 1 == rows.len());
            emit_offscreen_a11y(out, owner, dialog, vp, first_and_last.filter(|index| !visible.contains(index)), |index| {
                let (row, rect) = (side_row(lib, rows[index], !phone, loc), row_rect(index));
                (item_node(row.item, FormTarget::Activate), rect, side_row_a11y(&row, rect, loc))
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_side_row(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        row: &SideRow<'_>, rect: Rect, vp: Rect, offset_y: f32, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog, item) = (mount.owner(), mount.dialog(), row.item);
        let cue = if drop_hint(self.drag.as_ref()) == Some(DropHint::Row(item, LayerDropPosition::Into)) { RowCue::Drop }
            else if self.lifts(item) { RowCue::Lifted }
            else { RowCue::None };
        let swipe_off = row.set.map_or(0.0, |set| {
            let presented = self.swipe.presented(out, &item, ctk::settle::CAROUSEL_SPRING);
            paint_swipe_tray(out, mount, theme, dialog, rect, &set.swipe_actions, set.movable, presented, |action| LibraryItem::SetSwipeAction(set.key, action as u8))
        });
        let shifted = rect.translate(-swipe_off, 0.0);
        let body = shifted.intersect(rect);
        let part = form_part(item, FormTarget::Activate);
        let (hit, node) = mount.form_hit_no_tip(part);
        let state = bind_interactive_row(out, owner, dialog, hit, node, body, vp, self.drag_cursor_default(), || side_row_a11y(row, body, loc));
        let count = row.set.map(|set| set.count.to_string());
        let trailing = count.as_deref().map_or(RowTrailing::None, RowTrailing::Note);
        let look = RowLook { inner: row.inner, trailing, cue, ..RowLook::new(shifted, row.lead, &row.label, marked(state, row.mark)) };
        if look.cuts_label(out, theme) { mount.declare_form_tip(part, &row.label); }
        with_scroll_top_fade(out, rect, vp, offset_y, |out| {
            let paint = |out: &mut CapyPaintCtx<'_>| { look.paint(out, theme, item); };
            if swipe_off != 0.0 { out.with_clip(rect, Radii::ZERO, paint); } else { paint(out); }
        });
        self.paint_drop_line(out, theme, item, rect);
    }

    fn paint_drop_line(&self, out: &mut CapyPaintCtx<'_>, theme: &CapyTheme, item: LibraryItem, rect: Rect) {
        if let Some(DropHint::Row(row, position)) = drop_hint(self.drag.as_ref()) && row == item && position != LayerDropPosition::Into {
            paint_layer_drop_hint(out, theme, rect, rect, position);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rename_field(
        &self, out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        field_r: Rect, clip: Rect, lib: &layer_ui::BrushLibraryView, loc: &Localizer, theme: &CapyTheme,
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let rename_tip = loc.text(MessageId::BRUSH_MENU_RENAME);
        let (hit, node) = mount.form_hit(form_part(LibraryItem::Rename, FormTarget::Field), &rename_tip);
        let mount = FieldMount { hit, node, owner, parent: dialog, rect: field_r, clip };
        let state = mount.bind(out, Some(&self.rename), true);
        let err = lib.name_check.as_ref().and_then(|c| c.error(&self.rename.value()));
        TextFieldView { class: CapyTextInput::Field, field: &self.rename, rect: field_r, state, placeholder: None, invalid: err.is_some() }
            .paint(out, theme);
        if let Some(error) = err { paint_library_error_pill(out, theme, field_r, error, clip.width); }
        mount.declare(out, &self.rename, "brush-library-set-rename", lib.renaming_name(), err.is_some());
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_chip_strip(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, theme: &CapyTheme, chips: &[ChipSpec<'_>], a11y: impl Fn(usize, Rect) -> accesskit::Node,
    ) {
        let dr = &theme.metrics.drawer;
        let mut end = 0.0;
        let spans: Vec<(f32, f32)> = chips.iter().map(|chip| {
            let width = chip.face.width(out, theme);
            let start = end;
            end += width + dr.chip_gap;
            (start, width)
        }).collect();
        let total_width = (end - dr.chip_gap).max(0.0);
        self.set_reveal.clear();
        let offset_x = self.chip_reveal.scroll(self.chips_scroll.offset_y(), vp.width, total_width, |ends| {
            let [first, last] = ends.map(|item| chips.iter().position(|chip| chip.item == item).map(|at| spans[at]));
            Some((first?.0, last?.0 + last?.1 - first?.0))
        });
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryChips.key()));
        let guard = out.begin_scroll(
            &frame_ctx.state().allocator,
            ScrollSpec {
                key: PropertyTarget::Scroll(OverlayScroll::BrushLibraryChips.key()),
                viewport: vp, content_height: total_width, offset_y: offset_x, axis: GestureAxis::Horizontal,
            },
            |_, _| scroll_hit,
        );
        let (owner, dialog) = (mount.owner(), mount.dialog());
        let chip_rect = |index: usize| Rect::new(vp.x + spans[index].0, vp.y, spans[index].1, vp.height);
        let visible = spans.partition_point(|&(x, w)| x + w < offset_x - dr.chip_gap)..spans.partition_point(|&(x, _)| x <= offset_x + vp.width + dr.chip_gap);
        for index in visible.clone() {
            let (chip, rect) = (&chips[index], chip_rect(index));
            let part = form_part(chip.item, FormTarget::Activate);
            let (hit, node) = mount.form_hit_no_tip(part);
            if chip.face.cuts_label(out, theme, rect) { mount.declare_form_tip(part, chip.label); }
            let state = bind_interactive_row(out, owner, dialog, hit, node, rect, vp, self.drag_cursor_default(), || a11y(index, rect));
            chip.face.paint(out, theme, chip.item, rect, marked(state, chip.mark));
            match drop_hint(self.drag.as_ref()) {
                Some(DropHint::Row(row, position)) if row == chip.item => paint_chip_drop_hint(out, theme, CapyButton::Chip, rect, position),
                _ => {}
            }
        }
        let first_and_last = (0..chips.len()).filter(|&index| index < 64 || index + 1 == chips.len());
        emit_offscreen_a11y(out, owner, dialog, vp, first_and_last.filter(|index| !visible.contains(index)), |index| {
            let rect = chip_rect(index);
            (item_node(chips[index].item, FormTarget::Activate), rect, a11y(index, rect))
        });
        out.end_scroll(guard);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_virtual_list(
        &self, frame_ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>,
        mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
        vp: Rect, theme: &CapyTheme, title: &str, empty_msg: &str,
        count: usize, wanted: impl Fn(&Option<RowSpan>) -> Option<[usize; 2]>, bottom_extra: f32, row_h: f32,
        mut paint_row: impl FnMut(&mut CapyPaintCtx<'_>, &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>, NodeId, usize, Rect, f32),
        offscreen_a11y: impl Fn(usize, Rect) -> (Option<NodeId>, Rect, accesskit::Node),
    ) {
        let (owner, dialog) = (mount.owner(), mount.dialog());
        if count == 0 {
            out.hit_unconditional(vp, mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key())));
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
        let offset_y = self.row_reveal.scroll(self.rows_scroll.offset_y(), vp.height, content_h, |target| {
            let [first, last] = wanted(target)?;
            Some((pad + first as f32 * (row_h + row_gap), (last - first) as f32 * (row_h + row_gap) + row_h))
        });
        let area = scroll_area(frame_ctx, OverlayScroll::BrushLibraryRows, vp, content_h);
        let scroll_hit = mount.hit(OverlayPart::DialogBody(OverlayScroll::BrushLibraryRows.key()));
        self.rows_scroll.paint_at(out, theme, area, offset_y, scroll_hit, |out, _| {
            let visible = list.rows(pad - offset_y, vp.height);
            for idx in visible.clone() {
                paint_row(out, mount, list_node, idx, list.row(row_w, idx).translate(vp.x + pad, vp.y + pad), offset_y);
            }
            emit_offscreen_a11y(out, owner, list_node, vp, (0..count.min(64)).filter(|index| !visible.contains(index)), |idx| {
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
            narrow && lib.renaming.is_some() && !lib.names_title() && self.rename.is_open(),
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
        let row_cursor = self.drag_cursor_default();
        let at = |wanted: &dyn Fn(&layer_ui::LibraryBrushRow) -> bool| lib.brushes.iter().position(wanted);
        let wanted = |target: &Option<RowSpan>| match target {
            Some(span) => { let [first, last] = span.map(|item| at(&|row| LibraryItem::Brush(row.id) == item)); Some([first?, last?]) }
            None => at(&|row| row.active).map(|at| [at; 2]),
        };
        self.paint_virtual_list(
            frame_ctx, out, mount, vp, theme, lib.set_title.as_ref(), &empty_msg, lib.brushes.len(), wanted, bottom_extra, preview_row_height(theme, vp),
            |out, mount, list_node, idx, row_r, offset_y| {
                let row = &lib.brushes[idx];
                let swatch = self.resolve_swatch(state, snap, row.id);
                let presented = self.swipe.presented(out, &LibraryItem::Brush(row.id), ctk::settle::CAROUSEL_SPRING);
                let swipe_off = paint_swipe_tray(
                    out, mount, theme, list_node, row_r, &row.swipe_actions, true, presented,
                    |ai| LibraryItem::BrushSwipeAction(row.id, ai as u8),
                );
                let row_part = form_part(LibraryItem::Brush(row.id), FormTarget::Activate);
                let (row_hit, row_node) = mount.form_hit_no_tip(row_part);
                let row_st = out.interaction_for_owned(&owner, &row_hit, Some(row_node))
                    .with(Interaction::SELECTED, row.chosen);
                let (chev_hit, chev_node) = mount.form_hit(form_part(LibraryItem::BrushChevron(row.id), FormTarget::Activate), &edit_tip);
                let chev_st = out.interaction_for_owned(&owner, &chev_hit, Some(chev_node));
                let lifted = self.lifts(LibraryItem::Brush(row.id));
                let erase_cutout = is_eraser_library(lib)
                    && !matches!(swatch, Some(layer_ui_kit::components::controls::BrushSwatchTexture::Bundled(_)) if row.tool == layer_ui::Tool::Eraser);
                let layout = with_scroll_top_fade(out, row_r, vp, offset_y, |out| {
                    paint_brush_preview_row(out, theme, BrushPreviewRowSpec {
                        key: hash_key(("brush-library-row", row.id)), rect: row_r, icon: row.icon, label: &row.label,
                        swatch, erase_cutout, changed: row.changed, unavailable: false, state: row_st,
                        library: Some(BrushLibraryRowSpec {
                            place: row.place.as_ref().map_or([""; 2], layer_ui::RowPlace::shown), pinned: row.pinned,
                            chevron: (row.active && !lib.choosing && swipe_off == 0.0).then_some(chev_st),
                            swipe_offset: swipe_off, lifted, flush_horizontal: false,
                            raise_preview: phone,
                        }),
                    })
                });
                if let Some(file) = row.source_file.as_deref() {
                    mount.declare_form_tip(row_part, &format!("{} · {file}", row.label));
                } else if layout.cut {
                    mount.declare_form_tip(row_part, &row.label);
                }
                let body_hit_r = row_r.translate(-swipe_off, 0.0).intersect(row_r);
                let _ = bind_interactive_row(out, owner, list_node, row_hit, row_node, body_hit_r, vp, row_cursor, || {
                    brush_row_a11y(row, body_hit_r, edit_tip.as_ref(), loc)
                });
                if let Some(chev_r) = layout.chevron_rect {
                    MountedButton { hit: chev_hit, node: chev_node, enabled: true }
                        .bind(out, owner, chev_r, ButtonParent::Node(list_node), || ctk::a11y::action_button(edit_tip.as_ref(), chev_r));
                }
                self.paint_drop_line(out, theme, LibraryItem::Brush(row.id), row_r);
            },
            |idx, r| {
                let row = &lib.brushes[idx];
                (item_node(LibraryItem::Brush(row.id), FormTarget::Activate), r, brush_row_a11y(row, r, edit_tip.as_ref(), loc))
            },
        );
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

fn row_swipe(actions: &[BrushSwipeAction], pulls: bool, width: f32) -> LayerSwipePolicy {
    LayerSwipePolicy::new(actions.len(), actions.iter().any(|action| action.enabled), pulls, width)
}

#[allow(clippy::too_many_arguments)]
fn paint_swipe_tray(
    out: &mut CapyPaintCtx<'_>, mount: &mut FloatingBodyMount<'_, ComponentKey, UiAction, DialogItem>,
    theme: &CapyTheme, parent: NodeId, row_r: Rect, actions: &[BrushSwipeAction], pulls: bool, presented: f32,
    item_for: impl Fn(usize) -> LibraryItem,
) -> f32 {
    let policy = row_swipe(actions, pulls, row_r.width);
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

fn emit_offscreen_a11y(
    out: &mut CapyPaintCtx<'_>, owner: ComponentKey, parent: NodeId, vp: Rect, rows: impl Iterator<Item = usize>,
    make: impl Fn(usize) -> (Option<NodeId>, Rect, accesskit::Node),
) {
    if !out.declares_a11y() { return; }
    for idx in rows {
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

fn side_row_a11y(row: &SideRow<'_>, rect: Rect, loc: &Localizer) -> accesskit::Node {
    let mut n = match (row.set, row.heading) {
        (Some(set), _) => labeled_node(Role::Button, format!("brush-library-set-{}", set.key), &set.accessible_name, Some(rect)),
        (_, Some(heading)) => {
            let mut n = labeled_node(Role::Button, format!("brush-library-heading-{}", heading.key), &*heading.label, Some(rect));
            n.set_expanded(!heading.folded);
            n.add_action(if heading.folded { Action::Expand } else { Action::Collapse });
            n
        }
        _ => labeled_node(Role::Button, "brush-library-recent", row.label.as_ref(), Some(rect)),
    };
    n.add_action(Action::Click);
    n.add_action(Action::Focus);
    if row.set.is_some() || row.heading.is_some() { n.add_action(Action::ShowContextMenu); }
    add_reorder_a11y(&mut n, row.steps, loc);
    if row.set.map_or(row.heading.is_none() && row.mark != RowMark::Plain, |set| set.chosen) { n.set_selected(true); }
    n
}

fn add_reorder_a11y(n: &mut accesskit::Node, steps: RowSteps, loc: &Localizer) {
    if steps.up {
        n.push_custom_action(CustomAction {
            id: A11Y_MOVE_UP,
            description: loc.text(MessageId::NATIVE_HEADER_MOVE_UP).to_string(),
        });
    }
    if steps.down {
        n.push_custom_action(CustomAction {
            id: A11Y_MOVE_DOWN,
            description: loc.text(MessageId::NATIVE_HEADER_MOVE_DOWN).to_string(),
        });
    }
    if !n.custom_actions().is_empty() {
        n.add_action(Action::CustomAction);
    }
}

fn brush_row_a11y(row: &LibraryBrushRow, rect: Rect, edit_tip: &str, loc: &Localizer) -> accesskit::Node {
    let mut n = labeled_node(Role::ListItem, format!("brush-library-row-{}", row.id), &row.accessible_name, Some(rect));
    n.add_action(Action::Click);
    n.add_action(Action::Focus);
    n.add_action(Action::ShowContextMenu);
    add_reorder_a11y(&mut n, row.steps, loc);
    if row.chosen { n.set_selected(true); }
    if row.active { n.set_description(edit_tip); }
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

fn row_rect(ctx: &CapyEventCtx<'_>, item: LibraryItem) -> Option<Rect> {
    let mount = ctx.state().brush_settings.library.mount.get()?;
    let (hit, _) = ctx.layout().parts.overlay_find_node(mount, item_node(item, FormTarget::Activate)?)?;
    ctx.whole_rect_of(hit)
}

fn panel_rect(ctx: &CapyEventCtx<'_>) -> Option<Rect> {
    let mount = ctx.state().brush_settings.library.mount.get()?;
    [OverlayPart::DialogCard, OverlayPart::EdgeSheetBody].iter().find_map(|part| ctx.rect_of(ctx.layout().parts.overlay_hit(mount, part)?))
}

fn node_row(view: &BrushSettingsView, node: NodeId) -> Option<LibraryItem> {
    let side = view.library.iter().flat_map(|lib| lib.rows.iter().map(|&row| side_item(lib, row)));
    let brushes = view.library.iter().flat_map(|lib| lib.brushes.iter().map(|row| LibraryItem::Brush(row.id)));
    let picks = view.drawer_picker.iter().flat_map(|picker| picker.rows.iter().map(|row| picker_row_item(&row.key)));
    side.chain(brushes).chain(picks).chain([LibraryItem::Title]).find(|&item| item_node(item, FormTarget::Activate) == Some(node))
}

fn row_menu(view: &BrushSettingsView, item: LibraryItem, loc: &Localizer) -> Option<ContextMenu> {
    match item {
        LibraryItem::Brush(id) => view.library.as_deref()?.brush_menu(id, loc),
        LibraryItem::Set(set) => view.library.as_deref()?.set_menu(set, loc),
        LibraryItem::Heading(library) => view.library.as_deref()?.library_menu(library, loc),
        LibraryItem::Title => view.library.as_deref().and_then(|lib| lib.library_menu(lib.destinations.shown?, loc)),
        item => font_row(view, item)?.menu(loc),
    }
}

fn step_row(view: &BrushSettingsView, node: NodeId, delta: i32) -> Option<UiAction> {
    let lib = view.library.as_deref()?;
    Some(lib_action(match node_row(view, node)? {
        LibraryItem::Brush(id) => BrushLibraryAction::StepBrushes { ids: vec![id], set: lib.active_set()?, delta },
        LibraryItem::Set(set) if lib.sets.iter().any(|row| row.key == set && row.movable) => BrushLibraryAction::StepSet { set, delta },
        LibraryItem::Heading(library) => return lib.step_library(library, delta),
        _ => return None,
    }))
}

fn record_stepped_side_row(ctx: &mut CapyEventCtx<'_>, view: &BrushSettingsView, lib: &layer_ui::BrushLibraryView, node: NodeId) {
    ctx.state_mut().brush_settings.library.stepped_row = node_row(view, node).and_then(|item| Some((item, side_index(lib, item)?)));
}

fn open_library_menu(
    ctx: &CapyEventCtx<'_>, item: LibraryItem, model: ContextMenu, anchor: Rect, hit: Option<LocalHit>, node: Option<NodeId>,
) -> Update<AppIntent> {
    let opener = hit.map(|h| h.mount).or_else(|| ctx.state().brush_settings.library.mount.get()).map(|m| (m, node));
    let upd = Update::intent(MenuSource::Frozen(AppPopupKey::BrushLibrary { item }, Arc::new(model)).open(anchor, opener));
    match node { Some(n) => upd.with_focus(n), None => upd }
}

fn open_row_menu(ctx: &CapyEventCtx<'_>, view: &BrushSettingsView, loc: &Localizer, node: NodeId) -> Option<Update<AppIntent>> {
    let item = node_row(view, node)?;
    Some(open_library_menu(ctx, item, row_menu(view, item, loc)?, row_rect(ctx, item).unwrap_or(Rect::ZERO), None, Some(node)))
}

pub(crate) fn toggle_search(ctx: &mut CapyEventCtx<'_>, view: &BrushSettingsView) -> Update<AppIntent> {
    if ctx.state().brush_settings.library.search.is_shown() { hide_search(ctx, view) } else { show_search(ctx, String::new()) }
}

fn searched(view: &BrushSettingsView) -> Option<&str> {
    view.library.as_deref().map(|library| library.search_query.as_str())
        .or_else(|| view.drawer_picker.as_deref().filter(|picker| picker.picker.has_search()).map(|picker| picker.search_query.as_str()))
}

fn show_search(ctx: &mut CapyEventCtx<'_>, query: String) -> Update<AppIntent> {
    let scale = ctx.layout().scale.max(0.5);
    ctx.state_mut().brush_settings.library.search.show(&query, layer_ui_kit::CAPY_METRICS.typography.body.size, scale);
    let update = Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query })));
    with_item_focus(update, LibraryItem::Search, FormTarget::Field).with_rebuild().with_ime_changed()
}

fn hide_search(ctx: &mut CapyEventCtx<'_>, view: &BrushSettingsView) -> Update<AppIntent> {
    ctx.state_mut().brush_settings.library.search.hide();
    let update = if searched(view).is_some_and(|query| !query.is_empty()) {
        Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: String::new() })))
    } else {
        Update::consumed()
    };
    let toggle = crate::overlays::OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::SearchToggle), target: FormTarget::Activate }).node();
    toggle.into_iter().fold(update, Update::with_focus).with_rebuild().with_ime_changed()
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
    let movable = |set| lib.sets.iter().any(|row| row.key == set && row.movable);
    match item {
        LibraryItem::Brush(_) => {
            let mut offers = ctk::LeafOffers::from(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, true, true));
            if !ctx.state().brush_settings.library.swipe.is_open(&item) {
                offers = offers.with_tap(ctk::TapBinding::CONTROL);
            }
            offers.drag_keeps = Some(layer_ui::steer_quick_menu_drag());
            Some(offers)
        }
        LibraryItem::Set(set) if view.narrow => Some(if movable(set) { ctk::Pickup::Hold.offers() } else { GestureOffers::TAP }.into()),
        LibraryItem::Set(set) => Some(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, movable(set), true).into()),
        LibraryItem::Heading(_) if view.narrow => Some(ctk::Pickup::Hold.offers().into()),
        LibraryItem::Heading(_) => Some(layer_ui_kit::drag_roles::hold_reorder_row(ev.source, true, false).into()),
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
            ctx.state_mut().brush_settings.library.search.hide();
            act(BrushLibraryAction::SelectRecent)
        }
        LibraryItem::Set(set) => {
            let lib = view.library.as_deref()?;
            if lib.active_set() == Some(set) && let Some(menu) = lib.set_menu(set, loc) {
                Some(open_library_menu(ctx, item, menu, anchor, hit, node))
            } else {
                ctx.state_mut().brush_settings.library.search.hide();
                let mut upd = act(BrushLibraryAction::SelectSet { set })?;
                upd.push_intent(AppIntent::from(lib_action(BrushLibraryAction::RowClicked { row: GroupRow::Set(set) })));
                Some(upd)
            }
        }
        LibraryItem::Heading(library) => {
            let folded = view.library.as_deref()?.headings.iter().find(|heading| heading.key == library)?.folded;
            act(BrushLibraryAction::FoldLibrary { library, folded: !folded })
        }
        LibraryItem::Title => Some(open_library_menu(ctx, item, view.library.as_deref()?.destinations.title_menu(loc)?, anchor, hit, node)),
        LibraryItem::BrushChevron(id) => {
            let action = open_brush_action(view.library.as_deref()?, id);
            ctx.state_mut().brush_settings.library.save_scroll_for_brush();
            Some(Update::intent(AppIntent::from(action)))
        }
        LibraryItem::BrushSwipeAction(id, index) => {
            let action = view.library.as_deref()?.brushes.iter().find(|r| r.id == id)?.swipe_actions.get(index as usize)?.action.clone();
            ctx.state_mut().brush_settings.library.swipe.close();
            Some(Update::intent(AppIntent::from(action)).with_rebuild())
        }
        LibraryItem::SetSwipeAction(set, index) => {
            let action = view.library.as_deref()?.sets.iter().find(|r| r.key == set)?.swipe_actions.get(index as usize)?.action.clone();
            ctx.state_mut().brush_settings.library.swipe.close();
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
            ctx.state_mut().brush_settings.library.search.hide();
            act(BrushLibraryAction::SelectDrawerPickerSet { key: layer_ui::DrawerPickerSetKey::Slot { slot } })
        }
        LibraryItem::FilterSet(_) | LibraryItem::FontSet(_) => {
            let key = view.drawer_picker.as_deref()?.sets.iter().find(|s| picker_set_item(&s.key) == item)?.key.clone();
            ctx.state_mut().brush_settings.library.search.hide();
            act(BrushLibraryAction::SelectDrawerPickerSet { key })
        }
        LibraryItem::FontFavorite(_) => {
            let action = font_row(view, item)?.favorite_action(loc)?.action;
            ctx.state_mut().brush_settings.library.swipe.close();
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
        LibraryItem::Search | LibraryItem::Rename => None,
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
        LibraryItem::Heading(_) => true,
        LibraryItem::Title => lib.destinations.shown.is_some(),
        _ => false,
    }
}

pub(crate) fn tooltip(view: &BrushSettingsView, item: LibraryItem, loc: &Localizer) -> Option<String> {
    match item {
        LibraryItem::Back => Some(view.back_tooltip.to_string()),
        LibraryItem::Search => Some(loc.text(view.drawer_picker.as_deref().map_or(MessageId::BRUSH_LIBRARY_SEARCH, |picker| picker.picker.search_hint())).to_string()),
        LibraryItem::BrushChevron(_) => Some(layer_ui::CommandId::EditBrush.localized_label(loc).to_string()),
        LibraryItem::ToolChevron(_) => Some(layer_ui::CommandId::ShowToolSettingsBar.localized_label(loc).to_string()),
        _ => None,
    }
}

pub(crate) fn secondary(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, rect: Rect, pos: Option<[f32; 2]>, press: Option<ctk::PressId>) -> Update<AppIntent> {
    let part = hit.and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(f) => Some(*f), _ => None }).flatten());
    let Some(FormPart { item: DialogItem::Brush(BrushItem::Library(lib_item)), .. }) = part else { return Update::consumed() };
    let mut upd = cancel_drag_for(ctx, press).unwrap_or_else(Update::consumed);
    let Some(snap) = presented_snap(ctx) else { return upd };
    let loc = &snap.settings.localization;
    let anchor = pos.map_or(rect, ctk::overlay::pointer_anchor);
    let menu = snap.brush_settings.as_deref().and_then(|view| row_menu(view, lib_item, loc));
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
        (LibraryItem::Rename, TextFieldEvent::Edited(_)) => Update::consumed().with_rebuild(),
        (LibraryItem::Rename, TextFieldEvent::Submitted(name)) => {
            lib.rename_action(&name).map_or_else(|| Update::consumed().with_rebuild(), |action| Update::intent(AppIntent::from(action)))
        }
        (LibraryItem::Rename, TextFieldEvent::Blurred(name)) if lib.renaming.is_some() => {
            Update::intent(AppIntent::from(lib.rename_action(&name).unwrap_or_else(|| lib_action(BrushLibraryAction::CancelRename))))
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
    for item in [LibraryItem::Search, LibraryItem::Rename] {
        if ctx.state().brush_settings.library.field_is_selected_by(item, ev) {
            let upd = ctx.state_mut().brush_settings.library.field_mut(item).pointer(ev, false);
            return route_field_update(ctx, item, upd);
        }
    }
    if ctx.state().brush_settings.library.swipe.is_owned_by(ev) {
        return ctx.state_mut().brush_settings.library.swipe.step(ev, LayerSwipePolicy::offset, LayerSwipePolicy::release, |item| Some(AppIntent::from(lib_action(BrushLibraryAction::Choose { row: group_row(item)?, extend: false }))));
    }
    if ctx.state().brush_settings.library.drag.as_ref().is_some_and(|drag| drag.holds(ev))
        && let Some(drag) = ctx.state_mut().brush_settings.library.drag.take()
    {
        return continue_drag(ctx, drag, ev);
    }

    let lib_item = hit
        .and_then(|h| ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(f) => Some(*f), _ => None }).flatten())
        .and_then(|p| match p.item { DialogItem::Brush(BrushItem::Library(item)) => Some((item, p.target)), _ => None });

    if let Some((item @ (LibraryItem::Search | LibraryItem::Rename), FormTarget::Field)) = lib_item {
        if ev.phase.starts_contact() { ctx.state_mut().brush_settings.library.swipe.close(); }
        let upd = ctx.state_mut().brush_settings.library.field_mut(item).pointer(ev, true);
        let captured = upd.requests_capture();
        let upd = route_field_update(ctx, item, upd);
        return if captured { with_item_focus(upd, item, FormTarget::Field) } else { upd };
    }

    if let Some((item @ (LibraryItem::Brush(_) | LibraryItem::Set(_) | LibraryItem::Heading(_) | LibraryItem::FontRow(_)), target)) = lib_item {
        let host = &ctx.state().brush_settings.library;
        let on_held_drag = host.drag.as_ref().is_some_and(|d| ev.yields_to(Some(d.press_id())) && host.lifts(item));
        let on_held_swipe = host.swipe.is_held() && ev.yields_to(host.swipe.press_id()) && host.swipe.open_key() == Some(&item);
        if on_held_drag || on_held_swipe {
            return if ev.phase.starts_contact() { Update::consumed() } else { Update::ignored() };
        }
        if ctk::Pickup::Immediate.lifts(ev) { return lift_row(ctx, item, ev); }
        return button_pointer_update(ev, || {
            let swipe = &mut ctx.state_mut().brush_settings.library.swipe;
            let was_swiped = swipe.is_open(&item);
            swipe.close();
            let group = group_row(item).and_then(|row| library_view(presented_snap(ctx))?.group_click(row, ev.modifiers.primary(), ev.modifiers.shift));
            let upd = if was_swiped {
                Update::consumed().with_a11y_changed()
            } else if let Some(action) = group {
                Update::intent(AppIntent::from(action))
            } else if let LibraryItem::Brush(id) = item {
                handle_brush_row_click(ctx, id, ev)
            } else {
                let anchor = hit.and_then(|h| ctx.rect_of(h)).unwrap_or_default();
                activate_item(ctx, item, target, hit, anchor).unwrap_or_else(Update::consumed)
            };
            with_item_focus(upd, item, FormTarget::Activate)
        });
    }

    if let Some((item, target)) = lib_item {
        return button_pointer_update(ev, || {
            if !matches!(item, LibraryItem::BrushSwipeAction(..) | LibraryItem::SetSwipeAction(..) | LibraryItem::FontFavorite(_)) {
                ctx.state_mut().brush_settings.library.swipe.close();
            }
            let anchor = hit.and_then(|h| ctx.rect_of(h)).unwrap_or_default();
            activate_item(ctx, item, target, hit, anchor).unwrap_or_else(Update::consumed)
        });
    }

    button_pointer_update(ev, || {
        if ctx.state_mut().brush_settings.library.swipe.close() { Update::consumed().with_a11y_changed() } else { Update::consumed() }
    })
}

impl BrushLibraryHost {
    fn field_is_selected_by(&self, item: LibraryItem, ev: &PointerEvent) -> bool {
        let field = if item == LibraryItem::Search { self.search.field() } else { &self.rename };
        ev.belongs_to(field.press_id())
    }
}

fn group_row(item: LibraryItem) -> Option<GroupRow> {
    match item { LibraryItem::Brush(id) => Some(GroupRow::Brush(id)), LibraryItem::Set(set) => Some(GroupRow::Set(set)), _ => None }
}

fn swipe_policy(view: &BrushSettingsView, item: LibraryItem, width: f32) -> Option<LayerSwipePolicy> {
    let lib = view.library.as_deref();
    Some(match item {
        LibraryItem::FontRow(_) => LayerSwipePolicy::new(1, true, false, width),
        LibraryItem::Brush(id) => row_swipe(&lib?.brushes.iter().find(|row| row.id == id)?.swipe_actions, true, width),
        LibraryItem::Set(set) if !view.narrow => lib?.sets.iter().find(|row| row.key == set).map(|row| row_swipe(&row.swipe_actions, row.movable, width))?,
        _ => return None,
    })
}

fn lift_row(ctx: &mut CapyEventCtx<'_>, item: LibraryItem, ev: &PointerEvent) -> Update<AppIntent> {
    let snap = ctx.snapshot_arc();
    let Some(view) = snap.as_deref().and_then(|snap| snap.brush_settings.as_deref()) else { return Update::consumed() };
    let (rect, list) = (row_rect(ctx, item).unwrap_or_default(), panel_rect(ctx).unwrap_or_default());
    let state = ctx.state_mut();
    let host = &mut state.brush_settings.library;
    if ev.yields_to(host.drag.as_ref().map(LibraryRowDrag::press_id)) || ev.yields_to(host.swipe.press_id()) { return Update::consumed(); }
    if let Some(old) = host.drag.take() && let Some(press) = old.bubble_press_id() {
        state.bubbles.interaction.cancel_pull(press);
    }
    let host = &mut state.brush_settings.library;
    host.swipe.close_unless(|open, _| *open == item);
    if claims_swipe(ev) && let Some(policy) = swipe_policy(view, item, rect.width + host.swipe.painted_offset(&item)) {
        host.swipe.press(item, ev, policy, LayerSwipePolicy::offset);
        return Update::consumed().with_capture();
    }
    let Some(lib) = view.library.as_deref() else { return Update::consumed() };
    host.swipe.close();
    let from = lib.active_set();
    let (rows, label) = match item {
        LibraryItem::Brush(id) => (lib.brushes_with(id).iter().map(|&id| LibraryRow::Brush { id, from }).collect(), lib.brushes.iter().find(|row| row.id == id).map(|row| &row.label)),
        LibraryItem::Set(set) => (lib.sets_with(set).into_iter().map(LibraryRow::Set).collect(), lib.sets.iter().find(|row| row.key == set && row.movable).map(|row| &row.label)),
        LibraryItem::Heading(library) => (vec![LibraryRow::Library(library)], lib.headings.iter().find(|row| row.key == library).map(|row| &row.label)),
        _ => return Update::consumed(),
    };
    let Some(label) = label else { return Update::consumed() };
    let together = snap.as_deref().and_then(|snap| lib.together(group_row(item)?, &snap.settings.localization));
    let label = together.as_ref().unwrap_or(label);
    let bubble = if let [LibraryRow::Brush { id, .. }] = rows[..] { Some(BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } }) } else { None };
    let drag = LibraryRowDrag::lift(RowGrab { rows, label: label.to_string(), rect, list, bubble, pickup: ctk::Pickup::Immediate }, ev, &mut state.bubbles.interaction);
    state.brush_settings.library.drag = Some(drag);
    with_item_focus(Update::consumed().with_capture().with_pointer_cursor_capture().with_rebuild(), item, FormTarget::Activate)
}

fn cancel_drag_for(ctx: &mut CapyEventCtx<'_>, press: Option<ctk::PressId>) -> Option<Update<AppIntent>> {
    let host = &mut ctx.state_mut().brush_settings.library;
    if let Some(drag) = host.drag.take_if(|d| press.is_none_or(|p| d.press_id() == p)) {
        return Some(end_drag(ctx, &drag));
    }
    (host.swipe.is_held() && press.is_none_or(|p| host.swipe.press_id() == Some(p)) && host.swipe.cancel())
        .then(|| Update::consumed().with_rebuild())
}

fn end_drag(ctx: &mut CapyEventCtx<'_>, drag: &LibraryRowDrag) -> Update<AppIntent> {
    let viewport = ctx.layout().viewport;
    let mut upd = Update::consumed().with_rebuild();
    if let Some(press) = drag.bubble_press_id()
        && let Some(cancel) = ctx.state_mut().bubbles.interaction.cancel_pull_intent(press, drag.point(), viewport)
    {
        upd.push_intent(cancel);
    }
    if let Some(closes) = library_view(latest_snap(ctx)).and_then(layer_ui::BrushLibraryView::end_drop) { upd.push_intent(AppIntent::from(closes)); }
    upd
}

enum Under { Row(LibraryItem), List, Chip(SetKey) }

fn under(ctx: &CapyEventCtx<'_>, snap: &UiSnapshot, pos: [f32; 2]) -> Option<Under> {
    ctx.find_at(pos, |parts, hit| {
        let drawer = parts.with_overlay(hit, |part| match part {
            OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Library(item)), .. }) => Some(Under::Row(item.row())),
            OverlayPart::DialogBody(key) if *key == OverlayScroll::BrushLibraryRows.key() => Some(Under::List),
            _ => None,
        });
        drawer.flatten().or_else(|| parts.with_panel(hit, |panel, part| Some(Under::Chip(choice_set(panel, snap, part)?.1))).flatten())
    })
}

fn drop_at(ctx: &CapyEventCtx<'_>, snap: &UiSnapshot, view: &BrushSettingsView, drag: &LibraryRowDrag, ev: &PointerEvent) -> Option<Landing> {
    let (lib, copy) = (view.library.as_deref()?, ev.modifiers.alt);
    let after = |item, sideways| Some(drop_slot([(0, row_rect(ctx, item)?)], ev.pos, sideways)?.after);
    let beside = |drop: layer_ui::SideDrop| LibraryDrop { hint: DropHint::Row(side_item(lib, lib.rows[drop.row]), drop.position), action: drop.action };
    let folded = |item| lib.headings.iter().find(|heading| heading.folded && LibraryItem::Heading(heading.key) == item).map(|heading| Opens::Library(heading.key));
    let from = match *drag.rows().first()? {
        LibraryRow::Brush { from, .. } => from,
        LibraryRow::Set(_) => {
            let sets: Vec<_> = drag.rows().iter().filter_map(|row| row.set()).collect();
            if !drag.is_inside(ev) { return Landing::show_under(&ctx.layout().parts, ctx.hits(), |hit| ctx.rect_of(hit), snap, &sets, ev); }
            let Under::Row(over) = under(ctx, snap, ev.pos)? else { return None };
            return Some(Landing { drop: lib.drop_sets(sets, side_index(lib, over)?, after(over, view.narrow)?).map(beside), opens: folded(over) });
        }
        LibraryRow::Library(library) => {
            let Under::Row(over) = under(ctx, snap, ev.pos)? else { return None };
            return Some(beside(lib.drop_library(library, side_index(lib, over)?, after(over, view.narrow)?)?).into());
        }
    };
    let ids: Arc<[u32]> = drag.rows().iter().filter_map(|row| row.brush()).collect();
    let over = match under(ctx, snap, ev.pos)? {
        Under::Chip(set) => return Some(Landing::brushes_into(ids, set, copy)),
        Under::Row(LibraryItem::Set(set)) => return Some(Landing { opens: (lib.active_set() != Some(set)).then_some(Opens::Set(set)), ..Landing::brushes_into(ids, set, copy) }),
        Under::Row(over @ LibraryItem::Heading(_)) => return Some(Landing { drop: None, opens: folded(over) }),
        Under::Row(LibraryItem::Brush(over)) => Some((LibraryItem::Brush(over), lib.brushes.iter().position(|row| row.id == over)?)),
        Under::List => None,
        Under::Row(_) => return None,
    };
    let gap = over.and_then(|(item, index)| Some((index, after(item, false)?)));
    let hint = match (over, gap) {
        (Some((item, _)), Some((_, after))) => DropHint::Row(item, if after { LayerDropPosition::Below } else { LayerDropPosition::Above }),
        _ => DropHint::Row(LibraryItem::Set(lib.active_set()?), LayerDropPosition::Into),
    };
    Some(LibraryDrop { hint, action: lib.drop_brushes(ids, from, gap, copy)? }.into())
}

fn continue_drag(ctx: &mut CapyEventCtx<'_>, mut drag: LibraryRowDrag, ev: &PointerEvent) -> Update<AppIntent> {
    let snap = presented_snap(ctx).cloned();
    let shown = snap.as_ref().filter(|_| !drag.is_pulled()).and_then(|snap| Some((snap, snap.brush_settings.as_deref().filter(|view| view.library.is_some())?)));
    if shown.is_none() && !drag.is_pulled() { return end_drag(ctx, &drag).with_release(); }
    if let Some(list) = panel_rect(ctx) { drag.set_list(list); }
    let landing = shown.and_then(|(snap, view)| drop_at(ctx, snap, view, &drag, ev)).unwrap_or_default();
    let layout = ctx.layout_arc();
    let state = ctx.state_mut();
    let (step, mut upd) = crate::bubbles::BubblesController::with_row_pull(state, &layout, ev.viewport, Some(ev.source), |pull, library| {
        let scroll = [&mut library.sets_scroll, &mut library.rows_scroll].into_iter().find_map(|view| {
            let binding = *layout.scroll_bindings.get(&view.key())?;
            (binding.viewport_rect.x..binding.viewport_rect.max_x()).contains(&ev.pos[0]).then_some((view, binding))
        });
        drag.step(ev, landing.hit(), landing.drop.is_some(), scroll, pull)
    });
    let (ended, leaves) = (step.is_over(), step.is_over() || matches!(step, RowStep::Pulled));
    let closes = library_view(state.snapshot.as_deref()).filter(|_| leaves).and_then(layer_ui::BrushLibraryView::end_drop);
    if let Some(action) = landing.action(step).or(closes) { upd.push_intent(AppIntent::from(action)); }
    if !ended { state.brush_settings.library.drag = Some(drag); }
    upd.with_rebuild()
}

fn handle_brush_row_click(ctx: &mut CapyEventCtx<'_>, id: u32, ev: &PointerEvent) -> Update<AppIntent> {
    let snap = ctx.snapshot_arc();
    let Some(lib) = library_view(snap.as_deref()) else { return Update::consumed() };
    if ev.is_double_click() || lib.brushes.iter().any(|r| r.id == id && r.active) {
        ctx.state_mut().brush_settings.library.save_scroll_for_brush();
        return Update::intent(AppIntent::from(open_brush_action(lib, id)));
    }
    let mut upd = Update::intent(AppIntent::from(lib_action(BrushLibraryAction::RowClicked { row: GroupRow::Brush(id) })));
    upd.push_intent(AppIntent::from(select_brush_action(lib, id)));
    upd
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    if key.keysym == KEYSYM_ESCAPE && let Some(upd) = cancel_drag_for(ctx, None) { return upd.with_release(); }
    let focused = ctx.focused();
    let snap = latest_snap(ctx).cloned();
    let Some(view) = snap.as_ref().and_then(|s| s.brush_settings.as_deref()) else { return Update::ignored() };
    let lib = view.library.as_deref();
    let picker = view.drawer_picker.as_deref();
    if lib.is_none() && picker.is_none() { return Update::ignored(); }
    let query = searched(view);

    if key.keysym == KEYSYM_ESCAPE {
        if lib.is_some_and(|l| l.renaming.is_some()) { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::CancelRename))); }
        if lib.is_some_and(|l| l.choosing) { return Update::intent(AppIntent::from(lib_action(BrushLibraryAction::LetGo))); }
        if ctx.state().brush_settings.library.search.is_shown() || query.is_some_and(|query| !query.is_empty()) {
            return hide_search(ctx, view);
        }
        return Update::intent(AppIntent::from(UiAction::BrushSettings { action: BrushSettingsAction::Close }));
    }

    if let Some(item) = focused.and_then(|node| ctx.state().brush_settings.library.field_for_node(node)) {
        let upd = ctx.state_mut().brush_settings.library.field_mut(item).key(key);
        return upd.flat_map(|e| text_event_to_update(item, e, view));
    }
    if let Some(query) = query.filter(|_| key.modifiers.primary_chord() && matches!(key.keysym, 0x46 | 0x66)) { return show_search(ctx, query.to_owned()); }
    if crate::panels::activation_key(key)
        && let Some(node) = focused
        && let Some(upd) = click_node(ctx, node).or_else(|| crate::brush_settings::click(ctx, node))
    {
        return upd;
    }
    if let Some(fonts) = picker.filter(|picker| picker.picker == DrawerPicker::Fonts)
        && let Some(at) = fonts.rows.iter().position(|row| focused.is_some() && item_node(picker_row_item(&row.key), FormTarget::Activate) == focused)
    {
        if context_menu_key(key) { return open_row_menu(ctx, view, &snap.as_ref().unwrap().settings.localization, focused.unwrap()).unwrap_or_else(Update::ignored); }
        if key.modifiers.alt || key.modifiers.primary() || !matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN) { return Update::ignored(); }
        let next = if key.keysym == KEYSYM_UP { at.checked_sub(1) } else { Some(at + 1) };
        let Some(row) = next.and_then(|next| fonts.rows.get(next)) else { return Update::consumed() };
        ctx.state().brush_settings.library.row_reveal.request(None, RevealAlign::Nearest);
        return with_item_focus(Update::intent(AppIntent::from(row.item.action.clone())).with_rebuild(), picker_row_item(&row.key), FormTarget::Activate);
    }
    let Some(lib) = lib else { return Update::ignored() };
    if context_menu_key(key) && let Some(node) = focused
        && let Some(upd) = open_row_menu(ctx, view, &snap.as_ref().unwrap().settings.localization, node)
    {
        return upd;
    }
    if key.modifiers.alt && !key.modifiers.primary() && matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN)
        && let Some(node) = focused
    {
        let delta = if key.keysym == KEYSYM_UP { -1 } else { 1 };
        if let Some(action) = step_row(view, node, delta) {
            record_stepped_side_row(ctx, view, lib, node);
            return Update::intent(AppIntent::from(action));
        }
    }
    if lib.renaming.is_none() && let Some(typed) = ctk::text_edit::typed_text(key).filter(|typed| !typed.trim().is_empty()) {
        return show_search(ctx, format!("{}{typed}", lib.search_query));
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
    if view.library.is_none() && view.drawer_picker.is_none() { return None; }
    match req.action {
        Action::Click => click_node(ctx, req.target_node),
        Action::Expand | Action::Collapse => {
            let LibraryItem::Heading(library) = node_row(view, req.target_node)? else { return None };
            Some(Update::intent(AppIntent::from(lib_action(BrushLibraryAction::FoldLibrary { library, folded: req.action == Action::Collapse }))))
        }
        Action::ShowContextMenu => open_row_menu(ctx, view, &snap.settings.localization, req.target_node),
        Action::CustomAction => {
            let Some(ActionData::CustomAction(action_id)) = req.data else { return None };
            let delta = match action_id {
                A11Y_MOVE_UP => -1,
                A11Y_MOVE_DOWN => 1,
                _ => return None,
            };
            let action = step_row(view, req.target_node, delta)?;
            if let Some(lib) = view.library.as_deref() { record_stepped_side_row(ctx, view, lib, req.target_node); }
            Some(Update::intent(AppIntent::from(action)).with_focus(req.target_node))
        }
        Action::SetValue => {
            let ActionData::Value(text) = req.data.as_ref()? else { return None };
            if item_node(LibraryItem::Search, FormTarget::Field) == Some(req.target_node) {
                let _ = ctx.state_mut().brush_settings.library.search.field_mut().set_text(text);
                return Some(Update::intent(AppIntent::from(lib_action(BrushLibraryAction::SetSearch { query: text.to_string() }))));
            }
            if item_node(LibraryItem::Rename, FormTarget::Field) == Some(req.target_node) {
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
            .and_then(|l| l.renaming_set())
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
                AppOutputOp::Action(SessionCommand::Ui {
                    action: UiAction::BrushLibrary {
                        action: BrushLibraryAction::RenameSet { set, name }
                    },
                    ..
                }) if *set == new_set && name == "Studio Inks"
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
            let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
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
            .and_then(|l| l.renaming_set())
            .expect("NewSet starts inline rename");
        host.update_snapshot(rename_snap, 1_200_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_250_000_000);

        let rename_node = item_node(LibraryItem::Rename, FormTarget::Field).unwrap();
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
                    (*part == OverlayPart::Form(form_part(LibraryItem::Rename, FormTarget::Field))).then_some(*r)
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
            AppOutputOp::Action(SessionCommand::Ui {
                action: UiAction::BrushLibrary {
                    action: BrushLibraryAction::RenameSet { set, name }
                },
                ..
            }) if *set == new_set && name == "Bottom Set"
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
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CancelRename }).unwrap();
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

        let rename_node = super::item_node(super::LibraryItem::Rename, super::FormTarget::Field).unwrap();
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
    fn erasers_drawer_starts_with_recent_and_eraser_emits_cutout_only_for_non_staged_and_switches_vector_modes() {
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
            assert!(recent_b.y1 <= eraser_set_b.y0 + 0.5 && eraser_set_b.y1 <= second_set_b.y0 + 0.5);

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
        let set = LibraryItem::Set(lib.sets.iter().find(|set| set.movable).unwrap().key);
        for (item, travel) in [
            (LibraryItem::Brush(lib.brushes[0].id), [-48.0, 0.0]),
            (LibraryItem::Recent, [0.0, -48.0]),
            (set, [0.0, -48.0]),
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
        let target_set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { set: target_set, name: "Custom 0".into() } }).unwrap();
        for i in 1..16 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
            let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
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
        assert!(built.actions.iter().all(|a| !matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { .. } | BrushLibraryAction::CancelRename })),
            "scrolling away must not commit or cancel set rename: {:?}", built.actions);
        assert!(host.ime_state().enabled, "brush set rename must keep typing when scrolled out");
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("X".into()), ..Default::default() }, 400_000_000);
        assert!(host.ime_state().surrounding_text.ends_with('X'));

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::DeleteSet { set: target_set, brushes: Default::default() } }).unwrap();
        snap = apply_host_measurements(&mut session, vp, 1.0, 3);
        host.update_snapshot(snap, 500_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 600_000_000);
        assert!(!host.ime_state().enabled, "deleting the renamed set must end the edit");
    }

    #[test]
    fn a_phone_drawer_shows_each_letter_while_it_is_typed() {
        use super::{BrushItem, DialogItem, FormPart};

        let vp = [411.0_f32, 891.0_f32];
        let mut session = test_session_with_preset(Platform::Android, [411, 891], WorkspacePreset::Painter);
        let _ = apply_host_measurements(&mut session, vp, 1.0, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        let mut now = 0;
        let mut show = |host: &mut WorkspaceHost, session: &mut _, revision| {
            now += 2_000_000_000;
            host.update_snapshot(apply_host_measurements(session, vp, 1.0, revision), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now + 1_000_000_000);
        };
        let typed = |host: &mut WorkspaceHost, node, text: &str| {
            for c in text.chars() { let _ = host.key_event(&KeyPress { keysym: c as u32, utf8: c.to_string(), modifiers: KeyModifiers::default() }, 20_000_000_000); }
            let _ = host.build_scene(vp, 1.0, Some(true), 20_100_000_000);
            host.build_accessibility_tree().nodes.into_iter().find(|(id, _)| *id == node).and_then(|(_, node)| node.value().map(str::to_owned))
        };

        session.dispatch(UiAction::Invoke { command: CommandId::NewBrushSet }).unwrap();
        for revision in 1..4 { show(&mut host, &mut session, revision); }
        assert_eq!(typed(&mut host, item_node(LibraryItem::Rename, FormTarget::Field).unwrap(), "Reef").as_deref(), Some("Reef"));

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CancelRename }).unwrap();
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 } }).unwrap();
        for revision in 4..7 { show(&mut host, &mut session, revision); }
        let node = OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Setting("size")), target: FormTarget::Readout }).node().unwrap();
        let request = accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        let _ = host.apply_accessibility_action(request, 19_000_000_000);
        let _ = host.key_event(&KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() }, 19_050_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 19_100_000_000);
        assert_eq!(typed(&mut host, node, "37").as_deref(), Some("37"));
    }

    #[test]
    fn moving_from_a_menu_leaves_the_scrolled_lists_where_they_are() {
        use layer_ui::{SetKey, Tool, ToolGroup};
        let vp = [1400.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Painter);
        let _ = apply_host_measurements(&mut session, vp, 1.0, 0);
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewLibrary { sets: Vec::new() } }).unwrap();
        let hollis = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_library().unwrap();
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: hollis, name: "Hollis".into() } }).unwrap();
        let mut target_set = SetKey::Own(1);
        let mut selected_set = SetKey::Own(1);
        for i in 1..=22 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Brush } }).unwrap();
            let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameSet { set, name: format!("Pack {i:02}") } }).unwrap();
            if i == 18 { target_set = set; }
            if i == 19 { selected_set = set; }
        }
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut now = 100_000_000u64;
        let mut rev = 1u64;
        let mut show = |host: &mut WorkspaceHost, session: &mut _| -> u64 {
            now += 100_000_000;
            rev += 1;
            host.update_snapshot(apply_host_measurements(session, vp, 1.0, rev), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            now += 100_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            now
        };
        show(&mut host, &mut session);

        let sets_key = OverlayScroll::BrushLibrarySets.key();
        let rows_key = OverlayScroll::BrushLibraryRows.key();
        let max_sets = host.latest_layout().scroll_bindings.get(&sets_key).expect("scrollable sets list").max_scroll_y;
        assert!(max_sets > 300.0);
        host.sync_scroll_offset(sets_key, max_sets);
        let t = show(&mut host, &mut session);
        let set_node = item_node(LibraryItem::Set(target_set), FormTarget::Activate).unwrap();
        let _ = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: set_node,
            data: None,
        }, t + 10_000_000);
        show(&mut host, &mut session);
        let before_sets_scroll = host.scroll_offset(sets_key);
        assert!(before_sets_scroll > 250.0);

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::MoveSets { sets: vec![target_set], library: hollis, before: None } }).unwrap();
        show(&mut host, &mut session);
        let after_sets_scroll = host.scroll_offset(sets_key);
        assert!((after_sets_scroll - before_sets_scroll).abs() <= 70.0, "moved set must not scroll list to top: before={before_sets_scroll} after={after_sets_scroll}");
        let notice = session.state().notice.as_ref().expect("move notice");
        assert!(notice.text.contains("Pack 18") && notice.text.contains("Hollis"), "{notice:?}");
        assert!(notice.actions.iter().any(|a| a.label == "Undo"), "{notice:?}");

        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: selected_set } }).unwrap();
        let t = show(&mut host, &mut session);
        let selected_node = item_node(LibraryItem::Set(selected_set), FormTarget::Activate).unwrap();
        let _ = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: selected_node,
            data: None,
        }, t + 10_000_000);
        show(&mut host, &mut session);
        let before_selected_scroll = host.scroll_offset(sets_key);
        assert!(before_selected_scroll > 250.0);
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::MoveSets { sets: vec![selected_set], library: hollis, before: None } }).unwrap();
        show(&mut host, &mut session);
        let after_selected_scroll = host.scroll_offset(sets_key);
        assert!((after_selected_scroll - before_selected_scroll).abs() <= 70.0, "moving the selected set must not scroll list to top: before={before_selected_scroll} after={after_selected_scroll}");
        let notice = session.state().notice.as_ref().expect("selected move notice");
        assert!(notice.text.contains("Pack 19") && notice.text.contains("Hollis"), "{notice:?}");
        assert!(notice.actions.iter().any(|a| a.label == "Undo"), "{notice:?}");

        let paint = SetKey::Builtin(ToolGroup::Paint);
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: paint } }).unwrap();
        let sample = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[0].id;
        for _ in 0..16 {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CopyBrushes { ids: [sample].into(), destination: paint, index: None } }).unwrap();
        }
        show(&mut host, &mut session);
        let max_rows = host.latest_layout().scroll_bindings.get(&rows_key).expect("scrollable brushes list").max_scroll_y;
        assert!(max_rows > 300.0);
        host.sync_scroll_offset(rows_key, max_rows * 0.75);
        show(&mut host, &mut session);
        let before_rows_scroll = host.scroll_offset(rows_key);
        let moved_brush = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[12].id;
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { ids: [moved_brush].into(), destination: target_set, index: None } }).unwrap();
        show(&mut host, &mut session);
        let after_rows_scroll = host.scroll_offset(rows_key);
        assert!((after_rows_scroll - before_rows_scroll).abs() <= 90.0, "moved brush must not jump brush list: before={before_rows_scroll} after={after_rows_scroll}");
    }
}
