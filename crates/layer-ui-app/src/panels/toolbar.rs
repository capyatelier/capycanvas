use ctk::{
    ImeCursorState, Interaction, PointerEvent,
    PointerPhase, SliderGroup, Update, hash_key,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    Axis, ContactPhase, MessageId, Panel, PhoneAction, TileView,
    ToolOptionsStyle, ToolbarContext, ToolbarControl, ToolbarNumericBinding, UiAction,
};
use layer_ui_kit::components::brush_slider::{
    BrushSliderEvent, BrushSliderGeometry, BrushSliderMount, BrushSliderTile, BrushSliderPreviewSpec, BrushSliderState,
    BrushWedgeSlider, bookmark_values_for, paint_brush_slider_preview, slider_bookmarks_for,
    toolbar_binding_value,
};
use layer_ui_kit::components::controls::{
    ToolbarButton, is_toolbar_tile_drawer_open, paint_toolbar_divider, place_tool_options,
    toolbar_open_drawer_edge,
};
use layer_ui_kit::components::surface::panel_grip;

use crate::SliderId;
use crate::a11y::{slider_node_id, toolbar_tile_node_id};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelEvent, PanelEventCtx, PanelModule, PanelPart, PanelPartKey,
    bind_button_target, bind_panel_button, PanelButtonOptions,
};

fn brush_slider_id(tile: BrushSliderTile) -> SliderId {
    match tile.binding {
        ToolbarNumericBinding::BrushSize => SliderId::ToolbarSize(tile.id),
        ToolbarNumericBinding::BrushStrength => SliderId::ToolbarStrength(tile.id),
    }
}

pub struct ToolbarPanel {
    panel: Panel,
    pub(crate) sliders: AppSliderGroup,
    controls: NumericPanelControls,
    tiles: ToolbarInteraction,
}

struct ToolbarInteraction {
    brush_slider: BrushSliderState<ToolbarContext>,
    preview_serial: u64,
    extra_rev: u64,
}

impl ToolbarPanel {
    pub fn new(panel: Panel, secondary: Option<ctk::MountId>) -> Self {
        let sliders = SliderGroup::with_filter(|id| {
            matches!(
                id,
                SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
            )
        });
        Self {
            panel,
            sliders,
            controls: NumericPanelControls::new(panel, secondary),
            tiles: ToolbarInteraction { brush_slider: BrushSliderState::new(), preview_serial: 0, extra_rev: 0 },
        }
    }


    pub(crate) fn preview_generation(&self, mount: ctk::MountId) -> u64 {
        hash_key((mount, self.tiles.preview_serial))
    }

    pub(crate) fn has_brush_contact(&self) -> bool { self.tiles.brush_slider.is_dragging() }

    pub(crate) fn invalidate_brush_context(&mut self) -> bool {
        let had_drag = self.tiles.brush_slider.is_dragging();
        let had_preview = self.tiles.brush_slider.shows_preview();
        self.tiles.brush_slider.cancel();
        let changed = self.sliders.discard_optimistic_where(|id| matches!(id, SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_)));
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
        self.tiles.brush_slider.is_dragging() || self.controls.state.has_active_drag()
    }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::InlineTextEditor> { self.controls.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let Some((layout, group)) = ctx.group else { return };
        let Some(tile_layout) = &group.tiles else { return };
        let Ok(config) = layout.panel(group.active) else { return };
        let pres = tile_layout.presentation;
        let cust = &ctx.snapshot.customization;
        let drawer_edge = toolbar_open_drawer_edge(
            cust.drawer.as_ref(), &cust.column_drawers, group.active, group.axis, group.bounds, body,
        );
        let mut preview_target = None;
        let colors = super::color::color_pair(ctx.snapshot, ctx.optimistic_sdr);

        for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
            let r = layer_ui_kit::bounds_to_rect(*tb).translate(body.x, body.y);
            if r.is_empty() { continue; }
            if tile.control == ToolbarControl::Divider {
                let line = paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, group.axis == Axis::Vertical);
                ctx.record(ElementKind::Separator, line, None);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                if let Some(m_r) = self.paint_tool_options(ctx, tile.id, style, pres.tile_style, group.axis, r)
                    && let Some(view) = ctx.snapshot.toolbar_tile(group.active, tile.id, tile.control) {
                    bind_toolbar_tile(ctx, group.active, m_r, tile.id, view);
                }
                continue;
            }
            if let Some(binding) = tile.control.slider() {
                let (value, handle_rect, bookmarked) = paint_brush_wedge_tile(
                    ctx, tile.id, binding, group.axis, pres.tile_style, tile.slider_style, r,
                );
                if self.tiles.brush_slider.preview_tile() == Some(tile.id) {
                    preview_target = Some((tile.id, tile.control, value, handle_rect, r, bookmarked));
                }
                continue;
            }
            let Some(view) = ctx.snapshot.toolbar_tile(group.active, tile.id, tile.control) else { continue };
            let tile_drawer_edge = drawer_edge.filter(|_| {
                is_toolbar_tile_drawer_open(cust.drawer.as_ref(), &cust.column_drawers, group.active, tile.id)
            });
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(group.active, tile.id));
            let state = ctx.interaction_for(&part, Some(tile_node))
                .with(Interaction::SELECTED, view.choice.selected)
                .with(Interaction::DISABLED, !view.enabled);
            let button = ToolbarButton { rect: r, style: pres, state, drawer_edge: tile_drawer_edge };
            ctx.with_inventory(|paint, theme, record| button.paint(paint, theme, &view.choice, colors, record));
            bind_toolbar_tile(ctx, group.active, r, tile.id, view);
        }

        if let Some(grip) = tile_layout.grip {
            let gr = layer_ui_kit::bounds_to_rect(grip).translate(body.x, body.y);
            if !gr.is_empty() {
                panel_grip(&mut ctx.paint, ctx.theme, gr, group.axis == Axis::Vertical);
                let part = PanelPart::TileGrip { group: group.id, panel: group.active, tx: ctx.paint.transform };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
        if let Some((tile_id, control, value, handle_rect, opener, bookmarked)) = preview_target {
            let generation = self.preview_generation(ctx.panel_mount);
            paint_preview_overlay(ctx, tile_id, control, bookmarked, pres.tile_style, group.axis, value, handle_rect, body, opener, generation);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let (panel, tiles) = (self.panel, &mut self.tiles);
        self.controls.dispatch(&mut self.sliders, None, event, |sliders, event| match event {
            PanelEvent::Pointer { event, part: Some(PanelPart::ToolbarTile { control, .. }), .. } if event.phase == PointerPhase::Down => {
                let mut update = if control.slider().is_some() {
                    Update::consumed().with_capture().with_long_press()
                } else { Update::ignored() };
                if tiles.brush_slider.dismiss_preview() { tiles.bump_rev(); update = update.with_rebuild(); }
                Some(update)
            }
            PanelEvent::Pointer { event, part, hit_rect, ctx } => tiles.handle_brush_slider_pointer(sliders, event, *part, *hit_rect, ctx)
                .or_else(|| matches!(part, Some(PanelPart::Local { key: BRUSH_PREVIEW_KEY })).then(Update::consumed)),
            PanelEvent::Key { key, .. } if key.keysym == ctk::text_edit::KEYSYM_ESCAPE && tiles.brush_slider.is_dragging() => {
                let mut update = Update::consumed();
                if tiles.brush_slider.hide_preview() { tiles.bump_rev(); update = update.with_rebuild(); }
                Some(update)
            }
            PanelEvent::SecondaryClick { event, part: Some(part), ctx, .. } => slider_context_menu(panel, ctx, part, ctk::overlay::pointer_anchor(event.pos)),
            PanelEvent::LongPress { event, part: Some(part @ PanelPart::ToolbarTile { .. }), ctx, .. }
                if !matches!(event.source, ctk::PointerSource::Mouse { .. }) => slider_context_menu(panel, ctx, part, ctk::overlay::pointer_anchor(event.pos)),
            PanelEvent::ContextMenu { part, anchor, ctx, .. } => slider_context_menu(panel, ctx, part, *anchor),
            PanelEvent::Activate { part: PanelPart::ToolbarTile { tile_id, control }, .. } if control.slider().is_some() => {
                tiles.brush_slider.open_preview(*tile_id);
                tiles.preview_serial = tiles.preview_serial.wrapping_add(1);
                tiles.bump_rev();
                Some(Update::consumed().with_rebuild())
            }
            _ => None,
        })
    }
}

impl ToolbarPanel {
    fn paint_tool_options(
        &self, ctx: &mut PanelContentContext<'_>, tile_id: u32,
        style: ToolOptionsStyle, tiles: layer_ui::TileStyle, axis: Axis, rect: Rect,
    ) -> Option<Rect> {
        let m = ctx.theme.metrics;
        let more_r = place_tool_options(&ctx.snapshot.brush.tool_options, style, tiles, axis, rect, &m,
            |row, r, field| { self.controls.paint_field(ctx, Some(tile_id), row, r, field, None); });
        if more_r.is_empty() { return None; }
        let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
        let more_node = ctx.scoped_node(toolbar_tile_node_id(ctx.panel, tile_id));
        let more_state = ctx.interaction_for(&part, Some(more_node));
        ctx.with_inventory(|paint, theme, record| super::PanelIcon::Standard("layer-more-symbolic").paint(paint, theme, more_r, more_state, record));
        Some(more_r)
    }
}

impl ToolbarInteraction {
    fn bump_rev(&mut self) { self.extra_rev = self.extra_rev.wrapping_add(1); }

    fn brush_contact(control: ToolbarControl, phase: ContactPhase) -> AppIntent {
        AppIntent::from(UiAction::Phone { action: PhoneAction::Slider { control, phase } })
    }

    fn handle_brush_slider_pointer(
        &mut self, sliders: &mut AppSliderGroup, event: &PointerEvent, part: Option<&PanelPart>, hit_rect: Rect, ctx: &mut PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        let (tile, context, change, mut out) = if event.phase == PointerPhase::Down {
            let PanelPart::Slider { id, track_offset, vertical, numeric, value, .. } = part? else { return None };
            let tile = match id {
                SliderId::ToolbarSize(id) => BrushSliderTile { id: *id, binding: ToolbarNumericBinding::BrushSize },
                SliderId::ToolbarStrength(id) => BrushSliderTile { id: *id, binding: ToolbarNumericBinding::BrushStrength },
                _ => return None,
            };
            let snap = ctx.snapshot?;
            let context = snap.brush.toolbar_context;
            let value = sliders.optimistic_value(id).unwrap_or(*value);
            let fill = resolve_slider_fill_and_text(numeric, value).0;
            let geom = BrushSliderGeometry::for_tile_hit(hit_rect, track_offset.translate(hit_rect.x, hit_rect.y), *vertical);
            let bookmarks = bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, tile.binding);
            let change = self.brush_slider.begin(tile, context, event.pos, event.viewport, value, fill, hit_rect, geom, &bookmarks, &snap.settings.localization);
            self.preview_serial = self.preview_serial.wrapping_add(1);
            (tile, context, change, Update::intent(Self::brush_contact(tile.control(), ContactPhase::Down)).with_capture().with_rebuild())
        } else {
            let (tile, context) = self.brush_slider.target()?;
            let mut out = Update::consumed();
            let change = match event.phase {
                PointerPhase::Move => self.brush_slider.move_pointer(event.pos, event.viewport),
                PointerPhase::Up => self.brush_slider.release(event.pos, event.viewport),
                _ => self.brush_slider.cancel(),
            };
            if event.phase != PointerPhase::Move { out = out.with_release().with_rebuild(); }
            (tile, context, change, out)
        };
        let id = brush_slider_id(tile);
        match change {
            BrushSliderEvent::Updated { value, commit, .. } => {
                let msg = AppIntent::from(UiAction::ToolbarEdit { context, action: Box::new(tile.binding.action(value)) });
                out.merge(sliders.set_value(id, value, commit.then(|| ctx.alloc_action_seq()), msg));
                if commit { out.push_intent(Self::brush_contact(tile.control(), ContactPhase::Up)); }
                self.bump_rev();
            }
            BrushSliderEvent::Cancelled { origin_value } => {
                out.merge(sliders.set_value(id, origin_value, Some(ctx.alloc_action_seq()), Self::brush_contact(tile.control(), ContactPhase::Cancel)));
                self.bump_rev();
            }
            BrushSliderEvent::None => {}
        }
        Some(out)
    }
}

fn slider_context_menu(panel: Panel, ctx: &PanelEventCtx<'_>, part: &PanelPart, anchor: Rect) -> Option<Update<AppIntent>> {
    let (tile, control, node) = match part {
        PanelPart::ToolbarTile { tile_id, control } if control.slider().is_some() =>
            (*tile_id, *control, toolbar_tile_node_id(panel, *tile_id)),
        PanelPart::Slider { id: id @ SliderId::ToolbarSize(tile), .. } => (*tile, ToolbarControl::BrushSizeSlider, slider_node_id(panel, id)),
        PanelPart::Slider { id: id @ SliderId::ToolbarStrength(tile), .. } => (*tile, ToolbarControl::BrushStrengthSlider, slider_node_id(panel, id)),
        _ => return None,
    };
    let snap = ctx.snapshot?;
    snap.toolbar_tile(panel, tile, control)?;
    let key = crate::popup::AppPopupKey::ToolbarSlider { workspace: snap.layout.workspace_id.clone(), panel, tile, control };
    Some(Update::intent(crate::popup::MenuSource::Published(key).open(anchor, Some((ctx.panel_mount, Some(ctx.scoped_node(node)))))))
}

fn bind_toolbar_tile(ctx: &mut PanelContentContext<'_>, panel: Panel, rect: Rect, tile_id: u32, view: &TileView) {
    let node = ctx.scoped_node(toolbar_tile_node_id(panel, tile_id));
    let part = PanelPart::ToolbarTile { tile_id, control: view.choice.control };
    bind_button_target(ctx, rect, part, node, &view.choice.label, PanelButtonOptions {
        enabled: view.enabled || view.has_variants, selected: Some(view.choice.selected),
        has_popup: view.menu, context_menu: view.choice.control.slider().is_some(), ..Default::default()
    });
}

fn paint_brush_wedge_tile(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, binding: ToolbarNumericBinding,
    axis: Axis, tile_style: layer_ui::TileStyle, slider_style: layer_ui::ToolbarSliderStyle,
    rect: Rect,
) -> (f32, Rect, bool) {
    let (numeric, brush) = (binding.numeric(), &ctx.snapshot.brush);
    let slider_id = brush_slider_id(BrushSliderTile { id: tile_id, binding });
    let base = toolbar_binding_value(binding, &brush.tool_settings, brush.brush.diameter, brush.brush.opacity);
    let value = ctx.slider_value(&slider_id, base);
    let fill = resolve_slider_fill_and_text(&numeric, value).0;
    let (value_only, compact) = (numeric.compact_value(f64::from(value)), numeric.compact_text(f64::from(value)));
    let title = ctx.snapshot.settings.localization.text(if binding == ToolbarNumericBinding::BrushSize {
        MessageId::TOOL_CONTROL_GROUP_SIZE
    } else {
        binding.label()
    });
    let node = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
    let state = ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(node));
    let tile = BrushSliderTile { id: tile_id, binding };
    let view = ctx.snapshot.toolbar_tile(ctx.panel, tile_id, tile.control());
    let cap_node = ctx.scoped_node(toolbar_tile_node_id(ctx.panel, tile_id));
    let cap_state = ctx.interaction_for_part(&PanelPartKey::ToolbarTile(tile_id), Some(cap_node));
    let geom = BrushSliderGeometry::compute(rect, axis, tile_style, slider_style, BrushSliderMount::Tile);
    let thumb_tx = ctx.slider_thumb(&slider_id, geom.thumb_offset(fill));
    let bookmarks = slider_bookmarks_for(&ctx.snapshot.settings.settings, brush.brush.preset, binding, value);
    BrushWedgeSlider {
        binding, geom, tile_style,
        value_text: value_only.as_str(), unit: numeric.unit.as_str(), title: title.as_ref(),
        bookmarks: &bookmarks, thumb_transform: thumb_tx, state, cap_state,
    }
    .paint(&mut ctx.paint, ctx.theme);
    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    ctx.bind_slider(slider_id, thumb_tx, geom.travel_rect, geom.vertical, Some(geom.track_rect), geom.track_rect, &numeric, value);
    if !geom.cap_rect.is_empty() && let Some(view) = view {
        bind_toolbar_tile(ctx, ctx.panel, geom.cap_rect, tile_id, view);
    }
    (value, geom.thumb_rect_at(fill), bookmarks.iter().any(|b| b.selected))
}

pub(crate) const BRUSH_PREVIEW_KEY: u64 = 0xa97b_4b21;

#[allow(clippy::too_many_arguments)]
fn paint_preview_overlay(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, control: ToolbarControl,
    bookmarked: bool, tile_style: layer_ui::TileStyle, axis: Axis,
    value: f32, handle_rect: Rect, strip_rect: Rect, opener: Rect, generation: u64,
) {
    let stamp = ctx.shared.toolbar_stamp.map(|(id, w, h, extent, _)| {
        let camera = &ctx.snapshot.camera;
        let scale = (camera.viewport[0] as f32 / ctx.viewport[0]).max(f32::EPSILON);
        (id, w, h, extent, camera.zoom / scale)
    });
    ctx.output.requested_toolbar_stamp = true;
    let bm_key = hash_key((9u8, tile_id));
    let bm_state = ctx.interaction_for_action(bm_key, None);
    let vp = Rect::from_size(ctx.viewport);
    ctx.with_overlay(|ctx| {
        if let Some(pl) = paint_brush_slider_preview(&mut ctx.paint, ctx.theme, &BrushSliderPreviewSpec {
            control, tile_style, axis, value, handle_rect, strip_rect, viewport: vp,
            stamp_texture: stamp, bookmarked,
            bookmark_state: bm_state, localizer: &ctx.snapshot.settings.localization,
        }) {
            ctx.paint.record_damage(strip_rect);
            ctx.paint.record_damage(pl.card_rect);
            ctx.output.panel_transient = Some(ctk_scene::NonmodalTransient { generation, opener, bounds: ctk_scene::PopupOutline::rectangular(pl.card_rect) });
            ctx.push_part_raw_cursor(pl.card_rect, CursorIcon::Default, None,
                PanelPart::Local { key: BRUSH_PREVIEW_KEY });
            let label = ctx.snapshot.settings.localization.text(if bookmarked {
                MessageId::WORKSPACE_TOOLBAR_REMOVE_BOOKMARK
            } else { MessageId::WORKSPACE_TOOLBAR_BOOKMARK_VALUE });
            bind_panel_button(ctx, pl.bookmark_rect, bm_key, UiAction::ToggleSliderBookmark { control },
                label.as_ref(), PanelButtonOptions { author_id: Some("slider-bookmark"), ..Default::default() });
        }
    });
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk::{MouseButton, PointerEvent};
    use layer_ui::{CommandId, Localizer, Platform, UiChange, UiLanguage, UiSession, UiSnapshot, regions};

    use super::*;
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
                assert_eq!(node.label(), Some(tile.choice.label.as_str()));
                assert_eq!(node.state_description() == Some("Selected"), tile.choice.selected);
                assert!(node.supports_action(accesskit::Action::Click));
                if command == Some(CommandId::Pen) && tile.choice.selected {
                    host.pointer_hover(Some([bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5]), 100);
                    host.tick_timers(host.next_timer_ns().expect("toolbar tooltip timer"));
                    assert!(matches!(&host.active_tooltip_popup().expect("mounted tooltip").kind,
                        ctk::PopupKind::Tooltip { text } if *text == tile.tooltip));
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
                DrawCmd::QuadSdf { rect, transform, .. } if *transform == tx => Some([rect.width, rect.height]),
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
            assert!(matches!(&host.active_tooltip_popup().unwrap().kind, ctk::PopupKind::Tooltip { text } if text == label));
            for (phase, time) in [(PointerPhase::Down, 2_000_000_000), (PointerPhase::Up, 2_000_000_001)] {
                let update = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, time));
                assert!(update.ui_actions().next().is_none(), "cap sent a brush edit or tile command");
                assert_eq!(host.has_pointer_capture(), phase == PointerPhase::Down);
            }
            assert!(host.build_scene(vp, 1., Some(false), 2_000_000_002).panels.requested_toolbar_stamp);
            let expected = session.context_menu(layer_ui::ContextTarget::Tile { panel, tile: tile_id }).unwrap();
            let check_menu = |host: &WorkspaceHost| {
                let menu = host.active_menu_popup().expect("slider context menu");
                assert!(menu.items.iter().map(|i| (&i.label, i.selected, &i.action))
                    .eq(expected.sections.iter().flatten().map(|i| (&i.label, i.selected, &i.action))));
            };
            for position in [pos, [pos[0], track.y + track.height * 0.5]] {
                let event = ctk::SecondaryClickEvent { source: ctk::PointerSource::Mouse { button: MouseButton::Secondary },
                    pos: position, modifiers: Default::default(), now_ns: 2_000_000_003 };
                assert!(host.secondary_click_for_scene(event, 0, None).popup_changed);
                check_menu(&host);
                assert!(host.close_menu_popup());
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
                enabled: true, disabled_reason: None, label: "A".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionNew },
                tap_action: None, selected: true, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: false, disabled_reason: None, label: "B".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionAdd },
                tap_action: None, selected: false, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, label: "C".into(), icon: "",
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
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let snap = UiSnapshot::from_state(session.state(), UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() }, 0);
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
        assert_eq!(session.state().brush.diameter, 32.0);
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 101);
        assert!(painted.panels.requested_toolbar_stamp);
        let thumb_position = |frame: &crate::BuiltScene| frame.scene.transforms.get(thumb).unwrap().translation;
        let fill = resolve_slider_fill_and_text(&numeric, 32.0).0;
        assert_eq!(thumb_position(&painted), ctk::widget::slider::slider_thumb_offset(track, vertical, fill).map(f32::trunc));
        let move_pos = if vertical { [pos[0], pos[1] - track.height * 0.2] }
            else { [pos[0] + track.width * 0.2, pos[1]] };
        let movement = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, move_pos, [1440.0, 900.0], 101));
        assert!(movement.needs_rebuild);
        let value = host.optimistic_slider(&slider_id).unwrap();
        assert!(value > 32.0);
        let live = host.build_scene([1440.0, 900.0], 1.0, Some(true), 101);
        assert_eq!(thumb_position(&live), ctk::widget::slider::slider_thumb_offset(track, vertical,
            resolve_slider_fill_and_text(&numeric, value).0).map(f32::trunc));
        assert_ne!(thumb_position(&painted), thumb_position(&live));
        for action in movement.into_ui_actions() { session.dispatch(action).unwrap(); }
        host.set_toolbar_stamp(Some((77_777, 128, 128, value, 1.0)));
        let painted = host.build_scene([1440.0, 900.0], 1.0, Some(true), 102);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_777, .. }
        )));
        let escape = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 103);
        assert!(escape.consumed && escape.ui_actions().next().is_none() && host.has_pointer_capture());
        assert_eq!(session.state().brush.diameter, value);
        assert!(host.build_scene([1440.0, 900.0], 1.0, Some(true), 104).scene.hit_regions.1.is_none());
        let release = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, move_pos, [1440.0, 900.0], 105));
        for action in release.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, value);
        assert!(!host.has_pointer_capture());

        let pen = host.pen_event_with_tool(8, ContactPhase::Down, pos, [1440.0, 900.0], 1_000_000);
        for action in pen.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        let held = host.tick_timers(601_000_000);
        assert!(held.ui_actions().next().is_none());
        assert!(host.has_pointer_capture(), "stationary pen grip must retain slider capture");
        let pen_up = host.pen_event_with_tool(8, ContactPhase::Up, pos, [1440.0, 900.0], 611_000_000);
        for action in pen_up.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        let transient = host.build_scene([1440.0, 900.0], 1.0, Some(true), 612_000_000);
        assert!(transient.panels.requested_toolbar_stamp);
        let canvas = [720.0, 450.0];
        assert!(!host.latest_layout().hits.iter().any(|(r, _)| r.contains(canvas)));
        assert!(!transient.scene.hit_regions.opaque_at(canvas), "nonmodal preview must not steal canvas");
        let receipt = transient.scene.hit_regions.1.expect("nonmodal transient receipt");
        assert!(!receipt.contains(canvas));
        assert!(host.dismiss_panel_transient(receipt.generation));
        assert!(!host.dismiss_panel_transient(receipt.generation));
        let settled = host.build_scene([1440.0, 900.0], 1.0, Some(true), 614_000_000);
        assert!(!settled.panels.requested_toolbar_stamp);
        assert!(!settled.scene.hit_regions.opaque_at(canvas));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], 615_000_000));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 900.0], 616_000_000));
        let reopened = host.build_scene([1440.0, 900.0], 1.0, Some(true), 616_000_001);
        assert_ne!(reopened.scene.hit_regions.1.unwrap().generation, receipt.generation);
        assert!(!host.dismiss_panel_transient(receipt.generation), "old presented receipt cannot dismiss a new popup");
        let escape = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, 617_000_000);
        assert!(escape.consumed && escape.needs_rebuild);
        assert!(!host.build_scene([1440.0, 900.0], 1.0, Some(true), 618_000_000).panels.requested_toolbar_stamp);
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
        let cap_tile = session.state().workspace.layout.panel(panel).unwrap().tiles()[0].id;
        session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetSliderStyle {
            panel, tile: cap_tile, style: layer_ui::ToolbarSliderStyle { show_value: true, expand: false },
        } }).unwrap();
        session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        let snapshot = |session: &UiSession<TestRenderer>| Arc::new(UiSnapshot::from_state(
            session.state(), UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        ));
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let vp = [1440.0, 900.0];
        host.update_snapshot(snapshot(&session), 1);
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
        assert!(host.build_scene(vp, 1.0, Some(false), 11).panels.requested_toolbar_stamp);
        let tile = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts.with_panel(*hit, |p, part|
            (p == panel && matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Color, .. })).then_some(*r)
        ).flatten()).unwrap();
        let press = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [tile.x + tile.width * 0.5, tile.y + tile.height * 0.5], vp, 12));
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
        for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 32.0);
        host.update_snapshot(snapshot(&session), 101);
        host.set_toolbar_stamp(Some((77_778, 128, 128, 32.0, 1.0)));
        host.build_scene(vp, 1.0, Some(false), 101);
        let card = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts.with_panel(*hit, |p, part|
            (p == panel && matches!(part, PanelPart::Local { key: BRUSH_PREVIEW_KEY })).then_some(*r)
        ).flatten()).expect("mounted popup card");
        assert!(card.y > track.max_y(), "preview must extend beyond the toolbar strip");
        let moved = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [pos[0] + track.width * 0.2, pos[1]], vp, 200));
        for action in moved.into_ui_actions() { session.dispatch(action).unwrap(); }
        let size = session.state().brush.diameter;
        assert!(size > 32.0);
        host.update_snapshot(snapshot(&session), 201);
        host.set_toolbar_stamp(Some((77_779, 128, 128, size, 1.0)));
        let painted = host.build_scene(vp, 1.0, Some(false), 201);
        assert!(painted.panels.requested_toolbar_stamp);
        assert!(painted.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd, ctk_scene::DrawCmd::Image { texture_id: 77_779, .. }
        )));
        let escape = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default(),
        }, 202);
        assert!(escape.consumed && escape.ui_actions().next().is_none() && host.has_pointer_capture());
        assert_eq!(session.state().brush.diameter, size);
        let cancel = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, pos, vp, 203));
        for action in cancel.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert_eq!(session.state().brush.diameter, 18.0);
        assert!(!host.has_pointer_capture());

        host.update_snapshot(snapshot(&session), 203);
        host.build_scene(vp, 1.0, Some(false), 203);
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, 204));
        for action in down.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(host.has_pointer_capture());
        let previous = session.state().toolbar_context();
        session.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
        assert_ne!(session.state().toolbar_context(), previous);
        let new_diameter = session.state().brush.diameter;
        host.update_snapshot(snapshot(&session), 205);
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
        assert!(s.state().tool_options().iter().any(|o| matches!(o, ToolOption::Range { .. })));

        let mut base_snap = UiSnapshot::from_state(
            s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0,
        );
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
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.x + 12.0, hy], [1440.0, 900.0], 10));
        let h_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.35, hy], [1440.0, 900.0], 11));
        assert!(h_lo.ui_actions().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_lower")));

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [h_rect.max_x() - 12.0, hy], [1440.0, 900.0], 12));
        let h_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [h_rect.x + h_rect.width * 0.72, hy], [1440.0, 900.0], 13));
        assert!(h_hi.ui_actions().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_upper")));

        let (v_rect, v_ids) = find_range(&host, Panel::Toolbar, true);
        assert_eq!(v_ids, [SliderId::ToolSetting("tonal_lower"), SliderId::ToolSetting("tonal_upper")]);
        let vx = v_rect.x + v_rect.width * 0.5;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.max_y() - 8.0], [1440.0, 900.0], 20));
        let v_lo = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.65], [1440.0, 900.0], 21));
        assert!(v_lo.ui_actions().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_lower")));

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [vx, v_rect.y + 8.0], [1440.0, 900.0], 22));
        let v_hi = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [vx, v_rect.y + v_rect.height * 0.30], [1440.0, 900.0], 23));
        assert!(v_hi.ui_actions().any(|a| matches!(a, UiAction::ToolSettingContact { id, phase: ContactPhase::Up, value: Some(_) } if id == "tonal_upper")));

        host.build_scene([1440.0, 900.0], 1.0, Some(true), 24);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        for (panel, ids) in [(Panel::Commands, h_ids), (Panel::Toolbar, v_ids)] {
            for (id, name) in ids.into_iter().zip(["tonal_lower", "tonal_upper"]) {
                let outcome = host.apply_accessibility_action(accesskit::ActionRequest {
                    action: accesskit::Action::Increment, target_tree: accesskit::TreeId::ROOT,
                    target_node: crate::a11y::slider_input_node_id(panel, &id), data: None,
                }, 25);
                assert!(outcome.ui_actions().any(|a| matches!(a, UiAction::SetToolSetting { id, .. } if id == name)));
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
