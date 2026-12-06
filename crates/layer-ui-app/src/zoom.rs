use accesskit::{NodeId, Role};
use ctk::{Interaction, PointerEvent, PointerPhase, Popover, SliderGroup, SliderHit, Update};
use ctk_scene::Rect;
use layer_ui::{Camera, NumericControl, UiAction, UiSnapshot};
use layer_ui_kit::components::menu::ZoomPopover;

use crate::{
    a11y, hit::ComponentKey, panels::AppIntent, property_nodes::PropertyTarget, retained::CapyPaintCtx,
    workspace::{WorkspacePart, reg},
};

const OWNER: &str = "zoom-popover";
const NODE_BASE: u64 = 0x7a6f_6f6d_0000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraField { Zoom, Rotation }

impl CameraField {
    const ALL: [Self; 2] = [Self::Zoom, Self::Rotation];
    fn numeric(self) -> NumericControl {
        match self { Self::Zoom => NumericControl::zoom(), Self::Rotation => NumericControl::rotation() }
    }
    fn value(self, camera: &Camera) -> f32 {
        match self { Self::Zoom => camera.zoom, Self::Rotation => camera.rotation }
    }
    fn action(self, value: f32) -> UiAction {
        match self { Self::Zoom => UiAction::SetZoom { zoom: value }, Self::Rotation => UiAction::SetRotationFromSlider { rotation: value } }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ZoomPopoverState {
    popover: Popover<()>,
    sliders: SliderGroup<CameraField, NumericControl>,
    pressed: Option<WorkspacePart>,
}

impl ZoomPopoverState {
    pub(crate) fn is_open(&self) -> bool { self.popover.open_key().is_some() }
    pub(crate) fn generation(&self) -> u64 { self.popover.generation(OWNER) }
    pub(crate) fn has_active_interaction(&self) -> bool { self.pressed.is_some() || self.sliders.is_dragging() }

    pub(crate) fn toggle(&mut self) -> Update<AppIntent> {
        self.pressed = None;
        self.popover.toggle(());
        Update::consumed().with_rebuild()
    }

    pub(crate) fn dismiss(&mut self, generation: Option<u64>) -> bool {
        let dismissed = self.popover.dismiss(OWNER, generation);
        if dismissed { self.pressed = None; }
        dismissed
    }

    fn value(&self, field: CameraField, camera: &Camera) -> f32 {
        self.sliders.optimistic_value(&field).filter(|_| self.sliders.is_dragging()).unwrap_or_else(|| field.value(camera))
    }

    pub(crate) fn handle_pointer(
        &mut self, ev: &PointerEvent, part: Option<WorkspacePart>, rect: Option<Rect>, snap: &UiSnapshot, seq: impl FnOnce() -> u64,
    ) -> Option<Update<AppIntent>> {
        let resolve = |numeric: &NumericControl, current: f32, fill: f32| numeric.resolve_position(f64::from(current), fill) as f32;
        let message = |field: &CameraField, _: PointerPhase, value: f32| AppIntent::from(field.action(value));
        if ev.phase == PointerPhase::Down {
            return match part? {
                WorkspacePart::ZoomField(field) => {
                    self.sliders.reconcile(snap.acked_action_seq);
                    let numeric = field.numeric();
                    let hit = SliderHit { id: &field, track: rect?, vertical: false, value: field.value(&snap.camera), meta: &numeric };
                    self.sliders.handle_pointer(ev, Some(hit), seq, resolve, message)
                }
                part @ (WorkspacePart::ZoomItem(_) | WorkspacePart::ZoomButton(_)) => {
                    self.pressed = Some(part);
                    Some(Update::consumed().with_capture())
                }
                WorkspacePart::ZoomSurface => Some(Update::consumed()),
                _ => None,
            };
        }
        if self.sliders.is_dragging() { return self.sliders.handle_pointer(ev, None, seq, resolve, message); }
        let pressed = self.pressed?;
        if ev.phase == PointerPhase::Move { return Some(Update::consumed()); }
        self.pressed = None;
        let activated = (ev.phase == PointerPhase::Up && part == Some(pressed)).then(|| self.activate(pressed, snap)).flatten();
        Some(activated.unwrap_or_else(Update::consumed).with_release())
    }

    pub(crate) fn activate(&mut self, part: WorkspacePart, snap: &UiSnapshot) -> Option<Update<AppIntent>> {
        let menu = snap.zoom_menu.as_deref()?;
        match part {
            WorkspacePart::ZoomItem(index) => {
                let item = menu.menu.sections.iter().flatten().nth(index).filter(|item| item.enabled)?;
                let update = Update::intent(AppIntent::from(item.action.clone()?));
                if !item.keep_open() { self.popover.close(); }
                Some(update.with_rebuild())
            }
            WorkspacePart::ZoomButton(index) => menu.buttons.get(index).filter(|button| button.enabled)
                .map(|button| Update::intent(AppIntent::from(UiAction::Invoke { command: button.id }))),
            _ => None,
        }
    }
}

pub(crate) fn node(part: WorkspacePart) -> Option<NodeId> {
    match part {
        WorkspacePart::ZoomItem(_) | WorkspacePart::ZoomButton(_) | WorkspacePart::ZoomField(_) => Some(ctk::a11y::keyed_node(NODE_BASE, part.part_key())),
        _ => None,
    }
}

pub(crate) fn build(
    frame: &crate::host::CapyCtx<'_>, out: &mut CapyPaintCtx<'_>, table: &mut ctk::PartTable<WorkspacePart>,
    mount: ctk::MountId, opener: Rect,
) {
    let zoom = &frame.state().workspace.zoom;
    let Some(snap) = frame.frame().snapshot.filter(|_| zoom.is_open()) else { return };
    let Some(menu) = snap.zoom_menu.as_deref() else { return };
    let theme = frame.frame().theme;
    let loc = &snap.settings.localization;
    let popover = ZoomPopover::place(menu, snap.settings.platform, loc, &theme, opener, Rect::from_size(frame.frame().viewport), |item| item.action.clone());
    let scope = out.begin_overlay();
    let surface = reg(table, mount, WorkspacePart::ZoomSurface);
    popover.menu.surface.outline.input_rects(|rect| { out.hit_unconditional(rect, surface); });
    let mut part_hit = |out: &mut CapyPaintCtx<'_>, part: WorkspacePart, rect: Rect, label: &str, role: Role| {
        let hit = reg(table, mount, part);
        let node = node(part);
        let state = out.interaction_for_owned(&ComponentKey::Workspace, &hit, node);
        if let Some(node) = node {
            out.a11y_owned(Some(a11y::CANVAS_VIEW_INFO_NODE_ID), node, ComponentKey::Canvas, || {
                ctk::a11y::focusable_node(role, format!("zoom-menu-{}", part.part_key()), label, rect)
            });
        }
        (hit, state)
    };
    let rows: Vec<Interaction> = popover.menu.rows.iter().map(|row| if row.is_interactive() {
        let (hit, state) = part_hit(out, WorkspacePart::ZoomItem(row.index), row.rect, &row.label, Role::MenuItem);
        out.hit_unconditional(row.rect, hit);
        state
    } else { Interaction::NONE }).collect();
    popover.paint(out, &theme, |index| rows.get(index).copied().unwrap_or_default());
    for (field, rect) in CameraField::ALL.into_iter().zip(popover.fields) {
        let label = loc.text(match field { CameraField::Zoom => layer_ui::MessageId::MENU_ZOOM, CameraField::Rotation => layer_ui::MessageId::MENU_ROTATION });
        let (hit, state) = part_hit(out, WorkspacePart::ZoomField(field), rect, &label, Role::Slider);
        let allocator = &frame.state().allocator;
        let layout = layer_ui_kit::components::number_row::paint_inline_slider(out, &theme,
            layer_ui_kit::components::number_row::InlineSlider { rect, numeric: &field.numeric(), value: zoom.value(field, &snap.camera), state, scale: true },
            |ctx, track, fill| ctx.slider_thumb(allocator, PropertyTarget::CameraSlider(field), track, false, fill));
        out.hit_unconditional(layout.hit_rect, hit);
    }
    for (index, (command, rect)) in popover.buttons.iter().enumerate() {
        let Some(button) = menu.buttons.get(index) else { continue };
        let (hit, state) = part_hit(out, WorkspacePart::ZoomButton(index), *rect, &button.label, Role::Button);
        out.hit_unconditional(*rect, hit);
        let state = state.with(Interaction::DISABLED, !button.enabled);
        if let Some(icon) = command.icon() {
            layer_ui_kit::components::charts::paint_flat_icon_button(out, &theme, *rect, icon, theme.metrics.icon.md, state);
        }
    }
    let generation = zoom.generation();
    out.end_surface_overlay(scope, generation);
    out.nonmodal(popover.menu.transient(generation, opener));
}
