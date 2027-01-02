use super::*;
use layer_core::raster::{ContentStamp, ContentVersion, RasterPlane};
use std::{hash::{Hash, Hasher}, sync::{Mutex, atomic::{AtomicBool, Ordering}}};
use crate::{IdMap, IdSet};

#[derive(Clone, Default)]
pub(crate) struct Declared {
    pub declarations:u64,
    pub rasters: IdMap<SourceTarget, raster::contents::Versions>,
    pub captures: IdMap<SourceTarget, Capture>,
    pub preview_inputs: IdMap<SourceTarget, Input>,
    pub previews: IdMap<SourceTarget, Arc<PreviewDeclaration>>,
    pub fill: Option<layer_render::FillPreview>,
    pub quality: PreviewQuality,
    pub vector_preview: Option<layer_render::VectorPreview>,
    pub vector_motion: Option<layer_render::VectorMotion>,
    pub vector_motion_edit: Option<crate::scene::MotionEdit>,
}
impl Declared {
    pub fn live(r:&WgpuRasterizer)->Self {
        Self {
            previews: r.preview_layers.iter().filter_map(|(&id, layer)| layer.declaration.as_ref().map(|d| (id, d.clone()))).collect(),
            fill: r.fill_preview.clone(),
            ..Self::default()
        }
    }
}
#[derive(Clone)]
pub(crate) struct Input { pub source:SceneSnapshot, pub version:ContentVersion }
impl Input {
    pub fn capture(r:&WgpuRasterizer,packet:FramePacket<'_>)->Result<Self,GpuRasterError> {
        let reads=Reads::of(packet)?;let mut rasters=IdMap::default();
        for target in &reads.targets {
            #[cfg(test)] record_read();
            match r.raster_versions(packet.scene,*target) {Ok(versions)=>{rasters.insert(*target,versions);},Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>{},Err(error)=>return Err(error)}
        }
        Self::from_reads(packet,rasters,&reads)
    }
    pub fn from_declared(packet:FramePacket<'_>,rasters:IdMap<SourceTarget,raster::contents::Versions>)->Result<Self,GpuRasterError> {
        Self::from_reads(packet,rasters,&Reads::of(packet)?)
    }
    fn from_reads(packet:FramePacket<'_>,rasters:IdMap<SourceTarget,raster::contents::Versions>,reads:&Reads)->Result<Self,GpuRasterError> {
        let frame=Prepared::read(packet,Declared {rasters,..Declared::default()},reads)?;
        Ok(Self {version:frame.authored_version(&reads.node)?,source:frame.snapshot.scene.clone()})
    }
}
struct Reads {node:graph::Node,targets:BTreeSet<SourceTarget>,effects:BTreeSet<OccurrenceHandle>}
impl Reads {
    fn of(packet:FramePacket<'_>)->Result<Self,GpuRasterError> {
        let node=graph::compose(packet,None,None,0,packet.scene.composition().color.space,None,None)?;
        let (mut targets,effects)=node.reads();targets.extend(packet.dab_batches.iter().map(|batch|batch.target));
        Ok(Self {node,targets,effects})
    }
}
#[derive(Clone)]
pub(crate) struct Capture {
    source: SceneSnapshot,
    versions: raster::contents::Versions,
    preview: layer_render::TransformTarget,
    moving: bool,
    definition: ContentVersion,
    authored: ContentVersion,
    cut: ContentVersion,
    taps:u32,
    mesh: Option<paint_transform::mesh::PlacedMesh>,
}
impl Capture {
    pub fn new(source:SceneSnapshot,versions:raster::contents::Versions,preview:layer_render::TransformTarget,moving:bool,
        mesh:Option<paint_transform::mesh::PlacedMesh>)->Self {
        let context=recipe(&source.view().composition().color);
        let definition=ContentVersion::derive(context,&[transform_version(&preview,moving)]);
        let authored=ContentVersion::derive(context,&[transform_version(&preview,false)]);
        let cut=ContentVersion::derive(context,&[cut_version(&preview,moving)]);
        let taps=crate::pixel_transform::exact_taps(&preview.drawn(moving));
        let mesh=mesh.or_else(||preview.drawn(moving).placement.mesh.as_ref().map(|mesh|
            paint_transform::mesh::PlacedMesh::from_geometry(Arc::new(paint_transform::mesh::MeshGeometry::new(mesh,preview.drawn(moving).placement.outer,None)))));
        Self {source,versions,preview,moving,definition,authored,cut,taps,mesh}
    }
    pub fn with_preview(&self,preview:layer_render::TransformTarget,moving:bool,mesh:Option<paint_transform::mesh::PlacedMesh>)->Self {
        Self::new(self.source.clone(),self.versions.clone(),preview,moving,mesh).with_taps(self.taps)
    }
    pub fn with_taps(mut self,taps:u32)->Self {self.taps=taps;self}
    pub fn original(&self,plane:RasterPlane,coordinate:[u32;2])->ContentVersion {self.versions.tile(plane,coordinate)}
    pub fn cut(&self,plane:RasterPlane,coordinate:[u32;2])->ContentVersion {
        ContentVersion::derive(recipe(&raster::contents::index(plane)),&[self.cut.clone(),self.original(plane,coordinate)])
    }
    pub fn matches_context(&self,scene:SceneView<'_>)->bool {
        self.source.view().composition().color==scene.composition().color
            && self.source.view().target_extent(self.preview.target)==scene.target_extent(self.preview.target)
    }
    fn authored_content(&self,pigment_only:bool)->ContentVersion {
        let plane=source_plane(self.preview.target);let mut inputs=vec![self.authored.clone(),self.versions.root(plane)];
        if !pigment_only && plane==RasterPlane::Color {inputs.push(self.versions.root(RasterPlane::WatercolorWetness));}
        ContentVersion::derive(0x63617074757265,&inputs)
    }
    pub fn source_versions(&self)->&raster::contents::Versions {&self.versions}
    pub fn desired_preview(&self)->&layer_render::TransformTarget {&self.preview}
    pub fn moving(&self)->bool {self.moving}
    pub fn matches_source(&self,plane:RasterPlane,current:&raster::contents::Versions)->Option<bool> {self.versions.root(plane).matches(&current.root(plane))}
    pub fn version(&self,plane:RasterPlane,region:DocRect,taps:u32)->Result<ContentVersion,GpuRasterError> {
        Ok(ContentVersion::derive(recipe(&(taps,raster::contents::index(plane))),&[self.region_version(plane,region.translated(self.source.view().target_offset(self.preview.target)),false)?]))
    }
    fn content(&self,region:DocRect,global:bool,pigment_only:bool)->Result<ContentVersion,GpuRasterError> {
        let plane=source_plane(self.preview.target);
        let mut inputs=vec![self.region_version(plane,region,global)?];
        if !pigment_only && plane==RasterPlane::Color {inputs.push(self.region_version(RasterPlane::WatercolorWetness,region,global)?);}
        Ok(ContentVersion::derive(0x6361_7074_7572_6502,&inputs))
    }
    fn region_version(&self,plane:RasterPlane,region:DocRect,global:bool)->Result<ContentVersion,GpuRasterError> {
        let target=self.preview.target;let scene=self.source.view();let extent=scene.target_extent(target);
        if global {
            return Ok(ContentVersion::derive(recipe(&self.taps),&[self.definition.clone(),self.versions.root(plane)]));
        }
        let region=region.translated(scene.target_offset(target).map(|value|-value)).to_rect();
        let mut needed=paint_transform::snapshot::source_region(&self.preview.drawn(self.moving),region,extent,self.mesh.clone())?;
        if let Some(selection)=self.preview.selection.as_ref().filter(|selection|!selection.inverted) {
            needed=needed.intersect(pixel_rect(selection.bounds(),extent));
        }
        let (tag,mut inputs)=if needed.is_empty() {
            (0x6361_7074_7572_6501,vec![self.cut.clone()])
        } else {
            (recipe(&self.taps),vec![self.definition.clone(),self.versions.region(plane,needed)])
        };
        if self.preview.selection.is_some() || self.preview.transform.keep_source {
            inputs.push(self.versions.region(plane,pixel_rect(region,extent)));
        }
        Ok(ContentVersion::derive(tag,&inputs))
    }
}
#[derive(Clone)]
struct Definition { version:ContentVersion, global:bool }
#[derive(Clone)]
pub(crate) struct Snapshot {
    scene: SceneSnapshot,
    adopted_scene: std::sync::OnceLock<SceneSnapshot>,
    pending_adoption: Option<(layer_core::authored::PaintHandle, u64)>,
    rasters: IdMap<SourceTarget, raster::contents::Versions>,
    captures: IdMap<SourceTarget, Capture>,
    previews: IdMap<SourceTarget, Arc<PreviewDeclaration>>,
    vector_preview: Option<(layer_render::VectorPreview,ContentVersion)>,
    vector_motion: Option<(layer_render::VectorMotion,ContentVersion)>,
    effects: IdMap<OccurrenceHandle,Definition>,
    moving: Option<OccurrenceHandle>,
    watercolor: IdMap<SourceTarget, WatercolorLayerStyle>,
    stamp_versions: IdMap<SourceTarget, raster::contents::StampView>,
    context: ContentStamp,
}
fn same_artwork_roots(a:&layer_core::authored::Artwork,b:&layer_core::authored::Artwork)->bool {
    a.compositions.same_root(&b.compositions) && a.stacks.same_root(&b.stacks)
        && a.occurrences.same_root(&b.occurrences) && a.paint.same_root(&b.paint)
        && a.objects.same_root(&b.objects) && a.vectors.same_root(&b.vectors)
        && a.coverage.same_root(&b.coverage) && a.effects.same_root(&b.effects)
}
fn same_non_paint_artwork(a:&layer_core::authored::Artwork,b:&layer_core::authored::Artwork)->bool {
    a.id==b.id && a.root==b.root && a.default_output==b.default_output
        && a.compositions.same_root(&b.compositions) && a.stacks.same_root(&b.stacks)
        && a.occurrences.same_root(&b.occurrences) && a.objects.same_root(&b.objects)
        && a.vectors.same_root(&b.vectors) && a.coverage.same_root(&b.coverage)
        && a.effects.same_root(&b.effects) && a.selections.same_root(&b.selections)
        && a.guides.same_root(&b.guides) && a.outputs.same_root(&b.outputs)
        && a.import_reports.same_root(&b.import_reports) && a.import_notes.same_root(&b.import_notes)
        && (Arc::ptr_eq(&a.metadata,&b.metadata) || a.metadata==b.metadata)
        && (Arc::ptr_eq(&a.extensions,&b.extensions) || a.extensions==b.extensions)
}
fn same_paint_with_adoption(a:&layer_core::authored::Store<layer_core::authored::PaintSource>,b:&layer_core::authored::Store<layer_core::authored::PaintSource>,paint:layer_core::authored::PaintHandle,pub_id:u64)->bool {
    a.capacity()==b.capacity() && paint.index()<a.capacity() as u32 && (0..a.capacity()).all(|index| {
        let h=layer_core::authored::PaintHandle::from_index(index as u32);
        a.id(h)==b.id(h) && if h==paint {
            a.get(h).zip(b.get(h)).is_some_and(|(old,new)| old.domain==new.domain && old.base==new.base
                && (Arc::ptr_eq(&old.operations,&new.operations) || old.operations==new.operations)
                && new.raster.identity()==pub_id && !new.raster.failed() && new.raster.host_backed())
        } else {
            match (a.shared(h),b.shared(h)) { (Some(x),Some(y))=>Arc::ptr_eq(x,y), (None,None)=>true, _=>false }
        }
    })
}
impl Snapshot {
    fn effective_scene(&self)->&SceneSnapshot {self.adopted_scene.get().unwrap_or(&self.scene)}
    fn effective_versions(&self,id:SourceTarget)->Option<&raster::contents::Versions> {self.stamp_versions.get(&id).map(raster::contents::StampView::visible).or_else(||self.rasters.get(&id))}
    fn preview_level(&self,id:SourceTarget)->u32 {self.previews.get(&id).map_or(0,|preview|preview.quality.level)}
    fn source_level(&self,id:SourceTarget,frame:SourceFrame,extent:[u32;2],region:Option<DocRect>,input_level:i32,moving:bool)->u32 {
        let level=source_level(input_level,frame,moving,0);
        let footprint=region.map_or(PixelRect::full(extent),|region|source_local(frame,extent,region,level,moving,self.watercolor.get(&id).copied()));
        self.previews.get(&id).filter(|preview|preview.quality.level>level && preview.affects(footprint)).map_or(level,|preview|preview.quality.level)
    }
    fn changed_targets(&self,before:&Self)->std::collections::BTreeSet<SourceTarget> {
        let unchanged=|id,a:Option<&raster::contents::Versions>,b:Option<&raster::contents::Versions>|match (a,b) {
            (Some(before),Some(after))=>[source_plane(id),RasterPlane::WatercolorWetness].into_iter().all(|plane|before.root(plane).identity()==after.root(plane).identity()),
            _=>false,
        };
        let mut changed=before.rasters.keys().chain(self.rasters.keys()).filter(|&&id| {
            !unchanged(id,before.effective_versions(id),self.effective_versions(id))
                || (before.stamp_versions.contains_key(&id) || self.stamp_versions.contains_key(&id))
                    && !unchanged(id,before.rasters.get(&id),self.rasters.get(&id))
        }).copied().collect::<std::collections::BTreeSet<_>>();
        for &id in self.previews.keys().chain(before.previews.keys()) {
            if !Option::zip(self.previews.get(&id),before.previews.get(&id)).is_some_and(|(after,before)|Arc::ptr_eq(after,before)) {
                changed.insert(id);
            }
        }
        changed
    }
    fn continues(&self,before:&Self)->bool {
        let (scene,previous)=(self.effective_scene(),before.effective_scene());
        let version=|version:&ContentVersion|version.identity();
        scene.owner!=0 && scene.owner==previous.owner && scene.revision==previous.revision && scene.scope==previous.scope
            && scene.offset==previous.offset && scene.context.phases==previous.context.phases && self.context==before.context && self.moving==before.moving
            && self.watercolor==before.watercolor && self.captures.is_empty() && before.captures.is_empty()
            && self.effects.len()==before.effects.len() && self.effects.iter().all(|(handle,definition)|before.effects.get(handle)
                .is_some_and(|previous|previous.global==definition.global && version(&previous.version)==version(&definition.version)))
            && self.vector_preview.as_ref().map(|(_,preview)|version(preview))==before.vector_preview.as_ref().map(|(_,preview)|version(preview))
            && self.vector_motion.as_ref().map(|(_,motion)|version(motion))==before.vector_motion.as_ref().map(|(_,motion)|version(motion))
    }
}
#[derive(Clone)]
struct Expression(graph::Node);
impl PartialEq for Expression {fn eq(&self,other:&Self)->bool {Arc::ptr_eq(&self.0,&other.0)}}
impl Eq for Expression {}
impl Hash for Expression {fn hash<H:Hasher>(&self,state:&mut H) {Arc::as_ptr(&self.0).hash(state);}}
#[derive(Clone, PartialEq, Eq, Hash)]
struct Request {node:Expression,region:[i64;4],level:i32,input_level:u32,global:bool,source_chunk:bool}
impl Request {
    fn new(node:&graph::Node,region:DocRect,level:i32,input_level:u32,global:bool,source_chunk:bool)->Self {
        Self {node:Expression(node.clone()),region:[region.min[0],region.min[1],region.max[0],region.max[1]],level,input_level,global,source_chunk}
    }
    fn region(&self)->DocRect {DocRect {min:[self.region[0],self.region[1]],max:[self.region[2],self.region[3]]}}
}
struct Entry {version:ContentVersion,dependents:Vec<Request>,used:u64}
#[derive(Default)]
struct Keys {entries:IdMap<Request,Entry>,readers:IdMap<SourceTarget,IdMap<Request,PixelRect>>,epoch:u64,kept:usize}
impl Keys {
    fn get(&mut self,request:&Request,parent:Option<&Request>)->Option<ContentVersion> {
        let entry=self.entries.get_mut(request)?;
        entry.used=self.epoch;
        if let Some(parent)=parent && !entry.dependents.contains(parent) {entry.dependents.push(parent.clone());}
        Some(entry.version.clone())
    }
    fn insert(&mut self,request:Request,version:ContentVersion,parent:Option<&Request>,read:Option<(SourceTarget,PixelRect)>) {
        if let Some((id,local))=read {self.readers.entry(id).or_default().insert(request.clone(),local);}
        self.entries.insert(request,Entry {version,dependents:parent.into_iter().cloned().collect(),used:self.epoch});
    }
    fn invalidate(&mut self,id:SourceTarget,changed:impl Fn(PixelRect)->bool,regions:&mut Vec<(i32,DocRect)>) {
        let Some(readers)=self.readers.get_mut(&id) else {return;};
        let mut stale=readers.iter().filter(|(_,local)|changed(**local)).map(|(request,_)|request.clone()).collect::<Vec<_>>();
        for request in &stale {readers.remove(request);}
        while let Some(request)=stale.pop() {
            if let Some(entry)=self.entries.remove(&request) {
                if !request.source_chunk {regions.push((request.level,request.region()));}
                stale.extend(entry.dependents);
            }
        }
    }
    fn advance(&mut self,regions:&mut Vec<(i32,DocRect)>) {
        if self.entries.len()>2*self.kept+256 {
            let mut children:IdMap<&Request,Vec<&Request>>=IdMap::default();
            for (request,entry) in &self.entries {for parent in &entry.dependents {children.entry(parent).or_default().push(request);}}
            let mut kept=IdSet::default();
            let mut pending:Vec<&Request>=self.entries.iter().filter(|(_,entry)|entry.used==self.epoch).map(|(request,_)|request).collect();
            while let Some(request)=pending.pop() {if kept.insert(request) {pending.extend(children.get(request).into_iter().flatten());}}
            let dropped=self.entries.keys().filter(|request|!kept.contains(request)).cloned().collect::<Vec<_>>();
            for request in &dropped {if self.entries.remove(request).is_some() && !request.source_chunk {regions.push((request.level,request.region()));}}
            let entries=&self.entries;
            self.readers.retain(|_,readers| {readers.retain(|request,_|entries.contains_key(request));!readers.is_empty()});
            self.kept=self.entries.len();
        }
        self.epoch+=1;
    }
}
pub(crate) struct Prepared {
    snapshot: Arc<Snapshot>,
    memo: Mutex<Keys>,
    authored: Mutex<IdMap<Expression,Authored>>,
    declarations:u64,
}
#[derive(Clone)]
struct Authored {version:ContentVersion,reads:Arc<[SourceTarget]>}
fn read_together(reads:&mut Arc<[SourceTarget]>,child:&Arc<[SourceTarget]>) {
    if reads.is_empty() || reads==child {*reads=child.clone();}
    else if !child.is_empty() {
        let mut union=reads.iter().chain(child.iter()).copied().collect::<Vec<_>>();union.sort();union.dedup();*reads=union.into();
    }
}
impl Prepared {
    #[cfg(test)]
    pub fn capture(r:&WgpuRasterizer,packet:FramePacket<'_>,declared:Declared)->Result<Self,GpuRasterError> {
        Self::capture_from(r,packet,declared,None)
    }
    pub fn capture_from(r:&WgpuRasterizer,packet:FramePacket<'_>,mut declared:Declared,previous:Option<&Self>)->Result<Self,GpuRasterError> {
        declared.declarations=r.raster_declarations();
        let reads=Reads::of(packet)?;
        let mut pending_adoption=None;
        for target in &reads.targets {
            #[cfg(test)] record_read();
            if !declared.rasters.contains_key(target) {
                match r.raster_versions(packet.scene,*target) {
                    Ok(versions)=>{
                        declared.rasters.insert(*target,versions);
                        if let SourceTarget::Paint(paint)=*target && r.live_preserved_target!=Some(*target) && r.stamp.display_base_versions(*target).is_none()
                            && let Some(scene_rev)=packet.scene.raster(*target) && let Some(current)=r.raster.as_ref().and_then(|rt|rt.targets.get(target))
                            && let Some(pub_id)=r.stamp.pending_private_publication(*target,scene_rev,&current.revision) {
                            pending_adoption=Some((paint,pub_id));
                        }
                    },
                    Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>{},
                    Err(error)=>return Err(error),
                }
            }
        }
        let mut needed=Vec::new();
        if let Some(desired)=r.transform_preview.as_ref() {
            let mut add = |moving, target: &layer_render::TransformTarget| -> Result<(), GpuRasterError> {
                if declared.captures.contains_key(&target.target) { return Ok(()); }
                match r.transforms.as_ref().ok_or(GpuRasterError::NotReady).and_then(|transforms| transforms.declared_capture(r, packet.scene, moving, target)) {
                    Ok(capture) => { declared.captures.insert(target.target, capture); Ok(()) }
                    Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_)) => { needed.push(target.target); Ok(()) }
                    Err(error) => Err(error),
                }
            };
            if r.refused_transform.as_ref() == Some(desired) {
                if let Some(transforms) = r.transforms.as_ref() {
                    for (moving, target) in transforms.shown_targets() { add(moving, target)?; }
                }
            } else {
                for target in &desired.targets { add(desired.moving, target)?; }
            }
        }
        if declared.previews.is_empty() {
            match PreviewDeclaration::capture_all(r,packet,declared.quality,declared.preview_inputs.clone(),declared.fill.clone()) {
                Ok(previews)=>declared.previews=previews.into_iter().map(|(id,preview)|(id,Arc::new(preview))).collect(),
                Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=> {
                    for target in packet.dab_batches.iter().filter(|batch|crate::preview_batch(batch) && !crate::uses_stamp_storage_batch(batch)).map(|batch|batch.target).chain(declared.fill.as_ref().map(|fill|fill.target)) {
                        if !needed.contains(&target) {needed.push(target);}
                    }
                },
                Err(error)=>return Err(error),
            }
        }
        declared.vector_preview=declared.vector_preview.or_else(||r.vector_preview.clone());
        if declared.vector_motion.is_none() {
            declared.vector_motion=r.composed_vector_motion().map(|(motion,_)|motion.clone());
            declared.vector_motion_edit=r.vector_motion_edit_drawn.clone().filter(|_|declared.vector_motion.is_some());
        }
        let mut prepared=Self::read(packet,declared,&reads)?;
        let snapshot=Arc::get_mut(&mut prepared.snapshot).unwrap();snapshot.moving=r.moving_layer;
        for (handle,definition) in &mut snapshot.effects {
            if packet.scene.effect(*handle).is_some_and(|effect|effect.program.analysis().is_some()) {
                let guide=crate::effects::Gpu::analysis_resource(r,*handle).map_or(0,|resource|resource.identity());
                definition.version=ContentVersion::derive(recipe(&guide),std::slice::from_ref(&definition.version));
            }
        }
        for target in needed {snapshot.rasters.remove(&target);snapshot.captures.remove(&target);}
        for target in reads.targets {
            if r.transforms.as_ref().is_some_and(|transforms|transforms.display_source(target)) && !snapshot.captures.contains_key(&target) {snapshot.rasters.remove(&target);}
            if let Some(style)=r.watercolor_style(target) {snapshot.watercolor.insert(target,style);}
            if let Some(sig)=r.stamp_overlay_signature(target)
                && let Some(base)=snapshot.rasters.get(&target)
            {
                let prior=previous.and_then(|frame|frame.snapshot.stamp_versions.get(&target));
                snapshot.stamp_versions.insert(target,raster::contents::StampView::update(base,source_plane(target),sig,prior));
            }
        }
        snapshot.pending_adoption=pending_adoption.filter(|&(paint,_)| {
            let target=SourceTarget::Paint(paint);
            !r.stamp.has_hidden_display() && snapshot.rasters.contains_key(&target) && !snapshot.captures.contains_key(&target)
                && r.transforms.as_ref().is_none_or(|transforms|!transforms.display_source(target))
        });
        Ok(prepared)
    }
    #[cfg(test)]
    pub fn from_scene(packet:FramePacket<'_>,declared:Declared)->Result<Self,GpuRasterError> {Self::read(packet,declared,&Reads::of(packet)?)}
    fn read(packet:FramePacket<'_>,mut declared:Declared,reads:&Reads)->Result<Self,GpuRasterError> {
        let mut watercolor=IdMap::default();
        for target in reads.targets.iter().copied() {
            #[cfg(test)] record_read();
            if let std::collections::hash_map::Entry::Vacant(e) = declared.rasters.entry(target) {
                match raster::contents::declared_versions(packet.scene,target) {Ok(versions)=>{e.insert(versions);},Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>{},Err(error)=>return Err(error)}
            }
            if let Some(data)=packet.scene.raster(target).and_then(|root|root.try_data())
                && let Some(style)=data.map_err(GpuRasterError::Effect)?.watercolor {watercolor.insert(target,WatercolorLayerStyle {wet_edge:style.wet_edge,burnt_edge:style.burnt_edge,edge_width:style.edge_width});}
        }
        let previews=if !declared.previews.is_empty() {
            std::mem::take(&mut declared.previews)
        } else {
            match PreviewDeclaration::from_scene_all(packet,declared.rasters.clone(),declared.preview_inputs.clone(),declared.quality,declared.fill.clone(),None) {
                Ok(previews)=>previews.into_iter().map(|(id,preview)|(id,Arc::new(preview))).collect(),
                Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=> {
                    for target in packet.dab_batches.iter().filter(|batch|crate::preview_batch(batch) && !crate::uses_stamp_storage_batch(batch)).map(|batch|batch.target).chain(declared.fill.as_ref().map(|fill|fill.target)) {
                        declared.rasters.remove(&target);declared.captures.remove(&target);
                    }
                    IdMap::default()
                },
                Err(error)=>return Err(error),
            }
        };
        let mut context=Recipe::new();context.add(&(packet.document_extent,packet.scene.composition().color));context.tag(&packet.blend_space);
        let effects=reads.effects.iter().filter_map(|handle|packet.scene.effect(*handle).map(|effect|(*handle,effect))).map(|(handle,effect)| {
            let version=ContentVersion::derive(u128::from(crate::effects::effective_phase(packet.scene,handle,packet.time_seconds).to_bits()),&[effect_version(effect)?]);
            let (opacity,blend,coverage)=crate::effects::occurrence_controls(packet.scene,handle);
            let version=ContentVersion::derive(recipe(&(opacity.to_bits(),blend.code(),coverage.to_bits())),&[version]);
            Ok((handle,Definition {version,global:effect.program.analysis().is_some() || effect.program.passes.iter().any(|pass|matches!(pass.sampling,layer_core::EffectSampling::Document))}))
        }).collect::<Result<_,GpuRasterError>>()?;
        let vector_preview=declared.vector_preview.map(|preview| {let version=ContentVersion::derive(0,&preview.paths.iter().map(path_version).collect::<Vec<_>>());(preview,version)});
        let vector_motion=declared.vector_motion.map(|motion| {
            let inputs:Vec<_>=std::iter::once(ContentVersion::derive(recipe(&motion.items),&[])).chain(match &declared.vector_motion_edit {
                Some(crate::scene::MotionEdit::Layer(layer))=>vec![layer.content_version()],
                edit=>crate::scene::edited_paths(edit.as_ref()).iter().map(path_version).collect(),
            }).collect();
            (motion.clone(),ContentVersion::derive(recipe(&motion.transform.0.map(f64::to_bits)),&inputs))
        });
        let mut prepared=Self::from_snapshot(Arc::new(Snapshot {scene:packet.scene.snapshot(),adopted_scene:std::sync::OnceLock::new(),pending_adoption:None,rasters:declared.rasters,captures:declared.captures,
            previews,vector_preview,vector_motion,effects,moving:None,watercolor,stamp_versions:IdMap::default(),context:context.0}));
        prepared.declarations=declared.declarations;Ok(prepared)
    }
    #[cfg(test)]
    pub fn snapshot(&self)->Arc<Snapshot> {self.snapshot.clone()}
    pub fn from_snapshot(snapshot:Arc<Snapshot>)->Self {Self {snapshot,memo:Mutex::new(Keys::default()),authored:Mutex::new(IdMap::default()),declarations:0}}
    pub(super) fn declarations(&self)->u64 {self.declarations}
    pub(super) fn carry(&self,previous:&Self)->Option<Vec<(i32,DocRect)>> {
        let mut keys=std::mem::take(&mut *previous.memo.lock().unwrap());
        let (s,before)=(&*self.snapshot,&*previous.snapshot);
        if !s.continues(before) {return None;}
        let mut authored=std::mem::take(&mut *previous.authored.lock().unwrap());
        let changed=s.changed_targets(before);
        while {let held=authored.len();authored.retain(|node,entry|Arc::strong_count(&node.0)>1 && !entry.reads.iter().any(|id|changed.contains(id)));authored.len()<held} {}
        *self.authored.lock().unwrap()=authored;
        let mut regions=Vec::new();
        for id in before.rasters.keys() {
            let mut changed=Vec::new();
            let same=s.effective_versions(*id).is_some_and(|after|before.effective_versions(*id).unwrap().changes(after,|coordinate|changed.push(page_rect(coordinate))))
                && (!(before.stamp_versions.contains_key(id) || s.stamp_versions.contains_key(id))
                    || s.rasters.get(id).is_some_and(|after|before.rasters.get(id).unwrap().changes(after,|coordinate|changed.push(page_rect(coordinate)))));
            if same {
                let bounds=changed.iter().fold(PixelRect::EMPTY,|bounds,tile|bounds.union(*tile));
                keys.invalidate(*id,|local|!local.intersect(bounds).is_empty() && changed.iter().any(|tile|!local.intersect(*tile).is_empty()),&mut regions);
            }else {keys.invalidate(*id,|_|true,&mut regions);}
        }
        let preview_ids: BTreeSet<_> = s.previews.keys().chain(before.previews.keys()).copied().collect();
        for id in preview_ids {
            if !Option::zip(s.previews.get(&id),before.previews.get(&id)).is_some_and(|(after,before)|Arc::ptr_eq(after,before)) {
                for preview in s.previews.get(&id).into_iter().chain(before.previews.get(&id)) {keys.invalidate(id,|local|preview.affects(local),&mut regions);}
            }
        }
        keys.advance(&mut regions);
        *self.memo.lock().unwrap()=keys;
        let mut levels=BTreeMap::<i32,DocRect>::new();
        for (level,region) in regions {let bounds=levels.entry(level).or_default();*bounds=bounds.union(region);}
        Some(levels.into_iter().collect())
    }
    pub(super) fn contact_continues(&self,last:&Self,target:SourceTarget)->Option<std::collections::BTreeSet<[u32;2]>> {
        let (s,before)=(&*self.snapshot,&*last.snapshot);
        if !s.continues(before) || s.rasters.len()!=before.rasters.len() || s.preview_level(target)!=before.preview_level(target) {return None;}
        let unchanged=|plane,before:&raster::contents::Versions,after:&raster::contents::Versions|before.root(plane).identity()==after.root(plane).identity();
        let mut changed=std::collections::BTreeSet::new();
        for id in before.rasters.keys() {
            let stamped=before.stamp_versions.contains_key(id) || s.stamp_versions.contains_key(id);
            let pairs=[
                Some((before.rasters.get(id)?,s.rasters.get(id)?)),
                if stamped {Some((before.effective_versions(*id)?,s.effective_versions(*id)?))} else {None},
            ];
            for (versions,after) in pairs.into_iter().flatten() {
                if !unchanged(RasterPlane::Mask,versions,after) {return None;}
                if *id!=target {
                    if !unchanged(RasterPlane::Color,versions,after) || !unchanged(RasterPlane::WatercolorWetness,versions,after) {return None;}
                }else if !versions.changes(after,|coordinate|{changed.insert(coordinate);}) {return None;}
            }
        }
        if s.previews.len()>1 || before.previews.len()>1 {return None;}
        if !Option::zip(s.previews.get(&target),before.previews.get(&target)).is_some_and(|(after,before)|Arc::ptr_eq(after,before))
            || s.previews.keys().chain(before.previews.keys()).any(|&id|id!=target) {
            for preview in s.previews.values().chain(before.previews.values()) {
                if preview.target!=target || preview.fill.is_some() {return None;}
                changed.extend(preview.commands.iter().flat_map(|command|command.outputs.iter().copied()));
            }
        }
        Some(changed)
    }
    pub(super) fn watercolor(&self,target:SourceTarget)->bool {self.snapshot.watercolor.contains_key(&target)}
    pub(crate) fn prepare_from(r:&WgpuRasterizer,packet:FramePacket<'_>,previous:Option<&Self>)->Result<Arc<Self>,GpuRasterError> {
        Self::capture_from(r,packet,Declared::live(r),previous).map(Arc::new)
    }
    pub(super) fn holds_scene(&self,scene:SceneView<'_>)->bool {
        let held=self.snapshot.effective_scene();
        scene.owner()!=0 && scene.owner()==held.owner && scene.revision()==held.revision && scene.offset()==held.offset
            && scene.scope().map_or(held.scope==Default::default(),|scope|*scope==held.scope)
            && same_artwork_roots(scene.artwork(),&held.artwork)
    }
    pub(super) fn adoptable_scene(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->Option<SceneSnapshot> {
        if self.snapshot.adopted_scene.get().is_some() || packet.reset_layers || !packet.restore_rasters.is_empty() || r.stamp.has_hidden_display() {return None;}
        let (paint,pub_id)=self.snapshot.pending_adoption?;
        let (scene,held,target)=(packet.scene,&self.snapshot.scene,SourceTarget::Paint(paint));
        let current=r.raster.as_ref().and_then(|rt|rt.targets.get(&target))?;
        let ok=scene.owner()!=0 && scene.owner()==held.owner && held.revision.checked_add(1)==Some(scene.revision())
            && scene.offset()==held.offset && scene.scope().map_or(held.scope==Default::default(),|scope|*scope==held.scope)
            && packet.document_extent==scene.composition().size
            && r.live_preserved_target!=Some(target) && r.stamp.display_base_versions(target).is_none()
            && r.transforms.as_ref().is_none_or(|t|!t.display_source(target))
            && current.revision.identity()==pub_id && !current.revision.failed()
            && same_non_paint_artwork(&held.artwork,scene.artwork())
            && same_paint_with_adoption(&held.artwork.paint,&scene.artwork().paint,paint,pub_id);
        let next=ok.then(||scene.snapshot())?;
        (next.context.phases==held.context.phases && (Arc::ptr_eq(&next.index,&held.index) || next.index==held.index)).then_some(next)
    }
    pub(super) fn install_adopted_scene(&self,next:SceneSnapshot)->bool {self.snapshot.adopted_scene.set(next).is_ok()}
    pub(super) fn scene_snapshot(&self)->SceneSnapshot {self.snapshot.effective_scene().clone()}
    pub(super) fn same_committed_scene(&self,other:&SceneSnapshot)->bool {
        let now=self.snapshot.effective_scene();
        now.owner==other.owner && now.artwork.id==other.artwork.id && now.artwork.root==other.artwork.root
            && now.offset==other.offset && now.scope==other.scope && now.context.phases==other.context.phases
            && same_artwork_roots(&now.artwork,&other.artwork)
    }
    pub(super) fn reader_regions(&self,target:SourceTarget,level:i32)->Vec<(PixelRect,Vec<DocRect>)> {
        let memo=self.memo.lock().unwrap();
        let Some(readers)=memo.readers.get(&target) else {return Vec::new();};
        readers.iter().map(|(request,local)| {
            let mut regions=Vec::new();let mut seen=IdSet::default();let mut stack=vec![request];
            while let Some(request)=stack.pop() {
                if !seen.insert(request) {continue;}
                let Some(entry)=memo.entries.get(request) else {continue;};
                if !request.source_chunk && request.level==level {regions.push(request.region());}
                stack.extend(&entry.dependents);
            }
            (*local,regions)
        }).collect()
    }
    pub(super) fn cell_reads(&self,target:SourceTarget,node:&graph::Node,level:i32,input_level:u32,cells:&[([u32;2],PixelRect)])->IdMap<[u32;2],Arc<[PixelRect]>> {
        let memo=self.memo.lock().unwrap();
        let roots:IdMap<Request,[u32;2]>=cells.iter().map(|(coordinate,region)|(Request::new(node,(*region).into(),level,input_level,false,false),*coordinate))
            .filter(|(request,_)|memo.entries.contains_key(request)).collect();
        if roots.is_empty() {return IdMap::default();}
        let mut reads:IdMap<[u32;2],Vec<PixelRect>>=roots.values().map(|cell|(*cell,Vec::new())).collect();
        for (request,local) in memo.readers.get(&target).into_iter().flatten() {
            let mut seen=IdSet::default();let mut stack=vec![request];
            while let Some(request)=stack.pop() {
                if !seen.insert(request) {continue;}
                let Some(entry)=memo.entries.get(request) else {continue;};
                if let Some(cell)=roots.get(request) {reads.get_mut(cell).unwrap().push(*local);}
                stack.extend(&entry.dependents);
            }
        }
        reads.into_iter().map(|(cell,mut reads)|{reads.sort_unstable_by_key(|read|[read.min_x(),read.min_y(),read.max_x(),read.max_y()]);reads.dedup();(cell,reads.into())}).collect()
    }
    pub(super) fn stamp_view(&self,target:SourceTarget)->Option<raster::contents::StampView> {self.snapshot.stamp_versions.get(&target).cloned()}
    pub(super) fn composed(&self,target:SourceTarget,versions:raster::contents::Versions,stamp:Option<raster::contents::StampView>)->Self {self.advanced(target,versions,None,stamp)}
    pub(super) fn advanced(&self,target:SourceTarget,versions:raster::contents::Versions,preview:Option<Arc<PreviewDeclaration>>,stamp:Option<raster::contents::StampView>)->Self {
        let mut snapshot=(*self.snapshot).clone();
        if let Some(adopted)=snapshot.adopted_scene.take() {snapshot.scene=adopted;snapshot.pending_adoption=None;}
        match stamp {
            Some(view) => { snapshot.stamp_versions.insert(target,view); }
            None => { snapshot.stamp_versions.remove(&target); }
        }
        snapshot.rasters.insert(target,versions);
        snapshot.previews.clear();
        if let Some(preview)=preview {snapshot.previews.insert(preview.target(),preview);}
        Self {declarations:self.declarations,..Self::from_snapshot(Arc::new(snapshot))}
    }
    fn versions(&self,target:SourceTarget)->Option<&raster::contents::Versions> {self.snapshot.rasters.get(&target)}
    pub(super) fn target_versions(&self,target:SourceTarget)->Option<raster::contents::Versions> {self.versions(target).cloned()}
    pub(crate) fn tile_version(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->Option<ContentVersion> {self.versions(target).map(|versions|versions.tile(plane,coordinate))}
    pub fn capture_for(&self,target:SourceTarget)->Option<&Capture> {self.snapshot.captures.get(&target)}
    pub fn preview_for(&self,target:SourceTarget)->Option<&PreviewDeclaration> {self.snapshot.previews.get(&target).map(Arc::as_ref)}
    pub(super) fn expected(&self,node:&graph::Node,region:DocRect,level:i32,input_level:u32)->Result<ContentVersion,GpuRasterError> {self.evaluate(Request::new(node,region,level,input_level,false,false),None)}
    fn expected_source(&self,node:&graph::Node,region:DocRect,level:i32,input_level:u32)->Result<ContentVersion,GpuRasterError> {self.evaluate(Request::new(node,region,level,input_level,false,true),None)}
    pub(super) fn source_level(&self,id:SourceTarget,frame:SourceFrame,extent:[u32;2],region:DocRect,input_level:i32,moving:bool)->u32 {
        self.snapshot.source_level(id,frame,extent,Some(region),input_level,moving)
    }
    pub(super) fn expected_key(&self,key:&pages::Key,region:PixelRect,input_level:u32)->Result<ContentVersion,GpuRasterError> {
        #[cfg(test)]
        crate::test_support::PassCounts {expected_keys:1,..Default::default()}.record();
        let version=if key.source.is_some() {self.expected_source(&key.expression,region.into(),key.level,input_level)?}
            else {self.expected(&key.expression,region.into(),key.level,input_level)?};
        let mut context=Recipe::new();context.add(&(key.color,key.format));context.tag(&key.blend_space);
        Ok(ContentVersion::derive(context.0,&[version]))
    }
    pub(super) fn scene(&self)->SceneView<'_> {self.snapshot.effective_scene().view()}
    pub(super) fn authored_revision(&self,node:&graph::Node)->Result<ContentStamp,GpuRasterError> {Ok(self.authored_version(node)?.authored())}
    fn evaluate(&self,request:Request,parent:Option<&Request>)->Result<ContentVersion,GpuRasterError> {
        if let Some(version)=self.memo.lock().unwrap().get(&request,parent) {return Ok(version);}
        let mut pending=vec![(request,parent.cloned())];
        let mut version=None;
        while let Some((request,parent))=pending.last() {
            if let Some(found)=self.memo.lock().unwrap().get(request,parent.as_ref()) {version=Some(found);pending.pop();continue;}
            match self.compute(request) {
                Ok((computed,read))=>{
                    let (request,parent)=pending.pop().unwrap();
                    self.memo.lock().unwrap().insert(request,computed.clone(),parent.as_ref(),read);
                    version=Some(computed);
                }
                Err(Missing::Needs(children))=>{let parent=request.clone();pending.extend(children.into_iter().rev().map(|child|(child,Some(parent.clone()))));}
                Err(Missing::Failed(error))=>return Err(error),
            }
        }
        Ok(version.unwrap())
    }
    fn source_versions(&self,id:SourceTarget)->Result<&raster::contents::Versions,GpuRasterError> {
        self.snapshot.effective_versions(id).ok_or(if self.snapshot.effective_scene().view().source_owner(id).is_some() {GpuRasterError::NotReady}else {GpuRasterError::StaleExpression})
    }
    fn source_version(&self,id:SourceTarget,frame:SourceFrame,extent:[u32;2],request:&Request,pigment_only:bool)->Result<(ContentVersion,PixelRect),GpuRasterError> {
        let (region,input_level,global)=(request.region(),request.input_level,request.global);
        let s=&self.snapshot;let scene=s.effective_scene().view();let mut inputs=Vec::new();let mut name=Recipe::new();name.add(&(id,frame,extent));
        if let SourceTarget::Coverage(coverage)=id && let Some((use_,source))=scene.source_owner(id).and_then(|owner|scene.mask(owner)).filter(|(use_,_)|use_.source==coverage) {
            name.add(&(use_.inverted,source.default_coverage.to_bits()));
        }
        let moving=!pigment_only && s.moving==scene.source_owner(id);
        let level=s.source_level(id,frame,extent,(!global).then_some(region),input_level as i32,moving);name.add(&level);
        let watercolor=s.watercolor.get(&id).copied().filter(|_|!pigment_only);name.watercolor(watercolor);
        let local=if global {PixelRect::full(extent)}else {source_local(frame,extent,region,level,moving,watercolor)};
        if let Some(capture)=s.captures.get(&id) {inputs.push(capture.content(region,global,pigment_only)?);}
        else {
            if local.is_empty() {return Ok((ContentVersion::derive(name.0,&[]),local));}
            let versions=self.source_versions(id)?;let plane=source_plane(id);
            inputs.push(if global {versions.root(plane)}else {versions.region(plane,local)});
            if let Some(view)=s.stamp_versions.get(&id) && view.roots().tip_id!=0 {
                let touches=if global {
                    view.roots().tip.root()!=raster::contents::empty_tree().root()
                } else {
                    !raster::contents::tree_region_empty(&view.roots().tip,local)
                };
                if touches {name.add(&(view.roots().tip_id,view.roots().tip_level));}
            }
            if watercolor.is_some() {inputs.push(if global {versions.root(RasterPlane::WatercolorWetness)}else {versions.region(RasterPlane::WatercolorWetness,local)});}
        }
        if let Some(preview)=s.previews.get(&id) && preview.affects(local) {
            inputs.push(preview.region_version(source_plane(id),local,PreviewStage::Final)?);
        }
        Ok((ContentVersion::derive(name.0,&inputs),local))
    }
    #[expect(clippy::too_many_arguments, reason = "Emptiness shares the source's target, placement, declared region and read areas")]
    pub(super) fn source_region_empty(
        &self, r: &WgpuRasterizer, packet: FramePacket<'_>, contact: Option<SourceTarget>,
        id: SourceTarget, frame: SourceFrame, extent: [u32; 2], declared: DocRect, input_level: i32, areas: &[DocRect],
    ) -> bool {
        let s = &self.snapshot;
        let scene = s.effective_scene().view();
        let Some(owner) = matches!(id, SourceTarget::Paint(_)).then(|| scene.source_owner(id)).flatten() else { return false; };
        let Some(paint) = scene.paint_source(owner) else { return false; };
        let moving = |layer: Option<OccurrenceHandle>| layer.is_some_and(|layer| std::iter::successors(Some(owner), |h| scene.parent(*h)).any(|h| h == layer));
        if contact == Some(id) || !frame.aligned() || paint.base.is_some() || !paint.operations.is_empty()
            || s.captures.contains_key(&id) || moving(s.moving) || moving(r.moving_layer)
            || packet.dab_batches.iter().any(|batch| batch.target == id)
            || r.transforms.as_ref().is_some_and(|t| t.display_source(id))
            || r.transform_preview.as_ref().is_some_and(|p| p.targets.iter().any(|e| e.target == id))
            || r.fill_preview.as_ref().is_some_and(|fill| fill.target == id)
            || (r.has_preview_layer(id) && !s.previews.contains_key(&id)) { return false; }
        let Some(versions) = s.effective_versions(id) else { return false; };
        let level = s.source_level(id, frame, extent, Some(declared), input_level, false);
        let (watercolor, preview) = (s.watercolor.get(&id).copied(), s.previews.get(&id));
        let tip = s.stamp_versions.get(&id).filter(|view| view.roots().tip_id != 0);
        areas.iter().all(|&area| {
            let local = source_local(frame, extent, area, level, false, watercolor);
            local.is_empty() || (!preview.is_some_and(|preview| preview.affects(local))
                && !tip.is_some_and(|view| !raster::contents::tree_region_empty(&view.roots().tip, local))
                && versions.region_empty(RasterPlane::Color, local)
                && (watercolor.is_none() || versions.region_empty(RasterPlane::WatercolorWetness, local)))
        })
    }
    fn selected_placement(&self,node:&graph::Expression,reach:Option<(DocRect,u32)>)->Result<Option<ContentStamp>,GpuRasterError> {
        let scene=self.snapshot.effective_scene().view();let mut name=Recipe::new();
        match node {
            graph::Expression::Source {id,..}=>name.add(&(scene.target_offset(*id),scene.target_extent(*id))),
            graph::Expression::Objects {content,..}=> {
                let owner=content.owner();let handle=scene.object_handle(owner).ok_or(GpuRasterError::StaleExpression)?;
                let key=super::super::objects::ObjectKey::new(scene,owner,handle);
                if let Some((region,level))=reach {
                    let bounds=super::super::objects::object_bounds(scene,&key);
                    if super::super::object_spatial::sampled_bounds(bounds,key.nearest,level).intersect(region).is_empty() {return Ok(None);}
                }
                name.add(&(key.handle,key.affine,key.nearest));
            },
            graph::Expression::Vector {owner,..}|graph::Expression::VectorPreview {owner}|graph::Expression::VectorMotion {owner}=>
                name.add(&scene.occurrence_offset64(*owner).map(f64::to_bits)),
            _=>return Ok(None),
        }
        Ok(Some(name.0))
    }
    fn compute(&self,request:&Request)->Result<(ContentVersion,Option<(SourceTarget,PixelRect)>),Missing> {
        use graph::Expression as E;
        let Request {node:Expression(node),level,input_level,global,source_chunk,..}=request;let (level,input_level,global,source_chunk)=(*level,*input_level,*global,*source_chunk);
        let region=request.region();let mut read=None;
        let missing=std::cell::RefCell::new(Vec::new());
        let child=|node:&graph::Node,region:DocRect,global:bool| {
            let child=Request::new(node,region,level,input_level,global,false);
            self.memo.lock().unwrap().get(&child,Some(request)).unwrap_or_else(||{missing.borrow_mut().push(child);ContentVersion::derive(0,&[])})
        };
        let s=&self.snapshot;let scene=s.effective_scene().view();let mut inputs=Vec::new();let mut name=Recipe::new();name.add(&(s.context,level,input_level,global));
        if !source_chunk {name.add(&self.selected_placement(node,(!global).then_some((region,input_level)))?);}
        match node.as_ref() {
            E::Color(color)=>name.add(&(0,color)),
            E::Source {id,frame,extent,outside,pigment_only,tone}=>{name.add(&(1,outside,pigment_only,tone));let frame=if source_chunk {SourceFrame {phase:frame.phase,shift:[0;2]}}else {*frame};let (version,local)=self.source_version(*id,frame,*extent,request,*pigment_only)?;inputs.push(version);read=Some((*id,local));},
            E::Objects {content,preview}=>{
                let owner=content.owner();name.add(&(2,owner,preview,scene.visible(owner)));
                let keys=if global {content.keys().to_vec()}else {content.query_at(region,input_level)};
                for key in keys {name.add(&(key.handle,key.affine,key.nearest));inputs.push(scene.object(key.handle).ok_or(GpuRasterError::StaleExpression)?.image.content_version());}
            },
            E::Vector {owner,offset,items}=>{
                #[cfg(test)] crate::test_support::PassCounts {vector_names:1,..Default::default()}.record();
                use crate::scene::vectors::VectorItems;
                use layer_core::authored::vector::{Position,overlaps};
                let reach=vector_reach(region,*offset,level,global);
                let object=scene.vector_layer(*owner).ok_or(GpuRasterError::StaleExpression)?;
                let transform=object.transform();
                let mapped=|bounds:[f64;4]| transform.map_bounds(bounds);
                name.add(&(3,owner,offset,transform.0.map(f64::to_bits),scene.visible(*owner)));
                if object.has_tree_or_text() {
                    let plan = object.draw_plan();
                    let mut units = Vec::new();
                    let mut walk: Vec<layer_core::authored::vector::ItemId> = plan.roots.iter().rev().copied().collect();
                    while let Some(id) = walk.pop() {
                        let Some(entry) = plan.item(id) else { continue };
                        if entry.hidden || entry.op_range.is_empty() { continue; }
                        if let Some(layer_core::authored::vector::Record::Group(g)) = object.record(entry.position)
                            && g.clip.is_none() && g.opacity == 1.0 && g.steps.is_none()
                        {
                            let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
                            for &kid in kids.iter().rev() { walk.push(kid); }
                            continue;
                        }
                        if entry.bounds.is_some_and(|bounds| overlaps(mapped(bounds), reach)) {
                            units.push((u64::MAX - u64::from(entry.op_range.start), entry));
                        }
                    }
                    units.sort_unstable_by_key(|(order, _)| *order);
                    for (_, entry) in &units {
                        inputs.push(plan_unit_version(object, &plan, entry));
                    }
                    if !matches!(items, VectorItems::All) {
                        let excluded_units = items.moving().map(|m| crate::scene::vectors::plan_motion(object, &m.0).units);
                        let top = items.top_position(object);
                        let excluded: Vec<_> = units
                            .iter()
                            .filter(|(_, entry)| !items.draws_with(excluded_units.as_ref(), entry.id, entry.position, top))
                            .map(|(_, entry)| entry.id)
                            .collect();
                        if !excluded.is_empty() {
                            if let Some(tag) = items.tag() {
                                name.add(&tag);
                            }
                            inputs.push(ContentVersion::derive(recipe(&excluded), &[]));
                        }
                    }
                } else {
                    let chunks:Vec<_>=object.chunks().iter().enumerate()
                        .filter(|(_,chunk)|chunk.summary().bounds.is_some_and(|bounds|overlaps(mapped(bounds),reach))).collect();
                    inputs.extend(chunks.iter().map(|(_,chunk)|chunk.content_version()));
                    if !matches!(items,VectorItems::All) {
                        let top=items.top_position(object);
                        let excluded:Vec<_>=chunks.iter().flat_map(|&(c,chunk)|chunk.records().iter().enumerate().filter_map(move|(i,r)| {
                            let path=r.path()?;
                            let pos=Position {chunk:c as u32,index:i as u32};
                            (!path.hidden && !items.draws(path.id,pos,top) && overlaps(mapped(path.bounds()),reach)).then_some(path.id)
                        })).collect();
                        if !excluded.is_empty() {
                            if let Some(tag)=items.tag() {name.add(&tag);}
                            inputs.push(ContentVersion::derive(recipe(&excluded),&[]));
                        }
                    }
                }
            },
            E::VectorPreview {owner}=>{name.add(&(4,owner,scene.visible(*owner)));inputs.push(s.vector_preview.as_ref().filter(|(preview,_)|preview.owner==*owner).map_or_else(||ContentVersion::derive(0,&[]),|(_,version)|version.clone()));},
            E::VectorMotion {owner}=>{name.add(&(5,owner,scene.visible(*owner)));if let Some((_,version))=s.vector_motion.as_ref().filter(|(motion,_)|motion.owner==*owner) {inputs.push(version.clone());inputs.push(scene.vector_layer(*owner).ok_or(GpuRasterError::StaleExpression)?.content_version());}},
            E::Opacity {input,opacity}=>{name.add(&(6,opacity));inputs.push(child(input,region,global));},
            E::Combine {blend:0,flags:0,..}=>{
                let mut operands=Vec::new();over_operands(node,&mut operands);
                if let [operand]=operands[..] {let version=child(operand,region,global);return Missing::check(missing).map(|()|(version,None));}
                name.add(&(7,0u32,0u32));for operand in operands {inputs.push(child(operand,region,global));}
            },
            E::Combine {front,back,blend,flags}=>{name.add(&(7,blend,flags));inputs.push(child(front,region,global));inputs.push(child(back,region,global));},
            E::Effect {input,chain,masks,..}=>{
                name.add(&8);let mut footprint=region;let mut entire=global;
                for (handle,_) in chain {
                    let effect=scene.effect(*handle).ok_or(GpuRasterError::StaleExpression)?;let definition=s.effects.get(handle).ok_or(GpuRasterError::Invariant("effect signature definition is missing"))?;name.add(&(handle,scene.visible(*handle)));inputs.push(definition.version.clone());entire|=definition.global;
                    if !entire {footprint=crate::effects::read_region(effect,footprint,input_level).unwrap_or_else(||input.support(scene,scene.composition().size,input_level));}
                }
                inputs.push(child(input,footprint,entire));
                for mask in masks {inputs.push(match mask {Some(mask)=>child(mask,region,global),None=>ContentVersion::derive(0,&[])});}
            },
        }
        Missing::check(missing)?;
        Ok((ContentVersion::derive(name.0,&inputs),read))
    }
    fn authored_version(&self,node:&graph::Node)->Result<ContentVersion,GpuRasterError> {self.authored_entry(node).map(|entry|entry.version)}
    fn authored_entry(&self,node:&graph::Node)->Result<Authored,GpuRasterError> {
        let mut pending=vec![(node.clone(),false)];
        while let Some((node,ready))=pending.pop() {
            if self.authored.lock().unwrap().contains_key(&Expression(node.clone())) {continue;}
            if ready {self.authored_from_inputs(&node)?;continue;}
            let mut inputs=Vec::new();
            if matches!(node.as_ref(),graph::Expression::Combine {blend:0,flags:0,..}) {over_operands(&node,&mut inputs);} else {inputs.extend(node.children());}
            let inputs:Vec<_>=inputs.into_iter().cloned().map(|input|(input,false)).collect();
            pending.push((node,true));
            pending.extend(inputs);
        }
        self.authored_from_inputs(node)
    }
    fn authored_from_inputs(&self,node:&graph::Node)->Result<Authored,GpuRasterError> {
        let key=Expression(node.clone());if let Some(entry)=self.authored.lock().unwrap().get(&key) {return Ok(entry.clone());}
        let input=|node:&graph::Node|self.authored.lock().unwrap().get(&Expression(node.clone())).cloned().ok_or(GpuRasterError::Invariant("authored input is missing"));
        use graph::Expression as E;let s=&self.snapshot;let scene=s.effective_scene().view();let mut name=Recipe::new();name.add(&s.context);name.add(&self.selected_placement(node,None)?);let mut inputs=Vec::new();
        let mut reads:Arc<[SourceTarget]>=Arc::from([]);
        let mut child=|node:&graph::Node,inputs:&mut Vec<ContentVersion>|->Result<(),GpuRasterError> {let child=input(node)?;read_together(&mut reads,&child.reads);inputs.push(child.version);Ok(())};
        match node.as_ref() {
            E::Color(color)=>name.add(&(0,color)),
            E::Source {id,outside,pigment_only,tone,..}=>{
                reads=Arc::from([*id]);
                let watercolor=s.watercolor.get(id).copied().filter(|_|!*pigment_only);
                name.add(&(1,id,outside,pigment_only,tone));name.watercolor(watercolor);
                if let Some(capture)=s.captures.get(id) {inputs.push(capture.authored_content(*pigment_only));}else {
                    let versions=self.source_versions(*id)?;inputs.push(versions.root(source_plane(*id)));
                    if watercolor.is_some() {inputs.push(versions.root(RasterPlane::WatercolorWetness));}
                }
                if let Some(preview)=s.previews.get(id) {inputs.push(preview.authored_version()?);}
            },
            E::Objects {content,..}=>{
                let owner=content.owner();name.add(&(2,owner,scene.visible(owner)));
                for key in content.keys().iter() {let object=scene.object(key.handle).ok_or(GpuRasterError::StaleExpression)?;name.add(&key.handle);inputs.push(object.image.content_version());}
            },
            E::Vector {owner,..}|E::VectorPreview {owner}|E::VectorMotion {owner}=>{
                name.add(&(3,owner,scene.visible(*owner)));inputs.push(scene.vector_layer(*owner).ok_or(GpuRasterError::StaleExpression)?.content_version());
            },
            E::Opacity {input,opacity}=>{name.add(&(6,opacity));child(input,&mut inputs)?;},
            E::Combine {blend:0,flags:0,..}=>{
                let mut operands=Vec::new();over_operands(node,&mut operands);
                let below:Vec<_>=operands.iter().filter_map(|operand|match operand.as_ref() {
                    E::Vector {owner,items:crate::scene::vectors::VectorItems::Below(_),..}=>Some(*owner),_=>None,
                }).collect();
                if !below.is_empty() {
                    operands.retain(|operand|!matches!(operand.as_ref(),E::Vector {owner,items:crate::scene::vectors::VectorItems::Above(_),..} if below.contains(owner)));
                }
                if let [operand]=operands[..] {let entry=input(operand)?;self.authored.lock().unwrap().insert(key,entry.clone());return Ok(entry);}
                name.add(&(7,0u32,0u32));for operand in operands {child(operand,&mut inputs)?;}
            },
            E::Combine {front,back,blend,flags}=>{name.add(&(7,blend,flags));child(front,&mut inputs)?;child(back,&mut inputs)?;},
            E::Effect {input,chain,masks,..}=>{
                name.add(&8);child(input,&mut inputs)?;
                for (handle,_) in chain {name.add(&(handle,scene.visible(*handle)));let definition=s.effects.get(handle).ok_or(if scene.effect(*handle).is_some() {GpuRasterError::Invariant("effect signature definition is missing")}else {GpuRasterError::StaleExpression})?;inputs.push(definition.version.clone());}
                for mask in masks {match mask {Some(mask)=>child(mask,&mut inputs)?,None=>inputs.push(ContentVersion::derive(0,&[]))}}
            },
        }
        let entry=Authored {version:ContentVersion::derive(name.0,&inputs),reads};self.authored.lock().unwrap().insert(key,entry.clone());Ok(entry)
    }
}

fn vector_reach(region:DocRect,offset:[u64;2],level:i32,global:bool)->[f64;4] {
    if global {return [f64::NEG_INFINITY,f64::NEG_INFINITY,f64::INFINITY,f64::INFINITY];}
    let [x,y]=offset.map(f64::from_bits);let pad=f64::from(display_mips::doc_per_texel(level)).max(1.);
    [region.min[0] as f64-x-pad,region.min[1] as f64-y-pad,region.max[0] as f64-x+pad,region.max[1] as f64-y+pad]
}
fn over_operands<'a>(node:&'a graph::Node,operands:&mut Vec<&'a graph::Node>) {
    let mut pending=vec![node];
    while let Some(node)=pending.pop() {
        match node.as_ref() {
            graph::Expression::Combine {front,back,blend:0,flags:0}=>pending.extend([back,front]),
            _ if graph::Expression::is_clear(node)=>{},
            _=>operands.push(node),
        }
    }
}
enum Missing {Needs(Vec<Request>),Failed(GpuRasterError)}
impl Missing {
    fn check(missing:std::cell::RefCell<Vec<Request>>)->Result<(),Self> {
        let missing=missing.into_inner();
        if missing.is_empty() {Ok(())} else {Err(Self::Needs(missing))}
    }
}
impl From<GpuRasterError> for Missing {fn from(error:GpuRasterError)->Self {Self::Failed(error)}}
fn source_plane(target:SourceTarget)->RasterPlane {if matches!(target,SourceTarget::Paint(_)) {RasterPlane::Color}else {RasterPlane::Mask}}
fn source_local(frame:SourceFrame,extent:[u32;2],region:DocRect,level:u32,moving:bool,watercolor:Option<WatercolorLayerStyle>)->PixelRect {
    let halo=if frame.aligned() && !moving {0}else {1<<level};
    source_footprint(region,frame,extent,level,halo+watercolor.map_or(0,|style|style.radius()))
}
fn source_footprint(region:DocRect,frame:SourceFrame,extent:[u32;2],level:u32,halo:u32)->PixelRect {
    let phased=frame.local(region,extent).expand(halo,frame.extent(extent));
    DocRect::from(phased).aligned(1<<level).translated(frame.phase.map(|value|-(value as i64))).in_frame(extent)
}

fn hash_paint(name: &mut Recipe, paint: &layer_core::authored::vector::Paint) {
    use layer_core::authored::{text::GradientKind, vector::Paint};
    name.tag(paint);
    match paint {
        Paint::Color { color, .. } => name.color(*color),
        Paint::Gradient { gradient, .. } => {
            name.tag(&gradient.kind);
            match gradient.kind {
                GradientKind::Linear { start, end } => {
                    name.add(&[start[0].to_bits(), start[1].to_bits(), end[0].to_bits(), end[1].to_bits()]);
                }
                GradientKind::Radial { center0, radius0, center1, radius1 } => {
                    name.add(&[
                        center0[0].to_bits(), center0[1].to_bits(), radius0.to_bits(),
                        center1[0].to_bits(), center1[1].to_bits(), radius1.to_bits(),
                    ]);
                }
            }
            name.add(&(gradient.box_mode, gradient.spread, gradient.mix, gradient.transform.0.map(f64::to_bits), gradient.stops.len()));
            for (offset, color) in gradient.stops.iter() {
                name.add(&offset.to_bits());
                name.color(*color);
            }
        }
        Paint::Opaque(_) => {}
    }
}

fn hash_paint_entry(name: &mut Recipe, entry: &layer_core::authored::vector::PaintEntry) {
    use layer_core::authored::vector::PaintEntry;
    name.tag(entry);
    match entry {
        PaintEntry::Fill(fill) => hash_paint(name, &fill.paint),
        PaintEntry::Stroke(stroke) => {
            hash_paint(name, &stroke.paint);
            name.add(&(stroke.width.to_bits(), stroke.cap, stroke.join, stroke.miter_limit.to_bits(), stroke.profile.is_some()));
            if let Some(profile) = &stroke.profile {
                name.add(&profile.knots().len());
                for knot in profile.knots() {
                    name.add(&knot.segment());
                    name.floats(knot.bits());
                }
            }
            if let Some(ink) = &stroke.ink_profile {
                name.add(&(0x696e_6b70_u32, ink.stops().len()));
                for stop in ink.stops() {
                    name.add(&stop.segment);
                    name.floats([stop.t, stop.rgba[0], stop.rgba[1], stop.rgba[2], stop.rgba[3], stop.flow]);
                }
            }
        }
        PaintEntry::Opaque(_) => {}
    }
}

fn hash_step_op(name: &mut Recipe, op: &layer_core::authored::text::StepOp) {
    use layer_core::authored::text::StepOp;
    name.tag(op);
    match op {
        StepOp::Affine(m) => name.add(&m.0.map(f64::to_bits)),
        StepOp::Bend { style, vertical, bend, hd, vd, rect } => {
            name.add(&(style, vertical, bend.to_bits(), hd.to_bits(), vd.to_bits(), rect.map(f64::to_bits)));
        }
        StepOp::Perspective { rect, corners } => {
            name.add(&(rect.map(f64::to_bits), corners.map(|p| p.map(f64::to_bits))));
        }
        StepOp::Grid { rect, u, v, controls } => {
            name.add(&(rect.map(f64::to_bits), u.len(), v.len(), controls.len()));
            for x in u.iter() { name.add(&x.to_bits()); }
            for y in v.iter() { name.add(&y.to_bits()); }
            for c in controls.iter() { name.add(&c.map(f64::to_bits)); }
        }
    }
}

fn hash_step_list(name: &mut Recipe, steps: Option<&layer_core::authored::text::StepList>) {
    use layer_core::authored::text::StepEntry;
    name.add(&steps.is_some());
    let Some(list) = steps else { return; };
    name.add(&list.entries.len());
    for entry in list.entries.iter() {
        name.tag(entry);
        match entry {
            StepEntry::Paint(p) => hash_paint_entry(name, p),
            StepEntry::Contents { .. } => {}
            StepEntry::Map { op, .. } => hash_step_op(name, op),
        }
    }
}

fn hash_suffix(name: &mut Recipe, plan: &layer_core::authored::vector::DrawPlan, mut suffix: Option<layer_core::authored::vector::SuffixId>) {
    use layer_core::authored::vector::PlanStep;
    while let Some(id) = suffix {
        let node = &plan.suffixes[id.0 as usize];
        name.tag(&node.step);
        match &node.step {
            PlanStep::Affine(m) => name.add(&m.0.map(f64::to_bits)),
            PlanStep::Map(op) => hash_step_op(name, op),
        }
        suffix = node.next;
    }
}

fn plan_unit_version(
    object: &layer_core::authored::vector::VectorObject,
    plan: &layer_core::authored::vector::DrawPlan,
    entry: &layer_core::authored::vector::ItemEntry,
) -> ContentVersion {
    use layer_core::authored::vector::{PlanOp, Record, Slot};
    let mut name = Recipe::new();
    let mut inputs = Vec::new();
    name.add(&(entry.id, entry.hidden));
    let first_suffix = plan.ops[entry.op_range.start as usize..entry.op_range.end as usize]
        .iter()
        .find_map(|op| match op {
            PlanOp::Paint { suffix, .. } | PlanOp::Image { suffix, .. } => Some(*suffix),
            _ => None,
        })
        .flatten();
    hash_suffix(&mut name, plan, first_suffix);
    match object.record(entry.position) {
        Some(Record::Path(path)) => {
            name.add(&0u8);
            inputs.push(path_version(path));
        }
        Some(Record::Text(text)) => {
            name.add(&(1u8, text.placement.0.map(f64::to_bits)));
            hash_step_list(&mut name, text.steps.as_deref());
            if let Some(Slot::TextResult(res)) = object.slots().get(text.result_slot) {
                inputs.push(res.content_version());
            }
            for &slot in text.media.iter() {
                if let Some(Slot::Image(image)) = object.slots().get(slot) {
                    inputs.push(image.content_version());
                }
            }
        }
        Some(Record::Group(group)) => {
            name.add(&(2u8, group.placement.0.map(f64::to_bits), group.opacity.to_bits(), group.clip.is_some()));
            if let Some(clip) = &group.clip {
                name.add(&clip.1);
                inputs.push(clip.0.content_version());
            }
            hash_step_list(&mut name, group.steps.as_deref());
            let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
            name.add(&kids.len());
            for &kid in kids {
                if let Some(child) = plan.item(kid) {
                    inputs.push(plan_unit_version(object, plan, child));
                }
            }
        }
        _ => {}
    }
    ContentVersion::derive(name.0, &inputs)
}

fn path_version(path:&layer_core::authored::vector::PathItem)->ContentVersion {
    let mut name=Recipe::new();
    let mut inputs=vec![path.geometry.content_version()];
    name.add(&(path.fill_rule,path.hidden,path.style.entries.len(),path.clip.is_some()));
    if let Some(clip)=&path.clip {
        name.add(&clip.1);
        inputs.push(clip.0.content_version());
    }
    for entry in path.style.entries.iter() {
        hash_paint_entry(&mut name,entry);
    }
    ContentVersion::derive(name.0,&inputs)
}
fn cut_version(preview:&layer_render::TransformTarget,moving:bool)->ContentVersion {
    let transform=preview.drawn(moving);let mut name=Recipe::new();let mut inputs=Vec::new();
    name.add(&(preview.target,transform.keep_source,transform.source_from_owner.map(|map|map.0.map(f32::to_bits))));
    if let Some(base)=&transform.source_base {let mut base_name=Recipe::new();base_name.add(&base.offset);base_name.tag(&base.policy);inputs.push(ContentVersion::derive(base_name.0,&[base.image.content_version()]));}
    if let Some(selection)=&preview.selection {inputs.push(selection.content_version());}
    ContentVersion::derive(name.0,&inputs)
}
fn transform_version(preview:&layer_render::TransformTarget,moving:bool)->ContentVersion {
    let transform=preview.drawn(moving);let mut name=Recipe::new();
    name.floats(transform.placement.outer.0);name.tag(&transform.placement.interpolation);name.add(&transform.placement.mesh.is_some());
    if let Some(mesh)=&transform.placement.mesh {
        name.floats(mesh.frame.0);for breaks in &mesh.breakpoints {name.add(&breaks.len());name.floats(breaks.iter().copied());}
        name.add(&mesh.net.len());for point in mesh.net.iter() {name.floats([point.x,point.y]);}
    }
    ContentVersion::derive(name.0,&[cut_version(preview,moving)])
}
fn preview_version(packet:FramePacket<'_>,batch:&DabBatch,captured:Option<&ContentVersion>)->Result<Option<ContentVersion>,GpuRasterError> {
    #[cfg(test)] crate::test_support::PassCounts {preview_definitions:1,..Default::default()}.record();
    let mut inputs=Vec::new();let style=&batch.style;
    if style.execution.retouches() {let Some(captured)=captured else {return Ok(None);};inputs.push(captured.clone());}
    if let Some(context)=&style.liquify {
        for source in [&context.current,&context.original] {
            inputs.push(match paint_definition(source) {Ok(version)=>version,Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>{let Some(captured)=captured else {return Ok(None);};captured.clone()},Err(error)=>return Err(error)});
        }
        if let Some(field)=&context.field {inputs.push(field.content_version());}
        inputs.push(ContentVersion::derive(recipe(&context.amount.map(f32::to_bits)),&[]));
    }
    if let Some(selection)=&style.selection {inputs.push(selection.content_version());}
    if let Some(paper)=&style.paper {inputs.push(ContentVersion::derive(recipe(&(paper.surface.mapping.0.map(f64::to_bits),paper.target_offset)),&[texture_version(&paper.surface.texture)?]));}
    let dabs=packet.dabs.get(batch.first_dab as usize..(batch.first_dab+batch.dab_count) as usize).ok_or(GpuRasterError::InvalidDabRange)?;
    let mut name=Recipe::new();name.add(&(batch.preview_end,batch.stroke_id,batch.target,batch.stroke_start,batch.stroke_end));name.style(style);name.add(&dabs.len());
    for dab in dabs {
        name.floats([dab.center.x,dab.center.y]);name.floats(dab.radii);name.floats(dab.rotation);name.floats(dab.motion);name.floats(dab.color_rgba_linear);
        name.floats([dab.flow,dab.hardness]);name.floats(dab.texture_sign);name.floats(dab.material);name.floats(dab.previous);name.floats(dab.contact);name.floats(dab.previous_contact);
    }
    Ok(Some(ContentVersion::derive(name.0,&inputs)))
}
fn paint_definition(source:&layer_core::authored::PaintSource)->Result<ContentVersion,GpuRasterError> {
    let data=source.raster.try_data().ok_or(GpuRasterError::NotReady)?.map_err(GpuRasterError::Effect)?;
    let mut inputs=[RasterPlane::Color,RasterPlane::Mask,RasterPlane::WatercolorWetness].map(|plane|data.tiles.content(plane).root_version()).to_vec();let mut name=Recipe::new();name.add(&source.domain);
    if let Some(style)=data.watercolor {name.floats([style.wet_edge,style.burnt_edge,style.edge_width]);}
    if let Some(base)=&source.base {let mut base_name=Recipe::new();base_name.add(&base.offset);base_name.tag(&base.policy);inputs.push(ContentVersion::derive(base_name.0,&[base.image.content_version()]));}
    Ok(ContentVersion::derive(name.0,&inputs))
}
fn texture_version(texture:&layer_core::TextureSource)->Result<ContentVersion,GpuRasterError> {
    match texture {layer_core::TextureSource::Image(image)=>Ok(image.content_version()),layer_core::TextureSource::Program(instance)=>effect_version(layer_core::EffectView::new(&instance.program,&instance.values))}
}
fn value_version(value:&layer_core::EffectValue)->Result<ContentVersion,GpuRasterError> {
    use layer_core::EffectValue as V;let mut name=Recipe::new();name.tag(value);let mut inputs=Vec::new();
    match value {
        V::Number(value)=>name.floats([*value]),V::Toggle(value)=>name.add(value),V::Choice(value)=>name.add(value),V::Color(color)=>name.color(*color),
        V::Curve(points)=>{name.add(&points.len());for point in points {name.floats(*point);}},
        V::Gradient(gradient)=>{name.tag(&gradient.interpolation);name.add(&gradient.stops.len());for stop in &gradient.stops {name.floats([stop.position]);name.color(stop.color);}},
        V::Lut3d(lut)=>{name.add(&lut.is_some());if let Some(lut)=lut {name.add(&(lut.digest(),lut.size()));for domain in lut.domain() {name.floats(domain);}}},
        V::Texture(texture)=>{name.add(&texture.is_some());if let Some(texture)=texture {inputs.push(texture_version(texture)?);}},
    }
    Ok(ContentVersion::derive(name.0,&inputs))
}
fn sampling(name:&mut Recipe,value:&layer_core::EffectSampling) {
    use layer_core::EffectSampling as S;name.tag(value);
    match value {S::Neighborhood {radius}=>name.add(radius),S::Parameter {key,scale,padding}=>name.add(&(key,scale.to_bits(),padding)),S::Sum {parameters,padding}=>{name.add(&(parameters.len(),padding));for parameter in parameters.iter() {name.add(&(&parameter.key,parameter.scale.to_bits()));}},S::Document=>{}}
}
#[cfg(test)]
fn record_read() {crate::test_support::PassCounts {signature_reads:1,..Default::default()}.record();}
fn effect_version(effect:layer_core::EffectView<'_>)->Result<ContentVersion,GpuRasterError> {
    #[cfg(test)] record_read();
    let p=effect.program;let mut inputs=Vec::new();let mut name=Recipe::new();
    name.add(&(p.abi,&p.id,&p.constant_color,&p.entry,p.period.map(f32::to_bits),p.time));name.tag(&p.kind);name.tag(&p.alpha);name.tag(&p.space);name.tag(&p.resolution);
    name.add(&p.passes.len());for pass in p.passes.iter() {name.add(&pass.entry);sampling(&mut name,&pass.sampling);}
    name.add(&p.auxiliary.is_some());if let Some(auxiliary)=&p.auxiliary {name.tag(auxiliary);match auxiliary {layer_core::EffectAuxiliary::Lut3d {resource,color_space}=>name.add(&(resource,color_space)),layer_core::EffectAuxiliary::Analysis {analysis}=>name.add(analysis)}}
    if let Some(spatial)=effect.spatial {name.add(&(spatial.mapping.0.map(f64::to_bits),spatial.extent.map(f64::to_bits)));}
    for shader in p.wgsl.sources().map_err(|error|GpuRasterError::Effect(error.into()))? {inputs.push(shader.content_version());}
    name.add(&p.lookups.len());for lookup in p.lookups.iter() {
        name.add(&(&lookup.entry,&lookup.dependencies,lookup.values,lookup.workgroup_size,lookup.workgroups));
        for shader in lookup.wgsl.sources().map_err(|error|GpuRasterError::Effect(error.into()))? {inputs.push(shader.content_version());}
    }
    name.add(&p.parameters.len());for (index,parameter) in p.parameters.iter().enumerate() {
        name.add(&parameter.key);name.tag(&parameter.dimension);name.tag(&parameter.kind);
        if let layer_core::EffectParameterKind::Choice {options}=&parameter.kind {name.add(&options.len());for option in options.iter() {name.add(&option.value());}}
        inputs.push(value_version(effect.values.get(index).unwrap_or(&parameter.default))?);
    }
    Ok(ContentVersion::derive(name.0,&inputs))
}
struct Recipe(ContentStamp);
impl Recipe {
    fn new()->Self {Self(0x6c62272e07bb014262b821756295c58d)}
    fn add<T:Hash+?Sized>(&mut self,value:&T) {value.hash(self);}
    fn tag<T>(&mut self,value:&T) {self.add(&std::mem::discriminant(value));}
    fn floats(&mut self,values:impl IntoIterator<Item=f32>) {for value in values {self.add(&value.to_bits());}}
    fn color(&mut self,color:layer_core::color::RgbColor) {self.add(&(color.space,color.rgba.map(f32::to_bits),color.linear_rgb.map(|rgb|rgb.map(f32::to_bits))));}
    fn watercolor(&mut self,style:Option<WatercolorLayerStyle>) {self.add(&style.is_some());if let Some(style)=style {self.floats([style.wet_edge,style.burnt_edge,style.edge_width]);}}
    fn style(&mut self,style:&layer_render::DabStyle) {
        self.floats([style.diameter,style.opacity]);self.add(&style.alpha_locked);self.tag(&style.tip);for mask in style.tip.assets() {self.add(mask);}self.add(&style.tip.order());self.add(&style.watercolor_tip);
        self.tag(&style.mode);self.tag(&style.execution);self.tag(&style.blend_space);self.add(&style.grain.as_ref().map(|grain|grain.depth.to_bits()));
        let r=style.rendering;self.tag(&r.blend_mode);self.tag(&r.accumulation);self.floats([r.alpha_threshold,r.wet_edge,r.burnt_edge,r.edge_width]);self.add(&r.anti_aliasing);self.tag(&r.anti_aliasing_strength);
        let w=style.wet_mix;self.tag(&w.mix_space);self.floats([w.amount_of_paint,w.density,w.charge,w.charge_depletion,w.dilution,w.attack,w.pull,w.blur,w.wetness_jitter,w.average,w.over_paint]);self.add(&w.driven);self.add(&w.mix_as_one);
        self.add(&style.transport.is_some());if let Some(t)=&style.transport {self.floats([t.water_load,t.capacity,t.pull_scale]);}
        let d=style.deform;self.tag(&d.mode);self.floats([d.strength,d.pressure,d.momentum,d.distortion]);
        let b=style.blender;self.tag(&b.kind);self.floats([b.reach,b.rate,b.character,b.scale,b.cell_size,b.pressure_gain,b.engagement,b.recess,b.lift]);
        self.add(&style.contact.is_some());if let Some(c)=style.contact {
            self.floats([c.paper,c.pressure_gain,c.edge_roughness,c.edge_scale,c.edge_relative,c.fibers,c.fiber_strength,c.depletion,c.ridge,c.hair_drag]);self.add(&c.linear_edge);
            self.add(&c.dry.is_some());if let Some(d)=c.dry {for pose in d.poses {self.floats(pose.radii);self.floats(pose.relief);}self.floats([d.softness,d.loading,d.corner,d.relief_offset]);}
        }
        if style.copies()>1 {self.floats(crate::symmetry_words(style.symmetry.map(|symmetry|symmetry.guide)));}
        self.add(&style.retouch.is_some());if let Some(r)=&style.retouch {self.add(&(r.source,&r.references,r.flip));self.floats(r.offset);}
    }
}
impl Hasher for Recipe {
    fn finish(&self)->u64 {self.0 as u64^(self.0>>64) as u64}
    fn write(&mut self,bytes:&[u8]) {for byte in bytes {self.0=(self.0^u128::from(*byte)).wrapping_mul(0x0000000001000000000000000000013b);}}
}
fn recipe(value:&impl Hash)->ContentStamp {let mut recipe=Recipe::new();recipe.add(value);recipe.0}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct PreviewQuality { pub level:u32, pub contribution:bool, pub requires_base:bool, pub seeded:bool }
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum PreviewStage { Seed, BeforeBatch(usize), AfterBatch(usize), BeforeFill, Final }
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum PreviewPass { Color, Coverage, StrokeStart }
#[derive(Clone)]
pub(crate) struct PreviewVersion {
    declaration:Arc<PreviewDeclaration>,
    input:raster::contents::Intent,
    version:ContentVersion,
    plane:RasterPlane,
    coordinate:[u32;2],
    stage:PreviewStage,
    pass:PreviewPass,
    complete:bool,
}
impl PreviewVersion {
    pub fn input(&self)->&raster::contents::Intent {&self.input}
    pub fn version(&self)->&ContentVersion {&self.version}
    pub fn complete(&self)->bool {self.complete}
    pub fn written(mut self,complete:bool)->Self {
        if !complete {self.declaration.incomplete.store(true,Ordering::Relaxed);}
        self.complete=complete;self
    }
    pub fn same_declaration(&self,declaration:&Arc<PreviewDeclaration>)->bool {Arc::ptr_eq(&self.declaration.accepted,&declaration.accepted)}
}
#[derive(Clone)]
struct PreviewCommand {index:usize,batch:DabBatch,dabs:Vec<Dab>,outputs:std::collections::BTreeSet<[u32;2]>,definition:Option<ContentVersion>}
impl PreviewCommand {
    fn intersects(&self,region:PixelRect)->bool {self.outputs.iter().any(|coordinate|!page_rect(*coordinate).intersect(region).is_empty())}
    fn coordinates(&self,region:PixelRect)->impl Iterator<Item=[u32;2]>+'_ {self.outputs.iter().copied().filter(move |coordinate|!page_rect(*coordinate).intersect(region).is_empty())}
}
#[derive(Clone)]
pub(crate) struct PreviewSeed {pub plane:RasterPlane,pub coordinate:[u32;2],pub pass:PreviewPass,pub versions:Vec<ContentVersion>,pub committed:bool}
#[derive(Clone)]
struct PreviewFill {operation:layer_core::RasterOperation,definition:ContentVersion,coverage:Option<raster::contents::Versions>}
#[derive(Clone)]
pub(crate) struct PreviewDeclaration {
    source:SceneSnapshot,
    target:SourceTarget,
    versions:raster::contents::Versions,
    inputs:IdMap<SourceTarget,Input>,
    commands:Vec<PreviewCommand>,
    fill:Option<Vec<PreviewFill>>,
    quality:PreviewQuality,
    seed_inputs:IdMap<AcceptedKey,(ContentVersion,bool)>,
    selection:Option<raster::contents::Intent>,
    context:ContentStamp,
    accepted:Arc<Mutex<IdMap<AcceptedKey,CapturedInputs>>>,
    memo:Arc<Mutex<IdMap<PreviewRequest,ContentVersion>>>,
    stamps:Option<(Arc<PreviewStamps>,ContentStamp)>,
    incomplete:Arc<AtomicBool>,
}
#[derive(Default)]
pub(crate) struct PreviewStamps {accepted:Mutex<IdSet<[u32;2]>>}
#[derive(Clone,Copy,PartialEq,Eq,Hash)]
struct AcceptedKey {plane:usize,coordinate:[u32;2],stage:PreviewStage,pass:PreviewPass}
struct CapturedInputs {_proofs:Vec<resident::Input>,version:ContentVersion}
#[derive(Clone,Copy,PartialEq,Eq,Hash)]
struct PreviewRequest {plane:usize,bounds:[u32;4],stage:PreviewStage,pass:PreviewPass}
impl PreviewDeclaration {
    fn preview_targets(packet:FramePacket<'_>,fill:Option<&layer_render::FillPreview>)->Result<Vec<SourceTarget>,GpuRasterError> {
        let mut targets=Vec::new();
        for batch in packet.dab_batches.iter().filter(|batch|crate::preview_batch(batch) && !crate::uses_stamp_storage_batch(batch)) {
            if !targets.contains(&batch.target) {targets.push(batch.target);}
        }
        if let Some(fill)=fill && !targets.contains(&fill.target) {targets.push(fill.target);}
        if targets.len()>1 && (fill.is_some() || targets.iter().any(|target|target.is_coverage())) {
            return Err(GpuRasterError::MultiplePreviewLayers);
        }
        Ok(targets)
    }
    pub fn capture_all(r:&WgpuRasterizer,packet:FramePacket<'_>,quality:PreviewQuality,inputs:IdMap<SourceTarget,Input>,fill:Option<layer_render::FillPreview>)->Result<IdMap<SourceTarget,Self>,GpuRasterError> {
        let plans=brush_tiles::plan_packet(packet,|target|packet.scene.target_extent(target))?;
        let rectangular=r.preview_from_persistent(packet.dab_batches) && !WgpuRasterizer::sparse_preview(packet.dab_batches);
        let plans:Vec<_>=packet.dab_batches.iter().zip(plans).map(|(batch,tiles)|brush_tiles::destinations(&tiles,batch_pixel_rect(batch,packet.scene.target_extent(batch.target)),crate::preview_batch(batch) && rectangular,batch.first_dab).into_owned()).collect();
        Self::capture_with_plans_all(r,packet,quality,inputs,fill,&plans,None)
    }
    pub fn capture_with_plans_all(r:&WgpuRasterizer,packet:FramePacket<'_>,quality:PreviewQuality,inputs:IdMap<SourceTarget,Input>,fill:Option<layer_render::FillPreview>,plans:&[Vec<BrushTile>],stamps:Option<Arc<PreviewStamps>>)->Result<IdMap<SourceTarget,Self>,GpuRasterError> {
        let targets=Self::preview_targets(packet,fill.as_ref())?;
        if targets.is_empty() {return Ok(IdMap::default());}
        let mut versions=IdMap::default();
        for &target in &targets {versions.insert(target,r.raster_versions(packet.scene,target)?);}
        let mut declarations=Self::from_plans_all(packet,versions,inputs,quality,fill,plans,stamps)?;
        for (&target,declaration) in &mut declarations {
            for fill in declaration.fill.iter_mut().flatten() {
                fill.coverage=Some(r.coverage_versions(&fill.operation.coverage)?);
            }
            declaration.selection=Some(r.raster_intent(target,source_plane(target),[0;2])?);
        }
        Ok(declarations)
    }
    pub fn from_scene_all(packet:FramePacket<'_>,versions:IdMap<SourceTarget,raster::contents::Versions>,inputs:IdMap<SourceTarget,Input>,quality:PreviewQuality,
        fill:Option<layer_render::FillPreview>,stamps:Option<Arc<PreviewStamps>>)->Result<IdMap<SourceTarget,Self>,GpuRasterError> {
        let plans=brush_tiles::plan_packet(packet,|target|packet.scene.target_extent(target))?;
        let rectangular=quality.requires_base && !WgpuRasterizer::sparse_preview(packet.dab_batches);
        let plans:Vec<_>=packet.dab_batches.iter().zip(plans).map(|(batch,tiles)|brush_tiles::destinations(&tiles,batch_pixel_rect(batch,packet.scene.target_extent(batch.target)),crate::preview_batch(batch) && rectangular,batch.first_dab).into_owned()).collect();
        Self::from_plans_all(packet,versions,inputs,quality,fill,&plans,stamps)
    }
    #[cfg(test)]
    pub fn from_scene(packet:FramePacket<'_>,versions:IdMap<SourceTarget,raster::contents::Versions>,inputs:IdMap<SourceTarget,Input>,quality:PreviewQuality,
        fill:Option<layer_render::FillPreview>,stamps:Option<Arc<PreviewStamps>>)->Result<Option<Self>,GpuRasterError> {
        let mut all=Self::from_scene_all(packet,versions,inputs,quality,fill,stamps)?;
        if all.len()>1 {return Err(GpuRasterError::MultiplePreviewLayers);}
        Ok(all.drain().next().map(|(_,declaration)|declaration))
    }
    fn from_plans_all(packet:FramePacket<'_>,mut versions:IdMap<SourceTarget,raster::contents::Versions>,inputs:IdMap<SourceTarget,Input>,quality:PreviewQuality,
        fill:Option<layer_render::FillPreview>,plans:&[Vec<BrushTile>],stamps:Option<Arc<PreviewStamps>>)->Result<IdMap<SourceTarget,Self>,GpuRasterError> {
        let targets=Self::preview_targets(packet,fill.as_ref())?;
        if targets.is_empty() {return Ok(IdMap::default());}
        if plans.len()!=packet.dab_batches.len() {return Err(GpuRasterError::InvalidDabRange);}
        let single=targets.len()==1;
        let mut declarations=IdMap::default();
        for target in targets {
            let target_versions=match versions.remove(&target) {Some(versions)=>versions,None=>raster::contents::declared_versions(packet.scene,target)?};
            let target_fill=fill.as_ref().filter(|fill|fill.target==target).cloned();
            let target_stamps=stamps.as_ref().filter(|_|single).cloned();
            let stamped=target_stamps.is_some() && target_fill.is_none();
            let commands:Vec<PreviewCommand>=packet.dab_batches.iter().enumerate().filter(|(_,batch)|crate::preview_batch(batch) && !crate::uses_stamp_storage_batch(batch) && batch.target==target).map(|(index,batch)| {
                let end=batch.first_dab.checked_add(batch.dab_count).ok_or(GpuRasterError::InvalidDabRange)?;
                let dabs=packet.dabs.get(batch.first_dab as usize..end as usize).ok_or(GpuRasterError::InvalidDabRange)?;
                let outputs=if target.is_coverage() {page_coordinates(batch_pixel_rect(batch,packet.scene.target_extent(target))).collect()}else {plans[index].iter().map(|tile|tile.coordinate).collect()};
                if stamped {return Ok(PreviewCommand {index,batch:batch.clone(),dabs:Vec::new(),outputs,definition:None});}
                let mut definition=preview_version(packet,batch,inputs.get(&target).map(|input|&input.version))?;
                if let Some(captured)=inputs.get(&target) {definition=definition.map(|definition|ContentVersion::derive(0x696e707574,&[definition,captured.version.clone()]));}
                Ok(PreviewCommand {index,batch:batch.clone(),dabs:dabs.to_vec(),outputs,definition})
            }).collect::<Result<_,GpuRasterError>>()?;
            if target_fill.is_none() && commands.iter().all(|command|command.outputs.is_empty()) {
                continue;
            }
            let target_fill=target_fill.map(|fill|fill.operations.into_iter().map(|operation| {
                let definition=operation_version(&operation,inputs.get(&target))?;
                let coverage=match raster::contents::declared_coverage_versions(&operation.coverage.source) {Ok(versions)=>Some(versions),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>None,Err(error)=>return Err(error)};
                Ok(PreviewFill {operation,definition,coverage})
            }).collect::<Result<Vec<_>,GpuRasterError>>()).transpose()?;
            let mut target_inputs=IdMap::default();
            if let Some(input)=inputs.get(&target) {target_inputs.insert(target,input.clone());}
            let mut context=Recipe::new();context.add(&(packet.document_extent,packet.scene.composition().color));context.tag(&packet.blend_space);
            declarations.insert(target,Self {source:packet.scene.snapshot(),target,versions:target_versions,inputs:target_inputs,commands,fill:target_fill,quality,seed_inputs:IdMap::default(),selection:None,context:context.0,accepted:Arc::default(),memo:Arc::default(),
                stamps:target_stamps.map(|stamps|(stamps,layer_core::raster::ContentName::fresh().stamp())),incomplete:Arc::default()});
        }
        Ok(declarations)
    }
    pub fn captured_version(pass:PreviewPass,versions:&[ContentVersion])->ContentVersion {
        let mut distinct=versions.to_vec();distinct.sort_unstable_by_key(ContentVersion::identity);distinct.dedup_by_key(|version|version.identity());
        ContentVersion::derive(recipe(&pass),&distinct)
    }
    fn same_base(&self,candidate:&Self)->bool {
        [source_plane(self.target),RasterPlane::WatercolorWetness].into_iter().take(if self.target.is_coverage() {1}else {2})
            .all(|plane|self.versions.root(plane).matches(&candidate.versions.root(plane))==Some(true))
    }
    pub fn matches_metadata(&self,candidate:&Self)->Result<bool,GpuRasterError> {
        if self.target!=candidate.target || self.quality!=candidate.quality || self.inputs.len()!=candidate.inputs.len()
            || !self.commands.iter().map(|command|&command.outputs).eq(candidate.commands.iter().map(|command|&command.outputs)) {return Ok(false);}
        if !self.selection.as_ref().zip(candidate.selection.as_ref()).is_some_and(|(held,current)|held.same_selection(current)) {return Ok(false);}
        for (target,held) in &self.inputs {if candidate.inputs.get(target).is_none_or(|input|held.version.matches(&input.version)!=Some(true)) {return Ok(false);}}
        match (&self.stamps,&candidate.stamps) {
            (Some((held,_)),Some((wanted,_)))=>return Ok(Arc::ptr_eq(held,wanted) && self.same_base(candidate)),
            (None,None) if self.commands.iter().map(|command|command.index).eq(candidate.commands.iter().map(|command|command.index))=>{},
            _=>return Ok(false),
        }
        match (self.program_version(),candidate.program_version()) {
            (Ok(held),Ok(wanted))=>Ok(held.matches(&wanted)==Some(true)),
            (Err(GpuRasterError::NotReady),_)|(_,Err(GpuRasterError::NotReady))=>Ok(false),
            (Err(error),_)|(_,Err(error))=>Err(error),
        }
    }
    pub fn matches_history(&self,mut current:impl FnMut(RasterPlane,[u32;2],PreviewPass)->Option<ContentVersion>)->bool {
        self.required_seed_inputs().into_iter().all(|(plane,coordinate,pass)| {
            let key=AcceptedKey {plane:raster::contents::index(plane),coordinate,stage:PreviewStage::Seed,pass};
            self.seed_inputs.get(&key).is_some_and(|(held,_)|current(plane,coordinate,pass).is_some_and(|current|held.matches(&current)==Some(true)))
        })
    }
    pub fn target(&self)->SourceTarget {self.target}
    pub(crate) fn contact_outputs(&self)->Option<impl Iterator<Item=[u32;2]>+'_> {
        self.fill.is_none().then(||self.commands.iter().flat_map(|command|command.outputs.iter().copied()))
    }
    pub(crate) fn level(&self)->u32 {self.quality.level}
    pub fn finishes(&self,ticket:&PreviewVersion,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2])->bool {
        if target!=self.target || !Arc::ptr_eq(&ticket.declaration.accepted,&self.accepted) || !ticket.complete || ticket.plane!=plane || ticket.coordinate!=coordinate
            || ticket.pass!=PreviewPass::Color {return false;}
        match ticket.stage {
            PreviewStage::Final=>true,
            PreviewStage::Seed=>self.fill.is_none() && {
                let region=page_rect(coordinate).intersect(PixelRect::full(self.source.view().target_extent(target)));
                !self.commands.iter().any(|command|command.intersects(region))
            },
            PreviewStage::AfterBatch(index)=>self.stamps.is_some() && self.fill.is_none() && self.commands.iter().map(|command|command.index).max()==Some(index),
            PreviewStage::BeforeBatch(_)|PreviewStage::BeforeFill=>false,
        }
    }
    pub fn complete(&self)->bool {!self.incomplete.load(Ordering::Relaxed)}
    pub fn accepted(&self,coordinate:[u32;2])->bool {self.stamps.as_ref().is_some_and(|(stamps,_)|stamps.accepted.lock().unwrap().contains(&coordinate))}
    pub fn accepts(&self,coordinate:[u32;2])->bool {self.stamps.as_ref().is_none_or(|(stamps,_)|stamps.accepted.lock().unwrap().insert(coordinate))}
    pub fn affects(&self,region:PixelRect)->bool {
        self.fill.iter().flatten().any(|fill| {
            if self.target.is_coverage()
                && fill.operation.kind == layer_core::RasterOperationKind::Coverage
                && fill.operation.coverage.selection.is_none()
            {
                return false;
            }
            let extent = self.source.view().target_extent(self.target);
            !pixel_rect(fill.operation.bounds(extent), extent).intersect(region).is_empty()
        }) || self.commands.iter().any(|command|command.intersects(region))
    }
    pub fn required_seed_inputs(&self)->Vec<(RasterPlane,[u32;2],PreviewPass)> {
        let mut keys=std::collections::BTreeSet::new();
        if !self.target.is_coverage() {for command in &self.commands {
            let style=&command.batch.style;let plan=BrushPassPlan::for_style(style);
            let roles=[(plan.coverage,PreviewPass::Coverage),(WgpuRasterizer::tracks_stroke_start(&command.batch),PreviewPass::StrokeStart)];
            for (needed,pass) in roles {if needed {for coordinate in &command.outputs {keys.insert((raster::contents::index(RasterPlane::Color),*coordinate,pass));}}}
        }}
        keys.into_iter().map(|(plane,coordinate,pass)|([RasterPlane::Color,RasterPlane::Mask,RasterPlane::WatercolorWetness][plane],coordinate,pass)).collect()
    }
    pub fn seed_stage(&self,plane:RasterPlane,coordinate:[u32;2],pass:PreviewPass)->Option<PreviewStage> {
        if plane!=RasterPlane::Color {return None;}
        self.commands.iter().find(|command|command.outputs.contains(&coordinate) && match pass {
            PreviewPass::Coverage=>BrushPassPlan::for_style(&command.batch.style).coverage,
            PreviewPass::StrokeStart=>WgpuRasterizer::tracks_stroke_start(&command.batch),
            _=>false,
        }).map(|command|PreviewStage::BeforeBatch(command.index))
    }
    pub fn committed_seed(&self,coordinate:[u32;2])->bool {
        self.seed_inputs.get(&AcceptedKey {plane:raster::contents::index(RasterPlane::Color),coordinate,stage:PreviewStage::Seed,pass:PreviewPass::StrokeStart}).is_some_and(|(_,committed)|*committed)
    }
    pub fn seed_batch(&self,plane:RasterPlane,coordinate:[u32;2],pass:PreviewPass)->Option<&DabBatch> {
        let PreviewStage::BeforeBatch(index)=self.seed_stage(plane,coordinate,pass)? else {return None;};
        self.commands.iter().find(|command|command.index==index).map(|command|&command.batch)
    }
    pub fn with_seed_inputs(mut self,seeds:Vec<PreviewSeed>)->Result<Self,GpuRasterError> {
        for seed in seeds {
            let key=AcceptedKey {plane:raster::contents::index(seed.plane),coordinate:seed.coordinate,stage:PreviewStage::Seed,pass:seed.pass};
            let version=Self::captured_version(seed.pass,&seed.versions);
            if let Some((previous,_))=self.seed_inputs.insert(key,(version.clone(),seed.committed)) && previous.matches(&version)!=Some(true) {return Err(GpuRasterError::Effect("Preview seed inputs changed after declaration".into()));}
        }
        Ok(self)
    }
    fn page_stage(&self,coordinate:[u32;2],stage:PreviewStage)->PreviewStage {
        if stage==PreviewStage::Seed || stage==PreviewStage::Final && self.fill.is_some() {return stage;}
        self.commands.iter().filter(|command|command.outputs.contains(&coordinate) && match stage {
            PreviewStage::Seed=>false,PreviewStage::BeforeBatch(index)=>command.index<index,PreviewStage::AfterBatch(index)=>command.index<=index,PreviewStage::BeforeFill|PreviewStage::Final=>true,
        }).map(|command|command.index).max().map_or(PreviewStage::Seed,PreviewStage::AfterBatch)
    }
    pub fn holds(&self,coordinate:[u32;2],stage:PreviewStage)->bool {self.quality.seeded || self.page_stage(coordinate,stage)!=PreviewStage::Seed}
    pub fn accept_inputs(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage,pass:PreviewPass,proofs:Vec<resident::Input>)->Result<(),GpuRasterError> {
        if target!=self.target {return Err(GpuRasterError::MissingPaintLayer(target));}
        let versions=proofs.iter().map(|input|input.version().clone()).collect::<Vec<_>>();
        let version=Self::captured_version(pass,&versions);
        let key=AcceptedKey {plane:raster::contents::index(plane),coordinate,stage:self.page_stage(coordinate,stage),pass};
        if key.stage==PreviewStage::Seed && let Some((wanted,_))=self.seed_inputs.get(&key) && wanted.matches(&version)!=Some(true) {return Err(GpuRasterError::Effect("Preview seed proof differs from its declaration".into()));}
        let mut accepted=self.accepted.lock().unwrap();
        if let Some(existing)=accepted.get(&key) {
            if existing.version.matches(&version)!=Some(true) {return Err(GpuRasterError::Effect("Preview inputs changed after acceptance".into()));}
        } else {accepted.insert(key,CapturedInputs {_proofs:proofs,version});}
        Ok(())
    }
    pub fn version(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage)->Result<ContentVersion,GpuRasterError> {
        self.version_for(target,plane,coordinate,stage,PreviewPass::Color)
    }
    pub fn version_for(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage,pass:PreviewPass)->Result<ContentVersion,GpuRasterError> {
        if target!=self.target {return Err(GpuRasterError::MissingPaintLayer(target));}
        self.region_version_for(plane,page_rect(coordinate).intersect(PixelRect::full(self.source.view().target_extent(target))),stage,pass)
    }
    pub fn ticket(self:&Arc<Self>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage,input:raster::contents::Intent)->Result<PreviewVersion,GpuRasterError> {
        Ok(PreviewVersion {declaration:self.clone(),version:self.version(target,plane,coordinate,stage)?,input,plane,coordinate,stage,pass:PreviewPass::Color,complete:false})
    }
    pub fn ticket_for_accepted(self:&Arc<Self>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage,pass:PreviewPass,input:raster::contents::Intent)->Result<PreviewVersion,GpuRasterError> {
        Ok(PreviewVersion {declaration:self.clone(),version:self.version_for(target,plane,coordinate,stage,pass)?,input,plane,coordinate,stage,pass,complete:false})
    }
    #[allow(clippy::too_many_arguments)]
    pub fn ticket_for(self:&Arc<Self>,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:PreviewStage,pass:PreviewPass,input:raster::contents::Intent,proofs:Vec<resident::Input>)->Result<PreviewVersion,GpuRasterError> {
        self.accept_inputs(target,plane,coordinate,stage,pass,proofs)?;
        Ok(PreviewVersion {declaration:self.clone(),version:self.version_for(target,plane,coordinate,stage,pass)?,input,plane,coordinate,stage,pass,complete:false})
    }
    pub fn region_version(&self,plane:RasterPlane,region:PixelRect,stage:PreviewStage)->Result<ContentVersion,GpuRasterError> {self.region_version_for(plane,region,stage,PreviewPass::Color)}
    fn written_stage(&self,region:PixelRect,stage:PreviewStage)->PreviewStage {
        if stage==PreviewStage::Seed || self.fill.is_some() && matches!(stage,PreviewStage::BeforeFill|PreviewStage::Final) {return stage;}
        self.commands.iter().filter(|command|included_stage(stage,command.index) && command.intersects(region)).map(|command|command.index).max()
            .map_or(stage,PreviewStage::AfterBatch)
    }
    fn region_version_for(&self,plane:RasterPlane,region:PixelRect,stage:PreviewStage,pass:PreviewPass)->Result<ContentVersion,GpuRasterError> {
        let stage=self.written_stage(region,stage);
        let key=PreviewRequest {plane:raster::contents::index(plane),bounds:region_bounds(region),stage,pass};
        if let Some(version)=self.memo.lock().unwrap().get(&key) {return Ok(version.clone());}
        let version=match self.stamped(plane,region,stage,pass) {Some(version)=>version,None=>self.compute_region(plane,region,stage,pass)?};
        self.memo.lock().unwrap().insert(key,version.clone());Ok(version)
    }
    fn stamped(&self,plane:RasterPlane,region:PixelRect,stage:PreviewStage,pass:PreviewPass)->Option<ContentVersion> {
        let (_,frame)=self.stamps.as_ref().filter(|_|self.fill.is_none())?;
        let last=self.commands.iter().filter(|command|included_stage(stage,command.index) && command.intersects(region)).map(|command|command.index).max()?;
        Some(ContentVersion::derive(recipe(&(*frame,self.target,raster::contents::index(plane),self.quality,pass,last,region_bounds(region))),&[]))
    }
    fn compute_region(&self,plane:RasterPlane,region:PixelRect,stage:PreviewStage,pass:PreviewPass)->Result<ContentVersion,GpuRasterError> {
        #[cfg(test)] if self.commands.iter().any(|command|included_stage(stage,command.index) && command.intersects(region)) {crate::test_support::PassCounts {preview_computations:1,..Default::default()}.record();}
        let mut name=Recipe::new();name.add(&(self.context,self.target,raster::contents::index(plane),self.quality,pass));let mut inputs=Vec::new();
        let extent=self.source.view().target_extent(self.target);
        if (self.quality.requires_base || self.fill.is_some()) && pass==PreviewPass::Color {inputs.push(self.versions.region(plane,region));}
        for command in &self.commands {
            if !included_stage(stage,command.index) || !command.intersects(region) {continue;}
            inputs.push(command.definition.clone().ok_or(GpuRasterError::NotReady)?);
            if self.quality.requires_base || !pointwise(&command.batch.style) {
                let needed=command.coordinates(region).fold(PixelRect::EMPTY,|needed,coordinate|needed.union(pixel_rect(material_sources::sample_rect(&command.batch,&command.dabs,coordinate),extent)));
                let needed=if pointwise(&command.batch.style) {needed}else {needed.expand(PAGE_SIZE,extent)};
                inputs.push(self.versions.region(source_plane(self.target),needed));
                if !self.target.is_coverage() {inputs.push(self.versions.region(RasterPlane::WatercolorWetness,needed));}
            }
        }
        for fill in self.fill.iter().flatten().filter(|_|matches!(stage,PreviewStage::Final)) {
            inputs.push(fill.definition.clone());
            let coverage=&fill.operation.coverage;let local=DocRect::from(region).translated(coverage.use_.offset.map(|value|-value)).in_frame(coverage.source.domain);
            if let Some(versions)=&fill.coverage {inputs.push(versions.region(RasterPlane::Mask,local));}
            else {return Err(GpuRasterError::NotReady);}
        }
        let mut contact=IdSet::default();
        for command in &self.commands {
            let plan=BrushPassPlan::for_style(&command.batch.style);
            if !self.target.is_coverage() && included_stage(stage,command.index) && (plan.coverage || WgpuRasterizer::tracks_stroke_start(&command.batch) || command.batch.style.execution==BrushExecution::Smudge) {
                for coordinate in command.coordinates(region) {contact.insert(AcceptedKey {plane:raster::contents::index(plane),coordinate,stage:PreviewStage::AfterBatch(command.index),pass});}
            }
        }
        if matches!(pass,PreviewPass::Coverage|PreviewPass::StrokeStart) {for coordinate in page_coordinates(region) {
            contact.insert(AcceptedKey {plane:raster::contents::index(plane),coordinate,stage:self.page_stage(coordinate,stage),pass});
        }}
        let mut contact=contact.into_iter().collect::<Vec<_>>();contact.sort_by_key(|key|(key.coordinate,match key.stage {PreviewStage::AfterBatch(index)=>Some(index),_=>None}));
        let accepted=self.accepted.lock().unwrap();for key in contact {
            inputs.push(accepted.get(&key).ok_or(GpuRasterError::NotReady)?.version.clone());
        }
        drop(accepted);
        name.add(&region_bounds(region));Ok(ContentVersion::derive(name.0,&inputs))
    }
    fn program_version(&self)->Result<ContentVersion,GpuRasterError> {
        let mut inputs=vec![self.versions.root(source_plane(self.target))];
        if !self.target.is_coverage() {inputs.push(self.versions.root(RasterPlane::WatercolorWetness));}
        for command in &self.commands {inputs.push(command.definition.clone().ok_or(GpuRasterError::NotReady)?);}
        for fill in self.fill.iter().flatten() {inputs.push(fill.definition.clone());inputs.push(fill.coverage.as_ref().ok_or(GpuRasterError::NotReady)?.root(RasterPlane::Mask));}
        Ok(ContentVersion::derive(recipe(&(self.context,self.target)),&inputs))
    }
    pub fn authored_version(&self)->Result<ContentVersion,GpuRasterError> {
        if let Some((_,frame))=self.stamps.as_ref().filter(|_|self.fill.is_none()) {return Ok(ContentVersion::derive(recipe(&(*frame,self.context,self.target)),&[]));}
        let mut inputs=vec![self.program_version()?];
        for (plane,coordinate,pass) in self.required_seed_inputs() {
            let key=AcceptedKey {plane:raster::contents::index(plane),coordinate,stage:PreviewStage::Seed,pass};
            let (seed,_)=self.seed_inputs.get(&key).ok_or(GpuRasterError::NotReady)?;
            inputs.push(ContentVersion::derive(recipe(&(key.plane,key.coordinate,key.pass)),std::slice::from_ref(seed)));
        }
        Ok(ContentVersion::derive(0x73656564696e707574,&inputs))
    }
}
fn included_stage(stage:PreviewStage,index:usize)->bool {match stage {PreviewStage::Seed=>false,PreviewStage::BeforeBatch(before)=>index<before,PreviewStage::AfterBatch(after)=>index<=after,PreviewStage::BeforeFill|PreviewStage::Final=>true}}
fn region_bounds(region:PixelRect)->[u32;4] {[region.min_x(),region.min_y(),region.max_x(),region.max_y()]}
fn operation_version(operation:&layer_core::RasterOperation,captured:Option<&Input>)->Result<ContentVersion,GpuRasterError> {
    use layer_core::RasterOperationKind as O;
    let mut name=Recipe::new();let mut inputs=Vec::new();name.floats(operation.placement.0);name.tag(&operation.kind);
    let coverage=&operation.coverage;name.add(&(coverage.source.domain,coverage.source.default_coverage.to_bits(),coverage.use_.offset,coverage.use_.enabled,coverage.use_.linked,coverage.use_.inverted));
    if let Some(selection)=&coverage.selection {inputs.push(selection.content_version());}
    let texture=|name:&mut Recipe,inputs:&mut Vec<ContentVersion>,texture:&layer_core::FillTexture|->Result<(),GpuRasterError> {
        name.floats([texture.strength]);name.add(&texture.paper.is_some());if let Some(paper)=&texture.paper {name.add(&(paper.surface.mapping.0.map(f64::to_bits),paper.target_offset));inputs.push(texture_version(&paper.surface.texture)?);}Ok(())
    };
    match &operation.kind {
        O::ApplyMask|O::Coverage=>{},O::Erase {alpha_locked}=>name.add(alpha_locked),
        O::Transform(transform)=>{
            let preview=layer_render::TransformTarget {target:SourceTarget::Coverage(coverage.target),selection:None,transform:transform.clone()};inputs.push(transform_version(&preview,false));
        },
        O::Figure(figure)=>{name.tag(&figure.shape);name.tag(&figure.paint);name.floats([figure.start.x,figure.start.y,figure.end.x,figure.end.y,figure.width]);for color in figure.colors {name.floats(color);}name.add(&(figure.alpha_locked,figure.erase));},
        O::Fill {texture:fill_texture,color,alpha_locked,edges,underfill}=>{
            texture(&mut name,&mut inputs,fill_texture)?;name.floats(*color);name.add(&(alpha_locked,edges.is_some(),underfill.is_some()));if let Some(selection)=underfill {inputs.push(selection.content_version());}
            if let Some(edges)=edges {name.add(&(edges.translucent_seed,edges.colour_on_solid));name.floats([edges.position.x,edges.position.y,edges.tolerance]);inputs.push(scene_version(&edges.snapshot,&SceneScope::All)?);for line in &edges.lines {name.add(&line.fill_above);inputs.push(scene_version(&line.snapshot,&line.scope)?);}}
        },
        O::Gradient {texture:fill_texture,start,end,gradient,shape,reverse,opacity,alpha_locked}=>{
            texture(&mut name,&mut inputs,fill_texture)?;name.floats([start.x,start.y,end.x,end.y,*opacity]);name.tag(shape);name.add(&(reverse,alpha_locked));inputs.push(value_version(&layer_core::EffectValue::Gradient(gradient.clone()))?);
        },
        O::Bake {scene,scope,offset}|O::FrequencyDetail {scene,scope,offset,..}=>{
            name.floats([offset.x,offset.y]);inputs.push(match captured {Some(captured)=>captured.version.clone(),None=>scene_version(scene,scope)?});
            if let O::FrequencyDetail {low,..}=&operation.kind {name.add(low);}
        },
    }
    Ok(ContentVersion::derive(name.0,&inputs))
}
fn scene_version(scene:&SceneSnapshot,scope:&SceneScope)->Result<ContentVersion,GpuRasterError> {
    let size=scene.view().composition().size;
    let packet=FramePacket {restore_rasters:&[],stamp_publication:None,time_seconds:scene.context.elapsed,view:layer_render::ViewState {width_px:size[0],height_px:size[1],document_to_surface:[1.,0.,0.,1.,0.,0.]},
        document_extent:size,scene:scene.view().with_scope(scope),inspect_mask:None,selection_overlays:None,dabs:&[],dab_batches:&[],reset_layers:false,commit_rasters:true,composite_all:false,blend_space:scene.view().composition().blend};
    let reads=Reads::of(packet)?;
    Prepared::read(packet,Declared::default(),&reads)?.authored_version(&reads.node)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use layer_core::{Document, authored::*, raster::{CanonicalWriter,RasterData,RasterRevision,RasterTile,TileKey}};
    use crate::test_support::{packet,dab_batch};

    pub(in crate::scene::scale) fn cached_len(frame:&Prepared)->usize {frame.memo.lock().unwrap().entries.len()}
    pub(in crate::scene::scale) fn cached_cells(frame:&Prepared,node:&graph::Node,level:i32)->IdMap<[i64;4],ContentVersion> {
        frame.memo.lock().unwrap().entries.iter().filter(|(request,_)|Arc::ptr_eq(&request.node.0,node) && request.level==level && !request.global && !request.source_chunk)
            .map(|(request,entry)|(request.region,entry.version.clone())).collect()
    }

    fn document()->(Document,SourceTarget) {
        let mut artwork=Artwork::new([1024,512]).unwrap();
        let (_,target)=crate::test_support::add_paint(&mut artwork,"Paint",[1024,512]);
        (Document::from_artwork(artwork).unwrap(),target)
    }
    fn install(document:&mut Document,target:SourceTarget,data:RasterData) {
        let SourceTarget::Paint(handle)=target else {unreachable!()};
        document.artwork.paint.get_mut(handle).unwrap().raster=RasterRevision::backed(data);
    }
    fn source(target:SourceTarget)->graph::Node {
        Arc::new(graph::Expression::Source {id:target,frame:SourceFrame::at([0;2],[0;2]),extent:[1024,512],outside:0,pigment_only:false,tone:0})
    }
    fn prepared(document:&Document)->Prepared {Prepared::from_scene(packet(document.scene(),document.composition().size),Declared::default()).unwrap()}
    fn version(prepared:&Prepared,node:&graph::Node)->ContentVersion {prepared.expected(node,PixelRect::new(0,0,256,256).into(),0,0).unwrap()}
    fn tile()->RasterTile {RasterTile::pending(RasterPlane::Color.descriptor(Default::default()))}

    #[test]
    fn a_frame_reads_no_version_backing_or_effect_of_a_layer_nothing_composes() {
        let reads=|unreferenced:usize| {
            use super::super::tests::{document_at,effect_occurrence,insert_occurrence,paint_occurrence};
            let mut doc=document_at([1024,512]);
            for index in 0..unreferenced {
                let hidden=paint_occurrence(&mut doc,&format!("Hidden {index}"),None);
                doc.artwork.occurrences.get_mut(hidden).unwrap().visible=false;insert_occurrence(&mut doc,hidden,0);
                let blur=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),"Hidden blur");
                doc.artwork.occurrences.get_mut(blur).unwrap().visible=false;insert_occurrence(&mut doc,blur,0);
                paint_occurrence(&mut doc,&format!("Unplaced {index}"),None);
            }
            let r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let counts=crate::test_support::PassCounts::snapshot();
            Prepared::capture(&r,packet(doc.scene(),[1024,512]),Declared::default()).unwrap();
            crate::test_support::PassCounts::snapshot().delta(counts).signature_reads
        };
        assert_eq!(reads(9),reads(0),"a frame reads the versions, backing and effect definitions of the layers it composes, whatever else the document holds");
    }

    #[test]
    fn regional_names_ignore_unrelated_tiles_and_restore_the_undo_name() {
        let (mut document,target)=document();let node=source(target);
        let key=|x|TileKey {plane:RasterPlane::Color,coordinate:[x,0]};
        let mut data=RasterData::default();data.tiles.insert(key(0),tile());data.tiles.insert(key(3),tile());
        install(&mut document,target,data.clone());let before=prepared(&document);let initial=version(&before,&node);
        data.tiles.insert(key(3),tile());install(&mut document,target,data.clone());
        assert_eq!(initial.matches(&version(&prepared(&document),&node)),Some(true));
        data.tiles.insert(key(0),tile());install(&mut document,target,data);
        assert_eq!(initial.matches(&version(&prepared(&document),&node)),Some(false));
        let restored=Prepared::from_snapshot(before.snapshot());
        assert_eq!(initial.matches(&version(&restored,&node)),Some(true));
        assert_eq!(restored.memo.lock().unwrap().entries.len(),1);
        version(&restored,&node);assert_eq!(restored.memo.lock().unwrap().entries.len(),1);
        restored.expected(&node,PixelRect::new(0,0,256,256).into(),0,1).unwrap();
        assert_eq!(restored.memo.lock().unwrap().entries.len(),2,"the input level is part of the per-frame memo key");
    }

    #[test]
    fn pending_packing_comparisons_do_not_rename_or_request_the_page() {
        let (mut document,target)=document();let node=source(target);
        let key=TileKey {plane:RasterPlane::Color,coordinate:[0;2]};let first=tile();
        let mut data=RasterData::default();data.tiles.insert(key,first.clone());install(&mut document,target,data.clone());
        let before=version(&prepared(&document),&node);
        let (packing,comparison)=RasterTile::pending_from_live(first.descriptor(),first.content_version());
        data.tiles.insert(key,packing);install(&mut document,target,data);
        let pending=version(&prepared(&document),&node);let identity=pending.identity();
        assert_eq!(pending.matches(&before),None);
        assert_eq!(pending.authored(),before.authored());
        comparison.resolve(false).unwrap();
        assert_eq!(pending.matches(&before),Some(true));assert_eq!(pending.identity(),identity);
        let other=CanonicalWriter::new(first.content_version());
        assert_eq!(other.version().matches(&ContentVersion::derive(99,&[])),None);
    }

    fn path()->layer_core::authored::vector::PathItem {
        use layer_core::authored::vector::*;
        let geometry=PathGeometry::new(vec![Subpath::new(&[[0.,0.],[256.,128.]].map(Anchor::corner),false)]).unwrap();
        PathItem::new(ItemId(1),Arc::new(geometry),Arc::new(Style::default()))
    }

    #[test]
    fn selected_vector_inputs_keep_their_name_without_an_active_motion() {
        use layer_core::authored::vector::*;
        let mut editor=layer_core::Editor::new(document().0);
        let object=VectorObject::from_records(vec![Record::Path(path())]);
        let (owner,edit)=editor.document().create_vector_layer_edit("Vector",object,None,0).unwrap();
        editor.perform(edit).unwrap();
        let document=editor.document();let items:Arc<std::collections::BTreeSet<ItemId>>=Arc::new([ItemId(1)].into());
        let node=Arc::new(graph::Expression::Vector {owner,offset:[0;2],items:crate::scene::vectors::VectorItems::Without(crate::scene::vectors::Moving(items.clone()))});
        let selected=version(&prepared(document),&node);
        let whole=Arc::new(graph::Expression::Vector {owner,offset:[0;2],items:crate::scene::vectors::VectorItems::All});
        assert_eq!(selected.matches(&version(&prepared(document),&whole)),Some(false));
        for offset in [5.,-12.] {
            let motion=layer_render::VectorMotion {owner,items:items.clone(),transform:Affine64([1.,0.,0.,1.,offset,0.])};
            let moving=Prepared::from_scene(packet(document.scene(),document.composition().size),Declared {vector_motion:Some(motion),..Default::default()}).unwrap();
            assert_eq!(selected.matches(&version(&moving,&node)),Some(true));
        }
    }

    #[test]
    fn a_posed_or_split_vector_layer_names_the_authored_content_it_shows() {
        use layer_core::authored::vector::*;
        let mut editor=layer_core::Editor::new(document().0);
        let [bottom,middle,top]=["Bottom","Middle","Top"].map(|name| {
            let (owner,edit)=editor.document().create_vector_layer_edit(name,VectorObject::from_records(vec![Record::Path(path())]),None,0).unwrap();
            editor.perform(edit).unwrap();owner
        });
        let items:Arc<std::collections::BTreeSet<ItemId>>=Arc::new([ItemId(1)].into());
        let over=|front:graph::Node,back:graph::Node|->graph::Node {Arc::new(graph::Expression::Combine {front,back,blend:0,flags:0})};
        let layer=|owner,items:crate::scene::vectors::VectorItems|over(Arc::new(graph::Expression::VectorPreview {owner}),
            over(Arc::new(graph::Expression::VectorMotion {owner}),Arc::new(graph::Expression::Vector {owner,offset:[0;2],items})));
        let clear=||Arc::new(graph::Expression::Color([0;4]));
        let whole=over(layer(top,crate::scene::vectors::VectorItems::All),over(layer(middle,crate::scene::vectors::VectorItems::All),layer(bottom,crate::scene::vectors::VectorItems::All)));
        let split=over(over(over(layer(top,crate::scene::vectors::VectorItems::All),layer(middle,crate::scene::vectors::VectorItems::All)),clear()),over(layer(bottom,crate::scene::vectors::VectorItems::Without(crate::scene::vectors::Moving(items.clone()))),clear()));
        let document=editor.document();let still=prepared(document).authored_revision(&whole).unwrap();
        let posed=Prepared::from_scene(packet(document.scene(),document.composition().size),Declared {
            vector_motion:Some(layer_render::VectorMotion {owner:bottom,items,transform:Affine64([1.,0.,0.,1.,12.,-5.])}),
            vector_preview:Some(layer_render::VectorPreview {owner:bottom,paths:[path()].into(),revision:1}),..Default::default()}).unwrap();
        assert_eq!(posed.authored_revision(&whole).unwrap(),still,"a pose and a path preview change no authored content");
        assert_eq!(posed.authored_revision(&split).unwrap(),still,"splitting the stack around the moving paths regroups the same content");
        let mut hidden=document.scene().occurrence(middle).unwrap().clone();hidden.visible=false;
        editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences,middle,Some(hidden)).unwrap())).unwrap();
        assert_ne!(prepared(editor.document()).authored_revision(&split).unwrap(),still,"hiding a layer is an authored change");
    }

    fn left_and_right_chunks()->(layer_core::Editor,OccurrenceHandle) {
        use layer_core::authored::vector::*;
        let line=|id:u64,x:f64|Record::Path(PathItem::new(ItemId(id),Arc::new(PathGeometry::new(vec![Subpath::new(&[[x,10.],[x+4.,40.]].map(Anchor::corner),false)]).unwrap()),Arc::new(Style::default())));
        let records=(1..=64).map(|id|line(id,20.)).chain((65..=128).map(|id|line(id,900.))).collect();
        let mut editor=layer_core::Editor::new(document().0);
        let (owner,edit)=editor.document().create_vector_layer_edit("Vector",VectorObject::from_records(records),None,0).unwrap();editor.perform(edit).unwrap();
        (editor,owner)
    }
    fn vector_node(owner:OccurrenceHandle,moving:Option<u64>)->graph::Node {
        use crate::scene::vectors::{Moving,VectorItems};
        Arc::new(graph::Expression::Vector {owner,offset:[0;2],items:moving.map_or(VectorItems::All,|id|VectorItems::Without(Moving(Arc::new([layer_core::authored::vector::ItemId(id)].into()))))})
    }
    fn page_name(document:&Document,node:&graph::Node,region:PixelRect)->ContentVersion {prepared(document).expected(node,region.into(),0,0).unwrap()}
    fn sides()->[PixelRect;2] {[PixelRect::new(0,0,256,256),PixelRect::new(768,0,1024,256)]}

    #[test]
    fn a_vector_page_names_only_the_chunks_and_moving_paths_that_reach_it() {
        use layer_core::authored::vector::*;
        let (mut editor,owner)=left_and_right_chunks();let [left,right]=sides();
        let whole=vector_node(owner,None);
        let before=[left,right].map(|region|page_name(editor.document(),&whole,region));
        let object=editor.document().scene().vector_layer(owner).unwrap().clone();let position=object.find(ItemId(100)).unwrap();
        let Some(Record::Path(path))=object.record(position).cloned() else {unreachable!()};
        editor.perform(editor.document().vector_object_edit(owner,object.replace([(position,Some(Record::Path(PathItem {hidden:true,..path})))])).unwrap()).unwrap();
        let document=editor.document();
        assert_eq!(before[0].matches(&page_name(document,&whole,left)),Some(true),"hiding a path on the right keeps the left page's name");
        assert_eq!(before[1].matches(&page_name(document,&whole,right)),Some(false),"hiding a path on the right renames the right page");
        let moving=vector_node(owner,Some(101));
        assert_eq!(page_name(document,&moving,left).matches(&page_name(document,&whole,left)),Some(true),"moving paths that do not reach a page keep its name");
        assert_eq!(page_name(document,&moving,right).matches(&page_name(document,&whole,right)),Some(false),"moving paths that reach a page rename it");
    }

    #[test]
    fn a_normal_over_chain_names_its_operands_whatever_their_grouping() {
        let (editor,owner)=left_and_right_chunks();let [left,right]=sides();
        let document=editor.document();
        let over=|front:graph::Node,back:graph::Node|->graph::Node {Arc::new(graph::Expression::Combine {front,back,blend:0,flags:0})};
        let clear=||Arc::new(graph::Expression::Color([0;4]));
        let tint=||Arc::new(graph::Expression::Color([1,2,3,4]));
        let (whole,moving)=(vector_node(owner,None),vector_node(owner,Some(101)));
        let flat=over(tint(),whole.clone());
        let split=over(over(tint(),clear()),over(moving.clone(),clear()));
        assert_eq!(page_name(document,&split,left).matches(&page_name(document,&flat,left)),Some(true),"a split chain names the same content where no moving path reaches");
        assert_eq!(page_name(document,&split,right).matches(&page_name(document,&flat,right)),Some(false),"a split chain renames the pages moving paths leave");
        assert_eq!(page_name(document,&over(moving,clear()),left).matches(&page_name(document,&whole,left)),Some(true),"a half over a clear colour names its content");
    }

    #[test]
    fn overlapping_vector_halves_have_distinct_names_and_versions() {
        use crate::scene::vectors::{Moving,VectorItems};
        use layer_core::authored::vector::*;
        let line=|id:u64,y:f64|Record::Path(PathItem::new(ItemId(id),Arc::new(PathGeometry::new(vec![Subpath::new(&[[20.,y],[80.,y+10.]].map(Anchor::corner),false)]).unwrap()),Arc::new(Style::default())));
        let mut editor=layer_core::Editor::new(document().0);
        let (owner,edit)=editor.document().create_vector_layer_edit("Vector",VectorObject::from_records(vec![line(1,10.),line(2,20.),line(3,30.)]),None,0).unwrap();
        editor.perform(edit).unwrap();
        let cell=PixelRect::new(0,0,256,256);
        let moving=|id:u64|Moving(Arc::new([ItemId(id)].into()));
        let node=|items:VectorItems|Arc::new(graph::Expression::Vector {owner,offset:[0;2],items});
        let m=moving(2);
        let [all,without,below,above]=[VectorItems::All,VectorItems::Without(m.clone()),VectorItems::Below(m.clone()),VectorItems::Above(m)].map(&node);
        let versions=[&all,&without,&below,&above].map(|n|page_name(editor.document(),n,cell));
        for i in 0..4 {
            for j in (i+1)..4 {
                assert!([&all,&without,&below,&above][i] != [&all,&without,&below,&above][j]);
                assert_eq!(versions[i].matches(&versions[j]),Some(false));
            }
        }
        let over=|front:graph::Node,back:graph::Node|->graph::Node {Arc::new(graph::Expression::Combine {front,back,blend:0,flags:0})};
        let motion=Arc::new(graph::Expression::VectorMotion {owner});
        assert_eq!(prepared(editor.document()).authored_revision(&over(above.clone(),over(motion.clone(),below.clone()))).unwrap(),
            prepared(editor.document()).authored_revision(&over(motion,all)).unwrap());
        let more_above=node(VectorItems::Above(moving(3)));
        let fewer_above=node(VectorItems::Above(moving(1)));
        assert_eq!(versions[3].matches(&page_name(editor.document(),&more_above,cell)),Some(false));
        assert_eq!(versions[3].matches(&page_name(editor.document(),&fewer_above,cell)),Some(false));
        let object=editor.document().scene().vector_layer(owner).unwrap().clone();
        let pos=object.find(ItemId(1)).unwrap();
        editor.perform(editor.document().vector_object_edit(owner,object.replace([(pos,Some(line(1,15.)))])).unwrap()).unwrap();
        let after_edit=page_name(editor.document(),&above,cell);
        assert_eq!(versions[3].matches(&after_edit),Some(false));
        let object=editor.document().scene().vector_layer(owner).unwrap().clone();
        let Some(Record::Path(path))=object.record(pos).cloned() else {unreachable!()};
        editor.perform(editor.document().vector_object_edit(owner,object.replace([(pos,Some(Record::Path(PathItem {hidden:true,..path})))])).unwrap()).unwrap();
        let after_hide=page_name(editor.document(),&above,cell);
        assert_eq!(after_edit.matches(&after_hide),Some(false));
    }

    #[test]
    fn vector_object_parameters_and_visibility_are_authored_inputs() {
        use layer_core::authored::vector::*;
        let (mut document,_)=document();let extent=document.composition().size;let path=path();
        let root=VectorObject::from_records(vec![Record::Path(path.clone())]);let vector=document.artwork.vectors.insert(PortableId::random(),root.clone()).unwrap();
        let owner=document.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Vector(vector),"Vector")).unwrap();
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.push(owner);
        document=Document::from_artwork(document.artwork.clone()).unwrap();
        let node=Arc::new(graph::Expression::Vector {owner,offset:[0;2],items:crate::scene::vectors::VectorItems::All});let before=version(&prepared(&document),&node);
        let mut hidden=path.clone();hidden.hidden=true;
        *document.artwork.vectors.get_mut(vector).unwrap()=VectorObject::from_records(vec![Record::Path(hidden)]);
        assert_eq!(before.matches(&version(&prepared(&document),&node)),Some(false));
        *document.artwork.vectors.get_mut(vector).unwrap()=root;
        assert_eq!(before.matches(&version(&prepared(&document),&node)),Some(true));
        document.artwork.occurrences.get_mut(owner).unwrap().visible=false;
        assert_eq!(before.matches(&version(&prepared(&document),&node)),Some(false));
        let image=layer_core::authored::Image::new(layer_core::color::source::rgba8_source([1;2],|_,_|[255;4]));
        let object=document.artwork.objects.insert(PortableId::random(),ImageObject::new(image)).unwrap();
        let owner=document.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(object),"Object")).unwrap();
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.push(owner);
        document=Document::from_artwork(document.artwork.clone()).unwrap();let mut index=object_spatial::SpatialIndex::default();
        let content=index.content(document.scene(),owner).unwrap();let node=Arc::new(graph::Expression::Objects {content,preview:true});
        let before=prepared(&document).expected(&node,PixelRect::full(extent).into(),0,0).unwrap();
        document.artwork.objects.get_mut(object).unwrap().affine.0[4]=5.;
        let content=index.content(document.scene(),owner).unwrap();let node=Arc::new(graph::Expression::Objects {content,preview:true});
        let after=prepared(&document).expected(&node,PixelRect::full(extent).into(),0,0).unwrap();
        assert_eq!(before.matches(&after),Some(false));

        let pts=[[10.,20.],[120.,20.],[240.,20.],[360.,20.]].map(Anchor::corner);
        let geo=Arc::new(PathGeometry::new(vec![Subpath::new(&pts,false)]).unwrap());
        let mk=|stops:Option<Vec<InkStop>>| {
            let mut st=Stroke::new(Paint::color(layer_core::color::RgbColor::new(Default::default(),[1.,0.,0.,1.]).unwrap()),10.);
            st.cap=Cap::Round;st.join=Join::Round;
            st.ink_profile=stops.map(|s|Arc::new(InkProfile::new(s).unwrap()));
            PathItem::new(ItemId(77),geo.clone(),Arc::new(Style::new(vec![PaintEntry::Stroke(st)])))
        };
        let s=|seg,t,rgba,flow| InkStop {segment:seg,t,rgba,flow};
        let plain_p=mk(None);
        let base_stops=vec![
            s(0,0.,[1.,0.,0.,1.],1.), s(0,0.5,[0.5,0.5,0.,1.],0.8), s(0,1.,[0.,1.,0.,1.],1.),
            s(1,0.,[0.,0.,1.,1.],1.), s(1,1.,[0.,0.,1.,1.],1.),
        ];
        let marked_p=mk(Some(base_stops.clone()));
        let distant_p=mk(Some([base_stops.as_slice(),&[s(2,1.,[1.,1.,0.,1.],0.5)]].concat()));
        let mut arriving_stops=base_stops.clone();
        arriving_stops[2]=s(0,1.,[1.,0.,1.,1.],1.);
        let arriving_p=mk(Some(arriving_stops));
        let mut flow_stops=base_stops.clone();
        flow_stops[1]=s(0,0.5,[0.5,0.5,0.,1.],0.2);
        let flow_p=mk(Some(flow_stops));
        let (v_plain,v_marked)=(path_version(&plain_p),path_version(&marked_p));
        assert_eq!(v_plain.matches(&path_version(&mk(None))),Some(true));
        assert_eq!(v_plain.matches(&v_marked),Some(false));
        assert_eq!(v_marked.matches(&path_version(&distant_p)),Some(false));
        assert_eq!(v_marked.matches(&path_version(&arriving_p)),Some(false));
        assert_eq!(v_marked.matches(&path_version(&flow_p)),Some(false));
    }

    #[test]
    fn two_texts_far_apart_keep_unchanged_page_signature() {
        use layer_core::authored::{Affine64, text::*, vector::*};

        let make_text = |ch: &str, rgba: [f32; 4]| {
            let story = Story::plain(
                ch,
                FontDescriptor::new(vec!["Sans".into()]),
                CharStyle::default(),
                ParagraphStyle::default(),
                WritingMode::HorizontalTb,
            )
            .unwrap();
            let frame = Frame::point();
            let glyph = TextOutline {
                rule: FillRule::NonZero,
                contours: vec![OutlineContour {
                    start: [0., 0.],
                    segments: vec![
                        OutlineSegment::Line([24., 0.]),
                        OutlineSegment::Line([24., 24.]),
                        OutlineSegment::Line([0., 24.]),
                        OutlineSegment::Line([0., 0.]),
                    ]
                    .into(),
                }]
                .into(),
            };
            let result = TextResult {
                consumed: TextRange { start: 0, len: ch.len() as u64 },
                faces: vec![ActualFace {
                    descriptor: story.fonts[0].clone(),
                    axes: Box::default(),
                    synthesis: 0,
                    reason: MatchReason::Exact,
                }]
                .into(),
                fragments: vec![ResultFragment {
                    source: ResultRef { base: TextRange { start: 0, len: ch.len() as u64 }, aux: None },
                    origin: [0., 24.],
                    tangent: [1., 0.],
                    ascent: 24.,
                    descent: 0.,
                    row: 0,
                    region: 0,
                }]
                .into(),
                clusters: vec![ResultCluster {
                    fragment: 0,
                    source: ResultRef { base: TextRange { start: 0, len: ch.len() as u64 }, aux: None },
                    primary_face: Some(0),
                    bidi_level: 0,
                    origin: [0., 24.],
                    advance: [24., 0.],
                    stops: vec![
                        CaretStop { offset: 0, caret: [0., 24.], affinity: CaretAffinity::Downstream },
                        CaretStop { offset: ch.len() as u64, caret: [24., 24.], affinity: CaretAffinity::Upstream },
                    ]
                    .into(),
                }]
                .into(),
                playback: TextPlayback {
                    stamp: ResultStamp {
                        mode: ResultMode::Native,
                        composer: "test".into(),
                        shaper: "test".into(),
                        unicode: "15.1".into(),
                        data_hash: None,
                    },
                    outlines: vec![glyph].into(),
                    instances: vec![ResultInstance {
                        outline: 0,
                        transform: Affine64::default(),
                        cluster: Some(0),
                        glyph: None,
                    }]
                    .into(),
                    ink: vec![ResultDraw::Shape {
                        coverage: vec![CoverageRef::Instance(0)].into(),
                        paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                            paint: Paint::color(layer_core::color::RgbColor::new(Default::default(), rgba).unwrap()),
                            unknown: None,
                        })])),
                    }]
                    .into(),
                    silhouette: vec![CoverageRef::Instance(0)].into(),
                },
                fit: 1.,
                hints: Box::default(),
                unknown_ignorable: Box::default(),
            };
            (story, frame, result)
        };

        let mut artwork = layer_core::Artwork::new([1024, 256]).unwrap();
        let (s1, f1, r1) = make_text("A", [1., 0., 0., 1.]);
        let (s2, f2, r2) = make_text("B", [0., 0., 1., 1.]);
        let (obj, id_left) = VectorObject::default()
            .with_text(&s1, &f1, &r1, &[], Affine64([1., 0., 0., 1., 20., 20.]))
            .unwrap();
        let (obj, _) = obj
            .with_text(&s2, &f2, &r2, &[], Affine64([1., 0., 0., 1., 700., 20.]))
            .unwrap();
        let vector = artwork.vectors.insert(PortableId::random(), obj).unwrap();
        let owner = artwork
            .occurrences
            .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Vector(vector), "Texts"))
            .unwrap();
        artwork.stacks.get_mut(artwork.compositions.get(artwork.root).unwrap().result).unwrap().entries.push(owner);
        let mut doc = Document::from_artwork(artwork).unwrap();

        let node = Arc::new(graph::Expression::Vector {
            owner,
            offset: [0; 2],
            items: crate::scene::vectors::VectorItems::All,
        });
        let left_page: DocRect = PixelRect::new(0, 0, 256, 256).into();
        let right_page: DocRect = PixelRect::new(512, 0, 768, 256).into();
        let before = prepared(&doc);
        let left_before = before.expected(&node, left_page, 0, 0).unwrap();
        let right_before = before.expected(&node, right_page, 0, 0).unwrap();

        let (s1_edit, f1_edit, r1_edit) = make_text("X", [0., 1., 0., 1.]);
        let edited = doc
            .scene()
            .vector_layer(owner)
            .unwrap()
            .replace_text(id_left, &s1_edit, &f1_edit, &r1_edit, &[], Affine64([1., 0., 0., 1., 20., 20.]))
            .unwrap();
        *doc.artwork.vectors.get_mut(vector).unwrap() = edited;

        let after = prepared(&doc);
        let left_after = after.expected(&node, left_page, 0, 0).unwrap();
        let right_after = after.expected(&node, right_page, 0, 0).unwrap();
        assert_eq!(left_before.matches(&left_after), Some(false), "edited text page signature must change");
        assert_eq!(right_before.matches(&right_after), Some(true), "far unchanged text page must keep its signature");
    }

    #[test]
    fn effect_parameters_and_actual_shader_definitions_change_the_name() {
        let mut instance=layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("exposure").unwrap().program());
        let before=effect_version(layer_core::EffectView::new(&instance.program,&instance.values)).unwrap();
        let index=instance.values.iter().position(|value|matches!(value,layer_core::EffectValue::Number(_))).unwrap();
        instance.values[index]=layer_core::EffectValue::Number(1.);
        let edited=effect_version(layer_core::EffectView::new(&instance.program,&instance.values)).unwrap();assert_eq!(before.matches(&edited),Some(false));
        let mut program=(*instance.program).clone();program.wgsl=layer_core::EffectShader::Code("fn renamed_shader() {}".into());
        assert_eq!(edited.matches(&effect_version(layer_core::EffectView::new(&program,&instance.values)).unwrap()),Some(false));
    }

    #[test]
    fn local_effect_footprints_follow_the_evaluator_halo_while_global_effects_use_the_root() {
        let (mut document,target)=document();let input=source(target);
        let mut data=RasterData::default();let key=|x|TileKey {plane:RasterPlane::Color,coordinate:[x,0]};
        data.tiles.insert(key(0),tile());data.tiles.insert(key(3),tile());install(&mut document,target,data.clone());
        let mut instance=layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("gaussian_blur").unwrap().program());
        for (value,parameter) in instance.values.iter_mut().zip(instance.program.parameters.iter()) {if parameter.key.as_ref()=="sigma" {*value=layer_core::EffectValue::Number(1.);}}
        let application=document.artwork.effects.insert(PortableId::random(),EffectApplication::new(instance.program,instance.values,document.composition().size)).unwrap();
        let owner=document.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Effect(application),"Blur")).unwrap();
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.push(owner);
        document=Document::from_artwork(document.artwork.clone()).unwrap();
        let node=Arc::new(graph::Expression::Effect {input,chain:vec![(owner,0)],masks:vec![],radius:Some(3)});
        let before=version(&prepared(&document),&node);
        data.tiles.insert(key(3),tile());install(&mut document,target,data.clone());
        assert_eq!(before.matches(&version(&prepared(&document),&node)),Some(true));
        data.tiles.insert(key(1),tile());install(&mut document,target,data.clone());
        assert_eq!(before.matches(&version(&prepared(&document),&node)),Some(false),"the evaluator reads the neighboring tile through its blur halo");
        let program=Arc::make_mut(&mut document.artwork.effects.get_mut(application).unwrap().program);
        Arc::make_mut(&mut program.passes)[0].sampling=layer_core::EffectSampling::Document;
        let global=version(&prepared(&document),&node);
        data.tiles.insert(key(3),tile());install(&mut document,target,data);
        assert_eq!(global.matches(&version(&prepared(&document),&node)),Some(false));
    }

    #[test]
    fn authored_witness_ignores_camera_quality_and_source_realization_but_tracks_edit_and_undo() {
        let (mut document,target)=document();let mut data=RasterData::default();let key=TileKey {plane:RasterPlane::Color,coordinate:[0;2]};data.tiles.insert(key,tile());install(&mut document,target,data.clone());
        let before=prepared(&document);let root=source(target);let witness=before.authored_revision(&root).unwrap();
        let coarse=Arc::new(graph::Expression::Source {id:target,frame:SourceFrame {phase:[31,7],shift:[-31,-7]},extent:[1024,512],outside:0,pigment_only:false,tone:0});
        before.expected(&root,PixelRect::new(0,0,256,256).into(),0,0).unwrap();
        before.expected(&coarse,PixelRect::new(0,0,512,512).into(),3,2).unwrap();
        assert_eq!(witness,before.authored_revision(&coarse).unwrap());
        let frame=packet(document.scene(),document.composition().size);let mut moved=frame;moved.view.document_to_surface=[8.,0.,0.,8.,-300.,-700.];
        assert_eq!(witness,Prepared::from_scene(moved,Declared::default()).unwrap().authored_revision(&coarse).unwrap());
        data.tiles.insert(key,tile());install(&mut document,target,data);
        assert_ne!(witness,prepared(&document).authored_revision(&root).unwrap());
        assert_eq!(witness,Prepared::from_snapshot(before.snapshot()).authored_revision(&root).unwrap());
    }

    #[test]
    fn source_chunk_signatures_remove_the_actual_xy_phase_at_tile_boundaries() {
        for phase in [[17,0],[0,29],[17,29]] {
            let (mut document,target)=document();let mut data=RasterData::default();
            let at=if phase[0]!=0 {[0,1]}else {[1,0]};let key=TileKey {plane:RasterPlane::Color,coordinate:at};data.tiles.insert(key,tile());install(&mut document,target,data.clone());
            let node=Arc::new(graph::Expression::Source {id:target,frame:SourceFrame::at([0;2],phase),extent:[1024,512],outside:0,pigment_only:false,tone:0});
            let region=PixelRect::new(256,256,512,512).into();let before=prepared(&document);
            let chunk=before.expected_source(&node,region,1,0).unwrap();let display_node=source(target);let display=before.expected(&display_node,region,1,0).unwrap();
            data.tiles.insert(key,tile());install(&mut document,target,data);let after=prepared(&document);
            assert_eq!(chunk.matches(&after.expected_source(&node,region,1,0).unwrap()),Some(false),"phase={phase:?}");
            assert_eq!(display.matches(&after.expected(&display_node,region,1,0).unwrap()),Some(true),"display and source chunks use distinct coordinate frames: {phase:?}");
        }
    }

    #[test]
    fn captured_transforms_read_regional_versions_from_the_held_source() {
        let (mut document,target)=document();let key=|x|TileKey {plane:RasterPlane::Color,coordinate:[x,0]};let mut data=RasterData::default();data.tiles.insert(key(0),tile());data.tiles.insert(key(3),tile());install(&mut document,target,data.clone());
        let preview=layer_render::TransformTarget {target,selection:None,transform:layer_core::ImageTransform::affine(layer_core::Affine::translation(layer_core::Point {x:256.,y:0.}))};
        let capture=|document:&Document|Capture::new(document.scene().snapshot(),prepared(document).versions(target).unwrap().clone(),preview.clone(),false,None);
        let node=source(target);let region=PixelRect::new(256,0,512,256).into();let prepare=|document:&Document| {let mut declared=Declared::default();declared.captures.insert(target,capture(document));Prepared::from_scene(packet(document.scene(),document.composition().size),declared).unwrap()};
        let initial=prepare(&document);let before=initial.expected(&node,region,0,0).unwrap();
        data.tiles.insert(key(3),tile());install(&mut document,target,data.clone());
        assert_eq!(before.matches(&prepare(&document).expected(&node,region,0,0).unwrap()),Some(true));
        data.tiles.insert(key(0),tile());install(&mut document,target,data);
        assert_eq!(before.matches(&prepare(&document).expected(&node,region,0,0).unwrap()),Some(false));
        assert_eq!(before.matches(&Prepared::from_snapshot(initial.snapshot()).expected(&node,region,0,0).unwrap()),Some(true));
    }

    #[test]
    fn pruned_frames_keep_the_readers_of_kept_roots_so_a_later_tile_write_replans_its_cell() {
        let (mut document,target)=document();let key=|x,y|TileKey {plane:RasterPlane::Color,coordinate:[x,y]};
        let mut data=RasterData::default();for x in 0..4 {for y in 0..2 {data.tiles.insert(key(x,y),tile());}}
        install(&mut document,target,data.clone());
        let root=(0..40).fold(source(target),|node,step|Arc::new(graph::Expression::Opacity {input:node,opacity:(1.-step as f32/64.).to_bits()}));
        let cells=(0..4).flat_map(|x|(0..2).map(move|y|PixelRect::new(x*256,y*256,(x+1)*256,(y+1)*256))).collect::<Vec<_>>();
        let roots=|frame:&Prepared|cells.iter().map(|cell|frame.expected(&root,(*cell).into(),0,0).unwrap().identity()).collect::<Vec<_>>();
        let other=Arc::new(graph::Expression::Opacity {input:source(target),opacity:0.5f32.to_bits()});
        let mut frame=prepared(&document);roots(&frame);
        let mut unrelated=0;
        loop {
            let held=cached_len(&frame);let next=prepared(&document);next.carry(&frame);
            let pruned=cached_len(&next)<held;roots(&next);frame=next;
            if pruned {break;}
            for _ in 0..8 {unrelated+=1;frame.expected(&other,PixelRect::new(unrelated,0,unrelated+1,1).into(),0,0).unwrap();}
            assert!(unrelated<16384,"a frame that reads only the roots eventually prunes the unrelated keys");
        }
        data.tiles.insert(key(1,0),tile());install(&mut document,target,data);
        let written=prepared(&document);written.carry(&frame);
        assert_eq!(roots(&written),roots(&prepared(&document)),"after pruned frames, a tile write re-plans the cell that reads it");
    }

    #[test]
    fn a_prune_reports_one_bounding_region_per_level_whatever_it_drops() {
        let (document,target)=document();
        let other=Arc::new(graph::Expression::Opacity {input:source(target),opacity:0.5f32.to_bits()});
        let read=|frame:&Prepared,keys:std::ops::Range<u32>|for x in keys {frame.expected(&other,PixelRect::new(x,0,x+1,1).into(),0,0).unwrap();};
        let first=prepared(&document);read(&first,0..5000);
        let second=prepared(&document);second.carry(&first).unwrap();read(&second,5000..15300);
        let held=cached_len(&second);let third=prepared(&document);let regions=third.carry(&second).unwrap();
        assert!(cached_len(&third)<held,"the keys the last frame did not read are pruned");
        let levels=regions.iter().map(|(level,_)|*level).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(regions.len(),levels.len(),"a carry reports one bounding region per level, not one per pruned key");
    }

    pub(in crate::scene::scale) fn assert_authored_versions_are_exact(frame:&Prepared) {
        let fresh=Prepared::from_snapshot(frame.snapshot.clone());
        let held=frame.authored.lock().unwrap().keys().cloned().collect::<Vec<_>>();
        for node in held {
            let [carried,evaluated]=[frame,&fresh].map(|frame|frame.authored_version(&node.0).ok());
            assert!(match (&carried,&evaluated) {(Some(carried),Some(evaluated))=>carried.matches(evaluated)==Some(true),(None,None)=>true,_=>false},
                "a held authored version names the content a fresh evaluation names: {carried:?} against {evaluated:?}");
        }
    }

    #[test]
    fn a_carry_keeps_the_authored_versions_of_nodes_that_read_no_changed_target() {
        let mut artwork=Artwork::new([1024,512]).unwrap();
        let (_,a)=crate::test_support::add_paint(&mut artwork,"A",[1024,512]);let (_,b)=crate::test_support::add_paint(&mut artwork,"B",[1024,512]);
        let mut document=Document::from_artwork(artwork).unwrap();
        let tiles=|x|{let mut data=RasterData::default();data.tiles.insert(TileKey {plane:RasterPlane::Color,coordinate:[x,0]},tile());data};
        install(&mut document,a,tiles(0));install(&mut document,b,tiles(1));
        let [source_a,source_b]=[a,b].map(source);
        let faded=Arc::new(graph::Expression::Opacity {input:source_b.clone(),opacity:0.5f32.to_bits()});
        let root=Arc::new(graph::Expression::Combine {front:source_a.clone(),back:faded.clone(),blend:0,flags:0});
        let held=|frame:&Prepared,node:&graph::Node|frame.authored.lock().unwrap().contains_key(&Expression(node.clone()));
        let first=prepared(&document);let before=first.authored_revision(&root).unwrap();
        install(&mut document,a,tiles(2));
        let second=prepared(&document);second.carry(&first).unwrap();
        assert!(held(&second,&source_b) && held(&second,&faded),"nodes that read only unchanged targets keep their authored versions");
        assert!(!held(&second,&source_a) && !held(&second,&root),"nodes that read the changed target are evaluated again");
        assert_ne!(before,second.authored_revision(&root).unwrap(),"the root follows the changed target");
        assert_authored_versions_are_exact(&second);
        install(&mut document,b,tiles(3));
        let third=prepared(&document);third.carry(&second).unwrap();
        assert!(held(&third,&source_a) && !held(&third,&source_b) && !held(&third,&faded) && !held(&third,&root));
        third.authored_revision(&root).unwrap();assert_authored_versions_are_exact(&third);
    }

    #[test]
    fn repeated_root_lookups_use_held_expression_identity_without_revisiting_dependencies() {
        let (document,target)=document();let mut prepared=prepared(&document);let source=source(target);
        let mut root=source.clone();for _ in 0..28 {root=Arc::new(graph::Expression::Combine {front:root,back:source.clone(),blend:0,flags:0});}
        let before=version(&prepared,&root);let authored=prepared.authored_revision(&root).unwrap();let memo=prepared.memo.lock().unwrap().entries.len();let definitions=prepared.authored.lock().unwrap().len();
        Arc::get_mut(&mut prepared.snapshot).unwrap().rasters.clear();
        assert_eq!(before.matches(&version(&prepared,&root)),Some(true));assert_eq!(authored,prepared.authored_revision(&root).unwrap());
        assert_eq!(memo,prepared.memo.lock().unwrap().entries.len());assert_eq!(definitions,prepared.authored.lock().unwrap().len());
        assert!(matches!(prepared.expected(&root,PixelRect::new(256,0,512,256).into(),0,0),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
    }

    #[test]
    fn unresolved_shader_modules_are_an_explicit_definition_error() {
        let instance=layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("exposure").unwrap().program());let mut program=(*instance.program).clone();program.wgsl=layer_core::EffectShader::Modules(vec![Arc::from("missing_module")].into());
        assert!(matches!(effect_version(layer_core::EffectView::new(&program,&instance.values)),Err(GpuRasterError::Effect(_))));
    }

    fn preview_dab(x:f32)->Dab {Dab {center:layer_core::Point {x,y:32.},radii:[8.;2],rotation:[1.,0.],dilution: 0.0, motion:[0.;2],color_rgba_linear:[1.;4],flow:1.,hardness:1.,texture_sign:[1.;2],material:[0.;4],previous:[0.;4],contact:[0.;4],previous_contact:[0.;4],live:Default::default()}}
    fn declaration(document:&Document,batches:&[DabBatch],dabs:&[Dab],fill:Option<layer_render::FillPreview>)->PreviewDeclaration {contact_declaration(document,batches,dabs,fill,None)}
    fn contact_declaration(document:&Document,batches:&[DabBatch],dabs:&[Dab],fill:Option<layer_render::FillPreview>,stamps:Option<Arc<PreviewStamps>>)->PreviewDeclaration {
        PreviewDeclaration::from_scene(FramePacket {dab_batches:batches,dabs,..packet(document.scene(),document.composition().size)},IdMap::default(),IdMap::default(),PreviewQuality::default(),fill,stamps).unwrap().unwrap()
    }

    fn dry_preview_style() -> layer_render::DabStyle {
        layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil), layer_core::StrokeTool::Brush)
    }

    #[test]
    fn a_stamped_final_ticket_finishes_only_with_its_producers_bound_inputs() {
        let (document,target)=document();let style=dry_preview_style();
        let mut batch=dab_batch(target,style,layer_core::Rect::from_extent([64;2]));batch.kind=DabBatchKind::Preview;
        let stamps=Arc::new(PreviewStamps::default());
        let first=Arc::new(contact_declaration(&document,std::slice::from_ref(&batch),&[preview_dab(32.)],None,Some(stamps.clone())));
        assert!(first.accepts([0;2]),"the first stamped frame visits the page");
        let second=Arc::new(contact_declaration(&document,std::slice::from_ref(&batch),&[preview_dab(32.)],None,Some(stamps)));
        assert!(!second.accepts([0;2]),"the next stamped frame finds the page visited and gathers no proofs");
        let contents=raster::contents::Contents::new(Arc::new(RasterData::default()));
        let ticket=second.ticket(target,RasterPlane::Color,[0;2],PreviewStage::AfterBatch(0),contents.intent(TileKey {plane:RasterPlane::Color,coordinate:[0;2]})).unwrap();
        assert!(!second.finishes(&ticket,target,RasterPlane::Color,[0;2]),"a stamped page whose producer bound no inputs cannot finish");
    }

    #[test]
    fn producer_indices_distinguish_duplicate_batches_and_ignore_unrelated_damage_hints() {
        let (document,target)=document();let style=dry_preview_style();
        let mut first=dab_batch(target,style,layer_core::Rect::from_extent([64;2]));first.kind=DabBatchKind::Preview;
        let second=DabBatch {first_dab:1,damage:PixelRect::new(680,0,730,64).to_rect(),..first.clone()};let dabs=[preview_dab(32.),preview_dab(700.)];
        let program=declaration(&document,&[first.clone(),second],&dabs,None);
        let after=program.version(target,RasterPlane::Color,[0;2],PreviewStage::AfterBatch(0)).unwrap();
        assert_eq!(after.matches(&program.version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap()),Some(true));
        assert_eq!(after.matches(&program.version(target,RasterPlane::Color,[0;2],PreviewStage::BeforeBatch(0)).unwrap()),Some(false));
        let mut changed_hint=first.clone();changed_hint.damage=layer_core::Rect::from_extent([999;2]);
        assert_eq!(after.matches(&declaration(&document,&[changed_hint],&dabs[..1],None).version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap()),Some(true));
        let duplicate=declaration(&document,&[first.clone(),first.clone()],&dabs[..1],None);
        assert_eq!(duplicate.version(target,RasterPlane::Color,[0;2],PreviewStage::AfterBatch(0)).unwrap().matches(&duplicate.version(target,RasterPlane::Color,[0;2],PreviewStage::AfterBatch(1)).unwrap()),Some(false));
    }


    #[test]
    fn authored_preview_names_use_declared_history_and_never_gather_progress() {
        let (document,target)=document();let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let mut batch=dab_batch(target,style,layer_core::Rect::from_extent([64;2]));batch.kind=DabBatchKind::Preview;
        let program=declaration(&document,&[batch],&[preview_dab(32.)],None);
        assert!(matches!(program.authored_version(),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
        let histories=program.required_seed_inputs();assert!(!histories.is_empty());
        let initial:ContentVersion=layer_core::raster::ContentName::fresh().into();
        let seeds=histories.iter().map(|(plane,coordinate,pass)|PreviewSeed {plane:*plane,coordinate:*coordinate,pass:*pass,versions:vec![initial.clone()],committed:false}).collect();
        let held=program.clone().with_seed_inputs(seeds).unwrap();let authored=held.authored_version().unwrap();
        held.accepted.lock().unwrap().insert(AcceptedKey {plane:0,coordinate:[0;2],stage:PreviewStage::AfterBatch(0),pass:PreviewPass::Color},CapturedInputs {_proofs:Vec::new(),version:ContentVersion::derive(10,&[])});
        assert_eq!(authored.matches(&held.authored_version().unwrap()),Some(true));
        let mut different_quality=held.clone();different_quality.quality=PreviewQuality {level:3,contribution:true,requires_base:true,seeded:true};
        assert_eq!(authored.matches(&different_quality.authored_version().unwrap()),Some(true));
        let changed=program.with_seed_inputs(histories.iter().map(|(plane,coordinate,pass)|PreviewSeed {plane:*plane,coordinate:*coordinate,pass:*pass,versions:vec![ContentVersion::derive(11,&[])],committed:false}).collect()).unwrap();
        assert_eq!(authored.matches(&changed.authored_version().unwrap()),Some(false));
        assert!(matches!(held.seed_stage(RasterPlane::Color,[0;2],PreviewPass::Coverage),Some(PreviewStage::BeforeBatch(0))));
    }

    #[test]
    fn fill_uses_actual_operation_definition_and_coverage() {
        let (document,target)=document();let operation=layer_core::RasterOperation {placement:Default::default(),coverage:layer_core::CoverageSnapshot::reveal_all(layer_core::CoverageHandle::from_index(0),document.composition().size,[0;2]),
            kind:layer_core::RasterOperationKind::Fill {texture:Default::default(),color:[1.,0.,0.,1.],alpha_locked:false,edges:None,underfill:None}};
        let fill=layer_render::FillPreview {transaction:3,revision:7,target,operations:vec![operation]};let first=declaration(&document,&[],&[],Some(fill.clone()));
        let pixels=first.version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap();
        let mut ids=fill.clone();ids.transaction+=1;ids.revision+=1;
        assert_eq!(pixels.matches(&declaration(&document,&[],&[],Some(ids)).version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap()),Some(true));
        let mut coverage=fill.clone();coverage.operations[0].coverage.source.default_coverage=0.5;
        assert_eq!(pixels.matches(&declaration(&document,&[],&[],Some(coverage)).version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap()),Some(false));
        let mut colour=fill;if let layer_core::RasterOperationKind::Fill {color,..}=&mut colour.operations[0].kind {*color=[0.,1.,0.,1.];}
        assert_eq!(pixels.matches(&declaration(&document,&[],&[],Some(colour)).version(target,RasterPlane::Color,[0;2],PreviewStage::Final).unwrap()),Some(false));
    }

    #[test]
    fn missing_required_preview_capture_is_pending_and_never_a_weakened_authored_name() {
        let (document,target)=document();let mut style=layer_render::DabStyle::for_brush(&layer_core::BrushSnapshot::default(),layer_core::StrokeTool::Brush);style.execution=BrushExecution::Clone;style.retouch=Some(Default::default());
        let mut batch=dab_batch(target,style,layer_core::Rect::from_extent([64;2]));batch.kind=DabBatchKind::Preview;
        let program=declaration(&document,&[batch],&[preview_dab(32.)],None);
        assert!(matches!(program.authored_version(),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
        assert!(matches!(program.version(target,RasterPlane::Color,[0;2],PreviewStage::Final),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
        assert!(program.memo.lock().unwrap().is_empty());
        assert!(program.version(target,RasterPlane::Color,[0;2],PreviewStage::Seed).is_ok());
    }

    #[test]
    fn identical_preview_keeps_its_name_across_packet_offsets_and_camera_changes() {
        let (document,target)=document();
        let mut batch=dab_batch(target,dry_preview_style(),layer_core::Rect::from_extent([256;2]));
        batch.kind=DabBatchKind::Preview;
        let dab=Dab {center:Default::default(),radii:[1.;2],rotation:[1.,0.],dilution: 0.0, motion:[0.;2],color_rgba_linear:[1.;4],flow:1.,hardness:1.,
            texture_sign:[1.;2],material:[0.;4],previous:[0.;4],contact:[0.;4],previous_contact:[0.;4],live:Default::default()};
        let dabs=[dab;28];
        let frame=packet(document.scene(),document.composition().size);
        let first=Prepared::from_scene(FramePacket {dab_batches:std::slice::from_ref(&batch),dabs:&dabs[..1],..frame},Declared::default()).unwrap();let node=source(target);
        let before=version(&first,&node);let mut moved=frame;moved.view.document_to_surface[4]=111.;
        batch.first_dab=27;
        let second=Prepared::from_scene(FramePacket {dab_batches:std::slice::from_ref(&batch),dabs:&dabs,..moved},Declared::default()).unwrap();
        assert_eq!(before.matches(&version(&second,&node)),Some(true));
        let without=version(&prepared(&document),&node);assert_eq!(before.matches(&without),Some(false));
    }
    #[test]
    fn pending_preview_metadata_keeps_other_targets_ready_without_a_selected_fallback() {
        let (mut document,target)=document();
        let (_,ready)=crate::test_support::add_paint(&mut document.artwork,"Ready",[1024,512]);
        let SourceTarget::Paint(handle)=target else {unreachable!()};
        document.artwork.paint.get_mut(handle).unwrap().raster=RasterRevision::pending();
        let style=layer_render::DabStyle::for_brush(&layer_core::BrushSnapshot::default(),layer_core::StrokeTool::Brush);
        let mut batch=dab_batch(target,style,layer_core::Rect::from_extent([64;2]));batch.kind=DabBatchKind::Preview;
        let dab=preview_dab(32.);
        let packet=FramePacket {dab_batches:std::slice::from_ref(&batch),dabs:std::slice::from_ref(&dab),..packet(document.scene(),document.composition().size)};
        let frame=Prepared::from_scene(packet,Declared::default()).expect("pending metadata is target-local preparation data");
        assert!(frame.preview_for(target).is_none());
        assert!(matches!(frame.expected(&source(target),PixelRect::new(0,0,256,256).into(),0,0),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
        assert!(frame.expected(&source(ready),PixelRect::new(0,0,256,256).into(),0,0).is_ok());
        let invalid_batch=DabBatch {first_dab:1,..batch.clone()};
        let invalid=FramePacket {dab_batches:std::slice::from_ref(&invalid_batch),..packet};
        assert!(matches!(Prepared::from_scene(invalid,Declared::default()),Err(GpuRasterError::InvalidDabRange)));
    }

    #[test]
    fn selected_object_placement_is_independent_of_image_storage() {
        use layer_core::authored::Image;
        let (mut document,_)=document();
        let image=Image::new(layer_core::color::source::rgba8_source([8;2],|_,_|[10,20,30,255]));
        let handle=document.artwork.objects.insert(PortableId::random(),ImageObject::new(image)).unwrap();
        let owner=document.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(handle),"Object")).unwrap();
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.push(owner);
        document=Document::from_artwork(document.artwork.clone()).unwrap();
        let mut index=object_spatial::SpatialIndex::default();
        let node=Arc::new(graph::Expression::Objects {content:index.content(document.scene(),owner).unwrap(),preview:false});
        let before=prepared(&document);
        document.artwork.objects.get_mut(handle).unwrap().image=Image::new(layer_core::color::source::rgba8_source([8;2],|_,_|[90,80,70,255]));
        let after=prepared(&document);
        assert_eq!(before.selected_placement(&node,None).unwrap(),after.selected_placement(&node,None).unwrap());
        assert_eq!(version(&before,&node).matches(&version(&after,&node)),Some(false));
        assert_ne!(before.authored_revision(&node).unwrap(),after.authored_revision(&node).unwrap());
    }

    #[test]
    fn a_deleted_object_expression_is_a_mismatch_not_preparation_work() {
        use layer_core::authored::Image;
        let (mut document,_)=document();
        let image=Image::new(layer_core::color::source::rgba8_source([8;2],|_,_|[10,20,30,255]));
        let handle=document.artwork.objects.insert(PortableId::random(),ImageObject::new(image)).unwrap();
        let owner=document.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(handle),"Object")).unwrap();
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.push(owner);
        let mut index=object_spatial::SpatialIndex::default();
        let node=Arc::new(graph::Expression::Objects {content:index.content(document.scene(),owner).unwrap(),preview:false});
        let before=prepared(&document);
        assert!(before.authored_revision(&node).is_ok());
        assert!(before.expected(&node,PixelRect::new(0,0,256,256).into(),0,0).is_ok());
        document.artwork.stacks.get_mut(document.composition().result).unwrap().entries.retain(|entry|*entry!=owner);
        document.artwork.occurrences.remove(owner);document.artwork.objects.remove(handle);
        let after=prepared(&document);
        for result in [after.authored_revision(&node).map(|_|()),after.expected(&node,PixelRect::new(0,0,256,256).into(),0,0).map(|_|())] {
            let error=result.expect_err("a deleted expression cannot supply a current name");
            assert!(!error.is_preparation_pending(),"a deleted expression has no pending producer: {error:?}");
        }
    }

    #[test]
    fn preview_declaration_omits_targets_whose_contacts_miss_the_canvas() {
        let (document,target)=document();
        let dabs=[[-25.,0.],[0.,-25.]].map(|[x,y]|Dab {center:layer_core::Point {x,y},radii:[20.;2],..preview_dab(0.)});
        let style=layer_render::DabStyle {contact:None,..layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::DitherBlender),layer_core::StrokeTool::Brush)};
        let mut batch=dab_batch(target,style,dabs[0].bounds().union(dabs[1].bounds()));
        batch.kind=DabBatchKind::Preview;batch.stroke_end=false;batch.dab_count=2;
        let declared=PreviewDeclaration::from_scene(FramePacket {dab_batches:&[batch],dabs:&dabs,..packet(document.scene(),document.composition().size)},IdMap::default(),IdMap::default(),PreviewQuality::default(),None,None).unwrap();
        assert!(declared.is_none());
    }

    #[test]
    fn capture_region_version_keeps_unchanged_cut_outside_moved_destination() {
        let (document,target)=document();
        let selection=layer_core::Selection::polygon([[64.,64.],[192.,64.],[192.,192.],[64.,192.]]
            .map(|[x,y]|layer_core::Point {x,y}).to_vec()).unwrap();
        let versions=prepared(&document).versions(target).unwrap().clone();
        let make=|offset,keep_source| {
            let preview=layer_render::TransformTarget {
                target,selection:Some(selection.clone()),
                transform:layer_core::ImageTransform {
                    placement:layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(layer_core::Point {x:offset,y:0.})),
                    keep_source,..Default::default()
                },
            };
            Capture::new(document.scene().snapshot(),versions.clone(),preview,true,None)
        };
        let cut_cell=DocRect::from(PixelRect::new(0,0,256,256));
        let dest_cell=DocRect::from(PixelRect::new(256,0,512,256));
        let first=make(384.,false);
        let shifted=make(416.,false);
        let kept=make(416.,true);
        let returned=make(0.,false);
        assert_eq!(first.content(cut_cell,false,false).unwrap().matches(&shifted.content(cut_cell,false,false).unwrap()),Some(true));
        assert_eq!(first.content(dest_cell,false,false).unwrap().matches(&shifted.content(dest_cell,false,false).unwrap()),Some(false));
        assert_eq!(shifted.content(cut_cell,false,false).unwrap().matches(&kept.content(cut_cell,false,false).unwrap()),Some(false));
        assert_eq!(first.content(cut_cell,false,false).unwrap().matches(&returned.content(cut_cell,false,false).unwrap()),Some(false));
    }

    #[test]
    fn contact_continues_detects_raw_page_change_under_equal_stamp_overlay() {
        let (mut doc,target)=document();
        let key=TileKey {plane:RasterPlane::Color,coordinate:[0,0]};
        let mut data=RasterData::default();
        data.tiles.insert(key,tile());
        install(&mut doc,target,data.clone());
        let base_a=prepared(&doc);
        let raw_a=base_a.versions(target).unwrap().clone();
        let mut roots=crate::stamp::StampOverlaySignature::default();
        roots.committed.set([0,0],Some(layer_core::raster::ContentName::fresh()));
        let stamped_a=base_a.advanced(target,raw_a.clone(),None,Some(raster::contents::StampView::update(&raw_a,RasterPlane::Color,roots.clone(),None)));
        data.tiles.insert(key,tile());
        install(&mut doc,target,data);
        let raw_b=prepared(&doc).versions(target).unwrap().clone();
        let stamped_b=stamped_a.advanced(target,raw_b.clone(),None,Some(raster::contents::StampView::update(&raw_b,RasterPlane::Color,roots,stamped_a.stamp_view(target).as_ref())));
        let changed=stamped_b.contact_continues(&stamped_a,target).unwrap();
        assert!(changed.contains(&[0,0]),"underlying raw page change under equal stamp overlay must be reported: {changed:?}");
        let mut carried=stamped_b.carry(&stamped_a).unwrap();
        carried.sort_by_key(|(l,_)|*l);
        assert!(!stamped_b.snapshot.changed_targets(&stamped_a.snapshot).is_empty());
    }

    #[test]
    fn empty_leaf_keeps_root_keys_stable_and_changes_only_near_versions() {
        use super::super::tests::{document_at, paint_occurrence, set_root_entries};
        let extent = [1024, 256];
        let plan = display_mips::Plan::at(extent, 0);
        let cell_near = PixelRect::new(0, 0, 256, 256);
        let cell_halo = PixelRect::new(256, 0, 512, 256);
        let cell_far = PixelRect::new(768, 0, 1024, 256);

        for (label, blend, use_pivot) in [
            ("multiply", layer_core::LayerBlend::Multiply, false),
            ("normal-pivot", layer_core::LayerBlend::Normal, true),
        ] {
            let mut doc = document_at(extent);
            let backdrop_src = layer_core::color::source::rgba8_source(extent, |x, y| {
                [((x * 3) % 251) as u8, ((y * 5) % 241) as u8, 170, 255]
            });
            let backdrop = paint_occurrence(&mut doc, "Backdrop", Some(backdrop_src));
            let empty = paint_occurrence(&mut doc, "Empty", None);
            {
                let occ = doc.artwork.occurrences.get_mut(empty).unwrap();
                occ.blend = blend;
                occ.offset = [12, 0];
            }
            let target = doc.scene().source_target(empty).unwrap();
            let paper = *doc.scene().order().last().unwrap();
            if use_pivot {
                let above_src = layer_core::color::source::rgba8_source(extent, |x, y| {
                    [40, ((x + y) % 199) as u8, 120, 90]
                });
                let above = paint_occurrence(&mut doc, "Above", Some(above_src));
                set_root_entries(&mut doc, vec![above, empty, backdrop, paper]);
            } else {
                set_root_entries(&mut doc, vec![empty, backdrop, paper]);
            }

            let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            if use_pivot { r.pivot = Some(empty); }
            let mut sources = sources::Sources::default();
            let mut graph = graph::Graph::default();
            let blend_space = doc.composition().blend;
            let make_key = |expression: &graph::Node, cell: PixelRect| pages::Key {
                source: None,
                expression: expression.clone(),
                extent,
                color: r.document_color(),
                blend_space,
                level: 0,
                coordinate: [cell.min_x() / PAGE_SIZE, cell.min_y() / PAGE_SIZE],
                format: wgpu::TextureFormat::Rgba32Float,
            };
            let mut prepare_keys = |doc: &Document, frame: FramePacket<'_>| {
                sources.prepare(&r, frame, &[]);
                graph.prepare(&r, frame, &sources, plan, false).unwrap();
                let content = graph.content.clone().unwrap();
                let keys = [make_key(&content, cell_near), make_key(&content, cell_halo), make_key(&content, cell_far)];
                let has_parts = graph.parts.is_some();
                let _ = doc;
                (content, keys, has_parts)
            };

            let empty_frame = packet(doc.scene(), extent);
            let (content0, keys0, has_parts0) = prepare_keys(&doc, empty_frame);
            if use_pivot {
                assert!(has_parts0, "{label}: Normal pivot splits around stable empty leaf before ink");
            }
            let sig0 = prepared(&doc);
            let ver = |sig: &Prepared, expr: &graph::Node, cell: PixelRect| {
                sig.expected(expr, cell.into(), 0, 0).unwrap()
            };
            let v0_near = ver(&sig0, &content0, cell_near);
            let v0_halo = ver(&sig0, &content0, cell_halo);
            let v0_far = ver(&sig0, &content0, cell_far);

            let mut data = RasterData::default();
            data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile());
            install(&mut doc, target, data);
            let (content_tile, keys_tile, _) = prepare_keys(&doc, packet(doc.scene(), extent));
            assert!(keys_tile == keys0, "{label}: first stored tile keeps near/halo/far root keys stable");
            let sig_tile = prepared(&doc);
            assert_eq!(v0_near.matches(&ver(&sig_tile, &content_tile, cell_near)), Some(false), "{label}: stored tile changes near version");
            assert_eq!(v0_halo.matches(&ver(&sig_tile, &content_tile, cell_halo)), Some(false), "{label}: offset tile crossing into cell 1 changes halo version");
            assert_eq!(v0_far.matches(&ver(&sig_tile, &content_tile, cell_far)), Some(true), "{label}: stored tile keeps far version equal");

            install(&mut doc, target, RasterData::default());
            let base = prepared(&doc);
            let raw = base.versions(target).unwrap().clone();
            let mut committed_roots = crate::stamp::StampOverlaySignature::default();
            committed_roots.committed.set([0, 0], Some(layer_core::raster::ContentName::fresh()));
            let sig_committed = base.advanced(
                target,
                raw.clone(),
                None,
                Some(raster::contents::StampView::update(&raw, RasterPlane::Color, committed_roots.clone(), None)),
            );
            let (content_stamp, keys_stamp, _) = prepare_keys(&doc, packet(doc.scene(), extent));
            assert!(keys_stamp == keys0, "{label}: committed stamp keeps root keys stable");
            assert_eq!(v0_near.matches(&ver(&sig_committed, &content_stamp, cell_near)), Some(false), "{label}: committed stamp changes near version");
            assert_eq!(v0_halo.matches(&ver(&sig_committed, &content_stamp, cell_halo)), Some(false), "{label}: committed stamp changes halo version");
            assert_eq!(v0_far.matches(&ver(&sig_committed, &content_stamp, cell_far)), Some(true), "{label}: committed stamp keeps far version equal");

            let mut tip1_roots = committed_roots.clone();
            tip1_roots.tip_id = 1;
            tip1_roots.tip.set([0, 0], Some(layer_core::raster::ContentName::fresh()));
            let sig_tip1 = base.advanced(
                target,
                raw.clone(),
                None,
                Some(raster::contents::StampView::update(&raw, RasterPlane::Color, tip1_roots, sig_committed.stamp_view(target).as_ref())),
            );
            let mut tip2_roots = committed_roots;
            tip2_roots.tip_id = 2;
            tip2_roots.tip.set([0, 0], Some(layer_core::raster::ContentName::fresh()));
            let sig_tip2 = base.advanced(
                target,
                raw.clone(),
                None,
                Some(raster::contents::StampView::update(&raw, RasterPlane::Color, tip2_roots, sig_tip1.stamp_view(target).as_ref())),
            );
            let v_tip1_near = ver(&sig_tip1, &content_stamp, cell_near);
            let v_tip1_halo = ver(&sig_tip1, &content_stamp, cell_halo);
            let v_tip1_far = ver(&sig_tip1, &content_stamp, cell_far);
            assert_eq!(v_tip1_near.matches(&ver(&sig_tip2, &content_stamp, cell_near)), Some(false), "{label}: tip replacement changes near version");
            assert_eq!(v_tip1_halo.matches(&ver(&sig_tip2, &content_stamp, cell_halo)), Some(false), "{label}: tip replacement changes halo version");
            assert_eq!(v0_far.matches(&v_tip1_far), Some(true), "{label}: tip 1 keeps far version equal");
            assert_eq!(v0_far.matches(&ver(&sig_tip2, &content_stamp, cell_far)), Some(true), "{label}: tip 2 keeps far version equal");

            let mut batch = dab_batch(target, dry_preview_style(), layer_core::Rect::from_extent([64; 2]));
            batch.kind = DabBatchKind::Preview;
            let dabs = [preview_dab(32.)];
            let preview_frame = FramePacket { dab_batches: std::slice::from_ref(&batch), dabs: &dabs, ..packet(doc.scene(), extent) };
            let (content_prev, keys_prev, _) = prepare_keys(&doc, preview_frame);
            assert!(keys_prev == keys0, "{label}: preview keeps root keys stable");
            let decl = Arc::new(declaration(&doc, std::slice::from_ref(&batch), &dabs, None));
            let sig_prev = base.advanced(target, raw.clone(), Some(decl), None);
            assert_eq!(v0_near.matches(&ver(&sig_prev, &content_prev, cell_near)), Some(false), "{label}: preview changes near version");
            assert_eq!(v0_halo.matches(&ver(&sig_prev, &content_prev, cell_halo)), Some(false), "{label}: preview changes halo version");
            assert_eq!(v0_far.matches(&ver(&sig_prev, &content_prev, cell_far)), Some(true), "{label}: preview keeps far version equal");

            let (content_cancel, keys_cancel, _) = prepare_keys(&doc, packet(doc.scene(), extent));
            assert!(keys_cancel == keys0, "{label}: cancel keeps root keys stable");
            let sig_cancel = sig_prev.advanced(target, raw, None, None);
            assert_eq!(v0_near.matches(&ver(&sig_cancel, &content_cancel, cell_near)), Some(true), "{label}: cancel restores near version");
            assert_eq!(v0_halo.matches(&ver(&sig_cancel, &content_cancel, cell_halo)), Some(true), "{label}: cancel restores halo version");
            assert_eq!(v0_far.matches(&ver(&sig_cancel, &content_cancel, cell_far)), Some(true), "{label}: cancel keeps far version");
        }
    }

}
