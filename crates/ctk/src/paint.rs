use std::cell::RefCell;
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Node, NodeId};
use ctk_scene::{
    ClipId, ClipNode, ClipShape, Color, CornerCurve, CursorIcon, CustomDraw, DrawCmd, EffectId, FillQuad, FillStyle,
    FontFamilyKind, GlassContrast, GlassMode, IconId, PolylineVertex, Radii, Rect, ScrollId, ScrollNode,
    ShadowCutout, ShapeKind, Size, StrokeAlign, SyncedScrollOffset, TextAlign, TextMeasureRequest,
    TextRun, TextTruncate, TextWrap, TransformId,
};

use crate::a11y::FocusPriority;
use crate::anim::Transition;
use crate::focus::FocusEntry;
use crate::hit::in_scroll_hit_range;
use crate::interaction::Interaction;
use crate::layout::ScrollExtent;
use crate::mount::{MountId, MountRegistry};
use crate::retained::{PaintPosition, PaintedSurface, SubtreeBuilder, SubtreeTransform};
use crate::style::motion::{RingShape, TransitionResolver};
use crate::style::{
    Border, BoxShadow, CachedTextMeasurer, FocusRing, GlassSurfaceStyle, ScrollbarCatalog, Shadow,
    SurfaceTone, TypeStyle, with_shared_measurer,
};
use crate::tree::{StableTransformPool, hash_key};
use crate::widget::scrollbar::Scrollbar;
use crate::widget::slider::slider_thumb_offset;

const COLOR_BITS: u8 = 0b11;
const FOCUS_RING_BIT: u8 = 0b100;

fn contact_pressed(state: Interaction) -> Interaction {
    state.with(Interaction::PRESSED, state.is_pressed() || (state.is_contacted() && !state.is_disabled()))
}

fn interactive_transition_bits(state: Interaction) -> u8 {
    u8::from(state.is_hovered()) | (u8::from(state.is_pressed()) << 1) | (u8::from(state.is_focus_visible()) << 2)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ControlSlot { key: u64, bits: u8, filled: bool, ring: Option<f32> }

impl ControlSlot {
    const fn new(key: u64, bits: u8) -> Self { Self { key, bits, filled: false, ring: None } }
}

#[derive(Clone, Copy, Debug)]
pub struct SteerScope(Option<crate::hit::HitSteer>);

#[derive(Clone, Copy, Debug)]
pub struct PopupScope(Option<crate::hit::SurfaceSlot>, Option<crate::hit::HitSteer>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveScroll { pub scroll_id: ScrollId, pub viewport: Rect, pub offset: f32, pub axis: contact_gestures::Axis }

impl ActiveScroll {
    pub fn shown(&self, rect: Rect) -> Rect {
        let [dx, dy] = self.axis.vector(-self.offset);
        rect.translate(dx, dy)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollSpec<K> {
    pub key: K, pub viewport: Rect, pub content_height: f32, pub offset_y: f32, pub axis: contact_gestures::Axis,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollScope {
    pub scroll_id: ScrollId, pub transform: TransformId, pub clip: ClipId,
    pub offset_y: f32, pub max_scroll_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitParent(Option<usize>, Option<(usize, Rect)>);

#[must_use]
pub struct HitContainer { index: Option<usize>, previous: HitParent }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollGuard {
    pub scope: ScrollScope,
    previous_hit_parent: Option<usize>,
    prev_tx: TransformId, prev_clip: Option<ClipId>, prev_scroll: Option<ActiveScroll>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingArcSpec {
    pub center: [f32; 2], pub radius: f32, pub thickness: f32,
    pub start_angle: f32, pub sweep_angle: f32,
    pub round_caps: bool, pub align: StrokeAlign, pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassArcSpec {
    pub center: [f32; 2], pub radius: f32, pub thickness: f32,
    pub start_angle: f32, pub sweep_angle: f32,
    pub round_caps: bool, pub align: StrokeAlign, pub tint: Color, pub contrast: Option<crate::style::ContrastFill>, pub mode: GlassMode,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassRailSpec {
    pub rect: Rect,
    pub center_x: f32,
    pub travel_y: [f32; 2],
    pub thumb_half_extents: [f32; 2],
    pub scale: f32,
    pub tapered: bool,
    pub thumb_transform: TransformId,
}

pub struct RetainedLayerScope(ctk_scene::RetainedLayer);

#[derive(Clone, Debug, PartialEq)]
pub struct PaintedRegion {
    commands: Vec<DrawCmd>, clips: Vec<ClipNode>, effects: Vec<(EffectId, f32)>, transforms: Vec<SubtreeTransform>,
    base: TransformId, effect: EffectId, pub(crate) pane: Rect,
}

pub struct OverlayScope {
    previous_hit_parent: Option<usize>,
    start: PaintPosition,
    clip: Option<ClipId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionStandIn {
    None,
    Texture { id: u64, uv: [f32; 4], tint: Color },
    Placeholder { fill: Color, radii: Radii },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionContent<T>(Option<T>);

impl<T> MotionContent<T> {
    pub fn into_live(self) -> Option<T> { self.0 }
    pub fn live(&self) -> Option<&T> { self.0.as_ref() }
    pub fn is_stand_in(&self) -> bool { self.0.is_none() }
}

pub struct PaintCtx<'a, T = (), O = ()> {
    pub(crate) out: &'a mut SubtreeBuilder<T, O>,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
    pub tone: SurfaceTone,
    pub interactive: bool,
    surface_moving: bool,
    scroll: Option<ActiveScroll>,
    measurer: Option<&'a RefCell<CachedTextMeasurer>>,
    mounts: Option<&'a MountRegistry<O>>,
    transitions: Option<&'a (dyn TransitionResolver + 'a)>,
    now_ns: u64,
    last_control_key: Option<ControlSlot>,
    focus_scope: (crate::FocusScopeId, crate::FocusScopeKind),
    entering: bool,
    surface_scale: f32,
    offscreen: bool,
}

#[derive(Clone, Copy)]
pub enum MountedFocus { None, Button, Numeric, NumericText, Text }

#[derive(Clone, Debug, PartialEq)]
pub enum MountedHitShape { Rect, Circle, Shaped(ShapeKind, Radii), Mask(ctk_scene::HitMask) }

pub struct MountedControlSpec {
    pub node: NodeId,
    pub cursor: CursorIcon,
    pub focus: MountedFocus,
}
pub struct MountedControl {
    pub hit: crate::LocalHit,
    pub spec: MountedControlSpec,
    pub shape: MountedHitShape,
}
impl MountedControl {
    pub fn bind<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, rect: Rect, clip: Rect) -> Option<Rect> {
        let keep_focus = ctx.keeps_unhit_focus(self.spec.focus, self.spec.node);
        if keep_focus {
            self.spec.focus.register_in_rect(ctx, owner, self.hit, self.spec.node, Some(rect));
        }
        let world = match self.shape {
            MountedHitShape::Mask(mask) => ctx.masked_hit(rect, mask, self.spec.cursor, self.hit),
            MountedHitShape::Circle => ctx.circle_hit_cursor(rect, self.spec.cursor, self.hit),
            MountedHitShape::Shaped(shape, radii) => ctx.shaped_hit(rect, shape, radii, self.spec.cursor, self.hit),
            MountedHitShape::Rect => ctx.hit_cursor(rect, self.spec.cursor, self.hit),
        }?;
        if world.intersect(clip).is_empty() { return None; }
        if !keep_focus {
            self.spec.focus.register_in_rect(ctx, owner, self.hit, self.spec.node, Some(rect));
        }
        Some(world)
    }
}
impl MountedFocus {
    pub const fn takes_text(self) -> bool { matches!(self, Self::Text | Self::NumericText) }
    pub fn control(self, node: NodeId, cursor: CursorIcon) -> MountedControlSpec { MountedControlSpec { node, cursor, focus: self } }
    pub fn register<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, hit: crate::LocalHit, node: NodeId) {
        self.register_in_rect(ctx, owner, hit, node, None);
    }
    pub fn register_in_rect<O: Copy + Eq + Hash>(
        self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, hit: crate::LocalHit, node: NodeId, rect: Option<Rect>,
    ) {
        if matches!(self, Self::None) { return; }
        let scroll_reveal = rect.zip(ctx.scroll).and_then(|(r, sc)| {
            ctx.out.scrolls.get(sc.scroll_id).map(|node| {
                let start = sc.axis.along([r.x - sc.viewport.x, r.y - sc.viewport.y]);
                let size = sc.axis.along([r.width, r.height]);
                (node.transform, start.floor() as i32, size.ceil() as i32)
            })
        });
        ctx.register_focus_owned(FocusEntry {
            node, mount: hit.mount, part_key: hit.part_key, scope: ctx.focus_scope.0,
            takes_text: self.takes_text(),
            takes_space: matches!(self, Self::Text | Self::Button),
            scroll_reveal,
        }, owner);
    }
}

#[derive(Clone, Copy)]
pub struct MountedButton {
    pub hit: crate::LocalHit,
    pub node: NodeId,
    pub enabled: bool,
}

pub enum ButtonParent<'a> {
    Node(NodeId),
    Children(&'a mut Vec<NodeId>),
}

impl MountedButton {
    pub fn bind<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, rect: Rect,
        parent: ButtonParent<'_>, make_node: impl FnOnce() -> Node) -> Interaction
    {
        self.bind_owned(ctx, owner, owner, Some(self.node), rect, parent, make_node)
    }

    pub fn bind_with_focus_owner<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, focus_owner: O, rect: Rect,
        parent: ButtonParent<'_>, make_node: impl FnOnce() -> Node) -> Interaction
    {
        self.bind_owned(ctx, owner, focus_owner, None, rect, parent, make_node)
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_owned<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, focus_owner: O, focus_node: Option<NodeId>,
        rect: Rect, parent: ButtonParent<'_>, make_node: impl FnOnce() -> Node) -> Interaction
    {
        if !ctx.interactive { return ctx.interaction_for_owned(&owner, &self.hit, focus_node); }
        ctx.with_hit_owner(owner, |ctx| {
            if ctx.scroll.is_some() { ctx.hit(rect, self.hit); } else { ctx.hit_unconditional(rect, self.hit); }
        });
        self.finish_bind(ctx, owner, focus_owner, focus_node, rect, parent, make_node)
    }

    pub fn bind_split<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, touch_rect: Rect, non_touch_rect: Rect,
        parent: ButtonParent<'_>, make_node: impl FnOnce() -> Node) -> Interaction
    {
        if !ctx.interactive { return ctx.interaction_for_owned(&owner, &self.hit, Some(self.node)); }
        ctx.with_hit_owner(owner, |ctx| {
            if !touch_rect.is_empty() { ctx.hit_touch_only(touch_rect, self.hit); }
            if !non_touch_rect.is_empty() { ctx.hit_non_touch(non_touch_rect, self.hit); }
        });
        self.finish_bind(ctx, owner, owner, Some(self.node), touch_rect, parent, make_node)
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_bind<O: Copy + Eq + Hash>(self, ctx: &mut PaintCtx<'_, crate::LocalHit, O>, owner: O, focus_owner: O,
        interaction_node: Option<NodeId>, rect: Rect, parent: ButtonParent<'_>, make_node: impl FnOnce() -> Node) -> Interaction
    {
        if self.enabled { MountedFocus::Button.register(ctx, focus_owner, self.hit, self.node); }
        let state = ctx.interaction_for_owned(&owner, &self.hit, interaction_node);
        if !ctx.declares_a11y() { return state; }
        let parent = match parent {
            ButtonParent::Node(parent) => Some(parent),
            ButtonParent::Children(children) => {
                if children.contains(&self.node) { return state; }
                children.push(self.node);
                None
            }
        };
        let clip = ctx.active_scroll().map_or(rect, |scroll| scroll.viewport);
        ctx.a11y_owned_scrolled(parent, self.node, owner, rect, clip, || {
            let mut node = make_node();
            crate::a11y::set_click_enabled(&mut node, self.enabled);
            node
        });
        state
    }
}

impl<'a, T, O> PaintCtx<'a, T, O> {
    pub fn from_builder(out: &'a mut SubtreeBuilder<T, O>) -> Self {
        Self {
            out, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            tone: SurfaceTone::Opaque, interactive: true, surface_moving: false,
            scroll: None, measurer: None, mounts: None,
            transitions: None, now_ns: 0, last_control_key: None, focus_scope: (crate::FocusScopeId::ROOT, crate::FocusScopeKind::Root), entering: false, surface_scale: 1.0, offscreen: false,
        }
    }

    pub fn corner_curve(&self) -> CornerCurve { self.out.hits.corner_curve() }

    pub fn with_measurer(mut self, measurer: &'a RefCell<CachedTextMeasurer>) -> Self {
        self.measurer = Some(measurer);
        self
    }

    pub(crate) fn with_mounts(mut self, mounts: &'a MountRegistry<O>) -> Self {
        self.mounts = Some(mounts);
        self
    }

    pub(crate) fn with_transitions(
        mut self, transitions: &'a (dyn TransitionResolver + 'a), now_ns: u64,
    ) -> Self {
        self.transitions = Some(transitions);
        self.now_ns = now_ns;
        self
    }

    pub fn mount_id(&self, key: &O) -> Option<MountId>
    where
        O: Eq + Hash + Clone,
    {
        self.mounts.and_then(|m| m.get(key))
    }

    pub fn reborrow(&mut self) -> PaintCtx<'_, T, O> {
        PaintCtx {
            out: self.out, transform: self.transform, clip: self.clip, effect: self.effect,
            tone: self.tone, interactive: self.interactive, surface_moving: self.surface_moving,
            scroll: self.scroll, measurer: self.measurer, mounts: self.mounts,
            transitions: self.transitions, now_ns: self.now_ns, last_control_key: None,
            focus_scope: self.focus_scope, entering: self.entering, surface_scale: self.surface_scale, offscreen: self.offscreen,
        }
    }

    pub fn surface_scale(&self) -> f32 { self.surface_scale }
    pub fn device_scale(&self) -> f32 { self.out.list.scale }
    pub fn in_popover_scroll(&self) -> bool { self.focus_scope.1 == crate::FocusScopeKind::Popover && self.scroll.is_some() }
    pub fn focused_node(&mut self) -> Option<NodeId> { self.out.focused_node() }
    pub fn keeps_unhit_focus(&mut self, focus: MountedFocus, node: NodeId) -> bool {
        self.offscreen || self.in_popover_scroll() || (focus.takes_text() && self.out.focused_node() == Some(node))
    }

    pub fn offscreen<R>(&mut self, paint: impl FnOnce(&mut Self) -> R) -> R {
        let mark = self.out.mark();
        let prev_offscreen = std::mem::replace(&mut self.offscreen, true);
        let prev_transitions = self.transitions.take();
        let prev_control = self.last_control_key.take();
        let result = paint(self);
        self.out.rewind_paint(mark);
        self.offscreen = prev_offscreen;
        self.transitions = prev_transitions;
        self.last_control_key = prev_control;
        result
    }
    pub fn scrolled_out(&self, rect: Rect) -> bool {
        self.interactive && self.scroll.is_some_and(|sc| sc.shown(rect).intersect(sc.viewport).is_empty())
    }

    pub fn measure_text(&self, text: &str, style: TypeStyle, max_width: Option<f32>) -> Size {
        let req = TextMeasureRequest::new(text, style.into()).with_max_width(max_width);
        self.measure_styled_text(req)
    }

    pub fn measure_styled_text(&self, req: TextMeasureRequest<'_>) -> Size {
        match self.measurer {
            Some(cell) => cell.borrow_mut().measure(req),
            None => with_shared_measurer(|m| m.measure(req)),
        }
    }

    pub fn register_focus(&mut self, entry: FocusEntry) {
        if self.interactive {
            self.out.push_focus_entry(entry);
        }
    }

    pub fn register_focus_owned(&mut self, entry: FocusEntry, owner: O) {
        if self.interactive {
            self.out.push_focus_entry_owned(entry, owner);
        }
    }

    pub fn corner_dot(&mut self, tile: Rect, color: Color) {
        let [side, inset] = [8.0, 7.0].map(|part| (tile.height / part).round());
        self.declare(Rect::new(tile.max_x() - inset - side, tile.y + inset, side, side)).circle().fill(color).finish();
    }

    pub fn active_scroll(&self) -> Option<ActiveScroll> { self.scroll }
    pub fn scroll_y(&self) -> f32 { self.scroll.map_or(0.0, |s| s.axis.vector(s.offset)[1]) }
    pub fn declares_a11y(&self) -> bool { self.out.declares_a11y() }

    pub fn interaction_for(&mut self, target: &T, node: Option<NodeId>) -> Interaction
    where
        T: PartialEq + Hash,
    {
        let state = self.out.interaction_for(target, node);
        self.last_control_key = Some(ControlSlot::new(
            hash_key((1u8, target, node.map(|n| n.0))),
            interactive_transition_bits(state),
        ));
        state
    }

    pub fn interaction_for_owned(
        &mut self, owner: &O, target: &T, node: Option<NodeId>,
    ) -> Interaction
    where
        O: PartialEq + Hash,
        T: PartialEq + Hash,
    {
        let state = self.out.interaction_for_owned(owner, target, node);
        self.last_control_key = Some(ControlSlot::new(
            hash_key((2u8, owner, target, node.map(|n| n.0))),
            interactive_transition_bits(state),
        ));
        state
    }

    pub fn interaction_for_node(&mut self, node: NodeId) -> Interaction {
        let state = self.out.interaction_for_node(node);
        self.last_control_key = Some(ControlSlot::new(
            hash_key((3u8, node.0)),
            interactive_transition_bits(state),
        ));
        state
    }

    pub fn visible_focus_node(&mut self) -> Option<NodeId> {
        self.out.visible_focus_node()
    }

    pub fn set_transition_key(&mut self, key: u64, state: Interaction) {
        self.last_control_key = Some(ControlSlot::new(key, interactive_transition_bits(state)));
    }

    pub fn transition_fill(&mut self, target: Color, transition: Option<Transition>) -> Color {
        let (Some(transitions), Some(slot)) = (self.transitions, self.last_control_key.filter(|slot| !slot.filled)) else {
            return target;
        };
        self.out.mark_used_interaction();
        let visible = slot.bits & FOCUS_RING_BIT != 0;
        let (ring, shape) = transitions.resolve_ring(slot.key, visible, transition, self.now_ns);
        if let Some(shape) = shape.filter(|_| !visible && ring > 0.0) {
            self.declare(shape.rect).radii(shape.radii).shape(shape.shape).focus_ring(Some(shape.faded(ring))).finish();
        }
        self.last_control_key = Some(ControlSlot { filled: true, ring: Some(ring), ..slot });
        transitions.resolve(slot.key, slot.bits & COLOR_BITS, target, transition, self.now_ns)
    }

    fn take_ring(&mut self, ring: FocusRing, rect: Rect, radii: Radii, shape: ShapeKind) -> FocusRing {
        let (Some(transitions), Some(slot)) = (self.transitions, self.last_control_key.as_mut()) else { return ring };
        let Some(progress) = slot.ring.take() else { return ring };
        let remembered = RingShape { ring, rect, radii, shape };
        transitions.remember_ring(slot.key, remembered);
        remembered.faded(progress)
    }

    pub fn transition_control_value(&mut self, part: impl Hash, target: f32, transition: Option<Transition>) -> f32 {
        let Some(slot) = self.last_control_key else { return target };
        self.transition_value((slot.key, part), target, transition)
    }

    pub fn transition_value(&mut self, key: impl Hash, target: f32, transition: Option<Transition>) -> f32 {
        self.resolve_value(key, None, target, transition)
    }

    pub fn current_value(&self, key: impl Hash, target: f32) -> f32 {
        self.transitions.map_or(target, |transitions| transitions.current_value(hash_key(("value", key)), target, self.now_ns))
    }

    pub fn settle_value(&mut self, key: impl Hash, target: f32, held: bool, spring: crate::SpringParams) -> f32 {
        let Some(transitions) = self.transitions else { return target };
        self.out.mark_used_interaction();
        transitions.resolve_settle(hash_key(("settle", key)), target, held, spring, self.now_ns)
    }

    pub fn present_settle(&mut self, key: impl Hash, settle: crate::DragSettle) -> f32 {
        let Some(transitions) = self.transitions else { return settle.sample(self.now_ns) };
        self.out.mark_used_interaction();
        transitions.present_settle(hash_key(("settle", key)), settle, self.now_ns)
    }

    pub fn restart_value(&mut self, key: impl Hash, from: f32, target: f32, transition: Option<Transition>) -> f32 {
        self.resolve_value(key, Some(from), target, transition)
    }

    fn resolve_value(&mut self, key: impl Hash, initial: Option<f32>, target: f32, transition: Option<Transition>) -> f32 {
        let Some(transitions) = self.transitions else { return target };
        self.out.mark_used_interaction();
        transitions.resolve_value(hash_key(("value", key)), initial, target, transition, self.now_ns)
    }

    pub fn in_motion(&self) -> bool { self.entering }

    pub(crate) fn set_entering(&mut self, entering: bool) -> bool {
        std::mem::replace(&mut self.entering, entering)
    }

    pub fn reduced_motion(&self) -> bool { self.transitions.is_some_and(|transitions| transitions.reduced_motion()) }

    pub fn now_ns(&self) -> u64 { self.now_ns }

    pub fn alloc_effect(&mut self, opacity: f32) -> EffectId {
        let effect = EffectId::local(self.out.effects.len());
        self.out.effects.push((self.effect, opacity.clamp(0.0, 1.0)));
        effect
    }

    pub fn declare_translation(&mut self, decl: crate::DeclaredTranslation) {
        self.out.declared_translations.push((self.clip, decl));
    }

    pub fn declare_settle_translation(&mut self, decl: crate::DeclaredSettleTranslation) {
        self.out.declared_settle_translations.push((self.clip, decl));
    }

    pub fn declare_live_translation(&mut self, decl: crate::DeclaredLiveTranslation) {
        self.out.declared_live_translations.push((self.clip, decl));
    }

    pub fn declare_opacity(&mut self, decl: crate::DeclaredOpacity) {
        self.out.declared_opacities.push((self.clip, decl));
    }

    pub fn animate_translation(
        &mut self,
        key: impl Hash,
        transform: TransformId,
        from: [f32; 2],
        to: [f32; 2],
        damage: Rect,
        transition: Transition,
    ) {
        self.declare_translation(crate::DeclaredTranslation {
            key: hash_key(key),
            transform,
            from,
            to,
            damage,
            transition,
            started_ns: self.now_ns,
        });
    }

    pub fn animate_opacity(
        &mut self,
        key: impl Hash,
        effect: EffectId,
        from: f32,
        to: f32,
        damage: Rect,
        transition: Transition,
    ) {
        self.declare_opacity(crate::DeclaredOpacity {
            key: hash_key(key),
            effect,
            from,
            to,
            damage,
            transition,
            started_ns: self.now_ns,
        });
    }

    pub fn with_animated_opacity<R>(
        &mut self,
        key: impl Hash,
        range: [f32; 2],
        damage: Rect,
        transition: Transition,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let effect = self.alloc_effect(if self.reduced_motion() { range[1] } else { range[0] });
        self.animate_opacity(key, effect, range[0], range[1], damage, transition);
        self.with_effect(effect, f)
    }

    pub fn with_opacity<R>(&mut self, opacity: f32, f: impl FnOnce(&mut Self) -> R) -> R {
        if opacity >= 1.0 { return f(self); }
        let effect = self.alloc_effect(opacity);
        self.with_effect(effect, f)
    }

    pub fn press_surface<R>(
        &mut self, key: impl Hash, rect: Rect, state: Interaction, style: crate::PressStyle,
        paint: impl FnOnce(&mut Self, Interaction) -> R,
    ) -> R {
        let active = state.is_contacted() && !state.is_disabled();
        let Some(transitions) = self.transitions else { return paint(self, state); };
        self.out.mark_used_interaction();
        let press_key = hash_key(("press", key));
        if self.reduced_motion() {
            transitions.resolve_press(press_key, [0.0; 2], 1.0, false, style, self.now_ns);
            return paint(self, contact_pressed(state));
        }
        let pivot = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let target = if active { style.scale_for(rect) } else { 1.0 };
        let Some(decl) = transitions.resolve_press(press_key, pivot, target, active, style, self.now_ns) else {
            return paint(self, state);
        };
        let translation = [0, 1].map(|axis| decl.pivot[axis] * (1.0 - decl.target));
        self.out.transforms.push(SubtreeTransform {
            id: decl.transform, parent: Some(self.transform), translation, scale: [decl.target, decl.target],
        });
        self.out.declared_scales.push(decl);
        self.with_transform(decl.transform, |ctx| paint(ctx, state))
    }

    pub fn unscaled_press_surface<R>(&mut self, state: Interaction, paint: impl FnOnce(&mut Self, Interaction) -> R) -> R {
        if self.transitions.is_none() { return paint(self, state); }
        self.out.mark_used_interaction();
        let state = if self.reduced_motion() { contact_pressed(state) } else { state };
        paint(self, state)
    }

    pub fn surface<R>(
        &mut self, key: impl Hash, motion: crate::SurfaceMotion, transform: TransformId, pivot: [f32; 2], f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.paint_surface(key, motion, (transform, pivot), None, false, f)
    }

    pub fn popover_surface<R>(
        &mut self, key: impl Hash, motion: crate::SurfaceMotion, transform: TransformId, pivot: [f32; 2], f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.paint_surface(key, motion, (transform, pivot), None, true, f)
    }

    pub(crate) fn surface_with_exit<R>(
        &mut self, key: impl Hash, motion: crate::SurfaceMotion, transform: TransformId, pivot: [f32; 2],
        exit: Option<crate::retained::SurfaceExit>, f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.paint_surface(key, motion, (transform, pivot), exit, false, f)
    }

    fn paint_surface<R>(
        &mut self, key: impl Hash, motion: crate::SurfaceMotion, (transform, pivot): (TransformId, [f32; 2]),
        exit: Option<crate::retained::SurfaceExit>, transform_input: bool, f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let key = hash_key(("surface", key));
        let frame = self.transitions.map_or(crate::SurfaceFrame::SETTLED, |transitions| {
            self.out.mark_used_interaction();
            let from = if self.entering { crate::SurfaceFrame::SETTLED } else { motion.from };
            transitions.resolve_surface(key, crate::SurfaceMotion { from, ..motion }, self.now_ns)
        });
        let (start, base, base_effect) = (self.out.list.commands.len(), self.transform, self.effect);
        let result = if frame == crate::SurfaceFrame::SETTLED { f(self) } else {
            let moved = frame.scale != 1.0 || frame.offset != [0.0; 2];
            let (hit_start, a11y_start) = (self.out.hits.len(), self.out.a11y_len());
            let (hit_tr_start, a11y_tr_start) = (self.out.hit_transforms.len(), self.out.a11y_transforms.len());
            let prev_scale = self.surface_scale;
            let surface_tx = moved.then(|| {
                let (translation, scale) = frame.transform(pivot);
                self.out.transforms.push(SubtreeTransform { id: transform, parent: Some(self.transform), translation, scale });
                if transform_input { self.surface_scale *= scale[0]; }
                (translation, scale[0])
            });
            let entering = std::mem::replace(&mut self.entering, true);
            let result = self.with_opacity(frame.opacity, |ctx| if moved { ctx.with_transform(transform, f) } else { f(ctx) });
            self.entering = entering;
            self.surface_scale = prev_scale;
            if transform_input && let Some((translation, scale)) = surface_tx {
                self.out.hits.transform_range(hit_start..self.out.hits.len(), translation, scale);
                self.out.transform_a11y_range(a11y_start..self.out.a11y_len(), translation, scale);
                for band in self.out.hit_transforms[hit_tr_start..].iter_mut().chain(&mut self.out.a11y_transforms[a11y_tr_start..]) {
                    band.clip = band.clip.map(|clip| clip.transform(scale, translation));
                }
            }
            result
        };
        let commands = start..self.out.list.commands.len();
        if !commands.is_empty() {
            let exit = exit.unwrap_or(crate::retained::SurfaceExit::Transition { to: motion.to, transition: motion.exit });
            self.out.surfaces.push(PaintedSurface { key, commands, base, base_effect, exit, pivot });
        }
        result
    }

    pub fn set_root_transform(&mut self, id: TransformId) { self.out.set_root_transform(id); }
    pub fn set_base_rect(&mut self, rect: Rect, elevated: bool) {
        self.out.base_rect = rect;
        self.out.elevated = elevated;
    }
    pub fn record_damage(&mut self, rect: Rect) { self.out.content_damage_base.push(rect); }
    pub fn stamp_owner(&mut self, owner: O) where O: Clone { self.out.stamp_owner(owner); }
    pub fn with_hit_owner<R>(&mut self, owner: O, f: impl FnOnce(&mut Self) -> R) -> R where O: Clone {
        let start = self.out.hits.len();
        let res = f(self);
        self.out.stamp_owner_from(start, owner);
        res
    }
    pub fn stamp_hit_owners(&mut self, owner: impl Fn(&T) -> O) {
        self.out.stamp_hit_owners(owner);
    }

    pub fn push_clip(
        &mut self, parent: Option<ClipId>, rect: Rect, radii: Radii, transform: TransformId,
    ) -> ClipId {
        self.push_shaped_clip(parent, rect, radii, ShapeKind::Squircle, transform)
    }

    pub fn push_shaped_clip(
        &mut self, parent: Option<ClipId>, rect: Rect, radii: Radii, shape: ShapeKind, transform: TransformId,
    ) -> ClipId {
        self.out.clips.push(ClipNode { parent, rect, radii, shape, transform })
    }

    pub fn hit_iter(&self) -> impl Iterator<Item = (&Rect, &T)> { self.out.hits.iter() }

    pub fn alloc_transform<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, key: K, translation: [f32; 2], scale: [f32; 2],
    ) -> TransformId {
        self.alloc_transform_with_parent(pool, key, Some(self.transform), translation, scale)
    }

    pub fn alloc_transform_with_parent<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, key: K,
        parent: Option<TransformId>, translation: [f32; 2], scale: [f32; 2],
    ) -> TransformId {
        let id = pool.id_for(key);
        self.out.transforms.push(SubtreeTransform { id, parent, translation, scale });
        id
    }

    pub fn slider_thumb<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, key: K, track: Rect, vertical: bool, fill: f32,
    ) -> TransformId {
        let offset = slider_thumb_offset(track, vertical, fill);
        self.alloc_transform(pool, key, offset, [1.0, 1.0])
    }

    pub(crate) fn command_count(&self) -> usize { self.out.list.commands.len() }

    pub(crate) fn multiply_alpha_since(&mut self, start: usize, factor: f32) {
        if factor >= 1.0 { return; }
        for cmd in &mut self.out.list.commands[start..] { cmd.multiply_alpha(factor); }
    }

    pub(crate) fn sync_list(&mut self, list: u64, entries: &[(u64, f32)]) -> Option<Vec<(u64, f32)>> {
        let transitions = self.transitions?;
        self.out.mark_used_interaction();
        transitions.sync_list(list, entries)
    }

    pub(crate) fn page_stack(&mut self, sync: crate::style::motion::PageStackSync) -> crate::style::motion::PageMemory {
        let Some(transitions) = self.transitions else { return Default::default() };
        self.out.mark_used_interaction();
        transitions.sync_page_stack(crate::style::motion::PageStackSync { now_ns: self.now_ns, ..sync })
    }

    pub(crate) fn record_page(&mut self, stack: u64, page: u64, start: usize, pane: Rect) {
        self.record_page_on(stack, page, start, self.transform, pane);
    }

    pub(crate) fn record_page_on(&mut self, stack: u64, page: u64, start: usize, base: TransformId, pane: Rect) {
        let Some(transitions) = self.transitions else { return };
        let region = PaintedRegion {
            commands: self.out.list.commands[start..].to_vec(), clips: self.out.clips.nodes().to_vec(), effects: self.out.effects.clone(),
            transforms: self.out.transforms.clone(), base, effect: self.effect, pane,
        };
        transitions.record_page(stack, page, Arc::new(region));
    }

    pub(crate) fn record_page_motion(&mut self, stack: u64, slide: crate::PageSlide) {
        if let Some(transitions) = self.transitions { transitions.record_page_motion(stack, slide); }
    }

    pub(crate) fn replay<K: Eq + Hash>(&mut self, region: &PaintedRegion, at: TransformId, pool: &StableTransformPool<K>, key: impl Fn(TransformId) -> K) {
        let mut moved = std::collections::HashMap::from([(region.base, at)]);
        for st in &region.transforms {
            let Some(parent) = st.parent.and_then(|parent| moved.get(&parent).copied()) else { continue };
            let id = pool.id_for(key(st.id));
            moved.insert(st.id, id);
            self.out.transforms.push(SubtreeTransform { id, parent: Some(parent), ..*st });
        }
        let transform = |id: TransformId| moved.get(&id).copied().unwrap_or(id);
        let mut clips: Vec<ClipId> = Vec::with_capacity(region.clips.len());
        for clip in &region.clips {
            let parent = clip.parent.and_then(|parent| clips.get(parent.index()).copied()).or(self.clip);
            clips.push(self.out.clips.push(ClipNode { parent, transform: transform(clip.transform), ..*clip }));
        }
        let (current, base) = (self.effect, self.out.effects.len());
        let effect = |id: EffectId| if id == region.effect { current } else { id.local_index().map_or(id, |index| EffectId::local(base + index)) };
        for &(parent, opacity) in &region.effects { self.out.effects.push((effect(parent), opacity)); }
        for cmd in &region.commands {
            let mut cmd = cmd.clone();
            cmd.remap_transforms(transform);
            let (_, c, e) = cmd.properties_mut();
            (*c, *e) = (c.and_then(|id| clips.get(id.index()).copied()).or(self.clip), effect(*e));
            self.out.list.push(cmd);
        }
    }

    fn paint_position(&self) -> PaintPosition {
        PaintPosition { commands: self.out.list.commands.len(), hits: self.out.hits.len(), a11y: self.out.a11y_len() }
    }

    pub fn begin_overlay(&mut self) -> OverlayScope {
        OverlayScope { start: self.paint_position(), clip: self.clip.take(), previous_hit_parent: self.out.hits.active_parent.take() }
    }

    pub fn end_overlay(&mut self, scope: OverlayScope) {
        self.clip = scope.clip;
        self.out.hits.active_parent = scope.previous_hit_parent;
        let end = self.paint_position();
        if scope.start == end { return; }
        while self.out.overlays.last().is_some_and(|r| r.start.commands >= scope.start.commands && r.start.hits >= scope.start.hits && r.start.a11y >= scope.start.a11y) {
            self.out.overlays.pop();
        }
        self.out.overlays.push(crate::retained::PaintOverlay { start: scope.start, end });
    }

    pub fn begin_steer(&mut self, steer: Option<ctk_scene::SteerTarget>) -> SteerScope {
        SteerScope(std::mem::replace(&mut self.out.hits.active_steer, steer.map(crate::hit::HitSteer::Steer)))
    }
    pub fn begin_popup_trigger(&mut self, trigger: Option<crate::PopupTrigger>) -> SteerScope {
        if let Some(t) = trigger { self.out.popup_triggers.push(t); }
        SteerScope(std::mem::replace(&mut self.out.hits.active_steer, trigger.map(crate::hit::HitSteer::Trigger)))
    }
    pub fn end_steer(&mut self, prev: SteerScope) { self.out.hits.active_steer = prev.0; }
    pub fn with_steer<R>(&mut self, steer: Option<ctk_scene::SteerTarget>, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.begin_steer(steer); let res = f(self); self.end_steer(prev); res
    }
    pub fn with_popup_trigger<R>(&mut self, trigger: Option<crate::PopupTrigger>, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.begin_popup_trigger(trigger); let res = f(self); self.end_steer(prev); res
    }
    pub fn begin_popup(&mut self, mut entry: ctk_scene::SurfaceEntry) -> PopupScope {
        let prev_surface = self.out.hits.active_surface;
        let index = self.out.popups.iter().position(|(e, _)| e.id == entry.id).unwrap_or_else(|| {
            let parent_slot = match (entry.parent, prev_surface) {
                (None, Some(slot)) => match slot.popup_index() {
                    Some(pi) => { entry.parent = self.out.popups.get(pi).map(|(e, _)| e.id); None }
                    None => Some(slot),
                },
                _ => None,
            };
            self.out.popups.push((entry, parent_slot));
            self.out.popups.len() - 1
        });
        self.out.hits.active_surface = Some(crate::hit::SurfaceSlot::popup(index));
        PopupScope(prev_surface, self.out.hits.active_steer.take())
    }
    pub fn end_popup(&mut self, prev: PopupScope) {
        (self.out.hits.active_surface, self.out.hits.active_steer) = (prev.0, prev.1);
    }
    pub fn hit_popup_outline(&mut self, outline: ctk_scene::PopupOutline, target: T) where T: Copy {
        self.hit_unconditional_shaped(outline.rect, outline.shape, outline.radii(), CursorIcon::Default, target);
        if let Some(pointer) = outline.pointer { pointer.input_rects(|rect| { self.hit_unconditional(rect, target); }); }
    }
    pub fn in_popup<R>(&mut self, entry: ctk_scene::SurfaceEntry, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.begin_popup(entry); let res = f(self); self.end_popup(prev); res
    }

    pub fn pen_surface(&mut self, rect: Rect) { self.out.pen_surfaces.push(rect); }

    pub fn translated<R>(&mut self, translation: Option<(TransformId, [f32; 2])>, f: impl FnOnce(&mut Self) -> R) -> R {
        let Some((id, offset)) = translation.filter(|(_, offset)| *offset != [0.0; 2]) else { return f(self) };
        self.out.transforms.push(SubtreeTransform { id, parent: Some(self.transform), translation: offset, scale: [1.0, 1.0] });
        self.with_transform(id, f)
    }

    pub fn with_transform<R>(&mut self, tx: TransformId, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.transform, tx);
        let res = f(self);
        self.transform = prev;
        res
    }

    pub fn with_hit_transform<R>(&mut self, tx: TransformId, f: impl FnOnce(&mut Self) -> R) -> R {
        let hit_start = self.out.hits.len();
        let res = self.with_transform(tx, f);
        if tx != TransformId::ROOT {
            self.out.record_point_transform_bands(hit_start..self.out.hits.len(), tx, None);
        }
        res
    }

    pub fn with_translated_space<K: Eq + Hash, R>(
        &mut self,
        pool: &StableTransformPool<K>,
        key: K,
        origin: [f32; 2],
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let tx = self.alloc_transform(pool, key, origin, [1.0, 1.0]);
        let (hit_start, a11y_start) = (self.out.hits.len(), self.out.a11y_len());
        let (hit_tr_start, a11y_tr_start) = (self.out.hit_transforms.len(), self.out.a11y_transforms.len());
        let (decl_tr, decl_settle, decl_live) = (
            self.out.declared_translations.len(),
            self.out.declared_settle_translations.len(),
            self.out.declared_live_translations.len(),
        );
        let result = self.with_transform(tx, f);
        if origin != [0.0, 0.0] {
            self.out.hits.transform_range(hit_start..self.out.hits.len(), origin, 1.0);
            self.out.transform_a11y_range(a11y_start..self.out.a11y_len(), origin, 1.0);
            for band in self.out.hit_transforms[hit_tr_start..].iter_mut().chain(&mut self.out.a11y_transforms[a11y_tr_start..]) {
                band.clip = band.clip.map(|clip| clip.transform(1.0, origin));
            }
            for (_, decl) in &mut self.out.declared_translations[decl_tr..] {
                decl.damage = decl.damage.translate(origin[0], origin[1]);
            }
            for (_, decl) in &mut self.out.declared_settle_translations[decl_settle..] {
                decl.damage = decl.damage.translate(origin[0], origin[1]);
            }
            for (_, decl) in &mut self.out.declared_live_translations[decl_live..] {
                decl.damage = decl.damage.translate(origin[0], origin[1]);
            }
        }
        result
    }

    pub fn with_clip<R>(&mut self, rect: Rect, radii: Radii, f: impl FnOnce(&mut Self) -> R) -> R {
        self.with_shaped_clip(rect, radii, ShapeKind::Squircle, f)
    }

    pub fn with_shaped_clip<R>(&mut self, rect: Rect, radii: Radii, shape: ShapeKind, f: impl FnOnce(&mut Self) -> R) -> R {
        let clip_id = self.push_shaped_clip(self.clip, rect, radii, shape, self.transform);
        self.with_clip_id(Some(clip_id), f)
    }

    pub fn with_live_clip<R>(&mut self, key: u64, rect: Rect, radii: Radii, f: impl FnOnce(&mut Self) -> R) -> R {
        let clip_id = self.push_shaped_clip(self.clip, rect, radii, ShapeKind::Squircle, self.transform);
        let (hit_start, a11y_start) = (self.out.hits.len(), self.out.a11y_len());
        let res = self.with_clip_id_raw(Some(clip_id), f);
        let (hit_bands, a11y_bands) = self.out.record_transform_bands(
            hit_start..self.out.hits.len(),
            a11y_start..self.out.a11y_len(),
            TransformId::ROOT,
            ClipShape { rect, radii, shape: ShapeKind::Squircle },
        );
        self.out.record_live_clip(crate::retained::DeclaredLiveClip { key, clip: clip_id, hit_bands, a11y_bands });
        res
    }

    pub(crate) fn with_clip_id_raw<R>(&mut self, clip: Option<ClipId>, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.clip, clip);
        let res = f(self);
        self.clip = prev;
        res
    }

    pub fn with_clip_id<R>(&mut self, clip: Option<ClipId>, f: impl FnOnce(&mut Self) -> R) -> R {
        let hit_start = self.out.hits.len();
        let res = self.with_clip_id_raw(clip, f);
        if self.scroll.is_none() && let Some(cid) = clip && let Some(node) = self.out.clips.get(cid).copied() && node.transform == self.transform {
            self.out.record_point_transform_bands(hit_start..self.out.hits.len(), TransformId::ROOT, Some(node.outline()));
        }
        res
    }

    pub fn begin_retained_layer(&self) -> RetainedLayerScope {
        RetainedLayerScope(ctk_scene::RetainedLayer {
            id: 0, revision: 0, start: self.out.list.commands.len(), end: 0,
            transform: self.transform, clip: self.clip, effect: self.effect,
            reserved_elevated: false,
        })
    }

    pub fn with_menu_layer<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let mut scope = self.begin_retained_layer();
        scope.0.reserved_elevated = true;
        let res = f(self);
        self.end_retained_layer(scope);
        res
    }

    pub fn end_retained_layer(&mut self, RetainedLayerScope(layer): RetainedLayerScope) {
        let end = self.out.list.commands.len();
        if end > layer.start {
            self.out.list.layers.push(ctk_scene::RetainedLayer { end, ..layer });
        }
    }

    pub fn with_effect<R>(&mut self, effect: EffectId, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.effect, effect);
        let res = f(self);
        self.effect = prev;
        res
    }

    pub fn with_tone<R>(&mut self, tone: SurfaceTone, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.tone, tone);
        let res = f(self);
        self.tone = prev;
        res
    }

    pub fn with_accessibility<R>(&mut self, enabled: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.out.set_declares_a11y(enabled && self.out.declares_a11y());
        let res = f(self);
        self.out.set_declares_a11y(prev);
        res
    }

    pub fn replace_focus_kind(&mut self, kind: crate::FocusScopeKind) -> crate::FocusScopeKind {
        std::mem::replace(&mut self.focus_scope.1, kind)
    }

    pub fn with_focus_scope<R>(&mut self, scope: crate::FocusScopeId, kind: crate::FocusScopeKind, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.focus_scope, (scope, kind));
        let res = f(self);
        self.focus_scope = prev;
        res
    }

    pub fn with_modal_focus<R>(&mut self, modal: crate::ModalFocus, f: impl FnOnce(&mut Self) -> R) -> R {
        let res = self.with_focus_scope(modal.scope, crate::FocusScopeKind::ModalDialog, f);
        self.out.declare_modal(modal);
        res
    }

    pub fn with_interactive<R>(&mut self, interactive: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.interactive, interactive);
        let res = f(self);
        self.interactive = prev;
        res
    }

    pub fn surface_in_motion(&self) -> bool { self.surface_moving }

    pub fn with_surface_motion<R>(&mut self, moving: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.surface_moving;
        self.surface_moving |= moving;
        let res = f(self);
        self.surface_moving = prev;
        res
    }

    pub fn paint_stand_in(&mut self, rect: Rect, stand_in: MotionStandIn) {
        match stand_in {
            MotionStandIn::None => {}
            MotionStandIn::Texture { id, uv, tint } => { self.declare(rect).image(id, uv, tint).finish(); }
            MotionStandIn::Placeholder { fill, radii } => { self.declare(rect).radii(radii).fill(fill).finish(); }
        }
    }

    pub fn motion_content<R>(
        &mut self,
        rect: Rect,
        stand_in: MotionStandIn,
        live: impl FnOnce(&mut Self) -> R,
    ) -> MotionContent<R> {
        if self.surface_moving {
            self.paint_stand_in(rect, stand_in);
            MotionContent(None)
        } else {
            MotionContent(Some(live(self)))
        }
    }

    pub fn begin_scroll<K: Eq + Hash>(
        &mut self,
        pool: &StableTransformPool<K>,
        spec: ScrollSpec<K>,
        viewport_target: impl FnOnce(TransformId, f32) -> T,
    ) -> ScrollGuard {
        let ScrollSpec { key, viewport, content_height, offset_y, axis } = spec;
        let content = match axis {
            contact_gestures::Axis::Vertical => Size::new(viewport.width, content_height),
            contact_gestures::Axis::Horizontal => Size::new(content_height, viewport.height),
        };
        let extent = ScrollExtent::new(Size::new(viewport.width, viewport.height), content, axis.vector(offset_y.max(0.0)));
        let (max_scroll_y, offset_y) = (axis.along(extent.max_offset), axis.along(extent.offset));
        let offset = axis.vector(offset_y);
        let parent_tx = self.transform;
        let scroll_tx = self.alloc_transform_with_parent(
            pool, key, Some(parent_tx), [-offset[0], -offset[1]], [1.0, 1.0],
        );
        let scroll_clip = self.push_clip(self.clip, viewport, Radii::ZERO, parent_tx);
        let scroll_id = self.out.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new(offset),
            content_size: extent.content,
            viewport_size: extent.viewport,
            transform: scroll_tx,
        });
        let previous_hit_parent = self.out.hits.active_parent;
        if self.interactive {
            let target = viewport_target(scroll_tx, max_scroll_y);
            self.out.hits.push_scroll_viewport_marked(viewport, scroll_id, max_scroll_y > 0.0, target);
            self.out.hits.active_parent = Some(self.out.hits.len() - 1);
        }
        let prev_tx = std::mem::replace(&mut self.transform, scroll_tx);
        let prev_clip = self.clip.replace(scroll_clip);
        let prev_scroll = self.scroll.replace(ActiveScroll { scroll_id, viewport, offset: offset_y, axis });
        let scope = ScrollScope {
            scroll_id, transform: scroll_tx, clip: scroll_clip, offset_y, max_scroll_y,
        };
        ScrollGuard { scope, prev_tx, prev_clip, prev_scroll, previous_hit_parent }
    }

    pub fn end_scroll(&mut self, guard: ScrollGuard) {
        self.transform = guard.prev_tx;
        self.clip = guard.prev_clip;
        self.scroll = guard.prev_scroll;
        self.out.hits.active_parent = guard.previous_hit_parent;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn end_scroll_with_bar<C: Copy, Th: ScrollbarCatalog<Class = C>>(
        &mut self,
        guard: ScrollGuard,
        viewport: Rect,
        outer_edge: f32,
        class: C,
        state: Interaction,
        presentation: crate::widget::ScrollbarPresentation,
        theme: &Th,
    ) -> Option<crate::widget::ScrollbarTrack> {
        let offset_y = guard.scope.offset_y;
        let content_height = viewport.height + guard.scope.max_scroll_y;
        self.end_scroll(guard);
        let style = theme.panel_scrollbar_style(class, self.tone, state);
        let gutter = (outer_edge - viewport.max_x()).max(0.);
        let area = Rect::new(viewport.x, viewport.y, viewport.width + gutter, viewport.height);
        Scrollbar { class, viewport: area, content_height, offset_y, state }.paint_styled(self, style, presentation, gutter)
    }

    pub fn with_scroll<R, K: Eq + Hash>(
        &mut self,
        pool: &StableTransformPool<K>,
        spec: ScrollSpec<K>,
        viewport_target: impl FnOnce(TransformId, f32) -> T,
        f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        let guard = self.begin_scroll(pool, spec, viewport_target);
        let res = f(self, guard.scope);
        self.end_scroll(guard);
        res
    }

    pub fn resolve_hit_rect(&self, rect: Rect) -> Option<(Rect, Option<ScrollId>)> {
        if !self.interactive { return None; }
        match self.scroll {
            Some(sc) => {
                let shown = sc.shown(rect);
                in_scroll_hit_range(shown, sc.viewport).then_some((shown, Some(sc.scroll_id)))
            }
            None => Some((rect, None)),
        }
    }

    pub fn hit(&mut self, rect: Rect, target: T) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        self.out.hits.push(world, true, sid, target);
        Some(world)
    }

    pub fn hit_touch_only(&mut self, rect: Rect, target: T) -> Option<Rect> {
        self.hit_filtered(rect, ctk_scene::HitPointerFilter::TouchOnly, target)
    }

    pub fn hit_non_touch(&mut self, rect: Rect, target: T) -> Option<Rect> {
        self.hit_filtered(rect, ctk_scene::HitPointerFilter::NonTouch, target)
    }

    fn hit_filtered(&mut self, rect: Rect, filter: ctk_scene::HitPointerFilter, target: T) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        let id = self.out.hits.push(world, true, sid, target);
        self.out.hits.set_pointer_filter(id, filter);
        Some(world)
    }

    pub fn scrollbar_hit(&mut self, track: crate::widget::ScrollbarTrack, target: T) -> Option<Rect> {
        let rect = self.hit_cursor(track.band(), CursorIcon::Default, target)?;
        self.out.hits.mark_last(crate::hit::HitTargeting::Mouse);
        Some(rect)
    }

    pub fn hit_cursor(&mut self, rect: Rect, cursor: CursorIcon, target: T) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        self.out.hits.push_cursor(world, cursor, true, sid, target);
        Some(world)
    }

    pub fn shaped_hit(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: impl Into<crate::HoverCursors>,
        target: T,
    ) -> Option<Rect> {
        self.shaped_hit_filtered(rect, shape, radii, cursor, ctk_scene::HitPointerFilter::All, target)
    }

    pub fn shaped_hit_filtered(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: impl Into<crate::HoverCursors>,
        filter: ctk_scene::HitPointerFilter,
        target: T,
    ) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        let id = self.out.hits.push_shaped(world, shape, radii, cursor, true, sid, target);
        if filter != ctk_scene::HitPointerFilter::All { self.out.hits.set_pointer_filter(id, filter); }
        Some(world)
    }

    pub fn arc_hit(&mut self, rect: Rect, arc: ctk_scene::HitArc, cursor: impl Into<crate::HoverCursors>, target: T) -> Option<Rect> {
        self.masked_hit(rect, ctk_scene::HitMask::Arc(arc), cursor, target)
    }

    pub fn masked_hit(&mut self, rect: Rect, mask: ctk_scene::HitMask, cursor: impl Into<crate::HoverCursors>, target: T) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        self.out.hits.push_masked(world, mask, cursor, sid, target);
        Some(world)
    }

    pub fn circle_hit(&mut self, rect: Rect, target: T) -> Option<Rect> {
        self.last_control_key = None;
        let (world, sid) = self.resolve_hit_rect(rect)?;
        self.out.hits.push_circle(world, true, sid, target);
        Some(world)
    }

    pub fn circle_hit_cursor(&mut self, rect: Rect, cursor: CursorIcon, target: T) -> Option<Rect> {
        self.shaped_hit(rect, ShapeKind::Circle, Radii::ZERO, cursor, target)
    }

    pub fn hit_unconditional(&mut self, rect: Rect, target: T) {
        self.last_control_key = None;
        self.out.hits.push(rect, true, None, target);
    }

    pub fn block_content(&mut self, rect: Rect, target: T) {
        self.last_control_key = None;
        self.out.hits.push(rect, true, None, target);
        self.out.hits.mark_last(crate::hit::HitTargeting::BlockContent);
    }

    pub fn block_content_shaped(&mut self, rect: Rect, shape: ShapeKind, radii: Radii, target: T) {
        self.last_control_key = None;
        self.out.hits.push_shaped(rect, shape, radii, CursorIcon::Default, true, None, target);
        self.out.hits.mark_last(crate::hit::HitTargeting::BlockContent);
    }

    pub fn window_drag_hit(&mut self, rect: Rect, target: T) {
        self.last_control_key = None;
        self.out.hits.push_window_drag(rect, target);
    }

    pub fn mark_window_part(&mut self, rect: Rect, part: ctk_scene::WindowPart) {
        self.out.hits.mark_last_window_part(rect, part);
    }

    pub fn hit_count(&self) -> usize {
        self.out.hits.len()
    }

    fn push_surface_shape(&mut self, shape: crate::hit::SurfaceShape, target: T, targeting: crate::hit::HitTargeting) -> Option<ctk_scene::NodeId> {
        self.last_control_key = None;
        if shape.rect().is_empty() { return None; }
        let id = match shape {
            crate::hit::SurfaceShape::Rect(rect) => self.out.hits.push(rect, true, None, target),
            crate::hit::SurfaceShape::Shaped { rect, shape, radii } => self.out.hits.push_shaped(rect, shape, radii, CursorIcon::Default, true, None, target),
            crate::hit::SurfaceShape::Masked { rect, mask } => self.out.hits.push_masked(rect, mask, CursorIcon::Default, None, target),
        };
        self.out.hits.mark_last(targeting);
        Some(id)
    }
    pub fn surface_body<R>(&mut self, slot: crate::hit::SurfaceSlot, shape: crate::hit::SurfaceShape, target: T, paint: impl FnOnce(&mut Self, Option<ctk_scene::NodeId>) -> R) -> R {
        self.in_surface(slot, |ctx| { let id = ctx.push_surface_shape(shape, target, crate::hit::HitTargeting::SurfaceBody); paint(ctx, id) })
    }
    pub fn in_surface<R>(&mut self, slot: crate::hit::SurfaceSlot, paint: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.out.hits.active_surface.replace(slot); let result = paint(self); self.out.hits.active_surface = prev; result
    }
    pub fn connector_hit(&mut self, shape: crate::hit::SurfaceShape, target: T) { let _ = self.push_surface_shape(shape, target, crate::hit::HitTargeting::Connector); }

    pub fn mark_exclusive_touch_from(&mut self, start: usize) {
        self.out.hits.mark_exclusive_touch_from(start);
    }

    pub fn with_exclusive_touch<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let start = self.out.hits.len();
        let result = f(self);
        self.out.hits.mark_exclusive_touch_from(start);
        result
    }

    pub fn hit_unconditional_cursor(&mut self, rect: Rect, cursor: CursorIcon, target: T) {
        self.last_control_key = None;
        self.out.hits.push_cursor(rect, cursor, true, None, target);
    }

    pub fn body_hit_cursor(&mut self, rect: Rect, cursor: CursorIcon, target: T) {
        self.hit_unconditional_cursor(rect, cursor, target);
        self.out.hits.mark_last(crate::hit::HitTargeting::SurfaceBody);
    }

    pub fn hit_unconditional_masked(&mut self, rect: Rect, mask: ctk_scene::HitMask, cursor: CursorIcon, target: T) {
        self.last_control_key = None;
        self.out.hits.push_masked(rect, mask, cursor, None, target);
    }

    pub fn hit_unconditional_shaped(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        cursor: CursorIcon,
        target: T,
    ) -> ctk_scene::NodeId {
        self.last_control_key = None;
        self.out.hits.push_shaped(rect, shape, radii, cursor, true, None, target)
    }

    pub fn begin_hit_children(&mut self, target: &T) -> HitParent where T: PartialEq {
        let previous = HitParent(self.out.hits.active_parent, self.out.hits.active_bounds);
        if let Some(parent) = self.out.hits.last_index_for(target) {
            self.out.hits.active_parent = Some(parent);
            self.out.hits.active_bounds = self.out.hits.rect_at(parent).map(|rect| (parent, rect));
        }
        previous
    }

    pub fn end_hit_children(&mut self, previous: HitParent) {
        self.out.hits.active_parent = previous.0;
        self.out.hits.active_bounds = previous.1;
    }

    pub fn begin_hit_container(&mut self, target: T) -> HitContainer {
        let previous = HitParent(self.out.hits.active_parent, self.out.hits.active_bounds);
        if !self.interactive { return HitContainer { index: None, previous }; }
        self.out.hits.push(Rect::ZERO, false, None, target);
        self.out.hits.mark_last(crate::hit::HitTargeting::Never);
        let index = self.out.hits.len() - 1;
        self.out.hits.active_parent = Some(index);
        self.out.hits.active_bounds = None;
        HitContainer { index: Some(index), previous }
    }

    pub fn begin_growing_hit_children(&mut self, target: &T) -> HitContainer where T: PartialEq {
        let previous = HitParent(self.out.hits.active_parent, self.out.hits.active_bounds);
        let index = self.out.hits.last_index_for(target);
        if let Some(index) = index {
            self.out.hits.active_parent = Some(index);
            self.out.hits.active_bounds = None;
        }
        HitContainer { index, previous }
    }

    pub fn end_hit_container(&mut self, container: HitContainer) {
        if let Some(index) = container.index { self.out.hits.close_container(index); }
        self.end_hit_children(container.previous);
    }

    pub fn with_hit_parent<R>(&mut self, parent: Option<ctk_scene::NodeId>, paint: impl FnOnce(&mut Self) -> R) -> R {
        let index = parent.and_then(|node| self.out.hits.index_of(node));
        let previous = std::mem::replace(&mut self.out.hits.active_parent, index);
        let result = paint(self);
        self.out.hits.active_parent = previous;
        result
    }

    pub fn hit_raw(&mut self, rect: Rect, scroll_id: Option<ScrollId>, target: T) {
        self.last_control_key = None;
        if self.interactive { self.out.hits.push(rect, true, scroll_id, target); }
    }

    pub fn hit_raw_cursor(
        &mut self,
        rect: Rect,
        scroll_id: Option<ScrollId>,
        cursor: CursorIcon,
        target: T,
    ) {
        self.last_control_key = None;
        if self.interactive {
            self.out.hits.push_cursor(rect, cursor, true, scroll_id, target);
        }
    }

    pub fn a11y(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        self.out.push_a11y(parent, id, node);
    }

    pub fn a11y_owned(
        &mut self, parent: Option<NodeId>, id: NodeId, owner: O, node: impl FnOnce() -> Node,
    ) {
        self.out.push_a11y_owned(parent, id, node, owner);
    }

    pub fn a11y_owned_scrolled(
        &mut self, parent: Option<NodeId>, id: NodeId, owner: O, rect: Rect, clip: Rect, node: impl FnOnce() -> Node,
    ) {
        if let Some(scroll) = self.scroll && let Some(scroll_node) = self.out.scrolls.get(scroll.scroll_id) {
            let clip = clip.intersect(scroll.viewport);
            let geometry = crate::retained::ScrollA11yBounds { transform: scroll_node.transform, rect, clip, offset_y: scroll.offset, axis: scroll.axis, scale: 1.0 };
            self.out.push_a11y_owned_scrolled(parent, id, node, owner, geometry);
        } else {
            self.a11y_owned(parent, id, owner, node);
        }
    }

    pub fn request_focus(&mut self, priority: FocusPriority, id: NodeId) {
        self.out.request_a11y_focus(priority, id);
    }

    pub fn custom(&mut self, draw: CustomDraw) { self.out.list.push(DrawCmd::Custom(draw)); }
    pub fn push_cmd(&mut self, cmd: DrawCmd) { self.out.list.push(cmd); }

    pub fn glass_surface(
        &mut self, rect: Rect, radii: Radii, shape: ShapeKind,
        style: GlassSurfaceStyle, mode: GlassMode,
    ) {
        self.declare(rect)
            .shape(shape).radii(radii).shadow(style.shadow)
            .glass_or_contrast(style.tint, style.contrast, mode).border(style.border)
            .finish();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn glass_surface_with_cutout(
        &mut self, rect: Rect, radii: Radii, shape: ShapeKind,
        style: GlassSurfaceStyle, mode: GlassMode,
        cutouts: &[ShadowCutout],
    ) {
        cutouts.iter().fold(self.declare(rect).shape(shape).radii(radii).shadow(style.shadow), |d, c| d.shadow_cutout(*c))
            .glass_or_contrast(style.tint, style.contrast, mode).border(style.border)
            .finish();
    }

    pub fn popover_glass(
        &mut self, outline: ctk_scene::PopupOutline, background_clip: ctk_scene::BackgroundClip,
        style: GlassSurfaceStyle, mode: Option<GlassMode>,
    ) {
        if style.shadow.blur_radius > 0.0 && style.shadow.color.0[3] > 0.0 {
            self.declare(outline.rect)
                .shape(outline.shape).radii(Radii::uniform(outline.radius))
                .shadow(style.shadow)
                .finish();
        }
        let (fill, contrast) = mode.map_or((style.tint, None), |mode| resolve_glass(style.tint, style.contrast, mode));
        self.out.list.push(DrawCmd::Popover {
            outline, background_clip, fill: fill.0,
            border_color: style.border.color.0, border_width: style.border.width,
            glass: mode, contrast,
            transform: self.transform, clip: self.clip, effect: self.effect,
        });
    }

    pub fn sheet_surface(
        &mut self, rect: Rect, conn_rect: Option<Rect>, radii: Radii,
        style: GlassSurfaceStyle, mode: GlassMode,
    ) -> ClipId {
        let mut outer = rect;
        if let Some(cr) = conn_rect {
            outer = outer.union(cr);
            self.declare(cr).glass(style.tint, mode).finish();
            let cutout = ShadowCutout { rect: cr, radii: Radii::ZERO, shape: ShapeKind::Squircle };
            self.glass_surface_with_cutout(
                rect, radii, ShapeKind::Squircle, style, mode, &[cutout],
            );
        } else {
            self.glass_surface(rect, radii, ShapeKind::Squircle, style, mode);
        }
        self.set_base_rect(outer, true);
        self.push_clip(self.clip, rect, radii, self.transform)
    }

    pub fn ring_arc(&mut self, s: RingArcSpec) {
        self.out.list.push(DrawCmd::RingArc {
            center: s.center, radius: s.radius, thickness: s.thickness,
            start_angle: s.start_angle, sweep_angle: s.sweep_angle,
            round_caps: s.round_caps, align: s.align, color: s.color.0,
            transform: self.transform, clip: self.clip, effect: self.effect,
        });
    }

    pub fn glass_arc(&mut self, s: GlassArcSpec) {
        let (tint, contrast) = resolve_glass(s.tint, s.contrast, s.mode);
        self.out.list.push(DrawCmd::GlassArc {
            center: s.center, radius: s.radius, thickness: s.thickness,
            start_angle: s.start_angle, sweep_angle: s.sweep_angle,
            round_caps: s.round_caps, align: s.align, tint: tint.0, contrast, mode: s.mode,
            transform: self.transform, clip: self.clip, effect: self.effect,
        });
    }

    pub fn glass_rail(&mut self, s: GlassRailSpec) {
        self.out.list.push(DrawCmd::GlassRail {
            rect: s.rect,
            center_x: s.center_x,
            travel_y: s.travel_y,
            thumb_half_extents: s.thumb_half_extents,
            scale: s.scale,
            tapered: s.tapered,
            thumb_transform: s.thumb_transform,
            transform: self.transform,
            clip: self.clip,
            effect: self.effect,
        });
    }

    pub fn step_area(&mut self, rect: Rect, heights: impl Into<Arc<[f32]>>, color: Color) {
        self.out.list.push(DrawCmd::StepArea { rect, heights: heights.into(), color: color.0,
            transform: self.transform, clip: self.clip, effect: self.effect });
    }

    pub fn polyline(&mut self, vertices: impl Into<Arc<[PolylineVertex]>>, closed: bool) {
        self.out.list.push(DrawCmd::Polyline {
            vertices: vertices.into(), closed,
            transform: self.transform, clip: self.clip, effect: self.effect,
        });
    }

    pub fn box_shadows(&mut self, rect: Rect, radii: Radii, layers: &[BoxShadow]) {
        self.box_shadows_shaped(rect, radii, ShapeKind::Squircle, layers);
    }

    pub fn box_shadows_shaped(&mut self, rect: Rect, radii: Radii, shape: ShapeKind, layers: &[BoxShadow]) {
        for layer in layers.iter().filter(|layer| layer.color.0[3] > 0.0) {
            self.declare(rect).radii(radii).shape(shape)
                .shadow(Shadow { color: layer.color, offset: layer.offset, blur_radius: layer.blur })
                .shadow_spread(layer.spread).finish();
        }
    }

    pub fn declare<'p>(&'p mut self, rect: Rect) -> Element<'p, 'a, T, O> {
        Element {
            ctx: self, rect, shape: ShapeKind::Squircle, radii: Radii::ZERO,
            fill: None, fill_style: None, concave_fillet: false,
            border: None, stroke: None, focus_ring: None,
            shadow: None, shadow_spread: 0.0, shadow_cutouts: Vec::new(),
            glass: None, contrast: None, image: None, icon: None, hit: None, cursor: CursorIcon::Default,
            atlas_rotation: ctk_scene::Rotation::IDENTITY, text_baseline: None, glyph_fragment: false,
            text: None, text_family: FontFamilyKind::SansSerif, text_wrap: TextWrap::Word,
            text_tabular_nums: false, text_truncate: TextTruncate::None, max_lines: None,
        }
    }
}

enum ElementHit<T> { Rect(T), Circle(T), Shaped(T) }

fn shadow_cutout_bands(cutouts: &[ShadowCutout], extent: Rect) -> Vec<(Option<Rect>, ShadowCutout)> {
    let extent = cutouts.iter().fold(extent, |extent, c| extent.union(c.rect));
    let span = |vertical: bool, r: Rect| if vertical { (r.y, r.max_y()) } else { (r.x, r.max_x()) };
    let separated = |vertical: bool| {
        let mut sorted = cutouts.to_vec();
        sorted.sort_by(|a, b| span(vertical, a.rect).0.total_cmp(&span(vertical, b.rect).0));
        let mut groups: Vec<ShadowCutout> = Vec::with_capacity(sorted.len());
        for cutout in sorted {
            match groups.last_mut() {
                Some(last) if span(vertical, cutout.rect).0 < span(vertical, last.rect).1 =>
                    *last = ShadowCutout { rect: last.rect.union(cutout.rect), radii: Radii::ZERO, shape: ShapeKind::Squircle },
                _ => groups.push(cutout),
            }
        }
        groups
    };
    let (vertical, groups) = match separated(true) {
        groups if groups.len() > 1 => (true, groups),
        _ => (false, separated(false)),
    };
    if groups.len() == 1 {
        return vec![(None, groups[0])];
    }
    let (lo, hi) = span(vertical, extent);
    (0..groups.len()).map(|i| {
        let (start, end) = span(vertical, groups[i].rect);
        let from = if i == 0 { lo } else { (span(vertical, groups[i - 1].rect).1 + start) * 0.5 };
        let to = if i + 1 == groups.len() { hi } else { (end + span(vertical, groups[i + 1].rect).0) * 0.5 };
        let band = if vertical { Rect::from_min_max(extent.x, from, extent.max_x(), to) } else { Rect::from_min_max(from, extent.y, to, extent.max_y()) };
        (Some(band), groups[i])
    }).collect()
}

pub struct Element<'p, 'a, T = (), O = ()> {
    ctx: &'p mut PaintCtx<'a, T, O>,
    rect: Rect,
    shape: ShapeKind,
    radii: Radii,
    fill: Option<Color>,
    fill_style: Option<FillStyle>,
    concave_fillet: bool,
    border: Option<Border>,
    stroke: Option<(Color, f32, f32, StrokeAlign)>,
    focus_ring: Option<FocusRing>,
    shadow: Option<Shadow>,
    shadow_spread: f32,
    shadow_cutouts: Vec<ShadowCutout>,
    glass: Option<(Color, GlassMode)>,
    contrast: Option<GlassContrast>,
    image: Option<(u64, [f32; 4], Color, bool)>,
    text: Option<(Arc<str>, TypeStyle, Color, TextAlign)>,
    atlas_rotation: ctk_scene::Rotation,
    text_baseline: Option<f32>,
    glyph_fragment: bool,
    text_family: FontFamilyKind,
    text_wrap: TextWrap,
    text_tabular_nums: bool,
    text_truncate: TextTruncate,
    max_lines: Option<u32>,
    icon: Option<(IconId, Color, Option<f32>)>,
    hit: Option<ElementHit<T>>,
    cursor: CursorIcon,
}

fn resolve_glass(
    tint: Color, contrast: Option<crate::style::ContrastFill>, mode: GlassMode,
) -> (Color, Option<GlassContrast>) {
    crate::style::ContrastFill::over_canvas(contrast, mode)
        .map_or((tint, None), |fill| (fill.fallback, Some(fill.rule)))
}

impl<T, O> Element<'_, '_, T, O> {
    pub fn shape(mut self, shape: ShapeKind) -> Self { self.shape = shape; self }
    pub fn circle(mut self) -> Self {
        self.shape = ShapeKind::Circle;
        self.radii = Radii::capsule(self.rect);
        self
    }
    pub fn pill(mut self) -> Self { self.radii = Radii::capsule(self.rect); self }
    pub fn superellipse(mut self) -> Self { self.shape = ShapeKind::Superellipse; self }
    pub fn radii(mut self, radii: Radii) -> Self { self.radii = radii; self }
    pub fn radius(mut self, radius: f32) -> Self { self.radii = Radii::uniform(radius); self }
    pub fn fill(mut self, color: Color) -> Self { self.fill = Some(color); self }
    pub fn fill_style(mut self, style: FillStyle) -> Self { self.fill_style = Some(style); self }
    pub fn concave_fillet(mut self) -> Self { self.concave_fillet = true; self }

    pub fn border(mut self, border: Border) -> Self {
        if border.width > 0.0 || border.color.0[3] > 0.0 { self.border = Some(border); }
        self
    }

    pub fn stroke(mut self, color: Color, width: f32, offset: f32, align: StrokeAlign) -> Self {
        self.stroke = Some((color, width, offset, align));
        self
    }

    pub fn focus_ring(mut self, ring: Option<FocusRing>) -> Self { self.focus_ring = ring; self }
    pub fn shadow(mut self, shadow: Shadow) -> Self { self.shadow = Some(shadow); self }
    pub fn shadow_spread(mut self, spread: f32) -> Self { self.shadow_spread = spread; self }
    pub fn shadow_cutout(mut self, cutout: ShadowCutout) -> Self {
        self.shadow_cutouts.push(cutout);
        self
    }
    pub fn glass(mut self, tint: Color, mode: GlassMode) -> Self {
        self.glass = Some((tint, mode));
        self
    }
    pub fn contrast(mut self, contrast: Option<GlassContrast>) -> Self {
        self.contrast = contrast;
        self
    }
    pub fn glass_or_contrast(self, tint: Color, contrast: Option<crate::style::ContrastFill>, mode: GlassMode) -> Self {
        let (tint, contrast) = resolve_glass(tint, contrast, mode);
        self.glass(tint, mode).contrast(contrast)
    }
    pub fn image(mut self, texture_id: u64, uv: [f32; 4], tint: Color) -> Self {
        self.image = Some((texture_id, uv, tint, false));
        self
    }
    pub fn image_cutout(mut self, texture_id: u64, uv: [f32; 4], tint: Color) -> Self {
        self.image = Some((texture_id, uv, tint, true));
        self
    }
    pub fn icon(mut self, name: &'static str, tint: Color, size: Option<f32>) -> Self {
        self.icon = Some((IconId::from_static(name), tint, size));
        self
    }
    pub fn icon_id(mut self, icon: IconId, tint: Color, size: Option<f32>) -> Self {
        self.icon = Some((icon, tint, size));
        self
    }
    pub fn text(
        mut self, text: impl Into<Arc<str>>, style: TypeStyle, color: Color, align: TextAlign,
    ) -> Self {
        self.text = Some((text.into(), style, color, align));
        self
    }
    pub fn atlas_rotation(mut self, degrees: f32) -> Self {
        self.atlas_rotation = ctk_scene::Rotation::degrees(degrees);
        self
    }
    pub fn glyph_fragment(mut self) -> Self { self.glyph_fragment = true; self }
    pub fn text_baseline(mut self, from_top: f32) -> Self {
        self.text_baseline = Some(from_top);
        self
    }
    pub fn text_family(mut self, family: FontFamilyKind) -> Self { self.text_family = family; self }
    pub fn text_wrap(mut self, wrap: TextWrap) -> Self { self.text_wrap = wrap; self }
    pub fn text_tabular_nums(mut self, enabled: bool) -> Self {
        self.text_tabular_nums = enabled;
        self
    }
    pub fn text_truncate(mut self, truncate: TextTruncate) -> Self {
        self.text_truncate = truncate;
        self
    }
    pub fn max_lines(mut self, max_lines: Option<u32>) -> Self { self.max_lines = max_lines; self }
    pub fn hit(mut self, target: T) -> Self { self.hit = Some(ElementHit::Rect(target)); self }
    pub fn circle_hit(mut self, target: T) -> Self {
        self.hit = Some(ElementHit::Circle(target));
        self
    }
    pub fn shaped_hit(mut self, target: T) -> Self {
        self.hit = Some(ElementHit::Shaped(target));
        self
    }
    pub fn cursor(mut self, cursor: CursorIcon) -> Self {
        self.cursor = cursor;
        self
    }
    pub fn a11y(self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) -> Self {
        self.ctx.a11y(parent, id, node);
        self
    }
    pub fn a11y_owned(
        self, parent: Option<NodeId>, id: NodeId, owner: O, node: impl FnOnce() -> Node,
    ) -> Self {
        self.ctx.a11y_owned(parent, id, owner, node);
        self
    }

    pub fn finish(self) -> Option<Rect> {
        let world = self.rect;
        let (tx, clip, effect) = (self.ctx.transform, self.ctx.clip, self.ctx.effect);
        let (border_color, border_width) =
            self.border.map_or(([0.0; 4], 0.0), |b| (b.color.0, b.width));
        if let Some(sh) = self.shadow {
            let (radii, shape, spread) = (self.radii, self.shape, self.shadow_spread);
            let shadow = |cutout, clip| DrawCmd::ShadowSdf {
                rect: world, radii, shape, color: sh.color.0, offset: sh.offset, blur_radius: sh.blur_radius,
                spread, cutout, transform: tx, clip, effect,
            };
            if let [_, _, ..] = self.shadow_cutouts.as_slice() {
                let extent = world.shadow_bounds(sh.offset, sh.blur_radius, spread);
                for (band, cutout) in shadow_cutout_bands(&self.shadow_cutouts, extent) {
                    let band_clip = band.map(|band| self.ctx.push_clip(clip, band, Radii::ZERO, tx)).or(clip);
                    self.ctx.out.list.push(shadow(Some(cutout), band_clip));
                }
            } else {
                self.ctx.out.list.push(shadow(self.shadow_cutouts.first().copied(), clip));
            }
        }
        let list = &mut self.ctx.out.list;
        if let Some((tint, mode)) = self.glass {
            list.push(DrawCmd::GlassPanel {
                rect: world, radii: self.radii, shape: self.shape,
                tint: tint.0, border_color, border_width, mode, contrast: self.contrast,
                transform: tx, clip, effect,
            });
        } else if self.concave_fillet {
            list.push(DrawCmd::ConcaveFillet {
                rect: world, radii: self.radii, shape: self.shape,
                fill: self.fill.map_or([0.0; 4], |c| c.0), border_color, border_width,
                transform: tx, clip, effect,
            });
        } else if let Some(fill) = self.fill_style {
            list.push(DrawCmd::FillQuad(Box::new(FillQuad {
                rect: world, radii: self.radii, shape: self.shape,
                fill, border_color, border_width,
                transform: tx, clip, effect,
            })));
        } else if self.fill.is_some() || self.border.is_some() {
            let fill = self.fill.map_or([0.0; 4], |c| c.0);
            if fill[3] > 0.0 || border_width > 0.0 {
                list.push(DrawCmd::QuadSdf {
                    rect: world, radii: self.radii, shape: self.shape,
                    fill, border_color, border_width,
                    transform: tx, clip, effect,
                });
            }
        }
        if let Some((color, width, offset, align)) = self.stroke
            && width > 0.0
            && color.0[3] > 0.0
        {
            list.push(DrawCmd::StrokeQuad {
                rect: world, radii: self.radii, shape: self.shape,
                color: color.0, width, offset, align,
                transform: tx, clip, effect,
            });
        }
        let focus_ring = self.focus_ring.map(|ring| self.ctx.take_ring(ring, world, self.radii, self.shape));
        let list = &mut self.ctx.out.list;
        if let Some(ring) = focus_ring && ring.width > 0.0 && ring.color.0[3] > 0.0 {
            list.push(DrawCmd::StrokeQuad {
                rect: world, radii: self.radii, shape: self.shape,
                color: ring.color.0, width: ring.width, offset: ring.offset,
                align: StrokeAlign::Outside,
                transform: tx, clip, effect,
            });
        }
        if let Some((texture_id, uv, tint, cutout)) = self.image {
            list.push(DrawCmd::Image {
                rect: world, rotation: self.atlas_rotation, uv, texture_id, tint: tint.0, radii: self.radii, cutout,
                transform: tx, clip, effect,
            });
        }
        if let Some((icon, tint, sz)) = self.icon {
            let rect = sz.map_or(world, |s| {
                Rect::new(world.x + (world.width - s) * 0.5, world.y + (world.height - s) * 0.5, s, s)
            });
            list.push(DrawCmd::Icon { rect, rotation: self.atlas_rotation, icon, tint: tint.0, transform: tx, clip, effect });
        }
        if let Some((text, style, color, align)) = self.text
            && (self.text_truncate != TextTruncate::Ellipsis || world.width > 0.0)
        {
            let mut run = TextRun::new(text, world, style.size, color.0, tx, clip, effect)
                .with_weight(style.weight)
                .with_align(align)
                .with_max_lines(self.max_lines)
                .with_family(self.text_family).with_wrap(self.text_wrap)
                .with_tabular_nums(self.text_tabular_nums)
                .with_truncate(self.text_truncate);
            run.glyph_fragment = self.glyph_fragment;
            run.rotation = self.atlas_rotation;
            if let Some(offset) = self.text_baseline { run.baseline = ctk_scene::TextBaseline::FromTop(offset); }
            else { run = run.with_control_line(style.line_height); }
            list.push(DrawCmd::TextRun(run));
        }
        match self.hit {
            Some(ElementHit::Rect(t)) => self.ctx.hit_cursor(world, self.cursor, t),
            Some(ElementHit::Circle(t)) => self.ctx.circle_hit_cursor(world, self.cursor, t),
            Some(ElementHit::Shaped(t)) => {
                self.ctx.shaped_hit(world, self.shape, self.radii, self.cursor, t)
            }
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cutout(x: f32, y: f32, w: f32, h: f32) -> ShadowCutout {
        ShadowCutout { rect: Rect::new(x, y, w, h), radii: Radii::ZERO, shape: ShapeKind::Squircle }
    }

    #[test]
    fn separated_bridges_cut_their_own_holes_and_keep_the_shadow_between_them() {
        let extent = Rect::new(0., 0., 100., 400.);
        let bands = shadow_cutout_bands(&[cutout(80., 200., 30., 40.), cutout(80., 50., 30., 40.)], extent);
        assert_eq!(bands, vec![
            (Some(Rect::new(0., 0., 110., 145.)), cutout(80., 50., 30., 40.)),
            (Some(Rect::new(0., 145., 110., 255.)), cutout(80., 200., 30., 40.)),
        ]);
        let overlapping = shadow_cutout_bands(&[cutout(80., 50., 30., 40.), cutout(80., 70., 30., 40.)], extent);
        assert_eq!(overlapping, vec![(None, cutout(80., 50., 30., 60.))]);
        let side_by_side = shadow_cutout_bands(&[cutout(60., 380., 10., 30.), cutout(10., 380., 10., 30.)], extent);
        assert_eq!(side_by_side.iter().map(|(band, c)| (band.map(|b| (b.x, b.max_x())), c.rect.x)).collect::<Vec<_>>(),
            vec![(Some((0., 40.)), 10.), (Some((40., 100.)), 60.)]);
    }

    #[test]
    fn ellipsized_text_without_width_draws_nothing_while_its_box_and_unlimited_text_stay() {
        let style = TypeStyle { size: 13.0, line_height: 18.0, weight: 400.0 };
        let scene = |width: f32, truncate| {
            crate::SceneAssembly::standalone([200.0, 100.0], 1.0, CornerCurve::SQUIRCLE, |ctx| {
                ctx.declare(Rect::new(10.0, 10.0, width, 18.0))
                    .fill(Color([1.0; 4]))
                    .text("Capy Canvas", style, Color([1.0; 4]), TextAlign::Start)
                    .text_truncate(truncate)
                    .finish();
            })
        };
        for (width, truncate, texts) in [
            (-4.0, TextTruncate::Ellipsis, 0),
            (0.0, TextTruncate::Ellipsis, 0),
            (1.0, TextTruncate::Ellipsis, 1),
            (0.0, TextTruncate::None, 1),
        ] {
            let scene = scene(width, truncate);
            let commands = &scene.display_list.commands;
            assert_eq!(commands.iter().filter(|cmd| matches!(cmd, DrawCmd::TextRun(_))).count(), texts, "{width} {truncate:?}");
            assert_eq!(commands.iter().filter(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. })).count(), 1, "{width} {truncate:?}");
        }
    }

    #[test]
    fn glass_rail_emits_command_and_stays_in_parent_surface() {
        let pool = StableTransformPool::new();
        let scene = crate::SceneAssembly::standalone([390.0, 844.0], 2.0, CornerCurve::SQUIRCLE, |ctx| {
            let root = ctx.alloc_transform(&pool, "root", [8.0, 0.0], [1.0, 1.0]);
            ctx.with_transform(root, |ctx| {
                let thumb = ctx.alloc_transform(&pool, "thumb", [0.0, -50.0], [1.0, 1.0]);
                ctx.glass_rail(GlassRailSpec {
                    rect: Rect::new(-20.0, 200.0, 40.0, 192.0),
                    center_x: 0.0,
                    travel_y: [206.667, 385.333],
                    thumb_half_extents: [14.0, 6.0],
                    scale: 40.0 / 36.0,
                    tapered: true,
                    thumb_transform: thumb,
                });
            });
        });
        assert!(matches!(
            scene.display_list.commands.as_slice(),
            [DrawCmd::GlassRail { tapered: true, .. }]
        ));
    }
}
