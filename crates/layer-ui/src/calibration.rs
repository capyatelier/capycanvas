use super::*;
use layer_core::{ArtworkSample, ArtworkSampleRequest, ArtworkSource, EffectValue, authored::EffectBaseline};
use std::sync::Arc;

pub(crate) struct Calibration {
    pub role:layer_core::levels::CalibrationRole,
    pub page:u8,
    pub original: EffectBaseline,
    pub epoch: u64,
    pub document_epoch: u64,
    pub trial_serial: Option<u64>,
    pub width: u32,
    pub request: Option<ArtworkSampleRequest>,
    pub queued: Option<[f32; 2]>,
    pub submitted: bool,
}

pub(super) enum CalibrationFailure { Message(MessageId), Diagnostic(String) }

impl From<String> for CalibrationFailure {
    fn from(reason: String) -> Self { Self::Diagnostic(reason) }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn start_calibration(&mut self, layer: u64, epoch: u64, role:layer_core::levels::CalibrationRole) -> Result<(), String> {
        self.require_idle()?;
        let trial_serial = self.filter_trial_serial_for(layer);
        let doc = self.filter_trial_document(layer).unwrap_or_else(|| self.engine.document());
        let handle = occurrence_handle(layer)?;
        if doc.is_locked(handle) || doc.scene().effect(handle).is_none_or(|effect| !matches!(effect.program.id.as_ref(),"white_balance"|"levels"|"curves")) {
            return Err(self.localization().text(MessageId::RESOURCES_ERROR_ARTWORK_REQUIRED).to_string());
        }
        let original = effects::effect_baseline(doc, handle)?;
        let page = histogram::tonal_page_channel(self.property_view_for(layer).page.as_deref());
        self.cancel_picker();
        self.cancel_auto_levels();self.yield_histogram();
        self.start_picker()?;
        self.eyedropper.layer = false;
        self.eyedropper.calibration = Some(Calibration { role, page, original, epoch, document_epoch: self.state.document_file.epoch,
            trial_serial, width: 5, request: None, queued: None, submitted: false });
        self.eyedropper.cancel();
        self.layer_interaction.tool = LayerCanvasTool::PickVisible;
        self.state.layer_tools.tool = LayerCanvasTool::PickVisible;
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn queue_calibration(&mut self, position: [f32; 2]) {
        if self.eyedropper.picking.finishing && self.eyedropper.calibration.as_ref().is_some_and(|calibration| calibration.submitted) {
            self.engine.backend_mut().cancel_snapshot();
            self.eyedropper.calibration.as_mut().unwrap().submitted = false;
        }
        let (trial_serial, occurrence, width) = {
            let Some(calibration) = self.eyedropper.calibration.as_mut() else { return; };
            if !self.eyedropper.picking.finishing {
                if self.eyedropper.picking.touch.is_none() { return; }
                if calibration.request.as_ref().is_some_and(|request| request.position == position) { return; }
                if calibration.submitted {
                    calibration.queued = Some(position);
                    return;
                }
            }
            calibration.queued = None;
            (calibration.trial_serial, calibration.original.occurrence, calibration.width)
        };
        let Some(doc) = self.document_for_serial(trial_serial) else { return; };
        let mut request = ArtworkSampleRequest::new(doc, ArtworkSource::EffectInput(occurrence), position, width);
        Arc::make_mut(&mut request.query.snapshot).context = self.engine.evaluation_context(&doc.artwork);
        if let Some(calibration) = self.eyedropper.calibration.as_mut() {
            calibration.request = Some(request);
        }
    }

    pub(super) fn poll_calibration(&mut self) -> u32 {
        let Some(mut calibration) = self.eyedropper.calibration.take() else { return 0; };
        let current = self.trial_target_document(calibration.trial_serial, calibration.original.occurrence, calibration.document_epoch, calibration.epoch)
            .is_some_and(|doc| calibration.request.as_ref().is_none_or(|request| request.matches_artwork(doc)));
        if !current {
            if calibration.submitted { self.engine.backend_mut().cancel_snapshot(); }
            self.cancel_picker();
            return regions::BRUSH | regions::COMMANDS | regions::COLOR_PREVIEW | regions::SETTINGS_BAR;
        }
        let completed = if calibration.submitted { self.engine.backend_mut().take_snapshot() } else { None };
        let result = if let Some(result) = completed {
            calibration.submitted = false;
            calibration.request = None;
            if !self.eyedropper.picking.finishing {
                self.state.color_picker.preview = match result {
                    Ok(layer_render::SnapshotResult::ArtworkSample(ArtworkSample::Color([r, g, b, _]))) =>
                        layer_core::color::RgbColor::from_linear(self.engine.document().composition().color.space, [r, g, b, 1.]).ok(),
                    _ => None,
                };
                let next = calibration.queued.take();
                self.eyedropper.calibration = Some(calibration);
                if let Some(position) = next { self.queue_calibration(position); }
                return regions::COLOR_PREVIEW;
            }
            Some(result.map_err(error).map_err(CalibrationFailure::Diagnostic).and_then(|result| {
                let layer_render::SnapshotResult::ArtworkSample(sample) = result else { return Err(CalibrationFailure::Diagnostic("Unexpected artwork sample".into())); };
                let ArtworkSample::Color([r, g, b, _]) = sample else {
                    return Err(CalibrationFailure::Message(MessageId::RESOURCES_PICKER_EMPTY));
                };
                let doc = self.document_for_serial(calibration.trial_serial).unwrap();
                let original = effects::effect_draft(doc, calibration.original.occurrence)?;
                let mut effect = original.clone();
                if effect.program.id.as_ref() == "curves" {
                    effect = layer_core::curves::calibrate_curves(&effect,[r,g,b],doc.composition().color.space,calibration.page,calibration.role)
                        .map_err(|_|CalibrationFailure::Message(MessageId::RESOURCES_CALIBRATION_FAILED))?;
                } else if effect.program.id.as_ref() == "levels" {
                    effect = layer_core::levels::calibrate_levels(&effect,[r,g,b],doc.composition().color.space,calibration.page,calibration.role)
                        .map_err(|_|CalibrationFailure::Message(MessageId::RESOURCES_CALIBRATION_FAILED))?;
                } else {
                    let preserve = effect.value("preserve_luminance") == Some(&EffectValue::Toggle(true));
                    let values = layer_core::white_balance_neutral([r,g,b],doc.composition().color.space,preserve)
                        .map_err(|_|CalibrationFailure::Message(MessageId::RESOURCES_PICKER_NEUTRAL_FAILED))?;
                    effect.set("temperature", EffectValue::Number(values[0])).map_err(str::to_string)?;
                    effect.set("tint", EffectValue::Number(values[1])).map_err(str::to_string)?;
                }
                if effect != original {
                    self.apply_effect_to_target(calibration.trial_serial, calibration.original.occurrence, effect)?;
                }
                Ok(())
            }))
        } else if !calibration.submitted && let Some(request) = &calibration.request {
            match self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::ArtworkSample(request.clone())).map_err(error) {
                Ok(submitted) => { calibration.submitted = submitted; None }
                Err(error) => Some(Err(CalibrationFailure::Diagnostic(error))),
            }
        } else { None };
        match result {
            Some(Ok(())) => regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::COLOR_PREVIEW | regions::SETTINGS_BAR,
            Some(Err(reason)) => {
                self.eyedropper.picking.finishing = false;
                calibration.request = None;
                self.eyedropper.calibration = Some(calibration);
                match reason {
                    CalibrationFailure::Message(message) => self.raise_message_notice(message),
                    CalibrationFailure::Diagnostic(reason) => self.notify(reason),
                }
                regions::BRUSH | regions::COMMANDS | regions::COLOR_PREVIEW | regions::SETTINGS_BAR
            }
            None => { self.eyedropper.calibration = Some(calibration); 0 }
        }
    }
}

pub(crate) struct AutoLevels {
    original:EffectBaseline,
    query:layer_core::ArtworkQuery,
    epoch:u64,
    document_epoch:u64,
    pub(crate) trial_serial: Option<u64>,
    page:u8,
    submitted:bool,
}
impl<R:CanvasRenderer> UiSession<R> {
    pub(super) fn cancel_auto_levels(&mut self) {
        if let Some(task) = self.auto_levels.take() {
            if task.submitted {
                self.engine.backend_mut().cancel_snapshot();
            }
            if task.trial_serial.is_some() {
                self.refresh_trial_properties();
            }
        }
    }
    pub(super) fn start_auto_levels(&mut self, layer: u64, epoch: u64) -> Result<(), String> {
        if let Some(active) = &self.auto_levels {
            let was_trial = active.trial_serial.is_some();
            self.cancel_auto_levels();
            if !was_trial {
                self.refresh_document();
            }
            return Ok(());
        }
        self.require_idle()?;
        let trial_serial = self.filter_trial_serial_for(layer);
        let document = self.filter_trial_document(layer).unwrap_or_else(|| self.engine.document());
        let handle = occurrence_handle(layer)?;
        if document.is_locked(handle) || document.scene().effect(handle).is_none_or(|effect| effect.program.id.as_ref() != "levels") {
            return Err("Choose a Levels adjustment".into());
        }
        let original = effects::effect_baseline(document, handle)?;
        let page = histogram::tonal_page_channel(self.property_view_for(layer).page.as_deref());
        let mut query = layer_core::ArtworkQuery::new(document, if page == 0 { ArtworkSource::EffectChannels(original.occurrence) } else { ArtworkSource::EffectInput(original.occurrence) });
        Arc::make_mut(&mut query.snapshot).context = self.engine.evaluation_context(&document.artwork);
        query.validate()?;
        self.cancel_picker();
        self.yield_histogram();
        self.auto_levels = Some(AutoLevels { original, query, epoch, document_epoch: self.state.document_file.epoch, trial_serial, page, submitted: false });
        if trial_serial.is_some() {
            self.refresh_trial_properties();
        } else {
            self.refresh_document();
        }
        Ok(())
    }
    pub(super) fn poll_auto_levels(&mut self)->u32 {
        let Some(mut task)=self.auto_levels.take() else {return 0;};
        let presented = if task.trial_serial.is_some() { self.state.settings_bar.is_some() } else { self.panel_is_presented(Panel::Properties) };
        let current = presented && !self.rendering_suspended
            && self.trial_target_document(task.trial_serial, task.original.occurrence, task.document_epoch, task.epoch)
                .is_some_and(|doc| task.query.matches_artwork(doc));
        if !current {
            if task.submitted {self.engine.backend_mut().cancel_snapshot();}
            if task.trial_serial.is_none() { self.refresh_document(); }
            return if task.trial_serial.is_some() { regions::SETTINGS_BAR } else { regions::DOCUMENT };
        }
        let outcome=if task.submitted {
            self.engine.backend_mut().take_snapshot().map(|result|result.map_err(error).map_err(CalibrationFailure::Diagnostic).and_then(|result| {
                let layer_render::SnapshotResult::LevelsStatistics(statistics)=result else {return Err(CalibrationFailure::Diagnostic("Unexpected Auto statistics".into()));};
                let doc = self.document_for_serial(task.trial_serial).unwrap();
                let original = effects::effect_draft(doc, task.original.occurrence)?;
                let candidate = layer_core::levels::auto_levels(&original,&statistics,task.page).map_err(|_|CalibrationFailure::Message(MessageId::RESOURCES_LEVELS_AUTO_FAILED))?;
                if candidate != original {
                    self.apply_effect_to_target(task.trial_serial, task.original.occurrence, candidate)?;
                }
                Ok(())
            }))
        } else {
            match self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::LevelsStatistics(task.query.clone())) {
                Ok(submitted)=>{task.submitted=submitted;None},Err(reason)=>Some(Err(CalibrationFailure::Diagnostic(error(reason)))),
            }
        };
        match outcome {
            None=>{self.auto_levels=Some(task);0},
            Some(result)=>{if let Err(reason)=result {match reason {
                CalibrationFailure::Message(message)=>self.raise_message_notice(message),
                CalibrationFailure::Diagnostic(reason)=>self.notify(reason),
            }}
            if task.trial_serial.is_some() { regions::SETTINGS_BAR } else { self.refresh_document(); regions::DOCUMENT }},
        }
    }
}
