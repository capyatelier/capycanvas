use layer_ui::{
    Axis, DockLayout, GroupPlacement, Panel, PanelScrollMeasurement, ToolOption, ToolOptionsStyle,
    ToolbarControl, UiAction, UiSnapshot, tool_options_layout,
};
use ctk_scene::{ClipNode, Color, Radii, Rect, TextAlign};
use ctk::{
    EventResponse, PointerEvent, PointerPhase, SliderGroup, SliderId,
    slider_thumb_offset,
};

use crate::inventory::ElementKind;
use crate::hit::HitTarget;
use crate::panel_ctx::{
    MenuButtonRowProps, PaintTarget, PanelContentContext, paint_menu_button_row,
    paint_toolbar_slider, resolve_slider_fill_and_text,
};
use crate::panels::{
    AppMsg, AppSliderGroup, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelView,
    handle_action_button_pointer, handle_slider_group_pointer,
};
use crate::property_nodes::{PropertyTarget, SliderTransformBinding};
use crate::theme::bounds_to_rect;
use crate::workspace::{GripDotsStyle, paint_grip_dots};

pub const TOOLBAR_DEPS: PanelDeps = PanelDeps::COMMANDS
    .union(PanelDeps::BRUSH_STATE)
    .union(PanelDeps::BRUSH_TOOL_SETTINGS)
    .union(PanelDeps::BRUSH_TOOL_OPTIONS);

pub fn toolbar_uses_slider(id: &SliderId) -> bool {
    matches!(
        id,
        SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
    )
}

pub struct ToolbarPanel {
    panel: Panel,
    sliders: AppSliderGroup,
}

impl ToolbarPanel {
    pub fn new(panel: Panel) -> Self {
        Self {
            panel,
            sliders: SliderGroup::with_filter(toolbar_uses_slider),
        }
    }
}

impl PanelView for ToolbarPanel {
    fn panel(&self) -> Panel {
        self.panel
    }

    fn deps(&self) -> PanelDeps {
        TOOLBAR_DEPS
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn measure(&self, _ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (200.0, None)
    }

    fn paint(&self, _ctx: &mut PanelContentContext<'_>, _body: Rect) {}

    fn paint_group_body(
        &self,
        layout: &DockLayout,
        group: &GroupPlacement,
        body: Rect,
        ctx: &mut PanelContentContext<'_>,
    ) {
        paint_toolbar_tiles(layout, group, body, ctx);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        if let Some(resp) = handle_slider_group_pointer(&mut self.sliders, event, hit, ctx) {
            return resp;
        }
        if event.phase == PointerPhase::Down {
            if let Some(HitTarget::ToolbarTile { panel, tile_id, .. }) = hit {
                return EventResponse::action(AppMsg::Ui(UiAction::ActivateTile {
                    panel: *panel,
                    tile: *tile_id,
                }));
            }
        }
        handle_action_button_pointer(event, hit)
    }
}

pub fn paint_toolbar_tiles(
    layout: &DockLayout,
    group: &GroupPlacement,
    body: Rect,
    ctx: &mut PanelContentContext<'_>,
) -> bool {
    let Some(tile_layout) = &group.tiles else {
        return false;
    };
    let Ok(config) = layout.panel(group.active) else {
        return false;
    };
    let theme = *ctx.theme;
    let radius = tile_layout.presentation.tile_corner_radius;
    let icon_sz = tile_layout.presentation.tile_icon_size as f32;
    for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
        let r = Rect::new(body.x + tb.x, body.y + tb.y, tb.width, tb.height);
        if r.is_empty() {
            continue;
        }
        if tile.control == ToolbarControl::Divider {
            let div = if group.axis == Axis::Vertical {
                Rect::new(r.x + theme.gap_md, r.y + r.height * 0.5 - 0.5, (r.width - 12.0).max(4.0), theme.separator_thickness)
            } else {
                Rect::new(r.x + r.width * 0.5 - 0.5, r.y + theme.gap_md, theme.separator_thickness, (r.height - 12.0).max(4.0))
            };
            ctx.quad(div, 0.0, ctx.colors.divider_line, ctx.tx, ctx.clip);
            continue;
        }
        if let ToolbarControl::ToolOptions { style } = tile.control {
            paint_toolbar_tool_options(ctx, group.active, tile.id, style, group.axis, r);
            continue;
        }
        if paint_toolbar_slider(ctx, tile.id, tile.control, group.axis, r, radius) {
            continue;
        }
        let selected = is_toolbar_control_selected(ctx.snapshot, tile.control);
        let fill = if selected { ctx.colors.accent } else { ctx.colors.control_fill };
        ctx.quad(r, radius.min(r.width.min(r.height) * 0.5), fill, ctx.tx, ctx.clip);
        if tile.control == ToolbarControl::Color {
            let sw = (r.width - 12.0).min(r.height - 12.0).max(10.0);
            let sw_r = Rect::new(r.x + (r.width - sw) * 0.5, r.y + (r.height - sw) * 0.5, sw, sw);
            ctx.record(ElementKind::Button, r, Some("color"));
            ctx.record(ElementKind::CustomDrawing, sw_r, None);
            ctx.circle(sw_r, ctx.snapshot.brush.brush.color, ctx.colors.border, theme.border_emphasis, ctx.tx, ctx.clip);
        } else {
            let isz = icon_sz.min(r.width - theme.gap_lg).min(r.height - theme.gap_lg).max(theme.icon_xs);
            let icon_r = Rect::new(r.x + (r.width - isz) * 0.5, r.y + (r.height - isz) * 0.5, isz, isz);
            let icon_name = tile.control.icon();
            let tint = if selected { ctx.colors.accent_fg } else { ctx.colors.text };
            ctx.record(ElementKind::Button, r, Some(icon_name));
            ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
            ctx.icon(icon_r, icon_name, tint, ctx.tx, ctx.clip);
            if tile.control.has_variants() {
                let tri = theme.icon_variant_badge.min(r.width * 0.35).min(r.height * 0.35);
                let tri_r = Rect::new(r.max_x() - tri - theme.gap_xs, r.max_y() - tri - theme.gap_xs, tri, tri);
                let badge_tint = if selected { ctx.colors.accent_fg } else { Color(ctx.colors.secondary_text).with_alpha(0.75).to_array() };
                ctx.record(ElementKind::Icon, tri_r, Some("layer-tool-group-symbolic"));
                ctx.icon(tri_r, "layer-tool-group-symbolic", badge_tint, ctx.tx, ctx.clip);
            }
        }
        if ctx.interactive {
            ctx.hits.push(
                r.translate(ctx.translation[0], ctx.translation[1]),
                true,
                None,
                HitTarget::ToolbarTile { panel: group.active, tile_id: tile.id, control: tile.control },
            );
        }
    }
    if let Some(grip) = tile_layout.grip {
        let gr = Rect::new(body.x + grip.x, body.y + grip.y, grip.width, grip.height);
        if !gr.is_empty() {
            paint_grip_dots(
                gr,
                GripDotsStyle {
                    axis: group.axis,
                    color: ctx.colors.secondary_text,
                    tx: ctx.tx,
                    clip: Some(ctx.clip),
                    effect: ctx.effect,
                },
                &theme,
                ctx.list,
            );
            if ctx.interactive {
                ctx.hits.push(
                    gr.translate(ctx.translation[0], ctx.translation[1]),
                    true,
                    None,
                    HitTarget::GroupGrip { group: group.id, panel: group.active, transform_id: ctx.tx },
                );
            }
        }
    }
    true
}

pub fn paint_toolbar_tool_options(
    ctx: &mut PanelContentContext<'_>,
    panel: Panel,
    tile_id: u32,
    style: ToolOptionsStyle,
    axis: Axis,
    rect: Rect,
) {
    let options = &ctx.snapshot.brush.tool_options;
    let theme = *ctx.theme;
    let tile_size = theme.tile_size;
    let vertical = axis == Axis::Vertical;
    let btn_sz = if vertical { [rect.width.min(tile_size), tile_size] } else { [tile_size, rect.height.min(tile_size)] };
    let sizes: Vec<[f32; 2]> = options
        .iter()
        .map(|opt| match opt {
            ToolOption::Numeric(setting) if vertical => [rect.width.min(tile_size), tile_size],
            ToolOption::Numeric(setting) => {
                let lw = if style.text { (setting.label.len() as f32 * 6.8 + 8.0).clamp(36.0, 96.0) } else { 22.0 };
                let sw = if style.sliders { 92.0 } else { 48.0 };
                [lw + sw + 44.0, rect.height.min(tile_size)]
            }
            ToolOption::Choice { segmented, items, .. } => [
                if *segmented { items.len().clamp(1, 6) as f32 * 28.0 + 8.0 } else { 104.0 },
                rect.height.min(tile_size),
            ],
            ToolOption::Action { state, .. } => [
                (state.label.len() as f32 * 6.5 + 24.0).clamp(tile_size, 116.0),
                rect.height.min(tile_size),
            ],
            _ => [96.0, rect.height.min(tile_size)],
        })
        .collect();
    let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, theme.gap_sm);

    for (opt, slot) in options.iter().zip(fitted.fields.iter()) {
        let Some(bounds) = slot else { continue };
        let r = bounds_to_rect(*bounds).translate(rect.x, rect.y);
        match opt {
            ToolOption::Numeric(setting) => {
                let slider_id = SliderId::ToolSetting(setting.id);
                let value = ctx.slider_value(&slider_id, setting.value);
                let (fill, text) = resolve_slider_fill_and_text(&setting.numeric, value);
                let lw = if style.text {
                    (setting.label.len() as f32 * 6.8 + 4.0).clamp(32.0, (r.width * 0.4).max(32.0))
                } else {
                    0.0
                };
                if lw > 0.0 {
                    let lr = Rect::new(r.x + theme.gap_xs, r.y + (r.height - theme.line_height_md) * 0.5, lw, theme.line_height_md);
                    ctx.label(setting.label.as_ref(), lr, theme.font_caption, ctx.colors.text, ctx.tx, ctx.clip);
                    ctx.record(ElementKind::TextRun, lr, Some(setting.label.as_ref()));
                }
                let track_h = theme.slider_track_height;
                let track_r = Rect::new(r.x + lw + theme.gap_sm, r.y + (r.height - track_h) * 0.5, (r.width - lw - 44.0).max(24.0), track_h);
                let thumb_tx = ctx.alloc_transform(PropertyTarget::SliderThumb(ctx.panel, slider_id.clone()), Some(ctx.tx), slider_thumb_offset(track_r, false, fill), [1.0, 1.0]);
                ctx.quad(track_r, track_h * 0.5, ctx.colors.control_fill, ctx.tx, ctx.clip);
                let track_clip = ctx.clips.push(ClipNode { parent: Some(ctx.clip), rect: track_r, radii: Radii::uniform(track_h * 0.5), transform: ctx.tx });
                ctx.quad(Rect::new(track_r.x - track_r.width, track_r.y, track_r.width, track_r.height), track_h * 0.5, ctx.colors.accent, thumb_tx, track_clip);
                let vr = Rect::new(track_r.max_x() + theme.gap_sm, r.y + (r.height - theme.line_height_md) * 0.5, 36.0, theme.line_height_md);
                ctx.text(text.as_str(), vr, theme.font_sm, ctx.colors.secondary_text, theme.weight_regular, TextAlign::End, Some(1), ctx.tx, ctx.clip);
                ctx.record(ElementKind::Slider, track_r, None);
                ctx.record(ElementKind::TextRun, vr, Some(text.as_str()));
                let track_world = track_r.translate(ctx.translation[0], ctx.translation[1]);
                ctx.slider_bindings.insert((ctx.panel, slider_id.clone()), SliderTransformBinding { transform_id: thumb_tx, track: track_world, vertical: false });
                if ctx.interactive {
                    ctx.hits.push(
                        Rect::new(track_r.x + ctx.translation[0], r.y + ctx.translation[1], track_r.width, r.height),
                        true,
                        None,
                        HitTarget::Slider { id: slider_id, transform_id: thumb_tx, track: track_world, vertical: false, numeric: setting.numeric.clone(), value },
                    );
                }
            }
            ToolOption::Choice { segmented, items, .. } => {
                if *segmented {
                    let count = items.len().max(1);
                    let bw = ((r.width - (count - 1) as f32 * theme.gap_xs) / count as f32).max(20.0);
                    ctx.record(ElementKind::Segmented, r, None);
                    for (idx, item) in items.iter().enumerate() {
                        let br = Rect::new(r.x + idx as f32 * (bw + theme.gap_xs), r.y + theme.gap_sm, bw, (r.height - theme.gap_lg).max(20.0));
                        let fill = if item.selected { ctx.colors.accent } else { ctx.colors.control_fill };
                        let tint = if item.selected { ctx.colors.accent_fg } else { ctx.colors.text };
                        ctx.quad(br, theme.control_radius, fill, ctx.tx, ctx.clip);
                        let ir = Rect::new(br.x + (br.width - theme.icon_sm) * 0.5, br.y + (br.height - theme.icon_sm) * 0.5, theme.icon_sm, theme.icon_sm);
                        ctx.icon(ir, item.icon, tint, ctx.tx, ctx.clip);
                        ctx.record(ElementKind::Toggle, br, None);
                        ctx.record(ElementKind::Icon, ir, Some(item.icon));
                        if item.enabled {
                            ctx.push_action_hit(br, item.action.clone());
                        }
                    }
                } else {
                    let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                    let label = sel.map_or("", |i| i.label.as_ref());
                    let target = PaintTarget::static_in(ctx);
                    paint_menu_button_row(ctx, MenuButtonRowProps { rect: Rect::new(r.x, r.y + theme.gap_sm, r.width, (r.height - theme.gap_lg).max(22.0)), icon: sel.map(|i| i.icon), label, target, viewport: rect, action: None });
                }
            }
            ToolOption::Action { state, .. } => {
                let br = Rect::new(r.x, r.y + theme.gap_sm, r.width, (r.height - theme.gap_lg).max(22.0));
                let fill = if state.selected { ctx.colors.accent } else { ctx.colors.control_fill };
                let fg = if state.selected { ctx.colors.accent_fg } else { ctx.colors.text };
                ctx.quad(br, theme.control_radius, fill, ctx.tx, ctx.clip);
                let tr = Rect::new(br.x + theme.gap_md, br.y + (br.height - theme.line_height_md) * 0.5, (br.width - 12.0).max(8.0), theme.line_height_md);
                ctx.text(state.label.as_ref(), tr, theme.font_caption, fg, theme.weight_regular, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
                ctx.record(ElementKind::Button, br, None);
                ctx.record(ElementKind::TextRun, tr, Some(state.label.as_ref()));
                if state.enabled {
                    ctx.push_action_hit(br, UiAction::Invoke { command: state.id });
                }
            }
            _ => {}
        }
    }

    let more_r = bounds_to_rect(fitted.more).translate(rect.x, rect.y);
    if !more_r.is_empty() {
        ctx.quad(more_r, theme.control_radius, ctx.colors.control_fill, ctx.tx, ctx.clip);
        let ir = Rect::new(more_r.x + (more_r.width - theme.icon_md) * 0.5, more_r.y + (more_r.height - theme.icon_md) * 0.5, theme.icon_md, theme.icon_md);
        ctx.icon(ir, "layer-more-symbolic", ctx.colors.text, ctx.tx, ctx.clip);
        ctx.record(ElementKind::Button, more_r, None);
        ctx.record(ElementKind::Icon, ir, Some("layer-more-symbolic"));
        if ctx.interactive {
            ctx.hits.push(
                more_r.translate(ctx.translation[0], ctx.translation[1]),
                true,
                None,
                HitTarget::ToolbarTile { panel, tile_id, control: ToolbarControl::ToolOptions { style } },
            );
        }
    }
}

fn is_toolbar_control_selected(snapshot: &UiSnapshot, control: ToolbarControl) -> bool {
    match control {
        ToolbarControl::Command { command } => snapshot.commands.iter().find(|c| c.id == command).is_some_and(|c| c.selected),
        ToolbarControl::Brush { id } => snapshot.brush.brush.preset == id,
        _ => false,
    }
}
