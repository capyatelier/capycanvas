use layer_ui::{
    ColorAction, ColorLibraryAction, PaletteGridLayout, Panel, PanelScrollMeasurement, UiAction,
};
use ctk_scene::Rect;
use ctk::{ScrollView, Span, place};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, paint_separator_line, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView, rgb_hex, srgb_from_rgb_color};

pub struct PalettesPanel {
    scroll: ScrollView<AppMsg>,
}

impl PalettesPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::PALETTES),
        }
    }
}

impl PanelView for PalettesPanel {
    fn panel(&self) -> Panel {
        Panel::Palettes
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_LIBRARY.union(PanelDeps::BRUSH_COLORS)
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let grid = PaletteGridLayout::new(ctx.inner_width.round() as i32);
        let pitch = grid.pitch as f32;
        let viewport_h = (4.0 * pitch - 4.0).max(2.0 * pitch - 4.0);
        let fixed = ctx.theme.spacing.panel_inset * 2.0 + pitch + 28.0 + ctx.theme.control_height;
        (
            fixed + viewport_h,
            Some(PanelScrollMeasurement {
                fixed_height: fixed,
                unit_height: pitch,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_palettes_panel(ctx, body);
    }
}

pub fn paint_palettes_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 48.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let inner_w = (body.width - pad * 2.0).max(24.0);
    let library = &ctx.snapshot.brush.color_library;
    let grid = PaletteGridLayout::new(inner_w.round() as i32);
    let pitch = grid.pitch as f32;
    let cell_h = (grid.pitch - PaletteGridLayout::GAP).max(12) as f32;

    let mut y = body.y + pad;
    let hist_slots = (grid.columns as usize).saturating_sub(1).max(1);
    for idx in 0..hist_slots {
        let cell = grid.cell(idx);
        let r = Rect::new(body.x + pad + cell.x, y + cell.y, cell.width, cell.height);
        if let Some(&color) = library.history.get(idx) {
            ctx.bordered_quad(r, theme.radius.md, srgb_from_rgb_color(color), ctx.colors.border.0, theme.border.standard, ctx.tx, ctx.clip);
            ctx.record(ElementKind::Button, r, None);
            ctx.push_action_hit(r, UiAction::Color { action: ColorAction::Definition { color } });
        } else {
            ctx.bordered_quad(r, theme.radius.md, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.thin, ctx.tx, ctx.clip);
        }
    }
    let exp_cell = grid.cell(hist_slots);
    let exp_r = Rect::new(body.x + pad + exp_cell.x, y + exp_cell.y, exp_cell.width, exp_cell.height);
    ctx.quad(exp_r, theme.radius.md, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let exp_ir = place(exp_r, Span::Center { size: theme.icon.sm }, Span::Center { size: theme.icon.sm });
    ctx.icon(exp_ir, "pan-down-symbolic", ctx.colors.secondary_text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, exp_r, None);
    ctx.record(ElementKind::Icon, exp_ir, Some("pan-down-symbolic"));
    y += cell_h + theme.spacing.md;

    paint_separator_line(ctx, Rect::new(body.x + pad, y, inner_w, theme.spacing.separator), ctx.tx, ctx.clip);
    y += 7.0;

    let footer_h = theme.control_height + theme.spacing.xl;
    let scroll_vp = Rect::new(body.x + pad, y, inner_w, (body.max_y() - y - footer_h - pad).max(cell_h));
    let active_palette = library
        .palettes
        .iter()
        .find(|p| p.id == library.active)
        .or_else(|| library.palettes.first());
    let swatches = active_palette.map(|p| p.swatches.as_slice()).unwrap_or(&[]);
    let total_rows = (swatches.len() + 1).div_ceil(grid.columns.max(1) as usize);
    let content_h = (total_rows as f32 * pitch).max(scroll_vp.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::PALETTES, scroll_vp, content_h);

    for (idx, swatch) in swatches.iter().enumerate() {
        let cell = grid.cell(idx);
        let r = Rect::new(scroll_vp.x + cell.x, scroll_vp.y + cell.y, cell.width, cell.height);
        let sy = r.y - scroll_y;
        if sy + r.height < scroll_vp.y - pitch || sy > scroll_vp.max_y() + pitch {
            continue;
        }
        let selected = library.selected == Some(swatch.id);
        let border = if selected { ctx.colors.accent.0 } else { ctx.colors.border.0 };
        let bw = if selected { theme.border.thumb } else { theme.border.standard };
        ctx.bordered_quad(r, theme.radius.md, srgb_from_rgb_color(swatch.color), border, bw, scroll_tx, scroll_clip);
        ctx.record(ElementKind::Button, r, None);
        if ctx.interactive {
            ctx.out.hits.push(
                Rect::new(r.x, sy, r.width, r.height),
                true,
                Some(scroll_id),
                crate::hit::HitTarget::ActionButton {
                    action: UiAction::Color {
                        action: ColorAction::Library {
                            action: ColorLibraryAction::Use { id: swatch.id },
                        },
                    },
                },
            );
        }
    }
    let add_cell = grid.cell(swatches.len());
    let add_r = Rect::new(scroll_vp.x + add_cell.x, scroll_vp.y + add_cell.y, add_cell.width, add_cell.height);
    let add_sy = add_r.y - scroll_y;
    if add_sy + add_r.height >= scroll_vp.y - pitch && add_sy <= scroll_vp.max_y() + pitch {
        ctx.quad(add_r, theme.radius.md, ctx.colors.control_fill.0, scroll_tx, scroll_clip);
        let add_ir = place(add_r, Span::Center { size: theme.icon.sm }, Span::Center { size: theme.icon.sm });
        ctx.icon(add_ir, "list-add-symbolic", ctx.colors.text.0, scroll_tx, scroll_clip);
        ctx.record(ElementKind::Button, add_r, None);
        ctx.record(ElementKind::Icon, add_ir, Some("list-add-symbolic"));
        if ctx.interactive {
            if let Some(pal) = active_palette {
                ctx.out.hits.push(
                    Rect::new(add_r.x, add_sy, add_r.width, add_r.height),
                    true,
                    Some(scroll_id),
                    crate::hit::HitTarget::ActionButton {
                        action: UiAction::Color {
                            action: ColorAction::Library {
                                action: ColorLibraryAction::Store {
                                    palette: pal.id,
                                    name: rgb_hex(ctx.snapshot.brush.colors.foreground),
                                    color: ctx.snapshot.brush.colors.foreground,
                                },
                            },
                        },
                    },
                );
            }
        }
    }

    ctx.active_scroll_y = 0.0;
    ctx.visible_clip = body;
    let sep_y = scroll_vp.max_y() + theme.spacing.sm;
    paint_separator_line(ctx, Rect::new(body.x + pad, sep_y, inner_w, theme.spacing.separator), ctx.tx, ctx.clip);
    let foot_y = sep_y + theme.spacing.pad_compact;
    let pal_name = active_palette.map(|p| p.name.as_str()).unwrap_or("Palette");
    let sel_r = Rect::new(body.x + pad, foot_y, (inner_w * 0.48).max(64.0), theme.control_height);
    ctx.quad(sel_r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let pal_tr = Rect::new(sel_r.x + theme.spacing.lg, sel_r.y + theme.spacing.md, (sel_r.width - 26.0).max(16.0), theme.typography.label.line_height);
    ctx.label(pal_name, pal_tr, theme.typography.caption.size, ctx.colors.text.0, ctx.tx, ctx.clip);
    let chev_r = Rect::new(sel_r.max_x() - 18.0, sel_r.y + 7.0, theme.icon.sm, theme.icon.sm);
    ctx.icon(chev_r, "pan-up-symbolic", ctx.colors.secondary_text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, sel_r, None);
    ctx.record(ElementKind::TextRun, pal_tr, Some(pal_name));
    ctx.record(ElementKind::Icon, chev_r, Some("pan-up-symbolic"));

    let info_x = sel_r.max_x() + theme.spacing.md;
    let info_w = (body.max_x() - pad - info_x).max(20.0);
    let sel_swatch_name = active_palette
        .and_then(|p| library.selected.and_then(|id| p.swatches.iter().find(|s| s.id == id)))
        .map(|s| s.name.as_str())
        .unwrap_or("Foreground");
    let detail = rgb_hex(ctx.snapshot.brush.colors.foreground);
    let name_r = Rect::new(info_x, foot_y, info_w, theme.typography.sm.line_height);
    let detail_r = Rect::new(info_x, foot_y + theme.typography.sm.line_height, info_w, theme.typography.sm.line_height);
    ctx.label(sel_swatch_name, name_r, theme.typography.sm.size, ctx.colors.text.0, ctx.tx, ctx.clip);
    ctx.label(detail.as_str(), detail_r, theme.typography.xs.size, ctx.colors.secondary_text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, name_r, None);
    ctx.record(ElementKind::TextRun, name_r, Some(sel_swatch_name));
    ctx.record(ElementKind::TextRun, detail_r, Some(detail.as_str()));
}
