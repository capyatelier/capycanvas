use std::cell::{Cell, RefCell};
use std::hash::Hash;

use accesskit::Role;
use ctk::a11y::{labeled_node, set_click_enabled};
use ctk::paint::MountedFocus;
use ctk::{
    AnimProp, BoxShadow, Button, CursorRole, Grid, GridDrag, GridEvent, GridHit, GridStep, IconButton,
    Interaction, LocalHit, PaintCtx, Pickup, PointerEvent, ScrollView, Transition,
    TypeStyle, Update, hash_key,
};
use ctk_scene::{Color, IconId, Radii, Rect, ShapeKind, TextAlign, TextTruncate, TextWrap};
use layer_ui::{QuickMenuOpener, QuickMenuTabPreview, squircle_radius};

use super::controls::{
    CenteredIconLabel, ColorPair, ControlGlyph, paint_centered_icon_label, paint_check_circle,
};
use super::form::{
    FormBinding, FormEvent, FormPart, FormTarget, bind_control, bind_tipped_control,
    paint_bound_reorder_grip, paint_visible,
};
use super::panel_drawings::{QuickMenuVisuals, paint_listen_devices, paint_opener_picture};
use super::quick_menu_picture::paint_quick_menu_tab_preview;
use crate::theme::{CapyButton, CapyTheme};

const CARD_RADIUS: f32 = squircle_radius(14.0);
const LISTEN_RADIUS: f32 = squircle_radius(18.0);
const NARROW_WIDTH: f32 = 440.0;
const CARD_TITLE: TypeStyle = TypeStyle { size: 14.0, line_height: 18.0, weight: 600.0 };
const KEY_TITLE_COMPACT: TypeStyle = TypeStyle { size: 11.0, line_height: 14.0, weight: 500.0 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardGridKind { Pictures, Tabs, Keys, Taps, Single }

#[derive(Clone, Copy)]
pub enum CardPicture<'a> {
    None,
    Plus,
    TabPreview(&'a QuickMenuTabPreview),
    Opener { opener: &'a QuickMenuOpener, key_parts: &'a [String] },
    ListenDevices { pen_buttons: bool },
}

pub struct FormCard<'a> {
    pub id: u64,
    pub picture: CardPicture<'a>,
    pub icon: Option<&'static str>,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub tip: &'a str,
    pub button: Option<(&'a str, bool)>,
    pub actions: Option<[(&'a str, bool); 2]>,
    pub grip: bool,
    pub remove: Option<&'a str>,
    pub checked: bool,
    pub enabled: bool,
    pub destructive: bool,
    pub pulse: Option<u64>,
}

pub struct FormCardGrid<'a, I> {
    pub kind: CardGridKind,
    pub cards: Vec<FormCard<'a>>,
    pub trailing: Option<FormCard<'a>>,
    pub visuals: QuickMenuVisuals<'a>,
    pub drag: Option<&'a CardDragHost<I>>,
}

#[derive(Clone, Debug)]
struct CardGridLayout {
    keys: Vec<u64>,
    grid: Option<Grid>,
    bounds: Rect,
    viewport: Rect,
    has_trailing: bool,
    painted: Vec<(u64, Rect)>,
}

impl CardGridLayout {
    fn locate(&self, pos: [f32; 2], scroll_y: f32, arr: &ctk::Arrangement<u64>) -> GridHit<u64, ()> {
        let Some(grid) = self.grid else { return GridHit::Outside; };
        ctk::locate_grid(&grid, self.bounds, self.viewport, self.keys.len(), self.has_trailing, pos, scroll_y, arr)
    }

    fn painted_rect(&self, key: u64) -> Option<Rect> {
        self.painted.iter().find_map(|&(k, r)| (k == key).then_some(r))
    }
}

pub struct CardDragHost<I> {
    item: Option<I>,
    drag: GridDrag<u64>,
    release_capture: bool,
    layout: RefCell<Option<(I, CardGridLayout)>>,
}

impl<I> Default for CardDragHost<I> {
    fn default() -> Self {
        Self { item: None, drag: GridDrag::new(), release_capture: false, layout: RefCell::new(None) }
    }
}

impl<I: Copy + Eq> CardDragHost<I> {
    pub(super) fn is_held(&self) -> bool { self.drag.ghost().is_some() }

    pub(super) fn clear(&mut self) {
        self.item = None;
        self.drag = GridDrag::new();
        self.release_capture = false;
        *self.layout.borrow_mut() = None;
    }

    pub(super) fn cancel(&mut self, now_ns: u64) -> bool { self.drag.cancel(now_ns) }

    pub(super) fn sync(&mut self, ack: u64, now_ns: u64, keys: impl FnOnce(I) -> Option<Vec<u64>>) -> bool {
        let Some(item) = self.item else { return false };
        match keys(item) {
            Some(live) if live.len() <= 1 => {
                if self.drag.cancel(now_ns) {
                    self.release_capture = true;
                    true
                } else {
                    self.drag.sync(&live, ack, Some(now_ns))
                }
            }
            Some(live) => self.drag.sync(&live, ack, Some(now_ns)),
            None => {
                let release = self.drag.ghost().is_some();
                self.clear();
                self.release_capture = release;
                true
            }
        }
    }

    pub(super) fn input(
        &mut self,
        hit: Option<(FormPart<I>, Rect)>,
        event: &PointerEvent,
        scroll: &mut ScrollView,
        ack: u64,
        seq: impl FnOnce() -> u64,
    ) -> Option<Update<FormEvent<I>>> {
        if self.release_capture {
            self.release_capture = false;
            let release = ctk::press_hold_update(event, Update::ignored, Update::consumed);
            if release.consumed {
                return Some(release.with_release().with_rebuild());
            }
        }
        let stored = self.layout.borrow().clone();
        let (item, layout, grid_event) = if event.belongs_to(self.drag.press_id()) {
            let item = self.item?;
            let layout = stored.filter(|(i, _)| *i == item).map(|(_, l)| l);
            (item, layout, GridEvent::Pointer(event))
        } else if event.yields_to(self.drag.press_id()) {
            return None;
        } else {
            let (item, layout) = stored?;
            let (part, _) = hit.filter(|(p, _)| p.item == item)?;
            if layout.keys.len() <= 1 { return None; }
            let key = match part.target {
                FormTarget::CardGrip(id) if Pickup::Immediate.lifts(event) => id,
                FormTarget::Card(id) if (if ctk::allows_drag_scroll(event.source) { Pickup::Hold } else { Pickup::Immediate }).lifts(event) => id,
                _ => return None,
            };
            if !layout.keys.contains(&key) { return None; }
            let grab = layout.painted_rect(key)?.translate(0.0, -scroll.presented_offset_y());
            if self.item != Some(item) { (self.item, self.drag) = (Some(item), GridDrag::new()); }
            (item, Some(layout), GridEvent::Lift { key, moving: vec![key], grab, event })
        };
        let keys = layout.as_ref().map_or(&[][..], |l| l.keys.as_slice());
        let scroll_arg = scroll.binding().map(|b| (scroll, b));
        let step = self.drag.step(grid_event, keys, ack, scroll_arg, |p, sy, arr| {
            layout.as_ref().map_or(GridHit::Outside, |l| l.locate(p, sy, arr))
        });
        let mut dropped = None;
        let mut out = step.flat_map(|s| match s {
            GridStep::Drop { order, .. } => {
                dropped = Some(order);
                Update::consumed().with_rebuild()
            }
            GridStep::Moved | GridStep::Open | GridStep::Cancelled | GridStep::Transfer { .. } => Update::consumed().with_rebuild(),
        });
        if let Some(order) = dropped {
            self.drag.wait_for(order.clone(), seq());
            out.push_intent(FormEvent::ReorderCards { item, order });
        }
        Some(out)
    }

    fn drag_for(&self, id: I) -> Option<&GridDrag<u64>> {
        (self.item == Some(id)).then_some(&self.drag)
    }
}

pub(super) fn paint_highlight_tint<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, seen: Option<&Cell<u64>>, token: Option<u64>, rect: Rect, radii: Radii,
) {
    let Some(token) = token else { return };
    let (key, trans) = (
        hash_key(("card-highlight", token)),
        Some(Transition::new(AnimProp::Opacity, theme.metrics.motion.ease_out, theme.metrics.motion.emphasized.saturating_mul(7))),
    );
    let fresh = seen.is_some_and(|last| token > last.get() && { last.set(token); true });
    let alpha = if fresh { ctx.restart_value(key, 1.0, 0.0, trans) } else { ctx.transition_value(key, 0.0, trans) };
    if alpha > 0.004 {
        ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).fill(theme.palette.accent.with_alpha(alpha * 0.16)).finish();
    }
}

struct CardText { title: TypeStyle, detail: TypeStyle, pad_x: f32, title_h: f32, gap: f32, detail_h: f32, top: f32 }

impl CardText {
    const MARGIN: f32 = 14.0;
    const MIN_PICTURE: f32 = 30.0;

    fn new<T, O>(ctx: &PaintCtx<'_, T, O>, kind: CardGridKind, card: &FormCard<'_>, width: f32) -> Self {
        let (keys, compact) = (kind == CardGridKind::Keys, width < 120.0);
        let (has_t, has_s) = (!card.title.is_empty(), !card.subtitle.is_empty());
        let (title, detail) = match (keys, compact) {
            (true, true) => (KEY_TITLE_COMPACT, TypeStyle { size: 10.0, line_height: 12.0, weight: 400.0 }),
            (true, false) => (TypeStyle { size: 13.0, line_height: 16.0, weight: 500.0 }, TypeStyle { size: 11.0, line_height: 13.0, weight: 400.0 }),
            (false, true) => (TypeStyle { size: 12.0, line_height: 15.0, weight: 400.0 }, TypeStyle { size: 12.0, line_height: 15.0, weight: 400.0 }),
            (false, false) => (TypeStyle { size: 14.0, line_height: 18.0, weight: 400.0 }, TypeStyle { size: 12.0, line_height: 15.0, weight: 400.0 }),
        };
        let pad_x = if keys && compact { 2.0 } else { 6.0 };
        let height = |text: &str, style: TypeStyle| {
            if text.is_empty() { 0.0 } else { ctx.measure_text(text, style, Some((width - pad_x * 2.0).max(8.0))).height.max(style.line_height) }
        };
        Self {
            title,
            detail,
            pad_x,
            title_h: height(card.title, title),
            gap: if !has_t || !has_s { 0.0 } else if keys { 2.0 } else { 4.0 },
            detail_h: height(card.subtitle, detail),
            top: if keys && card.remove.is_some() { 6.0 } else { 0.0 },
        }
    }

    fn height(&self) -> f32 { self.title_h + self.gap + self.detail_h }

    fn card_height(&self, kind: CardGridKind, row_h: f32) -> f32 {
        let detail = if kind == CardGridKind::Keys { self.gap + self.detail_h } else { 0.0 };
        (row_h + detail).max(self.top + Self::MIN_PICTURE + Self::MARGIN + self.height())
    }
}

pub(super) fn card_grid_layout<T, O, I>(ctx: &PaintCtx<'_, T, O>, grid: &FormCardGrid<'_, I>, area: Rect, rtl: bool) -> (Vec<Rect>, Option<Rect>, f32, Option<Grid>) {
    let narrow = area.width < NARROW_WIDTH;
    let (cols, gap, row_h) = match grid.kind {
        CardGridKind::Pictures => (if narrow { 2 } else { 3 }, if narrow { 12.0 } else { 14.0 }, 148.0),
        CardGridKind::Tabs => (if narrow { 2 } else { 3 }, if narrow { 12.0 } else { 14.0 }, if narrow { 204.0 } else { 194.0 }),
        CardGridKind::Keys => (4, if narrow { 8.0 } else { 12.0 }, if narrow { 100.0 } else { 92.0 }),
        CardGridKind::Taps => (grid.cards.len().clamp(1, 3), if narrow { 8.0 } else { 12.0 }, 122.0),
        CardGridKind::Single => (1, 0.0, if grid.cards.first().is_some_and(|c| c.destructive && matches!(c.picture, CardPicture::None)) { 44.0 } else if narrow { 200.0 } else { 230.0 }),
    };
    let total = grid.cards.len() + usize::from(grid.trailing.is_some());
    if total == 0 { return (Vec::new(), None, 0.0, None); }
    let of_height = |row_h: f32| Grid::responsive_clamped(area.width, 1.0, cols, cols, gap, row_h).gap(gap, gap).rtl(rtl);
    let mut layout = of_height(row_h);
    if matches!(grid.kind, CardGridKind::Keys | CardGridKind::Taps) {
        let width = layout.cell(area.width, 0).width;
        layout = of_height(grid.cards.iter().map(|card| CardText::new(ctx, grid.kind, card, width).card_height(grid.kind, row_h)).fold(row_h, f32::max));
    }
    let slots = (0..grid.cards.len()).map(|i| layout.cell(area.width, i).translate(area.x, area.y)).collect();
    let trailing = grid.trailing.as_ref().map(|_| layout.cell(area.width, grid.cards.len()).translate(area.x, area.y));
    (slots, trailing, layout.height(total), Some(layout))
}

pub(super) fn card_grid_height<T, O, I>(ctx: &PaintCtx<'_, T, O>, grid: &FormCardGrid<'_, I>, width: f32) -> f32 {
    card_grid_layout(ctx, grid, Rect::new(0.0, 0.0, width, 0.0), false).2
}

fn paint_centered_label<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, icon: Option<&'static str>, ic: f32, title: &str, ink: Color, stacked: bool,
) {
    if stacked {
        let top = rect.y + (rect.height - (ic + 8.0 + CARD_TITLE.line_height)) * 0.5;
        if let Some(icon) = icon {
            ctx.declare(Rect::new(rect.x + (rect.width - ic) * 0.5, top, ic, ic)).icon_id(IconId::from_static(icon), ink, Some(ic)).finish();
        }
        let width = (rect.width - 12.0).max(4.0);
        let style = if ctx.measure_text(title, CARD_TITLE, None).width <= width { CARD_TITLE } else { KEY_TITLE_COMPACT };
        ctx.declare(Rect::new(rect.x + 6.0, top + ic + 8.0, width, CARD_TITLE.line_height)).text(title, style, ink, TextAlign::Center).max_lines(Some(1)).finish();
    } else {
        let _ = paint_centered_icon_label(ctx, rect, CenteredIconLabel {
            icon,
            icon_size: ic,
            gap: 8.0,
            label: title,
            style: CARD_TITLE,
            ink,
            pad_x: 6.0,
            trailing_w: 0.0,
            align_pixels: false,
        });
    }
}

fn paint_icon_title<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, card: &FormCard<'_>, visuals: QuickMenuVisuals<'_>, ink: Color, rtl: bool,
) {
    let (ic, gap, line) = (theme.metrics.icon.md, 8.0, CARD_TITLE.line_height);
    let (ix, tx, tw) = if card.icon.is_some() {
        let tw = (row.width - ic - gap).max(8.0);
        if rtl { (row.max_x() - ic, row.x, tw) } else { (row.x, row.x + ic + gap, tw) }
    } else {
        (row.x, row.x, row.width)
    };
    let th = ctx.measure_text(card.title, CARD_TITLE, Some(tw)).height.clamp(line, line * 2.0);
    let ty = row.y + (row.height + line) * 0.5 - th;
    if let Some(icon) = card.icon {
        let ir = Rect::new(ix, ty + (th - ic) * 0.5, ic, ic);
        let glyph = ControlGlyph::for_icon(icon, ColorPair::new(visuals.colors, visuals.headroom, visuals.rendition));
        glyph.paint_at(ctx, theme, ir, ink, Interaction::default());
    }
    ctx.declare(Rect::new(tx, ty, tw, th))
        .text(card.title, CARD_TITLE, ink, TextAlign::Start).text_wrap(TextWrap::WordChar).text_truncate(TextTruncate::Ellipsis).max_lines(Some(2)).finish();
}

#[allow(clippy::too_many_arguments)]
fn paint_one_card<O: Copy + Eq + Hash, I: Copy + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>,
    id: I, kind: CardGridKind, card: &FormCard<'_>, rect: Rect, target: FormTarget, index: Option<usize>,
    visuals: QuickMenuVisuals<'_>, elevated: bool, interactive: bool,
) {
    let (c, m, pt, rtl) = (&theme.palette, &theme.metrics, theme.with_opaque_panels(), false);
    let narrow = rect.width < NARROW_WIDTH;
    let radius = if kind == CardGridKind::Single && !card.destructive { LISTEN_RADIUS } else { CARD_RADIUS };
    let radii = Radii::uniform(radius);
    let a11y_label = if card.title.is_empty() { card.tip } else { card.title };
    let clickable = interactive && card.enabled && card.actions.is_none() && !matches!(card.picture, CardPicture::ListenDevices { .. })
        && !(kind == CardGridKind::Tabs && index.is_some());
    let state = if clickable {
        bind_tipped_control(ctx, binding, FormPart { item: id, target }, rect, true, MountedFocus::Button, card.tip, |r| {
            let mut n = labeled_node(Role::Button, "", a11y_label, Some(r));
            if !card.subtitle.is_empty() { n.set_description(card.subtitle); }
            set_click_enabled(&mut n, true);
            n
        })
    } else if interactive && kind == CardGridKind::Tabs && let Some(i) = index {
        let card_target = if card.grip { FormTarget::Card(card.id) } else { FormTarget::Option(i) };
        let (hit, node) = (binding.bind)(FormPart { item: id, target: card_target }, "");
        if card.grip { ctx.hit_cursor(rect, CursorRole::Handle { lifted: elevated }.icon(), hit); }
        if ctx.declares_a11y() {
            ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, rect, binding.clip, || labeled_node(Role::Group, "", a11y_label, Some(rect)));
        }
        Interaction::default()
    } else if interactive && (card.actions.is_some() || matches!(card.picture, CardPicture::ListenDevices { .. })) {
        if ctx.declares_a11y() {
            let (_, node) = (binding.bind)(FormPart { item: id, target: FormTarget::Label }, "");
            let text = if card.actions.is_some() { card.subtitle } else { card.title };
            let detail = if card.actions.is_some() { a11y_label } else { "" };
            ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, rect, binding.clip, || {
                let mut n = labeled_node(Role::Label, "", text, Some(rect));
                if !detail.is_empty() { n.set_description(detail); }
                n
            });
        }
        Interaction::default()
    } else if interactive && !card.enabled {
        let (_, node) = (binding.bind)(FormPart { item: id, target }, card.tip);
        if ctx.declares_a11y() {
            ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, rect, binding.clip, || {
                let mut n = labeled_node(Role::Button, "", a11y_label, Some(rect));
                if !card.subtitle.is_empty() { n.set_description(card.subtitle); }
                set_click_enabled(&mut n, false);
                n
            });
        }
        Interaction::DISABLED
    } else { Interaction::default() };

    let (alpha, y, blur) = if elevated { (0.33, 6.0, 18.0) } else { (0.2, 2.0, 7.0) };
    ctx.box_shadows(rect, radii, &[BoxShadow { color: c.shadow.with_alpha(alpha), offset: [0.0, y], blur, spread: 0.0 }]);
    let fill = if state.contains(Interaction::DISABLED) { pt.palette.panel_opaque } else { theme.state_tint(pt.palette.panel_opaque, state, 0.06, 0.12) };
    ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).fill(fill).focus_ring(theme.focus_ring(state)).finish();
    paint_highlight_tint(ctx, theme, visuals.highlights, card.pulse, rect, radii);
    let ink = if card.destructive { c.destructive } else { c.text };

    let paint_body = |ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &mut FormBinding<'_, O, I>| {
        if card.destructive && matches!(card.picture, CardPicture::None) {
            paint_centered_label(ctx, rect, card.icon, m.icon.md, card.title, ink, false);
            return;
        }
        if matches!(card.picture, CardPicture::Plus) {
            paint_centered_label(ctx, rect, Some("layer-plus-symbolic"), 20.0, card.title, ink, rect.height > 72.0);
            return;
        }
        match kind {
            CardGridKind::Single => {
                let pad = if narrow { 14.0 } else { 20.0 };
                let inner = Rect::new(rect.x + pad, rect.y + pad, (rect.width - pad * 2.0).max(20.0), (rect.height - pad * 2.0).max(20.0));
                if let Some([cancel, replace]) = card.actions {
                    let (pic_h, has_t, sub_ts, bh) = (52.0, !card.title.is_empty(), TypeStyle { size: 15.0, line_height: 20.0, weight: 400.0 }, 30.0);
                    let sub_h = ctx.measure_text(card.subtitle, sub_ts, Some(inner.width)).height.clamp(20.0, 40.0);
                    let total_h = pic_h + 14.0 + if has_t { 26.0 } else { 0.0 } + sub_h + 20.0 + bh;
                    let mut y = inner.y + ((inner.height - total_h) * 0.5).max(0.0);
                    if let CardPicture::Opener { opener, key_parts } = card.picture {
                        paint_opener_picture(ctx, theme, Rect::new(inner.x, y, inner.width, pic_h), opener, key_parts);
                    }
                    y += pic_h + 14.0;
                    if has_t {
                        ctx.declare(Rect::new(inner.x, y, inner.width, 20.0))
                            .text(card.title, TypeStyle { size: 15.0, line_height: 20.0, weight: 700.0 }, ink, TextAlign::Center).max_lines(Some(1)).finish();
                        y += 26.0;
                    }
                    ctx.declare(Rect::new(inner.x, y, inner.width, sub_h)).text(card.subtitle, sub_ts, c.secondary_text, TextAlign::Center)
                        .text_wrap(TextWrap::WordChar).max_lines(Some(2)).finish();
                    y += sub_h + 20.0;
                    let bw = 112.0_f32.min((inner.width - 10.0) * 0.5);
                    let bx = inner.x + (inner.width - (bw * 2.0 + 10.0)) * 0.5;
                    for (bi, (label, en)) in [cancel, replace].into_iter().enumerate() {
                        let br = Rect::new(bx + bi as f32 * (bw + 10.0), y, bw, bh);
                        let bst = if interactive { bind_control(ctx, binding, FormPart { item: id, target: FormTarget::Action(bi) }, br, en, MountedFocus::Button, |r| labeled_node(Role::Button, "", label, Some(r))) } else { Interaction::default() };
                        let class = if bi == 0 { CapyButton::CardAction } else { CapyButton::Accent };
                        Button::new(class, br).label(label).state(bst).paint(ctx, theme);
                    }
                } else {
                    let (ts, tw, pic_h, gap) = (TypeStyle { size: 18.0, line_height: 24.0, weight: 700.0 }, inner.width, 70.0, 30.0);
                    let th = ctx.measure_text(card.title, ts, Some(tw)).height.clamp(24.0, 72.0);
                    let top = inner.y + ((inner.height - (pic_h + gap + th)) * 0.5).max(0.0);
                    let pen_buttons = matches!(card.picture, CardPicture::ListenDevices { pen_buttons: true });
                    paint_listen_devices(ctx, theme, Rect::new(inner.x, top, inner.width, pic_h), pen_buttons);
                    ctx.declare(Rect::new(inner.x + (inner.width - tw) * 0.5, top + pic_h + gap, tw, th))
                        .text(card.title, ts, ink, TextAlign::Center).text_wrap(TextWrap::WordChar).max_lines(Some(3)).finish();
                }
            }
            CardGridKind::Pictures | CardGridKind::Tabs => {
                let (bh, btn_area, side) = if card.button.is_some() { (30.0, 38.0, 24.0) } else { (30.0, 0.0, 8.0) };
                if let CardPicture::TabPreview(preview) = card.picture {
                    let area = Rect::new(rect.x + side, rect.y + 8.0, (rect.width - side * 2.0).max(8.0), (rect.height - 44.0 - btn_area).max(8.0));
                    let max_scale = if matches!(preview, QuickMenuTabPreview::Toolbar { .. }) { 0.56 } else { 1.0 };
                    paint_quick_menu_tab_preview(ctx, theme, area, preview, visuals, max_scale);
                }
                paint_icon_title(ctx, theme, Rect::new(rect.x + 12.0, rect.max_y() - btn_area - 36.0, (rect.width - 24.0).max(8.0), 36.0), card, visuals, ink, rtl);
                if let Some((label, en)) = card.button {
                    let br = Rect::new(rect.x + 8.0, rect.max_y() - 8.0 - bh, (rect.width - 16.0).max(16.0), bh);
                    let bst = if interactive && let Some(i) = index {
                        bind_control(ctx, binding, FormPart { item: id, target: FormTarget::Action(i) }, br, en, MountedFocus::Button, |r| labeled_node(Role::Button, "", label, Some(r)))
                    } else { Interaction::default().with(Interaction::DISABLED, !en) };
                    Button::new(CapyButton::CardAction, br).label(label).state(bst).paint(ctx, theme);
                }
                if card.grip && index.is_some() {
                    let gsz = if narrow { 32.0 } else { 26.0 };
                    let gr = Rect::new(if rtl { rect.max_x() - 4.0 - gsz } else { rect.x + 4.0 }, rect.y + 4.0, gsz, gsz);
                    paint_bound_reorder_grip(ctx, theme, binding, FormPart { item: id, target: FormTarget::CardGrip(card.id) }, gr, card.title, elevated, interactive);
                }
            }
            CardGridKind::Keys | CardGridKind::Taps => {
                let text = CardText::new(ctx, kind, card, rect.width);
                let pic_pad_x = if kind == CardGridKind::Taps { 6.0 } else if rect.width < 120.0 { 8.0 } else { 14.0 };
                let (text_h, text_w) = (text.height(), (rect.width - text.pad_x * 2.0).max(8.0));
                let pic_h = (rect.height - text.top - text_h - CardText::MARGIN).clamp(CardText::MIN_PICTURE, 50.0);
                let mut y = rect.y + text.top + (rect.height - text.top - (pic_h + if text_h > 0.0 { 4.0 + text_h } else { 0.0 })) * 0.5;
                if let CardPicture::Opener { opener, key_parts } = card.picture {
                    paint_opener_picture(ctx, theme, Rect::new(rect.x + pic_pad_x, y, (rect.width - pic_pad_x * 2.0).max(8.0), pic_h), opener, key_parts);
                }
                y += pic_h + 4.0;
                for (words, style, ink, height) in [(card.title, text.title, ink, text.title_h), (card.subtitle, text.detail, c.secondary_text, text.detail_h)] {
                    if !words.is_empty() {
                        ctx.declare(Rect::new(rect.x + text.pad_x, y, text_w, height)).text(words, style, ink, TextAlign::Center).text_wrap(TextWrap::WordChar).finish();
                        y += height + text.gap;
                    }
                }
            }
        }
    };

    paint_body(ctx, binding);
    if !card.enabled {
        ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).fill(fill.with_alpha(1.0 - m.form.disabled_opacity)).finish();
    }

    if card.checked {
        let cr = Rect::new(if rtl { rect.x + 6.0 } else { rect.max_x() - 26.0 }, rect.y + 6.0, 20.0, 20.0);
        paint_check_circle(ctx, cr, c.accent, ctk::Border::NONE, Some((c.accent_fg, 11.0)));
    }
    if let Some(rm) = card.remove && let Some(i) = index {
        let (rsz, inset, isz) = if kind == CardGridKind::Keys { (20.0, 3.0, 8.5) } else if narrow { (28.0, 4.0, 10.0) } else { (26.0, 4.0, 10.0) };
        let rr = Rect::new(if rtl { rect.x + inset } else { rect.max_x() - inset - rsz }, rect.y + inset, rsz, rsz);
        let rst = if interactive {
            bind_tipped_control(ctx, binding, FormPart { item: id, target: FormTarget::Toggle(i) }, rr, true, MountedFocus::Button, rm, |r| labeled_node(Role::Button, "", rm, Some(r)))
        } else { Interaction::default() };
        IconButton {
            class: CapyButton::Ghost,
            rect: rr,
            icon: "layer-close-symbolic",
            preferred_size: isz,
            inset: 4.0,
            min_size: 8.0,
            state: rst,
        }.paint(ctx, theme);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_card_grid<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>,
    id: I, grid: &FormCardGrid<'_, I>, area: Rect, visible: Rect,
) {
    let (slots, trailing, _, grid_spec) = card_grid_layout(ctx, grid, area, false);
    let keys: Vec<u64> = grid.cards.iter().map(|c| c.id).collect();
    let drag = grid.drag.and_then(|host| host.drag_for(id));
    let (scroll_y, shift) = (ctx.scroll_y(), theme.metrics.motion.list().shift);
    let order = drag.map(|d| d.order(&keys));
    let landing = drag.and_then(|d| d.landing(ctx.now_ns()));
    let mut painted = Vec::with_capacity(keys.len());
    let mut draw_order = Vec::with_capacity(keys.len());
    let mut deferred = None;
    for (slot, &slot_rect) in slots.iter().enumerate() {
        let model_idx = order.as_deref().and_then(|o| o.get(slot)).and_then(|k| keys.iter().position(|x| x == k)).unwrap_or(slot);
        let card = &grid.cards[model_idx];
        let rect = match drag {
            Some(d) => d.cell(ctx, ("card-grid", id), card.id, slot_rect, scroll_y, shift),
            None if grid.drag.is_some() => ctk::slide_rect(ctx, (("card-grid", id), card.id), slot_rect, None),
            None => slot_rect,
        };
        painted.push((card.id, rect));
        if drag.is_some_and(|d| d.is_lifted(card.id)) { continue; }
        if landing == Some(card.id) { deferred = Some((model_idx, rect)); } else { draw_order.push((model_idx, rect)); }
    }
    for (model_idx, rect) in draw_order {
        paint_visible(ctx, binding, rect, visible, |ctx, binding| {
            paint_one_card(ctx, theme, binding, id, grid.kind, &grid.cards[model_idx], rect, FormTarget::Option(model_idx), Some(model_idx), grid.visuals, false, true);
        });
    }
    if let (Some(card), Some(rect)) = (grid.trailing.as_ref(), trailing) {
        paint_visible(ctx, binding, rect, visible, |ctx, binding| {
            paint_one_card(ctx, theme, binding, id, grid.kind, card, rect, FormTarget::Activate, None, grid.visuals, false, true);
        });
    }
    if let Some((model_idx, rect)) = deferred {
        paint_visible(ctx, binding, rect, visible, |ctx, binding| {
            paint_one_card(ctx, theme, binding, id, grid.kind, &grid.cards[model_idx], rect, FormTarget::Option(model_idx), Some(model_idx), grid.visuals, false, true);
        });
    }
    if let Some(host) = grid.drag {
        *host.layout.borrow_mut() = Some((id, CardGridLayout {
            keys: keys.clone(),
            grid: grid_spec,
            bounds: area,
            viewport: binding.clip,
            has_trailing: grid.trailing.is_some(),
            painted,
        }));
    }
    if let Some(d) = drag
        && let Some((lifted_key, ghost)) = d.ghost()
        && let Some(model_idx) = keys.iter().position(|&k| k == lifted_key)
    {
        paint_one_card(ctx, theme, binding, id, grid.kind, &grid.cards[model_idx], ghost.translate(0.0, scroll_y), FormTarget::Option(model_idx), Some(model_idx), grid.visuals, true, false);
    }
}
