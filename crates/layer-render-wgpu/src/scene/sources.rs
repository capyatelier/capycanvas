//! GPU decoded tile slots have fixed ownership. Jobs defer decoding until their
//! ordered upload; eviction never creates another retained GPU tile. Built-in
//! profiles decode on the GPU, while embedded profiles use the native CMM.
use super::*;
use crate::source_access::{RawTile, TileTexture};
use crate::residency::Pin;
use layer_core::color::{
    AlphaAssociation, ColorProfile, SampleDepth, PixelDescriptor, RgbSpace, TransferEncoding,
    source::{SourceChannels, SourceImage},
};
use layer_core::raster::TileBlob;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Weak,
        atomic::Ordering,
    },
};
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum SourceUse { Native, Exact }
pub(crate) const NORMALIZED_PAGE_BYTES: u64 = PAGE_SIZE as u64 * PAGE_SIZE as u64 * 16;
pub(crate) const ARRAY_BYTES: u64 = 16 << 20;
const DECODERS: usize = 4;
use crate::native_tiles::transfer;

#[derive(Clone,PartialEq,Eq,Hash)]
enum RasterIdentity {
    Encoded([u8; 32]),
    Owner(u64),
}
impl RasterIdentity {
    fn of(blob: &TileBlob) -> Self {
        blob.encoded_fingerprint().map_or_else(|| Self::Owner(blob.owner_identity()), Self::Encoded)
    }
}
pub(crate) fn same_raster_samples(a: &TileBlob, b: &TileBlob) -> bool { RasterIdentity::of(a) == RasterIdentity::of(b) }
#[derive(Clone)]
enum Key {
    Image(Weak<SourceImage>, [u32; 2]),
    PaintBase(Weak<SourceImage>, [u32; 2], [u32; 2]),
    Raster(RasterIdentity, RgbSpace, RgbSpace, PixelDescriptor),
}
impl PartialEq for Key {fn eq(&self,other:&Self)->bool {self.matches(other)}}
impl Eq for Key {}
impl std::hash::Hash for Key {
    fn hash<H:std::hash::Hasher>(&self,state:&mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Image(source,coordinate)=>(source.as_ptr(),coordinate).hash(state),
            Self::PaintBase(source,offset,coordinate)=>(source.as_ptr(),offset,coordinate).hash(state),
            Self::Raster(identity,space,destination,descriptor)=> {
                (identity,space,destination,descriptor.channels,descriptor.bits_per_channel).hash(state);
                std::mem::discriminant(&descriptor.sample).hash(state);
                std::mem::discriminant(&descriptor.encoding).hash(state);
                std::mem::discriminant(&descriptor.alpha).hash(state);
            },
        }
    }
}
#[cfg(test)]
std::thread_local! {
    static READS:std::cell::RefCell<Vec<Key>>=const {std::cell::RefCell::new(Vec::new())};
}
#[cfg(test)]
std::thread_local! {
    static ACCEPTED_RESIDENT_SET:std::cell::RefCell<Vec<wgpu::TextureView>>=const {std::cell::RefCell::new(Vec::new())};
    static RESIDENT_READS:std::cell::RefCell<Vec<wgpu::TextureView>>=const {std::cell::RefCell::new(Vec::new())};
    static ACCEPTED_READ_SET:std::cell::RefCell<Vec<Key>>=const {std::cell::RefCell::new(Vec::new())};
    #[allow(clippy::type_complexity)]
    static ACCEPTED_READ_RESULTS:std::cell::RefCell<Option<Vec<(usize,Vec<String>)>>>=const {std::cell::RefCell::new(None)};
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct InputUnit {area:PixelRect,input_level:u32}
impl InputUnit {
    pub(crate) fn new(area:PixelRect,input_level:u32)->Self {Self {area,input_level}}
    pub(crate) fn tile(coordinate:[u32;2])->Self {Self::new(page_rect(coordinate),0)}
}
fn merge_unit(held:&mut Option<InputUnit>,next:Option<InputUnit>)->Result<(),GpuRasterError> {
    if let (Some(held),Some(next))=(*held,next) {
        debug_assert_eq!(held,next,"incompatible accepted source units");
        if held!=next {return Err(GpuRasterError::Invariant("incompatible accepted source units"));}
    }
    if held.is_none() {*held=next;}
    Ok(())
}
pub(crate) type Address=(SourceTarget,RasterPlane,[u32;2]);
#[derive(Clone)]
enum Selected {
    Resident(RawTile,crate::resident::Input),
    Decoded(Key),
}
impl Selected {
    fn resident<T:crate::resident::TextureStorage>(read:crate::resident::Read<'_,T>)->Self {
        Self::Resident(RawTile {texture:read.value().texture().clone().into(),view:read.value().view().clone()},read.input())
    }
    fn matches(&self,other:&Self)->bool {
        match (self,other) {
            (Self::Resident(a,x),Self::Resident(b,y))=>a.view==b.view && x.same(y),
            (Self::Decoded(a),Self::Decoded(b))=>a.matches(b),
            _=>false,
        }
    }
    fn level(&self)->u32 {match self {Self::Resident(tile,_)=>PAGE_SIZE.ilog2().saturating_sub(tile.texture.width().ilog2()),Self::Decoded(_)=>0}}
    fn is_read<T:crate::resident::TextureStorage>(&self,read:&crate::resident::Read<'_,T>)->bool {
        matches!(self,Self::Resident(tile,witness) if tile.view==*read.value().view() && read.witnessed_by(witness))
    }
}
#[derive(PartialEq)]
pub(crate) struct Ground(Option<Key>);
#[derive(Clone,Default)]
struct Decisions(std::collections::BTreeMap<Address,(bool,[Option<Selected>;2])>);
fn resident_witnesses(choices:impl Iterator<Item=(bool,[Option<Selected>;2])>)->Vec<crate::resident::Input> {
    choices.flat_map(|(_,choices)|choices).filter_map(|choice|match choice {Some(Selected::Resident(_,witness))=>Some(witness),_=>None}).collect()
}
impl Decisions {
    fn reads_any(&self,views:&[&wgpu::TextureView])->bool {
        self.0.values().flat_map(|(_,choices)|choices.iter().flatten()).any(|choice|matches!(choice,Selected::Resident(tile,_) if views.binary_search(&&tile.view).is_ok()))
    }
    fn reads_target(&self,target:SourceTarget)->bool {self.0.keys().any(|(id,..)|*id==target)}
    fn insert(&mut self,address:Address,raw:bool,selected:[Option<Selected>;2])->Result<(),GpuRasterError> {
        if let Some((kind,held))=self.0.get(&address) {
            let compatible=*kind==raw && held.iter().zip(&selected).all(|(a,b)|match (a,b) {(None,None)=>true,(Some(a),Some(b))=>a.matches(b),_=>false});
            debug_assert!(compatible,"incompatible accepted source decisions");
            if !compatible {return Err(GpuRasterError::Invariant("incompatible accepted source decisions"));}
        }else {self.0.insert(address,(raw,selected));}
        Ok(())
    }
    fn extend(&mut self,other:Self)->Result<(),GpuRasterError> {
        for (address,(raw,selected)) in other.0 {self.insert(address,raw,selected)?;}Ok(())
    }
    fn choose_resident<T:crate::resident::TextureStorage>(&mut self,address:Address,read:Option<crate::resident::Read<'_,T>>)->&[Option<Selected>;2] {
        let held=self.0.entry(address).or_insert((true,[None,None]));
        let kept=held.0 && held.1[1].is_none() && match (&held.1[0],&read) {(None,None)=>true,(Some(held),Some(read))=>held.is_read(read),_=>false};
        if !kept {*held=(true,[read.map(Selected::resident),None]);}
        &held.1
    }
}
fn finished(r:&WgpuRasterizer,derived:Option<&PreviewVersion>,surface:&crate::resident::Resident<crate::PageSurface>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],
    consumer:&crate::submission::Submission,
)->Option<Selected> {
    let ticket=derived.filter(|ticket|r.preview_declaration(target).is_some_and(|declaration|declaration.finishes(ticket,target,plane,coordinate)))?;
    surface.read(ticket.version(),Some(consumer)).map(Selected::resident)
}
fn written_choices(r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],persistent:bool,consumer:&crate::submission::Submission)
    ->Option<[Option<Selected>;2]> {
    let layer=r.paint_layers.iter().find(|layer|layer.id==target);
    let current=|surface:Option<&crate::resident::Resident<crate::PageSurface>>| {
        surface.filter(|_|persistent)?.read(r.raster_version_for(scene,target,plane,coordinate).ok()?,Some(consumer)).map(Selected::resident)
    };
    if plane==RasterPlane::Color {
        let preview=r.preview_page(target,coordinate);
        let overlay=match preview {Some(page)=>Some(finished(r,page.derived.as_ref(),page.active(),target,plane,coordinate,consumer)?),None=>None};
        if overlay.is_some() && r.preview_requires_base {return Some([overlay,None]);}
        let base=current(layer.and_then(|layer|layer.pages.at(coordinate)).map(crate::LayerPage::active))?;
        return Some([Some(base),overlay]);
    }
    let input=current(layer.and_then(|layer|layer.watercolor_wetness_pages.at(coordinate)).map(|page|&page.surface))?;
    Some([Some(input),None])
}
fn resolve(leases:&[Lease],choices:&[Option<Selected>;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
    let resolve=|choice:&Option<Selected>|match choice {
        None=>Ok(None),
        Some(Selected::Resident(tile,witness))=>{
            #[cfg(test)] if ACCEPTED_READ_RESULTS.with(|results|results.borrow().is_some()) {RESIDENT_READS.with(|reads|reads.borrow_mut().push(tile.view.clone()));}
            Ok(Some(source_access::SourceRead::resident(tile.clone(),witness.complete())))
        },
        Some(Selected::Decoded(key))=>accepted(leases,key.clone()).map(Some),
    };
    Ok([resolve(&choices[0])?,resolve(&choices[1])?])
}
#[derive(Clone)]
struct RawChoice {preview:Option<super::PreviewStage>,expected:Option<crate::raster::contents::Versions>}
#[derive(Clone)]
pub(crate) struct Declaration {
    wanted:Option<Arc<super::SignatureFrame>>,
    consumer:Option<crate::submission::Submission>,
    raw:Option<RawChoice>,
    authored:bool,
    failure:Option<GpuRasterError>,
}
impl Declaration {
    pub(crate) fn scene(wanted:Arc<super::SignatureFrame>,consumer:Option<crate::submission::Submission>)->Self {
        Self {wanted:Some(wanted),consumer,raw:None,authored:false,failure:None}
    }
    pub(crate) fn authored(wanted:Arc<super::SignatureFrame>,consumer:Option<crate::submission::Submission>)->Self {
        Self {authored:true,..Self::scene(wanted,consumer)}
    }
    pub(crate) fn current(consumer:Option<crate::submission::Submission>)->Self {Self {wanted:None,consumer,raw:None,authored:false,failure:None}}
    pub(crate) fn raw(preview:Option<super::PreviewStage>,expected:Option<crate::raster::contents::Versions>,
        consumer:Option<crate::submission::Submission>,
    )->Self {Self {wanted:None,consumer,raw:Some(RawChoice {preview,expected}),authored:false,failure:None}}
    pub(crate) fn with_raw_layers(mut self)->Self {self.raw=Some(RawChoice {preview:None,expected:None});self}
    fn wanted(&self)->Result<&super::SignatureFrame,GpuRasterError> {
        self.wanted.as_deref().ok_or(GpuRasterError::Invariant("source declaration has no signature frame"))
    }
    fn raw_color(&self,inputs:&mut Inputs,r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2],use_:SourceUse)->Result<(),GpuRasterError> {
        let (preview,expected)=self.raw.as_ref().map_or((None,None),|raw|(raw.preview,raw.expected.as_ref().map(|versions|versions.tile(RasterPlane::Color,coordinate))));
        let expected=expected.or_else(||self.wanted.as_ref().and_then(|frame|frame.tile_version(target,RasterPlane::Color,coordinate)));
        inputs.raw_color(r,target,coordinate,preview,expected.as_ref(),self.consumer.as_ref(),use_)
    }
}
#[cfg(test)]
std::thread_local! {static DECLARING:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};}
#[cfg(test)]
struct DeclarePass(bool);
#[cfg(test)]
impl Drop for DeclarePass {fn drop(&mut self) {DECLARING.with(|flag|flag.set(self.0));}}
pub(crate) fn declare(inputs:Inputs,declaration:Declaration,traverse:impl FnOnce(&mut AcceptedInputs)->Result<(),GpuRasterError>)->Result<Inputs,GpuRasterError> {
    let mut accepted=AcceptedInputs::declare(inputs,declaration);
    let result={
        #[cfg(test)]
        let _pass=DeclarePass(DECLARING.with(|flag|flag.replace(true)));
        traverse(&mut accepted)
    };
    match result {Ok(())|Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)=>accepted.declared(),Err(error)=>Err(error)}
}
#[cfg(test)]
pub(crate) fn assert_reading(entry:&str) {assert!(!DECLARING.with(std::cell::Cell::get),"{entry} is reachable in declare mode");}
#[cfg(test)]
std::thread_local! {pub(crate) static DECLARED_GPU_OBJECTS:std::cell::Cell<u64>=const {std::cell::Cell::new(0)};}
#[cfg(test)]
pub(crate) fn gpu_object_created() {if DECLARING.with(std::cell::Cell::get) {DECLARED_GPU_OBJECTS.with(|count|count.set(count.get()+1));}}
pub(in crate::scene) type Placements=std::collections::BTreeMap<SourceTarget,Arc<super::placement::Placement>>;
#[derive(Clone,Default)]
pub(crate) struct PlacementSet {frame:Arc<Placements>,overrides:Placements}
impl PlacementSet {
    pub(in crate::scene) fn new(frame:Arc<Placements>,overrides:Placements)->Self {Self {frame,overrides}}
    fn get(&self,id:&SourceTarget)->Option<&Arc<super::placement::Placement>> {self.overrides.get(id).or_else(||self.frame.get(id))}
    fn iter(&self)->impl Iterator<Item=(&SourceTarget,&Arc<super::placement::Placement>)> {self.overrides.iter().chain(self.frame.iter().filter(|(id,_)|!self.overrides.contains_key(id)))}
    fn len(&self)->usize {self.iter().count()}
    fn is_empty(&self)->bool {self.frame.is_empty() && self.overrides.is_empty()}
    fn compatible(held:&super::placement::Placement,placement:&super::placement::Placement)->Result<(),GpuRasterError> {
        debug_assert!(held.matches(placement),"incompatible source placements");
        if held.matches(placement) {Ok(())}else {Err(GpuRasterError::Invariant("incompatible source placements"))}
    }
    fn insert(&mut self,id:SourceTarget,placement:Arc<super::placement::Placement>)->Result<(),GpuRasterError> {
        match self.get(&id) {Some(held)=>Self::compatible(held,&placement),None=>{self.overrides.insert(id,placement);Ok(())}}
    }
    fn extend(&mut self,other:Self)->Result<(),GpuRasterError> {
        if self.frame.is_empty() {self.frame=other.frame.clone();}
        if !Arc::ptr_eq(&self.frame,&other.frame) {return other.iter().try_for_each(|(id,placement)|self.insert(*id,placement.clone()));}
        for (id,placement) in &self.overrides {
            if let Some(framed)=other.frame.get(id).filter(|_|!other.overrides.contains_key(id)) {Self::compatible(framed,placement)?;}
        }
        other.overrides.into_iter().try_for_each(|(id,placement)|self.insert(id,placement))
    }
    fn translated(&self,origin:[i64;2])->Self {
        let view=|placements:&Placements|placements.iter().map(|(id,placement)|(*id,placement.material_view(origin))).collect::<Placements>();
        Self {frame:Arc::new(view(&self.frame)),overrides:view(&self.overrides)}
    }
    fn retain(&mut self,kept:&Self) {
        self.overrides.retain(|id,_|kept.get(id).is_some());
        if !Arc::ptr_eq(&self.frame,&kept.frame) {self.frame=Arc::new(self.frame.iter().filter(|(id,_)|kept.get(id).is_some()).map(|(id,placement)|(*id,placement.clone())).collect());}
    }
}
#[derive(PartialEq)]
pub(crate) enum Requested {Held,Decoding,Refused}
#[derive(Clone,Default)]
pub(crate) struct Inputs {
    unit:Option<InputUnit>,
    tiles: Vec<(Key,Option<SourceColor>,Option<Pixels>,SourceUse)>,
    bases: Vec<(layer_core::authored::PaintBase,[u32;2])>,
    placements:PlacementSet,
    decisions:Decisions,
    objects:Vec<super::objects::CollectionJob>,
}
impl Inputs {
    pub(in crate::scene) fn reads_any(&self,views:&[&wgpu::TextureView])->bool {self.decisions.reads_any(views)}
    pub(in crate::scene) fn reads_target(&self,target:SourceTarget)->bool {self.decisions.reads_target(target)}
    pub(crate) fn for_unit(mut self,unit:InputUnit)->Result<Self,GpuRasterError> {merge_unit(&mut self.unit,Some(unit))?;Ok(self)}
    pub(crate) fn unit(&self)->Option<InputUnit> {self.unit}
    pub(crate) fn extend(&mut self,other:Self)->Result<(),GpuRasterError> {
        merge_unit(&mut self.unit,other.unit)?;
        for (base,coordinate) in other.bases {
            if !self.tiles.iter().any(|(key,_,_,_)|key.matches(&Key::base(&base,coordinate))) {self.bases.push((base,coordinate));}
        }
        for (key,color,pixels,use_) in other.tiles {self.insert_for(key,color,pixels,use_);}
        for request in other.objects {self.declare_object(request);}
        self.placements.extend(other.placements)?;
        self.decisions.extend(other.decisions)
    }
    fn declare_object(&mut self,request:super::objects::CollectionJob) {
        if !self.objects.iter().any(|known|known.same(&request)) {self.objects.push(request);}
    }
    pub(in crate::scene) fn objects(&self)->&[super::objects::CollectionJob] {&self.objects}
    pub(in crate::scene) fn resident(&self)->bool {self.tiles.is_empty() && self.bases.is_empty() && self.objects.is_empty()}
    pub(in crate::scene) fn reads(&self)->u64 {(self.tiles.len()+self.bases.len()) as u64}
    pub(in crate::scene) fn placed(placements:PlacementSet)->Self {Self {placements,..Default::default()}}
    pub(in crate::scene) fn source_placement(&mut self,id:SourceTarget,placement:Arc<super::placement::Placement>)->Result<(),GpuRasterError> {self.placements.insert(id,placement)}
    #[cfg(test)]
    pub(crate) fn decision_count(&self)->usize {self.decisions.0.len()}
    #[cfg(test)]
    pub(crate) fn same_declaration(&self,other:&Self)->bool {
        if self.unit!=other.unit || self.tiles.len()!=other.tiles.len() || self.bases.len()!=other.bases.len()
            || self.placements.len()!=other.placements.len() || self.decisions.0.len()!=other.decisions.0.len()
            || self.objects.len()!=other.objects.len() {return false;}
        let tiles_match=self.tiles.iter().all(|(key,color,pixels,use_)| {
            other.tiles.iter().any(|(ok,oc,op,ou)|key.matches(ok) && color.is_some()==oc.is_some() && pixels.is_some()==op.is_some() && use_==ou)
        });
        let bases_match=self.bases.iter().all(|(base,coord)| {
            let key=Key::base(base,*coord);
            other.bases.iter().any(|(ob,oc)|key.matches(&Key::base(ob,*oc)))
        });
        let placements_match=self.placements.iter().all(|(id,placement)|other.placements.get(id).is_some_and(|op|placement.matches(op)));
        let decisions_match=self.decisions.0.iter().zip(&other.decisions.0).all(|((a_addr,(a_raw,a_sel)),(b_addr,(b_raw,b_sel)))| {
            a_addr==b_addr && a_raw==b_raw && a_sel.iter().zip(b_sel).all(|(a,b)|match (a,b) {(None,None)=>true,(Some(a),Some(b))=>a.matches(b),_=>false})
        });
        let objects_match=self.objects.iter().all(|job|other.objects.iter().any(|other|job.same(other)));
        tiles_match && bases_match && placements_match && decisions_match && objects_match
    }
    pub(crate) fn accept<C,T,R:Admitted>(&self,r:&mut WgpuRasterizer,context:&mut C,
        reserve:impl FnOnce(&mut C,&mut WgpuRasterizer,&Self)->Option<R>,
        materialize:impl FnOnce(&mut C,&mut WgpuRasterizer)->Result<T,GpuRasterError>,
        commit:impl FnOnce(&mut C,&mut WgpuRasterizer,R)->Result<(),GpuRasterError>,
    )->Result<Option<(T,AcceptedInputs)>,GpuRasterError> {
        let Some(reservation)=reserve(context,r,self) else {return Ok(None);};
        let result=self.acquire(r,reservation.class()).and_then(|inputs|materialize(context,r).map(|output|(output,inputs)));
        commit(context,r,reservation)?;
        result.map(Some)
    }
    pub(crate) fn accept_query(&self,r:&mut WgpuRasterizer,scene:Option<&Scene>,class:crate::residency::Class,allowance:crate::frame_demand::Allowance)->Result<AcceptedInputs,GpuRasterError> {
        let mut refused=None;
        self.accept(r,&mut refused,|refused,r,inputs| {
            let bytes=inputs.additional_bytes(&r.source_tiles.borrow());
            r.admit_display(scene,class,bytes,allowance).map_err(|blocked|*refused=Some(blocked)).ok()
        },|_,_|Ok(()),|_,_,_|Ok(()))?
            .map(|((),inputs)|inputs).ok_or_else(||refused_wait(refused))
    }
    pub(crate) fn accept_lane(&self,r:&mut WgpuRasterizer,allowance:crate::frame_demand::Allowance)->Result<AcceptedInputs,GpuRasterError> {
        let mut refused=None;
        self.accept(r,&mut refused,|refused,r,inputs| {
            let bytes=inputs.additional_bytes(&r.source_tiles.borrow());
            r.admit_group(0,bytes,allowance).map(|(source,_)|source).map_err(|blocked|*refused=Some(blocked)).ok()
        },|_,_|Ok(()),|_,_,_|Ok(()))?
            .map(|((),inputs)|inputs).ok_or_else(||refused_wait(refused))
    }
    pub(crate) fn accept_optional_lane(&self,r:&mut WgpuRasterizer)->Result<Option<AcceptedInputs>,GpuRasterError> {
        self.accept(r,&mut (),|_,r,inputs| {
            let bytes=inputs.additional_bytes(&r.source_tiles.borrow());
            if bytes==0 {Some(r.scene_tiers.display.wanting(crate::residency::Class::Authored,0).overcommit())}
            else {r.admit_optional_group(0,bytes,&mut Vec::new()).ok().map(|(source,_)|source)}
        },|_,_|Ok(()),|_,_,_|Ok(()))?.map(|((),inputs)|Ok(inputs)).transpose()
    }
    pub(crate) fn accept_overdraft(&self,r:&mut WgpuRasterizer,bytes:u64)->Result<AcceptedInputs,GpuRasterError> {
        self.accept(r,&mut (),
            |_,r,_|Some(r.scene_tiers.display.wanting(crate::residency::Class::Authored,bytes).overcommit()),
            |_,_|Ok(()),|_,_,_|Ok(())).map(|accepted|accepted.unwrap().1)
    }
    fn insert(&mut self,key:Key,color:Option<SourceColor>,pixels:Option<Pixels>) {
        self.insert_for(key,color,pixels,SourceUse::Exact);
    }
    fn insert_for(&mut self,key:Key,color:Option<SourceColor>,pixels:Option<Pixels>,use_:SourceUse) {
        if let Some((_,_,_,held))=self.tiles.iter_mut().find(|(stored,_,_,_)|stored.matches(&key)) {
            if use_==SourceUse::Exact {*held=use_;}
        }else {self.tiles.push((key,color,pixels,use_));}
    }
    pub(in crate::scene) fn need_exact(&mut self,target:SourceTarget,coordinate:[u32;2]) {
        for choice in self.decisions.0.get(&(target,RasterPlane::Color,coordinate)).into_iter().flat_map(|(_,choices)|choices.iter().flatten()) {
            if let Selected::Decoded(key)=choice && let Some((_,_,_,use_))=self.tiles.iter_mut().find(|(stored,..)|stored.matches(key)) {*use_=SourceUse::Exact;}
        }
    }
    pub(crate) fn image(&mut self,source:&Arc<SourceImage>,coordinate:[u32;2],destination:RgbSpace) {
        self.image_for(source,coordinate,destination,SourceUse::Exact);
    }
    pub(crate) fn image_for(&mut self,source:&Arc<SourceImage>,coordinate:[u32;2],destination:RgbSpace,use_:SourceUse) {
        self.insert_for(Key::Image(Arc::downgrade(source),coordinate),builtin_settings(source,coordinate,destination),Some(Pixels::Image(source.clone(),coordinate)),use_);
    }
    pub(crate) fn raster(&mut self,blob:Arc<TileBlob>,space:RgbSpace,destination:RgbSpace) {
        self.raster_for(blob,space,destination,SourceUse::Exact);
    }
    pub(crate) fn raster_for(&mut self,blob:Arc<TileBlob>,space:RgbSpace,destination:RgbSpace,use_:SourceUse) {
        let color=raster_settings(blob.descriptor,space,destination);
        let use_=if folds_natively(blob.descriptor,space,destination) || crate::object_image_mips::native_scalar(blob.descriptor) {use_}else {SourceUse::Exact};
        self.insert_for(Key::raster(&blob,space,destination),Some(color),Some(Pixels::Raster(blob,space,destination)),use_);
    }
    fn require_exact(&mut self,address:Address) {
        let Some((_,choices))=self.decisions.0.get(&address) else {return;};
        for key in choices.iter().flatten().filter_map(|choice|match choice {Selected::Decoded(key)=>Some(key),Selected::Resident(..)=>None}) {
            if let Some((_,_,_,use_))=self.tiles.iter_mut().find(|(stored,..)|stored.matches(key)) {*use_=SourceUse::Exact;}
        }
    }
    pub(crate) fn base(&mut self,base:&layer_core::authored::PaintBase,coordinate:[u32;2],destination:RgbSpace) {
        let bounds=crate::source_access::paint_base_source_bounds(base,coordinate);
        if bounds.is_empty() {return;}
        if base.offset.iter().any(|offset|offset%PAGE_SIZE!=0) {
            let key=Key::PaintBase(Arc::downgrade(base.image.storage()),base.offset,coordinate);
            if !self.tiles.iter().any(|(stored,_,_,_)|stored.matches(&key)) {self.bases.push((base.clone(),coordinate));}
            self.insert(key,None,None);
        }
        for coordinate in page_coordinates(bounds) {self.image(base.image.storage(),coordinate,destination);}
    }
    fn fallback(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,id:SourceTarget,plane:RasterPlane,coordinate:[u32;2],use_:SourceUse)->Result<Option<Selected>,GpuRasterError> {
        let space=r.document_color().space;
        if let Some(blob)=r.raster_tile_for(scene,id,plane,coordinate)? {
            let key=Key::raster(&blob,space,space);self.raster_for(blob,space,space,use_);return Ok(Some(Selected::Decoded(key)));
        }
        if plane==RasterPlane::Color && let Some(base)=scene.paint_base(id) && source_access::paint_base_contains(base,coordinate) {
            self.base(base,coordinate,space);return Ok(Some(Selected::Decoded(Key::base(base,coordinate))));
        }
        Ok(None)
    }
    fn raw_scalar(&mut self,r:&WgpuRasterizer,id:SourceTarget,plane:RasterPlane,coordinate:[u32;2],wanted:Option<&super::SignatureFrame>,consumer:Option<&crate::submission::Submission>)->Result<(),GpuRasterError> {
        let framed=wanted.and_then(|frame|frame.tile_version(id,plane,coordinate));
        let resident=if plane==RasterPlane::Mask {
            let name=framed.map_or_else(||r.current_mask_version(id,coordinate),Ok)?;
            r.layer_masks.pages.get(&(id,coordinate)).and_then(|page|page.read(name,consumer).ok()).map(Selected::resident)
        }else {
            let name=framed.map_or_else(||r.current_raster_version(id,plane,coordinate),Ok)?;
            r.paint_layers.iter().find(|layer|layer.id==id).and_then(|layer|layer.watercolor_wetness_pages.at(coordinate))
                .and_then(|page|page.surface.read(name,consumer)).map(Selected::resident)
        };
        let selected=if let Some(read)=resident {Some(read)}else if let Some(blob)=r.native_plane_tile(id,plane,coordinate)? {
            let space=r.document_color().space;let key=Key::raster(&blob,space,space);self.raster(blob,space,space);Some(Selected::Decoded(key))
        }else {None};
        self.decisions.insert((id,plane,coordinate),true,[selected,None])
    }
    #[expect(clippy::too_many_arguments,reason="A page read names its layer, preview, version, consumer and format")]
    fn raw_color(&mut self,r:&WgpuRasterizer,id:SourceTarget,coordinate:[u32;2],preview:Option<PreviewStage>,expected:Option<&layer_core::raster::ContentVersion>,consumer:Option<&crate::submission::Submission>,use_:SourceUse)->Result<(),GpuRasterError> {
        if let Some(expected)=expected && r.current_raster_version(id,RasterPlane::Color,coordinate)?.matches(expected)!=Some(true) {return Err(GpuRasterError::NotReady);}
        let predicted=preview.and_then(|_|r.preview_page(id,coordinate));
        let persistent=r.paint_layers.iter().find(|layer|layer.id==id).and_then(|layer|layer.pages.at(coordinate));
        let resident=if let Some(page)=predicted {
            let version=r.preview_expected(id,RasterPlane::Color,coordinate,preview.unwrap())?;
            Some(Selected::resident(page.active().read(version,consumer).ok_or(GpuRasterError::NotReady)?))
        }else if let Some(page)=persistent {
            let version=match expected {Some(version)=>version.clone(),None=>r.current_raster_version(id,RasterPlane::Color,coordinate)?};
            page.active().read(version.clone(),consumer).map(Selected::resident)
                .or_else(|| r.transforms.as_ref().and_then(|t| t.authored_color_page(id, coordinate, &version, consumer)).map(Selected::resident))
        }else {
            let version=match expected {Some(version)=>Some(version.clone()),None=>r.current_raster_version(id,RasterPlane::Color,coordinate).ok()};
            version.and_then(|version| r.transforms.as_ref().and_then(|t| t.authored_color_page(id, coordinate, &version, consumer)).map(Selected::resident))
        };
        let selected=if let Some(read)=resident {Some(read)}else {
            let space=r.document_color().space;
            if let Some(blob)=r.native_color_tile(id,coordinate)? {
                let key=Key::raster(&blob,space,space);self.raster_for(blob,space,space,use_);Some(Selected::Decoded(key))
            }else if let Some(base)=r.tiled_sources.get(&id) && source_access::paint_base_contains(base,coordinate) {
                self.base(base,coordinate,space);Some(Selected::Decoded(Key::base(base,coordinate)))
            }else {None}
        };
        self.decisions.insert((id,RasterPlane::Color,coordinate),true,[selected,None])
    }
    fn record_capture(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,wanted:Option<&super::SignatureFrame>,consumer:Option<&crate::submission::Submission>,address:Address)->Result<bool,GpuRasterError> {
        let (id,plane,coordinate)=address;
        let Some(capture)=wanted.and_then(|frame|frame.capture_for(id)) else {return Ok(false);};
        let transforms=r.transforms.as_ref().ok_or(GpuRasterError::NotReady)?;
        let selected=match transforms.read_native(r,id,plane,coordinate,capture,consumer)? {
            crate::paint_transform::NativeRead::Resident(read)=>Some(Selected::resident(read)),
            crate::paint_transform::NativeRead::Original(expected)=>{
                if r.raster_version_for(scene,id,plane,coordinate)?.matches(&expected)!=Some(true) {return Err(GpuRasterError::NotReady);}
                self.fallback(r,scene,id,plane,coordinate,SourceUse::Exact)?
            },
            crate::paint_transform::NativeRead::Display=>return Ok(false),
        };
        self.decisions.insert(address,false,[selected,None])?;
        Ok(true)
    }
    fn color(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,declaration:&Declaration,id:SourceTarget,coordinate:[u32;2],use_:SourceUse)->Result<(),GpuRasterError> {
        let (wanted,consumer)=(declaration.wanted.as_deref(),declaration.consumer.as_ref());
        if self.record_capture(r,scene,wanted,consumer,(id,RasterPlane::Color,coordinate))? {return Ok(());}
        let persistent=r.paint_layers.iter().find(|layer|layer.id==id).and_then(|layer|layer.pages.at(coordinate));
        let preview=(!declaration.authored).then(||r.preview_page(id,coordinate)).flatten();
        let page=preview.filter(|_|r.preview_requires_base).or(persistent);
        let base=if !declaration.authored
            && preview.is_none_or(|_| !r.preview_requires_base)
            && let Some(override_read)=r.read_stamp_display_color_input(scene,id,coordinate,wanted,consumer)?
        {
            match override_read {
                Some(read)=>Some(Selected::resident(read)),
                None=>self.fallback(r,scene,id,RasterPlane::Color,coordinate,use_)?,
            }
        } else {
            let resident=page.map(|page|r.read_scene_color_input(scene,id,page,preview.is_some_and(|p|std::ptr::eq(p,page)),wanted,consumer))
                .transpose()?.flatten().map(Selected::resident);
            match resident {Some(read)=>Some(read),None=>self.fallback(r,scene,id,RasterPlane::Color,coordinate,use_)?}
        };
        let overlay=preview.filter(|_|!r.preview_requires_base).map(|page|r.read_scene_color_input(scene,id,page,true,wanted,consumer))
            .transpose()?.flatten().map(Selected::resident);
        self.decisions.insert((id,RasterPlane::Color,coordinate),false,[base,overlay])
    }
    fn mask(&mut self,r:&WgpuRasterizer,wanted:&super::SignatureFrame,consumer:Option<&crate::submission::Submission>,id:SourceTarget,source:&CoverageSource,coordinate:[u32;2])->Result<(),GpuRasterError> {
        let resident=r.read_mask(id,source,coordinate,Some(wanted),consumer)?.map(Selected::resident);
        let input=if let Some(read)=resident {Some(read)}else {
            let data=r.mask_data(id,source)?;
            if let Some(tile)=data.tiles.get(&layer_core::raster::TileKey {plane:RasterPlane::Mask,coordinate}) {
                if tile.content_version().matches(&r.mask_version(id,source,coordinate)?)!=Some(true) {return Err(GpuRasterError::NotReady);}
                let blob=tile.try_backing().ok_or(GpuRasterError::NotPublished)?.map_err(GpuRasterError::Effect)?;
                let space=r.document_color().space;let key=Key::raster(&blob,space,space);self.raster_for(blob,space,space,SourceUse::Native);Some(Selected::Decoded(key))
            }else {None}
        };
        self.decisions.insert((id,RasterPlane::Mask,coordinate),false,[input,None])
    }
    fn scalar(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,declaration:&Declaration,id:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->Result<(),GpuRasterError> {
        let (wanted,consumer)=(declaration.wanted.as_deref(),declaration.consumer.as_ref());
        if self.record_capture(r,scene,wanted,consumer,(id,plane,coordinate))? {return Ok(());}
        let page=r.paint_layers.iter().find(|layer|layer.id==id)
            .and_then(|layer|layer.watercolor_wetness_pages.at(coordinate));
        let resident=page.map(|page|r.read_scene_wetness_input(scene,id,page,wanted,consumer))
            .transpose()?.flatten().map(Selected::resident);
        let input=match resident {Some(read)=>Some(read),None=>self.fallback(r,scene,id,plane,coordinate,SourceUse::Native)?};
        self.decisions.insert((id,plane,coordinate),false,[input,None])
    }
    pub(crate) fn stored(&self)->usize {self.tiles.iter().filter(|(_,_,pixels,_)|pixels.is_some()).count()}
    pub(crate) fn request(&self,r:&mut WgpuRasterizer,class:crate::residency::Class)->Result<Requested,GpuRasterError> {
        let mut requested=Requested::Held;
        for (key,_,pixels,use_) in &self.tiles {
            let Some(pixels)=pixels else {continue;};
            if r.source_tiles.borrow().prepared_slot(key).is_some() || liquify_pixels(r,pixels).is_some() {continue;}
            if !(class.required() || r.decode_queue_has_room()) || !pixels.request(r,*use_==SourceUse::Exact,class)? {return Ok(Requested::Refused);}
            requested=Requested::Decoding;
        }
        Ok(requested)
    }
    pub(crate) fn additional_bytes(&self,cache:&DecodedTiles)->u64 {
        let (setup,slots)=self.additional_cost(cache);
        setup+slots
    }
    pub(crate) fn additional_cost(&self,cache:&DecodedTiles)->(u64,u64) {
        let (setup,slots)=self.needs(Some(cache));
        (setup,slots.into_iter().map(page_bytes).sum())
    }
    pub(crate) fn uncached_bytes(&self)->u64 {
        let (bytes,slots)=self.needs(None);
        bytes+slots.into_iter().map(page_bytes).sum::<u64>()
    }
    pub(crate) fn uncovered_bytes(&self,cache:&DecodedTiles,credit:&mut Credit)->u64 {
        let (bytes,slots)=self.needs(Some(cache));
        bytes+cache.slot_bytes(Cohort::uncovered(slots.iter(),credit))
    }
    fn hits<'a>(&'a self,cache:&'a DecodedTiles)->impl Iterator<Item=usize>+'a {
        self.tiles.iter().filter_map(|(key,..)|cache.keys.get(key).copied().filter(|index|cache.slots[*index].valid.load(Ordering::Acquire)))
    }
    pub(crate) fn hit_leases(&self,cache:&DecodedTiles)->Vec<Lease> {self.hits(cache).map(|index|cache.slot_lease(&cache.slots[index])).collect()}
    fn needs(&self,cache:Option<&DecodedTiles>)->(u64,Vec<wgpu::TextureFormat>) {
        let slots=self.tiles.iter().filter_map(|(key,color,_,use_)| {
            if cache.and_then(|cache|cache.keyed(key)).is_some_and(|slot|slot.valid.load(Ordering::Acquire)
                && (*use_==SourceUse::Native || slot.layer.format()==wgpu::TextureFormat::Rgba32Float)) {return None;}
            Some(if *use_==SourceUse::Native {color.map_or(wgpu::TextureFormat::Rgba32Float,SourceColor::input_format)}else {wgpu::TextureFormat::Rgba32Float})
        }).collect();
        let mut bytes=0;
        let mut formats=std::collections::HashSet::new();let mut tables=std::collections::BTreeSet::new();
        for (key,color,_,use_) in &self.tiles {
            if cache.and_then(|cache|cache.keyed(key)).is_some_and(|slot|slot.layer.format()==wgpu::TextureFormat::Rgba32Float && slot.ready()) {continue;}
            let Some(color)=color else {continue;};
            let format=color.input_format();
            if *use_==SourceUse::Exact && cache.is_none_or(|cache|!cache.inputs.iter().any(|input|input.texture.format()==format)) && formats.insert(format) {bytes+=u64::from(PAGE_SIZE).pow(2)*u64::from(format.block_copy_size(None).unwrap());}
            let space=color.space();
            if cache.is_none_or(|cache|!cache.transfer.contains(space)) && tables.insert(transfer::Tables::index(space)) {bytes+=transfer::TABLE_BYTES;}
        }
        (bytes,slots)
    }
    pub(crate) fn acquire(&self,r:&WgpuRasterizer,class:crate::residency::Class)->Result<AcceptedInputs,GpuRasterError> {self.acquire_from(r,class,None)}
    pub(crate) fn acquire_in(&self,r:&WgpuRasterizer,class:crate::residency::Class,cohort:&Cohort)->Result<AcceptedInputs,GpuRasterError> {self.acquire_from(r,class,Some(cohort))}
    fn acquire_from(&self,r:&WgpuRasterizer,class:crate::residency::Class,cohort:Option<&Cohort>)->Result<AcceptedInputs,GpuRasterError> {
        let mut accepted=Vec::new();
        let mut tiles=self.tiles.iter().collect::<Vec<_>>();
        if cohort.is_some() {tiles.sort_by_key(|(key,..)|!r.source_tiles.borrow().keyed(key).is_some_and(|slot|slot.valid.load(Ordering::Acquire)));}
        for (key,color,pixels,use_) in tiles {
            let mut cache=r.source_tiles.borrow_mut();
            if *use_==SourceUse::Exact && let Some(color)=color && !cache.keyed(key).is_some_and(|slot|slot.layer.format()==wgpu::TextureFormat::Rgba32Float
                && slot.ready()) {cache.prepare_color(&r.device,*color)?;}
            let (tile,pending)=match pixels {
                Some(Pixels::Image(source,coordinate))=>cache.plan_image(r,source,*coordinate,*use_,cohort)?,
                Some(Pixels::Raster(blob,space,destination))=>cache.plan_raster(r,blob,*space,*destination,*use_,cohort)?,
                _=>continue,
            };
            let (tile,promotion)=if *use_==SourceUse::Exact {cache.promote(r,tile)?}else {(tile,None)};
            cache.stamp(&tile.view,class);
            let mut lease=cache.lease(&tile.view).unwrap();
            lease.read=Some(Arc::new(Read {key:key.clone(),tile,pending:pending.into_iter().chain(promotion).collect(),assembly:None}));
            accepted.push(lease);
        }
        for (base,coordinate) in &self.bases {
            let Some(read)=plan_paint_base(r,base,*coordinate)? else {continue;};
            let cache=r.source_tiles.borrow();
            read.assembly.iter().flat_map(|assembly|assembly.sources()).chain([&read.tile.view]).for_each(|view|cache.stamp(view,class));
            let mut lease=cache.lease(&read.tile.view).unwrap();drop(cache);
            lease.read=Some(Arc::new(read));
            accepted.push(lease);
        }
        Ok(AcceptedInputs {brush:None,brush_state:None,unit:self.unit,leases:accepted,placements:self.placements.clone(),decisions:self.decisions.clone(),declaring:None,objects_refusal:None,class:Some(class)})
    }
}
fn refused_wait(refused:Option<crate::residency::Blocked>)->GpuRasterError {
    refused.map_or(GpuRasterError::Invariant("a refused admission names its need"),crate::frame_demand::Waiting::error)
}
pub(crate) trait Admitted {fn class(&self)->crate::residency::Class;}
impl Admitted for crate::residency::Reservation {fn class(&self)->crate::residency::Class {crate::residency::Reservation::class(self)}}
impl<T> Admitted for (crate::residency::Reservation,T) {fn class(&self)->crate::residency::Class {self.0.class()}}
fn accepted(inputs:&[Lease],key:Key)->Result<source_access::SourceRead,GpuRasterError> {
    #[cfg(test)]
    if ACCEPTED_READ_RESULTS.with(|results|results.borrow().is_some()) {READS.with(|reads|reads.borrow_mut().push(key.clone()));}
    let read=inputs.iter().filter_map(|input|input.read.as_ref()).find(|read|read.key.matches(&key));
    #[cfg(test)]
    if read.is_none() {crate::test_support::PassCounts {source_input_misses:1,..Default::default()}.record();}
    debug_assert!(read.is_some(),"accepted input is missing");
    let read=read.ok_or(GpuRasterError::Invariant("accepted source input is missing"))?;
    Ok(read.source())
}
pub(crate) fn accepted_image(inputs:&[Lease],source:&Arc<SourceImage>,coordinate:[u32;2])->Result<source_access::SourceRead,GpuRasterError> {
    accepted(inputs,Key::Image(Arc::downgrade(source),coordinate))
}
pub(crate) fn accepted_raster(inputs:&[Lease],blob:&Arc<TileBlob>,space:RgbSpace,destination:RgbSpace)->Result<source_access::SourceRead,GpuRasterError> {
    accepted(inputs,Key::raster(blob,space,destination))
}
pub(crate) fn accepted_base(inputs:&[Lease],base:&layer_core::authored::PaintBase,coordinate:[u32;2])->Result<Option<source_access::SourceRead>,GpuRasterError> {
    if !source_access::paint_base_contains(base,coordinate) {return Ok(None);}
    accepted(inputs,Key::base(base,coordinate)).map(Some)
}
#[cfg(test)]
pub(in crate::scene) fn declare_colors(r:&WgpuRasterizer,scene:SceneView<'_>,wanted:Arc<super::SignatureFrame>,consumer:Option<crate::submission::Submission>,
    id:SourceTarget,area:PixelRect,
)->Result<Inputs,GpuRasterError> {
    declare(Inputs::default(),Declaration::scene(wanted,consumer),|accepted|page_coordinates(area).try_for_each(|c|accepted.color(r,scene,id,c).map(drop)))
}
#[cfg(test)]
type RecordedReads = (Vec<Key>, Vec<Key>, Vec<wgpu::TextureView>, Vec<wgpu::TextureView>);
#[cfg(test)]
pub(crate) struct Recording(Option<RecordedReads>);
#[cfg(test)]
pub(crate) fn record_reads(inputs:&AcceptedInputs)->Recording {
    if inputs.declaring() || !ACCEPTED_READ_RESULTS.with(|results|results.borrow().is_some()) {return Recording(None);}
    let wanted=inputs.iter().filter_map(|lease|lease.read.as_ref().map(|read|read.key.clone())).collect();
    let previous=ACCEPTED_READ_SET.with(|set|std::mem::replace(&mut *set.borrow_mut(),wanted));
    let reads=READS.with(|reads|std::mem::take(&mut *reads.borrow_mut()));
    let resident_views=inputs.decisions.0.values().flat_map(|(_,choices)|choices).filter_map(|choice|match choice {Some(Selected::Resident(tile,_))=>Some(tile.view.clone()),_=>None})
        .chain(inputs.brush.iter().flat_map(|inputs|inputs.values()).chain(inputs.brush_state.iter().flat_map(|inputs|inputs.values()))
            .flat_map(|input|input.persistent.iter().chain(input.preview.iter().flatten())).map(|input|input.value_view().clone())).collect();
    let previous_residents=ACCEPTED_RESIDENT_SET.with(|set|std::mem::replace(&mut *set.borrow_mut(),resident_views));
    let resident_reads=RESIDENT_READS.with(|reads|std::mem::take(&mut *reads.borrow_mut()));
    Recording(Some((previous,reads,previous_residents,resident_reads)))
}
#[cfg(test)]
impl Drop for Recording {
    fn drop(&mut self) {
        let Some((previous,reads_before,previous_residents,resident_reads_before))=self.0.take() else {return;};
        let residents=RESIDENT_READS.with(|reads|std::mem::replace(&mut *reads.borrow_mut(),resident_reads_before));
        let wanted=ACCEPTED_RESIDENT_SET.with(|set|std::mem::replace(&mut *set.borrow_mut(),previous_residents));
        ACCEPTED_READ_SET.with(|set|READS.with(|reads| {
            let reads=std::mem::replace(&mut *reads.borrow_mut(),reads_before);
            let mut unexpected:Vec<_>=reads.iter().filter(|read|!set.borrow().iter().any(|key|key.matches(read)))
                .map(|key|match key {
                    Key::Image(_,coordinate)=>format!("image {coordinate:?}"),
                    Key::PaintBase(_,offset,coordinate)=>format!("base offset={offset:?} tile={coordinate:?}"),
                    Key::Raster(_,_,_,descriptor)=>format!("raster {descriptor:?}"),
                }).collect();
            unexpected.extend(residents.iter().filter(|view|!wanted.contains(view)).map(|_|"resident view outside accepted record".to_string()));
            *set.borrow_mut()=previous;
            ACCEPTED_READ_RESULTS.with(|results|if let Some(results)=results.borrow_mut().as_mut() {results.push((reads.len()+residents.len(),unexpected));});
        }));
    }
}

impl Key {
    fn base(base:&layer_core::authored::PaintBase,coordinate:[u32;2])->Self {
        if base.offset.iter().all(|value|value%PAGE_SIZE==0) {Self::Image(Arc::downgrade(base.image.storage()),std::array::from_fn(|axis|coordinate[axis]-base.offset[axis]/PAGE_SIZE))}
        else {Self::PaintBase(Arc::downgrade(base.image.storage()),base.offset,coordinate)}
    }
    fn raster(blob: &TileBlob, space: RgbSpace, destination: RgbSpace) -> Self {
        Self::Raster(RasterIdentity::of(blob), space, destination, blob.descriptor)
    }
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Image(a, x), Self::Image(b, y)) => a.ptr_eq(b) && x == y,
            (Self::PaintBase(a, x, p), Self::PaintBase(b, y, q)) => a.ptr_eq(b) && x == y && p == q,
            (Self::Raster(a, x, d, p), Self::Raster(b, y, e, q)) => a == b && x == y && d == e && p == q,
            _ => false,
        }
    }
    fn samples(&self, destination: RgbSpace) -> Option<Samples> {
        match self {
            Self::Image(source, coordinate) => {
                let source = source.upgrade()?;
                let ColorProfile::Builtin(space) = source.interpretation.profile else { return None; };
                if source.interpretation.channels == SourceChannels::Cmyk || source.interpretation.depth.is_float() { return None; }
                Some(Samples { data: builtin_settings(&source, *coordinate, destination)?, space })
            }
            Self::Raster(_, space, destination, descriptor) if descriptor.channels > 1 && !descriptor.depth().is_float()
                || crate::object_image_mips::native_scalar(*descriptor) => {
                Some(Samples { data: raster_settings(*descriptor, *space, *destination), space: *space })
            }
            _ => None,
        }
    }
}
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Representation { Unpacked, Unorm8, Packed16, Srgb8, Scalar8 }
impl Representation {
    fn for_format(format:wgpu::TextureFormat)->Self {
        match format {wgpu::TextureFormat::Rgba8Unorm=>Self::Unorm8,wgpu::TextureFormat::Rg32Uint=>Self::Packed16,wgpu::TextureFormat::R8Unorm=>Self::Scalar8,_=>Self::Unpacked}
    }
    fn format(self)->wgpu::TextureFormat {
        match self {Self::Unorm8|Self::Srgb8=>wgpu::TextureFormat::Rgba8Unorm,Self::Packed16=>wgpu::TextureFormat::Rg32Uint,
            Self::Scalar8=>wgpu::TextureFormat::R8Unorm,Self::Unpacked=>wgpu::TextureFormat::Rgba32Float}
    }
}
#[repr(u32)]
#[derive(Clone, Copy)]
enum TransferCurve { Srgb=0, AdobeRgb=2, ProPhoto=3 }
impl From<RgbSpace> for TransferCurve {
    fn from(space:RgbSpace)->Self {match space {RgbSpace::Srgb|RgbSpace::DisplayP3=>Self::Srgb,RgbSpace::AdobeRgb=>Self::AdobeRgb,RgbSpace::ProPhoto=>Self::ProPhoto}}
}
#[repr(C,align(16))]
#[derive(Clone, Copy)]
pub(crate) struct SourceColor {
    red:[f32;4],green:[f32;4],blue:[f32;4],
    premultiplied:u32,integer_max:f32,extent:[f32;2],
    float_bits:u32,identity:u32,scalar:u32,scalar_scale:f32,
    representation:Representation,display:u32,transfer:TransferCurve,padding:u32,
}
impl SourceColor {
    fn space(self)->RgbSpace {match self.transfer {TransferCurve::AdobeRgb=>RgbSpace::AdobeRgb,TransferCurve::ProPhoto=>RgbSpace::ProPhoto,_=>RgbSpace::Srgb}}
    pub(crate) fn prepared_channels(self)->usize {if self.representation==Representation::Scalar8 {1}else {4}}
    fn input_format(self)->wgpu::TextureFormat {
        match self.representation {
            Representation::Scalar8=>wgpu::TextureFormat::R8Unorm,
            Representation::Unorm8 if self.scalar==0=>wgpu::TextureFormat::Rgba8Unorm,
            Representation::Unorm8=>wgpu::TextureFormat::Rgba8Uint,
            Representation::Packed16 if self.scalar==0=>wgpu::TextureFormat::Rg32Uint,
            Representation::Packed16=>wgpu::TextureFormat::Rgba16Uint,
            _ if self.float_bits!=0=>wgpu::TextureFormat::Rgba32Uint,
            _=>wgpu::TextureFormat::Rgba16Uint,
        }
    }
    pub(crate) fn write_uniform(self,bytes:&mut [u8]) {
        let mut words=[0;24];
        for (output,value) in words[..12].iter_mut().zip(self.red.into_iter().chain(self.green).chain(self.blue)) {*output=value.to_bits();}
        words[12..].copy_from_slice(&[self.premultiplied,self.integer_max.to_bits(),self.extent[0].to_bits(),self.extent[1].to_bits(),
            self.float_bits,self.identity,self.scalar,self.scalar_scale.to_bits(),self.representation as u32,self.display,self.transfer as u32,self.padding]);
        for (output,word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {*output=word.to_ne_bytes();}
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Samples { data:SourceColor,space:RgbSpace }
impl Samples {
    pub(crate) fn for_source(source:&SourceImage,coordinate:[u32;2],destination:RgbSpace)->Option<Self> {
        let ColorProfile::Builtin(space)=source.interpretation.profile else {return None;};
        if source.interpretation.depth.is_float() {return None;}
        Some(Self {data:builtin_settings(source,coordinate,destination)?,space})
    }
    pub(crate) fn format(self)->wgpu::TextureFormat {self.data.representation.format()}
    fn parameters(mut self,format:wgpu::TextureFormat)->SourceColor {
        self.data.representation=Representation::for_format(format);
        self.data
    }
    pub(crate) fn display_parameters(mut self)->SourceColor {
        self.data.display=1;
        if self.srgb_view() {self.data.representation=Representation::Srgb8;}
        self.data
    }
    pub(crate) fn srgb_view(self)->bool {self.data.representation==Representation::Unorm8 && matches!(self.space,RgbSpace::Srgb|RgbSpace::DisplayP3)}
}

#[derive(Clone)]
pub(crate) struct Lease { owner:Arc<dyn Send+Sync>,_encoded:Option<Arc<Pin>>,read:Option<Arc<Read>> }
#[derive(Clone,Default)]
pub(crate) struct BrushResidents {
    pub persistent:Vec<crate::resident::Resident<RawTile>>,
    pub preview:Option<Vec<crate::resident::Resident<RawTile>>>,
}
#[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub(crate) enum BrushState {Coverage(u32,bool),Start(layer_core::StrokeId)}
pub(crate) type PreparedState=std::collections::BTreeMap<(SourceTarget,[u32;2],BrushState),BrushResidents>;
pub(crate) type PreparedBrush=std::collections::BTreeMap<Address,BrushResidents>;
#[derive(Clone,Default)]
pub(crate) struct AcceptedInputs {brush:Option<Arc<PreparedBrush>>,brush_state:Option<Arc<PreparedState>>,unit:Option<InputUnit>,leases:Vec<Lease>,placements:PlacementSet,decisions:Decisions,declaring:Option<Box<(Inputs,Declaration)>>,objects_refusal:Option<crate::residency::Blocked>,class:Option<crate::residency::Class>}
impl std::ops::Deref for AcceptedInputs {type Target=[Lease];fn deref(&self)->&Self::Target {&self.leases}}
impl IntoIterator for AcceptedInputs {
    type Item=Lease;type IntoIter=std::vec::IntoIter<Lease>;
    fn into_iter(self)->Self::IntoIter {self.leases.into_iter()}
}
impl From<Vec<Lease>> for AcceptedInputs {fn from(leases:Vec<Lease>)->Self {Self {leases,..Default::default()}}}
impl AcceptedInputs {
    pub(crate) fn prepare_brush(_: &crate::raster::staging::BrushPreparation,residents:Arc<PreparedBrush>,state:Arc<PreparedState>)->Self {
        Self {brush:Some(residents),brush_state:Some(state),..Default::default()}
    }
    pub(crate) fn brush_color(&mut self,r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2],
        preview:Option<PreviewStage>,receipt:&crate::submission::Submission,
    )->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.brush_plane(r,(target,RasterPlane::Color,coordinate),preview,receipt)
    }
    fn brush_plane(&mut self,r:&WgpuRasterizer,address:Address,
        preview:Option<PreviewStage>,receipt:&crate::submission::Submission,
    )->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        let (target,plane,coordinate)=address;
        let inputs=self.brush.as_ref().and_then(|inputs|inputs.get(&address))
            .ok_or(GpuRasterError::Invariant("brush input is not prepared"))?;
        let predicted=preview.filter(|&stage|inputs.preview.is_some() && r.preview_declaration(target).is_none_or(|declaration|declaration.holds(coordinate,stage)));
        let family=predicted.and(inputs.preview.as_ref()).unwrap_or(&inputs.persistent);
        let read=if family.is_empty() {None}else {
            let expected=match predicted {
                Some(stage)=>r.preview_expected(target,plane,coordinate,stage),
                None=>r.current_raster_version(target,plane,coordinate),
            }.map_err(crate::prepared_brush_error)?;
            Some(family.iter().find_map(|resident|resident.read(&expected,Some(receipt)))
                .ok_or(GpuRasterError::Invariant("prepared brush input version is not readable"))?)
        };
        resolve(&self.leases,self.decisions.choose_resident(address,read))
    }
    pub(crate) fn brush_state(&self,target:SourceTarget,coordinate:[u32;2],state:BrushState,preview:bool,
        expected:&layer_core::raster::ContentVersion,receipt:&crate::submission::Submission,
    )->Result<(source_access::Sampled<RawTile>,crate::resident::Input),GpuRasterError> {
        let input=self.brush_state.as_ref().and_then(|inputs|inputs.get(&(target,coordinate,state)))
            .ok_or(GpuRasterError::Invariant("brush state input is not prepared"))?;
        let family=if preview {input.preview.as_ref().unwrap_or(&input.persistent)}else {&input.persistent};
        let read=family.iter().find_map(|resident|resident.read(expected,Some(receipt)))
            .ok_or(GpuRasterError::Invariant("prepared brush state version is not readable"))?;
        #[cfg(test)] if ACCEPTED_READ_RESULTS.with(|results|results.borrow().is_some()) {RESIDENT_READS.with(|reads|reads.borrow_mut().push(read.value().view.clone()));}
        Ok((source_access::Sampled::new(read.value().clone(),read.complete()),read.input()))
    }
    pub(crate) fn for_unit(mut self,unit:InputUnit)->Result<Self,GpuRasterError> {merge_unit(&mut self.unit,Some(unit))?;Ok(self)}
    pub(crate) fn unit(&self)->Option<InputUnit> {self.unit}
    pub(crate) fn decode_class(&self)->crate::residency::Class {self.class.unwrap_or(crate::residency::Class::Visible)}
    pub(crate) fn check_unit(&self,unit:InputUnit)->Result<(),GpuRasterError> {
        debug_assert_eq!(self.unit,Some(unit),"accepted source unit differs from its consumer");
        if self.unit==Some(unit) {Ok(())}else {Err(GpuRasterError::Invariant("accepted source unit differs from its consumer"))}
    }
    pub(crate) fn take_for(slot:&mut Option<Self>,unit:InputUnit)->Option<Self> {slot.take().filter(|inputs|inputs.unit==Some(unit))}
    pub(crate) fn declare(inputs:Inputs,declaration:Declaration)->Self {Self {declaring:Some(Box::new((inputs,declaration))),..Default::default()}}
    pub(crate) fn declaring(&self)->bool {self.declaring.is_some()}
    pub(in crate::scene) fn declare_object(&mut self,request:super::objects::CollectionJob) {
        if let Some(declaring)=self.declaring.as_deref_mut() {declaring.0.declare_object(request);}
    }
    pub(in crate::scene) fn fall_back_objects(&mut self,refusal:crate::residency::Blocked) {self.objects_refusal=Some(refusal);}
    pub(in crate::scene) fn objects_fall_back(&self)->bool {self.objects_refusal.is_some()}
    pub(in crate::scene) fn objects_refusal(&self)->Option<&crate::residency::Blocked> {self.objects_refusal.as_ref()}
    pub(crate) fn declared(self)->Result<Inputs,GpuRasterError> {
        let (inputs,declaration)=*self.declaring.ok_or(GpuRasterError::Invariant("source declaration is missing"))?;
        declaration.failure.map_or(Ok(inputs),Err)
    }
    fn placeholder(r:&WgpuRasterizer,plane:RasterPlane)->source_access::SourceRead {
        let tile=if plane==RasterPlane::Color {RawTile {texture:r.empty_texture.clone().into(),view:r.empty_view.clone()}}
            else {RawTile {texture:r.empty_scalar_texture.clone().into(),view:r.empty_scalar_view.clone()}};
        source_access::SourceRead::resident(tile,true)
    }
    fn decide(&mut self,r:&WgpuRasterizer,address:Address,raw:Option<bool>,decide:impl FnOnce(&mut Inputs,&Declaration)->Result<(),GpuRasterError>)
        ->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        let Some(declaring)=self.declaring.as_deref_mut() else {return self.reads(address);};
        let (inputs,declaration)=declaring;
        let raw=raw.unwrap_or(declaration.raw.is_some());
        let result=match inputs.decisions.0.get(&address) {
            Some((kind,_))=> {debug_assert_eq!(*kind,raw,"an accepted source decision is read by another decider");
                if *kind==raw {Ok(())}else {Err(GpuRasterError::Invariant("an accepted source decision is read by another decider"))}},
            None=>decide(inputs,declaration),
        };
        if let Err(error)=result {declaration.failure.get_or_insert_with(||error.clone());return Err(error);}
        let choices=inputs.decisions.0.get(&address).map(|(_,choices)|choices)
            .ok_or(GpuRasterError::Invariant("accepted source input is missing"))?;
        Ok(choices.each_ref().map(|choice|choice.as_ref().map(|_|Self::placeholder(r,address.1))))
    }
    pub(in crate::scene) fn reads_any(&self,views:&[&wgpu::TextureView])->bool {self.decisions().reads_any(views)}
    pub(in crate::scene) fn reads_target(&self,target:SourceTarget)->bool {self.decisions().reads_target(target)}
    fn decisions(&self)->&Decisions {self.declaring.as_ref().map_or(&self.decisions,|declaring|&declaring.0.decisions)}
    pub(in crate::scene) fn declare_watercolor_stencils(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget)->Result<(),GpuRasterError> {
        let tiles=self.decisions().0.keys().filter(|(id,plane,_)|*id==target && *plane==RasterPlane::Color).map(|(_,_,coordinate)|*coordinate).collect::<Vec<_>>();
        for coordinate in tiles.into_iter().flat_map(super::watercolor_stencil).flatten() {
            self.color(r,scene,target,coordinate)?;
            self.scalar(r,scene,target,RasterPlane::WatercolorWetness,coordinate)?;
        }
        Ok(())
    }
    pub(crate) fn sole_color(&self,target:SourceTarget,coordinate:[u32;2])->Option<&crate::resident::Input> {
        match self.decisions().0.get(&(target,RasterPlane::Color,coordinate)) {Some((_,[Some(Selected::Resident(_,witness)),None]))=>Some(witness),_=>None}
    }
    pub(crate) fn ground(&self,target:SourceTarget,coordinate:[u32;2])->Option<Ground> {
        match self.decisions().0.get(&(target,RasterPlane::Color,coordinate))? {
            (_,[None,None])=>Some(Ground(None)),(_,[Some(Selected::Decoded(key)),None])=>Some(Ground(Some(key.clone()))),_=>None,
        }
    }
    pub(in crate::scene) fn reads_natively(&self,target:SourceTarget,coordinate:[u32;2])->bool {
        self.decisions.0.get(&(target,RasterPlane::Color,coordinate)).and_then(|(_,choices)|resolve(&self.leases,choices).ok())
            .is_some_and(|reads|reads.iter().flatten().any(|read|read.format()==wgpu::TextureFormat::Rgba8Unorm))
    }
    pub(crate) fn witnesses(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->Vec<crate::resident::Input> {
        self.decisions().0.get(&(target,plane,coordinate)).into_iter().flat_map(|(_,choices)|choices)
            .filter_map(|choice|match choice {Some(Selected::Resident(_,witness))=>Some(witness.clone()),_=>None}).collect()
    }
    pub(crate) fn level(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->u32 {
        self.decisions().0.get(&(target,plane,coordinate)).and_then(|(_,[base,overlay])|overlay.as_ref().or(base.as_ref())).map_or(0,Selected::level)
    }
    pub(crate) fn color(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,coordinate:[u32;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.color_for(r,scene,target,coordinate,if r.stamp_overlay_touches(target,coordinate) {SourceUse::Native}else {SourceUse::Exact})
    }
    pub(crate) fn exact_color(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,coordinate:[u32;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.color_for(r,scene,target,coordinate,SourceUse::Exact)
    }
    pub(crate) fn native_color(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,coordinate:[u32;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.color_for(r,scene,target,coordinate,SourceUse::Native)
    }
    fn color_for(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,coordinate:[u32;2],use_:SourceUse)->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        let address=(target,RasterPlane::Color,coordinate);
        let reads=self.decide(r,address,None,|inputs,declaration|match declaration.raw {
            Some(_)=>declaration.raw_color(inputs,r,target,coordinate,use_),
            None=>inputs.color(r,scene,declaration,target,coordinate,use_),
        })?;
        if use_==SourceUse::Exact && let Some((inputs,_))=self.declaring.as_deref_mut() {inputs.require_exact(address);}
        Ok(reads)
    }
    pub(crate) fn raw_color(&mut self,r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.raw_color_for(r,target,coordinate,SourceUse::Exact)
    }
    pub(crate) fn raw_native_color(&mut self,r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2])->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        self.raw_color_for(r,target,coordinate,SourceUse::Native)
    }
    fn raw_color_for(&mut self,r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2],use_:SourceUse)->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        let address=(target,RasterPlane::Color,coordinate);
        let reads=self.decide(r,address,Some(true),|inputs,declaration|declaration.raw_color(inputs,r,target,coordinate,use_))?;
        if use_==SourceUse::Exact && let Some((inputs,_))=self.declaring.as_deref_mut() {inputs.require_exact(address);}
        Ok(reads)
    }
    pub(crate) fn raw_scalar(&mut self,r:&WgpuRasterizer,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->Result<Option<source_access::SourceRead>,GpuRasterError> {
        self.decide(r,(target,plane,coordinate),Some(true),|inputs,declaration|inputs.raw_scalar(r,target,plane,coordinate,declaration.wanted.as_deref(),declaration.consumer.as_ref())).map(|[input,_]|input)
    }
    pub(crate) fn scalar(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->Result<Option<source_access::SourceRead>,GpuRasterError> {
        self.decide(r,(target,plane,coordinate),None,|inputs,declaration|match declaration.raw {
            Some(_)=>inputs.raw_scalar(r,target,plane,coordinate,declaration.wanted.as_deref(),declaration.consumer.as_ref()),
            None=>inputs.scalar(r,scene,declaration,target,plane,coordinate),
        }).map(|[input,_]|input)
    }
    pub(crate) fn mask(&mut self,r:&WgpuRasterizer,target:SourceTarget,source:&CoverageSource,coordinate:[u32;2])->Result<Option<source_access::SourceRead>,GpuRasterError> {
        self.decide(r,(target,RasterPlane::Mask,coordinate),Some(false),|inputs,declaration|inputs.mask(r,declaration.wanted()?,declaration.consumer.as_ref(),target,source,coordinate))
            .map(|[input,_]|input)
    }
    pub(crate) fn image(&mut self,r:&WgpuRasterizer,source:&Arc<SourceImage>,coordinate:[u32;2])->Result<source_access::SourceRead,GpuRasterError> {
        let Some(declaring)=self.declaring.as_deref_mut() else {return accepted_image(&self.leases,source,coordinate);};
        declaring.0.image(source,coordinate,r.document_color().space);
        Ok(Self::placeholder(r,RasterPlane::Color))
    }
    fn selection(&self,address:Address)->Result<&[Option<Selected>;2],GpuRasterError> {
        let selected=self.decisions.0.get(&address);
        #[cfg(test)]
        if selected.is_none() {crate::test_support::PassCounts {source_input_misses:1,..Default::default()}.record();}
        debug_assert!(selected.is_some(),"accepted input is missing");
        selected.map(|(_,choices)|choices).ok_or(GpuRasterError::Invariant("accepted source input is missing"))
    }
    fn reads(&self,address:Address)->Result<[Option<source_access::SourceRead>;2],GpuRasterError> {
        resolve(&self.leases,self.selection(address)?)
    }
    pub(crate) fn track(self,encoder:&mut crate::submission::CommandEncoder) {
        if self.leases.is_empty() && self.decisions.0.is_empty() && self.placements.is_empty() {return;}
        Lease::track(self.leases,encoder);
        let placements=self.placements;
        let witnesses=resident_witnesses(self.decisions.0.into_values());
        encoder.hold((placements,witnesses));
    }
    pub(crate) fn release(self,sources:&DecodedTiles,device:&crate::PipelineDevice,queue:&wgpu::Queue,in_flight:bool)->bool {
        let Self {leases,placements,decisions,..}=self;
        sources.consumed_leases(&leases);
        let released=!leases.is_empty() || !placements.is_empty()
            || decisions.0.values().flat_map(|(_,choices)|choices.iter().flatten()).any(|choice|matches!(choice,Selected::Resident(..)));
        if released && in_flight {
            let pins=leases.into_iter().map(|lease|(lease.owner,lease._encoded)).collect::<Vec<_>>();
            let (witnesses,hold)=(resident_witnesses(decisions.0.into_values()),sources.decoded.heap().retire());
            device.on_queue_done(queue,move|| {drop((pins,placements,witnesses));drop(hold);});
        }
        released
    }
    #[expect(clippy::too_many_arguments,reason="A contact refresh names its scene, target, planes, tiles and the brush's persistent writes")]
    pub(in crate::scene) fn refresh_contact(&mut self,r:&WgpuRasterizer,scene:SceneView<'_>,target:SourceTarget,planes:&[RasterPlane],tiles:std::collections::BTreeSet<[u32;2]>,
        persistent:&std::collections::BTreeSet<[u32;2]>,encoder:&mut crate::submission::CommandEncoder,
    )->bool {
        let consumer=encoder.submission();
        let mut written=Vec::new();
        let unwritten:Vec<_>=tiles.into_iter().filter(|coordinate| {
            let decided:Option<Vec<_>>=planes.iter().map(|plane|written_choices(r,scene,target,*plane,*coordinate,persistent.contains(coordinate),&consumer)
                .map(|choices|((target,*plane,*coordinate),(false,choices)))).collect();
            decided.map(|decided|written.extend(decided)).is_none()
        }).collect();
        let declared=declare(Default::default(),Declaration::current(Some(consumer)),|accepted| {
            for coordinate in &unwritten {
                #[cfg(test)] crate::test_support::PassCounts {contact_declarations:1,..Default::default()}.record();
                for plane in planes {
                    if *plane==RasterPlane::Color {accepted.color(r,scene,target,*coordinate)?;}else {accepted.scalar(r,scene,target,*plane,*coordinate)?;}
                }
            }
            Ok(())
        });
        let Some(fresh)=declared.ok().filter(Inputs::resident) else {return false;};
        let replaced=resident_witnesses(fresh.decisions.0.into_iter().chain(written).filter_map(|(address,choice)|self.decisions.0.insert(address,choice)));
        encoder.hold(replaced);
        true
    }
    pub(in crate::scene) fn adopt(&mut self,other:Self,encoder:&mut crate::submission::CommandEncoder)->Result<(),GpuRasterError> {
        for (address,choice) in other.decisions.0 {self.decisions.0.entry(address).or_insert(choice);}
        let mut replaced=Vec::new();
        for input in other.leases {
            match self.leases.iter_mut().find(|held|Arc::ptr_eq(&held.owner,&input.owner)) {
                None=>self.leases.push(input),
                Some(held) if input.read.as_ref().is_some_and(|read|read.tile.texture.format()==wgpu::TextureFormat::Rgba32Float)=>replaced.push(std::mem::replace(held,input)),
                Some(_)=>{},
            }
        }
        Lease::track(replaced,encoder);
        self.placements.extend(other.placements)
    }
    pub(in crate::scene) fn overlay(&mut self,current:&Self) {
        for (address,choice) in &mut self.decisions.0 {if let Some(held)=current.decisions.0.get(address) {choice.clone_from(held);}}
    }
    pub(crate) fn hold<T:Send+Sync+'static>(&mut self,owner:Arc<T>) {
        let owner:Arc<dyn Send+Sync>=owner;
        if !self.leases.iter().any(|old|Arc::ptr_eq(&old.owner,&owner)) {self.leases.push(Lease {owner,_encoded:None,read:None});}
    }
    pub(in crate::scene) fn placement(&self,target:SourceTarget)->Result<Arc<super::placement::Placement>,GpuRasterError> {
        self.declaring.as_ref().map_or(&self.placements,|declaring|&declaring.0.placements).get(&target).cloned()
            .ok_or(GpuRasterError::Invariant("accepted source placement is missing"))
    }
    fn placements_mut(&mut self)->&mut PlacementSet {self.declaring.as_deref_mut().map_or(&mut self.placements,|declaring|&mut declaring.0.placements)}
    pub(in crate::scene) fn translated<T>(&mut self,origin:[i64;2],evaluate:impl FnOnce(&mut Self)->T)->T {
        if origin==[0;2] {return evaluate(self);}
        let held=std::mem::take(self.placements_mut());
        *self.placements_mut()=held.translated(origin);
        let value=evaluate(self);
        *self.placements_mut()=held;
        value
    }
    pub(crate) fn extend(&mut self,other:Self)->Result<(),GpuRasterError> {
        merge_unit(&mut self.unit,other.unit)?;
        self.class=match (self.class,other.class) {(Some(a),Some(b))=>Some(a.min(b)),(a,b)=>a.or(b)};
        if self.objects_refusal.is_none() {self.objects_refusal=other.objects_refusal;}
        self.placements.extend(other.placements)?;
        self.decisions.extend(other.decisions)?;
        for input in other.leases {
            if let Some(held)=self.leases.iter_mut().find(|held|Arc::ptr_eq(&held.owner,&input.owner)) {
                if let (Some(a),Some(b))=(&held.read,&input.read) {
                    let compatible=a.key.matches(&b.key) && a.tile.view==b.tile.view && a.tile.texture.format()==b.tile.texture.format();
                    debug_assert!(compatible,"incompatible accepted source storage");
                    if !compatible {return Err(GpuRasterError::Invariant("incompatible accepted source storage"));}
                }else if held.read.is_none() && input.read.is_some() {*held=input;}
            }else {self.leases.push(input);}
        }
        Ok(())
    }
    pub(crate) fn cpu_bytes(&self)->u64 {
        (self.leases.capacity()*std::mem::size_of::<Lease>()+self.decisions.0.len()*std::mem::size_of::<(Address,(bool,[Option<Selected>;2]))>()+self.placements.len()*std::mem::size_of::<(SourceTarget,Arc<super::placement::Placement>)>()
            +self.placements.len()*std::mem::size_of::<super::placement::Placement>()+self.iter().filter_map(|input|input.read.as_ref()).map(|read|
            std::mem::size_of::<Read>()+2*std::mem::size_of::<usize>()+read.pending.capacity()*std::mem::size_of::<Arc<PendingTile>>()).sum::<usize>()) as u64
    }
    pub(crate) fn contains(&self,inputs:&Inputs)->bool {
        inputs.tiles.iter().all(|(key,_,_,_)|self.iter().any(|input|input.read.as_ref().is_some_and(|read|read.key.matches(key))))
            && inputs.decisions.0.iter().all(|(address,(raw,choices))|self.decisions.0.get(address).is_some_and(|(kind,held)|raw==kind && choices.iter().zip(held).all(|(a,b)|match (a,b) {(None,None)=>true,(Some(a),Some(b))=>a.matches(b),_=>false})))
    }
    pub(crate) fn decoding_image(&self,source:&Arc<SourceImage>,coordinate:[u32;2])->bool {
        let key=Key::Image(Arc::downgrade(source),coordinate);
        self.leases.iter().filter_map(|input|input.read.as_ref()).any(|read|read.key.matches(&key) && !read.source().ready())
    }
    pub(crate) fn retain(&mut self,inputs:&Inputs) {
        self.leases.retain(|input|input.read.as_ref().is_some_and(|read|inputs.tiles.iter().any(|(key,_,_,_)|read.key.matches(key))));
        self.placements.retain(&inputs.placements);
        self.decisions.0.retain(|key,_|inputs.decisions.0.contains_key(key));
    }
    pub(crate) fn finish_image(&mut self,cache:&DecodedTiles,source:&Arc<SourceImage>,coordinate:[u32;2]) {
        let key=Key::Image(Arc::downgrade(source),coordinate);
        self.leases.retain(|input| {
            let Some(read)=input.read.as_ref().filter(|read|read.key.matches(&key)) else {return true;};
            cache.consumed(std::iter::once(&read.tile.view));
            false
        });
    }
    pub(crate) fn decodes(&self)->Vec<crate::object_image_mips::DecodeKey> {
        self.iter().filter_map(|input|input.read.as_ref()).flat_map(|read|&read.pending).filter(|pending|!pending.ready()).filter_map(|pending|pending.decode()).collect()
    }
    pub(crate) fn ready_for(&self,inputs:&Inputs)->bool {
        inputs.tiles.iter().all(|(key,_,_,_)|self.iter().filter_map(|input|input.read.as_ref())
            .any(|read|read.key.matches(key) && read.pending.iter().all(|pending|pending.ready())))
    }
    pub(crate) fn pending(&self)->impl Iterator<Item=&Arc<PendingTile>> {
        self.iter().filter_map(|lease|lease.read.as_ref()).flat_map(|read|&read.pending)
    }
    pub(crate) fn consumed(&self,cache:&DecodedTiles)->Vec<ConsumedTile> {
        self.iter().filter_map(|lease|lease.read.as_ref()).filter(|read|!read.pending.is_empty() || read.assembly.as_ref().is_some_and(|assembly|!assembly.recorded()))
            .flat_map(|read|read.assembly.iter().flat_map(|assembly|assembly.sources()).chain([&read.tile.view])).filter_map(|view|cache.consumed_tile(view)).collect()
    }
    pub(crate) fn failure(&self,r:&WgpuRasterizer)->Option<String> {
        self.pending().find_map(|pending|pending.failure(r))
    }
    pub(crate) fn encode(&self,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,class:crate::residency::Class)->Result<bool,GpuRasterError> {
        for read in self.iter().filter_map(|lease|lease.read.as_ref()) {if !read.source().encode(r,encoder,class)? {return Ok(false);}}
        Ok(true)
    }
    pub(in crate::scene) fn load(&self,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,target:SourceTarget)->Result<std::collections::BTreeSet<[u32;2]>,GpuRasterError> {
        let class=self.decode_class();
        let pending=|result:Result<bool,GpuRasterError>|match result {Err(error) if error.is_preparation_pending()=>Ok(false),result=>result};
        let mut waiting=Vec::new();
        for read in self.iter().filter_map(|lease|lease.read.as_ref()).filter(|read|!read.recorded()) {
            let mut decoded=true;
            for tile in read.pending.iter().filter(|tile|!tile.recorded()) {decoded&=pending(tile.prepare(r,class))? && tile.ready();}
            if !decoded || !pending(read.source().encode(r,encoder,class))? {waiting.push(&read.key);}
        }
        if waiting.is_empty() {return Ok(Default::default());}
        Ok(self.decisions.0.iter().filter(|((id,..),(_,choices))|*id==target
            && choices.iter().flatten().any(|choice|matches!(choice,Selected::Decoded(key) if waiting.iter().any(|held|held.matches(key)))))
            .map(|((_,_,coordinate),_)|*coordinate).collect())
    }
    pub(crate) fn raise(&mut self,r:&WgpuRasterizer,class:crate::residency::Class) {
        if self.class.is_some_and(|held|held<=class) {return;}
        self.class=Some(class);
        let cache=r.source_tiles.borrow();
        for read in self.leases.iter().filter_map(|lease|lease.read.as_ref()) {
            read.assembly.iter().flat_map(|assembly|assembly.sources()).chain([&read.tile.view]).for_each(|view|cache.stamp(view,class));
        }
    }
    pub(crate) fn prepare(&self,r:&mut WgpuRasterizer)->Result<bool,GpuRasterError> {self.prepare_at(r,Some(self.class.unwrap_or(crate::residency::Class::Visible)))}
    pub(crate) fn prepare_at(&self,r:&mut WgpuRasterizer,class:Option<crate::residency::Class>)->Result<bool,GpuRasterError> {
        if r.snapshot_worker && cfg!(not(target_arch="wasm32")) {return Ok(true);}
        let mut ready=true;
        for read in self.iter().filter_map(|input|input.read.as_ref()) {
            for pending in read.pending.iter().filter(|_|class.is_some()) {match pending.prepare(r,class.unwrap()) {
                Ok(_)=>{},Err(error) if error.is_preparation_pending()=>ready=false,Err(error)=>return Err(error),
            }}
        }
        Ok(ready && self.iter().filter_map(|input|input.read.as_ref()).all(|read|read.pending.iter().all(|pending|pending.ready())))
    }
}
struct PaintBaseCopy {
    source: RawTile,
    source_origin: [u32; 2],
    origin: [u32; 2],
    extent: [u32; 2],
}

pub(crate) struct PaintBaseAssembly {
    tile: RawTile,
    copies: Vec<PaintBaseCopy>,
    dependencies:Vec<Arc<PendingTile>>,
    _leases:Vec<Lease>,
    write: crate::submission::CacheWrite,
}

impl PaintBaseAssembly {
    pub(super) fn recorded(&self)->bool {self.write.recorded()}
    pub(crate) fn sources(&self)->impl Iterator<Item=&wgpu::TextureView> {
        std::iter::once(&self.tile.view).chain(self.copies.iter().map(|copy|&copy.source.view))
    }
    pub(crate) fn encode(&self,r:&WgpuRasterizer,encoder: &mut crate::submission::CommandEncoder) {
        if self.recorded() {return;}
        { let _pass = encoder.color_pass("paint base window", &self.tile.view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)); }
        for copy in &self.copies {
            encoder.copy_texture_to_texture(
                copy.source.texture.copy_at(copy.source_origin),
                self.tile.texture.copy_at(copy.origin),
                wgpu::Extent3d {width:copy.extent[0],height:copy.extent[1],depth_or_array_layers:1},
            );
        }
        self.write.track(encoder);
        r.source_tiles.borrow_mut().finish_base(&self.tile.view);
    }

}


fn plan_paint_base(r: &WgpuRasterizer, base: &layer_core::authored::PaintBase, coordinate: [u32; 2]) -> Result<Option<Read>, GpuRasterError> {
    let key=Key::base(base,coordinate);
    let bounds = source_access::paint_base_bounds(base).intersect(page_rect(coordinate));
    if bounds.is_empty() { return Ok(None); }
    let mut cache = r.source_tiles.borrow_mut();
    if base.offset.iter().all(|v| v % PAGE_SIZE == 0) {
        let source_coordinate = std::array::from_fn(|i| coordinate[i] - base.offset[i] / PAGE_SIZE);
        let (tile, pending) = cache.plan_exact(r, base.image.storage(), source_coordinate)?;
        let (tile, promotion) = cache.promote(r, tile)?;
        return Ok(Some(Read { key, tile, pending: pending.into_iter().chain(promotion).collect(), assembly: None }));
    }
    let (tile, write) = cache.plan_base(r, base, coordinate)?;
    let Some(write)=write else {
        let assembly=cache.base_pending(&tile.view);
        let pending=assembly.as_ref().map_or_else(Vec::new,|assembly|assembly.dependencies.clone());
        return Ok(Some(Read {key,tile,pending,assembly}));
    };
    let _target=cache.lease(&tile.view).unwrap();
    let mut leases=Vec::new();
    let source_bounds = source_access::paint_base_source_bounds(base,coordinate);
    let mut pending = Vec::with_capacity(4);
    let mut copies = Vec::with_capacity(4);
    for source_coordinate in page_coordinates(source_bounds) {
        let overlap = source_bounds.intersect(page_rect(source_coordinate));
        let (source, decode) = cache.plan_exact(r, base.image.storage(), source_coordinate)?;
        let (source, promotion) = cache.promote(r, source)?;
        leases.push(cache.lease(&source.view).unwrap());
        pending.extend(decode.into_iter().chain(promotion));
        copies.push(PaintBaseCopy {
            source, source_origin: [overlap.min_x() % PAGE_SIZE, overlap.min_y() % PAGE_SIZE],
            origin: [overlap.min_x() + base.offset[0] - coordinate[0] * PAGE_SIZE, overlap.min_y() + base.offset[1] - coordinate[1] * PAGE_SIZE],
            extent: [overlap.width(),overlap.height()],
        });
    }
    let assembly=Arc::new(PaintBaseAssembly {tile:RawTile {texture:tile.texture.clone(),view:tile.view.clone()},copies,write,dependencies:pending.clone(),_leases:leases});
    cache.remember_base(&tile.view,assembly.clone());
    Ok(Some(Read {key,tile,pending,assembly:Some(assembly)}))
}

#[derive(Default)]
pub(crate) struct ViewTiles {bounds:PixelRect,centre:[i64;2],screen:usize,composed:Vec<ViewLayer>,working:Option<ViewLayer>,tiled:Vec<ViewLayer>}
type ViewLayer=(SourceTarget,Option<layer_core::authored::PaintBase>);
impl ViewTiles {
    fn place(&self)->(PixelRect,Option<SourceTarget>) {(self.bounds,self.working.as_ref().map(|(target,_)|*target))}
    fn pen_down(&self)->impl Iterator<Item=[u32;2]> {
        let [x,y]=self.centre.map(|value|(value.max(0)/i64::from(2*PAGE_SIZE)) as u32);
        let around=PixelRect::new(x.saturating_sub(1)*PAGE_SIZE,y.saturating_sub(1)*PAGE_SIZE,(x+2)*PAGE_SIZE,(y+2)*PAGE_SIZE).intersect(self.bounds);
        let mut near=page_coordinates(around).collect::<Vec<_>>();
        near.sort_by_key(|coordinate|coordinate.map(|value|i64::from(value*PAGE_SIZE*2+PAGE_SIZE)).iter().zip(self.centre).map(|(at,centre)|(at-centre).pow(2)).sum::<i64>());
        near.into_iter().take(self.screen)
    }
    pub(crate) fn of(packet:crate::FramePacket<'_>,working:Option<layer_core::OccurrenceHandle>,pointer:Option<[f32;2]>,tiled:&[layer_render::TransformTarget])->Self {
        let scene=packet.scene;
        let layer=|handle|scene.source_target(handle).filter(|target|matches!(target,SourceTarget::Paint(_))).map(|target|(target,scene.paint_base(target).cloned()));
        let native=crate::display_mips::view_level(packet.view.document_to_surface,crate::display_mips::MAX_LEVEL)==Some(0);
        let bounds=crate::display_mips::view_bounds(packet.view,packet.document_extent,0).unwrap_or(PixelRect::EMPTY);
        let screen=[packet.view.width_px,packet.view.height_px].map(|side|side.div_ceil(PAGE_SIZE) as usize+1);
        Self {
            bounds,screen:screen[0]*screen[1],
            centre:pointer.map_or([bounds.min_x()+bounds.max_x(),bounds.min_y()+bounds.max_y()].map(i64::from),|pointer|pointer.map(|value|(value*2.) as i64)),
            composed:if native {scene.order().iter().copied().filter(|handle|scene.visible(*handle)).filter_map(layer).collect()}else {Vec::new()},
            working:working.and_then(layer),
            tiled:tiled.iter().filter(|entry|matches!(entry.target,SourceTarget::Paint(_))).map(|entry|(entry.target,scene.paint_base(entry.target).cloned())).collect(),
        }
    }
}
#[derive(Default)]
pub(crate) struct ViewKeys {visible:Vec<Key>,working:Vec<Key>,tiled:Vec<Key>}
impl WgpuRasterizer {
    fn view_input(&self,(target,base):&ViewLayer,coordinate:[u32;2])->Option<(Key,Inputs)> {
        let space=self.document_color().space;let mut input=Inputs::default();
        match self.native_color_tile(*target,coordinate) {
            Ok(Some(blob))=>{let key=Key::raster(&blob,space,space);input.raster_for(blob,space,space,SourceUse::Native);Some((key,input))},
            Ok(None)=>base.as_ref().filter(|base|source_access::paint_base_contains(base,coordinate)).map(|base|{input.base(base,coordinate,space);(Key::base(base,coordinate),input)}),
            Err(_)=>None,
        }
    }
    pub(crate) fn view_keys(&self,view:&ViewTiles)->ViewKeys {
        let keys=|layer,coordinates:Vec<[u32;2]>|coordinates.into_iter().filter_map(move|coordinate|self.view_input(layer,coordinate)).map(|(key,_)|key);
        ViewKeys {
            visible:view.composed.iter().flat_map(|layer|keys(layer,page_coordinates(view.bounds).collect())).collect(),
            working:view.working.iter().flat_map(|layer|keys(layer,view.pen_down().collect())).collect(),
            tiled:view.tiled.iter().flat_map(|layer|keys(layer,page_coordinates(PixelRect::full(self.target_extent(layer.0))).collect())).collect(),
        }
    }
    pub(crate) fn pen_down_warm_due(&self)->bool {
        self.presentable_revision==self.composite_revision && self.source_tiles.borrow().warm_due()
            && self.scale_display.as_ref().is_some_and(|cache|cache.outstanding(self).is_none())
    }
    pub(crate) fn warm_pen_down(&mut self) {
        let display=self.scene_tiers.display.clone();
        let mut warm=Vec::new();
        {
            let tiles=self.source_tiles.borrow();
            if !tiles.steady || tiles.warmed {return;}
            let Some(layer)=&tiles.view.working else {return;};
            let mut room=display.headroom(crate::residency::Class::Prefetch);
            for (key,input) in tiles.view.pen_down().filter_map(|coordinate|self.view_input(layer,coordinate)) {
                if tiles.keyed(&key).is_some_and(|slot|slot.valid.load(Ordering::Acquire)) {continue;}
                let bytes=input.additional_bytes(&tiles);
                if bytes>room {break;}
                room-=bytes;warm.push(input);
            }
        }
        let mut refused=false;
        for input in warm {refused|=matches!(input.request(self,crate::residency::Class::Prefetch),Ok(Requested::Refused));}
        self.source_tiles.get_mut().warmed=!refused || self.moving_decode.as_ref().is_none_or(|(_,queue)|!queue.pending());
    }
}
struct Read {key:Key,tile:RawTile,pending:Vec<Arc<PendingTile>>,assembly:Option<Arc<PaintBaseAssembly>>}
impl Read {
    fn recorded(&self)->bool {self.pending.iter().all(|tile|tile.recorded()) && self.assembly.as_ref().is_none_or(|assembly|assembly.recorded())}
    fn source(&self)->source_access::SourceRead {
        source_access::SourceRead::decoded(self.tile.clone(),self.pending.clone(),self.assembly.clone())
    }
}
impl std::ops::Deref for Lease {type Target=Arc<dyn Send+Sync>;fn deref(&self)->&Self::Target {&self.owner}}
impl From<Arc<()>> for Lease {fn from(owner:Arc<()>)->Self {Self {owner,_encoded:None,read:None}}}
impl Lease {
    pub(crate) fn track(leases:Vec<Self>,encoder:&mut crate::submission::CommandEncoder) {
        let pins=leases.into_iter().map(|lease|(lease.owner,lease._encoded)).collect::<Vec<_>>();
        encoder.hold(pins);
    }
    fn id(&self)->usize {Arc::as_ptr(&self.owner) as *const () as usize}
}
pub(crate) type Credit=std::collections::HashMap<wgpu::TextureFormat,u64>;
#[derive(Default)]
pub(crate) struct Cohort(std::collections::HashMap<usize,(Arc<dyn Send+Sync>,crate::submission::Submission)>);
impl Cohort {
    fn entry(&self,slot:&Slot)->Option<&(Arc<dyn Send+Sync>,crate::submission::Submission)> {
        let pin=slot.pin.lock().unwrap();
        if pin.strong_count()==0 {return None;}
        self.0.get(&(pin.as_ptr() as *const () as usize))
    }
    fn spare(&self,slot:&Slot)->bool {
        self.entry(slot).is_some_and(|(pin,_)|Arc::strong_count(pin)==1 && slot.encoded.as_ref().is_none_or(|encoded|encoded.lock().unwrap().strong_count()==0)
            && (!slot.valid.load(Ordering::Acquire) || slot.ready()))
    }
    pub(crate) fn spare_credit<'a>(&self,cache:&DecodedTiles,steps:impl Iterator<Item=&'a Inputs>)->Credit {self.credit(cache,true,&steps.flat_map(|inputs|inputs.hits(cache)).collect())}
    fn credit(&self,cache:&DecodedTiles,spare:bool,hits:&std::collections::HashSet<usize>)->Credit {
        let mut credit=std::collections::HashMap::new();
        for (_,slot) in cache.slots.iter().enumerate().filter(|(index,slot)|!hits.contains(index) && (self.spare(slot) || !spare && self.entry(slot).is_some())) {
            *credit.entry(slot.layer.format()).or_default()+=1;
        }
        credit
    }
    fn uncovered<'a>(slots:impl Iterator<Item=&'a wgpu::TextureFormat>,credit:&mut Credit)->Vec<wgpu::TextureFormat> {
        slots.filter(|format|credit.get_mut(*format).filter(|count|**count!=0).map(|count|*count-=1).is_none()).copied().collect()
    }
    pub(crate) fn is_empty(&self)->bool {self.0.is_empty()}
    pub(crate) fn merge(&mut self,other:Self) {self.0.extend(other.0);}
    pub(crate) fn workspace<'a>(&self,cache:&DecodedTiles,steps:impl Iterator<Item=&'a Inputs>+Clone)->u64 {
        let hits=steps.clone().flat_map(|inputs|inputs.hits(cache)).collect();
        let needs=steps.map(|inputs|inputs.needs(Some(cache))).collect::<Vec<_>>();
        let step=needs.iter().map(|(_,slots)|slots.iter().copied().map(page_bytes).sum::<u64>()).max().unwrap_or(0);
        let (window,mut taken)=(2*step.max(ARRAY_BYTES),0);
        let slots=needs.iter().flat_map(|(_,slots)|slots).take_while(|format| {let within=taken<window;taken+=page_bytes(**format);within});
        needs.iter().map(|(bytes,_)|*bytes).max().unwrap_or(0)+cache.slot_bytes(Self::uncovered(slots,&mut self.credit(cache,false,&hits)))
    }
    pub(crate) fn in_flight(&self)->Option<crate::submission::Submission> {self.0.values().map(|(_,read)|read).find(|read|read.pending()).cloned()}
    pub(crate) fn read(&mut self,inputs:&AcceptedInputs,submission:&crate::submission::Submission) {
        for lease in inputs.leases.iter().filter(|lease|lease.read.is_some()) {self.0.insert(lease.id(),(lease.owner.clone(),submission.clone()));}
    }
}
struct Slot {
    charge: Arc<std::sync::Mutex<crate::residency::Charge>>,
    key: Option<Key>,
    layer: Layer,
    view: wgpu::TextureView,
    created: u64,
    valid: Arc<std::sync::atomic::AtomicBool>,
    lease: Arc<crate::residency::Lease>,
    pin: std::sync::Mutex<Weak<SlotPin>>,
    encoded:Option<std::sync::Mutex<Weak<Pin>>>,
    samples: Option<Samples>,
    pending: Option<Arc<PendingTile>>,
    assembly: Option<Arc<PaintBaseAssembly>>,
    used: std::sync::atomic::AtomicU64,
}
struct SlotPin(std::sync::Mutex<crate::residency::Charge>);
pub(crate) struct Seat {
    reservation:Option<crate::residency::Reservation>,
    paid:Weak<std::sync::Mutex<crate::residency::Charge>>,
}
impl Seat {
    fn return_charge(&mut self)->Option<crate::residency::Reservation> {
        let reservation=self.reservation.take()?;
        let Some(charge)=self.paid.upgrade() else {return Some(reservation);};
        charge.lock().unwrap().absorb(reservation.charge());
        None
    }
    pub(crate) fn release(mut self)->Option<crate::residency::Reservation> {self.return_charge()}
}
impl Drop for Seat {
    fn drop(&mut self) {drop(self.return_charge());}
}
struct Layers { texture: wgpu::Texture, free: std::sync::Mutex<Option<Vec<u32>>>, pass: std::sync::atomic::AtomicU64 }
impl Layers {
    fn free(&self) -> Option<usize> { self.free.lock().unwrap().as_ref().map(Vec::len).filter(|free| *free != 0) }
}
struct Layer { array: Arc<Layers>, index: u32 }
impl Layer {
    fn texture(&self) -> TileTexture { TileTexture::layer_of(self.array.texture.clone(), self.index) }
    fn format(&self) -> wgpu::TextureFormat { self.array.texture.format() }
    fn take(array: &Arc<Layers>) -> Option<Self> {
        let index = array.free.lock().unwrap().as_mut()?.pop()?;
        Some(Self { array: array.clone(), index })
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        let mut free = self.array.free.lock().unwrap();
        let Some(layers) = free.as_mut() else { return; };
        layers.push(self.index);
        if layers.len() as u32 == self.array.texture.depth_or_array_layers() { *free = None; self.array.texture.destroy(); }
    }
}
struct RetiredSlot { _layer:Layer, encoded:Weak<Pin>, _charge:[crate::residency::Charge;2], completed:Arc<std::sync::atomic::AtomicBool>, _batch:Option<crate::residency::Hold> }
impl RetiredSlot {
    fn ready(&self)->bool {self.completed.load(Ordering::Acquire) && self.encoded.strong_count()==0}
}
impl Slot {
    fn touch(&self,epoch:u64) {self.used.store(epoch,Ordering::Relaxed);}
    fn leased(&self)->bool {self.pin.lock().unwrap().strong_count()!=0}
    fn bytes(&self)->u64 {page_bytes(self.layer.format())}
    fn offer(&self) {
        let value=if self.key.is_some() {crate::residency::rebuild_value(super::object_cache::PASS_TAPS,self.bytes())}else {0};
        self.lease.offer(self.bytes(),value);
    }
    fn guard(&self) {
        if let Some(pin)=self.pin.lock().unwrap().upgrade() {let guard:Arc<dyn Send+Sync>=pin;self.lease.guard(Arc::downgrade(&guard));}
    }
    fn ready(&self)->bool {self.valid.load(Ordering::Acquire) && self.pending.as_ref().is_none_or(|pending|pending.recorded())
        && self.assembly.as_ref().is_none_or(|assembly|assembly.recorded())}
}
struct RetirementCompletion {completed:Arc<std::sync::atomic::AtomicBool>,wake:Arc<dyn Fn()+Send+Sync>,_completing:crate::residency::Charge}
#[cfg(not(target_arch="wasm32"))]
type SourceRetirement=crate::device_poll::Retirement<RetirementCompletion>;
#[cfg(target_arch="wasm32")]
type SourceRetirement=RetirementCompletion;
impl Drop for RetirementCompletion {
    fn drop(&mut self) {self.completed.store(true,Ordering::Release);(self.wake)();}
}
#[derive(Clone)]
enum Pixels {
    Image(Arc<SourceImage>, [u32; 2]),
    Raster(Arc<TileBlob>, RgbSpace,RgbSpace),
    Resident,
}
#[derive(Clone)]
pub enum PreparedSourcePixels { NativeSamples(Arc<Vec<u8>>), PremultipliedWorkingPixels(Arc<Vec<u8>>) }

pub(crate) struct PendingTile {
    pixels: Pixels,
    pub texture: TileTexture,
    pub(super) view: wgpu::TextureView,
    pub data: Option<SourceColor>,
    write: crate::submission::CacheWrite,
    receipt: std::sync::Mutex<Option<PreparedSourcePixels>>,
    input: Option<(TileTexture, RgbSpace, std::sync::Mutex<Option<SourceRetirement>>)>,
    dependency: Option<Arc<PendingTile>>,
}
impl PendingTile {
    pub fn prepared(&self)->Option<PreparedSourcePixels> {self.receipt.lock().unwrap().clone()}
    pub fn set_prepared(&self,pixels:Option<PreparedSourcePixels>) {
        if let Some(input)=self.dependency() {input.set_prepared(pixels);}else {*self.receipt.lock().unwrap()=pixels;}
    }
    pub fn recorded(&self)->bool {self.write.recorded()}
    pub(super) fn dependency(&self)->Option<&Arc<Self>> {self.dependency.as_ref().filter(|input|!input.recorded())}
    pub(crate) fn decode(&self)->Option<crate::object_image_mips::DecodeKey> {
        if let Some(input)=self.dependency() {return input.decode();}
        match &self.pixels {
            Pixels::Image(source,coordinate)=>Some(crate::object_image_mips::DecodeKey::Image(Arc::downgrade(source),*coordinate)),
            Pixels::Raster(blob,space,destination)=>Some(crate::object_image_mips::DecodeKey::Raster(Arc::downgrade(blob),*space,*destination,false)),
            Pixels::Resident=>None,
        }
    }
    pub fn ready(&self) -> bool {self.dependency().is_none_or(|input|input.ready()) && (self.input.is_some() || self.prepared().is_some())}
    pub(super) fn validate_prepared(&self)->Result<(),GpuRasterError> {
        if self.input.is_some() {return Ok(());}
        if self.data.is_some() {
            let samples=self.pixels.native()?;
            if samples.tile.descriptor!=samples.descriptor {return Err(GpuRasterError::Color("Source tile has the wrong sample representation".into()));}
            match self.prepared() {
                Some(PreparedSourcePixels::NativeSamples(bytes)) if bytes.len()!=(PAGE_SIZE*PAGE_SIZE) as usize*self.data.map_or(4,SourceColor::prepared_channels)*samples.depth.bytes()=>
                    return Err(GpuRasterError::Color("Prepared source samples have the wrong size".into())),
                Some(PreparedSourcePixels::PremultipliedWorkingPixels(_))=>return Err(GpuRasterError::Color("Working source pixels have native decode settings".into())),
                _=>{},
            }
        } else {
            match self.prepared() {
                Some(PreparedSourcePixels::PremultipliedWorkingPixels(bytes)) if bytes.len() as u64!=NORMALIZED_PAGE_BYTES=>return Err(GpuRasterError::InvalidExtent),
                Some(PreparedSourcePixels::NativeSamples(_))=>return Err(GpuRasterError::Color("Native source samples require decode settings".into())),
                _=>{},
            }
        }
        Ok(())
    }
    fn input_format(&self)->Option<wgpu::TextureFormat> {
        let color=self.data?;
        if self.texture.format()!=wgpu::TextureFormat::Rgba32Float {return None;}
        Some(color.input_format())
    }
    pub(crate) fn normalization_parameters(&self)->Option<SourceColor> {
        self.data.map(|mut color| {
            if self.input.is_none() && let Some(format)=self.input_format() {color.representation=Representation::for_format(format);}
            color
        })
    }
    pub(crate) fn pipeline<'a>(&self, pipelines: &'a Pipelines) -> Option<&'a Deferred<wgpu::RenderPipeline>> {
        if let Some((input, ..)) = &self.input { Some(pipelines.for_format(input.format())) }
        else if let Some(format)=self.input_format() {Some(pipelines.for_format(format))}
        else { None }
    }
    pub fn matches_image(&self,source:&Arc<SourceImage>,coordinate:[u32;2])->bool {
        if let Some(input)=self.dependency() {return input.matches_image(source,coordinate);}
        matches!(&self.pixels,Pixels::Image(stored,c) if Arc::ptr_eq(stored,source) && *c==coordinate)
    }
    pub fn matches_raster(&self,blob:&Arc<TileBlob>,space:RgbSpace,destination:RgbSpace)->bool {
        if let Some(input)=self.dependency() {return input.matches_raster(blob,space,destination);}
        matches!(&self.pixels,Pixels::Raster(stored,from,to) if Arc::ptr_eq(stored,blob) && *from==space && *to==destination)
    }
    pub fn accept_image(&self,source:&Arc<SourceImage>,coordinate:[u32;2],pixels:&PreparedSourcePixels)->bool {
        if !self.matches_image(source,coordinate) {return false;}
        self.set_prepared(Some(pixels.clone()));true
    }
    pub fn accept_raster(&self,blob:&Arc<TileBlob>,space:RgbSpace,destination:RgbSpace,pixels:&PreparedSourcePixels)->bool {
        if !self.matches_raster(blob,space,destination) {return false;}
        self.set_prepared(Some(pixels.clone()));true
    }
    pub(crate) fn failure(&self,r:&WgpuRasterizer)->Option<String> {
        if let Some(input)=self.dependency() && let Some(error)=input.failure(r) {return Some(error);}
        match &self.pixels {
            Pixels::Raster(blob,from,to)=>r.failed_raster_tile(blob,*from,*to),
            Pixels::Image(source,coordinate)=>source.tiles.get(coordinate).and_then(|tile| {
                crate::object_image_mips::image_decode_failure(&r.failed_image_tiles,tile.resource_id(),source,*coordinate,r.device.working_space()).map(str::to_owned)
            }),
            Pixels::Resident=>None,
        }
    }
    pub fn prepare(&self,r:&mut WgpuRasterizer,class:crate::residency::Class)->Result<bool,GpuRasterError> {
        if let Some(input)=self.dependency() && !input.prepare(r,class)? {return Ok(false);}
        if self.input.is_some() || self.prepared().is_some() {return Ok(true);}
        if let Some(pixels)=liquify_pixels(r,&self.pixels) {*self.receipt.lock().unwrap()=Some(pixels);return Ok(true);}
        self.pixels.request(r,self.texture.format()==wgpu::TextureFormat::Rgba32Float,class)
    }
}
fn liquify_pixels(r:&WgpuRasterizer,pixels:&Pixels)->Option<PreparedSourcePixels> {
    let sources=r.liquify_sources.as_ref()?;
    match pixels {
        Pixels::Image(source,coordinate)=>sources.image(source,*coordinate,r.source_tiles.borrow().destination),
        Pixels::Raster(blob,space,destination)=>sources.raster(blob,*space,*destination),
        Pixels::Resident=>None,
    }
}
struct NativeSamples<'a> {
    tile: &'a Arc<TileBlob>,
    descriptor: PixelDescriptor,
    channels: SourceChannels,
    depth: SampleDepth,
    space: RgbSpace,
}
impl Pixels {
    fn request(&self,r:&mut WgpuRasterizer,exact:bool,class:crate::residency::Class)->Result<bool,GpuRasterError> {
        match self {
            Self::Image(source,coordinate)=> {
                let id=source.tiles.get(coordinate).ok_or(GpuRasterError::InvalidImage)?.resource_id();
                if exact {r.request_exact_image_decode(id,source.clone(),*coordinate,class)}else {r.request_image_decode(id,source.clone(),*coordinate,class)}
            },
            Self::Raster(blob,space,destination)=>r.request_raster_decode_to(blob.clone(),*space,*destination,class),
            Self::Resident=>unreachable!(),
        }
    }
    fn native(&self) -> Result<NativeSamples<'_>, GpuRasterError> {
        match self {
            Self::Image(source, coordinate) => {
                let interpretation = &source.interpretation;
                let ColorProfile::Builtin(space) = interpretation.profile else {
                    unreachable!()
                };
                let tile = source
                    .tiles
                    .get(coordinate)
                    .ok_or_else(|| GpuRasterError::Color("Missing source tile".into()))?;
                Ok(NativeSamples {
                    tile,
                    descriptor: interpretation.descriptor(),
                    channels: interpretation.channels,
                    depth: interpretation.depth,
                    space,
                })
            }
            Self::Raster(tile, space,_) => Ok(NativeSamples {
                tile,
                descriptor: tile.descriptor,
                channels: match tile.descriptor.channels { 1 => SourceChannels::Gray, 2 => SourceChannels::GrayAlpha, _ => SourceChannels::Rgba },
                depth: tile.descriptor.depth(),
                space: *space,
            }),
            Self::Resident => unreachable!(),
        }
    }
}
struct EncodedInput {
    texture: wgpu::Texture,
}
fn page_bytes(format:wgpu::TextureFormat)->u64 {u64::from(PAGE_SIZE).pow(2)*u64::from(format.block_copy_size(None).unwrap())}
#[cfg(target_arch="wasm32")]
pub(crate) struct WebRetirement<T> {
    send:futures_channel::mpsc::UnboundedSender<T>,
    wake:Arc<futures_util::task::AtomicWaker>,
}
#[cfg(target_arch="wasm32")]
impl<T:'static> WebRetirement<T> {
    pub(crate) fn new(ready:fn(&T)->bool)->Self {
        use futures_util::{Stream,stream::FusedStream};
        let (send,mut receive)=futures_channel::mpsc::unbounded::<T>();
        let wake=Arc::new(futures_util::task::AtomicWaker::new());let observed=wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let mut pending=Vec::<T>::new();
            std::future::poll_fn(move|context| {
                observed.register(context.waker());
                while !receive.is_terminated() {match std::pin::Pin::new(&mut receive).poll_next(context) {
                    std::task::Poll::Ready(Some(value))=>pending.push(value),_=>break,
                }}
                pending.retain(|value|!ready(value));
                if receive.is_terminated() && pending.is_empty() {std::task::Poll::Ready(())}else {std::task::Poll::Pending}
            }).await;
        });
        Self {send,wake}
    }
    pub(crate) fn send(&self,value:T) {self.send.unbounded_send(value).unwrap_or_else(|_|unreachable!("the retirement receiver lives while its sender does"));}
    pub(crate) fn release_wake(&self)->Arc<dyn Fn()+Send+Sync> {let wake=self.wake.clone();Arc::new(move||wake.wake())}
}
pub(crate) struct ConsumedTile { pub(crate) view: wgpu::TextureView, pub(crate) created: u64, epoch: u64 }
pub(crate) struct DecodedTiles {
    destination: RgbSpace,
    slots: Vec<Slot>,
    arrays: Vec<Arc<Layers>>,
    views:std::collections::HashMap<wgpu::TextureView,usize>,
    keys:std::collections::HashMap<Key,usize>,
    clock: u64,
    view: ViewTiles,
    steady: bool,
    warmed: bool,
    decoders: VecDeque<(Weak<SourceImage>, layer_color::WorkingDecoder)>,
    pixels: Vec<[f32; 4]>,
    inputs: Vec<EncodedInput>,
    transfer: transfer::Tables,
    decoded: Arc<crate::residency::Tier>,
    input_bytes: crate::residency::Charge,
    table_bytes: crate::residency::Charge,
    evicted: Arc<std::sync::atomic::AtomicBool>,
    passes: std::sync::atomic::AtomicU64,
    in_flight: Arc<crate::residency::Tier>,
    leased: Arc<crate::residency::Tier>,
    standing: Arc<crate::residency::Tier>,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    retired_bytes: Arc<crate::residency::Tier>,
    retiring_bytes: Option<Arc<crate::residency::Tier>>,
    completing: Arc<crate::residency::Tier>,
    #[cfg(not(target_arch="wasm32"))]
    retirement:Option<crate::device_poll::RetirementHandle>,
    #[cfg(target_arch="wasm32")]
    retirement:Option<WebRetirement<RetiredSlot>>,
    retiring: Vec<SourceRetirement>,
}
impl DecodedTiles {
    fn recharge(slot:&Slot) {
        if let Some(pin)=slot.pin.lock().unwrap().upgrade() {pin.0.lock().unwrap().resize(slot.bytes());}
    }
    fn keyed(&self,key:&Key)->Option<&Slot> {self.keys.get(key).map(|index|&self.slots[*index])}
    fn slot_bytes(&self,formats:Vec<wgpu::TextureFormat>)->u64 {
        let mut counts=std::collections::HashMap::<wgpu::TextureFormat,u64>::new();
        for format in formats {*counts.entry(format).or_default()+=1;}
        counts.into_iter().map(|(format,count)| {
            let free=self.arrays.iter().filter(|array|array.texture.format()==format).filter_map(|array|array.free()).sum::<usize>() as u64;
            let layers=(ARRAY_BYTES/page_bytes(format)).max(1);
            count.saturating_sub(free).div_ceil(layers)*layers*page_bytes(format)
        }).sum()
    }
    fn viewed(&mut self,view:&wgpu::TextureView)->Option<&mut Slot> {self.views.get(view).map(|index|&mut self.slots[*index])}
    fn set_key(&mut self,index:usize,key:Option<Key>) {
        if let Some(old)=self.slots[index].key.take() {self.keys.remove(&old);}
        if let Some(key)=&key {self.keys.insert(key.clone(),index);}
        let lease=self.decoded.heap().lease(&self.evicted);
        let slot=&mut self.slots[index];
        slot.key=key;slot.lease=lease;slot.guard();slot.offer();
    }
    fn stamp(&self,view:&wgpu::TextureView,class:crate::residency::Class) {
        if let Some(index)=self.views.get(view) {self.slots[*index].lease.stamp(class);}
    }
    pub(crate) fn show(&mut self,view:ViewTiles) {
        self.steady=view.place()==self.view.place();
        self.warmed&=self.steady;
        self.view=view;
    }
    fn warm_due(&self)->bool {!self.warmed && self.view.working.is_some()}
    pub(crate) fn idle_room(&self,limit:u64,used:u64)->u64 {
        let idle=self.slots.iter().filter(|slot|slot.ready() && !slot.leased()).map(Slot::bytes).sum::<u64>();
        limit.saturating_sub(used.saturating_sub(idle))
    }
    pub(crate) fn consumed<'a>(&self,views:impl Iterator<Item=&'a wgpu::TextureView>) {
        for view in views {
            if let Some(index)=self.views.get(view) {self.slots[*index].lease.release_demand();}
        }
    }
    pub(crate) fn consumed_leases(&self,leases:&[Lease]) {
        let mut promoted=crate::IdSet::default();
        for lease in leases {
            let mut missed=false;
            if let Some(read)=lease.read.as_ref() {
                for view in read.assembly.iter().flat_map(|assembly|assembly.sources()).chain([&read.tile.view]) {
                    if let Some(&index)=self.views.get(view) {self.slots[index].lease.release_demand();}
                    else {missed=true;}
                }
            }
            if missed {promoted.insert(lease.id());}
        }
        if !promoted.is_empty() {
            for slot in &self.slots {
                if let Some(pin)=slot.pin.lock().unwrap().upgrade()
                    && promoted.contains(&(Arc::as_ptr(&pin) as *const () as usize)) {
                    slot.lease.release_demand();
                }
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn live_arrays(&self)->u64 {self.arrays.iter().filter(|array|array.free.lock().unwrap().is_some()).count() as u64}
    #[cfg(test)]
    pub(crate) fn base_demand(&self,base:&layer_core::authored::PaintBase,coordinate:[u32;2])->Option<crate::residency::Class> {
        self.keyed(&Key::base(base,coordinate)).and_then(|slot|slot.lease.demand())
    }
    fn remove_slot(&mut self,index:usize)->Slot {
        let slot=self.slots.swap_remove(index);self.views.remove(&slot.view);
        if let Some(key)=&slot.key {self.keys.remove(key);}
        if let Some(moved)=self.slots.get(index) {
            self.views.insert(moved.view.clone(),index);
            if let Some(key)=&moved.key {self.keys.insert(key.clone(),index);}
        }
        slot
    }
    pub fn within(display: &Arc<crate::residency::Tier>, destination: RgbSpace) -> Self {
        let decoded=crate::residency::Tier::within(display);
        Self {
            destination, slots: Vec::new(), arrays: Vec::new(), views: Default::default(), keys: Default::default(), clock: 0, view: ViewTiles::default(), steady: false, warmed: false, decoders: VecDeque::new(), pixels: Vec::new(),
            inputs: Vec::new(), transfer: Default::default(), input_bytes: decoded.charge(0), table_bytes: decoded.charge(0), evicted: Default::default(), passes: Default::default(),
            in_flight: Default::default(), leased: Default::default(), standing: Default::default(), hits: 0, misses: 0, evictions: 0,
            retired_bytes: crate::residency::Tier::within(&decoded), retiring_bytes: None, completing: Arc::default(), decoded, retirement: None, retiring: Vec::new(),
        }
    }
    pub fn admit_limits(&mut self, upload_bytes: u64) {
        self.in_flight.set_limit(upload_bytes, upload_bytes / 2);
    }
    pub fn upload_limit(&self) -> u64 { self.in_flight.limit() }
    pub(crate) fn release_unused(&self, keep: u64, room: u64, view: impl FnOnce(&ViewTiles) -> ViewKeys) -> u64 {
        let epoch = self.decoded.heap().epoch();
        let unused = |slot: &&Slot| slot.used.load(Ordering::Relaxed).saturating_add(1) < epoch && slot.ready() && !slot.leased();
        let begin = || {
            let pass = self.passes.fetch_add(2, Ordering::Relaxed) + 2;
            for slot in self.slots.iter().filter(|slot| !unused(slot)) { slot.layer.array.pass.store(pass, Ordering::Relaxed); }
            move |slot: &Slot| if slot.layer.array.pass.swap(pass + 1, Ordering::Relaxed) >= pass { 0 } else { crate::texture_bytes(&slot.layer.array.texture) }
        };
        let cost = begin();
        let held = self.slots.iter().filter(unused).map(&cost).sum::<u64>();
        if held <= keep { return held; }
        let ViewKeys { visible, working, tiled } = view(&self.view);
        let mut ranks = std::collections::HashMap::new();
        for key in &tiled { ranks.insert(key, (1u8, usize::MAX)); }
        for (index, key) in working.iter().enumerate().rev() { ranks.insert(key, (1u8, index)); }
        for key in &visible { ranks.insert(key, (0, 0)); }
        let rank = |slot: &Slot| slot.key.as_ref().and_then(|key| ranks.get(key)).copied();
        let mut unused = self.slots.iter().filter(unused).collect::<Vec<_>>();
        unused.sort_by_key(|slot| (rank(slot).unwrap_or((2, 0)), std::cmp::Reverse(slot.used.load(Ordering::Relaxed))));
        let (cost, mut protected, mut charged, mut keep) = (begin(), 0u64, 0u64, keep);
        for (slot, (role, _)) in unused.iter().map_while(|slot| Some((*slot, rank(slot)?))) {
            charged = charged.saturating_add(slot.bytes());
            if role == 1 && charged > room { break; }
            protected = protected.saturating_add(cost(slot));
            keep = keep.max(protected);
        }
        let (cost, mut kept) = (begin(), 0u64);
        for slot in unused {
            kept = kept.saturating_add(cost(slot));
            if kept > keep { slot.lease.evict(); }
        }
        keep
    }
    #[cfg(test)]
    pub(crate) fn has_raster_slot(&self, blob: &Arc<TileBlob>) -> bool {
        let identity = RasterIdentity::of(blob);
        self.slots.iter().any(|slot| matches!(&slot.key, Some(Key::Raster(id, ..)) if *id == identity))
    }
    #[cfg(test)]
    pub(crate) fn release_ready_raster(&self, blob: &Arc<TileBlob>) {
        let identity = RasterIdentity::of(blob);
        for slot in self.slots.iter().filter(|slot| slot.ready() && !slot.leased() && matches!(&slot.key, Some(Key::Raster(id, ..)) if *id == identity)) {
            slot.lease.evict();
        }
    }
    pub(crate) fn release_ready(&self) {
        for slot in self.slots.iter().filter(|slot| slot.ready() && !slot.leased()) { slot.lease.evict(); }
    }
    pub(crate) fn retire_evicted(&mut self) -> u64 {
        if !self.evicted.swap(false, Ordering::AcqRel) { return 0; }
        let (mut bytes, mut index, mut retired) = (0, 0, Vec::new());
        while index < self.slots.len() {
            let slot = &self.slots[index];
            if !slot.lease.evicted() { index += 1; continue; }
            if slot.leased() { slot.lease.restore(); slot.offer(); index += 1; continue; }
            let slot = self.remove_slot(index);
            bytes += slot.bytes();
            self.evictions += u64::from(slot.valid.load(Ordering::Acquire));
            let (value, completion) = self.retire(slot);
            retired.push(value);
            self.retiring.push(completion);
        }
        self.dispose(retired);
        bytes
    }
    pub(crate) fn holds_base(&self, base: &layer_core::authored::PaintBase, coordinate: [u32; 2]) -> bool {
        if !crate::source_access::paint_base_contains(base, coordinate) { return false; }
        let storage = Arc::downgrade(base.image.storage());
        self.keys.contains_key(&if base.offset.iter().all(|v| v % PAGE_SIZE == 0) {
            Key::Image(storage, std::array::from_fn(|i| coordinate[i] - base.offset[i] / PAGE_SIZE))
        } else { Key::PaintBase(storage, base.offset, coordinate) })
    }
    pub(crate) fn consumed_tile(&self, view: &wgpu::TextureView) -> Option<ConsumedTile> {
        let slot = &self.slots[*self.views.get(view)?];
        Some(ConsumedTile { view: view.clone(), created: slot.created, epoch: self.decoded.heap().epoch() })
    }
    pub(crate) fn release_consumed(&self, tiles: &mut Vec<ConsumedTile>) {
        tiles.retain(|tile| {
            let Some(slot) = self.views.get(&tile.view).map(|index| &self.slots[*index]) else { return false; };
            if slot.created != tile.created || slot.used.load(Ordering::Relaxed) > tile.epoch { return false; }
            if slot.leased() { return true; }
            slot.lease.evict();
            false
        });
    }
    pub(crate) fn refresh_consumed(&self, tiles: &mut [ConsumedTile]) {
        let epoch = self.decoded.heap().epoch(); for tile in tiles { tile.epoch = epoch; }
    }
    pub(crate) fn reclaim_consumed(&mut self, tiles: &mut Vec<ConsumedTile>, direct: bool) {
        if !direct { self.refresh_consumed(tiles); self.release_consumed(tiles); return; }
        tiles.retain(|tile| {
            let Some(&index) = self.views.get(&tile.view) else { return false; };
            let slot = &self.slots[index];
            if slot.created != tile.created || slot.used.load(Ordering::Relaxed) > tile.epoch { return false; }
            if slot.leased() { return true; }
            if slot.pending.is_none() && slot.assembly.is_none()
                && slot.encoded.as_ref().is_none_or(|encoded| encoded.lock().unwrap().strong_count() == 0)
            { let slot = self.remove_slot(index); self.evictions += u64::from(slot.valid.load(Ordering::Acquire)); }
            false
        });
    }
    pub(crate) fn admit_upload(&self, class: crate::residency::Class, bytes: u64) -> Result<crate::residency::Reservation, crate::residency::Blocked> {
        self.in_flight.admit(class, bytes)
    }
    pub(crate) fn upload_blocked(&self, class: crate::residency::Class, bytes: u64) -> Option<crate::residency::Blocked> {
        self.in_flight.blocked(class, bytes)
    }
    fn slot_lease(&self,slot:&Slot)->Lease {
        let encoded=slot.encoded.as_ref().map(|weak| {
            let mut weak=weak.lock().unwrap();
            weak.upgrade().unwrap_or_else(|| {
                let pin=Pin::new(self.retirement.as_ref().unwrap().release_wake());
                *weak=Arc::downgrade(&pin);pin
            })
        });
        let mut lease=slot.pin.lock().unwrap();
        let owner=lease.upgrade().unwrap_or_else(|| {
            let pin=Arc::new(SlotPin(std::sync::Mutex::new(self.leased.charge(slot.bytes()))));
            let guard:Arc<dyn Send+Sync>=pin.clone();slot.lease.guard(Arc::downgrade(&guard));
            *lease=Arc::downgrade(&pin);pin
        });
        Lease {owner,_encoded:encoded,read:None}
    }
    pub(crate) fn seat(&self,inputs:&AcceptedInputs,seat:crate::residency::Reservation)->Result<Seat,crate::residency::Reservation> {
        let Some(slot)=inputs.iter().filter_map(|lease|self.views.get(&lease.read.as_ref()?.tile.view)).map(|index|&self.slots[*index])
            .find(|slot|Arc::weak_count(&slot.charge)==0 && slot.bytes()==seat.bytes()) else {return Err(seat);};
        slot.charge.lock().unwrap().resize(0);
        Ok(Seat {reservation:Some(seat),paid:Arc::downgrade(&slot.charge)})
    }
    fn retire(&mut self,slot:Slot)->(RetiredSlot,SourceRetirement) {
        let completed=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completing=self.completing.charge(slot.bytes());
        let value=RetiredSlot {_charge:[self.retired_bytes.charge(slot.bytes()),self.retiring_bytes.as_ref().unwrap().charge(slot.bytes())],_batch:slot.lease.take_batch(),_layer:slot.layer,encoded:slot.encoded.map(|weak|weak.into_inner().unwrap()).unwrap_or_default(),completed:completed.clone()};
        let owner=self.retirement.as_ref().unwrap();
        let completion=RetirementCompletion {completed,wake:owner.release_wake(),_completing:completing};
        #[cfg(not(target_arch="wasm32"))]
        let completion=owner.retirement(completion);
        (value,completion)
    }
    fn dispose(&self,retired:Vec<RetiredSlot>) {
        let owner=self.retirement.as_ref().unwrap();
        #[cfg(not(target_arch="wasm32"))]
        owner.dispose_when(retired,RetiredSlot::ready);
        #[cfg(target_arch="wasm32")]
        for value in retired { owner.send(value); }
    }
    pub(crate) fn heap(&self) -> &Arc<crate::residency::Heap> { self.decoded.heap() }
    pub(crate) fn retired_tier(&self)->Arc<crate::residency::Tier> {self.retired_bytes.clone()}
    pub(crate) fn flush_retired(&mut self, encoder: &mut crate::submission::CommandEncoder) {
        if self.retiring.is_empty() { return; }
        encoder.retain_resources();
        for completion in self.retiring.drain(..) { encoder.on_submitted_work_done(move || {
            #[cfg(not(target_arch="wasm32"))]
            completion.complete();
            #[cfg(target_arch="wasm32")]
            drop(completion);
        }); }
    }
    pub fn prepare_transfer(
        &mut self,
        device: &PipelineDevice,
        space: RgbSpace,
    ) -> Result<crate::native_tiles::NativeTransfer, GpuRasterError> {
        let transfer = self.transfer.prepare(device, space)?.clone();
        self.table_bytes.resize(self.transfer.gpu_bytes());
        Ok(transfer)
    }
    pub(crate) fn stamp_source_reserve_bytes(
        &self, document_color: layer_core::color::DocumentColor, is_mask: bool, base: Option<&layer_core::authored::PaintBase>,
    ) -> u64 {
        let (plane, base) = (if is_mask { RasterPlane::Mask } else { RasterPlane::Color }, (!is_mask).then_some(base).flatten());
        let shifted = base.map_or(0, |paint| paint.offset.iter().filter(|&&offset| offset % PAGE_SIZE != 0).count());
        let mut bytes = (if shifted == 0 { 1 } else { 1 + (1u64 << shifted) }) * NORMALIZED_PAGE_BYTES;
        let (mut seen_format, mut curves) = (None, [false; 3]);
        for color in [
            Some(raster_settings(plane.descriptor(document_color), document_color.space, document_color.space)),
            base.and_then(|paint| builtin_settings(paint.image.storage(), [0, 0], document_color.space)),
        ].into_iter().flatten() {
            let format = color.input_format();
            let has_input = self.inputs.iter().any(|input| input.texture.format() == format);
            if !has_input && seen_format.replace(format) != Some(format) { bytes = bytes.saturating_add(page_bytes(format)); }
            let index = transfer::Tables::index(color.space());
            if !self.transfer.contains(color.space()) && !std::mem::replace(&mut curves[index], true) { bytes += transfer::TABLE_BYTES; }
        }
        bytes
    }
    pub(crate) fn invalidate(&mut self) {for slot in &self.slots {slot.valid.store(false,Ordering::Release);}}
    pub(crate) fn free_slots(&self) -> usize {
        let evictable = self.decoded.used().saturating_sub(self.pinned_bytes()).saturating_sub(self.non_slot_bytes());
        (self.decoded.headroom(crate::residency::Class::Visible).saturating_add(evictable) / NORMALIZED_PAGE_BYTES) as usize
    }
    pub fn prepared_view(
        &self,
        source: &Arc<SourceImage>,
        coordinate: [u32; 2],
    ) -> Option<&wgpu::TextureView> {
        self.prepared_slot(&Key::Image(Arc::downgrade(source), coordinate))
    }
    pub fn prepared_base_view(&self, base: &layer_core::authored::PaintBase, coordinate: [u32; 2]) -> Option<&wgpu::TextureView> {
        if !crate::source_access::paint_base_contains(base, coordinate) { return None; }
        if base.offset.iter().all(|v| v % PAGE_SIZE == 0) {
            return self.prepared_view(base.image.storage(), std::array::from_fn(|i| coordinate[i] - base.offset[i] / PAGE_SIZE))
                .filter(|view| view.texture().format() == wgpu::TextureFormat::Rgba32Float);
        }
        self.prepared_slot(&Key::PaintBase(Arc::downgrade(base.image.storage()), base.offset, coordinate))
    }
    pub(crate) fn resident_format(&self, source: &Arc<SourceImage>, coordinate: [u32; 2]) -> Option<wgpu::TextureFormat> {
        self.keyed(&Key::Image(Arc::downgrade(source), coordinate)).filter(|slot| slot.ready()).map(|slot| slot.layer.format())
    }
    #[cfg(test)]
    pub(crate) fn format_slots(&self, format: wgpu::TextureFormat) -> usize {
        self.slots.iter().filter(|slot| slot.layer.format() == format).count()
    }
    #[cfg(test)]
    pub(crate) fn prepared_texture(&self, source: &Arc<SourceImage>, coordinate: [u32; 2]) -> Option<TileTexture> {
        self.keyed(&Key::Image(Arc::downgrade(source), coordinate)).filter(|slot| slot.ready()).map(|slot| slot.layer.texture())
    }
    fn prepared_slot(&self, key: &Key) -> Option<&wgpu::TextureView> {
        let slot = self.keyed(key).filter(|slot| slot.ready())?;
        slot.touch(self.decoded.heap().epoch());
        Some(&slot.view)
    }
    fn plan_base(&mut self, r: &WgpuRasterizer, base: &layer_core::authored::PaintBase, coordinate: [u32; 2]) -> Result<(RawTile, Option<crate::submission::CacheWrite>), GpuRasterError> {
        self.plan_key(r, Key::PaintBase(Arc::downgrade(base.image.storage()), base.offset, coordinate))
    }
    pub(crate) fn uploads_full(&self, class: crate::residency::Class) -> bool {
        self.upload_blocked(class, NORMALIZED_PAGE_BYTES).is_some()
    }
    pub fn prepared_raster_view(&self, blob: &Arc<TileBlob>, space: RgbSpace,destination:RgbSpace) -> Option<&wgpu::TextureView> {
        self.prepared_raster_any_view(blob,space,destination).filter(|view|view.texture().format()==wgpu::TextureFormat::Rgba32Float)
    }
    pub(crate) fn prepared_raster_any_view(&self, blob: &Arc<TileBlob>, space: RgbSpace,destination:RgbSpace) -> Option<&wgpu::TextureView> {
        self.prepared_slot(&Key::raster(blob, space, destination))
    }

    pub(crate) fn charge_upload(&self, encoder: &crate::submission::CommandEncoder, mut reservation: crate::residency::Reservation, bytes: u64) -> Result<u64, GpuRasterError> {
        encoder.hold(reservation.split(bytes).ok_or(GpuRasterError::Invariant("an upload exceeds its reservation"))?.charge());
        Ok(self.in_flight.used())
    }
    pub(crate) fn non_slot_bytes(&self) -> u64 { self.input_bytes.bytes() + self.table_bytes.bytes() }
    pub fn gpu_bytes(&self) -> u64 { self.decoded.used() }
    pub fn cpu_bytes(&self) -> u64 {
        self.pixels.capacity() as u64 * std::mem::size_of::<[f32; 4]>() as u64
            + self.slots.capacity() as u64 * std::mem::size_of::<Slot>() as u64
            + self.views.capacity() as u64 * std::mem::size_of::<(wgpu::TextureView,usize)>() as u64
            + self.keys.capacity() as u64 * std::mem::size_of::<(Key,usize)>() as u64
            + self.inputs.capacity() as u64 * std::mem::size_of::<EncodedInput>() as u64
            + self.decoders.capacity() as u64 * std::mem::size_of::<(Weak<SourceImage>, layer_color::WorkingDecoder)>() as u64
    }
    pub fn pinned_bytes(&self) -> u64 {
        self.returning_bytes() + self.standing.used()
    }
    pub(crate) fn returning_bytes(&self) -> u64 {
        self.leased.used() + self.retired_bytes.used()
    }
    pub(crate) fn stand(&self, leases: Vec<Lease>) -> Vec<Lease> {
        for pin in self.slots.iter().filter_map(|slot| slot.pin.lock().unwrap().upgrade()) {
            if leases.iter().any(|lease| lease.id() == Arc::as_ptr(&pin) as *const () as usize) {
                let mut charge = pin.0.lock().unwrap();
                *charge = self.standing.charge(charge.bytes());
            }
        }
        leases
    }

    pub(in crate::scene) fn plan_exact(&mut self,r:&WgpuRasterizer,source:&Arc<SourceImage>,coordinate:[u32;2])->Result<(RawTile,Option<Arc<PendingTile>>),GpuRasterError> {
        self.plan_image(r,source,coordinate,SourceUse::Exact,None)
    }
    fn plan_image(&mut self,r:&WgpuRasterizer,source:&Arc<SourceImage>,coordinate:[u32;2],use_:SourceUse,cohort:Option<&Cohort>)->Result<(RawTile,Option<Arc<PendingTile>>),GpuRasterError> {
        let (tile,write)=self.plan_key_in(r,Key::Image(Arc::downgrade(source),coordinate),use_,cohort)?;
        let pending = write.map(|write| PendingTile {
            pixels: Pixels::Image(source.clone(), coordinate),
            texture: tile.texture.clone(),
            view: tile.view.clone(),
            data: builtin_settings(source, coordinate, self.destination),
            write,
            receipt:Default::default(),input:None,dependency:None,
        });
        let pending=self.pending(&tile.view,pending);
        Ok((tile, pending))
    }

    pub(super) fn plan_raster(
        &mut self,
        r: &WgpuRasterizer,
        blob: &Arc<TileBlob>,
        space: RgbSpace,
        destination: RgbSpace,
        use_: SourceUse,
        cohort: Option<&Cohort>,
    ) -> Result<(RawTile, Option<Arc<PendingTile>>), GpuRasterError> {
        validate_raster(blob, space)?;
        let data = raster_settings(blob.descriptor, space, destination);
        let (tile, write) =
            self.plan_key_in(r,Key::raster(blob,space,destination),use_,cohort)?;
        let pending = write.map(|write| PendingTile {
            pixels: Pixels::Raster(blob.clone(), space,destination),
            texture: tile.texture.clone(),
            view: tile.view.clone(),
            data: Some(data),
            write,
            receipt:Default::default(),input:None,dependency:None,
        });
        let pending=self.pending(&tile.view,pending);
        Ok((tile, pending))
    }

    fn pending(&mut self,view:&wgpu::TextureView,pending:Option<PendingTile>)->Option<Arc<PendingTile>> {
        let slot=self.viewed(view).unwrap();
        if let Some(pending)=pending {slot.pending=Some(Arc::new(pending));}
        slot.pending.as_ref().filter(|pending|!pending.recorded()).cloned()
    }
    fn base_pending(&self,view:&wgpu::TextureView)->Option<Arc<PaintBaseAssembly>> {
        self.slots[*self.views.get(view)?].assembly.as_ref().filter(|assembly|!assembly.recorded()).cloned()
    }
    fn remember_base(&mut self,view:&wgpu::TextureView,assembly:Arc<PaintBaseAssembly>) {
        self.viewed(view).unwrap().assembly=Some(assembly);
    }
    pub(crate) fn finish_base(&mut self,view:&wgpu::TextureView) {
        if let Some(slot)=self.viewed(view) {slot.assembly=None;}
    }
    pub fn batch_checkpoint(&self) -> u64 { self.clock }
    pub fn release_batch(&mut self, checkpoint:u64) {
        for index in 0..self.slots.len() {
            if self.slots[index].created<=checkpoint {continue;}
            self.set_key(index,None);
            let slot=&mut self.slots[index];
            slot.valid=Arc::new(std::sync::atomic::AtomicBool::new(false));
            slot.created=0;
        }
    }
    pub fn lease(&self, view: &wgpu::TextureView) -> Option<Lease> {
        self.views.get(view).map(|index|self.slot_lease(&self.slots[*index]))
    }

    fn layer(&mut self, r: &WgpuRasterizer, format: wgpu::TextureFormat) -> (Layer, wgpu::TextureView) {
        self.arrays.retain(|array| array.free.lock().unwrap().is_some());
        let layer = self.arrays.iter().filter(|array| array.texture.format() == format)
            .filter_map(|array| Some((array.free()?, array))).min_by_key(|(free, _)| *free).and_then(|(_, array)| Layer::take(array))
            .unwrap_or_else(|| {
                let layers = (ARRAY_BYTES / page_bytes(format)).clamp(1, u64::from(r.device.limits().max_texture_array_layers)) as u32;
                let array = Arc::new(Layers { texture: Self::texture(r, format, layers), free: std::sync::Mutex::new(Some((0..layers).rev().collect())), pass: Default::default() });
                #[cfg(test)] crate::test_support::record_source_array();
                self.arrays.push(array.clone());
                Layer::take(&array).unwrap()
            });
        let view = layer.texture().create_view(&Default::default());
        (layer, view)
    }
    fn texture(r: &WgpuRasterizer, format: wgpu::TextureFormat, layers: u32) -> wgpu::Texture {
        r.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bounded source tile"), size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: layers },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC
                | if format == wgpu::TextureFormat::Rgba32Float { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::empty() },
            view_formats: if format == wgpu::TextureFormat::Rgba8Unorm { &[wgpu::TextureFormat::Rgba8UnormSrgb] } else { &[] },
        })
    }
    fn allocate_slot(&mut self, r: &WgpuRasterizer, format: wgpu::TextureFormat, samples: Option<Samples>) -> usize {
        self.retirement.get_or_insert_with(|| {
            #[cfg(not(target_arch="wasm32"))]
            {r.device.retirement_handle()}
            #[cfg(target_arch="wasm32")]
            {WebRetirement::new(RetiredSlot::ready)}
        });
        self.retiring_bytes.get_or_insert_with(|| r.scene_tiers.retiring.clone());
        let (layer, view) = self.layer(r, format);
        self.views.insert(view.clone(),self.slots.len());
        self.slots.push(Slot { charge:Arc::new(std::sync::Mutex::new(self.decoded.charge(page_bytes(format)))),key: None, layer, view, created: 0,
            valid: Arc::new(std::sync::atomic::AtomicBool::new(false)), lease: self.decoded.heap().lease(&self.evicted), pin: Default::default(),
            encoded:(format!=wgpu::TextureFormat::Rgba32Float).then(Default::default), samples,pending:None,assembly:None,used:Default::default() });
        self.slots.len() - 1
    }
    fn plan_key(&mut self, r: &WgpuRasterizer, key: Key) -> Result<(RawTile, Option<crate::submission::CacheWrite>), GpuRasterError> {
        self.plan_key_for(r,key,SourceUse::Native)
    }
    fn plan_key_for(&mut self,r:&WgpuRasterizer,key:Key,use_:SourceUse)->Result<(RawTile,Option<crate::submission::CacheWrite>),GpuRasterError> {self.plan_key_in(r,key,use_,None)}
    fn plan_key_in(&mut self,r:&WgpuRasterizer,key:Key,use_:SourceUse,cohort:Option<&Cohort>)->Result<(RawTile,Option<crate::submission::CacheWrite>),GpuRasterError> {
        #[cfg(test)]
        if ACCEPTED_READ_RESULTS.with(|results|results.borrow().is_some()) {READS.with(|reads|reads.borrow_mut().push(key.clone()));}
        self.clock = self.clock.wrapping_add(1);
        let epoch = self.decoded.heap().epoch();
        if let Some(&index) = self.keys.get(&key) {
            let slot = &mut self.slots[index];
            if slot.valid.load(Ordering::Acquire) {
                self.hits += 1;slot.touch(epoch);slot.lease.restore();slot.offer();
                return Ok((RawTile { texture: slot.layer.texture(), view: slot.view.clone() }, None));
            }
            self.set_key(index,None);
        }
        let mut samples=key.samples(self.destination);
        let format=if use_==SourceUse::Exact {samples=None;wgpu::TextureFormat::Rgba32Float}else{samples.map_or(wgpu::TextureFormat::Rgba32Float,Samples::format)};
        let unused = self.slots.iter().position(|slot| !slot.leased() && !slot.valid.load(Ordering::Acquire) && slot.layer.format() == format)
            .or_else(|| cohort.and_then(|cohort| self.slots.iter().position(|slot| slot.layer.format() == format && cohort.spare(slot))));
        let index = unused.unwrap_or_else(|| self.allocate_slot(r, format, samples));
        self.set_key(index,Some(key));
        let slot = &mut self.slots[index];
        slot.pending=None;slot.assembly=None;slot.touch(epoch);slot.samples = samples; slot.created = self.clock;
        let write = crate::submission::CacheWrite::new(); slot.valid = write.validity();
        Ok((RawTile { texture: slot.layer.texture(), view: slot.view.clone() }, Some(write)))
    }
    pub(crate) fn promote(&mut self, r: &WgpuRasterizer, tile: RawTile) -> Result<(RawTile, Option<Arc<PendingTile>>), GpuRasterError> {
        if tile.texture.format() == wgpu::TextureFormat::Rgba32Float { return Ok((tile, None)); }
        let index = *self.views.get(&tile.view).ok_or(GpuRasterError::InvalidImage)?;
        let samples = self.slots[index].samples.ok_or(GpuRasterError::InvalidImage)?;
        self.prepare_transfer(&r.device,samples.space)?;
        let (layer,view)=self.layer(r,wgpu::TextureFormat::Rgba32Float);
        let texture=layer.texture();
        let write = crate::submission::CacheWrite::new();
        let charge=Arc::new(std::sync::Mutex::new(self.decoded.charge(NORMALIZED_PAGE_BYTES)));
        let slot = &mut self.slots[index];
        self.views.remove(&slot.view);self.views.insert(view.clone(),index);
        let pin=std::mem::take(&mut slot.pin);
        let replacement = Slot { charge,key: slot.key.take(), layer, view: view.clone(),
            created: slot.created, valid: write.validity(), lease: slot.lease.clone(), pin,encoded:None, samples: None, pending:None,assembly:None,used:std::sync::atomic::AtomicU64::new(slot.used.load(Ordering::Relaxed)) };
        let old = std::mem::replace(slot, replacement);
        Self::recharge(slot);slot.offer();
        let dependency=old.pending.clone();
        let (retired, completion) = self.retire(old);
        self.dispose(vec![retired]);
        let data = samples.parameters(tile.texture.format());
        let pending=PendingTile {
            pixels: Pixels::Resident, texture:texture.clone(), view:view.clone(), data: Some(data), write, receipt: Default::default(), dependency,
            input: Some((tile.texture, samples.space, std::sync::Mutex::new(Some(completion)))),
        };
        let pending=self.pending(&view,Some(pending));
        Ok((RawTile {texture,view},pending))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn display(&mut self, r: &WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder,
        samples:Samples,input:&TileTexture,output:&wgpu::TextureView,uniforms:&wgpu::BindGroup,offset:u32,
    ) -> Result<(), GpuRasterError> {
        let pipelines = &r.scene_pipelines.source;
        if !r.compilation.require([pipelines.for_format(input.format())], startup::VALIDATION) { return Err(GpuRasterError::NotReady); }
        self.flush_retired(encoder);
        let srgb=samples.srgb_view();
        let transfer = &self.prepare_transfer(&r.device, samples.space)?;
        let view = input.create_view(&wgpu::TextureViewDescriptor { format: srgb.then_some(wgpu::TextureFormat::Rgba8UnormSrgb), ..Default::default() });
        pipelines.normalize(&r.device,encoder,&view,output,transfer,uniforms,offset);
        Ok(())
    }
    fn prepare_color(&mut self,device:&crate::PipelineDevice,color:SourceColor)->Result<(),GpuRasterError> {
        let format=color.input_format();
        if !self.inputs.iter().any(|input|input.texture.format()==format) {
            self.input_bytes.merge(self.decoded.charge(page_bytes(format)));
            self.inputs.push(EncodedInput {texture:device.create_texture(&wgpu::TextureDescriptor {
            label:Some("bounded exact source input"),size:wgpu::Extent3d {width:PAGE_SIZE,height:PAGE_SIZE,depth_or_array_layers:1},mip_level_count:1,sample_count:1,
            dimension:wgpu::TextureDimension::D2,format,usage:wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST,view_formats:&[],
        })});}
        self.prepare_transfer(device,color.space())?;Ok(())
    }
    pub(super) fn preflight(&mut self,device:&crate::PipelineDevice,pending:&PendingTile)->Result<(),GpuRasterError> {
        pending.validate_prepared()?;
        if let Some((_,space,_))=&pending.input {self.prepare_transfer(device,*space)?;}
        else if pending.input_format().is_some() && let Some(color)=pending.data {self.prepare_color(device,color)?;}
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &crate::PipelineDevice,
        uploads: &mut crate::Uploads,
        pipelines: &Pipelines,
        encoder: &mut crate::submission::CommandEncoder,
        pending: &PendingTile,
        snapshot_worker:bool,
        uniforms: Option<&wgpu::BindGroup>,
    ) -> Result<u64, GpuRasterError> {
        if pending.recorded() {return Ok(0);}
        if let Some((input, space, retirement)) = &pending.input {
            let transfer = self.prepare_transfer(device, *space)?;
            pipelines.normalize(device, encoder, &input.create_view(&Default::default()), &pending.view, &transfer,
                uniforms.ok_or(GpuRasterError::InvalidExtent)?, 0);
            pending.write.track(encoder);
            let epoch=self.decoded.heap().epoch();if let Some(slot)=self.viewed(&pending.view) {slot.pending=None;slot.touch(epoch);}
            if let Some(completion) = retirement.lock().unwrap().take() { encoder.on_submitted_work_done(move || {
            #[cfg(not(target_arch="wasm32"))]
            completion.complete();
            #[cfg(target_arch="wasm32")]
            drop(completion);
        }); }
            return Ok(0);
        }
        let prepared_pixels=pending.prepared();
        if (!snapshot_worker || cfg!(target_arch="wasm32")) && prepared_pixels.is_none() {return Err(GpuRasterError::NotReady);}
        let bytes = if pending.data.is_some() {
            let samples = pending.pixels.native()?;
            let target = if pending.texture.format() == wgpu::TextureFormat::Rgba32Float {
                let format=pending.input_format().ok_or(GpuRasterError::InvalidImage)?;
                self.inputs.iter().find(|input|input.texture.format()==format).ok_or(GpuRasterError::InvalidImage)?.texture.clone().into()
            } else { pending.texture.clone() };
            let decoded = match &prepared_pixels {
                Some(PreparedSourcePixels::NativeSamples(samples)) => samples.clone(),
                Some(PreparedSourcePixels::PremultipliedWorkingPixels(_)) => return Err(GpuRasterError::Color("Working source pixels have native decode settings".into())),
                None => {
                    #[cfg(not(target_arch="wasm32"))]
                    {device.source_samples.decode_on_worker(samples.tile).map_err(GpuRasterError::Color)?}
                    #[cfg(target_arch="wasm32")]
                    {return Err(GpuRasterError::NotReady);}
                },
            };
            let step = samples.depth.bytes();
            let prepared = prepared_pixels.is_some();
            let output = pending.data.map_or(4, SourceColor::prepared_channels);
            let channels = if prepared { output } else { samples.channels.count() };
            if !prepared && decoded.len() != (PAGE_SIZE * PAGE_SIZE) as usize * channels * step {
                return Err(GpuRasterError::Color("Prepared source samples have the wrong size".into()));
            }
            let bytes = (PAGE_SIZE * PAGE_SIZE) as usize * output * step;
            uploads.write_tile(encoder, &target, PAGE_SIZE * (output * step) as u32, |mapped| {
                if channels == output {
                    mapped.copy_from_slice(&decoded);
                } else {
                    // Expand channels in one row of scratch. Alpha is coverage;
                    // grayscale uses the declared RGB transfer on equal R/G/B.
                    let mut row = [0u8; PAGE_SIZE as usize * 16];
                    let bpp = samples.channels.count() * step;
                    let row_bytes = PAGE_SIZE as usize * 4 * step;
                    for (y, input) in decoded.chunks_exact(PAGE_SIZE as usize * bpp).enumerate() {
                        expand_source_row(input, &mut row[..row_bytes], samples.channels, samples.depth);
                        mapped
                            .slice(y * row_bytes..(y + 1) * row_bytes)
                            .copy_from_slice(&row[..row_bytes]);
                    }
                }
            })?;
            if pending.texture.format() == wgpu::TextureFormat::Rgba32Float {
                let transfer = self.prepare_transfer(device, samples.space)?;
                pipelines.normalize(device, encoder, &target.create_view(&Default::default()), &pending.view, &transfer,
                    uniforms.ok_or(GpuRasterError::InvalidExtent)?, 0);
            }
            bytes as u64
        } else {
            let Pixels::Image(source, coordinate) = &pending.pixels else {
                unreachable!()
            };
            match &prepared_pixels {
                Some(PreparedSourcePixels::PremultipliedWorkingPixels(bytes)) => {
                    uploads.write_tile(encoder, &pending.texture, PAGE_SIZE * 16, |mapped| mapped.copy_from_slice(bytes))?;
                }
                Some(PreparedSourcePixels::NativeSamples(_)) => return Err(GpuRasterError::Color("Native source samples require decode settings".into())),
                None => self.upload_icc(device, uploads, source, *coordinate, encoder, &pending.texture)?,
            }
            NORMALIZED_PAGE_BYTES
        };
        pending.write.track(encoder);
        let epoch=self.decoded.heap().epoch();if let Some(slot)=self.viewed(&pending.view) {slot.pending=None;slot.touch(epoch);}
        self.misses += 1;
        Ok(bytes)
    }

    fn upload_icc(
        &mut self,
        device: &crate::PipelineDevice,
        uploads: &mut crate::Uploads,
        source: &Arc<SourceImage>,
        coordinate: [u32; 2],
        encoder: &mut crate::submission::CommandEncoder,
        texture: &TileTexture,
    ) -> Result<(), GpuRasterError> {
        let weak = Arc::downgrade(source);
        let index = if let Some(index) = self.decoders.iter().position(|(s, _)| s.ptr_eq(&weak)) {
            index
        } else {
            // Keep the source native; decode into the document's working primaries.
            let decoder = layer_color::WorkingDecoder::new(
                &source.interpretation,
                self.destination,
                Default::default(),
            )
            .map_err(GpuRasterError::Color)?;
            if self.decoders.len() == DECODERS {
                self.decoders.pop_front();
            }
            self.decoders.push_back((weak, decoder));
            self.decoders.len() - 1
        };
        let decoder = self.decoders.remove(index).unwrap();
        self.pixels
            .resize((PAGE_SIZE * PAGE_SIZE) as usize, [0.; 4]);
        decoder
            .1
            .decode_tile_cached(source, coordinate, &mut self.pixels, &device.source_samples)
            .map_err(GpuRasterError::Color)?;
        self.decoders.push_back(decoder);
        upload_working_pixels(uploads, encoder, texture, &self.pixels)
    }
}

fn upload_working_pixels(uploads: &mut crate::Uploads, encoder: &mut crate::submission::CommandEncoder,
    texture: &TileTexture, pixels: &[[f32; 4]],
) -> Result<(), GpuRasterError> {
    if pixels.len() != (PAGE_SIZE * PAGE_SIZE) as usize { return Err(GpuRasterError::InvalidExtent); }
        uploads.write_tile(encoder, texture, PAGE_SIZE * 16, |mapped| {
            let mut row = [0u8; PAGE_SIZE as usize * 16];
            for (y, pixels) in pixels.as_chunks::<{ PAGE_SIZE as usize }>().0.iter().enumerate() {
                for (bytes, pixel) in row.as_chunks_mut::<16>().0.iter_mut().zip(pixels) {
                    for (channel, bytes) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let value = if channel == 3 {
                            pixel[3]
                        } else {
                            pixel[channel] * pixel[3]
                        };
                        bytes.copy_from_slice(&value.to_ne_bytes());
                    }
                }
                mapped
                    .slice(y * row.len()..(y + 1) * row.len())
                    .copy_from_slice(&row);
            }
        })
}

pub(crate) fn validate_raster(blob: &TileBlob, space: RgbSpace) -> Result<(), GpuRasterError> {
    let d = blob.descriptor;
    if d.channels == 1 && d.sample == layer_core::color::SampleType::Unsigned
        && matches!(d.bits_per_channel, 8 | 16) && d.encoding == TransferEncoding::Linear
        && d.alpha == AlphaAssociation::None { return Ok(()); }
    if !matches!(d.channels, 2 | 4)
        || d.bytes_per_pixel().is_none()
        || !matches!(
            d.alpha,
            AlphaAssociation::Straight | AlphaAssociation::PremultipliedLinear
        )
        || !(d.sample == layer_core::color::SampleType::Float && d.encoding == TransferEncoding::Linear && matches!(d.bits_per_channel, 16 | 32)
            || d.encoding == TransferEncoding::Profile
            || (d.encoding == TransferEncoding::Srgb && space == RgbSpace::Srgb))
    {
        return Err(GpuRasterError::Color(
            "Invalid native raster decode representation".into(),
        ));
    }
    Ok(())
}

/// Expand integer source channels without changing their codes or byte order.
/// Fixed pixel widths keep the hot upload path out of per-channel dynamic copies.
pub(crate) fn expand_source_row(input: &[u8], output: &mut [u8], channels: SourceChannels, depth: SampleDepth) {
    match (depth, channels) {
        (SampleDepth::U8, SourceChannels::Rgb) => {
            for (p, o) in input.as_chunks::<3>().0.iter().zip(output.as_chunks_mut::<4>().0.iter_mut()) {
                o.copy_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        (SampleDepth::U8, SourceChannels::Gray) => {
            for (p, o) in input.iter().zip(output.as_chunks_mut::<4>().0.iter_mut()) {
                o.copy_from_slice(&[*p, *p, *p, 255]);
            }
        }
        (SampleDepth::U8, SourceChannels::GrayAlpha) => {
            for (p, o) in input.as_chunks::<2>().0.iter().zip(output.as_chunks_mut::<4>().0.iter_mut()) {
                o.copy_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
        }
        (SampleDepth::U16, SourceChannels::Rgb) => {
            for (p, o) in input.as_chunks::<6>().0.iter().zip(output.as_chunks_mut::<8>().0.iter_mut()) {
                o.copy_from_slice(&[p[0], p[1], p[2], p[3], p[4], p[5], 255, 255]);
            }
        }
        (SampleDepth::U16, SourceChannels::Gray) => {
            for (p, o) in input.as_chunks::<2>().0.iter().zip(output.as_chunks_mut::<8>().0.iter_mut()) {
                o.copy_from_slice(&[p[0], p[1], p[0], p[1], p[0], p[1], 255, 255]);
            }
        }
        (SampleDepth::U16, SourceChannels::GrayAlpha) => {
            for (p, o) in input.as_chunks::<4>().0.iter().zip(output.as_chunks_mut::<8>().0.iter_mut()) {
                o.copy_from_slice(&[p[0], p[1], p[0], p[1], p[0], p[1], p[2], p[3]]);
            }
        }
        (SampleDepth::F32, SourceChannels::Rgb) => {
            for (p, o) in input.as_chunks::<12>().0.iter().zip(output.as_chunks_mut::<16>().0.iter_mut()) {
                o[..12].copy_from_slice(p);
                o[12..].copy_from_slice(&1f32.to_le_bytes());
            }
        }
        (SampleDepth::F16, SourceChannels::Rgb) => {
            for (p,o) in input.as_chunks::<6>().0.iter().zip(output.as_chunks_mut::<8>().0.iter_mut()) { o[..6].copy_from_slice(p); o[6..].copy_from_slice(&0x3c00u16.to_le_bytes()); }
        }
        (SampleDepth::F16 | SampleDepth::F32, SourceChannels::GrayAlpha) => {
            let step = depth.bytes();
            for (p, o) in input.chunks_exact(2 * step).zip(output.chunks_exact_mut(4 * step)) {
                for channel in o[..3 * step].chunks_exact_mut(step) { channel.copy_from_slice(&p[..step]); }
                o[3 * step..].copy_from_slice(&p[step..]);
            }
        }
        (SampleDepth::F16 | SampleDepth::F32, SourceChannels::Gray) => unreachable!("invalid HDR gray source"),
        (_, SourceChannels::Rgba | SourceChannels::Cmyk) => unreachable!("RGBA copies directly; CMYK uses its ICC transform"),
    }
}

fn builtin_settings(
    source: &SourceImage,
    coordinate: [u32; 2],
    destination: RgbSpace,
) -> Option<SourceColor> {
    let ColorProfile::Builtin(space) = source.interpretation.profile else {
        return None;
    };
    if source.interpretation.channels == SourceChannels::Cmyk {
        return None;
    }
    Some(rgb_settings(
        space,
        destination,
        source.interpretation.depth,
        std::array::from_fn(|i| {
            source.extent[i]
                .saturating_sub(coordinate[i] * PAGE_SIZE)
                .min(PAGE_SIZE)
        }),
        AlphaAssociation::Straight,
    ))
}
fn raster_settings(descriptor:PixelDescriptor,space:RgbSpace,destination:RgbSpace)->SourceColor {
    let depth=descriptor.depth();
    let mut color=rgb_settings(space,destination,depth,[PAGE_SIZE;2],descriptor.alpha);
    if descriptor.channels==1 {
        color.scalar=1;color.scalar_scale=1./depth.maximum() as f32;
        if crate::object_image_mips::native_scalar(descriptor) {color.representation=Representation::Scalar8;}
    }
    color
}
pub(super) fn folds_natively(descriptor:PixelDescriptor,space:RgbSpace,destination:RgbSpace)->bool {
    space==destination && descriptor.channels==4 && descriptor.depth()==SampleDepth::U8 && descriptor.alpha==AlphaAssociation::Straight
}
fn rgb_settings(
    space: RgbSpace,
    destination: RgbSpace,
    depth: SampleDepth,
    extent: [u32; 2],
    alpha: AlphaAssociation,
) -> SourceColor {
    let rows=space.linear_transform(destination).map(|row|[row[0] as f32,row[1] as f32,row[2] as f32,0.]);
    SourceColor {red:rows[0],green:rows[1],blue:rows[2],premultiplied:u32::from(alpha==AlphaAssociation::PremultipliedLinear),
        integer_max:if depth.is_float() {0.}else{depth.maximum() as f32},extent:extent.map(|side|side as f32),
        float_bits:u32::from(depth==SampleDepth::F32),identity:u32::from(space==destination),scalar:0,scalar_scale:0.,
        representation:match depth {SampleDepth::U8=>Representation::Unorm8,SampleDepth::U16=>Representation::Packed16,_=>Representation::Unpacked},
        display:0,transfer:space.into(),padding:0}

}

#[derive(Clone)]
pub(crate) struct Pipelines {
    layouts: [crate::bindings::Layout; 2],
    pub pipeline: Deferred<wgpu::RenderPipeline>,
    pub integer: Deferred<wgpu::RenderPipeline>,
}
impl Pipelines {
    pub fn new(device: &PipelineDevice, uniforms: &wgpu::BindGroupLayout) -> Self {
        let layouts = [false, true].map(|integer| crate::bindings::layout(device, "source normalization", &[
            crate::bindings::texture_of(0, wgpu::ShaderStages::FRAGMENT,
                if integer { wgpu::TextureSampleType::Uint } else { wgpu::TextureSampleType::Float { filterable: false } }, wgpu::TextureViewDimension::D2),
            crate::bindings::buffer(1, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }, false,
                wgpu::BufferSize::new(transfer::TABLE_BYTES)),
        ]));
        let [pipeline, integer] = std::array::from_fn(|index| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("source normalization"), bind_group_layouts: &[Some(uniforms), Some(&layouts[index])], immediate_size: 0,
            });
            let input = if index == 0 { r#"
@group(1) @binding(0) var encoded: texture_2d<f32>;
fn native_samples(p: vec2<i32>) -> vec4<u32> { return vec4<u32>(round(clamp(textureLoad(encoded,p,0),vec4(0.),vec4(1.))*255.)); }
fn display_samples(p: vec2<i32>) -> vec4<f32> { return textureLoad(encoded,p,0); }
"# } else { r#"
@group(1) @binding(0) var encoded: texture_2d<u32>;
fn native_samples(p: vec2<i32>) -> vec4<u32> {
    let value=textureLoad(encoded,p,0);
    if settings.representation==SOURCE_PACKED16 { return vec4(value.r&65535u,value.r>>16u,value.g&65535u,value.g>>16u); }
    return value;
}
fn display_samples(p: vec2<i32>) -> vec4<f32> { let code=native_samples(p); return vec4(vec3<f32>(code.rgb)/settings.integer_max, select(f32(code.a)/settings.integer_max,1.,code.a==u32(settings.integer_max))); }
"# };
            let shader = Deferred::wgsl(device, "source normalization", format!("{}\n{}\n{}\n{}\n{}",
                include_str!("../native_tiles/validity.wgsl"), include_str!("../native_tiles/coverage.wgsl"), include_str!("../native_tiles/decode.wgsl"), include_str!("source_color.wgsl"),
                include_str!("source_decode.wgsl").replace("SOURCE_INPUT", input)));
            let device = device.for_recipe();
            Deferred::pipeline(move |mode| fullscreen_pipeline_recipe(mode, &device, &layout, &shader, "fragment_main", None,
                wgpu::TextureFormat::Rgba32Float, "normalize source tile"))
        });
        Self { layouts, pipeline, integer }
    }
    fn index(texture: &wgpu::Texture) -> usize {
        usize::from(Self::integer_format(texture.format()))
    }
    fn integer_format(format: wgpu::TextureFormat) -> bool { matches!(format, wgpu::TextureFormat::Rg32Uint
        | wgpu::TextureFormat::Rgba8Uint | wgpu::TextureFormat::Rgba16Uint | wgpu::TextureFormat::Rgba32Uint) }
    pub(crate) fn for_format(&self, format: wgpu::TextureFormat) -> &Deferred<wgpu::RenderPipeline> {
        if Self::integer_format(format) { &self.integer } else { &self.pipeline }
    }
    #[allow(clippy::too_many_arguments)]
    fn normalize(&self, device: &PipelineDevice, encoder: &mut crate::submission::CommandEncoder, input: &wgpu::TextureView,
        output: &wgpu::TextureView, transfer: &transfer::NativeTransfer, uniforms: &wgpu::BindGroup, offset: u32,
    ) {
        let index = Self::index(input.texture());
        let binding = crate::bindings::group(device, "source normalization input", &self.layouts[index], [
            wgpu::BindingResource::TextureView(input), transfer.as_entire_binding(),
        ]);
        let attachments = [Some(attachment(output, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)))];
        #[cfg(test)]
        crate::test_support::PassCounts {normalizations:1,..Default::default()}.record();
        let mut pass = encoder.begin_render_pass(&descriptor(&attachments));
        pass.set_pipeline(if index == 0 { &self.pipeline } else { &self.integer });
        pass.set_bind_group(0, uniforms, &[offset]); pass.set_bind_group(1, &binding, &[]); pass.draw(0..3,0..1);
    }
}

#[cfg(test)]
pub(crate) mod tests;

pub(crate) fn encode_pending(r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder,
    pending: Arc<PendingTile>, class: crate::residency::Class,
) -> Result<bool, GpuRasterError> {
        #[cfg(test)]
        assert_reading("source upload encoding");
        if pending.recorded() {return Ok(true);}
        let admission = r.source_tiles.get_mut().preflight(&r.device, &pending);
        r.source_tiles.get_mut().flush_retired(encoder);
        admission?;
        if let Some(pipeline) = pending.pipeline(&r.scene_pipelines.source)
            && !r.compilation.require([pipeline],startup::VALIDATION) { return Err(GpuRasterError::NotReady); }
        if let Some(input)=pending.dependency() && !encode_pending(r,encoder,input.clone(),class)? {return Ok(false);}
        let Some(reservation)=r.reserve_upload(class,if pending.input.is_some() {0}else {NORMALIZED_PAGE_BYTES}) else {return Ok(false);};
        let binding = if pending.pipeline(&r.scene_pipelines.source).is_some() {
            let records = r.device.create_buffer(&wgpu::BufferDescriptor { label: Some("source normalization records"),
                size: 160, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let binding = uniform_binding(&r.device, &r.scene_pipelines.uniforms, &records);
            let mut data = [0; 144];
            if let Some(values)=pending.normalization_parameters() {values.write_uniform(&mut data);}
            r.uploads.write_at(encoder, &records, 0, &data)?;
            Some(binding)
        } else { None };
        let bytes = r.source_tiles.get_mut().encode(&r.device, &mut r.uploads, &r.scene_pipelines.source, encoder, &pending,r.snapshot_worker, binding.as_ref())?;
        r.charge_upload(encoder, reservation, bytes)?;
    Ok(true)
}

#[cfg(test)]
mod grant_tests {
    use super::*;
    #[test]
    fn source_color_uniform_matches_the_shader_layout() {
        assert_eq!(std::mem::size_of::<SourceColor>(),96);
        assert_eq!(std::mem::align_of::<SourceColor>(),16);
        assert_eq!(std::mem::offset_of!(SourceColor,integer_max),52);
        assert_eq!(std::mem::offset_of!(SourceColor,float_bits),64);
        assert_eq!(std::mem::offset_of!(SourceColor,representation),80);
        assert_eq!(std::mem::offset_of!(SourceColor,transfer),88);
    }
    #[test]
    fn tiny_upload_grants_defer_a_float_tile_without_underflow() {
        let mut cache = DecodedTiles::within(&Default::default(), Default::default());
        cache.admit_limits(NORMALIZED_PAGE_BYTES - 1);
        assert!(cache.uploads_full(crate::residency::Class::Visible));
        assert!(cache.admit_upload(crate::residency::Class::Visible, NORMALIZED_PAGE_BYTES / 4).is_ok());
        assert!(cache.admit_upload(crate::residency::Class::Visible, NORMALIZED_PAGE_BYTES).is_err());
        cache.admit_limits(NORMALIZED_PAGE_BYTES);
        assert!(!cache.uploads_full(crate::residency::Class::Visible));
    }
}
