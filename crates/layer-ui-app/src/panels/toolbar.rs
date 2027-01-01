use ctk::{
    ImeCursorState, Interaction, PointerEvent,
    PointerPhase, Update, hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    Axis, ContactPhase, ControlInput, ControlSurface, MessageId, Panel,
    TileView, ToolOptionsStyle, ToolbarControl, ToolbarNumericBinding, UiAction,
};
use layer_ui_kit::components::brush_slider::{
    BrushSliderContactSpec, BrushSliderEvent, BrushSliderGeometry, BrushSliderMount,
    BrushSliderPreviewMountSpec, BrushSliderPreviewSpec, BrushSliderState, BrushSliderTile,
    BrushWedgeSlider, PreviewSwipe, bookmark_values_for, mount_brush_slider_preview, slider_bookmarks_for,
};
use layer_ui_kit::components::controls::{
    CanvasBarButtonDraw, ToolOptionsSlot, ToolbarButton, paint_canvas_bar_button,
    paint_toolbar_divider, place_tool_options,
};
use layer_ui_kit::components::surface::panel_grip;

use crate::SliderId;
use crate::hit::ComponentKey;
use crate::host::CapyEventCtx;
use crate::a11y::{slider_node_id, toolbar_tile_node_id};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, NumericPanelControls, PanelEvent, PanelEventCtx, PanelModule, PanelPart, PanelPartKey, PanelSliderGroup,
    bind_button_target, bind_painted_panel_button, bind_panel_button, PanelButtonOptions,
};

fn brush_slider_id(tile: BrushSliderTile) -> SliderId {
    match tile.binding {
        ToolbarNumericBinding::BrushSize => SliderId::ToolbarSize(tile.id),
        ToolbarNumericBinding::BrushStrength => SliderId::ToolbarStrength(tile.id),
    }
}

pub struct ToolbarPanel {
    pub(crate) sliders: PanelSliderGroup,
    controls: NumericPanelControls,
    tiles: ToolbarInteraction,
    gradient: super::gradient::GradientEditor,
}

struct ToolbarInteraction {
    brush_slider: BrushSliderState<super::BrushRailTarget>,
    preview_generation: u64,
    extra_rev: u64,
}

impl ToolbarPanel {
    pub(super) fn has_active_slider_drag(&self) -> bool {
        self.controls.state.has_active_drag() || self.tiles.brush_slider.is_dragging()
    }
    pub fn new(panel: Panel, secondary: Option<ctk::MountId>) -> Self {
        let sliders = ctk::SliderGroup::with_filter(|id| {
            matches!(
                id,
                SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
            )
        });
        Self {
            sliders,
            controls: NumericPanelControls::new(panel, secondary).with_surface(ControlSurface::Toolbar),
            tiles: ToolbarInteraction {
                brush_slider: BrushSliderState::new(),
                preview_generation: 0,
                extra_rev: 0,
            },
            gradient: Default::default(),
        }
    }

    pub(crate) fn preview_generation(&self) -> u64 {
        self.tiles.preview_generation
    }

    pub(crate) fn preview_surface_entry(
        &self,
        mount: ctk::MountId,
        panel: Panel,
        snap: &layer_ui::UiSnapshot,
        parent: Option<ctk_scene::SurfaceId>,
    ) -> Option<ctk_scene::SurfaceEntry> {
        let tile_id = self.tiles.brush_slider.preview_tile()?;
        let control = snap
            .layout
            .workspace
            .layout
            .panel(panel)
            .ok()?
            .tiles()
            .iter()
            .find(|t| t.id == tile_id)
            .map(|t| t.control)?;
        let binding = control.slider()?;
        snap.controls.resolve_toolbar_slider(binding)?;
        Some(layer_ui_kit::components::brush_slider::brush_slider_preview_entry(
            self.preview_generation(),
            toolbar_slider_steer(mount, tile_id),
            parent,
        ))
    }

    pub(crate) fn has_toolbar_contact(&self) -> bool {
        self.tiles.brush_slider.is_dragging()
            || self.sliders.is_dragging()
            || self.controls.state.has_active_drag()
            || self.gradient.dragging()
            || self.gradient.holding()
    }

    pub(crate) fn has_preview(&self) -> bool {
        self.tiles.brush_slider.shows_preview() && !self.tiles.brush_slider.is_dragging()
    }

    pub(crate) fn invalidate_brush_context(&mut self) -> bool {
        let had_drag = self.has_toolbar_contact() || self.controls.state.editing_id().is_some();
        let had_preview = self.tiles.brush_slider.shows_preview();
        let _ = self.tiles.brush_slider.cancel();
        let _ = self.controls.cancel();
        self.controls.clear_bar_resets();
        let _ = super::cancel_slider_group(&mut self.sliders, None);
        self.gradient.clear_drag();
        let _ = self.gradient.event(&mut PanelEvent::KeyEnd(ctk::KeyEnd::Cancel));
        let changed = self.sliders.discard_optimistic_where(|id| {
            matches!(id, SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_))
        });
        let changed = changed || had_preview || had_drag;
        if changed { self.tiles.bump_rev(); }
        changed
    }

    pub(crate) fn dismiss_preview(&mut self) -> bool {
        let changed = self.tiles.brush_slider.dismiss_preview();
        if changed { self.tiles.bump_rev(); }
        changed
    }

}

impl PanelModule for ToolbarPanel {
    fn extra_revision(&self) -> u64 { self.tiles.extra_rev.wrapping_add(self.controls.revision) }
    fn has_extra_interaction(&self) -> bool {
        self.tiles.brush_slider.is_dragging() || self.controls.state.has_active_drag() || self.gradient.dragging()
    }
    fn held_key(&self, node: accesskit::NodeId) -> Option<&ctk::HeldKey> { self.gradient.held_key(node) }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::TextField> { self.controls.active_editor(node) }
    fn is_editing_part(&self, part: &PanelPart, node: accesskit::NodeId) -> bool {
        matches!(part, PanelPart::NumericReadout { id, .. } if self.controls.is_editing_part(id, node))
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (layout, active, axis, group_id, owned_tile_layout) = if let Some((layout, group)) = ctx.group {
            let Some(tile_layout) = &group.tiles else { return };
            (layout, group.active, group.axis, Some(group.id), std::borrow::Cow::Borrowed(tile_layout))
        } else {
            let layout = &ctx.snapshot.layout.workspace.layout;
            let Ok(tb) = layout.drawer_toolbar(ctx.panel, body.width) else { return };
            (layout, ctx.panel, Axis::Vertical, None, std::borrow::Cow::Owned(tb.layout))
        };
        let Ok(config) = layout.panel(active) else { return };
        if config.tiles().is_empty() && matches!(active, Panel::QuickMenuToolbar(_)) {
            let label = ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_ADD_TOOLS_MENU);
            let m = ctx.theme.metrics;
            let rect = ctk::place(
                body,
                ctk::Span::inset(m.spacing.panel_inset, 1.0),
                ctk::Span::Center { size: m.control_height },
            );
            let key = hash_key((active, "empty-add-tools"));
            let action = UiAction::Customize {
                action: layer_ui::CustomizationAction::InsertTools { panel: active, before: None },
            };
            let state = ctx.action_state(key, true);
            let draw = CanvasBarButtonDraw::bar(label.as_ref(), Some("layer-plus-symbolic"), true, key);
            paint_canvas_bar_button(&mut ctx.paint, ctx.theme, rect, draw, state);
            ctx.record(ElementKind::Button, rect, None);
            bind_panel_button(ctx, rect, key, action, label.as_ref(), PanelButtonOptions::default());
            return;
        }
        let tile_layout = owned_tile_layout.as_ref();
        let tile_style = tile_layout.tile_style;
        let mut preview_target = None;
        let mut strength_value = ctx.snapshot.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).map(|b| b.field.value);
        let colors = super::color::color_pair(ctx.snapshot, ctx.optimistic_sdr);

        for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
            let r = layer_ui_kit::bounds_to_rect(*tb).translate(body.x, body.y);
            if r.is_empty() { continue; }
            if tile.control == ToolbarControl::Divider {
                let line = paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, axis == Axis::Vertical);
                ctx.record(ElementKind::Separator, line, None);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                if let Some(m_r) = self.paint_tool_options(ctx, tile.id, style, tile_style, axis, r)
                    && let Some(view) = ctx.snapshot.toolbar_tile(active, tile.id, tile.control) {
                    bind_toolbar_tile(ctx, active, m_r, tile.id, view);
                }
                continue;
            }
            if let Some(binding) = tile.control.slider() {
                if let Some((value, handle_rect, show_bookmark, bookmarked)) = paint_brush_wedge_tile(
                    ctx, tile.id, binding, axis, tile_style, tile.slider_style, r,
                ) {
                    if binding == ToolbarNumericBinding::BrushStrength { strength_value = Some(value); }
                    if self.tiles.brush_slider.painted_preview(ctx.paint.now_ns()) == Some(tile.id) {
                        preview_target = Some((tile.id, tile.control, value, handle_rect, show_bookmark, bookmarked));
                    }
                }
                continue;
            }
            let Some(view) = ctx.snapshot.toolbar_tile(active, tile.id, tile.control) else { continue };
            let drawer_source = ctx.drawers.iter().find(|d| d.anchor == layer_ui::DrawerAnchor::Tile { panel: active, tile: tile.id })
                .and_then(|d| d.source());
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(active, tile.id));
            let state = if view.enabled || view.has_variants {
                ctx.interaction_for(&part, Some(tile_node))
            } else {
                Interaction::NONE
            }
            .with(Interaction::SELECTED, view.choice.selected)
            .with(Interaction::DISABLED, !view.enabled);
            let button = ToolbarButton { key: ctk::hash_key((active, tile.id)), rect: r, style: tile_style, state, drawer_source };
            ctx.with_inventory(|paint, theme, record| button.paint(paint, theme, &view.choice, colors, record));
            bind_toolbar_tile(ctx, active, r, tile.id, view);
        }

        if let (Some(gid), Some(grip)) = (group_id, tile_layout.grip) {
            let gr = layer_ui_kit::bounds_to_rect(grip).translate(body.x, body.y);
            if !gr.is_empty() {
                panel_grip(&mut ctx.paint, ctx.theme, gr, axis == Axis::Vertical);
                let part = PanelPart::TileGrip { group: gid, panel: active, tx: ctx.paint.transform };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
        if let Some((tile_id, control, value, handle_rect, show_bookmark, bookmarked)) = preview_target {
            let strength_active = self.tiles.brush_slider.contacts().any(|(_, t, _)| t.binding == ToolbarNumericBinding::BrushStrength);
            let body_filter = self.tiles.brush_slider.preview_body_filter(tile_id);
            paint_preview_overlay(ctx, tile_id, control, show_bookmark, bookmarked, tile_style, axis, value, (strength_active, strength_value), body_filter, handle_rect, body, self.preview_generation(), self.tiles.brush_slider.preview_swipe());
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let tiles = &mut self.tiles;
        let gradient = &mut self.gradient;
        self.controls.dispatch(&mut self.sliders, None, event, |sliders, event| {
            let handled = match event {
                PanelEvent::Pointer { event, part: Some(PanelPart::ToolbarTile { control, .. }), .. } if event.phase == PointerPhase::Down =>
                    Some(if control.slider().is_some() { Update::consumed().with_capture() } else { Update::ignored() }),
                PanelEvent::Pointer { event, part, hit_rect, ctx } => tiles.handle_brush_slider_pointer(sliders, event, *part, *hit_rect, ctx)
                    .or_else(|| match part {
                        Some(PanelPart::Local { key: BRUSH_PREVIEW_KEY }) => Some(ctk::button_pointer_update(event, Update::consumed)),
                        Some(PanelPart::Local { key: DISABLED_SLIDER_KEY }) => Some(Update::consumed()),
                        _ => None,
                    }),
                PanelEvent::Activate { part: PanelPart::ToolbarTile { tile_id, control }, .. } if control.slider().is_some() => {
                    tiles.brush_slider.open_preview(*tile_id);
                    tiles.preview_generation = ctk::next_popover_id();
                    tiles.bump_rev();
                    Some(Update::consumed().with_rebuild())
                }
                _ => None,
            };
            handled.or_else(|| gradient.event(event))
        })
    }
}

impl ToolbarPanel {
    fn paint_tool_options(
        &self, ctx: &mut PanelContentContext<'_>, tile_id: u32,
        style: ToolOptionsStyle, tiles: layer_ui::TileStyle, axis: Axis, rect: Rect,
    ) -> Option<Rect> {
        let more_r = place_tool_options(
            &ctx.snapshot.brush.tool_options,
            ToolOptionsSlot { style, tiles, axis, rect },
            ctx.theme,
            &ctx.snapshot.settings.localization,
            |row, r, field| {
                use layer_ui::CanvasBarFace as F;
                use layer_ui_kit::components::controls::ToolField as TF;
                let reset = (!matches!(field, TF::Menu(..) | TF::Count(_) | TF::Gradient(_) | TF::Choices(_) | TF::SelectMenu(_)
                    | TF::BarChoice { face: F::ChoiceIcon | F::ChoiceWord | F::Checklist, .. }
                    | TF::BarAction { checkable: false, .. }))
                    .then(|| ctx.snapshot.controls.resolve_toolbar_option_reset(row)).flatten();
                ctx.with_bar_reset(reset, |ctx| self.controls.paint_field(ctx, Some(tile_id), row, r, field, Some(&self.gradient)));
            },
        );
        if more_r.is_empty() { return None; }
        let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
        let more_node = ctx.scoped_node(toolbar_tile_node_id(ctx.panel, tile_id));
        let more_state = ctx.interaction_for(&part, Some(more_node));
        ctx.paint.press_surface(("toolbar-tile", tile_id), more_r, more_state, ctx.theme.press(), |paint, state| {
            let draw = CanvasBarButtonDraw::bar("", Some("layer-more-symbolic"), true, hash_key((ctx.panel_mount, tile_id)));
            paint_canvas_bar_button(paint, ctx.theme, more_r, draw, state);
        });
        ctx.record(ElementKind::Button, more_r, None);
        Some(more_r)
    }
}

impl ToolbarInteraction {
    fn bump_rev(&mut self) { self.extra_rev = self.extra_rev.wrapping_add(1); }


    fn handle_brush_slider_pointer(
        &mut self, sliders: &mut PanelSliderGroup, event: &PointerEvent, part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        let swipe = self.brush_slider.preview_swipe_pointer(event);
        if swipe != ctk::SwipeStep::Ignored {
            self.bump_rev();
            return Some(swipe.update());
        }
        if event.phase == PointerPhase::Down {
            let PanelPart::Slider { id, track_offset, vertical, numeric, value, .. } = part? else { return None };
            let tile = match id {
                SliderId::ToolbarSize(id) => BrushSliderTile { id: *id, binding: ToolbarNumericBinding::BrushSize },
                SliderId::ToolbarStrength(id) => BrushSliderTile { id: *id, binding: ToolbarNumericBinding::BrushStrength },
                _ => return None,
            };
            let snap = ctx.snapshot?;
            let Some(bound) = snap.controls.resolve_toolbar_slider(tile.binding) else {
                debug_assert!(false, "enabled toolbar slider {:?} hit without live binding", tile.binding);
                return Some(Update::ignored());
            };
            if !ctx.ref_is_live(bound.edit) { return Some(Update::ignored()); }
            let value = sliders.optimistic_value(id).unwrap_or(*value);
            let fill = resolve_slider_fill_and_text(numeric, value).0;
            let geom = BrushSliderGeometry::for_tile_hit(hit_rect, track_offset.translate(hit_rect.x, hit_rect.y), *vertical);
            let bookmarks = if numeric.same_rules(&tile.binding.numeric()) {
                bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, tile.binding)
            } else { Vec::new() };
            let setting_id = bound.field.id;
            let spec = BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (setting_id, bound.reset),
                pos: event.pos,
                value,
                fill,
                geometry: geom,
            };
            let Some((press, change)) = self.brush_slider.begin_event(
                event,
                spec,
                false,
                &bookmarks,
                &snap.settings.localization,
            ) else { return Some(Update::consumed()); };
            self.preview_generation = ctk::next_popover_id();
            let contact_id = ctx.edits.begin(super::STREAM_TOOLBAR_SLIDER, press);
            let initial = match change {
                BrushSliderEvent::Updated { value: next, .. } => Some(next),
                _ => None,
            };
            let mut out = Update::consumed().with_capture().with_rebuild();
            let down_msg = AppIntent::from(ControlInput::down(
                bound.edit,
                contact_id,
                snap.phone_turn_generation,
                UiAction::ToolSettingContact { id: setting_id.into(), phase: ContactPhase::Down, value: initial, gesture_id: 0 },
            ));
            match change {
                BrushSliderEvent::Updated { value, .. } => out.merge(sliders.set_value(brush_slider_id(tile), value, None, down_msg)),
                _ => out.push_intent(down_msg),
            }
            self.bump_rev();
            return Some(out);
        }
        let press = self.brush_slider.resolve(event)?;
        let (tile, target @ (setting_id, _)) = self.brush_slider.target_for(press)?;
        let overlapped = self.brush_slider.was_overlapped(press);
        let ended = event.phase != PointerPhase::Move;
        let contact_id = ctx.edits.get(press);
        let mut out = Update::consumed();
        let change = match event.phase {
            PointerPhase::Move => self.brush_slider.move_pointer(press, event.pos),
            PointerPhase::Up => self.brush_slider.release(press, event.pos, event.is_double_click()),
            _ => self.brush_slider.cancel_press(press),
        };
        if ended {
            out = out.with_release().with_rebuild();
            if overlapped { out = out.veto_tap(); }
            self.bump_rev();
        }
        let id = brush_slider_id(tile);
        match change {
            BrushSliderEvent::Updated { value, commit, dragged, .. } => {
                if dragged { out = out.veto_tap(); }
                if let Some(contact_id) = contact_id {
                    let phase = if commit { ContactPhase::Up } else { ContactPhase::Move };
                    let action = UiAction::ToolSettingContact { id: setting_id.into(), phase, value: Some(value), gesture_id: 0 };
                    let msg = if commit {
                        AppIntent::from(ControlInput::up(contact_id, action))
                    } else {
                        AppIntent::from(ControlInput::moved(contact_id, action))
                    };
                    out.merge(sliders.set_value(id, value, commit.then(|| ctx.alloc_action_seq()), msg));
                } else if commit {
                    let _ = sliders.discard_optimistic_where(|sid| sid == &id);
                }
                self.bump_rev();
            }
            BrushSliderEvent::Reset { value } => {
                let _ = sliders.discard_optimistic_where(|sid| sid == &id);
                if let Some(contact_id) = contact_id {
                    out.push_intent(super::brush_rail_reset(contact_id, target, value));
                }
                self.bump_rev();
            }
            BrushSliderEvent::Cancelled { .. } => {
                let _ = sliders.discard_optimistic_where(|sid| sid == &id);
                if let Some(contact_id) = contact_id {
                    out.push_intent(AppIntent::from(ControlInput::cancel(contact_id)));
                }
                self.bump_rev();
            }
            BrushSliderEvent::None => {
                if ended && let Some(contact_id) = contact_id {
                    out.push_intent(AppIntent::from(ControlInput::up(
                        contact_id,
                        UiAction::ToolSettingContact { id: setting_id.into(), phase: ContactPhase::Up, value: None, gesture_id: 0 },
                    )));
                }
            }
        }
        Some(out)
    }
}

fn bind_toolbar_tile(ctx: &mut PanelContentContext<'_>, panel: Panel, rect: Rect, tile_id: u32, view: &TileView) {
    let node = ctx.scoped_node(toolbar_tile_node_id(panel, tile_id));
    let control = view.choice.control;
    let part = PanelPart::ToolbarTile { tile_id, control };
    let offered = control.slider().is_some_and(|b| ctx.snapshot.controls.resolve_toolbar_slider(b).is_some())
        || view.menu
        || ctx.snapshot.controls.find_action(ControlSurface::WorkspaceTiles, &UiAction::ActivateTile { panel, tile: tile_id }).is_some();
    let opts = PanelButtonOptions {
        enabled: (view.enabled || view.has_variants) && offered, selected: Some(view.choice.selected),
        has_popup: view.menu, context_menu: true, ..Default::default()
    };
    let steer = control.slider().is_none().then(|| {
        let switches = !view.menu && control.switches_drawer_in(ctx.snapshot.layout.workspace.layout.fixed_settings());
        ctk_scene::SteerTarget::yield_to_popup(if switches { layer_ui::steer_panel_switch(panel) } else { layer_ui::steer_tile(panel, tile_id) })
    });
    let prev = steer.map(|s| ctx.paint.begin_steer(Some(s)));
    bind_button_target(ctx, rect, part, node, &view.tooltip, opts);
    if let Some(prev) = prev { ctx.paint.end_steer(prev); }
}

fn paint_brush_wedge_tile(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, binding: ToolbarNumericBinding,
    axis: Axis, tile_style: layer_ui::TileStyle, slider_style: layer_ui::ToolbarSliderStyle,
    rect: Rect,
) -> Option<(f32, Rect, bool, bool)> {
    let bound = ctx.snapshot.controls.resolve_toolbar_slider(binding);
    let fallback = bound.is_none().then(|| ctx.snapshot.controls.resolve_toolbar_slider_fallback(binding)).flatten();
    let brush = &ctx.snapshot.brush;
    let default_numeric;
    let (numeric, base) = match (bound, fallback) {
        (Some(bound), _) => (&bound.field.numeric, bound.field.value),
        (None, Some(fallback)) => (&fallback.numeric, fallback.value),
        (None, None) => {
            default_numeric = binding.numeric();
            let val = if binding == ToolbarNumericBinding::BrushSize { brush.brush.diameter } else { brush.brush.opacity };
            (&default_numeric, val)
        }
    };
    let slider_id = brush_slider_id(BrushSliderTile { id: tile_id, binding });
    let value = if bound.is_some() { ctx.slider_value(&slider_id, base) } else { base };
    let fill = resolve_slider_fill_and_text(numeric, value).0;
    let (value_only, compact) = (numeric.compact_value(f64::from(value)), numeric.compact_text(f64::from(value)));
    let localization = &ctx.snapshot.settings.localization;
    let title = localization.text(binding.caption(false));
    let tile = BrushSliderTile { id: tile_id, binding };
    let (state, cap_state) = if bound.is_some() {
        let node = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
        let cap_node = ctx.scoped_node(toolbar_tile_node_id(ctx.panel, tile_id));
        (
            ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(node)),
            ctx.interaction_for_part(&PanelPartKey::ToolbarTile(tile_id), Some(cap_node)),
        )
    } else {
        (Interaction::DISABLED, Interaction::DISABLED)
    };
    let geom = BrushSliderGeometry::compute(rect, axis, tile_style, slider_style, BrushSliderMount::Tile);
    let thumb_tx = ctx.slider_thumb(&slider_id, geom.thumb_offset(fill));
    let bookmarks = if numeric.same_rules(&binding.numeric()) {
        slider_bookmarks_for(&ctx.snapshot.settings.settings, brush.brush.preset, binding, value)
    } else { Vec::new() };
    BrushWedgeSlider {
        binding, geom, tile_style,
        value_text: value_only.as_str(), unit: numeric.unit.as_str(), on_screen: numeric.on_screen, title: title.as_ref(),
        bookmarks: &bookmarks, thumb_transform: thumb_tx, state, cap_state,
    }
    .paint(&mut ctx.paint, ctx.theme);
    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    if bound.is_none() {
        ctx.push_part_cursor(rect, CursorIcon::Default, PanelPart::Local { key: DISABLED_SLIDER_KEY });
        ctx.declare_disabled_slider(&slider_id, rect, geom.track_rect, numeric, value);
        return None;
    }
    ctx.with_steer(Some(ctk_scene::SteerTarget::keep(toolbar_slider_steer(ctx.panel_mount, tile_id))), |ctx| {
        ctx.bind_slider(slider_id.clone(), thumb_tx, geom.travel_rect, geom.vertical, super::SliderSurface::Scrub, Some(geom.track_rect), geom.track_rect, numeric, value);
        ctx.parts.declare_tip(&PanelPartKey::Slider(slider_id), localization.text(binding.caption(numeric.on_screen)));
        if !geom.cap_rect.is_empty() && let Some(view) = ctx.snapshot.toolbar_tile(ctx.panel, tile_id, tile.control()) {
            ctx.with_exclusive_touch(|ctx| bind_toolbar_tile(ctx, ctx.panel, geom.cap_rect, tile_id, view));
        }
    });
    Some((value, geom.thumb_rect_at(fill), bound.is_some_and(|b| b.bookmark.is_some()), bookmarks.iter().any(|b| b.selected)))
}

pub(crate) const BRUSH_PREVIEW_KEY: u64 = 0xa97b_4b21;
const DISABLED_SLIDER_KEY: u64 = 0xa97b_4b22;

fn preview_bookmark_key(tile_id: u32) -> u64 { hash_key((9u8, tile_id)) }

pub(crate) fn slider_preview_claim(ctx: &CapyEventCtx<'_>, leaf: &ctk::RoutedHit<ctk::LocalHit, ComponentKey>, rect: Rect, ev: &PointerEvent)
    -> Option<ctk::DirectionalClaim<crate::scene::CapyComponent>> {
    let mount = leaf.target.mount;
    let slider = &ctx.state().panels.toolbar(mount)?.tiles.brush_slider;
    let tile = slider.preview_tile()?;
    let part = ctx.parts().with_panel(leaf.target, |_, part| part.key())?;
    if part != PanelPartKey::Local(BRUSH_PREVIEW_KEY) && part != PanelPartKey::Action(preview_bookmark_key(tile)) { return None; }
    slider.preview_swipe().claim(leaf, rect, ev, move |ctx: &mut CapyEventCtx<'_>, start, ev| {
        let state = ctx.state_mut();
        let reduced = state.motion.reduced_motion();
        state.panels.toolbar_mut(mount).is_some_and(|toolbar| {
            toolbar.tiles.bump_rev();
            toolbar.tiles.brush_slider.begin_preview_swipe(start, ev, reduced)
        })
    })
}

fn toolbar_slider_steer(mount: ctk::MountId, tile_id: u32) -> ctk_scene::SteerKey {
    ctk_scene::SteerKey::hashed(0x42, &ctk::hash_key((mount, tile_id)).to_le_bytes())
}

pub(crate) fn preview_uses_sample(binding: Option<ToolbarNumericBinding>, stroke_active: bool, strength_active: bool, strength_value: Option<f32>) -> bool {
    matches!(binding, Some(ToolbarNumericBinding::BrushStrength) if stroke_active)
        || matches!(binding, Some(ToolbarNumericBinding::BrushSize) if strength_active || strength_value.is_some_and(|v| v <= 0.0))
}

#[allow(clippy::too_many_arguments)]
fn paint_preview_overlay(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, control: ToolbarControl,
    show_bookmark: bool, bookmarked: bool, tile_style: layer_ui::TileStyle, axis: Axis,
    value: f32, strength: (bool, Option<f32>), body_filter: ctk_scene::HitPointerFilter, handle_rect: Rect, strip_rect: Rect, generation: u64, swipe: &PreviewSwipe,
) {
    let bound = control.slider().and_then(|binding| ctx.snapshot.controls.resolve_toolbar_slider(binding));
    let on_screen = bound.is_some_and(|bound| bound.field.numeric.on_screen);
    let (camera, scale) = (&ctx.snapshot.camera, (ctx.snapshot.camera.viewport[0] as f32 / ctx.viewport[0]).max(f32::EPSILON));
    let view_scale = bound.map_or(camera.zoom / scale, |bound| bound.field.preview_scale_at(value, camera.zoom, scale));
    let stamp = (!preview_uses_sample(bound.map(|b| b.binding), ctx.snapshot.stroke_active, strength.0, strength.1))
        .then(|| ctx.shared.toolbar_stamp.get()).flatten().map(|&(id, w, h, e, _, u)| (id, w, h, e, u));
    ctx.output.requested_toolbar_stamp = true;
    let bm_key = preview_bookmark_key(tile_id);
    let vp = Rect::from_size(ctx.viewport);
    let bm_state = ctx.interaction_for_action(bm_key, None);
    let card_hit = ctx.register_part(PanelPart::Local { key: BRUSH_PREVIEW_KEY });
    let steer = toolbar_slider_steer(ctx.panel_mount, tile_id);
    let mut painted_bm = None;
    let _ = mount_brush_slider_preview(
        &mut ctx.paint,
        ctx.theme,
        &BrushSliderPreviewMountSpec {
            preview: BrushSliderPreviewSpec {
                control, tile_style, axis, value, handle_rect, strip_rect, viewport: vp, free_rect: ctx.slider_preview_free_rect,
                stamp_texture: stamp, view_scale, show_bookmark, bookmarked,
                bookmark_state: bm_state, on_screen, localizer: &ctx.snapshot.settings.localization,
            },
            generation,
            steer,
            swipe,
            body_filter,
        },
        card_hit,
        |_, painted, label| { painted_bm = Some((painted, label.to_owned())); },
    );
    if let Some((painted, label)) = painted_bm {
        let entry = layer_ui_kit::components::brush_slider::brush_slider_preview_entry(generation, steer, None);
        ctx.with_overlay(|ctx| ctx.with_popup(entry, |ctx| {
            bind_painted_panel_button(ctx, painted, bm_key, UiAction::ToggleSliderBookmark { control },
                label.as_str(), PanelButtonOptions { author_id: Some("slider-bookmark"), icon_only: true, ..Default::default() });
        }));
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk::{MouseButton, PointerEvent};
    use layer_ui::{CommandId, Localizer, Platform, UiChange, UiLanguage, UiSession, UiSnapshot, regions};

    use super::*;
    use layer_ui::ContactPhase;
    use layer_ui_kit::components::controls::ToolChoiceItem;
    use layer_ui::ToolOption;
    use crate::host::WorkspaceHost;

    fn assert_mounted_tool_choices(preset: layer_ui::WorkspacePreset) {
        use ctk_scene::DrawCmd;
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], preset);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut snap = crate::tests::snapshot_of(&mut session);
        let selection = layer_ui_kit::CapyTheme::from_palette(&snap.settings.palette_for(layer_ui::Theme::Light), false).palette.selection.0;
        let mut differences = Vec::new();
        let selections: &[Option<CommandId>] = match preset {
            layer_ui::WorkspacePreset::Photographer => &[None, Some(CommandId::Pen)],
            _ => &[None],
        };
        for (seq, &command) in selections.iter().enumerate() {
            if let Some(command) = command {
                let change = session.dispatch(UiAction::Invoke { command }).unwrap();
                snap = snap.publish_session(&mut session, change, seq as u64);
            }
            let expected = session.panel_view(Panel::Toolbar).unwrap();
            host.update_snapshot(Arc::new(snap.clone()), seq as u64);
            let (frame, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(false), seq as u64);
            let toolbar = &inventory.panels["Toolbar"];
            let tree = host.build_accessibility_tree();
            let mut selected = 0;
            for tile in expected.tiles.iter().filter(|tile| !matches!(tile.choice.control, ToolbarControl::Divider | ToolbarControl::Color)) {
                let id = tile.id.unwrap();
                let bounds = host.latest_layout().hits.iter().find_map(|(rect, hit)| matches!(
                    host.latest_layout().parts.panel(*hit),
                    Some((Panel::Toolbar, PanelPart::ToolbarTile { tile_id, .. })) if tile_id == id
                ).then_some(*rect)).expect("mounted tool group");
                let icon = toolbar.elements.iter().find(|item| {
                    let ink = Rect::from_array(item.rect);
                    item.kind == ElementKind::Icon && item.text.as_deref() != Some("layer-tool-group-symbolic")
                        && ink.intersect(bounds) == ink
                }).and_then(|item| item.text.as_deref());
                let highlighted = frame.scene.display_list.commands.iter().any(|draw| {
                    matches!(draw, DrawCmd::QuadSdf { fill, .. } if *fill == selection)
                        && draw.world_bounds(&frame.scene.transforms) == bounds
                });
                let node_id = toolbar_tile_node_id(Panel::Toolbar, id);
                let node = &tree.nodes.iter().find(|(id, _)| *id == node_id).expect("mounted accessible tool").1;
                assert_eq!(node.label(), Some(tile.tooltip.as_str()));
                assert_eq!(node.state_description() == Some("Selected"), tile.choice.selected);
                assert!(node.supports_action(accesskit::Action::Click));
                if command == Some(CommandId::Pen) && tile.choice.selected {
                    host.pointer_hover(Some([bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5]), 100);
                    host.tick_timers(host.next_timer_ns().expect("toolbar tooltip timer"));
                    assert!(matches!(&host.active_tooltip_popup().expect("mounted tooltip").kind,
                        ctk::PopupKind::Tooltip(tip) if *tip.text == *tile.tooltip));
                }
                selected += usize::from(tile.choice.selected);
                if icon != Some(tile.choice.icon) || highlighted != tile.choice.selected {
                    differences.push((command, tile.choice.control, tile.choice.icon, icon.map(str::to_owned), tile.choice.selected, highlighted));
                }
            }
            assert_eq!(selected, 1, "the shipped workspace has one active tool group");
            if command == Some(CommandId::Pen) {
                assert!(expected.tiles.iter().any(|tile| tile.choice.selected && tile.tooltip.starts_with("Pen · Brush")));
            }
        }
        assert!(differences.is_empty(), "{preset:?}: (command, control, expected icon, painted icon, expected selection, painted selection): {differences:?}");
    }

    #[test]
    fn picking_another_layer_swaps_the_move_tools_icon_and_moves_nothing() {
        use layer_ui::{CustomizationAction, HeaderAction, HeaderItem, HeaderZone, LayerAction, TileStyle, ToolSlotId};
        for style in TileStyle::ALL {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 2400], layer_ui::WorkspacePreset::Illustrator);
            let control = ToolbarControl::ToolSlot { slot: ToolSlotId::Operation };
            for action in [
                CustomizationAction::SetTileStyle { panel: Panel::Toolbar, style },
                CustomizationAction::Header { action: HeaderAction::Add { zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control } } },
            ] { session.dispatch(UiAction::Customize { action }).unwrap(); }
            let paint = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
            session.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
            let vector = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
            session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
            let mut host = WorkspaceHost::new();
            let mut shown = |id: u64, seq: u64| {
                session.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: false } }).unwrap();
                host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut session)), seq);
                let (_, inventory) = host.build_scene_with_inventory([1440., 2400.], 1., Some(false), seq);
                let layout = host.latest_layout();
                let tiles: Vec<Rect> = layout.hits.iter().filter(|&(_, hit)| layout.parts.with_header(*hit, |_| ()).is_some()
                    || matches!(layout.parts.panel(*hit), Some((Panel::Toolbar, _)))).map(|(rect, _)| *rect).collect();
                let icons: Vec<_> = inventory.panels["Toolbar"].elements.iter().filter(|item| item.kind == ElementKind::Icon)
                    .map(|item| (item.rect, item.text.clone().unwrap())).collect();
                (tiles, icons)
            };
            let [on_paint, on_vector, back] = [(paint, 1), (vector, 2), (paint, 3)].map(|(id, seq)| shown(id, seq));
            assert!(on_paint.0.len() > 10);
            assert_eq!(on_paint, back, "{style:?}");
            assert_eq!(on_paint.0, on_vector.0, "{style:?}: every tile keeps its place and size");
            let changed: Vec<_> = on_paint.1.iter().zip(&on_vector.1).filter(|(a, b)| a != b)
                .map(|(a, b)| (a.0 == b.0, a.1.as_str(), b.1.as_str())).collect();
            assert_eq!(on_paint.1.len(), on_vector.1.len());
            assert_eq!(changed, [(true, "move-layer", "move")], "{style:?}");
        }
    }

    #[test]
    fn mounted_parity_paint_toolbar_paints_the_resolved_tool_groups() {
        assert_mounted_tool_choices(layer_ui::WorkspacePreset::Illustrator);
    }

    #[test]
    fn mounted_parity_photo_toolbar_highlights_the_resolved_active_tool() {
        assert_mounted_tool_choices(layer_ui::WorkspacePreset::Photographer);
    }

    #[test]
    fn mounted_parity_sketch_brush_rail_preserves_native_thumb_and_track_sizes() {
        use ctk_scene::DrawCmd;
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut session)), 1);
        let scene = host.build_scene([1440., 900.], 1., Some(false), 1).scene;
        let mut sizes = Vec::new();
        let mut wedge = Vec::new();
        for (rect, hit) in host.latest_layout().hits.iter() {
            let Some((_, PanelPart::Slider { id: id @ (SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_)), vertical: true, tx, .. })) =
                host.latest_layout().parts.panel(*hit) else { continue };
            let thumb = scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::GlassPanel { rect, transform, .. } | DrawCmd::QuadSdf { rect, transform, .. } if *transform == tx => Some([rect.width, rect.height]),
                _ => None,
            }).expect("mounted slider thumb");
            sizes.push(thumb);
            if matches!(id, SliderId::ToolbarSize(_)) {
                for cmd in &scene.display_list.commands {
                    if let DrawCmd::Polyline { vertices, .. } = cmd
                        && vertices.len() == 2 && vertices[0].width < vertices[1].width
                        && !cmd.world_bounds(&scene.transforms).intersect(*rect).is_empty() {
                        wedge.push([vertices[0].width, vertices[1].width]);
                    }
                }
            }
        }
        let native = layer_ui::TOOLBAR_SLIDER_PAINT;
        assert_eq!((sizes, wedge), (vec![[native.thumb[1], native.thumb[0]]; 2], vec![[2. * native.narrow, 2. * native.wide]]));
    }

    #[test]
    fn sketch_slider_caps_open_the_preview_without_changing_the_brush_value() {
        let vp = [1440., 900.];
        for (control, label) in [(ToolbarControl::BrushSizeSlider, "Brush size slider"), (ToolbarControl::BrushStrengthSlider, "Strength slider")] {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut session)), 1);
            host.build_scene(vp, 1., Some(false), 1);
            let track = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                match host.latest_layout().parts.panel(*hit)?.1 {
                    PanelPart::Slider { id: SliderId::ToolbarSize(_), .. } if control == ToolbarControl::BrushSizeSlider => Some(*r),
                    PanelPart::Slider { id: SliderId::ToolbarStrength(_), .. } if control == ToolbarControl::BrushStrengthSlider => Some(*r),
                    _ => None,
                }
            }).expect("mounted native brush track");
            assert_eq!([track.width, track.height], [54., 202.]);
            let y = track.y - 10.;
            let pos = [track.x + 27., y + 4.];
            let (_, hit, bounds) = host.latest_layout().hits.hit_test(pos).expect("slider cap has a mounted owner");
            assert_eq!(bounds, Rect::new(6., y, 54., 8.));
            let Some((panel, PanelPart::ToolbarTile { tile_id, control: actual })) = host.latest_layout().parts.panel(*hit) else { panic!("{label} cap resolves to {hit:?}") };
            assert_eq!(actual, control);
            let tree = host.build_accessibility_tree();
            let node = &tree.nodes.iter().find(|(id, _)| *id == toolbar_tile_node_id(panel, tile_id)).unwrap().1;
            assert_eq!((node.role(), node.label()), (accesskit::Role::Button, Some(label)));
            host.pointer_hover(Some(pos), 100);
            host.tick_timers(host.next_timer_ns().expect("cap tooltip timer"));
            assert!(matches!(&host.active_tooltip_popup().unwrap().kind, ctk::PopupKind::Tooltip(tip) if *tip.text == *label));
            for (phase, time) in [(PointerPhase::Down, 2_000_000_000), (PointerPhase::Up, 2_000_000_001)] {
                let update = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, time));
                assert!(update.ui_actions().next().is_none(), "cap sent a brush edit or tile command");
                assert_eq!(host.has_pointer_capture(), phase == PointerPhase::Down);
            }
            assert!(host.build_scene(vp, 1., Some(false), 2_000_000_002).panels.requested_toolbar_stamp);
            let expected = session.context_menu(layer_ui::ContextTarget::Tile { panel, tile: tile_id }).unwrap();
            let check_menu = |host: &WorkspaceHost| {
                let menu = host.active_menu_popup().expect("slider context menu");
                assert!(menu.items.iter().map(|i| (&i.label, i.selected.map(ctk::ChoiceIndicator::active), &i.action))
                    .eq(expected.sections.iter().flatten().map(|i| (&i.label, i.selected, &i.action))));
            };
            for position in [pos, [pos[0], track.y + track.height * 0.5]] {
                let event = ctk::SecondaryClickEvent { source: ctk::PointerSource::Mouse { button: MouseButton::Secondary },
                    pos: position, modifiers: Default::default(), now_ns: 2_000_000_003 };
                assert!(host.secondary_click_for_scene(event, 0, None).popup_changed);
                check_menu(&host);
                assert!(host.close_menu_popup().needs_rebuild);
            }
            let source = ctk::PointerSource::Touch { id: 9 };
            host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, pos, vp, 3_000_000_000));
            host.tick_timers(3_000_000_000 + ctk::LONG_PRESS_NS);
            check_menu(&host);
            host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, pos, vp, 4_000_000_000));
            assert!(!host.has_pointer_capture());
        }
    }

    #[test]
    fn mounted_parity_sketch_brush_rail_ends_with_two_rows_of_grip_dots() {
        use ctk_scene::DrawCmd;
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
        let rail = session.state().workspace.layout.panels.iter().find(|panel| panel.tiles().iter()
            .any(|tile| tile.control == ToolbarControl::BrushSizeSlider)).unwrap().id;
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut session)), 1);
        let scene = host.build_scene([1440., 900.], 1., Some(false), 1).scene;
        let grip = host.latest_layout().hits.iter().find_map(|(r, h)| matches!(
            host.latest_layout().parts.panel(*h), Some((panel, PanelPart::TileGrip { .. })) if panel == rail
        ).then_some(*r)).expect("brush rail grip");
        let glyph = Rect::new(grip.x + (grip.width - 16.) * 0.5,
            grip.y + (grip.height - 16.) * 0.5 - 2., 16., 16.);
        assert!(scene.display_list.commands.iter().any(|cmd| matches!(cmd,
            DrawCmd::Icon { icon, rotation, .. } if icon.as_str() == "layer-grip-symbolic"
                && *rotation == ctk_scene::Rotation::degrees(90.) && cmd.world_bounds(&scene.transforms) == glyph)));
    }

    #[test]
    fn choice_menu_retains_selected_and_disabled_entries() {
        let items = [
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, label: "A".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionNew },
                tap_action: None, selected: true, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: false, disabled_reason: None, tooltip: None, label: "B".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionAdd },
                tap_action: None, selected: false, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, label: "C".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionSubtract },
                tap_action: None, selected: false, preview: None, changed: false,
            },
        ];
        let menu = super::super::tool_settings::tool_choice_menu("Selection", items.iter().map(ToolChoiceItem::Choice)).unwrap();
        assert_eq!(menu.sections[0].len(), 3);
        assert_eq!(menu.sections[0][0].selected, Some(true));
        assert!(!menu.sections[0][1].enabled);
        assert_eq!(menu.sections[0][2].action, Some(UiAction::Invoke { command: CommandId::SelectionSubtract }));
    }

    #[test]
    fn extract_bookmark_field_reads_size_and_strength_bookmarks() {
        let mut s = UiSession::blank_localized(
            TestRenderer, [800, 600], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        s.dispatch(UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider }).unwrap();
        let snap = UiSnapshot::from_state(
            s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        );
        let vals = bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, ToolbarNumericBinding::BrushSize);
        assert_eq!(vals.len(), 1);
    }

    #[test]
    fn held_wedge_applies_size_on_down_and_preview_uses_live_stamp() {
        let mut session = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snap), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);
        let tile = host.latest_layout().hits.iter().find_map(|(rect, hit)| host.latest_layout().parts.with_panel(*hit, |_, part| {
            matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::ToolSlot { .. } | ToolbarControl::Command { .. }, .. }).then_some(*rect)
        }).flatten()).expect("mounted tool button");
        let center = [tile.x + tile.width * 0.5, tile.y + tile.height * 0.5];
        for source in [ctk::PointerSource::Mouse { button: MouseButton::Primary }, ctk::PointerSource::Pen { tool_id: 3 }] {
            host.pointer_hover_with(Some(center), Some(source), Default::default(), 90);
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{source:?} over tool button");
        }
        let (slider_id, thumb, track, vertical, numeric, hit, panel) = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |panel, part| {
            match part {
                PanelPart::Slider { id: id @ SliderId::ToolbarSize(_), tx, track_offset, vertical, numeric, .. } =>
                    Some((id.clone(), *tx, track_offset.translate(r.x, r.y), *vertical, numeric.clone(), *r, panel)),
                _ => None,
            }
        }).flatten()).expect("toolbar wedge");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let node = slider_node_id(panel, &slider_id);
        assert_eq!(host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).unwrap().1.bounds(), Some(ctk::a11y::ak_rect(hit)));
        host.pointer_hover(Some(pos), 99);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], 100));
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 84.0);
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 101);
        assert!(!painted.panels.requested_toolbar_stamp, "a track press shows no preview until it moves");
        let thumb_position = |frame: &crate::BuiltScene| frame.scene.transforms.get(thumb).unwrap().translation;
        let fill = resolve_slider_fill_and_text(&numeric, 84.0).0;
        assert_eq!(thumb_position(&painted), ctk::widget::slider::slider_thumb_offset(track, vertical, fill).map(f32::trunc));
        let move_pos = if vertical { [pos[0], pos[1] - track.height * 0.2] }
            else { [pos[0] + track.width * 0.2, pos[1]] };
        let movement = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, move_pos, [1440.0, 900.0], 101));
        assert!(movement.needs_rebuild);
        let value = host.optimistic_slider(&slider_id).unwrap();
        assert!(value > 84.0);
        let live = host.build_scene([1440.0, 900.0], 1.0, Some(true), 101);
        assert_eq!(thumb_position(&live), ctk::widget::slider::slider_thumb_offset(track, vertical,
            resolve_slider_fill_and_text(&numeric, value).0).map(f32::trunc));
        assert_ne!(thumb_position(&painted), thumb_position(&live));
        for action in movement.into_ui_actions() { session.dispatch(action).unwrap(); }
        host.set_toolbar_stamp(Some((77_777, 128, 128, value, 1.0, false)));
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 102);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_777, .. }
        )));
        let escape = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 103);
        assert!(escape.consumed && !host.has_pointer_capture());
        for action in escape.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);
        assert!(host.build_scene([1440.0, 900.0], 1.0, Some(true), 104).scene.hit_regions.popover().is_none());
        let release = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, move_pos, [1440.0, 900.0], 105));
        for action in release.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);
        assert!(!host.has_pointer_capture());

        let pen = host.pen_event_with_tool(8, ContactPhase::Down, pos, [1440.0, 900.0], 1_000_000);
        for action in pen.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 84.0);
        let held = host.tick_timers(601_000_000);
        assert!(held.ui_actions().next().is_none());
        assert!(host.has_pointer_capture(), "stationary pen grip must retain slider capture");
        let pen_up = host.pen_event_with_tool(8, ContactPhase::Up, pos, [1440.0, 900.0], 611_000_000);
        for action in pen_up.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 84.0);
        assert!(!host.build_scene([1440.0, 900.0], 1.0, Some(true), 611_100_000).panels.requested_toolbar_stamp, "a track tap moves the knob without the preview");
        for phase in [ContactPhase::Down, ContactPhase::Up] { let _ = host.pen_event_with_tool(8, phase, pos, [1440.0, 900.0], 611_200_000); }
        let transient = host.build_scene([1440.0, 900.0], 1.0, Some(true), 612_000_000);
        assert!(transient.panels.requested_toolbar_stamp);
        let canvas = [720.0, 450.0];
        assert!(!host.latest_layout().hits.iter().any(|(r, _)| r.contains(canvas)));
        assert!(!transient.scene.hit_regions.opaque_at(canvas), "nonmodal preview must not steal canvas");
        let receipt = transient.scene.hit_regions.popover().expect("nonmodal transient receipt");
        assert!(transient.scene.hit_regions.opaque_hit_for(canvas, ctk_scene::HitPointerKind::Mouse).is_none_or(|r| r.surface != Some(receipt.id)));
        assert!(host.dismiss_transient(Some(receipt.id.value)).consumed);
        assert!(!host.dismiss_transient(Some(receipt.id.value)).consumed);
        let settled = host.build_scene([1440.0, 900.0], 1.0, Some(true), 614_000_000);
        assert!(!settled.panels.requested_toolbar_stamp);
        assert!(!settled.scene.hit_regions.opaque_at(canvas));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], 615_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 900.0], 616_000_000));
        let reopened = host.build_scene([1440.0, 900.0], 1.0, Some(true), 616_000_001);
        assert_ne!(reopened.scene.hit_regions.popover().unwrap().id, receipt.id);
        assert!(!host.dismiss_transient(Some(receipt.id.value)).consumed, "old presented receipt cannot dismiss a new popup");
        let escape = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 617_000_000);
        assert!(escape.consumed && escape.needs_rebuild);
        assert!(!host.build_scene([1440.0, 900.0], 1.0, Some(true), 618_000_000).panels.requested_toolbar_stamp);

        let mut seq = 2u64;
        let mut now = 700_000_000u64;
        let mut publish = |session: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, now: u64| {
            seq += 1;
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), all, seq).publish_session(session, all, seq);
            host.update_snapshot(Arc::new(snap), now);
        };
        let preview_media = |frame: &crate::BuiltScene| {
            let pop = frame.scene.hit_regions.popover().expect("preview popover");
            let card = frame.scene.hit_regions.surface_bounds(pop.id).expect("preview bounds");
            let in_card = |clip: Option<ctk_scene::ClipId>| {
                clip.and_then(|c| frame.scene.clips.resolved_shaped(c, &frame.scene.transforms))
                    == Some((card, ctk_scene::Radii::ZERO, ctk_scene::ShapeKind::Superellipse))
            };
            let circles: Vec<_> = frame.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
                ctk_scene::DrawCmd::QuadSdf { rect, radii, shape: ctk_scene::ShapeKind::Circle, fill, border_width, clip, .. } if in_card(clip) =>
                    Some((rect, radii, fill, border_width)),
                _ => None,
            }).collect();
            let images: Vec<u64> = frame.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
                ctk_scene::DrawCmd::Image { texture_id, clip, .. } if in_card(clip) => Some(texture_id),
                _ => None,
            }).collect();
            (card, circles, images)
        };
        let pen_stroke = |session: &mut UiSession<TestRenderer>, phase: layer_engine::PenPhase, t: u64| {
            let [x, y, w, h] = session.state().camera.work_area;
            session.pen(layer_engine::PenEvent {
                device_id: 1, sequence: t, timestamp_ns: t, view_revision: 0,
                surface_position: layer_core::Point { x: x + w * 0.5, y: y + h * 0.5 },
                pressure: if phase == layer_engine::PenPhase::Down { 1.0 } else { 0.0 },
                tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0,
                phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
            });
            let _ = session.frame(t + 1_000_000, t + 16_000_000).unwrap();
        };
        let str_track = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |_, part| match part {
            PanelPart::Slider { id: SliderId::ToolbarStrength(_), track_offset, .. } => Some(track_offset.translate(r.x, r.y)),
            _ => None,
        }).flatten()).expect("toolbar strength wedge");
        let str_pos = [str_track.x + str_track.width * 0.5, str_track.y + str_track.height * 0.5];
        let str_move = if vertical { [str_pos[0], str_pos[1] + str_track.height * 0.2] } else { [str_pos[0] - str_track.width * 0.2, str_pos[1]] };
        let touch = |id, phase, p, t| PointerEvent::from_source(ctk::PointerSource::Touch { id }, phase, p, [1440.0, 900.0], t);

        host.set_toolbar_stamp(None);
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 40.0 }).unwrap();
        session.dispatch(UiAction::SetZoom { zoom: 3.0 }).unwrap();
        pen_stroke(&mut session, layer_engine::PenPhase::Down, now);
        assert!(session.engine().has_active_stroke());
        publish(&mut session, &mut host, now);
        now += 16_000_000;
        for ev in [touch(21, PointerPhase::Down, pos, now), touch(21, PointerPhase::Move, move_pos, now + 8_000_000)] {
            for a in host.dispatch_pointer(ev).into_ui_actions() { session.dispatch(a).unwrap(); }
        }
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let live_size = host.optimistic_slider(&slider_id).unwrap_or(session.state().brush.diameter);
        let cold_pen = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        assert!(cold_pen.panels.requested_toolbar_stamp);
        assert!(!cold_pen.scene.hit_regions.opaque_at(canvas));
        let (_, circles, images) = preview_media(&cold_pen);
        assert!(images.is_empty() && circles.len() == 1);
        assert!((circles[0].0.width - live_size * 3.0).abs() < 0.5);
        assert_eq!(circles[0].1, ctk_scene::Radii::uniform(circles[0].0.width * 0.5));

        pen_stroke(&mut session, layer_engine::PenPhase::Up, now);
        assert!(!session.engine().has_active_stroke());
        session.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let zoomed = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, z_circles, z_images) = preview_media(&zoomed);
        assert!(z_images.is_empty() && z_circles.len() == 1);
        assert!((z_circles[0].0.width - live_size * 1.5).abs() < 0.5);

        host.set_toolbar_stamp(Some((88_888, 128, 128, 1.0, 1.0, false)));
        now += 16_000_000;
        let handed_off = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, ho_circles, ho_images) = preview_media(&handed_off);
        assert!(ho_circles.is_empty() && ho_images == vec![88_888], "TextureReady replaces sample without another drag");

        pen_stroke(&mut session, layer_engine::PenPhase::Down, now);
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let warm_size_during = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, ws_circles, ws_images) = preview_media(&warm_size_during);
        assert!(ws_circles.is_empty() && ws_images == vec![88_888], "warm Size tip stays while only Size moves");

        for ev in [touch(22, PointerPhase::Down, str_pos, now + 4_000_000), touch(22, PointerPhase::Move, str_move, now + 12_000_000)] {
            for a in host.dispatch_pointer(ev).into_ui_actions() { session.dispatch(a).unwrap(); }
        }
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let warm_str_during = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, str_circles, str_images) = preview_media(&warm_str_during);
        assert!(str_images.is_empty() && str_circles.len() == 1, "Strength uses fitted sample during stroke even when warm");

        let nudge_size = if vertical { [move_pos[0], move_pos[1] - 4.0] } else { [move_pos[0] + 4.0, move_pos[1]] };
        for a in host.dispatch_pointer(touch(21, PointerPhase::Move, nudge_size, now + 4_000_000)).into_ui_actions() {
            session.dispatch(a).unwrap();
        }
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let both_active = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, both_circles, both_images) = preview_media(&both_active);
        assert!(both_images.is_empty() && both_circles.len() == 1, "Size stays diameter guide while Strength is held alongside it");

        for a in host.dispatch_pointer(touch(22, PointerPhase::Up, str_move, now + 4_000_000)).into_ui_actions() {
            session.dispatch(a).unwrap();
        }
        for a in host.dispatch_pointer(touch(21, PointerPhase::Up, nudge_size, now + 8_000_000)).into_ui_actions() {
            session.dispatch(a).unwrap();
        }
        pen_stroke(&mut session, layer_engine::PenPhase::Up, now + 12_000_000);
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
        host.set_toolbar_stamp(None);
        now += 32_000_000;
        publish(&mut session, &mut host, now);
        let _ = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        for ev in [touch(23, PointerPhase::Down, pos, now + 4_000_000), touch(23, PointerPhase::Move, move_pos, now + 12_000_000)] {
            for a in host.dispatch_pointer(ev).into_ui_actions() { session.dispatch(a).unwrap(); }
        }
        now += 16_000_000;
        publish(&mut session, &mut host, now);
        let reopened_cold = host.build_scene([1440.0, 900.0], 1.0, Some(true), now);
        let (_, rc_circles, rc_images) = preview_media(&reopened_cold);
        assert!(rc_images.is_empty() && rc_circles.len() == 1, "changing brush and reopening uses cold sample");
        for a in host.dispatch_pointer(touch(23, PointerPhase::Up, move_pos, now + 4_000_000)).into_ui_actions() {
            session.dispatch(a).unwrap();
        }
    }

    #[test]
    fn horizontal_preview_lies_beyond_strip_and_tracks_accepted_size() {
        let mut session = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let mut layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let panel = Panel::Commands;
        let ids: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
        for id in ids { layout.remove_tool(panel, id).unwrap(); }
        layout.insert_tools(panel, None, &[ToolbarControl::BrushSizeSlider, ToolbarControl::Color]).unwrap();
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        let cap_tile = session.state().workspace.layout.panel(panel).unwrap().tiles()[0].id;
        session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetSliderStyle {
            panel, tile: cap_tile, style: layer_ui::ToolbarSliderStyle { show_value: true, expand: false },
        } }).unwrap();
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let snapshot = |session: &mut UiSession<TestRenderer>| {
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            Arc::new(UiSnapshot::from_state(session.state(), all, 0).publish_session(session, all, 0))
        };
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let vp = [1440.0, 900.0];
        host.update_snapshot(snapshot(&mut session), 1);
        host.build_scene(vp, 1.0, Some(false), 1);
        let cap = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |p, part|
            (p == panel && matches!(part, PanelPart::ToolbarTile { tile_id, .. } if *tile_id == cap_tile)).then_some(*r)
        ).flatten()).expect("optional mounted readout cap");
        let cap_pos = [cap.x + cap.width * 0.5, cap.y + cap.height * 0.5];
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, cap_pos, vp, 10));
            for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
        }
        assert_eq!(session.state().brush.diameter, 18.0, "readout cap opens preview without writing size");
        let preview_built = host.build_scene(vp, 1.0, Some(false), 11);
        assert!(preview_built.panels.requested_toolbar_stamp);
        let tile = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts.with_panel(*hit, |p, part|
            (p == panel && matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Color, .. })).then_some(*r)
        ).flatten()).unwrap();
        let tile_pt = [tile.x + tile.width * 0.5, tile.y + tile.height * 0.5];
        let shared = Arc::new(ctk_runtime::state::RuntimeCore::default());
        shared.ui.set_hit_regions(preview_built.scene.hit_regions);
        let (ui_tx, ui_rx) = std::sync::mpsc::channel();
        struct NoopWake;
        impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let mut router = ctk_runtime::router::InputRouter::new(
            Arc::clone(&shared),
            ctk_runtime::state::CompSender::new(std::sync::mpsc::channel().0, Arc::new(NoopWake)),
            ctk_runtime::state::ShellUiSender::from_channel(ui_tx),
        );
        router.handle(ctk_runtime::router::RouterInput::PointerEnter {
            position_logical: tile_pt, scale: 1.0, modifiers: Default::default(), time: ctk_runtime::router::InputTimestamp::same(12),
        }, |_| {});
        router.handle(ctk_runtime::router::RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: Default::default(), press_grant: None, time: ctk_runtime::router::InputTimestamp::same(12),
        }, |_| {});
        let mut press = crate::UiEventOutcome::default();
        for msg in ui_rx.try_iter() {
            match msg {
                ctk_runtime::state::ShellUiMsg::SurfacesDismissed { ids, input_ns, .. } => {
                    let _ = host.dismiss_surfaces(&ids, input_ns);
                }
                ctk_runtime::state::ShellUiMsg::Pointer { phase, source, position_logical, popup_state, input_ns, .. } => {
                    press = host.dispatch_pointer_routed(
                        PointerEvent::from_source(source, phase, position_logical, vp, input_ns),
                        (0, None, None),
                        popup_state,
                    );
                }
                _ => {}
            }
        }
        assert!(press.ui_actions().next().is_none() && host.has_pointer_capture());
        assert!(!host.build_scene(vp, 1.0, Some(false), 13).panels.requested_toolbar_stamp);
        let cancel = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [0., 0.], vp, 14));
        assert!(cancel.ui_actions().next().is_none() && !host.has_pointer_capture());
        let track = host.latest_layout().hits.iter().find_map(|(rect, hit)| host.latest_layout().parts.with_panel(*hit, |p, part| {
            match part {
                PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical: false, .. } if p == panel =>
                    Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }
        }).flatten()).expect("horizontal toolbar wedge");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, 100));
        let held = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [pos[0], pos[1] + 6.0], vp, 100));
        for action in down.into_ui_actions().chain(held.into_ui_actions()) { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 84.0);
        host.update_snapshot(snapshot(&mut session), 101);
        host.set_toolbar_stamp(Some((77_778, 128, 128, 84.0, 1.0, false)));
        host.build_scene(vp, 1.0, Some(false), 101);
        let card = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts.with_panel(*hit, |p, part|
            (p == panel && matches!(part, PanelPart::Local { key: BRUSH_PREVIEW_KEY })).then_some(*r)
        ).flatten()).expect("mounted popup card");
        assert!(card.y > track.max_y(), "preview must extend beyond the toolbar strip");
        let moved = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [pos[0] + track.width * 0.2, pos[1]], vp, 200));
        for action in moved.into_ui_actions() { session.dispatch(action).unwrap(); }
        let size = session.state().brush.diameter;
        assert!(size > 84.0);
        host.update_snapshot(snapshot(&mut session), 201);
        host.set_toolbar_stamp(Some((77_779, 128, 128, size, 1.0, false)));
        let painted = host.build_scene(vp, 1.0, Some(false), 201);
        assert!(painted.panels.requested_toolbar_stamp);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_779, .. }
        )));
        let escape = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 202);
        assert!(escape.consumed && !host.has_pointer_capture());
        for action in escape.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);

        host.update_snapshot(snapshot(&mut session), 203);
        host.build_scene(vp, 1.0, Some(false), 203);
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, 204));
        for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(host.has_pointer_capture());
        let previous = session.state().toolbar_context();
        session.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
        assert_ne!(session.state().toolbar_context(), previous);
        let new_diameter = session.state().brush.diameter;
        host.update_snapshot(snapshot(&mut session), 205);
        assert!(!host.has_pointer_capture(), "brush context change cancels the mounted old contact");
        assert!(!host.build_scene(vp, 1.0, Some(false), 205).panels.requested_toolbar_stamp);
        for phase in [PointerPhase::Move, PointerPhase::Up] {
            let stale = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [pos[0] + track.width * 0.2, pos[1]], vp, 206));
            for action in stale.into_ui_actions() { session.dispatch(action).unwrap(); }
        }
        assert_eq!(session.state().brush.diameter, new_diameter, "old contact must not modify the new brush");
    }

    #[test]
    fn toolbar_range_option_drags_both_low_and_high_handles_on_horizontal_and_vertical_axes() {
        let mut s = UiSession::blank_localized(
            TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        s.dispatch(UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 7 } }).unwrap();
        s.set_host_attention(true);
        assert!(s.state().tool_options().iter().any(|o| matches!(o, ToolOption::Range { .. })));

        let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        let mut base_snap = UiSnapshot::from_state(s.state(), all, 0).publish_session(&mut s, all, 0);
        let mut layout = base_snap.layout.workspace.layout.clone();
        for panel in [Panel::Commands, Panel::Toolbar] {
            let tiles: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
            for tile in tiles { layout.remove_tool(panel, tile).unwrap(); }
            layout.insert_tools(panel, None, &[ToolbarControl::ToolOptions { style: ToolOptionsStyle::default() }]).unwrap();
        }
        layout.set_tile_style(Panel::Toolbar, layer_ui::TileStyle::Large, [1440.0, 900.0]).unwrap();
        let mut layout_snap = (*base_snap.layout).clone();
        layout_snap.workspace.layout = layout.clone();
        base_snap.layout = Arc::new(layout_snap);
        base_snap.layout_input = Arc::new(layer_ui::LayoutResolveInput::from(layout));

        let controls = base_snap.controls.clone();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(base_snap), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);

        let find_range = |host: &WorkspaceHost, want_panel: Panel, want_vertical: bool| {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |p, part| match part {
                    PanelPart::NumericRange { ids, vertical, .. }
                        if p == want_panel && *vertical == want_vertical => Some((*r, ids.clone())),
                    _ => None,
                }).flatten()
            }).unwrap_or_else(|| panic!("missing {want_panel:?} NumericRange hit (vertical={want_vertical})"))
        };

        let (h_rect, h_ids) = find_range(&host, Panel::Commands, false);
        assert_eq!(h_ids, [SliderId::ToolSetting("tonal_lower"), SliderId::ToolSetting("tonal_upper")]);
        let hy = h_rect.y + h_rect.height * 0.5;
        let lo_ref = controls.find_action(layer_ui::ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "tonal_lower".into(), value: 0.0 }).unwrap();
        let hi_ref = controls.find_action(layer_ui::ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "tonal_upper".into(), value: 0.0 }).unwrap();
        let h_lo_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.x + 12.0, hy], [1440.0, 900.0], 10));
        let h_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.35, hy], [1440.0, 900.0], 11));
        assert!(h_lo_down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if *source == lo_ref)));
        assert!(h_lo.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Up { .. } })));

        let h_hi_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.max_x() - 12.0, hy], [1440.0, 900.0], 12));
        let h_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.72, hy], [1440.0, 900.0], 13));
        assert!(h_hi_down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if *source == hi_ref)));
        assert!(h_hi.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Up { .. } })));

        let (v_rect, v_ids) = find_range(&host, Panel::Toolbar, true);
        assert_eq!(v_ids, [SliderId::ToolSetting("tonal_lower"), SliderId::ToolSetting("tonal_upper")]);
        let vx = v_rect.x + v_rect.width * 0.5;
        let v_lo_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.max_y() - 8.0], [1440.0, 900.0], 20));
        let v_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.65], [1440.0, 900.0], 21));
        assert!(v_lo_down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if *source == lo_ref)));
        assert!(v_lo.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Up { .. } })));

        let v_hi_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.y + 8.0], [1440.0, 900.0], 22));
        let v_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.30], [1440.0, 900.0], 23));
        assert!(v_hi_down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if *source == hi_ref)));
        assert!(v_hi.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Up { .. } })));

        host.build_scene([1440.0, 900.0], 1.0, Some(true), 24);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        for (panel, ids) in [(Panel::Commands, h_ids), (Panel::Toolbar, v_ids)] {
            for (id, expected_ref) in ids.into_iter().zip([lo_ref, hi_ref]) {
                let outcome = host.apply_accessibility_action(accesskit::ActionRequest {
                    action: accesskit::Action::Increment, target_tree: accesskit::TreeId::ROOT,
                    target_node: crate::a11y::slider_input_node_id(panel, &id), data: None,
                }, 25);
                assert!(outcome.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if *source == expected_ref)));
            }
        }

    }

    #[test]
    fn a_finger_swipe_from_the_preview_card_to_its_toolbar_closes_the_card() {
        let vp = [1440.0, 900.0];
        let (finger, pen) = (ctk::PointerSource::Touch { id: 11 }, ctk::PointerSource::Pen { tool_id: 7 });
        for control in [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider] {
            let mut session = crate::tests::test_session_with_preset(Platform::Ios, [1440, 900], layer_ui::WorkspacePreset::Painter);
            let mut host = WorkspaceHost::with_platform(Platform::Ios);
            host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut session)), 1);
            let mut now = 1_000_000_000;
            host.build_scene(vp, 1.0, Some(false), now);
            let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
            let find = |host: &WorkspaceHost, wanted: &dyn Fn(&PanelPart) -> bool| host.latest_layout().hits.iter()
                .find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |_, part| wanted(part)).unwrap_or(false).then_some(*r)).map(center);
            let cap = find(&host, &|part| matches!(part, PanelPart::ToolbarTile { control: c, .. } if *c == control)).expect("slider cap");
            let mut path = |host: &mut WorkspaceHost, source, from: [f32; 2], by: [f32; 2]| {
                let mut actions = 0;
                for (phase, part) in [(PointerPhase::Down, 0.0), (PointerPhase::Move, 0.3), (PointerPhase::Move, 0.7), (PointerPhase::Move, 1.0), (PointerPhase::Up, 1.0)] {
                    now += 16_000_000;
                    let pos = [from[0] + by[0] * part, from[1] + by[1] * part];
                    actions += host.dispatch_pointer(PointerEvent::from_source(source, phase, pos, vp, now)).into_ui_actions().count();
                    host.build_scene(vp, 1.0, Some(false), now);
                }
                assert!(!host.has_pointer_capture());
                now += 1_000_000_000;
                host.build_scene(vp, 1.0, Some(false), now);
                now += 16_000_000;
                (host.build_scene(vp, 1.0, Some(false), now).panels.requested_toolbar_stamp, actions)
            };
            for from_bookmark in [false, true] {
                assert_eq!(path(&mut host, finger, cap, [0.0; 2]), (true, 0), "{control:?}: a tap on the cap opens the card");
                let from = find(&host, &|part| if from_bookmark { matches!(part, PanelPart::Action { key, .. } if (0..64).any(|tile| *key == preview_bookmark_key(tile))) }
                    else { matches!(part, PanelPart::Local { key: BRUSH_PREVIEW_KEY }) }).expect("card part");
                for by in [[60.0, 0.0], [0.0, 60.0], [0.0, -60.0]] {
                    assert_eq!(path(&mut host, finger, from, by), (true, 0), "{control:?} from bookmark {from_bookmark}: moving {by:?} keeps the card");
                }
                assert_eq!(path(&mut host, pen, from, [-60.0, 0.0]), (true, 0), "{control:?} from bookmark {from_bookmark}: a pen does not swipe");
                assert_eq!(path(&mut host, finger, from, [-60.0, 0.0]), (false, 0), "{control:?} from bookmark {from_bookmark}: the card closes");
            }
        }
    }

    #[test]
    fn sketch_brush_slider_preview_bookmark_toggles_through_delta_snapshots_as_a_bare_glyph() {
        use ctk_scene::DrawCmd;
        let vp = [1440.0, 900.0];
        let cases = [
            (Platform::Gtk, ctk::PointerSource::Mouse { button: MouseButton::Primary }),
            (Platform::Ios, ctk::PointerSource::Touch { id: 11 }),
            (Platform::Ios, ctk::PointerSource::Pen { tool_id: 7 }),
        ];
        for (platform, source) in cases {
            let mut session = crate::tests::test_session_with_preset(platform, [1440, 900], layer_ui::WorkspacePreset::Painter);
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let mut snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
            let mut host = WorkspaceHost::with_platform(platform);
            host.set_reduced_motion(true);
            host.update_snapshot(Arc::new(snap.clone()), 1);
            let mut seq = 1u64;
            let mut now = 10u64;
            let publish = |host: &mut WorkspaceHost, session: &mut UiSession<crate::tests::DummyRenderer>, snap: &mut UiSnapshot, out: crate::UiEventOutcome, now: &mut u64, seq: &mut u64| -> Vec<UiAction> {
                let actions: Vec<_> = out.into_ui_actions().collect();
                for action in &actions {
                    let change = session.dispatch(action.clone()).unwrap();
                    *seq += 1;
                    *snap = snap.publish_session(session, change, *seq);
                    *now += 1;
                    host.update_snapshot(Arc::new(snap.clone()), *now);
                }
                actions
            };
            let build = |host: &mut WorkspaceHost, now: &mut u64, seq: &mut u64| {
                *now += 1;
                *seq += 1;
                let built = host.build_scene(vp, 1.0, Some(false), *now);
                host.record_submitted_scene(*seq);
                host.ack_scene_presented(*seq);
                built
            };

            build(&mut host, &mut now, &mut seq);
            for (open_cap, control, binding) in [
                (true, ToolbarControl::BrushSizeSlider, ToolbarNumericBinding::BrushSize),
                (false, ToolbarControl::BrushStrengthSlider, ToolbarNumericBinding::BrushStrength),
            ] {
                let opener = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |_, part| {
                    match (open_cap, part) {
                        (true, PanelPart::ToolbarTile { control: c, .. }) if *c == control => Some(*r),
                        (false, PanelPart::Slider { id: SliderId::ToolbarSize(_), .. }) if binding == ToolbarNumericBinding::BrushSize => Some(*r),
                        (false, PanelPart::Slider { id: SliderId::ToolbarStrength(_), .. }) if binding == ToolbarNumericBinding::BrushStrength => Some(*r),
                        _ => None,
                    }
                }).flatten()).expect("sketch brush slider opener");
                let open_pos = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
                for phase in [PointerPhase::Down, PointerPhase::Up].into_iter().cycle().take(if open_cap { 2 } else { 4 }) {
                    now += if phase == PointerPhase::Down { 1_000_000_000 } else { 10_000_000 };
                    let out = host.dispatch_pointer(PointerEvent::from_source(source, phase, open_pos, vp, now));
                    publish(&mut host, &mut session, &mut snap, out, &mut now, &mut seq);
                    build(&mut host, &mut now, &mut seq);
                }

                let bm_action = snap.controls.wrap_action(layer_ui::ControlSurface::Toolbar, UiAction::ToggleSliderBookmark { control }).unwrap();
                let bm_rect = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |_, part| {
                    matches!(part, PanelPart::Action { action, .. } if *action == bm_action).then_some(*r)
                }).flatten()).expect("bookmark button hit rect");
                let bm_center = [bm_rect.x + bm_rect.width * 0.5, bm_rect.y + bm_rect.height * 0.5];
                let preview_id = host.latest_layout().surfaces.iter().find(|e| e.id.owner == ctk_scene::SurfaceOwner::Popover).expect("preview surface").id;
                let mut scroll_offsets = Vec::new();
                host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
                let bm_press = host.latest_layout().hits.resolve_press(bm_center, &scroll_offsets, Some(source));
                assert_eq!(bm_press.surface(), Some(preview_id), "{platform:?}/{source:?}/{control:?} bookmark press wins on preview surface");
                assert!(bm_press.hit().is_some_and(|(routed, _)| host.latest_layout().parts.with_panel(routed.target, |_, part| matches!(part, PanelPart::Action { action, .. } if *action == bm_action)).unwrap_or(false)), "{platform:?}/{source:?}/{control:?} bookmark wins hit test");
                let shaded = |scene: &ctk_scene::SceneTransaction| scene.display_list.commands.iter().any(|cmd| {
                    matches!(cmd, DrawCmd::QuadSdf { rect, fill, .. } if !rect.intersect(bm_rect).is_empty() && fill[3] > 0.0)
                });

                now += 10_000_000;
                host.pointer_hover_with(Some(bm_center), Some(ctk::PointerSource::Mouse { button: MouseButton::Primary }), Default::default(), now);
                let hovered = build(&mut host, &mut now, &mut seq).scene;
                assert!(!shaded(&hovered), "{platform:?}/{source:?}/{control:?} unbookmarked hover");

                let mut fired = Vec::new();
                now += 10_000_000;
                let down_out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, bm_center, vp, now));
                fired.extend(publish(&mut host, &mut session, &mut snap, down_out, &mut now, &mut seq));
                let pressed = build(&mut host, &mut now, &mut seq).scene;
                assert!(!shaded(&pressed), "{platform:?}/{source:?}/{control:?} unbookmarked press");
                now += 10_000_000;
                let up_out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, bm_center, vp, now));
                fired.extend(publish(&mut host, &mut session, &mut snap, up_out, &mut now, &mut seq));
                let bookmarked = build(&mut host, &mut now, &mut seq).scene;
                assert!(fired.contains(&bm_action), "{platform:?}/{source:?}/{control:?} toggle emitted");
                assert_eq!(bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, binding).len(), 1, "{platform:?}/{source:?}/{control:?} published bookmark");
                assert!(bookmarked.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-minus-symbolic")), "{platform:?}/{source:?}/{control:?} flips to minus");
                assert!(!shaded(&bookmarked), "{platform:?}/{source:?}/{control:?} bookmarked rest");

                fired.clear();
                now += 10_000_000;
                let down_out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, bm_center, vp, now));
                fired.extend(publish(&mut host, &mut session, &mut snap, down_out, &mut now, &mut seq));
                let bm_pressed = build(&mut host, &mut now, &mut seq).scene;
                assert!(!shaded(&bm_pressed), "{platform:?}/{source:?}/{control:?} bookmarked press");
                now += 10_000_000;
                let up_out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, bm_center, vp, now));
                fired.extend(publish(&mut host, &mut session, &mut snap, up_out, &mut now, &mut seq));
                let unbookmarked = build(&mut host, &mut now, &mut seq).scene;
                assert!(fired.contains(&bm_action), "{platform:?}/{source:?}/{control:?} unbookmark emitted");
                assert!(bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, binding).is_empty(), "{platform:?}/{source:?}/{control:?} removed from published snapshot");
                assert!(unbookmarked.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic")), "{platform:?}/{source:?}/{control:?} flips back to plus");

                let bm_outer_corner = [bm_rect.max_x() - 1.0, bm_rect.y + 1.0];
                assert!(host.latest_layout().hits.hit_test(bm_outer_corner).is_none_or(|(_, hit, _)| {
                    !matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Action { action, .. })) if action == bm_action)
                }), "{control:?} bookmark squircle outer corner must not hit the bookmark button");
                let card_rect = host.latest_layout().hits.iter().find_map(|(r, h)| {
                    matches!(host.latest_layout().parts.panel(*h), Some((_, PanelPart::Local { key: BRUSH_PREVIEW_KEY }))).then_some(*r)
                }).expect("preview card hit rect");
                let card_outer_corner = [card_rect.max_x() - 1.0, card_rect.y + 1.0];
                assert!(host.latest_layout().hits.hit_test(card_outer_corner).is_none_or(|(_, hit, _)| {
                    !matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Action { action, .. })) if action == bm_action)
                        && !matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Local { key: BRUSH_PREVIEW_KEY })))
                }), "{control:?} card superellipse outer corner must not hit the bookmark button or card");
                host.dismiss_transient(None);
                build(&mut host, &mut now, &mut seq);
            }
        }
    }

    #[test]
    fn all_icon_buttons_highlight_rect_matches_hit_rect() {
        use ctk_scene::{DrawCmd, Radii, ShapeKind};
        let vp = [1440.0, 900.0];
        let mut audited = 0usize;
        let mut saw_slider_bookmark = false;
        let approx = |a: Rect, b: Rect| {
            (a.x - b.x).abs() <= 0.5 && (a.y - b.y).abs() <= 0.5 && (a.width - b.width).abs() <= 0.5 && (a.height - b.height).abs() <= 0.5
        };

        for preset in [layer_ui::WorkspacePreset::Painter, layer_ui::WorkspacePreset::Illustrator, layer_ui::WorkspacePreset::Photographer] {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], preset);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_reduced_motion(true);
            let all = UiChange { regions: regions::ALL, ..Default::default() };
            let mut snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
            let mut now = 1_000_000_000u64;
            let mut seq = 1u64;
            host.update_snapshot(Arc::new(snap.clone()), now);
            let build = |host: &mut WorkspaceHost, now: &mut u64, seq: &mut u64| {
                *now += 1;
                *seq += 1;
                let built = host.build_scene(vp, 1.0, Some(false), *now);
                host.record_submitted_scene(*seq);
                host.ack_scene_presented(*seq);
                built
            };
            let mut rest = build(&mut host, &mut now, &mut seq).scene;

            if preset == layer_ui::WorkspacePreset::Painter {
                let cap = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_panel(*h, |_, part| {
                    matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::BrushSizeSlider, .. }).then_some(*r)
                }).flatten()).expect("sketch brush size slider cap");
                let p = [cap.x + cap.width * 0.5, cap.y + cap.height * 0.5];
                for phase in [PointerPhase::Down, PointerPhase::Up] {
                    now += 10_000_000;
                    let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, p, vp, now));
                    for action in out.into_ui_actions() {
                        let change = session.dispatch(action).unwrap();
                        seq += 1;
                        snap = snap.publish_session(&mut session, change, seq);
                        host.update_snapshot(Arc::new(snap.clone()), now);
                    }
                    rest = build(&mut host, &mut now, &mut seq).scene;
                }
            }

            let layout = host.latest_layout().clone();
            let icon_centers: Vec<([f32; 2], String)> = rest.display_list.commands.iter().filter_map(|cmd| {
                let DrawCmd::Icon { rect, icon, transform, clip, .. } = cmd else { return None };
                let world = rest.transforms.transform_rect(*transform, *rect);
                if world.is_empty() { return None; }
                let center = [world.x + world.width * 0.5, world.y + world.height * 0.5];
                if let Some(cid) = *clip
                    && let Some((clip_rect, _)) = rest.clips.resolved(cid, &rest.transforms)
                    && !clip_rect.contains(center)
                {
                    return None;
                }
                Some((center, icon.as_str().to_owned()))
            }).collect();

            let mut seen = Vec::new();
            for (center, icon_name) in icon_centers {
                let Some((_, target, hit_rect)) = layout.hits.hit_test_scrolled(center, &[]) else { continue };
                if seen.iter().any(|r| approx(*r, hit_rect)) { continue; }
                let size_bm = snap.controls.wrap_action(layer_ui::ControlSurface::Toolbar, UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider });
                let is_bookmark = matches!(layout.parts.panel(*target), Some((_, PanelPart::Action { ref action, .. })) if Some(action) == size_bm.as_ref());
                let is_icon_button = layout.parts.with_panel(*target, |_, part| {
                    matches!(part, PanelPart::Action { .. } | PanelPart::CircleAction { .. } | PanelPart::SplitAction { .. } | PanelPart::LocalButton { .. }
                        | PanelPart::ToolbarTile { .. } | PanelPart::LayerFooterMore { .. })
                }) == Some(true)
                    || matches!(layout.parts.header(*target), Some(crate::header::HeaderPart::Item { .. }))
                    || matches!(layout.parts.workspace(*target), Some(crate::workspace::WorkspacePart::CollapsedColumnIcon { .. }));
                if !is_icon_button { continue; }
                seen.push(hit_rect);

                let hit_region = rest.hit_regions.hit_test(center).expect("scene hit region for icon button");
                let rest_quads: Vec<(Rect, [f32; 4], ShapeKind, Radii)> = rest.display_list.commands.iter().filter_map(|cmd| {
                    let DrawCmd::QuadSdf { rect, fill, shape, radii, transform, .. } = *cmd else { return None };
                    let world = rest.transforms.transform_rect(transform, rect);
                    (fill[3] > 0.0 && world.contains(center)).then_some((world, fill, shape, radii))
                }).collect();

                now += 10_000_000;
                host.pointer_hover_with(Some(center), Some(ctk::PointerSource::Mouse { button: MouseButton::Primary }), Default::default(), now);
                let hovered = build(&mut host, &mut now, &mut seq).scene;
                let hover_quads: Vec<(Rect, [f32; 4], ShapeKind, Radii)> = hovered.display_list.commands.iter().filter_map(|cmd| {
                    let DrawCmd::QuadSdf { rect, fill, shape, radii, transform, .. } = *cmd else { return None };
                    let world = hovered.transforms.transform_rect(transform, rect);
                    (fill[3] > 0.0 && world.contains(center)).then_some((world, fill, shape, radii))
                }).collect();

                let changed: Vec<_> = hover_quads.iter().copied()
                    .filter(|q| !rest_quads.iter().any(|r| approx(r.0, q.0) && r.1 == q.1))
                    .collect();
                let highlight = changed.iter().copied().min_by(|a, b| (a.0.width * a.0.height).total_cmp(&(b.0.width * b.0.height)))
                    .or_else(|| hover_quads.iter().copied().find(|q| approx(q.0, hit_rect)));
                if is_bookmark {
                    assert!(highlight.is_none(), "{preset:?}: the preview bookmark draws only its glyph: {highlight:?}");
                    saw_slider_bookmark = true;
                    continue;
                }
                let Some((hl_rect, _, hl_shape, hl_radii)) = highlight else { continue };

                assert!(approx(hl_rect, hit_rect),
                    "{preset:?} icon {icon_name}: highlight rect {hl_rect:?} != hit rect {hit_rect:?}");
                if hit_region.shape == ShapeKind::Circle {
                    assert_eq!(hl_shape, ShapeKind::Circle, "{preset:?} icon {icon_name}: circle hit shape mismatch");
                } else {
                    assert_eq!(hl_shape, ShapeKind::Squircle, "{preset:?} icon {icon_name}: expected squircle highlight");
                    if hit_region.radii != Radii::ZERO {
                        assert_eq!(
                            hl_radii.clamped(hit_rect.width, hit_rect.height),
                            hit_region.radii.clamped(hit_rect.width, hit_rect.height),
                            "{preset:?} icon {icon_name}: shaped hit radii mismatch",
                        );
                    }
                }
                audited += 1;
            }
            now += 10_000_000;
            host.pointer_hover_with(None, None, Default::default(), now);
        }
        assert!(saw_slider_bookmark, "audit must cover the brush slider preview bookmark icon button");
        assert!(audited >= 30, "expected to audit >= 30 mounted icon buttons, audited {audited}");
    }

    #[test]
    fn edit_last_stroke_tool_panel_and_toolbar_sliders_emit_contact_phases() {
        let vp = [1440.0, 900.0];
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = Arc::new(UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0));
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        host.update_snapshot(Arc::clone(&snap), 0);
        host.build_scene(vp, 1.0, Some(true), 0);

        let brush_slider_rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((_, PanelPart::Slider { id: SliderId::ToolbarSize(_), .. }))
            )
            .then_some(*rect)
        }).expect("painter preset mounts brush size slider");

        let size_ref = snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cx = brush_slider_rect.x + brush_slider_rect.width * 0.5;
        let y0 = brush_slider_rect.y + brush_slider_rect.height * 0.6;
        let y1 = brush_slider_rect.y + brush_slider_rect.height * 0.3;
        let mut toolbar_events = Vec::new();
        let mut toolbar_actions = Vec::new();
        for (phase, y, t) in [(PointerPhase::Down, y0, 10), (PointerPhase::Move, y1, 20), (PointerPhase::Up, y1, 30)] {
            for a in host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [cx, y], vp, t)).into_ui_actions() {
                if let UiAction::Control { input } = &a {
                    match input {
                        layer_ui::ControlInput::Down { source, id, .. } if *source == size_ref => {
                            toolbar_events.push((ContactPhase::Down, *id));
                        }
                        layer_ui::ControlInput::Move { id, .. } => {
                            toolbar_events.push((ContactPhase::Move, *id));
                        }
                        layer_ui::ControlInput::Up { id, .. } => {
                            toolbar_events.push((ContactPhase::Up, *id));
                        }
                        _ => {}
                    }
                }
                toolbar_actions.push(a);
            }
        }
        assert!(toolbar_events.iter().any(|(p, _)| *p == ContactPhase::Down), "{toolbar_events:?}");
        assert!(toolbar_events.iter().any(|(p, _)| *p == ContactPhase::Move), "{toolbar_events:?}");
        assert!(toolbar_events.iter().any(|(p, _)| *p == ContactPhase::Up), "{toolbar_events:?}");
        let cid = toolbar_events[0].1;
        assert!(toolbar_events.iter().all(|(_, g)| *g == cid));
        for a in toolbar_actions {
            session.dispatch(a).unwrap();
        }
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }).unwrap();
        let all2 = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap2 = UiSnapshot::from_state(session.state(), all2, 1).publish_session(&mut session, all2, 1);
        host.update_snapshot(Arc::new(snap2), 35);
        host.build_scene(vp, 1.0, Some(true), 35);
        let origin_size = session.state().brush.diameter;
        let checkpoint_before = session.engine().checkpoint();
        let mut cancel_actions = Vec::new();
        for (phase, y, t) in [(PointerPhase::Down, y0, 40), (PointerPhase::Move, y1, 50), (PointerPhase::Cancel, y1, 60)] {
            cancel_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [cx, y], vp, t)).into_ui_actions());
        }
        for a in cancel_actions {
            session.dispatch(a).unwrap();
        }
        assert_eq!(session.state().brush.diameter, origin_size);
        assert!(!session.engine().live_edit_settle_pending());
        assert_eq!(session.engine().checkpoint(), checkpoint_before);

        let mut illus = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Illustrator);
        illus.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        illus.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }).unwrap();
        let all = UiChange { revision: illus.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = UiSnapshot::from_state(illus.state(), all, 0).publish_session(&mut illus, all, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        host.update_snapshot(Arc::new(snap), 0);
        host.build_scene(vp, 1.0, Some(true), 0);

        let tool_slider_rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((Panel::ToolSettings, PanelPart::Slider { id: crate::SliderId::ToolSetting("size"), .. }))
            )
            .then_some(*rect)
        }).expect("illustrator preset mounts ToolSettings size slider");
        let sy = tool_slider_rect.y + tool_slider_rect.height * 0.5;
        let sx0 = tool_slider_rect.x + 8.0;
        let sx1 = tool_slider_rect.x + tool_slider_rect.width * 0.6;
        let mut panel_events = Vec::new();
        let mut panel_actions = Vec::new();
        for (phase, x, t) in [(PointerPhase::Down, sx0, 40), (PointerPhase::Move, sx1, 50), (PointerPhase::Up, sx1, 60)] {
            for a in host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [x, sy], vp, t)).into_ui_actions() {
                if let UiAction::Control { input } = &a {
                    match input {
                        layer_ui::ControlInput::Down { source, id, .. }
                            if source.surface == layer_ui::ControlSurface::ToolPanel as u32 =>
                        {
                            panel_events.push((ContactPhase::Down, *id));
                        }
                        layer_ui::ControlInput::Move { id, .. } => {
                            panel_events.push((ContactPhase::Move, *id));
                        }
                        layer_ui::ControlInput::Up { id, .. } => {
                            panel_events.push((ContactPhase::Up, *id));
                        }
                        _ => {}
                    }
                }
                panel_actions.push(a);
            }
        }
        assert!(panel_events.iter().any(|(p, _)| *p == ContactPhase::Down), "{panel_events:?}");
        assert!(panel_events.iter().any(|(p, _)| *p == ContactPhase::Move), "{panel_events:?}");
        assert!(panel_events.iter().any(|(p, _)| *p == ContactPhase::Up), "{panel_events:?}");
        let pgid = panel_events[0].1;
        assert!(panel_events.iter().all(|(_, g)| *g == pgid));
        let before_panel_size = illus.state().brush.diameter;
        for a in panel_actions {
            illus.dispatch(a).unwrap();
        }
        assert_ne!(illus.state().brush.diameter, before_panel_size);
        let origin_panel = illus.state().brush.diameter;
        let mut panel_cancel = Vec::new();
        for (phase, x, t) in [(PointerPhase::Down, sx0, 70), (PointerPhase::Move, sx1, 80), (PointerPhase::Cancel, sx1, 90)] {
            panel_cancel.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, [x, sy], vp, t)).into_ui_actions());
        }
        for a in panel_cancel {
            illus.dispatch(a).unwrap();
        }
        assert_eq!(illus.state().brush.diameter, origin_panel);
        assert!(!illus.engine().live_edit_settle_pending());
    }

    #[test]
    fn toolbar_tile_shrinks_on_press_returns_on_release_and_activates_tool() {
        let vp = [1440.0_f32, 900.0_f32];
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Illustrator);
        let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(Arc::new(snap), 0);
        let rest = host.build_scene(vp, 1.0, Some(true), 0);
        assert!(rest.motion.declared_scales().is_empty());

        let tile_rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((_, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Eraser }, .. }))
            )
            .then_some(*rect)
        }).expect("illustrator toolbar mounts Eraser tile");
        let pt = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];

        let down_t = 100_000_000u64;
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, vp, down_t));
        assert!(down.needs_rebuild);
        let pressed = host.build_scene(vp, 1.0, Some(true), down_t);
        assert_eq!(pressed.motion.declared_scales().len(), 1);
        let want = layer_ui_kit::CapyTheme::dark_default().press().scale_for(tile_rect);
        assert!((pressed.motion.declared_scales()[0].target - want).abs() < 1e-5);

        let up_t = down_t + 60_000_000;
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, vp, up_t));
        assert!(up.needs_rebuild);
        assert!(up.into_ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }
                if source.surface == layer_ui::ControlSurface::WorkspaceTiles as u32
        )));
        let returning = host.build_scene(vp, 1.0, Some(true), up_t);
        assert_eq!(returning.motion.declared_scales().len(), 1);
        assert_eq!(returning.motion.declared_scales()[0].target, 1.0);
    }

    #[test]
    fn shared_toolbar_buttons_work_across_themes_sizes_inputs_workspaces_and_narrow_phone() {
        use ctk::PointerSource;
        let mut rev = 0u64;
        let mut sync = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, vp: [f32; 2], dark: bool| {
            rev += 1;
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), all, rev).publish_session(session, all, rev);
            host.update_snapshot(Arc::new(snap), rev);
            host.build_scene(vp, 1.0, Some(dark), rev)
        };
        let find_tile = |host: &WorkspaceHost, control: ToolbarControl| {
            host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::ToolbarTile { control: c, .. })) if c == control)
                    .then_some(*rect)
            })
        };

        for dark in [false, true] {
            for (preset, vp) in [
                (layer_ui::WorkspacePreset::Illustrator, [1440.0, 900.0]),
                (layer_ui::WorkspacePreset::Illustrator, [720.0, 900.0]),
                (layer_ui::WorkspacePreset::Photographer, [1440.0, 900.0]),
                (layer_ui::WorkspacePreset::Painter, [1440.0, 900.0]),
            ] {
                let mut s = crate::tests::test_session_with_preset(Platform::Gtk, [vp[0] as u32, vp[1] as u32], preset);
                let mut host = WorkspaceHost::with_platform(Platform::Gtk);
                host.set_reduced_motion(true);
                sync(&mut s, &mut host, vp, dark);
                if preset != layer_ui::WorkspacePreset::Painter {
                    assert!(find_tile(&host, ToolbarControl::Command { command: CommandId::Eraser }).is_some(), "{preset:?} {vp:?} dark={dark}");
                } else {
                    assert!(host.latest_layout().hits.iter().any(|(_, hit)| matches!(
                        host.latest_layout().parts.panel(*hit),
                        Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))
                    )), "Sketch mounts left rail dark={dark}");
                }
            }
        }

        let vp = [1440.0, 900.0];
        let mut s = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Illustrator);
        s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        let mut ws = s.state().workspace.clone();
        let custom = ws.layout.add_toolbar(None, "Custom", &[
            ToolbarControl::Command { command: CommandId::SelectionVisible },
            ToolbarControl::Divider,
            ToolbarControl::Command { command: CommandId::Select },
        ]).unwrap();
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        for style in [
            layer_ui::TileStyle::Small,
            layer_ui::TileStyle::Medium,
            layer_ui::TileStyle::Large,
            layer_ui::TileStyle::MediumLabeled,
            layer_ui::TileStyle::Labeled,
        ] {
            s.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetTileStyle { panel: custom, style } }).unwrap();
            sync(&mut s, &mut host, vp, true);
            let r = find_tile(&host, ToolbarControl::Command { command: CommandId::SelectionVisible })
                .expect("custom toolbar mounts SelectionVisible tile");
            let [ew, eh] = style.size();
            assert!((r.width - ew).abs() < 1.0 && (r.height - eh).abs() < 1.0, "{style:?}: {r:?}");
        }

        let eraser = find_tile(&host, ToolbarControl::Command { command: CommandId::Eraser }).expect("Eraser tile");
        let pt = [eraser.x + eraser.width * 0.5, eraser.y + eraser.height * 0.5];
        for (source, t0) in [(PointerSource::Touch { id: 1 }, 100u64), (PointerSource::Pen { tool_id: 1 }, 200u64)] {
            let down = PointerEvent::from_source(source, PointerPhase::Down, pt, vp, t0);
            let up = PointerEvent::from_source(source, PointerPhase::Up, pt, vp, t0 + 20);
            host.dispatch_pointer(down);
            let out = host.dispatch_pointer(up);
            assert!(
                out.into_ui_actions().any(|a| matches!(
                    a,
                    UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }
                        if source.surface == layer_ui::ControlSurface::WorkspaceTiles as u32
                )),
                "{source:?} activates tile"
            );
        }
        host.set_accessibility_active(true);
        sync(&mut s, &mut host, vp, true);
        let eraser_node = host.latest_layout().hits.iter().find_map(|(_, hit)| {
            let (panel, PanelPart::ToolbarTile { tile_id, control: ToolbarControl::Command { command: CommandId::Eraser } }) =
                host.latest_layout().parts.panel(*hit)? else { return None };
            Some(toolbar_tile_node_id(panel, tile_id))
        }).expect("Eraser tile a11y node");
        host.set_focused_a11y_node_keyboard(Some(eraser_node));
        let key = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        assert!(
            host.key_event(&key, 300).into_ui_actions().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }
                    if source.surface == layer_ui::ControlSurface::WorkspaceTiles as u32
            )),
            "keyboard Enter activates tile"
        );

        let phone_vp = [390.0, 844.0];
        let mut ps = crate::tests::test_session_with_preset(Platform::Gtk, [390, 844], layer_ui::WorkspacePreset::Illustrator);
        let mut phost = WorkspaceHost::with_platform(Platform::Gtk);
        phost.set_reduced_motion(true);
        sync(&mut ps, &mut phost, phone_vp, true);
        assert!(phost.latest_layout().hits.iter().any(|(_, hit)| matches!(
            phost.latest_layout().parts.phone(*hit),
            Some(layer_ui_kit::components::header::phone::PhonePart::Tile(_))
        )), "phone mounts shared tool tiles");
    }

    #[test]
    fn photo_and_custom_tool_options_use_bar_sliders_faces_and_bar_click_rules() {
        let mut rev = 0u64;
        let mut sync = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, vp: [f32; 2], dark: bool| {
            rev += 1;
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), all, rev).publish_session(session, all, rev);
            host.update_snapshot(Arc::new(snap), rev);
            host.build_scene(vp, 1.0, Some(dark), rev)
        };
        let find_bar_slider = |host: &WorkspaceHost, panel: Panel, id: &str| {
            host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                let (p, PanelPart::Slider { id: crate::SliderId::ToolSetting(sid), surface: crate::panels::SliderSurface::Bar, .. }) =
                    host.latest_layout().parts.panel(*hit)? else { return None };
                (p == panel && sid == id).then_some(*rect)
            })
        };

        let vp = [1440.0, 900.0];
        let mut s = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Photographer);
        s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        for dark in [false, true] {
            sync(&mut s, &mut host, vp, dark);
            let smoothing_r = find_bar_slider(&host, Panel::Commands, "smoothing_strength").expect("Photo Commands mounts Style A Bar smoothing slider");
            assert!(smoothing_r.width >= 100.0 && (smoothing_r.height - 26.0).abs() < 1.0, "Style A height 26px dark={dark}: {smoothing_r:?}");
        }

        let smoothing_r = find_bar_slider(&host, Panel::Commands, "smoothing_strength").unwrap();
        let mid_y = smoothing_r.y + smoothing_r.height * 0.5;
        let x0 = smoothing_r.x + smoothing_r.width * 0.25;
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [x0, mid_y], vp, 100_000_000));
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [x0, mid_y], vp, 110_000_000));
        assert!(down.into_ui_actions().chain(up.into_ui_actions()).any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } }
            if source.surface == layer_ui::ControlSurface::Toolbar as u32
        )), "single click on Photo Tool Options bar slider emits Toolbar ControlInput");

        let d2 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [x0, mid_y], vp, 200_000_000));
        let u2 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [x0, mid_y], vp, 210_000_000));
        assert!(d2.into_ui_actions().chain(u2.into_ui_actions()).any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::DoubleTap { source, .. } | layer_ui::ControlInput::DoubleTapReset { source, .. } }
            if source.surface == layer_ui::ControlSurface::Toolbar as u32
        )), "double click on Photo Tool Options bar slider resets via Toolbar ControlInput");

        let readout_r = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            let (Panel::Commands, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("smoothing_strength"), bar_track: Some(_), .. }) =
                host.latest_layout().parts.panel(*hit)? else { return None };
            Some(*rect)
        }).expect("Photo Commands bar slider readout carries bar_track");
        let rx = readout_r.x + readout_r.width * 0.5;
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [rx, mid_y], vp, 900_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [rx, mid_y], vp, 910_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [rx, mid_y], vp, 950_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [rx, mid_y], vp, 960_000_000));
        assert!(host.text_input_active(), "double click on Tool Options bar readout opens text editor");
        host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, 970_000_000);
        assert!(!host.text_input_active(), "Escape closes Tool Options bar editor");

        sync(&mut s, &mut host, [760.0, 900.0], true);
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| matches!(
            host.latest_layout().parts.panel(*hit),
            Some((Panel::Commands, PanelPart::ToolbarTile { control: ToolbarControl::ToolOptions { .. }, .. }))
        )), "narrow Photo Commands keeps More overflow tile");

        s.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Star, paint: layer_ui::FigurePaint::Both } } }).unwrap();
        sync(&mut s, &mut host, vp, true);
        let inc_r = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            let (Panel::Commands, PanelPart::Action { action: UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }, .. }) =
                host.latest_layout().parts.panel(*hit)? else { return None };
            matches!(action.as_ref(), UiAction::StepToolSetting { steps, .. } if *steps > 0.0).then_some(*rect)
        }).expect("Star Tool Options mounts Count + stepper");
        let inc_pt = [inc_r.x + inc_r.width * 0.5, inc_r.y + inc_r.height * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, inc_pt, vp, 1_100_000_000));
        let stepped = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, inc_pt, vp, 1_110_000_000));
        assert!(stepped.into_ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, action } }
            if source.surface == layer_ui::ControlSurface::Toolbar as u32
                && matches!(action.as_ref(), UiAction::StepToolSetting { steps, .. } if *steps > 0.0)
        )), "Count stepper emits Toolbar ControlInput Step");

        s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        sync(&mut s, &mut host, vp, true);
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| matches!(
            host.latest_layout().parts.panel(*hit),
            Some((Panel::Commands, PanelPart::Action { action: UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }, .. }))
            if source.surface == layer_ui::ControlSurface::Toolbar as u32
        )), "Fill Tool Options mounts Toggle face for close-gaps");
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| matches!(
            host.latest_layout().parts.panel(*hit),
            Some((Panel::Commands, PanelPart::Menu { .. }))
        )), "Fill Tool Options mounts ChoiceIcon/ChoiceWord menus");

        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        sync(&mut s, &mut host, vp, true);
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| matches!(
            host.latest_layout().parts.panel(*hit),
            Some((Panel::Commands, PanelPart::Action { action: UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }, .. }))
            if source.surface == layer_ui::ControlSurface::Toolbar as u32
        )), "Tonal Select Tool Options mounts ToneStrip swatches");
    }

    #[test]
    fn tool_options_review_fixes_cancel_stale_brush_release_forward_gradient_held_key_and_scale_more() {
        let mut rev = 1u64;
        let mut sync = |s: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, vp: [f32; 2]| {
            rev += 1;
            let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(s.state(), all, rev).publish_session(s, all, rev);
            host.update_snapshot(Arc::new(snap), rev * 10_000_000);
            host.build_scene(vp, 1.0, Some(true), rev * 10_000_000)
        };
        let vp = [1440.0, 900.0];
        let mut s = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Photographer);
        s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        let all_pen = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        let pen_size_ref = UiSnapshot::from_state(s.state(), all_pen, 1).publish_session(&mut s, all_pen, 1)
            .controls.find_action(layer_ui::ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        sync(&mut s, &mut host, vp);

        let size_r = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((Panel::Commands, PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("size"), bar_track: Some(_), .. }))
            ).then_some(*rect)
        }).expect("Photo Commands mounts Style A Bar size readout");
        let pt = [size_r.x + size_r.width * 0.5, size_r.y + size_r.height * 0.5];

        let down_t = 100_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, vp, down_t));
        assert!(host.has_pointer_capture(), "holding bar readout captures pointer before brush switch");
        s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();
        let next_size = s.state().brush.diameter;
        let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        let next_snap = UiSnapshot::from_state(s.state(), all, 99).publish_session(&mut s, all, 99);
        host.update_snapshot(Arc::new(next_snap), down_t + 5_000_000);
        assert!(!host.has_pointer_capture(), "brush switch cancels held bar capture");
        let stale_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, vp, down_t + 10_000_000));
        assert!(stale_up.ui_actions().next().is_none(), "release after brush switch must not resize the next brush: {:?}", stale_up.ops);
        assert_eq!(s.state().brush.diameter, next_size);
        let stale_edit = layer_ui::ControlInput::activate(pen_size_ref, UiAction::SetToolSetting { id: "size".into(), value: 99.0 });
        let stale_ch = s.dispatch(stale_edit).unwrap();
        assert_eq!(stale_ch.regions, 0, "stale ControlInput for previous brush must be silently dropped");
        assert!(s.state().notice.is_none());
        assert_eq!(s.state().brush.diameter, next_size);

        s.dispatch(UiAction::Invoke { command: CommandId::Zoom }).unwrap();
        sync(&mut s, &mut host, vp);
        let (_, zoom_inv) = host.build_scene_with_inventory(vp, 1.0, Some(true), 200_000_000);
        assert!(zoom_inv.panels["Commands"].elements.iter().any(|e| e.kind == ElementKind::Segmented),
            "Zoom Click in Tool Options keeps joined Segmented control");

        s.dispatch(UiAction::Invoke { command: CommandId::Gradient }).unwrap();
        sync(&mut s, &mut host, vp);
        let grad_r = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Commands, PanelPart::GradientBar { .. }))).then_some(*rect)
        }).expect("Gradient Tool Options mounts gradient bar");
        let mid = [grad_r.x + grad_r.width * 0.5, grad_r.y + grad_r.height * 0.5];
        let add_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid, vp, 300_000_000));
        let add_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, mid, vp, 310_000_000));
        for a in add_down.into_ui_actions().chain(add_up.into_ui_actions()) {
            s.dispatch(a).unwrap();
        }
        sync(&mut s, &mut host, vp);
        let right = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RIGHT, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        let key_down = host.key_press(&right, ctk::KeyPhase::Down(ctk::KeyRepeat::from_rate(20, 250)), 400_000_000);
        assert!(key_down.consumed, "gradient interior stop handles Right arrow down");
        let repeat_at = host.next_timer_ns().expect("ToolbarPanel forwards held_key so host schedules key repeat");
        let rep = host.tick_timers(repeat_at);
        assert!(rep.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Move { .. } })), "held Right arrow repeats gradient edit");
        let key_up = host.end_key(ctk::KeyEnd::Released(ctk::text_edit::KEYSYM_RIGHT), repeat_at + 10_000_000);
        assert!(key_up.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Up { .. } })), "releasing Right arrow ends gradient key contact");

        s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        sync(&mut s, &mut host, [760.0, 900.0]);
        let more_r = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Commands, PanelPart::ToolbarTile { control: ToolbarControl::ToolOptions { .. }, .. }))).then_some(*rect)
        }).expect("narrow Photo Commands mounts More tile");
        let mpt = [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mpt, [760.0, 900.0], 600_000_000));
        let pressed = host.build_scene([760.0, 900.0], 1.0, Some(true), 600_000_000);
        assert_eq!(pressed.motion.declared_scales().len(), 1, "More tile scales via press_surface like other toolbar buttons");
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, mpt, [760.0, 900.0], 650_000_000));
    }

    #[test]
    fn mounted_brush_sliders_show_frosted_knobs_across_sketch_paint_and_phone() {
        use ctk_scene::{DrawCmd, GlassMode, ShapeKind};
        use layer_ui::{PreferenceAction, PreferenceId, PreferenceValue, Theme, Transparency, WorkspacePreset};

        for (label, preset, vp) in [
            ("sketch", WorkspacePreset::Painter, [1440u32, 900]),
            ("paint", WorkspacePreset::Illustrator, [1440u32, 900]),
            ("tablet", WorkspacePreset::Painter, [1024u32, 768]),
            ("phone", WorkspacePreset::Painter, [390u32, 844]),
        ] {
            let vpf = [vp[0] as f32, vp[1] as f32];
            for dark in [false, true] {
                for (choice, transparency, expect_frost) in [(2, Transparency::Medium, true), (0, Transparency::Off, false)] {
                    let mut s = crate::tests::test_session_with_preset(Platform::Gtk, vp, preset);
                    s.dispatch(UiAction::SetTheme { theme: Some(if dark { Theme::Dark } else { Theme::Light }) }).unwrap();
                    s.dispatch(UiAction::Preferences {
                        action: PreferenceAction::Edit { id: PreferenceId::Transparency, value: PreferenceValue::Choice(choice) },
                    }).unwrap();
                    assert_eq!(s.state().settings.transparency, transparency);
                    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
                    host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut s)), 1);
                    let scene = host.build_scene(vpf, 1.0, Some(dark), 1).scene;
                    let thumb_txs: Vec<_> = host.latest_layout().hits.iter().filter_map(|(_, hit)| {
                        match host.latest_layout().parts.panel(*hit) {
                            Some((_, PanelPart::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_), tx, .. })) => Some(tx),
                            _ => None,
                        }
                    }).collect();
                    let glass_thumbs = scene.display_list.commands.iter().filter(|cmd| match cmd {
                        DrawCmd::GlassPanel { mode: GlassMode::CanvasBlur, contrast: None, transform, rect, shape: ShapeKind::Superellipse, .. } => {
                            if thumb_txs.is_empty() {
                                rect.width.min(rect.height) <= 16.0 && rect.width.max(rect.height) <= 32.0
                            } else {
                                thumb_txs.contains(transform)
                            }
                        }
                        _ => false,
                    }).count();
                    let superellipse_shadows = scene.display_list.commands.iter().filter(|cmd| match cmd {
                        DrawCmd::ShadowSdf { shape: ShapeKind::Superellipse, transform, .. } => {
                            thumb_txs.contains(transform)
                        }
                        _ => false,
                    }).count();
                    if label == "phone" {
                        let glass_rails: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                            DrawCmd::GlassRail { tapered, transform, thumb_transform, .. } => {
                                Some((*tapered, *transform, *thumb_transform))
                            }
                            _ => None,
                        }).collect();
                        assert_eq!(
                            glass_thumbs, 0,
                            "phone dark={dark} {transparency:?} must not draw frosted GlassPanel thumbs on rails"
                        );
                        if expect_frost {
                            assert_eq!(
                                glass_rails.len(),
                                2,
                                "phone dark={dark} must emit two GlassRail commands, found {glass_rails:?}"
                            );
                            assert!(
                                glass_rails[0].0 && !glass_rails[1].0,
                                "phone dark={dark} must emit tapered Size rail then uniform Strength rail"
                            );
                            for &(_, root_tx, thumb_tx) in &glass_rails {
                                assert_ne!(thumb_tx, ctk_scene::TransformId::ROOT);
                                let thumb_node = scene.transforms.get(thumb_tx).expect("live phone thumb transform");
                                assert_eq!(thumb_node.parent, Some(root_tx));
                            }
                        } else {
                            assert_eq!(
                                glass_rails.len(),
                                0,
                                "phone dark={dark} Transparency::Off must emit 0 GlassRail commands"
                            );
                            let solid_tracks = scene.display_list.commands.iter()
                                .filter(|cmd| matches!(cmd, DrawCmd::Polyline { .. }))
                                .count();
                            assert!(
                                solid_tracks >= 4,
                                "phone dark={dark} Transparency::Off must draw solid fallback tracks, found {solid_tracks}"
                            );
                            let solid_thumbs = scene.display_list.commands.iter().filter(|cmd| match cmd {
                                DrawCmd::QuadSdf { rect, shape: ShapeKind::Superellipse, fill, transform, .. } => {
                                    *transform != ctk_scene::TransformId::ROOT
                                        && fill[3] > 0.0
                                        && rect.width.min(rect.height) <= 16.0
                                        && rect.width.max(rect.height) <= 32.0
                                }
                                _ => false,
                            }).count();
                            assert!(
                                solid_thumbs >= 2,
                                "phone dark={dark} Transparency::Off must draw superellipse solid fallback thumbs, found {solid_thumbs}"
                            );
                        }
                    } else if expect_frost {
                        assert!(glass_thumbs >= 2, "{label} dark={dark} must frost both brush size & strength superellipse knobs, found {glass_thumbs}");
                        assert!(superellipse_shadows >= 2, "{label} dark={dark} Medium must emit soft superellipse shadows for brush knobs, found {superellipse_shadows}");
                    } else {
                        assert_eq!(glass_thumbs, 0, "{label} dark={dark} Transparency::Off must keep knobs opaque");
                        assert!(superellipse_shadows >= 2, "{label} dark={dark} Off must emit soft superellipse shadows for brush knobs, found {superellipse_shadows}");
                        let opaque_thumbs = scene.display_list.commands.iter().filter(|cmd| match cmd {
                            DrawCmd::QuadSdf { shape: ShapeKind::Superellipse, fill, border_color, transform, .. } => {
                                thumb_txs.contains(transform)
                                    && fill[3] > 0.0
                                    && border_color[3] < 0.3
                            }
                            _ => false,
                        }).count();
                        assert!(opaque_thumbs >= 2, "{label} dark={dark} Off must draw soft-edged superellipse thumbs, found {opaque_thumbs}");
                    }
                }
            }
        }
    }

    #[test]
    fn phone_solid_thumb_matches_live_glass_superellipse_at_landscape_sample_point() {
        use ctk_scene::{DrawCmd, Radii, ShapeKind};
        use layer_ui::{BRUSH_THUMB_SHAPE, PreferenceAction, PreferenceId, PreferenceValue, Theme, WorkspacePreset};

        let vpf = [844.0f32, 390.0];
        let scale = 2.0f32;
        let sample_px = [1505.0f32, 427.0];
        let sample_dp = [sample_px[0] / scale, sample_px[1] / scale];

        let build = |choice: u32| {
            let mut s = crate::tests::test_session_with_preset(Platform::Gtk, [1688, 780], WorkspacePreset::Painter);
            let mut ws = s.state().workspace.clone();
            ws.layout.phone_grid = Some(WorkspacePreset::Painter.phone_grid_from(1));
            let _ = s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
            s.dispatch(UiAction::SetBrushSize { value: 43.6 }).unwrap();
            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
            s.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit { id: PreferenceId::Transparency, value: PreferenceValue::Choice(choice) },
            }).unwrap();
            let snap = crate::tests::apply_host_measurements(&mut s, vpf, scale, 1);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_reduced_motion(true);
            host.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default()));
            host.update_snapshot(snap, 0);
            for step in 1..=6u64 {
                let built = host.build_scene(vpf, scale, Some(false), step * 1_000_000);
                if built.actions.is_empty() {
                    return built.scene;
                }
                for action in built.actions {
                    s.dispatch(action).unwrap();
                }
                host.update_snapshot(Arc::new(crate::tests::snapshot_of(&mut s)), step * 1_000_000);
            }
            host.build_scene(vpf, scale, Some(false), 7_000_000).scene
        };

        let glass_scene = build(2);
        let (glass_cx, glass_thumb_y, glass_sc) = glass_scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::GlassRail { center_x, travel_y, scale: rail_sc, tapered: true, transform, thumb_transform, .. } => {
                let off = glass_scene.transforms.world_offset(transform);
                let thumb_off = glass_scene.transforms.world_offset(thumb_transform);
                Some((center_x + off[0], travel_y[1] + thumb_off[1], rail_sc))
            }
            _ => None,
        }).expect("live phone Size glass rail");
        let [hx, hy] = BRUSH_THUMB_SHAPE.half_extents().map(|v| v * glass_sc);
        let glass_e4 = ((sample_dp[0] - glass_cx).abs() / hx).powf(BRUSH_THUMB_SHAPE.exponent)
            + ((sample_dp[1] - glass_thumb_y).abs() / hy).powf(BRUSH_THUMB_SHAPE.exponent);
        let glass_inside = glass_e4 <= 1.0;

        let off_scene = build(0);
        let (solid_world, solid_shape, solid_radii) = off_scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, shape: shape @ ShapeKind::Superellipse, fill, transform, .. }
                if transform != ctk_scene::TransformId::ROOT
                    && fill[3] > 0.0
                    && rect.width.min(rect.height) <= 16.0
                    && rect.width.max(rect.height) <= 32.0 =>
            {
                let world = off_scene.transforms.transform_rect(transform, rect);
                ((world.x + world.width * 0.5 - glass_cx).abs() < 1.0
                    && (world.y + world.height * 0.5 - glass_thumb_y).abs() < 1.0)
                    .then_some((world, shape, radii))
            }
            _ => None,
        }).expect("phone Transparency::Off Size superellipse thumb");

        let curve = off_scene.hit_regions.corner_curve();
        let solid_inside = ctk_scene::rect_contains_shape(solid_world, solid_shape, solid_radii, sample_dp, curve);
        assert_eq!(solid_inside, glass_inside, "solid phone thumb matches live glass superellipse at {sample_px:?} px");
        assert!(!solid_inside, "sample {sample_px:?} px lies outside the superellipse (e^n={glass_e4:.3})");
        assert!(
            ctk_scene::rect_contains_shape(solid_world, ShapeKind::Squircle, Radii::uniform(layer_ui_kit::CAPY_METRICS.brush_thumb_radius * glass_sc), sample_dp, curve),
            "corner-only squircle would falsely include {sample_px:?} px (solid_world={solid_world:?}, sample_dp={sample_dp:?}, e4={glass_e4:.3})",
        );
    }

    #[test]
    fn desktop_toolbar_brush_slider_moves_lockstep_200px_away_from_strip() {
        let vp = [1440.0, 900.0];
        let run_drag = |offset_x: f32| -> f32 {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
            session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_reduced_motion(true);
            host.update_snapshot(Arc::new(snap), 0);
            host.build_scene(vp, 1.0, Some(true), 0);

            let rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                matches!(
                    host.latest_layout().parts.panel(*hit),
                    Some((_, PanelPart::Slider { id: SliderId::ToolbarSize(_), .. }))
                )
                .then_some(*rect)
            }).expect("painter preset mounts brush size slider");

            let cx = rect.x + rect.width * 0.5;
            let y0 = rect.y + rect.height * 0.6;
            let y1 = rect.y + rect.height * 0.3;
            let mut actions = Vec::new();
            for (phase, pos, t) in [
                (PointerPhase::Down, [cx, y0], 10),
                (PointerPhase::Move, [cx + offset_x, y1], 20),
                (PointerPhase::Up, [cx + offset_x, y1], 30),
            ] {
                actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, t)).into_ui_actions());
            }
            for a in actions {
                session.dispatch(a).unwrap();
            }
            session.state().brush.diameter
        };

        let on_strip = run_drag(0.0);
        let away_200 = run_drag(200.0);
        assert!((on_strip - away_200).abs() < 1e-3, "on_strip={on_strip} away_200={away_200}");
    }

    #[test]
    fn desktop_brush_preview_uses_superellipse_outline_and_keeps_other_glass_squircle() {
        use ctk_scene::{DrawCmd, ShapeKind};
        let vp = [1440.0, 900.0];
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], layer_ui::WorkspacePreset::Painter);
        let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        host.update_snapshot(Arc::new(snap), 0);
        host.build_scene(vp, 1.0, Some(false), 0);

        let slider_rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((_, PanelPart::Slider { id: SliderId::ToolbarSize(_), .. }))
            )
            .then_some(*rect)
        }).expect("painter preset mounts brush size slider");
        let press_pos = [slider_rect.x + slider_rect.width * 0.5, slider_rect.y + slider_rect.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, press_pos, vp, 10));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [press_pos[0], press_pos[1] - 10.0], vp, 15));
        let built = host.build_scene(vp, 1.0, Some(false), 20);

        let transient = built.scene.hit_regions.popover().expect("brush preview publishes popup");
        let card_region = built.scene.hit_regions.0.iter()
            .find(|r| r.surface == Some(transient.id) && r.shape == ShapeKind::Superellipse)
            .expect("preview shaped hit region must use ShapeKind::Superellipse");
        let card = card_region.rect;
        assert!(card.width >= 180.0 && card.height >= 180.0, "preview card={card:?}");
        assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, .. } if rect == card
        )));
        let fade_clip = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::FillQuad(fill) if fill.rect.x == card.x && fill.rect.y == card.y => fill.clip,
            _ => None,
        }).expect("preview header fade clip");
        assert_eq!(
            built.scene.clips.resolved_shaped(fade_clip, &built.scene.transforms).map(|(_, _, s)| s),
            Some(ShapeKind::Superellipse),
        );
        let hit_region = built.scene.hit_regions.0.iter().find(|r| r.rect == card && r.shape == ShapeKind::Superellipse);
        assert!(hit_region.is_some(), "preview shaped hit region must use ShapeKind::Superellipse");
        assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassPanel { rect, shape: ShapeKind::Squircle, .. } if rect != card
        )), "non-preview chrome glass panels must stay ShapeKind::Squircle");
    }

    #[test]
    fn steer36_docked_brush_sliders_grab_zone_finger_relative_vs_snap_and_exact_pointer_at_two_densities() {
        use ctk::{DisplayDensity, PointerSource, WindowChromeState};
        use layer_ui::{ControlInput, PreferenceAction, PreferenceId, PreferenceValue, WorkspacePreset};

        let densities = [
            ("note10", DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
            ("desktop96", DisplayDensity::default()),
        ];

        let setup_vertical = |vp: [f32; 2], density: DisplayDensity, transparency_choice: u32, high_contrast: bool| {
            let mut session = Box::new(crate::tests::test_session_with_preset(Platform::Gtk, [vp[0] as u32, vp[1] as u32], WorkspacePreset::Painter));
            session.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit { id: PreferenceId::Transparency, value: PreferenceValue::Choice(transparency_choice) },
            }).unwrap();
            session.dispatch(UiAction::SystemContrastChanged { high_contrast }).unwrap();
            session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
            let snap_of = |s: &mut UiSession<crate::tests::DummyRenderer>| {
                let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
                Arc::new(UiSnapshot::from_state(s.state(), all, 0).publish_session(s, all, 0))
            };
            let mut host = Box::new(WorkspaceHost::with_platform(Platform::Gtk));
            host.set_reduced_motion(true);
            host.set_window_chrome(WindowChromeState::default().with_display_density(density));
            host.update_snapshot(snap_of(&mut session), 0);
            host.build_scene(vp, 1.0, Some(true), 0);
            let (rect, track_offset, numeric) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                match host.latest_layout().parts.panel(*hit) {
                    Some((_, PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical: true, numeric, .. })) => {
                        Some((*r, track_offset, numeric.clone()))
                    }
                    _ => None,
                }
            }).expect("mounted vertical brush size rail");
            let geom = BrushSliderGeometry::for_tile_hit(rect, track_offset.translate(rect.x, rect.y), true);
            let fill = resolve_slider_fill_and_text(&numeric, session.state().brush.diameter).0;
            let thumb = geom.thumb_rect_at(fill);
            let cx = rect.x + rect.width * 0.5;
            let knob_y = thumb.y + thumb.height * 0.5;
            (session, host, numeric, geom, cx, knob_y)
        };

        let knob_along = |numeric: &layer_ui::NumericControl, geom: BrushSliderGeometry, value: f32| {
            let fill = resolve_slider_fill_and_text(numeric, value).0;
            let r = geom.thumb_rect_at(fill);
            if geom.vertical { r.y + r.height * 0.5 } else { r.x + r.width * 0.5 }
        };

        let publish = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, vp: [f32; 2], now: u64| {
            let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = Arc::new(UiSnapshot::from_state(session.state(), all, 0).publish_session(session, all, 0));
            host.update_snapshot(snap, now);
            host.build_scene(vp, 1.0, Some(true), now)
        };

        for (d_name, density) in densities {
            let px_4mm = density.mm_to_logical_px(4.0);
            let px_12mm = density.mm_to_logical_px(12.0);
            let px_2mm = density.mm_to_logical_px(2.0);

            for (vp_name, vp, tr_choice, hc) in [
                ("tablet_glass", [1024.0f32, 768.0], 2u32, false),
                ("desktop_glass", [1440.0f32, 900.0], 2u32, false),
                ("tablet_opaque", [1024.0f32, 768.0], 0u32, false),
                ("tablet_hc", [1024.0f32, 768.0], 2u32, true),
            ] {
                let (mut session, mut host, numeric, geom, cx, knob_y) = setup_vertical(vp, density, tr_choice, hc);
                let start_val = session.state().brush.diameter;
                let press_pos = [cx, knob_y - px_4mm];
                let down = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, press_pos, vp, 10));
                for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
                let _ = publish(&mut session, &mut host, vp, 12);
                assert!(
                    (session.state().brush.diameter - start_val).abs() < 1e-3,
                    "{d_name}/{vp_name}: docked 4 mm finger press must keep value without jumping (got {}, start {start_val})",
                    session.state().brush.diameter,
                );
                let drag_delta = 20.0_f32;
                let move_pos = [cx, press_pos[1] - drag_delta];
                let mv = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, move_pos, vp, 26));
                let up = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, move_pos, vp, 42));
                for a in mv.into_ui_actions().chain(up.into_ui_actions()) { session.dispatch(a).unwrap(); }
                let moved_y = knob_along(&numeric, geom, session.state().brush.diameter);
                assert!(
                    (moved_y - (knob_y - drag_delta)).abs() <= 2.5,
                    "{d_name}/{vp_name}: docked 4 mm finger drag must keep offset (moved_y={moved_y:.2}, expected {:.2}, finger={:.2})",
                    knob_y - drag_delta,
                    move_pos[1],
                );

                let (mut session, mut host, numeric, geom, cx, knob_y) = setup_vertical(vp, density, tr_choice, hc);
                let press_pos = [cx, knob_y - px_12mm];
                let down_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Down, press_pos, vp, 10)).into_ui_actions().collect();
                let down_cid = down_acts.iter().find_map(|a| match a {
                    UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
                    _ => None,
                }).expect("docked ControlInput::Down");
                for a in down_acts { session.dispatch(a).unwrap(); }
                let built = publish(&mut session, &mut host, vp, 12);
                assert!(!built.panels.requested_toolbar_stamp, "{d_name}/{vp_name}: 12 mm finger press shows no preview until it moves");
                let snapped_y = knob_along(&numeric, geom, session.state().brush.diameter);
                assert!(
                    (snapped_y - press_pos[1]).abs() <= 2.5,
                    "{d_name}/{vp_name}: docked 12 mm finger press must snap under finger (snapped_y={snapped_y:.2}, press_y={:.2})",
                    press_pos[1],
                );
                let move_pos = [cx, press_pos[1] + 18.0];
                let mv_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Move, move_pos, vp, 26)).into_ui_actions().collect();
                let up_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Up, move_pos, vp, 42)).into_ui_actions().collect();
                assert!(mv_acts.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Move { id, .. } } if *id == down_cid)));
                assert!(up_acts.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { id, .. } } if *id == down_cid)));
                for a in mv_acts.into_iter().chain(up_acts) { session.dispatch(a).unwrap(); }
                let followed_y = knob_along(&numeric, geom, session.state().brush.diameter);
                assert!(
                    (followed_y - move_pos[1]).abs() <= 2.5,
                    "{d_name}/{vp_name}: docked 12 mm finger drag must follow with offset 0 (followed_y={followed_y:.2}, finger_y={:.2})",
                    move_pos[1],
                );

                for (src_name, source) in [
                    ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
                    ("pen", PointerSource::Pen { tool_id: 5 }),
                ] {
                    for (dist_name, dist_px) in [("2mm", px_2mm), ("12mm", px_12mm)] {
                        let (mut session, mut host, numeric, geom, cx, knob_y) = setup_vertical(vp, density, tr_choice, hc);
                        let press_pos = [cx, knob_y - dist_px];
                        let down = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, press_pos, vp, 10));
                        for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
                        let snapped_y = knob_along(&numeric, geom, session.state().brush.diameter);
                        assert!(
                            (snapped_y - press_pos[1]).abs() <= 2.5,
                            "{d_name}/{vp_name}/{src_name}/{dist_name}: exact source must snap at press (snapped_y={snapped_y:.2}, press_y={:.2})",
                            press_pos[1],
                        );
                        let move_pos = [cx, press_pos[1] - 18.0];
                        let mv = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, move_pos, vp, 26));
                        let up = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, move_pos, vp, 42));
                        for a in mv.into_ui_actions().chain(up.into_ui_actions()) { session.dispatch(a).unwrap(); }
                        let moved_y = knob_along(&numeric, geom, session.state().brush.diameter);
                        assert!(
                            (moved_y - move_pos[1]).abs() <= 2.5,
                            "{d_name}/{vp_name}/{src_name}/{dist_name}: exact source must follow with offset 0 (moved_y={moved_y:.2}, target_y={:.2})",
                            move_pos[1],
                        );
                    }
                }
            }

            let setup_horizontal = |density: DisplayDensity, start_size: f32| {
                let mut session = UiSession::blank_localized(
                    TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
                ).unwrap();
                let mut layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
                let panel = Panel::Commands;
                let ids: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
                for id in ids { layout.remove_tool(panel, id).unwrap(); }
                layout.insert_tools(panel, None, &[ToolbarControl::BrushSizeSlider, ToolbarControl::Color]).unwrap();
                let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
                session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
                let _ = session.finish_workspace_startup();
                session.set_host_attention(true);
                session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: start_size }).unwrap();
                let all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
                let snap = Arc::new(UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0));
                let vp = [1440.0f32, 900.0];
                let mut host = WorkspaceHost::with_platform(Platform::Gtk);
                host.set_reduced_motion(true);
                host.set_window_chrome(WindowChromeState::default().with_display_density(density));
                host.update_snapshot(snap, 1);
                host.build_scene(vp, 1.0, Some(false), 1);
                let (rect, track_offset, numeric) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                        PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical: false, numeric, .. } if p == panel => {
                            Some((*r, *track_offset, numeric.clone()))
                        }
                        _ => None,
                    }).flatten()
                }).expect("horizontal docked brush rail");
                let geom = BrushSliderGeometry::for_tile_hit(rect, track_offset.translate(rect.x, rect.y), false);
                let cy = rect.y + rect.height * 0.5;
                let knob_x = knob_along(&numeric, geom, session.state().brush.diameter);
                (session, host, numeric, geom, cy, knob_x, vp)
            };

            let (mut session, mut host, numeric, geom, cy, knob_x, vp) = setup_horizontal(density, 10.0);
            let start_val = session.state().brush.diameter;
            let p4 = [knob_x + px_4mm, cy];
            let d = host.dispatch_pointer(PointerEvent::touch(40, PointerPhase::Down, p4, vp, 10));
            for a in d.into_ui_actions() { session.dispatch(a).unwrap(); }
            assert!((session.state().brush.diameter - start_val).abs() < 1e-3, "{d_name}/horizontal: 4 mm finger press stays relative");
            let m4 = [p4[0] + 18.0, cy];
            let mv = host.dispatch_pointer(PointerEvent::touch(40, PointerPhase::Move, m4, vp, 26));
            let up = host.dispatch_pointer(PointerEvent::touch(40, PointerPhase::Up, m4, vp, 42));
            for a in mv.into_ui_actions().chain(up.into_ui_actions()) { session.dispatch(a).unwrap(); }
            assert!((knob_along(&numeric, geom, session.state().brush.diameter) - (knob_x + 18.0)).abs() <= 2.5, "{d_name}/horizontal: 4 mm finger drag keeps offset");

            let (mut session, mut host, numeric, geom, cy, knob_x, vp) = setup_horizontal(density, 10.0);
            let p12 = [knob_x + px_12mm, cy];
            let d = host.dispatch_pointer(PointerEvent::touch(41, PointerPhase::Down, p12, vp, 60));
            for a in d.into_ui_actions() { session.dispatch(a).unwrap(); }
            let snapped_x = knob_along(&numeric, geom, session.state().brush.diameter);
            assert!((snapped_x - p12[0]).abs() <= 2.5, "{d_name}/horizontal: 12 mm finger press snaps (snapped_x={snapped_x:.2}, p12={:.2}, max_x={:.2})", p12[0], geom.travel_rect.max_x());
            let m12 = [p12[0] + 14.0, cy];
            let mv = host.dispatch_pointer(PointerEvent::touch(41, PointerPhase::Move, m12, vp, 76));
            let up = host.dispatch_pointer(PointerEvent::touch(41, PointerPhase::Up, m12, vp, 92));
            for a in mv.into_ui_actions().chain(up.into_ui_actions()) { session.dispatch(a).unwrap(); }
            assert!((knob_along(&numeric, geom, session.state().brush.diameter) - m12[0]).abs() <= 2.5, "{d_name}/horizontal: 12 mm drag follows offset 0");

            for (src_name, source) in [
                ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
                ("pen", PointerSource::Pen { tool_id: 9 }),
            ] {
                for (dist_name, dist_px) in [("2mm", px_2mm), ("12mm", px_12mm)] {
                    let (mut session, mut host, numeric, geom, cy, knob_x, vp) = setup_horizontal(density, 10.0);
                    let pt = [knob_x + dist_px, cy];
                    let d = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, pt, vp, 10));
                    for a in d.into_ui_actions() { session.dispatch(a).unwrap(); }
                    let snapped_x = knob_along(&numeric, geom, session.state().brush.diameter);
                    assert!((snapped_x - pt[0]).abs() <= 2.5, "{d_name}/horizontal/{src_name}/{dist_name}: exact snap");
                    let u = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, pt, vp, 26));
                    for a in u.into_ui_actions() { session.dispatch(a).unwrap(); }
                }
            }
        }

        let vp = [1440.0f32, 900.0];
        let (mut session, mut host, numeric, geom, cx, knob_y) = setup_vertical(vp, DisplayDensity::default(), 2, false);
        session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        let _ = publish(&mut session, &mut host, vp, 5);
        session.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
        assert!(session.command(CommandId::EditLastStroke).selected);
        let _ = publish(&mut session, &mut host, vp, 6);
        let px_12mm = DisplayDensity::default().mm_to_logical_px(12.0);
        let press_pos = [cx, knob_y - px_12mm];
        let move_pos = [cx, press_pos[1] - 16.0];
        let d_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(50, PointerPhase::Down, press_pos, vp, 10)).into_ui_actions().collect();
        for a in d_acts { session.dispatch(a).unwrap(); }
        let m_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(50, PointerPhase::Move, move_pos, vp, 26)).into_ui_actions().collect();
        let u_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(50, PointerPhase::Up, move_pos, vp, 42)).into_ui_actions().collect();
        for a in m_acts.into_iter().chain(u_acts) { session.dispatch(a).unwrap(); }
        assert!((knob_along(&numeric, geom, session.state().brush.diameter) - move_pos[1]).abs() <= 2.5);
        assert!(session.command(CommandId::EditLastStroke).selected);
    }

    #[test]
    fn steer37_docked_rail_shares_press_lift_slop_double_tap_reset_and_escape_rollback() {
        use ctk::{DisplayDensity, KeyModifiers, KeyPress, PointerSource, WindowChromeState};
        use layer_ui::WorkspacePreset;

        const MS: u64 = 1_000_000;
        let vp = [1440.0f32, 900.0];
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        let default_size = {
            session.dispatch(UiAction::ResetToolSetting { id: "size".into() }).unwrap();
            session.state().brush.diameter
        };
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 64.0 }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.set_gesture_policy(ctk::GesturePolicy { slop: 12.0, ..ctk::GesturePolicy::logical(1.0) });
        host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(DisplayDensity::default()),
        );
        let mut rev = 1u64;
        let mut publish = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost| {
            rev += 1;
            let snap = crate::tests::snap_from(session, None, rev);
            host.update_snapshot(snap, rev * MS);
            host.build_scene(vp, 1.0, Some(true), rev * MS)
        };
        let initial_scene = publish(&mut session, &mut host);

        let slider_geom = |host: &WorkspaceHost| {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |_, part| match part {
                    PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical, numeric, .. } => {
                        let geom = BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), *vertical);
                        Some((geom, numeric.clone()))
                    }
                    _ => None,
                }).flatten()
            }).expect("docked size rail")
        };
        let (geom, numeric) = slider_geom(&host);
        let fill = resolve_slider_fill_and_text(&numeric, session.state().brush.diameter).0;
        let thumb = geom.thumb_rect_at(fill);
        let knob = [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5];
        assert!(!initial_scene.scene.hit_regions.exclusive_touch_at(knob), "docked brush rail is no longer exclusive touch");
        assert!(initial_scene.scene.hit_regions.hit_test(knob).is_some_and(|r| r.live_adjustment), "docked brush rail is marked as live adjustment");
        let ordinary_tile = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_panel(*h, |_, part| {
                matches!(part, PanelPart::ToolbarTile { control, .. } if control.slider().is_none()).then_some([r.x + r.width * 0.5, r.y + r.height * 0.5])
            }).flatten()
        }).expect("ordinary toolbar tile");
        assert!(!initial_scene.scene.hit_regions.exclusive_touch_at(ordinary_tile), "ordinary docked toolbar tile is not exclusive touch");

        let mut t = 100 * MS;
        let d = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Down, knob, vp, t).with_device_ns(t));
        t += 16 * MS;
        let wobble = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [knob[0], knob[1] - 6.0], vp, t).with_device_ns(t));
        t += 16 * MS;
        let u = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [knob[0], knob[1] - 6.0], vp, t).with_device_ns(t));
        for a in d.into_ui_actions().chain(wobble.into_ui_actions()).chain(u.into_ui_actions()) {
            session.dispatch(a).unwrap();
        }
        assert!((session.state().brush.diameter - 64.0).abs() < 1e-2, "6 px finger wobble under 12 px slop stays tap on docked rail");
        assert!(publish(&mut session, &mut host).panels.requested_toolbar_stamp, "knob tap on docked rail keeps preview open");

        t += 500 * MS;
        let d_drag = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, knob, vp, t).with_device_ns(t));
        for a in d_drag.into_ui_actions() { session.dispatch(a).unwrap(); }
        t += 16 * MS;
        let m_drag = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [knob[0], knob[1] - 60.0], vp, t).with_device_ns(t));
        for a in m_drag.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert!(session.state().brush.diameter > 90.0 && host.has_pointer_capture());
        t += 16 * MS;
        let esc = host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, t);
        for a in esc.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert!(!host.has_pointer_capture(), "Escape mid-drag on docked rail must release capture");
        assert!(
            (session.state().brush.diameter - 64.0).abs() < 1e-2,
            "Escape mid-drag on docked rail must roll back to 64.0 (got {})",
            session.state().brush.diameter,
        );
        assert!(!publish(&mut session, &mut host).panels.requested_toolbar_stamp, "Escape mid-drag closes docked preview");

        let far_pt = [knob[0], geom.travel_rect.y + 12.0];
        for (src_name, s1, s2) in [
            ("touch", PointerSource::Touch { id: 10 }, PointerSource::Touch { id: 11 }),
            ("pen", PointerSource::Pen { tool_id: 5 }, PointerSource::Pen { tool_id: 5 }),
            ("mouse", PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }),
        ] {
            session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
            let _ = publish(&mut session, &mut host);
            t += 600 * MS;
            let d1 = host.dispatch_pointer(PointerEvent::from_source(s1, PointerPhase::Down, far_pt, vp, t).with_device_ns(t));
            t += 16 * MS;
            let u1 = host.dispatch_pointer(PointerEvent::from_source(s1, PointerPhase::Up, far_pt, vp, t).with_device_ns(t));
            for a in d1.into_ui_actions().chain(u1.into_ui_actions()) { session.dispatch(a).unwrap(); }
            let _ = publish(&mut session, &mut host);
            t += 80 * MS;
            let d2 = host.dispatch_pointer(PointerEvent::from_source(s2, PointerPhase::Down, far_pt, vp, t).with_device_ns(t));
            t += 16 * MS;
            let u2 = host.dispatch_pointer(PointerEvent::from_source(s2, PointerPhase::Up, far_pt, vp, t).with_device_ns(t));
            for a in d2.into_ui_actions().chain(u2.into_ui_actions()) { session.dispatch(a).unwrap(); }
            assert!(
                (session.state().brush.diameter - default_size).abs() < 1e-2,
                "{src_name}: double-tap on docked rail must reset to default {default_size} (got {})",
                session.state().brush.diameter,
            );
            assert!(!publish(&mut session, &mut host).panels.requested_toolbar_stamp, "{src_name}: docked reset closes preview");
        }

        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
        let _ = publish(&mut session, &mut host);
        t += 600 * MS;
        let hd1 = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 20 }, PointerPhase::Down, knob, vp, t).with_device_ns(t));
        t += 450 * MS;
        let hu1 = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 20 }, PointerPhase::Up, knob, vp, t).with_device_ns(t));
        for a in hd1.into_ui_actions().chain(hu1.into_ui_actions()) { session.dispatch(a).unwrap(); }
        t += 80 * MS;
        let hd2 = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 21 }, PointerPhase::Down, knob, vp, t).with_device_ns(t));
        t += 16 * MS;
        let hu2 = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 21 }, PointerPhase::Up, knob, vp, t).with_device_ns(t));
        for a in hd2.into_ui_actions().chain(hu2.into_ui_actions()) { session.dispatch(a).unwrap(); }
        assert!((session.state().brush.diameter - 84.0).abs() < 1e-2, "docked hold past hold_ns must not seed double-tap");

        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 30.0 }).unwrap();
        let _ = publish(&mut session, &mut host);
        t += 600 * MS;
        let bd = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 22 }, PointerPhase::Down, knob, vp, t).with_device_ns(t));
        t += 16 * MS;
        let bm = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Touch { id: 22 }, PointerPhase::Move, [knob[0], knob[1] - 50.0], vp, t).with_device_ns(t));
        for a in bd.into_ui_actions().chain(bm.into_ui_actions()) { session.dispatch(a).unwrap(); }
        let dragged = session.state().brush.diameter;
        assert!(dragged > 45.0 && host.has_pointer_capture());
        let mut blur_out = crate::UiEventOutcome::default();
        host.dismiss_all_popups(&mut blur_out);
        let blur_acts: Vec<_> = blur_out.into_ui_actions().collect();
        assert_eq!(
            blur_acts.iter().filter(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Lost { .. } })).count(),
            1,
            "docked blur emits one Lost: {blur_acts:?}"
        );
        assert!(!blur_acts.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Cancel { .. } })), "docked blur must not emit Cancel: {blur_acts:?}");
        for a in blur_acts { session.dispatch(a).unwrap(); }
        let _ = session.input(layer_ui::UiInput::Blur).unwrap();
        let _ = publish(&mut session, &mut host);
        assert!(!host.has_pointer_capture(), "docked blur releases capture");
        assert!((session.state().brush.diameter - dragged).abs() < 1e-2, "docked blur keeps dragged value {dragged}, got {}", session.state().brush.diameter);
    }

    #[test]
    fn a_double_tap_resets_and_closes_a_docked_brush_rail_whatever_the_first_tap_did() {
        use ctk::PointerSource;
        use layer_ui::WorkspacePreset;
        const MS: u64 = 1_000_000;
        let vp = [1440.0f32, 900.0];
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        session.dispatch(UiAction::ResetToolSetting { id: "size".into() }).unwrap();
        let default = session.state().brush.diameter;
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let mut now = MS;
        let publish = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, now: u64| {
            host.update_snapshot(crate::tests::snap_from(session, None, now), now);
            host.build_scene(vp, 1.0, Some(true), now)
        };
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 24.0 }).unwrap();
        session.dispatch(UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider }).unwrap();
        let _ = publish(&mut session, &mut host, now);
        let (geom, numeric) = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_panel(*h, |_, part| match part {
                PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical, numeric, .. } =>
                    Some((BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), *vertical), numeric.clone())),
                _ => None,
            }).flatten()
        }).expect("docked size rail");
        let spot = |value: f32| {
            let thumb = geom.thumb_rect_at(resolve_slider_fill_and_text(&numeric, value).0);
            [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5]
        };
        let finger = ctk::DisplayDensity::default().mm_to_logical_px(5.0);
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        for (first, second, reach) in [
            (PointerSource::Touch { id: 1 }, PointerSource::Touch { id: 2 }, finger),
            (PointerSource::Pen { tool_id: 5 }, PointerSource::Pen { tool_id: 5 }, finger.min(24.0)),
            (mouse, mouse, finger.min(24.0)),
        ] {
            for opened in [false, true] {
                for (tapped, at) in [("knob", spot(84.0)), ("knob edge", [spot(84.0)[0], spot(84.0)[1] + 9.0]), ("track", spot(300.0)), ("mark", spot(24.0)), ("beside a mark", [spot(24.0)[0], spot(24.0)[1] + 12.0])] {
                    for (moved, wait, pairs) in [(0.0, 80, true), (reach - 2.0, 80, true), (reach + 2.0, 80, false), (0.0, 700, false)] {
                        let case = format!("{first:?}, opened {opened}, first on {tapped}, second {moved} px on after {wait} ms");
                        let _ = host.dismiss_transient(None);
                        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
                        now += 1_000 * MS;
                        let _ = publish(&mut session, &mut host, now);
                        let mut tap = |source, pos, after: u64| {
                            for (phase, after) in [(PointerPhase::Down, after), (PointerPhase::Up, 16)] {
                                now += after * MS;
                                let out = host.dispatch_pointer(PointerEvent::from_source(source, phase, pos, vp, now).with_device_ns(now));
                                for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
                                let _ = publish(&mut session, &mut host, now);
                            }
                        };
                        if opened { tap(first, spot(84.0), 16); }
                        tap(first, at, if opened { 1_000 } else { 16 });
                        tap(second, [at[0], at[1] + moved], wait);
                        let size = session.state().brush.diameter;
                        assert_eq!((size - default).abs() < 1e-2, pairs, "{case}: {size}, default {default}");
                        if pairs { assert!(!publish(&mut session, &mut host, now).panels.requested_toolbar_stamp, "{case}: a double tap closes the preview"); }
                    }
                }
            }
        }
    }

    #[test]
    fn slider_preview_card_clears_docked_panels_and_preserves_sketch_zen_and_quick_menu() {
        use ctk::PointerSource;
        use layer_ui::{DockTarget, Edge, PhoneLayout, QuickMenuAction, STARTER_QUICK_MENU_ID, WorkspacePreset};
        use layer_ui_kit::bounds_to_rect;

        let vp = [1440.0f32, 900.0];
        let mut now = 1_000_000u64;
        let find_size = |host: &WorkspaceHost, want_panel: Option<Panel>| {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |p, part| match part {
                    PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, vertical, numeric, .. }
                        if want_panel.is_none_or(|wp| wp == p) =>
                    {
                        Some((p, *r, BrushSliderGeometry::for_tile_hit(*r, track_offset.translate(r.x, r.y), *vertical), numeric.clone()))
                    }
                    _ => None,
                }).flatten()
            }).expect("mounted size slider")
        };
        let find_card = |host: &WorkspaceHost| {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |_, part| {
                    matches!(part, PanelPart::Local { key: BRUSH_PREVIEW_KEY }).then_some(*r)
                }).flatten()
            }).expect("mounted brush preview card")
        };
        let thumb_pt = |geom: BrushSliderGeometry, fill: f32| {
            let t = geom.thumb_rect_at(fill);
            [t.x + t.width * 0.5, t.y + t.height * 0.5]
        };

        for moved_right in [false, true] {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let mut layout = session.state().workspace.layout.clone();
            let slider_panel = layout.panels.iter().find(|p| p.tiles().iter().any(|t| t.control == ToolbarControl::BrushSizeSlider))
                .expect("Paint brush controls toolbar").id;
            if moved_right {
                layout.move_panel(vp, slider_panel, DockTarget::Edge { edge: Edge::Right, outer: true }).unwrap();
                let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
                session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
                let _ = session.finish_workspace_startup();
            }
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            let publish = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, now: &mut u64| {
                *now += 1_000_000;
                host.update_snapshot(crate::tests::snap_from(session, None, *now), *now);
                host.build_scene(vp, 1.0, Some(true), *now)
            };
            let _ = publish(&mut session, &mut host, &mut now);
            let (_, slider_rect, geom, _) = find_size(&host, Some(slider_panel));
            let resolved = host.latest_layout().resolved.clone().expect("resolved Paint layout");
            let docked_rects: Vec<Rect> = resolved.groups.iter().filter(|g| !g.floating).map(|g| bounds_to_rect(g.bounds)).collect();
            assert!(!docked_rects.is_empty());
            if moved_right {
                assert!(slider_rect.x > bounds_to_rect(resolved.work_area).max_x(), "moved toolbar sits on right edge");
            }
            for (index, fill) in [0.98f32, 0.50, 0.02].into_iter().enumerate() {
                let start = thumb_pt(geom, if fill > 0.5 { fill - 0.20 } else { fill + 0.20 });
                let target = thumb_pt(geom, fill);
                let finger = PointerSource::Touch { id: 10 + index as u64 };
                now += 16_000_000;
                let down = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, start, vp, now).with_device_ns(now));
                now += 16_000_000;
                let mv = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Move, target, vp, now).with_device_ns(now));
                for a in down.into_ui_actions().chain(mv.into_ui_actions()) { session.dispatch(a).unwrap(); }
                let _ = publish(&mut session, &mut host, &mut now);
                let card = find_card(&host);
                assert!(card.intersect(slider_rect).is_empty(), "moved_right={moved_right} fill={fill}: card {card:?} overlaps slider {slider_rect:?}");
                for panel_rect in &docked_rects {
                    assert!(card.intersect(*panel_rect).is_empty(), "moved_right={moved_right} fill={fill}: card {card:?} overlaps docked panel {panel_rect:?}");
                }
                now += 16_000_000;
                let up = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Up, target, vp, now).with_device_ns(now));
                for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
                let _ = publish(&mut session, &mut host, &mut now);
            }
        }

        {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let mut layout = session.state().workspace.layout.clone();
            let slider_panel = layout.panels.iter().find(|p| p.tiles().iter().any(|t| t.control == ToolbarControl::BrushSizeSlider))
                .expect("Paint brush controls toolbar").id;
            layout.panels.iter_mut().find(|p| p.id == slider_panel).unwrap().zen = true;
            let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
            session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
            assert!(session.state().workspace.zen_mode);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_reduced_motion(true);
            now += 1_000_000;
            host.update_snapshot(crate::tests::snap_from(&mut session, None, now), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            let (_, _, geom, _) = find_size(&host, Some(slider_panel));
            let resolved = host.latest_layout().resolved.clone().expect("resolved Zen layout");
            let strip = bounds_to_rect(resolved.groups.iter().find(|g| g.active == slider_panel).unwrap().bounds);
            let finger = PointerSource::Touch { id: 31 };
            let start = thumb_pt(geom, 0.35);
            let target = thumb_pt(geom, 0.55);
            now += 16_000_000;
            let down = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, start, vp, now).with_device_ns(now));
            now += 16_000_000;
            let mv = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Move, target, vp, now).with_device_ns(now));
            for a in down.into_ui_actions().chain(mv.into_ui_actions()) { session.dispatch(a).unwrap(); }
            now += 1_000_000;
            host.update_snapshot(crate::tests::snap_from(&mut session, None, now), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            let card = find_card(&host);
            assert!((card.x - (strip.max_x() + PhoneLayout::SLIDER_EDGE_GAP)).abs() < 1.0,
                "Zen mode places card beside toolbar over full canvas: card={card:?} strip={strip:?}");
        }

        {
            use layer_ui::{QuickMenuTabKey, STARTER_QUICK_MENU_TOOLBAR_ID};
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::InsertControl {
                    menu: STARTER_QUICK_MENU_ID,
                    toolbar: STARTER_QUICK_MENU_TOOLBAR_ID,
                    before: None,
                    control: ToolbarControl::BrushSizeSlider,
                },
            }).unwrap();
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open {
                    menu: STARTER_QUICK_MENU_ID,
                    tab: Some(QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID }),
                    origin: Some([120.0, 260.0]),
                },
            }).unwrap();
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_reduced_motion(true);
            now += 1_000_000;
            host.update_snapshot(crate::tests::snap_from(&mut session, None, now), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            let (_, _, geom, _) = find_size(&host, Some(qm_panel));
            let resolved = host.latest_layout().resolved.clone().expect("resolved Paint layout");
            let work_area = bounds_to_rect(resolved.work_area);
            let finger = PointerSource::Touch { id: 32 };
            let start = thumb_pt(geom, 0.35);
            let target = thumb_pt(geom, 0.55);
            now += 16_000_000;
            let down = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, start, vp, now).with_device_ns(now));
            now += 16_000_000;
            let mv = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Move, target, vp, now).with_device_ns(now));
            for a in down.into_ui_actions().chain(mv.into_ui_actions()) { session.dispatch(a).unwrap(); }
            now += 1_000_000;
            host.update_snapshot(crate::tests::snap_from(&mut session, None, now), now);
            let _ = host.build_scene(vp, 1.0, Some(true), now);
            let card = find_card(&host);
            assert!(card.x < work_area.x, "quick menu slider preview keeps free_rect: None placement over panels: card={card:?} work_area={work_area:?}");
        }

        {
            let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            let publish = |session: &mut UiSession<crate::tests::DummyRenderer>, host: &mut WorkspaceHost, now: &mut u64| {
                *now += 1_000_000;
                host.update_snapshot(crate::tests::snap_from(session, None, *now), *now);
                host.build_scene(vp, 1.0, Some(true), *now)
            };
            let _ = publish(&mut session, &mut host, &mut now);
            let (slider_panel, _, geom, numeric) = find_size(&host, None);
            let resolved = host.latest_layout().resolved.clone().expect("resolved Sketch layout");
            let strip = bounds_to_rect(resolved.groups.iter().find(|g| g.active == slider_panel).unwrap().bounds);
            for (index, fill) in [0.98f32, 0.50, 0.02].into_iter().enumerate() {
                let start = thumb_pt(geom, if fill > 0.5 { fill - 0.20 } else { fill + 0.20 });
                let target = thumb_pt(geom, fill);
                let finger = PointerSource::Touch { id: 40 + index as u64 };
                now += 16_000_000;
                let down = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Down, start, vp, now).with_device_ns(now));
                now += 16_000_000;
                let mv = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Move, target, vp, now).with_device_ns(now));
                for a in down.into_ui_actions().chain(mv.into_ui_actions()) { session.dispatch(a).unwrap(); }
                let _ = publish(&mut session, &mut host, &mut now);
                let card = find_card(&host);
                let actual_fill = resolve_slider_fill_and_text(&numeric, session.state().brush.diameter).0;
                let handle = geom.thumb_rect_at(actual_fill);
                let expected_x = strip.max_x() + PhoneLayout::SLIDER_EDGE_GAP;
                let expected_y = (handle.y + handle.height * 0.5 - card.height * 0.5)
                    .clamp(PhoneLayout::SLIDER_EDGE_GAP, (vp[1] - card.height - PhoneLayout::SLIDER_EDGE_GAP).max(PhoneLayout::SLIDER_EDGE_GAP));
                assert!((card.x - expected_x).abs() < 1e-3,
                    "Sketch fill={fill}: card.x={} expected_x={expected_x}", card.x);
                if fill < 0.90 {
                    assert!((card.y - expected_y).abs() < 1e-3,
                        "Sketch fill={fill}: card={card:?} expected=({expected_x}, {expected_y})");
                } else {
                    assert!(card.y >= resolved.work_area.y,
                        "Sketch top fill clears header: card={card:?} work_area={:?}", resolved.work_area);
                }
                now += 16_000_000;
                let up = host.dispatch_pointer(PointerEvent::from_source(finger, PointerPhase::Up, target, vp, now).with_device_ns(now));
                for a in up.into_ui_actions() { session.dispatch(a).unwrap(); }
                let _ = publish(&mut session, &mut host, &mut now);
            }
        }
    }

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }
}
