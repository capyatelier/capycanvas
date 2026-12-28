use ctk::{Button, ButtonCatalog, Interaction, PaintCtx, SurfaceTone, TypeStyle};
use ctk_scene::{Radii, Rect, TextAlign};

use crate::components::controls::{ControlGlyph, TextRole, TileButton, TileSurface, paint_text, paint_text_styled};
use crate::{CapyButton, CapyMenu, CapyTheme};

const CLOSE_ICON: &str = "window-close-symbolic";

const PHONE_DOCK_MAX_WIDTH: f32 = 520.0;
const PHONE_DOCK_MAX_HEIGHT: f32 = 380.0;
const DAMAGE_EXPAND: f32 = 12.0;
const BASE_HIGHLIGHT_MIN_W: f32 = 8.0;
const BASE_HIGHLIGHT_ALPHA: f32 = 0.35;
const MIN_BTN_W_PHONE: f32 = 44.0;
const MIN_BTN_W_DESKTOP: f32 = 52.0;
const MIN_BTN_H_TOUCH: f32 = 36.0;
const MIN_BTN_H_DESKTOP: f32 = 28.0;
const MIN_INPUT_H: f32 = 32.0;
const MIN_BASE_H: f32 = 20.0;
const MIN_CARD_W: f32 = 220.0;
const MIN_DESKTOP_CONTENT_W: f32 = 280.0;
const MIN_ERR_LINE_H: f32 = 16.0;
const VERTICAL_GAP: f32 = 10.0;
const HORIZONTAL_GAP: f32 = 8.0;
const MIN_CLOSE_H: f32 = 28.0;
const MIN_BASE_W: f32 = 40.0;
const MIN_SCALED_BTN_W: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingPopoverButton {
    Prev,
    Next,
    Done,
    Remove,
    Cancel,
}

impl ReadingPopoverButton {
    pub fn class(self) -> CapyButton {
        match self {
            Self::Done => CapyButton::Accent,
            Self::Cancel => CapyButton::Tile,
            Self::Prev | Self::Next | Self::Remove => CapyButton::PanelAction,
        }
    }
}

pub struct ReadingPopoverSpec<'a> {
    pub base: &'a str,
    pub base_highlight: Option<(u32, u32)>,
    pub error: Option<&'a str>,
    pub anchor_rect: [f32; 4],
    pub vertical: bool,
    pub reading_on_right: bool,
    pub can_prev: bool,
    pub can_next: bool,
    pub prev_label: &'a str,
    pub next_label: &'a str,
    pub done_label: &'a str,
    pub remove_label: Option<&'a str>,
    pub touch_primary: bool,
    pub phone_docked: bool,
    pub viewport: [f32; 2],
    pub usable: Rect,
    pub bottom_inset: f32,
}

pub struct ReadingPopoverLayout {
    pub card: Rect,
    pub damage: Rect,
    pub base: Rect,
    pub base_highlight: Option<Rect>,
    pub input: Rect,
    pub error: Option<Rect>,
    pub buttons: Vec<(ReadingPopoverButton, Rect, String, bool)>,
}

pub fn is_phone_docked(phone: bool, viewport: [f32; 2]) -> bool {
    phone || viewport[0] < PHONE_DOCK_MAX_WIDTH || viewport[1] < PHONE_DOCK_MAX_HEIGHT
}

fn measure_text<T, O>(out: &PaintCtx<'_, T, O>, text: &str, style: TypeStyle) -> f32 {
    out.measure_text(text, style, None).width.ceil()
}

fn button_width<T, O>(
    out: &PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    kind: ReadingPopoverButton,
    label: &str,
    phone_docked: bool,
) -> f32 {
    let style = theme.button_style(kind.class(), SurfaceTone::default(), Interaction::default());
    let min_w = if phone_docked { MIN_BTN_W_PHONE } else { MIN_BTN_W_DESKTOP };
    (measure_text(out, label, style.text) + style.pad_x * 2.0 + 2.0).ceil().max(min_w)
}

pub fn layout_reading_popover<T, O>(
    out: &PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &ReadingPopoverSpec<'_>,
) -> ReadingPopoverLayout {
    let m = &theme.metrics;
    let pad = m.spacing.md;
    let gap = m.spacing.xs;
    let btn_h = if spec.phone_docked || spec.touch_primary {
        m.control_height.max(MIN_BTN_H_TOUCH)
    } else {
        m.control_height.max(MIN_BTN_H_DESKTOP)
    };
    let input_h = m.control_height.max(MIN_INPUT_H);
    let base_h = m.typography.body.line_height.max(MIN_BASE_H);

    let remove_spec = spec.remove_label.map(|lbl| {
        let w = button_width(out, theme, ReadingPopoverButton::Remove, lbl, spec.phone_docked);
        (lbl.to_string(), w)
    });
    let primary_specs = [
        (ReadingPopoverButton::Prev, spec.prev_label.to_string(), spec.can_prev),
        (ReadingPopoverButton::Next, spec.next_label.to_string(), spec.can_next),
        (ReadingPopoverButton::Done, spec.done_label.to_string(), true),
    ];
    let primary_widths: [f32; 3] = std::array::from_fn(|i| {
        button_width(out, theme, primary_specs[i].0, &primary_specs[i].1, spec.phone_docked)
    });
    let primary_row_w = primary_widths.iter().sum::<f32>() + gap * 2.0;
    let single_row_w = primary_row_w + remove_spec.as_ref().map_or(0.0, |(_, w)| gap + *w);

    let max_w = (spec.usable.width - pad * 2.0).max(MIN_CARD_W);
    let content_w = if spec.phone_docked {
        (spec.viewport[0] - pad * 2.0).max(MIN_CARD_W) - pad * 2.0
    } else {
        single_row_w.max(MIN_DESKTOP_CONTENT_W).min(max_w - pad * 2.0)
    };
    let wrap_remove = remove_spec.is_some() && single_row_w > content_w + 0.5;
    let err_line_h = m.typography.caption.line_height.max(MIN_ERR_LINE_H);
    let err_box_h = spec.error.map_or(0.0, |err| {
        out.measure_text(err, m.typography.caption, Some(content_w))
            .height
            .ceil()
            .clamp(err_line_h, err_line_h * 2.0)
    });
    let err_h = if err_box_h > 0.0 { err_box_h + gap } else { 0.0 };
    let btns_h = if wrap_remove { btn_h * 2.0 + gap } else { btn_h };
    let card_w = content_w + pad * 2.0;
    let card_h = pad + base_h + gap + input_h + err_h + gap + btns_h + pad;

    let [ax, ay, aw, ah] = spec.anchor_rect;
    let usable = spec.usable;
    let card = if spec.phone_docked {
        let x = ((spec.viewport[0] - card_w) * 0.5).max(pad);
        let y = (spec.viewport[1] - spec.bottom_inset - card_h - pad * 0.5).max(usable.y + pad * 0.5);
        Rect::new(x, y, card_w, card_h)
    } else if spec.vertical {
        let left_x = ax - VERTICAL_GAP - card_w;
        let right_x = ax + aw + VERTICAL_GAP;
        let x = if spec.reading_on_right {
            if left_x >= usable.x { left_x } else { right_x.min(usable.max_x() - card_w).max(usable.x) }
        } else if right_x + card_w <= usable.max_x() {
            right_x
        } else {
            left_x.max(usable.x)
        };
        let y = ay.clamp(usable.y + pad * 0.5, (usable.max_y() - card_h - pad * 0.5).max(usable.y));
        Rect::new(x, y, card_w, card_h)
    } else {
        let below_y = ay + ah + HORIZONTAL_GAP;
        let above_y = ay - HORIZONTAL_GAP - card_h;
        let y = if below_y + card_h <= usable.max_y() {
            below_y
        } else if above_y >= usable.y {
            above_y
        } else {
            below_y.clamp(usable.y + pad * 0.5, (usable.max_y() - card_h - pad * 0.5).max(usable.y))
        };
        let x = ax.clamp(usable.x + pad * 0.5, (usable.max_x() - card_w - pad * 0.5).max(usable.x));
        Rect::new(x, y, card_w, card_h)
    };

    let close = spec.phone_docked.then(|| {
        Rect::new(card.max_x() - pad - btn_h, card.y + pad * 0.5, btn_h, base_h.max(MIN_CLOSE_H))
    });
    let base_w = close.map_or(content_w, |c| (c.x - gap - (card.x + pad)).max(MIN_BASE_W));
    let base = Rect::new(card.x + pad, card.y + pad, base_w, base_h);
    let base_highlight = spec.base_highlight.and_then(|(hs, he)| {
        let (s, e) = ((hs as usize).min(spec.base.len()), (he as usize).min(spec.base.len()));
        (s < e && spec.base.is_char_boundary(s) && spec.base.is_char_boundary(e)).then(|| {
            let x0 = measure_text(out, &spec.base[..s], m.typography.body);
            let w = measure_text(out, &spec.base[s..e], m.typography.body).max(BASE_HIGHLIGHT_MIN_W);
            Rect::new(base.x + x0, base.y, w.min(base.width - x0), base.height)
        })
    });
    let input = Rect::new(card.x + pad, base.max_y() + gap, content_w, input_h);
    let error = (err_box_h > 0.0).then(|| Rect::new(card.x + pad, input.max_y() + gap, content_w, err_box_h));
    let btn_y = input.max_y() + err_h + gap;
    let row1_need = if wrap_remove { primary_row_w } else { single_row_w };
    let scale = if row1_need > content_w && row1_need > 0.0 { content_w / row1_need } else { 1.0 };
    let mut bx = card.x + pad;
    let mut buttons = Vec::with_capacity(4 + usize::from(close.is_some()));
    for ((kind, label, enabled), raw_w) in primary_specs.into_iter().zip(primary_widths) {
        let w = (raw_w * scale).floor().max(MIN_SCALED_BTN_W);
        buttons.push((kind, Rect::new(bx, btn_y, w, btn_h), label, enabled));
        bx += w + gap;
    }
    if let Some((label, raw_w)) = remove_spec {
        let rect = if wrap_remove {
            Rect::new(card.x + pad, btn_y + btn_h + gap, raw_w.min(content_w), btn_h)
        } else {
            let w = (raw_w * scale).floor().max(MIN_SCALED_BTN_W);
            Rect::new(bx, btn_y, w, btn_h)
        };
        buttons.push((ReadingPopoverButton::Remove, rect, label, true));
    }
    if let Some(r) = close {
        buttons.push((ReadingPopoverButton::Cancel, r, String::new(), true));
    }
    let damage = card.expand(DAMAGE_EXPAND).intersect(Rect::new(0.0, 0.0, spec.viewport[0], spec.viewport[1]));
    ReadingPopoverLayout { card, damage, base, base_highlight, input, error, buttons }
}

pub fn paint_reading_popover_chrome<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    layout: &ReadingPopoverLayout,
    base: &str,
    error: Option<&str>,
) {
    let menu = theme.popup_menu_style(CapyMenu::Button, None);
    out.declare(layout.card)
        .radii(Radii::uniform(menu.surface.radius))
        .fill(menu.surface.tint)
        .border(menu.surface.border)
        .shadow(menu.surface.shadow)
        .finish();
    if let Some(hl) = layout.base_highlight {
        out.declare(hl)
            .radii(Radii::uniform(theme.metrics.form.name_error_radius))
            .fill(theme.palette.error.with_alpha(BASE_HIGHLIGHT_ALPHA))
            .finish();
    }
    paint_text(out, theme, layout.base, base, TextRole::Body, TextAlign::Start);
    if let (Some(err_rect), Some(err_text)) = (layout.error, error) {
        paint_text_styled(out, err_rect, err_text, theme.metrics.typography.caption, theme.palette.error, TextAlign::Start, Some(2));
    }
}

pub fn paint_reading_button<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    kind: ReadingPopoverButton,
    rect: Rect,
    label: &str,
    state: Interaction,
) {
    if kind == ReadingPopoverButton::Cancel {
        TileButton::new(
            rect,
            ControlGlyph::static_symbol(CLOSE_ICON),
            theme.metrics.icon.sm,
            state,
            TileSurface::Glass { on_title_bar: false },
        )
        .paint(out, theme);
    } else {
        Button::new(kind.class(), rect).label(label).state(state).paint(out, theme);
    }
}
