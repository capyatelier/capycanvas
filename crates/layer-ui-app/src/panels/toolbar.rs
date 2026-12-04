use ctk::a11y::labeled_button;
use ctk::{
    Interaction, LocalHit, PointerPhase, SegmentedControl, SegmentedItem, SliderCatalog,
    SliderGroup, Update,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    Axis, CommandId, Localizer, Panel, PanelScrollMeasurement, ToolOption, ToolOptionsStyle,
    ToolSlotId, ToolVariant, ToolbarControl, UiAction, UiSnapshot, tool_choice_localized,
    tool_options_layout,
};
use layer_ui_kit::components::controls::{
    ToolbarTileSpec, paint_toolbar_color_tile, paint_toolbar_divider, paint_toolbar_option_slider,
    paint_toolbar_tile,
};
use layer_ui_kit::components::surface::grip_dots;
use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;
use layer_ui_kit::metrics::toolbar::*;
use layer_ui_kit::{CapyClass, CapySlider, bounds_to_rect};

use crate::SliderId;
use crate::a11y::{panel_slug, slider_node_id, toolbar_tile_node_id};
use crate::hit::ComponentKey;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_action_button_pointer, handle_slider_group_pointer,
};

pub const TOOLBAR_DEPS: PanelDeps = PanelDeps::COMMANDS.union(PanelDeps::BRUSH_STATE)
    .union(PanelDeps::BRUSH_TOOL_SETTINGS).union(PanelDeps::BRUSH_TOOL_OPTIONS);

pub struct ToolbarPanel {
    panel: Panel,
    pub(crate) sliders: AppSliderGroup,
}

impl ToolbarPanel {
    pub fn new(panel: Panel) -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(
            id, SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
        ));
        Self { panel, sliders }
    }
}

impl PanelModule for ToolbarPanel {
    fn panel(&self) -> Panel { self.panel }
    fn deps(&self) -> PanelDeps { TOOLBAR_DEPS }

    fn measure(&self, _ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (DEFAULT_MEASURE_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (Some(layout), Some(group)) = (ctx.layout, ctx.group) else { return };
        let Some(tile_layout) = &group.tiles else { return };
        let Ok(config) = layout.panel(group.active) else { return };
        let radius = tile_layout.presentation.tile_corner_radius;
        let icon_sz = tile_layout.presentation.tile_icon_size as f32;
        let mut tiles = Vec::new();
        for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
            let r = Rect::new(body.x + tb.x, body.y + tb.y, tb.width, tb.height);
            if r.is_empty() { continue; }
            if tile.control == ToolbarControl::Divider {
                paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, group.axis == Axis::Vertical);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                let more = paint_toolbar_tool_options(ctx, group.active, tile.id, style, group.axis, r);
                if let Some(m_r) = more { tiles.push((m_r, tile.id, tile.control)); }
                continue;
            }
            if ctx.toolbar_slider(tile.id, tile.control, group.axis, r, radius) { continue; }
            let cmd = match tile.control {
                ToolbarControl::Command { command } => {
                    ctx.snapshot.commands.iter().find(|c| c.id == command)
                }
                _ => None,
            };
            let selected = match tile.control {
                ToolbarControl::Brush { id } => ctx.snapshot.brush.brush.preset == id,
                _ => cmd.is_some_and(|c| c.selected),
            };
            let disabled = cmd.is_some_and(|c| !c.enabled);
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let state = ctx.interaction_for(&part, Some(toolbar_tile_node_id(group.active, tile.id)))
                .with(Interaction::SELECTED, selected)
                .with(Interaction::DISABLED, disabled);
            if tile.control == ToolbarControl::Color {
                let color = ctx.snapshot.brush.brush.color;
                let sw_r = paint_toolbar_color_tile(&mut ctx.paint, ctx.theme, r, radius, state, color);
                ctx.record(ElementKind::Button, r, Some("color"));
                ctx.record(ElementKind::CustomDrawing, sw_r, None);
            } else {
                let icon = tile.control.icon();
                let spec = ToolbarTileSpec {
                    rect: r, radius, icon, icon_size: icon_sz, state,
                    has_variants: tile.control.has_variants(),
                };
                let (icon_r, badge_r) = paint_toolbar_tile(&mut ctx.paint, ctx.theme, spec);
                ctx.record(ElementKind::Button, r, Some(icon));
                ctx.record(ElementKind::Icon, icon_r, Some(icon));
                if let Some(tri_r) = badge_r {
                    ctx.record(ElementKind::Icon, tri_r, Some("layer-tool-group-symbolic"));
                }
            }
            if ctx.interactive() {
                let cursor = if disabled { CursorIcon::Default } else { CursorIcon::Pointer };
                ctx.push_part_cursor(r, cursor, part);
                tiles.push((r, tile.id, tile.control));
            }
        }
        let (snapshot, slug) = (ctx.snapshot, panel_slug(group.active));
        for (rect, tile_id, control) in tiles {
            ctx.declare(None, toolbar_tile_node_id(group.active, tile_id), || {
                let label = toolbar_tile_label(control, snapshot, &snapshot.settings.localization);
                labeled_button(format!("tile-{slug}-{tile_id}"), label, rect)
            });
        }
        if let Some(grip) = tile_layout.grip {
            let gr = Rect::new(body.x + grip.x, body.y + grip.y, grip.width, grip.height);
            if !gr.is_empty() {
                grip_dots(&mut ctx.paint, ctx.theme, gr, group.axis == Axis::Vertical);
                let part = PanelPart::TileGrip {
                    group: group.id, panel: group.active, tx: ctx.paint.transform,
                };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let PanelEvent::Pointer { event, part, hit_rect, ctx } = event else {
            return dispatch_standard_panel_event(None, Some(&mut self.sliders), event);
        };
        if let Some(r) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx) {
            return r;
        }
        if event.phase == PointerPhase::Down
            && let Some(PanelPart::ToolbarTile { tile_id, .. }) = part
        {
            let a = UiAction::ActivateTile { panel: self.panel, tile: *tile_id };
            return Update::intent(AppIntent::Ui(a));
        }
        handle_action_button_pointer(event, part)
    }
}

fn action_state(ctx: &mut PanelContentContext<'_>, action: &UiAction, enabled: bool) -> Interaction {
    if enabled { ctx.interaction_for_action(action, None) } else { Interaction::DISABLED }
}

fn paint_toolbar_tool_options(
    ctx: &mut PanelContentContext<'_>, panel: Panel, tile_id: u32,
    style: ToolOptionsStyle, axis: Axis, rect: Rect,
) -> Option<Rect> {
    let options = &ctx.snapshot.brush.tool_options;
    let m = ctx.theme.metrics;
    let tile_size = m.tile_size;
    let vertical = axis == Axis::Vertical;
    let row_h = rect.height.min(tile_size);
    let btn_sz = if vertical { [rect.width.min(tile_size), tile_size] } else { [tile_size, row_h] };
    let sizes: Vec<[f32; 2]> = options.iter().map(|opt| match opt {
        ToolOption::Numeric(_) if vertical => [rect.width.min(tile_size), tile_size],
        ToolOption::Numeric(s) => {
            let lw = if style.text {
                (s.label.len() as f32 * OPTION_LABEL_CHAR_WIDTH + OPTION_LABEL_PAD_MEASURE)
                    .clamp(OPTION_LABEL_MIN_MEASURE, OPTION_LABEL_MAX_MEASURE)
            } else {
                OPTION_ICON_ONLY_LABEL_WIDTH
            };
            let sw = if style.sliders { OPTION_SLIDER_WIDTH } else { OPTION_COMPACT_WIDTH };
            [lw + sw + OPTION_VALUE_RESERVE, row_h]
        }
        ToolOption::Choice { segmented: true, items, .. } => {
            [items.len().clamp(1, 6) as f32 * OPTION_SEG_ITEM_WIDTH + OPTION_SEG_PAD, row_h]
        }
        ToolOption::Choice { .. } => [OPTION_DROPDOWN_WIDTH, row_h],
        ToolOption::Action { state, .. } => {
            let w = (state.label.len() as f32 * OPTION_ACTION_CHAR_WIDTH + OPTION_ACTION_PAD)
                .clamp(tile_size, OPTION_ACTION_MAX_WIDTH);
            [w, row_h]
        }
        _ => [OPTION_FALLBACK_WIDTH, row_h],
    }).collect();
    let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, m.spacing.sm);
    let slot_r = |r: Rect, min_h: f32| {
        Rect::new(r.x, r.y + m.spacing.sm, r.width, (r.height - m.spacing.lg).max(min_h))
    };

    for (opt, slot) in options.iter().zip(fitted.fields.iter()) {
        let Some(bounds) = slot else { continue };
        let r = bounds_to_rect(*bounds).translate(rect.x, rect.y);
        match opt {
            ToolOption::Numeric(setting) => {
                let slider_id = SliderId::ToolSetting(setting.id);
                let value = ctx.slider_value(&slider_id, setting.value);
                let (fill, text) = resolve_slider_fill_and_text(&setting.numeric, value);
                let lw = if style.text {
                    let max_lw = (r.width * OPTION_LABEL_MAX_RATIO).max(OPTION_LABEL_MIN_PAINT);
                    (setting.label.len() as f32 * OPTION_LABEL_CHAR_WIDTH + OPTION_LABEL_PAD_PAINT)
                        .clamp(OPTION_LABEL_MIN_PAINT, max_lw)
                } else { 0.0 };
                let probe = LocalHit::probe(ctx.panel_mount, ctk::hash_key((3u8, &slider_id)));
                let state = ctx.paint.interaction_for_owned(
                    &ComponentKey::Panel(ctx.panel), &probe, Some(slider_node_id(ctx.panel, &slider_id)),
                );
                let track_h = ctx.theme
                    .slider_style(CapySlider::ToolbarOption, ctx.paint.tone, state).track_height;
                let track_r = Rect::new(
                    r.x + lw + m.spacing.sm, r.y + (r.height - track_h) * 0.5,
                    (r.width - lw - OPTION_VALUE_RESERVE).max(OPTION_TRACK_MIN_WIDTH), track_h,
                );
                let thumb_tx = ctx.slider_thumb(&slider_id, track_r, false, fill);
                let label_opt = style.text.then_some(setting.label.as_ref());
                let layout = paint_toolbar_option_slider(
                    &mut ctx.paint, ctx.theme, r, label_opt, lw, text.as_str(), thumb_tx, state,
                );
                if let Some(lr) = layout.label_rect { ctx.record(ElementKind::TextRun, lr, label_opt); }
                ctx.record(ElementKind::Slider, layout.track_rect, None);
                ctx.record(ElementKind::TextRun, layout.value_rect, Some(text.as_str()));
                let hit = Rect::new(layout.track_rect.x, r.y, layout.track_rect.width, r.height);
                ctx.bind_slider(
                    slider_id, thumb_tx, layout.track_rect, false, Some(hit), &setting.numeric, value,
                );
            }
            ToolOption::Choice { segmented: true, items, .. } => {
                let seg_r = slot_r(r, OPTION_SEG_MIN_SIZE);
                ctx.record(ElementKind::Segmented, seg_r, None);
                let seg_items: Vec<SegmentedItem<'_>> = items.iter().map(|item| SegmentedItem {
                    label: None, icon: Some(item.icon), selected: item.selected,
                    state: action_state(ctx, &item.action, item.enabled),
                }).collect();
                let mut rects = Vec::with_capacity(items.len());
                SegmentedControl { class: CapyClass, rect: seg_r, items: &seg_items }
                    .paint(&mut ctx.paint, ctx.theme, |idx, br, _| rects.push((idx, br)));
                for (idx, br) in rects {
                    let item = &items[idx];
                    ctx.record(ElementKind::Toggle, br, None);
                    ctx.record(ElementKind::Icon, br, Some(item.icon));
                    if item.enabled { ctx.push_action_hit(br, item.action.clone()); }
                }
            }
            ToolOption::Choice { items, .. } => {
                let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                let btn_r = slot_r(r, OPTION_BTN_MIN_HEIGHT);
                ctx.menu_button(btn_r, sel.map(|i| i.icon), sel.map_or("", |i| i.label.as_ref()), None);
            }
            ToolOption::Action { state, .. } => {
                let br = slot_r(r, OPTION_BTN_MIN_HEIGHT);
                let lh = m.typography.body.line_height;
                let tr = Rect::new(
                    br.x + m.spacing.md, br.y + (br.height - lh) * 0.5,
                    (br.width - m.spacing.md * 2.0).max(OPTION_BTN_TEXT_MIN_WIDTH), lh,
                );
                let action = UiAction::Invoke { command: state.id };
                let btn_state = action_state(ctx, &action, state.enabled)
                    .with(Interaction::SELECTED, state.selected);
                ctx.control_button(br, state.label.as_ref(), tr, true, btn_state);
                if state.enabled { ctx.push_action_hit(br, action); }
            }
            _ => {}
        }
    }

    let more_r = bounds_to_rect(fitted.more).translate(rect.x, rect.y);
    if more_r.is_empty() { return None; }
    let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
    let more_state = ctx.interaction_for(&part, Some(toolbar_tile_node_id(panel, tile_id)));
    ctx.icon_button(
        ElementKind::Button, more_r, m.radius.control, "layer-more-symbolic",
        m.icon.md, more_state, false,
    );
    ctx.push_part_cursor(more_r, CursorIcon::Pointer, part)
}

fn command_label(cmd: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    snap.commands.iter().find(|c| c.id == cmd).map(|c| c.label.to_string())
        .unwrap_or_else(|| cmd.localized_label(loc).to_string())
}

fn command_tooltip(cmd: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    if let Some(c) = snap.commands.iter().find(|c| c.id == cmd) {
        if !c.tooltip.is_empty() { return c.tooltip.clone(); }
        if !c.shortcut.is_empty() { return format!("{} ({})", c.label, c.shortcut); }
        return c.label.to_string();
    }
    cmd.localized_label(loc).to_string()
}

fn active_slot_variant(slot: ToolSlotId, snap: &UiSnapshot) -> ToolVariant {
    let variants = slot.variants();
    variants.iter().copied().find(|&v| match v {
        ToolVariant::BrushPreset { id } => snap.brush.brush.preset == id,
        ToolVariant::Command { command } => snap.commands.iter().any(|c| c.id == command && c.selected),
        _ => false,
    }).unwrap_or(variants[0])
}

pub(crate) fn toolbar_tile_label(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match ctrl {
        ToolbarControl::Command { command } => command_label(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => match active_slot_variant(slot, snap) {
            ToolVariant::Command { command } => command_label(command, snap, loc),
            ToolVariant::BrushGroup { group } => group.localized_label(loc).to_string(),
            ToolVariant::BrushPreset { id } => {
                tool_choice_localized(ToolbarControl::Brush { id }, loc).label
            }
            v => v.command().localized_label(loc).to_string(),
        },
        other => tool_choice_localized(other, loc).label,
    }
}

pub(crate) fn toolbar_tile_tooltip(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match ctrl {
        ToolbarControl::Command { command } => command_tooltip(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => match active_slot_variant(slot, snap) {
            ToolVariant::Command { command } => command_tooltip(command, snap, loc),
            _ => toolbar_tile_label(ctrl, snap, loc),
        },
        other => toolbar_tile_label(other, snap, loc),
    }
}
