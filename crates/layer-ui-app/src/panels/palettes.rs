use std::cell::Cell;

use accesskit::NodeId;

use ctk::{
    GridEvent, GridHit, GridStep, ImeCursorState, Interaction, PointerEvent, PointerPhase,
    ScrollAreaKey, ScrollView, TextFieldEvent, Update, hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::{RgbColor, hdr::SdrRendition};
use layer_ui::{
    ColorAction, ColorLibrary, ColorLibraryAction, MessageId, PaletteMenuTarget, Panel,
    UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{
    PalettePanelPaint, PalettePanelPaintSpec, PaletteCell, PaletteSwatchGeometry,
};
use layer_ui_kit::components::controls::paint_panel_menu;
use super::text_input::PanelTextInput;

use crate::inventory::ElementKind;
use crate::property_nodes::PropertyTarget;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelModule, PanelPart,
    dispatch_standard_panel_event, bind_context_menu, bind_panel_button, bind_button_target, PanelButtonOptions, PanelPartKey,
};

fn expand_history_key() -> u64 { hash_key((10u8, 0u64)) }
fn search_key() -> u64 { hash_key("palette-search") }
fn local_node(ctx: &PanelEventCtx<'_>, key: u64) -> NodeId {
    ctx.scoped_node(crate::panel_ctx::panel_button_base_node(Panel::Palettes, &PanelPartKey::Local(key)).unwrap())
}
pub(crate) fn palette_selector_key() -> u64 { hash_key((11u8, 0u64)) }
pub(crate) fn info_row_key() -> u64 { hash_key((12u8, 0u64)) }

fn swatch_use(library: &ColorLibrary, palette: u64, id: u64) -> Option<ColorLibraryAction> {
    library.active_swatch(palette, id).map(|swatch| ColorLibraryAction::Use { id: swatch.id })
}

fn palette_keys(library: &ColorLibrary, palette: u64) -> Vec<u64> {
    library.palettes.iter().find(|p| p.id == palette).map(|p| p.swatches.iter().map(|s| s.id).collect()).unwrap_or_default()
}

fn palette_locate(mut geom: PaletteSwatchGeometry, count: usize, pos: [f32; 2], scroll_y: f32, arr: &ctk::Arrangement<u64>) -> GridHit<u64, ()> {
    (geom.built_offset, geom.swatch_count) = (scroll_y, count);
    if !geom.visible_grid().contains(pos) { return GridHit::Outside; }
    let Some(slot) = geom.slot_at(pos) else { return GridHit::Keep };
    let cell = geom.grid.cell(slot);
    let local = [pos[0] - geom.grid_rect.x, pos[1] - (geom.grid_rect.y - scroll_y)];
    if local[0] < cell.x || local[0] >= cell.x + cell.width || local[1] < cell.y || local[1] >= cell.y + cell.height {
        return GridHit::Keep;
    }
    if slot >= count { GridHit::Before(None) } else { GridHit::Before(arr.before_for_slot(slot)) }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NameTarget {
    color: RgbColor,
    swatch: Option<u64>,
    palette: u64,
    return_focus: NodeId,
    document_epoch: u64,
    drawing: Option<String>,
}
impl NameTarget {
    fn new(snapshot: &layer_ui::UiSnapshot, color: RgbColor, swatch: Option<u64>, return_focus: NodeId) -> Self {
        Self { color, swatch, palette: snapshot.brush.color_library.active, return_focus,
            document_epoch: snapshot.document.document_file.epoch,
            drawing: crate::popup::active_document_id_str(snapshot).map(str::to_owned) }
    }
    fn live(&self, snapshot: &layer_ui::UiSnapshot) -> bool {
        let (colors, library) = (&snapshot.brush.colors, &snapshot.brush.color_library);
        self.document_epoch == snapshot.document.document_file.epoch
            && self.drawing.as_deref() == crate::popup::active_document_id_str(snapshot)
            && !colors.transparent() && self.color == colors.definition() && self.palette == library.active
            && library.selected_color(self.color).map(|s| s.id) == self.swatch
    }
}
struct PendingName { request: u64, target: NameTarget, ack_floor: Option<u64> }

pub struct PalettesPanel {
    pub(crate) scroll: ScrollView,
    history_expanded: bool,
    drag: ctk::GridDrag<u64>,
    drag_palette: Option<u64>,
    live_geom: Cell<Option<PaletteSwatchGeometry>>,
    name: Option<NameTarget>,
    editor: PanelTextInput, search: PanelTextInput, last_query: String,
    pending_name: Option<PendingName>,
    revision: u64,
}

impl PalettesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), history_expanded: false, drag: ctk::GridDrag::new(), drag_palette: None, live_geom: Cell::new(None), name: None, editor: PanelTextInput::new(info_row_key(), ctk::TextFieldKind::Text), search: PanelTextInput::new(search_key(), ctk::TextFieldKind::Search), last_query: String::new(), pending_name: None, revision: 0 }
    }
    pub(crate) fn history_expanded(&self) -> bool { self.history_expanded }
    pub(crate) fn rename_focus_node(&self) -> Option<NodeId> { self.editor.opened().then(|| self.editor.node()).flatten() }
    pub(crate) fn arm_context_name(&mut self, request: u64, id: u64, ack_floor: u64) -> bool {
        let Some(pending) = self.pending_name.as_mut().filter(|p| p.request == request && p.target.swatch == Some(id)) else { return false; };
        pending.ack_floor = Some(ack_floor);
        true
    }
    fn finish_name(&mut self, commit: bool, restore_focus: bool) -> Update<AppIntent> {
        let Some(name) = self.name.take() else { return Update::ignored() };
        let Some(text) = self.editor.close() else { return Update::ignored(); };
        let update = if commit && !text.trim().is_empty() {
            let action = match name.swatch {
                Some(id) => ColorLibraryAction::Rename { id, name: text },
                None => ColorLibraryAction::NameCurrent { color: name.color, name: text },
            };
            Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })).with_rebuild().with_ime_changed()
        } else { Update::consumed().with_rebuild().with_ime_changed() };
        if restore_focus { update.with_focus(name.return_focus) } else { update }
    }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    fn end_search(&mut self) {
        if let Some(text) = self.search.close() { self.last_query = text; }
    }

    fn close_browser(&mut self, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        self.end_search();
        self.scroll.sync_offset(0., None);
        Update::consumed().with_rebuild().with_ime_changed().with_focus(local_node(ctx, palette_selector_key()))
    }

    fn activate_local(&mut self, part: &PanelPart, hit_rect: Rect, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        if matches!(part, PanelPart::LocalButton { key } if *key == palette_selector_key()) {
            if self.search.opened() { return self.close_browser(ctx); }
            let update = if self.name.is_some() { self.finish_name(true, false) } else { Update::consumed() };
            self.history_expanded = false;
            self.scroll.sync_offset(0., None);
            self.search.prepare_node(local_node(ctx, search_key()));
            let node = self.search.begin(&std::mem::take(&mut self.last_query), ctx.scale, None).unwrap();
            return update.with_rebuild().with_ime_changed().with_initial_text_focus(node);
        }
        if let PanelPart::PaletteChoice(id) = part {
            if !self.search.opened() || !ctx.live_snapshot.is_some_and(|s| s.brush.color_library.palettes.iter().any(|p| p.id == *id)) {
                return Update::ignored();
            }
            let mut update = self.close_browser(ctx);
            update.push_intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id: *id } } }));
            return update;
        }
        if matches!(part, PanelPart::LocalButton { key } if *key == expand_history_key()) {
            self.history_expanded = !self.history_expanded;
            self.bump();
            return Update::consumed().with_rebuild();
        }
        if let PanelPart::PaletteSwatch { palette, id, .. } = part {
            return ctx.live_snapshot.and_then(|s| swatch_use(&s.brush.color_library, *palette, *id))
                .map_or_else(Update::ignored, |action| Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })));
        }
        let PanelPart::PaletteName { target } = part else { return Update::ignored() };
        let Some(snap) = ctx.live_snapshot.filter(|snap| target.live(snap)) else { return Update::ignored() };
        if self.name.is_some() { return Update::ignored(); }
        let initial = snap.brush.color_library.selected_color_name(target.color, &snap.settings.localization);
        self.end_search();
        let Some(node) = self.editor.begin(&initial, ctx.scale, Some(hit_rect)) else { return Update::ignored(); };
        self.name = Some(target.clone());
        Update::consumed().with_focus(node).with_rebuild().with_ime_changed()
    }

    fn open_item_menu(&mut self, part: Option<&PanelPart>, pos: [f32; 2], now_ns: u64, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let (Some(part), Some(snapshot)) = (part, ctx.snapshot) else { return Update::ignored(); };
        let mount = ctx.panel_mount;
        let Some(node) = crate::panel_ctx::panel_button_base_node(Panel::Palettes, &part.key()) else { return Update::ignored(); };
        let opener = ctx.scoped_node(node);
        let library = &snapshot.brush.color_library;
        let request = ctx.alloc_action_seq();
        let target = match part {
            PanelPart::PaletteChoice(id) if self.search.opened() => PaletteMenuTarget::Palette { id: *id },
            PanelPart::PaletteSwatch { palette, id, .. } => {
                let Some(swatch) = library.active_swatch(*palette, *id) else { return Update::ignored(); };
                self.pending_name = Some(PendingName { request, target: NameTarget::new(snapshot, swatch.color, Some(*id), opener), ack_floor: None });
                PaletteMenuTarget::Color { id: *id }
            }
            _ => return Update::ignored(),
        };
        let Ok(model) = library.context_menu(target, request, &snapshot.settings.localization) else { return Update::ignored(); };
        let key = crate::popup::PanelMenuKey::new(part.key().token(), Panel::Palettes, snapshot);
        let menu = crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), model.into());
        let mut update = Update::intent(menu.open(ctk::overlay::pointer_anchor(pos), Some((mount, Some(opener))))).with_focus(opener);
        if matches!(part, PanelPart::PaletteChoice(_)) { update = update.with_release(); }
        if self.drag.cancel(now_ns) {
            self.bump();
            update = update.with_release().with_rebuild();
        }
        update
    }

    fn paint_browser(&self, ctx: &mut PanelContentContext<'_>, list: layer_ui_kit::components::panel_layout::ListPanelLayout,
        display: (f32, SdrRendition)) {
        use layer_ui_kit::components::charts::{paint_flat_icon_button, paint_palette_choice, palette_choice_rows};
        let (library, loc, m) = (&ctx.snapshot.brush.color_library, &ctx.snapshot.settings.localization, ctx.theme.metrics);
        let (search, add) = list.adjustment_fields(&m);
        let find = loc.text(MessageId::NATIVE_PALETTES_FIND);
        self.search.paint(ctx, search, &find, Some(&find));
        let key = hash_key("palette-library-add");
        let state = ctx.interaction_for_part(&PanelPartKey::Menu(key), None);
        paint_flat_icon_button(&mut ctx.paint, ctx.theme, add, "list-add-symbolic", m.icon.md, state);
        if let Ok(menu) = library.context_menu(PaletteMenuTarget::Library, 0, loc) {
            bind_context_menu(ctx, add, key, &loc.text(MessageId::NATIVE_PALETTES_NEW_IMPORT), layer_ui_kit::CapyMenu::Button, menu);
            ctx.parts.mark_icon_tip(&PanelPartKey::Menu(key));
        }
        let choices: Vec<_> = library.matching_palettes(self.search.text()).collect();
        if choices.is_empty() {
            ctx.text(list.empty_label(&m), &loc.text(MessageId::NATIVE_PALETTES_NO_MATCHES),
                layer_ui_kit::components::controls::TextRole::CaptionSecondary, ctk_scene::TextAlign::Center);
        }
        let rows = palette_choice_rows(choices.len(), &m);
        ctx.with_scroll(list.viewport, rows.height(), |ctx, scope| {
            let visible = rows.rows(-scope.offset_y, list.viewport.height);
            let motion = rows.animate(&mut ctx.paint, ("palettes", self.search.text()), choices.iter().map(|choice| choice.id), visible.clone(), m.motion.list());
            for index in visible {
                let choice = choices[index];
                let row = rows.row(list.content.width, index).translate(list.content.x, list.content.y);
                let row_scope = motion.row(index, row)
                    .begin(&mut ctx.paint, ctx.allocator, PropertyTarget::ListRow(ctx.panel_mount, hash_key(("palette", choice.id))));
                let part = PanelPart::PaletteChoice(choice.id);
                let node = ctx.button_node(&part.key()).unwrap();
                let selected = choice.id == library.active;
                let state = ctx.interaction_for_part(&part.key(), Some(node)).with(Interaction::SELECTED, selected);
                paint_palette_choice(&mut ctx.paint, ctx.theme, row, choice, display, state);
                ctx.record(ElementKind::ListRow, row, Some(&choice.name));
                let author = ctx.declares_a11y().then(|| format!("palette-choice-{}", choice.id));
                bind_button_target(ctx, row, part, node, &choice.name, PanelButtonOptions {
                    author_id: author.as_deref(), selected: Some(selected), context_menu: true, ..Default::default()
                });
                row_scope.end(&mut ctx.paint);
            }
        });
    }

    fn step_drag(&mut self, event: GridEvent<'_, u64>, palette: u64, keys: &[u64], geom: PaletteSwatchGeometry, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let ack = ctx.snapshot.map_or(0, |s| s.acked_action_seq);
        let scroll = if geom.outer_scroll { ctx.outer_scroll.as_deref_mut().unwrap_or(&mut self.scroll) } else { &mut self.scroll };
        let binding = ctx.scroll_bindings.get(&scroll.key()).copied().map(|mut b| { b.viewport_rect = geom.viewport; b });
        let stepped = self.drag.step(event, keys, ack, binding.map(|b| (scroll, b)), |pos, y, arr| palette_locate(geom, keys.len(), pos, y, arr));
        let step = stepped.intents_iter().next().cloned();
        let mut update = stepped.flat_map(|_| Update::consumed());
        if let Some(GridStep::Drop { moving, before, order }) = step && let Some(&id) = moving.first() {
            let seq = ctx.alloc_action_seq();
            self.drag.wait_for(order, seq);
            update.push_intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Reorder { palette, id, before } } }));
        }
        if update.rebuild { self.bump(); }
        update
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>) -> Option<Update<AppIntent>> {
        if self.drag.ghost().is_some() {
            let (palette, geom) = (self.drag_palette?, self.live_geom.get()?);
            let keys = ctx.snapshot.map(|s| palette_keys(&s.brush.color_library, palette)).unwrap_or_default();
            return Some(self.step_drag(GridEvent::Pointer(event), palette, &keys, geom, ctx));
        }
        if event.phase == PointerPhase::Down {
            if matches!(part, Some(PanelPart::PaletteChoice(_))) { return Some(Update::consumed().with_capture().with_long_press()); }
            let Some(PanelPart::PaletteSwatch { palette, id, geometry }) = part else { return None };
            let Some(live) = ctx.live_snapshot.filter(|s| s.brush.color_library.active_swatch(*palette, *id).is_some()) else { return Some(Update::consumed()) };
            let (geom, keys) = (geometry.sampled(ctx.scroll_offsets), palette_keys(&live.brush.color_library, *palette));
            self.live_geom.set(Some(geom));
            if matches!(event.gesture, Some(ctk::GestureIntent::Drag(_))) && keys.len() > 1 {
                if self.drag_palette != Some(*palette) { (self.drag, self.drag_palette) = (ctk::GridDrag::new(), Some(*palette)); }
                return Some(self.step_drag(GridEvent::Lift { key: *id, moving: vec![*id], grab: hit_rect, event }, *palette, &keys, geom, ctx));
            }
            return Some(ctk::button_pointer_update(event, Update::ignored).with_long_press());
        }
        let Some(PanelPart::PaletteSwatch { palette, id, geometry }) = part else { return None };
        let mut geom = self.live_geom.get().unwrap_or_else(|| geometry.sampled(ctx.scroll_offsets));
        Some(ctk::button_pointer_update(event, || {
            geom.built_offset = if geom.outer_scroll { ctx.outer_scroll.as_deref().map_or(geom.built_offset, ScrollView::presented_offset_y) } else { self.scroll.presented_offset_y() };
            ctx.snapshot.filter(|_| geom.visible_grid().contains(event.pos))
                .and_then(|s| swatch_use(&s.brush.color_library, *palette, *id))
                .map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })).with_rebuild())
        }))
    }
}

impl PanelModule for PalettesPanel {
    fn extra_revision(&self) -> u64 { self.revision.wrapping_add(self.editor.revision()).wrapping_add(self.search.revision()) }
    fn has_extra_interaction(&self) -> bool { self.drag.ghost().is_some() }
    fn active_editor(&self, node: NodeId) -> Option<&ctk::TextField> { self.editor.active_editor(node).or_else(|| self.search.active_editor(node)) }
    fn is_editing_part(&self, part: &PanelPart, node: NodeId) -> bool {
        matches!(part, PanelPart::Local { key } if self.editor.matches_active(*key, node) || self.search.matches_active(*key, node))
    }
    fn is_open_text_part(&self, part: &PanelPart) -> bool {
        matches!(part, PanelPart::Local { key } if self.editor.matches_open(*key) || self.search.matches_open(*key))
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.editor.ime_state().or_else(|| self.search.ime_state()) }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let snapshot = ctx.snapshot;
        let (loc, colors, library) = (&snapshot.settings.localization, &snapshot.brush.colors, &snapshot.brush.color_library);
        let sel_k = palette_selector_key();
        let sel_st = ctx.interaction_for_part(&PanelPartKey::Local(sel_k), None);
        let outer_scroll = ctx.paint.active_scroll();
        let Some(plan) = PalettePanelPaint::compute(&ctx.paint, ctx.theme, ctx.fixed_body(body), PalettePanelPaintSpec {
            library, colors, localizer: loc, expanded: self.history_expanded, selector_state: sel_st, unbounded_grid: outer_scroll.is_some(),
        }) else { return; };
        let rects = &plan.rects;
        let display = ctx.color_display();
        if self.search.opened() {
            self.paint_browser(ctx, rects.browser(&ctx.theme.metrics), display);
        } else {
            for (rect, cell) in plan.history_cells() {
                paint_palette_cell(ctx, rect, cell, display, CursorIcon::Default);
            }
            ctx.separator(rects.history_divider, CapySeparator::Border);

            let (active_drag, keys) = (self.drag_palette == Some(plan.palette.id), plan.palette.swatches.iter().map(|s| s.id).collect::<Vec<_>>());
            let reorder = active_drag.then(|| self.drag.order(&keys));
            let drag_cursor = if plan.palette.swatches.len() > 1 { ctk::CursorRole::Handle { lifted: active_drag && self.drag.ghost().is_some() }.icon() } else { CursorIcon::Default };
            let shift = ctx.theme.metrics.motion.list().shift;
            ctx.with_scroll(rects.scroll_vp, plan.scroll_height(), |ctx, scope| {
                let geom = outer_scroll.map_or_else(|| plan.swatch_geometry(scope), |o| plan.swatch_geometry(scope).in_outer_scroll(o.viewport, o.offset));
                let scroll_y = outer_scroll.map_or(scope.offset_y, |o| o.offset);
                self.live_geom.set(Some(geom));
                let landing = active_drag.then(|| self.drag.landing(ctx.paint.now_ns())).flatten();
                let mut deferred = None;
                for (mut rect, mut cell) in plan.saved_cells(scope, reorder.as_deref()) {
                    if let Some(outer) = outer_scroll && let PaletteCell::Saved { ref mut geometry, .. } = cell {
                        *geometry = geometry.in_outer_scroll(outer.viewport, outer.offset);
                    }
                    if let PaletteCell::Saved { palette, value, .. } = cell {
                        rect = self.drag.cell(&mut ctx.paint, ("palette-swatch", palette), value.id, rect, scroll_y, shift);
                        if active_drag && self.drag.is_lifted(value.id) { continue; }
                        if landing == Some(value.id) {
                            deferred = Some((rect, cell));
                            continue;
                        }
                    }
                    paint_palette_cell(ctx, rect, cell, display, drag_cursor);
                }
                if let Some((rect, cell)) = deferred {
                    paint_palette_cell(ctx, rect, cell, display, drag_cursor);
                }
            });
            if active_drag && let Some((id, ghost)) = self.drag.ghost() && let Some(v) = plan.palette.swatches.iter().find(|s| s.id == id) {
                PaletteCell::paint_ghost(&mut ctx.paint, ctx.theme, outer_scroll.map_or(ghost, |o| ghost.translate(0.0, o.offset)), v.color, display, plan.selected == Some(v.id));
            }
        }

        ctx.separator(rects.scroll_divider, CapySeparator::Border);
        let pal_name = &plan.palette.name;
        ctx.with_inventory(|paint, theme, record| paint_panel_menu(paint, theme, layer_ui_kit::CapyMenuButton::PaletteSelector, rects.sel_r, None, pal_name, sel_st, record));
        bind_panel_button(ctx, rects.sel_r, sel_k, None, pal_name, PanelButtonOptions {
            author_id: Some("palette-chooser"), toggled: Some(self.search.opened()), ..Default::default()
        });

        let sw_name = &plan.name;
        let detail = rects.info.paint_detail(&mut ctx.paint, ctx.theme, &plan.detail);
        ctx.record(ElementKind::TextRun, detail, Some(&plan.detail));
        if !self.editor.paint(ctx, rects.info.name, sw_name, None) {
            let key = info_row_key();
            let enabled = !colors.transparent();
            let info_st = ctx.interaction_for_part(&PanelPartKey::Local(key), None).with(Interaction::DISABLED, !enabled);
            let name_r = rects.info.name;
            let text = rects.info.paint_name(&mut ctx.paint, ctx.theme, sw_name, info_st);
            ctx.record(ElementKind::TextRun, text, Some(sw_name));
            let node = ctx.button_node(&PanelPartKey::Local(key)).unwrap();
            let target = NameTarget::new(snapshot, colors.definition(), plan.selected, node);
            bind_button_target(ctx, name_r, PanelPart::PaletteName { target }, node, sw_name, PanelButtonOptions { enabled, cursor: Some(CursorIcon::Text), ..Default::default() });
        }

    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        if let Some(edit) = self.search.event(&event) {
            return edit.flat_map(|edited| match (edited, &event) {
                (TextFieldEvent::Cancelled, PanelEvent::Key { ctx, .. }) => self.close_browser(ctx),
                (TextFieldEvent::Edited(_), _) => { self.scroll.sync_offset(0., None); Update::ignored() }
                _ => Update::ignored(),
            });
        }
        if let PanelEvent::Key { key, ctx, .. } = &event && self.search.opened() && key.keysym == ctk::text_edit::KEYSYM_ESCAPE {
            return self.close_browser(ctx);
        }
        if let Some(edit) = self.editor.event(&event) {
            return edit.flat_map(|edited| match edited {
                TextFieldEvent::Submitted(_) => self.finish_name(true, true),
                TextFieldEvent::Cancelled => self.finish_name(false, true),
                TextFieldEvent::Blurred(_) => { let mut update = self.finish_name(true, false); update.consumed = false; update }
                TextFieldEvent::Edited(_) => Update::ignored(),
            });
        }
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, hit_rect, ctx).unwrap_or_else(|| {
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx })
            }),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, now_ns, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, now_ns, .. }, part, ctx, .. } => self.open_item_menu(part, pos, now_ns, ctx),
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => self.open_item_menu(Some(part), [anchor.x + anchor.width * 0.5, anchor.y + anchor.height * 0.5], 0, ctx),
            PanelEvent::Activate { part, hit_rect, ctx } => self.activate_local(part, hit_rect, ctx),
            PanelEvent::Reconcile { snapshot, scale } => {
                self.editor.set_scale(scale);
                self.search.set_scale(scale);
                if let Some(p) = self.drag_palette {
                    if p != snapshot.brush.color_library.active {
                        (self.drag, self.drag_palette) = (ctk::GridDrag::new(), None);
                        self.bump();
                    } else if self.drag.sync(&palette_keys(&snapshot.brush.color_library, p), snapshot.acked_action_seq, None) {
                        self.bump();
                    }
                }
                if self.name.as_ref().is_some_and(|target| !target.live(snapshot)) {
                    self.name = None;
                    self.editor.close();
                }
                if self.pending_name.as_ref().is_some_and(|p| p.ack_floor.is_some_and(|seq| snapshot.acked_action_seq >= seq)) {
                    let pending = self.pending_name.take().unwrap();
                    let library = &snapshot.brush.color_library;
                    if pending.target.live(snapshot) && library.selected == pending.target.swatch
                        && let Some(swatch) = pending.target.swatch.and_then(|id| library.active_swatch(pending.target.palette, id))
                        && self.editor.node().is_some()
                    {
                        self.editor.begin(&swatch.name, scale, None);
                        self.name = Some(pending.target);
                    }
                }
                Update::ignored()
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}

fn paint_palette_cell(
    ctx: &mut PanelContentContext<'_>, rect: Rect, cell: PaletteCell<'_>, display: (f32, SdrRendition), drag_cursor: CursorIcon,
) {
    let snapshot = ctx.snapshot;
    let (loc, colors, library) = (&snapshot.settings.localization, &snapshot.brush.colors, &snapshot.brush.color_library);
    let declares_a11y = ctx.declares_a11y();
    let mut paint = |part: Option<PanelPart>, label: &str, options: PanelButtonOptions<'_>| {
        let state = part.as_ref().map_or_else(|| if matches!(cell, PaletteCell::Add { .. }) { Interaction::DISABLED } else { Interaction::default() },
            |part| ctx.interaction_for(part, None));
        cell.paint(&mut ctx.paint, ctx.theme, rect, display, state);
        if !matches!(cell, PaletteCell::Empty) { ctx.record(ElementKind::Button, rect, cell.icon()); }
        if let Some(part) = part {
            let node = ctx.button_node(&part.key()).unwrap();
            bind_button_target(ctx, rect, part, node, label, options);
        }
    };
    match cell {
        PaletteCell::Expand { expanded } => {
            let caption = loc.text(if expanded { MessageId::NATIVE_PALETTES_COLLAPSE_HISTORY } else { MessageId::NATIVE_PALETTES_EXPAND_HISTORY });
            paint(Some(PanelPart::LocalButton { key: expand_history_key() }), &caption, PanelButtonOptions { toggled: Some(expanded), icon_only: true, ..Default::default() });
        }
        PaletteCell::History { index, color } => {
            let label = if declares_a11y { library.color_name(color, loc) } else { String::new() };
            let part = PanelPart::Action { key: hash_key((1u8, index)), action: UiAction::Color { action: ColorAction::Definition { color } } };
            paint(Some(part), &label, PanelButtonOptions::default());
        }
        PaletteCell::Saved { palette, value, selected, geometry } => {
            let part = PanelPart::PaletteSwatch { palette, id: value.id, geometry };
            paint(Some(part), &value.name, PanelButtonOptions { selected: Some(selected), cursor: Some(drag_cursor), context_menu: true, ..Default::default() });
        }
        PaletteCell::Add { palette } if !colors.transparent() => {
            let color = colors.definition();
            let action = ColorLibraryAction::Store { palette, name: library.color_name(color, loc), color };
            let part = PanelPart::Action { key: hash_key(3u8), action: UiAction::Color { action: ColorAction::Library { action } } };
            paint(Some(part), &loc.text(MessageId::NATIVE_PALETTES_ADD_CURRENT), PanelButtonOptions::default());
        }
        PaletteCell::Add { .. } | PaletteCell::Empty => paint(None, "", PanelButtonOptions::default()),
    }
}
