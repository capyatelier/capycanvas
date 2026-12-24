use ctk::{Interaction, hash_key};
use ctk_scene::Rect;
use layer_ui::{ColorSlot, ContextMenu, ContextMenuItem, CustomizationAction, PanelControl, UiAction};
use layer_ui_kit::components::charts::{BrushSizeGrid, paint_palette_swatch_tile, paint_size_preset_tile_flat};
use layer_ui_kit::components::panel_configuration::{ConfigurationField, PanelConfiguration, PanelConfigurationLayout, PresentedExpansion};

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{PanelButtonOptions, bind_panel_button, paint_context_menu_button};
use crate::SliderId;

pub(crate) fn paint(ctx: &mut PanelContentContext<'_>, presented: &PresentedExpansion, area: Rect) {
    let view = &presented.1;
    let config = PanelConfiguration::of(view);
    let layout = config.measured_layout(ctx.theme, area);
    ctx.with_scroll(area, layout.height, |ctx, _| paint_content(ctx, presented, &config, &layout));
}

fn paint_content(ctx: &mut PanelContentContext<'_>, (_, view): &PresentedExpansion, config: &PanelConfiguration<'_>, layout: &PanelConfigurationLayout) {
    config.paint_frame(&mut ctx.paint, ctx.theme, layout);
    ctx.record(ElementKind::TextRun, layout.title, Some(config.title));
    for (((control, (label, on, field, _)), rect), field_rect) in view.controls.iter().zip(&config.checks).zip(&layout.checks).zip(&layout.fields) {
        let key = hash_key(("panel-visible", format!("{:?}", control.control)));
        let state = ctx.action_state(key, true);
        PanelConfiguration::paint_check(&mut ctx.paint, ctx.theme, *rect, label, *on, state);
        ctx.record(ElementKind::Toggle, *rect, Some(label));
        let action = UiAction::Customize { action: CustomizationAction::SetControlVisible { panel: view.id, control: control.control, visible: !on } };
        bind_panel_button(ctx, *rect, key, action, label, PanelButtonOptions {
            role: accesskit::Role::CheckBox, author_id: Some(&format!("panel-visible-{:?}", control.control)), toggled: Some(*on), ..Default::default()
        });
        if let (Some(field), Some(field_rect)) = (field, field_rect) {
            let group = accesskit::NodeId(hash_key(("configure", view.id, control.control)));
            ctx.declare_scrolled(None, group, *field_rect, || ctk::a11y::container_node(accesskit::Role::Group, format!("configure-{:?}-{:?}", view.id, control.control),
                *label, ctk::a11y::ak_rect(*field_rect), Vec::new()));
            let parent = std::mem::replace(&mut ctx.a11y_parent, group);
            paint_field(ctx, control, *field, label, *field_rect, &layout.commands);
            ctx.a11y_parent = parent;
        }
    }
    let items = view.toolbar_options.iter().map(|section| section.iter().filter_map(|item| item.action.as_ref()));
    for (s, ((actions, options), rows)) in items.zip(&config.sections).zip(&layout.options).enumerate() {
        for (i, ((action, option), rect)) in actions.zip(options).zip(rows).enumerate() {
            let key = hash_key(("configure-option", s, i));
            let state = ctx.action_state(key, option.enabled);
            PanelConfiguration::paint_option(&mut ctx.paint, ctx.theme, *rect, option, state);
            ctx.record(if option.selected.is_some() { ElementKind::Toggle } else { ElementKind::Button }, *rect, Some(option.label));
            let role = if option.selected.is_some() { accesskit::Role::RadioButton } else { accesskit::Role::Button };
            bind_panel_button(ctx, *rect, key, action.clone(), option.label, PanelButtonOptions {
                role, enabled: option.enabled, toggled: option.selected, ..Default::default()
            });
        }
    }
}

fn paint_field(ctx: &mut PanelContentContext<'_>, view: &layer_ui::PanelControlView, field: ConfigurationField, label: &str, rect: Rect, cells: &[Rect]) {
    let control = view.control;
    let snapshot = ctx.snapshot;
    let key = |part: u64| hash_key(("configure-field", control, part));
    match field {
        ConfigurationField::Slider => {
            let (numeric, value) = match control {
                PanelControl::LayerOpacity => {
                    let Some(layer) = snapshot.document.layers.iter().find(|layer| layer.editing) else { return };
                    (layer_ui::NumericControl::percent(), layer.opacity)
                }
                _ => {
                    let Some(setting) = snapshot.brush.setting(if control == PanelControl::BrushOpacity { "opacity" } else { "size" }) else { return };
                    (setting.numeric.clone(), setting.value)
                }
            };
            ctx.numeric_slider(SliderId::Configuration(control), label, &numeric, value, rect, true);
        }
        ConfigurationField::Color => {
            let swatch = rect;
            let state = ctx.action_state(key(0), true);
            let (headroom, rendition) = crate::panels::color::snapshot_color_display(snapshot, ctx.optimistic_sdr);
            let color = layer_ui_kit::theme::linear_srgb_from_rgb_color(snapshot.brush.colors.foreground);
            ctx.with_inventory(|paint, theme, record| {
                paint_palette_swatch_tile(paint, theme, swatch, Some(color), headroom, rendition, false, state);
                record(crate::inventory::ElementKind::Button, swatch, Some(label));
            });
            bind_panel_button(ctx, swatch, key(0), UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }, label, PanelButtonOptions::default());
        }
        ConfigurationField::Menu => {
            let l = &snapshot.settings.localization;
            let items: Vec<(String, UiAction, bool)> = if control == PanelControl::Layers {
                snapshot.document.layers.iter().map(|layer| (layer.label.clone(), UiAction::SelectLayer { id: layer.id }, layer.editing)).collect()
            } else {
                layer_ui::brush_catalog_localized(l).map(|brush| (brush.label.to_string(), UiAction::SelectBrush { id: brush.id }, brush.id == snapshot.brush.brush.preset)).collect()
            };
            let current = items.iter().find(|(.., selected)| *selected).map_or_else(String::new, |(name, ..)| name.clone());
            let menu = ContextMenu { title: label.to_owned(), sections: vec![items.into_iter().map(|(name, action, selected)| ContextMenuItem::command(name, action).radio(selected)).collect()] };
            paint_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::ChoiceField, None, &current, key(0), Some(menu));
        }
        ConfigurationField::SizePresets => {
            let grid = BrushSizeGrid::new(rect.width, false, true, &ctx.theme.metrics);
            let brush = &snapshot.brush;
            let current = layer_ui::ToolbarNumericBinding::BrushSize
                .bound_setting(&brush.tool_settings)
                .map_or(brush.brush.diameter, |s| s.value);
            for (index, preset, tile) in grid.visible(rect, 0.0) {
                let selected = (current - preset.value).abs() < super::sizes::POLICY_PRESET_MATCH_EPSILON;
                let state = ctx.action_state(key(1 + index as u64), true).with(Interaction::SELECTED, selected);
                let name = preset.label.as_str();
                ctx.with_inventory(|paint, theme, record| {
                    paint_size_preset_tile_flat(paint, theme, tile, preset.preview_diameter, name, selected, state);
                    record(crate::inventory::ElementKind::Button, tile, Some(name));
                });
                bind_panel_button(ctx, tile, key(1 + index as u64), UiAction::SetBrushSize { value: preset.value }, &format!("{name} px"), PanelButtonOptions::default());
            }
        }
        ConfigurationField::Commands => {
            for (index, (&(command, _), &cell)) in view.commands.iter().zip(cells).enumerate() {
                let Some(state) = snapshot.commands.iter().find(|state| state.id == command) else { continue };
                let interaction = ctx.action_state(key(100 + index as u64), state.enabled);
                ctx.with_inventory(|paint, theme, record| {
                    PanelConfiguration::paint_command(paint, theme, cell, &state.label, interaction);
                    record(crate::inventory::ElementKind::Button, cell, Some(&state.label));
                });
                bind_panel_button(ctx, cell, key(100 + index as u64), UiAction::Invoke { command }, &state.label, PanelButtonOptions { enabled: state.enabled, ..Default::default() });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use layer_ui::{CustomizationAction, Panel, Platform, UiAction, WorkspacePreset};
    use layer_ui_kit::CapyTheme;

    use layer_ui_kit::components::panel_configuration::ExpansionMotion;
    use crate::tests::{snap_from, test_session_with_preset};

    #[test]
    fn the_configuration_column_opens_and_closes_over_the_panel_expansion_time_and_snaps_with_reduced_motion() {
        const FRAME: u64 = 20_000_000;
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let closed = snap_from(&mut session, None, 1);
        session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Layers } }).unwrap();
        let open = snap_from(&mut session, Some(&closed), 2);
        let layout = &open.layout.workspace.layout;
        let (theme, viewport) = (CapyTheme::light_default(), [1440.0, 900.0]);
        let docked = layout.expanded_panel(viewport, Panel::Layers, [0.0; 2], 0.0).unwrap().bounds.width;
        let mut motion = ExpansionMotion::default();
        let widths = |motion: &ExpansionMotion, start: u64| (0..=12).map(|frame| motion.presented(layout, &theme, viewport, start + frame * FRAME)
            .map_or(docked, |(expansion, _)| expansion.bounds.width)).collect::<Vec<_>>();
        motion.sync(open.panel_configuration.as_ref(), layout, 0, false);
        let opening = widths(&motion, 0);
        assert_eq!(opening[0], docked);
        assert!(opening.windows(2).all(|w| w[1] >= w[0]) && opening[12] > docked + 100.0, "opening grows to the configuration column: {opening:?}");
        assert!(motion.settle(12 * FRAME) && !motion.moving());
        motion.sync(closed.panel_configuration.as_ref(), layout, 13 * FRAME, false);
        let closing = widths(&motion, 13 * FRAME);
        assert_eq!(closing[0], opening[12]);
        assert!(closing.windows(2).all(|w| w[1] <= w[0]) && closing[12] == docked, "closing shrinks back to the dock: {closing:?}");
        assert!(motion.settle(26 * FRAME) && motion.presented(layout, &theme, viewport, 26 * FRAME).is_none());
        motion.sync(open.panel_configuration.as_ref(), layout, 27 * FRAME, true);
        assert!(!motion.moving() && widths(&motion, 27 * FRAME)[0] == opening[12], "reduced motion opens at once");
    }

    #[test]
    fn configuration_sliders_follow_pointer_move_and_release() {
        use ctk::{MouseButton, PointerEvent, PointerPhase};
        use layer_ui::PanelControl;
        use crate::{SliderId, WorkspaceHost, panels::PanelPart, tests::{OutcomeActions, apply_host_measurements}};

        let vp = [1600.0, 1000.0];
        let mut session = test_session_with_preset(Platform::Gtk, [1600, 1000], WorkspacePreset::Illustrator);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_reduced_motion(true);
        let mut rev = 1u64;
        for (panel, control) in [
            (Panel::Brushes, PanelControl::BrushSize),
            (Panel::Brushes, PanelControl::BrushOpacity),
            (Panel::Layers, PanelControl::LayerOpacity),
        ] {
            session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel } }).unwrap();
            rev += 1;
            let snap = apply_host_measurements(&mut session, vp, 1.0, rev);
            host.update_snapshot(snap, rev * 10_000_000);
            let _ = host.build_scene(vp, 1.0, Some(false), rev * 10_000_000);
            let track = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h)? {
                (p, PanelPart::Slider { id, track_offset, .. }) if p == panel && id == SliderId::Configuration(control) => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).expect("configuration slider mounted");
            let y = track.y + track.height * 0.5;
            let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [track.x + track.width * 0.2, y], vp, 1));
            let moved = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [track.x + track.width * 0.72, y], vp, 2));
            let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [track.x + track.width * 0.72, y], vp, 3));
            let mut down_val = None;
            let mut end_val = None;
            for (is_down, out) in [(true, down), (false, moved), (false, up)] {
                for a in out.into_ui_actions() {
                    let _ = session.dispatch(a);
                }
                let val = match control {
                    PanelControl::BrushSize => session.state().tool_settings.iter().find(|s| s.id == "size").unwrap().value,
                    PanelControl::BrushOpacity => session.state().tool_settings.iter().find(|s| s.id == "opacity").unwrap().value,
                    PanelControl::LayerOpacity => session.state().layers.iter().find(|l| l.editing).unwrap().opacity,
                    _ => unreachable!(),
                };
                if is_down { down_val = Some(val); } else { end_val = Some(val); }
            }
            assert!(!host.has_pointer_capture(), "{control:?}: capture must release on Up");
            assert!(end_val.unwrap() > down_val.unwrap() + 0.05, "{control:?}: drag did not advance past Down ({down_val:?} -> {end_val:?})");
        }
    }
}
