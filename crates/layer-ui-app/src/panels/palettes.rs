use std::cell::Cell;

use ctk::{
    DEFAULT_DRAG_SLOP, Interaction, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::{RgbColor, hdr::SdrRendition};
use layer_ui::{
    ColorAction, ColorLibrary, ColorLibraryAction, MessageId, PaletteGridLayout, Panel,
    PanelScrollMeasurement, UiAction, selected_swatch,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{
    HdrSwatchTileSpec, PALETTES_OVERLAY_ROW_HEIGHT, PalettePanelRects, hdr_headroom,
    overlay_menu_rect, overlay_menu_row_rect, paint_flat_icon_button, paint_hdr_swatch_tile,
    paint_overlay_menu_frame, paint_overlay_menu_row, paint_palettes_info_row, palette_slot_at,
    palette_visible_rows,
};
use layer_ui_kit::components::controls::paint_palette_selector_button;
use layer_ui_kit::metrics::palettes::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelEventCtx, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, linear_srgb_from_rgb_color, rgb_hex,
};

const POLICY_HISTORY_EXPANDED_ROWS: usize = 4;

fn expand_history_key() -> u64 { hash_key((10u8, 0u64)) }
fn palette_selector_key() -> u64 { hash_key((11u8, 0u64)) }
fn info_row_key() -> u64 { hash_key((12u8, 0u64)) }
fn swatch_part_key(id: u64) -> u64 { hash_key((2u8, id)) }
fn chooser_item_key(id: u64) -> u64 { hash_key((13u8, id)) }

#[derive(Clone, Copy, Debug)]
struct GridGeom { viewport: Rect, pitch: f32, columns: usize, palette_id: u64, swatch_count: usize }

#[derive(Clone, Copy, Debug)]
struct PaletteDrag { palette_id: u64, swatch_id: u64, origin: [f32; 2], over_slot: usize, moved: bool, geom: GridGeom }

pub struct PalettesPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
    history_expanded: bool,
    selector_open: bool,
    show_detail: bool,
    drag: Option<PaletteDrag>,
    last_grid: Cell<Option<GridGeom>>,
    revision: u64,
}

impl PalettesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), history_expanded: false, selector_open: false, show_detail: true, drag: None, last_grid: Cell::new(None), revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.drag.is_some() }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    fn slot_at(scroll_y: f32, pos: [f32; 2], g: GridGeom) -> usize {
        palette_slot_at(g.viewport, g.pitch, g.columns, g.swatch_count, scroll_y, pos)
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, ctx: &PanelEventCtx<'_>) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                if let Some(PanelPart::Action { key, action }) = part {
                    if *key == expand_history_key() { self.history_expanded = !self.history_expanded; self.bump(); return Some(Update::consumed().with_rebuild()); }
                    if *key == palette_selector_key() { self.selector_open = !self.selector_open; self.bump(); return Some(Update::consumed().with_rebuild()); }
                    if *key == info_row_key() { self.show_detail = !self.show_detail; self.bump(); return Some(Update::consumed().with_rebuild()); }
                    if let UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id } } } = action && *key == chooser_item_key(*id) {
                        self.selector_open = false;
                        self.bump();
                        return Some(Update::intent(AppIntent::Ui(action.clone())).with_rebuild());
                    }
                    if let UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id } } } = action
                        && *key == swatch_part_key(*id)
                        && let Some(geom) = self.last_grid.get() && geom.swatch_count > 1
                    {
                        let slot = Self::slot_at(self.scroll.offset_y(), event.pos, geom);
                        self.drag = Some(PaletteDrag { palette_id: geom.palette_id, swatch_id: *id, origin: event.pos, over_slot: slot, moved: false, geom });
                        return Some(Update::consumed().with_capture());
                    }
                }
                if self.selector_open { self.selector_open = false; self.bump(); return Some(Update::consumed().with_rebuild()); }
                None
            }
            PointerPhase::Move => {
                let scroll_y = self.scroll.offset_y();
                let drag = self.drag.as_mut()?;
                if !drag.moved && (event.pos[0] - drag.origin[0]).hypot(event.pos[1] - drag.origin[1]) < DEFAULT_DRAG_SLOP {
                    return Some(Update::consumed());
                }
                drag.moved = true;
                let next_slot = Self::slot_at(scroll_y, event.pos, drag.geom);
                if next_slot != drag.over_slot {
                    drag.over_slot = next_slot;
                    self.bump();
                    return Some(Update::consumed().with_rebuild());
                }
                Some(Update::consumed())
            }
            PointerPhase::Up => {
                let drag = self.drag.take()?;
                self.bump();
                if drag.moved {
                    if let Some(action) = ctx.snapshot.and_then(|s| s.brush.color_library.preview_reorder(drag.palette_id, drag.swatch_id, drag.over_slot)).and_then(|p| p.action) {
                        return Some(Update::intent(AppIntent::Ui(UiAction::Color { action: ColorAction::Library { action } })).with_release().with_rebuild());
                    }
                    return Some(Update::consumed().with_release().with_rebuild());
                }
                Some(Update::intent(AppIntent::Ui(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: drag.swatch_id } } })).with_release())
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.drag.take().map(|_| { self.bump(); Update::consumed().with_release().with_rebuild() }),
        }
    }
}

impl PanelModule for PalettesPanel {
    fn panel(&self) -> Panel { Panel::Palettes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_LIBRARY.union(PanelDeps::BRUSH_COLORS).union(PanelDeps::HDR) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let pitch = PaletteGridLayout::new(ctx.inner_width.round() as i32).pitch as f32;
        let vp_h = (MEASURE_VISIBLE_ROWS * pitch - MEASURE_SWATCH_GAP).max(2.0 * pitch - MEASURE_SWATCH_GAP);
        let fixed = ctx.metrics.spacing.panel_inset * 2.0 + pitch + MEASURE_CHROME_EXTRA + ctx.metrics.control_height;
        (fixed + vp_h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: pitch }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
        let (loc, colors, library) = (&snapshot.settings.localization, &snapshot.brush.colors, &snapshot.brush.color_library);
        let grid = PaletteGridLayout::new((body.width - m.spacing.panel_inset * 2.0).max(MIN_INNER_WIDTH).round() as i32);
        let (cols, pitch, gap) = (grid.columns.max(1) as usize, grid.pitch as f32, PaletteGridLayout::GAP as f32);
        let hist_rows = if self.history_expanded { POLICY_HISTORY_EXPANDED_ROWS } else { 1 };
        let rects = PalettePanelRects::compute(body, hist_rows, pitch, gap, (grid.pitch - PaletteGridLayout::GAP).max(12) as f32, &m);
        let headroom = hdr_headroom(snapshot.is_float_document, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let cell_r = |ox: f32, oy: f32, idx: usize| { let c = grid.cell(idx); Rect::new(ox + c.x, oy + c.y, c.width, c.height) };
        let sep = |ctx: &mut PanelContentContext<'_>, sy: f32| ctx.separator(Rect::new(rects.x, sy, rects.inner_w, m.spacing.separator), CapySeparator::Border);

        let (exp_idx, mut hist_cursor) = (cols.saturating_sub(1), 0usize);
        for slot_idx in 0..(cols * hist_rows) {
            let r = cell_r(rects.x, rects.hist_y, slot_idx);
            if slot_idx == exp_idx {
                let exp_k = expand_history_key();
                let exp_st = ctx.interaction_for_action(exp_k, None).with(Interaction::SELECTED, self.history_expanded);
                let icon = if self.history_expanded { "pan-up-symbolic" } else { "pan-down-symbolic" };
                paint_flat_icon_button(&mut ctx.paint, ctx.theme, r, icon, m.icon.sm, exp_st);
                ctx.record(ElementKind::Button, r, Some(icon));
                ctx.push_action_hit(r, exp_k, UiAction::Color { action: ColorAction::Swap });
                continue;
            }
            if let Some(&color) = library.history.get(hist_cursor) {
                paint_hdr_tile_btn(ctx, r, hash_key((1u8, hist_cursor)), color, headroom, rendition, false, CursorIcon::Pointer, UiAction::Color { action: ColorAction::Definition { color } });
            } else {
                let spec = HdrSwatchTileSpec::tile(r, None, headroom, rendition, false, false, Interaction::default());
                paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
            }
            hist_cursor += 1;
        }
        sep(ctx, rects.sep1_y);

        let scroll_vp = rects.scroll_vp;
        let active_pal = library.palettes.iter().find(|p| p.id == library.active).or_else(|| library.palettes.first());
        let swatches = active_pal.map_or(&[][..], |p| p.swatches.as_slice());
        let sel_id = active_pal.and_then(|p| selected_swatch(p, colors.definition(), library.selected));
        let reorder = self.drag.filter(|d| d.moved).and_then(|d| library.preview_reorder(d.palette_id, d.swatch_id, d.over_slot)).map(|p| p.order);
        self.last_grid.set(active_pal.map(|p| GridGeom { viewport: scroll_vp, pitch, columns: cols, palette_id: p.id, swatch_count: swatches.len() }));
        let (total_cells, total_rows) = (swatches.len() + 1, (swatches.len() + 1).div_ceil(cols));
        let drag_cursor = if self.drag.is_some_and(|d| d.moved) { CursorIcon::Grabbing } else if swatches.len() > 1 { CursorIcon::Grab } else { CursorIcon::Pointer };
        ctx.with_scroll(scroll_vp, (total_rows as f32 * pitch).max(scroll_vp.height), |ctx, scope| {
            for row in palette_visible_rows(scope.offset_y, scroll_vp.height, pitch, total_rows) {
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= total_cells { break; }
                    let r = cell_r(scroll_vp.x, scroll_vp.y, idx);
                    if idx < swatches.len() {
                        let sw = reorder.as_ref().and_then(|o| o.get(idx).and_then(|&id| swatches.iter().find(|s| s.id == id))).unwrap_or(&swatches[idx]);
                        let act = UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: sw.id } } };
                        paint_hdr_tile_btn(ctx, r, swatch_part_key(sw.id), sw.color, headroom, rendition, sel_id == Some(sw.id), drag_cursor, act);
                    } else {
                        let (can_add, add_k) = (active_pal.is_some() && !colors.transparent(), hash_key(3u8));
                        let add_st = ctx.action_state(add_k, can_add);
                        paint_flat_icon_button(&mut ctx.paint, ctx.theme, r, "list-add-symbolic", m.icon.sm, add_st);
                        ctx.record(ElementKind::Button, r, Some("list-add-symbolic"));
                        if can_add && let Some(pal) = active_pal {
                            let def = colors.definition();
                            let store = ColorLibraryAction::Store { palette: pal.id, name: rgb_hex(def), color: def };
                            ctx.push_action_hit(r, add_k, UiAction::Color { action: ColorAction::Library { action: store } });
                        }
                    }
                }
            }
        });

        sep(ctx, rects.sep2_y);
        let pal_fb = loc.text(MessageId::COMMANDS_PALETTE);
        let pal_name = active_pal.map_or(pal_fb.as_ref(), |p| p.name.as_str());
        let sel_k = palette_selector_key();
        let sel_st = ctx.interaction_for_action(sel_k, None).with(Interaction::SELECTED, self.selector_open);
        let sel_l = paint_palette_selector_button(&mut ctx.paint, ctx.theme, rects.sel_r, pal_name, sel_st);
        ctx.record(ElementKind::MenuButton, rects.sel_r, Some(pal_name));
        ctx.record(ElementKind::TextRun, sel_l.text_rect, Some(pal_name));
        ctx.record(ElementKind::Icon, sel_l.chevron_rect, Some("pan-up-symbolic"));
        ctx.push_action_hit(rects.sel_r, sel_k, UiAction::Color { action: ColorAction::Swap });

        let sw_fb = loc.text(MessageId::COMMANDS_FOREGROUND_COLOR);
        let sw_name = active_pal.and_then(|p| sel_id.and_then(|id| p.swatches.iter().find(|s| s.id == id))).map_or(sw_fb.as_ref(), |s| s.name.as_str());
        let (detail, info_k) = (self.show_detail.then(|| ColorLibrary::color_detail(colors)), info_row_key());
        let info_st = ctx.interaction_for_action(info_k, None);
        paint_palettes_info_row(&mut ctx.paint, ctx.theme, rects.name_r, sw_name, detail.as_deref(), info_st);
        ctx.record(ElementKind::Button, rects.name_r, Some(sw_name));
        ctx.push_action_hit(rects.name_r, info_k, UiAction::Color { action: ColorAction::Swap });

        if self.selector_open && !library.palettes.is_empty() {
            let est = overlay_menu_rect(rects.x, rects.sel_r.y, rects.inner_w, PALETTES_OVERLAY_ROW_HEIGHT, library.palettes.len(), scroll_vp.height, m.spacing.sm);
            let menu_r = Rect::new(rects.x, (rects.sel_r.y - est.height - m.spacing.xs).max(rects.hist_y), rects.inner_w, est.height);
            paint_overlay_menu_frame(&mut ctx.paint, ctx.theme, menu_r);
            for (idx, pal) in library.palettes.iter().enumerate() {
                let Some(row_r) = overlay_menu_row_rect(menu_r, idx, PALETTES_OVERLAY_ROW_HEIGHT, m.spacing.sm, INFO_MIN_WIDTH) else { break };
                let (ck, active) = (chooser_item_key(pal.id), pal.id == library.active);
                let st = ctx.interaction_for_action(ck, None).with(Interaction::SELECTED, active);
                paint_overlay_menu_row(&mut ctx.paint, ctx.theme, row_r, &pal.name, active, st);
                ctx.record(ElementKind::ListRow, row_r, Some(&pal.name));
                ctx.push_action_hit(row_r, ck, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id: pal.id } } });
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, ctx).unwrap_or_else(|| {
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx })
            }),
            PanelEvent::Cancel => {
                if self.drag.take().is_some() { self.bump(); }
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Cancel)
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_hdr_tile_btn(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, color: RgbColor,
    headroom: f32, rendition: SdrRendition, selected: bool, cursor: CursorIcon, action: UiAction,
) {
    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
    let spec = HdrSwatchTileSpec::tile(rect, Some(linear_srgb_from_rgb_color(color)), headroom, rendition, selected, true, state);
    paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
    ctx.record(ElementKind::Button, rect, None);
    let _ = ctx.push_part_cursor(rect, cursor, PanelPart::Action { key, action });
}

#[cfg(test)]
mod tests {
    use ctk::{MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, ScrollAreaKey, WidgetId};
    use super::*;

    #[test]
    fn palettes_wires_expand_history_selector_and_info_hits() {
        let mut panel = PalettesPanel::new(ScrollAreaKey(2));
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        let mk = |key| PanelPart::Action { key, action: UiAction::Color { action: ColorAction::Swap } };
        assert!(panel.handle_pointer(&ev, Some(&mk(expand_history_key())), &pctx).is_some() && panel.history_expanded);
        assert!(panel.handle_pointer(&ev, Some(&mk(palette_selector_key())), &pctx).is_some() && panel.selector_open);
        assert!(panel.handle_pointer(&ev, Some(&mk(info_row_key())), &pctx).is_some() && !panel.show_detail);
    }
}
