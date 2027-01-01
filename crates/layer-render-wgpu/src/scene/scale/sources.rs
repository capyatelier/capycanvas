use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const REDUCTION_BATCH:usize=32;
pub(crate) const SOURCE_WORKING_BYTES:u64=REDUCTION_BATCH as u64*4*super::super::sources::NORMALIZED_PAGE_BYTES;

struct PageInputs {
    source: wgpu::TextureView,
    base: wgpu::TextureView,
    level: u32,
    over: bool,
    empty: bool,
}

pub(super) struct Source {
    pub extent: [u32; 2],
    /// How far right and down the levels hold the source's pixels.
    pub phase: [u32; 2],
    /// The document's pixels in the levels, whose texels at the source's
    /// edges also average the transparent pixels around it, unless the
    /// source is moving and its levels are resampled.
    window: Option<[u32; 2]>,
    pub updates: u64,
    pub blend_space: layer_core::BlendSpace,
    raster: u64,
    pub(super) watercolor: Option<WatercolorLayerStyle>,
    raw_material: bool,
    tone: u32,
    source: Option<Arc<layer_core::color::source::SourceImage>>,
    base: Option<([u32; 2], layer_core::authored::PaintBasePolicy)>,
    mask: Option<metadata::MaskMetadata>,
    node: graph::Node,
    pub(super) has_input: bool,
    pub(super) damage: Damage,
}

impl Source {
    fn node(id:SourceTarget,extent:[u32;2],phase:[u32;2],pigment_only:bool,tone:u32)->graph::Node {
        Arc::new(graph::Expression::Source {id,frame:SourceFrame::at([0;2],phase),extent,outside:0f32.to_bits(),pigment_only,tone})
    }
    pub(super) fn levels_extent(&self) -> [u32; 2] { [self.extent[0] + self.phase[0], self.extent[1] + self.phase[1]] }
    /// The pixels of the levels that texels of `level` average: those in the
    /// document, and around paint, the transparent rest of its edge texels.
    pub(super) fn valid_extent(&self, level: u32) -> [u32; 2] {
        let side = 1 << level;
        let extent = self.levels_extent();
        let Some(window) = self.window else { return extent; };
        std::array::from_fn(|i| if self.mask.is_some() { extent[i] } else { extent[i].div_ceil(side) * side }.min(window[i]))
    }
    pub(super) fn interest(&self,r:&WgpuRasterizer,id:SourceTarget,plan:display_mips::Plan,region:PixelRect,evaluation:Evaluation)->pages::Interest {
        let level = plan.level as u32;
        let span=PAGE_SIZE<<level;
        pages::Interest::new(self.key(r,id,level,[region.min_x()/span,region.min_y()/span]),evaluation,region,level)
    }
    pub(super) fn key(&self,r:&WgpuRasterizer,id:SourceTarget,level:u32,coordinate:[u32;2])->pages::Key {
        pages::Key {source:Some(id),expression:self.node.clone(),extent:self.valid_extent(level),color:r.document_color(),blend_space:self.blend_space,
            level:level as i32,coordinate,format:wgpu::TextureFormat::Rgba32Float}
    }
}

#[derive(Default)]
pub(super) struct Prepared {pub(super) unpublished:bool,pub(super) refusal:Option<crate::residency::Blocked>,pub(super) waiting:Option<crate::frame_demand::UnitWait>}
impl Prepared {
    pub(super) fn or(self,later:Self)->Self {
        Self {unpublished:self.unpublished || later.unpublished,refusal:self.refusal.or(later.refusal),waiting:self.waiting.or(later.waiting)}
    }
}

#[derive(Default)]
pub(crate) struct Sources {
    pub(super) entries: HashMap<SourceTarget, Source>,
    pub(super) object_moving: Option<OccurrenceHandle>,
    pub(in crate::scene) vector_preview: Option<(OccurrenceHandle, Arc<[layer_core::authored::vector::PathItem]>, DocRect)>,
    pub(in crate::scene) vector_motion: Option<(layer_render::VectorMotion, DocRect)>,
    pub(in crate::scene) motion_split: Option<super::super::MotionSplit>,
    pub(in crate::scene) moving: Option<(OccurrenceHandle, super::super::vectors::Moving)>,
    pub(in crate::scene) prepared: Option<(super::super::MotionSplit, (OccurrenceHandle, super::super::vectors::Moving), DocRect)>,
}
impl Sources {
    pub(super) fn is_known_empty_paint(&self, r: &WgpuRasterizer, id: SourceTarget, contact: Option<SourceTarget>) -> bool {
        matches!(id, SourceTarget::Paint(_))
            && contact != Some(id)
            && !r.transforms.as_ref().is_some_and(|t| t.display_source(id))
            && self.entries.get(&id).is_some_and(|source| !source.has_input)
    }
    pub fn prepare(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, batch_tiles: &[Vec<brush_tiles::BrushTile>]) {
        let mut wanted = BTreeSet::new();
        self.object_moving = r.moving_layer;
        for &handle in packet.scene.order() {
            let occurrence = packet.scene.occurrence(handle).unwrap();
            let visible = packet.scene.visible(handle);
            if visible && occurrence.kind() == LayerKind::Paint && occurrence.is_artwork() {
                let id = packet.scene.source_target(handle).unwrap();
                let has_input = paint_has_input(r, packet, handle, id, None);
                if wanted.insert(id) { self.update(r, packet, handle, false); }
                let source = self.entries.get_mut(&id).unwrap();
                source.has_input = has_input;
                source.raster = packet.scene.paint_source(handle).unwrap().raster.identity();
                let watercolor = source.watercolor;
                source.damage = if has_input {
                    Damage::from_regions(packet.dab_batches.iter().zip(batch_tiles).filter(|(batch,_)|batch.target==id && !crate::uses_stamp_storage_batch(batch)).flat_map(|(batch,tiles)|tiles.iter()
                        .filter(move |tile|batch.kind!=DabBatchKind::Preview || !r.liquify.as_ref().is_some_and(|liquify|liquify.preview_unchanged(id,tile.coordinate))).map(Damage::tile_region))
                        .chain(r.stamp_frame_damage_regions(id)).chain(r.transform_damage.iter().filter(|(target,_)|*target==id).map(|(_,region)|*region)))
                        .expand(watercolor.map_or(0,|style|style.radius()),source.extent).intersect(PixelRect::full(source.extent)).map(|region|region.translated(source.phase))
                } else {
                    Damage::EMPTY
                };
            }
            if let Some((mask, _)) = packet.scene.mask(handle).filter(|(mask, _)| mask.enabled && (visible || packet.inspect_mask == Some(handle)))
                && wanted.insert(SourceTarget::Coverage(mask.source)) { self.update(r, packet, handle, true); }
        }
        self.entries.retain(|id, _| wanted.contains(id));
    }
    fn update(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, handle: OccurrenceHandle, is_mask: bool) {
        let scene = packet.scene;
        let (id, image, mask) = if is_mask {
            (SourceTarget::Coverage(scene.mask(handle).unwrap().0.source), None, metadata::mask_metadata(scene, handle))
        } else { (scene.source_target(handle).unwrap(), scene.paint_source(handle).unwrap().base.as_ref().map(|base| base.image.storage().clone()), None) };
        let base = scene.paint_source(handle).filter(|_| !is_mask).and_then(|paint| paint.base.as_ref()).map(|base| (base.offset, base.policy));
        let extent = scene.target_extent(id);
        let watercolor = if is_mask { None } else { r.watercolor_style(id) };
        let raw_material = watercolor.is_some() && r.moving_layer == scene.source_owner(id);
        let pigment_only = !is_mask && (watercolor.is_none() || raw_material);
        let blend_space = if is_mask || r.moving_layer == Some(handle) || raw_material {
            layer_core::BlendSpace::Linear
        } else { packet.blend_space };
        let tone = crate::color_tone(scene, id);
        let origin = scene.target_offset(id);
        let settled = if raw_material { [0; 2] } else { crate::scene::page_phase(origin) };
        let window = |phase: [u32; 2]| Some(std::array::from_fn(|i| (i64::from(packet.document_extent[i]) - origin[i] + i64::from(phase[i])).clamp(0, i64::from(u32::MAX)) as u32));
        let moving = r.moving_layer.is_some_and(|layer| std::iter::successors(Some(handle), |h| scene.parent(*h)).any(|h| h == layer));
        let source = self.entries.entry(id).or_insert_with(|| Source {
            extent, phase: settled, window: window(settled), updates: 0, blend_space, raster: 0, watercolor, raw_material, tone, source: None, base: None, mask: None,
            node: Source::node(id, extent, settled, pigment_only, tone), has_input: is_mask, damage: Damage::EMPTY,
        });
        let (phase, window) = if raw_material { ([0; 2], None) } else if moving { (source.phase, None) } else { (settled, window(settled)) };
        let was_pigment_only = !is_mask && (source.watercolor.is_none() || source.raw_material);
        if source.extent!=extent || source.phase!=phase || was_pigment_only!=pigment_only || source.tone!=tone {
            source.node=Source::node(id,extent,phase,pigment_only,tone);
        }
        source.extent=extent;source.phase=phase;source.window=window;
        source.watercolor = watercolor;
        source.raw_material = raw_material;
        source.tone = tone;
        source.blend_space = blend_space;
        source.source = image;
        source.base = base;
        source.mask = mask;
        if is_mask { source.has_input = true; }

    }

}

impl Cache {
    #[cfg(test)]
    pub(super) fn half_cells(&self,region:PixelRect)->Vec<PixelRect> {
        let halves=self.pivot_halves();
        let required_input_level=self.required_input_level();
        let store=self.pages.lock().unwrap();
        pages::coordinates(region.intersect(self.plan.bounds),self.plan.level).map(|coordinate|pages::bounds(coordinate,self.plan.level,self.plan.extent).intersect(self.plan.bounds))
            .filter(|cell|!halves.is_empty() && halves.iter().all(|half| {
                let key=self.page_key(half.clone(),*cell);
                store.has(&key,*cell,pages::Accuracy::Display,required_input_level) || store.has(&key,*cell,pages::Accuracy::Exact,0)
            })).collect()
    }
    fn sibling_templates(&self,areas:&[(pages::Key,PixelRect)])->Vec<pages::Key> {
        let halves=self.pivot_halves();
        let mut templates=Vec::<pages::Key>::new();
        for (key,_) in areas {
            if key.source.is_some() || key.level!=self.plan.level {continue;}
            if halves.contains(&key.expression) {
                for half in &halves {
                    let template=pages::Key {expression:half.clone(),coordinate:[0;2],..key.clone()};
                    if !templates.contains(&template) {templates.push(template);}
                }
            } else {
                let template=pages::Key {coordinate:[0;2],..key.clone()};
                if !templates.contains(&template) {templates.push(template);}
            }
        }
        templates
    }
    pub(super) fn siblings(&self,areas:&[(pages::Key,PixelRect)])->pages::Siblings {
        pages::Siblings::new(self.plan,self.sibling_templates(areas),self.required_input_level())
    }
    pub(super) fn held_halves(&self,region:PixelRect)->Vec<(pages::Key,PixelRect,pages::Held)> {
        let halves=self.pivot_halves();
        if halves.is_empty() {return Vec::new();}
        let required_input_level=self.required_input_level();
        let mut store=self.pages.lock().unwrap();
        pages::coordinates(region.intersect(self.plan.bounds),self.plan.level).flat_map(|coordinate| {
            let cell=pages::bounds(coordinate,self.plan.level,self.plan.extent).intersect(self.plan.bounds);
            let held:Vec<_>=halves.iter().map(|half| {
                let key=self.page_key(half.clone(),cell);
                if let Some(page)=store.get(&key,cell,pages::Accuracy::Display,required_input_level,Class::Visible) {return Some((key,cell,page));}
                let exact=pages::Key {format:wgpu::TextureFormat::Rgba32Float,..key};
                store.get(&exact,cell,pages::Accuracy::Exact,0,Class::Visible).map(|page|(exact,cell,page))
            }).collect();
            held.iter().all(Option::is_some).then(||held.into_iter().flatten()).into_iter().flatten()
        }).collect()
    }
    pub(super) fn region_sources(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>,region:PixelRect,tiled:bool)->Vec<(SourceTarget,SourceRequest)> {
        self.region_sources_in(scene,r,packet,region,tiled,false)
    }
    #[expect(clippy::too_many_arguments,reason="A source request binds the candidate layer, target and clipped read areas")]
    fn source_request(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>,input:display_mips::Plan,expected:Option<&SignatureFrame>,
        region:PixelRect,tiled:bool,handle:OccurrenceHandle,id:SourceTarget,required:&[DocRect],
    )->Option<(SourceTarget,SourceRequest)> {
        if required.is_empty() || r.transforms.as_ref().is_some_and(|t|t.display_source(id)) {return None;}
        let frame=source_frame(Some(&scene.scale_sources),packet.scene,id);
        let extent=packet.scene.target_extent(id);let moving=r.moving_layer==Some(handle);
        if expected.is_some_and(|expected|expected.source_region_empty(r,packet,self.contact_target(),id,frame,extent,region.into(),input.level,required)) {return None;}
        let level=expected.map_or(0,|expected|expected.source_level(id,frame,extent,region.into(),input.level,moving));
        let plan=source_plan(input,frame,extent,moving,level);
        if tiled && self.plan.level==0 && plan.level==0 {return None;}
        let plan_level = plan.level as u32;
        let (required,covered)=local_damage(required,PixelRect::EMPTY,frame,extent,plan_level,moving);
        let required=required.intersect(PixelRect::full(scene.scale_sources.entries[&id].valid_extent(plan_level)));
        Some((id,SourceRequest {plan,required,covered}))
    }
    pub(super) fn region_sources_in(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>,region:PixelRect,tiled:bool,halves_ready:bool)->Vec<(SourceTarget,SourceRequest)> {
        let expected=scene.scale_pages.lock().unwrap().expected().cloned();
        if region==self.plan.bounds && halves_ready && let Some(candidates)=&self.graph.pivot_candidates {
            let clipped=DocRect::from(region.intersect(PixelRect::full(self.plan.extent))).intersect(self.plan.doc_bounds);
            if clipped.is_empty() {return Vec::new();}
            return candidates.iter().copied()
                .filter(|&(handle,id)|target_eligible(r,packet,handle,id,self.contact_target()))
                .filter_map(|(handle,id)|self.source_request(scene,r,packet,self.plan,expected.as_deref(),region,tiled,handle,id,&[clipped]))
                .collect();
        }
        #[cfg(test)]
        crate::test_support::PassCounts { footprint_builds: 1, ..Default::default() }.record();
        let root=self.graph.root.as_ref().unwrap();
        let (level,extent,detail)=(self.plan.level,self.plan.extent,self.detail(r,packet));
        let input=self.input_plan(packet.scene);
        let unit=unit_plan(input,packet.scene,region,tiled,Some(self.graph.objects()));
        let read=(unit!=input).then_some(unit.doc_bounds);
        let whole=cell_plan::Footprint::of(root,packet.scene,region,extent,level,detail).reduced;
        let inside:BTreeSet<SourceTarget>=self.pivot_half_nodes().into_iter().flatten().flat_map(|node|node.reads().0).collect();
        let partial=(!inside.is_empty() && !halves_ready).then(|| {
            let (mut keys,required_input_level)=(self.pivot_half_keys(),self.required_input_level());
            let open:Vec<PixelRect>={
                let store=self.pages.lock().unwrap();
                pages::coordinates(region.intersect(self.plan.bounds),level).filter_map(|coordinate| {
                    let cell=pages::bounds(coordinate,level,extent);
                    let full=cell.intersect(self.plan.bounds);
                    let clipped=cell.intersect(region);
                    let held=clipped.intersect(self.plan.bounds)==full && keys.iter_mut().flatten().all(|key|{key.coordinate=coordinate;store.has_display_or_exact(key,full,required_input_level)});
                    (!held).then_some(clipped)
                }).collect()
            };
            (!open.is_empty()).then(||cell_plan::Footprint::of(root,packet.scene,Damage::from_regions(open),extent,level,detail).reduced)
        }).flatten();
        targets(r,packet,self.contact_target()).filter(|(_,id)|whole.contains_key(id))
            .filter_map(|(handle,id)| {
                let required:Vec<DocRect>=if inside.contains(&id) {partial.as_ref()?.get(&id).cloned().unwrap_or_default()}else {whole[&id].iter().copied().chain(read).collect()}
                    .into_iter().map(|area|area.intersect(input.doc_bounds)).filter(|area|!area.is_empty()).collect();
                self.source_request(scene,r,packet,input,expected.as_deref(),region,tiled,handle,id,&required)
            }).collect()
    }
    #[expect(clippy::too_many_arguments,reason="A unit declaration evaluates the same region, input plan and preview stage as its reader")]
    pub(super) fn declare_unit(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,expected:Arc<SignatureFrame>,region:PixelRect,input:display_mips::Plan,tiled:bool,
        preview:bool,retained:u64,class:Class,encoder:&mut submission::CommandEncoder,mut evaluate:impl FnMut(&mut Evaluator<'_>)->Result<(),GpuRasterError>,
    )->Result<super::super::sources::Inputs,GpuRasterError> {
        let placements=scene.source_placements(packet,scene::Output::Display)?;
        let declaration=super::super::sources::Declaration::scene(expected,scene.submission.clone());
        let used=self.used.clone();let mut unit=Unit::default();self.declaring=true;
        let cells=pages::coordinates(region,self.plan.level).map(|coordinate|pages::bounds(coordinate,self.plan.level,self.plan.extent).intersect(region)).collect::<Vec<_>>();
        let cells=if cells.len()>1 {cells}else {vec![region]};
        let declared=scene.declare(r,placements,declaration,|scene,r,accepted| cells.iter().try_for_each(|cell|
            evaluate(&mut Evaluator {cache:&mut *self,scene:&mut *scene,packet,r:&mut *r,encoder:&mut *encoder,
            region:(*cell).into(),declared:region.into(),input,tiled,unit:&mut unit,accepted:&mut *accepted,previous_motion:None,retained,approximate:false,preview,class})));
        self.declaring=false;
        let placeholders=self.output.drain(used.len()..).map(|image|image.bytes()).sum::<u64>();
        self.output_charge.resize(self.output_charge.bytes()-placeholders);
        self.used.truncate(used.len());self.used.clone_from_slice(&used);
        declared
    }
    #[expect(clippy::too_many_arguments,reason="A parent unit accepts the declaration of the roots it evaluates and the source writes it streams")]
    pub(super) fn accept_parent(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,region:PixelRect,
        requests:&[(SourceTarget,SourceRequest)],retained:u64,tiled:bool,roots:&[graph::Node],target:Root,preview:bool,class:Class,objects:Class,allowance:crate::frame_demand::Allowance,closed:Option<&crate::residency::Blocked>,encoder:&mut submission::CommandEncoder,
    )->Result<Result<pages::Accepted,Option<crate::residency::Blocked>>,GpuRasterError> {
        let interest=self.parent_interest(region);
        let selection=Selection {roots:roots.to_vec(),target,detail:self.detail(r,packet)};
        {
            let mut store=self.pages.lock().unwrap();
            if let Some(held)=store.streaming(&interest)? {
                if store.selects(&held,&selection) {return Ok(Ok(held));}
                if !class.demanded() {return Ok(Err(None));}
                store.finish_inputs(&held);
            }
        }
        let root=self.graph.root.clone().unwrap();
        let input=unit_plan(self.input_plan(packet.scene),packet.scene,region,tiled,Some(self.graph.objects()));
        let expected=scene.scale_pages.lock().unwrap().expected().cloned().ok_or(GpuRasterError::Invariant("signature frame is missing or inconsistent"))?;
        let native=match self.declare_unit(scene,r,packet,expected,region,input,tiled,preview,retained,class,encoder,
            |compositor|roots.iter().try_for_each(|root|compositor.evaluate_root(root,Root::Store).map(drop))) {
            Err(GpuRasterError::Waiting(waiting))=>return Ok(Err(Some(waiting.need().clone()))),
            Err(GpuRasterError::SourceWorkingSetExceeded|GpuRasterError::NotReady)=>return Ok(Err(None)),
            native=>native?,
        };
        let (sources,mut stream)=match self.plan_writes(scene,r,packet,encoder,requests,class) {
            Err(GpuRasterError::Waiting(waiting))=>return Ok(Err(Some(waiting.need().clone()))),
            Err(GpuRasterError::NotReady)=>return Ok(Err(None)),
            planned=>planned?,
        };
        stream.selection=Some(selection);
        let mut areas=if target==Root::Store {roots.iter().map(|node|(self.page_key(node.clone(),region),region)).collect()}else {Vec::new()};
        areas.extend(self.held_halves(region).into_iter().map(|(key,cell,_)|(key,cell)));
        areas.extend(sources);
        let contact=self.contact_target();
        let cost=root.cost_with(|id|scene.scale_sources.is_known_empty_paint(r,id,contact));
        let scratch=if cost.0==0 || roots.iter().all(|node|self.graph.fused_transform(r,node)) {0}else {cost.1 as usize+1};
        self.accept_working(scene,r,interest,areas,native,[scratch,0],input,tiled,class,objects,allowance,closed,stream,encoder)
    }
    fn plan_writes(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,
        requests:&[(SourceTarget,SourceRequest)],class:Class,
    )->Result<(Vec<(pages::Key,PixelRect)>,Stream),GpuRasterError> {
        if !self.pages.same(&scene.scale_pages) {self.pages=scene.scale_pages.clone();}
        let planned=requests.iter().map(|(id,request)|cell_plan::Planned {id:*id,frame:source_frame(Some(&scene.scale_sources),packet.scene,*id),required:request.required.clone()}).collect::<Vec<_>>();
        let (mut areas,mut stream,mut seen)=(Vec::<(pages::Key,PixelRect)>::new(),Stream::default(),BTreeSet::new());
        for cell_plan::Write {page,source:id,coordinate} in cell_plan::writes(&planned) {
            if !seen.insert((id,coordinate)) {continue;}
            let plan=requests.iter().find(|(source,_)|*source==id).map(|(_,request)|request.plan).unwrap();
            let source=&scene.scale_sources.entries[&id];
            let plan_level = plan.level as u32;
            let region=page_rect(coordinate).intersect(PixelRect::full(source.valid_extent(plan_level)));
            if region.is_empty() {continue;}
            let key=source.key(r,id,plan_level,coordinate.map(|value|value>>plan_level));
            match areas.iter_mut().find(|(held,_)|*held==key) {Some((_,area))=>*area=area.union(region),None=>areas.push((key.clone(),region))}
            if self.pages.lock().unwrap().has(&key,region,pages::Accuracy::Display,plan_level) {continue;}
            stream.push(page,self.declare_write(scene,r,packet,encoder,id,plan,coordinate,class)?)?;
        }
        Ok((areas,stream))
    }
    fn abort_working(&mut self,held:Vec<(pages::Key,pages::Held)>,recycled:&[pages::Key],acceptance:&pages::Accepted) {
        drop(held);
        self.cohort=Default::default();
        let mut pages=self.pages.lock().unwrap();
        pages.release_unwanted(recycled);
        pages.finish_inputs(acceptance);
    }
    #[expect(clippy::too_many_arguments,reason="Accepted output, inputs, scratch and streamed source writes share one working reservation")]
    pub(super) fn accept_working(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,interest:pages::Interest,areas:Vec<(pages::Key,PixelRect)>,
        native:super::super::sources::Inputs,scratch:[usize;2],plan:display_mips::Plan,tiled:bool,class:Class,objects:Class,allowance:crate::frame_demand::Allowance,
        closed:Option<&crate::residency::Blocked>,mut stream:Stream,_encoder:&mut submission::CommandEncoder,
    )->Result<Result<pages::Accepted,Option<crate::residency::Blocked>>,GpuRasterError> {
        let acceptance=self.pages.lock().unwrap().accept_version(&interest)?;
        let native=native.for_unit(acceptance.input_unit())?;
        if self.pages.lock().unwrap().holds(&acceptance,&native,&areas) {
            if !stream.pending() && self.pages.lock().unwrap().held_refusal(&acceptance).is_none() {return Ok(Ok(acceptance));}
            self.pages.lock().unwrap().finish_inputs(&acceptance);
        }
        #[cfg(test)]
        crate::test_support::PassCounts {unit_acceptances:1,..Default::default()}.record();
        let workspace=self.cohort.workspace(&r.source_tiles.borrow(),stream.steps.iter().map(|step|&step.native));
        let writes=stream.scratch();
        let pooled=if tiled {[scratch[0].max(writes[0]),scratch[1].max(writes[1])]}else {writes};
        let shortfall=|scene:&Scene,pooled:[usize;2]|pooled.into_iter().enumerate().map(|(scalar,count)| {
            let format=if scalar==0 {r.device.working_format()}else {r.device.scalar_format()};
            let available=scene.used.iter().enumerate().filter(|(index,used)|!used.occupied() && scene.pool[*index].texture.format()==format).count();
            count.saturating_sub(available) as u64*super::super::scratch_page_bytes(format)
        }).sum::<u64>();
        let display_scratch=if tiled {0}else {
            let available=self.used.iter().enumerate().filter(|(index,used)|!used.occupied() && self.output[*index].plan.size==plan.size).count();
            scratch[0].saturating_sub(available) as u64*plan.size.map(u64::from).into_iter().product::<u64>()*16
        };
        let keys=areas.iter().map(|(key,_)|key.clone()).collect::<std::collections::HashSet<_>>();
        let (mut held,mut missing,mut bytes)=self.pages.lock().unwrap().reserve_inputs(&keys.into_iter().collect::<Vec<_>>());
        let native_bytes=native.additional_bytes(&r.source_tiles.borrow())+workspace;
        let display=&r.scene_tiers.display;
        let scratch_bytes=shortfall(scene,pooled)+display_scratch;
        let wanted=(native_bytes+bytes+scratch_bytes).saturating_sub(display.headroom(class).min(display.grant().saturating_sub(display.used())));
        let mut recycled=Vec::new();
        if wanted!=0 && bytes!=0 {
            let siblings=self.siblings(&areas);
            let taken=self.pages.lock().unwrap().recycle(&mut missing,wanted,self.window,&siblings);
            recycled.extend(taken.iter().map(|(key,_)|key.clone()));
            held.extend(taken);
            bytes=missing.iter().map(pages::Key::bytes).sum();
        }
        let asks=[(display,native_bytes+bytes+scratch_bytes),(&self.pages.lock().unwrap().tier(),bytes),(&scene.tiers.gpu,scratch_bytes)];
        if let Some(closed)=closed.filter(|closed|class>=closed.class() && asks.iter().any(|(tier,ask)|closed.refuses(tier,*ask))) {
            self.abort_working(held,&recycled,&acceptance);
            return Ok(Err(Some(closed.clone())));
        }
        let refusal=if native.objects().is_empty() {None}else {match scene.object_results.admit(r,objects,native.objects(),None) {
            Ok(refusal)=>refusal,
            Err(error)=>{self.abort_working(held,&recycled,&acceptance);return Err(error);}
        }};
        let (mut reservations,mut refused,mut funded)=(None,None,None);
        let mut context=(&mut *self,&mut *scene,&mut held,&mut reservations,&mut refused,&mut funded);
        let result=native.accept(r,&mut context,|(cache,scene,_,reservations,refused,_),r,_| {
            let mut native=r.admit_display(Some(scene),class,native_bytes+bytes+scratch_bytes,allowance).map_err(|blocked|**refused=Some(blocked)).ok()?;
            let store=cache.pages.lock().unwrap().tier();
            let pages=native.admit_within(&store,bytes).map_err(|blocked|**refused=Some(blocked)).ok()?;
            let scratch=native.admit_within(&scene.tiers.gpu,scratch_bytes).map_err(|blocked|**refused=Some(blocked)).ok()?;
            **reservations=Some((pages,scratch));
            Some(native)
        },|(cache,scene,held,reservations,..),r| {
            let (pages,scratch_reservation)=reservations.as_mut().unwrap();
            let mut leases=Vec::new();
            let scratch_limit=scene.pool_bytes()+scratch_bytes;
            for (scalar,count) in pooled.into_iter().enumerate() {for _ in 0..count {
                let slot=scene.reserve_with_reserved(r,scalar!=0,scratch_limit,scratch_reservation)?;leases.push(scene.used[slot].lease(slot));
            }}
            if !tiled {for _ in 0..scratch[0] {leases.push(cache.allocate_reserved(r,plan,scratch_reservation)?);}}
            for key in missing {
                let mut store=cache.pages.lock().unwrap();
                let image=store.claim_reserved(r,key.clone(),cache.window,class,pages)?;
                if cache.optional(&key) {store.set_optional(&key);}
                held.push((key,image));
            }
            Ok(std::mem::take(*held))
        },|(_,_,_,reservations,_,funded),_,mut native| {reservations.take();**funded=native.split(workspace);Ok(())});
        let handle=acceptance.clone();
        let result=result.and_then(|accepted| {
            let Some((images,mut sources))=accepted else {return Err(GpuRasterError::NotReady);};
            if let Some(refusal)=refusal.clone() {sources.fall_back_objects(refusal);}
            let images=images.into_iter().collect::<std::collections::HashMap<_,_>>();
            let inputs=areas.into_iter().map(|(key,area)| {let image=images[&key].clone();(key,area,image)}).collect();
            stream.workspace=funded.take();
            if stream.pending() {stream.cohort=std::mem::take(&mut self.cohort);}
            for step in &mut stream.steps {step.pins=step.native.hit_leases(&r.source_tiles.borrow());}
            let mut pages=self.pages.lock().unwrap();pages.accept(&interest,inputs,acceptance)?;
            pages.hold_inputs(&handle,sources)?;pages.hold_stream(&handle,stream)
        });
        if result.is_err() {self.abort_working(held,&recycled,&handle);}
        #[cfg(test)]
        if result.is_ok() {crate::test_support::PassCounts {unit_admissions:1,..Default::default()}.record();}
        match result {Ok(())=>Ok(Ok(handle)),Err(GpuRasterError::Waiting(waiting))=>Ok(Err(refused.or_else(||Some(waiting.need().clone())))),
            Err(GpuRasterError::SourceWorkingSetExceeded|GpuRasterError::NotReady)=>Ok(Err(refused)),Err(error)=>Err(error)}
    }
    pub(super) fn request_ready_in(pages:&mut pages::Store,scene:&Scene,r:&WgpuRasterizer,id:SourceTarget,request:&SourceRequest,same_paint:bool)->bool {
        let source=&scene.scale_sources.entries[&id];
        let level=request.plan.level;
        let level_u32 = level as u32;
        let mut key=None::<pages::Key>;
        request.required.regions.iter().all(|area|pages::coordinates(*area,level).all(|coordinate| {
            let key=match &mut key {Some(key)=>{key.coordinate=coordinate;key},None=>key.insert(source.key(r,id,level_u32,coordinate))};
            let region=key.plan().bounds.intersect(*area).intersect(PixelRect::full(key.extent));
            region.is_empty() || if same_paint {pages.get_same_paint(key,region,level_u32,Class::Visible).is_some()}
                else {pages.get(key,region,pages::Accuracy::Display,level_u32,Class::Visible).is_some()}
        }))
    }
    pub(super) fn source_ready(&self,scene:&Scene,r:&WgpuRasterizer,id:SourceTarget,request:&SourceRequest)->bool {
        Self::request_ready_in(&mut self.pages.lock().unwrap(),scene,r,id,request,false)
    }
    pub(super) fn sources_ready(&self,scene:&Scene,r:&WgpuRasterizer,requests:&[(SourceTarget,SourceRequest)])->bool {
        if requests.is_empty() {return true;}
        let mut pages=self.pages.lock().unwrap();
        requests.iter().all(|(id,request)|Self::request_ready_in(&mut pages,scene,r,*id,request,false))
    }
    pub(super) fn streaming(&self,region:PixelRect)->Result<bool,GpuRasterError> {Ok(self.pages.lock().unwrap().streaming(&self.parent_interest(region))?.is_some())}
    #[expect(clippy::too_many_arguments,reason="A cell streams its declared source writes into the pages its admission holds")]
    pub(super) fn stream_sources(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,handle:&pages::Accepted,
        requests:&[(SourceTarget,SourceRequest)],class:Class,optional:bool,budget:&mut WorkBudget,finer:Option<&Cache>,outer:Option<&mut ReadyUnits>,
    )->Result<Streamed,GpuRasterError> {
        let mut stream=self.pages.lock().unwrap().take_stream(handle)?;
        let class=stream.class.map_or(class,|held|held.min(class));
        if stream.class.is_some_and(|held|class<held) {
            self.pages.lock().unwrap().restamp_inputs(handle,class)?;
            for accepted in stream.steps.iter_mut().filter_map(|step|step.acquired.as_mut()) {accepted.raise(r,class);}
        }
        stream.class=Some(class);
        let streamed=self.stream_steps(scene,r,packet,encoder,&mut stream,class,optional,budget,finer,outer);
        let pending=stream.pending();
        self.pages.lock().unwrap().hold_stream(handle,stream)?;
        let declarations=self.declarations();
        match streamed? {
            Some(Streamed::Refused(need))=>{self.pages.lock().unwrap().finish_inputs(handle);Ok(Streamed::Refused(need))},
            Some(stopped)=>Ok(stopped),
            None if pending=>Ok(Streamed::Waiting(None)),
            None if self.sources_ready(scene,r,requests)=>Ok(Streamed::Complete),
            None=>{self.pages.lock().unwrap().finish_inputs(handle);Ok(Streamed::Waiting(waiting_on(scene,r,declarations,&GpuRasterError::NotReady)))},
        }
    }
    #[expect(clippy::too_many_arguments,reason="A stream records its steps with the frame's scene, encoder and budget")]
    fn stream_steps(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,stream:&mut Stream,
        class:Class,optional:bool,budget:&mut WorkBudget,finer:Option<&Cache>,mut outer:Option<&mut ReadyUnits>,
    )->Result<Option<Streamed>,GpuRasterError> {
        if budget.source_pages_for(class,optional)==0 {return Ok(None);}
        let declarations=self.declarations();
        let stopped=|scene:&Scene,r:&WgpuRasterizer,error:GpuRasterError|match error {
            GpuRasterError::Waiting(waiting)=>Streamed::Refused(waiting.need().clone()),error=>Streamed::Waiting(waiting_on(scene,r,declarations,&error)),
        };
        let mut waiting=None;
        let yields=|r:&WgpuRasterizer|class!=Class::Authored && r.moving_decode.as_ref().is_some_and(|(_,queue)|queue.awaits(Class::Authored));
        let (mut batch,mut batch_jobs,mut batch_source_jobs,mut unit_ends)=(Vec::<(usize,Unit,[u32;2],u64)>::new(),Vec::new(),Vec::new(),Vec::<usize>::new());
        let mut placed=None;
        let mut flush=|cache:&mut Self,scene:&mut Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,stream:&mut Stream,
                   batch:&mut Vec<(usize,Unit,[u32;2],u64)>,batch_jobs:&mut Vec<Job>,batch_source_jobs:&mut Vec<std::ops::Range<usize>>,
                   unit_ends:&mut Vec<usize>,index:&mut usize|->Result<(),GpuRasterError> {
            if batch.is_empty() {return Ok(());}
            #[cfg(test)]
            crate::scene::sources::assert_reading("job encoding");
            if let Err(error)=scene.encode_batch(r,encoder,None,batch_jobs,batch_source_jobs,unit_ends,None) {
                for (step_index,unit,_,_) in batch.drain(..).rev() {stream.steps[step_index].acquired=Some(unit.sources);}
                batch_jobs.clear();batch_source_jobs.clear();unit_ends.clear();
                return Err(error);
            }
            let submission=encoder.submission();
            let mut removed=Vec::with_capacity(batch.len());
            let refining=finer.is_some_and(|finer|finer.plan.level==0 && refinement::refines_at(r,packet.view));
            let owed=finer.map(|finer|finer.owes_native(refining,batch.iter().map(|(_,_,page,_)|pages::bounds(*page,0,cache.plan.extent)))).unwrap_or_default();
            let placed=owed.iter().any(|&owed|owed).then(||placed.get_or_insert_with(||finer.unwrap().placed_sources()) as &BTreeSet<pages::PlacedSource>);
            for (slot,(step_index,mut unit,page,bytes)) in batch.drain(..).enumerate() {
                #[cfg(test)]
                for write in &unit.pages {crate::test_support::record_source_preparation((write.key.source.unwrap(),write.key.level,[write.region.min_x()/PAGE_SIZE,write.region.min_y()/PAGE_SIZE]));}
                stream.cohort.read(&unit.sources,&submission);
                if let (Some(finer),Some(placed))=(finer.filter(|_|owed.get(slot).copied().unwrap_or(false)),placed) {
                    let cell=pages::bounds(page,0,cache.plan.extent);
                    let sources:Vec<_>=unit.pages.iter().filter_map(|write| {
                        let recorded=write.recorded()?.clone();
                        let id=write.key.source?;
                        let placement=unit.sources.placement(id).ok()?;
                        Some(((id,placement.frame,[placement.bounds.width(),placement.bounds.height()]),recorded))
                    }).collect();
                    if !sources.is_empty() && sources.len()==stream.steps[step_index].writes.len() && sources.iter().all(|(source,_)|placed.contains(source)) {
                        let verified=unit.pages.iter().find_map(pages::Write::frame).map(Arc::downgrade).unwrap_or_default();
                        cache.paired.retain(|pair|!(pair.region==cell && pair.shares_source(&sources)));
                        let held=r.source_tiles.borrow().stand(unit.sources.to_vec());
                        cache.paired.push(pages::Paired::new(cell,held,bytes,finer.window,finer.plan,sources,verified));
                    }
                }
                std::mem::take(&mut unit.sources).track(encoder);
                unit.commit(cache,scene,encoder);
                removed.push(step_index);
            }
            for step_index in removed.into_iter().rev() {
                stream.steps.remove(step_index);
                if step_index<*index {*index-=1;}
            }
            batch_jobs.clear();batch_source_jobs.clear();unit_ends.clear();
            Ok(())
        };
        loop {
            let mut progressed=false;
            let mut index=0;
            while budget.source_pages_for(class,optional)!=0 && let Some(mut accepted)=stream.steps.get_mut(index).and_then(|step|step.acquired.take()) {
                let ready=match if index==batch.len() {accepted.prepare(r)}else {accepted.prepare_at(r,(!yields(r)).then_some(Class::Prefetch))} {
                    Ok(ready)=>ready,
                    Err(error)=>{
                        stream.steps[index].acquired=Some(accepted);
                        let _=flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index);
                        return Err(error);
                    },
                };
                if !ready {let err=if accepted.failure(r).is_some() {GpuRasterError::NotPublished}else {GpuRasterError::NotReady};stream.steps[index].acquired=Some(accepted);waiting=Some(stopped(scene,r,err));index+=1;continue;}
                if !scene.jobs.is_empty() || outer.as_deref().is_some_and(ReadyUnits::has_uncommitted) {
                    let result=match outer.as_deref_mut() {
                        Some(units)=>self.encode_ready_units(scene,r,encoder,units),
                        None=>scene.encode_jobs_inner(r,encoder,None).inspect_err(|_|scene.discard_unencoded_jobs()),
                    };
                    if let Err(error)=result {
                        stream.steps[index].acquired=Some(accepted);
                        return Err(error);
                    }
                }
                let (page,bytes)=(stream.steps[index].page,stream.steps[index].bytes);
                let reads=r.metrics.display_reduction_reads;
                let (mut unit,mut suffix_flush)=(Unit::default(),false);
                let recorded=(|| {
                    {
                        #[cfg(test)]
                        let _record=crate::scene::sources::record_reads(&accepted);
                        for write in &stream.steps[index].writes {
                            let write_level = write.plan.level as u32;
                            if self.pages.lock().unwrap().has(&write.key,write.region,pages::Accuracy::Display,write_level) {continue;}
                            budget.begin_source(class);
                            let image=self.pages.lock().unwrap().allocated(&write.key,class).ok_or(GpuRasterError::Invariant("a streamed source write has no admitted page"))?;
                            unit.pages.push(self.pages.lock().unwrap().prepare_write(write.key.clone(),write.region,pages::Accuracy::Display,write_level)?);
                            scene.record_write(r,packet,write,&image,&mut unit,&mut accepted)?;
                        }
                    }
                    let (prefix_flush,post_flush)=scene.ordered_flush_flags();
                    suffix_flush=post_flush;
                    if prefix_flush && !batch.is_empty() {
                        flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index)?;
                    }
                    unit.ready(scene,r,encoder,0,class)
                })();
                match recorded {
                    Ok(true)=>{
                        budget.spend((r.metrics.display_reduction_reads-reads).max(u64::from(PAGE_SIZE).pow(2)));
                        let base=batch_jobs.len();
                        batch_jobs.append(&mut scene.jobs);
                        batch_source_jobs.extend(scene.source_jobs.drain(..).map(|range|range.start+base..range.end+base));
                        unit.sources=accepted;batch.push((index,unit,page,bytes));unit_ends.push(batch_jobs.len());
                        index+=1;progressed=true;
                        if suffix_flush {flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index)?;}
                    },
                    other=>{
                        scene.discard_unencoded_jobs();
                        stream.steps[index].acquired=Some(accepted);
                        match other {
                            Ok(false)=>{
                                let err=if stream.steps[index].acquired.as_ref().is_some_and(|a|a.failure(r).is_some()) {GpuRasterError::NotPublished}else {GpuRasterError::NotReady};
                                flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index)?;
                                waiting=Some(stopped(scene,r,err));index+=1;
                            },
                            Err(error@(GpuRasterError::NotReady|GpuRasterError::NotPublished|GpuRasterError::Waiting(_)))=>{
                                flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index)?;
                                return Ok(Some(stopped(scene,r,error)));
                            },
                            Err(error)=>{
                                let _=flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index);
                                return Err(error);
                            },
                            Ok(true)=>unreachable!(),
                        }
                    },
                }
            }
            flush(self,scene,r,encoder,stream,&mut batch,&mut batch_jobs,&mut batch_source_jobs,&mut unit_ends,&mut index)?;
            if budget.yields(class,optional) {break;}
            let mut ahead=stream.steps.iter().map_while(|step|step.acquired.as_ref().map(|_|step.bytes)).sum::<u64>()+self.paired.iter().map(|pair|pair.bytes).sum::<u64>();
            let mut credit=stream.cohort.spare_credit(&r.source_tiles.borrow(),stream.steps.iter().filter(|step|step.acquired.is_none()).map(|step|&step.native));
            for (index,step) in stream.steps.iter_mut().enumerate().skip_while(|(_,step)|step.acquired.is_some()) {
                if budget.yields(class,optional) || ahead>=super::super::sources::ARRAY_BYTES || index!=0 && yields(r) {break;}
                let (bytes,need)={let cache=r.source_tiles.borrow();(step.native.additional_bytes(&cache),step.native.uncovered_bytes(&cache,&mut credit))};
                let drawn=if need==0 {None}else {match stream.workspace.as_mut().and_then(|workspace|workspace.split(need)) {
                    Some(drawn)=>Some(drawn),
                    None if ahead!=0 || progressed=>break,
                    None=>return Ok(Some(match stream.cohort.in_flight() {
                        Some(read)=>Streamed::Waiting(Some(crate::frame_demand::UnitWait::input(crate::frame_demand::Producer::Gpu(read)))),
                        None=>Streamed::Refused(r.scene_tiers.display.wanting(class,need)),
                    })),
                }};
                let acquired=step.native.acquire_in(r,class,&stream.cohort);drop(drawn);
                let acquired=acquired?;
                if index==0 {acquired.prepare(r)?;}else {acquired.prepare_at(r,Some(Class::Prefetch))?;}
                step.pins.clear();step.acquired=Some(acquired);step.bytes=bytes;ahead+=bytes;progressed=true;
            }
            if !progressed || budget.source_pages_for(class,optional)==0 {break;}
        }
        if stream.steps.is_empty() {stream.workspace=None;self.cohort.merge(std::mem::take(&mut stream.cohort));return Ok(None);}
        Ok(if budget.source_pages_for(class,optional)==0 {None}else {waiting.or(Some(Streamed::Paired))})
    }
    #[expect(clippy::too_many_arguments,reason="A source write names its layer, level page and native coordinate")]
    fn declare_write(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,
        id:SourceTarget,plan:display_mips::Plan,coordinate:[u32;2],class:Class,
    )->Result<SourceWrite,GpuRasterError> {
        let source=&scene.scale_sources.entries[&id];
        let plan_level = plan.level as u32;
        let region=page_rect(coordinate).intersect(PixelRect::full(source.valid_extent(plan_level)));
        let key=source.key(r,id,plan_level,coordinate.map(|value|value>>plan_level));
        let derived=(0..plan_level).rev().find_map(|level| {
            let input=source.key(r,id,level,coordinate.map(|value|value>>level));
            self.pages.lock().unwrap().get(&input,region,pages::Accuracy::Display,plan_level,class).map(|image|(input,image))
        });
        let (phase,material)=(source.phase,source.watercolor.is_some() && source.raw_material);
        let scratch=if derived.is_some() {[0,0]}else if matches!(id,SourceTarget::Coverage(_)) {[0,usize::from(phase!=[0;2])]}
            else {[usize::from(phase!=[0;2])*2+usize::from(source.watercolor.is_some())*(1+super::super::WATERCOLOR_STENCIL.len())+usize::from(material)*12,0]};
        let mut native=super::super::sources::Inputs::default();
        native.source_placement(id,scene.reduced_placement(packet,id,phase))?;
        if derived.is_none() {
            let expected=scene.scale_pages.lock().unwrap().expected().cloned().ok_or(GpuRasterError::Invariant("signature frame is missing or inconsistent"))?;
            let declaration=super::super::sources::Declaration::scene(expected,Some(encoder.submission()));
            native=scene.declare(r,native,declaration,|scene,r,accepted| {
                let output=scene.reserve(r)?;let output=scene.pool[output].view.clone();
                scene.reduce_source(r,packet,id,key.plan(),&output,coordinate,accepted)
            })?;
        }
        Ok(SourceWrite {id,plan,coordinate,region,key,derived,native,scratch})
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_source(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,
        id:SourceTarget,request:SourceRequest,class:Class,allowance:crate::frame_demand::Allowance,budget:&mut WorkBudget,
    )->Result<Prepared,GpuRasterError> {
        if !self.pages.same(&scene.scale_pages) {self.pages=scene.scale_pages.clone();}
        let SourceRequest {plan,required,covered}=request;
        let source=&scene.scale_sources.entries[&id];
        let plan_level = plan.level as u32;
        let candidates=nearest_pages(required.bounds().intersect(plan.bounds),work_view(packet,0),budget.source_pages(class),std::iter::empty(),|coordinate| {
            let region=page_rect(*coordinate).intersect(PixelRect::full(source.valid_extent(plan_level)));
            let key=source.key(r,id,plan_level,coordinate.map(|value|value>>plan_level));
            required.intersects(region) && region.intersect(covered).is_empty()
                && self.pages.lock().unwrap().get(&key,region,pages::Accuracy::Display,plan_level,class).is_none()
        });
        let mut ready=Vec::new();let mut handles=Vec::new();let mut prepared=Prepared::default();
        for coordinate in candidates {
            if budget.source_pages(class)==0 {break;}
            budget.begin_source(class);
            let source=&scene.scale_sources.entries[&id];
            let region=page_rect(coordinate).intersect(PixelRect::full(source.valid_extent(plan_level)));
            if region.is_empty() {continue;}
            let interest=source.interest(r,id,plan,region,self.evaluation);
            let mut write=match self.declare_write(scene,r,packet,encoder,id,plan,coordinate,class) {
                Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>continue,Err(GpuRasterError::NotPublished)=>{prepared.unpublished=true;continue;},write=>write?,
            };
            let mut areas=vec![(write.key.clone(),region)];
            if let Some((input,_))=&write.derived {areas.push((input.clone(),region));}
            let handle=match self.accept_working(scene,r,interest,areas,std::mem::take(&mut write.native),write.scratch,plan,true,class,Class::Prefetch,allowance,None,Stream::default(),encoder)? {
                Ok(handle)=>handle,Err(refusal)=>{prepared.refusal=prepared.refusal.or(refusal);continue;},
            };
            let image=self.pages.lock().unwrap().allocated(&write.key,class).expect("accepted source page");
            let mut unit=Unit::default();
            unit.pages.push(self.pages.lock().unwrap().prepare_write(write.key.clone(),region,pages::Accuracy::Display,plan_level)?);
            let mut sources=self.pages.lock().unwrap().take_inputs(&handle)?;
            let start=scene.jobs.len();let reads=r.metrics.display_reduction_reads;
            let result=(|| {
                #[cfg(test)]
                let _record=crate::scene::sources::record_reads(&sources);
                scene.record_write(r,packet,&write,&image,&mut unit,&mut sources)?;
                unit.ready(scene,r,encoder,start,class)
            })();
            unit.sources=sources;unit.sources.check_unit(handle.input_unit())?;
            match result {
                Ok(true)=>{
                    #[cfg(test)] crate::test_support::record_source_preparation((id,plan.level,coordinate));
                    budget.spend((r.metrics.display_reduction_reads-reads).max(u64::from(PAGE_SIZE).pow(2)));
                    ready.push(unit);handles.push(handle);
                },
                stopped@(Ok(false)|Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished))=>{
                    if prepared.waiting.is_none() {
                        let decodes=unit.sources.decodes().into_iter().filter(|key|r.decoding(key)).collect::<Vec<_>>();
                        let err=if unit.sources.failure(r).is_some() {GpuRasterError::NotPublished}else {stopped.err().unwrap_or(GpuRasterError::NotReady)};
                        prepared.waiting=if decodes.is_empty() {waiting_on(scene,r,self.declarations(),&err)}
                            else {Some(crate::frame_demand::UnitWait::Input(crate::frame_demand::Producer::Decode(decodes.into()),allowance))};
                    }
                    if class.demanded() {self.pages.lock().unwrap().hold_inputs(&handle,unit.sources)?;}
                    else {self.pages.lock().unwrap().finish_inputs(&handle);}
                    scene.discard_jobs_from(start);if !r.decode_queue_has_room() {break;}
                },
                Err(GpuRasterError::SourceWorkingSetExceeded)=>{
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);
                },
                Err(error)=>{scene.discard_unencoded_jobs();return Err(error);},
            }
        }
        if !ready.is_empty() {self.encode_units(scene,r,encoder,ready)?;}
        let mut pages=self.pages.lock().unwrap();
        for handle in handles {pages.finish_inputs(&handle);}
        Ok(prepared)
    }
}

pub(super) struct SourceWrite {id:SourceTarget,plan:display_mips::Plan,coordinate:[u32;2],region:PixelRect,key:pages::Key,derived:Option<(pages::Key,pages::Held)>,native:super::super::sources::Inputs,scratch:[usize;2]}
struct Step {page:[u32;2],writes:Vec<SourceWrite>,native:super::super::sources::Inputs,pins:Vec<crate::scene::sources::Lease>,acquired:Option<crate::scene::sources::AcceptedInputs>,bytes:u64}
pub(super) enum Streamed {Complete,Waiting(Option<crate::frame_demand::UnitWait>),Paired,Refused(crate::residency::Blocked)}
#[derive(Clone,PartialEq)]
pub(super) struct Selection {roots:Vec<graph::Node>,target:Root,detail:cell_plan::Detail}
#[derive(Default)]
pub(super) struct Stream {steps:std::collections::VecDeque<Step>,workspace:Option<crate::residency::Reservation>,cohort:crate::scene::sources::Cohort,class:Option<Class>,selection:Option<Selection>}
impl Stream {
    pub(super) fn pending(&self)->bool {!self.steps.is_empty()}
    #[cfg(test)]
    pub(super) fn steps_left(&self)->usize {self.steps.len()}
    pub(super) fn reads_any(&self,views:&[&wgpu::TextureView])->bool {self.steps.iter().any(|step|step.native.reads_any(views))}
    pub(super) fn reads_target(&self,target:SourceTarget)->bool {self.steps.iter().any(|step|step.native.reads_target(target))}
    pub(super) fn selects(&self,selection:&Selection)->bool {self.selection.as_ref()==Some(selection)}
    fn push(&mut self,page:[u32;2],mut write:SourceWrite)->Result<(),GpuRasterError> {
        let native=std::mem::take(&mut write.native);
        match self.steps.back_mut().filter(|step|step.page==page) {
            Some(step)=>{step.native.extend(native)?;step.writes.push(write);},
            None=>self.steps.push_back(Step {page,writes:vec![write],native,pins:Vec::new(),acquired:None,bytes:0}),
        }
        Ok(())
    }
    fn scratch(&self)->[usize;2] {self.steps.iter().flat_map(|step|&step.writes).fold([0;2],|most,write|[most[0].max(write.scratch[0]),most[1].max(write.scratch[1])])}
}

impl Scene {
    pub(in crate::scene) fn source_placements(&mut self,packet:FramePacket<'_>,output:scene::Output)->Result<crate::scene::sources::Inputs,GpuRasterError> {
        let placed=|sources:&Sources,id|(source_frame(Some(sources),packet.scene,id),packet.scene.target_extent(id));
        if self.placement_frame.len()!=packet.scene.targets().count() || packet.scene.targets().any(|id|self.placement_frame.get(&id)
            .is_none_or(|held|{let (frame,extent)=placed(&self.scale_sources,id);held.frame!=frame || held.bounds!=PixelRect::full(extent)})) {
            self.placement_frame=Arc::new(packet.scene.targets().map(|id|{let (frame,extent)=placed(&self.scale_sources,id);(id,super::super::placement::Placement::source(frame,extent))}).collect());
        }
        let overrides=match output {scene::Output::Source(id)=>[(id,self.raw_placement(Default::default(),PixelRect::full(packet.scene.target_extent(id)),packet.scene.target_offset(id)))].into(),_=>Default::default()};
        Ok(crate::scene::sources::Inputs::placed(crate::scene::sources::PlacementSet::new(self.placement_frame.clone(),overrides)))
    }
    fn record_write(&mut self,r:&mut WgpuRasterizer,packet:FramePacket<'_>,write:&SourceWrite,image:&pages::Held,unit:&mut Unit,
        accepted:&mut crate::scene::sources::AcceptedInputs,
    )->Result<(),GpuRasterError> {
        unit.reads.push(image.clone());
        let SourceWrite {id,plan,coordinate,region,..}=*write;
        let Some((_,input))=&write.derived else {
            self.reduce_source(r,packet,id,image.plan,&image.view,coordinate,accepted)?;
            if matches!(id,SourceTarget::Paint(_)) {unit.updates.push((id,1));}
            return Ok(());
        };
        let plan_level = plan.level as u32;
        let input_level = input.plan.level as u32;
        let valid=self.scale_sources.entries[&id].valid_extent(plan_level);
        let bounds=input.plan.bounds;
        let [x,y,width,height]=paint_transform::texel_rect(region.window_local(image.plan.bounds),1<<plan_level);
        let sources=[input.view.clone(),r.empty_view.clone(),r.empty_view.clone(),r.empty_view.clone()];
        let mut values=[0;24];
        values[..8].copy_from_slice(&[x,y,width,height,valid[0].min(bounds.max_x()).saturating_sub(bounds.min_x()),
            valid[1].min(bounds.max_y()).saturating_sub(bounds.min_y()),1<<(plan_level-input_level),(input_level<<8)|8]);
        values[14]=((bounds.min_x() as f32-image.plan.bounds.min_x() as f32)/(1<<input_level) as f32).to_bits();
        values[15]=((bounds.min_y() as f32-image.plan.bounds.min_y() as f32)/(1<<input_level) as f32).to_bits();
        self.jobs.push(Job::Reduce {output:image.view.clone(),sources,values,size:[width,height],kernel:Reduction::Pages,format:image.texture.format()});
        unit.reads.push(input.clone());
        Ok(())
    }
    #[expect(clippy::too_many_arguments,reason="A source page reduction keeps its plan, output, coordinate and accepted inputs explicit")]
    fn reduce_source(&mut self,r:&mut WgpuRasterizer,packet:FramePacket<'_>,id:SourceTarget,plan:display_mips::Plan,output:&wgpu::TextureView,coordinate:[u32;2],
        accepted:&mut crate::scene::sources::AcceptedInputs,
    )->Result<(),GpuRasterError> {
        let handle=packet.scene.source_owner(id).unwrap();
        if matches!(id,SourceTarget::Paint(_)) {self.reduce_color_pages(r,packet,handle,plan,output,&[coordinate],None,[0;2],&BTreeMap::new(),None,accepted)?;}
        else {
            let (mask,coverage)=packet.scene.mask(handle).unwrap();self.reduce_mask_pages(r,mask,coverage,plan,output,&[coordinate],[0;2],accepted)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn copy_reduced_source(&self,r:&WgpuRasterizer,scene:SceneView<'_>,id:SourceTarget,extent:[u32;2],level:u32,
        region:PixelRect,output:&display_mips::Image,encoder:&mut submission::CommandEncoder,
    )->bool {
        let Some(source)=self.scale_sources.entries.get(&id) else {return false;};
        let Some(paint)=scene.source_owner(id).and_then(|owner|scene.paint_source(owner)) else {return false;};
        if !source.has_input || source.blend_space!=layer_core::BlendSpace::Linear || source.tone!=0 || source.extent!=extent || source.raster!=paint.raster.identity()
            || self.scale_pages.lock().unwrap().expected().is_none_or(|frame|frame.preview_for(id).is_some() || frame.capture_for(id).is_some())
            || (source.watercolor.is_some() && !source.raw_material) || source.phase!=crate::scene::page_phase(scene.target_offset(id))
            || source.base!=paint.base.as_ref().map(|base|(base.offset,base.policy))
            || !match (&source.source,paint.base.as_ref().map(|base|base.image.storage())) {(Some(a),Some(b))=>Arc::ptr_eq(a,b),(None,None)=>true,_=>false} {return false;}
        let Some(cache)=r.scale_display.as_ref() else {return false;};
        let mut store=cache.pages.lock().unwrap();
        let inputs=pages::coordinates(region,level as i32).map(|coordinate| {
            let key=source.key(r,id,level,coordinate);let area=key.plan().bounds.intersect(region);
            if area!=region {return None;}
            store.get(&key,area,pages::Accuracy::Display,level,Class::Visible).map(|image|(key,image,area))
        }).collect::<Option<Vec<_>>>();
        let Some(inputs)=inputs else {return false;};
        for (_,image,area) in inputs {
            let [sx,sy,width,height]=paint_transform::texel_rect(area.window_local(image.plan.bounds),1<<level);
            encoder.copy_texture_to_texture(wgpu::TexelCopyTextureInfo {origin:wgpu::Origin3d {x:sx,y:sy,z:0},..image.texture.as_image_copy()},
                wgpu::TexelCopyTextureInfo {origin:wgpu::Origin3d {x:(area.min_x()-output.plan.bounds.min_x())>>level,
                    y:(area.min_y()-output.plan.bounds.min_y())>>level,z:0},..output.texture.as_image_copy()},
                wgpu::Extent3d {width,height,depth_or_array_layers:1});
            image.track(encoder);
        }
        true
    }
    /// Reduce `missing` pages of a layer's levels, or of `placement` of it,
    /// into `output`, whose `plan` lies `shift` pixels before the pages.
    #[expect(clippy::too_many_arguments, reason = "Color reduction keeps source placement, missing pages and GPU output bindings explicit")]
    pub(super) fn reduce_color_pages(
        &mut self, r: &mut WgpuRasterizer, packet: FramePacket<'_>, handle: OccurrenceHandle, plan: display_mips::Plan,
        output: &wgpu::TextureView, missing: &[[u32; 2]], placement: Option<&super::super::placement::Placement>, shift: [i64; 2],
        stale: &BTreeMap<[u32; 2], PixelRect>, slot_masks: Option<&BTreeMap<[u32; 2], u16>>,
        accepted: &mut crate::scene::sources::AcceptedInputs,
    ) -> Result<PixelRect, GpuRasterError> {
        #[cfg(test)] crate::test_support::PassCounts { color_page_reductions: 1, ..Default::default() }.record();
        let level = plan.level as u32;
        let id = packet.scene.source_target(handle).unwrap();
        let held=if placement.is_none() {Some(self.reduced_placement(packet,id,self.scale_sources.entries[&id].phase))}else {None};
        let geometry=placement.or(held.as_deref()).unwrap();
        let phase = geometry.frame.phase;
        let extent = if placement.is_some() { packet.document_extent } else { self.scale_sources.entries[&id].valid_extent(level) };
        let blend_space = if placement.is_some() { packet.blend_space } else { self.scale_sources.entries[&id].blend_space };
        let tone = crate::color_tone(packet.scene, id);
        let phased = geometry.packet(packet);
        let mut changed = PixelRect::EMPTY;
        for &tile in missing {
            if placement.is_none() && phase != [0; 2] && r.watercolor_style(id).is_none()
                && !r.has_stamp_overlay(id)
                && let Some((region, reads)) = self.reduce_shifted_page(r, packet.scene, id, plan, output, tile, phase, shift, extent, blend_space, tone, stale.get(&tile).copied(), accepted)? {
                changed = changed.union(region);
                r.metrics.display_reduction_reads += reads;
                continue;
            }
            let entry = &self.scale_sources.entries[&id];
            let mut scratch = [None; 2];
            let material = if entry.watercolor.is_some() && !entry.raw_material {
                r.paint_layers.iter().find(|layer| layer.id == id)
            } else { None };
            let wet_nearby = Self::watercolor_nearby(r, packet, id, material, tile);
            let stamp_touches = r.stamp_overlay_touches(id, tile);
            let valid = page_rect(tile).intersect(PixelRect::full(extent));
            let side = 1u32 << level;
            let part = if placement.is_none() && phase == [0; 2] {
                stale.get(&tile).copied().map_or(valid, |part| part.intersect(valid))
            } else {
                valid
            };
            if part.is_empty() { continue; }
            let low = [(part.min_x() - valid.min_x()) / side, (part.min_y() - valid.min_y()) / side];
            let high = [(part.max_x() - valid.min_x()).div_ceil(side), (part.max_y() - valid.min_y()).div_ceil(side)];
            let size = [high[0] - low[0], high[1] - low[1]];
            let origin = output_origin(tile, shift, plan);
            if placement.is_none()
                && phase == [0; 2]
                && !wet_nearby
                && stamp_touches
                && level <= display_mips::MAX_LEVEL
                && matches!(
                    output.texture().format(),
                    wgpu::TextureFormat::Rgba32Float | wgpu::TextureFormat::Rgba16Float
                )
                && !(r.preview_contribution && r.has_preview_layer(id))
            {
                let perceptual = blend_space == layer_core::BlendSpace::Perceptual;
                if level > 0 && level <= 2 && !perceptual { accepted.exact_color(r, packet.scene, id, tile)?; }
                let [base, _] = self.color_inputs(r, packet.scene, id, tile, accepted)?;
                let slot_mask = if level > 0 {
                    slot_masks.and_then(|masks| masks.get(&tile).copied()).unwrap_or(0xffff)
                } else {
                    0xffff
                };
                let region = crate::stamp::ResolveRegion {
                    src_origin: low,
                    out_origin: [origin[0] + low[0], origin[1] + low[1]],
                    size,
                    valid_size: [valid.width(), valid.height()],
                    reduce_shift: level,
                    reduce_perceptual: level > 0 && perceptual,
                    slot_mask,
                    tone,
                };
                if self.resolve_stamp_region_into(
                    r,
                    id,
                    tile,
                    base.as_ref().map(|b| &b.view),
                    output,
                    u32::from(level == 0 && perceptual),
                    region,
                )? {
                    changed = changed.union(PixelRect::new(
                        valid.min_x() + low[0] * side,
                        valid.min_y() + low[1] * side,
                        (valid.min_x() + high[0] * side).min(valid.max_x()),
                        (valid.min_y() + high[1] * side).min(valid.max_y()),
                    ));
                    let reads = if slot_mask == 0xffff {
                        u64::from(size[0] * size[1] * side * side)
                    } else {
                        let x0 = low[0] * side;
                        let y0 = low[1] * side;
                        let x1 = high[0] * side;
                        let y1 = high[1] * side;
                        let mut active = 0u64;
                        for bit in 0..16u32 {
                            if (slot_mask & (1u16 << bit)) == 0 {
                                continue;
                            }
                            let sx0 = (bit & 3) * 64;
                            let sy0 = (bit >> 2) * 64;
                            let ix0 = x0.max(sx0);
                            let iy0 = y0.max(sy0);
                            let ix1 = x1.min(sx0 + 64);
                            let iy1 = y1.min(sy0 + 64);
                            if ix1 > ix0 && iy1 > iy0 {
                                active += u64::from((ix1 - ix0) * (iy1 - iy0));
                            }
                        }
                        active
                    };
                    r.metrics.display_reduction_reads += reads;
                    continue;
                }
            }
            let (source, base, input_level, over, empty) = if placement.is_some() || phase != [0; 2] || wet_nearby
                || stamp_touches || (r.preview_contribution && r.has_preview_layer(id))
            {
                let (color, flow, pigment) = match &placement {
                    Some(_) => { let (page, pigment) = self.placed_material_inputs(r, packet, handle, geometry, tile, accepted)?; (page, None, pigment) }
                    None if phase != [0; 2] && r.watercolor_style(id).is_some() =>
                        (self.paint_tile(r, phased, handle, geometry, tile, accepted)?, None, r.empty_view.clone()),
                    None if phase != [0; 2] => { let (color, flow) = self.placed_color(r, packet.scene, id, geometry, tile, accepted)?; (color, flow, r.empty_view.clone()) }
                    None => (self.local_color_tile(r, packet, handle, material, tile, accepted)?, None, r.empty_view.clone()),
                };
                scratch = [Some(color), flow];
                match flow {
                    Some(flow) => (self.pool[flow].view.clone(), self.pool[color].view.clone(), 0, true, false),
                    None => (self.pool[color].view.clone(), pigment, 0, false, false),
                }
            } else {
                let inputs = self.page_inputs(r, packet.scene, id, tile, accepted)?;
                (inputs.source, inputs.base, inputs.level, inputs.over, inputs.empty)
            };
            changed=changed.union(PixelRect::new(valid.min_x()+low[0]*side,valid.min_y()+low[1]*side,
                (valid.min_x()+high[0]*side).min(valid.max_x()),(valid.min_y()+high[1]*side).min(valid.max_y())));
            let mut values = [0; 24];
            values[..8].copy_from_slice(&[
                origin[0]+low[0],
                origin[1]+low[1],
                size[0],
                size[1],
                valid.width(),
                valid.height(),
                1 << (level - input_level),
                u32::from(over) | if empty { 4 } else { 0 } | (input_level << 8)
                    | if placement.is_some() { 128 } else { 0 }
                    | if blend_space == layer_core::BlendSpace::Perceptual { 2 } else { 0 },
            ]);
            values[20] = tone;
            if low!=[0;2] {
                values[7]|=8;
                values[14]=((origin[0]*values[6]) as f32).to_bits();
                values[15]=((origin[1]*values[6]) as f32).to_bits();
            }
            let reads = if values[7] & 4 != 0 { 0 } else { values[6].pow(2) * (1 + (values[7] & 1) + (values[7] >> 7 & 1)) };
            r.metrics.display_reduction_reads += u64::from(size[0] * size[1] * reads);
            let sources = [source, base, r.empty_view.clone(), r.empty_view.clone()];
            self.jobs.push(Job::Reduce { output: output.clone(), sources, values, size, kernel: Reduction::Pages, format: output.texture().format() });
            for slot in scratch.into_iter().flatten() { self.free(slot); }
        }
        Ok(changed)
    }
    fn has_page_preview(r:&WgpuRasterizer,id:SourceTarget,c:[u32;2])->bool {
        r.preview_page(id,c).is_some()
    }
    fn page_inputs(&mut self, r: &WgpuRasterizer, scene: SceneView<'_>, id: SourceTarget, c: [u32; 2], accepted:&mut crate::scene::sources::AcceptedInputs) -> Result<PageInputs, GpuRasterError> {
        let [base,overlay]=accepted.color(r,scene,id,c)?;
        let level=accepted.level(id,RasterPlane::Color,c);
        let over=overlay.is_some();
        let empty=base.is_none() && overlay.is_none();
        let base=base.map(|read|self.read_input(read).uncertified());
        let source=overlay.map(|read|self.read_input(read).uncertified()).or_else(||base.clone()).unwrap_or_else(||r.empty_view.clone());
        Ok(PageInputs { source, base: base.unwrap_or_else(|| r.empty_view.clone()), level, over, empty })
    }
    /// Reduce level page `tile` of a layer whose levels lie `phase` pixels
    /// after its own pages, or of the page only the texels over `stale`.
    /// `None` while a stroke previews a flow that needs its base.
    #[expect(clippy::too_many_arguments, reason = "A shifted reduction keeps its plan, output, phase, frame and stale part explicit")]
    fn reduce_shifted_page(
        &mut self, r: &WgpuRasterizer, scene: SceneView<'_>, id: SourceTarget, plan: display_mips::Plan, output: &wgpu::TextureView,
        tile: [u32; 2], phase: [u32; 2], shift: [i64; 2], extent: [u32; 2], blend_space: layer_core::BlendSpace, tone: u32, stale: Option<PixelRect>,
     accepted:&mut crate::scene::sources::AcceptedInputs) -> Result<Option<(PixelRect, u64)>, GpuRasterError> {
        let side = 1u32 << plan.level;
        let valid = page_rect(tile).intersect(PixelRect::full(extent));
        let size = [valid.width(), valid.height()];
        let count = size.map(|n| n.div_ceil(side));
        let part = stale.map_or(valid, |stale| stale.intersect(valid));
        if part.is_empty() { return Ok(Some((PixelRect::EMPTY, 0))); }
        let low: [u32; 2] = std::array::from_fn(|axis| ([part.min_x(), part.min_y()][axis] - tile[axis] * PAGE_SIZE) / side);
        let high: [u32; 2] = std::array::from_fn(|axis| ([part.max_x(), part.max_y()][axis] - tile[axis] * PAGE_SIZE).div_ceil(side));
        let pages = scene.target_extent(id).map(|n| n.div_ceil(PAGE_SIZE));
        let neighbors:[Option<([u32;2],bool)>;4]=std::array::from_fn(|index| {
            let at=[(index%2) as u32,(index/2) as u32];
            if (0..2).any(|axis|phase[axis]==0 && at[axis]==0) {return None;}
            let [Some(x),Some(y)]=std::array::from_fn(|axis|(tile[axis]+at[axis]).checked_sub(1).filter(|c|*c<pages[axis])) else {return None;};
            Some(([x,y],Self::has_page_preview(r,id,[x,y])))
        });
        if !r.preview_requires_base && neighbors.iter().flatten().any(|(_,preview)|*preview) {return Ok(None);}
        let mut inputs: [Option<PageInputs>; 4] = Default::default();
        for (index,neighbor) in neighbors.iter().enumerate() {
            if let Some((coordinate,_))=neighbor {inputs[index]=Some(self.page_inputs(r,scene,id,*coordinate, accepted)?);}
        }
        let levels:[Option<u32>;4]=inputs.each_ref().map(|input|input.as_ref().filter(|input|!input.empty).map(|input|input.level));
        let cells:BTreeSet<u32>=std::iter::once(1).chain(levels.iter().flatten().map(|level|1<<level)).collect();
        let spans = |axis: usize| {
            let mut spans = BTreeMap::<(bool, [u32; 2]), BTreeMap<u32, [u64; 2]>>::new();
            for texel in low[axis]..high[axis] {
                let length = side.min(size[axis] - texel * side);
                let start = PAGE_SIZE - phase[axis] + texel * side;
                let span = spans.entry((length == side, [start / PAGE_SIZE, (start + length - 1) / PAGE_SIZE])).or_default();
                for &cell in &cells {
                    let snapped = (start + length.min(cell) / 2) & !(cell - 1);
                    let halves = span.entry(cell).or_default();
                    for unit in (snapped..snapped + length).step_by(cell as usize) { halves[(unit / PAGE_SIZE) as usize] += 1; }
                }
            }
            spans
        };
        let [across, down] = [spans(0), spans(1)];
        let mut reads = 0;
        for ((full_x, columns), x) in &across { for ((full_y, rows), y) in &down {
            let touched = (rows[0]..=rows[1]).flat_map(|row| (columns[0]..=columns[1]).map(move |column| (row * 2 + column) as usize));
            let cell = if *full_x && *full_y { 1 << touched.filter_map(|page| levels[page]).max().unwrap_or(0) } else { 1 };
            reads += (0..4).filter(|&page| levels[page].is_some()).map(|page| x[&cell][page % 2] * y[&cell][page / 2]).sum::<u64>();
        }}
        let origin = output_origin(tile, shift, plan);
        let mut values = [0; 24];
        values[..8].copy_from_slice(&[origin[0], origin[1], count[0], count[1], size[0], size[1], side,
            if blend_space == layer_core::BlendSpace::Perceptual { 2 } else { 0 }]);
        values[20] = tone;
        for (word,level) in values[8..12].iter_mut().zip(levels) { *word=level.map_or(0,|level|level|16); }
        values[12..16].copy_from_slice(&[phase[0], phase[1], low[0] | low[1] << 16, high[0] | high[1] << 16]);
        let views: [&wgpu::TextureView; 4] = std::array::from_fn(|i| inputs[i].as_ref().map_or(&r.empty_view, |input| &input.source));
        self.jobs.push(Job::Reduce { output: output.clone(), sources: views.map(Clone::clone), values,
            size: [high[0] - low[0], high[1] - low[1]], kernel: Reduction::Phased, format:output.texture().format() });
        Ok(Some((part, reads)))
    }
    /// Reduce `missing` pages of a mask's levels into `output`, whose `plan`
    /// lies `shift` pixels before the pages.
    #[expect(clippy::too_many_arguments, reason = "Mask reduction keeps missing pages and GPU output bindings explicit")]
    pub(super) fn reduce_mask_pages(
        &mut self, r: &mut WgpuRasterizer, mask: &MaskUse, coverage: &CoverageSource,
        plan: display_mips::Plan, output: &wgpu::TextureView, missing: &[[u32; 2]], shift: [i64; 2],
     accepted:&mut crate::scene::sources::AcceptedInputs) -> Result<PixelRect, GpuRasterError> {
        let level = plan.level as u32;
        let id = SourceTarget::Coverage(mask.source);
        let entry = &self.scale_sources.entries[&id];
        let extent=entry.valid_extent(level);
        let phase=accepted.placement(id)?.frame.phase;
        let default = if mask.inverted { 1. - coverage.default_coverage } else { coverage.default_coverage };
        let mut changed = PixelRect::EMPTY;
        for &tile in missing {
            let mut scratch = (phase != [0; 2]).then(|| self.mask_at(r, mask, coverage, phase.map(i64::from), tile, accepted)).transpose()?;
            let mut mask_scratch = None;
            let source = match scratch {
                Some(slot) => Some(self.pool[slot].view.clone()),
                None => self.mask_page(r,id,coverage,tile, accepted)?.map(|(view, slot)| {
                    mask_scratch = slot;
                    view
                }),
            };
            let valid = page_rect(tile).intersect(PixelRect::full(extent));
            changed = changed.union(valid);
            let size = [valid.width(), valid.height()].map(|n| n.div_ceil(1 << level));
            let origin = output_origin(tile, shift, plan);
            let mut values = [0; 24];
            values[..8].copy_from_slice(&[
                origin[0], origin[1], size[0], size[1], valid.width(), valid.height(), 1 << level,
                match (&source, scratch) { (None, _) => 4, (Some(_), Some(_)) => 0, (Some(_), None) => 32 | if mask.inverted { 64 } else { 0 } },
            ]);
            values[8..12].fill(default.to_bits());
            let sources = [source.unwrap_or_else(|| r.empty_view.clone()), r.empty_view.clone(), r.empty_view.clone(), r.empty_view.clone()];
            self.jobs.push(Job::Reduce { output: output.clone(), sources, values, size, kernel: Reduction::Pages, format:output.texture().format() });
            if let Some(slot) = scratch.take() { self.free(slot); }
            if let Some(slot) = mask_scratch { self.free(slot); }
        }
        Ok(changed)
    }
}

/// The texel of `plan` where page `tile` of levels lying `shift` pixels
/// after the plan begins.
fn output_origin(tile: [u32; 2], shift: [i64; 2], plan: display_mips::Plan) -> [u32; 2] {
    std::array::from_fn(|i| ((i64::from(tile[i] * PAGE_SIZE) + shift[i] - i64::from([plan.bounds.min_x(), plan.bounds.min_y()][i])) >> plan.level) as u32)
}

#[cfg(test)]
mod replacement_tests {
    use super::*;
    use layer_render::CanvasRenderer;

    fn source_renderer(document:&layer_core::Document)->WgpuRasterizer {
        let mut renderer=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        renderer.ensure_document_metadata(document.composition().size,document.scene()).unwrap();
        crate::memory::memory_tests::legacy_scene_frame(&mut renderer,crate::test_support::packet(document.scene(),document.composition().size));
        let mut required=crate::compile::Needs::capture_scene(&renderer,document.scene(),false);
        required.render.extend(crate::startup::SourceKinds::for_scene(document.scene()).pipelines(&renderer.scene_pipelines.source).cloned());
        pollster::block_on(required.prepare(&renderer.compilation)).unwrap();
        renderer
    }
    #[test]
    fn accepted_pages_and_scratch_are_charged_once_before_settle() {
        for tiled in [true,false] {
            let extent=[256;2];
            let document=crate::scene::scale::tests::document_at(extent);
            let mut r=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
            r.ensure_document_metadata(extent,document.scene()).unwrap();
            let frame=crate::test_support::packet(document.scene(),extent);
            crate::memory::memory_tests::legacy_scene_frame(&mut r,frame);
            let mut scene=Scene::new(&r).unwrap();scene.scale_sources.prepare(&r,frame,&[]);
            let plan=display_mips::Plan::at(extent,1);
            let mut cache=Cache::new(&r,Request {plan,evaluation:Evaluation::Display},document.scene().order().len());
            crate::scene::scale::tests::prepare_fixture_frame(&r,frame,&scene);
            cache.prepare_graph(&r,frame,&scene).unwrap();
            let area=plan.bounds;
            let interest=cache.parent_interest(area);let key=interest.key.clone();
            let before=r.scene_tiers.display.used();
            let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
            let accepted=cache.accept_working(&mut scene,&mut r,interest,vec![(key.clone(),area)],
                super::super::super::sources::Inputs::default(),[2,0],plan,tiled,Class::Visible,Class::Visible,crate::frame_demand::Allowance::Fresh,None,Default::default(),&mut encoder).unwrap();
            assert!(accepted.is_ok(),"tiled={tiled}");
            let pages=cache.pages.lock().unwrap().bytes();
            let scratch=if tiled {scene.pool_bytes()}else {cache.output.iter().map(|image|image.plan.size.map(u64::from).into_iter().product::<u64>()*16).sum()};
            assert!(pages>0 && scratch>0,"fixture must allocate pages and scratch, tiled={tiled}");
            assert_eq!(r.scene_tiers.display.used()-before,pages+scratch,"accepted page and scratch reservations must become the child charges, tiled={tiled}");
            r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
        }
    }

    #[test]
    fn a_unit_refused_on_its_scratch_waits_until_its_pages_and_scratch_fit_together() {
        let extent=[256;2];
        let document=crate::scene::scale::tests::document_at(extent);
        let mut r=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        let frame=crate::test_support::packet(document.scene(),extent);
        crate::memory::memory_tests::legacy_scene_frame(&mut r,frame);
        let mut scene=Scene::new(&r).unwrap();scene.scale_sources.prepare(&r,frame,&[]);
        let plan=display_mips::Plan::at(extent,1);
        let mut cache=Cache::new(&r,Request {plan,evaluation:Evaluation::Display},document.scene().order().len());
        crate::scene::scale::tests::prepare_fixture_frame(&r,frame,&scene);
        cache.prepare_graph(&r,frame,&scene).unwrap();
        let area=plan.bounds;
        let interest=cache.parent_interest(area);let key=interest.key.clone();
        let scratch=2*super::super::super::scratch_page_bytes(r.device.working_format());
        r.scene_tiers.display.update_limit(r.scene_tiers.display.used()+key.bytes()+scratch-1);
        let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
        let refused=cache.accept_working(&mut scene,&mut r,interest,vec![(key.clone(),area)],
            super::super::super::sources::Inputs::default(),[2,0],plan,true,Class::Visible,Class::Visible,crate::frame_demand::Allowance::Fresh,None,Default::default(),&mut encoder).unwrap();
        let Err(Some(refused))=refused else {panic!("the page fits but its scratch does not, so the unit is refused");};
        assert!(!refused.fits(),"the refused unit cannot fit once its page reservation is released: {refused:?}");
    }

    fn placed_page_case(transform:layer_core::ImageTransform,offset:[i64;2],native:bool) {
        let extent=[768;2];
        let mut document=crate::scene::scale::tests::document_at(extent);
        let handle=document.scene().order()[0];
        document.artwork.occurrences.get_mut(handle).unwrap().offset=offset;
        let target=document.scene().source_target(handle).unwrap();
        let mut renderer=source_renderer(&document);
        let packet=crate::test_support::packet(document.scene(),extent);
        let mut scene=Scene::new(&renderer).unwrap();scene.ordered=true;
        scene.scale_sources.prepare(&renderer,packet,&[]);
        let geometry=scene.raw_placement(transform,PixelRect::full(extent),offset);
        let mut encoder=submission::CommandEncoder::new(&renderer.device,&Default::default());
        renderer.prepare_uploads(packet,&mut [],&mut encoder).unwrap();
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,packet,&scene);
        let expected=scene.scale_pages.lock().unwrap().expected().unwrap().clone();
        let warm=crate::scene::sources::declare_colors(&renderer,packet.scene,expected.clone(),Some(encoder.submission()),target,PixelRect::full(extent)).unwrap();
        let warm_leases=crate::test_support::prepare_raster(&mut renderer,|r| {
            warm.acquire(r,Class::Visible)
        }).unwrap();
        let geometry=if native {super::super::super::placement::Placement::source(source_frame(Some(&scene.scale_sources),packet.scene,target),extent)}else {geometry};
        let mut placed=super::super::super::sources::Inputs::default();placed.source_placement(target,geometry.clone()).unwrap();
        let declaration=super::super::super::sources::Declaration::scene(expected.clone(),Some(encoder.submission()));
        let requested=scene.declare(&mut renderer,placed,declaration,|scene,r,accepted|scene.placed_color(r,packet.scene,target,&geometry,[0;2],accepted).map(drop))
            .unwrap().for_unit(crate::scene::sources::InputUnit::tile([0;2])).unwrap();
        super::super::super::sources::Inputs::begin_accepted_reads();
        let mut accepted=crate::test_support::prepare_raster(&mut renderer,|r| {
            requested.acquire(r,Class::Visible)
        }).unwrap();
        let geometry=accepted.placement(target).unwrap();
        let actual={let _record=crate::scene::sources::record_reads(&accepted);scene.placed_color(&renderer,packet.scene,target,&geometry,[0;2],&mut accepted)};
        let (actual,flow)=actual.unwrap();assert!(flow.is_none());let _actual=scene.own(actual);
        let actual=scene.pool[actual].texture.clone();
        let reads=super::super::super::sources::Inputs::take_accepted_read_results();
        assert!(reads.iter().map(|(count,_)|count).sum::<usize>()>0,"the placed page must read its source footprint");
        assert!(reads.iter().all(|(_,unexpected)|unexpected.is_empty()),"{reads:?}");
        let mut warm_leases=warm_leases;
        let reference=scene.placed_color(&renderer,packet.scene,target,&geometry,[0;2],&mut warm_leases);
        let (reference,flow)=reference.unwrap();assert!(flow.is_none());let _reference=scene.own(reference);
        let reference=scene.pool[reference].texture.clone();
        let declaration=crate::scene::sources::Inputs::default().for_unit(crate::scene::sources::InputUnit::tile([0;2])).unwrap();let mut accepted=Some(accepted);
        pollster::block_on(scene.complete_capture_plan(&mut renderer,&mut encoder,None,&declaration,&mut accepted,|scene,r,encoder,_|scene.encode_jobs(r,encoder))).unwrap();
        renderer.uploads.finish(&encoder);encoder.submit(&renderer.queue);crate::test_support::complete(&renderer);
        let actual=crate::test_support::float_pixels(&renderer,&actual);
        let reference=crate::test_support::float_pixels(&renderer,&reference);
        for (index,(actual,reference)) in actual.into_iter().zip(reference).enumerate() {
            assert_eq!(actual.map(f32::to_bits),reference.map(f32::to_bits),"pixel {index}");
        }
        drop((accepted,warm_leases));
    }
    #[test]
    fn placed_page_reads_stay_inside_their_accepted_footprint() {
        placed_page_case(Default::default(),[-256,0],true);
    }
    #[test]
    fn subpixel_placement_keeps_its_sampling_halo() {
        placed_page_case(layer_core::ImageTransform::affine(layer_core::Affine([1.,0.,0.,1.,-255.5,0.])),[0;2],false);
    }
    #[test]
    fn scaled_placement_declares_its_page_crossing_sources() {
        placed_page_case(layer_core::ImageTransform::affine(layer_core::Affine([2.,0.,0.,2.,0.,0.])),[-255,-129],false);
    }
    #[test]
    fn subpage_demand_declares_the_complete_output_tile() {
        placed_page_case(Default::default(),[-255,0],true);
    }
    #[test]
    fn graph_fast_path_reads_its_accepted_source_descriptor() {
        let extent=[256;2];let document=crate::scene::scale::tests::document_at(extent);
        let mut renderer=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        let frame=crate::test_support::packet(document.scene(),extent);
        crate::memory::memory_tests::legacy_scene_frame(&mut renderer,frame);
        super::super::super::sources::Inputs::begin_accepted_reads();
        crate::test_support::submit_published(&mut renderer,frame);
        let reads=super::super::super::sources::Inputs::take_accepted_read_results();
        assert!(reads.iter().map(|(count,_)|count).sum::<usize>()>0,"the graph fast path must read its source");
        assert!(reads.iter().all(|(_,unexpected)|unexpected.is_empty()),"{reads:?}");
    }

    #[test]
    fn seeded_accepted_source_reads_stay_inside_the_collected_inputs() {
        use layer_core::raster::*;
        let mut failures=Vec::new();
        for (name,seed,base_offset,material,mask) in [
            ("phase-x",0x0025u32,[0,0],false,false),
            ("phase-y",0x6500,[0,0],false,false),
            ("phase-xy",0x6525,[0,0],false,false),
            ("paint-base",0x6525,[13,29],false,false),
            ("watercolor",0x6525,[0,0],true,false),
            ("mask",0x6525,[0,0],false,true),
            ("placed",0x6525,[0,0],false,false),
            ("placed-watercolor",0x6525,[0,0],true,false),
            ("preview-contribution",0x0000,[0,0],false,false),
        ] {
            let offset=[i64::from(seed&255),i64::from((seed>>8)&255)];
            let extent=[768;2];
            let mut document=crate::scene::scale::tests::document_at(extent);
            let handle=document.scene().order()[0];
            document.artwork.occurrences.get_mut(handle).unwrap().offset=offset;
            crate::scene::scale::tests::paint_mut(&mut document,0).base.as_mut().unwrap().offset=base_offset;
            if material {
                let mut data=RasterData {watercolor:Some(RasterWatercolor {wet_edge:0.9,burnt_edge:0.6,edge_width:8.}),..Default::default()};
                let plane=RasterPlane::WatercolorWetness;
                let tile=RasterTile::backed(TileBlob::encode(plane.descriptor(document.composition().color),&vec![127;256*256]).unwrap());
                for y in 0..3 {for x in 0..3 {data.tiles.insert(TileKey {plane,coordinate:[x,y]},tile.clone());}}
                crate::scene::scale::tests::paint_mut(&mut document,0).raster=RasterRevision::backed(data);
            }
            if name=="preview-contribution" {
                let filter=crate::scene::scale::tests::effect_occurrence(&mut document,layer_core::EffectInstance::new(crate::tests::fixture("threshold").program()),"threshold");
                document.artwork.occurrences.get_mut(filter).unwrap().attachment=layer_core::authored::Attachment::Effect;
                crate::scene::scale::tests::insert_occurrence(&mut document,filter,0);
            }
            let id=if mask {
                let coverage=crate::scene::scale::tests::coverage_mask(&mut document,handle,[0;2],Some(layer_core::Selection::polygon(vec![layer_core::Point::default(),layer_core::Point {x:768.,y:0.},layer_core::Point {x:0.,y:768.}]).unwrap()));
                SourceTarget::Coverage(coverage)
            }else {document.scene().source_target(handle).unwrap()};
            let mut renderer=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
            renderer.ensure_document_metadata(extent,document.scene()).unwrap();
            if material || mask {
                let data=if mask {document.artwork.coverage.get(match id {SourceTarget::Coverage(id)=>id,_=>unreachable!()}).unwrap().raster.wait_data().unwrap()}else {document.scene().paint_source(handle).unwrap().raster.wait_data().unwrap()};
                renderer.publish_cold_raster(id,&data).unwrap();
                assert!(renderer.native_backing(id).is_some());
                if material {assert!(renderer.watercolor_style(id).is_some());}
            }
            let mut frame=crate::test_support::packet(document.scene(),extent);
            crate::memory::memory_tests::legacy_scene_frame(&mut renderer,frame);
            if name=="preview-contribution" {
                let dab=crate::tests::test_dab([384.,384.],[0.02,0.07,0.15,0.63],0.9);
                let mut preview=crate::test_support::dab_batch(id,crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds());
                preview.kind=layer_render::DabBatchKind::Preview;preview.stroke_end=false;
                frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
                crate::test_support::submit_published(&mut renderer,frame);
                crate::test_support::submit_ready(&mut renderer,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),..frame}).unwrap();
                assert!(renderer.preview_contribution && !renderer.preview_requires_base,"real contribution fixture");
                renderer.paint_layers.iter_mut().find(|layer|layer.id==id).unwrap().pages.retain(|page|page.coordinate!=[1,1]);
            }
            let mut scene=Scene::new(&renderer).unwrap();scene.scale_sources.prepare(&renderer,frame,&[]);
            let placed=name.starts_with("placed");
            let plan=display_mips::Plan::at(extent,if placed {0}else {1});
            let mut cache=Cache::new(&renderer,Request {plan,evaluation:Evaluation::Display},1);
            let mut encoder=submission::CommandEncoder::new(&renderer.device,&Default::default());
            renderer.prepare_uploads(frame,&mut [],&mut encoder).unwrap();
            crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
            let expected=scene.scale_pages.lock().unwrap().expected().unwrap().clone();
            let warm=crate::scene::sources::declare_colors(&renderer,frame.scene,expected.clone(),Some(encoder.submission()),id,PixelRect::full(extent)).unwrap();
            let warm_leases=crate::test_support::prepare_raster(&mut renderer,|r| {
                warm.acquire(r,Class::Visible)
            }).unwrap();
            warm.take_reads();
            super::super::super::sources::Inputs::begin_accepted_reads();
            let outcome=if placed {
                let area=page_rect([1,1]);
                crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
                cache.prepare_graph(&renderer,frame,&scene).unwrap();
                let interest=cache.parent_interest(area);let input_level=interest.input_level();let parent=interest.key.clone();
                let placement=scene.raw_placement(Default::default(),PixelRect::full(extent),offset);
                let declaration=super::super::super::sources::Declaration::scene(expected.clone(),Some(encoder.submission()));
                let inputs=scene.declare(&mut renderer,Default::default(),declaration,|scene,r,accepted| {
                    let output=scene.reserve(r)?;let output=scene.pool[output].view.clone();
                    scene.reduce_color_pages(r,frame,handle,parent.plan(),&output,&[[1,1]],Some(&placement),[0;2],&BTreeMap::new(),None,accepted).map(drop)
                }).unwrap();
                assert!(cache.accept_working(&mut scene,&mut renderer,interest,vec![(parent.clone(),area)],inputs,[16,0],plan,true,crate::residency::Class::Visible,crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh,None,Default::default(),&mut encoder).unwrap().is_ok(),"{name}: real native parent must be accepted");
                let image=cache.pages.lock().unwrap().claim(&renderer,parent.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap();
                let mut inputs=cache.pages.lock().unwrap().take_fixture_inputs(&parent,area,input_level);
                let _record=crate::scene::sources::record_reads(&inputs);
                scene.reduce_color_pages(&mut renderer,frame,handle,image.plan,&image.view,&[[1,1]],Some(&placement),[0;2],&BTreeMap::new(),None,&mut inputs).map(drop)
            }else {
                crate::test_support::prepare_raster(&mut renderer,|r| {
                    {let mut work=crate::test_support::work(false);cache.prepare_source(&mut scene,r,frame,&mut encoder,id,SourceRequest {
                        plan,required:page_rect([1,1]).into(),covered:PixelRect::EMPTY,
                    },Class::Prefetch,crate::frame_demand::Allowance::Fresh,&mut work)
                }}).map(drop)
            };
            let reads=super::super::super::sources::Inputs::take_accepted_read_results();
            drop(warm_leases);
            let count=reads.iter().map(|(count,_)|*count).sum::<usize>();
            if name=="phase-x" || name=="phase-y" {assert_eq!(count,2,"{name}");}
            if name=="phase-xy" {assert_eq!(count,4,"{name}");}
            if count==0 || reads.iter().any(|(_,missing)|!missing.is_empty()) || outcome.is_err() {
                failures.push(format!("{name}: seed={seed:#x} offset={offset:?} base={base_offset:?} reads={reads:?} outcome={outcome:?}"));
            }
            renderer.uploads.finish(&encoder);encoder.submit(&renderer.queue);crate::test_support::complete(&renderer);
        }
        assert!(failures.is_empty(),"{}",failures.join("\n"));
    }

    fn native_page(extent:[u32;2],tile:[u32;2],offset:[i64;2],blend:layer_core::BlendSpace,preview:Option<[f32;2]>)->Vec<[f32;4]> {
        let mut document=crate::scene::scale::tests::document_at(extent);
        let root=document.artwork.root;
        document.artwork.compositions.get_mut(root).unwrap().blend=blend;
        let handle=document.scene().order()[0];
        document.artwork.occurrences.get_mut(handle).unwrap().offset=offset;
        let id=document.scene().source_target(handle).unwrap();
        let mut renderer=source_renderer(&document);
        let frame=FramePacket {blend_space:blend,..crate::test_support::packet(document.scene(),extent)};
        let mut reduced=frame;reduced.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
        crate::test_support::submit_published(&mut renderer,reduced);
        if let Some(center)=preview {
            let dab=crate::tests::test_dab(center,[0.02,0.07,0.15,0.63],0.9);
            let mut batch=crate::test_support::dab_batch(id,crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds());
            batch.kind=layer_render::DabBatchKind::Preview;batch.stroke_end=false;
            crate::test_support::submit_ready(&mut renderer,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..reduced}).unwrap();
            assert_eq!(renderer.preview_level,2,"the stroke previews compact pages");
            assert!(renderer.preview_page(id, center.map(|value|value as u32/PAGE_SIZE)).is_some() && renderer.preview_page(id, tile).is_none());
            renderer.preview_requires_base=true;
        }
        let mut scene=Scene::new(&renderer).unwrap();scene.scale_sources.prepare(&renderer,frame,&[]);
        let plan=display_mips::Plan::at(extent,0);
        let mut cache=Cache::new(&renderer,Request {plan,evaluation:Evaluation::Display},1);
        let mut encoder=submission::CommandEncoder::new(&renderer.device,&Default::default());
        renderer.prepare_uploads(frame,&mut [],&mut encoder).unwrap();
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        let expected=scene.scale_pages.lock().unwrap().expected().unwrap().clone();
        let warm=crate::scene::sources::declare_colors(&renderer,frame.scene,expected,Some(encoder.submission()),id,PixelRect::full(extent)).unwrap();
        let warm_leases=crate::test_support::prepare_raster(&mut renderer,|r|warm.acquire(r,Class::Visible)).unwrap();
        warm.take_reads();
        super::super::super::sources::Inputs::begin_accepted_reads();
        crate::test_support::prepare_raster(&mut renderer,|r| {
            let mut work=crate::test_support::work(false);
            cache.prepare_source(&mut scene,r,frame,&mut encoder,id,SourceRequest {plan,required:page_rect(tile).into(),covered:PixelRect::EMPTY},Class::Prefetch,crate::frame_demand::Allowance::Fresh,&mut work)
        }).unwrap();
        let reads=super::super::super::sources::Inputs::take_accepted_read_results();
        assert!(reads.iter().map(|(count,_)|*count).sum::<usize>()>0 && reads.iter().all(|(_,missing)|missing.is_empty()),"{reads:?}");
        renderer.uploads.finish(&encoder);encoder.submit(&renderer.queue);crate::test_support::complete(&renderer);
        drop(warm_leases);
        let key=scene.scale_sources.entries[&id].key(&renderer,id,0,tile);
        let image=cache.pages.lock().unwrap().get(&key,page_rect(tile),pages::Accuracy::Display,0,Class::Visible).expect("the native page must be prepared");
        crate::test_support::float_pixels(&renderer,&image.texture)
    }
    fn assert_one_row_down(phased:&[[f32;4]],aligned:&[[f32;4]]) {
        for y in 1..PAGE_SIZE as usize {for x in [0,3,128,254,255] {
            let at=y*PAGE_SIZE as usize+x;
            assert!(phased[at].iter().all(|value|value.is_finite()),"phased page texel ({x},{y}) must be finite: {:?}",phased[at]);
            assert_eq!(phased[at],aligned[at-PAGE_SIZE as usize],"phased page texel ({x},{y}) must show the pixel one row up");
        }}
    }
    #[test]
    fn a_phased_native_page_reads_only_the_pages_its_texels_cover() {
        let perceptual=layer_core::BlendSpace::Perceptual;
        let page=|offset|native_page([512,256],[1,0],offset,perceptual,Some([96.,96.]));
        assert_one_row_down(&page([0,1]),&page([0,0]));
    }
    #[test]
    fn a_native_texel_beside_a_compact_prediction_reads_its_own_pixel() {
        let perceptual=layer_core::BlendSpace::Perceptual;
        let page=|offset|native_page([512,512],[1,1],offset,perceptual,Some([384.,96.]));
        assert_one_row_down(&page([0,1]),&page([0,0]));
    }
    #[test]
    fn a_texel_phased_on_both_axes_takes_the_level_of_its_own_page() {
        let perceptual=layer_core::BlendSpace::Perceptual;
        let phased=native_page([512,512],[1,1],[1,1],perceptual,Some([384.,96.]));
        let beside=native_page([512,512],[0,1],[0,0],perceptual,Some([384.,96.]));
        for y in 1..PAGE_SIZE as usize {
            assert_eq!(phased[y*PAGE_SIZE as usize],beside[(y-1)*PAGE_SIZE as usize+255],"phased texel (0,{y}) must show the native pixel of the page beside it");
        }
    }
    #[test]
    fn a_linear_phased_native_page_copies_each_pixel() {
        let linear=layer_core::BlendSpace::Linear;
        let page=|offset|native_page([512,256],[1,0],offset,linear,None);
        assert_one_row_down(&page([0,1]),&page([0,0]));
    }

    #[test]
    fn overlapping_source_plan_keeps_accepted_input_leases() {
        let extent=[768,256];
        let mut document=crate::scene::scale::tests::document_at(extent);
        let source=layer_core::color::source::rgba8_source(extent,|_,_|[31,71,113,255]);
        crate::scene::scale::tests::paint_mut(&mut document,0).base=Some(layer_core::authored::PaintBase::new(source.clone().into()));
        let mut renderer=source_renderer(&document);
        let frame=crate::test_support::packet(document.scene(),extent);
        let mut encoder=submission::CommandEncoder::new(&renderer.device,&Default::default());
        let pixels=crate::prepare_image_tile(&source,[1,0],renderer.device.working_space(),&renderer.device.source_samples,None).unwrap();
        Scene::decode_prepared_for(&mut renderer,&mut encoder,&source,[1,0],pixels,crate::scene::sources::SourceUse::Exact,crate::residency::Class::Visible).unwrap();
        renderer.uploads.finish(&encoder);encoder.submit(&renderer.queue);crate::test_support::complete(&renderer);
        let view=renderer.source_tiles.borrow().prepared_view(&source,[1,0]).unwrap().clone();
        let unleased_bytes=renderer.source_tiles.borrow().leased_bytes();
        let lease=renderer.source_tiles.borrow().lease(&view).unwrap();
        let leased_bytes=renderer.source_tiles.borrow().leased_bytes();
        assert!(leased_bytes>unleased_bytes);
        let held=Arc::downgrade(&lease);
        let mut scene=Scene::new(&renderer).unwrap();scene.scale_sources.prepare(&renderer,frame,&[]);
        let id=document.scene().source_target(document.scene().order()[0]).unwrap();
        let before=display_mips::Plan::window(extent,1,PixelRect::new(0,0,512,256));
        let mut cache=Cache::new(&renderer,Request {plan:before,evaluation:Evaluation::Display},document.scene().order().len());
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        cache.prepare_graph(&renderer,frame,&scene).unwrap();
        let key=scene.scale_sources.entries[&id].key(&renderer,id,1,[0;2]);
        let image=cache.pages.lock().unwrap().claim(&renderer,key.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap();
        let parent=cache.page_key(cache.graph.root.clone().unwrap(),before.bounds);
        drop(cache.pages.lock().unwrap().claim(&renderer,parent.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap());
        pages::accept_fixture_inputs(&mut cache.pages.lock().unwrap(),&parent,parent.plan().bounds,Evaluation::Display,vec![(key.clone(),parent.plan().bounds,image)],parent.level as u32);
        pages::hold_fixture_inputs(&mut cache.pages.lock().unwrap(),&key,page_rect([1,0]),Evaluation::Display,vec![lease].into(),key.level as u32);
        assert!(held.upgrade().is_some());
        assert_eq!(renderer.source_tiles.borrow().leased_bytes(),leased_bytes);
        let after=display_mips::Plan::window(extent,1,PixelRect::new(256,0,768,256));
        scene.scale_sources.prepare(&renderer,FramePacket {composite_all:false,..frame},&[]);
        (cache,_)=Cache::select(Some(cache),&renderer,frame,Request {plan:after,evaluation:Evaluation::Display});
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        cache.prepare_graph(&renderer,frame,&scene).unwrap();
        assert!(held.upgrade().is_some(),"overlapping accepted input must remain pinned while its page is incomplete");
        assert_eq!(renderer.source_tiles.borrow().leased_bytes(),leased_bytes);
        assert!(cache.pages.lock().unwrap().get(&key,page_rect([1,0]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).is_none());
        let inputs=cache.pages.lock().unwrap().take_fixture_inputs(&key,page_rect([1,0]),key.level as u32);
        assert_eq!(inputs.len(),1);
        assert!(held.upgrade().is_some());
        drop(inputs);
        assert!(held.upgrade().is_none());
        assert_eq!(renderer.source_tiles.borrow().leased_bytes(),unleased_bytes);

    }

    #[test]
    fn tiled_main_keeps_the_display_overview_source_request() {
        let extent=[4096,2048];
        let mut document=crate::scene::scale::tests::document_at(extent);
        let source=layer_core::color::source::rgba8_source([256;2],|_,_|[31,71,113,255]);
        crate::scene::scale::tests::paint_mut(&mut document,0).base=Some(layer_core::authored::PaintBase::new(source.into()));
        let mut renderer=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        renderer.ensure_document_metadata(extent,document.scene()).unwrap();
        let frame=crate::test_support::packet(document.scene(),extent);
        crate::memory::memory_tests::legacy_scene_frame(&mut renderer,frame);
        let id=document.scene().source_target(document.scene().order()[0]).unwrap();
        renderer.set_transform_preview(Some(&layer_render::TransformPreview::single(1,true,id,None,Default::default()))).unwrap();
        let mut scene=Scene::new(&renderer).unwrap();scene.scale_sources.prepare(&renderer,frame,&[]);
        let mut cache=Cache::new(&renderer,Request {plan:display_mips::Plan::window(extent,0,PixelRect::new(0,0,512,512)),evaluation:Evaluation::Tiled(2)},document.scene().order().len());
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        cache.prepare_graph(&renderer,frame,&scene).unwrap();
        let overview=cache.overview.as_ref().unwrap();
        assert!(overview.evaluation==Evaluation::Display);
        let level=source_plan(overview.plan,source_frame(Some(&scene.scale_sources),document.scene(),id),extent,false,0).level;
        assert!(level>0);
        scene.scale_sources.prepare(&renderer,FramePacket {composite_all:false,..frame},&[]);
        let key=scene.scale_sources.entries[&id].key(&renderer,id,level as u32,[0;2]);
        let held=Arc::new(());
        let parent=overview.page_key(overview.graph.root.clone().unwrap(),page_rect([0;2]));
        let image=cache.pages.lock().unwrap().claim(&renderer,key.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap();
        drop(cache.pages.lock().unwrap().claim(&renderer,parent.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap());
        pages::accept_fixture_inputs(&mut cache.pages.lock().unwrap(),&parent,parent.plan().bounds,Evaluation::Display,vec![(key.clone(),page_rect([0;2]),image)],parent.level as u32);
        pages::hold_fixture_inputs(&mut cache.pages.lock().unwrap(),&key,page_rect([0;2]),Evaluation::Display,vec![held.clone().into()].into(),key.level as u32);
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        cache.prepare_graph(&renderer,frame,&scene).unwrap();
        assert_eq!(Arc::strong_count(&held),2,"tiled main inputs cannot cancel the display overview's accepted source unit");
        assert_eq!(cache.pages.lock().unwrap().take_fixture_inputs(&key,page_rect([0;2]),key.level as u32).len(),1);
    }

    fn partial_source()->(layer_core::Document,Arc<layer_core::color::source::SourceImage>,WgpuRasterizer,pages::Key,wgpu::Texture) {
        let extent=[512;2];
        let mut document=crate::scene::scale::tests::document_at(extent);
        let source=layer_core::color::source::rgba8_source(extent,|x,y|[x as u8,y as u8,83,255]);
        crate::scene::scale::tests::paint_mut(&mut document,0).base=Some(layer_core::authored::PaintBase::new(source.clone().into()));
        let handle=document.scene().order()[0];let id=document.scene().source_target(handle).unwrap();
        let mut previous=source_renderer(&document);
        let frame=crate::test_support::packet(document.scene(),extent);
        let mut encoder=submission::CommandEncoder::new(&previous.device,&Default::default());
        let pixels=crate::prepare_image_tile(&source,[0;2],previous.device.working_space(),&previous.device.source_samples,None).unwrap();
        Scene::decode_prepared_for(&mut previous,&mut encoder,&source,[0;2],pixels,super::super::super::sources::SourceUse::Exact,crate::residency::Class::Visible).unwrap();
        let mut scene=Scene::new(&previous).unwrap();scene.scale_sources.prepare(&previous,frame,&[]);
        crate::scene::scale::tests::prepare_fixture_frame(&previous,frame,&scene);
        let mut cache=Cache::new(&previous,Request {plan:display_mips::Plan::at(extent,1),evaluation:Evaluation::Display},document.scene().order().len());
        let mut work=crate::test_support::work(false);
        cache.prepare_source(&mut scene,&mut previous,frame,&mut encoder,id,SourceRequest {
            plan:display_mips::Plan::at(extent,1),required:page_rect([0;2]).into(),covered:PixelRect::EMPTY,
        },Class::Prefetch,crate::frame_demand::Allowance::Fresh,&mut work).unwrap();drop(work);
        let key=scene.scale_sources.entries[&id].key(&previous,id,1,[0;2]);
        let texture=cache.pages.lock().unwrap().get(&key,page_rect([0;2]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).unwrap().texture.clone();
        let composite=pages::Key {source:None,..key.clone()};
        assert!(cache.pages.lock().unwrap().get(&composite,page_rect([0;2]),pages::Accuracy::Display,composite.level as u32,crate::residency::Class::Visible).is_none(),"raw source pixels cannot satisfy a composite page with the same expression");
        assert!(cache.pages.lock().unwrap().coverage(&composite,page_rect([0;2]),composite.level as u32).written.is_empty());
        assert!(cache.pages.lock().unwrap().get(&key,page_rect([1,0]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).is_none(),"an unwritten chunk sharing the source allocation cannot be sampled");
        previous.uploads.finish(&encoder);encoder.submit(&previous.queue);previous.wait_idle().unwrap();
        previous.scene=Some(scene);previous.scale_display=Some(cache);
        (document,source,previous,key,texture)
    }

    #[test]
    fn dropping_display_keeps_committed_raw_source_pages_with_the_scene() {
        let (document,_,mut renderer,key,_)=partial_source();
        let source={
            let image=renderer.scale_display.as_ref().unwrap().pages.lock().unwrap().get(&key,page_rect([0;2]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).unwrap();
            Arc::downgrade(image.image())
        };
        renderer.scale_display=None;
        let retained=source.upgrade().expect("dropping a display cannot discard the retained scene's committed raw source page");
        assert!(renderer.composition_storage_bytes()>=retained.bytes(),"retained source storage stays reported without a display window");
        let mut scene=renderer.scene.take().unwrap();
        let frame=crate::test_support::packet(document.scene(),document.composition().size);
        scene.scale_sources.prepare(&renderer,FramePacket {composite_all:false,..frame},&[]);
        let mut cache=Cache::new(&renderer,Request {plan:display_mips::Plan::at(document.composition().size,1),evaluation:Evaluation::Display},document.scene().order().len());
        crate::scene::scale::tests::prepare_fixture_frame(&renderer,frame,&scene);
        cache.prepare_graph(&renderer,frame,&scene).unwrap();
        let restored=cache.pages.lock().unwrap().get(&key,page_rect([0;2]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).unwrap();
        assert!(Arc::ptr_eq(&retained,restored.image()),"a new display reuses the committed source allocation without reduction");
        assert!(cache.pages.lock().unwrap().get(&key,page_rect([1,0]),pages::Accuracy::Display,key.level as u32,crate::residency::Class::Visible).is_none());
    }

    #[test]
    fn same_device_replacement_keeps_partial_source_preparation() {
        let (document,source,mut previous,key,texture)=partial_source();
        let id=key.source.unwrap();let color=document.composition().color;
        let frame=crate::test_support::packet(document.scene(),document.composition().size);
        let factory=previous.factory.clone();
        let mut next=WgpuRasterizer::from_factory_inner(factory.clone(),factory.pipeline_device(color),Initialization::Headless).unwrap();
        next.adopt_committed_pages(&mut previous);
        assert!(next.source_tiles.borrow().prepared_view(&source,[0;2]).is_some(),"decoded inputs survive replacement");
        let mut scene=next.scene.take().expect("reduced source progress survives replacement");
        scene.scale_sources.prepare(&next,FramePacket {reset_layers:true,..frame},&[]);
        let cache=next.scale_display.as_ref().unwrap();
        let next_key=scene.scale_sources.entries[&id].key(&next,id,1,[0;2]);
        assert!(next_key==key);
        let kept=cache.pages.lock().unwrap().get(&next_key,page_rect([0;2]),pages::Accuracy::Display,next_key.level as u32,crate::residency::Class::Visible);
        assert_eq!(kept.expect("physical raster reset cannot discard unchanged source preparation").texture,texture);
        assert!(cache.pages.lock().unwrap().get(&next_key,page_rect([1,0]),pages::Accuracy::Display,next_key.level as u32,crate::residency::Class::Visible).is_none());
        assert!(next.source_tiles.borrow().prepared_view(&source,[0;2]).is_some());
    }

    #[test]
    fn region_sources_empty_open_sources_ready_retention_and_pivot_missing_exit() {
        let extent=[1024,512];
        let mut doc=crate::scene::scale::tests::document_at(extent);
        let below=(0..6u32).map(|index| {
            let source=layer_core::color::source::rgba8_source(extent,move|x,y|[((x+index*7)%251) as u8,((y+index*13)%241) as u8,(index*19) as u8,255]);
            let handle=crate::scene::scale::tests::paint_occurrence(&mut doc,"Layer",Some(source));
            doc.artwork.occurrences.get_mut(handle).unwrap().opacity=0.3;
            handle
        }).collect::<Vec<_>>();
        let top=crate::scene::scale::tests::paint_occurrence(&mut doc,"Top",Some(layer_core::color::source::rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
        crate::scene::scale::tests::set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,Some(top));
        fn make_frame(doc:&layer_core::Document,extent:[u32;2])->FramePacket<'_> {
            let mut frame=crate::test_support::packet(doc.scene(),extent);
            frame.composite_all=false;
            frame.view.width_px=extent[0]/2;frame.view.height_px=extent[1]/2;
            frame.view.document_to_surface=[0.5,0.,0.,0.5,0.,0.];
            frame
        }
        crate::test_support::submit_settled(&mut r,make_frame(&doc,extent));
        let index=doc.scene().order().iter().position(|&handle|handle==top).unwrap();
        crate::scene::scale::tests::paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
        let frame=make_frame(&doc,extent);
        crate::test_support::submit_settled(&mut r,frame);

        let cache=r.scale_display.as_ref().unwrap();
        let scene=r.scene.as_ref().unwrap();
        let pivot_target=doc.scene().source_target(top).unwrap();
        assert!(!cache.pivot_missing(cache.plan.bounds),"settled edited pivot has all halves ready");
        let full=cache.region_sources(scene,&r,frame,cache.plan.bounds,false);
        let ready=cache.region_sources_in(scene,&r,frame,cache.plan.bounds,false,true);
        let full_ids:Vec<_>=full.iter().map(|(id,_)|*id).collect();
        let ready_ids:Vec<_>=ready.iter().map(|(id,_)|*id).collect();
        assert_eq!(full_ids,ready_ids);
        assert_eq!(full_ids,vec![pivot_target],"empty open region skips every layer inside the halves");

        let source_key=scene.scale_sources.entries[&pivot_target].key(&r,pivot_target,full[0].1.plan.level as u32,[0,0]);
        let dummy=pages::Key {source:None,expression:Arc::new(graph::Expression::Color([0;4])),..source_key.clone()};
        let used_before={
            let mut store=cache.pages.lock().unwrap();
            let used=store.page_used(&source_key).expect("pivot source page in Store");
            drop(store.claim(&r,dummy,u64::MAX,pages::WindowId::default(),Class::Visible).unwrap());
            used
        };
        assert!(cache.sources_ready(scene,&r,&full));
        assert!(cache.pages.lock().unwrap().page_used(&source_key).unwrap()>used_before,"sources_ready preserves Class::Visible retention touch");

        let cell0=pages::bounds([0,0],cache.plan.level,extent);
        let halves=cache.pivot_halves();
        pages::evict_composite_pages_where(cache,&[cell0],|key|halves.contains(&key.expression));
        assert!(cache.pivot_missing(cache.plan.bounds),"evicting one cell half makes pivot_missing true");
        let reopened=cache.region_sources(scene,&r,frame,cache.plan.bounds,false);
        assert!(reopened.len()>1,"missing half re-opens inside layer requests");
    }

    #[test]
    fn hundred_empty_layers_on_tight_tier_keep_zero_empty_requests_bounded_scratch_and_exact_pixels() {
        let extent = [512, 256];
        let pattern = layer_core::color::source::rgba8_source(extent, |x, y| {
            [((x * 3) % 251) as u8, ((y * 5) % 241) as u8, (((x + y) * 7) % 239) as u8, 255]
        });
        fn make_frame(doc: &layer_core::Document, extent: [u32; 2]) -> FramePacket<'_> {
            let mut frame = crate::test_support::packet(doc.scene(), extent);
            frame.composite_all = false;
            frame.view.width_px = extent[0] / 2;
            frame.view.height_px = extent[1] / 2;
            frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
            frame
        }
        let max_err = |a: &[[f32; 4]], b: &[[f32; 4]]| {
            assert_eq!(a.len(), b.len());
            a.iter().zip(b).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0.0f32, f32::max)
        };

        let mut doc_ctrl = crate::scene::scale::tests::document_at(extent);
        let ctrl_backdrop = crate::scene::scale::tests::paint_occurrence(&mut doc_ctrl, "Pattern", Some(pattern.clone()));
        crate::scene::scale::tests::set_root_entries(&mut doc_ctrl, vec![ctrl_backdrop]);

        let mut r_ctrl = WgpuRasterizer::new_native_headless(doc_ctrl.composition().color).unwrap();
        let before_ctrl = crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_settled(&mut r_ctrl, make_frame(&doc_ctrl, extent));
        let counts_ctrl = crate::test_support::PassCounts::snapshot().delta(before_ctrl);
        let ctrl_pixels = crate::scene::scale::tests::display_pixels(&r_ctrl);
        let ctrl_used = r_ctrl.scene_tiers.display.used();
        let ctrl_gpu = r_ctrl.scene_tiers.gpu.used();
        let ctrl_pool = r_ctrl.scene.as_ref().unwrap().pool.len();
        let ctrl_output = r_ctrl.scale_display.as_ref().unwrap().output.len();
        let ctrl_pages = r_ctrl.scale_display.as_ref().unwrap().pages.lock().unwrap().retained_pages().len();
        let scratch_page = super::super::super::scratch_page_bytes(r_ctrl.device.working_format());
        let missing_array = super::super::super::sources::ARRAY_BYTES
            .saturating_sub(r_ctrl.source_tiles.borrow().gpu_bytes());

        let mut doc_100 = crate::scene::scale::tests::document_at(extent);
        let backdrop = crate::scene::scale::tests::paint_occurrence(&mut doc_100, "Pattern", Some(pattern.clone()));
        let backdrop_id = doc_100.scene().source_target(backdrop).unwrap();
        let mut entries = Vec::with_capacity(101);
        let mut empty_ids = Vec::with_capacity(100);
        let paint_blends: Vec<_> = layer_core::LayerBlend::ALL.iter().copied()
            .filter(|&blend| blend != layer_core::LayerBlend::PassThrough)
            .collect();
        for index in 0..100usize {
            let handle = crate::scene::scale::tests::paint_occurrence(&mut doc_100, "Empty", None);
            doc_100.artwork.occurrences.get_mut(handle).unwrap().blend = paint_blends[index % paint_blends.len()];
            empty_ids.push(doc_100.scene().source_target(handle).unwrap());
            entries.push(handle);
        }
        entries.push(backdrop);
        crate::scene::scale::tests::set_root_entries(&mut doc_100, entries);

        let mut r_tight = WgpuRasterizer::new_native_headless(doc_100.composition().color).unwrap();
        r_tight.scene_tiers.gpu.update_limit(ctrl_gpu + 2 * scratch_page);
        r_tight.scene_tiers.display.update_limit(ctrl_used + missing_array + 2 * scratch_page);
        let frame_100 = make_frame(&doc_100, extent);
        let before_100 = crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_settled(&mut r_tight, frame_100);
        let counts_100 = crate::test_support::PassCounts::snapshot().delta(before_100);

        let scene = r_tight.scene.as_ref().unwrap();
        let cache = r_tight.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, 1);
        let requests = cache.region_sources(scene, &r_tight, frame_100, cache.plan.bounds, true);
        let request_ids: Vec<_> = requests.iter().map(|(id, _)| *id).collect();
        assert_eq!(request_ids, vec![backdrop_id], "only painted backdrop may be requested");
        for &id in &empty_ids {
            let entry = &scene.scale_sources.entries[&id];
            assert!(!entry.has_input, "empty layer must have has_input=false");
            assert_eq!(entry.updates, 0, "empty layer must trigger zero reductions");
        }
        let retained_100 = cache.pages.lock().unwrap().retained_pages();
        let resident_empty = retained_100.iter()
            .filter(|page| page.key.source.is_some_and(|id| empty_ids.contains(&id)))
            .count();
        assert_eq!(resident_empty, 0, "no empty layer source page may reside in Store");
        assert!(retained_100.len() <= ctrl_pages, "retained pages must not grow with 100 empty layers ({} vs {})", retained_100.len(), ctrl_pages);
        assert_eq!(
            cache.graph.root.as_ref().unwrap().cost_with(|id| scene.scale_sources.is_known_empty_paint(&r_tight, id, None)),
            (0, 0),
            "100 empty layers over aligned backdrop must cost zero scratch",
        );
        assert!(r_tight.scene_tiers.gpu.used() <= ctrl_gpu,
            "100 empty layers must not add gpu scratch bytes (gpu {} vs {})",
            r_tight.scene_tiers.gpu.used(), ctrl_gpu);
        assert!(scene.pool.len() <= ctrl_pool && cache.output.len() <= ctrl_output,
            "scratch must stay bounded by control (pool {} vs {}, output {} vs {})",
            scene.pool.len(), ctrl_pool, cache.output.len(), ctrl_output);
        assert_eq!(counts_100.scene_dispatches, counts_ctrl.scene_dispatches,
            "100 empty layers across all blend modes must add zero extra compose passes");
        let pixels_100 = crate::scene::scale::tests::display_pixels(&r_tight);
        let err_100 = max_err(&pixels_100, &ctrl_pixels);
        assert!(err_100 < 5e-4, "all paint blend modes over pattern must match backdrop within half-float rounding (err={err_100})");

        let mut doc_masked = crate::scene::scale::tests::document_at(extent);
        let masked_pattern = crate::scene::scale::tests::paint_occurrence(&mut doc_masked, "Masked", Some(pattern.clone()));
        let half = layer_core::Selection::polygon(
            [[256., 0.], [512., 0.], [512., 256.], [256., 256.]].map(|[x, y]| layer_core::Point { x, y }).to_vec(),
        ).unwrap();
        crate::scene::scale::tests::coverage_mask(&mut doc_masked, masked_pattern, [0, 0], Some(half.clone()));
        let empty_top = crate::scene::scale::tests::paint_occurrence(&mut doc_masked, "EmptyTop", None);
        doc_masked.artwork.occurrences.get_mut(empty_top).unwrap().blend = layer_core::LayerBlend::Multiply;
        crate::scene::scale::tests::set_root_entries(&mut doc_masked, vec![empty_top, masked_pattern]);

        let mut doc_masked_ref = crate::scene::scale::tests::document_at(extent);
        let ref_pattern = crate::scene::scale::tests::paint_occurrence(&mut doc_masked_ref, "Masked", Some(pattern));
        crate::scene::scale::tests::coverage_mask(&mut doc_masked_ref, ref_pattern, [0, 0], Some(half));
        crate::scene::scale::tests::set_root_entries(&mut doc_masked_ref, vec![ref_pattern]);

        let mut r_masked = WgpuRasterizer::new_native_headless(doc_masked.composition().color).unwrap();
        let mut r_masked_ref = WgpuRasterizer::new_native_headless(doc_masked_ref.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r_masked, make_frame(&doc_masked, extent));
        crate::test_support::submit_settled(&mut r_masked_ref, make_frame(&doc_masked_ref, extent));
        let masked_pixels = crate::scene::scale::tests::display_pixels(&r_masked);
        let masked_ref_pixels = crate::scene::scale::tests::display_pixels(&r_masked_ref);
        assert!(max_err(&masked_pixels, &masked_ref_pixels) < 1e-6, "flagged mask control must match unstacked masked reference");
        assert!(max_err(&masked_pixels, &ctrl_pixels) > 0.1, "flagged mask control must remain active and differ from unmasked backdrop");
    }
}
