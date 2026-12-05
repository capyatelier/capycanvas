use accesskit::{Action, Node, Role};
use ctk::a11y::{SliderA11ySpec, ak_rect, keyed_node, slider_node};
use ctk::{DoubleClickTracker, Interaction, PointerPhase, Update, hash_key};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::RgbSpace;
use layer_ui::{
    ColorAction, ColorContactKind, ColorContactScope, ColorPanelLayout, ColorReadout, ColorSlot, ContextTarget,
    ColorWheelGeometry, ColorWheelPart, ContactPhase, HdrIntensityArc, MessageId,
    PanelScrollMeasurement, UiAction,
};
use layer_ui_kit::components::charts::{
    HdrSwatchTileSpec, SWATCH_BG_HALO, SWATCH_FG_HALO, hdr_headroom,
    paint_color_hdr_arc_overlay, paint_color_readout, paint_color_shape_button,
    paint_color_utility_button, paint_color_wheel,
    paint_hdr_swatch_tile,
};
use layer_ui_kit::metrics::color::*;

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelMeasureContext, PanelModule, PanelPart,
     linear_srgb_from_rgb_color, bind_panel_button, PanelButtonOptions,
};

pub(crate) fn wheel_rect(stage: Rect, offset: [f32; 2], size: f32) -> Rect {
    Rect::new(stage.x + offset[0], stage.y + offset[1], size, size)
}

fn edit_button_key() -> u64 { hash_key((4u8, 0u64)) }

enum ColorDrag {
    Wheel { wheel_rect: Rect, size: f32, part: ColorWheelPart },
    HdrArc { stage_rect: Rect, size: f32, range: [f32; 2] },
}

#[derive(PartialEq)]
enum ColorClick { Intensity(layer_ui::ColorEditContext), Slot(layer_ui::ColorEditContext) }

pub struct ColorPanel {
    drag: Option<(ColorContactScope, ColorDrag)>,
    last_click: DoubleClickTracker<ColorClick>,
    pressed_slot: Option<(ColorSlot, layer_ui::ColorEditContext)>,
    pending_release_seq: Option<u64>,
}

fn color_contact(scope: ColorContactScope, phase: ContactPhase, action: Option<ColorAction>) -> AppIntent {
    AppIntent::from(UiAction::ScopedColorContact { scope, phase, action })
}
fn local_pt(r: Rect, pos: [f32; 2]) -> [f32; 2] { [pos[0] - r.x, pos[1] - r.y] }
fn color_layout(width: f32, hdr: bool) -> Option<ColorPanelLayout> {
    if hdr { ColorPanelLayout::with_hdr(width) } else { ColorPanelLayout::new(width) }
}

impl Default for ColorPanel { fn default() -> Self { Self::new() } }
impl ColorPanel {
    pub fn new() -> Self {
        Self { drag: None, last_click: DoubleClickTracker::new(), pressed_slot: None, pending_release_seq: None }
    }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.drag.is_some() || self.pending_release_seq.is_some() }

    fn editable_slot(part: &PanelPart) -> Option<ColorSlot> {
        match part.button_action()? {
            UiAction::Color { action: ColorAction::Select { slot: slot @ (ColorSlot::Foreground | ColorSlot::Background) } } => Some(*slot),
            _ => None,
        }
    }

    fn context_menu(&mut self, part: Option<&PanelPart>, anchor: Rect, point: Option<[f32; 2]>, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        let (Some(part), Some(snap)) = (part, ctx.snapshot) else { return Update::ignored() };
        let (target, base_node, anchor) = match part {
            PanelPart::ColorWheelStage { wheel_offset, wheel_size, .. } => {
                let wheel = wheel_rect(anchor, *wheel_offset, *wheel_size);
                if point.is_some_and(|pos| !wheel.contains(pos)) { return Update::ignored(); }
                (ContextTarget::ColorWheel, COLOR_WHEEL_NODE_ID, wheel)
            }
            _ => {
                let Some(slot) = Self::editable_slot(part) else { return Update::ignored(); };
                let Some(node) = crate::panel_ctx::panel_button_base_node(layer_ui::Panel::Color, &part.key()) else { return Update::ignored(); };
                (ContextTarget::ColorSlot { slot }, node, anchor)
            }
        };
        let (Some(context), Some(model)) = (snap.color_menu_context, snap.color_panel_menu(target)) else { return Update::ignored(); };
        self.last_click.clear();
        let node = ctx.scoped_node(base_node);
        let anchor = point.map_or(anchor, |p| Rect::new(p[0], p[1], 1.0, 1.0));
        Update::intent(AppIntent::OpenContextMenu { key: crate::AppPopupKey::ColorContext { target, context: context.edit },
            model, anchor, opener: Some((ctx.panel_mount, Some(node))) }).with_focus(node)
    }

    fn start_drag(&mut self, scope: ColorContactScope, drag: ColorDrag, action: ColorAction) -> Update<AppIntent> {
        (self.drag, self.pending_release_seq) = (Some((scope, drag)), None);
        Update::intent(color_contact(scope, ContactPhase::Down, Some(action))).with_capture()
    }
    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        self.last_click.clear();
        self.pressed_slot = None;
        self.pending_release_seq = None;
        let Some((scope, _)) = self.drag.take() else { return Update::ignored() };
        Update::intent(color_contact(scope, ContactPhase::Cancel, None)).with_release()
    }
}

impl PanelModule for ColorPanel {

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ColorPanelLayout::fit(ctx.inner_width, None, 0., ctx.snapshot.is_float_document)
            .map_or(ctx.inner_width, |fit| fit.height.ceil());
        (h + ctx.metrics.spacing.panel_inset * 2., None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let pad = m.spacing.panel_inset;
        let colors = &snapshot.brush.colors;
        let inner_w = (body.width - pad * 2.0).max(MIN_BODY_SIZE);
        let inner_h = (body.height - pad * 2.0).max(MIN_BODY_SIZE);
        let hdr = snapshot.is_float_document;
        let (size, layout) = if let Some(fit) = ColorPanelLayout::fit(inner_w, Some(inner_h), 0.0, hdr) {
            (fit.size, fit.layout)
        } else {
            let fb = inner_w.min(inner_h).clamp(FALLBACK_MIN_SIZE, FALLBACK_MAX_SIZE);
            let Some(l) = color_layout(fb, hdr) else { return };
            (fb, l)
        };
        let stage_h = layout.height();
        let origin_x = body.x + (body.width - size) * 0.5;
        let origin_y = body.y + pad + ((inner_h - stage_h).max(0.0) * 0.5).min(pad);
        let stage_r = Rect::new(origin_x, origin_y, size, stage_h);
        let at = |b: [f32; 4]| Rect::new(origin_x + b[0], origin_y + b[1], b[2], b[3]);
        let lin = linear_srgb_from_rgb_color;

        let wheel_r = at(layout.wheel);
        let ev = if hdr { colors.hdr_intensity() } else { 0.0 };
        let headroom = hdr_headroom(hdr, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors.hdr_depth()));

        let stage_part = PanelPart::ColorWheelStage {
            stage_size: size, wheel_offset: [wheel_r.x - stage_r.x, wheel_r.y - stage_r.y],
            wheel_size: wheel_r.width, shape: colors.shape, hdr_range, hdr_sensitive: !colors.transparent(),
            context: snapshot.color_menu_context.map(|receipt| receipt.edit),
        };
        let wheel_node = ctx.scoped_node(COLOR_WHEEL_NODE_ID);
        let wheel_bounds = ctx.paint.resolve_hit_rect(wheel_r).map(|(r, _)| r.intersect(ctx.visible_clip()));
        let loc = &snapshot.settings.localization;
        let stage_world = ctx.bind_control(stage_r, stage_part, wheel_node, CursorIcon::Crosshair, crate::panel_ctx::MountedFocus::Numeric, None, |hit, world| {
            let mut node = Node::new(Role::ColorWell);
            node.set_label(&*loc.text(MessageId::WORKSPACE_CONTROL_COLOR_WHEEL));
            node.set_bounds(ak_rect(wheel_bounds.unwrap_or(world)));
            node.add_action(Action::Focus);
            node.add_action(Action::ShowContextMenu);
            (crate::targets::A11yBinding::PanelButton(hit), node)
        });
        if ctx.declares_a11y() && let (Some(bounds), Some([min, max]), Some(context)) =
            (stage_world, hdr_range, snapshot.color_menu_context.map(|live| live.edit))
        {
            let node = keyed_node(HDR_ARC_NODE_ID.0, (ctx.panel_mount, context));
            let bounds = bounds.intersect(ctx.visible_clip());
            if !colors.transparent() { ctx.bind_a11y(node, crate::targets::A11yBinding::HdrIntensity(context)); }
            ctx.declare(None, node, || {
                let mut slider = slider_node(&SliderA11ySpec { author_id: "color-hdr-intensity", label: &loc.text(MessageId::NATIVE_COLOR_INTENSITY_EV),
                    hit_rect: bounds, track: Rect::ZERO, value: f64::from(ev), min: f64::from(min), max: f64::from(max), step: HdrIntensityArc::STEP });
                slider.remove_action(Action::Focus);
                if colors.transparent() {
                    slider.set_disabled();
                    for action in [Action::SetValue, Action::Increment, Action::Decrement] { slider.remove_action(action); }
                }
                slider
            });
        }

        paint_color_wheel(&mut ctx.paint, ctx.theme, wheel_r, colors, headroom, rendition);
        ctx.record(ElementKind::CustomDrawing, wheel_r, None);

        if let Some(range) = hdr_range
            && let Some((ev_r, ev_text)) = paint_color_hdr_arc_overlay(&mut ctx.paint, ctx.theme, stage_r, body, 0.0, range, ev, lin(colors.picker_base()), headroom, rendition)
        {
            ctx.record(ElementKind::Slider, stage_r, None);
            ctx.record(ElementKind::TextRun, ev_r, Some(ev_text.as_str()));
        }

        let loc = &snapshot.settings.localization;
        let fg = (ColorSlot::Foreground, MessageId::COMMANDS_FOREGROUND_COLOR, at(layout.foreground), Some(lin(colors.foreground)), SWATCH_FG_HALO);
        let bg = (ColorSlot::Background, MessageId::COMMANDS_BACKGROUND_COLOR, at(layout.background), Some(lin(colors.background)), SWATCH_BG_HALO);
        let tr = (ColorSlot::Transparent, MessageId::COMMANDS_TRANSPARENT_PAINT, at(layout.transparent), None, SWATCH_BG_HALO);
        let order = if colors.front_swatch() == ColorSlot::Background { [fg, bg, tr] } else { [bg, fg, tr] };
        for (slot, label, rect, lin_rgba, halo) in order {
            let key = hash_key((1u8, std::mem::discriminant(&slot)));
            let st = ctx.interaction_for_circle_action(key, None);
            let spec = HdrSwatchTileSpec::circle(rect, lin_rgba, slot == ColorSlot::Transparent, headroom, rendition, halo, colors.slot == slot, st);
            paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
            ctx.record(ElementKind::Button, rect, None);
            bind_panel_button(ctx, rect, key, UiAction::Color { action: ColorAction::Select { slot } }, &loc.text(label),
                PanelButtonOptions { circle: true, cursor: CursorIcon::Default, context_menu: matches!(slot, ColorSlot::Foreground | ColorSlot::Background), toggled: Some(colors.slot == slot), ..Default::default() });
        }

        for ((r, rot), s) in layout.shapes.into_iter().zip(layout.shape_rotations).zip(colors.other_shapes()) {
            let (rect, key) = (at(r), hash_key((2u8, std::mem::discriminant(&s))));
            let st = ctx.interaction_for_circle_action(key, None);
            paint_color_shape_button(&mut ctx.paint, ctx.theme, rect, s, rot, st);
            ctx.record(ElementKind::Button, rect, None);
            let label = layer_ui::NativeCaption::ColorShape { shape: s }.message(loc);
            bind_panel_button(ctx, rect, key, UiAction::Color { action: ColorAction::Shape { shape: s } }, &label,
                PanelButtonOptions { circle: true, ..Default::default() });
        }

        let (swap_r, swap_k) = (at(layout.swap), hash_key(3u8));
        let swap_st = ctx.interaction_for_circle_action(swap_k, None);
        paint_color_utility_button(&mut ctx.paint, ctx.theme, swap_r, "layer-color-swap-symbolic", swap_st);
        ctx.record(ElementKind::Button, swap_r, None);
        bind_panel_button(ctx, swap_r, swap_k, UiAction::Color { action: ColorAction::Swap },
            &loc.text(MessageId::COMMANDS_SWAP_FOREGROUND_AND_BACKGROUND), PanelButtonOptions { circle: true, ..Default::default() });

        let (edit_r, edit_enabled, edit_k) = (at(layout.edit), !colors.transparent(), edit_button_key());
        let edit_st = if edit_enabled { ctx.interaction_for_circle_action(edit_k, None) } else { Interaction::DISABLED };
        paint_color_utility_button(&mut ctx.paint, ctx.theme, edit_r, "document-edit-symbolic", edit_st);
        ctx.record(ElementKind::Button, edit_r, Some("document-edit-symbolic"));
        let label = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_EDIT);
        bind_panel_button(ctx, edit_r, edit_k, UiAction::ColorSlotMenu { slot: colors.slot, library: false }, &label, PanelButtonOptions { circle: true, enabled: edit_enabled, ..Default::default() });

        let (readout_r, vals) = (at(layout.readout), colors.readout_text());
        let readout_key = hash_key(5u8);
        let oog = colors.readout_out_of_gamut(RgbSpace::Srgb, snapshot.preview_sdr);
        let state = ctx.interaction_for_action(readout_key, None);
        paint_color_readout(&mut ctx.paint, ctx.theme, readout_r, &vals, colors.readout == ColorReadout::Rgb, oog, state);
        let description = colors.picker_description_localized(RgbSpace::Srgb, hdr, loc);
        bind_panel_button(ctx, readout_r, readout_key, UiAction::Color { action: ColorAction::ToggleReadout }, &description,
            PanelButtonOptions {
                author_id: Some("color-readout"),
                hit_mask: Some(ctk_scene::HitMask::OutsideCircle {
                    center: [readout_r.width, readout_r.height],
                    radius: ColorPanelLayout::readout_hit_radius(readout_r.width),
                }),
                ..Default::default()
            });
        ctx.record(ElementKind::TextRun, readout_r, Some(vals[0].as_str()));


    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(slot) = part.and_then(Self::editable_slot) && let Some(snap) = ctx.snapshot {
                        let Some(context) = snap.color_menu_context.map(|live| live.edit) else { return Update::ignored(); };
                        if self.last_click.record(ColorClick::Slot(context.for_slot(slot)), event.pos, event.now_ns) {
                            return Update::intent(AppIntent::from(UiAction::ColorSlotMenu { slot, library: false }));
                        }
                        self.pressed_slot = Some((slot, context));
                        return Update::consumed().with_capture().with_long_press();
                    }
                    let Some(PanelPart::ColorWheelStage { stage_size, wheel_offset, wheel_size, shape, hdr_range, hdr_sensitive, context: Some(context) }) = part else {
                        return Update::ignored();
                    };
                    let Some(live) = ctx.snapshot.and_then(|s| s.color_menu_context).map(|receipt| receipt.edit) else { return Update::ignored(); };
                    let context = *context;
                    let wheel_rect = wheel_rect(hit_rect, *wheel_offset, *wheel_size);
                    let wheel_pt = local_pt(wheel_rect, event.pos);
                    if let Some(wp) = ColorWheelGeometry::new(*wheel_size).and_then(|g| g.hit_shape(wheel_pt, *shape)) {
                        let scope = ColorContactScope::new(ctx.alloc_action_seq(), context, ColorContactKind::Wheel);
                        if !scope.matches(live) { return Update::ignored(); }
                        return self.start_drag(scope, ColorDrag::Wheel { wheel_rect, size: *wheel_size, part: wp }, ColorAction::PickWheel { part: wp, point: wheel_pt, size: *wheel_size });
                    }
                    let stage_pt = local_pt(hit_rect, event.pos);
                    if let Some(range) = *hdr_range && *hdr_sensitive
                        && let Some(arc) = HdrIntensityArc::new(*stage_size).filter(|a| a.contains(stage_pt))
                    {
                        let scope = ColorContactScope::new(ctx.alloc_action_seq(), context, ColorContactKind::Intensity);
                        if !scope.matches(live) { return Update::ignored(); }
                        if self.last_click.record(ColorClick::Intensity(context), event.pos, event.now_ns) {
                            return Update::intent(color_contact(scope, ContactPhase::Down, Some(ColorAction::HdrIntensity { stops: 0.0 })))
                                .with_intent(color_contact(scope, ContactPhase::Up, None));
                        }
                        return self.start_drag(scope, ColorDrag::HdrArc { stage_rect: hit_rect, size: *stage_size, range }, ColorAction::HdrIntensity { stops: arc.value(stage_pt, range) });
                    }
                    Update::consumed()
                }
                PointerPhase::Move => match self.drag {
                    Some((scope, ColorDrag::Wheel { wheel_rect, size, part })) => Update::intent(color_contact(scope, ContactPhase::Move, Some(ColorAction::PickWheel { part, point: local_pt(wheel_rect, event.pos), size }))),
                    Some((scope, ColorDrag::HdrArc { stage_rect, size, range })) => HdrIntensityArc::new(size).map_or_else(Update::consumed, |arc| {
                        Update::intent(color_contact(scope, ContactPhase::Move, Some(ColorAction::HdrIntensity { stops: arc.value(local_pt(stage_rect, event.pos), range) })))
                    }),
                    None => Update::ignored(),
                },
                PointerPhase::Up => {
                    if let Some((slot, expected)) = self.pressed_slot.take() {
                        let live = ctx.snapshot.and_then(|s| s.color_menu_context).map(|receipt| receipt.edit);
                        if live != Some(expected) || part.and_then(Self::editable_slot) != Some(slot) {
                            self.last_click.clear();
                            return Update::consumed().with_release();
                        }
                    }
                    let Some((scope, _)) = self.drag.take() else { return Update::ignored() };
                    self.pending_release_seq = Some(ctx.alloc_action_seq());
                    Update::intent(color_contact(scope, ContactPhase::Up, None)).with_release()
                }
                PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
            },
            PanelEvent::SecondaryClick { event, part, hit_rect, ctx } => self.context_menu(part, hit_rect, Some(event.pos), ctx),
            PanelEvent::LongPress { event, part, hit_rect, ctx } => {
                let Some((_, expected)) = self.pressed_slot else { return Update::ignored(); };
                if ctx.snapshot.and_then(|s| s.color_menu_context).is_some_and(|live| live.edit == expected) {
                    self.context_menu(part, hit_rect, Some(event.pos), ctx)
                } else { Update::ignored() }
            }
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => self.context_menu(Some(part), anchor, None, ctx),
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, .. } => {
                if self.pending_release_seq.is_some_and(|s| snapshot.acked_action_seq >= s) { self.pending_release_seq = None; }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}
