use ctk::{Interaction, ScrollView, Update};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{
    ColorAction, ColorLibraryAction, MessageId, PaletteGridLayout, Panel, PanelScrollMeasurement,
    UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    TextRole, paint_palette_selector_button, paint_swatch_tile,
};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event, rgb_hex, srgb_from_rgb_color,
};

use layer_ui_kit::metrics::palettes::*;
use layer_ui_kit::metrics::panel::SEPARATOR_STEP;

pub struct PalettesPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl PalettesPanel {
    pub fn new() -> Self { Self { scroll: ScrollView::new(scroll_keys::PALETTES) } }
}

impl PanelModule for PalettesPanel {
    fn panel(&self) -> Panel { Panel::Palettes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_LIBRARY.union(PanelDeps::BRUSH_COLORS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let grid = PaletteGridLayout::new(ctx.inner_width.round() as i32);
        let pitch = grid.pitch as f32;
        let viewport_h = (MEASURE_VISIBLE_ROWS * pitch - MEASURE_SWATCH_GAP)
            .max(2.0 * pitch - MEASURE_SWATCH_GAP);
        let fixed = ctx.metrics.spacing.panel_inset * 2.0
            + pitch
            + MEASURE_CHROME_EXTRA
            + ctx.metrics.control_height;
        (fixed + viewport_h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: pitch }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT {
            return;
        }
        let snapshot = ctx.snapshot;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let inner_w = (body.width - pad * 2.0).max(MIN_INNER_WIDTH);
        let library = &snapshot.brush.color_library;
        let grid = PaletteGridLayout::new(inner_w.round() as i32);
        let pitch = grid.pitch as f32;
        let cell_h = (grid.pitch - PaletteGridLayout::GAP).max(12) as f32;

        let mut y = body.y + pad;
        let hist_slots = (grid.columns as usize).saturating_sub(1).max(1);
        for idx in 0..hist_slots {
            let cell = grid.cell(idx);
            let r = Rect::new(body.x + pad + cell.x, y + cell.y, cell.width, cell.height);
            if let Some(&color) = library.history.get(idx) {
                let action = UiAction::Color { action: ColorAction::Definition { color } };
                let state = ctx.interaction_for_action(&action, None);
                let srgb = Some(srgb_from_rgb_color(color));
                paint_swatch_tile(&mut ctx.paint, ctx.theme, r, srgb, state);
                ctx.record(ElementKind::Button, r, None);
                ctx.push_action_hit(r, action);
            } else {
                paint_swatch_tile(&mut ctx.paint, ctx.theme, r, None, Interaction::NONE);
            }
        }
        let exp_cell = grid.cell(hist_slots);
        let exp_r = Rect::new(body.x + pad + exp_cell.x, y + exp_cell.y, exp_cell.width, exp_cell.height);
        ctx.icon_button(
            ElementKind::Button,
            exp_r,
            m.radius.md,
            "pan-down-symbolic",
            m.icon.sm,
            Interaction::NONE,
            true,
        );
        y += cell_h + m.spacing.md;

        ctx.separator(Rect::new(body.x + pad, y, inner_w, m.spacing.separator), CapySeparator::Border);
        y += SEPARATOR_STEP;

        let footer_h = m.control_height + m.spacing.xl;
        let scroll_vp = Rect::new(
            body.x + pad,
            y,
            inner_w,
            (body.max_y() - y - footer_h - pad).max(cell_h),
        );
        let active_palette = library
            .palettes
            .iter()
            .find(|p| p.id == library.active)
            .or_else(|| library.palettes.first());
        let swatches = active_palette.map(|p| p.swatches.as_slice()).unwrap_or(&[]);
        let total_rows = (swatches.len() + 1).div_ceil(grid.columns.max(1) as usize);
        let content_h = (total_rows as f32 * pitch).max(scroll_vp.height);
        ctx.with_scroll(scroll_keys::PALETTES, scroll_vp, content_h, |ctx, scope| {
            let scroll_y = scope.offset_y;
            for (idx, swatch) in swatches.iter().enumerate() {
                let cell = grid.cell(idx);
                let r = Rect::new(scroll_vp.x + cell.x, scroll_vp.y + cell.y, cell.width, cell.height);
                let sy = r.y - scroll_y;
                if sy + r.height < scroll_vp.y - pitch || sy > scroll_vp.max_y() + pitch {
                    continue;
                }
                let selected = library.selected == Some(swatch.id);
                let action = UiAction::Color {
                    action: ColorAction::Library { action: ColorLibraryAction::Use { id: swatch.id } },
                };
                let state = ctx
                    .interaction_for_action(&action, None)
                    .with(Interaction::SELECTED, selected);
                let srgb = Some(srgb_from_rgb_color(swatch.color));
                paint_swatch_tile(&mut ctx.paint, ctx.theme, r, srgb, state);
                ctx.record(ElementKind::Button, r, None);
                ctx.push_action_hit(r, action);
            }
            let add_cell = grid.cell(swatches.len());
            let add_r = Rect::new(
                scroll_vp.x + add_cell.x,
                scroll_vp.y + add_cell.y,
                add_cell.width,
                add_cell.height,
            );
            let add_sy = add_r.y - scroll_y;
            if add_sy + add_r.height >= scroll_vp.y - pitch && add_sy <= scroll_vp.max_y() + pitch {
                let add_action = active_palette.map(|pal| {
                    let fg = snapshot.brush.colors.foreground;
                    let store = ColorLibraryAction::Store {
                        palette: pal.id,
                        name: rgb_hex(fg),
                        color: fg,
                    };
                    UiAction::Color { action: ColorAction::Library { action: store } }
                });
                let add_state = add_action
                    .as_ref()
                    .map_or(Interaction::NONE, |a| ctx.interaction_for_action(a, None));
                ctx.icon_button(
                    ElementKind::Button,
                    add_r,
                    m.radius.md,
                    "list-add-symbolic",
                    m.icon.sm,
                    add_state,
                    false,
                );
                if let Some(action) = add_action {
                    ctx.push_action_hit(add_r, action);
                }
            }
        });

        let sep_y = scroll_vp.max_y() + m.spacing.sm;
        ctx.separator(Rect::new(body.x + pad, sep_y, inner_w, m.spacing.separator), CapySeparator::Border);
        let foot_y = sep_y + m.spacing.pad_compact;
        let default_pal;
        let pal_name = match active_palette {
            Some(p) => p.name.as_str(),
            None => {
                default_pal = snapshot.settings.localization.text(MessageId::COMMANDS_PALETTE);
                default_pal.as_ref()
            }
        };
        let sel_w = (inner_w * SELECTOR_WIDTH_RATIO).max(SELECTOR_MIN_WIDTH);
        let sel_r = Rect::new(body.x + pad, foot_y, sel_w, m.control_height);
        let sel_layout = paint_palette_selector_button(
            &mut ctx.paint,
            ctx.theme,
            sel_r,
            pal_name,
            Interaction::NONE,
        );
        ctx.record(ElementKind::Button, sel_r, None);
        ctx.record(ElementKind::TextRun, sel_layout.text_rect, Some(pal_name));
        ctx.record(ElementKind::Icon, sel_layout.chevron_rect, Some("pan-up-symbolic"));

        let info_x = sel_r.max_x() + m.spacing.md;
        let info_w = (body.max_x() - pad - info_x).max(INFO_MIN_WIDTH);
        let default_swatch;
        let sel_swatch_name = match active_palette
            .and_then(|p| library.selected.and_then(|id| p.swatches.iter().find(|s| s.id == id)))
        {
            Some(s) => s.name.as_str(),
            None => {
                default_swatch =
                    snapshot.settings.localization.text(MessageId::COMMANDS_FOREGROUND_COLOR);
                default_swatch.as_ref()
            }
        };
        let detail = rgb_hex(snapshot.brush.colors.foreground);
        let sm_h = m.typography.sm.line_height;
        let name_r = Rect::new(info_x, foot_y, info_w, sm_h);
        let detail_r = Rect::new(info_x, foot_y + sm_h, info_w, sm_h);
        ctx.record(ElementKind::Button, name_r, None);
        ctx.text(name_r, sel_swatch_name, TextRole::Small, TextAlign::Start);
        ctx.text(detail_r, detail.as_str(), TextRole::TinySecondary, TextAlign::Start);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
