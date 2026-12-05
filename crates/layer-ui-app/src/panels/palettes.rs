use accesskit::NodeId;

use ctk::{
    DEFAULT_DRAG_SLOP, GestureArbiter, GestureDecision, ImeCursorState, Interaction, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::{RgbColor, hdr::SdrRendition};
use layer_ui::{
    ColorAction, ColorLibrary, ColorLibraryAction, MessageId, PaletteMenuTarget, Panel,
    UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{
    PalettePanelPaint, PalettePanelPaintSpec, PaletteCell, PaletteSwatchGeometry, hdr_headroom,
};
use layer_ui_kit::components::controls::paint_palette_selector_button;
use super::text_input::{EditEnd, PanelTextInput};

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelModule, PanelPart,
    dispatch_standard_panel_event, bind_context_menu, bind_button_target, PanelButtonOptions, PanelPartKey,
};

fn expand_history_key() -> u64 { hash_key((10u8, 0u64)) }
fn palette_selector_key() -> u64 { hash_key((11u8, 0u64)) }
pub(crate) fn info_row_key() -> u64 { hash_key((12u8, 0u64)) }

#[derive(Clone, Copy, Debug)]
struct PaletteDrag { palette_id: u64, swatch_id: u64, gesture: GestureArbiter, over_slot: Option<usize>, geom: PaletteSwatchGeometry }

impl PaletteDrag {
    fn moved(&self) -> bool { self.gesture.decision == GestureDecision::Drag }
}

fn swatch_use(library: &ColorLibrary, palette: u64, id: u64) -> Option<ColorLibraryAction> {
    library.active_swatch(palette, id).map(|swatch| ColorLibraryAction::Use { id: swatch.id })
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
    drag: Option<PaletteDrag>,
    name: Option<NameTarget>,
    editor: PanelTextInput,
    pending_name: Option<PendingName>,
    revision: u64,
}

impl PalettesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), history_expanded: false, drag: None, name: None, editor: PanelTextInput::new(info_row_key(), false), pending_name: None, revision: 0 }
    }
    pub(crate) fn rename_focus_node(&self) -> Option<NodeId> { self.editor.opened().then(|| self.editor.node()).flatten() }
    pub(crate) fn arm_context_name(&mut self, request: u64, id: u64, ack_floor: u64) -> bool {
        let Some(pending) = self.pending_name.as_mut().filter(|p| p.request == request && p.target.swatch == Some(id)) else { return false; };
        pending.ack_floor = Some(ack_floor);
        true
    }
    fn finish_name(&mut self, commit: bool, restore_focus: bool) -> Update<AppIntent> {
        let Some(name) = self.name.take() else { return Update::ignored() };
        let Some(editor) = self.editor.close() else { return Update::ignored(); };
        let text = editor.committed_text();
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

    fn activate_local(&mut self, part: &PanelPart, hit_rect: Rect, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        if matches!(part, PanelPart::LocalButton { key } if *key == expand_history_key()) {
            self.history_expanded = !self.history_expanded;
            self.bump();
            return Update::consumed().with_rebuild();
        }
        if let PanelPart::PaletteSwatch { palette, id, .. } = part {
            return ctx.snapshot.and_then(|s| swatch_use(&s.brush.color_library, *palette, *id))
                .map_or_else(Update::ignored, |action| Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } })));
        }
        let PanelPart::PaletteName { target } = part else { return Update::ignored() };
        let Some(snap) = ctx.snapshot.filter(|snap| target.live(snap)) else { return Update::ignored() };
        if self.name.is_some() { return Update::ignored(); }
        let initial = snap.brush.color_library.selected_color_name(target.color, &snap.settings.localization);
        let Some(node) = self.editor.begin(&initial, ctx.scale, Some(hit_rect)) else { return Update::ignored(); };
        self.name = Some(target.clone());
        Update::consumed().with_focus(node).with_rebuild().with_ime_changed()
    }

    fn open_swatch_menu(&mut self, part: Option<&PanelPart>, pos: [f32; 2], ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let Some(part @ PanelPart::PaletteSwatch { palette, id, .. }) = part else { return Update::ignored(); };
        let (palette, id) = (*palette, *id);
        let Some(snapshot) = ctx.snapshot else { return Update::ignored(); };
        let library = &snapshot.brush.color_library;
        let Some(swatch) = library.active_swatch(palette, id) else { return Update::ignored(); };
        let mount = ctx.panel_mount;
        let base = crate::panel_ctx::panel_button_base_node(Panel::Palettes, &part.key()).unwrap();
        let opener = ctx.scoped_node(base);
        let color = swatch.color;
        let request = ctx.alloc_action_seq();
        let Ok(model) = library.context_menu(PaletteMenuTarget::Color { id }, request, &snapshot.settings.localization) else { return Update::ignored(); };
        self.pending_name = Some(PendingName { request, target: NameTarget::new(snapshot, color, Some(id), opener), ack_floor: None });
        let key = crate::popup::PanelMenuKey::new(hash_key(("palette-swatch-menu", id)), Panel::Palettes, snapshot);
        let menu = crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), model.into());
        let mut update = Update::intent(menu.open(ctk::overlay::pointer_anchor(pos), Some((mount, Some(opener))))).with_focus(opener);
        if self.drag.take().is_some() { self.bump(); update = update.with_release().with_rebuild(); }
        update
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, ctx: &PanelEventCtx<'_>) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                if let Some(PanelPart::PaletteSwatch { palette: palette_id, id: swatch_id, geometry: geom }) = part {
                    let (palette_id, swatch_id, geom) = (*palette_id, *swatch_id, *geom);
                    if !ctx.snapshot.is_some_and(|s| s.brush.color_library.active_swatch(palette_id, swatch_id).is_some())
                    { return Some(Update::consumed()); }
                    let geom = geom.sampled(ctx.scroll_offsets);
                    let slot = geom.slot_at(event.pos);
                    self.drag = Some(PaletteDrag { palette_id, swatch_id, gesture: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP), over_slot: slot, geom });
                    return Some(Update::consumed().with_capture().with_long_press());
                }
                None
            }
            PointerPhase::Move => {
                let drag = self.drag.as_mut()?;
                if drag.gesture.arbitrate(event.pos, event.source, false, false, false, true) != GestureDecision::Drag {
                    return Some(Update::consumed());
                }
                let next_slot = drag.geom.slot_at(event.pos);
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
                let library = ctx.snapshot.map(|s| &s.brush.color_library);
                let action = if drag.moved() {
                    let library = library.filter(|library| library.active_swatch(drag.palette_id, drag.swatch_id).is_some());
                    (drag.geom.swatch_count > 1).then(|| drag.geom.slot_at(event.pos)).flatten()
                        .and_then(|slot| library?.preview_reorder(drag.palette_id, drag.swatch_id, slot)?.action)
                } else {
                    library.filter(|_| drag.geom.viewport.contains(event.pos)).and_then(|library| swatch_use(library, drag.palette_id, drag.swatch_id))
                };
                let mut update = if let Some(action) = action {
                    Update::intent(AppIntent::from(UiAction::Color { action: ColorAction::Library { action } }))
                } else { Update::consumed() }.with_release();
                if drag.moved() { update = update.with_rebuild(); }
                Some(update)
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.drag.take().map(|_| { self.bump(); Update::consumed().with_release().with_rebuild() }),
        }
    }
}

impl PanelModule for PalettesPanel {
    fn extra_revision(&self) -> u64 { self.revision.wrapping_add(self.editor.revision()) }
    fn has_extra_interaction(&self) -> bool { self.drag.is_some() }
    fn active_editor(&self, node: NodeId) -> Option<&ctk::InlineTextEditor> { self.editor.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.editor.ime_state() }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let snapshot = ctx.snapshot;
        let (loc, colors, library) = (&snapshot.settings.localization, &snapshot.brush.colors, &snapshot.brush.color_library);
        let sel_k = palette_selector_key();
        let sel_st = ctx.interaction_for_part(&PanelPartKey::Menu(sel_k), None);
        let Some(plan) = PalettePanelPaint::compute(&ctx.paint, ctx.theme, body, PalettePanelPaintSpec {
            library, colors, localizer: loc, expanded: self.history_expanded, selector_state: sel_st,
        }) else { return; };
        let rects = &plan.rects;
        let headroom = hdr_headroom(snapshot.is_float_document, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let display = (headroom, rendition);
        for (rect, cell) in plan.history_cells() {
            paint_palette_cell(ctx, rect, cell, display, CursorIcon::Pointer);
        }
        ctx.separator(rects.history_divider, CapySeparator::Border);

        let reorder = self.drag.filter(PaletteDrag::moved).and_then(|d| d.over_slot.and_then(|slot| library.preview_reorder(d.palette_id, d.swatch_id, slot))).map(|p| p.order);
        let drag_cursor = if self.drag.as_ref().is_some_and(PaletteDrag::moved) { CursorIcon::Grabbing }
            else if plan.palette.swatches.len() > 1 { CursorIcon::Grab } else { CursorIcon::Pointer };
        ctx.with_scroll(rects.scroll_vp, plan.scroll_height(), |ctx, scope| {
            for (rect, cell) in plan.saved_cells(scope, reorder.as_deref()) {
                paint_palette_cell(ctx, rect, cell, display, drag_cursor);
            }
        });

        ctx.separator(rects.scroll_divider, CapySeparator::Border);
        let pal_name = &plan.palette.name;
        let sel_l = paint_palette_selector_button(&mut ctx.paint, ctx.theme, rects.sel_r, pal_name, sel_st);
        ctx.record(ElementKind::MenuButton, rects.sel_r, Some(pal_name));
        ctx.record(ElementKind::TextRun, sel_l.text_rect, Some(pal_name));
        ctx.record(ElementKind::Icon, sel_l.chevron_rect, Some("pan-up-symbolic"));
        bind_context_menu(ctx, rects.sel_r, sel_k, pal_name, library.selector_menu(loc));

        let sw_name = &plan.name;
        rects.info.paint_detail(&mut ctx.paint, ctx.theme, &plan.detail);
        ctx.record(ElementKind::TextRun, rects.info.detail, Some(&plan.detail));
        if !self.editor.paint(ctx, rects.info.name, sw_name) {
            let key = info_row_key();
            let enabled = !colors.transparent();
            let info_st = ctx.interaction_for_part(&PanelPartKey::Local(key), None).with(Interaction::DISABLED, !enabled);
            let name_r = rects.info.name;
            rects.info.paint_name(&mut ctx.paint, ctx.theme, sw_name, info_st);
            ctx.record(ElementKind::TextRun, name_r, Some(sw_name));
            let node = ctx.button_node(&PanelPartKey::Local(key)).unwrap();
            let target = NameTarget::new(snapshot, colors.definition(), plan.selected, node);
            bind_button_target(ctx, name_r, PanelPart::PaletteName { target }, node, sw_name, PanelButtonOptions { enabled, cursor: CursorIcon::Text, ..Default::default() });
        }

    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        if let Some(edit) = self.editor.event(&event) {
            return match edit.end {
                EditEnd::Commit => self.finish_name(true, true),
                EditEnd::Cancel => self.finish_name(false, true),
                EditEnd::Blur => { let mut update = self.finish_name(true, false); update.consumed = false; update }
                EditEnd::Continue => edit.update,
            };
        }
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, ctx).unwrap_or_else(|| {
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx })
            }),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. } => self.open_swatch_menu(part, pos, ctx),
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => self.open_swatch_menu(Some(part), [anchor.x + anchor.width * 0.5, anchor.y + anchor.height * 0.5], ctx),
            PanelEvent::Activate { part, hit_rect, ctx } => self.activate_local(part, hit_rect, ctx),
            PanelEvent::Reconcile { snapshot, scale } => {
                self.editor.set_scale(scale);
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
            paint(Some(PanelPart::LocalButton { key: expand_history_key() }), &caption, PanelButtonOptions { toggled: Some(expanded), ..Default::default() });
        }
        PaletteCell::History { index, color } => {
            let label = if declares_a11y { library.color_name(color, loc) } else { String::new() };
            let part = PanelPart::Action { key: hash_key((1u8, index)), action: UiAction::Color { action: ColorAction::Definition { color } } };
            paint(Some(part), &label, PanelButtonOptions::default());
        }
        PaletteCell::Saved { palette, value, selected, geometry } => {
            let part = PanelPart::PaletteSwatch { palette, id: value.id, geometry };
            paint(Some(part), &value.name, PanelButtonOptions { selected: Some(selected), cursor: drag_cursor, context_menu: true, ..Default::default() });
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
