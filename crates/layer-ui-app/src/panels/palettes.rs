use std::cell::Cell;
use accesskit::NodeId;

use ctk::{
    DEFAULT_DRAG_SLOP, ImeCursorState, InlineEditResult, Interaction, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::{RgbColor, hdr::SdrRendition};
use layer_ui::{
    ColorAction, ColorLibrary, ColorLibraryAction, ContextMenu, ContextMenuItem, MessageId, PaletteGridLayout, PaletteMenuTarget, Panel,
    PanelScrollMeasurement, UiAction, selected_swatch,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{
    PalettePanelRects, hdr_headroom, paint_flat_icon_button, paint_palette_add_tile, paint_palette_swatch_tile,
    paint_palettes_info_row, palette_slot_at, palette_visible_rows,
};
use layer_ui_kit::components::controls::paint_palette_selector_button;
use layer_ui_kit::metrics::palettes::*;
use super::text_input::PanelTextInput;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, linear_srgb_from_rgb_color, bind_context_menu, bind_panel_button, PanelButtonOptions, menu_choice, PanelPartKey,
};

const POLICY_HISTORY_EXPANDED_ROWS: usize = 4;

fn expand_history_key() -> u64 { hash_key((10u8, 0u64)) }
fn palette_selector_key() -> u64 { hash_key((11u8, 0u64)) }
fn info_row_key() -> u64 { hash_key((12u8, 0u64)) }
fn swatch_part_key(id: u64) -> u64 { hash_key((2u8, id)) }

#[derive(Clone, Copy, Debug)]
struct GridGeom { viewport: Rect, pitch: f32, columns: usize, palette_id: u64, swatch_count: usize }

#[derive(Clone, Copy, Debug)]
struct PaletteDrag { palette_id: u64, swatch_id: u64, origin: [f32; 2], over_slot: Option<usize>, moved: bool, geom: GridGeom }

struct NameEdit { input: PanelTextInput, color: RgbColor, swatch: Option<u64>, palette: u64, return_focus: NodeId }

struct PendingName { request: u64, id: u64, palette: u64, color: RgbColor, opener: NodeId, ack_floor: Option<u64> }

pub struct PalettesPanel {
    pub(crate) scroll: ScrollView,
    history_expanded: bool,
    drag: Option<PaletteDrag>,
    name: Option<NameEdit>,
    name_node: Cell<Option<(NodeId, Rect)>>,
    pending_name: Option<PendingName>,
    last_grid: Cell<Option<GridGeom>>,
    revision: u64,
}

impl PalettesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), history_expanded: false, drag: None, name: None, name_node: Cell::new(None), pending_name: None, last_grid: Cell::new(None), revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.drag.is_some() }
    pub(crate) fn rename_focus_node(&self) -> Option<NodeId> { self.name.as_ref().map(|n| n.input.node()) }
    pub(crate) fn arm_context_name(&mut self, request: u64, id: u64, ack_floor: u64) -> bool {
        let Some(pending) = self.pending_name.as_mut().filter(|p| p.request == request && p.id == id) else { return false; };
        pending.ack_floor = Some(ack_floor);
        true
    }
    fn finish_name(&mut self, commit: bool, restore_focus: bool) -> Update<AppIntent> {
        let Some(name) = self.name.take() else { return Update::ignored() };
        self.bump();
        let text = name.input.editor.committed_text();
        let update = if commit && !text.trim().is_empty() {
            let action = name.swatch.map_or_else(
                || ColorLibraryAction::NameCurrent { color: name.color, name: text.clone() },
                |id| ColorLibraryAction::Rename { id, name: text.clone() });
            Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })).with_rebuild().with_ime_changed()
        } else { Update::consumed().with_rebuild().with_ime_changed() };
        if restore_focus { update.with_focus(name.return_focus) } else { update }
    }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    fn slot_at(scroll_y: f32, pos: [f32; 2], g: GridGeom) -> usize {
        palette_slot_at(g.viewport, g.pitch, g.columns, g.swatch_count, scroll_y, pos)
    }

    fn activate_local(&mut self, key: u64, hit_rect: Rect, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        if key == expand_history_key() {
            self.history_expanded = !self.history_expanded;
            self.bump();
            return Update::consumed().with_rebuild();
        }
        if key != info_row_key() || self.name.is_some() { return Update::ignored(); }
        let Some(snap) = ctx.snapshot else { return Update::ignored() };
        let colors = &snap.brush.colors;
        if colors.transparent() { return Update::consumed(); }
        let library = &snap.brush.color_library;
        let color = colors.definition();
        let swatch = library.palettes.iter().find(|p| p.id == library.active).and_then(|p| selected_swatch(p, color, library.selected));
        let initial = library.selected_color_name(color, &snap.settings.localization);
        let Some((node, _)) = self.name_node.get() else { return Update::ignored(); };
        let input = PanelTextInput::new(&initial, info_row_key(), node, hit_rect, ctx.scale);
        self.name = Some(NameEdit { input, color, swatch, palette: library.active, return_focus: node });
        self.bump();
        Update::consumed().with_focus(node).with_rebuild().with_ime_changed()
    }

    fn open_swatch_menu(&mut self, part: Option<&PanelPart>, pos: [f32; 2], ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let Some(PanelPart::Action { key, action: UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id } } } }) = part else { return Update::ignored(); };
        if *key != swatch_part_key(*id) { return Update::ignored(); }
        let Some(snapshot) = ctx.snapshot else { return Update::ignored(); };
        let library = &snapshot.brush.color_library;
        let Some(swatch) = library.active_palette().swatches.iter().find(|s| s.id == *id) else { return Update::ignored(); };
        let mount = ctx.panel_mount;
        let base = crate::panel_ctx::panel_button_base_node(Panel::Palettes, &PanelPartKey::Action(*key)).unwrap();
        let opener = ctx.scoped_node(base);
        let (palette, color) = (library.active, swatch.color);
        let request = ctx.alloc_action_seq();
        let Ok(model) = library.context_menu(PaletteMenuTarget::Color { id: *id }, request, &snapshot.settings.localization) else { return Update::ignored(); };
        self.pending_name = Some(PendingName { request, id: *id, palette, color, opener, ack_floor: None });
        let mut update = Update::intent(AppIntent::OpenContextMenu { key: crate::AppPopupKey::ContextMenu(hash_key(("palette-swatch-menu", *id))), model,
            anchor: Rect::new(pos[0], pos[1], 1.0, 1.0), opener: Some((mount, Some(opener))) }).with_focus(opener);
        if self.drag.take().is_some() { self.bump(); update = update.with_release().with_rebuild(); }
        update
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, ctx: &PanelEventCtx<'_>) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                if matches!(part, Some(PanelPart::Local { key }) if *key == info_row_key()) {
                    if let Some(edit) = self.name.as_mut() {
                        edit.input.click(event.pos);
                        let node = edit.input.node();
                        self.bump();
                        return Some(Update::consumed().with_focus(node).with_rebuild().with_ime_changed());
                    }
                    return Some(Update::ignored());
                }
                if let Some(PanelPart::Action { key, action }) = part {
                    if let UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id } } } = action
                        && *key == swatch_part_key(*id)
                        && let Some(geom) = self.last_grid.get()
                    {
                        let slot = geom.viewport.contains(event.pos).then(|| Self::slot_at(self.scroll.offset_y(), event.pos, geom));
                        self.drag = Some(PaletteDrag { palette_id: geom.palette_id, swatch_id: *id, origin: event.pos, over_slot: slot, moved: false, geom });
                        return Some(Update::consumed().with_capture().with_long_press());
                    }
                }
                None
            }
            PointerPhase::Move => {
                let scroll_y = self.scroll.offset_y();
                let drag = self.drag.as_mut()?;
                if !drag.moved && (event.pos[0] - drag.origin[0]).hypot(event.pos[1] - drag.origin[1]) < DEFAULT_DRAG_SLOP {
                    return Some(Update::consumed());
                }
                drag.moved = true;
                let next_slot = drag.geom.viewport.contains(event.pos).then(|| Self::slot_at(scroll_y, event.pos, drag.geom));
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
                    if drag.geom.swatch_count > 1 && drag.geom.viewport.contains(event.pos) {
                        let slot = Self::slot_at(self.scroll.offset_y(), event.pos, drag.geom);
                        if let Some(action) = ctx.snapshot
                            .filter(|s| s.brush.color_library.active == drag.palette_id)
                            .and_then(|s| s.brush.color_library.preview_reorder(drag.palette_id, drag.swatch_id, slot))
                            .and_then(|p| p.action)
                        {
                            return Some(Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })).with_release().with_rebuild());
                        }
                    }
                    return Some(Update::consumed().with_release().with_rebuild());
                }
                if drag.geom.viewport.contains(event.pos) && ctx.snapshot.is_some_and(|s| s.brush.color_library.active == drag.palette_id) {
                    Some(Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: drag.swatch_id } } })).with_release())
                } else { Some(Update::consumed().with_release()) }
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.drag.take().map(|_| { self.bump(); Update::consumed().with_release().with_rebuild() }),
        }
    }
}

impl PanelModule for PalettesPanel {
    fn active_editor(&self, node: NodeId) -> Option<&ctk::InlineTextEditor> { self.name.as_ref()?.input.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.name.as_mut()?.input.ime_state() }


    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let grid = PaletteGridLayout::new(ctx.inner_width.round() as i32);
        let count = ctx.snapshot.brush.color_library.active_palette().swatches.len() + 1;
        let vp_h = grid.preferred_viewport_height(count) as f32;
        let pitch = grid.pitch as f32;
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
                let exp_st = ctx.interaction_for_part(&PanelPartKey::Local(exp_k), None).with(Interaction::SELECTED, self.history_expanded);
                let icon = if self.history_expanded { "pan-up-symbolic" } else { "pan-down-symbolic" };
                paint_flat_icon_button(&mut ctx.paint, ctx.theme, r, icon, m.icon.sm, exp_st);
                ctx.record(ElementKind::Button, r, Some(icon));
                let caption = loc.text(if self.history_expanded { MessageId::NATIVE_PALETTES_COLLAPSE_HISTORY } else { MessageId::NATIVE_PALETTES_EXPAND_HISTORY });
                bind_panel_button(ctx, r, exp_k, None, &caption, PanelButtonOptions { toggled: Some(self.history_expanded), ..Default::default() });
                continue;
            }
            if let Some(&color) = library.history.get(hist_cursor) {
                let label = if ctx.declares_a11y() { library.color_name(color, loc) } else { String::new() };
                paint_palette_tile_btn(ctx, r, hash_key((1u8, hist_cursor)), &label, color, headroom, rendition, false, CursorIcon::Pointer, UiAction::Color { action: ColorAction::Definition { color } });
            } else {
                paint_palette_swatch_tile(&mut ctx.paint, ctx.theme, r, None, headroom, rendition, false, Interaction::default());
            }
            hist_cursor += 1;
        }
        sep(ctx, rects.sep1_y);

        let scroll_vp = rects.scroll_vp;
        let active_pal = library.palettes.iter().find(|p| p.id == library.active).or_else(|| library.palettes.first());
        let swatches = active_pal.map_or(&[][..], |p| p.swatches.as_slice());
        let sel_id = active_pal.and_then(|p| selected_swatch(p, colors.definition(), library.selected));
        let reorder = self.drag.filter(|d| d.moved).and_then(|d| d.over_slot.and_then(|slot| library.preview_reorder(d.palette_id, d.swatch_id, slot))).map(|p| p.order);
        self.last_grid.set(active_pal.map(|p| GridGeom { viewport: scroll_vp, pitch, columns: cols, palette_id: p.id, swatch_count: swatches.len() }));
        let total_cells = swatches.len() + 1;
        let total_rows = grid.rows_for_cells(total_cells);
        let drag_cursor = if self.drag.is_some_and(|d| d.moved) { CursorIcon::Grabbing } else if swatches.len() > 1 { CursorIcon::Grab } else { CursorIcon::Pointer };
        ctx.with_scroll(scroll_vp, (grid.height_for_rows(total_rows) as f32).max(scroll_vp.height), |ctx, scope| {
            for row in palette_visible_rows(scope.offset_y, scroll_vp.height, pitch, total_rows) {
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= total_cells { break; }
                    let r = cell_r(scroll_vp.x, scroll_vp.y, idx);
                    if idx < swatches.len() {
                        let sw = reorder.as_ref().and_then(|o| o.get(idx).and_then(|&id| swatches.iter().find(|s| s.id == id))).unwrap_or(&swatches[idx]);
                        let act = UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: sw.id } } };
                        paint_palette_tile_btn(ctx, r, swatch_part_key(sw.id), &sw.name, sw.color, headroom, rendition, sel_id == Some(sw.id), drag_cursor, act);
                    } else {
                        let (can_add, add_k) = (active_pal.is_some() && !colors.transparent(), hash_key(3u8));
                        let add_st = ctx.action_state(add_k, can_add);
                        paint_palette_add_tile(&mut ctx.paint, ctx.theme, r, add_st);
                        ctx.record(ElementKind::Button, r, Some("layer-plus-symbolic"));
                        if can_add && let Some(pal) = active_pal {
                            let def = colors.definition();
                            let store = ColorLibraryAction::Store { palette: pal.id, name: library.color_name(def, loc), color: def };
                            bind_panel_button(ctx, r, add_k, UiAction::Color { action: ColorAction::Library { action: store } }, loc.text(MessageId::NATIVE_PALETTES_ADD_CURRENT).as_ref(), Default::default());
                        }
                    }
                }
            }
        });

        sep(ctx, rects.sep2_y);
        let pal_fb = loc.text(MessageId::COMMANDS_PALETTE);
        let pal_name = active_pal.map_or(pal_fb.as_ref(), |p| p.name.as_str());
        let sel_k = palette_selector_key();
        let sel_st = ctx.interaction_for_part(&PanelPartKey::Menu(sel_k), None);
        let sel_l = paint_palette_selector_button(&mut ctx.paint, ctx.theme, rects.sel_r, pal_name, sel_st);
        ctx.record(ElementKind::MenuButton, rects.sel_r, Some(pal_name));
        ctx.record(ElementKind::TextRun, sel_l.text_rect, Some(pal_name));
        ctx.record(ElementKind::Icon, sel_l.chevron_rect, Some("pan-up-symbolic"));
        let mut model = ContextMenu { title: pal_fb.to_string(), sections: vec![library.palettes.iter().map(|p| menu_choice(&p.name, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id: p.id } } }, p.id == library.active)).collect()] };
        if let Ok(commands) = library.context_menu(PaletteMenuTarget::Library, 0, loc) { model.sections.extend(commands.sections); }
        if let Some(palette) = active_pal && let Ok(commands) = library.context_menu(PaletteMenuTarget::Palette { id: palette.id }, 0, loc) {
            model.sections.push(vec![ContextMenuItem::submenu(&loc.text(MessageId::NATIVE_PALETTES_OPTIONS), commands.sections)]);
        }
        if !model.sections.is_empty() { bind_context_menu(ctx, rects.sel_r, sel_k, pal_name, model); }

        let sw_name = library.selected_color_name(colors.definition(), loc);
        let detail = ColorLibrary::color_detail(colors);
        if let Some(name) = &self.name {
            name.input.paint(ctx, rects.name_r, &sw_name);
        } else {
            let key = info_row_key();
            let enabled = !colors.transparent();
            let info_st = ctx.interaction_for_part(&PanelPartKey::Local(key), None).with(Interaction::DISABLED, !enabled);
            let (name_r, _) = paint_palettes_info_row(&mut ctx.paint, ctx.theme, rects.name_r, &sw_name, Some(&detail), info_st);
            ctx.record(ElementKind::TextRun, rects.name_r, Some(&sw_name));
            if let Some(name_r) = name_r {
                self.name_node.set(ctx.button_node(&PanelPartKey::Local(key)).map(|node| (node, name_r)));
                bind_panel_button(ctx, name_r, key, None, &sw_name, PanelButtonOptions { enabled, cursor: CursorIcon::Text, ..Default::default() });
            }
        }

    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, ctx).unwrap_or_else(|| {
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx })
            }),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. } => self.open_swatch_menu(part, pos, ctx),
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => self.open_swatch_menu(Some(part), [anchor.x + anchor.width * 0.5, anchor.y + anchor.height * 0.5], ctx),
            PanelEvent::Activate { key, hit_rect, ctx } => self.activate_local(key, hit_rect, ctx),
            PanelEvent::Key { key, focused, .. } if self.name.as_ref().is_some_and(|n| n.input.has_focus(focused)) && !matches!(key.keysym, ctk::text_edit::KEYSYM_TAB | ctk::text_edit::KEYSYM_ISO_LEFT_TAB) => {
                match self.name.as_mut().unwrap().input.editor.handle_key(key) {
                    InlineEditResult::Commit(_) => self.finish_name(true, true),
                    InlineEditResult::Cancel => self.finish_name(false, true),
                    InlineEditResult::Continue => { self.bump(); Update::consumed().with_rebuild().with_ime_changed() }
                }
            }
            PanelEvent::SetText { key, text } if key == info_row_key() && self.name.is_some() => {
                let input = &mut self.name.as_mut().unwrap().input;
                input.focus_gained();
                input.editor.set_text_and_select_end(text);
                let node = input.node();
                self.bump();
                Update::consumed().with_focus(node).with_rebuild().with_ime_changed()
            }
            PanelEvent::Ime(ime) if self.name.is_some() => {
                self.name.as_mut().unwrap().input.editor.apply_ime(ime);
                self.bump();
                Update::consumed().with_rebuild().with_ime_changed()
            }
            PanelEvent::FocusLost(node) if self.name.as_ref().is_some_and(|n| n.input.has_focus(Some(node))) => {
                let mut u = self.finish_name(true, false);
                u.consumed = false;
                u
            }
            PanelEvent::Reconcile { snapshot, scale } => {
                if let Some(name) = self.name.as_mut() { name.input.set_scale(scale); }
                let library = &snapshot.brush.color_library;
                let colors = &snapshot.brush.colors;
                if self.name.as_ref().is_some_and(|n| colors.transparent() || n.color != colors.definition() || n.palette != library.active
                    || n.swatch.is_some_and(|id| !library.active_palette().swatches.iter().any(|s| s.id == id && s.color == n.color))) {
                    self.name = None;
                    self.bump();
                }
                if self.pending_name.as_ref().is_some_and(|p| p.ack_floor.is_some_and(|seq| snapshot.acked_action_seq >= seq)) {
                    let pending = self.pending_name.take().unwrap();
                    if pending.palette == library.active && library.selected == Some(pending.id) && colors.definition() == pending.color
                        && let Some(swatch) = library.active_palette().swatches.iter().find(|s| s.id == pending.id && s.color == pending.color)
                        && let Some((node, rect)) = self.name_node.get()
                    {
                        let input = PanelTextInput::new(&swatch.name, info_row_key(), node, rect, scale);
                        self.name = Some(NameEdit { input, color: pending.color, swatch: Some(pending.id), palette: pending.palette, return_focus: pending.opener });
                        self.bump();
                    }
                }
                Update::ignored()
            }
            PanelEvent::Cancel => {
                self.pending_name = None;
                if self.drag.take().is_some() { self.bump(); }
                let mut u = self.finish_name(false, true);
                u.merge(dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Cancel));
                u
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_palette_tile_btn(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, label: &str, color: RgbColor,
    headroom: f32, rendition: SdrRendition, selected: bool, cursor: CursorIcon, action: UiAction,
) {
    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
    paint_palette_swatch_tile(&mut ctx.paint, ctx.theme, rect, Some(linear_srgb_from_rgb_color(color)), headroom, rendition, selected, state);
    ctx.record(ElementKind::Button, rect, None);
    let context_menu = matches!(&action, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id } } } if key == swatch_part_key(*id));
    bind_panel_button(ctx, rect, key, action, label, PanelButtonOptions { cursor, selected: Some(selected), context_menu, ..Default::default() });
}
