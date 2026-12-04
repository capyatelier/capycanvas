use ctk::a11y::labeled_button;
use ctk::{
    Interaction, LocalHit, PointerPhase, SegmentedControl, SegmentedItem, SliderCatalog,
    SliderGroup, Update,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    Axis, Panel, PanelScrollMeasurement, ToolOption, ToolOptionsStyle, ToolbarControl, UiAction,
    UiSnapshot, tool_options_layout,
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
use crate::a11y::toolbars::toolbar_tile_label;
use crate::a11y::{panel_slug, slider_node_id, toolbar_tile_node_id};
use crate::hit::ComponentKey;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    cancel_slider_group, handle_action_button_pointer, handle_slider_group_pointer,
};

pub const TOOLBAR_DEPS: PanelDeps = PanelDeps::COMMANDS
    .union(PanelDeps::BRUSH_STATE)
    .union(PanelDeps::BRUSH_TOOL_SETTINGS)
    .union(PanelDeps::BRUSH_TOOL_OPTIONS);

pub struct ToolbarPanel {
    panel: Panel,
    pub(crate) sliders: AppSliderGroup,
}

impl ToolbarPanel {
    pub fn new(panel: Panel) -> Self {
        Self {
            panel,
            sliders: SliderGroup::with_filter(|id| {
                matches!(
                    id,
                    SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
                )
            }),
        }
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
            if r.is_empty() {
                continue;
            }
            if tile.control == ToolbarControl::Divider {
                paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, group.axis == Axis::Vertical);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                if let Some(more) =
                    paint_toolbar_tool_options(ctx, group.active, tile.id, style, group.axis, r)
                {
                    tiles.push((more, tile.id, tile.control));
                }
                continue;
            }
            if ctx.toolbar_slider(tile.id, tile.control, group.axis, r, radius) {
                continue;
            }
            let selected = is_toolbar_control_selected(ctx.snapshot, tile.control);
            let disabled = is_toolbar_control_disabled(ctx.snapshot, tile.control);
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let node_id = toolbar_tile_node_id(group.active, tile.id);
            let state = ctx
                .interaction_for(&part, Some(node_id))
                .with(Interaction::SELECTED, selected)
                .with(Interaction::DISABLED, disabled);
            if tile.control == ToolbarControl::Color {
                let color = ctx.snapshot.brush.brush.color;
                let sw_r =
                    paint_toolbar_color_tile(&mut ctx.paint, ctx.theme, r, radius, state, color);
                ctx.record(ElementKind::Button, r, Some("color"));
                ctx.record(ElementKind::CustomDrawing, sw_r, None);
            } else {
                let icon_name = tile.control.icon();
                let spec = ToolbarTileSpec {
                    rect: r,
                    radius,
                    icon: icon_name,
                    icon_size: icon_sz,
                    state,
                    has_variants: tile.control.has_variants(),
                };
                let (icon_r, badge_r) = paint_toolbar_tile(&mut ctx.paint, ctx.theme, spec);
                ctx.record(ElementKind::Button, r, Some(icon_name));
                ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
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
        let snapshot = ctx.snapshot;
        let slug = panel_slug(group.active);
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
                let tx = ctx.paint.transform;
                let part = PanelPart::TileGrip { group: group.id, panel: group.active, tx };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(resp) =
                    handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx)
                {
                    return resp;
                }
                if event.phase == PointerPhase::Down
                    && let Some(PanelPart::ToolbarTile { tile_id, .. }) = part
                {
                    return Update::intent(AppIntent::Ui(UiAction::ActivateTile {
                        panel: self.panel,
                        tile: *tile_id,
                    }));
                }
                handle_action_button_pointer(event, part)
            }
            PanelEvent::Cancel => cancel_slider_group(&mut self.sliders),
            PanelEvent::Reconcile { snapshot, .. } => {
                let _ = self.sliders.reconcile(snapshot.acked_action_seq);
                Update::ignored()
            }
            PanelEvent::Scroll { .. }
            | PanelEvent::Key(_)
            | PanelEvent::Ime(_)
            | PanelEvent::FocusLost
            | PanelEvent::Host(_) => Update::ignored(),
        }
    }
}

fn paint_toolbar_tool_options(
    ctx: &mut PanelContentContext<'_>,
    panel: Panel,
    tile_id: u32,
    style: ToolOptionsStyle,
    axis: Axis,
    rect: Rect,
) -> Option<Rect> {
    let options = &ctx.snapshot.brush.tool_options;
    let m = ctx.theme.metrics;
    let tile_size = m.tile_size;
    let vertical = axis == Axis::Vertical;
    let row_h = rect.height.min(tile_size);
    let btn_sz = if vertical { [rect.width.min(tile_size), tile_size] } else { [tile_size, row_h] };
    let sizes: Vec<[f32; 2]> = options
        .iter()
        .map(|opt| match opt {
            ToolOption::Numeric(_) if vertical => [rect.width.min(tile_size), tile_size],
            ToolOption::Numeric(setting) => {
                let lw = if style.text {
                    (setting.label.len() as f32 * OPTION_LABEL_CHAR_WIDTH + OPTION_LABEL_PAD_MEASURE)
                        .clamp(OPTION_LABEL_MIN_MEASURE, OPTION_LABEL_MAX_MEASURE)
                } else {
                    OPTION_ICON_ONLY_LABEL_WIDTH
                };
                let sw = if style.sliders { OPTION_SLIDER_WIDTH } else { OPTION_COMPACT_WIDTH };
                [lw + sw + OPTION_VALUE_RESERVE, row_h]
            }
            ToolOption::Choice { segmented, items, .. } => [
                if *segmented {
                    items.len().clamp(1, 6) as f32 * OPTION_SEG_ITEM_WIDTH + OPTION_SEG_PAD
                } else {
                    OPTION_DROPDOWN_WIDTH
                },
                row_h,
            ],
            ToolOption::Action { state, .. } => {
                let w = (state.label.len() as f32 * OPTION_ACTION_CHAR_WIDTH + OPTION_ACTION_PAD)
                    .clamp(tile_size, OPTION_ACTION_MAX_WIDTH);
                [w, row_h]
            }
            _ => [OPTION_FALLBACK_WIDTH, row_h],
        })
        .collect();
    let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, m.spacing.sm);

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
                } else {
                    0.0
                };
                let probe_key = ctk::hash_key((3u8, &slider_id));
                let slider_state = ctx.paint.interaction_for_owned(
                    &ComponentKey::Panel(ctx.panel),
                    &LocalHit::probe(ctx.panel_mount, probe_key),
                    Some(slider_node_id(ctx.panel, &slider_id)),
                );
                let slider_style =
                    ctx.theme.slider_style(CapySlider::ToolbarOption, ctx.paint.tone, slider_state);
                let track_h = slider_style.track_height;
                let track_r = Rect::new(
                    r.x + lw + m.spacing.sm,
                    r.y + (r.height - track_h) * 0.5,
                    (r.width - lw - OPTION_VALUE_RESERVE).max(OPTION_TRACK_MIN_WIDTH),
                    track_h,
                );
                let thumb_tx = ctx.slider_thumb(&slider_id, track_r, false, fill);
                let label_opt = style.text.then_some(setting.label.as_ref());
                let layout = paint_toolbar_option_slider(
                    &mut ctx.paint,
                    ctx.theme,
                    r,
                    label_opt,
                    lw,
                    text.as_str(),
                    thumb_tx,
                    slider_state,
                );
                if let Some(lr) = layout.label_rect {
                    ctx.record(ElementKind::TextRun, lr, Some(setting.label.as_ref()));
                }
                ctx.record(ElementKind::Slider, layout.track_rect, None);
                ctx.record(ElementKind::TextRun, layout.value_rect, Some(text.as_str()));
                let hit = Rect::new(layout.track_rect.x, r.y, layout.track_rect.width, r.height);
                ctx.bind_slider(
                    slider_id,
                    thumb_tx,
                    layout.track_rect,
                    false,
                    Some(hit),
                    &setting.numeric,
                    value,
                );
            }
            ToolOption::Choice { segmented, items, .. } => {
                if *segmented {
                    let seg_h = (r.height - m.spacing.lg).max(OPTION_SEG_MIN_SIZE);
                    let seg_r = Rect::new(r.x, r.y + m.spacing.sm, r.width, seg_h);
                    ctx.record(ElementKind::Segmented, seg_r, None);
                    let seg_items: Vec<SegmentedItem<'_>> = items
                        .iter()
                        .map(|item| {
                            let state = if item.enabled {
                                ctx.interaction_for_action(&item.action, None)
                            } else {
                                Interaction::DISABLED
                            };
                            SegmentedItem {
                                label: None,
                                icon: Some(item.icon),
                                selected: item.selected,
                                state,
                            }
                        })
                        .collect();
                    let mut item_rects = Vec::with_capacity(items.len());
                    SegmentedControl { class: CapyClass, rect: seg_r, items: &seg_items }.paint(
                        &mut ctx.paint,
                        ctx.theme,
                        |idx, br, _| item_rects.push((idx, br)),
                    );
                    for (idx, br) in item_rects {
                        let item = &items[idx];
                        ctx.record(ElementKind::Toggle, br, None);
                        ctx.record(ElementKind::Icon, br, Some(item.icon));
                        if item.enabled {
                            ctx.push_action_hit(br, item.action.clone());
                        }
                    }
                } else {
                    let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                    let label = sel.map_or("", |i| i.label.as_ref());
                    let btn_h = (r.height - m.spacing.lg).max(OPTION_BTN_MIN_HEIGHT);
                    let btn_r = Rect::new(r.x, r.y + m.spacing.sm, r.width, btn_h);
                    ctx.menu_button(btn_r, sel.map(|i| i.icon), label, None);
                }
            }
            ToolOption::Action { state, .. } => {
                let btn_h = (r.height - m.spacing.lg).max(OPTION_BTN_MIN_HEIGHT);
                let br = Rect::new(r.x, r.y + m.spacing.sm, r.width, btn_h);
                let lh = m.typography.body.line_height;
                let tr = Rect::new(
                    br.x + m.spacing.md,
                    br.y + (br.height - lh) * 0.5,
                    (br.width - m.spacing.md * 2.0).max(OPTION_BTN_TEXT_MIN_WIDTH),
                    lh,
                );
                let action = UiAction::Invoke { command: state.id };
                let live = if state.enabled {
                    ctx.interaction_for_action(&action, None)
                } else {
                    Interaction::DISABLED
                };
                let btn_state = live.with(Interaction::SELECTED, state.selected);
                ctx.control_button(br, state.label.as_ref(), tr, true, btn_state);
                if state.enabled {
                    ctx.push_action_hit(br, action);
                }
            }
            _ => {}
        }
    }

    let more_r = bounds_to_rect(fitted.more).translate(rect.x, rect.y);
    if more_r.is_empty() {
        return None;
    }
    let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
    let node_id = toolbar_tile_node_id(panel, tile_id);
    let more_state = ctx.interaction_for(&part, Some(node_id));
    ctx.icon_button(
        ElementKind::Button,
        more_r,
        m.radius.control,
        "layer-more-symbolic",
        m.icon.md,
        more_state,
        false,
    );
    ctx.push_part_cursor(more_r, CursorIcon::Pointer, part)
}

fn is_toolbar_control_selected(snapshot: &UiSnapshot, control: ToolbarControl) -> bool {
    match control {
        ToolbarControl::Command { command } => {
            snapshot.commands.iter().find(|c| c.id == command).is_some_and(|c| c.selected)
        }
        ToolbarControl::Brush { id } => snapshot.brush.brush.preset == id,
        _ => false,
    }
}

fn is_toolbar_control_disabled(snapshot: &UiSnapshot, control: ToolbarControl) -> bool {
    match control {
        ToolbarControl::Command { command } => {
            snapshot.commands.iter().find(|c| c.id == command).is_some_and(|c| !c.enabled)
        }
        _ => false,
    }
}
