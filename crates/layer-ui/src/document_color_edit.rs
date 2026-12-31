//! Shared preparation/publication policy for host document color workflows.
use super::*;
use layer_core::{ColorTransition, PreparedColorTransition, Document, Edit, RecordChange};

/// Viewing mode is transient. Saved SDR and print recipes are document data,
/// independently of whether either simulation is currently visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofMode { #[default] Off, Sdr, Print }

#[derive(Clone, Copy, Debug)]
pub struct HdrView {
    pub rendition: Option<layer_core::color::hdr::SdrRendition>,
    pub preview_sdr: bool,
    pub change: crate::UiChange,
}

impl ProofMode {
    pub const fn available(hdr: bool) -> &'static [Self] {
        if hdr { &[Self::Off, Self::Sdr, Self::Print] } else { &[Self::Off, Self::Print] }
    }
    pub const fn id(self) -> &'static str {
        match self { Self::Off => "off", Self::Sdr => "sdr", Self::Print => "print" }
    }
    pub fn label(self, loc: &Localizer) -> std::sync::Arc<str> {
        match self { Self::Off => loc.text(MessageId::COLOR_FEATURES_PROOF_MODE_OFF), Self::Sdr => "SDR".into(),
            Self::Print => loc.text(MessageId::COLOR_FEATURES_PROOF_MODE_PRINT) }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SdrGesture {
    pub(crate) original: layer_core::color::hdr::SdrRendition,
    pub(crate) contact: Option<ContactId>,
}

impl<R: CanvasRenderer> UiSession<R> {
    fn sdr_rendition_edit(&self, recipe: layer_core::color::hdr::SdrRendition) -> Result<Edit, String> {
        let document = self.engine.document();
        let mut output = document.output().clone();
        output.sdr = recipe;
        Ok(Edit::Output(RecordChange::replace(&document.artwork.outputs, document.artwork.default_output, Some(output)).map_err(error)?))
    }

    pub fn proof_mode(&self) -> ProofMode {
        if self.state.soft_proof { ProofMode::Print }
        else if self.state.preview_sdr { ProofMode::Sdr }
        else { ProofMode::Off }
    }
    /// The Print page can be selected before a profile is ready. It is not a
    /// rendered proof until preparation succeeds; Off cancels that selection.
    pub fn proof_panel_mode(&self) -> ProofMode {
        if self.proof_setup_pending { ProofMode::Print } else { self.proof_mode() }
    }
    pub fn gamut_warning_available(&self) -> bool { self.engine.document().output().proof.is_some() }
    /// HDR output is shown only while no proof page (including a pending Print
    /// setup) or gamut warning asks for the SDR rendition.
    pub fn hdr_presentation_allowed(&self) -> bool {
        self.proof_panel_mode() == ProofMode::Off && !self.state.gamut_warning
    }
    pub fn interface_headroom(&self) -> f32 {
        let hdr = self.engine.document().composition().color.depth.is_float() && self.hdr_presentation_allowed();
        if hdr { self.state.display_headroom } else { 1. }
    }
    pub fn select_proof_mode(&mut self, mode: ProofMode) -> Result<UiChange, crate::ColorFeatureError> {
        if mode == ProofMode::Print && self.engine.document().output().proof.is_none() {
            let change = self.set_proof_mode(ProofMode::Off)?;
            self.last_proof_mode = Some(ProofMode::Print);
            self.proof_setup_pending = true;
            return Ok(change);
        }
        self.set_proof_mode(mode)
    }
    /// Shared menu/shortcut policy; hosts reveal the panel only when enabling.
    pub fn toggle_proof(&mut self) -> Result<UiChange, crate::ColorFeatureError> {
        let mode = if self.proof_panel_mode() != ProofMode::Off {
            ProofMode::Off
        } else {
            match self.last_proof_mode {
                Some(ProofMode::Print) => ProofMode::Print,
                _ if self.engine.document().composition().color.depth.is_float() => ProofMode::Sdr,
                _ => ProofMode::Print,
            }
        };
        self.select_proof_mode(mode)
    }
    pub fn set_proof_mode(&mut self, mode: ProofMode) -> Result<UiChange, crate::ColorFeatureError> {
        self.require_proof_idle()?;
        if mode == ProofMode::Sdr && !self.engine.document().composition().color.depth.is_float() {
            return Err(crate::ColorFeatureError::ProofAlreadySdr);
        }
        if mode == ProofMode::Print && self.engine.document().output().proof.is_none() {
            return Err(crate::ColorFeatureError::ProofChoosePrintProfile);
        }
        self.proof_setup_pending = false;
        if mode != ProofMode::Off { self.last_proof_mode = Some(mode); }
        self.state.preview_sdr = mode == ProofMode::Sdr;
        self.state.soft_proof = mode == ProofMode::Print;
        if mode != ProofMode::Print { self.state.gamut_warning = false; }
        self.refresh_commands();
        Ok(self.changed(regions::COMMANDS | regions::BRUSH, true))
    }
    fn finish_sdr_gesture(&mut self, cancel: bool, recipe: Option<layer_core::color::hdr::SdrRendition>) -> Result<bool, String> {
        let Some(gesture) = self.sdr_gesture.take() else { return Ok(false) };
        let target = recipe.unwrap_or_else(|| self.engine.document().output().sdr);
        self.engine.preview_edit(self.sdr_rendition_edit(gesture.original)?).map_err(error)?;
        if !cancel && !self.workspace_read_only() && !self.workspace_transition && !self.rendering_suspended && target != gesture.original {
            self.engine.apply_edit(self.sdr_rendition_edit(target)?).map_err(error)?;
        }
        self.refresh_document();
        self.refresh_commands();
        Ok(true)
    }
    pub(super) fn cancel_sdr_gesture(&mut self) -> Result<bool, String> {
        self.finish_sdr_gesture(true, None)
    }
    pub fn edit_sdr_rendition(&mut self, phase: ContactPhase, recipe: layer_core::color::hdr::SdrRendition) -> Result<UiChange, crate::ColorFeatureError> {
        self.edit_sdr_rendition_contact(phase, recipe, None)
    }
    pub(crate) fn edit_sdr_rendition_contact(&mut self, phase: ContactPhase, recipe: layer_core::color::hdr::SdrRendition, contact: Option<ContactId>) -> Result<UiChange, crate::ColorFeatureError> {
        if phase == ContactPhase::Down {
            if let Some(id) = contact && !self.contact_id_fresh(id) {
                return Ok(self.changed(0, false));
            }
            if self.conflicts_for(crate::control_offers::EditPlaces::DRAWING, contact) {
                if let Some(id) = contact { self.controls.record_contact(id); }
                return Ok(self.changed(0, false));
            }
            self.require_proof_idle()?;
            if !self.engine.document().composition().color.depth.is_float() {
                return Err(crate::ColorFeatureError::ProofHdrArtwork);
            }
            if recipe.validate().is_err() {
                return Err(crate::ColorFeatureError::ProofInvalidRendition);
            }
            if let Some(id) = contact { self.controls.record_contact(id); }
            self.sdr_gesture = Some(SdrGesture { original: self.engine.document().output().sdr, contact });
        } else if !self.sdr_gesture.as_ref().is_some_and(|g| g.contact == contact) {
            return Ok(self.changed(0, false));
        }
        if phase == ContactPhase::Cancel || self.workspace_read_only() || self.workspace_transition || self.rendering_suspended {
            self.finish_sdr_gesture(true, None)?;
        } else {
            if recipe.validate().is_err() {
                self.finish_sdr_gesture(true, None)?;
                return Err(crate::ColorFeatureError::ProofInvalidRendition);
            }
            if phase == ContactPhase::Up {
                self.finish_sdr_gesture(false, Some(recipe))?;
            } else {
                self.engine.preview_edit(self.sdr_rendition_edit(recipe)?).map_err(error)?;
                self.refresh_document();
                self.refresh_commands();
            }
        }
        let mut change = self.changed(regions::DOCUMENT | regions::COMMANDS | regions::BRUSH, true);
        if contact.is_some() { change.control_admitted = true; }
        Ok(change)
    }
    pub(crate) fn end_sdr_contact_by_id(&mut self, id: ContactId, cancel: bool) -> Result<Option<UiChange>, String> {
        if !self.sdr_gesture.as_ref().is_some_and(|g| g.contact == Some(id)) {
            return Ok(None);
        }
        self.finish_sdr_gesture(cancel, None)?;
        Ok(Some(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::BRUSH, true)))
    }
    pub fn effective_sdr_rendition(&self) -> layer_core::color::hdr::SdrRendition {
        self.engine.document().output().sdr
    }
    pub fn sync_hdr_view(&mut self, display_headroom: f32) -> HdrView {
        let change = self.set_display_headroom(display_headroom);
        let rendition = self.engine.document().composition().color.depth.is_float().then(|| self.effective_sdr_rendition());
        HdrView { rendition, preview_sdr: !self.hdr_presentation_allowed(), change }
    }
    pub fn set_display_headroom(&mut self, headroom: f32) -> crate::UiChange {
        if self.state.display_headroom == headroom { return crate::UiChange::default(); }
        self.state.display_headroom = headroom;
        self.refresh_commands();
        self.changed(regions::COMMANDS | regions::BRUSH, true)
    }

    pub fn set_sdr_rendition(&mut self, recipe: layer_core::color::hdr::SdrRendition) -> Result<UiChange,crate::ColorFeatureError> {
        self.require_proof_idle()?;
        if !self.engine.document().composition().color.depth.is_float() { return Err(crate::ColorFeatureError::ProofHdrArtwork); }
        recipe.validate().map_err(|_| crate::ColorFeatureError::ProofInvalidRendition)?;
        if recipe != self.engine.document().output().sdr { self.engine.apply_edit(self.sdr_rendition_edit(recipe)?).map_err(error)?; }
        self.refresh_document(); self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::BRUSH, true))
    }

    /// A host validates the actual bidirectional ICC transform before publishing
    /// this saved recipe. Temporary comparison toggles never enter history.
    pub fn set_proof_recipe(&mut self, recipe: Option<layer_core::color::ProofRecipe>) -> Result<UiChange, crate::ColorFeatureError> {
        self.require_proof_idle()?;
        if let Some(recipe) = &recipe { recipe.validate()?; }
        if recipe != self.engine.document().output().proof {
            let document = self.engine.document();
            let mut output = document.output().clone();
            output.proof = recipe;
            let edit = Edit::Output(RecordChange::replace(&document.artwork.outputs, document.artwork.default_output, Some(output)).map_err(error)?);
            self.engine.apply_edit(edit).map_err(error)?;
        }
        self.state.soft_proof = self.engine.document().output().proof.is_some();
        self.proof_setup_pending = false;
        if self.state.soft_proof {
            self.last_proof_mode = Some(ProofMode::Print);
            self.state.preview_sdr = false;
        }
        if !self.state.soft_proof { self.state.gamut_warning = false; }
        self.refresh_document();
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::COMMANDS, true))
    }

    pub fn prepare_document_color_transition(
        &self,
        transition: ColorTransition,
    ) -> Result<(PreparedColorTransition, Document), String> {
        self.require_document_snapshot_idle()?;
        self.require_document_idle()?;
        let prepared = self
            .engine
            .prepare_color_transition(transition)
            .map_err(error)?;
        let project = prepared.document().clone();
        Ok((prepared, project))
    }

    pub fn commit_document_color_transition(
        &mut self,
        prepared: PreparedColorTransition,
    ) -> Result<UiChange, String> {
        self.require_document_snapshot_idle()?;
        self.require_document_idle()?;
        let mut colors = self.state.colors.clone();
        colors.set_rgb_space(prepared.document().composition().color.space)?;
        colors.set_document_depth(prepared.document().composition().color.depth)?;
        self.engine
            .commit_color_transition(prepared)
            .map_err(error)?;
        self.state.colors = colors;
        self.discard_render_requests();
        self.cursor.hover.reset();
        self.refresh_document();
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS, true))
    }
}
