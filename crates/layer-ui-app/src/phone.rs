use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP};
use ctk::{
    DeclaredLiveTranslation, DirectionalClaim, GestureAxis, GestureOffers,
    Interaction, KeyPress, LocalHit, PageSlideClock, PageSwipeTrack, Pickup, PointerEvent,
    PointerPhase, ReorderDrag, ReorderStep, RoutedHit, ScrollView, SettleSpec, SheetMotionMode,
    SheetTrack, SheetTrackStep, SwipeClaimStart, SwipeDirection, SwipeStep, Update,
    button_pointer_update, directional_swipe_claim, drop_slot, hash_key,
};
use ctk_scene::{GlassMode, Rect, TransformId};
use layer_ui::{
    next_phone_serial, Bounds, CanvasBarContext, CanvasBarSlot, CanvasBarView, ContactPhase, ControlInput,
    ControlSurface, DrawerAnchor, MessageId, NumericOperation, PhoneAction,
    PhoneDrawerAnchor, PhoneLayout, PhoneMenuRoute, PhoneSheetIdentity, PhoneSheetKind, PhoneSheetPolicy, PhoneSheetScale,
    PhoneTileKind, PhoneWorkspaceSwitchOutcome, ToolbarContext, UiAction,
    UiSnapshot, phone_pager_eligible,
};
use layer_ui_kit::components::brush_slider::{
    BrushSliderContactSpec, BrushSliderEvent, BrushSliderTile, PhoneEdgeSliderController,
    slider_bookmarks_for,
};
use layer_ui_kit::components::header::overlays::OverlayPart as KitOverlayPart;
use layer_ui_kit::components::header::phone::{
    PHONE_BAR_NODE_ID, PhoneBarContent, PhoneGridNeighbor, PhoneGridReorder, PhonePart,
    PhoneSliderMountEntry, PhoneSliderPreviewMount, PhoneSlidersContent, mount_phone_bar,
    mount_phone_sliders, phone_slider_geometry_in, phone_slider_open_rect, phone_sliders_translation,
    phone_window_control_metrics,
};
use layer_ui_kit::components::header::phone_menu::{
    PhoneMenuContent, PhoneMenuFocusContent, PhoneMenuPageCache, PhoneMenuPart,
    PhoneMenuShellContent, PlacedPhoneMenuPage, mount_phone_menu_content, mount_phone_menu_shell,
    paint_phone_menu_focus, phone_menu_pages_stack, phone_menu_total_footer_height,
};
use layer_ui_kit::components::header::{CanvasBarTarget, PhoneFooterTarget, canvas_bar_has_footer_controls};
use layer_ui_kit::components::phone_sheet::{
    EDGE_SHEET_FILTER_FOOTER_HEIGHT, EdgeSheetRetainedKey, EdgeSheetSample, MenuSheetSamples,
    WORKSPACE_NAME_BAR_HEIGHT, WorkspaceNameBarState, edge_sheet_axis_sign,
    edge_sheet_filter_covered, edge_sheet_retained_key, edge_sheet_scroll_parent, paint_edge_sheet,
    phone_menu_swipe_settle_spec, phone_pager_along, phone_pager_settle_spec, phone_pager_stride, phone_pager_translation,
    phone_sheet_grip_a11y_node, workspace_name_dot_offset, workspace_name_label_offset,
};
use layer_ui_kit::{CAPY_METRICS, CapyTheme, bounds_to_rect, rect_to_bounds};

use crate::hit::ComponentKey;
use layer_ui_kit::components::list_reveal::SheetMotion;
use crate::host::{CapyCtx, CapyEventCtx, HostState, LayoutTree};
use crate::overlays::OverlayPart;
use crate::panel_ctx::{resolve_slider_fill_and_text, scroll_keys::OverlayScroll};
use crate::panels::AppIntent;
use crate::popup::{AppPopupKey, MenuSource};
use crate::property_nodes::{PropertyTarget, SliderId};
use crate::retained::CapyPaintCtx;
use crate::scene::{BuildInputs, CapyComponent};

pub(crate) fn active_sheet_in(snap: &UiSnapshot) -> Option<PhoneSheetKind> {
    snap.active_phone_sheet.or_else(|| {
        snap.brush_settings
            .as_ref()
            .is_some_and(|v| v.phone && !v.anchored)
            .then_some(PhoneSheetKind::BrushSettings)
    })
}

pub(crate) fn is_drawer_kind(kind: PhoneSheetKind) -> bool {
    matches!(kind, PhoneSheetKind::Drawer(_))
}

pub(crate) fn is_canvas_panel_kind(kind: PhoneSheetKind) -> bool {
    matches!(kind, PhoneSheetKind::CanvasPanel(_))
}

#[derive(Clone, Debug)]
pub(crate) struct PresentedPhoneSheet {
    pub(crate) sample: EdgeSheetSample,
    pub(crate) transform: TransformId,
    pub(crate) retiring: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BuiltSheetExtent {
    pub(crate) kind: PhoneSheetKind,
    pub(crate) built: f32,
}

pub(crate) struct PhoneSheetHost {
    active: Option<PhoneSheetKind>,
    track: SheetTrack<PhoneSheetKind>,
    retiring: Option<(PhoneSheetKind, Arc<UiSnapshot>)>,
    natural_open: Cell<Option<(PhoneSheetKind, layer_ui::SheetFit)>>,
    menu_pages: RefCell<PhoneMenuPageCache>,
    menu_frame: RefCell<Option<Box<(MenuFrameKey, MenuFrame)>>>,
    settings_bar_fit: Cell<Option<(u64, f32)>>,
    chain_revision: Option<u64>,
    held_sheet_serial: Option<u64>,
    dismissing: Option<u64>,
    held_press: Option<ctk::PressId>,
    last_kb_expanded: bool,
    last_policy: Option<PhoneSheetPolicy>,
    stop_before_search: Option<usize>,
    pinned_full: bool,
    identity: Option<PhoneSheetIdentity>,
    keeps_stop: bool,
    left_full: HashMap<PhoneSheetIdentity, bool>,
    menu_instance: Option<MenuInstance>,
    menu_slide_clock: PageSlideClock,
}

impl Default for PhoneSheetHost {
    fn default() -> Self {
        Self {
            active: None,
            track: SheetTrack::new(0.0, 0),
            retiring: None,
            natural_open: Cell::new(None),
            menu_pages: RefCell::new(PhoneMenuPageCache::default()),
            menu_frame: RefCell::new(None),
            settings_bar_fit: Cell::new(None),
            chain_revision: None,
            held_sheet_serial: None,
            dismissing: None,
            held_press: None,
            last_kb_expanded: false,
            last_policy: None,
            stop_before_search: None,
            pinned_full: false,
            identity: None,
            keeps_stop: false,
            left_full: HashMap::new(),
            menu_instance: None,
            menu_slide_clock: PageSlideClock::Compositor,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PhoneFrameFlags {
    pub kb: bool,
    pub searching: bool,
    pub popup_open: bool,
    pub palette_history_expanded: bool,
}

fn phone_drawer_natural_extent(
    phone: &PhoneLayout,
    snap: &UiSnapshot,
    palette_history_expanded: bool,
) -> Option<(PhoneSheetKind, layer_ui::SheetFit)> {
    if phone.landscape {
        return None;
    }
    let drawer = crate::drawers::find_drawer(snap, crate::hit::DrawerId::Phone)?;
    let layer_ui::DrawerAnchor::Phone { anchor } = drawer.anchor else { return None };
    let base = phone.sheet_layout(false);
    if base.full_page || base.edge != layer_ui::Edge::Bottom {
        return None;
    }
    let metrics = CAPY_METRICS.for_phone_sheet_scale(sheet_scale(PhoneSheetKind::Drawer(anchor), snap));
    let footer_h = if filter_try_bar(snap).is_some() { EDGE_SHEET_FILTER_FOOTER_HEIGHT } else { 0.0 };
    let extent = crate::drawers::with_content_measure(snap, |mut measure| {
        measure.palette_history_expanded = palette_history_expanded;
        layer_ui_kit::components::surface::phone_drawer_natural_height(
            drawer,
            &snap.layout.workspace.layout,
            base.open.width,
            base.content_padding,
            footer_h,
            crate::panels::color::hdr_paint(snap),
            &metrics,
            measure,
        )
    })?;
    Some((PhoneSheetKind::Drawer(anchor), extent))
}

fn phone_menu_natural_extent(phone: &PhoneLayout, snap: &UiSnapshot, route: &PhoneMenuRoute, cache: &mut PhoneMenuPageCache) -> Option<(PhoneSheetKind, f32)> {
    let view = (!phone.landscape).then_some(snap.phone_menu.as_deref()).flatten()?;
    let base = phone.sheet_layout(false);
    if base.full_page || base.edge != layer_ui::Edge::Bottom { return None; }
    let footer_h = phone_menu_total_footer_height(view, filter_try_bar(snap));
    let extent = cache.natural_height(view, route, base.open.width, base.content_padding, footer_h, &CAPY_METRICS.for_phone_sheet())?;
    Some((PhoneSheetKind::Menu, extent))
}

fn phone_settings_bar_natural_extent(
    phone: &PhoneLayout,
    snap: &UiSnapshot,
    slot: CanvasBarSlot,
    cache: &Cell<Option<(u64, f32)>>,
) -> Option<(PhoneSheetKind, f32)> {
    if phone.landscape {
        return None;
    }
    let base = phone.sheet_layout(false);
    if base.full_page || base.edge != layer_ui::Edge::Bottom {
        return None;
    }
    let metrics = CAPY_METRICS.for_phone_sheet();
    let pad_t = base.content_padding[1].max(0.0);
    let pad_b = base.content_padding[3].max(0.0);
    let footer_h = if slot == CanvasBarSlot::Settings && filter_try_bar(snap).is_some() { EDGE_SHEET_FILTER_FOOTER_HEIGHT } else { 0.0 };
    let corner_r = base.corner_radii[2].max(base.corner_radii[3]);
    let bottom_extra = crate::panels::tool_settings::settings_bar_phone_bottom_extra(&metrics, corner_r, pad_b + footer_h);
    let (tool_key, count, options) = crate::panels::tool_settings::settings_bar_popover_spec(snap, slot, bottom_extra)?;
    let key = hash_key((
        slot,
        tool_key,
        count,
        options.touch_targets,
        options.overflow_at,
        [
            options.bottom_extra.to_bits(),
            base.open.width.to_bits(),
            pad_t.to_bits(),
            pad_b.to_bits(),
            footer_h.to_bits(),
            metrics.control_height.to_bits(),
            metrics.spacing.xs.to_bits(),
            metrics.spacing.sm.to_bits(),
            metrics.spacing.md.to_bits(),
            metrics.drawer.header_height.to_bits(),
            metrics.drawer.padding.to_bits(),
        ],
    ));
    if let Some((cached_key, cached_ext)) = cache.get() && cached_key == key {
        return Some((PhoneSheetKind::Bar { slot }, cached_ext));
    }
    let content_h = layer_ui_kit::components::settings_bar_popover::SettingsBarPopover::natural_height(
        &metrics,
        layer_ui_kit::components::settings_bar_popover::SettingsBarHeader::drawer(&metrics),
        metrics.drawer.padding,
        count,
        options,
    );
    let extent = (pad_t + pad_b + footer_h + content_h).ceil();
    cache.set(Some((key, extent)));
    Some((PhoneSheetKind::Bar { slot }, extent))
}

impl PhoneSheetHost {
    pub(crate) fn active(&self) -> Option<PhoneSheetKind> { self.active }
    pub(crate) fn is_open(&self) -> bool { self.active.is_some() }
    pub(crate) fn is_held(&self) -> bool { self.track.is_held() }
    pub(crate) fn press_id(&self) -> Option<ctk::PressId> { self.track.press_id() }
    pub(crate) fn holds(&self, ev: &PointerEvent) -> bool { self.track.holds(ev) }
    pub(crate) fn chain_revision(&self) -> Option<u64> { self.chain_revision }
    pub(crate) fn held_sheet_serial(&self) -> Option<u64> { self.held_sheet_serial }
    fn clear_hold(&mut self) -> Option<u64> {
        self.chain_revision = None;
        self.held_press = None;
        self.held_sheet_serial.take()
    }
    fn sample_inputs(&self, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool, now_ns: u64) -> (PhoneSheetPolicy, f32, f32) {
        (self.policy(phone, kind, kb), self.track.slide_extent(now_ns), SheetTrack::sample(&self.track, now_ns))
    }
    pub(crate) fn menu_content_width(&self, phone: &PhoneLayout, now_ns: u64) -> f32 {
        let policy = self.policy(phone, PhoneSheetKind::Menu, false);
        EdgeSheetSample::menu_content_width(phone.viewport, &policy, self.track.slide_extent(now_ns), SheetTrack::sample(&self.track, now_ns))
    }
    pub(crate) fn built_extent(&self, phone: &PhoneLayout, kb: bool, now_ns: u64) -> Option<BuiltSheetExtent> {
        let kind = self.active?;
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, kind, kb, now_ns);
        let built = if kind == PhoneSheetKind::Menu { EdgeSheetSample::menu_built_extents(&policy, slide_ext, live_ext).1 }
            else { EdgeSheetSample::retained_extent_for(&policy, slide_ext, live_ext) };
        Some(BuiltSheetExtent { kind, built })
    }
    pub(crate) fn cancel_held_before_replace(
        &mut self, phone: Option<&PhoneLayout>, kb: bool, now_ns: u64, reduced: bool,
    ) -> Option<ctk::PressId> {
        if !self.track.is_held() {
            return self.held_press.take();
        }
        if let Some(source) = self.track.contact() {
            let spec = phone.zip(self.active).map_or_else(
                || SettleSpec::stops(vec![0.0], CAPY_METRICS.phone_motion.edge_sheet_spring, CAPY_METRICS.phone_motion.edge_sheet_fling),
                |(phone, kind)| Self::settle_spec(&self.policy(phone, kind, kb)),
            );
            let _ = self.track.cancel_owned(&spec, source, now_ns, reduced);
        }
        let press = self.held_press;
        let _ = self.clear_hold();
        press
    }
    pub(crate) fn retiring_kind(&self) -> Option<PhoneSheetKind> { self.retiring.as_ref().map(|(k, _)| *k) }
    pub(crate) fn has_motion(&self, now_ns: u64) -> bool {
        self.track.settling(now_ns) || self.linked_slide_active(now_ns, false)
    }
    pub(crate) fn owns(&self, pred: impl FnOnce(PhoneSheetKind) -> bool) -> bool {
        self.active.or_else(|| self.retiring_kind()).is_some_and(pred)
    }
    pub(crate) fn motion(&self, owner: ComponentKey, now_ns: u64) -> SheetMotion {
        if !self.owns(|kind| sheet_owns(kind, owner)) {
            SheetMotion::Still
        } else if self.track.is_held() {
            SheetMotion::Held
        } else if self.has_motion(now_ns) {
            SheetMotion::Settling
        } else {
            SheetMotion::Still
        }
    }
    pub(crate) fn layout_phase(&self, owner: ComponentKey, now_ns: u64) -> ctk::LayoutPhase {
        if self.motion(owner, now_ns) == SheetMotion::Still { ctk::LayoutPhase::Stable } else { ctk::LayoutPhase::Transient }
    }
    pub(crate) fn retiring_snapshot(&self, pred: impl FnOnce(PhoneSheetKind) -> bool) -> Option<&UiSnapshot> {
        self.retiring.as_ref().filter(|(k, _)| pred(*k)).map(|(_, snap)| snap.as_ref())
    }
    pub(crate) fn set_natural_open(&self, kind: PhoneSheetKind, extent: f32) {
        if extent.is_finite() && extent > 0.0 {
            self.natural_open.set(Some((kind, layer_ui::SheetFit::natural(extent))));
        }
    }

    pub(crate) fn policy(&self, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool) -> PhoneSheetPolicy {
        let natural = self.natural_open.get().filter(|(saved, _)| *saved == kind).map(|(_, ext)| ext);
        phone.sheet_policy(kind, natural, kb)
    }

    fn settle_spec(policy: &PhoneSheetPolicy) -> SettleSpec {
        let motion = CAPY_METRICS.phone_motion;
        let max_ext = policy.stops.last().copied().unwrap_or(1.0).max(1.0);
        SettleSpec::stops(policy.stops.clone(), motion.edge_sheet_spring, motion.edge_sheet_fling)
            .flinging_to_first_stop_at(motion.edge_sheet_close_fling)
            .overshooting_above(max_ext * policy.overshoot)
    }

    fn animate_stop(&mut self, policy: &PhoneSheetPolicy, stop: usize, now_ns: u64, reduced: bool) {
        let open_ext = policy.stops.get(1).copied().unwrap_or(1.0).max(1.0);
        self.track.set_reference_stops(0.0, open_ext);
        self.track.animate_to(
            stop,
            policy.stops.get(stop).copied().unwrap_or(0.0),
            CAPY_METRICS.phone_motion.edge_sheet_spring,
            now_ns,
            reduced,
        );
    }

    pub(crate) fn is_full_page(&self, phone: &PhoneLayout, kb: bool) -> bool {
        self.active.or_else(|| self.retiring_kind()).is_some_and(|k| self.policy(phone, k, kb).layout.full_page)
    }

    fn menu_fit_stop(&self, phone: &PhoneLayout, policy: &PhoneSheetPolicy, kb: bool) -> usize {
        let max_stop = policy.stops.len().saturating_sub(1);
        if self.pinned_full || (kb && phone.keyboard > 0.0 && policy.keyboard_retargets_expanded) { max_stop } else { 1.min(max_stop) }
    }

    fn release_menu_link(&mut self, phone: &PhoneLayout, kb: bool, now_ns: u64, reduced: bool) {
        if !self.track.has_progress_link() { return; }
        let policy = self.policy(phone, PhoneSheetKind::Menu, kb);
        let stop = self.menu_fit_stop(phone, &policy, kb);
        self.animate_stop(&policy, stop, now_ns, reduced);
    }

    pub(crate) fn menu_slide_clock_for(from_extent: f32, to_extent: f32, started_ns: Option<u64>) -> PageSlideClock {
        if (from_extent - to_extent).abs() > 0.5 {
            PageSlideClock::Linked(started_ns)
        } else {
            PageSlideClock::Compositor
        }
    }

    pub(crate) fn page_slide_clock(&self) -> PageSlideClock {
        self.menu_slide_clock
    }

    pub(crate) fn set_menu_slide_clock(&mut self, clock: PageSlideClock) {
        self.menu_slide_clock = clock;
    }

    pub(crate) fn linked_slide_progress(&self, now_ns: u64, reduced: bool) -> Option<f32> {
        self.menu_slide_clock.linked_progress(
            ctk::StackTransition::Slide { vertical: false }.progress(&CAPY_METRICS.motion),
            now_ns,
            reduced,
        )
    }

    pub(crate) fn linked_slide_active(&self, now_ns: u64, reduced: bool) -> bool {
        self.menu_slide_clock.linked_active(
            ctk::StackTransition::Slide { vertical: false }.progress(&CAPY_METRICS.motion),
            now_ns,
            reduced,
        )
    }

    pub(crate) fn place_menu_page(
        &self, view: &layer_ui::PhoneMenuView, route: &PhoneMenuRoute, width: f32, metrics: &layer_ui_kit::CapyMetrics,
    ) -> Option<Arc<PlacedPhoneMenuPage>> {
        self.menu_pages.borrow_mut().place(view, route, width, metrics)
    }

    fn menu_geometry<'a>(&self, phone: &PhoneLayout, snap: &'a UiSnapshot, theme: &CapyTheme, now_ns: u64) -> Option<MenuFrameGeometry<'a>> {
        let view = snap.phone_menu.as_ref()?;
        let [slide_ext, live_ext] = [self.track.slide_extent(now_ns), SheetTrack::sample(&self.track, now_ns)];
        let route = snap.layout.phone.menu_navigation.current();
        let try_bar = (filter_try_bar_bounds(snap, phone), filter_try_bar(snap).is_some_and(canvas_bar_has_footer_controls));
        let (natural, extents) = (self.natural_open.get(), [slide_ext, live_ext]);
        let mut memo = self.menu_frame.borrow_mut();
        let fresh = memo.as_ref().is_some_and(|last| {
            let k = &last.0;
            Arc::ptr_eq(&k.view, view) && (&k.route, k.try_bar, k.natural, k.extents, k.theme, &k.phone) == (&route, try_bar, natural, extents, *theme, phone)
        });
        if !fresh {
            let policy = self.policy(phone, PhoneSheetKind::Menu, false);
            let covered = filter_try_bar(snap).is_some_and(|_| edge_sheet_filter_covered(&policy, slide_ext, live_ext, phone, filter_try_bar_bounds(snap, phone), theme));
            let footer_h = phone_menu_total_footer_height(view, filter_try_bar(snap).filter(|_| covered));
            let samples = EdgeSheetSample::menu_samples(phone.viewport, &policy, slide_ext, live_ext, footer_h, theme);
            let placed = self.place_menu_page(view, &route, samples.built.content_rect.width, &theme.metrics);
            let clips_content = EdgeSheetSample::uses_vertical_expanded_viewport(&policy);
            let key = MenuFrameKey { view: view.clone(), route, try_bar, natural, extents, theme: *theme, phone: phone.clone() };
            *memo = Some(Box::new((key, MenuFrame { samples, covered, footer_h, clips_content, placed })));
        }
        let frame = &memo.as_ref()?.1;
        Some(MenuFrameGeometry {
            samples: frame.samples, try_bar: filter_try_bar(snap).filter(|_| frame.covered), footer_h: frame.footer_h,
            content_clip_key: frame.clips_content.then(menu_content_clip_key), placed: frame.placed.clone(),
        })
    }

    pub(crate) fn apply_reduced_motion(&mut self, phone: Option<&PhoneLayout>, kb: bool, now_ns: u64) -> bool {
        let mut changed = self.track.apply_reduced_motion(now_ns);
        if !matches!(self.menu_slide_clock, PageSlideClock::Compositor) {
            self.menu_slide_clock = PageSlideClock::Compositor;
            changed = true;
        }
        if let (Some(phone), Some(kind)) = (phone, self.active) {
            let policy = self.policy(phone, kind, kb);
            let open_ext = policy.stops.get(1).copied().unwrap_or(1.0).max(1.0);
            self.track.set_reference_stops(0.0, open_ext);
        } else if self.active.is_none() && self.retiring.is_some() && !self.track.is_held() {
            self.retiring = None;
            self.track.snap_to(0, 0.0);
            changed = true;
        }
        changed
    }

    fn record_painter_stop(&mut self, policy: &PhoneSheetPolicy, stop: usize) {
        if policy.stops.len() <= 2 || stop == 0 { return; }
        let full = stop + 1 == policy.stops.len();
        if policy.kind.fits_open_to_full() {
            self.pinned_full = full;
        } else if self.keeps_stop && let Some(identity) = self.identity {
            self.left_full.insert(identity, full);
        }
    }

    fn retarget_fit(&mut self, policy: &PhoneSheetPolicy, target_stop: usize, now_ns: u64, reduced: bool) -> PageSlideClock {
        let open_ext = policy.stops.get(1).copied().unwrap_or(1.0).max(1.0);
        let from_ext = SheetTrack::sample(&self.track, now_ns);
        let to_ext = policy.stops.get(target_stop).copied().unwrap_or(open_ext);
        self.track.set_reference_stops(0.0, open_ext);
        let clock = Self::menu_slide_clock_for(from_ext, to_ext, Some(now_ns));
        match clock {
            PageSlideClock::Linked(_) => {
                let curve = ctk::StackTransition::Slide { vertical: false }.progress(&CAPY_METRICS.motion);
                self.track.link_transition(target_stop, to_ext, curve, now_ns, now_ns, reduced);
                if reduced { PageSlideClock::Compositor } else { clock }
            }
            PageSlideClock::Compositor => {
                self.track.snap_to(target_stop, to_ext);
                PageSlideClock::Compositor
            }
        }
    }

    fn fit_open_to_full_extent(&self, kind: PhoneSheetKind, phone: &PhoneLayout, snap: &UiSnapshot) -> Option<(PhoneSheetKind, f32)> {
        match kind {
            PhoneSheetKind::Menu => phone_menu_natural_extent(
                phone,
                snap,
                &snap.layout.phone.menu_navigation.current(),
                &mut self.menu_pages.borrow_mut(),
            ),
            PhoneSheetKind::Bar { slot } => snap.bar_view(slot)
                .filter(|bar| bar.mode.fits_phone_sheet())
                .and_then(|_| phone_settings_bar_natural_extent(phone, snap, slot, &self.settings_bar_fit)),
            _ => None,
        }
    }

    pub(crate) fn retained_key(
        &self, snap: &UiSnapshot, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool, theme: &CapyTheme, now_ns: u64,
    ) -> EdgeSheetRetainedKey {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, kind, kb, now_ns);
        let retiring = self.active != Some(kind) && self.retiring_kind() == Some(kind);
        edge_sheet_retained_key(&policy, retiring, slide_ext, live_ext, phone, filter_try_bar_bounds(snap, phone), theme)
    }

    pub(crate) fn live_translation(
        &self, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool, theme: &CapyTheme, now_ns: u64,
    ) -> [f32; 2] {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, kind, kb, now_ns);
        let (_, off) = EdgeSheetSample::live_offset_slide(phone.viewport, &policy, slide_ext, live_ext, theme);
        off
    }

    pub(crate) fn edge(&self, phone: &PhoneLayout, kb: bool, theme: &CapyTheme, now_ns: u64) -> Option<SheetEdge> {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, self.active?, kb, now_ns);
        if !policy.show_grip || policy.layout.full_page { return None; }
        let (rect, _) = EdgeSheetSample::live_offset_slide(phone.viewport, &policy, slide_ext, live_ext, theme);
        Some(SheetEdge { rect, edge: policy.edge })
    }

    pub(crate) fn current_visible_bounds(
        &self, phone: &PhoneLayout, kb: bool, theme: &CapyTheme, now_ns: u64,
    ) -> Option<Bounds> {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, self.active.or_else(|| self.retiring_kind())?, kb, now_ns);
        Some(rect_to_bounds(EdgeSheetSample::live_offset_slide(phone.viewport, &policy, slide_ext, live_ext, theme).0))
    }

    pub(crate) fn filter_try_covered(
        &self, snap: &UiSnapshot, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool, theme: &CapyTheme, now_ns: u64,
    ) -> bool {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, kind, kb, now_ns);
        edge_sheet_filter_covered(&policy, slide_ext, live_ext, phone, filter_try_bar_bounds(snap, phone), theme)
    }

    fn sync_natural_open(&self, phone: &PhoneLayout, snap: &UiSnapshot, palette_history_expanded: bool) {
        if let Some(kind) = active_sheet_in(snap) {
            let measured = if kind.fits_open_to_full() {
                self.fit_open_to_full_extent(kind, phone, snap).map(|(k, ext)| (k, layer_ui::SheetFit::natural(ext)))
            } else if is_drawer_kind(kind) {
                phone_drawer_natural_extent(phone, snap, palette_history_expanded)
            } else {
                None
            };
            if let Some((k, ext)) = measured {
                self.natural_open.set(Some((k, ext)));
                return;
            }
        }
        if self.natural_open.get().is_some_and(|(k, _)| is_drawer_kind(k) || k.fits_open_to_full()) {
            self.natural_open.set(None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_snapshot(
        &mut self, prev: Option<&Arc<UiSnapshot>>, next: &UiSnapshot,
        phone: Option<&PhoneLayout>, flags: PhoneFrameFlags, menu_swipe_committed: bool, now_ns: u64, reduced: bool,
    ) {
        let kb = flags.kb;
        let Some(phone) = phone else {
            (self.active, self.retiring, self.identity) = (None, None, None);
            let _ = self.clear_hold();
            (self.pinned_full, self.menu_instance, self.menu_slide_clock) = (false, None, PageSlideClock::Compositor);
            self.track.snap_to(0, 0.0);
            self.last_policy = None;
            return;
        };
        let next_active = active_sheet_in(next);
        let next_identity = next_active.map(|kind| kind.identity(next.customization.drawer.as_ref()));
        self.dismissing = self.dismissing.filter(|&s| next_active.is_some() && s == next.layout.phone.sheet_serial);
        if next_active.is_some() {
            self.sync_natural_open(phone, next, flags.palette_history_expanded);
        }
        match (self.active, next_active) {
            (None, None) => {}
            (Some(old), None) => {
                let policy = self.policy(phone, old, kb);
                let live_ext = SheetTrack::sample(&self.track, now_ns);
                (self.active, self.identity, self.last_kb_expanded, self.last_policy, self.stop_before_search) = (None, None, false, None, None);
                let _ = self.clear_hold();
                (self.pinned_full, self.menu_instance, self.menu_slide_clock) = (false, None, PageSlideClock::Compositor);
                if reduced || live_ext <= 0.5 {
                    self.retiring = None;
                    self.track.snap_to(0, 0.0);
                } else {
                    self.retiring = prev.map(|p| (old, p.clone()));
                    self.animate_stop(&policy, 0, now_ns, false);
                }
            }
            (Some(kind), Some(new)) if kind == new && self.identity == next_identity => {
                if kind == PhoneSheetKind::Menu {
                    let next_instance = MenuInstance::of(next);
                    if self.menu_instance != next_instance {
                        self.menu_instance = next_instance;
                        let policy = self.policy(phone, kind, kb);
                        self.last_policy = Some(policy.clone());
                        self.track.set_reveal_gap(EdgeSheetSample::reveal_gap(phone.viewport, &policy));
                        let open_ext = policy.stops.get(1.min(policy.stops.len().saturating_sub(1))).copied().unwrap_or(1.0);
                        self.track.set_reference_stops(0.0, open_ext);
                        if menu_swipe_committed && self.track.has_progress_link() {
                            return;
                        }
                        if !self.track.is_held() {
                            let target_stop = self.menu_fit_stop(phone, &policy, kb);
                            if menu_swipe_committed {
                                self.animate_stop(&policy, target_stop, now_ns, reduced);
                            } else {
                                self.menu_slide_clock = self.retarget_fit(&policy, target_stop, now_ns, reduced);
                            }
                        }
                        return;
                    }
                }
                let policy = self.policy(phone, kind, kb);
                self.sync_policy_stops(phone, &policy, flags, now_ns, reduced);
            }
            (prev_kind, Some(new)) => {
                let next_kb = prev_kind.is_none() && kb;
                let policy = self.policy(phone, new, next_kb);
                self.track.set_reveal_gap(EdgeSheetSample::reveal_gap(phone.viewport, &policy));
                let prev_started_expanded = prev_kind.is_some_and(|k| self.policy(phone, k, kb).starts_expanded);
                (self.retiring, self.active, self.identity) = (None, Some(new), next_identity);
                self.keeps_stop = new.keeps_stop(next.customization.drawer.as_ref());
                let _ = self.clear_hold();
                (self.pinned_full, self.menu_slide_clock) = (false, PageSlideClock::Compositor);
                self.menu_instance = MenuInstance::of(next).filter(|_| new == PhoneSheetKind::Menu);
                (self.last_kb_expanded, self.last_policy, self.stop_before_search) = (kb && phone.keyboard > 0.0, Some(policy.clone()), None);
                let max_stop = policy.stops.len().saturating_sub(1);
                let keyboard_open = next_kb && phone.keyboard > 0.0;
                if prev_kind.is_none() && self.track.stop() == 0 && !self.track.settling(now_ns) {
                    self.track.snap_to(0, 0.0);
                }
                let left_full = next_identity.and_then(|identity| self.left_full.get(&identity).copied());
                let target = match left_full.filter(|_| !policy.starts_expanded && !keyboard_open) {
                    Some(true) => max_stop,
                    Some(false) => 1.min(max_stop),
                    None if prev_kind.is_none() || prev_started_expanded || policy.starts_expanded || keyboard_open => policy.initial_stop,
                    None => self.track.stop().clamp(1.min(max_stop), max_stop),
                };
                self.animate_stop(&policy, target, now_ns, reduced);
            }
        }
    }

    fn sync_policy_stops(&mut self, phone: &PhoneLayout, policy: &PhoneSheetPolicy, flags: PhoneFrameFlags, now_ns: u64, reduced: bool) {
        self.track.set_reveal_gap(EdgeSheetSample::reveal_gap(phone.viewport, policy));
        let relaid = self.last_policy.as_ref().is_none_or(|last| last.layout != policy.layout);
        let last = relaid.then(|| self.last_policy.replace(policy.clone())).flatten();
        if self.track.is_held() { return; }
        let stops_changed = last.as_ref().or(self.last_policy.as_ref()).is_some_and(|last| last.stops != policy.stops);
        if stops_changed { self.last_policy = Some(policy.clone()); }
        let (kb_expanded, max_stop) = (flags.kb && phone.keyboard > 0.0, policy.stops.len().saturating_sub(1));
        let kb_changed = std::mem::replace(&mut self.last_kb_expanded, kb_expanded) != kb_expanded;
        if kb_changed && kb_expanded && flags.searching && policy.edge == layer_ui::Edge::Bottom {
            self.stop_before_search.get_or_insert(self.track.stop());
        }
        let search_ended = (!flags.searching).then(|| self.stop_before_search.take()).flatten();
        if self.track.is_linked() && !kb_changed && !relaid && !stops_changed && search_ended.is_none() {
            return;
        }
        let desired = if self.track.stop() == 0 && self.dismissing.is_some() {
            0
        } else if let Some(stop) = search_ended {
            stop.clamp(1.min(max_stop), max_stop)
        } else if kb_changed {
            policy.target_stop_for_keyboard(self.track.stop().max(1.min(max_stop)), flags.kb, phone.keyboard)
        } else if self.pinned_full {
            max_stop
        } else {
            self.track.stop().clamp(1.min(max_stop), max_stop)
        };
        if !relaid && !stops_changed && desired == self.track.stop() { return; }
        if let Some(last) = last.filter(|last| last.edge == policy.edge) {
            let (slide_ext, live_ext) = (self.track.slide_extent(now_ns), SheetTrack::sample(&self.track, now_ns));
            let presented = EdgeSheetSample::leading_edge_slide(phone.viewport, &last, slide_ext, live_ext);
            let travel = EdgeSheetSample::travel_for_leading_edge(phone.viewport, policy, slide_ext, presented);
            self.track.shift(travel - live_ext);
        }
        if policy.kind.fits_open_to_full()
            && stops_changed
            && !kb_changed
            && !matches!(self.track.motion_mode_at(now_ns), SheetMotionMode::Reveal { .. })
            && SheetTrack::sample(&self.track, now_ns) > 0.5
        {
            self.retarget_fit(policy, desired, now_ns, reduced);
        } else {
            self.animate_stop(policy, desired, now_ns, reduced);
        }
    }

    pub(crate) fn step(&mut self, phone: Option<&PhoneLayout>, flags: PhoneFrameFlags, now_ns: u64, reduced: bool) -> (f32, bool) {
        let kb = flags.kb;
        let mut settled = if reduced { self.apply_reduced_motion(phone, kb, now_ns) } else { false };
        if let (Some(phone), Some(kind)) = (phone, self.active) {
            let policy = self.policy(phone, kind, flags.kb);
            self.sync_policy_stops(phone, &policy, flags, now_ns, reduced);
        }
        let was_linked = self.track.is_linked();
        settled |= self.track.finish(now_ns);
        if !self.track.is_linked()
            && !self.linked_slide_active(now_ns, reduced)
            && !matches!(self.menu_slide_clock, PageSlideClock::Compositor)
        {
            self.menu_slide_clock = PageSlideClock::Compositor;
            settled = true;
        }
        if was_linked && !self.track.is_linked() && let (Some(phone), Some(kind)) = (phone, self.active) {
            let policy = self.policy(phone, kind, kb);
            let open_ext = policy.stops.get(1).copied().unwrap_or(1.0);
            self.track.set_reference_stops(0.0, open_ext);
        }
        if self.active.is_none() && !self.track.is_held() && !self.track.settling(now_ns) {
            self.retiring = None;
            return (0.0, settled);
        }
        if phone.is_none() || self.active.or_else(|| self.retiring_kind()).is_none() {
            return (0.0, settled);
        }
        (self.track.progress(now_ns), settled)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present(
        &self, out: &mut CapyPaintCtx<'_>, allocator: &ctk::StableTransformPool<PropertyTarget>,
        phone: &PhoneLayout, kind: PhoneSheetKind, footer_h: f32, kb: bool, theme: &CapyTheme, now_ns: u64,
        root_transform: bool,
    ) -> PresentedPhoneSheet {
        let (policy, slide_ext, live_ext) = self.sample_inputs(phone, kind, kb, now_ns);
        let retiring = self.active != Some(kind) && self.retiring_kind() == Some(kind);
        let sample = EdgeSheetSample::for_retained_slide(phone.viewport, &policy, slide_ext, live_ext, footer_h, theme);
        let transform = if root_transform {
            let tx = allocator.id_for(PropertyTarget::PhoneSheet);
            out.set_root_transform(tx);
            tx
        } else {
            let (_, off) = EdgeSheetSample::live_offset_slide(phone.viewport, &policy, slide_ext, live_ext, theme);
            out.alloc_transform(allocator, PropertyTarget::PhoneSheet, off, [1.0, 1.0])
        };
        PresentedPhoneSheet { sample, transform, retiring }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_grip(
        &mut self, phone: &PhoneLayout, ev: &PointerEvent, on_grip: bool, kb: bool, reduced: bool,
        presented_serial: Option<u64>,
    ) -> Update<AppIntent> {
        let Some(kind) = self.active else { return Update::ignored() };
        let policy = self.policy(phone, kind, kb);
        let spec = Self::settle_spec(&policy);
        if !self.track.holds(ev) {
            if !on_grip || !ev.phase.starts_contact() { return Update::ignored(); }
            let (axis, sign) = edge_sheet_axis_sign(policy.edge);
            if !self.track.begin_grip(kind, ev, axis, sign) { return Update::ignored(); }
            self.held_sheet_serial = presented_serial;
            self.held_press = Some(ev.press_or_alloc());
            return Update::consumed().with_capture().with_rebuild();
        }
        match self.track.grip_pointer(&spec, ev, reduced) {
            SheetTrackStep::Ignored => Update::ignored(),
            SheetTrackStep::Held => Update::consumed().with_capture(),
            SheetTrackStep::Moved => Update::consumed().with_rebuild(),
            SheetTrackStep::Released { stop: 0, .. } => {
                let sheet = self.clear_hold();
                self.dismissing = sheet;
                Update::intent(AppIntent::from(UiAction::Phone {
                    action: PhoneAction::DismissSheet { sheet },
                })).with_release().with_rebuild()
            }
            SheetTrackStep::Released { stop, .. } => {
                let _ = self.clear_hold();
                self.record_painter_stop(&policy, stop);
                Update::consumed().with_release().with_rebuild()
            }
            SheetTrackStep::Tapped | SheetTrackStep::Cancelled => {
                let _ = self.clear_hold();
                Update::consumed().with_release().with_rebuild()
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct PhonePagerHost {
    track: PageSwipeTrack<usize>,
    last_switch_seq: u64,
    pending: bool,
    pub(crate) name_bar: RefCell<WorkspaceNameBarState>,
    held_press: Option<ctk::PressId>,
    adoption_serial: Option<u64>,
    landscape: bool,
    stride: f32,
    last_count: usize,
    last_active: usize,
}

impl PhonePagerHost {
    pub(crate) fn last_switch_seq(&self) -> u64 { self.last_switch_seq }

    pub(crate) fn cursor(&self, snap: Option<&UiSnapshot>, now_ns: u64) -> f32 {
        let active = snap.and_then(|s| s.phone_workspace_index()).unwrap_or(self.last_active);
        active as f32 + self.offset_pages(now_ns)
    }

    fn begin(&mut self, active: usize, count: usize, adoption_serial: u64, phone: &PhoneLayout, press: ctk::PressId, start: SwipeClaimStart) {
        (self.landscape, self.stride, self.last_count, self.last_active) = (
            phone.landscape,
            phone_pager_stride(phone),
            count,
            active,
        );
        (self.held_press, self.adoption_serial) = (Some(press), Some(adoption_serial));
        let initial = PageSwipeTrack::sample(&self.track, start.now_ns);
        let initial = match (active == 0, active + 1 >= count) {
            (true, true) => 0.0,
            (true, false) => initial.min(0.0),
            (false, true) => initial.max(0.0),
            (false, false) => initial,
        };
        self.track.press_owned(active, press, phone_pager_along(self.landscape, start.origin), 1.0, initial, start.device_ns, start.now_ns);
        self.name_bar.borrow_mut().begin_swipe();
    }

    fn drag(&mut self, count: usize, pos: [f32; 2], device_ns: u64, now_ns: u64, reduced: bool) {
        let active = self.track.payload().copied().unwrap_or(self.last_active);
        let _ = self.track.drag(&phone_pager_settle_spec(count, active, self.stride), phone_pager_along(self.landscape, pos), device_ns, now_ns, reduced);
    }

    fn pointer(&mut self, snap: &UiSnapshot, ev: &PointerEvent, reduced: bool) -> Update<AppIntent> {
        let (count, active) = (
            snap.phone_workspace_pages.len(),
            self.track.payload().copied().or_else(|| snap.phone_workspace_index()).unwrap_or(0),
        );
        match self.track.pointer(&phone_pager_settle_spec(count, active, self.stride), ev, phone_pager_along(self.landscape, ev.pos), reduced) {
            SwipeStep::Released { target, .. } => {
                self.held_press = None;
                let adoption_serial = self.adoption_serial.take();
                let mut upd = Update::consumed().with_release().with_rebuild();
                let next_i = if target < -1.0 {
                    active.checked_add(1).filter(|&i| i < count)
                } else if target > 1.0 {
                    active.checked_sub(1)
                } else {
                    None
                };
                if let Some(to) = next_i.and_then(|i| snap.phone_workspace_pages.get(i)) {
                    upd.push_intent(AppIntent::from(UiAction::Phone {
                        action: PhoneAction::BeginWorkspaceSwitch { target: to.id.clone(), adoption_serial },
                    }));
                }
                upd
            }
            SwipeStep::Cancelled => {
                (self.held_press, self.adoption_serial) = (None, None);
                SwipeStep::Cancelled.update()
            }
            step => step.update(),
        }
    }

    fn sync_snapshot(&mut self, snap: &UiSnapshot, phone: Option<&PhoneLayout>, now_ns: u64, reduced: bool) {
        let Some(phone) = phone else { self.reset(); return; };
        if self.track.is_active() && self.landscape != phone.landscape {
            self.reset();
            return;
        }
        self.last_count = snap.phone_workspace_pages.len();
        self.pending = snap.layout.phone.pending_workspace_switch.is_some();
        if let Some(active) = snap.phone_workspace_index() { self.last_active = active; }
        if let Some(event) = snap.layout.phone.last_workspace_switch
            && event.seq > self.last_switch_seq
        {
            self.last_switch_seq = event.seq;
            let stride = self.stride.max(1.0);
            match event.outcome {
                PhoneWorkspaceSwitchOutcome::Committed => {
                    let delta = if event.target_index > event.from_index { stride } else { -stride };
                    let spec = phone_pager_settle_spec(self.last_count, event.target_index, stride);
                    self.track.rebase_after_commit(delta, &spec, now_ns, reduced);
                }
                PhoneWorkspaceSwitchOutcome::Refused => {
                    let spec = phone_pager_settle_spec(self.last_count, self.last_active, stride);
                    self.track.retarget_home(&spec, now_ns, reduced);
                }
            }
        }
    }

    fn step(&mut self, switch_pending: bool, now_ns: u64) -> bool {
        let settled = self.track.finish(now_ns);
        let mut bar = self.name_bar.borrow_mut();
        if !self.track.is_held() && !self.track.settling(now_ns) && !switch_pending && bar.is_active() {
            bar.arm_hold(now_ns);
        }
        let name_done = bar.step(now_ns);
        settled || name_done
    }

    fn offset_px(&self, now_ns: u64) -> f32 { PageSwipeTrack::sample(&self.track, now_ns) }
    fn offset_pages(&self, now_ns: u64) -> f32 { if self.stride <= 1.0 { 0.0 } else { -self.offset_px(now_ns) / self.stride } }
    fn reset(&mut self) {
        self.track.snap_home();
        self.pending = false;
        (self.held_press, self.adoption_serial) = (None, None);
        self.name_bar.borrow_mut().hide();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuInstance {
    sheet: u64,
    menu: u64,
    route: PhoneMenuRoute,
}

impl MenuInstance {
    fn of(snap: &UiSnapshot) -> Option<Self> {
        menu_open(snap).then(|| Self {
            sheet: snap.layout.phone.sheet_serial,
            menu: snap.layout.phone.menu_serial,
            route: snap.layout.phone.menu_navigation.current(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MenuBack {
    from: MenuInstance,
    to: PhoneMenuRoute,
    sent: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuBackDecision { Pending, Consumed, Refused, Superseded }

impl MenuBack {
    fn decide(&self, next: Option<&MenuInstance>, acked_action_seq: u64, held: bool) -> MenuBackDecision {
        match (next, self.sent) {
            (Some(next), sent) if *next == self.from => {
                if held || sent.is_some_and(|seq| seq > acked_action_seq) { MenuBackDecision::Pending } else { MenuBackDecision::Refused }
            }
            (Some(next), Some(_)) if next.sheet == self.from.sheet && next.menu == next_phone_serial(self.from.menu) && next.route == self.to => {
                MenuBackDecision::Consumed
            }
            _ => MenuBackDecision::Superseded,
        }
    }
}

#[derive(Default)]
struct PhoneMenuSwipeHost {
    track: PageSwipeTrack<u64>,
    back: Option<MenuBack>,
    held_press: Option<ctk::PressId>,
    width: f32,
}

impl PhoneMenuSwipeHost {
    #[allow(clippy::too_many_arguments)]
    fn begin(&mut self, key: u64, press: ctk::PressId, back: MenuBack, width: f32, rtl: bool, initial: f32, start: SwipeClaimStart, pickup_now_ns: u64) {
        let width = width.max(1.0);
        (self.back, self.width, self.held_press) = (Some(back), width, Some(press));
        self.track.press_owned(key, press, start.origin[0], SwipeDirection::from_rtl_back(rtl).sign(), initial.clamp(0.0, width), start.device_ns, pickup_now_ns);
    }
    fn send_back(&mut self, ack_floor: u64) -> Option<(PhoneMenuRoute, u64)> {
        let back = self.back.as_mut().filter(|back| back.sent.is_none() && !self.track.is_held())?;
        back.sent = Some(ack_floor);
        Some((back.from.route.clone(), back.from.menu))
    }
    fn current_handoff(&self) -> Option<ctk::PageSwipeHandoff> {
        let &from_page = self.track.payload()?;
        Some(ctk::PageSwipeHandoff {
            settle: self.track.settle(),
            from_page: Some(from_page),
            committed: self.track.committed() == Some(true),
        })
    }
    fn step(&mut self, now_ns: u64) -> bool {
        if self.back.as_ref().is_some_and(|back| back.sent.is_some()) { return false; }
        let d = self.track.finish(now_ns);
        if !self.track.is_active() { (self.back, self.held_press) = (None, None); }
        d
    }
    fn clear_active(&mut self) {
        self.track.snap_home();
        (self.back, self.held_press) = (None, None);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum RailReveal { Settled, #[default] Withheld, Fading(ctk::PopupFade, u64) }

impl RailReveal {
    pub(crate) fn is_withheld(self) -> bool { matches!(self, Self::Withheld) }
    pub(crate) fn is_fading(self) -> bool { matches!(self, Self::Fading(..)) }
    pub(crate) fn fade_origin(self) -> Option<u64> { match self { Self::Fading(_, at) => Some(at), _ => None } }
    pub(crate) fn sync(&mut self, covering: bool, ready: bool, now_ns: u64, instant: bool, motion: ctk::PopupMotion) -> bool {
        if covering { *self = Self::Withheld; return false; }
        match self {
            Self::Settled => false,
            Self::Withheld if !ready => false,
            Self::Withheld => match ctk::PopupFade::enter(motion, instant, now_ns) {
                Some(mut fade) => { fade.step(now_ns); *self = Self::Fading(fade, now_ns); false }
                None => { *self = Self::Settled; true }
            },
            Self::Fading(fade, _) => if instant || !fade.step(now_ns) { *self = Self::Settled; true } else { false },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PhoneSheetGeom {
    viewport: [u32; 2],
    insets: [u32; 4],
    safe_area: [u32; 4],
    gesture_insets: [u32; 4],
    keyboard: u32,
    palette_history_expanded: bool,
}

impl PhoneSheetGeom {
    fn of(phone: &PhoneLayout, palette_history_expanded: bool) -> Self {
        Self {
            viewport: phone.viewport.map(f32::to_bits),
            insets: phone.insets.map(f32::to_bits),
            safe_area: phone.safe_area.map(f32::to_bits),
            gesture_insets: phone.gesture_insets.map(f32::to_bits),
            keyboard: phone.keyboard.to_bits(),
            palette_history_expanded,
        }
    }
}

pub(crate) struct PhoneHostState {
    pub(crate) sheet: PhoneSheetHost,
    pub(crate) pager: PhonePagerHost,
    menu_swipe: PhoneMenuSwipeHost,
    pub(crate) menu_nav: ctk::InlineMenuNav,
    pub(crate) drawer_scroll: ScrollView,
    pub(crate) sliders: PhoneEdgeSliderController<crate::panels::BrushRailTarget>,
    pub(crate) rail_reveal: RailReveal,
    slider_optimistic: [ctk::OptimisticValue<f32>; 2],
    slider_preview_generation: u64,
    reorder_held_press: Option<ctk::PressId>,
    reorder_cancel_gen: u64,
    name_bar_viewport: [f32; 2],
    menu_page: Option<ctk::PageSlide>,
    pub(crate) tile_editing: bool,
    pub(crate) quick_menu_drag_ghost: Option<Rect>,
    pub(crate) tool_preview: Option<crate::overlays::ToolPreviewDrag>,
    pub(crate) keyboard_focused: bool,
    invalidated_presses: Vec<ctk::PressId>,
    last_toolbar_gen: u64,
    last_toolbar_ctx: Option<ToolbarContext>,
    last_workspace_id: Option<String>,
    last_adoption_serial: u64,
    last_landscape: Option<bool>,
    phone_sheet_geom: Option<PhoneSheetGeom>,
    last_turn_generation: u64,
    last_phone_active: bool,
    last_now_ns: u64,
    last_reduced: bool,
}

impl PhoneHostState {
    pub(crate) fn new() -> Self {
        Self {
            sheet: PhoneSheetHost::default(),
            pager: PhonePagerHost::default(),
            menu_swipe: PhoneMenuSwipeHost::default(),
            menu_nav: ctk::InlineMenuNav::new(OverlayScroll::PhoneMenu.key()),
            drawer_scroll: ScrollView::new(OverlayScroll::PhoneDrawer.key()),
            sliders: PhoneEdgeSliderController::new(),
            rail_reveal: RailReveal::Withheld,
            slider_optimistic: Default::default(),
            slider_preview_generation: 0,
            reorder_held_press: None,
            reorder_cancel_gen: 0,
            name_bar_viewport: [0.0; 2],
            menu_page: None,
            tile_editing: false,
            quick_menu_drag_ghost: None,
            tool_preview: None,
            keyboard_focused: false,
            invalidated_presses: Vec::new(),
            last_toolbar_gen: 0,
            last_toolbar_ctx: None,
            last_workspace_id: None,
            last_adoption_serial: 0,
            last_landscape: None,
            phone_sheet_geom: None,
            last_turn_generation: 0,
            last_phone_active: false,
            last_now_ns: 0,
            last_reduced: false,
        }
    }

    fn begin_pager(&mut self, snap: &UiSnapshot, active: usize, phone: &PhoneLayout, press: ctk::PressId, start: SwipeClaimStart) {
        self.name_bar_viewport = phone.viewport;
        self.pager.begin(active, snap.phone_workspace_pages.len(), snap.workspace_adoption_serial, phone, press, start);
    }

    pub(crate) fn workspace_name_bar_face(
        &mut self,
        snap: &UiSnapshot,
        phone: &PhoneLayout,
        theme: &CapyTheme,
    ) -> Option<crate::host::SettingsBarFace> {
        if self.name_bar_viewport != [0.0; 2] && self.name_bar_viewport != phone.viewport {
            self.name_bar_viewport = phone.viewport;
            self.pager.reset();
        }
        if phone.hidden || snap.phone_workspace_pages.is_empty() || !self.pager.name_bar.borrow().is_shown() {
            return None;
        }
        let names: Vec<Arc<str>> = snap.phone_workspace_pages.iter().map(|p| Arc::from(p.name.as_str())).collect();
        let refs: Vec<&str> = names.iter().map(Arc::as_ref).collect();
        let rect = self.pager.name_bar.borrow_mut().place(bounds_to_rect(phone.bar_area()), theme, &refs);
        let active = snap.phone_workspace_index().unwrap_or(0);
        (!rect.is_empty()).then_some(crate::host::SettingsBarFace::WorkspaceName {
            rect,
            names,
            active,
            landscape: phone.landscape,
        })
    }

    pub(crate) fn has_active_drag(&self) -> bool {
        self.sheet.is_held() || self.pager.track.is_held() || self.menu_swipe.track.is_held() || self.sliders.is_dragging()
    }

    pub(crate) fn has_layout_motion(&self) -> bool {
        self.sheet.has_motion(self.last_now_ns)
            || self.pager.track.settling(self.last_now_ns)
            || self.menu_swipe.track.settling(self.last_now_ns)
            || self.sliders.is_settling(self.last_now_ns)
            || self.rail_reveal.is_fading()
    }

    pub(crate) fn last_now_ns(&self) -> u64 { self.last_now_ns }
    pub(crate) fn menu_swipe_sample(&self, now_ns: u64) -> f32 { PageSwipeTrack::sample(&self.menu_swipe.track, now_ns) }
    pub(crate) fn menu_swipe_handoff(&self) -> Option<ctk::PageSwipeHandoff> { self.menu_swipe.current_handoff() }

    fn sync_menu_swipe_height(&mut self, now_ns: u64) {
        if !self.sheet.track.has_progress_link() {
            return;
        }
        if self.sheet.active() != Some(PhoneSheetKind::Menu) || self.sheet.is_held() {
            return;
        }
        let p = (PageSwipeTrack::sample(&self.menu_swipe.track, now_ns) / self.menu_swipe.width.max(1.0)).clamp(0.0, 1.0);
        let committed = self.menu_swipe.track.committed() == Some(true);
        let _ = self.sheet.track.update_progress_link(committed, p);
    }

    fn follow_menu_swipe_at(&mut self, now_ns: u64) {
        if self.menu_swipe.track.is_active() {
            self.sync_menu_swipe_height(now_ns);
        }
    }

    fn pick_up_menu_page(&mut self, phone: Option<&PhoneLayout>, page: u64, sign: f32, now_ns: u64, reduced: bool) -> f32 {
        self.follow_menu_swipe_at(now_ns);
        let live = &self.menu_swipe.track;
        let x = if live.is_active() && live.payload() == Some(&page) && live.committed() != Some(true) {
            PageSwipeTrack::sample(live, now_ns)
        } else {
            self.menu_page.filter(|slide| slide.page == page).map_or(0.0, |slide| sign * slide.motion.offset_at(now_ns))
        };
        if let Some(phone) = phone { self.sheet.release_menu_link(phone, self.keyboard_focused, now_ns, reduced); }
        x
    }

    pub(crate) fn send_menu_back(&mut self, ack_floor: u64) -> Option<(PhoneMenuRoute, u64)> { self.menu_swipe.send_back(ack_floor) }

    fn retire_menu_back(
        &mut self, next: Option<&MenuInstance>, phone: Option<&PhoneLayout>, now_ns: u64, reduced: bool,
        handoff: &mut impl FnMut(Option<ctk::PageSwipeHandoff>),
    ) {
        let Some(back) = self.menu_swipe.back.take() else { return };
        if self.menu_swipe.track.is_held() { self.mark_press(self.menu_swipe.held_press); }
        self.menu_swipe.held_press = None;
        self.follow_menu_swipe_at(now_ns);
        if let Some(phone) = phone { self.sheet.release_menu_link(phone, self.keyboard_focused, now_ns, reduced); }
        let same_sheet = next.filter(|next| next.sheet == back.from.sheet);
        if same_sheet.is_some_and(|next| next.route == back.from.route) {
            handoff(None);
            let spec = phone_menu_swipe_settle_spec(self.menu_swipe.width);
            self.menu_swipe.track.retarget_home(&spec, now_ns, reduced);
        } else {
            handoff(same_sheet.and_then(|_| self.menu_swipe.current_handoff()));
            self.menu_swipe.clear_active();
        }
    }

    fn step_menu_swipe(&mut self, phone: Option<&PhoneLayout>, kb: bool, now_ns: u64) -> bool {
        let committed = self.menu_swipe.track.committed() == Some(true);
        let settled = self.menu_swipe.step(now_ns);
        if self.menu_swipe.track.is_active() {
            self.sync_menu_swipe_height(now_ns);
        } else if !self.sheet.is_held() {
            if self.sheet.track.has_progress_link()
                && self.sheet.active() == Some(PhoneSheetKind::Menu)
            {
                self.sheet.track.finish_progress_link(committed);
                if let Some(phone) = phone {
                    let policy = self.sheet.policy(phone, PhoneSheetKind::Menu, kb);
                    let open_ext = policy.stops.get(1).copied().unwrap_or(1.0);
                    self.sheet.track.set_reference_stops(0.0, open_ext);
                }
            }
            if matches!(self.sheet.page_slide_clock(), PageSlideClock::Linked(None)) {
                self.sheet.set_menu_slide_clock(PageSlideClock::Compositor);
            }
        }
        settled
    }

    pub(crate) fn apply_reduced_motion(
        &mut self, phone: Option<&PhoneLayout>, kb: bool, now_ns: u64, mut handoff: impl FnMut(Option<ctk::PageSwipeHandoff>),
    ) -> bool {
        let mut changed = self.menu_page.take().is_some();
        if self.menu_swipe.track.apply_reduced_motion(now_ns) {
            if let Some(h) = self.menu_swipe.current_handoff() { handoff(Some(h)); }
            let _ = self.step_menu_swipe(phone, kb, now_ns);
            changed = true;
        }
        changed |= self.sheet.apply_reduced_motion(phone, kb, now_ns);
        changed
    }

    pub(crate) fn take_invalidated_presses(&mut self) -> Vec<ctk::PressId> {
        std::mem::take(&mut self.invalidated_presses)
    }

    fn mark_press(&mut self, press: Option<ctk::PressId>) {
        if let Some(press) = press && !self.invalidated_presses.contains(&press) {
            self.invalidated_presses.push(press);
        }
    }

    pub(crate) fn slider_preview_generation(&self) -> u64 {
        self.slider_preview_generation
    }

    pub(crate) fn slider_popup_entry(
        &self,
        snap: &UiSnapshot,
    ) -> Option<ctk_scene::SurfaceEntry> {
        snap.phone_bar.as_ref()?;
        let generation = self.slider_preview_generation();
        let index = if let Some((index, _)) = self.sliders.second_tap() {
            index
        } else {
            let idx = self.sliders.slider().preview_tile()? as usize;
            if idx >= 2 || snap.controls.resolve_phone_slider(idx).is_none() {
                return None;
            }
            idx
        };
        Some(layer_ui_kit::components::brush_slider::brush_slider_preview_entry(
            generation,
            layer_ui_kit::components::header::phone::phone_slider_steer(index),
            None,
        ))
    }

    pub(crate) fn has_open_slider_preview(&self) -> bool {
        self.sliders.has_open_preview()
    }

    pub(crate) fn slider_value(&self, index: usize, fallback: f32) -> f32 {
        self.slider_optimistic[index].get().copied().unwrap_or(fallback)
    }

    pub(crate) fn slider_fills(&self, snap: &UiSnapshot) -> [f32; 2] {
        let fallback = snap.phone_slider_fills();
        std::array::from_fn(|i| {
            let Some(&value) = self.slider_optimistic[i].get() else {
                return fallback[i];
            };
            snap.controls.resolve_phone_slider(i).map_or(fallback[i], |bound| {
                resolve_slider_fill_and_text(&bound.field.numeric, value).0
            })
        })
    }

    pub(crate) fn dismiss_slider_preview(&mut self, reduced: bool) -> bool {
        self.sliders.dismiss_preview(self.last_now_ns, reduced)
    }

    pub(crate) fn dismiss_slider_preview_at(&mut self, now_ns: u64, reduced: bool) -> bool {
        self.last_now_ns = self.last_now_ns.max(now_ns);
        self.sliders.dismiss_preview(self.last_now_ns, reduced)
    }

    pub(crate) fn sync_slider_keyboard_focus(&mut self, focused: Option<accesskit::NodeId>, now_ns: u64, reduced: bool) -> bool {
        let states = [0, 1].map(|i| focused == Some(PhonePart::Slider(i).node()));
        let before = [0, 1].map(|i| self.sliders.is_open(i));
        self.sliders.sync_keyboard_focus(states, now_ns, reduced);
        before != [0, 1].map(|i| self.sliders.is_open(i))
    }

    pub(crate) fn step_timers(&mut self, now_ns: u64, reduced: bool) -> bool {
        (self.last_now_ns, self.last_reduced) = (now_ns, reduced);
        let pager_changed = self.pager.step(self.pager.pending, now_ns);
        let slider_changed = self.sliders.step(now_ns);
        pager_changed || slider_changed
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_snapshot(
        &mut self, prev: Option<&Arc<UiSnapshot>>, next: &UiSnapshot,
        phone: Option<&PhoneLayout>, flags: PhoneFrameFlags, now_ns: u64, reduced: bool,
        mut handoff: impl FnMut(Option<ctk::PageSwipeHandoff>),
    ) -> bool {
        (self.last_now_ns, self.last_reduced, self.keyboard_focused) = (now_ns, reduced, flags.kb);
        let (active_phone, next_landscape) = (phone.is_some(), phone.map(|p| p.landscape));
        let turned = next.phone_turn_generation != self.last_turn_generation;
        self.last_turn_generation = next.phone_turn_generation;
        let reset = active_phone != self.last_phone_active || (active_phone && next_landscape != self.last_landscape) || turned;
        if reset {
            let sheet_press = self.sheet.cancel_held_before_replace(phone, flags.kb, now_ns, reduced);
            self.mark_press(sheet_press);
            self.mark_press(self.pager.held_press);
            self.mark_press(self.menu_swipe.held_press);
            for press in self.sliders.held_presses().collect::<Vec<_>>() {
                self.mark_press(Some(press));
            }
            self.mark_press(self.reorder_held_press);
            self.reorder_held_press = None;
            self.reorder_cancel_gen = self.reorder_cancel_gen.wrapping_add(1);
            self.tile_editing = false;
            self.pager.reset();
            handoff(None);
            self.menu_swipe.clear_active();
            let _ = self.sliders.cancel(now_ns, reduced);
            self.slider_optimistic = Default::default();
        }
        (self.last_phone_active, self.last_landscape, self.phone_sheet_geom) = (
            active_phone,
            next_landscape,
            phone.map(|p| PhoneSheetGeom::of(p, flags.palette_history_expanded)),
        );
        let prev_drawer = prev.and_then(|p| active_sheet_in(p)).filter(|k| is_drawer_kind(*k));
        let next_drawer = active_sheet_in(next).filter(|k| is_drawer_kind(*k));
        if (next_drawer.is_some() && next_drawer != prev_drawer)
            || (next_drawer.is_none() && self.sheet.retiring_kind().is_none())
        {
            self.drawer_scroll.sync_offset(0.0, None);
        }
        if self.sheet.is_held()
            && (active_sheet_in(next) != self.sheet.active()
                || self.sheet.held_sheet_serial().is_some_and(|s| s != next.layout.phone.sheet_serial)
                || self.sheet.chain_revision().is_some_and(|rev| next.phone_sheet_edge_revision != Some(rev)))
        {
            let sheet_press = self.sheet.cancel_held_before_replace(phone, flags.kb, now_ns, reduced);
            self.mark_press(sheet_press);
        }
        let next_instance = MenuInstance::of(next);
        let held = self.menu_swipe.track.is_held();
        let decision = self.menu_swipe.back.as_ref().map(|back| back.decide(next_instance.as_ref(), next.acked_action_seq, held));
        let menu_swipe_committed = decision == Some(MenuBackDecision::Consumed);
        match decision {
            Some(MenuBackDecision::Pending) => {}
            Some(MenuBackDecision::Consumed) => self.menu_swipe.back = None,
            Some(MenuBackDecision::Refused | MenuBackDecision::Superseded) => self.retire_menu_back(next_instance.as_ref(), phone, now_ns, reduced, &mut handoff),
            None if self.menu_swipe.track.is_active() => {
                let prev_instance = prev.and_then(|prev| MenuInstance::of(prev));
                if next_instance.as_ref().is_none_or(|next| prev_instance.as_ref().is_some_and(|prev| prev.sheet != next.sheet)) {
                    self.sync_menu_swipe_height(now_ns);
                    handoff(None);
                    self.menu_swipe.clear_active();
                } else if prev_instance.is_some_and(|prev| Some(&prev.route) != next_instance.as_ref().map(|next| &next.route)) {
                    self.sync_menu_swipe_height(now_ns);
                    if let Some(h) = self.menu_swipe.current_handoff() { handoff(Some(h)); }
                    self.menu_swipe.clear_active();
                }
            }
            None => {}
        }
        self.sheet.sync_snapshot(prev, next, phone, flags, menu_swipe_committed, now_ns, reduced);
        self.pager.sync_snapshot(next, phone, now_ns, reduced);
        if menu_open(next) {
            if prev.is_some_and(|p| !menu_open(p)) { self.menu_nav.scroll_mut().sync_offset(0.0, None); }
            if menu_swipe_committed {
                if reduced { let _ = self.menu_swipe.track.apply_reduced_motion(now_ns); }
                if let Some(h) = self.menu_swipe.current_handoff() { handoff(Some(h)); }
                let _ = self.step_menu_swipe(phone, flags.kb, now_ns);
            }
            self.menu_nav.show_page(hash_key(next.layout.phone.menu_navigation.current().name()));
        }
        if let Some(phone) = phone
            && self.pager.track.is_held()
            && !pager_eligible_parts(self, next, phone, flags.popup_open)
        {
            self.mark_press(self.pager.held_press);
            self.pager.reset();
        }
        let workspace_changed = self.last_workspace_id != next.layout.workspace_id;
        let adoption_changed = self.last_adoption_serial != next.workspace_adoption_serial;
        if workspace_changed || adoption_changed || next.layout.phone.hidden {
            if self.tile_editing || self.reorder_held_press.is_some() {
                self.mark_press(self.reorder_held_press);
                self.reorder_held_press = None;
                self.reorder_cancel_gen = self.reorder_cancel_gen.wrapping_add(1);
                self.tile_editing = false;
            }
            if workspace_changed && self.pager.track.is_held() {
                self.mark_press(self.pager.held_press);
                self.pager.reset();
            }
            self.last_adoption_serial = next.workspace_adoption_serial;
        }
        let toolbar_changed = self.last_toolbar_gen != next.brush.toolbar_context_generation
            || self.last_toolbar_ctx != Some(next.brush.toolbar_context);
        if toolbar_changed
            && !workspace_changed
            && !adoption_changed
            && !self.pager.track.is_held()
            && !self.pager.pending
        {
            self.pager.name_bar.borrow_mut().hide();
        }
        let slider_blocked = toolbar_changed
            || workspace_changed
            || adoption_changed
            || next.layout.phone.pending_workspace_switch.is_some()
            || next.layout.phone.hidden
            || self.sheet.is_open()
            || menu_open(next)
            || crate::overlays::modal_open(next)
            || next.command_search.is_some();
        if slider_blocked {
            self.last_toolbar_gen = next.brush.toolbar_context_generation;
            self.last_toolbar_ctx = Some(next.brush.toolbar_context);
            self.last_workspace_id = next.layout.workspace_id.clone();
            if self.sliders.is_dragging() {
                for press in self.sliders.held_presses().collect::<Vec<_>>() {
                    self.mark_press(Some(press));
                }
                let _ = self.sliders.cancel(now_ns, reduced);
            } else {
                let _ = self.sliders.dismiss_preview(now_ns, reduced);
            }
            self.slider_optimistic = Default::default();
        } else {
            for opt in &mut self.slider_optimistic {
                let _ = opt.reconcile(next.acked_action_seq);
            }
        }
        reset
    }

    pub(crate) fn step_frame(
        &mut self, snap: Option<&UiSnapshot>, phone: Option<&PhoneLayout>, flags: PhoneFrameFlags, now_ns: u64, reduced: bool,
        mut handoff: impl FnMut(Option<ctk::PageSwipeHandoff>),
    ) -> (f32, bool, bool) {
        (self.last_now_ns, self.last_reduced, self.keyboard_focused) = (now_ns, reduced, flags.kb);
        let mut tap_reset = false;
        if let Some(snap) = snap
            && (phone.is_some() != self.last_phone_active
                || (phone.is_some() && phone.map(|p| p.landscape) != self.last_landscape))
        {
            tap_reset = self.sync_snapshot(None, snap, phone, flags, now_ns, reduced, &mut handoff);
        }
        if let (Some(snap), Some(phone)) = (snap, phone) {
            let geom = PhoneSheetGeom::of(phone, flags.palette_history_expanded);
            if self.phone_sheet_geom != Some(geom) {
                self.phone_sheet_geom = Some(geom);
                if self.sheet.active().is_some_and(|k| is_drawer_kind(k) || k.fits_open_to_full()) {
                    self.sheet.sync_natural_open(phone, snap, flags.palette_history_expanded);
                }
            }
        }
        let reduced_settled = if reduced { self.apply_reduced_motion(phone, flags.kb, now_ns, &mut handoff) } else { false };
        let menu_settled = self.step_menu_swipe(phone, flags.kb, now_ns);
        let (sheet_progress, sheet_settled) = self.sheet.step(phone, flags, now_ns, reduced);
        let switch_pending = snap.is_some_and(|s| s.layout.phone.pending_workspace_switch.is_some());
        let pager_settled = self.pager.step(switch_pending, now_ns);
        let visible = snap.zip(phone).is_some_and(|(s, p)| sliders_visible(s, p));
        let slider_settled = self.sliders.sync(visible, sheet_progress, now_ns, reduced);
        (sheet_progress, reduced_settled || sheet_settled || pager_settled || menu_settled || slider_settled, tap_reset)
    }
}

pub(crate) fn sheet_translation(ctx: &CapyCtx<'_>, pred: impl FnOnce(PhoneSheetKind) -> bool) -> [f32; 2] {
    let Some(phone) = phone_layout(ctx) else { return [0.0, 0.0] };
    let sheet = &ctx.state().phone.sheet;
    let Some(kind) = sheet.active().or_else(|| sheet.retiring_kind()).filter(|k| pred(*k)) else { return [0.0, 0.0] };
    sheet.live_translation(phone, kind, ctx.state().phone.keyboard_focused, &ctx.frame().theme, ctx.frame().now_ns)
}

pub(crate) fn sliders_translation(ctx: &CapyCtx<'_>) -> [f32; 2] {
    phone_layout(ctx).map_or([0.0, 0.0], |phone| phone_sliders_translation(phone, ctx.frame().phone_sheet_progress))
}

fn sheet_a11y_node(kind: PhoneSheetKind) -> Option<accesskit::NodeId> {
    match kind {
        PhoneSheetKind::Menu => Some(layer_ui_kit::components::header::phone_menu::PHONE_MENU_NODE_ID),
        PhoneSheetKind::Bar { .. } => Some(crate::a11y::settings_bar_sheet_node_id()),
        PhoneSheetKind::Drawer(_) => Some(crate::a11y::TOOL_DRAWER_NODE_ID),
        PhoneSheetKind::BrushSettings => Some(layer_ui_kit::components::header::ids::FloatingPanelId::BrushSettings.node()),
        PhoneSheetKind::CommandSearch => Some(crate::a11y::COMMAND_BAR_NODE_ID),
        PhoneSheetKind::Calibration => Some(layer_ui_kit::components::header::ids::FloatingPanelId::Calibration.node()),
        PhoneSheetKind::CanvasPanel(_) => Some(layer_ui_kit::components::header::ids::page_dialog_node(0)),
        PhoneSheetKind::Alert => None,
    }
}

pub(crate) fn sheet_accessibility_action(
    ctx: &CapyEventCtx<'_>,
    req: &accesskit::ActionRequest,
) -> Option<Update<AppIntent>> {
    if !matches!(req.action, accesskit::Action::Click | accesskit::Action::Collapse) {
        return None;
    }
    let _ = ctx.layout().resolved.as_ref()?.phone.as_ref()?;
    let active = ctx.state().phone.sheet.active()?;
    let parent = sheet_a11y_node(active)?;
    if req.target_node != layer_ui_kit::components::header::ids::phone_sheet_grip_node_id(parent) {
        return None;
    }
    let sheet = ctx.snapshot().map(|s| s.layout.phone.sheet_serial);
    Some(Update::intent(AppIntent::from(UiAction::Phone {
        action: PhoneAction::DismissSheet { sheet },
    })).with_rebuild())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_phone_sheet<R>(
    out: &mut CapyPaintCtx<'_>, state: &HostState, theme: &CapyTheme, phone: &PhoneLayout,
    kind: PhoneSheetKind, snap: &UiSnapshot, now_ns: u64, root_transform: bool,
    content: impl FnOnce(&mut CapyPaintCtx<'_>, &PresentedPhoneSheet, &EdgeSheetSample, Rect, Option<(&CanvasBarView, Rect)>) -> R,
) -> (PresentedPhoneSheet, R) {
    let try_bar = filter_try_bar(snap).filter(|_| {
        state.phone.sheet.filter_try_covered(snap, phone, kind, state.phone.keyboard_focused, theme, now_ns)
    });
    let footer_h = if try_bar.is_some() { EDGE_SHEET_FILTER_FOOTER_HEIGHT } else { 0.0 };
    let presented = state.phone.sheet.present(
        out, &state.allocator, phone, kind, footer_h, state.phone.keyboard_focused, theme, now_ns, root_transform,
    );
    let res = out.with_accessibility(!presented.retiring, |out| {
        out.with_interactive(!presented.retiring, |out| {
            paint_edge_sheet(out, theme, &presented.sample, crate::hit::SURFACE_SLOT_PRIMARY, Some(presented.transform), GlassMode::CanvasBlur, |out, local| {
                let res = content(out, &presented, local, local.content_rect, try_bar.zip(local.footer_rect));
                if let (Some(parent), Some(grip_rect)) = (sheet_a11y_node(kind), local.grip_hit.filter(|r| !r.is_empty())) {
                    let close_label = snap.settings.localization.text(MessageId::COMMON_CLOSE);
                    let grip_node = layer_ui_kit::components::header::ids::phone_sheet_grip_node_id(parent);
                    out.a11y(Some(parent), grip_node, || {
                        phone_sheet_grip_a11y_node(close_label.as_ref(), grip_rect)
                    });
                }
                res
            })
        })
    });
    out.set_base_rect(if root_transform { presented.sample.open_rect } else { presented.sample.visible_rect }, false);
    (presented, res)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_overlay_phone_sheet<R>(
    out: &mut CapyPaintCtx<'_>, state: &HostState, theme: &CapyTheme, phone: &PhoneLayout,
    kind: PhoneSheetKind, snap: &UiSnapshot, now_ns: u64,
    owner: ComponentKey, mount: ctk::MountId, dialog_node: accesskit::NodeId,
    grip_item: crate::dialogs::DialogItem, grip_cursor: Option<ctk_scene::CursorIcon>, skip_retiring_grip: bool,
    content: impl FnOnce(&mut CapyPaintCtx<'_>, &PresentedPhoneSheet, &EdgeSheetSample, Rect, LocalHit) -> Option<(ctk::PartTable<OverlayPart>, R)>,
) -> (PresentedPhoneSheet, Option<(ctk::PartTable<OverlayPart>, R)>) {
    let open_menu = crate::overlays::open_canvas_menu(state);
    let body_key = OverlayPart::EdgeSheetBody.part_key();
    let grip_part = OverlayPart::Form(layer_ui_kit::components::form::FormPart {
        item: grip_item,
        target: layer_ui_kit::components::form::FormTarget::Activate,
    });
    paint_phone_sheet(out, state, theme, phone, kind, snap, now_ns, true, |out, presented, local, rect, filter_footer| {
        local.surface_body(out, crate::hit::SURFACE_SLOT_PRIMARY, LocalHit::probe(mount, body_key), |out, body_region| {
            out.with_hit_parent(body_region, |out| {
                let (mut parts, extra) = content(out, presented, local, rect, LocalHit::probe(mount, grip_part.part_key()))?;
                let _ = parts.register_hit(mount, body_key, OverlayPart::EdgeSheetBody);
                let hit = parts.register_hit(mount, grip_part.part_key(), grip_part);
                if let Some((bar, footer)) = filter_footer {
                    layer_ui_kit::components::header::overlays::mount_edge_sheet_filter_footer(
                        out, &mut parts, owner, mount, theme, footer, bar, open_menu, dialog_node, bind_phone_footer_part,
                    );
                }
                if let Some(grip_rect) = local.grip_band_hit(theme.metrics.drawer.padding)
                    && !(skip_retiring_grip && presented.retiring)
                {
                    match grip_cursor {
                        Some(cursor) => { out.hit_unconditional_cursor(grip_rect, cursor, hit); }
                        None => { out.hit_unconditional(grip_rect, hit); }
                    }
                }
                Some((parts, extra))
            })
        })
    })
}

pub(crate) fn bind_phone_footer_part(
    context: CanvasBarContext, target: CanvasBarTarget<'_>, enabled: bool,
) -> Option<OverlayPart> {
    let key = hash_key(("phone-sheet-footer", context.generation, target.footer_target()));
    Some(match target {
        CanvasBarTarget::Menu(id) => KitOverlayPart::CanvasBarMenu { key, context, id, enabled },
        CanvasBarTarget::Command(command) => KitOverlayPart::CanvasBarAction { key, context, action: UiAction::Invoke { command }, enabled },
        CanvasBarTarget::Segment { choice, .. } => KitOverlayPart::CanvasBarAction { key, context, action: choice.action.clone(), enabled },
    })
}

fn footer_edit_or_menu(
    (snap, live): (Option<&UiSnapshot>, Option<&UiSnapshot>),
    context: CanvasBarContext,
    action_or_menu: Result<UiAction, layer_ui::CanvasBarMenuId>,
    enabled: bool,
    ev: &PointerEvent,
    opener: Option<(ctk::MountId, Option<accesskit::NodeId>)>,
    rect: Rect,
) -> Update<AppIntent> {
    if !enabled { return Update::consumed(); }
    match action_or_menu {
        Ok(action) => button_pointer_update(ev, || {
            let Some(snap) = snap.filter(|s| s.bar_view(CanvasBarSlot::Settings).is_some_and(|b| b.context == context)) else {
                return Update::consumed();
            };
            let Some(source) = snap.controls.find_action(ControlSurface::SettingsBar, &action) else {
                debug_assert!(false, "enabled phone footer control has no live binding: {action:?}");
                return Update::consumed();
            };
            if live.is_some_and(|l| !l.controls.has_ref(source)) { return Update::consumed(); }
            Update::intent(AppIntent::from(ControlInput::activate(source, action)))
        }),
        Err(id) if ev.phase == PointerPhase::Down => Update::intent(
            MenuSource::Published(AppPopupKey::CanvasBarMenu { context, id }).open(rect, opener),
        ),
        Err(_) => Update::consumed(),
    }
}

pub(crate) fn footer_target_pointer_update(
    snaps: (Option<&UiSnapshot>, Option<&UiSnapshot>), context: CanvasBarContext, target: PhoneFooterTarget,
    enabled: bool, ev: &PointerEvent, hit: Option<LocalHit>, rect: Rect,
) -> Update<AppIntent> {
    let resolved = match target {
        PhoneFooterTarget::Menu(id) => Some(Err(id)),
        PhoneFooterTarget::Command(command) => Some(Ok(UiAction::Invoke { command })),
        PhoneFooterTarget::Segment { group, index } => snaps.0.and_then(|s| s.bar_view(CanvasBarSlot::Settings))
            .filter(|bar| bar.context == context)
            .and_then(|bar| bar.items.iter().chain(&bar.completion).find_map(|item| match &item.option {
                layer_ui::ToolOption::Choice { id, items, .. } if *id == group => items.get(index).map(|c| Ok(c.action.clone())),
                _ => None,
            })),
    };
    let Some(action_or_menu) = resolved else { return Update::consumed() };
    footer_edit_or_menu(snaps, context, action_or_menu, enabled, ev, hit.map(|h| (h.mount, None)), rect)
}

pub(crate) fn overlay_footer_pointer_update(ctx: &CapyEventCtx<'_>, hit: LocalHit, ev: &PointerEvent) -> Option<Update<AppIntent>> {
    let rect = ctx.rect_of(hit).unwrap_or_default();
    let (context, action_or_menu, enabled, node) = ctx.parts().with_overlay(hit, |p| match p {
        KitOverlayPart::CanvasBarAction { context, action, enabled, .. } => Some((*context, Ok(action.clone()), *enabled, p.node())),
        KitOverlayPart::CanvasBarMenu { context, id, enabled, .. } => Some((*context, Err(*id), *enabled, p.node())),
        _ => None,
    }).flatten()?;
    Some(footer_edit_or_menu((ctx.snapshot(), ctx.state().snapshot.as_deref()), context, action_or_menu, enabled, ev, Some((hit.mount, node)), rect))
}

pub(crate) fn sliders_visible(snap: &UiSnapshot, phone: &PhoneLayout) -> bool {
    !phone.hidden && snap.controls.phone_sliders.iter().any(Option::is_some)
}

pub(crate) fn sheet_retained_key(
    ctx: &CapyCtx<'_>, phone: &PhoneLayout, kind: PhoneSheetKind, kb: bool,
) -> Option<EdgeSheetRetainedKey> {
    let sheet = &ctx.state().phone.sheet;
    let snap = sheet.retiring_snapshot(|k| k == kind).or(ctx.frame().snapshot)?;
    Some(sheet.retained_key(snap, phone, kind, kb, &ctx.frame().theme, ctx.frame().now_ns))
}

pub(crate) fn filter_try_bar(snap: &UiSnapshot) -> Option<&CanvasBarView> {
    snap.bar_view(CanvasBarSlot::Settings).filter(|bar| bar.mode.is_trial())
}

fn filter_try_bar_bounds(snap: &UiSnapshot, phone: &PhoneLayout) -> Option<Bounds> {
    let bar = filter_try_bar(snap)?;
    Some(snap.bar_presentation(CanvasBarSlot::Settings).filter(|p| p.context == bar.context).and_then(|p| p.layout)
        .map_or_else(|| {
            let area = phone.clear_area;
            let h = WORKSPACE_NAME_BAR_HEIGHT.min(area.height.max(0.0));
            let w = (area.width - PhoneLayout::SIDE_MARGIN * 2.0).clamp(0.0, PhoneLayout::SHEET_MIN_EXPANDED * 2.0);
            Bounds { x: area.x + (area.width - w) * 0.5, y: (area.y + area.height - PhoneLayout::SIDE_MARGIN - h).max(area.y), width: w, height: h }
        }, |l| l.bounds))
}

pub(crate) fn handle_sheet_grip_pointer(state: &mut HostState, layout: &LayoutTree, ev: &PointerEvent, on_grip: bool, kb: bool) -> Option<Update<AppIntent>> {
    if !state.phone.sheet.holds(ev) {
        if !on_grip { return None; }
        if ev.yields_to(state.phone.sheet.press_id()) || ev.yields_to(state.phone.menu_swipe.track.press_id()) {
            return ev.phase.starts_contact().then(Update::consumed);
        }
    }
    let phone = layout.resolved.as_ref().and_then(|r| r.phone.as_ref())?;
    let presented_serial = state.presented_snapshot(layout).map(|s| s.layout.phone.sheet_serial);
    let (kb, reduced) = (kb || state.phone.keyboard_focused, state.motion.reduced_motion());
    state.phone.follow_menu_swipe_at(ev.now_ns);
    let upd = state.phone.sheet.handle_grip(phone, ev, on_grip, kb, reduced, presented_serial);
    upd.consumed.then_some(upd)
}

pub(crate) fn sheet_scale(kind: PhoneSheetKind, snap: &UiSnapshot) -> PhoneSheetScale {
    let editing = snap.brush_settings.as_deref().is_some_and(|v| v.page != layer_ui::LibraryPage::Library);
    match kind {
        PhoneSheetKind::BrushSettings if editing => PhoneSheetScale::Controls,
        PhoneSheetKind::BrushSettings | PhoneSheetKind::CommandSearch => PhoneSheetScale::List,
        PhoneSheetKind::Drawer(_) => crate::drawers::find_drawer(snap, crate::hit::DrawerId::Phone).map_or(PhoneSheetScale::Plain, |drawer| {
            if drawer.is_picker() && editing { PhoneSheetScale::Controls } else { drawer.phone_scale() }
        }),
        _ => PhoneSheetScale::Plain,
    }
}

pub(crate) fn sheet_theme(base: &CapyTheme, kind: PhoneSheetKind, snap: &UiSnapshot) -> CapyTheme {
    base.for_phone_sheet_scale(sheet_scale(kind, snap))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SheetEdge {
    pub(crate) rect: Rect,
    edge: layer_ui::Edge,
}

pub(crate) fn is_sheet_grip(parts: &crate::targets::ScenePartTables, hit: LocalHit) -> bool {
    use crate::dialogs::DialogItem as D;
    matches!(parts.workspace(hit), Some(crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
        || parts.phone_menu(hit) == Some(PhoneMenuPart::Grip)
        || parts.form_part(hit).is_some_and(|part| matches!(part.item,
            D::SheetGrip | D::Brush(crate::brush_settings::BrushItem::Grip) | D::Calibration(crate::calibration::CalibrationItem::Grip)))
        || parts.with_panel(hit, |_, part| matches!(part, crate::panels::PanelPart::Local { key } if *key == crate::panels::tool_settings::BAR_EDITOR_SHEET_GRIP_KEY)) == Some(true)
}

fn sheet_owns(kind: layer_ui::PhoneSheetKind, owner: ComponentKey) -> bool {
    use crate::hit::{DrawerId, PanelSlot};
    use layer_ui::PhoneSheetKind as K;
    match kind {
        K::Menu => matches!(owner, ComponentKey::PhoneMenuShell | ComponentKey::PhoneMenu),
        K::Bar { .. } => owner == ComponentKey::Panel(PanelSlot::SettingsBarPopover, layer_ui::Panel::ToolSettings),
        K::Drawer(_) => matches!(owner, ComponentKey::Workspace | ComponentKey::BrushSettings | ComponentKey::Drawer(DrawerId::Phone) | ComponentKey::Panel(PanelSlot::Drawer(DrawerId::Phone), _)),
        K::BrushSettings => owner == ComponentKey::BrushSettings,
        K::Calibration => owner == ComponentKey::Calibration,
        K::CommandSearch | K::CanvasPanel(_) => owner == ComponentKey::Popups,
        K::Alert => false,
    }
}

fn is_sheet_body(parts: &crate::targets::ScenePartTables, hit: LocalHit) -> bool {
    matches!(parts.workspace(hit), Some(crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
        || parts.phone_menu(hit) == Some(PhoneMenuPart::Body)
        || parts.with_overlay(hit, |part| matches!(part, OverlayPart::EdgeSheetBody)) == Some(true)
        || parts.with_panel(hit, |_, part| matches!(part, crate::panels::PanelPart::Local { key } if *key == crate::panels::tool_settings::BAR_EDITOR_SURFACE_KEY)) == Some(true)
}

pub(crate) fn sheet_scroll_parent(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> Option<ctk::ScrollParentDecl> {
    let layout = ctx.layout();
    if !is_sheet_body(&layout.parts, *hit) { return None; }
    let phone = layout.resolved.as_ref()?.phone.as_ref()?;
    let presented_snap = layout.snapshot.as_ref()?;
    let presented_rev = presented_snap.phone_sheet_edge_revision?;
    if ctx.state().snapshot.as_ref().and_then(|s| s.phone_sheet_edge_revision) != Some(presented_rev) {
        return None;
    }
    let kind = ctx.state().phone.sheet.active()?;
    if active_sheet_in(presented_snap) != Some(kind) { return None; }
    let policy = ctx.state().phone.sheet.policy(phone, kind, ctx.state().phone.keyboard_focused);
    edge_sheet_scroll_parent(&policy, presented_rev)
}

fn is_sheet_footer_menu(parts: &crate::targets::ScenePartTables, hit: LocalHit) -> bool {
    matches!(parts.phone_menu(hit), Some(PhoneMenuPart::FooterAction(PhoneFooterTarget::Menu(_))))
        || matches!(parts.workspace(hit), Some(crate::workspace::WorkspacePart::PhoneSheetFilterAction { target: PhoneFooterTarget::Menu(_), .. }))
        || parts.with_panel(hit, |_, part| matches!(part, crate::panels::PanelPart::PhoneSheetFilterAction { target: PhoneFooterTarget::Menu(_), .. })) == Some(true)
        || parts.with_overlay(hit, |part| matches!(part, KitOverlayPart::CanvasBarMenu { .. })) == Some(true)
}

pub(crate) fn admits_sheet_scroll_parent(
    ctx: &CapyEventCtx<'_>,
    _parent: &RoutedHit<LocalHit, ComponentKey>,
    leaf: &RoutedHit<LocalHit, ComponentKey>,
    _leaf_rect: Rect,
    leaf_offers: ctk::LeafOffers,
    ev: &PointerEvent,
    decl: ctk::ScrollParentDecl,
) -> bool {
    use ctk::Component as _;
    let layout = ctx.layout();
    let Some(kind) = ctx.state().phone.sheet.active() else { return false };
    if !sheet_owns(kind, leaf.owner) { return false; }
    if is_sheet_grip(&layout.parts, leaf.target) || is_sheet_footer_menu(&layout.parts, leaf.target) { return false; }
    if is_sheet_body(&layout.parts, leaf.target) {
        return ev.source.contact_device().is_some();
    }
    if ev.source.contact_device().is_none() || leaf_offers.tap.is_some_and(|t| t.role == ctk::TapRole::Text) {
        return false;
    }
    match leaf_offers.gestures {
        Some(offers) => !offers.is_direct() && (offers.prefers_scroll() || !offers.admits_axis_drag(decl.axis)),
        None => ctk::allows_drag_scroll(ev.source) && CapyComponent::scroll_area(ctx, &leaf.target).is_some(),
    }
}

pub(crate) fn sheet_grip_binding(
    hits: &crate::hit::SceneHits,
    parts: &crate::targets::ScenePartTables,
    kind: layer_ui::PhoneSheetKind,
) -> Option<(RoutedHit<LocalHit, ComponentKey>, Rect)> {
    hits.iter_owned().find_map(|(bounds, owner, hit)| {
        (sheet_owns(kind, *owner) && is_sheet_grip(parts, *hit))
            .then_some((RoutedHit { owner: *owner, target: *hit }, *bounds))
    })
}

pub(crate) fn grip_binding_id(hit: &RoutedHit<LocalHit, ComponentKey>) -> u64 {
    ctk::hash_key((hit.target.mount, hit.target.part_key))
}

pub(crate) fn presented_edge_candidate(
    snap: &UiSnapshot,
    edge: SheetEdge,
    hits: &crate::hit::SceneHits,
    parts: &crate::targets::ScenePartTables,
    kind: layer_ui::PhoneSheetKind,
    policy: ctk::GesturePolicy,
) -> Option<ctk_scene::PresentedEdgeCandidate> {
    let revision = snap.phone_sheet_edge_revision?;
    let (hit, _) = sheet_grip_binding(hits, parts, kind)?;
    let (axis, open_sign) = edge_sheet_axis_sign(edge.edge);
    Some(ctk_scene::PresentedEdgeCandidate {
        revision,
        sheet_rect: edge.rect,
        axis: axis as u8,
        closing_sign: -open_sign,
        reach: ctk::EDGE_REACH,
        closing_only: snap.finger_drawing(),
        grip_binding: grip_binding_id(&hit),
        touch_slop: policy.slop,
        hold_ns: policy.hold_ns(),
        exclusions: snap.canvas_object_hits.clone(),
    })
}

struct PhoneSheetScrollParent<'a> {
    sheet: &'a mut PhoneSheetHost,
    kind: PhoneSheetKind,
    policy: PhoneSheetPolicy,
    spec: SettleSpec,
    built_extent: f32,
    menu_swipe_press: Option<ctk::PressId>,
    reduced: bool,
    presented_serial: Option<u64>,
    revision: u64,
}

impl ctk::ScrollParent<AppIntent> for PhoneSheetScrollParent<'_> {
    fn is_full(&self, now_ns: u64) -> bool {
        self.sheet.track.is_full(&self.spec, now_ns)
    }

    fn unbuilt_extent_growth(&self, now_ns: u64) -> f32 {
        (SheetTrack::sample(&self.sheet.track, now_ns) - self.built_extent).max(0.0)
    }

    fn begin_chain(&mut self, event: &PointerEvent, now_ns: u64) -> bool {
        if event.yields_to(self.menu_swipe_press) || !self.sheet.track.begin_chain(self.kind, event, now_ns) {
            return false;
        }
        self.sheet.chain_revision = Some(self.revision);
        self.sheet.held_sheet_serial = self.presented_serial;
        self.sheet.held_press = Some(event.press_or_alloc());
        true
    }

    fn pre_scroll(&mut self, source: ctk::PointerSource, delta: f32, device_ns: u64, now_ns: u64) -> ctk::ScrollParentStep<AppIntent> {
        ctk::ScrollParentStep::from_used(self.sheet.track.pre_scroll(&self.spec, source, delta, device_ns, now_ns, self.reduced))
    }

    fn post_scroll(&mut self, source: ctk::PointerSource, delta: f32, allow_overshoot: bool, device_ns: u64, now_ns: u64) -> ctk::ScrollParentStep<AppIntent> {
        ctk::ScrollParentStep::from_used(self.sheet.track.post_scroll(&self.spec, source, delta, allow_overshoot, device_ns, now_ns, self.reduced))
    }

    fn release(&mut self, source: ctk::PointerSource, handoff: ctk::ReleaseHandoff, began_by_scrolling: bool, now_ns: u64) -> Update<AppIntent> {
        let step = self.sheet.track.release_chain(&self.spec, source, handoff, began_by_scrolling, now_ns, self.reduced);
        if step == SheetTrackStep::Ignored {
            return Update::ignored();
        }
        let sheet = self.sheet.clear_hold();
        match step {
            SheetTrackStep::Released { stop: 0, .. } => {
                self.sheet.dismissing = sheet;
                Update::intent(AppIntent::from(UiAction::Phone { action: PhoneAction::DismissSheet { sheet } })).with_rebuild()
            }
            SheetTrackStep::Released { stop, .. } => {
                self.sheet.record_painter_stop(&self.policy, stop);
                Update::consumed().with_rebuild()
            }
            _ => Update::consumed().with_rebuild(),
        }
    }

    fn finish_at_full(&mut self, source: ctk::PointerSource, _now_ns: u64) -> Update<AppIntent> {
        if !self.sheet.track.finish_chain_at_full(&self.spec, source) {
            return Update::ignored();
        }
        let _ = self.sheet.clear_hold();
        self.sheet.record_painter_stop(&self.policy, self.sheet.track.stop());
        Update::consumed().with_rebuild()
    }

    fn cancel(&mut self, source: ctk::PointerSource, now_ns: u64) -> Update<AppIntent> {
        if self.sheet.track.cancel_owned(&self.spec, source, now_ns, self.reduced) {
            let _ = self.sheet.clear_hold();
        }
        Update::consumed().with_rebuild()
    }
}

pub(crate) fn with_sheet_scroll_parent<R>(
    ctx: &mut CapyEventCtx<'_>,
    hit: &LocalHit,
    f: impl FnOnce(&mut dyn ctk::ScrollParent<AppIntent>) -> R,
) -> Option<R> {
    let (layout, now_ns) = (ctx.layout_arc(), ctx.now_ns());
    if !is_sheet_body(&layout.parts, *hit) { return None; }
    let phone = layout.resolved.as_ref()?.phone.as_ref()?;
    let state = ctx.state_mut();
    let kind = state.phone.sheet.active()?;
    state.phone.follow_menu_swipe_at(now_ns);
    let revision = state.snapshot.as_ref().and_then(|s| s.phone_sheet_edge_revision)?;
    let presented_serial = state.presented_snapshot(&layout).map(|s| s.layout.phone.sheet_serial);
    let kb = state.phone.keyboard_focused;
    let reduced = state.motion.reduced_motion();
    let policy = state.phone.sheet.policy(phone, kind, kb);
    let built_extent = layout.sheet_extent.filter(|e| e.kind == kind).map_or_else(|| policy.stops.get(1).copied().unwrap_or(1.0), |e| e.built);
    let menu_swipe_press = state.phone.menu_swipe.track.press_id();
    let spec = PhoneSheetHost::settle_spec(&policy);
    let mut adapter = PhoneSheetScrollParent {
        sheet: &mut state.phone.sheet,
        kind,
        policy,
        spec,
        built_extent,
        menu_swipe_press,
        reduced,
        presented_serial,
        revision,
    };
    Some(f(&mut adapter))
}

fn slider_id(index: usize) -> SliderId { if index == 0 { SliderId::ToolbarSize(u32::MAX) } else { SliderId::ToolbarStrength(u32::MAX) } }

pub(crate) fn window_insets_from(chrome: ctk::WindowChromeState) -> layer_ui::PhoneWindowInsets {
    let edges = |e: ctk::EdgeInsets| [e.left, e.top, e.right, e.bottom];
    let insets = chrome.insets;
    let [safe, bars] = [insets.safe_area, insets.system_bars].map(edges);
    layer_ui::PhoneWindowInsets {
        insets: edges(insets.cutout),
        corners: insets.corners.to_array(),
        safe_area: std::array::from_fn(|s| safe[s].max(bars[s])),
        gesture_insets: edges(insets.system_gestures),
        bars_visible: insets.system_bars_visible,
        status_bar_top: insets.status_bar_top.max(insets.system_bars.top),
        keyboard: insets.keyboard.bottom,
    }
}

pub(crate) fn window_insets(state: &HostState) -> layer_ui::PhoneWindowInsets {
    window_insets_from(state.window_chrome.chrome())
}

pub(crate) fn metrics(state: &HostState, snap: &UiSnapshot) -> Option<UiAction> {
    let chrome = state.window_chrome.chrome();
    let native_counts = state.window_control_order.side_counts(chrome).map(|c| c as u32);
    let native = phone_window_control_metrics().side_widths(chrome, state.window_control_order);
    let movable = !chrome.fullscreen;
    let m = window_insets(state);
    let phone = &snap.layout.phone;
    let next = (native, native_counts, m.insets, m.safe_area, m.gesture_insets, m.bars_visible, m.status_bar_top, movable, m.keyboard, m.corners);
    let cur = (phone.native, phone.native_counts, phone.insets, phone.safe_area, phone.gesture_insets, phone.bars_visible, phone.status_bar_top, phone.movable, phone.keyboard, phone.corners);
    (next != cur).then_some(UiAction::Phone {
        action: PhoneAction::Metrics {
            native,
            native_counts,
            insets: m.insets,
            corners: m.corners,
            safe_area: m.safe_area,
            gesture_insets: m.gesture_insets,
            bars_visible: m.bars_visible,
            status_bar_top: m.status_bar_top,
            movable,
            keyboard: m.keyboard,
        },
    })
}

fn pager_eligible_parts(phone_state: &PhoneHostState, snap: &UiSnapshot, phone: &PhoneLayout, popup_open: bool) -> bool {
    let has_sheet = phone_state.sheet.is_open() || active_sheet_in(snap).is_some();
    let has_modal = snap.command_search.is_some() || crate::overlays::modal_open(snap) || popup_open;
    let stroke_active = snap.stroke_active || !snap.faded_bubbles.is_empty() || phone_state.sliders.is_dragging();
    let switch_pending = snap.layout.phone.pending_workspace_switch.is_some();
    phone_pager_eligible(phone.hidden, has_sheet, has_modal, stroke_active, phone_state.tile_editing, switch_pending)
        && snap.phone_workspace_pages.len() >= 2
}

fn pager_eligible(state: &HostState, snap: &UiSnapshot, phone: &PhoneLayout) -> bool {
    pager_eligible_parts(&state.phone, snap, phone, state.popups.top_menu().is_some())
}

pub(crate) fn phone_pager_claim(ctx: &CapyEventCtx<'_>, leaf: &RoutedHit<LocalHit, ComponentKey>, rect: Rect, ev: &PointerEvent) -> Option<DirectionalClaim<CapyComponent>> {
    if leaf.owner != ComponentKey::Phone { return None; }
    if !matches!(ctx.parts().phone(leaf.target)?, PhonePart::Grid | PhonePart::Tile(_)) { return None; }
    let (snap, phone) = (ctx.snapshot()?, ctx.layout().resolved.as_ref()?.phone.as_ref()?);
    if !pager_eligible(ctx.state(), snap, phone) { return None; }
    let axis = if phone.landscape { GestureAxis::Vertical } else { GestureAxis::Horizontal };
    directional_swipe_claim(leaf, rect, ev, axis, SwipeDirection::Both, move |ctx: &mut CapyEventCtx<'_>, start, ev| {
        let Some(snap) = ctx.snapshot_arc() else { return false };
        let Some(phone) = ctx.layout().resolved.as_ref().and_then(|r| r.phone.clone()) else { return false };
        if !pager_eligible(ctx.state(), &snap, &phone) { return false; }
        let Some(active) = snap.phone_workspace_index() else { return false };
        let (count, state) = (snap.phone_workspace_pages.len(), ctx.state_mut());
        let reduced = state.motion.reduced_motion();
        state.phone.begin_pager(&snap, active, &phone, ev.press_or_alloc(), start);
        state.phone.pager.drag(count, ev.pos, ev.device_ns, ev.now_ns, reduced);
        true
    })
}

pub(crate) fn phone_slider_preview_claim(ctx: &CapyEventCtx<'_>, leaf: &RoutedHit<LocalHit, ComponentKey>, rect: Rect, ev: &PointerEvent) -> Option<DirectionalClaim<CapyComponent>> {
    if leaf.owner != ComponentKey::PhoneSliders { return None; }
    if !matches!(ctx.parts().phone(leaf.target)?, PhonePart::SliderPreview | PhonePart::SliderBookmark(_)) { return None; }
    ctx.state().phone.sliders.slider().preview_swipe().claim(leaf, rect, ev, |ctx: &mut CapyEventCtx<'_>, start, ev| {
        let state = ctx.state_mut();
        let reduced = state.motion.reduced_motion();
        state.phone.sliders.slider_mut().begin_preview_swipe(start, ev, reduced)
    })
}

pub(crate) fn phone_menu_swipe_claim(ctx: &CapyEventCtx<'_>, leaf: &RoutedHit<LocalHit, ComponentKey>, rect: Rect, ev: &PointerEvent) -> Option<DirectionalClaim<CapyComponent>> {
    if !matches!(leaf.owner, ComponentKey::PhoneMenu | ComponentKey::PhoneMenuShell) { return None; }
    if matches!(ctx.parts().phone_menu(leaf.target)?, PhoneMenuPart::Grip | PhoneMenuPart::Strip(_) | PhoneMenuPart::FooterAction(_)) { return None; }
    let rtl = ctx.state().window_chrome.chrome().rtl;
    let offer = phone_menu_back_offer(ctx);
    directional_swipe_claim(leaf, rect, ev, GestureAxis::Horizontal, SwipeDirection::from_rtl_back(rtl), move |ctx: &mut CapyEventCtx<'_>, start, ev| {
        let Some((back, snap)) = offer.as_ref() else { return false };
        let phone = ctx.state().snapshot.as_deref().and_then(|live| live.layout.phone.resolve(&live.layout.workspace.layout, ev.viewport));
        let phone = phone.as_ref();
        let width = phone.map_or(0.0, |phone| ctx.state().phone.sheet.menu_content_width(phone, ev.now_ns));
        if width <= 1.0 { return false; }
        let parent = back.to.clone();
        let page_key = hash_key(back.from.route.name());
        let sign = SwipeDirection::from_rtl_back(rtl).sign();
        let state = ctx.state_mut();
        if state.phone.sheet.menu_instance.as_ref() != Some(&back.from) || state.phone.sheet.is_held() || state.phone.menu_swipe.track.is_held() || state.phone.menu_swipe.back.is_some() { return false; }
        let (reduced, kb) = (state.motion.reduced_motion(), state.phone.keyboard_focused);
        let initial = state.phone.pick_up_menu_page(phone, page_key, sign, ev.now_ns, reduced).clamp(0.0, width);
        state.phone.menu_swipe.begin(page_key, ev.press_or_alloc(), back.clone(), width, rtl, initial, start, ev.now_ns);
        let clock = if let Some(phone) = phone && !phone.landscape && !state.phone.sheet.pinned_full && !state.phone.sheet.is_held() {
            let cur_policy = state.phone.sheet.policy(phone, PhoneSheetKind::Menu, kb);
            let from_stop = state.phone.sheet.menu_fit_stop(phone, &cur_policy, kb);
            let track = &state.phone.sheet.track;
            let extent = SheetTrack::sample(track, ev.now_ns);
            let from_ext = cur_policy.stops.get(from_stop).copied().unwrap_or(extent);
            let parent_nat = phone_menu_natural_extent(phone, snap, &parent, &mut state.phone.sheet.menu_pages.borrow_mut()).map(|(_, e)| e);
            let parent_policy = phone.sheet_policy(PhoneSheetKind::Menu, parent_nat.map(layer_ui::SheetFit::natural), kb);
            let to_stop = 1.min(parent_policy.stops.len().saturating_sub(1));
            let to_ext = parent_policy.stops.get(to_stop).copied().unwrap_or(from_ext);
            let progress = (initial / width.max(1.0)).clamp(0.0, 1.0);
            let clock = if track.links_progress(from_ext, progress, ev.now_ns) { PhoneSheetHost::menu_slide_clock_for(from_ext, to_ext, None) } else { PageSlideClock::Compositor };
            if matches!(clock, PageSlideClock::Linked(_)) {
                state.phone.sheet.track.begin_progress_link_from(from_stop, from_ext, to_stop, to_ext, progress, extent);
            }
            clock
        } else { PageSlideClock::Compositor };
        state.phone.sheet.set_menu_slide_clock(clock);
        let _ = state.phone.menu_swipe.track.drag(&phone_menu_swipe_settle_spec(width), ev.pos[0], ev.device_ns, ev.now_ns, reduced);
        state.phone.sync_menu_swipe_height(ev.now_ns);
        true
    })
}

pub(crate) fn install_menu_page(
    state: &mut HostState, components: &mut ctk::Components<CapyComponent>, prev: Option<&UiSnapshot>, next: &UiSnapshot, phone_layout: Option<&PhoneLayout>,
    now_ns: u64, reduced: bool,
) {
    let sign = if state.window_chrome.chrome().rtl { -1.0 } else { 1.0 };
    let phone = &mut state.phone;
    let instances = prev.and_then(MenuInstance::of).zip(MenuInstance::of(next)).filter(|(from, to)| from.sheet == to.sheet);
    let Some((from, to)) = instances else { phone.menu_page = None; return };
    if from.route == to.route { return; }
    let page = hash_key(to.route.name());
    let track = &phone.menu_swipe.track;
    let swipe = track.payload().map(|&swiped| ctk::PageSwipeHandoff {
        settle: track.settle(), from_page: (swiped == page).then_some(page), committed: track.committed() == Some(true),
    });
    let depth = |snap: Option<&UiSnapshot>| snap.map_or(0, |snap| snap.layout.phone.menu_navigation.depth());
    let started_ns = match phone.sheet.page_slide_clock() { PageSlideClock::Linked(Some(started_ns)) => started_ns, _ => now_ns };
    let curve = ctk::StackTransition::Slide { vertical: false }.progress(&CAPY_METRICS.for_phone_sheet().motion).effective(reduced);
    phone.menu_page = Some(components.show_page(&ComponentKey::PhoneMenu, ctk::PageShow {
        stack: phone_menu_pages_stack(), page, direction: depth(Some(next)).cmp(&depth(prev)), curve,
        pane: Rect::new(0.0, 0.0, phone_layout.map_or(1.0, |layout| phone.sheet.menu_content_width(layout, now_ns).max(1.0)), 1.0), vertical: false, sign, now_ns: started_ns, reduced, swipe,
    }));
}

fn phone_menu_back_offer(ctx: &CapyEventCtx<'_>) -> Option<(MenuBack, Arc<UiSnapshot>)> {
    let state = ctx.state();
    if state.phone.sheet.is_held() || state.phone.menu_swipe.track.is_held() || state.phone.menu_swipe.back.is_some() { return None; }
    let shown = MenuInstance::of(ctx.snapshot()?)?;
    let installed = state.phone.sheet.menu_instance.clone()?;
    let snap = state.snapshot.clone().filter(|snap| MenuInstance::of(snap).as_ref() == Some(&installed))?;
    let parent = snap.layout.phone.menu_navigation.parent()?;
    let forward = installed.sheet == shown.sheet && installed.menu == next_phone_serial(shown.menu) && parent == shown.route;
    if installed != shown && !forward { return None; }
    Some((MenuBack { from: installed, to: parent, sent: None }, snap))
}

type PhoneReorderState = (ReorderDrag<(u32, usize, u64)>, usize, u64);

#[derive(Default)]
pub(crate) struct PhoneComponent {
    reorder: Option<PhoneReorderState>,
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool { phone_layout(ctx).is_some() }
pub(crate) fn sliders_component_visible(ctx: &CapyCtx<'_>) -> bool {
    !ctx.state().phone.rail_reveal.is_withheld()
        && ctx.frame().snapshot.zip(phone_layout(ctx)).is_some_and(|(s, p)| s.phone_bar.is_some() && sliders_visible(s, p))
}
fn phone_layout<'a>(ctx: &'a CapyCtx<'_>) -> Option<&'a PhoneLayout> { ctx.frame().resolved?.phone.as_ref() }

pub(crate) fn gesture_offers(ctx: &CapyEventCtx<'_>, part: PhonePart, ev: &PointerEvent, layout: &PhoneLayout) -> ctk::LeafOffers {
    let swipe = layer_ui_kit::drag_roles::swipe_handle(if layout.landscape { ctk::GestureAxis::Vertical } else { ctk::GestureAxis::Horizontal });
    match part {
        PhonePart::Tile(tile_id) => {
            let tile = ctx.snapshot()
                .and_then(|s| s.phone_bar.as_deref())
                .and_then(|bar| bar.tiles.iter().find(|t| t.id == tile_id));
            let tap = tile
                .and_then(|t| t.tile.as_ref())
                .is_some_and(|v| v.double_click.is_some())
                .then_some(ctk::TapBinding::CONTROL);
            let drag_keeps = tile
                .is_some_and(|t| matches!(t.kind, layer_ui::PhoneTileKind::Control(_)))
                .then_some(layer_ui::steer_quick_menu_drag());
            ctk::LeafOffers { gestures: Some(GestureOffers::TAP | GestureOffers::HOLD | GestureOffers::HOLD_DRAG | swipe), tap, drag_keeps }
        }
        PhonePart::Grid => (GestureOffers::HOLD | swipe).into(),
        PhonePart::Slider(index) | PhonePart::SliderTrack(index) => ctk::LeafOffers {
            gestures: Some(GestureOffers::direct_slider(ctk::GestureAxis::Vertical)),
            tap: ctx.snapshot().and_then(|snap| {
                crate::panels::brush_rail_tap(snap, snap.controls.resolve_phone_slider(index)?, ("phone-slider", index), true, ev.display_density)
            }),
            drag_keeps: None,
        },
        PhonePart::SliderPreview => GestureOffers::TAP.into(),
        PhonePart::SliderBookmark(_) => GestureOffers::TAP.into(),
        PhonePart::Title => if ctx.state().snapshot.as_deref().is_some_and(|s| s.layout.phone.movable) {
            ctk::LeafOffers::tap(ctk::TapBinding::TITLE)
        } else {
            ctk::LeafOffers::NONE
        },
        PhonePart::WindowControl(_) => ctk::LeafOffers::NONE,
    }
}

impl PhoneComponent {
    pub(crate) fn has_active_slide(&self) -> bool { self.reorder.as_ref().is_some_and(|(r, _, _)| !r.is_released()) }

    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let Some(mount) = out.mount_id(&ComponentKey::Phone) else { return };
        let Some(layout) = inputs.read(|ctx| phone_layout(ctx).cloned()) else { return };
        let Some(view) = inputs.read_shared(|ctx| ctx.frame().snapshot.and_then(|s| s.phone_bar.clone())) else { return };
        let _grid_rev = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.controls.surface_revision(ControlSurface::PhoneGrid)));
        let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let chrome = inputs.read(|ctx| ctx.frame().chrome);
        let order = inputs.read(|ctx| ctx.frame().window_control_order);
        let color_pair = inputs.read(|ctx| ctx.frame().snapshot.map(|s| crate::panels::color::color_pair(s, None)));
        let unsaved = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.unsaved_mark(&[], None))) == Some(layer_ui::UnsavedMark::MainMenu);
        let pager_offset = f32::from_bits(inputs.read(|ctx| {
            let off = ctx.state().phone.pager.offset_px(ctx.frame().now_ns);
            if off.abs() > f32::EPSILON { off.to_bits() } else { 0 }
        }));
        let _pages_key = inputs.read(|ctx| {
            ctx.frame().snapshot.map(|s| (Arc::as_ptr(&s.phone_workspace_pages) as *const () as usize, s.phone_workspace_pages.len()))
        });
        let neighbor_indices = inputs.read(move |ctx| {
            if pager_offset.abs() <= f32::EPSILON { return None; }
            let snap = ctx.frame().snapshot?;
            let active_idx = snap.phone_workspace_index()?;
            let neighbor_idx = if pager_offset < 0.0 {
                active_idx.checked_add(1).filter(|&i| i < snap.phone_workspace_pages.len())?
            } else {
                active_idx.checked_sub(1)?
            };
            Some((active_idx, neighbor_idx))
        });
        let cancel_gen = inputs.read(|ctx| ctx.state().phone.reorder_cancel_gen);
        if self.reorder.as_ref().is_some_and(|(_, _, drag_gen)| *drag_gen != cancel_gen) {
            self.reorder = None;
        }
        let reorder = self.reorder.as_ref().filter(|(r, _, _)| r.source().1 < view.tiles.len()).map(|(drag, target, _)| {
            PhoneGridReorder { from: drag.source().1, target: *target, ghost: drag.ghost(), removing: false }
        });
        inputs.publish(
            (out, mount, layout, view, loc, theme, chrome, order, color_pair, unsaved, pager_offset, neighbor_indices, reorder),
            |ctx, (out, mount, layout, view, loc, theme, chrome, order, color_pair, unsaved, pager_offset, neighbor_indices, reorder)| {
                let allocator = &ctx.state().allocator;
                let pager_tr = phone_pager_translation(layout.landscape, pager_offset);
                let grid_tx = (pager_offset.abs() > f32::EPSILON).then(|| {
                    out.alloc_transform(allocator, PropertyTarget::Surface(PHONE_BAR_NODE_ID), pager_tr, [1.0, 1.0])
                });
                let neighbor_data = neighbor_indices.zip(ctx.frame().snapshot).and_then(|((active_idx, neighbor_idx), snap)| {
                    let page = snap.phone_workspace_pages.get(neighbor_idx)?;
                    let shift = pager_offset + if neighbor_idx > active_idx { 1.0 } else { -1.0 } * phone_pager_stride(&layout);
                    let offset = phone_pager_translation(layout.landscape, shift);
                    let (_, _, n_grid, n_tiles, _) = layout.grid_for_count(page.tiles.len());
                    let n_tx = out.alloc_transform(
                        allocator,
                        PropertyTarget::PageLayer(hash_key("phone-pager-neighbor")),
                        offset,
                        [1.0, 1.0],
                    );
                    Some((bounds_to_rect(n_grid), &page.tiles[..], n_tiles.into_iter().map(bounds_to_rect).collect::<Vec<_>>(), n_tx, offset))
                });
                let neighbor_grid = neighbor_data.as_ref().map(|(grid_rect, tiles, tile_rects, transform, offset)| PhoneGridNeighbor {
                    grid_rect: *grid_rect, tiles, tile_rects, color_pair, transform: *transform, offset: *offset,
                });
                let grid_offers = ctx.frame().snapshot.and_then(|s| s.controls.surface(ControlSurface::PhoneGrid));
                let parts = mount_phone_bar(out, ComponentKey::Phone, mount, &theme, &PhoneBarContent {
                    layout: &layout, view: &view, grid_offers, reorder, grid_transform: grid_tx, grid_offset: pager_tr, neighbor_grid,
                    color_pair, unsaved, chrome, window_control_order: order, loc: loc.as_ref(),
                });
                ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Phone(parts));
            },
        );
    }

    pub(crate) fn long_press(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>) -> Update<AppIntent> {
        let (Some(hit), Some(part), Some(rect)) = (hit, hit.and_then(|h| ctx.parts().phone(h)), hit.and_then(|h| ctx.rect_of(h))) else { return Update::ignored() };
        if matches!(part, PhonePart::Tile(_) | PhonePart::Grid) {
            crate::popup::open_context_menu(ctx, hit, rect, None, true, Some(part.node())).unwrap_or_else(Update::ignored)
        } else { Update::ignored() }
    }

    pub(crate) fn key(&mut self, ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
        let (Some(node), Some(snap)) = (ctx.focused(), ctx.snapshot_arc()) else { return Update::ignored() };
        let Some(view) = snap.phone_bar.as_deref() else { return Update::ignored() };
        if crate::panels::activation_key(key)
            && let Some(tile) = view.tiles.iter().find(|t| PhonePart::Tile(t.id).node() == node)
        {
            return wrap_phone_tile(ctx, tile).with_rebuild();
        }
        Update::ignored()
    }

    pub(crate) fn handle_pointer(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect, event: &PointerEvent, interaction: Interaction) -> Update<AppIntent> {
        let part = hit.and_then(|hit| ctx.parts().phone(hit));
        if ctx.state().phone.pager.track.is_owned_by(event) {
            let Some(snap) = ctx.snapshot_arc() else { return Update::consumed().with_release() };
            let reduced = ctx.state().motion.reduced_motion();
            return ctx.state_mut().phone.pager.pointer(&snap, event, reduced);
        }
        if let Some(update) = self.handle_reorder_pointer(ctx, part, hit_rect, event) { return update; }
        let is_drag = event.phase == PointerPhase::Down && part == Some(PhonePart::Title) && ctx.state().snapshot.as_deref().is_some_and(|s| s.layout.phone.movable);
        let control = match part { Some(PhonePart::WindowControl(b)) => Some(b), _ => None };
        if let Some(upd) = ctx.state_mut().window_chrome.handle_pointer(is_drag, control, event, interaction) { return upd; }
        match part {
            Some(PhonePart::Title | PhonePart::Grid) => Update::consumed(),
            Some(PhonePart::Tile(tile_id)) => button_pointer_update(event, || activate_tile(ctx, tile_id, hit.unwrap(), hit_rect, event)),
            _ => Update::ignored(),
        }
    }

    fn handle_reorder_pointer(&mut self, ctx: &mut CapyEventCtx<'_>, part: Option<PhonePart>, hit_rect: Rect, event: &PointerEvent) -> Option<Update<AppIntent>> {
        let layout = ctx.layout_arc();
        let phone = layout.resolved.as_ref()?.phone.as_ref()?;
        let snap = ctx.snapshot_arc()?;
        let tiles = &snap.phone_bar.as_deref()?.tiles;
        let cancel_gen = ctx.state().phone.reorder_cancel_gen;
        if self.reorder.as_ref().is_some_and(|(_, _, drag_gen)| *drag_gen != cancel_gen) {
            self.reorder = None;
            ctx.state_mut().phone.tile_editing = false;
            ctx.state_mut().phone.quick_menu_drag_ghost = None;
            ctx.state_mut().phone.reorder_held_press = None;
            return Some(Update::consumed().with_release().with_rebuild());
        }
        let (_, _, _, occupied, empty) = phone.grid_for_count(tiles.len());
        let cell_drop = |pos: [f32; 2], from: usize, fallback: usize| {
            if let Some(d) = drop_slot(occupied.iter().enumerate().map(|(i, b)| (i, bounds_to_rect(*b))), pos, !phone.landscape) {
                return d.reorder_index(from, tiles.len());
            }
            if empty.iter().any(|b| b.contains(pos[0], pos[1])) {
                return tiles.len().saturating_sub(1);
            }
            fallback
        };
        let quick_menu_open = snap.customization.quick_menu.is_some();
        let control_for = |tile_id: u32| {
            tiles.iter().find(|t| t.id == tile_id).and_then(|t| match t.kind {
                layer_ui::PhoneTileKind::Control(control) => Some(control),
                _ => None,
            })
        };
        if let Some((reorder, slot, _)) = self.reorder.as_mut().filter(|(reorder, ..)| event.belongs_to(reorder.press_id())) {
            let (tile_id, from, adoption_serial) = *reorder.source();
            let dragged_control = quick_menu_open.then(|| control_for(tile_id)).flatten();
            let step = reorder.track(event, || ctx.state_mut().shell.next_action_seq());
            if !step.consumed { return None; }
            let ghost = reorder.ghost();
            let (mut drop_to, mut finish, mut dropped_in_qm) = (None, false, false);
            let mut upd = step.flat_map(|s| match s {
                ReorderStep::Moved(pos) => {
                    *slot = cell_drop(pos, from, *slot);
                    let mut u = Update::consumed().with_rebuild();
                    if let Some(control) = dragged_control {
                        let under = ctx.state().drop_surface_at(pos, Some(event.source), crate::host::DraggedSurface::PhoneBar);
                        u.push_intent(AppIntent::from(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::DragControl {
                                control,
                                phase: ContactPhase::Move,
                                position: pos,
                                viewport: event.viewport,
                                drop_under: under,
                            },
                        }));
                    }
                    u
                }
                ReorderStep::Dropped(pos) => {
                    let under = dragged_control.map(|_| ctx.state().drop_surface_at(pos, Some(event.source), crate::host::DraggedSurface::PhoneBar));
                    dropped_in_qm = under == Some(layer_ui::DropSurface::QuickMenu);
                    let inside = bounds_to_rect(phone.grid).contains(pos);
                    drop_to = (!dropped_in_qm).then(|| cell_drop(pos, from, if inside { *slot } else { from }));
                    finish = true;
                    let mut u = Update::consumed();
                    if let (Some(control), Some(under)) = (dragged_control, under) {
                        u.push_intent(AppIntent::from(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::DragControl {
                                control,
                                phase: ContactPhase::Up,
                                position: pos,
                                viewport: event.viewport,
                                drop_under: under,
                            },
                        }));
                    }
                    u
                }
                ReorderStep::Cancelled => {
                    finish = true;
                    let mut u = Update::consumed();
                    if let Some(control) = dragged_control {
                        u.push_intent(AppIntent::from(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::DragControl {
                                control,
                                phase: ContactPhase::Cancel,
                                position: event.pos,
                                viewport: event.viewport,
                                drop_under: layer_ui::DropSurface::Canvas,
                            },
                        }));
                    }
                    u
                }
            });
            ctx.state_mut().phone.quick_menu_drag_ghost = (!finish && dragged_control.is_some()).then_some(ghost);
            if finish {
                self.reorder = None;
                ctx.state_mut().phone.tile_editing = false;
                ctx.state_mut().phone.quick_menu_drag_ghost = None;
                ctx.state_mut().phone.reorder_held_press = None;
                if !dropped_in_qm && let Some(to) = drop_to && to != from {
                    let remaining: Vec<u32> = tiles.iter().filter(|t| t.id != tile_id).map(|t| t.id).collect();
                    upd.push_intent(AppIntent::from(UiAction::Phone {
                        action: PhoneAction::MoveTool { tile: tile_id, before: remaining.get(to).copied(), adoption_serial: Some(adoption_serial) },
                    }));
                }
            }
            return Some(upd);
        }
        if !event.yields_to(self.reorder.as_ref().map(|(drag, ..)| drag.press_id())) && let Some(PhonePart::Tile(tile_id)) = part && Pickup::Hold.lifts(event)
            && let Some(from) = tiles.iter().position(|t| t.id == tile_id)
        {
            let drag = ReorderDrag::pickup((tile_id, from, snap.workspace_adoption_serial), event, hit_rect);
            let ghost = drag.ghost();
            self.reorder = Some((drag, from, cancel_gen));
            ctx.state_mut().phone.tile_editing = true;
            ctx.state_mut().phone.reorder_held_press = Some(event.press_or_alloc());
            let mut upd = Update::consumed().with_capture().with_rebuild();
            if quick_menu_open && let Some(control) = control_for(tile_id) {
                let under = ctx.state().drop_surface_at(event.pos, Some(event.source), crate::host::DraggedSurface::PhoneBar);
                ctx.state_mut().phone.quick_menu_drag_ghost = Some(ghost);
                upd.push_intent(AppIntent::from(UiAction::QuickMenu {
                    action: layer_ui::QuickMenuAction::DragControl {
                        control,
                        phase: ContactPhase::Down,
                        position: event.pos,
                        viewport: event.viewport,
                        drop_under: under,
                    },
                }));
            }
            return Some(upd);
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct PhoneSlidersComponent {
    pub(crate) output: crate::panel_ctx::PanelRenderOutput,
}

fn activate_slider_bookmark(ctx: &CapyEventCtx<'_>, index: usize) -> Update<AppIntent> {
    let Some(snap) = ctx.snapshot() else { return Update::consumed() };
    let Some(bound) = snap.controls.resolve_phone_slider(index) else { return Update::consumed() };
    let Some(source) = bound.bookmark else { return Update::consumed() };
    if ctx.state().snapshot.as_deref().is_some_and(|live| !live.controls.has_ref(source)) {
        return Update::consumed();
    }
    Update::intent(AppIntent::from(ControlInput::activate(
        source,
        UiAction::ToggleSliderBookmark { control: PhoneLayout::SLIDERS[index] },
    ))).with_rebuild()
}

pub(crate) fn sliders_accessibility_action(
    ctx: &mut CapyEventCtx<'_>,
    req: &accesskit::ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != accesskit::Action::Click {
        return None;
    }
    (0..2)
        .find(|&index| PhonePart::SliderBookmark(index).node() == req.target_node)
        .map(|index| activate_slider_bookmark(ctx, index))
}

impl PhoneSlidersComponent {
    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        self.output = Default::default();
        let Some(mount) = out.mount_id(&ComponentKey::PhoneSliders) else { return };
        let Some(layout) = inputs.read(|ctx| phone_layout(ctx).cloned()) else { return };
        let visible = inputs.read(|ctx| ctx.frame().snapshot.zip(phone_layout(ctx)).is_some_and(|(s, p)| s.phone_bar.is_some() && sliders_visible(s, p)));
        if !visible { return; }
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
        let _motion = inputs.read(|ctx| {
            let (sliders, now_ns) = (&ctx.state().phone.sliders, ctx.frame().now_ns);
            [sliders.reveal_progress(0, now_ns), sliders.reveal_progress(1, now_ns), sliders.slider().preview_swipe().offset(now_ns)].map(f32::to_bits)
        });
        let values = inputs.read(|ctx| {
            let snap = ctx.frame().snapshot?;
            Some([0, 1].map(|i| {
                let bound = snap.controls.resolve_phone_slider(i)?;
                let bind = bound.binding;
                let num = &bound.field.numeric;
                let val = ctx.state().phone.slider_value(i, bound.field.value);
                let (fill, text) = resolve_slider_fill_and_text(num, val);
                let bookmarks = if num.same_rules(&bind.numeric()) {
                    slider_bookmarks_for(&snap.settings.settings, snap.brush.brush.preset, bind, val)
                } else { Vec::new() };
                Some((bind, val.to_bits(), fill.to_bits(), text, bookmarks, bound.bookmark.is_some(), num.on_screen))
            }))
        });
        let Some(values) = values else { return };
        let rail_vals = [0, 1].map(|i| values[i].as_ref().map(|v| (v.0, f32::from_bits(v.1), v.5)));
        let preview = inputs.read(move |ctx| {
            let now_ns = ctx.frame().now_ns;
            let idx = ctx.state().phone.sliders.slider().painted_preview(now_ns)? as usize;
            let (binding, displayed, show_bookmark) = (*rail_vals.get(idx)?)?;
            if !ctx.state().phone.sliders.shows_preview(idx, visible, ctx.frame().phone_sheet_progress, now_ns) { return None; }
            let snap = ctx.frame().snapshot?;
            let generation = ctx.state().phone.slider_preview_generation();
            let scale = (snap.camera.viewport[0] as f32 / ctx.frame().viewport[0]).max(f32::EPSILON);
            let bound = snap.controls.resolve_phone_slider(idx);
            let view_scale = bound.map_or(snap.camera.zoom / scale, |b| b.field.preview_scale_at(displayed, snap.camera.zoom, scale));
            let strength_val = rail_vals.iter().flatten().find(|(b, _, _)| *b == layer_ui::ToolbarNumericBinding::BrushStrength).map(|(_, v, _)| *v)
                .or_else(|| snap.controls.resolve_toolbar_slider(layer_ui::ToolbarNumericBinding::BrushStrength).map(|b| b.field.value));
            let strength_active = ctx.state().phone.sliders.slider().contacts().any(|(_, t, _)| t.binding == layer_ui::ToolbarNumericBinding::BrushStrength);
            let body_filter = ctx.state().phone.sliders.slider().preview_body_filter(idx as u32);
            let stamp = (!crate::panels::toolbar::preview_uses_sample(bound.map(|b| b.binding).or(Some(binding)), snap.stroke_active, strength_active, strength_val))
                .then(|| ctx.state().panels.shared.toolbar_stamp.get()).flatten().map(|&(id, w, h, e, _, u)| (id, w, h, e.to_bits(), u));
            Some((idx, generation, show_bookmark, view_scale.to_bits(), body_filter, stamp))
        });
        let second_tap = inputs.read(move |ctx| {
            let (index, tap) = ctx.state().phone.sliders.second_tap()?;
            Some((index, tap, ctx.state().phone.slider_preview_generation()))
        });
        let takes_open_presses = inputs.read(|ctx| [0, 1].map(|i| ctx.state().phone.sliders.takes_open_presses(i)));
        let sliders_effect = inputs.read(|ctx| ctx.frame().phone_sliders_effect);
        self.output.requested_toolbar_stamp = preview.is_some();
        inputs.publish(
            (out, mount, layout, theme, loc, values, preview, sliders_effect, second_tap, takes_open_presses),
            |ctx, (out, mount, layout, theme, loc, values, preview, sliders_effect, second_tap, takes_open_presses)| {
                let allocator = &ctx.state().allocator;
                let titles = [0, 1].map(|i| {
                    values[i].as_ref().map(|v| {
                        loc.text(v.0.caption(v.6))
                    })
                });
                let root_transform = allocator.id_for(PropertyTarget::PhoneSliders);
                let rects = ctx.state().phone.sliders.rects(&layout, 0.0, ctx.frame().now_ns);
                let entries = [0, 1].map(|i| {
                    let value = values[i].as_ref()?;
                    let title = titles[i].as_ref()?;
                    let fill = f32::from_bits(value.2);
                    let geom = phone_slider_geometry_in(&layout, rects[i]);
                    let thumb_transform = out.alloc_transform_with_parent(
                        allocator,
                        PropertyTarget::SliderThumb(mount, slider_id(i)),
                        Some(root_transform),
                        geom.thumb_offset(fill),
                        [1.0, 1.0],
                    );
                    Some(PhoneSliderMountEntry {
                        binding: value.0,
                        rect: rects[i],
                        takes_open_presses: takes_open_presses[i],
                        fill,
                        value: f32::from_bits(value.1),
                        value_text: value.3.as_str(),
                        title: title.as_ref(),
                        bookmarks: &value.4,
                        thumb_transform,
                    })
                });
                let preview = preview.map(|(index, generation, show_bookmark, view_scale_bits, body_filter, stamp)| PhoneSliderPreviewMount {
                    index,
                    generation,
                    show_bookmark,
                    stamp_texture: stamp.map(|(id, w, h, e, untinted)| (id, w, h, f32::from_bits(e), untinted)),
                    view_scale: f32::from_bits(view_scale_bits),
                    body_filter,
                    on_screen: values.get(index).and_then(Option::as_ref).is_some_and(|value| value.6),
                    swipe: ctx.state().phone.sliders.slider().preview_swipe(),
                    localizer: loc.as_ref(),
                });
                let (parts, _) = mount_phone_sliders(out, ComponentKey::PhoneSliders, mount, &theme, &PhoneSlidersContent {
                    layout: &layout,
                    entries,
                    root_transform,
                    effect: sliders_effect,
                    preview,
                    second_tap,
                });
                ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Phone(parts));
            },
        );
    }

    pub(crate) fn key(&mut self, ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
        let (Some(node), Some(snap)) = (ctx.focused(), ctx.snapshot_arc()) else { return Update::ignored() };
        let (now_ns, reduced) = (ctx.now_ns(), ctx.state().motion.reduced_motion());
        for index in 0..2 {
            if PhonePart::SliderBookmark(index).node() == node && crate::panels::activation_key(key) {
                return activate_slider_bookmark(ctx, index);
            }
            if PhonePart::Slider(index).node() == node {
                let Some(bound) = snap.controls.resolve_phone_slider(index) else {
                    return Update::consumed();
                };
                ctx.state_mut().phone.sliders.set_keyboard_focus(index, true, now_ns, reduced);
                let shift_step = if key.modifiers.shift { 5i32 } else { 1i32 } as f64;
                let step = match key.keysym {
                    KEYSYM_UP | KEYSYM_RIGHT => Some(shift_step),
                    KEYSYM_DOWN | KEYSYM_LEFT => Some(-shift_step),
                    _ => None,
                };
                if let Some(steps) = step {
                    let current = ctx.state().phone.slider_value(index, bound.field.value);
                    if let Ok(res) = bound.field.numeric.resolve(f64::from(current), NumericOperation::Step { steps }) {
                        let next = res.value as f32;
                        let seq = ctx.state_mut().shell.next_action_seq();
                        ctx.state_mut().phone.slider_optimistic[index].set(next, Some(seq));
                        return Update::intent(AppIntent::from(ControlInput::activate(
                            bound.edit,
                            UiAction::SetToolSetting { id: bound.field.id.into(), value: next },
                        ))).with_rebuild();
                    }
                    return Update::consumed();
                }
                return Update::ignored();
            }
        }
        Update::ignored()
    }

    pub(crate) fn handle_pointer(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, event: &PointerEvent) -> Update<AppIntent> {
        let reduced = ctx.state().motion.reduced_motion();
        let phone_contact = |id: &str, phase, value| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
        ctx.state_mut().phone.last_now_ns = ctx.state().phone.last_now_ns.max(event.now_ns);

        let swipe = ctx.state_mut().phone.sliders.preview_swipe_pointer(event, reduced);
        if swipe != SwipeStep::Ignored { return swipe.update(); }

        if let Some(press) = ctx.state().phone.sliders.resolve(event) {
            let Some((tile, target @ (setting_id, _))) = ctx.state().phone.sliders.target_for(press) else {
                return Update::consumed().with_release().with_rebuild();
            };
            let overlapped = ctx.state().phone.sliders.slider().was_overlapped(press);
            let idx = (tile.id as usize).min(1);
            let (result, released) = match event.phase {
                PointerPhase::Move => (ctx.state_mut().phone.sliders.move_pointer(press, event.pos), false),
                PointerPhase::Up => (
                    ctx.state_mut().phone.sliders.release(press, event.pos, event.is_double_click(), event.second_tap(), event.now_ns, reduced),
                    true,
                ),
                PointerPhase::Cancel | PointerPhase::Leave => (ctx.state_mut().phone.sliders.cancel_press(press, event.now_ns, reduced), true),
                PointerPhase::Down => (BrushSliderEvent::None, false),
            };
            let contact_id = ctx.state().running_edits.get(press);
            let mut out = if released { Update::consumed().with_release().with_rebuild() } else { Update::consumed().with_rebuild() };
            if released && overlapped { out = out.veto_tap(); }
            match result {
                BrushSliderEvent::Updated { value, commit, dragged, .. } => {
                    if dragged { out = out.veto_tap(); }
                    if let Some(contact_id) = contact_id {
                        let seq = commit.then(|| ctx.state_mut().shell.next_action_seq());
                        ctx.state_mut().phone.slider_optimistic[idx].set(value, seq);
                        let phase = if commit { ContactPhase::Up } else { ContactPhase::Move };
                        out.push_intent(crate::panels::wrap_contact_tail(Some(contact_id), phase, phone_contact(setting_id, phase, Some(value))));
                    } else if commit {
                        ctx.state_mut().phone.slider_optimistic[idx].clear();
                    }
                }
                BrushSliderEvent::Reset { value } => {
                    ctx.state_mut().phone.slider_optimistic[idx].clear();
                    if let Some(contact_id) = contact_id {
                        out.push_intent(crate::panels::brush_rail_reset(contact_id, target, value));
                    }
                }
                BrushSliderEvent::Cancelled { .. } => {
                    ctx.state_mut().phone.slider_optimistic[idx].clear();
                    if let Some(contact_id) = contact_id {
                        out.push_intent(AppIntent::from(ControlInput::cancel(contact_id)));
                    }
                }
                BrushSliderEvent::None if released => {
                    if let Some(contact_id) = contact_id {
                        out.push_intent(AppIntent::from(ControlInput::up(contact_id, phone_contact(setting_id, ContactPhase::Up, None))));
                    }
                }
                _ => {}
            }
            return out;
        }

        let part = hit.and_then(|hit| ctx.parts().phone(hit));
        match part {
            Some(PhonePart::SliderPreview) => return button_pointer_update(event, Update::consumed),
            Some(PhonePart::SliderBookmark(index)) => {
                return button_pointer_update(event, || activate_slider_bookmark(ctx, index));
            }
            _ => {}
        }
        let Some(PhonePart::Slider(index) | PhonePart::SliderTrack(index)) = part else { return Update::ignored() };
        let Some(phone) = ctx.hit_layout().resolved.clone().and_then(|r| r.phone.clone()) else { return Update::ignored() };
        let Some(snap) = ctx.snapshot_arc() else { return Update::ignored() };
        if !sliders_visible(&snap, &phone) { return Update::ignored(); }
        if event.phase != PointerPhase::Down { return Update::consumed().veto_tap(); }
        let Some(bound) = snap.controls.resolve_phone_slider(index) else {
            debug_assert!(false, "enabled phone slider {index} hit without live binding");
            return Update::ignored();
        };
        if ctx.state().snapshot.as_deref().is_some_and(|live| !live.controls.has_ref(bound.edit)) {
            return Update::ignored();
        }
        let (bind, numeric, value, setting_id) = (bound.binding, bound.field.numeric.clone(), ctx.state().phone.slider_value(index, bound.field.value), bound.field.id);
        let fill = resolve_slider_fill_and_text(&numeric, value).0;
        let tile = BrushSliderTile { id: index as u32, binding: bind };
        let bookmarks = if numeric.same_rules(&bind.numeric()) {
            layer_ui_kit::components::brush_slider::bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, bind)
        } else { Vec::new() };
        let spec = BrushSliderContactSpec { tile, numeric, target: (setting_id, bound.reset), pos: event.pos, value, fill, geometry: phone_slider_geometry_in(&phone, phone_slider_open_rect(&phone, index)) };
        let Some((press, change)) = ctx.state_mut().phone.sliders.begin_event(
            event, index, phone.sliders_peek, spec, &bookmarks, &snap.settings.localization, reduced,
        ) else { return Update::consumed(); };
        ctx.state_mut().phone.slider_preview_generation = ctk::next_popover_id();
        let contact_id = ctx.state_mut().running_edits.begin(crate::panels::STREAM_PHONE_SLIDER, press);
        let initial = match change {
            BrushSliderEvent::Updated { value: next, .. } => {
                ctx.state_mut().phone.slider_optimistic[index].set(next, None);
                Some(next)
            }
            _ => None,
        };
        let mut out = Update::consumed().with_capture().with_rebuild();
        out.push_intent(AppIntent::from(ControlInput::down(bound.edit, contact_id, snap.phone_turn_generation, phone_contact(setting_id, ContactPhase::Down, initial))));
        out
    }
}

fn name_bar_label_key() -> u64 { hash_key("phone-name-bar-label") }
fn name_bar_dot_key() -> u64 { hash_key("phone-name-bar-dot") }

pub(crate) fn name_bar_live_scalar(ctx: &CapyCtx<'_>, key: u64) -> Option<f32> {
    let phone = phone_layout(ctx)?;
    let morph = &ctx.state().settings_bar_morph;
    let bar = morph.shown().and_then(crate::host::SettingsBarFace::workspace_name_rect)
        .or_else(|| morph.outgoing().and_then(crate::host::SettingsBarFace::workspace_name_rect))
        .or_else(|| ctx.state().phone.pager.name_bar.borrow().last_rect())?;
    let pager = &ctx.state().phone.pager;
    let count = ctx.frame().snapshot.map_or(0, |s| s.phone_workspace_pages.len());
    let cursor = pager.cursor(ctx.frame().snapshot, ctx.frame().now_ns);
    if key == name_bar_label_key() {
        Some(workspace_name_label_offset(bar, cursor, phone.landscape))
    } else if key == name_bar_dot_key() {
        Some(workspace_name_dot_offset(count, cursor))
    } else {
        None
    }
}

pub(crate) fn paint_workspace_name_content(
    ctx: &CapyCtx<'_>,
    out: &mut CapyPaintCtx<'_>,
    bar_rect: Rect,
    names: &[Arc<str>],
    active: usize,
    landscape: bool,
) {
    if names.is_empty() || bar_rect.is_empty() {
        return;
    }
    let pager = &ctx.state().phone.pager;
    let refs: Vec<&str> = names.iter().map(Arc::as_ref).collect();
    let cursor = pager.cursor(ctx.frame().snapshot, ctx.frame().now_ns);
    let label_off = workspace_name_label_offset(bar_rect, cursor, landscape);
    let dot_off = workspace_name_dot_offset(refs.len(), cursor);
    let allocator = &ctx.state().allocator;
    let label_tx = out.alloc_transform(
        allocator,
        PropertyTarget::PhoneNameBarLabel,
        if landscape { [0.0, label_off] } else { [label_off, 0.0] },
        [1.0, 1.0],
    );
    let dot_tx = out.alloc_transform(
        allocator,
        PropertyTarget::PhoneNameBarDot,
        [dot_off, 0.0],
        [1.0, 1.0],
    );
    out.declare_live_translation(DeclaredLiveTranslation {
        key: name_bar_label_key(),
        transform: label_tx,
        base: [0.0, 0.0],
        scale: if landscape { [0.0, 1.0] } else { [1.0, 0.0] },
        damage: bar_rect,
    });
    out.declare_live_translation(DeclaredLiveTranslation {
        key: name_bar_dot_key(),
        transform: dot_tx,
        base: [0.0, 0.0],
        scale: [1.0, 0.0],
        damage: bar_rect,
    });
    pager.name_bar.borrow().paint_content_retained(
        out, &ctx.frame().theme, bar_rect, &refs, landscape, label_tx, dot_tx,
    );
    let label = refs.get(active).copied().or_else(|| refs.first().copied()).unwrap_or("");
    let key = ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, layer_ui::Panel::ToolSettings);
    out.a11y_owned(Some(crate::a11y::WORKSPACE_CONTAINER_NODE_ID), crate::a11y::SETTINGS_BAR_NODE_ID, key, || {
        ctk::a11y::labeled_node(accesskit::Role::Status, "workspace-name-bar", label, Some(bar_rect))
    });
}

fn wrap_phone_tile(ctx: &CapyEventCtx<'_>, tile: &layer_ui::PhoneTileView) -> Update<AppIntent> {
    if let PhoneTileKind::Control(control) = tile.kind && let Some(action) = control.direct_gallery_action() {
        return Update::intent(AppIntent::from(action));
    }
    let raw = UiAction::Phone { action: PhoneAction::ActivateTile { id: tile.id } };
    let Some(source) = ctx.snapshot().and_then(|s| s.controls.find_action(ControlSurface::PhoneGrid, &raw)) else {
        debug_assert!(!(tile.enabled || tile.tile.as_ref().is_some_and(|v| v.has_variants)), "enabled phone tile {} has no live binding", tile.id);
        return Update::consumed();
    };
    if !ctx.ref_is_live(source) { return Update::consumed(); }
    Update::intent(AppIntent::from(ControlInput::activate(source, raw)))
}

fn activate_tile(ctx: &mut CapyEventCtx<'_>, tile_id: u32, hit: LocalHit, rect: Rect, event: &PointerEvent) -> Update<AppIntent> {
    let Some(snap) = ctx.snapshot_arc() else { return Update::consumed() };
    let Some(tile_view) = snap.phone_bar.as_deref().and_then(|bar| bar.tiles.iter().find(|t| t.id == tile_id)) else { return Update::consumed() };
    if !tile_view.enabled && !tile_view.tile.as_ref().is_some_and(|v| v.has_variants) {
        return Update::consumed();
    }
    if let PhoneTileKind::Control(_) = tile_view.kind {
        let anchor = DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile_id) };
        let view = tile_view.tile.as_ref();
        if view.is_some_and(|v| v.menu) {
            return crate::popup::tool_menu(&snap, anchor, rect, (hit.mount, Some(PhonePart::Tile(tile_id).node()))).map_or_else(Update::consumed, Update::intent);
        }
        let raw = UiAction::Phone { action: PhoneAction::ActivateTile { id: tile_id } };
        let fallback = snap.controls.find_action(ControlSurface::PhoneGrid, &raw)
            .map(|source| ControlInput::Activate { source, action: Box::new(raw) });
        if let Some(update) = ctx.tool_click(ControlSurface::PhoneGrid, view.and_then(|v| Some((anchor, v.double_click.as_ref()?))), fallback, event) { return update; }
    }
    wrap_phone_tile(ctx, tile_view)
}

fn menu_content_clip_key() -> u64 { hash_key("phone-menu-content") }

struct MenuFrameKey {
    view: Arc<layer_ui::PhoneMenuView>, route: PhoneMenuRoute, try_bar: (Option<Bounds>, bool),
    natural: Option<(PhoneSheetKind, layer_ui::SheetFit)>, extents: [f32; 2], theme: CapyTheme, phone: PhoneLayout,
}

struct MenuFrame { samples: MenuSheetSamples, covered: bool, footer_h: f32, clips_content: bool, placed: Option<Arc<PlacedPhoneMenuPage>> }

struct MenuFrameGeometry<'a> {
    samples: MenuSheetSamples,
    try_bar: Option<&'a CanvasBarView>,
    footer_h: f32,
    content_clip_key: Option<u64>,
    placed: Option<Arc<PlacedPhoneMenuPage>>,
}

fn menu_samples(ctx: &CapyCtx<'_>) -> Option<([f32; 2], MenuSheetSamples)> {
    let (phone, sheet) = (phone_layout(ctx)?, &ctx.state().phone.sheet);
    if !sheet.owns(|k| k == PhoneSheetKind::Menu) { return None; }
    let snap = sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot)?;
    Some((phone.viewport, sheet.menu_geometry(phone, snap, &sheet_theme(&ctx.frame().theme, PhoneSheetKind::Menu, snap), ctx.frame().now_ns)?.samples))
}

pub(crate) fn menu_content_translation(ctx: &CapyCtx<'_>) -> [f32; 2] {
    menu_samples(ctx).map_or([0.0, 0.0], |(_, samples)| samples.content_translation())
}

pub(crate) fn menu_content_live_clip(ctx: &CapyCtx<'_>, key: u64) -> Option<(Rect, ctk_scene::Radii)> {
    (key == menu_content_clip_key()).then(|| menu_samples(ctx).map(|(vp, s)| s.content_live_clip(vp))).flatten()
}

pub(crate) fn menu_live_scalar(ctx: &CapyCtx<'_>, key: u64) -> Option<f32> {
    let stack = phone_menu_pages_stack();
    if key == stack {
        Some(ctx.state().phone.menu_swipe_sample(ctx.frame().now_ns))
    } else if key == ctk::PageStack::linked_key(stack) {
        Some(ctx.state().phone.sheet.linked_slide_progress(ctx.frame().now_ns, ctx.state().motion.reduced_motion()).unwrap_or(1.0))
    } else {
        None
    }
}

#[derive(Default)]
pub(crate) struct PhoneMenuShellComponent;

impl PhoneMenuShellComponent {
    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let Some(mount) = out.mount_id(&ComponentKey::PhoneMenuShell) else { return };
        let Some(layout) = inputs.read(|ctx| phone_layout(ctx).cloned()) else { return };
        if !inputs.read(|ctx| ctx.state().phone.sheet.owns(|k| k == PhoneSheetKind::Menu)) { return; }
        let snap_key = inputs.read(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot)?;
            let view = s.phone_menu.as_deref()?;
            let strip_hash = view.strip.iter().fold(0u64, |h, item| {
                hash_key((h, item.label.as_str(), item.icon.as_deref(), item.selected, item.enabled))
            });
            Some((
                s.revision,
                strip_hash,
                filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
            ))
        });
        if snap_key.is_none() { return; }
        let layout_check = layout.clone();
        let _layout_ext = inputs.read(move |ctx| sheet_retained_key(ctx, &layout_check, PhoneSheetKind::Menu, false));
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let open_footer_menu = inputs.read(|ctx| crate::overlays::open_canvas_menu(ctx.state()));
        inputs.publish(
            (out, mount, layout, theme, open_footer_menu),
            |ctx, (out, mount, layout, theme, open_footer_menu)| {
                let (state, now_ns) = (ctx.state(), ctx.frame().now_ns);
                let Some(snap) = state.phone.sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot) else { return };
                let theme = sheet_theme(&theme, PhoneSheetKind::Menu, snap);
                let Some(view) = snap.phone_menu.as_deref() else { return };
                let Some(geom) = state.phone.sheet.menu_geometry(&layout, snap, &theme, now_ns) else { return };
                let presented = state.phone.sheet.present(
                    out, &state.allocator, &layout, PhoneSheetKind::Menu, geom.footer_h, false, &theme, now_ns, true,
                );
                let label = snap.settings.localization.text(MessageId::MENU_MAIN_MENU);
                let close_label = snap.settings.localization.text(MessageId::COMMON_CLOSE);
                let parts = out.with_accessibility(!presented.retiring, |out| out.with_interactive(!presented.retiring, |out| {
                    mount_phone_menu_shell(out, ComponentKey::PhoneMenuShell, mount, &theme, crate::hit::SURFACE_SLOT_PRIMARY, &PhoneMenuShellContent {
                        view,
                        sheet: presented.sample,
                        sheet_transform: Some(presented.transform),
                        filter_footer: geom.try_bar,
                        open_footer_menu,
                        close_label: close_label.as_ref(),
                    }, &label)
                }));
                out.set_base_rect(presented.sample.open_rect, false);
                state.parts_builder.publish(mount, crate::targets::MountedParts::PhoneMenu(parts));
            },
        );
    }
}

fn menu_built_key(ctx: &CapyCtx<'_>, layout: &PhoneLayout) -> Option<(u32, u32, bool, Option<u64>)> {
    let sheet = &ctx.state().phone.sheet;
    let snap = sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot)?;
    let geom = sheet.menu_geometry(layout, snap, &sheet_theme(&ctx.frame().theme, PhoneSheetKind::Menu, snap), ctx.frame().now_ns)?;
    Some((
        geom.samples.built.footer_height().to_bits(),
        geom.samples.built.content_rect.width.to_bits(),
        geom.content_clip_key.is_some(),
        geom.placed.as_ref().map(|placed| placed.content_key()),
    ))
}

pub(crate) fn build_phone_menu_focus(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(layout) = inputs.read(|ctx| phone_layout(ctx).cloned()) else { return };
    if !inputs.read(|ctx| ctx.state().phone.sheet.active() == Some(PhoneSheetKind::Menu)) { return; }
    if inputs.read(|ctx| ctx.frame().snapshot.map(|s| (s.revision, s.phone_menu.is_some(), s.layout.phone.menu_navigation.clone(), s.layout.phone.sheet_serial))).is_none() { return; }
    let theme = inputs.read(|ctx| ctx.frame().theme);
    let layout_check = layout.clone();
    if inputs.read(move |ctx| menu_built_key(ctx, &layout_check)).is_none() { return; }
    inputs.publish((out, layout, theme), |ctx, (out, layout, theme)| {
        let Some(focused) = out.visible_focus_node() else { return };
        let (state, now_ns) = (ctx.state(), ctx.frame().now_ns);
        let Some(snap) = ctx.frame().snapshot else { return };
        let theme = sheet_theme(&theme, PhoneSheetKind::Menu, snap);
        let (Some(view), Some(geom)) = (snap.phone_menu.as_deref(), state.phone.sheet.menu_geometry(&layout, snap, &theme, now_ns)) else { return };
        let (route, Some(placed)) = (snap.layout.phone.menu_navigation.current(), geom.placed) else { return };
        let content_tx = state.allocator.id_for(PropertyTarget::PhoneMenuContent);
        out.set_root_transform(content_tx);
        paint_phone_menu_focus(out, &theme, &PhoneMenuFocusContent {
            view, route: &route, placed: &placed, focused, sheet: geom.samples.built, content_transform: content_tx,
            list_transform: state.allocator.id_for(PropertyTarget::PageLayer(hash_key("phone-menu-list"))),
            scroll_transform: state.allocator.id_for(PropertyTarget::Scroll(OverlayScroll::PhoneMenu.key())),
            content_clip_key: geom.content_clip_key,
            close_width: view.close_width,
        });
        out.set_base_rect(geom.samples.built.open_rect, false);
    });
}

pub(crate) struct PhoneMenuComponent { page: (u64, usize), direction: std::cmp::Ordering, carried: bool, sheet_serial: u64 }
impl Default for PhoneMenuComponent {
    fn default() -> Self { Self { page: (0, 0), direction: std::cmp::Ordering::Equal, carried: false, sheet_serial: 0 } }
}

pub(crate) fn menu_open(snap: &UiSnapshot) -> bool { snap.layout.phone.menu && snap.phone_menu.is_some() }
pub(crate) fn menu_visible(ctx: &CapyCtx<'_>) -> bool { visible(ctx) && ctx.state().phone.sheet.owns(|k| k == PhoneSheetKind::Menu) }

impl PhoneMenuComponent {
    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let Some(mount) = out.mount_id(&ComponentKey::PhoneMenu) else { return };
        let Some(layout) = inputs.read(|ctx| phone_layout(ctx).cloned()) else { return };
        if !inputs.read(|ctx| ctx.state().phone.sheet.owns(|k| k == PhoneSheetKind::Menu)) { return; }
        let retiring = inputs.read(|ctx| {
            ctx.state().phone.sheet.active() != Some(PhoneSheetKind::Menu)
                && ctx.state().phone.sheet.retiring_kind() == Some(PhoneSheetKind::Menu)
        });
        let snap_key = inputs.read(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot)?;
            Some((s.revision, s.phone_menu.is_some(), s.layout.phone.menu_navigation.clone(), s.layout.phone.sheet_serial))
        });
        if snap_key.is_none() { return; }
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let _reduced = inputs.read(|ctx| ctx.state().motion.reduced_motion());
        let layout_check = layout.clone();
        if inputs.read(move |ctx| menu_built_key(ctx, &layout_check)).is_none() { return; }
        let rtl = inputs.read(|ctx| ctx.frame().chrome.rtl);
        let scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
        let _scroll_rev = inputs.read(|ctx| ctx.state().phone.menu_nav.scroll().revision());
        let _swipe_key = inputs.read(|ctx| ctx.state().phone.menu_swipe.track.reuse_key(ctx.frame().now_ns));
        inputs.publish(
            (out, &mut *self, mount, layout, theme, retiring, rtl, scrollbars),
            |ctx, (out, this, mount, layout, theme, retiring, rtl, scrollbars)| {
                let (state, now_ns) = (ctx.state(), ctx.frame().now_ns);
                let Some(snap) = state.phone.sheet.retiring_snapshot(|k| k == PhoneSheetKind::Menu).or(ctx.frame().snapshot) else { return };
                let theme = sheet_theme(&theme, PhoneSheetKind::Menu, snap);
                let Some(view) = snap.phone_menu.as_deref() else { return };
                let Some(geom) = state.phone.sheet.menu_geometry(&layout, snap, &theme, now_ns) else { return };
                let built_sample = geom.samples.built;
                let content_tx = state.allocator.id_for(PropertyTarget::PhoneMenuContent);
                out.set_root_transform(content_tx);

                let (nav, route) = (&snap.layout.phone.menu_navigation, snap.layout.phone.menu_navigation.current());
                let page = (hash_key(route.name()), nav.depth());
                if snap.layout.phone.sheet_serial != this.sheet_serial {
                    this.sheet_serial = snap.layout.phone.sheet_serial;
                    (this.carried, this.direction, this.page) = (true, std::cmp::Ordering::Equal, page);
                } else if page != this.page {
                    (this.carried, this.direction, this.page) = (false, page.1.cmp(&this.page.1), page);
                }
                let page_swipe = match state.phone.menu_swipe.track.page_swipe_with_rtl(&page.0, rtl) {
                    ctk::PageSwipe::Rest | ctk::PageSwipe::RestRtl if this.carried => { this.carried = false; ctk::PageSwipe::Carried }
                    other => other,
                };
                let Some(placed) = geom.placed else { return };
                let parts = out.with_accessibility(!retiring, |out| out.with_interactive(!retiring, |out| {
                    mount_phone_menu_content(out, ComponentKey::PhoneMenu, mount, &theme, crate::hit::SURFACE_SLOT_PRIMARY, &PhoneMenuContent {
                        view,
                        sheet: built_sample,
                        content_transform: Some(content_tx),
                        content_clip_key: geom.content_clip_key,
                        focus_owner: ComponentKey::PhoneMenuFocus,
                        route: &route,
                        page: ctk::DialogPage {
                            key: page.0,
                            direction: this.direction,
                            transform: state.allocator.id_for(PropertyTarget::DialogPage(layer_ui_kit::components::header::phone_menu::PHONE_MENU_NODE_ID)),
                        },
                        page_clock: state.phone.sheet.page_slide_clock(),
                        placed: &placed,
                        page_swipe,
                        rtl,
                        page_key: PropertyTarget::PageLayer,
                        close_width: view.close_width,
                        scroll: state.phone.menu_nav.scroll(),
                        scrollbars: &scrollbars,
                        pool: &state.allocator,
                        scroll_key: PropertyTarget::Scroll(OverlayScroll::PhoneMenu.key()),
                    })
                }));
                out.set_base_rect(built_sample.open_rect, false);
                state.parts_builder.publish(mount, crate::targets::MountedParts::PhoneMenu(parts));
            },
        );
    }
}

pub(crate) fn handle_phone_menu_pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect, event: &PointerEvent, _interaction: Interaction) -> Update<AppIntent> {
    let part = hit.and_then(|hit| ctx.parts().phone_menu(hit));
    let layout = ctx.layout_arc();
    if let Some(upd) = handle_sheet_grip_pointer(ctx.state_mut(), &layout, event, part == Some(PhoneMenuPart::Grip), false) {
        return upd;
    }
    if ctx.state().phone.menu_swipe.track.is_owned_by(event) {
        let reduced = ctx.state().motion.reduced_motion();
        let (step, back) = {
            let ms = &mut ctx.state_mut().phone.menu_swipe;
            (ms.track.pointer(&phone_menu_swipe_settle_spec(ms.width), event, event.pos[0], reduced), ms.track.committed() == Some(true))
        };
        ctx.state_mut().phone.sync_menu_swipe_height(event.now_ns);
        return match step {
            SwipeStep::Released { .. } if back => {
                ctx.state_mut().phone.menu_swipe.held_press = None;
                Update::intent(AppIntent::MenuSwipeBack).with_release().with_rebuild()
            }
            SwipeStep::Released { .. } | SwipeStep::Cancelled => {
                let ms = &mut ctx.state_mut().phone.menu_swipe;
                (ms.held_press, ms.back) = (None, None);
                step.update()
            }
            step => step.update(),
        };
    }
    let Some(snap) = ctx.snapshot_arc() else { return Update::ignored() };
    let route = snap.layout.phone.menu_navigation.current();
    if let Some(PhoneMenuPart::FooterAction(target)) = part {
        return filter_try_bar(&snap).map_or_else(Update::consumed, |bar| {
            footer_target_pointer_update((Some(&snap), ctx.state().snapshot.as_deref()), bar.context, target, true, event, hit, hit_rect)
        });
    }
    match part {
        Some(PhoneMenuPart::Page | PhoneMenuPart::Body) | None => button_pointer_update(event, Update::consumed),
        Some(part) => button_pointer_update(event, || phone_menu_update(ctx, &snap, &route, part)),
    }
}

pub(crate) fn handle_phone_menu_key(ctx: &CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    let Some(snap) = ctx.snapshot_arc() else { return Update::ignored() };
    let Some(view) = snap.phone_menu.as_deref() else { return Update::ignored() };
    let route = snap.layout.phone.menu_navigation.current();
    let width = ctx.layout().resolved.as_ref().and_then(|r| r.phone.as_ref()).map_or(0.0, |phone| ctx.state().phone.sheet.menu_content_width(phone, ctx.now_ns()));
    let metrics = CAPY_METRICS.for_phone_sheet();
    let placed = ctx.state().phone.sheet.place_menu_page(view, &route, width, &metrics);
    let nav_parts = placed.as_deref().map_or(&[][..], PlacedPhoneMenuPage::nav_parts);
    let parts: Vec<_> = nav_parts.iter().copied().filter(|p| menu_action(&snap, &route, *p).is_some()).collect();
    let focused = ctx.focused().and_then(|node| parts.iter().position(|p| p.node() == node));
    let activate = |part: Option<&PhoneMenuPart>| part.map_or_else(Update::consumed, |p| phone_menu_update(ctx, &snap, &route, *p));
    match ctk::InlineMenuNav::key(key, focused, parts.len()) {
        ctk::InlineMenuKey::Back => Update::intent(AppIntent::from(UiAction::Phone {
            action: PhoneAction::MenuBack { route, menu: Some(snap.layout.phone.menu_serial) },
        })).with_rebuild(),
        ctk::InlineMenuKey::Focus(i) => parts.get(i).map_or_else(Update::consumed, |p| Update::consumed().with_focus(p.node())),
        ctk::InlineMenuKey::Open(i) => activate(i.and_then(|i| parts.get(i))
            .filter(|p| matches!(p, PhoneMenuPart::Row(_) | PhoneMenuPart::Switcher))
            .filter(|p| matches!(menu_action(&snap, &route, **p), Some(UiAction::Phone { action: PhoneAction::MenuSelect { .. } | PhoneAction::MenuOpen { .. } })))),
        ctk::InlineMenuKey::Activate(i) => activate(i.and_then(|i| parts.get(i))),
        ctk::InlineMenuKey::Ignored => Update::ignored(),
    }
}

fn phone_menu_update(ctx: &CapyEventCtx<'_>, snap: &UiSnapshot, route: &PhoneMenuRoute, part: PhoneMenuPart) -> Update<AppIntent> {
    let Some(action) = menu_action(snap, route, part) else { return Update::consumed() };
    let wrapped = if matches!(action, UiAction::Phone { action: PhoneAction::MenuActivate { .. } }) || matches!(part, PhoneMenuPart::Strip(_)) {
        match ctx.wrap_live_control(ControlSurface::PhoneMenu, action) { Some(w) => w, None => return Update::consumed() }
    } else { action };
    Update::intent(AppIntent::from(wrapped)).with_rebuild()
}

fn stamp_menu_open(action: UiAction, serial: u64) -> UiAction {
    match action {
        UiAction::Phone { action: PhoneAction::MenuOpen { page, .. } } => {
            UiAction::Phone { action: PhoneAction::MenuOpen { page, menu: Some(serial) } }
        }
        other => other,
    }
}

fn menu_page_reaches_preferences(view: &layer_ui::PhoneMenuView, route: &PhoneMenuRoute, depth: u8) -> bool {
    depth < 6 && view.pages.iter().find(|p| p.id == *route).is_some_and(|page| page.sections.iter().flatten().any(|row| {
        row.action.as_ref().is_some_and(UiAction::opens_preferences)
            || row.target.as_ref().is_some_and(|next| menu_page_reaches_preferences(view, next, depth + 1))
    }))
}

pub(crate) fn part_reaches_preferences(snap: &UiSnapshot, part: PhonePart) -> bool {
    matches!(part, PhonePart::Tile(id) if snap.phone_bar.as_deref().is_some_and(|b| b.tiles.iter().any(|t| {
        t.id == id && (t.kind == PhoneTileKind::Menu || (snap.layout.phone.hidden && t.kind == PhoneTileKind::Capy))
    })))
}

pub(crate) fn menu_part_reaches_preferences(snap: &UiSnapshot, route: &PhoneMenuRoute, part: PhoneMenuPart) -> bool {
    matches!(part, PhoneMenuPart::Back | PhoneMenuPart::Grip)
        || snap.phone_menu.as_deref().is_some_and(|view| match menu_action(snap, route, part) {
            Some(action) if action.opens_preferences() => true,
            Some(UiAction::Phone { action: PhoneAction::MenuSelect { route: target, .. } }) => menu_page_reaches_preferences(view, &target, 0),
            _ => false,
        })
}

fn menu_action(snap: &UiSnapshot, route: &PhoneMenuRoute, part: PhoneMenuPart) -> Option<UiAction> {
    let view = snap.phone_menu.as_deref()?;
    let menu = Some(snap.layout.phone.menu_serial);
    let row = |pos: [usize; 2]| view.pages.iter().find(|p| p.id == *route)?.sections.get(pos[0])?.get(pos[1]);
    match part {
        PhoneMenuPart::Strip(i) => view.strip.get(i)?.action.clone(),
        PhoneMenuPart::Back => Some(UiAction::Phone { action: PhoneAction::MenuBack { route: route.clone(), menu } }),
        PhoneMenuPart::Row(pos) => {
            let r = row(pos)?;
            r.target.clone().map(|route| UiAction::Phone { action: PhoneAction::MenuSelect { route, menu } }).or_else(|| r.action.clone())
        }
        PhoneMenuPart::Close(pos) => Some(row(pos)?.close.as_ref()?.action.clone()),
        PhoneMenuPart::Switcher => view.switcher.as_ref().map(|s| stamp_menu_open(s.action.clone(), snap.layout.phone.menu_serial)),
        PhoneMenuPart::SwitcherChoice(i) => view.switcher.as_ref()?.choices.get(i)?.action.clone(),
        PhoneMenuPart::SwitcherOptions => view.switcher.as_ref().and_then(|s| s.options.action.clone()).map(|a| stamp_menu_open(a, snap.layout.phone.menu_serial)),
        PhoneMenuPart::Grip | PhoneMenuPart::Body | PhoneMenuPart::Page | PhoneMenuPart::FooterAction(_) => None,
    }
}

#[cfg(test)]
#[path = "phone/tests.rs"]
pub(crate) mod tests;
