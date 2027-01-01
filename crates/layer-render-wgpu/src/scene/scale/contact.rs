use super::*;
use crate::IdMap;

pub(super) struct Contact {
    id:u64,
    stroke:layer_core::StrokeId,
    target:SourceTarget,
    plan:display_mips::Plan,
    source:SourceFrame,
    window:wgpu::Texture,
    root:graph::Node,
    tiled:bool,
    frame:Arc<SignatureFrame>,
    composed:crate::raster::contents::Versions,
    predicted:BTreeSet<[u32;2]>,
    previewed:BTreeSet<[u32;2]>,
    stamp_stroke:Option<layer_core::StrokeId>,
    stamp:Option<crate::raster::contents::StampView>,
    stamp_next:Option<crate::raster::contents::StampView>,
    stamp_reached:BTreeSet<[u32;2]>,
    ahead:BTreeSet<[u32;2]>,
    #[allow(clippy::type_complexity)]
    next:Option<(crate::raster::contents::Versions,BTreeSet<[u32;2]>,BTreeSet<[u32;2]>,BTreeSet<[u32;2]>)>,
    footprints:Vec<(PixelRect,Vec<usize>)>,
    tainted:crate::IdSet<usize>,
    guard:Guard,
    generation:std::sync::Mutex<[u64;3]>,
    exit:std::sync::OnceLock<Option<Arc<SignatureFrame>>>,
    preview_level:std::sync::OnceLock<u32>,
    cells:Vec<(PixelRect,crate::scene::sources::Inputs,graph::Node)>,
    inputs:crate::scene::sources::AcceptedInputs,
    pub(super) pages:IdMap<pages::Key,pages::Held>,
    pub(super) approximate_pages:crate::IdSet<pages::Key>,
    level:Option<u32>,
    stale:BTreeMap<[u32;2],PixelRect>,
    stamp_stale_slots:BTreeMap<[u32;2],u16>,
    written:IdMap<[u32;2],(pages::Key,PixelRect,submission::Submission)>,
    submissions:Vec<submission::Submission>,
    stamps:Arc<PreviewStamps>,
    reduced:BTreeSet<[u32;2]>,
    baselines:BTreeMap<[u32;2],Baseline>,
    drawn_directly:bool,
    reduced_from:BTreeMap<[u32;2],Vec<Description>>,
    tip:Option<PixelRect>,
    cell_reads:IdMap<[u32;2],Arc<[PixelRect]>>,
    owed:Vec<PixelRect>,
    refill:BTreeSet<[u32;2]>,
}
#[derive(Clone)]
pub(super) struct Witness {contact:u64,reads:Arc<[PixelRect]>,versions:crate::raster::contents::Versions,stamp:Option<Box<[layer_core::raster::ContentVersion]>>,predicted:bool,tip:Option<PixelRect>}

type Description=(crate::resident::Input,PixelRect);
enum Stroked {Tile(Vec<Description>),Over(crate::scene::sources::Ground),Level(PixelRect)}
struct Baseline {submission:submission::Submission,stroked:Stroked,reads:Vec<(usize,u64)>}
impl Baseline {
    fn changed(&self,now:&Stroked,region:PixelRect,stamped:PixelRect)->Option<PixelRect> {
        let within=|changed:PixelRect|changed.union(stamped).translated([region.min_x(),region.min_y()]);
        match (&self.stroked,now) {
            (Stroked::Tile(before),Stroked::Tile(now))=>changed_since(now,before).map(within),
            (Stroked::Over(before),Stroked::Over(now))=>(before==now).then(||within(PixelRect::EMPTY)),
            (Stroked::Level(rewritten),Stroked::Level(_))=>Some(*rewritten),
            _=>None,
        }
    }
}
#[derive(Clone,Copy)]
enum Patch {Tile,Level}
impl Patch {
    fn of(contact:&Contact,tiled:bool,frame:SourceFrame)->Option<Self> {
        if !tiled || contact.guard.watercolor.is_some() || !contact.drawn_directly {return None;}
        match contact.level {
            None=>(contact.plan.level==0 && (contact.stamp_stroke.is_none() || frame.origin()==[0;2])).then_some(Self::Tile),
            Some(level)=>(level as i32==contact.plan.level && frame.origin()==[0;2]).then_some(Self::Level),
        }
    }
    fn stroked(self,unit:&Unit,jobs:&[crate::scene::Job],target:SourceTarget,cell:[u32;2],texels:[u32;2])->Option<Stroked> {
        if !unit.pages.is_empty() || !whole_cell_composes(jobs,texels,target) {return None;}
        match self {
            Self::Tile=>unit.sources.ground(target,cell).map(Stroked::Over)
                .or_else(||unit.sources.sole_color(target,cell).filter(|witness|witness.live()).map(|witness|Stroked::Tile(descriptions(witness)))),
            Self::Level=>Some(Stroked::Level(PixelRect::EMPTY)),
        }
    }
}
fn drawn_directly(node:&graph::Node,tainted:&crate::IdSet<usize>)->bool {
    let mut pending=vec![node.as_ref()];
    while let Some(node)=pending.pop() {
        if !tainted.contains(&(std::ptr::from_ref(node) as *const () as usize)) {continue;}
        match node {
            graph::Expression::Source {..}=>{},
            graph::Expression::Opacity {input,..}=>pending.push(input),
            graph::Expression::Combine {front,back,flags,..} if flags&64==0=>pending.extend([back.as_ref(),front]),
            _=>return false,
        }
    }
    true
}
fn descriptions(witness:&crate::resident::Input)->Vec<Description> {
    let mut known=vec![(witness.clone(),PixelRect::EMPTY)];
    while known.len()<3 && let Some((page,outside))=known.last() && let Some((from,rect))=page.seed() {known.push((from,outside.union(rect)));}
    known
}
fn changed_since(now:&[Description],before:&[Description])->Option<PixelRect> {
    now.iter().find_map(|(page,rect)|before.iter().find_map(|(earlier,outside)|Some(page.changed_since(earlier)?.union(*rect).union(*outside))))
}
fn whole_cell_composes(jobs:&[crate::scene::Job],texels:[u32;2],target:SourceTarget)->bool {
    jobs.iter().all(|job|match job {
        crate::scene::Job::StampResolve(job)=>job.target==target,
        crate::scene::Job::Compose {values,..}=>[values[2],values[3]]==texels,
        crate::scene::Job::DecodedTile(_)=>true,
        _=>false,
    })
}
fn crop(jobs:&mut [crate::scene::Job],[x,y,width,height]:[u32;4]) {
    for job in jobs {match job {
        crate::scene::Job::Compose {values,..}=>{values[0]+=x;values[1]+=y;values[2]=width;values[3]=height;},
        crate::scene::Job::StampResolve(job)=>job.crop([x,y,width,height]),
        _=>{},
    }}
}

#[derive(Default)]
struct Declared {cells:Vec<(PixelRect,crate::scene::sources::Inputs,graph::Node)>,inputs:crate::scene::sources::AcceptedInputs,pages:IdMap<pages::Key,pages::Held>,approximate_pages:crate::IdSet<pages::Key>,level:Option<u32>,cell_reads:IdMap<[u32;2],Arc<[PixelRect]>>,
    waits:Vec<(PixelRect,Option<crate::residency::Blocked>)>,refill:BTreeSet<[u32;2]>}
#[derive(Default)]
struct Claimed {pages:Vec<(pages::Key,pages::Held)>,refill:BTreeSet<[u32;2]>,inputs:crate::scene::sources::AcceptedInputs}

#[derive(PartialEq)]
struct Guard {inspect_mask:Option<OccurrenceHandle>,clipping:[bool;2],blend_space:layer_core::BlendSpace,watercolor:Option<WatercolorLayerStyle>}
impl Guard {
    fn capture(r:&WgpuRasterizer,packet:FramePacket<'_>,target:SourceTarget,level:&std::sync::OnceLock<u32>)->Option<Self> {
        if r.preview_layers.len()>1 {return None;}
        if let Some(preview)=r.sole_preview_declaration() && (preview.target()!=target || preview.contact_outputs().is_none() || *level.get_or_init(||preview.level())!=preview.level()) {return None;}
        (r.transform_preview.is_none() && r.moving_layer.is_none() && r.vector_preview.is_none() && r.requested_motion().is_none() && r.fill_preview.is_none())
            .then(||Self {inspect_mask:packet.inspect_mask,clipping:r.clipping_preview,blend_space:packet.blend_space,watercolor:r.watercolor_style(target)})
    }
}
fn reads(node:&graph::Node,target:SourceTarget,tainted:&mut crate::IdSet<usize>)->bool {
    node.post_order(|node,inputs:&[bool]| {
        let read=matches!(node,graph::Expression::Source {id,..} if *id==target) || inputs.contains(&true);
        if read {tainted.insert(std::ptr::from_ref(node) as *const () as usize);}
        read
    })
}

pub(super) fn touches_any(area:PixelRect,tiles:&BTreeSet<[u32;2]>)->bool {touches_where(area,tiles,|tile|tiles.contains(&tile))}
pub(super) fn touches_where(area:PixelRect,tiles:&BTreeSet<[u32;2]>,holds:impl FnMut([u32;2])->bool)->bool {
    let span=|low:u32,high:u32|u64::from(high.div_ceil(PAGE_SIZE)-low/PAGE_SIZE);
    if span(area.min_x(),area.max_x())*span(area.min_y(),area.max_y())>tiles.len() as u64 {tiles.iter().any(|tile|!page_rect(*tile).intersect(area).is_empty())}
    else {page_coordinates(area).any(holds)}
}
fn phased_tiles(tile:[u32;2],phase:[u32;2])->impl Iterator<Item=[u32;2]> {page_coordinates(page_rect(tile).translated(phase))}
fn reductions<'a>(source:&'a sources::Source,r:&'a WgpuRasterizer,target:SourceTarget,level:u32,tiles:&'a BTreeSet<[u32;2]>)->impl Iterator<Item=(pages::Key,PixelRect,[u32;2])>+'a {
    let valid=PixelRect::full(source.valid_extent(level));
    tiles.iter().map(move |tile|(source.key(r,target,level,tile.map(|value|value>>level)),page_rect(*tile).intersect(valid),*tile)).filter(|(_,region,_)|!region.is_empty())
}
fn native_tiles(area:DocRect,phase:[u32;2],extent:[u32;2])->impl Iterator<Item=[u32;2]> {
    page_coordinates(area.translated(phase.map(|by|-i64::from(by))).in_frame(extent))
}
fn members(wet:bool,tiles:impl Iterator<Item=[u32;2]>)->BTreeSet<[u32;2]> {
    if wet {tiles.flat_map(crate::scene::watercolor_stencil).flatten().collect()}else {tiles.collect()}
}
fn swept(reach:DocRect,[dx,dy]:[f32;2],stride:u32)->impl Iterator<Item=DocRect> {
    let steps=(dx.abs().max(dy.abs())/stride as f32).ceil() as u32;
    (0..=steps).map(move|step|{let t=step as f32/steps.max(1) as f32;let by=[(dx*t).round() as i64,(dy*t).round() as i64];
        DocRect {min:[0,1].map(|axis|reach.min[axis].saturating_add(by[axis])),max:[0,1].map(|axis|reach.max[axis].saturating_add(by[axis]))}})
}
fn request_ahead(r:&mut WgpuRasterizer,scene:SceneView<'_>,frame:&Arc<SignatureFrame>,encoder:&mut submission::CommandEncoder,target:SourceTarget,phase:[u32;2],
    tiles:impl Iterator<Item=[u32;2]>,
) {
    let (wet,stamp,extent)=(frame.watercolor(target),r.stamp_active_stroke(target).is_some(),scene.target_extent(target));
    let read=members(wet,tiles);
    if read.is_empty() {return;}
    let declared=crate::scene::sources::declare(Default::default(),crate::scene::sources::Declaration::scene(frame.clone(),Some(encoder.submission())),|accepted| {
        for tile in read.into_iter().flat_map(|tile|native_tiles(page_rect(tile).into(),phase,extent)) {
            if stamp {accepted.native_color(r,scene,target,tile)?;}else {accepted.color(r,scene,target,tile)?;}
            if wet {accepted.scalar(r,scene,target,layer_core::raster::RasterPlane::WatercolorWetness,tile)?;}
        }
        Ok(())
    });
    if let Ok(stored)=declared {drop(stored.request(r,Class::Prefetch));}
}
fn local_reach(r: &WgpuRasterizer, packet: FramePacket<'_>, target: SourceTarget, phase: [u32; 2]) -> Vec<PixelRect> {
    let extent = packet.scene.target_extent(target);
    let mut out = Vec::new();
    let mut stamp_added = false;
    for batch in packet.dab_batches {
        if batch.target != target {
            continue;
        }
        if batch.style.uses_stamp_storage() {
            if !stamp_added {
                stamp_added = true;
                out.extend(r.stamp_frame_damage_regions(target).map(|rect| rect.translated(phase)));
            }
            continue;
        }
        let reach = crate::pixel_rect::pixel_rect(batch.damage, extent);
        if !reach.is_empty() {
            out.push(reach.translated(phase));
        }
    }
    out
}
fn painted(packet:FramePacket<'_>,extent:[u32;2],kinds:&[DabBatchKind])->PixelRect {
    packet.dab_batches.iter().filter(|batch|kinds.contains(&batch.kind)).map(|batch|DocRect::from(crate::batch_pixel_rect(batch,packet.scene.target_extent(batch.target)))
        .translated(packet.scene.target_offset(batch.target)).in_frame(extent)).fold(PixelRect::EMPTY,PixelRect::union)
}
fn pointwise_reach(packet:FramePacket<'_>,plan:display_mips::Plan,frame:&SignatureFrame,target:SourceTarget,drawn_directly:bool,kinds:&[DabBatchKind])->Option<PixelRect> {
    (plan.level==0 && drawn_directly && !frame.watercolor(target) && frame.preview_for(target).is_none_or(|preview|preview.level()==0)
        && packet.dab_batches.iter().all(|batch|crate::pointwise(&batch.style) && !(batch.stroke_end && batch.style.execution.heals())
            && (!batch.style.is_stamp() || crate::stamp::second_field(&batch.style, batch.target.is_coverage()).is_none())))
        .then(||painted(packet,plan.extent,kinds))
}
fn carries_damage(r:&WgpuRasterizer,target:SourceTarget)->bool {r.transform_damage.iter().any(|(id,_)|*id==target)}
fn draws_directly(root:&graph::Node,target:SourceTarget)->bool {let mut tainted=crate::IdSet::default();reads(root,target,&mut tainted);drawn_directly(root,&tainted)}
fn stroke(packet:FramePacket<'_>)->Option<(layer_core::StrokeId,SourceTarget)> {
    let first=packet.dab_batches.first()?;
    packet.dab_batches.iter().all(|batch|batch.stroke_id==first.stroke_id && batch.target==first.target
        && matches!(batch.kind,DabBatchKind::Preview|DabBatchKind::Persistent)).then_some((first.stroke_id,first.target))
}
fn holdable(packet:FramePacket<'_>,stroke:layer_core::StrokeId,target:SourceTarget)->bool {
    !packet.composite_all && !packet.reset_layers && packet.restore_rasters.is_empty()
        && packet.dab_batches.iter().all(|batch|batch.stroke_id==stroke && batch.target==target && matches!(batch.kind,DabBatchKind::Preview|DabBatchKind::Persistent))
}

impl Contact {
    fn phased(&self,tiles:&BTreeSet<[u32;2]>)->impl Iterator<Item=[u32;2]> {tiles.iter().flat_map(|tile|phased_tiles(*tile,self.source.phase))}
    fn reduced_tiles(&self,reach:impl Iterator<Item=[u32;2]>)->BTreeSet<[u32;2]> {
        let changed=self.next.iter().flat_map(|(_,changed,..)|self.phased(changed));
        members(self.frame.watercolor(self.target),reach.chain(changed).chain(self.stale.keys().copied()))
    }
    fn proves(&self,witness:Option<&Witness>)->Result<(),Option<PixelRect>> {
        use layer_core::raster::RasterPlane::{Color,WatercolorWetness};
        let witness=witness.filter(|witness|witness.contact==self.id).ok_or(None)?;
        let planes:&[layer_core::raster::RasterPlane]=if self.frame.watercolor(self.target) {&[Color,WatercolorWetness]}else {&[Color]};
        let rasters_unchanged=witness.reads.iter().all(|read|planes.iter().all(|plane|witness.versions.region(*plane,*read).matches(&self.composed.region(*plane,*read))==Some(true)));
        let stamp_unchanged=match (&self.stamp,&witness.stamp) {
            (None,None)=>true,
            (Some(view),Some(regions))=>regions.len()==witness.reads.len() && witness.reads.iter().zip(regions.iter())
                .all(|(read,version)|version.matches(&view.roots().committed.region_version(crate::raster::contents::page_bounds(*read)))==Some(true)),
            _=>false,
        };
        let unchanged=rasters_unchanged && stamp_unchanged;
        if unchanged && !witness.predicted {Ok(())}else {Err(witness.tip.filter(|_|unchanged))}
    }
}

impl Cache {
    fn tiled(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,scene:&Scene,root:&graph::Node)->bool {
        use_tiles(r,self.plan,packet,Some(scene)) && !(self.plan.level>0 && self.graph.fused_transform(r,root))
    }
    pub(crate) fn contact_id(&self)->Option<u64> {self.gesture.as_ref().map(|contact|contact.id)}
    pub(super) fn contact_target(&self)->Option<SourceTarget> {self.gesture.as_ref().map(|contact|contact.target)}
    #[cfg(test)]
    pub(super) fn contact_reader_edges(&self,region:PixelRect)->usize {
        let reached=self.reached_cells(region.into());
        self.gesture.as_ref().map_or(0,|contact|contact.footprints.iter().filter(|(_,cells)|cells.iter().any(|cell|reached.contains(cell))).count())
    }
    #[cfg(test)]
    pub(super) fn contact_declared_and_owed(&self)->Option<(Vec<PixelRect>,Vec<PixelRect>)> {
        self.gesture.as_ref().map(|contact|(contact.cells.iter().map(|(cell,..)|*cell).collect(),contact.owed.clone()))
    }
    #[cfg(test)]
    pub(super) fn contact_proves(&self,witness:Option<&Witness>)->bool {self.gesture.as_ref().is_some_and(|contact|contact.proves(witness).is_ok())}
    pub(super) fn contact_owes_frame(&self)->bool {self.gesture.as_ref().is_some_and(|contact|contact.exit.get().is_some() || !contact.owed.is_empty() || !contact.refill.is_empty())}
    pub(super) fn contact_is_live(&self)->bool {self.gesture.as_ref().is_some_and(|contact|contact.exit.get().is_none())}
    pub(super) fn stroke_scope(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,touched:&[PixelRect],from:Option<[f32;2]>)->Vec<PixelRect> {
        let (level,extent,bounds)=(self.plan.level,self.plan.extent,self.plan.bounds);let span=display_mips::cell_span(level);
        let near=|reach:DocRect|reach.expand(span).in_frame(extent).intersect(bounds);
        let back=|reach:DocRect|{
            let centre=[0,1].map(|axis|(reach.min[axis] as f32+reach.max[axis] as f32)*0.5);
            swept(reach,from.map_or([0.;2],|[x,y]|[x-centre[0],y-centre[1]]),span)
        };
        let coordinates:BTreeSet<[u32;2]>=dab_reach(r,packet).into_iter().flat_map(back).map(near).chain(touched.iter().map(|cell|cell.intersect(bounds)))
            .flat_map(|reach|pages::coordinates(reach,level)).collect();
        coordinates.into_iter().map(|coordinate|pages::bounds(coordinate,level,extent)).collect()
    }
    #[allow(clippy::too_many_arguments)]
    fn stroke_lead(&self,scene:&Scene,view:SceneView<'_>,target:SourceTarget,wet:bool,stamp:bool,scope:&[PixelRect],from:Option<[f32;2]>)->BTreeSet<[u32;2]> {
        let Some(source)=scene.scale_sources.entries.get(&target) else {return BTreeSet::new();};
        let mut heading=self.pointer.zip(from).map_or([0.;2],|(now,from)|[now[0]-from[0],now[1]-from[1]]);
        if stamp && !wet {
            let speed=heading[0].hypot(heading[1]);
            if speed>0. {let scale=(speed+PAGE_SIZE as f32)/speed;heading=[heading[0]*scale,heading[1]*scale];}
        }
        let placed=source_frame(Some(&scene.scale_sources),view,target);
        let tiles=source.damage.regions.iter().flat_map(|damage|swept((*damage).into(),heading,PAGE_SIZE))
            .flat_map(|damage|native_tiles(damage,source.phase,source.extent)).flat_map(|tile|phased_tiles(tile,source.phase));
        let mut lead=members(wet,tiles);
        lead.retain(|tile| {
            let area=placed.document(page_rect(*tile)).in_frame(self.plan.extent);
            scope.iter().any(|cell|!cell.intersect(area).is_empty())
        });
        lead
    }
    pub(super) fn dab_cells(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->Vec<PixelRect> {
        if stroke(packet).is_none() {return Vec::new();}
        let (level,extent,bounds)=(self.plan.level,self.plan.extent,self.plan.bounds);
        dab_reach(r,packet).into_iter().flat_map(|reach|pages::coordinates(reach.in_frame(extent).intersect(bounds),level)).collect::<BTreeSet<_>>()
            .into_iter().map(|coordinate|pages::bounds(coordinate,level,extent)).collect()
    }
    fn stroked_cells(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,target:SourceTarget,within:&[PixelRect])->Vec<PixelRect> {
        let tiles=local_reach(r,packet,target,[0;2]).into_iter().flat_map(page_coordinates).map(page_rect).collect::<Vec<_>>();
        let (reads,level)=(self.cell_reads(target,within),self.plan.level);
        let mut cells=self.dab_cells(r,packet);
        let read=within.iter().flat_map(|region|pages::coordinates(*region,level)).filter(|coordinate|reads.get(coordinate)
            .is_some_and(|reads|reads.iter().any(|read|tiles.iter().any(|tile|!tile.intersect(*read).is_empty()))))
            .map(|coordinate|pages::bounds(coordinate,level,self.plan.extent)).filter(|cell|!cells.contains(cell)).collect::<Vec<_>>();
        cells.extend(read);
        cells
    }
    pub(super) fn contact_composes(&self)->Vec<PixelRect> {
        let Some(contact)=self.gesture.as_ref() else {return Vec::new();};
        self.contact_cells().into_iter().filter(|region|contact.cells.iter().any(|(cell,..)|cell==region)).collect()
    }
    pub(super) fn contact_reads(&self,node:&graph::Node)->bool {
        self.gesture.as_ref().is_some_and(|contact|contact.tainted.contains(&(Arc::as_ptr(node) as *const () as usize)))
    }
    pub(super) fn contact_borrows_display(&self,node:&graph::Node)->bool {
        self.gesture.as_ref().is_some_and(|contact|!contact.approximate_pages.is_empty()
            && node.descendants().any(|node|matches!(node,graph::Expression::Source {id,..} if contact.approximate_pages.iter().any(|key|key.source==Some(*id)))))
    }
    pub(in crate::scene) fn holds_contact_frame(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->bool {
        let Some(contact)=self.gesture.as_ref().filter(|contact|contact.exit.get().is_none()) else {return false;};
        if self.ends_contact(packet) || !self.contact_holds(r,packet)
            || Guard::capture(r,packet,contact.target,&contact.preview_level).as_ref()!=Some(&contact.guard)
            || r.stamp_active_stroke(contact.target)!=contact.stamp_stroke {return false;}
        let adopted=if contact.frame.holds_scene(packet.scene) {None}
            else {let Some(next)=contact.frame.adoptable_scene(r,packet) else {return false;};Some(next)};
        let Some(now)=r.raster_generation(contact.target) else {return false;};
        let mut base=contact.generation.lock().unwrap();
        let delta=|index:usize|now[index].checked_sub(base[index]);
        if delta(2).is_none() || delta(0)!=delta(2) || delta(1)!=delta(2) {return false;}
        if let Some(next)=adopted && !contact.frame.install_adopted_scene(next) {return false;}
        *base=now;true
    }
    pub(super) fn end_held_frame(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->Result<(),GpuRasterError> {
        if self.gesture.as_ref().is_none_or(|contact|contact.exit.get().is_some()) {return Ok(());}
        self.exit_contact();
        let previous=self.pages.lock().unwrap().expected().cloned();
        self.pages.lock().unwrap().set_expected(SignatureFrame::prepare_from(r,packet,previous.as_deref())?);
        Ok(())
    }
    pub(in crate::scene) fn exit_contact(&self) {
        let Some(contact)=self.gesture.as_ref().filter(|contact|contact.exit.get().is_none()) else {return;};
        let kept=!contact.submissions.iter().chain(contact.written.values().map(|(_,_,submission)|submission)).any(submission::Submission::discarded);
        let stamp=contact.stamp.as_ref().map(crate::raster::contents::StampView::without_tip).filter(|view|!view.roots().is_empty());
        let frame=kept.then(||Arc::new(contact.frame.composed(contact.target,contact.composed.clone(),stamp)));
        if let Some(frame)=&frame {
            self.pages.lock().unwrap().set_expected(frame.clone());
            self.key_contact_cells(frame,&|witness|contact.proves(witness));
        }
        drop(contact.exit.set(frame));
    }
    fn contact_unsubmitted(&self) -> bool {
        self.gesture.as_ref().is_some_and(|c| c.submissions.iter().any(|s| s.pending() && !s.submitted()))
    }
    pub(super) fn has_unsubmitted_contact(&self) -> bool {
        self.contact_unsubmitted()
            || [&self.overview, &self.retired, &self.previous, &self.neighbour].into_iter().flatten().any(|level| level.has_unsubmitted_contact())
    }
    pub(super) fn release_contact_holds(&mut self, release_pages: bool, sources: &crate::scene::sources::DecodedTiles, device: &crate::PipelineDevice, queue: &wgpu::Queue) -> bool {
        if self.gesture.is_none() || self.contact_unsubmitted() { return false; }
        self.exit_contact();
        let taken = release_pages.then(|| self.gesture.take()).flatten();
        let active = taken.as_ref().or(self.gesture.as_ref()).unwrap().submissions.iter().any(|s| s.submitted() && s.pending());
        let (inputs, pages) = match taken {
            Some(c) => { if !matches!(c.exit.get(), Some(Some(_))) { self.requeue_keyless_cells(); } (c.inputs, c.pages) }
            None => (std::mem::take(&mut self.gesture.as_mut().unwrap().inputs), Default::default()),
        };
        let mut released = inputs.release(sources, device, queue, active);
        if !pages.is_empty() {
            released = true;
            if active {
                let (pins, hold) = (pages.into_values().map(pages::Held::into_pin).collect::<Vec<_>>(), sources.heap().retire());
                device.on_queue_done(queue, move || { drop(pins); drop(hold); });
            }
        }
        released
    }
    pub(crate) fn release_ending_stamp_contact_inputs(&mut self, packet: FramePacket<'_>, sources: &crate::scene::sources::DecodedTiles, device: &crate::PipelineDevice, queue: &wgpu::Queue) {
        if self.gesture.as_ref().is_some_and(|c| c.stamp_stroke.is_some()
            && packet.dab_batches.iter().any(|b| b.kind == DabBatchKind::Persistent && crate::uses_stamp_storage_batch(b) && b.stroke_end && b.stroke_id == c.stroke && b.target == c.target)) {
            self.release_contact_holds(false, sources, device, queue);
        }
    }
    pub(crate) fn contact_stamps(&self,packet:FramePacket<'_>)->Option<Arc<PreviewStamps>> {
        let contact=self.gesture.as_ref()?;
        holdable(packet,contact.stroke,contact.target).then(||contact.stamps.clone())
    }
    pub(in crate::scene) fn contact_holds(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->bool {
        let Some(contact)=self.gesture.as_ref() else {return false;};
        let tier=self.pages.lock().unwrap().tier();
        holdable(packet,contact.stroke,contact.target) && r.transform_preview.is_none()
            && self.plan==contact.plan && self.pixels.root().map(|image|&image.texture)==Some(&contact.window) && tier.used()<=tier.limit()
            && !contact.submissions.iter().any(submission::Submission::discarded)
    }
    pub(in crate::scene) fn stroke_bound(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,frame:&SignatureFrame,previous:&SignatureFrame)->Option<PixelRect> {
        let ((_,target),root)=stroke(packet).zip(self.graph.root.as_ref())?;
        (!carries_damage(r,target) && previous.preview_for(target).is_none() && frame.contact_continues(previous,target).is_some())
            .then(||pointwise_reach(packet,self.plan,frame,target,draws_directly(root,target),&[DabBatchKind::Persistent,DabBatchKind::Preview])).flatten()
    }
    pub(super) fn ends_contact(&self,packet:FramePacket<'_>)->bool {
        self.gesture.as_ref().is_some_and(|contact|packet.dab_batches.iter().any(|batch|batch.stroke_end && batch.stroke_id==contact.stroke))
    }
    pub(super) fn stroke_only(&mut self,r:&WgpuRasterizer,packet:FramePacket<'_>)->bool {
        let frame=self.pages.lock().unwrap().expected().cloned();
        let previous=std::mem::replace(&mut self.stroked,frame.clone());
        self.follows_stroke&=!r.stamp.has_hidden_display();
        let finishing=||r.stamp.merging_target().filter(|_|self.follows_stroke && packet.dab_batches.is_empty());
        self.gesture.is_some() || stroke(packet).map(|(_,target)|target).or_else(finishing).zip(previous.zip(frame))
            .is_some_and(|(target,(previous,frame))|frame.contact_continues(&previous,target).is_some())
    }
    pub(super) fn edit_cells(&self,packet:FramePacket<'_>,budget:&WorkBudget)->Vec<PixelRect> {
        if !packet.dab_batches.is_empty() || budget.motion || !self.pivot_edited() {Vec::new()}else {self.wanted_cells(self.plan.bounds,packet.view)}
    }
    pub(super) fn prepare_edit_sources(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,budget:&mut WorkBudget,
        allowance:crate::frame_demand::Allowance,
    )->Result<sources::Prepared,GpuRasterError> {
        let mut prepared=sources::Prepared::default();
        let (Some([x,y]),Some(root))=(self.pointer,self.graph.root.clone()) else {return Ok(prepared);};
        let span=display_mips::cell_span(self.plan.level) as f32;
        let near=PixelRect::new((x-span).max(0.) as u32,(y-span).max(0.) as u32,(x+span).max(0.) as u32+1,(y+span).max(0.) as u32+1).intersect(self.plan.bounds);
        let tiled=self.tiled(r,packet,scene,&root);
        let inside:BTreeSet<SourceTarget>=self.pivot_half_nodes().into_iter().flatten().flat_map(|node|node.reads().0).collect();
        for coordinate in pages::coordinates(near,self.plan.level) {
            let cell=pages::bounds(coordinate,self.plan.level,self.plan.extent);
            if self.pivot_missing(cell) {continue;}
            for (id,request) in self.region_sources_in(scene,r,packet,cell,tiled,true) {
                if budget.source_pages(Class::Refinement)==0 || prepared.refusal.is_some() {return Ok(prepared);}
                if inside.contains(&id) || self.source_ready(scene,r,id,&request) {continue;}
                prepared=prepared.or(self.prepare_source(scene,r,packet,encoder,id,request,Class::Refinement,allowance,budget)?);
            }
        }
        Ok(prepared)
    }
    pub(super) fn begin_contact(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,retained:u64,budget:&mut WorkBudget)
        ->Result<(),GpuRasterError> {
        let Some((stroke,target))=stroke(packet).filter(|(stroke,target)|holdable(packet,*stroke,*target) && !target.is_coverage() && !packet.dab_batches.iter().any(|batch|batch.stroke_end)) else {return Ok(());};
        let Some(root)=self.graph.root.clone() else {return Ok(());};
        let tier=self.pages.lock().unwrap().tier();
        let scope=self.stroke_scope(r,packet,&[],None);
        if scope.is_empty() || tier.used()>tier.limit() || r.transform_preview.is_some() || r.moving_layer.is_some() || refinement::objects_or_vectors(packet.scene)
            || super::cell_plan::Footprint::captures(&root,packet.scene,self.plan.level,self.detail_or(super::cell_plan::Detail::Gesture))
            || packet.scene.order().iter().any(|handle|packet.scene.effect(*handle).is_some_and(|effect|effect.animated())) {return Ok(());}
        let (Some(window),Some(frame))=(self.pixels.root().map(|image|image.texture.clone()),self.pages.lock().unwrap().expected().cloned()) else {return Ok(());};
        let preview_level=std::sync::OnceLock::new();
        let (Some(guard),Some(composed),Some(generation))=(Guard::capture(r,packet,target,&preview_level),frame.target_versions(target),r.raster_generation(target)) else {return Ok(());};
        let stamp_stroke=r.stamp_active_stroke(target).filter(|&id|id==stroke);
        if packet.dab_batches.iter().any(crate::uses_stamp_storage_batch) && stamp_stroke.is_none() {return Ok(());}
        let stamp=stamp_stroke.map(|_| {
            let roots=r.stamp_overlay_signature(target).unwrap_or_default();
            let prior=frame.stamp_view(target);
            crate::raster::contents::StampView::update(&composed,layer_core::raster::RasterPlane::Color,roots,prior.as_ref())
        });
        let tiled=self.tiled(r,packet,scene,&root);
        let plan=self.plan;
        let mut tainted=crate::IdSet::default();reads(&root,target,&mut tainted);
        if let Some(content)=&self.graph.content {reads(content,target,&mut tainted);}
        let drawn_directly=drawn_directly(&root,&tainted);
        let required=self.stroked_cells(r,packet,target,if drawn_directly {&scope}else {std::slice::from_ref(&plan.bounds)});
        let ahead=self.stroke_lead(scene,packet.scene,target,frame.watercolor(target),stamp_stroke.is_some(),&scope,None);
        let ready=scope.iter().filter(|cell|required.contains(cell) || !self.holes(**cell)).chain(required.iter().filter(|cell|!scope.contains(cell))).copied().collect::<Vec<_>>();
        let source=source_frame(Some(&scene.scale_sources),packet.scene,target);
        let previewed=r.preview_input_tiles(target);
        let mut stale=previewed.iter().flat_map(|tile|phased_tiles(*tile,source.phase)).map(|tile|(tile,page_rect(tile))).collect::<BTreeMap<_,_>>();
        let mut stamp_reached=BTreeSet::new();
        if let Some(view)=&stamp {
            for region in scene.scale_sources.entries.get(&target).into_iter().flat_map(|source|&source.damage.regions) {
                for tile in page_coordinates(*region) {
                    let rect=stale.entry(tile).or_insert(PixelRect::EMPTY);
                    *rect=rect.union(region.intersect(page_rect(tile)));
                }
            }
            crate::raster::contents::empty_tree().changes(&view.roots().tip,|tile| {
                stamp_reached.insert(tile);
                for phased in phased_tiles(tile,source.phase) {stale.entry(phased).or_insert_with(||page_rect(phased));}
            });
        }
        let stamp_stale_slots=stale.keys().map(|&tile|(tile,0xffffu16)).collect::<BTreeMap<_,_>>();
        let mut reduced=members(frame.watercolor(target),local_reach(r,packet,target,source.phase).into_iter().flat_map(page_coordinates).chain(stale.keys().copied()));
        let Some(Declared {cells,inputs,pages,approximate_pages,level,cell_reads,waits,refill})=self.declare_contact(scene,r,packet,encoder,retained,budget,&frame,&root,target,tiled,None,ready,&|cell|required.contains(&cell).then_some(Class::Authored),&reduced)? else {return Ok(());};
        reduced.extend(&refill);
        let owed=required.into_iter().filter(|region|!cells.iter().any(|(cell,..)|cell==region)).collect::<Vec<_>>();
        self.await_cells(scene,r,waits,&|cell|owed.contains(&cell));
        request_ahead(r,packet.scene,&frame,encoder,target,source.phase,ahead.iter().copied());
        let footprints=frame.reader_regions(target,self.plan.level).into_iter().map(|(local,regions)|(local,regions.into_iter().flat_map(|region|self.reached_cells(region)).collect())).collect();
        let predicted=frame.preview_for(target).and_then(|preview|preview.contact_outputs().map(Iterator::collect)).unwrap_or_default();
        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
        self.hold_current(&frame);
        let tip=pointwise_reach(packet,plan,&frame,target,drawn_directly,&[DabBatchKind::Preview]);
        self.gesture=Some(Contact {id:NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed),stroke,target,plan:self.plan,source,window,root,tiled,frame,composed,predicted,
            previewed,stamp_stroke,stamp,stamp_next:None,stamp_reached,next:None,
            ahead,
            footprints,tainted,guard,generation:std::sync::Mutex::new(generation),exit:std::sync::OnceLock::new(),preview_level,cells,inputs,pages,approximate_pages,level,
            stale,stamp_stale_slots,written:IdMap::default(),submissions:Vec::new(),stamps:Arc::default(),reduced:if level.is_some() {reduced}else {BTreeSet::new()},
            baselines:BTreeMap::new(),drawn_directly,reduced_from:BTreeMap::new(),tip,cell_reads,owed,refill});
        Ok(())
    }
    #[expect(clippy::too_many_arguments,reason="A contact grows with the frame's scene, encoding and budget into the cells its stroke reaches")]
    pub(super) fn grow_contact(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,retained:u64,budget:&mut WorkBudget,
        reached:&[PixelRect],from:Option<[f32;2]>,
    )->Result<bool,GpuRasterError> {
        let Some(contact)=self.gesture.as_ref() else {return Ok(false);};
        let (root,target,tiled,level)=(contact.root.clone(),contact.target,contact.tiled,contact.level);
        let Some(current)=contact.next.as_ref().map(|(current,..)|current.clone()) else {return Ok(true);};
        let contact=self.gesture.as_mut().expect("live contact");
        let left=contact.stamp_reached.extract_if(..,|tile|!r.stamp_overlay_touches(target,*tile)).collect::<Vec<_>>();
        for (_,declared,_) in &mut contact.cells {for tile in &left {declared.need_exact(target,*tile);}}
        let native=left.into_iter().filter(|tile|contact.inputs.reads_natively(target,*tile)).collect::<Vec<_>>();
        if !native.is_empty() {
            let declared=crate::scene::sources::declare(Default::default(),crate::scene::sources::Declaration::current(None),
                |accepted|native.iter().try_for_each(|tile|accepted.exact_color(r,packet.scene,target,*tile).map(drop)));
            let Ok(exact)=declared.and_then(|declared|declared.accept_query(r,Some(scene),Class::Visible,crate::frame_demand::Allowance::Fresh)) else {return Ok(false);};
            contact.inputs.adopt(exact,encoder)?;
        }
        let contact=self.gesture.as_ref().expect("live contact");
        let stamp=contact.stamp_next.clone().or_else(||contact.stamp.clone()).filter(|view|!view.roots().is_empty());
        let frame=Arc::new(contact.frame.advanced(target,current,r.preview_declaration(target).cloned(),stamp));
        let known=contact.cells.iter().map(|(cell,..)|*cell).collect::<Vec<_>>();
        let mut owed=contact.owed.clone();
        for cell in reached.iter().copied().chain(self.dab_cells(r,packet)) {if !known.contains(&cell) && !owed.contains(&cell) {owed.push(cell);}}
        let tiles=contact.reduced_tiles(local_reach(r,packet,target,contact.source.phase).into_iter().flat_map(page_coordinates))
            .into_iter().filter(|tile|!contact.reduced.contains(tile)).collect::<BTreeSet<_>>();
        let scope=self.stroke_scope(r,packet,reached,from);
        let mut ahead=self.stroke_lead(scene,packet.scene,target,frame.watercolor(target),contact.stamp_stroke.is_some(),&scope,from);
        ahead.extend(&tiles);
        ahead.retain(|tile|!contact.ahead.contains(tile));
        request_ahead(r,packet.scene,&frame,encoder,target,contact.source.phase,ahead.iter().copied());
        self.gesture.as_mut().expect("live contact").ahead.extend(ahead);
        let view=work_view(packet,0);
        let mut cells=Vec::new();
        for cell in owed.iter().chain(&scope) {if !known.contains(cell) && !cells.contains(cell) && (owed.contains(cell) || !self.holes(*cell)) {cells.push(*cell);}}
        let cursor=self.stale_cells().into_iter().filter(|cell|!known.contains(cell) && !cells.contains(cell) && !self.refused(r,*cell)).min_by_key(|cell|centre_distance(view,*cell));
        cells.extend(cursor);
        let declared=if cells.is_empty() && tiles.is_empty() {Some(Declared::default())}
            else {self.declare_contact(scene,r,packet,encoder,retained,budget,&frame,&root,target,tiled,level,cells,&|cell|Some(if owed.contains(&cell) {Class::Authored}else {Class::Visible}),&tiles)?};
        let Some(Declared {cells,inputs,pages:held,approximate_pages,level,cell_reads,waits,refill})=declared else {return Ok(false);};
        self.await_cells(scene,r,waits,&|cell|owed.contains(&cell) || cursor==Some(cell));
        let readers=cell_reads.iter().flat_map(|(cell,reads)| {
            let reached=self.reached_cells(pages::bounds(*cell,self.plan.level,self.plan.extent).into());
            reads.iter().map(move|read|(*read,reached.clone()))
        }).collect::<Vec<_>>();
        let contact=self.gesture.as_mut().expect("live contact");
        let newly_stale:Vec<usize>=if contact.stamp_stroke.is_some() {
            contact.next.as_ref().map_or_else(Vec::new,|(_,changed,..)| {
                readers.iter().filter(|(local,_)|touches_any(*local,changed))
                    .flat_map(|(_,indices)|indices.iter().copied()).collect()
            })
        }else {Vec::new()};
        contact.cells.extend(cells);contact.cell_reads.extend(cell_reads);contact.footprints.extend(readers);
        if level.is_some() {contact.level=level;contact.reduced.extend(tiles);}
        contact.reduced.extend(&refill);contact.refill.extend(refill);
        contact.inputs.adopt(inputs,encoder)?;
        for (key,page) in held {contact.pages.entry(key).or_insert(page);}
        contact.approximate_pages.extend(approximate_pages);
        owed.retain(|cell|!contact.cells.iter().any(|(declared,..)|declared==cell));
        contact.owed=owed;
        if !newly_stale.is_empty() {self.invalidate_cells(newly_stale,None);}
        Ok(true)
    }
    fn await_cells(&self,scene:&Scene,r:&WgpuRasterizer,waits:Vec<(PixelRect,Option<crate::residency::Blocked>)>,owed:&dyn Fn(PixelRect)->bool) {
        let declarations=self.declarations();
        for (cell,refusal) in waits.into_iter().filter(|(cell,_)|owed(*cell)) {
            match refusal {Some(refusal)=>self.refuse(cell,&refusal,crate::frame_demand::Allowance::Fresh),None=>self.block(cell,waiting_on(scene,r,declarations,&GpuRasterError::NotReady))}
        }
    }
    pub(super) fn lane_cells(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->Vec<PixelRect> {
        self.dab_cells(r,packet).into_iter().filter(|cell|self.pivot_missing(*cell)).collect()
    }
    #[expect(clippy::too_many_arguments,reason="A contact declares its cells with the frame's scene, encoding and budget, around the pages it already holds")]
    fn declare_contact(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,retained:u64,budget:&mut WorkBudget,
        frame:&Arc<SignatureFrame>,root:&graph::Node,target:SourceTarget,tiled:bool,level:Option<u32>,cells:Vec<PixelRect>,prepare:&dyn Fn(PixelRect)->Option<Class>,tiles:&BTreeSet<[u32;2]>,
    )->Result<Option<Declared>,GpuRasterError> {
        let wet=frame.watercolor(target);
        let (mut ready,mut requests,mut waits,mut claimed)=(Vec::new(),Vec::<(SourceTarget,SourceRequest)>::new(),Vec::new(),Vec::new());
        let (mut pages,mut refill)=(IdMap::default(),BTreeSet::new());
        for cell in cells {
            let (mut wanted,class)=(self.region_sources(scene,r,packet,cell,tiled),prepare(cell));
            let mut claims=Vec::<(pages::Key,PixelRect,u32)>::new();
            for request in wanted.iter().filter(|(id,request)|*id==target && request.plan.level>0).map(|(_,request)|request) {
                let (source,level)=(&scene.scale_sources.entries[&target],request.plan.level as u32);
                for coordinate in request.required.regions.iter().flat_map(|area|pages::coordinates(*area,request.plan.level)) {
                    let key=source.key(r,target,level,coordinate);let valid=key.plan().bounds.intersect(PixelRect::full(key.extent));
                    if self.gesture.as_ref().is_some_and(|contact|contact.pages.contains_key(&key)) || pages.contains_key(&key)
                        || claims.iter().any(|(claim,..)|*claim==key) || self.pages.lock().unwrap().has(&key,valid,pages::Accuracy::Display,level) {continue;}
                    claims.push((key,valid,level));
                }
            }
            if class.is_none() && !claims.is_empty() {continue;}
            for (id,request) in wanted.iter_mut().filter(|(id,_)|*id==target) {
                let (source,level)=(&scene.scale_sources.entries[id],request.plan.level as u32);
                let mut unheld=Vec::new();
                for area in &request.required.regions {for coordinate in pages::coordinates(*area,request.plan.level) {
                    let key=source.key(r,*id,level,coordinate);
                    if !self.gesture.as_ref().is_some_and(|contact|contact.pages.contains_key(&key)) && !pages.contains_key(&key)
                        && !claims.iter().any(|(claim,..)|*claim==key) {unheld.push(key.plan().bounds.intersect(*area));}
                }}
                request.required=Damage::from_regions(unheld);
            }
            let (mut refusal,mut prepared)=(None,false);
            if let Some(class)=class {
                let unready:Vec<_>={
                    let mut pages=self.pages.lock().unwrap();
                    wanted.iter().filter(|(id,request)|!Self::request_ready_in(&mut pages,scene,r,*id,request,*id!=target)).cloned().collect()
                };
                prepared = !unready.is_empty();
                for (id,request) in unready {
                    refusal=refusal.or(self.prepare_source(scene,r,packet,encoder,id,request,class,crate::frame_demand::Allowance::Fresh,budget)?.refusal);
                }
            }
            if (class.is_none() || prepared) && !{let mut pages=self.pages.lock().unwrap();wanted.iter().all(|(id,request)|Self::request_ready_in(&mut pages,scene,r,*id,request,*id!=target))} {waits.push((cell,refusal));continue;}
            if let Some(class)=class.filter(|_|!claims.is_empty()) {
                let Claimed {pages:acquired,refill:missing,inputs}=match self.claim(scene,r,packet,encoder,frame,target,class,claims,tiles)? {Ok(claim)=>claim,Err(refusal)=>{waits.push((cell,refusal));continue;}};
                refill.extend(missing);
                for (key,page) in acquired {pages.insert(key,page);}
                claimed.push(inputs);
            }
            ready.push(cell);requests.extend(wanted);
        }
        let bounds=ready.iter().fold(PixelRect::EMPTY,|bounds,cell|bounds.union(*cell)).intersect(self.plan.bounds);
        let mut areas=IdMap::<pages::Key,(PixelRect,u32)>::default();
        for (id,request) in &requests {
            let source=&scene.scale_sources.entries[id];
            let req_level = request.plan.level as u32;
            for area in &request.required.regions {for coordinate in pages::coordinates(*area,request.plan.level) {
                let key=source.key(r,*id,req_level,coordinate);
                let region=key.plan().bounds.intersect(*area).intersect(PixelRect::full(key.extent));
                if region.is_empty() {continue;}
                let held=areas.entry(key).or_insert((region,req_level));held.0=held.0.union(region);
            }}
        }
        for (key,_,page) in self.held_halves(bounds) {pages.insert(key,page);}
        let mut approximate_pages=crate::IdSet::default();
        {
            let mut store=self.pages.lock().unwrap();
            for (key,(region,level)) in areas {
                let Some((page,accuracy))=(if key.source!=Some(target) {store.get_same_paint(&key,region,level,Class::Visible)}
                    else {store.get(&key,region,pages::Accuracy::Display,level,Class::Visible).map(|page|(page,pages::Accuracy::Exact))}) else {return Ok(None);};
                if accuracy==pages::Accuracy::Display {approximate_pages.insert(key.clone());}
                pages.insert(key,page);
            }
        }
        let input=self.input_plan(packet.scene);
        let mut cells=Vec::new();
        for cell in ready {
            let unit=unit_plan(input,packet.scene,cell,tiled,Some(self.graph.objects()));
            let node=if self.pivot_missing(cell) {self.graph.content.clone().unwrap_or_else(||root.clone())}else {root.clone()};
            let declared=self.declare_unit(scene,r,packet,frame.clone(),cell,unit,tiled,false,retained,Class::Visible,encoder,|compositor| {
                compositor.evaluate_root(&node,Root::Store)?;
                if wet {compositor.accepted.declare_watercolor_stencils(compositor.r,compositor.packet.scene,target)?;}
                Ok(())
            });
            let Some(declared)=declared.ok().filter(|inputs|inputs.objects().is_empty()) else {continue;};
            cells.push((cell,declared,node));
        }
        let level=level.or_else(||requests.iter().find(|(id,_)|*id==target).map(|(_,request)|request.plan.level as u32));
        let reductions=match level.filter(|_|!tiles.is_empty()) {Some(level)=>Self::declare_reductions(scene,r,packet,frame,target,level,tiles,encoder),None=>Ok(Default::default())};
        let Some(mut inputs)=reductions.ok().and_then(|inputs|inputs.accept_query(r,Some(scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).ok()) else {return Ok(None);};
        for claimed in claimed {inputs.adopt(claimed,encoder)?;}
        let cell_reads=self.cell_reads(target,&cells.iter().map(|(cell,..)|*cell).collect::<Vec<_>>());
        let span=display_mips::cell_span(self.plan.level);
        cells.retain(|(cell,..)|cell_reads.contains_key(&[cell.min_x()/span,cell.min_y()/span]));
        Ok(Some(Declared {cells,inputs,pages,approximate_pages,level,cell_reads,waits,refill}))
    }
    #[expect(clippy::too_many_arguments,reason="A cell claims its layer's pages with the frame's scene and encoding once the reductions they owe accept their inputs")]
    fn claim(&self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,frame:&Arc<SignatureFrame>,target:SourceTarget,
        class:Class,claims:Vec<(pages::Key,PixelRect,u32)>,reduced:&BTreeSet<[u32;2]>,
    )->Result<Result<Claimed,Option<crate::residency::Blocked>>,GpuRasterError> {
        let Some(&(..,level))=claims.first() else {return Ok(Ok(Claimed::default()));};
        let (mut pages,mut refill)=(Vec::new(),BTreeSet::new());
        for (key,valid,level) in claims {
            let tier=self.pages.lock().unwrap().tier();
            let mut reservation=match r.admit_tier(Some(scene),&tier,class,key.bytes(),crate::frame_demand::Allowance::Fresh) {Ok(reservation)=>reservation,Err(need)=>return Ok(Err(Some(need)))};
            let mut store=self.pages.lock().unwrap();
            refill.extend(page_coordinates(valid).filter(|tile|!store.has(&key,page_rect(*tile).intersect(valid),pages::Accuracy::Display,level)));
            pages.push((key.clone(),store.claim_reserved(r,key,self.window,class,&mut reservation)?));
        }
        let missing=refill.difference(reduced).copied().collect::<BTreeSet<_>>();
        if missing.is_empty() {return Ok(Ok(Claimed {pages,refill,inputs:Default::default()}));}
        let accepted=Self::declare_reductions(scene,r,packet,frame,target,level,&missing,encoder)
            .and_then(|inputs|inputs.accept_query(r,Some(scene),class,crate::frame_demand::Allowance::Fresh));
        let inputs=match accepted {
            Ok(inputs)=>inputs,
            Err(GpuRasterError::Waiting(waiting))=>return Ok(Err(Some(waiting.need().clone()))),
            Err(GpuRasterError::NotReady|GpuRasterError::NotPublished|GpuRasterError::SourceWorkingSetExceeded)=>return Ok(Err(None)),
            Err(error)=>return Err(error),
        };
        Ok(if inputs.prepare(r)? {Ok(Claimed {pages,refill,inputs})}else {Err(None)})
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn declare_reductions(scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,frame:&Arc<SignatureFrame>,target:SourceTarget,level:u32,tiles:&BTreeSet<[u32;2]>,
        encoder:&mut submission::CommandEncoder,
    )->Result<crate::scene::sources::Inputs,GpuRasterError> {
        let handle=packet.scene.source_owner(target).ok_or(GpuRasterError::NotReady)?;
        let source=&scene.scale_sources.entries[&target];
        let valid=PixelRect::full(source.valid_extent(level));
        let mut pages=BTreeMap::<[u32;2],(display_mips::Plan,Vec<[u32;2]>)>::new();
        for &tile in tiles {
            if page_rect(tile).intersect(valid).is_empty() {continue;}
            let coordinate=tile.map(|value|value>>level);
            pages.entry(coordinate).or_insert_with(||(source.key(r,target,level,coordinate).plan(),Vec::new())).1.push(tile);
        }
        let wet=frame.watercolor(target);
        let placements=scene.source_placements(packet,scene::Output::Display)?;
        scene.declare(r,placements,crate::scene::sources::Declaration::scene(frame.clone(),Some(encoder.submission())),|scene,r,accepted| {
            let output=scene.reserve(r)?;let output=scene.pool[output].view.clone();
            for (plan,page_tiles) in pages.values() {
                scene.reduce_color_pages(r,packet,handle,*plan,&output,page_tiles,None,[0;2],&BTreeMap::new(),None,accepted)?;
            }
            if wet {accepted.declare_watercolor_stencils(r,packet.scene,target)?;}
            Ok(())
        })
    }
    pub(super) fn contact_continues(&mut self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder)->Option<Vec<PixelRect>> {
        let contact=self.gesture.as_mut()?;
        contact.submissions.retain(|submission|submission.pending() || submission.discarded());
        if contact.exit.get().is_some() || !self.contact_holds(r,packet) || self.graph.root.as_ref()!=self.gesture.as_ref().map(|contact|&contact.root) {return None;}
        let contact=self.gesture.as_mut()?;
        let target=contact.target;let wet=contact.frame.watercolor(target);
        if r.stamp.has_hidden_display() || r.stamp_active_stroke(target)!=contact.stamp_stroke {return None;}
        let current=r.current_raster_versions(target).ok()?;
        let mut changed=BTreeSet::new();
        if !contact.composed.changes(&current,|coordinate|{changed.insert(coordinate);}) {return None;}
        if r.preview_layers.len()>1 {return None;}
        let predicted:BTreeSet<_>=match r.sole_preview_declaration() {
            Some(preview) if preview.target()==target=>preview.contact_outputs()?.collect(),
            Some(_)=>return None,
            None=>BTreeSet::new(),
        };
        let persistent=changed.clone();
        let kept=|tile:&[u32;2]|contact.predicted.contains(tile) && predicted.contains(tile) && r.liquify.as_ref().is_some_and(|liquify|liquify.preview_unchanged(target,*tile));
        changed.extend(contact.predicted.iter().chain(&predicted).filter(|tile|!kept(tile)).copied());
        let previewed=r.preview_input_tiles(target);
        let refreshed:BTreeSet<_>=changed.iter().chain(&contact.predicted).chain(&predicted).chain(&contact.previewed).chain(&previewed).copied().collect();
        let mut stamp_preview_dirty=BTreeSet::new();
        let mut stamp_committed_dirty=BTreeSet::new();
        let stamp_next=if let Some(accepted)=contact.stamp.as_ref() {
            let roots=r.stamp_overlay_signature(target).unwrap_or_default();
            let proposed=crate::raster::contents::StampView::update(&current,layer_core::raster::RasterPlane::Color,roots,Some(accepted));
            accepted.roots().committed.changes(&proposed.roots().committed,|tile| {stamp_committed_dirty.insert(tile);});
            accepted.roots().tip.changes(&proposed.roots().tip,|tile| {stamp_preview_dirty.insert(tile);});
            changed.extend(stamp_committed_dirty.iter().copied());
            changed.extend(stamp_preview_dirty.iter().copied());
            contact.stamp_reached.extend(stamp_committed_dirty.iter().chain(&stamp_preview_dirty).copied());
            Some(proposed)
        }else {None};
        let stale=if changed.is_empty() {Vec::new()}else {
            contact.footprints.iter().filter(|(local,_)|touches_any(*local,&changed))
                .flat_map(|(_,cells)|cells.iter().copied()).collect::<Vec<_>>()
        };
        let (level,extent)=(contact.plan.level,contact.plan.extent);
        let all=pages::coordinates(contact.plan.bounds,level).collect::<Vec<_>>();
        let reached=stale.iter().map(|index|pages::bounds(all[*index],level,extent)).collect();
        let planes:&[layer_core::raster::RasterPlane]=if wet {&[layer_core::raster::RasterPlane::Color,layer_core::raster::RasterPlane::WatercolorWetness]}else {&[layer_core::raster::RasterPlane::Color]};
        if !refreshed.is_empty() && !contact.inputs.refresh_contact(r,packet.scene,target,planes,refreshed,&persistent,encoder) {return None;}
        let non_stamp:BTreeSet<[u32;2]>=persistent.iter().chain(&contact.predicted).chain(&predicted).copied().collect();
        let slot_mask_for=|tile:[u32;2]|->u16 {
            if contact.source.phase==[0;2] && contact.stamp_stroke.is_some() && !non_stamp.contains(&tile) {
                r.stamp_frame_slot_mask(target,tile).filter(|&m|m!=0).unwrap_or(0xffff)
            } else {
                0xffff
            }
        };
        for region in scene.scale_sources.entries.get(&target).into_iter().flat_map(|source|&source.damage.regions) {for tile in page_coordinates(*region) {
            let rect=contact.stale.entry(tile).or_insert(PixelRect::EMPTY);*rect=rect.union(region.intersect(page_rect(tile)));
            *contact.stamp_stale_slots.entry(tile).or_insert(0)|=slot_mask_for(tile);
        }}
        if contact.source.phase!=[0;2] {
            let tipped=contact.phased(&contact.previewed).chain(contact.phased(&previewed)).map(|tile|(tile,page_rect(tile))).collect::<Vec<_>>();
            for &(tile,_) in &tipped {contact.stamp_stale_slots.insert(tile,0xffff);}
            contact.stale.extend(tipped);
        }
        if !stamp_preview_dirty.is_empty() {
            let tipped:Vec<_>=contact.phased(&stamp_preview_dirty).collect();
            for tile in tipped {
                contact.stale.entry(tile).or_insert_with(||page_rect(tile));
                *contact.stamp_stale_slots.entry(tile).or_insert(0)|=slot_mask_for(tile);
            }
        }
        if !stamp_committed_dirty.is_empty() {
            let dirty_tiles:Vec<_>=contact.phased(&stamp_committed_dirty).collect();
            for tile in dirty_tiles {
                contact.stale.entry(tile).or_insert_with(||page_rect(tile));
                *contact.stamp_stale_slots.entry(tile).or_insert(0)|=slot_mask_for(tile);
            }
        }
        contact.next=Some((current,changed,predicted,previewed));
        contact.stamp_next=stamp_next;
        let bound=pointwise_reach(packet,contact.plan,&contact.frame,target,contact.drawn_directly,&[DabBatchKind::Persistent,DabBatchKind::Preview]).zip(contact.tip).map(|(reach,tip)|reach.union(tip)).filter(|_|!carries_damage(r,target));
        self.invalidate_cells(stale,bound);
        Some(reached)
    }
    #[cfg(test)]
    pub(super) fn contact_decisions_differ_from_a_declaration(&self,r:&WgpuRasterizer,scene:SceneView<'_>)->Result<(usize,Vec<String>),GpuRasterError> {
        let contact=self.gesture.as_ref().ok_or(GpuRasterError::NotReady)?;
        let wet=contact.frame.watercolor(contact.target);
        let tiles:BTreeSet<_>=contact.predicted.iter().chain(&contact.previewed).copied().collect();
        let declared=crate::scene::sources::declare(Default::default(),crate::scene::sources::Declaration::current(None),|accepted| {
            for coordinate in &tiles {
                accepted.color(r,scene,contact.target,*coordinate)?;
                if wet {accepted.scalar(r,scene,contact.target,layer_core::raster::RasterPlane::WatercolorWetness,*coordinate)?;}
            }
            Ok(())
        })?;
        Ok(contact.inputs.differing(&declared))
    }
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    pub(super) fn compose_contact(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,
        composes:Vec<PixelRect>,retained:u64,compose_phase:Option<usize>,
    )->Result<(Vec<(PixelRect,PixelRect)>,Vec<PixelRect>),GpuRasterError> {
        let shown=self.shown_writes(&composes);
        let contact=self.gesture.as_mut().expect("live contact");
        let (tiled,target)=(contact.tiled,contact.target);
        let (plan,frame)=(contact.plan,contact.source);
        let patch=Patch::of(contact,tiled,frame);
        let stamping=contact.stamp_stroke.is_some();
        let span=display_mips::cell_span(plan.level);
        let kept_phased:BTreeSet<_>=contact.next.as_ref().map_or_default(|(_,changed,predicted,_)| {
            let changed_phased:BTreeSet<_>=contact.phased(changed).collect();
            contact.predicted.iter()
                .filter(|tile|predicted.contains(*tile) && r.liquify.as_ref().is_some_and(|liquify|liquify.preview_unchanged(target,**tile)))
                .flat_map(|tile|phased_tiles(*tile,contact.source.phase))
                .filter(|tile|!changed_phased.contains(tile))
                .collect()
        });
        let mut reduced=contact.reduced_tiles(std::iter::empty());
        reduced.retain(|tile|!kept_phased.contains(tile));
        reduced.extend(&contact.refill);
        let mut inputs=std::mem::take(&mut contact.inputs);
        let cells=std::mem::take(&mut contact.cells);
        let mut stale=std::mem::take(&mut contact.stale);
        let mut stamp_stale_slots=std::mem::take(&mut contact.stamp_stale_slots);
        let mut baselines=std::mem::take(&mut contact.baselines);
        let cell_reads=std::mem::take(&mut contact.cell_reads);
        let tip=pointwise_reach(packet,plan,&contact.frame,target,contact.drawn_directly,&[DabBatchKind::Preview]);
        let (versions,predicted)=contact.next.as_ref().map_or_else(||(contact.composed.clone(),contact.predicted.iter().chain(&contact.previewed).copied().collect::<Vec<_>>()),
            |(versions,_,predicted,previewed)|(versions.clone(),predicted.iter().chain(previewed).copied().collect()));
        let stamp_roots=contact.stamp_next.as_ref().or(contact.stamp.as_ref()).map(|view|view.roots().clone());
        let empty=crate::raster::contents::empty_tree();
        let id=contact.id;
        let witness=|cell:[u32;2]|cell_reads.get(&cell).map(|reads| {
            let stamp=stamp_roots.as_ref().map(|roots| {
                reads.iter().map(|read|roots.committed.region_version(crate::raster::contents::page_bounds(*read))).collect::<Box<[_]>>()
            });
            let tip_touches=stamp_roots.as_ref().is_some_and(|roots| {
                let tip=&roots.tip;
                tip.root()!=empty.root() && reads.iter().any(|read| {
                    let bounds=crate::raster::contents::page_bounds(*read);
                    tip.region_version(bounds).matches(&empty.region_version(bounds))!=Some(true)
                })
            });
            Witness {contact:id,reads:reads.clone(),versions:versions.clone(),stamp,
                predicted:tip_touches || reads.iter().any(|read|predicted.iter().any(|tile|!page_rect(*tile).intersect(*read).is_empty())),tip}
        });
        let mut reductions=contact.level.into_iter().flat_map(|level|reductions(&scene.scale_sources.entries[&target],r,target,level,&reduced))
            .filter_map(|(key,region,tile)|contact.pages.get(&key).map(|page|(key,region,tile,page.clone()))).collect::<Vec<_>>();
        let loading=if reductions.is_empty() {Ok(BTreeSet::new())}else {inputs.load(r,encoder,target)};
        let (wet,extent)=(contact.guard.watercolor.is_some(),packet.scene.target_extent(target));
        let (mut late,mut absent)=(BTreeSet::new(),BTreeSet::new());
        if let Ok(loading)=&loading && !loading.is_empty() {reductions.retain(|(_,_,tile,_)| {
            let native=|tile:[u32;2]|native_tiles(page_rect(tile).into(),frame.phase,extent);
            let blocked=members(wet,std::iter::once(*tile)).into_iter().flat_map(native).any(|tile|loading.contains(&tile));
            if blocked {
                if contact.refill.contains(tile) {&mut absent}else {&mut late}.extend(native(*tile));
                contact.written.remove(tile);
                stale.entry(*tile).or_insert_with(|| {stamp_stale_slots.insert(*tile,0xffff);page_rect(*tile)});
            }
            !blocked
        });}
        let recorded=contact.guard.watercolor.is_none() && frame.phase==[0;2] && !r.has_stamp_overlay(target) && !(r.preview_contribution && r.has_preview_layer(target));
        let mut parts=stale.clone();
        let witnessed=reductions.iter().map(|(_,_,tile,_)| {
            let now=inputs.sole_color(target,*tile).filter(|witness|recorded && witness.live() && inputs.level(target,layer_core::raster::RasterPlane::Color,*tile)==0).map(descriptions);
            if let Some(changed)=now.as_ref().zip(contact.reduced_from.get(tile)).and_then(|(now,before)|changed_since(now,before)) {
                let named=changed.translated(tile.map(|side|side*PAGE_SIZE));
                parts.insert(*tile,stale.get(tile).map_or(page_rect(*tile),|entry|*entry).intersect(named));
            }
            (*tile,now)
        }).collect::<Vec<_>>();
        parts.extend(contact.refill.iter().map(|tile|(*tile,page_rect(*tile))));
        let mut slot_masks=stamp_stale_slots.clone();
        for &tile in &contact.refill {slot_masks.insert(tile,0xffff);}
        let start=scene.jobs.len();
        let result=(|| {
            loading?;
            let handle=packet.scene.source_owner(target).ok_or(GpuRasterError::NotReady)?;
            let mut reads=Unit::default();
            let mut grouped: Vec<(&pages::Key, &pages::Held, Vec<[u32; 2]>)> = Vec::new();
            for (key, _, tile, page) in &reductions {
                if let Some((_, _, tiles)) = grouped.iter_mut().find(|(k, ..)| *k == key) {
                    tiles.push(*tile);
                } else {
                    grouped.push((key, page, vec![*tile]));
                }
            }
            for (_, page, tiles) in &grouped {
                let rewritten=frame.document(scene.reduce_color_pages(r,packet,handle,page.plan,&page.view,tiles,None,[0;2],&parts,Some(&slot_masks),&mut inputs)?).in_frame(plan.extent);
                reads.reads.push((*page).clone());
                for cell in pages::coordinates(rewritten,plan.level) {
                    if let Some(Baseline {stroked:Stroked::Level(area),..})=baselines.get_mut(&cell) {*area=area.union(rewritten);}
                }
            }
            if !reductions.is_empty() {reads.updates.push((target,reductions.len()));}
            if !reads.ready(scene,r,encoder,start,Class::Visible)? {return Err(GpuRasterError::NotReady);}
            if !reductions.is_empty() || scene.jobs.len() > start {
                r.telemetry.phase_begin(8, &r.device, &r.queue, encoder);
                let result = self.encode_units(scene, r, encoder, std::iter::once(reads));
                r.telemetry.phase_end(8, encoder);
                result?;
            }
            let input=self.input_plan(packet.scene);
            let mut units=Vec::new();let mut composed=Vec::new();let mut blocked=Vec::new();let mut fresh=Vec::new();let mut lagging=Vec::new();
            for (region,(drawn,lag)) in composes.into_iter().zip(shown) {
                let start=scene.jobs.len();let mut unit=Unit::default();
                let cell=[region.min_x()/span,region.min_y()/span];
                let reads=|tiles:&BTreeSet<[u32;2]>|!tiles.is_empty() && cell_reads.get(&cell).is_none_or(|reads|reads.iter().any(|read|touches_any(*read,tiles)));
                if reads(&absent) {blocked.push(region);continue;}
                let lags=reads(&late);
                let before=baselines.remove(&cell);
                let result=(|| {
                    let (_,declared,node)=cells.iter().find(|(cell,..)|*cell==region).ok_or(GpuRasterError::Invariant("a contact cell has no declared inputs"))?;
                    let mut accepted=declared.accept_query(r,Some(scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh)?;
                    accepted.overlay(&inputs);
                    let input=unit_plan(input,packet.scene,region,tiled,Some(self.graph.objects()));
                    let mut compositor=Evaluator {cache:&mut *self,scene:&mut *scene,packet,r:&mut *r,encoder:&mut *encoder,region:region.into(),declared:region.into(),input,tiled,
                        unit:&mut unit,accepted:&mut accepted,previous_motion:None,retained,approximate:false,preview:false,class:Class::Visible};
                    compositor.evaluate_root(node,Root::Window)?;
                    if !compositor.unit.ready(compositor.scene,compositor.r,compositor.encoder,start,Class::Visible)? {return Err(GpuRasterError::NotReady);}
                    unit.sources=accepted;
                    Ok(())
                })();
                match result {
                    Ok(())=>{
                        let [_,_,width,height]=display_mips::texel_rect(PixelRect::full([region.width(),region.height()]),plan.level);
                        let now=patch.and_then(|patch|patch.stroked(&unit,&scene.jobs[start..],target,cell,[width,height]))
                            .map(|stroked|(stroked,unit.reads.iter().map(pages::Held::stamp).collect::<Vec<_>>()));
                        let texels=now.as_ref().zip(before)
                            .filter(|((_,reads),before)|drawn.as_ref().is_some_and(|shown|shown.same(&before.submission)) && *reads==before.reads)
                            .and_then(|((now,_),before)|before.changed(now,region,slot_masks.get(&cell).filter(|_|stamping).map_or(PixelRect::EMPTY,|mask|crate::stamp::slot_mask_bounds(*mask))))
                            .map(|changed|display_mips::texel_rect(changed.window_local(region),plan.level));
                        if let Some(texels)=texels {crop(&mut scene.jobs[start..],texels);}
                        if let Some((stroked,reads))=now {fresh.push((cell,stroked,reads));}
                        let written=texels.map_or(region,|[x,y,width,height]|display_mips::texel_to_doc(PixelRect::new(x,y,x+width,y+height),[region.min_x(),region.min_y()],plan.level,region));
                        for write in &mut unit.window {write.witness=witness(cell).filter(|_|!lags); write.region=written;}
                        unit.work=scene.planned_work(start);units.push(unit);
                        composed.push((written,lag.map_or(written,|lag|written.intersect(lag))));
                        if lags {lagging.push(region);}
                    },
                    Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished|GpuRasterError::SourceWorkingSetExceeded)=>{scene.discard_jobs_from(start);blocked.push(region);},
                    Err(error)=>return Err(error),
                }
            }
            if let Some(phase) = compose_phase { r.telemetry.phase_begin(phase, &r.device, &r.queue, encoder); }
            let encoded = self.encode_units(scene,r,encoder,units);
            if let Some(phase) = compose_phase { r.telemetry.phase_end(phase, encoder); }
            encoded?;
            if !lagging.is_empty() {self.invalidate_cells(lagging.iter().flat_map(|region:&PixelRect|self.reached_cells((*region).into())).collect(),None);}
            blocked.extend(lagging);
            Ok((composed,blocked,fresh))
        })();
        let contact=self.gesture.as_mut().expect("live contact");
        contact.inputs=inputs;contact.cells=cells;contact.stale=stale;contact.stamp_stale_slots=stamp_stale_slots;contact.baselines=baselines;contact.cell_reads=cell_reads;
        let submission=encoder.submission();
        contact.submissions.push(submission.clone());
        let (composed,blocked,fresh)=match result {Ok(done)=>done,Err(error)=>{scene.discard_jobs_from(start.min(scene.jobs.len()));return Err(error);}};
        for (cell,stroked,reads) in fresh {
            if !matches!(stroked,Stroked::Level(_)) {contact.stale.remove(&cell);contact.stamp_stale_slots.remove(&cell);}
            contact.baselines.insert(cell,Baseline {submission:submission.clone(),stroked,reads});
        }
        for (tile,now) in witnessed {match now {Some(now)=>{contact.reduced_from.insert(tile,now);},None=>{contact.reduced_from.remove(&tile);}}}
        if let Some((versions,_,predicted,previewed))=contact.next.take() {contact.composed=versions;contact.predicted=predicted;contact.previewed=previewed;}
        if let Some(view)=contact.stamp_next.take() {
            contact.stamp_reached.retain(|tile|view.roots().committed.tile_version(*tile).is_none());
            contact.stamp=Some(view);
        }
        contact.tip=tip;
        {
            let tipped:BTreeSet<_>=if contact.stamp_stroke.is_some() {BTreeSet::new()}else {contact.phased(&contact.previewed).collect()};
            let mut store=self.pages.lock().unwrap();
            for (key,region,tile,_) in reductions {
                if !tipped.contains(&tile) {contact.stale.remove(&tile);contact.stamp_stale_slots.remove(&tile);}
                contact.refill.remove(&tile);store.forget(&key,region);contact.written.insert(tile,(key,region,submission.clone()));
            }
        }
        Ok((composed,blocked))
    }
    pub(super) fn end_contact(&mut self,encoder:&mut submission::CommandEncoder) {
        let Some(contact)=self.gesture.take() else {return;};
        if let Some(Some(frame))=contact.exit.get() && !contact.written.values().any(|(_,_,submission)|submission.discarded()) {
            let mut tip_pages=BTreeSet::new();
            if let Some(view)=&contact.stamp {
                crate::raster::contents::empty_tree().changes(&view.roots().tip,|tile| {tip_pages.insert(tile);});
            }
            let tipped:BTreeSet<_>=contact.phased(&contact.predicted).chain(contact.phased(&tip_pages)).collect();
            let mut store=self.pages.lock().unwrap();
            for (_,(key,region,submission)) in contact.written.iter().filter(|(tile,_)|!tipped.contains(*tile)) {store.materialize_source(key,*region,key.level as u32,frame,submission);}
        }
        if !matches!(contact.exit.get(),Some(Some(_))) {self.requeue_keyless_cells();}
        let Contact {inputs,pages,..}=contact;
        inputs.track(encoder);
        for page in pages.into_values() {page.track(encoder);}
    }
}
