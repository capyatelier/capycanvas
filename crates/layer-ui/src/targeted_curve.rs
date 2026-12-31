use super::*;
use super::calibration::CalibrationFailure;
use layer_core::{ArtworkQuery,ArtworkSample,ArtworkSampleRequest,ArtworkSource,EffectValue,Point,authored::{EffectBaseline,Occurrence,OccurrenceHandle,CoverageSource}};
use std::sync::Arc;

pub(super) struct TargetedCurve {
    layer:OccurrenceHandle,
    epoch:u64,
    document_epoch:u64,
    pub(crate) trial_serial: Option<u64>,
    page:u8,
    contact:Option<Contact>,
}
struct Contact {
    pointer:(PointerKind,u64),
    request:ArtworkSampleRequest,
    expected:EffectBaseline,
    occurrence:Occurrence,
    coverage:Option<CoverageSource>,
    start:f32,
    current:f32,
    scale:f32,
    released:bool,
    submitted:bool,
    point:Option<(Vec<[f32;2]>,usize)>,
}
impl<R:CanvasRenderer> UiSession<R> {
    pub(super) fn targeted_curve_busy(&self)->bool {self.targeted_curve.as_ref().is_some_and(|mode|mode.contact.is_some())}
    pub(super) fn cancel_targeted_contact(&mut self)->Result<(),String> {
        if let Some(contact)=self.targeted_curve.as_mut().and_then(|mode|mode.contact.take()) {
            if contact.submitted {self.engine.backend_mut().cancel_snapshot();}
            if contact.point.is_some() {self.cancel_effect_gesture()?;}
        }
        self.sync_targeted_page();Ok(())
    }
    pub(super) fn sync_targeted_page(&mut self) {
        if let Some(mode)=&mut self.targeted_curve {
            let view = match mode.trial_serial {
                Some(serial) => self.filter_trial.as_ref().filter(|t| t.serial == serial).map(|t| &t.properties),
                None => Some(&self.state.layer_properties),
            };
            if let Some(view) = view {
                mode.epoch = view.epoch;
                mode.page = histogram::tonal_page_channel(view.page.as_deref());
            }
        }
    }
    pub(super) fn start_targeted_curve(&mut self,layer:u64,epoch:u64)->Result<(),String> {
        if self.targeted_curve.is_some() {self.cancel_picker();return Ok(());}
        self.require_idle()?;
        let trial_serial = self.filter_trial_serial_for(layer);
        let document=self.filter_trial_document(layer).unwrap_or_else(|| self.engine.document());
        let handle = occurrence_handle(layer)?;
        if document.is_locked(handle) || document.scene().effect(handle).is_none_or(|e|e.program.id.as_ref()!="curves") {return Err("Choose a Curves adjustment".into());}
        self.cancel_picker();self.cancel_auto_levels();self.yield_histogram();self.start_picker()?;
        self.eyedropper.cancel();self.eyedropper.layer=false;
        self.targeted_curve=Some(TargetedCurve {layer:handle,epoch,document_epoch:self.state.document_file.epoch,trial_serial,page:0,contact:None});
        self.sync_targeted_page();self.refresh_tools();Ok(())
    }
    pub(super) fn targeted_curve_input(&mut self,input:&UiInput)->Result<Option<UiChange>,String> {
        let changed=regions::DOCUMENT|regions::BRUSH|regions::COMMANDS|regions::COLOR_PREVIEW|regions::SETTINGS_BAR;
        match *input {
            UiInput::Blur=>{self.cancel_picker();return Ok(None);},
            UiInput::Key {ref key,pressed:true,editing:false,..} if key.eq_ignore_ascii_case("escape")=>{self.cancel_picker();},
            UiInput::Pointer {id,kind,phase,button,position,..}=> {
                if position.iter().any(|v|!v.is_finite()) {return Ok(Some(UiChange::default()));}
                let Some(mode)=&self.targeted_curve else {return Ok(None);};
                if phase==ContactPhase::Down && button==PointerButton::Primary && mode.contact.is_none() {
                    let Some(document) = self.document_for_serial(mode.trial_serial) else { return Ok(Some(UiChange::default())); };
                    let original=effects::effect_baseline(document,mode.layer)?;
                    let occurrence=document.scene().occurrence(mode.layer).ok_or("The adjustment was removed")?.clone();
                    let coverage=document.scene().mask(mode.layer).map(|(_,source)|source.clone());
                    let point=self.state.camera.input_transform().map(Point {x:position[0],y:position[1]});
                    let mut query=ArtworkQuery::new(document,ArtworkSource::EffectInput(mode.layer));Arc::make_mut(&mut query.snapshot).context=self.engine.evaluation_context(&document.artwork);
                    let scale=self.logical_viewport.map_or(1.,|logical|self.state.camera.viewport[0] as f32/logical[0]);
                    self.targeted_curve.as_mut().unwrap().contact=Some(Contact {pointer:(kind,id),request:ArtworkSampleRequest {query,position:[point.x,point.y],width:5},expected:original,occurrence,coverage,start:position[1],current:position[1],scale,released:false,submitted:false,point:None});
                } else if mode.contact.as_ref().is_some_and(|contact|contact.pointer==(kind,id) && !contact.released) {
                    if phase==ContactPhase::Cancel {self.cancel_targeted_contact()?;}
                    else if matches!(phase,ContactPhase::Move|ContactPhase::Up) {
                        let contact=self.targeted_curve.as_mut().unwrap().contact.as_mut().unwrap();contact.current=position[1];contact.released=phase==ContactPhase::Up;
                        let revision=self.engine.document().revision;
                        self.advance_targeted_curve()?;
                        if self.engine.document().revision!=revision {self.refresh_document();}
                    }
                } else {return Ok(Some(UiChange::default()));}
            },
            _=>return Ok(None),
        }
        Ok(Some(self.changed(changed,true)))
    }
    fn advance_targeted_curve(&mut self)->Result<(),String> {
        let Some(mut mode)=self.targeted_curve.take() else {return Ok(());};
        let outcome=(|| {
            let Some(contact)=mode.contact.as_mut() else {return Ok(());};
            let Some((points,index))=&contact.point else {return Ok(());};
            let mut changed=points.clone();changed[*index][1]=(points[*index][1]+(contact.start-contact.current)/(contact.scale*255.)).clamp(0.,1.);
            let key=layer_core::CURVE_KEYS[usize::from(mode.page)].to_string();
            let token = occurrence_token(mode.layer);
            let action=EffectAction::Set {layer:token,key:key.clone(),value:EffectValue::Curve(changed.clone())};
            let started=self.effect_gesture.is_some();
            self.effect_gesture_action(if started {ContactPhase::Move} else {ContactPhase::Down},action.clone())?;
            self.property_editor_mut_for(token).select(token,mode.epoch,&key,Some(*index),&changed);
            if contact.released {
                self.effect_gesture_action(ContactPhase::Up,action)?;
                mode.contact=None;
                mode.epoch=self.property_view_for(token).epoch;
            } else {
                contact.expected = effects::effect_baseline(self.document_for_serial(mode.trial_serial).unwrap(), mode.layer)?;
            }
            Ok(())
        })();
        self.targeted_curve=Some(mode);outcome
    }
    pub(super) fn poll_targeted_curve(&mut self)->u32 {
        let Some(mut mode)=self.targeted_curve.take() else {return 0;};
        let current = self.trial_target_document(mode.trial_serial, mode.layer, mode.document_epoch, mode.epoch)
            .is_some_and(|doc| mode.contact.as_ref().is_none_or(|c| {
                c.request.query.matches_source(doc)
                    && doc.scene().effect_application(mode.layer) == Some(&c.expected.application)
                    && doc.scene().occurrence(mode.layer) == Some(&c.occurrence)
                    && doc.scene().mask(mode.layer).map(|(_, source)| source) == c.coverage.as_ref()
            }));
        if !current {self.targeted_curve=Some(mode);self.cancel_picker();return regions::DOCUMENT|regions::BRUSH|regions::COMMANDS|regions::SETTINGS_BAR;}
        let Some(contact)=mode.contact.as_mut() else {self.targeted_curve=Some(mode);return 0;};
        let mut ready=false;
        let result=if contact.point.is_some() {Ok(())}
        else if contact.submitted {
            if let Some(result)=self.engine.backend_mut().take_snapshot() {
                contact.submitted=false;
                result.map_err(error).map_err(CalibrationFailure::Diagnostic).and_then(|result| {
                    let layer_render::SnapshotResult::ArtworkSample(ArtworkSample::Color([r,g,b,_]))=result else {return Err(CalibrationFailure::Message(MessageId::RESOURCES_PICKER_EMPTY));};
                    let effect = effects::effect_draft(self.document_for_serial(mode.trial_serial).unwrap(), mode.layer)?;
                    contact.point=Some(layer_core::curves::targeted_curve_point(&effect,[r,g,b],contact.request.snapshot.view().composition().color.space,mode.page).map_err(|_|CalibrationFailure::Message(MessageId::RESOURCES_CALIBRATION_FAILED))?);
                    ready=true;Ok(())
                })
            } else {Ok(())}
        } else {
            self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::ArtworkSample(contact.request.clone())).map(|submitted|contact.submitted=submitted).map_err(error).map_err(CalibrationFailure::Diagnostic)
        };
        self.targeted_curve=Some(mode);
        if let Err(reason)=result.and_then(|()|if ready {self.advance_targeted_curve().map_err(CalibrationFailure::Diagnostic)} else {Ok(())}) {
            let _=self.cancel_targeted_contact();match reason {
                CalibrationFailure::Message(message)=>self.raise_message_notice(message),
                CalibrationFailure::Diagnostic(reason)=>self.notify(reason),
            }return regions::DOCUMENT | regions::SETTINGS_BAR;
        }
        if ready {regions::DOCUMENT|regions::BRUSH|regions::COMMANDS|regions::SETTINGS_BAR} else {0}
    }
}
