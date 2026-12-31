use accesskit::{Action, ActionRequest};
use ctk::{LocalHit, PointerEvent, PointerPhase, Update};
use layer_core::TiltAxes;
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, PressureCalibrationAction, PressureCalibrationView, TiltCalibrationAction, TiltCalibrationView,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::curve::{CurveDirections, CurveEditor, curve_form_actions};
use layer_ui_kit::components::form::{Caption, CellSpacing, Form, FormAction, FormBlock, FormControl, FormEvent, FormHost, FormOption, FormPart, FormPress, OptionFace, FormTarget};
use layer_ui_kit::components::header::{ids::FloatingPanelId, overlays::{FloatingPanel, PageButton, PageButtonKind, PanelFooter, PanelHost, mount_panel}};
use layer_ui_kit::CapyButton;

use crate::dialogs::{DialogItem, cell};
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState, MeasuredSurface};
use crate::overlays::OverlayPart;
use crate::panels::AppIntent;
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::property_nodes::PropertyTarget;

const AXES: [&str; 3] = ["layer-flip-horizontal-symbolic", "layer-flip-vertical-symbolic", "layer-swap-orientation-symbolic"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalibrationItem { Grip, Close, Curve, Sensitivity, Spacer, Axes, Reset, Cancel, Apply }

#[derive(Default)]
pub(crate) struct CalibrationHost {
    pub(crate) form: FormHost<DialogItem>,
    natural_width: std::cell::Cell<f32>,
    drag: Option<ctk::DirectDrag<()>>,
    points: layer_ui_kit::components::curve::CurveTapState,
}

impl CalibrationHost {
    #[cfg(test)]
    pub(crate) fn has_held_grip(&self) -> bool {
        self.drag.as_ref().is_some_and(ctk::DirectDrag::is_held)
    }
}

#[derive(Clone, Copy)]
enum Calibration<'a> {
    Pressure(&'a PressureCalibrationView),
    Tilt(&'a TiltCalibrationView),
}

impl<'a> Calibration<'a> {
    fn of(snap: Option<&'a UiSnapshot>) -> Option<Self> {
        let snap = snap?;
        (*snap.tilt_calibration).as_ref().map(Self::Tilt).or_else(|| (*snap.pressure_calibration).as_ref().map(Self::Pressure))
    }

    fn panel(self) -> &'a PressureCalibrationView {
        match self { Self::Pressure(view) => view, Self::Tilt(view) => &view.panel }
    }

    fn tilt(self) -> Option<&'a TiltCalibrationView> {
        match self { Self::Tilt(view) => Some(view), Self::Pressure(_) => None }
    }

    fn target(self) -> CurveEditorTarget {
        match self {
            Self::Pressure(view) => CurveEditorTarget::Pressure { id: view.id },
            Self::Tilt(view) => CurveEditorTarget::Tilt { id: view.panel.id },
        }
    }

    fn action(self, action: PressureCalibrationAction) -> UiAction {
        match self {
            Self::Pressure(view) => UiAction::PressureCalibration { id: view.id, action },
            Self::Tilt(view) => UiAction::TiltCalibration { id: view.panel.id, action: TiltCalibrationAction::Panel { action } },
        }
    }
}

fn item(item: CalibrationItem) -> DialogItem { DialogItem::Calibration(item) }

fn button(calibration_item: CalibrationItem, label: &str, class: CapyButton, enabled: bool) -> PageButton<'_, DialogItem> {
    PageButton { item: part(calibration_item, FormTarget::Activate), label, icon: None, kind: PageButtonKind::Text, class, enabled }
}
fn close_button(panel: &PressureCalibrationView) -> PageButton<'_, DialogItem> {
    PageButton {
        icon: None,
        kind: PageButtonKind::Close,
        ..button(CalibrationItem::Close, &panel.close, CapyButton::Standard, true)
    }
}

fn part(calibration: CalibrationItem, target: FormTarget) -> FormPart<DialogItem> { FormPart { item: item(calibration), target } }

pub(crate) fn curve_epoch(snap: Option<&UiSnapshot>) -> Option<(bool, u32, u64)> {
    let cal = Calibration::of(snap)?;
    Some((cal.tilt().is_some(), cal.panel().id, cal.panel().editor.controls.epoch))
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool {
    if ctx.frame().resolved.is_some_and(|r| r.phone.is_some()) {
        return ctx.state().phone.sheet.owns(|kind| kind == layer_ui::PhoneSheetKind::Calibration);
    }
    Calibration::of(ctx.frame().snapshot).is_some()
}

pub(crate) fn sync(state: &mut HostState, snap: Option<&UiSnapshot>, focused: Option<accesskit::NodeId>, font_size: f32) {
    let page = Calibration::of(snap).map_or(0, |calibration| ctk::hash_key(("calibration", calibration.panel().id, calibration.tilt().is_some())));
    state.calibration.form.sync((page, 0), std::iter::empty(), focused, font_size);
    ctk::DirectDrag::reconcile_slot(&mut state.calibration.drag, 0, snap.map_or(0, |s| s.acked_action_seq));
}

fn form<'a>(calibration: Calibration<'a>) -> Form<'a, DialogItem> {
    let panel = calibration.panel();
    let tilt = calibration.tilt();
    let sensitivity = [(&panel.firmer, "layer-minus-symbolic", panel.firmer_enabled), (&panel.lighter, "layer-plus-symbolic", panel.lighter_enabled)]
        .map(|(label, icon, enabled)| FormAction { label, icon, text: tilt.is_none(), flat: false, enabled }).into();
    let (caption, grow) = if tilt.is_some() { (Caption::Before, 0.0) } else { (Caption::Hidden, 1.0) };
    let mut controls = vec![cell(item(CalibrationItem::Sensitivity), tilt.map_or("", |tilt| &tilt.sensitivity), FormControl::Actions(sensitivity), caption, grow)];
    if let Some(tilt) = tilt {
        let axes = [(&tilt.reverse_horizontal, tilt.axes.reverse_horizontal), (&tilt.reverse_vertical, tilt.axes.reverse_vertical), (&tilt.swap_axes, tilt.axes.swap)]
            .into_iter().zip(AXES).map(|((label, selected), icon)| FormOption { label, face: OptionFace::Icon(icon), selected, enabled: true }).collect();
        controls.push(cell(item(CalibrationItem::Spacer), "", FormControl::Value(""), Caption::Hidden, 1.0));
        controls.push(cell(item(CalibrationItem::Axes), &tilt.direction, FormControl::Options(axes), Caption::Before, 0.0));
    }
    let blocks = vec![
        FormBlock::Curve { id: item(CalibrationItem::Curve), curve: CurveEditor { view: &panel.editor, white: None, disabled: false,
            directions: tilt.map(|tilt| CurveDirections { input: tilt.input_direction, adjusted: tilt.adjusted_direction }), histogram: &[] },
            square: tilt.is_some(), readouts: None, reset: &panel.reset },
        FormBlock::Inline { cells: controls, spacing: CellSpacing::Group },
    ];
    Form { blocks }
}

pub(crate) fn build(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Calibration) else { return };
    if let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) {
        if !inputs.read(|ctx| ctx.state().phone.sheet.owns(|k| k == layer_ui::PhoneSheetKind::Calibration)) { return; }
        let _cal_pressure = inputs.read_shared(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::Calibration).or(ctx.frame().snapshot)?;
            Some(s.pressure_calibration.clone())
        });
        let _cal_tilt = inputs.read_shared(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::Calibration).or(ctx.frame().snapshot)?;
            Some(s.tilt_calibration.clone())
        });
        let _snap_key = inputs.read(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::Calibration).or(ctx.frame().snapshot)?;
            Some((
                s.revision,
                crate::phone::filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
            ))
        });
        let _layout_ext = inputs.read(move |ctx| {
            crate::phone::sheet_retained_key(ctx, &phone, layer_ui::PhoneSheetKind::Calibration, ctx.state().phone.keyboard_focused)
        });
        let _theme = inputs.read(|ctx| ctx.frame().theme);
        let _scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
        let _open_footer_menu = inputs.read(|ctx| crate::overlays::open_canvas_menu(ctx.state()));
        inputs.publish((out, mount), |ctx, (out, mount)| {
            let (frame, state) = (ctx.frame(), ctx.state());
            let Some(phone) = frame.resolved.and_then(|r| r.phone.as_ref()) else { return };
            let Some(snap) = state.phone.sheet.retiring_snapshot(|k| k == layer_ui::PhoneSheetKind::Calibration).or(frame.snapshot) else { return };
            let Some(calibration) = Calibration::of(Some(snap)) else { return };
            let panel = calibration.panel();
            let base_policy = state.phone.sheet.policy(phone, layer_ui::PhoneSheetKind::Calibration, state.phone.keyboard_focused);
            let base_rect = layer_ui_kit::bounds_to_rect(base_policy.layout.open);
            let probe = FloatingPanel {
                id: FloatingPanelId::Calibration,
                motion: ctk::DialogMotion { transform: state.allocator.id_for(PropertyTarget::Surface(FloatingPanelId::Calibration.node())), present: ctk::Presented::Panel, pull: None },
                page: state.calibration.form.page(state.allocator.id_for(PropertyTarget::DialogPage(FloatingPanelId::Calibration.node()))),
                bounds: base_rect, narrow: true, modal: false, start: None,
                eyebrow: calibration.tilt().map_or("", |tilt| &tilt.device), title: &panel.title, title_tooltip: "", title_part: None, name: None, name_error: None, title_button: None, search: None, search_clear: None,
                grip: part(CalibrationItem::Grip, FormTarget::Activate),
                tools: vec![close_button(panel)],
                tool_rule_before: None, side: None, form: form(calibration), form_head: None, form_style: layer_ui_kit::components::form::FormStyle::Panel, scroll: state.calibration.form.scroll(), rail_scroll: None, strip: None, pool: &state.allocator,
                scroll_key: PropertyTarget::Scroll(OverlayScroll::Calibration.key()), slider_key: PropertyTarget::FormSlider, pad: None, toggle_bar: None,
                scrollbars: frame.scrollbars, stack: None,
                end_inset: 0.0,
                footer: PanelFooter { lead: 1, buttons: vec![button(CalibrationItem::Reset, &panel.reset, CapyButton::Standard, true),
                    button(CalibrationItem::Cancel, &panel.cancel, CapyButton::Standard, true),
                    button(CalibrationItem::Apply, &panel.apply, CapyButton::Accent, calibration.tilt().is_none_or(|tilt| tilt.ready))] },
            };
            let sheet_theme = crate::phone::sheet_theme(&frame.theme, layer_ui::PhoneSheetKind::Calibration, snap);
            let content_w = probe.form.natural_width(out, &sheet_theme, probe.form_style);
            let content_h = probe.natural_height(out, &sheet_theme);
            let natural = layer_ui_kit::components::phone_sheet::sheet_natural_extent(&base_policy, content_w, content_h, 0.0, &sheet_theme);
            let loc = &snap.settings.localization;
            let (presented, built) = crate::phone::paint_overlay_phone_sheet(
                out, state, &sheet_theme, phone, layer_ui::PhoneSheetKind::Calibration, snap, frame.now_ns,
                ComponentKey::Calibration, mount, FloatingPanelId::Calibration.node(),
                DialogItem::Calibration(CalibrationItem::Grip), Some(ctk_scene::CursorIcon::Grab), false,
                |out, _, local, content, _| {
                    out.pen_surface(content);
                    let embedded = FloatingPanel { bounds: local.fixed_content_rect(), ..probe };
                    let mut missing = Vec::new();
                    let parts = mount_panel::<_, UiAction, _, _>(out, ComponentKey::Calibration, mount, loc, &sheet_theme, &embedded, PanelHost::Embedded { parent: FloatingPanelId::Calibration.node(), grip: local.grip_hit, phone_sheet: true }, &mut missing);
                    Some((parts, ()))
                },
            );
            let parts = built.map_or_else(ctk::PartTable::new, |(p, ())| p);
            if !presented.retiring {
                out.a11y_owned(Some(layer_ui_kit::components::header::ids::ROOT_NODE_ID), FloatingPanelId::Calibration.node(), ComponentKey::Calibration, || {
                    ctk::a11y::container_node(accesskit::Role::Dialog, "floating-panel", &panel.title, ctk::a11y::ak_rect(presented.sample.open_rect), Vec::new())
                });
            }
            state.phone.sheet.set_natural_open(layer_ui::PhoneSheetKind::Calibration, natural);
            state.calibration.natural_width.set(0.0);
            state.reports.surfaces.publish_natural(MeasuredSurface::Floating(FloatingPanelId::Calibration), natural);
            state.parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
        });
        return;
    }
    let ctx = inputs.current_frame();
    let (frame, state) = (ctx.frame(), ctx.state());
    let Some(snap) = frame.snapshot else { return };
    let Some(calibration) = Calibration::of(Some(snap)) else { return };
    let panel = calibration.panel();
    let rect = layer_ui_kit::bounds_to_rect(panel.bounds);
    let floating = FloatingPanel {
        id: FloatingPanelId::Calibration,
        motion: ctk::DialogMotion { transform: state.allocator.id_for(PropertyTarget::Surface(FloatingPanelId::Calibration.node())), present: ctk::Presented::Panel, pull: None },
        page: state.calibration.form.page(state.allocator.id_for(PropertyTarget::DialogPage(FloatingPanelId::Calibration.node()))),
        bounds: state.calibration.drag.as_ref().map_or(rect, |d| d.clamped_rect([rect.width, rect.height], frame.viewport, frame.now_ns)), narrow: false, modal: panel.dialog.modal,
        start: None,
        eyebrow: calibration.tilt().map_or("", |tilt| &tilt.device), title: &panel.title, title_tooltip: "", title_part: None, name: None, name_error: None, title_button: None, search: None, search_clear: None,
        grip: part(CalibrationItem::Grip, FormTarget::Activate),
        tools: vec![close_button(panel)],
        tool_rule_before: None,
        side: None, form: form(calibration), form_head: None, form_style: layer_ui_kit::components::form::FormStyle::Panel, scroll: state.calibration.form.scroll(), rail_scroll: None, strip: None, pool: &state.allocator,
        scroll_key: PropertyTarget::Scroll(OverlayScroll::Calibration.key()), slider_key: PropertyTarget::FormSlider, pad: None, toggle_bar: None,
        scrollbars: frame.scrollbars,
        stack: None,
        end_inset: 0.0,
        footer: PanelFooter { lead: 1, buttons: vec![button(CalibrationItem::Reset, &panel.reset, CapyButton::Standard, true),
            button(CalibrationItem::Cancel, &panel.cancel, CapyButton::Standard, true),
            button(CalibrationItem::Apply, &panel.apply, CapyButton::Accent, calibration.tilt().is_none_or(|tilt| tilt.ready))] },
    };
    let theme = frame.theme.for_drawer(Some(panel.drawer_scale()));
    let natural = [floating.natural_width(out, &theme), floating.natural_height(out, &theme)];
    if !panel.placed {
        inputs.publish(natural, |ctx, natural| publish_natural(ctx.state(), natural));
        return;
    }
    out.pen_surface(floating.bounds);
    let loc = &frame.snapshot.expect("calibration requires snapshot").settings.localization;
    let mut missing = Vec::new();
    let parts = mount_panel::<_, UiAction, _, _>(out, ComponentKey::Calibration, mount, loc, &theme, &floating, PanelHost::Floating { viewport: frame.viewport }, &mut missing);
    inputs.publish((mount, parts, natural), |ctx, (mount, parts, natural)| {
        publish_natural(ctx.state(), natural);
        ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
    });
}

fn publish_natural(state: &HostState, [width, height]: [f32; 2]) {
    state.calibration.natural_width.set(width);
    state.reports.surfaces.publish_natural(MeasuredSurface::Floating(FloatingPanelId::Calibration), height);
}

pub(crate) fn measure(state: &HostState, snap: Option<&UiSnapshot>, viewport: [f32; 2]) -> Option<UiAction> {
    let calibration = Calibration::of(snap)?;
    let natural = state.reports.surfaces.natural(MeasuredSurface::Floating(FloatingPanelId::Calibration)).unwrap_or(0.0);
    let extent = layer_ui::calibration_extent(viewport, [state.calibration.natural_width.get(), natural]);
    Some(calibration.action(PressureCalibrationAction::Measure { extent, viewport }))
}

fn activate(calibration: Calibration<'_>, part: FormPart<DialogItem>) -> Option<UiAction> {
    use CalibrationItem as C;
    let DialogItem::Calibration(calibration_item) = part.item else { return None };
    Some(match (calibration_item, part.target) {
        (C::Close | C::Cancel, _) => calibration.action(PressureCalibrationAction::Cancel),
        (C::Apply, _) => calibration.action(PressureCalibrationAction::Apply),
        (C::Curve | C::Reset, FormTarget::Activate) => UiAction::CurveEditor { target: calibration.target(), action: CurveEditorAction::Reset },
        (C::Sensitivity, FormTarget::Option(index)) => calibration.action(PressureCalibrationAction::Sensitivity { lighter: index == 1 }),
        (C::Axes, FormTarget::Option(index)) => {
            let tilt = calibration.tilt()?;
            let axes = tilt.axes;
            let axes = match index {
                0 => TiltAxes { reverse_horizontal: !axes.reverse_horizontal, ..axes },
                1 => TiltAxes { reverse_vertical: !axes.reverse_vertical, ..axes },
                _ => TiltAxes { swap: !axes.swap, ..axes },
            };
            UiAction::TiltCalibration { id: tilt.panel.id, action: TiltCalibrationAction::Axes { axes } }
        }
        _ => return None,
    })
}

fn form_update(ctx: &mut CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>) -> Update<AppIntent> {
    let snap = ctx.snapshot_arc();
    let Some(calibration) = Calibration::of(snap.as_deref()) else { return update.flat_map(|_| Update::consumed()) };
    update.flat_map(|event| match event {
        FormEvent::Contact { item: DialogItem::Calibration(CalibrationItem::Curve), press, .. } => {
            let actions = curve_form_actions(&calibration.panel().editor, &event, &mut ctx.state_mut().calibration.points);
            actions.into_iter().fold(Update::consumed(), |mut update, mut action| {
                match &mut action {
                    CurveEditorAction::Contact { phase, contact, .. } => {
                        let Some(cid) = press.and_then(|p| ctx.state_mut().running_edits.step(crate::panels::STREAM_CALIBRATION, *phase, p)) else { return update; };
                        *contact = Some(cid);
                    }
                    CurveEditorAction::RemoveAt { first_point: Some(_), contact, .. } => {
                        if let Some(p) = press {
                            let Some(cid) = ctx.state().running_edits.get(p) else { return update; };
                            *contact = Some(cid);
                        }
                    }
                    _ => {}
                }
                update.push_intent(AppIntent::from(UiAction::CurveEditor { target: calibration.target(), action }));
                update
            })
        }
        FormEvent::Key { item: DialogItem::Calibration(CalibrationItem::Curve), .. } =>
            curve_form_actions(&calibration.panel().editor, &event, &mut ctx.state_mut().calibration.points).into_iter().fold(Update::consumed(), |mut update, action| {
                update.push_intent(AppIntent::from(UiAction::CurveEditor { target: calibration.target(), action }));
                update
            }),
        FormEvent::Escape(_) => Update::intent(AppIntent::from(calibration.action(PressureCalibrationAction::Cancel))),
        FormEvent::Press(node) => click(ctx, node).unwrap_or_else(Update::consumed),
        _ => Update::consumed(),
    })
}

fn part_update(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>) -> Update<AppIntent> {
    let node = OverlayPart::Form(part).node();
    let update = Calibration::of(ctx.snapshot()).and_then(|calibration| activate(calibration, part))
        .map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)));
    match node { Some(node) => update.with_focus(node), None => update }
}

fn click(ctx: &CapyEventCtx<'_>, node: accesskit::NodeId) -> Option<Update<AppIntent>> {
    let part = ctx.hits().iter().find_map(|(_, hit)| ctx.parts().with_overlay(*hit, |part| match part {
        OverlayPart::Form(form) if part.node() == Some(node) => Some(*form),
        _ => None,
    }).flatten())?;
    Some(part_update(ctx, part))
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    if let Some(h) = hit && let Some(upd) = crate::phone::overlay_footer_pointer_update(ctx, h, ev) {
        return upd;
    }
    let down_hit = hit.filter(|_| ev.phase == PointerPhase::Down);
    let pressed = down_hit.and_then(|h| {
        let part = ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten()?;
        Some((part, ctx.rect_of(h)?))
    });
    if ctx.layout().resolved.as_ref().is_some_and(|r| r.phone.is_some()) {
        let on_grip = pressed.is_some_and(|(part, _)| part.item == item(CalibrationItem::Grip));
        let layout = ctx.layout_arc();
        if let Some(upd) = crate::phone::handle_sheet_grip_pointer(ctx.state_mut(), &layout, ev, on_grip, false) {
            return upd;
        }
    }
    let viewport = ctx.layout().viewport;
    let snap = ctx.snapshot_arc();
    let Some(calibration) = Calibration::of(snap.as_deref()) else { return Update::ignored() };
    let grip = pressed.filter(|(part, _)| part.item == item(CalibrationItem::Grip)).map(|_| [calibration.panel().bounds.x, calibration.panel().bounds.y]);
    let state = ctx.state_mut();
    if let Some(step) = ctk::DirectDrag::track_slot(&mut state.calibration.drag, || grip.map(|a| ((), a)), ev, || state.shell.next_action_seq()) {
        let phase = match step { ctk::DirectStep::Down => ContactPhase::Down, ctk::DirectStep::Move => ContactPhase::Move, ctk::DirectStep::Up(_) => ContactPhase::Up, ctk::DirectStep::Cancel => ContactPhase::Cancel };
        let update = Update::intent(AppIntent::from(calibration.action(PressureCalibrationAction::Drag { phase, position: ev.pos, viewport }))).with_rebuild();
        return match step { ctk::DirectStep::Down => update.with_capture(), ctk::DirectStep::Move => update, _ => update.with_release() };
    }
    let focused = ctx.focused();
    let state = ctx.state_mut();
    let (form, shell) = (&mut state.calibration.form, &mut state.shell);
    let contact = form.input(pressed.map(|(part, rect)| FormPress { part, rect, slider: None, reorder: None }), ev, focused, || shell.next_action_seq());
    let mut update = form_update(ctx, contact);
    if update.consumed || ev.phase != PointerPhase::Down { return update; }
    update.merge(match pressed {
        Some((part, _)) => part_update(ctx, part),
        None => Update::consumed(),
    });
    update
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &ctk::KeyPress) -> Update<AppIntent> {
    let focused = ctx.focused();
    let surface = (focused.is_some() && focused == OverlayPart::Form(part(CalibrationItem::Curve, FormTarget::Surface)).node()).then_some(item(CalibrationItem::Curve));
    if surface.is_none() && ctk::dialog_key(key) == ctk::DialogKey::Swallow { return Update::ignored(); }
    let now = ctx.now_ns();
    let form = ctx.state_mut().calibration.form.key(focused, surface, key, now);
    form_update(ctx, form)
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    (req.action == Action::Click).then(|| click(ctx, req.target_node)).flatten()
}
