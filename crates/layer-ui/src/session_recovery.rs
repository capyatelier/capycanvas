use super::*;
use layer_core::{authored::ArtworkCapture, package::{ImmutableBacking, session::{EditorCapture, OpenSession, SessionMetadata}, session_store::{CopyOffer, Refusal}}, PortableId, ProjectLimits};
#[path="session_away.rs"]
pub mod away;
#[path="session_import.rs"]
pub mod import;
use std::{collections::{BTreeMap, BTreeSet}, sync::atomic::{AtomicBool, AtomicU64, Ordering}};

pub const CHECKPOINT_INTERVAL_MS: u64 = 2_000;
pub const MAX_SESSION_DRAWINGS: usize = 1024;
pub const MAX_SESSION_DRAWING_ID: u64 = (1u64<<53)-1;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_UNSAVED_NAME_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowClose {
    KeepDrawings,
    CloseDrawings,
}
impl WindowClose {
    pub fn with_other_windows(other_windows: usize) -> Self {
        if other_windows == 0 { Self::KeepDrawings } else { Self::CloseDrawings }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionCamera {
    pub center: [f32; 2],
    pub zoom: f32,
    pub rotation: f32,
    pub flipped: [bool; 2],
    pub zoom_locked: bool,
    pub rotation_locked: bool,
}
impl SessionCamera {
    pub(super) fn capture(camera: &Camera) -> Self {
        let Camera {revision:_,viewport:_,zoom,rotation,zoom_locked,rotation_locked,flipped,translation:_,work_area:_,fit:_}=camera;
        let [x,y] = camera.view_center();
        let center = camera.input_transform().map(layer_core::Point {x,y});
        Self {center:[center.x,center.y],zoom:*zoom,rotation:*rotation,
            flipped:*flipped,zoom_locked:*zoom_locked,rotation_locked:*rotation_locked}
    }
    pub(crate) fn restore(&self, current: &Camera) -> Result<Camera,String> {
        if !self.center.into_iter().chain([self.zoom,self.rotation]).all(f32::is_finite)
            || !crate::camera::ZOOM_RANGE.contains(&self.zoom) {
            return Err("Invalid session camera".into());
        }
        let mut camera=current.clone();
        camera.zoom=self.zoom;camera.rotation=self.rotation;camera.flipped=self.flipped;
        camera.zoom_locked=self.zoom_locked;camera.rotation_locked=self.rotation_locked;
        camera.center_on(self.center);
        if !camera.document_to_surface().into_iter().all(f32::is_finite) {return Err("Invalid session camera".into());}
        camera.revision=current.revision.checked_add(1).ok_or("Camera generation exhausted")?;
        Ok(camera)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestinationFingerprint {pub bytes:u64,pub sha256:String}
impl DestinationFingerprint {
    pub fn validate(&self)->Result<(),String> {
        if self.sha256.len()!=64 || !self.sha256.bytes().all(|c|c.is_ascii_hexdigit()) {return Err("Invalid saved-file fingerprint".into());}
        Ok(())
    }
}

pub type SessionExport = ExportRepeat<ExportProfile<layer_core::color::ProfileReference<PortableId>>>;
pub(super) fn detach_export(last:&ExportRepeat)->SessionExport {
    use layer_core::color::{ColorProfile,ProfileReference};
    let profile=match &last.recipe.profile.profile {ColorProfile::Builtin(space)=>ProfileReference::Builtin(*space),ColorProfile::Icc(bytes)=>ProfileReference::Embedded(bytes.id())};
    ExportRepeat {recipe:last.recipe.clone().with_profile(last.recipe.profile.clone().with_profile(profile)),location:last.location.clone(),psd_report:last.psd_report.clone()}
}
fn resolve_export(last:&SessionExport,profiles:&[layer_core::color::ColorProfile])->Result<ExportRepeat,String> {
    use layer_core::color::{ColorProfile,ProfileReference};
    let profile=match &last.recipe.profile.profile {
        ProfileReference::Builtin(space) if profiles.is_empty()=>ColorProfile::Builtin(*space),
        ProfileReference::Embedded(id)=>match profiles {
            [ColorProfile::Icc(bytes)] if bytes.id()==*id && !bytes.is_empty() && bytes.len()<=layer_core::color::source::MAX_PROFILE_BYTES=>ColorProfile::Icc(bytes.clone()),
            _=>return Err("Missing or conflicting session export profile".into()),
        },
        _=>return Err("Unused session export profile".into()),
    };
    let resolved=ExportRepeat {recipe:last.recipe.clone().with_profile(last.recipe.profile.clone().with_profile(profile)),location:last.location.clone(),psd_report:last.psd_report.clone()};
    Ok(resolved)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedGuideChoice {
    None,
    Guide(PortableId),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionDocumentState {
    pub camera: SessionCamera,
    pub location: Option<DocumentLocation>,
    pub unsaved_name: Option<String>,
    pub saved_checkpoint: u64,
    pub unpublished: bool,
    pub recovered: bool,
    pub destination: Option<DestinationFingerprint>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="deserialize_lenient_doubt")]
    pub doubt: Option<crate::DestinationDoubt>,
    #[serde(deserialize_with="deserialize_last_export")]
    pub last_export: Option<SessionExport>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="deserialize_saved_rasters")]
    pub saved_rasters: Option<u64>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub gallery: Option<crate::DocumentOrigin>,
    #[serde(default,skip_serializing_if="std::ops::Not::not",deserialize_with="deserialize_lenient_bool")]
    pub pending_import: bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="deserialize_lenient_opt_string")]
    pub pending_import_source: Option<String>,
    #[serde(default,skip_serializing_if="std::ops::Not::not",deserialize_with="deserialize_lenient_bool")]
    pub pending_import_mark_seen: bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not",deserialize_with="deserialize_lenient_bool")]
    pub guides_hidden: bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not",deserialize_with="deserialize_lenient_bool")]
    pub guides_unsnapped: bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="deserialize_lenient_guide_choice")]
    pub active_guide: Option<SavedGuideChoice>,
}
fn deserialize_lenient_doubt<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Option<crate::DestinationDoubt>,D::Error> {
    let value=serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<crate::DestinationDoubt>(value).ok().filter(|doubt|doubt.validate().is_ok()))
}
fn deserialize_lenient_guide_choice<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Option<SavedGuideChoice>,D::Error> {
    let value=serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<SavedGuideChoice>(value).ok().filter(|choice| !matches!(choice, SavedGuideChoice::Guide(id) if id.bytes() == [0; 16])))
}
fn deserialize_lenient_bool<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<bool,D::Error> {
    let value=serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(false))
}
fn deserialize_lenient_opt_string<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Option<String>,D::Error> {
    let value=serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
        .map(str::to_owned))
}
fn deserialize_saved_rasters<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Option<u64>,D::Error> {
    let value=serde_json::Value::deserialize(deserializer)?;
    Ok(Some(value.as_u64().filter(|content|*content<=super::document_files::EXACT_JSON_INTEGER).unwrap_or(0)))
}
fn deserialize_last_export<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Option<SessionExport>,D::Error> {
    Option::<SessionExport>::deserialize(deserializer)
}
impl SessionDocumentState {
    pub fn name(&self) -> Option<&str> {
        crate::document_name(self.gallery.as_ref(), self.location.as_ref(), self.unsaved_name.as_deref())
    }
    fn validate(&self)->Result<(),String> {
        if let Some(location)=&self.location {location.validate().map_err(|_|"Invalid session save destination")?;}
        if let Some(gallery)=&self.gallery {gallery.validate()?;}
        if self.unsaved_name.as_ref().is_some_and(|name|name.len()>MAX_UNSAVED_NAME_BYTES || name.chars().any(char::is_control)) {return Err("Invalid session drawing name".into());}
        if let Some(destination)=&self.destination {destination.validate()?;}
        if let Some(doubt)=&self.doubt {doubt.validate()?;}
        if let Some(last)=&self.last_export {
            last.location.validate().map_err(|_|"Invalid session export destination")?;
            if last.recipe.profile.name.len()>1024 || last.recipe.profile.name.chars().any(char::is_control) {
                return Err("Invalid session export profile".into());
            }

        }
        self.camera.restore(&Camera::new([1,1],[1,1]))?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionStamp {
    pub artwork:PortableId,
    pub camera_navigation:u64,
    pub epoch:u64,
    pub revision:u64,
    pub working_generation:u64,
    pub checkpoint:u64,
    pub state:SessionDocumentState,
    #[serde(default)]
    pub wet:bool,
}
impl SessionStamp {
    pub fn same_editor(&self,other:&Self)->bool {
        let Self {artwork,camera_navigation:_,epoch,revision,working_generation,checkpoint,state:_,wet:_}=self;
        *artwork==other.artwork && *epoch==other.epoch && *revision==other.revision && *working_generation==other.working_generation && *checkpoint==other.checkpoint
    }
}

#[derive(Clone, Debug)]
pub struct SessionCapture {pub editor:EditorCapture,pub state:SessionDocumentState,profiles:Vec<layer_core::color::ColorProfile>,editor_stamp:crate::EditorStamp}
impl SessionCapture {
    pub fn editor_stamp(&self)->&crate::EditorStamp {&self.editor_stamp}
    pub fn artwork(&self)->&ArtworkCapture {self.editor.artwork()}
    pub fn metadata(&self)->Result<SessionMetadata,String> {
        self.state.validate()?;
        if let Some(last)=&self.state.last_export {resolve_export(last,&self.profiles)?.recipe.validate().map_err(|_|"Invalid session export recipe")?;} else if !self.profiles.is_empty() {return Err("Unused session export profile".into());}
        Ok(SessionMetadata {value:serde_json::to_value(&self.state).map_err(|e|e.to_string())?,profiles:self.profiles.clone()})
    }
    pub async fn checkpoint(&self,store:&mut layer_core::package::session_store::SessionStore,cancel:&AtomicBool)->Result<PortableId,String> {
        store.checkpoint(&self.editor,self.metadata()?,cancel).await
    }
    pub async fn checkpoint_marked(&self,store:&mut layer_core::package::session_store::SessionStore,mark:layer_core::package::session_store::HeadMark,cancel:&AtomicBool)->Result<PortableId,String> {
        store.checkpoint_marked(&self.editor,self.metadata()?,mark,cancel).await
    }

}

struct RestoredView {
    camera: SessionCamera,
    guides_hidden: bool,
    guides_unsnapped: bool,
    active_guide: Option<SavedGuideChoice>,
}
pub struct SessionRestore {pub editor:layer_core::Editor,pub state:SessionDocumentState,view:Option<RestoredView>,last_export:Option<ExportRepeat>,adoption:Option<StoreAdoption>}
#[cfg(not(target_arch="wasm32"))]
pub type StoreAdoptionNotify=Box<dyn FnOnce(SessionStamp)+Send>;
#[cfg(target_arch="wasm32")]
pub type StoreAdoptionNotify=Box<dyn FnOnce(SessionStamp)>;
struct StoreAdoption {
    artwork:PortableId,revision:u64,working:u64,checkpoint:u64,notify:StoreAdoptionNotify,
}
impl StoreAdoption {
    fn apply(self,stamp:&SessionStamp) {
        if (self.artwork,self.revision,self.working,self.checkpoint)==(stamp.artwork,stamp.revision,stamp.working_generation,stamp.checkpoint) {(self.notify)(stamp.clone());}
    }
}
impl SessionRestore {
    pub fn on_adopted(mut self,notify:StoreAdoptionNotify)->Self {
        let document=self.editor.document();
        self.adoption=Some(StoreAdoption {artwork:document.artwork.id,revision:document.revision,working:document.working.generation,checkpoint:self.editor.checkpoint(),notify});self
    }
    fn decode_metadata(metadata:SessionMetadata)->Result<(SessionDocumentState,Option<ExportRepeat>),String> {
        let SessionMetadata {value,profiles}=metadata;
        let state:SessionDocumentState=serde_json::from_value(value).map_err(|e|e.to_string())?;
        state.validate()?;
        let last_export=state.last_export.as_ref().map(|last|resolve_export(last,&profiles)).transpose()?;
        if last_export.is_none() && !profiles.is_empty() {return Err("Unused session export profile".into());}
        if let Some(last)=&last_export {last.recipe.validate().map_err(|_|"Invalid session export recipe")?;}
        Ok((state,last_export))
    }
    pub fn validate_core(open:&OpenSession)->Result<(),String> {
        let OpenSession {editor,metadata}=open;
        let (state,_)=Self::decode_metadata(metadata.clone())?;
        editor.validate_checkpoint(state.saved_checkpoint).map_err(error)
    }
    pub fn from_core(open:OpenSession)->Result<Self,String> {
        let OpenSession {editor,metadata}=open;
        let (state,last_export)=Self::decode_metadata(metadata)?;
        editor.validate_checkpoint(state.saved_checkpoint).map_err(error)?;
        let view=Some(RestoredView {camera:state.camera.clone(),guides_hidden:state.guides_hidden,guides_unsnapped:state.guides_unsnapped,active_guide:state.active_guide});
        Ok(Self {editor,state,view,last_export,adoption:None})
    }
    pub fn open(backing:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool)->Result<Self,String> {
        Self::from_core(layer_core::package::session::open(backing,limits,cancel)?)
    }
    pub fn document(&self)->&Document {self.editor.document()}
    pub fn apply_opened_file(&mut self,fingerprint:DestinationFingerprint,location:Option<DocumentLocation>,origin:crate::DocumentOrigin,unsaved_name:Option<String>)->Result<(),String> {
        let layer_core::WorkingState {generation,selection,selection_overlays,layer_selection:_,layer_anchor:_,solo_visibility,occurrence:_,target:_,inspect_mask:_,view_origin,vector_items:_}=&self.editor.document().working;
        let mut working=super::document_files::opened_working_state(self.editor.document());
        (working.generation,working.selection,working.solo_visibility,working.view_origin)=(*generation,selection.clone(),solo_visibility.clone(),*view_origin);
        if working.solo_visibility.is_some() {working.selection_overlays.visibility=selection_overlays.visibility.clone();}
        if working!=self.editor.document().working {self.editor.perform(layer_core::Edit::Working(working)).map_err(error)?;}
        self.view=None;self.last_export=None;self.state.last_export=None;
        (self.state.guides_hidden,self.state.guides_unsnapped,self.state.active_guide)=(false,false,None);
        self.state.destination=Some(fingerprint);self.state.doubt=None;self.state.saved_checkpoint=self.editor.checkpoint();self.state.saved_rasters=None;
        (self.state.unpublished,self.state.recovered,self.state.pending_import,self.state.pending_import_mark_seen)=(false,false,false,false);
        (self.state.location,self.state.gallery,self.state.unsaved_name,self.state.pending_import_source)=(location,Some(origin),unsaved_name,None);
        Ok(())
    }
    pub fn into_copy(mut self,localization:&crate::Localizer)->Self {
        let state=&mut self.state;
        let title=state.name().map(str::to_owned).unwrap_or_else(||localization.text(crate::MessageId::DOCUMENTS_UNTITLED).to_string());
        (state.location,state.gallery,state.unsaved_name)=(None,None,None);
        let named=|stem:&str| {let mut args=crate::FluentArgs::new();args.set("name",stem);localization.format(crate::MessageId::DOCUMENTS_COPY_NAME,&args)};
        let stem=crate::gallery::naming::truncate_utf8(crate::gallery::capy_file_stem(&title),MAX_UNSAVED_NAME_BYTES-named("").len());
        state.unsaved_name=Some(named(stem));
        (state.destination,state.doubt,state.last_export,state.saved_checkpoint,state.saved_rasters,state.pending_import_source)=(None,None,None,0,Some(0),None);
        (state.unpublished,state.recovered,state.pending_import,state.pending_import_mark_seen)=(true,false,false,false);
        self.last_export=None;self
    }
}

impl<R:CanvasRenderer> UiSession<R> {
    pub(super) fn camera_navigation_revision(&self)->u64 {
        self.state.camera.revision.checked_sub(self.automatic_camera_revision).expect("Automatic camera revision exceeds camera revision")
    }
    fn session_document_state(&self)->SessionDocumentState {
        let UiState {tile_actions:_,fill_gesture:_,tilt_calibration:_,pressure_calibration:_,camera,document_file,tool_slots:_,library_faces:_,set_list:_,histogram:_,waveform:_,tonal_histogram:_,localization:_,command_search:_,text_typing:_,soft_proof:_,preview_sdr:_,display_headroom:_,gallery_available:_,screen:_,gamut_warning:_,revision:_,fullscreen:_,reduced_motion:_,high_contrast:_,workspace:_,phone:_,workspace_ready:_,brush:_,colors:_,color_library:_,color_picker:_,tool_settings:_,key_settings:_,brush_changed:_,changed_choices:_,brush_settings:_,tool_extra:_,toolbar_context_generation:_,tool_actions:_,tool_set:_,tool_panels:_,canvas_bar:_,settings_bar:_,layers:_,layer_tools:_,new_drawing:_,adjustments:_,filter_picker:_,filter_categories:_,filter_catalog_revision:_,layer_properties:_,tabs:_,commands:_,settings:_,theme:_,palette:_,settings_open:_,preferences:_,customization:_,platform:_,requests:_,host_error:_,notice:_}=&*self.state;
        let guides_off=[(CommandId::ShowRulers,self.rulers.visible),(CommandId::SnapRulers,self.rulers.snapping)].map(|(command,on)|!self.settled_toggle(command,on));
        let active_guide = self.rulers.choice.saved(self.engine.document());
        self.files.session_state(document_file,SessionCamera::capture(camera),guides_off,active_guide)
    }
    pub fn session_stamp(&self)->SessionStamp {
        SessionStamp {artwork:self.engine.document().artwork.id,camera_navigation:self.camera_navigation_revision(),epoch:self.state.document_file.epoch,revision:self.engine.document().revision,
            working_generation:self.engine.document().working.generation,checkpoint:self.engine.checkpoint(),state:self.session_document_state(),wet:self.engine.is_wet()}
    }
    pub fn can_capture_session(&self) -> bool {
        !self.engine.has_active_stroke()
            && !self.engine.session_capture_pending()
            && self.wet_waits.closing.is_none()
            && self.require_session_capture().is_ok()
    }
    pub fn capture_session(&self)->Result<SessionCapture,String> {
        let Self {asset_writer:_,bubble_state:_,color_history:_,zen_peek:_,pressure_calibration:_,pressure_meter_changed:_,engine,state,files:_,screen_headroom:_,histogram_captions:_,histogram:_,effect_analyses:_,
            tonal_histogram:_,auto_levels:_,targeted_curve:_,localization_generation:_,renderer_generation:_,preferences_revision:_,
            panel_measurements:_,panel_copy:_,customization_copy:_,command_search:_,last_toolbar_context:_,frame_commands_pending:_,commands_published_idle:_,quiet_refresh_owed:_,published_idle:_,brush_stamps:_,canvas_bar:_,notices:_,
            pen:_,pen_input:_,finger:_,touch_box:_,element_pinch:_,input_pending:_,host_requests_changed:_,settings_changed:_,deferred_change:_,pen_contact:_,live_pen_device:_,discarded_contacts:_,contact_samples:_,live_stroke:_,replaying_deferred_stroke:_,deferred_pen_count:_,rendering_suspended:_,frame_clock:_,input_until_ns:_,storage_activity:_,drawing_switch_pending:_,launch_finished:_,launch_revealing:_,workspace_attention:_,host_attention:_,touch:_,navigation:_,navigator_drag:_,
            effect_gesture:_,filter_trial:_,filter_trial_serial:_,filter_trial_plan_generation:_,scene_preview_owner:_,text_motion:_,preview_target:_,paper_preview:_,papers:_,object_motion:_,property_editor:_,layer_context_receipt:_,layer_drop_receipt:_,sdr_gesture:_,last_proof_mode:_,proof_setup_pending:_,filter_previews:_,
            eyedropper:_,region_tools:_,selection_tools:_,tonal_tools:_,painted_selections:_,vector_lines:_,vector_moves:_,vector_paths:_,vector_points:_,vector_correct:_,typing:_,text_edits:_,vector_taps:_,align:_,mouse_double_click_ns:_,figure_options:_,brush_settings:_,brush_history:_,brush_pad:_,deferred_edits:_,active_dispatch_seq:_,wet_waits:_,switch_contacts:_,selection_masks:_,
            canvas_size:_,image_size:_,frequency_separation:_,vector_simplify:_,text_shape:_,content_bounds:_,conversion:_,rulers:_,retouch:_,operation:_,objects:_,
            system_theme:_,system_accent:_,platform_prediction_available:_,gallery_shown:_,logical_viewport:_,initial_fit:_,restored_view:_,preparation_context:_,toolbar_brushes:_,
            automatic_camera_revision:_,workspace_view_revision:_,divider_drag:_,edge_contacts:_,canvas_object_hits:_,floating_resize:_,floating_auto_fit:_,workspace_drag:_,workspace_tab_drag:_,
            workspace_drag_tabs:_,workspace_model_revision:_,workspace_content_revision:_,workspace_history:_,
            workspace_transition:_,workspace_access:_,workspace_preview:_,managed_workspace:_,interaction:_,
            cursor:_,next_request:_,layer_interaction:_,layer_preview_revisions:_,effect_catalog:_,
            tilt_calibration:_,tilt_meter_changed:_,tools:_,tool_origin:_,pending_tool_drawer:_,quick_menu:_,surfaces:_,active_press_surface:_,new_drawing:_,color_editor:_,palette_prompt:_,paper_picker:_,new_drawing_order:_,canvas_transition:_,profiles:_,brush_op_queue:_,controls:_,last_phone_sheet_sig:_,last_phone_menu_sig:_,pending_brush_export:_,set_list:_,library_reveal:_,edit_last_stroke:_,tip_link:_,drawer_pickers:_,straight_line:_,phone_selection_bar:_,text_paths:_,balloons:_}=self;
        self.require_session_capture()?;
        match self.wet_waits.closing.map(|capture|engine.wet_capture(capture)) {
            Some(None)=>return Err(super::document_files::FileFailure::CanvasOperation.message(self.localization())),
            Some(Some(Err(cause)))=>return Err(self.wet_capture_failure(cause)),
            _=>{},
        }
        let profiles=self.files.last_export.as_ref().and_then(|last|match &last.recipe.profile.profile {layer_core::color::ColorProfile::Icc(bytes)=>Some(layer_core::color::ColorProfile::Icc(bytes.clone())),_=>None}).into_iter().collect();
        let clean = self.copy_document()?;
        let editor = engine.capture_session_from(state.document_file.epoch, &clean).map_err(error)?;
        Ok(SessionCapture {editor,state:self.session_document_state(),profiles,editor_stamp:self.editor_stamp()})
    }
    pub fn restore_session(&mut self,restore:SessionRestore,recovered:bool,gallery_enabled:bool)->Result<UiChange,String> {
        self.require_document_snapshot_idle()?;
        restore.state.validate()?;
        restore.editor.validate_checkpoint(restore.state.saved_checkpoint).map_err(error)?;
        let view=restore.view.map(|view|Ok::<_,String>((view.camera.restore(&self.state.camera)?,view))).transpose()?;
        self.engine.restore_editor(restore.editor).map_err(error)?;
        if let Some((camera,view))=view {
            self.state.camera=camera;
            self.rulers.visible = !view.guides_hidden;
            self.rulers.snapping = !view.guides_unsnapped;
            self.rulers.choice = super::rulers::GuideChoice::from_saved(view.active_guide);
            self.initial_fit=false;
            self.restored_view=Some((view.camera,self.camera_navigation_revision()));
        }
        let was_recovered = restore.state.recovered;
        let export_uri = restore.state.last_export.as_ref().map(|last|last.location.uri.clone());
        let unsaved_name = restore.state.unsaved_name.clone();
        let work = self.saving_work();
        self.files.saving = super::saving::Saving::begin(&work, super::saving::BeginSource::Restored(Box::new(restore.state)), gallery_enabled);
        self.files.startup=false;
        self.state.document_file.export_uri=export_uri;
        self.files.last_export=restore.last_export;
        self.files.saved_composite=None;
        self.files.psd_source_name=None;
        self.files.import_report.reset();
        self.clear_all_scene_previews();
        self.state.document_file.unsaved_name=unsaved_name;
        self.files.recovered=false;
        self.refresh_file_state();
        self.files.recovered=(was_recovered || recovered) && self.state.document_file.modified;
        self.state.document_file.recovered=self.files.recovered;
        self.sync_camera();self.refresh_document();self.refresh_commands();
        let change=self.changed(regions::DOCUMENT|regions::COMMANDS|regions::HOST|regions::CAMERA,true);
        if let Some(adoption)=restore.adoption {adoption.apply(&self.session_stamp());}
        Ok(change)
    }
    pub fn can_replace_startup_session(&self,stamp:&SessionStamp)->bool {
        let mut current=self.session_stamp();
        current.state.camera=stamp.state.camera.clone();
        (current.state.guides_hidden,current.state.guides_unsnapped,current.state.active_guide)=(stamp.state.guides_hidden,stamp.state.guides_unsnapped,stamp.state.active_guide);
        self.document_switch_interaction_idle(false, &[]) && self.deferred_edits.is_empty() && current==*stamp
            && self.state.document_file.status == crate::SaveStatus::CleanNew
            && !self.engine.can_undo() && !self.engine.can_redo()
    }
    pub fn request_session_close(&mut self)->Result<UiChange,String> {
        let _ = self.discard_trial_internal();
        self.retire_controls_teardown();
        self.require_document_snapshot_idle()?;
        if self.files.busy() {return Err("Wait for the current file operation".into());}
        self.finish_closing_capture();
        if !self.rendering_suspended {self.wet_waits.closing=self.engine.request_ending_capture(None,&[]).map_err(error)?;}
        self.set_closing(super::document_files::Closing::Ready(self.editor_stamp()));
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT|regions::COMMANDS|regions::HOST,false))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDrawing {pub id:u64,pub key:String}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRestoreAttempt {pub id:u64,pub generation:u64}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionManifest {
    pub generation:u64,
    pub drawings:Vec<SessionDrawing>,
    pub active:u64,
    pub clean_exit:bool,
    pub restoring:Vec<SessionRestoreAttempt>,
    pub blocked:Vec<u64>,
}
impl SessionManifest {
    pub async fn read_index(store:&layer_core::package::session_store::MetadataStore)->Result<Option<Self>,String> {
        store.read().await?.map(|bytes|Self::parse(&bytes)).transpose()
    }
    pub async fn publish_index(&self,store:&layer_core::package::session_store::MetadataStore)->Result<(),String> {
        self.validate()?;
        if let Some(previous)=Self::read_index(store).await? && previous!=*self && self.generation<=previous.generation {
            return Err("A newer session checkpoint is already stored".into());
        }
        store.publish(&serde_json::to_vec(self).map_err(|error|error.to_string())?).await
    }
    pub fn validate(&self)->Result<(),String> {
        let mut ids=BTreeSet::new();let mut keys=BTreeSet::new();
        if self.generation>MAX_SESSION_DRAWING_ID || self.drawings.len()>MAX_SESSION_DRAWINGS || self.drawings.iter().any(|drawing|drawing.id==0 || drawing.id>MAX_SESSION_DRAWING_ID
            || drawing.key.is_empty() || drawing.key.len()>128 || !drawing.key.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_')
            || !ids.insert(drawing.id) || !keys.insert(&drawing.key))
            || (self.drawings.is_empty() && self.active!=0) || (!self.drawings.is_empty() && !ids.contains(&self.active))
            || self.restoring.iter().any(|attempt|!ids.contains(&attempt.id) || self.blocked.contains(&attempt.id) || attempt.generation==0 || attempt.generation>self.generation)
            || self.restoring.iter().map(|attempt|attempt.id).collect::<BTreeSet<_>>().len()!=self.restoring.len()
            || self.blocked.iter().any(|id|!ids.contains(id))
            || self.blocked.iter().collect::<BTreeSet<_>>().len()!=self.blocked.len() {
            return Err("Invalid saved session".into());
        }
        Ok(())
    }
    pub fn parse(bytes:&[u8])->Result<Self,String> {
        if bytes.len()>MAX_MANIFEST_BYTES {return Err("Saved session is too large".into());}
        let manifest:Self=serde_json::from_slice(bytes).map_err(|e|e.to_string())?;manifest.validate()?;Ok(manifest)
    }
    fn next(&self)->Result<Self,String> {
        let mut next=self.clone();next.generation=next.generation.checked_add(1).filter(|generation|*generation<=MAX_SESSION_DRAWING_ID).ok_or("Session generation exhausted")?;Ok(next)
    }
    pub fn reconcile(&self,drawings:Vec<SessionDrawing>,active:u64,clean_exit:bool)->Result<Self,String> {
        if self.drawings==drawings && self.active==active && self.clean_exit==clean_exit {self.validate()?;return Ok(self.clone());}
        if self.drawings.iter().any(|previous|!drawings.iter().any(|next|next==previous)) {
            return Err("Close drawings explicitly before removing them from the saved session".into());
        }
        let mut next=self.next()?;
        next.drawings=drawings;next.active=active;next.clean_exit=clean_exit;
        next.blocked.retain(|id|next.drawings.iter().any(|drawing|drawing.id==*id));
        next.validate()?;Ok(next)
    }
    pub fn stage(&self,drawings:Vec<SessionDrawing>,active:u64)->Result<Self,String> {
        self.validate()?;
        let mut members=self.drawings.clone();
        let mut seen=BTreeSet::new();
        for drawing in drawings {
            if !seen.insert(drawing.id) {return Err("Duplicate staged drawing identity".into());}
            match members.iter().find(|member|member.id==drawing.id) {
                Some(member) if member!=&drawing=>return Err("Saved drawing identity cannot be rebound".into()),
                Some(_)=>{},
                None=>members.push(drawing),
            }
        }
        let active=if active!=0 {active} else if self.active!=0 {self.active} else {members.first().map_or(0,|d|d.id)};
        self.reconcile(members,active,false)
    }
    pub fn checkpoint(&self,mut drawings:Vec<SessionDrawing>,active:u64,clean_exit:bool)->Result<Self,String> {
        for drawing in &self.drawings {
            if !drawings.iter().any(|live|live.id==drawing.id) {drawings.push(drawing.clone());}
        }
        let active=if active==0 {drawings.first().map_or(0,|drawing|drawing.id)} else {active};
        self.reconcile(drawings,active,clean_exit)
    }
    pub fn bind_live(&self,live:&[SessionDrawing],taken:&BTreeSet<u64>)->Result<Self,String> {
        self.validate()?;
        let mut used:BTreeSet<_>=self.drawings.iter().map(|drawing|drawing.id).chain(live.iter().map(|drawing|drawing.id)).chain(taken.iter().copied()).collect();
        let mut next=1;
        let mut mapping=Vec::new();
        for drawing in &self.drawings {
            let target=match live.iter().find(|open|open.key==drawing.key) {
                Some(open)=>open.id,
                None if live.iter().any(|open|open.id==drawing.id)=>{
                    while used.contains(&next) {next=next.checked_add(1).filter(|id|*id<=MAX_SESSION_DRAWING_ID).ok_or("Drawing identities are exhausted")?;}
                    used.insert(next);next
                },
                None=>continue,
            };
            if target!=drawing.id {mapping.push((drawing.id,target));}
        }
        self.remap(&mapping)
    }
    pub fn remove(&self,id:u64)->Result<Self,String> {
        if id==0 || id>MAX_SESSION_DRAWING_ID {return Err("Invalid drawing identity".into());}
        self.validate()?;
        if !self.drawings.iter().any(|drawing|drawing.id==id) {return Ok(self.clone());}
        let mut next=self.next()?;
        if next.active==id {next.active=crate::document_tabs::drawing_after_close(next.drawings.iter().map(|drawing|drawing.id),id).unwrap_or(0);}
        next.drawings.retain(|drawing|drawing.id!=id);next.blocked.retain(|blocked|*blocked!=id);
        next.restoring.retain(|pending|pending.id!=id);
        next.validate()?;Ok(next)
    }
    pub fn remap(&self,mapping:&[(u64,u64)])->Result<Self,String> {
        self.validate()?;
        let mut sources=BTreeSet::new();let mut targets=BTreeSet::new();
        if mapping.iter().any(|(from,to)|!sources.insert(*from) || !targets.insert(*to) || *to==0 || *to>MAX_SESSION_DRAWING_ID || !self.drawings.iter().any(|drawing|drawing.id==*from)) {
            return Err("Invalid restored drawing identity mapping".into());
        }
        if mapping.iter().all(|(from,to)|from==to) {return Ok(self.clone());}
        let identity=|id:u64|mapping.iter().find_map(|(from,to)|(*from==id).then_some(*to)).unwrap_or(id);
        let mut next=self.next()?;
        for drawing in &mut next.drawings {drawing.id=identity(drawing.id);}
        next.active=identity(next.active);
        for attempt in &mut next.restoring {attempt.id=identity(attempt.id);}
        for id in &mut next.blocked {*id=identity(*id);}
        next.validate()?;Ok(next)
    }
    pub fn recover_interrupted(&self)->Result<Self,String> {
        let mut next=self.next()?;
        for attempt in std::mem::take(&mut next.restoring) {if !next.blocked.contains(&attempt.id) {next.blocked.push(attempt.id);}}
        next.validate()?;Ok(next)
    }
    pub fn begin_restore(&self,id:u64)->Result<Self,String> {
        if self.restoring.iter().any(|attempt|attempt.id==id) || self.blocked.contains(&id) || !self.drawings.iter().any(|drawing|drawing.id==id) {return Err("Drawing cannot be restored automatically".into());}
        let mut next=self.next()?;next.restoring.push(SessionRestoreAttempt{id,generation:next.generation});next.validate()?;Ok(next)
    }
    pub fn finish_restore(&self,attempt:SessionRestoreAttempt)->Result<Self,String> {
        if !self.restoring.contains(&attempt) {return Err("Stale session restore completion".into());}
        let mut next=self.next()?;next.restoring.retain(|pending|*pending!=attempt);
        next.validate()?;Ok(next)
    }
    fn unblock(&self,id:u64)->Result<Self,String> {
        if !self.blocked.contains(&id) {return Ok(self.clone());}
        let mut next=self.next()?;next.blocked.retain(|blocked|*blocked!=id);next.validate()?;Ok(next)
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn read(path:&std::path::Path)->Result<Option<Self>,SessionReadError> {
        use std::io::Read;
        let file=match std::fs::File::open(path) {Ok(file)=>file,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(SessionReadError::Io(e))};
        let mut bytes=Vec::new();file.take(MAX_MANIFEST_BYTES as u64+1).read_to_end(&mut bytes).map_err(SessionReadError::Io)?;
        Self::parse(&bytes).map(Some).map_err(SessionReadError::Invalid)
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn read_claimed(path:&std::path::Path)->Result<ClaimedManifest,String> {
        match Self::read(path) {
            Ok(manifest)=>Ok(manifest.map_or(ClaimedManifest::Missing,ClaimedManifest::Ready)),
            Err(SessionReadError::Invalid(error))=>Ok(ClaimedManifest::SetAside {error,preserved:layer_core::package::session_store::preserve(path)?}),
            Err(error)=>Err(error.to_string()),
        }
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn publish(&self,path:&std::path::Path)->Result<(),String> {
        self.publish_checked(path).map_err(|failure|failure.error)
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn publish_checked(&self,path:&std::path::Path)->Result<(),layer_core::package::session_store::AtomicReplaceError> {
        use layer_core::package::session_store::{AtomicReplaceError,atomic_replace_checked,sync_directory};
        let unpublished=|error:String|AtomicReplaceError{published:false,error};
        self.validate().map_err(unpublished)?;
        if let ClaimedManifest::Ready(previous)=Self::read_claimed(path).map_err(unpublished)? {
            if previous==*self {
                let parent=path.parent().ok_or_else(||unpublished("Session has no parent directory".into()))?;
                return sync_directory(parent).map_err(|error|AtomicReplaceError{published:true,error});
            }
            if self.generation<=previous.generation {return Err(unpublished("Stale session publication".into()));}
        }
        let bytes=serde_json::to_vec(self).map_err(|e|unpublished(e.to_string()))?;
        if bytes.len()>MAX_MANIFEST_BYTES {return Err(unpublished("Saved session is too large".into()));}
        atomic_replace_checked(path,&bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreChoice {Retry,Copy,Discard,Later}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreCause {Failed(Refusal),Interrupted {previous:Option<String>}}
impl RestoreCause {
    pub fn copy(&self)->Option<&CopyOffer> {match self {Self::Failed(refusal)=>refusal.copy.as_ref(),Self::Interrupted {..}=>None}}
    pub fn explanation(&self,l:&crate::Localizer)->String {
        use crate::MessageId as M;
        let Some(offer)=self.copy() else {
            let explanation=l.text(M::NATIVE_DIALOG_EXPLANATION);
            let cause=match self {Self::Failed(refusal)=>Some(&refusal.cause),Self::Interrupted {previous}=>previous.as_ref()};
            return cause.map_or_else(||explanation.to_string(),|cause|format!("{explanation}\n\n{cause}"));
        };
        let steps=[(M::NATIVE_DIALOG_COPY_UNDO_STEPS,offer.undo),(M::NATIVE_DIALOG_COPY_REDO_STEPS,offer.redo)].into_iter()
            .filter(|(_,steps)|steps.kept<steps.total).map(|(id,steps)| {
                let mut args=crate::FluentArgs::new();args.set("kept",steps.kept);args.set("total",steps.total);l.format(id,&args)
            }).collect::<Vec<_>>().join("\n");
        let reason=if offer.older {M::NATIVE_DIALOG_COPY_OLDER}
            else if offer.blank>0 {M::NATIVE_DIALOG_COPY_INCOMPLETE}
            else if offer.damaged {M::NATIVE_DIALOG_COPY_DAMAGED_STEPS}
            else if !steps.is_empty() {M::NATIVE_DIALOG_COPY_FEWER_STEPS}
            else {M::NATIVE_DIALOG_COPY_LOCKED};
        let locked=(offer.locked && reason!=M::NATIVE_DIALOG_COPY_LOCKED).then(||l.text(M::NATIVE_DIALOG_COPY_HAS_LOCKED).to_string());
        [Some(l.text(reason).to_string()),(!steps.is_empty()).then_some(steps),locked,Some(l.text(M::NATIVE_DIALOG_COPY_ORIGINAL_KEPT).to_string())].into_iter().flatten().collect::<Vec<_>>().join("\n\n")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryStep {Attempt(SessionDrawing),Choose(Vec<(SessionDrawing,RestoreCause)>),Done}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreTicket {owner:u64,key:String,generation:u64}
impl RestoreTicket {
    pub fn key(&self)->&str {&self.key}
    pub fn generation(&self)->u64 {self.generation}
}

static CLAIMS:AtomicU64=AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub struct SessionRecovery {
    claim:u64,
    manifest:SessionManifest,
    plan:Vec<String>,
    placeholder:Option<u64>,
    previous:BTreeMap<String,String>,
    attempted:BTreeSet<String>,
    failed:BTreeMap<String,Refusal>,
    later:BTreeSet<String>,
    taken:BTreeSet<u64>,
}
impl SessionRecovery {
    pub fn claim(saved:SessionManifest,previous:BTreeMap<String,String>,placeholder:Option<u64>)->Result<Self,String> {
        let manifest=saved.recover_interrupted()?;
        let mut plan:Vec<_>=manifest.drawings.iter().filter(|drawing|drawing.id==manifest.active).map(|drawing|drawing.key.clone()).collect();
        plan.extend(manifest.drawings.iter().filter(|drawing|drawing.id!=manifest.active).map(|drawing|drawing.key.clone()));
        Ok(Self {claim:CLAIMS.fetch_add(1,Ordering::Relaxed),manifest,plan,placeholder,previous,taken:placeholder.into_iter().collect(),..Default::default()})
    }
    pub fn manifest(&self)->&SessionManifest {&self.manifest}
    pub fn advance_generation(&mut self,attempted:u64)->Result<(),String> {
        let next=attempted.max(self.manifest.generation).checked_add(1).filter(|generation|*generation<=MAX_SESSION_DRAWING_ID).ok_or("Session generation exhausted")?;
        self.manifest.generation=next;Ok(())
    }
    pub fn replaceable(&self,id:u64)->bool {self.placeholder==Some(id)}
    fn member(&self,key:&str)->Result<&SessionDrawing,String> {
        self.manifest.drawings.iter().find(|drawing|drawing.key==key).ok_or_else(||"The drawing is not part of this editing session".into())
    }
    fn open(&self,ticket:&RestoreTicket)->Result<SessionRestoreAttempt,String> {
        if ticket.owner!=self.claim {return Err("This restore belongs to another window".into());}
        self.manifest.restoring.iter().copied().find(|attempt|attempt.generation==ticket.generation
            && self.manifest.drawings.iter().any(|drawing|drawing.id==attempt.id && drawing.key==ticket.key)).ok_or_else(||"This restore already ended".into())
    }
    pub fn next(&self,live:&[&str])->RecoveryStep {
        let waiting=|drawing:&&SessionDrawing|!live.contains(&drawing.key.as_str()) && !self.later.contains(&drawing.key)
            && !self.manifest.restoring.iter().any(|attempt|attempt.id==drawing.id);
        let blocked=|drawing:&SessionDrawing|self.manifest.blocked.contains(&drawing.id);
        if let Some(drawing)=self.plan.iter().filter_map(|key|self.member(key).ok()).filter(waiting)
            .find(|drawing|!blocked(drawing) && !self.attempted.contains(&drawing.key)) {
            return RecoveryStep::Attempt(drawing.clone());
        }
        let choices:Vec<_>=self.manifest.drawings.iter().filter(waiting).filter_map(|drawing|{
            let cause=match self.failed.get(&drawing.key) {
                Some(cause)=>RestoreCause::Failed(cause.clone()),
                None if blocked(drawing)=>RestoreCause::Interrupted{previous:self.previous.get(&drawing.key).cloned()},
                None=>return None,
            };
            Some((drawing.clone(),cause))
        }).collect();
        if choices.is_empty() {RecoveryStep::Done} else {RecoveryStep::Choose(choices)}
    }
    pub fn begin(&mut self,key:&str)->Result<(RestoreTicket,SessionManifest),String> {
        let id=self.member(key)?.id;
        self.manifest=self.manifest.begin_restore(id)?;self.failed.remove(key);self.attempted.insert(key.to_owned());
        Ok((RestoreTicket{owner:self.claim,key:key.to_owned(),generation:self.manifest.generation},self.manifest.clone()))
    }
    pub fn begin_reopen(&mut self,key:&str)->Result<(RestoreTicket,SessionManifest),String> {
        layer_core::package::session_store::check_store_key(key)?;
        if self.member(key).is_ok() {return Err("The drawing is already part of this editing session".into());}
        if self.manifest.drawings.len()>=MAX_SESSION_DRAWINGS {return Err("Too many session drawings".into());}
        let used:BTreeSet<_>=self.manifest.drawings.iter().map(|d|d.id).chain(self.taken.iter().copied()).collect();
        let id=(1..=MAX_SESSION_DRAWING_ID).find(|id|!used.contains(id)).ok_or("Drawing identities are exhausted")?;
        let mut next=self.manifest.next()?;next.drawings.push(SessionDrawing {id,key:key.to_owned()});
        if next.active==0 {next.active=id;} next.clean_exit=false;
        next.restoring.push(SessionRestoreAttempt {id,generation:next.generation});next.validate()?;
        self.manifest=next;self.failed.remove(key);self.attempted.insert(key.to_owned());
        Ok((RestoreTicket {owner:self.claim,key:key.to_owned(),generation:self.manifest.generation},self.manifest.clone()))
    }
    pub fn refusal(&self,key:&str)->Option<&Refusal> {self.failed.get(key)}
    pub fn fail(&mut self,key:&str,cause:Refusal)->Result<(),String> {
        self.member(key)?;self.attempted.insert(key.to_owned());self.failed.insert(key.to_owned(),cause);Ok(())
    }
    pub fn arm(&mut self,ticket:&RestoreTicket)->Result<SessionDrawing,String> {
        self.open(ticket)?;self.member(&ticket.key).cloned()
    }
    pub fn end(&mut self,ticket:&RestoreTicket,result:Result<u64,Refusal>)->Result<SessionManifest,String> {
        let attempt=self.open(ticket)?;
        let mut manifest=self.manifest.finish_restore(attempt)?;
        match result {
            Ok(live)=>{self.taken.insert(live);manifest=manifest.bind_live(&[SessionDrawing {id:live,key:ticket.key.clone()}],&self.taken)?;},
            Err(cause)=>{self.failed.insert(ticket.key.clone(),cause);},
        }
        self.manifest=manifest;Ok(self.manifest.clone())
    }
    pub fn end_unsaved(&mut self,ticket:&RestoreTicket)->Result<SessionManifest,String> {
        let attempt=self.open(ticket)?;
        let manifest=self.manifest.finish_restore(attempt)?.remove(attempt.id)?;
        self.attempted.remove(&ticket.key);self.manifest=manifest;Ok(self.manifest.clone())
    }
    pub fn choose(&mut self,key:&str,choice:RestoreChoice)->Result<Option<SessionManifest>,String> {
        let id=self.member(key)?.id;
        match choice {
            RestoreChoice::Retry=>{
                self.manifest=self.manifest.unblock(id)?;
                for set in [&mut self.attempted,&mut self.later] {set.remove(key);}
                self.failed.remove(key);Ok(None)
            },
            RestoreChoice::Later|RestoreChoice::Copy=>{self.later.insert(key.to_owned());Ok(None)},
            RestoreChoice::Discard=>self.close(key).map(Some),
        }
    }
    fn admit(&mut self,live:&[SessionDrawing],active:u64)->Result<u64,String> {
        self.taken.extend(live.iter().map(|drawing|drawing.id));
        self.manifest=self.manifest.bind_live(live,&self.taken)?;
        if live.iter().any(|drawing|Some(drawing.id)==self.placeholder) {self.placeholder=None;}
        Ok(if live.iter().any(|drawing|drawing.id==active) {active} else {0})
    }
    pub fn stage(&mut self,live:Vec<SessionDrawing>,active:u64)->Result<SessionManifest,String> {
        let active=self.admit(&live,active)?;
        self.manifest=self.manifest.stage(live,active)?;Ok(self.manifest.clone())
    }
    pub fn active_key(&self)->Option<&str> {
        self.manifest.drawings.iter().find(|drawing|drawing.id==self.manifest.active).map(|drawing|drawing.key.as_str())
    }
    pub fn checkpoint(&mut self,live:Vec<SessionDrawing>,active:u64,clean_exit:bool)->Result<SessionManifest,String> {
        let active=self.admit(&live,active)?;
        let staged=self.manifest.stage(live.clone(),active)?;
        let active=if active==0 {staged.active} else {active};
        self.manifest=staged.checkpoint(live,active,clean_exit)?;
        Ok(self.manifest.clone())
    }
    pub fn close(&mut self,key:&str)->Result<SessionManifest,String> {
        let Ok(id)=self.member(key).map(|drawing|drawing.id) else {return Ok(self.manifest.clone());};
        if self.manifest.restoring.iter().any(|attempt|attempt.id==id) {return Err("Finish restoring this drawing before closing it".into());}
        self.manifest=self.manifest.remove(id)?;self.failed.remove(key);self.later.remove(key);
        Ok(self.manifest.clone())
    }
}

#[cfg(not(target_arch="wasm32"))]
#[derive(Debug)]
pub enum SessionReadError { Io(std::io::Error), Invalid(String) }
#[cfg(not(target_arch="wasm32"))]
pub enum ClaimedManifest { Missing, Ready(SessionManifest), SetAside { error: String, preserved: std::path::PathBuf } }
#[cfg(not(target_arch="wasm32"))]
impl std::fmt::Display for SessionReadError {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        match self {Self::Io(error)=>error.fmt(f),Self::Invalid(error)=>error.fmt(f)}
    }
}
#[cfg(not(target_arch="wasm32"))]
impl From<SessionReadError> for String {fn from(error:SessionReadError)->Self {error.to_string()}}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::session::test_support::{session,layer,invoke,Recorder};
    use layer_core::package::{session_store::{MetadataStore,Steps},store_io::NativeTransport};
    use std::sync::Arc;
    mod compat {include!("saved_compat.rs");}
    fn manifest()->SessionManifest {
        SessionManifest::default().reconcile(vec![SessionDrawing{id:7,key:"drawing-a".into()},SessionDrawing{id:2,key:"drawing-b".into()}],2,false).unwrap()
    }
    #[test]
    fn an_unchanged_window_list_is_confirmed_by_a_store_that_did_not_write_it() {
        let root=std::env::temp_dir().join(format!("capy-window-{}",PortableId::random()));let window=||MetadataStore::new(Arc::new(NativeTransport::new(root.clone())),1024*1024);
        pollster::block_on(async {
            let list=manifest();list.publish_index(&window()).await.unwrap();
            for lost in ["head.0","head.1","head.0"] {
                let _=std::fs::remove_file(root.join(lost));list.publish_index(&window()).await.unwrap();
                assert!(root.join("head.0").exists() && root.join("head.1").exists(),"{lost} is written again");
            }
            assert_eq!(SessionManifest::read_index(&window()).await.unwrap(),Some(list.clone()));
            let changed=SessionManifest {clean_exit:!list.clean_exit,..list};assert!(changed.publish_index(&window()).await.is_err(),"another list of the same generation is refused");
        });
        std::fs::remove_dir_all(root).unwrap();
    }
    fn attempt(manifest:&SessionManifest,id:u64)->SessionRestoreAttempt {*manifest.restoring.iter().find(|attempt|attempt.id==id).unwrap()}
    pub(crate) struct StoredSession(std::path::PathBuf);
    impl Drop for StoredSession {
        fn drop(&mut self) {let _=std::fs::remove_dir_all(&self.0);}
    }
    impl StoredSession {
        fn capture(capture:&SessionCapture,cancel:&AtomicBool)->Result<Self,String> {
            let saved=Self(std::env::temp_dir().join(format!("capy-ui-session-{}",PortableId::random())));
            let mut store=pollster::block_on(layer_core::package::session_store::SessionStore::open(&saved.0))?;
            pollster::block_on(capture.checkpoint(&mut store,cancel))?;Ok(saved)
        }
        pub(crate) fn load(&self)->SessionRestore {
            let mut store=pollster::block_on(layer_core::package::session_store::SessionStore::open(&self.0)).unwrap();
            SessionRestore::from_core(pollster::block_on(store.load(ProjectLimits::default(),&AtomicBool::new(false))).unwrap().unwrap()).unwrap()
        }
    }
    pub(crate) fn checkpoint<R:CanvasRenderer>(session:&UiSession<R>)->StoredSession {
        StoredSession::capture(&session.capture_session().unwrap(),&AtomicBool::new(false)).unwrap()
    }
    pub(crate) fn restore(saved:&StoredSession,interrupted:bool)->UiSession<Recorder> {
        let restored=saved.load();
        let mut session=UiSession::from_project(Recorder::default(),restored.document().clone(),crate::BeginSource::Clean,[500,400],Platform::Gtk).unwrap();
        session.frame(0,0).unwrap();session.restore_session(restored,interrupted,false).unwrap();session
    }
    fn save(session:&mut UiSession<Recorder>,success:bool) {
        invoke(session,CommandId::SaveDocument);
        let request=session.state().requests.iter().find(|request|matches!(request.kind,HostRequestKind::Document{request:DocumentRequest::Save{..}})).unwrap().id;
        let location = DocumentLocation{uri:"private:painting.capy".into(),name:"Painting.capy".into()};
        session.capture_project_save(request).unwrap();
        if success {
            let fp = DestinationFingerprint::read(&b"saved master"[..]).unwrap();
            session.complete_save(request,Some(crate::Place::Outside(location)),crate::FileOutcome::Verified(fp),None).unwrap();
        } else {
            session.complete_save(request,None,crate::FileOutcome::Untouched,None).unwrap();
        }
    }
    #[test]
    fn restored_saved_drawing_requires_verified_baseline_before_clean_close() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(1,1).unwrap();save(&mut source,true);
        let saved=source.saved_checkpoint();let expected=source.destination_fingerprint().cloned().unwrap();let stored=checkpoint(&source);
        let mut intact=restore(&stored,false);assert!(!intact.state.document_file.modified);
        let changed=DestinationFingerprint::read(&b"other master"[..]).unwrap();assert_eq!(changed.bytes,expected.bytes);
        for obs in [crate::FileObservation::Missing,crate::FileObservation::Present(changed)] {
            assert!(!matches!(crate::before_write(&intact.known_destination_fingerprints(), &obs), crate::SaveTargetDecision::Replace(_)));
        }
        intact.request_document_close().unwrap(); intact.poll_document_close();assert!(intact.state.document_file.close_ready);assert!(intact.state.requests.is_empty());
        let mut legacy_capture = source.capture_session().unwrap();
        legacy_capture.state.destination = None;
        let legacy_stored = StoredSession::capture(&legacy_capture, &AtomicBool::new(false)).unwrap();
        let mut legacy = restore(&legacy_stored, false);
        assert!(legacy.state.document_file.modified);
        assert_eq!(legacy.saved_checkpoint(), saved);
        assert!(legacy.known_destination_fingerprints().is_empty());
        legacy.request_document_close().unwrap(); legacy.poll_document_close();let request=legacy.state.requests.last().unwrap().id;
        legacy.respond_document_close(request,CloseDecision::Cancel).unwrap();assert!(!legacy.state.document_file.close_ready);
        layer(&mut legacy,LayerAction::New{group:false,clipped:false});legacy.frame(2,2).unwrap();
        invoke(&mut legacy,CommandId::Undo);legacy.frame(3,3).unwrap();assert_eq!(legacy.engine.checkpoint(),saved);assert!(legacy.state.document_file.modified);
        save(&mut legacy,false);assert!(legacy.state.document_file.modified);
        save(&mut legacy,true);assert!(!legacy.state.document_file.modified);
        let mut blank=session(Platform::Gtk);blank.frame(0,0).unwrap();assert!(!restore(&checkpoint(&blank),false).state.document_file.modified);
    }
    #[test]
    fn a_copy_leaves_the_saved_drawing_alone_and_counts_as_unsaved_until_its_own_first_save() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();save(&mut source,true);
        let saved=source.saved_checkpoint();
        layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(1,1).unwrap();
        let loc = source.state.document_file.location.clone().unwrap();
        source.answer_file(Some(crate::Place::Outside(loc)),crate::FileOutcome::Gone).unwrap();
        let localization=source.localization().clone();
        let restore=checkpoint(&source).load().into_copy(&localization);
        let mut copy=UiSession::from_project(Recorder::default(),restore.document().clone(),crate::BeginSource::Clean,[500,400],Platform::Gtk).unwrap();
        copy.frame(0,0).unwrap();copy.restore_session(restore,false,false).unwrap();
        assert_eq!((&copy.state.document_file.location,copy.destination_fingerprint(),copy.destination_doubt(),&copy.files.last_export),(&None,None,None,&None));
        assert_eq!(copy.state.document_file.title(),"Painting copy");
        invoke(&mut copy,CommandId::Undo);copy.frame(2,2).unwrap();
        assert_eq!(copy.engine.checkpoint(),saved,"the picture the original was saved with");
        assert!(copy.state.document_file.modified,"the copy itself was never saved");
        copy.request_document_close().unwrap(); copy.poll_document_close();assert!(!copy.state.document_file.close_ready);
        let request=copy.state.requests.last().unwrap().id;copy.respond_document_close(request,CloseDecision::Cancel).unwrap();
        let again=checkpoint(&copy).load();assert!(again.state.unpublished && again.state.location.is_none(),"a restart keeps it unsaved");
        save(&mut copy,true);assert!(!copy.state.document_file.modified);
    }
    #[test]
    fn a_copy_of_a_drawing_with_the_longest_name_keeps_its_ending_and_restores() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();let stored=checkpoint(&source);
        for language in crate::UiLanguage::ALL {
            let l=crate::Localizer::shared(language);let mut args=crate::FluentArgs::new();args.set("name","|");
            let around=l.format(crate::MessageId::DOCUMENTS_COPY_NAME,&args);let (before,after)=around.split_once('|').unwrap();
            for name in ["a".repeat(1024),format!("a{}","絵".repeat(341))] {
                let mut restore=stored.load();restore.state.unsaved_name=Some(name.clone());restore.state.validate().unwrap();
                let copy=restore.into_copy(&l);copy.state.validate().unwrap_or_else(|error|panic!("{language:?}: {error}"));
                let copied=copy.state.unsaved_name.unwrap();
                let stem=copied.strip_prefix(before).and_then(|name|name.strip_suffix(after)).unwrap_or_else(||panic!("{language:?}: {copied}"));
                assert!(name.starts_with(stem) && copied.len()>1020,"{language:?}: {copied}");
            }
        }
    }
    fn restored_baseline(value:Option<serde_json::Value>)->UiSession<Recorder> {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(1,1).unwrap();save(&mut source,true);
        let mut restore=checkpoint(&source).load();let mut state=serde_json::to_value(&restore.state).unwrap();
        match value {Some(value)=>state["saved_rasters"]=value,None=>{state.as_object_mut().unwrap().remove("saved_rasters");}}
        restore.state=serde_json::from_value(state).expect("an unreadable optional baseline defaults locally");
        let mut session=UiSession::from_project(Recorder::default(),restore.document().clone(),crate::BeginSource::Clean,[500,400],Platform::Gtk).unwrap();
        session.frame(0,0).unwrap();session.restore_session(restore,false,false).unwrap();session
    }
    #[test]
    fn an_unreadable_raster_baseline_restores_as_modified() {
        for value in [serde_json::json!("text"),serde_json::json!(-1),serde_json::json!({}),serde_json::json!(1u64<<53),serde_json::json!(0),serde_json::Value::Null] {
            let session=restored_baseline(Some(value.clone()));
            assert!(session.state.document_file.modified && session.files.saving.saved_rasters_persisted()==Some(0),"{value} restores an unknown baseline as modified");
        }
    }
    #[test]
    fn a_missing_raster_baseline_at_the_saved_checkpoint_comes_from_the_restored_roots() {
        let legacy=restored_baseline(None);
        assert!(!legacy.state.document_file.modified,"a missing baseline at the saved checkpoint matches the restored roots");
        assert!(legacy.files.saving.saved_rasters_persisted().is_some_and(|content|content!=0),"the next recovery records that baseline");
    }
    #[test]
    fn restored_export_again_retains_recipe_target_and_saved_checkpoint() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();save(&mut source,true);
        let remembered=ExportRepeat {recipe:ExportRecipe::web_share(),location:DocumentLocation {uri:"private:export.png".into(),name:"Export.png".into()},psd_report:None};
        source.files.last_export=Some(remembered.clone());
        let mut restored=restore(&checkpoint(&source),false);let checkpoint=restored.engine.checkpoint();let saved=restored.saved_checkpoint();
        assert!(!restored.state.document_file.modified);assert_eq!(restored.state.document_file.export_uri.as_deref(),Some("private:export.png"));
        for result in [Ok(false),Err("private export failed".into())] {
            invoke(&mut restored,CommandId::ExportAgain);let request=restored.state.requests.last().unwrap().id;
            let Ok(DocumentRequest::Export {repeat:Some(repeat),..})=restored.document_request(request) else {panic!("missing export repeat")};
            assert_eq!(repeat,&remembered);restored.complete_document_request(request,result).unwrap();
            assert_eq!(restored.files.last_export,Some(remembered.clone()));assert_eq!(restored.engine.checkpoint(),checkpoint);
            assert_eq!(restored.saved_checkpoint(),saved);assert!(!restored.state.document_file.modified);
        }
        let capture=source.capture_session().unwrap();let original=capture.metadata().unwrap().value;
        let mut malformed=capture.clone();malformed.state.last_export.as_mut().unwrap().recipe.jpeg_quality=0;
        assert!(malformed.metadata().is_err());
        #[cfg(not(target_arch="wasm32"))]
        {
            let path=std::env::temp_dir().join(format!("capy-invalid-export-{}",PortableId::random()));
            let mut store=pollster::block_on(layer_core::package::session_store::SessionStore::open(&path)).unwrap();
            assert!(pollster::block_on(malformed.checkpoint(&mut store,&AtomicBool::new(false))).is_err());
            assert!(store.generation().is_none());
            drop(store);std::fs::remove_dir_all(path).unwrap();
        }
        let mut metadata=capture.metadata().unwrap();metadata.value=serde_json::to_value(&malformed.state).unwrap();
        let opened=OpenSession {editor:layer_core::Editor::new(source.engine.document().clone()),metadata};
        assert_eq!(SessionRestore::validate_core(&opened),Err("Invalid session export recipe".into()));assert!(StoredSession::capture(&malformed,&AtomicBool::new(false)).is_err());
        for kind in 0..4 {
            let mut value=original.clone();match kind {
                0=>{value.as_object_mut().unwrap().remove("last_export");},
                1=>{value["last_export"]["recipe"]["metadata"]=true.into();},
                2=>{value["last_export"]["recipe"]["profile"]["profile"]=true.into();},
                _=>{value["last_export"]["recipe"]["jpeg_quality"]=0.into();},
            }
            let state=serde_json::from_value::<SessionDocumentState>(value);
            assert!(state.as_ref().map_or(true,|state|state.validate().is_err() || state.last_export.as_ref().is_some_and(|last|resolve_export(last,&[]).and_then(|last|last.recipe.validate().map_err(|_|"Invalid session export recipe".into())).is_err())));
        }
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn maximum_export_profile_is_detached_from_stamps_and_reused_on_disk() {
        use layer_core::color::ColorProfile;
        let cancel=AtomicBool::new(false);let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        let mut recipe=ExportRecipe::web_share();let profile=layer_core::authored::Resource::new(Arc::<[u8]>::from(vec![7;layer_core::color::source::MAX_PROFILE_BYTES]));
        let id=profile.id();recipe.profile.profile=ColorProfile::Icc(profile);
        source.files.last_export=Some(ExportRepeat {recipe,location:DocumentLocation {uri:"private:export.png".into(),name:"Export.png".into()},psd_report:None});
        let capture=source.capture_session().unwrap();assert!(serde_json::to_vec(&source.session_stamp()).unwrap().len()<4096);
        assert!(serde_json::to_vec(&capture.metadata().unwrap().value).unwrap().len()<4096);
        let root=std::env::temp_dir().join(format!("capy-export-profile-{id}"));let mut store=pollster::block_on(layer_core::package::session_store::SessionStore::open(&root)).unwrap();
        pollster::block_on(capture.checkpoint(&mut store,&cancel)).unwrap();
        assert!(std::fs::metadata(root.join("generations").join(format!("{}.json",store.generation().unwrap()))).unwrap().len()<8192);
        let count=std::fs::read_dir(root.join("packs")).unwrap().count();assert_eq!(count,1);
        source.state.camera.zoom_to(1.25).unwrap();pollster::block_on(source.capture_session().unwrap().checkpoint(&mut store,&cancel)).unwrap();
        assert_eq!(std::fs::read_dir(root.join("packs")).unwrap().count(),count);
        let restored=SessionRestore::from_core(pollster::block_on(store.load(ProjectLimits::default(),&cancel)).unwrap().unwrap()).unwrap();
        let ColorProfile::Icc(bytes)=&restored.last_export.as_ref().unwrap().recipe.profile.profile else {panic!("missing ICC")};assert_eq!(bytes.id(),id);assert_eq!(bytes.len(),layer_core::color::source::MAX_PROFILE_BYTES);
        drop(restored);drop(store);drop(source);std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn pending_manual_save_can_checkpoint_history_without_acknowledging_the_save() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        layer(&mut source,LayerAction::New {group:false,clipped:false});source.frame(1,1).unwrap();save(&mut source,true);
        let saved=source.saved_checkpoint();
        layer(&mut source,LayerAction::New {group:false,clipped:false});source.frame(2,2).unwrap();
        invoke(&mut source,CommandId::SaveDocument);let request=source.state.requests.last().unwrap().id;
        source.capture_project_save(request).unwrap();
        assert!(source.document_busy() && !source.state.document_file.busy);assert!(!source.recovery_document().busy);
        let mut expected=source.capture_session().unwrap().artwork().artwork.as_ref().clone();
        expected.outputs.get_mut(expected.default_output).unwrap().context.elapsed=0.;
        let mut restored=restore(&checkpoint(&source),false);assert!(!restored.state.document_file.busy);
        assert_eq!(restored.engine.document().artwork,expected);assert_eq!(restored.saved_checkpoint(),saved);
        assert!(restored.state.document_file.modified);invoke(&mut restored,CommandId::Undo);restored.frame(3,3).unwrap();
        assert_eq!(restored.engine.checkpoint(),saved);assert!(!restored.state.document_file.modified);
        let capture=source.capture_session().unwrap();assert!(StoredSession::capture(&capture,&AtomicBool::new(true)).is_err());
        assert!(!source.recovery_document().busy);assert_eq!(source.saved_checkpoint(),saved);
        source.sdr_gesture=Some(Default::default());assert!(source.recovery_document().busy);assert!(source.capture_session().is_err());source.sdr_gesture=None;
        source.complete_document_request(request,Err("private checkpoint failed".into())).unwrap();
        assert_eq!(source.saved_checkpoint(),saved);assert!(source.state.document_file.modified);assert!(!source.recovery_document().busy);
        invoke(&mut source,CommandId::ExportDocument);assert!(source.state.document_file.busy);assert!(!source.recovery_document().busy);
        let exporting=restore(&checkpoint(&source),false);assert_eq!(exporting.engine.checkpoint(),source.engine.checkpoint());
    }
    #[test]
    fn a_private_copy_during_a_color_change_holds_the_drawing_and_its_undo_from_before() {
        use crate::{ColorPreparation,ColorWorkflow,DocumentColorOperation};
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        let first=source.engine.checkpoint();
        layer(&mut source,LayerAction::New {group:false,clipped:false});source.frame(1,1).unwrap();
        let (layered,color)=(source.engine.checkpoint(),source.engine.document().composition().color);
        source.request_document(DocumentRequest::ChangeColor {operation:DocumentColorOperation::Assign}).unwrap();
        let id=source.state.requests.last().unwrap().id;
        let mut workflow=ColorWorkflow::begin(&source,id).unwrap();
        let ColorPreparation::Edit(change)=workflow.select(Some(layer_color::DocumentColorChange::Assign(layer_core::color::RgbSpace::DisplayP3)),false).unwrap() else {panic!("an edit")};
        workflow.candidate=Some(layer_color::prepare_document_color(&workflow.original,change,1024*1024,||false).unwrap().document);
        assert!(source.state.document_file.busy && !source.recovery_document().busy);
        let mut restored=restore(&checkpoint(&source),false);
        assert!(!restored.state.document_file.busy);assert_eq!((restored.engine.checkpoint(),restored.engine.document().composition().color),(layered,color));
        invoke(&mut restored,CommandId::Undo);restored.frame(2,2).unwrap();assert_eq!(restored.engine.checkpoint(),first);
    }
    #[test]
    fn checkpoints_wait_until_a_raster_edit_is_submitted() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        crate::session::test_support::select(&mut source,crate::session::test_support::rectangle([4.,4.,20.,20.]));
        assert!(!source.recovery_document().busy);
        source.dispatch(UiAction::Layer {action:LayerAction::FillSelection}).unwrap();
        assert!(source.engine.raster_edit_pending());
        assert!(source.recovery_document().busy);assert!(source.capture_session().is_err());
        source.frame(1,1).unwrap();
        assert!(!source.recovery_document().busy);assert!(source.capture_session().is_ok());
    }
    #[test]
    fn session_history_preserves_manual_save_checkpoint_and_recovered_label_until_success() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(1,1).unwrap();save(&mut source,true);
        let saved=source.engine.checkpoint();
        layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(2,2).unwrap();
        let stored=checkpoint(&source);
        let ordinary=restore(&stored,false);assert!(!ordinary.state.document_file.recovered);assert!(ordinary.state.document_file.modified);
        let mut recovered=restore(&stored,true);assert!(recovered.state.document_file.recovered);assert_eq!(recovered.saved_checkpoint(),saved);
        assert_eq!(recovered.state.document_file.location,source.state.document_file.location);
        assert_eq!(recovered.engine.document().working,source.engine.document().working);
        invoke(&mut recovered,CommandId::Undo);recovered.frame(3,3).unwrap();assert!(!recovered.state.document_file.modified);
        invoke(&mut recovered,CommandId::Redo);recovered.frame(4,4).unwrap();assert!(recovered.state.document_file.modified);
        save(&mut recovered,false);assert!(recovered.state.document_file.recovered);
        save(&mut recovered,true);assert!(!recovered.state.document_file.recovered);assert!(!recovered.state.document_file.modified);
        let saved=checkpoint(&recovered);
        let ordinary=restore(&saved,false);assert!(!ordinary.state.document_file.modified);assert!(!ordinary.state.document_file.recovered);
        let mut clean=restore(&saved,true);assert!(!clean.state.document_file.modified);assert!(!clean.state.document_file.recovered);
        assert!(clean.state.commands.iter().any(|command|command.id==CommandId::SaveDocument && !command.enabled));
        assert!(clean.state.commands.iter().any(|command|command.id==CommandId::SaveDocumentAs && command.enabled));
        layer(&mut clean,LayerAction::New{group:false,clipped:false});clean.frame(5,5).unwrap();
        assert!(clean.state.commands.iter().any(|command|command.id==CommandId::SaveDocument && command.enabled));
        save(&mut clean,true);assert!(!clean.state.document_file.modified);assert!(!clean.state.document_file.recovered);
    }
    /// Undo then redo `session`'s last edit, checking each step rebuilds the
    /// renderer and moves the camera by the document's change of origin.
    fn navigate_rebuilding(session: &mut UiSession<Recorder>, sizes: [[u32; 2]; 2], shift: [i64; 2]) {
        for (step, (command, size)) in [(CommandId::Undo, sizes[0]), (CommandId::Redo, sizes[1])].into_iter().enumerate() {
            let camera = session.state.camera.clone();
            session.renderer_mut().rebuilds = 0;
            invoke(session, command);
            session.frame(10 + step as u64, 10 + step as u64).unwrap();
            assert_eq!(session.engine.document().composition().size, size);
            assert!(session.renderer_mut().rebuilds > 0, "{command:?} rebuilds the canvas");
            let mut followed = camera.clone();
            let sign = if command == CommandId::Undo { -1 } else { 1 };
            followed.follow_document_origin(shift.map(|v| (sign * v) as f32));
            assert_eq!(session.state.camera.translation, followed.translation, "{command:?} keeps the artwork in place on screen");
        }
    }
    #[test]
    fn crops_on_every_edge_and_storage_rebases_rebuild_on_undo_and_redo_after_recovery() {
        use layer_core::{CanvasGeometry, CanvasRect};
        let crops = [([0, 0], [900, 1000]), ([0, 0], [1000, 850]), ([70, 0], [930, 1000]), ([0, 45], [1000, 955])];
        for (origin, size) in crops {
            let mut source = session(Platform::Gtk); source.frame(0, 0).unwrap();
            source.apply_canvas_geometry(&CanvasGeometry::crop(CanvasRect { origin, size }), Vec::new()).unwrap();
            source.frame(1, 1).unwrap();
            let shift = origin.map(i64::from);
            for mut session in [Box::new(restore(&checkpoint(&source), true)), Box::new(source)] {
                navigate_rebuilding(&mut session, [[1000; 2], size], shift);
            }
        }
        let mut source = session(Platform::Gtk); source.frame(0, 0).unwrap();
        let target = source.engine.document().working.target.unwrap();
        let mut moved = source.engine.document().clone();
        let edit = moved.translate_target_edit(target, [300, 0]).unwrap();
        moved.apply(edit.clone()).unwrap();
        let mut edits = vec![edit];
        edits.extend(moved.paint_extent_plan(&[target], layer_core::ProjectLimits::default()).unwrap());
        source.layer_edit(layer_core::Edit::Batch(edits)).unwrap(); source.frame(1, 1).unwrap();
        assert_ne!(source.engine.document().target_extent(target), [1000; 2], "the paint domain grows by whole tiles");
        assert_eq!(source.engine.document().working.view_origin, [0, 0]);
        for mut session in [Box::new(restore(&checkpoint(&source), true)), Box::new(source)] {
            navigate_rebuilding(&mut session, [[1000; 2]; 2], [0, 0]);
        }
    }
    #[test]
    fn restored_camera_centers_document_point_for_new_viewport_and_ignores_unknown_state() {
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();
        source.state.camera.zoom_to(2.).unwrap();source.state.camera.rotation=0.7;source.state.camera.flipped=[true,false];source.state.camera.center_on([122.,345.]);
        let expected=source.session_stamp().state.camera;
        let restored=restore(&checkpoint(&source),false);let actual=restored.session_stamp().state.camera;
        assert!((expected.center[0]-actual.center[0]).abs()<0.0001);assert!((expected.center[1]-actual.center[1]).abs()<0.0001);
        assert_eq!(expected.zoom,actual.zoom);assert_eq!(expected.rotation,actual.rotation);assert_eq!(expected.flipped,actual.flipped);
        let mut resized=restored;let mut expected_resize=resized.state.camera.clone();expected_resize.resize([1440,1080]);
        resized.set_viewport([720.,540.],[1440,1080]).unwrap();resized.frame(2,2).unwrap();
        let after=resized.session_stamp().state.camera;
        assert_eq!(after.zoom,expected.zoom);assert_eq!(after.rotation,expected.rotation);assert_eq!(after.flipped,expected.flipped);
        assert_eq!(resized.state.camera.translation,expected_resize.translation);
        let mut state=serde_json::to_value(source.session_document_state()).unwrap();state["new_unclassified_field"]=true.into();
        assert_eq!(serde_json::from_value::<SessionDocumentState>(state).unwrap(),source.session_document_state());
        let mut camera=expected;camera.center[0]=f32::MAX;assert!(camera.restore(&source.state.camera).is_err());
        let mut capture=source.capture_session().unwrap();capture.state.camera=camera;
        assert!(StoredSession::capture(&capture,&AtomicBool::new(false)).is_err());
    }
    #[test]
    fn quit_does_not_close_drawing_and_explicit_close_still_requires_decision() {
        let mut session=session(Platform::Gtk);layer(&mut session,LayerAction::New{group:false,clipped:false});session.frame(0,0).unwrap();
        session.request_session_close().unwrap();assert!(session.state.document_file.close_ready);assert!(session.state.document_file.modified);assert!(session.state.requests.is_empty());
        session.reset_document_close();assert!(!session.state.document_file.close_ready);
        session.request_document_close().unwrap(); session.poll_document_close();assert!(session.state.requests.iter().any(|request|matches!(request.kind,HostRequestKind::Document{request:DocumentRequest::ConfirmClose{..}})));
    }
    #[test]
    fn cancelling_a_termination_returns_the_document_and_commands_to_republish() {
        let mut session=session(Platform::Gtk);layer(&mut session,LayerAction::New{group:false,clipped:false});session.frame(0,0).unwrap();
        session.request_session_close().unwrap();
        let reset=session.reset_document_close();
        assert_eq!(reset.regions&(crate::regions::DOCUMENT|crate::regions::COMMANDS),crate::regions::DOCUMENT|crate::regions::COMMANDS);
        assert_eq!(reset.revision,session.state.revision);
    }
    #[test]
    fn the_close_command_returns_the_commands_it_changed_to_republish() {
        let mut session=session(Platform::Gtk);layer(&mut session,LayerAction::New{group:false,clipped:false});session.frame(0,0).unwrap();
        let closing=invoke(&mut session,CommandId::CloseDocument);
        assert_ne!(closing.regions&crate::regions::COMMANDS,0);
        assert_ne!(closing.regions&crate::regions::DOCUMENT,0);
    }
    #[test]
    fn deferred_changes_publish_with_the_next_change_exactly_once() {
        let mut session=session(Platform::Gtk);session.frame(0,0).unwrap();
        session.defer_publication(UiChange{regions:crate::regions::CUSTOMIZATION|crate::regions::HOST,presentation_wake:true,..Default::default()});
        let next=session.changed(crate::regions::CAMERA,false);
        assert_eq!(next.regions&(crate::regions::CUSTOMIZATION|crate::regions::HOST|crate::regions::CAMERA),crate::regions::CUSTOMIZATION|crate::regions::HOST|crate::regions::CAMERA);
        assert!(next.presentation_wake);
        let after=session.changed(crate::regions::CAMERA,false);
        assert_eq!(after.regions&(crate::regions::CUSTOMIZATION|crate::regions::HOST),0);
        assert!(!after.presentation_wake);
    }
    #[test]
    fn only_the_last_window_keeps_its_drawings_for_the_next_launch() {
        assert_eq!(WindowClose::with_other_windows(0),WindowClose::KeepDrawings);
        for others in [1,2,64] {assert_eq!(WindowClose::with_other_windows(others),WindowClose::CloseDrawings);}
    }
    #[test]
    fn membership_changes_are_explicit_and_identities_cannot_be_rebound() {
        let original=manifest();assert_eq!(original.reconcile(original.drawings.clone(),original.active,false).unwrap(),original);
        assert!(original.reconcile(vec![original.drawings[1].clone()],2,false).is_err());
        let mut rebound=original.drawings.clone();rebound[0].key="different".into();assert!(original.reconcile(rebound,2,false).is_err());
        let removed=original.remove(7).unwrap();assert_eq!(removed.drawings,vec![original.drawings[1].clone()]);assert!(removed.generation>original.generation);
        assert_eq!(removed.remove(7).unwrap(),removed);assert!(removed.remove(0).is_err());
        assert!(SessionManifest{generation:u64::MAX,..original.clone()}.remove(7).is_err());
        let exhausted=SessionManifest{generation:MAX_SESSION_DRAWING_ID,..original.clone()};
        assert!(exhausted.validate().is_ok());assert!(exhausted.remove(7).is_err());
        assert!(SessionManifest{generation:MAX_SESSION_DRAWING_ID+1,..original.clone()}.validate().is_err());
        let mut invalid=original;invalid.drawings[0].id=u64::MAX;assert!(invalid.validate().is_err());
        invalid.drawings[0].id=7;invalid.drawings[0].key="../other-session".into();assert!(invalid.validate().is_err());
    }
    #[test]
    fn durable_close_selects_the_same_neighbor_as_live_tabs() {
        let mut tabs=crate::document_tabs::DocumentTabs::default();tabs.add();tabs.add();
        for active in [1,2,3] {
            for closed in [1,2,3] {
                let mut live=tabs.clone();assert!(live.select(active));
                let saved=SessionManifest{drawings:live.order().iter().map(|&id|SessionDrawing{id,key:format!("drawing-{id}")}).collect(),active,..Default::default()};
                assert!(live.close(closed));let restored=saved.remove(closed).unwrap();
                assert_eq!(restored.active,live.selected());
                assert_eq!(restored.drawings.iter().map(|drawing|drawing.id).collect::<Vec<_>>(),live.order());
            }
        }
    }
    #[test]
    fn unfinished_restores_are_quarantined_and_late_completion_cannot_remove_a_new_attempt() {
        let original=manifest();let pending=original.begin_restore(7).unwrap();
        let interrupted=SessionManifest::parse(&serde_json::to_vec(&pending).unwrap()).unwrap().recover_interrupted().unwrap();
        assert_eq!(interrupted.blocked,vec![7]);assert!(interrupted.begin_restore(7).is_err());
        let next=interrupted.begin_restore(2).unwrap();assert!(next.finish_restore(attempt(&pending,7)).is_err());
        let finished=next.finish_restore(attempt(&next,2)).unwrap();assert_eq!(finished.blocked,vec![7]);assert_eq!(finished.drawings,original.drawings);
        let retried=finished.unblock(7).unwrap().begin_restore(7).unwrap();assert!(retried.finish_restore(attempt(&pending,7)).is_err());
        let retried=retried.finish_restore(attempt(&retried,7)).unwrap();assert!(retried.blocked.is_empty());
        assert_eq!(interrupted.remove(7).unwrap().blocked,Vec::<u64>::new());
    }
    #[test]
    fn released_batch_restores_quarantine_every_unfinished_attempt() {
        let pending=manifest().begin_restore(7).unwrap().begin_restore(2).unwrap();
        assert!(pending.begin_restore(7).is_err());
        let interrupted=pending.recover_interrupted().unwrap();
        assert_eq!(interrupted.blocked,vec![7,2]);assert!(interrupted.restoring.is_empty());
        let adopted=pending.finish_restore(attempt(&pending,2)).unwrap().recover_interrupted().unwrap();
        assert_eq!(adopted.blocked,vec![7]);
        assert_eq!(adopted.drawings,pending.drawings);
    }
    #[test]
    fn staging_preserves_unresolved_drawings_and_rejects_identity_reuse() {
        let original=manifest().begin_restore(7).unwrap();
        let added=SessionDrawing{id:3,key:"drawing-c".into()};
        let staged=original.stage(vec![original.drawings[1].clone(),added.clone()],3).unwrap();
        assert_eq!(staged.drawings,vec![original.drawings[0].clone(),original.drawings[1].clone(),added.clone()]);
        assert_eq!(staged.restoring,original.restoring);assert!(!staged.clean_exit);
        assert_eq!(staged.stage(vec![added.clone()],3).unwrap(),staged);
        assert!(staged.stage(vec![added.clone(),added],3).is_err());
        assert!(staged.stage(vec![SessionDrawing{id:7,key:"different".into()}],7).is_err());
    }
    #[test]
    fn checkpoints_keep_every_drawing_that_is_not_open_without_reusing_live_identities() {
        let original=manifest();
        let live=vec![original.drawings[1].clone()];
        let saved=original.checkpoint(live.clone(),2,true).unwrap();
        assert_eq!(saved.drawings,vec![original.drawings[1].clone(),original.drawings[0].clone()]);
        assert_eq!(saved.checkpoint(Vec::new(),0,true).unwrap().drawings,saved.drawings);
        let closed=saved.remove(2).unwrap().checkpoint(Vec::new(),0,true).unwrap();
        assert_eq!(closed.active,7);assert_eq!(closed.drawings,vec![original.drawings[0].clone()]);
        let blocked=closed.begin_restore(7).unwrap().recover_interrupted().unwrap();
        let live=[SessionDrawing{id:7,key:"startup".into()}];
        let reserved=blocked.bind_live(&live,&[1,2].into()).unwrap();
        assert_eq!(reserved.drawings[0].id,3);assert_eq!(reserved.drawings[0].key,original.drawings[0].key);
        assert_eq!(reserved.blocked,vec![3]);assert_eq!(reserved.active,3);
        assert_eq!(reserved.bind_live(&live,&[1,2].into()).unwrap(),reserved);
        assert!(original.checkpoint(vec![SessionDrawing{id:7,key:"replacement".into()}],7,false).is_err());
    }
    #[test]
    fn restored_identity_remapping_preserves_keys_and_quarantine() {
        let pending=manifest().begin_restore(7).unwrap().begin_restore(2).unwrap();
        let original=pending.finish_restore(attempt(&pending,7)).unwrap().recover_interrupted().unwrap().begin_restore(7).unwrap();
        let remapped=original.remap(&[(7,2),(2,7)]).unwrap();
        assert_eq!(remapped.drawings[0].id,2);assert_eq!(remapped.drawings[0].key,original.drawings[0].key);
        assert_eq!(remapped.active,7);assert_eq!(remapped.blocked,vec![7]);assert_eq!(remapped.restoring,vec![SessionRestoreAttempt{id:2,generation:attempt(&original,7).generation}]);
        assert!(original.remap(&[(7,2)]).is_err());assert!(original.remap(&[(7,9),(2,9)]).is_err());
        assert!(original.remap(&[(7,9),(7,10)]).is_err());assert!(original.remap(&[(12,3)]).is_err());
        assert_eq!(original.remap(&[(7,7)]).unwrap(),original);
    }
    fn three()->SessionManifest {
        SessionManifest::default().reconcile(["a","b","c"].iter().zip(1..).map(|(key,id)|SessionDrawing{id,key:format!("drawing-{key}")}).collect(),2,false).unwrap()
    }
    fn claim(saved:SessionManifest)->SessionRecovery {SessionRecovery::claim(saved,BTreeMap::new(),None).unwrap()}
    fn restore_next(recovery:&mut SessionRecovery,live:&mut Vec<String>,result:Result<u64,Refusal>)->SessionDrawing {
        let RecoveryStep::Attempt(drawing)=recovery.next(&live.iter().map(String::as_str).collect::<Vec<_>>()) else {panic!("expected an attempt")};
        let (ticket,begun)=recovery.begin(&drawing.key).unwrap();
        assert_eq!(begun.restoring.len(),1);
        assert_eq!(recovery.arm(&ticket).unwrap(),drawing);
        if result.is_ok() {live.push(drawing.key.clone());}
        let ended=recovery.end(&ticket,result).unwrap();assert!(ended.restoring.is_empty());assert!(recovery.arm(&ticket).is_err());
        drawing
    }
    #[test]
    fn a_failed_restore_is_offered_once_and_attempted_again_at_the_next_start() {
        let mut recovery=claim(three());let mut live=Vec::new();
        assert_eq!(restore_next(&mut recovery,&mut live,Ok(2)).key,"drawing-b");
        assert_eq!(restore_next(&mut recovery,&mut live,Err("Finish the canvas interaction first".into())).key,"drawing-a");
        assert_eq!(restore_next(&mut recovery,&mut live,Ok(3)).key,"drawing-c");
        let failed=recovery.manifest().drawings[0].clone();
        assert_eq!(recovery.next(&["drawing-b","drawing-c"]),RecoveryStep::Choose(vec![(failed.clone(),RestoreCause::Failed("Finish the canvas interaction first".into()))]));
        assert_eq!(recovery.choose(&failed.key,RestoreChoice::Later).unwrap(),None);
        assert_eq!(recovery.next(&["drawing-b","drawing-c"]),RecoveryStep::Done);
        let saved=recovery.checkpoint(vec![SessionDrawing{id:2,key:"drawing-b".into()},SessionDrawing{id:3,key:"drawing-c".into()}],2,true).unwrap();
        assert!(saved.blocked.is_empty() && saved.restoring.is_empty());assert!(saved.drawings.contains(&failed));
        let mut next=claim(saved);
        assert_eq!(next.next(&[]),RecoveryStep::Attempt(SessionDrawing{id:2,key:"drawing-b".into()}));
        let mut live=vec!["drawing-b".to_owned(),"drawing-c".to_owned()];
        assert_eq!(restore_next(&mut next,&mut live,Ok(1)).key,"drawing-a");
    }
    #[test]
    fn a_drawing_opened_as_a_copy_stays_listed_and_is_asked_about_again_at_the_next_start() {
        let mut recovery=claim(three());let mut live=Vec::new();
        let offer=CopyOffer {undo:Steps {kept:1,total:3},..Default::default()};
        let refusal=Refusal {cause:"Not enough memory".into(),copy:Some(offer)};
        let refused=restore_next(&mut recovery,&mut live,Err(refusal.clone()));
        for id in [1,3] {restore_next(&mut recovery,&mut live,Ok(id));}
        assert_eq!(recovery.refusal(&refused.key),Some(&refusal));
        assert_eq!(recovery.next(&["drawing-a","drawing-c"]),RecoveryStep::Choose(vec![(refused.clone(),RestoreCause::Failed(refusal))]));
        assert_eq!(recovery.choose(&refused.key,RestoreChoice::Copy).unwrap(),None);
        assert_eq!(recovery.next(&["drawing-a","drawing-c"]),RecoveryStep::Done);
        let live=[(1,"drawing-a"),(3,"drawing-c"),(4,"the-copy")].map(|(id,key)|SessionDrawing{id,key:key.into()});
        let saved=recovery.checkpoint(live.into(),4,true).unwrap();
        assert!(saved.drawings.contains(&refused) && saved.drawings.len()==4);
        let mut next=claim(saved);let mut asked=Vec::new();
        for _ in 0..4 {asked.push(restore_next(&mut next,&mut Vec::new(),Err("again".into())).key);}
        assert!(asked.contains(&refused.key));
    }
    #[test]
    fn a_question_names_only_what_the_copy_loses_and_damage_only_when_it_is_proved() {
        use crate::MessageId as M;
        let l=session(Platform::Gtk).localization().clone();
        let steps=|kept,total|Steps {kept,total};let all=CopyOffer {undo:steps(40,40),redo:steps(3,3),..Default::default()};
        let text=|id:M|l.text(id).to_string();let [undo,redo]=["Undo steps: 12 of 40","Redo steps: 0 of 3"].map(str::to_owned);
        for (offer,expected) in [
            (CopyOffer {undo:steps(12,40),..all},vec![text(M::NATIVE_DIALOG_COPY_FEWER_STEPS),undo.clone()]),
            (CopyOffer {redo:steps(0,3),..all},vec![text(M::NATIVE_DIALOG_COPY_FEWER_STEPS),redo.clone()]),
            (CopyOffer {undo:steps(12,40),redo:steps(0,3),locked:true,..all},vec![text(M::NATIVE_DIALOG_COPY_FEWER_STEPS),format!("{undo}\n{redo}"),text(M::NATIVE_DIALOG_COPY_HAS_LOCKED)]),
            (CopyOffer {locked:true,..all},vec![text(M::NATIVE_DIALOG_COPY_LOCKED)]),
            (CopyOffer {undo:steps(12,40),damaged:true,..all},vec![text(M::NATIVE_DIALOG_COPY_DAMAGED_STEPS),undo.clone()]),
            (CopyOffer {older:true,damaged:true,..all},vec![text(M::NATIVE_DIALOG_COPY_OLDER)]),
            (CopyOffer {older:true,redo:steps(0,3),locked:true,damaged:true,..all},vec![text(M::NATIVE_DIALOG_COPY_OLDER),redo.clone(),text(M::NATIVE_DIALOG_COPY_HAS_LOCKED)]),
            (CopyOffer {blank:7,undo:steps(12,40),damaged:true,..all},vec![text(M::NATIVE_DIALOG_COPY_INCOMPLETE),undo.clone()]),
        ] {
            let expected=[expected,vec![text(M::NATIVE_DIALOG_COPY_ORIGINAL_KEPT)]].concat().join("\n\n");
            let text=RestoreCause::Failed(Refusal {cause:"internal words".into(),copy:Some(offer)}).explanation(&l);
            assert_eq!(text,expected,"{offer:?}");
            assert!(offer.damaged || !text.contains("damaged"),"{offer:?}: {text}");
        }
        let explanation=l.text(M::NATIVE_DIALOG_EXPLANATION);
        for (cause,expected) in [
            (RestoreCause::Failed("The disk is busy".into()),format!("{explanation}\n\nThe disk is busy")),
            (RestoreCause::Interrupted {previous:Some("Decoding stopped".into())},format!("{explanation}\n\nDecoding stopped")),
            (RestoreCause::Interrupted {previous:None},explanation.to_string()),
        ] {assert!(cause.copy().is_none());assert_eq!(cause.explanation(&l),expected);}
    }
    #[test]
    fn only_the_drawing_being_restored_when_the_process_ends_is_quarantined() {
        let mut recovery=claim(three());
        restore_next(&mut recovery,&mut Vec::new(),Err("The GPU changed during recovery; try again.".into()));
        let RecoveryStep::Attempt(next)=recovery.next(&[]) else {panic!()};
        let (_,crashed)=recovery.begin(&next.key).unwrap();
        assert_eq!(crashed.restoring.len(),1);assert!(recovery.begin(&next.key).is_err());
        assert_eq!(recovery.next(&[]),RecoveryStep::Attempt(SessionDrawing{id:3,key:"drawing-c".into()}));
        let mut relaunched=SessionRecovery::claim(crashed,BTreeMap::from([(next.key.clone(),"Decoding stopped".to_owned())]),None).unwrap();
        assert_eq!(relaunched.manifest().blocked,vec![next.id]);
        assert_eq!(restore_next(&mut relaunched,&mut Vec::new(),Ok(2)).key,"drawing-b");
        let mut live=vec!["drawing-b".to_owned()];
        assert_eq!(restore_next(&mut relaunched,&mut live,Ok(3)).key,"drawing-c");
        assert_eq!(relaunched.next(&["drawing-b","drawing-c"]),RecoveryStep::Choose(vec![(next.clone(),RestoreCause::Interrupted{previous:Some("Decoding stopped".into())})]));
        assert!(relaunched.begin(&next.key).is_err());
        assert_eq!(relaunched.choose(&next.key,RestoreChoice::Retry).unwrap(),None);
        assert_eq!(restore_next(&mut relaunched,&mut live,Ok(1)),next);
        assert!(relaunched.manifest().blocked.is_empty());
    }
    #[test]
    fn a_restore_is_armed_and_ended_only_through_its_own_ticket() {
        let mut recovery=claim(three());
        let (first,_)=recovery.begin("drawing-b").unwrap();
        recovery.end(&first,Err("Saving the session failed".into())).unwrap();
        assert!(recovery.arm(&first).is_err());assert!(recovery.end(&first,Ok(2)).is_err());
        assert_eq!(recovery.choose("drawing-b",RestoreChoice::Retry).unwrap(),None);
        let (retried,_)=recovery.begin("drawing-b").unwrap();
        assert!(recovery.end(&first,Err("late".into())).is_err());assert!(recovery.arm(&first).is_err());
        assert!(recovery.close("drawing-b").is_err());assert!(recovery.begin("drawing-b").is_err());
        recovery.checkpoint(vec![SessionDrawing{id:2,key:"drawing-new".into()}],2,false).unwrap();
        let moved=recovery.manifest().drawings.iter().find(|drawing|drawing.key=="drawing-b").unwrap().id;
        assert_ne!(moved,2);assert_eq!(recovery.manifest().restoring[0].id,moved);
        assert_eq!(recovery.arm(&retried).unwrap().key,"drawing-b");
        recovery.end(&retried,Ok(moved)).unwrap();assert!(recovery.manifest().restoring.is_empty());
    }
    #[test]
    fn a_drawing_with_nothing_saved_leaves_the_list_without_being_offered() {
        let mut recovery=claim(three());let mut live=Vec::new();
        let (ticket,_)=recovery.begin("drawing-b").unwrap();recovery.arm(&ticket).unwrap();
        let ended=recovery.end_unsaved(&ticket).unwrap();
        assert!(ended.restoring.is_empty() && ended.blocked.is_empty());assert_eq!(ended.active,3);
        assert_eq!(ended.drawings.iter().map(|drawing|drawing.key.as_str()).collect::<Vec<_>>(),["drawing-a","drawing-c"]);
        assert!(recovery.arm(&ticket).is_err());assert!(recovery.end_unsaved(&ticket).is_err());
        assert_eq!(restore_next(&mut recovery,&mut live,Ok(1)).key,"drawing-a");
        assert_eq!(restore_next(&mut recovery,&mut live,Ok(3)).key,"drawing-c");
        assert_eq!(recovery.next(&["drawing-a","drawing-c"]),RecoveryStep::Done);
    }
    #[test]
    fn adoption_under_a_different_identity_moves_the_saved_row_without_disturbing_others() {
        let mut recovery=claim(three());
        let (ticket,_)=recovery.begin("drawing-b").unwrap();recovery.arm(&ticket).unwrap();
        let saved=recovery.end(&ticket,Ok(1)).unwrap();
        let ids:BTreeMap<_,_>=saved.drawings.iter().map(|drawing|(drawing.key.as_str(),drawing.id)).collect();
        assert_eq!(ids["drawing-b"],1);assert_eq!(saved.active,1);
        assert_eq!(ids["drawing-a"],4);assert_eq!(ids["drawing-c"],3);
    }
    #[test]
    fn a_ticket_ends_only_the_attempt_of_the_owner_that_began_it() {
        let (mut first,mut second)=(claim(three()),claim(three()));
        let (theirs,_)=first.begin("drawing-b").unwrap();
        let (ours,_)=second.begin("drawing-b").unwrap();
        assert_eq!((theirs.key(),theirs.generation),(ours.key(),ours.generation));
        assert!(second.arm(&theirs).is_err());assert!(second.end(&theirs,Ok(2)).is_err());
        assert!(!second.manifest().restoring.is_empty());
        second.arm(&ours).unwrap();assert!(second.end(&ours,Ok(2)).unwrap().restoring.is_empty());
    }
    #[test]
    fn a_saved_drawing_never_moves_onto_another_open_tab() {
        let mut recovery=SessionRecovery::claim(three(),BTreeMap::new(),Some(1)).unwrap();
        let live=vec![SessionDrawing{id:1,key:"startup".into()},SessionDrawing{id:4,key:"new".into()}];
        let first=recovery.checkpoint(live.clone(),1,false).unwrap();
        let ids:BTreeMap<_,_>=first.drawings.iter().map(|drawing|(drawing.key.as_str(),drawing.id)).collect();
        assert_eq!(ids["startup"],1);assert_eq!(ids["new"],4);assert_eq!(ids["drawing-a"],5);
        assert_eq!(recovery.checkpoint(live,1,false).unwrap().drawings,first.drawings);
    }
    #[test]
    fn a_restored_tab_checkpointed_before_its_attempt_ends_keeps_one_row() {
        let mut recovery=claim(three());
        let (ticket,_)=recovery.begin("drawing-b").unwrap();recovery.arm(&ticket).unwrap();
        let live=vec![SessionDrawing{id:6,key:"drawing-b".into()}];
        let staged=recovery.checkpoint(live.clone(),6,false).unwrap();
        assert_eq!(staged.drawings.iter().filter(|drawing|drawing.key=="drawing-b").map(|drawing|drawing.id).collect::<Vec<_>>(),vec![6]);
        assert_eq!(recovery.arm(&ticket).unwrap().id,6);
        let ended=recovery.end(&ticket,Ok(6)).unwrap();
        assert!(ended.restoring.is_empty());assert!(ended.blocked.is_empty());
        assert_eq!(recovery.checkpoint(live,6,false).unwrap().drawings.len(),3);
    }
    #[test]
    fn a_startup_drawing_is_replaceable_only_until_it_is_saved() {
        let mut recovery=SessionRecovery::claim(three(),BTreeMap::new(),Some(9)).unwrap();
        assert!(recovery.replaceable(9));
        recovery.checkpoint(Vec::new(),9,false).unwrap();assert!(recovery.replaceable(9));assert_eq!(recovery.manifest().active,2);
        recovery.checkpoint(vec![SessionDrawing{id:9,key:"drawing-new".into()}],9,false).unwrap();
        assert!(!recovery.replaceable(9));assert_eq!(recovery.manifest().active,9);
    }
    #[test]
    fn discard_removes_one_drawing_and_keeps_the_rest_of_the_session() {
        let mut recovery=claim(three());
        restore_next(&mut recovery,&mut Vec::new(),Err("damaged".into()));
        assert!(recovery.choose("drawing-b",RestoreChoice::Discard).unwrap().unwrap().drawings.iter().all(|drawing|drawing.key!="drawing-b"));
        assert!(recovery.choose("drawing-b",RestoreChoice::Later).is_err());
        assert_eq!(recovery.manifest().drawings.len(),2);
        assert_eq!(recovery.next(&[]),RecoveryStep::Attempt(SessionDrawing{id:1,key:"drawing-a".into()}));
    }
    #[test]
    fn startup_stamp_distinguishes_new_empty_documents() {
        let mut original=session(Platform::Gtk);original.frame(0,0).unwrap();
        let stamp=original.session_stamp();assert!(original.can_replace_startup_session(&stamp));
        let mut another=session(Platform::Gtk);another.frame(0,0).unwrap();assert!(!another.can_replace_startup_session(&stamp));
        assert!(!stamp.same_editor(&another.session_stamp()));
    }
    #[test]
    fn suspended_startup_replacement_still_waits_for_a_live_pointer() {
        let mut original=session(Platform::Gtk);original.frame(0,0).unwrap();
        let stamp=original.session_stamp();
        original.input(UiInput::Pointer {id:1,phase:ContactPhase::Down,kind:PointerKind::Mouse,button:PointerButton::Pan,position:[200.,200.],time_ns:1}).unwrap();
        original.rendering_suspended=true;
        assert!(original.can_switch_document());assert!(original.can_park_document());
        assert!(!original.can_replace_startup_session(&stamp));
        original.input(UiInput::Pointer {id:1,phase:ContactPhase::Cancel,kind:PointerKind::Mouse,button:PointerButton::Pan,position:[200.,200.],time_ns:2}).unwrap();
        assert!(original.can_replace_startup_session(&stamp));
    }
    #[test]
    fn startup_replacement_ignores_pending_gpu_but_waits_for_live_pointer() {
        let mut original=session(Platform::Gtk);let stamp=original.session_stamp();
        assert!(original.engine.has_pending_document_edits());assert!(!original.can_park_document());
        assert!(original.can_replace_startup_session(&stamp));original.frame(0,0).unwrap();
        let stamp=original.session_stamp();
        original.input(UiInput::Pointer {id:1,phase:ContactPhase::Down,kind:PointerKind::Mouse,button:PointerButton::Pan,position:[200.,200.],time_ns:1}).unwrap();
        assert!(!original.state.document_file.modified);assert!(!original.can_replace_startup_session(&stamp));
        original.input(UiInput::Pointer {id:1,phase:ContactPhase::Cancel,kind:PointerKind::Mouse,button:PointerButton::Pan,position:[200.,200.],time_ns:2}).unwrap();
        assert!(original.can_replace_startup_session(&stamp));
    }
    #[test]
    fn startup_allows_automatic_first_layout_fit_but_preserves_manual_navigation() {
        let mut original=session(Platform::Gtk);let stamp=original.session_stamp();assert!(original.initial_fit);
        original.set_viewport([900.,700.],[1800,1400]).unwrap();original.frame(0,0).unwrap();
        assert!(!original.initial_fit);assert!(original.can_replace_startup_session(&stamp));
        original.set_viewport([840.,640.],[1680,1280]).unwrap();original.frame(1,1).unwrap();assert!(original.can_replace_startup_session(&stamp));
        original.gesture([100.,100.],[120.,105.],1.2,0.1).unwrap();
        assert!(!original.can_replace_startup_session(&stamp));
    }
    #[test]
    fn restored_camera_keeps_its_document_center_when_adopted_into_window_layout() {
        let mut source=session(Platform::Gtk);source.set_viewport([1200.,900.],[2400,1800]).unwrap();source.frame(0,0).unwrap();
        source.state.camera.zoom_to(0.37).unwrap();source.state.camera.rotation=0.2;source.state.camera.center_on([123.,456.]);
        let expected=source.session_stamp().state.camera;
        let mut restored=restore(&checkpoint(&source),false);
        let mut window=session(Platform::Gtk);window.set_viewport([900.,700.],[1800,1400]).unwrap();window.frame(0,0).unwrap();
        window.finish_workspace_startup();
        window.dispatch(UiAction::SelectBrush {id:layer_core::DefaultBrushPreset::Eraser as u32}).unwrap();
        let editing=window.editing_state();
        restored.inherit_restored_window_state(&window).unwrap();restored.set_viewport([900.,700.],[1800,1400]).unwrap();
        assert!(restored.state.workspace_ready);assert_eq!(restored.editing_state(),editing);
        let actual=restored.session_stamp().state.camera;
        assert_eq!(actual.zoom,expected.zoom);assert_eq!(actual.rotation,expected.rotation);
        assert!((actual.center[0]-expected.center[0]).abs()<0.001);assert!((actual.center[1]-expected.center[1]).abs()<0.001);
    }
    #[test]
    fn restored_camera_keeps_its_document_center_while_the_window_layout_settles() {
        let painter=||crate::PreparedWorkspace::new(crate::WorkspaceCapture::from_template(&crate::WorkspacePreset::Painter.layout(Platform::Windows)).unwrap()).unwrap();
        let [window_size,maximized]=[[1418u32,988],[2560,1528]];let logical=|size:[u32;2]|size.map(|v|v as f32/1.5);
        let mut source=session(Platform::Windows);source.adopt_workspace(painter()).unwrap();source.set_viewport(logical(maximized),maximized).unwrap();
        source.dispatch(UiAction::MeasureHeader {height:64.,items:Vec::new(), menu: None}).unwrap();source.frame(0,0).unwrap();
        source.state.camera.zoom_to(1.).unwrap();source.state.camera.center_on([1334.5,800.5]);
        let expected=source.session_stamp().state.camera;let saved=checkpoint(&source);
        for workspace_adopted in [true,false] { for provisional_header in [None,Some(48.)] {
            let mut window=session(Platform::Windows);window.set_viewport(logical(window_size),window_size).unwrap();window.frame(0,0).unwrap();
            if workspace_adopted {window.adopt_workspace(painter()).unwrap();}
            if let Some(height)=provisional_header {window.dispatch(UiAction::MeasureHeader {height,items:Vec::new(), menu: None}).unwrap();}
            let mut restored=restore(&saved,false);restored.inherit_restored_window_state(&window).unwrap();
            if !workspace_adopted {
                let navigation=restored.camera_navigation_revision();let bounds=restored.state.camera.work_area;
                let change=restored.adopt_workspace(painter()).unwrap();
                assert_eq!(change.regions & regions::CAMERA!=0,restored.state.camera.work_area!=bounds);
                assert!(change.canvas_wake);assert_eq!(restored.camera_navigation_revision(),navigation);
            }
            let navigation=restored.camera_navigation_revision();let bounds=restored.state.camera.work_area;
            let change=restored.dispatch(UiAction::MeasureHeader {height:64.,items:Vec::new(), menu: None}).unwrap();
            let actual=restored.session_stamp().state.camera;
            assert_eq!((actual.zoom,actual.rotation),(expected.zoom,expected.rotation));
            assert!((0..2).all(|axis|(actual.center[axis]-expected.center[axis]).abs()<0.001),
                "workspace adopted {workspace_adopted}, header {provisional_header:?}: center {:?}, saved {:?}",actual.center,expected.center);
            let followed=restored.state.camera.work_area!=bounds;
            assert_eq!(change.regions & regions::CAMERA!=0,followed,"workspace adopted {workspace_adopted}, header {provisional_header:?}: work area {bounds:?} -> {:?}",restored.state.camera.work_area);
            if followed {assert!(change.canvas_wake);}
            assert_eq!(restored.camera_navigation_revision(),navigation);
            let before=restored.state.camera.translation;restored.set_viewport(logical(maximized),maximized).unwrap();
            assert!((0..2).all(|axis|(restored.state.camera.translation[axis]-before[axis]-(maximized[axis] as f32-window_size[axis] as f32)*0.5).abs()<0.001),
                "a window resize after the layout settles keeps viewport-centered resizing");
        }}
    }
    #[test]
    fn restored_camera_stops_following_layout_after_a_person_changes_the_view() {
        let mut window=session(Platform::Windows);
        window.set_viewport([900.,700.],[1350,1050]).unwrap();window.frame(0,0).unwrap();
        window.state.camera.zoom_to(1.).unwrap();window.state.camera.center_on([123.,456.]);
        let saved=checkpoint(&window);
        for navigate in [false,true] {
            let mut restored=restore(&saved,false);restored.inherit_restored_window_state(&window).unwrap();
            let before=restored.state.camera.translation;
            if navigate {
                restored.gesture([100.,100.],[120.,105.],1.,0.).unwrap();
                assert_ne!(restored.state.camera.translation,before);
            } else {
                let bounds=restored.state.camera.work_area;
                let change=restored.dispatch(UiAction::Customize {action:CustomizationAction::SetPanelVisible {panel:Panel::Toolbar,visible:false}}).unwrap();
                assert_ne!(change.regions & regions::LAYOUT,0);
                assert_ne!(restored.state.camera.work_area,bounds);
                assert_eq!(restored.state.camera.translation,before);
            }
            let before=restored.state.camera.translation;
            let bounds=restored.state.camera.work_area;
            restored.dispatch(UiAction::MeasureHeader {height:64.,items:Vec::new(), menu: None}).unwrap();
            assert_ne!(restored.state.camera.work_area,bounds);
            assert_eq!(restored.state.camera.translation,before,"navigation {navigate} ends the restored view hold");
        }
    }
    #[test]
    fn impossible_saved_checkpoint_is_rejected_before_adopting_document() {
        let mut original=session(Platform::Gtk);original.frame(0,0).unwrap();
        let before=original.session_stamp();
        let mut state=original.session_document_state();state.saved_checkpoint=u64::MAX;
        let candidate=SessionRestore{editor:layer_core::Editor::new(original.engine.document().clone()),state,view:None,last_export:None,adoption:None};
        assert!(original.restore_session(candidate,true,false).is_err());assert_eq!(original.session_stamp(),before);
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn first_checkpoint_is_indexed_before_any_durable_artwork_can_be_written() {
        use layer_core::package::session_store::{SessionStore,SweepClaim,claim_sweep_path};
        let root=std::env::temp_dir().join(format!("capy-first-checkpoint-{}",layer_core::PortableId::random()));std::fs::create_dir(&root).unwrap();
        let cancel=AtomicBool::new(false);let path=root.join("session.json");
        let staged=SessionManifest::default().stage(vec![SessionDrawing{id:1,key:"drawing-a".into()}],1).unwrap();staged.publish(&path).unwrap();
        assert_eq!(SessionManifest::read(&path).unwrap().unwrap(),staged);
        let mut store=pollster::block_on(SessionStore::open(&root.join("drawing-a"))).unwrap();assert!(pollster::block_on(store.load(ProjectLimits::default(),&cancel)).unwrap().is_none());
        let mut source=session(Platform::Gtk);source.frame(0,0).unwrap();layer(&mut source,LayerAction::New{group:false,clipped:false});source.frame(1,1).unwrap();
        pollster::block_on(source.capture_session().unwrap().checkpoint(&mut store,&cancel)).unwrap();drop(store);
        let surviving=SessionManifest::read(&path).unwrap().unwrap();let reachable:BTreeSet<String>=surviving.drawings.iter().map(|drawing|drawing.key.clone()).collect();
        for entry in std::fs::read_dir(&root).unwrap().flatten() {
            if entry.file_name().to_str().is_some_and(|key|!reachable.contains(key))
                && let Ok(SweepClaim::Claimed(s))=claim_sweep_path(&entry.path())
                && pollster::block_on(s.is_deletable()).unwrap_or(false) { let _=pollster::block_on(s.destroy()); }
        }
        let mut reopened=pollster::block_on(SessionStore::open(&root.join(&surviving.drawings[0].key))).unwrap();let copy=SessionRestore::from_core(pollster::block_on(reopened.load(ProjectLimits::default(),&cancel)).unwrap().unwrap()).unwrap();
        assert_eq!(copy.document().artwork,source.engine.document().artwork);assert!(copy.editor.can_undo());drop(copy);drop(reopened);drop(source);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn durable_membership_rejects_stale_publication_and_sets_an_unreadable_index_aside() {
        let root=std::env::temp_dir().join(format!("capy-session-ui-{}",layer_core::PortableId::random()));std::fs::create_dir(&root).unwrap();let path=root.join("session.json");
        let original=manifest();original.publish(&path).unwrap();let closed=original.remove(7).unwrap();closed.publish(&path).unwrap();
        assert!(!original.publish_checked(&path).unwrap_err().published);assert_eq!(SessionManifest::read(&path).unwrap().unwrap(),closed);
        closed.publish_checked(&path).unwrap();
        std::fs::write(&path,b"incomplete session").unwrap();closed.publish(&path).unwrap();assert_eq!(SessionManifest::read(&path).unwrap().unwrap(),closed);
        assert!(std::fs::read_dir(&root).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with("preserved-")));
        assert!(std::fs::read_dir(&root).unwrap().any(|entry|std::fs::read(entry.unwrap().path()).is_ok_and(|bytes|bytes==b"incomplete session")));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn active_key_tracks_manifest_active_drawing_and_ignores_legacy_last_screen() {
        let fresh = SessionRecovery::claim(SessionManifest::default(), BTreeMap::new(), Some(1)).unwrap();
        assert_eq!(fresh.active_key(), None);
        let parsed = SessionManifest::parse(
            br#"{"generation":2,"drawings":[{"id":1,"key":"a"},{"id":2,"key":"b"}],"active":2,"clean_exit":false,"restoring":[],"blocked":[],"last_screen":"canvas"}"#,
        )
        .unwrap();
        let claimed = SessionRecovery::claim(parsed, BTreeMap::new(), Some(1)).unwrap();
        assert_eq!(claimed.active_key(), Some("b"));
    }

    #[test]
    fn unreadable_flags_default_to_false_during_recovery() {
        let mut original=session(Platform::Gtk);original.frame(0,0).unwrap();
        let mut value=serde_json::to_value(original.session_document_state()).unwrap();
        for flag in ["pending_import","guides_hidden","guides_unsnapped","active_guide"] {value[flag]=serde_json::json!("unknown");}
        let metadata=SessionMetadata {value,profiles:Vec::new()};
        let (decoded,_)=SessionRestore::decode_metadata(metadata).unwrap();
        assert!(!decoded.pending_import && !decoded.guides_hidden && !decoded.guides_unsnapped && decoded.active_guide.is_none());
    }

    #[test]
    fn recovery_refuses_capture_during_live_preview_edits_and_restores_original_after_cancel() {
        use crate::recovery::{RecoveryEvent, RecoveryState, RecoveryWorkKind};
        use layer_core::authored::vector::{Anchor, Cap, ItemId, Join, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
        use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

        let make_path = |id: u64, pts: &[[f64; 2]], closed: bool| {
            let anchors: Vec<_> = pts.iter().map(|&p| Anchor::corner(p)).collect();
            let geometry = PathGeometry::new(vec![Subpath::new(&anchors, closed)]).unwrap();
            let color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap();
            let mut stroke = Stroke::new(Paint::color(color), 4.);
            stroke.cap = Cap::Round;
            stroke.join = Join::Round;
            Record::Path(PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
        };
        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let vtok = crate::session::occurrence_token(vlayer);
        let initial = VectorObject::from_records(vec![
            make_path(1, &[[100., 100.], [260., 100.], [260., 260.]], false),
            make_path(2, &[[100., 320.], [260., 320.]], false),
            make_path(3, &[[260., 260.], [100., 260.], [100., 100.]], false),
        ]);
        let edit = s.engine.document().vector_object_edit(vlayer, initial.clone()).unwrap();
        s.layer_edit(edit).unwrap();
        s.frame(1_000_000, 1_000_000).unwrap();

        let to_surface = |s: &UiSession<Recorder>, [x, y]: [f32; 2]| {
            let [a, b, c, d, tx, ty] = s.state.camera.document_to_surface();
            layer_core::Point { x: a * x + c * y + tx, y: b * x + d * y + ty }
        };
        let pen = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, doc_pt: [f32; 2], ts: u64| PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: to_surface(s, doc_pt),
            pressure: 0.7,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        };
        let path_count = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(vlayer).unwrap().paths().count();

        let mut recovery = RecoveryState::default();
        let first = recovery.event(RecoveryEvent::Observe { document: s.recovery_document(), owned: true }).unwrap().work.unwrap();
        assert_eq!(first.kind, RecoveryWorkKind::Capture);
        let baseline = checkpoint(&s);
        assert!(recovery.event(RecoveryEvent::Complete { token: first.token, success: true }).unwrap().current);

        s.state.settings.finger_drawing = FingerDrawing::On;
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseWholePaths);
        s.dispatch(UiAction::SetBrushSize { value: 16. }).unwrap();
        for cancel_by_escape in [true, false] {
            let t0 = if cancel_by_escape { 10_000_000 } else { 30_000_000 };
            let mut down = pen(&s, 10, PenPhase::Down, [180., 300.], t0);
            let mut mv = pen(&s, 11, PenPhase::Move, [180., 340.], t0 + 1_000_000);
            if !cancel_by_escape {
                (down.device_id, down.tool, mv.device_id, mv.tool) = (2, ToolKind::Finger, 2, ToolKind::Finger);
                let p0 = to_surface(&s, [180., 300.]);
                s.input(UiInput::Pointer { id: 2, phase: ContactPhase::Down, kind: PointerKind::Touch, button: PointerButton::Primary, position: [p0.x, p0.y], time_ns: t0 }).unwrap();
            }
            s.pen(down);
            s.pen(mv);
            s.frame(t0 + 2_000_000, t0 + 2_000_000).unwrap();
            assert_eq!(path_count(&s), 2);
            let during = s.recovery_document();
            assert!(during.busy);
            assert!(recovery.event(RecoveryEvent::Observe { document: during, owned: true }).unwrap().work.is_none());
            assert!(s.capture_session().is_err());

            if cancel_by_escape {
                s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
                s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
                s.pen(pen(&s, 12, PenPhase::Up, [180., 340.], t0 + 3_000_000));
            } else {
                let p1 = to_surface(&s, [180., 340.]);
                s.input(UiInput::Pointer { id: 2, phase: ContactPhase::Cancel, kind: PointerKind::Touch, button: PointerButton::Primary, position: [p1.x, p1.y], time_ns: t0 + 3_000_000 }).unwrap();
            }
            s.frame(t0 + 4_000_000, t0 + 4_000_000).unwrap();
            assert_eq!(path_count(&s), 3);
            let after = s.recovery_document();
            assert!(!after.busy);
            let work = recovery.event(RecoveryEvent::Observe { document: after, owned: true }).unwrap().work.unwrap();
            let saved = checkpoint(&s);
            let restored = restore(&saved, true);
            assert_eq!(restored.engine.document().scene().vector_layer(vlayer).unwrap().paths().count(), 3);
            assert!(recovery.event(RecoveryEvent::Complete { token: work.token, success: true }).unwrap().current);
        }
        assert_eq!(restore(&baseline, true).engine.document().scene().vector_layer(vlayer).unwrap().paths().count(), 3);

        invoke(&mut s, CommandId::Move);
        s.input(UiInput::Key { key: "alt".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers { alt: true, ..Modifiers::default() }, editing: false, divider: None }).unwrap();
        s.pen(pen(&s, 20, PenPhase::Down, [180., 320.], 51_000_000));
        assert_eq!(path_count(&s), 3);
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        s.pen(pen(&s, 21, PenPhase::Move, [220., 320.], 51_500_000));
        assert_eq!(path_count(&s), 4);
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        s.pen(pen(&s, 22, PenPhase::Cancel, [220., 320.], 52_000_000));
        s.input(UiInput::Key { key: "alt".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        assert_eq!(path_count(&s), 3);
        assert!(!s.recovery_document().busy && s.capture_session().is_ok());

        s.select_vector_items(vlayer, [ItemId(1)].into()).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::EditPoints } }).unwrap();
        let anchor_pt = to_surface(&s, [260., 100.]);
        let finger_pen = |s: &UiSession<Recorder>, seq, phase, ts| PenEvent {
            device_id: 3, tool: ToolKind::Finger, ..pen(s, seq, phase, [260., 100.], ts)
        };
        s.input(UiInput::Pointer { id: 3, phase: ContactPhase::Down, kind: PointerKind::Touch, button: PointerButton::Primary, position: [anchor_pt.x, anchor_pt.y], time_ns: 100_000_000 }).unwrap();
        s.pen(finger_pen(&s, 30, PenPhase::Down, 100_000_000));
        s.pen(finger_pen(&s, 31, PenPhase::Up, 120_000_000));
        s.input(UiInput::Pointer { id: 3, phase: ContactPhase::Up, kind: PointerKind::Touch, button: PointerButton::Primary, position: [anchor_pt.x, anchor_pt.y], time_ns: 120_000_000 }).unwrap();
        s.input(UiInput::Pointer { id: 3, phase: ContactPhase::Down, kind: PointerKind::Touch, button: PointerButton::Primary, position: [anchor_pt.x, anchor_pt.y], time_ns: 180_000_000 }).unwrap();
        s.pen(finger_pen(&s, 32, PenPhase::Down, 180_000_000));
        assert!(s.vector_taps.provisional_anchor.is_some());
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        s.input(UiInput::Pointer { id: 3, phase: ContactPhase::Cancel, kind: PointerKind::Touch, button: PointerButton::Primary, position: [anchor_pt.x, anchor_pt.y], time_ns: 190_000_000 }).unwrap();
        assert!(s.vector_taps.provisional_anchor.is_none());
        assert!(!s.recovery_document().busy && s.capture_session().is_ok());

        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.7, 0.3, 1.] }).unwrap();
        s.pen(pen(&s, 40, PenPhase::Down, [180., 180.], 300_000_000));
        s.frame(300_000_000, 300_000_000).unwrap();
        s.frame(900_000_000, 900_000_000).unwrap();
        assert_eq!(path_count(&s), 4);
        assert!(s.region_tools.publishing_edit());
        assert!(!s.region_tools.busy());
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        s.pen(pen(&s, 41, PenPhase::Up, [180., 180.], 910_000_000));
        s.frame(920_000_000, 920_000_000).unwrap();
        assert_eq!(path_count(&s), 3);
        assert!(!s.recovery_document().busy && s.capture_session().is_ok());

        layer(&mut s, LayerAction::VisibilitySweep { phase: ContactPhase::Down, id: Some(vtok), value: false });
        assert!(!s.engine.document().effective_visibility(vlayer));
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        layer(&mut s, LayerAction::VisibilitySweep { phase: ContactPhase::Cancel, id: None, value: false });
        assert!(s.engine.document().effective_visibility(vlayer));
        assert!(!s.recovery_document().busy && s.capture_session().is_ok());

        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Down, action: Box::new(EffectAction::LayerOpacity { layer: vtok, opacity: 0.4 }) } }).unwrap();
        assert!(s.effect_gesture.is_some());
        assert!(s.recovery_document().busy && s.capture_session().is_err());
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Cancel, action: Box::new(EffectAction::LayerOpacity { layer: vtok, opacity: 0.4 }) } }).unwrap();
        assert!(!s.recovery_document().busy && s.capture_session().is_ok());
    }

    #[test]
    fn startup_drawing_saved_for_away_reopen_ticket_and_apply_opened_file_follow_rules() {
        let mut s = session(Platform::Gtk);
        s.mark_startup_drawing();
        s.frame(0, 0).unwrap();
        assert!(s.is_startup_drawing());
        assert!(s.saved_for_away().is_none());

        layer(&mut s, LayerAction::New { group: false, clipped: false });
        s.frame(1, 1).unwrap();
        assert!(!s.is_startup_drawing());
        assert!(s.saved_for_away().is_none());

        save(&mut s, true);
        assert!(!s.is_startup_drawing());
        let expected_fp = s.destination_fingerprint().cloned().unwrap();
        assert_eq!(s.saved_for_away(), Some(expected_fp.clone()));

        let mut saved_blank = session(Platform::Gtk);
        saved_blank.mark_startup_drawing();
        saved_blank.frame(0, 0).unwrap();
        assert!(saved_blank.is_startup_drawing());
        save(&mut saved_blank, true);
        assert!(!saved_blank.is_startup_drawing());
        assert!(saved_blank.saved_for_away().is_none());

        let mut restore = checkpoint(&s).load();
        let new_loc = DocumentLocation { uri: "file:///tmp/renamed.capy".into(), name: "Renamed.capy".into() };
        let new_origin = DocumentOrigin::Gallery { folder: crate::gallery::FolderId("default".into()), entry: crate::gallery::GalleryEntryId("Renamed.capy".into()) };
        restore.apply_opened_file(expected_fp.clone(), Some(new_loc.clone()), new_origin.clone(), None).unwrap();
        assert_eq!(restore.state.location, Some(new_loc.clone()));
        assert_eq!(restore.state.gallery, Some(new_origin.clone()));
        assert_eq!(restore.state.destination, Some(expected_fp.clone()));
        assert!(!restore.state.unpublished);
        assert_eq!(restore.state.saved_rasters, None);
        let mut adopted = UiSession::from_project(Recorder::default(), restore.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();
        adopted.frame(0, 0).unwrap();
        adopted.restore_session(restore, false, false).unwrap();
        assert!(!adopted.state.document_file.modified);
        assert!(adopted.engine.can_undo());

        let staged_empty = SessionManifest::default().stage(vec![SessionDrawing { id: 4, key: "a".into() }], 0).unwrap();
        assert_eq!(staged_empty.active, 4);

        let mut recovery = SessionRecovery::claim(SessionManifest::default(), BTreeMap::new(), None).unwrap();
        let (ticket, list) = recovery.begin_reopen("kept-a").unwrap();
        assert_eq!(list.drawings.len(), 1);
        assert_eq!(list.active, list.drawings[0].id);
        assert_eq!(list.restoring.len(), 1);
        let cleared = recovery.end_unsaved(&ticket).unwrap();
        assert!(cleared.drawings.is_empty());
        assert!(cleared.restoring.is_empty());
        let (ticket2, _) = recovery.begin_reopen("kept-a").unwrap();
        let finished = recovery.end(&ticket2, Ok(7)).unwrap();
        assert_eq!(finished.drawings, vec![SessionDrawing { id: 7, key: "kept-a".into() }]);
        assert!(finished.restoring.is_empty());
    }

    #[test]
    fn rev8_independent_tickets_and_harbor_takes_x_id_while_x_waits() {
        let initial = SessionManifest::default()
            .reconcile(
                vec![
                    SessionDrawing { id: 1, key: "x".into() },
                    SessionDrawing { id: 2, key: "y".into() },
                ],
                1,
                false,
            )
            .unwrap();
        let mut recovery = SessionRecovery::claim(initial, BTreeMap::new(), None).unwrap();
        let (ticket_x, _) = recovery.begin("x").unwrap();
        let (ticket_h, after_h) = recovery.begin_reopen("harbor").unwrap();
        assert_eq!(after_h.restoring.len(), 2);

        let crashed = after_h.recover_interrupted().unwrap();
        assert_eq!(crashed.blocked.len(), 2, "crash with two open attempts blocks both");

        let (ticket_h2, after_h2) = recovery.begin_reopen("harbor-2").unwrap();
        assert_eq!(after_h2.restoring.len(), 3);
        assert_eq!(
            recovery.next(&[]),
            RecoveryStep::Attempt(SessionDrawing { id: 2, key: "y".into() }),
            "next skips open attempts without Busy"
        );

        let after_harbor = recovery.end(&ticket_h, Ok(1)).unwrap();
        assert!(after_harbor.drawings.contains(&SessionDrawing { id: 1, key: "harbor".into() }));
        assert_eq!(after_harbor.restoring.len(), 2);

        let after_x = recovery.end(&ticket_x, Ok(2)).unwrap();
        assert!(after_x.drawings.contains(&SessionDrawing { id: 1, key: "harbor".into() }));
        assert!(after_x.drawings.contains(&SessionDrawing { id: 2, key: "x".into() }));
        assert_eq!(after_x.restoring.len(), 1);

        let after_cancel = recovery.end_unsaved(&ticket_h2).unwrap();
        assert!(after_cancel.restoring.is_empty());
        assert!(!after_cancel.drawings.iter().any(|d| d.key == "harbor-2"));
    }

    #[test]
    fn rev12_apply_opened_file_drops_saved_view_guides_and_last_export() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        s.frame(1, 1).unwrap();
        save(&mut s, true);
        let expected_fp = s.destination_fingerprint().cloned().unwrap();
        for cmd in [CommandId::ZoomIn, CommandId::ZoomIn, CommandId::RotateRight, CommandId::FlipHorizontal, CommandId::SnapRulers, CommandId::ShowRulers] {
            invoke(&mut s, cmd);
        }
        s.rulers.choice = super::rulers::GuideChoice::None;
        let remembered = ExportRepeat {
            recipe: ExportRecipe::web_share(),
            location: DocumentLocation { uri: "private:export.png".into(), name: "Export.png".into() },
            psd_report: None,
        };
        s.files.last_export = Some(remembered.clone());
        s.frame(2, 2).unwrap();
        assert!(s.state.camera.rotation != 0.0 && s.state.camera.flipped[0]);
        assert!(!s.rulers.visible && !s.rulers.snapping);

        let saved = checkpoint(&s);
        let crashed = restore(&saved, true);
        assert!(crashed.state.camera.rotation != 0.0 && crashed.state.camera.flipped[0]);
        assert!(!crashed.initial_fit && crashed.restored_view.is_some());
        assert!(!crashed.rulers.visible && !crashed.rulers.snapping && matches!(crashed.rulers.choice, super::rulers::GuideChoice::None));
        assert_eq!(crashed.files.last_export, Some(remembered));
        assert_eq!(crashed.state.document_file.export_uri.as_deref(), Some("private:export.png"));

        let mut reopen = saved.load();
        let new_loc = DocumentLocation { uri: "file:///tmp/reopened.capy".into(), name: "Reopened.capy".into() };
        let new_origin = DocumentOrigin::Gallery { folder: crate::gallery::FolderId("default".into()), entry: crate::gallery::GalleryEntryId("Reopened.capy".into()) };
        reopen.apply_opened_file(expected_fp.clone(), Some(new_loc), new_origin, None).unwrap();
        let mut adopted = UiSession::from_project(Recorder::default(), reopen.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();
        adopted.frame(0, 0).unwrap();
        let expected_cam = adopted.state.camera.opening(adopted.engine.document().composition().size, adopted.state.camera.fit);
        adopted.restore_session(reopen, false, false).unwrap();
        assert_eq!(adopted.state.camera.rotation, 0.0);
        assert_eq!(adopted.state.camera.flipped, [false, false]);
        assert!((adopted.state.camera.zoom - expected_cam.zoom).abs() <= 1e-5 * expected_cam.zoom.max(1.0));
        assert!(adopted.initial_fit && adopted.restored_view.is_none());
        assert!(adopted.rulers.visible && adopted.rulers.snapping && matches!(adopted.rulers.choice, super::rulers::GuideChoice::Auto));
        assert!(adopted.files.last_export.is_none() && adopted.state.document_file.export_uri.is_none());
        assert!(!adopted.state.document_file.modified && adopted.engine.can_undo());
    }

    #[test]
    fn undo_findings_reopen_clears_mask_inspection_and_paints_layer() {
        use crate::session::test_support::pen_at;
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let paint_occ = s.engine.document().working.occurrence.unwrap();
        let SourceTarget::Paint(paint_h) = s.engine.document().scene().source_target(paint_occ).unwrap() else { panic!() };
        layer(&mut s, LayerAction::AddMask { id: crate::session::occurrence_token(paint_occ), replace: false });
        s.frame(1, 1).unwrap();
        let mask_h = s.engine.document().scene().mask(paint_occ).unwrap().0.source;
        save(&mut s, true);
        let expected_fp = s.destination_fingerprint().cloned().unwrap();
        layer(&mut s, LayerAction::ShowMask { id: crate::session::occurrence_token(paint_occ), value: true });
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().working.inspect_mask, Some(paint_occ));
        assert_eq!(s.engine.document().working.target, Some(SourceTarget::Coverage(mask_h)));
        assert!(!s.state.document_file.modified);

        let saved = checkpoint(&s);
        let crashed = restore(&saved, true);
        assert_eq!(crashed.engine.document().working.inspect_mask, Some(paint_occ));
        assert_eq!(crashed.engine.document().working.target, Some(SourceTarget::Coverage(mask_h)));

        let mut reopen = saved.load();
        let loc = DocumentLocation { uri: "file:///tmp/mask.capy".into(), name: "Mask.capy".into() };
        reopen.apply_opened_file(expected_fp.clone(), Some(loc), DocumentOrigin::External, None).unwrap();
        let mut adopted = crate::session::test_support::launched(
            UiSession::from_project(Recorder::default(), reopen.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap(),
        );
        adopted.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        adopted.frame(0, 0).unwrap();
        adopted.restore_session(reopen, false, false).unwrap();
        assert_eq!(adopted.engine.document().working.inspect_mask, None);
        assert_eq!(adopted.engine.document().working.target, Some(SourceTarget::Paint(paint_h)));

        let paint_before = adopted.engine.document().artwork.paint.get(paint_h).unwrap().raster.identity();
        let mask_before = adopted.engine.document().artwork.coverage.get(mask_h).unwrap().raster.identity();
        pen_at(&mut adopted, 1, layer_engine::PenPhase::Down, [100., 100.]);
        pen_at(&mut adopted, 2, layer_engine::PenPhase::Move, [140., 120.]);
        pen_at(&mut adopted, 3, layer_engine::PenPhase::Up, [140., 120.]);
        adopted.frame(10, 10).unwrap();
        assert_ne!(adopted.engine.document().artwork.paint.get(paint_h).unwrap().raster.identity(), paint_before);
        assert_eq!(adopted.engine.document().artwork.coverage.get(mask_h).unwrap().raster.identity(), mask_before);
        assert!(adopted.engine.can_undo());
        invoke(&mut adopted, CommandId::Undo);
        adopted.frame(11, 11).unwrap();
        assert_eq!(adopted.engine.document().artwork.paint.get(paint_h).unwrap().raster.identity(), paint_before);
        assert!(adopted.engine.can_undo());
        invoke(&mut adopted, CommandId::Undo);
        adopted.frame(12, 12).unwrap();
        assert!(adopted.engine.document().scene().mask(paint_occ).is_none());
    }

    #[test]
    fn undo_findings_reopen_working_state_matches_plain_opening_field_by_field() {
        use crate::session::test_support::{package_bytes, rectangle};
        use layer_core::{SelectionMaskProperties, WorkingState};
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let lower_paint = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::AddMask { id: crate::session::occurrence_token(lower_paint), replace: false });
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        invoke(&mut s, CommandId::NewSelectionLayer);
        let sel_occ = s.engine.document().working.occurrence.unwrap();
        let layer_core::OccurrenceContent::Selection(sel_h) = s.engine.document().scene().occurrence(sel_occ).unwrap().content else { panic!() };
        s.frame(1, 1).unwrap();
        save(&mut s, true);
        let expected_fp = s.destination_fingerprint().cloned().unwrap();

        let bytes = package_bytes(&s.capture_artwork().unwrap());
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
            layer_core::package::codec::open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap()
        else { panic!() };
        let plain_doc = Document::from_artwork(artwork).unwrap();
        let plain = UiSession::from_project(Recorder::default(), plain_doc, crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();

        layer(&mut s, LayerAction::ShowMask { id: crate::session::occurrence_token(lower_paint), value: true });
        let mut dirty = s.engine.document().working.clone();
        dirty.layer_selection = [lower_paint, sel_occ].into();
        dirty.layer_anchor = Some(sel_occ);
        dirty.selection_overlays.visibility.insert(sel_occ, false);
        dirty.selection_overlays.properties.insert(sel_h, SelectionMaskProperties { opacity: 0.35, ..Default::default() });
        s.layer_edit(layer_core::Edit::Working(dirty)).unwrap();
        s.frame(2, 2).unwrap();

        let mut reopen = checkpoint(&s).load();
        let loc = DocumentLocation { uri: "file:///tmp/plain.capy".into(), name: "Plain.capy".into() };
        reopen.apply_opened_file(expected_fp.clone(), Some(loc.clone()), DocumentOrigin::External, None).unwrap();
        let mut hit = UiSession::from_project(Recorder::default(), reopen.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();
        hit.frame(0, 0).unwrap();
        hit.restore_session(reopen, false, false).unwrap();

        let occ_id = |doc: &Document, h: Option<layer_core::OccurrenceHandle>| h.and_then(|h| doc.artwork.occurrences.id(h));
        let occ_ids = |doc: &Document, set: &std::collections::BTreeSet<layer_core::OccurrenceHandle>| {
            set.iter().filter_map(|&h| doc.artwork.occurrences.id(h)).collect::<std::collections::BTreeSet<_>>()
        };
        let target_id = |doc: &Document, t: Option<SourceTarget>| t.map(|t| match t {
            SourceTarget::Paint(h) => (0u8, doc.artwork.paint.id(h)),
            SourceTarget::Coverage(h) => (1u8, doc.artwork.coverage.id(h)),
            SourceTarget::Selection(h) => (2u8, doc.artwork.selections.id(h)),
        });

        let hit_doc = hit.engine.document();
        let plain_doc = plain.engine.document();
        let WorkingState {
            generation: hit_gen,
            selection: hit_sel,
            selection_overlays: hit_ov,
            layer_selection: hit_ls,
            layer_anchor: hit_la,
            solo_visibility: hit_solo,
            occurrence: hit_occ,
            target: hit_tgt,
            inspect_mask: hit_im,
            view_origin: hit_vo,
            vector_items: hit_vi,
        } = &hit_doc.working;
        let WorkingState {
            generation: plain_gen,
            selection: plain_sel,
            selection_overlays: plain_ov,
            layer_selection: plain_ls,
            layer_anchor: plain_la,
            solo_visibility: plain_solo,
            occurrence: plain_occ,
            target: plain_tgt,
            inspect_mask: plain_im,
            view_origin: plain_vo,
            vector_items: plain_vi,
        } = &plain_doc.working;
        assert!(*hit_gen >= *plain_gen);
        assert_eq!(hit_sel, plain_sel);
        assert_eq!(hit_ov, plain_ov);
        assert_eq!(occ_ids(hit_doc, hit_ls), occ_ids(plain_doc, plain_ls));
        assert_eq!(occ_id(hit_doc, *hit_la), occ_id(plain_doc, *plain_la));
        assert_eq!(hit_solo, plain_solo);
        assert_eq!(occ_id(hit_doc, *hit_occ), occ_id(plain_doc, *plain_occ));
        assert_eq!(target_id(hit_doc, *hit_tgt), target_id(plain_doc, *plain_tgt));
        assert_eq!(occ_id(hit_doc, *hit_im), occ_id(plain_doc, *plain_im));
        assert_eq!(hit_vo, plain_vo);
        assert_eq!(hit_vi, plain_vi);

        let mut with_steps = s.engine.document().working.clone();
        with_steps.selection = Some(rectangle([4., 4., 20., 20.]));
        with_steps.view_origin = [16, -8];
        s.layer_edit(layer_core::Edit::Working(with_steps)).unwrap();
        s.frame(3, 3).unwrap();
        let mut reopen2 = checkpoint(&s).load();
        reopen2.apply_opened_file(expected_fp.clone(), Some(loc), DocumentOrigin::External, None).unwrap();
        let mut hit2 = UiSession::from_project(Recorder::default(), reopen2.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();
        hit2.frame(0, 0).unwrap();
        hit2.restore_session(reopen2, false, false).unwrap();
        assert_eq!(hit2.engine.document().working.selection, Some(rectangle([4., 4., 20., 20.])));
        assert_eq!(hit2.engine.document().working.view_origin, [16, -8]);
        assert_eq!(hit2.engine.document().working.inspect_mask, None);
        assert_eq!(hit2.engine.document().working.selection_overlays, Default::default());
        assert_eq!(occ_id(hit2.engine.document(), hit2.engine.document().working.occurrence), occ_id(plain_doc, *plain_occ));
    }

    #[test]
    fn undo_findings_reopen_with_solo_keeps_hidden_saved_selection_through_undo_redo() {
        use layer_core::SelectionMaskProperties;
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let paint = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::NewSelectionLayer);
        let sel_occ = s.engine.document().working.occurrence.unwrap();
        let layer_core::OccurrenceContent::Selection(sel_h) = s.engine.document().scene().occurrence(sel_occ).unwrap().content else { panic!() };
        assert!(s.engine.document().effective_visibility(sel_occ));
        layer(&mut s, LayerAction::Select { id: crate::session::occurrence_token(paint), mask: false });
        layer(&mut s, LayerAction::Visibility { id: crate::session::occurrence_token(sel_occ), value: true });
        assert!(s.engine.document().effective_visibility(sel_occ));
        layer(&mut s, LayerAction::SoloSelected);
        s.frame(1, 1).unwrap();
        assert!(s.engine.document().working.solo_visibility.is_some());
        assert!(!s.engine.document().effective_visibility(sel_occ));
        let mut props = s.engine.document().working.clone();
        props.selection_overlays.properties.insert(sel_h, SelectionMaskProperties { opacity: 0.4, ..Default::default() });
        s.layer_edit(layer_core::Edit::Working(props)).unwrap();
        save(&mut s, true);
        let expected_fp = s.destination_fingerprint().cloned().unwrap();

        let mut reopen = checkpoint(&s).load();
        let loc = DocumentLocation { uri: "file:///tmp/solo.capy".into(), name: "Solo.capy".into() };
        reopen.apply_opened_file(expected_fp.clone(), Some(loc), DocumentOrigin::External, None).unwrap();
        let mut adopted = crate::session::test_support::launched(
            UiSession::from_project(Recorder::default(), reopen.document().clone(), crate::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap(),
        );
        adopted.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        adopted.frame(0, 0).unwrap();
        adopted.restore_session(reopen, false, false).unwrap();

        assert!(adopted.engine.document().working.solo_visibility.is_some());
        assert!(!adopted.engine.document().effective_visibility(sel_occ));
        assert!(adopted.engine.document().working.selection_overlays.properties.is_empty());

        invoke(&mut adopted, CommandId::Undo);
        adopted.frame(2, 2).unwrap();
        assert!(adopted.engine.document().working.solo_visibility.is_none());
        assert!(adopted.engine.document().effective_visibility(sel_occ));

        invoke(&mut adopted, CommandId::Redo);
        adopted.frame(3, 3).unwrap();
        assert!(adopted.engine.document().working.solo_visibility.is_some());
        assert!(!adopted.engine.document().effective_visibility(sel_occ));
    }

    #[test]
    fn destination_doubt_keeps_reason_and_target_across_restart_and_ignores_foreign_target() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        s.frame(1, 1).unwrap();
        save(&mut s, true);
        let bound = s.bound_target().unwrap();
        let bound_loc = s.state.document_file.location.clone().unwrap();
        let baseline = s.destination_fingerprint().cloned().unwrap();
        let foreign_loc = DocumentLocation { uri: "private:other.capy".into(), name: "Other.capy".into() };
        let foreign_fp = DestinationFingerprint::read(&b"foreign write"[..]).unwrap();

        invoke(&mut s, CommandId::SaveDocumentAs);
        let req = s.state.requests.last().unwrap().id;
        s.capture_project_save(req).unwrap();
        s.complete_save(req, Some(crate::Place::Outside(foreign_loc)), crate::FileOutcome::Unverified(vec![foreign_fp]), None).unwrap();
        assert!(!s.state.document_file.modified);
        assert_eq!(s.destination_doubt(), None);
        assert_eq!(s.known_destination_fingerprints(), vec![baseline.clone()]);

        let attempt_fp = DestinationFingerprint::read(&b"attempted write"[..]).unwrap();
        invoke(&mut s, CommandId::SaveDocumentAs);
        let req = s.state.requests.last().unwrap().id;
        s.capture_project_save(req).unwrap();
        s.complete_save(req, Some(crate::Place::Outside(bound_loc)), crate::FileOutcome::Unverified(vec![attempt_fp.clone()]), None).unwrap();
        assert!(s.state.document_file.modified);
        assert_eq!(s.known_destination_fingerprints(), vec![baseline.clone(), attempt_fp.clone()]);

        let cap = s.capture_session().unwrap();
        let json = serde_json::to_value(&cap.state).unwrap();
        assert_eq!(json["unpublished"], serde_json::json!(true));
        let restored = restore(&checkpoint(&s), false);
        assert!(restored.state.document_file.modified);
        assert_eq!(
            restored.destination_doubt(),
            Some(crate::DestinationDoubt { target: bound, reason: crate::DoubtReason::Unverified { written: vec![attempt_fp.clone()] } })
        );
        assert_eq!(restored.known_destination_fingerprints(), vec![baseline.clone(), attempt_fp]);

        let mut corrupt = cap.state.clone();
        let mut corrupt_json = serde_json::to_value(&corrupt).unwrap();
        corrupt_json["doubt"] = serde_json::json!({ "kind": "broken" });
        corrupt = serde_json::from_value(corrupt_json).unwrap();
        assert_eq!(corrupt.doubt, None);
        assert!(corrupt.unpublished);

        let orig_ref = crate::GalleryRef { folder: crate::FolderId::primary(), entry: crate::GalleryEntryId::new("Art.capy").unwrap() };
        let orig_place = crate::Place::Gallery { reference: orig_ref.clone(), path: None };
        let mut g = UiSession::from_project(
            Recorder::default(),
            s.engine.document().clone(),
            crate::BeginSource::Bound { place: orig_place.clone(), fingerprint: baseline.clone() },
            [500, 400],
            Platform::Gtk,
        ).unwrap();
        g.frame(0, 0).unwrap();
        assert_eq!(g.destination_doubt(), None);
        let gal_target = crate::DoubtTarget::Gallery(orig_ref.clone());
        g.answer_file(Some(orig_place.clone()), crate::FileOutcome::Gone).unwrap();
        assert!(g.state.document_file.modified);
        assert_eq!(g.known_destination_fingerprints(), vec![baseline]);

        let restored_gone = restore(&checkpoint(&g), false);
        assert!(restored_gone.state.document_file.modified);
        assert_eq!(
            restored_gone.destination_doubt(),
            Some(crate::DestinationDoubt { target: gal_target, reason: crate::DoubtReason::Gone })
        );

        let moved_entry = crate::GalleryEntryId::new("Moved.capy").unwrap();
        let moved_place = crate::Place::Gallery { reference: crate::GalleryRef { folder: orig_ref.folder.clone(), entry: moved_entry.clone() }, path: None };
        g.answer_file(Some(orig_place), crate::FileOutcome::MovedTo(moved_place)).unwrap();
        assert_eq!(
            g.destination_doubt(),
            Some(crate::DestinationDoubt {
                target: crate::DoubtTarget::Gallery(crate::GalleryRef { folder: orig_ref.folder, entry: moved_entry }),
                reason: crate::DoubtReason::Gone,
            })
        );
        let copy = checkpoint(&g).load().into_copy(&Localizer::shared(UiLanguage::English));
        assert_eq!(copy.state.doubt, None);
    }

    #[test]
    fn restored_foreign_doubt_is_dropped_and_keeps_drawing_unsaved_without_replace_permission() {
        let baseline = DestinationFingerprint::read(&b"saved master"[..]).unwrap();
        let ref_x = crate::GalleryRef { folder: crate::FolderId::primary(), entry: crate::GalleryEntryId::new("X.capy").unwrap() };
        let ref_y = crate::GalleryRef { folder: crate::FolderId::primary(), entry: crate::GalleryEntryId::new("Y.capy").unwrap() };
        let place_x = crate::Place::Gallery { reference: ref_x.clone(), path: None };
        let place_y = crate::Place::Gallery { reference: ref_y.clone(), path: None };
        let mut s = UiSession::from_project(
            Recorder::default(),
            session(Platform::Gtk).engine.document().clone(),
            crate::BeginSource::Bound { place: place_x.clone(), fingerprint: baseline.clone() },
            [500, 400],
            Platform::Gtk,
        ).unwrap();
        s.frame(0, 0).unwrap();

        let attempt_b = DestinationFingerprint::read(&b"foreign attempt B"[..]).unwrap();
        let mut capture = s.capture_session().unwrap();
        capture.state.unpublished = false;
        capture.state.doubt = Some(crate::DestinationDoubt {
            target: crate::DoubtTarget::Gallery(ref_y),
            reason: crate::DoubtReason::Unverified { written: vec![attempt_b.clone()] },
        });
        let store = StoredSession::capture(&capture, &AtomicBool::new(false)).unwrap();

        let mut restored = restore(&store, false);
        assert_eq!(restored.destination_doubt(), None);
        assert!(restored.state.document_file.modified);
        assert!(restored.known_destination_fingerprints().is_empty());

        restored.answer_file(Some(place_x), crate::FileOutcome::MovedTo(place_y)).unwrap();
        assert_eq!(restored.destination_doubt(), None);
        assert!(restored.state.document_file.modified);
        assert!(restored.known_destination_fingerprints().is_empty());

        let mut ext = session(Platform::Gtk);
        ext.frame(0, 0).unwrap();
        layer(&mut ext, LayerAction::New { group: false, clipped: false });
        ext.frame(1, 1).unwrap();
        save(&mut ext, true);
        let mut ext_capture = ext.capture_session().unwrap();
        ext_capture.state.unpublished = false;
        ext_capture.state.doubt = Some(crate::DestinationDoubt {
            target: crate::DoubtTarget::Location {
                location: DocumentLocation { uri: "private:other.capy".into(), name: "Other.capy".into() },
            },
            reason: crate::DoubtReason::Unverified { written: vec![attempt_b] },
        });
        let ext_store = StoredSession::capture(&ext_capture, &AtomicBool::new(false)).unwrap();
        let ext_restored = restore(&ext_store, false);
        assert_eq!(ext_restored.destination_doubt(), None);
        assert!(ext_restored.state.document_file.modified);
        assert!(ext_restored.known_destination_fingerprints().is_empty());
    }

    #[test]
    fn cancel_unfinished_clears_held_contacts_and_keeps_ordered_work() {
        let mut s = session(Platform::Gtk);
        let fonts = Arc::new(crate::font_files::LibraryFonts::new(crate::fonts::tests::MENU_FONT_FILE));
        s.install_text_layout(&(Arc::new(crate::Typesetter::new(fonts)) as Arc<dyn crate::TextLayout>));
        s.frame(0, 0).unwrap();
        let before = s.engine.checkpoint();
        s.dispatch(UiAction::Invoke { command: CommandId::NewText }).unwrap();
        s.dispatch(UiAction::Text { action: crate::TextAction::Write { write: crate::TextWrite::text("Hi") } }).unwrap();
        while let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
        s.frame(1, 1).unwrap();
        let id = s.typing.visit_id().unwrap();
        assert!(s.text_pinch_begin(id, false));
        assert!(s.require_session_capture().is_err(), "text pinch blocks capture");
        s.cancel_unfinished().unwrap();
        assert!(s.require_session_capture().is_ok(), "cancel_unfinished clears text pinch");
        assert_ne!(s.engine.checkpoint(), before, "typed words are kept");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let obj = s.engine.document().scene().vector_layer(vlayer).unwrap().clone();
        s.vector_taps.provisional_anchor = Some((vlayer, obj.clone(), obj.clone()));
        assert!(s.require_session_capture().is_err(), "provisional anchor blocks capture");
        s.cancel_unfinished().unwrap();
        assert!(s.require_session_capture().is_ok(), "cancel_unfinished clears provisional anchor");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Effect { action: crate::EffectAction::Insert { effect: "levels".into() } }).unwrap();
        s.frame(1, 1).unwrap();
        let lv = crate::occurrence_token(s.engine.document().working.occurrence.unwrap());
        let ep = s.state.layer_properties.epoch;
        s.dispatch(UiAction::Effect { action: crate::EffectAction::AutoLevels { layer: lv, epoch: ep } }).unwrap();
        assert!(s.require_session_capture().is_err(), "auto levels blocks capture");
        s.cancel_unfinished().unwrap();
        assert!(s.require_session_capture().is_err(), "cancel_unfinished keeps ordered auto levels");
    }

    #[test]
    fn blur_keeps_ordered_transform_apply_and_tapped_fill() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        let stroke = |s: &mut UiSession<Recorder>| {
            for (phase, pos, t) in [(PenPhase::Down, [40., 40.], 1_000_000), (PenPhase::Move, [80., 40.], 2_000_000), (PenPhase::Up, [80., 40.], 3_000_000)] {
                s.pen(PenEvent {
                    device_id: 1, sequence: 1, timestamp_ns: t, view_revision: s.state.camera.revision,
                    surface_position: layer_core::Point { x: pos[0], y: pos[1] }, pressure: 1., tilt_radians: [0.; 2],
                    twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                });
            }
            s.frame(10_000_000, 10_000_000).unwrap();
        };
        stroke(&mut s);
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
        s.frame(20_000_000, 20_000_000).unwrap();
        if s.content_bounds.busy() {
            s.engine.backend_mut().bounds_reply = Some(Ok(
                layer_core::Rect { min: layer_core::Point { x: 0., y: 0. }, max: layer_core::Point { x: 64., y: 64. } },
            ));
            s.frame(30_000_000, 30_000_000).unwrap();
        }
        s.dispatch(UiAction::Invoke { command: CommandId::TransformRotateRight }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(s.content_bounds.baking(), "transform bake under way");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.content_bounds.baking() && s.operation.active(), "Blur keeps an applied transform bake");
        let plan = match s.engine.backend().snapshot_requests.last().unwrap() {
            layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
            other => panic!("expected TransformPixels, got {other:?}"),
        };
        s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(plan.output)));
        s.frame(50_000_000, 50_000_000).unwrap();
        assert!(!s.operation.active() && s.engine.undo_len() == steps + 1, "applied transform commits after Blur");

        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        let steps = s.engine.undo_len();
        let tap = |s: &mut UiSession<Recorder>, seq, phase, t| {
            s.pen(PenEvent {
                device_id: 1, sequence: seq, timestamp_ns: t, view_revision: s.state.camera.revision,
                surface_position: layer_core::Point { x: 400., y: 300. }, pressure: 1., tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Mouse, flags: layer_engine::SampleFlags::PRIMARY,
            });
        };
        tap(&mut s, 1, PenPhase::Down, 1_000_000);
        tap(&mut s, 1, PenPhase::Up, 2_000_000);
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(s.region_tools.publishing_edit() && !s.region_tools.has_live_contact(), "tapped fill waiting for region");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.region_tools.publishing_edit(), "Blur keeps a tapped and released fill");
        let req = s.renderer_mut().region_requests.last().unwrap().clone();
        let pixels = Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff0000ff]).unwrap());
        s.renderer_mut().region_reply = Some(layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id: req.request_id, pixels: pixels.clone(),
        });
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.engine.undo_len() == steps + 1, "tapped fill commits after Blur");

        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        tap(&mut s, 2, PenPhase::Down, 30_000_000);
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(s.region_tools.has_live_contact(), "held fill has live contact");
        s.input(UiInput::Blur).unwrap();
        assert!(!s.owes_edit() && !s.region_tools.publishing_edit(), "Blur cancels a fill still held down");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        stroke(&mut s);
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Invoke { command: CommandId::ConvertToObject }).unwrap();
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.conversion_busy(), "conversion under way");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.conversion_busy(), "Blur keeps an ordered conversion");
        let img = layer_core::color::source::rgba8_source([4, 3], |_, _| [200, 10, 10, 255]);
        s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::Image(Some((img, [0, 0])))));
        s.frame(30_000_000, 30_000_000).unwrap();
        assert!(!s.conversion_busy() && s.engine.undo_len() == steps + 1, "conversion commits after Blur");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Effect { action: crate::EffectAction::Insert { effect: "levels".into() } }).unwrap();
        s.reveal_panel(crate::Panel::Properties).unwrap();
        s.frame(10_000_000, 10_000_000).unwrap();
        let steps = s.engine.undo_len();
        let lv = crate::occurrence_token(s.engine.document().working.occurrence.unwrap());
        let ep = s.state.layer_properties.epoch;
        s.dispatch(UiAction::Effect { action: crate::EffectAction::AutoLevels { layer: lv, epoch: ep } }).unwrap();
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.auto_levels.is_some(), "auto levels under way");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.auto_levels.is_some(), "Blur keeps ordered Auto Levels");
        let mut bins = std::array::from_fn(|_| vec![0; 4096]);
        for ch in &mut bins { ch[1024] = 500; ch[3072] = 500; }
        let stats = layer_core::levels::LevelsStatistics { minimum: [0.; 3], maximum: [1.; 3], bins, pixels: 1000 };
        s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::LevelsStatistics(stats)));
        s.frame(30_000_000, 30_000_000).unwrap();
        assert!(s.auto_levels.is_none() && s.engine.undo_len() == steps + 1, "Auto Levels commits after Blur");

        let mut s = session(Platform::Gtk);
        let fonts = Arc::new(crate::font_files::LibraryFonts::new(crate::fonts::tests::MENU_FONT_FILE));
        s.install_text_layout(&(Arc::new(crate::Typesetter::new(fonts.clone())) as Arc<dyn crate::TextLayout>));
        let lay_out = |s: &mut UiSession<Recorder>| {
            while let Some(job) = s.take_text_layout() {
                let reply = job.run();
                let waits = reply.waits_for_fonts();
                s.finish_text_layout(reply).unwrap();
                if waits { crate::fonts::tests::fetch_all(&fonts); s.fonts_arrived(); }
            }
        };
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::NewText }).unwrap();
        lay_out(&mut s);
        s.dispatch(UiAction::Text { action: crate::TextAction::Write { write: crate::TextWrite::text("Hi") } }).unwrap();
        lay_out(&mut s);
        s.dispatch(UiAction::Text { action: crate::TextAction::Done }).unwrap();
        lay_out(&mut s);
        s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        s.frame(10_000_000, 10_000_000).unwrap();
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Invoke { command: CommandId::ConvertToPaths }).unwrap();
        let job = s.take_text_layout().expect("convert to paths job");
        assert!(s.typing.to_paths.is_some(), "convert to paths under way");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.typing.to_paths.is_some(), "Blur keeps ordered Convert to Paths");
        s.finish_text_layout(job.run()).unwrap();
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.typing.to_paths.is_none() && s.engine.undo_len() == steps + 1, "Convert to Paths commits after Blur");

        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::PaintUnfilled }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::SelectionEditing }).unwrap();
        let steps = s.engine.undo_len();
        for (phase, pos, t) in [(PenPhase::Down, [100., 100.], 1_000_000), (PenPhase::Move, [180., 100.], 2_000_000), (PenPhase::Up, [220., 120.], 3_000_000)] {
            s.pen(PenEvent {
                device_id: 1, sequence: 1, timestamp_ns: t, view_revision: s.state.camera.revision,
                surface_position: layer_core::Point { x: pos[0], y: pos[1] }, pressure: 1., tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
            });
        }
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(s.painted_selections.busy() && !s.painted_selections.has_contact(), "ended paint unfilled waiting for footprint");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.painted_selections.busy(), "Blur keeps ended paint unfilled footprint");
        let id = s.engine.backend().selection_updates.last().unwrap().id;
        s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: true, request_id: id, pixels: pixels.clone() });
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.region_tools.publishing_edit(), "paint unfilled waiting for region");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.region_tools.publishing_edit(), "Blur keeps paint unfilled region work");
        let req = s.renderer_mut().region_requests.last().unwrap().clone();
        s.renderer_mut().region_reply = Some(layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id: req.request_id, pixels: pixels.clone(),
        });
        s.frame(30_000_000, 30_000_000).unwrap();
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(s.engine.undo_len() == steps + 1, "ended paint unfilled commits after Blur");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::NewSelectionLayer }).unwrap();
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Tonal { action: crate::TonalAction::Preset { index: 0 } }).unwrap();
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(s.owes_edit(), "tonal preset on saved layer owes edit");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.tonal_tools.draft.is_some() && s.region_tools.requesting(), "Blur keeps tonal preset on saved layer");
        let req = s.renderer_mut().region_requests.last().unwrap().clone();
        s.renderer_mut().region_reply = Some(layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id: req.request_id, pixels: pixels.clone(),
        });
        s.frame(20_000_000, 20_000_000).unwrap();
        assert_eq!(s.engine.undo_len(), steps + 1, "tonal preset on saved layer commits after Blur");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::SaveSelectionLayer }).unwrap();
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Invoke { command: CommandId::GrowSelection }).unwrap();
        let id = s.state.layer_tools.selection_resize.as_ref().unwrap().id;
        s.frame(10_000_000, 10_000_000).unwrap();
        s.dispatch(UiAction::Selection { action: crate::SelectionAction::ApplyResize { id } }).unwrap();
        assert!(s.owes_edit(), "applied grow on saved layer owes edit");
        let cancels = s.renderer_mut().region_cancels;
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.renderer_mut().region_cancels == cancels, "Blur keeps applied grow on saved layer");
        let req = s.renderer_mut().region_requests.last().unwrap().clone();
        s.renderer_mut().region_reply = Some(layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id: req.request_id, pixels,
        });
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.selection_masks.refine.is_none() && s.engine.undo_len() == steps + 1, "applied grow on saved layer commits after Blur");

        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::SaveSelectionLayer }).unwrap();
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Invoke { command: CommandId::GrowSelection }).unwrap();
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(!s.owes_edit(), "unapplied grow preview does not owe edit");
        let cancels = s.renderer_mut().region_cancels;
        s.input(UiInput::Blur).unwrap();
        assert!(!s.owes_edit() && s.renderer_mut().region_cancels > cancels && s.engine.undo_len() == steps, "Blur abandons unapplied grow preview");

        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        let before_color = s.state.colors.definition();
        let picked_linear = [0.8_f32, 0.25, 0.15, 1.];
        let picked = layer_core::color::RgbColor::from_linear(s.engine.document().composition().color.space, picked_linear).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
        s.input(UiInput::Pointer { id: 9, phase: ContactPhase::Down, kind: PointerKind::Mouse, button: PointerButton::Primary, position: [400., 300.], time_ns: 1_000_000 }).unwrap();
        s.input(UiInput::Pointer { id: 9, phase: ContactPhase::Up, kind: PointerKind::Mouse, button: PointerButton::Primary, position: [400., 300.], time_ns: 2_000_000 }).unwrap();
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(s.eyedropper.picking.finishing && s.owes_edit(), "released eyedropper pick owes edit");
        s.input(UiInput::Blur).unwrap();
        assert!(s.owes_edit() && s.eyedropper.picking.finishing && s.eyedropper.busy(), "Blur keeps a released eyedropper pick");
        let req = *s.renderer_mut().sample_requests.last().unwrap();
        s.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: req.request_id, rgba: picked_linear, layer: None });
        s.frame(20_000_000, 20_000_000).unwrap();
        assert_ne!(s.state.colors.definition(), before_color);
        assert_eq!(s.state.colors.definition(), picked, "released eyedropper pick commits color after Blur");
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "eyedropper returns to previous tool");

        s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
        s.input(UiInput::Pointer { id: 10, phase: ContactPhase::Down, kind: PointerKind::Mouse, button: PointerButton::Primary, position: [400., 300.], time_ns: 30_000_000 }).unwrap();
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(!s.eyedropper.picking.finishing, "held eyedropper is not finishing");
        s.input(UiInput::Blur).unwrap();
        assert!(s.eyedropper.picking.previous.is_none() && s.layer_interaction.tool == LayerCanvasTool::Paint, "Blur cancels held eyedropper pick");
        let stale = *s.renderer_mut().sample_requests.last().unwrap();
        s.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: stale.request_id, rgba: [0.1, 0.9, 0.1, 1.], layer: None });
        s.frame(50_000_000, 50_000_000).unwrap();
        assert_eq!(s.state.colors.definition(), picked, "stale reply from cancelled held pick is ignored");
    }

    #[test]
    fn a_lifted_selection_stroke_behind_a_second_one_owes_edit_and_survives_blur_and_contact_cancel() {
        let first_pixels = Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff0000ff]).unwrap());
        let second_pixels = Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0x00ff00ff]).unwrap());
        let first_sel = layer_core::Selection::pixels(Arc::clone(&first_pixels));
        let second_sel = layer_core::Selection::pixels(Arc::clone(&second_pixels));
        for direct_cancel in [false, true] {
            let mut s = session(Platform::Gtk);
            s.set_viewport([800., 600.], [800, 600]).unwrap();
            s.frame(0, 0).unwrap();
            s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
            let steps = s.engine.undo_len();
            let pen = |s: &mut UiSession<Recorder>, phase, pos: [f32; 2], t| {
                s.pen(PenEvent {
                    device_id: 1, sequence: 1, timestamp_ns: t, view_revision: s.state.camera.revision,
                    surface_position: layer_core::Point { x: pos[0], y: pos[1] }, pressure: 1., tilt_radians: [0.; 2],
                    twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                });
            };
            pen(&mut s, PenPhase::Down, [120., 120.], 1_000_000);
            pen(&mut s, PenPhase::Move, [180., 120.], 2_000_000);
            pen(&mut s, PenPhase::Up, [200., 120.], 3_000_000);
            s.frame(10_000_000, 10_000_000).unwrap();
            assert!(s.owes_edit() && !s.painted_selections.has_contact());
            pen(&mut s, PenPhase::Down, [120., 220.], 11_000_000);
            pen(&mut s, PenPhase::Move, [180., 220.], 12_000_000);
            s.frame(20_000_000, 20_000_000).unwrap();
            assert!(s.painted_selections.has_contact(), "second stroke is live");
            assert!(s.owes_edit(), "lifted first stroke behind second stroke owes edit");
            if direct_cancel {
                assert!(s.cancel_layer_contact().unwrap(), "direct contact cancel drops only the live second stroke");
            } else {
                s.input(UiInput::Blur).unwrap();
            }
            assert!(!s.painted_selections.has_contact() && s.owes_edit(), "first stroke survives while second contact ends");
            let id1 = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).unwrap().id;
            s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: true, request_id: id1, pixels: Arc::clone(&first_pixels) });
            s.frame(30_000_000, 30_000_000).unwrap();
            assert_eq!(s.engine.undo_len(), steps + 1);
            assert_eq!(s.engine.document().working.selection.as_ref(), Some(&first_sel));
            if direct_cancel {
                assert!(!s.painted_selections.busy() && !s.owes_edit());
            } else {
                assert!(s.painted_selections.has_ended() && s.owes_edit());
                let id2 = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).unwrap().id;
                assert_ne!(id2, id1);
                s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: true, request_id: id2, pixels: Arc::clone(&second_pixels) });
                s.frame(40_000_000, 40_000_000).unwrap();
                assert!(!s.painted_selections.busy() && !s.owes_edit());
                assert_eq!(s.engine.undo_len(), steps + 2);
                assert_eq!(s.engine.document().working.selection.as_ref(), Some(&second_sel));
                invoke(&mut s, CommandId::Undo);
                assert_eq!(s.engine.document().working.selection.as_ref(), Some(&first_sel));
            }
        }
    }

    #[test]
    fn gallery_drawing_without_local_path_uses_one_document_name_for_card_notice_and_restore() {
        let en = Localizer::shared(UiLanguage::English);
        let mut s = session(Platform::Android);
        s.name_new_drawing("Untitled 3");
        let place = Place::Gallery {
            reference: crate::gallery::GalleryRef {
                folder: crate::gallery::FolderId::primary(),
                entry: crate::gallery::GalleryEntryId::new("Untitled 3.capy").unwrap(),
            },
            path: None,
        };
        let fp = DestinationFingerprint { bytes: 128, sha256: "a".repeat(64) };
        let req = s.request_save(false).map(|()| s.state.requests.last().unwrap().id).unwrap();
        let _ = s.capture_project_save(req).unwrap();
        s.complete_save(req, Some(place), FileOutcome::Verified(fp), None).unwrap();

        let captured = s.capture_session().unwrap();
        assert!(captured.state.location.is_none());
        assert!(captured.state.unsaved_name.is_none());
        assert!(captured.state.gallery.as_ref().is_some_and(DocumentOrigin::is_gallery));
        assert_eq!(s.state.document_file.name(), Some("Untitled 3"));
        assert_eq!(captured.state.name(), Some("Untitled 3"));
        assert_eq!(crate::document_name(captured.state.gallery.as_ref(), captured.state.location.as_ref(), captured.state.unsaved_name.as_deref()), Some("Untitled 3"));

        let restore = SessionRestore { editor: layer_core::Editor::new(s.engine.document().clone()), state: captured.state, view: None, last_export: None, adoption: None };
        assert_eq!(restore.into_copy(&en).state.unsaved_name.as_deref(), Some("Untitled 3 copy"));
    }

    #[test]
    fn move_layer_nudge_and_drag_guard_copy_and_restore_on_cancel_refusal_and_shutdown() {
        let to_surface = |s: &UiSession<Recorder>, p: layer_core::Point| crate::session::test_support::on_surface(s, p);
        let make_painted = || {
            let mut s = session(Platform::Gtk);
            s.set_viewport([800., 600.], [800, 600]).unwrap();
            s.frame(0, 0).unwrap();
            for (seq, phase, pt) in [(1, PenPhase::Down, [120., 120.]), (2, PenPhase::Move, [200., 120.]), (3, PenPhase::Up, [200., 120.])] {
                s.pen(PenEvent {
                    device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state.camera.revision,
                    surface_position: layer_core::Point { x: pt[0], y: pt[1] }, pressure: 1., tilt_radians: [0.; 2],
                    twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                });
            }
            s.frame(10_000_000, 10_000_000).unwrap();
            layer(&mut s, LayerAction::New { group: false, clipped: false });
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.can_undo() && s.engine.can_redo());
            invoke(&mut s, CommandId::Move);
            s
        };

        let mut s = make_painted();
        let before_art = s.engine.document().artwork.clone();
        let steps = s.engine.undo_len();
        assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
        assert!(s.operation.moving_layer());
        assert!(s.active_drafts().any(|d| d == ActiveDraft::MoveLayer));
        assert!(s.require_session_capture().is_err());
        assert!(!s.command(CommandId::SaveDocument).enabled);
        assert!(s.transform_nudge("escape", true, true, Modifiers::default()).unwrap());
        assert!(!s.operation.moving_layer());
        assert!(s.require_session_capture().is_ok());
        assert_eq!(s.engine.document().artwork, before_art);
        assert_eq!(s.engine.undo_len(), steps);
        assert!(s.engine.can_redo());

        assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
        assert!(s.transform_nudge("arrowright", false, true, Modifiers::default()).unwrap());
        assert!(!s.operation.moving_layer());
        assert!(s.require_session_capture().is_ok());
        assert_eq!(s.engine.undo_len(), steps + 1);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().artwork, before_art);

        for apply in [false, true] {
            let mut s = make_painted();
            let active = s.engine.document().working.occurrence.unwrap();
            let before_offset = s.engine.document().layer_offset(active);
            assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
            assert_ne!(s.engine.document().layer_offset(active), before_offset);
            let mut expected = s.engine.document().clone();
            let mut restored = expected.scene().occurrence(active).unwrap().clone();
            restored.offset = before_offset;
            expected.apply(layer_core::Edit::Occurrence(
                layer_core::RecordChange::replace(&expected.artwork.occurrences, active, Some(restored)).unwrap(),
            )).unwrap();
            let mut sib = expected.scene().occurrence(active).unwrap().clone();
            sib.name = "Renamed in between".into();
            let rename_live = {
                let mut live = s.engine.document().scene().occurrence(active).unwrap().clone();
                live.name = "Renamed in between".into();
                layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, active, Some(live)).unwrap())
            };
            expected.apply(layer_core::Edit::Occurrence(
                layer_core::RecordChange::replace(&expected.artwork.occurrences, active, Some(sib)).unwrap(),
            )).unwrap();
            s.engine.apply_edit(rename_live).unwrap();

            let res = s.finish_transform_nudge(apply);
            if apply {
                let msg = res.unwrap_err();
                assert_eq!(msg, s.localization().text(MessageId::COMMANDS_MOVE_CANCELLED_DRAWING_CHANGED).as_ref());
            } else {
                assert!(res.unwrap());
            }
            assert!(!s.operation.moving_layer());
            assert!(s.active_drafts().next().is_none());
            assert!(s.require_session_capture().is_ok());
            assert_eq!(s.engine.document().artwork, expected.artwork, "apply={apply}: pre-move offset + intermediate rename");
        }

        let mut s = make_painted();
        let active = s.engine.document().working.occurrence.unwrap();
        let before_offset = s.engine.document().layer_offset(active);
        assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
        let mut locked_live = s.engine.document().scene().occurrence(active).unwrap().clone();
        locked_live.position_locked = true;
        s.engine.apply_edit(layer_core::Edit::Occurrence(
            layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, active, Some(locked_live)).unwrap(),
        )).unwrap();
        assert!(s.transform_nudge("arrowright", false, true, Modifiers::default()).is_err());
        assert!(!s.operation.moving_layer());
        assert!(s.active_drafts().next().is_none());
        assert!(s.require_session_capture().is_ok());
        assert_eq!(s.engine.document().layer_offset(active), before_offset);
        assert!(s.engine.document().scene().occurrence(active).unwrap().position_locked);

        let mut s = make_painted();
        let active = s.engine.document().working.occurrence.unwrap();
        let before_offset = s.engine.document().layer_offset(active);
        let before_art = s.engine.document().artwork.clone();
        let down = PenEvent {
            device_id: 1, sequence: 20, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
            surface_position: to_surface(&s, layer_core::Point { x: 160., y: 120. }), pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        let mv = PenEvent { sequence: 21, timestamp_ns: 21_000_000, surface_position: to_surface(&s, layer_core::Point { x: 185., y: 120. }), phase: PenPhase::Move, ..down };
        let up = PenEvent { sequence: 22, timestamp_ns: 22_000_000, phase: PenPhase::Up, ..mv };
        s.layer_pen(down).unwrap();
        s.layer_pen(mv).unwrap();
        assert!(s.operation.moving_layer() && s.require_session_capture().is_err());
        assert_ne!(s.engine.document().layer_offset(active), before_offset);
        s.engine.backend_mut().settling = true;
        assert!(s.layer_pen(up).is_err());
        s.engine.backend_mut().settling = false;
        assert!(!s.operation.moving_layer());
        assert!(s.active_drafts().next().is_none());
        assert!(s.require_session_capture().is_ok());
        assert_eq!(s.engine.document().artwork, before_art);

        let mut s = make_painted();
        let before_art = s.engine.document().artwork.clone();
        let steps = s.engine.undo_len();
        assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
        s.cancel_unfinished().unwrap();
        assert!(!s.operation.moving_layer() && s.require_session_capture().is_ok());
        assert_eq!(s.engine.document().artwork, before_art);
        assert_eq!(s.engine.undo_len(), steps);
    }

    #[test]
    fn passive_modes_allow_private_copy_while_held_handles_block_it() {
        let to_surface = |s: &UiSession<Recorder>, p: layer_core::Point| crate::session::test_support::on_surface(s, p);
        let mut s = session(Platform::Gtk);
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        s.frame(0, 0).unwrap();
        for (seq, phase, pt) in [(1, PenPhase::Down, [120., 120.]), (2, PenPhase::Move, [260., 220.]), (3, PenPhase::Up, [260., 220.])] {
            s.pen(PenEvent {
                device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state.camera.revision,
                surface_position: to_surface(&s, layer_core::Point { x: pt[0], y: pt[1] }), pressure: 1., tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
            });
        }
        s.frame(10_000_000, 10_000_000).unwrap();

        invoke(&mut s, CommandId::Crop);
        assert!(s.cropping() && s.waits_for_painter().is_some());
        assert!(s.can_capture_session() && s.capture_session().is_ok(), "idle Crop allows private copy");
        let crop_center = s.operation.crop.as_ref().unwrap().frame.center;
        let c_down = PenEvent {
            device_id: 1, sequence: 10, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
            surface_position: to_surface(&s, crop_center), pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.layer_pen(c_down).unwrap();
        assert!(!s.can_capture_session() && s.require_session_capture().is_err(), "held Crop drag blocks copy");
        s.layer_pen(PenEvent { sequence: 11, phase: PenPhase::Up, ..c_down }).unwrap();
        assert!(s.can_capture_session(), "released Crop drag allows copy again");
        invoke(&mut s, CommandId::CancelTransform);

        invoke(&mut s, CommandId::ScaleRotate);
        s.frame(30_000_000, 30_000_000).unwrap();
        if s.content_bounds.busy() {
            s.engine.backend_mut().bounds_reply = Some(Ok(
                layer_core::Rect { min: layer_core::Point { x: 100., y: 100. }, max: layer_core::Point { x: 280., y: 240. } },
            ));
            s.frame(40_000_000, 40_000_000).unwrap();
        }
        assert!(s.operation.transforming() && s.waits_for_painter().is_some());
        assert!(s.can_capture_session() && s.capture_session().is_ok(), "idle Transform allows private copy");
        let t_handle = s.operation.quad()[0];
        let t_down = PenEvent {
            device_id: 1, sequence: 20, timestamp_ns: 50_000_000, view_revision: s.state.camera.revision,
            surface_position: to_surface(&s, t_handle), pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.layer_pen(t_down).unwrap();
        assert!(!s.can_capture_session() && s.require_session_capture().is_err(), "held Transform handle blocks copy");
        s.layer_pen(PenEvent { sequence: 21, phase: PenPhase::Up, ..t_down }).unwrap();
        assert!(s.can_capture_session(), "released Transform handle allows copy again");
        invoke(&mut s, CommandId::CancelTransform);

        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::RefineEdge);
        s.frame(60_000_000, 60_000_000).unwrap();
        assert!(s.refining_edge() && s.waits_for_painter().is_some());
        assert!(s.can_capture_session() && s.capture_session().is_ok(), "idle Refine Edge allows private copy");
        let r_down = PenEvent {
            device_id: 1, sequence: 30, timestamp_ns: 70_000_000, view_revision: s.state.camera.revision,
            surface_position: to_surface(&s, layer_core::Point { x: 160., y: 160. }), pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.pen(r_down);
        s.frame(75_000_000, 75_000_000).unwrap();
        assert!(!s.can_capture_session() && s.require_session_capture().is_err(), "held Refine Edge brush blocks copy");
        s.pen(PenEvent { sequence: 31, timestamp_ns: 78_000_000, phase: PenPhase::Up, ..r_down });
        s.frame(80_000_000, 80_000_000).unwrap();
        let request_id = s.engine.backend().selection_updates.last().unwrap().id;
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: false,
            request_id,
            pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0; 4], vec![0]).unwrap()),
        });
        s.frame(85_000_000, 85_000_000).unwrap();
        assert!(s.refining_edge() && s.can_capture_session(), "released Refine Edge brush allows copy again");
        invoke(&mut s, CommandId::CancelTransform);

        invoke(&mut s, CommandId::PolygonSelect);
        let p1 = PenEvent {
            device_id: 1, sequence: 40, timestamp_ns: 90_000_000, view_revision: s.state.camera.revision,
            surface_position: to_surface(&s, layer_core::Point { x: 150., y: 150. }), pressure: 1., tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.layer_pen(p1).unwrap();
        assert!(!s.can_capture_session() && s.require_session_capture().is_err(), "held Polygon tap blocks copy");
        s.layer_pen(PenEvent { sequence: 41, phase: PenPhase::Up, ..p1 }).unwrap();
        assert!(!s.layer_interaction.path.is_empty() && s.waits_for_painter().is_some());
        assert!(s.can_capture_session() && s.capture_session().is_ok(), "polygon between two taps allows private copy");
        let p2 = PenEvent { sequence: 42, surface_position: to_surface(&s, layer_core::Point { x: 260., y: 150. }), ..p1 };
        s.layer_pen(p2).unwrap();
        assert!(!s.can_capture_session(), "second held Polygon contact blocks copy");
        s.layer_pen(PenEvent { sequence: 43, phase: PenPhase::Up, ..p2 }).unwrap();
        assert!(s.can_capture_session());
    }

    #[test]
    fn every_active_draft_is_listed_blocks_capture_and_cancels_cleanly() {
        let to_surface = |s: &UiSession<Recorder>, p: layer_core::Point| crate::session::test_support::on_surface(s, p);
        let make_dirty = || {
            let mut s = session(Platform::Gtk);
            s.engine.backend_mut().tiled_sources = true;
            s.state.settings.finger_drawing = crate::FingerDrawing::On;
            s.set_viewport([900., 600.], [900, 600]).unwrap();
            let fonts = Arc::new(crate::font_files::LibraryFonts::new(crate::fonts::tests::MENU_FONT_FILE));
            s.install_text_layout(&(Arc::new(crate::Typesetter::new(fonts)) as Arc<dyn crate::TextLayout>));
            s.frame(0, 0).unwrap();
            for (seq, phase, pt) in [(1, PenPhase::Down, [120., 120.]), (2, PenPhase::Move, [200., 120.]), (3, PenPhase::Up, [200., 120.])] {
                s.pen(PenEvent {
                    device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state.camera.revision,
                    surface_position: to_surface(&s, layer_core::Point { x: pt[0], y: pt[1] }), pressure: 1., tilt_radians: [0.; 2],
                    twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                });
            }
            s.frame(10_000_000, 10_000_000).unwrap();
            s
        };
        let seed_redo = |s: &mut UiSession<Recorder>| {
            layer(s, LayerAction::New { group: false, clipped: false });
            invoke(s, CommandId::Undo);
            assert!(s.engine.can_undo() && s.engine.can_redo());
        };
        let make_vector_line = |s: &mut UiSession<Recorder>| -> layer_core::authored::OccurrenceHandle {
            layer(s, LayerAction::NewVector);
            let vl = s.engine.document().working.occurrence.unwrap();
            let [ox, oy] = s.engine.document().scene().occurrence_offset64(vl);
            let color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap();
            let mut stroke = layer_core::authored::vector::Stroke::new(layer_core::authored::vector::Paint::color(color), 6.);
            stroke.cap = layer_core::authored::vector::Cap::Round;
            stroke.join = layer_core::authored::vector::Join::Round;
            let style = Arc::new(layer_core::authored::vector::Style::new(vec![layer_core::authored::vector::PaintEntry::Stroke(stroke)]));
            let sub1 = layer_core::authored::vector::Subpath::new(&[
                layer_core::authored::vector::Anchor::corner([150. - ox, 150. - oy]),
                layer_core::authored::vector::Anchor::corner([350. - ox, 150. - oy]),
                layer_core::authored::vector::Anchor::corner([250. - ox, 320. - oy]),
            ], false);
            let sub2 = layer_core::authored::vector::Subpath::new(&[
                layer_core::authored::vector::Anchor::corner([250. - ox, 320. - oy]),
                layer_core::authored::vector::Anchor::corner([150. - ox, 150. - oy]),
            ], false);
            let p1 = layer_core::authored::vector::PathItem::new(
                layer_core::authored::vector::ItemId(1),
                Arc::new(layer_core::authored::vector::PathGeometry::new(vec![sub1]).unwrap()),
                style.clone(),
            );
            let p2 = layer_core::authored::vector::PathItem::new(
                layer_core::authored::vector::ItemId(2),
                Arc::new(layer_core::authored::vector::PathGeometry::new(vec![sub2]).unwrap()),
                style,
            );
            let src = layer_core::authored::vector::VectorObject::from_records(vec![
                layer_core::authored::vector::Record::Path(p1),
                layer_core::authored::vector::Record::Path(p2),
            ]);
            let obj = s.engine.document().scene().vector_layer(vl).unwrap().clone();
            let (_, updated) = src.copy_items_into(&[layer_core::authored::vector::ItemId(1), layer_core::authored::vector::ItemId(2)].into(), &obj, None).unwrap();
            let edit = s.engine.document().vector_object_edit(vl, updated).unwrap();
            s.engine.apply_edit(edit).unwrap();
            vl
        };
        let make_unlinked_balloon = |s: &mut UiSession<Recorder>| -> (layer_core::authored::OccurrenceHandle, layer_core::authored::vector::ItemId) {
            invoke(s, CommandId::Balloon);
            s.dispatch(UiAction::Balloon { action: crate::BalloonAction::SetShape { shape: crate::BalloonShape::Rounded } }).unwrap();
            let down = PenEvent {
                device_id: 1, sequence: 10, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
                surface_position: to_surface(s, layer_core::Point { x: 180., y: 140. }), pressure: 0.5, tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
            };
            let mv = PenEvent { sequence: 11, timestamp_ns: 21_000_000, surface_position: to_surface(s, layer_core::Point { x: 460., y: 280. }), phase: PenPhase::Move, ..down };
            let up = PenEvent { sequence: 12, timestamp_ns: 22_000_000, phase: PenPhase::Up, ..mv };
            s.layer_pen(down).unwrap();
            s.layer_pen(mv).unwrap();
            s.layer_pen(up).unwrap();
            s.dispatch(UiAction::Text { action: crate::TextAction::Done }).unwrap();
            let vl = s.engine.document().working.occurrence.unwrap();
            let pid = s.engine.document().scene().vector_layer(vl).unwrap().paths().next().unwrap().1.id;
            invoke(s, CommandId::Move);
            s.select_vector_items(vl, [pid].into()).unwrap();
            (vl, pid)
        };
        let img = || (*layer_core::color::source::rgba8_source([64, 64], |_, _| [255, 255, 255, 255])).clone();
        let live_artwork = |s: &UiSession<Recorder>| {
            let a = &s.engine.document().artwork;
            (
                a.stacks.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
                a.occurrences.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
                a.objects.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
                a.vectors.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
                a.effects.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
                a.outputs.iter().map(|(h, id, v)| (h, id, v.clone())).collect::<Vec<_>>(),
            )
        };
        let live_state = |s: &UiSession<Recorder>| {
            let mut working = s.engine.document().working.clone();
            working.generation = 0;
            (live_artwork(s), working, s.engine.undo_len(), s.engine.redo_len())
        };

        let mut seen = std::collections::BTreeSet::new();
        for draft in ActiveDraft::ALL {
            assert!(seen.insert(draft as u8), "duplicate entry in ActiveDraft::ALL: {draft:?}");
            let mut s = make_dirty();
            match draft {
                ActiveDraft::SdrGesture => {
                    let mut doc = layer_core::Document::new(
                        layer_core::PortableId::random(),
                        512,
                        512,
                        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
                    );
                    let mut composition = doc.composition().clone();
                    composition.color.depth = layer_core::color::SampleDepth::F32;
                    let color = composition.color;
                    doc.apply(layer_core::Edit::Composition(
                        layer_core::RecordChange::replace(&doc.artwork.compositions, doc.artwork.root, Some(composition)).unwrap(),
                    )).unwrap();
                    s = UiSession::new(Recorder { color, ..Default::default() }, doc, [900, 600], Platform::Gtk).unwrap();
                    s.frame(0, 0).unwrap();
                    layer(&mut s, LayerAction::New { group: false, clipped: false });
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    s.edit_sdr_rendition(ContactPhase::Down, layer_core::color::hdr::SdrRendition { contrast: 1.4, ..Default::default() }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::ObjectMotion => {
                    s.place_layer_sources(vec![("Photo".into(), img())], None, None).unwrap();
                    invoke(&mut s, CommandId::ApplyTransform);
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    let obj = *s.engine.document().selected_objects().iter().next().unwrap();
                    s.begin_object_motion(&[obj]).unwrap();
                    s.preview_object_motion(layer_core::authored::Affine64([1., 0., 0., 1., 15., 0.])).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::EffectGesture => {
                    s.dispatch(UiAction::Effect { action: crate::EffectAction::Insert { effect: "levels".into() } }).unwrap();
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    let tok = crate::occurrence_token(s.engine.document().working.occurrence.unwrap());
                    s.dispatch(UiAction::Effect {
                        action: crate::EffectAction::Gesture {
                            phase: ContactPhase::Down,
                            action: Box::new(crate::EffectAction::Set { layer: tok, key: "gamma".into(), value: layer_core::EffectValue::Number(1.7) }),
                        },
                    }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::MoveLayer => {
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    invoke(&mut s, CommandId::Move);
                    assert!(s.transform_nudge("arrowright", true, true, Modifiers::default()).unwrap());
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::ObjectDrag => {
                    s.place_layer_sources(vec![("Photo".into(), img())], None, None).unwrap();
                    invoke(&mut s, CommandId::ApplyTransform);
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    invoke(&mut s, CommandId::Move);
                    assert!(s.object_nudge("arrowright", true, true, Modifiers::default()).unwrap());
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::Place => {
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    let before_artwork = live_artwork(&s);
                    s.place_layer_sources(vec![("Photo".into(), img())], None, None).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft));
                    assert!(s.require_session_capture().is_ok());
                    assert!(s.require_settled_capture().is_err());
                    assert!(s.require_raster_snapshot().is_err());
                    assert!(s.objects.placing());
                    let captured = s.capture_session().unwrap();
                    assert_eq!(captured.editor.artwork().artwork.occurrences.len(), before_artwork.1.len());
                    assert_eq!(captured.editor.artwork().artwork.objects.len(), before_artwork.2.len());
                    s.cancel_unfinished().unwrap();
                    assert!(!s.objects.placing());
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::FillPreview => {
                    make_vector_line(&mut s);
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } } }).unwrap();
                    s.dispatch(UiAction::SetColor { rgba: [0.1, 0.7, 0.3, 1.] }).unwrap();
                    let down = PenEvent {
                        device_id: 1, sequence: 10, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, layer_core::Point { x: 250., y: 200. }), pressure: 1., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.pen(down);
                    s.frame(20_000_000, 20_000_000).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::MaskMove => {
                    let active = s.engine.document().working.occurrence.unwrap();
                    let tok = crate::occurrence_token(active);
                    layer(&mut s, LayerAction::AddMask { id: tok, replace: false });
                    layer(&mut s, LayerAction::LinkMask { id: tok, value: false });
                    seed_redo(&mut s);
                    layer(&mut s, LayerAction::Select { id: tok, mask: true });
                    let before = live_state(&s);
                    invoke(&mut s, CommandId::Move);
                    let down = PenEvent {
                        device_id: 1, sequence: 10, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, layer_core::Point { x: 160., y: 160. }), pressure: 1., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.layer_pen(down).unwrap();
                    s.layer_pen(PenEvent { sequence: 11, surface_position: to_surface(&s, layer_core::Point { x: 190., y: 160. }), phase: PenPhase::Move, ..down }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::VisibilitySweep => {
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    let tok = crate::occurrence_token(s.engine.document().working.occurrence.unwrap());
                    s.dispatch(UiAction::Layer { action: LayerAction::VisibilitySweep { phase: ContactPhase::Down, id: Some(tok), value: false } }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::VectorErase => {
                    make_vector_line(&mut s);
                    seed_redo(&mut s);
                    let before = live_state(&s);
                    invoke(&mut s, CommandId::Eraser);
                    invoke(&mut s, CommandId::EraseWholePaths);
                    s.dispatch(UiAction::SetBrushSize { value: 16. }).unwrap();
                    let down = PenEvent {
                        device_id: 1, sequence: 10, timestamp_ns: 20_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, layer_core::Point { x: 250., y: 130. }), pressure: 1., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.pen(down);
                    s.pen(PenEvent { sequence: 11, timestamp_ns: 21_000_000, surface_position: to_surface(&s, layer_core::Point { x: 250., y: 170. }), phase: PenPhase::Move, ..down });
                    s.frame(25_000_000, 25_000_000).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::BalloonDrag => {
                    let (vl, pid) = make_unlinked_balloon(&mut s);
                    seed_redo(&mut s);
                    s.select_vector_items(vl, [pid].into()).unwrap();
                    let before = live_state(&s);
                    let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
                    let start = crate::session::text_balloon::balloon_handles(&path, 1, to_canvas).into_iter()
                        .find(|h| h.kind == crate::session::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
                        .unwrap().canvas_point;
                    let down = PenEvent {
                        device_id: 1, sequence: 20, timestamp_ns: 30_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, layer_core::Point { x: start[0] as f32, y: start[1] as f32 }), pressure: 0.5, tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.layer_pen(down).unwrap();
                    s.layer_pen(PenEvent { sequence: 21, surface_position: to_surface(&s, layer_core::Point { x: (start[0] + 40.) as f32, y: start[1] as f32 }), phase: PenPhase::Move, ..down }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::VectorMove => {
                    let vl = make_vector_line(&mut s);
                    let pid = s.engine.document().scene().vector_layer(vl).unwrap().paths().next().unwrap().1.id;
                    seed_redo(&mut s);
                    invoke(&mut s, CommandId::Move);
                    s.select_vector_items(vl, [pid].into()).unwrap();
                    let before = live_state(&s);
                    let down = PenEvent {
                        device_id: 1, sequence: 20, timestamp_ns: 30_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, layer_core::Point { x: 250., y: 150. }), pressure: 1., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.layer_pen(down).unwrap();
                    s.layer_pen(PenEvent { sequence: 21, surface_position: to_surface(&s, layer_core::Point { x: 290., y: 170. }), phase: PenPhase::Move, ..down }).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::BalloonPreview => {
                    let (vl, pid) = make_unlinked_balloon(&mut s);
                    seed_redo(&mut s);
                    s.select_vector_items(vl, [pid].into()).unwrap();
                    invoke(&mut s, CommandId::EditPoints);
                    let before = live_state(&s);
                    let curve = s.balloon_body_curve(vl).unwrap();
                    let anchor = curve.transform().map(curve.path_item(pid).unwrap().geometry.subpaths()[0].anchor(0).point());
                    let [ox, oy] = s.engine.document().scene().occurrence_offset64(vl);
                    let start = layer_core::Point { x: (anchor[0] + ox) as f32, y: (anchor[1] + oy) as f32 };
                    let down = PenEvent {
                        device_id: 1, sequence: 20, timestamp_ns: 30_000_000, view_revision: s.state.camera.revision,
                        surface_position: to_surface(&s, start), pressure: 0.5, tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Down, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.layer_pen(down).unwrap();
                    s.layer_pen(PenEvent { sequence: 21, surface_position: to_surface(&s, layer_core::Point { x: start.x - 35., y: start.y }), phase: PenPhase::Move, ..down }).unwrap();
                    s.frame(35_000_000, 35_000_000).unwrap();
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::TextPinch => {
                    s.dispatch(UiAction::Invoke { command: CommandId::NewText }).unwrap();
                    s.dispatch(UiAction::Text { action: crate::TextAction::Write { write: crate::TextWrite::text("Hi") } }).unwrap();
                    while let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
                    s.dispatch(UiAction::Text { action: crate::TextAction::Done }).unwrap();
                    s.frame(15_000_000, 15_000_000).unwrap();
                    let vl = s.engine.document().working.occurrence.unwrap();
                    let tid = s.engine.document().scene().vector_layer(vl).unwrap().records().find_map(|(_, r)| r.text().map(|t| t.id)).unwrap();
                    seed_redo(&mut s);
                    s.select_vector_items(vl, [tid].into()).unwrap();
                    let before = live_state(&s);
                    s.dispatch(UiAction::Text { action: crate::TextAction::Edit }).unwrap();
                    let id = s.typing.visit_id().unwrap();
                    assert!(s.text_pinch_begin(id, false));
                    assert!(s.text_pinch_apply(id, layer_core::authored::Affine64([1., 0., 0., 1., 24., 0.])).unwrap());
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
                ActiveDraft::ProvisionalAnchor => {
                    let vl = make_vector_line(&mut s);
                    let pid = s.engine.document().scene().vector_layer(vl).unwrap().paths().next().unwrap().1.id;
                    seed_redo(&mut s);
                    s.select_vector_items(vl, [pid].into()).unwrap();
                    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::EditPoints } }).unwrap();
                    let before = live_state(&s);
                    let pt = to_surface(&s, layer_core::Point { x: 150., y: 150. });
                    let rev = s.state.camera.revision;
                    let ev = |seq, t, phase| PenEvent {
                        device_id: 3, sequence: seq, timestamp_ns: t, view_revision: rev,
                        surface_position: pt, pressure: 1., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase, tool: layer_engine::ToolKind::Finger, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    let ptr = |phase, t| UiInput::Pointer {
                        id: 3, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position: [pt.x, pt.y], time_ns: t,
                    };
                    s.input(ptr(ContactPhase::Down, 100_000_000)).unwrap();
                    s.pen(ev(30, 100_000_000, PenPhase::Down));
                    s.pen(ev(31, 120_000_000, PenPhase::Up));
                    s.input(ptr(ContactPhase::Up, 120_000_000)).unwrap();
                    s.input(ptr(ContactPhase::Down, 180_000_000)).unwrap();
                    s.pen(ev(32, 180_000_000, PenPhase::Down));
                    assert!(s.active_drafts().any(|d| d == draft) && s.require_session_capture().is_err());
                    s.cancel_unfinished().unwrap();
                    assert_eq!(live_state(&s), before, "{draft:?}");
                }
            }
            assert!(s.active_drafts().next().is_none(), "{draft:?}: cancelled cleanly");
            assert!(s.require_session_capture().is_ok(), "{draft:?}: capture unlocked after cancel");
            assert!(s.engine.can_redo(), "{draft:?}: redo preserved");
        }
        assert_eq!(seen.len(), ActiveDraft::ALL.len());
    }

    #[test]
    fn placed_picture_over_drying_wet_paint_copies_newer_wash_without_picture_and_keeps_history() {
        use layer_core::{DefaultBrushPreset, default_brush, raster::*};
        use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

        let to_surface = |s: &UiSession<Recorder>, p: layer_core::Point| crate::session::test_support::on_surface(s, p);
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().tiled_sources = true;
        s.set_viewport([900., 600.], [900, 600]).unwrap();
        s.engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap();
        s.frame(0, 0).unwrap();

        let paint_layer = s.engine.document().working.occurrence.unwrap();
        let paint_target = s.engine.document().working.target.unwrap();
        let initial_fp = s.engine.document().target_raster(paint_target).unwrap().content_fingerprint().unwrap();

        for (seq, phase, pt) in [(1, PenPhase::Down, [120., 120.]), (2, PenPhase::Move, [200., 120.]), (3, PenPhase::Up, [200., 120.])] {
            s.pen(PenEvent {
                device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state.camera.revision,
                surface_position: to_surface(&s, layer_core::Point { x: pt[0], y: pt[1] }), pressure: 1., tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
            });
            s.frame((seq + 1) * 1_000_000, (seq + 1) * 1_000_000).unwrap();
        }
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(s.engine.is_wet());
        let wash_fp = s.engine.document().target_raster(paint_target).unwrap().content_fingerprint().unwrap();
        assert_ne!(wash_fp, initial_fp);

        layer(&mut s, LayerAction::New { group: false, clipped: false });
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.is_wet() && s.engine.undo_len() == 1 && s.engine.redo_len() == 1);
        assert_eq!(s.engine.document().working.occurrence, Some(paint_layer));
        let pre_place_layers = s.engine.document().scene().order().len();
        let pre_place_cp = s.engine.checkpoint();
        let pre_place_owner = s.engine.document().owner;

        let img = (*layer_core::color::source::rgba8_source([64, 64], |_, _| [255, 0, 0, 255])).clone();
        s.place_layer_sources(vec![("Placed".into(), img)], None, None).unwrap();
        assert!(s.objects.placing());
        assert!(s.require_raster_snapshot().is_err());
        assert!(s.can_capture_session());

        s.engine.backend_mut().hold_captures = true;
        s.engine.backend_mut().wet.quiet.push((paint_target, 1));
        s.frame(20_000_000, 20_000_000).unwrap();
        let dried_rev = s.engine.document().target_raster(paint_target).unwrap().clone();
        assert!(dried_rev.try_data().is_none());
        let descriptor = RasterPlane::Color.descriptor(s.engine.document().composition().color);
        let bytes = vec![200u8; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
        let mut data = RasterData::default();
        data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()));
        dried_rev.publish(Ok(data)).unwrap();
        s.engine.backend_mut().hold_captures = false;
        s.frame(30_000_000, 30_000_000).unwrap();
        let dried_fp = s.engine.document().target_raster(paint_target).unwrap().content_fingerprint().unwrap();
        assert_ne!(dried_fp, wash_fp);
        assert_ne!(dried_fp, initial_fp);
        assert!(s.objects.placing());
        assert_eq!(s.engine.checkpoint(), pre_place_cp);
        assert_eq!(s.engine.document().owner, pre_place_owner);

        let saved = checkpoint(&s);
        let mut reopened = restore(&saved, true);
        let reopened_layer = reopened.engine.document().working.occurrence.unwrap();
        let reopened_target = reopened.engine.document().working.target.unwrap();
        assert_eq!(reopened.engine.document().artwork.objects.iter().count(), 0, "placed picture is absent");
        assert_eq!(reopened.engine.document().scene().order().len(), pre_place_layers);
        assert_eq!(reopened.engine.document().scene().occurrence(reopened_layer).unwrap().name.as_ref(), "Current ink");
        assert_eq!(reopened.engine.document().target_raster(reopened_target).unwrap().content_fingerprint(), Some(dried_fp), "newer dried wash is in the copy");
        assert_eq!((reopened.engine.undo_len(), reopened.engine.redo_len()), (1, 1));
        assert_eq!(reopened.engine.checkpoint(), pre_place_cp);

        invoke(&mut reopened, CommandId::Undo);
        assert_eq!(reopened.engine.document().target_raster(reopened_target).unwrap().content_fingerprint(), Some(initial_fp), "Undo takes back the wash");
        assert_eq!((reopened.engine.undo_len(), reopened.engine.redo_len()), (0, 2));
        invoke(&mut reopened, CommandId::Redo);
        assert_eq!(reopened.engine.document().target_raster(reopened_target).unwrap().content_fingerprint(), Some(dried_fp), "Redo restores the newer wash");
        invoke(&mut reopened, CommandId::Redo);
        assert_eq!(reopened.engine.document().scene().order().len(), pre_place_layers + 1, "pre-Place Redo step still replays cleanly");
        assert_eq!(reopened.engine.document().artwork.objects.iter().count(), 0);
    }

    #[test]
    fn place_copy_blocks_nested_drag_motion_refuses_save_export_close_and_keeps_owner_on_inverse_error() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().tiled_sources = true;
        s.set_viewport([900., 600.], [900, 600]).unwrap();
        s.frame(0, 0).unwrap();
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        layer(&mut s, LayerAction::New { group: false, clipped: false });
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.can_undo() && s.engine.can_redo());
        let owner_before = s.engine.document().owner;
        let cp_before = s.engine.checkpoint();
        let layers_before = s.engine.document().artwork.occurrences.len();

        let img = (*layer_core::color::source::rgba8_source([64, 64], |_, _| [255, 255, 255, 255])).clone();
        s.place_layer_sources(vec![("Photo".into(), img.clone())], None, None).unwrap();
        assert!(s.objects.placing());
        assert_eq!(s.engine.document().artwork.occurrences.len(), layers_before + 1);
        assert!(s.can_capture_session());
        assert!(s.waits_for_painter().is_some());
        assert!(s.require_raster_snapshot().is_err());
        assert!(s.request_save(false).is_err());
        assert!(s.request_document_close().is_err());

        let export_id = s.reserve_request_id().unwrap();
        s.state.requests.push(crate::HostRequest {
            id: export_id,
            kind: crate::HostRequestKind::Document {
                request: crate::DocumentRequest::Export {
                    name: "out.png".into(),
                    owner: owner_before,
                    epoch: s.state.document_file.epoch,
                    repeat: None,
                    initial_format: None,
                },
            },
        });
        assert!(s.capture_project_export(export_id).is_err());
        s.state.requests.retain(|r| r.id != export_id);

        let copy = s.capture_session().unwrap();
        assert_eq!(copy.editor.artwork().artwork.occurrences.len(), layers_before);
        assert!(copy.editor.artwork().artwork.objects.is_empty());
        assert_eq!(s.engine.document().owner, owner_before);
        assert_eq!(s.engine.checkpoint(), cp_before);
        assert!(s.objects.placing());

        assert!(s.object_nudge("arrowright", true, true, Modifiers::default()).unwrap());
        assert!(s.active_drafts().any(|d| d == ActiveDraft::Place));
        assert!(s.active_drafts().any(|d| d == ActiveDraft::ObjectDrag));
        assert!(!s.can_capture_session() && s.capture_session().is_err());
        s.finish_object_gesture(false).unwrap();
        assert!(s.can_capture_session());

        let obj = *s.engine.document().selected_objects().iter().next().unwrap();
        s.begin_object_motion(&[obj]).unwrap();
        assert!(s.active_drafts().any(|d| d == ActiveDraft::ObjectMotion));
        assert!(!s.can_capture_session() && s.capture_session().is_err());
        s.cancel_object_motion().unwrap();
        assert!(s.can_capture_session());

        s.finish_object_placement(false).unwrap();
        s.dispatch(UiAction::Layer { action: crate::LayerAction::New { group: true, clipped: false } }).unwrap();
        let group = s.engine.document().working.occurrence.unwrap();
        s.place_layer_sources(
            vec![("Inside".into(), img)],
            None,
            Some(crate::ImageLayerDestination { target: group, position: crate::LayerDropPosition::Into }),
        ).unwrap();
        let delete_group = s.engine.document().delete_layers_edit(&[group]).unwrap();
        s.engine.preview_edit(delete_group).unwrap();
        assert!(s.capture_session().is_err());
        assert!(s.finish_object_placement(false).is_err());
        assert!(s.objects.placing(), "failed cancel rollback keeps placement ownership");
        assert!(s.finish_object_placement(true).is_err());
        assert!(s.objects.placing(), "failed apply rollback keeps placement ownership");
    }
}
