use layer_ui::{
    Axis, DockLayout, GroupPlacement, Panel, PanelScrollMeasurement, ToolOption, ToolOptionsStyle,
    ToolbarControl, UiAction, UiSnapshot, tool_options_layout,
};
use ctk_scene::{ClipNode, Radii, Rect, TextAlign};
use ctk::{EventResponse, PointerEvent, PointerPhase, SliderGroup, SliderStyle, Span, place};

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::a11y::toolbars::toolbar_tile_label;
use crate::a11y::{panel_slug, toolbar_tile_node_id};
use crate::hit::HitTarget;
use ctk::a11y::labeled_button;
use crate::panel_ctx::{
    MenuButtonRowProps, PaintTarget, PanelContentContext, paint_menu_button_row,
    paint_toolbar_slider, resolve_slider_fill_and_text,
};
use crate::panels::{
    AppMsg, AppSliderGroup, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelView,
    handle_action_button_pointer, handle_slider_group_pointer,
};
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
    let mut tiles = Vec::new();
    for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
        let r = Rect::new(body.x + tb.x, body.y + tb.y, tb.width, tb.height);
        if r.is_empty() {
            continue;
        }
        if tile.control == ToolbarControl::Divider {
            let div = if group.axis == Axis::Vertical {
                Rect::new(r.x + theme.spacing.md, r.y + r.height * 0.5 - 0.5, (r.width - 12.0).max(4.0), theme.spacing.separator)
            } else {
                Rect::new(r.x + r.width * 0.5 - 0.5, r.y + theme.spacing.md, theme.spacing.separator, (r.height - 12.0).max(4.0))
            };
            ctx.quad(div, 0.0, ctx.colors.divider.0, ctx.tx, ctx.clip);
            continue;
        }
        if let ToolbarControl::ToolOptions { style } = tile.control {
            if let Some(more) = paint_toolbar_tool_options(ctx, group.active, tile.id, style, group.axis, r) {
                tiles.push((more, tile.id, tile.control));
            }
            continue;
        }
        if paint_toolbar_slider(ctx, tile.id, tile.control, group.axis, r, radius) {
            continue;
        }
        let selected = is_toolbar_control_selected(ctx.snapshot, tile.control);
        let fill = if selected { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
        ctx.quad(r, radius.min(r.width.min(r.height) * 0.5), fill, ctx.tx, ctx.clip);
        if tile.control == ToolbarControl::Color {
            let sw = (r.width - 12.0).min(r.height - 12.0).max(10.0);
            let sw_r = place(r, Span::Center { size: sw }, Span::Center { size: sw });
            ctx.record(ElementKind::Button, r, Some("color"));
            ctx.record(ElementKind::CustomDrawing, sw_r, None);
            ctx.circle(sw_r, ctx.snapshot.brush.brush.color, ctx.colors.border.0, theme.border.emphasis, ctx.tx, ctx.clip);
        } else {
            let isz = icon_sz.min(r.width - theme.spacing.lg).min(r.height - theme.spacing.lg).max(theme.icon.xs);
            let icon_r = place(r, Span::Center { size: isz }, Span::Center { size: isz });
            let icon_name = tile.control.icon();
            let tint = if selected { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
            ctx.record(ElementKind::Button, r, Some(icon_name));
            ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
            ctx.icon(icon_r, icon_name, tint, ctx.tx, ctx.clip);
            if tile.control.has_variants() {
                let tri = theme.icon_variant_badge.min(r.width * 0.35).min(r.height * 0.35);
                let tri_r = Rect::new(r.max_x() - tri - theme.spacing.xs, r.max_y() - tri - theme.spacing.xs, tri, tri);
                let badge_tint = if selected { ctx.colors.accent_fg.0 } else { ctx.colors.secondary_text.with_alpha(0.75).to_array() };
                ctx.record(ElementKind::Icon, tri_r, Some("layer-tool-group-symbolic"));
                ctx.icon(tri_r, "layer-tool-group-symbolic", badge_tint, ctx.tx, ctx.clip);
            }
        }
        if ctx.interactive {
            ctx.out.hits.push(r, true, None, HitTarget::ToolbarTile { panel: group.active, tile_id: tile.id, control: tile.control });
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
            paint_grip_dots(
                gr,
                GripDotsStyle {
                    axis: group.axis,
                    color: ctx.colors.secondary_text.0,
                    tx: ctx.tx,
                    clip: Some(ctx.clip),
                    effect: ctx.effect,
                },
                &theme,
                &mut ctx.out.list,
            );
            if ctx.interactive {
                ctx.out.hits.push(
                    gr,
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
) -> Option<Rect> {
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
    let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, theme.spacing.sm);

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
                    let lr = Rect::new(r.x + theme.spacing.xs, r.y + (r.height - theme.typography.body.line_height) * 0.5, lw, theme.typography.body.line_height);
                    ctx.label(setting.label.as_ref(), lr, theme.typography.caption.size, ctx.colors.text.0, ctx.tx, ctx.clip);
                    ctx.record(ElementKind::TextRun, lr, Some(setting.label.as_ref()));
                }
                let track_h = SliderStyle::new(&theme).track_height;
                let track_r = Rect::new(r.x + lw + theme.spacing.sm, r.y + (r.height - track_h) * 0.5, (r.width - lw - 44.0).max(24.0), track_h);
                let thumb_tx = ctx.slider_thumb(&slider_id, ctx.tx, track_r, false, fill);
                ctx.quad(track_r, track_h * 0.5, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
                let track_clip = ctx.out.clips.push(ClipNode { parent: Some(ctx.clip), rect: track_r, radii: Radii::uniform(track_h * 0.5), transform: ctx.tx });
                ctx.quad(Rect::new(track_r.x - track_r.width, track_r.y, track_r.width, track_r.height), track_h * 0.5, ctx.colors.accent.0, thumb_tx, track_clip);
                let vr = Rect::new(track_r.max_x() + theme.spacing.sm, r.y + (r.height - theme.typography.body.line_height) * 0.5, 36.0, theme.typography.body.line_height);
                ctx.text(text.as_str(), vr, theme.typography.sm.size, ctx.colors.secondary_text.0, theme.typography.body.weight, TextAlign::End, Some(1), ctx.tx, ctx.clip);
                ctx.record(ElementKind::Slider, track_r, None);
                ctx.record(ElementKind::TextRun, vr, Some(text.as_str()));
                let hit = Rect::new(track_r.x, r.y, track_r.width, r.height);
                ctx.bind_slider(slider_id, thumb_tx, track_r, false, Some((hit, None)), &setting.numeric, value);
            }
            ToolOption::Choice { segmented, items, .. } => {
                if *segmented {
                    let count = items.len().max(1);
                    let bw = ((r.width - (count - 1) as f32 * theme.spacing.xs) / count as f32).max(20.0);
                    ctx.record(ElementKind::Segmented, r, None);
                    for (idx, item) in items.iter().enumerate() {
                        let br = Rect::new(r.x + idx as f32 * (bw + theme.spacing.xs), r.y + theme.spacing.sm, bw, (r.height - theme.spacing.lg).max(20.0));
                        let fill = if item.selected { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
                        let tint = if item.selected { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
                        ctx.quad(br, theme.radius.control, fill, ctx.tx, ctx.clip);
                        let ir = place(br, Span::Center { size: theme.icon.sm }, Span::Center { size: theme.icon.sm });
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
                    paint_menu_button_row(ctx, MenuButtonRowProps { rect: Rect::new(r.x, r.y + theme.spacing.sm, r.width, (r.height - theme.spacing.lg).max(22.0)), icon: sel.map(|i| i.icon), label, target, viewport: rect, action: None });
                }
            }
            ToolOption::Action { state, .. } => {
                let br = Rect::new(r.x, r.y + theme.spacing.sm, r.width, (r.height - theme.spacing.lg).max(22.0));
                let fill = if state.selected { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
                let fg = if state.selected { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
                ctx.quad(br, theme.radius.control, fill, ctx.tx, ctx.clip);
                let tr = Rect::new(br.x + theme.spacing.md, br.y + (br.height - theme.typography.body.line_height) * 0.5, (br.width - 12.0).max(8.0), theme.typography.body.line_height);
                ctx.text(state.label.as_ref(), tr, theme.typography.caption.size, fg, theme.typography.body.weight, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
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
    if more_r.is_empty() {
        return None;
    }
    ctx.quad(more_r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let ir = place(more_r, Span::Center { size: theme.icon.md }, Span::Center { size: theme.icon.md });
    ctx.icon(ir, "layer-more-symbolic", ctx.colors.text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, more_r, None);
    ctx.record(ElementKind::Icon, ir, Some("layer-more-symbolic"));
    if !ctx.interactive {
        return None;
    }
    ctx.out.hits.push(more_r, true, None, HitTarget::ToolbarTile { panel, tile_id, control: ToolbarControl::ToolOptions { style } });
    Some(more_r)
}

fn is_toolbar_control_selected(snapshot: &UiSnapshot, control: ToolbarControl) -> bool {
    match control {
        ToolbarControl::Command { command } => snapshot.commands.iter().find(|c| c.id == command).is_some_and(|c| c.selected),
        ToolbarControl::Brush { id } => snapshot.brush.brush.preset == id,
        _ => false,
    }
}
