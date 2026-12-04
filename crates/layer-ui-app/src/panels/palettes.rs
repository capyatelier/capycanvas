use ctk::{Interaction, ScrollAreaKey, ScrollView, Update, hash_key};
use ctk_scene::{Rect, TextAlign};
use layer_core::color::RgbColor;
use layer_ui::{
    ColorAction, ColorLibraryAction, MessageId, PaletteGridLayout, Panel, PanelScrollMeasurement,
    UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    TextRole, paint_palette_selector_button, paint_swatch_tile,
};
use layer_ui_kit::metrics::palettes::*;
use layer_ui_kit::metrics::panel::SEPARATOR_STEP;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event, rgb_hex, srgb_from_rgb_color,
};

pub struct PalettesPanel { pub(crate) scroll: ScrollView<AppIntent> }

impl PalettesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

impl PanelModule for PalettesPanel {
    fn panel(&self) -> Panel { Panel::Palettes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_LIBRARY.union(PanelDeps::BRUSH_COLORS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let pitch = PaletteGridLayout::new(ctx.inner_width.round() as i32).pitch as f32;
        let vp_h = (MEASURE_VISIBLE_ROWS * pitch - MEASURE_SWATCH_GAP)
            .max(2.0 * pitch - MEASURE_SWATCH_GAP);
        let fixed = ctx.metrics.spacing.panel_inset * 2.0
            + pitch + MEASURE_CHROME_EXTRA + ctx.metrics.control_height;
        (fixed + vp_h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: pitch }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let snapshot = ctx.snapshot;
        let loc = &snapshot.settings.localization;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let x = body.x + pad;
        let inner_w = (body.width - pad * 2.0).max(MIN_INNER_WIDTH);
        let library = &snapshot.brush.color_library;
        let grid = PaletteGridLayout::new(inner_w.round() as i32);
        let pitch = grid.pitch as f32;
        let cell_h = (grid.pitch - PaletteGridLayout::GAP).max(12) as f32;
        let cell_r = |ox: f32, oy: f32, idx: usize| {
            let c = grid.cell(idx);
            Rect::new(ox + c.x, oy + c.y, c.width, c.height)
        };
        let sep = |ctx: &mut PanelContentContext<'_>, sy: f32| {
            ctx.separator(Rect::new(x, sy, inner_w, m.spacing.separator), CapySeparator::Border);
        };

        let mut y = body.y + pad;
        let hist_slots = (grid.columns as usize).saturating_sub(1).max(1);
        for idx in 0..hist_slots {
            let r = cell_r(x, y, idx);
            if let Some(&color) = library.history.get(idx) {
                let action = UiAction::Color { action: ColorAction::Definition { color } };
                paint_swatch_btn(ctx, r, hash_key((1u8, idx)), color, false, action);
            } else {
                paint_swatch_tile(&mut ctx.paint, ctx.theme, r, None, Interaction::NONE);
            }
        }
        ctx.icon_button(
            ElementKind::Button, cell_r(x, y, hist_slots), m.radius.md, "pan-down-symbolic",
            m.icon.sm, Interaction::NONE, true,
        );
        y += cell_h + m.spacing.md;
        sep(ctx, y);
        y += SEPARATOR_STEP;

        let footer_h = m.control_height + m.spacing.xl;
        let scroll_vp = Rect::new(x, y, inner_w, (body.max_y() - y - footer_h - pad).max(cell_h));
        let active_palette = library.palettes.iter()
            .find(|p| p.id == library.active)
            .or_else(|| library.palettes.first());
        let swatches = active_palette.map_or(&[][..], |p| p.swatches.as_slice());
        let total_rows = (swatches.len() + 1).div_ceil(grid.columns.max(1) as usize);
        let content_h = (total_rows as f32 * pitch).max(scroll_vp.height);
        ctx.with_scroll(scroll_vp, content_h, |ctx, scope| {
            let in_view = |r: Rect| {
                let sy = r.y - scope.offset_y;
                sy + r.height >= scroll_vp.y - pitch && sy <= scroll_vp.max_y() + pitch
            };
            for (idx, swatch) in swatches.iter().enumerate() {
                let r = cell_r(scroll_vp.x, scroll_vp.y, idx);
                if !in_view(r) { continue; }
                let action = UiAction::Color {
                    action: ColorAction::Library { action: ColorLibraryAction::Use { id: swatch.id } },
                };
                paint_swatch_btn(
                    ctx, r, hash_key((2u8, swatch.id)), swatch.color,
                    library.selected == Some(swatch.id), action,
                );
            }
            let add_r = cell_r(scroll_vp.x, scroll_vp.y, swatches.len());
            if in_view(add_r) {
                let add_action = active_palette.map(|pal| {
                    let fg = snapshot.brush.colors.foreground;
                    let store = ColorLibraryAction::Store {
                        palette: pal.id, name: rgb_hex(fg), color: fg,
                    };
                    UiAction::Color { action: ColorAction::Library { action: store } }
                });
                let add_key = hash_key(3u8);
                let state = if add_action.is_some() {
                    ctx.interaction_for_action(add_key, None)
                } else { Interaction::NONE };
                ctx.icon_button(
                    ElementKind::Button, add_r, m.radius.md, "list-add-symbolic",
                    m.icon.sm, state, false,
                );
                if let Some(action) = add_action { ctx.push_action_hit(add_r, add_key, action); }
            }
        });

        let sep_y = scroll_vp.max_y() + m.spacing.sm;
        sep(ctx, sep_y);
        let foot_y = sep_y + m.spacing.pad_compact;
        let pal_fb = loc.text(MessageId::COMMANDS_PALETTE);
        let pal_name = active_palette.map_or(pal_fb.as_ref(), |p| p.name.as_str());
        let sel_r = Rect::new(
            x, foot_y, (inner_w * SELECTOR_WIDTH_RATIO).max(SELECTOR_MIN_WIDTH), m.control_height,
        );
        let sel_layout =
            paint_palette_selector_button(&mut ctx.paint, ctx.theme, sel_r, pal_name, Interaction::NONE);
        ctx.record(ElementKind::Button, sel_r, None);
        ctx.record(ElementKind::TextRun, sel_layout.text_rect, Some(pal_name));
        ctx.record(ElementKind::Icon, sel_layout.chevron_rect, Some("pan-up-symbolic"));

        let info_x = sel_r.max_x() + m.spacing.md;
        let info_w = (body.max_x() - pad - info_x).max(INFO_MIN_WIDTH);
        let sw_fb = loc.text(MessageId::COMMANDS_FOREGROUND_COLOR);
        let sel_swatch = active_palette
            .and_then(|p| library.selected.and_then(|id| p.swatches.iter().find(|s| s.id == id)))
            .map_or(sw_fb.as_ref(), |s| s.name.as_str());
        let detail = rgb_hex(snapshot.brush.colors.foreground);
        let sm_h = m.typography.sm.line_height;
        let name_r = Rect::new(info_x, foot_y, info_w, sm_h);
        ctx.record(ElementKind::Button, name_r, None);
        ctx.text(name_r, sel_swatch, TextRole::Small, TextAlign::Start);
        let det_r = Rect::new(info_x, foot_y + sm_h, info_w, sm_h);
        ctx.text(det_r, detail.as_str(), TextRole::TinySecondary, TextAlign::Start);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

fn paint_swatch_btn(
    ctx: &mut PanelContentContext<'_>, r: Rect, key: u64, color: RgbColor, selected: bool, action: UiAction,
) {
    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
    paint_swatch_tile(&mut ctx.paint, ctx.theme, r, Some(srgb_from_rgb_color(color)), state);
    ctx.record(ElementKind::Button, r, None);
    ctx.push_action_hit(r, key, action);
}
