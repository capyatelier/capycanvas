use ctk::{Border, BoxShadow, Interaction, PaintCtx, SurfaceCatalog, SurfaceTone, TabBarCatalog, TypeStyle};
use ctk_scene::{Color, PolylineVertex, Radii, Rect, ShapeKind, TextAlign, TextMeasureRequest, TextStyle, TextWrap};
use layer_core::color::hdr::SdrRendition;
use layer_ui::{ColorState, QuickMenuListRow, QuickMenuListTab, QuickMenuPreviewTile, QuickMenuTabPreview, TOOLBAR_PADDING, TileStyle, ToolbarControl};

use super::charts::paint_color_wheel_disc;
use super::controls::{ColorPair, ControlGlyph, TileButton, TileSurface};
use super::form::{FormQuickMenus, paint_badge_pill, selection};
use crate::theme::{CapySurface, CapyTabBar, CapyTheme, QUICK_MENU_LIGHT_PAPER};

const PANEL_SIZE: [f32; 2] = [176.0, 108.0];
const WHEEL_SIZE: [f32; 2] = [176.0, 176.0];
const MAX_WIDTH_TABS: usize = 5;
const NARROW_WIDTH: f32 = 440.0;
const KEY_HEIGHT: f32 = 20.0;
const KEY_GAP: f32 = 5.0;
const TEXT_WRAP: TextWrap = TextWrap::WordChar;

fn wrapped_height(ctx: &PaintCtx<'_, impl Sized, impl Sized>, text: &str, style: TypeStyle, max_width: f32) -> f32 {
    ctx.measure_styled_text(
        TextMeasureRequest::new(text, TextStyle::from(style).with_wrap(TEXT_WRAP)).with_max_width(Some(max_width)),
    )
    .height
    .max(style.line_height)
}

fn paint_wrapped<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, text: &str, style: TypeStyle, ink: Color) {
    ctx.declare(rect).text(text, style, ink, TextAlign::Start).text_wrap(TEXT_WRAP).max_lines(None).finish();
}

#[derive(Clone, Copy)]
struct QuickMenuPicture<'a> { tabs: &'a [QuickMenuListTab] }

impl<'a> QuickMenuPicture<'a> {
    fn has_tabs(&self) -> bool { self.tabs.len() > 1 }

    fn natural_size(&self, theme: &CapyTheme) -> [f32; 2] {
        let [bw, bh] = match self.tabs.first().map(|tab| &tab.preview) {
            Some(QuickMenuTabPreview::Toolbar { columns, tiles }) if !tiles.is_empty() => {
                let (tile, gap, cols) = (TileStyle::Medium.size()[0], TileStyle::Medium.gap(), usize::from((*columns).max(1)));
                let rows = tiles.len().div_ceil(cols);
                [cols as f32 * tile + cols.saturating_sub(1) as f32 * gap + 2.0 * TOOLBAR_PADDING,
                 rows as f32 * tile + rows.saturating_sub(1) as f32 * gap + 2.0 * TOOLBAR_PADDING]
            }
            Some(QuickMenuTabPreview::ColorWheel) => WHEEL_SIZE,
            _ => PANEL_SIZE,
        };
        if self.has_tabs() { [bw.max(self.tabs.len().min(MAX_WIDTH_TABS) as f32 * theme.metrics.tab_icon_only_width), theme.metrics.tab_bar_height + bh] } else { [bw, bh] }
    }

    fn fitted_size(&self, theme: &CapyTheme, max_box: [f32; 2], max_scale: f32) -> [f32; 2] {
        let [nw, nh] = self.natural_size(theme);
        let scale = (max_box[0] / nw.max(1.0)).min(max_box[1] / nh.max(1.0)).min(max_scale).max(0.01);
        [(nw * scale).round().max(1.0), (nh * scale).round().max(1.0)]
    }

    fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
        if rect.is_empty() { return; }
        let scale = (rect.width / self.natural_size(theme)[0].max(1.0)).max(0.01);
        let pt = theme.with_opaque_panels();
        let panel_style = pt.surface_style(CapySurface::Panel, SurfaceTone::Opaque);
        let radius = (pt.metrics.radius.surface * scale).clamp(6.0, pt.metrics.radius.surface);
        let radii = Radii::uniform(radius);
        let sa = if theme.palette.dark { 0.34 } else { 0.16 };
        ctx.box_shadows(rect, radii, &[
            BoxShadow { color: theme.palette.shadow.with_alpha(sa * 0.5), offset: [0.0, (1.0 * scale).max(0.5)], blur: (3.0 * scale).max(1.5), spread: 0.0 },
            BoxShadow { color: theme.palette.shadow.with_alpha(sa), offset: [0.0, (4.0 * scale).max(1.5)], blur: (12.0 * scale).max(4.0), spread: 0.0 },
        ]);
        ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).fill(pt.palette.panel_opaque).finish();

        let colors = ColorState::default();
        let pair = ColorPair::new(&colors, 0.0, SdrRendition::default());
        let tab_h = if self.has_tabs() { (pt.metrics.tab_bar_height * scale).round().max(12.0).min(rect.height * 0.4) } else { 0.0 };
        if tab_h > 0.0 {
            let (strip, strip_radii) = (Rect::new(rect.x, rect.y, rect.width, tab_h), Radii::new(radius, radius, 0.0, 0.0));
            let active = pt.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Opaque, Interaction::SELECTED);
            let idle = pt.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Opaque, Interaction::default());
            let tab_w = (pt.metrics.tab_icon_only_width * scale).max(12.0);
            let (icon_sz, color_sz) = ((pt.metrics.icon.sm * scale).clamp(9.0, pt.metrics.icon.sm), (ColorPair::NATURAL_SIZE * scale).clamp(10.0, ColorPair::NATURAL_SIZE));
            ctx.declare(strip).radii(strip_radii).shape(ShapeKind::Squircle).fill(idle.strip_fill).finish();
            ctx.with_clip(strip, strip_radii, |ctx| {
                let fw = tab_w.min(strip.width);
                ctx.declare(Rect::new(strip.x, strip.y, fw, tab_h + 1.0)).radii(Radii::new(radius, radius.min(fw * 0.5), 0.0, 0.0)).shape(ShapeKind::Squircle).fill(active.tab_fill).finish();
                for (i, tab) in self.tabs.iter().enumerate() {
                    let tx = strip.x + i as f32 * tab_w;
                    let cell_w = if i == 0 { fw } else { tab_w };
                    if i > 0 && tx + cell_w > strip.max_x() + 1e-3 { break; }
                    let (glyph, sz) = if tab.icon == ToolbarControl::Color.icon() { (ControlGlyph::Colors(pair), color_sz) } else { (ControlGlyph::static_symbol(tab.icon), icon_sz) };
                    let sz = sz.min(cell_w).min(tab_h);
                    let ir = Rect::new(tx + (cell_w - sz) * 0.5, strip.y + (tab_h - sz) * 0.5, sz, sz);
                    glyph.paint_at(ctx, &pt, ir, if i == 0 { active.icon_color } else { idle.icon_color }, Interaction::default().with(Interaction::SELECTED, i == 0));
                }
            });
        }

        let body = Rect::new(rect.x, rect.y + tab_h, rect.width, (rect.height - tab_h).max(0.0));
        match self.tabs.first().map(|tab| &tab.preview) {
            Some(QuickMenuTabPreview::Toolbar { columns, tiles }) if !tiles.is_empty() => {
                let (cols, rows) = (usize::from((*columns).max(1)), tiles.len().div_ceil(usize::from((*columns).max(1))));
                let (pad, gap) = (TOOLBAR_PADDING * scale, TileStyle::Medium.gap() * scale);
                let side = ((body.width - pad * 2.0 - gap * cols.saturating_sub(1) as f32).max(1.0) / cols as f32)
                    .min((body.height - pad * 2.0 - gap * rows.saturating_sub(1) as f32).max(1.0) / rows as f32);
                let ox = body.x + (body.width - (cols as f32 * side + cols.saturating_sub(1) as f32 * gap)) * 0.5;
                let oy = body.y + (body.height - (rows as f32 * side + rows.saturating_sub(1) as f32 * gap)) * 0.5;
                let icon_sz = (TileStyle::Medium.icon_size() as f32 * scale).clamp(11.0, TileStyle::Medium.icon_size() as f32);
                for (i, tile) in tiles.iter().enumerate() {
                    let cell = Rect::new(ox + (i % cols) as f32 * (side + gap), oy + (i / cols) as f32 * (side + gap), side, side);
                    let glyph = match *tile { QuickMenuPreviewTile::Color => ControlGlyph::Colors(pair), QuickMenuPreviewTile::Icon { icon } => ControlGlyph::static_symbol(icon) };
                    TileButton::new(cell, glyph, icon_sz, Interaction::default(), TileSurface::Toolbar).paint(ctx, &pt);
                }
            }
            Some(QuickMenuTabPreview::Toolbar { .. }) => {
                let s = (body.height * 0.28).clamp(14.0, 26.0);
                let ir = Rect::new(body.x + (body.width - s) * 0.5, body.y + (body.height - s) * 0.5, s, s);
                ctx.declare(ir).icon_id(ctk_scene::IconId::from_static("layer-plus-symbolic"), pt.palette.secondary_text, Some(s)).finish();
            }
            Some(QuickMenuTabPreview::ColorWheel) => {
                let s = (body.width.min(body.height) - (TOOLBAR_PADDING * 1.5 * scale).max(3.0) * 2.0).max(8.0);
                paint_color_wheel_disc(ctx, Rect::new(body.x + (body.width - s) * 0.5, body.y + (body.height - s) * 0.5, s, s), &colors, 0.0, SdrRendition::default());
            }
            Some(QuickMenuTabPreview::Panel { icon }) => {
                let s = (body.height * 0.44).clamp(16.0, 48.0).min(body.width * 0.6);
                let ir = Rect::new(body.x + (body.width - s) * 0.5, body.y + (body.height - s) * 0.5, s, s);
                ctx.declare(ir).icon_id(ctk_scene::IconId::from_static(icon), pt.palette.text, Some(s)).finish();
            }
            None => {}
        }
        if panel_style.border.width > 0.0 && panel_style.border.color.0[3] > 0.0 {
            ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).border(panel_style.border).finish();
        }
    }
}

fn paint_quick_menu_paper_backdrop<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radius: f32) {
    let radii = Radii::uniform(radius);
    let paper = if theme.palette.dark { theme.palette.surround } else { QUICK_MENU_LIGHT_PAPER };
    ctx.declare(rect).radii(radii).fill(paper).finish();
    let (alpha, sw) = (if theme.palette.dark { 0.55 } else { 0.90 }, (rect.height * 0.045).clamp(7.0, 12.0));
    let mix = |rgb: [f32; 3]| [0, 1, 2].map(|c| paper.0[c] * (1.0 - alpha) + rgb[c] * alpha);
    let palette = [[0.88, 0.63, 0.36], [0.76, 0.34, 0.23], [0.72, 0.28, 0.37], [0.59, 0.70, 0.25]];
    ctx.with_clip(rect, radii, |ctx| {
        for (i, rgb) in palette.into_iter().enumerate() {
            let [r, g, b] = mix(rgb);
            let base = rect.y + rect.height * (0.29 + i as f32 * 0.16);
            let verts: Vec<_> = (0..=24).map(|k| {
                let t = k as f32 / 24.0;
                let y = base + (0.20 - t * 0.36) * rect.height + (t * std::f32::consts::TAU + 0.6).cos() * rect.height * 0.06;
                PolylineVertex::new([rect.x - sw + t * (rect.width + sw * 2.0), y], sw, [r, g, b, 1.0])
            }).collect();
            ctx.polyline(verts, false);
        }
    });
    ctx.declare(rect).radii(radii).border(Border::new(theme.palette.card_shade, 1.0)).finish();
}

struct RowLayout<'a> {
    stage: Option<Rect>,
    picture: Rect,
    chevron: Rect,
    title_style: TypeStyle,
    title: Rect,
    other: Option<(String, Rect)>,
    tokens: Vec<(&'a str, bool, Rect)>,
    not_set: Option<Rect>,
    height: f32,
}

fn layout_row<'a>(ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, list: &'a FormQuickMenus<'a>, row: &'a QuickMenuListRow, width: f32) -> RowLayout<'a> {
    let m = &theme.metrics;
    let (lone, narrow) = (list.menus.len() == 1, width < NARROW_WIDTH);
    let stacked = lone && narrow;
    let pad_x = if narrow { m.form.ordered_pad } else { m.form.row_pad[0] };
    let pad_y = m.form.ordered_pad;
    let (chevron_sz, pic) = (m.icon.md, QuickMenuPicture { tabs: &row.tabs });
    let (stage_size, pic_col_w, pic_size, pic_gap) = if stacked {
        let sw = (width - pad_x * 2.0).max(40.0);
        (Some([sw, 200.0]), sw, pic.fitted_size(theme, [(sw - 36.0).max(40.0), 174.0], 0.80), 0.0)
    } else if lone {
        let sw = 224.0_f32.min((width * 0.42).round()).max(140.0);
        (Some([sw, 230.0]), sw, pic.fitted_size(theme, [(sw - 34.0).max(40.0), 200.0], 0.86), m.form.sheet_margin)
    } else {
        let (col, mh, ms, gap) = if narrow { (70.0, 84.0, 0.42, m.form.row_pad[0]) } else { (92.0, 104.0, 0.56, m.form.sheet_margin) };
        (None, col, pic.fitted_size(theme, [col, mh], ms), gap)
    };
    let text_x = if stacked { pad_x } else { pad_x + pic_col_w + pic_gap };
    let text_w = (width - pad_x - chevron_sz - m.form.suffix_gap - text_x).max(40.0);
    let (body, subtitle) = (m.typography.body, m.display.subtitle);
    let title_style = TypeStyle { size: body.size + if lone { 3.0 } else { 1.0 }, line_height: body.line_height + if lone { 4.0 } else { 2.0 }, weight: 700.0 };
    let title_h = wrapped_height(ctx, row.tabs.first().map_or("", |t| t.title.as_str()), title_style, text_w);
    let other_tabs = row.tabs.iter().skip(1).map(|t| t.title.as_str()).collect::<Vec<_>>().join(", ");
    let other_h = if other_tabs.is_empty() { 0.0 } else { wrapped_height(ctx, &other_tabs, subtitle, text_w) };
    let openers_y = title_h + if other_h > 0.0 { m.form.subtitle_gap + other_h } else { 0.0 } + m.spacing.xs + 2.0;

    let (mut tokens, mut not_set, openers_h) = if row.openers.is_empty() {
        let h = wrapped_height(ctx, list.not_set, subtitle, text_w);
        (Vec::new(), Some(Rect::new(text_x, openers_y, text_w, h)), h)
    } else {
        let (key_style, kpad) = (TypeStyle { line_height: KEY_HEIGHT, ..m.display.badge }, m.badge_pad_x);
        let (mut out, mut x, mut y, mut line_h) = (Vec::with_capacity(row.openers.len() + 1), 0.0_f32, openers_y, 0.0_f32);
        for (text, pill) in std::iter::once((list.opens_with, false)).chain(row.openers.iter().map(|s| (s.as_str(), true))) {
            let (w, h) = if pill {
                let pw = ctx.measure_text(text, key_style, None).width.ceil() + kpad * 2.0;
                if pw <= text_w { (pw, KEY_HEIGHT) } else { (text_w, wrapped_height(ctx, text, key_style, (text_w - kpad * 2.0).max(0.0)).ceil() + 4.0) }
            } else {
                let lw = ctx.measure_text(text, subtitle, None).width.ceil();
                if lw <= text_w { (lw, subtitle.line_height) } else { (text_w, wrapped_height(ctx, text, subtitle, text_w)) }
            };
            if x > 0.0 && x + KEY_GAP + w > text_w { y += line_h + KEY_GAP; x = 0.0; line_h = 0.0; }
            let draw_x = if x > 0.0 { x + KEY_GAP } else { 0.0 };
            out.push((text, pill, Rect::new(text_x + draw_x, if pill { y } else { y + ((KEY_HEIGHT - h) * 0.5).max(0.0).round() }, w, h)));
            x = draw_x + w;
            line_h = line_h.max(if pill { h } else { KEY_HEIGHT.max(h) });
        }
        (out, None, (y + line_h - openers_y).max(KEY_HEIGHT))
    };

    let text_h = openers_y + openers_h;
    let (stage, picture, text_top, chevron_y, height) = if stacked {
        let [sw, sh] = stage_size.unwrap();
        let sr = Rect::new(pad_x, pad_y, sw, sh);
        let pr = Rect::new(sr.x + ((sw - pic_size[0]) * 0.5).round(), sr.y + ((sh - pic_size[1]) * 0.5).round(), pic_size[0], pic_size[1]);
        let tt = sr.max_y() + pad_y;
        (Some(sr), pr, tt, tt + ((text_h - chevron_sz) * 0.5).round(), tt + text_h + pad_y)
    } else {
        let height = (stage_size.map_or(pic_size[1], |s| s[1]).max(text_h) + pad_y * 2.0).max(m.form.row_height);
        let stage = stage_size.map(|[sw, sh]| Rect::new(pad_x, ((height - sh) * 0.5).round(), sw, sh));
        let pr = Rect::new(pad_x + ((stage.map_or(pic_col_w, |s| s.width) - pic_size[0]) * 0.5).round(), ((height - pic_size[1]) * 0.5).round(), pic_size[0], pic_size[1]);
        (stage, pr, ((height - text_h) * 0.5).round(), ((height - chevron_sz) * 0.5).round(), height)
    };
    for (_, _, r) in &mut tokens { *r = r.translate(0.0, text_top); }
    if let Some(r) = &mut not_set { *r = r.translate(0.0, text_top); }
    let title = Rect::new(text_x, text_top, text_w, title_h);
    let other = (other_h > 0.0).then(|| (other_tabs, Rect::new(text_x, title.max_y() + m.form.subtitle_gap, text_w, other_h)));
    RowLayout { stage, picture, chevron: Rect::new(width - pad_x - chevron_sz, chevron_y, chevron_sz, chevron_sz), title_style, title, other, tokens, not_set, height }
}

pub(super) fn quick_menu_row_height(ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, list: &FormQuickMenus<'_>, row: &QuickMenuListRow, width: f32) -> f32 {
    layout_row(ctx, theme, list, row, width).height
}

pub(super) fn quick_menu_rows_height(ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, list: &FormQuickMenus<'_>, width: f32) -> f32 {
    list.menus.iter().map(|row| quick_menu_row_height(ctx, theme, list, row, width)).sum()
}

pub(super) fn paint_quick_menu_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: &FormQuickMenus<'_>, row: &QuickMenuListRow, cell: Rect, state: Interaction, boxed: Option<Radii>,
) {
    let (m, c, laid) = (&theme.metrics, &theme.palette, layout_row(ctx, theme, list, row, cell.width));
    let (fill, border) = selection(theme, false, state);
    ctx.declare(cell).radii(boxed.unwrap_or(Radii::uniform(m.radius.control))).fill(fill).border(border).finish();
    if let Some(stage) = laid.stage { paint_quick_menu_paper_backdrop(ctx, theme, stage.translate(cell.x, cell.y), m.form.list_radius); }
    QuickMenuPicture { tabs: &row.tabs }.paint(ctx, theme, laid.picture.translate(cell.x, cell.y));
    paint_wrapped(ctx, laid.title.translate(cell.x, cell.y), row.tabs.first().map_or("", |t| t.title.as_str()), laid.title_style, c.text);
    if let Some((text, r)) = laid.other { paint_wrapped(ctx, r.translate(cell.x, cell.y), text.as_str(), m.display.subtitle, c.secondary_text); }
    if let Some(r) = laid.not_set {
        paint_wrapped(ctx, r.translate(cell.x, cell.y), list.not_set, m.display.subtitle, c.secondary_text);
    } else {
        let key_style = TypeStyle { line_height: KEY_HEIGHT, ..m.display.badge };
        for &(text, pill, r) in &laid.tokens {
            let rect = r.translate(cell.x, cell.y);
            if pill { paint_badge_pill(ctx, rect, text, key_style, c.text, c.native_control_fill, m.badge_pad_x, m.radius.control, false); }
            else { paint_wrapped(ctx, rect, text, m.display.subtitle, c.secondary_text); }
        }
    }
    ctx.declare(laid.chevron.translate(cell.x, cell.y)).icon(m.icons.submenu_arrow, c.text, Some(m.icon.md)).finish();
}

#[cfg(test)]
mod tests {
    use accesskit::NodeId;
    use ctk::{Component, Components, LocalHit, PaintCtx, SceneAssembly, hash_key};
    use ctk_scene::{DrawCmd, Rect, TextWrap, TransformId, TransformTree};
    use layer_ui::{QuickMenuListRow, QuickMenuListTab, QuickMenuTabPreview};

    use super::*;
    use crate::components::form::{Form, FormBinding, FormBlock, FormPart, FormQuickMenus, FormStyle};

    #[test]
    fn unbroken_name_and_long_shortcut_wrap_within_row_and_match_measured_height_at_390px() {
        let theme = CapyTheme::light_default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let long_name = "W".repeat(64);
        let long_other = "Z".repeat(48);
        let long_shortcut = format!("Ctrl+Shift+Alt+Super+{}", "K".repeat(48));
        let rows = [
            QuickMenuListRow {
                id: 1,
                tabs: vec![
                    QuickMenuListTab { title: long_name.clone(), icon: "layer-tool-brush-symbolic", preview: QuickMenuTabPreview::ColorWheel },
                    QuickMenuListTab { title: long_other.clone(), icon: "layer-layers-symbolic", preview: QuickMenuTabPreview::Panel { icon: "layer-layers-symbolic" } },
                ],
                openers: vec![long_shortcut.clone()],
            },
            QuickMenuListRow {
                id: 2,
                tabs: vec![QuickMenuListTab { title: "Second".into(), icon: "layer-layers-symbolic", preview: QuickMenuTabPreview::Panel { icon: "layer-layers-symbolic" } }],
                openers: Vec::new(),
            },
        ];

        struct Probe<'a> {
            theme: &'a CapyTheme,
            loc: &'a layer_ui::Localizer,
            rows: &'a [QuickMenuListRow],
            row_heights: Vec<f32>,
            slot_area: Rect,
        }
        impl Component for Probe<'_> {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = f32;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let width = *inputs.current_frame();
                let mount = out.mount_id(&1).unwrap();
                let list = FormQuickMenus { menus: self.rows, opens_with: "Opens with", not_set: "Not set" };
                let form = Form { blocks: vec![FormBlock::QuickMenus { id: 1u8, list }] };
                let layout = form.layout(out, self.theme, width, FormStyle::Preferences);
                let col = layout.slots[0].area;
                let measure_list = FormQuickMenus { menus: self.rows, opens_with: "Opens with", not_set: "Not set" };
                self.row_heights = self.rows.iter().map(|row| quick_menu_row_height(out, self.theme, &measure_list, row, col.width)).collect();
                self.slot_area = col;
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let area = Rect::new(0.0, 0.0, width, layout.height);
                form.paint(out, self.theme, area, FormStyle::Preferences, &mut FormBinding {
                    owner: 1u8,
                    parent: NodeId(1),
                    clip: area,
                    bind: &mut bind,
                    thumb: &mut thumb,
                    rows: None,
                    strip: None,
                    loc: self.loc,
                    missing_images: None,
                    top_fade: false,
                });
            }
        }

        for count in [1usize, 2usize] {
            let slice = &rows[..count];
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe {
                theme: &theme,
                loc: &loc,
                rows: slice,
                row_heights: Vec::new(),
                slot_area: Rect::ZERO,
            });
            let mut asm = SceneAssembly::new(TransformTree::new(), [390.0, 1600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&390.0, [390.0, 1600.0], 1.0, &mut asm.splice_target());
            let probe = comps.get(&1).unwrap();
            let total_measured: f32 = probe.row_heights.iter().sum();
            let card = asm.list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, .. }
                    if (rect.x - probe.slot_area.x).abs() < 0.5
                        && (rect.y - probe.slot_area.y).abs() < 0.5
                        && (rect.width - probe.slot_area.width).abs() < 0.5
                        && (rect.height - probe.slot_area.height).abs() < 0.5 =>
                {
                    Some(*rect)
                }
                _ => None,
            }).next().expect("painted card");
            assert!((card.height - total_measured).abs() < 0.5);
            let row_top = Rect::new(card.x, card.y, card.width, probe.row_heights[0]);
            if count == 2 {
                let divider = asm.list.commands.iter().filter_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, .. } if (rect.width - card.width).abs() < 0.5 && (rect.height - 1.0).abs() < 0.1 => Some(*rect),
                    _ => None,
                }).next().expect("row divider");
                assert!((divider.y - row_top.max_y()).abs() < 0.5);
            }

            let first_row_runs: Vec<_> = asm.list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.as_ref() == long_name || run.text.as_ref() == long_other || run.text.as_ref() == long_shortcut || run.text.as_ref() == "Opens with" => Some(run),
                _ => None,
            }).collect();
            assert_eq!(first_row_runs.len(), 4);
            for run in &first_row_runs {
                assert_eq!(run.wrap, TextWrap::WordChar, "run '{}' must use WordChar wrap", run.text);
                assert!(run.rect.x >= row_top.x - 0.5 && run.rect.max_x() <= row_top.max_x() + 0.5, "run '{}' overflows row horizontally: {:?} vs {:?}", run.text, run.rect, row_top);
                assert!(run.rect.y >= row_top.y - 0.5 && run.rect.max_y() <= row_top.max_y() + 0.5, "run '{}' overflows row vertically: {:?} vs {:?}", run.text, run.rect, row_top);
            }
            let title_run = first_row_runs.iter().find(|r| r.text.as_ref() == long_name).unwrap();
            assert!(title_run.rect.height > theme.metrics.typography.body.line_height * 1.5);
            let key_run = first_row_runs.iter().find(|r| r.text.as_ref() == long_shortcut).unwrap();
            assert!(key_run.rect.height > KEY_HEIGHT + 4.0);
            if count == 2 {
                let row2 = Rect::new(card.x, row_top.max_y(), card.width, probe.row_heights[1]);
                let not_set_run = asm.list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.as_ref() == "Not set" => Some(run),
                    _ => None,
                }).expect("not set run");
                assert_eq!(not_set_run.wrap, TextWrap::WordChar);
                assert!(not_set_run.rect.x >= row2.x - 0.5 && not_set_run.rect.max_x() <= row2.max_x() + 0.5);
                assert!(not_set_run.rect.y >= row2.y - 0.5 && not_set_run.rect.max_y() <= row2.max_y() + 0.5);
            }
        }
    }

    #[test]
    fn tab_strip_stops_before_first_tab_that_does_not_fit_whole() {
        let theme = CapyTheme::light_default();
        let tabs: Vec<_> = (0..7).map(|i| QuickMenuListTab {
            title: format!("Tab {i}"),
            icon: "layer-layers-symbolic",
            preview: QuickMenuTabPreview::Panel { icon: "layer-layers-symbolic" },
        }).collect();
        struct StripProbe<'a> { theme: &'a CapyTheme, tabs: &'a [QuickMenuListTab], rect: Rect }
        impl Component for StripProbe<'_> {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                QuickMenuPicture { tabs: self.tabs }.paint(out, self.theme, self.rect);
            }
        }
        let rect = Rect::new(10.0, 10.0, 68.0, 60.0);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(StripProbe { theme: &theme, tabs: &tabs, rect });
        let mut asm = SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), [200.0, 200.0], 1.0, &mut asm.splice_target());

        let scale = rect.width / QuickMenuPicture { tabs: &tabs }.natural_size(&theme)[0].max(1.0);
        let tab_w = (theme.metrics.tab_icon_only_width * scale).max(12.0);
        let tab_h = (theme.metrics.tab_bar_height * scale).round().max(12.0).min(rect.height * 0.4);
        let expected_whole = (rect.width / tab_w).floor() as usize;
        assert!(expected_whole < tabs.len(), "test setup requires overflow");
        let strip_icons: Vec<_> = asm.list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { rect: icon_rect, .. } if icon_rect.max_y() <= rect.y + tab_h + 0.5 => Some(*icon_rect),
            _ => None,
        }).collect();
        assert_eq!(strip_icons.len(), expected_whole);
        for icon in strip_icons {
            assert!(icon.x >= rect.x && icon.max_x() <= rect.max_x());
        }
    }
}
