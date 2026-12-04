use accesskit::{Action, Node, NodeId, Role};
use ctk::a11y::ak_rect;
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, EffectAction, LayerAction, Panel,
    PanelScrollMeasurement, PropertyKind, UiAction,
};
use ctk_scene::{Radii, Rect, TextAlign};
use ctk::{EventResponse, PointerEvent, PointerPhase, ScrollView, SliderGroup, ToggleSwitch, WidgetStyle};
use crate::SliderId;

use crate::a11y::CURVE_PLOT_BASE;
use crate::hit::HitTarget;
use crate::inventory::ElementKind;
use crate::panel_ctx::{
    MenuButtonRowProps, NumericSliderProps, PaintTarget, PanelContentContext,
    paint_gradient_bar_def, paint_menu_button_row, paint_numeric_slider, scroll_keys,
};
use crate::panels::{
    AppMsg, AppSliderGroup, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelView,
    handle_scroll_view_pointer, handle_slider_group_pointer, srgb_from_rgb_color,
};

struct CurveDrag {
    layer_id: u64,
    key: String,
    epoch: u64,
    rect: Rect,
}

pub struct PropertiesPanel {
    sliders: AppSliderGroup,
    scroll: ScrollView<AppMsg>,
    curve_drag: Option<CurveDrag>,
}

impl PropertiesPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| {
                matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. })
            }),
            scroll: ScrollView::new(scroll_keys::PROPERTIES),
            curve_drag: None,
        }
    }
}

impl PanelView for PropertiesPanel {
    fn panel(&self) -> Panel {
        Panel::Properties
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::DOCUMENT_PROPERTIES
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let rows_h: f32 = ctx
            .snapshot
            .document
            .layer_properties
            .controls
            .iter()
            .map(|c| match c.kind {
                PropertyKind::Number { .. } => ctx.theme.prop_number_measure_height,
                PropertyKind::Curve => ctx.theme.prop_curve_measure_height,
                PropertyKind::Gradient => ctx.theme.prop_gradient_measure_height,
                _ => ctx.theme.control_height + ctx.theme.spacing.md,
            })
            .sum();
        let h = ctx.theme.spacing.panel_inset * 2.0 + 22.0 + ctx.theme.control_height + ctx.theme.spacing.lg + rows_h;
        (
            h,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn has_extra_interaction(&self) -> bool {
        self.curve_drag.is_some()
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_properties_panel(ctx, body);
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
        match event.phase {
            PointerPhase::Down => {
                if let Some(HitTarget::CurvePlot {
                    layer_id,
                    key,
                    epoch,
                    rect,
                    ..
                }) = hit
                {
                    let point = [event.pos[0] - rect.x, event.pos[1] - rect.y];
                    let extent = [rect.width.max(1.0), rect.height.max(1.0)];
                    self.curve_drag = Some(CurveDrag {
                        layer_id: *layer_id,
                        key: key.clone(),
                        epoch: *epoch,
                        rect: *rect,
                    });
                    return EventResponse::action(AppMsg::Ui(UiAction::CurveEditor {
                        target: CurveEditorTarget::Effect {
                            layer: *layer_id,
                            key: key.clone(),
                        },
                        action: CurveEditorAction::Contact {
                            epoch: *epoch,
                            phase: ContactPhase::Down,
                            point,
                            extent,
                        },
                    }))
                    .with_capture();
                }
            }
            PointerPhase::Move => {
                if let Some(drag) = self.curve_drag.as_ref() {
                    let point = [event.pos[0] - drag.rect.x, event.pos[1] - drag.rect.y];
                    let extent = [drag.rect.width.max(1.0), drag.rect.height.max(1.0)];
                    return EventResponse::action(AppMsg::Ui(UiAction::CurveEditor {
                        target: CurveEditorTarget::Effect {
                            layer: drag.layer_id,
                            key: drag.key.clone(),
                        },
                        action: CurveEditorAction::Contact {
                            epoch: drag.epoch,
                            phase: ContactPhase::Move,
                            point,
                            extent,
                        },
                    }));
                }
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                if let Some(drag) = self.curve_drag.take() {
                    let point = [event.pos[0] - drag.rect.x, event.pos[1] - drag.rect.y];
                    let extent = [drag.rect.width.max(1.0), drag.rect.height.max(1.0)];
                    let phase = if event.phase == PointerPhase::Cancel {
                        ContactPhase::Cancel
                    } else {
                        ContactPhase::Up
                    };
                    return EventResponse::action(AppMsg::Ui(UiAction::CurveEditor {
                        target: CurveEditorTarget::Effect {
                            layer: drag.layer_id,
                            key: drag.key,
                        },
                        action: CurveEditorAction::Contact {
                            epoch: drag.epoch,
                            phase,
                            point,
                            extent,
                        },
                    }));
                }
            }
            PointerPhase::Leave => {}
        }
        handle_scroll_view_pointer(&mut self.scroll, event, hit, ctx)
    }
}

pub fn paint_properties_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 32.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let inner_w = (body.width - pad * 2.0).max(16.0);
    let viewport = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(16.0));
    let props = &ctx.snapshot.document.layer_properties;
    let controls_h: f32 = props
        .controls
        .iter()
        .map(|c| {
            let sec = if c.section.is_some() { theme.prop_section_height } else { 0.0 };
            sec + match c.kind {
                PropertyKind::Number { .. } => theme.prop_number_measure_height,
                PropertyKind::Curve => theme.prop_curve_row_height,
                PropertyKind::Gradient => theme.prop_gradient_row_height,
                _ => theme.control_height + theme.spacing.md,
            }
        })
        .sum();
    let header_h = 24.0
        + if !props.layer_type.is_empty() || props.add_filter.is_some() { theme.control_height + theme.spacing.md } else { 0.0 }
        + if props.pages.len() > 1 || !props.actions.is_empty() { theme.control_height + theme.spacing.md } else { 0.0 };
    let content_h = (header_h + controls_h + 12.0).max(viewport.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::PROPERTIES, viewport, content_h);

    let mut y = viewport.y;
    let title = if !props.title.is_empty() {
        props.title.as_str()
    } else if !props.name.is_empty() {
        props.name.as_str()
    } else {
        "Properties"
    };
    let title_r = Rect::new(viewport.x, y, inner_w, theme.typography.title.line_height);
    ctx.text(title, title_r, theme.typography.title.size, ctx.colors.text.0, theme.typography.title.weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
    ctx.record(ElementKind::TextRun, title_r, Some(title));
    y += 24.0;

    if !props.layer_type.is_empty() || props.add_filter.is_some() {
        let row_h = theme.control_height;
        let btn_w = if props.add_filter.is_some() { (inner_w * 0.56).clamp(84.0, 148.0) } else { 0.0 };
        if !props.layer_type.is_empty() {
            let type_r = Rect::new(viewport.x, y + theme.spacing.pad_compact, (inner_w - btn_w - theme.spacing.md).max(24.0), theme.typography.header.line_height);
            ctx.label(props.layer_type.as_str(), type_r, theme.typography.caption.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
            ctx.record(ElementKind::TextRun, type_r, Some(props.layer_type.as_str()));
        }
        if let Some(menu) = &props.add_filter {
            let btn_r = Rect::new(viewport.max_x() - btn_w, y, btn_w, row_h);
            paint_menu_button_row(ctx, MenuButtonRowProps { rect: btn_r, icon: Some("layer-add-filter-symbolic"), label: menu.title.as_str(), target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y), viewport, action: None });
        }
        y += row_h + theme.spacing.md;
    }

    if props.pages.len() > 1 || !props.actions.is_empty() {
        let row_h = theme.control_height;
        let mut x = viewport.x;
        if props.pages.len() > 1 {
            let label = props
                .page
                .as_deref()
                .and_then(|id| props.pages.iter().find(|p| p.id == id))
                .or_else(|| props.pages.first())
                .map_or("Page", |p| p.label.as_str());
            let pw = (inner_w * 0.45).clamp(64.0, 140.0);
            paint_menu_button_row(ctx, MenuButtonRowProps { rect: Rect::new(x, y, pw, row_h), icon: None, label, target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y), viewport, action: None });
            x += pw + theme.spacing.sm;
        }
        for act in &props.actions {
            let aw = (act.label.len() as f32 * 7.0 + 20.0).clamp(36.0, 110.0);
            if x + aw > viewport.max_x() {
                break;
            }
            let ar = Rect::new(x, y, aw, row_h);
            ctx.quad(ar, theme.radius.control, ctx.colors.control_fill.0, scroll_tx, scroll_clip);
            let tr = Rect::new(ar.x + theme.spacing.md, ar.y + theme.spacing.md, (ar.width - 12.0).max(8.0), theme.typography.label.line_height);
            ctx.text(act.label.as_str(), tr, theme.typography.caption.size, ctx.colors.text.0, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
            ctx.record(ElementKind::Button, ar, None);
            ctx.record(ElementKind::TextRun, tr, Some(act.label.as_str()));
            ctx.push_scrolled_action_hit(ar, viewport, scroll_id, scroll_y, UiAction::Effect { action: act.action.clone() });
            x += aw + theme.spacing.sm;
        }
        y += row_h + theme.spacing.md;
    }

    let mut last_section: Option<&str> = None;
    let layer_id = props.layer.unwrap_or(0);
    let widget_style = WidgetStyle::new(&theme);
    let mut curve_seq = 0;
    for control in &props.controls {
        if let Some(sec) = control.section.as_deref() {
            if last_section != Some(sec) {
                last_section = Some(sec);
                let sr = Rect::new(viewport.x, y + theme.spacing.xs, inner_w, theme.typography.label.line_height);
                ctx.text(sec, sr, theme.typography.caption.size, ctx.colors.secondary_text.0, theme.typography.title.weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, sr, Some(sec));
                y += theme.prop_section_height;
            }
        }
        match &control.kind {
            PropertyKind::Number { numeric } => {
                let row_h = theme.prop_number_row_height;
                let value = match control.value { EffectValue::Number(v) => v, _ => 0.0 };
                let slider_id = if control.key == "opacity" {
                    SliderId::LayerOpacity(layer_id)
                } else {
                    SliderId::LayerProperty { layer: layer_id, key: control.key.clone() }
                };
                paint_numeric_slider(ctx, NumericSliderProps { id: slider_id, label: control.label.as_str(), numeric, base_value: value, rect: Rect::new(viewport.x, y, inner_w, row_h), target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y) });
                y += row_h + theme.spacing.sm;
            }
            PropertyKind::Toggle => {
                let row_h = theme.control_height;
                let on = matches!(control.value, EffectValue::Toggle(true));
                let lr = Rect::new(viewport.x, y + theme.spacing.md, (inner_w - 48.0).max(20.0), theme.typography.label.line_height);
                ctx.label(control.label.as_str(), lr, theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                let sw_r = Rect::new(viewport.max_x() - theme.prop_toggle_width, y + (row_h - theme.prop_toggle_height) * 0.5, theme.prop_toggle_width, theme.prop_toggle_height);
                let colors = ctx.colors;
                ctx.paint_widget(&mut ToggleSwitch { colors, style: &widget_style, rect: sw_r, on }, scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                ctx.record(ElementKind::Toggle, sw_r, None);
                if !control.disabled && layer_id != 0 {
                    ctx.push_scrolled_action_hit(
                        sw_r,
                        viewport,
                        scroll_id,
                        scroll_y,
                        UiAction::Effect {
                            action: EffectAction::Set {
                                layer: layer_id,
                                key: control.key.clone(),
                                value: EffectValue::Toggle(!on),
                            },
                        },
                    );
                }
                y += row_h + theme.spacing.md;
            }
            PropertyKind::Choice { options } => {
                let row_h = theme.control_height;
                let idx = match control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                let chosen = options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                let label_w = (inner_w * 0.42).clamp(48.0, 108.0);
                let lr = Rect::new(viewport.x, y + theme.spacing.md, label_w, theme.typography.label.line_height);
                ctx.label(control.label.as_str(), lr, theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                let dd_r = Rect::new(viewport.x + label_w + theme.spacing.sm, y, (inner_w - label_w - theme.spacing.sm).max(40.0), row_h);
                let next_idx = if options.is_empty() { 0 } else { (idx + 1) % options.len() };
                let action = (!control.disabled && layer_id != 0 && options.len() > 1).then(|| {
                    if control.key == "blend" {
                        UiAction::Layer {
                            action: LayerAction::Blend {
                                id: layer_id,
                                value: layer_core::LayerBlend::ALL
                                    .get(next_idx)
                                    .copied()
                                    .unwrap_or(layer_core::LayerBlend::Normal)
                                    .code(),
                            },
                        }
                    } else {
                        UiAction::Effect {
                            action: EffectAction::Set {
                                layer: layer_id,
                                key: control.key.clone(),
                                value: EffectValue::Choice(next_idx as u32),
                            },
                        }
                    }
                });
                paint_menu_button_row(ctx, MenuButtonRowProps { rect: dd_r, icon: None, label: chosen, target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y), viewport, action });
                y += row_h + theme.spacing.md;
            }
            PropertyKind::Color { .. } => {
                let row_h = theme.control_height;
                let lr = Rect::new(viewport.x, y + theme.spacing.md, (inner_w - 48.0).max(24.0), theme.typography.label.line_height);
                ctx.label(control.label.as_str(), lr, theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                let sw_r = Rect::new(viewport.max_x() - theme.prop_swatch_width, y + theme.spacing.xs, theme.prop_swatch_width, row_h - theme.spacing.sm);
                let fill = match control.value { EffectValue::Color(c) => srgb_from_rgb_color(c), _ => [0.5, 0.5, 0.5, 1.0] };
                ctx.bordered_quad(sw_r, theme.radius.md, fill, ctx.colors.border.0, theme.border.standard, scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                ctx.record(ElementKind::Button, sw_r, None);
                y += row_h + theme.spacing.md;
            }
            PropertyKind::Curve => {
                let plot_r = Rect::new(viewport.x, y, inner_w, theme.prop_curve_plot_height);
                ctx.bordered_quad(plot_r, theme.radius.control, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.standard, scroll_tx, scroll_clip);
                let pts = if !control.plot.is_empty() { control.plot.as_slice() } else { &[[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]][..] };
                for pt in pts.iter().step_by((pts.len() / 24).max(1)) {
                    let px = plot_r.x + theme.spacing.md + pt[0].clamp(0.0, 1.0) * (plot_r.width - 12.0);
                    let py = plot_r.max_y() - theme.spacing.md - pt[1].clamp(0.0, 1.0) * (plot_r.height - 12.0);
                    ctx.circle(Rect::new(px - 2.0, py - 2.0, 4.0, 4.0), ctx.colors.accent.0, [0.0; 4], 0.0, scroll_tx, scroll_clip);
                }
                ctx.record(ElementKind::CustomDrawing, plot_r, None);
                if ctx.interactive && !control.disabled && layer_id != 0 {
                    let sy = plot_r.y - scroll_y;
                    if sy + plot_r.height > viewport.y && sy < viewport.max_y() {
                        let world_r = Rect::new(
                            plot_r.x,
                            sy,
                            plot_r.width,
                            plot_r.height,
                        );
                        let epoch = control.curve.as_ref().map_or(0, |c| c.epoch);
                        ctx.declare(None, NodeId(CURVE_PLOT_BASE + curve_seq), || {
                            let mut curve = Node::new(Role::Canvas);
                            curve.set_author_id(format!("property-{}-curve", control.key));
                            curve.set_label(control.label.as_str());
                            curve.set_bounds(ak_rect(world_r));
                            curve.add_action(Action::Focus);
                            curve
                        });
                        curve_seq += 1;
                        ctx.out.hits.push(
                            world_r,
                            true,
                            Some(scroll_id),
                            HitTarget::CurvePlot {
                                layer_id,
                                key: control.key.clone(),
                                label: control.label.clone(),
                                epoch,
                                rect: world_r,
                            },
                        );
                    }
                }
                let lr = Rect::new(viewport.x, plot_r.max_y() + theme.spacing.sm, inner_w, theme.typography.label.line_height);
                ctx.label(control.label.as_str(), lr, theme.typography.caption.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                y += theme.prop_curve_row_height;
            }
            PropertyKind::Gradient => {
                let bar_r = Rect::new(viewport.x, y, inner_w, theme.prop_gradient_bar_height);
                let default_grad = GradientDefinition::default();
                let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &default_grad };
                paint_gradient_bar_def(ctx, bar_r, Radii::uniform(theme.radius.control), grad, control.gradient.as_ref().map(|g| g.selected), scroll_tx, scroll_clip);
                ctx.record(ElementKind::CustomDrawing, bar_r, None);
                let lr = Rect::new(viewport.x, bar_r.max_y() + 14.0, inner_w, theme.typography.label.line_height);
                ctx.label(control.label.as_str(), lr, theme.typography.caption.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                y += theme.prop_gradient_row_height;
            }
        }
    }
}
