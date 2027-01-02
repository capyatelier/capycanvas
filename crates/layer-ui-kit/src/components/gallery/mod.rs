mod bar;
mod empty;
pub mod sidebar;
mod stack_tile;
#[cfg(test)]
mod tests;
mod tile;

use std::num::NonZeroU64;
use std::ops::Range;
use std::sync::Arc;

use accesskit::{Action, HasPopup, Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, keyed_node, labeled_button};
use ctk::paint::{ButtonParent, MountedButton};
use ctk::widget::{ScrollbarPresentation, ScrollbarTrack};
use ctk::{
    EdgeInsets, GestureAxis, Grid, Interaction, Lerp, LocalHit, MountId, PaintCtx, PartTable,
    ScrollAreaKey, ScrollScope, ScrollSpec, StableTransformPool, TextField, WindowChromeState,
    WindowControlButton, WindowControlLabels, WindowControlOrder, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TransformId};
use layer_ui::gallery::{CloudState, DrawingKey, GalleryItem, GallerySidebarKind, GalleryStatus, GalleryView, SIDEBAR_WIDTH};

use crate::components::breadcrumb::Crumb;
use crate::components::header::{mounted::part_node, mounted::HeaderPart};
use crate::metrics::gallery as gm;
use crate::{CapyClass, CapyTheme, GalleryTokens};

pub use sidebar::{GallerySidebarItemSpec, gallery_sidebar_scroll_key};
pub use tile::fit_drawing_rect;

const GALLERY_NODE_BASE: u64 = 92_000;

pub fn gallery_root_node_id() -> NodeId {
    keyed_node(GALLERY_NODE_BASE, hash_key("gallery-root"))
}

pub fn gallery_grid_node_id() -> NodeId {
    keyed_node(GALLERY_NODE_BASE, hash_key("gallery-grid"))
}

pub fn gallery_rename_error_node_id() -> NodeId {
    keyed_node(GALLERY_NODE_BASE, hash_key("gallery-rename-error"))
}

pub fn gallery_scroll_key() -> ScrollAreaKey {
    ScrollAreaKey(hash_key("gallery-grid-scroll"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GalleryCardId(NonZeroU64);

impl GalleryCardId {
    pub fn from_raw(raw: u64) -> Option<Self> { NonZeroU64::new(raw).map(Self) }
    pub fn scope(gallery: &GalleryView) -> u64 { hash_key((&gallery.active_location, &gallery.route)) }
    pub fn for_drawing(scope: u64, key: DrawingKey) -> Self { Self(NonZeroU64::new(hash_key(("gallery-card", scope, 1u8, key.get())).max(1)).unwrap()) }
    pub fn for_key(gallery: &GalleryView, key: DrawingKey) -> Self { Self::for_drawing(Self::scope(gallery), key) }
    pub fn for_stack(scope: u64, path: &str) -> Self { Self(NonZeroU64::new(hash_key(("gallery-card", scope, 2u8, path)).max(1)).unwrap()) }
    pub fn for_item(gallery: &GalleryView, item: &GalleryItem) -> Option<Self> {
        let scope = Self::scope(gallery);
        match item { GalleryItem::Stack(s) => Some(Self::for_stack(scope, &s.path)), _ => gallery.item_key(item).map(|k| Self::for_drawing(scope, k)) }
    }
    pub fn for_actionable_item(gallery: &GalleryView, item: &GalleryItem) -> Option<Self> {
        Self::for_item(gallery, item)
    }
    pub fn find_actionable(self, gallery: &GalleryView) -> Option<usize> {
        gallery.items.iter().position(|item| Self::for_actionable_item(gallery, item) == Some(self))
    }
    pub fn find_node(gallery: &GalleryView, node: accesskit::NodeId) -> Option<usize> {
        gallery.items.iter().position(|item| Self::for_actionable_item(gallery, item).is_some_and(|id| GalleryPart::Item(id).node() == node))
    }
}

pub fn gallery_sidebar_id(kind: &GallerySidebarKind) -> u64 { hash_key(("gallery-sidebar", kind)) }
pub fn gallery_crumb_id(gallery: &GalleryView, index: usize) -> u64 {
    let seg = &gallery.path[index];
    hash_key(("gallery-crumb", &gallery.active_location, seg.link.as_ref(), (index + 1 == gallery.path.len()).then_some(&gallery.route), &seg.label))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GalleryPart {
    DragRegion,
    WindowControl(WindowControlButton),
    Capy,
    Crumb(u64),
    Folder,
    More,
    Files,
    Back,
    NewDrawing,
    SaveAll,
    Import,
    SelectToggle,
    SelectAll,
    BulkShare,
    BulkDuplicate,
    BulkStack,
    BulkMoveToPrimary,
    BulkUngroup,
    BulkDelete,
    BulkMore,
    EmptyTrash,
    BannerPrimary,
    BannerSecondary,
    BannerDismiss,
    ImportCancel,
    SidebarScrim,
    SidebarPanel,
    SidebarEntry(u64),
    SidebarReconnect(u64),
    SidebarAddFolder,
    SidebarTrash,
    SidebarDivider,
    SidebarScrollbar,
    Item(GalleryCardId),
    ItemTitle(GalleryCardId),
    RenameField,
    Scrollbar,
    Background,
}

impl GalleryPart {
    pub fn key(&self) -> u64 {
        hash_key(("gallery-part", *self))
    }

    pub fn node(&self) -> NodeId {
        match self {
            Self::WindowControl(button) => part_node(&HeaderPart::WindowControl(*button)),
            _ => keyed_node(GALLERY_NODE_BASE, self.key()),
        }
    }
}

pub struct GalleryBannerSpec<'a> {
    pub message: &'a str,
    pub warning: bool,
    pub primary_label: Option<&'a str>,
    pub secondary_label: Option<&'a str>,
    pub dismissible: bool,
    pub dismiss_label: &'a str,
}

pub struct GalleryImportProgressSpec<'a> {
    pub label: &'a str,
    pub cancel_label: &'a str,
    pub fraction: f32,
}

pub struct GalleryRenameSpec<'a> {
    pub index: usize,
    pub field: &'a TextField,
    pub error: Option<&'a str>,
    pub label: &'a str,
}

pub struct GalleryDrawingSpec<'a> {
    pub id: Option<GalleryCardId>,
    pub title: &'a str,
    pub detail: &'a str,
    pub a11y_label: &'a str,
    pub preview_texture: Option<u64>,
    pub paper_color: Option<[f32; 4]>,
    pub aspect_ratio: Option<f32>,
    pub status: Option<GalleryStatus>,
    pub in_fallback: bool,
    pub cloud: CloudState,
    pub selected: bool,
    pub has_import_notes: bool,
    pub importing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GalleryStackPicture {
    pub texture: Option<u64>,
    pub aspect: Option<f32>,
}

pub struct GalleryStackSpec<'a> {
    pub id: GalleryCardId,
    pub title: &'a str,
    pub detail: &'a str,
    pub a11y_label: &'a str,
    pub path: &'a str,
    pub cover: Option<GalleryStackPicture>,
    pub behind: [Option<GalleryStackPicture>; 2],
    pub status: Option<GalleryStatus>,
    pub in_fallback: bool,
    pub selected: bool,
}

impl GalleryStackSpec<'_> {
    pub fn cover_aspect(&self) -> Option<f32> { self.cover.and_then(|cover| cover.aspect) }
    pub fn cover_texture(&self) -> Option<u64> { self.cover.and_then(|cover| cover.texture) }
}

pub struct GalleryImportableSpec<'a> {
    pub id: Option<GalleryCardId>,
    pub title: &'a str,
    pub badge: &'a str,
    pub a11y_label: &'a str,
    pub icon: &'static str,
    pub preview_texture: Option<u64>,
    pub aspect_ratio: Option<f32>,
}

pub enum GalleryItemSpec<'a> {
    Drawing(GalleryDrawingSpec<'a>),
    Stack(GalleryStackSpec<'a>),
    Importable(GalleryImportableSpec<'a>),
}

impl GalleryItemSpec<'_> {
    pub fn id(&self) -> Option<GalleryCardId> { match self { Self::Drawing(d) => d.id, Self::Stack(s) => Some(s.id), Self::Importable(f) => f.id } }
}

#[derive(Clone, Copy, Debug)]
pub struct GalleryDragGhostSpec<'a> {
    pub index: usize,
    pub rect: Rect,
    pub behind: &'a [usize],
}

#[derive(Clone, Copy, Debug)]
pub struct GalleryArrangement<'a> {
    pub indices: Option<&'a std::collections::HashMap<GalleryCardId, usize>>,
    pub keys: &'a [GalleryCardId],
    pub pinned: &'a [usize],
    pub drag: &'a ctk::GridDrag<GalleryCardId>,
}

impl GalleryArrangement<'_> {
    pub fn movable_slot(pinned: &[usize], visual: usize) -> Option<usize> {
        pinned.binary_search(&visual).err().map(|before| visual - before)
    }

    pub fn visual_slot(pinned: &[usize], movable: usize) -> usize {
        let (mut lo, mut hi) = (0, pinned.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pinned[mid] - mid <= movable { lo = mid + 1; } else { hi = mid; }
        }
        movable + lo
    }

    pub fn item_at(&self, slot: usize) -> usize {
        let Some(indices) = self.indices else { return slot };
        let Some(movable) = Self::movable_slot(self.pinned, slot) else { return slot };
        self.drag
            .slot_at(self.keys, movable)
            .and_then(|card_id| indices.get(&card_id).copied())
            .unwrap_or(slot)
    }
}

pub struct GalleryScreenContent<'a> {
    pub viewport: [f32; 2],
    pub safe_area: EdgeInsets,
    pub keyboard_height: f32,
    pub phone: bool,
    pub rtl: bool,
    pub chrome: WindowChromeState,
    pub window_control_order: WindowControlOrder,
    pub window_control_labels: &'a WindowControlLabels<Arc<str>>,
    pub path: &'a [Crumb<'a>],
    pub nested: bool,
    pub zen_icon: &'static str,
    pub back_label: &'a str,
    pub more_label: &'a str,
    pub new_label: &'a str,
    pub new_drawing_label: &'a str,
    pub is_trash: bool,
    pub trash_note: Option<&'a str>,
    pub empty_trash_label: Option<&'a str>,
    pub empty_trash_enabled: bool,
    pub select_mode: bool,
    pub select_label: &'a str,
    pub files_label: Option<&'a str>,
    pub done_label: &'a str,
    pub select_all_label: &'a str,
    pub selection_count_label: Option<&'a str>,
    pub has_selection: bool,
    pub chrome_progress: f32,
    pub import_label: &'a str,
    pub share_label: Option<&'a str>,
    pub duplicate_label: &'a str,
    pub stack_label: &'a str,
    pub move_to_primary_label: Option<&'a str>,
    pub ungroup_label: Option<&'a str>,
    pub delete_label: &'a str,
    pub can_share_selection: bool,
    pub can_duplicate_selection: bool,
    pub can_stack_selection: bool,
    pub can_move_selection: bool,
    pub can_import: bool,
    pub import_menu: bool,
    pub can_create: bool,
    pub can_select: bool,
    pub save_all: Option<(&'a str, bool)>,
    pub banner: Option<GalleryBannerSpec<'a>>,
    pub import_progress: Option<GalleryImportProgressSpec<'a>>,
    pub empty_note: Option<&'a str>,
    pub hidden_hero_index: Option<usize>,
    pub sidebar_progress: f32,
    pub sidebar_width: f32,
    pub sidebar_items: &'a [GallerySidebarItemSpec<'a>],
    pub sidebar_scroll_offset_y: f32,
    pub sidebar_drop_target: Option<usize>,
    pub items: &'a [GalleryItemSpec<'a>],
    pub rename: Option<GalleryRenameSpec<'a>>,
    pub drop_target: Option<usize>,
    pub drag_ghost: Option<GalleryDragGhostSpec<'a>>,
    pub arrangement: Option<GalleryArrangement<'a>>,
    pub scroll_key: ScrollAreaKey,
    pub scroll_offset_y: f32,
    pub scrollbar_presentation: Option<ScrollbarPresentation>,
    pub sidebar_scrollbar_presentation: Option<ScrollbarPresentation>,
    pub scroll_transforms: &'a StableTransformPool<ScrollAreaKey>,
    pub a11y_root_label: &'a str,
    pub a11y_grid_label: &'a str,
    pub a11y_busy: bool,
    pub open_badge: &'a str,
    pub unsaved_badge: &'a str,
    pub device_badge: &'a str,
    pub cloud_badge: &'a str,
    pub downloading_badge: &'a str,
    pub import_notes_badge: &'a str,
}

impl GalleryScreenContent<'_> {
    pub fn chrome_shown(&self) -> f32 {
        if self.select_mode { 1.0 } else { self.chrome_progress.clamp(0.0, 1.0) }
    }

    fn status_pill(&self, tokens: &GalleryTokens, status: Option<GalleryStatus>) -> Option<(&str, ctk_scene::Color, ctk_scene::Color)> {
        Some(match status? {
            GalleryStatus::Unsaved => (self.unsaved_badge, tokens.open_pill_fill, tokens.open_pill_text),
            GalleryStatus::Open => (self.open_badge, tokens.device_pill_fill, tokens.device_pill_text),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GalleryLayoutSpec {
    pub viewport: Rect,
    pub phone: bool,
    pub phone_portrait: bool,
    pub rtl: bool,
    pub top_bar: Rect,
    pub sidebar: Option<Rect>,
    pub sidebar_width: f32,
    pub sidebar_scrim: Option<Rect>,
    pub banner: Option<Rect>,
    pub trash_note: Option<Rect>,
    pub import_progress: Option<Rect>,
    pub scroll_viewport: Rect,
    pub bottom_bar: Option<Rect>,
    pub grid_origin: [f32; 2],
    pub grid_width: f32,
    pub grid: Grid,
    pub preview_height: f32,
    pub caption_height: f32,
    pub content_height: f32,
}

pub fn sidebar_edge(width: f32, rtl: bool, viewport_width: f32) -> ctk::Splitter {
    let min = layer_ui::gallery::SIDEBAR_MIN_WIDTH;
    ctk::Splitter {
        axis: ctk::GestureAxis::Horizontal, value: width, step: gm::SIDEBAR_WIDTH_STEP, pitch: if rtl { -1.0 } else { 1.0 },
        double_click: None,
        range: [min, layer_ui::gallery::SIDEBAR_MAX_WIDTH.min(viewport_width - gm::SIDEBAR_MIN_GRID_WIDTH).max(min)],
    }
}

impl GalleryLayoutSpec {
    pub fn compute(content: &GalleryScreenContent<'_>) -> Self {
        Self::compute_with_progress(
            content.viewport,
            content.safe_area,
            content.keyboard_height,
            content.phone,
            content.rtl,
            content.select_mode || content.is_trash,
            content.banner.is_some(),
            content.trash_note.is_some(),
            content.import_progress.is_some(),
            content.items.len(),
            content.sidebar_progress,
            content.sidebar_width,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_with_sidebar(
        viewport: [f32; 2],
        safe_area: EdgeInsets,
        keyboard_height: f32,
        phone: bool,
        rtl: bool,
        bottom_actions: bool,
        has_banner: bool,
        has_trash_note: bool,
        item_count: usize,
        sidebar_progress: f32,
    ) -> Self {
        Self::compute_with_progress(
            viewport,
            safe_area,
            keyboard_height,
            phone,
            rtl,
            bottom_actions,
            has_banner,
            has_trash_note,
            false,
            item_count,
            sidebar_progress,
            SIDEBAR_WIDTH,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_with_progress(
        viewport: [f32; 2],
        safe_area: EdgeInsets,
        keyboard_height: f32,
        phone: bool,
        rtl: bool,
        bottom_actions: bool,
        has_banner: bool,
        has_trash_note: bool,
        has_import_progress: bool,
        item_count: usize,
        sidebar_progress: f32,
        sidebar_width: f32,
    ) -> Self {
        let vp = Rect::from_size(viewport);
        let phone_portrait = phone && viewport[1] >= viewport[0];
        let top_h = if phone { gm::PHONE_TOP_BAR_HEIGHT } else { gm::HEADER_SIZE.height() };
        let band = Rect::new(0.0, 0.0, viewport[0], safe_area.top + top_h);
        let t = sidebar_progress.clamp(0.0, 1.0);
        let (sidebar, sidebar_width, sidebar_scrim, content_x, content_w) = if phone {
            if t > 0.001 {
                let drawer_w = (viewport[0] * 0.82).clamp(SIDEBAR_WIDTH.min(viewport[0]), 320.0);
                let drawer_h = (viewport[1] - band.max_y()).max(0.0);
                let x = if rtl {
                    viewport[0] - drawer_w * t
                } else {
                    -drawer_w * (1.0 - t)
                };
                (
                    Some(Rect::new(x, band.max_y(), drawer_w, drawer_h)),
                    drawer_w,
                    Some(Rect::new(0.0, band.max_y(), viewport[0], drawer_h)),
                    0.0,
                    viewport[0],
                )
            } else {
                (None, 0.0, None, 0.0, viewport[0])
            }
        } else {
            let max_w = (viewport[0] - gm::SIDEBAR_MIN_GRID_WIDTH).max(0.0);
            let panel_w = (sidebar_width * t).round().min(max_w);
            if panel_w > 0.5 {
                let panel_x = if rtl { viewport[0] - panel_w } else { 0.0 };
                let cx = if rtl { 0.0 } else { panel_w };
                (
                    Some(Rect::new(panel_x, 0.0, panel_w, viewport[1])),
                    sidebar_width.round().min(max_w),
                    None,
                    cx,
                    (viewport[0] - panel_w).max(1.0),
                )
            } else {
                (None, 0.0, None, 0.0, viewport[0])
            }
        };
        let top_bar = if phone { band } else { Rect::new(content_x, band.y, content_w, band.height) };
        let mut cursor_y = top_bar.max_y();
        let banner = has_banner.then(|| {
            let rect = Rect::new(content_x, cursor_y, content_w, gm::BANNER_HEIGHT);
            cursor_y = rect.max_y();
            rect
        });
        let trash_note = has_trash_note.then(|| {
            let rect = Rect::new(content_x, cursor_y, content_w, gm::TRASH_NOTE_HEIGHT);
            cursor_y = rect.max_y();
            rect
        });
        let top_progress = (has_import_progress && !phone_portrait).then(|| {
            let rect = Rect::new(content_x, cursor_y, content_w, gm::IMPORT_PROGRESS_HEIGHT);
            cursor_y = rect.max_y();
            rect
        });
        let bottom_bar = (phone_portrait && bottom_actions && keyboard_height <= 0.0).then(|| {
            let height = gm::PHONE_BOTTOM_BAR_HEIGHT + safe_area.bottom;
            Rect::new(0.0, (viewport[1] - height).max(cursor_y), viewport[0], height)
        });
        let mut bottom_limit = match bottom_bar {
            Some(bar) => bar.y,
            None => (viewport[1] - safe_area.bottom.max(keyboard_height)).max(cursor_y),
        };
        let bottom_progress = (has_import_progress && phone_portrait).then(|| {
            let h = gm::IMPORT_PROGRESS_HEIGHT.min((bottom_limit - cursor_y).max(0.0));
            let rect = Rect::new(0.0, (bottom_limit - h).max(cursor_y), viewport[0], h);
            bottom_limit = rect.y;
            rect
        });
        let import_progress = top_progress.or(bottom_progress);
        let scroll_viewport = Rect::new(content_x, cursor_y, content_w, (bottom_limit - cursor_y).max(0.0));
        let pad = if phone { gm::GRID_PAD_PHONE } else { gm::GRID_PAD_DESKTOP };
        let gap = if phone { gm::GRID_GAP_PHONE } else { gm::GRID_GAP_DESKTOP };
        let left_inset = content_x + if sidebar.is_some() && !phone && !rtl { pad } else { safe_area.left + pad };
        let right_inset = if sidebar.is_some() && !phone && rtl { pad } else { safe_area.right + pad };
        let grid_width = (content_x + content_w - left_inset - right_inset).max(1.0);
        let grid_base = if phone_portrait {
            Grid::new(gm::PHONE_PORTRAIT_COLUMNS, 1.0).gap(gap, gap)
        } else if phone {
            Grid::responsive_clamped(
                grid_width,
                gm::MIN_CELL_PHONE,
                gm::PHONE_LANDSCAPE_MIN_COLUMNS,
                gm::PHONE_LANDSCAPE_MAX_COLUMNS,
                gap,
                1.0,
            )
            .gap(gap, gap)
        } else {
            Grid::responsive_clamped(
                grid_width,
                gm::MIN_CELL_DESKTOP,
                gm::DESKTOP_MIN_COLUMNS,
                gm::DESKTOP_MAX_COLUMNS,
                gap,
                1.0,
            )
            .gap(gap, gap)
        };
        let cell_width = grid_base.cell_width(grid_width);
        let preview_height = (cell_width * gm::PREVIEW_ASPECT_HEIGHT_RATIO).round();
        let caption_height = if phone { gm::CAPTION_HEIGHT_PHONE } else { gm::CAPTION_HEIGHT_DESKTOP };
        let row_height = preview_height + gm::CAPTION_GAP + caption_height;
        let grid = grid_base.row_height(row_height).rtl(rtl);
        let grid_origin = [left_inset, scroll_viewport.y + pad];
        let content_height = if item_count == 0 {
            scroll_viewport.height
        } else {
            grid.height(item_count) + pad * 2.0
        };
        Self {
            viewport: vp,
            phone,
            phone_portrait,
            rtl,
            top_bar,
            sidebar,
            sidebar_width,
            sidebar_scrim,
            banner,
            trash_note,
            import_progress,
            scroll_viewport,
            bottom_bar,
            grid_origin,
            grid_width,
            grid,
            preview_height,
            caption_height,
            content_height,
        }
    }

    pub fn cell_rect_in_content(&self, index: usize) -> Rect {
        self.grid.cell(self.grid_width, index).translate(self.grid_origin[0], self.grid_origin[1])
    }

    pub fn cell_rect_in_viewport(&self, index: usize, scroll_offset_y: f32) -> Rect {
        self.cell_rect_in_content(index).translate(0.0, -scroll_offset_y)
    }

    pub fn sidebar_strip(&self) -> Option<Rect> {
        self.sidebar.filter(|_| !self.phone).map(|column| Rect::new(column.x, column.y, column.width, self.top_bar.height))
    }

    pub fn sidebar_body(&self) -> Option<Rect> {
        let column = self.sidebar?;
        let top = self.sidebar_strip().map_or(column.y, |strip| strip.max_y());
        Some(Rect::new(column.x, top, column.width, (column.max_y() - top).max(0.0)))
    }

    pub fn sidebar_settled_body(&self) -> Option<Rect> {
        let body = self.sidebar_body()?;
        let width = self.sidebar_width.max(body.width);
        Some(Rect::new(if self.rtl { body.x } else { body.max_x() - width }, body.y, width, body.height))
    }

    pub fn preview_rect_for_cell(&self, cell: Rect) -> Rect {
        Rect::new(cell.x, cell.y, cell.width, self.preview_height.min(cell.height))
    }

    pub fn caption_rect_for_cell(&self, cell: Rect) -> Rect {
        let area = self.preview_rect_for_cell(cell);
        Rect::new(
            cell.x,
            area.max_y() + gm::CAPTION_GAP,
            cell.width,
            (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
        )
    }

    pub fn drawing_rect_for_cell(&self, cell: Rect, aspect: Option<f32>) -> Rect {
        fit_drawing_rect(self.preview_rect_for_cell(cell), aspect)
    }

    pub fn slot_paper_rect(&self, index: usize, scroll_offset_y: f32, aspect: Option<f32>) -> Rect {
        self.drawing_rect_for_cell(self.cell_rect_in_viewport(index, scroll_offset_y), aspect)
    }

    pub fn locate_slot<K: Copy + Eq + std::hash::Hash, T>(
        &self,
        scroll_y: f32,
        total: usize,
        pinned: &[usize],
        pos: [f32; 2],
        arrangement: &ctk::Arrangement<K>,
    ) -> ctk::GridHit<K, T> {
        let count = arrangement.slots();
        match ctk::locate_visible_slot(self.scroll_viewport, pos, count, |p| {
            let local = [p[0] - self.grid_origin[0], p[1] - (self.grid_origin[1] - scroll_y)];
            if local[1] > self.grid.height(total) {
                return Some(count);
            }
            let visual = self.grid.slot_at(self.grid_width, local, usize::MAX)?;
            if visual >= total {
                return Some(count);
            }
            let movable = GalleryArrangement::movable_slot(pinned, visual)?;
            let rect = self.cell_rect_in_viewport(visual, scroll_y);
            let across = (p[0] - rect.x) / rect.width - 0.5;
            let down = (p[1] - rect.y) / rect.height - 0.5;
            let after = if down.abs() > across.abs() { down > 0.0 } else if self.rtl { across < 0.0 } else { across >= 0.0 };
            Some(arrangement.slot_for_gap(movable + usize::from(after)))
        }, arrangement) {
            ctk::GridHit::Before(target) => ctk::GridHit::RestBefore(target),
            ctk::GridHit::Outside => ctk::GridHit::Outside,
            _ => ctk::GridHit::Keep,
        }
    }
}

pub struct GalleryMountedLayout {
    pub spec: GalleryLayoutSpec,
    pub scroll_scope: ScrollScope,
    pub scrollbar_track: Option<ScrollbarTrack>,
    pub sidebar_scrollbar_track: Option<ScrollbarTrack>,
    pub visible_range: Range<usize>,
    pub prefetch_range: Range<usize>,
    pub item_rects: Vec<(usize, Rect, Rect)>,
    pub bar_parts: Vec<(GalleryPart, Rect)>,
    pub bottom_bar_parts: Vec<(GalleryPart, Rect)>,
    pub sidebar_parts: Vec<(GalleryPart, Rect)>,
    pub rename_rect: Option<Rect>,
}

pub(crate) struct GalleryMount<O> {
    pub owner: O,
    id: MountId,
    pub parts: PartTable<GalleryPart>,
}

impl<O: Copy + Eq + std::hash::Hash> GalleryMount<O> {
    pub fn new(owner: O, id: MountId) -> Self {
        Self { owner, id, parts: PartTable::new() }
    }

    pub fn hit(&mut self, part: GalleryPart) -> LocalHit {
        self.parts.register_hit(self.id, part.key(), part)
    }

    pub fn bind_button(
        &mut self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        part: GalleryPart,
        rect: Rect,
        enabled: bool,
        children: &mut Vec<NodeId>,
        make_node: impl FnOnce() -> Node,
    ) -> Interaction {
        let hit = self.hit(part);
        let node = part.node();
        MountedButton { hit, node, enabled }
            .bind(ctx, self.owner, rect, ButtonParent::Children(children), make_node)
            .with(Interaction::DISABLED, !enabled)
    }
}

pub fn mount_gallery_screen<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &GalleryScreenContent<'_>,
) -> (PartTable<GalleryPart>, GalleryMountedLayout) {
    let tokens = theme.gallery_tokens();
    let spec = GalleryLayoutSpec::compute(content);
    let mut controls = GalleryMount::new(owner, mount);
    let mut root_children = Vec::new();

    ctx.declare(spec.viewport).fill(tokens.background).finish();
    if ctx.interactive {
        ctx.hit_unconditional_cursor(spec.viewport, CursorIcon::Default, controls.hit(GalleryPart::Background));
    }

    let bar_parts = bar::paint_top_bar(
        ctx,
        &mut controls,
        theme,
        &tokens,
        &spec,
        content,
        &mut root_children,
    );

    if let (Some(banner_rect), Some(banner)) = (spec.banner, content.banner.as_ref()) {
        bar::paint_banner(ctx, &mut controls, theme, &tokens, banner_rect, content.safe_area, content.rtl, banner, &mut root_children);
    }

    if let (Some(note_rect), Some(note)) = (spec.trash_note, content.trash_note) {
        bar::paint_trash_note(ctx, &tokens, note_rect, content.safe_area, content.rtl, note);
    }

    if let (Some(progress_rect), Some(progress)) = (spec.import_progress, content.import_progress.as_ref()) {
        bar::paint_import_progress(
            ctx,
            &mut controls,
            theme,
            &tokens,
            progress_rect,
            content.safe_area,
            content.rtl,
            spec.phone_portrait,
            progress,
            &mut root_children,
        );
    }

    let scroll_target_hit = controls.hit(GalleryPart::Background);
    let guard = ctx.begin_scroll(
        content.scroll_transforms,
        ScrollSpec {
            key: content.scroll_key,
            viewport: spec.scroll_viewport,
            content_height: spec.content_height,
            offset_y: content.scroll_offset_y,
            axis: GestureAxis::Vertical,
        },
        |_tx: TransformId, _max: f32| scroll_target_hit,
    );
    let scroll_scope = guard.scope;
    let gather_p = content.arrangement.map_or(0.0, |arrangement| {
        arrangement.drag.gather_progress(ctx, "gallery-reflow", crate::CAPY_METRICS.motion.list().shift)
    });
    let pad = if spec.phone { gm::GRID_PAD_PHONE } else { gm::GRID_PAD_DESKTOP };
    let local_scroll = (scroll_scope.offset_y - pad).max(0.0);
    let visible_range = spec.grid.visible_cells(content.items.len(), local_scroll, spec.scroll_viewport.height);
    let prefetch_range = spec.grid.prefetch_cells(
        content.items.len(),
        local_scroll,
        spec.scroll_viewport.height,
        1.0,
    );

    let mut item_rects = Vec::with_capacity(visible_range.len());
    let mut grid_children = Vec::new();
    let mut rename_rect = None;

    if let Some(note) = content.empty_note {
        empty::paint_empty_note(ctx, &tokens, spec.scroll_viewport, note);
    } else if !content.items.is_empty() {
        let landing = content.arrangement.and_then(|arrangement| arrangement.drag.landing(ctx.now_ns()));
        let mut deferred = None;
        let paint_item = |ctx: &mut PaintCtx<'_, LocalHit, O>, controls: &mut GalleryMount<O>, index: usize, cell: Rect, grid_children: &mut Vec<NodeId>, rename_rect: &mut Option<Rect>| {
            let drop_active = content.drop_target == Some(index);
            match &content.items[index] {
                GalleryItemSpec::Drawing(drawing) => {
                    let rename = content.rename.as_ref().filter(|r| r.index == index);
                    let edited = tile::paint_drawing_tile(
                        ctx,
                        controls,
                        theme,
                        &tokens,
                        &spec,
                        index,
                        cell,
                        drawing,
                        rename,
                        content,
                        drop_active,
                        grid_children,
                    );
                    if let Some(rect) = edited {
                        *rename_rect = Some(rect.translate(0.0, -scroll_scope.offset_y));
                    }
                }
                GalleryItemSpec::Stack(stack) => {
                    let rename = content.rename.as_ref().filter(|r| r.index == index);
                    let edited = stack_tile::paint_stack_tile(
                        ctx,
                        controls,
                        theme,
                        &tokens,
                        &spec,
                        index,
                        cell,
                        stack,
                        rename,
                        content,
                        drop_active,
                        grid_children,
                    );
                    if let Some(rect) = edited {
                        *rename_rect = Some(rect.translate(0.0, -scroll_scope.offset_y));
                    }
                }
                GalleryItemSpec::Importable(file) => {
                    tile::paint_importable_tile(ctx, controls, theme, &tokens, &spec, index, cell, file, content, grid_children);
                }
            }
        };
        for slot in visible_range.clone() {
            let index = content.arrangement.map_or(slot, |arrangement| arrangement.item_at(slot));
            let cell = gallery_cell(ctx, &spec, content, scroll_scope.offset_y, slot, index);
            let viewport_cell = cell.translate(0.0, -scroll_scope.offset_y);
            let viewport_preview = ghost_card_info(&spec, &tokens, viewport_cell, &content.items[index]).0;
            item_rects.push((index, viewport_cell, viewport_preview));
            if content.drag_ghost.as_ref().is_some_and(|ghost| ghost.index == index)
                || content.arrangement.is_some_and(|arrangement| content.items[index].id().is_some_and(|id| arrangement.drag.is_lifted(id)))
            {
                continue;
            }
            if landing.is_some() && content.items[index].id() == landing {
                deferred = Some((index, cell));
                continue;
            }
            paint_item(ctx, &mut controls, index, cell, &mut grid_children, &mut rename_rect);
        }
        if let Some((index, cell)) = deferred {
            paint_item(ctx, &mut controls, index, cell, &mut grid_children, &mut rename_rect);
        }
        if let Some(rename) = content.rename.as_ref()
            && let Some(slot) = (0..content.items.len()).find(|&slot| {
                content.arrangement.map_or(slot, |a| a.item_at(slot)) == rename.index
            })
            && !visible_range.contains(&slot)
            && matches!(content.items[rename.index], GalleryItemSpec::Drawing(_) | GalleryItemSpec::Stack(_))
        {
            let cell = gallery_cell(ctx, &spec, content, scroll_scope.offset_y, slot, rename.index);
            tile::paint_rename_editor(ctx, &mut controls, theme, &tokens, &spec, spec.caption_rect_for_cell(cell), rename, &mut grid_children);
        }
    }

    if spec.sidebar_body().is_some() && spec.sidebar_scrim.is_none() {
        sidebar::touch_edge(ctx, &mut controls, spec.scroll_viewport, pad, content.rtl, scroll_scope.max_scroll_y);
    }
    let scrollbar_hit = controls.hit(GalleryPart::Scrollbar);
    let scrollbar_state = ctx.interaction_for_owned(&owner, &scrollbar_hit, None);
    let scrollbar_track = if let Some(presentation) = content.scrollbar_presentation
        && scroll_scope.max_scroll_y > 0.5
    {
        let track = ctx.end_scroll_with_bar(
            guard,
            spec.scroll_viewport,
            spec.scroll_viewport.max_x(),
            CapyClass,
            scrollbar_state,
            presentation,
            theme,
        );
        if let Some(track) = track {
            ctx.scrollbar_hit(track, scrollbar_hit);
        }
        track
    } else {
        ctx.end_scroll(guard);
        None
    };

    let bottom_bar_parts = if let Some(bottom_bar) = spec.bottom_bar {
        bar::paint_bottom_bar(
            ctx,
            &mut controls,
            theme,
            &tokens,
            bottom_bar,
            content.safe_area,
            content.rtl,
            content,
            &mut root_children,
        )
    } else {
        Vec::new()
    };

    let (sidebar_parts, sidebar_scrollbar_track) = if let (Some(panel), Some(settled)) = (spec.sidebar_body(), spec.sidebar_settled_body()) {
        sidebar::paint_sidebar(
            ctx,
            &mut controls,
            theme,
            &tokens,
            panel,
            settled,
            spec.sidebar_scrim,
            content,
            &mut root_children,
        )
    } else {
        (Vec::new(), None)
    };

    if let Some(ghost) = content.drag_ghost {
        paint_drag_ghost(ctx, theme, &tokens, &spec, content, ghost, scroll_scope.offset_y, gather_p);
    }

    if ctx.declares_a11y() {
        let busy = content.a11y_busy;
        if !grid_children.is_empty() {
            let grid_id = gallery_grid_node_id();
            let grid_label = content.a11y_grid_label.to_owned();
            ctx.a11y_owned(None, grid_id, owner, move || {
                let mut node = container_node(Role::Grid, "gallery-grid", grid_label, ak_rect(spec.scroll_viewport), grid_children);
                if busy { node.set_busy(); }
                node
            });
            root_children.push(grid_id);
        }
        let root_id = gallery_root_node_id();
        let root_label = content.a11y_root_label.to_owned();
        ctx.a11y_owned(
            Some(crate::components::header::ids::DRAWING_WORKSPACE_ROOT_NODE_ID),
            root_id,
            owner,
            move || {
                let mut node = container_node(Role::Region, "gallery-screen", root_label, ak_rect(spec.viewport), root_children);
                if busy { node.set_busy(); }
                node
            },
        );
    }

    ctx.set_base_rect(spec.viewport, false);

    let mounted = GalleryMountedLayout {
        spec,
        scroll_scope,
        scrollbar_track,
        sidebar_scrollbar_track,
        visible_range,
        prefetch_range,
        item_rects,
        bar_parts,
        bottom_bar_parts,
        sidebar_parts,
        rename_rect,
    };
    (controls.parts, mounted)
}

fn gallery_cell<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    spec: &GalleryLayoutSpec,
    content: &GalleryScreenContent<'_>,
    scroll_y: f32,
    slot: usize,
    index: usize,
) -> Rect {
    let target = spec.cell_rect_in_content(slot);
    match (content.arrangement, content.items[index].id()) {
        (Some(arrangement), Some(card_id)) => arrangement.drag.cell(
            ctx, "gallery-reflow", card_id, target, scroll_y, crate::CAPY_METRICS.motion.list().shift,
        ),
        _ => target,
    }
}

pub(crate) fn item_cell_node(
    author_id: String,
    label: &str,
    rect: Rect,
    selected: bool,
    select_mode: bool,
) -> Node {
    let mut node = Node::new(Role::Cell);
    node.set_author_id(author_id);
    node.set_label(label);
    node.set_bounds(ak_rect(rect));
    node.add_action(Action::Focus);
    node.add_action(Action::Click);
    node.set_selected(selected);
    if select_mode {
        node.set_toggled(if selected { accesskit::Toggled::True } else { accesskit::Toggled::False });
    }
    node
}

pub(crate) fn pill_width<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &GalleryTokens, text: &str) -> f32 {
    let measured = ctx.measure_text(text, tokens.badge_style, None).width;
    (measured + gm::PILL_PAD_X * 2.0).ceil()
}

pub(crate) fn paint_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    tokens: &GalleryTokens,
    rect: Rect,
    fill: ctk_scene::Color,
    text_color: ctk_scene::Color,
    label: &str,
) {
    let radius = tokens.pill_radius.min(rect.height * 0.5);
    ctx.declare(rect)
        .radii(Radii::uniform(radius))
        .fill(fill)
        .finish();
    let text_rect = Rect::new(
        rect.x + gm::PILL_PAD_X,
        rect.y + (rect.height - tokens.badge_style.line_height) * 0.5,
        (rect.width - gm::PILL_PAD_X * 2.0).max(0.0),
        tokens.badge_style.line_height,
    );
    ctx.declare(text_rect)
        .text(label, tokens.badge_style, text_color, ctk_scene::TextAlign::Center)
        .max_lines(Some(1))
        .text_truncate(ctk_scene::TextTruncate::Ellipsis)
        .finish();
}

fn ghost_card_info(
    spec: &GalleryLayoutSpec,
    tokens: &GalleryTokens,
    cell: Rect,
    item: &GalleryItemSpec<'_>,
) -> (Rect, ctk_scene::Color, Option<(u64, Option<f32>)>) {
    match item {
        GalleryItemSpec::Drawing(drawing) => (
            spec.drawing_rect_for_cell(cell, drawing.aspect_ratio),
            match drawing.preview_texture {
                Some(_) => tokens.preview_placeholder,
                None => drawing.paper_color.map_or(tokens.preview_paper, ctk_scene::Color),
            },
            drawing.preview_texture.map(|texture| (texture, drawing.aspect_ratio)),
        ),
        GalleryItemSpec::Stack(stack) => (
            stack_tile::stack_layers(spec, cell, stack).cover,
            if stack.cover_texture().is_some() { tokens.preview_placeholder } else { tokens.blank_card_fill },
            stack.cover_texture().map(|texture| (texture, stack.cover_aspect())),
        ),
        GalleryItemSpec::Importable(file) => (
            tile::importable_rect(spec, cell, file),
            if file.preview_texture.is_some() { tokens.preview_placeholder } else { tokens.blank_card_fill },
            file.preview_texture.map(|texture| (texture, file.aspect_ratio)),
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_drag_ghost<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    content: &GalleryScreenContent<'_>,
    ghost: GalleryDragGhostSpec<'_>,
    scroll_y: f32,
    gather_p: f32,
) {
    let Some(item) = content.items.get(ghost.index) else { return };
    let (picture, _, top_picture) = ghost_card_info(spec, tokens, ghost.rect, item);
    let width = picture.width * gm::DRAG_GHOST_SCALE;
    let height = picture.height * gm::DRAG_GHOST_SCALE;
    let rect = Rect::new(picture.x + (picture.width - width) * 0.5, picture.y + (picture.height - height) * 0.5, width, height);
    let radii = Radii::uniform(tokens.card_radius);
    let shadow = ctk::ReorderCatalog::reorder_style(theme, ctx.tone).ghost_shadow;
    let overlay = ctx.begin_overlay();
    ctx.with_opacity(gm::DRAG_GHOST_OPACITY, |ctx| {
        if !ghost.behind.is_empty() {
            let tilts = stack_tile::stack_tilts_for(hash_key(item.id()));
            let slots = stack_tile::stack_behind_cards(rect, tilts, [true, ghost.behind.len() >= 2]);
            let reach = slots
                .iter()
                .flatten()
                .map(|card| ctk_scene::Rotation::degrees(card.degrees).bounds(card.rect))
                .fold(rect, Rect::union);
            let p = gather_p.clamp(0.0, 1.0);
            let paint_behind = |ctx: &mut PaintCtx<'_, LocalHit, O>| {
                for (depth, &index) in ghost.behind.iter().enumerate().rev() {
                    let Some(card_item) = content.items.get(index) else { continue };
                    let origin_cell = content.arrangement.zip(card_item.id()).and_then(|(arrangement, id)| {
                        let origin = arrangement.drag.gather_origin(id);
                        let _ = arrangement.drag.cell(
                            ctx,
                            "gallery-reflow",
                            id,
                            Rect::ZERO,
                            scroll_y,
                            crate::CAPY_METRICS.motion.list().shift,
                        );
                        origin
                    });
                    if depth >= 2 && p >= 1.0 {
                        continue;
                    }
                    let target = slots
                        .get(depth)
                        .copied()
                        .flatten()
                        .unwrap_or(stack_tile::StackCard { rect, degrees: 0.0 });
                    let (origin_pic, fill, pic) = ghost_card_info(spec, tokens, origin_cell.unwrap_or(ghost.rect), card_item);
                    let from_rect = if origin_cell.is_some() { origin_pic } else { rect };
                    let card = stack_tile::StackCard { rect: from_rect.lerp(target.rect, p), degrees: target.degrees * p };
                    stack_tile::paint_card_behind(ctx, tokens, card, fill, pic);
                }
            };
            if p < 1.0 {
                let clip = spec.scroll_viewport.lerp(spec.scroll_viewport.union(reach), p);
                ctx.with_clip(clip, Radii::ZERO, paint_behind);
            } else {
                paint_behind(ctx);
            }
        }
        ctx.declare(rect).radii(radii).fill(tokens.preview_paper).shadow(shadow).finish();
        if let Some((texture, _)) = top_picture {
            ctx.with_clip(rect, radii, |ctx| {
                ctx.declare(rect).image(texture, [0.0, 0.0, 1.0, 1.0], ctk_scene::Color::WHITE).finish();
            });
        }
    });
    ctx.end_overlay(overlay);
}

pub(crate) fn paint_select_check<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    tokens: &GalleryTokens,
    rect: Rect,
    selected: bool,
) {
    let fill = if selected { tokens.check_selected_fill } else { tokens.check_fill };
    let border = if selected { ctk::Border::NONE } else { tokens.check_border };
    super::controls::paint_check_circle(
        ctx,
        rect,
        fill,
        border,
        selected.then_some((tokens.check_selected_icon, rect.width * 0.6)),
    );
}

pub(crate) fn button_node(author_id: impl Into<String>, label: &str, rect: Rect) -> Node {
    labeled_button(author_id, label, rect)
}

pub(crate) fn menu_button_node(author_id: impl Into<String>, label: &str, rect: Rect) -> Node {
    let mut node = labeled_button(author_id, label, rect);
    node.set_has_popup(HasPopup::Menu);
    node
}

pub fn paint_transition_backdrop<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, viewport: [f32; 2]) {
    ctx.declare(Rect::from_size(viewport))
        .fill(theme.palette.surround)
        .finish();
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasHeroBounds {
    pub clip_rect: Rect,
    pub paper_rect: Option<Rect>,
    pub rotated_paper: Option<(Rect, f32)>,
}
impl CanvasHeroBounds {
    pub fn hero_pose(self) -> ctk::HeroPose {
        self.rotated_paper.map_or(ctk::HeroPose::from(self.clip_rect), |(r, d)| ctk::HeroPose::new(r, d))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionHeroImages {
    pub whole: Option<u64>,
    pub canvas_bounds: Option<CanvasHeroBounds>,
    pub progress: f32,
    pub doc_aspect: Option<f32>,
}

pub fn canvas_hero_bounds(
    area: Rect,
    viewport: [f32; 2],
    scale: f32,
    doc: Option<[u32; 2]>,
    camera: Option<&layer_ui::Camera>,
) -> CanvasHeroBounds {
    doc.zip(camera)
        .and_then(|(doc, camera)| camera_hero_bounds(camera, doc, viewport, scale))
        .unwrap_or_else(|| {
            let margin = (1.0 - layer_ui::WORK_AREA_FIT_FRACTION) * 0.5;
            let fallback = Rect::new(
                area.x + area.width * margin,
                area.y + area.height * margin,
                area.width * layer_ui::WORK_AREA_FIT_FRACTION,
                area.height * layer_ui::WORK_AREA_FIT_FRACTION,
            );
            CanvasHeroBounds {
                clip_rect: fallback,
                paper_rect: Some(fallback),
                rotated_paper: None,
            }
        })
}

fn camera_hero_bounds(
    camera: &layer_ui::Camera,
    doc: [u32; 2],
    viewport: [f32; 2],
    scale: f32,
) -> Option<CanvasHeroBounds> {
    if camera.viewport[0] == 0 || camera.viewport[1] == 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let [a, b, c, d, tx, ty] = camera.document_to_surface();
    if ![a, b, c, d, tx, ty].into_iter().all(f32::is_finite) {
        return None;
    }
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1.0e-8 {
        return None;
    }
    let vp = Rect::from_size(viewport);
    let (w, h) = (doc[0] as f32, doc[1] as f32);
    let upright_unflipped = a > 1.0e-4 && d > 1.0e-4 && b.abs() <= 1.0e-3 && c.abs() <= 1.0e-3;
    if upright_unflipped {
        let paper = Rect::new(tx / scale, ty / scale, a * w / scale, d * h / scale);
        let clip_rect = paper.intersect(vp);
        if paper.is_empty() || clip_rect.is_empty() {
            return None;
        }
        return Some(CanvasHeroBounds {
            clip_rect,
            paper_rect: Some(paper),
            rotated_paper: None,
        });
    }
    let corners = [
        [tx / scale, ty / scale],
        [(a * w + tx) / scale, (b * w + ty) / scale],
        [(c * h + tx) / scale, (d * h + ty) / scale],
        [(a * w + c * h + tx) / scale, (b * w + d * h + ty) / scale],
    ];
    let min_x = corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let max_x = corners.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
    let min_y = corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let max_y = corners.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    let bbox = Rect::new(min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0));
    let clip_rect = bbox.intersect(vp);
    if bbox.is_empty() || clip_rect.is_empty() {
        return None;
    }
    let (pw, ph) = (a.hypot(b) * w / scale, c.hypot(d) * h / scale);
    let angle = if det < 0.0 && camera.flipped[0] { (-b).atan2(-a) } else { b.atan2(a) }.to_degrees();
    let rotated_paper = (pw > 0.0 && ph > 0.0 && angle.is_finite())
        .then(|| (Rect::new((corners[0][0] + corners[3][0] - pw) * 0.5, (corners[0][1] + corners[3][1] - ph) * 0.5, pw, ph), angle));
    Some(CanvasHeroBounds {
        clip_rect,
        paper_rect: None,
        rotated_paper,
    })
}

fn zoom_out_whole_rect(paper_start: Rect, clip_start: Rect, current: Rect, progress: f32) -> Rect {
    if paper_start.is_empty() || clip_start.is_empty() || current.is_empty() {
        return current;
    }
    let doc_aspect = paper_start.width / paper_start.height;
    let start_cover = aspect_cover_rect(clip_start, Some(doc_aspect));
    let current_cover = aspect_cover_rect(current, Some(doc_aspect));
    if start_cover.is_empty() || current_cover.is_empty() {
        return current;
    }
    let start_zoom = (paper_start.width / start_cover.width).max(1.0);
    let zoom = start_zoom.powf(1.0 - progress);
    let width = current_cover.width * zoom;
    let height = current_cover.height * zoom;
    let start_slack_x = (paper_start.width - clip_start.width).max(0.0);
    let start_slack_y = (paper_start.height - clip_start.height).max(0.0);
    let anchor_x = if start_slack_x > 1.0e-3 {
        ((clip_start.x - paper_start.x) / start_slack_x).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let anchor_y = if start_slack_y > 1.0e-3 {
        ((clip_start.y - paper_start.y) / start_slack_y).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let slack_x = (width - current.width).max(0.0);
    let slack_y = (height - current.height).max(0.0);
    Rect::new(
        current.x - anchor_x * slack_x,
        current.y - anchor_y * slack_y,
        width,
        height,
    )
}

fn aspect_cover_rect(bounds: Rect, aspect: Option<f32>) -> Rect {
    let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0) else {
        return bounds;
    };
    if bounds.is_empty() {
        return bounds;
    }
    let bounds_aspect = bounds.width / bounds.height;
    let (w, h) = if bounds_aspect > aspect {
        (bounds.width, bounds.width / aspect)
    } else {
        (bounds.height * aspect, bounds.height)
    };
    Rect::new(bounds.x + (bounds.width - w) * 0.5, bounds.y + (bounds.height - h) * 0.5, w, h)
}

fn transition_picture_rect(hero_rect: Rect, images: TransitionHeroImages) -> Rect {
    match images.canvas_bounds.and_then(|bounds| Some((bounds.paper_rect?, bounds.clip_rect))) {
        Some((paper, clip)) => zoom_out_whole_rect(paper, clip, hero_rect, images.progress.clamp(0.0, 1.0)),
        None => aspect_cover_rect(hero_rect, images.doc_aspect),
    }
}

pub fn paint_transition_hero<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    _theme: &CapyTheme,
    pose: impl Into<ctk::HeroPose>,
    radius: f32,
    images: TransitionHeroImages,
    backing: Option<ctk_scene::Color>,
) {
    let pose = pose.into();
    let rect = pose.rect;
    if rect.is_empty() {
        return;
    }
    let radii = Radii::uniform(radius.max(0.0));
    if pose.degrees.abs() > 1.0e-3 {
        for (tex, tint) in [backing.map(|c| (ctk_scene::WHITE_TEXTURE, c)), images.whole.map(|t| (t, ctk_scene::Color::WHITE))].into_iter().flatten() {
            ctx.declare(rect).radii(radii).atlas_rotation(pose.degrees).image(tex, [0.0, 0.0, 1.0, 1.0], tint).finish();
        }
        return;
    }
    if let Some(backing) = backing {
        ctx.declare(rect)
            .radii(radii)
            .fill(backing)
            .finish();
    }
    let picture = transition_picture_rect(rect, images);
    if let Some(whole) = images.whole && !picture.is_empty() {
        ctx.with_clip(rect, radii, |ctx| {
            ctx.declare(picture).image(whole, [0.0, 0.0, 1.0, 1.0], ctk_scene::Color::WHITE).finish();
        });
    }
}
