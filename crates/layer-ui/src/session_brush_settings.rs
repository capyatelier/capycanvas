use std::sync::Arc;

use super::*;
use crate::brush_settings::{self, BrushSettingsAction, BrushSettingsInput, BrushSettingsSession};
use crate::tool_settings::words;
use crate::paper_library::BrushAssetKind;

fn floating_brush_settings_scale(narrow: bool, phone: bool, scale: DrawerScale) -> Option<f32> {
    match (phone, narrow) {
        (true, _) => Some(crate::PhoneLayout::drawer_scale().factor()),
        (false, true) => None,
        (false, false) => Some(scale.factor()),
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn brush_settings_action(&mut self, action: BrushSettingsAction) -> GateResult<UiChange> {
        use BrushSettingsAction::{BeginRename, CancelRename, Close, EditPenCurve, More, Open, OpenPenInput, PointTilt, Search, Section, TogglePenInput};
        let refresh = matches!(action, Open | Close | Section { .. } | More { .. } | Search { .. } | BeginRename | CancelRename | OpenPenInput { .. } | EditPenCurve { .. } | TogglePenInput { .. } | PointTilt { .. }
            | BrushSettingsAction::Pictures { .. } | BrushSettingsAction::PictureGroup { .. } | BrushSettingsAction::Duplicate | BrushSettingsAction::SaveAsNew);
        let touches_panel = !matches!(
            action,
            Close
                | BrushSettingsAction::PadSize { .. }
                | BrushSettingsAction::Measure { .. }
                | BrushSettingsAction::Focus { focused: false }
        );
        let mut extra_regions = 0;
        match action {
            BrushSettingsAction::Open => {
                if !self.brush_editable() {
                    return Err(self.localization().text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH).to_string().into());
                }
                let preset = self.state.brush.preset;
                let resolved = &self.state.library_faces.resolved;
                let set = resolved
                    .set_of(preset)
                    .unwrap_or_else(|| crate::brush_library::SetKey::Builtin(tools::group(self.state.brush.base)));
                let tool = crate::brush_library::library_tool(self.state.library_faces.brush_memory_tool(preset, self.state.brush.tool));
                let family = self.state.library_faces.brush_family(preset, self.state.brush.tool);
                let was_open = self.brush_settings.is_some();
                if !was_open {
                    self.controls.bump_brush_settings_serial();
                    extra_regions |= self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
                }
                let was_brush_drawer = self.state.customization.drawer.as_ref().is_some_and(ContentDrawer::is_brush);
                let session = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                session.settled = None;
                let anchored = session.anchored && was_brush_drawer;
                session.anchored = anchored;
                if !was_brush_drawer {
                    session.picker = None;
                }
                if !was_open || !was_brush_drawer {
                    session.browsing_tool = tool;
                    session.family = family;
                    session.source = crate::brush_library::LibrarySource::Set { set };
                    session.search_return_source = None;
                }
                session.page = crate::brush_library::LibraryPage::Brush;
                session.focused = true;
                session.undo_focus = true;
                self.brush_history.seed(preset, &self.tools.values(preset));
                let dismiss_drawer = self.phone_layout().is_some()
                    || self.state.customization.drawer.as_ref().is_some_and(ContentDrawer::is_picker);
                if self.phone_layout().is_some() {
                    let keep = if anchored {
                        Some(crate::PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet))
                    } else {
                        Some(crate::PhoneSheetKind::BrushSettings)
                    };
                    extra_regions |= self.close_phone_sheets_except(keep);
                } else if !anchored && dismiss_drawer && self.state.customization.drawer.take().is_some() {
                    extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                }
                self.refresh_commands();
                extra_regions |= crate::regions::COMMANDS;
            }
            BrushSettingsAction::Close => {
                extra_regions |= self.retire_controls(control_offers::RetireEnd::Finish, Self::holds_brush_editor)?.regions;
                let was_anchored = self.brush_settings.as_ref().is_some_and(|s| s.anchored);
                self.brush_settings = None;
                extra_regions |= self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
                if was_anchored && self.state.customization.drawer.as_ref().is_some_and(|d| d.is_picker()) {
                    self.state.customization.drawer = None;
                    extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                }
                self.refresh_commands();
                extra_regions |= crate::regions::COMMANDS;
            }
            BrushSettingsAction::Section { section } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.section = section;
                session.settled = None;
                session.query.clear();
            }
            BrushSettingsAction::More { section, fold } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                match session.more.iter().position(|open| *open == (section, fold)) {
                    Some(index) => { session.more.remove(index); }
                    None => session.more.push((section, fold)),
                }
            }
            BrushSettingsAction::PointTilt { tilt } => {
                if tilt >= tool_settings::POINT_TILTS.len() { return Err("A pencil point has three tilts".into()); }
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.point_tilt = tilt;
            }
            BrushSettingsAction::Search { query } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                if session.pictures.open.is_some() { session.pictures = Default::default(); }
                session.query = query;
            }
            BrushSettingsAction::PadSize { size, scale, text } => {
                if !size.into_iter().chain([scale]).all(|value| value.is_finite() && value > 0.) || !text.as_flattened().iter().all(|value| value.is_finite()) {
                    return Err("The pad has no size".into());
                }
                self.brush_pad = Some(crate::toolbar_preview::PadGeometry { size, scale, text });
            }
            BrushSettingsAction::Measure { extent, viewport } => {
                if self.brush_settings.as_ref().is_none_or(|s| s.anchored) {
                    return Ok(UiChange::default());
                }
                if viewport.iter().chain(&extent).any(|v| !v.is_finite()) || viewport[0] <= 0. || viewport[1] <= 0. {
                    return Ok(UiChange::default());
                }
                let library_open = self.brush_settings.as_ref().is_some_and(|s| s.page == crate::brush_library::LibraryPage::Library);
                let available = library_open || self.brush_editable();
                let (bounds, narrow, phone) = self.compute_brush_settings_bounds(extent, viewport, available);
                let session = self.brush_settings.as_mut().unwrap();
                let changed_layout = session.frame.bounds != Some(bounds) || session.narrow != narrow || session.phone != phone;
                session.frame.place(bounds);
                session.last_viewport = Some(viewport);
                if !available && extent[1] > 0. {
                    session.collapsed_height = Some(extent[1]);
                }
                session.narrow = narrow;
                session.phone = phone;
                if let Some(view) = self.state.brush_settings.as_mut() {
                    view.bounds = bounds;
                    view.narrow = narrow;
                    view.phone = phone;
                    view.pad_hint = brush_settings::pad_hint(bounds, Some(viewport), phone, &self.state.localization);
                    view.tile_scale = floating_brush_settings_scale(narrow, phone, DrawerScale::floating_panel(viewport));
                }
                return Ok(if changed_layout {
                    self.changed(crate::regions::BRUSH, false)
                } else {
                    UiChange::default()
                });
            }
            BrushSettingsAction::Drag { phase, position, viewport } => {
                if self.brush_settings.as_ref().is_none_or(|s| s.anchored) {
                    return Ok(UiChange::default());
                }
                if position.iter().chain(&viewport).any(|v| !v.is_finite()) || viewport[0] <= 0. || viewport[1] <= 0. {
                    return Ok(UiChange::default());
                }
                if self.phone_layout().is_some() {
                    return Ok(UiChange::default());
                }
                let area = self.brush_settings_drag_area(viewport);
                let committed = {
                    let session = self.brush_settings.as_mut().unwrap();
                    session.last_viewport = Some(viewport);
                    session.focused = true;
                    session.undo_focus = true;
                    session.frame.drag(phase, position, area).map(|b| [b.x.round(), b.y.round()])
                };
                if let Some(bounds) = self.brush_settings.as_ref().and_then(|s| s.frame.bounds)
                    && let Some(view) = self.state.brush_settings.as_mut()
                {
                    view.bounds = bounds;
                    view.pad_hint = brush_settings::pad_hint(bounds, Some(viewport), false, &self.state.localization);
                }
                if let Some(pos) = committed
                    && self.state.workspace.layout.brush_settings_position != Some(pos)
                {
                    let before = self.state.workspace.snapshot();
                    self.mutate_session(|m| {
                        m.workspace.layout.brush_settings_position = Some(pos);
                        m.workspace_history.record(before, m.workspace);
                    })?;
                    self.refresh_commands();
                    return Ok(self.changed(crate::regions::BRUSH | crate::regions::LAYOUT | crate::regions::COMMANDS, false));
                }
                return Ok(self.changed(crate::regions::BRUSH, false));
            }
            BrushSettingsAction::Focus { focused } => {
                if let Some(session) = self.brush_settings.as_mut() {
                    session.focused = focused;
                    if focused {
                        session.undo_focus = true;
                    }
                }
                return Ok(UiChange::default());
            }
            BrushSettingsAction::ResetSetting { id } => {
                if brush_settings::special_setting_default(&id).is_some() {
                    return Ok(self.dispatch(UiAction::ResetToolSetting { id })?);
                }
                self.check_session_gate()?;
                let preset = self.state.brush.preset;
                if id == "secondary_color" {
                    if self.try_mutate_session(|m| m.tools.reset_color(preset, &id))? {
                        self.select_brush_preserving_use(preset)?;
                        self.on_live_brush_secondary_color_edited();
                    }
                } else if let Some((target, order)) = brush_settings::TipTarget::for_setting(&id) {
                    if !order {
                        if self.mutate_session(|m| m.tools.reset_tip(preset, target))? {
                            self.brush_history.break_coalescing();
                            self.select_brush_preserving_use(preset)?;
                            self.on_live_brush_tip_edited(target);
                        }
                    } else if let tip @ brush_settings::SavedBrushTip::Images { .. } = self.tools.tip_of(preset, target)? {
                        let order = self.tools.type_tip(preset, target)?.order().unwrap_or_default();
                        self.try_mutate_session(|m| m.tools.set_tip(preset, target, tip.in_order(order)))?;
                        self.brush_history.break_coalescing();
                        self.select_brush_preserving_use(preset)?;
                        self.on_live_brush_tip_edited(target);
                    }
                } else if let Some(target) = [TipTarget::Primary, TipTarget::Second].into_iter().find(|target| id == target.texture_id()) {
                    if self.mutate_session(|m| m.tools.reset_texture(preset, target))? {
                        self.brush_history.break_coalescing();
                        self.select_brush_preserving_use(preset)?;
                        self.on_live_brush_texture_edited(target);
                    }
                } else if let Some(target) = brush_settings::PictureColorTarget::for_setting(&id) {
                    self.reset_picture_colors(preset, target)?;
                } else if id == "brush_type" {
                    if self.try_mutate_session(|m| m.tools.reset_brush_type(preset))? {
                        self.brush_history.break_coalescing();
                        self.finish_brush_definition_edit(preset)?;
                    }
                } else {
                    let raw_id = id.as_str();
                    let id = if raw_id == tool_settings::THINNEST_LINE { tool_settings::SIZE_BY_PRESSURE } else { raw_id };
                    let (mut edits, mut curve_keys) = self.setting_reset(preset, id)?;
                    let other = self.linked_tip(id);
                    if let Some(other) = other {
                        let (more, keys) = self.setting_reset(preset, other)?;
                        edits.extend(more);
                        curve_keys.extend(keys);
                    }
                    let curves_reset = self.mutate_session(|m| curve_keys.iter().fold(false, |reset, &key| m.tools.reset_curve(preset, key) | reset))?;
                    if let Some(session) = self.brush_settings.as_mut()
                        && session.curve_drag.as_ref().is_some_and(|drag| drag.preset == preset && curve_keys.contains(&drag.key))
                    {
                        session.curve_drag = None;
                        session.curve_epoch = session.curve_epoch.wrapping_add(1);
                    }
                    if curves_reset {
                        self.brush_history.break_coalescing();
                        if edits.is_empty() { self.select_brush_preserving_use(preset)?; }
                    }
                    let mut drawn_default = Vec::new();
                    for target in [Some(id), other].into_iter().flatten() {
                        let d = tool_settings::value(&self.tools.defaults_of(preset, target, layer_core::color::RgbSpace::Srgb)?, target);
                        if let Some(d) = d.filter(|d| !edits.iter().any(|(e, _)| e == target) && (self.live_edit_requested_value(target).is_some_and(|c| c != *d) || self.live_edit_varies_tip(target))) { drawn_default.push((target.to_owned(), d)); }
                    }
                    self.edit_brush_with_curve_reset(
                        edits.iter().map(|(id, value)| (id.as_str(), *value)),
                        if curves_reset { curve_keys } else { Vec::new() },
                        drawn_default,
                        Some((raw_id, self.reset_setting_places_and_start(raw_id, self.controls.acting).0)),
                    )?;
                }
                self.observe_brush_values(preset);
            }
            BrushSettingsAction::Undo | BrushSettingsAction::Redo => {
                if self.brush_settings.is_none() {
                    return Err("Brush Settings is closed".into());
                }
                let redo = matches!(action, BrushSettingsAction::Redo);
                extra_regions |= self.apply_brush_window_step(redo, None)? | crate::regions::COMMANDS | crate::regions::HOST;
            }
            BrushSettingsAction::ShowInToolPanel { setting } => {
                let preset = self.state.brush.preset;
                let panel = self.state.key_settings.as_ref().ok_or_else(|| self.localization().text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH).to_string())?;
                let id = tool_settings::in_panel(&setting, self.engine.configured_brush(), &self.state.tool_settings)
                    .filter(|id| !tool_settings::always_in_panel(id)).ok_or("This setting is not used by the brush")?;
                let mut chosen = panel.iter().filter(|shown| !tool_settings::always_in_panel(shown) && tool_settings::panel_item(shown) == **shown).map(|shown| shown.to_string()).collect::<Vec<_>>();
                match chosen.iter().position(|shown| shown == id) {
                    Some(index) => { chosen.remove(index); }
                    None => chosen.push(id.into()),
                }
                self.mutate_session(|m| { m.tools.panel.insert(preset, chosen); })?;
                self.refresh_tools();
            }
            BrushSettingsAction::ResetAll => {
                let preset = self.state.brush.preset;
                let before = self.tools.values(preset);
                if self.mutate_session(|m| m.tools.clear_changes(preset))? {
                    let label = self.brush_step_name(MessageId::BRUSH_LIBRARY_STEP_RESET, preset);
                    self.record_brush_values_edit(preset, before, label);
                    self.finish_brush_definition_edit(preset)?;
                }
            }
            BrushSettingsAction::Duplicate | BrushSettingsAction::SaveAsNew => {
                let preset = self.state.brush.preset;
                let save_as_new = action == BrushSettingsAction::SaveAsNew;
                extra_regions |= self.run_brush_library_op(crate::brush_library::BrushLibraryOp::DuplicateBrush {
                    id: preset,
                    save_as_new,
                })?;
            }
            BeginRename | CancelRename => {
                if action == BeginRename {
                    let own = self.tools.brushes.get(&self.state.brush.preset).ok_or("Only your own brushes can be renamed")?;
                    self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.name_before = own.name.as_str().into();
                }
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.naming = action == BeginRename;
            }
            BrushSettingsAction::Rename { id, name } => {
                extra_regions |= self.run_brush_library_op(crate::brush_library::BrushLibraryOp::RenameBrush { id, name })?;
            }
            BrushSettingsAction::UpdateDefault => {
                let preset = self.state.brush.preset;
                extra_regions |= self.run_brush_library_op(crate::brush_library::BrushLibraryOp::UpdateDefault { id: preset })?;
            }
            BrushSettingsAction::Delete => {
                extra_regions |= self.run_brush_library_op(crate::brush_library::BrushLibraryOp::DeleteBrush {
                    id: self.state.brush.preset,
                })?;
            }
            BrushSettingsAction::Menu { id, action } => {
                self.tools.tool_of(id).ok_or("Unknown brush")?;
                match action {
                    brush_settings::BrushMenuAction::Reset => {
                        if self.preset_occupied(id) { return Ok(UiChange::default()); }
                        let before = self.tools.values(id);
                        if self.mutate_session(|m| m.tools.clear_changes(id))? {
                            let label = self.brush_step_name(MessageId::BRUSH_LIBRARY_STEP_RESET, id);
                            self.record_brush_values_edit(id, before, label);
                            if id == self.state.brush.preset {
                                self.finish_brush_definition_edit(id)?;
                            } else {
                                self.reconcile_library_session_after_mutation(&Arc::clone(&self.state.library_faces.resolved), None);
                                self.refresh_tools();
                            }
                        }
                    }
                    brush_settings::BrushMenuAction::Delete => {
                        extra_regions |= self.run_brush_library_op(crate::brush_library::BrushLibraryOp::DeleteBrush { id })?;
                    }
                    _ => {
                        if matches!(action, brush_settings::BrushMenuAction::Duplicate | brush_settings::BrushMenuAction::SaveAsNew) {
                            self.finish_copy_sources(&[id])?;
                            self.check_session_gate()?;
                        }
                        let erasing = self.brush_settings.as_ref().is_some_and(|s| s.family == Some(crate::BrushSetFamily::Eraser))
                            || self.tools.is_native_eraser(id);
                        if id != self.state.brush.preset || self.is_erasing() != erasing || self.layer_interaction.tool != LayerCanvasTool::Paint {
                            self.select_brush_preserving_recent(id, erasing)?;
                        }
                        let opened = self.brush_settings_action(Open)?;
                        self.defer_publication(opened);
                        let next = match action {
                            brush_settings::BrushMenuAction::Duplicate => BrushSettingsAction::Duplicate,
                            brush_settings::BrushMenuAction::SaveAsNew => BrushSettingsAction::SaveAsNew,
                            brush_settings::BrushMenuAction::Rename => BeginRename,
                            _ => return Ok(self.changed(crate::regions::BRUSH, false)),
                        };
                        return self.brush_settings_action(next);
                    }
                }
            }
            BrushSettingsAction::SetColor { id, color } => {
                let preset = self.state.brush.preset;
                self.try_mutate_session(|m| m.tools.set_color(preset, &id, color))?;
                self.observe_brush_values(preset);
                self.select_brush_preserving_use(preset)?;
                self.on_live_brush_secondary_color_edited();
            }
            BrushSettingsAction::SetPenCurve { key, points } => {
                let preset = self.state.brush.preset;
                let input = key.input();
                let next_points = points.clone();
                self.try_mutate_session(|m| m.tools.set_curve(preset, key, points))?;
                self.brush_history.break_coalescing();
                self.observe_brush_values(preset);
                if let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                    session.expanded_inputs.insert(input);
                    session.curve_epoch = session.curve_epoch.wrapping_add(1);
                }
                self.select_brush_preserving_use(preset)?;
                self.on_live_brush_curve_edited(key, next_points, false, 0);
            }
            BrushSettingsAction::SetPenAmount { setting, input, amount } => {
                let id = tool_settings::response(self.engine.configured_brush(), &setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if amount != 0.0 && let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                    session.expanded_inputs.insert(input);
                }
                self.edit_brush([(id, amount)])?;
            }
            BrushSettingsAction::EditPenCurve { setting } => {
                let (input, key) = words::curve_by(&setting).ok_or("This setting does not support that pen input")?;
                if self.brush_settings.is_none() { return Err("Brush Settings is closed".into()); }
                extra_regions |= self.retire_controls(control_offers::RetireEnd::Finish, |s, e| {
                    e.owner == control_offers::Owner::BrushCurve && s.brush_settings.as_ref().and_then(|b| b.curve_drag.as_ref()).is_none_or(|d| d.key != key)
                })?.regions;
                let session = self.brush_settings.as_mut().unwrap();
                (session.section, session.settled) = (BrushSettingsSection::Pen, None);
                session.query.clear();
                session.open_inputs.insert(input);
                session.expanded_inputs = [input].into();
                session.curve_choice.insert(input, key);
                session.curve_epoch = session.curve_epoch.wrapping_add(1);
            }
            BrushSettingsAction::AddPenBinding { setting, input } => {
                let id = tool_settings::response(self.engine.configured_brush(), &setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                    session.expanded_inputs.insert(input);
                }
                let mut edits: Vec<(&str, f32)> = Vec::new();
                let current = tool_settings::value(self.engine.configured_brush(), id).unwrap_or(0.0);
                if current == 0.0 {
                    edits.push((id, 0.5));
                }
                if input == crate::PenInput::Fade && tool_settings::fade_steps(self.engine.configured_brush()) == 0.0 {
                    edits.push(("fade_steps", 40.0));
                }
                if !edits.is_empty() {
                    self.edit_brush(edits)?;
                }
            }
            BrushSettingsAction::RemovePenBinding { setting, input } => {
                let id = tool_settings::response(self.engine.configured_brush(), &setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                    session.expanded_inputs.insert(input);
                    session.held_responses.remove(id);
                }
                self.edit_brush([(id, 0.0)])?;
            }
            BrushSettingsAction::OpenPenInput { input } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.open_inputs.insert(input);
                session.expanded_inputs.insert(input);
            }
            BrushSettingsAction::TogglePenInput { input } => {
                let preset = self.state.brush.preset;
                let expanded = self.brush_settings.as_ref().ok_or("Brush Settings is closed")?.expanded_inputs.contains(&input);
                if expanded {
                    let active = self.pen_input_in_use(preset, input);
                    let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                    session.expanded_inputs.remove(&input);
                    if !active {
                        session.open_inputs.remove(&input);
                    }
                } else {
                    let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                    session.open_inputs.insert(input);
                    session.expanded_inputs.insert(input);
                }
            }
            BrushSettingsAction::ChooseCurve { input, key } => {
                if key.input() != input {
                    return Err("That curve belongs to another pen input".into());
                }
                if self.brush_settings.is_none() { return Err("Brush Settings is closed".into()); }
                extra_regions |= self.retire_controls(control_offers::RetireEnd::Finish, |s, e| {
                    e.owner == control_offers::Owner::BrushCurve && s.brush_settings.as_ref().and_then(|b| b.curve_drag.as_ref()).is_none_or(|d| d.key != key)
                })?.regions;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.curve_choice.insert(input, key);
                    session.curve_epoch = session.curve_epoch.wrapping_add(1);
                }
                self.reconfigure_active_brush()?;
            }
            BrushSettingsAction::UseSharedCurve { key } => {
                let preset = self.state.brush.preset;
                let changed = self.try_mutate_session(|m| m.tools.use_shared_curve(preset, key))?;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.curve_choice.insert(key.input(), crate::BrushCurveKey::Input(key.input()));
                    session.curve_drag = None;
                    session.curve_epoch = session.curve_epoch.wrapping_add(1);
                }
                if changed {
                    self.brush_history.break_coalescing();
                    self.observe_brush_values(preset);
                    self.select_brush_preserving_use(preset)?;
                    self.on_live_brush_curves_reset(vec![key]);
                }
            }
            BrushSettingsAction::OpenPenDynamics { .. } => {}
            BrushSettingsAction::SetTipShape { target, .. } if self.one_tip_image(self.state.brush.preset, target) => {}
            BrushSettingsAction::SetTipShape { target, shape } => {
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset, target)?;
                let next = match shape {
                    brush_settings::BrushTipShape::Round => brush_settings::SavedBrushTip::Round,
                    brush_settings::BrushTipShape::Image => brush_settings::SavedBrushTip::Image {
                        asset: current
                            .assets()
                            .first()
                            .cloned()
                            .unwrap_or_else(|| layer_core::ROUGH_BLOB_TIP_ASSET.into()),
                        color: current.color_at(0),
                        slot_id: current.slot_id_at(0).map(str::to_owned),
                    },
                    brush_settings::BrushTipShape::Images => {
                        let order = current.order().unwrap_or_default();
                        current.in_order(order)
                    }
                };
                self.reorder_pictures(target.into());
                self.set_brush_tip(preset, target, next)?;
            }
            BrushSettingsAction::SelectTipImage { target, asset } => {
                self.note_picture_choice(target.into(), &asset);
                let preset = self.state.brush.preset;
                let next = if self.one_tip_image(preset, target) {
                    self.tools.tip_of(preset, target)?.with_first_image(asset)
                } else {
                    let color = (target == TipTarget::Primary)
                        .then(|| self.selected_tip_default_color(preset, &asset))
                        .flatten();
                    brush_settings::SavedBrushTip::Image { asset, color, slot_id: None }
                };
                self.set_brush_tip(preset, target, next)?;
            }
            BrushSettingsAction::ToggleTipImage { target, asset } => {
                self.note_picture_choice(target.into(), &asset);
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset, target)?;
                let mut assets = current.assets().to_vec();
                let mut weights: Vec<_> = (0..assets.len()).map(|i| current.weight_at(i)).collect();
                let mut colors: Vec<_> = (0..assets.len()).map(|i| current.color_at(i)).collect();
                let mut slot_ids: Vec<_> = (0..assets.len()).map(|i| current.slot_id_at(i).map(str::to_owned)).collect();
                let order = current.order().unwrap_or_default();
                if let Some(pos) = assets.iter().position(|existing| existing == &asset) {
                    if assets.len() > 1 {
                        assets.remove(pos);
                        weights.remove(pos);
                        colors.remove(pos);
                        slot_ids.remove(pos);
                    }
                } else if assets.len() < layer_core::MAX_BRUSH_TIP_IMAGES {
                    let color = (target == TipTarget::Primary)
                        .then(|| self.selected_tip_default_color(preset, &asset))
                        .flatten();
                    assets.push(asset);
                    weights.push(None);
                    colors.push(color);
                    slot_ids.push(None);
                }
                self.set_brush_tip(preset, target, brush_settings::SavedBrushTip::canonical_images(assets, order, weights, colors, slot_ids))?;
            }
            BrushSettingsAction::SetTipOrder { target, order } => {
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset, target)?;
                self.set_brush_tip(preset, target, current.in_order(order))?;
            }
            BrushSettingsAction::ImportTip { target } => {
                let preset = self.state.brush.preset;
                let id = self.reserve_request_id()?;
                self.queue_host_request(
                    id,
                    HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip },
                );
                self.papers.record_tip_import(id, preset, target, self.one_tip_image(preset, target));
                return Ok(self.changed(crate::regions::BRUSH | crate::regions::HOST, false));
            }
            BrushSettingsAction::SelectTextureImage { target, .. } | BrushSettingsAction::ClearTexture { target } => {
                let preset = self.state.brush.preset;
                let texture = match action {
                    BrushSettingsAction::SelectTextureImage { asset, .. } => brush_settings::SavedBrushTexture::from_asset(asset),
                    _ => brush_settings::SavedBrushTexture::Off,
                };
                self.note_picture_choice(BrushPictureLibrary::texture(target), texture.tile_id());
                let brought = self.try_mutate_session(|m| m.tools.choose_texture(preset, target, texture, m.localization))?;
                self.brush_history.break_coalescing();
                self.observe_brush_values(preset);
                self.select_brush_preserving_use(preset)?;
                self.on_live_brush_texture_with_edits(target, brought);
            }
            BrushSettingsAction::SetPictureColors { target, enabled } => {
                let preset = self.state.brush.preset;
                self.set_picture_colors(preset, target, enabled)?;
            }
            BrushSettingsAction::Pictures { library } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                if !session.query.is_empty() {
                    session.query.clear();
                    session.section = library.section();
                }
                session.pictures.toggle(library);
            }
            BrushSettingsAction::PictureGroup { group } => {
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.pictures.group = group;
            }
            BrushSettingsAction::ImportTexture { target } => {
                let preset = self.state.brush.preset;
                let id = self.reserve_request_id()?;
                self.queue_host_request(
                    id,
                    HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Import { layer: None } },
                );
                self.papers.record_texture_import(id, preset, target);
                return Ok(self.changed(crate::regions::BRUSH | crate::regions::HOST, false));
            }
            BrushSettingsAction::SetStampStyle { procreate } => self.change_brush_type(BrushType::Stamp, Some(procreate))?,
            BrushSettingsAction::SetType { brush_type } => self.change_brush_type(brush_type, None)?,
        }
        if touches_panel && let Some(session) = self.brush_settings.as_mut() {
            session.focused = true;
            session.undo_focus = true;
        }
        if refresh { self.refresh_brush_settings(); }
        Ok(self.changed(crate::regions::BRUSH | extra_regions, self.edit_last_stroke.enabled))
    }

    fn change_brush_type(&mut self, brush_type: BrushType, procreate: Option<bool>) -> GateResult<()> {
        self.check_session_gate()?;
        let preset = self.state.brush.preset;
        let before = self.engine.configured_brush().clone();
        if BrushType::of(&before) == Some(brush_type) && procreate.is_none_or(|style| style == words::is_procreate_style(&before)) { return Ok(()); }
        self.try_mutate_session(|m| {
            m.tools.set_brush_type(preset, brush_type)?;
            procreate.map_or(Ok(()), |_| m.tools.set_style(preset, procreate))
        })?;
        self.brush_history.break_coalescing();
        self.observe_brush_values(preset);
        let after = self.tools.brush_in_for(preset, self.engine.document().composition().color.space, self.is_erasing() && self.tools.can_erase(preset))?;
        self.finish_brush_definition_edit(preset)?;
        let dropped = brush_settings::dropped_settings_for_type(self.state.brush.base, &before, &after, &self.state.localization);
        let label = if procreate == Some(true) { MessageId::BRUSH_SETTINGS_TYPE_STAMP_PROCREATE } else { brush_type.label() };
        if !dropped.is_empty() { self.notify_brush_type_dropped(label, dropped); }
        Ok(())
    }

    fn finish_brush_definition_edit(&mut self, preset: u32) -> GateResult<()> {
        if self.is_erasing() && !self.tools.can_erase(preset) {
            let fallback = self.tools.fallback_brush_for(preset, self.state.brush.tool, true);
            self.select_brush_preserving_recent(fallback, true)?;
            if let Some(session) = self.brush_settings.as_mut() {
                session.page = crate::brush_library::LibraryPage::Library;
            }
            self.reconcile_library_session_after_mutation(&Arc::clone(&self.state.library_faces.resolved), None);
            self.on_live_brush_replaced();
        } else {
            self.reconcile_library_session_after_mutation(&Arc::clone(&self.state.library_faces.resolved), None);
            self.select_brush_preserving_use(preset)?;
            self.on_live_brush_replaced();
        }
        Ok(())
    }

    pub fn check_brush_name(&self, id: u32, name: &str) -> Result<(), String> {
        self.tools.check_name(id, name, &self.state.localization)
    }

    pub(super) fn brush_step_name(&self, id: MessageId, preset: u32) -> String {
        let name = self.tools.label(preset, &self.state.localization).unwrap_or_default();
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", name.as_ref());
        self.state.localization.format(id, &args)
    }

    pub(super) fn record_brush_values_edit(
        &mut self,
        preset: u32,
        before: brush_settings::BrushValues,
        label: String,
    ) {
        let after = self.tools.values(preset);
        if let Some(step_id) = self.brush_history.record_values_step(preset, before, after, label) {
            self.retire_brush_notice_unless(step_id);
        }
    }

    pub(super) fn observe_brush_values(&mut self, preset: u32) { self.observe_brush_edit(preset, None); }

    pub(super) fn observe_brush_edit(&mut self, preset: u32, tip_image: Option<&str>) {
        let current = self.tools.values(preset);
        let brush_title = self.tools.label(preset, &self.state.localization).unwrap_or_default();
        let loc = self.state.localization.clone();
        if let Some(step_id) = self.brush_history.observe(preset, &current, tip_image, |key| {
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", brush_title.as_ref());
            match key {
                Some(k) if k.starts_with("curve:") => loc.format(MessageId::BRUSH_LIBRARY_STEP_CURVE, &args),
                Some(k) => {
                    let setting = tool_settings::label_for(k, &loc).unwrap_or_else(|| std::sync::Arc::from(k));
                    args.set("setting", setting.as_ref());
                    loc.format(MessageId::BRUSH_LIBRARY_STEP_SETTING, &args)
                }
                None => loc.format(MessageId::BRUSH_LIBRARY_STEP_SETTINGS, &args),
            }
        }) {
            self.retire_brush_notice_unless(step_id);
        }
    }

    pub(super) fn forget_bookmarks(&mut self, id: u32) -> Result<Option<crate::toolbar_preview::SliderBookmarks>, String> {
        let bookmarks = self.state.settings.slider_bookmarks.remove(&id.to_string());
        if bookmarks.is_some() { self.request_settings_save()?; }
        Ok(bookmarks)
    }

    pub fn tip_tile_preview(&self, id: &str) -> Option<crate::paper_library::TilePreview> {
        self.papers.tip_tile_preview(id)
    }

    pub fn tip_preview(&self, id: &str) -> Option<crate::paper_library::TilePixels> {
        self.papers.tip_preview(id)
    }

    fn active_document_paper_key(&self) -> String {
        let document = self.engine.document();
        let paper = document.paper(document.working.target);
        match &paper.texture {
            layer_core::TextureSource::Image(image) => self
                .papers
                .entry_of(image)
                .map(|entry| entry.id.clone())
                .unwrap_or_else(|| format!("image:{:?}", image.id())),
            texture => layer_core::paper::built_in_papers()
                .iter()
                .find(|built_in| built_in.texture.as_ref() == Some(texture))
                .map(|built_in| built_in.id.to_string())
                .unwrap_or_else(|| layer_core::paper::DEFAULT_PAPER.to_string()),
        }
    }

    pub fn texture_tile_preview(&self, id: &str) -> Option<crate::paper_library::TilePreview> {
        use crate::paper_library::{TilePixels, TilePreview};
        let document_paper = match id.strip_prefix(crate::DOCUMENT_PAPER_TEXTURE) {
            Some("") => Some(std::borrow::Cow::Owned(self.active_document_paper_key())),
            Some(rest) => rest.strip_prefix('#').map(std::borrow::Cow::Borrowed),
            None => None,
        };
        if let Some(paper_id) = document_paper {
            return self.papers.preview(&paper_id)
                .or_else(|| self.papers.preview(layer_core::paper::DEFAULT_PAPER))
                .map(|preview| TilePreview::Pixels(TilePixels::Shared(preview)));
        }
        let (base, _) = crate::paper_library::tile_preview_base(id);
        if let Some(preview) = layer_core::tip_masks::builtin_stroke_texture_preview(base) {
            return Some(TilePreview::Pixels(TilePixels::Builtin(preview)));
        }
        let raw = layer_core::paper::paper_id_from_asset(base).unwrap_or(base);
        if let Some(preview) = self.papers.preview(raw) {
            return Some(TilePreview::Pixels(TilePixels::Shared(preview)));
        }
        self.papers.texture_mask_ref(raw).map(TilePreview::Picture)
    }

    pub fn texture_preview(&self, id: &str) -> Option<std::sync::Arc<[u8]>> {
        match self.texture_tile_preview(id)?.into_pixels() {
            crate::paper_library::TilePixels::Builtin(preview) => Some(preview.into()),
            crate::paper_library::TilePixels::Shared(preview) => Some(preview),
        }
    }

    pub fn set_tip_library(&mut self, entries: Vec<crate::paper_library::PaperEntry>) -> Result<UiChange, String> {
        self.papers.set_tip_entries(entries);
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH, false))
    }

    pub(super) fn try_upload_brush_mask(
        &mut self,
        asset_kind: BrushAssetKind,
        id: &str,
        kind: layer_core::tip_masks::PictureKind,
        width: u32,
        height: u32,
        pixels: std::sync::Arc<[u8]>,
    ) -> bool {
        let Ok(source) = layer_core::ProjectAsset::from_packed(
            [width, height],
            layer_core::ProjectAssetFormat::from_picture_kind(kind),
            pixels,
        ) else {
            return false;
        };
        let asset_name = match asset_kind {
            BrushAssetKind::Tip => layer_core::tip_masks::tip_asset_id(id),
            BrushAssetKind::Texture => layer_core::paper::paper_asset_id(id),
        };
        let asset = layer_core::AssetId::from(asset_name.as_str());
        if self.engine.backend_mut().prepare_project_asset(&asset, source).is_ok() {
            match asset_kind {
                BrushAssetKind::Tip => { self.papers.uploaded_tips.insert(id.to_string()); self.papers.failed_tips.remove(id); }
                BrushAssetKind::Texture => { self.papers.uploaded_textures.insert(id.to_string()); self.papers.failed_textures.remove(id); }
            }
            true
        } else {
            if self.engine.backend().preparation_key(self.engine.document()).is_some() {
                match asset_kind {
                    BrushAssetKind::Tip => { self.papers.failed_tips.insert(id.to_string()); }
                    BrushAssetKind::Texture => { self.papers.failed_textures.insert(id.to_string()); }
                }
            }
            false
        }
    }

    pub(super) fn brush_asset_status(&self, brush: &layer_core::BrushSnapshot, second_tip: bool) -> (bool, bool) {
        let backend_ready = self.engine.backend().preparation_key(self.engine.document()).is_some();
        let (mut pending, mut failed) = (false, false);
        let mut check_tip = |id: &str| {
            if self.papers.failed_tips.contains(id) { failed = true; }
            if !self.papers.has_tip(id) || (backend_ready && !self.papers.uploaded_tips.contains(id)) { pending = true; }
        };
        for asset in brush.tip.assets() {
            if let Some(id) = layer_core::tip_masks::tip_id_from_asset(&asset.0) { check_tip(id); }
        }
        if second_tip {
            for asset in brush.active_second_color().into_iter().flat_map(|c| c.tip.assets().iter().take(1))
                .chain(brush.active_second_brush().into_iter().flat_map(|s| s.brush.tip.assets().iter()))
            {
                if let Some(id) = layer_core::tip_masks::tip_id_from_asset(&asset.0) { check_tip(id); }
            }
        }
        for part in [Some(brush), second_tip.then(|| brush.active_second_brush().map(|s| s.brush.as_ref())).flatten()].into_iter().flatten() {
            let Some(raw) = part.grain.as_ref().and_then(|g| g.texture.as_ref()).and_then(|a| layer_core::paper::paper_id_from_asset(&a.0)) else { continue };
            if layer_core::paper::built_in_paper(raw).is_some_and(|p| p.texture.is_some()) || !crate::paper_library::valid_paper_id(raw) { continue; }
            if self.papers.failed_textures.contains(raw) { failed = true; }
            if !self.papers.has_texture(raw) || (backend_ready && !self.papers.uploaded_textures.contains(raw)) { pending = true; }
        }
        (pending, failed)
    }

    pub(super) fn request_brush_assets(&mut self, brush: &layer_core::BrushSnapshot) {
        let mut copy = brush.clone();
        if let Err(error) = self.prepare_brush_tips(&mut copy, false) { self.notify(error); }
    }

    fn held_starts_use_asset(&self, kind: BrushAssetKind, id: &str) -> bool {
        self.queued_start_brushes().chain(self.rechoose_down().map(|d| d.brush())).any(|brush| match kind {
            BrushAssetKind::Tip => tip_ids(brush).any(|t| t == id),
            BrushAssetKind::Texture => texture_ids(brush).any(|t| t == id),
        })
    }

    fn stroke_brushes(&self) -> impl Iterator<Item = &layer_core::BrushSnapshot> {
        self.queued_start_brushes().chain(self.rechoose_down().map(|d| d.brush())).chain(self.engine.in_flight_brushes())
    }
    fn in_flight_brush_masks(&self) -> (std::collections::BTreeSet<String>, std::collections::BTreeSet<String>) {
        let (mut tips, mut textures) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for brush in self.stroke_brushes() {
            tips.extend(tip_ids(brush).map(str::to_owned));
            textures.extend(texture_ids(brush).map(str::to_owned));
        }
        (tips, textures)
    }

    fn pinned_brush_masks(&self) -> (std::collections::BTreeSet<String>, std::collections::BTreeSet<String>) {
        let (mut tips, mut textures) = self.in_flight_brush_masks();
        tips.extend(self.papers.stroke_pinned_tips.iter().cloned());
        textures.extend(self.papers.stroke_pinned_textures.iter().cloned());
        tips.extend(self.papers.active_missing_tips.iter().chain(&self.papers.active_missing_second_tips).cloned());
        textures.extend(self.papers.active_missing_textures.iter().cloned());
        for preset in [Some(self.state.brush.preset), self.papers.swatch_brush].into_iter().flatten() {
            let Ok(brush) = self.tools.brush(preset) else { continue };
            tips.extend(tip_ids(&brush).map(str::to_owned));
            textures.extend(texture_ids(&brush).map(str::to_owned));
        }
        (tips, textures)
    }

    pub(super) fn evict_excess_brush_masks(&mut self) {
        let (pinned_tips, pinned_textures) = self.pinned_brush_masks();
        for asset in self.papers.evict_unpinned_masks(&pinned_tips, &pinned_textures, crate::paper_library::RESIDENT_MASK_BYTES) {
            self.engine.backend_mut().release_asset(&asset);
        }
    }

    pub(super) fn sync_stroke_pinned_masks(&mut self) {
        if self.stroke_brushes().all(|b| tip_ids(b).all(|id| self.papers.stroke_pinned_tips.contains(id))
                && texture_ids(b).all(|id| self.papers.stroke_pinned_textures.contains(id)))
            && self.papers.stroke_pinned_tips.iter().all(|p| self.stroke_brushes().any(|b| tip_ids(b).any(|id| id == p)))
            && self.papers.stroke_pinned_textures.iter().all(|p| self.stroke_brushes().any(|b| texture_ids(b).any(|id| id == p)))
        {
            return;
        }
        (self.papers.stroke_pinned_tips, self.papers.stroke_pinned_textures) = self.in_flight_brush_masks();
        self.evict_excess_brush_masks();
    }

    fn report_active_brush_asset_failure(&mut self) {
        if self.holding_input() {
            self.retire_failed_front_contact();
        } else if self.papers.active_assets_failed(self.paints_second_tip(self.selected_stroke_tool())) {
            self.raise_message_notice(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED);
        }
    }

    pub(super) fn reupload_cached_tips(&mut self) {
        self.evict_excess_brush_masks();
        let (pinned_tips, pinned_textures) = self.pinned_brush_masks();
        self.papers.uploaded_tips.clear();
        for (id, (kind, w, h, pixels)) in self.papers.cached_tips() {
            if pinned_tips.contains(&id) {
                self.try_upload_brush_mask(BrushAssetKind::Tip, &id, kind, w, h, pixels);
            }
        }
        self.papers.uploaded_textures.clear();
        for (id, (kind, w, h, pixels)) in self.papers.cached_textures() {
            if pinned_textures.contains(&id) {
                self.try_upload_brush_mask(BrushAssetKind::Texture, &id, kind, w, h, pixels);
            }
        }
    }

    pub(super) fn prepare_brush_tips(&mut self, brush: &mut layer_core::BrushSnapshot, active_brush: bool) -> Result<(), String> {
        crate::tool_settings::borrow_second_tip_image(brush);
        if active_brush {
            self.papers.clear_active_assets();
            self.papers.second_tip_brush =
                (brush.active_second_brush().is_some() || brush.active_second_color().is_some())
                    .then(|| brush.clone());
        }
        let backend_ready = self.engine.backend().preparation_key(self.engine.document()).is_some();
        let mut tip = brush.tip.clone();
        self.prepare_tip_masks(&mut tip, active_brush.then_some(false), backend_ready)?;
        crate::tool_settings::set_tip_image(brush, tip);
        if brush.active_second_color().is_some()
            && let Some(color) = &mut brush.second_color
        {
            if let [first, _, ..] = color.tip.assets() {
                color.tip = layer_core::BrushTip::Mask(first.clone());
            }
            self.prepare_tip_masks(&mut color.tip, active_brush.then_some(true), backend_ready)?;
            if color.tip.assets().is_empty() {
                brush.second_color = None;
            }
        }
        if brush.active_second_brush().is_some()
            && let Some(second) = &mut brush.second_brush
        {
            let mut second_tip = second.brush.tip.clone();
            self.prepare_tip_masks(&mut second_tip, active_brush.then_some(true), backend_ready)?;
            crate::tool_settings::set_tip_image(&mut second.brush, second_tip);
            self.prepare_brush_texture(&mut second.brush, active_brush, backend_ready)?;
        }
        self.prepare_brush_texture(brush, active_brush, backend_ready)?;
        if active_brush && !self.papers.active_assets_pending(true) && !self.front_contact_assets_pending() {
            self.papers.held_asset_wait = None;
        }
        Ok(())
    }

    fn prepare_tip_masks(&mut self, tip: &mut layer_core::BrushTip, active_second_tip: Option<bool>, backend_ready: bool) -> Result<(), String> {
        let assets = tip.assets().to_vec();
        if assets.is_empty() { return Ok(()); }
        let (mut ready_assets, mut any_missing) = (Vec::with_capacity(assets.len()), false);
        for asset in assets {
            if let Some(tip_id) = layer_core::tip_masks::tip_id_from_asset(&asset.0) {
                if let Some((kind, w, h, pixels)) = self.papers.tip_pixels(tip_id) {
                    if self.papers.uploaded_tips.contains(tip_id)
                        || self.try_upload_brush_mask(BrushAssetKind::Tip, tip_id, kind, w, h, pixels)
                        || !backend_ready
                    {
                        ready_assets.push(asset);
                    } else {
                        any_missing = true;
                        if let Some(second_tip) = active_second_tip { self.papers.note_missing_tip(tip_id, second_tip, true); }
                    }
                } else {
                    any_missing = true;
                    if let Some(second_tip) = active_second_tip { self.papers.note_missing_tip(tip_id, second_tip, false); }
                    self.request_brush_mask(BrushAssetKind::Tip, tip_id, active_second_tip.is_some())?;
                }
            } else { ready_assets.push(asset); }
        }
        if any_missing {
            let (order, is_multi) = (tip.order(), matches!(tip, layer_core::BrushTip::Masks { .. }));
            *tip = match ready_assets.as_slice() {
                [] => layer_core::BrushTip::AnalyticEllipse,
                [single] if !is_multi => layer_core::BrushTip::Mask(single.clone()),
                _ if is_multi => layer_core::BrushTip::Masks { assets: ready_assets.into(), order },
                [single, ..] => layer_core::BrushTip::Mask(single.clone()),
            };
        }
        Ok(())
    }

    fn prepare_brush_texture(&mut self, brush: &mut layer_core::BrushSnapshot, active_brush: bool, backend_ready: bool) -> Result<(), String> {
        let Some(raw) = brush.grain.as_ref().and_then(|g| g.texture.as_ref()).and_then(|a| layer_core::paper::paper_id_from_asset(&a.0)).map(str::to_owned) else { return Ok(()); };
        if layer_core::paper::built_in_paper(&raw).is_some_and(|p| p.texture.is_some()) || !crate::paper_library::valid_paper_id(&raw) { return Ok(()); }
        if let Some((kind, w, h, pixels)) = self.papers.texture_pixels(&raw) {
            if let Some(g) = &mut brush.grain
                && g.color.is_some()
                && !kind.matches_color(g.color)
            {
                g.color = None;
            }
            if !self.papers.uploaded_textures.contains(&raw)
                && !self.try_upload_brush_mask(BrushAssetKind::Texture, &raw, kind, w, h, pixels)
                && backend_ready
            {
                if let Some(g) = &mut brush.grain { g.texture = None; g.color = None; }
                if active_brush { self.papers.active_missing_textures.insert(raw); self.papers.active_asset_failed = true; }
            }
        } else {
            if let Some(g) = &mut brush.grain { g.texture = None; g.color = None; }
            if active_brush { self.papers.active_missing_textures.insert(raw.clone()); }
            self.request_brush_mask(BrushAssetKind::Texture, &raw, active_brush)?;
        }
        Ok(())
    }

    fn request_brush_mask(&mut self, kind: BrushAssetKind, id: &str, active_brush: bool) -> Result<(), String> {
        let first = self.papers.requested_masks.insert((kind, id.to_string()));
        if self.loading_brush_masks().any(|loading| loading == (kind, id)) || !first && !active_brush { return Ok(()); }
        let id = id.to_string();
        self.request(HostRequestKind::Paper { request: match kind {
            BrushAssetKind::Tip => crate::paper_library::PaperRequest::LoadTip { id },
            BrushAssetKind::Texture => crate::paper_library::PaperRequest::Load { id },
        } })
    }

    fn loading_brush_masks(&self) -> impl Iterator<Item = (BrushAssetKind, &str)> {
        self.state.requests.iter().filter_map(|request| match &request.kind {
            HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } => Some((BrushAssetKind::Tip, id.as_str())),
            HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Load { id } } => Some((BrushAssetKind::Texture, id.as_str())),
            _ => None,
        })
    }

    pub(super) fn note_paper_request_failed(&mut self, request: &crate::paper_library::PaperRequest) -> bool {
        let matched = match request {
            crate::paper_library::PaperRequest::LoadTip { id } => {
                self.papers.note_failed_request(id, true) || self.held_starts_use_asset(BrushAssetKind::Tip, id)
            }
            crate::paper_library::PaperRequest::Load { id } => {
                self.papers.note_failed_request(id, false) || self.held_starts_use_asset(BrushAssetKind::Texture, id)
            }
            _ => false,
        };
        if matched { self.report_active_brush_asset_failure(); }
        matched
    }

    fn selected_brush_uses_tip(&self, id: &str) -> bool {
        self.tools.brush(self.state.brush.preset).is_ok_and(|brush| tip_ids(&brush).any(|tip| tip == id))
    }
    pub(crate) fn selected_brush_uses_texture(&self, id: &str) -> bool {
        self.tools.brush(self.state.brush.preset).is_ok_and(|brush| texture_ids(&brush).any(|texture| texture == id))
    }

    pub fn apply_parked_paper_sync(&mut self, sync: crate::paper_library::PaperSync) -> UiChange {
        use crate::paper_library::PaperSync;
        let (mut active_uses, mut held_uses) = (false, false);
        match sync {
            PaperSync::MergeEntries(entries) => self.papers.merge_entries(entries),
            PaperSync::RenameEntry { id, entry } => {
                if let Some(entry) = entry {
                    self.papers.merge_entry(entry);
                } else {
                    self.papers.remove_entry(&id);
                }
            }
            PaperSync::DeleteEntry { id } => self.papers.remove_entry(&id),
            PaperSync::PaperLoaded { id, image, mask } => {
                let _ = self.papers.keep(&id, image);
                if let Some((width, height, pixels)) = mask {
                    let _ = self.papers.keep_texture(&id, width, height, pixels);
                }
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint && self.selected_brush_uses_texture(&id);
                held_uses = self.held_starts_use_asset(BrushAssetKind::Texture, &id);
            }
            PaperSync::TextureLoaded { id, kind, width, height, pixels } => {
                let _ = self.papers.keep_texture_picture(&id, kind, width, height, pixels);
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint && self.selected_brush_uses_texture(&id);
                held_uses = self.held_starts_use_asset(BrushAssetKind::Texture, &id);
            }
            PaperSync::PaperImported { entry, id, image, mask } => {
                if let Some(entry) = entry {
                    self.papers.merge_entry(entry);
                }
                let _ = self.papers.keep(&id, image);
                if let Some((width, height, pixels)) = mask {
                    let _ = self.papers.keep_texture(&id, width, height, pixels);
                }
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint && self.selected_brush_uses_texture(&id);
                held_uses = self.held_starts_use_asset(BrushAssetKind::Texture, &id);
            }
            PaperSync::MergeTipEntries(entries) => self.papers.merge_tip_entries(entries),
            PaperSync::TipLoaded { id, kind, width, height, pixels } => {
                let _ = self.papers.keep_tip_picture(&id, kind, width, height, pixels);
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint && self.selected_brush_uses_tip(&id);
                held_uses = self.held_starts_use_asset(BrushAssetKind::Tip, &id);
            }
            PaperSync::TipImported { entry, id, kind, width, height, pixels } => {
                if let Some(entry) = entry {
                    self.papers.merge_tip_entry(entry);
                }
                let _ = self.papers.keep_tip_picture(&id, kind, width, height, pixels);
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint && self.selected_brush_uses_tip(&id);
                held_uses = self.held_starts_use_asset(BrushAssetKind::Tip, &id);
            }
        }
        if active_uses {
            self.brush_stamps.invalidate();
            let _ = self.reconfigure_active_brush();
        }
        self.refresh_new_drawing();
        self.refresh_brush_settings();
        self.changed(crate::regions::DOCUMENT | crate::regions::BRUSH | crate::regions::SETTINGS, active_uses || held_uses)
    }

    pub fn tip_loaded(&mut self, id: &str, width: u32, height: u32, pixels: std::sync::Arc<[u8]>) -> Result<UiChange, String> {
        self.tip_picture_loaded(id, layer_core::tip_masks::PictureKind::Gray, width, height, pixels)
    }

    pub fn tip_picture_loaded(&mut self, id: &str, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: std::sync::Arc<[u8]>) -> Result<UiChange, String> {
        let (kind, width, height, shared) = self.papers.keep_tip_picture(id, kind, width, height, pixels).ok_or("Invalid tip image")?;
        let _ = self.try_upload_brush_mask(BrushAssetKind::Tip, id, kind, width, height, shared);
        self.evict_excess_brush_masks();
        let active_uses = self.selected_brush_uses_tip(id);
        let held_uses = self.held_starts_use_asset(BrushAssetKind::Tip, id);
        if !active_uses && !held_uses {
            return Ok(self.changed(crate::regions::BRUSH, true));
        }
        if active_uses {
            self.brush_stamps.invalidate();
            if self.layer_interaction.tool == LayerCanvasTool::Paint {
                self.reconfigure_active_brush()?;
            } else {
                self.refresh_tools();
            }
        }
        self.report_active_brush_asset_failure();
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | crate::regions::SETTINGS, true))
    }

    pub fn texture_loaded(&mut self, id: &str, width: u32, height: u32, pixels: std::sync::Arc<[u8]>) -> Result<UiChange, String> {
        self.texture_picture_loaded(id, layer_core::tip_masks::PictureKind::Gray, width, height, pixels)
    }

    pub fn texture_picture_loaded(&mut self, id: &str, kind: layer_core::tip_masks::PictureKind, width: u32, height: u32, pixels: std::sync::Arc<[u8]>) -> Result<UiChange, String> {
        let (kind, width, height, shared) = self.papers.keep_texture_picture(id, kind, width, height, pixels).ok_or("Invalid texture image")?;
        let _ = self.try_upload_brush_mask(BrushAssetKind::Texture, id, kind, width, height, shared);
        self.evict_excess_brush_masks();
        let active_uses = self.selected_brush_uses_texture(id);
        let held_uses = self.held_starts_use_asset(BrushAssetKind::Texture, id);
        if !active_uses && !held_uses {
            return Ok(self.changed(crate::regions::BRUSH, true));
        }
        if active_uses {
            self.brush_stamps.invalidate();
            if self.layer_interaction.tool == LayerCanvasTool::Paint {
                self.reconfigure_active_brush()?;
            } else {
                self.refresh_tools();
            }
        }
        self.report_active_brush_asset_failure();
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | crate::regions::SETTINGS, true))
    }

    pub fn tip_imported(
        &mut self,
        request: Option<u32>,
        entries: Vec<crate::paper_library::PaperEntry>,
        id: &str,
        (kind, width, height, pixels): crate::paper_library::TipMask,
    ) -> Result<UiChange, String> {
        self.papers.set_tip_entries(entries);
        let (kind, width, height, shared) = self.papers.keep_tip_picture(id, kind, width, height, pixels).ok_or("Invalid tip image")?;
        let _ = self.try_upload_brush_mask(BrushAssetKind::Tip, id, kind, width, height, shared);
        self.evict_excess_brush_masks();
        self.brush_stamps.invalidate();
        let asset = layer_core::tip_masks::tip_asset_id(id);
        if let Some((preset, target, replace_first)) = self.papers.take_tip_import(request)
            && !self.queue_or_check_workspace_input(crate::brush_library::QueuedBrushInput::TipImported { preset, target, asset: asset.clone(), kind, replace_first })?
        {
            match self.apply_imported_tip_to_brush(preset, target, asset.clone(), kind, replace_first) {
                Ok(()) => {}
                Err(GateError::Deferred) => {
                    self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::TipImported { preset, target, asset, kind, replace_first });
                }
                Err(GateError::Failed(error)) => return Err(error),
            }
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true))
    }

    fn one_tip_image(&self, preset: u32, target: brush_settings::TipTarget) -> bool {
        let mode = self.tools.brush(preset).ok().map_or(tool_settings::SECOND_MODE_OFF, |brush| tool_settings::second_mode_code(&brush));
        brush_settings::tip_shapes(target, mode) == [brush_settings::BrushTipShape::Image]
    }

    fn selected_tip_default_color(&self, preset: u32, asset: &str) -> Option<layer_core::PictureColor> {
        let default_tip = self.tools.type_tip(preset, TipTarget::Primary).ok();
        if default_tip.as_ref().is_some_and(|tip| tip.assets().iter().any(|existing| existing == asset)) {
            return None;
        }
        layer_core::tip_masks::tip_id_from_asset(asset)
            .and_then(|raw| self.papers.tip_kind(raw))
            .and_then(layer_core::tip_masks::PictureKind::default_color)
    }

    fn apply_picture_colors(&mut self, preset: u32, target: brush_settings::PictureColorTarget, enabled: bool, observe: bool) -> GateResult<bool> {
        let changed = match target {
            brush_settings::PictureColorTarget::Tip => {
                let (current, default_tip) = (self.tools.tip_of(preset, TipTarget::Primary)?, self.tools.type_tip(preset, TipTarget::Primary)?);
                let mut any_capable = false;
                let next = current.with_picture_colors(enabled, |i, asset| {
                    let kind = brush_settings::tip_picture_kind(&self.papers, asset, current.color_at(i), default_tip.default_color_for(asset, current.slot_id_at(i), i));
                    any_capable |= kind.is_some();
                    kind
                });
                if !any_capable { return Ok(false); }
                let changed = next != current;
                if changed { self.try_mutate_session(|m| m.tools.set_tip(preset, TipTarget::Primary, next))?; }
                changed
            }
            brush_settings::PictureColorTarget::Texture => {
                let (current, default_texture) = (self.tools.texture_of(preset, TipTarget::Primary)?, self.tools.type_texture(preset, TipTarget::Primary)?);
                let default_color = (current.asset() == default_texture.asset()).then(|| default_texture.color()).flatten();
                let Some(kind) = current.asset().and_then(|asset| brush_settings::texture_picture_kind(&self.papers, asset, current.color(), default_color)) else {
                    return Ok(false);
                };
                let next = current.with_picture_color(enabled, Some(kind));
                let changed = next != current;
                if changed { self.try_mutate_session(|m| m.tools.set_texture(preset, TipTarget::Primary, next))?; }
                changed
            }
        };
        if changed {
            self.brush_history.break_coalescing();
            if observe { self.observe_brush_values(preset); }
            self.select_brush_preserving_use(preset)?;
            match target {
                brush_settings::PictureColorTarget::Tip => self.on_live_brush_tip_edited(TipTarget::Primary),
                brush_settings::PictureColorTarget::Texture => self.on_live_brush_texture_edited(TipTarget::Primary),
            }
        }
        Ok(true)
    }

    fn set_picture_colors(&mut self, preset: u32, target: brush_settings::PictureColorTarget, enabled: bool) -> GateResult<()> {
        let brush = self.engine.configured_brush();
        if target == brush_settings::PictureColorTarget::Texture
            && !brush.grain.as_ref().is_some_and(layer_core::BrushGrain::follows_stroke)
        {
            return Err("This brush cannot use picture colors here".into());
        }
        if let Some(reason) = tool_settings::picture_colors_blocked(target, brush) {
            return Err(reason.text(&self.state.localization).to_string().into());
        }
        if !self.apply_picture_colors(preset, target, enabled, true)? {
            return Err("This brush has no colored pictures".into());
        }
        Ok(())
    }

    fn reset_picture_colors(&mut self, preset: u32, target: brush_settings::PictureColorTarget) -> GateResult<()> {
        let default_on = match target {
            brush_settings::PictureColorTarget::Tip => self.tools.type_tip(preset, TipTarget::Primary)?.default_picture_colors_on(&self.papers),
            brush_settings::PictureColorTarget::Texture => self.tools.type_texture(preset, TipTarget::Primary)?.default_picture_colors_on(&self.papers),
        };
        if !self.apply_picture_colors(preset, target, default_on, false)? {
            return Err("This brush has no colored pictures".into());
        }
        Ok(())
    }

    fn set_brush_tip(&mut self, preset: u32, target: brush_settings::TipTarget, tip: brush_settings::SavedBrushTip) -> GateResult<()> {
        let waking = self.second_tip_waking(target);
        self.try_mutate_session(|m| {
            m.tools.set_tip(preset, target, tip)?;
            waking.iter().try_for_each(|(id, value)| m.tools.set_override(preset, id, *value, m.localization))
        })?;
        self.brush_history.break_coalescing();
        self.observe_brush_values(preset);
        self.select_brush_preserving_use(preset)?;
        self.on_live_brush_tip_with_edits(target, waking);
        Ok(())
    }

    fn second_tip_waking(&self, target: brush_settings::TipTarget) -> Vec<(String, f32)> {
        let (base, brush, stroke) = (self.state.brush.base, self.engine.configured_brush(), self.stroke_use(self.state.brush.tool, &self.state.colors));
        let off = target == brush_settings::TipTarget::Second && tool_settings::shown_second_mode(base, brush, stroke) == tool_settings::SECOND_MODE_OFF;
        off.then(|| tool_settings::waking_second_mode(base, brush, stroke)).flatten()
            .map(|mode| tool_settings::written("second_mode", f32::from(mode), self.engine.configured_brush())).unwrap_or_default()
    }

    fn settle_pictures(&mut self, preset: u32) {
        let picture = |texture: Result<brush_settings::SavedBrushTexture, String>| texture.map(|texture| vec![texture.tile_id().to_owned()]).unwrap_or_default();
        let pictures = |tip: Result<brush_settings::SavedBrushTip, String>| tip.map(|tip| tip.assets().to_vec()).unwrap_or_default();
        let Some(session) = self.brush_settings.as_mut() else { return };
        for target in [TipTarget::Primary, TipTarget::Second] {
            session.pictures.settle(target.into(), &pictures(self.tools.tip_of(preset, target)), &pictures(self.tools.type_tip(preset, target)),
                self.papers.recent_choices(crate::paper_library::BrushAssetKind::Tip));
            session.pictures.settle(BrushPictureLibrary::texture(target), &picture(self.tools.texture_of(preset, target)), &picture(self.tools.type_texture(preset, target)),
                self.papers.recent_choices(crate::paper_library::BrushAssetKind::Texture));
        }
    }

    pub(super) fn reorder_pictures(&mut self, library: BrushPictureLibrary) {
        if let Some(session) = self.brush_settings.as_mut() { session.pictures.lead.remove(&library); }
    }

    fn note_picture_choice(&mut self, library: BrushPictureLibrary, picture: &str) {
        if self.brush_settings.as_ref().is_some_and(|session| session.pictures.open == Some(library)) {
            self.papers.note_choice(library.kind(), picture);
        }
    }

    pub(super) fn apply_imported_tip_to_brush(
        &mut self,
        preset: u32,
        target: brush_settings::TipTarget,
        asset: String,
        kind: layer_core::tip_masks::PictureKind,
        replace_first: bool,
    ) -> GateResult<()> {
        if !self.tools.exists(preset) || !self.tools.type_defaults(preset).is_ok_and(|b| b.is_stamp()) {
            return Ok(());
        }
        let current = self.tools.tip_of(preset, target)?;
        let picture = asset.clone();
        let color = (target == TipTarget::Primary).then(|| kind.default_color()).flatten();
        let next = match current {
            current if replace_first => current.with_first_image(asset),
            brush_settings::SavedBrushTip::Images { mut assets, order, mut weights, mut colors, mut slot_ids } => {
                if !assets.contains(&asset) && assets.len() < layer_core::MAX_BRUSH_TIP_IMAGES {
                    if color.is_some() || !colors.is_empty() {
                        if colors.is_empty() { colors.resize(assets.len(), None); }
                        colors.push(color);
                    }
                    assets.push(asset);
                    if !weights.is_empty() { weights.push(None); }
                    if !slot_ids.is_empty() { slot_ids.push(None); }
                }
                brush_settings::SavedBrushTip::canonical_images(assets, order, weights, colors, slot_ids)
            }
            _ => brush_settings::SavedBrushTip::Image { asset, color, slot_id: None },
        };
        let before = self.tools.values(preset);
        self.papers.note_choice(crate::paper_library::BrushAssetKind::Tip, &picture);
        self.reorder_pictures(target.into());
        self.try_mutate_session(|m| m.tools.set_tip(preset, target, next))?;
        let label = self.brush_step_name(MessageId::BRUSH_LIBRARY_STEP_TIP, preset);
        self.record_brush_values_edit(preset, before, label);
        if preset == self.state.brush.preset && self.layer_interaction.tool == LayerCanvasTool::Paint {
            self.reconfigure_active_brush()?;
            self.on_live_brush_tip_edited(target);
        } else {
            self.refresh_tools();
        }
        Ok(())
    }

    fn refresh_brush_curve_edit(&mut self, preset: u32) -> GateResult<()> {
        if preset == self.state.brush.preset && self.brush_editable() {
            self.reconfigure_active_brush()?;
            if !self.is_erasing() {
                self.remember_vector_pen(preset);
            }
            Ok(())
        } else {
            self.select_brush_preserving_use(preset)
        }
    }

    pub(super) fn commit_brush_curve(&mut self, preset: u32, key: crate::BrushCurveKey, points: Vec<[f32; 2]>) -> GateResult<()> {
        self.edit_last_stroke.active_curve_gesture = None;
        let live_points = points.clone();
        self.try_mutate_session(|m| m.tools.set_curve(preset, key, points))?;
        self.observe_brush_values(preset);
        self.refresh_brush_curve_edit(preset)?;
        self.on_live_brush_curve_edited(key, live_points, false, 0);
        Ok(())
    }

    pub(super) fn brush_input_curve_action(&mut self, key: crate::BrushCurveKey, action: crate::CurveEditorAction) -> GateResult<()> {
        if let crate::CurveEditorAction::Gesture { action, .. } = action {
            return self.brush_input_curve_action(key, *action);
        }
        let preset = self.state.brush.preset;
        let Some(session) = self.brush_settings.as_mut() else {
            return Err("Brush Settings is closed".into());
        };
        session.focused = true;
        session.undo_focus = true;
        session.open_inputs.insert(key.input());
        session.expanded_inputs.insert(key.input());
        let stored_points = self.tools.curve_points(preset, key)?;
        let active_drag = session.curve_drag.as_ref().is_some_and(|d| d.preset == preset && d.key == key);
        let mut points = if active_drag {
            session.curve_drag.as_ref().unwrap().live_points.clone()
        } else {
            stored_points.clone()
        };
        let epoch = session.curve_epoch;
        let mut commit_points: Option<Vec<[f32; 2]>> = None;
        let mut transient_changed = false;
        let mut reset = false;
        match action {
            crate::CurveEditorAction::Contact { epoch: action_epoch, phase, point, extent, pick_radius, .. } => {
                if action_epoch != epoch || point.iter().any(|v| !v.is_finite()) {
                    return Ok(());
                }
                match phase {
                    ContactPhase::Down => {
                        if extent.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                            return Ok(());
                        }
                        self.brush_history.break_coalescing();
                        let baseline = stored_points.clone();
                        let mut live = baseline.clone();
                        let radius = pick_radius.unwrap_or(super::effects::curves::CURVE_PICK_RADIUS_PRECISE);
                        let hit = super::effects::curves::hit_within(&live, point, extent, radius);
                        let index = if let Some(index) = hit {
                            Some(index)
                        } else {
                            let x = (point[0] / extent[0]).clamp(0.0, 1.0);
                            let y = (1.0 - point[1] / extent[1]).clamp(0.0, 1.0);
                            match layer_core::curves::curve_place_knot(&mut live, [x, y]) {
                                Ok(index) => {
                                    transient_changed = true;
                                    Some(index)
                                }
                                Err(_) => None,
                            }
                        };
                        if let Some(index) = index {
                            session.curve_selected.insert(key, index);
                            session.curve_drag = Some(brush_settings::BrushCurveDrag {
                                preset,
                                key,
                                baseline,
                                live_points: live,
                                index: Some(index),
                                press: point,
                                extent,
                                moved: false,
                            });
                            transient_changed = true;
                        }
                    }
                    ContactPhase::Move | ContactPhase::Up => {
                        if let Some(drag) = session.curve_drag.as_mut().filter(|d| d.preset == preset && d.key == key)
                            && let Some(index) = drag.index
                            && index < drag.live_points.len()
                        {
                            let live = &mut drag.live_points;
                            let origin = drag.baseline.get(index).copied()
                                .filter(|_| drag.baseline.len() == live.len())
                                .unwrap_or([
                                    (drag.press[0] / drag.extent[0]).clamp(0.0, 1.0),
                                    (1.0 - drag.press[1] / drag.extent[1]).clamp(0.0, 1.0),
                                ]);
                            let mut next = [
                                (origin[0] + (point[0] - drag.press[0]) / drag.extent[0]).clamp(0.0, 1.0),
                                (origin[1] - (point[1] - drag.press[1]) / drag.extent[1]).clamp(0.0, 1.0),
                            ];
                            if index == 0 {
                                next[0] = 0.0;
                            } else if index + 1 == live.len() {
                                next[0] = 1.0;
                            } else if let Some(clamped_x) = layer_core::curves::curve_point_between(next[0], live[index - 1][0], live[index + 1][0]) {
                                next[0] = clamped_x;
                            } else {
                                next[0] = live[index][0];
                            }
                            if index > 0 && index + 1 < live.len() && crate::curve_editor::dragged_outside(point, drag.extent) {
                                live.remove(index);
                                session.curve_selected.remove(&key);
                                drag.index = None;
                                (drag.moved, transient_changed) = (true, true);
                            } else if live[index] != next {
                                live[index] = next;
                                (drag.moved, transient_changed) = (true, true);
                            }
                        }
                        if phase == ContactPhase::Up {
                            let _ = self.finish_brush_curve_drag(key)?;
                            return Ok(());
                        }
                    }
                    ContactPhase::Cancel => {
                        if session.curve_drag.take().is_some_and(|d| d.preset == preset && d.key == key) {
                            session.curve_selected.remove(&key);
                            transient_changed = true;
                        }
                    }
                }
            }
            crate::CurveEditorAction::RemoveAt { epoch: action_epoch, point, extent, point_count, first_point, pick_radius, .. } => {
                if action_epoch != epoch {
                    return Ok(());
                }
                let radius = pick_radius.unwrap_or(super::effects::curves::CURVE_PICK_RADIUS_PRECISE);
                let hit = point_count.is_none_or(|count| count == points.len())
                    .then(|| super::effects::curves::removable_hit(&points, first_point, point, extent, radius))
                    .flatten();
                if hit.is_some() { self.check_session_gate()?; }
                let session = self.brush_settings.as_mut().unwrap();
                if session.curve_drag.take().is_some_and(|d| d.preset == preset && d.key == key) {
                    transient_changed = true;
                }
                if let Some(index) = hit {
                    points.remove(index);
                    session.curve_selected.remove(&key);
                    commit_points = Some(points);
                } else if point_count.is_some_and(|count| count != points.len()) {
                    session.curve_selected.remove(&key);
                }
            }
            crate::CurveEditorAction::Key { epoch: action_epoch, key_event, pressed, modifiers, .. } => {
                if action_epoch != epoch || !pressed {
                    return Ok(());
                }
                if key_event == "Escape" {
                    if session.curve_drag.take().is_some_and(|d| d.preset == preset && d.key == key) {
                        session.curve_selected.remove(&key);
                        transient_changed = true;
                    }
                } else if let Some(&index) = session.curve_selected.get(&key).filter(|&&i| i < points.len()) {
                    if key_event == "Delete" || key_event == "Backspace" {
                        if index > 0 && index + 1 < points.len() {
                            points.remove(index);
                            session.curve_selected.remove(&key);
                            session.curve_drag = None;
                            commit_points = Some(points);
                        }
                    } else {
                        let step = if modifiers.shift { 0.05 } else { 0.005 };
                        let mut next = points[index];
                        match key_event.as_str() {
                            "ArrowLeft" => next[0] -= step,
                            "ArrowRight" => next[0] += step,
                            "ArrowUp" => next[1] += step,
                            "ArrowDown" => next[1] -= step,
                            _ => return Ok(()),
                        }
                        next[1] = next[1].clamp(0.0, 1.0);
                        if index == 0 {
                            next[0] = 0.0;
                        } else if index + 1 == points.len() {
                            next[0] = 1.0;
                        } else if let Some(clamped_x) = layer_core::curves::curve_point_between(next[0], points[index - 1][0], points[index + 1][0]) {
                            next[0] = clamped_x;
                        } else {
                            next[0] = points[index][0];
                        }
                        if points[index] != next {
                            points[index] = next;
                            session.curve_drag = None;
                            commit_points = Some(points);
                        }
                    }
                }
            }
            crate::CurveEditorAction::Number { epoch: action_epoch, axis, operation } => {
                if action_epoch != epoch {
                    return Ok(());
                }
                if let Some(&index) = session.curve_selected.get(&key).filter(|&&i| i < points.len()) {
                    let current = match axis {
                        crate::CurveAxis::Input => f64::from(points[index][0]),
                        crate::CurveAxis::Output => f64::from(points[index][1]),
                    };
                    if let Ok(resolved) = crate::CurveDomain::Percent.numeric().resolve(current, operation)
                        && let Some(next) = super::effects::curves::numeric_point(&points, index, axis, crate::CurveDomain::Percent, resolved.value)
                        && points[index] != next
                    {
                        points[index] = next;
                        session.curve_drag = None;
                        commit_points = Some(points);
                    }
                }
            }
            crate::CurveEditorAction::Reset => {
                self.brush_history.break_coalescing();
                session.curve_selected.insert(key, 0);
                session.curve_drag = None;
                reset = true;
            }
            crate::CurveEditorAction::Gesture { .. } => unreachable!(),
        }
        if reset {
            self.edit_last_stroke.active_curve_gesture = None;
            if self.mutate_session(|m| m.tools.reset_curve(preset, key))? {
                self.observe_brush_values(preset);
                self.refresh_brush_curve_edit(preset)?;
                self.on_live_brush_curves_reset(vec![key]);
            } else {
                self.reconfigure_active_brush()?;
                if self.edit_last_stroke.enabled {
                    self.engine.cancel_live_edit_preview(None);
                }
                self.refresh_brush_settings();
            }
        } else if let Some(next_points) = commit_points {
            self.commit_brush_curve(preset, key, next_points)?;
        } else if transient_changed {
            self.reconfigure_active_brush()?;
            if let Some(live_points) = self
                .brush_settings
                .as_ref()
                .and_then(|s| s.curve_drag.as_ref())
                .filter(|d| d.preset == preset && d.key == key)
                .map(|d| d.live_points.clone())
            {
                let gid = if let Some(gid) = self.edit_last_stroke.active_curve_gesture {
                    gid
                } else {
                    let gid = self.edit_last_stroke.alloc_gesture_id();
                    self.edit_last_stroke.active_curve_gesture = Some(gid);
                    gid
                };
                self.on_live_brush_curve_edited(key, live_points, true, gid);
            } else if self.edit_last_stroke.enabled {
                let gid = self.edit_last_stroke.active_curve_gesture.take();
                self.engine.cancel_live_edit_preview(gid);
            }
            self.refresh_brush_settings();
        } else {
            self.refresh_brush_settings();
            self.refresh_commands();
        }
        Ok(())
    }

    pub(crate) fn finish_brush_curve_drag(&mut self, key: crate::BrushCurveKey) -> GateResult<bool> {
        let blocked = self.rendering_suspended || self.workspace_read_only() || self.workspace_transition;
        let preset = self.state.brush.preset;
        let will_commit = !blocked && self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref())
            .is_some_and(|d| d.key == key && d.preset == preset && self.tools.curve_points(preset, key).ok().is_some_and(|stored| {
                brush_settings::same_curve_points(&stored, &d.baseline) && !brush_settings::same_curve_points(&d.live_points, &d.baseline)
            }));
        if will_commit {
            if !self.workspace_read_only() && self.has_pending_brush_op() {
                let _ = self.reconfigure_active_brush();
                if self.edit_last_stroke.enabled
                    && let Some(pts) = self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).filter(|d| d.preset == preset && d.key == key).map(|d| d.live_points.clone())
                {
                    let gid = self.edit_last_stroke.active_curve_gesture.unwrap_or_else(|| { let g = self.edit_last_stroke.alloc_gesture_id(); self.edit_last_stroke.active_curve_gesture = Some(g); g });
                    self.on_live_brush_curve_edited(key, pts, true, gid);
                }
                self.refresh_brush_settings();
                if self.queue_outer_brush_end() { return Ok(true); }
            }
            self.check_session_gate()?;
        }
        let Some(drag) = self.brush_settings.as_mut().and_then(|s| s.curve_drag.take_if(|d| d.key == key)) else {
            return Ok(false);
        };
        if will_commit {
            self.commit_brush_curve(preset, key, drag.live_points)?;
        } else {
            let _ = self.reconfigure_active_brush();
            if self.edit_last_stroke.enabled {
                let gid = self.edit_last_stroke.active_curve_gesture.take();
                self.engine.cancel_live_edit_preview(gid);
            }
        }
        self.refresh_brush_settings();
        self.refresh_commands();
        Ok(true)
    }

    pub(crate) fn brush_editable(&self) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && !self.operation.active() && !self.cropping()
    }

    pub(super) fn tool_setting_offered(&self, id: &str) -> bool {
        let base = tool_settings::base_setting(id);
        tool_settings::shown(&self.state.tool_settings, base).is_some()
            || self.layer_interaction.tool == LayerCanvasTool::Paint
                && (tool_settings::only_opens(base) && tool_settings::supports(self.engine.configured_brush(), base) || tool_settings::choice(id).is_some_and(|choice| {
                    tool_settings::supports(self.engine.configured_brush(), choice.id)
                        && (!tool_settings::needs_pixels(id) || self.keeps_offering(id, &self.offers()))
                        && (!tool_settings::is_color_setting(choice.id)
                            || (!self.is_erasing()
                                && tool_settings::paints_color_for(self.state.brush.base, self.engine.configured_brush())))
                })
                    || id == tool_settings::COLOR_MIXING && tool_settings::color_mixing_in_settings_for(self.state.brush.base, self.engine.configured_brush()))
    }

    pub(crate) fn brush_pad(&self) -> Option<crate::toolbar_preview::PadGeometry> {
        self.brush_pad
    }

    pub fn brush_swatch(&mut self, id: u32, known_request: Option<u64>) -> Result<Option<crate::BrushStamp>, String> {
        let space = self.engine.document().composition().color.space;
        let authored = self.tools.brush_in(id, space)?;
        let tool = self.tools.tool_of(id).ok_or("Unknown brush")?;
        self.papers.swatch_brush = Some(id);
        let mut brush = authored.clone();
        if brush.active_picture_colors() && !crate::toolbar_preview::shape_only(tool, &brush) {
            let _ = self.state.colors.load_paint(&mut brush, space);
        }
        self.prepare_brush_tips(&mut brush, false)?;
        if self.loading_brush_masks().any(|(kind, id)| match kind {
            BrushAssetKind::Tip => tip_ids(&authored).any(|tip| tip == id),
            BrushAssetKind::Texture => texture_ids(&authored).any(|texture| texture == id),
        }) { return Ok(None); }
        let preview = crate::toolbar_preview::StampGeometry::swatch(self.tools.preview_of(id)?);
        let key = self.preview_key_with(crate::toolbar_preview::StampPurpose::Swatch(id), brush, Some(preview));
        self.stamp_for(self.state.toolbar_context(), key, known_request, tool)
    }

    pub(super) fn request_settings_save(&mut self) -> Result<(), String> {
        self.request(HostRequestKind::SaveSettings { settings: Box::new(self.state.settings.clone()) })
    }

    fn brush_settings_drag_area(&self, viewport: [f32; 2]) -> crate::session::response_calibration::ResponseArea {
        let [left, right, titlebar] = self.state.workspace.layout.titlebar_insets;
        let layout = self.layout(viewport);
        let phone = &self.state.phone;
        let [safe_left, safe_top, safe_right, safe_bottom] = std::array::from_fn::<f32, 4, _>(|side| phone.insets[side].max(phone.safe_area[side]));
        let workspace_top = layout.groups.iter().map(|group| group.bounds.y).fold(layout.work_area.y, f32::min);
        let top = workspace_top.max(titlebar).max(safe_top);
        let bottom = if layout.status.height > 0. { layout.status.y } else { viewport[1] }.min(viewport[1] - safe_bottom);
        let bounds = Bounds {
            x: safe_left,
            y: top,
            width: (viewport[0] - safe_left - safe_right).max(0.),
            height: (bottom - top).max(0.),
        };
        crate::session::response_calibration::ResponseArea {
            bounds,
            caption_buttons: [
                Bounds { x: 0., y: 0., width: left, height: titlebar },
                Bounds { x: viewport[0] - right, y: 0., width: right, height: titlebar },
            ],
        }
    }

    fn compute_brush_settings_bounds(&self, extent: [f32; 2], viewport: [f32; 2], available: bool) -> (Bounds, bool, bool) {
        if let Some(phone) = self.state.phone_presentation(viewport) {
            let sheet = phone.sheet_layout(true);
            let bounds = if available {
                sheet.open
            } else {
                let area = sheet.open;
                let height = extent[1].clamp(48.0, 96.0).min(area.height);
                Bounds {
                    x: area.x,
                    y: area.y + area.height - height,
                    width: area.width,
                    height,
                }
            };
            return (bounds, false, true);
        }
        let layout = self.layout(viewport);
        let area = self.brush_settings_drag_area(viewport);
        let scale = DrawerScale::floating_panel(viewport);
        let free_width = layout.work_area.width;
        let narrow = free_width < brush_settings::BRUSH_SETTINGS_WIDTH;
        let width = if narrow {
            let target = if viewport[0] < brush_settings::BRUSH_SETTINGS_WIDTH {
                (viewport[0] - 16.0).max(320.0)
            } else {
                free_width.max(brush_settings::BRUSH_SETTINGS_COLUMN_WIDTH)
            };
            target.min(brush_settings::BRUSH_SETTINGS_WIDTH).min(viewport[0])
        } else {
            scale.brush_drawer_width().min(viewport[0])
        };
        let full_height = if narrow { brush_settings::BRUSH_SETTINGS_HEIGHT } else { scale.brush_dialog_height() };
        let height = if available {
            full_height
                .min((area.bounds.height - 24.0).max(200.0))
                .min(area.bounds.height)
        } else {
            let measured = if extent[1] > 0. { extent[1] } else { 56.0 };
            measured.clamp(44.0, 96.0).min(area.bounds.height)
        };
        let origin = self
            .brush_settings
            .as_ref()
            .and_then(|s| (!s.phone).then_some(s.frame.bounds).flatten())
            .map(|b| [b.x, b.y])
            .or(self.state.workspace.layout.brush_settings_position)
            .unwrap_or_else(|| {
                let canvas = layout.work_area;
                let x = (canvas.x + (canvas.width - width) * 0.5).round();
                let centered_y = (canvas.y + (canvas.height - height) * 0.5).round();
                let y = if height <= canvas.height
                    && centered_y >= area.bounds.y
                    && centered_y + height <= area.bounds.y + area.bounds.height
                {
                    centered_y
                } else {
                    area.bounds.y + 12.0
                };
                [x, y]
            });
        let placed = crate::session::response_calibration::FloatingFrame::clamp(
            Bounds { x: origin[0], y: origin[1], width, height },
            area,
        );
        (placed, narrow, false)
    }

    fn command_items(&self, commands: [CommandId; 4]) -> Vec<crate::ToolSetItem> {
        commands.into_iter().map(|command| {
            let state = self.published_command(command);
            state.choice_item(state.label.clone())
        }).collect()
    }

    pub(super) fn taper_choice(&self) -> Option<ToolOption> {
        tool_settings::section_choice(tool_settings::TAPER, MessageId::TOOL_SETTING_TAPER_TYPE, MessageId::TOOL_SETTING_GROUP_TAPER,
            true, &self.state.tool_settings, self.command_items(tool_settings::TAPERS.map(|(_, command, _)| command)), &self.state.localization)
    }

    fn setting_reset(&self, preset: u32, id: &str) -> Result<(tool_settings::SettingEdits, Vec<crate::BrushCurveKey>), String> {
        let brush = self.engine.configured_brush();
        let raw_base = tool_settings::base_setting(id);
        let base = tool_settings::stored(raw_base, brush);
        let defaults = self.tools.defaults_of(preset, base, layer_core::color::RgbSpace::Srgb)?;
        if !self.tool_setting_offered(base) && self.bound_setting(base).is_none() { return Err("This setting is not used by the selected tool".into()); }
        let responses: Vec<_> = tool_settings::dynamics_of(base).map(|entry| entry.id).chain(words::parts_of(base).flat_map(words::PenPart::parts))
            .filter(|&entry| raw_base == id || entry == id).collect();
        if raw_base != id && responses.is_empty() { return Err("This setting is not used by the selected tool".into()); }
        let own = match tool_settings::angle_follow(base) {
            _ if raw_base != id => &[][..],
            Some(follow) => &follow.amounts[..],
            None => std::slice::from_ref(&base),
        };
        let edits = own.iter().chain(&responses)
            .filter_map(|&id| Some((id, tool_settings::value(&defaults, id)?)))
            .filter(|&(id, default)| tool_settings::value(brush, id).is_some_and(|current| current != default))
            .map(|(id, default)| (id.to_owned(), default)).collect();
        let curves = tool_settings::dynamics_of(base).filter(|entry| raw_base == id || entry.id == id).map(|entry| crate::BrushCurveKey::Setting(entry.id))
            .chain(words::parts_of(base).filter(|_| raw_base == id).filter_map(words::PenPart::curve).filter(|key| key.is_channel()));
        Ok((edits, curves.collect()))
    }

    pub(super) fn main_option(&self, choice: &tool_settings::ChoiceSetting, brush: &layer_core::BrushSnapshot) -> ToolOption {
        if choice.toggle { return choice.switch(brush, &self.state.localization); }
        let (tip, own) = tool_settings::tip_of(choice.id);
        if !matches!(own, tool_settings::ANTI_ALIASING | tool_settings::TAPER) { return self.menu_option(choice, brush, false); }
        let localization = &self.state.localization;
        let taper = own == tool_settings::TAPER;
        let soft = taper || tool_settings::part(brush, tip).is_some_and(tool_settings::takes_soft_edges);
        let current = choice.value(brush).min(if soft { u8::MAX } else { 1 });
        ToolOption::Choice {
            id: choice.id, label: localization.text(choice.label), segmented: true, labeled: true, columns: None, beside: None, before: None, heading: None, reset: None,
            items: (choice.options)().into_iter().map(|(value, label)| {
                let enabled = soft || value < 2;
                crate::ToolSetItem {
                    enabled, disabled_reason: (!enabled).then(|| localization.text(MessageId::BRUSH_SETTINGS_ANTI_ALIASING_UNUSABLE)),
                    tooltip: None, label: localization.text(label), icon: tool_settings::TAPERS.iter().find(|(mode, ..)| taper && *mode as u8 == value)
                        .map_or_else(|| tool_settings::ANTI_ALIASING_ICONS[usize::from(value)], |(_, command, _)| command.icon().unwrap_or("select")),
                    action: UiAction::SetToolSetting { id: choice.id.into(), value: f32::from(value) },
                    tap_action: None, selected: value == current, preview: None, changed: false,
                }
            }).collect(),
        }
    }

    fn menu_option(&self, choice: &tool_settings::ChoiceSetting, brush: &layer_core::BrushSnapshot, segmented: bool) -> ToolOption {
        let localization = &self.state.localization;
        let current = choice.value(brush);
        let item = |value: u8, label| crate::ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label, icon: "",
            action: UiAction::SetToolSetting { id: choice.id.into(), value: f32::from(value) },
            tap_action: None, selected: value == current, preview: None, changed: false,
        };
        let items = if tool_settings::angle_follow(choice.id).is_some() {
            tool_settings::follow_items(choice, brush, localization, item)
        } else {
            choice.options_for(brush).into_iter().map(|(value, label)| item(value, localization.text(label))).collect()
        };
        ToolOption::Choice {
            id: choice.id, label: tool_settings::short_name(choice.id, choice.label, localization), segmented,
            labeled: true, columns: None, beside: None, before: None, heading: None, reset: None, items,
        }
    }

    pub(super) fn color_mixing_choice(&self) -> ToolOption {
        ToolOption::Choice {
            id: tool_settings::COLOR_MIXING, label: self.state.localization.text(MessageId::TOOL_ACTION_GROUP_COLOR_MIXING),
            segmented: true, labeled: true, columns: None, beside: None, before: None, heading: None, reset: None,
            items: self.command_items(tool_settings::COLOR_MIXING_COMMANDS),
        }
    }

    pub(super) fn refresh_brush_settings(&mut self) {
        self.keep_shown_library_open();
        let Some((last_viewport, dragging, collapsed_height, page, anchored)) = self
            .brush_settings
            .as_ref()
            .map(|session| (session.last_viewport, session.frame.dragging(), session.collapsed_height.unwrap_or(0.), session.page, session.anchored))
        else {
            self.state.brush_settings = None;
            return;
        };
        let is_library = page == crate::brush_library::LibraryPage::Library;
        let brush_available = self.brush_editable();
        let available = is_library || brush_available;
        let viewport = self.logical_viewport.or(last_viewport);
        let scale = viewport.map_or_else(DrawerScale::dialog, DrawerScale::floating_panel);
        let mut tile_scale = None;
        if anchored {
            if let Some(drawer) = self.state.customization.drawer.as_ref().filter(|d| d.is_picker()) {
                let resolved_vp = viewport.unwrap_or([1440., 900.]);
                tile_scale = drawer.tile_scale(&self.state.workspace.layout, resolved_vp).map(DrawerScale::factor);
                if let Some(viewport) = viewport
                    && let Some(placed) = self.state.customization.drawer_placement(drawer, &self.layout_resolve_input(), viewport, &[])
                {
                    let phone = self.state.phone_presentation(viewport).is_some();
                    let narrow = !phone
                        && !drawer.picker.is_some_and(DrawerPicker::is_single_column)
                        && placed.bounds.width < brush_settings::BRUSH_SETTINGS_MIN_WIDTH;
                    tile_scale = placed.tile_scale;
                    let session = self.brush_settings.as_mut().unwrap();
                    session.frame.bounds = Some(placed.bounds);
                    session.narrow = narrow;
                    session.phone = phone;
                }
            }
        } else if !dragging && let Some(viewport) = viewport {
            let (bounds, narrow, phone) = self.compute_brush_settings_bounds([0., collapsed_height], viewport, available);
            let session = self.brush_settings.as_mut().unwrap();
            session.frame.bounds = Some(bounds);
            session.narrow = narrow;
            session.phone = phone;
        }
        if !anchored && let Some(session) = self.brush_settings.as_ref() {
            tile_scale = floating_brush_settings_scale(session.narrow, session.phone, scale);
        }
        let default_bounds = Bounds {
            x: 280.,
            y: 64.,
            width: scale.brush_drawer_width(),
            height: if available { scale.brush_dialog_height() } else { 56. },
        };
        if is_library {
            let session = self.brush_settings.as_mut().unwrap();
            session.naming = false;
            let mut bounds = session.frame.bounds.unwrap_or(default_bounds);
            if viewport.is_none() && bounds.height <= 96. {
                bounds.height = scale.brush_dialog_height();
            }
            let session_ref = self.brush_settings.as_ref().unwrap();
            let mut view = brush_settings::unavailable_view(
                bounds,
                session_ref.narrow,
                session_ref.phone,
                &self.state.localization,
            );
            view.anchored = session_ref.anchored;
            view.tile_scale = tile_scale;
            view.family = session_ref.family;
            view.available = true;
            view.preset = self.state.brush.preset;
            view.page = crate::brush_library::LibraryPage::Library;
            view.can_back = false;
            if let Some(picker) = session_ref.picker.filter(|p| p.is_tool_picker())
                && let Some(drawer) = self.state.customization.drawer.as_ref()
            {
                let tp = self.build_drawer_picker_view(picker, drawer.anchor);
                view.title = tp.title.clone();
                view.drawer_picker = Some(Arc::new(tp));
            } else {
                let mut library = self.build_brush_library_view(session_ref);
                let group = session_ref.group.clone().filter(|(_, of)| *of == library.shown_list()).and_then(|(group, of)| Some((library.still_chosen(group)?, of)));
                if group.is_none() && self.brush_settings.as_mut().unwrap().group.take().is_some() {
                    library = self.build_brush_library_view(self.brush_settings.as_ref().unwrap());
                }
                view.title = library.eyebrow.clone();
                let brush_history_free = !self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE));
                view.can_undo = brush_history_free && self.brush_history.can(false);
                view.can_redo = brush_history_free && self.brush_history.can(true);
                view.library = Some(Arc::new(library));
                self.brush_settings.as_mut().unwrap().group = group;
            }
            self.state.brush_settings = Some(view);
            return;
        }
        self.brush_settings.as_mut().unwrap().group = None;
        if !brush_available {
            let session = self.brush_settings.as_mut().unwrap();
            session.naming = false;
            let mut bounds = session.frame.bounds.unwrap_or(default_bounds);
            if viewport.is_none() {
                bounds.height = collapsed_height.clamp(44., 96.).max(if collapsed_height > 0. { 0. } else { 56. });
            }
            let mut view = brush_settings::unavailable_view(
                bounds,
                session.narrow,
                session.phone,
                &self.state.localization,
            );
            view.anchored = session.anchored;
            view.tile_scale = tile_scale;
            view.family = session.family;
            let brush_history_free = !self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE));
            view.can_undo = brush_history_free && self.brush_history.can(false);
            view.can_redo = brush_history_free && self.brush_history.can(true);
            view.undo_tooltip = brush_settings::undo_step_tooltip(&self.brush_history, false, &self.state.localization);
            view.redo_tooltip = brush_settings::undo_step_tooltip(&self.brush_history, true, &self.state.localization);
            self.state.brush_settings = Some(view);
            return;
        }
        let preset = self.state.brush.preset;
        let brush_title = self.tools.label(preset, &self.state.localization).unwrap_or_default();
        let session = self.brush_settings.as_mut().unwrap();
        let mut bounds = session.frame.bounds.unwrap_or(default_bounds);
        if viewport.is_none() && bounds.height <= 96. {
            bounds.height = scale.brush_dialog_height();
        }
        if session.settled.as_ref().is_none_or(|(settled, _)| *settled != preset) {
            session.settled = Some((preset, tool_settings::in_use(self.engine.configured_brush())));
            session.pictures = Default::default();
            session.held_responses.clear();
        }
        self.settle_pictures(preset);
        let Some(session) = self.brush_settings.as_ref() else { return };
        let space = self.engine.document().composition().color.space;
        let Ok(base_defaults) = self.tools.defaults_in(preset, space) else {
            self.state.brush_settings = None;
            return;
        };
        let Ok(raw_defaults) = self.tools.type_defaults_in(preset, space) else {
            self.state.brush_settings = None;
            return;
        };
        let Ok(defaults) = self.tools.setting_defaults_in(preset, space) else {
            self.state.brush_settings = None;
            return;
        };
        let default_brush_type = brush_settings::BrushType::of(&base_defaults);
        let brush = self.engine.configured_brush();
        let mut choices = self.state.tool_extra.iter()
            .filter(|option| matches!(option, ToolOption::Choice { id: tool_settings::TAPER, .. }))
            .map(|option| (SettingHome::Smoothing, option.clone())).collect::<Vec<_>>();
        let localization = &self.state.localization;
        let dropdown = |id, label, segmented, items| ToolOption::Choice { id, label, segmented, labeled: true, columns: None, beside: None, before: None, heading: None, reset: None, items };
        let item = |id: &'static str, label, value: u8, selected| crate::ToolSetItem { enabled: true, disabled_reason: None, tooltip: None, label: localization.text(label), icon: "",
            action: UiAction::SetToolSetting { id: id.into(), value: f32::from(value) }, tap_action: None, selected, preview: None, changed: false };
        let stroke = self.stroke_use(self.state.brush.tool, &self.state.colors);
        let prepared = self.prepared_tools_for(preset);
        let authored_mode = prepared.overrides.get(&preset).and_then(|values| values.get("second_mode")).copied()
            .unwrap_or_else(|| f32::from(tool_settings::second_mode_code(&defaults)));
        let choices_for = |brush: &layer_core::BrushSnapshot, offers: &tool_settings::Offers| tool_settings::CHOICES.iter().filter(|choice| {
            !matches!(choice.id, "second_follow" | tool_settings::TAPER)
                && choice.applies(brush)
                && self.keeps_offering(choice.id, offers)
                && (!tool_settings::is_color_setting(choice.id)
                    || (!self.is_erasing() && tool_settings::paints_color_for(self.state.brush.base, brush)))
                && tool_settings::second_tip_shows(self.state.brush.base, choice.id, brush)
                && self.second_tip_setting_applies(choice.id)
                && (choice.id != "squash_direction" || ["roundness", "thickness"].iter().any(|id| tool_settings::supports(brush, id)))
        }).map(|choice| {
            match choice.id {
                "second_mode" => {}
                tool_settings::SECOND_COLOR_SOURCE | tool_settings::PICKUP => return (choice.home, self.menu_option(choice, brush, true)),
                _ => return (choice.home, self.main_option(choice, brush)),
            }
            let current = tool_settings::shown_second_mode(self.state.brush.base, brush, stroke);
            let usable = tool_settings::usable_second_modes(self.state.brush.base, brush, stroke);
            (choice.home, dropdown(choice.id, tool_settings::short_name(choice.id, choice.label, localization), false, choice.options_for(brush).into_iter()
                .map(|(value, label)| {
                    let usable = usable.contains(&value);
                    crate::ToolSetItem {
                        enabled: usable && !(value == current && f32::from(value) != authored_mode),
                        disabled_reason: (!usable).then(|| localization.text(MessageId::BRUSH_SETTINGS_SECOND_TIP_MODE_UNUSABLE)),
                        ..item(choice.id, label, value, value == current)
                    }
                }).collect()))
        }).collect::<Vec<_>>();
        choices.extend(tool_settings::taper_blocked(brush).and_then(|_| self.taper_choice()).map(|taper| (SettingHome::Smoothing, taper)));
        let offers = self.offers();
        choices.extend(choices_for(brush, &offers));
        if tool_settings::color_mixing_in_settings_for(self.state.brush.base, brush) {
            choices.push((SettingHome::Mixing, self.color_mixing_choice()));
        }
        let empty_curves = std::collections::BTreeMap::new();
        let mut live_curves;
        let curves = if let Some(drag) = session.curve_drag.as_ref().filter(|d| d.preset == preset) {
            live_curves = self.tools.curves.get(&preset).cloned().unwrap_or_default();
            live_curves.insert(drag.key, crate::CurveChoice::Points(drag.live_points.clone()));
            &live_curves
        } else {
            self.tools.curves.get(&preset).unwrap_or(&empty_curves)
        };
        let default_curves = self.tools.saved_curves(preset).unwrap_or(&empty_curves);
        let tip_override = prepared.tips.get(&preset);
        let second_tip_override = prepared.second_tips.get(&preset);
        let images = self.tools.images(preset);
        let tip_library = self.papers.tip_entries.as_deref().unwrap_or(&[]);
        let paper_library = self.papers.entries.as_deref().unwrap_or(&[]);
        let document_paper_key = self.active_document_paper_key();
        let resolved_lib = &self.state.library_faces.resolved;
        let set_label = resolved_lib
            .set_of(preset)
            .map(|set| resolved_lib.set_label(&self.tools, set, &self.state.localization))
            .unwrap_or_else(|| tools::group(self.state.brush.base).localized_label(&self.state.localization));
        let actions = if self.layer_interaction.tool == LayerCanvasTool::Paint {
            self.state.tool_actions.iter()
                .filter(|action| action.group() != Some(ToolActionGroup::ColorMixing) && !matches!(action.command, CommandId::EditBrush | CommandId::ResetBrush | CommandId::EditLastStroke))
                .map(|action| {
                    let (enabled, selected) = self.command_flags(action.command);
                    let description = if enabled {
                        Arc::from("")
                    } else {
                        self.command_disabled_reason(action.command)
                            .map(Arc::from)
                            .unwrap_or_else(|| Arc::from(""))
                    };
                    brush_settings::BrushSettingsToolAction {
                        command: action.command,
                        label: action.command.localized_label(&self.state.localization),
                        description,
                        checkable: action.checkable,
                        selected,
                        enabled,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let targets = [TipTarget::Primary, TipTarget::Second];
        let default_textures = targets.map(|target| self.tools.type_texture(preset, target).unwrap_or_default());
        let dormant_textures = targets.map(|target| tool_settings::part(brush, target).is_some_and(|part| tool_settings::takes_texture(part) && !tool_settings::reads_texture(part)));
        let texture_dormant = dormant_textures.contains(&true);
        let second_tip_dormant = tool_settings::waking_second_mode(self.state.brush.base, brush, stroke).is_some();
        let round_dormant = brush.is_stamp() && brush.tip != layer_core::BrushTip::AnalyticEllipse;
        let probes = (texture_dormant || second_tip_dormant || round_dormant).then(|| {
            let mut probe = brush.clone();
            let mut probe_defaults = if texture_dormant { raw_defaults.clone() } else { defaults.clone() };
            tool_settings::wake_second_tip(self.state.brush.base, &mut probe, stroke);
            tool_settings::wake_second_tip(self.state.brush.base, &mut probe_defaults, stroke);
            for (target, texture) in targets.into_iter().zip(&default_textures).zip(dormant_textures).filter_map(|(pair, dormant)| dormant.then_some(pair)) {
                let waking = texture.clone().waking();
                let woken = self.tools.brush_textured(preset, images.with_texture(target, &waking)).ok();
                let grain = woken.as_ref().and_then(|woken| tool_settings::part(woken, target)?.grain.clone()).unwrap_or_default();
                if let Some(part) = tool_settings::part_mut(&mut probe, target) { waking.apply(part); part.grain = Some(grain); }
                if let Some(part) = tool_settings::part_mut(&mut probe_defaults, target) { waking.apply(part); }
            }
            if round_dormant {
                (probe.tip, probe_defaults.tip) = (layer_core::BrushTip::AnalyticEllipse, layer_core::BrushTip::AnalyticEllipse);
            }
            (probe, probe_defaults)
        });
        let dormant_page = |id: &str, home| id == "hardness" || matches!(home, SettingHome::Texture | SettingHome::SecondTip);
        let option_id = |option: &ToolOption| match option {
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => Some(*id),
            _ => None,
        };
        let (dormant_controls, dormant_choices) = probes.as_ref().map_or_else(Default::default, |(probe, _)| {
            let dormant_offers = tool_settings::Offers::of(self.state.brush.base, probe);
            let kept = |id: &str, home| dormant_page(id, home) && self.paint_setting_applies(id, &offers) && self.keeps_offering(id, &dormant_offers);
            (tool_settings::controls_that(self.state.brush.base, probe, localization, kept).into_iter()
                .filter(|control| !self.state.tool_settings.iter().any(|live| live.id == control.id))
                .collect::<Vec<_>>(),
            choices_for(probe, &dormant_offers).into_iter()
                .filter(|(home, option)| option_id(option).is_some_and(|id| dormant_page(id, *home) && !choices.iter().any(|(_, live)| option_id(live) == Some(id))))
                .collect::<Vec<_>>())
        });
        let (probe, probe_defaults) = probes.as_ref().map_or((brush, &defaults), |(probe, probe_defaults)| (probe, probe_defaults));
        let shown = self.shown_brush();
        let pad_ground = self.tools.preview_of(self.state.brush.preset).is_ok_and(|preview| {
            crate::toolbar_preview::pad_mixes_paint(self.state.brush.tool, &shown, &preview)
        });
        let pad_in_color = pad_ground
            || (!crate::toolbar_preview::shape_only(self.state.brush.tool, brush)
                && shown.active_picture_colors());
        let input = BrushSettingsInput {
            preset,
            base_preset: self.state.brush.base,
            title: brush_title,
            set_label,
            name_check: session.naming.then(|| self.tools.name_check(preset, &self.state.localization)).flatten(),
            own: self.tools.brushes.contains_key(&preset),
            share_preferred: self.share_preferred(),
            space,
            paints_color: !self.is_erasing(),
            stroke: self.stroke_use(self.state.brush.tool, &self.state.colors),
            overrides: prepared.overrides.get(&preset),
            has_color_override: self.tools.colors.get(&preset).is_some_and(|colors| !colors.is_empty()),
            has_changes: prepared.has_changes(preset),
            brush,
            defaults: &defaults,
            controls: &self.state.tool_settings,
            choices: &choices,
            dormant: brush_settings::DormantSettings {
                brush: probe,
                defaults: probe_defaults,
                controls: &dormant_controls,
                choices: &dormant_choices,
            },
            actions,
            panel: self.state.key_settings.as_deref().unwrap_or_default(),
            curves,
            default_curves,
            tip_override,
            second_tip_override,
            texture_overrides: [images.texture, images.second_texture],
            default_textures: &default_textures,
            default_brush_type,
            default_style: &base_defaults,
            default_kinds: &raw_defaults,
            offers: &offers,
            tip_library,
            paper_library,
            papers: &self.papers,
            document_paper_key,
            paper_tooth_fallback: self.engine.document().nearest_paper_binding(self.engine.document().working.target).is_none(),
            pad_in_color,
            pad_ground,
            meta: self.tools.brushes.get(&preset).and_then(|own| own.meta.as_ref()),
            bounds,
            viewport,
        };
        let mut view = brush_settings::view(input, session, &self.brush_history, &self.state.localization);
        if self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE)) {
            (view.can_undo, view.can_redo) = (false, false);
        }
        view.tile_scale = tile_scale;
        if session.library_sheet.is_some() {
            view.library = Some(Arc::new(self.build_brush_library_view(session)));
        }
        if let Some(session) = self.brush_settings.as_mut()
            && session.pictures.open.is_some_and(|library| view.pictures(library).is_none())
        {
            session.pictures.open = None;
        }
        if self.state.command_available(CommandId::EditLastStroke) {
            view.edit_last_stroke = Some(self.edit_last_stroke_bar());
        }
        self.state.brush_settings = Some(view);
    }

    fn pen_input_in_use(&self, preset: u32, pen_input: crate::PenInput) -> bool {
        let brush = self.engine.configured_brush();
        let has_binding = self.state.tool_settings.iter().any(|setting| {
            tool_settings::supports_dynamic(brush, setting.id)
                && tool_settings::dynamics_by(setting.id, pen_input).map(|entry| entry.id).chain(words::amount_by(brush, setting.id, pen_input))
                    .any(|id| tool_settings::value(brush, id).is_some_and(|value| value != 0.0))
        });
        if has_binding {
            return true;
        }
        let empty = std::collections::BTreeMap::new();
        let live = self.tools.curves.get(&preset).unwrap_or(&empty);
        if live.keys().any(|key| key.is_setting() && key.input() == pen_input) {
            return true;
        }
        let saved = self.tools.saved_curves(preset).unwrap_or(&empty);
        let space = self.engine.document().composition().color.space;
        let Ok(defaults) = self.tools.type_defaults_in(preset, space) else {
            return false;
        };
        brush_settings::shared_curve_changed(self.state.brush.base, live, saved, &defaults, pen_input)
    }
}

fn tip_ids(brush: &layer_core::BrushSnapshot) -> impl Iterator<Item = &str> {
    let second_color = brush.active_second_color().into_iter().flat_map(|c| c.tip.assets().iter().take(1));
    let second_brush = brush.active_second_brush().into_iter().flat_map(|s| s.brush.tip.assets().iter());
    brush.tip.assets().iter().chain(second_color).chain(second_brush)
        .filter_map(|asset| layer_core::tip_masks::tip_id_from_asset(&asset.0))
}

fn texture_ids(brush: &layer_core::BrushSnapshot) -> impl Iterator<Item = &str> {
    [Some(brush), brush.active_second_brush().map(|s| s.brush.as_ref())]
        .into_iter()
        .flatten()
        .filter_map(|part| part.grain.as_ref()?.texture.as_ref())
        .filter_map(|asset| layer_core::paper::paper_id_from_asset(&asset.0))
}
