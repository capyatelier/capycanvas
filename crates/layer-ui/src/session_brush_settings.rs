use super::*;
use crate::brush_settings::{self, BrushSettingsAction, BrushSettingsInput, BrushSettingsSession};

const PAD_SHAPE_COLOR: [f32; 4] = [0.36, 0.36, 0.38, 1.];

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn brush_settings_action(&mut self, action: BrushSettingsAction) -> Result<UiChange, String> {
        use BrushSettingsAction::{BeginRename, CancelRename, Close, Open, PadStroke, Search, Section, Sections};
        let refresh = matches!(action, Open | Close | Section { .. } | Sections | Search { .. } | PadStroke { .. } | BeginRename | CancelRename);
        match action {
            BrushSettingsAction::Open => {
                if self.layer_interaction.tool != LayerCanvasTool::Paint {
                    return Err(self.localization().text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH).to_string());
                }
                self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
            }
            BrushSettingsAction::Close => self.brush_settings = None,
            BrushSettingsAction::Section { section } => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.section = section;
                session.query.clear();
                session.section_requested = true;
            }
            BrushSettingsAction::Sections => {
                let session = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?;
                session.section_requested = false;
                session.query.clear();
            }
            BrushSettingsAction::Search { query } => {
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.query = query;
            }
            BrushSettingsAction::PadStroke { points } => {
                let valid = |&[x, y, pressure]: &[f32; 3]| x.is_finite() && y.is_finite() && (0.0..=1.0).contains(&pressure);
                if points.len() < 2 || points.len() > crate::toolbar_preview::MAX_PAD_POINTS || !points.iter().all(valid) {
                    return Err("Draw a longer stroke on the pad".into());
                }
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.pad = Some(points.into());
            }
            BrushSettingsAction::ResetSetting { id } => {
                let defaults = self.tools.defaults(self.state.brush.preset)?;
                let brush = self.engine.configured_brush();
                let base = tool_settings::stored(tool_settings::base_setting(&id), brush);
                if !self.tool_setting_offered(base) { return Err("This setting is not used by the selected tool".into()); }
                let edits = std::iter::once(base).chain(tool_settings::dynamics_of(base).map(|(dynamic, _)| dynamic))
                    .filter_map(|id| Some((id, tool_settings::value(&defaults, id)?)))
                    .filter(|&(id, default)| tool_settings::value(brush, id).is_some_and(|current| current != default)).collect::<Vec<_>>();
                self.edit_brush(edits)?;
            }
            BrushSettingsAction::Undo | BrushSettingsAction::Redo => {
                let redo = matches!(action, BrushSettingsAction::Redo);
                let preset = self.state.brush.preset;
                let target = self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.history.step(redo)
                    .ok_or("There is nothing to undo in this brush")?;
                if target.is_empty() { self.tools.overrides.remove(&preset); } else { self.tools.overrides.insert(preset, target); }
                self.select_brush(preset)?;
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
                if self.tools.overrides.remove(&preset).is_some() {
                    self.select_brush(preset)?;
                }
            }
            BrushSettingsAction::Duplicate | BrushSettingsAction::SaveAsNew => {
                let preset = self.state.brush.preset;
                let save = action == BrushSettingsAction::SaveAsNew;
                if save && !self.tools.overrides.contains_key(&preset) { return Err("This brush has no changes to save".into()); }
                let copy = self.tools.duplicate(preset, &self.state.localization)?;
                if save { self.tools.overrides.remove(&preset); }
                self.select_brush(copy)?;
            }
            BeginRename | CancelRename => {
                if action == BeginRename && !self.tools.brushes.contains_key(&self.state.brush.preset) { return Err("Only your own brushes can be renamed".into()); }
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.naming = action == BeginRename;
            }
            BrushSettingsAction::Rename { name } => {
                self.tools.rename(self.state.brush.preset, &name, &self.state.localization)?;
                self.brush_settings.as_mut().ok_or("Brush Settings is closed")?.naming = false;
                self.refresh_tools();
            }
            BrushSettingsAction::Delete => {
                let preset = self.state.brush.preset;
                let before = self.tools.clone();
                let name = self.tools.label(preset, &self.state.localization).unwrap_or_default();
                let base = self.tools.delete(preset).ok_or("Only your own brushes can be deleted")?;
                let bookmarks = self.state.settings.slider_bookmarks.remove(&preset.to_string());
                if bookmarks.is_some() { self.request_settings_save()?; }
                self.select_brush(base)?;
                self.notify_deleted_brush(preset, name, before, bookmarks);
            }
        }
        if refresh { self.refresh_brush_settings(); }
        Ok(self.changed(crate::regions::BRUSH, false))
    }

    pub fn check_brush_name(&self, name: &str) -> Result<(), String> {
        self.tools.check_name(self.state.brush.preset, name, &self.state.localization)
    }

    pub(super) fn brush_editable(&self) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && !self.operation.active() && !self.cropping()
    }

    pub(super) fn tool_setting_offered(&self, id: &str) -> bool {
        tool_settings::shown(&self.state.tool_settings, tool_settings::base_setting(id)).is_some()
            || self.layer_interaction.tool == LayerCanvasTool::Paint && tool_settings::choice(id).is_some_and(|choice| choice.applies(self.engine.configured_brush()))
    }

    pub(crate) fn brush_pad_drawn(&self) -> bool {
        self.brush_settings.as_ref().is_some_and(|session| session.pad.is_some())
    }

    pub(crate) fn brush_pad_stroke(&self) -> crate::toolbar_preview::PadStroke {
        self.brush_settings.as_ref().and_then(|session| session.pad.clone()).unwrap_or_else(crate::toolbar_preview::sample_pad_stroke)
    }

    pub fn brush_swatch(&mut self, id: u32, known_request: Option<u64>) -> Result<Option<crate::BrushStamp>, String> {
        let brush = self.tools.brush_in(id, self.engine.document().composition().color.space)?;
        let tool = self.tools.tool_of(id).ok_or("Unknown brush")?;
        let key = self.preview_key_with(crate::toolbar_preview::StampPurpose::Swatch(id), brush, None);
        self.stamp_for(self.state.toolbar_context(), key, known_request, tool)
    }

    pub(super) fn restore_brush(&mut self, id: u32, before: &ToolMemory, bookmarks: Option<crate::toolbar_preview::SliderBookmarks>) -> Result<(), String> {
        self.tools.restore(id, before)?;
        if let Some(bookmarks) = bookmarks {
            self.state.settings.slider_bookmarks.insert(id.to_string(), bookmarks);
            self.request_settings_save()?;
        }
        self.select_brush(id)
    }

    fn request_settings_save(&mut self) -> Result<(), String> {
        self.request(HostRequestKind::SaveSettings { settings: Box::new(self.state.settings.clone()) })
    }

    pub(super) fn refresh_brush_settings(&mut self) {
        if !self.brush_editable() {
            self.brush_settings = None;
        }
        let preset = self.state.brush.preset;
        let Some(session) = self.brush_settings.as_mut() else {
            self.state.brush_settings = None;
            return;
        };
        session.history.observe(preset, self.tools.overrides.get(&preset).unwrap_or(&Default::default()));
        let Some(session) = self.brush_settings.as_ref() else { return };
        let Ok(defaults) = self.tools.defaults(preset) else {
            self.state.brush_settings = None;
            return;
        };
        let brush = self.engine.configured_brush();
        let mut choices = self.state.tool_extra.iter()
            .filter(|option| matches!(option, ToolOption::Choice { id: tool_settings::TAPER, .. }))
            .cloned().collect::<Vec<_>>();
        let localization = &self.state.localization;
        let dropdown = |id, label, items| ToolOption::Choice { id, label, segmented: false, labeled: true, columns: None, beside: None, before: None, heading: None, items };
        let item = |id: &'static str, label, value: u8, selected| crate::ToolSetItem { enabled: true, disabled_reason: None, label: localization.text(label), icon: "",
            action: UiAction::SetToolSetting { id: id.into(), value: f32::from(value) }, selected, preview: None };
        for choice in tool_settings::CHOICES.iter().filter(|choice| choice.applies(brush)) {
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
        let input = BrushSettingsInput {
            preset,
            title: self.tools.label(preset, &self.state.localization).unwrap_or_default(),
            own: self.tools.brushes.contains_key(&preset),
            brush,
            defaults: &defaults,
            controls: &self.state.tool_settings,
            choices: &choices,
            panel: self.state.key_settings.as_deref().unwrap_or_default(),
            pad_color: if crate::toolbar_preview::shape_only(self.state.brush.tool, brush) { PAD_SHAPE_COLOR } else { self.state.brush.color },
        };
        self.state.brush_settings = Some(brush_settings::view(input, session, &self.state.localization));
    }
}
