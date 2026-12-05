use ctk::a11y::labeled_button;
use ctk::widget::slider::slider_thumb_offset;
use ctk::{
    Checkbox, Effect, ImeCursorState, Interaction, PointerEvent,
    PointerPhase, SegmentedItem, SliderCatalog, SliderGroup, Update, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TransformId};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    Axis, ColorSlot, ContactPhase, Localizer, MessageId, Panel, PanelScrollMeasurement, PhoneAction, ToolOption,
    ToolOptionsStyle, ToolbarContext, ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot,
    tool_options_layout, tool_setting_icon,
};
use layer_ui_kit::components::brush_slider::{
    BrushSliderEvent, BrushSliderGeometry, BrushSliderPreviewSpec, BrushSliderState,
    BrushWedgeSlider, bookmark_values_for, paint_brush_slider_preview, slider_bookmarks_for,
    toolbar_binding_value,
};
use layer_ui_kit::components::controls::{
    ToolbarColorPairSpec, ToolbarTileStyledSpec, is_toolbar_tile_drawer_open,
    paint_segmented_entries, paint_toolbar_color_pair,
    paint_toolbar_divider, paint_toolbar_option_checklist, paint_toolbar_option_compact_number,
    paint_toolbar_option_slider, paint_toolbar_tile_styled, tool_options_slot_sizes,
    toolbar_control_label, toolbar_control_tooltip, toolbar_open_drawer_edge,
    toolbar_option_numeric_layout,
};
use layer_ui_kit::components::number_row::paint_numeric_readout;
use layer_ui_kit::components::surface::grip_dots;
use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;
use layer_ui_kit::metrics::toolbar::*;
use layer_ui_kit::{CapyCheckbox, CapySlider, bounds_to_rect};

use crate::SliderId;
use crate::a11y::{panel_slug, slider_input_node_id, slider_node_id, toolbar_tile_node_id};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelDeps, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, PanelPartKey,
    dispatch_standard_panel_event, handle_slider_group_pointer,
    handle_menu_pointer, paint_context_menu_button, tool_choice_menu, bind_panel_button, PanelButtonOptions,
    srgb_from_rgb_color,
};
use crate::targets::A11yBinding;

pub const TOOLBAR_DEPS: PanelDeps = PanelDeps::COMMANDS
    .union(PanelDeps::BRUSH_STATE)
    .union(PanelDeps::BRUSH_COLORS)
    .union(PanelDeps::BRUSH_TOOL_SETTINGS)
    .union(PanelDeps::BRUSH_TOOL_OPTIONS);

#[derive(Clone, Debug)]
struct ActiveBrushTile {
    slider_id: SliderId,
    tx: TransformId,
    track: Rect,
    vertical: bool,
    control: ToolbarControl,
    context: ToolbarContext,
}

pub struct ToolbarPanel {
    panel: Panel,
    pub(crate) sliders: AppSliderGroup,
    controls: NumericPanelControls,
    brush_slider: BrushSliderState,
    active_brush_tile: Option<ActiveBrushTile>,
    preview_serial: u64,
    pressed_tile: Option<(u32, Rect)>,
    extra_rev: u64,
}

impl ToolbarPanel {
    pub fn new(panel: Panel) -> Self {
        let sliders = SliderGroup::with_filter(|id| {
            matches!(
                id,
                SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
            )
        });
        Self {
            panel,
            sliders,
            controls: NumericPanelControls::new(panel),
            brush_slider: BrushSliderState::new(),
            active_brush_tile: None,
            preview_serial: 0,
            pressed_tile: None,
            extra_rev: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.extra_rev.wrapping_add(self.controls.revision) }

    pub(crate) fn preview_generation(&self, mount: ctk::MountId) -> u64 {
        hash_key((mount, self.preview_serial))
    }

    pub(crate) fn has_brush_contact(&self) -> bool { self.active_brush_tile.is_some() }

    pub(crate) fn invalidate_brush_context(&mut self) -> (bool, Option<TransformId>) {
        let tx = self.active_brush_tile.take().map(|drag| drag.tx);
        let had_preview = self.brush_slider.shows_preview();
        self.brush_slider.cancel();
        let changed = self.sliders.discard_optimistic_where(|id| matches!(id, SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_)));
        let changed = changed || had_preview || tx.is_some();
        if changed { self.bump_rev(); }
        (changed, tx)
    }

    pub(crate) fn dismiss_preview(&mut self) -> bool {
        let changed = self.brush_slider.dismiss_preview();
        if changed { self.bump_rev(); }
        changed
    }

    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.brush_slider.is_dragging() || self.pressed_tile.is_some() || self.controls.state.has_active_drag()
    }

    pub(crate) fn is_editing(&self) -> bool { self.controls.state.is_editing() }
    pub(crate) fn has_ime_preedit(&self) -> bool { self.controls.state.has_ime_preedit() }
    pub(crate) fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }
    fn bump_rev(&mut self) { self.extra_rev = self.extra_rev.wrapping_add(1); }

    fn brush_action(control: ToolbarControl, context: ToolbarContext, value: f32) -> UiAction {
        UiAction::ToolbarEdit { context, action: Box::new(control.slider().expect("mounted slider").action(value)) }
    }
    fn brush_contact(control: ToolbarControl, phase: ContactPhase) -> AppIntent {
        AppIntent::Ui(UiAction::Phone { action: PhoneAction::Slider { control, phase } })
    }


}

impl PanelModule for ToolbarPanel {
    fn panel(&self) -> Panel { self.panel }
    fn deps(&self) -> PanelDeps { TOOLBAR_DEPS }

    fn measure(&self, _ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (DEFAULT_MEASURE_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.controls.scope(ctx);
        let (Some(layout), Some(group)) = (ctx.layout, ctx.group) else { return };
        let Some(tile_layout) = &group.tiles else { return };
        let Ok(config) = layout.panel(group.active) else { return };
        let pres = tile_layout.presentation;
        let (radius, icon_sz, has_grip) = (pres.tile_corner_radius, pres.tile_icon_size as f32, tile_layout.grip.is_some());
        let cust = &ctx.snapshot.customization;
        let drawer_edge = toolbar_open_drawer_edge(
            cust.drawer.as_ref(), &cust.column_drawers, group.active, group.axis, group.bounds, body,
        );
        let mut tiles = Vec::new();
        let mut preview_target = None;

        for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
            let r = Rect::new(body.x + tb.x, body.y + tb.y, tb.width, tb.height);
            if r.is_empty() { continue; }
            if tile.control == ToolbarControl::Divider {
                paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, group.axis == Axis::Vertical);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                if let Some(m_r) = self.paint_tool_options(ctx, group.active, tile.id, style, group.axis, r) {
                    tiles.push((m_r, tile.id, tile.control));
                }
                continue;
            }
            if let Some(binding) = tile.control.slider() {
                let (value, fill, geom) = paint_brush_wedge_tile(
                    ctx, tile.id, binding, group.axis, pres.tile_style, tile.slider_style, has_grip, r,
                );
                if self.brush_slider.preview_tile() == Some(tile.id) {
                    preview_target = Some((tile.id, tile.control, binding, value, geom.thumb_rect_at(fill), body, r));
                }
                continue;
            }
            let cmd = match tile.control {
                ToolbarControl::Command { command } => ctx.snapshot.commands.iter().find(|c| c.id == command),
                _ => None,
            };
            let selected = match tile.control {
                ToolbarControl::Brush { id } => ctx.snapshot.brush.brush.preset == id,
                _ => cmd.is_some_and(|c| c.selected),
            };
            let disabled = cmd.is_some_and(|c| !c.enabled);
            let tile_drawer_edge = drawer_edge.filter(|_| {
                is_toolbar_tile_drawer_open(cust.drawer.as_ref(), &cust.column_drawers, group.active, tile.id)
            });
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(group.active, tile.id));
            let state = ctx.interaction_for(&part, Some(tile_node))
                .with(Interaction::SELECTED, selected)
                .with(Interaction::DISABLED, disabled);
            if tile.control == ToolbarControl::Color {
                let colors = &ctx.snapshot.brush.colors;
                let sw_r = paint_toolbar_color_pair(&mut ctx.paint, ctx.theme, ToolbarColorPairSpec {
                    rect: r, radius, icon_size: icon_sz, state, drawer_edge: tile_drawer_edge,
                    foreground: srgb_from_rgb_color(colors.foreground),
                    background: srgb_from_rgb_color(colors.background),
                    background_active: colors.slot == ColorSlot::Background,
                });
                ctx.record(ElementKind::Button, r, Some("color"));
                ctx.record(ElementKind::CustomDrawing, sw_r, None);
            } else {
                let icon = tile.control.icon();
                let label_text = (pres.tile_label_lines > 0).then(|| {
                    toolbar_tile_label(tile.control, ctx.snapshot, &ctx.snapshot.settings.localization)
                });
                let (icon_r, badge_r, label_r) = paint_toolbar_tile_styled(&mut ctx.paint, ctx.theme, ToolbarTileStyledSpec {
                    rect: r, radius, icon, icon_size: icon_sz, state,
                    has_variants: tile.control.has_variants(), drawer_edge: tile_drawer_edge,
                    label: label_text.as_deref(), label_lines: pres.tile_label_lines, label_bold: pres.tile_label_bold,
                });
                ctx.record(ElementKind::Button, r, Some(icon));
                ctx.record(ElementKind::Icon, icon_r, Some(icon));
                if let Some(lr) = label_r {
                    ctx.record(ElementKind::TextRun, lr, label_text.as_deref());
                }
                if let Some(tri_r) = badge_r {
                    ctx.record(ElementKind::Icon, tri_r, Some("layer-tool-group-symbolic"));
                }
            }
            if ctx.interactive() && (!disabled || tile.control.has_variants()) {
                ctx.push_part_cursor(r, CursorIcon::Pointer, part);
                tiles.push((r, tile.id, tile.control));
            }
        }

        let (snapshot, slug) = (ctx.snapshot, panel_slug(group.active));
        for (rect, tile_id, control) in tiles {
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(group.active, tile_id));
            ctx.bind_a11y(tile_node, A11yBinding::ToolbarTile { panel: group.active, tile_id });
            ctx.declare(None, tile_node, || {
                labeled_button(format!("tile-{slug}-{tile_id}"), toolbar_tile_label(control, snapshot, &snapshot.settings.localization), rect)
            });
        }
        if let Some(grip) = tile_layout.grip {
            let gr = Rect::new(body.x + grip.x, body.y + grip.y, grip.width, grip.height);
            if !gr.is_empty() {
                grip_dots(&mut ctx.paint, ctx.theme, gr, group.axis == Axis::Vertical);
                let part = PanelPart::TileGrip { group: group.id, panel: group.active, tx: ctx.paint.transform };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
        if let Some((tile_id, control, binding, value, handle_rect, strip_rect, opener)) = preview_target {
            let generation = self.preview_generation(ctx.panel_mount);
            paint_preview_overlay(ctx, tile_id, control, binding, pres.tile_style, group.axis, value, handle_rect, strip_rect, opener, generation);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) = self.controls.pointer(&mut self.sliders, event, part, hit_rect, ctx) { return upd; }
                let mut combined = if event.phase == PointerPhase::Down {
                    self.controls.blur(&mut self.sliders, || ctx.alloc_action_seq())
                } else { Update::ignored() };
                let slider_update = self.handle_brush_slider_pointer(event, part, hit_rect, ctx)
                    .or_else(|| handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx));
                if let Some(mut u) = slider_update {
                    if event.phase == PointerPhase::Down && let Some(PanelPart::Slider { id, .. }) = part {
                        u.push_focus(self.controls.slider_node(id));
                    }
                    combined.merge(u);
                } else if let Some(u) = self.handle_tile_pointer(event, part, hit_rect) {
                    combined.merge(u);
                } else if matches!(part, Some(PanelPart::Local { key: BRUSH_PREVIEW_KEY })) {
                    combined.merge(Update::consumed());
                } else {
                    combined.merge(handle_menu_pointer(event, part, hit_rect, ctx).unwrap_or_else(Update::ignored));
                }
                combined
            }
            PanelEvent::Activate { key, ctx, .. } => {
                let Some(tile) = ctx.snapshot.and_then(|snap| snap.layout.workspace.layout.panel(self.panel).ok())
                    .and_then(|panel| panel.tiles().iter().find(|tile| tile.control.slider().is_some() && brush_cap_key(tile.id) == key))
                else { return Update::ignored() };
                self.brush_slider.open_preview(tile.id);
                self.preview_serial = self.preview_serial.wrapping_add(1);
                self.bump_rev();
                Update::consumed().with_rebuild()
            }
            PanelEvent::Key { key, focused, ctx } => self.controls.key(&mut self.sliders, key, focused, ctx),
            PanelEvent::Ime(ime) => self.controls.ime(&mut self.sliders, ime),
            PanelEvent::FocusLost(node) => self.controls.focus_lost(&mut self.sliders, node),
            PanelEvent::Scroll { delta, modifiers, part } => self.controls.wheel(&mut self.sliders, delta, modifiers, part).unwrap_or_else(Update::ignored),
            PanelEvent::Cancel => {
                self.pressed_tile = None;
                let active = self.active_brush_tile.take();
                let had_preview = self.brush_slider.shows_preview();
                let mut u = self.controls.cancel(&mut self.sliders);
                u.merge(dispatch_standard_panel_event(None, Some(&mut self.sliders), PanelEvent::Cancel));
                if let BrushSliderEvent::Cancelled { origin_value } = self.brush_slider.cancel() {
                    if let Some(active) = active {
                        u.merge(self.sliders.set_value(active.slider_id, origin_value, Some(0), Self::brush_contact(active.control, ContactPhase::Cancel)));
                        u.push_effect(Effect::ClearOverride(active.tx));
                    }
                    u = u.with_release().with_rebuild();
                }
                if had_preview {
                    self.bump_rev();
                    u = u.with_rebuild();
                }
                u
            }
            other => dispatch_standard_panel_event(None, Some(&mut self.sliders), other),
        }
    }
}

impl ToolbarPanel {
    fn paint_option_readout(
        &self, ctx: &mut PanelContentContext<'_>, id: &SliderId, numeric: &layer_ui::NumericControl,
        value: f32, rect: Rect, text: &str,
    ) {
        let node = ctx.scoped_node(slider_input_node_id(ctx.panel, id));
        let part = PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value };
        let state = ctx.interaction_for(&part, Some(node));
        let geometry = self.controls.state.editing_geometry(id);
        if geometry.is_some() || state.is_focus_visible() {
            paint_numeric_readout(&mut ctx.paint, ctx.theme, rect, if geometry.is_some() { text } else { "" }, state,
                geometry.as_ref().map(|(g, _)| g), geometry.as_ref().is_some_and(|(_, inv)| *inv));
        }
        ctx.bind_numeric_readout(node, part, rect, geometry.is_some());
    }

    fn paint_tool_options(
        &self, ctx: &mut PanelContentContext<'_>, panel: Panel, tile_id: u32,
        style: ToolOptionsStyle, axis: Axis, rect: Rect,
    ) -> Option<Rect> {
        let (options, m) = (&ctx.snapshot.brush.tool_options, ctx.theme.metrics);
        let (tile_size, vertical) = (m.tile_size, axis == Axis::Vertical);
        let btn_sz = if vertical { [rect.width.min(tile_size), tile_size] } else { [tile_size, rect.height.min(tile_size)] };
        let sizes = tool_options_slot_sizes(options, style, axis, rect, tile_size);
        let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, m.spacing.sm);
        let slot_r = |r: Rect, min_h: f32| Rect::new(r.x, r.y + m.spacing.sm, r.width, (r.height - m.spacing.lg).max(min_h));

        for (opt_idx, (opt, slot)) in options.iter().zip(fitted.fields.iter()).enumerate() {
            let Some(bounds) = slot else { continue };
            let r = bounds_to_rect(*bounds).translate(rect.x, rect.y);
            match opt {
                ToolOption::Numeric(setting) => {
                    let slider_id = SliderId::ToolSetting(setting.id);
                    let value = ctx.slider_value(&slider_id, setting.value);
                    let (fill, text) = resolve_slider_fill_and_text(&setting.numeric, value);
                    let snode = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
                    let state = ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(snode));
                    if vertical || !style.sliders {
                        let compact = setting.numeric.compact_text(f64::from(value));
                        let thumb_tx = ctx.slider_thumb(&slider_id, r, vertical, fill);
                        paint_toolbar_option_compact_number(
                            &mut ctx.paint, ctx.theme, r, tool_setting_icon(setting.id), compact.as_str(), state,
                        );
                        ctx.record(ElementKind::Slider, r, Some(compact.as_str()));
                        ctx.bind_slider(slider_id.clone(), thumb_tx, r, vertical, Some(r), Some(r), &setting.numeric, value);
                        self.paint_option_readout(ctx, &slider_id, &setting.numeric, value, r, compact.as_str());
                    } else {
                        let track_h = ctx.theme.slider_style(CapySlider::ToolbarOption, ctx.paint.tone, state).track_height;
                        let (lw, track_r) = toolbar_option_numeric_layout(r, setting.label.as_ref(), style.text, track_h, m.spacing.sm);
                        let thumb_tx = ctx.slider_thumb(&slider_id, track_r, false, fill);
                        let label_opt = style.text.then_some(setting.label.as_ref());
                        let layout = paint_toolbar_option_slider(
                            &mut ctx.paint, ctx.theme, r, label_opt, lw, text.as_str(), thumb_tx, state,
                        );
                        if let Some(lr) = layout.label_rect { ctx.record(ElementKind::TextRun, lr, label_opt); }
                        ctx.record(ElementKind::Slider, layout.track_rect, None);
                        ctx.record(ElementKind::TextRun, layout.value_rect, Some(text.as_str()));
                        let hit = Rect::new(layout.track_rect.x, r.y, layout.track_rect.width, r.height);
                        ctx.bind_slider(slider_id.clone(), thumb_tx, layout.track_rect, false, Some(hit), Some(layout.value_rect), &setting.numeric, value);
                        self.paint_option_readout(ctx, &slider_id, &setting.numeric, value, layout.value_rect, text.as_str());
                    }
                }
                ToolOption::Range { label, bounds: [lo, hi], .. } =>
                    self.controls.paint_range(ctx, label, [lo, hi], r, vertical),
                ToolOption::Choice { segmented: true, items, .. } => {
                    let seg_r = if vertical { r } else { slot_r(r, OPTION_SEG_MIN_SIZE) };
                    ctx.record(ElementKind::Segmented, seg_r, None);
                    let stack_vertical = vertical && items.len() > 1 && seg_r.height > seg_r.width;
                    let seg_items: Vec<SegmentedItem<'_>> = items.iter().enumerate().map(|(i, item)| {
                        let icon = (!item.icon.is_empty()).then_some(item.icon);
                        SegmentedItem {
                            label: icon.is_none().then_some(item.label.as_ref()), icon, selected: item.selected,
                            state: ctx.action_state(hash_key((1u8, tile_id, opt_idx, i)), item.enabled),
                        }
                    }).collect();
                    for seg in paint_segmented_entries(&mut ctx.paint, ctx.theme, seg_r, stack_vertical, &seg_items) {
                        let item = &items[seg.index];
                        ctx.record(ElementKind::Toggle, seg.rect, None);
                        if !item.icon.is_empty() { ctx.record(ElementKind::Icon, seg.rect, Some(item.icon)); }
                        if item.enabled { ctx.push_action_hit(seg.rect, hash_key((1u8, tile_id, opt_idx, seg.index)), item.action.clone()); }
                    }
                }
                ToolOption::Choice { label, items, .. } => {
                    let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                    let key = hash_key((3u8, tile_id, opt_idx));
                    let model = tool_choice_menu(label, items);
                    paint_context_menu_button(ctx, slot_r(r, OPTION_BTN_MIN_HEIGHT), sel.filter(|i| !i.icon.is_empty()).map(|i| i.icon),
                        sel.map_or("", |i| i.label.as_ref()), key, model);
                }
                ToolOption::Checklist { items, .. } => {
                    let states: Vec<_> = items.iter().enumerate().map(|(i, item)| ctx.action_state(hash_key((4u8, tile_id, opt_idx, i)), item.enabled)).collect();
                    for (i, cr, key) in paint_toolbar_option_checklist(&mut ctx.paint, ctx.theme, r, tile_id, opt_idx, items, &states) {
                        let item = &items[i];
                        ctx.record(ElementKind::Toggle, cr, Some(item.label.as_ref()));
                        if item.enabled { ctx.push_action_hit(cr, key, item.action.clone()); }
                    }
                }
                ToolOption::Gradient(control) => {
                    let (bar_r, def_grad) = (slot_r(r, OPTION_BTN_MIN_HEIGHT), GradientDefinition::default());
                    let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &def_grad };
                    ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, None);
                    ctx.record(ElementKind::CustomDrawing, bar_r, None);
                }
                ToolOption::Action { state, checkable } => {
                    let (br, key) = (slot_r(r, OPTION_BTN_MIN_HEIGHT), hash_key((2u8, tile_id, opt_idx)));
                    if *checkable && state.icon.is_none() {
                        Checkbox { class: CapyCheckbox::Compact, rect: br, checked: state.selected, label: Some(state.label.as_ref()), state: ctx.action_state(key, state.enabled) }
                            .paint(&mut ctx.paint, ctx.theme);
                        ctx.record(ElementKind::Toggle, br, Some(state.label.as_ref()));
                    } else {
                        let st = ctx.action_state(key, state.enabled).with(Interaction::SELECTED, state.selected);
                        ctx.control_button(br, state.label.as_ref(), true, st);
                    }
                    if state.enabled { ctx.push_action_hit(br, key, UiAction::Invoke { command: state.id }); }
                }
            }
        }

        let more_r = bounds_to_rect(fitted.more).translate(rect.x, rect.y);
        if more_r.is_empty() { return None; }
        let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
        let more_node = ctx.scoped_node(toolbar_tile_node_id(panel, tile_id));
        let more_state = ctx.interaction_for(&part, Some(more_node));
        ctx.icon_button(ElementKind::Button, more_r, m.radius.control, "layer-more-symbolic", m.icon.md, more_state, false);
        ctx.push_part_cursor(more_r, CursorIcon::Pointer, part)
    }

    fn handle_tile_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_rect: Rect) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::ToolbarTile { tile_id, .. }) = part else { return None };
                if self.brush_slider.dismiss_preview() {
                    self.bump_rev();
                }
                self.pressed_tile = Some((*tile_id, hit_rect));
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => self.pressed_tile.map(|_| Update::consumed()),
            PointerPhase::Up => {
                let (tile_id, rect) = self.pressed_tile.take()?;
                let mut upd = Update::consumed().with_release();
                if rect.contains(event.pos) {
                    upd.push_intent(AppIntent::Ui(UiAction::ActivateTile { panel: self.panel, tile: tile_id }));
                }
                Some(upd)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.pressed_tile.take()?;
                Some(Update::consumed().with_release())
            }
        }
    }

    fn handle_brush_slider_pointer(
        &mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::Slider { id, tx, track_offset, vertical, numeric, value }) = part else { return None };
                let (tile_id, control) = match id {
                    SliderId::ToolbarSize(t) => (*t, ToolbarControl::BrushSizeSlider),
                    SliderId::ToolbarStrength(t) => (*t, ToolbarControl::BrushStrengthSlider),
                    _ => return None,
                };
                let track = track_offset.translate(hit_rect.x, hit_rect.y);
                let value = self.sliders.optimistic_value(id).unwrap_or(*value);
                let fill = resolve_slider_fill_and_text(numeric, value).0;
                let geom = BrushSliderGeometry::for_hit(hit_rect, track, *vertical);
                let binding = control.slider()?;
                let snap = ctx.snapshot?;
                let context = snap.brush.toolbar_context;
                let bookmarks = bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, binding);
                let loc = &snap.settings.localization;
                let change = self.brush_slider.begin(
                    tile_id, control, event.pos, event.viewport, value, fill, hit_rect, hit_rect, geom,
                    &bookmarks, loc,
                );
                self.preview_serial = self.preview_serial.wrapping_add(1);
                self.active_brush_tile = Some(ActiveBrushTile { slider_id: id.clone(), tx: *tx, track, vertical: *vertical, control, context });
                self.bump_rev();
                let mut out = Update::intent(Self::brush_contact(control, ContactPhase::Down)).with_capture().with_rebuild();
                if let BrushSliderEvent::Updated { value, fill, .. } = change {
                    let msg = AppIntent::Ui(Self::brush_action(control, context, value));
                    out.merge(self.sliders.set_value(id.clone(), value, None, msg));
                    out.push_effect(Effect::OverrideTransform(*tx, slider_thumb_offset(track, *vertical, fill)));
                }
                Some(out)
            }
            PointerPhase::Move => {
                let active = self.active_brush_tile.clone()?;
                let mut upd = Update::consumed();
                if let BrushSliderEvent::Updated { value, fill, .. } = self.brush_slider.move_pointer(event.pos, event.viewport) {
                    let msg = AppIntent::Ui(Self::brush_action(active.control, active.context, value));
                    let offset = slider_thumb_offset(active.track, active.vertical, fill);
                    let mut set = self.sliders.set_value(active.slider_id, value, None, msg);
                    set.push_effect(Effect::OverrideTransform(active.tx, offset));
                    upd.merge(set);
                    self.bump_rev();
                }
                Some(upd)
            }
            PointerPhase::Up => {
                let active = self.active_brush_tile.take()?;
                let ev = self.brush_slider.release(event.pos, event.viewport);
                let mut upd = Update::consumed().with_release().with_rebuild();
                if let BrushSliderEvent::Updated { value, .. } = ev {
                    let msg = AppIntent::Ui(Self::brush_action(active.control, active.context, value));
                    let mut set = self.sliders.set_value(active.slider_id, value, Some(ctx.alloc_action_seq()), msg);
                    set.push_effect(Effect::ClearOverride(active.tx));
                    upd.merge(set);
                }
                upd.push_intent(Self::brush_contact(active.control, ContactPhase::Up));
                self.bump_rev();
                Some(upd)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let active = self.active_brush_tile.take()?;
                let ev = self.brush_slider.cancel();
                let mut upd = Update::consumed().with_release().with_effect(Effect::ClearOverride(active.tx)).with_rebuild();
                if let BrushSliderEvent::Cancelled { origin_value } = ev {
                    let msg = Self::brush_contact(active.control, ContactPhase::Cancel);
                    upd.merge(self.sliders.set_value(active.slider_id, origin_value, Some(ctx.alloc_action_seq()), msg));
                }
                self.bump_rev();
                Some(upd)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_brush_wedge_tile(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, binding: ToolbarNumericBinding,
    axis: Axis, tile_style: layer_ui::TileStyle, slider_style: layer_ui::ToolbarSliderStyle,
    has_grip: bool, rect: Rect,
) -> (f32, f32, BrushSliderGeometry) {
    let (numeric, brush) = (binding.numeric(), &ctx.snapshot.brush);
    let slider_id = match binding {
        ToolbarNumericBinding::BrushSize => SliderId::ToolbarSize(tile_id),
        ToolbarNumericBinding::BrushStrength => SliderId::ToolbarStrength(tile_id),
    };
    let base = toolbar_binding_value(binding, &brush.tool_settings, brush.brush.diameter, brush.brush.opacity);
    let value = ctx.slider_value(&slider_id, base);
    let fill = resolve_slider_fill_and_text(&numeric, value).0;
    let (value_only, compact) = (numeric.compact_value(f64::from(value)), numeric.compact_text(f64::from(value)));
    let title = ctx.snapshot.settings.localization.text(if binding == ToolbarNumericBinding::BrushSize {
        MessageId::TOOL_CONTROL_GROUP_SIZE
    } else {
        binding.label()
    });
    let node = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
    let state = ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(node));
    let cap_key = brush_cap_key(tile_id);
    let cap_part = PanelPartKey::Local(cap_key);
    let cap_state = ctx.interaction_for_part(&cap_part, ctx.button_node(&cap_part));
    let geom = BrushSliderGeometry::compute(rect, axis, tile_style, slider_style, has_grip);
    let thumb_tx = ctx.slider_thumb(&slider_id, geom.travel_rect, geom.vertical, fill);
    let bookmarks = slider_bookmarks_for(&ctx.snapshot.settings.settings, brush.brush.preset, binding, value);
    let geom = BrushWedgeSlider {
        binding, rect, axis, tile_style, slider_style, grip: has_grip, fill,
        value_text: value_only.as_str(), unit: numeric.unit.as_str(), title: title.as_ref(),
        bookmarks: &bookmarks, thumb_transform: thumb_tx, state, cap_state,
    }
    .paint(&mut ctx.paint, ctx.theme);
    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    ctx.bind_slider(slider_id, thumb_tx, geom.travel_rect, geom.vertical, Some(geom.track_rect), None, &numeric, value);
    if geom.show_value && !geom.cap_rect.is_empty() {
        bind_panel_button(ctx, geom.cap_rect, cap_key, None, title.as_ref(),
            PanelButtonOptions { author_id: Some("toolbar-slider-readout"), ..Default::default() });
    }
    (value, fill, geom)
}

fn brush_cap_key(tile_id: u32) -> u64 { hash_key((7u8, tile_id)) }

pub(crate) const BRUSH_PREVIEW_KEY: u64 = 0xa97b_4b21;

#[allow(clippy::too_many_arguments)]
fn paint_preview_overlay(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, control: ToolbarControl,
    binding: ToolbarNumericBinding, tile_style: layer_ui::TileStyle, axis: Axis,
    value: f32, handle_rect: Rect, strip_rect: Rect, opener: Rect, generation: u64,
) {
    let preset = ctx.snapshot.brush.brush.preset;
    let stamp = ctx.shared.toolbar_stamp.map(|(id, w, h, extent, _)| {
        let camera = &ctx.snapshot.camera;
        let scale = (camera.viewport[0] as f32 / ctx.viewport[0]).max(f32::EPSILON);
        (id, w, h, extent, camera.zoom / scale)
    });
    *ctx.requested_toolbar_stamp = true;
    let bookmarks = slider_bookmarks_for(&ctx.snapshot.settings.settings, preset, binding, value);
    let bookmarked = bookmarks.iter().any(|b| b.selected);
    let bm_key = hash_key((9u8, tile_id));
    let bm_state = ctx.interaction_for_action(bm_key, None);
    let vp = Rect::new(0.0, 0.0, ctx.viewport[0], ctx.viewport[1]);
    let old_clip = ctx.paint.clip.take();
    if let Some(pl) = paint_brush_slider_preview(&mut ctx.paint, ctx.theme, &BrushSliderPreviewSpec {
        control, tile_style, axis, value, handle_rect, strip_rect, viewport: vp,
        stamp_texture: stamp, bookmarked,
        bookmark_state: bm_state, localizer: &ctx.snapshot.settings.localization,
    }) {
        ctx.paint.record_damage(strip_rect);
        ctx.paint.record_damage(pl.card_rect);
        *ctx.toolbar_transient = Some(ctk_scene::NonmodalTransient { generation, opener, bounds: pl.card_rect });
        ctx.push_part_raw_cursor(pl.card_rect, CursorIcon::Default, None,
            PanelPart::Local { key: BRUSH_PREVIEW_KEY });
        let old_visible = std::mem::replace(&mut ctx.visible_clip, vp);
        let label = ctx.snapshot.settings.localization.text(if bookmarked {
            MessageId::WORKSPACE_TOOLBAR_REMOVE_BOOKMARK
        } else { MessageId::WORKSPACE_TOOLBAR_BOOKMARK_VALUE });
        bind_panel_button(ctx, pl.bookmark_rect, bm_key, UiAction::ToggleSliderBookmark { control },
            label.as_ref(), PanelButtonOptions { author_id: Some("slider-bookmark"), ..Default::default() });
        ctx.visible_clip = old_visible;
    }
    ctx.paint.clip = old_clip;
}

pub(crate) fn toolbar_tile_label(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    toolbar_control_label(ctrl, snap.brush.brush.preset, &snap.commands, loc)
}

pub(crate) fn toolbar_tile_tooltip(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    toolbar_control_tooltip(ctrl, snap.brush.brush.preset, &snap.commands, loc)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk::{MouseButton, PointerEvent};
    use layer_ui::{CommandId, Platform, UiChange, UiLanguage, UiSession, regions};

    use super::*;
    use crate::host::WorkspaceHost;

    #[test]
    fn toolbar_tile_activates_on_release_inside_only() {
        let mut panel = ToolbarPanel::new(Panel::Toolbar);
        let tile = PanelPart::ToolbarTile { tile_id: 7, control: ToolbarControl::Color };
        let rect = Rect::new(10.0, 10.0, 36.0, 36.0);

        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], [800.0, 600.0], 1);
        let u_down = panel.handle_tile_pointer(&down, Some(&tile), rect).unwrap();
        assert!(u_down.consumed && !u_down.has_intents());

        let up_outside = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [200.0, 200.0], [800.0, 600.0], 2);
        let u_out = panel.handle_tile_pointer(&up_outside, Some(&tile), rect).unwrap();
        assert!(!u_out.has_intents());

        let _ = panel.handle_tile_pointer(&down, Some(&tile), rect);
        let up_inside = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [24.0, 24.0], [800.0, 600.0], 3);
        let u_in = panel.handle_tile_pointer(&up_inside, Some(&tile), rect).unwrap();
        assert!(u_in.has_intents());
    }

    #[test]
    fn choice_menu_retains_selected_and_disabled_entries() {
        let items = vec![
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, label: "A".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionNew },
                tap_action: None, selected: true, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: false, disabled_reason: None, label: "B".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionAdd },
                tap_action: None, selected: false, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, label: "C".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionSubtract },
                tap_action: None, selected: false, preview: None, changed: false,
            },
        ];
        let menu = tool_choice_menu("Selection", &items).unwrap();
        assert_eq!(menu.sections[0].len(), 3);
        assert_eq!(menu.sections[0][0].selected, Some(true));
        assert!(!menu.sections[0][1].enabled);
        assert_eq!(menu.sections[0][2].action, Some(UiAction::Invoke { command: CommandId::SelectionSubtract }));
    }

    #[test]
    fn extract_bookmark_field_reads_size_and_strength_bookmarks() {
        let mut s = UiSession::blank_localized(
            TestRenderer, [800, 600], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        s.dispatch(UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider }).unwrap();
        let snap = UiSnapshot::from_state(
            s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        );
        let vals = bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, ToolbarNumericBinding::BrushSize);
        assert_eq!(vals.len(), 1);
    }

    #[test]
    fn held_wedge_applies_size_on_down_and_preview_uses_live_stamp() {
        let mut session = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let snap = UiSnapshot::from_state(session.state(), UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() }, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(Arc::new(snap), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);
        let track = host.hits().iter().find_map(|(r, h)| host.parts().with_panel(*h, |_, part| {
            match part {
                PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, .. } => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }
        }).flatten()).expect("toolbar wedge");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], 100));
        for action in down.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 101);
        assert!(painted.requested_toolbar_stamp);
        host.set_toolbar_stamp(Some((77_777, 128, 128, 32.0, 1.0)));
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 102);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_777, .. }
        )));
        let cancel = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 103);
        for action in cancel.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);

        let pen = host.pen_event_with_tool(8, ContactPhase::Down, pos, [1440.0, 900.0], 1_000_000);
        for action in pen.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        let held = host.tick_timers(601_000_000);
        assert!(held.actions().is_empty());
        assert!(host.has_pointer_capture(), "stationary pen grip must retain slider capture");
        let pen_up = host.pen_event_with_tool(8, ContactPhase::Up, pos, [1440.0, 900.0], 611_000_000);
        for action in pen_up.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        let transient = host.build_scene([1440.0, 900.0], 1.0, Some(true), 612_000_000);
        assert!(transient.requested_toolbar_stamp);
        let canvas = [720.0, 450.0];
        assert!(!host.hits().iter().any(|(r, _)| r.contains(canvas)));
        assert!(!transient.scene.hit_regions.opaque_at(canvas), "nonmodal preview must not steal canvas");
        let receipt = transient.scene.hit_regions.1.expect("nonmodal transient receipt");
        assert!(!receipt.contains(canvas));
        assert!(host.dismiss_toolbar_preview(receipt.generation));
        assert!(!host.dismiss_toolbar_preview(receipt.generation));
        let settled = host.build_scene([1440.0, 900.0], 1.0, Some(true), 614_000_000);
        assert!(!settled.requested_toolbar_stamp);
        assert!(!settled.scene.hit_regions.opaque_at(canvas));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], 615_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 900.0], 616_000_000));
        let reopened = host.build_scene([1440.0, 900.0], 1.0, Some(true), 616_000_001);
        assert_ne!(reopened.scene.hit_regions.1.unwrap().generation, receipt.generation);
        assert!(!host.dismiss_toolbar_preview(receipt.generation), "old presented receipt cannot dismiss a new popup");
        let escape = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 617_000_000);
        assert!(escape.consumed && escape.needs_rebuild);
        assert!(!host.build_scene([1440.0, 900.0], 1.0, Some(true), 618_000_000).requested_toolbar_stamp);
    }

    #[test]
    fn horizontal_preview_lies_beyond_strip_and_tracks_accepted_size() {
        let mut session = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let mut layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let panel = Panel::Commands;
        let ids: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
        for id in ids { layout.remove_tool(panel, id).unwrap(); }
        layout.insert_tools(panel, None, &[ToolbarControl::BrushSizeSlider]).unwrap();
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        let cap_tile = session.state().workspace.layout.panel(panel).unwrap().tiles()[0].id;
        session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetSliderStyle {
            panel, tile: cap_tile, style: layer_ui::ToolbarSliderStyle { show_value: true, expand: false },
        } }).unwrap();
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let snapshot = |session: &UiSession<TestRenderer>| Arc::new(UiSnapshot::from_state(
            session.state(), UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        ));
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let vp = [1440.0, 900.0];
        host.update_snapshot(snapshot(&session), 1);
        host.build_scene(vp, 1.0, Some(false), 1);
        let cap = host.hits().iter().find_map(|(r, h)| host.parts().with_panel(*h, |p, part|
            (p == panel && matches!(part, PanelPart::LocalButton { key } if *key == brush_cap_key(cap_tile))).then_some(*r)
        ).flatten()).expect("optional mounted readout cap");
        let cap_pos = [cap.x + cap.width * 0.5, cap.y + cap.height * 0.5];
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, cap_pos, vp, 10));
            for action in out.actions() { session.dispatch(action).unwrap(); }
        }
        assert_eq!(session.state().brush.diameter, 18.0, "readout cap opens preview without writing size");
        assert!(host.build_scene(vp, 1.0, Some(false), 11).requested_toolbar_stamp);
        host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 12);
        host.build_scene(vp, 1.0, Some(false), 13);
        let cap_node = host.build_accessibility_tree().nodes.into_iter().find_map(|(id, node)|
            (node.author_id() == Some("toolbar-slider-readout")).then_some(id)
        ).expect("cap is a real accessible button");
        host.set_focused_a11y_node_keyboard(Some(cap_node));
        let keyboard = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default(),
        }, 14);
        assert!(keyboard.consumed && keyboard.actions().is_empty());
        assert!(host.build_scene(vp, 1.0, Some(false), 15).requested_toolbar_stamp);
        host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 16);
        host.build_scene(vp, 1.0, Some(false), 17);
        let accessible = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: cap_node, data: None,
        }, 18);
        assert!(accessible.consumed && accessible.actions().is_empty());
        assert!(host.build_scene(vp, 1.0, Some(false), 19).requested_toolbar_stamp);
        host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 20);
        host.build_scene(vp, 1.0, Some(false), 21);
        let track = host.hits().iter().find_map(|(rect, hit)| host.parts().with_panel(*hit, |p, part| {
            match part {
                PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical: false, .. } if p == panel =>
                    Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }
        }).flatten()).expect("horizontal toolbar wedge");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, 100));
        for action in down.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        host.update_snapshot(snapshot(&session), 101);
        host.set_toolbar_stamp(Some((77_778, 128, 128, 32.0, 1.0)));
        host.build_scene(vp, 1.0, Some(false), 101);
        let card = host.hits().iter().find_map(|(r, hit)| host.parts().with_panel(*hit, |p, part|
            (p == panel && matches!(part, PanelPart::Local { key: BRUSH_PREVIEW_KEY })).then_some(*r)
        ).flatten()).expect("mounted popup card");
        assert!(card.y > track.max_y(), "preview must extend beyond the toolbar strip");
        let moved = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [pos[0] + track.width * 0.2, pos[1]], vp, 200));
        for action in moved.actions() { session.dispatch(action).unwrap(); }
        let size = session.state().brush.diameter;
        assert!(size > 32.0);
        host.update_snapshot(snapshot(&session), 201);
        host.set_toolbar_stamp(Some((77_779, 128, 128, size, 1.0)));
        let painted = host.build_scene(vp, 1.0, Some(false), 201);
        assert!(painted.requested_toolbar_stamp);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_779, .. }
        )));
        let escape = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 202);
        for action in escape.actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);

        host.update_snapshot(snapshot(&session), 203);
        host.build_scene(vp, 1.0, Some(false), 203);
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, 204));
        for action in down.actions() { session.dispatch(action).unwrap(); }
        assert!(host.has_pointer_capture());
        let previous = session.state().toolbar_context();
        session.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
        assert_ne!(session.state().toolbar_context(), previous);
        let new_diameter = session.state().brush.diameter;
        host.update_snapshot(snapshot(&session), 205);
        assert!(!host.has_pointer_capture(), "brush context change cancels the mounted old contact");
        assert!(!host.build_scene(vp, 1.0, Some(false), 205).requested_toolbar_stamp);
        for phase in [PointerPhase::Move, PointerPhase::Up] {
            let stale = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [pos[0] + track.width * 0.2, pos[1]], vp, 206));
            for action in stale.actions() { session.dispatch(action).unwrap(); }
        }
        assert_eq!(session.state().brush.diameter, new_diameter, "old contact must not modify the new brush");
    }

    #[test]
    fn toolbar_range_option_drags_both_low_and_high_handles_on_horizontal_and_vertical_axes() {
        let mut s = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        s.dispatch(UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 7 } }).unwrap();
        assert!(s.state().tool_options().iter().any(|o| matches!(o, ToolOption::Range { .. })));

        let mut base_snap = UiSnapshot::from_state(
            s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        );
        let mut layout = base_snap.layout.workspace.layout.clone();
        for panel in [Panel::Commands, Panel::Toolbar] {
            let tiles: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
            for tile in tiles { layout.remove_tool(panel, tile).unwrap(); }
            layout.insert_tools(panel, None, &[ToolbarControl::ToolOptions { style: ToolOptionsStyle::default() }]).unwrap();
        }
        layout.set_tile_style(Panel::Toolbar, layer_ui::TileStyle::Large, [1440.0, 900.0]).unwrap();
        let mut layout_snap = (*base_snap.layout).clone();
        layout_snap.workspace.layout = layout.clone();
        base_snap.layout = Arc::new(layout_snap);
        base_snap.layout_input = Arc::new(layer_ui::LayoutResolveInput::from(layout));

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(Arc::new(base_snap), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);

        let find_range = |host: &WorkspaceHost, want_panel: Panel, want_vertical: bool| {
            host.hits().iter().find_map(|(r, h)| {
                host.parts().with_panel(*h, |p, part| match part {
                    PanelPart::NumericRange { ids, vertical, .. }
                        if p == want_panel && *vertical == want_vertical => Some((*r, ids.clone())),
                    _ => None,
                }).flatten()
            }).unwrap_or_else(|| panic!("missing {want_panel:?} NumericRange hit (vertical={want_vertical})"))
        };

        let (h_rect, h_ids) = find_range(&host, Panel::Commands, false);
        assert_eq!(h_ids, [SliderId::ToolSetting("tonal_lower"), SliderId::ToolSetting("tonal_upper")]);
        let hy = h_rect.y + h_rect.height * 0.5;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.x + 12.0, hy], [1440.0, 900.0], 10));
        let h_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.35, hy], [1440.0, 900.0], 11));
        assert!(h_lo.actions().iter().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_lower")));

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.max_x() - 12.0, hy], [1440.0, 900.0], 12));
        let h_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.72, hy], [1440.0, 900.0], 13));
        assert!(h_hi.actions().iter().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_upper")));

        let (v_rect, v_ids) = find_range(&host, Panel::Toolbar, true);
        assert_eq!(v_ids, [SliderId::ToolSetting("tonal_lower"), SliderId::ToolSetting("tonal_upper")]);
        let vx = v_rect.x + v_rect.width * 0.5;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.max_y() - 8.0], [1440.0, 900.0], 20));
        let v_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.65], [1440.0, 900.0], 21));
        assert!(v_lo.actions().iter().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_lower")));

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.y + 8.0], [1440.0, 900.0], 22));
        let v_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.30], [1440.0, 900.0], 23));
        assert!(v_hi.actions().iter().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_upper")));
    }

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }
}
