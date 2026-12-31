use accesskit::{Action, Node, Role};
use ctk::a11y::{SliderA11ySpec, ak_rect, keyed_node, slider_node};
use ctk::{Interaction, PointerPhase, PressId, PressMap, Update};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::hdr::SdrRendition;
use layer_ui::{
    ColorAction, ColorContactKind, ColorContactScope, ColorStageContact, ColorPanelLayout, ColorSlot, ContextTarget,
    ContactPhase, HdrIntensityArc, MessageId,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::charts::{ColorPanelButton, ColorPanelPaint, ColorWheelHold, HdrSwatchTileSpec, hdr_headroom, paint_hdr_swatch_tile};
use layer_ui_kit::components::controls::ColorPair;
use layer_ui_kit::components::panel_layout::ColorPanelStage;

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelModule, PanelPart,
    bind_panel_button, PanelButtonOptions,
};

pub(crate) fn hdr_paint(snapshot: &UiSnapshot) -> bool { snapshot.is_float_document && snapshot.brush.colors.hdr_depth().is_float() }

pub(crate) fn snapshot_color_display(snapshot: &UiSnapshot, optimistic: Option<SdrRendition>) -> (f32, SdrRendition) {
    (hdr_headroom(hdr_paint(snapshot), snapshot.display_headroom), optimistic.unwrap_or(snapshot.sdr_rendition))
}

pub(crate) fn color_pair(snapshot: &UiSnapshot, optimistic: Option<SdrRendition>) -> ColorPair {
    let (headroom, rendition) = snapshot_color_display(snapshot, optimistic);
    ColorPair::new(&snapshot.brush.colors, headroom, rendition)
}

impl PanelContentContext<'_> {
    pub(super) fn color_display(&self) -> (f32, SdrRendition) {
        snapshot_color_display(self.snapshot, self.optimistic_sdr)
    }

    pub(super) fn color_swatch(&mut self, rect: Rect, color: Option<layer_core::color::RgbColor>, key: u64, enabled: bool, label: &str) {
        let (headroom, rendition) = self.color_display();
        let rgba = color.map(layer_ui_kit::theme::linear_srgb_from_rgb_color);
        let spec = HdrSwatchTileSpec::tile(rect, rgba, headroom, rendition, false, false, self.action_state(key, enabled));
        paint_hdr_swatch_tile(&mut self.paint, self.theme, &spec);
        self.record(ElementKind::Button, rect, Some(label));
    }
}

pub struct ColorPanel {
    drag: PressMap<(ColorContactScope, Option<ColorStageContact>)>,
    pressed_slot: PressMap<(ColorSlot, layer_ui::ColorEditContext)>,
    pending_release_seq: Option<u64>,
}

fn color_contact(scope: ColorContactScope, phase: ContactPhase, action: Option<ColorAction>) -> AppIntent {
    AppIntent::from(UiAction::ScopedColorContact { scope, phase, action })
}
impl Default for ColorPanel { fn default() -> Self { Self::new() } }
impl ColorPanel {
    pub fn new() -> Self {
        Self { drag: PressMap::new(), pressed_slot: PressMap::new(), pending_release_seq: None }
    }

    pub(crate) fn editable_slot(part: &PanelPart) -> Option<ColorSlot> {
        match part.button_action()? {
            UiAction::Color { action: ColorAction::Select { slot: slot @ (ColorSlot::Foreground | ColorSlot::Background) } } => Some(*slot),
            _ => None,
        }
    }

    fn context_menu(&mut self, part: Option<&PanelPart>, anchor: Rect, point: Option<[f32; 2]>, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        let (Some(part), Some(snap)) = (part, ctx.snapshot) else { return Update::ignored() };
        let (target, base_node, anchor) = match part {
            PanelPart::ColorWheelStage { wheel, .. } => {
                let wheel = wheel.translate(anchor.x, anchor.y);
                if point.is_some_and(|pos| !wheel.contains(pos)) { return Update::ignored(); }
                (ContextTarget::ColorWheel, COLOR_WHEEL_NODE_ID, wheel)
            }
            _ => {
                let Some(slot) = Self::editable_slot(part) else { return Update::ignored(); };
                let Some(node) = crate::panel_ctx::panel_button_base_node(layer_ui::Panel::Color, &part.key()) else { return Update::ignored(); };
                (ContextTarget::ColorSlot { slot }, node, anchor)
            }
        };
        let Some(context) = snap.color_menu_context else { return Update::ignored(); };
        let node = ctx.scoped_node(base_node);
        let anchor = point.map_or(anchor, ctk::overlay::pointer_anchor);
        let menu = crate::popup::MenuSource::Published(crate::popup::AppPopupKey::ColorContext { target, context: context.edit });
        Update::intent(menu.open(anchor, Some((ctx.panel_mount, Some(node))))).with_focus(node)
    }

    fn start_drag(&mut self, press: PressId, scope: ColorContactScope, cid: layer_ui::ContactId, drag: Option<ColorStageContact>, action: ColorAction) -> Update<AppIntent> {
        self.drag.insert(press, (scope, drag));
        self.pending_release_seq = None;
        Update::intent(color_contact(scope.with_contact(Some(cid)), ContactPhase::Down, Some(action))).with_capture()
    }
    fn cancel_press(&mut self, event: &ctk::PointerEvent, edits: &crate::host::RunningEdits) -> Update<AppIntent> {
        if let Some(press) = self.pressed_slot.resolve(event) {
            let _ = self.pressed_slot.take(press);
        }
        if let Some(press) = self.drag.resolve(event)
            && let Some((scope, _)) = self.drag.take(press)
        {
            self.pending_release_seq = None;
            let mut upd = Update::consumed().with_release();
            if let Some(cid) = edits.get(press) {
                upd.push_intent(color_contact(scope.with_contact(Some(cid)), ContactPhase::Cancel, None));
            }
            return upd;
        }
        Update::ignored()
    }
}

impl PanelModule for ColorPanel {
    fn has_extra_interaction(&self) -> bool { !self.drag.is_empty() || self.pending_release_seq.is_some() }


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let colors = &snapshot.brush.colors;
        let hdr = hdr_paint(snapshot);
        let Some(stage) = ColorPanelStage::fit(body, hdr, &m) else { return; };
        let (stage_r, layout) = (stage.rect, &stage.layout);

        let wheel_r = stage.part(layout.wheel);
        let ev = if hdr { colors.hdr_intensity() } else { 0.0 };
        let (headroom, rendition) = ctx.color_display();
        let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors.hdr_depth()));

        let stage_part = PanelPart::ColorWheelStage {
            stage_size: stage_r.width, wheel: Rect::from_array(layout.wheel), shape: colors.shape, hdr_range, hdr_sensitive: !colors.transparent(),
            context: snapshot.color_menu_context.map(|receipt| receipt.edit),
        };
        let wheel_node = ctx.scoped_node(COLOR_WHEEL_NODE_ID);
        let wheel_bounds = ctx.paint.resolve_hit_rect(wheel_r).map(|(r, _)| r.intersect(ctx.visible_clip()));
        let loc = &snapshot.settings.localization;
        let stage_world = ctx.bind_control(stage_r, stage_part, crate::panel_ctx::MountedFocus::Numeric.control(wheel_node, CursorIcon::Default), None, |hit, world| {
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

        let hold = snapshot.color_hold.as_ref().filter(|(scope, _)| self.drag.values().any(|(held, _)| *held == scope.with_contact(None))).map(|(_, hold)| hold);
        let hold = ColorWheelHold { key: ctk::hash_key(("color-panel-wheel", ctx.panel_mount)), hold };
        let caption = stage.paint_picker(&mut ctx.paint, ctx.theme, colors, headroom, rendition, ev, hdr_range, hold);
        ctx.record(ElementKind::CustomDrawing, wheel_r, None);
        if let Some((rect, text)) = caption {
            ctx.record(ElementKind::Slider, stage_r, None);
            ctx.record(ElementKind::TextRun, rect, Some(&text));
            ctx.status_label(rect, ctk::hash_key("color-hdr-caption"), || "color-hdr-caption".into(), &text);
        }

        for item in stage.buttons(colors) {
            let key = match item.kind {
                ColorPanelButton::Swatch(slot @ (ColorSlot::Foreground | ColorSlot::Background)) => {
                    ctk::hash_key((item.key(), snapshot.color_menu_context.map(|live| live.edit.for_slot(slot))))
                }
                _ => item.key(),
            };
            let enabled = item.enabled(colors);
            let state = if !enabled { Interaction::DISABLED } else if item.circle() {
                ctx.interaction_for_circle_action(key, None)
            } else { ctx.interaction_for_action(key, None) };
            let rect = item.rect;
            match item.paint(&mut ctx.paint, ctx.theme, colors, headroom, rendition, snapshot.preview_sdr, state) {
                ColorPanelPaint::Button(text) => ctx.record(ElementKind::Button, rect, text),
                ColorPanelPaint::Readout(Some((caption, readings))) if ctx.declares_a11y() || !ctx.output.inventory.is_empty() => {
                    ctx.status_label(caption, ctk::hash_key("color-readout-caption"), || "color-readout-caption".into(), colors.readout_label());
                    for (index, (bounds, text)) in readings.into_iter().zip(colors.readout_text()).enumerate() {
                        ctx.record(ElementKind::TextRun, bounds, Some(&text));
                        ctx.status_label(bounds, ctk::hash_key(("color-readout", index)), || format!("color-readout-{index}"), &text);
                    }
                }
                ColorPanelPaint::Readout(_) => {}
            }
            let mut options = PanelButtonOptions { circle: item.circle(), enabled, ..Default::default() };
            let action = match item.kind {
                ColorPanelButton::Swatch(slot) => {
                    options.context_menu = matches!(slot, ColorSlot::Foreground | ColorSlot::Background);
                    options.toggled = Some(colors.slot == slot);
                    ColorAction::Select { slot }
                }
                ColorPanelButton::Shape(shape, _) => ColorAction::Shape { shape },
                ColorPanelButton::Swap => ColorAction::Swap,
                ColorPanelButton::Edit => {
                    bind_panel_button(ctx, rect, key, UiAction::ColorSlotMenu { slot: colors.slot, library: false },
                        &item.label(colors, hdr, loc), options);
                    continue;
                }
                ColorPanelButton::Readout => {
                    options.author_id = Some("color-readout");
                    options.hit_shape = Some(ctk::paint::MountedHitShape::Mask(ctk_scene::HitMask::OutsideCircle {
                        center: [rect.width, rect.height], radius: ColorPanelLayout::readout_hit_radius(rect.width),
                    }));
                    ColorAction::ToggleReadout
                }
            };
            bind_panel_button(ctx, rect, key, UiAction::Color { action }, &item.label(colors, hdr, loc), options);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(slot) = part.and_then(Self::editable_slot) && let Some(snap) = ctx.snapshot {
                        if self.pressed_slot.held_by_other(event) { return Update::consumed(); }
                        self.pressed_slot.clear();
                        let Some(context) = snap.color_menu_context.map(|live| live.edit) else { return Update::ignored(); };
                        if event.is_double_click() {
                            let live = ctx.live_snapshot.and_then(|s| s.color_menu_context).map(|receipt| receipt.edit);
                            return if live == Some(context) {
                                Update::intent(AppIntent::from(UiAction::ColorSlotMenu { slot, library: false }))
                            } else {
                                Update::consumed().veto_tap()
                            };
                        }
                        self.pressed_slot.insert(event.press_or_alloc(), (slot, context));
                        return Update::consumed().with_capture().with_long_press();
                    }
                    let Some(PanelPart::ColorWheelStage { stage_size, wheel, shape, hdr_range, hdr_sensitive, context: Some(context) }) = part else {
                        return Update::ignored();
                    };
                    if self.drag.held_by_other(event) { return Update::consumed(); }
                    self.drag.clear();
                    let Some(live) = ctx.live_snapshot.and_then(|s| s.color_menu_context).map(|receipt| receipt.edit) else { return Update::ignored(); };
                    let context = *context;
                    let Some(drag) = ColorStageContact::hit([hit_rect.x, hit_rect.y], *stage_size, wheel.to_array(),
                        *shape, *hdr_range, *hdr_sensitive, event.pos) else {
                        return Update::consumed();
                    };
                    let scope = ColorContactScope::new(ctx.alloc_action_seq(), context, drag.kind()).by(layer_ui_kit::pointer_kind(event.source));
                    if !scope.matches(live) { return Update::ignored(); }
                    if drag.kind() == ColorContactKind::Intensity && event.is_double_click() {
                        self.pending_release_seq = Some(ctx.alloc_action_seq());
                        return Update::intent(color_contact(scope, ContactPhase::Down, Some(ColorAction::HdrIntensity { stops: 0.0 })))
                            .with_intent(color_contact(scope, ContactPhase::Up, None));
                    }
                    let press = event.press_or_alloc();
                    drag.action(event.pos).map_or_else(Update::consumed, |action| {
                        let cid = ctx.edits.begin(crate::panels::STREAM_PANEL_COLOR, press);
                        self.start_drag(press, scope, cid, Some(drag), action)
                    })
                }
                PointerPhase::Move => {
                    if self.pressed_slot.resolve(event).is_some() { return Update::consumed(); }
                    let Some(press) = self.drag.resolve(event) else { return Update::ignored(); };
                    let Some((scope, drag)) = self.drag.get(press).copied() else { return Update::ignored(); };
                    let Some(cid) = ctx.edits.get(press) else { return Update::consumed(); };
                    match drag {
                        Some(drag) => drag.action(event.pos).map_or_else(Update::consumed, |action|
                            Update::intent(color_contact(scope.with_contact(Some(cid)), ContactPhase::Move, Some(action)))),
                        None => Update::consumed(),
                    }
                }
                PointerPhase::Up => {
                    if let Some(press) = self.pressed_slot.resolve(event)
                        && let Some((slot, expected)) = self.pressed_slot.take(press)
                    {
                        let live = ctx.live_snapshot.and_then(|s| s.color_menu_context).map(|receipt| receipt.edit);
                        let valid = live == Some(expected) && part.and_then(Self::editable_slot) == Some(slot);
                        if valid && event.is_double_click() {
                            return Update::intent(AppIntent::from(UiAction::ColorSlotMenu { slot, library: false })).with_release();
                        }
                        return if valid { Update::ignored() } else { Update::consumed().with_release().veto_tap() };
                    }
                    let Some(press) = self.drag.resolve(event) else {
                        return if matches!(part, Some(PanelPart::ColorWheelStage { .. })) { Update::ignored().veto_tap() } else { Update::ignored() };
                    };
                    let Some((scope, drag)) = self.drag.take(press) else {
                        return Update::ignored();
                    };
                    let Some(cid) = ctx.edits.get(press) else {
                        return Update::consumed().with_release();
                    };
                    let scope = scope.with_contact(Some(cid));
                    self.pending_release_seq = Some(ctx.alloc_action_seq());
                    if event.is_double_click() && drag.is_some_and(|d| d.kind() == ColorContactKind::Intensity) {
                        return Update::intent(color_contact(scope, ContactPhase::Move, Some(ColorAction::HdrIntensity { stops: 0.0 })))
                            .with_intent(color_contact(scope, ContactPhase::Up, None))
                            .with_release();
                    }
                    Update::intent(color_contact(scope, ContactPhase::Up, None)).with_release()
                }
                PointerPhase::Cancel | PointerPhase::Leave => self.cancel_press(event, ctx.edits),
            },
            PanelEvent::SecondaryClick { event, part, hit_rect, ctx } => self.context_menu(part, hit_rect, Some(event.pos), ctx),
            PanelEvent::LongPress { event, part, hit_rect, ctx } => {
                if let Some(&(_, expected)) = self.pressed_slot.get(event.press)
                    && !ctx.live_snapshot.and_then(|s| s.color_menu_context).is_some_and(|live| live.edit == expected)
                {
                    return Update::ignored();
                }
                self.context_menu(part, hit_rect, Some(event.pos), ctx)
            }
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => self.context_menu(Some(part), anchor, None, ctx),

            PanelEvent::Reconcile { snapshot, .. } => {
                if self.pending_release_seq.is_some_and(|s| snapshot.acked_action_seq >= s) { self.pending_release_seq = None; }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}
