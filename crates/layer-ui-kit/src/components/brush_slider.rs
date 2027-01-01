use std::cell::Cell;

use ctk::{
    Border, Button, FocusRing, GlassRailSpec, Interaction, PaintCtx, PaintedButton, Shadow,
    TypeStyle,
};
use ctk_scene::{
    Color, CornerCurve, Edges, FillStyle, GlassMode, GradientStops, PolylineVertex, Radii, Rect, ShapeKind,
    TextAlign, TransformId,
};
use layer_ui::{
    Axis, BRUSH_THUMB_SHAPE, Edge, Localizer, NumericControl, NumericOperation, PhoneLayout,
    Settings, SliderBookmark, TOOLBAR_SLIDER_MOUSE_SLOP, TOOLBAR_SLIDER_PAINT, TileStyle,
    ToolbarContext, ToolbarControl, ToolbarNumericBinding, ToolbarSliderStyle,
    slider_bookmark_at, slider_bookmark_value, slider_preview_layout, toolbar_slider_dragging_with_slop,
    toolbar_slider_preview_placement, toolbar_slider_readout_metrics, toolbar_slider_scale,
    toolbar_slider_styled_layout,
};

use crate::theme::{CAPY_METRICS, CapyButton, CapyTheme, bounds_to_rect, rect_to_bounds};

const WEDGE_ALPHA: f32 = 0.22;
const OPACITY_LOW_ALPHA: f32 = 0.06;
const OPACITY_HIGH_ALPHA: f32 = 0.28;
const THUMB_BORDER_ALPHA: f32 = 0.6;
const FROST_THUMB_ALPHA_SCALE: [f32; 2] = [0.72, 0.62];
const FROST_THUMB_ALPHA_RANGE: [f32; 2] = [0.40, 0.72];
const FROST_THUMB_PRESS_BOOST: f32 = 0.12;
const FROST_THUMB_PRESS_MAX: f32 = 0.84;
const FROSTED_KNOB: KnobDepth = KnobDepth { edge_alpha: [0.15, 0.24], edge_width_scale: 1.0, shadow_alpha: [0.18, 0.30], shadow_offset_y: 1.0, shadow_blur: 3.5 };
const SOLID_KNOB: KnobDepth = KnobDepth { edge_alpha: [0.08, 0.10], edge_width_scale: 0.5, shadow_alpha: [0.08, 0.18], shadow_offset_y: 0.5, shadow_blur: 1.0 };
const FROST_THUMB_RIM_ALPHA: [f32; 2] = [0.72, 0.56];
const UNIT_ALPHA: f32 = 0.65;
const TITLE_FONT_RATIO: f32 = 0.75;
const MIN_READOUT_FONT_PX: f32 = 8.0;
const REFERENCE_READOUT: &str = "00.0";
pub const BRUSH_SLIDER_GRAB_ZONE_HALF_MM: f32 = 5.0;
const BRUSH_SLIDER_PRECISE_DOUBLE_TAP_REACH: f32 = 24.0;
const STRENGTH_SAMPLE_SHARE: f32 = 2.0 / 3.0;
const PREVIEW_SWIPE_TRAVEL: f32 = 64.0;
const PREVIEW_SWIPE_GIVE: f32 = 16.0;

struct KnobDepth {
    edge_alpha: [f32; 2],
    edge_width_scale: f32,
    shadow_alpha: [f32; 2],
    shadow_offset_y: f32,
    shadow_blur: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderGeometry {
    pub cap_rect: Rect,
    pub track_rect: Rect,
    pub travel_rect: Rect,
    pub show_value: bool,
    pub vertical: bool,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum BrushSliderMount { Tile, Standalone }

impl BrushSliderGeometry {
    pub fn compute(
        rect: Rect,
        axis: Axis,
        tile_style: TileStyle,
        slider_style: ToolbarSliderStyle,
        mount: BrushSliderMount,
    ) -> Self {
        let vertical = axis == Axis::Vertical;
        let cross = if vertical { rect.width } else { rect.height };
        let (grip, scale) = match mount {
            BrushSliderMount::Tile => (true, 1.0),
            BrushSliderMount::Standalone => (false, toolbar_slider_scale(cross)),
        };
        let layout =
            toolbar_slider_styled_layout(rect.width, rect.height, axis, tile_style, slider_style, grip);
        let cap_rect = bounds_to_rect(layout.cap).translate(rect.x, rect.y);
        let inset_along = |r: Rect, margin: f32| {
            let len = if vertical { r.height } else { r.width };
            let inset = margin.min((len * 0.5 - 2.).max(0.));
            if vertical {
                Rect::new(r.x, r.y + inset, r.width, (len - 2. * inset).max(0.))
            } else {
                Rect::new(r.x + inset, r.y, (len - 2. * inset).max(0.), r.height)
            }
        };
        let allocated = bounds_to_rect(layout.track).translate(rect.x, rect.y);
        let track_rect = inset_along(allocated, if grip { TOOLBAR_SLIDER_PAINT.inset } else { 0. });
        let travel_rect = inset_along(track_rect, TOOLBAR_SLIDER_PAINT.thumb[0] * scale * 0.5);
        Self {
            cap_rect,
            track_rect,
            travel_rect,
            show_value: layout.show_value,
            vertical,
            scale,
        }
    }

    pub fn for_tile_hit(hit_rect: Rect, travel_rect: Rect, vertical: bool) -> Self {
        Self {
            cap_rect: Rect::ZERO,
            track_rect: hit_rect,
            travel_rect,
            show_value: false,
            vertical,
            scale: 1.0,
        }
    }

    pub fn travel_length(&self) -> f32 {
        if self.vertical { self.travel_rect.height } else { self.travel_rect.width }
    }

    pub fn thumb_size(&self) -> [f32; 2] {
        let [along, across] = TOOLBAR_SLIDER_PAINT.thumb.map(|v| v * self.scale);
        if self.vertical { [across, along] } else { [along, across] }
    }

    pub fn thumb_offset(&self, fill: f32) -> [f32; 2] {
        ctk::slider_thumb_offset(self.travel_rect, self.vertical, fill)
            .map(|offset| (offset / self.scale).trunc() * self.scale)
    }

    pub fn thumb_rect_at(&self, fill: f32) -> Rect {
        let [width, height] = self.thumb_size();
        let track = self.travel_rect;
        let (x, y) = if self.vertical { (track.x + track.width / 2., track.max_y()) }
            else { (track.x, track.y + track.height / 2.) };
        let [dx, dy] = self.thumb_offset(fill);
        Rect::new(x + dx - width / 2., y + dy - height / 2., width, height)
    }

    pub fn position_for_point(&self, pos: [f32; 2]) -> f32 {
        if self.vertical {
            ((self.travel_rect.max_y() - pos[1]) / self.travel_rect.height.max(1.0)).clamp(0.0, 1.0)
        } else {
            ((pos[0] - self.travel_rect.x) / self.travel_rect.width.max(1.0)).clamp(0.0, 1.0)
        }
    }

    pub fn onto_track_axis(&self, pos: [f32; 2]) -> [f32; 2] {
        let track = self.travel_rect;
        if self.vertical { [track.x + track.width / 2., pos[1]] } else { [pos[0], track.y + track.height / 2.] }
    }

    pub fn distance_from_knob_along(&self, pos: [f32; 2], fill: f32) -> f32 {
        let thumb = self.thumb_rect_at(fill);
        if self.vertical {
            (pos[1] - (thumb.y + thumb.height * 0.5)).abs()
        } else {
            (pos[0] - (thumb.x + thumb.width * 0.5)).abs()
        }
    }

    pub fn grab_reach(&self, fill: f32, density: ctk::DisplayDensity) -> f32 {
        let thumb = self.thumb_rect_at(fill);
        let half_thumb = if self.vertical { thumb.height * 0.5 } else { thumb.width * 0.5 };
        density.mm_to_logical_px(BRUSH_SLIDER_GRAB_ZONE_HALF_MM).max(half_thumb)
    }

    pub fn in_grab_zone(&self, pos: [f32; 2], fill: f32, density: ctk::DisplayDensity) -> bool {
        self.thumb_rect_at(fill).contains(pos) || self.distance_from_knob_along(pos, fill) <= self.grab_reach(fill, density)
    }

    pub fn is_press_on_knob(
        &self,
        pos: [f32; 2],
        fill: f32,
        source: ctk::PointerSource,
        density: ctk::DisplayDensity,
    ) -> bool {
        if crate::pointer_kind(source) == Some(layer_ui::PointerKind::Touch) {
            self.in_grab_zone(pos, fill, density)
        } else {
            self.thumb_rect_at(fill).contains(pos)
        }
    }
}

pub fn brush_slider_drag_slop(source: ctk::PointerSource, policy: ctk::GesturePolicy) -> f32 {
    if crate::pointer_kind(source) == Some(layer_ui::PointerKind::Mouse) {
        TOOLBAR_SLIDER_MOUSE_SLOP
    } else {
        policy.slop
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushSliderTile {
    pub id: u32,
    pub binding: ToolbarNumericBinding,
}

impl BrushSliderTile {
    pub fn control(self) -> ToolbarControl {
        match self.binding {
            ToolbarNumericBinding::BrushSize => ToolbarControl::BrushSizeSlider,
            ToolbarNumericBinding::BrushStrength => ToolbarControl::BrushStrengthSlider,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BrushSliderContactSpec<K> {
    pub tile: BrushSliderTile,
    pub numeric: NumericControl,
    pub target: K,
    pub pos: [f32; 2],
    pub value: f32,
    pub fill: f32,
    pub geometry: BrushSliderGeometry,
}

struct BrushSliderContact<K> {
    tile: BrushSliderTile,
    numeric: NumericControl,
    target: K,
    origin: [f32; 2],
    last_pos: [f32; 2],
    origin_value: f32,
    relative_fill: f32,
    value: f32,
    fill: f32,
    slop: f32,
    moved: bool,
    relative: bool,
    deferred: bool,
    closes: bool,
    shows_preview: bool,
    overlapped: bool,
    pick: Option<(f32, f32)>,
    geometry: BrushSliderGeometry,
}

struct PreviewTrack { tile: u32, side: Edge, press: ctk::PressId, reduced: bool, swipe: ctk::DirectSwipe<()> }

#[derive(Default)]
pub struct PreviewSwipe {
    painted_side: Cell<Option<Edge>>,
    track: Option<PreviewTrack>,
}

impl PreviewSwipe {
    pub const fn new() -> Self { Self { painted_side: Cell::new(None), track: None } }

    fn spec() -> ctk::SettleSpec {
        let motion = &CAPY_METRICS.phone_motion;
        ctk::SettleSpec::stops(vec![0.0, PREVIEW_SWIPE_TRAVEL], motion.edge_slider_out, motion.workspace_pager_fling)
            .overshooting_below(PREVIEW_SWIPE_GIVE)
    }

    fn component(side: Edge) -> usize { usize::from(side.axis() == Axis::Vertical) }

    fn toward_slider(side: Edge) -> ctk::SwipeDirection {
        match side {
            Edge::Left | Edge::Top => ctk::SwipeDirection::Positive,
            Edge::Right | Edge::Bottom => ctk::SwipeDirection::Negative,
        }
    }

    pub fn claim<C: ctk::Component>(
        &self,
        leaf: &ctk::RoutedHit<C::Target, C::Key>,
        rect: Rect,
        down: &ctk::PointerEvent,
        begin: impl for<'a> FnMut(&mut C::EventCtx<'a>, ctk::SwipeClaimStart, &ctk::PointerEvent) -> bool + Send + 'static,
    ) -> Option<ctk::DirectionalClaim<C>>
    where
        C::Target: Clone + Send + 'static,
        C::Key: Clone + Send + 'static,
    {
        let side = self.painted_side.get()?;
        ctk::directional_swipe_claim(leaf, rect, down, side.axis().into(), Self::toward_slider(side), begin)
    }

    fn begin(&mut self, tile: u32, start: ctk::SwipeClaimStart, event: &ctk::PointerEvent, reduced: bool) -> bool {
        self.track = self.painted_side.get().map(|side| PreviewTrack {
            tile, side, press: event.press_or_alloc(), reduced,
            swipe: ctk::DirectSwipe::press(
                (), start.origin[Self::component(side)], Self::toward_slider(side).sign(), 0.0, start.device_ns, start.now_ns,
            ),
        });
        self.track.is_some()
    }

    fn held_press(&self) -> Option<ctk::PressId> {
        self.track.as_ref().filter(|track| track.swipe.is_held()).map(|track| track.press)
    }

    fn pointer(&mut self, event: &ctk::PointerEvent) -> ctk::SwipeStep {
        self.track.as_mut().filter(|track| event.belongs_to(track.press)).map_or(ctk::SwipeStep::Ignored, |track| {
            track.swipe.pointer(&Self::spec(), event, event.pos[Self::component(track.side)], track.reduced)
        })
    }

    pub fn offset(&self, now_ns: u64) -> f32 { self.track.as_ref().map_or(0.0, |track| track.swipe.position(now_ns)) }

    fn leaving(&self, now_ns: u64) -> Option<u32> {
        self.track.as_ref().filter(|track| track.swipe.target() > 0.0 && track.swipe.settling(now_ns)).map(|track| track.tile)
    }

    fn present<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, generation: u64) -> ([f32; 2], f32) {
        let Some(track) = &self.track else { return ([0.0; 2], 1.0) };
        let offset = ctx.present_settle(("slider-preview-swipe", generation), track.swipe.settle());
        let mut shift = [0.0; 2];
        shift[Self::component(track.side)] = offset * Self::toward_slider(track.side).sign();
        (shift, 1.0 - (offset / PREVIEW_SWIPE_TRAVEL).clamp(0.0, 1.0))
    }
}

pub struct BrushSliderState<K> {
    contacts: ctk::PressMap<BrushSliderContact<K>>,
    preview_tile: Option<u32>,
    preview_swipe: PreviewSwipe,
}

impl<K> Default for BrushSliderState<K> {
    fn default() -> Self {
        Self { contacts: ctk::PressMap::new(), preview_tile: None, preview_swipe: PreviewSwipe::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushSliderEvent {
    None,
    Updated { value: f32, fill: f32, commit: bool, dragged: bool },
    Reset { value: Option<f32> },
    Cancelled { origin_value: f32 },
}

pub fn brush_slider_tap(rail: impl std::hash::Hash, vertical: bool, density: ctk::DisplayDensity) -> ctk::TapBinding {
    let reach = density.mm_to_logical_px(BRUSH_SLIDER_GRAB_ZONE_HALF_MM);
    ctk::TapBinding::CONTROL
        .within(reach, reach.min(BRUSH_SLIDER_PRECISE_DOUBLE_TAP_REACH))
        .along(if vertical { ctk::GestureAxis::Vertical } else { ctk::GestureAxis::Horizontal })
        .keyed(ctk::hash_key(rail))
}

impl<K: Copy> BrushSliderState<K> {
    pub const fn new() -> Self { Self { contacts: ctk::PressMap::new(), preview_tile: None, preview_swipe: PreviewSwipe::new() } }
    pub fn resolve(&self, event: &ctk::PointerEvent) -> Option<ctk::PressId> { self.contacts.resolve(event) }
    pub fn target_for(&self, press: ctk::PressId) -> Option<(BrushSliderTile, K)> {
        self.contacts.get(press).map(|c| (c.tile, c.target))
    }
    pub fn contacts(&self) -> impl Iterator<Item = (ctk::PressId, BrushSliderTile, K)> + '_ {
        self.contacts.iter().map(|(press, c)| (press, c.tile, c.target))
    }
    pub fn preview_tile(&self) -> Option<u32> { self.preview_tile }
    pub fn is_dragging(&self) -> bool { !self.contacts.is_empty() }
    pub fn held_by_other(&self, event: &ctk::PointerEvent) -> bool {
        self.contacts.held_by_other(event) || event.yields_to(self.preview_swipe.held_press())
    }
    pub fn blocks_rail_entry(&self, event: &ctk::PointerEvent, tile_id: u32) -> bool {
        let live_other = |press: ctk::PressId| {
            if event.press_id().is_some() {
                event.yields_to(press)
            } else {
                !event.belongs_to(press)
            }
        };
        self.preview_swipe.held_press().is_some_and(live_other)
            || self.contacts.iter().any(|(press, c)| c.tile.id == tile_id && live_other(press))
    }
    fn surviving_preview_tile(&self) -> Option<u32> {
        self.contacts
            .values()
            .filter(|c| c.pick.is_none() && (c.shows_preview || c.moved))
            .map(|c| c.tile.id)
            .last()
    }
    pub fn was_overlapped(&self, press: ctk::PressId) -> bool {
        self.contacts.get(press).is_some_and(|c| c.overlapped)
    }
    pub fn is_relative(&self) -> bool { self.contacts.values().any(|c| c.relative) }
    pub fn is_picking(&self) -> bool { self.contacts.values().any(|c| c.pick.is_some()) }
    pub fn is_contact_on(&self, tile_id: u32) -> bool {
        self.contacts.values().any(|c| c.tile.id == tile_id && c.pick.is_none())
    }
    pub fn preview_body_filter(&self, tile_id: u32) -> ctk_scene::HitPointerFilter {
        if self.contacts.iter().any(|(press, c)| c.tile.id == tile_id && press.source.held_preview_filter() == ctk_scene::HitPointerFilter::NonPen) {
            ctk_scene::HitPointerFilter::NonPen
        } else {
            ctk_scene::HitPointerFilter::All
        }
    }
    pub fn shows_preview(&self) -> bool { self.preview_tile.is_some() }
    pub fn painted_preview(&self, now_ns: u64) -> Option<u32> { self.preview_tile.or_else(|| self.preview_swipe.leaving(now_ns)) }
    pub fn preview_swipe(&self) -> &PreviewSwipe { &self.preview_swipe }
    pub fn open_preview(&mut self, tile_id: u32) {
        self.preview_swipe.track = None;
        self.preview_tile = Some(tile_id);
    }

    pub fn begin_preview_swipe(&mut self, start: ctk::SwipeClaimStart, event: &ctk::PointerEvent, reduced: bool) -> bool {
        if self.held_by_other(event) {
            return false;
        }
        self.contacts.clear();
        self.preview_tile.is_some_and(|tile| self.preview_swipe.begin(tile, start, event, reduced))
            && self.preview_swipe_pointer(event) != ctk::SwipeStep::Ignored
    }

    pub fn preview_swipe_pointer(&mut self, event: &ctk::PointerEvent) -> ctk::SwipeStep {
        let step = self.preview_swipe.pointer(event);
        if matches!(step, ctk::SwipeStep::Released { index: 1.., .. }) { self.preview_tile = None; }
        step
    }

    pub fn dismiss_preview(&mut self) -> bool {
        self.contacts.is_empty() && self.hide_preview()
    }

    pub fn hide_preview(&mut self) -> bool {
        self.preview_swipe.track = None;
        self.preview_tile.take().is_some()
    }

    pub fn begin_event(
        &mut self,
        event: &ctk::PointerEvent,
        spec: BrushSliderContactSpec<K>,
        hidden: bool,
        bookmarks: &[f32],
        loc: &Localizer,
    ) -> Option<(ctk::PressId, BrushSliderEvent)> {
        if self.blocks_rail_entry(event, spec.tile.id) {
            return None;
        }
        self.contacts.retain_live(event);
        let press = event.press_or_alloc();
        Some((press, self.begin_contact(press, spec, event.display_density, event.policy, hidden, bookmarks, loc)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_contact(
        &mut self,
        press: ctk::PressId,
        spec: BrushSliderContactSpec<K>,
        density: ctk::DisplayDensity,
        policy: ctk::GesturePolicy,
        hidden: bool,
        bookmarks: &[f32],
        loc: &Localizer,
    ) -> BrushSliderEvent {
        let source = press.source;
        self.contacts.retain(|p, _| p.source != source);
        let overlapped = !self.contacts.is_empty();
        if overlapped {
            for c in self.contacts.values_mut() {
                c.overlapped = true;
            }
        } else {
            self.preview_tile = self.preview_tile.filter(|&shown| shown == spec.tile.id);
        }
        self.preview_swipe.track = None;
        let slop = brush_slider_drag_slop(source, policy);
        let resolved = |value: f32| spec.numeric.resolve(f64::from(value), NumericOperation::Format).ok().map(|r| (r.value as f32, r.fill as f32));
        let initial_fill = resolved(spec.value).map_or(spec.fill, |(_, fill)| fill).clamp(0.0, 1.0);
        let is_touch = crate::pointer_kind(source) == Some(layer_ui::PointerKind::Touch);
        let in_grab_zone = spec.geometry.in_grab_zone(spec.pos, initial_fill, density);
        let knob_probe = if hidden { spec.geometry.onto_track_axis(spec.pos) } else { spec.pos };
        let on_knob = spec.geometry.is_press_on_knob(knob_probe, initial_fill, source, density);
        let closes = !overlapped && !hidden && on_knob && self.preview_tile == Some(spec.tile.id);
        let position = spec.geometry.position_for_point(spec.pos);
        let travel = f64::from(spec.geometry.travel_length().max(1.0));
        let marks_apply = spec.numeric.same_rules(&spec.tile.binding.numeric());
        let pick = (hidden && marks_apply)
            .then(|| slider_bookmark_at(spec.tile.control(), bookmarks, f64::from(position), travel).and_then(resolved))
            .flatten()
            .filter(|&(value, _)| resolved(spec.value).is_none_or(|(current, _)| current != value));
        if on_knob || pick.is_some() {
            if pick.is_none() {
                self.preview_tile = Some(spec.tile.id);
            } else if !overlapped {
                self.preview_tile = None;
            }
            self.contacts.insert(press, BrushSliderContact {
                tile: spec.tile,
                numeric: spec.numeric,
                target: spec.target,
                origin: spec.pos,
                last_pos: spec.pos,
                origin_value: spec.value,
                relative_fill: initial_fill,
                value: spec.value,
                fill: initial_fill,
                slop,
                moved: false,
                relative: is_touch && in_grab_zone,
                deferred: true,
                closes,
                shows_preview: self.preview_tile == Some(spec.tile.id),
                overlapped,
                pick,
                geometry: spec.geometry,
            });
            return BrushSliderEvent::None;
        }
        let snapped = if marks_apply {
            slider_bookmark_value(spec.tile.control(), bookmarks, f64::from(position), travel, loc)
                .unwrap_or(f64::from(spec.value))
        } else {
            spec.numeric
                .resolve(f64::from(spec.value), NumericOperation::Position { position: f64::from(position) })
                .map_or(f64::from(spec.value), |r| r.value)
        };
        let (next, fill) = spec
            .numeric
            .resolve(snapped, NumericOperation::Format)
            .map_or((snapped as f32, initial_fill), |r| (r.value as f32, r.fill as f32));
        if hidden {
            self.preview_tile = Some(spec.tile.id);
        }
        self.contacts.insert(press, BrushSliderContact {
            tile: spec.tile,
            numeric: spec.numeric,
            target: spec.target,
            origin: spec.pos,
            last_pos: spec.pos,
            origin_value: spec.value,
            relative_fill: fill,
            value: next,
            fill,
            slop,
            moved: false,
            relative: false,
            deferred: false,
            closes: false,
            shows_preview: self.preview_tile == Some(spec.tile.id),
            overlapped,
            pick: None,
            geometry: spec.geometry,
        });
        BrushSliderEvent::Updated { value: next, fill, commit: false, dragged: false }
    }

    pub fn move_pointer(&mut self, press: ctk::PressId, pos: [f32; 2]) -> BrushSliderEvent {
        let Some(c) = self.contacts.get_mut(press) else { return BrushSliderEvent::None };
        c.moved = toolbar_slider_dragging_with_slop(
            c.moved,
            [pos[0] - c.origin[0], pos[1] - c.origin[1]],
            c.slop,
        );
        if !c.moved { return BrushSliderEvent::None; }
        c.pick = None;
        self.preview_tile = Some(c.tile.id);
        let position = if c.relative {
            let step_along = if c.geometry.vertical {
                c.last_pos[1] - pos[1]
            } else {
                pos[0] - c.last_pos[0]
            };
            c.last_pos = pos;
            c.relative_fill = (c.relative_fill + step_along / c.geometry.travel_length().max(1.0)).clamp(0.0, 1.0);
            c.relative_fill
        } else {
            c.last_pos = pos;
            c.geometry.position_for_point(pos)
        };
        let Ok(r) = c.numeric.resolve(f64::from(c.value), NumericOperation::Position { position: f64::from(position) })
            else { return BrushSliderEvent::None };
        c.value = r.value as f32;
        c.fill = r.fill as f32;
        BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: false, dragged: true }
    }

    pub fn release(&mut self, press: ctk::PressId, pos: [f32; 2], double_tap: bool) -> BrushSliderEvent {
        self.move_pointer(press, pos);
        let Some(c) = self.contacts.take(press) else { return BrushSliderEvent::None };
        let survivor = self.surviving_preview_tile();
        if c.moved {
            if self.preview_tile == Some(c.tile.id) || survivor.is_some() {
                self.preview_tile = survivor;
            }
            return BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: true, dragged: true };
        }
        let picked = c.pick.or_else(|| (!c.deferred).then_some((c.value, c.fill)));
        if double_tap && !c.overlapped {
            if self.preview_tile == Some(c.tile.id) { self.preview_tile = None; }
            return BrushSliderEvent::Reset { value: picked.map(|(value, _)| value) };
        }
        if let Some((value, fill)) = picked {
            if let Some(surviving) = survivor {
                self.preview_tile = Some(surviving);
            }
            return BrushSliderEvent::Updated { value, fill, commit: true, dragged: false };
        }
        if let Some(surviving) = survivor {
            self.preview_tile = Some(surviving);
        } else if c.closes {
            if self.preview_tile == Some(c.tile.id) { self.preview_tile = None; }
        } else {
            self.preview_tile = Some(c.tile.id);
        }
        BrushSliderEvent::None
    }

    pub fn cancel_press(&mut self, press: ctk::PressId) -> BrushSliderEvent {
        let Some(c) = self.contacts.take(press) else { return BrushSliderEvent::None };
        if self.preview_tile == Some(c.tile.id) {
            self.preview_tile = self.surviving_preview_tile();
        }
        BrushSliderEvent::Cancelled { origin_value: c.origin_value }
    }

    pub fn cancel(&mut self) -> Vec<(ctk::PressId, BrushSliderTile, K, f32)> {
        self.preview_tile = None;
        self.contacts
            .take_all()
            .map(|(press, c)| (press, c.tile, c.target, c.origin_value))
            .collect()
    }
}

pub struct BrushWedgeSlider<'a> {
    pub binding: ToolbarNumericBinding,
    pub geom: BrushSliderGeometry,
    pub tile_style: TileStyle,
    pub value_text: &'a str,
    pub unit: &'a str,
    pub on_screen: bool,
    pub title: &'a str,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
    pub state: Interaction,
    pub cap_state: Interaction,
}

impl BrushWedgeSlider<'_> {
    pub fn paint<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> BrushSliderGeometry {
        let geom = self.geom;
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let alpha_mul = if disabled { m.form.disabled_opacity } else { 1.0 };
        let scale = geom.scale;
        let paint = TOOLBAR_SLIDER_PAINT;
        let tr = geom.travel_rect;

        if !geom.cap_rect.is_empty() {
            self.paint_cap(ctx, theme, geom.cap_rect, disabled);
        }

        let (narrow, low, high) = match self.binding {
            ToolbarNumericBinding::BrushSize => (paint.narrow, WEDGE_ALPHA, WEDGE_ALPHA),
            ToolbarNumericBinding::BrushStrength => (paint.wide, OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA),
        };
        let [tip, bend] = paint.tip.map(|v| v * scale);
        let travel = geom.travel_length();
        let track_length = if geom.vertical { geom.track_rect.height } else { geom.track_rect.width };
        if track_length >= 16.0 * scale && travel > tip {
            let (start, shoulder) = if geom.vertical {
                let cx = tr.x + tr.width * 0.5;
                ([cx, tr.max_y()], [cx, tr.y + tip])
            } else {
                let cy = tr.y + tr.height * 0.5;
                ([tr.x, cy], [tr.max_x() - tip, cy])
            };
            ctx.polyline([
                PolylineVertex::new(start, 2.0 * narrow * scale, c.text.with_alpha(low * alpha_mul).0).with_cubic_cap(tip),
                PolylineVertex::new(shoulder, 2.0 * paint.wide * scale, c.text.with_alpha(high * alpha_mul).0).with_cubic_cap(tip + bend),
            ], false);
        }

        paint_slider_bookmarks(ctx, theme, geom, self.bookmarks, alpha_mul);
        self.paint_thumb(ctx, theme, geom, alpha_mul);

        geom
    }

    fn paint_thumb<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        geom: BrushSliderGeometry,
        alpha_mul: f32,
    ) {
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let scale = geom.scale;
        let base_thumb = geom.thumb_rect_at(0.0);
        let focus_ring = self.state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        let bw = m.border.standard;
        let dark = usize::from(c.dark);
        let base_color = if disabled {
            c.thumb
        } else {
            theme.state_tint(c.thumb, self.state, 0.0, 0.16)
        };
        let glass = theme.uses_glass();
        let depth = if glass { &FROSTED_KNOB } else { &SOLID_KNOB };
        let border = if theme.high_contrast {
            Border::new(c.text.with_alpha(THUMB_BORDER_ALPHA * alpha_mul), bw)
        } else {
            let edge = if c.dark { Color::WHITE } else { c.shadow };
            Border::new(edge.with_alpha(depth.edge_alpha[dark] * alpha_mul), bw * depth.edge_width_scale)
        };
        let shadow = (!theme.high_contrast).then_some(Shadow {
            color: c.shadow.with_alpha(depth.shadow_alpha[dark] * alpha_mul),
            offset: [0.0, depth.shadow_offset_y * scale],
            blur_radius: depth.shadow_blur * scale,
        });
        let mut frost_alpha = (c.surface.0[3] * FROST_THUMB_ALPHA_SCALE[dark])
            .clamp(FROST_THUMB_ALPHA_RANGE[0], FROST_THUMB_ALPHA_RANGE[1]);
        if !disabled && self.state.contains(Interaction::PRESSED) {
            frost_alpha = (frost_alpha + FROST_THUMB_PRESS_BOOST).min(FROST_THUMB_PRESS_MAX);
        }
        ctx.with_transform(self.thumb_transform, |ctx| {
            let mut body = ctx.declare(base_thumb).superellipse().border(border).focus_ring(focus_ring);
            if let Some(shadow) = shadow {
                body = body.shadow(shadow);
            }
            if glass {
                body.glass(base_color.with_alpha(frost_alpha * alpha_mul), GlassMode::CanvasBlur).finish();
                let inner_rect = base_thumb.inset(Edges::all(bw));
                if !inner_rect.is_empty() {
                    let inner_rim = Border::new(Color::WHITE.with_alpha(FROST_THUMB_RIM_ALPHA[dark] * alpha_mul), bw);
                    ctx.declare(inner_rect).superellipse().border(inner_rim).finish();
                }
            } else {
                body.fill(base_color.with_alpha(alpha_mul)).finish();
            }
        });
    }

    fn paint_unit<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, rect: Rect, width: f32, style: TypeStyle, color: Color, align: TextAlign) {
        if self.on_screen {
            let side = width.min(rect.height);
            let x = if align == TextAlign::Center { rect.x + (rect.width - side) * 0.5 } else { rect.x };
            ctx.declare(Rect::new(x, rect.y + (rect.height - side) * 0.5, side, side)).icon(super::number_row::ON_SCREEN_ICON, color, Some(side)).finish();
        } else {
            ctx.declare(rect).text(self.unit, style, color, align).max_lines(Some(1)).finish();
        }
    }

    fn paint_cap<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        cap: Rect,
        disabled: bool,
    ) {
        let (m, c) = (&theme.metrics, &theme.palette);
        let cap_fill = if disabled {
            Color::TRANSPARENT
        } else {
            theme.state_tint(Color::TRANSPARENT, self.cap_state, 0.08, 0.16)
        };
        if cap_fill.0[3] > 0.0 {
            ctx.declare(cap)
                .radii(Radii::uniform(m.radius.control))
                .fill(cap_fill)
                .finish();
        }
        if !self.geom.show_value { return; }
        let readout_metrics = toolbar_slider_readout_metrics(self.tile_style, if self.geom.vertical { Axis::Vertical } else { Axis::Horizontal });
        let alpha = if disabled { m.form.disabled_opacity } else { 1.0 };
        let val_color = c.text.with_alpha(alpha);
        let unit_color = c.text.with_alpha(UNIT_ALPHA * alpha);
        let inset = readout_metrics.inset.min(cap.width * 0.2);
        let avail_w = (cap.width - inset * 2.0).max(8.0);
        let show_title = matches!(self.tile_style, TileStyle::MediumLabeled | TileStyle::Labeled)
            && !self.title.is_empty();

        let base_body = m.typography.body;
        let mut content_y = cap.y;
        let mut content_h = cap.height;
        if show_title {
            let title_style = TypeStyle {
                size: (base_body.size * TITLE_FONT_RATIO).max(MIN_READOUT_FONT_PX),
                line_height: (base_body.line_height * TITLE_FONT_RATIO).max(MIN_READOUT_FONT_PX + 2.0),
                weight: base_body.weight,
            };
            let title_r = Rect::new(cap.x + inset, cap.y + readout_metrics.gap, avail_w, title_style.line_height);
            ctx.declare(title_r)
                .text(self.title, title_style, unit_color, TextAlign::Center)
                .max_lines(Some(1))
                .finish();
            let used = title_style.line_height + readout_metrics.gap;
            content_y += used;
            content_h = (content_h - used).max(base_body.line_height);
        }

        let tabular_width = |text: &str, style: TypeStyle| ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(
            text, ctk_scene::TextStyle::from(style).with_tabular_nums(true))).width.ceil();
        let has_unit = !self.unit.is_empty();
        let stacked = has_unit && readout_metrics.units_below;
        let gap = if has_unit { readout_metrics.gap } else { 0. };
        let unit_width = ctx.measure_text(self.unit, base_body, None).width.ceil();
        let readout_width = |value: &str| {
            let value_width = tabular_width(value, base_body);
            if stacked { value_width.max(unit_width) } else { value_width + unit_width }.max(1.)
        };
        let (height, fixed_x, fixed_y) = if stacked { (2. * base_body.line_height, 0., gap) } else { (base_body.line_height, gap, 0.) };
        let text_x = cap.x + readout_metrics.gap;
        let text_w = (cap.width - 2. * readout_metrics.gap).max(8.);
        let fit = ((avail_w - fixed_x) / readout_width(REFERENCE_READOUT))
            .min((text_w - fixed_x) / readout_width(self.value_text))
            .min((content_h - 2. * inset - fixed_y) / height.max(1.)).clamp(0.01, 1.);
        let val_style = TypeStyle { size: base_body.size * fit, line_height: (base_body.line_height * fit).ceil(), ..base_body };
        if stacked {
            let total_h = 2. * val_style.line_height + gap;
            let top = content_y + ((content_h - total_h) / 2.).floor();
            let val_r = Rect::new(text_x, top, text_w, val_style.line_height);
            let unit_r = val_r.translate(0., val_style.line_height + gap);
            ctx.declare(val_r)
                .text(self.value_text, val_style, val_color, TextAlign::Center)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            self.paint_unit(ctx, unit_r, unit_width * fit, val_style, unit_color, TextAlign::Center);
        } else if !self.unit.is_empty() {
            let val_w = tabular_width(self.value_text, val_style);
            let unit_w = ctx.measure_text(self.unit, val_style, None).width;
            let gap = readout_metrics.gap;
            let total_w = (val_w + gap + unit_w).min(text_w);
            let start_x = text_x + (text_w - total_w) * 0.5;
            let vy = content_y + (content_h - val_style.line_height) * 0.5;
            ctx.declare(Rect::new(start_x, vy, val_w.min(text_w), val_style.line_height))
                .text(self.value_text, val_style, val_color, TextAlign::Start)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            let ux = start_x + val_w + gap;
            if ux < text_x + text_w {
                self.paint_unit(ctx, Rect::new(ux, vy, (text_x + text_w - ux).max(4.0), val_style.line_height), unit_w, val_style, unit_color, TextAlign::Start);
            }
        } else {
            let val_r = Rect::new(
                text_x,
                content_y + (content_h - val_style.line_height) * 0.5,
                text_w,
                val_style.line_height,
            );
            ctx.declare(val_r)
                .text(self.value_text, val_style, val_color, TextAlign::Center)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
        }
    }
}

pub const PHONE_SLIDER_TOUCH_HIT: f32 = layer_ui::PHONE_SLIDER_TOUCH_HIT;
pub const PHONE_SLIDER_SHEET_HIDE_PROGRESS: f32 = 0.05;

pub struct PhoneEdgeSliderSpec<'a> {
    pub rect: Rect,
    pub safe_rect: Rect,
    pub binding: ToolbarNumericBinding,
    pub fill: f32,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneEdgeSliderLayout {
    pub geometry: BrushSliderGeometry,
    pub drawn_thumb: Rect,
    pub touch_thumb_hit: Rect,
    pub track_peek_hit: Rect,
}

impl PhoneEdgeSliderLayout {
    pub fn compute(rect: Rect, safe_rect: Rect, fill: f32) -> Self {
        let geometry = BrushSliderGeometry::compute(
            rect,
            Axis::Vertical,
            TileStyle::Medium,
            ToolbarSliderStyle::default(),
            BrushSliderMount::Standalone,
        );
        let hit = PhoneLayout::edge_slider_hit_geometry(
            crate::rect_to_bounds(rect),
            crate::rect_to_bounds(safe_rect),
            fill,
        );
        Self {
            geometry,
            drawn_thumb: crate::bounds_to_rect(hit.drawn_thumb),
            touch_thumb_hit: crate::bounds_to_rect(hit.touch_thumb_hit),
            track_peek_hit: crate::bounds_to_rect(hit.track_hit),
        }
    }

    pub fn covering(&self, other: &Self) -> Self {
        let union_non_empty = |a: Rect, b: Rect| {
            if a.is_empty() { b } else if b.is_empty() { a } else { a.union(b) }
        };
        Self {
            geometry: self.geometry,
            drawn_thumb: union_non_empty(self.drawn_thumb, other.drawn_thumb),
            touch_thumb_hit: union_non_empty(self.touch_thumb_hit, other.touch_thumb_hit),
            track_peek_hit: union_non_empty(self.track_peek_hit, other.track_peek_hit),
        }
    }
}

pub struct PhoneEdgeSliderController<K = ToolbarContext> {
    slider: BrushSliderState<K>,
    reveals: [ctk::EdgeReveal; 2],
    keyboard_focus: [bool; 2],
    second_tap: Option<(usize, ctk::SecondTap, u64)>,
}

impl<K: Copy> Default for PhoneEdgeSliderController<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy> PhoneEdgeSliderController<K> {
    pub fn new() -> Self {
        Self {
            slider: BrushSliderState::new(),
            reveals: [ctk::EdgeReveal::new(false); 2],
            keyboard_focus: [false; 2],
            second_tap: None,
        }
    }

    pub fn slider(&self) -> &BrushSliderState<K> {
        &self.slider
    }

    pub fn slider_mut(&mut self) -> &mut BrushSliderState<K> {
        &mut self.slider
    }

    pub fn is_dragging(&self) -> bool {
        self.slider.is_dragging()
    }

    pub fn resolve(&self, event: &ctk::PointerEvent) -> Option<ctk::PressId> {
        self.slider.resolve(event)
    }

    pub fn target_for(&self, press: ctk::PressId) -> Option<(BrushSliderTile, K)> {
        self.slider.target_for(press)
    }

    pub fn held_presses(&self) -> impl Iterator<Item = ctk::PressId> + '_ {
        self.slider.contacts().map(|(press, ..)| press)
    }

    pub fn reveal_settle(&self, index: usize) -> ctk::DragSettle {
        self.reveals
            .get(index)
            .map_or_else(|| ctk::DragSettle::at(0.0), ctk::EdgeReveal::settle)
    }

    pub fn is_settling(&self, now_ns: u64) -> bool {
        self.reveals.iter().any(|r| r.settling(now_ns))
    }

    pub fn opacity(sliders_visible: bool, sheet_progress: f32) -> f32 {
        if sliders_visible {
            (1.0 - sheet_progress).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn is_open(&self, index: usize) -> bool {
        index < 2
            && (self.slider.preview_tile() == Some(index as u32)
                || self.is_contact_on(index)
                || self.keyboard_focus[index])
    }

    pub fn takes_open_presses(&self, index: usize) -> bool {
        self.is_open(index) || self.slider.is_dragging() && self.second_tap.is_some_and(|(tapped, ..)| tapped == index)
    }

    pub fn has_open_preview(&self) -> bool {
        self.slider.shows_preview() && !self.slider.is_dragging()
    }

    pub fn second_tap(&self) -> Option<(usize, ctk::SecondTap)> {
        self.second_tap.map(|(index, tap, _)| (index, tap))
    }

    pub fn wake_at_ns(&self) -> Option<u64> {
        self.second_tap.filter(|_| !self.slider.is_dragging()).map(|(_, _, until_ns)| until_ns)
    }

    fn is_contact_on(&self, index: usize) -> bool {
        self.slider.is_contact_on(index as u32)
    }

    fn set_reveal(&mut self, index: usize, open: bool, now_ns: u64, reduced: bool) {
        let Some(reveal) = self.reveals.get_mut(index) else { return };
        if reveal.is_open() != open {
            let spring = if open {
                CAPY_METRICS.phone_motion.edge_slider_in
            } else {
                CAPY_METRICS.phone_motion.edge_slider_out
            };
            reveal.set_open(open, spring, now_ns, reduced);
        }
    }

    fn sync_reveals(&mut self, now_ns: u64, reduced: bool) {
        for i in 0..2 {
            self.set_reveal(i, self.is_open(i), now_ns, reduced);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_event(
        &mut self,
        event: &ctk::PointerEvent,
        index: usize,
        rests_peeking: bool,
        spec: BrushSliderContactSpec<K>,
        bookmarks: &[f32],
        loc: &Localizer,
        reduced: bool,
    ) -> Option<(ctk::PressId, BrushSliderEvent)> {
        if self.slider.blocks_rail_entry(event, index as u32) {
            return None;
        }
        self.slider.contacts.retain_live(event);
        let press = event.press_or_alloc();
        let change = self.begin_press(
            press,
            index,
            rests_peeking,
            spec,
            event.display_density,
            event.policy,
            bookmarks,
            loc,
            event.now_ns,
            reduced,
        );
        Some((press, change))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_press(
        &mut self,
        press: ctk::PressId,
        index: usize,
        rests_peeking: bool,
        spec: BrushSliderContactSpec<K>,
        density: ctk::DisplayDensity,
        policy: ctk::GesturePolicy,
        bookmarks: &[f32],
        loc: &Localizer,
        now_ns: u64,
        reduced: bool,
    ) -> BrushSliderEvent {
        let hidden = rests_peeking && !self.is_open(index);
        self.second_tap = if self.slider.is_dragging() {
            None
        } else {
            self.second_tap.filter(|&(tapped, ..)| tapped == index)
        };
        let event = self.slider.begin_contact(press, spec, density, policy, hidden, bookmarks, loc);
        self.sync_reveals(now_ns, reduced);
        event
    }

    pub fn move_pointer(&mut self, press: ctk::PressId, pos: [f32; 2]) -> BrushSliderEvent {
        self.slider.move_pointer(press, pos)
    }

    pub fn release(
        &mut self,
        press: ctk::PressId,
        pos: [f32; 2],
        double_tap: bool,
        second_tap: Option<ctk::SecondTap>,
        now_ns: u64,
        reduced: bool,
    ) -> BrushSliderEvent {
        let index = self.slider.target_for(press).map(|(tile, _)| tile.id as usize);
        let overlapped = self.slider.was_overlapped(press);
        let event = self.slider.release(press, pos, double_tap);
        let closed = !overlapped && !self.slider.is_dragging() && event == BrushSliderEvent::None && !self.slider.shows_preview();
        self.second_tap = index
            .zip(second_tap)
            .filter(|_| closed)
            .map(|(index, tap)| (index, tap, now_ns.saturating_add(tap.within_ns)));
        self.sync_reveals(now_ns, reduced);
        event
    }

    pub fn cancel_press(&mut self, press: ctk::PressId, now_ns: u64, reduced: bool) -> BrushSliderEvent {
        let event = self.slider.cancel_press(press);
        self.second_tap = None;
        self.sync_reveals(now_ns, reduced);
        event
    }

    pub fn cancel(&mut self, now_ns: u64, reduced: bool) -> Vec<(ctk::PressId, BrushSliderTile, K, f32)> {
        let cancelled = self.slider.cancel();
        self.second_tap = None;
        self.sync_reveals(now_ns, reduced);
        cancelled
    }

    pub fn dismiss_preview(&mut self, now_ns: u64, reduced: bool) -> bool {
        if self.slider.is_dragging() {
            return false;
        }
        let held = self.second_tap.take().is_some();
        let hid = self.slider.dismiss_preview();
        self.sync_reveals(now_ns, reduced);
        held || hid
    }

    pub fn preview_swipe_pointer(&mut self, event: &ctk::PointerEvent, reduced: bool) -> ctk::SwipeStep {
        let step = self.slider.preview_swipe_pointer(event);
        if step != ctk::SwipeStep::Ignored { self.sync_reveals(event.now_ns, reduced); }
        step
    }

    pub fn set_keyboard_focus(&mut self, index: usize, focused: bool, now_ns: u64, reduced: bool) {
        if index >= 2 || self.keyboard_focus[index] == focused {
            return;
        }
        self.keyboard_focus[index] = focused;
        self.set_reveal(index, self.is_open(index), now_ns, reduced);
    }

    pub fn sync_keyboard_focus(&mut self, focused: [bool; 2], now_ns: u64, reduced: bool) {
        for (index, state) in focused.into_iter().enumerate() {
            self.set_keyboard_focus(index, state, now_ns, reduced);
        }
    }

    pub fn step(&mut self, now_ns: u64) -> bool {
        let mut changed = self.wake_at_ns().is_some_and(|until_ns| now_ns >= until_ns) && self.second_tap.take().is_some();
        for reveal in &mut self.reveals {
            changed |= reveal.finish(now_ns);
        }
        changed
    }

    pub fn sync(
        &mut self,
        sliders_visible: bool,
        sheet_progress: f32,
        now_ns: u64,
        reduced: bool,
    ) -> bool {
        let mut changed = self.step(now_ns);
        let available = sliders_visible && sheet_progress < PHONE_SLIDER_SHEET_HIDE_PROGRESS;
        if !available {
            changed |= self.second_tap.take().is_some();
            changed |= self.slider.dismiss_preview();
        }
        for i in 0..2 {
            let want_open = available && self.is_open(i);
            if want_open != self.reveals[i].is_open() {
                self.set_reveal(i, want_open, now_ns, reduced);
                changed = true;
            }
            changed |= self.reveals[i].finish(now_ns);
        }
        changed
    }

    pub fn reveal_progress(&self, index: usize, now_ns: u64) -> f32 {
        self.reveals
            .get(index)
            .map_or(0.0, |reveal| reveal.sample(now_ns).clamp(0.0, 1.0))
    }

    pub fn rect_for_reveal(
        edge: Edge,
        rest_rect: Rect,
        active_rect: Rect,
        reveal: f32,
        sheet_progress: f32,
    ) -> Rect {
        if rest_rect.is_empty() {
            return Rect::ZERO;
        }
        let t = reveal.clamp(0.0, 1.0);
        let slide_x = (active_rect.x - rest_rect.x) * t;
        let slide_y = (active_rect.y - rest_rect.y) * t;
        let sp = sheet_progress.clamp(0.0, 1.0);
        let off = (rest_rect.width + PhoneLayout::SLIDER_EDGE_GAP + PhoneLayout::SLIDER_SLIDE_IN) * sp;
        let off_dx = match edge {
            Edge::Left => -off,
            Edge::Right => off,
            _ => 0.0,
        };
        rest_rect.translate(slide_x + off_dx, slide_y)
    }

    pub fn rect(
        &self,
        index: usize,
        edge: Edge,
        rest_rect: Rect,
        active_rect: Rect,
        sheet_progress: f32,
        now_ns: u64,
    ) -> Rect {
        Self::rect_for_reveal(
            edge,
            rest_rect,
            active_rect,
            self.reveal_progress(index, now_ns),
            sheet_progress,
        )
    }

    pub fn rects(
        &self,
        layout: &PhoneLayout,
        sheet_progress: f32,
        now_ns: u64,
    ) -> [Rect; 2] {
        std::array::from_fn(|index| {
            self.rect(
                index,
                layout.slider_edge,
                crate::bounds_to_rect(layout.slider_rect(index)),
                crate::bounds_to_rect(layout.slider_active_rect(index)),
                sheet_progress,
                now_ns,
            )
        })
    }

    pub fn shows_preview(
        &self,
        index: usize,
        sliders_visible: bool,
        sheet_progress: f32,
        now_ns: u64,
    ) -> bool {
        if !sliders_visible || sheet_progress >= PHONE_SLIDER_SHEET_HIDE_PROGRESS || index >= 2 {
            return false;
        }
        self.slider.painted_preview(now_ns) == Some(index as u32)
    }
}

fn paint_slider_bookmarks<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    geom: BrushSliderGeometry,
    bookmarks: &[SliderBookmark],
    alpha_mul: f32,
) {
    let tr = geom.travel_rect;
    let [mark_across, mark_along] = TOOLBAR_SLIDER_PAINT.mark.map(|v| v * geom.scale);
    for mark in bookmarks {
        let offset = if mark.selected {
            geom.thumb_offset(mark.fill as f32)
        } else {
            ctk::slider_thumb_offset(tr, geom.vertical, mark.fill as f32)
        };
        let tick = if geom.vertical {
            let cx = tr.x + tr.width * 0.5;
            let cy = tr.max_y() + offset[1];
            Rect::new(cx - mark_across * 0.5, cy - mark_along * 0.5, mark_across, mark_along)
        } else {
            let cx = tr.x + offset[0];
            let cy = tr.y + tr.height * 0.5;
            Rect::new(cx - mark_along * 0.5, cy - mark_across * 0.5, mark_along, mark_across)
        };
        let base = if mark.selected { theme.palette.panel_opaque } else { theme.palette.text };
        ctx.declare(tick)
            .radii(Radii::uniform(mark_along * 0.5))
            .fill(base.with_alpha(alpha_mul))
            .finish();
    }
}

fn paint_solid_slider_thumb<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    base_thumb: Rect,
    thumb_transform: TransformId,
    state: Interaction,
    alpha_mul: f32,
    focus_ring: Option<FocusRing>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let thumb_fill = if disabled {
        c.thumb.with_alpha(m.form.disabled_opacity)
    } else {
        theme.state_tint(c.thumb, state, 0.0, 0.16)
    };
    let thumb_border = Border::new(
        c.text.with_alpha(THUMB_BORDER_ALPHA * alpha_mul),
        m.border.standard,
    );
    ctx.with_transform(thumb_transform, |ctx| {
        ctx.declare(base_thumb)
            .superellipse()
            .fill(thumb_fill)
            .border(thumb_border)
            .focus_ring(focus_ring)
            .finish();
    });
}

pub fn paint_phone_edge_slider_layout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    layout: PhoneEdgeSliderLayout,
    binding: ToolbarNumericBinding,
    bookmarks: &[SliderBookmark],
    thumb_transform: TransformId,
    state: Interaction,
) {
    let geom = layout.geometry;
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let alpha_mul = if disabled { m.form.disabled_opacity } else { 1.0 };
    let scale = geom.scale;
    let paint = TOOLBAR_SLIDER_PAINT;
    let tr = geom.travel_rect;
    let [tip, bend] = paint.tip.map(|v| v * scale);
    let travel = geom.travel_length();
    let track_length = geom.track_rect.height;
    let base_thumb = geom.thumb_rect_at(0.0);
    let focus_ring = state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
        color: if theme.high_contrast { c.text } else { c.accent },
        width: m.border.thumb,
        offset: 2.0,
    });

    if theme.uses_glass() {
        if track_length >= 16.0 * scale && travel > tip {
            ctx.glass_rail(GlassRailSpec {
                rect: geom.track_rect,
                center_x: tr.x + tr.width * 0.5,
                travel_y: [tr.y, tr.max_y()],
                thumb_half_extents: BRUSH_THUMB_SHAPE.half_extents(),
                scale,
                tapered: binding == ToolbarNumericBinding::BrushSize,
                thumb_transform,
            });
        }
        paint_slider_bookmarks(ctx, theme, geom, bookmarks, alpha_mul);
        if let Some(ring) = focus_ring {
            ctx.with_transform(thumb_transform, |ctx| {
                ctx.declare(base_thumb)
                    .superellipse()
                    .focus_ring(Some(ring))
                    .finish();
            });
        }
        return;
    }

    if track_length >= 16.0 * scale && travel > tip {
        let narrow = match binding {
            ToolbarNumericBinding::BrushSize => paint.narrow,
            ToolbarNumericBinding::BrushStrength => paint.wide,
        };
        let cx = tr.x + tr.width * 0.5;
        let (start, shoulder) = ([cx, tr.max_y()], [cx, tr.y + tip]);
        let border_w = m.border.standard;
        let hc_border = theme.high_contrast_border();
        let border_color = if hc_border.width > 0.0 {
            hc_border.color.with_alpha(hc_border.color.0[3] * alpha_mul).0
        } else {
            c.text.with_alpha(THUMB_BORDER_ALPHA * alpha_mul).0
        };
        let fill_color = c.panel_opaque.with_alpha(alpha_mul).0;
        ctx.polyline([
            PolylineVertex::new(start, 2.0 * (narrow * scale + border_w), border_color).with_cubic_cap(tip + border_w),
            PolylineVertex::new(shoulder, 2.0 * (paint.wide * scale + border_w), border_color).with_cubic_cap(tip + bend + border_w),
        ], false);
        ctx.polyline([
            PolylineVertex::new(start, 2.0 * narrow * scale, fill_color).with_cubic_cap(tip),
            PolylineVertex::new(shoulder, 2.0 * paint.wide * scale, fill_color).with_cubic_cap(tip + bend),
        ], false);
    }
    paint_slider_bookmarks(ctx, theme, geom, bookmarks, alpha_mul);
    paint_solid_slider_thumb(ctx, theme, base_thumb, thumb_transform, state, alpha_mul, focus_ring);
}

pub fn paint_phone_edge_slider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &PhoneEdgeSliderSpec<'_>,
) -> PhoneEdgeSliderLayout {
    let layout = PhoneEdgeSliderLayout::compute(
        spec.rect,
        spec.safe_rect,
        spec.fill,
    );
    paint_phone_edge_slider_layout(
        ctx,
        theme,
        layout,
        spec.binding,
        spec.bookmarks,
        spec.thumb_transform,
        spec.state,
    );
    layout
}

pub struct BrushSliderPreviewSpec<'a> {
    pub control: ToolbarControl,
    pub tile_style: TileStyle,
    pub axis: Axis,
    pub value: f32,
    pub handle_rect: Rect,
    pub strip_rect: Rect,
    pub viewport: Rect,
    pub free_rect: Option<Rect>,
    pub stamp_texture: Option<(u64, u32, u32, f32, bool)>,
    pub view_scale: f32,
    pub show_bookmark: bool,
    pub bookmarked: bool,
    pub bookmark_state: Interaction,
    pub on_screen: bool,
    pub localizer: &'a Localizer,
}

pub struct BrushSliderPreviewMountSpec<'a> {
    pub preview: BrushSliderPreviewSpec<'a>,
    pub generation: u64,
    pub steer: ctk_scene::SteerKey,
    pub swipe: &'a PreviewSwipe,
    pub body_filter: ctk_scene::HitPointerFilter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderPreviewLayout {
    pub side: Edge,
    pub outline: ctk_scene::PopupOutline,
    pub bookmark: Option<PaintedButton>,
}

fn superellipse_preview_insets(
    card_w: f32,
    card_h: f32,
    tile: f32,
    radius: f32,
    spaced_slack: f32,
    total_slack: f32,
    curve: CornerCurve,
) -> (f32, f32, f32) {
    let k = 0.5 * curve.safe_interior_inset();
    let delta = (k * (card_w.min(card_h) - tile).max(0.0)).ceil();
    let (dx_cap, dx_bm) = if spaced_slack >= 2.0 * delta {
        (delta, delta)
    } else {
        let cap = delta.min((total_slack * 0.5).floor().max(0.0));
        let bm = delta.min((total_slack - cap).floor().max(0.0));
        (cap, bm)
    };
    let (a, b) = ((card_w * 0.5).max(1e-4), (card_h * 0.5).max(1e-4));
    let mut dy = delta;
    for i in 0..=32 {
        let th = (i as f32 / 32.0) * std::f32::consts::FRAC_PI_2;
        let [px, py] = curve.point_on_quadrant(th);
        let rx = radius * px;
        let ry = radius * py;
        let qx = (a - dx_bm - radius + rx).max(0.0);
        if qx >= a {
            dy = dy.max((b - radius).ceil());
            continue;
        }
        let qy_max = b * (1.0 - curve.inset_at(qx / a));
        dy = dy.max((b - qy_max - radius + ry).ceil());
    }
    (dx_cap, dx_bm, dy)
}

fn superellipse_fit_square(card_w: f32, card_h: f32, center_y: f32, max_d: f32, curve: CornerCurve) -> f32 {
    let (a, b) = ((card_w * 0.5).max(1e-4), (card_h * 0.5).max(1e-4));
    let cy_off = (center_y - b).abs();
    let inside = |d: f32| {
        let half = d * 0.5;
        curve.contains_unit(half / a, (cy_off + half) / b)
    };
    if inside(max_d) {
        return max_d;
    }
    let (mut lo, mut hi) = (1.0_f32.min(max_d), max_d);
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        if inside(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo.floor().max(1.0)
}

pub fn paint_brush_slider_preview<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &BrushSliderPreviewSpec<'_>,
    shift: [f32; 2],
) -> Option<BrushSliderPreviewLayout> {
    let slider_len = if spec.axis == Axis::Vertical {
        spec.strip_rect.height
    } else {
        spec.strip_rect.width
    };
    let title = spec.localizer.text(spec.control.slider()?.caption(spec.on_screen));
    let preview = slider_preview_layout(
        spec.control,
        spec.tile_style,
        spec.value,
        slider_len,
        spec.stamp_texture.map_or(1.0, |(_, _, _, extent, _)| extent),
        spec.view_scale,
        &title,
    )
    .ok()?;
    let (m, c) = (&theme.metrics, &theme.palette);
    let body_style = ctk_scene::TextStyle::from(m.typography.body).with_tabular_nums(true);
    let measure_caption = |text: &str| {
        ctx.measure_styled_text(
            ctk_scene::TextMeasureRequest::new(text, body_style).with_max_lines(Some(1)),
        )
        .width
        .ceil()
    };
    let mut caption_w = measure_caption(&preview.text);
    if let Some(binding) = spec.control.slider() {
        let widest = format!("{title}: {}", binding.numeric().compact_text(binding.numeric().max));
        caption_w = caption_w.max(measure_caption(&widest));
    }
    let extra_w = (caption_w + m.spacing.xs - preview.caption.width).max(0.0).ceil();
    let card_w = preview.side + extra_w;
    let card_h = preview.side;
    let spaced_slack = (card_w - (preview.caption.x + caption_w + m.spacing.xs + preview.bookmark.width)).max(0.0);
    let total_slack = (card_w - (preview.caption.x + caption_w + preview.bookmark.width)).max(0.0);
    let (dx_cap, dx_bm, dy) = superellipse_preview_insets(
        card_w,
        card_h,
        preview.bookmark.width,
        preview.radius,
        spaced_slack,
        total_slack,
        ctx.corner_curve(),
    );
    let fitted = spec.control.slider().is_some_and(|b| b != ToolbarNumericBinding::BrushSize);

    let place_bounds = spec.free_rect.filter(|r| !r.is_empty()).map(|r| r.expand(8.0)).unwrap_or(spec.viewport);
    let (direction, popup_bounds) = toolbar_slider_preview_placement(
        rect_to_bounds(spec.handle_rect),
        rect_to_bounds(spec.strip_rect),
        rect_to_bounds(place_bounds),
        spec.axis,
        preview.side,
    );
    let mut x = popup_bounds.x;
    if extra_w > 0.0 {
        match direction {
            Edge::Left => x -= extra_w,
            Edge::Top | Edge::Bottom => x -= extra_w * 0.5,
            Edge::Right => {}
        }
    }
    let (x_min, x_max, y_min, y_max) = if let Some(free) = spec.free_rect.filter(|r| !r.is_empty()) {
        (
            free.x,
            (free.max_x() - card_w).max(free.x),
            free.y,
            (free.max_y() - card_h).max(free.y),
        )
    } else {
        (
            spec.viewport.x + 8.0,
            (spec.viewport.max_x() - card_w - 8.0).max(spec.viewport.x + 8.0),
            spec.viewport.y + 8.0,
            (spec.viewport.max_y() - card_h - 8.0).max(spec.viewport.y + 8.0),
        )
    };
    let card = Rect::new(x.clamp(x_min, x_max), popup_bounds.y.clamp(y_min, y_max), card_w, card_h).translate(shift[0], shift[1]);
    let card_shape = ShapeKind::Superellipse;
    crate::components::surface::header_pill_shaped(
        ctx,
        theme,
        crate::theme::CapySurface::HeaderWorkspaces,
        card,
        Radii::ZERO,
        card_shape,
    );
    ctx.record_damage(card);

    let bm = Rect::new(
        card.max_x() - preview.bookmark.width - dx_bm,
        card.y + dy + preview.bookmark.y,
        preview.bookmark.width,
        preview.bookmark.height,
    );
    let cap_x = card.x + preview.caption.x + dx_cap;
    let cap_w = (bm.x - cap_x - m.spacing.xs).max(caption_w).min((bm.x - cap_x).max(0.0));
    let cap = Rect::new(
        cap_x,
        card.y + dy + preview.caption.y,
        cap_w,
        preview.caption.height,
    );
    let lh = m.typography.body.line_height;
    let cap_text = Rect::new(cap.x, cap.y + (cap.height - lh) * 0.5, cap.width, lh);
    let stamp = if fitted {
        let body_top = card.y + dy + preview.bookmark.height;
        let body_h = (card.max_y() - 8.0 - body_top).max(1.0);
        let max_d = preview.stamp.width.min((body_h - 8.0).max(1.0));
        let center_y = (cap_text.max_y() + card.max_y()) * 0.5;
        let d = superellipse_fit_square(card_w, card_h, center_y - card.y, max_d, ctx.corner_curve());
        Rect::new(card.x + (card_w - d) * 0.5, center_y - d * 0.5, d, d)
    } else {
        bounds_to_rect(preview.stamp).translate(card.x + extra_w * 0.5, card.y)
    };
    ctx.with_shaped_clip(card, Radii::ZERO, card_shape, |ctx| match spec.stamp_texture {
        Some((tex, _, _, _, untinted)) => {
            let tint = if untinted { Color::WHITE } else { c.text };
            ctx.declare(stamp).image(tex, [0.0, 0.0, 1.0, 1.0], tint.with_alpha(preview.opacity)).finish();
        }
        None => {
            let (sample, fill, rim) = if fitted {
                let a = spec.value.clamp(0.0, 1.0);
                (stamp.scale_about_center(STRENGTH_SAMPLE_SHARE), a, (1.0 - a * 4.0).clamp(0.0, 1.0) * 0.45)
            } else { (stamp, 0.20, 0.75) };
            ctx.declare(sample).circle().fill(c.text.with_alpha(fill))
                .border(Border::new(c.text.with_alpha(rim), if rim > 0.0 { 1.0 } else { 0.0 })).finish();
        }
    });

    if preview.header_fade > 0.0 {
        let fade_r = Rect::new(card.x, card.y, card.width, (dy + preview.header_fade).min(card.height));
        let fade_base = ctk::SurfaceCatalog::surface_style(
            theme,
            crate::theme::CapySurface::HeaderWorkspaces,
            ctx.tone,
        )
        .tint;
        ctx.with_shaped_clip(card, Radii::ZERO, card_shape, |ctx| {
            ctx.declare(fade_r)
                .fill_style(FillStyle::linear(
                    [0.0, 0.0],
                    [0.0, 1.0],
                    GradientStops::two(
                        fade_base.with_alpha(preview.header_fade_opacity).0,
                        Color::TRANSPARENT.0,
                    ),
                ))
                .finish();
        });
    }

    ctx.declare(cap_text)
        .text(preview.text.as_str(), m.typography.body, c.text, TextAlign::Start)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();

    let bookmark = spec.show_bookmark.then(|| {
        let bm_icon = if spec.bookmarked { "layer-minus-symbolic" } else { "layer-plus-symbolic" };
        ctx.press_surface("slider-bookmark", bm, spec.bookmark_state, theme.press(), |ctx, state| {
            Button::new(CapyButton::Glyph, bm)
                .icon(bm_icon)
                .icon_size(preview.icon)
                .radius(preview.radius)
                .state(state)
                .paint_declared(ctx, theme)
        })
    });

    Some(BrushSliderPreviewLayout {
        side: direction,
        outline: ctk_scene::PopupOutline { rect: card, radius: preview.radius, shape: card_shape, pointer: None },
        bookmark,
    })
}

pub fn brush_slider_preview_entry(
    generation: u64,
    steer: ctk_scene::SteerKey,
    parent: Option<ctk_scene::SurfaceId>,
) -> ctk_scene::SurfaceEntry {
    let mut entry = ctk_scene::SurfaceEntry::new(
        ctk_scene::SurfaceId::popover(generation),
        ctk_scene::SurfacePreset::POPUP_PREVIEW,
    )
    .with_steered_by(ctk_scene::SteerKeys::one(steer));
    entry.parent = parent;
    entry
}

pub fn mount_brush_slider_preview<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &BrushSliderPreviewMountSpec<'_>,
    card_hit: T,
    bind_bookmark: impl FnOnce(&mut PaintCtx<'_, T, O>, PaintedButton, &str),
) -> Option<BrushSliderPreviewLayout> {
    let scope = ctx.begin_overlay();
    let entry = brush_slider_preview_entry(spec.generation, spec.steer, None);
    let leaving = spec.swipe.leaving(ctx.now_ns()).is_some();
    let (shift, opacity) = spec.swipe.present(ctx, spec.generation);
    let layout = ctx.with_opacity(opacity, |ctx| paint_brush_slider_preview(ctx, theme, &spec.preview, shift)).inspect(|pl| {
        spec.swipe.painted_side.set(Some(pl.side));
        ctx.record_damage(spec.preview.strip_rect);
        ctx.record_damage(pl.outline.bounds());
        if leaving { return; }
        ctx.in_popup(entry, |ctx| {
            ctx.shaped_hit_filtered(
                pl.outline.rect,
                pl.outline.shape,
                pl.outline.radii(),
                ctk_scene::CursorIcon::Default,
                spec.body_filter,
                card_hit,
            );
            if let Some(bookmark) = pl.bookmark {
                let label = spec.preview.localizer.text(if spec.preview.bookmarked {
                    layer_ui::MessageId::WORKSPACE_TOOLBAR_REMOVE_BOOKMARK
                } else {
                    layer_ui::MessageId::WORKSPACE_TOOLBAR_BOOKMARK_VALUE
                });
                bind_bookmark(ctx, bookmark, label.as_ref());
            }
        });
    });
    ctx.end_overlay(scope);
    layout
}

pub fn bookmark_values_for(
    settings: &Settings,
    preset: u32,
    binding: ToolbarNumericBinding,
) -> Vec<f32> {
    let key = preset.to_string();
    settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.values(&binding).to_vec())
}

pub fn slider_bookmarks_for(
    settings: &Settings,
    preset: u32,
    binding: ToolbarNumericBinding,
    current: f32,
) -> Vec<SliderBookmark> {
    let key = preset.to_string();
    settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.view(&binding, Some(current)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::capture;
    use ctk_scene::{DrawCmd, ShapeKind};
    use layer_ui::UiLanguage;

    #[test]
    fn only_standalone_brush_sliders_fit_the_cross_axis() {
        let rect = Rect::new(0., 0., 72., 200.);
        let geometry = |mount| BrushSliderGeometry::compute(rect, Axis::Vertical, TileStyle::Small,
            ToolbarSliderStyle::default(), mount);
        let native = TOOLBAR_SLIDER_PAINT.thumb;
        assert_eq!(geometry(BrushSliderMount::Tile).thumb_size(), [native[1], native[0]]);
        assert_eq!(geometry(BrushSliderMount::Tile).cap_rect.height, 8.);
        assert!(geometry(BrushSliderMount::Standalone).cap_rect.is_empty());
        let scale = toolbar_slider_scale(rect.width);
        assert_eq!(geometry(BrushSliderMount::Standalone).thumb_size(), [native[1] * scale, native[0] * scale]);
    }

    #[test]
    fn brush_slider_slop_off_axis_lockstep_and_bookmark_tap_snap() {
        let rect = Rect::new(8.0, 100.0, 36.0, 220.0);
        let geom = BrushSliderGeometry::compute(
            rect,
            Axis::Vertical,
            TileStyle::Small,
            ToolbarSliderStyle { show_value: true, expand: false },
            BrushSliderMount::Tile,
        );
        let loc = Localizer::shared(UiLanguage::English);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let density = ctk::DisplayDensity::default();
        let policy = ctk::GesturePolicy::logical(1.0);
        let mut state = BrushSliderState::new();
        let center = [26.0, geom.travel_rect.y + geom.travel_rect.height * 0.5];
        let p1 = ctk::PressId::alloc(mouse);
        let down = state.begin_contact(
            p1,
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 1, binding: ToolbarNumericBinding::BrushSize },
                numeric: ToolbarNumericBinding::BrushSize.numeric(),
                target: (),
                pos: center,
                value: 18.0,
                fill: 0.35,
                geometry: geom,
            },
            density,
            policy,
            false,
            &[],
            &loc,
        );
        assert!(matches!(down, BrushSliderEvent::Updated { value, commit: false, .. } if (value - 84.0).abs() < 1e-2));
        assert_eq!(state.move_pointer(p1, [26.0, center[1] - 2.0]), BrushSliderEvent::None);
        let on_strip = state.move_pointer(p1, [26.0, center[1] - 30.0]);
        let BrushSliderEvent::Updated { value: on_val, fill: on_fill, commit: false, .. } = on_strip else {
            panic!("expected on-strip drag update: {on_strip:?}");
        };
        let away = state.move_pointer(p1, [226.0, center[1] - 30.0]);
        assert_eq!(away, BrushSliderEvent::Updated { value: on_val, fill: on_fill, commit: false, dragged: true });
        let top = geom.travel_rect.y;
        assert_eq!(geom.position_for_point([26.0, top]), 1.0);
        assert_eq!(geom.position_for_point([226.0, top]), 1.0);
        assert_eq!(
            geom.position_for_point([26.0, center[1] - 30.0]),
            geom.position_for_point([226.0, center[1] - 30.0]),
        );

        let hgeom = BrushSliderGeometry::compute(
            Rect::new(100.0, 8.0, 220.0, 36.0),
            Axis::Horizontal,
            TileStyle::Small,
            ToolbarSliderStyle { show_value: true, expand: false },
            BrushSliderMount::Tile,
        );
        assert_eq!(
            hgeom.position_for_point([hgeom.travel_rect.x + 60.0, 26.0]),
            hgeom.position_for_point([hgeom.travel_rect.x + 60.0, 226.0]),
        );

        assert_eq!(state.cancel_press(p1), BrushSliderEvent::Cancelled { origin_value: 18.0 });
        let p2 = ctk::PressId::alloc(mouse);
        state.begin_contact(
            p2,
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 1, binding: ToolbarNumericBinding::BrushSize },
                numeric: ToolbarNumericBinding::BrushSize.numeric(),
                target: (),
                pos: center,
                value: 18.0,
                fill: 0.35,
                geometry: geom,
            },
            density,
            policy,
            false,
            &[],
            &loc,
        );
        assert!(matches!(state.release(p2, [26.0, center[1] - 30.0], false),
            BrushSliderEvent::Updated { value, commit: true, .. } if value > 32.0));
        assert!(!state.shows_preview(), "a final release past slop is a drag even if motion was coalesced");

        let mut tap_state = BrushSliderState::new();
        let mark_val = 40.0_f32;
        let mark_fill = ToolbarNumericBinding::BrushSize
            .numeric()
            .resolve(f64::from(mark_val), NumericOperation::Format)
            .unwrap()
            .fill as f32;
        let mark_y = geom.travel_rect.max_y() - geom.travel_rect.height * mark_fill;
        let p3 = ctk::PressId::alloc(mouse);
        let down_snap = tap_state.begin_contact(
            p3,
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 2, binding: ToolbarNumericBinding::BrushSize },
                numeric: ToolbarNumericBinding::BrushSize.numeric(),
                target: (),
                pos: [26.0, mark_y + 4.0],
                value: 10.0,
                fill: 0.1,
                geometry: geom,
            },
            density,
            policy,
            false,
            &[mark_val],
            &loc,
        );
        assert!(matches!(down_snap, BrushSliderEvent::Updated { value, commit: false, .. } if (value - mark_val).abs() < 1e-3));
        let snapped = tap_state.release(p3, [26.0, mark_y + 4.0], false);
        assert!(matches!(snapped, BrushSliderEvent::Updated { value, commit: true, .. } if (value - mark_val).abs() < 1e-3));
        assert!(!tap_state.shows_preview(), "a track tap moves the knob without the preview");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn sketch_brush_tracks_paint_only_between_the_native_cubic_tips() {
        let extent = [80, 660];
        let theme = CapyTheme::dark_default();
        let (_, mut commands) = capture(extent.map(|v| v as f32), |ctx| {
            for (binding, y) in [(ToolbarNumericBinding::BrushSize, 161.), (ToolbarNumericBinding::BrushStrength, 441.)] {
                let geom = BrushSliderGeometry::compute(Rect::new(6., y, 54., 222.), Axis::Vertical,
                    TileStyle::Small, ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile);
                BrushWedgeSlider { binding, geom, tile_style: TileStyle::Small, value_text: "", unit: "", on_screen: false, title: "",
                    bookmarks: &[], thumb_transform: TransformId::ROOT, state: Interaction::NONE, cap_state: Interaction::NONE,
                }.paint(ctx, &theme);
            }
        });
        commands.retain(|cmd| matches!(cmd, DrawCmd::Polyline { .. } | DrawCmd::FillQuad(_)));
        let rgba = crate::color_shaders::gpu_tests::render_draw_commands(extent, commands);
        let alpha = |x: usize, y: usize| rgba[(y * extent[0] as usize + x) * 4 + 3];
        for (y, end) in [(177, 369), (457, 649)] {
            assert_eq!(alpha(33, y - 1), 0, "paint above the wide tip at {y}");
            assert!(alpha(33, y) > 0 && alpha(25, y) == 0, "wide tip contour at {y}");
            assert!(alpha(25, y + 4) > 0, "wide shoulder at {y}");
            assert!(alpha(33, end - 1) > 0 && alpha(33, end + 1) == 0, "narrow tip at {end}");
        }
    }

    #[test]
    fn brush_wedge_and_opacity_gradient_paint_from_shared_constants() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(0.0, 0.0, 36.0, 220.0);
        let marks = [SliderBookmark { value: 24.0, fill: 0.5, selected: false }];

        let (geom, size_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize,
                geom: BrushSliderGeometry::compute(rect, Axis::Vertical, TileStyle::Small, ToolbarSliderStyle { show_value: true, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Small,
                value_text: "24",
                unit: "px", on_screen: false,
                title: "Size",
                bookmarks: &marks,
                thumb_transform: TransformId::ROOT,
                state: Interaction::default(),
                cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(size_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { .. })));
        let [tw, th] = geom.thumb_size();
        assert_eq!([tw, th], [BRUSH_THUMB_SHAPE.across, BRUSH_THUMB_SHAPE.along]);
        assert_eq!([tw, th], [TOOLBAR_SLIDER_PAINT.thumb[1], TOOLBAR_SLIDER_PAINT.thumb[0]]);
        assert!(size_cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, mode: GlassMode::CanvasBlur, .. }
            if [rect.width, rect.height] == [tw, th])));
        let rest_tint = size_cmds.iter().find_map(|c| match *c {
            DrawCmd::GlassPanel { rect, tint, .. } if [rect.width, rect.height] == [tw, th] => Some(tint),
            _ => None,
        }).expect("frosted thumb tint");
        let (_, hovered) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize, geom, tile_style: TileStyle::Small, value_text: "24", unit: "px", on_screen: false, title: "Size",
                bookmarks: &marks, thumb_transform: TransformId::ROOT, state: Interaction::HOVER, cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(hovered.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { rect, tint, .. } if [rect.width, rect.height] == [tw, th] && tint == rest_tint)),
            "brush track thumb keeps its fill under the pointer");

        let (_, op_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushStrength,
                geom: BrushSliderGeometry::compute(Rect::new(0.0, 0.0, 220.0, 36.0), Axis::Horizontal, TileStyle::Small, ToolbarSliderStyle { show_value: true, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Small,
                value_text: "80",
                unit: "%", on_screen: false,
                title: "Opacity",
                bookmarks: &marks,
                thumb_transform: TransformId::ROOT,
                state: Interaction::default(),
                cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(op_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { vertices, .. }
            if vertices[0].color[3] == OPACITY_LOW_ALPHA && vertices[1].color[3] == OPACITY_HIGH_ALPHA)));

        let loc = Localizer::shared(UiLanguage::English);
        let (preview_layout, preview_cmds) = capture([1200.0, 800.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Small,
                    axis: Axis::Vertical,
                    value: 32.0,
                    handle_rect: Rect::new(8.0, 200.0, 28.0, 12.0),
                    strip_rect: Rect::new(4.0, 100.0, 44.0, 300.0),
                    viewport: Rect::new(0.0, 0.0, 1200.0, 800.0),
                    free_rect: None,
                    stamp_texture: Some((777, 128, 128, 32.0, false)),
                    view_scale: 1.0,
                    show_bookmark: true,
                    bookmarked: true,
                    bookmark_state: Interaction::default(),
                    on_screen: false,
                    localizer: &loc,
                }, [0.0; 2],
            )
            .expect("preview layout")
        });
        assert!(preview_layout.outline.rect.x > 48.0);
        let bookmark = preview_layout.bookmark.expect("bookmark button");
        assert!(!bookmark.rect.is_empty());
        assert_eq!(bookmark.shape, ctk_scene::ShapeKind::Squircle);
        assert_eq!(bookmark.radii, preview_layout.outline.radii());
        assert!(preview_cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 777, .. })));
    }

    #[test]
    fn brush_tracks_paint_only_the_wedge_or_fade_and_the_thumb_in_light_dark_and_high_contrast() {
        let paint = TOOLBAR_SLIDER_PAINT;
        for (dark, high_contrast) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut theme = if dark { CapyTheme::dark_default() } else { CapyTheme::light_default() };
            theme.high_contrast = high_contrast;
            for (binding, rect, axis, show_value) in [
                (ToolbarNumericBinding::BrushSize, Rect::new(0., 0., 36., 220.), Axis::Vertical, true),
                (ToolbarNumericBinding::BrushSize, Rect::new(0., 0., 72., 220.), Axis::Vertical, false),
                (ToolbarNumericBinding::BrushStrength, Rect::new(0., 0., 220., 36.), Axis::Horizontal, false),
                (ToolbarNumericBinding::BrushStrength, Rect::new(0., 0., 220., 36.), Axis::Horizontal, true),
            ] {
                let geom = BrushSliderGeometry::compute(rect, axis, TileStyle::Small,
                    ToolbarSliderStyle { show_value, expand: false }, BrushSliderMount::Tile);
                let (_, mut cmds) = capture([400., 400.], |ctx| BrushWedgeSlider {
                    binding, geom, tile_style: TileStyle::Small, value_text: "24", unit: "px", on_screen: false, title: "",
                    bookmarks: &[], thumb_transform: TransformId::ROOT, state: Interaction::NONE, cap_state: Interaction::NONE,
                }.paint(ctx, &theme));
                cmds.retain(|c| !matches!(c, DrawCmd::TextRun(_)));
                let tr = geom.travel_rect;
                let (start, shoulder) = if geom.vertical {
                    ([tr.x + tr.width * 0.5, tr.max_y()], [tr.x + tr.width * 0.5, tr.y + paint.tip[0]])
                } else {
                    ([tr.x, tr.y + tr.height * 0.5], [tr.max_x() - paint.tip[0], tr.y + tr.height * 0.5])
                };
                let (narrow, alpha) = match binding {
                    ToolbarNumericBinding::BrushSize => (paint.narrow, [WEDGE_ALPHA; 2]),
                    ToolbarNumericBinding::BrushStrength => (paint.wide, [OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA]),
                };
                let expected_thumb = geom.thumb_rect_at(0.0);
                let ok = if !high_contrast && theme.palette.header_glass.is_some() {
                    matches!(cmds.as_slice(), [
                        DrawCmd::Polyline { vertices, .. },
                        DrawCmd::ShadowSdf { rect: shadow_rect, shape: ShapeKind::Superellipse, transform: TransformId::ROOT, clip: None, .. },
                        DrawCmd::GlassPanel { rect: thumb, shape: ShapeKind::Superellipse, mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, .. },
                        DrawCmd::QuadSdf { rect: rim, shape: ShapeKind::Superellipse, fill, border_width, transform: TransformId::ROOT, clip: None, .. },
                    ] if vertices.len() == 2
                        && [vertices[0].pos, vertices[1].pos] == [start, shoulder]
                        && [vertices[0].width, vertices[1].width] == [2. * narrow, 2. * paint.wide]
                        && [vertices[0].color[3], vertices[1].color[3]] == alpha
                        && *shadow_rect == expected_thumb
                        && *thumb == expected_thumb
                        && *rim == expected_thumb.inset(Edges::all(theme.metrics.border.standard))
                        && fill[3] == 0.0
                        && *border_width > 0.0)
                } else if !high_contrast {
                    matches!(cmds.as_slice(), [
                        DrawCmd::Polyline { vertices, .. },
                        DrawCmd::ShadowSdf { rect: shadow_rect, shape: ShapeKind::Superellipse, transform: TransformId::ROOT, clip: None, .. },
                        DrawCmd::QuadSdf { rect: thumb, shape: ShapeKind::Superellipse, transform: TransformId::ROOT, clip: None, .. },
                    ] if vertices.len() == 2
                        && [vertices[0].pos, vertices[1].pos] == [start, shoulder]
                        && [vertices[0].width, vertices[1].width] == [2. * narrow, 2. * paint.wide]
                        && [vertices[0].color[3], vertices[1].color[3]] == alpha
                        && *shadow_rect == expected_thumb
                        && *thumb == expected_thumb)
                } else {
                    matches!(cmds.as_slice(), [
                        DrawCmd::Polyline { vertices, .. },
                        DrawCmd::QuadSdf { rect: thumb, shape: ShapeKind::Superellipse, border_color, border_width, transform: TransformId::ROOT, clip: None, .. },
                    ] if vertices.len() == 2
                        && [vertices[0].pos, vertices[1].pos] == [start, shoulder]
                        && [vertices[0].width, vertices[1].width] == [2. * narrow, 2. * paint.wide]
                        && [vertices[0].color[3], vertices[1].color[3]] == alpha
                        && *thumb == expected_thumb
                        && *border_color == theme.palette.text.with_alpha(THUMB_BORDER_ALPHA).0
                        && *border_width > 0.0)
                };
                assert!(ok,
                    "{binding:?} show_value={show_value} dark={dark} high_contrast={high_contrast} paints a trough, fill or missing cue: {cmds:#?}");
            }
        }
    }

    #[test]
    fn brush_slider_readouts_keep_their_size_and_place_while_scrubbing() {
        let theme = CapyTheme::dark_default();
        for axis in [Axis::Vertical, Axis::Horizontal] {
            for tile_style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled] {
                let rect = if axis == Axis::Vertical { Rect::new(0., 0., tile_style.size()[0], 480.) } else { Rect::new(0., 0., 480., tile_style.size()[1]) };
                let geom = BrushSliderGeometry::compute(rect, axis, tile_style,
                    ToolbarSliderStyle { show_value: true, expand: false }, BrushSliderMount::Tile);
                let readout = |binding: ToolbarNumericBinding, value_text: &str, unit: &str| {
                    let context = format!("{axis:?} {tile_style:?} {value_text} {unit}");
                    let (body_width, cmds) = capture([500., 500.], |ctx| {
                        BrushWedgeSlider {
                            binding, geom, tile_style, value_text, unit, on_screen: false, title: "", bookmarks: &[],
                            thumb_transform: TransformId::ROOT, state: Interaction::NONE, cap_state: Interaction::NONE,
                        }.paint(ctx, &theme);
                        ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(value_text,
                            ctk_scene::TextStyle::from(theme.metrics.typography.body).with_tabular_nums(true))).width
                    });
                    let runs: Vec<_> = cmds.iter().filter_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run), _ => None }).collect();
                    let [value, unit] = runs[..] else { panic!("{context}: {runs:?}") };
                    let scale = value.font_size / theme.metrics.typography.body.size;
                    assert!(value.rect.x >= geom.cap_rect.x && unit.rect.max_x() <= geom.cap_rect.max_x(), "{context} leaves its tile: {runs:?}");
                    assert!(body_width * scale <= value.rect.width + 0.5, "{context} is cut off: {runs:?}");
                    [value.font_size, value.rect.y, unit.font_size, unit.rect.y]
                };
                let steady = readout(ToolbarNumericBinding::BrushSize, "22.6", "px");
                for (binding, unit, values) in [
                    (ToolbarNumericBinding::BrushSize, "px", &["0.5", "9", "21", "99", "100", "999", "1000", "2048", "9999"][..]),
                    (ToolbarNumericBinding::BrushStrength, "%", &["0", "9", "50", "99", "100"]),
                ] {
                    for value in values {
                        assert_eq!(readout(binding, value, unit), steady, "{axis:?} {tile_style:?} readout jumps at {value} {unit}");
                    }
                }
                readout(ToolbarNumericBinding::BrushSize, "10000", "px");
            }
        }
    }

    #[test]
    fn frosted_brush_knobs_reuse_canvas_blur_and_keep_opaque_tracks_and_other_sliders_unchanged() {
        use crate::components::controls::ToolNumberStyle;
        use crate::components::number_row::{NumberRow, NumberRowLayout, NumberRowMode};
        use layer_ui::{Platform, Settings, Theme, Transparency};
        let theme_for = |dark: bool, transparency: Transparency, high_contrast: bool| {
            let settings = Settings { transparency, ..Default::default() };
            CapyTheme::for_theme(&settings, if dark { Theme::Dark } else { Theme::Light }, Platform::Gtk)
                .with_high_contrast(high_contrast)
        };
        let paint_slider = |theme: &CapyTheme, binding: ToolbarNumericBinding, axis: Axis, state: Interaction, marks: &[SliderBookmark]| {
            let rect = if axis == Axis::Vertical { Rect::new(0., 0., 36., 220.) } else { Rect::new(0., 0., 220., 36.) };
            let geom = BrushSliderGeometry::compute(rect, axis, TileStyle::Small,
                ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile);
            let (_, cmds) = capture([300., 300.], |ctx| BrushWedgeSlider {
                binding, geom, tile_style: TileStyle::Small, value_text: "", unit: "", on_screen: false, title: "",
                bookmarks: marks, thumb_transform: TransformId::ROOT, state, cap_state: Interaction::NONE,
            }.paint(ctx, theme));
            (geom, cmds)
        };
        let marks = [SliderBookmark { value: 24.0, fill: 0.5, selected: false }];

        for dark in [false, true] {
            let opaque = theme_for(dark, Transparency::Off, false);
            let hc = theme_for(dark, Transparency::Medium, true);
            let mut alphas = Vec::new();
            for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
                let glass = theme_for(dark, transparency, false);
                for (binding, axis) in [
                    (ToolbarNumericBinding::BrushSize, Axis::Vertical),
                    (ToolbarNumericBinding::BrushStrength, Axis::Horizontal),
                ] {
                    let (geom, cmds) = paint_slider(&glass, binding, axis, Interaction::NONE, &marks);
                    let (_, opaque_cmds) = paint_slider(&opaque, binding, axis, Interaction::NONE, &marks);
                    assert_eq!(cmds[0], opaque_cmds[0], "wedge/fade polyline unchanged for {binding:?}");
                    assert_eq!(cmds[1], opaque_cmds[1], "bookmark tick unchanged for {binding:?}");

                    let thumb_rect = geom.thumb_rect_at(0.0);
                    let dark_idx = usize::from(dark);
                    let expected_edge = if dark {
                        Color::WHITE.with_alpha(FROSTED_KNOB.edge_alpha[dark_idx]).0
                    } else {
                        glass.palette.shadow.with_alpha(FROSTED_KNOB.edge_alpha[dark_idx]).0
                    };
                    let shadow_alpha = cmds.iter().find_map(|c| match *c {
                        DrawCmd::ShadowSdf { rect, shape: ShapeKind::Superellipse, color, offset, blur_radius, .. }
                            if rect == thumb_rect
                                && offset == [0.0, FROSTED_KNOB.shadow_offset_y]
                                && (blur_radius - FROSTED_KNOB.shadow_blur).abs() < 1e-4 => Some(color[3]),
                        _ => None,
                    }).expect("soft superellipse drop shadow on frosted knob");
                    assert!((shadow_alpha - FROSTED_KNOB.shadow_alpha[dark_idx]).abs() < 1e-4);
                    let (tint, outer_border) = cmds.iter().find_map(|c| match *c {
                        DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, mode: GlassMode::CanvasBlur, contrast: None, tint, border_color, border_width, .. }
                            if rect == thumb_rect && border_width > 0.0 => Some((tint, border_color)),
                        _ => None,
                    }).expect("frosted CanvasBlur superellipse GlassPanel thumb");
                    assert!(tint[3] > 0.35 && tint[3] < 0.75, "translucent frosted alpha: {tint:?}");
                    assert_eq!(outer_border, expected_edge, "soft theme-aware edge replaces harsh dark border");
                    assert_ne!(outer_border, glass.palette.text.with_alpha(outer_border[3]).0);
                    let rim = cmds.iter().find_map(|c| match *c {
                        DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, fill, border_color, border_width, .. }
                            if rect == thumb_rect.inset(Edges::all(glass.metrics.border.standard))
                                && fill[3] == 0.0
                                && border_width > 0.0 => Some(border_color),
                        _ => None,
                    }).expect("frosted inner light rim");
                    assert_eq!([rim[0], rim[1], rim[2]], [1.0, 1.0, 1.0]);
                    assert!(rim[3] >= 0.5, "light rim visible: {rim:?}");
                    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { mode: GlassMode::ElevatedBlur, .. })),
                        "knob never allocates an elevated blur layer");

                    if binding == ToolbarNumericBinding::BrushSize {
                        let [hx, hy] = BRUSH_THUMB_SHAPE.half_extents();
                        let centered = Rect::new(-hx, -hy, thumb_rect.width, thumb_rect.height);
                        let phone_inside = |x: f32, y: f32| {
                            let e4 = (x.abs() / hx).powf(BRUSH_THUMB_SHAPE.exponent)
                                + (y.abs() / hy).powf(BRUSH_THUMB_SHAPE.exponent);
                            e4 <= 1.0
                        };
                        for sample in [[12.0, 3.5], [13.0, 3.75], [12.0, 5.5], [13.0, 4.5], [0.0, 5.9], [13.9, 0.0], [0.0, 6.1], [14.1, 0.0]] {
                            assert_eq!(
                                ctk_scene::rect_contains_shape(centered, ShapeKind::Superellipse, Radii::ZERO, sample, layer_ui::CAPY_CORNER_CURVE),
                                phone_inside(sample[0], sample[1]),
                                "desktop knob outline matches phone superellipse at {sample:?}",
                            );
                        }
                        assert!(ctk_scene::rect_contains_shape(centered, ShapeKind::Superellipse, Radii::ZERO, [12.0, 3.5], layer_ui::CAPY_CORNER_CURVE));

                        alphas.push(tint[3]);
                        let (_, pressed) = paint_slider(&glass, binding, axis, Interaction::PRESSED, &marks);
                        let pressed_a = pressed.iter().find_map(|c| match *c {
                            DrawCmd::GlassPanel { rect, tint, .. } if rect == thumb_rect => Some(tint[3]),
                            _ => None,
                        }).expect("pressed frosted thumb");
                        assert!(pressed_a > tint[3], "pressing firms the frosted knob");
                    }
                }
            }
            assert!(alphas[0] > alphas[1] && alphas[1] > alphas[2], "frosted alpha tracks Low > Medium > High: {alphas:?}");

            let dark_idx = usize::from(dark);
            let expected_hairline = if dark {
                Color::WHITE.with_alpha(SOLID_KNOB.edge_alpha[dark_idx]).0
            } else {
                opaque.palette.shadow.with_alpha(SOLID_KNOB.edge_alpha[dark_idx]).0
            };
            let (opaque_geom, opaque_cmds) = paint_slider(&opaque, ToolbarNumericBinding::BrushSize, Axis::Vertical, Interaction::NONE, &marks);
            assert!(!opaque_cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })), "Off never paints GlassPanel");
            assert!(opaque_cmds.iter().any(|c| matches!(*c, DrawCmd::ShadowSdf { rect, shape: ShapeKind::Superellipse, color, offset, blur_radius, .. }
                if rect == opaque_geom.thumb_rect_at(0.0)
                    && (color[3] - SOLID_KNOB.shadow_alpha[dark_idx]).abs() < 1e-4
                    && offset == [0.0, SOLID_KNOB.shadow_offset_y]
                    && (blur_radius - SOLID_KNOB.shadow_blur).abs() < 1e-4)),
                "solid knob keeps a tight, faint shadow: {opaque_cmds:#?}");
            assert!(opaque_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, fill, border_color, border_width, .. }
                if rect == opaque_geom.thumb_rect_at(0.0)
                    && fill == opaque.palette.thumb.0
                    && border_color == expected_hairline
                    && border_width == opaque.metrics.border.standard * 0.5)),
                "solid knob draws a faint hairline edge: {opaque_cmds:#?}");

            let (hc_geom, hc_cmds) = paint_slider(&hc, ToolbarNumericBinding::BrushSize, Axis::Vertical, Interaction::NONE, &marks);
            assert!(!hc_cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. } | DrawCmd::ShadowSdf { .. })), "HighContrast never paints GlassPanel or ShadowSdf");
            assert!(hc_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, fill, border_color, .. }
                if rect == hc_geom.thumb_rect_at(0.0)
                    && fill == hc.palette.thumb.0
                    && border_color == hc.palette.text.with_alpha(THUMB_BORDER_ALPHA).0)));

            let phone_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
            let phone_layout = PhoneEdgeSliderLayout::compute(phone_rect, Rect::new(0.0, 0.0, 390.0, 844.0), 0.5);
            let (_, phone_off_cmds) = capture([390.0, 844.0], |ctx| {
                paint_phone_edge_slider_layout(ctx, &opaque, phone_layout, ToolbarNumericBinding::BrushSize, &[], TransformId::ROOT, Interaction::NONE);
            });
            assert!(!phone_off_cmds.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
            assert!(phone_off_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, fill, border_color, .. }
                if rect == phone_layout.geometry.thumb_rect_at(0.0)
                    && fill == opaque.palette.thumb.0
                    && border_color == opaque.palette.text.with_alpha(THUMB_BORDER_ALPHA).0)));

            let scaled_geom = BrushSliderGeometry::compute(
                Rect::new(0.0, 0.0, 48.0, 220.0),
                Axis::Vertical,
                TileStyle::Small,
                ToolbarSliderStyle { show_value: false, expand: false },
                BrushSliderMount::Standalone,
            );
            assert!((scaled_geom.scale - 48.0 / 36.0).abs() < 1e-4);
            let (_, scaled_cmds) = capture([300.0, 300.0], |ctx| BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize,
                geom: scaled_geom,
                tile_style: TileStyle::Small,
                value_text: "",
                unit: "", on_screen: false,
                title: "",
                bookmarks: &[],
                thumb_transform: TransformId::ROOT,
                state: Interaction::NONE,
                cap_state: Interaction::NONE,
            }.paint(ctx, &opaque));
            assert!(scaled_cmds.iter().any(|c| matches!(*c, DrawCmd::ShadowSdf { rect, shape: ShapeKind::Superellipse, offset, blur_radius, .. }
                if rect == scaled_geom.thumb_rect_at(0.0)
                    && offset == [0.0, SOLID_KNOB.shadow_offset_y * scaled_geom.scale]
                    && (blur_radius - SOLID_KNOB.shadow_blur * scaled_geom.scale).abs() < 1e-4)));
            assert!(scaled_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, .. }
                if rect == scaled_geom.thumb_rect_at(0.0))));

            let medium = theme_for(dark, Transparency::Medium, false);
            for class in [
                crate::CapySlider::Labeled,
                crate::CapySlider::Dialog,
                crate::CapySlider::Preference,
                crate::CapySlider::BrushSettings,
                crate::CapySlider::Compact,
                crate::CapySlider::AxisVertical,
                crate::CapySlider::AxisHorizontal,
            ] {
                let layout = NumberRowLayout::panel(Rect::new(0., 0., 200., 36.), &medium, layer_ui::NumericKind::Slider, 48.0);
                let track = layout.track_rect.expect("panel slider track");
                let track_radii = Radii::uniform(track.height * 0.5);
                let filled_rect = Rect::new(track.x - track.width, track.y, track.width, track.height);
                let mode = NumberRowMode::Slider { fill: 0.5, zero: None, thumb_transform: TransformId::ROOT };
                let (_, on_cmds) = capture([240., 60.], |ctx| {
                    NumberRow { layout, label: "Flow", readout: "50 %", slider: class, mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &medium);
                });
                let (_, off_cmds) = capture([240., 60.], |ctx| {
                    NumberRow { layout, label: "Flow", readout: "50 %", slider: class, mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &opaque);
                });
                for (theme_ref, cmds) in [(&medium, &on_cmds), (&opaque, &off_cmds)] {
                    let expected = ctk::SliderCatalog::slider_style(theme_ref, class, ctk::SurfaceTone::Opaque, Interaction::NONE);
                    assert!(expected.track_fill.0[3] > 0.05, "{class:?} track fill alpha");
                    assert!(expected.track_filled.0[3] > 0.25, "{class:?} filled track alpha");
                    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. } | DrawCmd::ShadowSdf { .. })), "{class:?} stays non-glass");
                    assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, radii, shape: ShapeKind::Squircle, fill, border_color, border_width, .. }
                        if rect == track
                            && radii == track_radii
                            && fill == expected.track_fill.0
                            && border_color == expected.track_border.color.0
                            && border_width == expected.track_border.width)),
                        "{class:?} dark={dark} must emit expected track QuadSdf");
                    assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, radii, shape: ShapeKind::Squircle, fill, .. }
                        if rect == filled_rect
                            && radii == track_radii
                            && fill == expected.track_filled.0)),
                        "{class:?} dark={dark} must emit expected filled QuadSdf");
                }
                if !matches!(class, crate::CapySlider::Preference) {
                    assert_eq!(on_cmds, off_cmds, "other slider {class:?} draws identically with transparency on/off");
                }
            }
            let num = layer_ui::NumericControl::percent();
            let bar_mode = NumberRowMode::Bar { fill: 0.5, zero: None, thumb: TransformId::ROOT, icon: None };
            let (bar_layout, bar_on) = capture([240., 60.], |ctx| {
                let layout = NumberRowLayout::for_control(ctx, &medium, ToolNumberStyle::Bar { icon: None }, Rect::new(0., 0., 160., 36.), &num, ("Pull", Some("50 %")), Interaction::NONE);
                NumberRow { layout, label: "Pull", readout: "50 %", slider: crate::CapySlider::Labeled, mode: bar_mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &medium)
            });
            let (_, bar_off) = capture([240., 60.], |ctx| {
                let layout = NumberRowLayout::for_control(ctx, &opaque, ToolNumberStyle::Bar { icon: None }, Rect::new(0., 0., 160., 36.), &num, ("Pull", Some("50 %")), Interaction::NONE);
                NumberRow { layout, label: "Pull", readout: "50 %", slider: crate::CapySlider::Labeled, mode: bar_mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &opaque);
            });
            let bar_track = bar_layout.track_rect.expect("bar track");
            let bar_radii = Radii::uniform(medium.metrics.radius.control.min(bar_track.height * 0.5));
            assert!(!bar_on.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. } | DrawCmd::ShadowSdf { .. })), "bar slider stays non-glass");
            assert!(bar_on.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, radii, shape: ShapeKind::Squircle, fill, .. }
                if rect == bar_track && radii == bar_radii && fill == medium.palette.text.with_alpha(0.08).0)));
            assert!(bar_on.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Squircle, fill, .. }
                if rect == bar_track.translate(-bar_track.width, 0.0) && fill == medium.palette.text.with_alpha(0.13).0)));
            assert_eq!(bar_on, bar_off, "bar slider draws identically with transparency on/off");
        }
    }

    #[test]
    fn relative_drag_moves_lockstep_with_finger_at_any_distance_and_supports_tap_peek() {
        let rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let geom = BrushSliderGeometry::compute(
            rect,
            Axis::Vertical,
            TileStyle::Medium,
            ToolbarSliderStyle::default(),
            BrushSliderMount::Standalone,
        );
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = numeric.resolve(f64::from(initial_value), NumericOperation::Format).unwrap().fill as f32;
        let tile = BrushSliderTile { id: 10, binding: ToolbarNumericBinding::BrushSize };
        let thumb = geom.thumb_rect_at(initial_fill);
        let origin = [28.0, thumb.y + thumb.height * 0.5];
        let loc = Localizer::shared(UiLanguage::English);
        let touch = ctk::PointerSource::Touch { id: 1 };
        let density = ctk::DisplayDensity::default();
        let policy = ctk::GesturePolicy::logical(1.0);

        let contact = || BrushSliderContactSpec {
            tile,
            numeric: numeric.clone(),
            target: (),
            pos: origin,
            value: initial_value,
            fill: initial_fill,
            geometry: geom,
        };
        let p1 = ctk::PressId::alloc(touch);
        let mut on_strip = BrushSliderState::new();
        assert_eq!(on_strip.begin_contact(p1, contact(), density, policy, false, &[], &loc), BrushSliderEvent::None);
        assert!(on_strip.is_relative());
        assert!(on_strip.shows_preview());
        assert_eq!(on_strip.move_pointer(p1, [28.0, origin[1] - 2.0]), BrushSliderEvent::None);

        let near = on_strip.move_pointer(p1, [28.0, origin[1] - 40.0]);
        let BrushSliderEvent::Updated { value: near_val, fill: near_fill, commit: false, .. } = near else {
            panic!("expected relative update: {near:?}");
        };
        assert!(near_fill > initial_fill && near_val > initial_value);
        let expected_near = (initial_fill + 40.0 / geom.travel_length()).clamp(0.0, 1.0);
        assert!((near_fill - expected_near).abs() < 0.02, "{near_fill} vs {expected_near}");

        let inward = on_strip.move_pointer(p1, [228.0, origin[1] - 40.0]);
        assert_eq!(inward, BrushSliderEvent::Updated { value: near_val, fill: near_fill, commit: false, dragged: true });

        let away_step = on_strip.move_pointer(p1, [228.0, origin[1] - 80.0]);
        let BrushSliderEvent::Updated { value: away_val, fill: away_fill, commit: false, .. } = away_step else {
            panic!("expected lockstep update at 200 px away: {away_step:?}");
        };
        let expected_away = (initial_fill + 80.0 / geom.travel_length()).clamp(0.0, 1.0);
        assert!((away_fill - expected_away).abs() < 0.02, "{away_fill} vs {expected_away}");

        let p2 = ctk::PressId::alloc(touch);
        let mut direct = BrushSliderState::new();
        assert_eq!(direct.begin_contact(p2, contact(), density, policy, false, &[], &loc), BrushSliderEvent::None);
        let direct_80 = direct.move_pointer(p2, [28.0, origin[1] - 80.0]);
        assert_eq!(direct_80, BrushSliderEvent::Updated { value: away_val, fill: away_fill, commit: false, dragged: true });

        let committed = on_strip.release(p1, [228.0, origin[1] - 80.0], false);
        assert!(matches!(committed, BrushSliderEvent::Updated { value, commit: true, .. } if value == away_val));
        assert!(!on_strip.shows_preview());

        let p3 = ctk::PressId::alloc(touch);
        let mut tap = BrushSliderState::new();
        assert_eq!(tap.begin_contact(p3, contact(), density, policy, false, &[], &loc), BrushSliderEvent::None);
        assert_eq!(tap.release(p3, origin, false), BrushSliderEvent::None);
        assert_eq!(tap.preview_tile(), Some(tile.id));

        let p4 = ctk::PressId::alloc(touch);
        let mut rail = BrushSliderState::new();
        assert_eq!(rail.begin_contact(p4, contact(), density, policy, false, &[], &loc), BrushSliderEvent::None);
        assert_eq!(rail.move_pointer(p4, [28.0, origin[1] - 1.0]), BrushSliderEvent::None);
        assert_eq!(rail.release(p4, [28.0, origin[1] - 1.0], false), BrushSliderEvent::None);
        assert_eq!(rail.preview_tile(), Some(tile.id));

        let p5 = ctk::PressId::alloc(touch);
        assert_eq!(rail.begin_contact(p5, contact(), density, policy, false, &[], &loc), BrushSliderEvent::None);
        let dragged = rail.move_pointer(p5, [28.0, origin[1] - 30.0]);
        assert!(matches!(dragged, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
        let committed_rail = rail.release(p5, [28.0, origin[1] - 30.0], false);
        assert!(matches!(committed_rail, BrushSliderEvent::Updated { value, commit: true, .. } if value > initial_value));
        assert_eq!(rail.preview_tile(), None);
    }

    #[test]
    fn phone_edge_slider_emits_glass_rail_and_separates_thumb_and_track_hits() {
        let theme = CapyTheme::dark_default();
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);

        let (rest_layout, rest_cmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_edge_slider(
                ctx,
                &theme,
                &PhoneEdgeSliderSpec {
                    rect: rest_rect,
                    safe_rect,
                    binding: ToolbarNumericBinding::BrushSize,
                    fill: 0.5,
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                    state: Interaction::default(),
                },
            )
        });
        assert!(!rest_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { .. } | DrawCmd::Polyline { .. })));
        let rails: Vec<_> = rest_cmds
            .iter()
            .filter(|cmd| matches!(cmd, DrawCmd::GlassRail { .. }))
            .collect();
        assert_eq!(rails.len(), 1);
        let DrawCmd::GlassRail { rect, center_x, travel_y, thumb_half_extents, scale, tapered, thumb_transform, .. } = rails[0] else {
            panic!("expected GlassRail");
        };
        assert_eq!(*rect, rest_layout.geometry.track_rect);
        assert_eq!(*center_x, 0.0);
        assert_eq!(*travel_y, [rest_layout.geometry.travel_rect.y, rest_layout.geometry.travel_rect.max_y()]);
        assert_eq!(*thumb_half_extents, BRUSH_THUMB_SHAPE.half_extents());
        assert_eq!(*scale, rest_layout.geometry.scale);
        assert!(*tapered);
        assert_eq!(*thumb_transform, TransformId::ROOT);
        assert_eq!(rest_layout.touch_thumb_hit.width, PHONE_SLIDER_TOUCH_HIT);
        assert_eq!(rest_layout.touch_thumb_hit.height, PHONE_SLIDER_TOUCH_HIT);
        assert_eq!(rest_layout.touch_thumb_hit.x, 0.0);
        assert_eq!(rest_layout.track_peek_hit, Rect::new(0.0, 220.0, 20.0, 192.0));

        let inset_safe = Rect::new(24.0, 32.0, 342.0, 780.0);
        let inset_layout = PhoneEdgeSliderLayout::compute(rest_rect, inset_safe, 0.5);
        assert!(inset_layout.touch_thumb_hit.x >= inset_safe.x);

        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let (_, active_cmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_edge_slider(
                ctx,
                &theme,
                &PhoneEdgeSliderSpec {
                    rect: active_rect,
                    safe_rect,
                    binding: ToolbarNumericBinding::BrushStrength,
                    fill: 0.5,
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                    state: Interaction::PRESSED,
                },
            )
        });
        assert!(!active_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { .. } | DrawCmd::Polyline { .. })));
        assert!(matches!(
            active_cmds.as_slice(),
            [DrawCmd::GlassRail { center_x, tapered: false, .. }] if (*center_x - 28.0).abs() < 1e-4
        ));
    }

    #[test]
    fn phone_rail_thumb_for_a_ten_pixel_brush_sits_a_fifth_up_its_travel() {
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let (fill, readout) = crate::components::number_row::resolve_slider_fill_and_text(&numeric, 10.0);
        assert_eq!(readout, "10 px");
        let geom = PhoneEdgeSliderLayout::compute(Rect::new(8.0, 220.0, 40.0, 192.0), Rect::new(0.0, 0.0, 390.0, 844.0), fill).geometry;
        let travel = geom.travel_rect;
        let thumb = geom.thumb_rect_at(fill);
        let along = (travel.max_y() - (thumb.y + thumb.height * 0.5)) / travel.height;
        assert!((along - 0.2).abs() < 0.01, "{along}");
        let press = BrushSliderState::new().begin_contact(
            ctk::PressId::alloc(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }),
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize },
                numeric,
                target: (),
                pos: [28.0, travel.max_y() - travel.height * 0.2],
                value: 24.0,
                fill: 0.5,
                geometry: geom,
            },
            ctk::DisplayDensity::default(),
            ctk::GesturePolicy::logical(1.0),
            false,
            &[],
            &Localizer::shared(UiLanguage::English),
        );
        assert!(matches!(press, BrushSliderEvent::Updated { value, commit: false, .. } if value == 10.0), "{press:?}");
    }

    #[test]
    fn phone_edge_slider_controller_expires_and_dismisses_peeks_and_slides_off_for_sheets() {
        const MS: u64 = 1_000_000;
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);
        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let geom = BrushSliderGeometry::compute(
            active_rect,
            Axis::Vertical,
            TileStyle::Medium,
            ToolbarSliderStyle::default(),
            BrushSliderMount::Standalone,
        );
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let loc = Localizer::shared(UiLanguage::English);
        let touch = ctk::PointerSource::Touch { id: 1 };
        let density = ctk::DisplayDensity::default();
        let policy = ctk::GesturePolicy::logical(1.0);
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, 24.0).0;
        let origin = [10.0, 316.0];
        let thumb_origin = [10.0, geom.thumb_rect_at(initial_fill).y + geom.thumb_rect_at(initial_fill).height * 0.5];

        let contact = || BrushSliderContactSpec {
            tile,
            numeric: numeric.clone(),
            target: (),
            pos: origin,
            value: 24.0,
            fill: initial_fill,
            geometry: geom,
        };
        let mut ctrl = PhoneEdgeSliderController::<()>::new();
        assert_eq!(ctrl.reveal_progress(0, 0), 0.0);
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));
        assert!(!ctrl.has_open_preview());
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, 0), rest_rect);

        let p1 = ctk::PressId::alloc(touch);
        assert_eq!(
            ctrl.begin_press(p1, 0, true, BrushSliderContactSpec { pos: thumb_origin, ..contact() }, density, policy, &[], &loc, 100 * MS, false),
            BrushSliderEvent::None,
        );
        assert!(ctrl.shows_preview(0, true, 0.0, 0));
        assert!(!ctrl.shows_preview(0, false, 0.0, 0));
        assert_eq!(ctrl.release(p1, thumb_origin, false, None, 150 * MS, false), BrushSliderEvent::None);
        assert!(ctrl.has_open_preview());
        assert!(ctrl.shows_preview(0, true, 0.0, 0));
        assert!(ctrl.reveal_progress(0, 750 * MS) > 0.99);
        assert!(ctrl.dismiss_preview(800 * MS, false));
        assert!(!ctrl.has_open_preview());
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));
        assert!(ctrl.reveal_progress(0, 1_400 * MS) < 0.01);

        let p2 = ctk::PressId::alloc(touch);
        assert_eq!(ctrl.begin_press(p2, 0, true, BrushSliderContactSpec { pos: thumb_origin, ..contact() }, density, policy, &[], &loc, 1_500 * MS, false), BrushSliderEvent::None);
        assert_eq!(ctrl.release(p2, thumb_origin, false, None, 1_520 * MS, false), BrushSliderEvent::None);
        assert!(ctrl.has_open_preview());
        assert!(ctrl.shows_preview(0, true, 0.0, 0));
        let _ = ctrl.step(10_000 * MS);
        assert!(ctrl.shows_preview(0, true, 0.0, 0));
        assert!(ctrl.dismiss_preview(10_100 * MS, true));
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));

        let t_drag = 11_000 * MS;
        let rail_away = [10.0, 240.0];
        let rail_away_contact = BrushSliderContactSpec { pos: rail_away, ..contact() };
        let p3 = ctk::PressId::alloc(touch);
        assert!(matches!(ctrl.begin_press(p3, 0, true, rail_away_contact, density, policy, &[], &loc, t_drag, false), BrushSliderEvent::Updated { commit: false, .. }));
        let rail_moved = ctrl.move_pointer(p3, [rail_away[0], rail_away[1] - 12.0]);
        assert!(matches!(rail_moved, BrushSliderEvent::Updated { value, commit: false, .. } if value > 24.0));
        let rail_done = ctrl.release(p3, [rail_away[0], rail_away[1] - 12.0], false, None, t_drag + 40 * MS, false);
        assert!(matches!(rail_done, BrushSliderEvent::Updated { value, commit: true, .. } if value > 24.0));
        assert!(!ctrl.has_open_preview());
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));

        let t_peek = t_drag + 700 * MS;
        let p4 = ctk::PressId::alloc(touch);
        assert_eq!(ctrl.begin_press(p4, 0, true, BrushSliderContactSpec { pos: thumb_origin, ..contact() }, density, policy, &[], &loc, t_peek, true), BrushSliderEvent::None);
        assert_eq!(ctrl.release(p4, thumb_origin, false, None, t_peek + 20 * MS, true), BrushSliderEvent::None);
        assert!(ctrl.shows_preview(0, true, 0.0, 0));
        assert_eq!(ctrl.reveal_progress(0, t_peek + 20 * MS), 1.0);
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t_peek + 20 * MS), active_rect);

        ctrl.sync(true, 0.5, t_peek + 50 * MS, true);
        assert!(!ctrl.has_open_preview());
        assert!(!ctrl.shows_preview(0, true, 0.5, 0));
        assert_eq!(ctrl.reveal_progress(0, t_peek + 50 * MS), 0.0);
        let pushed_left = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 1.0, t_peek + 50 * MS);
        assert!(pushed_left.max_x() < 0.0);

        ctrl.sync(true, 0.0, t_peek + 100 * MS, true);
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));
        assert_eq!(ctrl.reveal_progress(0, t_peek + 100 * MS), 0.0);
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t_peek + 100 * MS), rest_rect);

        ctrl.sync_keyboard_focus([true, false], t_peek + 300 * MS, true);
        assert_eq!(ctrl.reveal_progress(0, t_peek + 300 * MS), 1.0);
        ctrl.sync_keyboard_focus([false, false], t_peek + 310 * MS, true);
        assert_eq!(ctrl.reveal_progress(0, t_peek + 310 * MS), 0.0);

        let right_rest = Rect::new(796.0, 80.0, 40.0, 120.0);
        let pushed_right = PhoneEdgeSliderController::<()>::rect_for_reveal(
            Edge::Right,
            right_rest,
            right_rest,
            0.0,
            1.0,
        );
        assert!(pushed_right.x > 844.0);
    }

    #[test]
    fn slider_regrab_at_resting_position_during_return_or_peek_grabs_and_drags_immediately() {
        const MS: u64 = 1_000_000;
        let viewport = [390.0, 844.0];
        let safe_rect = Rect::from_size(viewport);
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);
        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = numeric.resolve(f64::from(initial_value), NumericOperation::Format).unwrap().fill as f32;
        let rest_layout = PhoneEdgeSliderLayout::compute(rest_rect, safe_rect, initial_fill);
        let touch = ctk::PointerSource::Touch { id: 1 };
        let density = ctk::DisplayDensity::default();
        let policy = ctk::GesturePolicy::logical(1.0);
        let loc = Localizer::shared(UiLanguage::English);
        let rest_thumb_pt = [
            (rest_layout.drawn_thumb.max_x() - 2.0).max(1.0),
            rest_layout.drawn_thumb.y + rest_layout.drawn_thumb.height * 0.5,
        ];
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };

        let mut ctrl = PhoneEdgeSliderController::<()>::new();
        let active_geom = PhoneEdgeSliderLayout::compute(active_rect, safe_rect, initial_fill).geometry;
        let p1 = ctk::PressId::alloc(touch);
        assert_eq!(ctrl.begin_press(
            p1,
            0,
            true,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_thumb_pt,
                value: initial_value,
                fill: initial_fill,
                geometry: active_geom,
            },
            density,
            policy,
            &[],
            &loc,
            100 * MS,
            false,
        ), BrushSliderEvent::None);
        let _ = ctrl.move_pointer(p1, [rest_thumb_pt[0], rest_thumb_pt[1] - 12.0]);
        assert!(matches!(ctrl.release(p1, [rest_thumb_pt[0], rest_thumb_pt[1] - 12.0], false, None, 140 * MS, false), BrushSliderEvent::Updated { commit: true, .. }));
        assert!(!ctrl.has_open_preview());

        let t2 = 220 * MS;
        let mid_rect = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t2);
        assert!(mid_rect.x > rest_rect.x);
        let p2 = ctk::PressId::alloc(touch);
        let _ = ctrl.begin_press(
            p2,
            0,
            true,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_thumb_pt,
                value: initial_value,
                fill: initial_fill,
                geometry: active_geom,
            },
            density,
            policy,
            &[],
            &loc,
            t2,
            false,
        );
        let moved = ctrl.move_pointer(p2, [rest_thumb_pt[0], rest_thumb_pt[1] - 40.0]);
        assert!(matches!(moved, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
        assert!(matches!(
            ctrl.release(p2, [rest_thumb_pt[0], rest_thumb_pt[1] - 40.0], false, None, t2 + 40 * MS, false),
            BrushSliderEvent::Updated { commit: true, .. }
        ));

        let rest_rail_pt = [6.0, 240.0];
        let p3 = ctk::PressId::alloc(touch);
        assert!(matches!(ctrl.begin_press(
            p3,
            0,
            true,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_rail_pt,
                value: initial_value,
                fill: initial_fill,
                geometry: active_geom,
            },
            density,
            policy,
            &[],
            &loc,
            1000 * MS,
            true,
        ), BrushSliderEvent::Updated { commit: false, .. }));
        assert!(matches!(ctrl.release(p3, rest_rail_pt, false, None, 1020 * MS, true), BrushSliderEvent::Updated { commit: true, .. }));
        let t3 = 1200 * MS;
        let popped_rect = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t3);
        assert_eq!(popped_rect, active_rect);
        let p4 = ctk::PressId::alloc(touch);
        let _ = ctrl.begin_press(
            p4,
            0,
            true,
            BrushSliderContactSpec {
                tile,
                numeric,
                target: (),
                pos: rest_rail_pt,
                value: initial_value,
                fill: initial_fill,
                geometry: active_geom,
            },
            density,
            policy,
            &[],
            &loc,
            t3,
            true,
        );
        let moved2 = ctrl.move_pointer(p4, [rest_rail_pt[0], rest_rail_pt[1] - 10.0]);
        assert!(matches!(moved2, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
    }

    #[test]
    fn thumb_press_then_immediate_cancel_without_move_returns_cancelled() {
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let rest_rect = Rect::new(-20.0, 200.0, 40.0, 192.0);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial = 24.0_f32;
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, initial).0;
        let layout = PhoneEdgeSliderLayout::compute(rest_rect, safe_rect, initial_fill);
        let cy = layout.drawn_thumb.y + layout.drawn_thumb.height * 0.5;
        let loc = Localizer::shared(UiLanguage::English);
        let mut ctrl = PhoneEdgeSliderController::<u8>::new();

        let p = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 1 });
        let _ = ctrl.begin_press(
            p,
            0,
            true,
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize },
                numeric,
                target: 1,
                pos: [10.0, cy],
                value: initial,
                fill: initial_fill,
                geometry: layout.geometry,
            },
            ctk::DisplayDensity::default(),
            ctk::GesturePolicy::logical(1.0),
            &[],
            &loc,
            100_000_000,
            false,
        );
        assert!(ctrl.is_dragging());
        let cancelled = ctrl.cancel_press(p, 120_000_000, false);
        assert_eq!(cancelled, BrushSliderEvent::Cancelled { origin_value: initial });
        assert!(!ctrl.is_dragging());
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));
        assert_eq!(ctrl.cancel_press(p, 130_000_000, false), BrushSliderEvent::None);
    }

    #[test]
    fn a_preview_swiped_toward_its_slider_follows_the_finger_then_leaves_or_springs_back() {
        use ctk::{PointerEvent, PointerPhase, PointerSource, SwipeStep};
        const MS: u64 = 1_000_000;
        let finger = PointerSource::Touch { id: 3 };
        let origin = [300.0, 300.0];
        for side in Edge::ALL {
            let toward = PreviewSwipe::toward_slider(side).sign();
            assert_eq!(toward < 0.0, matches!(side, Edge::Right | Edge::Bottom), "{side:?}: the slider is on the far side of its card");
            let at = |by: f32| std::array::from_fn(|i| origin[i] + if i == PreviewSwipe::component(side) { toward * by } else { 0.0 });
            let event = |phase, by: f32, ms: u64| PointerEvent::from_source(finger, phase, at(by), [800.0, 600.0], ms * MS).with_device_ns(ms * MS);
            for (name, path, end, reduced, closes) in [
                ("slow past half", &[(20.0, 200), (40.0, 600), (40.0, 900)][..], PointerPhase::Up, false, true),
                ("slow short", &[(10.0, 200), (24.0, 600), (24.0, 900)][..], PointerPhase::Up, false, false),
                ("short flick", &[(8.0, 16), (24.0, 32)][..], PointerPhase::Up, false, true),
                ("far and back", &[(60.0, 200), (20.0, 230), (4.0, 260)][..], PointerPhase::Up, false, false),
                ("taken over", &[(20.0, 200), (60.0, 600)][..], PointerPhase::Cancel, false, false),
                ("reduced motion", &[(20.0, 200), (40.0, 600), (40.0, 900)][..], PointerPhase::Up, true, true),
            ] {
                let case = format!("{side:?} {name}");
                let mut state = BrushSliderState::<()>::new();
                state.open_preview(7);
                state.preview_swipe.painted_side.set(Some(side));
                let start = ctk::SwipeClaimStart { origin, lane: ctk::ContactLane::of(finger), device_ns: 0, now_ns: 0 };
                let (first, rest) = path.split_first().expect("path");
                assert!(state.begin_preview_swipe(start, &event(PointerPhase::Move, first.0, first.1), reduced), "{case}");
                assert_eq!(state.preview_swipe.offset(first.1 * MS), first.0, "{case}: the card stays under the finger");
                let pen = PointerEvent::from_source(PointerSource::Pen { tool_id: 7 }, PointerPhase::Up, at(64.0), [800.0, 600.0], first.1 * MS);
                assert_eq!(state.preview_swipe_pointer(&pen), SwipeStep::Ignored, "{case}: a pen does not move the card a finger holds");
                for &(by, ms) in rest {
                    assert_eq!(state.preview_swipe_pointer(&event(PointerPhase::Move, by, ms)), SwipeStep::Moved, "{case}");
                    assert_eq!(state.preview_swipe.offset(ms * MS), by, "{case}: the card stays under the finger");
                }
                let &(by, ms) = path.last().expect("path");
                state.preview_swipe_pointer(&event(end, by, ms));
                assert_eq!(state.preview_tile(), (!closes).then_some(7), "{case}");
                assert_eq!(state.painted_preview(ms * MS), (!closes || !reduced).then_some(7), "{case}: a closed card slides out unless motion is reduced");
                assert_eq!(state.painted_preview((ms + 1_000) * MS), (!closes).then_some(7), "{case}");
                assert_eq!(state.preview_swipe.offset((ms + 1_000) * MS), if closes { PREVIEW_SWIPE_TRAVEL } else { 0.0 }, "{case}");
                state.open_preview(7);
                assert_eq!(state.preview_swipe.offset(ms * MS), 0.0, "{case}: a reopened card starts in place");
            }
        }
    }

    #[test]
    fn begin_contact_uses_5mm_touch_grab_zone_and_exact_pointer_at_two_densities() {
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 84.0_f32;
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, initial_value).0;
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let densities = [
            ("note10", ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
            ("desktop96", ctk::DisplayDensity::default()),
        ];
        let geometries = [
            (
                "vertical",
                BrushSliderGeometry::compute(
                    Rect::new(8.0, 100.0, 40.0, 240.0),
                    Axis::Vertical,
                    TileStyle::Medium,
                    ToolbarSliderStyle::default(),
                    BrushSliderMount::Standalone,
                ),
            ),
            (
                "horizontal",
                BrushSliderGeometry::compute(
                    Rect::new(100.0, 8.0, 240.0, 40.0),
                    Axis::Horizontal,
                    TileStyle::Medium,
                    ToolbarSliderStyle::default(),
                    BrushSliderMount::Tile,
                ),
            ),
        ];

        for (d_name, density) in densities {
            let px_4mm = density.mm_to_logical_px(4.0);
            let px_12mm = density.mm_to_logical_px(12.0);
            let px_2mm = density.mm_to_logical_px(2.0);
            for (g_name, geom) in geometries {
                let thumb = geom.thumb_rect_at(initial_fill);
                let center = [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5];
                let offset_pt = |delta: f32| {
                    if geom.vertical { [center[0], center[1] - delta] } else { [center[0] + delta, center[1]] }
                };
                let knob_along = |fill: f32| {
                    let r = geom.thumb_rect_at(fill);
                    if geom.vertical { r.y + r.height * 0.5 } else { r.x + r.width * 0.5 }
                };
                let spec_at = |pos: [f32; 2]| BrushSliderContactSpec {
                    tile,
                    numeric: numeric.clone(),
                    target: (),
                    pos,
                    value: initial_value,
                    fill: initial_fill,
                    geometry: geom,
                };

                let policy = ctk::GesturePolicy::logical(1.0);
                let mut s = BrushSliderState::new();
                let p4 = offset_pt(px_4mm);
                let id1 = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 1 });
                assert_eq!(
                    s.begin_contact(id1, spec_at(p4), density, policy, false, &[], &loc),
                    BrushSliderEvent::None,
                    "{d_name}/{g_name}: 4 mm touch stays relative",
                );
                assert!(s.is_relative());
                let BrushSliderEvent::Updated { fill, commit: false, .. } = s.move_pointer(id1, offset_pt(px_4mm + 16.0)) else {
                    panic!("{d_name}/{g_name}: 4 mm drag must update");
                };
                let expected_rel = if geom.vertical { center[1] - 16.0 } else { center[0] + 16.0 };
                assert!((knob_along(fill) - expected_rel).abs() <= 2.5);

                let mut s = BrushSliderState::new();
                let p12 = offset_pt(px_12mm);
                let id2 = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 2 });
                let BrushSliderEvent::Updated { fill, commit: false, .. } = s.begin_contact(
                    id2, spec_at(p12), density, policy, false, &[], &loc,
                ) else {
                    panic!("{d_name}/{g_name}: 12 mm touch must snap at press");
                };
                assert!(!s.is_relative());
                let target_12 = if geom.vertical { p12[1] } else { p12[0] };
                assert!((knob_along(fill) - target_12).abs() <= 2.5);

                let mut s = BrushSliderState::new();
                let id3 = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 3 });
                assert!(
                    matches!(s.begin_contact(id3, spec_at(p12), density, policy, true, &[], &loc),
                        BrushSliderEvent::Updated { fill, commit: false, .. } if (knob_along(fill) - target_12).abs() <= 2.5),
                    "{d_name}/{g_name}: hidden-rail 12 mm touch moves the knob on press",
                );
                assert!(matches!(s.release(id3, p12, false), BrushSliderEvent::Updated { commit: true, .. }));
                assert_eq!(s.preview_tile(), Some(tile.id));

                let mut s = BrushSliderState::new();
                let id4 = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 4 });
                assert!(matches!(
                    s.begin_contact(id4, spec_at(p12), density, policy, true, &[], &loc),
                    BrushSliderEvent::Updated { commit: false, .. },
                ));
                let drag_pt = offset_pt(px_12mm + 12.0);
                let BrushSliderEvent::Updated { fill, commit: false, .. } = s.move_pointer(id4, drag_pt) else {
                    panic!("{d_name}/{g_name}: hidden-rail 12 mm drag past slop must snap");
                };
                let target_drag = if geom.vertical { drag_pt[1] } else { drag_pt[0] };
                assert!((knob_along(fill) - target_drag).abs() <= 2.5);
                assert!(matches!(s.release(id4, drag_pt, false), BrushSliderEvent::Updated { commit: true, .. }));
                assert_eq!(s.preview_tile(), None);

                for source in [
                    ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                    ctk::PointerSource::Pen { tool_id: 3 },
                ] {
                    for dist in [px_2mm, px_12mm] {
                        let mut s = BrushSliderState::new();
                        let pt = offset_pt(dist);
                        let BrushSliderEvent::Updated { fill, commit: false, .. } = s.begin_contact(
                            ctk::PressId::alloc(source), spec_at(pt), density, policy, false, &[], &loc,
                        ) else {
                            panic!("{d_name}/{g_name}/{source:?}: exact source must snap at press");
                        };
                        assert!(!s.is_relative());
                        let expected = if geom.vertical { pt[1] } else { pt[0] };
                        assert!((knob_along(fill) - expected).abs() <= 2.5);
                    }
                }
            }
        }
    }

    #[test]
    fn parked_rail_tap_on_a_saved_location_switches_to_it_and_stays_parked() {
        let loc = Localizer::shared(UiLanguage::English);
        let note10 = ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
        let policy = ctk::GesturePolicy::logical(1.0);
        let touch = ctk::PointerSource::Touch { id: 1 };
        let ms = 1_000_000_u64;
        let safe_rect = Rect::new(0.0, 0.0, 411.0, 869.0);
        for (binding, saved, current) in [
            (ToolbarNumericBinding::BrushSize, [14.0_f32, 93.0], 30.0_f32),
            (ToolbarNumericBinding::BrushStrength, [0.2, 0.8], 0.5),
        ] {
            let numeric = binding.numeric();
            let fill_of = |value: f32| crate::components::number_row::resolve_slider_fill_and_text(&numeric, value).0;
            let geom = PhoneEdgeSliderLayout::compute(Rect::new(363.0, 120.0, 40.0, 320.0), safe_rect, fill_of(current)).geometry;
            let at_fill = |fill: f32| [geom.travel_rect.x + geom.travel_rect.width * 0.5, geom.travel_rect.max_y() - fill * geom.travel_rect.height];
            let tick = |value: f32| at_fill(fill_of(value));
            let between = (fill_of(saved[0]) + fill_of(saved[1])) * 0.5;
            assert!((between - fill_of(saved[0])).abs() > 18.0 / geom.travel_length(), "{binding:?}: the gap between ticks is wider than the snap tolerance");
            let spec = |pos: [f32; 2], value: f32| BrushSliderContactSpec {
                tile: BrushSliderTile { id: 0, binding },
                numeric: numeric.clone(),
                target: (),
                pos,
                value,
                fill: fill_of(value),
                geometry: geom,
            };
            let tap = |ctrl: &mut PhoneEdgeSliderController<()>, peeking: bool, pos: [f32; 2], value: f32, marks: &[f32]| {
                let p = ctk::PressId::alloc(touch);
                let down = ctrl.begin_press(p, 0, peeking, spec(pos, value), note10, policy, marks, &loc, 100 * ms, false);
                let revealed_on_press = ctrl.reveals[0].is_open();
                (down, revealed_on_press, ctrl.release(p, pos, false, None, 120 * ms, false))
            };

            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            let (down, revealed, up) = tap(&mut ctrl, true, tick(saved[1]), current, &saved);
            assert_eq!(down, BrushSliderEvent::None, "{binding:?}");
            assert!(!revealed, "{binding:?}: a tap on a saved location does not slide the rail out");
            assert!(matches!(up, BrushSliderEvent::Updated { value, commit: true, .. } if value == saved[1]), "{binding:?}: {up:?}");
            assert!(!ctrl.is_open(0) && !ctrl.has_open_preview() && !ctrl.reveals[0].is_open(), "{binding:?}: the rail stays parked");
            assert_eq!(ctrl.slider().preview_tile(), None, "{binding:?}: no preview");

            let (down, revealed, up) = tap(&mut ctrl, true, tick(saved[1]), saved[1], &saved);
            assert_eq!((down, up), (BrushSliderEvent::None, BrushSliderEvent::None), "{binding:?}: the current saved location opens");
            assert!(revealed && ctrl.is_open(0) && ctrl.has_open_preview(), "{binding:?}");

            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            let (down, revealed, up) = tap(&mut ctrl, true, at_fill(between), current, &saved);
            assert_eq!((down, up), (BrushSliderEvent::None, BrushSliderEvent::None), "{binding:?}: a knob tap between the ticks keeps the value");
            assert!(revealed && ctrl.is_open(0) && ctrl.has_open_preview(), "{binding:?}: a knob tap between the ticks opens");

            let drag = |marks: &[f32]| {
                let mut ctrl = PhoneEdgeSliderController::<()>::new();
                let start = tick(saved[1]);
                let p = ctk::PressId::alloc(touch);
                let mut events = vec![ctrl.begin_press(p, 0, true, spec(start, current), note10, policy, marks, &loc, 100 * ms, false)];
                events.push(ctrl.move_pointer(p, [start[0], start[1] + 1.0]));
                events.push(ctrl.move_pointer(p, [start[0], start[1] + 30.0]));
                let _ = ctrl.sync(true, 0.0, 116 * ms, false);
                let open_while_dragging = ctrl.reveals[0].is_open() && ctrl.slider().preview_tile() == Some(0);
                events.push(ctrl.release(p, [start[0], start[1] + 30.0], false, None, 132 * ms, false));
                (events, open_while_dragging, ctrl.has_open_preview())
            };
            let (marked, open_while_dragging, pinned) = drag(&saved);
            assert_eq!((marked[1..].to_vec(), pinned), { let (plain, _, pinned) = drag(&[]); (plain[1..].to_vec(), pinned) }, "{binding:?}: a drag from a tick is a plain drag");
            assert!(open_while_dragging, "{binding:?}: the rail and preview show once the drag starts");

            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            let (down, _, up) = tap(&mut ctrl, false, tick(saved[1]), current, &saved);
            assert!(matches!(down, BrushSliderEvent::Updated { value, commit: false, .. } if value == saved[1]), "{binding:?}: an unparked rail snaps on press");
            assert!(matches!(up, BrushSliderEvent::Updated { value, commit: true, .. } if value == saved[1]), "{binding:?}");
            assert!(!ctrl.has_open_preview(), "{binding:?}: an unparked rail tap moves the knob without its preview");
        }
    }

    #[test]
    fn phone_edge_slider_begin_press_respects_rests_peeking_and_is_press_on_knob() {
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, initial_value).0;
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let note10 = ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
        let safe_rect = Rect::new(0.0, 0.0, 411.0, 869.0);
        let active_rect = Rect::new(8.0, 120.0, 40.0, 320.0);
        let active_layout = PhoneEdgeSliderLayout::compute(active_rect, safe_rect, initial_fill);
        let geom = active_layout.geometry;
        let thumb = geom.thumb_rect_at(initial_fill);
        let knob_cx = thumb.x + thumb.width * 0.5;
        let knob_cy = thumb.y + thumb.height * 0.5;
        let far_pt = [knob_cx, knob_cy - note10.mm_to_logical_px(15.0)];
        let make_spec = |pos: [f32; 2]| BrushSliderContactSpec {
            tile,
            numeric: numeric.clone(),
            target: (),
            pos,
            value: initial_value,
            fill: initial_fill,
            geometry: geom,
        };
        let touch = ctk::PointerSource::Touch { id: 1 };

        let policy = ctk::GesturePolicy::logical(1.0);
        let mut peeking_ctrl = PhoneEdgeSliderController::<()>::new();
        let p1 = ctk::PressId::alloc(touch);
        assert!(matches!(
            peeking_ctrl.begin_press(p1, 0, true, make_spec(far_pt), note10, policy, &[], &loc, 100_000_000, false),
            BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value
        ));
        assert!(matches!(peeking_ctrl.release(p1, far_pt, false, None, 120_000_000, false), BrushSliderEvent::Updated { commit: true, .. }));
        assert!(peeking_ctrl.has_open_preview());

        let mut visible_ctrl = PhoneEdgeSliderController::<()>::new();
        let p2 = ctk::PressId::alloc(touch);
        let snapped = visible_ctrl.begin_press(p2, 0, false, make_spec(far_pt), note10, policy, &[], &loc, 100_000_000, false);
        assert!(matches!(snapped, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
        assert!(matches!(
            visible_ctrl.release(p2, far_pt, false, None, 120_000_000, false),
            BrushSliderEvent::Updated { value, commit: true, .. } if value > initial_value
        ));
    }

    #[test]
    fn knob_taps_toggle_the_preview_and_track_taps_move_the_knob_without_it_on_every_rail() {
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let fill_of = |value: f32| crate::components::number_row::resolve_slider_fill_and_text(&numeric, value).0;
        let note10 = ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
        let policy = ctk::GesturePolicy::logical(1.0);
        let geom = PhoneEdgeSliderLayout::compute(Rect::new(8.0, 120.0, 40.0, 320.0), Rect::new(0.0, 0.0, 411.0, 869.0), fill_of(24.0)).geometry;
        let knob = |value: f32| { let t = geom.thumb_rect_at(fill_of(value)); [t.x + t.width * 0.5, t.y + t.height * 0.5] };
        let spec = |pos: [f32; 2], value: f32| BrushSliderContactSpec {
            tile: BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize },
            numeric: numeric.clone(), target: (), pos, value, fill: fill_of(value), geometry: geom,
        };
        let ms = 1_000_000_u64;
        for (rail, peeking) in [("docked", None), ("phone parking", Some(true)), ("phone fixed", Some(false))] {
            for source in [ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 2 }, ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }] {
                let (mut docked, mut ctrl) = (BrushSliderState::<()>::new(), PhoneEdgeSliderController::<()>::new());
                let (mut value, mut now) = (24.0_f32, 100 * ms);
                let mut press = |path: &[[f32; 2]], value: &mut f32, now: &mut u64| {
                    *now += 40 * ms;
                    let p = ctk::PressId::alloc(source);
                    let down = match peeking {
                        None => docked.begin_contact(p, spec(path[0], *value), note10, policy, false, &[], &loc),
                        Some(peeking) => ctrl.begin_press(p, 0, peeking, spec(path[0], *value), note10, policy, &[], &loc, *now, false),
                    };
                    let preview = |docked: &BrushSliderState<()>, ctrl: &PhoneEdgeSliderController<()>| if peeking.is_none() { docked.shows_preview() } else { ctrl.slider().shows_preview() };
                    let at_down = preview(&docked, &ctrl);
                    for &pos in &path[1..] { let _ = if peeking.is_none() { docked.move_pointer(p, pos) } else { ctrl.move_pointer(p, pos) }; }
                    let moving = preview(&docked, &ctrl);
                    let up = match peeking {
                        None => docked.release(p, path[path.len() - 1], false),
                        Some(_) => ctrl.release(p, path[path.len() - 1], false, None, *now + 16 * ms, false),
                    };
                    let before = *value;
                    if let BrushSliderEvent::Updated { value: next, commit: true, .. } = up { *value = next; }
                    (down, at_down, moving, up, preview(&docked, &ctrl), before, peeking.is_none() || ctrl.is_open(0))
                };
                let label = format!("{rail} {source:?}");
                let far = [knob(value)[0], knob(value)[1] - note10.mm_to_logical_px(15.0)];
                if peeking == Some(true) {
                    let (down, at_down, _, up, after, before, _) = press(&[far], &mut value, &mut now);
                    assert!(matches!((down, up), (BrushSliderEvent::Updated { commit: false, .. }, BrushSliderEvent::Updated { commit: true, .. })) && value > before && at_down && after, "{label}: the parked first tap unparks with the preview and moves the knob there");
                    let (_, _, _, up, after, _, open) = press(&[knob(value)], &mut value, &mut now);
                    assert_eq!((up, after, open), (BrushSliderEvent::None, false, false), "{label}: a knob tap closes and parks at once");
                    continue;
                }
                let (down, at_down, _, _, after, before, _) = press(&[far], &mut value, &mut now);
                assert!(matches!(down, BrushSliderEvent::Updated { commit: false, .. }) && value > before && !at_down && !after, "{label}: a track tap moves the knob without the preview");
                let (down, _, _, up, after, before, _) = press(&[knob(value)], &mut value, &mut now);
                assert_eq!((down, up, value, after), (BrushSliderEvent::None, BrushSliderEvent::None, before, true), "{label}: a knob tap opens without moving the knob");
                let (_, at_down, _, _, after, before, _) = press(&[[far[0], far[1] + 60.0]], &mut value, &mut now);
                assert!(value < before && at_down && after, "{label}: a track tap while open moves the knob and keeps the preview");
                let (down, _, _, up, after, before, _) = press(&[knob(value)], &mut value, &mut now);
                assert_eq!((down, up, value, after), (BrushSliderEvent::None, BrushSliderEvent::None, before, false), "{label}: a knob tap closes without moving the knob");
                let (_, at_down, moving, up, after, before, _) = press(&[far, [far[0], far[1] - 2.0], [far[0], far[1] - 40.0]], &mut value, &mut now);
                assert!(matches!(up, BrushSliderEvent::Updated { commit: true, .. }) && value != before && (at_down, moving, after) == (false, true, false), "{label}: a track drag shows the preview only while it moves");
                if peeking.is_some() { assert_eq!(ctrl.second_tap(), None, "{label}: a drag leaves no double-tap window"); }
            }
        }
    }

    #[test]
    fn a_knob_tap_that_closes_the_preview_parks_the_rail_at_once_and_keeps_its_double_tap_window() {
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, 24.0).0;
        let geom = PhoneEdgeSliderLayout::compute(Rect::new(8.0, 120.0, 40.0, 320.0), Rect::new(0.0, 0.0, 411.0, 869.0), fill).geometry;
        let thumb = geom.thumb_rect_at(fill);
        let knob = [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5];
        let ms = 1_000_000_u64;
        let second = ctk::SecondTap { at: knob, reach: 24.0, within_ns: 300 * ms };
        let press = |ctrl: &mut PhoneEdgeSliderController<()>, index: usize, at: u64| {
            let p = ctk::PressId::alloc(ctk::PointerSource::Touch { id: 1 });
            let spec = BrushSliderContactSpec { tile: BrushSliderTile { id: index as u32, binding: ToolbarNumericBinding::BrushSize }, numeric: numeric.clone(), target: (), pos: knob, value: 24.0, fill, geometry: geom };
            let _ = ctrl.begin_press(p, index, true, spec, ctk::DisplayDensity::default(), ctk::GesturePolicy::logical(1.0), &[], &loc, at, false);
            p
        };
        let tap = |ctrl: &mut PhoneEdgeSliderController<()>, at: u64| {
            let p = press(ctrl, 0, at);
            ctrl.release(p, knob, false, Some(second), at + 16 * ms, false)
        };
        let closed = |close: &dyn Fn(&mut PhoneEdgeSliderController<()>, u64)| {
            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            let _ = (tap(&mut ctrl, 0), tap(&mut ctrl, 400 * ms));
            assert!(!ctrl.has_open_preview() && !ctrl.is_open(0) && !ctrl.reveals[0].is_open(), "the preview hides and the rail parks at once");
            assert!(ctrl.reveal_progress(0, 432 * ms) < ctrl.reveal_progress(0, 416 * ms), "the rail moves on the next frame");
            assert_eq!((ctrl.second_tap(), ctrl.wake_at_ns()), (Some((0, second)), Some(716 * ms)));
            close(&mut ctrl, 420 * ms);
            !ctrl.is_open(0) && ctrl.wake_at_ns().is_none()
        };
        assert!(!closed(&|ctrl, now| { let _ = ctrl.step(now); }), "the window has not passed");
        assert!(closed(&|ctrl, _| { let _ = ctrl.step(716 * ms); }), "the window ends on time");
        assert!(closed(&|ctrl, now| { let _ = ctrl.dismiss_preview(now, true); }), "every close ends the window");
        assert!(closed(&|ctrl, now| { let _ = ctrl.sync(true, 1.0, now, true); }), "a sheet ends the window");
        assert!(closed(&|ctrl, now| { let _ = ctrl.cancel(now, true); }), "a cancel ends the window");
        assert!(closed(&|ctrl, now| { let p = press(ctrl, 1, now); let _ = ctrl.move_pointer(p, knob); }), "a press on the other rail ends the window");
        for (double_tap, end) in [(true, BrushSliderEvent::Reset { value: None }), (false, BrushSliderEvent::None)] {
            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            assert_eq!(tap(&mut ctrl, 0), BrushSliderEvent::None);
            assert!(ctrl.has_open_preview() && ctrl.second_tap().is_none(), "an open rail is still under the finger");
            let _ = tap(&mut ctrl, 400 * ms);
            let p = press(&mut ctrl, 0, 700 * ms);
            let _ = ctrl.step(720 * ms);
            assert_eq!((ctrl.second_tap(), ctrl.wake_at_ns()), (Some((0, second)), None), "a press keeps its spot until it lifts");
            assert_eq!(ctrl.release(p, knob, double_tap, None, 730 * ms, false), end);
            assert_eq!((ctrl.has_open_preview(), ctrl.second_tap()), (!double_tap, None));
        }
    }

    #[test]
    fn a_parked_rail_tap_unparks_and_moves_the_knob_there_unless_it_lands_on_the_knob() {
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let fill_of = |value: f32| crate::components::number_row::resolve_slider_fill_and_text(&numeric, value).0;
        let (note10, policy) = (ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625), ctk::GesturePolicy::logical(1.0));
        let (touch, pen) = (ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 2 });
        let geom = PhoneEdgeSliderLayout::compute(Rect::new(8.0, 120.0, 40.0, 320.0), Rect::new(0.0, 0.0, 411.0, 869.0), fill_of(24.0)).geometry;
        let on_parked_rail = |value: f32, mm: f32| { let t = geom.thumb_rect_at(fill_of(value)); [t.x - 28.0, t.y + t.height * 0.5 - note10.mm_to_logical_px(mm)] };
        let saved = [4.0_f32];
        let spec = |pos: [f32; 2]| BrushSliderContactSpec {
            tile: BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize },
            numeric: numeric.clone(), target: (), pos, value: 24.0, fill: fill_of(24.0), geometry: geom,
        };
        let parked_tap = |source: ctk::PointerSource, pos: [f32; 2]| {
            let mut ctrl = PhoneEdgeSliderController::<()>::new();
            let p = ctk::PressId::alloc(source);
            let _ = ctrl.begin_press(p, 0, true, spec(pos), note10, policy, &saved, &loc, 0, true);
            let value = match ctrl.release(p, pos, false, None, 16_000_000, true) { BrushSliderEvent::Updated { value, commit: true, .. } => value, _ => 24.0 };
            (value, ctrl.is_open(0), ctrl.slider().shows_preview())
        };
        let open_rail_tap = |pos: [f32; 2]| match BrushSliderState::<()>::new().begin_contact(ctk::PressId::alloc(pen), spec([pos[0] + 28.0, pos[1]]), note10, policy, false, &saved, &loc) {
            BrushSliderEvent::Updated { value, .. } => value,
            other => panic!("an open rail tap off the knob moves it: {other:?}"),
        };
        assert_eq!(parked_tap(touch, on_parked_rail(24.0, 4.0)), (24.0, true, true), "a finger tap in the 5 mm knob zone unparks without moving the knob");
        assert_eq!(parked_tap(pen, on_parked_rail(24.0, 0.0)), (24.0, true, true), "a pen tap on the drawn knob unparks without moving the knob");
        let pen_beside = on_parked_rail(24.0, 4.0);
        assert!(parked_tap(pen, pen_beside) == (open_rail_tap(pen_beside), true, true) && open_rail_tap(pen_beside) != 24.0, "a pen tap in the finger zone off the drawn knob moves the knob");
        for source in [touch, pen] {
            let far = on_parked_rail(24.0, 15.0);
            let (value, open, preview) = parked_tap(source, far);
            assert!(value == open_rail_tap(far) && value != 24.0 && open && preview, "{source:?}: a parked tap off the knob unparks and takes the open rail's value at that height");
        }
        assert_eq!(parked_tap(touch, on_parked_rail(4.0, 0.0)), (4.0, false, false), "a saved-location tap switches without unparking");
    }

    #[test]
    fn brush_slider_preview_uses_glass_surface() {
        let loc = Localizer::shared(UiLanguage::English);
        let spec_for = |control, value, view_scale, on_screen, stamp_texture| BrushSliderPreviewSpec {
            control,
            tile_style: TileStyle::Medium,
            axis: Axis::Vertical,
            value,
            handle_rect: Rect::new(8.0, 200.0, 28.0, 12.0),
            strip_rect: Rect::new(4.0, 100.0, 44.0, 200.0),
            viewport: Rect::new(0.0, 0.0, 400.0, 400.0),
            free_rect: None,
            stamp_texture,
            view_scale,
            show_bookmark: true,
            bookmarked: false,
            bookmark_state: Interaction::default(),
            on_screen,
            localizer: &loc,
        };
        let circles = |cmds: &[DrawCmd]| {
            cmds.iter().enumerate().filter_map(|(i, cmd)| match *cmd {
                DrawCmd::QuadSdf { rect, radii, shape: ShapeKind::Circle, fill, border_color, border_width, clip, .. } =>
                    Some((i, rect, radii, fill, border_color, border_width, clip)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (preview_layout, cmds) = capture([400.0, 400.0], |ctx| {
                paint_brush_slider_preview(ctx, &theme, &spec_for(ToolbarControl::BrushSizeSlider, 40.0, 3.0 / 2.0, false, None), [0.0; 2])
                    .expect("preview layout")
            });
            assert!(cmds.iter().any(|cmd| matches!(
                cmd,
                DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, mode: ctk_scene::GlassMode::CanvasBlur, .. }
                    if *rect == preview_layout.outline.rect
            )));
            assert!(!cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Image { .. })));
            let c = circles(&cmds);
            assert_eq!(c.len(), 1);
            let (idx, rect, radii, fill, border_color, border_width, clip) = c[0];
            assert_eq!((rect.width, rect.height, radii), (60.0, 60.0, Radii::uniform(30.0)));
            assert!(clip.is_some() && fill[3] > 0.0 && border_width > 0.0);
            assert_eq!([fill[0], fill[1], fill[2]], [theme.palette.text.0[0], theme.palette.text.0[1], theme.palette.text.0[2]]);
            assert_eq!([border_color[0], border_color[1], border_color[2]], [theme.palette.text.0[0], theme.palette.text.0[1], theme.palette.text.0[2]]);
            let fade_idx = cmds.iter().position(|cmd| matches!(cmd, DrawCmd::FillQuad(_))).expect("fade");
            let text_idx = cmds.iter().position(|cmd| matches!(cmd, DrawCmd::TextRun(_))).expect("caption");
            assert!(idx < fade_idx && idx < text_idx);

            let (_, zoomed_cmds) = capture([400.0, 400.0], |ctx| {
                paint_brush_slider_preview(ctx, &theme, &spec_for(ToolbarControl::BrushSizeSlider, 40.0, 1.0 / 2.0, false, None), [0.0; 2])
                    .expect("zoomed preview")
            });
            let zc = circles(&zoomed_cmds);
            assert_eq!(zc.len(), 1);
            assert_eq!((zc[0].1.width, zc[0].1.height, zc[0].2), (20.0, 20.0, Radii::uniform(10.0)));

            let (_, on_screen_cmds) = capture([400.0, 400.0], |ctx| {
                paint_brush_slider_preview(ctx, &theme, &spec_for(ToolbarControl::BrushSizeSlider, 40.0, 1.0, true, None), [0.0; 2])
                    .expect("on-screen preview")
            });
            let osc = circles(&on_screen_cmds);
            assert_eq!(osc.len(), 1);
            assert_eq!((osc[0].1.width, osc[0].1.height, osc[0].2), (40.0, 40.0, Radii::uniform(20.0)));

            let (over_layout, over_cmds) = capture([400.0, 400.0], |ctx| {
                paint_brush_slider_preview(ctx, &theme, &spec_for(ToolbarControl::BrushSizeSlider, 2048.0, 1.0, false, None), [0.0; 2])
                    .expect("oversized preview")
            });
            let oc = circles(&over_cmds);
            assert_eq!(oc.len(), 1);
            assert!(oc[0].1.width > over_layout.outline.rect.width && oc[0].3[3] > 0.0 && oc[0].6.is_some());

            for val in [0.0f32, 0.53, 1.0] {
                let (s_layout, s_cmds) = capture([400.0, 400.0], |ctx| {
                    paint_brush_slider_preview(ctx, &theme, &spec_for(ToolbarControl::BrushStrengthSlider, val, 1.5, false, None), [0.0; 2])
                        .expect("strength sample")
                });
                assert!(!s_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Image { .. })));
                let sc = circles(&s_cmds);
                assert_eq!(sc.len(), 1);
                let (_, sr, srad, sf, sb, sbw, sclip) = sc[0];
                assert!(sclip.is_some() && sr.width < s_layout.outline.rect.width && (sr.width - sr.height).abs() < 1e-4);
                assert_eq!(srad, Radii::uniform(sr.width * 0.5));
                assert_eq!([sf[0], sf[1], sf[2]], [theme.palette.text.0[0], theme.palette.text.0[1], theme.palette.text.0[2]]);
                assert!((sf[3] - val).abs() < 1e-6);
                if val == 0.0 {
                    assert!(sbw > 0.0 && sb[3] > 0.0);
                    assert_eq!([sb[0], sb[1], sb[2]], [theme.palette.text.0[0], theme.palette.text.0[1], theme.palette.text.0[2]]);
                } else {
                    assert_eq!(sbw, 0.0);
                }
            }
        }
    }

    #[test]
    fn brush_slider_preview_superellipse_shape_clips_and_clearances_hold_across_modes_and_layouts() {
        use layer_ui::{Platform, Theme, Transparency};

        let curve = layer_ui::CAPY_CORNER_CURVE;
        let squircle_rrect_clearance = |pt: [f32; 2], r: Rect, rad: f32| -> f32 {
            let rad = Radii::uniform(rad).clamped(r.width, r.height).0[0];
            let dx = (pt[0] - (r.x + r.width * 0.5)).abs() - r.width * 0.5 + rad;
            let dy = (pt[1] - (r.y + r.height * 0.5)).abs() - r.height * 0.5 + rad;
            -(if rad > 0.0 && dx > 0.0 && dy > 0.0 { curve.norm(dx, dy) - rad } else { dx.max(dy) - rad })
        };
        let superellipse_clearance = |pt: [f32; 2], r: Rect| -> f32 {
            let a = r.width * 0.5;
            let b = r.height * 0.5;
            let qx = (pt[0] - (r.x + a)).abs();
            let qy = (pt[1] - (r.y + b)).abs();
            let e = curve.norm(qx / a, qy / b);
            let mut best = f32::MAX;
            let steps = 400usize;
            for i in 0..=steps {
                let t = std::f32::consts::FRAC_PI_2 * (i as f32) / (steps as f32);
                let [px, py] = curve.point_on_quadrant(t);
                let cx = a * px;
                let cy = b * py;
                best = best.min((qx - cx).hypot(qy - cy));
            }
            if e <= 1.0 { best } else { -best }
        };

        let loc = Localizer::shared(UiLanguage::English);
        let lh = CAPY_METRICS.typography.body.line_height;
        let configs = [
            ("desktop_sketch_size", ToolbarControl::BrushSizeSlider, TileStyle::Medium, 2048.0f32, [1440.0, 900.0], Rect::new(8.0, 120.0, 54.0, 258.0), Rect::new(12.0, 200.0, 28.0, 12.0), None),
            ("desktop_sketch_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Medium, 1.0, [1440.0, 900.0], Rect::new(8.0, 120.0, 54.0, 258.0), Rect::new(12.0, 200.0, 28.0, 12.0), None),
            ("desktop_paint_size", ToolbarControl::BrushSizeSlider, TileStyle::Small, 2048.0, [1440.0, 900.0], Rect::new(8.0, 120.0, 36.0, 240.0), Rect::new(12.0, 200.0, 28.0, 12.0), None),
            ("desktop_paint_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Small, 1.0, [1440.0, 900.0], Rect::new(8.0, 120.0, 36.0, 240.0), Rect::new(12.0, 200.0, 28.0, 12.0), None),
            ("desktop_small_min_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Small, 1.0, [1440.0, 900.0], Rect::new(8.0, 120.0, 36.0, 160.0), Rect::new(12.0, 180.0, 28.0, 12.0), None),
            ("desktop_large_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Large, 1.0, [1440.0, 900.0], Rect::new(8.0, 120.0, 72.0, 220.0), Rect::new(22.0, 180.0, 28.0, 12.0), None),
            ("phone_portrait_size", ToolbarControl::BrushSizeSlider, TileStyle::Medium, 2048.0, [390.0, 844.0], Rect::new(342.0, 220.0, 40.0, 192.0), Rect::new(348.0, 260.0, 28.0, 12.0), Some(Rect::new(8.0, 64.0, 374.0, 772.0))),
            ("phone_portrait_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Medium, 1.0, [390.0, 844.0], Rect::new(342.0, 424.0, 40.0, 192.0), Rect::new(348.0, 480.0, 28.0, 12.0), Some(Rect::new(8.0, 64.0, 374.0, 772.0))),
            ("phone_landscape_size", ToolbarControl::BrushSizeSlider, TileStyle::Medium, 2048.0, [844.0, 390.0], Rect::new(796.0, 60.0, 40.0, 148.0), Rect::new(802.0, 90.0, 28.0, 12.0), Some(Rect::new(114.0, 52.0, 722.0, 330.0))),
            ("phone_landscape_strength", ToolbarControl::BrushStrengthSlider, TileStyle::Medium, 1.0, [891.0, 412.0], Rect::new(843.0, 224.0, 40.0, 148.0), Rect::new(849.0, 250.0, 28.0, 12.0), Some(Rect::new(114.0, 64.0, 769.0, 336.0))),
        ];
        let modes = [
            (Theme::Light, Transparency::Medium, false),
            (Theme::Dark, Transparency::Medium, false),
            (Theme::Light, Transparency::Off, false),
            (Theme::Dark, Transparency::Off, true),
        ];

        for (mode_theme, transparency, high_contrast) in modes {
            let settings = Settings { transparency, ..Default::default() };
            let theme = CapyTheme::for_theme(&settings, mode_theme, Platform::Gtk).with_high_contrast(high_contrast);
            for (name, control, tile_style, value, vp_size, strip, handle, free_rect) in configs {
                let mut layout_out = None;
                let scene = ctk::SceneAssembly::standalone(vp_size, 2.0, curve, |ctx| {
                    layout_out = paint_brush_slider_preview(
                        ctx,
                        &theme,
                        &BrushSliderPreviewSpec {
                            control,
                            tile_style,
                            axis: Axis::Vertical,
                            value,
                            handle_rect: handle,
                            strip_rect: strip,
                            viewport: Rect::from_size(vp_size),
                            free_rect,
                            stamp_texture: Some((77, 128, 128, 1.0, false)),
                            view_scale: 1.0,
                            show_bookmark: true,
                            bookmarked: true,
                            bookmark_state: Interaction::default(),
                            on_screen: false,
                            localizer: &loc,
                        }, [0.0; 2],
            );
                });
                let pl = layout_out.expect("preview layout");
                let pl_bookmark = pl.bookmark.expect("preview bookmark");
                assert_eq!(pl.outline.shape, ShapeKind::Superellipse, "{name}");
                assert_eq!(pl_bookmark.shape, ShapeKind::Squircle, "{name} bookmark keeps squircle");

                let card = pl.outline.rect;
                assert!(
                    scene.display_list.commands.iter().any(|cmd| matches!(
                        *cmd,
                        DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, mode: GlassMode::CanvasBlur, border_width, .. }
                            if rect == card && (!high_contrast || border_width > 0.0)
                    )),
                    "{name} {mode_theme:?}/{transparency:?}/hc={high_contrast} must emit Superellipse GlassPanel",
                );

                let image_clip = scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::Image { texture_id: 77, clip, .. } => clip,
                    _ => None,
                }).expect("preview stamp image clip");
                assert_eq!(
                    scene.clips.resolved_shaped(image_clip, &scene.transforms),
                    Some((card, Radii::ZERO, ShapeKind::Superellipse)),
                    "{name} stamp clip must follow card superellipse",
                );
                if control == ToolbarControl::BrushSizeSlider {
                    let fade_clip = scene.display_list.commands.iter().find_map(|cmd| match cmd {
                        DrawCmd::FillQuad(fill) => fill.clip,
                        _ => None,
                    }).expect("Size header fade clip");
                    assert_eq!(
                        scene.clips.resolved_shaped(fade_clip, &scene.transforms),
                        Some((card, Radii::ZERO, ShapeKind::Superellipse)),
                        "{name} header fade clip must follow card superellipse",
                    );
                }

                let (text_rect, text_value) = scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) => Some((run.rect, run.text.as_ref())),
                    _ => None,
                }).expect("preview caption");
                let text_style = ctk_scene::TextStyle::from(theme.metrics.typography.body).with_tabular_nums(true);
                let measure_w = |text: &str| {
                    ctk::with_shared_measurer(|measurer| {
                        measurer.measure(ctk_scene::TextMeasureRequest::new(text, text_style).with_max_lines(Some(1))).width.ceil()
                    })
                };
                let measured_w = measure_w(text_value);
                let binding = control.slider().unwrap();
                let label = loc.text(if binding == ToolbarNumericBinding::BrushSize {
                    layer_ui::MessageId::TOOL_CONTROL_GROUP_SIZE
                } else {
                    binding.label()
                });
                let widest_w = measured_w.max(measure_w(&format!(
                    "{label}: {}",
                    binding.numeric().compact_text(binding.numeric().max),
                )));
                assert!(text_rect.width >= widest_w, "{name}: caption {text_value:?} truncated ({} < {widest_w})", text_rect.width);

                let tile = tile_style.size()[1];
                let icon = tile * 4.0 / 9.0;
                let inset = (tile - icon) * 0.5;
                let base_preview = slider_preview_layout(control, tile_style, value, strip.height, 1.0, 1.0, &label).unwrap();
                let expected_extra_w = (widest_w + theme.metrics.spacing.xs - base_preview.caption.width).max(0.0).ceil();
                assert_eq!(
                    [card.width, card.height],
                    [base_preview.side + expected_extra_w, base_preview.side],
                    "{name}: card size must match main exactly without box-size growth",
                );

                let bm = pl_bookmark.rect;
                let base_card = Rect::new(0.0, 0.0, card.width, card.height);
                let bm_r = tile_style.corner_radius();
                let today_cap_margin = squircle_rrect_clearance([inset, (tile - lh) * 0.5], base_card, bm_r);
                let today_icon_margin = squircle_rrect_clearance([base_card.width - inset, inset], base_card, bm_r);

                for corner in [
                    [text_rect.x, text_rect.y],
                    [text_rect.x + measured_w, text_rect.y],
                    [text_rect.x, text_rect.max_y()],
                    [text_rect.x + measured_w, text_rect.max_y()],
                ] {
                    let clearance = superellipse_clearance(corner, card);
                    assert!(
                        clearance >= today_cap_margin,
                        "{name}: caption corner {corner:?} clearance {clearance:.2} < today {today_cap_margin:.2}",
                    );
                }
                assert!(text_rect.max_x() <= bm.x, "{name}: caption rect overlaps bookmark chip");
                assert!(text_rect.x + measured_w <= bm.x, "{name}: caption text overlaps bookmark chip");
                let (bm_cx, bm_cy) = (bm.x + bm.width * 0.5, bm.y + bm.height * 0.5);
                for i in 0..=32 {
                    let th = std::f32::consts::FRAC_PI_2 * (i as f32) / 32.0;
                    let [px, py] = curve.point_on_quadrant(th);
                    let rx = bm_r * px;
                    let ry = bm_r * py;
                    for pt in [[bm_cx + rx, bm_cy - ry], [bm_cx + rx, bm_cy + ry]] {
                        let clearance = superellipse_clearance(pt, card);
                        assert!(
                            clearance >= 0.0,
                            "{name}: bookmark squircle point {pt:?} outside superellipse ({clearance:.2} < 0.0)",
                        );
                    }
                }
                let icon_clearance = superellipse_clearance([bm.max_x() - inset, bm.y + inset], card);
                assert!(
                    icon_clearance >= today_icon_margin,
                    "{name}: bookmark icon clearance {icon_clearance:.2} < today {today_icon_margin:.2}",
                );
                let arm = icon * 0.375;
                let today_arm_margin = squircle_rrect_clearance([base_card.width - tile * 0.5 + arm, tile * 0.5], base_card, bm_r)
                    .min(squircle_rrect_clearance([base_card.width - tile * 0.5, tile * 0.5 - arm], base_card, bm_r));
                let arm_clearance = superellipse_clearance([bm_cx + arm, bm_cy], card)
                    .min(superellipse_clearance([bm_cx, bm_cy - arm], card));
                assert!(
                    arm_clearance >= today_arm_margin,
                    "{name}: bookmark plus arm clearance {arm_clearance:.2} < today {today_arm_margin:.2}",
                );
                let stamp_rect = scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::Image { texture_id: 77, rect, .. } => Some(rect),
                    _ => None,
                }).expect("preview stamp rect");
                if control == ToolbarControl::BrushSizeSlider {
                    assert_eq!(stamp_rect, bounds_to_rect(base_preview.stamp).translate(card.x + expected_extra_w * 0.5, card.y), "{name}: Size stamp stays put");
                } else {
                    assert!(stamp_rect.width > 0.0 && stamp_rect.y >= text_rect.max_y().max(bm.max_y() - inset), "{name}: Strength dab must sit below the caption and bookmark glyph");
                    let (above, below) = (stamp_rect.y - text_rect.max_y(), card.max_y() - stamp_rect.max_y());
                    assert!((above - below).abs() <= 0.5, "{name}: dab gap below caption {above:.2} != gap above card bottom {below:.2}");
                    for corner in [
                        [stamp_rect.x, stamp_rect.y],
                        [stamp_rect.max_x(), stamp_rect.y],
                        [stamp_rect.x, stamp_rect.max_y()],
                        [stamp_rect.max_x(), stamp_rect.max_y()],
                    ] {
                        assert!(
                            superellipse_clearance(corner, card) >= 0.0,
                            "{name}: Strength dab corner {corner:?} outside superellipse",
                        );
                    }
                }
                if let Some(free) = free_rect {
                    assert!(card.x >= free.x - 0.5 && card.max_x() <= free.max_x() + 0.5, "{name}: card {card:?} outside free {free:?}");
                    assert!(card.y >= free.y - 0.5 && card.max_y() <= free.max_y() + 0.5, "{name}: card {card:?} outside free {free:?}");
                }
                let cold_scene = ctk::SceneAssembly::standalone(vp_size, 2.0, curve, |ctx| {
                    let _ = paint_brush_slider_preview(
                        ctx,
                        &theme,
                        &BrushSliderPreviewSpec {
                            control,
                            tile_style,
                            axis: Axis::Vertical,
                            value,
                            handle_rect: handle,
                            strip_rect: strip,
                            viewport: Rect::from_size(vp_size),
                            free_rect,
                            stamp_texture: None,
                            view_scale: 1.0,
                            show_bookmark: true,
                            bookmarked: true,
                            bookmark_state: Interaction::default(),
                            on_screen: false,
                            localizer: &loc,
                        },
                        [0.0; 2],
                    );
                });
                assert!(!cold_scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Image { .. })));
                let sample_circles: Vec<_> = cold_scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
                    DrawCmd::QuadSdf { rect, radii, shape: ShapeKind::Circle, clip, .. } => Some((rect, radii, clip)),
                    _ => None,
                }).collect();
                assert_eq!(sample_circles.len(), 1, "{name}: cold card draws one circle sample");
                let (s_rect, s_radii, s_clip) = sample_circles[0];
                let tip_rect = if control == ToolbarControl::BrushStrengthSlider { stamp_rect.scale_about_center(STRENGTH_SAMPLE_SHARE) } else { stamp_rect };
                assert_eq!(s_rect, tip_rect, "{name}: the circle has the size of the tip inside its picture");
                assert_eq!(s_radii, Radii::uniform(s_rect.width * 0.5), "{name}: sample radius is half side");
                assert_eq!(
                    cold_scene.clips.resolved_shaped(s_clip.expect("sample clip"), &cold_scene.transforms),
                    Some((card, Radii::ZERO, ShapeKind::Superellipse)),
                    "{name}: cold sample clip must follow card superellipse",
                );
            }
        }
    }

    #[test]
    fn landscape_strength_100_preview_fits_percent_sign_without_truncation() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let viewport = Rect::new(0.0, 0.0, 891.0, 412.0);
        let strip = Rect::new(843.0, 224.0, 40.0, 148.0);
        let handle = Rect::new(843.0, 234.0, 40.0, 16.0);
        let (preview_layout, cmds) = capture([891.0, 412.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushStrengthSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 1.0,
                    handle_rect: handle,
                    strip_rect: strip,
                    viewport,
                    free_rect: None,
                    stamp_texture: None,
                    view_scale: 1.0,
                    show_bookmark: true,
                    bookmarked: false,
                    bookmark_state: Interaction::default(),
                    on_screen: false,
                    localizer: &loc,
                }, [0.0; 2],
            )
            .expect("landscape strength preview")
        });
        let (text_rect, text_value) = cmds
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::TextRun(text) => Some((text.rect, text.text.as_ref())),
                _ => None,
            })
            .expect("preview caption text");
        assert!(text_value.contains("100") && text_value.contains('%'), "caption={text_value}");
        let style = ctk_scene::TextStyle::from(theme.metrics.typography.body).with_tabular_nums(true);
        let measured = ctk::with_shared_measurer(|m| {
            m.measure(ctk_scene::TextMeasureRequest::new(text_value, style).with_max_lines(Some(1)))
                .width
                .ceil()
        });
        assert!(
            text_rect.width >= measured,
            "caption width {} must fit measured {} for {:?}",
            text_rect.width,
            measured,
            text_value
        );
        let bm_rect = preview_layout.bookmark.expect("bookmark").rect;
        assert!(text_rect.max_x() <= bm_rect.x + 0.5);
        assert!(bm_rect.max_x() <= preview_layout.outline.rect.max_x() + 0.5);
    }

    #[test]
    fn landscape_size_preview_clamps_clear_of_free_rect() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let viewport = Rect::new(0.0, 0.0, 891.0, 412.0);
        let window_pill = Rect::new(735.0, 12.0, 144.0, 44.0);
        let grid = Rect::new(8.0, 12.0, 98.0, 348.0);
        let free_rect = Rect::new(grid.max_x() + 8.0, window_pill.max_y() + 8.0, 883.0 - (grid.max_x() + 8.0), 400.0 - (window_pill.max_y() + 8.0));
        let strip = Rect::new(843.0, 64.0, 40.0, 148.0);
        let handle = Rect::new(843.0, 72.0, 40.0, 16.0);
        let (preview_layout, _) = capture([891.0, 412.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 64.0,
                    handle_rect: handle,
                    strip_rect: strip,
                    viewport,
                    free_rect: Some(free_rect),
                    stamp_texture: None,
                    view_scale: 1.0,
                    show_bookmark: true,
                    bookmarked: false,
                    bookmark_state: Interaction::default(),
                    on_screen: false,
                    localizer: &loc,
                }, [0.0; 2],
            )
            .expect("landscape size preview")
        });
        let card = preview_layout.outline.rect;
        assert!(card.y >= free_rect.y - 0.5 && card.max_y() <= free_rect.max_y() + 0.5);
        assert!(card.x >= free_rect.x - 0.5 && card.max_x() <= free_rect.max_x() + 0.5);
        assert!(card.intersect(window_pill).is_empty(), "preview {card:?} overlapped window_pill {window_pill:?}");
        assert!(card.intersect(grid).is_empty(), "preview {card:?} overlapped grid {grid:?}");
    }

    #[test]
    fn preview_bookmark_is_a_bare_caption_coloured_glyph_that_shrinks_on_contact() {
        use ctk::{BuildInputs, Component, Components, CompositorMotionState, PodDamageTracker};
        let loc = Localizer::shared(UiLanguage::English);
        struct Probe<'a> {
            theme: &'a CapyTheme,
            loc: &'a Localizer,
            bookmarked: bool,
            layout: Option<BrushSliderPreviewLayout>,
        }
        impl Component for Probe<'_> {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = Interaction;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 0 }
            fn can_reuse(&self) -> bool { false }
            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, u8, u8>) {
                let state = inputs.read(|&s| s);
                self.layout = paint_brush_slider_preview(ctx, self.theme, &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 45.0,
                    handle_rect: Rect::new(12.0, 200.0, 28.0, 12.0),
                    strip_rect: Rect::new(8.0, 120.0, 54.0, 258.0),
                    viewport: Rect::new(0.0, 0.0, 800.0, 600.0),
                    free_rect: None,
                    stamp_texture: Some((77, 128, 128, 1.0, false)),
                    view_scale: 1.0,
                    show_bookmark: true,
                    bookmarked: self.bookmarked,
                    bookmark_state: state,
                    on_screen: false,
                    localizer: self.loc,
                }, [0.0; 2]);
            }
        }
        let run = |theme: &CapyTheme, bookmarked: bool, state: Interaction, reduced: bool| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.set_reduced_motion(reduced);
            comps.push(Probe { theme, loc: &loc, bookmarked, layout: None });
            let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&state, ([800.0, 600.0], 1.0), 10_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let mut motion = CompositorMotionState::new();
            let (scene, _) = asm.finalize([800.0, 600.0], 1, true, 10_000_000, &mut PodDamageTracker::new(), &mut motion);
            let bookmark = comps.get(&0).unwrap().layout.and_then(|l| l.bookmark).expect("bookmark");
            (scene, motion, bookmark)
        };
        let pressed = Interaction::CONTACT | Interaction::PRESSED;
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (_, _, rest_cell) = run(&theme, false, Interaction::NONE, false);
            for bookmarked in [false, true] {
                let glyph = if bookmarked { "layer-minus-symbolic" } else { "layer-plus-symbolic" };
                for (state, reduced) in [(Interaction::NONE, false), (Interaction::HOVER, false), (pressed, false), (pressed, true)] {
                    let (scene, motion, cell) = run(&theme, bookmarked, state, reduced);
                    let why = format!("dark={} bookmarked={bookmarked} state={state:?} reduced={reduced}", theme.palette.dark);
                    let cmds = &scene.display_list.commands;
                    assert_eq!(cell, rest_cell, "{why}: hit cell stays the full tile");
                    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, .. } if !rect.intersect(cell.rect).is_empty())), "{why}: no fill behind the glyph");
                    let caption = cmds.iter().find_map(|c| match c { DrawCmd::TextRun(run) => Some(run.color), _ => None }).expect("caption");
                    let (tint, transform) = cmds.iter().find_map(|c| match *c {
                        DrawCmd::Icon { icon, tint, transform, .. } if icon.as_str() == glyph => Some((tint, transform)),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{why}: {glyph}"));
                    assert_eq!(tint, caption, "{why}: glyph matches caption colour");
                    assert_eq!(caption, theme.palette.text.0, "{why}");
                    if state.is_contacted() && !reduced {
                        assert_eq!(motion.declared_scales().len(), 1, "{why}");
                        let decl = motion.declared_scales()[0];
                        let want = theme.press().scale_for(cell.rect);
                        assert!((decl.target - want).abs() < 1e-5, "{why}");
                        assert_eq!(transform, decl.transform, "{why}: glyph shrinks");
                        assert_eq!(scene.transforms.world_scale(decl.transform), [want, want], "{why}");
                    } else {
                        assert!(motion.declared_scales().is_empty(), "{why}: no shrink");
                    }
                }
            }
        }
    }

    #[test]
    fn phone_edge_slider_shares_glass_predicate_with_solid_fallback_and_keeps_desktop_unchanged() {
        use layer_ui::{Platform, Theme, Transparency};
        let theme_for = |dark: bool, transparency: Transparency, high_contrast: bool| {
            let settings = Settings { transparency, ..Default::default() };
            CapyTheme::for_theme(&settings, if dark { Theme::Dark } else { Theme::Light }, Platform::Android)
                .with_high_contrast(high_contrast)
        };
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let poses = [
            Rect::new(-20.0, 120.0, 40.0, 192.0),
            Rect::new(8.0, 120.0, 40.0, 192.0),
            Rect::new(370.0, 120.0, 40.0, 192.0),
            Rect::new(342.0, 120.0, 40.0, 192.0),
        ];
        for dark in [false, true] {
            for (transparency, high_contrast, expect_glass) in [
                (Transparency::Low, false, true),
                (Transparency::Medium, false, true),
                (Transparency::High, false, true),
                (Transparency::Off, false, false),
                (Transparency::Medium, true, false),
                (Transparency::Off, true, false),
            ] {
                let theme = theme_for(dark, transparency, high_contrast);
                assert_eq!(theme.uses_glass(), expect_glass);
                for rect in poses {
                    for binding in [ToolbarNumericBinding::BrushSize, ToolbarNumericBinding::BrushStrength] {
                        let (layout, cmds) = capture([390.0, 844.0], |ctx| {
                            paint_phone_edge_slider(
                                ctx,
                                &theme,
                                &PhoneEdgeSliderSpec {
                                    rect,
                                    safe_rect,
                                    binding,
                                    fill: 0.4,
                                    bookmarks: &[],
                                    thumb_transform: TransformId::ROOT,
                                    state: Interaction::default(),
                                },
                            )
                        });
                        if expect_glass {
                            assert!(matches!(
                                cmds.as_slice(),
                                [DrawCmd::GlassRail { center_x, travel_y, tapered, .. }]
                                    if (*center_x - (rect.x + rect.width * 0.5)).abs() < 1e-4
                                    && *travel_y == [layout.geometry.travel_rect.y, layout.geometry.travel_rect.max_y()]
                                    && *tapered == (binding == ToolbarNumericBinding::BrushSize)
                            ));
                        } else {
                            assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::GlassRail { .. } | DrawCmd::GlassPanel { .. })));
                            assert_eq!(cmds.iter().filter(|c| matches!(c, DrawCmd::Polyline { .. })).count(), 2);
                            assert_eq!(cmds.iter().filter(|c| matches!(c, DrawCmd::QuadSdf { .. })).count(), 1);
                            let fg_poly = cmds.iter().filter_map(|c| match c {
                                DrawCmd::Polyline { vertices, .. } => Some(vertices.as_ref()),
                                _ => None,
                            }).nth(1).unwrap();
                            assert_eq!(fg_poly[0].color, theme.palette.panel_opaque.0);
                        }
                    }
                }

                let desk_rect = Rect::new(16.0, 12.0, 44.0, 216.0);
                let geom = BrushSliderGeometry::compute(
                    desk_rect,
                    Axis::Vertical,
                    TileStyle::Small,
                    ToolbarSliderStyle { show_value: false, expand: false },
                    BrushSliderMount::Tile,
                );
                let (_, desk_cmds) = capture([120.0, 240.0], |ctx| {
                    BrushWedgeSlider {
                        binding: ToolbarNumericBinding::BrushSize,
                        geom,
                        tile_style: TileStyle::Small,
                        value_text: "",
                        unit: "", on_screen: false,
                        title: "",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                        state: Interaction::default(),
                        cap_state: Interaction::default(),
                    }
                    .paint(ctx, &theme);
                });
                assert!(!desk_cmds.iter().any(|c| matches!(c, DrawCmd::GlassRail { .. })));
                assert_eq!(desk_cmds.iter().filter(|c| matches!(c, DrawCmd::Polyline { .. })).count(), 1);
                assert_eq!(desk_cmds.iter().filter(|c| matches!(c, DrawCmd::GlassPanel { .. })).count(), usize::from(expect_glass));
            }
        }
    }

    #[test]
    fn steer37_knob_tap_stays_open_drawn_knob_overrides_5mm_and_closing_rail_is_hidden() {
        const MS: u64 = 1_000_000;
        let loc = Localizer::shared(UiLanguage::English);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, initial_value).0;
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let touch = ctk::PointerSource::Touch { id: 1 };
        let density = ctk::DisplayDensity::default();

        let rect = Rect::new(8.0, 120.0, 40.0, 240.0);
        let geom = BrushSliderGeometry::compute(
            rect,
            Axis::Vertical,
            TileStyle::Medium,
            ToolbarSliderStyle::default(),
            BrushSliderMount::Standalone,
        );
        let thumb = geom.thumb_rect_at(initial_fill);
        let knob_center = [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5];

        let policy = ctk::GesturePolicy::logical(1.0);
        let mut tap_state = BrushSliderState::new();
        let p_tap = ctk::PressId::alloc(touch);
        assert_eq!(
            tap_state.begin_contact(
                p_tap,
                BrushSliderContactSpec {
                    tile,
                    numeric: numeric.clone(),
                    target: (),
                    pos: knob_center,
                    value: initial_value,
                    fill: initial_fill,
                    geometry: geom,
                },
                density,
                policy,
                false,
                &[],
                &loc,
            ),
            BrushSliderEvent::None,
        );
        assert_eq!(tap_state.release(p_tap, knob_center, false), BrushSliderEvent::None);
        assert!(
            tap_state.shows_preview(),
            "lift without drag on the knob must keep preview open",
        );

        let low_density = ctk::DisplayDensity::from_android_dpi(160.0, 160.0, 4.0);
        let wide_geom = BrushSliderGeometry::compute(
            Rect::new(8.0, 120.0, 72.0, 240.0),
            Axis::Vertical,
            TileStyle::Large,
            ToolbarSliderStyle::default(),
            BrushSliderMount::Standalone,
        );
        let wide_thumb = wide_geom.thumb_rect_at(initial_fill);
        let five_mm_px = low_density.mm_to_logical_px(BRUSH_SLIDER_GRAB_ZONE_HALF_MM);
        assert!(
            wide_thumb.height * 0.5 > five_mm_px + 2.0,
            "drawn knob half-height {:.2} must exceed 5 mm ({five_mm_px:.2}) at low density",
            wide_thumb.height * 0.5,
        );
        let on_drawn_edge = [wide_thumb.x + wide_thumb.width * 0.5, wide_thumb.y + 1.0];
        assert!(wide_thumb.contains(on_drawn_edge));
        assert!(
            wide_geom.in_grab_zone(on_drawn_edge, initial_fill, low_density),
            "press on drawn knob outside 5 mm must still count as grab zone",
        );

        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let active_geom = PhoneEdgeSliderLayout::compute(active_rect, safe_rect, initial_fill).geometry;
        let mut ctrl = PhoneEdgeSliderController::<()>::new();
        let start = [10.0, active_geom.thumb_rect_at(initial_fill).y + 6.0];
        let p_drag = ctk::PressId::alloc(touch);
        let _ = ctrl.begin_press(
            p_drag,
            0,
            true,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: start,
                value: initial_value,
                fill: initial_fill,
                geometry: active_geom,
            },
            density,
            policy,
            &[],
            &loc,
            100 * MS,
            false,
        );
        let _ = ctrl.move_pointer(p_drag, [start[0], start[1] - 32.0]);
        let _ = ctrl.release(p_drag, [start[0], start[1] - 32.0], false, None, 140 * MS, false);
        let mid_close_ns = 170 * MS;
        assert!(
            ctrl.reveal_progress(0, mid_close_ns) > 0.1,
            "rail must still be mid close-spring at {mid_close_ns}",
        );
        assert!(!ctrl.is_open(0), "a closing rail counts as hidden even while it still shows");
    }

    #[test]
    fn brush_slider_preview_draws_untinted_stamps_white_in_both_themes() {
        let loc = Localizer::shared(UiLanguage::English);
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for (control, value) in [
                (ToolbarControl::BrushSizeSlider, 32.0),
                (ToolbarControl::BrushStrengthSlider, 0.53),
                (ToolbarControl::BrushStrengthSlider, 0.0),
            ] {
                for (untinted, expected) in [(true, Color::WHITE.0), (false, theme.palette.text.0)] {
                    let (_, cmds) = capture([1200.0, 800.0], |ctx| {
                        paint_brush_slider_preview(
                            ctx,
                            &theme,
                            &BrushSliderPreviewSpec {
                                control,
                                tile_style: TileStyle::Small,
                                axis: Axis::Vertical,
                                value,
                                handle_rect: Rect::new(8.0, 200.0, 28.0, 12.0),
                                strip_rect: Rect::new(4.0, 100.0, 44.0, 300.0),
                                viewport: Rect::new(0.0, 0.0, 1200.0, 800.0),
                                free_rect: None,
                                stamp_texture: Some((777, 128, 128, 1.0, untinted)),
                                view_scale: 1.0,
                                show_bookmark: true,
                                bookmarked: false,
                                bookmark_state: Interaction::default(),
                                on_screen: false,
                                localizer: &loc,
                            }, [0.0; 2],
                        )
                        .expect("preview layout")
                    });
                    let images: Vec<_> = cmds.iter().filter_map(|c| match *c {
                        DrawCmd::Image { texture_id: 777, tint, .. } => Some(tint),
                        _ => None,
                    }).collect();
                    assert_eq!(images, vec![expected], "dark={} {control:?} val={value} untinted={untinted}", theme.palette.dark);
                    assert_eq!(images[0][3], 1.0);
                    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { shape: ShapeKind::Circle, .. })));
                }
            }
        }
    }

    #[test]
    fn independent_brush_rails_drag_preserve_surviving_preview_reject_same_rail_and_veto_overlap_reset() {
        const MS: u64 = 1_000_000;
        let loc = Localizer::shared(UiLanguage::English);
        let density = ctk::DisplayDensity::default();
        let policy = ctk::GesturePolicy::logical(1.0);
        let vp = [390.0, 844.0];
        let safe_rect = Rect::new(0.0, 0.0, vp[0], vp[1]);
        let size_num = ToolbarNumericBinding::BrushSize.numeric();
        let str_num = ToolbarNumericBinding::BrushStrength.numeric();
        let size_v0 = 24.0_f32;
        let str_v0 = 0.6_f32;
        let size_f0 = crate::components::number_row::resolve_slider_fill_and_text(&size_num, size_v0).0;
        let str_f0 = crate::components::number_row::resolve_slider_fill_and_text(&str_num, str_v0).0;
        let size_tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let str_tile = BrushSliderTile { id: 1, binding: ToolbarNumericBinding::BrushStrength };
        let rect0 = Rect::new(8.0, 120.0, 40.0, 220.0);
        let rect1 = Rect::new(8.0, 380.0, 40.0, 220.0);
        let geom0 = PhoneEdgeSliderLayout::compute(rect0, safe_rect, size_f0).geometry;
        let geom1 = PhoneEdgeSliderLayout::compute(rect1, safe_rect, str_f0).geometry;
        let knob_pt = |geom: BrushSliderGeometry, fill: f32| {
            let t = geom.thumb_rect_at(fill);
            [t.x + t.width * 0.5, t.y + t.height * 0.5]
        };
        let point_for_val = |geom: BrushSliderGeometry, num: &NumericControl, v: f32| {
            let fill = crate::components::number_row::resolve_slider_fill_and_text(num, v).0;
            let t = geom.thumb_rect_at(fill);
            [t.x + t.width * 0.5, t.y + t.height * 0.5]
        };
        let make_spec = |tile: BrushSliderTile, num: &NumericControl, v: f32, f: f32, geom: BrushSliderGeometry, pos: [f32; 2]| BrushSliderContactSpec {
            tile,
            numeric: num.clone(),
            target: tile.id,
            pos,
            value: v,
            fill: f,
            geometry: geom,
        };
        let ev = |src: ctk::PointerSource, phase: ctk::PointerPhase, pos: [f32; 2], ns: u64| {
            ctk::PointerEvent::from_source(src, phase, pos, vp, ns)
                .with_device_ns(ns)
                .with_policy(policy)
                .with_display_density(density)
        };
        let t1 = ctk::PointerSource::Touch { id: 1 };
        let t2 = ctk::PointerSource::Touch { id: 2 };
        let t3 = ctk::PointerSource::Touch { id: 3 };

        for first_is_size in [true, false] {
            for lift_second_first in [true, false] {
                let mut state = BrushSliderState::<u32>::new();
                let (tile_a, num_a, v_a, f_a, g_a) = if first_is_size {
                    (size_tile, &size_num, size_v0, size_f0, geom0)
                } else {
                    (str_tile, &str_num, str_v0, str_f0, geom1)
                };
                let (tile_b, num_b, v_b, f_b, g_b) = if first_is_size {
                    (str_tile, &str_num, str_v0, str_f0, geom1)
                } else {
                    (size_tile, &size_num, size_v0, size_f0, geom0)
                };
                let ka = knob_pt(g_a, f_a);
                let kb = knob_pt(g_b, f_b);
                let (pa, _) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, ka, 10 * MS), make_spec(tile_a, num_a, v_a, f_a, g_a, ka), false, &[], &loc).unwrap();
                assert_eq!(state.preview_tile(), Some(tile_a.id));
                let (pb, _) = state.begin_event(&ev(t2, ctk::PointerPhase::Down, kb, 20 * MS), make_spec(tile_b, num_b, v_b, f_b, g_b, kb), false, &[], &loc).unwrap();
                assert_eq!(state.preview_tile(), Some(tile_b.id));
                assert!(state.was_overlapped(pa) && state.was_overlapped(pb));

                let ma = [ka[0], ka[1] - 32.0];
                let mb = [kb[0], kb[1] - 32.0];
                assert!(matches!(state.move_pointer(pa, ma), BrushSliderEvent::Updated { dragged: true, commit: false, .. }));
                assert_eq!(state.preview_tile(), Some(tile_a.id));
                assert!(matches!(state.move_pointer(pb, mb), BrushSliderEvent::Updated { dragged: true, commit: false, .. }));
                assert_eq!(state.preview_tile(), Some(tile_b.id));

                let (first_lift, second_lift, lift_pos, survive_tile, survive_pos) = if lift_second_first {
                    (pb, pa, [mb[0], mb[1] - 4.0], tile_a, [ma[0], ma[1] - 18.0])
                } else {
                    (pa, pb, [ma[0], ma[1] - 4.0], tile_b, [mb[0], mb[1] - 18.0])
                };
                assert!(matches!(state.release(first_lift, lift_pos, false), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
                assert_eq!(state.preview_tile(), Some(survive_tile.id), "first_is_size={first_is_size} lift_second_first={lift_second_first}: release restores survivor card");
                assert!(matches!(state.move_pointer(second_lift, survive_pos), BrushSliderEvent::Updated { commit: false, dragged: true, .. }));
                assert_eq!(state.preview_tile(), Some(survive_tile.id));
                assert!(matches!(state.release(second_lift, survive_pos, false), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
                assert_eq!(state.preview_tile(), None);
            }
        }

        {
            let mut state = BrushSliderState::<u32>::new();
            let k0 = knob_pt(geom0, size_f0);
            let k1 = knob_pt(geom1, str_f0);
            let bm_val = 120.0_f32;
            let bm_pt = point_for_val(geom0, &size_num, bm_val);
            let (p0, ev0) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, bm_pt, 10 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, bm_pt), true, &[bm_val], &loc).unwrap();
            assert_eq!(ev0, BrushSliderEvent::None);
            assert!(state.is_picking());
            assert!(!state.is_contact_on(0));
            assert!(state.begin_event(&ev(t2, ctk::PointerPhase::Down, k0, 15 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), true, &[bm_val], &loc).is_none());
            assert!(state.begin_event(&ev(t3, ctk::PointerPhase::Down, bm_pt, 18 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, bm_pt), true, &[bm_val], &loc).is_none());
            let (p1, _) = state.begin_event(&ev(t2, ctk::PointerPhase::Down, k1, 20 * MS), make_spec(str_tile, &str_num, str_v0, str_f0, geom1, k1), false, &[], &loc).unwrap();
            assert_eq!(state.preview_tile(), Some(1));
            assert!(matches!(state.release(p0, bm_pt, false), BrushSliderEvent::Updated { value, commit: true, dragged: false, .. } if (value - bm_val).abs() < 1e-2));
            assert_eq!(state.preview_tile(), Some(1));
            assert!(matches!(state.cancel_press(p1), BrushSliderEvent::Cancelled { .. }));
            assert_eq!(state.preview_tile(), None);
        }

        {
            let mut state = BrushSliderState::<u32>::new();
            let k0 = knob_pt(geom0, size_f0);
            let k1 = knob_pt(geom1, str_f0);
            let str_bm = 0.25_f32;
            let str_bm_pt = point_for_val(geom1, &str_num, str_bm);
            let (p0, _) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 10 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), false, &[], &loc).unwrap();
            assert!(matches!(state.move_pointer(p0, [k0[0], k0[1] - 28.0]), BrushSliderEvent::Updated { dragged: true, .. }));
            assert!(state.begin_event(&ev(t3, ctk::PointerPhase::Down, k0, 14 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), false, &[], &loc).is_none());
            let (p1, ev1) = state.begin_event(&ev(t2, ctk::PointerPhase::Down, str_bm_pt, 18 * MS), make_spec(str_tile, &str_num, str_v0, str_f0, geom1, str_bm_pt), true, &[str_bm], &loc).unwrap();
            assert_eq!(ev1, BrushSliderEvent::None);
            assert_eq!(state.preview_tile(), Some(0));
            assert!(matches!(state.release(p1, str_bm_pt, false), BrushSliderEvent::Updated { value, commit: true, dragged: false, .. } if (value - str_bm).abs() < 1e-2));
            assert_eq!(state.preview_tile(), Some(0));
            assert!(matches!(state.release(p0, [k0[0], k0[1] - 36.0], false), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
            assert_eq!(state.preview_tile(), None);

            let t0 = point_for_val(geom0, &size_num, 120.0);
            let t1_pt = point_for_val(geom1, &str_num, 0.25);
            for lift_size_first in [true, false] {
                let (ps, evs) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, t0, 50 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, t0), false, &[], &loc).unwrap();
                assert!(matches!(evs, BrushSliderEvent::Updated { commit: false, dragged: false, .. }));
                assert_eq!(state.preview_tile(), None);
                let (pf, evf) = state.begin_event(&ev(t2, ctk::PointerPhase::Down, t1_pt, 55 * MS), make_spec(str_tile, &str_num, str_v0, str_f0, geom1, t1_pt), false, &[], &loc).unwrap();
                assert!(matches!(evf, BrushSliderEvent::Updated { commit: false, dragged: false, .. }));
                assert_eq!(state.preview_tile(), None);
                if lift_size_first {
                    assert!(matches!(state.release(ps, t0, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), None);
                    assert!(matches!(state.release(pf, t1_pt, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), None);
                } else {
                    assert!(matches!(state.release(pf, t1_pt, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), None);
                    assert!(matches!(state.release(ps, t0, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), None);
                }
            }

            for lift_size_first in [true, false] {
                let (ps, _) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 70 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), false, &[], &loc).unwrap();
                assert!(matches!(state.move_pointer(ps, [k0[0], k0[1] - 28.0]), BrushSliderEvent::Updated { dragged: true, .. }));
                assert_eq!(state.preview_tile(), Some(0));
                let (pf, evf) = state.begin_event(&ev(t2, ctk::PointerPhase::Down, t1_pt, 75 * MS), make_spec(str_tile, &str_num, str_v0, str_f0, geom1, t1_pt), false, &[], &loc).unwrap();
                assert!(matches!(evf, BrushSliderEvent::Updated { commit: false, dragged: false, .. }));
                assert_eq!(state.preview_tile(), Some(0));
                if lift_size_first {
                    assert!(matches!(state.release(ps, [k0[0], k0[1] - 28.0], false), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
                    assert_eq!(state.preview_tile(), None);
                    assert!(matches!(state.release(pf, t1_pt, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), None);
                } else {
                    assert!(matches!(state.release(pf, t1_pt, false), BrushSliderEvent::Updated { commit: true, dragged: false, .. }));
                    assert_eq!(state.preview_tile(), Some(0));
                    assert!(matches!(state.release(ps, [k0[0], k0[1] - 28.0], false), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
                    assert_eq!(state.preview_tile(), None);
                }
            }

            let (p_open, _) = state.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 100 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), false, &[], &loc).unwrap();
            assert_eq!(state.release(p_open, k0, false), BrushSliderEvent::None);
            assert_eq!(state.preview_tile(), Some(0));
            state.preview_swipe.painted_side.set(Some(Edge::Left));
            let swipe_move = ev(t1, ctk::PointerPhase::Move, [64.0, 200.0], 120 * MS);
            let claim = ctk::SwipeClaimStart { origin: [80.0, 200.0], lane: ctk::ContactLane::of(t1), device_ns: 110 * MS, now_ns: 110 * MS };
            assert!(state.begin_preview_swipe(claim, &swipe_move, false));
            assert!(state.begin_event(&ev(t2, ctk::PointerPhase::Down, k0, 125 * MS), make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), false, &[], &loc).is_none());
            assert!(state.begin_event(&ev(t2, ctk::PointerPhase::Down, k1, 130 * MS), make_spec(str_tile, &str_num, str_v0, str_f0, geom1, k1), false, &[], &loc).is_none());
        }

        {
            let mut ctrl = PhoneEdgeSliderController::<u32>::new();
            let k0 = knob_pt(geom0, size_f0);
            let k1 = knob_pt(geom1, str_f0);
            let second_tap = ctk::SecondTap { at: k0, reach: 40.0, within_ns: 300 * MS };

            let (p_open, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 10 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert_eq!(ctrl.release(p_open, k0, false, Some(second_tap), 20 * MS, true), BrushSliderEvent::None);
            assert!(ctrl.has_open_preview() && ctrl.is_open(0) && !ctrl.is_open(1));

            let (p_close, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 40 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert_eq!(ctrl.release(p_close, k0, false, Some(second_tap), 50 * MS, true), BrushSliderEvent::None);
            assert!(ctrl.second_tap().is_some() && ctrl.wake_at_ns().is_some());

            let (p_reset, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 70 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert!(matches!(ctrl.release(p_reset, k0, true, Some(second_tap), 80 * MS, true), BrushSliderEvent::Reset { .. }));

            let (p_open2, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 500 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert_eq!(ctrl.release(p_open2, k0, false, Some(second_tap), 510 * MS, true), BrushSliderEvent::None);
            let (p_close2, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 530 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert_eq!(ctrl.release(p_close2, k0, false, Some(second_tap), 540 * MS, true), BrushSliderEvent::None);
            assert!(ctrl.second_tap().is_some());

            let (pa, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 560 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            assert!(ctrl.takes_open_presses(0) && !ctrl.has_open_preview() && ctrl.wake_at_ns().is_none());
            let (pb, _) = ctrl.begin_event(&ev(t2, ctk::PointerPhase::Down, k1, 565 * MS), 1, true, make_spec(str_tile, &str_num, str_v0, str_f0, geom1, k1), &[], &loc, true).unwrap();
            assert!(ctrl.second_tap().is_none() && ctrl.wake_at_ns().is_none());
            assert!(ctrl.takes_open_presses(0) && ctrl.takes_open_presses(1));
            assert!(!ctrl.has_open_preview());
            assert_eq!(ctrl.slider().preview_tile(), Some(1));

            assert_eq!(ctrl.release(pa, k0, true, Some(second_tap), 575 * MS, true), BrushSliderEvent::None);
            assert!(ctrl.second_tap().is_none() && ctrl.slider().preview_tile() == Some(1));
            let second_tap_b = ctk::SecondTap { at: k1, reach: 40.0, within_ns: 300 * MS };
            assert_eq!(ctrl.release(pb, k1, true, Some(second_tap_b), 585 * MS, true), BrushSliderEvent::None);
            assert!(ctrl.second_tap().is_none() && ctrl.wake_at_ns().is_none());

            let (pa2, _) = ctrl.begin_event(&ev(t1, ctk::PointerPhase::Down, k0, 900 * MS), 0, true, make_spec(size_tile, &size_num, size_v0, size_f0, geom0, k0), &[], &loc, true).unwrap();
            let (pb2, _) = ctrl.begin_event(&ev(t2, ctk::PointerPhase::Down, k1, 910 * MS), 1, true, make_spec(str_tile, &str_num, str_v0, str_f0, geom1, k1), &[], &loc, true).unwrap();
            assert_eq!(ctrl.slider().preview_tile(), Some(1));
            assert!(matches!(ctrl.cancel_press(pb2, 920 * MS, true), BrushSliderEvent::Cancelled { .. }));
            assert_eq!(ctrl.slider().preview_tile(), Some(0));
            assert!(ctrl.is_open(0) && !ctrl.is_open(1));
            assert!(matches!(ctrl.move_pointer(pa2, [k0[0], k0[1] - 28.0]), BrushSliderEvent::Updated { dragged: true, .. }));
            assert!(matches!(ctrl.release(pa2, [k0[0], k0[1] - 28.0], false, None, 930 * MS, true), BrushSliderEvent::Updated { commit: true, dragged: true, .. }));
            assert_eq!(ctrl.slider().preview_tile(), None);
        }
    }
}
