use super::*;
use crate::brush_settings::{self, BrushSettingsAction, BrushSettingsInput, BrushSettingsSession};

const PAD_SHAPE_COLOR: [f32; 4] = [0.36, 0.36, 0.38, 1.];

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn brush_settings_action(&mut self, action: BrushSettingsAction) -> Result<UiChange, String> {
        use BrushSettingsAction::{BeginRename, CancelRename, Close, More, Open, OpenPenInput, Search, Section};
        let refresh = matches!(action, Open | Close | Section { .. } | More { .. } | Search { .. } | BeginRename | CancelRename | OpenPenInput { .. }
            | BrushSettingsAction::Duplicate | BrushSettingsAction::SaveAsNew);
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
                    return Err(self.localization().text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH).to_string());
                }
                let session = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                session.focused = true;
                session.undo_focus = true;
                if self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
                    extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                }
                self.refresh_commands();
                extra_regions |= crate::regions::COMMANDS;
            }
            BrushSettingsAction::Close => {
                self.brush_settings = None;
                self.refresh_commands();
                extra_regions |= crate::regions::COMMANDS;
            }
            BrushSettingsAction::Section { section } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.section = section;
                session.query.clear();
            }
            BrushSettingsAction::More { section } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                match session.more.iter().position(|open| *open == section) {
                    Some(index) => { session.more.remove(index); }
                    None => session.more.push(section),
                }
            }
            BrushSettingsAction::Search { query } => {
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.query = query;
            }
            BrushSettingsAction::PadSize { size, scale } => {
                if !size.into_iter().chain([scale]).all(|value| value.is_finite() && value > 0.) {
                    return Err("The pad has no size".into());
                }
                self.brush_pad = Some(crate::toolbar_preview::PadGeometry { size, scale });
            }
            BrushSettingsAction::Measure { extent, viewport } => {
                if self.brush_settings.is_none() {
                    return Ok(UiChange::default());
                }
                if viewport.iter().chain(&extent).any(|v| !v.is_finite()) || viewport[0] <= 0. || viewport[1] <= 0. {
                    return Ok(UiChange::default());
                }
                let available = self.brush_editable();
                let (bounds, narrow, phone) = self.compute_brush_settings_bounds(extent, viewport, available);
                let session = self.brush_settings.as_mut().unwrap();
                let changed_layout = session.frame.bounds != Some(bounds) || session.narrow != narrow || session.phone != phone;
                session.frame.bounds = Some(bounds);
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
                }
                return Ok(if changed_layout {
                    self.changed(crate::regions::BRUSH, false)
                } else {
                    UiChange::default()
                });
            }
            BrushSettingsAction::Drag { phase, position, viewport } => {
                if self.brush_settings.is_none() {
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
                }
                if let Some(pos) = committed
                    && self.state.workspace.layout.brush_settings_position != Some(pos)
                {
                    let before = self.state.workspace.clone();
                    self.state.workspace.layout.brush_settings_position = Some(pos);
                    self.workspace_history.record(before, &self.state.workspace);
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
                let preset = self.state.brush.preset;
                if id == "secondary_color" {
                    if self.tools.reset_color(preset, &id)? {
                        self.select_brush(preset)?;
                    }
                } else if id == "tip" {
                    if let Some(session) = self.brush_settings.as_mut() {
                        session.history.break_coalescing();
                    }
                    if self.tools.reset_tip(preset) {
                        self.select_brush(preset)?;
                    }
                } else if id == "tip_order" {
                    let current = self.tools.tip_of(preset)?;
                    let default_order = self
                        .tools
                        .brushes
                        .get(&preset)
                        .and_then(|own| own.tip.as_ref())
                        .and_then(brush_settings::SavedBrushTip::order)
                        .unwrap_or_default();
                    if let brush_settings::SavedBrushTip::Images { assets, .. } = current {
                        if let Some(session) = self.brush_settings.as_mut() {
                            session.history.break_coalescing();
                        }
                        self.tools.set_tip(preset, brush_settings::SavedBrushTip::Images { assets, order: default_order })?;
                        self.select_brush(preset)?;
                    }
                } else if id == "texture" {
                    if let Some(session) = self.brush_settings.as_mut() {
                        session.history.break_coalescing();
                    }
                    if self.tools.reset_texture(preset) {
                        self.select_brush(preset)?;
                    }
                } else if id == "brush_type" {
                    if let Some(session) = self.brush_settings.as_mut() {
                        session.history.break_coalescing();
                    }
                    if self.tools.reset_brush_type(preset)? {
                        self.select_brush(preset)?;
                    }
                } else {
                    let defaults = self.tools.type_defaults(preset)?;
                    let brush = self.engine.configured_brush();
                    let raw_base = tool_settings::base_setting(&id);
                    let base = tool_settings::stored(raw_base, brush);
                    if !self.tool_setting_offered(base) { return Err("This setting is not used by the selected tool".into()); }
                    let edits: Vec<_> = if raw_base != id {
                        let dynamic = tool_settings::dynamics_of(base).map(|(dynamic, _)| dynamic)
                            .find(|&dynamic| dynamic == id)
                            .ok_or("This setting is not used by the selected tool")?;
                        tool_settings::value(&defaults, dynamic)
                            .filter(|&default| tool_settings::value(brush, dynamic).is_some_and(|current| current != default))
                            .map(|default| (dynamic, default))
                            .into_iter().collect()
                    } else {
                        std::iter::once(base).chain(tool_settings::dynamics_of(base).map(|(dynamic, _)| dynamic))
                            .filter_map(|id| Some((id, tool_settings::value(&defaults, id)?)))
                            .filter(|&(id, default)| tool_settings::value(brush, id).is_some_and(|current| current != default)).collect()
                    };
                    self.edit_brush(edits)?;
                }
            }
            BrushSettingsAction::Undo | BrushSettingsAction::Redo => {
                let redo = matches!(action, BrushSettingsAction::Redo);
                let preset = self.state.brush.preset;
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                let step = session.history.step(redo)
                    .ok_or("There is nothing to undo in this brush")?;
                session.curve_drag = None;
                session.curve_epoch = session.curve_epoch.wrapping_add(1);
                match step {
                    brush_settings::BrushStep::Values(target) => {
                        self.tools.set_values(preset, target);
                        self.select_brush(preset)?;
                    }
                    brush_settings::BrushStep::Uncreate(origin) => {
                        self.tools.delete_into(preset, origin.original);
                        if let Some(values) = origin.values { self.tools.set_values(origin.original, values); }
                        self.forget_bookmarks(preset)?;
                        self.select_brush(origin.original)?;
                    }
                }
            }
            BrushSettingsAction::ShowInToolPanel { setting } => {
                let preset = self.state.brush.preset;
                let panel = self.state.key_settings.as_ref().ok_or_else(|| self.localization().text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH).to_string())?;
                let id = tool_settings::shown(&self.state.tool_settings, &setting).map(|setting| setting.id)
                    .filter(|id| !tool_settings::always_in_panel(id)).ok_or("This setting is not used by the brush")?;
                let mut chosen = panel.iter().filter(|shown| !tool_settings::always_in_panel(shown)).map(|shown| shown.to_string()).collect::<Vec<_>>();
                match chosen.iter().position(|shown| shown == id) {
                    Some(index) => { chosen.remove(index); }
                    None => chosen.push(id.into()),
                }
                self.tools.panel.insert(preset, chosen);
                self.refresh_tools();
            }
            BrushSettingsAction::ResetAll => {
                let preset = self.state.brush.preset;
                if self.tools.clear_changes(preset) {
                    self.select_brush(preset)?;
                }
            }
            BrushSettingsAction::Duplicate | BrushSettingsAction::SaveAsNew => {
                let preset = self.state.brush.preset;
                let save = action == BrushSettingsAction::SaveAsNew;
                if save && !self.tools.has_changes(preset) { return Err("This brush has no changes to save".into()); }
                let values = save.then(|| self.tools.values(preset));
                let copy = self.tools.duplicate(preset, &self.state.localization)?;
                if save { self.tools.clear_changes(preset); }
                self.select_brush(copy)?;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.naming = true;
                    session.history.created(brush_settings::BrushOrigin { original: preset, values });
                }
            }
            BeginRename | CancelRename => {
                if action == BeginRename && !self.tools.brushes.contains_key(&self.state.brush.preset) { return Err("Only your own brushes can be renamed".into()); }
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.naming = action == BeginRename;
            }
            BrushSettingsAction::Rename { id, name } => {
                self.tools.rename(id, &name, &self.state.localization)?;
                if id == self.state.brush.preset
                    && let Some(session) = self.brush_settings.as_mut()
                {
                    session.naming = false;
                }
                self.refresh_tools();
            }
            BrushSettingsAction::UpdateDefault => {
                let preset = self.state.brush.preset;
                self.tools.update_default(preset)?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::Delete => self.delete_brush(self.state.brush.preset)?,
            BrushSettingsAction::Menu { id, action } => {
                self.tools.tool_of(id).ok_or("Unknown brush")?;
                match action {
                    brush_settings::BrushMenuAction::Reset => {
                        if self.tools.clear_changes(id) {
                            if id == self.state.brush.preset { self.select_brush(id)?; } else { self.refresh_tools(); }
                        }
                    }
                    brush_settings::BrushMenuAction::Delete => self.delete_brush(id)?,
                    _ => {
                        if id != self.state.brush.preset || self.layer_interaction.tool != LayerCanvasTool::Paint { self.select_brush(id)?; }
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
                self.tools.set_color(preset, &id, color)?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::SetPenCurve { input, points } => {
                let preset = self.state.brush.preset;
                self.tools.set_curve(preset, input, points)?;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                    session.open_inputs.insert(input);
                    session.curve_epoch = session.curve_epoch.wrapping_add(1);
                }
                self.select_brush(preset)?;
            }
            BrushSettingsAction::SetPenAmount { setting, input, amount } => {
                let id = tool_settings::dynamic_id_for(&setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if amount > 0.0 && let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                }
                self.edit_brush([(id, amount)])?;
            }
            BrushSettingsAction::AddPenBinding { setting, input } => {
                let id = tool_settings::dynamic_id_for(&setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                }
                let mut edits: Vec<(&str, f32)> = Vec::new();
                if input == crate::PenInput::Fade && self.engine.configured_brush().path.fade_steps == 0 {
                    edits.push(("fade_steps", 40.0));
                }
                let current = tool_settings::value(self.engine.configured_brush(), id).unwrap_or(0.0);
                if current <= 0.0 {
                    edits.push((id, 0.5));
                }
                if !edits.is_empty() {
                    self.edit_brush(edits)?;
                }
            }
            BrushSettingsAction::RemovePenBinding { setting, input } => {
                let id = tool_settings::dynamic_id_for(&setting, input)
                    .ok_or("This setting does not support that pen input")?;
                let base = tool_settings::base_setting(id);
                if !self.tool_setting_offered(base) || !tool_settings::supports_dynamic(self.engine.configured_brush(), base) {
                    return Err("This setting is not used by the selected tool".into());
                }
                if let Some(session) = self.brush_settings.as_mut() {
                    session.open_inputs.insert(input);
                }
                self.edit_brush([(id, 0.0)])?;
            }
            BrushSettingsAction::OpenPenInput { input } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.open_inputs.insert(input);
            }
            BrushSettingsAction::SetTipShape { shape } => {
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset)?;
                let next = match shape {
                    brush_settings::BrushTipShape::Round => brush_settings::SavedBrushTip::Round,
                    brush_settings::BrushTipShape::Image => brush_settings::SavedBrushTip::Image {
                        asset: current
                            .assets()
                            .first()
                            .cloned()
                            .unwrap_or_else(|| layer_core::ROUGH_BLOB_TIP_ASSET.into()),
                    },
                    brush_settings::BrushTipShape::Images => {
                        let assets = if current.assets().is_empty() {
                            vec![layer_core::ROUGH_BLOB_TIP_ASSET.into()]
                        } else {
                            current.assets().to_vec()
                        };
                        brush_settings::SavedBrushTip::Images {
                            assets,
                            order: current.order().unwrap_or_default(),
                        }
                    }
                };
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                }
                self.tools.set_tip(preset, next)?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::SelectTipImage { asset } => {
                let preset = self.state.brush.preset;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                }
                self.tools.set_tip(preset, brush_settings::SavedBrushTip::Image { asset })?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::ToggleTipImage { asset } => {
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset)?;
                let mut assets = current.assets().to_vec();
                let order = current.order().unwrap_or_default();
                if let Some(pos) = assets.iter().position(|existing| existing == &asset) {
                    if assets.len() > 1 {
                        assets.remove(pos);
                    }
                } else if assets.len() < layer_core::MAX_BRUSH_TIP_IMAGES {
                    assets.push(asset);
                }
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                }
                self.tools.set_tip(preset, brush_settings::SavedBrushTip::Images { assets, order })?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::SetTipOrder { order } => {
                let preset = self.state.brush.preset;
                let current = self.tools.tip_of(preset)?;
                let assets = if current.assets().is_empty() {
                    vec![layer_core::ROUGH_BLOB_TIP_ASSET.into()]
                } else {
                    current.assets().to_vec()
                };
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                }
                self.tools.set_tip(preset, brush_settings::SavedBrushTip::Images { assets, order })?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::ImportTip => {
                let preset = self.state.brush.preset;
                let id = self.reserve_request_id()?;
                self.queue_host_request(
                    id,
                    HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip },
                );
                self.papers.record_tip_import(id, preset);
                return Ok(self.changed(crate::regions::BRUSH | crate::regions::HOST, false));
            }
            BrushSettingsAction::SelectTextureImage { asset } => {
                let preset = self.state.brush.preset;
                if let Some(session) = self.brush_settings.as_mut() {
                    session.history.break_coalescing();
                }
                self.tools.set_texture(preset, brush_settings::SavedBrushTexture::from_asset(asset))?;
                self.select_brush(preset)?;
            }
            BrushSettingsAction::ImportTexture => {
                let preset = self.state.brush.preset;
                let id = self.reserve_request_id()?;
                self.queue_host_request(
                    id,
                    HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Import { layer: None } },
                );
                self.papers.record_texture_import(id, preset);
                return Ok(self.changed(crate::regions::BRUSH | crate::regions::HOST, false));
            }
            BrushSettingsAction::SetType { brush_type } => {
                let preset = self.state.brush.preset;
                let before = self.engine.configured_brush().clone();
                if brush_settings::BrushType::of(&before) != Some(brush_type) {
                    if let Some(session) = self.brush_settings.as_mut() {
                        session.history.break_coalescing();
                    }
                    self.tools.set_brush_type(preset, brush_type)?;
                    self.select_brush(preset)?;
                    let after = self.engine.configured_brush().clone();
                    let dropped = brush_settings::dropped_settings_for_type(
                        self.state.brush.base,
                        &before,
                        &after,
                        &self.state.localization,
                    );
                    if !dropped.is_empty() {
                        self.notify_brush_type_dropped(brush_type, dropped);
                    }
                }
            }
        }
        if touches_panel && let Some(session) = self.brush_settings.as_mut() {
            session.focused = true;
            session.undo_focus = true;
        }
        if refresh { self.refresh_brush_settings(); }
        Ok(self.changed(crate::regions::BRUSH | extra_regions, false))
    }

    pub fn check_brush_name(&self, id: u32, name: &str) -> Result<(), String> {
        self.tools.check_name(id, name, &self.state.localization)
    }

    pub fn brush_menu(&self, id: u32) -> Result<crate::ContextMenu, String> {
        let localization = &self.state.localization;
        let title = self.tools.label(id, localization).ok_or("Unknown brush")?;
        Ok(crate::brush_menu(id, &title, self.tools.brushes.contains_key(&id), self.tools.has_changes(id), localization))
    }

    fn delete_brush(&mut self, id: u32) -> Result<(), String> {
        let before = self.tools.clone();
        let name = self.tools.label(id, &self.state.localization).unwrap_or_default();
        let base = self.tools.delete(id).ok_or("Only your own brushes can be deleted")?;
        let bookmarks = self.forget_bookmarks(id)?;
        if id == self.state.brush.preset { self.select_brush(base)?; } else { self.refresh_tools(); }
        self.notify_deleted_brush(id, name, before, bookmarks);
        Ok(())
    }

    fn forget_bookmarks(&mut self, id: u32) -> Result<Option<crate::toolbar_preview::SliderBookmarks>, String> {
        let bookmarks = self.state.settings.slider_bookmarks.remove(&id.to_string());
        if bookmarks.is_some() { self.request_settings_save()?; }
        Ok(bookmarks)
    }

    pub fn tip_preview(&self, id: &str) -> Option<std::sync::Arc<[u8]>> {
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

    pub fn texture_preview(&self, id: &str) -> Option<std::sync::Arc<[u8]>> {
        if id == crate::DOCUMENT_PAPER_TEXTURE
            || id.strip_prefix(crate::DOCUMENT_PAPER_TEXTURE).is_some_and(|rest| rest.starts_with('#'))
        {
            let document = self.engine.document();
            let paper = document.paper(document.working.target);
            let current_id = match &paper.texture {
                layer_core::TextureSource::Image(image) => self.papers.entry_of(image).map(|entry| entry.id.as_str()),
                texture => layer_core::paper::built_in_papers()
                    .iter()
                    .find(|built_in| built_in.texture.as_ref() == Some(texture))
                    .map(|built_in| built_in.id.as_ref()),
            };
            return current_id
                .and_then(|paper_id| self.papers.preview(paper_id))
                .or_else(|| self.papers.preview(layer_core::paper::DEFAULT_PAPER));
        }
        let raw = layer_core::paper::paper_id_from_asset(id).unwrap_or(id);
        self.papers.preview(raw)
    }

    pub fn set_tip_library(&mut self, entries: Vec<crate::paper_library::PaperEntry>) -> Result<UiChange, String> {
        self.papers.set_tip_entries(entries);
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH, false))
    }

    fn try_upload_tip_mask(&mut self, id: &str, width: u32, height: u32, pixels: &[u8]) {
        let asset = layer_core::AssetId::from(layer_core::tip_masks::tip_asset_id(id).as_str());
        if self
            .engine
            .backend_mut()
            .prepare_asset(
                &asset,
                layer_render::HostImage {
                    width,
                    height,
                    stride: width,
                    format: layer_render::PixelFormat::R8Unorm,
                    bytes: pixels,
                },
            )
            .is_ok()
        {
            self.papers.uploaded_tips.insert(id.to_string());
        }
    }

    pub(super) fn try_upload_texture_mask(&mut self, id: &str, width: u32, height: u32, pixels: &[u8]) {
        let asset = layer_core::AssetId::from(layer_core::paper::paper_asset_id(id).as_str());
        if self
            .engine
            .backend_mut()
            .prepare_asset(
                &asset,
                layer_render::HostImage {
                    width,
                    height,
                    stride: width,
                    format: layer_render::PixelFormat::R8Unorm,
                    bytes: pixels,
                },
            )
            .is_ok()
        {
            self.papers.uploaded_textures.insert(id.to_string());
        }
    }

    pub(super) fn reupload_cached_tips(&mut self) {
        self.papers.uploaded_tips.clear();
        for (id, width, height, pixels) in self.papers.cached_tips() {
            self.try_upload_tip_mask(&id, width, height, &pixels);
        }
        self.papers.uploaded_textures.clear();
        for (id, width, height, pixels) in self.papers.cached_textures() {
            self.try_upload_texture_mask(&id, width, height, &pixels);
        }
    }

    pub(super) fn prepare_brush_tips(&mut self, brush: &mut layer_core::BrushSnapshot) -> Result<(), String> {
        let assets = brush.tip.assets().to_vec();
        if !assets.is_empty() {
            let mut ready_assets = Vec::with_capacity(assets.len());
            let mut any_missing = false;
            for asset in assets {
                if let Some(tip_id) = layer_core::tip_masks::tip_id_from_asset(&asset.0) {
                    if let Some((width, height, pixels)) = self.papers.tip_pixels(tip_id) {
                        if !self.papers.uploaded_tips.contains(tip_id) {
                            self.try_upload_tip_mask(tip_id, width, height, &pixels);
                        }
                        ready_assets.push(asset);
                    } else {
                        any_missing = true;
                        if self.papers.requested_tips.insert(tip_id.to_string()) {
                            self.request(HostRequestKind::Paper {
                                request: crate::paper_library::PaperRequest::LoadTip { id: tip_id.to_string() },
                            })?;
                        }
                    }
                } else {
                    ready_assets.push(asset);
                }
            }
            if any_missing {
                let order = brush.tip.order();
                let is_multi = matches!(brush.tip, layer_core::BrushTip::Masks { .. });
                brush.tip = match ready_assets.as_slice() {
                    [] => layer_core::BrushTip::AnalyticEllipse,
                    [single] if !is_multi => layer_core::BrushTip::Mask(single.clone()),
                    _ if is_multi => layer_core::BrushTip::Masks { assets: ready_assets.into(), order },
                    [single, ..] => layer_core::BrushTip::Mask(single.clone()),
                };
            }
        }
        self.prepare_brush_texture(brush)
    }

    fn prepare_brush_texture(&mut self, brush: &mut layer_core::BrushSnapshot) -> Result<(), String> {
        let Some(asset) = brush.grain.as_ref().and_then(|grain| grain.texture.clone()) else {
            return Ok(());
        };
        let Some(raw) = layer_core::paper::paper_id_from_asset(&asset.0) else {
            return Ok(());
        };
        if layer_core::paper::built_in_paper(raw).is_some_and(|paper| paper.texture.is_some()) {
            return Ok(());
        }
        if !crate::paper_library::valid_paper_id(raw) {
            return Ok(());
        }
        if let Some((width, height, pixels)) = self.papers.texture_pixels(raw) {
            if !self.papers.uploaded_textures.contains(raw) {
                self.try_upload_texture_mask(raw, width, height, &pixels);
            }
        } else {
            if let Some(grain) = &mut brush.grain {
                grain.texture = None;
            }
            if self.papers.requested_textures.insert(raw.to_string()) {
                self.request(HostRequestKind::Paper {
                    request: crate::paper_library::PaperRequest::Load { id: raw.to_string() },
                })?;
            }
        }
        Ok(())
    }

    pub fn apply_parked_paper_sync(&mut self, sync: crate::paper_library::PaperSync) -> UiChange {
        use crate::paper_library::PaperSync;
        let mut active_uses = false;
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
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint
                    && self.tools.brush(self.state.brush.preset).ok()
                        .and_then(|brush| brush.grain.and_then(|grain| grain.texture))
                        .is_some_and(|asset| layer_core::paper::paper_id_from_asset(&asset.0) == Some(id.as_str()));
            }
            PaperSync::PaperImported { entry, id, image, mask } => {
                if let Some(entry) = entry {
                    self.papers.merge_entry(entry);
                }
                let _ = self.papers.keep(&id, image);
                if let Some((width, height, pixels)) = mask {
                    let _ = self.papers.keep_texture(&id, width, height, pixels);
                }
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint
                    && self.tools.brush(self.state.brush.preset).ok()
                        .and_then(|brush| brush.grain.and_then(|grain| grain.texture))
                        .is_some_and(|asset| layer_core::paper::paper_id_from_asset(&asset.0) == Some(id.as_str()));
            }
            PaperSync::MergeTipEntries(entries) => self.papers.merge_tip_entries(entries),
            PaperSync::TipLoaded { id, width, height, pixels } => {
                let _ = self.papers.keep_tip(&id, width, height, pixels);
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint
                    && self.tools.brush(self.state.brush.preset).ok().is_some_and(|brush| {
                        brush.tip.assets().iter().any(|a| layer_core::tip_masks::tip_id_from_asset(&a.0) == Some(id.as_str()))
                    });
            }
            PaperSync::TipImported { entry, id, width, height, pixels } => {
                if let Some(entry) = entry {
                    self.papers.merge_tip_entry(entry);
                }
                let _ = self.papers.keep_tip(&id, width, height, pixels);
                active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint
                    && self.tools.brush(self.state.brush.preset).ok().is_some_and(|brush| {
                        brush.tip.assets().iter().any(|a| layer_core::tip_masks::tip_id_from_asset(&a.0) == Some(id.as_str()))
                    });
            }
        }
        if active_uses {
            self.brush_stamps.invalidate();
            let _ = self.reconfigure_active_brush();
        }
        self.refresh_new_drawing();
        self.refresh_brush_settings();
        self.changed(crate::regions::DOCUMENT | crate::regions::BRUSH | crate::regions::SETTINGS, active_uses)
    }

    pub fn tip_loaded(&mut self, id: &str, width: u32, height: u32, pixels: std::sync::Arc<[u8]>) -> Result<UiChange, String> {
        let (width, height, shared) = self.papers.keep_tip(id, width, height, pixels).ok_or("Invalid tip image")?;
        self.try_upload_tip_mask(id, width, height, &shared);
        self.brush_stamps.invalidate();
        let active_uses = self.layer_interaction.tool == LayerCanvasTool::Paint
            && self.tools.brush(self.state.brush.preset).ok().is_some_and(|brush| {
                brush.tip.assets().iter().any(|a| layer_core::tip_masks::tip_id_from_asset(&a.0) == Some(id))
            });
        if active_uses {
            self.reconfigure_active_brush()?;
        } else {
            self.refresh_tools();
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | crate::regions::SETTINGS, true))
    }

    pub fn tip_imported(
        &mut self,
        request: Option<u32>,
        entries: Vec<crate::paper_library::PaperEntry>,
        id: &str,
        width: u32,
        height: u32,
        pixels: std::sync::Arc<[u8]>,
    ) -> Result<UiChange, String> {
        self.papers.set_tip_entries(entries);
        let (width, height, shared) = self.papers.keep_tip(id, width, height, pixels).ok_or("Invalid tip image")?;
        self.try_upload_tip_mask(id, width, height, &shared);
        self.brush_stamps.invalidate();
        let asset = layer_core::tip_masks::tip_asset_id(id);
        if let crate::paper_library::BrushImportTarget::Apply(preset) = self.papers.take_tip_import(request)
            && self.tools.type_defaults(preset).is_ok_and(|b| b.is_stamp())
        {
            let current = self.tools.tip_of(preset)?;
            let next = match current {
                brush_settings::SavedBrushTip::Images { mut assets, order } => {
                    if !assets.contains(&asset) && assets.len() < layer_core::MAX_BRUSH_TIP_IMAGES {
                        assets.push(asset);
                    }
                    brush_settings::SavedBrushTip::Images { assets, order }
                }
                _ => brush_settings::SavedBrushTip::Image { asset },
            };
            if preset == self.state.brush.preset
                && let Some(session) = self.brush_settings.as_mut()
            {
                session.history.break_coalescing();
            }
            self.tools.set_tip(preset, next)?;
            if preset == self.state.brush.preset && self.layer_interaction.tool == LayerCanvasTool::Paint {
                self.reconfigure_active_brush()?;
            } else {
                self.refresh_tools();
            }
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true))
    }

    pub(super) fn brush_input_curve_action(&mut self, input: crate::PenInput, action: crate::CurveEditorAction) -> Result<(), String> {
        if let crate::CurveEditorAction::Gesture { action, .. } = action {
            return self.brush_input_curve_action(input, *action);
        }
        let preset = self.state.brush.preset;
        let Some(session) = self.brush_settings.as_mut() else {
            return Err("Brush Settings is closed".into());
        };
        session.focused = true;
        session.undo_focus = true;
        session.open_inputs.insert(input);
        let mut points = self.tools.curve_points(preset, input)?;
        let epoch = session.curve_epoch;
        let mut changed = false;
        let mut reset = false;
        let mut restored_history = None;
        match action {
            crate::CurveEditorAction::Contact { epoch: action_epoch, phase, point, extent } => {
                if action_epoch != epoch || point.iter().any(|v| !v.is_finite()) {
                    return Ok(());
                }
                match phase {
                    ContactPhase::Down => {
                        if extent.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                            return Ok(());
                        }
                        let history = session.history.clone();
                        session.history.break_coalescing();
                        let baseline = points.clone();
                        let hit = super::effects::curves::hit(&points, point, extent);
                        let index = if let Some(index) = hit {
                            Some(index)
                        } else {
                            let x = (point[0] / extent[0]).clamp(0.0, 1.0);
                            let y = (1.0 - point[1] / extent[1]).clamp(0.0, 1.0);
                            match layer_core::curves::curve_place_knot(&mut points, [x, y]) {
                                Ok(index) => {
                                    changed = true;
                                    Some(index)
                                }
                                Err(_) => None,
                            }
                        };
                        if let Some(index) = index {
                            session.curve_selected.insert(input, index);
                            session.curve_drag = Some(brush_settings::BrushCurveDrag {
                                input,
                                baseline,
                                history,
                                index: Some(index),
                                press: point,
                                extent,
                            });
                        }
                    }
                    ContactPhase::Move | ContactPhase::Up => {
                        if let Some(drag) = session.curve_drag.as_mut().filter(|d| d.input == input)
                            && let Some(index) = drag.index
                            && index < points.len()
                        {
                            let origin = drag.baseline.get(index).copied()
                                .filter(|_| drag.baseline.len() == points.len())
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
                            } else if index + 1 == points.len() {
                                next[0] = 1.0;
                            } else if let Some(clamped_x) = layer_core::curves::curve_point_between(next[0], points[index - 1][0], points[index + 1][0]) {
                                next[0] = clamped_x;
                            } else {
                                next[0] = points[index][0];
                            }
                            if index > 0 && index + 1 < points.len() && crate::curve_editor::dragged_outside(point, drag.extent) {
                                points.remove(index);
                                session.curve_selected.remove(&input);
                                drag.index = None;
                                changed = true;
                            } else if points[index] != next {
                                points[index] = next;
                                changed = true;
                            }
                        }
                        if phase == ContactPhase::Up {
                            session.curve_drag = None;
                        }
                    }
                    ContactPhase::Cancel => {
                        if let Some(drag) = session.curve_drag.take().filter(|d| d.input == input) {
                            points = drag.baseline;
                            restored_history = Some(drag.history);
                            session.curve_selected.remove(&input);
                            changed = true;
                        }
                    }
                }
            }
            crate::CurveEditorAction::RemoveAt { epoch: action_epoch, point, extent, point_count } => {
                if action_epoch != epoch {
                    return Ok(());
                }
                if point_count.is_some_and(|count| count != points.len()) {
                    if let Some(drag) = session.curve_drag.take().filter(|d| d.input == input) {
                        points = drag.baseline;
                        restored_history = Some(drag.history);
                        changed = true;
                    }
                    session.curve_selected.remove(&input);
                } else if let Some(index) = super::effects::curves::hit(&points, point, extent)
                    && index > 0
                    && index + 1 < points.len()
                {
                    points.remove(index);
                    session.curve_selected.remove(&input);
                    session.curve_drag = None;
                    changed = true;
                }
            }
            crate::CurveEditorAction::Key { epoch: action_epoch, key_event, pressed, modifiers, .. } => {
                if action_epoch != epoch || !pressed {
                    return Ok(());
                }
                if key_event == "Escape" {
                    if let Some(drag) = session.curve_drag.take().filter(|d| d.input == input) {
                        points = drag.baseline;
                        restored_history = Some(drag.history);
                        session.curve_selected.remove(&input);
                        changed = true;
                    }
                } else if let Some(&index) = session.curve_selected.get(&input).filter(|&&i| i < points.len()) {
                    if key_event == "Delete" || key_event == "Backspace" {
                        if index > 0 && index + 1 < points.len() {
                            points.remove(index);
                            session.curve_selected.remove(&input);
                            changed = true;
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
                            changed = true;
                        }
                    }
                }
            }
            crate::CurveEditorAction::Number { epoch: action_epoch, axis, operation } => {
                if action_epoch != epoch {
                    return Ok(());
                }
                if let Some(&index) = session.curve_selected.get(&input).filter(|&&i| i < points.len()) {
                    let current = match axis {
                        crate::CurveAxis::Input => f64::from(points[index][0]),
                        crate::CurveAxis::Output => f64::from(points[index][1]),
                    };
                    if let Ok(resolved) = crate::CurveDomain::Percent.numeric().resolve(current, operation)
                        && let Some(next) = super::effects::curves::numeric_point(&points, index, axis, crate::CurveDomain::Percent, resolved.value)
                        && points[index] != next
                    {
                        points[index] = next;
                        changed = true;
                    }
                }
            }
            crate::CurveEditorAction::Reset => {
                session.history.break_coalescing();
                session.curve_selected.insert(input, 0);
                session.curve_drag = None;
                reset = true;
            }
            crate::CurveEditorAction::Gesture { .. } => unreachable!(),
        }
        if reset {
            if self.tools.reset_curve(preset, input) {
                self.select_brush(preset)?;
            } else {
                self.refresh_brush_settings();
            }
        } else if changed {
            if let Some(history) = restored_history
                && let Some(session) = self.brush_settings.as_mut()
            {
                session.history = history;
            }
            self.tools.set_curve(preset, input, points)?;
            self.select_brush(preset)?;
        } else {
            self.refresh_brush_settings();
        }
        Ok(())
    }

    pub(crate) fn brush_editable(&self) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && !self.operation.active() && !self.cropping()
    }

    pub(super) fn tool_setting_offered(&self, id: &str) -> bool {
        tool_settings::shown(&self.state.tool_settings, tool_settings::base_setting(id)).is_some()
            || self.layer_interaction.tool == LayerCanvasTool::Paint && tool_settings::choice(id).is_some_and(|choice| choice.applies(self.engine.configured_brush()))
    }

    pub(crate) fn brush_pad(&self) -> Option<crate::toolbar_preview::PadGeometry> {
        self.brush_pad
    }

    pub fn brush_swatch(&mut self, id: u32, known_request: Option<u64>) -> Result<Option<crate::BrushStamp>, String> {
        let mut brush = self.tools.brush_in(id, self.engine.document().composition().color.space)?;
        self.prepare_brush_tips(&mut brush)?;
        let tool = self.tools.tool_of(id).ok_or("Unknown brush")?;
        let key = self.preview_key_with(crate::toolbar_preview::StampPurpose::Swatch(id), brush, None);
        self.stamp_for(self.state.toolbar_context(), key, known_request, tool)
    }

    pub(super) fn restore_brush(&mut self, id: u32, before: &ToolMemory, bookmarks: Option<crate::toolbar_preview::SliderBookmarks>) -> Result<(), String> {
        self.tools.restore(id, before, &self.state.localization)?;
        if let Some(bookmarks) = bookmarks {
            self.state.settings.slider_bookmarks.insert(id.to_string(), bookmarks);
            self.request_settings_save()?;
        }
        self.select_brush(id)
    }

    fn request_settings_save(&mut self) -> Result<(), String> {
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
            let area = phone.work_area;
            let height = if available {
                (area.height * brush_settings::BRUSH_SETTINGS_PHONE_HEIGHT_FRACTION)
                    .round()
                    .clamp(160.0_f32.min(area.height), area.height)
            } else {
                extent[1].clamp(48.0, 96.0).min(area.height)
            };
            let bounds = Bounds {
                x: area.x,
                y: area.y + area.height - height,
                width: area.width,
                height,
            };
            return (bounds, true, true);
        }
        let layout = self.layout(viewport);
        let area = self.brush_settings_drag_area(viewport);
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
            brush_settings::BRUSH_SETTINGS_WIDTH.min(viewport[0])
        };
        let height = if available {
            brush_settings::BRUSH_SETTINGS_HEIGHT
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
                let margin = 12.0;
                let tool_group = [Panel::ToolSettings, Panel::Brushes, Panel::Tools]
                    .into_iter()
                    .find_map(|panel| {
                        let gid = self.state.workspace.layout.panel_group(panel)?;
                        layout.groups.iter().find(|g| g.id == gid).map(|g| g.bounds)
                    });
                let x = match tool_group {
                    Some(tool) if tool.x + tool.width * 0.5 < viewport[0] * 0.5 => {
                        tool.x + tool.width + margin
                    }
                    Some(tool) => tool.x - width - margin,
                    None => area.bounds.x + area.bounds.width - width - 16.0,
                };
                let y = area.bounds.y + margin;
                [x, y]
            });
        let placed = crate::session::response_calibration::FloatingFrame::clamp(
            Bounds { x: origin[0], y: origin[1], width, height },
            area,
        );
        (placed, narrow, false)
    }

    pub(super) fn refresh_brush_settings(&mut self) {
        let Some((last_viewport, dragging, collapsed_height)) = self
            .brush_settings
            .as_ref()
            .map(|session| (session.last_viewport, session.frame.dragging(), session.collapsed_height.unwrap_or(0.)))
        else {
            self.state.brush_settings = None;
            return;
        };
        let available = self.brush_editable();
        let viewport = self.logical_viewport.or(last_viewport);
        if !dragging && let Some(viewport) = viewport {
            let (bounds, narrow, phone) = self.compute_brush_settings_bounds([0., collapsed_height], viewport, available);
            let session = self.brush_settings.as_mut().unwrap();
            session.frame.bounds = Some(bounds);
            session.narrow = narrow;
            session.phone = phone;
        }
        let default_bounds = Bounds {
            x: 280.,
            y: 64.,
            width: brush_settings::BRUSH_SETTINGS_WIDTH,
            height: if available { brush_settings::BRUSH_SETTINGS_HEIGHT } else { 56. },
        };
        if !available {
            let session = self.brush_settings.as_mut().unwrap();
            session.naming = false;
            let mut bounds = session.frame.bounds.unwrap_or(default_bounds);
            if viewport.is_none() {
                bounds.height = collapsed_height.clamp(44., 96.).max(if collapsed_height > 0. { 0. } else { 56. });
            }
            self.state.brush_settings = Some(brush_settings::unavailable_view(
                bounds,
                session.narrow,
                session.phone,
                &self.state.localization,
            ));
            return;
        }
        let preset = self.state.brush.preset;
        let session = self.brush_settings.as_mut().unwrap();
        if session.history.observe(preset, &self.tools.values(preset)) {
            session.naming = false;
            session.more.clear();
            session.open_inputs.clear();
            session.curve_selected.clear();
            session.curve_drag = None;
            session.curve_epoch = session.curve_epoch.wrapping_add(1);
        }
        let mut bounds = session.frame.bounds.unwrap_or(default_bounds);
        if viewport.is_none() && bounds.height <= 96. {
            bounds.height = brush_settings::BRUSH_SETTINGS_HEIGHT;
        }
        let Some(session) = self.brush_settings.as_ref() else { return };
        let space = self.engine.document().composition().color.space;
        let Ok(base_defaults) = self.tools.defaults_in(preset, space) else {
            self.state.brush_settings = None;
            return;
        };
        let Ok(defaults) = self.tools.type_defaults_in(preset, space) else {
            self.state.brush_settings = None;
            return;
        };
        let default_brush_type = brush_settings::BrushType::of(&base_defaults);
        let brush = self.engine.configured_brush();
        let mut choices = self.state.tool_extra.iter()
            .filter(|option| matches!(option, ToolOption::Choice { id: tool_settings::TAPER, .. }))
            .cloned().collect::<Vec<_>>();
        let localization = &self.state.localization;
        let dropdown = |id, label, items| ToolOption::Choice { id, label, segmented: false, labeled: true, columns: None, beside: None, before: None, heading: None, items };
        let item = |id: &'static str, label, value: u8, selected| crate::ToolSetItem { enabled: true, disabled_reason: None, label: localization.text(label), icon: "",
            action: UiAction::SetToolSetting { id: id.into(), value: f32::from(value) }, tap_action: None, selected, preview: None, changed: false };
        for choice in tool_settings::CHOICES.iter().filter(|choice| {
            choice.applies(brush)
                && (choice.id != "squash_direction"
                    || (brush.aspect - 1.0).abs() > 1e-6
                    || (defaults.aspect - 1.0).abs() > 1e-6)
        }) {
            let current = choice.value(brush);
            choices.push(if choice.toggle {
                ToolOption::Checklist { id: choice.id, label: std::sync::Arc::from(""), items: vec![item(choice.id, choice.label, u8::from(current == 0), current == 1)] }
            } else {
                dropdown(choice.id, localization.text(choice.label), (choice.options)().into_iter().map(|(value, label)| item(choice.id, label, value, value == current)).collect())
            });
        }
        if tool_settings::color_mixing_visible(brush) {
            let items = tool_settings::COLOR_MIXING_COMMANDS.into_iter().map(|command| {
                let state = self.command(command);
                state.choice_item(state.label.clone())
            }).collect();
            choices.push(dropdown(tool_settings::COLOR_MIXING, localization.text(MessageId::TOOL_ACTION_GROUP_COLOR_MIXING), items));
        }
        let empty_curves = std::collections::BTreeMap::new();
        let curves = self.tools.curves.get(&preset).unwrap_or(&empty_curves);
        let default_curves = self.tools.brushes.get(&preset).map_or(&empty_curves, |own| &own.curves);
        let tip_override = self.tools.tips.get(&preset);
        let default_tip = self
            .tools
            .brushes
            .get(&preset)
            .and_then(|own| own.tip.as_ref())
            .filter(|_| !self.tools.brush_types.contains_key(&preset));
        let texture_override = self.tools.textures.get(&preset);
        let default_texture = self
            .tools
            .brushes
            .get(&preset)
            .and_then(|own| own.texture.as_ref())
            .filter(|_| !self.tools.brush_types.contains_key(&preset));
        let tip_library = self.papers.tip_entries.as_deref().unwrap_or(&[]);
        let paper_library = self.papers.entries.as_deref().unwrap_or(&[]);
        let document_paper_key = self.active_document_paper_key();
        let input = BrushSettingsInput {
            preset,
            base_preset: self.state.brush.base,
            title: self.tools.label(preset, &self.state.localization).unwrap_or_default(),
            own: self.tools.brushes.contains_key(&preset),
            space,
            paints_color: self.state.brush.tool != Tool::Eraser,
            brush,
            defaults: &defaults,
            controls: &self.state.tool_settings,
            choices: &choices,
            panel: self.state.key_settings.as_deref().unwrap_or_default(),
            curves,
            default_curves,
            tip_override,
            default_tip,
            texture_override,
            default_texture,
            default_brush_type,
            tip_library,
            paper_library,
            document_paper_key,
            pad_color: if crate::toolbar_preview::shape_only(self.state.brush.tool, brush) { PAD_SHAPE_COLOR } else { self.state.brush.color },
            bounds,
        };
        self.state.brush_settings = Some(brush_settings::view(input, session, &self.state.localization));
    }
}
