use std::cell::Cell;
use std::hash::Hash;

use accesskit::{NodeId, Role};
use ctk_scene::{Radii, Rect, TextAlign, TransformId};

use crate::a11y::{
    action_button, ak_rect, container_node, label_node, labeled_button, labeled_node, set_click_enabled,
};
use crate::focus::{FocusScopeId, ModalFocus};
use crate::interaction::Interaction;
use crate::mount::LocalHit;
use crate::paint::{ButtonParent, MountedButton, MountedFocus, PaintCtx};
use crate::paint::ScrollSpec;
use crate::style::{Border, ButtonCatalog, DialogCatalog, DialogStyle, ScrollbarCatalog, TextInputCatalog, TextInputStyle, TypeStyle};
use crate::tree::StableTransformPool;
use crate::text_edit::{
    KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_TAB, KEYSYM_UP, ImeEvent, KeyPress,
    activation_key,
};
use crate::update::Update;
use crate::{ScrollAreaKey, ScrollView};
use crate::widget::{Button, TextField, TextFieldEvent, TextFieldKind, TextFieldView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKey {
    Activate,
    Escape,
    Traverse,
    Swallow,
}

pub fn dialog_key(key: &KeyPress) -> DialogKey {
    let plain = !key.modifiers.chorded();
    match key.keysym {
        KEYSYM_ESCAPE => DialogKey::Escape,
        KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB if plain => DialogKey::Traverse,
        _ if activation_key(key) => DialogKey::Activate,
        _ => DialogKey::Swallow,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogAlign {
    Center,
    Top,
    Bottom,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogFrame {
    pub area: Rect,
    pub width: f32,
    pub align: DialogAlign,
    pub inset: f32,
    pub gap: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DialogLayout {
    pub card: Rect,
    pub header: Rect,
    pub body: Rect,
    pub footer: Rect,
    pub body_overflow: f32,
}

impl DialogFrame {
    pub fn content_width(&self) -> f32 {
        (self.width.min(self.area.width) - self.inset * 2.0).max(0.0)
    }

    pub fn layout(&self, [header, body, footer]: [f32; 3]) -> DialogLayout {
        let width = self.width.min(self.area.width).max(0.0);
        let filled = [header, body, footer].iter().filter(|h| **h > 0.0).count();
        let chrome = self.inset * 2.0 + header + footer + self.gap * filled.saturating_sub(1) as f32;
        let room = (self.area.height - chrome).max(0.0);
        let shown = if self.align == DialogAlign::Fill { room } else { body.min(room) };
        let height = chrome + shown;
        let x = (self.area.x + (self.area.width - width) * 0.5).round();
        let y = match self.align {
            DialogAlign::Center => self.area.y + ((self.area.height - height) * 0.5).max(0.0),
            DialogAlign::Top | DialogAlign::Fill => self.area.y,
            DialogAlign::Bottom => (self.area.max_y() - height).max(self.area.y),
        }
        .round();
        let mut top = y + self.inset;
        let mut slot = |height: f32| {
            let rect = Rect::new(x + self.inset, top, (width - self.inset * 2.0).max(0.0), height);
            if height > 0.0 { top += height + self.gap; }
            rect
        };
        DialogLayout {
            card: Rect::new(x, y, width, height),
            header: slot(header),
            body: slot(shown),
            footer: slot(footer),
            body_overflow: (body - shown).max(0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented { Floating, Panel, Slide, Page, BottomSheet }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogPull {
    pub transform: TransformId,
    pub offset: f32,
    pub dismiss: Option<(crate::DragSettle, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogMotion {
    pub transform: TransformId,
    pub present: Presented,
    pub pull: Option<DialogPull>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogPage {
    pub key: u64,
    pub direction: std::cmp::Ordering,
    pub transform: TransformId,
}

impl DialogPage {
    pub fn paint<T, O, R>(&self, ctx: &mut PaintCtx<'_, T, O>, style: &DialogStyle, rect: Rect, f: impl FnOnce(&mut PaintCtx<'_, T, O>) -> R) -> R {
        self.paint_in(ctx, style, rect, false, f)
    }

    pub fn paint_in<T, O, R>(&self, ctx: &mut PaintCtx<'_, T, O>, style: &DialogStyle, rect: Rect, still: bool, f: impl FnOnce(&mut PaintCtx<'_, T, O>) -> R) -> R {
        let motion = if still { crate::SurfaceMotion::STILL } else { style.motion.page(self.direction) };
        ctx.surface(("page", self.key), motion, self.transform, [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5], f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageSwipe {
    Rest,
    RestRtl,
    Carried,
    Active { settle: crate::DragSettle, back: Option<bool>, left: bool },
    ActiveRtl { settle: crate::DragSettle, back: Option<bool>, left: bool },
    Settling { settle: crate::DragSettle, back: bool, left: bool, rtl: bool },
}

impl PageSwipe {
    pub const fn with_rtl(self, rtl: bool) -> Self {
        match (self, rtl) {
            (Self::Rest | Self::RestRtl, true) => Self::RestRtl,
            (Self::Rest | Self::RestRtl, false) => Self::Rest,
            (Self::Carried, _) => Self::Carried,
            (Self::Active { settle, back, left } | Self::ActiveRtl { settle, back, left }, true) => {
                Self::ActiveRtl { settle, back, left }
            }
            (Self::Active { settle, back, left } | Self::ActiveRtl { settle, back, left }, false) => {
                Self::Active { settle, back, left }
            }
            (Self::Settling { settle, back, left, .. }, rtl) => Self::Settling { settle, back, left, rtl },
        }
    }

    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::RestRtl | Self::ActiveRtl { .. } | Self::Settling { rtl: true, .. })
    }

    pub const fn active(self) -> Option<(crate::DragSettle, Option<bool>, bool)> {
        match self {
            Self::Active { settle, back, left } | Self::ActiveRtl { settle, back, left } => Some((settle, back, left)),
            Self::Settling { settle, back, left, .. } => Some((settle, Some(back), left)),
            Self::Rest | Self::RestRtl | Self::Carried => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StackTransition { Over, Sheet, Slide { vertical: bool } }

impl StackTransition {
    fn vertical(self) -> bool { matches!(self, Self::Sheet | Self::Slide { vertical: true }) }

    pub fn progress(self, motion: &crate::MotionTokens) -> crate::Transition {
        match self {
            Self::Over => crate::Transition::spring(crate::AnimProp::Opacity, motion.navigation.curve()),
            Self::Sheet => crate::Transition::new(crate::AnimProp::Opacity, motion.ease_out, motion.slide_sheet),
            Self::Slide { .. } => crate::Transition::new(crate::AnimProp::Opacity, motion.ease_out, motion.emphasized),
        }
    }

    pub fn with_cover(self, cover: StackCover) -> StackLook {
        match self {
            Self::Over => StackLook::Over(cover),
            Self::Sheet => StackLook::Sheet(cover),
            Self::Slide { vertical } => StackLook::Slide { vertical, radii: cover.radii },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackCover {
    fill: ctk_scene::Color,
    shadow: crate::style::BoxShadow,
    pub dim: ctk_scene::Color,
    pub radii: Radii,
}

impl StackCover {
    pub fn new(fill: ctk_scene::Color, shadow: crate::style::BoxShadow, dim: ctk_scene::Color, radii: Radii) -> Self {
        assert!(fill.0[3] >= 1.0, "covering page transition requires an opaque backdrop fill, got alpha {}", fill.0[3]);
        assert!(shadow.color.0[3] > 0.0 && shadow.blur > 0.0, "covering page transition requires a visible edge shadow");
        Self { fill, shadow, dim, radii }
    }

    pub fn from_dialog(style: &DialogStyle, transition: StackTransition, radii: Radii) -> Self {
        let dim = if transition == StackTransition::Over { style.scrim } else { ctk_scene::Color::TRANSPARENT };
        Self::new(style.surface_fill, style.page_shadow, dim, radii)
    }

    pub const fn fill(self) -> ctk_scene::Color { self.fill }
    pub const fn shadow(self) -> crate::style::BoxShadow { self.shadow }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StackLook {
    Over(StackCover),
    Sheet(StackCover),
    Slide { vertical: bool, radii: Radii },
}

impl StackLook {
    pub fn transition(self) -> StackTransition {
        match self {
            Self::Over(_) => StackTransition::Over,
            Self::Sheet(_) => StackTransition::Sheet,
            Self::Slide { vertical, .. } => StackTransition::Slide { vertical },
        }
    }

    fn cover(self) -> Option<StackCover> {
        match self {
            Self::Over(cover) | Self::Sheet(cover) => Some(cover),
            Self::Slide { .. } => None,
        }
    }

    fn radii(self) -> Radii {
        match self {
            Self::Over(cover) | Self::Sheet(cover) => cover.radii,
            Self::Slide { radii, .. } => radii,
        }
    }
}

pub struct PageStack<'a, K> {
    pub stack: u64,
    pub page: DialogPage,
    pub swipe: PageSwipe,
    pub look: StackLook,
    pub pool: &'a StableTransformPool<K>,
    pub key: fn(u64) -> K,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageSlideClock {
    #[default]
    Compositor,
    Linked(Option<u64>),
}

impl PageSlideClock {
    pub fn linked_progress(self, transition: crate::Transition, now_ns: u64, reduced: bool) -> Option<f32> {
        let Self::Linked(Some(started_ns)) = self else { return None };
        Some(transition.effective(reduced).progress(now_ns.saturating_sub(started_ns)).unwrap_or(1.0))
    }

    pub fn linked_active(self, transition: crate::Transition, now_ns: u64, reduced: bool) -> bool {
        let Self::Linked(Some(started_ns)) = self else { return false };
        transition.effective(reduced).progress(now_ns.saturating_sub(started_ns)).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SlideCompositor {
    Transition { curve: crate::Transition, started_ns: u64 },
    Settle(crate::DragSettle),
    Live(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PageMotion {
    Rest,
    Cover(f32),
    Uncover(f32),
    Slide {
        progress: f32,
        compositor: Option<SlideCompositor>,
    },
    SwipeSlide {
        direction: std::cmp::Ordering,
        progress: f32,
        from_below: bool,
        compositor: Option<SlideCompositor>,
    },
}

pub struct PageScope {
    saved: (TransformId, Option<ctk_scene::ClipId>, bool),
    start: usize,
    hit_start: usize,
    a11y_start: usize,
    motion: PageMotion,
    layer: Option<TransformId>,
    clip: Option<ctk_scene::ClipId>,
    leaving: Option<(u64, std::sync::Arc<crate::paint::PaintedRegion>)>,
    pane: Rect,
}

impl PageScope {
    pub fn still(&self) -> bool { self.motion != PageMotion::Rest }
}

impl PageStack<'_, ()> {
    pub fn page_key(stack: u64, page: u64) -> u64 { crate::hash_key((stack, "page", page)) }
    pub fn linked_key(stack: u64) -> u64 { crate::hash_key((stack, "linked")) }
}

impl<K: Eq + Hash> PageStack<'_, K> {
    pub fn paint<T, O, R>(&self, ctx: &mut PaintCtx<'_, T, O>, motion: &crate::MotionTokens, pane: Rect, f: impl FnOnce(&mut PaintCtx<'_, T, O>, bool) -> R) -> R {
        self.paint_with_clock(ctx, motion, pane, PageSlideClock::Compositor, f)
    }

    pub fn paint_with_clock<T, O, R>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        motion: &crate::MotionTokens,
        pane: Rect,
        clock: PageSlideClock,
        f: impl FnOnce(&mut PaintCtx<'_, T, O>, bool) -> R,
    ) -> R {
        let scope = self.begin_with_clock(ctx, motion, pane, clock);
        let result = f(ctx, scope.still());
        self.end(ctx, scope);
        result
    }

    fn extent(&self, pane: Rect) -> f32 {
        (if self.look.transition().vertical() { pane.height } else { pane.width }).max(1.0)
    }

    fn along(&self, offset: f32) -> [f32; 2] {
        if self.look.transition().vertical() { [0.0, offset] } else { [offset, 0.0] }
    }

    fn page_layer<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, page_key: u64, offset: f32) -> TransformId {
        let key = (self.key)(PageStack::page_key(self.stack, page_key));
        ctx.alloc_transform(self.pool, key, self.along(offset), [1.0; 2])
    }

    fn replay_page<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, region: &crate::paint::PaintedRegion, page_key: u64, at: TransformId) {
        let (stack, key) = (self.stack, self.key);
        ctx.replay(region, at, self.pool, |id| key(crate::hash_key((stack, "page", page_key, id))));
    }

    fn dim<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, pane: Rect, alpha: f32) {
        if let Some(cover) = self.look.cover() && cover.dim.0[3] > 0.0 {
            ctx.with_opacity(alpha.clamp(0.0, 1.0), |ctx| ctx.declare(pane).fill(cover.dim).finish());
        }
    }

    fn paint_cover<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, pane: Rect, cover: StackCover) {
        let s = cover.shadow;
        ctx.declare(pane)
            .shadow(crate::Shadow { color: s.color, offset: s.offset, blur_radius: s.blur })
            .shadow_spread(s.spread)
            .fill(cover.fill)
            .finish();
    }

    fn declare_slide<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        target: (u64, TransformId),
        compositor: SlideCompositor,
        pane: Rect,
        ends: ([f32; 2], [f32; 2]),
    ) {
        let motion_key = PageStack::page_key(self.stack, target.0);
        match compositor {
            SlideCompositor::Transition { curve, started_ns } => {
                ctx.declare_translation(crate::DeclaredTranslation {
                    key: motion_key,
                    transform: target.1,
                    from: ends.0,
                    to: ends.1,
                    damage: pane,
                    transition: curve,
                    started_ns,
                });
            }
            SlideCompositor::Settle(settle) => {
                ctx.declare_settle_translation(crate::DeclaredSettleTranslation {
                    key: motion_key,
                    transform: target.1,
                    base: ends.0,
                    scale: ends.1,
                    range: [0.0, self.extent(pane)],
                    damage: pane,
                    settle,
                });
            }
            SlideCompositor::Live(key) => {
                ctx.declare_live_translation(crate::DeclaredLiveTranslation {
                    key,
                    transform: target.1,
                    base: ends.0,
                    scale: ends.1,
                    damage: pane,
                });
            }
        }
    }

    pub fn begin<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, motion: &crate::MotionTokens, pane: Rect) -> PageScope {
        self.begin_with_clock(ctx, motion, pane, PageSlideClock::Compositor)
    }

    pub fn begin_with_clock<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, motion: &crate::MotionTokens, pane: Rect, clock: PageSlideClock) -> PageScope {
        let animate = matches!(self.swipe, PageSwipe::Rest | PageSwipe::RestRtl);
        let (transition, extent) = (self.look.transition(), self.extent(pane));
        let slide_curve = matches!(transition, StackTransition::Slide { .. })
            .then(|| transition.progress(motion).effective(ctx.reduced_motion()));
        let (use_compositor, linked_started_ns) = match clock {
            PageSlideClock::Compositor => (true, None),
            PageSlideClock::Linked(started_ns) => (false, started_ns),
        };
        let swipe = self.swipe.active().map(|(settle, back, left)| crate::PageSwipeHandoff {
            settle, from_page: (!left).then_some(self.page.key), committed: back == Some(true),
        });
        let memory = ctx.page_stack(crate::style::motion::PageStackSync {
            stack: self.stack, page: self.page.key, direction: self.page.direction,
            now_ns: 0, animate, reduced: ctx.reduced_motion(), slide_curve, started_ns: linked_started_ns, extent, swipe,
        });
        let dir = if self.swipe.is_rtl() && !transition.vertical() { -1.0 } else { 1.0 };
        let page_motion = match (transition, self.swipe.active()) {
            (StackTransition::Slide { .. }, None) if matches!(self.swipe, PageSwipe::Carried) => PageMotion::Rest,
            (StackTransition::Over | StackTransition::Sheet, None) => {
                let curve = transition.progress(motion);
                let key = (self.stack, "pages");
                let progress = if memory.changed { ctx.restart_value(key, 0.0, 1.0, Some(curve)) } else { ctx.transition_value(key, 1.0, Some(curve)) };
                match memory.direction {
                    _ if progress >= 1.0 => PageMotion::Rest,
                    None | Some(std::cmp::Ordering::Equal) => PageMotion::Rest,
                    Some(std::cmp::Ordering::Greater) => PageMotion::Cover(progress),
                    Some(std::cmp::Ordering::Less) => PageMotion::Uncover(progress),
                }
            }
            (StackTransition::Slide { .. }, None) => {
                let curve = transition.progress(motion).effective(ctx.reduced_motion());
                let started_ns = memory.started_ns;
                let progress = started_ns.and_then(|start| curve.progress(ctx.now_ns().saturating_sub(start)));
                match (progress, memory.direction) {
                    (Some(progress), Some(_)) => PageMotion::Slide {
                        progress,
                        compositor: if use_compositor {
                            started_ns.map(|started_ns| SlideCompositor::Transition { curve, started_ns })
                        } else {
                            Some(SlideCompositor::Live(PageStack::linked_key(self.stack)))
                        },
                    },
                    _ => PageMotion::Rest,
                }
            }
            (StackTransition::Over | StackTransition::Sheet, Some((settle, back, left))) => {
                let offset = ctx.present_settle((self.stack, "swipe"), settle);
                let covered = 1.0 - offset / extent;
                match (back, left) {
                    (Some(true), true) if offset < extent => PageMotion::Uncover(offset / extent),
                    (None, _) | (Some(true), false) => PageMotion::Cover(covered),
                    (Some(false), _) if offset > 0.0 => PageMotion::Cover(covered),
                    _ => PageMotion::Rest,
                }
            }
            (StackTransition::Slide { .. }, Some((settle, back, left))) => {
                let settle = if ctx.reduced_motion() { settle.reduced() } else { settle };
                let now_ns = ctx.now_ns();
                let held = settle.is_held();
                let settling = !held && settle.settling(now_ns);
                let offset = if held { settle.sample(now_ns) } else if settling { settle.sample(now_ns).clamp(0.0, extent) } else { settle.target() };
                let covered = 1.0 - offset / extent;
                let compositor = if !use_compositor {
                    (held || settling).then_some(SlideCompositor::Live(self.stack))
                } else if held {
                    Some(SlideCompositor::Live(self.stack))
                } else if settling {
                    Some(SlideCompositor::Settle(settle))
                } else {
                    None
                };
                match (back, left) {
                    (Some(true), true) if offset < extent => PageMotion::SwipeSlide {
                        direction: std::cmp::Ordering::Less,
                        progress: offset / extent,
                        from_below: false,
                        compositor,
                    },
                    (None, _) | (Some(true), false) => PageMotion::SwipeSlide {
                        direction: std::cmp::Ordering::Greater,
                        progress: covered,
                        from_below: true,
                        compositor,
                    },
                    (Some(false), _) if offset != 0.0 => PageMotion::SwipeSlide {
                        direction: std::cmp::Ordering::Greater,
                        progress: covered,
                        from_below: true,
                        compositor,
                    },
                    _ => PageMotion::Rest,
                }
            }
        };
        let saved = (ctx.transform, ctx.clip, ctx.in_motion());
        let below = memory.below.clone();
        let clip = (page_motion != PageMotion::Rest)
            .then(|| ctx.push_clip(ctx.clip, pane, self.look.radii(), ctx.transform));
        let mut live_motion = None;
        let mut slide = None;
        let live = match page_motion {
            PageMotion::Rest => None,
            PageMotion::Cover(progress) => {
                ctx.with_clip_id(clip, |ctx| {
                    if let Some((below_key, region)) = &below {
                        let at = self.page_layer(ctx, *below_key, 0.0);
                        self.replay_page(ctx, region, *below_key, at);
                    }
                    self.dim(ctx, pane, progress);
                });
                Some(dir * extent * (1.0 - progress))
            }
            PageMotion::Uncover(_) => Some(0.0),
            PageMotion::Slide { progress, compositor } => {
                let vertical = transition.vertical();
                let travel = memory.slide_travel(pane, vertical, dir);
                let live_clock = matches!(compositor, Some(SlideCompositor::Live(_)));
                ctx.with_clip_id(clip, |ctx| {
                    for s in &memory.outgoing {
                        let old_from = dir * travel * s.start;
                        let old_to = dir * travel * s.end;
                        let old_cur = old_from + (old_to - old_from) * progress;
                        let at = self.page_layer(ctx, s.key, old_cur);
                        if let Some(comp) = compositor {
                            let end = if live_clock { old_to - old_from } else { old_to };
                            self.declare_slide(ctx, (s.key, at), comp, pane, (self.along(old_from), self.along(end)));
                        }
                        if let Some(region) = &s.region { self.replay_page(ctx, region, s.key, at); }
                    }
                });
                let live_from = dir * travel * memory.live_start;
                let live_cur = live_from * (1.0 - progress);
                slide = slide_curve.map(|curve| memory.live_motion(curve, pane, vertical, dir));
                live_motion = compositor.map(|comp| {
                    let end = if live_clock { self.along(-live_from) } else { [0.0, 0.0] };
                    (comp, (self.along(live_from), end))
                });
                Some(live_cur)
            }
            PageMotion::SwipeSlide { direction, progress, from_below, compositor } => {
                let sign = if direction == std::cmp::Ordering::Greater { dir } else { -dir };
                let old = if from_below { below.as_ref() } else { memory.leaving.as_ref() };
                let old_cur = -sign * extent * progress;
                let old_ends = (
                    if from_below { self.along(-dir * extent) } else { [0.0, 0.0] },
                    self.along(dir),
                );
                let live_cur = sign * extent * (1.0 - progress);
                slide = self.swipe.active().map(|(settle, ..)| crate::PageLayerMotion::Settle {
                    base: if from_below { 0.0 } else { -dir * extent },
                    scale: dir,
                    extent,
                    settle: if ctx.reduced_motion() { settle.reduced() } else { settle },
                });
                let live_ends = (
                    if from_below { [0.0, 0.0] } else { self.along(-dir * extent) },
                    self.along(dir),
                );
                ctx.with_clip_id(clip, |ctx| {
                    if let Some((old_key, region)) = old {
                        let at = self.page_layer(ctx, *old_key, old_cur);
                        if let Some(comp) = compositor {
                            self.declare_slide(ctx, (*old_key, at), comp, pane, old_ends);
                        }
                        self.replay_page(ctx, region, *old_key, at);
                    }
                });
                live_motion = compositor.map(|comp| (comp, live_ends));
                Some(live_cur)
            }
        };
        ctx.record_page_motion(self.stack, crate::PageSlide {
            page: self.page.key,
            motion: slide.unwrap_or(crate::PageLayerMotion::Still(live.unwrap_or(0.0))),
        });
        let (hit_start, a11y_start) = (ctx.out.hits.len(), ctx.out.a11y_len());
        let layer = live.map(|offset| {
            let layer = self.page_layer(ctx, self.page.key, offset);
            if let Some((comp, ends)) = live_motion {
                self.declare_slide(ctx, (self.page.key, layer), comp, pane, ends);
            }
            (ctx.transform, ctx.clip) = (layer, clip);
            ctx.set_entering(true);
            if matches!(page_motion, PageMotion::Cover(_)) && let Some(cover) = self.look.cover() {
                self.paint_cover(ctx, pane, cover);
            }
            layer
        });
        let start = ctx.command_count();
        PageScope {
            saved, start, hit_start, a11y_start, motion: page_motion, layer, clip,
            leaving: memory.leaving.filter(|_| matches!(page_motion, PageMotion::Uncover(_))),
            pane,
        }
    }

    pub fn end<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, scope: PageScope) {
        (ctx.transform, ctx.clip) = (scope.saved.0, scope.saved.1);
        ctx.set_entering(scope.saved.2);
        if scope.motion != PageMotion::Rest && let Some(layer) = scope.layer {
            ctx.out.record_transform_bands(scope.hit_start..ctx.out.hits.len(), scope.a11y_start..ctx.out.a11y_len(), layer, ctk_scene::ClipShape::rect(scope.pane));
        }
        if !ctx.in_motion() {
            match scope.layer {
                Some(layer) => ctx.record_page_on(self.stack, self.page.key, scope.start, layer, scope.pane),
                None => ctx.record_page(self.stack, self.page.key, scope.start, scope.pane),
            }
        }
        if let PageMotion::Uncover(progress) = scope.motion && let Some((leaving_key, leaving)) = &scope.leaving {
            let dir = if self.swipe.is_rtl() && !self.look.transition().vertical() { -1.0 } else { 1.0 };
            ctx.with_clip_id(scope.clip, |ctx| {
                self.dim(ctx, scope.pane, 1.0 - progress);
                let at = self.page_layer(ctx, *leaving_key, dir * self.extent(scope.pane) * progress);
                if let Some(cover) = self.look.cover() {
                    ctx.with_transform(at, |ctx| self.paint_cover(ctx, scope.pane, cover));
                }
                self.replay_page(ctx, leaving, *leaving_key, at);
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogSlot {
    Header,
    Body,
    Footer,
}

pub struct DialogSurface<'a, C, T, O> {
    pub class: C,
    pub viewport: [f32; 2],
    pub layout: DialogLayout,
    pub role: Role,
    pub author: &'a str,
    pub label: &'a str,
    pub description: &'a str,
    pub parent: NodeId,
    pub dialog: NodeId,
    pub initial_focus: NodeId,
    pub modal: bool,
    pub scrim: T,
    pub card: T,
    pub owner: O,
    pub motion: DialogMotion,
}

impl<C: Copy, T, O: Copy> DialogSurface<'_, C, T, O> {
    pub fn paint<Th: DialogCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        slot: impl FnMut(&mut PaintCtx<'_, T, O>, &DialogStyle, DialogSlot, Rect),
    ) {
        self.paint_with_adornment(ctx, theme, slot, |_, _| {});
    }

    pub fn paint_with_adornment<Th: DialogCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut slot: impl FnMut(&mut PaintCtx<'_, T, O>, &DialogStyle, DialogSlot, Rect),
        adornment: impl FnOnce(&mut PaintCtx<'_, T, O>, &DialogStyle),
    ) {
        let style = theme.dialog_style(self.class, ctx.tone, Interaction::NONE);
        let screen = Rect::new(0.0, 0.0, self.viewport[0], self.viewport[1]);
        let motion = match self.motion.present {
            Presented::Floating | Presented::Panel => style.motion.dialog(ctx.reduced_motion()),
            Presented::Slide => style.motion.sheet([0.0, 1.0]),
            Presented::Page => style.motion.page_slide(self.layout.card.max_y()),
            Presented::BottomSheet => style.motion.bottom_sheet((self.viewport[1] - self.layout.card.y).max(0.0), ctx.reduced_motion()),
        };
        let dismiss = self.motion.pull.and_then(|pull| pull.dismiss.map(|(settle, travel)| (settle, pull.offset, travel)));
        if self.modal {
            if style.scrim.0[3] > 0.0 {
                let scrim_exit = dismiss.map(|(settle, _, travel)| crate::retained::SurfaceExit::FadeSettle { settle, travel });
                ctx.surface_with_exit(("scrim", self.dialog), motion.faded(), self.motion.transform, [0.0; 2], scrim_exit, |ctx| {
                    ctx.declare(screen).fill(style.scrim).finish()
                });
            }
            ctx.hit_unconditional(screen, self.scrim);
        }
        let DialogLayout { card, header, body, footer, body_overflow } = self.layout;
        let pivot = if self.motion.present == Presented::Floating { [self.viewport[0] * 0.5, self.viewport[1] * 0.5] } else { [card.x + card.width * 0.5, card.y + card.height * 0.5] };
        let modal = self.modal;
        let pull = self.motion.pull.map(|pull| (pull.transform, [0.0, pull.offset]));
        let card_exit = dismiss.map(|(settle, captured, travel)| crate::retained::SurfaceExit::SlideSettle { settle, captured, travel });
        ctx.surface_with_exit(self.dialog, motion, self.motion.transform, pivot, card_exit, |ctx| ctx.translated(pull, |ctx| {
            ctx.box_shadows_shaped(card, Radii::uniform(style.radius), style.shape, &style.shadows);
            let surface = ctx.declare(card).radius(style.radius).shape(style.shape);
            match style.glass {
                Some(mode) => surface.glass(style.surface_fill, mode),
                None => surface.fill(style.surface_fill),
            }.finish();
            ctx.hit_unconditional(card, self.card);
            let mut slots = |ctx: &mut PaintCtx<'_, T, O>| {
                if header.height > 0.0 { slot(ctx, &style, DialogSlot::Header, header); }
                if body.height > 0.0 {
                    let content = Rect::new(body.x, body.y, body.width, body.height + body_overflow);
                    ctx.with_clip(body, Radii::ZERO, |ctx| slot(ctx, &style, DialogSlot::Body, content));
                }
                if footer.height > 0.0 { slot(ctx, &style, DialogSlot::Footer, footer); }
            };
            if modal {
                ctx.with_modal_focus(ModalFocus { scope: FocusScopeId::modal(self.dialog), initial: self.initial_focus }, slots);
            } else {
                slots(ctx);
            }
            if style.surface_border.width > 0.0 && style.surface_border.color.0[3] > 0.0 {
                ctx.declare(card).radius(style.radius).shape(style.shape).border(style.surface_border).finish();
            }
            if style.highlight.0[3] > 0.0 {
                ctx.declare(card).radius(style.radius).shape(style.shape).border(Border::new(style.highlight, 1.0)).finish();
            }
            adornment(ctx, &style);
        }));
        ctx.a11y_owned(Some(self.parent), self.dialog, self.owner, || {
            let mut node = container_node(self.role, self.author, self.label, ak_rect(card), Vec::new());
            if modal { node.set_modal(); }
            if !self.description.is_empty() { node.set_description(self.description); }
            node
        });
    }
}

pub struct DialogResponse<'a, B> {
    pub label: &'a str,
    pub class: B,
    pub hit: LocalHit,
    pub node: NodeId,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertWidths {
    pub heading: f32,
    pub body: f32,
    pub responses: Vec<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AlertSpacing {
    pub inset: f32,
    pub top: f32,
    pub heading_body: f32,
    pub before_child: [f32; 2],
    pub before_responses: f32,
}

pub struct AlertContent<'a, B, O> {
    pub heading: &'a str,
    pub body: &'a str,
    pub responses: &'a [DialogResponse<'a, B>],
    pub gap: f32,
    pub stacked: bool,
    pub spacing: AlertSpacing,
    pub dialog: NodeId,
    pub owner: O,
}

impl<B: Copy, O: Copy + Eq + Hash> AlertContent<'_, B, O> {
    pub fn widths<T, Th: ButtonCatalog<Class = B>>(&self, ctx: &PaintCtx<'_, T, O>, theme: &Th, style: &DialogStyle) -> AlertWidths {
        let natural = |text: &str, style: TypeStyle| ctx.measure_text(text, style, None).width;
        AlertWidths {
            heading: natural(self.heading, style.heading),
            body: natural(self.body, style.body),
            responses: self.responses.iter().map(|response| {
                let button = theme.button_style(response.class, ctx.tone, Interaction::NONE);
                natural(response.label, button.text) + button.pad_x * 2.0
            }).collect(),
        }
    }

    fn message(&self, ctx: &PaintCtx<'_, impl Sized, O>, style: &DialogStyle, width: f32) -> [f32; 2] {
        let wrapped = |text: &str, style: TypeStyle| if text.is_empty() { 0.0 } else {
            ctx.measure_text(text, style, Some(width)).height.max(style.line_height)
        };
        [wrapped(self.heading, style.heading), wrapped(self.body, style.body)]
    }

    pub fn heights<T>(&self, ctx: &PaintCtx<'_, T, O>, style: &DialogStyle, width: f32, child: bool) -> [f32; 3] {
        let s = &self.spacing;
        let [heading, body] = self.message(ctx, style, width);
        let rows = if self.stacked { self.responses.len() } else { self.responses.len().min(1) } as f32;
        let footer = if rows > 0.0 { s.before_responses + rows * style.response_height + (rows - 1.0).max(0.0) * self.gap } else { 0.0 };
        let shown = heading > 0.0 || body > 0.0;
        let message = if shown { (s.top - s.inset).max(0.0) + heading } else { 0.0 }
            + if body > 0.0 { s.heading_body + body } else { 0.0 }
            + if child && shown { s.before_child[usize::from(body > 0.0)] } else { 0.0 };
        [message, 0.0, footer]
    }

    pub fn paint<Th: ButtonCatalog<Class = B>>(
        &self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &Th, style: &DialogStyle, slot: DialogSlot, rect: Rect,
    ) {
        let s = &self.spacing;
        match slot {
            DialogSlot::Header => {
                let [heading, body] = self.message(ctx, style, rect.width);
                let top = rect.y + (s.top - s.inset).max(0.0);
                ctx.declare(Rect::new(rect.x, top, rect.width, heading)).text(self.heading, style.heading, style.heading_color, TextAlign::Center).max_lines(None).finish();
                if body > 0.0 {
                    ctx.declare(Rect::new(rect.x, top + heading + s.heading_body, rect.width, body)).text(self.body, style.body, style.body_color, TextAlign::Center).max_lines(None).finish();
                }
            }
            DialogSlot::Body => {}
            DialogSlot::Footer => {
                let rect = Rect::new(rect.x, rect.y + s.before_responses, rect.width, (rect.height - s.before_responses).max(0.0));
                let count = self.responses.len().max(1) as f32;
                let width = (rect.width - self.gap * (count - 1.0)) / count;
                for (index, response) in self.responses.iter().enumerate() {
                    let step = index as f32;
                    let button = if self.stacked {
                        let row = (self.responses.len() - 1 - index) as f32;
                        Rect::new(rect.x, rect.y + row * (style.response_height + self.gap), rect.width, style.response_height)
                    } else {
                        Rect::new(rect.x + step * (width + self.gap), rect.y, width, style.response_height)
                    };
                    let state = MountedButton { hit: response.hit, node: response.node, enabled: response.enabled }
                        .bind(ctx, self.owner, button, ButtonParent::Node(self.dialog), || action_button(response.label, button));
                    Button::new(response.class, button).label(response.label).state(state.with(Interaction::DISABLED, !response.enabled)).paint(ctx, theme);
                }
            }
        }
    }
}

pub struct DialogFooter<'a, B, O> {
    pub responses: &'a [DialogResponse<'a, B>],
    pub lead: usize,
    pub gap: f32,
    pub dialog: NodeId,
    pub owner: O,
}

impl<B: Copy, O: Copy + Eq + Hash> DialogFooter<'_, B, O> {
    fn response_width<Th: ButtonCatalog<Class = B>>(ctx: &PaintCtx<'_, LocalHit, O>, theme: &Th, response: &DialogResponse<'_, B>) -> f32 {
        let text = theme.button_style(response.class, ctx.tone, Interaction::NONE);
        ctx.measure_text(response.label, text.text, None).width.ceil() + text.pad_x * 2.0
    }

    pub fn width<Th: ButtonCatalog<Class = B>>(&self, ctx: &PaintCtx<'_, LocalHit, O>, theme: &Th) -> f32 {
        self.responses.iter().map(|response| Self::response_width(ctx, theme, response) + self.gap).sum::<f32>() - if self.responses.is_empty() { 0.0 } else { self.gap }
    }

    pub fn paint<Th: ButtonCatalog<Class = B>>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &Th, style: &DialogStyle, rect: Rect) {
        let height = style.response_height.min(rect.height);
        let widths: Vec<f32> = self.responses.iter().map(|response| Self::response_width(ctx, theme, response)).collect();
        let lead = self.lead.min(widths.len());
        let mut xs = vec![rect.x; widths.len()];
        for index in 1..lead { xs[index] = xs[index - 1] + widths[index - 1] + self.gap; }
        let mut right = rect.max_x();
        for index in (lead..widths.len()).rev() { xs[index] = right - widths[index]; right = xs[index] - self.gap; }
        for index in (0..lead).chain((lead..widths.len()).rev()) {
            let response = &self.responses[index];
            let button = Rect::new(xs[index], rect.y + (rect.height - height) * 0.5, widths[index], height);
            let state = MountedButton { hit: response.hit, node: response.node, enabled: response.enabled }
                .bind(ctx, self.owner, button, ButtonParent::Node(self.dialog), || action_button(response.label, button));
            Button::new(response.class, button).label(response.label).state(state.with(Interaction::DISABLED, !response.enabled)).paint(ctx, theme);
        }
    }
}

pub struct DialogHeaderButton<'a, B> {
    pub label: &'a str,
    pub icon: Option<&'static str>,
    pub inset: f32,
    pub class: B,
    pub hit: LocalHit,
    pub node: NodeId,
    pub enabled: bool,
}

pub struct DialogHeaderBar<'a, B, O> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub start: Option<DialogHeaderButton<'a, B>>,
    pub end: Option<DialogHeaderButton<'a, B>>,
    pub dialog: NodeId,
    pub owner: O,
}

impl<B: Copy, O: Copy + Eq + Hash> DialogHeaderBar<'_, B, O> {
    pub fn paint<Th: ButtonCatalog<Class = B>>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &Th, style: &DialogStyle, rect: Rect) {
        let height = style.response_height.min(rect.height);
        let y = rect.y + (rect.height - height) * 0.5;
        let width = |button: &DialogHeaderButton<'_, B>, ctx: &PaintCtx<'_, LocalHit, O>| match button.icon {
            Some(_) => height,
            None => {
                let style = theme.button_style(button.class, ctx.tone, Interaction::NONE);
                ctx.measure_text(button.label, style.text, None).width.ceil() + style.pad_x * 2.0
            }
        };
        let start = self.start.as_ref().map(|button| (button, Rect::new(rect.x, y, width(button, ctx), height)));
        let end = self.end.as_ref().map(|button| {
            let w = width(button, ctx);
            (button, Rect::new(rect.max_x() - w, y, w, height))
        });
        let left = start.map_or(rect.x, |(_, r)| r.max_x() + style.gap);
        let right = end.map_or(rect.max_x(), |(_, r)| r.x - style.gap).max(left);
        let subtitle = self.subtitle.filter(|s| !s.is_empty()).map(|subtitle| (subtitle, crate::TypeStyle {
            size: (style.body.size - 1.0).max(10.0),
            line_height: (style.body.line_height - 2.0).max(12.0),
            ..style.body
        }));
        let measure = |text: &str, type_style| ctx.measure_text(text, type_style, None).width.ceil();
        let block = subtitle.map_or(0.0, |(text, type_style)| measure(text, type_style)).max(measure(self.title, style.heading)).min(right - left);
        let x = (rect.x + (rect.width - block) * 0.5).clamp(left, (right - block).max(left));
        let total_h = style.heading.line_height + subtitle.map_or(0.0, |(_, sub)| sub.line_height);
        let title = Rect::new(x, rect.y + (rect.height - total_h) * 0.5, block, style.heading.line_height);
        if block >= 1.0 {
            ctx.declare(title).text(self.title, style.heading, style.heading_color, TextAlign::Center)
                .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            if let Some((subtitle, sub_style)) = subtitle {
                ctx.declare(Rect::new(x, title.max_y(), block, sub_style.line_height)).text(subtitle, sub_style, style.body_color, TextAlign::Center)
                    .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            }
        }
        for (button, r) in start.into_iter().chain(end) {
            let state = MountedButton { hit: button.hit, node: button.node, enabled: button.enabled }
                .bind(ctx, self.owner, r, ButtonParent::Node(self.dialog), || action_button(button.label, r));
            let painted = Button::new(button.class, r.expand(-button.inset)).state(state.with(Interaction::DISABLED, !button.enabled));
            match button.icon {
                Some(icon) => painted.icon(icon).paint(ctx, theme),
                None => painted.label(button.label).paint(ctx, theme),
            };
        }
    }
}

pub struct DialogScrollArea<'a, K, C> {
    pub pool: &'a StableTransformPool<K>,
    pub key: K,
    pub class: C,
    pub viewport: Rect,
    pub content_height: f32,
    pub scrollbars: &'a crate::ScrollbarReveal,
}

impl crate::ScrollView {
    pub fn paint<K: Eq + Hash, T, O, C: Copy, Th: ScrollbarCatalog<Class = C>, R>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, area: DialogScrollArea<'_, K, C>, target: T,
        content: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect) -> R,
    ) -> R {
        self.paint_at(ctx, theme, area, self.offset_y(), target, content)
    }

    pub fn paint_at<K: Eq + Hash, T, O, C: Copy, Th: ScrollbarCatalog<Class = C>, R>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, area: DialogScrollArea<'_, K, C>, offset_y: f32, target: T,
        content: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect) -> R,
    ) -> R {
        let DialogScrollArea { pool, key, class, viewport, content_height, scrollbars } = area;
        let spec = ScrollSpec { key, viewport, content_height, offset_y, axis: contact_gestures::Axis::Vertical };
        let guard = ctx.begin_scroll(pool, spec, |_, _| target);
        let result = content(ctx, Rect::new(viewport.x, viewport.y, viewport.width, content_height.max(viewport.height)));
        if let Some(presentation) = scrollbars.presentation(self.key(), self.has_active_drag()) {
            ctx.end_scroll_with_bar(guard, viewport, viewport.max_x(), class, Interaction::NONE, presentation, theme);
        } else {
            ctx.end_scroll(guard);
        }
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKeyAction {
    Back,
    Commit,
    Move(i32),
    QueryEdited,
    Editing,
}

pub struct SearchDialogState {
    field: TextField,
    param_key: Option<String>,
    clear_on_escape: bool,
    results: ScrollView,
    reveal: Cell<bool>,
    stop_motion: Cell<bool>,
    body_height: Cell<f32>,
    revealed: Cell<Option<(f32, f32)>>,
}

impl SearchDialogState {
    pub fn new(results: ScrollAreaKey) -> Self {
        Self { field: TextField::new(TextFieldKind::Search), param_key: None, clear_on_escape: false, results: ScrollView::new(results), reveal: Cell::new(false), stop_motion: Cell::new(false), body_height: Cell::new(0.0), revealed: Cell::new(None) }
    }

    pub fn with_clear_on_escape(mut self) -> Self {
        self.clear_on_escape = true;
        self
    }

    pub fn sync(&mut self, open: bool, param: Option<&str>, initial: &str, font_size: f32) -> Option<bool> {
        if self.field.is_open() == open && (!open || self.param_key.as_deref() == param) { return None; }
        self.param_key = param.map(str::to_owned);
        if open {
            let opening = !self.field.is_open();
            self.field.open(initial, font_size, 1.0);
            if param.is_none() { self.field.move_to_end(); }
            if opening { self.results = ScrollView::new(self.results.key()); }
        } else {
            self.field.close();
        }
        Some(open)
    }

    pub fn field(&self) -> &TextField { &self.field }
    pub fn field_mut(&mut self) -> &mut TextField { &mut self.field }
    pub fn results(&self) -> &ScrollView { &self.results }
    pub fn results_mut(&mut self) -> &mut ScrollView { &mut self.results }

    pub fn reveal_selection(&self) {
        self.reveal.set(true);
        self.stop_motion.set(true);
    }

    pub fn sync_reveal<Msg>(&mut self) -> Update<Msg> {
        let revealed = self.revealed.take();
        if !self.stop_motion.take() && revealed.is_none() { return Update::ignored() }
        let mut update = self.results.stop_motion();
        if let Some((offset, max_scroll)) = revealed { self.results.apply_offset(offset, max_scroll, &mut update); }
        update
    }

    pub fn paint_results<K: Eq + Hash, T, O, C: Copy, Th: ScrollbarCatalog<Class = C>, R>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, area: DialogScrollArea<'_, K, C>, selected: Option<(f32, f32)>, target: T,
        content: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect, f32) -> R,
    ) -> R {
        let offset = self.results_offset(selected, area.viewport.height, area.content_height);
        self.results.paint_at(ctx, theme, area, offset, target, |ctx, rect| content(ctx, rect, offset))
    }

    fn results_offset(&self, selected: Option<(f32, f32)>, viewport: f32, content: f32) -> f32 {
        let offset = self.results.offset_y();
        let resized = self.body_height.replace(viewport) != viewport;
        let reveal = self.reveal.replace(false);
        if !(reveal || resized) || viewport <= 0.0 { return offset; }
        let max_scroll = (content - viewport).max(0.0);
        let delta = match selected {
            Some((row_y, row_h)) => crate::widget::scrollbar::reveal_delta(row_y, row_h, offset, viewport, crate::widget::RevealAlign::Nearest),
            None if reveal => -offset,
            None => 0.0,
        };
        let next = (offset + delta).clamp(0.0, max_scroll);
        self.revealed.set(Some((next, max_scroll)));
        next
    }

    pub fn handle_key(&mut self, key: &KeyPress, allow_move: bool) -> Option<Update<SearchKeyAction>> {
        if !self.field.is_open() { return None; }
        if !self.field.is_composing() && matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN) {
            return allow_move.then(|| Update::intent(SearchKeyAction::Move(if key.keysym == KEYSYM_UP { -1 } else { 1 })));
        }
        let update = self.field.key(key);
        if self.clear_on_escape
            && self.param_key.is_none()
            && matches!(update.intents_iter().next(), Some(TextFieldEvent::Cancelled))
            && !self.field.text().is_empty()
        {
            return Some(Self::action(self.field.set_text("")));
        }
        Some(Self::action(update))
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> Option<Update<SearchKeyAction>> {
        if !self.field.is_open() { return None; }
        Some(Self::action(self.field.ime(ime)))
    }

    fn action(update: Update<TextFieldEvent>) -> Update<SearchKeyAction> {
        let action = match update.intents_iter().next() {
            Some(TextFieldEvent::Cancelled) => SearchKeyAction::Back,
            Some(TextFieldEvent::Submitted(_)) => SearchKeyAction::Commit,
            Some(TextFieldEvent::Edited(_)) => SearchKeyAction::QueryEdited,
            Some(TextFieldEvent::Blurred(_)) | None => SearchKeyAction::Editing,
        };
        let mut out = update
            .effects_iter()
            .fold(Update::intent(action), |out, effect| out.with_effect(effect.clone()));
        if let Some(node) = update.blurred() {
            out = out.with_blur(node);
        }
        out
    }

    pub fn committed_text(&self) -> String { self.field.value() }

    pub fn query_text(&self) -> String { self.field.text().to_owned() }
}

pub struct SearchDialogIds<'a> {
    pub parent: NodeId,
    pub dialog: NodeId,
    pub input: NodeId,
    pub close: NodeId,
    pub results: NodeId,
    pub dialog_author: &'a str,
    pub input_author: &'a str,
    pub close_author: &'a str,
    pub results_author: &'a str,
    pub result_prefix: &'a str,
}

pub struct SearchResult<S> {
    pub label: S,
    pub location: S,
    pub shortcut: S,
    pub description: S,
    pub checked: bool,
    pub enabled: bool,
    pub hit: LocalHit,
    pub node: NodeId,
}

pub struct SearchResultsScroll<'a, K, B> {
    pub pool: &'a StableTransformPool<K>,
    pub key: K,
    pub class: B,
    pub scrollbars: &'a crate::ScrollbarReveal,
    pub hit: LocalHit,
}

pub struct SearchDialog<'a, C, F, O, K, B> {
    pub class: C,
    pub field_class: F,
    pub viewport: [f32; 2],
    pub frame: DialogFrame,
    pub row_h: f32,
    pub row_gap: f32,
    pub state: &'a SearchDialogState,
    pub results: SearchResultsScroll<'a, K, B>,
    pub unit: &'a str,
    pub detail: &'a str,
    pub empty: &'a str,
    pub dialog_title: &'a str,
    pub input_label: &'a str,
    pub placeholder: &'a str,
    pub close_label: &'a str,
    pub results_label: &'a str,
    pub announcement: &'a str,
    pub selected: Option<usize>,
    pub show_results: bool,
    pub result_count: usize,
    pub scrim: LocalHit,
    pub card: LocalHit,
    pub input_hit: LocalHit,
    pub close_hit: Option<LocalHit>,
    pub owner: O,
    pub transform: TransformId,
    pub ids: SearchDialogIds<'a>,
}

const SEARCH_CHECK_SIZE: f32 = 16.0;
const SEARCH_ROW_PAD: f32 = 12.0;
const SEARCH_LOCATION_MIN_WIDTH: f32 = 32.0;
const SEARCH_DETAIL_LINES: u32 = 2;

impl<C: Copy, F: Copy, O: Copy + Eq + Hash, K: Clone + Eq + Hash, B: Copy> SearchDialog<'_, C, F, O, K, B> {
    pub fn layout<Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F>>(
        &self,
        ctx: &PaintCtx<'_, LocalHit, O>,
        theme: &Th,
    ) -> DialogLayout {
        self.layout_for(ctx, theme, if self.show_results { self.result_count } else { 0 }, self.detail_lines(ctx, theme))
    }

    fn detail_lines<Th: DialogCatalog<Class = C>>(&self, ctx: &PaintCtx<'_, LocalHit, O>, theme: &Th) -> u32 {
        if self.detail.is_empty() { return 0; }
        let room = self.frame.width.min(self.frame.area.width) - (self.frame.inset + SEARCH_ROW_PAD) * 2.0;
        let style = theme.dialog_style(self.class, ctx.tone, Interaction::NONE).body;
        if ctx.measure_text(self.detail, style, None).width.ceil() <= room { 1 } else { SEARCH_DETAIL_LINES }
    }

    pub fn layout_for<Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F>>(
        &self,
        ctx: &PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        rows: usize,
        detail_lines: u32,
    ) -> DialogLayout {
        let empty = self.show_results && rows == 0 && !self.empty.is_empty();
        let rows_h = if empty { self.row_h } else { (rows as f32 * (self.row_h + self.row_gap) - self.row_gap).max(0.0) };
        let detail_h = if detail_lines == 0 { 0.0 } else {
            detail_lines as f32 * theme.dialog_style(self.class, ctx.tone, Interaction::NONE).body.line_height + (self.frame.inset - self.frame.gap).max(0.0)
        };
        let bar_h = self.field_style(ctx, theme).height;
        self.frame.layout([bar_h, rows_h, detail_h])
    }

    fn field_style<Th: TextInputCatalog<Class = F>>(&self, ctx: &PaintCtx<'_, LocalHit, O>, theme: &Th) -> TextInputStyle {
        theme.text_input_style(self.field_class, TextFieldKind::Search, ctx.tone, Interaction::FOCUSED)
    }

    pub fn paint<S: AsRef<str>, Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F> + ScrollbarCatalog<Class = B>>(
        self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        mut result_item: impl FnMut(usize) -> SearchResult<S>,
    ) {
        let layout = self.layout(ctx, theme);
        let ids = &self.ids;
        let surface = DialogSurface {
            class: self.class, viewport: self.viewport, layout, role: Role::Dialog,
            author: ids.dialog_author, label: self.dialog_title, description: "",
            parent: ids.parent, dialog: ids.dialog, initial_focus: ids.input, modal: true,
            scrim: self.scrim, card: self.card, owner: self.owner,
            motion: DialogMotion { transform: self.transform, present: Presented::Floating, pull: None },
        };
        surface.paint(ctx, theme, |ctx, style, slot, rect| {
            self.paint_slot(ctx, theme, style, layout, (slot, rect), &mut result_item);
        });
    }

    pub fn paint_embedded<S: AsRef<str>, Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F> + ScrollbarCatalog<Class = B>>(
        &self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        mut result_item: impl FnMut(usize) -> SearchResult<S>,
    ) -> DialogLayout {
        let layout = self.layout(ctx, theme);
        let style = theme.dialog_style(self.class, ctx.tone, Interaction::NONE);
        ctx.with_modal_focus(ModalFocus { scope: FocusScopeId::modal(self.ids.dialog), initial: self.ids.input }, |ctx| {
            self.paint_body(ctx, theme, &style, layout, &mut result_item);
        });
        let ids = &self.ids;
        ctx.a11y_owned(Some(ids.parent), ids.dialog, self.owner, || {
            let mut node = container_node(Role::Dialog, ids.dialog_author, self.dialog_title, ak_rect(layout.card), Vec::new());
            node.set_modal();
            node
        });
        layout
    }

    pub fn paint_body<S: AsRef<str>, Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F> + ScrollbarCatalog<Class = B>>(
        &self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        style: &DialogStyle,
        layout: DialogLayout,
        result_item: &mut impl FnMut(usize) -> SearchResult<S>,
    ) {
        let DialogLayout { header, body, footer, body_overflow, .. } = layout;
        if header.height > 0.0 {
            self.paint_slot(ctx, theme, style, layout, (DialogSlot::Header, header), result_item);
        }
        if body.height > 0.0 {
            let content = Rect::new(body.x, body.y, body.width, body.height + body_overflow);
            ctx.with_clip(body, Radii::ZERO, |ctx| {
                self.paint_slot(ctx, theme, style, layout, (DialogSlot::Body, content), result_item);
            });
        }
        if footer.height > 0.0 {
            self.paint_slot(ctx, theme, style, layout, (DialogSlot::Footer, footer), result_item);
        }
    }

    fn paint_slot<S: AsRef<str>, Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F> + ScrollbarCatalog<Class = B>>(
        &self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        style: &DialogStyle,
        layout: DialogLayout,
        (slot, rect): (DialogSlot, Rect),
        result_item: &mut impl FnMut(usize) -> SearchResult<S>,
    ) {
        let rows = if self.show_results { self.result_count } else { 0 };
        let empty = self.show_results && rows == 0 && !self.empty.is_empty();
        let ids = &self.ids;
        match slot {
            DialogSlot::Header => self.paint_bar(ctx, theme, style, rect),
            DialogSlot::Body if !self.show_results => {}
            DialogSlot::Body if empty => {
                let line = style.body.line_height;
                if line <= layout.body.height + 1e-3 {
                    let h = self.row_h.min(layout.body.height);
                    ctx.with_clip(layout.body, Radii::ZERO, |ctx| {
                        ctx.declare(Rect::new(rect.x, rect.y + (h - line) * 0.5, rect.width, line))
                            .text(self.empty, style.body, style.row_disabled_color, TextAlign::Center).max_lines(Some(1)).finish();
                    });
                }
            }
            DialogSlot::Body => {
                let declare = ctx.declares_a11y();
                let line = style.row_text.line_height;
                let step = self.row_h + self.row_gap;
                let viewport = layout.body;
                let content_height = (rows as f32 * step - self.row_gap).max(0.0);
                let scroll = &self.results;
                let area = DialogScrollArea { pool: scroll.pool, key: scroll.key.clone(), class: scroll.class, viewport, content_height, scrollbars: scroll.scrollbars };
                let result_ids = self.state.paint_results(ctx, theme, area, self.selected.map(|index| (index as f32 * step, self.row_h)), scroll.hit, |ctx, content, _| {
                    let mut result_ids = Vec::new();
                    for idx in 0..rows {
                        let row = Rect::new(content.x, content.y + idx as f32 * step, content.width, self.row_h);
                        let SearchResult { label, location, shortcut, description, checked, enabled, hit: target, node: rid } = result_item(idx);
                        let state = if enabled { ctx.interaction_for_owned(&self.owner, &target, Some(rid)) } else { Interaction::NONE };
                        let face = theme.dialog_style(self.class, ctx.tone, state);
                        let row_radius = face.row_radius.min(row.height * 0.5);
                        if self.selected == Some(idx) {
                            ctx.declare(row).radius(row_radius).fill(face.row_selected_fill).border(face.row_selected_border).finish();
                        } else if face.row_fill.0[3] > 0.0 {
                            ctx.declare(row).radius(row_radius).fill(face.row_fill).finish();
                        }
                        let fg = if enabled { style.row_text_color } else { style.row_disabled_color };
                        let mut right = row.max_x() - SEARCH_ROW_PAD;
                        if !shortcut.as_ref().is_empty() {
                            let width = ctx.measure_text(shortcut.as_ref(), style.row_text, None).width.ceil();
                            right -= width;
                            ctx.declare(Rect::new(right, row.y + (row.height - line) * 0.5, width, line))
                                .text(shortcut.as_ref(), style.row_text, style.row_disabled_color, TextAlign::End).max_lines(Some(1)).finish();
                            right -= SEARCH_ROW_PAD;
                        }
                        if checked {
                            right -= SEARCH_CHECK_SIZE;
                            ctx.declare(Rect::new(right, row.y + (row.height - SEARCH_CHECK_SIZE) * 0.5, SEARCH_CHECK_SIZE, SEARCH_CHECK_SIZE))
                                .icon(style.check_icon, fg, Some(SEARCH_CHECK_SIZE)).finish();
                            right -= SEARCH_ROW_PAD;
                        }
                        let text = Rect::new(row.x + SEARCH_ROW_PAD, row.y + (row.height - line) * 0.5, (right - row.x - SEARCH_ROW_PAD).max(8.0), line);
                        ctx.declare(text).text(label.as_ref(), style.row_text, fg, TextAlign::Start).max_lines(Some(1)).finish();
                        if !location.as_ref().is_empty() {
                            let x = text.x + ctx.measure_text(label.as_ref(), style.row_text, None).width.ceil() + SEARCH_ROW_PAD;
                            let line = style.body.line_height;
                            if right - x >= SEARCH_LOCATION_MIN_WIDTH {
                                ctx.declare(Rect::new(x, row.y + (row.height - line) * 0.5, right - x, line))
                                    .text(location.as_ref(), style.body, style.row_disabled_color, TextAlign::Start)
                                    .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                            }
                        }
                        ctx.hit(row, target);
                        if declare {
                            ctx.a11y_owned_scrolled(None, rid, self.owner, row, viewport, || {
                                let mut node = labeled_node(Role::Button, format!("{}{idx}", ids.result_prefix), label.as_ref(), Some(row));
                                if !description.as_ref().is_empty() { node.set_description(description.as_ref()); }
                                if checked { node.set_toggled(accesskit::Toggled::True); }
                                set_click_enabled(&mut node, enabled);
                                node
                            });
                            result_ids.push(rid);
                        }
                    }
                    result_ids
                });
                if !result_ids.is_empty() {
                    ctx.a11y(Some(ids.dialog), ids.results, || {
                        container_node(Role::Group, ids.results_author, self.results_label, ak_rect(viewport), result_ids)
                    });
                }
            }
            DialogSlot::Footer => {
                let lines = self.detail_lines(ctx, theme);
                let height = (lines as f32 * style.body.line_height).min(rect.height);
                ctx.declare(Rect::new(rect.x + SEARCH_ROW_PAD, rect.max_y() - height, (rect.width - SEARCH_ROW_PAD * 2.0).max(0.0), height))
                    .text(self.detail, style.body, style.row_disabled_color, TextAlign::Start).text_truncate(ctk_scene::TextTruncate::Ellipsis)
                    .max_lines(Some(lines)).finish();
            }
        }
    }

    fn paint_bar<Th: DialogCatalog<Class = C> + TextInputCatalog<Class = F>>(
        &self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &Th, style: &DialogStyle, rect: Rect,
    ) {
        let ids = &self.ids;
        let icon_size = self.field_style(ctx, theme).icon.map_or(SEARCH_CHECK_SIZE, |(_, size)| size);
        let close_rect = self.close_hit.map(|_| Rect::new(rect.max_x() - rect.height, rect.y, rect.height, rect.height));
        let unit_width = if self.unit.is_empty() { 0.0 } else { ctx.measure_text(self.unit, style.body, None).width.ceil() + self.frame.gap };
        let right_edge = close_rect.map_or(rect.max_x(), |r| r.x - self.frame.gap);
        let input_rect = Rect::new(rect.x, rect.y, (right_edge - unit_width - rect.x).max(80.0), rect.height);
        if !self.unit.is_empty() {
            let line = style.body.line_height;
            ctx.declare(Rect::new(input_rect.max_x() + self.frame.gap, rect.y + (rect.height - line) * 0.5, unit_width - self.frame.gap, line))
                .text(self.unit, style.body, style.row_disabled_color, TextAlign::Start).max_lines(Some(1)).finish();
        }
        let field_state = if self.close_hit.is_some() {
            Interaction::FOCUSED
        } else {
            ctx.interaction_for_owned(&self.owner, &self.input_hit, Some(ids.input))
        };
        TextFieldView {
            class: self.field_class, field: &self.state.field, rect: input_rect,
            state: field_state, placeholder: Some(self.placeholder).filter(|text| !text.is_empty()), invalid: false,
        }.paint(ctx, theme);
        self.state.field.set_node(ids.input);
        self.state.field.place(Some(input_rect));
        ctx.hit(input_rect, self.input_hit);
        MountedFocus::Text.register(ctx, self.owner, self.input_hit, ids.input);
        if let Some((close_hit, close_rect)) = self.close_hit.zip(close_rect) {
            let close = theme.dialog_style(self.class, ctx.tone, ctx.interaction_for_owned(&self.owner, &close_hit, Some(ids.close)));
            ctx.declare(close_rect)
                .radius(close.row_radius.min(close_rect.height * 0.5)).fill(close.close_fill).border(close.close_border)
                .icon(close.close_icon, close.close_icon_color, Some(icon_size))
                .finish();
            ctx.hit(close_rect, close_hit);
        }
        if !ctx.declares_a11y() { return; }
        ctx.a11y(Some(ids.dialog), ids.input, || self.state.field.accessibility(ids.input_author, self.input_label, input_rect, false));
        ctx.a11y(Some(ids.input), crate::a11y::text_run_id(ids.input), || self.state.field.text_run(input_rect));
        if let Some(close_rect) = close_rect {
            ctx.a11y(Some(ids.dialog), ids.close, || labeled_button(ids.close_author, self.close_label, close_rect));
        }
        if !self.announcement.is_empty() {
            ctx.a11y(Some(ids.dialog), crate::a11y::keyed_node(ids.input.0, "announcement"), || {
                let mut node = label_node("command-announcement", self.announcement, input_rect);
                node.set_live(accesskit::Live::Polite);
                node
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionSnapshot;
    use crate::mount::MountRegistry;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultButtonClass, DefaultClass, DefaultDialogClass, DefaultTheme};

    #[test]
    fn alert_and_search_surfaces_trap_focus_and_own_card_presses() {
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"dialogs");
        let hit = |key| LocalHit::probe(mount, key);
        let viewport = [800.0, 600.0];
        let responses = [
            DialogResponse { label: "Cancel", class: DefaultButtonClass::Standard, hit: hit(3), node: NodeId(11), enabled: true },
            DialogResponse { label: "Save", class: DefaultButtonClass::Accent, hit: hit(4), node: NodeId(12), enabled: true },
        ];
        let spacing = AlertSpacing { inset: 24.0, top: 32.0, heading_body: 10.0, before_child: [24.0, 18.0], before_responses: 21.0 };
        let alert = AlertContent { heading: "Save?", body: "Unsaved changes", responses: &responses, gap: 12.0, stacked: true, spacing, dialog: NodeId(10), owner: 7 };
        let frame = DialogFrame { area: Rect::new(0.0, 0.0, viewport[0], viewport[1]), width: 320.0, align: DialogAlign::Center, inset: 24.0, gap: 0.0 };
        let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut out);
        let style = theme.dialog_style(DefaultDialogClass::Modal, ctx.tone, Interaction::NONE);
        let layout = frame.layout(alert.heights(&ctx, &style, frame.content_width(), false));
        assert_eq!(layout.footer.height, 21.0 + style.response_height * 2.0 + 12.0);
        let [heading, body] = alert.message(&ctx, &style, frame.content_width());
        assert_eq!(layout.header.height, 8.0 + heading + 10.0 + body, "the message area starts 32 px below the card and keeps 10 px under the heading");
        let [message, _, _] = alert.heights(&ctx, &style, frame.content_width(), true);
        assert_eq!(message, layout.header.height + 18.0, "a child sits 18 px below a body");
        assert_eq!(layout.card.max_y() - layout.footer.max_y(), 24.0);
        assert_eq!((layout.card.width, layout.body_overflow), (320.0, 0.0));
        DialogSurface {
            class: DefaultDialogClass::Modal, viewport, layout, role: Role::AlertDialog, author: "", label: "Save?",
            description: "Unsaved changes", parent: NodeId(1), dialog: NodeId(10), initial_focus: NodeId(12), modal: true,
            scrim: hit(1), card: hit(2), owner: 7, motion: DialogMotion { transform: TransformId::ROOT, present: Presented::Floating, pull: None },
        }.paint(&mut ctx, &theme, |ctx, style, slot, rect| alert.paint(ctx, &theme, style, slot, rect));
        let keys: Vec<u64> = out.hits.iter().map(|(_, h)| h.part_key).collect();
        assert_eq!(keys, [1, 2, 3, 4]);
        let top = |key| out.hits.iter().find(|(_, h)| h.part_key == key).map(|(r, _)| r.y).unwrap();
        assert!(top(4) < top(3), "stacked responses put the last response on top");
        let subtree = out.finish_owned(1, 7);
        let scope = FocusScopeId::modal(NodeId(10));
        assert_eq!(subtree.modal(), Some(ModalFocus { scope, initial: NodeId(12) }));
        let mut entries = Vec::new();
        subtree.emit_focus_entries_with(|entry, _| entries.push((entry.node, entry.scope)));
        assert_eq!(entries, [(NodeId(11), scope), (NodeId(12), scope)]);
        assert!(subtree.has_declared_a11y());

        let mut short = frame;
        short.area.height = 200.0;
        let squeezed = short.layout([24.0, 400.0, 34.0]);
        assert_eq!((squeezed.card.height, squeezed.body.height), (200.0, 94.0));
        assert_eq!(squeezed.body_overflow, 400.0 - squeezed.body.height);
        let sheet = DialogFrame { align: DialogAlign::Bottom, ..frame }.layout([24.0, 100.0, 34.0]);
        assert_eq!(sheet.card.max_y(), viewport[1], "a bottom sheet rests on the window's bottom edge");

        let mut search_state = SearchDialogState::new(ScrollAreaKey(3));
        let _ = search_state.sync(true, None, "zoom", 13.0);
        let (pool, scrollbars) = (StableTransformPool::<u64>::new(), crate::ScrollbarReveal::default());
        let mut search_out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        SearchDialog {
            class: DefaultDialogClass::Search, field_class: Default::default(), viewport,
            frame: DialogFrame { area: Rect::new(120.0, 48.0, 560.0, 552.0), width: 560.0, align: DialogAlign::Top, inset: 12.0, gap: 8.0 },
            row_h: 32.0, row_gap: 2.0, state: &search_state,
            results: SearchResultsScroll { pool: &pool, key: 3, class: DefaultClass, scrollbars: &scrollbars, hit: hit(8) }, unit: "px", detail: "Zooms the canvas in", empty: "No matches", dialog_title: "Search", input_label: "Query", placeholder: "Search",
            close_label: "Close", results_label: "Results", announcement: "", selected: Some(0), show_results: true, result_count: 1,
            scrim: hit(1), card: hit(2), input_hit: hit(5), close_hit: Some(hit(6)), owner: 7, transform: TransformId::ROOT,
            ids: SearchDialogIds {
                parent: NodeId(1), dialog: NodeId(30), input: NodeId(31),
                close: NodeId(33), results: NodeId(34),
                dialog_author: "dlg", input_author: "inp", close_author: "cls",
                results_author: "res", result_prefix: "row-",
            },
        }
        .paint(&mut PaintCtx::from_builder(&mut search_out), &theme, |_| SearchResult {
            label: "Zoom In", location: "View", shortcut: "Ctrl+=", description: "", checked: true, enabled: true, hit: hit(9), node: NodeId(300),
        });
        let keys: Vec<u64> = search_out.hits.iter().map(|(_, h)| h.part_key).collect();
        assert_eq!(keys, [1, 2, 5, 6, 8, 9]);
        let search = search_out.finish_owned(1, 7);
        assert_eq!(search.modal(), Some(ModalFocus { scope: FocusScopeId::modal(NodeId(30)), initial: NodeId(31) }));
    }

#[test]
    fn dialog_header_title_centers_when_it_fits_and_moves_toward_the_open_side_otherwise() {
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"header");
        let hit = |key| LocalHit::probe(mount, key);
        let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new([400.0, 100.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut out);
        let style = theme.dialog_style(DefaultDialogClass::Modal, ctx.tone, Interaction::NONE);
        let button = |key: u64| DialogHeaderButton { label: "Search", icon: Some("system-search-symbolic"), inset: 0.0, class: DefaultButtonClass::Standard, hit: hit(key), node: NodeId(20 + key), enabled: true };
        let title = "Preferences";
        let width = ctx.measure_text(title, style.heading, None).width.ceil();
        let side = style.response_height.min(34.0) + style.gap;
        let tight = Rect::new(0.0, 0.0, 2.0 * side + width - 8.0, 34.0);
        DialogHeaderBar { title, subtitle: None, start: Some(button(1)), end: None, dialog: NodeId(10), owner: 7u8 }.paint(&mut ctx, &theme, &style, tight);
        let wide = Rect::new(0.0, 50.0, 400.0, 34.0);
        DialogHeaderBar { title, subtitle: None, start: Some(button(2)), end: Some(button(3)), dialog: NodeId(10), owner: 7u8 }.paint(&mut ctx, &theme, &style, wide);
        let long = "A drawing name far too long for any header";
        let fractional = Rect::new(24.4, 0.0, 240.0, 34.0);
        DialogHeaderBar { title: long, subtitle: Some("Imported"), start: Some(button(4)), end: None, dialog: NodeId(10), owner: 7u8 }.paint(&mut ctx, &theme, &style, fractional);
        let crowded = Rect::new(0.0, 100.0, 2.0 * side, 34.0);
        DialogHeaderBar { title: "Crowded", subtitle: None, start: Some(button(5)), end: Some(button(6)), dialog: NodeId(10), owner: 7u8 }.paint(&mut ctx, &theme, &style, crowded);
        let runs: Vec<Rect> = out.list.commands.iter().filter_map(|cmd| match cmd {
            ctk_scene::DrawCmd::TextRun(run) if &*run.text == title => Some(run.rect),
            _ => None,
        }).collect();
        let [beside, centered] = runs[..] else { panic!("two titles: {runs:?}") };
        let lines: Vec<Rect> = out.list.commands.iter().filter_map(|cmd| match cmd {
            ctk_scene::DrawCmd::TextRun(run) if &*run.text == long || &*run.text == "Imported" => Some(run.rect),
            _ => None,
        }).collect();
        assert!(lines.len() == 2 && lines.iter().all(|line| line.x >= fractional.x + side - 1e-3 && line.max_x() <= fractional.max_x() + 1e-3),
            "a long title and its subtitle share one block beside the button: {lines:?}");
        assert_eq!(lines[0].x + lines[0].width * 0.5, lines[1].x + lines[1].width * 0.5, "title and subtitle keep one centre");
        assert!(out.list.commands.iter().all(|cmd| !matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if &*run.text == "Crowded")), "no title fits between buttons that fill the bar");
        assert!(beside.width >= width && beside.x >= side - 1e-3 && beside.max_x() <= tight.max_x() + 1e-3,
            "a title too wide for the centre moves toward the side without a button: {beside:?} needs {width} in {tight:?}");
        assert!((centered.x + centered.width * 0.5 - wide.width * 0.5).abs() <= 0.5, "a title that fits stays centred: {centered:?}");
    }

    #[test]
    fn dlg_open_floating_dialogs_spring_solid_about_the_window_centre_while_the_scrim_fades_and_snap_under_reduced_motion() {
        use std::cell::RefCell;
        use crate::style::motion::{ControlTransitions, exit_frame};
        const MS: u64 = 1_000_000;
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"dialogs");
        let viewport = [800.0, 600.0];
        let frame = DialogFrame { area: Rect::new(0.0, 0.0, viewport[0], viewport[1]), width: 320.0, align: DialogAlign::Top, inset: 24.0, gap: 0.0 };
        let layout = frame.layout([40.0, 100.0, 40.0]);
        let surface = ctk_scene::TransformIdAllocator::new().alloc();
        let opacity_of = |effects: &[(ctk_scene::EffectId, f32)], mut id: ctk_scene::EffectId| {
            let mut alpha = 1.0f32;
            while let Some(idx) = id.local_index() {
                let (parent, op) = effects[idx];
                alpha *= op;
                id = parent;
            }
            alpha
        };
        let sample = |transitions: &RefCell<ControlTransitions<u8>>, now: u64| {
            transitions.borrow_mut().set_current_owner(Some(7));
            let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(transitions, now);
            DialogSurface {
                class: DefaultDialogClass::Modal, viewport, layout, role: Role::Dialog, author: "", label: "Preferences", description: "", parent: NodeId(1),
                dialog: NodeId(10), initial_focus: NodeId(10), modal: true, scrim: LocalHit::probe(mount, 1), card: LocalHit::probe(mount, 2), owner: 7,
                motion: DialogMotion { transform: surface, present: Presented::Floating, pull: None },
            }.paint(&mut ctx, &theme, |_, _, _, _| {});
            let mut scrim_opacity = 1.0f32;
            let mut card_min_opacity = 1.0f32;
            for (index, cmd) in out.list.commands.iter().enumerate() {
                let alpha = opacity_of(&out.effects, cmd.effect());
                if index == 0 { scrim_opacity = alpha; } else { card_min_opacity = card_min_opacity.min(alpha); }
            }
            assert!(out.list.commands.len() > 1, "both scrim and card draw commands are present");
            (scrim_opacity, card_min_opacity, out.transforms.iter().find(|t| t.id == surface).map(|t| (t.scale[0], t.translation)))
        };
        let centre = [viewport[0] * 0.5, viewport[1] * 0.5];
        let open = RefCell::new(ControlTransitions::<u8>::new());
        let (mut peak, mut last, mut scrim_faded) = (0.0f32, 0.0f32, false);
        for step in 0..=60 {
            let (scrim_opacity, card_opacity, moved) = sample(&open, step * 10 * MS);
            assert_eq!(card_opacity, 1.0, "card stays fully opaque in every opening frame (step {step})");
            assert!((0.0..=1.0).contains(&scrim_opacity));
            if scrim_opacity > 0.05 && scrim_opacity < 0.95 { scrim_faded = true; }
            let Some((scale, translation)) = moved else { assert!(step > 10, "the sheet moves until it settles"); break };
            if step == 0 {
                assert_eq!(scale, 0.8, "opens from 0.8 scale");
                assert_eq!(scrim_opacity, 0.0, "scrim starts transparent");
            }
            assert!((translation[0] - centre[0] * (1.0 - scale)).abs() < 1e-3 && (translation[1] - centre[1] * (1.0 - scale)).abs() < 1e-3,
                "scales about the window centre, not the card's: {translation:?} at {scale}");
            (peak, last) = (peak.max(scale), scale);
        }
        assert!(scrim_faded, "scrim still fades in while the card scales");
        assert!(peak > 1.01, "the 0.62-damped spring grows past full size: {peak}");
        assert!(last > 0.99 && sample(&open, 2_000 * MS).2.is_none(), "and settles back to rest");
        let motion = theme.dialog_style(DefaultDialogClass::Modal, crate::SurfaceTone::default(), Interaction::NONE).motion.dialog(false);
        let closing: Vec<crate::SurfaceFrame> = (0..=60).map_while(|step| exit_frame(motion.to, motion.exit, step * 10 * MS)).collect();
        assert!(closing.len() > 5 && closing.iter().all(|f| f.scale >= 0.8 - 1e-4 && f.scale <= 1.0 && f.opacity == 1.0),
            "closing card stays fully opaque and clamped at 0.8");
        assert!(closing.windows(2).all(|pair| pair[1].scale <= pair[0].scale + 1e-4), "and shrinks monotonically");
        let scrim_motion = motion.faded();
        let scrim_closing: Vec<crate::SurfaceFrame> = (0..=60).map_while(|step| exit_frame(scrim_motion.to, scrim_motion.exit, step * 10 * MS)).collect();
        assert!(scrim_closing.iter().any(|f| f.opacity > 0.05 && f.opacity < 0.95), "closing scrim still fades out");
        assert!(scrim_closing.windows(2).all(|pair| pair[1].opacity <= pair[0].opacity + 1e-4), "scrim fades out monotonically");
        let reduced = RefCell::new(ControlTransitions::<u8>::new());
        reduced.borrow_mut().set_reduced_motion(true);
        let reduced_open: Vec<(f32, f32, bool)> = (0..=60).map(|step| sample(&reduced, step * 10 * MS))
            .map(|(scrim, card, moved)| (scrim, card, moved.is_some())).collect();
        assert!(reduced_open.iter().all(|&(_, card, moved)| card == 1.0 && !moved),
            "reduced motion shows the card solid at once without scaling or moving");
        assert!(reduced_open.iter().any(|&(scrim, _, _)| scrim > 0.05 && scrim < 0.95),
            "reduced motion still fades the scrim in");
        assert!(reduced_open.windows(2).all(|pair| pair[1].0 >= pair[0].0 - 1e-4),
            "scrim opens on a critically damped spring that never overshoots");
        let reduced_motion = theme.dialog_style(DefaultDialogClass::Modal, crate::SurfaceTone::default(), Interaction::NONE).motion.dialog(true);
        assert!(exit_frame(reduced_motion.to, reduced_motion.exit, 0).is_none(), "reduced motion dismisses the card with no empty exit time");
        let reduced_scrim = reduced_motion.faded();
        let reduced_scrim_closing: Vec<crate::SurfaceFrame> = (0..=60)
            .map_while(|step| exit_frame(reduced_scrim.to, reduced_scrim.exit, step * 10 * MS)).collect();
        assert!(reduced_scrim_closing.iter().any(|f| f.opacity > 0.05 && f.opacity < 0.95),
            "reduced motion still fades the scrim out");
        assert!(reduced_scrim_closing.windows(2).all(|pair| pair[1].opacity <= pair[0].opacity + 1e-4),
            "reduced motion scrim fades out monotonically");
    }

    #[test]
    fn stack_pages_slide_over_or_beside_the_remembered_page_on_their_curves() {
        use std::cell::RefCell;
        use crate::style::motion::ControlTransitions;
        const MS: u64 = 1_000_000;
        let pool = StableTransformPool::<u64>::default();
        let pane = Rect::new(0.0, 0.0, 400.0, 300.0);
        let motion = crate::MotionTokens::DEFAULT;
        let dim = ctk_scene::Color::rgba(0.0, 0.0, 0.0, 0.3);
        let shadow = crate::style::BoxShadow { color: ctk_scene::Color::rgba(0.0, 0.0, 0.0, 0.14), offset: [0.0, 0.0], blur: 16.0, spread: 0.0 };
        let cover = StackCover::new(ctk_scene::Color::WHITE, shadow, dim, Radii::ZERO);
        let frame = |transitions: &RefCell<ControlTransitions<u8>>, transition: StackTransition, key: u64, direction: std::cmp::Ordering, now: u64| {
            transitions.borrow_mut().set_current_owner(Some(7));
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(transitions, now);
            let stack = PageStack { stack: 1, page: DialogPage { key, direction, transform: TransformId::ROOT }, swipe: PageSwipe::Rest, look: transition.with_cover(cover), pool: &pool, key: |k| k };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(Rect::new(10.0 * key as f32, 10.0, 50.0, 20.0)).fill(dim).finish());
            let offset = |page_key: u64| out.transforms.iter().find(|t| t.id == pool.id_for(crate::hash_key((1u64, "page", page_key)))).map(|t| t.translation);
            let other = if key == 1 { 2 } else { 1 };
            (offset(key), offset(other), (key == 1).then(|| offset(2)).flatten())
        };
        let over = RefCell::new(ControlTransitions::<u8>::new());
        frame(&over, StackTransition::Over, 1, std::cmp::Ordering::Equal, 0);
        let pushed: Vec<_> = (0..40).map(|step| frame(&over, StackTransition::Over, 2, std::cmp::Ordering::Greater, 1000 * MS + step * 10 * MS)).collect();
        let entering: Vec<f32> = pushed.iter().map_while(|(layer, below, _)| layer.zip(*below).map(|(layer, _)| layer[0])).collect();
        assert!(entering.len() > 5 && entering[0] == 400.0 && entering.windows(2).all(|pair| pair[1] < pair[0]),
            "a pushed page slides over the remembered page from the full width: {entering:?}");
        let spring = crate::Transition::spring(crate::AnimProp::Opacity, motion.navigation.curve());
        assert!((entering[3] - 400.0 * (1.0 - spring.progress(30 * MS).unwrap())).abs() < 1.0, "on the navigation spring");
        assert!(pushed.last().is_some_and(|(layer, below, _)| layer.is_none() && below.is_none()), "and settles");
        let popped: Vec<_> = (0..40).map(|step| frame(&over, StackTransition::Over, 1, std::cmp::Ordering::Less, 2000 * MS + step * 10 * MS)).collect();
        let leaving: Vec<f32> = popped.iter().map_while(|(_, _, leaving)| leaving.map(|offset| offset[0])).collect();
        assert!(leaving.len() > 5 && leaving[0] == 0.0 && leaving.windows(2).all(|pair| pair[1] > pair[0]), "a popped page slides off over the live parent: {leaving:?}");
        let sheet = RefCell::new(ControlTransitions::<u8>::new());
        let sheet_curve = StackTransition::Sheet.progress(&motion);
        assert_eq!((sheet_curve.duration, sheet_curve.curve), (std::time::Duration::from_millis(250), motion.ease_out));
        frame(&sheet, StackTransition::Sheet, 1, std::cmp::Ordering::Equal, 0);
        let opened: Vec<_> = (0..30).map(|step| frame(&sheet, StackTransition::Sheet, 2, std::cmp::Ordering::Greater, 1000 * MS + step * 10 * MS)).collect();
        for (step, (layer, below, _)) in opened.iter().enumerate().take(24) {
            let progress = sheet_curve.progress(step as u64 * 10 * MS).unwrap_or(1.0);
            let (layer, below) = (layer.expect("the sheet moves"), below.expect("over the remembered page"));
            assert!((layer[1] - 300.0 * (1.0 - progress)).abs() < 0.5 && layer[0] == 0.0 && below == [0.0; 2],
                "a sheet rises from the bottom edge over a still page on 250 ms ease-out cubic at {step}: {layer:?} {below:?}");
        }
        assert!(opened.last().is_some_and(|(layer, below, _)| layer.is_none() && below.is_none()), "and settles after 250 ms");
        let closed: Vec<_> = (0..30).map(|step| frame(&sheet, StackTransition::Sheet, 1, std::cmp::Ordering::Less, 2000 * MS + step * 10 * MS)).collect();
        for (step, (_, _, leaving)) in closed.iter().enumerate().take(24) {
            let progress = sheet_curve.progress(step as u64 * 10 * MS).unwrap_or(1.0);
            let leaving = leaving.expect("the sheet leaves over the live page");
            assert!((leaving[1] - 300.0 * progress).abs() < 0.5 && leaving[0] == 0.0, "a closing sheet sinks the same way at {step}: {leaving:?}");
        }
        let slide = RefCell::new(ControlTransitions::<u8>::new());
        frame(&slide, StackTransition::Slide { vertical: true }, 1, std::cmp::Ordering::Equal, 0);
        let up: Vec<_> = (0..25).map(|step| frame(&slide, StackTransition::Slide { vertical: true }, 2, std::cmp::Ordering::Greater, 1000 * MS + step * 10 * MS)).collect();
        let tween = crate::Transition::new(crate::AnimProp::Opacity, motion.ease_out, motion.emphasized);
        for (step, (layer, below, _)) in up.iter().enumerate().take(19) {
            let progress = tween.progress(step as u64 * 10 * MS).unwrap_or(1.0);
            let (layer, below) = (layer.expect("the new page moves"), below.expect("beside the old one"));
            assert!((layer[1] - 300.0 * (1.0 - progress)).abs() < 0.5 && (below[1] + 300.0 * progress).abs() < 0.5 && layer[0] == 0.0,
                "slide up: new from below, old out the top on 200 ms ease-out cubic at {step}: {layer:?} {below:?}");
        }
        assert!(up.last().is_some_and(|(layer, _, _)| layer.is_none()), "and settles after 200 ms");
        let back: Vec<_> = (0..3).map(|step| frame(&slide, StackTransition::Slide { vertical: false }, 0, std::cmp::Ordering::Equal, 2000 * MS + step * 10 * MS)).collect();
        assert!(back[1].0.is_some_and(|layer| layer[0] < 0.0), "an equal-depth switch to an earlier page slides in from the start: {back:?}");
    }

    #[test]
    fn page_stack_records_every_motion_without_cover_for_mid_slide_reopen_and_back() {
        use std::cell::RefCell;
        use ctk_scene::{Color, DrawCmd};
        use crate::style::motion::ControlTransitions;

        const MS: u64 = 1_000_000;
        let pool = StableTransformPool::<u64>::default();
        let pane = Rect::new(0.0, 0.0, 400.0, 300.0);
        let motion = crate::MotionTokens::DEFAULT;
        let dim = Color::rgba(0.0, 0.0, 0.0, 0.3);
        let cover_fill = Color::rgba(0.95, 0.95, 0.95, 1.0);
        let page_color = |key: u64| match key {
            1 => Color::rgba(0.1, 0.2, 0.9, 1.0),
            2 => Color::rgba(0.1, 0.8, 0.2, 1.0),
            _ => Color::rgba(0.9, 0.2, 0.1, 1.0),
        };
        let shadow = crate::style::BoxShadow { color: Color::rgba(0.0, 0.0, 0.0, 0.14), offset: [0.0, 0.0], blur: 16.0, spread: 0.0 };
        let cover = StackCover::new(cover_fill, shadow, dim, Radii::ZERO);

        let paint = |transitions: &RefCell<ControlTransitions<u8>>, transition: StackTransition, key: u64, direction: std::cmp::Ordering, now: u64| {
            transitions.borrow_mut().set_current_owner(Some(7));
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(transitions, now);
            let stack = PageStack { stack: 1, page: DialogPage { key, direction, transform: TransformId::ROOT }, swipe: PageSwipe::Rest, look: transition.with_cover(cover), pool: &pool, key: |k| k };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| {
                ctx.declare(Rect::new(20.0 * key as f32, 20.0, 60.0, 30.0)).fill(page_color(key)).finish();
            });
            out
        };
        let fill_positions = |out: &SubtreeBuilder<(), u8>, color: Color| -> Vec<usize> {
            out.list.commands.iter().enumerate().filter_map(|(i, cmd)| match cmd {
                DrawCmd::QuadSdf { fill: c, .. } if *c == color.to_array() => Some(i),
                _ => None,
            }).collect()
        };
        let shadow_count = |out: &SubtreeBuilder<(), u8>| {
            out.list.commands.iter().filter(|cmd| matches!(cmd, DrawCmd::ShadowSdf { .. })).count()
        };
        let layer_offset = |out: &SubtreeBuilder<(), u8>, key: u64| {
            let id = pool.id_for(crate::hash_key((1u64, "page", key)));
            out.transforms.iter().find(|t| t.id == id).map(|t| t.translation)
        };

        for transition in [StackTransition::Over, StackTransition::Sheet] {
            let axis = usize::from(transition.vertical());
            let extent = if transition.vertical() { 300.0 } else { 400.0 };

            let tr = RefCell::new(ControlTransitions::<u8>::new());
            let _ = paint(&tr, transition, 1, std::cmp::Ordering::Equal, 0);
            let _ = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 100 * MS);
            let _ = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 1000 * MS);
            let uncovering = paint(&tr, transition, 1, std::cmp::Ordering::Less, 1050 * MS);
            assert!(layer_offset(&uncovering, 2).is_some(), "{transition:?}: leaving page starts uncovering");
            let mid_uncover = paint(&tr, transition, 1, std::cmp::Ordering::Less, 1090 * MS);
            assert!(layer_offset(&mid_uncover, 2).is_some_and(|t| t[axis] > 0.0 && t[axis] < extent), "{transition:?}: still mid-uncover");
            let reopened = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 1110 * MS);
            let reopened_mid = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 1150 * MS);
            for (step, out) in [("start", &reopened), ("mid", &reopened_mid)] {
                let p1 = fill_positions(out, page_color(1));
                let p2 = fill_positions(out, page_color(2));
                let covers = fill_positions(out, cover_fill);
                assert_eq!(p1.len(), 1, "{transition:?} {step}: first page drawn once beneath reopened cover");
                assert_eq!(p2.len(), 1, "{transition:?} {step}: reopened page drawn once");
                assert_eq!(covers.len(), 1, "{transition:?} {step}: cover fill drawn once");
                assert_eq!(shadow_count(out), 1, "{transition:?} {step}: cover shadow drawn once");
                assert!(p1[0] < covers[0] && covers[0] < p2[0], "{transition:?} {step}: first page under cover under second page");
                assert_eq!(layer_offset(out, 1), Some([0.0, 0.0]), "{transition:?} {step}: first page sits still beneath");
                assert!(layer_offset(out, 2).is_some_and(|t| t[axis] > 0.0), "{transition:?} {step}: reopened page slides in");
            }

            let tr = RefCell::new(ControlTransitions::<u8>::new());
            let _ = paint(&tr, transition, 1, std::cmp::Ordering::Equal, 0);
            let covering = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 100 * MS);
            assert!(layer_offset(&covering, 2).is_some_and(|t| (t[axis] - extent).abs() < 0.5), "{transition:?}: cover begins");
            let mid_cover = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 140 * MS);
            assert!(layer_offset(&mid_cover, 2).is_some_and(|t| t[axis] > 0.0 && t[axis] < extent), "{transition:?}: still mid-cover");
            let back = paint(&tr, transition, 1, std::cmp::Ordering::Less, 160 * MS);
            let back_mid = paint(&tr, transition, 1, std::cmp::Ordering::Less, 200 * MS);
            for (step, out) in [("start", &back), ("mid", &back_mid)] {
                let p1 = fill_positions(out, page_color(1));
                let p2 = fill_positions(out, page_color(2));
                let covers = fill_positions(out, cover_fill);
                assert_eq!(p1.len(), 1, "{transition:?} {step}: first page drawn once beneath leaving page");
                assert_eq!(p2.len(), 1, "{transition:?} {step}: leaving page drawn once over first page");
                assert_eq!(covers.len(), 1, "{transition:?} {step}: leaving cover fill drawn once without double cover");
                assert_eq!(shadow_count(out), 1, "{transition:?} {step}: leaving cover shadow drawn once without double shadow");
                assert!(p1[0] < covers[0] && covers[0] < p2[0], "{transition:?} {step}: first page under leaving cover under leaving page");
            }
            assert!(layer_offset(&back_mid, 2).is_some_and(|t| t[axis] > 0.0 && t[axis] < extent), "{transition:?}: leaving page slides away");

            let tr = RefCell::new(ControlTransitions::<u8>::new());
            let _ = paint(&tr, transition, 1, std::cmp::Ordering::Equal, 0);
            let _ = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 100 * MS);
            let _ = paint(&tr, transition, 2, std::cmp::Ordering::Greater, 140 * MS);
            let push3 = paint(&tr, transition, 3, std::cmp::Ordering::Greater, 160 * MS);
            let p2 = fill_positions(&push3, page_color(2));
            let p3 = fill_positions(&push3, page_color(3));
            let covers = fill_positions(&push3, cover_fill);
            assert_eq!((p2.len(), p3.len(), covers.len(), shadow_count(&push3)), (1, 1, 1, 1),
                "{transition:?}: pushing page 3 mid-cover draws page 2 once beneath a single cover");
            assert!(p2[0] < covers[0] && covers[0] < p3[0]);
        }
    }

    #[test]
    fn dialog_and_search_key_helpers_route_standard_keys() {
        use crate::text_edit::{KEYSYM_RETURN, KEYSYM_SPACE, KeyModifiers};
        let press = |keysym: u32, utf8: &str| KeyPress {
            keysym, utf8: utf8.to_owned(), modifiers: KeyModifiers::default(),
        };
        assert_eq!(dialog_key(&press(KEYSYM_ESCAPE, "")), DialogKey::Escape);
        assert_eq!(dialog_key(&press(KEYSYM_RETURN, "")), DialogKey::Activate);
        assert_eq!(dialog_key(&press(KEYSYM_SPACE, " ")), DialogKey::Activate);
        assert_eq!(dialog_key(&KeyPress { modifiers: KeyModifiers { shift: true, ..Default::default() }, ..press(KEYSYM_TAB, "") }), DialogKey::Traverse);
        assert_eq!(dialog_key(&press(0x61, "a")), DialogKey::Swallow);

        let mut search = SearchDialogState::new(ScrollAreaKey(3));
        let action = |update: Option<Update<SearchKeyAction>>| update.and_then(|update| update.into_intents().next());
        assert_eq!(search.sync(true, None, "zoom", 13.0), Some(true));
        assert_eq!(search.field().text(), "zoom");
        assert_eq!(search.sync(true, None, "ignored", 13.0), None);
        assert_eq!(action(search.handle_key(&press(KEYSYM_DOWN, ""), true)), Some(SearchKeyAction::Move(1)));
        assert_eq!(action(search.handle_key(&press(KEYSYM_UP, ""), false)), None);
        assert_eq!(action(search.handle_key(&press(0x20, " "), true)), Some(SearchKeyAction::QueryEdited));
        assert_eq!(search.field().text(), "zoom ");
        assert_eq!(action(search.handle_key(&press(crate::text_edit::KEYSYM_BACKSPACE, ""), true)), Some(SearchKeyAction::QueryEdited));
        assert_eq!(search.field().text(), "zoom");
        search.field().set_node(NodeId(9));
        let shortcut = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };
        let _ = search.handle_key(&shortcut(0x61), true);
        let cut = search.handle_key(&shortcut(0x78), true).unwrap();
        assert_eq!(cut.effects_vec(), [crate::Effect::WriteClipboardText("zoom".into())]);
        assert_eq!(cut.into_intents().next(), Some(SearchKeyAction::QueryEdited));
        assert_eq!(search.handle_key(&shortcut(0x76), true).unwrap().effects_vec(), [crate::Effect::ReadClipboardText(NodeId(9))]);
        assert_eq!(action(search.handle_ime(&ImeEvent { commit: Some("zoom".into()), ..Default::default() })), Some(SearchKeyAction::QueryEdited));
        assert_eq!(action(search.handle_ime(&ImeEvent { preedit: Some("x".into()), ..Default::default() })), Some(SearchKeyAction::QueryEdited));
        assert_eq!(search.query_text(), "zoomx");
        assert_eq!(search.committed_text(), "zoom");
        assert_eq!(action(search.handle_ime(&ImeEvent { preedit: Some("x".into()), preedit_cursor: Some((0, 0)), ..Default::default() })), Some(SearchKeyAction::Editing));
        assert!(search.field().is_composing());
        assert_eq!(action(search.handle_ime(&ImeEvent { commit: Some("x".into()), ..Default::default() })), Some(SearchKeyAction::Editing));
        let submitted = search.handle_key(&press(KEYSYM_RETURN, ""), true).unwrap();
        assert_eq!(submitted.blurred(), Some(NodeId(9)));
        assert_eq!(submitted.into_intents().next(), Some(SearchKeyAction::Commit));
        assert_eq!(search.sync(false, None, "", 13.0), Some(false));
        assert!(!search.field().is_open());
        assert_eq!(search.sync(false, None, "", 13.0), None);
    }

    #[test]
    fn page_stack_swipe_back_and_retired_bottom_sheet_continue_monotonically_from_the_release_frame() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::{
            BuildInputs, Component, Components, DefaultDialogClass, DefaultTheme, DirectSwipe, PaintCtx, PointerEvent,
            PointerPhase, PointerSource, SceneAssembly, SettleSpec, SwipeStep,
        };
        use crate::style::{ControlTransitions, MotionTokens};

        const FRAME: u64 = 16_666_667;
        let motion = MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 400.0, 600.0);
        let pool = StableTransformPool::<u64>::new();
        let shadow = crate::style::BoxShadow { color: Color::rgba(0.0, 0.0, 0.0, 0.14), offset: [0.0, 0.0], blur: 16.0, spread: 0.0 };
        let look = StackLook::Over(StackCover::new(Color::WHITE, shadow, Color::rgba(0.0, 0.0, 0.0, 0.25), Radii::ZERO));
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let build_stack = |page: u64, dir: std::cmp::Ordering, swipe: PageSwipe, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<(), u8>::new([400.0, 600.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 7, page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe, look, pool: &pool, key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(pane).fill(Color::WHITE).finish());
            transitions.borrow_mut().set_current_owner(None);
            let offset = |page_key: u64| builder.transforms.iter().find(|t| t.id == pool.id_for(crate::hash_key((7u64, "page", page_key)))).map(|t| t.translation);
            (offset(page), offset(if page == 1 { 2 } else { 1 }))
        };

        let _ = build_stack(1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 1_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 2_000_000_000);

        let spec = SettleSpec::stops(vec![0.0, 400.0], motion.navigation, 300.0);
        let t0 = 3_000_000_000u64;
        let mut track = DirectSwipe::press((), 40.0, 1.0, 0.0, t0, t0);
        let mut x = 40.0;
        let mut last_drag_x = 0.0;
        for step in 1..=6u64 {
            x += 45.0;
            let now = t0 + step * FRAME;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [x, 200.0], [400.0, 600.0], now).with_device_ns(now);
            assert_eq!(track.pointer(&spec, &mv, x, false), SwipeStep::Moved);
            let (layer, _) = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Active { settle: track.settle(), back: None, left: false }, now);
            last_drag_x = layer.expect("held layer")[0];
        }
        let up_ns = t0 + 7 * FRAME;
        let up = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [x, 200.0], [400.0, 600.0], up_ns).with_device_ns(up_ns);
        assert_eq!(track.pointer(&spec, &up, x, false), SwipeStep::Released { target: 400.0, index: 1 });
        let (release_layer, _) = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Active { settle: track.settle(), back: Some(true), left: false }, up_ns);
        let mut positions = vec![release_layer.expect("release frame moves layer")[0]];
        for frame in 1..=30u64 {
            let now = up_ns + frame * FRAME;
            let (_, leaving) = build_stack(1, std::cmp::Ordering::Less, PageSwipe::Active { settle: track.settle(), back: Some(true), left: true }, now);
            match leaving {
                Some(t) => positions.push(t[0]),
                None => break,
            }
        }
        let mut prev = last_drag_x;
        let deltas: Vec<f32> = positions.iter().map(|&p| { let d = p - prev; prev = p; d }).collect();
        assert!(deltas.len() >= 3 && deltas[0] > 0.0, "nav swipe-back moves on release frame without pause: {deltas:?}");
        for i in 0..deltas.len() {
            assert!(deltas[i] > 0.0, "nav swipe-back paused or reversed across page pop at {i}: {deltas:?} (positions {positions:?})");
            if i > 0 {
                assert!(deltas[i] < deltas[i - 1] + 1e-3, "nav swipe-back step {i} did not decrease: {deltas:?}");
            }
        }

        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 5_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 6_000_000_000);
        let c0 = 7_000_000_000u64;
        let mut cancelled = DirectSwipe::press((), 40.0, 1.0, 0.0, c0, c0);
        let mv = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Move, [140.0, 200.0], [400.0, 600.0], c0 + FRAME).with_device_ns(c0 + FRAME);
        assert_eq!(cancelled.pointer_immediate_cancel(&spec, &mv, 140.0, false), SwipeStep::Moved);
        let cancel_ev = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Cancel, [140.0, 200.0], [400.0, 600.0], c0 + 2 * FRAME).with_device_ns(c0 + 2 * FRAME);
        assert_eq!(cancelled.pointer_immediate_cancel(&spec, &cancel_ev, 140.0, false), SwipeStep::Cancelled);
        let (layer, leaving) = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Active { settle: cancelled.settle(), back: Some(false), left: false }, c0 + 2 * FRAME);
        assert_eq!((layer, leaving), (None, None), "immediate cancel settles at Rest with no positive offset");

        struct SheetCtx { open: bool, pull: Option<DialogPull> }
        struct SheetComp { pool: StableTransformPool<u8> }
        impl Component for SheetComp {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = SheetCtx;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
                let ctx = inputs.current_frame();
                if !ctx.open { return; }
                let theme = DefaultTheme::dark();
                let frame = DialogFrame { area: Rect::new(0.0, 0.0, 400.0, 600.0), width: 400.0, align: DialogAlign::Bottom, inset: 12.0, gap: 0.0 };
                let layout = frame.layout([0.0, 376.0, 0.0]);
                let surface = self.pool.id_for(1);
                DialogSurface {
                    class: DefaultDialogClass::Modal, viewport: [400.0, 600.0], layout, role: Role::Dialog, author: "sheet", label: "Sheet", description: "",
                    parent: NodeId(1), dialog: NodeId(2), initial_focus: NodeId(2), modal: true, scrim: 1, card: 2, owner: 1,
                    motion: DialogMotion { transform: surface, present: Presented::BottomSheet, pull: ctx.pull },
                }.paint(out, &theme, |_, _, _, _| {});
            }
        }
        let mut comps = Components::<SheetComp>::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.sync_order(&[1], |_| SheetComp { pool: StableTransformPool::new() });
        let mut damage = crate::tree::PodDamageTracker::new();
        let mut comp_motion = crate::CompositorMotionState::new();
        let pull_pool = StableTransformPool::<u8>::new();
        let pull_tx = pull_pool.id_for(2);
        let mut build_sheet = |open: bool, pull: Option<DialogPull>, now_ns: u64| {
            let mut assembly = SceneAssembly::<u8, u8>::new(ctk_scene::TransformTree::new(), [400.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_selected(&SheetCtx { open, pull }, ([400.0, 600.0], 1.0), now_ns, &mut target, |_| true, |_, _, _| {});
            assembly.finalize([400.0, 600.0], 1, true, now_ns, &mut damage, &mut comp_motion).0
        };
        let sheet_y = |scene: &ctk_scene::SceneTransaction| -> Option<f32> {
            scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::QuadSdf { rect, .. } if rect.height < 500.0 && rect.height > 300.0 =>
                    Some(cmd.world_bounds(&scene.transforms).y),
                _ => None,
            }).next()
        };
        let _ = build_sheet(true, None, 0);
        let base_scene = build_sheet(true, None, 2_000_000_000);
        let rest_y = sheet_y(&base_scene).expect("mounted sheet card");

        let sheet_spec = SettleSpec::stops(vec![0.0, 400.0], motion.bottom_sheet, 300.0).overshooting_below(40.0);
        let mut sheet_track = DirectSwipe::press((), 300.0, 1.0, 0.0, t0, t0);
        let mut sy = 300.0;
        let mut last_card_y = rest_y;
        for step in 1..=5u64 {
            sy += 38.0;
            let now = t0 + step * FRAME;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Move, [200.0, sy], [400.0, 600.0], now).with_device_ns(now);
            assert_eq!(sheet_track.pointer(&sheet_spec, &mv, sy, false), SwipeStep::Moved);
            let offset = sheet_track.position(now);
            let built = build_sheet(true, Some(DialogPull { transform: pull_tx, offset, dismiss: None }), now);
            last_card_y = sheet_y(&built).expect("held sheet");
        }
        let sup_ns = t0 + 6 * FRAME;
        let sup = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Up, [200.0, sy], [400.0, 600.0], sup_ns).with_device_ns(sup_ns);
        assert_eq!(sheet_track.pointer(&sheet_spec, &sup, sy, false), SwipeStep::Released { target: 400.0, index: 1 });
        let settle = sheet_track.settle();
        let rel_offset = settle.sample(sup_ns);
        let rel_scene = build_sheet(true, Some(DialogPull { transform: pull_tx, offset: rel_offset, dismiss: Some((settle, 400.0)) }), sup_ns);
        let mut card_ys = vec![sheet_y(&rel_scene).expect("release frame sheet")];
        for frame in 1..=30u64 {
            let now = sup_ns + frame * FRAME;
            let retired = build_sheet(false, None, now);
            match sheet_y(&retired) {
                Some(y) => card_ys.push(y),
                None => break,
            }
        }
        let mut prev_y = last_card_y;
        let y_deltas: Vec<f32> = card_ys.iter().map(|&y| { let d = y - prev_y; prev_y = y; d }).collect();
        assert!(y_deltas.len() >= 3 && y_deltas[0] > 0.0, "sheet release frame moves immediately without pause: {y_deltas:?}");
        for i in 0..y_deltas.len() {
            assert!(y_deltas[i] > 0.0, "sheet paused or reversed across retirement at {i}: {y_deltas:?} (ys {card_ys:?})");
            if i > 0 {
                assert!(y_deltas[i] < y_deltas[i - 1] + 1e-3, "sheet step {i} did not decrease across retirement: {y_deltas:?}");
            }
        }
    }

    #[test]
    #[should_panic(expected = "opaque backdrop fill")]
    fn stack_cover_rejects_non_opaque_backdrop_fill() {
        let shadow = crate::style::BoxShadow { color: ctk_scene::Color::rgba(0.0, 0.0, 0.0, 0.14), offset: [0.0, 0.0], blur: 16.0, spread: 0.0 };
        let _ = StackCover::new(ctk_scene::Color::rgba(1.0, 1.0, 1.0, 0.8), shadow, ctk_scene::Color::TRANSPARENT, Radii::ZERO);
    }

    #[test]
    #[should_panic(expected = "visible edge shadow")]
    fn stack_cover_rejects_missing_shadow() {
        let _ = StackCover::new(ctk_scene::Color::WHITE, crate::style::BoxShadow::NONE, ctk_scene::Color::TRANSPARENT, Radii::ZERO);
    }

    #[test]
    fn covering_page_stack_emits_shadow_and_opaque_backdrop_suppresses_nested_fade_and_clips_outgoing() {
        use std::cell::RefCell;
        use ctk_scene::{Color, DrawCmd};
        use crate::style::motion::ControlTransitions;
        use crate::{DefaultDialogClass, DefaultTheme};
        const MS: u64 = 1_000_000;
        let pool = StableTransformPool::<u64>::default();
        let pane = Rect::new(20.0, 30.0, 400.0, 300.0);
        let motion = crate::MotionTokens::DEFAULT;
        let theme = DefaultTheme::dark();
        let style = theme.dialog_style(DefaultDialogClass::Modal, crate::SurfaceTone::Opaque, Interaction::NONE);
        let nested_tx = pool.id_for(999);
        for transition in [StackTransition::Over, StackTransition::Sheet] {
            let transitions = RefCell::new(ControlTransitions::<u8>::new());
            let look = transition.with_cover(StackCover::from_dialog(&style, transition, Radii::uniform(style.radius)));
            let run = |key: u64, dir: std::cmp::Ordering, now: u64| {
                transitions.borrow_mut().set_current_owner(Some(7));
                let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([500.0, 400.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
                let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(&transitions, now);
                let stack = PageStack {
                    stack: 3, page: DialogPage { key, direction: dir, transform: TransformId::ROOT },
                    swipe: PageSwipe::Rest, look, pool: &pool, key: |k| k,
                };
                stack.paint(&mut ctx, &motion, pane, |ctx, _| {
                    DialogPage { key, direction: dir, transform: nested_tx }.paint(ctx, &style, pane, |ctx| {
                        ctx.declare(Rect::new(pane.x + 10.0, pane.y + 10.0, 50.0, 20.0)).fill(Color::WHITE).finish();
                    });
                });
                out
            };
            let _ = run(1, std::cmp::Ordering::Equal, 0);
            let cover_out = run(2, std::cmp::Ordering::Greater, 1000 * MS);
            let layer_tx = pool.id_for(crate::hash_key((3u64, "page", 2u64)));
            let below_tx = pool.id_for(crate::hash_key((3u64, "page", 1u64)));
            let mut last_below = None;
            let mut shadow_idx = None;
            let mut backdrop_idx = None;
            let mut fg_idx = None;
            for (idx, cmd) in cover_out.list.commands.iter().enumerate() {
                if cmd.transform() == below_tx {
                    last_below = Some(idx);
                    assert!(cmd.clip().is_some(), "{transition:?}: below command must be clipped to pane");
                }
                if cmd.transform() == layer_tx {
                    match cmd {
                        DrawCmd::ShadowSdf { rect, color, blur_radius, .. } if *rect == pane && color[3] > 0.0 && *blur_radius > 0.0 => {
                            shadow_idx.get_or_insert(idx);
                        }
                        DrawCmd::QuadSdf { rect, fill, .. } if *rect == pane && fill[3] >= 1.0 => {
                            backdrop_idx.get_or_insert(idx);
                        }
                        _ => { fg_idx.get_or_insert(idx); }
                    }
                    assert!(cmd.effect() == ctk_scene::EffectId::ROOT, "{transition:?}: covering layer must stay at full opacity");
                }
            }
            let (sh, bg, fg) = (shadow_idx.expect("cover shadow"), backdrop_idx.expect("cover backdrop"), fg_idx.expect("cover fg"));
            assert!(last_below.is_some_and(|b| b < sh && sh < bg && bg < fg), "{transition:?} z-order: below={last_below:?} sh={sh} bg={bg} fg={fg}");

            let _ = run(2, std::cmp::Ordering::Greater, 2000 * MS);
            let uncover_out = run(1, std::cmp::Ordering::Less, 3000 * MS);
            let leaving_tx = pool.id_for(crate::hash_key((3u64, "page", 2u64)));
            let mut u_shadow = None;
            let mut u_backdrop = None;
            let mut u_fg = None;
            for (idx, cmd) in uncover_out.list.commands.iter().enumerate() {
                if cmd.transform() == leaving_tx {
                    match cmd {
                        DrawCmd::ShadowSdf { rect, color, blur_radius, .. } if *rect == pane && color[3] > 0.0 && *blur_radius > 0.0 => {
                            u_shadow.get_or_insert(idx);
                        }
                        DrawCmd::QuadSdf { rect, fill, .. } if *rect == pane && fill[3] >= 1.0 => {
                            u_backdrop.get_or_insert(idx);
                        }
                        _ => { u_fg.get_or_insert(idx); }
                    }
                }
            }
            let (ush, ubg, ufg) = (u_shadow.expect("uncover shadow"), u_backdrop.expect("uncover backdrop"), u_fg.expect("uncover fg"));
            assert!(ush < ubg && ubg < ufg, "{transition:?} uncover z-order: sh={ush} bg={ubg} fg={ufg}");
        }

        let slide_transitions = RefCell::new(ControlTransitions::<u8>::new());
        let slide_look = StackLook::Slide { vertical: true, radii: Radii::ZERO };
        let run_slide = |key: u64, dir: std::cmp::Ordering, now: u64| {
            slide_transitions.borrow_mut().set_current_owner(Some(7));
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([500.0, 400.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(&slide_transitions, now);
            let stack = PageStack {
                stack: 9, page: DialogPage { key, direction: dir, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest, look: slide_look, pool: &pool, key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(Rect::new(pane.x + 10.0, pane.y + 10.0, 50.0, 20.0)).fill(Color::WHITE).finish());
            out
        };
        let _ = run_slide(1, std::cmp::Ordering::Equal, 0);
        let slide_out = run_slide(2, std::cmp::Ordering::Greater, 1050 * MS);
        let below_tx = pool.id_for(crate::hash_key((9u64, "page", 1u64)));
        let below_cmds: Vec<_> = slide_out.list.commands.iter().filter(|c| c.transform() == below_tx).collect();
        assert!(!below_cmds.is_empty() && below_cmds.iter().all(|c| c.clip().is_some()), "Slide outgoing page must be clipped to pane");
    }

    #[test]
    fn dialog_page_switch_clears_old_controls_on_first_frame_before_new_page_fades_in() {
        use ctk_scene::{Color, DrawCmd, TransformTree};
        use crate::motion::CompositorMotionState;
        use crate::retained::SceneAssembly;
        use crate::tree::PodDamageTracker;
        use crate::{BuildInputs, Component, Components, DefaultDialogClass, DefaultTheme, StableTransformPool};

        const MS: u64 = 1_000_000;
        const OLD_COLOR: Color = Color([0.9, 0.1, 0.1, 1.0]);
        const NEW_COLOR: Color = Color([0.1, 0.2, 0.9, 1.0]);

        struct PageHost {
            pool: StableTransformPool<u8>,
        }

        impl Component for PageHost {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = u64;
            type EventCtx<'a> = ();

            fn key(&self) -> u8 { 1 }

            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
                let page = *inputs.current_frame();
                let theme = DefaultTheme::dark();
                let style = theme.dialog_style(DefaultDialogClass::Modal, crate::SurfaceTone::Opaque, Interaction::NONE);
                let pane = Rect::new(0.0, 0.0, 320.0, 240.0);
                let color = if page == 1 { OLD_COLOR } else { NEW_COLOR };
                let tx = self.pool.id_for(1);
                DialogPage { key: page, direction: std::cmp::Ordering::Equal, transform: tx }.paint(out, &style, pane, |ctx| {
                    ctx.declare(Rect::new(16.0, 16.0, 120.0, 32.0)).fill(color).finish();
                });
            }
        }

        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(PageHost { pool: StableTransformPool::default() });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();
        let mut frame = |comps: &mut Components<PageHost>, page: u64, now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [320.0, 240.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&page, ([320.0, 240.0], 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let (scene, _) = assembly.finalize([320.0, 240.0], 1, false, now_ns, &mut damage, &mut motion);
            let mut old_count = 0usize;
            let mut new_opacity = None;
            for cmd in &scene.display_list.commands {
                if let DrawCmd::QuadSdf { fill, effect, .. } = cmd {
                    let opacity = scene.effects.effective_opacity(*effect);
                    if (fill[0] - OLD_COLOR.0[0]).abs() < 1e-3 && (fill[2] - OLD_COLOR.0[2]).abs() < 1e-3 {
                        old_count += 1;
                    }
                    if (fill[0] - NEW_COLOR.0[0]).abs() < 1e-3 && (fill[2] - NEW_COLOR.0[2]).abs() < 1e-3 {
                        new_opacity = Some(opacity);
                    }
                }
            }
            (old_count, new_opacity)
        };

        assert_eq!(frame(&mut comps, 1, 0), (1, None));

        let (old_0, new_0) = frame(&mut comps, 2, 1000 * MS);
        assert_eq!(old_0, 0, "old page controls must be gone on the first frame of a page change");
        assert!(new_0.is_some_and(|op| op < 0.01), "new page should start faded out on frame 0, got {new_0:?}");

        let (old_20, new_20) = frame(&mut comps, 2, 1020 * MS);
        let (old_80, new_80) = frame(&mut comps, 2, 1080 * MS);
        let (old_250, new_250) = frame(&mut comps, 2, 1250 * MS);
        assert_eq!(old_20, 0);
        assert_eq!(old_80, 0);
        assert_eq!(old_250, 0);
        let (op_20, op_80, op_250) = (new_20.unwrap(), new_80.unwrap(), new_250.unwrap());
        assert!(op_20 > 0.0 && op_20 < op_80 && op_80 < op_250 && (op_250 - 1.0).abs() < 1e-3,
            "new page must fade in smoothly: 20ms={op_20}, 80ms={op_80}, 250ms={op_250}");
    }

    #[test]
    fn page_stack_slide_swipe_slides_live_across_pop_without_a_second_animation() {
        use std::cell::RefCell;
        use ctk_scene::{Color, DrawCmd};
        use crate::{DirectSwipe, PaintCtx, PointerEvent, PointerPhase, PointerSource, SettleSpec, SwipeStep};
        use crate::style::{ControlTransitions, MotionTokens};

        const FRAME: u64 = 16_666_667;
        let motion = MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 400.0, 600.0);
        let pool = StableTransformPool::<u64>::new();
        let look = StackLook::Slide { vertical: false, radii: Radii::ZERO };
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let page_color = |page: u64| Color::rgba(page as f32 * 0.2, 0.4, 0.8, 1.0);
        let build_stack = |page: u64, dir: std::cmp::Ordering, swipe: PageSwipe, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<(), u8>::new([400.0, 600.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 11,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe,
                look,
                pool: &pool,
                key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(pane).fill(page_color(page)).finish());
            transitions.borrow_mut().set_current_owner(None);
            let tx_id = |page_key: u64| pool.id_for(crate::hash_key((11u64, "page", page_key)));
            let offset = |page_key: u64| builder.transforms.iter().find(|t| t.id == tx_id(page_key)).map(|t| t.translation[0]);
            let color_on = |page_key: u64| {
                let id = tx_id(page_key);
                builder.list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { fill, .. } if cmd.transform() == id => Some(*fill),
                    _ => None,
                })
            };
            let other = if page == 1 { 2 } else { 1 };
            (offset(page), offset(other), color_on(other))
        };

        let _ = build_stack(1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 1_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 2_000_000_000);
        let _ = build_stack(3, std::cmp::Ordering::Greater, PageSwipe::Rest, 3_000_000_000);
        let _ = build_stack(3, std::cmp::Ordering::Greater, PageSwipe::Rest, 4_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Less, PageSwipe::Rest, 5_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Less, PageSwipe::Rest, 6_000_000_000);

        let spec = SettleSpec::stops(vec![0.0, 400.0], motion.navigation, 300.0);
        let t0 = 7_000_000_000u64;
        let mut swipe = DirectSwipe::press((), 40.0, 1.0, 0.0, t0, t0);
        let mut x = 40.0;
        let mut last_child_x = 0.0;
        let mut last_parent_x = -400.0;
        for step in 1..=5u64 {
            x += 48.0;
            let now = t0 + step * FRAME;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [x, 200.0], [400.0, 600.0], now).with_device_ns(now);
            assert_eq!(swipe.pointer(&spec, &mv, x, false), SwipeStep::Moved);
            let (layer, below, below_color) = build_stack(2, std::cmp::Ordering::Less, PageSwipe::Active { settle: swipe.settle(), back: None, left: false }, now);
            let child_x = layer.expect("held child page slides right");
            let parent_x = below.expect("held parent page slides in from left");
            assert_eq!(below_color, Some(page_color(1).0), "reveals parent page 1, not previously popped child page 3");
            assert!((child_x - (x - 40.0)).abs() < 1e-2 && (parent_x - (child_x - 400.0)).abs() < 1e-2);
            (last_child_x, last_parent_x) = (child_x, parent_x);
        }

        let up_ns = t0 + 6 * FRAME;
        let up = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [x, 200.0], [400.0, 600.0], up_ns).with_device_ns(up_ns);
        assert_eq!(swipe.pointer(&spec, &up, x, false), SwipeStep::Released { target: 400.0, index: 1 });
        let (rel_child, rel_parent, _) = build_stack(2, std::cmp::Ordering::Less, PageSwipe::Active { settle: swipe.settle(), back: Some(true), left: false }, up_ns);
        let mut child_xs = vec![rel_child.expect("release child")];
        let mut parent_xs = vec![rel_parent.expect("release parent")];
        let mut settled_ns = up_ns;
        for frame in 1..=60u64 {
            let now = up_ns + frame * FRAME;
            let (layer, below, below_color) = build_stack(1, std::cmp::Ordering::Less, PageSwipe::Active { settle: swipe.settle(), back: Some(true), left: true }, now);
            match (layer, below) {
                (Some(parent_x), Some(child_x)) => {
                    assert_eq!(below_color, Some(page_color(2).0), "popped child page 2 continues sliding off");
                    assert!((child_x - (parent_x + 400.0)).abs() < 1e-2);
                    parent_xs.push(parent_x);
                    child_xs.push(child_x);
                }
                (None, None) => {
                    settled_ns = now;
                    break;
                }
                other => panic!("unexpected partial slide state: {other:?}"),
            }
        }
        assert!(settled_ns > up_ns && child_xs.len() >= 3);
        let mut prev_child = last_child_x;
        let mut prev_parent = last_parent_x;
        for (&cx, &px) in child_xs.iter().zip(&parent_xs) {
            assert!(cx > prev_child && px > prev_parent, "monotonic slide across pop: child {cx} <= {prev_child} or parent {px} <= {prev_parent}");
            (prev_child, prev_parent) = (cx, px);
        }

        let after_rest = build_stack(1, std::cmp::Ordering::Less, PageSwipe::Rest, settled_ns + FRAME);
        assert_eq!((after_rest.0, after_rest.1), (None, None), "clearing swipe after settle must not start a second animation");

        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 9_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 10_000_000_000);
        let c0 = 11_000_000_000u64;
        let mut cancel_swipe = DirectSwipe::press((), 40.0, 1.0, 0.0, c0, c0);
        let mv = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Move, [120.0, 200.0], [400.0, 600.0], c0 + FRAME).with_device_ns(c0 + FRAME);
        assert_eq!(cancel_swipe.pointer(&spec, &mv, 120.0, false), SwipeStep::Moved);
        let cancel_ev = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Cancel, [120.0, 200.0], [400.0, 600.0], c0 + 2 * FRAME).with_device_ns(c0 + 2 * FRAME);
        assert_eq!(cancel_swipe.pointer(&spec, &cancel_ev, 120.0, false), SwipeStep::Cancelled);
        let (mid_x, _, _) = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Active { settle: cancel_swipe.settle(), back: Some(false), left: false }, c0 + 3 * FRAME);
        assert!(mid_x.is_some_and(|v| v > 0.0 && v < 80.0), "cancelled slide springs back toward 0: {mid_x:?}");
        let (done_x, done_below, _) = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Active { settle: cancel_swipe.settle(), back: Some(false), left: false }, c0 + 2_000_000_000);
        assert_eq!((done_x, done_below), (None, None));
    }

    #[test]
    fn page_stack_rtl_slides_left_on_back_swipe_and_regrab_keeps_sampled_offset() {
        use std::cell::RefCell;
        use crate::{ControlTransitions, PageSwipeTrack, PointerEvent, PointerPhase, PointerSource, SettleSpec, SwipeStep};
        use ctk_scene::Color;

        const FRAME: u64 = 16_666_667;
        let motion = crate::MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 400.0, 600.0);
        let pool = StableTransformPool::<u64>::new();
        let look = StackLook::Slide { vertical: false, radii: Radii::ZERO };
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let page_color = |page: u64| Color::rgba(page as f32 * 0.2, 0.5, 0.7, 1.0);
        let build_stack = |stack_id: u64, page: u64, dir: std::cmp::Ordering, swipe: PageSwipe, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<(), u8>::new([400.0, 600.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: stack_id,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe,
                look,
                pool: &pool,
                key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(pane).fill(page_color(page)).finish());
            transitions.borrow_mut().set_current_owner(None);
            let tx_id = |page_key: u64| pool.id_for(crate::hash_key((stack_id, "page", page_key)));
            let offset = |page_key: u64| builder.transforms.iter().find(|t| t.id == tx_id(page_key)).map(|t| t.translation[0]);
            let other = if page == 1 { 2 } else { 1 };
            (offset(page), offset(other))
        };

        let _ = build_stack(21, 1, std::cmp::Ordering::Equal, PageSwipe::Rest.with_rtl(true), 0);
        let _ = build_stack(21, 2, std::cmp::Ordering::Greater, PageSwipe::Rest.with_rtl(true), 1_000_000_000);
        let (push_live, push_old) = build_stack(21, 2, std::cmp::Ordering::Greater, PageSwipe::Rest.with_rtl(true), 1_000_000_000 + FRAME);
        assert!(push_live.is_some_and(|v| v < 0.0 && v > -400.0), "RTL forward push enters from left: {push_live:?}");
        assert!(push_old.is_some_and(|v| v > 0.0 && v < 400.0), "RTL forward push exits to right: {push_old:?}");
        let _ = build_stack(21, 2, std::cmp::Ordering::Greater, PageSwipe::Rest.with_rtl(true), 2_000_000_000);

        let spec = SettleSpec::stops(vec![0.0, 400.0], motion.navigation, 300.0);
        let mut rtl_track = PageSwipeTrack::<u64>::new();
        let t0 = 3_000_000_000u64;
        rtl_track.press(2, 360.0, -1.0, t0, t0);
        let mut x = 360.0;
        let mut last_child_x = 0.0;
        let mut last_parent_x = 400.0;
        for step in 1..=5u64 {
            x -= 48.0;
            let now = t0 + step * FRAME;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [x, 200.0], [400.0, 600.0], now).with_device_ns(now);
            assert_eq!(rtl_track.pointer(&spec, &mv, x, false), SwipeStep::Moved);
            let (layer, below) = build_stack(21, 2, std::cmp::Ordering::Greater, rtl_track.page_swipe_with_rtl(&2, true), now);
            let child_x = layer.expect("RTL held child slides left");
            let parent_x = below.expect("RTL held parent enters from right");
            let dragged = 360.0 - x;
            assert!((child_x - (-dragged)).abs() < 1e-2 && (parent_x - (400.0 - dragged)).abs() < 1e-2, "{child_x}, {parent_x}");
            (last_child_x, last_parent_x) = (child_x, parent_x);
        }

        let up_ns = t0 + 6 * FRAME;
        let up = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [x, 200.0], [400.0, 600.0], up_ns).with_device_ns(up_ns);
        assert_eq!(rtl_track.pointer(&spec, &up, x, false), SwipeStep::Released { target: 400.0, index: 1 });
        let (rel_child, rel_parent) = build_stack(21, 2, std::cmp::Ordering::Greater, rtl_track.page_swipe_with_rtl(&2, true), up_ns);
        let (rel_child, rel_parent) = (rel_child.unwrap(), rel_parent.unwrap());
        assert!(rel_child < last_child_x && rel_parent < last_parent_x && (rel_parent - (rel_child + 400.0)).abs() < 1e-2);
        let mut prev_child = rel_child;
        let mut prev_parent = rel_parent;
        let mut frames = 0;
        for frame in 1..=60u64 {
            let now = up_ns + frame * FRAME;
            let (layer, below) = build_stack(21, 1, std::cmp::Ordering::Less, rtl_track.page_swipe_with_rtl(&1, true), now);
            match (layer, below) {
                (Some(parent_x), Some(child_x)) => {
                    assert!(child_x < prev_child && parent_x < prev_parent, "RTL commit slides monotonically left: {child_x}/{prev_child}, {parent_x}/{prev_parent}");
                    assert!((parent_x - (child_x + 400.0)).abs() < 1e-2);
                    (prev_child, prev_parent) = (child_x, parent_x);
                    frames += 1;
                }
                (None, None) => break,
                other => panic!("unexpected RTL slide state: {other:?}"),
            }
        }
        assert!(frames >= 3);

        let _ = build_stack(22, 1, std::cmp::Ordering::Equal, PageSwipe::Rest.with_rtl(true), 5_000_000_000);
        let _ = build_stack(22, 2, std::cmp::Ordering::Greater, PageSwipe::Rest.with_rtl(true), 6_000_000_000);
        let _ = build_stack(22, 2, std::cmp::Ordering::Greater, PageSwipe::Rest.with_rtl(true), 7_000_000_000);
        let mut ltr_track = PageSwipeTrack::<u64>::new();
        let _ = build_stack(23, 1, std::cmp::Ordering::Equal, PageSwipe::Rest, 7_000_000_000);
        let _ = build_stack(23, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 8_000_000_000);
        let _ = build_stack(23, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 9_000_000_000);
        let c0 = 10_000_000_000u64;
        ltr_track.press(2, 40.0, 1.0, c0, c0);
        let mv_ltr = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Move, [140.0, 200.0], [400.0, 600.0], c0 + FRAME).with_device_ns(c0 + FRAME);
        assert_eq!(ltr_track.pointer(&spec, &mv_ltr, 140.0, false), SwipeStep::Moved);
        let (ltr_live, ltr_below) = build_stack(23, 2, std::cmp::Ordering::Greater, ltr_track.page_swipe_with_rtl(&2, false), c0 + FRAME);
        assert!((ltr_live.unwrap() - 100.0).abs() < 1e-2 && (ltr_below.unwrap() - (-300.0)).abs() < 1e-2);

        let mut regrab = PageSwipeTrack::<u64>::new();
        regrab.press(2, 360.0, -1.0, c0, c0);
        let mv_rtl = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Move, [260.0, 200.0], [400.0, 600.0], c0 + FRAME).with_device_ns(c0 + FRAME);
        assert_eq!(regrab.pointer(&spec, &mv_rtl, 260.0, false), SwipeStep::Moved);
        let up_cancel = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Cancel, [260.0, 200.0], [400.0, 600.0], c0 + 2 * FRAME).with_device_ns(c0 + 2 * FRAME);
        assert_eq!(regrab.pointer(&spec, &up_cancel, 260.0, false), SwipeStep::Cancelled);
        let grab_ns = c0 + 4 * FRAME;
        let sampled = regrab.sample(grab_ns);
        assert!(sampled > 0.0 && sampled < 100.0, "{sampled}");
        regrab.press(2, 300.0, -1.0, grab_ns, grab_ns);
        let (regrab_live, _) = build_stack(22, 2, std::cmp::Ordering::Greater, regrab.page_swipe_with_rtl(&2, true), grab_ns);
        assert!((regrab_live.unwrap() - (-sampled)).abs() < 1e-2, "RTL regrab preserves sampled offset: {regrab_live:?} vs {}", -sampled);
    }

    #[test]
    fn search_dialog_paint_embedded_mounts_body_without_scrim_or_card_surface() {
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"embedded-search");
        let hit = |key| LocalHit::probe(mount, key);
        let viewport = [390.0, 844.0];
        let mut search_state = SearchDialogState::new(ScrollAreaKey(3));
        let _ = search_state.sync(true, None, "brush", 13.0);
        let (pool, scrollbars) = (StableTransformPool::<u64>::new(), crate::ScrollbarReveal::default());
        for (show_results, expected) in [(true, &[5, 8, 10, 11][..]), (false, &[5][..])] {
            let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let layout = SearchDialog {
                class: DefaultDialogClass::Search, field_class: Default::default(), viewport,
                frame: DialogFrame { area: Rect::new(16.0, 120.0, 358.0, 500.0), width: 358.0, align: DialogAlign::Fill, inset: 0.0, gap: 8.0 },
                row_h: 36.0, row_gap: 2.0, state: &search_state,
                results: SearchResultsScroll { pool: &pool, key: 3, class: DefaultClass, scrollbars: &scrollbars, hit: hit(8) }, unit: "", detail: "Switches to Brush", empty: "No matches",
                dialog_title: "Search", input_label: "Query", placeholder: "Search",
                close_label: "Close", results_label: "Results", announcement: "", selected: Some(0), show_results, result_count: 2,
                scrim: hit(1), card: hit(2), input_hit: hit(5), close_hit: None, owner: 7, transform: TransformId::ROOT,
                ids: SearchDialogIds {
                    parent: NodeId(1), dialog: NodeId(40), input: NodeId(41),
                    close: NodeId(42), results: NodeId(43),
                    dialog_author: "dlg", input_author: "inp", close_author: "cls",
                    results_author: "res", result_prefix: "row-",
                },
            }
            .paint_embedded(&mut PaintCtx::from_builder(&mut out), &theme, |idx| SearchResult {
                label: if idx == 0 { "Brush" } else { "Eraser" },
                location: "", shortcut: if idx == 0 { "B" } else { "E" },
                description: "", checked: idx == 0, enabled: true, hit: hit(10 + idx as u64), node: NodeId(400 + idx as u64),
            });
            assert_eq!(layout.card, Rect::new(16.0, 120.0, 358.0, 500.0));
            let keys: Vec<u64> = out.hits.iter().map(|(_, h)| h.part_key).collect();
            assert_eq!(keys, expected, "value entry paints no results list whose empty scroll would reset the offset");
            let subtree = out.finish_owned(1, 7);
            assert_eq!(subtree.modal(), Some(ModalFocus { scope: FocusScopeId::modal(NodeId(40)), initial: NodeId(41) }));
            assert!(subtree.has_declared_a11y());
        }
    }

    #[test]
    fn search_dialog_reveal_takes_over_from_a_held_trackpad_scroll_and_stops_its_fling() {
        use ctk_scene::{ScrollNode, Size, SyncedScrollOffset};
        let mut state = SearchDialogState::new(ScrollAreaKey(3));
        let _ = state.sync(true, None, "e", 13.0);
        let scroll_id = ctk_scene::ScrollTree::default().push(ScrollNode { offset: SyncedScrollOffset::default(), content_size: Size::new(300.0, 300.0),
            viewport_size: Size::new(300.0, 100.0), transform: TransformId::ROOT });
        let binding = crate::ScrollBinding { built_offset_y: 0.0, scroll_id, transform_id: TransformId::ROOT,
            viewport_rect: Rect::new(0.0, 0.0, 300.0, 100.0), max_scroll_y: 200.0, axis: contact_gestures::Axis::Vertical };
        state.results_mut().on_binding(binding, crate::LayoutPhase::Stable);
        let _ = state.results_mut().handle_scroll::<()>(&crate::ScrollInput::new([10.0, 10.0], [0.0, 80.0], 1_000).with_gesture(crate::ScrollGesture::Held, 1_000), binding);
        assert!(state.results().has_scroll_gesture() && state.results().offset_y() > 0.0);
        state.reveal_selection();
        assert_eq!(state.results_offset(Some((0.0, 36.0)), 100.0, 300.0), 0.0);
        let update = state.sync_reveal::<()>();
        assert_eq!(update.effects_vec(), vec![crate::Effect::CancelFling(ScrollAreaKey(3)), crate::Effect::ScrollTo(ScrollAreaKey(3), 0.0)]);
        assert!(!state.results().has_scroll_gesture(), "lifting the fingers later cannot settle back to where they scrolled");
        assert_eq!(state.results().offset_y(), 0.0);

        struct SearchComp;
        impl crate::Component for SearchComp {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = (&'a mut SearchDialogState, crate::ScrollBinding);
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
            fn scroll_area(ctx: &Self::EventCtx<'_>, target: &u8) -> Option<crate::ScrollBinding> { (*target == 1).then_some(ctx.1) }
            fn scroll_view<'a, 'b>(&'a mut self, ctx: &'a mut Self::EventCtx<'b>, target: &u8) -> Option<&'a mut crate::ScrollView> {
                (*target == 1).then_some(ctx.0.results_mut())
            }
        }
        let mut components = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(SearchComp);
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push_scroll_viewport(binding.viewport_rect, binding.scroll_id, 0, 1);
        let hit = || Some((crate::RoutedHit { owner: 0, target: 1 }, binding.viewport_rect));
        let _ = components.route_mounted_pointer(&mut (&mut state, binding), &hits, &[], crate::PointerEvent::touch(1, crate::PointerPhase::Down, [10.0, 60.0], [300.0, 200.0], 2_000_000), hit());
        let _ = components.route_mounted_pointer(&mut (&mut state, binding), &hits, &[], crate::PointerEvent::touch(1, crate::PointerPhase::Move, [10.0, 20.0], [300.0, 200.0], 9_000_000), hit());
        assert!(state.results().has_active_drag());
        state.reveal_selection();
        let update = state.sync_reveal::<()>();
        assert!(!state.results().has_active_drag(), "a finger holding the list lets go of it, so lifting cannot hide the selection again");
        assert_eq!(update.effects_vec(), vec![crate::Effect::CancelFling(ScrollAreaKey(3))], "a change while the results are hidden still stops their fling");
        let (up, _) = components.route_mounted_pointer(&mut (&mut state, binding), &hits, &[], crate::PointerEvent::touch(1, crate::PointerPhase::Up, [10.0, 20.0], [300.0, 200.0], 12_000_000), hit());
        assert!(!up.effects_iter().any(|e| matches!(e, crate::Effect::StartFling(_))), "lifting after reveal does not fling the list");

        let _ = state.results_mut().handle_scroll::<()>(&crate::ScrollInput::new([10.0, 10.0], [0.0, 30.0], 10_000_000).with_gesture(crate::ScrollGesture::Stream(crate::GlideSource::App), 10_000_000), binding);
        assert!(state.results_mut().scroll_release_due().is_some());
        state.reveal_selection();
        let _ = state.sync_reveal::<()>();
        assert_eq!(state.results().scroll_release_due(), None, "a trackpad scroll that just ended cannot start a fling once the results are hidden");
    }

    #[test]
    fn search_dialog_keeps_its_results_scroll_through_parameter_entry_and_resets_on_reopening() {
        let mut state = SearchDialogState::new(ScrollAreaKey(3));
        assert_eq!(state.sync(true, None, "e", 13.0), Some(true));
        let _ = state.results_mut().sync_offset(120.0, Some(240.0));
        assert_eq!(state.sync(true, Some("brush-size"), "12", 13.0), Some(true));
        let _ = state.handle_ime(&ImeEvent { commit: Some("24".into()), ..Default::default() });
        assert_eq!(state.query_text(), "24", "typing replaces the value the step opened with");
        assert_eq!(state.sync(true, None, "e", 13.0), Some(true));
        let _ = state.handle_ime(&ImeEvent { commit: Some("r".into()), ..Default::default() });
        assert_eq!(state.query_text(), "er", "going back continues the search text");
        assert_eq!(state.results().offset_y(), 120.0, "entering and leaving a value keeps the results where they were");
        assert_eq!(state.sync(false, None, "", 13.0), Some(false));
        assert_eq!(state.sync(true, None, "", 13.0), Some(true));
        assert_eq!(state.results().offset_y(), 0.0, "reopening starts at the top");

        let _ = state.results_mut().sync_offset(120.0, Some(240.0));
        state.reveal_selection();
        assert_eq!(state.results_offset(None, 100.0, 340.0), 0.0, "a list with nothing highlighted is shown from its top");
    }

    #[test]
    fn search_dialog_ime_preedit_emits_query_edited_and_updates_query_text() {
        let mut state = SearchDialogState::new(ScrollAreaKey(3));
        let intent = |update: Option<Update<SearchKeyAction>>| update.and_then(|u| u.into_intents().next());
        assert_eq!(state.sync(true, None, "", 13.0), Some(true));
        assert_eq!(state.query_text(), "");
        assert_eq!(state.committed_text(), "");

        let preedit = ImeEvent {
            preedit: Some("fit".into()),
            preedit_cursor: Some((3, 3)),
            ..Default::default()
        };
        assert_eq!(intent(state.handle_ime(&preedit)), Some(SearchKeyAction::QueryEdited));
        assert_eq!(state.query_text(), "fit");
        assert_eq!(state.committed_text(), "");
        assert!(state.field().is_composing());

        assert_eq!(state.sync(true, None, "fit", 13.0), None);
        assert!(state.field().is_composing());
        assert_eq!(state.query_text(), "fit");

        let cursor_only = ImeEvent {
            preedit: Some("fit".into()),
            preedit_cursor: Some((1, 1)),
            ..Default::default()
        };
        assert_eq!(intent(state.handle_ime(&cursor_only)), Some(SearchKeyAction::Editing));

        assert_eq!(intent(state.handle_ime(&ImeEvent::default())), Some(SearchKeyAction::QueryEdited));
        assert_eq!(state.query_text(), "");
        assert!(!state.field().is_composing());
    }

    #[test]
    fn search_dialog_escape_clears_query_only_when_configured_and_outside_parameters() {
        let escape = KeyPress { keysym: crate::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() };
        let intent = |update: Option<Update<SearchKeyAction>>| update.and_then(|u| u.into_intents().next());

        let mut clearing = SearchDialogState::new(ScrollAreaKey(3)).with_clear_on_escape();
        assert_eq!(clearing.sync(true, None, "new set", 13.0), Some(true));
        assert_eq!(clearing.field_mut().ime_state().unwrap().cursor_byte, 7);
        assert_eq!(intent(clearing.handle_key(&escape, true)), Some(SearchKeyAction::QueryEdited));
        assert_eq!(clearing.query_text(), "");
        assert_eq!(clearing.field_mut().ime_state().unwrap().cursor_byte, 0);
        assert_eq!(intent(clearing.handle_key(&escape, true)), Some(SearchKeyAction::Back));

        assert_eq!(clearing.sync(true, Some("brush-size"), "24", 13.0), Some(true));
        assert_eq!(intent(clearing.handle_key(&escape, false)), Some(SearchKeyAction::Back));
        assert_eq!(clearing.query_text(), "24");

        let mut closing = SearchDialogState::new(ScrollAreaKey(3));
        assert_eq!(closing.sync(true, None, "new set", 13.0), Some(true));
        assert_eq!(intent(closing.handle_key(&escape, true)), Some(SearchKeyAction::Back));
        assert_eq!(closing.query_text(), "new set");
    }

    #[test]
    fn search_dialog_clips_results_above_detail_footer_without_overlapping_text_runs() {
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"short-search");
        let hit = |key| LocalHit::probe(mount, key);
        let viewport = [390.0, 844.0];
        let mut search_state = SearchDialogState::new(ScrollAreaKey(3));
        let _ = search_state.sync(true, None, "fit", 13.0);
        let (pool, scrollbars) = (StableTransformPool::<u64>::new(), crate::ScrollbarReveal::default());
        let labels = [
            "Undo",
            "Fit canvas",
            "Save",
            "Preferences",
            "Keyboard Shortcuts",
            "Redo",
            "Export",
            "New Layer",
        ];
        let shortcuts = ["Ctrl+Z", "Ctrl+0", "Ctrl+S", "Ctrl+,", "Ctrl+Shift+?", "Ctrl+Y", "Ctrl+E", "Ctrl+Shift+N"];
        let detail = "Menu: Edit › Undo";

        for (embedded, selected) in [(true, Some(0)), (false, None), (true, Some(5))] {
            let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let frame = DialogFrame {
                area: Rect::new(12.0, 120.0, 366.0, 260.0),
                width: 366.0,
                align: if embedded { DialogAlign::Fill } else { DialogAlign::Top },
                inset: 12.0,
                gap: 8.0,
            };
            let dialog = SearchDialog {
                class: DefaultDialogClass::Search, field_class: Default::default(),
                viewport,
                frame,
                row_h: 44.0,
                row_gap: 2.0,
                state: &search_state,
                results: SearchResultsScroll { pool: &pool, key: 3, class: DefaultClass, scrollbars: &scrollbars, hit: hit(8) },
                unit: "",
                detail,
                empty: "No matches",
                dialog_title: "Search",
                input_label: "Query",
                placeholder: "Search",
                close_label: "Close",
                results_label: "Results",
                announcement: "",
                selected,
                show_results: true,
                result_count: labels.len(),
                scrim: hit(1),
                card: hit(2),
                input_hit: hit(5),
                close_hit: (!embedded).then(|| hit(6)),
                owner: 7,
                transform: TransformId::ROOT,
                ids: SearchDialogIds {
                    parent: NodeId(1),
                    dialog: NodeId(50),
                    input: NodeId(51),
                    close: NodeId(52),
                    results: NodeId(53),
                    dialog_author: "dlg",
                    input_author: "inp",
                    close_author: "cls",
                    results_author: "res",
                   
                    result_prefix: "row-",
                },
            };
            let mut ctx = PaintCtx::from_builder(&mut out);
            let layout = dialog.layout(&ctx, &theme);
            let make_result = |idx: usize| SearchResult {
                label: labels[idx],
                location: "",
                shortcut: shortcuts[idx],
                description: "",
                checked: false,
                enabled: true,
                hit: hit(100 + idx as u64),
                node: NodeId(500 + idx as u64),
            };
            if embedded {
                let _ = dialog.paint_embedded(&mut ctx, &theme, make_result);
            } else {
                dialog.paint(&mut ctx, &theme, make_result);
            }

            assert!(layout.body.intersect(layout.footer).is_empty());
            let detail_rect = out.list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == detail => Some(run.rect),
                _ => None,
            }).expect("detail text run");
            assert!(detail_rect.y >= layout.footer.y - 1e-3 && detail_rect.max_y() <= layout.footer.max_y() + 1e-3);

            let row_runs: Vec<(String, Rect, Option<ctk_scene::ClipId>)> = out.list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::TextRun(run) if labels.contains(&run.text.as_ref()) || shortcuts.contains(&run.text.as_ref()) => {
                    Some((run.text.to_string(), run.rect, run.clip))
                }
                _ => None,
            }).collect();
            let painted_labels: Vec<&str> = row_runs.iter().filter_map(|(t, _, _)| labels.contains(&t.as_str()).then_some(t.as_str())).collect();
            assert_eq!(painted_labels.len(), labels.len(), "every result is laid out in the scrolled list: {painted_labels:?}");
            assert!(row_runs.iter().any(|(_, rect, _)| rect.y > layout.body.max_y()), "results past the body scroll instead of being dropped");

            for (text, _, clip) in row_runs {
                let clip = clip.and_then(|clip| out.clips.get(clip)).unwrap_or_else(|| panic!("result text run {text} must be clipped"));
                assert_eq!(clip.rect, layout.body, "result text run {text} is clipped to the results above the detail footer");
            }
        }
    }

    #[test]
    fn page_stack_slide_retargets_mid_flight_tap_interrupts_without_jumping() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::PaintCtx;
        use crate::style::{ControlTransitions, MotionTokens};

        const MS: u64 = 1_000_000;
        let motion = MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 400.0, 600.0);
        let pool = StableTransformPool::<u64>::new();
        let look = StackLook::Slide { vertical: false, radii: Radii::ZERO };
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let build_stack = |page: u64, dir: std::cmp::Ordering, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<(), u8>::new(
                [400.0, 600.0],
                1.0,
                false,
                crate::InteractionSnapshot::empty(),
                ctk_scene::CornerCurve::SQUIRCLE,
            );
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 29,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest,
                look,
                pool: &pool,
                key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| {
                ctx.declare(pane).fill(Color::rgba(page as f32 * 0.2, 0.4, 0.8, 1.0)).finish()
            });
            transitions.borrow_mut().set_current_owner(None);
            let tx_id = |page_key: u64| pool.id_for(crate::hash_key((29u64, "page", page_key)));
            let offset = |page_key: u64| builder.transforms.iter().find(|t| t.id == tx_id(page_key)).map(|t| t.translation[0]);
            (offset(1), offset(2), offset(3))
        };

        let _ = build_stack(1, std::cmp::Ordering::Equal, 0);
        let _ = build_stack(2, std::cmp::Ordering::Greater, 10 * MS);
        let (mid_a, mid_b, _) = build_stack(2, std::cmp::Ordering::Greater, 90 * MS);
        let (mid_b, mid_a) = (mid_b.expect("incoming B mid-slide"), mid_a.expect("outgoing A mid-slide"));
        assert!(mid_b > 10.0 && mid_b < 390.0 && mid_a < -10.0 && mid_a > -390.0);

        let (rev_a0, rev_b0, _) = build_stack(1, std::cmp::Ordering::Less, 90 * MS);
        let (rev_a0, rev_b0) = (rev_a0.expect("returning A at interrupt"), rev_b0.expect("outgoing B at interrupt"));
        assert!((rev_b0 - mid_b).abs() < 0.5, "outgoing B must not jump on reversal: {mid_b} -> {rev_b0}");
        assert!((rev_a0 - mid_a).abs() < 0.5, "returning A must not jump on reversal: {mid_a} -> {rev_a0}");
        assert!(((rev_b0 - rev_a0) - 400.0).abs() < 0.5);

        let (rev_a1, rev_b1, _) = build_stack(1, std::cmp::Ordering::Less, 170 * MS);
        let (rev_a1, rev_b1) = (rev_a1.expect("returning A mid-reversal"), rev_b1.expect("outgoing B mid-reversal"));
        assert!(rev_a1 > rev_a0 && rev_a1 < 0.0 && rev_b1 > rev_b0 && rev_b1 < 400.0);
        assert!(((rev_b1 - rev_a1) - 400.0).abs() < 0.5);

        let (done_a, done_b, _) = build_stack(1, std::cmp::Ordering::Less, 400 * MS);
        assert_eq!((done_a, done_b), (None, None));

        let _ = build_stack(2, std::cmp::Ordering::Greater, 500 * MS);
        let (_, chain_b, _) = build_stack(2, std::cmp::Ordering::Greater, 580 * MS);
        let chain_b = chain_b.expect("incoming B before chain");
        let (_, chain_b0, chain_c0) = build_stack(3, std::cmp::Ordering::Greater, 580 * MS);
        let (chain_c0, chain_b0) = (chain_c0.expect("incoming C"), chain_b0.expect("outgoing B on chain"));
        assert!((chain_b0 - chain_b).abs() < 0.5, "outgoing B must not jump on forward chain: {chain_b} -> {chain_b0}");
        assert!(((chain_c0 - chain_b0) - 400.0).abs() < 0.5, "C enters edge-to-edge behind B: {chain_b0} vs {chain_c0}");
    }

    #[test]
    fn page_stack_history_answers_the_live_page_offset_at_later_times_without_a_rebuild() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::PaintCtx;
        use crate::style::{ControlTransitions, MotionTokens};

        const MS: u64 = 1_000_000;
        let motion = MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 400.0, 600.0);
        let pool = StableTransformPool::<u64>::new();
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let build_stack = |page: u64, dir: std::cmp::Ordering, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<(), u8>::new(
                [400.0, 600.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE,
            );
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 29,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest,
                look: StackLook::Slide { vertical: false, radii: Radii::ZERO },
                pool: &pool,
                key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| {
                ctx.declare(pane).fill(Color::rgba(page as f32 * 0.2, 0.4, 0.8, 1.0)).finish()
            });
            transitions.borrow_mut().set_current_owner(None);
            let tx = pool.id_for(crate::hash_key((29u64, "page", page)));
            builder.transforms.iter().find(|t| t.id == tx).map_or(0.0, |t| t.translation[0])
        };
        let slide = || transitions.borrow().page_slide(&1, 29).expect("page history slide");

        let _ = build_stack(1, std::cmp::Ordering::Equal, 0);
        assert_eq!(slide().motion.offset_at(50 * MS), 0.0, "a page at rest stays at rest");
        let _ = build_stack(2, std::cmp::Ordering::Greater, 10 * MS);
        let forward = slide();
        assert_eq!(forward.page, 2);
        for t in [26, 58, 90] {
            let painted = build_stack(2, std::cmp::Ordering::Greater, t * MS);
            assert!((forward.motion.offset_at(t * MS) - painted).abs() < 0.5, "the +10 ms history must answer the page painted at +{t} ms: {} vs {painted}", forward.motion.offset_at(t * MS));
        }
        let _ = build_stack(1, std::cmp::Ordering::Less, 90 * MS);
        let back = slide();
        assert_eq!(back.page, 1);
        for t in [106, 170, 400] {
            let painted = build_stack(1, std::cmp::Ordering::Less, t * MS);
            assert!((back.motion.offset_at(t * MS) - painted).abs() < 0.5, "the reversed slide's history must answer the page painted at +{t} ms: {} vs {painted}", back.motion.offset_at(t * MS));
        }
        assert_eq!(back.motion.offset_at(400 * MS), 0.0);
    }

    #[test]
    fn page_stack_slide_transforms_and_clips_hits_and_a11y_bounds() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::PaintCtx;
        use crate::style::{ControlTransitions, MotionTokens};

        const MS: u64 = 1_000_000;
        let motion = MotionTokens::DEFAULT;
        let pane = Rect::new(0.0, 0.0, 395.0, 400.0);
        let back_rect = Rect::new(0.0, 0.0, 395.0, 44.0);
        let pool = StableTransformPool::<u64>::new();
        let look = StackLook::Slide { vertical: false, radii: Radii::ZERO };
        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let assemble_and_sample = |subtree: &crate::RetainedSubtree<u8, u8>, at_ns: u64| {
            let mut assembly = crate::SceneAssembly::<u8, u8>::new(
                pool.build_tree(),
                [395.0, 400.0],
                1.0,
                0.0,
                ctk_scene::CornerCurve::SQUIRCLE,
            );
            subtree.splice_into([0.0, 0.0], false, true, &mut assembly.splice_target(), |_| 1);
            let mut motion = crate::CompositorMotionState::new();
            let (scene, hits) = assembly.finalize(
                [395.0, 400.0],
                1,
                true,
                at_ns,
                &mut crate::PodDamageTracker::default(),
                &mut motion,
            );
            let mut tree = crate::TreeBuilder::new(accesskit::NodeId(1), accesskit::NodeId(1));
            let mut bounds = std::collections::HashMap::new();
            subtree.emit_declared_a11y(
                [0.0, 0.0],
                |tx| scene.transforms.get(tx).map(|n| n.translation),
                &[],
                &mut tree,
                &mut bounds,
            );
            let update = tree.finish(accesskit::Node::new(accesskit::Role::Window)).update;
            (scene, motion, hits, update, bounds)
        };
        let build = |page: u64, dir: std::cmp::Ordering, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<u8, u8>::new(
                [395.0, 400.0],
                1.0,
                true,
                crate::InteractionSnapshot::empty(),
                ctk_scene::CornerCurve::SQUIRCLE,
            );
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 31,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest,
                look,
                pool: &pool,
                key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| {
                ctx.declare(pane).fill(Color::rgba(0.2, 0.4, 0.8, 1.0)).finish();
                if page == 2 {
                    ctx.hit(back_rect, 9);
                    let mut node = accesskit::Node::new(accesskit::Role::MenuItem);
                    node.set_bounds(accesskit::Rect::new(
                        f64::from(back_rect.x),
                        f64::from(back_rect.y),
                        f64::from(back_rect.max_x()),
                        f64::from(back_rect.max_y()),
                    ));
                    ctx.a11y(Some(accesskit::NodeId(1)), accesskit::NodeId(90), || node);
                }
            });
            transitions.borrow_mut().set_current_owner(None);
            let subtree = builder.finish(1, None, pane, false, |_| 1);
            let initial = assemble_and_sample(&subtree, now_ns);
            (subtree, initial)
        };

        let _ = build(1, std::cmp::Ordering::Equal, 0);
        let (cached_subtree, (mut comp_scene, comp_motion, mut comp_hits, comp_update, comp_bounds)) =
            build(2, std::cmp::Ordering::Greater, 10 * MS);
        let mut live_motion = crate::CompositorMotionState::new();
        live_motion.sync_from(&comp_motion);
        let a11y_rect = |update: &accesskit::TreeUpdate| {
            update.nodes.iter().find(|(id, _)| *id == accesskit::NodeId(90)).and_then(|(_, n)| n.bounds())
        };
        assert!(comp_hits.hit_test_owned([200.0, 22.0]).is_none(), "offscreen Back must not fire at slide start");
        assert!(a11y_rect(&comp_update).is_none_or(|b| (b.x1 - b.x0) <= 0.5), "offscreen Back a11y bounds must be clipped empty");

        let mut step_compositor = |at_ns: u64| {
            let _ = live_motion.apply_and_step(at_ns, &mut comp_scene);
            let offsets = comp_scene.hit_regions.sample_transforms(&comp_scene.transforms);
            let _ = comp_hits.set_transform_offsets(&offsets);
            let mut update = comp_update.clone();
            for (id, node) in &mut update.nodes {
                if let Some(tb) = comp_bounds.get(id) {
                    tb.apply(node, |_| None, |tx| comp_hits.transform_offset(tx));
                }
            }
            (comp_hits.clone(), comp_scene.hit_regions.opaque_hit_sampled([250.0, 22.0], false, &[], &offsets).is_some(), a11y_rect(&update))
        };

        let (comp_hits_mid, comp_opaque_mid, comp_a11y_mid) = step_compositor(90 * MS);
        assert!(comp_opaque_mid, "compositor-only hit_regions must become opaque at mid-slide without reassembly");
        let (_, _, cached_hits_mid, cached_upd_mid, _) = assemble_and_sample(&cached_subtree, 90 * MS);
        let (_, _, fresh_hits_mid, fresh_upd_mid, _) = build(2, std::cmp::Ordering::Greater, 90 * MS).1;
        for (hits_mid, a11y_mid) in [
            (comp_hits_mid, comp_a11y_mid),
            (cached_hits_mid, a11y_rect(&cached_upd_mid)),
            (fresh_hits_mid, a11y_rect(&fresh_upd_mid)),
        ] {
            assert!(hits_mid.hit_test_owned([10.0, 22.0]).is_none(), "left margin before sliding Window must not hit Back");
            assert_eq!(hits_mid.hit_test_owned([250.0, 22.0]).map(|(_, _, t, _)| *t), Some(9));
            let b_mid = a11y_mid.expect("mid-slide Back a11y bounds");
            assert!(b_mid.x0 > 20.0 && b_mid.x1 <= 395.5, "mid-slide a11y bounds follow slide and clip to pane: {b_mid:?}");
        }

        let (comp_hits_end, _, comp_a11y_end) = step_compositor(400 * MS);
        let (_, _, cached_hits_end, cached_upd_end, _) = assemble_and_sample(&cached_subtree, 400 * MS);
        let (_, _, fresh_hits_end, fresh_upd_end, _) = build(2, std::cmp::Ordering::Greater, 400 * MS).1;
        for (hits_end, a11y_end) in [
            (comp_hits_end, comp_a11y_end),
            (cached_hits_end, a11y_rect(&cached_upd_end)),
            (fresh_hits_end, a11y_rect(&fresh_upd_end)),
        ] {
            assert_eq!(hits_end.hit_test_owned([10.0, 22.0]).map(|(_, _, t, _)| *t), Some(9));
            let b_end = a11y_end.expect("settled Back a11y bounds");
            assert!((b_end.x0 - 0.0).abs() < 0.5 && (b_end.x1 - 395.0).abs() < 0.5);
        }
    }

    #[test]
    fn page_stack_interrupted_committed_and_cancelled_swipes_seed_page_history() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::PaintCtx;
        use crate::style::{ControlTransitions, MotionTokens};

        const MS: u64 = 1_000_000;
        let pane = Rect::new(0.0, 0.0, 395.0, 400.0);
        let motion = MotionTokens::DEFAULT;
        let look = StackLook::Slide { vertical: false, radii: Radii::ZERO };
        let spec = crate::SettleSpec::stops(vec![0.0, pane.width], crate::SpringParams::new(0.9, 1.0, 360.0), 300.0);

        let run_case = |transitions: &RefCell<ControlTransitions<u8>>, pool: &StableTransformPool<u64>, page: u64, dir: std::cmp::Ordering, swipe: PageSwipe, now_ns: u64| {
            transitions.borrow_mut().step(now_ns, |_| {});
            transitions.borrow_mut().set_current_owner(Some(1));
            let mut builder = crate::SubtreeBuilder::<u8, u8>::new([395.0, 400.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(transitions, now_ns);
            PageStack {
                stack: 51,
                page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe,
                look,
                pool,
                key: |k| k,
            }.paint(&mut ctx, &motion, pane, |ctx, _| {
                ctx.declare(pane).fill(Color::rgba(0.2, 0.4, 0.8, 1.0)).finish();
            });
            transitions.borrow_mut().set_current_owner(None);
            let subtree = builder.finish(1, None, pane, false, |_| 1);
            let mut assembly = crate::SceneAssembly::<u8, u8>::new(pool.build_tree(), [395.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            subtree.splice_into([0.0, 0.0], false, true, &mut assembly.splice_target(), |_| 1);
            let mut comp = crate::CompositorMotionState::new();
            let (scene, _) = assembly.finalize([395.0, 400.0], 1, true, now_ns, &mut crate::PodDamageTracker::default(), &mut comp);
            let page_x = |k: u64| scene.transforms.get(pool.id_for(crate::hash_key((51u64, "page", k)))).map(|n| n.translation[0]);
            (page_x(1), page_x(2))
        };

        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let pool = StableTransformPool::<u64>::new();
        let _ = run_case(&transitions, &pool, 1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 10 * MS);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 500 * MS);

        let mut swipe = crate::PageSwipeTrack::new();
        swipe.press(2u64, 40.0, 1.0, 600 * MS, 600 * MS);
        for step in 1..=12u64 {
            let t = (600 + step * 16) * MS;
            let _ = swipe.drag(&spec, 40.0 + 20.0 * step as f32, t, t, false);
        }
        let up_t = 820 * MS;
        let up = crate::PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, crate::PointerPhase::Up, [280.0, 200.0], [395.0, 400.0], up_t).with_device_ns(up_t);
        let _ = swipe.pointer(&spec, &up, 280.0, false);
        let t_mid = up_t + 32 * MS;
        let (x1_before, x2_before) = run_case(&transitions, &pool, 1, std::cmp::Ordering::Less, swipe.page_swipe_with_rtl(&1, false), t_mid);
        let (x1_before, x2_before) = (x1_before.expect("page 1 x"), x2_before.expect("page 2 x"));
        assert!(x2_before > 240.0 && x2_before < 390.0 && x1_before < -5.0, "mid committed return: {x1_before} {x2_before}");
        let (x1_after, x2_after) = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, t_mid);
        assert!(
            (x2_after.unwrap_or(999.0) - x2_before).abs() < 0.5 && (x1_after.unwrap_or(999.0) - x1_before).abs() < 0.5,
            "reversing committed Back must continue from ({x1_before}, {x2_before}), got ({x1_after:?}, {x2_after:?})",
        );
        let t_second = t_mid + 38 * MS;
        let (x1_second_pre, x2_second_pre) = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, t_second);
        let (x1_second_post, x2_second_post) = run_case(&transitions, &pool, 1, std::cmp::Ordering::Less, PageSwipe::Rest, t_second);
        assert!(
            (x2_second_post.unwrap_or(999.0) - x2_second_pre.unwrap_or(-999.0)).abs() < 0.5
                && (x1_second_post.unwrap_or(999.0) - x1_second_pre.unwrap_or(-999.0)).abs() < 0.5,
            "second reversal must retire earlier swipe and stay continuous: ({x1_second_pre:?}, {x2_second_pre:?}) -> ({x1_second_post:?}, {x2_second_post:?})",
        );

        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let pool = StableTransformPool::<u64>::new();
        let _ = run_case(&transitions, &pool, 1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 10 * MS);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 500 * MS);
        let mut late_swipe = crate::PageSwipeTrack::new();
        late_swipe.press(2u64, 40.0, 1.0, 600 * MS, 600 * MS);
        let _ = late_swipe.drag(&spec, 80.0, 616 * MS, 616 * MS, false);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, late_swipe.page_swipe_with_rtl(&2, false), 616 * MS);
        let _ = late_swipe.drag(&spec, 280.0, 680 * MS, 680 * MS, false);
        let up_t = 700 * MS;
        let up = crate::PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, crate::PointerPhase::Up, [280.0, 200.0], [395.0, 400.0], up_t).with_device_ns(up_t);
        let _ = late_swipe.pointer(&spec, &up, 280.0, false);
        transitions.borrow_mut().handoff_page_swipe(&1, 51, Some(crate::PageSwipeHandoff {
            settle: late_swipe.settle(), from_page: Some(2), committed: true,
        }));
        let (lx1, _) = run_case(&transitions, &pool, 1, std::cmp::Ordering::Less, PageSwipe::Rest, up_t + 600 * MS);
        assert!(lx1.unwrap_or(0.0).abs() < 0.5, "handoff without release build must settle page 1 at x=0, got {lx1:?}");

        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let pool = StableTransformPool::<u64>::new();
        let _ = run_case(&transitions, &pool, 1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 10 * MS);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 500 * MS);

        let mut cancel_swipe = crate::PageSwipeTrack::new();
        cancel_swipe.press(2u64, 40.0, 1.0, 600 * MS, 600 * MS);
        for step in 1..=8u64 {
            let t = (600 + step * 16) * MS;
            let _ = cancel_swipe.drag(&spec, 40.0 + 137.0 * step as f32 / 8.0, t, t, false);
        }
        assert!(cancel_swipe.cancel(&spec, 744 * MS, false));
        let t_c = 760 * MS;
        let (cx1_before, cx2_before) = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, cancel_swipe.page_swipe_with_rtl(&2, false), t_c);
        let (cx1_before, cx2_before) = (cx1_before.expect("page 1 x"), cx2_before.expect("page 2 x"));
        assert!(cx2_before > 40.0 && cx2_before < 137.0, "mid cancel return: {cx1_before} {cx2_before}");
        let (cx1_after, cx2_after) = run_case(&transitions, &pool, 1, std::cmp::Ordering::Less, PageSwipe::Rest, t_c);
        assert!(
            (cx2_after.unwrap_or(999.0) - cx2_before).abs() < 0.5 && (cx1_after.unwrap_or(999.0) - cx1_before).abs() < 0.5,
            "tapping Back during cancelled swipe must continue from ({cx1_before}, {cx2_before}), got ({cx1_after:?}, {cx2_after:?})",
        );

        let transitions = RefCell::new(ControlTransitions::<u8>::new());
        let pool = StableTransformPool::<u64>::new();
        let _ = run_case(&transitions, &pool, 1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 10 * MS);
        let _ = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, PageSwipe::Rest, 500 * MS);

        let mut delayed = crate::PageSwipeTrack::new();
        delayed.press(2u64, 40.0, 1.0, 600 * MS, 600 * MS);
        for step in 1..=12u64 {
            let t = (600 + step * 16) * MS;
            let _ = delayed.drag(&spec, 40.0 + 20.0 * step as f32, t, t, false);
        }
        let up_t = 820 * MS;
        let up = crate::PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, crate::PointerPhase::Up, [280.0, 200.0], [395.0, 400.0], up_t).with_device_ns(up_t);
        let _ = delayed.pointer(&spec, &up, 280.0, false);
        let t_settled = up_t + 600 * MS;
        let (dx1_before, dx2_before) = run_case(&transitions, &pool, 2, std::cmp::Ordering::Greater, delayed.page_swipe_with_rtl(&2, false), t_settled);
        assert!(dx1_before.unwrap_or(999.0).abs() < 0.5 && (dx2_before.unwrap_or(0.0) - 395.0).abs() < 0.5, "settled before route: {dx1_before:?} {dx2_before:?}");
        let (dx1_after, _) = run_case(&transitions, &pool, 1, std::cmp::Ordering::Less, PageSwipe::Rest, t_settled);
        assert!(
            dx1_after.unwrap_or(0.0).abs() < 0.5,
            "delayed Back after settlement must stay at x=0, not restart at {dx1_after:?}",
        );
    }
}
