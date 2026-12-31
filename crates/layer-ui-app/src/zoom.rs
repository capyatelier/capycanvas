use accesskit::{NodeId, Role};
use ctk::{GestureAxis, Interaction, PointerEvent, PointerPhase, Popover, ScrollAreaKey, ScrollSpec, ScrollView, SliderGroup, SliderHit, Update, paint::MountedFocus};
use ctk_scene::Rect;
use layer_ui::{Camera, NumericControl, UiAction, UiSnapshot};
use layer_ui_kit::components::menu::ZoomPopover;

use crate::{
    a11y, hit::ComponentKey, panels::AppIntent, property_nodes::PropertyTarget, retained::CapyPaintCtx,
    workspace::{WorkspacePart, reg},
};

const NODE_BASE: u64 = 0x7a6f_6f6d_0000_0000;
pub(crate) const ZOOM_STEER: ctk_scene::SteerKey = ctk_scene::SteerKey::hashed(0x43, b"zoom-readout");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraField { Zoom, Rotation }

impl CameraField {
    const ALL: [Self; 2] = [Self::Zoom, Self::Rotation];
    fn numeric(self, snap: &UiSnapshot) -> NumericControl {
        match self { Self::Zoom => NumericControl::zoom(snap.max_zoom), Self::Rotation => NumericControl::rotation() }
    }
    fn value(self, camera: &Camera) -> f32 {
        match self { Self::Zoom => camera.zoom, Self::Rotation => camera.rotation }
    }
    fn action(self, value: f32) -> UiAction {
        match self { Self::Zoom => UiAction::SetZoom { zoom: value }, Self::Rotation => UiAction::SetRotationFromSlider { rotation: value } }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ZoomPopoverState {
    popover: Popover<()>,
    sliders: SliderGroup<CameraField, NumericControl>,
    scroll: ScrollView,
}

impl Default for ZoomPopoverState {
    fn default() -> Self {
        Self {
            popover: Popover::default(),
            sliders: SliderGroup::default(),
            scroll: ScrollView::new(ScrollAreaKey(ctk::hash_key("zoom-popover-scroll"))),
        }
    }
}

impl ZoomPopoverState {
    pub(crate) fn is_open(&self) -> bool { self.popover.open_key().is_some() }
    pub(crate) fn generation(&self) -> Option<u64> { self.popover.generation() }
    pub(crate) fn surface_entry(&self, snap: &UiSnapshot) -> Option<ctk_scene::SurfaceEntry> {
        let generation = self.generation()?;
        snap.zoom_menu.is_some().then(|| {
            ctk_scene::SurfaceEntry::new(
                ctk_scene::SurfaceId::popover(generation),
                ctk_scene::SurfacePreset::POPUP_MODAL,
            )
            .with_steered_by(ctk_scene::SteerKeys::one(ZOOM_STEER))
        })
    }
    pub(crate) fn has_active_interaction(&self) -> bool { self.sliders.is_dragging() }
    pub(crate) fn scroll(&self) -> &ScrollView { &self.scroll }
    pub(crate) fn scroll_mut(&mut self) -> &mut ScrollView { &mut self.scroll }

    pub(crate) fn toggle(&mut self) -> Update<AppIntent> {
        self.popover.toggle(());
        self.scroll.sync_offset(0.0, Some(0.0));
        if !self.is_open() { self.clear_sliders(); }
        Update::consumed().with_rebuild()
    }

    pub(crate) fn open(&mut self) -> Update<AppIntent> {
        if self.is_open() { Update::consumed() } else { self.toggle() }
    }

    pub(crate) fn dismiss(&mut self, generation: Option<u64>) -> bool {
        let closed = self.popover.dismiss(generation);
        if closed {
            self.scroll.sync_offset(0.0, Some(0.0));
            self.clear_sliders();
        }
        closed
    }

    pub(crate) fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        self.sliders.reconcile(acked_action_seq)
    }

    pub(crate) fn clear_sliders(&mut self) -> bool {
        let had = self.sliders.is_dragging();
        let _ = self.sliders.cancel(|f, _, v, _| Some(AppIntent::from(f.action(v))));
        self.sliders.discard_optimistic_where(|_| true) || had
    }

    fn value(&self, field: CameraField, camera: &Camera) -> f32 {
        self.sliders.optimistic_value(&field).unwrap_or_else(|| field.value(camera))
    }

    pub(crate) fn handle_pointer(
        &mut self, ev: &PointerEvent, part: Option<WorkspacePart>, rect: Option<Rect>, snap: &UiSnapshot, seq: impl FnOnce() -> u64,
    ) -> Option<Update<AppIntent>> {
        let resolve = |numeric: &NumericControl, current: f32, fill: f32| numeric.resolve_position(f64::from(current), fill) as f32;
        let message = |field: &CameraField, _: PointerPhase, value: f32, _: ctk::PressId| Some(AppIntent::from(field.action(value)));
        let down = ev.phase == PointerPhase::Down;
        if !down && self.sliders.holds(ev) { return self.sliders.handle_pointer(ev, None, seq, resolve, message); }
        match part? {
            WorkspacePart::ZoomField(field) if down => {
                let numeric = field.numeric(snap);
                let hit = SliderHit { id: &field, track: rect?, vertical: false, value: field.value(&snap.camera), meta: &numeric };
                self.sliders.handle_pointer(ev, Some(hit), seq, resolve, message)
            }
            part @ (WorkspacePart::ZoomItem(_) | WorkspacePart::ZoomButton(_)) =>
                Some(ctk::button_pointer_update(ev, || self.activate(part, snap).unwrap_or_else(Update::consumed))),
            WorkspacePart::ZoomSurface if down => Some(Update::consumed()),
            _ => None,
        }
    }

    pub(crate) fn activate(&mut self, part: WorkspacePart, snap: &UiSnapshot) -> Option<Update<AppIntent>> {
        if !self.is_open() { return None; }
        let menu = snap.zoom_menu.as_deref()?;
        match part {
            WorkspacePart::ZoomItem(index) => {
                let item = menu.menu.sections.iter().flatten().nth(index).filter(|item| item.enabled)?;
                let update = Update::intent(AppIntent::from(item.action.clone()?));
                self.clear_sliders();
                if !item.keep_open() { self.popover.close(); }
                Some(update.with_rebuild())
            }
            WorkspacePart::ZoomButton(index) => menu.buttons.get(index).filter(|button| button.enabled).map(|button| {
                self.clear_sliders();
                Update::intent(AppIntent::from(UiAction::Invoke { command: button.id })).with_rebuild()
            }),
            _ => None,
        }
    }

    pub(crate) fn handle_key(&mut self, key: &ctk::KeyPress, part: WorkspacePart, snap: &UiSnapshot, seq: impl FnOnce() -> u64) -> Option<Update<AppIntent>> {
        if !self.is_open() { return None; }
        let WorkspacePart::ZoomField(field) = part else { return None };
        let policy = layer_ui_kit::components::number_row::NumericControlPolicy(field.numeric(snap));
        let next = ctk::step_numeric_key(key, self.value(field, &snap.camera), &policy)?;
        Some(self.sliders.set_value(field, next, Some(seq()), AppIntent::from(field.action(next))))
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
    let Some(snap) = frame.frame().snapshot else { return };
    let Some(entry) = zoom.surface_entry(snap) else { return };
    let Some(menu) = snap.zoom_menu.as_deref() else { return };
    let theme = frame.frame().theme;
    let loc = &snap.settings.localization;
    let usable = frame.frame().usable_viewport;
    let popover = ZoomPopover::place(menu, snap.settings.platform, loc, &theme, opener, usable, |item| item.action.clone());
    let generation = entry.id.value;
    let scope = out.begin_overlay();
    let pivot = [
        (opener.x + opener.width * 0.5).clamp(usable.x, usable.max_x()),
        (opener.y + opener.height * 0.5).clamp(usable.y, usable.max_y()),
    ];
    let transform = frame.state().allocator.id_for(PropertyTarget::Surface(a11y::CANVAS_VIEW_INFO_NODE_ID));
    out.with_menu_layer(|out| out.popover_surface(("zoom-popover", generation), theme.metrics.motion.menu(), transform, pivot, |out| {
        out.with_focus_scope(ctk::FocusScopeId::popover(generation), ctk::FocusScopeKind::Popover, |out| {
            out.in_popup(entry, |out| {
                out.record_damage(popover.menu.surface.outline.bounds());
                popover.paint_surface(out);
                let surface = reg(table, mount, WorkspacePart::ZoomSurface);
                out.hit_popup_outline(popover.menu.surface.outline, surface);
                let body = popover.menu.viewport;
                let scroll_key = zoom.scroll.key();
                let spec = ScrollSpec {
                    key: PropertyTarget::Scroll(scroll_key),
                    viewport: body,
                    content_height: popover.menu.content_height,
                    offset_y: zoom.scroll.offset_y(),
                    axis: GestureAxis::Vertical,
                };
                let allocator = &frame.state().allocator;
                let scroll_hit = reg(table, mount, WorkspacePart::ZoomScroll(scroll_key));
                out.with_scroll(allocator, spec, |_, _| scroll_hit, |out, _| {
                    let mut part_hit = |out: &mut CapyPaintCtx<'_>, part: WorkspacePart, rect: Rect, label: &str, role: Role, focus: Option<MountedFocus>| {
                        let hit = reg(table, mount, part);
                        let node = node(part);
                        let state = out.interaction_for_owned(&ComponentKey::Workspace, &hit, node);
                        if let (Some(node), Some(focus)) = (node, focus) {
                            focus.register_in_rect(out, ComponentKey::Workspace, hit, node, Some(rect));
                        }
                        if let Some(node) = node {
                            out.a11y_owned_scrolled(Some(a11y::CANVAS_VIEW_INFO_NODE_ID), node, ComponentKey::Canvas, rect, body, || {
                                ctk::a11y::focusable_node(role, format!("zoom-menu-{}", part.part_key()), label, rect)
                            });
                        }
                        (hit, state)
                    };
                    let rows: Vec<Interaction> = popover.menu.rows.iter().map(|row| if row.is_interactive() {
                        let focus = row.enabled.then_some(MountedFocus::Button);
                        let (hit, state) = part_hit(out, WorkspacePart::ZoomItem(row.index), row.rect, &row.label, Role::MenuItem, focus);
                        out.hit(row.rect, hit);
                        state
                    } else { Interaction::NONE }).collect();
                    popover.paint_body(out, &theme, |index| rows.get(index).copied().unwrap_or_default());
                    for (field, rect) in CameraField::ALL.into_iter().zip(popover.fields) {
                        let label = loc.text(match field { CameraField::Zoom => layer_ui::MessageId::MENU_ZOOM, CameraField::Rotation => layer_ui::MessageId::MENU_ROTATION });
                        let (hit, state) = part_hit(out, WorkspacePart::ZoomField(field), rect, &label, Role::Slider, Some(MountedFocus::Numeric));
                        let layout = layer_ui_kit::components::number_row::paint_inline_slider(out, &theme,
                            layer_ui_kit::components::number_row::InlineSlider { rect, numeric: &field.numeric(snap), value: zoom.value(field, &snap.camera), state, scale: true },
                            |ctx, track, fill| ctx.slider_thumb(allocator, PropertyTarget::CameraSlider(field), track, false, fill));
                        out.hit(layout.hit_rect, hit);
                    }
                    for (index, (command, rect)) in popover.buttons.iter().enumerate() {
                        let Some(button) = menu.buttons.get(index) else { continue };
                        let focus = button.enabled.then_some(MountedFocus::Button);
                        let (hit, state) = part_hit(out, WorkspacePart::ZoomButton(index), *rect, &button.label, Role::Button, focus);
                        out.hit(*rect, hit);
                        let state = state.with(Interaction::DISABLED, !button.enabled);
                        if let Some(icon) = command.icon() {
                            layer_ui_kit::components::charts::paint_flat_icon_button(out, &theme, *rect, icon, theme.metrics.icon.md, state);
                        }
                    }
                });
            });
        });
    }));
    out.end_overlay(scope);
}
