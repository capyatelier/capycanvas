use std::collections::HashMap;
use std::sync::Arc;

use accesskit::{Action, ActionRequest};
use layer_ui::GalleryKey;
use ctk::text_edit::{
    ImeEvent, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_KP_ENTER, KEYSYM_PAGE_DOWN,
    KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_SPACE, KeyPress,
};
use ctk::widget::ScrollbarTrack;
use ctk::{
    GestureOffers, GridEvent, GridHit, GridStep, Interaction, LocalHit, Pickup, PointerEvent,
    ScrollAreaKey, StableTransformPool, StackDropZone, TextFieldEvent, Update,
    button_pointer_update, grid_nav, hash_key,
};
use ctk_scene::Rect;
use layer_ui::gallery::{
    DrawingKey, FolderId, GalleryAction, GalleryBannerActionKind, GalleryBulkActionKind, GalleryDropTarget,
    GalleryItem, GalleryItemKey, GalleryPathAction, GalleryRef, GalleryRoute, GallerySidebarKind,
    GalleryThumb, GalleryView, RenameTarget, ScreenMode, format_dimensions, stack_within,
};
use layer_ui::{CommandId, FluentArgs, Localizer, MessageId, Platform, UiAction};
use layer_ui_kit::components::breadcrumb::Crumb;
use layer_ui_kit::components::gallery::{
    GalleryArrangement, GalleryBannerSpec, GalleryCardId, GalleryDragGhostSpec, GalleryDrawingSpec,
    GalleryImportProgressSpec, GalleryImportableSpec, GalleryItemSpec, GalleryLayoutSpec, GalleryPart, GalleryRenameSpec,
    GalleryScreenContent, GallerySidebarItemSpec, GalleryStackPicture, GalleryStackSpec, TransitionHeroImages,
    gallery_crumb_id, gallery_sidebar_id, mount_gallery_screen, paint_transition_hero,
};
use layer_ui_kit::components::header::window_control_labels;
use layer_ui_kit::CAPY_METRICS;

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::panel_ctx::PanelRenderOutput;
use crate::panels::AppIntent;
use crate::popup::{AppPopupKey, MenuSource};
use crate::retained::CapyPaintCtx;
use crate::scene::BuildInputs;
use crate::targets::MountedParts;
use crate::textures::gallery_thumb_key;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropHighlight { Sidebar(usize), Card(usize) }

struct GalleryKeyCache {
    gallery: std::sync::Weak<GalleryView>,
    keys: Vec<GalleryCardId>,
    indices: HashMap<GalleryCardId, usize>,
    pinned: Vec<usize>,
}

impl GalleryKeyCache {
    fn matches(&self, gallery: &Arc<GalleryView>) -> bool {
        self.gallery.upgrade().is_some_and(|cached| Arc::ptr_eq(&cached, gallery))
    }

    fn build(gallery: &Arc<GalleryView>) -> Self {
        let mut keys = Vec::with_capacity(gallery.items.len());
        let mut indices = HashMap::with_capacity(gallery.items.len());
        let mut pinned = Vec::new();
        let scope = GalleryCardId::scope(gallery);
        for (index, item) in gallery.items.iter().enumerate() {
            if item.key().is_some()
                && let Some(card_id) = match item {
                    GalleryItem::Drawing(d) => gallery.key_for(&d.id).map(|k| GalleryCardId::for_drawing(scope, k)),
                    GalleryItem::Stack(s) => Some(GalleryCardId::for_stack(scope, &s.path)),
                    GalleryItem::Saving(_) | GalleryItem::Importable(_) => None,
                }
            {
                keys.push(card_id);
                indices.insert(card_id, index);
            } else {
                pinned.push(index);
            }
        }
        Self { gallery: Arc::downgrade(gallery), keys, indices, pinned }
    }
}

pub(crate) struct GalleryScreenComponent {
    scroll_transforms: StableTransformPool<ScrollAreaKey>,
    drag: ctk::GridDrag<GalleryCardId>,
    drag_select_mode: bool,
    key_cache: Option<GalleryKeyCache>,
    last_sync_ack: u64,
    layout: Option<(GalleryLayoutSpec, f32)>,
    drop_target: Option<usize>,
    sidebar_drop_target: Option<usize>,
    item_rects: Vec<(GalleryCardId, Rect, Rect)>,
    bar_parts: Vec<(GalleryPart, Rect)>,
    bottom_bar_parts: Vec<(GalleryPart, Rect)>,
    sidebar_parts: Vec<(GalleryPart, Rect)>,
    mount: Option<ctk::MountId>,
    scrollbar_track: Option<ScrollbarTrack>,
    sidebar_scrollbar_track: Option<ScrollbarTrack>,
    grid_cols: usize,
    viewport_rows: usize,
    pub(crate) output: PanelRenderOutput,
}

impl Default for GalleryScreenComponent {
    fn default() -> Self {
        Self {
            scroll_transforms: StableTransformPool::new(),
            drag: ctk::GridDrag::new(),
            drag_select_mode: false,
            key_cache: None,
            last_sync_ack: 0,
            layout: None,
            drop_target: None,
            sidebar_drop_target: None,
            item_rects: Vec::new(),
            bar_parts: Vec::new(),
            bottom_bar_parts: Vec::new(),
            sidebar_parts: Vec::new(),
            mount: None,
            scrollbar_track: None,
            sidebar_scrollbar_track: None,
            grid_cols: 2,
            viewport_rows: 1,
            output: PanelRenderOutput::default(),
        }
    }
}

fn tile_pickup(gallery: &GalleryView, part: GalleryPart) -> Option<Pickup> {
    let GalleryPart::Item(card_id) = part else { return None };
    let index = card_id.find_actionable(gallery)?;
    let moves = !matches!(gallery.route, GalleryRoute::Trash) && gallery.items.get(index).and_then(GalleryItem::key).is_some();
    moves.then_some(if gallery.select_mode { Pickup::Immediate } else { Pickup::Hold })
}

pub(crate) fn lifts_on_drag(gallery: Option<&GalleryView>, part: GalleryPart) -> bool {
    gallery.and_then(|gallery| tile_pickup(gallery, part)) == Some(Pickup::Immediate)
}

pub(crate) fn gesture_offers(
    gallery: Option<&GalleryView>,
    part: GalleryPart,
    source: ctk::PointerSource,
    rename_open: bool,
    rename_focused: bool,
) -> ctk::LeafOffers {
    if let Some(pickup) = gallery.and_then(|gallery| tile_pickup(gallery, part)) {
        return pickup.offers().into();
    }
    match part {
        GalleryPart::Item(_) | GalleryPart::ItemTitle(_) => (GestureOffers::TAP | GestureOffers::HOLD).into(),
        GalleryPart::SidebarDivider => ctk::LeafOffers {
            gestures: GestureOffers::drag_control(source, layer_ui_kit::drag_roles::swipe_handle(ctk::GestureAxis::Horizontal)),
            ..ctk::LeafOffers::NONE
        },
        GalleryPart::Background => GestureOffers::TAP.into(),
        GalleryPart::SidebarPanel | GalleryPart::Scrollbar | GalleryPart::SidebarScrollbar => ctk::LeafOffers::NONE,
        GalleryPart::DragRegion => ctk::LeafOffers::tap(ctk::TapBinding::TITLE),
        GalleryPart::RenameField => ctk::LeafOffers {
            gestures: if rename_focused {
                layer_ui_kit::drag_roles::text_selection(source)
            } else {
                Some(GestureOffers::TAP_YIELDING_DRAGS)
            },
            tap: rename_open.then_some(ctk::TapBinding::TEXT),
            drag_keeps: None,
        },
        _ => GestureOffers::TAP_YIELDING_DRAGS.into(),
    }
}

fn handle_sidebar_resize(
    ctx: &mut CapyEventCtx<'_>,
    part: Option<GalleryPart>,
    event: &PointerEvent,
) -> Option<Update<AppIntent>> {
    let rtl = ctx.state().window_chrome.chrome().rtl;
    let state = ctx.state_mut();
    let edge = layer_ui_kit::components::gallery::sidebar_edge(state.gallery_sidebar_width, rtl, event.viewport[0]);
    ctk::Splitter::track(
        &mut state.gallery_sidebar_resize, || (part == Some(GalleryPart::SidebarDivider)).then_some(edge), event,
        || state.shell.next_action_seq(), |width| AppIntent::from(UiAction::GallerySidebarWidth { width }),
    )
}

pub(crate) type SidebarExpansion = HashMap<(Option<FolderId>, String), bool>;

fn sidebar_key(kind: &GallerySidebarKind) -> Option<(Option<FolderId>, String)> {
    match kind {
        GallerySidebarKind::Location { folder, .. } => Some((folder.clone(), String::new())),
        GallerySidebarKind::Folder { folder, name } => Some((folder.clone(), name.clone())),
        GallerySidebarKind::AddFolder | GallerySidebarKind::Trash => None,
    }
}

pub(crate) fn sidebar_disclosures(gallery: &GalleryView, expanded: &SidebarExpansion) -> Vec<Option<bool>> {
    let shown = match &gallery.route {
        GalleryRoute::Stack { name } => Some(name.as_str()),
        GalleryRoute::Root | GalleryRoute::Trash => None,
    };
    gallery
        .sidebar
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let has_children = gallery.sidebar.get(index + 1).is_some_and(|next| next.depth > entry.depth);
            let key = sidebar_key(&entry.kind).filter(|_| has_children)?;
            let holds_shown = key.0 == gallery.active_location
                && (key.1.is_empty() || shown.is_some_and(|shown| stack_within(shown, &key.1)));
            Some(expanded.get(&key).copied().unwrap_or(holds_shown))
        })
        .collect()
}

pub(crate) fn holds_from_mouse(gallery: &GalleryView, part: GalleryPart) -> bool {
    hold_selects(gallery, part).is_some()
}

fn hold_selects(gallery: &GalleryView, part: GalleryPart) -> Option<GalleryItemKey> {
    let (GalleryPart::Item(card_id) | GalleryPart::ItemTitle(card_id)) = part else { return None };
    if gallery.select_mode {
        return None;
    }
    let index = card_id.find_actionable(gallery)?;
    match gallery.items.get(index)? {
        GalleryItem::Drawing(d) => Some(GalleryItemKey::Drawing { target: d.id.clone() }),
        GalleryItem::Stack(s) => Some(GalleryItemKey::Folder { name: s.path.clone() }),
        GalleryItem::Saving(_) | GalleryItem::Importable(_) => None,
    }
}

pub(crate) fn holds_for_context(gallery: Option<&GalleryView>, part: GalleryPart) -> bool {
    let tile = matches!(part, GalleryPart::Item(_) | GalleryPart::ItemTitle(_));
    if tile {
        return gallery.is_some_and(|gallery| hold_selects(gallery, part).is_none());
    }
    matches!(
        part,
        GalleryPart::NewDrawing
            | GalleryPart::Capy
            | GalleryPart::SidebarEntry(_)
            | GalleryPart::SidebarTrash
            | GalleryPart::Background
    )
}

pub(crate) fn build_transition_backdrop(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let ctx = inputs.current_frame();
    let f = ctx.frame();
    if f.transition_backdrop_fill {
        layer_ui_kit::components::gallery::paint_transition_backdrop(out, &f.theme, f.viewport);
    }
    if let Some(mount) = out.mount_id(&ComponentKey::TransitionBackdrop) {
        out.hit_unconditional(Rect::from_size(f.viewport), LocalHit::probe(mount, 0));
    }
}

pub(crate) fn hero_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().hero_frame.is_some()
}

fn hero_images(flight: Option<ActiveGalleryFlight>, progress: f32, doc_aspect: Option<f32>) -> TransitionHeroImages {
    TransitionHeroImages {
        whole: flight.and_then(|fl| fl.whole),
        canvas_bounds: flight.map(|fl| fl.canvas_bounds),
        progress,
        doc_aspect,
    }
}

pub(crate) fn build_transition_hero(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let ctx = inputs.current_frame();
    let f = ctx.frame();
    let Some((pose, radius)) = f.hero_frame else { return };
    let images = hero_images(ctx.state().gallery_flight, f.hero_progress, f.hero_doc_aspect);
    out.with_effect(f.hero_effect, |out| {
        paint_transition_hero(out, &f.theme, pose, radius, images, f.hero_backing);
    });
}

pub(crate) fn glass_still(state: &mut HostState, theme: &layer_ui_kit::CapyTheme, viewport: [f32; 2], scale: f32, doc_aspect: Option<f32>, backing: Option<ctk_scene::Color>) -> Option<Arc<ctk_scene::GlassStill>> {
    let flight = state.gallery_flight?;
    let canvas = flight.canvas_bounds;
    let paper = canvas.paper_rect.unwrap_or(canvas.clip_rect);
    let images = hero_images(Some(flight), 0.0, doc_aspect);
    let key = hash_key((
        viewport.map(f32::to_bits), scale.to_bits(), theme.colors_fingerprint(), ctk::rect_bits(canvas.clip_rect), ctk::rect_bits(paper),
        canvas.rotated_paper.map(|(r, a)| (ctk::rect_bits(r), a.to_bits())),
        images.whole,
        doc_aspect.map(f32::to_bits), backing.map(|color| color.0.map(f32::to_bits)),
    ));
    if state.glass_still.as_ref().is_none_or(|(drawn, _)| *drawn != key) {
        let scene = ctk::SceneAssembly::standalone(viewport, scale, state.popups.corner_curve(), |out| {
            layer_ui_kit::components::gallery::paint_transition_backdrop(out, theme, viewport);
            paint_transition_hero(out, theme, canvas.hero_pose(), 0.0, images, backing);
        });
        state.glass_still = Some((key, Arc::new(ctk_scene::GlassStill { scene, paper })));
    }
    state.glass_still.as_ref().map(|(_, still)| Arc::clone(still))
}

pub(crate) fn sync_rename(state: &mut HostState, gallery: &GalleryView, scale: f32) -> Option<accesskit::NodeId> {
    match gallery.rename.as_ref() {
        Some(draft) => {
            state.gallery_rename.set_scale(scale);
            if state.gallery_rename_id != Some(draft.id)
                || state.gallery_rename_target.as_ref() != Some(&draft.target)
                || !state.gallery_rename.is_open()
            {
                state.gallery_rename_id = Some(draft.id);
                state.gallery_rename_target = Some(draft.target.clone());
                let node = GalleryPart::RenameField.node();
                state.gallery_rename.set_node(node);
                state.gallery_rename.open(&draft.text, CAPY_METRICS.typography.label.size, scale);
                return Some(node);
            }
            state.gallery_rename.node()
        }
        None => {
            if state.gallery_rename.is_open() {
                state.gallery_rename.close();
            }
            state.gallery_rename_id = None;
            state.gallery_rename_target = None;
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActiveGalleryFlight {
    pub(crate) serial: Option<u64>, pub(crate) dispatch_seq: Option<u64>,
    pub(crate) direction: layer_ui::gallery::GalleryFlightDirection, pub(crate) phase: layer_ui::gallery::GalleryFlightPhase,
    pub(crate) target: layer_ui::gallery::GalleryFlightTarget, pub(crate) settled: bool,
    pub(crate) whole: Option<u64>, pub(crate) capture_pending: bool, pub(crate) clean_fallback: bool, pub(crate) reduced: bool,
    pub(crate) canvas_size: Option<[u32; 2]>, pub(crate) paper_color: Option<[f32; 4]>,
    pub(crate) canvas_bounds: layer_ui_kit::components::gallery::CanvasHeroBounds,
    pub(crate) doc_aspect: Option<f32>, pub(crate) retain_gen: u64,
}

impl ActiveGalleryFlight {
    pub(crate) const fn new(
        direction: layer_ui::gallery::GalleryFlightDirection,
        phase: layer_ui::gallery::GalleryFlightPhase,
        target: layer_ui::gallery::GalleryFlightTarget,
        canvas_bounds: layer_ui_kit::components::gallery::CanvasHeroBounds,
    ) -> Self {
        Self {
            serial: None, dispatch_seq: None, direction, phase, target, settled: false, whole: None,
            capture_pending: false, clean_fallback: false, reduced: false, canvas_size: None, paper_color: None, canvas_bounds, doc_aspect: None, retain_gen: 0,
        }
    }

    pub(crate) const fn key(&self) -> Option<DrawingKey> { self.target.key() }
    pub(crate) const fn as_visual(self) -> crate::scene::FlightVisual {
        crate::scene::FlightVisual { direction: self.direction, serial: self.serial, dispatch_seq: self.dispatch_seq, phase: self.phase, target: self.target, settled: self.settled }
    }

    pub(crate) fn retain_gen_for(whole: bool, pinned: bool, texture_gen: u64) -> u64 {
        if whole && !pinned { texture_gen } else { 0 }
    }
}

fn tile_picture(state: &HostState, gallery: &GalleryView, id: &GalleryRef, stamp: (u64, u64), size: Option<[u32; 2]>, track: bool) -> (Option<u64>, Option<[u32; 2]>, Option<GalleryThumb>) {
    let thumb = (!id.is_pending()).then(|| {
        let tk = gallery_thumb_key(id);
        let entry = if track { state.gallery_thumbs.get(&tk) } else { state.gallery_thumbs.peek(&tk) };
        entry.filter(|(s, ..)| *s == hash_key(stamp))
    }).flatten();
    let key = gallery.key_for(id);
    let (live, borrowed, thumb_tex) = (key.and_then(|k| gallery.live_texture(k)), key.and_then(|k| gallery.borrowed_whole(k)), thumb.map(|(_, tex, _)| *tex));
    let pinned = (live.is_none() && (thumb_tex.is_some() || borrowed.is_none()) && !id.is_pending()).then(|| GalleryThumb { id: id.clone(), modified_ms: stamp.0, bytes: stamp.1 });
    (live.or(thumb_tex).or(borrowed), size.or_else(|| thumb.map(|(_, _, sz)| *sz)), pinned)
}

fn picture(state: &HostState, gallery: &GalleryView, id: &GalleryRef, stamp: (u64, u64), size: Option<[u32; 2]>) -> GalleryStackPicture {
    let (texture, sz, _) = tile_picture(state, gallery, id, stamp, size, true);
    GalleryStackPicture { texture, aspect: sz.and_then(aspect_of) }
}

pub(crate) fn item_picture(state: &HostState, gallery: &GalleryView, key: DrawingKey, track: bool) -> (Option<u64>, Option<[u32; 2]>, Option<GalleryThumb>) {
    gallery.items.iter().find_map(|item| {
        let (id, size) = item.picture()?;
        (gallery.key_for(id) == Some(key)).then(|| {
            let bytes = match item { GalleryItem::Drawing(d) => d.bytes, GalleryItem::Importable(f) => f.bytes, _ => 0 };
            tile_picture(state, gallery, id, (item.modified_ms(), bytes), size, track)
        })
    }).unwrap_or_else(|| (gallery.live_texture(key).or_else(|| gallery.borrowed_whole(key)), None, None))
}

pub(crate) fn begin_open(state: &mut HostState, target: &GalleryRef, dispatch_seq: u64, now_ns: u64, press_scale: f32) {
    let Some(snap) = state.snapshot.clone().filter(|snap| snap.gallery.screen == ScreenMode::Gallery || state.screen_switch.target() == ctk::ScreenTarget::Secondary) else { return };
    let Some(item) = snap.gallery.items.iter().find(|item| item.picture().is_some_and(|(id, _)| id == target)) else { return };
    let Some(key) = snap.gallery.key_for(target) else { return };
    let (pic_tex, canvas_size, pic_thumb) = item_picture(state, &snap.gallery, key, false);
    let reversing = state.screen_switch.has_layout_motion() && state.gallery_flight.is_some_and(|p| !p.settled && p.direction == layer_ui::gallery::GalleryFlightDirection::Close && p.key() == Some(key));
    let (whole, retain_gen, pinned_thumb) = if reversing && let Some(prev) = state.gallery_flight {
        (prev.whole, prev.retain_gen, state.gallery_flight_thumb.clone())
    } else {
        (pic_tex, ActiveGalleryFlight::retain_gen_for(pic_tex.is_some(), pic_thumb.is_some(), snap.gallery.texture_gen), pic_thumb)
    };
    let doc_aspect = canvas_size.filter(|&[w, h]| w > 0 && h > 0).map(|[w, h]| w as f32 / h as f32);
    let placeholder = layer_ui_kit::components::gallery::CanvasHeroBounds { clip_rect: Rect::from_size(state.last_viewport), paper_rect: None, rotated_paper: None };
    state.retire_gallery_flight_serial();
    state.gallery_flight_thumb = pinned_thumb;
    state.gallery_flight = Some(ActiveGalleryFlight {
        dispatch_seq: Some(dispatch_seq), whole, canvas_size, doc_aspect, retain_gen,
        ..ActiveGalleryFlight::new(layer_ui::gallery::GalleryFlightDirection::Open, layer_ui::gallery::GalleryFlightPhase::Pending, layer_ui::gallery::GalleryFlightTarget::Card(key), placeholder)
    });
    let fallback = state.layout.resolved.is_none().then(|| snap.layout_input.resolve(state.last_viewport));
    let resolved = state.layout.resolved.as_deref().or(fallback.as_ref());
    let current = matches!(item, GalleryItem::Drawing(d) if d.open_tab.is_some()) && snap.gallery.active_key() == Some(key);
    let bounds = crate::scene::gallery_canvas_bounds(state, Some(&snap), resolved, state.last_viewport, state.last_scale, (!current).then_some(key));
    if let Some(flight) = state.gallery_flight.as_mut() { flight.canvas_bounds = bounds; }
    let tile_rect = crate::scene::gallery_tile_paper_rect(state, Some(&snap), resolved, state.last_viewport, key.get(), false, true)
        .map(|r| r.scale_about_center(press_scale));
    let reduced = state.reduced_motion_override.unwrap_or(snap.settings.reduced_motion);
    let chrome_ready = crate::host::HostState::glass_prepared(&snap);
    state.screen_switch.begin_open(Some((key.get(), tile_rect)), bounds.hero_pose(), reduced, chrome_ready, now_ns, CAPY_METRICS.motion.shared_element());
    state.screen_switch_turns = snap.applied_quarter_turns;
    state.pending_full_redraw = true;
}

fn item_a11y_label(item: &GalleryItem, detail: &str, loc: &Localizer) -> String {
    match item {
        GalleryItem::Drawing(drawing) => {
            let mut parts = vec![drawing.name.clone()];
            if !detail.is_empty() {
                parts.push(detail.to_owned());
            }
            if drawing.open_tab.is_some() {
                parts.push(loc.text(MessageId::GALLERY_BADGE_OPEN).to_string());
            }
            if drawing.on_this_device {
                parts.push(loc.text(MessageId::GALLERY_BADGE_ON_DEVICE).to_string());
            }
            parts.join(", ")
        }
        GalleryItem::Saving(saving) => saving.name.clone(),
        GalleryItem::Stack(stack) => {
            if detail.is_empty() {
                stack.name.clone()
            } else {
                format!("{}, {detail}", stack.name)
            }
        }
        GalleryItem::Importable(_) => layer_ui::gallery::gallery_item_a11y_label(item, loc),
    }
}

fn rename_index_for(gallery: &GalleryView) -> Option<usize> {
    let draft = gallery.rename.as_ref()?;
    gallery.items.iter().position(|item| match (&draft.target, item) {
        (RenameTarget::Drawing(target), GalleryItem::Drawing(d)) => &d.id == target,
        (RenameTarget::Stack { name, .. }, GalleryItem::Stack(s)) => &s.path == name,
        _ => false,
    })
}

fn find_drawing_ref(gallery: &GalleryView, index: usize) -> Option<&GalleryRef> {
    match gallery.items.get(index)? {
        GalleryItem::Drawing(d) => Some(&d.id),
        GalleryItem::Saving(_) | GalleryItem::Stack(_) | GalleryItem::Importable(_) => None,
    }
}

fn aspect_of([width, height]: [u32; 2]) -> Option<f32> {
    if width > 0 && height > 0 { Some(width as f32 / height as f32) } else { None }
}

pub(crate) fn gallery_safe_area(
    viewport: [f32; 2],
    chrome: ctk::WindowChromeState,
    resolved: Option<&layer_ui::ResolvedLayout>,
    snap: &layer_ui::UiSnapshot,
) -> ctk::EdgeInsets {
    let mut safe_area = chrome.insets.header_clearance();
    if resolved.is_some_and(|r| r.phone.is_some())
        && snap.layout.phone.native_phone_bars()
    {
        let landscape = viewport[0] > viewport[1];
        let mut live_phone = snap.layout.phone.clone();
        live_phone.apply_window_insets(crate::phone::window_insets_from(chrome), viewport);
        safe_area.top = live_phone
            .top_safe_inset(landscape)
            .max(chrome.insets.titlebar_controls.top);
    }
    safe_area
}

fn desktop_gallery(platform: Platform, phone: bool) -> bool {
    !platform.touch_primary() && !phone
}

fn action_update(action: GalleryAction) -> Update<AppIntent> {
    Update::intent(AppIntent::from(UiAction::Gallery { action })).with_rebuild()
}

impl GalleryScreenComponent {
    #[cfg(test)]
    pub(crate) fn key_cache_state(&self) -> Option<(usize, usize)> {
        self.key_cache.as_ref().map(|cache| (cache.keys.as_ptr() as usize, cache.keys.len()))
    }
    #[cfg(test)]
    pub(crate) fn item_rects_len(&self) -> usize { self.item_rects.len() }

    pub(crate) fn is_dragging(&self) -> bool { self.drag.ghost().is_some() }

    fn ensure_key_cache(&mut self, gallery: &Arc<GalleryView>) -> (&GalleryKeyCache, bool) {
        let fresh = !self.key_cache.as_ref().is_some_and(|cache| cache.matches(gallery));
        if fresh {
            self.key_cache = Some(GalleryKeyCache::build(gallery));
        }
        (self.key_cache.as_ref().unwrap(), fresh)
    }

    fn sync_drag_state(&mut self, gallery: &Arc<GalleryView>, ack: u64, now_ns: u64) {
        if self.drag.is_idle() {
            if self.key_cache.as_ref().is_some_and(|cache| !cache.matches(gallery)) {
                self.key_cache = None;
            }
            return;
        }
        if self.drag.ghost().is_some() && self.drag_select_mode && !gallery.select_mode {
            self.drag.cancel(now_ns);
            (self.drop_target, self.sidebar_drop_target, self.drag_select_mode) = (None, None, false);
            return;
        }
        let fresh = !self.key_cache.as_ref().is_some_and(|cache| cache.matches(gallery));
        if fresh {
            self.key_cache = Some(GalleryKeyCache::build(gallery));
        }
        if !fresh && ack == self.last_sync_ack && !self.drag.awaiting_rest() {
            return;
        }
        self.last_sync_ack = ack;
        let prev_ghost = self.drag.ghost();
        let changed = self.drag.sync(&self.key_cache.as_ref().unwrap().keys, ack, Some(now_ns));
        if prev_ghost.is_some() && self.drag.ghost().is_none() {
            (self.drop_target, self.sidebar_drop_target, self.drag_select_mode) = (None, None, false);
        } else if changed {
            self.item_rects.clear();
        }
    }

    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let ctx = inputs.current_frame();
        let f = ctx.frame();
        let Some(snap) = f.snapshot else { return };
        let Some(mount) = out.mount_id(&ComponentKey::Gallery) else { return };
        let state = ctx.state();
        let gallery = &snap.gallery;
        let loc = &snap.settings.localization;
        let phone = f.resolved.is_some_and(|r| r.phone.is_some());
        let rtl = f.chrome.rtl;
        self.sync_drag_state(&snap.gallery, snap.acked_action_seq, f.now_ns);

        let item_strings: Vec<(String, String)> = gallery
            .items
            .iter()
            .map(|item| {
                let detail = match item {
                    GalleryItem::Drawing(d) if d.importing => {
                        loc.text(MessageId::GALLERY_IMPORT_TILE_PENDING).to_string()
                    }
                    GalleryItem::Drawing(d) => d.canvas_size.map(format_dimensions).unwrap_or_default(),
                    GalleryItem::Saving(s) => s.canvas_size.map(format_dimensions).unwrap_or_default(),
                    GalleryItem::Stack(s) => gallery.files.folder_count(s, loc),
                    GalleryItem::Importable(file) => file.badge(),
                };
                let a11y = item_a11y_label(item, &detail, loc);
                (detail, a11y)
            })
            .collect();

        let scope = GalleryCardId::scope(gallery);
        let items: Vec<GalleryItemSpec<'_>> = gallery
            .items
            .iter()
            .zip(item_strings.iter())
            .map(|(item, (detail, a11y))| match item {
                GalleryItem::Drawing(d) => {
                    let key = gallery.key_for(&d.id);
                    GalleryItemSpec::Drawing(GalleryDrawingSpec {
                        id: key.map(|k| GalleryCardId::for_drawing(scope, k)),
                        title: &d.name,
                        detail,
                        a11y_label: a11y,
                        preview_texture: picture(state, gallery, &d.id, (d.modified_ms, d.bytes), d.canvas_size).texture,
                        paper_color: key.and_then(|k| gallery.paper_color(k)),
                        aspect_ratio: d.canvas_size.and_then(aspect_of),
                        open: d.open_tab.is_some(),
                        in_fallback: d.on_this_device,
                        cloud: d.cloud,
                        selected: gallery.selected.contains(&d.id),
                        has_import_notes: d.has_import_notes,
                        importing: d.importing,
                    })
                }
                GalleryItem::Saving(s) => GalleryItemSpec::Saving(GalleryDrawingSpec {
                    id: Some(GalleryCardId::for_drawing(scope, s.key)), title: &s.name, detail, a11y_label: "", preview_texture: gallery.borrowed_whole(s.key),
                    paper_color: gallery.paper_color(s.key), aspect_ratio: s.canvas_size.and_then(aspect_of),
                    open: false, in_fallback: s.on_this_device, cloud: layer_ui::gallery::CloudState::Local, selected: false, has_import_notes: false, importing: false,
                }),
                GalleryItem::Stack(s) => {
                    GalleryItemSpec::Stack(GalleryStackSpec {
                        id: GalleryCardId::for_stack(scope, &s.path),
                        title: &s.name,
                        detail,
                        a11y_label: a11y,
                        path: &s.path,
                        cover: s.cover.as_ref().map(|t| picture(state, gallery, &t.id, (t.modified_ms, t.bytes), s.cover_size)),
                        behind: std::array::from_fn(|depth| {
                            s.behind.get(depth).map(|(t, size)| picture(state, gallery, &t.id, (t.modified_ms, t.bytes), *size))
                        }),
                        has_open: s.has_open_tab,
                        in_fallback: s.has_on_this_device,
                        selected: gallery.selected_folders.contains(&s.path),
                    })
                }
                GalleryItem::Importable(file) => {
                    let preview = picture(state, gallery, &file.id, (file.modified_ms, file.bytes), file.preview_size);
                    GalleryItemSpec::Importable(GalleryImportableSpec {
                        id: gallery.key_for(&file.id).map(|k| GalleryCardId::for_drawing(scope, k)),
                        title: file.file_name(),
                        badge: detail,
                        a11y_label: a11y,
                        icon: if file.layered() { "layer-layers-symbolic" } else { "layer-image-symbolic" },
                        preview_texture: preview.texture,
                        aspect_ratio: preview.aspect,
                    })
                }
            })
            .collect();

        let is_trash = matches!(gallery.route, GalleryRoute::Trash);
        let new_label = loc.text(MessageId::GALLERY_NEW_DRAWING);
        let import_label = loc.text(MessageId::GALLERY_IMPORT);
        let select_label = loc.text(MessageId::GALLERY_SELECT);
        let files_label = gallery.files.label(loc);
        let done_label = loc.text(MessageId::GALLERY_SELECT_DONE);
        let select_all_label = loc.text(MessageId::GALLERY_SELECT_ALL);
        let duplicate_label = loc.text(MessageId::GALLERY_ACTION_DUPLICATE);
        let stack_label = loc.text(MessageId::GALLERY_BULK_STACK);
        let delete_label = loc.text(if is_trash {
            MessageId::GALLERY_ACTION_DELETE_PERMANENTLY
        } else {
            MessageId::GALLERY_ACTION_DELETE
        });
        let empty_trash_label = loc.text(MessageId::GALLERY_ACTION_EMPTY_DELETED);
        let dismiss_label = loc.text(MessageId::COMMON_CLOSE);
        let rename_label = loc.text(MessageId::GALLERY_ACTION_RENAME);
        let open_badge = loc.text(MessageId::GALLERY_BADGE_OPEN);
        let device_badge = loc.text(MessageId::GALLERY_BADGE_ON_DEVICE);
        let cloud_badge = loc.text(MessageId::GALLERY_BADGE_CLOUD);
        let downloading_badge = loc.text(MessageId::GALLERY_BADGE_DOWNLOADING);
        let import_notes_badge = loc.text(MessageId::DOCUMENTS_IMPORT_REPORT_NOTES_LABEL);
        let no_drawings_label = loc.text(MessageId::GALLERY_NO_DRAWINGS);
        let wc_labels = window_control_labels(loc);
        let back_label = loc.text(MessageId::COMMON_BACK);
        let more_label = loc.text(MessageId::COMMON_MORE);
        let new_drawing_label = loc.text(MessageId::GALLERY_EMPTY_NEW);
        let desktop = desktop_gallery(snap.settings.platform, phone);
        let path: Vec<Crumb<'_>> = gallery
            .path
            .iter()
            .enumerate()
            .map(|(index, segment)| Crumb {
                id: gallery_crumb_id(gallery, index),
                label: &segment.label,
                link: segment.link.is_some(),
                actionable: gallery.path_action(index, desktop).is_some(),
            })
            .collect();

        let selection_count_label = gallery.select_mode.then(|| {
            let mut args = FluentArgs::new();
            args.set("count", gallery.selected_count);
            loc.format(MessageId::GALLERY_SELECTED_COUNT, &args)
        });
        let bulk_label = |kind| gallery.bulk_actions.iter().find(|a| a.kind == kind).map(|a| a.label.as_str());
        let share_label = gallery.bulk_actions.iter().any(|a| a.kind == GalleryBulkActionKind::Share)
            .then(|| loc.text(if gallery.capabilities.share_files { MessageId::GALLERY_BULK_SHARE } else { MessageId::GALLERY_BULK_EXPORT }));
        let (can_share_selection, can_duplicate_selection, can_stack_selection, can_move_selection) = (
            gallery.bulk_enabled(GalleryBulkActionKind::Share), gallery.bulk_enabled(GalleryBulkActionKind::Duplicate),
            gallery.bulk_enabled(GalleryBulkActionKind::Stack), gallery.bulk_enabled(GalleryBulkActionKind::MoveToPrimary),
        );
        let move_to_primary_label = bulk_label(GalleryBulkActionKind::MoveToPrimary);
        let ungroup_label = bulk_label(GalleryBulkActionKind::Ungroup);

        let banner = gallery.banner.as_ref().map(|b| {
            let dismissible = b.actions.iter().any(|a| a.kind == GalleryBannerActionKind::Dismiss);
            let mut non_dismiss = b.actions.iter().filter(|a| a.kind != GalleryBannerActionKind::Dismiss);
            let primary_label = non_dismiss.next().map(|a| a.label.as_str());
            let secondary_label = non_dismiss.next().map(|a| a.label.as_str());
            GalleryBannerSpec {
                message: &b.text,
                warning: !dismissible,
                primary_label,
                secondary_label,
                dismissible,
                dismiss_label: dismiss_label.as_ref(),
            }
        });

        let rename = rename_index_for(gallery).and_then(|index| {
            let draft = gallery.rename.as_ref()?;
            state.gallery_rename.is_open().then_some(GalleryRenameSpec {
                index,
                field: &state.gallery_rename,
                error: draft.error.as_deref(),
                label: rename_label.as_ref(),
            })
        });

        let mut ghost_behind = Vec::new();
        let (drag_ghost, arrangement) = if self.drag.is_idle() {
            (
                None,
                Some(GalleryArrangement { indices: None, keys: &[], pinned: &[], drag: &self.drag }),
            )
        } else {
            let cache = self.key_cache.as_ref().unwrap();
            let ghost = self.drag.ghost().and_then(|(card_id, rect)| {
                let index = *cache.indices.get(&card_id)?;
                let origins = self.drag.gather_origins();
                let need = 2usize.saturating_sub(origins.len());
                let filler = self.drag.moving().iter().copied()
                    .filter(|&k| k != card_id && self.drag.gather_origin(k).is_none())
                    .take(need);
                ghost_behind.extend(
                    origins.iter().map(|&(k, _)| k).chain(filler)
                        .filter_map(|k| cache.indices.get(&k).copied()),
                );
                Some(GalleryDragGhostSpec { index, rect, behind: &ghost_behind })
            });
            (
                ghost,
                Some(GalleryArrangement {
                    indices: Some(&cache.indices),
                    keys: &cache.keys,
                    pinned: &cache.pinned,
                    drag: &self.drag,
                }),
            )
        };

        let reconnect_sidebar_label = loc.text(MessageId::GALLERY_SIDEBAR_RECONNECT);
        let disclosures = sidebar_disclosures(gallery, &state.gallery_sidebar_expanded);
        let sidebar_items: Vec<GallerySidebarItemSpec<'_>> = gallery
            .sidebar
            .iter()
            .zip(&disclosures)
            .map(|(entry, expanded)| GallerySidebarItemSpec {
                id: gallery_sidebar_id(&entry.kind),
                label: &entry.label,
                subtitle: entry.subtitle.as_deref(),
                count: entry.count,
                active: entry.active,
                unavailable: entry.unavailable,
                depth: entry.depth,
                expanded: *expanded,
                is_add: matches!(entry.kind, GallerySidebarKind::AddFolder),
                is_trash: matches!(entry.kind, GallerySidebarKind::Trash),
                reconnect_label: reconnect_sidebar_label.as_ref(),
            })
            .collect();
        let import_progress = gallery.import_progress.as_ref().map(|progress| {
            GalleryImportProgressSpec {
                label: &progress.label,
                cancel_label: progress.cancel_label.as_ref(),
                fraction: progress.fraction,
            }
        });
        let content = GalleryScreenContent {
            viewport: f.viewport,
            safe_area: gallery_safe_area(f.viewport, f.chrome, f.resolved, snap),
            keyboard_height: f.chrome.insets.keyboard.bottom,
            phone,
            rtl,
            chrome: f.chrome,
            window_control_order: f.window_control_order,
            window_control_labels: &wc_labels,
            path: &path,
            nested: !matches!(gallery.route, GalleryRoute::Root),
            zen_icon: snap.settings.settings.zen_icon.icon(),
            back_label: back_label.as_ref(),
            more_label: more_label.as_ref(),
            new_label: new_label.as_ref(),
            new_drawing_label: new_drawing_label.as_ref(),
            is_trash,
            trash_note: gallery.trash_note.as_deref(),
            empty_trash_label: is_trash.then_some(empty_trash_label.as_ref()),
            empty_trash_enabled: is_trash && !gallery.items.is_empty(),
            select_mode: gallery.select_mode,
            select_label: select_label.as_ref(),
            files_label: (!phone).then_some(files_label.as_str()),
            done_label: done_label.as_ref(),
            select_all_label: select_all_label.as_ref(),
            selection_count_label: selection_count_label.as_deref(),
            has_selection: gallery.selected_count > 0,
            chrome_progress: f.gallery_chrome_progress,
            import_label: import_label.as_ref(),
            share_label: share_label.as_deref(),
            duplicate_label: duplicate_label.as_ref(),
            stack_label: stack_label.as_ref(),
            move_to_primary_label,
            ungroup_label,
            delete_label: delete_label.as_ref(),
            can_share_selection,
            can_duplicate_selection,
            can_stack_selection,
            can_move_selection,
            can_import: !is_trash,
            import_menu: gallery.capabilities.photo_picker,
            can_create: !is_trash,
            can_select: !is_trash && !gallery.items.is_empty(),
            banner,
            import_progress,
            empty_note: gallery.empty.then_some(no_drawings_label.as_ref()),
            hidden_hero_index: f.gallery_hidden_hero_index,
            sidebar_progress: f.gallery_sidebar_progress,
            sidebar_width: f.gallery_sidebar_width,
            sidebar_items: &sidebar_items,
            sidebar_scroll_offset_y: state.gallery_sidebar_scroll.offset_y(),
            sidebar_drop_target: self.sidebar_drop_target,
            items: &items,
            rename,
            drop_target: self.drop_target,
            drag_ghost,
            arrangement,
            scroll_key: state.gallery_scroll.key(),
            scroll_offset_y: state.gallery_scroll.offset_y(),
            scrollbar_presentation: f
                .scrollbars
                .presentation(state.gallery_scroll.key(), state.gallery_scroll.has_active_drag()),
            sidebar_scrollbar_presentation: f
                .scrollbars
                .presentation(state.gallery_sidebar_scroll.key(), state.gallery_sidebar_scroll.has_active_drag()),
            scroll_transforms: &self.scroll_transforms,
            a11y_root_label: gallery.title(),
            a11y_grid_label: gallery.title(),
            a11y_busy: state.launch.covers() || state.screen_switch.is_animating() || state.pending_open().is_some(),
            open_badge: open_badge.as_ref(),
            device_badge: device_badge.as_ref(),
            cloud_badge: cloud_badge.as_ref(),
            downloading_badge: downloading_badge.as_ref(),
            import_notes_badge: import_notes_badge.as_ref(),
        };

        let (parts, mounted) = out.with_effect(f.gallery_effect, |out| {
            mount_gallery_screen(out, ComponentKey::Gallery, mount, &f.theme, &content)
        });

        self.item_rects = mounted.item_rects.iter()
            .filter_map(|&(index, cell, preview)| items.get(index).and_then(GalleryItemSpec::id).map(|id| (id, cell, preview))).collect();
        self.layout = Some((mounted.spec, mounted.scroll_scope.offset_y));
        self.bar_parts = mounted.bar_parts.clone();
        self.bottom_bar_parts = mounted.bottom_bar_parts.clone();
        self.sidebar_parts = mounted.sidebar_parts.clone();
        self.mount = Some(mount);
        self.scrollbar_track = mounted.scrollbar_track;
        self.sidebar_scrollbar_track = mounted.sidebar_scrollbar_track;
        self.grid_cols = mounted.spec.grid.cols().max(1);
        self.viewport_rows = ((mounted.spec.scroll_viewport.height / mounted.spec.grid.row_stride().max(1.0)).floor() as usize).max(1);

        let mut entry_preview_rects = HashMap::with_capacity(mounted.item_rects.len());
        for &(index, _, preview) in &mounted.item_rects {
            if let Some(key) = gallery.items.get(index).and_then(|item| gallery.item_key(item)) {
                entry_preview_rects.insert(key.get(), preview);
            }
        }

        let mut wanted = Vec::new();
        for index in mounted.prefetch_range.clone() {
            let nearby = !mounted.visible_range.contains(&index);
            let index = arrangement.map_or(index, |arrangement| arrangement.item_at(index));
            match gallery.items.get(index) {
                Some(GalleryItem::Drawing(d)) if !d.id.is_pending() && !d.importing => {
                    wanted.push((nearby, false, GalleryThumb { id: d.id.clone(), modified_ms: d.modified_ms, bytes: d.bytes }));
                }
                Some(GalleryItem::Importable(file)) => {
                    wanted.push((nearby, false, GalleryThumb { id: file.id.clone(), modified_ms: file.modified_ms, bytes: file.bytes }));
                }
                Some(GalleryItem::Stack(s)) => {
                    wanted.extend(s.cover.iter().map(|thumb| (nearby, false, thumb.clone())));
                    wanted.extend(s.behind.iter().map(|(thumb, _)| (nearby, true, thumb.clone())));
                }
                _ => {}
            }
        }
        wanted.sort_by_key(|&(nearby, behind, _)| (nearby, behind));
        let visible = wanted.partition_point(|&(nearby, ..)| !nearby);
        self.output = PanelRenderOutput {
            gallery_thumbs: wanted.into_iter()
                .filter(|(_, _, thumb)| gallery.key_for(&thumb.id).and_then(|k| gallery.live_texture(k)).is_none())
                .take(visible.max(layer_ui::gallery::THUMB_PREFETCH_LIMIT))
                .map(|(_, _, thumb)| thumb).collect(),
            ..PanelRenderOutput::default()
        };

        inputs.publish((mount, parts, entry_preview_rects), |ctx, (mount, parts, rects)| {
            let state = ctx.state();
            state.parts_builder.publish(mount, MountedParts::Gallery(parts));
            *state.gallery_item_rects.borrow_mut() = rects;
        });
    }

    pub(crate) fn handle_pointer(
        &mut self,
        ctx: &mut CapyEventCtx<'_>,
        hit: Option<LocalHit>,
        hit_rect: Rect,
        event: &PointerEvent,
        interaction: Interaction,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| ctx.parts().gallery(h));
        if ctx.state().gallery_rename.is_open() {
            let rename_id = ctx.state().gallery_rename_id;
            let update = ctx.state_mut().gallery_rename.pointer(event, part == Some(GalleryPart::RenameField));
            if update.consumed {
                return self.translate_rename_update(rename_id, update);
            }
        }
        if let Some(update) = handle_sidebar_resize(ctx, part, event) {
            return update;
        }
        if let Some(update) = self.handle_drag(ctx, part, hit_rect, event) {
            return update;
        }
        if (part == Some(GalleryPart::Scrollbar) || ctx.state().gallery_scroll.has_active_drag())
            && let Some(update) = ctx
                .state_mut()
                .gallery_scroll
                .handle_scrollbar_pointer(event, self.scrollbar_track)
        {
            return update;
        }
        if (part == Some(GalleryPart::SidebarScrollbar) || ctx.state().gallery_sidebar_scroll.has_active_drag())
            && let Some(update) = ctx
                .state_mut()
                .gallery_sidebar_scroll
                .handle_scrollbar_pointer(event, self.sidebar_scrollbar_track)
        {
            return update;
        }
        let Some(part) = part else {
            return Update::ignored();
        };
        match part {
            GalleryPart::WindowControl(button) => ctx
                .state_mut()
                .window_chrome
                .handle_pointer(false, Some(button), event, interaction)
                .unwrap_or_else(Update::ignored),
            GalleryPart::DragRegion => ctx
                .state_mut()
                .window_chrome
                .handle_pointer(true, None, event, interaction)
                .unwrap_or_else(Update::ignored),
            GalleryPart::Background | GalleryPart::Scrollbar | GalleryPart::SidebarScrollbar | GalleryPart::SidebarPanel => Update::ignored(),
            part => button_pointer_update(event, || self.activate_part(ctx, part)),
        }
    }

    fn step_drag(&mut self, ctx: &mut CapyEventCtx<'_>, gallery: &Arc<GalleryView>, ack: u64, event: GridEvent<'_, GalleryCardId>) -> Update<AppIntent> {
        let _ = self.ensure_key_cache(gallery);
        let binding = ctx.layout().scroll_bindings.get(&ctx.state().gallery_scroll.key()).copied();
        let latest = std::cell::Cell::new(None);
        let step_update = {
            let cache = self.key_cache.as_ref().unwrap();
            let scroll = binding.map(|b| (&mut ctx.state_mut().gallery_scroll, b));
            let (bar, side, rects, layout) = (&self.bar_parts, &self.sidebar_parts, &self.item_rects, self.layout);
            self.drag.step(event, &cache.keys, ack, scroll, |pos, scroll_y, arr| {
                let hit = locate_gallery_target(gallery, &cache.indices, &cache.pinned, bar, side, rects, layout, pos, scroll_y, arr);
                if let GridHit::Target((highlight, _)) = &hit { latest.set(*highlight); }
                hit
            })
        };
        (self.sidebar_drop_target, self.drop_target) = if self.drag.ghost().is_some() {
            match latest.get() {
                Some(DropHighlight::Sidebar(i)) => (Some(i), None),
                Some(DropHighlight::Card(i)) => (None, Some(i)),
                None => (None, None),
            }
        } else {
            self.drag_select_mode = false;
            (None, None)
        };
        let step = step_update.intents_iter().next().cloned();
        let mut update = step_update.flat_map(|_| Update::consumed());
        let indices = &self.key_cache.as_ref().unwrap().indices;
        let action = match step {
            Some(GridStep::Transfer { target: (_, action), .. }) => Some(action),
            Some(GridStep::Drop { moving, before, order }) => {
                let to_key = |card: GalleryCardId| gallery.items.get(*indices.get(&card)?).and_then(GalleryItem::key);
                let items: Vec<GalleryItemKey> = moving.into_iter().filter_map(to_key).collect();
                if items.is_empty() {
                    None
                } else {
                    let seq = ctx.state_mut().shell.next_action_seq();
                    self.drag.wait_for(order, seq);
                    Some(GalleryAction::Reorder { items, before: before.and_then(to_key) })
                }
            }
            Some(GridStep::Moved | GridStep::Open | GridStep::Cancelled) | None => None,
        };
        if let Some(action) = action { update.push_intent(AppIntent::from(UiAction::Gallery { action })); }
        update
    }

    fn handle_drag(&mut self, ctx: &mut CapyEventCtx<'_>, part: Option<GalleryPart>, grab: Rect, event: &PointerEvent) -> Option<Update<AppIntent>> {
        let snap = ctx.state().snapshot.clone()?;
        let gallery = &snap.gallery;
        self.sync_drag_state(gallery, snap.acked_action_seq, event.now_ns);
        if Pickup::Immediate.lifts(event) {
            if self.is_dragging() { return None; }
            let GalleryPart::Item(source) = part? else { return None };
            if !tile_pickup(gallery, GalleryPart::Item(source)).is_some_and(|p| p.lifts(event)) { return None; }
            let index = *self.ensure_key_cache(gallery).0.indices.get(&source)?;
            let scope = GalleryCardId::scope(gallery);
            let moving: Vec<GalleryCardId> = self.moving_with(gallery, index).into_iter().filter_map(|i| match &gallery.items[i] {
                GalleryItem::Drawing(d) => gallery.key_for(&d.id).map(|k| GalleryCardId::for_drawing(scope, k)),
                GalleryItem::Stack(s) => Some(GalleryCardId::for_stack(scope, &s.path)),
                GalleryItem::Saving(_) | GalleryItem::Importable(_) => None,
            }).collect();
            let dy = self.layout.map_or(0.0, |(_, built)| built - ctx.state().gallery_scroll.offset_y());
            let cell = self.item_rects.iter().find(|(placed, ..)| *placed == source).map_or(grab, |(_, cell, _)| cell.translate(0.0, dy));
            self.drag_select_mode = gallery.select_mode;
            let update = self.step_drag(ctx, gallery, snap.acked_action_seq, GridEvent::Lift { key: source, moving, grab: cell, event });
            let visible = self.layout.map(|(spec, _)| spec.scroll_viewport);
            self.drag.gather_from(self.item_rects.iter().filter_map(|&(id, cell, preview)| {
                let (cell, preview) = (cell.translate(0.0, dy), preview.translate(0.0, dy));
                visible.is_none_or(|vp| !preview.intersect(vp).is_empty()).then_some((id, cell))
            }));
            return Some(update);
        }
        event.belongs_to(self.drag.press_id())
            .then(|| self.step_drag(ctx, gallery, snap.acked_action_seq, GridEvent::Pointer(event)))
    }

    fn moving_with(&self, gallery: &GalleryView, grabbed: usize) -> Vec<usize> {
        let selected = |index: usize| match gallery.items.get(index) {
            Some(GalleryItem::Drawing(d)) => gallery.selected.contains(&d.id),
            Some(GalleryItem::Stack(s)) => gallery.selected_folders.contains(&s.path),
            _ => false,
        };
        if selected(grabbed) {
            (0..gallery.items.len()).filter(|&index| selected(index)).collect()
        } else {
            vec![grabbed]
        }
    }

    fn activate_part(&mut self, ctx: &mut CapyEventCtx<'_>, part: GalleryPart) -> Update<AppIntent> {
        let Some(snap) = ctx.state().snapshot.clone() else {
            return Update::consumed();
        };
        let gallery = &snap.gallery;
        match part {
            GalleryPart::Capy => {
                let phone = ctx.state().layout.resolved.as_ref().is_some_and(|r| r.phone.is_some());
                if phone {
                    ctx.state_mut().gallery_phone_sidebar_open = !ctx.state().gallery_phone_sidebar_open;
                    Update::consumed().with_rebuild()
                } else {
                    let open = snap.settings.settings.gallery_sidebar_hidden;
                    Update::intent(AppIntent::from(UiAction::GallerySidebar { open }))
                        .with_consumed(true)
                        .with_rebuild()
                }
            }
            GalleryPart::WindowControl(button) => Update::consumed().with_window_command(button.command()),
            GalleryPart::SidebarScrim => {
                ctx.state_mut().gallery_phone_sidebar_open = false;
                Update::consumed().with_rebuild()
            }
            GalleryPart::SidebarAddFolder => {
                ctx.state_mut().gallery_phone_sidebar_open = false;
                action_update(GalleryAction::AddFolder)
            }
            GalleryPart::SidebarTrash => {
                ctx.state_mut().gallery_phone_sidebar_open = false;
                action_update(GalleryAction::EnterTrash)
            }
            GalleryPart::SidebarReconnect(id) => {
                ctx.state_mut().gallery_phone_sidebar_open = false;
                let Some(idx) = find_sidebar_index(gallery, id) else { return Update::consumed() };
                if let Some(GallerySidebarKind::Location { folder: Some(folder), .. }) =
                    gallery.sidebar.get(idx).map(|e| &e.kind)
                {
                    action_update(GalleryAction::ReconnectAddedFolder { folder: folder.clone() })
                } else {
                    Update::consumed()
                }
            }
            GalleryPart::SidebarEntry(id) => {
                let Some(idx) = find_sidebar_index(gallery, id) else { return Update::consumed() };
                let disclosure = sidebar_disclosures(gallery, &ctx.state().gallery_sidebar_expanded).get(idx).copied().flatten();
                if let (Some(entry), Some(open)) = (gallery.sidebar.get(idx), disclosure)
                    && let Some(key) = sidebar_key(&entry.kind)
                {
                    ctx.state_mut().gallery_sidebar_expanded.insert(key, !(entry.active && open));
                    if entry.active {
                        return Update::consumed().with_rebuild();
                    }
                }
                ctx.state_mut().gallery_phone_sidebar_open = false;
                match gallery.sidebar.get(idx).map(|e| (&e.kind, e.unavailable)) {
                    Some((GallerySidebarKind::Location { folder: Some(folder), .. }, true)) => {
                        action_update(GalleryAction::ReconnectAddedFolder { folder: folder.clone() })
                    }
                    Some((GallerySidebarKind::Location { folder, .. }, false)) => {
                        action_update(GalleryAction::SelectLocation { folder: folder.clone() })
                    }
                    Some((GallerySidebarKind::Folder { folder, name }, false)) => {
                        let mut out = Update::consumed().with_rebuild();
                        if *folder != gallery.active_location {
                            out.push_intent(AppIntent::from(UiAction::Gallery {
                                action: GalleryAction::SelectLocation { folder: folder.clone() },
                            }));
                        }
                        out.push_intent(AppIntent::from(UiAction::Gallery {
                            action: GalleryAction::EnterStack { name: name.clone() },
                        }));
                        out
                    }
                    _ => Update::consumed(),
                }
            }
            GalleryPart::Back => action_update(GalleryAction::LeaveStack),
            GalleryPart::Crumb(id) => {
                let Some(index) = find_crumb_index(gallery, id) else { return Update::consumed() };
                let phone = ctx.state().layout.resolved.as_ref().is_some_and(|r| r.phone.is_some());
                let desktop = desktop_gallery(snap.settings.platform, phone);
                match gallery.path_action(index, desktop) {
                    Some(GalleryPathAction::Navigate { route: GalleryRoute::Root, folder }) => {
                        action_update(GalleryAction::SelectLocation { folder })
                    }
                    Some(GalleryPathAction::Navigate { route: GalleryRoute::Stack { name }, .. }) => {
                        action_update(GalleryAction::EnterStack { name })
                    }
                    Some(GalleryPathAction::Navigate { route: GalleryRoute::Trash, .. }) => {
                        action_update(GalleryAction::EnterTrash)
                    }
                    Some(GalleryPathAction::OpenSidebar) => {
                        if phone {
                            ctx.state_mut().gallery_phone_sidebar_open = true;
                            Update::consumed().with_rebuild()
                        } else {
                            Update::intent(AppIntent::from(UiAction::GallerySidebar { open: true }))
                                .with_consumed(true)
                                .with_rebuild()
                        }
                    }
                    Some(GalleryPathAction::OpenFolderMenu) => {
                        match gallery.current_folder_menu(snap.settings.platform, &snap.settings.localization) {
                            Some(menu) => self.open_bar_menu(part, AppPopupKey::GalleryPath, menu),
                            None => Update::consumed(),
                        }
                    }
                    None => Update::consumed(),
                }
            }
            GalleryPart::More => {
                self.open_bar_menu(part, AppPopupKey::GalleryMore, gallery.more_menu(&snap.settings.localization))
            }
            GalleryPart::Files => {
                self.open_bar_menu(part, AppPopupKey::GalleryFiles, gallery.files_menu(&snap.settings.localization))
            }
            GalleryPart::BulkMore => {
                self.open_bar_menu(part, AppPopupKey::GalleryBulkMore, gallery.bulk_overflow_menu(&snap.settings.localization))
            }
            GalleryPart::NewDrawing => action_update(GalleryAction::CreateNew),
            GalleryPart::Import if gallery.capabilities.photo_picker => {
                self.open_bar_menu(part, AppPopupKey::GalleryImport, gallery.import_menu(&snap.settings.localization))
            }
            GalleryPart::Import => action_update(GalleryAction::Import),
            GalleryPart::SelectToggle => action_update(GalleryAction::ToggleSelectMode),
            GalleryPart::SelectAll => action_update(GalleryAction::SelectAll),
            GalleryPart::BulkShare if gallery.bulk_enabled(GalleryBulkActionKind::Share) => action_update(GalleryAction::ShareSelected),
            GalleryPart::BulkDuplicate if gallery.bulk_enabled(GalleryBulkActionKind::Duplicate) => action_update(GalleryAction::DuplicateSelected),
            GalleryPart::BulkShare | GalleryPart::BulkDuplicate => Update::consumed(),
            GalleryPart::BulkStack => action_update(GalleryAction::MoveSelected { into_stack: None }),
            GalleryPart::BulkMoveToPrimary => action_update(GalleryAction::MoveSelectedToPrimary),
            GalleryPart::BulkUngroup => action_update(GalleryAction::Ungroup {
                names: gallery.selected_folders.iter().cloned().collect(),
                location: gallery.active_location.clone(),
            }),
            GalleryPart::BulkDelete => action_update(GalleryAction::DeleteSelected),
            GalleryPart::EmptyTrash => action_update(GalleryAction::EmptyTrash),
            GalleryPart::BannerPrimary => self.dispatch_banner_action(gallery, 0),
            GalleryPart::BannerSecondary => self.dispatch_banner_action(gallery, 1),
            GalleryPart::BannerDismiss => action_update(GalleryAction::DismissNotice),
            GalleryPart::ImportCancel => action_update(GalleryAction::CancelImport),
            GalleryPart::ItemTitle(id) => {
                let Some(index) = id.find_actionable(gallery) else { return Update::consumed() };
                if gallery.select_mode || matches!(gallery.route, GalleryRoute::Trash) {
                    return self.activate_item(gallery, index).with_focus(GalleryPart::Item(id).node());
                }
                match gallery.items.get(index) {
                    Some(GalleryItem::Drawing(d)) => action_update(GalleryAction::BeginRename {
                        target: RenameTarget::Drawing(d.id.clone()),
                    }),
                    Some(GalleryItem::Stack(s)) => action_update(GalleryAction::BeginRename {
                        target: RenameTarget::Stack {
                            name: s.path.clone(),
                            location: gallery.active_location.clone(),
                        },
                    }),
                    _ => Update::consumed(),
                }
            }
            GalleryPart::Item(id) => {
                let Some(index) = id.find_actionable(gallery) else { return Update::consumed() };
                self.activate_item(gallery, index).with_focus(GalleryPart::Item(id).node())
            }
            _ => Update::consumed(),
        }
    }

    fn open_bar_menu(&self, part: GalleryPart, key: AppPopupKey, menu: layer_ui::ContextMenu) -> Update<AppIntent> {
        let Some(&(_, anchor)) = self
            .bar_parts
            .iter()
            .chain(&self.bottom_bar_parts)
            .find(|(placed, _)| *placed == part)
        else {
            return Update::consumed();
        };
        let opener = self.mount.map(|mount| (mount, Some(part.node())));
        Update::intent(MenuSource::Frozen(key, Arc::new(menu)).open(anchor, opener)).with_consumed(true)
    }

    fn dispatch_banner_action(&self, gallery: &GalleryView, slot: usize) -> Update<AppIntent> {
        let Some(banner) = gallery.banner.as_ref() else { return Update::consumed() };
        let Some(action) = banner
            .actions
            .iter()
            .filter(|a| a.kind != GalleryBannerActionKind::Dismiss)
            .nth(slot)
        else {
            return Update::consumed();
        };
        match action.kind {
            GalleryBannerActionKind::Retry => action_update(GalleryAction::RetryFolder),
            GalleryBannerActionKind::SaveCopy => {
                Update::intent(AppIntent::from(UiAction::Invoke { command: CommandId::SaveDocumentAs }))
            }
            GalleryBannerActionKind::Dismiss => action_update(GalleryAction::DismissNotice),
        }
    }

    fn activate_item(&self, gallery: &GalleryView, index: usize) -> Update<AppIntent> {
        let Some(item) = gallery.items.get(index) else { return Update::consumed() };
        match item {
            GalleryItem::Drawing(d) => {
                if gallery.select_mode {
                    action_update(GalleryAction::ToggleSelect { target: d.id.clone() })
                } else {
                    action_update(GalleryAction::OpenDrawing { target: d.id.clone() })
                }
            }
            GalleryItem::Saving(_) => Update::ignored(),
            GalleryItem::Stack(s) => {
                if gallery.select_mode {
                    action_update(GalleryAction::ToggleSelectFolder { name: s.path.clone() })
                } else {
                    action_update(GalleryAction::EnterStack { name: s.path.clone() })
                }
            }
            GalleryItem::Importable(_) if gallery.select_mode => Update::consumed(),
            GalleryItem::Importable(file) => action_update(GalleryAction::ImportFile { target: file.id.clone() }),
        }
    }

    pub(crate) fn long_press(
        &mut self,
        ctx: &CapyEventCtx<'_>,
        hit: Option<LocalHit>,
        hit_rect: Rect,
        contact: [f32; 2],
    ) -> Update<AppIntent> {
        let held = hit.and_then(|hit| ctx.parts().gallery(hit));
        let item = ctx.state().snapshot.as_deref().zip(held).and_then(|(snap, part)| hold_selects(&snap.gallery, part));
        match item {
            Some(item) => action_update(GalleryAction::StartSelecting { item }).with_consumed(true),
            None => self.handle_context_menu(ctx, hit, hit_rect, Some(contact)),
        }
    }

    pub(crate) fn handle_context_menu(
        &mut self,
        ctx: &CapyEventCtx<'_>,
        hit: Option<LocalHit>,
        hit_rect: Rect,
        contact: Option<[f32; 2]>,
    ) -> Update<AppIntent> {
        let Some(hit) = hit else { return Update::ignored() };
        let Some(snap) = ctx.state().snapshot.as_deref() else { return Update::ignored() };
        match ctx.parts().gallery(hit) {
            Some(GalleryPart::Capy) => {
                let menu = layer_ui::capy_icon_menu(&snap.settings.localization);
                let anchor = contact.map_or(hit_rect, ctk::overlay::pointer_anchor);
                let opener = Some((hit.mount, Some(GalleryPart::Capy.node())));
                Update::intent(MenuSource::Frozen(AppPopupKey::GalleryCapy, Arc::new(menu)).open(anchor, opener))
                    .with_consumed(true)
            }
            Some(GalleryPart::Background) => {
                let menu = snap.gallery.empty_space_menu(snap.settings.platform, &snap.settings.localization);
                let anchor = contact.map_or(hit_rect, ctk::overlay::pointer_anchor);
                let opener = Some((hit.mount, None));
                Update::intent(MenuSource::Frozen(AppPopupKey::GalleryEmpty, Arc::new(menu)).open(anchor, opener))
                    .with_consumed(true)
            }
            Some(part @ (GalleryPart::SidebarTrash | GalleryPart::SidebarEntry(_))) => {
                let node = part.node();
                let Some(menu) = sidebar_context_menu(snap, node) else { return Update::ignored() };
                let anchor = contact.map_or(hit_rect, ctk::overlay::pointer_anchor);
                let opener = Some((hit.mount, Some(node)));
                Update::intent(MenuSource::Frozen(AppPopupKey::GallerySidebar, Arc::new(menu)).open(anchor, opener))
                    .with_consumed(true)
            }
            Some(GalleryPart::NewDrawing) => {
                let vp = ctx.state().last_viewport;
                let scale = ctx.state().last_scale.max(1.0);
                let screen = (vp[0] > 0.0 && vp[1] > 0.0).then(|| layer_ui::ScreenInfo {
                    extent: [(vp[0] * scale).round().max(1.0) as u32, (vp[1] * scale).round().max(1.0) as u32],
                    ppi: None,
                });
                let menu = layer_ui::gallery::new_drawing_menu(
                    &snap.settings.settings.new_document,
                    screen,
                    &[],
                    &snap.settings.localization,
                );
                if menu.sections.is_empty() {
                    return Update::ignored();
                }
                let anchor = contact.map_or(hit_rect, ctk::overlay::pointer_anchor);
                let opener = Some((hit.mount, Some(GalleryPart::NewDrawing.node())));
                Update::intent(MenuSource::Frozen(AppPopupKey::GalleryNew, Arc::new(menu)).open(anchor, opener))
                    .with_consumed(true)
            }
            Some(GalleryPart::Item(id) | GalleryPart::ItemTitle(id)) => {
                let Some(index) = id.find_actionable(&snap.gallery) else { return Update::ignored() };
                let Some(menu) = snap.gallery.item_context_menu(index, snap.settings.platform, &snap.settings.localization) else { return Update::ignored() };
                let anchor = contact.map_or(hit_rect, ctk::overlay::pointer_anchor);
                let opener = Some((hit.mount, Some(GalleryPart::Item(id).node())));
                Update::intent(MenuSource::Frozen(AppPopupKey::GalleryItem, Arc::new(menu)).open(anchor, opener)).with_consumed(true)
            }
            _ => Update::ignored(),
        }
    }

    pub(crate) fn handle_key(&mut self, ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
        if ctx.state().gallery_rename.is_open() {
            let rename_id = ctx.state().gallery_rename_id;
            let update = ctx.state_mut().gallery_rename.key(key);
            return self.translate_rename_update(rename_id, update);
        }
        let Some(snap) = ctx.state().snapshot.clone() else { return Update::ignored() };
        let gallery = &snap.gallery;
        if key.keysym == KEYSYM_ESCAPE {
            if self.is_dragging() {
                return Update::ignored();
            }
            if gallery.select_mode {
                return action_update(GalleryAction::ToggleSelectMode);
            }
            if !matches!(gallery.route, GalleryRoute::Root) {
                return action_update(GalleryAction::LeaveStack);
            }
            if gallery.can_return_to_canvas {
                return action_update(GalleryAction::ReturnToCanvas);
            }
            return Update::ignored();
        }
        let bound = key.name().and_then(|ctk::KeyName { name, latin }| {
            let chord = layer_ui::KeyChord::new(layer_ui::shortcut_key(&name, latin.as_deref()), crate::command_modifiers(key.modifiers));
            snap.settings.settings.gallery_key(&chord, snap.settings.platform)
        });
        match bound {
            Some(GalleryKey::SelectAll) if !gallery.items.is_empty() && !matches!(gallery.route, GalleryRoute::Trash) => {
                return action_update(GalleryAction::SelectAll);
            }
            Some(GalleryKey::Back) if !matches!(gallery.route, GalleryRoute::Root) => return action_update(GalleryAction::LeaveStack),
            Some(GalleryKey::NewFolder) => {
                if let Some(action) = layer_ui::gallery::new_folder_action(&gallery.route, gallery.active_location.clone()) {
                    return action_update(action);
                }
            }
            Some(GalleryKey::Delete) if gallery.select_mode && gallery.selected_count > 0 => {
                return action_update(GalleryAction::DeleteSelected);
            }
            _ => {}
        }
        let rtl = ctx.state().window_chrome.chrome().rtl;
        if ctx.focused() == Some(GalleryPart::SidebarDivider.node())
            && let Some((spec, _)) = self.layout
            && let Some(width) = layer_ui_kit::components::gallery::sidebar_edge(ctx.state().gallery_sidebar_width, rtl, spec.viewport.width).key(key.keysym)
        {
            return Update::intent(AppIntent::from(UiAction::GallerySidebarWidth { width })).with_consumed(true).with_rebuild();
        }
        let current = self.focused_item_index(ctx, gallery);
        let ok = |idx: &usize| !matches!(gallery.items.get(*idx), Some(GalleryItem::Saving(_)));
        let next = grid_nav(current.unwrap_or(0), gallery.items.len(), self.grid_cols, rtl, key).and_then(|mut cur| {
            if ok(&cur) { return Some(cur); }
            match key.keysym {
                KEYSYM_HOME | KEYSYM_PAGE_UP => (cur..gallery.items.len()).find(ok),
                KEYSYM_END | KEYSYM_PAGE_DOWN => (0..=cur).rev().find(ok),
                _ => loop {
                    let nxt = grid_nav(cur, gallery.items.len(), self.grid_cols, rtl, key)?;
                    if nxt == cur { return None; }
                    cur = nxt;
                    if ok(&cur) { return Some(cur); }
                },
            }
        });
        if let Some(next) = next
            && let Some(id) = GalleryCardId::for_actionable_item(gallery, &gallery.items[next])
        {
            let mut out = Update::consumed().with_focus(GalleryPart::Item(id).node()).with_rebuild();
            let scroll_key = ctx.state().gallery_scroll.key();
            if let Some(binding) = ctx.layout().scroll_bindings.get(&scroll_key).copied() {
                let row = next / self.grid_cols.max(1);
                let row_h = (binding.viewport_rect.height + binding.max_scroll_y)
                    / gallery.items.len().div_ceil(self.grid_cols.max(1)).max(1) as f32;
                out.merge(ctx.state_mut().gallery_scroll.reveal(row as f32 * row_h, row_h, binding));
            }
            return out;
        }
        let Some(index) = current else { return Update::ignored() };
        match (key.keysym, bound) {
            (KEYSYM_RETURN | KEYSYM_KP_ENTER, _) | (_, Some(GalleryKey::Open)) => self.activate_item(gallery, index),
            (KEYSYM_SPACE, _) => {
                if gallery.select_mode {
                    if let Some(target) = find_drawing_ref(gallery, index).cloned() {
                        return action_update(GalleryAction::ToggleSelect { target });
                    }
                    Update::consumed()
                } else {
                    self.activate_item(gallery, index)
                }
            }
            (_, Some(GalleryKey::Rename)) if !matches!(gallery.route, GalleryRoute::Trash) => match gallery.items.get(index) {
                Some(GalleryItem::Drawing(d)) => action_update(GalleryAction::BeginRename {
                    target: RenameTarget::Drawing(d.id.clone()),
                }),
                Some(GalleryItem::Stack(s)) => action_update(GalleryAction::BeginRename {
                    target: RenameTarget::Stack {
                        name: s.path.clone(),
                        location: gallery.active_location.clone(),
                    },
                }),
                _ => Update::ignored(),
            },
            (_, Some(GalleryKey::Delete)) => match gallery.items.get(index) {
                Some(GalleryItem::Drawing(d)) => {
                    if matches!(gallery.route, GalleryRoute::Trash) {
                        action_update(GalleryAction::DeletePermanently { targets: vec![d.id.clone()] })
                    } else {
                        action_update(GalleryAction::Delete { targets: vec![d.id.clone()] })
                    }
                }
                Some(GalleryItem::Stack(s)) => action_update(GalleryAction::DeleteStack {
                    name: s.path.clone(),
                    location: gallery.active_location.clone(),
                }),
                _ => Update::ignored(),
            },
            _ => Update::ignored(),
        }
    }

    pub(crate) fn handle_ime(&mut self, ctx: &mut CapyEventCtx<'_>, ime: &ImeEvent) -> Update<AppIntent> {
        if !ctx.state().gallery_rename.is_open() {
            return Update::ignored();
        }
        let rename_id = ctx.state().gallery_rename_id;
        let update = ctx.state_mut().gallery_rename.ime(ime);
        self.translate_rename_update(rename_id, update)
    }

    pub(crate) fn handle_focus_lost(&mut self, ctx: &mut CapyEventCtx<'_>, node: accesskit::NodeId) -> Update<AppIntent> {
        if !ctx.state().gallery_rename.is_open() { return Update::ignored(); }
        let rename_id = ctx.state().gallery_rename_id;
        let update = ctx.state_mut().gallery_rename.blur(node);
        self.translate_rename_update(rename_id, update)
    }

    pub(crate) fn accessibility_action(
        &mut self,
        ctx: &mut CapyEventCtx<'_>,
        req: &ActionRequest,
    ) -> Option<Update<AppIntent>> {
        let snap = ctx.state().snapshot.clone()?;
        let gallery = &snap.gallery;
        if let open @ (Action::Expand | Action::Collapse) = req.action {
            let index = gallery.sidebar.iter().position(|e| GalleryPart::SidebarEntry(gallery_sidebar_id(&e.kind)).node() == req.target_node)?;
            sidebar_disclosures(gallery, &ctx.state().gallery_sidebar_expanded).get(index).copied().flatten()?;
            let key = sidebar_key(&gallery.sidebar[index].kind)?;
            ctx.state_mut().gallery_sidebar_expanded.insert(key, open == Action::Expand);
            return Some(Update::consumed().with_rebuild());
        }
        if req.action != Action::Click {
            return None;
        }
        if let Some(index) = GalleryCardId::find_node(gallery, req.target_node) {
            return Some(self.activate_item(gallery, index).with_focus(req.target_node));
        }
        let part = ctx.focus_hit(req.target_node).and_then(|hit| ctx.parts().gallery(hit))?;
        Some(self.activate_part(ctx, part))
    }

    fn focused_item_index(&self, ctx: &CapyEventCtx<'_>, gallery: &GalleryView) -> Option<usize> {
        GalleryCardId::find_node(gallery, ctx.focused()?)
    }

    fn translate_rename_update(&mut self, id: Option<u64>, update: Update<TextFieldEvent>) -> Update<AppIntent> {
        let Some(id) = id else {
            return update.flat_map(|_| Update::ignored());
        };
        update.flat_map(|event| match event {
            TextFieldEvent::Edited(text) => action_update(GalleryAction::EditRename { id, text }),
            TextFieldEvent::Submitted(_) => action_update(GalleryAction::CommitRename { id }),
            TextFieldEvent::Blurred(_) => action_update(GalleryAction::CommitRenameOnBlur { id }),
            TextFieldEvent::Cancelled => action_update(GalleryAction::CancelRename { id }),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn locate_gallery_target(
    gallery: &GalleryView, indices: &HashMap<GalleryCardId, usize>, pinned: &[usize],
    bar_parts: &[(GalleryPart, Rect)], sidebar_parts: &[(GalleryPart, Rect)],
    item_rects: &[(GalleryCardId, Rect, Rect)], layout: Option<(GalleryLayoutSpec, f32)>,
    pos: [f32; 2], scroll_y: f32, arrangement: &ctk::Arrangement<GalleryCardId>,
) -> GridHit<GalleryCardId, (Option<DropHighlight>, GalleryAction)> {
    let moving: Option<Vec<GalleryItemKey>> = arrangement
        .moving()
        .iter()
        .map(|id| gallery.items.get(*indices.get(id)?).and_then(GalleryItem::key))
        .collect();
    if let Some(moving) = moving.as_deref() {
        if let Some((idx, action)) = sidebar_parts.iter().find_map(|&(part, rect)| {
            let GalleryPart::SidebarEntry(id) = part else { return None };
            let idx = rect.contains(pos).then(|| find_sidebar_index(gallery, id)).flatten()?;
            let target = GalleryDropTarget::from_sidebar(gallery.sidebar.get(idx)?)?;
            Some((idx, gallery.drop_action(moving, target)?))
        }) {
            return GridHit::Target((Some(DropHighlight::Sidebar(idx)), action));
        }
        if bar_parts.iter().any(|&(part, rect)| part == GalleryPart::Back && rect.contains(pos))
            && let Some(action) = gallery.drop_action(moving, GalleryDropTarget::Back)
        {
            return GridHit::Target((None, action));
        }
    }
    let Some((spec, _)) = layout else { return GridHit::Keep };
    if spec.scroll_viewport.contains(pos)
        && let Some(moving) = moving.as_deref()
        && let Some((index, action)) = item_rects.iter().find_map(|&(card_id, cell, preview)| {
            if arrangement.is_moving(card_id) { return None; }
            let &index = indices.get(&card_id)?;
            let visual = GalleryArrangement::visual_slot(pinned, arrangement.slot_of(card_id)?);
            let settled = spec.cell_rect_in_viewport(visual, scroll_y);
            let preview = preview.translate(settled.x - cell.x, settled.y - cell.y);
            StackDropZone::new(preview).contains(pos)
                .then(|| gallery.drop_action(moving, GalleryDropTarget::Card(gallery.items.get(index)?)))
                .flatten()
                .map(|action| (index, action))
        })
    {
        return GridHit::Target((Some(DropHighlight::Card(index)), action));
    }
    spec.locate_slot(scroll_y, gallery.items.len(), pinned, pos, arrangement)
}

fn find_sidebar_index(gallery: &GalleryView, id: u64) -> Option<usize> { gallery.sidebar.iter().position(|e| gallery_sidebar_id(&e.kind) == id) }
fn find_crumb_index(gallery: &GalleryView, id: u64) -> Option<usize> { (0..gallery.path.len()).find(|&i| gallery_crumb_id(gallery, i) == id) }

fn sidebar_context_menu(snap: &layer_ui::UiSnapshot, node: accesskit::NodeId) -> Option<layer_ui::ContextMenu> {
    if node == GalleryPart::SidebarTrash.node() { return Some(snap.gallery.trash_context_menu(&snap.settings.localization)); }
    let entry = snap.gallery.sidebar.iter().find(|e| GalleryPart::SidebarEntry(gallery_sidebar_id(&e.kind)).node() == node)?;
    let (platform, loc) = (snap.settings.platform, &snap.settings.localization);
    match &entry.kind {
        GallerySidebarKind::Location { folder, removable } => Some(snap.gallery.location_context_menu(entry.label.clone(), folder.clone(), *removable, platform, loc)),
        GallerySidebarKind::Folder { folder, name } if *folder == snap.gallery.active_location => snap.gallery.folder_menu(name, platform, loc),
        _ => None,
    }
}

fn collect_menu_actions<'a>(items: impl Iterator<Item = &'a ctk::PopupItemSpec<UiAction>>, out: &mut Vec<&'a UiAction>) {
    for item in items { out.extend(item.action.as_ref()); collect_menu_actions(item.submenu.iter().flatten(), out); }
}

pub(crate) fn gallery_menu_live(state: &HostState, snap: &layer_ui::UiSnapshot, key: &AppPopupKey, opener: Option<(ctk::MountId, Option<accesskit::NodeId>)>, node: accesskit::NodeId) -> bool {
    let (g, p, loc) = (&snap.gallery, snap.settings.platform, &snap.settings.localization);
    let fresh = match key {
        AppPopupKey::GalleryItem => GalleryCardId::find_node(g, node).and_then(|i| g.item_context_menu(i, p, loc)),
        AppPopupKey::GallerySidebar => sidebar_context_menu(snap, node),
        AppPopupKey::GalleryPath => {
            let desktop = desktop_gallery(p, state.layout.resolved.as_ref().is_some_and(|r| r.phone.is_some()));
            (0..g.path.len()).find(|&i| GalleryPart::Crumb(gallery_crumb_id(g, i)).node() == node)
                .filter(|&i| g.path_action(i, desktop) == Some(GalleryPathAction::OpenFolderMenu))
                .and_then(|_| g.current_folder_menu(p, loc))
        }
        _ => return true,
    };
    let Some(fresh) = fresh else { return false };
    if state.popups.open_menu_key() == Some(key) && state.popups.opener() == opener && let Some(open) = state.popups.root_menu() {
        let (sections, mut cur, mut next) = (crate::popup::menu_sections(&fresh, p, loc), Vec::new(), Vec::new());
        collect_menu_actions(open.items.iter().map(|i| &**i), &mut cur);
        collect_menu_actions(sections.iter().flatten(), &mut next);
        return cur == next;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use accesskit::{Role, Toggled};
    use ctk::text_edit::{
        KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_F2, KEYSYM_LEFT, KEYSYM_RETURN,
        KEYSYM_RIGHT, KEYSYM_SPACE, KEYSYM_UP, KeyModifiers, KeyPress,
    };
    use layer_ui::gallery::{
        CloudState, DrawingKey, FolderId, GalleryAction, GalleryDrawing, GalleryEntryId, GalleryFlight,
        GalleryFlightDirection, GalleryFlightPhase, GalleryFlightTarget, GalleryItem, GalleryItemKey, GalleryRef, GalleryRoute,
        GalleryStack, GalleryView, RenameTarget, ScreenMode,
    };
    use layer_ui::{CommandId, Platform, UiAction, UiSnapshot, WorkspacePreset};

    use crate::tests::{apply_host_measurements, snap_from, test_opened_drawing, test_session_with_preset};
    use crate::{AppOutputOp, SessionCommand, WorkspaceHost};
    use layer_ui_kit::components::gallery::{GalleryCardId, GalleryPart, gallery_crumb_id};

    fn key(keysym: u32) -> KeyPress {
        KeyPress {
            keysym,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        }
    }

    fn sample_ref(name: &str) -> GalleryRef {
        GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId(format!("{name}.capy")),
        }
    }

    fn sample_thumb_stamp() -> u64 {
        ctk::hash_key((1_700_000_000_000u64, 4096u64))
    }

    fn sample_drawing(name: &str, open: bool, fallback: bool) -> GalleryItem {
        GalleryItem::Drawing(GalleryDrawing {
            id: sample_ref(name),
            name: name.into(),
            stack: None,
            canvas_size: Some([1920, 1080]),
            modified_ms: 1_700_000_000_000,
            bytes: 4096,
            open_tab: open.then_some(1),
            on_this_device: fallback,
            cloud: CloudState::Local,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        })
    }

    fn test_drawing_key(id: &GalleryRef) -> DrawingKey {
        DrawingKey::new(crate::textures::gallery_thumb_key(id).max(1)).unwrap()
    }

    fn next_test_serial() -> u64 {
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        SERIAL.fetch_add(1, Ordering::Relaxed)
    }

    fn gallery_snapshot(base: &UiSnapshot, mut gallery: GalleryView) -> Arc<UiSnapshot> {
        let mut keys: BTreeMap<GalleryRef, DrawingKey> = (*gallery.ref_keys).clone();
        for item in &gallery.items {
            if let Some((id, _)) = item.picture() {
                keys.entry(id.clone()).or_insert_with(|| test_drawing_key(id));
            }
        }
        if let Some(id) = &gallery.active_drawing {
            keys.entry(id.clone()).or_insert_with(|| test_drawing_key(id));
        }
        let opening_key = gallery.opening.as_ref().map(|id| *keys.entry(id.clone()).or_insert_with(|| test_drawing_key(id)));
        gallery.ref_keys = Arc::new(keys);
        if gallery.flight.is_none() {
            let key = opening_key.or_else(|| gallery.active_key());
            let target = key.map_or(GalleryFlightTarget::Missing, GalleryFlightTarget::Card);
            gallery.flight = Some(match gallery.screen {
                ScreenMode::Canvas => GalleryFlight {
                    serial: next_test_serial(),
                    dispatch_seq: None,
                    direction: GalleryFlightDirection::Open,
                    target,
                    phase: GalleryFlightPhase::Adopted,
                    whole: None,
                    capture_pending: false,
                    canvas_size: gallery.active_canvas_size,
                    paper_color: gallery.active_paper_color,
                    instance: Some(1),
                    ready: false,
                    interrupted: false,
                },
                ScreenMode::Gallery if opening_key.is_some() => GalleryFlight {
                    serial: next_test_serial(),
                    dispatch_seq: None,
                    direction: GalleryFlightDirection::Open,
                    target,
                    phase: GalleryFlightPhase::Pending,
                    whole: None,
                    capture_pending: false,
                    canvas_size: gallery.active_canvas_size,
                    paper_color: gallery.active_paper_color,
                    instance: None,
                    ready: false,
                    interrupted: false,
                },
                ScreenMode::Gallery => GalleryFlight {
                    serial: next_test_serial(),
                    dispatch_seq: None,
                    direction: GalleryFlightDirection::Close,
                    target,
                    phase: GalleryFlightPhase::Adopted,
                    whole: None,
                    capture_pending: false,
                    canvas_size: gallery.active_canvas_size,
                    paper_color: gallery.active_paper_color,
                    instance: None,
                    ready: false,
                    interrupted: false,
                },
            });
        }
        let mut snap = base.clone();
        snap.gallery = Arc::new(gallery);
        Arc::new(snap)
    }

    fn ready_canvas(host: &mut WorkspaceHost, now_ns: u64) -> bool {
        let Some(mut snap) = host.snapshot().map(|s| (**s).clone()) else { return false };
        let Some(flight) = snap.gallery.flight.as_ref().filter(|f| f.direction == GalleryFlightDirection::Open).cloned() else { return false };
        let mut g = (*snap.gallery).clone();
        g.flight = Some(GalleryFlight { ready: true, ..flight });
        snap.gallery = Arc::new(g);
        host.update_snapshot(Arc::new(snap), now_ns).needs_rebuild
    }

    fn owner_answers(host: &mut WorkspaceHost, base: &UiSnapshot, view: GalleryView, now_ns: u64) {
        let seq = host.peek_action_seq();
        let prev_flight = host.snapshot().and_then(|s| s.gallery.flight.clone());
        let prev_screen = host.snapshot().map(|s| s.gallery.screen);
        let explicit = view.flight.is_some();
        let mut snap = (*gallery_snapshot(base, view)).clone();
        let next_screen = snap.gallery.screen;
        let is_refused_gallery = next_screen == ScreenMode::Gallery && snap.gallery.opening.is_none();
        if !explicit && let Some(flight) = Arc::make_mut(&mut snap.gallery).flight.as_mut() {
            if let Some(prev) = prev_flight.as_ref().filter(|p| p.direction == GalleryFlightDirection::Open && p.phase == GalleryFlightPhase::Pending) {
                flight.serial = prev.serial;
                flight.dispatch_seq = prev.dispatch_seq;
                if is_refused_gallery {
                    flight.direction = GalleryFlightDirection::Open;
                    flight.phase = GalleryFlightPhase::Refused;
                }
            } else if let Some(prev) = prev_flight.filter(|p| prev_screen == Some(next_screen) && p.direction == flight.direction) {
                flight.serial = prev.serial;
                flight.dispatch_seq = prev.dispatch_seq;
            } else if flight.direction == GalleryFlightDirection::Open {
                flight.dispatch_seq = Some(seq);
            }
        }
        snap.acked_action_seq = snap.acked_action_seq.max(seq);
        let _ = host.update_snapshot(Arc::new(snap), now_ns);
    }

    fn gallery_actions(ops: &[AppOutputOp]) -> Vec<GalleryAction> {
        ops.iter()
            .filter_map(|op| match op {
                AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Gallery { action }, .. }) => {
                    Some(action.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn gallery_a11y_keyboard_navigation_rtl_and_themes() {
        layer_ui_kit::CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let alpha = sample_ref("Alpha");
        let beta = sample_ref("Beta");
        let mut view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![
                sample_drawing("Alpha", true, false),
                sample_drawing("Beta", false, true),
                sample_drawing("Gamma", false, false),
                sample_drawing("Delta", false, false),
                sample_drawing("Epsilon", false, false),
                GalleryItem::Stack(GalleryStack {
                    name: "Studies".into(),
                    path: "Studies".into(),
                    count: 2,
                    cover: None,
                    cover_size: None,
                    behind: Vec::new(),
                    modified_ms: 1_700_000_000_000,
                    has_open_tab: false,
                    has_on_this_device: false,
                }),
            ],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        for dark in [false, true] {
            let _ = host.build_scene(viewport, 1.0, Some(dark), 1_000_000_000);
        }

        let tree = host.build_accessibility_tree();
        let grid = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Grid)
            .expect("gallery accessibility grid");
        assert!(grid.1.children().len() >= 6);
        let cell_nodes: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Cell)
            .collect();
        assert_eq!(cell_nodes.len(), 6);
        let alpha_label = cell_nodes[0].1.label().unwrap_or_default();
        assert!(alpha_label.contains("Alpha") && alpha_label.contains("1,920") && alpha_label.contains("Open"), "{alpha_label}");
        let beta_label = cell_nodes[1].1.label().unwrap_or_default();
        assert!(beta_label.contains("Beta") && beta_label.contains("1,920") && beta_label.contains("App storage"), "{beta_label}");

        let ltr_x0 = cell_nodes[0].1.bounds().unwrap().x0;
        let ltr_x1 = cell_nodes[1].1.bounds().unwrap().x0;
        assert!(ltr_x0 < ltr_x1, "LTR item 0 ({ltr_x0}) should sit left of item 1 ({ltr_x1})");

        let right = host.key_event(&key(KEYSYM_RIGHT), 1_010_000_000);
        assert!(right.consumed);
        let enter = host.key_event(&key(KEYSYM_RETURN), 1_020_000_000);
        assert_eq!(
            gallery_actions(&enter.ops),
            vec![GalleryAction::OpenDrawing { target: beta.clone() }]
        );
        owner_answers(&mut host, &base, view.clone(), 1_020_000_000);

        let f2 = host.key_event(&key(KEYSYM_F2), 1_030_000_000);
        assert_eq!(
            gallery_actions(&f2.ops),
            vec![GalleryAction::BeginRename {
                target: RenameTarget::Drawing(beta.clone()),
            }]
        );

        let del = host.key_event(&key(KEYSYM_DELETE), 1_040_000_000);
        assert_eq!(
            gallery_actions(&del.ops),
            vec![GalleryAction::Delete { targets: vec![beta.clone()] }]
        );

        let down = host.key_event(&key(KEYSYM_DOWN), 1_050_000_000);
        assert!(down.consumed);
        let down_enter = host.key_event(&key(KEYSYM_RETURN), 1_060_000_000);
        assert!(
            matches!(
                gallery_actions(&down_enter.ops).as_slice(),
                [GalleryAction::OpenDrawing { target }] if target != &beta
            ) || matches!(
                gallery_actions(&down_enter.ops).as_slice(),
                [GalleryAction::EnterStack { .. }]
            )
        );
        owner_answers(&mut host, &base, view.clone(), 1_060_000_000);

        view.select_mode = true;
        view.selected = BTreeSet::from([alpha.clone()]);
        view.selected_count = 1;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 1_070_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_080_000_000);
        let sel_tree = host.build_accessibility_tree();
        let sel_cells: Vec<_> = sel_tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Cell)
            .collect();
        assert_eq!(sel_cells[0].1.is_selected(), Some(true));
        assert_eq!(sel_cells[0].1.toggled(), Some(Toggled::True));
        assert_eq!(sel_cells[1].1.is_selected(), Some(false));
        assert_eq!(sel_cells[1].1.toggled(), Some(Toggled::False));

        let _ = host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_090_000_000);
        let space = host.key_event(&key(KEYSYM_SPACE), 1_100_000_000);
        assert_eq!(
            gallery_actions(&space.ops),
            vec![GalleryAction::ToggleSelect { target: alpha.clone() }]
        );
        let esc = host.key_event(&key(KEYSYM_ESCAPE), 1_110_000_000);
        assert_eq!(gallery_actions(&esc.ops), vec![GalleryAction::ToggleSelectMode]);

        view.select_mode = false;
        view.selected.clear();
        view.selected_count = 0;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 1_120_000_000);
        let chrome = ctk::WindowChromeState::default().with_rtl(true);
        host.set_window_chrome(chrome);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_130_000_000);
        let rtl_tree = host.build_accessibility_tree();
        let rtl_cells: Vec<_> = rtl_tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Cell)
            .collect();
        let rtl_x0 = rtl_cells[0].1.bounds().unwrap().x0;
        let rtl_x1 = rtl_cells[1].1.bounds().unwrap().x0;
        assert!(rtl_x0 > rtl_x1, "RTL item 0 ({rtl_x0}) should sit right of item 1 ({rtl_x1})");

        let _ = host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_140_000_000);
        let left_in_rtl = host.key_event(&key(KEYSYM_LEFT), 1_150_000_000);
        assert!(left_in_rtl.consumed);
        let esc_return = host.key_event(&key(KEYSYM_ESCAPE), 1_155_000_000);
        assert_eq!(gallery_actions(&esc_return.ops), vec![GalleryAction::ReturnToCanvas]);
        let rtl_enter = host.key_event(&key(KEYSYM_RETURN), 1_160_000_000);
        assert_eq!(
            gallery_actions(&rtl_enter.ops),
            vec![GalleryAction::OpenDrawing { target: beta }]
        );
    }

    #[test]
    fn importable_tile_imports_when_activated_and_never_renames_deletes_or_selects() {
        layer_ui_kit::CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let target = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("Harbour.psd".into()) };
        let mut view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![
                sample_drawing("Alpha", false, false),
                GalleryItem::Importable(layer_ui::gallery::GalleryImportable {
                    id: target.clone(),
                    stack: None,
                    modified_ms: 1_700_000_000_000,
                    bytes: 4096,
                    cloud: CloudState::Local,
                    preview_size: None,
                }),
            ],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        for dark in [false, true] {
            let built = host.build_scene(viewport, 1.0, Some(dark), 1_000_000_000);
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "PSD")));
        }
        let tree = host.build_accessibility_tree();
        let cells: Vec<_> = tree.nodes.iter().filter(|(_, node)| node.role() == Role::Cell).collect();
        assert_eq!(cells[1].1.label(), Some("Harbour.psd, file to import"));

        let _ = host.key_event(&key(KEYSYM_RIGHT), 1_010_000_000);
        let enter = host.key_event(&key(KEYSYM_RETURN), 1_020_000_000);
        assert_eq!(gallery_actions(&enter.ops), vec![GalleryAction::ImportFile { target: target.clone() }]);
        assert!(gallery_actions(&host.key_event(&key(KEYSYM_F2), 1_030_000_000).ops).is_empty());
        assert!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 1_040_000_000).ops).is_empty());

        view.select_mode = true;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 1_050_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_060_000_000);
        assert!(gallery_actions(&host.key_event(&key(KEYSYM_SPACE), 1_070_000_000).ops).is_empty());
        assert!(gallery_actions(&host.key_event(&key(KEYSYM_RETURN), 1_080_000_000).ops).is_empty());
    }

    #[test]
    fn delete_key_sends_delete_selected_whenever_a_selection_exists_and_keeps_focus_fallback() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(2);
        view.items.push(studies_stack(0));
        view.selected_folders = BTreeSet::from(["Studies".to_owned()]);
        view.selected_count = 1;
        let mut host = gallery_host(viewport, view.clone());
        let base = (**host.snapshot().unwrap()).clone();
        let push = |host: &mut WorkspaceHost, view: &GalleryView, t: u64| {
            host.update_snapshot(gallery_snapshot(&base, view.clone()), t);
            let _ = host.build_scene(viewport, 1.0, Some(false), t + 1);
        };
        assert_eq!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 2_010_000_000).ops), vec![GalleryAction::DeleteSelected]);

        let _ = host.key_event(&key(KEYSYM_RIGHT), 2_020_000_000);
        let _ = host.key_event(&key(KEYSYM_LEFT), 2_030_000_000);
        view.selected = BTreeSet::from([sample_ref("D1")]);
        view.selected_count = 2;
        push(&mut host, &view, 2_040_000_000);
        assert_eq!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 2_060_000_000).ops), vec![GalleryAction::DeleteSelected]);

        view.selected.clear();
        view.selected_folders.clear();
        view.selected_count = 0;
        push(&mut host, &view, 2_070_000_000);
        assert_eq!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 2_090_000_000).ops), vec![GalleryAction::Delete { targets: vec![sample_ref("D0")] }]);

        view.route = GalleryRoute::Trash;
        view.items.pop();
        view.selected = BTreeSet::from([sample_ref("D1")]);
        view.selected_count = 1;
        push(&mut host, &view, 2_100_000_000);
        assert_eq!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 2_120_000_000).ops), vec![GalleryAction::DeleteSelected]);

        view.selected.clear();
        view.selected_count = 0;
        push(&mut host, &view, 2_130_000_000);
        let _ = host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 2_145_000_000);
        assert_eq!(gallery_actions(&host.key_event(&key(KEYSYM_DELETE), 2_150_000_000).ops), vec![GalleryAction::DeletePermanently { targets: vec![sample_ref("D0")] }]);
    }

    fn switch_sample(host: &WorkspaceHost, now_ns: u64) -> ctk::ScreenSwitchSample {
        host.screen_switch()
            .sample(now_ns, layer_ui_kit::CAPY_METRICS.motion.shared_element())
    }

    #[test]
    fn transitions_cross_fade_screens_with_the_flight_and_hide_live_canvas() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let alpha = sample_ref("Alpha");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            active_paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        assert!(!host.is_gallery_settled());

        let close_start = 2_000_000_000u64;
        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), close_start);
        let mut previous = switch_sample(&host, close_start);
        for ms in [0u64, 50, 99, 100, 110, 120, 180, 240, 400, 500, 520] {
            let t = close_start + ms * 1_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(true), t);
            let s = switch_sample(&host, t);
            assert!(
                s.secondary_opacity >= previous.secondary_opacity && s.primary_chrome_opacity <= previous.primary_chrome_opacity,
                "close at {ms}ms must cross-fade canvas chrome into the gallery: {previous:?} to {s:?}"
            );
            previous = s;
            assert!(s.hide_live_canvas, "close at {ms}ms must keep live canvas hidden: {s:?}");
            assert_eq!(host.is_gallery_settled(), !s.active, "close at {ms}ms covers canvas only once landed");
            if ms < 500 {
                assert!(s.hero_rect.is_some(), "close at {ms}ms must target real tile hero: {s:?}");
            }
        }
        assert!(host.is_gallery_settled());

        let open_start = 3_000_000_000u64;
        let mut closed_item = sample_drawing("Alpha", false, false);
        if let GalleryItem::Drawing(d) = &mut closed_item {
            d.open_tab = None;
        }
        view.items = vec![closed_item];
        view.screen = ScreenMode::Canvas;
        host.update_snapshot(gallery_snapshot(&base, view), open_start);
        let hero_backings = |built: &crate::BuiltScene, hero: ctk_scene::Rect| built.scene.display_list.commands.iter()
            .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, .. } if *rect == hero))
            .count();
        let mut previous = switch_sample(&host, open_start);
        for ms in [0u64, 50, 99, 100, 110, 120, 180, 240, 400, 520, 560, 1_500, 3_400, 3_600, 4_800] {
            let t = open_start + ms * 1_000_000;
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            let s = switch_sample(&host, t);
            if let Some(hero) = s.hero_rect.filter(|_| s.hero_opacity > 0.0) {
                assert_eq!(hero_backings(&built, hero), 1, "open at {ms}ms backs the preview with paper while the canvas is hidden");
            }
            assert!(
                s.secondary_opacity <= previous.secondary_opacity && s.primary_chrome_opacity >= previous.primary_chrome_opacity,
                "open at {ms}ms must cross-fade the gallery into canvas chrome: {previous:?} to {s:?}"
            );
            previous = s;
            assert!(
                s.hide_live_canvas,
                "open at {ms}ms must keep live canvas hidden until CanvasReady: {s:?}"
            );
            assert!(!host.is_gallery_settled(), "open at {ms}ms must lose settled coverage immediately");
        }
        let ready_t = open_start + 5_000_000_000;
        assert!(ready_canvas(&mut host, ready_t));
        let glide_ns = layer_ui_kit::CAPY_METRICS.motion.shared_element().retarget_glide.as_nanos() as u64;
        let _ = host.build_scene(viewport, 1.0, Some(true), ready_t + glide_ns);
        let fade_t = ready_t + glide_ns + 40_000_000;
        let built = host.build_scene(viewport, 1.0, Some(true), fade_t);
        let fade = switch_sample(&host, fade_t);
        assert!(!fade.hide_live_canvas, "late CanvasReady uncovers live canvas during cross-fade");
        assert!(!host.is_gallery_settled(), "reveal cross-fade never claims settled Gallery coverage");
        assert!(fade.hero_opacity > 0.0 && fade.hero_opacity < 1.0);
        assert_eq!(hero_backings(&built, fade.hero_rect.expect("fading preview")), 0,
            "a dissolving preview fades as one image over the canvas, never over its own paper");
    }

    #[test]
    fn every_drawing_control_fades_with_the_flight_including_toolbars_kept_in_zen() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        for zen in [false, true] {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            if zen {
                let layout = &session.state().workspace.layout;
                let bar = layout.panels.iter().map(|panel| panel.id)
                    .find(|&id| id.kind() == layer_ui::PanelKind::Tiles && layout.panel_group(id).is_some()).unwrap();
                let keep = session.context_menu(layer_ui::ContextTarget::Ribbon { panel: bar }).unwrap().sections.into_iter().flatten()
                    .find(|item| item.label == "Show in Zen mode").unwrap().action.unwrap();
                session.dispatch(keep).unwrap();
                session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ZenMode }).unwrap();
            }
            let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
            let mut view = GalleryView {
                screen: ScreenMode::Canvas,
                items: vec![sample_drawing("Alpha", true, false)],
                active_drawing: Some(sample_ref("Alpha")),
                active_canvas_size: Some([1920, 1080]),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
            for (screen, start) in [(ScreenMode::Gallery, 2_000_000_000u64), (ScreenMode::Canvas, 4_000_000_000)] {
                view.screen = screen;
                host.update_snapshot(gallery_snapshot(&base, view.clone()), start);
                for ms in [60u64, 93, 135, 180] {
                    let t = start + ms * 1_000_000;
                    let scene = host.build_scene(viewport, 1.0, Some(true), t).scene;
                    let shown = switch_sample(&host, t);
                    assert!(!host.is_gallery_settled(), "zen={zen} {screen:?} +{ms}ms: in-flight frames never cover canvas");
                    let commands = &scene.display_list.commands;
                    let picture = commands.iter()
                        .rposition(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, .. } if Some(*rect) == shown.hero_rect))
                        .expect("the flying picture's paper");
                    let controls: Vec<f32> = commands[picture + 1..].iter().map(|cmd| scene.effects.effective_opacity(cmd.effect())).collect();
                    let brightest = controls.iter().copied().fold(0.0, f32::max);
                    assert!((brightest - shown.primary_chrome_opacity).abs() < 1e-4,
                        "zen={zen} {screen:?} +{ms}ms: {} controls reach {brightest} while the flight fades them to {}", controls.len(), shown.primary_chrome_opacity);
                }
                let _ = host.build_scene(viewport, 1.0, Some(true), start + 1_500_000_000);
                assert_eq!(host.is_gallery_settled(), screen == ScreenMode::Gallery);
            }
        }
    }

    #[test]
    fn close_waits_for_the_drawings_picture_and_never_flies_its_stale_thumbnail() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            active_paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let stale_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let whole_slot = crate::textures::TextureNamespace::TransitionHero.texture(1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_gallery_thumb(super::gallery_thumb_key(&alpha), 1, stale_thumb, [1920, 1080]);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let hero_images = |built: &crate::BuiltScene, hero: ctk_scene::Rect| built.scene.display_list.commands.iter()
            .filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { texture_id, clip: Some(clip), .. }
                    if built.scene.clips.get(*clip).is_some_and(|c| c.rect == hero) =>
                {
                    Some(*texture_id)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        let close_start = 2_000_000_000u64;
        let close_serial = next_test_serial();
        view.screen = ScreenMode::Gallery;
        view.flight = Some(GalleryFlight {
            serial: close_serial,
            dispatch_seq: None,
            direction: GalleryFlightDirection::Close,
            target: GalleryFlightTarget::Card(test_drawing_key(&alpha)),
            phase: GalleryFlightPhase::Adopted,
            whole: None,
            capture_pending: true,
            canvas_size: view.active_canvas_size,
            paper_color: view.active_paper_color,
            instance: None,
            ready: false,
            interrupted: false,
        });
        host.update_snapshot(gallery_snapshot(&base, view.clone()), close_start);
        for ms in [0u64, 16, 33] {
            let t = close_start + ms * 1_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(true), t);
            let s = switch_sample(&host, t);
            assert!(s.active && s.hero_rect.is_none() && !s.hide_live_canvas && !s.show_secondary, "{ms}ms: the canvas stays put until its picture is ready: {s:?}");
            assert!(!host.is_gallery_settled(), "{ms}ms: close wait keeps live canvas uncovered");
        }

        let ready = close_start + 40_000_000;
        if let Some(flight) = view.flight.as_mut() {
            flight.whole = Some(whole_slot);
            flight.capture_pending = false;
        }
        host.update_snapshot(gallery_snapshot(&base, view), ready);
        for ms in [0u64, 16, 100, 200] {
            let t = ready + ms * 1_000_000;
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            let s = switch_sample(&host, t);
            let hero = s.hero_rect.expect("the drawing flies home");
            assert!(s.hide_live_canvas, "{ms}ms: {s:?}");
            assert!(!host.is_gallery_settled(), "{ms}ms: closing flight keeps live canvas uncovered");
            let images = hero_images(&built, hero);
            assert!(
                !images.is_empty() && images.iter().all(|&id| id == whole_slot),
                "{ms}ms: transition pictures must show only the drawing's current picture: {images:?}"
            );
            if ms == 0 {
                assert_eq!(s.hero_progress, 0.0, "the flight starts from the canvas once the picture is ready");
            }
        }
    }

    #[test]
    fn cold_open_flight_glides_from_the_stand_in_to_the_loaded_canvas() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let mut closed_item = sample_drawing("Alpha", false, false);
        if let GalleryItem::Drawing(d) = &mut closed_item {
            d.open_tab = None;
        }
        let mut view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![closed_item],
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);

        let open_start = 3_000_000_000u64;
        view.screen = ScreenMode::Canvas;
        view.active_drawing = Some(sample_ref("Alpha"));
        view.active_canvas_size = Some([1920, 1080]);
        let opened_snap = gallery_snapshot(&base, view);
        host.update_snapshot(opened_snap.clone(), open_start);
        let hold_t = open_start + 700_000_000;
        let _ = host.build_scene(viewport, 1.0, Some(true), hold_t);
        let stand_in = switch_sample(&host, hold_t).hero_rect.expect("stand-in holds until the document loads");

        let mut loaded = (*opened_snap).clone();
        loaded.camera = layer_ui::Camera::new([1920, 1080], [1440, 900]).into();
        host.update_snapshot(Arc::new(loaded), hold_t);
        assert!(ready_canvas(&mut host, hold_t));

        let motion = layer_ui_kit::CAPY_METRICS.motion.shared_element();
        let landed = switch_sample(&host, hold_t + motion.retarget_glide.as_nanos() as u64).hero_rect.expect("flight lands on the loaded canvas");
        let travel = (landed.width - stand_in.width).abs();
        assert!(travel > 50.0, "the loaded canvas must differ from the stand-in for this test: {stand_in:?} vs {landed:?}");

        let at_ready = switch_sample(&host, hold_t);
        assert!((at_ready.hero_rect.unwrap().width - stand_in.width).abs() < 0.5, "retargeting starts from the displayed rect");
        let mut previous = stand_in.width;
        for ms in [8u64, 16, 32, 64, 96, 128, 160] {
            let t = hold_t + ms * 1_000_000;
            let sample = switch_sample(&host, t);
            let width = sample.hero_rect.expect("hero stays up while it glides").width;
            assert!((width - previous).abs() <= travel * 0.5, "hero jumped {previous} to {width} at +{ms}ms toward {landed:?}");
            assert!(sample.hide_live_canvas || ms == 160, "live canvas stays hidden until the hero arrives: +{ms}ms {sample:?}");
            previous = width;
        }
    }

    #[test]
    fn an_opened_drawing_flies_straight_to_where_it_lands() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let platform = Platform::Web;
        let cases = [
            (WorkspacePreset::Painter, [1280.0_f32, 800.0_f32], 2.0_f32, [1920, 1080]),
            (WorkspacePreset::Painter, [1280.0, 800.0], 2.0, [1536, 2048]),
            (WorkspacePreset::Painter, [400.0, 860.0], 3.0, [1920, 1080]),
            (WorkspacePreset::Illustrator, [1280.0, 800.0], 2.0, [1920, 1080]),
            (WorkspacePreset::Photographer, [1440.0, 900.0], 1.0, [1536, 2048]),
        ];
        let beta = sample_ref("Beta");
        let edges = |pose: ctk::HeroPose| [pose.rect.x, pose.rect.y, pose.rect.max_x(), pose.rect.max_y(), pose.degrees];
        let turned_view = [CommandId::ZoomIn, CommandId::ZoomIn, CommandId::RotateRight, CommandId::FlipHorizontal];
        let period = 16_666_667u64;
        let flight_ns = layer_ui_kit::CAPY_METRICS.motion.shared_element().open.as_nanos() as u64;
        for (preset, viewport, scale, size) in cases {
            for (turned_drawing_behind, still_open) in [(false, false), (true, false), (true, true)] {
                let case = format!("{preset:?} {viewport:?}@{scale} {size:?} turned drawing behind: {turned_drawing_behind}, still open: {still_open}");
                let mut window = test_session_with_preset(platform, viewport.map(|v| (v * scale).round() as u32), preset);
                let mut base = apply_host_measurements(&mut window, viewport, scale, 1);
                let mut beta_item = sample_drawing("Beta", false, false);
                if let GalleryItem::Drawing(d) = &mut beta_item {
                    d.canvas_size = Some(size);
                }
                let mut view = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![beta_item], ..GalleryView::default() };
                if turned_drawing_behind {
                    for command in turned_view {
                        window.dispatch(UiAction::Invoke { command }).unwrap();
                    }
                    base = snap_from(&mut window, Some(&base), 3);
                    assert!(base.camera.rotation != 0.0 && base.camera.flipped[0], "{case}");
                    view.items.insert(0, sample_drawing("Alpha", true, false));
                    view.active_drawing = Some(sample_ref("Alpha"));
                    view.active_canvas_size = Some(window.engine().document().composition().size);
                    view.can_return_to_canvas = true;
                }
                let mut opened_session = test_opened_drawing(&window, size);
                if still_open {
                    for command in turned_view {
                        opened_session.dispatch(UiAction::Invoke { command }).unwrap();
                    }
                    if let Some(GalleryItem::Drawing(d)) = view.items.last_mut() {
                        d.open_tab = Some(2);
                    }
                    view.parked_views.insert(test_drawing_key(&beta), opened_session.parked_view().unwrap());
                }
                let opened = snap_from(&mut opened_session, Some(&base), 4);
                assert_eq!(opened.camera.rotation != 0.0, still_open, "{case}");
                let lands = layer_ui_kit::components::gallery::canvas_hero_bounds(
                    ctk_scene::Rect::from_size(viewport), viewport, scale, Some(size), Some(&opened.camera)).hero_pose();

                let beta_index = view.items.len() - 1;
                let mut host = WorkspaceHost::with_platform(platform);
                host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
                let frame = |host: &mut WorkspaceHost, at: u64| {
                    host.note_animation_tick();
                    let _ = host.build_scene(viewport, scale, Some(true), at);
                    switch_sample(host, at).hero_pose()
                };
                let _ = frame(&mut host, 1_000_000_000);
                let tap_at = 2_000_000_000u64;
                let tile = gallery_part_rect(&host, item_part(&host, beta_index));
                let out = host.pointer_click(rect_center(tile), viewport, tap_at);
                assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::OpenDrawing { target: beta.clone() }], "{case}");
                owner_answers(&mut host, &base, GalleryView { opening: Some(beta.clone()), ..view.clone() }, tap_at + 4_000_000);

                let loaded_at = tap_at + 700_000_000;
                let ready_at = loaded_at + 100_000_000;
                let mut loaded_view = view.clone();
                loaded_view.screen = ScreenMode::Canvas;
                loaded_view.active_drawing = Some(beta.clone());
                loaded_view.active_canvas_size = Some(size);
                if let Some(GalleryItem::Drawing(d)) = loaded_view.items.last_mut() {
                    d.open_tab = Some(2);
                }
                let mut landed = Vec::new();
                for n in 1..120u64 {
                    let at = tap_at + n * period;
                    if (at - period..at).contains(&loaded_at) {
                        owner_answers(&mut host, &opened, loaded_view.clone(), at);
                    }
                    if (at - period..at).contains(&ready_at) {
                        ready_canvas(&mut host, at);
                    }
                    let Some(pose) = frame(&mut host, at) else { break };
                    if at >= tap_at + flight_ns + 2 * period {
                        landed.push((at - tap_at, pose));
                    }
                }
                assert!(landed.last().is_some_and(|(elapsed, _)| tap_at + elapsed > ready_at), "{case}: the drawing stays up until it is ready: {landed:?}");
                for (elapsed, pose) in landed {
                    assert!(
                        edges(pose).into_iter().zip(edges(lands)).all(|(a, b)| (a - b).abs() <= 0.5),
                        "{case}: {}ms after the tap the drawing shows at {pose:?}, but it opens at {lands:?}", elapsed / 1_000_000
                    );
                }
            }
        }
    }

    #[test]
    fn gallery_open_zoom_ends_at_settled_camera_rotation_for_rotated_view_and_quarter_turned_display() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let image_corners = |rect: ctk_scene::Rect, rotation: ctk_scene::Rotation| {
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            [
                [rect.x, rect.y],
                [rect.max_x(), rect.y],
                [rect.max_x(), rect.max_y()],
                [rect.x, rect.max_y()],
            ]
            .map(|corner| rotation.about(corner, center))
        };
        let camera_corners = |camera: &layer_ui::Camera, doc: [u32; 2], scale: f32| {
            let [a, b, c, d, tx, ty] = camera.document_to_surface();
            let (w, h) = (doc[0] as f32, doc[1] as f32);
            [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
                .map(|[x, y]| [(a * x + c * y + tx) / scale, (b * x + d * y + ty) / scale])
        };
        let corners_close = |actual: [[f32; 2]; 4], expected: [[f32; 2]; 4]| {
            actual.into_iter().zip(expected).all(|(a, e)| (a[0] - e[0]).abs() <= 0.5 && (a[1] - e[1]).abs() <= 0.5)
        };
        let period = 16_666_667u64;
        let doc = [1000u32, 1500u32];

        let run_case = |label: &str, platform: Platform, viewport: [f32; 2], scale: f32,
                        base: &UiSnapshot, item_index: usize, target: GalleryRef, view: GalleryView,
                        loaded_base: &UiSnapshot, delayed_camera: Option<&UiSnapshot>| {
            let thumb = crate::textures::TextureNamespace::GalleryThumb.texture(41);
            let mut host = WorkspaceHost::with_platform(platform);
            host.set_gallery_thumb(super::gallery_thumb_key(&target), sample_thumb_stamp(), thumb, doc);
            host.update_snapshot(gallery_snapshot(base, view.clone()), 0);
            let _ = host.build_scene(viewport, scale, Some(true), 1_000_000_000);

            let tap_at = 2_000_000_000u64;
            let tile = gallery_part_rect(&host, item_part(&host, item_index));
            let out = host.pointer_click(rect_center(tile), viewport, tap_at);
            assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::OpenDrawing { target: target.clone() }], "{label}");

            let mut canvas_view = view.clone();
            canvas_view.screen = ScreenMode::Canvas;
            canvas_view.active_drawing = Some(target.clone());
            canvas_view.active_canvas_size = Some(doc);
            let settled_camera = delayed_camera.unwrap_or(loaded_base).camera.as_ref();

            let mut saw_mid_rotation = false;
            let mut last_hero: Option<(ctk_scene::Rect, ctk_scene::Rotation, Option<ctk_scene::ClipId>)> = None;
            for n in 1..120u64 {
                let at = tap_at + n * period;
                if n == 1 {
                    owner_answers(&mut host, loaded_base, canvas_view.clone(), at);
                }
                if n == 2 && let Some(updated) = delayed_camera {
                    owner_answers(&mut host, updated, canvas_view.clone(), at);
                }
                if n == 6 {
                    ready_canvas(&mut host, at);
                }
                host.note_animation_tick();
                let built = host.build_scene(viewport, scale, Some(true), at);
                let sample = switch_sample(&host, at);
                if let Some((rect, rotation, clip)) = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    ctk_scene::DrawCmd::Image { texture_id, rect, rotation, clip, .. } if texture_id == thumb => Some((rect, rotation, clip)),
                    _ => None,
                }) {
                    if sample.hero_progress > 0.1 && sample.hero_progress < 0.9
                        && rotation != ctk_scene::Rotation::IDENTITY
                        && rotation != ctk_scene::Rotation::degrees(settled_camera.rotation.to_degrees())
                    {
                        saw_mid_rotation = true;
                    }
                    if sample.hero_opacity > 0.0 && sample.hero_progress == 0.0 {
                        last_hero = Some((rect, rotation, clip));
                    }
                }
                if !sample.active {
                    break;
                }
            }
            let (rect, rotation, clip) = last_hero.expect("sampled last transition frame");
            let actual = image_corners(rect, rotation);
            let expected = camera_corners(settled_camera, doc, scale);
            assert!(
                corners_close(actual, expected),
                "{label}: last frame {rect:?} {rotation:?} lands at {actual:?}, settled camera lands at {expected:?}"
            );
            assert_eq!(clip, None, "{label}: rotated transition hero must not clip its corners to an axis-aligned box");
            assert!(saw_mid_rotation, "{label}: open zoom must interpolate rotation mid-flight");
        };

        let make_drawing = |name: &str, tab: u64| {
            let mut item = sample_drawing(name, true, false);
            if let GalleryItem::Drawing(d) = &mut item {
                d.canvas_size = Some(doc);
                d.open_tab = Some(tab);
            }
            item
        };

        for (label, platform, preset, viewport, scale, angle_deg) in [
            ("web phone rotated view", Platform::Web, WorkspacePreset::Painter, [390.0_f32, 844.0_f32], 2.0_f32, 35.0_f32),
            ("desktop rotated view", Platform::Gtk, WorkspacePreset::Illustrator, [1280.0_f32, 800.0_f32], 1.0_f32, -52.0_f32),
        ] {
            let physical = viewport.map(|v| (v * scale).round() as u32);
            let window = test_session_with_preset(platform, physical, preset);
            let mut session = test_opened_drawing(&window, doc);
            let _ = apply_host_measurements(&mut session, viewport, scale, 1);
            session.dispatch(UiAction::SetRotation { rotation: angle_deg.to_radians() }).unwrap();
            let base = snap_from(&mut session, None, 3);
            let alpha = sample_ref("Alpha");
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                items: vec![make_drawing("Alpha", 1)],
                active_drawing: Some(alpha.clone()),
                active_canvas_size: Some(doc),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            run_case(label, platform, viewport, scale, &base, 0, alpha, view, &base, None);
        }

        {
            let (portrait, landscape, scale) = ([390.0_f32, 844.0_f32], [844.0_f32, 390.0_f32], 2.0_f32);
            let window = test_session_with_preset(Platform::Web, [780, 1688], WorkspacePreset::Painter);
            let mut session = test_opened_drawing(&window, doc);
            let _ = apply_host_measurements(&mut session, portrait, scale, 1);
            session.set_viewport_rotated(landscape, [1688, 780], 1).unwrap();
            let rotated = apply_host_measurements(&mut session, landscape, scale, 2);
            assert!((rotated.camera.rotation + std::f32::consts::FRAC_PI_2).abs() < 1.0e-4, "{:?}", rotated.camera);
            let alpha = sample_ref("Alpha");
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                items: vec![make_drawing("Alpha", 1)],
                active_drawing: Some(alpha.clone()),
                active_canvas_size: Some(doc),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            run_case("web phone quarter-turned display", Platform::Web, landscape, scale, &rotated, 0, alpha, view, &rotated, None);
        }

        {
            let (viewport, scale) = ([390.0_f32, 844.0_f32], 2.0_f32);
            let window = test_session_with_preset(Platform::Web, [780, 1688], WorkspacePreset::Painter);
            let mut session_a = test_opened_drawing(&window, doc);
            let base_a = apply_host_measurements(&mut session_a, viewport, scale, 1);
            let mut session_b = test_opened_drawing(&window, doc);
            let _ = apply_host_measurements(&mut session_b, viewport, scale, 1);
            session_b.dispatch(UiAction::SetRotation { rotation: 42.0_f32.to_radians() }).unwrap();
            let base_b = snap_from(&mut session_b, None, 3);
            let alpha = sample_ref("Alpha");
            let beta = sample_ref("Beta");
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                items: vec![make_drawing("Alpha", 1), make_drawing("Beta", 2)],
                active_drawing: Some(alpha),
                active_canvas_size: Some(doc),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            run_case("web phone background rotated tab", Platform::Web, viewport, scale, &base_a, 1, beta, view, &base_a, Some(&base_b));
        }

        {
            let (portrait, landscape, scale) = ([390.0_f32, 844.0_f32], [844.0_f32, 390.0_f32], 2.0_f32);
            let window = test_session_with_preset(Platform::Web, [780, 1688], WorkspacePreset::Painter);
            let mut session = test_opened_drawing(&window, doc);
            let before = apply_host_measurements(&mut session, portrait, scale, 1);
            session.set_viewport_rotated(landscape, [1688, 780], 1).unwrap();
            let after = apply_host_measurements(&mut session, landscape, scale, 2);
            let alpha = sample_ref("Alpha");
            let thumb = crate::textures::TextureNamespace::GalleryThumb.texture(42);
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                items: vec![make_drawing("Alpha", 1)],
                active_drawing: Some(alpha.clone()),
                active_canvas_size: Some(doc),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            let mut host = WorkspaceHost::with_platform(Platform::Web);
            host.set_gallery_thumb(super::gallery_thumb_key(&alpha), sample_thumb_stamp(), thumb, doc);
            host.update_snapshot(gallery_snapshot(&before, view.clone()), 0);
            let _ = host.build_scene(portrait, scale, Some(true), 1_000_000_000);
            let tap_at = 2_000_000_000u64;
            let tile = gallery_part_rect(&host, item_part(&host, 0));
            let _ = host.pointer_click(rect_center(tile), portrait, tap_at);
            let mut canvas_view = view;
            canvas_view.screen = ScreenMode::Canvas;
            let mut last_hero: Option<(ctk_scene::Rect, ctk_scene::Rotation)> = None;
            for n in 1..120u64 {
                let at = tap_at + n * period;
                if n == 1 {
                    owner_answers(&mut host, &before, canvas_view.clone(), at);
                }
                if n == 3 {
                    owner_answers(&mut host, &after, canvas_view.clone(), at);
                }
                if n == 6 {
                    ready_canvas(&mut host, at);
                }
                let vp = if n >= 3 { landscape } else { portrait };
                host.note_animation_tick();
                let built = host.build_scene(vp, scale, Some(true), at);
                let sample = switch_sample(&host, at);
                if sample.hero_opacity > 0.0 && sample.hero_progress == 0.0
                    && let Some(found) = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                        ctk_scene::DrawCmd::Image { texture_id, rect, rotation, .. } if texture_id == thumb => Some((rect, rotation)),
                        _ => None,
                    })
                {
                    last_hero = Some(found);
                }
                if !sample.active {
                    break;
                }
            }
            let (rect, rotation) = last_hero.expect("mid-flight display rotation last frame");
            let actual = image_corners(rect, rotation);
            let expected = camera_corners(&after.camera, doc, scale);
            assert!(
                corners_close(actual, expected),
                "web phone mid-flight quarter-turn: last frame {rect:?} {rotation:?} lands at {actual:?}, settled camera lands at {expected:?}"
            );
        }
    }

    #[test]
    fn cold_open_shows_the_tile_thumbnail_on_its_first_frame_however_late_it_is_built() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let mut closed_item = sample_drawing("Alpha", false, false);
        if let GalleryItem::Drawing(d) = &mut closed_item {
            d.open_tab = None;
        }
        let mut view = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![closed_item], ..GalleryView::default() };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        host.set_gallery_thumb(crate::textures::gallery_thumb_key(&alpha), sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        host.note_animation_tick();
        let tile = gallery_part_rect(&host, item_part(&host, 0));

        let open_start = 2_000_000_000u64;
        view.screen = ScreenMode::Canvas;
        view.active_drawing = Some(alpha);
        view.active_canvas_size = Some([1920, 1080]);
        host.update_snapshot(gallery_snapshot(&base, view), open_start);
        let first_ns = open_start + 170_000_000;
        let built = host.build_scene(viewport, 1.0, Some(true), first_ns);
        let thumbnails: Vec<ctk_scene::Rect> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            ctk_scene::DrawCmd::Image { texture_id, rect, .. } if *texture_id == alpha_thumb => Some(*rect),
            _ => None,
        }).filter(|rect| tile.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])).collect();
        assert_eq!(thumbnails.len(), 1, "the hero shows the tile's thumbnail in place of the tile: {tile:?} {thumbnails:?}");
        let first = switch_sample(&host, first_ns);
        assert!(first.hides_tile && first.hero_progress > 0.95 && first.hero_progress < 1.0, "{first:?}");

        let stalled_ns = first_ns + 170_000_000;
        host.note_animation_tick();
        let _ = host.build_scene(viewport, 1.0, Some(true), stalled_ns);
        let next = switch_sample(&host, stalled_ns);
        assert!(next.hero_progress > 0.7 && next.hero_progress < first.hero_progress, "a stalled frame advances the flight one clamped step: {next:?}");
    }

    #[test]
    fn create_flies_paper_stand_in_at_document_aspect_without_stale_texture() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let pending = GalleryRef::pending(FolderId::primary(), DrawingKey::new(2).unwrap());
        let pending_tile = GalleryItem::Drawing(GalleryDrawing {
            id: pending.clone(),
            name: "Untitled 1".into(),
            stack: None,
            canvas_size: Some([800, 1200]),
            modified_ms: 1_700_000_000_000,
            bytes: 0,
            open_tab: Some(2),
            on_this_device: false,
            cloud: CloudState::Local,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        });

        let mut view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false)],
            flight: Some(GalleryFlight {
                serial: next_test_serial(),
                dispatch_seq: None,
                direction: GalleryFlightDirection::Close,
                target: GalleryFlightTarget::Card(test_drawing_key(&sample_ref("Alpha"))),
                phase: GalleryFlightPhase::Adopted,
                whole: Some(crate::textures::TextureNamespace::TransitionHero.texture(1)),
                capture_pending: false,
                canvas_size: Some([1920, 1080]),
                paper_color: None,
                instance: None,
                ready: false,
                interrupted: false,
            }),
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);

        let create_start = 2_000_000_000u64;
        view.screen = ScreenMode::Canvas;
        view.items.insert(0, pending_tile);
        view.active_drawing = Some(pending.clone());
        view.active_canvas_size = Some([800, 1200]);
        view.active_paper_color = Some([0.96, 0.92, 0.84, 1.0]);
        view.flight = Some(GalleryFlight { paper_color: Some([0.96, 0.92, 0.84, 1.0]), ..first_slot_flight(test_drawing_key(&pending), [800, 1200]) });
        host.update_snapshot(gallery_snapshot(&base, view), create_start);
        assert_eq!(host.transition_hero_whole(), None, "create must not reuse a stale texture");

        let _ = host.build_scene(viewport, 1.0, Some(true), create_start);
        let start = switch_sample(&host, create_start);
        let start_rect = start.hero_rect.expect("create stand-in flies from slot 0");
        let start_aspect = start_rect.width / start_rect.height;
        assert!((start_aspect - (800.0 / 1200.0)).abs() < 0.05, "start rect aspect {start_aspect}");
        assert!(start_rect.width < viewport[0] * 0.5, "start rect must be slot 0, not full viewport");

        let hold_t = create_start + 300_000_000;
        let _ = host.build_scene(viewport, 1.0, Some(true), hold_t);
        let hold = switch_sample(&host, hold_t);
        let end_rect = hold.hero_rect.expect("create stand-in holds until CanvasReady");
        let end_aspect = end_rect.width / end_rect.height;
        assert!((end_aspect - (800.0 / 1200.0)).abs() < 0.02, "end rect aspect {end_aspect}");
        assert!(
            end_rect.height <= base.camera.work_area[3] * layer_ui::WORK_AREA_FIT_FRACTION + 0.5,
            "end rect uses fitted margin, not full viewport: {} vs work_area {}",
            end_rect.height,
            base.camera.work_area[3]
        );
        assert!(hold.hide_live_canvas);
    }

    #[test]
    fn a_screen_being_left_takes_no_pointer_and_shows_no_tooltip_until_it_comes_back() {
        use crate::hit::ComponentKey as K;
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 720.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Painter);
        let closed = (*apply_host_measurements(&mut session, viewport, 1.0, 1)).clone();
        let color = session.state().workspace.layout.header.entries()
            .find(|e| matches!(e.item, layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Color })).expect("Sketch shows Color in its title bar").id;
        session.dispatch(UiAction::ActivateHeaderItem { id: color }).unwrap();
        let quiet = (*apply_host_measurements(&mut session, viewport, 1.0, 2)).clone();
        let mut noticed = quiet.clone();
        Arc::make_mut(&mut noticed.host).notice = Some(layer_ui::Notice { id: 17, name: "Notice".into(), text: "Notice text".into(), actions: Vec::new() });
        let drawing = GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(sample_ref("Alpha")),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let gallery = GalleryView { screen: ScreenMode::Gallery, ..drawing.clone() };
        let chrome = |key: &K| !matches!(key, K::Gallery | K::TransitionBackdrop | K::TransitionHero | K::Popups | K::Launch | K::WindowOutline);
        let on_gallery = |key: &K| matches!(key, K::Gallery);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let hover = |host: &mut WorkspaceHost, at: [f32; 2], now: u64| { host.presented_hover(Some((at, mouse, Default::default())), now); };
        let presented_owners = |host: &WorkspaceHost| host.presented_layout().expect("a presented frame").hits.iter_owned().map(|(rect, owner, _)| (*rect, *owner)).collect::<Vec<_>>();
        let present = |host: &mut WorkspaceHost, seq: &mut u64, at: [f32; 2], now: u64| {
            let _ = host.build_scene(viewport, 1.0, Some(true), now);
            *seq += 1;
            host.record_submitted_scene(*seq);
            host.ack_scene_presented(*seq);
            hover(host, at, now);
            host.tick_timers(now);
        };
        let click = |host: &mut WorkspaceHost, target_node, now| {
            let out = host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node, data: None,
            }, now);
            out.consumed || out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(_)))
        };
        let settled = |base: &UiSnapshot, view: &GalleryView| {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_accessibility_active(true);
            host.update_snapshot(gallery_snapshot(base, view.clone()), 0);
            let mut seq = 0;
            present(&mut host, &mut seq, [-1., -1.], 1_000_000_000);
            if view.screen == ScreenMode::Canvas { ready_canvas(&mut host, 1_000_000_000); }
            present(&mut host, &mut seq, [-1., -1.], 1_100_000_000);
            let unhovered = host.cursor_decision();
            (host, seq, unhovered)
        };
        let hoverable = |base: &UiSnapshot, view: &GalleryView, leaving: &dyn Fn(&K) -> bool| {
            let (mut host, mut seq, _) = settled(base, view);
            let owners = presented_owners(&host);
            assert!(owners.iter().any(|(_, key)| leaving(key)), "{:?} takes input when settled", view.screen);
            let mut found: Vec<([f32; 2], K, bool)> = Vec::new();
            for (n, (rect, key)) in owners.into_iter().filter(|(_, key)| leaving(key)).enumerate() {
                let at = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let now = 2_000_000_000 + n as u64 * 2_000_000_000;
                present(&mut host, &mut seq, [-1., -1.], now);
                present(&mut host, &mut seq, at, now + 1_000_000);
                present(&mut host, &mut seq, at, now + 2_000_000 + ctk::TOOLTIP_DELAY_NS);
                let tip = host.active_tooltip_popup().is_some();
                if host.hovered_owner().as_ref() == Some(&key) && !found.iter().any(|(_, k, had)| k == &key && (*had || !tip)) {
                    found.retain(|(_, k, _)| k != &key);
                    found.push((at, key, tip));
                }
            }
            found
        };
        let gallery_button = {
            let (host, ..) = settled(&quiet, &drawing);
            let rect = host.target_rect(crate::TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Gallery })).expect("Painter shows Gallery in its title bar");
            [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]
        };
        for base in [&quiet, &noticed] {
            let noted = base.host.notice.is_some();
            let mut drawing_targets = hoverable(base, &drawing, &chrome);
            let tipped = |key: fn(&K) -> bool| drawing_targets.iter().any(|(_, k, tip)| *tip && key(k));
            assert!(tipped(|k| matches!(k, K::Panel(crate::hit::PanelSlot::Drawer(_), _))) && tipped(|k| matches!(k, K::Header)),
                "the open drawer and the title bar show tooltips: {drawing_targets:?}");
            if !noted {
                let (mut host, mut seq, _) = settled(base, &drawing);
                present(&mut host, &mut seq, gallery_button, 2_000_000_000);
                let key = host.hovered_owner().expect("the Gallery button takes the pointer");
                drawing_targets.insert(0, (gallery_button, key, true));
            }
            let gallery_targets = hoverable(base, &gallery, &on_gallery);
            assert!(!gallery_targets.is_empty(), "the gallery takes the pointer");
            let clickable = |view: &GalleryView| {
                let (mut host, ..) = settled(base, view);
                let nodes: Vec<_> = host.build_accessibility_tree().nodes.into_iter().filter(|(_, node)| node.supports_action(accesskit::Action::Click)).map(|(id, _)| id).collect();
                assert!(nodes.iter().any(|node| click(&mut host, *node, 1_200_000_000)), "{:?} acts on accessibility clicks", view.screen);
                nodes
            };
            let (drawing_clicks, gallery_clicks) = (clickable(&drawing), clickable(&gallery));
            for ((from, to, leaving), (targets, clicks, incoming_clicks)) in [((&drawing, &gallery, &chrome as &dyn Fn(&K) -> bool), (&drawing_targets, &drawing_clicks, &gallery_clicks)), ((&gallery, &drawing, &on_gallery), (&gallery_targets, &gallery_clicks, &drawing_clicks))] {
                for (n, (at, key, tip)) in targets.iter().enumerate() {
                    let press = !noted && n == 0 && from.screen == ScreenMode::Canvas;
                    let (mut host, mut seq, unhovered) = settled(base, from);
                    present(&mut host, &mut seq, *at, 1_200_000_000);
                    present(&mut host, &mut seq, *at, 1_300_000_000 + ctk::TOOLTIP_DELAY_NS);
                    assert_eq!((host.hovered_owner().as_ref(), host.active_tooltip_popup().is_some()), (Some(key), *tip), "{key:?} before the switch");
                    let mut now = 2_000_000_000;
                    if press {
                        let press = |host: &mut WorkspaceHost, phase, now| host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, *at, viewport, now), seq, None);
                        let _ = press(&mut host, ctk::PointerPhase::Down, now);
                        let up = press(&mut host, ctk::PointerPhase::Up, now + 40_000_000);
                        assert!(up.ops.iter().any(|op| matches!(
                            op,
                            AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Gallery { action: GalleryAction::OpenScreen }, .. })
                        )),
                            "the Gallery button asks for the gallery: {:?}", up.ops);
                        now += 80_000_000;
                        present(&mut host, &mut seq, *at, now);
                        assert!(host.active_tooltip_popup().is_none(), "the press closed the tooltip and hovering again arms it");
                        now += ctk::TOOLTIP_DELAY_NS - 1_000_000;
                    }
                    host.update_snapshot(gallery_snapshot(base, to.clone()), now);
                    if to.screen == ScreenMode::Canvas { ready_canvas(&mut host, now); }
                    now += 2_000_000;
                    let check = |host: &WorkspaceHost, when: &str| {
                        assert!(host.active_tooltip_popup().is_none(), "{when}: no tooltip from the leaving screen");
                        assert!(host.hovered_owner().is_none_or(|owner| !leaving(&owner)), "{when}: nothing on the leaving screen is hovered");
                        let tree = host.build_accessibility_tree();
                        assert!(tree.nodes.iter().any(|(id, _)| *id == tree.focus), "{when}: accessibility focus {:?} is in the tree", tree.focus);
                        let leaving_drawing = from.screen == ScreenMode::Canvas && host.screen_switch().is_animating() && when.ends_with("presented");
                        assert!(!leaving_drawing || !tree.nodes.iter().any(|(id, _)| *id == crate::a11y::DRAWING_CANVAS_NODE_ID), "{when}: the leaving drawing is not offered to assistive technology");
                    };
                    for (step, gap) in [16u64, 16, 16, 600].into_iter().cycle().take(16).enumerate() {
                        let frame = format!("{key:?} {:?}->{:?} notice {noted} frame {step}", from.screen, to.screen);
                        host.tick_timers(now);
                        hover(&mut host, *at, now);
                        let _ = host.build_scene(viewport, 1.0, Some(true), now);
                        check(&host, &format!("{frame}, built"));
                        if step == 0 {
                            assert_eq!(host.cursor_decision(), unhovered, "{frame}: the leaving control's cursor goes with it");
                            let leaving_clicks: Vec<_> = clicks.iter().copied().filter(|node| !incoming_clicks.contains(node)).collect();
                            let acted: Vec<_> = leaving_clicks.iter().filter(|node| click(&mut host, **node, now)).collect();
                            assert!(acted.is_empty(), "{frame}: accessibility clicks on the leaving screen do nothing: {acted:?}");
                            let focused = host.focused_a11y_node();
                            for node in leaving_clicks.iter().copied().chain([crate::a11y::DRAWING_CANVAS_NODE_ID].into_iter().filter(|_| from.screen == ScreenMode::Canvas)) {
                                let _ = host.apply_accessibility_action(accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None }, now);
                                assert_eq!(host.focused_a11y_node(), focused, "{frame}: focus can't move onto the leaving screen's {node:?}");
                            }
                        }
                        seq += 1;
                        host.record_submitted_scene(seq);
                        for stall in [gap / 2, gap - 1] {
                            let later = now + stall * 1_000_000;
                            hover(&mut host, [at[0] + 1.0, at[1]], later);
                            host.tick_timers(later);
                            check(&host, &format!("{frame}, {stall} ms into a late presentation"));
                        }
                        now += gap * 1_000_000;
                        host.ack_scene_presented(seq);
                        hover(&mut host, *at, now);
                        if host.screen_switch().is_animating() {
                            let owners = presented_owners(&host);
                            assert!(!owners.iter().any(|(_, owner)| leaving(owner)), "{frame}: the leaving screen publishes no input: {owners:?}");
                        }
                        check(&host, &format!("{frame}, presented"));
                    }
                    assert!(!host.screen_switch().is_animating(), "{key:?}: the switch lands");
                    host.update_snapshot(gallery_snapshot(base, from.clone()), now);
                    if from.screen == ScreenMode::Canvas { ready_canvas(&mut host, now); }
                    for _ in 0..4 {
                        now += 400_000_000;
                        present(&mut host, &mut seq, *at, now);
                    }
                    assert_eq!(host.hovered_owner().as_ref(), Some(key), "{key:?}: back on its screen, it takes the pointer again");
                    assert_eq!(host.active_tooltip_popup().is_some(), *tip, "{key:?}: and shows its tooltip again");
                }
            }
            if !noted {
                let (at, key, _) = drawing_targets.iter().find(|(_, key, tip)| *tip && matches!(key, K::Panel(crate::hit::PanelSlot::Drawer(_), _))).expect("a drawer control with a tooltip");
                let (mut host, mut seq, unhovered) = settled(base, &drawing);
                host.set_reduced_motion(true);
                present(&mut host, &mut seq, *at, 1_200_000_000);
                present(&mut host, &mut seq, *at, 1_300_000_000 + ctk::TOOLTIP_DELAY_NS);
                assert_eq!((host.hovered_owner().as_ref(), host.active_tooltip_popup().is_some()), (Some(key), true), "{key:?} before the switch");
                host.update_snapshot(gallery_snapshot(&closed, gallery.clone()), 2_000_000_000);
                let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000_000);
                assert!(host.active_tooltip_popup().is_none() && host.hovered_owner().is_none_or(|owner| !chrome(&owner)) && host.cursor_decision() == unhovered,
                    "{key:?}: switching without motion while its drawer closes leaves no tooltip, hover or cursor behind");
            }
        }
    }

    #[test]
    fn same_target_mid_transition_press_reverses_smoothly_and_other_target_snaps() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let alpha = sample_ref("Alpha");
        let beta = sample_ref("Beta");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![
                sample_drawing("Alpha", true, false),
                sample_drawing("Beta", false, false),
            ],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let center_of = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let gallery_btn_rect = host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(rect, hit)| {
                matches!(
                    host.latest_layout().parts.panel(*hit),
                    Some((
                        layer_ui::Panel::Commands,
                        crate::panels::PanelPart::ToolbarTile {
                            control: layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Gallery },
                            ..
                        }
                    ))
                )
                .then_some(*rect)
            })
            .expect("Paint commands Gallery tile rect");
        let grid_spec = layer_ui_kit::components::gallery::GalleryLayoutSpec::compute_with_sidebar(
            viewport,
            ctk::EdgeInsets::default(),
            0.0,
            false,
            false,
            false,
            false,
            false,
            2,
            0.0,
        );
        let tile0_rect = grid_spec.cell_rect_in_viewport(0, 0.0);
        let tile0_center = center_of(tile0_rect);
        let tile1_center = center_of(grid_spec.cell_rect_in_viewport(1, 0.0));

        let close_start = 2_000_000_000u64;
        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), close_start);
        let _ = host.build_scene(viewport, 1.0, Some(true), close_start + 60_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        assert!(switch_sample(&host, close_start + 60_000_000).active);

        let down_close = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            tile0_center,
            viewport,
            close_start + 60_000_000,
        );
        let out_down = host.dispatch_pointer_for_scene(down_close, 2, None);
        assert!(out_down.consumed);
        assert!(
            !host.is_gallery_settled(),
            "pressing the leaving tile mid-close must keep the transition active for reversal"
        );
        let _ = host.build_scene(viewport, 1.0, Some(true), close_start + 70_000_000);
        let up_close = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Up,
            tile0_center,
            viewport,
            close_start + 75_000_000,
        );
        let out_up = host.dispatch_pointer_for_scene(up_close, 2, None);
        assert_eq!(
            gallery_actions(&out_up.ops),
            vec![GalleryAction::OpenDrawing { target: alpha.clone() }],
            "tapping the leaving tile mid-close opens it even with an intermediate frame before release"
        );

        let reverse_open_at = close_start + 80_000_000;
        let pre_open_rect = switch_sample(&host, reverse_open_at)
            .hero_rect
            .expect("hero rect right before close->open reversal");
        assert!(
            pre_open_rect.width > tile0_rect.width + 40.0,
            "pre-reversal rect must still be mid-flight above tile0: {pre_open_rect:?} vs {tile0_rect:?}"
        );
        view.screen = ScreenMode::Canvas;
        owner_answers(&mut host, &base, view.clone(), reverse_open_at);
        let at_open_reverse = switch_sample(&host, reverse_open_at)
            .hero_rect
            .expect("hero rect at close->open reversal");
        assert!(
            (at_open_reverse.width - pre_open_rect.width).abs() < 1.0
                && (at_open_reverse.x - pre_open_rect.x).abs() < 1.0
                && (at_open_reverse.y - pre_open_rect.y).abs() < 1.0,
            "close->open reversal must start at the pre-reversal rect: pre={pre_open_rect:?} at={at_open_reverse:?}"
        );
        let after_open = switch_sample(&host, reverse_open_at + 16_000_000);
        assert!(after_open.active && after_open.target == ctk::ScreenTarget::Primary);
        let next_open_rect = after_open.hero_rect.expect("hero rect one frame after close->open reversal");
        assert!(
            next_open_rect.width > tile0_rect.width && next_open_rect.width < viewport[0],
            "one frame after close->open reversal must stay in bounds while decelerating: pre={pre_open_rect:?} next={next_open_rect:?}"
        );
        let settled_open_rect = switch_sample(&host, reverse_open_at + 80_000_000)
            .hero_rect
            .expect("hero rect gliding forward after close->open reversal");
        assert!(
            settled_open_rect.width > pre_open_rect.width && settled_open_rect.width < viewport[0],
            "after turnaround close->open reversal must glide forward toward canvas: pre={pre_open_rect:?} post={settled_open_rect:?}"
        );

        let gallery_btn_center = center_of(gallery_btn_rect);
        let _ = host.build_scene(viewport, 1.0, Some(true), reverse_open_at + 40_000_000);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);

        let ctrl_down = ctk::KeyPress {
            keysym: 0xffe3,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { ctrl: true, ..Default::default() },
        };
        let _ = host.key_press(&ctrl_down, ctk::KeyPhase::Down(None), reverse_open_at + 40_000_000);
        assert!(
            switch_sample(&host, reverse_open_at + 40_000_000).active,
            "pressing bare Control_L mid-open must not snap to full canvas"
        );
        let shift_down = ctk::KeyPress {
            keysym: 0xffe1,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { ctrl: true, shift: true, ..Default::default() },
        };
        let _ = host.key_press(&shift_down, ctk::KeyPhase::Down(None), reverse_open_at + 41_000_000);
        assert!(
            switch_sample(&host, reverse_open_at + 41_000_000).active,
            "pressing bare Shift_L mid-open must not snap to full canvas"
        );
        let gallery_chord = ctk::KeyPress {
            keysym: 0x0047,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { ctrl: true, shift: true, ..Default::default() },
        };
        let _ = host.key_press(&gallery_chord, ctk::KeyPhase::Down(None), reverse_open_at + 42_000_000);
        assert!(
            switch_sample(&host, reverse_open_at + 42_000_000).active,
            "pressing Primary+Shift+G mid-open must keep the transition active for smooth reversal"
        );

        let down_open = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            gallery_btn_center,
            viewport,
            reverse_open_at + 45_000_000,
        );
        let out_open_down = host.dispatch_pointer_for_scene(down_open, 3, None);
        assert!(out_open_down.consumed);
        assert!(
            switch_sample(&host, reverse_open_at + 45_000_000).active,
            "pressing Gallery mid-open must keep the transition active for reversal"
        );
        let _ = host.build_scene(viewport, 1.0, Some(true), reverse_open_at + 50_000_000);
        let up_open = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Up,
            gallery_btn_center,
            viewport,
            reverse_open_at + 55_000_000,
        );
        let out_open_up = host.dispatch_pointer_for_scene(up_open, 3, None);
        let activated_gallery = out_open_up.ops.iter().any(|op| matches!(
            op,
            AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Gallery { action: GalleryAction::OpenScreen }, .. })
        ));
        assert!(activated_gallery, "Gallery press mid-open must reverse to Gallery: {:?}", out_open_up.ops);

        let reverse_close_at = reverse_open_at + 60_000_000;
        let pre_close_rect = switch_sample(&host, reverse_close_at)
            .hero_rect
            .expect("hero rect right before open->close reversal");
        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view), reverse_close_at);
        let at_close_reverse = switch_sample(&host, reverse_close_at)
            .hero_rect
            .expect("hero rect at open->close reversal");
        assert!(
            (at_close_reverse.width - pre_close_rect.width).abs() < 1.0
                && (at_close_reverse.x - pre_close_rect.x).abs() < 1.0
                && (at_close_reverse.y - pre_close_rect.y).abs() < 1.0,
            "open->close reversal must start at the pre-reversal rect: pre={pre_close_rect:?} at={at_close_reverse:?}"
        );
        let after_close = switch_sample(&host, reverse_close_at + 16_000_000);
        assert!(after_close.active && after_close.target == ctk::ScreenTarget::Secondary);
        let next_close_rect = after_close.hero_rect.expect("hero rect one frame after open->close reversal");
        assert!(
            next_close_rect.width > tile0_rect.width && next_close_rect.width < viewport[0],
            "one frame after open->close reversal must stay in bounds while decelerating: pre={pre_close_rect:?} next={next_close_rect:?}"
        );
        let settled_close_rect = switch_sample(&host, reverse_close_at + 80_000_000)
            .hero_rect
            .expect("hero rect gliding back after open->close reversal");
        assert!(
            settled_close_rect.width < pre_close_rect.width && settled_close_rect.width > tile0_rect.width,
            "after turnaround open->close reversal must glide back toward tile0: pre={pre_close_rect:?} post={settled_close_rect:?}"
        );

        let _ = host.build_scene(viewport, 1.0, Some(true), reverse_close_at + 32_000_000);
        host.record_submitted_scene(4);
        host.ack_scene_presented(4);
        let down_other = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            tile1_center,
            viewport,
            reverse_close_at + 32_000_000,
        );
        let out_other_down = host.dispatch_pointer_for_scene(down_other, 4, None);
        assert!(out_other_down.consumed && out_other_down.needs_rebuild);
        assert!(
            host.is_gallery_settled(),
            "pressing a different tile mid-close must snap first"
        );
        let up_other = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Up,
            tile1_center,
            viewport,
            reverse_close_at + 48_000_000,
        );
        let out_other_up = host.dispatch_pointer_for_scene(up_other, 4, None);
        assert_eq!(
            gallery_actions(&out_other_up.ops),
            vec![GalleryAction::OpenDrawing { target: beta }],
            "pressing another tile mid-close opens that tile"
        );
    }

    #[test]
    fn phone_mid_close_tap_on_open_canvas_area_hits_ui_and_opens_tile() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [412.0_f32, 891.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [412, 891], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([412, 549]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let tile0_spec = layer_ui_kit::components::gallery::GalleryLayoutSpec::compute_with_sidebar(
            viewport,
            ctk::EdgeInsets::default(),
            0.0,
            true,
            false,
            false,
            false,
            false,
            1,
            0.0,
        );
        let tile0 = tile0_spec.cell_rect_in_viewport(0, 0.0);
        let tile0_center = [tile0.x + tile0.width * 0.5, tile0.y + tile0.height * 0.5];

        let close_start = 2_000_000_000u64;
        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view), close_start);
        let closing_built = host.build_scene(viewport, 1.0, Some(false), close_start + 60_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        assert!(switch_sample(&host, close_start + 60_000_000).active);
        assert!(
            closing_built.scene.hit_regions.opaque_at(tile0_center),
            "phone mid-close scene must route tile taps to UI rather than canvas"
        );

        let down = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            tile0_center,
            viewport,
            close_start + 60_000_000,
        );
        let out_down = host.dispatch_pointer_for_scene(down, 2, None);
        assert!(out_down.consumed);
        assert!(!host.is_gallery_settled());
        let _ = host.build_scene(viewport, 1.0, Some(false), close_start + 70_000_000);

        let up = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Up,
            tile0_center,
            viewport,
            close_start + 75_000_000,
        );
        let out_up = host.dispatch_pointer_for_scene(up, 2, None);
        assert_eq!(
            gallery_actions(&out_up.ops),
            vec![GalleryAction::OpenDrawing { target: alpha }],
            "phone tap 60ms into close must open that tile"
        );
    }

    #[test]
    fn closing_flight_uses_fresh_slot_zero_rect_instead_of_stale_cached_tile_rect() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let mut base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut cam = (*base.camera).clone();
        cam.zoom = 0.35;
        cam.center_on([960.0, 540.0]);
        Arc::make_mut(&mut base).camera = Arc::new(cam);
        let alpha = sample_ref("Alpha");

        let mut view = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![
                sample_drawing("Gamma", false, false),
                sample_drawing("Beta", false, false),
                sample_drawing("Alpha", true, false),
            ],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let spec = layer_ui_kit::components::gallery::GalleryLayoutSpec::compute_with_sidebar(
            viewport,
            ctk::EdgeInsets::default(),
            0.0,
            false,
            false,
            false,
            false,
            false,
            3,
            0.0,
        );
        let slot0_rect = spec.slot_paper_rect(0, 0.0, Some(1920.0 / 1080.0));
        let slot2_rect = spec.slot_paper_rect(2, 0.0, Some(1920.0 / 1080.0));
        assert!((slot0_rect.x - slot2_rect.x).abs() > 100.0);

        view.screen = ScreenMode::Canvas;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 2_000_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 2_500_000_000);

        view.screen = ScreenMode::Gallery;
        view.items = vec![
            sample_drawing("Alpha", true, false),
            sample_drawing("Gamma", false, false),
            sample_drawing("Beta", false, false),
        ];
        view.active_drawing = Some(alpha);
        let close_start = 3_000_000_000u64;
        host.update_snapshot(gallery_snapshot(&base, view), close_start);
        let near_end = switch_sample(&host, close_start + 480_000_000);
        let hero = near_end.hero_rect.expect("closing hero rect near landing");
        assert!(
            (hero.x - slot0_rect.x).abs() < 8.0 && (hero.y - slot0_rect.y).abs() < 8.0,
            "closing hero must land at fresh slot 0 ({slot0_rect:?}), not stale slot 2 ({slot2_rect:?}); got {hero:?}"
        );
    }

    #[test]
    fn closing_flight_lands_on_the_painted_tile_while_the_sidebar_shifts_the_grid() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            items: vec![
                sample_drawing("Alpha", true, false),
                sample_drawing("Gamma", false, false),
                sample_drawing("Beta", false, false),
            ],
            sidebar: vec![layer_ui::gallery::GallerySidebarEntry {
                label: "Capy Canvas".into(),
                subtitle: None,
                count: None,
                active: true,
                unavailable: false,
                depth: 0,
                kind: layer_ui::gallery::GallerySidebarKind::Location { folder: Some(FolderId::primary()), removable: false },
            }],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000_000);

        view.screen = ScreenMode::Gallery;
        view.items = vec![
            sample_drawing("Gamma", false, false),
            sample_drawing("Beta", false, false),
            sample_drawing("Alpha", true, false),
        ];
        let close_start = 3_000_000_000u64;
        host.update_snapshot(gallery_snapshot(&base, view), close_start);
        let landing = switch_sample(&host, close_start + 480_000_000)
            .hero_rect
            .expect("closing hero rect near landing");

        let _ = host.build_scene(viewport, 1.0, Some(true), close_start + 900_000_000);
        assert!(host.is_gallery_settled());
        let painted = gallery_part_rect(&host, item_part(&host, 2));
        assert!(painted.x >= 240.0, "the open sidebar must shift the grid right of its panel: {painted:?}");
        assert!(
            (landing.x + landing.width * 0.5 - (painted.x + painted.width * 0.5)).abs() < 8.0,
            "closing hero must land on the painted tile {painted:?}; got {landing:?}"
        );
    }

    #[test]
    fn gallery_flights_carry_the_document_switch_without_cross_fading_the_previous_frame() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let gamma = sample_ref("Gamma");
        let items = || {
            vec![
                sample_drawing("Gamma", true, false),
                sample_drawing("Beta", false, false),
                sample_drawing("Alpha", true, false),
            ]
        };
        let sidebar = vec![layer_ui::gallery::GallerySidebarEntry {
            label: "Capy Canvas".into(),
            subtitle: None,
            count: None,
            active: true,
            unavailable: false,
            depth: 0,
            kind: layer_ui::gallery::GallerySidebarKind::Location { folder: Some(FolderId::primary()), removable: false },
        }];
        let snapshot = |screen: ScreenMode, active: &GalleryRef| {
            let view = GalleryView {
                screen,
                items: items(),
                sidebar: sidebar.clone(),
                active_drawing: Some(active.clone()),
                active_canvas_size: Some([1920, 1080]),
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            let active_tab = if active == &alpha { "alpha" } else { "gamma" };
            let mut snap = (*gallery_snapshot(&base, view)).clone();
            Arc::make_mut(&mut snap.document).tabs = ["gamma", "alpha"]
                .map(|id| layer_ui::DocumentTab {
                    id: id.into(),
                    title: id.into(),
                    location: String::new(),
                    active: id == active_tab,
                    modified: false,
                    width: 1920,
                    height: 1080,
                })
                .into();
            Arc::new(snap)
        };
        let fast = layer_ui_kit::CAPY_METRICS.motion.fast.as_nanos() as u64;

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let mut compositor = ctk::CompositorMotionState::new();
        host.update_snapshot(snapshot(ScreenMode::Gallery, &gamma), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000_000);
        assert!(!compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 2_100_000_000).motion));

        let open_at = 3_000_000_000u64;
        host.update_snapshot(snapshot(ScreenMode::Canvas, &alpha), open_at);
        let opening = host.build_scene(viewport, 1.0, Some(true), open_at + 16_000_000);
        let flight = switch_sample(&host, open_at + 50_000_000);
        assert!(flight.active && flight.hero_key == Some(crate::textures::gallery_thumb_key(&alpha)), "opening runs the hero flight: {flight:?}");
        assert!(!compositor.sync_from(&opening.motion), "the open flight must not also cross-fade the gallery frame over itself");
        compositor.begin_cross_fade(open_at + 16_000_000);
        assert_eq!(compositor.cross_fade_opacity(open_at + 50_000_000), None);

        let settled_at = open_at + 900_000_000;
        let _ = host.build_scene(viewport, 1.0, Some(true), settled_at);
        host.update_snapshot(snapshot(ScreenMode::Canvas, &gamma), settled_at + 100_000_000);
        assert!(
            compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), settled_at + 116_000_000).motion),
            "a tab switch on the canvas still cross-fades"
        );
        compositor.begin_cross_fade(settled_at + 116_000_000);
        assert!(compositor.cross_fade_opacity(settled_at + 116_000_000 + fast - 1).is_some());

        let _ = host.build_scene(viewport, 1.0, Some(true), settled_at + 400_000_000);
        host.update_snapshot(snapshot(ScreenMode::Canvas, &alpha), settled_at + 500_000_000);
        assert!(compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), settled_at + 516_000_000).motion));
        let _ = host.build_scene(viewport, 1.0, Some(true), settled_at + 1_000_000_000);
        let close_at = settled_at + 1_100_000_000;
        host.update_snapshot(snapshot(ScreenMode::Gallery, &gamma), close_at);
        let closing = host.build_scene(viewport, 1.0, Some(true), close_at + 16_000_000);
        let flight = switch_sample(&host, close_at + 50_000_000);
        assert!(flight.active && flight.hero_key == Some(crate::textures::gallery_thumb_key(&gamma)), "closing runs the hero flight: {flight:?}");
        assert!(!compositor.sync_from(&closing.motion), "the close flight must not also cross-fade the canvas frame over itself");
    }

    #[test]
    fn zoomed_400_percent_leave_waits_for_the_whole_drawing_and_zooms_it_from_the_viewport_into_its_tile() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let mut base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut zoomed_cam = (*base.camera).clone();
        zoomed_cam.viewport = [1440, 900];
        zoomed_cam.zoom = 4.0;
        zoomed_cam.rotation = 0.0;
        zoomed_cam.flipped = [false, false];
        zoomed_cam.translation = [720.0 - 4.0 * 960.0, 450.0 - 4.0 * 540.0];
        Arc::make_mut(&mut base).camera = Arc::new(zoomed_cam);

        let alpha = sample_ref("Alpha");
        let alpha_key = crate::textures::gallery_thumb_key(&alpha);
        let mut drawing = sample_drawing("Alpha", true, false);
        if let GalleryItem::Drawing(ref mut d) = drawing {
            d.canvas_size = Some([1920, 1080]);
        }
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            path: vec![layer_ui::gallery::GalleryPathSegment { label: "Drawings".into(), link: None }],
            items: vec![drawing],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);

        let whole_slot = crate::textures::TextureNamespace::TransitionHero.texture(1);
        let live_tile_slot = crate::textures::TextureNamespace::GalleryLive.texture(1);
        let stale_thumb_slot = crate::textures::TextureNamespace::GalleryThumb.texture(7);
        host.set_gallery_thumb(alpha_key, 1, stale_thumb_slot, [1920, 1080]);
        let close_serial = next_test_serial();
        let asked = 2_000_000_000u64;
        view.screen = ScreenMode::Gallery;
        view.flight = Some(GalleryFlight {
            serial: close_serial,
            dispatch_seq: None,
            direction: GalleryFlightDirection::Close,
            target: GalleryFlightTarget::Card(test_drawing_key(&alpha)),
            phase: GalleryFlightPhase::Adopted,
            whole: None,
            capture_pending: true,
            canvas_size: view.active_canvas_size,
            paper_color: None,
            instance: None,
            ready: false,
            interrupted: false,
        });
        host.update_snapshot(gallery_snapshot(&base, view.clone()), asked);
        let waiting = host.build_scene(viewport, 1.0, Some(true), asked + 30_000_000);
        assert!(!waiting.hides_live_canvas && !host.is_gallery_settled(), "the canvas stays until the whole drawing arrives");
        assert_eq!(switch_sample(&host, asked + 30_000_000).hero_rect, None, "nothing flies before the whole drawing arrives");
        assert_eq!(host.transition_hero_whole(), None, "must not substitute stale thumb while whole capture is pending");

        let close_start = asked + 40_000_000;
        if let Some(flight) = view.flight.as_mut() {
            flight.whole = Some(whole_slot);
            flight.capture_pending = false;
        }
        host.update_snapshot(gallery_snapshot(&base, view.clone()), close_start);

        let expected_extent = ctk_scene::Rect::from_size(viewport);

        let frame0 = host.build_scene(viewport, 1.0, Some(true), close_start);
        let sample0 = switch_sample(&host, close_start);
        let rect0 = sample0.hero_rect.expect("frame 0 hero rect");
        assert!(
            (rect0.x - expected_extent.x).abs() < 0.5
                && (rect0.y - expected_extent.y).abs() < 0.5
                && (rect0.width - expected_extent.width).abs() < 0.5
                && (rect0.height - expected_extent.height).abs() < 0.5,
            "frame 0 hero clip must match the visible window extent {expected_extent:?}, got {rect0:?}"
        );
        let (hero_cmd_index, frame0_img) = frame0
            .scene
            .display_list
            .commands
            .iter()
            .enumerate()
            .find_map(|(i, cmd)| match cmd {
                ctk_scene::DrawCmd::Image { texture_id, rect, .. } if *texture_id == whole_slot => Some((i, *rect)),
                _ => None,
            })
            .expect("frame 0 must draw the whole drawing");
        let first_glass_index = frame0
            .scene
            .display_list
            .commands
            .iter()
            .position(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassPanel { .. }))
            .expect("frame 0 draws workspace glass chrome");
        assert!(
            hero_cmd_index < first_glass_index,
            "transition hero ({hero_cmd_index}) must paint underneath workspace panels ({first_glass_index})"
        );
        assert!(
            (frame0_img.x - (720.0 - 4.0 * 960.0)).abs() < 1.0
                && (frame0_img.y - (450.0 - 4.0 * 540.0)).abs() < 1.0
                && (frame0_img.width - 4.0 * 1920.0).abs() < 1.0
                && (frame0_img.height - 4.0 * 1080.0).abs() < 1.0,
            "frame 0 whole drawing must lie where the canvas shows it: img={frame0_img:?}"
        );

        view.live_textures.insert(test_drawing_key(&alpha), live_tile_slot);
        let mid_ns = close_start + 180_000_000;
        host.update_snapshot(gallery_snapshot(&base, view), mid_ns);
        let mid = host.build_scene(viewport, 1.0, Some(true), mid_ns);
        let mid_clip = switch_sample(&host, mid_ns).hero_rect.expect("mid-flight clip");
        let mid_whole = mid
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { texture_id, rect, .. } if *texture_id == whole_slot => Some(*rect),
                _ => None,
            })
            .expect("mid-flight hero must switch to whole-drawing capture");
        let doc_aspect = 1920.0_f32 / 1080.0_f32;
        assert!(
            ((mid_whole.width / mid_whole.height) - doc_aspect).abs() < 0.02,
            "mid-flight whole rect must preserve drawing aspect ratio: {mid_whole:?}"
        );
        assert!(
            mid_whole.x <= mid_clip.x + 1.0
                && mid_whole.y <= mid_clip.y + 1.0
                && mid_whole.x + mid_whole.width >= mid_clip.x + mid_clip.width - 1.0
                && mid_whole.y + mid_whole.height >= mid_clip.y + mid_clip.height - 1.0,
            "mid-flight whole rect {mid_whole:?} must enclose opening clip {mid_clip:?}"
        );
        assert!(
            mid_whole.width / mid_clip.width < 2.2,
            "mid-flight zoom-out must optically pull back well before the end of the flight: whole={mid_whole:?}, clip={mid_clip:?}"
        );

        let settled_ns = close_start + 600_000_000;
        let settled = host.build_scene(viewport, 1.0, Some(true), settled_ns);
        assert!(!switch_sample(&host, settled_ns).active);
        let tile_rect = settled
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { texture_id, rect, .. } if *texture_id == live_tile_slot => Some(*rect),
                _ => None,
            })
            .expect("settled gallery tile must render whole live texture");
        assert!(
            ((tile_rect.width / tile_rect.height) - doc_aspect).abs() < 0.02,
            "landed gallery tile must have drawing aspect ratio: {tile_rect:?}"
        );
    }

    #[test]
    fn tile_click_against_stale_closing_scene_seq_after_settle_opens_drawing() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1280.0_f32, 860.0_f32];
        let mut session = test_session_with_preset(Platform::Mac, [1280, 860], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            path: vec![layer_ui::gallery::GalleryPathSegment { label: "Drawings".into(), link: None }],
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Mac);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let close_start = 2_000_000_000u64;
        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view), close_start);

        let _ = host.build_scene(viewport, 1.0, Some(true), close_start + 120_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        assert!(host.has_active_transitions());

        let settled = host.build_scene(viewport, 1.0, Some(true), close_start + 600_000_000);
        assert!(!settled.animating);
        assert!(host.is_gallery_settled());

        let spec = layer_ui_kit::components::gallery::GalleryLayoutSpec::compute_with_sidebar(
            viewport,
            ctk::EdgeInsets::default(),
            0.0,
            false,
            false,
            false,
            false,
            false,
            1,
            0.0,
        );
        let tile0 = spec.cell_rect_in_viewport(0, 0.0);
        let tile0_center = [tile0.x + tile0.width * 0.5, tile0.y + tile0.height * 0.5];

        let down = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            tile0_center,
            viewport,
            close_start + 610_000_000,
        );
        let out_down = host.dispatch_pointer_for_scene(down, 2, None);
        assert!(out_down.consumed);

        let up = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Up,
            tile0_center,
            viewport,
            close_start + 620_000_000,
        );
        let out_up = host.dispatch_pointer_for_scene(up, 2, None);
        assert_eq!(
            gallery_actions(&out_up.ops),
            vec![GalleryAction::OpenDrawing { target: alpha }],
            "pointer click arriving with a stale closing scene seq after settle must open the tile"
        );
    }

    #[test]
    fn a_tapped_drawing_grows_on_the_first_frame_after_the_tap_and_never_passes_the_canvas() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let grown = |tile: ctk_scene::Rect, rect: ctk_scene::Rect| {
            [tile.x - rect.x, tile.y - rect.y, rect.x + rect.width - tile.x - tile.width, rect.y + rect.height - tile.y - tile.height]
                .into_iter()
                .fold(f32::MIN, f32::max)
        };
        for period in [16_666_667u64, 8_333_333] {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
            let tap_at = 2_000_000_000u64;
            let frame = |host: &mut WorkspaceHost, at: u64| {
                host.note_animation_tick();
                let _ = host.build_scene(viewport, 1.0, Some(true), at);
                switch_sample(host, at).hero_rect
            };
            let _ = frame(&mut host, tap_at - period);
            let tile = gallery_part_rect(&host, item_part(&host, 0));
            let _ = host.pointer_click(rect_center(tile), viewport, tap_at);
            let first = frame(&mut host, tap_at + period).expect("the tapped drawing flies");
            assert!(grown(tile, first) >= 8.0, "{period}ns: the first frame after the tap must show the drawing growing: {tile:?} -> {first:?}");
            let rects: Vec<_> = (2..60).map_while(|n| frame(&mut host, tap_at + n * period)).collect();
            let canvas = *rects.last().expect("the flight lands on the canvas");
            let edges = |r: ctk_scene::Rect| [r.x, r.y, r.x + r.width, r.y + r.height];
            for rect in std::iter::once(first).chain(rects) {
                for ((edge, from), to) in edges(rect).into_iter().zip(edges(tile)).zip(edges(canvas)) {
                    assert!(edge >= from.min(to) - 1.0 && edge <= from.max(to) + 1.0, "{period}ns: the flight must not pass the canvas: {rect:?} vs {canvas:?}");
                }
            }
        }
    }

    #[test]
    fn a_tapped_drawing_flies_before_the_owner_answers_and_flies_home_when_refused() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let alpha_key = crate::textures::gallery_thumb_key(&alpha);
        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let tap_at = 2_000_000_000u64;
        let frame = |ms: u64| tap_at + ms * 1_000_000;
        let tap = || {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
            host.set_gallery_thumb(alpha_key, sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
            assert!(host.is_gallery_settled());
            let tile = gallery_part_rect(&host, item_part(&host, 0));
            let out = host.pointer_click(rect_center(tile), viewport, tap_at);
            assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::OpenDrawing { target: alpha.clone() }]);
            assert_eq!(host.screen_switch().hero_key(), Some(alpha_key), "the tap starts the flight");
            assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "the flight carries the tile's picture");
            assert!(!host.is_gallery_settled(), "UI-first tap loses Gallery coverage before owner answers");
            let mut width = tile.width;
            for ms in [8u64, 16, 24, 32, 40] {
                let built = host.build_scene(viewport, 1.0, Some(true), frame(ms));
                assert!(built.hides_live_canvas, "{ms}ms: the flight's frames tell the compositor the live canvas is hidden");
                assert!(!host.is_gallery_settled(), "{ms}ms: open flight before owner answer never covers canvas");
                let s = switch_sample(&host, frame(ms));
                let rect = s.hero_rect.expect("the tapped drawing flies");
                assert!(rect.width > width, "frame at {ms}ms must grow toward the canvas before the owner answers: {width} -> {rect:?}");
                assert!(s.hide_live_canvas && s.target == ctk::ScreenTarget::Primary, "{ms}ms: {s:?}");
                width = rect.width;
            }
            (host, tile)
        };
        let unsnapped = |host: &mut WorkspaceHost, answer: GalleryView, at: u64| {
            let before = switch_sample(host, at).hero_rect.expect("flight before the answer");
            owner_answers(host, &base, answer, at);
            let after = switch_sample(host, at).hero_rect.expect("flight after the answer");
            for (a, b) in before.to_array().into_iter().zip(after.to_array()) {
                assert!((a - b).abs() < 0.5, "the owner's answer must not snap the flight: {before:?} -> {after:?}");
            }
        };

        let (mut host, _) = tap();
        unsnapped(&mut host, GalleryView { opening: Some(alpha.clone()), ..gallery.clone() }, frame(48));
        let held = host.pointer_click([viewport[0] * 0.5, viewport[1] * 0.5], viewport, frame(52));
        assert!(
            held.ops.iter().all(|op| matches!(op, AppOutputOp::Action(SessionCommand::Chrome { .. }))),
            "input before the owner opens the drawing reaches nothing under the flight: {:?}",
            held.ops
        );
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(56));
        let s = switch_sample(&host, frame(56));
        assert!(s.active && s.target == ctk::ScreenTarget::Primary, "a drawing the owner is still reading keeps flying through input: {s:?}");
        let opened = GalleryView {
            screen: ScreenMode::Canvas,
            items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1080, 1080]),
            can_return_to_canvas: true,
            ..gallery.clone()
        };
        let progress = switch_sample(&host, frame(64)).hero_progress;
        unsnapped(&mut host, opened, frame(64));
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(72));
        let continued = switch_sample(&host, frame(72));
        assert!(continued.hero_progress < progress, "the owner's canvas continues the same flight instead of starting a second one: {progress} -> {continued:?}");
        assert!(ready_canvas(&mut host, frame(400)));
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(900));
        let landed = host.build_scene(viewport, 1.0, Some(true), frame(1_500));
        assert!(!host.screen_switch().is_animating(), "the opened drawing lands");
        assert!(!landed.hides_live_canvas, "the landed canvas is shown again");
        assert!(!host.is_gallery_settled());

        let (mut host, tile) = tap();
        unsnapped(&mut host, gallery.clone(), frame(48));
        assert_eq!(host.screen_switch().target(), ctk::ScreenTarget::Secondary, "a refused open flies home");
        assert!(!host.is_gallery_settled());
        let mut width = f32::MAX;
        for ms in [72u64, 120, 160, 200] {
            let _ = host.build_scene(viewport, 1.0, Some(true), frame(ms));
            assert!(!host.is_gallery_settled(), "reversal at {ms}ms must not cover canvas until landed");
            let rect = switch_sample(&host, frame(ms)).hero_rect.expect("the refused drawing flies home");
            assert!(rect.width < width, "frame at {ms}ms must shrink toward the tile: {width} -> {rect:?}");
            width = rect.width;
        }
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(1_500));
        assert!(host.is_gallery_settled(), "the refused drawing lands on its tile {tile:?}");

        let beta = sample_ref("Beta");
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        assert!(host.key_event(&key(KEYSYM_RIGHT), 1_500_000_000).consumed);
        let entered = host.key_event(&key(KEYSYM_RETURN), tap_at);
        assert_eq!(gallery_actions(&entered.ops), vec![GalleryAction::OpenDrawing { target: beta.clone() }]);
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(8));
        let _ = host.key_event(&key(KEYSYM_LEFT), frame(10));
        let again = host.key_event(&key(KEYSYM_RETURN), frame(12));
        assert!(gallery_actions(&again.ops).is_empty(), "keys during the open flight open no other tile: {:?}", again.ops);
        assert_eq!(host.screen_switch().hero_key(), Some(crate::textures::gallery_thumb_key(&beta)), "keys start no second flight");
        assert!(host.back_navigable(), "back during a pending opening returns to the gallery instead of leaving the app");
        assert!(!host.handle_back_gesture(crate::host::BackGesture::Started, frame(14)).consumed, "back before the owner opens the drawing scrubs nothing");
        assert_eq!(host.screen_switch().target(), ctk::ScreenTarget::Primary, "the keyed open keeps flying");
    }

    fn sky_picture() -> (GalleryRef, GalleryItem) {
        let sky = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("Sky.png".into()) };
        let picture = GalleryItem::Importable(layer_ui::gallery::GalleryImportable {
            id: sky.clone(), stack: None, modified_ms: 1_700_000_000_000, bytes: 4096, cloud: CloudState::Local, preview_size: Some([1600, 900]),
        });
        (sky, picture)
    }

    fn confirm_import(host: &mut WorkspaceHost, base: &UiSnapshot, gallery: &GalleryView, viewport: [f32; 2], scale: f32, now_ns: u64) {
        let (sky, _) = sky_picture();
        let prompt = layer_ui::gallery::GalleryImportFilePromptView {
            dialog: layer_ui::DialogIntent::alert(),
            confirm: GalleryAction::ConfirmImportFile { id: 1, target: sky.clone() },
            cancel: GalleryAction::CancelImportFile { id: 1 },
            title: "Import “Sky.png”?".into(),
            message: "This converts the file to Capy Canvas format. The original file won’t change.".into(),
            confirm_label: "Import".into(),
            cancel_label: "Cancel".into(),
        };
        owner_answers(host, base, GalleryView { import_file_prompt: Some(prompt), ..gallery.clone() }, now_ns);
        let _ = host.build_scene(viewport, scale, Some(true), now_ns);
        let out = host.key_event(&key(KEYSYM_RETURN), now_ns);
        assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::ConfirmImportFile { id: 1, target: sky.clone() }]);
        owner_answers(host, base, GalleryView { opening: Some(sky), ..gallery.clone() }, now_ns);
    }

    #[test]
    fn a_confirmed_picture_flies_while_it_imports_into_its_new_drawing_and_flies_home_when_the_import_fails() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let (sky, picture) = sky_picture();
        let sky_key = crate::textures::gallery_thumb_key(&sky);
        let sky_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![picture.clone(), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let tap_at = 2_000_000_000u64;
        let frame = |ms: u64| tap_at + ms * 1_000_000;
        let importing = GalleryView { opening: Some(sky.clone()), ..gallery.clone() };
        let tap = || {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
            host.set_gallery_thumb(sky_key, sample_thumb_stamp(), sky_thumb, [1920, 1080]);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
            let tile = gallery_part_rect(&host, item_part(&host, 0));
            let out = host.pointer_click(rect_center(tile), viewport, tap_at);
            assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::ImportFile { target: sky.clone() }]);
            assert_eq!(host.screen_switch().hero_key(), None, "the click asks before importing");
            confirm_import(&mut host, &base, &gallery, viewport, 1.0, tap_at);
            assert_eq!(host.screen_switch().hero_key(), Some(sky_key), "confirming the import starts the flight");
            assert_eq!(host.transition_hero_whole(), Some(sky_thumb), "the flight carries the picture");
            let _ = host.build_scene(viewport, 1.0, Some(true), frame(40));
            let rect = switch_sample(&host, frame(40)).hero_rect.expect("the clicked picture flies");
            assert!(rect.width > tile.width, "the picture grows toward the canvas: {tile:?} -> {rect:?}");
            (host, tile)
        };

        let (mut host, _) = tap();
        owner_answers(&mut host, &base, importing.clone(), frame(48));
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(2_000));
        let held = switch_sample(&host, frame(2_000));
        assert!(held.active && held.target == ctk::ScreenTarget::Primary && held.hide_live_canvas, "a picture the owner is still importing keeps its preview up: {held:?}");
        let imported = sample_ref("Sky");
        let opened = GalleryView {
            screen: ScreenMode::Canvas,
            items: vec![sample_drawing("Sky", true, false), picture.clone(), sample_drawing("Beta", false, false)],
            active_drawing: Some(imported.clone()),
            active_canvas_size: Some([1600, 900]),
            can_return_to_canvas: true,
            flight: Some(GalleryFlight {
                serial: host.snapshot().unwrap().gallery.flight.as_ref().unwrap().serial,
                dispatch_seq: host.snapshot().unwrap().gallery.flight.as_ref().unwrap().dispatch_seq,
                direction: GalleryFlightDirection::Open,
                target: GalleryFlightTarget::Card(test_drawing_key(&sky)),
                phase: GalleryFlightPhase::Adopted,
                whole: None,
                capture_pending: false,
                canvas_size: Some([1600, 900]),
                paper_color: None,
                instance: Some(1),
                ready: false,
                interrupted: false,
            }),
            ..gallery.clone()
        };
        let before = switch_sample(&host, frame(2_100)).hero_rect.expect("held preview");
        owner_answers(&mut host, &base, opened, frame(2_100));
        let after = switch_sample(&host, frame(2_100)).hero_rect.expect("continued preview");
        for (a, b) in before.to_array().into_iter().zip(after.to_array()) {
            assert!((a - b).abs() < 0.5, "the imported drawing must not snap the preview: {before:?} -> {after:?}");
        }
        assert_eq!(host.screen_switch().hero_key(), Some(sky_key), "the imported drawing continues the picture's flight instead of starting a second one");
        assert_eq!(host.transition_hero_whole(), Some(sky_thumb), "the picture stays up until the imported drawing is ready");
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(3_000));
        assert!(switch_sample(&host, frame(3_000)).hide_live_canvas, "the preview holds over a canvas that is not ready");
        assert!(ready_canvas(&mut host, frame(3_100)));
        let _ = host.build_scene(viewport, 1.0, Some(true), frame(3_400));
        let landed = host.build_scene(viewport, 1.0, Some(true), frame(5_000));
        assert!(!host.screen_switch().is_animating(), "the preview dissolves into the imported drawing");
        assert!(!landed.hides_live_canvas, "the imported drawing is shown");

        for failed in [false, true] {
            let (mut host, tile) = tap();
            owner_answers(&mut host, &base, importing.clone(), frame(48));
            if failed {
                let flight = host.snapshot().unwrap().gallery.flight.clone().unwrap();
                let mut reply = (*base).clone();
                Arc::make_mut(&mut reply.host).host_error = Some("The picture could not be read.".into());
                owner_answers(&mut host, &reply, GalleryView { flight: Some(GalleryFlight { phase: GalleryFlightPhase::Failed, ..flight }), ..gallery.clone() }, frame(600));
            } else {
                owner_answers(&mut host, &base, gallery.clone(), frame(600));
            }
            assert_eq!(host.screen_switch().target(), ctk::ScreenTarget::Secondary, "failed={failed}: a picture that does not open flies home");
            let mut returned_with_panels = false;
            for ms in (616..2_000).step_by(16) {
                let built = host.build_scene(viewport, 1.0, Some(true), frame(ms));
                let sample = switch_sample(&host, frame(ms));
                let panels_over_picture = sample.hide_live_canvas && sample.primary_chrome_opacity > 0.0;
                returned_with_panels |= panels_over_picture;
                assert_eq!(built.glass_still.is_some(), panels_over_picture, "failed={failed} {ms} ms: the panels blur the picture while they show on its way home: {sample:?}");
            }
            assert!(returned_with_panels, "failed={failed}");
            assert!(host.is_gallery_settled(), "failed={failed}: the picture lands on its tile {tile:?}");
        }
    }

    #[test]
    fn closing_the_last_drawing_flies_it_home_like_returning_to_the_gallery() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let startup = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut zoomed = (*startup.camera).clone();
        zoomed.zoom = 0.35;
        zoomed.center_on([960.0, 540.0]);
        let mut open = startup.clone();
        Arc::make_mut(&mut open).camera = Arc::new(zoomed);

        let alpha = sample_ref("Alpha");
        let alpha_key = crate::textures::gallery_thumb_key(&alpha);
        let on_canvas = GalleryView {
            screen: ScreenMode::Canvas,
            items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            active_paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let returned = GalleryView { screen: ScreenMode::Gallery, ..on_canvas.clone() };
        let closed = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            flight: Some(GalleryFlight {
                serial: next_test_serial(),
                dispatch_seq: None,
                direction: GalleryFlightDirection::Close,
                target: GalleryFlightTarget::Card(test_drawing_key(&alpha)),
                phase: GalleryFlightPhase::Adopted,
                whole: None,
                capture_pending: false,
                canvas_size: Some([1920, 1080]),
                paper_color: Some([1.0, 1.0, 1.0, 1.0]),
                instance: None,
                ready: false,
                interrupted: false,
            }),
            ..GalleryView::default()
        };

        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let leave = |next: Arc<UiSnapshot>| {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            let mut initial = (*gallery_snapshot(&open, on_canvas.clone())).clone();
            if let Some(f) = Arc::make_mut(&mut initial.gallery).flight.as_mut() {
                f.serial = next.gallery.flight.as_ref().map_or(1, |nf| nf.serial.saturating_sub(1));
            }
            host.update_snapshot(Arc::new(initial), 0);
            host.set_gallery_thumb(alpha_key, sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
            host.update_snapshot(next, 2_000_000_000);
            host
        };
        let mut returning = leave(gallery_snapshot(&open, returned));
        let mut closing = leave(gallery_snapshot(&startup, closed));

        assert_eq!(closing.screen_switch().hero_key(), Some(alpha_key), "the flight belongs to the closed drawing");
        assert_eq!(closing.transition_hero_whole(), Some(alpha_thumb), "the flight carries the closed drawing's picture");
        let mut departed_with_panels = false;
        for ms in [0u64, 50, 100, 160, 240, 320, 400, 480] {
            let t = 2_000_000_000 + ms * 1_000_000;
            let built = [returning.build_scene(viewport, 1.0, Some(true), t), closing.build_scene(viewport, 1.0, Some(true), t)];
            let (home, gone) = (switch_sample(&returning, t), switch_sample(&closing, t));
            for (built, sample) in built.iter().zip([home, gone]) {
                let panels_over_picture = sample.hide_live_canvas && sample.primary_chrome_opacity > 0.0;
                departed_with_panels |= panels_over_picture;
                assert_eq!(built.glass_still.is_some(), panels_over_picture, "{ms} ms: departing panels blur the departing picture: {sample:?}");
            }
            assert!(gone.hide_live_canvas, "close at {ms}ms must keep the startup canvas hidden: {gone:?}");
            let (home_rect, gone_rect) = (home.hero_rect.expect("returning flight"), gone.hero_rect.expect("closing flight"));
            for (a, b) in home_rect.to_array().into_iter().zip(gone_rect.to_array()) {
                assert!((a - b).abs() < 0.5, "close at {ms}ms must fly like returning to the gallery: {home_rect:?} vs {gone_rect:?}");
            }
            assert_eq!(gone.hero_opacity, home.hero_opacity, "close at {ms}ms");
        }

        assert!(departed_with_panels);
        let landing = switch_sample(&closing, 2_480_000_000).hero_rect.expect("closing hero near landing");
        let _ = closing.build_scene(viewport, 1.0, Some(true), 2_900_000_000);
        assert!(closing.is_gallery_settled());
        let painted = gallery_part_rect(&closing, item_part(&closing, 0));
        assert!(
            (landing.x + landing.width * 0.5 - (painted.x + painted.width * 0.5)).abs() < 8.0
                && (landing.y + landing.height * 0.5 - (painted.y + painted.height * 0.5)).abs() < 8.0,
            "the closed drawing must land on its tile {painted:?}; got {landing:?}"
        );
    }

    #[test]
    fn a_closing_drawing_overlay_carries_the_incoming_glass_readiness() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let startup = apply_host_measurements(&mut session, [1440.0, 900.0], 1.0, 1);
        let with_glass = |prepared| { let mut snap = (*startup).clone(); snap.glass_prepared = prepared; Arc::new(snap) };
        for prepared in [false, true] {
            let mut closing = crate::host::ClosingDocument { shown: with_glass(!prepared), latest: with_glass(!prepared) };
            assert_eq!(closing.overlay_live(with_glass(prepared)).glass_prepared, prepared);
        }
    }

    fn rename_host() -> (WorkspaceHost, [f32; 2]) {
        layer_ui_kit::CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            rename: Some(layer_ui::gallery::GalleryRenameDraft {
                id: 7,
                target: RenameTarget::Drawing(sample_ref("Alpha")),
                text: "Alpha".into(),
                error: None,
            }),
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        (host, viewport)
    }

    #[test]
    fn inline_rename_commits_on_an_outside_press_and_cancels_on_escape() {
        let (mut host, viewport) = rename_host();
        let outside = [viewport[0] - 40.0, viewport[1] - 40.0];
        let click = host.pointer_click(outside, viewport, 2_000_000_000);
        assert_eq!(gallery_actions(&click.ops), vec![GalleryAction::CommitRenameOnBlur { id: 7 }]);

        let (mut host, _) = rename_host();
        let enter = host.key_event(&key(KEYSYM_RETURN), 2_000_000_000);
        assert_eq!(gallery_actions(&enter.ops), vec![GalleryAction::CommitRename { id: 7 }]);

        let (mut host, _) = rename_host();
        let escape = host.key_event(&key(KEYSYM_ESCAPE), 2_000_000_000);
        assert_eq!(gallery_actions(&escape.ops), vec![GalleryAction::CancelRename { id: 7 }]);
    }

    #[test]
    fn inline_rename_resets_field_and_stamps_new_id_when_same_target_reopens() {
        let (mut host, viewport) = rename_host();
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 2);
        let typed = host.key_event(
            &KeyPress { keysym: 0x0058, utf8: "Draft".into(), modifiers: KeyModifiers::default() },
            2_000_000_000,
        );
        assert_eq!(
            gallery_actions(&typed.ops),
            vec![GalleryAction::EditRename { id: 7, text: "Draft".into() }]
        );
        let reopened = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            rename: Some(layer_ui::gallery::GalleryRenameDraft {
                id: 8,
                target: RenameTarget::Drawing(sample_ref("Alpha")),
                text: "Alpha".into(),
                error: None,
            }),
            ..GalleryView::default()
        };
        host.update_snapshot(gallery_snapshot(&base, reopened), 3_000_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 3_000_000_000);
        let enter = host.key_event(&key(KEYSYM_RETURN), 4_000_000_000);
        assert_eq!(gallery_actions(&enter.ops), vec![GalleryAction::CommitRename { id: 8 }]);
    }

    fn studies_stack(count: usize) -> GalleryItem {
        GalleryItem::Stack(GalleryStack {
            name: "Studies".into(),
            path: "Studies".into(),
            count,
            cover: None,
            cover_size: Some([1920, 1080]),
            behind: Vec::new(),
            modified_ms: 1_700_000_000_000,
            has_open_tab: false,
            has_on_this_device: false,
        })
    }

    #[test]
    fn gallery_keys_follow_the_keyboard_shortcuts_and_their_platform_defaults() {
        let viewport = [1200.0_f32, 800.0_f32];
        layer_ui_kit::CapyTheme::install_ui_font();
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let folder = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Stack { name: "Studies".into() },
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, folder.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
        let chord = |keysym: u32, ctrl: bool, shift: bool, alt: bool| KeyPress {
            keysym,
            utf8: String::new(),
            modifiers: KeyModifiers { ctrl, shift, alt, ..KeyModifiers::default() },
        };
        let press = |host: &mut WorkspaceHost, pressed: KeyPress| gallery_actions(&host.key_event(&pressed, 1_010_000_000).ops);
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_005_000_000).consumed);

        assert_eq!(press(&mut host, chord(KEYSYM_UP, false, false, true)), [GalleryAction::LeaveStack], "Alt+Up goes up a folder");
        assert_eq!(press(&mut host, chord(KEYSYM_UP, true, false, false)), [GalleryAction::LeaveStack], "Primary+Up goes up a folder");
        assert_eq!(
            press(&mut host, chord(0x6e, true, true, false)),
            [GalleryAction::CreateFolder { folder: None, name: None, parent: Some("Studies".into()) }],
            "Primary+Shift+N makes a folder here",
        );
        assert_eq!(press(&mut host, chord(0x61, true, false, false)), [GalleryAction::SelectAll]);
        assert_eq!(press(&mut host, chord(KEYSYM_DOWN, true, false, false)), [GalleryAction::OpenDrawing { target: sample_ref("Alpha") }]);
        owner_answers(&mut host, &base, folder.clone(), 1_020_000_000);
        assert_eq!(press(&mut host, chord(KEYSYM_BACKSPACE, true, false, false)), [GalleryAction::Delete { targets: vec![sample_ref("Alpha")] }]);

        let mut rebound = (*base).clone();
        Arc::make_mut(&mut rebound.settings).settings.shortcuts.insert("gallery.rename".into(), vec![layer_ui::KeyChord::new("r", layer_ui::Modifiers::default())]);
        owner_answers(&mut host, &rebound, folder.clone(), 1_030_000_000);
        assert!(press(&mut host, key(KEYSYM_F2)).is_empty(), "a rebound rename leaves F2 free");
        assert_eq!(press(&mut host, chord(0x72, false, false, false)), [GalleryAction::BeginRename { target: RenameTarget::Drawing(sample_ref("Alpha")) }]);

        owner_answers(&mut host, &rebound, GalleryView { route: GalleryRoute::Root, ..folder }, 1_040_000_000);
        assert!(press(&mut host, chord(KEYSYM_UP, false, false, true)).is_empty(), "the top of the gallery has no folder above it");
    }

    fn gallery_host(viewport: [f32; 2], view: GalleryView) -> WorkspaceHost {
        layer_ui_kit::CapyTheme::install_ui_font();
        let mut session = test_session_with_preset(Platform::Gtk, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Illustrator);
        let mut base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        Arc::make_mut(&mut base).acked_action_seq = 0;
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
        host
    }

    #[test]
    fn returning_to_a_parent_restores_its_scroll_and_reveals_the_child_after_a_reorder() {
        let viewport = [1200.0, 800.0];
        let key = layer_ui_kit::components::gallery::gallery_scroll_key();
        let mut parent = GalleryView { select_mode: false, ..selecting(80) };
        parent.items.push(studies_stack(1));
        let child = GalleryView { route: GalleryRoute::Stack { name: "Studies".into() }, select_mode: false, ..selecting(1) };
        let mut host = gallery_host(viewport, parent.clone());
        let base = host.snapshot().unwrap().clone();
        let mut now = 1_000_000_000;
        let mut navigate = |host: &mut WorkspaceHost, view| {
            now += 500_000_000;
            owner_answers(host, &base, view, now);
            let _ = host.build_scene(viewport, 1.0, Some(false), now + 400_000_000);
        };
        let max = host.latest_layout().scroll_bindings.get(&key).unwrap().max_scroll_y;
        host.sync_scroll_offset(key, max);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_100_000_000);
        let tile = gallery_part_rect(&host, item_part(&host, 80));
        host.sync_scroll_offset(key, max - (viewport[1] - rect_center(tile)[1]));
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_200_000_000);
        let saved = host.scroll_offset(key);
        assert!(saved > viewport[1]);
        navigate(&mut host, child.clone());
        assert_eq!(host.scroll_offset(key), 0.0);
        navigate(&mut host, parent.clone());
        assert_eq!(host.scroll_offset(key), saved);
        navigate(&mut host, child.clone());
        parent.items.swap(0, 80);
        navigate(&mut host, parent.clone());
        assert!(gallery_part_rect(&host, item_part(&host, 0)).y >= 0.0);
        let mut direct = gallery_host(viewport, child);
        parent.items.swap(0, 80);
        navigate(&mut direct, parent);
        assert!(gallery_part_rect(&direct, item_part(&direct, 80)).max_y() <= viewport[1]);
    }

    fn item_part(host: &WorkspaceHost, index: usize) -> GalleryPart {
        let gallery = &host.snapshot().expect("snapshot").gallery;
        GalleryPart::Item(GalleryCardId::for_actionable_item(gallery, &gallery.items[index]).expect("card id"))
    }

    fn item_title_part(host: &WorkspaceHost, index: usize) -> GalleryPart {
        let gallery = &host.snapshot().expect("snapshot").gallery;
        GalleryPart::ItemTitle(GalleryCardId::for_actionable_item(gallery, &gallery.items[index]).expect("card id"))
    }

    fn crumb_part(host: &WorkspaceHost, index: usize) -> GalleryPart {
        let gallery = &host.snapshot().expect("snapshot").gallery;
        GalleryPart::Crumb(gallery_crumb_id(gallery, index))
    }

    fn gallery_part_rect(host: &WorkspaceHost, part: GalleryPart) -> ctk_scene::Rect {
        let layout = host.latest_layout();
        layout
            .hits
            .iter()
            .find_map(|(rect, hit)| (layout.parts.gallery(*hit) == Some(part)).then_some(*rect))
            .unwrap_or_else(|| panic!("{part:?} has a hit region"))
    }

    fn rect_center(rect: ctk_scene::Rect) -> [f32; 2] {
        [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]
    }

    #[test]
    fn the_place_crumb_is_plain_text_on_desktop_with_show_in_files_and_a_button_without_it() {
        let viewport = [1200.0_f32, 800.0_f32];
        for (show_in_files, place_is_button) in [(true, false), (false, true)] {
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                path: [("Documents", None), ("Capy Canvas", None)]
                    .map(|(label, link)| layer_ui::gallery::GalleryPathSegment { label: label.into(), link })
                    .to_vec(),
                capabilities: layer_ui::gallery::GalleryCapabilities { show_in_files, ..Default::default() },
                ..GalleryView::default()
            };
            let host = gallery_host(viewport, view);
            let layout = host.latest_layout();
            let has_hit = |part| layout.hits.iter().any(|(_, hit)| layout.parts.gallery(*hit) == Some(part));
            assert_eq!(has_hit(crumb_part(&host, 0)), place_is_button, "show_in_files {show_in_files}");
            assert!(has_hit(crumb_part(&host, 1)), "the current folder keeps its menu");
        }
    }

    #[test]
    fn the_empty_gallery_bar_moves_maximizes_and_opens_the_window_menu_like_the_paint_header() {
        use ctk::{MouseButton, PointerEvent, PointerPhase, WindowCommand, WindowControlButton};
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let grant = |serial: u32| ctk::PressGrant::from_native_boundary(ctk::PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial));
        fn commands(out: &crate::UiEventOutcome) -> Vec<&WindowCommand> {
            out.ops.iter().filter_map(|op| match op { AppOutputOp::WindowCommand(command) => Some(command), _ => None }).collect()
        }
        for (select_mode, chrome_hidden) in [(false, false), (true, false), (false, true)] {
            let case = format!("select {select_mode} capy {chrome_hidden}");
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                path: ["Drawings", "Studies"].map(|label| layer_ui::gallery::GalleryPathSegment { label: label.into(), link: None }).to_vec(),
                route: GalleryRoute::Stack { name: "Studies".into() },
                items: vec![sample_drawing("Alpha", false, false)],
                select_mode,
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            let mut snap = (*gallery_snapshot(&base, view)).clone();
            Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_hidden = chrome_hidden;
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(Arc::new(snap), 0);
            let built = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
            let layout = host.latest_layout();
            let bar = layout.hits.find_rect(|hit| layout.parts.gallery(*hit) == Some(GalleryPart::DragRegion)).expect("the bar declares a drag region");
            let row = bar.y + bar.height * 0.5;
            let mut parts = Vec::new();
            for pt in (0..viewport[0] as u32).step_by(4).flat_map(|x| [[x as f32, row], [x as f32, bar.y + 2.0]]) {
                let part = layout.hits.hit_test(pt).and_then(|(_, hit, _)| layout.parts.gallery(*hit));
                let expected = match part {
                    Some(GalleryPart::DragRegion) => Some(ctk_scene::WindowPart::Caption),
                    Some(GalleryPart::WindowControl(WindowControlButton::Maximize)) => Some(ctk_scene::WindowPart::Maximize),
                    _ => None,
                };
                assert_eq!(built.scene.hit_regions.window_part_at(pt), expected, "{case}: {pt:?} {part:?}");
                parts.extend(part.map(|part| (part, pt)));
            }
            let plain = !select_mode && !chrome_hidden;
            for expected in [GalleryPart::DragRegion, GalleryPart::Capy, GalleryPart::WindowControl(WindowControlButton::Maximize)]
                .into_iter().chain(plain.then_some([crumb_part(&host, 0), GalleryPart::Files]).into_iter().flatten()) {
                assert!(parts.iter().any(|(part, _)| *part == expected), "{case}: {expected:?} in {parts:?}");
            }
            let buttons: Vec<[f32; 2]> = parts.iter()
                .filter(|(part, _)| !matches!(part, GalleryPart::DragRegion | GalleryPart::WindowControl(_)))
                .map(|(_, pt)| *pt).collect();
            assert!(buttons.len() > 1, "{case}: {parts:?}");
            let empty: Vec<[f32; 2]> = parts.iter().filter(|(part, pt)| *part == GalleryPart::DragRegion && pt[1] == row).map(|(_, pt)| *pt).collect();
            let drag_pt = empty[empty.len() / 2];
            let event = |phase, at: [f32; 2], now: u64| PointerEvent::mouse(MouseButton::Primary, phase, at, viewport, now);

            let down = host.dispatch_pointer(event(PointerPhase::Down, drag_pt, 2_000_000_000).with_press_grant(Some(grant(7))));
            assert!(down.consumed && commands(&down).is_empty(), "{case}");
            let moved = host.dispatch_pointer(event(PointerPhase::Move, [drag_pt[0] - 12.0, drag_pt[1]], 2_010_000_000));
            assert!(matches!(commands(&moved).as_slice(), [WindowCommand::StartMove(g)] if g.serial() == Some(7)), "{case}: {:?}", moved.ops);
            let _ = host.dispatch_pointer(event(PointerPhase::Up, [drag_pt[0] - 12.0, drag_pt[1]], 2_020_000_000));

            let first = host.pointer_click(drag_pt, viewport, 3_000_000_000);
            assert!(commands(&first).is_empty(), "{case}");
            let second = host.dispatch_pointer(event(PointerPhase::Down, drag_pt, 3_100_000_000));
            assert_eq!(commands(&second), [&WindowCommand::ToggleMaximize], "{case}: a double-click on the empty bar maximizes");
            let _ = host.dispatch_pointer(event(PointerPhase::Up, drag_pt, 3_110_000_000));

            let menu = host.secondary_click(drag_pt, 4_000_000_000);
            assert_eq!(commands(&menu), [&WindowCommand::ShowWindowMenu { position: drag_pt }], "{case}");
            for (index, at) in buttons.into_iter().enumerate() {
                let out = host.secondary_click(at, 5_000_000_000 + index as u64 * 1_000_000_000);
                assert!(commands(&out).is_empty(), "{case}: {at:?} is a control, not the title bar");
            }
        }
    }

    #[test]
    fn the_gallery_keeps_its_standard_capy_new_and_window_controls_whatever_header_size_the_workspace_uses() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let view = GalleryView { screen: ScreenMode::Gallery, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        let chrome_rects = |header_size: layer_ui::HeaderSize, chrome_hidden: bool| {
            let mut snap = (*gallery_snapshot(&base, view.clone())).clone();
            Arc::make_mut(&mut snap.layout).workspace.layout.header.size = header_size;
            Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_hidden = chrome_hidden;
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(Arc::new(snap), 0);
            let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
            let layout = host.latest_layout();
            let mut rects: Vec<(GalleryPart, ctk_scene::Rect)> = layout.hits.iter()
                .filter_map(|(rect, hit)| layout.parts.gallery(*hit).map(|part| (part, *rect)))
                .filter(|(part, _)| matches!(part, GalleryPart::Capy | GalleryPart::WindowControl(_)) || (chrome_hidden && *part == GalleryPart::NewDrawing))
                .collect();
            rects.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            rects
        };
        for chrome_hidden in [false, true] {
            let standard = chrome_rects(layer_ui::HeaderSize::default(), chrome_hidden);
            assert_eq!(standard.len(), if chrome_hidden { 5 } else { 4 }, "capy {chrome_hidden}: {standard:?}");
            let capy = standard.iter().find(|(part, _)| *part == GalleryPart::Capy).unwrap().1;
            assert_eq!([capy.width, capy.height], [36.0; 2], "capy {chrome_hidden}");
            for size in [layer_ui::HeaderSize::Medium, layer_ui::HeaderSize::Large] {
                assert_eq!(chrome_rects(size, chrome_hidden), standard, "capy {chrome_hidden}: a {size:?} paint header leaves the gallery at its standard size");
            }
        }
    }

    #[test]
    fn only_the_picture_opens_a_tile_its_name_renames_and_its_size_line_does_nothing() {
        let viewport = [1200.0_f32, 800.0_f32];
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), studies_stack(2)],
            ..GalleryView::default()
        };
        let mut host = gallery_host(viewport, view);
        let picture = gallery_part_rect(&host, item_part(&host, 0));
        let name = gallery_part_rect(&host, item_title_part(&host, 0));
        let cover = gallery_part_rect(&host, item_part(&host, 1));
        let folder_name = gallery_part_rect(&host, item_title_part(&host, 1));
        let mut now = 2_000_000_000;
        let mut click = |host: &mut WorkspaceHost, at: [f32; 2]| {
            now += 1_000_000_000;
            gallery_actions(&host.pointer_click(at, viewport, now).ops)
        };
        let alpha = sample_ref("Alpha");
        assert_eq!(click(&mut host, rect_center(picture)), vec![GalleryAction::OpenDrawing { target: alpha.clone() }]);
        assert_eq!(click(&mut host, rect_center(cover)), vec![GalleryAction::EnterStack { name: "Studies".into() }]);
        assert_eq!(
            click(&mut host, rect_center(name)),
            vec![GalleryAction::BeginRename { target: RenameTarget::Drawing(alpha) }]
        );
        assert_eq!(
            click(&mut host, rect_center(folder_name)),
            vec![GalleryAction::BeginRename { target: RenameTarget::Stack { name: "Studies".into(), location: None } }]
        );
        let size_line = [name.x + name.width * 0.5, name.max_y() + 8.0];
        assert!(click(&mut host, size_line).is_empty(), "the size line does nothing");
        let beside_picture = [picture.x + picture.width * 0.5, picture.y - 12.0];
        assert!(click(&mut host, beside_picture).is_empty(), "the cell outside the picture does nothing");
    }

    fn hold(host: &mut WorkspaceHost, source: ctk::PointerSource, at: [f32; 2], viewport: [f32; 2], now: u64) -> Vec<GalleryAction> {
        let event = |phase, time| ctk::PointerEvent::from_source(source, phase, at, viewport, time);
        let mut actions = gallery_actions(&host.dispatch_pointer(event(ctk::PointerPhase::Down, now)).ops);
        let due = host.next_timer_ns().expect("a held tile has a hold deadline");
        actions.extend(gallery_actions(&host.tick_timers(due).ops));
        actions.extend(gallery_actions(&host.dispatch_pointer(event(ctk::PointerPhase::Up, due + 1_000_000)).ops));
        actions
    }

    #[test]
    fn holding_a_tile_with_mouse_touch_or_pen_starts_selecting_it_and_opens_nothing() {
        let viewport = [1200.0_f32, 800.0_f32];
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), studies_stack(2)],
            ..GalleryView::default()
        };
        let alpha = GalleryItemKey::Drawing { target: sample_ref("Alpha") };
        let studies = GalleryItemKey::Folder { name: "Studies".into() };
        let sources = [
            ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            ctk::PointerSource::Touch { id: 1 },
            ctk::PointerSource::Pen { tool_id: 0 },
        ];
        for source in sources {
            for (title, index, item) in [
                (false, 0usize, &alpha),
                (true, 0usize, &alpha),
                (false, 1usize, &studies),
            ] {
                let mut host = gallery_host(viewport, view.clone());
                let part = if title { item_title_part(&host, index) } else { item_part(&host, index) };
                let at = rect_center(gallery_part_rect(&host, part));
                let actions = hold(&mut host, source, at, viewport, 2_000_000_000);
                assert_eq!(actions, vec![GalleryAction::StartSelecting { item: item.clone() }], "{source:?} {part:?}");
                assert!(host.active_menu_popup().is_none(), "{source:?} {part:?}: holding selects instead of opening a menu");
            }
        }
    }

    fn selecting(count: usize) -> GalleryView {
        GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: (0..count).map(|index| sample_drawing(&format!("D{index}"), false, false)).collect(),
            select_mode: true,
            ..GalleryView::default()
        }
    }

    struct Contact {
        source: ctk::PointerSource,
        viewport: [f32; 2],
        now: u64,
        actions: Vec<GalleryAction>,
    }

    impl Contact {
        fn new(source: ctk::PointerSource, viewport: [f32; 2]) -> Self {
            Self { source, viewport, now: 2_000_000_000, actions: Vec::new() }
        }

        fn hold(&mut self, host: &mut WorkspaceHost, at: [f32; 2]) {
            self.send(host, ctk::PointerPhase::Down, at);
            let due = host.next_timer_ns().expect("a held tile has a hold deadline");
            self.actions.extend(gallery_actions(&host.tick_timers(due).ops));
            self.now = due;
        }

        fn send(&mut self, host: &mut WorkspaceHost, phase: ctk::PointerPhase, at: [f32; 2]) {
            self.now += if phase == ctk::PointerPhase::Down { 400_000_000 } else { 100_000_000 };
            let event = ctk::PointerEvent::from_source(self.source, phase, at, self.viewport, self.now);
            self.actions.extend(gallery_actions(&host.dispatch_pointer(event).ops));
            if phase == ctk::PointerPhase::Down {
                let _ = host.build_scene(self.viewport, 1.0, Some(false), self.now + 10_000_000);
            } else {
                for settle in [50_000_000, 200_000_000, 350_000_000] {
                    let _ = host.build_scene(self.viewport, 1.0, Some(false), self.now + settle);
                }
                self.now += 350_000_000;
            }
        }
    }

    #[test]
    fn select_mode_drags_reorder_at_once_and_a_drop_in_a_slot_moves_the_drawing_there() {
        let viewport = [1200.0_f32, 800.0_f32];
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Touch { id: 1 }] {
            let mut host = gallery_host(viewport, selecting(40));
            let [first, second, third, fourth] = [0, 1, 2, 3].map(|index| gallery_part_rect(&host, item_part(&host, index)));
            let start = rect_center(first);
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, start);
            contact.send(&mut host, ctk::PointerPhase::Move, [start[0], start[1] + 16.0]);
            let slot = [fourth.max_x() - 3.0, fourth.y + fourth.height * 0.5];
            contact.send(&mut host, ctk::PointerPhase::Move, slot);
            for (index, cell) in [(1, first), (2, second), (3, third)] {
                assert_eq!(gallery_part_rect(&host, item_part(&host, index)), cell, "{source:?}: the neighbours reflow over a slot");
            }
            contact.send(&mut host, ctk::PointerPhase::Up, slot);
            assert_eq!(gallery_part_rect(&host, item_part(&host, 1)), first, "{source:?}: the dropped order holds until the gallery answers");
            assert_eq!(
                contact.actions,
                vec![GalleryAction::Reorder {
                    items: vec![GalleryItemKey::Drawing { target: sample_ref("D0") }],
                    before: Some(GalleryItemKey::Drawing { target: sample_ref("D4") }),
                }],
                "{source:?}"
            );
        }
    }

    #[test]
    fn gallery_drag_slides_after_lift_build_and_glides_on_release() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(8);
        let mut host = gallery_host(viewport, view.clone());
        let base = host.snapshot().unwrap().clone();
        let [first, second] = [0, 1].map(|index| gallery_part_rect(&host, item_part(&host, index)));
        let start = rect_center(first);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut now = 2_000_000_000u64;

        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, start, viewport, now));
        now += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [start[0] + 16.0, start[1] + 6.0], viewport, now));
        let _ = host.build_scene(viewport, 1.0, Some(false), now);
        assert_eq!(gallery_part_rect(&host, item_part(&host, 1)), second);

        now += 16_000_000;
        let slot_edge = [second.max_x() - 3.0, second.y + second.height * 0.5];
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, slot_edge, viewport, now));
        let due = host.next_timer_ns().expect("gallery slot rest arms pointer tick");
        let _ = host.tick_timers(due);
        now = due;
        let _ = host.build_scene(viewport, 1.0, Some(false), now);
        assert!((gallery_part_rect(&host, item_part(&host, 1)).x - second.x).abs() < 0.5);
        let _ = host.build_scene(viewport, 1.0, Some(false), now + 60_000_000);
        let mid_slide = gallery_part_rect(&host, item_part(&host, 1));
        assert!(
            mid_slide.x < second.x - 1.0 && mid_slide.x > first.x + 1.0,
            "gallery neighbor must be between slots 60ms after shift: first={first:?}, second={second:?}, mid={mid_slide:?}"
        );
        let _ = host.build_scene(viewport, 1.0, Some(false), now + 300_000_000);
        assert!((gallery_part_rect(&host, item_part(&host, 1)).x - first.x).abs() < 0.5);

        now += 320_000_000;
        let beside = [second.max_x() - 3.0, second.max_y() - 3.0];
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, beside, viewport, now));
        let _ = host.build_scene(viewport, 1.0, Some(false), now);
        now += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, beside, viewport, now));
        let moved = view.items.remove(0);
        view.items.insert(1, moved);
        owner_answers(&mut host, &base, view, now);
        let _ = host.build_scene(viewport, 1.0, Some(false), now);
        let at_release = gallery_part_rect(&host, item_part(&host, 1));
        assert!(at_release.x > second.x + 40.0 && at_release.y > second.y + 40.0, "release starts from pointer: {at_release:?}");
        let _ = host.build_scene(viewport, 1.0, Some(false), now + 60_000_000);
        let mid_land = gallery_part_rect(&host, item_part(&host, 1));
        assert!(
            mid_land.x > second.x + 1.0 && mid_land.x < at_release.x - 1.0 && mid_land.y > second.y + 1.0 && mid_land.y < at_release.y - 1.0,
            "dropped gallery card must glide between pointer and slot: second={second:?}, at_release={at_release:?}, mid_land={mid_land:?}"
        );
        let _ = host.build_scene(viewport, 1.0, Some(false), now + 300_000_000);
        let landed = gallery_part_rect(&host, item_part(&host, 1));
        assert!((landed.x - second.x).abs() < 0.5 && (landed.y - second.y).abs() < 0.5);
    }

    #[test]
    fn escape_and_back_cancel_gallery_drag_and_do_nothing_else() {
        let viewport = [1200.0_f32, 800.0_f32];
        for via_back in [false, true] {
            let mut view = selecting(8);
            view.route = GalleryRoute::Stack { name: "Studies".into() };
            view.can_return_to_canvas = true;
            let mut host = gallery_host(viewport, view);
            let [first, second, fourth] = [0, 1, 3].map(|index| gallery_part_rect(&host, item_part(&host, index)));
            let start = rect_center(first);
            let mut contact = Contact::new(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, start);
            contact.send(&mut host, ctk::PointerPhase::Move, [start[0], start[1] + 16.0]);
            contact.send(&mut host, ctk::PointerPhase::Move, [fourth.max_x() - 3.0, fourth.y + fourth.height * 0.5]);
            assert_eq!(gallery_part_rect(&host, item_part(&host, 1)), first);

            let now = contact.now + 16_000_000;
            let out = if via_back {
                host.handle_back_gesture(crate::BackGesture::Committed, now)
            } else {
                host.key_event(&key(KEYSYM_ESCAPE), now)
            };
            assert!(out.consumed, "via_back={via_back}");
            assert!(out.ops.is_empty(), "via_back={via_back}: cancelling a drag must do nothing else: {:?}", out.ops);
            assert!(!host.has_pointer_capture(), "via_back={via_back}");

            for dt in [16_000_000, 400_000_000] {
                let _ = host.build_scene(viewport, 1.0, Some(false), now + dt);
            }
            assert_eq!(gallery_part_rect(&host, item_part(&host, 0)), first, "via_back={via_back}");
            assert_eq!(gallery_part_rect(&host, item_part(&host, 1)), second, "via_back={via_back}");
        }
    }

    #[test]
    fn large_gallery_caches_key_index_per_snapshot_and_idle_builds_skip_offscreen_work() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(1_000);
        let mut host = gallery_host(viewport, view.clone());
        let base = host.snapshot().unwrap().clone();

        assert_eq!(host.gallery_key_cache_state(), None, "idle build builds no key index");
        let visible_idle = host.gallery_item_rects_len();
        assert!(visible_idle > 0 && visible_idle < 100, "only visible cards are laid out: {visible_idle}");

        let [first, third] = [0, 2].map(|index| gallery_part_rect(&host, item_part(&host, index)));
        let start = rect_center(first);
        let mut contact = Contact::new(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, viewport);
        contact.send(&mut host, ctk::PointerPhase::Down, start);
        assert_eq!(host.gallery_key_cache_state(), None, "pointer down before drag builds no key index");
        contact.send(&mut host, ctk::PointerPhase::Move, [start[0], start[1] + 16.0]);
        let (ptr_after_lift, len_after_lift) = host.gallery_key_cache_state().expect("drag builds key cache once");
        assert_eq!(len_after_lift, 1_000);

        for step in 1..=5 {
            let x = start[0] + (third.max_x() - 3.0 - start[0]) * (step as f32 / 5.0);
            contact.send(&mut host, ctk::PointerPhase::Move, [x, start[1]]);
            assert_eq!(
                host.gallery_key_cache_state(),
                Some((ptr_after_lift, 1_000)),
                "moves and builds on the same snapshot reuse the cached key index"
            );
            let visible_held = host.gallery_item_rects_len();
            assert!(visible_held > 0 && visible_held < 100, "held build only lays out visible cards: {visible_held}");
        }
        contact.send(&mut host, ctk::PointerPhase::Up, [third.max_x() - 3.0, start[1]]);

        let moved = view.items.remove(0);
        view.items.insert(2, moved);
        owner_answers(&mut host, &base, view.clone(), contact.now + 16_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), contact.now + 32_000_000);

        owner_answers(&mut host, &base, view, contact.now + 64_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), contact.now + 80_000_000);
        assert_eq!(host.gallery_key_cache_state(), None, "idle build on next snapshot drops stale cache without rebuilding");
    }

    #[test]
    fn resize_after_finished_gallery_drag_places_cards_at_once() {
        let wide = [1200.0_f32, 800.0_f32];
        let narrow = [760.0_f32, 800.0_f32];
        let mut view = selecting(8);
        let mut host = gallery_host(wide, view.clone());
        let base = host.snapshot().unwrap().clone();
        let [first, fourth] = [0, 3].map(|index| gallery_part_rect(&host, item_part(&host, index)));
        let start = rect_center(first);
        let mut contact = Contact::new(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, wide);
        contact.send(&mut host, ctk::PointerPhase::Down, start);
        contact.send(&mut host, ctk::PointerPhase::Move, [start[0], start[1] + 16.0]);
        let slot = [fourth.max_x() - 3.0, fourth.y + fourth.height * 0.5];
        contact.send(&mut host, ctk::PointerPhase::Move, slot);
        contact.send(&mut host, ctk::PointerPhase::Up, slot);

        let moved = view.items.remove(0);
        view.items.insert(3, moved);
        owner_answers(&mut host, &base, view.clone(), contact.now + 16_000_000);
        for dt in [32_000_000, 450_000_000] {
            let _ = host.build_scene(wide, 1.0, Some(false), contact.now + dt);
        }

        let reference = gallery_host(narrow, view);
        let resize_t = contact.now + 500_000_000;
        let _ = host.build_scene(narrow, 1.0, Some(false), resize_t);
        for index in 0..8 {
            assert_eq!(
                gallery_part_rect(&host, item_part(&host, index)),
                gallery_part_rect(&reference, item_part(&reference, index)),
                "card {index} must snap immediately on resize after a finished drag"
            );
        }
    }

    #[test]
    fn wheel_and_resize_during_gallery_drag_reaim_against_live_layout() {
        let wide = [1200.0_f32, 800.0_f32];
        let narrow = [680.0_f32, 800.0_f32];
        let mut host = gallery_host(wide, selecting(40));
        let scroll_key = layer_ui_kit::components::gallery::gallery_scroll_key();
        let [first, second] = [0, 1].map(|index| gallery_part_rect(&host, item_part(&host, index)));
        let start = rect_center(first);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut now = 2_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, start, wide, now));
        now += 16_000_000;
        let aim_pos = [second.x + 4.0, rect_center(second)[1]];
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, aim_pos, wide, now));
        let _ = host.build_scene(wide, 1.0, Some(false), now);

        now += 16_000_000;
        let scrolled = host.scroll_event(aim_pos, [0.0, 260.0], now);
        assert!(scrolled.consumed);
        assert!(host.scroll_offset(scroll_key) > 100.0);
        let due = host.next_timer_ns().expect("wheel scroll during drag arms a re-aim tick");
        let _ = host.tick_timers(due);
        let _ = host.build_scene(wide, 1.0, Some(false), due + 250_000_000);

        now = due + 300_000_000;
        let _ = host.build_scene(narrow, 1.0, Some(false), now);
        let resize_due = host.next_timer_ns().expect("resize during drag arms a re-aim tick");
        let _ = host.tick_timers(resize_due);
        let _ = host.build_scene(narrow, 1.0, Some(false), resize_due + 250_000_000);

        let drop_t = resize_due + 300_000_000;
        let up = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, aim_pos, narrow, drop_t));
        assert!(matches!(
            gallery_actions(&up.ops).as_slice(),
            [GalleryAction::Reorder { items, before: Some(before) }]
                if items == &[GalleryItemKey::Drawing { target: sample_ref("D0") }]
                    && before != &GalleryItemKey::Drawing { target: sample_ref("D1") }
        ), "re-aimed drop should land on a lower scrolled/resized slot: {:?}", gallery_actions(&up.ops));
    }

    #[test]
    fn a_drag_over_a_tiles_centre_keeps_it_in_place_and_dropping_there_makes_a_folder() {
        let viewport = [1200.0_f32, 800.0_f32];
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Pen { tool_id: 0 }] {
            let mut host = gallery_host(viewport, selecting(8));
            let tile = |host: &WorkspaceHost, index| gallery_part_rect(host, item_part(host, index));
            let (first, second, third) = (tile(&host, 0), tile(&host, 1), tile(&host, 2));
            let start = rect_center(first);
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, start);
            contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
            contact.send(&mut host, ctk::PointerPhase::Move, [second.max_x() - 3.0, rect_center(second)[1]]);
            assert_eq!(tile(&host, 1), first, "{source:?}: the slot after the second tile moves it back");
            for nudge in [[-6.0, 0.0], [0.0, 0.0], [5.0, -4.0], [0.0, 6.0]] {
                let centre = rect_center(third);
                contact.send(&mut host, ctk::PointerPhase::Move, [centre[0] + nudge[0], centre[1] + nudge[1]]);
                assert_eq!(tile(&host, 2), third, "{source:?}: a centre target never reflows away");
            }
            contact.send(&mut host, ctk::PointerPhase::Up, rect_center(third));
            assert_eq!(
                contact.actions,
                vec![GalleryAction::Stack { targets: vec![sample_ref("D2"), sample_ref("D0")], into_stack: None }],
                "{source:?}"
            );
        }
    }

    #[test]
    fn coming_down_onto_a_tiles_top_edge_keeps_it_in_place_so_its_centre_still_makes_a_folder() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut host = gallery_host(viewport, selecting(12));
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let below = (1..12).find(|&index| gallery_part_rect(&host, item_part(&host, index)).y > first.max_y()).expect("a second row");
        let target = gallery_part_rect(&host, item_part(&host, below));
        let mut contact = Contact::new(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, viewport);
        let start = rect_center(first);
        contact.send(&mut host, ctk::PointerPhase::Down, start);
        contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
        contact.send(&mut host, ctk::PointerPhase::Move, [target.x + target.width * 0.75, target.y + 4.0]);
        assert_eq!(gallery_part_rect(&host, item_part(&host, below)), target, "the tile being approached stays put");
        contact.send(&mut host, ctk::PointerPhase::Move, rect_center(target));
        contact.send(&mut host, ctk::PointerPhase::Up, rect_center(target));
        assert_eq!(
            contact.actions,
            vec![GalleryAction::Stack { targets: vec![sample_ref(&format!("D{below}")), sample_ref("D0")], into_stack: None }]
        );
    }

    #[test]
    fn approaching_a_tile_from_its_far_side_reaches_its_centre_and_makes_a_folder() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut host = gallery_host(viewport, selecting(12));
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let below = (1..12).find(|&index| gallery_part_rect(&host, item_part(&host, index)).y > first.max_y()).expect("a second row");
        let target = gallery_part_rect(&host, item_part(&host, below));
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut actions = Vec::new();
        let mut now = 2_000_000_000;
        let mut send = |host: &mut WorkspaceHost, phase, at: [f32; 2]| {
            now += 16_000_000;
            let event = ctk::PointerEvent::from_source(mouse, phase, at, viewport, now);
            actions.extend(gallery_actions(&host.dispatch_pointer(event).ops));
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
        };
        let start = rect_center(first);
        send(&mut host, ctk::PointerPhase::Down, start);
        send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
        send(&mut host, ctk::PointerPhase::Move, [target.x + target.width * 0.5, target.max_y() - 4.0]);
        assert_eq!(gallery_part_rect(&host, item_part(&host, below)), target, "passing over its far edge leaves the tile in place");
        send(&mut host, ctk::PointerPhase::Move, rect_center(target));
        send(&mut host, ctk::PointerPhase::Up, rect_center(target));
        assert_eq!(
            actions,
            vec![GalleryAction::Stack { targets: vec![sample_ref(&format!("D{below}")), sample_ref("D0")], into_stack: None }]
        );
    }

    #[test]
    fn a_tile_dragged_to_the_grid_bottom_edge_keeps_scrolling_while_the_pointer_rests_there() {
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Touch { id: 1 }] {
            rest_at_the_bottom_edge(source);
        }
    }

    fn rest_at_the_bottom_edge(source: ctk::PointerSource) {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut host = gallery_host(viewport, selecting(60));
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let send = |host: &mut WorkspaceHost, phase, at: [f32; 2], now: u64| {
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(source, phase, at, viewport, now));
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
        };
        let start = rect_center(first);
        send(&mut host, ctk::PointerPhase::Down, start, 2_000_000_000);
        send(&mut host, ctk::PointerPhase::Move, [start[0], start[1] + 16.0], 2_016_000_000);
        let edge = [start[0], viewport[1] - 4.0];
        send(&mut host, ctk::PointerPhase::Move, edge, 2_032_000_000);
        let rested = gallery_part_rect(&host, item_part(&host, 1)).y;
        let mut now = 2_032_000_000;
        for _ in 0..30 {
            let due = host.next_timer_ns().unwrap_or_else(|| panic!("{source:?}: a resting drag at the edge keeps a tick"));
            assert!(due > now && due - now <= 50_000_000, "{source:?}: the next step is due within a frame or two: {now} -> {due}");
            now = due;
            let _ = host.tick_timers(now);
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
        }
        let scrolled = rested - gallery_part_rect(&host, item_part(&host, 1)).y;
        assert!(scrolled > 60.0, "{source:?}: the grid scrolled {scrolled} px while the pointer rested at its bottom edge");
        send(&mut host, ctk::PointerPhase::Up, edge, now + 1_000_000);
        let settled = gallery_part_rect(&host, item_part(&host, 1)).y;
        if let Some(due) = host.next_timer_ns() {
            let _ = host.tick_timers(due);
            let _ = host.build_scene(viewport, 1.0, Some(false), due);
        }
        assert_eq!(gallery_part_rect(&host, item_part(&host, 1)).y, settled, "{source:?}: letting go stops the scroll");
    }

    #[test]
    fn a_drop_on_the_gap_a_tile_is_still_sliding_out_of_reorders_instead_of_making_a_folder() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut host = gallery_host(viewport, selecting(8));
        let [first, second, third] = [0, 1, 2].map(|index| gallery_part_rect(&host, item_part(&host, index)));
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut actions = Vec::new();
        let mut send = |host: &mut WorkspaceHost, phase, at: [f32; 2], now: u64| {
            let event = ctk::PointerEvent::from_source(mouse, phase, at, viewport, now);
            actions.extend(gallery_actions(&host.dispatch_pointer(event).ops));
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
        };
        let start = rect_center(first);
        send(&mut host, ctk::PointerPhase::Down, start, 2_000_000_000);
        send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]], 2_016_000_000);
        send(&mut host, ctk::PointerPhase::Move, [third.x + 3.0, rect_center(third)[1]], 2_032_000_000);
        let rested = 2_032_000_000 + ctk::SLOT_REST_NS;
        let _ = host.build_scene(viewport, 1.0, Some(false), rested);
        assert_eq!(gallery_part_rect(&host, item_part(&host, 1)), second, "the slide has only begun");
        send(&mut host, ctk::PointerPhase::Move, rect_center(second), rested + 1_000_000);
        send(&mut host, ctk::PointerPhase::Up, rect_center(second), rested + 2_000_000);
        assert_eq!(
            actions,
            vec![GalleryAction::Reorder {
                items: vec![GalleryItemKey::Drawing { target: sample_ref("D0") }],
                before: Some(GalleryItemKey::Drawing { target: sample_ref("D2") }),
            }]
        );
    }

    #[test]
    fn a_touch_or_pen_down_on_a_coasting_gallery_stops_the_fling_and_starts_no_reorder_hold() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(40);
        view.select_mode = false;
        let key = layer_ui_kit::components::gallery::gallery_scroll_key();
        let ms = 1_000_000u64;

        for source in [ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 0 }] {
            let mut host = gallery_host(viewport, view.clone());
            let mut seq = 1u64;
            let mut built = host.build_scene(viewport, 1.0, Some(false), 1_000 * ms);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            let mut comp = ctk::CompositorMotionState::new();
            let scroll_id = host.latest_layout().scroll_bindings.get(&key).expect("gallery binding").scroll_id;
            let start = rect_center(gallery_part_rect(&host, item_part(&host, 1)));
            let apply_effects = |comp: &mut ctk::CompositorMotionState, ops: &[AppOutputOp]| {
                for op in ops {
                    match op {
                        AppOutputOp::Effect(ctk::Effect::ScrollTo(k, y)) if *k == key => comp.set_scroll_offset(scroll_id, *y),
                        AppOutputOp::Effect(effect) => comp.apply_effects(std::slice::from_ref(effect)),
                        _ => {}
                    }
                }
            };
            let ack_scroll = |host: &mut WorkspaceHost, comp: &ctk::CompositorMotionState, seq: u64, offset_y: f32| {
                host.ack_presented_scrolls(seq, Arc::from([ctk::PresentedScroll { key, offset_y, coasting: comp.is_scroll_coasting(key) }]));
            };
            let mut t = 1_000 * ms;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Down, start, viewport, t).with_device_ns(t));
            for step in 1..=4 {
                t += 8 * ms;
                let out = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Move, [start[0], start[1] - 25.0 * step as f32], viewport, t).with_device_ns(t));
                apply_effects(&mut comp, &out.ops);
            }
            t += 8 * ms;
            let up = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Up, [start[0], start[1] - 100.0], viewport, t).with_device_ns(t));
            apply_effects(&mut comp, &up.ops);
            assert!(comp.is_active(), "{source:?}: gallery fling must be coasting after release");

            let mut caught = 0.0;
            for frame in 1..=10u64 {
                if frame % 4 == 0 {
                    seq += 1;
                    built = host.build_scene(viewport, 1.0, Some(false), t);
                    host.record_submitted_scene(seq);
                    host.ack_scene_presented(seq);
                    comp.sync_from(&built.motion);
                    comp.clear_scroll_offsets();
                }
                t += 8 * ms;
                let mut scene = built.scene.clone();
                let step = comp.apply_and_step(t, &mut scene);
                for (k, y) in step.scroll_updates { host.sync_scroll_offset(k, y); }
                caught = scene.scrolls.get(scroll_id).unwrap().offset.current()[1];
                ack_scroll(&mut host, &comp, seq, caught);
            }
            assert!(comp.is_active() && caught > 100.0, "{source:?}: gallery must still coast 80 ms later: {caught}");
            seq += 1;
            built = host.build_scene(viewport, 1.0, Some(false), t);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            comp.sync_from(&built.motion);
            comp.clear_scroll_offsets();
            ack_scroll(&mut host, &comp, seq, caught);

            let tile_pt = host.latest_layout().hits.iter().find_map(|(r, h)| {
                let Some(GalleryPart::Item(_)) = host.latest_layout().parts.gallery(*h) else { return None };
                let c = rect_center(*r);
                (c[1] > 120.0 && c[1] < viewport[1] - 40.0).then_some(c)
            }).expect("visible gallery tile after coasting");
            t += ms;
            let down = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Down, tile_pt, viewport, t).with_device_ns(t));
            apply_effects(&mut comp, &down.ops);
            assert!(!comp.is_active(), "{source:?}: Down on coasting gallery must stop the fling");
            ack_scroll(&mut host, &comp, seq, caught);
            let held = host.tick_timers(t + ctk::LONG_PRESS_NS + 50 * ms);
            assert!(gallery_actions(&held.ops).is_empty(),
                "{source:?}: holding after stopping a coasting gallery must start no hold-to-reorder: {:?}",
                gallery_actions(&held.ops));
            let lifted = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Up, tile_pt, viewport, t + ctk::LONG_PRESS_NS + 60 * ms).with_device_ns(t + ctk::LONG_PRESS_NS + 60 * ms));
            assert!(gallery_actions(&lifted.ops).is_empty(),
                "{source:?}: lift after holding stopped gallery must emit no gallery action: {:?}",
                gallery_actions(&lifted.ops));

            let rest_t = t + ctk::LONG_PRESS_NS + 120 * ms;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Down, tile_pt, viewport, rest_t).with_device_ns(rest_t));
            let rest_held = host.tick_timers(rest_t + ctk::LONG_PRESS_NS + 50 * ms);
            assert!(gallery_actions(&rest_held.ops).iter().any(|a| matches!(a, GalleryAction::StartSelecting { .. })),
                "{source:?}: positive control — holding on now-resting gallery must start hold-to-reorder");
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Up, tile_pt, viewport, rest_t + ctk::LONG_PRESS_NS + 60 * ms).with_device_ns(rest_t + ctk::LONG_PRESS_NS + 60 * ms));
        }
    }

    #[test]
    fn in_select_mode_a_touch_drag_from_empty_space_and_the_wheel_over_a_tile_scroll_instead_of_moving_tiles() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut host = gallery_host(viewport, selecting(40));
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let size_line = {
            let name = gallery_part_rect(&host, item_title_part(&host, 0));
            [name.x + name.width * 0.5, name.max_y() + 8.0]
        };
        let mut contact = Contact::new(ctk::PointerSource::Touch { id: 1 }, viewport);
        contact.send(&mut host, ctk::PointerPhase::Down, size_line);
        for step in 1..=6 {
            contact.send(&mut host, ctk::PointerPhase::Move, [size_line[0], size_line[1] - 40.0 * step as f32]);
        }
        contact.send(&mut host, ctk::PointerPhase::Up, [size_line[0], size_line[1] - 240.0]);
        assert!(contact.actions.is_empty(), "{:?}", contact.actions);
        let scrolled = gallery_part_rect(&host, item_part(&host, 0));
        assert!(scrolled.y < first.y - 100.0, "the grid scrolled");
        let tile = rect_center(gallery_part_rect(&host, item_part(&host, 9)));
        assert!(host.scroll_event(tile, [0.0, -120.0], contact.now + 400_000_000).consumed, "the wheel over a tile scrolls");
        let _ = host.build_scene(viewport, 1.0, Some(false), contact.now + 800_000_000);
        assert!(gallery_part_rect(&host, item_part(&host, 0)).y > scrolled.y, "the wheel over a tile scrolls");
    }

    #[test]
    fn a_touchpad_flick_over_the_drawings_grid_glides_after_the_fingers_lift_and_wheel_notches_do_not() {
        let viewport = [1200.0_f32, 800.0_f32];
        let start = 2_000_000_000u64;
        let glide = |ops: &[AppOutputOp]| ops.iter().find_map(|op| match op { AppOutputOp::Effect(ctk::Effect::StartFling(f)) => Some(*f), _ => None });
        let mut host = gallery_host(viewport, selecting(40));
        let tile = rect_center(gallery_part_rect(&host, item_part(&host, 4)));
        let (mut last, mut shown) = (start, 0.0);
        let flick = [3.0, 8.0, 12.0, 14.0, 14.0, 15.0].into_iter().chain([16.0; 16]);
        for (i, dy) in flick.enumerate() {
            last = start + i as u64 * 8_000_000;
            let out = host.scroll_event_for_scene(ctk::ScrollInput::new(tile, [0.0, dy], last).with_gesture(ctk::ScrollGesture::Stream(ctk::GlideSource::App), last), 0, None);
            assert!(out.consumed && glide(&out.ops).is_none(), "the grid follows the fingers while they are down, even as other tiles pass under them");
            shown = out.ops.iter().fold(shown, |shown, op| match op { AppOutputOp::Effect(ctk::Effect::ScrollTo(_, y)) => *y, _ => shown });
            let _ = host.build_scene(viewport, 1.0, Some(false), last);
        }
        assert!(shown > 300.0, "the fingers scrolled the grid past a whole row: {shown}");
        let due = host.next_timer_ns().expect("the grid waits for the fingers to lift");
        assert_eq!(due, last + ctk::SCROLL_GESTURE_GAP_NS);
        let fling = glide(&host.tick_timers(due).ops).expect("the grid glides on once the fingers lift");
        assert_eq!(fling.key, layer_ui_kit::components::gallery::gallery_scroll_key());
        assert!(fling.velocity_y > 1000.0, "the glide carries the flick's speed: {}", fling.velocity_y);

        let mut host = gallery_host(viewport, selecting(40));
        for i in 0..3 {
            last = start + i * 16_000_000;
            assert!(glide(&host.scroll_event(tile, [0.0, 120.0], last).ops).is_none());
        }
        assert!(glide(&host.tick_timers(last + ctk::SCROLL_GESTURE_GAP_NS).ops).is_none(), "wheel notches never glide");
    }

    #[test]
    fn outside_select_mode_a_drag_on_a_tile_never_moves_it_and_touch_scrolls_the_grid() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(40);
        view.select_mode = false;
        let sources = [
            ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            ctk::PointerSource::Pen { tool_id: 0 },
            ctk::PointerSource::Touch { id: 1 },
        ];
        for source in sources {
            let mut host = gallery_host(viewport, view.clone());
            let [first, second, fifth] = [0, 1, 4].map(|index| gallery_part_rect(&host, item_part(&host, index)));
            let start = rect_center(first);
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, start);
            for step in 1..=6 {
                contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 30.0 * step as f32, start[1] - 40.0 * step as f32]);
            }
            let end = [start[0] + 180.0, start[1] - 240.0];
            contact.send(&mut host, ctk::PointerPhase::Up, end);
            assert!(contact.actions.is_empty(), "{source:?}: {:?}", contact.actions);
            let moved = gallery_part_rect(&host, item_part(&host, 1));
            match source {
                ctk::PointerSource::Mouse { .. } => {
                    assert_eq!(moved, second, "the grid stays put under a mouse");
                    assert_eq!(gallery_part_rect(&host, item_part(&host, 4)), fifth, "nothing reflows");
                }
                ctk::PointerSource::Touch { .. } => assert!(moved.y < second.y - 100.0, "touch scrolls the grid"),
                _ => {}
            }
        }
    }

    fn ghost_at(host: &mut WorkspaceHost, viewport: [f32; 2], now: u64, picture: ctk_scene::Rect, at: [f32; 2]) -> bool {
        let size = [picture.width, picture.height].map(|side| side * layer_ui_kit::metrics::gallery::DRAG_GHOST_SCALE);
        let near = |a: [f32; 2], b: [f32; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5);
        host.build_scene(viewport, 1.0, Some(false), now).scene.display_list.commands.iter().any(|cmd| {
            matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, .. } if near([rect.width, rect.height], size) && near(rect_center(*rect), at))
        })
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Ending { OnFolder, AtOrigin, Escape }

    #[test]
    fn holding_a_tile_then_dragging_starts_selecting_it_and_carries_it_like_a_select_mode_drag() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(6);
        view.select_mode = false;
        view.items.insert(2, studies_stack(2));
        let mut selected = view.clone();
        selected.select_mode = true;
        selected.selected = BTreeSet::from([sample_ref("D0")]);
        selected.selected_count = 1;
        let held = GalleryAction::StartSelecting { item: GalleryItemKey::Drawing { target: sample_ref("D0") } };
        let into_studies = GalleryAction::Stack { targets: vec![sample_ref("D0")], into_stack: Some("Studies".into()) };
        let sources = [
            ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            ctk::PointerSource::Touch { id: 1 },
            ctk::PointerSource::Pen { tool_id: 0 },
        ];
        for source in sources {
            for published in [false, true] {
                for ending in [Ending::OnFolder, Ending::AtOrigin, Ending::Escape] {
                    let mut host = gallery_host(viewport, view.clone());
                    let picture = gallery_part_rect(&host, item_part(&host, 0));
                    let start = rect_center(picture);
                    let folder = rect_center(gallery_part_rect(&host, item_part(&host, 2)));
                    let mut contact = Contact::new(source, viewport);
                    contact.hold(&mut host, start);
                    assert_eq!(contact.actions, vec![held.clone()], "{source:?}: the hold starts selecting before any movement");
                    if published {
                        let snap = (**host.snapshot().expect("a gallery snapshot")).clone();
                        host.update_snapshot(gallery_snapshot(&snap, selected.clone()), contact.now);
                    }
                    contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
                    contact.send(&mut host, ctk::PointerPhase::Move, folder);
                    assert!(ghost_at(&mut host, viewport, contact.now, picture, folder), "{source:?} {published}: the held tile follows the contact");
                    match ending {
                        Ending::OnFolder => contact.send(&mut host, ctk::PointerPhase::Up, folder),
                        Ending::AtOrigin => {
                            contact.send(&mut host, ctk::PointerPhase::Move, start);
                            contact.send(&mut host, ctk::PointerPhase::Up, start);
                        }
                        Ending::Escape => {
                            contact.actions.extend(gallery_actions(&host.key_event(&key(KEYSYM_ESCAPE), contact.now + 1).ops));
                            assert!(!ghost_at(&mut host, viewport, contact.now + 2, picture, folder), "{source:?} {published}: Escape puts the tile back");
                            contact.send(&mut host, ctk::PointerPhase::Up, folder);
                        }
                    }
                    let expected = if ending == Ending::OnFolder { vec![held.clone(), into_studies.clone()] } else { vec![held.clone()] };
                    assert_eq!(contact.actions, expected, "{source:?} published {published} {ending:?}");
                }
            }
            let mut folder_selected = view.clone();
            folder_selected.select_mode = true;
            folder_selected.selected_folders = BTreeSet::from(["Studies".to_owned()]);
            folder_selected.selected_count = 1;
            let mut host = gallery_host(viewport, view.clone());
            let first = gallery_part_rect(&host, item_part(&host, 0));
            let folder = rect_center(gallery_part_rect(&host, item_part(&host, 2)));
            let mut contact = Contact::new(source, viewport);
            contact.hold(&mut host, folder);
            let snap = (**host.snapshot().expect("a gallery snapshot")).clone();
            host.update_snapshot(gallery_snapshot(&snap, folder_selected), contact.now);
            let _ = host.build_scene(viewport, 1.0, Some(false), contact.now + 1_000_000);
            contact.send(&mut host, ctk::PointerPhase::Move, [folder[0] - 16.0, folder[1]]);
            let slot = [first.x + 3.0, rect_center(first)[1]];
            contact.send(&mut host, ctk::PointerPhase::Move, slot);
            contact.send(&mut host, ctk::PointerPhase::Up, slot);
            let studies = GalleryItemKey::Folder { name: "Studies".into() };
            assert_eq!(
                contact.actions,
                vec![
                    GalleryAction::StartSelecting { item: studies.clone() },
                    GalleryAction::Reorder { items: vec![studies], before: Some(GalleryItemKey::Drawing { target: sample_ref("D0") }) },
                ],
                "{source:?}: a held folder moves to the slot it is dropped in"
            );
        }
    }

    #[test]
    fn in_select_mode_a_folder_toggles_moves_with_the_selection_and_ungroups_from_the_bar() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(4);
        view.items.insert(1, studies_stack(2));
        view.selected = BTreeSet::from([sample_ref("D0")]);
        view.selected_folders = BTreeSet::from(["Studies".to_owned()]);
        view.selected_count = 2;
        view.bulk_actions = vec![layer_ui::gallery::GalleryBulkAction {
            kind: layer_ui::gallery::GalleryBulkActionKind::Ungroup,
            label: "Ungroup".into(),
            enabled: true,
            destructive: false,
        }];
        let studies = GalleryItemKey::Folder { name: "Studies".into() };
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Touch { id: 1 }] {
            let mut host = gallery_host(viewport, view.clone());
            let folder = rect_center(gallery_part_rect(&host, item_part(&host, 1)));
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, folder);
            contact.send(&mut host, ctk::PointerPhase::Up, folder);
            assert_eq!(contact.actions, vec![GalleryAction::ToggleSelectFolder { name: "Studies".into() }], "{source:?}");

            let ungroup = rect_center(gallery_part_rect(&host, GalleryPart::BulkUngroup));
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, ungroup);
            contact.send(&mut host, ctk::PointerPhase::Up, ungroup);
            assert_eq!(contact.actions, vec![GalleryAction::Ungroup { names: vec!["Studies".into()], location: None }], "{source:?}");

            let last = rect_center(gallery_part_rect(&host, item_part(&host, 4)));
            let mut contact = Contact::new(source, viewport);
            contact.send(&mut host, ctk::PointerPhase::Down, folder);
            contact.send(&mut host, ctk::PointerPhase::Move, [folder[0] + 16.0, folder[1]]);
            contact.send(&mut host, ctk::PointerPhase::Move, last);
            contact.send(&mut host, ctk::PointerPhase::Up, last);
            assert!(
                matches!(&contact.actions[..], [GalleryAction::Reorder { items, .. }] if *items == [GalleryItemKey::Drawing { target: sample_ref("D0") }, studies.clone()]),
                "{source:?}: a folder in the selection moves with it and never nests: {:?}",
                contact.actions
            );
        }
    }

    #[test]
    fn holding_a_folder_then_pressing_bar_delete_sends_delete_selected_for_mouse_touch_and_pen() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut view = selecting(2);
        view.select_mode = false;
        view.items.insert(1, studies_stack(0));
        let mut folder_selected = view.clone();
        folder_selected.select_mode = true;
        folder_selected.selected_folders = BTreeSet::from(["Studies".to_owned()]);
        folder_selected.selected_count = 1;
        let sources = [
            ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            ctk::PointerSource::Touch { id: 1 },
            ctk::PointerSource::Pen { tool_id: 0 },
        ];
        for source in sources {
            let mut host = gallery_host(viewport, view.clone());
            let folder = rect_center(gallery_part_rect(&host, item_part(&host, 1)));
            let mut contact = Contact::new(source, viewport);
            contact.hold(&mut host, folder);
            contact.send(&mut host, ctk::PointerPhase::Up, folder);
            assert_eq!(
                contact.actions,
                vec![GalleryAction::StartSelecting { item: GalleryItemKey::Folder { name: "Studies".into() } }],
                "{source:?}"
            );

            let snap = (**host.snapshot().expect("gallery snapshot")).clone();
            host.update_snapshot(gallery_snapshot(&snap, folder_selected.clone()), contact.now + 1_000_000);
            let _ = host.build_scene(viewport, 1.0, Some(false), contact.now + 2_000_000);

            let delete_btn = rect_center(gallery_part_rect(&host, GalleryPart::BulkDelete));
            contact.actions.clear();
            contact.send(&mut host, ctk::PointerPhase::Down, delete_btn);
            contact.send(&mut host, ctk::PointerPhase::Up, delete_btn);
            assert_eq!(contact.actions, vec![GalleryAction::DeleteSelected], "{source:?}");
        }
    }

    #[test]
    fn bar_more_menu_and_selection_menu_send_selection_actions_for_mouse_touch_and_pen() {
        let local = GalleryItemKey::Drawing { target: GalleryRef { folder: FolderId::fallback(), entry: GalleryEntryId("Local.capy".into()) } };
        let work = GalleryItemKey::Folder { name: "Work".into() };
        let mut mixed = bar_view(Some(&[work.clone(), local.clone()]));
        mixed.capabilities.share_files = true;
        mixed.bulk_actions.iter_mut().filter(|a| a.kind == layer_ui::gallery::GalleryBulkActionKind::Share).for_each(|a| a.enabled = true);
        let menu_actions = |host: &WorkspaceHost| -> Vec<GalleryAction> {
            host.active_menu_popup().unwrap().items.iter()
                .filter_map(|i| match &i.action { Some(UiAction::Gallery { action }) => Some(action.clone()), _ => None }).collect()
        };
        for source in [ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 0 }] {
            let mut host = gallery_host(WIDE_BAR, mixed.clone());
            let tap = |host: &mut WorkspaceHost, vp, part| {
                let pt = rect_center(gallery_part_rect(host, part));
                let mut c = Contact::new(source, vp);
                c.send(host, ctk::PointerPhase::Down, pt);
                c.send(host, ctk::PointerPhase::Up, pt);
                c.actions
            };
            for (part, expected) in [(GalleryPart::BulkShare, GalleryAction::ShareSelected), (GalleryPart::BulkDuplicate, GalleryAction::DuplicateSelected), (GalleryPart::BulkStack, GalleryAction::MoveSelected { into_stack: None }), (GalleryPart::BulkMoveToPrimary, GalleryAction::MoveSelectedToPrimary)] {
                assert_eq!(tap(&mut host, WIDE_BAR, part), vec![expected], "{source:?} {part:?}");
            }
            let mut phone = gallery_host(COMPACT_BAR, mixed.clone());
            let _ = tap(&mut phone, COMPACT_BAR, GalleryPart::BulkMore);
            let more = menu_actions(&phone);
            assert!(more.contains(&GalleryAction::DuplicateSelected) && more.contains(&GalleryAction::MoveSelectedToPrimary), "{source:?}: {more:?}");
            let card = rect_center(gallery_part_rect(&host, item_part(&host, 0)));
            if matches!(source, ctk::PointerSource::Mouse { .. }) {
                let _ = host.secondary_click_for_scene(ctk::SecondaryClickEvent { source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary }, pos: card, modifiers: Default::default(), now_ns: 2_000_000_000 }, 0, None);
            } else {
                let _ = hold(&mut host, source, card, WIDE_BAR, 2_000_000_000);
            }
            let sel = menu_actions(&host);
            assert!(sel.contains(&GalleryAction::DuplicateSelected) && sel.contains(&GalleryAction::ShareSelected) && sel.contains(&GalleryAction::DeleteSelected), "{source:?}: {sel:?}");
        }
        let (mut export_two, export_one) = (bar_view(Some(&[work, local.clone()])), bar_view(Some(&[local])));
        export_two.bulk_actions.iter_mut().filter(|a| a.kind == layer_ui::gallery::GalleryBulkActionKind::Duplicate).for_each(|a| a.enabled = false);
        let btn_disabled = |vp, v: &GalleryView, id| bar_buttons(&mut gallery_host(vp, v.clone()), vp).into_iter().find(|(_, n)| n.author_id() == Some(id)).unwrap().1.is_disabled();
        for vp in [WIDE_BAR, COMPACT_BAR] {
            assert!(btn_disabled(vp, &export_two, "gallery-bulk-share") && !btn_disabled(vp, &export_one, "gallery-bulk-share"), "{vp:?}");
        }
        assert!(btn_disabled(WIDE_BAR, &export_two, "gallery-bulk-duplicate") && !btn_disabled(WIDE_BAR, &export_one, "gallery-bulk-duplicate"));
    }

    fn stack_tex(index: usize) -> u64 {
        crate::textures::TextureNamespace::GalleryThumb.texture(500 + index as u64)
    }

    fn stack_grid_view(count: usize, selected_indices: &[usize], folder_at: Option<usize>) -> GalleryView {
        let mut items: Vec<GalleryItem> = (0..count).map(|i| {
            let mut item = sample_drawing(&format!("D{i}"), false, false);
            if let GalleryItem::Drawing(d) = &mut item {
                d.canvas_size = Some(if i % 2 == 0 { [1920, 1080] } else { [1080, 1920] });
            }
            item
        }).collect();
        if let Some(slot) = folder_at {
            items[slot] = GalleryItem::Stack(GalleryStack {
                name: "Studies".into(), path: "Studies".into(), count: 2,
                cover: Some(layer_ui::gallery::GalleryThumb { id: sample_ref("FolderCover"), modified_ms: 1_700_000_000_000, bytes: 4096 }),
                cover_size: Some([1200, 1200]), behind: Vec::new(), modified_ms: 1_700_000_000_000,
                has_open_tab: false, has_on_this_device: false,
            });
        }
        let (mut selected, mut selected_folders) = (BTreeSet::new(), BTreeSet::new());
        for &i in selected_indices {
            match &items[i] {
                GalleryItem::Drawing(d) => { selected.insert(d.id.clone()); }
                GalleryItem::Stack(s) => { selected_folders.insert(s.path.clone()); }
                _ => {}
            }
        }
        GalleryView {
            screen: ScreenMode::Gallery, route: GalleryRoute::Root, items, select_mode: true,
            selected, selected_folders, selected_count: selected_indices.len(), ..GalleryView::default()
        }
    }

    fn install_stack_thumbs(host: &mut WorkspaceHost, view: &GalleryView) {
        for (i, item) in view.items.iter().enumerate() {
            match item {
                GalleryItem::Drawing(d) => host.set_gallery_thumb(crate::textures::gallery_thumb_key(&d.id), sample_thumb_stamp(), stack_tex(i), d.canvas_size.unwrap_or([1920, 1080])),
                GalleryItem::Stack(s) => if let Some(c) = &s.cover {
                    host.set_gallery_thumb(crate::textures::gallery_thumb_key(&c.id), sample_thumb_stamp(), stack_tex(i), s.cover_size.unwrap_or([1200, 1200]));
                },
                _ => {}
            }
        }
    }

    fn stack_gallery_host(viewport: [f32; 2], view: &GalleryView) -> WorkspaceHost {
        let mut host = gallery_host(viewport, view.clone());
        install_stack_thumbs(&mut host, view);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
        host
    }

    fn drawn_cards(built: &crate::BuiltScene, wanted: &[u64]) -> Vec<(u64, ctk_scene::Rect, f32, Option<ctk_scene::Rect>)> {
        built.scene.display_list.commands.iter().filter_map(|cmd| {
            let ctk_scene::DrawCmd::Image { rect, rotation, texture_id, .. } = *cmd else { return None };
            if !wanted.contains(&texture_id) { return None; }
            let [cos, sin] = rotation.vector([1.0, 0.0]);
            let clip = cmd.clip().and_then(|id| built.scene.clips.resolved(id, &built.scene.transforms)).map(|(r, _)| r);
            Some((texture_id, rect, sin.atan2(cos).to_degrees(), clip))
        }).collect()
    }

    fn lift_tile(host: &mut WorkspaceHost, vp: [f32; 2], scale: f32, src: ctk::PointerSource, index: usize, delta: [f32; 2], t0: u64) -> ([f32; 2], crate::BuiltScene) {
        let grab = rect_center(gallery_part_rect(host, item_part(host, index)));
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Down, grab, vp, t0 - 16_000_000));
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Move, [grab[0] + delta[0], grab[1] + delta[1]], vp, t0));
        (grab, host.build_scene(vp, scale, Some(false), t0))
    }

    fn scroll_grid(host: &mut WorkspaceHost, vp: [f32; 2], steps: u64, dy: f32, start_ns: u64, build_ns: u64) {
        let pt = [vp[0] * 0.5, vp[1] * 0.5];
        for s in 1..=steps { let _ = host.scroll_event(pt, [0.0, dy], start_ns + s * 8_000_000); }
        let _ = host.build_scene(vp, 1.0, Some(false), build_ns);
    }

    fn rect_near(a: ctk_scene::Rect, b: ctk_scene::Rect, eps: f32) -> bool {
        (a.x - b.x).abs() <= eps && (a.y - b.y).abs() <= eps && (a.width - b.width).abs() <= eps && (a.height - b.height).abs() <= eps
    }

    #[test]
    fn multi_select_drag_gathers_stack_and_keeps_single_drag_and_put_back_unchanged() {
        let (vp, mouse, pen, t0) = ([1200.0_f32, 800.0_f32], ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, ctk::PointerSource::Pen { tool_id: 0 }, 2_016_000_000u64);
        let texs = |cards: &[(u64, ctk_scene::Rect, f32, Option<ctk_scene::Rect>)]| cards.iter().map(|c| c.0).collect::<Vec<_>>();

        let mut single_host = stack_gallery_host(vp, &stack_grid_view(6, &[0], None));
        let (_, single_scene) = lift_tile(&mut single_host, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let cmds = &single_scene.scene.display_list.commands;
        let tail = &cmds[cmds.len() - 3..];
        assert!(
            matches!(tail[0], ctk_scene::DrawCmd::ShadowSdf { .. })
                && matches!(tail[1], ctk_scene::DrawCmd::QuadSdf { .. })
                && matches!(tail[2], ctk_scene::DrawCmd::Image { texture_id, rotation, .. } if texture_id == stack_tex(0) && rotation == ctk_scene::Rotation::IDENTITY)
                && !cmds.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == ctk_scene::WHITE_TEXTURE))
        );
        let mut unsel = stack_gallery_host(vp, &stack_grid_view(6, &[1, 2, 3], None));
        let _ = lift_tile(&mut unsel, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        assert!(drawn_cards(&unsel.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(2), stack_tex(3)]).iter().all(|c| c.2.abs() < 0.01));

        let mut two = stack_gallery_host(vp, &stack_grid_view(6, &[0, 1], None));
        let rect1 = gallery_part_rect(&two, item_part(&two, 1));
        let (_, scene0) = lift_tile(&mut two, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let at0 = drawn_cards(&scene0, &[stack_tex(0), stack_tex(1)]);
        assert_eq!(texs(&at0), vec![stack_tex(1), stack_tex(0)]);
        assert!(rect_near(at0[0].1, rect1, 2.0) && at0[0].2.abs() < 0.01);
        let at48 = drawn_cards(&two.build_scene(vp, 1.0, Some(false), t0 + 48_000_000), &[stack_tex(0), stack_tex(1)]);
        let at48_again = drawn_cards(&two.build_scene(vp, 1.0, Some(false), t0 + 48_000_000), &[stack_tex(0), stack_tex(1)]);
        assert_eq!(at48.len(), at48_again.len());
        assert!(at48.iter().zip(&at48_again).all(|(a, b)| a.0 == b.0 && rect_near(a.1, b.1, 1e-4) && (a.2 - b.2).abs() < 1e-4));
        assert!(at48[0].1.x < rect1.x - 10.0 && at48[0].1.x > at48[1].1.x + 5.0 && at48[0].2 < -0.5);
        let at_end = drawn_cards(&two.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1)]);
        assert_eq!(texs(&at_end), vec![stack_tex(1), stack_tex(0)]);
        assert!(at_end[0].2 <= -2.9 && at_end[0].2 >= -5.1 && at_end[0].2 < at48[0].2);

        for (grab_idx, source, expected) in [
            (0usize, mouse, vec![stack_tex(2), stack_tex(1), stack_tex(0)]),
            (2usize, pen, vec![stack_tex(1), stack_tex(0), stack_tex(2)]),
        ] {
            let mut host = stack_gallery_host(vp, &stack_grid_view(6, &[0, 1, 2], Some(2)));
            let _ = lift_tile(&mut host, vp, 1.0, source, grab_idx, [16.0, 0.0], t0);
            let settled = drawn_cards(&host.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(2)]);
            assert_eq!(texs(&settled), expected);
            assert!(settled[0].2 >= 2.9 && settled[0].2 <= 5.1 && settled[1].2 <= -2.9 && settled[1].2 >= -5.1);
        }

        let mut twelve = stack_gallery_host(vp, &stack_grid_view(12, &(0..12).collect::<Vec<_>>(), None));
        let all_tex: Vec<u64> = (0..12).map(stack_tex).collect();
        let rect3 = gallery_part_rect(&twelve, item_part(&twelve, 3));
        let (_, mid0) = lift_tile(&mut twelve, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let at0_12 = drawn_cards(&mid0, &all_tex);
        assert!(at0_12.len() > 3 && at0_12[..at0_12.len() - 3].iter().all(|c| c.2.abs() < 0.01));
        let card3_48 = drawn_cards(&twelve.build_scene(vp, 1.0, Some(false), t0 + 48_000_000), &all_tex).into_iter().find(|c| c.0 == stack_tex(3)).unwrap();
        assert!(card3_48.1.x < rect3.x - 10.0 && card3_48.2.abs() < 0.01);
        assert_eq!(texs(&drawn_cards(&twelve.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &all_tex)), vec![stack_tex(2), stack_tex(1), stack_tex(0)]);

        let mut scattered = stack_gallery_host(vp, &stack_grid_view(6, &[0, 2, 5], None));
        let slot1_before = gallery_part_rect(&scattered, item_part(&scattered, 1));
        let (grab_s, _) = lift_tile(&mut scattered, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        assert!(rect_near(gallery_part_rect(&scattered, item_part(&scattered, 1)), slot1_before, 1.0));
        let _ = scattered.build_scene(vp, 1.0, Some(false), t0 + 48_000_000);
        let slot1_mid = gallery_part_rect(&scattered, item_part(&scattered, 1));
        let _ = scattered.build_scene(vp, 1.0, Some(false), t0 + 160_000_000);
        assert!((slot1_mid.x - slot1_before.x).abs() > 10.0 && (gallery_part_rect(&scattered, item_part(&scattered, 1)).x - slot1_mid.x).abs() > 5.0);
        assert!(gallery_actions(&scattered.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, grab_s, vp, t0 + 180_000_000)).ops).is_empty());

        let mut red = stack_gallery_host(vp, &stack_grid_view(6, &[0, 1, 2, 3, 4], None));
        red.set_reduced_motion(true);
        let (_, red_scene) = lift_tile(&mut red, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let red_cards = drawn_cards(&red_scene, &(0..5).map(stack_tex).collect::<Vec<_>>());
        assert_eq!(texs(&red_cards), vec![stack_tex(2), stack_tex(1), stack_tex(0)]);
        assert!(red_cards[0].2 >= 2.9 && red_cards[1].2 <= -2.9);
    }

    #[test]
    fn multi_select_drag_scroll_origins_top_bar_clip_and_edge_scroll() {
        let (vp, mouse, t0) = ([1200.0_f32, 800.0_f32], ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, 2_016_000_000u64);
        let texs = |cards: &[(u64, ctk_scene::Rect, f32, Option<ctk_scene::Rect>)]| cards.iter().map(|c| c.0).collect::<Vec<_>>();

        let mut pref = stack_gallery_host(vp, &stack_grid_view(32, &[0, 1, 12, 13], None));
        scroll_grid(&mut pref, vp, 4, 100.0, 1_000_000_000, 1_200_000_000);
        let _ = lift_tile(&mut pref, vp, 1.0, mouse, 12, [16.0, 0.0], t0);
        assert_eq!(texs(&drawn_cards(&pref.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(12), stack_tex(13)])), vec![stack_tex(0), stack_tex(13), stack_tex(12)]);

        let mut above = stack_gallery_host(vp, &stack_grid_view(32, &[0, 1, 12], None));
        scroll_grid(&mut above, vp, 4, 100.0, 1_000_000_000, 1_200_000_000);
        let _ = lift_tile(&mut above, vp, 1.0, mouse, 12, [16.0, 0.0], t0);
        let fanned = drawn_cards(&above.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(12)]);
        assert_eq!(texs(&fanned), vec![stack_tex(1), stack_tex(0), stack_tex(12)]);
        assert!(fanned[0].2 >= 2.9 && fanned[1].2 <= -2.9);

        let mut bar = stack_gallery_host(vp, &stack_grid_view(20, &[0, 5], None));
        scroll_grid(&mut bar, vp, 1, 100.0, 1_050_000_000, 1_100_000_000);
        let top_bar_bottom = layer_ui_kit::metrics::gallery::HEADER_SIZE.height();
        let (_, bar_scene) = lift_tile(&mut bar, vp, 1.0, mouse, 5, [16.0, 0.0], t0);
        let card0 = drawn_cards(&bar_scene, &[stack_tex(0), stack_tex(5)]).into_iter().find(|c| c.0 == stack_tex(0)).unwrap();
        assert!(card0.1.y < top_bar_bottom && card0.3.is_some_and(|clip| clip.y >= top_bar_bottom - 0.5));

        let mut edge = stack_gallery_host(vp, &stack_grid_view(32, &[0, 1, 2], None));
        let scroll_key = layer_ui_kit::components::gallery::gallery_scroll_key();
        let (grab_e, _) = lift_tile(&mut edge, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let _ = edge.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [grab_e[0], vp[1] - 4.0], vp, t0 + 16_000_000));
        let mut cur = t0 + 16_000_000;
        for _ in 0..4 {
            cur = edge.next_timer_ns().expect("edge scroll tick");
            let _ = edge.tick_timers(cur);
        }
        let edge_cards = drawn_cards(&edge.build_scene(vp, 1.0, Some(false), cur), &[stack_tex(0), stack_tex(1), stack_tex(2)]);
        assert!(edge.scroll_offset(scroll_key) > 10.0 && texs(&edge_cards) == vec![stack_tex(2), stack_tex(1), stack_tex(0)]);
        assert!(edge_cards[2].1.y > vp[1] * 0.5 && edge_cards[1].1.y > 200.0);
    }

    #[test]
    fn multi_select_drag_escape_halfway_and_snapshot_removal() {
        let (vp, mouse, t0) = ([1200.0_f32, 800.0_f32], ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, 2_016_000_000u64);

        let mut esc = stack_gallery_host(vp, &stack_grid_view(6, &[0, 2], None));
        let [rect0, rect2] = [0, 2].map(|i| gallery_part_rect(&esc, item_part(&esc, i)));
        let _ = lift_tile(&mut esc, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let _ = esc.build_scene(vp, 1.0, Some(false), t0 + 48_000_000);
        assert!(gallery_actions(&esc.key_event(&key(KEYSYM_ESCAPE), t0 + 48_000_000).ops).is_empty());
        let _ = esc.build_scene(vp, 1.0, Some(false), t0 + 48_000_000);
        let after_esc = gallery_part_rect(&esc, item_part(&esc, 2));
        assert!(after_esc.x < rect2.x - 10.0 && after_esc.x > rect0.x + 10.0);

        let off_vp = [1200.0_f32, 560.0_f32];
        let mut off = stack_gallery_host(off_vp, &stack_grid_view(60, &[45, 52, 53], None));
        scroll_grid(&mut off, off_vp, 20, 102.5, 1_000_000_000, 1_300_000_000);
        let tile45_orig = gallery_part_rect(&off, item_part(&off, 45));
        let _ = lift_tile(&mut off, off_vp, 1.0, mouse, 52, [16.0, 0.0], t0);
        for s in 1..=20 { let _ = off.scroll_event([600.0, 280.0], [0.0, -102.5], t0 + s * 2_000_000); }
        let mid_card45 = drawn_cards(&off.build_scene(off_vp, 1.0, Some(false), t0 + 48_000_000), &[stack_tex(45)]).into_iter().next().unwrap();
        assert!(mid_card45.1.y > tile45_orig.y + 40.0);
        let _ = off.key_event(&key(KEYSYM_ESCAPE), t0 + 48_000_000);
        let _ = off.build_scene(off_vp, 1.0, Some(false), t0 + 48_000_000);
        assert!((gallery_part_rect(&off, item_part(&off, 45)).y - mid_card45.1.y).abs() < 40.0);

        let snap_view = stack_grid_view(6, &[0, 1, 2], None);
        let mut snap = stack_gallery_host(vp, &snap_view);
        let base_snap = (**snap.snapshot().unwrap()).clone();
        let (grab_sn, _) = lift_tile(&mut snap, vp, 1.0, mouse, 0, [16.0, 0.0], t0);
        let mut without_behind = snap_view;
        without_behind.items.remove(1);
        without_behind.selected.remove(&sample_ref("D1"));
        without_behind.selected_count = 2;
        snap.update_snapshot(gallery_snapshot(&base_snap, without_behind.clone()), t0 + 48_000_000);
        let shrunk = drawn_cards(&snap.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(2)]);
        assert_eq!(shrunk.iter().map(|c| c.0).collect::<Vec<_>>(), vec![stack_tex(2), stack_tex(0)]);
        let mut without_grabbed = without_behind;
        without_grabbed.items.remove(0);
        without_grabbed.selected.remove(&sample_ref("D0"));
        without_grabbed.selected_count = 1;
        snap.update_snapshot(gallery_snapshot(&base_snap, without_grabbed), t0 + 180_000_000);
        assert!(!snap.build_scene(vp, 1.0, Some(false), t0 + 180_000_000).scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::ShadowSdf { .. })));
        let mv = snap.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [grab_sn[0] + 32.0, grab_sn[1]], vp, t0 + 196_000_000));
        let up = snap.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, [grab_sn[0] + 32.0, grab_sn[1]], vp, t0 + 212_000_000));
        assert!(gallery_actions(&mv.ops).is_empty() && gallery_actions(&up.ops).is_empty() && !snap.has_active_drag());
    }

    #[test]
    fn multi_select_drag_gathers_in_rtl_and_on_phone_width() {
        let (vp, mouse, t0) = ([1200.0_f32, 800.0_f32], ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, 2_016_000_000u64);
        let texs = |cards: &[(u64, ctk_scene::Rect, f32, Option<ctk_scene::Rect>)]| cards.iter().map(|c| c.0).collect::<Vec<_>>();

        let mut rtl = stack_gallery_host(vp, &stack_grid_view(6, &[0, 1, 2], None));
        rtl.set_window_chrome(ctk::WindowChromeState::default().with_rtl(true));
        let _ = rtl.build_scene(vp, 1.0, Some(false), 1_050_000_000);
        let rtl_rect1 = gallery_part_rect(&rtl, item_part(&rtl, 1));
        let _ = lift_tile(&mut rtl, vp, 1.0, mouse, 0, [-60.0, 40.0], t0);
        let rtl_end = drawn_cards(&rtl.build_scene(vp, 1.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(2)]);
        assert_eq!(texs(&rtl_end), vec![stack_tex(2), stack_tex(1), stack_tex(0)]);
        assert!(rtl_end[0].2 >= 2.9 && rtl_end[1].2 <= -2.9 && rtl_end[1].1.x > rtl_rect1.x + 20.0 && rtl_end[1].1.y > rtl_rect1.y + 10.0);

        let (phone_vp, phone_view) = ([390.0_f32, 844.0_f32], stack_grid_view(6, &[0, 1, 2], None));
        let mut session = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, phone_vp, 2.0, 1);
        let mut phone = WorkspaceHost::with_platform(Platform::Android);
        phone.update_snapshot(gallery_snapshot(&base, phone_view.clone()), 0);
        install_stack_thumbs(&mut phone, &phone_view);
        let _ = phone.build_scene(phone_vp, 2.0, Some(false), 1_000_000_000);
        let phone_rect2 = gallery_part_rect(&phone, item_part(&phone, 2));
        let _ = lift_tile(&mut phone, phone_vp, 2.0, ctk::PointerSource::Touch { id: 1 }, 0, [40.0, 50.0], t0);
        let phone_end = drawn_cards(&phone.build_scene(phone_vp, 2.0, Some(false), t0 + 160_000_000), &[stack_tex(0), stack_tex(1), stack_tex(2)]);
        assert_eq!(texs(&phone_end), vec![stack_tex(2), stack_tex(1), stack_tex(0)]);
        assert!(phone_end[0].2 >= 2.9 && phone_end[1].2 <= -2.9 && phone_end[0].1.y < phone_rect2.y - 40.0);
    }

    #[test]
    fn only_the_active_location_starts_expanded_and_its_row_expands_and_collapses_folders_for_the_session() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let comics = Some(FolderId("added-comics".into()));
        let location = |label: &str, folder: Option<FolderId>, active| GallerySidebarEntry {
            label: label.into(),
            subtitle: Some("App storage".into()),
            count: Some(1),
            active,
            unavailable: false,
            depth: 0,
            kind: GallerySidebarKind::Location { folder, removable: false },
        };
        let folder = |name: &str, folder: Option<FolderId>| GallerySidebarEntry {
            label: name.into(),
            subtitle: None,
            count: Some(1),
            active: false,
            unavailable: false,
            depth: 1,
            kind: GallerySidebarKind::Folder { folder, name: name.into() },
        };
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false)],
            sidebar: vec![
                location("Capy Canvas", None, true),
                folder("Studies", None),
                location("Comics", comics.clone(), false),
                folder("Issue 1", comics.clone()),
                GallerySidebarEntry {
                    label: "Recently deleted".into(),
                    subtitle: None,
                    count: Some(0),
                    active: false,
                    unavailable: false,
                    depth: 0,
                    kind: GallerySidebarKind::Trash,
                },
            ],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let mut now = 1_000_000_000;
        let mut rebuild = |host: &mut WorkspaceHost| {
            now += 1_000_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
            host.build_accessibility_tree()
        };
        let find = |tree: &accesskit::TreeUpdate, label: &str| {
            tree.nodes.iter().find(|(_, node)| node.label() == Some(label)).map(|(id, node)| (*id, node.is_expanded(), node.supports_action(accesskit::Action::Expand), node.supports_action(accesskit::Action::Collapse)))
        };
        let act = |host: &mut WorkspaceHost, action, node| {
            host.apply_accessibility_action(accesskit::ActionRequest { action, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None }, 3)
        };

        rebuild(&mut host);
        let tree = rebuild(&mut host);
        let (capy, comics) = (find(&tree, "Capy Canvas").unwrap(), find(&tree, "Comics").unwrap());
        assert_eq!(tree.nodes.iter().find(|(id, _)| *id == capy.0).unwrap().1.description(), Some("App storage"));
        assert_eq!((capy.1, capy.2, capy.3), (Some(true), false, true), "the row itself reports and offers collapsing");
        assert_eq!((comics.1, comics.2, comics.3), (Some(false), true, false));
        assert!(find(&tree, "Studies").is_some() && find(&tree, "Issue 1").is_none());
        assert!(!tree.nodes.iter().any(|(_, node)| node.author_id().is_some_and(|id| id.starts_with("gallery-sidebar-disclosure"))));

        let out = act(&mut host, accesskit::Action::Expand, comics.0);
        assert!(!out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(_))), "expanding is view state, not a saved setting");
        let tree = rebuild(&mut host);
        assert_eq!(find(&tree, "Comics").map(|found| found.1), Some(Some(true)));
        assert!(find(&tree, "Issue 1").is_some());

        act(&mut host, accesskit::Action::Collapse, capy.0);
        let tree = rebuild(&mut host);
        assert_eq!(find(&tree, "Capy Canvas").map(|found| found.1), Some(Some(false)));
        assert!(find(&tree, "Studies").is_none() && find(&tree, "Issue 1").is_some());
        assert_eq!(find(&tree, "Recently deleted").map(|found| found.1), Some(None), "a row without folders has no expanded state");
    }

    #[test]
    fn a_sidebar_row_with_folders_opens_and_expands_or_toggles_when_shown_and_a_row_without_only_opens() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let row = |label: &str, depth, active, kind| GallerySidebarEntry {
            label: label.into(),
            subtitle: None,
            count: Some(1),
            active,
            unavailable: false,
            depth,
            kind,
        };
        let folder = |path: &str| GallerySidebarKind::Folder { folder: None, name: path.into() };
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Stack { name: "Studies".into() },
            items: vec![sample_drawing("Alpha", false, false)],
            sidebar: vec![
                row("Capy Canvas", 0, false, GallerySidebarKind::Location { folder: None, removable: false }),
                row("Studies", 1, true, folder("Studies")),
                row("Faces", 2, false, folder("Studies/Faces")),
                row("Eyes", 3, false, folder("Studies/Faces/Eyes")),
                row("Sketchbook", 1, false, folder("Sketchbook")),
            ],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let (mut now, mut seq) = (1_000_000_000, 0);
        let mut settle = |host: &mut WorkspaceHost| {
            now += 1_000_000_000;
            seq += 1;
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            (host.build_accessibility_tree(), seq, now)
        };
        let node = |tree: &accesskit::TreeUpdate, id: &str| {
            tree.nodes.iter().find(|(_, node)| node.author_id() == Some(id)).map(|(id, node)| (*id, node.clone()))
        };
        let click = |host: &mut WorkspaceHost, tree: &accesskit::TreeUpdate, index: usize| {
            let (target, _) = node(tree, &format!("gallery-sidebar-entry-{index}")).expect("sidebar row");
            let request = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: target, data: None };
            gallery_actions(&host.apply_accessibility_action(request, 3).ops)
        };
        let expanded = |tree: &accesskit::TreeUpdate, index: usize| {
            node(tree, &format!("gallery-sidebar-entry-{index}")).and_then(|(_, node)| node.is_expanded())
        };
        let shows = |tree: &accesskit::TreeUpdate, index: usize| node(tree, &format!("gallery-sidebar-entry-{index}")).is_some();

        settle(&mut host);
        let tree = settle(&mut host).0;
        assert_eq!((expanded(&tree, 1), expanded(&tree, 2), shows(&tree, 3)), (Some(true), Some(false), false));

        assert_eq!(click(&mut host, &tree, 1), [], "the shown row toggles without leaving");
        let tree = settle(&mut host).0;
        assert_eq!((expanded(&tree, 1), shows(&tree, 2)), (Some(false), false));
        assert_eq!(click(&mut host, &tree, 1), []);
        let tree = settle(&mut host).0;
        assert_eq!((expanded(&tree, 1), shows(&tree, 2)), (Some(true), true));

        assert_eq!(click(&mut host, &tree, 2), [GalleryAction::EnterStack { name: "Studies/Faces".into() }]);
        let tree = settle(&mut host).0;
        assert_eq!((expanded(&tree, 2), shows(&tree, 3)), (Some(true), true), "another row with folders opens and expands");

        assert_eq!(click(&mut host, &tree, 4), [GalleryAction::EnterStack { name: "Sketchbook".into() }]);
        let tree = settle(&mut host).0;
        assert_eq!((expanded(&tree, 4), expanded(&tree, 1), expanded(&tree, 2)), (None, Some(true), Some(true)), "a row without folders only opens");

        let studies = node(&tree, "gallery-sidebar-entry-1").unwrap().1.bounds().unwrap();
        let faces = node(&tree, "gallery-sidebar-entry-2").unwrap().1.bounds().unwrap();
        let mut press_at = |host: &mut WorkspaceHost, at: [f32; 2]| {
            let (_, seq, now) = settle(host);
            let press = |phase, time| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, at, viewport, time);
            host.dispatch_pointer_for_scene(press(ctk::PointerPhase::Down, now + 1), seq, None);
            let actions = gallery_actions(&host.dispatch_pointer_for_scene(press(ctk::PointerPhase::Up, now + 2), seq, None).ops);
            let tree = settle(host).0;
            (actions, expanded(&tree, 1), expanded(&tree, 2))
        };
        let across = |row: accesskit::Rect, x: f64| [(row.x0 + x) as f32, ((row.y0 + row.y1) * 0.5) as f32];
        let text = press_at(&mut host, across(faces, faces.width() * 0.6));
        assert_eq!(text, (vec![GalleryAction::EnterStack { name: "Studies/Faces".into() }], Some(true), Some(true)));
        for x in (2..64).step_by(4) {
            assert_eq!(press_at(&mut host, across(faces, f64::from(x))), text, "a press {x} px into the row, caret included, is the row's press");
        }
        let mut open = text.1;
        for x in (2..64).step_by(4) {
            let (actions, now_open, _) = press_at(&mut host, across(studies, f64::from(x)));
            assert_eq!((actions, now_open), (vec![], open.map(|open| !open)), "a press {x} px into the shown row toggles it");
            open = now_open;
        }
    }

    #[test]
    fn a_screen_reader_click_on_the_capy_and_every_sidebar_button_does_what_a_pointer_click_does() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let entry = |label: &str, depth, unavailable, kind| GallerySidebarEntry {
            label: label.into(),
            subtitle: None,
            count: None,
            active: false,
            unavailable,
            depth,
            kind,
        };
        let comics = Some(FolderId("added-comics".into()));
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false)],
            sidebar: vec![
                entry("Capy Canvas", 0, false, GallerySidebarKind::Location { folder: None, removable: false }),
                entry("Studies", 1, false, GallerySidebarKind::Folder { folder: None, name: "Studies".into() }),
                entry("Inks", 0, false, GallerySidebarKind::Location { folder: comics, removable: true }),
                entry(
                    "Old sketches",
                    0,
                    true,
                    GallerySidebarKind::Location { folder: Some(FolderId("added-old".into())), removable: true },
                ),
                entry("Add folder", 0, false, GallerySidebarKind::AddFolder),
                entry("Recently deleted", 0, false, GallerySidebarKind::Trash),
            ],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let mut now = 1_000_000_000;
        let mut seq = 0;
        let mut settle = |host: &mut WorkspaceHost| {
            for _ in 0..2 {
                now += 1_000_000_000;
                seq += 1;
                let _ = host.build_scene(viewport, 1.0, Some(false), now);
                host.record_submitted_scene(seq);
                host.ack_scene_presented(seq);
            }
            (host.build_accessibility_tree(), seq, now)
        };
        let actions = |ops: &[AppOutputOp]| -> Vec<String> {
            ops.iter().filter(|op| matches!(op, AppOutputOp::Action(_))).map(|op| format!("{op:?}")).collect()
        };

        for label in [
            "gallery-capy",
            "gallery-sidebar-entry-0",
            "gallery-sidebar-entry-1",
            "gallery-sidebar-entry-2",
            "gallery-sidebar-reconnect-3",
            "gallery-sidebar-add-folder",
            "gallery-sidebar-trash-5",
        ] {
            let (tree, _, _) = settle(&mut host);
            let (id, node) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some(label)).expect(label);
            let bounds = node.bounds().expect(label);
            let request = accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: *id,
                data: None,
            };
            let spoken = actions(&host.apply_accessibility_action(request, 3).ops);

            let (_, seq, now) = settle(&mut host);
            let at = [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32];
            let press = |phase, time| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, at, viewport, time);
            host.dispatch_pointer_for_scene(press(ctk::PointerPhase::Down, now + 1), seq, None);
            let pointed = actions(&host.dispatch_pointer_for_scene(press(ctk::PointerPhase::Up, now + 2), seq, None).ops);

            assert!(!pointed.is_empty(), "{label}: a pointer click does something");
            assert_eq!(spoken, pointed, "{label}");
        }
    }

    #[test]
    fn gallery_header_menus_open_as_button_menus_pointing_at_their_button() {
        for (platform, viewport, parts) in [
            (Platform::Android, [411.0_f32, 891.0_f32], &[GalleryPart::More][..]),
            (Platform::Gtk, [1200.0, 800.0], &[GalleryPart::Import][..]),
        ] {
            for &part in parts {
                let view = GalleryView {
                    screen: ScreenMode::Gallery,
                    items: vec![sample_drawing("Alpha", false, false)],
                    capabilities: layer_ui::gallery::GalleryCapabilities { photo_picker: true, ..Default::default() },
                    ..GalleryView::default()
                };
                let mut session = test_session_with_preset(platform, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Illustrator);
                let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
                let mut host = WorkspaceHost::with_platform(platform);
                host.set_reduced_motion(true);
                host.update_snapshot(gallery_snapshot(&base, view), 0);
                let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
                let button = gallery_part_rect(&host, part);
                let _ = host.pointer_click(rect_center(button), viewport, 2_000_000_000);
                let popup = host.active_menu_popup().unwrap_or_else(|| panic!("{platform:?} {part:?} opens its menu")).clone();
                let ctk::PopupKind::Menu { menu, .. } = &popup.kind else { panic!("{platform:?} {part:?} opens a menu") };
                assert_eq!(menu.menu_class(), layer_ui_kit::CapyMenu::Button, "{platform:?} {part:?}");
                let _ = host.build_scene(viewport, 1.0, Some(false), 3_000_000_000);
                let scene = host.menu_scene(Some(false), 1.0).unwrap();
                assert!(scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Popover { outline, .. }
                    if outline.pointer.is_some_and(|p| !p.bounds().intersect(button.expand(2.0)).is_empty()))),
                    "{platform:?} {part:?}: the menu points at its button");
            }
        }
    }

    const WIDE_BAR: [f32; 2] = [1600.0, 900.0];
    const COMPACT_BAR: [f32; 2] = [800.0, 1280.0];

    fn bar_view(selection: Option<&[GalleryItemKey]>) -> GalleryView {
        use layer_ui::gallery::{FolderRole, GalleryAccessState, GalleryFolder, GalleryFolderKind, GalleryState};
        let drawing = |folder: FolderId, path: &str, stack: Option<&str>| {
            let GalleryItem::Drawing(base) = sample_drawing("Base", false, folder == FolderId::fallback()) else { unreachable!() };
            GalleryDrawing { id: GalleryRef { folder, entry: GalleryEntryId(path.into()) }, name: path.into(), stack: stack.map(str::to_owned), ..base }
        };
        let folder = |id, role| GalleryFolder { id, role, kind: GalleryFolderKind::OnDevice, access: GalleryAccessState::Ready };
        let mut state = GalleryState {
            screen: ScreenMode::Gallery,
            folders: vec![folder(FolderId::primary(), FolderRole::Primary), folder(FolderId::fallback(), FolderRole::Fallback)],
            subdirectories: vec![(FolderId::primary(), "Empty".into())],
            drawings: vec![
                drawing(FolderId::primary(), "A.capy", None),
                drawing(FolderId::primary(), "Work/B.capy", Some("Work")),
                drawing(FolderId::fallback(), "Local.capy", None),
            ],
            select_mode: selection.is_some(),
            ..GalleryState::default()
        };
        for key in selection.unwrap_or_default() {
            match key {
                GalleryItemKey::Drawing { target } => state.toggle_select(target.clone()),
                GalleryItemKey::Folder { name } => state.toggle_select_folder(name.clone()),
            }
        }
        let capabilities = layer_ui::gallery::GalleryCapabilities { photo_picker: true, ..Default::default() };
        state.view(capabilities, false, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }

    fn bar_buttons(host: &mut WorkspaceHost, viewport: [f32; 2]) -> Vec<(accesskit::NodeId, accesskit::Node)> {
        host.set_accessibility_active(true);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_500_000_000);
        let bar = f64::from(layer_ui_kit::metrics::gallery::HEADER_SIZE.height());
        host.build_accessibility_tree().nodes.into_iter()
            .filter(|(_, node)| node.author_id().is_some_and(|id| id.starts_with("gallery-")) && node.bounds().is_some_and(|bounds| bounds.y1 <= bar))
            .collect()
    }

    #[test]
    fn every_gallery_button_answers_a_screen_reader() {
        let request = |target_node| accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node, data: None };
        let progress = layer_ui::gallery::GalleryImportProgressState { batch_id: 1, completed: 1, total: 3, current_name: "B.png".into(), quiet: false };
        let importing = GalleryView {
            import_progress: Some(progress.view(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English))),
            ..bar_view(None)
        };
        let (mut silent, mut commands) = (Vec::new(), Vec::new());
        for view in [bar_view(None), importing] {
            let mut host = gallery_host(WIDE_BAR, view.clone());
            host.set_accessibility_active(true);
            let _ = host.build_scene(WIDE_BAR, 1.0, Some(false), 1_500_000_000);
            for (id, node) in host.build_accessibility_tree().nodes {
                if !node.supports_action(accesskit::Action::Click) { continue; }
                let out = gallery_host(WIDE_BAR, view.clone()).apply_accessibility_action(request(id), 3);
                if !out.consumed && !out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(_))) {
                    silent.push(node.author_id().or(node.label()).unwrap_or_default().to_owned());
                }
                commands.extend(out.ops.into_iter().filter_map(|op| match op { AppOutputOp::WindowCommand(command) => Some(command), _ => None }));
            }
        }
        assert_eq!(silent, Vec::<String>::new());
        for button in ctk::WindowControlButton::ALL {
            assert!(commands.contains(&button.command()), "{button:?} in {commands:?}");
        }
    }

    #[test]
    fn a_screen_reader_click_on_every_bar_button_does_what_a_pointer_click_does_in_both_arrangements() {
        use crate::tests::OutcomeActions;
        let drawing = GalleryItemKey::Drawing { target: GalleryRef { folder: FolderId::fallback(), entry: GalleryEntryId("Local.capy".into()) } };
        let selection = [drawing, GalleryItemKey::Folder { name: "Work".into() }];
        let mut clicked = BTreeSet::new();
        for viewport in [WIDE_BAR, COMPACT_BAR] {
            for view in [bar_view(None), bar_view(Some(&selection))] {
                let menu = |host: &WorkspaceHost| host.active_menu_popup().map(|popup| match &popup.kind {
                    ctk::PopupKind::Menu { menu, .. } => menu.clone(),
                    _ => panic!("a bar button opens a menu"),
                });
                for (id, node) in bar_buttons(&mut gallery_host(viewport, view.clone()), viewport) {
                    let name = node.author_id().unwrap().to_owned();
                    let mut spoken = gallery_host(viewport, view.clone());
                    let request = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: id, data: None };
                    let spoken_actions: Vec<UiAction> = spoken.apply_accessibility_action(request, 3).into_ui_actions().collect();
                    let mut pressed = gallery_host(viewport, view.clone());
                    let bounds = node.bounds().unwrap();
                    let at = [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32];
                    let pressed_actions: Vec<UiAction> = pressed.pointer_click(at, viewport, 2_000_000_000).into_ui_actions().collect();
                    assert!(node.is_disabled() || !pressed_actions.is_empty() || menu(&pressed).is_some(), "{name} at {viewport:?} does something");
                    assert_eq!((spoken_actions, menu(&spoken)), (pressed_actions, menu(&pressed)), "{name} at {viewport:?}");
                    clicked.insert(name);
                }
            }
        }
        for name in ["gallery-files", "gallery-import", "gallery-more", "gallery-bulk-more", "gallery-bulk-move-primary", "gallery-select", "gallery-select-done"] {
            assert!(clicked.contains(name), "{name} in {clicked:?}");
        }
    }

    #[test]
    fn the_compact_selection_bar_offers_every_action_of_the_wide_one_in_the_same_state() {
        let target = |folder, path: &str| GalleryItemKey::Drawing { target: GalleryRef { folder, entry: GalleryEntryId(path.into()) } };
        let folder = |name: &str| GalleryItemKey::Folder { name: name.into() };
        let offered = |viewport, view: &GalleryView| -> BTreeMap<String, bool> {
            let mut host = gallery_host(viewport, view.clone());
            let buttons = bar_buttons(&mut host, viewport);
            let mut offered: BTreeMap<String, bool> = buttons.iter()
                .filter(|(_, node)| node.author_id().is_some_and(|id| id.contains("-bulk-") || id.contains("-select-")))
                .map(|(_, node)| (node.label().unwrap().to_owned(), !node.is_disabled())).collect();
            if offered.remove("More").is_some() {
                let _ = host.pointer_click(rect_center(gallery_part_rect(&host, GalleryPart::BulkMore)), viewport, 2_000_000_000);
                let menu = host.active_menu_popup().expect("More opens its menu");
                offered.extend(menu.items.iter().filter(|item| item.action.is_some()).map(|item| (item.label.to_string(), item.enabled)));
            }
            offered
        };
        let (primary, local) = (target(FolderId::primary(), "A.capy"), target(FolderId::fallback(), "Local.capy"));
        for (selection, moves) in [
            (vec![], false),
            (vec![primary.clone()], false),
            (vec![local.clone()], true),
            (vec![primary, local.clone()], true),
            (vec![folder("Work")], false),
            (vec![folder("Empty")], false),
            (vec![folder("Empty"), local], true),
        ] {
            let view = bar_view(Some(&selection));
            let wide = offered(WIDE_BAR, &view);
            assert_eq!(wide.keys().any(|label| label.starts_with("Move to App storage") || label.starts_with("Move to Capy")), moves, "{selection:?}: {wide:?}");
            assert_eq!(wide.get("Duplicate"), Some(&!selection.is_empty()), "{selection:?}");
            assert_eq!(offered(COMPACT_BAR, &view), wide, "{selection:?}");
        }
    }

    #[test]
    fn a_bar_menu_closes_when_the_window_changes_to_an_arrangement_without_its_button() {
        let browsing = bar_view(None);
        let selecting = bar_view(Some(&[GalleryItemKey::Folder { name: "Work".into() }]));
        for (view, part, from, to, stays) in [
            (&browsing, GalleryPart::Files, WIDE_BAR, COMPACT_BAR, false),
            (&browsing, GalleryPart::Import, WIDE_BAR, COMPACT_BAR, false),
            (&browsing, GalleryPart::More, COMPACT_BAR, WIDE_BAR, false),
            (&selecting, GalleryPart::BulkMore, COMPACT_BAR, WIDE_BAR, false),
            (&browsing, GalleryPart::Files, WIDE_BAR, [1500.0, 900.0], true),
            (&browsing, GalleryPart::More, COMPACT_BAR, [780.0, 1280.0], true),
        ] {
            let mut host = gallery_host(from, view.clone());
            let _ = host.pointer_click(rect_center(gallery_part_rect(&host, part)), from, 2_000_000_000);
            let _ = host.build_scene(from, 1.0, Some(false), 3_000_000_000);
            assert!(host.active_menu_popup().is_some(), "{part:?} opens its menu and keeps it");
            let _ = host.build_scene(to, 1.0, Some(false), 4_000_000_000);
            assert_eq!(host.active_menu_popup().is_some(), stays, "{part:?} from {from:?} to {to:?}");
        }
    }

    #[test]
    fn import_offers_photos_then_files_where_the_host_has_a_photo_picker_and_imports_directly_elsewhere() {
        use crate::tests::OutcomeActions;
        let viewport = [744.0_f32, 1133.0_f32];
        let gallery = |action| UiAction::Gallery { action };
        for photo_picker in [false, true] {
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                items: vec![sample_drawing("Alpha", false, false)],
                capabilities: layer_ui::gallery::GalleryCapabilities { photo_picker, ..Default::default() },
                ..GalleryView::default()
            };
            let mut host = gallery_host(viewport, view);
            host.set_accessibility_active(true);
            let _ = host.build_scene(viewport, 1.0, Some(false), 1_500_000_000);
            let tree = host.build_accessibility_tree();
            let (_, import) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("gallery-import")).expect("Import is announced");
            let menu = photo_picker.then_some(accesskit::HasPopup::Menu);
            assert_eq!((import.label(), import.has_popup()), (Some("Import"), menu), "photo picker {photo_picker}");
            let at = rect_center(gallery_part_rect(&host, GalleryPart::Import));
            let pressed: Vec<UiAction> = host.pointer_click(at, viewport, 2_000_000_000).into_ui_actions().collect();
            if !photo_picker {
                assert_eq!(pressed, [gallery(GalleryAction::Import)]);
                assert!(host.active_menu_popup().is_none());
                continue;
            }
            assert!(pressed.is_empty(), "{pressed:?}");
            for (round, action) in [GalleryAction::ImportPhotos, GalleryAction::Import].into_iter().enumerate() {
                if round > 0 {
                    let _ = host.pointer_click(at, viewport, 3_000_000_000 + round as u64 * 1_000_000_000);
                }
                let popup = host.active_menu_popup().expect("Import opens its menu").clone();
                assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: crate::popup::AppPopupKey::GalleryImport, .. }));
                let items: Vec<(&str, Option<UiAction>)> = popup.items.iter()
                    .filter(|item| item.is_interactive())
                    .map(|item| (item.label.as_ref(), item.action.clone()))
                    .collect();
                assert_eq!(items, [("Photos", Some(gallery(GalleryAction::ImportPhotos))), ("Files", Some(gallery(GalleryAction::Import)))]);
                let item = popup.items.iter().find(|item| item.action == Some(gallery(action.clone()))).unwrap();
                let chosen: Vec<UiAction> = host.popup_pointer_click(host.menu_row_center(item.rect)).into_ui_actions().collect();
                assert_eq!(chosen, [gallery(action)]);
                assert!(host.active_menu_popup().is_none());
            }
        }
    }

    #[test]
    fn gallery_buttons_drop_the_ellipsis_that_dialog_menu_items_keep_in_every_language() {
        for &language in layer_ui::localization::SHIPPED_LANGUAGES {
            let loc = layer_ui::Localizer::shared(language);
            for id in [
                layer_ui::MessageId::GALLERY_IMPORT,
                layer_ui::MessageId::GALLERY_SIDEBAR_ADD_FOLDER,
                layer_ui::MessageId::GALLERY_EMPTY_NEW,
                layer_ui::MessageId::GALLERY_BULK_STACK,
                layer_ui::MessageId::GALLERY_BULK_SHARE,
                layer_ui::MessageId::GALLERY_BULK_EXPORT,
            ] {
                let label = loc.text(id);
                assert!(!label.contains('…') && !label.ends_with("..."), "{language:?}: the {id:?} button reads {label:?}");
            }
            let view = GalleryView::default();
            let menu_label = |menu: &layer_ui::ContextMenu, action: GalleryAction| {
                menu.sections.iter().flatten()
                    .find(|item| item.action == Some(UiAction::Gallery { action: action.clone() }))
                    .map(|item| item.label.clone())
                    .unwrap_or_else(|| panic!("{language:?}: a {action:?} menu item"))
            };
            let background = view.empty_space_menu(Platform::Gtk, &loc);
            for (menu, action) in [
                (view.more_menu(&loc), GalleryAction::Import),
                (background.clone(), GalleryAction::Import),
                (background, GalleryAction::CreateNew),
            ] {
                let label = menu_label(&menu, action.clone());
                assert!(label.ends_with('…'), "{language:?}: the {action:?} menu item opens a dialog: {label:?}");
            }
        }
        let viewport = [1440.0_f32, 900.0_f32];
        let mut view = selecting(3);
        view.selected = BTreeSet::from([sample_ref("D0"), sample_ref("D1")]);
        view.selected_count = 2;
        let loc = layer_ui::Localizer::shared(layer_ui::localization::SHIPPED_LANGUAGES[0]);
        use layer_ui::gallery::GalleryBulkActionKind as Kind;
        view.bulk_actions = [
            (Kind::Share, layer_ui::MessageId::GALLERY_ACTION_EXPORT),
            (Kind::Duplicate, layer_ui::MessageId::GALLERY_ACTION_DUPLICATE),
            (Kind::Stack, layer_ui::MessageId::GALLERY_ACTION_STACK),
            (Kind::Delete, layer_ui::MessageId::GALLERY_ACTION_DELETE),
        ]
        .map(|(kind, id)| layer_ui::gallery::GalleryBulkAction { kind, label: loc.text(id).to_string(), enabled: true, destructive: false })
        .into();
        let mut host = gallery_host(viewport, view);
        host.set_accessibility_active(true);
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_000_000_000);
        let tree = host.build_accessibility_tree();
        let bar: Vec<String> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gallery-bulk-")))
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect();
        assert!(bar.len() >= 3, "the select bar shows its buttons: {bar:?}");
        assert!(bar.iter().all(|label| !label.contains('…')), "select bar buttons carry no ellipsis: {bar:?}");
    }

    #[test]
    fn the_capy_hides_and_shows_every_bar_control_but_itself_and_new_at_any_window_width() {
        layer_ui_kit::CapyTheme::install_ui_font();
        for viewport in [[1440.0_f32, 900.0_f32], [700.0, 900.0]] {
            let size = [viewport[0] as u32, viewport[1] as u32];
            let mut session = test_session_with_preset(Platform::Gtk, size, WorkspacePreset::Illustrator);
            let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
            let view = GalleryView {
                screen: ScreenMode::Gallery,
                items: vec![sample_drawing("Alpha", false, false)],
                can_return_to_canvas: true,
                ..GalleryView::default()
            };
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_accessibility_active(true);
            let mut now = 1_000_000_000;
            let mut shown = |host: &mut WorkspaceHost, hidden: bool| {
                let mut snap = (*gallery_snapshot(&base, view.clone())).clone();
                Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_hidden = hidden;
                host.update_snapshot(Arc::new(snap), 0);
                let mut tree = None;
                for _ in 0..2 {
                    now += 1_000_000_000;
                    let _ = host.build_scene(viewport, 1.0, Some(false), now);
                    tree = Some(host.build_accessibility_tree());
                }
                let tree = tree.unwrap();
                let ids: BTreeSet<String> = tree.nodes.iter().filter_map(|(_, n)| n.author_id().filter(|id| id.starts_with("gallery-")).map(str::to_owned)).collect();
                (tree, ids)
            };
            let (tree, ids) = shown(&mut host, false);
            for id in ["gallery-capy", "gallery-new", "gallery-select", "gallery-import"] {
                assert!(ids.contains(id), "{viewport:?}: {id} with the chrome shown: {ids:?}");
            }
            let (capy, _) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("gallery-capy")).unwrap();
            let request = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *capy, data: None };
            let out = host.apply_accessibility_action(request, 3);
            assert!(
                out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: UiAction::GallerySidebar { open: false }, .. }))),
                "{viewport:?}: the Capy hides the chrome"
            );
            let (tree, ids) = shown(&mut host, true);
            assert!(ids.contains("gallery-capy") && ids.contains("gallery-new"), "{viewport:?}: {ids:?}");
            for id in ["gallery-select", "gallery-import"] {
                assert!(!ids.contains(id), "{viewport:?}: {id} hides with the chrome: {ids:?}");
            }
            assert!(!ids.iter().any(|id| id.starts_with("gallery-crumb") || id.starts_with("gallery-sidebar")), "{viewport:?}: {ids:?}");
            let (capy, _) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("gallery-capy")).unwrap();
            let request = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *capy, data: None };
            let out = host.apply_accessibility_action(request, 3);
            assert!(
                out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: UiAction::GallerySidebar { open: true }, .. }))),
                "{viewport:?}: the Capy shows the chrome again"
            );
        }
    }

    fn sidebar_gallery(viewport: [f32; 2]) -> (WorkspaceHost, Arc<UiSnapshot>, GalleryView) {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        layer_ui_kit::CapyTheme::install_ui_font();
        let mut session = test_session_with_preset(Platform::Gtk, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Illustrator);
        let mut base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        Arc::make_mut(&mut base).acked_action_seq = 0;
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false)],
            sidebar: vec![GallerySidebarEntry {
                label: "Capy Canvas".into(),
                subtitle: None,
                count: Some(1),
                active: true,
                unavailable: false,
                depth: 0,
                kind: GallerySidebarKind::Location { folder: None, removable: false },
            }],
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        (host, base, view)
    }

    #[test]
    fn capy_mode_cross_fades_the_bar_on_the_sidebar_slide_and_slides_the_sidebar_rows_whole() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        use std::collections::BTreeMap;
        struct Frame { slide: Option<f32>, chrome: Vec<(String, f32)>, bare: Vec<(String, f32)>, fixed: Vec<(String, f32)>, rows: Vec<(String, f32)> }
        let toggles: [(u64, bool); 3] = [(0, true), (600, false), (704, true)];
        let mut wide_slide: BTreeMap<(bool, u64), f32> = BTreeMap::new();
        for viewport in [[1200.0_f32, 800.0], [700.0, 800.0]] {
            let (_, base, mut view) = sidebar_gallery(viewport);
            view.path = ["Drawings", "Studies"].map(|label| layer_ui::gallery::GalleryPathSegment { label: label.into(), link: None }).to_vec();
            view.route = GalleryRoute::Stack { name: "Studies".into() };
            view.sidebar.push(GallerySidebarEntry {
                label: "Add folder".into(), subtitle: None, count: None, active: false, unavailable: false, depth: 0, kind: GallerySidebarKind::AddFolder,
            });
            let snap_for = |hidden: bool| {
                let mut snap = (*gallery_snapshot(&base, view.clone())).clone();
                Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_hidden = hidden;
                Arc::new(snap)
            };
            for dark in [false, true] {
                let mut host = WorkspaceHost::with_platform(Platform::Gtk);
                let settle = |host: &mut WorkspaceHost, hidden: bool, now: u64| {
                    host.update_snapshot(snap_for(hidden), now);
                    let _ = host.build_scene(viewport, 1.0, Some(dark), now);
                    let _ = host.build_scene(viewport, 1.0, Some(dark), now + 1_000_000_000);
                    let layout = host.latest_layout();
                    let hits: Vec<(GalleryPart, ctk_scene::Rect)> = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.gallery(*hit).map(|part| (part, *rect))).collect();
                    hits
                };
                let shown_hits = settle(&mut host, false, 1_000_000_000);
                let hidden_hits = settle(&mut host, true, 3_000_000_000);
                let shown_hits_again = settle(&mut host, false, 5_000_000_000);
                assert_eq!(shown_hits, shown_hits_again);
                let rect_of = |hits: &[(GalleryPart, ctk_scene::Rect)], part: GalleryPart| hits.iter().find(|(p, _)| *p == part).map(|(_, r)| *r);
                let bare = rect_of(&hidden_hits, GalleryPart::NewDrawing).expect("bare +");
                let fixed: Vec<(String, ctk_scene::Rect)> = shown_hits.iter()
                    .filter(|(part, _)| matches!(part, GalleryPart::Capy | GalleryPart::WindowControl(_)))
                    .map(|(part, rect)| (format!("{part:?}"), *rect)).collect();
                assert_eq!(fixed.len(), 4);
                let settled_panel = rect_of(&shown_hits, GalleryPart::SidebarPanel);
                let band = 48.0;
                let sample = |host: &mut WorkspaceHost, now: u64| -> Frame {
                    let built = host.build_scene(viewport, 1.0, Some(dark), now);
                    let scene = &built.scene;
                    let layout = host.latest_layout();
                    let panel = layout.hits.iter().find_map(|(rect, hit)| (layout.parts.gallery(*hit) == Some(GalleryPart::SidebarPanel)).then_some(*rect));
                    for (name, rect) in &fixed {
                        assert!(layout.hits.iter().any(|(r, hit)| layout.parts.gallery(*hit).is_some_and(|p| format!("{p:?}") == *name) && r == rect), "{name} stays at {rect:?}");
                    }
                    let mut frame = Frame {
                        slide: settled_panel.map(|settled| panel.map_or(0.0, |panel| panel.width / settled.width)),
                        chrome: Vec::new(), bare: Vec::new(), fixed: Vec::new(), rows: Vec::new(),
                    };
                    for cmd in scene.display_list.commands.iter() {
                        let bounds = cmd.world_bounds(&scene.transforms);
                        let opacity = scene.effects.effective_opacity(cmd.effect());
                        if let ctk_scene::DrawCmd::TextRun(run) = cmd && bounds.y > band && let Some(panel) = panel {
                            frame.rows.push((run.text.to_string(), panel.max_x() - bounds.x));
                        }
                        if bounds.max_y() > band + 0.5 || bounds.height >= band - 0.5 {
                            continue;
                        }
                        let inside = |rect: &ctk_scene::Rect| bounds.intersect(*rect) == bounds;
                        let what = match cmd {
                            ctk_scene::DrawCmd::TextRun(run) => format!("text {}", run.text),
                            ctk_scene::DrawCmd::Icon { icon, .. } => format!("icon {} at {:.0}", icon.as_str(), bounds.x),
                            _ => format!("quad at {:.0},{:.0} {:.0}x{:.0}", bounds.x, bounds.y, bounds.width, bounds.height),
                        };
                        if fixed.iter().any(|(_, rect)| inside(rect)) {
                            frame.fixed.push((what, opacity));
                        } else if inside(&bare) && matches!(cmd, ctk_scene::DrawCmd::Icon { .. }) {
                            frame.bare.push((what, opacity));
                        } else {
                            frame.chrome.push((what, opacity));
                        }
                    }
                    frame
                };
                let settled_rows = {
                    let frame = sample(&mut host, 6_000_000_000);
                    assert!(frame.chrome.len() >= 6, "{:?}", frame.chrome);
                    frame.rows
                };
                let start = 10_000_000_000u64;
                let mut previous_slide = 1.0;
                for ms in (0..=1000u64).step_by(8) {
                    let now = start + ms * 1_000_000;
                    if let Some((_, hidden)) = toggles.iter().find(|(at, _)| *at == ms) {
                        host.update_snapshot(snap_for(*hidden), now);
                    }
                    let frame = sample(&mut host, now);
                    let case = format!("{viewport:?} dark={dark} at {ms}ms");
                    let slide = match frame.slide {
                        Some(slide) => {
                            wide_slide.insert((dark, ms), slide);
                            slide
                        }
                        None => wide_slide[&(dark, ms)],
                    };
                    let heading = toggles.iter().rev().find(|(at, _)| *at < ms).is_none_or(|(_, hidden)| !hidden);
                    assert!(if heading { slide >= previous_slide - 1e-4 } else { slide <= previous_slide + 1e-4 }, "{case}: the slide follows the last toggle, {previous_slide} then {slide}");
                    previous_slide = slide;
                    for (what, opacity) in &frame.fixed {
                        assert_eq!(*opacity, 1.0, "{case}: {what} stays fully drawn");
                    }
                    for (what, opacity) in &frame.chrome {
                        assert!((opacity - slide).abs() < 0.01, "{case}: {what} fades with the sidebar slide {slide}, drawn at {opacity}");
                    }
                    assert!(slide < 0.01 || frame.chrome.len() >= 6, "{case}: the bar's controls draw while the slide shows them: {:?}", frame.chrome);
                    for (what, opacity) in &frame.bare {
                        assert!((opacity - (1.0 - slide)).abs() < 0.01, "{case}: the bare {what} fades against the slide {slide}, drawn at {opacity}");
                    }
                    assert!(slide > 0.99 || !frame.bare.is_empty(), "{case}: the bare + draws while the slide hides the bar");
                    if frame.slide.is_some_and(|slide| slide > 0.0) {
                        for (text, offset) in &settled_rows {
                            assert!(
                                frame.rows.iter().any(|(t, o)| t == text && (o - offset).abs() < 0.5),
                                "{case}: the sidebar row {text:?} slides whole with the column, {offset} from its edge, got {:?}", frame.rows
                            );
                        }
                    }
                }
                assert_eq!(previous_slide, 0.0, "{viewport:?} dark={dark}: the slide settles hidden");
            }
        }
    }

    #[test]
    fn the_zen_key_reaches_the_shortcuts_in_the_gallery_unless_a_control_keeps_it_as_in_the_paint_view() {
        let viewport = [1440.0_f32, 900.0_f32];
        let (mut host, base, _) = sidebar_gallery(viewport);
        let tab = key(ctk::text_edit::KEYSYM_TAB);
        let shift_tab = KeyPress { modifiers: KeyModifiers { shift: true, ..Default::default() }, ..key(ctk::text_edit::KEYSYM_ISO_LEFT_TAB) };
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_000_000_000);
        let mut canvas = WorkspaceHost::with_platform(Platform::Gtk);
        canvas.update_snapshot(base, 0);
        let _ = canvas.build_scene(viewport, 1.0, Some(false), 2_000_000_000);
        for (screen, host) in [("gallery", &mut host), ("paint view", &mut canvas)] {
            for press in [&tab, &shift_tab] {
                let out = host.key_event(press, 3_000_000_000);
                assert!(!out.consumed && out.ops.is_empty(), "{screen}: with nothing focused the key goes on to the shortcuts");
            }
        }
        host.set_focused_a11y_node_keyboard(Some(GalleryPart::Capy.node()));
        assert!(host.key_event(&tab, 3_000_000_000).consumed, "Tab moves keyboard focus once a control has it");
        assert_ne!(host.focused_a11y_node(), Some(GalleryPart::Capy.node()));
        assert!(host.key_event(&shift_tab, 3_000_000_000).consumed);
        assert_eq!(host.focused_a11y_node(), Some(GalleryPart::Capy.node()), "Shift+Tab moves focus back");
        let (mut host, _) = rename_host();
        assert!(host.key_event(&tab, 2_000_000_000).consumed, "the rename field keeps Tab");
    }

    fn saved_sidebar_widths(ops: &[AppOutputOp]) -> Vec<f32> {
        ops.iter().filter_map(|op| match op {
            AppOutputOp::Action(SessionCommand::Ui { action: UiAction::GallerySidebarWidth { width }, .. }) => Some(*width),
            _ => None,
        }).collect()
    }

    #[test]
    fn dragging_the_sidebar_edge_resizes_it_between_fixed_bounds_and_saves_the_width_on_release() {
        use layer_ui::gallery::{SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH};
        let viewport = [1440.0_f32, 900.0_f32];
        let (mut host, base, view) = sidebar_gallery(viewport);
        let mut now = 1_000_000_000;
        let mut edge = |host: &mut WorkspaceHost| {
            let mut edges = Vec::new();
            for _ in 0..2 {
                now += 1_000_000_000;
                let built = host.build_scene(viewport, 1.0, Some(false), now);
                edges = built.scene.display_list.commands.iter().filter_map(|c| match c {
                    ctk_scene::DrawCmd::QuadSdf { rect, .. } if rect.x == 0.0 && rect.height >= 600.0 && rect.width < viewport[0] => Some(rect.max_x()),
                    _ => None,
                }).collect();
            }
            assert_eq!(edges.len(), 1, "one sidebar column: {edges:?}");
            edges[0]
        };
        assert_eq!(edge(&mut host), SIDEBAR_WIDTH);
        let y = 600.0;
        let pointer = |host: &mut WorkspaceHost, phase, x: f32, at: u64| {
            host.dispatch_pointer(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, [x, y], viewport, at))
        };
        let widths = saved_sidebar_widths;
        assert!(widths(&pointer(&mut host, ctk::PointerPhase::Down, SIDEBAR_WIDTH, 20_000_000_000).ops).is_empty());
        for (x, width) in [(330.0, 330.0), (0.0, SIDEBAR_MIN_WIDTH), (2000.0, SIDEBAR_MAX_WIDTH), (300.0, 300.0)] {
            assert!(widths(&pointer(&mut host, ctk::PointerPhase::Move, x, 20_100_000_000).ops).is_empty(), "nothing is saved mid-drag");
            assert_eq!(edge(&mut host), width, "the edge follows the pointer to {x} within the fixed bounds");
        }
        let released = pointer(&mut host, ctk::PointerPhase::Up, 300.0, 20_200_000_000);
        assert_eq!(widths(&released.ops), vec![300.0], "the width is saved once, on release");
        assert_eq!(edge(&mut host), 300.0, "the released width holds until the saved one arrives");
        let mut snap = (*gallery_snapshot(&base, view)).clone();
        snap.acked_action_seq = host.peek_action_seq();
        Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_width = Some(300.0);
        host.update_snapshot(Arc::new(snap.clone()), 0);
        assert_eq!(edge(&mut host), 300.0, "the saved width takes over");
        Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_width = Some(320.0);
        host.update_snapshot(Arc::new(snap), 0);
        assert_eq!(edge(&mut host), 320.0, "the finished drag no longer overrides the saved width");
    }

    #[test]
    fn a_finger_resizes_the_sidebar_from_the_empty_margins_beside_its_edge() {
        use layer_ui::gallery::SIDEBAR_WIDTH;
        let viewport = [1440.0_f32, 900.0_f32];
        let key = layer_ui_kit::components::gallery::gallery_scroll_key();
        for (offset, y, presented, travel, saved, scrolls) in [
            (22.0, 400.0, 0.0, [0.0, -80.0], vec![], true),
            (-9.0, 400.0, 0.0, [40.0, 0.0], vec![SIDEBAR_WIDTH + 40.0], false),
            (0.0, 400.0, 0.0, [40.0, 0.0], vec![SIDEBAR_WIDTH + 40.0], false),
            (22.0, 400.0, 0.0, [40.0, 0.0], vec![SIDEBAR_WIDTH + 40.0], false),
            (22.0, 880.0, 80.0, [40.0, 0.0], vec![SIDEBAR_WIDTH + 40.0], false),
            (-14.0, 400.0, 0.0, [40.0, 0.0], vec![], false),
        ] {
            let (mut host, base, mut view) = sidebar_gallery(viewport);
            view.items = (0..60).map(|i| sample_drawing(&format!("Drawing {i}"), false, false)).collect();
            host.update_snapshot(gallery_snapshot(&base, view), 0);
            for now in [1_000_000_000, 2_000_000_000] {
                let _ = host.build_scene(viewport, 1.0, Some(false), now);
            }
            host.record_submitted_scene(1);
            host.ack_scene_presented(1);
            host.ack_presented_scrolls(1, Arc::from([ctk::PresentedScroll { key, offset_y: presented, coasting: false }]));
            let from = [SIDEBAR_WIDTH + offset, y];
            let mut widths = Vec::new();
            for (step, phase) in [(0.0, ctk::PointerPhase::Down), (0.5, ctk::PointerPhase::Move), (1.0, ctk::PointerPhase::Move), (1.0, ctk::PointerPhase::Up)] {
                let at = [from[0] + travel[0] * step, from[1] + travel[1] * step];
                let out = host.dispatch_pointer(ctk::PointerEvent::touch(1, phase, at, viewport, 3_000_000_000 + (step * 1e8) as u64));
                widths.extend(saved_sidebar_widths(&out.ops));
            }
            assert_eq!((widths, host.scroll_offset(key) > presented), (saved, scrolls), "a finger at {from:?} moving {travel:?}, scrolled {presented}");
        }
    }

    #[test]
    fn the_sidebar_edge_is_a_focusable_separator_that_arrow_keys_resize_within_the_drag_bounds() {
        use layer_ui::gallery::{SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH};
        use layer_ui_kit::metrics::gallery::SIDEBAR_WIDTH_STEP;
        let viewport = [1440.0_f32, 900.0_f32];
        let (mut host, base, view) = sidebar_gallery(viewport);
        for now in [1_000_000_000, 2_000_000_000] {
            let _ = host.build_scene(viewport, 1.0, Some(false), now);
        }
        let node = GalleryPart::SidebarDivider.node();
        let tree = host.build_accessibility_tree();
        let (_, edge) = tree.nodes.iter().find(|(id, _)| *id == node).expect("the sidebar edge is in the accessibility tree");
        assert_eq!(edge.role(), Role::Splitter);
        assert_eq!(edge.orientation(), Some(accesskit::Orientation::Vertical));
        assert!(edge.supports_action(accesskit::Action::Focus));
        assert_eq!(edge.numeric_value(), Some(f64::from(SIDEBAR_WIDTH)));
        assert_eq!(edge.min_numeric_value(), Some(f64::from(SIDEBAR_MIN_WIDTH)));
        assert_eq!(edge.numeric_value_step(), Some(f64::from(SIDEBAR_WIDTH_STEP)));
        let ring = |host: &mut WorkspaceHost, now| host.build_scene(viewport, 1.0, Some(false), now).scene.display_list.commands.iter().any(|c| matches!(c,
            ctk_scene::DrawCmd::StrokeQuad { rect, .. } if rect.x < SIDEBAR_WIDTH && rect.max_x() > SIDEBAR_WIDTH && rect.height >= 600.0));
        assert!(!ring(&mut host, 2_100_000_000));
        host.set_focused_a11y_node_keyboard(Some(node));
        assert!(ring(&mut host, 2_200_000_000), "the focused edge shows a focus ring");
        let press = |host: &mut WorkspaceHost, keysym| saved_sidebar_widths(&host.key_press(&key(keysym), ctk::KeyPhase::Down(None), 2_000_000_000).ops);
        assert_eq!(press(&mut host, KEYSYM_RIGHT), vec![SIDEBAR_WIDTH + SIDEBAR_WIDTH_STEP]);
        assert_eq!(press(&mut host, KEYSYM_LEFT), vec![SIDEBAR_WIDTH - SIDEBAR_WIDTH_STEP]);
        let mut snap = (*gallery_snapshot(&base, view)).clone();
        Arc::make_mut(&mut snap.settings).settings.gallery_sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        host.update_snapshot(Arc::new(snap), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 3_000_000_000);
        assert_eq!(press(&mut host, KEYSYM_LEFT), vec![SIDEBAR_MIN_WIDTH], "the edge stops at the drag's minimum");
    }

    fn tapped_open(base: &Arc<UiSnapshot>, viewport: [f32; 2], dark: bool, reduced: bool) -> (WorkspaceHost, u64) {
        let mut item = sample_drawing("Alpha", false, false);
        if let GalleryItem::Drawing(d) = &mut item {
            d.open_tab = None;
        }
        let gallery = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![item], ..GalleryView::default() };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(reduced);
        host.update_snapshot(gallery_snapshot(base, gallery.clone()), 0);
        assert!(host.build_scene(viewport, 1.0, Some(dark), 1_000_000_000).glass_still.is_none());
        let tap_at = 2_000_000_000u64;
        let _ = host.pointer_click(rect_center(gallery_part_rect(&host, item_part(&host, 0))), viewport, tap_at);
        owner_answers(&mut host, base, GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            active_canvas_size: Some([1920, 1080]),
            active_paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            can_return_to_canvas: true,
            ..gallery
        }, tap_at + 40_000_000);
        (host, tap_at)
    }

    #[test]
    fn opening_panels_rest_on_the_drawings_still_until_its_canvas_is_ready() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        for dark in [false, true] {
            let (mut host, tap_at) = tapped_open(&cold_glass(&base), viewport, dark, false);
            let fills = |scene: &ctk_scene::SceneTransaction, area: ctk_scene::Rect| scene.display_list.commands.iter().position(|cmd|
                matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } if *rect == area && fill[3] == 1.0) && scene.effects.effective_opacity(cmd.effect()) == 1.0);
            let screen = ctk_scene::Rect::from_size(viewport);
            let build = |host: &mut WorkspaceHost, ms: u64| {
                let t = tap_at + ms * 1_000_000;
                let built = host.build_scene(viewport, 1.0, Some(dark), t);
                let panel = built.scene.display_list.commands.iter().position(|cmd|
                    matches!(cmd, ctk_scene::DrawCmd::GlassPanel { .. }) && built.scene.effects.effective_opacity(cmd.effect()) > 0.0);
                (built, switch_sample(host, t), panel)
            };
            for ms in (60..=700).step_by(20) {
                let (built, switch, panel) = build(&mut host, ms);
                assert!(switch.primary_chrome_opacity == 0.0 && panel.is_none() && built.glass_still.is_none(), "dark={dark} at {ms} ms: panels wait for their glass");
            }
            prepare_glass(&mut host, true, tap_at + 700_000_000);
            let (fading, switch, panel) = build(&mut host, 780);
            assert!(switch.primary_chrome_opacity > 0.1 && switch.primary_chrome_opacity < 0.9);
            assert!(fills(&fading.scene, screen) < panel && panel.is_some(), "dark={dark}: fading panels lie on the opaque screen that hides the canvas");
            let still = fading.glass_still.expect("panels blur the drawing's preview");
            assert_eq!(Some(still.paper), switch.hero_rect);
            assert!(fills(&still.scene, screen).is_some() && fills(&still.scene, still.paper).is_some());
            let (shown, switch, _) = build(&mut host, 860);
            assert!(switch.primary_chrome_opacity == 1.0 && shown.hides_live_canvas);
            assert!(Arc::ptr_eq(&still, &shown.glass_still.unwrap()), "an unchanged preview is painted once");

            assert!(ready_canvas(&mut host, tap_at + 870_000_000));
            let frames: Vec<_> = (880..2_000).step_by(10).map(|ms| build(&mut host, ms)).collect();
            let handoff = frames.iter().position(|(built, ..)| !built.hides_live_canvas).expect("the live canvas replaces the preview");
            assert!(frames[..handoff].iter().all(|(built, ..)| built.glass_still.is_some()), "dark={dark}: panels blur the preview until the canvas shows");
            assert!(frames[handoff..].iter().all(|(built, ..)| built.glass_still.is_none()), "dark={dark}: the canvas replaces the preview as soon as it shows");
            let settled = frames.iter().find(|(_, switch, _)| !switch.active);
            assert!(settled.is_some_and(|(built, ..)| built.scene.full_redraw), "dark={dark}");
        }
    }

    fn cold_glass(base: &UiSnapshot) -> Arc<UiSnapshot> {
        let mut cold = base.clone();
        cold.glass_prepared = false;
        Arc::new(cold)
    }

    fn prepare_glass(host: &mut WorkspaceHost, prepared: bool, now_ns: u64) -> bool {
        let mut snap = (**host.snapshot().unwrap()).clone();
        snap.glass_prepared = prepared;
        host.update_snapshot(Arc::new(snap), now_ns).needs_rebuild
    }

    #[test]
    fn opening_panels_fade_in_once_whatever_the_glass_reports_later() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        for (reduced, replaced_at) in [(false, 0.5), (false, 1.0), (true, 0.5), (true, 1.0)] {
            let (mut host, tap_at) = tapped_open(&base, viewport, false, reduced);
            let (mut shown, mut replaced, mut t) = (Vec::new(), None, tap_at);
            while t < tap_at + 3_000_000_000 {
                t += 16_000_000;
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                let opacity = switch_sample(&host, t).primary_chrome_opacity;
                shown.push(opacity);
                if replaced.is_none() && opacity >= replaced_at {
                    prepare_glass(&mut host, false, t);
                    prepare_glass(&mut host, true, t + 8_000_000);
                    replaced = Some(t);
                }
                if replaced.is_some_and(|at| t == at + 160_000_000) { assert!(ready_canvas(&mut host, t)); }
                if replaced.is_some_and(|at| t == at + 480_000_000) { prepare_glass(&mut host, false, t); }
            }
            assert!(replaced.is_some() && !host.screen_switch().is_animating(), "reduced={reduced} at {replaced_at}");
            assert!(shown.windows(2).all(|w| w[1] >= w[0]) && shown.last() == Some(&1.0), "reduced={reduced} replaced at {replaced_at}: {shown:?}");
        }
    }

    const PHONE: [f32; 2] = [390.0, 844.0];

    fn phone_base() -> Arc<UiSnapshot> {
        layer_ui_kit::CapyTheme::install_ui_font();
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        apply_host_measurements(&mut session, PHONE, 2.0, 1)
    }

    fn phone_gallery(base: &Arc<UiSnapshot>, view: GalleryView, reduced: bool) -> WorkspaceHost {
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(reduced);
        host.update_snapshot(gallery_snapshot(base, view), 0);
        let _ = host.build_scene(PHONE, 2.0, Some(true), 1_000_000_000);
        host
    }

    fn glass_rails(built: &crate::BuiltScene) -> Vec<f32> {
        built.scene.display_list.commands.iter()
            .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassRail { .. }))
            .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
            .collect()
    }

    fn reveal_with_replaced_canvas(host: &mut WorkspaceHost, from: u64, replace_at: f32, adopt: impl FnOnce(&mut WorkspaceHost, u64)) -> (Vec<f32>, Vec<f32>) {
        let (mut panels, mut rails, mut replaced, mut adopt, mut t) = (Vec::new(), Vec::new(), None, Some(adopt), from);
        while t < from + 3_000_000_000 {
            t += 16_000_000;
            let built = host.build_scene(PHONE, 2.0, Some(true), t);
            let sample = switch_sample(host, t);
            let shown = glass_rails(&built);
            assert!(shown.is_empty() || !sample.hide_live_canvas, "rails over a covered canvas at {t}");
            assert!(built.glass_still.is_some() || !(sample.hide_live_canvas && sample.primary_chrome_opacity > 0.0), "panels over a covered canvas blur its picture at {t}: {sample:?}");
            panels.push(sample.primary_chrome_opacity);
            rails.push(shown.into_iter().fold(0.0, f32::max));
            if replaced.is_none() && sample.primary_chrome_opacity >= replace_at {
                if let Some(adopt) = adopt.take() { adopt(host, t); }
                prepare_glass(host, false, t);
                replaced = Some(t);
            }
            if replaced.is_some_and(|at| t == at + 32_000_000) { prepare_glass(host, true, t); }
            if replaced.is_some_and(|at| t == at + 160_000_000) { let _ = ready_canvas(host, t); }
        }
        assert!(replaced.is_some() && !host.screen_switch().is_animating(), "replaced={replaced:?} panels {panels:?}");
        (panels, rails)
    }

    fn assert_revealed_once(what: &str, (panels, rails): (Vec<f32>, Vec<f32>)) {
        assert!(panels.windows(2).all(|w| w[1] >= w[0]) && panels.last() == Some(&1.0), "{what}: panels {panels:?}");
        assert!(rails.windows(2).all(|w| w[1] >= w[0]) && rails.last() == Some(&1.0), "{what}: rails {rails:?}");
    }

    fn canvas_view(drawing: &str, size: [u32; 2], gallery: GalleryView) -> GalleryView {
        GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref(drawing)),
            active_canvas_size: Some(size),
            active_paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            can_return_to_canvas: true,
            ..gallery
        }
    }

    #[test]
    fn opening_another_open_tab_reveals_its_panels_and_rails_once() {
        let base = phone_base();
        let mut beta = sample_drawing("Beta", true, false);
        if let GalleryItem::Drawing(d) = &mut beta { d.open_tab = Some(2); }
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false), beta],
            active_drawing: Some(sample_ref("Alpha")),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        for reduced in [false, true] {
            for replace_at in [0.0, 0.5, 1.0] {
                let mut host = phone_gallery(&base, gallery.clone(), reduced);
                let tap_at = 2_000_000_000u64;
                let _ = host.pointer_click(rect_center(gallery_part_rect(&host, item_part(&host, 1))), PHONE, tap_at);
                owner_answers(&mut host, &base, canvas_view("Beta", [1920, 1080], gallery.clone()), tap_at);
                assert_revealed_once(&format!("reduced={reduced} replaced at {replace_at}"), reveal_with_replaced_canvas(&mut host, tap_at, replace_at, |_, _| {}));
            }
        }
    }

    fn first_slot_flight(key: DrawingKey, size: [u32; 2]) -> GalleryFlight {
        GalleryFlight {
            serial: next_test_serial(),
            dispatch_seq: None,
            direction: GalleryFlightDirection::Open,
            target: GalleryFlightTarget::FirstSlot(key),
            phase: GalleryFlightPhase::Adopted,
            whole: None,
            capture_pending: false,
            canvas_size: Some(size),
            paper_color: Some([1.0, 1.0, 1.0, 1.0]),
            instance: Some(1),
            ready: false,
            interrupted: false,
        }
    }

    fn adopted_first_slot(base: &Arc<UiSnapshot>, drawing: &str, size: [u32; 2], reduced: bool) -> (WorkspaceHost, u64) {
        let gallery = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        let mut host = phone_gallery(base, gallery.clone(), reduced);
        let mut items = gallery.items.clone();
        items.insert(0, sample_drawing(drawing, true, false));
        let adopted_at = 2_000_000_000u64;
        host.update_snapshot(gallery_snapshot(base, GalleryView {
            items,
            flight: Some(first_slot_flight(test_drawing_key(&sample_ref(drawing)), size)),
            ..canvas_view(drawing, size, gallery)
        }), adopted_at);
        (host, adopted_at)
    }

    #[test]
    fn a_new_drawing_reveals_its_panels_and_rails_once() {
        let base = phone_base();
        for reduced in [false, true] {
            for replace_at in [0.0, 0.5, 1.0] {
                let (mut host, adopted_at) = adopted_first_slot(&base, "Untitled", [800, 1200], reduced);
                assert!(host.screen_switch().is_animating(), "the new drawing flies from the first slot");
                assert_revealed_once(&format!("reduced={reduced} replaced at {replace_at}"), reveal_with_replaced_canvas(&mut host, adopted_at, replace_at, |_, _| {}));
            }
        }
    }

    #[test]
    fn an_imported_picture_reveals_its_panels_and_rails_once() {
        let base = phone_base();
        let (sky, picture) = sky_picture();
        let gallery = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![picture.clone(), sample_drawing("Beta", false, false)], ..GalleryView::default() };
        for reduced in [false, true] {
            for replace_at in [0.0, 0.5, 1.0] {
                let what = format!("reduced={reduced} replaced at {replace_at}");
                let mut host = phone_gallery(&base, gallery.clone(), reduced);
                let tap_at = 2_000_000_000u64;
                let out = host.pointer_click(rect_center(gallery_part_rect(&host, item_part(&host, 0))), PHONE, tap_at);
                assert_eq!(gallery_actions(&out.ops), vec![GalleryAction::ImportFile { target: sky.clone() }]);
                confirm_import(&mut host, &base, &gallery, PHONE, 2.0, tap_at);
                assert!(host.screen_switch().is_animating(), "{what}: confirming the import starts the flight");
                let imported = GalleryView { items: vec![sample_drawing("Sky", true, false), picture.clone(), sample_drawing("Beta", false, false)], ..canvas_view("Sky", [1600, 900], gallery.clone()) };
                let base = base.clone();
                assert_revealed_once(&format!("confirmed import, {what}"), reveal_with_replaced_canvas(&mut host, tap_at, replace_at, move |host, t| owner_answers(host, &base, imported, t)));
            }
        }
        for reduced in [false, true] {
            for replace_at in [0.0, 0.5, 1.0] {
                let (mut host, adopted_at) = adopted_first_slot(&base, "Photo", [3000, 4000], reduced);
                assert_revealed_once(&format!("direct import, reduced={reduced} replaced at {replace_at}"), reveal_with_replaced_canvas(&mut host, adopted_at, replace_at, |_, _| {}));
            }
        }
    }

    #[test]
    fn a_drawing_read_late_reveals_its_panels_and_rails_once() {
        let base = phone_base();
        let gallery = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        for reduced in [false, true] {
            for replace_at in [0.5, 1.0] {
                let mut host = phone_gallery(&base, gallery.clone(), reduced);
                let tap_at = 2_000_000_000u64;
                let _ = host.pointer_click(rect_center(gallery_part_rect(&host, item_part(&host, 0))), PHONE, tap_at);
                owner_answers(&mut host, &base, GalleryView { opening: Some(sample_ref("Alpha")), ..gallery.clone() }, tap_at);
                let (base, opened) = (base.clone(), canvas_view("Alpha", [1920, 1080], gallery.clone()));
                assert_revealed_once(&format!("reduced={reduced} read at {replace_at}"), reveal_with_replaced_canvas(&mut host, tap_at, replace_at, move |host, t| owner_answers(host, &base, opened, t)));
            }
        }
    }

    #[test]
    fn a_drawing_tapped_during_the_launch_reveal_and_read_late_blurs_its_picture_until_its_canvas_shows() {
        let mut launching = (*phone_base()).clone();
        launching.launch = layer_ui::LaunchView { visible: false, finished: true, revealing: true, frame: None, progress: 1.0 };
        let base = Arc::new(launching);
        let gallery = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 1_900_000_000);
        let _ = host.build_scene(PHONE, 2.0, Some(true), 1_950_000_000);
        let tap_at = 2_000_000_000u64;
        let _ = host.pointer_click(rect_center(gallery_part_rect(&host, item_part(&host, 0))), PHONE, tap_at);
        assert!(host.screen_switch().is_animating(), "a tap during the launch reveal starts the flight");
        owner_answers(&mut host, &base, GalleryView { opening: Some(sample_ref("Alpha")), ..gallery.clone() }, tap_at);
        let opened = canvas_view("Alpha", [1920, 1080], gallery);
        assert_revealed_once("read late during the launch reveal", reveal_with_replaced_canvas(&mut host, tap_at, 1.0, move |host, t| owner_answers(host, &base, opened, t)));
    }

    #[test]
    fn a_cold_opening_that_turns_opaque_shows_its_panels_without_waiting_for_glass() {
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let (mut host, tap_at) = tapped_open(&cold_glass(&base), viewport, false, false);
        let mut opaque = (**host.snapshot().unwrap()).clone();
        Arc::make_mut(&mut opaque.settings).high_contrast = true;
        host.update_snapshot(Arc::new(opaque), tap_at + 100_000_000);
        let shown = (1..40u64).map(|f| {
            let t = tap_at + 100_000_000 + f * 16_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(false), t);
            switch_sample(&host, t).primary_chrome_opacity
        }).collect::<Vec<_>>();
        assert_eq!(shown.last(), Some(&1.0), "high contrast panels need no glass: {shown:?}");
    }

    #[test]
    fn rails_keep_fading_in_through_a_readiness_dip() {
        let base = phone_base();
        let (mut host, adopted_at) = adopted_first_slot(&base, "Untitled", [800, 1200], false);
        let (mut rails, mut dips, mut t) = (Vec::new(), Vec::new(), adopted_at);
        assert!(ready_canvas(&mut host, adopted_at + 200_000_000));
        while t < adopted_at + 3_000_000_000 {
            t += 16_000_000;
            let shown = glass_rails(&host.build_scene(PHONE, 2.0, Some(true), t)).into_iter().fold(0.0, f32::max);
            rails.push(shown);
            let dip_due = match dips.len() { 0 => shown > 0.0 && shown < 1.0, 1 => !host.screen_switch().is_animating() && shown == 1.0, _ => false };
            if dip_due {
                prepare_glass(&mut host, false, t);
                dips.push(t);
            }
            if dips.last().is_some_and(|&at| t == at + 32_000_000) { prepare_glass(&mut host, true, t); }
        }
        assert_eq!(dips.len(), 2, "dips during and after the fade: {rails:?}");
        assert!(rails.windows(2).all(|w| w[1] >= w[0]) && rails.last() == Some(&1.0), "rails {rails:?}");
    }

    #[test]
    fn restarting_the_canvas_keeps_settled_panels_and_rails() {
        let base = phone_base();
        let (mut host, adopted_at) = adopted_first_slot(&base, "Untitled", [800, 1200], false);
        let _ = reveal_with_replaced_canvas(&mut host, adopted_at, 0.0, |_, _| {});
        let settled_at = adopted_at + 3_100_000_000;
        let (panels, rails) = reveal_with_replaced_canvas(&mut host, settled_at, 1.0, |_, _| {});
        assert!(panels.iter().all(|&p| p == 1.0), "panels {panels:?}");
        assert!(rails.iter().all(|&r| r == 1.0), "rails {rails:?}");

        let (mut host, adopted_at) = adopted_first_slot(&base, "Untitled", [800, 1200], false);
        assert!(ready_canvas(&mut host, adopted_at));
        assert_revealed_once("restart during an opening whose drawing was ready", reveal_with_replaced_canvas(&mut host, adopted_at, 0.5, |_, _| {}));
    }

    #[test]
    fn opening_phone_rails_withhold_until_live_canvas_then_fade_in() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let fade_ns = layer_ui_kit::CAPY_METRICS.motion.menu().enter.duration.as_nanos() as u64;
        let has_slider_a11y = |host: &mut WorkspaceHost| -> bool {
            host.build_accessibility_tree().nodes.iter().any(|(_, node)| {
                node.author_id().is_some_and(|id| id.starts_with("phone-slider-"))
            })
        };
        let slider_hits = |host: &WorkspaceHost| -> usize {
            host.latest_layout().parts.0.values().filter_map(|p| match &**p {
                crate::targets::MountedParts::Phone(table) => Some(table.iter().filter(|(_, _, part)| {
                    matches!(part, layer_ui_kit::components::header::phone::PhonePart::Slider(_) | layer_ui_kit::components::header::phone::PhonePart::SliderTrack(_))
                }).count()),
                _ => None,
            }).sum()
        };

        for viewport in [[390.0_f32, 844.0_f32], [800.0_f32, 360.0_f32]] {
            let mut session = test_session_with_preset(
                Platform::Android,
                [viewport[0] as u32 * 2, viewport[1] as u32 * 2],
                WorkspacePreset::Painter,
            );
            let _ = session.dispatch(UiAction::SetBrushStrength { value: 0.5 });
            let base = apply_host_measurements(&mut session, viewport, 2.0, 1);

            for dark in [false, true] {
                for reduced in [false, true] {
                    let (mut host, tap_at) = tapped_open(&cold_glass(&base), viewport, dark, reduced);
                    for ms in [60u64, 400, 600] {
                        let built = host.build_scene(viewport, 2.0, Some(dark), tap_at + ms * 1_000_000);
                        assert!(glass_rails(&built).is_empty(), "vp={viewport:?} dark={dark} reduced={reduced} {ms}ms: no rails before glass ready");
                        assert_eq!(slider_hits(&host), 0);
                        assert!(!has_slider_a11y(&mut host));
                    }
                    prepare_glass(&mut host, true, tap_at + 700_000_000);
                    let still_frame = host.build_scene(viewport, 2.0, Some(dark), tap_at + 860_000_000);
                    assert!(still_frame.hides_live_canvas && still_frame.glass_still.is_some());
                    assert!(glass_rails(&still_frame).is_empty(), "vp={viewport:?} dark={dark} reduced={reduced}: rails must stay withheld on opening still");
                    assert_eq!(slider_hits(&host), 0);
                    assert!(!has_slider_a11y(&mut host));

                    assert!(ready_canvas(&mut host, tap_at + 870_000_000));
                    let mut ready_frame = None;
                    for step in 1..200u64 {
                        let t = tap_at + 870_000_000 + step * 10_000_000;
                        let built = host.build_scene(viewport, 2.0, Some(dark), t);
                        let sw = switch_sample(&host, t);
                        if sw.active && (reduced || sw.has_layout_motion() || sw.hero_opacity > 0.05) {
                            assert!(glass_rails(&built).is_empty(), "vp={viewport:?} dark={dark} reduced={reduced} t={t}: rails must stay withheld while handoff cover dissolves");
                            assert_eq!(slider_hits(&host), 0);
                        } else {
                            if reduced {
                                assert!(!sw.active);
                            } else {
                                assert!(sw.active && !sw.has_layout_motion() && sw.hero_opacity <= 0.05);
                            }
                            ready_frame = Some((t, built));
                            break;
                        }
                    }
                    let (ready_t, first_ready) = ready_frame.expect("handoff cover uncovers rails");
                    assert!(first_ready.glass_still.is_none() && !first_ready.hides_live_canvas);
                    let first_rails = glass_rails(&first_ready);
                    assert_eq!(first_rails.len(), 2, "vp={viewport:?} dark={dark} reduced={reduced}: first ready frame mounts both rails");
                    assert!(slider_hits(&host) > 0 && has_slider_a11y(&mut host));
                    if reduced {
                        assert_eq!(first_rails, vec![1.0, 1.0], "reduced motion draws rails at 1.0 on first ready frame");
                    } else {
                        assert_eq!(first_rails, vec![0.0, 0.0], "first ready frame starts rail fade at 0.0");
                        assert!(first_ready.animating);
                        let mid = host.build_scene(viewport, 2.0, Some(dark), ready_t + fade_ns / 2);
                        let mid_rails = glass_rails(&mid);
                        let expected_mid = layer_ui_kit::CAPY_METRICS.motion.menu().enter.curve.sample(0.5);
                        assert_eq!(mid_rails.len(), 2);
                        assert!((mid_rails[0] - expected_mid).abs() < 1e-3 && (mid_rails[1] - expected_mid).abs() < 1e-3, "mid fade {mid_rails:?} != {expected_mid}");
                        let end = host.build_scene(viewport, 2.0, Some(dark), ready_t + fade_ns);
                        assert_eq!(glass_rails(&end), vec![1.0, 1.0], "fade reaches 1.0 at menu/drawer duration end");
                    }
                }
            }

            for (transparency, high_contrast) in [
                (layer_ui::Transparency::Off, false),
                (layer_ui::Transparency::Medium, true),
            ] {
                let mut mode_snap = (*base).clone();
                {
                    let s = Arc::make_mut(&mut mode_snap.settings);
                    s.settings.transparency = transparency;
                    s.high_contrast = high_contrast;
                    s.palette = s.settings.palette(s.theme, s.platform, None);
                }
                let snap = cold_glass(&mode_snap);
                let (mut host, tap_at) = tapped_open(&snap, viewport, false, false);
                assert!(host.build_scene(viewport, 2.0, Some(false), tap_at + 400_000_000).glass_still.is_none(), "opaque panels need no picture to blur");
                assert_eq!(slider_hits(&host), 0);
                assert!(ready_canvas(&mut host, tap_at + 450_000_000));
                prepare_glass(&mut host, true, tap_at + 450_000_000);
                let mut ready_t = None;
                for step in 1..200u64 {
                    let t = tap_at + 450_000_000 + step * 10_000_000;
                    let _ = host.build_scene(viewport, 2.0, Some(false), t);
                    if !switch_sample(&host, t).active {
                        ready_t = Some(t);
                        break;
                    }
                }
                let ready_t = ready_t.expect("solid cover settles");
                let solid_thumbs = |built: &crate::BuiltScene| -> Vec<f32> {
                    built.scene.display_list.commands.iter()
                        .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { shape: ctk_scene::ShapeKind::Superellipse, .. }))
                        .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                        .collect()
                };
                let start = host.build_scene(viewport, 2.0, Some(false), ready_t);
                assert!(glass_rails(&start).is_empty());
                assert!(solid_thumbs(&start).iter().all(|&a| a == 0.0) && solid_thumbs(&start).len() >= 2);
                let done = host.build_scene(viewport, 2.0, Some(false), ready_t + fade_ns);
                assert!(solid_thumbs(&done).iter().all(|&a| a == 1.0) && solid_thumbs(&done).len() >= 2);
            }
        }
    }

    #[test]
    fn opening_phone_rails_uncover_once_revealing_preview_reaches_five_percent() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [390.0_f32, 844.0_f32];
        let fade_ns = layer_ui_kit::CAPY_METRICS.motion.menu().enter.duration.as_nanos() as u64;
        let reveal_key = ctk::hash_key("phone-sliders-reveal");
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        let _ = session.dispatch(UiAction::SetBrushStrength { value: 0.5 });
        let base = apply_host_measurements(&mut session, viewport, 2.0, 1);

        let glass_rails = |built: &crate::BuiltScene| -> Vec<f32> {
            built.scene.display_list.commands.iter()
                .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassRail { .. }))
                .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                .collect()
        };
        let reveal_started = |built: &crate::BuiltScene| -> Option<u64> {
            built.motion.declared_opacities().iter()
                .find(|decl| decl.key == reveal_key)
                .map(|decl| decl.started_ns)
        };
        let slider_hits = |host: &WorkspaceHost| -> usize {
            host.latest_layout().parts.0.values().filter_map(|p| match &**p {
                crate::targets::MountedParts::Phone(table) => Some(table.iter().filter(|(_, _, part)| {
                    matches!(part, layer_ui_kit::components::header::phone::PhonePart::Slider(_) | layer_ui_kit::components::header::phone::PhonePart::SliderTrack(_))
                }).count()),
                _ => None,
            }).sum()
        };
        let solid_thumbs = |built: &crate::BuiltScene| -> Vec<f32> {
            built.scene.display_list.commands.iter()
                .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { shape: ctk_scene::ShapeKind::Superellipse, .. }))
                .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                .collect()
        };

        for dark in [false, true] {
            let (mut host, tap_at) = tapped_open(&base, viewport, dark, false);
            prepare_glass(&mut host, true, tap_at + 700_000_000);
            let still_frame = host.build_scene(viewport, 2.0, Some(dark), tap_at + 860_000_000);
            assert!(still_frame.hides_live_canvas && glass_rails(&still_frame).is_empty());
            assert!(ready_canvas(&mut host, tap_at + 870_000_000));

            let mut saw_above_threshold = false;
            let mut fade_start_t = None;
            let mut prev_opacity = -1.0_f32;
            let mut saw_settled = false;
            for step in 1..200u64 {
                let t = tap_at + 870_000_000 + step * 5_000_000;
                let built = host.build_scene(viewport, 2.0, Some(dark), t);
                let sw = switch_sample(&host, t);
                if sw.active && !sw.has_layout_motion() && sw.hero_opacity > 0.05 {
                    saw_above_threshold = true;
                    assert!(glass_rails(&built).is_empty(), "dark={dark} hero_opacity={}: rails must stay covered above 5%", sw.hero_opacity);
                    assert_eq!(slider_hits(&host), 0);
                } else if sw.active && !sw.has_layout_motion() && sw.hero_opacity <= 0.05 {
                    let rails = glass_rails(&built);
                    assert_eq!(rails.len(), 2, "dark={dark} hero_opacity={}: rails must uncover at <= 5% during Revealing", sw.hero_opacity);
                    assert!(slider_hits(&host) > 0);
                    match fade_start_t {
                        None => {
                            fade_start_t = Some(t);
                            assert_eq!(rails, vec![0.0, 0.0], "dark={dark}: first uncovered frame starts fade at 0.0");
                            assert_eq!(reveal_started(&built), Some(t));
                            assert!(built.animating);
                            prev_opacity = 0.0;
                        }
                        Some(start) => {
                            if let Some(origin) = reveal_started(&built) {
                                assert_eq!(origin, start, "dark={dark}: rail fade must not restart during Revealing");
                            }
                            assert!(rails[0] >= prev_opacity - 1e-4 && (rails[0] - rails[1]).abs() < 1e-4);
                            prev_opacity = rails[0];
                        }
                    }
                } else if !sw.active {
                    let start = fade_start_t.expect("rails must uncover before Revealing ends");
                    if let Some(origin) = reveal_started(&built) {
                        assert_eq!(origin, start, "dark={dark}: rail fade must not restart when Revealing ends");
                    }
                    let done = host.build_scene(viewport, 2.0, Some(dark), t.max(start + fade_ns));
                    assert_eq!(glass_rails(&done), vec![1.0, 1.0]);
                    saw_settled = true;
                    break;
                }
            }
            assert!(saw_above_threshold && fade_start_t.is_some() && saw_settled, "dark={dark}: full Revealing timeline covered");
        }

        let (mut reduced_host, tap_at) = tapped_open(&base, viewport, false, true);
        prepare_glass(&mut reduced_host, true, tap_at + 700_000_000);
        let _ = reduced_host.build_scene(viewport, 2.0, Some(false), tap_at + 860_000_000);
        assert!(ready_canvas(&mut reduced_host, tap_at + 870_000_000));
        let mut saw_reduced_low = false;
        let mut reduced_settled = None;
        for step in 1..200u64 {
            let t = tap_at + 870_000_000 + step * 5_000_000;
            let built = reduced_host.build_scene(viewport, 2.0, Some(false), t);
            let sw = switch_sample(&reduced_host, t);
            if sw.active {
                if !sw.has_layout_motion() && sw.hero_opacity <= 0.05 {
                    saw_reduced_low = true;
                }
                assert!(glass_rails(&built).is_empty(), "reduced motion must stay covered while Revealing at opacity {}", sw.hero_opacity);
                assert_eq!(slider_hits(&reduced_host), 0);
            } else {
                reduced_settled = Some(built);
                break;
            }
        }
        assert!(saw_reduced_low, "reduced motion sampled hero_opacity <= 0.05 during Revealing");
        assert_eq!(glass_rails(&reduced_settled.expect("reduced motion settles")), vec![1.0, 1.0]);

        let mut zen_snap = (*base).clone();
        Arc::make_mut(&mut zen_snap.layout).workspace.zen_mode = true;
        let zen_base = Arc::new(zen_snap);
        let (mut zen_host, tap_at) = tapped_open(&zen_base, viewport, false, false);
        prepare_glass(&mut zen_host, true, tap_at + 700_000_000);
        let _ = zen_host.build_scene(viewport, 2.0, Some(false), tap_at + 860_000_000);
        assert!(ready_canvas(&mut zen_host, tap_at + 870_000_000));
        let mut saw_zen_low = false;
        let mut zen_settled_t = None;
        for step in 1..200u64 {
            let t = tap_at + 870_000_000 + step * 5_000_000;
            let built = zen_host.build_scene(viewport, 2.0, Some(false), t);
            let sw = switch_sample(&zen_host, t);
            if sw.active && !sw.has_layout_motion() && sw.hero_opacity <= 0.05 {
                saw_zen_low = true;
            }
            assert!(glass_rails(&built).iter().all(|&a| a == 0.0), "Zen mode must keep rail opacity 0");
            assert!(reveal_started(&built).is_none(), "Zen mode must not emit rail reveal animation");
            if !sw.active {
                zen_settled_t = Some(t);
                break;
            }
        }
        assert!(saw_zen_low, "Zen mode sampled hero_opacity <= 0.05 during Revealing");
        let zen_done = zen_host.build_scene(viewport, 2.0, Some(false), zen_settled_t.expect("Zen settles") + fade_ns);
        assert!(glass_rails(&zen_done).iter().all(|&a| a == 0.0));
        assert!(reveal_started(&zen_done).is_none());

        let mut off_snap = (*base).clone();
        {
            let s = Arc::make_mut(&mut off_snap.settings);
            s.settings.transparency = layer_ui::Transparency::Off;
            s.palette = s.settings.palette(s.theme, s.platform, None);
        }
        let off_base = Arc::new(off_snap);
        let (mut off_host, tap_at) = tapped_open(&off_base, viewport, false, false);
        prepare_glass(&mut off_host, true, tap_at + 700_000_000);
        let _ = off_host.build_scene(viewport, 2.0, Some(false), tap_at + 860_000_000);
        assert!(ready_canvas(&mut off_host, tap_at + 870_000_000));
        let mut saw_off_low = false;
        let mut off_settled = None;
        for step in 1..200u64 {
            let t = tap_at + 870_000_000 + step * 5_000_000;
            let built = off_host.build_scene(viewport, 2.0, Some(false), t);
            let sw = switch_sample(&off_host, t);
            if sw.active {
                if !sw.has_layout_motion() && sw.hero_opacity <= 0.05 {
                    saw_off_low = true;
                }
                assert!(glass_rails(&built).is_empty());
                assert_eq!(slider_hits(&off_host), 0, "Transparency Off must stay covered while Revealing at opacity {}", sw.hero_opacity);
            } else {
                off_settled = Some((t, built));
                break;
            }
        }
        assert!(saw_off_low, "Transparency Off sampled hero_opacity <= 0.05 during Revealing");
        let (off_t, off_first) = off_settled.expect("Transparency Off settles");
        assert!(glass_rails(&off_first).is_empty());
        assert!(solid_thumbs(&off_first).iter().all(|&a| a == 0.0) && solid_thumbs(&off_first).len() >= 2);
        let off_done = off_host.build_scene(viewport, 2.0, Some(false), off_t + fade_ns);
        assert!(solid_thumbs(&off_done).iter().all(|&a| a == 1.0) && solid_thumbs(&off_done).len() >= 2);
    }

    #[test]
    fn cold_launch_phone_rails_withhold_under_launch_cover_then_fade_in() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [390.0_f32, 844.0_f32];
        let fade_ns = layer_ui_kit::CAPY_METRICS.motion.menu().enter.duration.as_nanos() as u64;
        let reveal_ns = layer_ui::LAUNCH_REVEAL_MS * 1_000_000;
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 2.0, 1);
        let glass_rails = |built: &crate::BuiltScene| -> Vec<f32> {
            built.scene.display_list.commands.iter()
                .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassRail { .. }))
                .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                .collect()
        };

        for reduced in [false, true] {
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            host.set_reduced_motion(reduced);
            let mut snap = (*base).clone();
            snap.gallery = Arc::new(GalleryView {
                screen: ScreenMode::Canvas,
                active_drawing: Some(sample_ref("Alpha")),
                ..GalleryView::default()
            });
            snap.launch = layer_ui::LaunchView { visible: true, finished: false, revealing: false, frame: None, progress: 0.4 };
            snap.glass_prepared = false;
            host.update_snapshot(Arc::new(snap.clone()), 10_000_000);
            let covered = host.build_scene(viewport, 2.0, Some(true), 20_000_000);
            assert!(glass_rails(&covered).is_empty(), "reduced={reduced}: rails withheld while launch cover is opaque");

            snap.launch = layer_ui::LaunchView { visible: false, finished: true, revealing: true, frame: None, progress: 1.0 };
            host.update_snapshot(Arc::new(snap.clone()), 100_000_000);
            if !reduced {
                let revealing = host.build_scene(viewport, 2.0, Some(true), 100_000_000 + reveal_ns / 2);
                assert!(glass_rails(&revealing).is_empty(), "rails withheld while launch cover fades out");
            }
            let cover_gone_t = 100_000_000 + reveal_ns + 10_000_000;
            let waiting_glass = host.build_scene(viewport, 2.0, Some(true), cover_gone_t);
            assert!(glass_rails(&waiting_glass).is_empty(), "reduced={reduced}: rails still wait while glass pipelines compile");

            let ready_t = cover_gone_t + 50_000_000;
            assert!(prepare_glass(&mut host, true, ready_t), "GlassReady(true) must trigger rebuild while rails are withheld");
            let first = host.build_scene(viewport, 2.0, Some(true), ready_t);
            if reduced {
                assert_eq!(glass_rails(&first), vec![1.0, 1.0]);
            } else {
                assert_eq!(glass_rails(&first), vec![0.0, 0.0]);
                let mid = host.build_scene(viewport, 2.0, Some(true), ready_t + fade_ns / 2);
                assert!(glass_rails(&mid).iter().all(|&a| a > 0.1 && a < 0.99));
                let end = host.build_scene(viewport, 2.0, Some(true), ready_t + fade_ns);
                assert_eq!(glass_rails(&end), vec![1.0, 1.0]);
            }
        }

        let mut solid_host = WorkspaceHost::with_platform(Platform::Android);
        let mut solid_snap = (*base).clone();
        {
            let s = Arc::make_mut(&mut solid_snap.settings);
            s.settings.transparency = layer_ui::Transparency::Off;
            s.palette = s.settings.palette(s.theme, s.platform, None);
        }
        solid_snap.gallery = Arc::new(GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            ..GalleryView::default()
        });
        solid_snap.launch = layer_ui::LaunchView { visible: true, finished: false, revealing: false, frame: None, progress: 0.4 };
        solid_snap.glass_prepared = false;
        solid_host.update_snapshot(Arc::new(solid_snap.clone()), 10_000_000);
        let _ = solid_host.build_scene(viewport, 2.0, Some(true), 20_000_000);
        solid_snap.launch = layer_ui::LaunchView::SETTLED;
        solid_host.update_snapshot(Arc::new(solid_snap), 100_000_000);
        let solid_first = solid_host.build_scene(viewport, 2.0, Some(true), 120_000_000);
        let solid_thumbs = |built: &crate::BuiltScene| -> Vec<f32> {
            built.scene.display_list.commands.iter()
                .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { shape: ctk_scene::ShapeKind::Superellipse, .. }))
                .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                .collect()
        };
        assert!(solid_thumbs(&solid_first).iter().all(|&a| a == 0.0) && solid_thumbs(&solid_first).len() >= 2);
        let solid_end = solid_host.build_scene(viewport, 2.0, Some(true), 120_000_000 + fade_ns);
        assert!(solid_thumbs(&solid_end).iter().all(|&a| a == 1.0) && solid_thumbs(&solid_end).len() >= 2);

        let mut no_cover_host = WorkspaceHost::with_platform(Platform::Android);
        let mut no_cover_snap = (*base).clone();
        no_cover_snap.gallery = Arc::new(GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            ..GalleryView::default()
        });
        no_cover_snap.launch = layer_ui::LaunchView::SETTLED;
        no_cover_snap.glass_prepared = false;
        no_cover_host.update_snapshot(Arc::new(no_cover_snap), 10_000_000);
        let waiting = no_cover_host.build_scene(viewport, 2.0, Some(true), 20_000_000);
        assert!(glass_rails(&waiting).is_empty(), "cold launch without cover still withholds until glass is ready");
        assert!(prepare_glass(&mut no_cover_host, true, 60_000_000));
        let fade_start = no_cover_host.build_scene(viewport, 2.0, Some(true), 60_000_000);
        assert_eq!(glass_rails(&fade_start), vec![0.0, 0.0]);
        let fade_end = no_cover_host.build_scene(viewport, 2.0, Some(true), 60_000_000 + fade_ns);
        assert_eq!(glass_rails(&fade_end), vec![1.0, 1.0]);
    }

    #[test]
    fn gallery_presents_and_activates_workspace_status_actions_on_desktop_and_phone() {
        use crate::tests::OutcomeActions;
        layer_ui_kit::CapyTheme::install_ui_font();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        for (platform, viewport, scale) in [(Platform::Gtk, [1200.0_f32, 800.0_f32], 1.0), (Platform::Android, [390.0, 844.0], 2.0)] {
            let mut session = test_session_with_preset(platform, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Painter);
            let base = apply_host_measurements(&mut session, viewport, scale, 1);
            let mut host = WorkspaceHost::with_platform(platform);
            let mut snap = (*base).clone();
            snap.launch = layer_ui::LaunchView::SETTLED;
            snap.gallery = Arc::new(GalleryView { screen: ScreenMode::Gallery, ..GalleryView::default() });
            let recover_btn = layer_ui::ManagerButton::new(&loc, layer_ui::ManagerAction::RecoverInterrupted, true, true);
            let mut passive_snap = snap.clone();
            passive_snap.workspace_manager = Some(Arc::new(layer_ui::WorkspaceView {
                interrupted: 1,
                status: Some(layer_ui::ManagerStatus {
                    text: format!("1 · {}", recover_btn.label),
                    error: false,
                    actions: vec![recover_btn.clone()],
                }),
                ..Default::default()
            }));
            host.update_snapshot(Arc::new(passive_snap), 5_000_000);
            let _ = host.build_scene(viewport, scale, Some(true), 8_000_000);
            let passive_tree = host.build_accessibility_tree();
            assert!(
                !passive_tree.nodes.iter().any(|(_, node)| node.author_id() == Some("workspace-status") || node.label() == Some(recover_btn.label.as_str())),
                "{platform:?}: passive interrupted recovery offer must not appear on Gallery"
            );
            let retry_btn = layer_ui::ManagerButton::new(&loc, layer_ui::ManagerAction::RetryStorage, true, true);
            snap.workspace_manager = Some(Arc::new(layer_ui::WorkspaceView {
                error: Some("Storage unavailable".into()),
                status: Some(layer_ui::ManagerStatus {
                    text: "Storage unavailable".into(),
                    error: true,
                    actions: vec![retry_btn.clone()],
                }),
                ..Default::default()
            }));
            host.update_snapshot(Arc::new(snap), 10_000_000);
            let _ = host.build_scene(viewport, scale, Some(true), 20_000_000);
            let tree = host.build_accessibility_tree();
            let (btn_id, _) = tree.nodes.iter()
                .find(|(_, node)| node.label() == Some(retry_btn.label.as_str()))
                .expect("workspace status action button exposed on Gallery");
            let out = host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: *btn_id,
                data: None,
            }, 30_000_000);
            assert!(out.into_ui_actions().any(|a| matches!(
                a,
                layer_ui::UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::Input { input: layer_ui::WorkspaceInput::Retry } }
            )), "{platform:?}: clicking Gallery workspace status dispatches Retry");
        }
    }

    #[test]
    fn launch_reveal_shows_no_flash_across_themes_and_reduced_motion() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [390.0_f32, 844.0_f32];
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 2.0, 1);
        let reveal_ns = layer_ui::LAUNCH_REVEAL_MS * 1_000_000;
        for (dark, transparency, high_contrast, reduced) in [
            (false, layer_ui::Transparency::Medium, false, false),
            (true, layer_ui::Transparency::Medium, false, false),
            (true, layer_ui::Transparency::Off, false, false),
            (true, layer_ui::Transparency::Medium, true, false),
            (false, layer_ui::Transparency::Medium, false, true),
        ] {
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            host.set_reduced_motion(reduced);
            let mut snap = (*base).clone();
            {
                let s = Arc::make_mut(&mut snap.settings);
                s.theme = if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light };
                s.settings.transparency = transparency;
                s.high_contrast = high_contrast;
                s.reduced_motion = reduced;
                s.palette = s.settings.palette(s.theme, s.platform, None);
            }
            snap.gallery = Arc::new(GalleryView {
                screen: ScreenMode::Canvas,
                active_drawing: Some(sample_ref("Alpha")),
                ..GalleryView::default()
            });
            snap.launch = layer_ui::LaunchView { visible: true, finished: false, revealing: false, frame: None, progress: 0.7 };
            snap.glass_prepared = transparency != layer_ui::Transparency::Off && !high_contrast;
            host.update_snapshot(Arc::new(snap.clone()), 10_000_000);
            let covered = host.build_scene(viewport, 2.0, Some(dark), 20_000_000);
            let cover_alpha = |built: &crate::BuiltScene| {
                built.scene.display_list.commands.iter().rev()
                    .find(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, .. } if rect.width >= viewport[0] - 1.0 && rect.height >= viewport[1] - 1.0))
                    .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
            };
            assert_eq!(cover_alpha(&covered), Some(1.0));
            assert!(covered.hides_live_canvas && !covered.blurs_artwork, "opaque launch cover must declare hides_live_canvas");
            snap.launch = layer_ui::LaunchView { visible: false, finished: false, revealing: false, frame: None, progress: 0.7 };
            snap.startup_backdrop = true;
            host.update_snapshot(Arc::new(snap.clone()), 40_000_000);
            let suppressed = host.build_scene(viewport, 2.0, Some(dark), 50_000_000);
            assert!(suppressed.hides_live_canvas && !suppressed.blurs_artwork, "suppressed startup cover with no committed drawing must provide opaque inert fill");
            assert_eq!(cover_alpha(&suppressed), Some(1.0));
            assert!(
                suppressed.scene.hit_regions.0.iter().all(|r| r.rect != ctk_scene::Rect::from_size(viewport)),
                "startup_backdrop fill must remain inert and publish no full-viewport hit"
            );

            snap.startup_backdrop = false;
            host.update_snapshot(Arc::new(snap.clone()), 60_000_000);
            let live_behind_attention = host.build_scene(viewport, 2.0, Some(dark), 70_000_000);
            assert!(!live_behind_attention.hides_live_canvas, "live commit behind attention must remove startup_backdrop fill");
            let expects_blur = transparency != layer_ui::Transparency::Off && !high_contrast;
            assert_eq!(live_behind_attention.blurs_artwork, expects_blur, "removing startup_backdrop restores glass artwork blur");

            let mut gallery_host = WorkspaceHost::with_platform(Platform::Android);
            gallery_host.set_reduced_motion(reduced);
            let mut gallery_snap = snap.clone();
            gallery_snap.gallery = Arc::new(GalleryView { screen: ScreenMode::Gallery, ..GalleryView::default() });
            gallery_snap.startup_backdrop = false;
            gallery_host.update_snapshot(Arc::new(gallery_snap.clone()), 80_000_000);
            let on_gallery_off = gallery_host.build_scene(viewport, 2.0, Some(dark), 85_000_000);
            gallery_snap.startup_backdrop = true;
            gallery_host.update_snapshot(Arc::new(gallery_snap), 90_000_000);
            let on_gallery_on = gallery_host.build_scene(viewport, 2.0, Some(dark), 95_000_000);
            assert_eq!(
                on_gallery_on.scene.display_list.commands.len(),
                on_gallery_off.scene.display_list.commands.len(),
                "startup_backdrop must add no TransitionBackdrop fill over Gallery"
            );

            snap.startup_backdrop = false;
            snap.launch = layer_ui::LaunchView { visible: true, finished: false, revealing: false, frame: None, progress: 0.9 };
            host.update_snapshot(Arc::new(snap.clone()), 95_000_000);
            let _ = host.build_scene(viewport, 2.0, Some(dark), 95_000_000);

            snap.launch = layer_ui::LaunchView { visible: false, finished: true, revealing: true, frame: None, progress: 1.0 };
            host.update_snapshot(Arc::new(snap), 100_000_000);
            let first = host.build_scene(viewport, 2.0, Some(dark), 100_000_000);
            assert!(!first.hides_live_canvas, "fading launch must never declare hides_live_canvas");
            if reduced {
                assert!(!first.animating);
            } else {
                assert!(cover_alpha(&first).is_some_and(|a| a > 0.9));
                let mid = host.build_scene(viewport, 2.0, Some(dark), 100_000_000 + reveal_ns / 2);
                assert!(!mid.hides_live_canvas, "mid-fade launch must not declare hides_live_canvas");
                assert!(cover_alpha(&mid).is_some_and(|a| a > 0.05 && a < 0.95));
                let end = host.build_scene(viewport, 2.0, Some(dark), 100_000_000 + reveal_ns);
                assert!(!end.animating || cover_alpha(&end).is_none_or(|a| a <= 0.01));
            }
        }
    }

    #[test]
    fn settled_phone_rails_keep_behavior_on_rotation_swap_theme_zen_and_reset_via_gallery() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let portrait = [390.0_f32, 844.0_f32];
        let landscape = [844.0_f32, 390.0_f32];
        let fade_ns = layer_ui_kit::CAPY_METRICS.motion.menu().enter.duration.as_nanos() as u64;
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, portrait, 2.0, 1);
        let glass_rails = |built: &crate::BuiltScene| -> Vec<f32> {
            built.scene.display_list.commands.iter()
                .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassRail { .. }))
                .map(|cmd| built.scene.effects.effective_opacity(cmd.effect()))
                .collect()
        };

        let (mut host, tap_at) = tapped_open(&base, portrait, false, false);
        assert!(ready_canvas(&mut host, tap_at + 600_000_000));
        let mut t = tap_at + 600_000_000;
        for _ in 0..200 {
            t += 10_000_000;
            let _ = host.build_scene(portrait, 2.0, Some(false), t);
            if !switch_sample(&host, t).active {
                break;
            }
        }
        t += fade_ns;
        assert_eq!(glass_rails(&host.build_scene(portrait, 2.0, Some(false), t)), vec![1.0, 1.0]);

        t += 20_000_000;
        assert_eq!(glass_rails(&host.build_scene(landscape, 2.0, Some(false), t)), vec![1.0, 1.0], "rotation must not re-withhold or re-fade rails");
        t += 20_000_000;
        assert_eq!(glass_rails(&host.build_scene(portrait, 2.0, Some(true), t)), vec![1.0, 1.0], "theme switch must not re-withhold or re-fade rails");

        let mut swapped = (*gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            can_return_to_canvas: true,
            ..GalleryView::default()
        })).clone();
        Arc::make_mut(&mut swapped.layout).phone.swapped = true;
        t += 20_000_000;
        host.update_snapshot(Arc::new(swapped.clone()), t);
        assert_eq!(glass_rails(&host.build_scene(portrait, 2.0, Some(true), t)), vec![1.0, 1.0], "swap sides must not re-withhold or re-fade rails");

        let mut zen = swapped.clone();
        Arc::make_mut(&mut zen.layout).workspace.zen_mode = true;
        t += 20_000_000;
        host.update_snapshot(Arc::new(zen), t);
        let _ = host.build_scene(portrait, 2.0, Some(true), t + crate::host::ZEN_FADE_DURATION_NS);
        t += crate::host::ZEN_FADE_DURATION_NS + 20_000_000;
        host.update_snapshot(Arc::new(swapped.clone()), t);
        let after_zen = host.build_scene(portrait, 2.0, Some(true), t + crate::host::ZEN_FADE_DURATION_NS);
        assert_eq!(glass_rails(&after_zen), vec![1.0, 1.0], "Zen exit keeps normal Zen fade");

        let to_gallery = gallery_snapshot(&swapped, GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false)],
            ..GalleryView::default()
        });
        t += crate::host::ZEN_FADE_DURATION_NS + 50_000_000;
        host.update_snapshot(to_gallery, t);
        for _ in 0..80 {
            t += 16_000_000;
            let _ = host.build_scene(portrait, 2.0, Some(true), t);
            if host.is_gallery_settled() {
                break;
            }
        }
        assert!(host.is_gallery_settled());
        let open_t = t + 20_000_000;
        host.update_snapshot(gallery_snapshot(&swapped, GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            can_return_to_canvas: true,
            ..GalleryView::default()
        }), open_t);
        assert!(glass_rails(&host.build_scene(portrait, 2.0, Some(true), open_t + 50_000_000)).is_empty(), "reopening from gallery resets rail readiness");
        assert!(ready_canvas(&mut host, open_t + 600_000_000));
        let mut t2 = open_t + 600_000_000;
        let mut first = None;
        for _ in 0..200 {
            t2 += 10_000_000;
            let built = host.build_scene(portrait, 2.0, Some(true), t2);
            if !glass_rails(&built).is_empty() {
                first = Some(built);
                break;
            }
        }
        assert_eq!(glass_rails(&first.expect("second open settles")), vec![0.0, 0.0], "second open fades in from 0.0 again");
        assert_eq!(glass_rails(&host.build_scene(portrait, 2.0, Some(true), t2 + fade_ns)), vec![1.0, 1.0]);
    }

    #[test]
    fn pressing_while_the_preview_dissolves_paints_on_the_canvas() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        for reduced in [false, true] {
            let (mut host, tap_at) = tapped_open(&base, viewport, true, reduced);
            let ready_t = tap_at + 850_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(true), ready_t);
            assert!(ready_canvas(&mut host, ready_t));
            let dissolve_t = (1..60u64).map(|step| ready_t + step * 16_000_000).find(|&t| {
                let _ = host.build_scene(viewport, 1.0, Some(true), t);
                let s = switch_sample(&host, t);
                s.active && !s.has_layout_motion() && s.hero_opacity < 0.9
            }).expect("the preview dissolves into the canvas");
            assert!(!host.is_gallery_visible() && host.screen_switch().is_animating());
            let down = host.dispatch_pointer(ctk::PointerEvent::pen(1, ctk::PointerPhase::Down, [viewport[0] * 0.5, viewport[1] * 0.5], viewport, dissolve_t + 2_000_000));
            assert!(!down.consumed, "reduced={reduced}");
            let mut snap = (**host.snapshot().unwrap()).clone();
            Arc::make_mut(&mut snap.gallery).flight.as_mut().unwrap().interrupted = true;
            assert!(host.update_snapshot(Arc::new(snap), dissolve_t + 4_000_000).needs_rebuild);
            let after = host.build_scene(viewport, 1.0, Some(true), dissolve_t + 4_000_000);
            assert!(!after.hides_live_canvas && !host.screen_switch().is_animating(), "reduced={reduced}: interrupted dissolve clears the preview immediately");
        }
    }

    #[test]
    fn unready_open_retains_preview_across_brushes_drawer_resize_and_rejected_back_scrub() {
        use crate::tests::OutcomeActions;
        layer_ui_kit::CapyTheme::install_ui_font();
        let (viewport, alpha, alpha_thumb) = (PHONE, sample_ref("Alpha"), 91_234u64);
        let gallery = GalleryView { screen: ScreenMode::Gallery, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        let phone_host = |dark: bool, modified: bool| {
            let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
            let mut base = (*apply_host_measurements(&mut session, viewport, 2.0, 1)).clone();
            Arc::make_mut(&mut base.document).document_file.modified = modified;
            let base = Arc::new(base);
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            host.set_gallery_thumb(crate::gallery_thumb_key(&alpha), sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
            host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
            let _ = host.build_scene(viewport, 2.0, Some(dark), 100_000_000);
            (session, base, host)
        };
        for dark in [false, true] {
            let (mut session, base, mut host) = phone_host(dark, false);
            let tile = gallery_part_rect(&host, item_part(&host, 0));
            let tap_at = 2_000_000_000u64;
            let _ = host.pointer_click(rect_center(tile), viewport, tap_at);
            let open_view = GalleryView {
                screen: ScreenMode::Canvas, active_drawing: Some(alpha.clone()), active_canvas_size: Some([1920, 1080]),
                active_paper_color: Some([1.0, 1.0, 1.0, 1.0]), can_return_to_canvas: true, ..gallery.clone()
            };
            owner_answers(&mut host, &base, open_view.clone(), tap_at + 40_000_000);
            let hold_t = tap_at + 900_000_000;
            let held = host.build_scene(viewport, 2.0, Some(dark), hold_t);
            assert!(held.hides_live_canvas && held.glass_still.is_some());
            assert!(!host.has_active_transitions() && host.screen_switch().is_animating(), "dark={dark}: stationary held preview must stop ticking without retiring flight");

            assert!(!host.handle_back_gesture(crate::BackGesture::Started, hold_t + 4_000_000).consumed, "dark={dark}: scrub before reveal must be rejected");
            assert!(!host.handle_back_gesture(crate::BackGesture::Progress(0.4), hold_t + 8_000_000).consumed);
            assert!(!host.handle_back_gesture(crate::BackGesture::Cancelled, hold_t + 12_000_000).consumed);
            assert!(host.build_scene(viewport, 2.0, Some(dark), hold_t + 14_000_000).hides_live_canvas);

            let brushes_id = host.snapshot().unwrap().phone_bar.as_ref().unwrap().tiles.iter()
                .find(|t| t.kind == layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush }))
                .expect("phone DrawingBrush tile").id;
            let layout = host.latest_layout();
            let brushes_btn = layout.hits.iter().find_map(|(r, hit)| (layout.parts.phone(*hit) == Some(layer_ui_kit::components::header::phone::PhonePart::Tile(brushes_id))).then_some(*r)).expect("tile rect");
            let click_out = host.pointer_click(rect_center(brushes_btn), viewport, hold_t + 16_000_000);
            assert!(click_out.consumed);
            for action in click_out.ui_actions().cloned().collect::<Vec<_>>() { let _ = session.dispatch(action); }
            let drawer_base = apply_host_measurements(&mut session, viewport, 2.0, 2);
            assert_eq!(drawer_base.customization.drawer.as_ref().and_then(|d| d.picker), Some(layer_ui::DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing }));
            owner_answers(&mut host, &drawer_base, open_view, hold_t + 20_000_000);
            let after_drawer = host.build_scene([viewport[0] + 20.0, viewport[1]], 2.0, Some(dark), hold_t + 32_000_000);
            assert!(host.target_rect(crate::TargetQuery::Drawer).is_some());
            assert!(after_drawer.hides_live_canvas && after_drawer.glass_still.is_some(), "dark={dark}: Brushes drawer and resize must retain preview and glass still");
        }
        for immediate in [false, true] {
            let (_, base, mut host) = phone_host(true, true);
            let k = test_drawing_key(&alpha);
            let first_open = GalleryFlight {
                canvas_size: Some([1920, 1080]), paper_color: Some([0.96, 0.92, 0.84, 1.0]), instance: Some(1),
                ..GalleryFlight::new(next_test_serial(), None, GalleryFlightDirection::Open, GalleryFlightTarget::FirstSlot(k), GalleryFlightPhase::Adopted)
            };
            owner_answers(&mut host, &base, GalleryView {
                screen: ScreenMode::Canvas, active_drawing: Some(alpha.clone()), active_canvas_size: Some([1920, 1080]),
                active_paper_color: Some([0.96, 0.92, 0.84, 1.0]), can_return_to_canvas: true, flight: Some(first_open), ..gallery.clone()
            }, 200_000_000);
            let hold_t = 1_100_000_000u64;
            assert!(host.build_scene(viewport, 2.0, Some(true), hold_t).hides_live_canvas);
            assert!(host.handle_back_gesture(if immediate { crate::BackGesture::CommittedImmediate } else { crate::BackGesture::Committed }, hold_t + 16_000_000).consumed);
            let close_flight = GalleryFlight {
                capture_pending: true, canvas_size: Some([1920, 1080]), paper_color: Some([0.96, 0.92, 0.84, 1.0]),
                ..GalleryFlight::new(next_test_serial(), Some(host.peek_action_seq()), GalleryFlightDirection::Close, GalleryFlightTarget::Card(k), GalleryFlightPhase::Adopted)
            };
            owner_answers(&mut host, &base, GalleryView { screen: ScreenMode::Gallery, flight: Some(close_flight), ..gallery.clone() }, hold_t + 32_000_000);
            let rev = host.build_scene(viewport, 2.0, Some(true), hold_t + 48_000_000);
            assert!(rev.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == alpha_thumb)),
                "immediate={immediate}: FirstSlot -> Card dirty preview Back must preserve preview and reverse immediately");
            let mut t = hold_t + 48_000_000;
            for _ in 0..80 { t += 16_000_000; let _ = host.build_scene(viewport, 2.0, Some(true), t); if host.is_gallery_settled() { break; } }
            assert!(host.is_gallery_settled(), "immediate={immediate}: FirstSlot -> Card reversal settles without capture");
        }
    }

    #[test]
    fn mid_reversal_whole_capture_never_replaces_reversing_preview() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let (viewport, alpha) = (PHONE, sample_ref("Alpha"));
        let open_picture = crate::textures::TextureNamespace::TransitionHero.texture(3);
        let late_capture = crate::textures::TextureNamespace::TransitionHero.texture(4);
        let gallery = GalleryView { screen: ScreenMode::Gallery, items: vec![sample_drawing("Alpha", false, false)], ..GalleryView::default() };
        let mut session = test_session_with_preset(Platform::Android, [780, 1688], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 2.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
        let _ = host.build_scene(viewport, 2.0, Some(true), 100_000_000);

        let k = test_drawing_key(&alpha);
        let open_flight = GalleryFlight {
            whole: Some(open_picture),
            canvas_size: Some([1920, 1080]),
            instance: Some(1),
            ..GalleryFlight::new(next_test_serial(), None, GalleryFlightDirection::Open, GalleryFlightTarget::Card(k), GalleryFlightPhase::Adopted)
        };
        owner_answers(&mut host, &base, GalleryView {
            screen: ScreenMode::Canvas, active_drawing: Some(alpha.clone()), active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true, flight: Some(open_flight), ..gallery.clone()
        }, 200_000_000);
        let hold_t = 1_100_000_000u64;
        assert!(host.build_scene(viewport, 2.0, Some(true), hold_t).hides_live_canvas);

        let close_serial = next_test_serial();
        let mut close_flight = GalleryFlight {
            capture_pending: true, canvas_size: Some([1920, 1080]),
            ..GalleryFlight::new(close_serial, None, GalleryFlightDirection::Close, GalleryFlightTarget::Card(k), GalleryFlightPhase::Adopted)
        };
        owner_answers(&mut host, &base, GalleryView { screen: ScreenMode::Gallery, flight: Some(close_flight.clone()), ..gallery.clone() }, hold_t + 16_000_000);
        let rev0 = host.build_scene(viewport, 2.0, Some(true), hold_t + 32_000_000);
        assert!(!host.is_gallery_settled());
        assert!(rev0.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == open_picture)));

        close_flight.capture_pending = false;
        close_flight.whole = Some(late_capture);
        owner_answers(&mut host, &base, GalleryView { screen: ScreenMode::Gallery, flight: Some(close_flight), ..gallery }, hold_t + 48_000_000);
        let rev_mid = host.build_scene(viewport, 2.0, Some(true), hold_t + 64_000_000);
        assert!(!host.is_gallery_settled(), "must still be mid-reversal when capture arrives");
        assert!(
            !rev_mid.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == late_capture)),
            "late whole capture arriving during reversal must never replace reversing preview"
        );
        assert!(
            rev_mid.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == open_picture)),
            "reversing preview must remain on screen after mid-reversal capture"
        );
    }

    #[test]
    fn a_continued_close_keeps_its_picture_until_the_captured_one_arrives() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let fit_base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut zoomed_base = (*fit_base).clone();
        let mut zoomed_cam = (*zoomed_base.camera).clone();
        zoomed_cam.viewport = [1440, 900];
        zoomed_cam.zoom = 4.0;
        zoomed_cam.translation = [720.0 - 4.0 * 960.0, 450.0 - 4.0 * 540.0];
        zoomed_base.camera = Arc::new(zoomed_cam);
        let zoomed_base = Arc::new(zoomed_base);

        let alpha = sample_ref("Alpha");
        let k = test_drawing_key(&alpha);
        let opened_tex = crate::textures::TextureNamespace::TransitionHero.texture(5);
        let whole_tex = crate::textures::TextureNamespace::TransitionHero.texture(7);
        let mut drawing = sample_drawing("Alpha", true, false);
        if let GalleryItem::Drawing(ref mut d) = drawing { d.canvas_size = Some([1920, 1080]); }
        let gallery = GalleryView { screen: ScreenMode::Gallery, items: vec![drawing], ..GalleryView::default() };

        for arrives_with_the_close in [false, true] {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&zoomed_base, gallery.clone()), 0);
            let _ = host.build_scene(viewport, 1.0, Some(true), 100_000_000);

            let open_flight = GalleryFlight {
                whole: Some(opened_tex),
                canvas_size: Some([1920, 1080]),
                instance: Some(1),
                ready: true,
                ..GalleryFlight::new(next_test_serial(), None, GalleryFlightDirection::Open, GalleryFlightTarget::Card(k), GalleryFlightPhase::Adopted)
            };
            owner_answers(&mut host, &zoomed_base, GalleryView {
                screen: ScreenMode::Canvas, active_drawing: Some(alpha.clone()), active_canvas_size: Some([1920, 1080]),
                can_return_to_canvas: true, flight: Some(open_flight), ..gallery.clone()
            }, 200_000_000);
            let t_rev = 1_100_000_000u64;
            let revealing = host.build_scene(viewport, 1.0, Some(true), t_rev);
            assert!(!revealing.hides_live_canvas && host.screen_switch().is_animating(), "must be in Revealing");

            let seq = host.peek_action_seq();
            let back_t = t_rev + 16_000_000;
            assert!(host.handle_back_gesture(crate::BackGesture::Committed, back_t).consumed);
            let before = host.build_scene(viewport, 1.0, Some(true), back_t);
            let before_rect = switch_sample(&host, back_t).hero_rect.expect("pending close hero rect");
            assert!(before.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == opened_tex)));

            let mut adopted_close = GalleryFlight {
                whole: arrives_with_the_close.then_some(whole_tex),
                capture_pending: !arrives_with_the_close,
                canvas_size: Some([1920, 1080]),
                ..GalleryFlight::new(next_test_serial(), Some(seq), GalleryFlightDirection::Close, GalleryFlightTarget::Card(k), GalleryFlightPhase::Adopted)
            };
            owner_answers(&mut host, &fit_base, GalleryView {
                screen: ScreenMode::Gallery, flight: Some(adopted_close.clone()), ..gallery.clone()
            }, back_t);
            let shown = if arrives_with_the_close { whole_tex } else { opened_tex };
            let after = host.build_scene(viewport, 1.0, Some(true), back_t);
            let after_rect = switch_sample(&host, back_t).hero_rect.expect("continued close hero rect");
            assert!(
                after.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == shown)),
                "the continued close shows {shown:?} on its first frame"
            );
            assert!(
                (after_rect.x - before_rect.x).abs() < 0.5
                    && (after_rect.y - before_rect.y).abs() < 0.5
                    && (after_rect.width - before_rect.width).abs() < 0.5
                    && (after_rect.height - before_rect.height).abs() < 0.5,
                "continued close changed hero rect from {before_rect:?} to {after_rect:?}"
            );

            (adopted_close.whole, adopted_close.capture_pending) = (Some(whole_tex), false);
            let mid_t = back_t + 32_000_000;
            owner_answers(&mut host, &fit_base, GalleryView {
                screen: ScreenMode::Gallery, flight: Some(adopted_close), ..gallery.clone()
            }, mid_t);
            let mid = host.build_scene(viewport, 1.0, Some(true), mid_t);
            assert!(
                mid.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == whole_tex)),
                "non-reversing continued close must still accept later whole capture"
            );
        }
    }

    #[test]
    fn gallery_touch_press_shrinks_immediately_and_opens_from_the_shrunken_rect() {
        use crate::tests::OutcomeActions;
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            items: (0..12).map(|i| sample_drawing(&format!("Item {i}"), false, false)).collect(),
            ..GalleryView::default()
        };

        let run_open = |reduced: bool, hold_ns: u64| {
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(reduced);
            host.update_snapshot(gallery_snapshot(&base, gallery.clone()), 0);
            let rest = host.build_scene(viewport, 1.0, Some(true), 100_000_000);
            assert!(rest.motion.declared_scales().is_empty());

            let item_rect = gallery_part_rect(&host, item_part(&host, 0));
            let pt = rect_center(item_rect);
            let down_t = 200_000_000u64;
            let down = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, pt, viewport, down_t).with_device_ns(down_t));
            assert!(down.needs_rebuild);

            let pressed = host.build_scene(viewport, 1.0, Some(true), down_t);
            if reduced {
                assert!(pressed.motion.declared_scales().is_empty(), "reduced motion never scales gallery tiles");
            } else {
                assert_eq!(pressed.motion.declared_scales().len(), 1);
                let decl = pressed.motion.declared_scales()[0];
                assert!(decl.target < 1.0 && decl.target >= layer_ui_kit::CapyTheme::dark_default().press().depth);
            }

            let up_t = down_t + hold_ns;
            let up = host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Up, pt, viewport, up_t).with_device_ns(up_t));
            assert!(up.into_ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { .. } })));
            let sample = switch_sample(&host, up_t);
            let opening = host.build_scene(viewport, 1.0, Some(true), up_t + 1_000_000);
            assert!(opening.motion.declared_scales().is_empty(), "hidden hero drops its press scale track");
            sample.hero_rect
        };

        let instant_hero = run_open(false, 0).expect("instant tap opens with hero rect");
        let held_hero = run_open(false, 90_000_000).expect("held tap opens with hero rect");
        assert!(held_hero.width < instant_hero.width - 1.0, "held press opens from shrunken rect: {held_hero:?} vs {instant_hero:?}");
        assert!(((held_hero.x + held_hero.width * 0.5) - (instant_hero.x + instant_hero.width * 0.5)).abs() < 1.0);
        let _ = run_open(true, 90_000_000);
    }

    #[test]
    fn closing_flight_keeps_departing_tool_panel_paired_with_its_control_offers() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let open_base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let edit_brush = UiAction::Invoke { command: CommandId::EditBrush };
        assert!(
            open_base.controls.find_action(layer_ui::ControlSurface::ToolPanel, &edit_brush).is_some(),
            "open Illustrator snapshot must offer EditBrush on ToolPanel"
        );

        let close_change = session.request_document_close().unwrap();
        let mut closing_snap = open_base.publish_session(&mut session, close_change, 2);
        closing_snap.launch = layer_ui::LaunchView::SETTLED;
        closing_snap.gallery = Arc::new(GalleryView {
            screen: ScreenMode::Canvas,
            active_drawing: Some(sample_ref("Alpha")),
            can_return_to_canvas: true,
            items: vec![sample_drawing("Alpha", true, false)],
            ..GalleryView::default()
        });
        assert!(
            closing_snap.controls.find_action(layer_ui::ControlSurface::ToolPanel, &edit_brush).is_none(),
            "closing snapshot with close_ready omits EditBrush from ToolPanel offers"
        );

        let mut gallery_snap = (*gallery_snapshot(&open_base, GalleryView {
            screen: ScreenMode::Gallery,
            active_drawing: None,
            can_return_to_canvas: false,
            items: vec![sample_drawing("Alpha", false, false)],
            ..GalleryView::default()
        })).clone();
        gallery_snap.revision = closing_snap.revision + 1;
        gallery_snap.launch = layer_ui::LaunchView::SETTLED;

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(closing_snap), 100_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 100_000_000);

        host.update_snapshot(Arc::new(gallery_snap), 116_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 132_000_000);
        assert!(switch_sample(&host, 132_000_000).active);

        let mut now_ns = 132_000_000u64;
        for _ in 0..80 {
            now_ns += 16_000_000;
            let _ = host.build_scene(viewport, 1.0, Some(true), now_ns);
            if host.is_gallery_settled() {
                break;
            }
        }
        assert!(host.is_gallery_settled());
        let settled = host.snapshot().expect("settled gallery snapshot");
        assert_eq!(settled.gallery.screen, ScreenMode::Gallery);
        assert!(
            settled.controls.find_action(layer_ui::ControlSurface::ToolPanel, &edit_brush).is_some(),
            "settling the closing flight restores the latest snapshot and its live control offers"
        );
    }

    #[test]
    fn failing_last_close_sheet_during_active_drag_rebases_without_panicking() {
        let viewport = [1200.0_f32, 800.0_f32];
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(901).unwrap(),
            name: "Closing".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let drawing_d = sample_drawing("SavedD", false, false);
        let initial = GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![saving_s, drawing_d.clone()],
            ..GalleryView::default()
        };
        let mut host = gallery_host(viewport, initial);
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);

        let slot1 = gallery_part_rect(&host, item_part(&host, 1));
        let start = rect_center(slot1);
        let left_slot = [(slot1.x - slot1.width * 0.5).max(16.0), start[1]];
        let mut contact = Contact::new(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }, viewport);
        contact.send(&mut host, ctk::PointerPhase::Down, start);
        contact.send(&mut host, ctk::PointerPhase::Move, [start[0] - 20.0, start[1]]);
        contact.send(&mut host, ctk::PointerPhase::Move, left_slot);

        let after_fail = GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![drawing_d],
            ..GalleryView::default()
        };
        host.update_snapshot(gallery_snapshot(&base, after_fail), contact.now + 16_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), contact.now + 16_000_000);
        contact.send(&mut host, ctk::PointerPhase::Move, [left_slot[0] + 8.0, left_slot[1]]);
        contact.send(&mut host, ctk::PointerPhase::Up, [left_slot[0] + 8.0, left_slot[1]]);
        assert!(contact.actions.is_empty(), "single remaining drawing drops cleanly with no bogus reorder");
    }

    #[test]
    fn home_and_arrows_skip_leading_saving_sheet_to_focus_first_drawing() {
        let viewport = [1200.0_f32, 800.0_f32];
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(902).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s, sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let mut host = gallery_host(viewport, view);
        let mut now_ns = 1_000_000_000u64;
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };

        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_END), now_ns).consumed);
        assert_eq!(host.focused_a11y_node(), Some(item_part(&host, 2).node()), "End focuses Beta");
        now_ns += 16_000_000;
        let home = host.key_event(&key(ctk::text_edit::KEYSYM_HOME), now_ns);
        assert!(home.consumed, "Home with a leading Saving sheet must move focus to first real card");
        assert_eq!(host.focused_a11y_node(), Some(item_part(&host, 1).node()), "Home must skip leading Saving sheet to focus Alpha");
        now_ns += 16_000_000;
        let left = host.key_event(&key(KEYSYM_LEFT), now_ns);
        assert!(!left.consumed, "Left from first real card must not enter inert Saving sheet");
        assert_eq!(host.focused_a11y_node(), Some(item_part(&host, 1).node()), "focus must remain on Alpha");
    }

    #[test]
    fn cancelled_gallery_button_reversal_mid_open_keeps_flight_and_settles_on_readiness() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let alpha_thumb_key = crate::textures::gallery_thumb_key(&alpha);
        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let mut view = GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_gallery_thumb(alpha_thumb_key, sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let gallery_btn_rect = host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(rect, hit)| {
                matches!(
                    host.latest_layout().parts.panel(*hit),
                    Some((
                        layer_ui::Panel::Commands,
                        crate::panels::PanelPart::ToolbarTile {
                            control: layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Gallery },
                            ..
                        }
                    ))
                )
                .then_some(*rect)
            })
            .expect("Paint commands Gallery tile rect");

        view.screen = ScreenMode::Gallery;
        host.update_snapshot(gallery_snapshot(&base, view.clone()), 1_500_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000_000);
        let tile = gallery_part_rect(&host, item_part(&host, 0));
        let tap_at = 2_100_000_000u64;
        let _ = host.pointer_click(rect_center(tile), viewport, tap_at);
        let alpha_key = host.snapshot().unwrap().gallery.key_for(&alpha).expect("Alpha key");

        let mut adopt = gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
            active_drawing: Some(alpha.clone()),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            flight: Some(layer_ui::gallery::GalleryFlight {
                serial: next_test_serial(),
                dispatch_seq: Some(host.peek_action_seq()),
                direction: GalleryFlightDirection::Open,
                target: GalleryFlightTarget::Card(alpha_key),
                phase: GalleryFlightPhase::Adopted,
                whole: None,
                capture_pending: false,
                canvas_size: Some([1920, 1080]),
                paper_color: None,
                instance: Some(1),
                ready: false,
                interrupted: false,
            }),
            ..GalleryView::default()
        });
        Arc::make_mut(&mut adopt).acked_action_seq = base.acked_action_seq.max(host.peek_action_seq());
        host.update_snapshot(adopt.clone(), tap_at + 16_000_000);
        let mid = host.build_scene(viewport, 1.0, Some(true), tap_at + 48_000_000);
        assert!(mid.hides_live_canvas && mid.animating);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);

        let down = ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            rect_center(gallery_btn_rect),
            viewport,
            tap_at + 60_000_000,
        );
        assert!(host.dispatch_pointer_for_scene(down, 2, None).consumed);
        assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "temporary hit-test settle must keep hero image");
        assert!(host.gallery_transition_thumb().is_some(), "temporary hit-test settle must keep pinned thumbnail");

        let off = [gallery_btn_rect.x + gallery_btn_rect.width * 0.5, viewport[1] - 40.0];
        let _ = host.dispatch_pointer_for_scene(
            ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, off, viewport, tap_at + 70_000_000),
            2,
            None,
        );
        let cancel_up = host.dispatch_pointer_for_scene(
            ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, off, viewport, tap_at + 80_000_000),
            2,
            None,
        );
        assert!(gallery_actions(&cancel_up.ops).is_empty(), "releasing off Gallery button cancels reversal");

        let mut ready = (*adopt).clone();
        Arc::make_mut(&mut ready.gallery).flight.as_mut().unwrap().ready = true;
        host.update_snapshot(Arc::new(ready), tap_at + 100_000_000);
        let mut t = tap_at + 100_000_000;
        let mut last = host.build_scene(viewport, 1.0, Some(true), t);
        for _ in 0..80 {
            t += 16_000_000;
            last = host.build_scene(viewport, 1.0, Some(true), t);
            if !last.animating && !last.hides_live_canvas {
                break;
            }
        }
        assert!(!last.hides_live_canvas && !last.animating && !host.is_gallery_visible(), "readiness after cancelled reversal must settle on live canvas");
    }

    #[test]
    fn delete_after_failed_saving_sheet_acts_on_focused_drawing_never_neighbour() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(903).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let alpha = sample_ref("Alpha");
        let beta = sample_ref("Beta");
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };

        let mut host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let alpha_rect_before = gallery_part_rect(&host, item_part(&host, 1));
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_000_000_000).consumed);
        assert_eq!(host.focused_a11y_node(), Some(item_part(&host, 1).node()));

        host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let del = host.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_032_000_000);
        assert_eq!(
            gallery_actions(&del.ops),
            vec![GalleryAction::Delete { targets: vec![alpha.clone()] }],
            "Delete after failing Saving sheet must trash focused Alpha, never shifted neighbour Beta"
        );

        let tap = host.pointer_click(rect_center(alpha_rect_before), viewport, 1_048_000_000);
        assert_eq!(
            gallery_actions(&tap.ops),
            vec![GalleryAction::OpenDrawing { target: alpha.clone() }],
            "mounted click on Alpha's previous slot before rebuild must resolve to Alpha, never Beta"
        );

        let mut host2 = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s, sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        assert!(host2.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_000_000_000).consumed);
        host2.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let del2 = host2.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_032_000_000);
        assert!(
            gallery_actions(&del2.ops).is_empty(),
            "Delete after focused Alpha vanishes must delete nothing, never neighbour Beta ({beta:?}): {:?}",
            del2.ops
        );
    }

    #[test]
    fn late_matching_thumbnail_fills_pinned_empty_hero_before_and_through_adoption() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let alpha_thumb_key = crate::textures::gallery_thumb_key(&alpha);
        let stale_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(99);
        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        host.update_snapshot(gallery_snapshot(&base, gallery), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let tile = gallery_part_rect(&host, item_part(&host, 0));
        let tap_at = 2_000_000_000u64;
        let _ = host.pointer_click(rect_center(tile), viewport, tap_at);
        let alpha_key = host.snapshot().unwrap().gallery.key_for(&alpha).expect("Alpha key");
        assert_eq!(host.transition_hero_whole(), None, "hero starts empty before thumbnail arrives");
        assert!(host.gallery_transition_thumb().is_some(), "empty hero pins its thumbnail ref and stamp");

        host.set_gallery_thumb(alpha_thumb_key, ctk::hash_key((999u64, 4096u64)), stale_thumb, [1920, 1080]);
        assert_eq!(host.transition_hero_whole(), None, "mismatched stamp must not fill empty hero");

        host.set_gallery_thumb(alpha_thumb_key, sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
        assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "late matching thumbnail must fill pinned empty hero before adoption");

        let mut adopt = gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
            active_drawing: Some(alpha),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            flight: Some(layer_ui::gallery::GalleryFlight {
                serial: next_test_serial(),
                dispatch_seq: Some(host.peek_action_seq()),
                direction: GalleryFlightDirection::Open,
                target: GalleryFlightTarget::Card(alpha_key),
                phase: GalleryFlightPhase::Adopted,
                whole: None,
                capture_pending: false,
                canvas_size: Some([1920, 1080]),
                paper_color: None,
                instance: Some(1),
                ready: false,
                interrupted: false,
            }),
            ..GalleryView::default()
        });
        Arc::make_mut(&mut adopt).acked_action_seq = base.acked_action_seq.max(host.peek_action_seq());
        host.update_snapshot(adopt, tap_at + 32_000_000);
        assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "adoption must keep late-filled hero thumbnail while holding first canvas frame");
        let held = host.build_scene(viewport, 1.0, Some(true), tap_at + 64_000_000);
        assert!(
            held.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == alpha_thumb)),
            "held hero must paint the late matching thumbnail"
        );
    }

    #[test]
    fn menu_and_modal_restore_keep_focused_card_across_saving_removal_and_close_stale_menu() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(911).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let alpha = sample_ref("Alpha");
        let beta = sample_ref("Beta");
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };

        let mut host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let alpha_rect = gallery_part_rect(&host, item_part(&host, 1));
        let opened = host.secondary_click_for_scene(
            ctk::SecondaryClickEvent {
                source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
                pos: rect_center(alpha_rect),
                modifiers: ctk::KeyModifiers::default(),
                now_ns: 1_000_000_000,
            },
            0,
            None,
        );
        assert!(opened.consumed && host.active_menu_popup().is_some(), "right-clicking Alpha opens its context menu");
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_008_000_000);

        host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_016_000_000);
        assert!(host.active_menu_popup().is_some(), "Alpha menu remains open when unrelated Saving sheet disappears");
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), 1_032_000_000).consumed);
        assert!(host.active_menu_popup().is_none(), "Escape closes Alpha menu and restores focus to Alpha");
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_040_000_000);
        let del = host.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_048_000_000);
        assert_eq!(
            gallery_actions(&del.ops),
            vec![GalleryAction::Delete { targets: vec![alpha.clone()] }],
            "Delete after menu Escape restore must trash Alpha, never Beta ({beta:?})"
        );

        let mut modal_host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        assert!(modal_host.key_event(&key(ctk::text_edit::KEYSYM_HOME), 1_000_000_000).consumed);
        let _ = modal_host.build_scene(viewport, 1.0, Some(true), 1_008_000_000);
        let prompt = layer_ui::gallery::GalleryImportFilePromptView {
            dialog: layer_ui::DialogIntent::alert(),
            confirm: GalleryAction::ConfirmImportFile { id: 42, target: sample_ref("Photo.png") },
            cancel: GalleryAction::CancelImportFile { id: 42 },
            title: "Import Photo.png".into(),
            message: "Import this file?".into(),
            confirm_label: "Import".into(),
            cancel_label: "Cancel".into(),
        };
        modal_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            import_file_prompt: Some(prompt),
            ..GalleryView::default()
        }), 1_016_000_000);
        let _ = modal_host.build_scene(viewport, 1.0, Some(true), 1_016_000_000);
        modal_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            import_file_prompt: None,
            ..GalleryView::default()
        }), 1_032_000_000);
        let _ = modal_host.build_scene(viewport, 1.0, Some(true), 1_032_000_000);
        let del_modal = modal_host.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_048_000_000);
        assert_eq!(
            gallery_actions(&del_modal.ops),
            vec![GalleryAction::Delete { targets: vec![alpha.clone()] }],
            "Delete after modal focus restore across Saving removal must trash Alpha, never Beta"
        );

        let mut stale_host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s, sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let alpha_key = stale_host.snapshot().unwrap().gallery.key_for(&alpha).expect("Alpha key");
        let beta_key = stale_host.snapshot().unwrap().gallery.key_for(&beta).expect("Beta key");
        let rect = gallery_part_rect(&stale_host, item_part(&stale_host, 1));
        assert!(stale_host.secondary_click_for_scene(
            ctk::SecondaryClickEvent {
                source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
                pos: rect_center(rect),
                modifiers: ctk::KeyModifiers::default(),
                now_ns: 1_000_000_000,
            },
            0,
            None,
        ).consumed);
        let _ = stale_host.build_scene(viewport, 1.0, Some(true), 1_008_000_000);
        assert!(stale_host.active_menu_popup().is_some());
        let renamed_ref = sample_ref("AlphaRenamed");
        stale_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("AlphaRenamed", false, false), sample_drawing("Beta", false, false)],
            ref_keys: Arc::new([(renamed_ref, alpha_key), (beta, beta_key)].into()),
            ..GalleryView::default()
        }), 1_024_000_000);
        let _ = stale_host.build_scene(viewport, 1.0, Some(true), 1_024_000_000);
        assert!(stale_host.active_menu_popup().is_none(), "frozen item menu must close when its action target changes");
    }

    #[test]
    fn a11y_focus_and_click_target_card_not_slot_after_saving_removal_before_rebuild() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(912).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let alpha = sample_ref("Alpha");
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };

        let mut host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        host.set_accessibility_active(true);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let _ = host.build_accessibility_tree();
        let alpha_node = item_part(&host, 1).node();

        host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let focus = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: alpha_node, data: None },
            1_024_000_000,
        );
        assert!(focus.consumed);
        let del = host.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_032_000_000);
        assert_eq!(
            gallery_actions(&del.ops),
            vec![GalleryAction::Delete { targets: vec![alpha.clone()] }],
            "a11y Focus for Alpha's presented node before rebuild must trash Alpha, never Beta"
        );
        let click = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: alpha_node, data: None },
            1_040_000_000,
        );
        assert_eq!(
            gallery_actions(&click.ops),
            vec![GalleryAction::OpenDrawing { target: alpha }],
            "a11y Click for Alpha's presented node before rebuild must open Alpha, never Beta"
        );

        let mut host2 = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s, sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        host2.set_accessibility_active(true);
        let _ = host2.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
        let _ = host2.build_accessibility_tree();
        let vanished_alpha_node = item_part(&host2, 1).node();
        host2.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let _ = host2.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: vanished_alpha_node, data: None },
            1_024_000_000,
        );
        let del2 = host2.key_event(&key(ctk::text_edit::KEYSYM_DELETE), 1_032_000_000);
        assert!(gallery_actions(&del2.ops).is_empty(), "a11y Focus on vanished Alpha must never delete Beta");
        let click2 = host2.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: vanished_alpha_node, data: None },
            1_040_000_000,
        );
        assert!(gallery_actions(&click2.ops).is_empty(), "a11y Click on vanished Alpha must never open Beta");
    }

    #[test]
    fn captured_press_hold_and_pickup_cancel_or_follow_card_when_saving_removes_before_release() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(913).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let alpha = sample_ref("Alpha");
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };

        let mut tap_host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let slot1_center = rect_center(gallery_part_rect(&tap_host, item_part(&tap_host, 1)));
        tap_host.record_submitted_scene(1);
        tap_host.ack_scene_presented(1);
        let down = tap_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, slot1_center, viewport, 1_000_000_000),
            1,
            None,
        );
        assert!(down.consumed);
        tap_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 1_016_000_000);
        let _ = tap_host.build_scene(viewport, 1.0, Some(true), 1_016_000_000);
        tap_host.record_submitted_scene(2);
        tap_host.ack_scene_presented(2);
        let up = tap_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, slot1_center, viewport, 1_032_000_000),
            2,
            None,
        );
        assert!(gallery_actions(&up.ops).is_empty(), "releasing captured press over shifted Beta must cancel and never open Beta");

        let mut hold_host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![saving_s.clone(), sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let hold_center = rect_center(gallery_part_rect(&hold_host, item_part(&hold_host, 1)));
        hold_host.record_submitted_scene(1);
        hold_host.ack_scene_presented(1);
        let _ = hold_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, hold_center, viewport, 2_000_000_000),
            1,
            None,
        );
        hold_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        }), 2_016_000_000);
        let _ = hold_host.build_scene(viewport, 1.0, Some(true), 2_016_000_000);
        let due = hold_host.next_timer_ns().expect("hold deadline");
        let held = hold_host.tick_timers(due);
        assert_eq!(
            gallery_actions(&held.ops),
            vec![GalleryAction::StartSelecting { item: GalleryItemKey::Drawing { target: alpha } }],
            "captured hold after Saving removal must select Alpha, never shifted Beta"
        );

        let mut pickup_host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![saving_s, sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        });
        let pickup_rect = gallery_part_rect(&pickup_host, item_part(&pickup_host, 1));
        let pickup_center = rect_center(pickup_rect);
        let slot0_x = (pickup_rect.x - pickup_rect.width * 0.5).max(16.0);
        pickup_host.record_submitted_scene(1);
        pickup_host.ack_scene_presented(1);
        let _ = pickup_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, pickup_center, viewport, 3_000_000_000),
            1,
            None,
        );
        pickup_host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![sample_drawing("Beta", false, false), sample_drawing("Gamma", false, false)],
            ..GalleryView::default()
        }), 3_016_000_000);
        let _ = pickup_host.build_scene(viewport, 1.0, Some(true), 3_016_000_000);
        pickup_host.record_submitted_scene(2);
        pickup_host.ack_scene_presented(2);
        let mv = pickup_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [slot0_x, pickup_center[1]], viewport, 3_032_000_000),
            2,
            None,
        );
        let drop = pickup_host.dispatch_pointer_for_scene(
            ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, [slot0_x, pickup_center[1]], viewport, 3_048_000_000),
            2,
            None,
        );
        assert!(
            gallery_actions(&mv.ops).is_empty() && gallery_actions(&drop.ops).is_empty(),
            "select-mode pickup after captured Alpha vanishes must never pick up or reorder shifted Beta"
        );
    }

    #[test]
    fn drag_reflow_follows_card_identity_when_saving_sheet_fails_mid_drag() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(914).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([600, 400]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let drawing_a = sample_drawing("Alpha", false, false);
        let drawing_b = sample_drawing("Beta", false, false);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };

        let settled_ab = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![drawing_a.clone(), drawing_b.clone()],
            ..GalleryView::default()
        });
        let slot0_x = gallery_part_rect(&settled_ab, item_part(&settled_ab, 0)).x;

        let mut host = gallery_host(viewport, GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![saving_s, drawing_a.clone(), drawing_b.clone()],
            ..GalleryView::default()
        });
        let a_x_before = gallery_part_rect(&host, item_part(&host, 1)).x;
        let b_center = rect_center(gallery_part_rect(&host, item_part(&host, 2)));
        assert!(a_x_before > slot0_x + 80.0, "Alpha starts at slot 1 right of slot 0");

        let mut now_ns = 2_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, b_center, viewport, now_ns));
        now_ns += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [b_center[0] + 18.0, b_center[1]], viewport, now_ns));
        let _ = host.build_scene(viewport, 1.0, Some(false), now_ns);
        assert!(
            (gallery_part_rect(&host, item_part(&host, 1)).x - a_x_before).abs() < 1.0,
            "during B's drag Alpha stays at slot 1 while Saving S keeps fixed slot 0"
        );

        now_ns += 16_000_000;
        host.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![drawing_a, drawing_b],
            ..GalleryView::default()
        }), now_ns);
        let _ = host.build_scene(viewport, 1.0, Some(false), now_ns);
        let a_after_fail_x = gallery_part_rect(&host, item_part(&host, 0)).x;
        let _ = host.build_scene(viewport, 1.0, Some(false), now_ns + 16_000_000);
        let a_mid_x = gallery_part_rect(&host, item_part(&host, 0)).x;
        assert!(
            (a_after_fail_x - slot0_x).abs() < 1.0 && (a_mid_x - slot0_x).abs() < 1.0,
            "Alpha must stay at slot 0 ({slot0_x}) instead of animating from Saving S's former slot: first={a_after_fail_x} mid={a_mid_x}"
        );
    }

    #[test]
    fn clean_close_with_empty_capture_retains_cached_thumbnail_when_delivered_or_merged() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1440.0_f32, 900.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let alpha_thumb_key = crate::textures::gallery_thumb_key(&alpha);
        let alpha_thumb = crate::textures::TextureNamespace::GalleryThumb.texture(7);

        for merged in [false, true] {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_gallery_thumb(alpha_thumb_key, sample_thumb_stamp(), alpha_thumb, [1920, 1080]);
            let canvas_snap = gallery_snapshot(&base, GalleryView {
                screen: ScreenMode::Canvas,
                route: GalleryRoute::Root,
                items: vec![sample_drawing("Alpha", true, false)],
                active_drawing: Some(alpha.clone()),
                active_canvas_size: Some([1920, 1080]),
                can_return_to_canvas: true,
                ..GalleryView::default()
            });
            let alpha_key = canvas_snap.gallery.key_for(&alpha).expect("Alpha key");
            host.update_snapshot(canvas_snap, 0);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);

            let close_serial = next_test_serial();
            let make_close = |capture_pending: bool, items: Vec<GalleryItem>| {
                gallery_snapshot(&base, GalleryView {
                    screen: ScreenMode::Gallery,
                    route: GalleryRoute::Root,
                    items,
                    active_drawing: Some(alpha.clone()),
                    active_canvas_size: Some([1920, 1080]),
                    can_return_to_canvas: true,
                    flight: Some(layer_ui::gallery::GalleryFlight {
                        serial: close_serial,
                        dispatch_seq: None,
                        direction: GalleryFlightDirection::Close,
                        target: GalleryFlightTarget::Card(alpha_key),
                        phase: GalleryFlightPhase::Adopted,
                        whole: None,
                        capture_pending,
                        canvas_size: Some([1920, 1080]),
                        paper_color: None,
                        instance: None,
                        ready: false,
                        interrupted: false,
                    }),
                    ..GalleryView::default()
                })
            };

            let mut t = 2_000_000_000u64;
            host.update_snapshot(make_close(!merged, vec![sample_drawing("Alpha", true, false)]), t);
            assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "merged={merged}: clean close must pin cached thumbnail immediately");
            let first = host.build_scene(viewport, 1.0, Some(true), t);
            assert!(
                first.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == alpha_thumb)),
                "merged={merged}: first close frame must paint cached thumbnail"
            );

            if !merged {
                t += 16_000_000;
                host.update_snapshot(make_close(false, vec![sample_drawing("Alpha", true, false)]), t);
                assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "empty capture completion must retain cached thumbnail");
                let released = host.build_scene(viewport, 1.0, Some(true), t + 32_000_000);
                assert!(released.animating, "empty capture completion must release close animation");
                assert!(
                    released.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == alpha_thumb)),
                    "released close frame must still paint cached thumbnail"
                );
            }

            t += 48_000_000;
            host.update_snapshot(make_close(false, vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)]), t);
            assert_eq!(host.transition_hero_whole(), Some(alpha_thumb), "merged={merged}: subsequent listing snapshot must not erase pinned thumbnail");
            let listed = host.build_scene(viewport, 1.0, Some(true), t + 16_000_000);
            assert!(
                listed.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == alpha_thumb)),
                "merged={merged}: listing snapshot mid-close must still paint cached thumbnail"
            );

            let mut settle_t = t + 16_000_000;
            let mut last = listed;
            for _ in 0..80 {
                settle_t += 16_000_000;
                last = host.build_scene(viewport, 1.0, Some(true), settle_t);
                if host.is_gallery_settled() && !last.animating {
                    break;
                }
            }
            assert!(host.is_gallery_settled() && !last.animating, "merged={merged}: empty capture completion must settle on Gallery");
        }
    }

    #[test]
    fn decide_gallery_flight_table_covers_every_row_screen_key_and_delivery_mode() {
        use crate::scene::{FlightIncoming, FlightLocal, FlightVerdict, FlightVisual, decide_gallery_flight};
        use layer_ui::gallery::{GalleryFlight as GF, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};

        let k1 = DrawingKey::new(11).unwrap();
        let k2 = DrawingKey::new(22).unwrap();
        let vis = |direction, serial, dispatch_seq, phase, target, settled| FlightVisual { direction, serial, dispatch_seq, phase, target, settled };
        let gf = |serial, dispatch_seq, direction, target, phase| GF::new(serial, dispatch_seq, direction, target, phase);
        let base_local = |screen, visual| FlightLocal { screen, last_ack: 10, highest: Some((5, Dir::Close, Phase::Adopted)), consumed_serial: 4, visual };

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2), Target::FirstSlot(k1), Target::LiveCanvas, Target::Missing] {
                for phase in [Phase::Pending, Phase::Adopted, Phase::Refused, Phase::Failed] {
                    let f = gf(6, Some(10), Dir::Open, target, phase);
                    assert_eq!(
                        decide_gallery_flight(FlightLocal { screen: None, last_ack: 0, highest: None, consumed_serial: 0, visual: None }, FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f) }),
                        FlightVerdict::End,
                        "row 1 init: screen={screen:?} target={target:?} phase={phase:?}"
                    );
                }
                assert_eq!(
                    decide_gallery_flight(FlightLocal { screen: None, last_ack: 0, highest: None, consumed_serial: 0, visual: None }, FlightIncoming { screen, acked_action_seq: 10, flight: None }),
                    FlightVerdict::End,
                    "row 1 init without flight: screen={screen:?}"
                );
            }
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2)] {
                let f_ok = gf(6, Some(10), Dir::Open, target, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 9, flight: Some(&f_ok) }),
                    FlightVerdict::Ignore,
                    "row 2 ack below last_ack"
                );
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, None, Some(12), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_ok) }),
                    FlightVerdict::Ignore,
                    "row 2 ack below L.dispatch"
                );
                let f_low = gf(4, Some(10), Dir::Open, target, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f_low) }),
                    FlightVerdict::Ignore,
                    "row 2 serial below highest"
                );
                let f_flip_dir = gf(5, Some(10), Dir::Open, target, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f_flip_dir) }),
                    FlightVerdict::Ignore,
                    "row 2 same serial direction flip"
                );
                for bad_phase in [Phase::Pending, Phase::Refused, Phase::Failed] {
                    let f_bad = gf(5, Some(10), Dir::Close, target, bad_phase);
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f_bad) }),
                        FlightVerdict::Ignore,
                        "row 2 same serial phase change after leaving Pending: {bad_phase:?}"
                    );
                }
                let f_promote = gf(5, Some(10), Dir::Open, target, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(
                        FlightLocal { screen: Some(ScreenMode::Gallery), last_ack: 10, highest: Some((5, Dir::Open, Phase::Pending)), consumed_serial: 4, visual: Some(vis(Dir::Open, Some(5), Some(10), Phase::Pending, Target::Card(k1), false)) },
                        FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f_promote) }
                    ),
                    FlightVerdict::Keep,
                    "row 2 permits Pending->Adopted at same serial"
                );
            }
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2)] {
                let f_cons = gf(5, Some(10), Dir::Close, target, Phase::Adopted);
                for visual in [None, Some(vis(Dir::Close, None, None, Phase::Adopted, Target::Card(k1), false)), Some(vis(Dir::Open, Some(5), Some(10), Phase::Adopted, Target::Card(k1), false))] {
                    assert_eq!(
                        decide_gallery_flight(FlightLocal { screen: Some(ScreenMode::Gallery), last_ack: 10, highest: Some((5, Dir::Close, Phase::Adopted)), consumed_serial: 5, visual }, FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f_cons) }),
                        FlightVerdict::Ignore,
                        "row 3 consumed without unbound exception: screen={screen:?} visual={visual:?}"
                    );
                }
            }
        }

        for phase in [Phase::Refused, Phase::Failed] {
            for target in [Target::Card(k1), Target::Card(k2), Target::Missing] {
                let bound_f = gf(6, Some(10), Dir::Open, target, phase);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, Some(6), Some(10), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 10, flight: Some(&bound_f) }),
                    FlightVerdict::Reverse,
                    "row 4 bound same terminal over Gallery: phase={phase:?} target={target:?}"
                );
                let unbound_f = gf(6, Some(11), Dir::Open, target, phase);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 11, flight: Some(&unbound_f) }),
                    FlightVerdict::Reverse,
                    "row 4 unbound same terminal over Gallery: phase={phase:?} target={target:?}"
                );
            }
        }
        let consumed_f = gf(5, None, Dir::Close, Target::Card(k1), Phase::Adopted);
        for flight in [None, Some(&consumed_f)] {
            assert_eq!(
                decide_gallery_flight(
                    FlightLocal { screen: Some(ScreenMode::Gallery), last_ack: 10, highest: Some((5, Dir::Close, Phase::Adopted)), consumed_serial: 5, visual: Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false)) },
                    FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 11, flight }
                ),
                FlightVerdict::Reverse,
                "row 4 unbound exception on Gallery: has_flight={}", flight.is_some()
            );
        }

        for phase in [Phase::Refused, Phase::Failed] {
            for target in [Target::Card(k1), Target::Card(k2), Target::Missing] {
                let f_canvas = gf(6, Some(11), Dir::Open, target, phase);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen: ScreenMode::Canvas, acked_action_seq: 11, flight: Some(&f_canvas) }),
                    FlightVerdict::End,
                    "row 5 same terminal over Canvas settles: phase={phase:?} target={target:?}"
                );
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, Some(6), Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen: ScreenMode::Canvas, acked_action_seq: 11, flight: Some(&f_canvas) }),
                    FlightVerdict::End,
                    "row 5 bound same terminal over Canvas settles"
                );
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, Some(6), Some(11), Phase::Pending, Target::Card(k1), true))), FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 11, flight: Some(&f_canvas) }),
                    FlightVerdict::End,
                    "row 5 settled same terminal ends"
                );
                for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_canvas) }),
                        FlightVerdict::End,
                        "row 5 unrelated terminal ends: screen={screen:?}"
                    );
                }
            }
        }
        for flight in [None, Some(&consumed_f)] {
            assert_eq!(
                decide_gallery_flight(
                    FlightLocal { screen: Some(ScreenMode::Gallery), last_ack: 10, highest: Some((5, Dir::Close, Phase::Adopted)), consumed_serial: 5, visual: Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false)) },
                    FlightIncoming { screen: ScreenMode::Canvas, acked_action_seq: 11, flight }
                ),
                FlightVerdict::End,
                "row 5 unbound exception over Canvas ends"
            );
            assert_eq!(
                decide_gallery_flight(
                    FlightLocal { screen: Some(ScreenMode::Canvas), last_ack: 10, highest: Some((5, Dir::Close, Phase::Adopted)), consumed_serial: 5, visual: Some(vis(Dir::Close, None, Some(11), Phase::Pending, Target::Card(k1), false)) },
                    FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 11, flight }
                ),
                FlightVerdict::End,
                "row 5 unbound Close refusal ends"
            );
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for visual in [None, Some(vis(Dir::Close, None, None, Phase::Adopted, Target::Card(k1), false)), Some(vis(Dir::Close, None, None, Phase::Adopted, Target::LiveCanvas, false))] {
                assert_eq!(
                    decide_gallery_flight(base_local(Some(screen), visual), FlightIncoming { screen, acked_action_seq: 10, flight: None }),
                    FlightVerdict::Keep,
                    "row 6 F absent unchanged screen without request keeps: screen={screen:?}"
                );
            }
        }

        for (prev, next) in [(ScreenMode::Gallery, ScreenMode::Canvas), (ScreenMode::Canvas, ScreenMode::Gallery)] {
            assert_eq!(
                decide_gallery_flight(base_local(Some(prev), None), FlightIncoming { screen: next, acked_action_seq: 10, flight: None }),
                FlightVerdict::End,
                "row 7 F absent screen change ends: {prev:?}->{next:?}"
            );
        }
        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            assert_eq!(
                decide_gallery_flight(base_local(Some(screen), Some(vis(Dir::Close, Some(5), None, Phase::Adopted, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 10, flight: None }),
                FlightVerdict::End,
                "row 7 F absent with bound request ends: screen={screen:?}"
            );
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for dir in [Dir::Open, Dir::Close] {
                for target in [Target::Card(k1), Target::Card(k2)] {
                    let f_adopted = gf(6, Some(11), dir, target, Phase::Adopted);
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(screen), Some(vis(dir, None, Some(11), Phase::Pending, Target::Card(k1), true))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_adopted) }),
                        FlightVerdict::End,
                        "row 8 same settled unbound ends: screen={screen:?} dir={dir:?} target={target:?}"
                    );
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(screen), Some(vis(dir, Some(6), Some(11), Phase::Adopted, Target::Card(k1), true))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_adopted) }),
                        FlightVerdict::End,
                        "row 8 same settled bound ends"
                    );
                }
            }
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2)] {
                let f_pend = gf(6, Some(11), Dir::Open, target, Phase::Pending);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_pend) }),
                    FlightVerdict::Keep,
                    "row 9 same Pending unbound keeps (K->K2): screen={screen:?} target={target:?}"
                );
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, Some(6), Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_pend) }),
                    FlightVerdict::Keep,
                    "row 9 same Pending bound keeps"
                );
            }
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for dir in [Dir::Open, Dir::Close] {
                for target in [Target::Card(k1), Target::Card(k2), Target::LiveCanvas] {
                    let f_adopt = gf(6, Some(11), dir, target, Phase::Adopted);
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(dir, None, Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_adopt) }),
                        FlightVerdict::Keep,
                        "row 10 same Adopted merged (skipped Pending) keeps: screen={screen:?} dir={dir:?} target={target:?}"
                    );
                    assert_eq!(
                        decide_gallery_flight(base_local(Some(screen), Some(vis(dir, Some(6), Some(11), Phase::Adopted, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_adopt) }),
                        FlightVerdict::Keep,
                        "row 10 same Adopted delivered keeps"
                    );
                }
            }
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2)] {
                let f_other_pend = gf(6, Some(99), Dir::Open, target, Phase::Pending);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), None), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_other_pend) }),
                    FlightVerdict::End,
                    "row 11 remaining Pending from idle ends"
                );
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), Some(vis(Dir::Open, None, Some(11), Phase::Pending, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 11, flight: Some(&f_other_pend) }),
                    FlightVerdict::End,
                    "row 11 equal key never establishes Same"
                );
            }
        }

        for (l_dir, f_dir, prev, next) in [
            (Dir::Close, Dir::Open, ScreenMode::Gallery, ScreenMode::Canvas),
            (Dir::Open, Dir::Close, ScreenMode::Canvas, ScreenMode::Gallery),
            (Dir::Close, Dir::Open, ScreenMode::Gallery, ScreenMode::Gallery),
            (Dir::Open, Dir::Close, ScreenMode::Canvas, ScreenMode::Canvas),
        ] {
            for (l_t, f_t) in [(Target::Card(k1), Target::Card(k1)), (Target::FirstSlot(k1), Target::Card(k1)), (Target::LiveCanvas, Target::LiveCanvas)] {
                let f = gf(6, None, f_dir, f_t, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(prev), Some(vis(l_dir, Some(5), None, Phase::Adopted, l_t, false))), FlightIncoming { screen: next, acked_action_seq: 10, flight: Some(&f) }),
                    FlightVerdict::Reverse,
                    "row 12 opposite matching Adopted reverses: {l_dir:?}->{f_dir:?} {l_t:?}/{f_t:?}"
                );
            }
            let f_diff = gf(6, None, f_dir, Target::Card(k2), Phase::Adopted);
            assert_ne!(
                decide_gallery_flight(base_local(Some(prev), Some(vis(l_dir, Some(5), None, Phase::Adopted, Target::Card(k1), false))), FlightIncoming { screen: next, acked_action_seq: 10, flight: Some(&f_diff) }),
                FlightVerdict::Reverse,
                "row 12 mismatched keys never reverse"
            );
            let f_miss = gf(6, None, f_dir, Target::Missing, Phase::Adopted);
            assert_ne!(
                decide_gallery_flight(base_local(Some(prev), Some(vis(l_dir, Some(5), None, Phase::Adopted, Target::Missing, false))), FlightIncoming { screen: next, acked_action_seq: 10, flight: Some(&f_miss) }),
                FlightVerdict::Reverse,
                "row 12 Missing never reverses"
            );
        }

        for screen in [ScreenMode::Gallery, ScreenMode::Canvas] {
            for target in [Target::Card(k1), Target::Card(k2), Target::LiveCanvas, Target::Missing] {
                let dir = if screen == ScreenMode::Canvas { Dir::Open } else { Dir::Close };
                let f = gf(6, None, dir, target, Phase::Adopted);
                assert_eq!(
                    decide_gallery_flight(base_local(Some(screen), Some(vis(dir, Some(5), None, Phase::Adopted, Target::Card(k1), false))), FlightIncoming { screen, acked_action_seq: 10, flight: Some(&f) }),
                    FlightVerdict::End,
                    "row 13 same-screen remaining Adopted ends: screen={screen:?} target={target:?}"
                );
            }
        }
        let f_ext_missing = gf(6, None, Dir::Open, Target::Missing, Phase::Adopted);
        for visual in [None, Some(vis(Dir::Open, None, Some(10), Phase::Pending, Target::Card(k1), false)), Some(vis(Dir::Close, Some(5), None, Phase::Adopted, Target::Card(k1), false))] {
            assert_eq!(
                decide_gallery_flight(base_local(Some(ScreenMode::Gallery), visual), FlightIncoming { screen: ScreenMode::Canvas, acked_action_seq: 10, flight: Some(&f_ext_missing) }),
                FlightVerdict::End,
                "row 13 Open with Missing target ends even across screen change: visual={visual:?}"
            );
        }

        for target in [Target::Card(k2), Target::FirstSlot(k2), Target::LiveCanvas] {
            let f_open = gf(6, None, Dir::Open, target, Phase::Adopted);
            for visual in [None, Some(vis(Dir::Open, None, Some(10), Phase::Pending, Target::Card(k1), false)), Some(vis(Dir::Close, Some(5), None, Phase::Adopted, Target::Card(k1), false)), Some(vis(Dir::Close, Some(5), None, Phase::Adopted, Target::Card(k2), true))] {
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Gallery), visual), FlightIncoming { screen: ScreenMode::Canvas, acked_action_seq: 10, flight: Some(&f_open) }),
                    FlightVerdict::Supersede(6),
                    "row 14 Gallery->Canvas remaining Adopted supersedes: target={target:?} visual={visual:?}"
                );
            }
        }
        for target in [Target::Card(k2), Target::LiveCanvas, Target::Missing] {
            let f_close = gf(6, None, Dir::Close, target, Phase::Adopted);
            for visual in [None, Some(vis(Dir::Open, Some(5), None, Phase::Adopted, Target::Card(k1), false))] {
                assert_eq!(
                    decide_gallery_flight(base_local(Some(ScreenMode::Canvas), visual), FlightIncoming { screen: ScreenMode::Gallery, acked_action_seq: 10, flight: Some(&f_close) }),
                    FlightVerdict::Supersede(6),
                    "row 14 Canvas->Gallery remaining Adopted supersedes (including Missing): target={target:?} visual={visual:?}"
                );
            }
        }
    }

    #[test]
    fn ignored_snapshot_preserves_screen_and_flight_while_updating_ordinary_model_data() {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let vp = [1280.0, 800.0];
        let mut session = test_session_with_preset(Platform::Gtk, [1280, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::new();
        let mut now_ns = 1_000_000_000u64;
        let k1 = DrawingKey::new(7).unwrap();
        let open_flight = GalleryFlight { ready: true, ..GalleryFlight::new(5, None, Dir::Open, Target::Card(k1), Phase::Adopted) };
        let mut snap = (*gallery_snapshot(&base, GalleryView { screen: ScreenMode::Canvas, flight: Some(open_flight), ..GalleryView::default() })).clone();
        snap.acked_action_seq = 10;
        snap.launch = layer_ui::LaunchView::SETTLED;
        host.update_snapshot(Arc::new(snap.clone()), now_ns);
        prepare_glass(&mut host, true, now_ns);
        for _ in 0..80 {
            now_ns += 16_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);
            if !host.is_gallery_visible() && host.gallery_transition_key().is_none() { break; }
        }
        assert!(!host.is_gallery_visible());

        let mut stale = snap;
        stale.acked_action_seq = 10;
        let next_rev = stale.revision + 1;
        stale.revision = next_rev;
        let stale_flight = GalleryFlight::new(4, None, Dir::Close, Target::Missing, Phase::Adopted);
        let g = Arc::make_mut(&mut stale.gallery);
        g.screen = ScreenMode::Gallery;
        g.flight = Some(stale_flight);
        now_ns += 16_000_000;
        host.update_snapshot(Arc::new(stale), now_ns);
        let stored = host.snapshot().expect("stored snapshot");
        assert_eq!(stored.gallery.screen, ScreenMode::Canvas, "ignored snapshot must not leak stale Gallery screen onto state.snapshot");
        assert_eq!(stored.revision, next_rev, "ordinary model updates still apply on Ignore");
        assert_eq!(stored.gallery.flight.as_ref().map(|f| f.serial), Some(5));
        assert!(host.handle_back_gesture(crate::BackGesture::Committed, now_ns + 16_000_000).consumed);
    }

    #[test]
    fn settled_consumed_close_accepts_fresh_capture_and_invalidation_without_replaying_travel() {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let vp = [1280.0, 800.0];
        let mut session = test_session_with_preset(Platform::Gtk, [1280, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::new();
        let mut now_ns = 1_000_000_000u64;
        let k1 = DrawingKey::new(9).unwrap();
        let close_pending = GalleryFlight { capture_pending: true, ..GalleryFlight::new(5, None, Dir::Close, Target::Card(k1), Phase::Adopted) };
        let mut snap = (*gallery_snapshot(&base, GalleryView { screen: ScreenMode::Gallery, texture_gen: 2, flight: Some(close_pending), ..GalleryView::default() })).clone();
        snap.acked_action_seq = 10;
        snap.launch = layer_ui::LaunchView::SETTLED;
        host.update_snapshot(Arc::new(snap.clone()), now_ns);
        prepare_glass(&mut host, true, now_ns);
        for _ in 0..80 {
            now_ns += 16_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);
            if host.is_gallery_settled() { break; }
        }
        assert!(host.is_gallery_settled());

        let fresh_tex = 0xCAFE_0001u64;
        let mut captured = snap.clone();
        Arc::make_mut(&mut captured.gallery).flight = Some(GalleryFlight { whole: Some(fresh_tex), ..GalleryFlight::new(5, None, Dir::Close, Target::Card(k1), Phase::Adopted) });
        now_ns += 16_000_000;
        host.update_snapshot(Arc::new(captured), now_ns);
        assert_eq!(host.snapshot().unwrap().gallery.borrowed_whole(k1), Some(fresh_tex), "settled host must accept fresh capture on consumed close");
        assert!(host.is_gallery_settled(), "accepting fresh capture must not replay travel");

        let mut invalidated = snap;
        let g = Arc::make_mut(&mut invalidated.gallery);
        g.texture_gen = 3;
        g.flight = Some(GalleryFlight::new(5, None, Dir::Close, Target::Card(k1), Phase::Adopted));
        now_ns += 16_000_000;
        host.update_snapshot(Arc::new(invalidated), now_ns);
        assert_eq!(host.snapshot().unwrap().gallery.borrowed_whole(k1), None, "settled host must drop invalidated texture on consumed close");
        assert!(host.is_gallery_settled(), "invalidating consumed close must not replay travel");
    }

    #[test]
    fn flight_retargets_on_breakpoint_resize_180_flip_and_square_turn_with_new_layout() {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let desktop_vp = [1280.0, 800.0];
        let phone_vp = [390.0, 844.0];
        let mut session = test_session_with_preset(Platform::Android, [1280, 800], WorkspacePreset::Painter);
        let _ = session.set_device_class(layer_ui::DeviceClass::Phone);
        let base = apply_host_measurements(&mut session, desktop_vp, 1.0, 1);
        let k1 = DrawingKey::new(11).unwrap();
        let drawing_id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("a.capy").unwrap() };
        let item = GalleryItem::Drawing(GalleryDrawing {
            id: drawing_id.clone(), name: "A".into(), stack: None, canvas_size: Some([1200, 900]),
            modified_ms: 1, bytes: 1, cloud: CloudState::Local, on_this_device: true, open_tab: None,
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });
        let make_view = |screen, flight| GalleryView {
            screen,
            flight,
            active_drawing: (screen == ScreenMode::Canvas).then(|| drawing_id.clone()),
            items: vec![item.clone()],
            ref_keys: Arc::new([(drawing_id.clone(), k1)].into()),
            ..GalleryView::default()
        };

        let mut host = WorkspaceHost::with_platform(Platform::Android);
        let mut now_ns = 1_000_000_000u64;
        let mut gallery_snap = (*gallery_snapshot(&base, make_view(ScreenMode::Gallery, None))).clone();
        gallery_snap.geometry_epoch = 1;
        gallery_snap.launch = layer_ui::LaunchView::SETTLED;
        host.update_snapshot(Arc::new(gallery_snap.clone()), now_ns);
        prepare_glass(&mut host, true, now_ns);
        now_ns += 16_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), now_ns);

        let open_f = GalleryFlight::new(next_test_serial(), None, Dir::Open, Target::Card(k1), Phase::Adopted);
        let mut snap = (*gallery_snapshot(&base, make_view(ScreenMode::Canvas, Some(open_f)))).clone();
        snap.geometry_epoch = 1;
        snap.launch = layer_ui::LaunchView::SETTLED;
        now_ns += 16_000_000;
        host.update_snapshot(Arc::new(snap.clone()), now_ns);
        now_ns += 48_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), now_ns);
        assert!(host.screen_switch().is_animating());

        let mut phone_snap = snap.clone();
        phone_snap.geometry_epoch = 2;
        Arc::make_mut(&mut phone_snap.camera).resize([390, 844]);
        host.update_snapshot(Arc::new(phone_snap), now_ns + 16_000_000);
        let _ = host.build_scene(phone_vp, 1.0, Some(true), now_ns + 16_000_000);
        let target_rect = switch_sample(&host, now_ns + 400_000_000).hero_rect.expect("mid-open hero rect");
        assert!(target_rect.width <= phone_vp[0] + 1.0, "first breakpoint-resize retarget must use new phone layout, got {target_rect:?}");

        let sq_vp = [600.0, 600.0];
        let mut sq_host = WorkspaceHost::with_platform(Platform::Android);
        let mut sq_gallery = gallery_snap;
        Arc::make_mut(&mut sq_gallery.camera).resize([600, 600]);
        sq_host.update_snapshot(Arc::new(sq_gallery), 1_000_000_000);
        prepare_glass(&mut sq_host, true, 1_000_000_000);
        let _ = sq_host.build_scene(sq_vp, 1.0, Some(true), 1_016_000_000);
        let mut sq_snap = snap.clone();
        sq_snap.geometry_epoch = 1;
        Arc::make_mut(&mut sq_snap.camera).resize([600, 600]);
        sq_host.update_snapshot(Arc::new(sq_snap.clone()), 1_032_000_000);
        let _ = sq_host.build_scene(sq_vp, 1.0, Some(true), 1_064_000_000);
        let pre_turn_rect = switch_sample(&sq_host, 1_064_000_000).hero_rect.expect("pre-turn hero");

        let mut sq_rot = sq_snap.clone();
        sq_rot.geometry_epoch = 2;
        sq_rot.applied_quarter_turns = 1;
        Arc::make_mut(&mut sq_rot.camera).resize_rotated([600, 600], 1);
        sq_host.update_snapshot(Arc::new(sq_rot.clone()), 1_080_000_000);
        let _ = sq_host.build_scene(sq_vp, 1.0, Some(true), 1_080_000_000);
        let post_rot = switch_sample(&sq_host, 1_080_000_000).hero_rect.expect("post-rot hero");
        assert_ne!(post_rot, pre_turn_rect, "unchanged-size square 90 deg turn must retarget and remap flight pose");

        let mut closing = crate::host::ClosingDocument { shown: Arc::new(sq_snap.clone()), latest: Arc::new(sq_snap) };
        let mut sq_180 = sq_rot;
        sq_180.geometry_epoch = 3;
        sq_180.applied_quarter_turns = 3;
        sq_180.phone_turn_generation = 4;
        Arc::make_mut(&mut sq_180.camera).resize_rotated([600, 600], 2);
        let overlaid = closing.overlay_live(Arc::new(sq_180));
        assert_eq!(overlaid.geometry_epoch, 3);
        assert_eq!(overlaid.applied_quarter_turns, 3);
        assert_eq!(overlaid.phone_turn_generation, 4);
        assert!((overlaid.camera.rotation - closing.shown.camera.rotation).abs() < 1e-4);
    }

    #[test]
    fn a_close_turned_while_it_waits_shows_the_picture_that_arrives_in_hero_and_glass() {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let vp = [600.0, 600.0];
        let mut session = test_session_with_preset(Platform::Android, [600, 600], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, vp, 1.0, 1);
        let k1 = DrawingKey::new(22).unwrap();
        let drawing_id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("dirty.capy").unwrap() };
        let item = GalleryItem::Drawing(GalleryDrawing {
            id: drawing_id.clone(), name: "Dirty".into(), stack: None, canvas_size: Some([1200, 900]),
            modified_ms: 1, bytes: 1, cloud: CloudState::Local, on_this_device: true, open_tab: None,
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });
        let make_snap = |screen, flight, epoch, turns: u32| {
            let view = GalleryView {
                screen,
                flight,
                active_drawing: (screen == ScreenMode::Canvas).then(|| drawing_id.clone()),
                items: vec![item.clone()],
                ref_keys: Arc::new([(drawing_id.clone(), k1)].into()),
                ..GalleryView::default()
            };
            let mut s = (*gallery_snapshot(&base, view)).clone();
            s.geometry_epoch = epoch;
            s.applied_quarter_turns = (turns % 4) as u8;
            s.launch = layer_ui::LaunchView::SETTLED;
            Arc::make_mut(&mut s.document).document_file.modified = true;
            Arc::make_mut(&mut s.camera).resize_rotated([600, 600], turns);
            Arc::new(s)
        };
        let has_tex = |list: &ctk_scene::DisplayList, id: u64| {
            list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == id))
        };

        let mut host = WorkspaceHost::with_platform(Platform::Android);
        let t0 = 1_000_000_000u64;
        host.update_snapshot(make_snap(ScreenMode::Canvas, None, 1, 0), t0);
        prepare_glass(&mut host, true, t0);
        let _ = host.build_scene(vp, 1.0, Some(true), t0 + 16_000_000);

        let serial = next_test_serial();
        let whole_tex = 9002u64;
        let mut close_f = GalleryFlight::new(serial, None, Dir::Close, Target::Card(k1), Phase::Adopted);
        close_f.capture_pending = true;
        host.update_snapshot(make_snap(ScreenMode::Gallery, Some(close_f.clone()), 1, 0), t0 + 32_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), t0 + 48_000_000);
        host.update_snapshot(make_snap(ScreenMode::Gallery, Some(close_f.clone()), 2, 2), t0 + 64_000_000);
        let turned = host.build_scene(vp, 1.0, Some(true), t0 + 64_000_000);
        assert!(!turned.hides_live_canvas, "the turned canvas stays until its picture arrives");

        (close_f.whole, close_f.capture_pending) = (Some(whole_tex), false);
        host.update_snapshot(make_snap(ScreenMode::Gallery, Some(close_f), 2, 2), t0 + 80_000_000);
        let after_whole = host.build_scene(vp, 1.0, Some(true), t0 + 80_000_000);
        assert!(has_tex(&after_whole.scene.display_list, whole_tex), "the picture must paint in hero after the turn");
        if let Some(still) = after_whole.glass_still.as_ref() {
            assert!(has_tex(&still.scene.display_list, whole_tex), "the picture must paint in glass still");
        }
    }

    #[test]
    fn turn_mid_flight_on_a_phone_preserves_drawn_hero_corners_across_open_close_angles_and_reduced_motion() {
        turn_mid_flight_preserves_drawn_hero_corners([390.0, 844.0], layer_ui::DeviceClass::Phone, false);
    }

    #[test]
    fn turn_mid_flight_with_an_upright_canvas_preserves_drawn_hero_corners_across_open_close_angles_and_reduced_motion() {
        turn_mid_flight_preserves_drawn_hero_corners([800.0, 1180.0], layer_ui::DeviceClass::Tablet, true);
    }

    fn turn_mid_flight_preserves_drawn_hero_corners(portrait: [f32; 2], device: layer_ui::DeviceClass, keep_upright: bool) {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let mut session = test_session_with_preset(Platform::Android, portrait.map(|side| side as u32), WorkspacePreset::Painter);
        let _ = session.set_device_class(device);
        let base = apply_host_measurements(&mut session, portrait, 1.0, 1);
        let k1 = DrawingKey::new(33).unwrap();
        let drawing_id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("turn.capy").unwrap() };
        let item = GalleryItem::Drawing(GalleryDrawing {
            id: drawing_id.clone(), name: "Turn".into(), stack: None, canvas_size: Some([1200, 800]),
            modified_ms: 1, bytes: 1, cloud: CloudState::Local, on_this_device: true, open_tab: None,
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });
        let whole_tex = 7001u64;

        let rect_corners = |rect: ctk_scene::Rect, rot: ctk_scene::Rotation| -> [[f32; 2]; 4] {
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            [
                [rect.x, rect.y],
                [rect.x + rect.width, rect.y],
                [rect.x + rect.width, rect.y + rect.height],
                [rect.x, rect.y + rect.height],
            ]
            .map(|pt| rot.about(pt, center))
        };
        let turn_pt = |[x, y]: [f32; 2], [ow, oh]: [f32; 2], [nw, nh]: [f32; 2], q: u32| -> [f32; 2] {
            let dx = x - ow * 0.5;
            let dy = y - oh * 0.5;
            let (rx, ry) = match q % 4 {
                1 => (dy, -dx),
                2 => (-dx, -dy),
                3 => (-dy, dx),
                _ => (dx, dy),
            };
            [nw * 0.5 + rx, nh * 0.5 + ry]
        };
        let find_tex = |scene: &ctk_scene::SceneTransaction, id: u64| -> Option<(ctk_scene::Rect, ctk_scene::Rotation)> {
            scene.display_list.commands.iter().rev().find_map(|c| match *c {
                ctk_scene::DrawCmd::Image { rect, rotation, texture_id, clip, .. } if texture_id == id => {
                    let visible = if rotation == ctk_scene::Rotation::IDENTITY && let Some(c) = clip.and_then(|id| scene.clips.get(id)) {
                        rect.intersect(c.rect)
                    } else {
                        rect
                    };
                    Some((visible, rotation))
                }
                _ => None,
            })
        };
        let make_snap = |screen, flight: Option<GalleryFlight>, epoch, vp: [u32; 2], view_deg: f32, turn_after: u32, reduced: bool, has_tab: bool| {
            let mut item = item.clone();
            if has_tab && let GalleryItem::Drawing(ref mut d) = item {
                d.open_tab = Some(1);
            }
            let view = GalleryView {
                screen,
                flight,
                active_drawing: (screen == ScreenMode::Canvas).then(|| drawing_id.clone()),
                active_canvas_size: Some([1200, 800]),
                items: vec![item],
                ref_keys: Arc::new([(drawing_id.clone(), k1)].into()),
                ..GalleryView::default()
            };
            let mut s = (*gallery_snapshot(&base, view)).clone();
            s.geometry_epoch = epoch;
            s.launch = layer_ui::LaunchView::SETTLED;
            Arc::make_mut(&mut s.settings).reduced_motion = reduced;
            if turn_after != 0 && keep_upright {
                let mut turn_session = test_session_with_preset(Platform::Android, [portrait[0] as u32, portrait[1] as u32], WorkspacePreset::Painter);
                let _ = turn_session.set_device_class(device);
                turn_session.set_viewport(portrait, [portrait[0] as u32, portrait[1] as u32]).unwrap();
                let mut layout = turn_session.state().workspace.layout.clone();
                layout.keep_canvas_upright = Some(true);
                turn_session.restore_workspace_layout(&layout, layer_ui::LayoutChange::Starting).unwrap();
                let mut start_cam = turn_session.state().camera.opening([1200, 800], s.layout_input.canvas_fit([portrait[0], portrait[1]]));
                if view_deg != 0.0 {
                    let c = [portrait[0] * 0.5, portrait[1] * 0.5];
                    let _ = start_cam.gesture(c, c, 1.0, view_deg.to_radians());
                }
                let start_rot = start_cam.rotation;
                *Arc::make_mut(&mut s.camera) = start_cam.clone();
                let _ = turn_session.dispatch(layer_ui::UiAction::SetRotation { rotation: start_rot });
                let (_, view_turns) = turn_session.set_viewport_rotated([vp[0] as f32, vp[1] as f32], vp, turn_after).unwrap();
                assert_eq!(view_turns, 0, "keep_upright session turn must report 0 view turns");
                let delta = (turn_session.state().camera.rotation - start_rot).rem_euclid(std::f32::consts::TAU);
                assert!(delta < 1e-3 || (std::f32::consts::TAU - delta) < 1e-3, "keep_upright session turn must preserve camera rotation");
                let cam = Arc::make_mut(&mut s.camera);
                *cam = start_cam;
                cam.resize_rotated(vp, view_turns);
                if view_deg == 0.0 && turn_after % 2 == 1 {
                    cam.fit = s.layout_input.canvas_fit([vp[0] as f32, vp[1] as f32]);
                    cam.fit([1200, 800]);
                }
                s.applied_quarter_turns = (view_turns % 4) as u8;
            } else {
                let cam = Arc::make_mut(&mut s.camera);
                *cam = cam.opening([1200, 800], s.layout_input.canvas_fit([portrait[0], portrait[1]]));
                if view_deg != 0.0 {
                    let c = [portrait[0] * 0.5, portrait[1] * 0.5];
                    let _ = cam.gesture(c, c, 1.0, view_deg.to_radians());
                }
                if turn_after != 0 {
                    s.applied_quarter_turns = (turn_after % 4) as u8;
                    cam.resize_rotated(vp, turn_after);
                }
            }
            Arc::new(s)
        };

        for open in [true, false] {
            for turns in [1u32, 2, 3] {
                for view_deg in [0.0f32, 90.0, 180.0, 30.0] {
                    for target_progress in [0.3f32, 0.9] {
                        let next_vp = if turns % 2 == 1 { [portrait[1], portrait[0]] } else { portrait };
                        let next_vp_u = [next_vp[0] as u32, next_vp[1] as u32];
                        let mut host = WorkspaceHost::with_platform(Platform::Android);
                        let mut now_ns = 1_000_000_000u64;
                        let start_screen = if open { ScreenMode::Gallery } else { ScreenMode::Canvas };
                        let has_tab = open && view_deg != 0.0;
                        let start_snap = make_snap(start_screen, None, 1, [portrait[0] as u32, portrait[1] as u32], view_deg, 0, false, has_tab);
                        host.update_snapshot(Arc::clone(&start_snap), now_ns);
                        prepare_glass(&mut host, true, now_ns);
                        now_ns += 16_000_000;
                        let _ = host.build_scene(portrait, 1.0, Some(true), now_ns);

                        let serial = next_test_serial();
                        let mut flight = GalleryFlight::new(serial, None, if open { Dir::Open } else { Dir::Close }, Target::Card(k1), Phase::Adopted);
                        flight.whole = Some(whole_tex);
                        flight.capture_pending = false;
                        let fly_screen = if open { ScreenMode::Canvas } else { ScreenMode::Gallery };
                        let fly_snap = make_snap(fly_screen, Some(flight.clone()), 1, [portrait[0] as u32, portrait[1] as u32], view_deg, 0, false, has_tab);
                        now_ns += 16_000_000;
                        host.update_snapshot(Arc::clone(&fly_snap), now_ns);
                        let mut pre_built = host.build_scene(portrait, 1.0, Some(true), now_ns);
                        for _ in 0..80 {
                            let p = switch_sample(&host, now_ns).hero_progress;
                            let reached = if open { p <= target_progress } else { p >= target_progress };
                            if reached { break; }
                            now_ns += 8_000_000;
                            pre_built = host.build_scene(portrait, 1.0, Some(true), now_ns);
                        }
                        assert!(host.screen_switch().is_animating(), "case keep={keep_upright} open={open} turns={turns} deg={view_deg} prog={target_progress}: must still be animating");
                        let hero_corners = |scene: &ctk_scene::SceneTransaction, label: &str| {
                            let (rect, rotation) = find_tex(scene, whole_tex)
                                .unwrap_or_else(|| panic!("missing {label} hero keep={keep_upright} open={open} turns={turns} deg={view_deg} prog={target_progress}"));
                            rect_corners(rect, rotation)
                        };
                        let pre_corners = hero_corners(&pre_built.scene, "pre-turn");
                        let view_turns = if keep_upright { 0 } else { turns };
                        let expected = pre_corners.map(|pt| turn_pt(pt, portrait, next_vp, view_turns));

                        let turned_snap = make_snap(fly_screen, Some(flight), 2, next_vp_u, view_deg, turns, false, has_tab);
                        host.update_snapshot(Arc::clone(&turned_snap), now_ns);
                        let post_built = host.build_scene(next_vp, 1.0, Some(true), now_ns);
                        let got = hero_corners(&post_built.scene, "post-turn");
                        let max_err = expected.iter().zip(got.iter())
                            .map(|(e, g)| (e[0] - g[0]).hypot(e[1] - g[1]))
                            .fold(0.0f32, f32::max);
                        assert!(
                            max_err <= 1.0,
                            "keep={keep_upright} open={open} turns={turns} deg={view_deg} prog={target_progress}: corner jump {max_err:.2}px > 1px (expected={expected:?}, got={got:?})",
                        );
                    }
                }
            }
        }

        let next_vp = [portrait[1], portrait[0]];
        let mut rhost = WorkspaceHost::with_platform(Platform::Android);
        let t0 = 1_000_000_000u64;
        rhost.update_snapshot(make_snap(ScreenMode::Gallery, None, 1, [portrait[0] as u32, portrait[1] as u32], 30.0, 0, true, true), t0);
        prepare_glass(&mut rhost, true, t0);
        let _ = rhost.build_scene(portrait, 1.0, Some(true), t0 + 16_000_000);
        let mut rf = GalleryFlight::new(next_test_serial(), None, Dir::Open, Target::Card(k1), Phase::Adopted);
        rf.whole = Some(whole_tex);
        rhost.update_snapshot(make_snap(ScreenMode::Canvas, Some(rf.clone()), 1, [portrait[0] as u32, portrait[1] as u32], 30.0, 0, true, true), t0 + 32_000_000);
        let _ = rhost.build_scene(portrait, 1.0, Some(true), t0 + 64_000_000);
        let r_turned = make_snap(ScreenMode::Canvas, Some(rf), 2, [next_vp[0] as u32, next_vp[1] as u32], 30.0, 1, true, true);
        rhost.update_snapshot(Arc::clone(&r_turned), t0 + 80_000_000);
        let r_built = rhost.build_scene(next_vp, 1.0, Some(true), t0 + 80_000_000);
        let (r_rect, r_rot) = find_tex(&r_built.scene, whole_tex).expect("reduced motion hero");
        let end_bounds = layer_ui_kit::components::gallery::canvas_hero_bounds(
            ctk_scene::Rect::from_size(next_vp),
            next_vp,
            1.0,
            Some([1200, 800]),
            Some(&r_turned.camera),
        );
        let (end_rect, end_deg) = end_bounds.rotated_paper.expect("turned 30 deg rotated_paper");
        let got_r = rect_corners(r_rect, r_rot);
        let want_r = rect_corners(end_rect, ctk_scene::Rotation::degrees(end_deg));
        let r_err = want_r.iter().zip(got_r.iter()).map(|(e, g)| (e[0] - g[0]).hypot(e[1] - g[1])).fold(0.0f32, f32::max);
        assert!(r_err <= 1.0, "keep={keep_upright}: reduced motion must jump straight to new end pose, err={r_err:.2}px");
    }

    #[test]
    fn coalesced_close_and_turn_rotates_departing_camera_instead_of_stamping_stale_basis() {
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let portrait = [390.0f32, 844.0];
        let landscape = [844.0f32, 390.0];
        let mut session = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Painter);
        let _ = session.set_device_class(layer_ui::DeviceClass::Phone);
        let base = apply_host_measurements(&mut session, portrait, 1.0, 1);
        let k1 = DrawingKey::new(44).unwrap();
        let drawing_id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("close-turn.capy").unwrap() };
        let item = GalleryItem::Drawing(GalleryDrawing {
            id: drawing_id.clone(), name: "CloseTurn".into(), stack: None, canvas_size: Some([1200, 800]),
            modified_ms: 1, bytes: 1, cloud: CloudState::Local, on_this_device: true, open_tab: None,
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });

        let mut host = WorkspaceHost::with_platform(Platform::Android);
        let t0 = 1_000_000_000u64;
        let open_view = GalleryView {
            screen: ScreenMode::Canvas,
            flight: None,
            active_drawing: Some(drawing_id.clone()),
            active_canvas_size: Some([1200, 800]),
            items: vec![item.clone()],
            ref_keys: Arc::new([(drawing_id.clone(), k1)].into()),
            ..GalleryView::default()
        };
        let mut s1 = (*gallery_snapshot(&base, open_view)).clone();
        s1.geometry_epoch = 1;
        s1.launch = layer_ui::LaunchView::SETTLED;
        let cam1 = Arc::make_mut(&mut s1.camera);
        *cam1 = cam1.opening([1200, 800], s1.layout_input.canvas_fit(portrait));
        let pre_rot = cam1.rotation;
        host.update_snapshot(Arc::new(s1.clone()), t0);
        prepare_glass(&mut host, true, t0);
        let _ = host.build_scene(portrait, 1.0, Some(true), t0 + 16_000_000);

        let mut close_f = GalleryFlight::new(next_test_serial(), None, Dir::Close, Target::Card(k1), Phase::Adopted);
        close_f.whole = Some(8001);
        let close_view = GalleryView {
            screen: ScreenMode::Gallery,
            flight: Some(close_f),
            active_drawing: None,
            items: vec![item],
            ref_keys: Arc::new([(drawing_id, k1)].into()),
            ..GalleryView::default()
        };
        let mut s2 = (*gallery_snapshot(&base, close_view)).clone();
        s2.geometry_epoch = 2;
        s2.applied_quarter_turns = 1;
        s2.launch = layer_ui::LaunchView::SETTLED;
        let c = [portrait[0] * 0.5, portrait[1] * 0.5];
        let _ = Arc::make_mut(&mut s2.camera).gesture(c, c, 1.0, 5.0f32.to_radians());
        Arc::make_mut(&mut s2.camera).resize_rotated([844, 390], 1);
        host.update_snapshot(Arc::new(s2.clone()), t0 + 32_000_000);
        let _ = host.build_scene(landscape, 1.0, Some(true), t0 + 32_000_000);

        let snap_rot = {
            let snap = host.snapshot().expect("departing snapshot");
            assert_eq!(snap.geometry_epoch, 2);
            assert_eq!(snap.applied_quarter_turns, 1);
            assert_eq!(snap.camera.viewport, [844, 390], "coalesced close+turn must resize departing camera");
            let delta = (snap.camera.rotation - (pre_rot - std::f32::consts::FRAC_PI_2)).rem_euclid(std::f32::consts::TAU);
            assert!(delta < 1e-3 || (std::f32::consts::TAU - delta) < 1e-3, "coalesced close+turn+gesture must rotate departing camera by 90 deg, got {}", snap.camera.rotation);
            snap.camera.rotation
        };

        let mut s3 = s2.clone();
        s3.geometry_epoch = 3;
        let c3 = [landscape[0] * 0.5, landscape[1] * 0.5];
        let _ = Arc::make_mut(&mut s3.camera).gesture(c3, c3, 1.0, std::f32::consts::FRAC_PI_2);
        Arc::make_mut(&mut s3.camera).resize([800, 390]);
        host.update_snapshot(Arc::new(s3), t0 + 48_000_000);
        let snap3 = host.snapshot().expect("resized departing snapshot");
        assert_eq!(snap3.camera.viewport, [800, 390]);
        assert!((snap3.camera.rotation - snap_rot).abs() < 1e-3, "90 deg gesture plus resize without turn must not invent a turn");

        let mut up_host = WorkspaceHost::with_platform(Platform::Android);
        up_host.update_snapshot(Arc::new(s1.clone()), t0);
        prepare_glass(&mut up_host, true, t0);
        let _ = up_host.build_scene(portrait, 1.0, Some(true), t0 + 16_000_000);
        let mut s2_up = s2;
        s2_up.applied_quarter_turns = 0;
        let mut s2_cam = s1.camera.as_ref().clone();
        s2_cam.resize_rotated([844, 390], 0);
        *Arc::make_mut(&mut s2_up.camera) = s2_cam;
        up_host.update_snapshot(Arc::new(s2_up), t0 + 32_000_000);
        let _ = up_host.build_scene(landscape, 1.0, Some(true), t0 + 32_000_000);
        let snap_up = up_host.snapshot().expect("upright departing snapshot");
        assert_eq!(snap_up.geometry_epoch, 2);
        assert_eq!(snap_up.applied_quarter_turns, 0);
        assert_eq!(snap_up.camera.viewport, [844, 390]);
        assert!((snap_up.camera.rotation - pre_rot).abs() < 1e-3, "keep_canvas_upright coalesced close+turn must not rotate departing camera");
    }

    #[test]
    fn turn_mid_flight_with_changed_footprint_scale_and_adoption_preserves_centred_physical_corners() {
        use crate::tests::OutcomeActions;
        use layer_ui::gallery::{GalleryFlight, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target};
        let portrait = [411.0f32, 674.0];
        let landscape = [786.0f32, 275.0];
        let mut session = test_session_with_preset(Platform::Android, [411, 674], WorkspacePreset::Painter);
        let _ = session.set_device_class(layer_ui::DeviceClass::Phone);
        let base = apply_host_measurements(&mut session, portrait, 1.0, 1);
        let k_a = DrawingKey::new(51).unwrap();
        let k_b = DrawingKey::new(52).unwrap();
        let ref_a = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("alpha.capy").unwrap() };
        let ref_b = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("beta.capy").unwrap() };
        let item_a = GalleryItem::Drawing(GalleryDrawing {
            id: ref_a.clone(), name: "Alpha".into(), stack: None, canvas_size: Some([1200, 800]),
            modified_ms: 1, bytes: 1, cloud: CloudState::Local, on_this_device: true, open_tab: Some(1),
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });
        let item_b = GalleryItem::Drawing(GalleryDrawing {
            id: ref_b.clone(), name: "Beta".into(), stack: None, canvas_size: Some([900, 1200]),
            modified_ms: 2, bytes: 2, cloud: CloudState::Local, on_this_device: true, open_tab: None,
            deleted_ms: None, original_stack: None, has_import_report: false, has_import_notes: false, importing: false,
        });
        let tex_a = 8101u64;
        let tex_b = 8102u64;

        let rect_corners = |rect: ctk_scene::Rect, rot: ctk_scene::Rotation| -> [[f32; 2]; 4] {
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            [
                [rect.x, rect.y],
                [rect.x + rect.width, rect.y],
                [rect.x + rect.width, rect.y + rect.height],
                [rect.x, rect.y + rect.height],
            ]
            .map(|pt| rot.about(pt, center))
        };
        let centred_phys = |pt: [f32; 2], vp: [f32; 2], scale: f32| -> [f32; 2] {
            [(pt[0] - vp[0] * 0.5) * scale, (pt[1] - vp[1] * 0.5) * scale]
        };
        let turn_phys = |[x, y]: [f32; 2], q: u32| -> [f32; 2] {
            match q % 4 {
                1 => [y, -x],
                2 => [-x, -y],
                3 => [-y, x],
                _ => [x, y],
            }
        };
        let find_tex = |scene: &ctk_scene::SceneTransaction, id: u64| -> Option<(ctk_scene::Rect, ctk_scene::Rotation)> {
            scene.display_list.commands.iter().rev().find_map(|c| match *c {
                ctk_scene::DrawCmd::Image { rect, rotation, texture_id, clip, .. } if texture_id == id => {
                    let visible = if rotation == ctk_scene::Rotation::IDENTITY && let Some(c) = clip.and_then(|cid| scene.clips.get(cid)) {
                        rect.intersect(c.rect)
                    } else {
                        rect
                    };
                    Some((visible, rotation))
                }
                _ => None,
            })
        };
        let assert_corners_match = |label: &str, expected: [[f32; 2]; 4], got: [[f32; 2]; 4], tol: f32| {
            for (corner, (e, g)) in expected.iter().zip(got.iter()).enumerate() {
                let err = (e[0] - g[0]).hypot(e[1] - g[1]);
                assert!(
                    err <= tol,
                    "{label}: corner {corner} jumped {err:.2}px > {tol:.2}px (expected={e:?}, got={g:?})",
                );
            }
        };

        let make_snap = |screen, active: Option<&GalleryRef>, doc_size: [u32; 2], flight: Option<GalleryFlight>, epoch: u64, ack: u64, vp: [f32; 2], scale: f32, next_vp: [f32; 2], next_scale: f32, turn_after: u32| {
            let mut items = vec![item_a.clone(), item_b.clone()];
            if active == Some(&ref_b) && let GalleryItem::Drawing(ref mut d) = items[1] {
                d.open_tab = Some(2);
            }
            let view = GalleryView {
                screen,
                flight,
                active_drawing: active.cloned(),
                active_canvas_size: Some(doc_size),
                items,
                ref_keys: Arc::new([(ref_a.clone(), k_a), (ref_b.clone(), k_b)].into()),
                ..GalleryView::default()
            };
            let mut s = (*gallery_snapshot(&base, view)).clone();
            s.geometry_epoch = epoch;
            s.acked_action_seq = ack;
            s.launch = layer_ui::LaunchView::SETTLED;
            let cam = Arc::make_mut(&mut s.camera);
            cam.viewport = [(vp[0] * scale).round() as u32, (vp[1] * scale).round() as u32];
            cam.work_area = [0.0, 0.0, cam.viewport[0] as f32, cam.viewport[1] as f32];
            *cam = cam.opening(doc_size, s.layout_input.canvas_fit(vp));
            if turn_after != 0 {
                s.applied_quarter_turns = (turn_after % 4) as u8;
                let next_phys = [(next_vp[0] * next_scale).round() as u32, (next_vp[1] * next_scale).round() as u32];
                cam.resize_rotated(next_phys, turn_after);
            }
            Arc::new(s)
        };

        let cases = [
            ("browser open q1", true, portrait, 1.0f32, landscape, 1.0f32, 1u32),
            ("browser close q1", false, portrait, 1.0, landscape, 1.0, 1),
            ("browser open q3", true, portrait, 1.0, landscape, 1.0, 3),
            ("browser close q3", false, portrait, 1.0, landscape, 1.0, 3),
            ("scale open q1", true, portrait, 2.0, landscape, 3.0, 1),
            ("scale close q1", false, portrait, 2.0, landscape, 3.0, 1),
            ("q2 resize open", true, portrait, 1.0, [520.0, 600.0], 1.0, 2),
            ("q2 resize close", false, portrait, 1.0, [520.0, 600.0], 1.0, 2),
        ];

        let arrivals = ["size with turn", "size first", "turn first"];
        for ((case, open, vp0, sc0, vp1, sc1, turns), arrival) in cases.into_iter().flat_map(|case| arrivals.map(|arrival| (case, arrival))) {
            let label = &format!("{case}, {arrival}");
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            let mut now_ns = 1_000_000_000u64;
            let start_screen = if open { ScreenMode::Gallery } else { ScreenMode::Canvas };
            let start_snap = make_snap(start_screen, Some(&ref_a), [1200, 800], None, 1, 0, vp0, sc0, vp0, sc0, 0);
            host.update_snapshot(start_snap, now_ns);
            prepare_glass(&mut host, true, now_ns);
            now_ns += 16_000_000;
            let _ = host.build_scene(vp0, sc0, Some(true), now_ns);

            let serial = next_test_serial();
            let mut flight = GalleryFlight::new(serial, None, if open { Dir::Open } else { Dir::Close }, Target::Card(k_a), Phase::Adopted);
            flight.whole = Some(tex_a);
            flight.capture_pending = false;
            let fly_screen = if open { ScreenMode::Canvas } else { ScreenMode::Gallery };
            let fly_snap = make_snap(fly_screen, Some(&ref_a), [1200, 800], Some(flight.clone()), 1, 0, vp0, sc0, vp0, sc0, 0);
            now_ns += 16_000_000;
            host.update_snapshot(fly_snap, now_ns);
            let mut pre_built = host.build_scene(vp0, sc0, Some(true), now_ns);
            for _ in 0..80 {
                let p = switch_sample(&host, now_ns).hero_progress;
                if (open && p <= 0.45) || (!open && p >= 0.45) { break; }
                now_ns += 8_000_000;
                pre_built = host.build_scene(vp0, sc0, Some(true), now_ns);
            }
            assert!(host.screen_switch().is_animating(), "{label}: must still animate before turn");
            let (pre_rect, pre_rot) = find_tex(&pre_built.scene, tex_a).unwrap_or_else(|| panic!("{label}: missing pre-turn hero"));
            let expected = rect_corners(pre_rect, pre_rot)
                .map(|pt| turn_phys(centred_phys(pt, vp0, sc0), turns));

            let turned_snap = make_snap(fly_screen, Some(&ref_a), [1200, 800], Some(flight.clone()), 2, 0, vp0, sc0, vp1, sc1, turns);
            if arrival == "size first" {
                let _ = host.build_scene(vp1, sc1, Some(true), now_ns);
            }
            host.update_snapshot(turned_snap, now_ns);
            if arrival == "turn first" {
                let _ = host.build_scene(vp0, sc0, Some(true), now_ns);
            }
            let post_built = host.build_scene(vp1, sc1, Some(true), now_ns);
            let (post_rect, post_rot) = find_tex(&post_built.scene, tex_a).unwrap_or_else(|| panic!("{label}: missing post-turn hero"));
            let got = rect_corners(post_rect, post_rot).map(|pt| centred_phys(pt, vp1, sc1));
            assert_corners_match(label, expected, got, 1.5 * sc1);

            if open {
                let mut ready_flight = flight;
                ready_flight.ready = true;
                let ready_snap = make_snap(fly_screen, Some(&ref_a), [1200, 800], Some(ready_flight), 2, 0, vp0, sc0, vp1, sc1, turns);
                host.update_snapshot(ready_snap, now_ns + 500_000_000);
            }
            let _ = host.build_scene(vp1, sc1, Some(true), now_ns + 2_000_000_000);
            let settled = host.build_scene(vp1, sc1, Some(true), now_ns + 3_000_000_000);
            assert!(!host.screen_switch().is_animating(), "{label}: must settle after turn");
            let want_target = if open { ctk::ScreenTarget::Primary } else { ctk::ScreenTarget::Secondary };
            assert_eq!(host.screen_switch().target(), want_target, "{label}: settled target");
            assert_eq!(settled.hides_live_canvas, !open, "{label}: settled live canvas visibility");
        }

        let mut adopt_host = WorkspaceHost::with_platform(Platform::Android);
        let mut now_ns = 1_000_000_000u64;
        let gallery_snap = make_snap(ScreenMode::Gallery, Some(&ref_a), [1200, 800], None, 1, 0, portrait, 1.0, portrait, 1.0, 0);
        adopt_host.update_snapshot(gallery_snap, now_ns);
        adopt_host.set_gallery_thumb(super::gallery_thumb_key(&ref_b), ctk::hash_key((2u64, 2u64)), tex_b, [900, 1200]);
        prepare_glass(&mut adopt_host, true, now_ns);
        now_ns += 16_000_000;
        let _ = adopt_host.build_scene(portrait, 1.0, Some(true), now_ns);

        let tile_b = gallery_part_rect(&adopt_host, item_part(&adopt_host, 1));
        now_ns += 16_000_000;
        let click_out = adopt_host.pointer_click(rect_center(tile_b), portrait, now_ns);
        let open_action = click_out.ui_actions().find(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { .. } })).cloned().expect("click emits OpenDrawing");
        let dispatch_seq = adopt_host.next_action_seq();
        adopt_host.bind_gallery_dispatch_seq(&open_action, dispatch_seq);
        assert_eq!(adopt_host.screen_switch().hero_key(), Some(k_b.get()), "pending flight started for B");

        now_ns += 48_000_000;
        let pre_adopt = adopt_host.build_scene(portrait, 1.0, Some(true), now_ns);
        assert!(adopt_host.screen_switch().is_animating(), "pending B flight must animate");
        let (pre_b_rect, pre_b_rot) = find_tex(&pre_adopt.scene, tex_b).expect("pending B hero texture");
        let expected_b = rect_corners(pre_b_rect, pre_b_rot)
            .map(|pt| turn_phys(centred_phys(pt, portrait, 1.0), 1));

        let serial_b = next_test_serial();
        let mut adopted_flight = GalleryFlight::new(serial_b, Some(dispatch_seq), Dir::Open, Target::Card(k_b), Phase::Adopted);
        adopted_flight.whole = Some(tex_b);
        let adopted_snap = make_snap(ScreenMode::Canvas, Some(&ref_b), [900, 1200], Some(adopted_flight.clone()), 2, dispatch_seq, portrait, 1.0, landscape, 1.0, 1);
        adopt_host.update_snapshot(adopted_snap, now_ns);
        let post_adopt = adopt_host.build_scene(landscape, 1.0, Some(true), now_ns);
        let (post_b_rect, post_b_rot) = find_tex(&post_adopt.scene, tex_b).expect("adopted B hero texture after turn");
        let got_b = rect_corners(post_b_rect, post_b_rot).map(|pt| centred_phys(pt, landscape, 1.0));
        assert_corners_match("pending->adopted + q1", expected_b, got_b, 1.5);

        adopted_flight.ready = true;
        let settled_b_snap = make_snap(ScreenMode::Canvas, Some(&ref_b), [900, 1200], Some(adopted_flight), 2, dispatch_seq, portrait, 1.0, landscape, 1.0, 1);
        adopt_host.update_snapshot(settled_b_snap, now_ns + 500_000_000);
        let _ = adopt_host.build_scene(landscape, 1.0, Some(true), now_ns + 2_000_000_000);
        let final_b = adopt_host.build_scene(landscape, 1.0, Some(true), now_ns + 3_000_000_000);
        assert!(!adopt_host.screen_switch().is_animating(), "adopted B must settle");
        assert_eq!(adopt_host.screen_switch().target(), ctk::ScreenTarget::Primary);
        assert!(!final_b.hides_live_canvas);

        let mut fresh_host = WorkspaceHost::with_platform(Platform::Android);
        let t0 = 1_000_000_000u64;
        let canvas_snap = make_snap(ScreenMode::Canvas, Some(&ref_a), [1200, 800], None, 1, 0, portrait, 1.0, portrait, 1.0, 0);
        fresh_host.update_snapshot(canvas_snap, t0);
        prepare_glass(&mut fresh_host, true, t0);
        let _ = fresh_host.build_scene(portrait, 1.0, Some(true), t0 + 16_000_000);
        let fresh_seq = fresh_host.next_action_seq();
        let mut fresh_close = GalleryFlight::new(next_test_serial(), Some(fresh_seq), Dir::Close, Target::Card(k_a), Phase::Adopted);
        fresh_close.whole = Some(tex_a);
        let fresh_snap = make_snap(ScreenMode::Gallery, None, [1200, 800], Some(fresh_close), 2, fresh_seq, portrait, 1.0, landscape, 1.0, 1);
        fresh_host.update_snapshot(Arc::clone(&fresh_snap), t0 + 32_000_000);
        let fresh_built = fresh_host.build_scene(landscape, 1.0, Some(true), t0 + 32_000_000);
        let (fresh_rect, fresh_rot) = find_tex(&fresh_built.scene, tex_a).expect("fresh coalesced close+turn hero");
        let want_bounds = layer_ui_kit::components::gallery::canvas_hero_bounds(
            ctk_scene::Rect::from_size(landscape),
            landscape,
            1.0,
            Some([1200, 800]),
            Some(&fresh_snap.camera),
        );
        let (want_rect, want_deg) = want_bounds.rotated_paper.expect("turned landscape canvas bounds");
        assert_corners_match(
            "fresh close + q1 must not double-rotate",
            rect_corners(want_rect, ctk_scene::Rotation::degrees(want_deg)),
            rect_corners(fresh_rect, fresh_rot),
            2.0,
        );
    }

    #[test]
    fn early_back_and_escape_during_pending_open_reverse_smoothly_from_root_and_stack() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let viewport = [1200.0_f32, 800.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let alpha = sample_ref("Alpha");
        let beta = sample_ref("Beta");
        let t0 = 1_000_000_000u64;
        let tap_at = t0 + 500_000_000;
        let frame = |ms: u64| tap_at + ms * 1_000_000;

        for route in [GalleryRoute::Root, GalleryRoute::Stack { name: "Album".into() }] {
            let mut alpha_item = sample_drawing("Alpha", false, false);
            let mut beta_item = sample_drawing("Beta", false, false);
            if let GalleryRoute::Stack { ref name } = route {
                if let GalleryItem::Drawing(d) = &mut alpha_item { d.stack = Some(name.clone()); }
                if let GalleryItem::Drawing(d) = &mut beta_item { d.stack = Some(name.clone()); }
            }
            let gallery = GalleryView {
                screen: ScreenMode::Gallery,
                route: route.clone(),
                items: vec![alpha_item, beta_item],
                ..GalleryView::default()
            };
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(gallery_snapshot(&base, gallery), 0);
            let _ = host.build_scene(viewport, 1.0, Some(true), t0);
            let tile_a = gallery_part_rect(&host, item_part(&host, 0));
            let tile_b = gallery_part_rect(&host, item_part(&host, 1));
            let open_out = host.pointer_click(rect_center(tile_a), viewport, tap_at);
            assert_eq!(gallery_actions(&open_out.ops), vec![GalleryAction::OpenDrawing { target: alpha.clone() }]);
            let _ = host.build_scene(viewport, 1.0, Some(true), frame(48));
            assert!(host.back_navigable(), "{route:?}: Back must not leave the app while opening");
            let mid_rect = switch_sample(&host, frame(64)).hero_rect.expect("mid-open hero rect");
            assert!(mid_rect.width > tile_a.width + 20.0);

            let back = host.handle_back_gesture(crate::host::BackGesture::Committed, frame(64));
            assert!(back.consumed, "{route:?}: Back during pending open must be consumed");
            assert_eq!(
                gallery_actions(&back.ops),
                vec![GalleryAction::OpenScreen],
                "{route:?}: Back during pending open must return to Gallery, never LeaveStack or app exit"
            );
            assert_eq!(host.screen_switch().target(), ctk::ScreenTarget::Secondary);
            assert!(host.screen_switch().is_animating(), "{route:?}: reversal must animate smoothly, not cut");
            let reversed_rect = switch_sample(&host, frame(64)).hero_rect.expect("reversed hero rect");
            assert!((reversed_rect.width - mid_rect.width).abs() < 1.5, "{route:?}: reversal turns round in place");
            let _ = host.build_scene(viewport, 1.0, Some(true), frame(144));
            let shrinking = switch_sample(&host, frame(144)).hero_rect.expect("shrinking hero rect");
            assert!(
                shrinking.width < mid_rect.width && shrinking.width > tile_a.width,
                "{route:?}: after turnaround must glide back toward tile: mid={mid_rect:?} later={shrinking:?} tile={tile_a:?}"
            );

            if matches!(route, GalleryRoute::Root) {
                let second = host.pointer_click(rect_center(tile_b), viewport, frame(160));
                assert_eq!(gallery_actions(&second.ops), vec![GalleryAction::OpenDrawing { target: beta.clone() }]);
                assert_eq!(host.screen_switch().target(), ctk::ScreenTarget::Primary);
                assert_eq!(host.screen_switch().hero_key(), Some(test_drawing_key(&beta).get()));
            }
        }

        let gallery = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)],
            ..GalleryView::default()
        };
        let mut esc_host = WorkspaceHost::with_platform(Platform::Gtk);
        esc_host.update_snapshot(gallery_snapshot(&base, gallery), 0);
        let _ = esc_host.build_scene(viewport, 1.0, Some(true), t0);
        let tile_a = gallery_part_rect(&esc_host, item_part(&esc_host, 0));
        let _ = esc_host.pointer_click(rect_center(tile_a), viewport, tap_at);
        let _ = esc_host.build_scene(viewport, 1.0, Some(true), frame(48));
        let esc = esc_host.key_event(&key(KEYSYM_ESCAPE), frame(64));
        assert!(esc.consumed, "Escape during pending open must be consumed");
        assert_eq!(gallery_actions(&esc.ops), vec![GalleryAction::OpenScreen]);
        assert_eq!(esc_host.screen_switch().target(), ctk::ScreenTarget::Secondary);
        assert!(esc_host.screen_switch().is_animating());

        let mut settled_canvas = WorkspaceHost::with_platform(Platform::Gtk);
        settled_canvas.update_snapshot(gallery_snapshot(&base, GalleryView {
            screen: ScreenMode::Canvas,
            route: GalleryRoute::Root,
            items: vec![sample_drawing("Alpha", true, false)],
            active_drawing: Some(alpha),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..GalleryView::default()
        }), 0);
        let _ = settled_canvas.build_scene(viewport, 1.0, Some(true), t0);
        let settled_esc = settled_canvas.key_event(&key(KEYSYM_ESCAPE), t0 + 16_000_000);
        assert!(gallery_actions(&settled_esc.ops).is_empty(), "Escape on a settled drawing must not leave the drawing");
    }

    #[test]
    fn gallery_button_during_pending_open_and_around_adoption_returns_smoothly() {
        use crate::tests::OutcomeActions;
        layer_ui_kit::CapyTheme::install_ui_font();
        for (label, platform, viewport, scale) in [
            ("header", Platform::Gtk, [1200.0_f32, 800.0_f32], 1.0_f32),
            ("phone", Platform::Android, [390.0_f32, 844.0_f32], 2.0_f32),
        ] {
            let phys = [(viewport[0] * scale) as u32, (viewport[1] * scale) as u32];
            let mut session = test_session_with_preset(platform, phys, WorkspacePreset::Painter);
            let base = apply_host_measurements(&mut session, viewport, scale, 1);
            let mut adopted_session = test_session_with_preset(platform, phys, WorkspacePreset::Painter);
            adopted_session.inherit_window_and_tools(&session).unwrap();
            let adopted_base = apply_host_measurements(&mut adopted_session, viewport, scale, 2);

            let alpha = sample_ref("Alpha");
            let beta = sample_ref("Beta");
            let items = vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", false, false)];
            let gallery_view = GalleryView {
                screen: ScreenMode::Gallery,
                route: GalleryRoute::Root,
                items: items.clone(),
                ..GalleryView::default()
            };
            let find_gallery_button = |host: &WorkspaceHost| -> ctk_scene::Rect {
                if platform == Platform::Android {
                    let snap = host.snapshot().unwrap();
                    let tile_id = snap.phone_bar.as_deref().unwrap().tiles.iter()
                        .find(|t| t.kind == layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Gallery }))
                        .expect("phone Gallery tile").id;
                    host.latest_layout().hits.iter()
                        .find_map(|(r, h)| (host.latest_layout().parts.phone(*h) == Some(layer_ui_kit::components::header::phone::PhonePart::Tile(tile_id))).then_some(*r))
                        .expect("phone Gallery button rect")
                } else {
                    host.target_rect(crate::TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::Gallery }))
                        .expect("header Gallery button rect")
                }
            };

            let t0 = 1_000_000_000u64;
            let tap_at = t0 + 500_000_000;
            let frame = |ms: u64| tap_at + ms * 1_000_000;

            let mut pending_host = WorkspaceHost::with_platform(platform);
            pending_host.update_snapshot(gallery_snapshot(&base, gallery_view.clone()), 0);
            let _ = pending_host.build_scene(viewport, scale, Some(true), t0);
            let tile_a = gallery_part_rect(&pending_host, item_part(&pending_host, 0));
            let _ = pending_host.pointer_click(rect_center(tile_a), viewport, tap_at);
            let _ = pending_host.build_scene(viewport, scale, Some(true), frame(48));
            let btn = find_gallery_button(&pending_host);
            let mid_rect = switch_sample(&pending_host, frame(64)).hero_rect.expect("pending mid hero rect");
            let click = pending_host.pointer_click(rect_center(btn), viewport, frame(64));
            assert_eq!(gallery_actions(&click.ops), vec![GalleryAction::OpenScreen], "{label}: button during pending open must emit OpenScreen");
            assert_eq!(pending_host.screen_switch().target(), ctk::ScreenTarget::Secondary, "{label}: button during pending open reverses to Gallery");
            assert!(pending_host.screen_switch().is_animating(), "{label}: button reversal animates smoothly");
            let rev_rect = switch_sample(&pending_host, frame(64)).hero_rect.expect("reversed hero rect");
            assert!((rev_rect.width - mid_rect.width).abs() < 1.5, "{label}: button turns round in place");

            let mut straddle_host = WorkspaceHost::with_platform(platform);
            straddle_host.update_snapshot(gallery_snapshot(&base, gallery_view.clone()), 0);
            let _ = straddle_host.build_scene(viewport, scale, Some(true), t0);
            let tile_a = gallery_part_rect(&straddle_host, item_part(&straddle_host, 0));
            let open_out = straddle_host.pointer_click(rect_center(tile_a), viewport, tap_at);
            let open_action = open_out.into_ui_actions().find(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { .. } })).unwrap();
            let open_seq = straddle_host.next_action_seq();
            straddle_host.bind_gallery_dispatch_seq(&open_action, open_seq);
            let _ = straddle_host.build_scene(viewport, scale, Some(true), frame(48));
            straddle_host.record_submitted_scene(2);
            straddle_host.ack_scene_presented(2);
            let btn = find_gallery_button(&straddle_host);
            let down = straddle_host.dispatch_pointer_for_scene(
                ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, rect_center(btn), viewport, frame(60)),
                2,
                None,
            );
            assert!(down.consumed, "{label}: Down on Gallery button before adoption");

            let alpha_key = straddle_host.snapshot().unwrap().gallery.key_for(&alpha).unwrap();
            let mut adopt = (*gallery_snapshot(&adopted_base, GalleryView {
                screen: ScreenMode::Canvas,
                route: GalleryRoute::Root,
                items: vec![sample_drawing("Alpha", true, false), sample_drawing("Beta", false, false)],
                active_drawing: Some(alpha.clone()),
                active_canvas_size: Some([1920, 1080]),
                can_return_to_canvas: true,
                flight: Some(layer_ui::gallery::GalleryFlight {
                    serial: next_test_serial(),
                    dispatch_seq: Some(open_seq),
                    direction: GalleryFlightDirection::Open,
                    target: GalleryFlightTarget::Card(alpha_key),
                    phase: GalleryFlightPhase::Adopted,
                    whole: None,
                    capture_pending: false,
                    canvas_size: Some([1920, 1080]),
                    paper_color: None,
                    instance: Some(2),
                    ready: false,
                    interrupted: false,
                }),
                ..GalleryView::default()
            })).clone();
            adopt.acked_action_seq = adopted_base.acked_action_seq.max(open_seq);
            straddle_host.update_snapshot(Arc::new(adopt), frame(70));
            let _ = straddle_host.build_scene(viewport, scale, Some(true), frame(70));
            let up = straddle_host.dispatch_pointer_for_scene(
                ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, rect_center(btn), viewport, frame(80)),
                2,
                None,
            );
            assert_eq!(
                gallery_actions(&up.ops),
                vec![GalleryAction::OpenScreen],
                "{label}: Gallery button straddling adoption must not be dropped by stale ControlRef"
            );
            assert_eq!(straddle_host.screen_switch().target(), ctk::ScreenTarget::Secondary);
            assert!(straddle_host.screen_switch().is_animating());

            if platform == Platform::Android {
                let mut post_adopt_host = WorkspaceHost::with_platform(platform);
                post_adopt_host.update_snapshot(gallery_snapshot(&base, gallery_view), 0);
                let _ = post_adopt_host.build_scene(viewport, scale, Some(true), t0);
                let tile_b = gallery_part_rect(&post_adopt_host, item_part(&post_adopt_host, 1));
                let open_out = post_adopt_host.pointer_click(rect_center(tile_b), viewport, tap_at);
                let open_action = open_out.into_ui_actions().find(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { .. } })).unwrap();
                let open_seq = post_adopt_host.next_action_seq();
                post_adopt_host.bind_gallery_dispatch_seq(&open_action, open_seq);
                let beta_key = post_adopt_host.snapshot().unwrap().gallery.key_for(&beta).unwrap();
                let mut adopt = (*gallery_snapshot(&adopted_base, GalleryView {
                    screen: ScreenMode::Canvas,
                    route: GalleryRoute::Root,
                    items: vec![sample_drawing("Alpha", false, false), sample_drawing("Beta", true, false)],
                    active_drawing: Some(beta.clone()),
                    active_canvas_size: Some([1920, 1080]),
                    can_return_to_canvas: true,
                    flight: Some(layer_ui::gallery::GalleryFlight {
                        serial: next_test_serial(),
                        dispatch_seq: Some(open_seq),
                        direction: GalleryFlightDirection::Open,
                        target: GalleryFlightTarget::Card(beta_key),
                        phase: GalleryFlightPhase::Adopted,
                        whole: None,
                        capture_pending: false,
                        canvas_size: Some([1920, 1080]),
                        paper_color: None,
                        instance: Some(3),
                        ready: false,
                        interrupted: false,
                    }),
                    ..GalleryView::default()
                })).clone();
                adopt.acked_action_seq = adopted_base.acked_action_seq.max(open_seq);
                post_adopt_host.update_snapshot(Arc::new(adopt), frame(24));
                let _ = post_adopt_host.build_scene(viewport, scale, Some(true), frame(48));
                post_adopt_host.record_submitted_scene(3);
                post_adopt_host.ack_scene_presented(3);
                let btn = find_gallery_button(&post_adopt_host);
                let pre = switch_sample(&post_adopt_host, frame(60)).hero_rect.expect("phone mid-open rect");
                let down = post_adopt_host.dispatch_pointer_for_scene(
                    ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, rect_center(btn), viewport, frame(60)),
                    3,
                    None,
                );
                assert!(down.consumed);
                let held = switch_sample(&post_adopt_host, frame(60)).hero_rect.expect("phone mid-open kept on Down");
                assert!((held.width - pre.width).abs() < 1.5, "phone Gallery button Down must not snap open flight");
                let up = post_adopt_host.dispatch_pointer_for_scene(
                    ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, rect_center(btn), viewport, frame(70)),
                    3,
                    None,
                );
                assert_eq!(gallery_actions(&up.ops), vec![GalleryAction::OpenScreen]);
                assert_eq!(post_adopt_host.screen_switch().target(), ctk::ScreenTarget::Secondary);
            }
        }
    }

    #[test]
    fn gallery_drawing_and_stack_rename_keep_typing_when_scrolled_out_and_end_when_deleted() {
        let vp = [900.0_f32, 520.0_f32];
        let alpha = sample_ref("Alpha");
        let stack_target = RenameTarget::Stack { name: "Studies".into(), location: None };
        for (label, target, initial) in [
            ("drawing", RenameTarget::Drawing(alpha.clone()), "Alpha"),
            ("stack", stack_target.clone(), "Studies"),
        ] {
            let mut items = vec![sample_drawing("Alpha", false, false), studies_stack(2)];
            for i in 0..24 { items.push(sample_drawing(&format!("Extra {i}"), false, false)); }
            let draft = layer_ui::gallery::GalleryRenameDraft { id: 1, target: target.clone(), text: initial.into(), error: None };
            let view = GalleryView { screen: ScreenMode::Gallery, route: GalleryRoute::Root, items: items.clone(), rename: Some(draft.clone()), ..GalleryView::default() };
            let mut host = gallery_host(vp, view);
            assert!(host.ime_state().enabled, "{label}: rename opens focused");

            let key = layer_ui_kit::components::gallery::gallery_scroll_key();
            let max = host.latest_layout().scroll_bindings.get(&key).expect("gallery scroll").max_scroll_y;
            assert!(max > 300.0);
            host.sync_scroll_offset(key, max);
            let built = host.build_scene(vp, 1.0, Some(true), 2_000_000_000);
            assert!(built.actions.iter().all(|a| !matches!(a, UiAction::Gallery { action: GalleryAction::CommitRename { .. } | GalleryAction::CommitRenameOnBlur { .. } | GalleryAction::CancelRename { .. } })),
                "{label}: scrolling away must not commit or cancel: {:?}", built.actions);
            assert!(host.ime_state().enabled, "{label}: rename must keep typing when scrolled out");
            let _ = host.ime_event(&ctk::ImeEvent { commit: Some("Z".into()), ..Default::default() }, 2_100_000_000);
            assert!(host.ime_state().surrounding_text.ends_with('Z'), "{label}: typed letter must arrive");

            let deleted_items: Vec<_> = items.into_iter().skip(2).collect();
            let base = host.snapshot().unwrap();
            let mut deleted = (**base).clone();
            Arc::make_mut(&mut deleted.gallery).items = deleted_items;
            host.update_snapshot(Arc::new(deleted.clone()), 2_200_000_000);
            let built = host.build_scene(vp, 1.0, Some(true), 2_300_000_000);
            assert_ne!(host.focused_a11y_node(), Some(GalleryPart::RenameField.node()), "{label}: deleting item must drop focus");
            assert!(built.actions.iter().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::CommitRenameOnBlur { id: 1 } })),
                "{label}: deleting item must blur rename: {:?}", built.actions);
            Arc::make_mut(&mut deleted.gallery).rename = None;
            host.update_snapshot(Arc::new(deleted), 2_400_000_000);
            let _ = host.build_scene(vp, 1.0, Some(true), 2_500_000_000);
            assert!(!host.ime_state().enabled, "{label}: deleting item must end rename");
        }
    }

    fn drawing_in(folder: FolderId, rel: &str, name: &str, stack: Option<&str>) -> GalleryItem {
        GalleryItem::Drawing(GalleryDrawing {
            id: GalleryRef { folder, entry: GalleryEntryId(rel.into()) },
            name: name.into(),
            stack: stack.map(str::to_owned),
            canvas_size: Some([1920, 1080]),
            modified_ms: 1_700_000_000_000,
            bytes: 4096,
            open_tab: None,
            on_this_device: false,
            cloud: CloudState::Local,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        })
    }

    fn has_border_on(built: &crate::BuiltScene, rect: ctk_scene::Rect) -> bool {
        built.scene.display_list.commands.iter().any(|cmd| match cmd {
            ctk_scene::DrawCmd::QuadSdf { rect: r, border_width, .. } => {
                *border_width > 0.0
                    && (r.x - rect.x).abs() < 1.0
                    && (r.y - rect.y).abs() < 1.0
                    && (r.width - rect.width).abs() < 1.0
                    && (r.height - rect.height).abs() < 1.0
            }
            _ => false,
        })
    }

    #[test]
    fn dropping_a_drawing_from_an_added_folders_subfolder_onto_the_main_location_moves_to_primary() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        let viewport = [1200.0_f32, 800.0_f32];
        let added = FolderId("added".into());
        let sketch = GalleryRef { folder: added.clone(), entry: GalleryEntryId("Studies/Sketch.capy".into()) };
        let home_kind = GallerySidebarKind::Location { folder: None, removable: false };
        let home_sub_kind = GallerySidebarKind::Folder { folder: None, name: "HomeSub".into() };
        let added_kind = GallerySidebarKind::Location { folder: Some(added.clone()), removable: true };
        let studies_kind = GallerySidebarKind::Folder { folder: Some(added.clone()), name: "Studies".into() };
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            active_location: Some(added.clone()),
            route: GalleryRoute::Stack { name: "Studies".into() },
            select_mode: true,
            selected: BTreeSet::from([sketch.clone()]),
            selected_count: 1,
            items: vec![drawing_in(added.clone(), "Studies/Sketch.capy", "Sketch", Some("Studies"))],
            sidebar: vec![
                GallerySidebarEntry { label: "Capy Canvas".into(), subtitle: None, count: Some(1), active: false, unavailable: false, depth: 0, kind: home_kind.clone() },
                GallerySidebarEntry { label: "HomeSub".into(), subtitle: None, count: Some(1), active: false, unavailable: false, depth: 1, kind: home_sub_kind.clone() },
                GallerySidebarEntry { label: "Added".into(), subtitle: None, count: Some(1), active: false, unavailable: false, depth: 0, kind: added_kind.clone() },
                GallerySidebarEntry { label: "Studies".into(), subtitle: None, count: Some(1), active: true, unavailable: false, depth: 1, kind: studies_kind.clone() },
            ],
            ..GalleryView::default()
        };
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_000_000_000);
        let home_part = GalleryPart::SidebarEntry(layer_ui_kit::components::gallery::gallery_sidebar_id(&home_kind));
        let _ = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Expand, target_tree: accesskit::TreeId::ROOT, target_node: home_part.node(), data: None },
            2_100_000_000,
        );
        let _ = host.build_scene(viewport, 1.0, Some(false), 2_200_000_000);

        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let home_rect = gallery_part_rect(&host, home_part);
        let home_sub_rect = gallery_part_rect(&host, GalleryPart::SidebarEntry(layer_ui_kit::components::gallery::gallery_sidebar_id(&home_sub_kind)));
        let studies_rect = gallery_part_rect(&host, GalleryPart::SidebarEntry(layer_ui_kit::components::gallery::gallery_sidebar_id(&studies_kind)));
        let start = rect_center(gallery_part_rect(&host, item_part(&host, 0)));

        let mut t = 3_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, start, viewport, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, rect_center(home_sub_rect), viewport, t));
        let over_other_sub = host.build_scene(viewport, 1.0, Some(false), t);
        assert!(!has_border_on(&over_other_sub, home_sub_rect), "folder in another location must not highlight");

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, rect_center(studies_rect), viewport, t));
        let over_current = host.build_scene(viewport, 1.0, Some(false), t);
        assert!(!has_border_on(&over_current, studies_rect), "currently open folder must not highlight");

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, rect_center(home_rect), viewport, t));
        let over_home = host.build_scene(viewport, 1.0, Some(false), t);
        assert!(has_border_on(&over_home, home_rect), "main location must highlight as a drop target");

        t += 16_000_000;
        let up = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, rect_center(home_rect), viewport, t));
        assert_eq!(gallery_actions(&up.ops), vec![GalleryAction::MoveToLocation { targets: vec![sketch], folder: FolderId::primary() }]);
    }

    #[test]
    fn mixed_folder_and_drawing_selection_on_phone_cannot_drop_onto_back_or_light_up_targets() {
        use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
        let phone_vp = [390.0_f32, 844.0_f32];
        let sketch = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("Parent/Sketch.capy".into()) };
        let sub_stack = GalleryItem::Stack(GalleryStack {
            name: "Sub".into(),
            path: "Parent/Sub".into(),
            count: 1,
            cover: None,
            cover_size: None,
            behind: Vec::new(),
            modified_ms: 1_700_000_000_000,
            has_open_tab: false,
            has_on_this_device: false,
        });
        let mixed_view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Stack { name: "Parent".into() },
            select_mode: true,
            selected: BTreeSet::from([sketch.clone()]),
            selected_folders: BTreeSet::from(["Parent/Sub".into()]),
            selected_count: 2,
            items: vec![
                sub_stack.clone(),
                drawing_in(FolderId::primary(), "Parent/Sketch.capy", "Sketch", Some("Parent")),
                drawing_in(FolderId::primary(), "Parent/Other.capy", "Other", Some("Parent")),
            ],
            ..GalleryView::default()
        };
        let mut session = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Painter);
        let base = apply_host_measurements(&mut session, phone_vp, 2.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.update_snapshot(gallery_snapshot(&base, mixed_view), 0);
        let _ = host.build_scene(phone_vp, 2.0, Some(false), 1_000_000_000);

        let back_rect = gallery_part_rect(&host, GalleryPart::Back);
        let start = rect_center(gallery_part_rect(&host, item_part(&host, 1)));
        let touch = ctk::PointerSource::Touch { id: 1 };
        let mut t = 2_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Down, start, phone_vp, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, [start[0], start[1] - 24.0], phone_vp, t));
        let _ = host.build_scene(phone_vp, 2.0, Some(false), t);
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, rect_center(back_rect), phone_vp, t));
        let _ = host.build_scene(phone_vp, 2.0, Some(false), t);
        t += 16_000_000;
        let up = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Up, rect_center(back_rect), phone_vp, t));
        assert!(
            gallery_actions(&up.ops).is_empty(),
            "mixed folder+drawing drop on Back must not partially transfer the drawing: {:?}",
            gallery_actions(&up.ops)
        );

        let desk_vp = [1200.0_f32, 800.0_f32];
        let home_kind = GallerySidebarKind::Location { folder: None, removable: false };
        let desk_view = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Stack { name: "Parent".into() },
            select_mode: true,
            selected: BTreeSet::from([sketch]),
            selected_folders: BTreeSet::from(["Parent/Sub".into()]),
            selected_count: 2,
            items: vec![
                sub_stack,
                drawing_in(FolderId::primary(), "Parent/Sketch.capy", "Sketch", Some("Parent")),
            ],
            sidebar: vec![GallerySidebarEntry {
                label: "Capy Canvas".into(),
                subtitle: None,
                count: Some(2),
                active: false,
                unavailable: false,
                depth: 0,
                kind: home_kind.clone(),
            }],
            ..GalleryView::default()
        };
        let mut desk_session = test_session_with_preset(Platform::Gtk, [1200, 800], WorkspacePreset::Illustrator);
        let desk_base = apply_host_measurements(&mut desk_session, desk_vp, 1.0, 1);
        let mut desk_host = WorkspaceHost::with_platform(Platform::Gtk);
        desk_host.update_snapshot(gallery_snapshot(&desk_base, desk_view), 0);
        let _ = desk_host.build_scene(desk_vp, 1.0, Some(false), 1_000_000_000);
        let _ = desk_host.build_scene(desk_vp, 1.0, Some(false), 2_000_000_000);
        let home_rect = gallery_part_rect(&desk_host, GalleryPart::SidebarEntry(layer_ui_kit::components::gallery::gallery_sidebar_id(&home_kind)));
        let desk_start = rect_center(gallery_part_rect(&desk_host, item_part(&desk_host, 1)));
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut dt = 3_000_000_000u64;
        let _ = desk_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, desk_start, desk_vp, dt));
        dt += 16_000_000;
        let _ = desk_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [desk_start[0] + 16.0, desk_start[1]], desk_vp, dt));
        let _ = desk_host.build_scene(desk_vp, 1.0, Some(false), dt);
        dt += 16_000_000;
        let _ = desk_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, rect_center(home_rect), desk_vp, dt));
        let over_home = desk_host.build_scene(desk_vp, 1.0, Some(false), dt);
        assert!(!has_border_on(&over_home, home_rect), "mixed selection must not light up sidebar targets");
        dt += 16_000_000;
        let desk_up = desk_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, rect_center(home_rect), desk_vp, dt));
        assert!(gallery_actions(&desk_up.ops).is_empty(), "mixed selection drop on sidebar must emit no action");

        let single_sketch = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("Parent/Sketch.capy".into()) };
        let drawing_only = GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Stack { name: "Parent".into() },
            select_mode: true,
            selected: BTreeSet::from([single_sketch.clone()]),
            selected_count: 1,
            items: vec![drawing_in(FolderId::primary(), "Parent/Sketch.capy", "Sketch", Some("Parent"))],
            ..GalleryView::default()
        };
        let mut single_host = WorkspaceHost::with_platform(Platform::Android);
        single_host.update_snapshot(gallery_snapshot(&base, drawing_only), 0);
        let _ = single_host.build_scene(phone_vp, 2.0, Some(false), 1_000_000_000);
        let back_rect = gallery_part_rect(&single_host, GalleryPart::Back);
        let draw_start = rect_center(gallery_part_rect(&single_host, item_part(&single_host, 0)));
        let mut st = 2_000_000_000u64;
        let _ = single_host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Down, draw_start, phone_vp, st));
        st += 16_000_000;
        let _ = single_host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, [draw_start[0], draw_start[1] - 24.0], phone_vp, st));
        let _ = single_host.build_scene(phone_vp, 2.0, Some(false), st);
        st += 16_000_000;
        let _ = single_host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, rect_center(back_rect), phone_vp, st));
        let _ = single_host.build_scene(phone_vp, 2.0, Some(false), st);
        st += 16_000_000;
        let up = single_host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Up, rect_center(back_rect), phone_vp, st));
        assert_eq!(gallery_actions(&up.ops), vec![GalleryAction::Unstack { targets: vec![single_sketch] }]);
    }

    #[test]
    fn dropping_a_card_over_the_empty_header_does_nothing_and_space_after_last_moves_to_end() {
        let viewport = [1200.0_f32, 800.0_f32];
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };

        let mut host = gallery_host(viewport, selecting(6));
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let last = gallery_part_rect(&host, item_part(&host, 5));
        let header_blank = [first.x + first.width * 0.5, 24.0];
        let start = rect_center(last);
        let mut t = 2_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, start, viewport, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [start[0], start[1] - 20.0], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, header_blank, viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let up = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, header_blank, viewport, t));
        assert!(
            gallery_actions(&up.ops).is_empty(),
            "releasing over empty header space must do nothing: {:?}",
            gallery_actions(&up.ops)
        );

        let mut host = gallery_host(viewport, selecting(6));
        let [c0, c1, c3, c5] = [0, 1, 3, 5].map(|i| gallery_part_rect(&host, item_part(&host, i)));
        let gutter = [c0.max_x() + (c1.x - c0.max_x()) * 0.5, rect_center(c0)[1]];
        let mut contact = Contact::new(mouse, viewport);
        let start = rect_center(c0);
        contact.send(&mut host, ctk::PointerPhase::Down, start);
        contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
        contact.send(&mut host, ctk::PointerPhase::Move, [c3.max_x() - 3.0, rect_center(c3)[1]]);
        contact.send(&mut host, ctk::PointerPhase::Move, gutter);
        contact.send(&mut host, ctk::PointerPhase::Up, gutter);
        assert_eq!(
            contact.actions,
            vec![GalleryAction::Reorder {
                items: vec![GalleryItemKey::Drawing { target: sample_ref("D0") }],
                before: Some(GalleryItemKey::Drawing { target: sample_ref("D4") }),
            }],
            "dropping in a gutter must keep the current shifted place"
        );

        for after_last in [
            [c5.max_x() + (c1.x - c0.x) * 0.75, rect_center(c5)[1]],
            [rect_center(c0)[0], c5.max_y() + 60.0],
        ] {
            let mut host = gallery_host(viewport, selecting(6));
            let c0 = gallery_part_rect(&host, item_part(&host, 0));
            let mut contact = Contact::new(mouse, viewport);
            let start = rect_center(c0);
            contact.send(&mut host, ctk::PointerPhase::Down, start);
            contact.send(&mut host, ctk::PointerPhase::Move, [start[0] + 16.0, start[1]]);
            contact.send(&mut host, ctk::PointerPhase::Move, after_last);
            contact.send(&mut host, ctk::PointerPhase::Up, after_last);
            assert_eq!(
                contact.actions,
                vec![GalleryAction::Reorder {
                    items: vec![GalleryItemKey::Drawing { target: sample_ref("D0") }],
                    before: None,
                }],
                "dropping in open space after last card ({after_last:?}) must move to the end"
            );
        }
    }

    #[test]
    fn releasing_a_card_at_its_own_place_beside_a_saving_card_does_not_stack_it_with_its_neighbour() {
        let viewport = [1200.0_f32, 800.0_f32];
        let saving_s = GalleryItem::Saving(layer_ui::gallery::GallerySaving {
            key: DrawingKey::new(915).unwrap(),
            name: "SavingS".into(),
            stack: None,
            folder: FolderId::primary(),
            canvas_size: Some([1920, 1080]),
            modified_ms: 9_000_000,
            on_this_device: false,
        });
        let view = GalleryView {
            screen: ScreenMode::Gallery,
            select_mode: true,
            items: vec![
                saving_s,
                sample_drawing("Alpha", false, false),
                sample_drawing("Beta", false, false),
            ],
            ..GalleryView::default()
        };
        let mut host = gallery_host(viewport, view.clone());
        let alpha_rect = gallery_part_rect(&host, item_part(&host, 1));
        let beta_rect = gallery_part_rect(&host, item_part(&host, 2));
        let alpha_center = rect_center(alpha_rect);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let mut t = 2_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, alpha_center, viewport, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [alpha_center[0] + 18.0, alpha_center[1]], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        assert_eq!(gallery_part_rect(&host, item_part(&host, 2)), beta_rect, "Beta must stay in slot 2 while SavingS stays pinned at slot 0");
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, alpha_center, viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let up = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, alpha_center, viewport, t));
        assert!(
            gallery_actions(&up.ops).is_empty(),
            "releasing Alpha at its own original place must not stack it with Beta: {:?}",
            gallery_actions(&up.ops)
        );

        let mut stack_host = gallery_host(viewport, view);
        let alpha_center = rect_center(gallery_part_rect(&stack_host, item_part(&stack_host, 1)));
        let beta_center = rect_center(gallery_part_rect(&stack_host, item_part(&stack_host, 2)));
        let mut t = 2_000_000_000u64;
        let _ = stack_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, alpha_center, viewport, t));
        t += 16_000_000;
        let _ = stack_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [alpha_center[0] + 18.0, alpha_center[1]], viewport, t));
        let _ = stack_host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let _ = stack_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, beta_center, viewport, t));
        let _ = stack_host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let up = stack_host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, beta_center, viewport, t));
        assert_eq!(
            gallery_actions(&up.ops),
            vec![GalleryAction::Stack { targets: vec![sample_ref("Beta"), sample_ref("Alpha")], into_stack: None }]
        );
    }

    #[test]
    fn finger_card_drag_and_mouse_sidebar_resize_stay_independent_when_finger_lifts_first() {
        use layer_ui::gallery::SIDEBAR_WIDTH;
        let viewport = [1440.0_f32, 900.0_f32];
        let (mut host, base, mut view) = sidebar_gallery(viewport);
        view.select_mode = true;
        view.items = (0..6).map(|i| sample_drawing(&format!("D{i}"), false, false)).collect();
        host.update_snapshot(gallery_snapshot(&base, view), 0);
        for t in [1_000_000_000u64, 2_000_000_000] {
            let _ = host.build_scene(viewport, 1.0, Some(false), t);
        }

        let touch = ctk::PointerSource::Touch { id: 1 };
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let first = gallery_part_rect(&host, item_part(&host, 0));
        let fourth = gallery_part_rect(&host, item_part(&host, 3));
        let start = rect_center(first);
        let drop_at = [fourth.max_x() - 3.0, rect_center(fourth)[1]];

        let mut t = 3_000_000_000u64;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Down, start, viewport, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, [start[0] + 20.0, start[1]], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, [SIDEBAR_WIDTH, 500.0], viewport, t));
        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [SIDEBAR_WIDTH + 60.0, 500.0], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, drop_at, viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let finger_up = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Up, drop_at, viewport, t));
        assert!(
            saved_sidebar_widths(&finger_up.ops).is_empty(),
            "lifting the finger must not end the mouse sidebar resize: {:?}",
            saved_sidebar_widths(&finger_up.ops)
        );
        assert_eq!(
            gallery_actions(&finger_up.ops),
            vec![GalleryAction::Reorder {
                items: vec![GalleryItemKey::Drawing { target: sample_ref("D0") }],
                before: Some(GalleryItemKey::Drawing { target: sample_ref("D4") }),
            }],
            "lifting the finger must still complete the card drag"
        );

        t += 16_000_000;
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, [SIDEBAR_WIDTH + 80.0, 500.0], viewport, t));
        let _ = host.build_scene(viewport, 1.0, Some(false), t);
        t += 16_000_000;
        let mouse_up = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, [SIDEBAR_WIDTH + 80.0, 500.0], viewport, t));
        assert_eq!(saved_sidebar_widths(&mouse_up.ops), vec![SIDEBAR_WIDTH + 80.0]);
    }

    #[test]
    fn finger_card_drag_and_mouse_scrollbar_drag_stay_independent_in_either_release_order() {
        let viewport = [1200.0_f32, 800.0_f32];
        let scroll_key = layer_ui_kit::components::gallery::gallery_scroll_key();
        let touch = ctk::PointerSource::Touch { id: 1 };
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        for finger_first in [false, true] {
            let mut host = gallery_host(viewport, selecting(60));
            let first = gallery_part_rect(&host, item_part(&host, 0));
            let fourth = gallery_part_rect(&host, item_part(&host, 3));
            let bar = gallery_part_rect(&host, GalleryPart::Scrollbar);
            let card_start = rect_center(first);
            let bar_x = bar.x + bar.width * 0.5;
            let bar_start = [bar_x, bar.y + 12.0];
            let bar_mid = [bar_x, bar.y + 140.0];
            let bar_low = [bar_x, bar.y + 240.0];

            let mut t = 2_000_000_000u64;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Down, card_start, viewport, t));
            t += 16_000_000;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, [card_start[0] + 20.0, card_start[1]], viewport, t));
            let _ = host.build_scene(viewport, 1.0, Some(false), t);

            t += 16_000_000;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, bar_start, viewport, t));
            let _ = host.build_scene(viewport, 1.0, Some(false), t);
            t += 16_000_000;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Down, bar_start, viewport, t));
            t += 16_000_000;
            let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, bar_mid, viewport, t));
            let _ = host.build_scene(viewport, 1.0, Some(false), t);
            let scrolled_mid = host.scroll_offset(scroll_key);
            assert!(scrolled_mid > 100.0, "finger_first={finger_first}: mouse scrollbar drag must scroll while finger holds card: {scrolled_mid}");

            if !finger_first {
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, bar_mid, viewport, t));
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, bar_low, viewport, t));
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                assert!(
                    (host.scroll_offset(scroll_key) - scrolled_mid).abs() < 1.0,
                    "mouse release must end scrollbar drag while finger holds card: before={scrolled_mid} after={}",
                    host.scroll_offset(scroll_key)
                );

                let drop_at = [fourth.max_x() - 3.0, rect_center(fourth)[1]];
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, drop_at, viewport, t));
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                t += 16_000_000;
                let up = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Up, drop_at, viewport, t));
                assert!(
                    matches!(gallery_actions(&up.ops).as_slice(), [GalleryAction::Reorder { items, .. }] if items == &[GalleryItemKey::Drawing { target: sample_ref("D0") }]),
                    "finger releasing last must still drop the card: {:?}",
                    gallery_actions(&up.ops)
                );
            } else {
                let drop_at = [fourth.max_x() - 3.0, rect_center(fourth)[1]];
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Move, drop_at, viewport, t));
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                t += 16_000_000;
                let up = host.dispatch_pointer(ctk::PointerEvent::from_source(touch, ctk::PointerPhase::Up, drop_at, viewport, t));
                assert!(
                    matches!(gallery_actions(&up.ops).as_slice(), [GalleryAction::Reorder { items, .. }] if items == &[GalleryItemKey::Drawing { target: sample_ref("D0") }]),
                    "finger releasing first must drop the card: {:?}",
                    gallery_actions(&up.ops)
                );
                assert!(
                    (host.scroll_offset(scroll_key) - scrolled_mid).abs() < 1.0,
                    "finger release must not move scrollbar: before={scrolled_mid} after={}",
                    host.scroll_offset(scroll_key)
                );

                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, bar_low, viewport, t));
                let _ = host.build_scene(viewport, 1.0, Some(false), t);
                let scrolled_low = host.scroll_offset(scroll_key);
                assert!(
                    scrolled_low > scrolled_mid + 50.0,
                    "mouse scrollbar drag must stay active after finger lifts: mid={scrolled_mid} low={scrolled_low}"
                );
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Up, bar_low, viewport, t));
                t += 16_000_000;
                let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(mouse, ctk::PointerPhase::Move, bar_start, viewport, t));
                assert!((host.scroll_offset(scroll_key) - scrolled_low).abs() < 1.0);
            }
        }
    }
}
