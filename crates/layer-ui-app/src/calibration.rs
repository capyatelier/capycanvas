use accesskit::{Action, ActionRequest};
use ctk::{LocalHit, PointerEvent, PointerPhase, Update};
use layer_core::TiltAxes;
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, PressureCalibrationAction, PressureCalibrationView, TiltCalibrationAction, TiltCalibrationView,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::curve::{CurveDirections, CurveEditor, curve_contact, curve_key, curve_remove};
use layer_ui_kit::components::form::{Form, FormAction, FormBlock, FormControl, FormEvent, FormHost, FormOption, FormPart, OptionFace, FormRow, FormTarget};
use layer_ui_kit::components::header::{ids::FloatingPanelId, overlays::{FloatingPanel, PageButton, PageButtonKind, mount_floating_panel}};
use layer_ui_kit::CapyButton;

use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState, MeasuredSurface};
use crate::overlays::OverlayPart;
use crate::panels::AppIntent;
use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::property_nodes::PropertyTarget;

const AXES: [&str; 3] = ["layer-flip-horizontal-symbolic", "layer-flip-vertical-symbolic", "layer-swap-orientation-symbolic"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalibrationItem { Grip, Close, Curve, Sensitivity, Axes, Cancel, Apply }

#[derive(Default)]
pub(crate) struct CalibrationHost {
    form: FormHost<DialogItem>,
    dragging: bool,
    points: usize,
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
        match self { Self::Pressure(_) => CurveEditorTarget::Pressure, Self::Tilt(_) => CurveEditorTarget::Tilt }
    }

    fn action(self, action: PressureCalibrationAction) -> UiAction {
        match self {
            Self::Pressure(_) => UiAction::PressureCalibration { action },
            Self::Tilt(_) => UiAction::TiltCalibration { action: TiltCalibrationAction::Panel { action } },
        }
    }
}

fn item(item: CalibrationItem) -> DialogItem { DialogItem::Calibration(item) }

fn button(calibration_item: CalibrationItem, label: &str, class: CapyButton, enabled: bool) -> PageButton<'_, DialogItem> {
    PageButton { item: part(calibration_item, FormTarget::Activate), label, icon: None, kind: PageButtonKind::Text, class, enabled }
}
fn part(calibration: CalibrationItem, target: FormTarget) -> FormPart<DialogItem> { FormPart { item: item(calibration), target } }

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool { Calibration::of(ctx.frame().snapshot).is_some() }

pub(crate) fn sync(state: &mut HostState, snap: Option<&UiSnapshot>, focused: Option<accesskit::NodeId>, font_size: f32) {
    let page = Calibration::of(snap).map_or(0, |calibration| ctk::hash_key(("calibration", calibration.tilt().is_some())));
    state.calibration.form.sync((page, 0), std::iter::empty(), focused, font_size);
}

fn form<'a>(calibration: Calibration<'a>) -> Form<'a, DialogItem> {
    let panel = calibration.panel();
    let tilt = calibration.tilt();
    let sensitivity = [(&panel.firmer, "layer-minus-symbolic", panel.firmer_enabled), (&panel.lighter, "layer-plus-symbolic", panel.lighter_enabled)]
        .map(|(label, icon, enabled)| FormAction { label, icon, text: tilt.is_none(), enabled }).into();
    let mut blocks = vec![
        FormBlock::Curve { id: item(CalibrationItem::Curve), curve: CurveEditor { view: &panel.editor, white: None, disabled: false,
            directions: tilt.map(|tilt| CurveDirections { input: tilt.input_direction, adjusted: tilt.adjusted_direction }) },
            square: tilt.is_some(), readouts: None, reset: &panel.reset },
        FormBlock::Row(FormRow { id: item(CalibrationItem::Sensitivity), label: tilt.map_or("", |tilt| &tilt.sensitivity), description: "",
            control: FormControl::Actions(sensitivity), enabled: true }),
    ];
    if let Some(tilt) = tilt {
        let axes = [(&tilt.reverse_horizontal, tilt.axes.reverse_horizontal), (&tilt.reverse_vertical, tilt.axes.reverse_vertical), (&tilt.swap_axes, tilt.axes.swap)]
            .into_iter().zip(AXES).map(|((label, selected), icon)| FormOption { label, face: OptionFace::Icon(icon), selected }).collect();
        blocks.push(FormBlock::Row(FormRow { id: item(CalibrationItem::Axes), label: &tilt.direction, description: "",
            control: FormControl::Options(axes), enabled: true }));
    }
    Form { blocks }
}

pub(crate) fn build(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Calibration) else { return };
    let ctx = inputs.current_frame();
    let (frame, state) = (ctx.frame(), ctx.state());
    let Some(calibration) = Calibration::of(frame.snapshot) else { return };
    let panel = calibration.panel();
    let floating = FloatingPanel {
        id: FloatingPanelId::Calibration,
        motion: ctk::DialogMotion { transform: state.allocator.id_for(PropertyTarget::Surface(FloatingPanelId::Calibration.node())), sheet: false },
        page: state.calibration.form.page(state.allocator.id_for(PropertyTarget::DialogPage(FloatingPanelId::Calibration.node()))),
        bounds: layer_ui_kit::bounds_to_rect(panel.bounds), narrow: false, modal: panel.dialog.modal,
        eyebrow: calibration.tilt().map_or("", |tilt| &tilt.device), title: &panel.title, name: None, rename: None,
        grip: part(CalibrationItem::Grip, FormTarget::Activate),
        tools: vec![PageButton { icon: Some("layer-window-close-symbolic"), ..button(CalibrationItem::Close, &panel.close, CapyButton::Standard, true) }],
        side: None, form: form(calibration), scroll: state.calibration.form.scroll(), pool: &state.allocator,
        scroll_key: PropertyTarget::Scroll(OverlayScroll::Calibration.key()), slider_key: PropertyTarget::FormSlider, pad: None,
        shows_scrollbar: frame.scrollbars.is_some(),
        footer: vec![button(CalibrationItem::Cancel, &panel.cancel, CapyButton::Standard, true),
            button(CalibrationItem::Apply, &panel.apply, CapyButton::Accent, calibration.tilt().is_none_or(|tilt| tilt.ready))],
    };
    let natural = floating.natural_height(out, &frame.theme);
    if !panel.placed {
        inputs.publish(natural, |ctx, natural| ctx.state().reports.surfaces.publish_natural(MeasuredSurface::Floating(FloatingPanelId::Calibration), natural));
        return;
    }
    out.pen_surface(floating.bounds);
    let parts = mount_floating_panel::<_, UiAction, _, _>(out, ComponentKey::Calibration, mount, &frame.theme, frame.viewport, &floating);
    inputs.publish((mount, parts, natural), |ctx, (mount, parts, natural)| {
        ctx.state().reports.surfaces.publish_natural(MeasuredSurface::Floating(FloatingPanelId::Calibration), natural);
        ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
    });
}

pub(crate) fn measure(state: &HostState, snap: Option<&UiSnapshot>, viewport: [f32; 2]) -> Option<UiAction> {
    let calibration = Calibration::of(snap)?;
    let width = layer_ui::calibration_extent(viewport, [0.0; 2])[0];
    let natural = state.reports.surfaces.natural(MeasuredSurface::Floating(FloatingPanelId::Calibration)).unwrap_or(0.0);
    let extent = layer_ui::calibration_extent(viewport, [width, natural]);
    Some(calibration.action(PressureCalibrationAction::Measure { extent, viewport }))
}

fn activate(calibration: Calibration<'_>, part: FormPart<DialogItem>) -> Option<UiAction> {
    use CalibrationItem as C;
    let DialogItem::Calibration(calibration_item) = part.item else { return None };
    Some(match (calibration_item, part.target) {
        (C::Close | C::Cancel, _) => calibration.action(PressureCalibrationAction::Cancel),
        (C::Apply, _) => calibration.action(PressureCalibrationAction::Apply),
        (C::Curve, FormTarget::Activate) => UiAction::CurveEditor { target: calibration.target(), action: CurveEditorAction::Reset },
        (C::Sensitivity, FormTarget::Option(index)) => calibration.action(PressureCalibrationAction::Sensitivity { lighter: index == 1 }),
        (C::Axes, FormTarget::Option(index)) => {
            let axes = calibration.tilt()?.axes;
            let axes = match index {
                0 => TiltAxes { reverse_horizontal: !axes.reverse_horizontal, ..axes },
                1 => TiltAxes { reverse_vertical: !axes.reverse_vertical, ..axes },
                _ => TiltAxes { swap: !axes.swap, ..axes },
            };
            UiAction::TiltCalibration { action: TiltCalibrationAction::Axes { axes } }
        }
        _ => return None,
    })
}

fn contact_phase(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down,
        PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up,
        PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
    }
}

fn form_update(ctx: &mut CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>) -> Update<AppIntent> {
    let snap = ctx.state().snapshot.clone();
    let Some(calibration) = Calibration::of(snap.as_deref()) else { return update.flat_map(|_| Update::consumed()) };
    let editor = &calibration.panel().editor;
    let curve = |action| AppIntent::from(UiAction::CurveEditor { target: calibration.target(), action });
    update.flat_map(|event| match event {
        FormEvent::Contact { item: DialogItem::Calibration(CalibrationItem::Curve), point, rect, secondary, double, .. } if secondary || double => {
            let points = double.then_some(ctx.state().calibration.points);
            Update::intent(curve(curve_remove(rect, editor.controls.inset, editor.controls.epoch, point, points)))
        }
        FormEvent::Contact { item: DialogItem::Calibration(CalibrationItem::Curve), phase, point, rect, .. } => {
            if phase == PointerPhase::Down { ctx.state_mut().calibration.points = editor.points.len(); }
            Update::intent(curve(curve_contact(rect, editor.controls.inset, editor.controls.epoch, contact_phase(phase), point)))
        }
        FormEvent::Key { item: DialogItem::Calibration(CalibrationItem::Curve), key } => match curve_key(editor.controls.epoch, &key) {
            Some(actions) => Update::intents(actions.map(curve)),
            None => Update::consumed(),
        },
        FormEvent::Escape(_) => Update::intent(AppIntent::from(calibration.action(PressureCalibrationAction::Cancel))),
        FormEvent::Press(node) => click(ctx, node).unwrap_or_else(Update::consumed),
        _ => Update::consumed(),
    })
}

fn part_update(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>) -> Update<AppIntent> {
    let node = OverlayPart::Form(part).node();
    let update = Calibration::of(ctx.state().snapshot.as_deref()).and_then(|calibration| activate(calibration, part))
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
    let pressed = hit.filter(|_| ev.phase == PointerPhase::Down).and_then(|h| {
        let part = ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten()?;
        Some((part, ctx.hits().iter().find_map(|(rect, other)| (*other == h).then_some(*rect))?))
    });
    let viewport = ctx.layout().viewport;
    let snap = ctx.state().snapshot.clone();
    let Some(calibration) = Calibration::of(snap.as_deref()) else { return Update::ignored() };
    if pressed.is_some_and(|(part, _)| part.item == item(CalibrationItem::Grip)) || ctx.state().calibration.dragging {
        let phase = contact_phase(ev.phase);
        ctx.state_mut().calibration.dragging = matches!(phase, ContactPhase::Down | ContactPhase::Move);
        let update = Update::intent(AppIntent::from(calibration.action(PressureCalibrationAction::Drag { phase, position: ev.pos, viewport })));
        return match phase { ContactPhase::Down => update.with_capture(), ContactPhase::Move => update, _ => update.with_release() };
    }
    let focused = ctx.focused();
    let contact = ctx.state_mut().calibration.form.pointer(pressed, ev, focused);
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
    let form = ctx.state_mut().calibration.form.key(focused, surface, key);
    form_update(ctx, form)
}

pub(crate) fn wheel(ctx: &mut CapyEventCtx<'_>, delta: f32) -> Update<AppIntent> {
    ctx.state_mut().calibration.form.wheel(delta).flat_map(|_| Update::consumed())
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    (req.action == Action::Click).then(|| click(ctx, req.target_node)).flatten()
}
