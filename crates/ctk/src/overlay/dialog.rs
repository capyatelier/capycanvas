use std::hash::Hash;

use accesskit::{NodeId, Role};
use ctk_scene::{Radii, Rect, TextAlign, TransformId};

use crate::a11y::{
    action_button, ak_rect, container_node, labeled_button, labeled_node, set_click_enabled,
};
use crate::focus::{FocusScopeId, ModalFocus};
use crate::interaction::Interaction;
use crate::mount::LocalHit;
use crate::paint::{ButtonParent, MountedButton, MountedFocus, PaintCtx};
use crate::paint::ScrollSpec;
use crate::style::{Border, ButtonCatalog, DialogCatalog, DialogStyle, ScrollbarCatalog, TextInputCatalog, TypeStyle};
use crate::tree::StableTransformPool;
use crate::text_edit::{
    KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_TAB, KEYSYM_UP, ImeEvent, KeyPress,
    activation_key,
};
use crate::update::Update;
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
    Carried,
    Active { settle: crate::DragSettle, back: Option<bool>, left: bool },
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum PageMotion { Rest, Cover(f32), Uncover(f32), Slide(std::cmp::Ordering, f32) }

pub struct PageScope {
    saved: (TransformId, Option<ctk_scene::ClipId>, bool),
    start: usize,
    motion: PageMotion,
    clip: Option<ctk_scene::ClipId>,
    leaving: Option<std::sync::Arc<crate::paint::PaintedRegion>>,
    pane: Rect,
}

impl PageScope {
    pub fn still(&self) -> bool { self.motion != PageMotion::Rest }
}

impl<K: Eq + Hash> PageStack<'_, K> {
    pub fn paint<T, O, R>(&self, ctx: &mut PaintCtx<'_, T, O>, motion: &crate::MotionTokens, pane: Rect, f: impl FnOnce(&mut PaintCtx<'_, T, O>, bool) -> R) -> R {
        let scope = self.begin(ctx, motion, pane);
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

    fn layer<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, role: &str, offset: f32) -> TransformId {
        let key = (self.key)(crate::hash_key((self.stack, role)));
        ctx.alloc_transform(self.pool, key, self.along(offset), [1.0; 2])
    }

    fn replay_on<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, region: &crate::paint::PaintedRegion, role: &'static str, at: TransformId) {
        let (stack, key) = (self.stack, self.key);
        ctx.replay(region, at, self.pool, |id| key(crate::hash_key((stack, role, id))));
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

    pub fn begin<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, motion: &crate::MotionTokens, pane: Rect) -> PageScope {
        let memory = ctx.page_stack(self.stack, self.page.key, self.page.direction);
        let transition = self.look.transition();
        let extent = self.extent(pane);
        let page_motion = match (transition, self.swipe) {
            (StackTransition::Slide { .. }, PageSwipe::Carried | PageSwipe::Active { back: Some(true), .. }) => PageMotion::Rest,
            (StackTransition::Over | StackTransition::Sheet, PageSwipe::Rest | PageSwipe::Carried) | (StackTransition::Slide { .. }, _) => {
                let curve = transition.progress(motion);
                let key = (self.stack, "pages");
                let progress = if memory.changed { ctx.restart_value(key, 0.0, 1.0, Some(curve)) } else { ctx.transition_value(key, 1.0, Some(curve)) };
                match (transition, memory.direction) {
                    _ if progress >= 1.0 => PageMotion::Rest,
                    (StackTransition::Over | StackTransition::Sheet, None | Some(std::cmp::Ordering::Equal)) | (_, None) => PageMotion::Rest,
                    (StackTransition::Over | StackTransition::Sheet, Some(std::cmp::Ordering::Greater)) => PageMotion::Cover(progress),
                    (StackTransition::Over | StackTransition::Sheet, Some(_)) => PageMotion::Uncover(progress),
                    (StackTransition::Slide { .. }, Some(std::cmp::Ordering::Equal)) => PageMotion::Slide(self.page.key.cmp(&memory.previous), progress),
                    (StackTransition::Slide { .. }, Some(direction)) => PageMotion::Slide(direction, progress),
                }
            }
            (StackTransition::Over | StackTransition::Sheet, PageSwipe::Active { settle, back, left }) => {
                let offset = ctx.present_settle((self.stack, "swipe"), settle);
                let covered = 1.0 - offset / extent;
                match (back, left) {
                    (Some(true), true) if offset < extent => PageMotion::Uncover(offset / extent),
                    (None, _) | (Some(true), false) => PageMotion::Cover(covered),
                    (Some(false), _) if offset > 0.0 => PageMotion::Cover(covered),
                    _ => PageMotion::Rest,
                }
            }
        };
        let saved = (ctx.transform, ctx.clip, ctx.in_motion());
        let below = memory.below.clone();
        let clip = (page_motion != PageMotion::Rest)
            .then(|| ctx.push_clip(ctx.clip, pane, self.look.radii(), ctx.transform));
        let live = match page_motion {
            PageMotion::Rest => None,
            PageMotion::Cover(progress) => {
                ctx.with_clip_id(clip, |ctx| {
                    if let Some(region) = &below {
                        let at = self.layer(ctx, "below", 0.0);
                        self.replay_on(ctx, region, "below", at);
                    }
                    self.dim(ctx, pane, progress);
                });
                Some(extent * (1.0 - progress))
            }
            PageMotion::Uncover(_) => Some(0.0),
            PageMotion::Slide(direction, progress) => {
                let sign = if direction == std::cmp::Ordering::Greater { 1.0 } else { -1.0 };
                let old = if memory.direction == Some(std::cmp::Ordering::Greater) { below.as_ref() } else { memory.leaving.as_ref() };
                ctx.with_clip_id(clip, |ctx| {
                    if let Some(region) = old {
                        let at = self.layer(ctx, "below", -sign * extent * progress);
                        self.replay_on(ctx, region, "below", at);
                    }
                });
                Some(sign * extent * (1.0 - progress))
            }
        };
        let start = ctx.command_count();
        if let Some(offset) = live {
            let layer = self.layer(ctx, "layer", offset);
            (ctx.transform, ctx.clip) = (layer, clip);
            ctx.set_entering(true);
            if matches!(page_motion, PageMotion::Cover(_)) && let Some(cover) = self.look.cover() {
                self.paint_cover(ctx, pane, cover);
            }
        }
        PageScope {
            saved, start, motion: page_motion, clip,
            leaving: memory.leaving.filter(|_| matches!(page_motion, PageMotion::Uncover(_))),
            pane,
        }
    }

    pub fn end<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, scope: PageScope) {
        (ctx.transform, ctx.clip) = (scope.saved.0, scope.saved.1);
        ctx.set_entering(scope.saved.2);
        match scope.motion {
            PageMotion::Rest => if !ctx.in_motion() { ctx.record_page(self.stack, self.page.key, scope.start); },
            PageMotion::Uncover(progress) => if let Some(leaving) = &scope.leaving {
                ctx.with_clip_id(scope.clip, |ctx| {
                    self.dim(ctx, scope.pane, 1.0 - progress);
                    let at = self.layer(ctx, "leaving", self.extent(scope.pane) * progress);
                    if let Some(cover) = self.look.cover() {
                        ctx.with_transform(at, |ctx| self.paint_cover(ctx, scope.pane, cover));
                    }
                    self.replay_on(ctx, leaving, "leaving", at);
                });
            },
            PageMotion::Cover(_) | PageMotion::Slide(..) => {}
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
        mut slot: impl FnMut(&mut PaintCtx<'_, T, O>, &DialogStyle, DialogSlot, Rect),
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
            let surface = ctx.declare(card).radius(style.radius).shape(style.shape).border(style.surface_border);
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
            if style.highlight.0[3] > 0.0 {
                ctx.declare(card).radius(style.radius).shape(style.shape).border(Border::new(style.highlight, 1.0)).finish();
            }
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
        let side = start.map_or(0.0, |(_, r)| r.width).max(end.map_or(0.0, |(_, r)| r.width)) + style.gap;
        let title_w = (rect.width - side * 2.0).max(0.0);
        if let Some(subtitle) = self.subtitle.filter(|s| !s.is_empty()) {
            let sub_style = crate::TypeStyle {
                size: (style.body.size - 1.0).max(10.0),
                line_height: (style.body.line_height - 2.0).max(12.0),
                ..style.body
            };
            let total_h = style.heading.line_height + sub_style.line_height;
            let top = rect.y + (rect.height - total_h) * 0.5;
            let title = Rect::new(rect.x + side, top, title_w, style.heading.line_height);
            let sub = Rect::new(rect.x + side, title.max_y(), title_w, sub_style.line_height);
            ctx.declare(title).text(self.title, style.heading, style.heading_color, TextAlign::Center)
                .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            ctx.declare(sub).text(subtitle, sub_style, style.body_color, TextAlign::Center)
                .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        } else {
            let title = Rect::new(rect.x + side, rect.y + (rect.height - style.heading.line_height) * 0.5,
                title_w, style.heading.line_height);
            ctx.declare(title).text(self.title, style.heading, style.heading_color, TextAlign::Center)
                .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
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
}

impl Default for SearchDialogState {
    fn default() -> Self { Self { field: TextField::new(TextFieldKind::Search), param_key: None } }
}

impl SearchDialogState {
    pub fn sync(&mut self, open: bool, param: Option<&str>, initial: &str, font_size: f32) -> Option<bool> {
        if self.field.is_open() == open && (!open || self.param_key.as_deref() == param) { return None; }
        self.param_key = param.map(str::to_owned);
        if open {
            self.field.open(initial, font_size, 1.0);
            self.field.move_to_end();
        } else {
            self.field.close();
        }
        Some(open)
    }

    pub fn field(&self) -> &TextField { &self.field }
    pub fn field_mut(&mut self) -> &mut TextField { &mut self.field }

    pub fn handle_key(&mut self, key: &KeyPress, allow_move: bool) -> Option<Update<SearchKeyAction>> {
        if !self.field.is_open() { return None; }
        if !self.field.is_composing() && matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN) {
            return allow_move.then(|| Update::intent(SearchKeyAction::Move(if key.keysym == KEYSYM_UP { -1 } else { 1 })));
        }
        Some(Self::action(self.field.key(key)))
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> Option<Update<SearchKeyAction>> {
        self.field.is_open().then(|| Self::action(self.field.ime(ime)))
    }

    fn action(update: Update<TextFieldEvent>) -> Update<SearchKeyAction> {
        let action = match update.intents_iter().next() {
            Some(TextFieldEvent::Cancelled) => SearchKeyAction::Back,
            Some(TextFieldEvent::Submitted(_)) => SearchKeyAction::Commit,
            Some(TextFieldEvent::Edited(_)) => SearchKeyAction::QueryEdited,
            Some(TextFieldEvent::Blurred(_)) | None => SearchKeyAction::Editing,
        };
        update.effects_iter().fold(Update::intent(action), |out, effect| out.with_effect(effect.clone()))
    }

    pub fn committed_text(&self) -> String { self.field.value() }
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
    pub shortcut: S,
    pub description: S,
    pub checked: bool,
    pub enabled: bool,
    pub hit: LocalHit,
    pub node: NodeId,
}

pub struct SearchDialog<'a, C, O> {
    pub class: C,
    pub viewport: [f32; 2],
    pub frame: DialogFrame,
    pub row_h: f32,
    pub field: &'a TextField,
    pub unit: &'a str,
    pub detail: &'a str,
    pub empty: &'a str,
    pub dialog_title: &'a str,
    pub input_label: &'a str,
    pub placeholder: &'a str,
    pub close_label: &'a str,
    pub results_label: &'a str,
    pub selected: usize,
    pub show_results: bool,
    pub result_count: usize,
    pub scrim: LocalHit,
    pub card: LocalHit,
    pub input_hit: LocalHit,
    pub close_hit: LocalHit,
    pub owner: O,
    pub transform: TransformId,
    pub ids: SearchDialogIds<'a>,
}

const SEARCH_ROW_GAP: f32 = 2.0;
const SEARCH_CHECK_SIZE: f32 = 16.0;

impl<C: Copy, O: Copy + Eq + Hash> SearchDialog<'_, C, O> {
    pub fn paint<S: AsRef<str>, Th: DialogCatalog<Class = C> + TextInputCatalog>(
        self,
        ctx: &mut PaintCtx<'_, LocalHit, O>,
        theme: &Th,
        mut result_item: impl FnMut(usize) -> SearchResult<S>,
    ) {
        let rows = if self.show_results { self.result_count } else { 0 };
        let empty = self.show_results && rows == 0 && !self.empty.is_empty();
        let rows_h = if empty { self.row_h } else { (rows as f32 * (self.row_h + SEARCH_ROW_GAP) - SEARCH_ROW_GAP).max(0.0) };
        let detail_h = if self.detail.is_empty() { 0.0 } else { theme.dialog_style(self.class, ctx.tone, Interaction::NONE).body.line_height };
        let bar_h = theme.text_input_style(<Th as TextInputCatalog>::Class::default(), TextFieldKind::Search, ctx.tone, Interaction::FOCUSED).height;
        let layout = self.frame.layout([bar_h, rows_h, detail_h]);
        let ids = &self.ids;
        let surface = DialogSurface {
            class: self.class, viewport: self.viewport, layout, role: Role::Dialog,
            author: ids.dialog_author, label: self.dialog_title, description: "",
            parent: ids.parent, dialog: ids.dialog, initial_focus: ids.input, modal: true,
            scrim: self.scrim, card: self.card, owner: self.owner,
            motion: DialogMotion { transform: self.transform, present: Presented::Floating, pull: None },
        };
        surface.paint(ctx, theme, |ctx, style, slot, rect| match slot {
            DialogSlot::Header => self.paint_bar(ctx, theme, style, rect),
            DialogSlot::Body if empty => {
                let line = style.body.line_height;
                ctx.declare(Rect::new(rect.x, rect.y + (self.row_h - line) * 0.5, rect.width, line))
                    .text(self.empty, style.body, style.row_disabled_color, TextAlign::Center).max_lines(Some(1)).finish();
            }
            DialogSlot::Body => {
                let declare = ctx.declares_a11y();
                let mut result_ids = Vec::new();
                let mut bounds = Rect::ZERO;
                let line = style.row_text.line_height;
                for idx in 0..rows {
                    let SearchResult { label, shortcut, description, checked, enabled, hit: target, node: rid } = result_item(idx);
                    let row = Rect::new(rect.x, rect.y + idx as f32 * (self.row_h + SEARCH_ROW_GAP), rect.width, self.row_h);
                    if idx == self.selected {
                        ctx.declare(row).radius(8.0).fill(style.row_selected_fill).border(style.row_selected_border).finish();
                    }
                    let fg = if enabled { style.row_text_color } else { style.row_disabled_color };
                    let mut right = row.max_x() - 12.0;
                    if !shortcut.as_ref().is_empty() {
                        let width = ctx.measure_text(shortcut.as_ref(), style.row_text, None).width.ceil();
                        right -= width;
                        ctx.declare(Rect::new(right, row.y + (row.height - line) * 0.5, width, line))
                            .text(shortcut.as_ref(), style.row_text, style.row_disabled_color, TextAlign::End).max_lines(Some(1)).finish();
                        right -= 12.0;
                    }
                    if checked {
                        right -= SEARCH_CHECK_SIZE;
                        ctx.declare(Rect::new(right, row.y + (row.height - SEARCH_CHECK_SIZE) * 0.5, SEARCH_CHECK_SIZE, SEARCH_CHECK_SIZE))
                            .icon(style.check_icon, fg, Some(SEARCH_CHECK_SIZE)).finish();
                        right -= 12.0;
                    }
                    let text = Rect::new(row.x + 12.0, row.y + (row.height - line) * 0.5, (right - row.x - 12.0).max(8.0), line);
                    ctx.declare(text).text(label.as_ref(), style.row_text, fg, TextAlign::Start).max_lines(Some(1)).finish();
                    let visible = row.intersect(layout.body);
                    if visible.is_empty() { continue; }
                    ctx.hit_unconditional(visible, target);
                    if declare {
                        ctx.a11y(None, rid, || {
                            let mut node = labeled_node(Role::Button, format!("{}{idx}", ids.result_prefix), label.as_ref(), Some(visible));
                            if !description.as_ref().is_empty() { node.set_description(description.as_ref()); }
                            if checked { node.set_toggled(accesskit::Toggled::True); }
                            set_click_enabled(&mut node, enabled);
                            node
                        });
                        result_ids.push(rid);
                        bounds = if bounds.is_empty() { visible } else { bounds.union(visible) };
                    }
                }
                if !result_ids.is_empty() {
                    ctx.a11y(Some(ids.dialog), ids.results, || {
                        container_node(Role::Group, ids.results_author, self.results_label, ak_rect(bounds), result_ids)
                    });
                }
            }
            DialogSlot::Footer => {
                ctx.declare(Rect::new(rect.x + 12.0, rect.y, (rect.width - 24.0).max(0.0), rect.height))
                    .text(self.detail, style.body, style.row_disabled_color, TextAlign::Start).text_truncate(ctk_scene::TextTruncate::Ellipsis)
                    .max_lines(Some(1)).finish();
            }
        });
    }

    fn paint_bar<Th: DialogCatalog<Class = C> + TextInputCatalog>(
        &self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &Th, style: &DialogStyle, rect: Rect,
    ) {
        let ids = &self.ids;
        let close_rect = Rect::new(rect.max_x() - rect.height, rect.y, rect.height, rect.height);
        let unit_width = if self.unit.is_empty() { 0.0 } else { ctx.measure_text(self.unit, style.body, None).width.ceil() + self.frame.gap };
        let input_rect = Rect::new(rect.x, rect.y, (close_rect.x - self.frame.gap - unit_width - rect.x).max(80.0), rect.height);
        if !self.unit.is_empty() {
            let line = style.body.line_height;
            ctx.declare(Rect::new(input_rect.max_x() + self.frame.gap, rect.y + (rect.height - line) * 0.5, unit_width - self.frame.gap, line))
                .text(self.unit, style.body, style.row_disabled_color, TextAlign::Start).max_lines(Some(1)).finish();
        }
        TextFieldView {
            class: <Th as TextInputCatalog>::Class::default(), field: self.field, rect: input_rect,
            state: Interaction::FOCUSED, placeholder: Some(self.placeholder).filter(|text| !text.is_empty()), invalid: false,
        }.paint(ctx, theme);
        self.field.set_node(ids.input);
        self.field.place(Some(input_rect));
        ctx.hit_unconditional(input_rect, self.input_hit);
        MountedFocus::Text.register(ctx, self.owner, self.input_hit, ids.input);
        ctx.declare(close_rect)
            .radius(8.0).fill(style.close_fill).border(style.close_border)
            .icon(style.close_icon, style.close_icon_color, Some(16.0))
            .finish();
        ctx.hit_unconditional(close_rect, self.close_hit);
        if !ctx.declares_a11y() { return; }
        ctx.a11y(Some(ids.dialog), ids.input, || self.field.accessibility(ids.input_author, self.input_label, input_rect, false));
        ctx.a11y(Some(ids.input), crate::a11y::text_run_id(ids.input), || self.field.text_run(input_rect));
        ctx.a11y(Some(ids.dialog), ids.close, || labeled_button(ids.close_author, self.close_label, close_rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionSnapshot;
    use crate::mount::MountRegistry;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultButtonClass, DefaultDialogClass, DefaultTheme};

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
        let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty());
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

        let mut search_field = TextField::new(TextFieldKind::Search);
        search_field.open("zoom", 13.0, 1.0);
        let mut search_out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty());
        SearchDialog {
            class: DefaultDialogClass::Search, viewport,
            frame: DialogFrame { area: Rect::new(120.0, 48.0, 560.0, 552.0), width: 560.0, align: DialogAlign::Top, inset: 12.0, gap: 8.0 },
            row_h: 32.0, field: &search_field, unit: "px", detail: "Zooms the canvas in", empty: "No matches", dialog_title: "Search", input_label: "Query", placeholder: "Search",
            close_label: "Close", results_label: "Results", selected: 0, show_results: true, result_count: 1,
            scrim: hit(1), card: hit(2), input_hit: hit(5), close_hit: hit(6), owner: 7, transform: TransformId::ROOT,
            ids: SearchDialogIds {
                parent: NodeId(1), dialog: NodeId(30), input: NodeId(31),
                close: NodeId(33), results: NodeId(34),
                dialog_author: "dlg", input_author: "inp", close_author: "cls",
                results_author: "res", result_prefix: "row-",
            },
        }
        .paint(&mut PaintCtx::from_builder(&mut search_out), &theme, |_| SearchResult {
            label: "Zoom In", shortcut: "Ctrl+=", description: "", checked: true, enabled: true, hit: hit(9), node: NodeId(300),
        });
        let keys: Vec<u64> = search_out.hits.iter().map(|(_, h)| h.part_key).collect();
        assert_eq!(keys, [1, 2, 5, 6, 9]);
        let search = search_out.finish_owned(1, 7);
        assert_eq!(search.modal(), Some(ModalFocus { scope: FocusScopeId::modal(NodeId(30)), initial: NodeId(31) }));
    }

    #[test]
    fn dlg_open_floating_dialogs_spring_about_the_window_centre_overshoot_settle_close_clamped_and_fade_under_reduced_motion() {
        use std::cell::RefCell;
        use crate::style::motion::{ControlTransitions, exit_frame};
        const MS: u64 = 1_000_000;
        let theme = DefaultTheme::dark();
        let mount = MountRegistry::new().mount(&"dialogs");
        let viewport = [800.0, 600.0];
        let frame = DialogFrame { area: Rect::new(0.0, 0.0, viewport[0], viewport[1]), width: 320.0, align: DialogAlign::Top, inset: 24.0, gap: 0.0 };
        let layout = frame.layout([40.0, 100.0, 40.0]);
        let surface = ctk_scene::TransformIdAllocator::new().alloc();
        let sample = |transitions: &RefCell<ControlTransitions<u8>>, now: u64| {
            transitions.borrow_mut().set_current_owner(Some(7));
            let mut out: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(viewport, 1.0, true, InteractionSnapshot::empty());
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(transitions, now);
            DialogSurface {
                class: DefaultDialogClass::Modal, viewport, layout, role: Role::Dialog, author: "", label: "Preferences", description: "", parent: NodeId(1),
                dialog: NodeId(10), initial_focus: NodeId(10), modal: false, scrim: LocalHit::probe(mount, 1), card: LocalHit::probe(mount, 2), owner: 7,
                motion: DialogMotion { transform: surface, present: Presented::Floating, pull: None },
            }.paint(&mut ctx, &theme, |_, _, _, _| {});
            let opacity = out.effects.first().map_or(1.0, |(_, opacity)| *opacity);
            (opacity, out.transforms.iter().find(|t| t.id == surface).map(|t| (t.scale[0], t.translation)))
        };
        let centre = [viewport[0] * 0.5, viewport[1] * 0.5];
        let open = RefCell::new(ControlTransitions::<u8>::new());
        let (mut peak, mut last) = (0.0f32, 0.0f32);
        for step in 0..=60 {
            let (opacity, moved) = sample(&open, step * 10 * MS);
            assert!((0.0..=1.0).contains(&opacity));
            let Some((scale, translation)) = moved else { assert!(step > 10, "the sheet moves until it settles"); break };
            if step == 0 { assert_eq!((scale, opacity), (0.8, 0.0), "opens from 0.8 scale and transparent"); }
            assert!((translation[0] - centre[0] * (1.0 - scale)).abs() < 1e-3 && (translation[1] - centre[1] * (1.0 - scale)).abs() < 1e-3,
                "scales about the window centre, not the card's: {translation:?} at {scale}");
            assert!((scale - (0.8 + 0.2 * opacity.min(1.0))).abs() < 1e-3 || opacity >= 1.0, "scale and opacity share one progress");
            (peak, last) = (peak.max(scale), scale);
        }
        assert!(peak > 1.01, "the 0.62-damped spring grows past full size: {peak}");
        assert!(last > 0.99 && sample(&open, 2_000 * MS).1.is_none(), "and settles back to rest");
        let motion = theme.dialog_style(DefaultDialogClass::Modal, crate::SurfaceTone::default(), Interaction::NONE).motion.dialog(false);
        let closing: Vec<crate::SurfaceFrame> = (0..=60).map_while(|step| exit_frame(motion.to, motion.exit, step * 10 * MS)).collect();
        assert!(closing.len() > 5 && closing.iter().all(|f| f.scale >= 0.8 - 1e-4 && f.scale <= 1.0 && (0.0..=1.0).contains(&f.opacity)), "the close is clamped: no undershoot past 0.8");
        assert!(closing.windows(2).all(|pair| pair[1].scale <= pair[0].scale + 1e-4), "and shrinks monotonically");
        let reduced = RefCell::new(ControlTransitions::<u8>::new());
        reduced.borrow_mut().set_reduced_motion(true);
        let fading: Vec<(f32, bool)> = (0..=60).map(|step| sample(&reduced, step * 10 * MS)).map(|(opacity, moved)| (opacity, moved.is_some())).collect();
        assert!(fading.iter().all(|(_, moved)| !moved), "reduced motion never scales or moves the sheet");
        assert!(fading.iter().any(|(opacity, _)| *opacity > 0.05 && *opacity < 0.95), "but still fades it in");
        assert!(fading.windows(2).all(|pair| pair[1].0 >= pair[0].0 - 1e-4), "on a critically damped spring that never overshoots");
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
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, InteractionSnapshot::empty());
            let mut ctx = PaintCtx::from_builder(&mut out).with_transitions(transitions, now);
            let stack = PageStack { stack: 1, page: DialogPage { key, direction, transform: TransformId::ROOT }, swipe: PageSwipe::Rest, look: transition.with_cover(cover), pool: &pool, key: |k| k };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(Rect::new(10.0 * key as f32, 10.0, 50.0, 20.0)).fill(dim).finish());
            let offset = |role: &str| out.transforms.iter().find(|t| t.id == pool.id_for(crate::hash_key((1u64, role)))).map(|t| t.translation);
            (offset("layer"), offset("below"), offset("leaving"))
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

        let mut search = SearchDialogState::default();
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
        assert_eq!(action(search.handle_ime(&ImeEvent { preedit: Some("x".into()), ..Default::default() })), Some(SearchKeyAction::Editing));
        assert!(search.field().is_composing());
        assert_eq!(search.sync(false, None, "", 13.0), Some(false));
        assert!(!search.field().is_open());
        assert_eq!(search.sync(false, None, "", 13.0), None);
    }

    #[test]
    fn page_stack_swipe_back_and_retired_bottom_sheet_continue_monotonically_from_the_release_frame() {
        use std::cell::RefCell;
        use ctk_scene::Color;
        use crate::{
            BuildInputs, Component, Components, DefaultDialogClass, DefaultTheme, PaintCtx, PointerEvent,
            PointerPhase, PointerSource, SceneAssembly, SwipeSpec, SwipeStep, SwipeTrack,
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
            let mut builder = crate::SubtreeBuilder::<(), u8>::new([400.0, 600.0], 1.0, false, crate::InteractionSnapshot::empty());
            let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, now_ns);
            let stack = PageStack {
                stack: 7, page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                swipe, look, pool: &pool, key: |k| k,
            };
            stack.paint(&mut ctx, &motion, pane, |ctx, _| ctx.declare(pane).fill(Color::WHITE).finish());
            transitions.borrow_mut().set_current_owner(None);
            let offset = |role: &str| builder.transforms.iter().find(|t| t.id == pool.id_for(crate::hash_key((7u64, role)))).map(|t| t.translation);
            (offset("layer"), offset("leaving"))
        };

        let _ = build_stack(1, std::cmp::Ordering::Equal, PageSwipe::Rest, 0);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 1_000_000_000);
        let _ = build_stack(2, std::cmp::Ordering::Greater, PageSwipe::Rest, 2_000_000_000);

        let spec = SwipeSpec::new(400.0, motion.navigation);
        let mut track = SwipeTrack::default();
        let t0 = 3_000_000_000u64;
        track.press_at(40.0, t0, t0);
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
        assert_eq!(track.pointer(&spec, &up, x, false), SwipeStep::Released(true));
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
        let mut comps = Components::<SheetComp>::new();
        comps.sync_order(&[1], |_| SheetComp { pool: StableTransformPool::new() });
        let mut damage = crate::tree::PodDamageTracker::new();
        let mut comp_motion = crate::CompositorMotionState::new();
        let pull_pool = StableTransformPool::<u8>::new();
        let pull_tx = pull_pool.id_for(2);
        let mut build_sheet = |open: bool, pull: Option<DialogPull>, now_ns: u64| {
            let mut assembly = SceneAssembly::<u8, u8>::new(ctk_scene::TransformTree::new(), [400.0, 600.0], 1.0, 0.0);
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

        let sheet_spec = SwipeSpec::new(400.0, motion.bottom_sheet).overshooting();
        let mut sheet_track = SwipeTrack::default();
        sheet_track.press_at(300.0, t0, t0);
        let mut sy = 300.0;
        let mut last_card_y = rest_y;
        for step in 1..=5u64 {
            sy += 38.0;
            let now = t0 + step * FRAME;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Move, [200.0, sy], [400.0, 600.0], now).with_device_ns(now);
            assert_eq!(sheet_track.pointer(&sheet_spec, &mv, sy, false), SwipeStep::Moved);
            let offset = sheet_track.sample(now);
            let built = build_sheet(true, Some(DialogPull { transform: pull_tx, offset, dismiss: None }), now);
            last_card_y = sheet_y(&built).expect("held sheet");
        }
        let sup_ns = t0 + 6 * FRAME;
        let sup = PointerEvent::from_source(PointerSource::Touch { id: 2 }, PointerPhase::Up, [200.0, sy], [400.0, 600.0], sup_ns).with_device_ns(sup_ns);
        assert_eq!(sheet_track.pointer(&sheet_spec, &sup, sy, false), SwipeStep::Released(true));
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
                let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([500.0, 400.0], 1.0, false, InteractionSnapshot::empty());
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
            let layer_tx = pool.id_for(crate::hash_key((3u64, "layer")));
            let below_tx = pool.id_for(crate::hash_key((3u64, "below")));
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
            let leaving_tx = pool.id_for(crate::hash_key((3u64, "leaving")));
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
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([500.0, 400.0], 1.0, false, InteractionSnapshot::empty());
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
        let below_tx = pool.id_for(crate::hash_key((9u64, "below")));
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

        let mut comps = Components::new();
        comps.push(PageHost { pool: StableTransformPool::default() });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();
        let mut frame = |comps: &mut Components<PageHost>, page: u64, now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [320.0, 240.0], 1.0, 0.0);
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
}
