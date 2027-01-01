//! Validated workspace adoption, without replaying document/tool commands.
use super::*;

impl Default for EditingState {
    fn default() -> Self { Self::new_localized(&Localizer::shared(UiLanguage::English)) }
}
fn legacy_set_order(raw_tools: &serde_json::Value, memory: &ToolMemory) -> Option<Vec<crate::brush_library::SetKey>> {
    if !memory.set_order.is_empty() { return None; }
    let family_layouts: std::collections::BTreeMap<crate::brush_library::BrushSetFamily, Vec<crate::brush_library::SetKey>> = raw_tools
        .get("family_layouts")
        .and_then(serde_json::Value::as_object)
        .map(|obj| obj.iter().filter_map(|(k, v)| {
            let family = serde_json::from_value(serde_json::Value::String(k.clone())).ok()?;
            let list = v.as_array()?.iter().filter_map(|e| serde_json::from_value(e.clone()).ok()).collect();
            Some((family, list))
        }).collect())
        .unwrap_or_default();
    let layouts: std::collections::BTreeMap<Tool, Vec<crate::brush_library::SetKey>> = raw_tools
        .get("layouts")
        .and_then(serde_json::Value::as_object)
        .map(|obj| obj.iter().filter_map(|(k, v)| {
            let tool = serde_json::from_value(serde_json::Value::String(k.clone())).ok()?;
            let list = v.as_array()?.iter().filter_map(|e| serde_json::from_value(e.clone()).ok()).collect();
            Some((crate::brush_library::library_tool(tool), list))
        }).collect())
        .unwrap_or_default();
    if family_layouts.is_empty() && layouts.is_empty() { return None; }
    let seeded = crate::brush_library::seed_set_order_from_legacy(memory, &family_layouts, &layouts);
    (seeded != crate::brush_library::default_set_order(memory)).then_some(seeded)
}
impl EditingState {
    pub fn restore(saved: &str, localization: &Localizer) -> Self {
        let mut value: serde_json::Value = serde_json::from_str(saved).unwrap_or_default();
        let readable = |settings: &mut serde_json::Value| if let Some(settings) = settings.as_object_mut() {
            settings.retain(|id, _| crate::tool_settings::readable(id));
        };
        if let Some(overrides) = value.pointer_mut("/tools/overrides").and_then(serde_json::Value::as_object_mut) {
            overrides.values_mut().for_each(readable);
        }
        if let Some(eraser_values) = value.pointer_mut("/tools/eraser_values").and_then(serde_json::Value::as_object_mut) {
            eraser_values.values_mut().for_each(readable);
        }
        if let Some(brushes) = value.pointer_mut("/tools/brushes").and_then(serde_json::Value::as_object_mut) {
            brushes.values_mut().filter_map(|brush| brush.get_mut("settings")).for_each(readable);
        }
        if value["version"].as_u64() == Some(1) {
            if let Some(choices) = value.pointer_mut("/tool_slots/choices").and_then(serde_json::Value::as_object_mut)
                && let Some(lasso_fill) = choices.remove("lasso_fill") {
                choices.entry("fill").or_insert(lasso_fill);
            }
            if let Some(sources) = value["region_sources"].as_array_mut().filter(|sources| sources.len() == 2) {
                sources.push(serde_json::to_value(RegionSource::Auto).unwrap());
            }
            if let Some(values) = value["region_values"].as_object()
                && let Some(smoothing) = values.get("smoothing").and_then(|v| v.as_f64())
                && value.get("region_smooth_edges").is_none() {
                value["region_smooth_edges"] = (smoothing > 0.).into();
            }
        }
        if value.get("region_close_gaps").is_none()
            && value["region_values"]["gap_closing"].as_f64().is_some_and(|v| v.is_finite() && v > 0.) {
            value["region_close_gaps"] = true.into();
        }
        if value.get("region_edges").is_none()
            && let Some(offset) = value["region_values"]["expansion"].as_f64().filter(|v| *v != 0. && v.fract() == 0. && v.abs() <= layer_render::RegionRefinement::MAX_EDGE_OFFSET as f64) {
            value["region_edges"] = serde_json::to_value(layer_core::RegionEdges::GrowShrink(offset as i32)).unwrap();
        }
        if let Some(raw_tools) = value.get("tools").cloned()
            && let Ok(mut memory) = serde_json::from_value::<ToolMemory>(raw_tools.clone())
        {
            memory.drop_unreadable();
            if let Some(order) = legacy_set_order(&raw_tools, &memory) {
                memory.set_order = order;
            }
            let mut preset = value.get("preset").and_then(serde_json::Value::as_u64).and_then(|v| u32::try_from(v).ok());
            let mut eraser_active = value.get("eraser_active").and_then(serde_json::Value::as_u64).and_then(|v| u32::try_from(v).ok());
            let mut slots = value.get("tool_slots").and_then(|v| serde_json::from_value::<ToolSlotMemory>(v.clone()).ok());
            Self::repair_dependent_parts(&mut memory, &mut preset, &mut eraser_active, slots.as_mut());
            if let Some(p) = preset { value["preset"] = p.into(); }
            if let Some(id) = eraser_active { value["eraser_active"] = id.into(); }
            else if let Some(obj) = value.as_object_mut() { obj.remove("eraser_active"); }
            if let Some(s) = slots { value["tool_slots"] = serde_json::to_value(s).unwrap(); }
            value["tools"] = serde_json::to_value(memory).unwrap();
        }
        let canvas_parallel = value.pointer("/canvas_tool/ruler/kind").and_then(serde_json::Value::as_str) == Some("parallel");
        let mut restored = crate::saved_state::restore_fields(value, || Self::new_localized(localization), |state| state.validate().is_ok());
        restored.tool_slots.ruler_parallel |= canvas_parallel;
        restored.version = 4;
        restored.tools.refresh_all_compiled_curves();
        restored
    }
    pub fn repair_dependent_choices(&mut self) {
        let mut preset = Some(self.preset);
        Self::repair_dependent_parts(&mut self.tools, &mut preset, &mut self.eraser_active, Some(&mut self.tool_slots));
        if let Some(p) = preset { self.preset = p; }
    }
    pub(crate) fn repair_tool_slots(slots: &mut ToolSlotMemory, tools: &ToolMemory, resolved: &crate::brush_library::ResolvedLibrary) {
        for variant in slots.choices.values_mut() {
            if let ToolVariant::BrushPreset { id } = *variant
                && !tools.exists(id)
                && let Some(&base) = tools.deleted.get(&id)
            {
                *variant = ToolVariant::BrushPreset { id: base };
            }
        }
        slots.choices.retain(|slot, v| slot.member_in_library(*v, tools, resolved).is_some());
    }
    fn repair_dependent_parts(tools: &mut ToolMemory, preset: &mut Option<u32>, eraser_active: &mut Option<u32>, tool_slots: Option<&mut ToolSlotMemory>) {
        let resolved = crate::brush_library::ResolvedLibrary::of(tools);
        let fallback = |id: u32, tools: &ToolMemory| tools.exists(id).then_some(id).or_else(|| tools.deleted.get(&id).copied().filter(|&b| tools.exists(b)));
        fn retain_map<K: Copy + Ord>(map: &mut std::collections::BTreeMap<K, u32>, mut map_id: impl FnMut(K, u32) -> Option<u32>) {
            map.retain(|&k, id| map_id(k, *id).is_some_and(|next| { *id = next; true }));
        }
        let brushes = &tools.brushes;
        tools.recent.retain(|&id| tools::preset(id).is_ok() || brushes.contains_key(&id));
        let mut tools_map = std::mem::take(&mut tools.tools);
        retain_map(&mut tools_map, |t, id| fallback(id, tools).filter(|&b| tools.valid_tool_brush_in(&resolved, t, b)));
        tools.tools = tools_map;
        let mut groups_map = std::mem::take(&mut tools.groups);
        retain_map(&mut groups_map, |g, id| fallback(id, tools).filter(|&b| tools.effective_set(&resolved, b) == Some(crate::brush_library::SetKey::Builtin(g))));
        tools.groups = groups_map;
        let mut sets_map = std::mem::take(&mut tools.remembered_sets);
        retain_map(&mut sets_map, |s, id| fallback(id, tools).filter(|&b| tools.effective_set(&resolved, b) == Some(s)));
        tools.remembered_sets = sets_map;
        tools.drawing = tools.drawing.and_then(|id| fallback(id, tools)).filter(|&id| resolved.brush_family(tools, id) == Some(crate::BrushSetFamily::Drawing));
        tools.sculpt = tools.sculpt.and_then(|id| fallback(id, tools)).filter(|&id| resolved.brush_family(tools, id) == Some(crate::BrushSetFamily::Sculpt));
        tools.prune_eraser_state(true);
        *eraser_active = if *preset == Some(layer_core::DefaultBrushPreset::Eraser as u32) {
            eraser_active.and_then(|id| fallback(id, tools)).filter(|&id| tools.can_erase(id))
        } else {
            None
        };
        if let Some(p) = preset && !tools.exists(*p) {
            *p = fallback(*p, tools).or_else(|| Some(tools.tool_in(&resolved, Tool::Pencil)).filter(|&id| tools.exists(id))).unwrap_or(layer_core::DefaultBrushPreset::Pencil as u32);
        }
        if let Some(slots) = tool_slots { Self::repair_tool_slots(slots, tools, &resolved); }
    }
    pub fn new_localized(localization: &Localizer) -> Self {
        let region = region_tools::RegionTools::default();
        let layer = art_layers::LayerInteraction::default();
        let mut color_library = ColorLibrary::fresh(&localization.text(MessageId::CREATION_PALETTE_MY_COLORS));
        color_library.ensure_starters_localized(localization);
        Self {
            version: 4,
            preset: layer_core::DefaultBrushPreset::Pencil as u32,
            eraser_active: None,
            tools: ToolMemory::default(),
            tool_slots: ToolSlotMemory::default(),
            colors: ColorState::default(),
            mask_colors: selection_masks::SelectionMasks::default().colors,
            color_library,
            canvas_tool: LayerCanvasTool::Paint,
            selection: SelectionOptions::default(),
            region_values: region.values(),
            region_sources: region.source,
            region_stop_at_colors: region.stop_at_colors,
            fill_areas:region.fill_areas,
            region_close_gaps: region.refinement.close_gaps,
            region_gap_reach:None,
            region_edges: region.refinement.edges,
            fill_scope: region.scope,
            region_smooth_edges: region.refinement.smooth_edges,
            gradient: layer.gradient,
            figure: layer.figure,
        }
    }
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        self.tools.validate()?;
        let resolved = crate::brush_library::ResolvedLibrary::of(&self.tools);
        for (slot, variant) in &self.tool_slots.choices {
            if slot.member_in_library(*variant, &self.tools, &resolved).is_none() {
                return Err("Invalid remembered tool variant".into());
            }
        }
        self.selection.validate()?;
        if let Some(gradient)=&self.gradient.definition {gradient.validate()?;}
        if let LayerCanvasTool::Selection { kind } = self.canvas_tool
            && !matches!(kind, SelectionTool::Rectangle | SelectionTool::Ellipse | SelectionTool::Polygon | SelectionTool::Brush | SelectionTool::Tonal) {
            return Err("Invalid geometric selection tool".into());
        }
        self.colors.validate()?;
        self.mask_colors.validate()?;
        self.color_library.validate()?;
        if let Some(id) = self.eraser_active
            && (self.preset != layer_core::DefaultBrushPreset::Eraser as u32 || !self.tools.can_erase(id))
        {
            return Err("Invalid active eraser".into());
        }
        let mut brush = self.tools.brush(self.preset)?;
        self.colors.load_paint(&mut brush, layer_core::color::RgbSpace::Srgb)?;
        brush.validate().map_err(error)?;
        if !(layer_render::RegionRefinement { edges:self.region_edges, ..Default::default() }).is_valid() { return Err("Invalid region edges".into()); }
        if self.region_gap_reach.is_some_and(|reach|!layer_render::RegionGapMasks::STOPS[1..].contains(&reach)) {return Err("Invalid fill gap reach".into());}
        let mut region = region_tools::RegionTools::default();
        for (id, &value) in &self.region_values { region.restore_value(id, value)?; }
        Ok(())
    }

}
impl WorkspaceCapture {
    pub fn from_template(layout: &DockLayout) -> Result<Self, String> {
        layout.validate()?;
        Ok(Self {
            history: LayoutEdit::starting(layout),
            working: WorkspaceWorkingState::default(),
        })
    }
    pub fn validate_structure(&self) -> Result<(), WorkspaceValidationError> {
        PreparedWorkspace::new(self.clone()).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkspaceAccess {
    #[default]
    Writable,
    Loading,
    Checking,
    OwnerLost,
    Closed,
}

pub struct PreparedWorkspace {
    capture: WorkspaceCapture,
}
impl PreparedWorkspace {
    pub fn new(capture: WorkspaceCapture) -> Result<Self, WorkspaceValidationError> {
        capture.history.validate()?;
        Ok(Self { capture })
    }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub fn finish_workspace_startup(&mut self) -> UiChange {
        let navigation = self.camera_navigation_revision();
        self.state.workspace_ready = true;
        let (_, followed) = self.sync_work_area();
        let fit = self.fit_initial_view();
        if fit { self.sync_camera(); }
        self.automatic_camera_revision = self.state.camera.revision.checked_sub(navigation)
            .expect("Camera revision moved backwards");
        self.changed(regions::LAYOUT | if fit || followed { regions::CAMERA } else { 0 }, fit || followed)
    }
    /// An `exact_name` is a typed name and must not collide; library copies
    /// otherwise receive an unused name.
    pub fn install_workspace_toolbar(
        &mut self,
        mut config: PanelConfig,
        replace: Option<Panel>,
        group: Option<u32>,
        exact_name: bool,
    ) -> Result<(Panel, UiChange), String> {
        self.require_workspace_idle()?;
        config.id = Panel::Toolbar;
        config.validate()?;
        let PanelContent::Toolbar { name, tiles } = &config.content else {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_CHOOSE_A_TOOLBAR).to_string());
        };
        let title = name.clone().unwrap_or_else(|| config.id.localized_label(self.localization()).to_string());
        let name = &title;
        let controls: Vec<_> = tiles.iter().map(|t| t.control).collect();
        let before = self.state.workspace.snapshot();
        let mut layout = before.layout.clone();
        if exact_name {
            layout.toolbar_name_refusal(name, replace).map_err(|reason| reason.message(self.localization()).to_string())?;
        }
        let panel = if let Some(panel) = replace {
            layout.panel(panel)?;
            if panel.kind() != PanelKind::Tiles {
                return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_CHOOSE_A_TOOLBAR_TO_REPLACE).to_string());
            }
            let name = if layout.check_toolbar_name(name, Some(panel)).is_ok() {
                name.clone()
            } else {
                layout.unused_toolbar_name(name)
            };
            layout
                .panels
                .iter_mut()
                .find(|p| p.id == panel)
                .unwrap()
                .tiles_mut()?
                .clear();
            layout.rename_toolbar(panel, &name)?;
            if !controls.is_empty() {
                layout.insert_tools(panel, None, &controls)?;
            }
            panel
        } else {
            let name = layout.unused_toolbar_name(name);
            layout.add_toolbar(group, &name, &controls)?
        };
        let added = layout.panels.iter_mut().find(|p| p.id == panel).unwrap();
        added.tile_style = config.tile_style;
        added.hide_tab = config.hide_tab;
        layout.validate()?;
        let description = LayoutChange::panels(
            if replace.is_some() { LayoutPanelAction::Replaced } else { LayoutPanelAction::Added },
            vec![workspace::description::panel_name(&layout, panel)],
        );
        self.mutate_session(|m| {
            m.workspace.layout = layout;
            m.workspace_history.record_named(before, m.workspace, description);
        })
        .map_err(|error| match error {
            GateError::Deferred => self
                .localization()
                .text(MessageId::WORKSPACE_REFUSAL_SESSION_A_WORKSPACE_CHANGE_IS_ALREADY_IN_PROGRESS)
                .to_string(),
            GateError::Failed(message) => message,
        })?;
        let _ = self.close_quick_menu_internal(true);
        self.state.customization = CustomizationState::default();
        let followed = self.follow_work_area();
        self.refresh_commands();
        Ok((
            panel,
            self.changed(
                regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS,
                false,
            ).merged(followed),
        ))
    }
    pub fn refuse_phone_workspace_switch(&mut self) -> UiChange {
        let Some(pending) = self.state.phone.pending_workspace_switch.take() else {
            return UiChange::default();
        };
        self.state.phone.last_workspace_switch = Some(crate::PhoneWorkspaceSwitchEvent {
            seq: pending.seq,
            from_index: pending.from_index,
            target_index: pending.target_index,
            outcome: crate::PhoneWorkspaceSwitchOutcome::Refused,
        });
        self.changed(regions::LAYOUT, false)
    }

    pub fn configure_workspace_manager(
        &mut self,
        workspace: ManagedWorkspace,
    ) -> Result<UiChange, String> {
        workspace.baseline.validate()?;
        let preset = WorkspacePreset::for_workspace_id(&workspace.id);
        let id_changed = self.managed_workspace.as_ref().is_some_and(|w| w.id != workspace.id);
        let preset_changed = self.state.phone.preset != preset;
        self.state.phone.preset = preset;
        if id_changed {
            self.controls.bump_adoption_serial();
        }
        let pending_resolved = if let Some(pending) = self.state.phone.pending_workspace_switch.as_ref() {
            if pending.target == workspace.id {
                let pending = self.state.phone.pending_workspace_switch.take().unwrap();
                self.state.phone.last_workspace_switch = Some(crate::PhoneWorkspaceSwitchEvent {
                    seq: pending.seq,
                    from_index: pending.from_index,
                    target_index: pending.target_index,
                    outcome: crate::PhoneWorkspaceSwitchOutcome::Committed,
                });
                true
            } else if workspace.id != pending.from || !workspace.switcher.iter().any(|c| c.id == pending.target) {
                let pending = self.state.phone.pending_workspace_switch.take().unwrap();
                self.state.phone.last_workspace_switch = Some(crate::PhoneWorkspaceSwitchEvent {
                    seq: pending.seq,
                    from_index: pending.from_index,
                    target_index: pending.target_index,
                    outcome: crate::PhoneWorkspaceSwitchOutcome::Refused,
                });
                true
            } else {
                false
            }
        } else {
            false
        };
        self.managed_workspace = Some(workspace);
        self.refresh_commands();
        Ok(self.changed(
            regions::COMMANDS
                | if preset_changed { regions::LAYOUT | regions::CUSTOMIZATION } else { 0 }
                | if pending_resolved { regions::LAYOUT } else { 0 },
            false,
        ))
    }
    pub fn begin_workspace_transition(&mut self) -> Result<(), String> {
        self.require_workspace_idle()?;
        if self.workspace_transition {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_A_WORKSPACE_CHANGE_IS_ALREADY_IN_PROGRESS).to_string());
        }
        let cancelled = self.cancel_edge_contact()?;
        self.defer_publication(cancelled);
        self.workspace_transition = true;
        Ok(())
    }
    pub fn set_workspace_access(&mut self, access: WorkspaceAccess) -> UiChange {
        let previous = self.workspace_access;
        if previous == access {
            return UiChange::default();
        }
        self.workspace_access = access;
        self.refresh_commands();
        let mut change = self.changed(regions::COMMANDS, false);
        match access {
            WorkspaceAccess::Writable => {
                change = change.merged(self.drain_queued_brush_actions());
            }
            WorkspaceAccess::OwnerLost => {
                if self.discard_queued_brush_inputs() {
                    self.notify(self.workspace_read_only_error());
                    change = change.merged(self.changed(regions::BRUSH | regions::HOST, false));
                }
            }
            WorkspaceAccess::Closed => {
                if previous != WorkspaceAccess::Writable {
                    self.discard_queued_brush_inputs();
                }
            }
            WorkspaceAccess::Loading | WorkspaceAccess::Checking => {}
        }
        change
    }
    pub fn workspace_access(&self) -> WorkspaceAccess {
        self.workspace_access
    }
    pub fn workspace_read_only(&self) -> bool {
        self.workspace_access != WorkspaceAccess::Writable
    }
    pub(crate) fn workspace_read_only_error(&self) -> &'static str {
        match self.workspace_access {
            WorkspaceAccess::OwnerLost => "Workspace ownership needs recovery. Use Save as New Workspace or export a backup.",
            WorkspaceAccess::Writable | WorkspaceAccess::Loading | WorkspaceAccess::Checking | WorkspaceAccess::Closed => {
                "The workspace is still loading. Try again when it is ready."
            }
        }
    }
    pub fn end_workspace_transition(&mut self) {
        self.workspace_transition = false;
        let refused = self.refuse_phone_workspace_switch();
        if refused.regions != 0 {
            self.defer_publication(refused);
        }
    }
    pub(super) fn workspace_gestures_idle(&self)->bool {
        self.workspace_history.gesture_start().is_none() && !self.bubble_state.moving()
            && self.workspace_drag.is_none() && self.divider_drag.is_none() && self.floating_resize.is_none()
            && self.interaction.pointer.is_none() && self.navigator_drag.is_none()
    }
    pub fn require_workspace_idle(&self)->Result<(),String> {
        self.require_document_snapshot_idle()?;
        if self.workspace_gestures_idle() && !self.state.document_file.busy {Ok(())}
        else {Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_FINISH_THE_CURRENT_INTERACTION_BEFORE_SWITCHING_WORKSPACES).to_string())}
    }
    pub fn editing_state(&self) -> EditingState {
        let restore_tool = |restore: crate::interaction::Restore| match restore {
            crate::interaction::Restore::Tool(choice) => Some(choice),
            _ => None,
        };
        let base = self.interaction.hold_base
            .or_else(|| self.interaction.spring.as_ref().and_then(|spring| restore_tool(spring.restore)))
            .or_else(|| self.interaction.restores.iter().rev().find_map(|restore| restore_tool(*restore)));
        let choice = base.unwrap_or_else(|| crate::interaction::ToolChoice {
            canvas: self.eyedropper.picking.previous
                .or(self.operation.transform_previous())
                .or(self.operation.crop.as_ref().map(|crop| crop.previous()))
                .or(self.operation.edge.as_ref().map(|edge| edge.previous()))
                .unwrap_or(self.layer_interaction.tool),
            preset: self.state.brush.preset,
            erasing: self.is_erasing(),
        });
        let (canvas_tool, preset, erasing) = (choice.canvas, choice.preset, choice.erasing);
        let mut tools = self.tools.clone();
        if base.is_some() {
            if erasing { tools.remember_eraser(preset); } else { tools.remember(preset); }
        }
        let needs_fallback = erasing && (tools.is_borrowed_eraser(preset) || !tools.legacy_readable_eraser(preset));
        let saved_preset = if needs_fallback { layer_core::DefaultBrushPreset::Eraser as u32 } else { preset };
        use control_offers::SettingStart as S;
        let color_ctx = self.color_edit_context();
        let mut selection = self.selection_tools.options.clone();
        let mut region_values = self.region_tools.values();
        region_values.insert("tolerance".into(), self.settled_fill_options().0);
        let mut region_edges = self.region_tools.refinement.edges;
        for edit in &self.controls.active_settings {
            let control_offers::SettingEditKind::Setting { start: Some(start), .. } = edit.kind else { continue };
            match start {
                S::TonalSoftness(v) => selection.tonal.softness = v,
                S::TonalCustom(i, v) => selection.tonal.custom[i] = v,
                S::SelBrushSize(v) => selection.brush.size = v,
                S::SelBrushHardness(v) => selection.brush.hardness = v,
                S::SelBrushOpacity(v) => selection.brush.opacity = v,
                S::SelRatio(i, v) => selection.ratio[i] = v,
                S::SelSize(i, v) => selection.size[i] = v,
                S::SelFeather(v) => selection.feather = v,
                S::SelSnap { polygon: true, distance } => selection.polygon.distance = distance,
                S::SelSnap { polygon: false, distance } => selection.lasso.distance = distance,
                S::RegionValue(id, v) => { region_values.insert(id.into(), v); }
                S::RegionEdges(edges) => {
                    region_edges = edges;
                    region_values.insert("edge_offset".into(), match edges { layer_render::RegionEdges::GrowShrink(v) => v as f32, _ => 0. });
                }
                _ => {}
            }
        }
        EditingState {
            version: 4,
            preset: saved_preset,
            eraser_active: needs_fallback.then_some(preset),
            tools,
            tool_slots: ToolSlotMemory { ruler_parallel: self.rulers.parallel, ..self.state.tool_slots.clone() },
            colors: self.color_history.committed_colors(false, &self.state.colors, color_ctx).unwrap_or(&self.state.colors).clone(),
            mask_colors: self.color_history.committed_colors(true, &self.selection_masks.colors, color_ctx).unwrap_or(&self.selection_masks.colors).clone(),
            color_library: self.state.color_library.clone(),
            canvas_tool,
            selection,
            region_values,
            region_sources: self.region_tools.source,
            region_stop_at_colors: self.region_tools.stop_at_colors,
            fill_areas:self.region_tools.fill_areas,
            region_close_gaps: self.settled_fill_options().2,
            region_gap_reach:self.settled_fill_options().1,
            region_edges,
            fill_scope: self.region_tools.scope,
            region_smooth_edges: self.region_tools.refinement.smooth_edges,
            gradient: self.layer_interaction.gradient_before.as_ref().unwrap_or(&self.layer_interaction.gradient).clone(),
            figure: self.layer_interaction.figure,
        }
    }
    pub fn adopted_editing(&self, mut state: EditingState) -> Result<EditingState, String> {
        state.validate().map_err(|reason| reason.message(self.localization()))?;
        let color = self.engine.document().composition().color;
        state.colors.set_rgb_space(color.space)?;
        state.colors.set_document_depth(color.depth)?;
        state.mask_colors.set_document_depth(layer_core::color::SampleDepth::U8)?;
        state.region_values = self.region_tools_of(&state)?.values();
        if state.canvas_tool.picks_color() { state.canvas_tool = LayerCanvasTool::Paint; }
        Ok(state)
    }
    fn region_tools_of(&self, state: &EditingState) -> Result<region_tools::RegionTools, String> {
        let mut region = region_tools::RegionTools::default();
        for (id, &value) in &state.region_values { region.restore_value(id, value).map_err(|reason| reason.message(self.localization()))?; }
        region.source = state.region_sources;
        region.stop_at_colors = state.region_stop_at_colors;
        region.fill_areas=state.fill_areas;
        region.refinement.close_gaps = state.region_close_gaps;
        region.gap_reach=state.region_gap_reach;
        region.refinement.edges = state.region_edges;
        region.scope = state.fill_scope;
        region.refinement.smooth_edges = state.region_smooth_edges;
        Ok(region)
    }
    pub fn restore_editing(&mut self, state: EditingState) -> Result<UiChange, String> {
        self.require_workspace_idle()?;
        let state = self.adopted_editing(state)?;
        let space = self.engine.document().composition().color.space;
        let prev_preset = self.state.brush.preset;
        let prev_tool = self.state.brush.tool;
        let prev_brush = self.tools.brush_in_for(prev_preset, space, prev_tool == Tool::Eraser).ok();
        let resolved_lib = crate::brush_library::ResolvedLibrary::of(&state.tools);
        let (active_preset, active_erasing) = if let Some(id) = state.eraser_active
            && state.preset == layer_core::DefaultBrushPreset::Eraser as u32
        {
            let resolved_id = if state.tools.can_erase(id) {
                id
            } else {
                state.tools.native_eraser_in(&resolved_lib).unwrap_or(layer_core::DefaultBrushPreset::Eraser as u32)
            };
            (resolved_id, true)
        } else {
            (state.preset, state.tools.is_native_eraser(state.preset))
        };
        let mut brush = state.tools.brush_in_for(active_preset, space, active_erasing)?;
        let next_brush = Some(brush.clone());
        let base = state.tools.base_id(active_preset);
        let resolved_tool = if active_erasing {
            Tool::Eraser
        } else {
            state.tools.tool_of(active_preset).unwrap_or_else(|| tools::tool(base))
        };
        let tool = stroke_paint(resolved_tool, &state.colors, space, &mut brush)?;
        let mut region = self.region_tools_of(&state)?;
        region.last_fill = self.region_tools.last_fill;
        let requests_before = self.state.requests.len();
        self.prepare_brush_tips(&mut brush, true)?;
        let (brush_changed, tool_changed) = (prev_preset != active_preset || prev_tool != resolved_tool || prev_brush != next_brush, self.layer_interaction.tool != state.canvas_tool);
        if brush_changed || tool_changed {
            self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| (brush_changed && s.holds_brush(e)) || (tool_changed && s.holds_tool(e)))?;
        }
        let paint_color = state.colors.primary_for(&brush);
        self.engine.set_brush(brush.clone()).map_err(error)?;
        self.engine.set_paint_color(paint_color);
        self.state.brush = BrushState { preset: active_preset, base, tool: resolved_tool,
            diameter: brush.diameter, opacity: brush.opacity, color: state.colors.preview(state.colors.definition()) };
        self.tool_origin = None;
        self.rulers.parallel = state.tool_slots.ruler_parallel;
        if let LayerCanvasTool::Ruler { kind } = state.canvas_tool {
            self.rulers.kind = kind;
        }
        if let Some(shape) = [
            state.tool_slots.choices.get(&ToolSlotId::Text).copied(),
            state.tool_slots.fill_and_shape,
        ].into_iter().flatten().find_map(|v| match v {
            ToolVariant::Balloon { shape } => Some(shape),
            _ => None,
        }) {
            self.balloons.options.shape = shape;
            self.state.layer_tools.balloon_shape = shape;
        }
        self.sync_restore_editing(state.tools, state.tool_slots);
        if prev_preset != active_preset || prev_tool != resolved_tool || prev_brush != next_brush {
            self.on_live_brush_switched();
        }
        self.state.colors = state.colors;
        self.state.color_library = state.color_library;
        self.selection_masks.colors = state.mask_colors;
        self.forget_paint_history();
        self.layer_interaction.tool = state.canvas_tool;
        self.state.layer_tools.tool = self.layer_interaction.tool;
        self.layer_interaction.gradient = state.gradient;
        self.layer_interaction.figure = state.figure;
        self.selection_tools.options = state.selection;
        *self.region_tools = region;
        self.engine.set_tool(tool);
        self.refresh_tools();
        self.refresh_commands();
        let mut changed = regions::BRUSH | regions::DOCUMENT | regions::COMMANDS;
        if self.state.requests.len() > requests_before {
            changed |= regions::HOST;
        }
        Ok(self.changed(changed, true))
    }
    pub fn workspace_working_state(&self) -> WorkspaceWorkingState {
        WorkspaceWorkingState { version: 1,
            zen_mode: self.workspace_preview.as_ref().unwrap_or(&self.state.workspace).zen_mode }
    }

    /// Reset every preset override, including inactive tools.
    /// Keep the current color, selected tool, layout and document history.
    pub fn reset_brushes(&mut self) -> Result<UiChange, String> {
        self.require_workspace_idle()?;
        if self.workspace_preview.is_some() {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_FINISH_PREVIEWING_THE_WORKSPACE_FIRST).to_string());
        }
        if !self.occupied_brush_presets().is_empty() { return Ok(UiChange::default()); }
        if self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::ResetBrushes) {
            return Ok(UiChange::default());
        }
        match self.reset_brushes_inner() {
            Ok(change) => Ok(change),
            Err(GateError::Deferred) => {
                self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::ResetBrushes);
                Ok(UiChange::default())
            }
            Err(GateError::Failed(message)) => Err(message),
        }
    }

    fn reset_brushes_inner(&mut self) -> GateResult<UiChange> {
        if !self.tools.has_any_changes() {
            return Ok(UiChange::default());
        }
        let mut tools = self.tools.snapshot();
        tools.clear_all_changes();
        let mut brush = tools.brush_in_for(self.state.brush.preset, self.engine.document().composition().color.space, self.is_erasing())?;
        self.state.colors.load_paint(&mut brush, self.engine.document().composition().color.space)?;
        let requests_before = self.state.requests.len();
        self.prepare_brush_tips(&mut brush, true)?;
        self.mutate_session(|m| *m.tools = tools)?;
        self.engine.set_brush(brush.clone()).map_err(error)?;
        self.state.brush.diameter = brush.diameter;
        self.state.brush.opacity = brush.opacity;
        self.on_live_brush_switched();
        self.cursor.hover.reset();
        self.refresh_tools();
        self.refresh_commands();
        let mut changed = regions::BRUSH | regions::COMMANDS;
        if self.state.requests.len() > requests_before {
            changed |= regions::HOST;
        }
        Ok(self.changed(changed, false))
    }

    /// Includes every accepted edit, even while the storage worker is busy.
    /// Captures use a committed gesture boundary; callers must not use disk alone.
    pub fn capture_workspace(&mut self) -> Result<WorkspaceCapture, String> {
        if self.workspace_history.gesture_start().is_some() {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_FINISH_ARRANGING_THE_WORKSPACE_FIRST).to_string());
        }
        let mut committed = self
            .workspace_preview
            .as_ref()
            .unwrap_or(&self.state.workspace)
            .clone();
        self.state
            .customization
            .committed_header(&mut committed.layout);
        let history = self.capture_workspace_history(&committed);
        Ok(WorkspaceCapture {history,working:self.workspace_working_state()})
    }
    pub fn workspace_layout_generation(&self) -> Option<u64> {
        self.workspace_history.generation()
    }
    pub fn workspace_layout_read(&self) -> Option<&LayoutRead> {
        self.workspace_history.read()
    }
    pub fn finish_workspace_layout_read(&mut self, read: &LayoutRead, revision: Option<LayoutRevision>) -> Result<UiChange, String> {
        if !self.supply_workspace_history(read, revision) {
            return Ok(UiChange::default());
        }
        let command = if read.redo { CommandId::RedoWorkspace } else { CommandId::UndoWorkspace };
        self.dispatch(UiAction::Invoke { command })
    }
    pub fn cancel_workspace_layout_read(&mut self) {
        self.cancel_workspace_history_read();
    }
    pub fn acknowledge_workspace_layouts(&mut self, revisions: &[String]) {
        self.sync_acknowledge_layouts(revisions);
    }
    fn prior_eraser_library(&self) -> Option<bool> {
        self.workspace_history.generation().map(|_| {
            self.phone_layout().is_some()
                || self.workspace_preview
                    .as_ref()
                    .unwrap_or(&self.state.workspace)
                    .layout
                    .fixed_settings()
        })
    }
    pub(super) fn reconcile_eraser_for_layout(&mut self, prior_library: Option<bool>) -> Result<bool, String> {
        let has_library = self.fixed_settings_presented();
        if !has_library && self.state.is_borrowed_eraser() {
            let native = self.tools
                .native_eraser_in(&crate::brush_library::ResolvedLibrary::of(&self.tools))
                .unwrap_or(layer_core::DefaultBrushPreset::Eraser as u32);
            self.activate_brush_keeping_memory(native, true)?;
            if self.brush_settings.as_ref().is_some_and(|s| s.family == Some(crate::BrushSetFamily::Eraser)) {
                self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_brush_editor)?;
                self.brush_settings = None;
                let _ = self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
            }
            return Ok(true);
        }
        if prior_library == Some(false)
            && has_library
            && self.is_erasing()
            && let Some(remembered) = self.tools.eraser
            && remembered != self.state.brush.preset
            && self.tools.can_erase(remembered)
        {
            self.activate_brush_keeping_memory(remembered, true)?;
            return Ok(true);
        }
        Ok(false)
    }
    pub(crate) fn invalidate_workspace_controls(&mut self, include_brush: bool) -> u32 {
        self.controls.bump_adoption_serial();
        let mask = control_offers::SurfaceMask::PHONE_GRID | control_offers::SurfaceMask::PHONE_RAILS
            | control_offers::SurfaceMask::TOOLBAR | control_offers::SurfaceMask::WORKSPACE_TILES
            | if include_brush { control_offers::SurfaceMask::BRUSH_SETTINGS } else { 0 };
        self.invalidate_controls(mask)
    }

    pub fn restore_workspace_layout(&mut self, layout: &DockLayout, description: LayoutChange) -> Result<UiChange, String> {
        self.require_workspace_idle()?;
        layout.validate()?;
        let prior_library = self.prior_eraser_library();
        let preview_original = self.workspace_preview.take();
        let mut next = durable_layout(layout);
        next.open_default_columns(self.state.platform);
        next.adopt_runtime(&self.state.workspace.layout);
        self.sync_restore_workspace_layout(preview_original, next, description);
        let invalid = self.invalidate_workspace_controls(false);
        let _ = self.close_quick_menu_internal(true);
        self.state.customization = CustomizationState::default();
        let brush_changed = self.reconcile_eraser_for_layout(prior_library)?;
        let followed = self.follow_work_area();
        self.refresh_commands();
        Ok(self.changed(
            regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | invalid | if brush_changed { regions::BRUSH } else { 0 },
            false,
        ).merged(followed))
    }

    pub fn begin_workspace_layout_preview(&mut self) -> Result<(), String> {
        self.require_workspace_idle()?;
        if !self.workspace_transition || self.workspace_preview.is_some() {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_LAYOUT_PREVIEW_IS_ALREADY_OPEN_OR_NOT_READY).to_string());
        }
        let mut original = self.state.workspace.snapshot();
        self.state.customization.committed_header(&mut original.layout);
        self.workspace_preview = Some(original);
        Ok(())
    }
    pub fn preview_workspace_layout(&mut self, layout: &DockLayout) -> Result<UiChange, String> {
        if self.workspace_preview.is_none() {
            return Err(self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_OPEN_A_LAYOUT_PREVIEW_FIRST).to_string());
        }
        layout.validate()?;
        if durable_layout(&self.state.workspace.layout) == durable_layout(layout) {
            return Ok(UiChange::default());
        }
        let mut next = durable_layout(layout);
        next.open_default_columns(self.state.platform);
        next.adopt_runtime(&self.state.workspace.layout);
        self.sync_preview_workspace_layout(next);
        let invalid = self.invalidate_workspace_controls(false);
        let _ = self.close_quick_menu_internal(true);
        self.state.customization = CustomizationState::default();
        let followed = self.follow_work_area();
        self.refresh_commands();
        Ok(self.changed(
            regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | invalid,
            false,
        ).merged(followed))
    }
    pub fn cancel_workspace_layout_preview(&mut self) -> UiChange {
        if let Some(original) = self.workspace_preview.take() {
            self.sync_cancel_workspace_preview(original);
            let invalid = self.invalidate_workspace_controls(false);
            let _ = self.close_quick_menu_internal(true);
        self.state.customization = CustomizationState::default();
            let followed = self.follow_work_area();
            self.refresh_commands();
            return self.changed(
                regions::LAYOUT | regions::CUSTOMIZATION | regions::COMMANDS | invalid,
                false,
            ).merged(followed);
        }
        UiChange::default()
    }

    pub fn adopt_workspace(&mut self, prepared: PreparedWorkspace) -> Result<UiChange, String> {
        self.require_workspace_idle()?;
        let prior_library = self.prior_eraser_library();
        self.workspace_preview = None;
        let PreparedWorkspace { capture } = prepared;
        let working = capture.working;
        let invalid = self.invalidate_workspace_controls(true);
        let mut layout = capture.history.layout().clone();
        layout.open_default_columns(self.state.platform);
        layout.adopt_runtime(&self.state.workspace.layout);
        self.sync_adopt_workspace(
            WorkspaceState {
                version: 2,
                layout,
                zen_mode: working.zen_mode,
            },
            workspace::WorkspaceHistory::restore(capture.history),
        );
        self.tool_origin = None;
        let phone_closed = if self.phone_layout().is_some() {
            self.close_phone_sheets_except(None)
        } else {
            self.state.phone.menu = false;
            0
        };
        let _ = self.close_quick_menu_internal(true);
        self.state.customization = CustomizationState::default();
        self.eyedropper.cancel();
        self.eyedropper.picking = Default::default();
        self.state.color_picker.preview = None;
        self.cursor.hover.reset();
        self.interaction.keep_chrome_until_contact = working.zen_mode;
        if let Some(session) = self.brush_settings.as_mut() {
            session.frame.bounds = None;
        }
        if self.brush_settings.as_ref().is_some_and(|s| s.anchored) {
            self.brush_settings = None;
            self.state.brush_settings = None;
        }
        self.reconcile_eraser_for_layout(prior_library)?;
        self.refresh_tools();
        let (_, followed) = self.sync_work_area();
        self.refresh_commands();
        Ok(self.changed(
            regions::LAYOUT | regions::CUSTOMIZATION | regions::BRUSH | regions::COMMANDS | phone_closed | invalid | if followed { regions::CAMERA } else { 0 },
            true,
        ))
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    /// Reveal existing panel placement, including a collapsed column, without
    /// changing the user's arrangement. Native views only forward the request.
    pub fn reveal_panel(&mut self, panel: Panel) -> Result<UiChange, String> {
        use crate::{CustomizationAction as Edit, DrawerAnchor, UiAction};
        if panel == Panel::Properties { self.preload_shown_text_fonts(); }
        if self.logical_viewport.is_some_and(|viewport| self.state().phone_presentation(viewport).is_some()) {
            return self.dispatch(UiAction::Phone { action: crate::PhoneAction::Panel { panel } });
        }
        let mut change = self.dispatch(UiAction::Customize {
            action: Edit::SetPanelVisible {
                panel,
                visible: true,
            },
        })?;
        let state = self.state();
        let layout = &state.workspace.layout;
        let group = layout
            .panel_group(panel)
            .ok_or_else(|| self.localization().text(MessageId::WORKSPACE_REFUSAL_SESSION_PANEL_HAS_NO_WORKSPACE_GROUP).to_string())?;
        let action = if let Some(column) = layout.collapsed_column_for_group(group) {
            let settings = layout.column_stack(column);
            let open = if settings.drawers {
                state.customization.column_drawers.iter().any(|d| matches!(
                    d.anchor, DrawerAnchor::Column { group: g, origin, .. } if g == group && origin == panel
                ))
            } else {
                settings.open_column == Some(column) && layout.active_panel(panel) == Some(panel)
            };
            (!open).then_some(UiAction::Customize {
                action: Edit::ToggleColumnDrawer { group, panel },
            })
        } else {
            (layout.active_panel(panel) != Some(panel))
                .then_some(UiAction::SelectPanelTab { group, panel })
        };
        if let Some(action) = action {
            let next = self.dispatch(action)?;
            change.revision = next.revision;
            change.regions |= next.regions;
            change.canvas_wake |= next.canvas_wake;
            change.presentation_wake |= next.presentation_wake;
        }
        Ok(change)
    }
}
