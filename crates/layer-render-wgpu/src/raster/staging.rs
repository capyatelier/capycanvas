use super::*;

pub(crate) struct BrushPreparation(());
pub(crate) struct HeldBrush {
    stamps:Arc<scene::PreviewStamps>,
    residents:Arc<scene::sources::PreparedBrush>,
    state:Arc<scene::sources::PreparedState>,
    #[allow(clippy::type_complexity)]
    tiles:BTreeMap<(SourceTarget,[u32;2]),Vec<(BrushSlot,usize)>>,
}
#[derive(Clone,Copy,PartialEq)]
enum BrushSlot {Color(bool),State(scene::sources::BrushState,bool)}
trait BrushReference {
    fn identity(&self)->usize;
    fn reference(&self)->resident::Resident<crate::source_access::RawTile>;
}
impl<T:resident::TextureStorage> BrushReference for resident::Resident<T> {
    fn identity(&self)->usize {self.allocation_identity()}
    fn reference(&self)->resident::Resident<crate::source_access::RawTile> {self.texture_reference()}
}

const PREFETCH:usize=18;
const UPLOADS:usize=16;

#[derive(PartialEq)]
struct DataKey {contents:[layer_core::raster::ContentStamp;3],watercolor:Option<[u32;3]>}
impl DataKey {
    fn new(data:&RasterData)->Self {Self {contents:[RasterPlane::Color,RasterPlane::Mask,RasterPlane::WatercolorWetness]
        .map(|plane|data.tiles.content(plane).root()),
        watercolor:data.watercolor.map(|w|[w.wet_edge.to_bits(),w.burnt_edge.to_bits(),w.edge_width.to_bits()])}}
}
#[derive(PartialEq)]
struct FrameRoot {target:SourceTarget,revision:u64,published:Option<usize>,restore:Option<u64>,extent:[u32;2]}
#[derive(PartialEq)]
enum Key {
    Frame {color:layer_core::color::DocumentColor,extent:[u32;2],reset:bool,clear_starts:bool,roots:Vec<FrameRoot>,
        required:Vec<(SourceTarget,Vec<[u32;2]>)>,bases:Vec<(SourceTarget,usize,[u32;2])>,outputs:Vec<(SourceTarget,Output)>,
        growth:Vec<(SourceTarget,[u32;2])>,fresh_starts:Vec<(SourceTarget,[u32;2],layer_core::StrokeId)>,restored:Vec<(SourceTarget,TileKey)>,atlases:u64},
    Originals {originals:Vec<(SourceTarget,Vec<[u32;2]>)>,atlases:u64},
    Direct {color:layer_core::color::DocumentColor,target:SourceTarget,extent:[u32;2],before:DataKey,after:DataKey},
}
#[derive(Default)]
pub(crate) struct PreparedPages {
    pub colors:Vec<LayerPage>,
    pub masks:Vec<([u32;2],layer_masks::MaskPage)>,
    pub wetness:Vec<WatercolorWetnessPage>,
    pub coverage:Vec<StrokeCoveragePage>,
    pub companions:Vec<([u32;2],resident::Resident<PageSurface>)>,
    pub starts:Vec<([u32;2],layer_core::StrokeId,bool,resident::Resident<PageSurface>)>,
}
impl PreparedPages {
    fn storage_bytes(&self)->u64 {
        self.colors.iter().map(|page|page.primary.storage_bytes()+page.secondary.as_ref().map_or(0,|surface|surface.storage_bytes())
            +page.stroke_start.as_ref().map_or(0,StrokeStart::storage_bytes)).sum::<u64>()
            +self.masks.iter().map(|(_,page)|page.storage_bytes()).sum::<u64>()
            +self.wetness.iter().map(|page|page.surface.storage_bytes()).sum::<u64>()
            +self.coverage.iter().map(|page|page.primary.storage_bytes()+page.secondary.storage_bytes()).sum::<u64>()
            +self.companions.iter().map(|(_,page)|page.storage_bytes()).sum::<u64>()
            +self.starts.iter().map(|(_,_,_,page)|page.charged_bytes()).sum::<u64>()
    }
    fn discharge(&mut self) {
        self.colors.iter_mut().for_each(LayerPage::discharge);
        for page in &mut self.wetness {page.surface.discharge();}
        for page in &mut self.coverage {page.primary.discharge();page.secondary.discharge();}
        for (_,page) in &mut self.companions {page.discharge();}
        for (_,_,_,page) in &mut self.starts {page.discharge();}
        for (_,page) in &mut self.masks {page.discharge();}
    }
}
struct TargetRestore {
    target:SourceTarget,
    extent:[u32;2],
    defaults:[layer_core::raster::ContentVersion;3],
    data:Arc<RasterData>,
    selected:RasterData,
    pending:Vec<SourcePage>,
    next:usize,
    allocated:usize,
    pages:PreparedPages,
    replace:bool,
    originals:Option<Arc<std::sync::Mutex<liquify::Originals>>>,
    scalars:Vec<object_image_mips::PreparedRasterTile>,
    inputs:scene::sources::AcceptedInputs,
    empty_starts:BTreeSet<([u32;2],layer_core::StrokeId)>,
}
#[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub(crate) enum Output {
    Color([u32;2]),Coverage([u32;2],u32,bool),Wetness([u32;2]),Companion([u32;2]),
    StrokeStart([u32;2],layer_core::StrokeId,bool),Mask([u32;2],u32),
    PreviewColor([u32;2]),PreviewCoverage([u32;2],u32,bool),PreviewCompanion([u32;2]),
}
impl Output {
    pub(crate) fn native_key(&self)->Option<TileKey> {
        let (plane,coordinate)=match *self {
            Self::Color(c)=>(RasterPlane::Color,c),Self::Mask(c,_)=>(RasterPlane::Mask,c),
            Self::Wetness(c)=>(RasterPlane::WatercolorWetness,c),_=>return None,
        };Some(TileKey {plane,coordinate})
    }
    fn coordinate(&self)->[u32;2] {match self {
        Self::Color(c)|Self::Coverage(c,..)|Self::Wetness(c)|Self::Companion(c)|Self::StrokeStart(c,..)|Self::Mask(c,_)
            |Self::PreviewColor(c)|Self::PreviewCoverage(c,..)|Self::PreviewCompanion(c)=>*c,
    }}
    fn preview(&self)->bool {matches!(self,Self::PreviewColor(_)|Self::PreviewCoverage(..)|Self::PreviewCompanion(_))}
    fn bytes(&self,r:&WgpuRasterizer,preview_level:u32)->u64 {
        let (format,count)=match self {
            Self::Color(_)|Self::Companion(_)|Self::StrokeStart(..)|Self::PreviewColor(_)|Self::PreviewCompanion(_)=>(r.device.working_format(),1),
            Self::Coverage(_,slabs,rgba)|Self::PreviewCoverage(_,slabs,rgba)=>(if *rgba {wgpu::TextureFormat::Rgba32Float}else {r.device.scalar_format()},2*u64::from(*slabs)),
            Self::Wetness(_)|Self::Mask(..)=>(r.device.scalar_format(),1),
        };
        let side=if self.preview() {PAGE_SIZE>>preview_level}else {PAGE_SIZE};
        u64::from(side).pow(2)*u64::from(format.block_copy_size(None).unwrap())*count
    }
    fn storage(self)->Self {match self {Self::Mask(coordinate,_)=>Self::Mask(coordinate,0),other=>other}}
    fn preview_present(&self,r:&WgpuRasterizer,target:SourceTarget,level:u32)->bool {match self {
        Self::PreviewColor(c)=>r.preview_pages_at(target,*c).any(|page|page.primary.size().width==PAGE_SIZE>>level),
        Self::PreviewCoverage(c,slabs,rgba)=>r.preview_coverage_pages.all_at(*c).any(|page|page.primary.size().width==PAGE_SIZE>>level && page.shape()==(*slabs,*rgba)),
        Self::PreviewCompanion(c)=>r.preview_pages_at(target,*c).any(|page|page.secondary.is_some()),
        _=>false,
    }}
}
enum SourcePage {Raster(TileKey,RasterTile),Base([u32;2],layer_core::authored::PaintBase),Output(Output)}
impl SourcePage {
    fn inputs(&self,space:layer_core::color::RgbSpace)->Result<Option<scene::sources::Inputs>,GpuRasterError> {
        let mut inputs=scene::sources::Inputs::default();
        match self {
            Self::Raster(key,tile) if key.plane==RasterPlane::Color=> {
                let Some(blob)=tile.try_backing().transpose().map_err(GpuRasterError::Effect)? else {return Ok(None);};
                if blob.descriptor!=tile.descriptor() {return Err(GpuRasterError::Effect("Raster plane has the wrong pixel representation".into()));}
                inputs.raster(blob,space,space);
            },
            Self::Base(coordinate,base)=>inputs.base(base,*coordinate,space),
            _=>{},
        }
        Ok(Some(inputs))
    }
    fn output(&self)->Output {match self {
        Self::Raster(key,_)=>match key.plane {RasterPlane::Color=>Output::Color(key.coordinate),RasterPlane::Mask=>Output::Mask(key.coordinate,0),RasterPlane::WatercolorWetness=>Output::Wetness(key.coordinate)},
        Self::Base(c,_)=>Output::Color(*c),Self::Output(output)=>*output,
    }}
}
struct Request {target:SourceTarget,extent:[u32;2],before:RasterData,data:Arc<RasterData>,required:BTreeSet<[u32;2]>,base:Option<layer_core::authored::PaintBase>,replace:bool}
impl TargetRestore {
    fn new(r:&mut WgpuRasterizer,request:Request,commit:Option<&paint_transform::PreparedTransformCommit>,restored:&[(SourceTarget,TileKey)])->Result<Self,GpuRasterError> {
        let Request {target,extent,before,data,required,base,replace}=request;
        data.validate_index(extent,target.is_coverage(),r.document_color()).map_err(GpuRasterError::Effect)?;
        let defaults=super::contents::defaults_for(extent,base.as_ref(),None);
        let (before,selected)=if replace {r.select_restore_data(target,&before,&data,&required)}else {(before,RasterData {watercolor:data.watercolor,
            tiles:required.iter().flat_map(|coordinate|super::contents::planes().map(|plane|TileKey {plane,coordinate:*coordinate})).filter_map(|key|data.tiles.get(&key).map(|tile|(key,tile.clone()))).collect()})};
        #[cfg(test)] if !replace {crate::test_support::PassCounts {warm_restore_extra_tiles:before.tiles.keys().chain(selected.tiles.keys()).filter(|key|!required.contains(&key.coordinate)).count() as u64,..Default::default()}.record();}
        let resident=|key:&TileKey|if commit.is_some_and(|commit|commit.contains(target,key.plane,key.coordinate)) || restored.binary_search(&(target,*key)).is_ok() {true}else {match key.plane {
            RasterPlane::Mask=>r.layer_masks.pages.get(&(target,key.coordinate)).is_some_and(|page| {
                let name=(!replace).then(||r.raster_intent(target,key.plane,key.coordinate).ok().map(|intent|intent.version().clone())).flatten()
                    .or_else(||data.tiles.get(key).map(RasterTile::content_version));
                name.is_some_and(|name|page.has_name(&name))
            }),
            RasterPlane::Color|RasterPlane::WatercolorWetness=> {
                let name=(!replace).then(||r.current_raster_version(target,key.plane,key.coordinate).ok()).flatten()
                    .or_else(||data.tiles.get(key).map(RasterTile::content_version))
                    .unwrap_or_else(||super::contents::fallback(&defaults[super::contents::index(key.plane)],key.coordinate));
                r.paint_layers.iter().find(|layer|layer.id==target).is_some_and(|layer|match key.plane {
                    RasterPlane::Color=>layer.pages.at(key.coordinate).is_some_and(|page|page.active().has_name(&name)),
                    _=>layer.watercolor_wetness_pages.at(key.coordinate).is_some_and(|page|page.surface.has_name(&name)),
                })
            },
        }};
        let mut pending:Vec<_>=selected.tiles.iter().filter(|(key,tile)|!commit.is_some_and(|commit|commit.contains(target,key.plane,key.coordinate)) && if replace {
            !before.tiles.get(key).is_some_and(|old|old.same_capture(tile)) || required.contains(&key.coordinate) && !resident(key)
        }else {!resident(key)})
            .map(|(key,tile)|SourcePage::Raster(*key,tile.clone())).collect();
        if let Some(base)=base {
            pending.extend(required.iter().filter(|coordinate| !commit.is_some_and(|commit|commit.contains(target,RasterPlane::Color,**coordinate)) && (replace || !resident(&TileKey {plane:RasterPlane::Color,coordinate:**coordinate})) && !data.tiles.contains_key(&TileKey {plane:RasterPlane::Color,coordinate:**coordinate})
                && source_access::paint_base_contains(&base,**coordinate)).map(|coordinate|SourcePage::Base(*coordinate,base.clone())));
        }
        Ok(Self {target,extent,defaults,data,selected,pending,next:0,allocated:0,pages:PreparedPages::default(),replace,originals:None,scalars:Vec::new(),inputs:Default::default(),empty_starts:BTreeSet::new()})
    }
    fn originals(target:SourceTarget,source:&layer_core::authored::PaintSource,originals:Arc<std::sync::Mutex<liquify::Originals>>,data:Arc<RasterData>,coordinates:&[[u32;2]])->Self {
        let pending=coordinates.iter().filter_map(|coordinate| {
            let key=TileKey {plane:RasterPlane::Color,coordinate:*coordinate};
            data.tiles.get(&key).map(|tile|SourcePage::Raster(key,tile.clone())).or_else(||source.base.as_ref()
                .filter(|base|source_access::paint_base_contains(base,*coordinate)).map(|base|SourcePage::Base(*coordinate,base.clone())))
        }).collect();
        Self {target,extent:source.domain,defaults:super::contents::defaults_for(source.domain,source.base.as_ref(),None),data,selected:RasterData::default(),pending,next:0,allocated:0,
            pages:PreparedPages::default(),replace:false,originals:Some(originals),scalars:Vec::new(),inputs:Default::default(),empty_starts:BTreeSet::new()}
    }
    fn awaits(&self,blob:&TileBlob)->bool {
        self.pending.iter().skip(self.next).filter(|source|!matches!(source,SourcePage::Output(_))).take(PREFETCH).any(|source|matches!(source,SourcePage::Raster(key,tile) if key.plane!=RasterPlane::Color
            && tile.try_backing().and_then(Result::ok).is_some_and(|awaited|scene::sources::same_raster_samples(&awaited,blob))))
    }
    fn held(&self,blob:&TileBlob)->Option<&object_image_mips::PreparedRasterTile> {
        self.scalars.iter().find(|prepared|scene::sources::same_raster_samples(&prepared.blob,blob))
    }
    fn projected_bytes(&self,r:&WgpuRasterizer)->Result<u64,GpuRasterError> {self.step_bytes(r,self.pending.len())}
    fn unallocated_outputs(&self,end:usize)->impl Iterator<Item=Output>+'_ {
        let start=if self.originals.is_some() {end}else {self.allocated.min(end)};
        self.pending[start..end].iter().map(SourcePage::output)
            .filter(|output|!matches!(output,Output::StrokeStart(c,id,false) if self.empty_starts.contains(&(*c,*id))))
    }
    fn step_bytes(&self,r:&WgpuRasterizer,end:usize)->Result<u64,GpuRasterError> {
        self.unallocated_outputs(end).try_fold(0u64,|bytes,output|bytes.checked_add(output.bytes(r,r.preview_level)).ok_or(GpuRasterError::SizeOverflow))
    }
    fn prepaid_growth(&self,r:&WgpuRasterizer,end:usize,growth:&[(SourceTarget,[u32;2])])->u64 {
        self.unallocated_outputs(end).filter(|output|growth.binary_search(&(self.target,output.coordinate())).is_ok())
            .map(|output|output.bytes(r,r.preview_level)).fold(0u64,u64::saturating_add)
    }
    fn step_end(&self,at:usize)->usize {
        at+1+self.pending[at+1..].iter().take_while(|source|matches!(source,SourcePage::Output(_))).count()
    }
    #[allow(clippy::too_many_arguments)]
    fn add_outputs(&mut self,r:&WgpuRasterizer,outputs:&[(SourceTarget,Output)],fresh_starts:&[(SourceTarget,[u32;2],layer_core::StrokeId)],
        reset:bool,clear_starts:bool,commit:Option<&paint_transform::PreparedTransformCommit>,restored:&[(SourceTarget,TileKey)]) {
        let mut outputs=outputs.iter().filter(|(target,output)|*target==self.target && !output.preview()).peekable();
        if outputs.peek().is_none() {return;}
        let mut planned=self.pending.iter().map(|source|source.output().storage()).collect::<BTreeSet<_>>();
        let layer=(!reset).then(||r.paint_layers.iter().find(|layer|layer.id==self.target)).flatten();
        for (_,output) in outputs {
            if planned.contains(&output.storage()) {continue;}
            let c=output.coordinate();
            let plane=match output {Output::Color(_)=>Some(RasterPlane::Color),Output::Wetness(_)=>Some(RasterPlane::WatercolorWetness),Output::Mask(..)=>Some(RasterPlane::Mask),_=>None};
            if plane.is_some_and(|plane|commit.is_some_and(|commit|commit.contains(self.target,plane,c)) || restored.binary_search(&(self.target,TileKey {plane,coordinate:c})).is_ok()) {continue;}
            if let Output::StrokeStart(_,id,true)=output && planned.contains(&Output::StrokeStart(c,*id,false)) {continue;}
            let rewritten=planned.contains(&Output::Color(c));
            let key=TileKey {plane:RasterPlane::Color,coordinate:c};
            let name=(!self.replace).then(||r.current_raster_version(self.target,key.plane,c).ok()).flatten()
                .or_else(||self.selected.tiles.get(&key).map(RasterTile::content_version))
                .unwrap_or_else(||super::contents::fallback(&self.defaults[0],c));
            let page=layer.and_then(|layer|layer.pages.at(c))
                .filter(|page|!rewritten && (!self.replace || self.selected.tiles.contains_key(&key)) && page.active().has_name(&name));
            if matches!(output,Output::Companion(_)|Output::StrokeStart(_,_,false)) && page.is_none() && !rewritten {continue;}
            let present=match output {
                Output::Color(_)=>page.is_some(),Output::Companion(_)=>page.is_some_and(|page|page.secondary.is_some()),
                Output::StrokeStart(_,id,_)=>!clear_starts && page.is_some_and(|page|page.stroke_start.as_ref().is_some_and(|start|start.state.stroke==*id)),
                Output::Coverage(_,slabs,rgba)=>!self.replace && layer.is_some_and(|layer|layer.coverage_pages.all_at(c).any(|page|page.shape()==(*slabs,*rgba))),
                Output::Wetness(_)=>layer.is_some_and(|layer|layer.watercolor_wetness_pages.at(c).is_some())
                    && (!self.replace || self.selected.tiles.contains_key(&TileKey {plane:RasterPlane::WatercolorWetness,coordinate:c})),
                Output::Mask(_,default)=>!reset && r.layer_masks.pages.get(&(self.target,c)).is_some_and(|page| {
                    let key=TileKey {plane:RasterPlane::Mask,coordinate:c};
                    let name=(!self.replace).then(||r.raster_intent(self.target,key.plane,c).ok().map(|intent|intent.version().clone())).flatten()
                        .or_else(||self.selected.tiles.get(&key).map(RasterTile::content_version))
                        .unwrap_or_else(||super::contents::mask_default(self.extent,f32::from_bits(*default),c));
                    page.has_name(&name)
                }),
                _=>unreachable!(),
            };
            if !present {
                if let Output::StrokeStart(_,id,false)=output && fresh_starts.binary_search(&(self.target,c,*id)).is_ok() && r.empty_page(self.target,RasterPlane::Color,c,&name) {
                    self.empty_starts.insert((c,*id));
                }
                planned.insert(output.storage());self.pending.push(SourcePage::Output(*output));
            }
        }
    }
    fn allocate(&mut self,r:&WgpuRasterizer,encoder:&mut submission::CommandEncoder,end:usize)->Result<(),GpuRasterError> {
        let start=if self.originals.is_some() {end}else {self.allocated.min(end)};
        for source in &self.pending[start..end] {match source.output() {
            Output::Color(c)=> {
                let mut page=r.create_page(c,"prepared raster color");
                if matches!(source,SourcePage::Output(_)) {
                    let receipt=encoder.submission();let write=page.primary.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                    write.value().clear(&r.zero_pages,encoder);write.publish(super::contents::fallback(&self.defaults[0],c));page.primary_needs_clear=false;
                }
                self.pages.colors.push(page);
            },
            Output::Coverage(c,slabs,rgba)=>self.pages.coverage.push(r.create_stroke_coverage_page(c,PAGE_SIZE,slabs,rgba)),
            Output::Wetness(c)=>self.pages.wetness.push(WatercolorWetnessPage {coordinate:c,
                surface:resident::Resident::unwritten(r.create_scalar_page_surface(&r.raster_tiers.paint,"prepared wetness")),needs_clear:true}),
            Output::Companion(c)=>self.pages.companions.push((c,resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint,"prepared destination companion")))),
            Output::StrokeStart(c,id,preview)=>self.pages.starts.push((c,id,preview,resident::Resident::unwritten(
                if !preview && self.empty_starts.contains(&(c,id)) {r.empty_start.sharing()}else {r.create_page_surface(&r.raster_tiers.paint,"prepared stroke start")}))),
            Output::Mask(c,default)=> {
                let mut page=layer_masks::MaskPage::new(&r.device,&r.raster_tiers.paint);let value=f64::from(f32::from_bits(default));
                if matches!(source,SourcePage::Output(_)) {
                    let receipt=encoder.submission();let write=page.initialize(&receipt)?;
                    {let _clear=encoder.color_pass("prepared default mask",&write.value().view,wgpu::LoadOp::Clear(wgpu::Color {r:value,g:value,b:value,a:value}));}
                    write.publish(super::contents::mask_default(self.extent,f32::from_bits(default),c));
                }
                self.pages.masks.push((c,page));
            },
            _=>unreachable!(),
        }}
        self.allocated=self.allocated.max(end);
        Ok(())
    }
    fn complete(&self)->bool {self.next==self.pending.len()}
    fn source_kinds(&self)->startup::SourceKinds {
        let mut kinds=startup::SourceKinds::default();
        for source in self.pending.iter().skip(self.next).filter(|source|!matches!(source,SourcePage::Output(_))).take(PREFETCH) {
            match source {
                SourcePage::Base(_,base)=>kinds.include(startup::SourceKinds::for_source(base.image.storage())),
                SourcePage::Raster(key,tile) if key.plane==RasterPlane::Color=>kinds.include(startup::SourceKinds::for_descriptor(tile.descriptor())),
                _=>{},
            }
        }
        kinds
    }
    fn ready(&self,r:&WgpuRasterizer)->bool {
        let Some(source)=self.pending[..self.allocated].get(self.next) else {return false;};
        if let SourcePage::Raster(key,tile)=source && key.plane!=RasterPlane::Color {
            let Some(Ok(blob))=tile.try_backing() else {return false;};
            return self.held(&blob).is_some() && r.source_tiles.borrow().upload_blocked(crate::residency::Class::Authored,native_tiles::scalar::COVERAGE_TILE_BYTES).is_none();
        }
        source.inputs(r.document_color().space).ok().flatten().is_some_and(|inputs|self.inputs.ready_for(&inputs))
    }
    fn decoding(&self,r:&WgpuRasterizer)->bool {self.next<self.allocated && !self.ready(r)}

    fn advance(&mut self,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,room:&mut Option<crate::residency::Reservation>)->Result<(),GpuRasterError> {
        self.inputs.clone().track(encoder);
        let space=r.document_color().space;
        self.inputs.prepare(r)?;
        if let Some(error)=self.inputs.failure(r) {return Err(GpuRasterError::Color(error));}
        for source in self.pending.iter().skip(self.next).filter(|source|!matches!(source,SourcePage::Output(_))).take(PREFETCH) {
            if let SourcePage::Raster(key,tile)=source && key.plane!=RasterPlane::Color {
                let Some(blob)=tile.try_backing().transpose().map_err(GpuRasterError::Effect)? else {break;};
                if let Some(error)=r.failed_raster_tile(&blob,space,space) {return Err(GpuRasterError::Color(error));}
                if self.held(&blob).is_none() && !r.request_scalar_decode(blob,space)? {break;}
            }
        }
        let mut uploads=0;
        while let Some(source)=self.pending[..self.allocated].get(self.next) {
            if matches!(source,SourcePage::Output(_)) {self.next+=1;continue;}
            if uploads==UPLOADS {break;}
            let Some(inputs)=source.inputs(space)? else {break;};
            if !self.inputs.contains(&inputs) {break;}
            if !self.inputs.ready_for(&inputs) {
                #[cfg(test)] crate::test_support::PassCounts {restore_decode_holds:1,..Default::default()}.record();
                break;
            }
            uploads+=1;
            if let SourcePage::Base(coordinate,base)=source {
                let Some(read)=scene::sources::accepted_base(&self.inputs,base,*coordinate)? else {self.next+=1;continue;};
                if !read.encode(r,encoder,crate::residency::Class::Authored)? {break;}
                let version=super::contents::fallback(&self.defaults[0],*coordinate);
                if let Some(originals)=&self.originals {
                    read.consumed(&r.source_tiles.borrow());
                    liquify::Liquify::restore_original(r,originals,room,*coordinate,&version,read.sampled(),encoder)?;
                    self.next+=1;continue;
                }
                let page=self.pages.colors.iter_mut().find(|page|page.coordinate==*coordinate).unwrap();page.primary_needs_clear=false;
                let receipt=encoder.submission();let write=page.primary.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                let mut complete=true;let tile=read.sampled().take(&mut complete);
                encoder.copy_texture_to_texture(tile.texture.as_image_copy(),write.value().texture.as_image_copy(),write.value().texture.size());
                write.completed(complete).publish(version);
                self.next+=1;continue;
            }
            let SourcePage::Raster(key,tile)=source else {unreachable!()};
            let Some(blob)=tile.try_backing().transpose().map_err(GpuRasterError::Effect)? else {break;};
            if blob.descriptor!=tile.descriptor() {return Err(GpuRasterError::Effect("Raster plane has the wrong pixel representation".into()));}
            if key.plane==RasterPlane::Color {
                let read=scene::sources::accepted_raster(&self.inputs,&blob,space,space)?;
                if !read.encode(r,encoder,crate::residency::Class::Authored)? {break;}
                if let Some(originals)=&self.originals {
                    read.consumed(&r.source_tiles.borrow());
                    liquify::Liquify::restore_original(r,originals,room,key.coordinate,&tile.content_version(),read.sampled(),encoder)?;
                    self.next+=1;continue;
                }
                let page=self.pages.colors.iter_mut().find(|page|page.coordinate==key.coordinate).unwrap();page.primary_needs_clear=false;
                let receipt=encoder.submission();let write=page.primary.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                let mut complete=true;let source=read.sampled().take(&mut complete);
                encoder.copy_texture_to_texture(source.texture.as_image_copy(),write.value().texture.as_image_copy(),write.value().texture.size());
                write.completed(complete).publish(tile.content_version());
                self.next+=1;continue;
            }
            let Some(prepared)=self.held(&blob) else {r.request_scalar_decode(blob,space)?;break;};
            let samples=match &prepared.pixels {
                Ok(scene::sources::PreparedSourcePixels::NativeSamples(samples))=>samples.clone(),
                Ok(_)=>return Err(GpuRasterError::Color("Coverage requires native samples".into())),
                Err(error)=>return Err(GpuRasterError::Color(error.clone())),
            };
            if r.source_tiles.borrow().upload_blocked(crate::residency::Class::Authored,native_tiles::scalar::COVERAGE_TILE_BYTES).is_some() {break;}
            if key.plane==RasterPlane::Mask {
                let page=&mut self.pages.masks.iter_mut().find(|(c,_)|*c==key.coordinate).unwrap().1;
                let receipt=encoder.submission();let write=page.initialize(&receipt)?;
                native_tiles::scalar::upload_coverage(r,encoder,&write.value().texture,blob.descriptor.depth(),&samples,crate::residency::Class::Authored)?;
                write.publish(tile.content_version());
            } else {
                let page=self.pages.wetness.iter_mut().find(|page|page.coordinate==key.coordinate).unwrap();
                let receipt=encoder.submission();let write=page.surface.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                native_tiles::scalar::upload_coverage(r,encoder,&write.value().texture,blob.descriptor.depth(),&samples,crate::residency::Class::Authored)?;
                write.publish(tile.content_version());page.needs_clear=false;
            }
            self.next+=1;
        }
        let mut scalars=std::mem::take(&mut self.scalars);
        scalars.retain(|prepared|self.awaits(&prepared.blob));
        self.scalars=scalars;
        let mut wanted=scene::sources::Inputs::default();
        for source in self.pending.iter().skip(self.next).filter(|source|!matches!(source,SourcePage::Output(_))).take(PREFETCH) {
            if let Some(inputs)=source.inputs(space)? {wanted.extend(inputs)?;}
        }
        self.inputs.retain(&wanted);
        Ok(())
    }

}
pub(crate) struct RestorePreflight {
    key:Key,
    commit:Option<paint_transform::PreparedTransformCommit>,
    pub(crate) native:Option<super::native_edit::NativeAdmission>,
    awaits_capture:bool,
    targets:Vec<Option<TargetRestore>>,
    failure:Option<GpuRasterError>,
    consumed:bool,
    dependencies_retired:bool,
    #[allow(clippy::type_complexity)]
    starts:Vec<(SourceTarget,[u32;2],layer_core::StrokeId,bool,resident::Resident<PageSurface>)>,
    transforms:Vec<((SourceTarget,u32),paint_transform::Plan)>,
    preview:Option<crate::residency::Reservation>,
    originals:Option<crate::residency::Reservation>,
    growth:Option<(crate::residency::Reservation,crate::residency::Reservation)>,
    refused:Option<crate::residency::Blocked>,
    wait:crate::frame_demand::UnitWait,
    prefix:Option<submission::Submission>,
    footprint:usize,
}
impl RestorePreflight {
    pub(crate) fn outputs(&self)->&[(SourceTarget,Output)] {
        match &self.key {Key::Frame {outputs,..}=>outputs,_=>&[]}
    }
    fn growth_keys(&self)->&[(SourceTarget,[u32;2])] {
        match &self.key {Key::Frame {growth,..}=>growth,_=>&[]}
    }
    fn reserve_growth(&mut self,r:&mut WgpuRasterizer)->bool {
        let keys=self.growth_keys();
        if keys.is_empty() {return true;}
        let raster=self.targets.iter().flatten().map(|target|target.prepaid_growth(r,target.pending.len(),keys)).fold(0u64,u64::saturating_add);
        let display=self.targets.iter().flatten().flat_map(|target|target.pending.iter().filter(move |source|
            keys.binary_search(&(target.target,source.output().coordinate())).is_ok()))
            .try_fold(0u64,|bytes,source|source.inputs(r.document_color().space).ok().flatten().map(|inputs|bytes.saturating_add(inputs.uncached_bytes())));
        let Some(display)=display else {return false;};
        if raster==0 && display==0 {return true;}
        let Key::Frame {required,..}=&mut self.key else {unreachable!()};
        self.growth=r.admit_optional_group(raster,display,required).ok();
        self.growth.is_some()
    }
    pub(crate) fn resolves_stroke_prefix(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,submitted:bool)->bool {
        if !submitted {return false;}
        let operation=packet.operation();
        let owned=|target|packet.dab_batches.iter().any(|batch|batch.stroke_id==operation && batch.target==target
            && batch.kind==DabBatchKind::Persistent);
        matches!(&self.key,Key::Frame {atlases:0,..})
            && self.targets.iter().flatten().all(|target|target.pending[target.next..].iter().all(|source|
                owned(target.target) || self.growth_keys().binary_search(&(target.target,source.output().coordinate())).is_ok()))
            && r.unreserved_preview_bytes(self)==0
    }
    pub(crate) fn dependencies(&self)->&[(SourceTarget,Vec<[u32;2]>)] {
        match &self.key {
            Key::Frame {required,..}=>required,
            _=>&[],
        }
    }
    pub(crate) fn active_dependencies(&self)->&[(SourceTarget,Vec<[u32;2]>)] {
        if self.dependencies_retired {&[]}else {self.dependencies()}
    }
    fn new(r:&mut WgpuRasterizer,key:Key,requests:Vec<Request>,originals:Vec<TargetRestore>,commit:Option<paint_transform::PreparedTransformCommit>,transforms:Vec<((SourceTarget,u32),paint_transform::Plan)>)->Self {
        let mut targets=Vec::new();let mut failure=None;
        let awaits_capture=matches!(&key,Key::Frame {roots,..} if r.roots_await_capture(roots));
        let restored=match &key {Key::Frame {restored,..}=>restored.as_slice(),Key::Originals {..}|Key::Direct {..}=>&[]};
        for request in requests {
            match TargetRestore::new(r,request,commit.as_ref(),restored) {
                Ok(target)=>targets.push(Some(target)),
                Err(error)=>{failure=Some(error);break;},
            }
        }
        if let Key::Frame {outputs,fresh_starts,reset,clear_starts,..}=&key {for target in targets.iter_mut().flatten() {target.add_outputs(r,outputs,fresh_starts,*reset,*clear_starts,commit.as_ref(),restored);}}
        targets.extend(originals.into_iter().map(Some));
        Self {key,commit,native:None,awaits_capture,targets,failure,consumed:false,dependencies_retired:false,starts:Vec::new(),transforms,preview:None,originals:None,growth:None,refused:None,wait:Default::default(),prefix:None,footprint:0}
    }
    fn complete(&self)->bool {self.failure.is_some() || self.targets.iter().flatten().all(TargetRestore::complete)}
    fn waiting(&self)->bool {
        !self.complete()
            || self.failure.is_none()
                && (self.refused.is_some()
                    || matches!(self.key,Key::Originals {..})
                    || self.awaits_capture && self.native.is_none() && !matches!(self.wait,crate::frame_demand::UnitWait::Ready(_)))
    }
    fn cursor(&self)->usize {self.targets.iter().flatten().map(|target|target.next).sum()}
}
fn rectangular_preview_pages<'a>(outputs:&'a [(SourceTarget,Output)],batch:&'a DabBatch,extent:[u32;2])->impl Iterator<Item=[u32;2]>+'a {
    let damage=batch_pixel_rect(batch,extent);
    outputs.iter().filter_map(move |(target,output)|match output {
        Output::PreviewColor(coordinate) if *target==batch.target && !page_rect(*coordinate).intersect(damage).is_empty()=>Some(*coordinate),_=>None,
    })
}
impl WgpuRasterizer {
    pub(crate) fn accepted_raster_output(&self,target:SourceTarget,output:Output)->Result<(),GpuRasterError> {
        let accepted=self.restore_preflight.as_ref().is_some_and(|restore|match &restore.key {
            Key::Frame {outputs,..}=>outputs.binary_search(&(target,output)).is_ok(),_=>false,
        });
        prepared_raster_output(accepted.then_some(()))
    }
    pub(crate) fn original_room(&mut self)->Option<crate::residency::Reservation> {
        self.restore_preflight.as_mut().and_then(|restore|restore.originals.take())
    }
    pub(crate) fn keep_original_room(&mut self,room:Option<crate::residency::Reservation>) {
        if let Some(restore)=self.restore_preflight.as_mut() {restore.originals=room;}
    }
    pub(crate) fn release_original_room(&mut self) {
        if let Some(room)=self.restore_preflight.as_mut().and_then(|restore|restore.originals.take()) {self.commit_raster_working(room);}
    }
    pub(crate) fn accepted_previews(&self,target:SourceTarget)->Vec<Output> {
        self.restore_preflight.as_ref().map_or_else(Vec::new,|restore|match &restore.key {
            Key::Frame {outputs,..}=>outputs.iter().filter(|(at,output)|*at==target && output.preview()).map(|(_,output)|*output).collect(),_=>Vec::new(),
        })
    }
    pub(crate) fn accepted_transform_plan(&self,target:SourceTarget,operation:u32)->Result<paint_transform::Plan,GpuRasterError> {
        prepared_raster_output(self.restore_preflight.as_ref().and_then(|restore|restore.transforms.iter().find(|(at,_)|*at==(target,operation))).map(|(_,plan)|*plan))
    }
    pub(crate) fn accepted_material_tiles<'a>(&self,batch:&DabBatch,context:BrushEncodingContext<'a>)->Result<std::borrow::Cow<'a,[BrushTile]>,GpuRasterError> {
        let preview=context.target.is_preview();
        let rectangular=context.target==(BrushEncodingTarget::Preview {from_persistent:true}) && !Self::sparse_preview(context.batches);
        let tiles=if rectangular {
            let Some(restore)=&self.restore_preflight else {return prepared_raster_output(None);};
            let Key::Frame {outputs,..}=&restore.key else {return prepared_raster_output(None);};
            std::borrow::Cow::Owned(rectangular_preview_pages(outputs,batch,context.target_extent).map(|coordinate| {
                let planned=context.tiles.iter().find(|tile|tile.coordinate==coordinate);
                BrushTile {coordinate,local:planned.map_or(PixelRect::EMPTY,|tile|tile.local),
                    dabs:planned.map_or(batch.first_dab..batch.first_dab,|tile|tile.dabs.clone()),indices:Vec::new()}
            }).collect())
        } else {std::borrow::Cow::Borrowed(context.tiles)};
        for tile in tiles.iter() {
            self.accepted_raster_output(batch.target,if preview {Output::PreviewColor(tile.coordinate)}else {Output::Color(tile.coordinate)})?;
        }
        Ok(tiles)
    }
    pub(crate) fn clear_preview_pages(&mut self) {
        self.preview_layers.clear();self.preview_coverage_pages.clear();self.preview_working=None;
    }
    pub(crate) fn prepare_preview_outputs(&mut self,level:u32)->Result<(),GpuRasterError> {
        let reserved=self.restore_preflight.as_mut().and_then(|restore|restore.preview.take());
        let outputs=self.restore_preflight.as_ref().and_then(|restore|match &restore.key {
            Key::Frame {outputs,..}=>Some(outputs.iter().copied().filter(|(_,output)|output.preview()).collect::<BTreeSet<_>>()),_=>None,
        }).unwrap_or_default();
        self.preview_coverage_pages.retain(|page|page.primary.size().width==PAGE_SIZE>>level);
        let mut idle=None;
        for &(target,output) in &outputs {
            if output.preview_present(self,target,level) {continue;}
            let (idle_colors,idle_coverage)=idle.get_or_insert_with(|| {
                let colors=self.preview_layers.iter().map(|(&target,layer)|(target,layer.pages.iter().enumerate().rev()
                    .filter(|(_,page)|page.primary.size().width==PAGE_SIZE>>level && !outputs.contains(&(target,Output::PreviewColor(page.coordinate)))).map(|(index,_)|index).collect())).collect::<BTreeMap<_,Vec<_>>>();
                let wanted=outputs.iter().map(|&(_,output)|output).collect::<BTreeSet<_>>();
                let mut coverage=BTreeMap::<_,Vec<_>>::new();
                for (index,page) in self.preview_coverage_pages.iter().enumerate().rev() {
                    let shape=page.shape();
                    if !wanted.contains(&Output::PreviewCoverage(page.coordinate,shape.0,shape.1)) {coverage.entry(shape).or_default().push(index);}
                }
                (colors,coverage)
            });
            let coordinate=output.coordinate();
            match output {
                Output::PreviewColor(_)=>{
                    if let Some(index)=idle_colors.get_mut(&target).and_then(Vec::pop) {
                        let page=self.preview_layers.get_mut(&target).unwrap().pages.move_to(index,coordinate);
                        page.active_secondary=false;page.clear_stroke_start();page.release_bindings();
                    }
                },
                Output::PreviewCoverage(_,slabs,rgba)=>{
                    if let Some(index)=idle_coverage.get_mut(&(slabs,rgba)).and_then(Vec::pop) {
                        let page=self.preview_coverage_pages.move_to(index,coordinate);
                        page.owner=None;page.active_secondary=false;page.release_bindings();
                    }
                },_=>{},
            }
        }
        let missing=outputs.into_iter().filter(|&(target,output)|!output.preview_present(self,target,level)).collect::<Vec<_>>();
        let bytes=missing.iter().map(|(_,output)|output.bytes(self,level)).sum();
        if bytes==0 {
            self.preview_working=reserved;
            for layer in self.preview_layers.values_mut() {layer.pages.retain(|page|page.primary.size().width==PAGE_SIZE>>level);}
            return Ok(());
        }
        let reservation=match reserved.filter(|reserved|reserved.bytes()>=bytes) {
            Some(reserved)=>reserved,None=>self.admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh).map_err(crate::frame_demand::Waiting::error)?,
        };
        for (target,output) in missing {match output {
            Output::PreviewColor(coordinate)=>self.preview_layers.entry(target).or_default().pages.push(LayerPage {derived:None,coordinate,
                primary:resident::Resident::unwritten(create_page_surface(&self.device,[PAGE_SIZE>>level;2],self.device.working_format(),"prepared preview color",&self.raster_tiers.paint)),
                secondary:None,active_secondary:false,primary_needs_clear:true,stroke_start:None}),
            Output::PreviewCoverage(coordinate,slabs,rgba)=>self.preview_coverage_pages.push(self.create_stroke_coverage_page(coordinate,PAGE_SIZE>>level,slabs,rgba)),
            Output::PreviewCompanion(coordinate)=>{
                let surface=resident::Resident::unwritten(create_page_surface(&self.device,[PAGE_SIZE>>level;2],self.device.working_format(),"prepared preview companion",&self.raster_tiers.paint));
                let page=prepared_raster_output(self.preview_pages_mut(target).and_then(|pages|pages.at_mut(coordinate)))?;
                page.secondary=Some(surface);
            },_=>unreachable!(),
        }}
        self.commit_raster_working(reservation);
        for layer in self.preview_layers.values_mut() {layer.pages.retain(|page|page.primary.size().width==PAGE_SIZE>>level);}
        Ok(())
    }
    #[allow(clippy::type_complexity)]
    fn raster_outputs(&self,packet:FramePacket<'_>,plans:&[Vec<BrushTile>])
        ->(Vec<(SourceTarget,Output)>,Vec<(SourceTarget,[u32;2],layer_core::StrokeId)>,Vec<((SourceTarget,u32),paint_transform::Plan)>) {
        if packet.dab_batches.is_empty() && self.fill_preview.is_none() {
            return (self.wet_plan.outputs.iter().map(|&(target,c)|(target,Output::Color(c))).collect(),Vec::new(),Vec::new());
        }
        let mut outputs=BTreeSet::new();let mut fresh_starts=BTreeSet::new();let mut transforms=Vec::new();
        let from_persistent=self.preview_from_persistent(packet.dab_batches);
        let rectangular=from_persistent && !Self::sparse_preview(packet.dab_batches);
        let previews:Vec<_>=packet.dab_batches.iter().zip(plans).map(|(batch,tiles)|Self::preview_pages(packet.dab_batches,batch,tiles,packet.scene.target_extent(batch.target))).collect();
        for ((batch,tiles),coordinates) in packet.dab_batches.iter().zip(plans).zip(&previews) {
            let target=batch.target;
            let coverage=target.is_coverage().then(||packet.scene.mask(packet.scene.source_owner(target).unwrap()).unwrap().1);
            if let DabBatchKind::RasterOperation(index)=batch.kind && let Some(operation)=packet.scene.operations(target).and_then(|operations|operations.get(index as usize))
                && let layer_core::RasterOperationKind::Transform(transform)=&operation.kind {
                let geometry=[if coverage.is_some() {RasterPlane::Mask}else {RasterPlane::Color},RasterPlane::WatercolorWetness].map(|plane|self.content_pages(packet,target,plane,&outputs));
                let base=coverage.is_none().then(||transform.source_base.as_ref().or_else(||self.tiled_sources.get(&target))).flatten();
                let plan=paint_transform::Plan::of(geometry.each_ref().map(|pages|pages.iter().copied()),base,operation.coverage.selection.as_ref(),packet.scene.target_extent(target));
                let [color,wetness]=plan.writes(transform,packet.scene.target_extent(target),&geometry[1]);
                outputs.extend(color.into_iter().map(|c|(target,coverage.map_or(Output::Color(c),|source|Output::Mask(c,source.default_coverage.to_bits())))));
                outputs.extend(wetness.into_iter().map(|c|(target,Output::Wetness(c))));
                transforms.push(((target,index),plan));continue;
            }
            if uses_stamp_storage_batch(batch) {
                continue;
            }
            if let Some(source)=coverage {
                for c in page_coordinates(batch_pixel_rect(batch,source.domain)) {outputs.insert((target,Output::Mask(c,source.default_coverage.to_bits())));}
                continue;
            }
            let pass=BrushPassPlan::for_style(&batch.style);
            let destinations=brush_tiles::destinations(tiles,batch_pixel_rect(batch,packet.scene.target_extent(target)),
                preview_batch(batch) && rectangular,batch.first_dab);
            let unwritten:BTreeSet<_>=destinations.iter().map(|tile|tile.coordinate).filter(|c|!outputs.contains(&(target,Output::Color(*c)))).collect();
            if batch.kind==DabBatchKind::Persistent {
                for tile in destinations.iter() {
                    let c=tile.coordinate;outputs.insert((target,Output::Color(c)));
                    if pass.coverage {outputs.insert((target,Output::Coverage(c,stroke_coverage_slabs(&batch.style),stable_blender(&batch.style))));}
                }
            }
            let written=page_coordinates(batch_pixel_rect(batch,packet.scene.target_extent(target))).filter(|coordinate|coordinates.contains(coordinate));
            for coordinate in written {
                let rewrites=!from_persistent || outputs.contains(&(target,Output::PreviewColor(coordinate)));
                if writes_coverage(&batch.style,from_persistent) {outputs.insert((target,Output::PreviewCoverage(coordinate,stroke_coverage_slabs(&batch.style),stable_blender(&batch.style))));}
                if rewrites && batch.style.execution!=BrushExecution::Liquify {outputs.insert((target,Output::PreviewCompanion(coordinate)));}
            }
            outputs.extend(coordinates.iter().map(|coordinate|(target,Output::PreviewColor(*coordinate))));
            let planned=match batch.kind {
                DabBatchKind::Persistent=>Self::brush_work_planned(batch,tiles,packet.scene.target_extent(target)),
                DabBatchKind::Preview=>!coordinates.is_empty(),
                _=>false,
            };
            if planned && Self::tracks_stroke_start(batch) && !(batch.kind == DabBatchKind::Preview && from_persistent) {
                let preview=batch.kind==DabBatchKind::Preview;
                for tile in destinations.iter() {
                    if outputs.insert((target,Output::StrokeStart(tile.coordinate,batch.stroke_id,preview))) && !preview && unwritten.contains(&tile.coordinate) {
                        fresh_starts.insert((target,tile.coordinate,batch.stroke_id));
                    }
                }
            }
            if let DabBatchKind::RasterOperation(index)=batch.kind && let Some(operation)=packet.scene.operations(target).and_then(|operations|operations.get(index as usize)) {
                let masking=matches!(operation.kind,layer_core::RasterOperationKind::ApplyMask|layer_core::RasterOperationKind::Erase {..});
                if matches!(operation.kind,layer_core::RasterOperationKind::Fill {..}|layer_core::RasterOperationKind::Gradient {..}|layer_core::RasterOperationKind::Figure(_)|layer_core::RasterOperationKind::Bake {..}|layer_core::RasterOperationKind::FrequencyDetail {..})
                    || masking {
                    let content=masking.then(||self.content_pages(packet,target,RasterPlane::Color,&outputs));
                    let damage=batch_pixel_rect(batch,packet.scene.target_extent(target));
                    for c in page_coordinates(damage) {
                        if content.as_ref().is_none_or(|content|content.contains(&c))
                            || packet.scene.paint_base(target).is_some_and(|base|source_access::paint_base_contains(base,c)) {outputs.insert((target,Output::Color(c)));}
                    }
                    if scene::settles(&operation.kind,damage,packet.scene.target_extent(target)) && self.paint_layers.iter().any(|layer|layer.id==target && layer.watercolor.is_some()) {
                        let wet=self.content_pages(packet,target,RasterPlane::WatercolorWetness,&outputs);
                        outputs.extend(wet.into_iter().map(|c|(target,Output::Wetness(c))));
                    }
                }
            }
        }
        if let Some(fill)=&self.fill_preview && !fill.target.is_coverage() {
            outputs.extend(fill_pages(fill,packet.scene.target_extent(fill.target)).map(|coordinate|(fill.target,Output::PreviewColor(coordinate))));
        }
        for (target,c) in self.destination_pages(packet.dab_batches,plans) {
            outputs.insert((target,Output::Color(c)));
            outputs.insert((target,Output::Companion(c)));
        }
        outputs.extend(self.wet_plan.outputs.iter().map(|&(target,c)|(target,Output::Color(c))));
        (outputs.into_iter().collect(),fresh_starts.into_iter().collect(),transforms)
    }
    fn content_pages(&self,packet:FramePacket<'_>,target:SourceTarget,plane:RasterPlane,planned:&BTreeSet<(SourceTarget,Output)>)->BTreeSet<[u32;2]> {
        let data=[packet.scene.raster(target),packet.restore_rasters.iter().find(|(id,_)|*id==target).map(|(_,root)|root)].into_iter().flatten()
            .filter_map(|root|root.try_data().and_then(Result::ok))
            .chain(self.raster.as_ref().and_then(|runtime|runtime.targets.get(&target)).map(|current|current.contents.data().clone()))
            .chain(self.native_backing(target).cloned()).collect::<Vec<_>>();
        let layer=self.paint_layers.iter().find(|layer|layer.id==target);
        let resident=match (plane,layer) {
            (RasterPlane::Mask,_)=>self.layer_masks.pages.keys().filter(|(id,_)|*id==target).map(|(_,c)|*c).collect(),
            (RasterPlane::Color,Some(layer))=>layer.pages.iter().map(|page|page.coordinate).collect(),
            (RasterPlane::WatercolorWetness,Some(layer))=>layer.watercolor_wetness_pages.iter().map(|page|page.coordinate).collect(),
            _=>Vec::new(),
        };
        resident.into_iter().chain(data.iter().flat_map(|data|data.tiles.keys()).filter(|key|key.plane==plane).map(|key|key.coordinate))
            .chain(planned.iter().filter(|(id,_)|*id==target).filter_map(|(_,output)|output.native_key()).filter(|key|key.plane==plane).map(|key|key.coordinate))
            .collect()
    }
    pub(crate) fn retire_restore(&mut self) {
        if let Some(scene)=&mut self.scene {scene.release_operation_scratch();}
        let bytes=self.staged_restore_bytes();
        if bytes==0 {self.restore_preflight=None;return;}
        let restore=self.restore_preflight.take().unwrap();
        let mut pages=restore.targets.into_iter().flatten().map(|target|target.pages).collect::<Vec<_>>();
        let mut starts=restore.starts;
        let charge=DisplayRetirement {_charge:self.raster_buffers.transfer.charge(bytes),#[cfg(not(target_arch="wasm32"))] _scratch:(Vec::new(),Vec::new())};
        pages.iter_mut().for_each(PreparedPages::discharge);starts.iter_mut().for_each(|(_,_,_,_,page)|page.discharge());
        #[cfg(not(target_arch="wasm32"))]
        let retired=self.device.retirement((pages,starts,charge));
        #[cfg(target_arch="wasm32")]
        let retired={drop((pages,starts));charge};
        self.device.on_queue_done(&self.queue,move|| {#[cfg(not(target_arch="wasm32"))] retired.complete();#[cfg(target_arch="wasm32")] drop(retired);});
    }
    pub(crate) fn empty_page(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],version:&layer_core::raster::ContentVersion)->bool {
        matches!(target,SourceTarget::Paint(_)) && version.matches(&super::contents::empty_page(self.target_extent(target),plane,coordinate))==Some(true)
    }
    pub(crate) fn take_prepared_stroke_start(&mut self,target:SourceTarget,coordinate:[u32;2],stroke:layer_core::StrokeId,preview:bool)->Option<resident::Resident<PageSurface>> {
        let starts=&mut self.restore_preflight.as_mut()?.starts;
        let index=starts.iter().position(|(id,c,old,p,_)|*id==target && *c==coordinate && *old==stroke && *p==preview)?;
        Some(starts.swap_remove(index).4)
    }
    pub(crate) fn admit_preparation_bytes(&mut self,restore:u64,bake:u64)->Result<(),GpuRasterError> {
        self.admit_preparation_with_transforms(restore,bake,None)
    }
    fn retained_preparation_bytes(&self,transforms:Option<&paint_transform::PaintTransforms>)->Result<u64,GpuRasterError> {
        let mut textures=RetainedTextures::default();
        let mut bytes=0u64;
        for layer in &self.paint_layers {
            for page in &layer.pages {
                for surface in std::iter::once(&page.primary).chain(page.secondary.iter()).chain(page.stroke_start.iter().filter(|start|start.storage_bytes()!=0).map(|start|&start.surface)) {
                    if surface.account_texture(&mut textures) {bytes=bytes.checked_add(surface.storage_bytes()).ok_or(GpuRasterError::SizeOverflow)?;}
                }
            }
            for surface in layer.watercolor_wetness_pages.iter().map(|page|&page.surface) {
                if surface.account_texture(&mut textures) {bytes=bytes.checked_add(surface.storage_bytes()).ok_or(GpuRasterError::SizeOverflow)?;}
            }
        }
        if let Some(commit)=self.restore_preflight.as_ref().and_then(|restore|restore.commit.as_ref()) {
            bytes=bytes.checked_add(commit.preparation_bytes(&mut textures)).ok_or(GpuRasterError::SizeOverflow)?;
        }
        bytes=bytes.checked_add(self.stamp.merging_page_bytes(&mut textures)).ok_or(GpuRasterError::SizeOverflow)?;
        let mut masks=std::collections::BTreeSet::new();
        for page in self.layer_masks.pages.values() {if masks.insert(page.allocation_identity()) {bytes=bytes.checked_add(page.storage_bytes()).ok_or(GpuRasterError::SizeOverflow)?;}}
        bytes=bytes.checked_add(self.scale_display.as_ref().map_or(0,|cache|cache.resident_bytes()))
            .and_then(|bytes|bytes.checked_add(transforms.or(self.transforms.as_deref()).map_or(0,|transforms|transforms.preparation_bytes(&mut textures))))
            .ok_or(GpuRasterError::SizeOverflow)?;
        Ok(bytes.saturating_add(self.staged_restore_bytes()))
    }
    fn preparation_limit(&mut self)->Result<u64,GpuRasterError> {
        self.refresh_preparation_memory();
        Ok(self.memory.display_grant().checked_add(self.memory.raster_grant()).ok_or(GpuRasterError::SizeOverflow)?
            .saturating_sub(self.retired_display_bytes.used()))
    }
    pub(crate) fn preparation_fits(&mut self,projected:u64,transforms:Option<&paint_transform::PaintTransforms>)->Result<bool,GpuRasterError> {
        if self.native_edit.is_none() {return Ok(true);}
        let limit=self.preparation_limit()?;
        Ok(projected.checked_add(self.retained_preparation_bytes(transforms)?).ok_or(GpuRasterError::SizeOverflow)?<=limit)
    }
    pub(crate) fn admit_preparation_with_transforms(&mut self,restore:u64,bake:u64,transforms:Option<&paint_transform::PaintTransforms>)->Result<(),GpuRasterError> {
        if self.native_edit.is_none() {return Ok(());}
        let limit=self.preparation_limit()?;
        let projected=restore.checked_add(bake).ok_or(GpuRasterError::SizeOverflow)?;
        let mut retained=self.retained_preparation_bytes(transforms)?;
        let mut bytes=projected.checked_add(retained).ok_or(GpuRasterError::SizeOverflow)?;
        if bytes>limit.max(retained) {
            if self.factory.device_memory_limit().is_some_and(|limit|projected.saturating_add(self.pinned_paint_bytes()).saturating_add(self.source_tiles.borrow().non_slot_bytes())>limit) {
                self.preparation_memory(0);
                return Err(GpuRasterError::SourceWorkingSetExceeded);
            }
            let encoder=submission::CommandEncoder::new(&self.device,&Default::default());
            let trim=bytes>limit.max(retained) && !transforms.is_some_and(|transforms|transforms.has_preview());
            let (mut pages,leases)=if trim {self.evict_color(u64::MAX,&[],&[])} else {Default::default()};
            let retired=pages.iter().map(PageSurface::storage_bytes).sum::<u64>();
            if trim {
                retained=self.retained_preparation_bytes(transforms)?;
                bytes=projected.checked_add(retained).ok_or(GpuRasterError::SizeOverflow)?;
            }
            if retired!=0 {
                let retirement=self.retired_display_bytes.charge(retired);
                pages.iter_mut().for_each(PageSurface::discharge);
                let charge=DisplayRetirement {_charge:retirement,
                    #[cfg(not(target_arch="wasm32"))] _scratch:(pages,Vec::new())};
                #[cfg(not(target_arch="wasm32"))]
                let wake=self.preparation_wake.clone();
                encoder.retire((charge,leases));
                #[cfg(not(target_arch="wasm32"))]
                if let Some(wake)=wake {encoder.on_submitted_work_done(move||wake());}
                self.last_submission=encoder.submit(&self.queue);
                self.publish_memory();
            }
            self.preparation_memory(bytes);
            self.factory.memory_budget().flush_reports();
            let [scene, raster] = self.preparation_memory_limits();
            let retiring=self.retired_display_bytes.used();
            let fresh = scene.checked_add(raster).ok_or(GpuRasterError::SizeOverflow)?.saturating_sub(retiring);
            if bake!=0 && self.close_overcommits(bake) {return Ok(());}
            if bytes>fresh.max(retained) && retiring==0 {
                self.preparation_memory(0);
                return Err(GpuRasterError::SourceWorkingSetExceeded);
            }
            Err(GpuRasterError::NotReady)
        } else {Ok(())}
    }
    pub(crate) fn staged_restore_bytes(&self)->u64 {
        self.restore_preflight.as_ref().map_or(0,|restore|restore.targets.iter().flatten().map(|target|target.pages.storage_bytes()).sum::<u64>()
            +restore.starts.iter().map(|(_,_,_,_,page)|page.charged_bytes()).sum::<u64>())
    }
    pub(crate) fn projected_restore_bytes(&self)->u64 {
        self.restore_preflight.as_ref().map_or(0,|restore|{
            let projected=restore.targets.iter().flatten()
                .try_fold(self.unreserved_preview_bytes(restore).saturating_add(Self::unreserved_original_bytes(restore)),|bytes,target|bytes.checked_add(target.projected_bytes(self)?).ok_or(GpuRasterError::SizeOverflow))
                .unwrap_or(u64::MAX);
            if projected==u64::MAX {return projected;}
            projected.saturating_sub(restore.growth.as_ref().map_or(0,|(_,raster)|raster.bytes()))
        })
    }
    pub(crate) fn presents_commit(&self,packet:FramePacket<'_>)->bool {
        let filled=self.fill_preview_shown.as_ref().filter(|(_,receipt)|!receipt.discarded()).map(|((_,_,target),_)|*target);
        packet.dab_batches.iter().any(|batch|match batch.kind {
            DabBatchKind::RasterOperation(index)=>packet.scene.operations(batch.target).and_then(|operations|operations.get(index as usize)).is_some_and(|operation|match operation.kind {
                layer_core::RasterOperationKind::Transform(_)=>self.transforms.as_ref().is_some_and(|transforms|transforms.previews(batch.target)),
                layer_core::RasterOperationKind::Bake {..}|layer_core::RasterOperationKind::FrequencyDetail {..}=>false,
                _=>filled==Some(batch.target),
            }),
            _=>false,
        })
    }
    fn closing_footprint(&self,scene:SceneView<'_>,private_publication:Option<(SourceTarget,&RasterRevision)>,finalizes_prefix:bool)->crate::memory::CloseFootprint {
        let Some(restore)=&self.restore_preflight else {return Default::default();};
        let capture=if self.native_edit.is_some() && restore.native.is_none() && restore.awaits_capture {self.closing_capture(scene,restore.outputs(),private_publication)}else {0};
        let mut footprint=crate::memory::CloseFootprint {capture,finalization:0};
        if !finalizes_prefix {return footprint;}
        let projected=self.projected_restore_bytes();
        if projected==u64::MAX {return footprint;}
        let (tiles,space)=(self.source_tiles.borrow(),self.document_color().space);
        footprint.finalization=restore.targets.iter().flatten().flat_map(|target|target.pending[target.next..].iter().filter(|source|
            restore.growth_keys().binary_search(&(target.target,source.output().coordinate())).is_err())).filter_map(|source|source.inputs(space).ok().flatten())
            .map(|inputs|inputs.additional_bytes(&tiles)).fold(projected,u64::saturating_add);
        footprint
    }
    fn unreserved_original_bytes(restore:&RestorePreflight)->u64 {
        match &restore.key {Key::Frame {atlases,..}|Key::Originals {atlases,..} if restore.originals.is_none()=>atlases.saturating_mul(liquify::ORIGINAL_ATLAS_BYTES),_=>0}
    }
    fn unreserved_preview_bytes(&self,restore:&RestorePreflight)->u64 {
        if restore.preview.is_some() {return 0;}
        restore.outputs().iter().filter(|(target,output)|output.preview() && !output.preview_present(self,*target,self.preview_level)).map(|(_,output)|output.bytes(self,0)).sum()
    }
    pub(crate) fn staged_transform_source(&self,target:SourceTarget)->Option<(&Arc<RasterData>,&PreparedPages)> {
        self.restore_preflight.as_ref()?.targets.iter().flatten().find(|entry|entry.replace && entry.target==target && entry.complete()).map(|entry|(&entry.data,&entry.pages))
    }
    pub(crate) fn cancels_transform_preview(&self,packet:FramePacket<'_>)->bool {
        self.transforms.as_ref().is_some_and(|transforms|transforms.has_preview())
            && if self.transform_preview.is_none() {!self.has_transform_commit()}else {!packet.dab_batches.is_empty()}
    }
    pub(crate) fn prepare_transform_cancel(&mut self,packet:FramePacket<'_>)->bool {
        if self.snapshot_worker || !self.cancels_transform_preview(packet) {return true;}
        let mut transforms=self.transforms.take().unwrap();
        let result=self.record_restore_uploads(|r,encoder|transforms.prepare_cancel(r,encoder));
        self.transforms=Some(transforms);
        match result {
            Ok(())=>true,
            Err(GpuRasterError::Waiting(_))=>{self.scene_tiers.display.heap().begin_frame();false},
            Err(error) if error.is_preparation_pending()=>false,
            Err(error)=>{if let Some(restore)=&mut self.restore_preflight {restore.failure=Some(error);}true},
        }
    }
    pub(crate) fn prepare_operation_masks(&mut self,packet:FramePacket<'_>)->bool {
        let settlements:Vec<_>=self.wet_plan.ops.iter().filter_map(|(_,op)|match op {crate::watercolor::Op::Settle(settlement)=>Some(settlement.clone()),_=>None}).collect();
        let operations:Vec<_>=packet.dab_batches.iter().filter_map(|batch| {
            let DabBatchKind::RasterOperation(index)=batch.kind else {return None;};
            let operation=packet.scene.operations(batch.target)?.get(index as usize)?;
            scene::reads_coverage_pages(&operation.kind).then(||(batch.target,index,operation,batch_pixel_rect(batch,packet.scene.target_extent(batch.target)),None))
        }).chain(settlements.iter().map(|settlement|(settlement.target,layer_masks::SETTLE_COMMAND,settlement.operation(),PixelRect::full(packet.scene.target_extent(settlement.target)),Some(settlement)))).collect();
        if self.snapshot_worker || operations.is_empty() {return true;}
        let mut held=self.scene.take();
        if held.is_none() {return true;}
        let result=self.record_restore_uploads(|r,encoder| {
            r.drain_image_decodes(encoder)?;
            let mut ready=true;
            for (target,index,operation,damage,settlement) in operations {
                let allowance=r.restore_allowance();
                let declared=held.as_mut().unwrap().declare_operation_masks(r,packet,target,index,operation,damage)?;
                r.extend_close(packet,Some(target),declared.additional_bytes(&r.source_tiles.borrow()));
                r.scene=held.take();
                let accepted=declared.accept_lane(r,allowance);
                held=r.scene.take();
                let (accepted,scene)=(accepted?,held.as_mut().unwrap());
                ready&=accepted.prepare(r)?;
                accepted.track(encoder);
                if let Some(settlement)=settlement {scene.hold_settlement(r,settlement)?;continue;}
                let outputs=r.restore_preflight.as_ref().map_or(&[][..],RestorePreflight::outputs).iter()
                    .filter_map(|(id,output)|match output {Output::Color(page) if *id==target=>Some(*page),_=>None});
                scene.hold_settling_scratch(r,target,&operation.kind,damage,packet.scene.target_extent(target),outputs)?;
            }
            Ok(ready)
        });
        self.scene=held;
        result.unwrap_or_else(|error|!error.is_preparation_pending())
    }
    pub(crate) fn prepare_transform_preview(&mut self,packet:FramePacket<'_>,preview:Option<&layer_render::TransformPreview>)->bool {
        if self.snapshot_worker {return true;}
        let Some(preview)=preview else {
            self.transforms.as_mut().unwrap().cancel_preparation();return true;
        };
        let Ok(reduced)=self.reduced_transform_request(packet) else {return true};
        let Some(request)=reduced else {self.transforms.as_mut().unwrap().cancel_preparation();return true;};
        if !self.compilation.require(self.transform_preview_pipelines(packet,preview,request),startup::BRUSH) {return false;}
        let mut transforms=self.transforms.take().unwrap();
        let result=self.record_restore_uploads(|r,encoder|transforms.prepare_preview(r,encoder,preview,packet.scene,request.plan.level as u32,request.evaluation.fine_capacity().is_some()));
        self.transforms=Some(transforms);
        match result {
            Ok(())=>true,
            Err(GpuRasterError::Waiting(_))=>{self.scene_tiers.display.heap().begin_frame();false},
            Err(error) if error.is_preparation_pending()=>false,
            Err(error)=>{if let Some(restore)=&mut self.restore_preflight {restore.failure=Some(error);}true},
        }
    }
    pub(crate) fn reduced_transform_request(&self,packet:FramePacket<'_>)->Result<Option<scene::scale::Request>,GpuRasterError> {
        let request=scene::scale::request(self,packet)?;
        Ok((request.plan.level>0 && request.evaluation!=scene::scale::Evaluation::Native).then_some(request))
    }
    pub(crate) fn transform_preview_pipelines(&self,packet:FramePacket<'_>,preview:&layer_render::TransformPreview,request:scene::scale::Request)
        ->impl Iterator<Item=&Deferred<wgpu::RenderPipeline>> {
        let pipelines=if request.evaluation.fine_capacity().is_some() {&self.scene_pipelines.fine_resample} else {&self.scene_pipelines.resample};
        let entries:&'static [usize]=if preview.has_mesh() {&[0,1,2,3]} else {&[4,5]};
        let window=Some(self.display_precision(packet.scene).format()).filter(|format|*format!=wgpu::TextureFormat::Rgba32Float);
        std::iter::once(wgpu::TextureFormat::Rgba32Float).chain(window).flat_map(move|format|entries.iter().map(move|&i|&pipelines.mesh(format)[i]))
    }
    pub(crate) fn record_restore_uploads<T>(&mut self,work:impl FnOnce(&mut Self,&mut submission::CommandEncoder)->Result<T,GpuRasterError>)->Result<T,GpuRasterError> {
        let mut encoder=submission::CommandEncoder::new(&self.device,&Default::default());
        std::mem::swap(&mut self.uploads,&mut self.restore_uploads);
        let result=work(self,&mut encoder);
        if encoder.has_work() {
            self.preparation_progress=self.preparation_progress.saturating_add(1);
            #[cfg(not(target_arch="wasm32"))]
            if let Some(wake)=self.preparation_wake.clone() {encoder.on_submitted_work_done(move||wake());}
            self.uploads.finish(&encoder);self.last_submission=encoder.submit(&self.queue);self.metrics.native_restore_submissions+=1;
        }
        std::mem::swap(&mut self.uploads,&mut self.restore_uploads);result
    }
    fn restore_pipelines(&self,kinds:startup::SourceKinds)->crate::compile::Needs {
        crate::compile::Needs {render:kinds.pipelines(&self.scene_pipelines.source).cloned().collect(),..Default::default()}
    }
    pub(crate) fn prepare_raster_uploads(&mut self,requests:&[(Arc<TileBlob>,layer_core::color::RgbSpace,layer_core::color::RgbSpace)])->Result<scene::sources::AcceptedInputs,GpuRasterError> {
        let mut kinds=startup::SourceKinds::default();
        let mut requested=scene::sources::Inputs::default();
        for (blob,source,destination) in requests {
            kinds.include(startup::SourceKinds::for_descriptor(blob.descriptor));requested.raster(blob.clone(),*source,*destination);
        }
        if !self.restore_pipelines(kinds).require(&self.compilation,startup::VALIDATION) {return Err(GpuRasterError::NotReady);}
        let inputs=requested.accept_query(self,None,crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh)?;
        inputs.prepare(self)?;
        let ready=self.record_restore_uploads(|r,encoder| {
            scene::sources::Lease::track(inputs.iter().cloned().collect(),encoder);
            r.drain_image_decodes(encoder)?;let mut ready=true;
            for (blob,source,destination) in requests {
                let read=scene::sources::accepted_raster(&inputs,blob,*source,*destination)?;
                ready&=read.encode(r,encoder,crate::residency::Class::Authored)?;
            }
            Ok(ready)
        })?;
        if ready {Ok(inputs)}else {Err(GpuRasterError::NotReady)}
    }
    pub(crate) fn note_restore_admission<T>(&mut self,admitted:&Result<T,crate::residency::Blocked>) {
        if admitted.is_err() {self.scene_tiers.display.heap().begin_frame();}
        if let Some(restore)=&mut self.restore_preflight {restore.refused=admitted.as_ref().err().cloned();}
    }
    pub(crate) fn restore_preparation(&self)->Option<crate::frame_demand::Outstanding> {
        use crate::frame_demand::{Input,Outstanding,Turn};
        let restore=self.restore_preflight.as_ref().filter(|restore|restore.waiting())?;
        if restore.refused.is_some() && self.lane_waits() {return Some(Outstanding::Blocked(Input::Residency));}
        Some(match restore.wait.observe(self) {
            Turn::Sleep(input)=>Outstanding::Blocked(input),
            Turn::Dormant=>Outstanding::Blocked(Input::Residency),
            Turn::Enter(_)
                if restore.refused.is_none()
                    && restore.targets.iter().flatten().find(|target| !target.complete()).is_some_and(|target| target.decoding(self)) =>
            {
                match self.source_decode_wait(None, self.preparation_wake.as_ref()) {
                    Some(Turn::Sleep(input)) => Outstanding::Blocked(input),
                    Some(Turn::Dormant) => Outstanding::Blocked(Input::Residency),
                    Some(Turn::Enter(_) | Turn::Deliver) | None => Outstanding::Runnable,
                }
            }
            Turn::Enter(_)|Turn::Deliver=>Outstanding::Runnable,
        })
    }
    pub(crate) fn restore_awaits_gpu(&self)->bool {
        self.restore_preflight.as_ref().is_some_and(|restore|matches!(&restore.wait,crate::frame_demand::UnitWait::Input(crate::frame_demand::Producer::Gpu(prefix),_) if prefix.pending()))
    }
    pub(crate) fn restore_pages_ready(&self)->bool {self.restore_preflight.as_ref()
        .and_then(|restore|restore.targets.iter().flatten().find(|target|!target.complete())).is_some_and(|target|target.ready(self))}
    fn replace_restore(&mut self,key:Key,requests:Vec<Request>,originals:Vec<TargetRestore>,commit:Option<paint_transform::PreparedTransformCommit>,transforms:Vec<((SourceTarget,u32),paint_transform::Plan)>) {
        if self.restore_preflight.as_ref().is_none_or(|restore|restore.key!=key || restore.consumed) {
            self.retire_restore();
            self.restore_preflight=Some(RestorePreflight::new(self,key,requests,originals,commit,transforms));
        }
    }
    fn accept_restore_inputs(&mut self)->Result<bool,GpuRasterError> {
        self.adopt_preview_working();
        let Some(index)=self.restore_preflight.as_ref().and_then(|restore|restore.targets.iter().position(|target|target.as_ref().is_some_and(|target|!target.complete()))) else {return Ok(self.reserve_frame_outputs());};
        if self.restore_preflight.as_ref().unwrap().targets[index].as_ref().unwrap().originals.is_some() && !self.reserve_original_atlases() {return Ok(false);}
        let target=self.restore_preflight.as_ref().unwrap().targets[index].as_ref().unwrap();
        let first=target.next;
        let remaining=PREFETCH-usize::from(!matches!(target.pending[first],SourcePage::Output(_)));
        let indices=std::iter::once(first).chain(target.pending.iter().enumerate().skip(first)
            .filter(|(index,source)|*index!=first && !matches!(source,SourcePage::Output(_))).take(remaining).map(|(index,_)|index)).collect::<Vec<_>>();
        let mut stepping=false;
        for at in indices {
            let target=self.restore_preflight.as_ref().unwrap().targets[index].as_ref().unwrap();
            let Some(inputs)=target.pending[at].inputs(self.document_color().space)? else {break;};
            if at<target.allocated && target.inputs.contains(&inputs) {continue;}
            let required=at==first;
            let step=target.step_end(at);
            let last=if stepping || !required {step}else {target.pending.len()};
            let [least,most]=[step,last].map(|end|target.step_bytes(self,end));
            let growth=self.restore_preflight.as_ref().unwrap().growth_keys();
            let [least_growth,most_growth]=[step,last].map(|end|target.prepaid_growth(self,end,growth));
            let prepaid_source=growth.binary_search(&(target.target,target.pending[at].output().coordinate())).is_ok();
            let (least,most)=(least?.saturating_sub(least_growth),most?.saturating_sub(most_growth));
            let mut selected=(step,0,0);
            let accepted=inputs.accept(self,&mut selected,|selected,r,inputs| {
                let bytes=inputs.additional_bytes(&r.source_tiles.borrow());
                let growth_source=if prepaid_source {bytes}else {0};
                let preview=if required {r.restore_preflight.as_ref().map_or(0,|restore|r.unreserved_preview_bytes(restore))}else {0};
                let admitted=if required {
                    let admitted=r.admit_group_within(least.saturating_add(preview),most.saturating_add(preview),bytes-growth_source,crate::frame_demand::Allowance::Fresh);
                    r.note_restore_admission(&admitted);
                    admitted
                } else {
                    r.admit_optional_group(least,bytes-growth_source,&mut Vec::new())
                };
                admitted.map(|(source,mut held)| {
                    if preview!=0 {r.restore_preflight.as_mut().unwrap().preview=held.split(preview);}
                    let whole=held.bytes()!=least || least==most;
                    *selected=(if whole {last}else {step},if whole {most_growth}else {least_growth},growth_source);
                    (source,(held.bytes()!=0).then_some(held))
                }).ok()
            },|selected,r| {
                let (end,growth_raster,growth_source)=*selected;
                let allocated=r.restore_preflight.as_ref().unwrap().targets[index].as_ref().unwrap().allocated;
                let mut growth=None;
                if growth_raster!=0 || growth_source!=0 {
                    let (display,raster)=r.restore_preflight.as_mut().unwrap().growth.as_mut().expect("wet growth has ordinary reservations");
                    growth=Some((display.split(growth_source).expect("wet growth source was admitted"),
                        raster.split(growth_raster).expect("wet growth output was admitted")));
                }
                let result=if end<=allocated {Ok(())}else {r.record_restore_uploads(|r,encoder| {
                    let mut restore=r.restore_preflight.take().unwrap();
                    let result=restore.targets[index].as_mut().unwrap().allocate(r,encoder,end);
                    r.restore_preflight=Some(restore);result
                })};
                if let Some((display,raster))=growth {drop(display);r.commit_raster_working(raster);}
                result
            },|_,r,(_,raster)| {
                if let Some(reservation)=raster {r.commit_raster_working(reservation);}
                Ok(())
            });
            stepping|=selected.0==step;
            match accepted {
                Ok(Some(((),inputs)))=>self.restore_preflight.as_mut().unwrap().targets[index].as_mut().unwrap().inputs.extend(inputs)?,
                Ok(None)=>break,
                Err(error) if error.is_preparation_pending()=>break,
                Err(error)=>return Err(error),
            }
        }
        let target=self.restore_preflight.as_ref().unwrap().targets[index].as_ref().unwrap();
        Ok(target.pending[first].inputs(self.document_color().space)?.is_some_and(|inputs|
            target.inputs.contains(&inputs) && first<target.allocated) && self.reserve_frame_outputs())
    }
    pub(crate) fn restore_allowance(&self)->crate::frame_demand::Allowance {
        self.restore_preflight.as_ref().and_then(|restore|restore.wait.eligible(self)).unwrap_or(crate::frame_demand::Allowance::Fresh)
    }
    fn advance_restore(&mut self)->Result<bool,GpuRasterError> {
        use crate::frame_demand::{Allowance,Producer,Turn,UnitWait};
        let Some(restore)=self.restore_preflight.as_ref() else {return Ok(true);};
        if restore.refused.is_some() && self.lane_waits() {return Ok(false);}
        let allowance=match restore.wait.observe(self) {
            Turn::Enter(allowance)=>allowance,
            Turn::Deliver=>{
                let restore=self.restore_preflight.as_mut().unwrap();
                (restore.failure,restore.wait)=(restore.wait.ended(),UnitWait::default());
                return Ok(true);
            },
            Turn::Sleep(_)|Turn::Dormant=>return Ok(false),
        };
        let compiling=restore.targets.iter().flatten().find(|target|!target.complete()).map(|target|self.restore_pipelines(target.source_kinds()))
            .filter(|needs|!needs.require(&self.compilation,startup::VALIDATION));
        let restore=self.restore_preflight.as_mut().unwrap();
        restore.refused=None;
        restore.wait=compiling.map_or(UnitWait::Ready(allowance),|needs|UnitWait::Input(Producer::Compile(Arc::new(needs)),allowance));
        if restore.wait!=UnitWait::Ready(allowance) {return Ok(false);}
        let result=if self.accept_restore_inputs()? {self.record_restore_uploads(|r,encoder| {
            r.drain_image_decodes(encoder)?;
            let mut restore=r.restore_preflight.take().unwrap();
            restore.prefix=Some(encoder.submission());
            let result=restore.targets.iter_mut().flatten().find(|target|!target.complete()).map_or(Ok(()),|target|target.advance(r,encoder,&mut restore.originals));
            r.restore_preflight=Some(restore);result
        })} else {Err(GpuRasterError::NotReady)};
        let lane=self.lane_hold().is_some() || self.lane_exhausted();
        let restore=self.restore_preflight.as_mut().unwrap();
        if let Some(need)=restore.refused.clone().filter(|_|!lane) {
            restore.wait=if restore.cursor()==restore.footprint {UnitWait::refused(need,allowance)} else {
                restore.footprint=restore.cursor();
                restore.prefix.clone().map_or(UnitWait::Ready(Allowance::Fresh),|prefix|UnitWait::Input(Producer::Gpu(prefix),Allowance::Fresh))
            };
        }
        if let Err(error)=result {
            if error.is_preparation_pending() {return Ok(false);}
            restore.failure=Some(error);
        }
        Ok(restore.complete())
    }
    fn adopt_preview_working(&mut self) {
        let Some(restore)=self.restore_preflight.as_ref() else {return;};
        let bytes=self.unreserved_preview_bytes(restore);
        if bytes==0 {return;}
        if let Some(held)=self.preview_working.take().filter(|held|held.bytes()>=bytes) {self.restore_preflight.as_mut().unwrap().preview=Some(held);}
    }
    fn reserve_preview_outputs(&mut self)->bool {
        let Some(restore)=self.restore_preflight.as_ref() else {return true;};
        let bytes=self.unreserved_preview_bytes(restore);
        if bytes==0 {return true;}
        let admitted=self.admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh);
        self.note_restore_admission(&admitted);
        self.restore_preflight.as_mut().unwrap().preview=admitted.ok();self.restore_preflight.as_ref().unwrap().preview.is_some()
    }
    fn reserve_frame_outputs(&mut self)->bool {self.reserve_preview_outputs() && self.reserve_original_atlases()}
    fn reserve_original_atlases(&mut self)->bool {
        let Some(restore)=self.restore_preflight.as_ref() else {return true;};
        let bytes=Self::unreserved_original_bytes(restore);
        if bytes==0 {return true;}
        let admitted=self.admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh);
        self.note_restore_admission(&admitted);
        let restore=self.restore_preflight.as_mut().unwrap();
        restore.originals=admitted.ok();restore.originals.is_some()
    }
    fn restore_ready(&mut self)->bool {
        let ready=match self.advance_restore() {
            Ok(ready)=>ready,
            Err(error) if error.is_preparation_pending()=>false,
            Err(error)=>{self.restore_preflight.as_mut().unwrap().failure=Some(error);true},
        };
        if ready && let Some((source,raster))=self.restore_preflight.as_mut().and_then(|restore|restore.growth.take()) {
            drop(source);self.commit_raster_working(raster);
        }
        ready
    }
    pub(crate) fn hold_restore_scalar(&mut self,prepared:object_image_mips::PreparedRasterTile) {
        if let Some(target)=self.restore_preflight.as_mut().and_then(|restore|restore.targets.iter_mut().flatten().find(|target|!target.complete()))
            && target.awaits(&prepared.blob) && target.held(&prepared.blob).is_none() {target.scalars.push(prepared);}
    }
    pub(crate) fn prepare_raster_restores(&mut self,packet:FramePacket<'_>)->bool {
        if self.snapshot_worker && packet.dab_batches.is_empty() {
            self.release_stamp_reservation();
            return self.raster_restore_backing_ready(packet);
        }
        let mut plans=match brush_tiles::plan_packet(packet,|target|packet.scene.target_extent(target)) {Ok(plans)=>plans,Err(_)=>return true,};
        liquify::Liquify::extend_required_plans(self,packet,&mut plans);
        if !self.reserve_stamp(packet,&plans) {return false;}
        self.prepare_raster_outputs(packet,&plans)
    }
    pub(crate) fn prepare_brush_inputs(&mut self,preview:&BTreeSet<SourceTarget>,contact:Option<Arc<scene::PreviewStamps>>)
        ->Result<scene::sources::AcceptedInputs,GpuRasterError> {
        let held=contact.as_ref().and_then(|stamps|self.held_brush.take().filter(|held|Arc::ptr_eq(&held.stamps,stamps)));
        let restore=self.restore_preflight.as_ref().ok_or(GpuRasterError::Invariant("brush footprint is not prepared"))?;
        let Key::Frame {required,outputs,..}=&restore.key else {return Err(GpuRasterError::Invariant("brush footprint is not a frame"));};
        let mut coordinates:BTreeSet<_>=required.iter().flat_map(|(target,coordinates)|coordinates.iter().map(move |coordinate|(*target,*coordinate))).collect();
        coordinates.extend(outputs.iter().map(|(target,output)|(*target,output.coordinate())));
        coordinates.retain(|(target,_)|!target.is_coverage());
        let (mut residents,mut state,mut tiles)=held.map_or_else(Default::default,|held|(Arc::unwrap_or_clone(held.residents),Arc::unwrap_or_clone(held.state),held.tiles));
        if tiles.keys().any(|tile|!coordinates.contains(tile)) {
            tiles.retain(|tile,_|coordinates.contains(tile));
            residents.retain(|(target,_,coordinate),_|coordinates.contains(&(*target,*coordinate)));
            state.retain(|(target,coordinate,_),_|coordinates.contains(&(*target,*coordinate)));
        }
        let mut identity=Vec::new();
        for (target,coordinate) in coordinates {
            if contact.is_some() {
                identity.clear();
                self.visit_brush_tile(restore,outputs,preview,target,coordinate,&mut |slot,resident|identity.push((slot,resident.map_or(0,BrushReference::identity))))?;
                if tiles.get(&(target,coordinate)).is_some_and(|held|*held==identity) {continue;}
                residents.remove(&(target,RasterPlane::Color,coordinate));
                let [first,last]=[scene::sources::BrushState::Coverage(0,false),scene::sources::BrushState::Start(layer_core::StrokeId(u64::MAX))].map(|slot|(target,coordinate,slot));
                state.extract_if(first..=last,|_,_|true).for_each(drop);
                tiles.insert((target,coordinate),identity.clone());
            }
            #[cfg(test)] crate::test_support::PassCounts {brush_acceptances:1,..Default::default()}.record();
            self.visit_brush_tile(restore,outputs,preview,target,coordinate,&mut |slot,resident| {
                let (entry,predicted)=match slot {
                    BrushSlot::Color(predicted)=>(residents.entry((target,RasterPlane::Color,coordinate)).or_default(),predicted),
                    BrushSlot::State(kind,predicted)=>(state.entry((target,coordinate,kind)).or_default(),predicted),
                };
                let family=if predicted {entry.preview.get_or_insert_with(Vec::new)}else {&mut entry.persistent};
                family.extend(resident.map(BrushReference::reference));
            })?;
        }
        let (residents,state)=(Arc::new(residents),Arc::new(state));
        if let Some(stamps)=contact {self.held_brush=Some(HeldBrush {stamps,residents:residents.clone(),state:state.clone(),tiles});}
        #[cfg(test)] crate::test_support::PassCounts {material_neighborhoods:1,..Default::default()}.record();
        Ok(scene::sources::AcceptedInputs::prepare_brush(&BrushPreparation(()),residents,state))
    }
    fn visit_brush_tile(&self,restore:&RestorePreflight,outputs:&[(SourceTarget,Output)],preview:&BTreeSet<SourceTarget>,target:SourceTarget,coordinate:[u32;2],
        visit:&mut dyn FnMut(BrushSlot,Option<&dyn BrushReference>))->Result<(),GpuRasterError> {
        let layer=self.paint_layers.iter().find(|layer|layer.id==target);
        let predicted=preview.contains(&target);
        let persistent=layer.and_then(|layer|layer.pages.at(coordinate));
        let preview=self.preview_pages_at(target,coordinate).find(|_|predicted);
        visit(BrushSlot::Color(false),None);
        if let Some(page)=persistent {
            for surface in std::iter::once(&page.primary).chain(page.secondary.as_ref()) {visit(BrushSlot::Color(false),Some(surface));}
        }
        if predicted && outputs.binary_search(&(target,Output::PreviewColor(coordinate))).is_ok() {
            let page=preview.ok_or(GpuRasterError::Invariant("preview brush input is not allocated"))?;
            visit(BrushSlot::Color(true),None);
            for surface in std::iter::once(&page.primary).chain(page.secondary.as_ref()) {visit(BrushSlot::Color(true),Some(surface));}
        }
        let coverage=layer.into_iter().flat_map(|layer|layer.coverage_pages.all_at(coordinate)).map(|page|(page,false))
            .chain(self.preview_coverage_pages.all_at(coordinate).filter(|_|predicted).map(|page|(page,true)));
        for (page,predicted) in coverage {
            let (slabs,rgba)=page.shape();
            let kind=scene::sources::BrushState::Coverage(slabs,rgba);
            visit(BrushSlot::State(kind,predicted),None);
            for surface in [&page.primary,&page.secondary] {visit(BrushSlot::State(kind,predicted),Some(surface));}
        }
        for (page,predicted) in persistent.map(|page|(page,false)).into_iter().chain(preview.map(|page|(page,true))) {
            if let Some(start)=&page.stroke_start {visit(BrushSlot::State(scene::sources::BrushState::Start(start.state.stroke),predicted),Some(&start.surface));}
        }
        for (_,_,stroke,predicted,surface) in restore.starts.iter().filter(|(id,at,..)|*id==target && *at==coordinate) {
            visit(BrushSlot::State(scene::sources::BrushState::Start(*stroke),*predicted),Some(surface));
        }
        Ok(())
    }
    pub(crate) fn prepare_raster_outputs(&mut self,packet:FramePacket<'_>,plans:&[Vec<BrushTile>])->bool {
        if let Some(batch)=packet.dab_batches.last() {self.live_stroke=Some(batch.stroke_id);}
        if let Some(ready)=self.prepare_raster_plan(packet,plans) {return ready;}
        self.clip_wet_growth();
        self.prepare_raster_plan(packet,plans).expect("a required raster plan cannot refuse optional growth")
    }
    fn prepare_raster_plan(&mut self,packet:FramePacket<'_>,plans:&[Vec<BrushTile>])->Option<bool> {
        let retained=source_access::retained_targets(packet.scene);
        let reset=packet.reset_layers||packet.document_extent!=self.document_extent;
        let mut required:BTreeMap<SourceTarget,BTreeSet<[u32;2]>>=BTreeMap::new();
        for (batch,tiles) in packet.dab_batches.iter().zip(plans) {
            if matches!(batch.target,SourceTarget::Paint(_)) {
                let coordinates=required.entry(batch.target).or_default();
                if !is_pooled_contact_batch(batch) {
                    coordinates.extend(tiles.iter().flat_map(|tile|source_access::neighborhood(tile.coordinate,self.material_offsets(batch))));
                    coordinates.extend(tiles.iter().map(|tile|tile.coordinate));
                }
                if batch.style.stamp_starts_from_canvas(false)
                    || batch.style.stamp_wet_mix() && (batch.kind!=DabBatchKind::Preview || batch.stroke_id.is_transient()) {
                    let extent=packet.scene.target_extent(batch.target);
                    let dabs=packet.dabs.get(batch.first_dab as usize..batch.first_dab as usize+batch.dab_count as usize).unwrap_or_default();
                    layer_render::extend_stamp_touched_pages(coordinates,&batch.style,dabs,extent,0,false);
                }
                if let DabBatchKind::RasterOperation(index)=batch.kind {
                    let extent=packet.scene.target_extent(batch.target);let bounds=batch_pixel_rect(batch,extent);
                    let bounds=packet.scene.operations(batch.target).and_then(|operations|operations.get(index as usize))
                        .map_or(bounds,|operation|scene::operation_read_bounds(operation,bounds,extent));
                    coordinates.extend(page_coordinates(bounds));
                }
            }
        }
        if let Some(pooled) = self.build_pooled_contact_plan(packet, plans) {
            self.collect_pooled_mixed_base_pages(packet, &pooled.persistent_runs, &mut required);
        }
        for batch in packet.dab_batches.iter().filter(|batch|batch.target.is_coverage() && !uses_stamp_storage_batch(batch)) {
            required.entry(batch.target).or_default().extend(page_coordinates(batch_pixel_rect(batch,packet.scene.target_extent(batch.target))));
        }
        for &(target,c) in &self.wet_plan.required {required.entry(target).or_default().insert(c);}
        if let Some(fill)=&self.fill_preview && !fill.target.is_coverage() {
            let extent=packet.scene.target_extent(fill.target);
            required.entry(fill.target).or_default().extend(fill.operations.iter()
                .flat_map(|operation|page_coordinates(scene::operation_read_bounds(operation,pixel_rect(operation.bounds(extent),extent),extent))));
        }
        let originals=liquify::Liquify::required_sources(self,packet,plans,&mut required);
        if !originals.staged.is_empty() {return Some(self.rebuild_originals(packet,originals));}
        self.required_retouch_sources(packet,plans,&mut required);
        for batch in packet.dab_batches {
            if let DabBatchKind::RasterOperation(index)=batch.kind
                && let Some(operation)=packet.scene.operations(batch.target).and_then(|operations|operations.get(index as usize))
                && let layer_core::RasterOperationKind::FrequencyDetail {low,..}=&operation.kind {
                required.entry(SourceTarget::Paint(*low)).or_default().extend(page_coordinates(batch_pixel_rect(batch,packet.scene.target_extent(batch.target))));
            }
        }
        let private=self.non_stamp_publication(packet);
        let roots=retained.iter().filter_map(|(target,scene)| {
            let root=private.filter(|(t,_)|*t==*target).map(|(_,r)|r).or_else(||scene.raster(*target))?;
            Some(FrameRoot {target:*target,revision:root.identity(),published:root.try_data().and_then(Result::ok).map(|data|Arc::as_ptr(&data) as usize),
                restore:packet.restore_rasters.iter().find(|(id,_)|id==target).map(|(_,root)|root.identity()),extent:scene.target_extent(*target)})
        }).collect();
        let bases=retained.iter().filter_map(|(target,scene)|scene.paint_base(*target).map(|base|(*target,Arc::as_ptr(base.image.storage()) as usize,base.offset))).collect();
        let (outputs,fresh_starts,transforms)=self.raster_outputs(packet,plans);
        for (target,output) in outputs.iter().filter(|(_,output)|!output.preview()) {required.entry(*target).or_default().insert(output.coordinate());}
        if self.preview_from_persistent(packet.dab_batches) && !Self::sparse_preview(packet.dab_batches) {
            for batch in packet.dab_batches.iter().filter(|batch|preview_batch(batch) && !uses_stamp_storage_batch(batch) && matches!(batch.target,SourceTarget::Paint(_))) {
                let offsets=self.material_offsets(batch);
                required.entry(batch.target).or_default().extend(rectangular_preview_pages(&outputs,batch,packet.scene.target_extent(batch.target))
                    .flat_map(|coordinate|source_access::neighborhood(coordinate,offsets)));
            }
        }
        let clear_starts=packet.dab_batches.iter().zip(plans).any(|(batch,tiles)|self.clears_stroke_starts(batch,tiles,packet.scene.target_extent(batch.target)));
        let key=Key::Frame {color:self.document_color(),extent:packet.document_extent,reset,clear_starts,roots,bases,
            required:required.iter().map(|(target,coordinates)|(*target,coordinates.iter().copied().collect())).collect(),outputs,fresh_starts,
            growth:self.wet_plan.writes.iter().flat_map(|(&target,writes)|writes.growth.iter().map(move |&coordinate|(target,coordinate))).collect::<BTreeSet<_>>().into_iter().collect(),
            restored:if self.cancels_transform_preview(packet) {self.transforms.as_ref().unwrap().cancel_restores(self)}else {Vec::new()},atlases:originals.atlases};
        if self.restore_preflight.as_ref().is_some_and(|restore|restore.key==key && !restore.consumed && restore.commit.as_ref().is_none_or(|commit|commit.matches(self,packet))) {
            self.fund_close(packet,|finishes|self.closing_footprint(packet.scene,packet.stamp_publication,finishes));
            if !self.prepare_native_admission_for_frame(packet) {return Some(false);}
            self.refresh_memory_limits();return Some(self.restore_ready());}
        let optional=matches!(&key,Key::Frame {growth,..} if !growth.is_empty());
        if !optional {self.retire_restore();}
        let commit=match self.transforms.as_ref().unwrap().prepare_commit(self,packet) {
            Ok(commit)=>commit,Err(error)=>{self.retire_restore();self.restore_preflight=Some(RestorePreflight {key,commit:None,native:None,awaits_capture:false,targets:Vec::new(),failure:Some(error),consumed:false,dependencies_retired:false,starts:Vec::new(),transforms,preview:None,originals:None,growth:None,refused:None,wait:Default::default(),prefix:None,footprint:0});return Some(true);},
        };
        let mut requests=Vec::new();
        for (target,scene) in retained {
            let Some(root)=scene.raster(target) else {continue;};
            let current=self.raster.as_ref().and_then(|runtime|runtime.targets.get(&target));
            let explicit=packet.restore_rasters.iter().find(|(id,_)|*id==target).map(|(_,root)|root);
            let required=required.remove(&target).unwrap_or_default();
            let pending_pub = !reset
                && explicit.is_none()
                && current.is_some_and(|current| {
                    !current.revision.failed()
                        && self.stamp.matches_pending_predecessor(target, root, &current.revision)
                });
            let replace=reset || explicit.is_some() || (!pending_pub && current.is_none_or(|current|current.revision!=*root));
            let wanted=match root.try_data() {
                Some(Ok(data))=>Some(data),Some(Err(_))=>{self.retire_restore();return Some(true);},None=>None,
            };
            let resolved=wanted.is_some();
            let data=if pending_pub {
                if required.is_empty() {continue;}
                current.unwrap().contents.data().clone()
            } else if let Some(data)=wanted {
                if !replace && required.is_empty() {continue;}
                data
            } else if let Some(root)=explicit {
                match root.try_data() {Some(Ok(data))=>data,Some(Err(_))=>{self.retire_restore();return Some(true);},None=>{self.retire_restore();return Some(false);},}
            } else if reset && let Some(current)=current {current.contents.data().clone()
            } else if !required.is_empty() {current.map_or_else(||Arc::new(RasterData::default()),|current|current.contents.data().clone())}else {continue;};
            let replace=if let Some(current)=current {reset || explicit.is_some() || (!pending_pub && resolved && current.revision!=*root)}else {!data.tiles.is_empty()};
            if !replace && required.is_empty() {continue;}
            let before=if reset || !replace {RasterData::default()}else {current.map_or_else(RasterData::default,|current|current.contents.restorable_data())};
            requests.push(Request {target,extent:scene.target_extent(target),before,data,required,base:scene.paint_base(target).cloned(),replace});
        }
        let mut restore=RestorePreflight::new(self,key,requests,Vec::new(),commit,transforms);
        if !restore.reserve_growth(self) {return None;}
        if optional {self.retire_restore();}
        self.restore_preflight=Some(restore);
        self.fund_close(packet,|finishes|self.closing_footprint(packet.scene,packet.stamp_publication,finishes));
        if !self.prepare_native_admission_for_frame(packet) {return Some(false);}
        self.refresh_memory_limits();Some(self.restore_ready())
    }
    fn rebuild_originals(&mut self,packet:FramePacket<'_>,demand:liquify::OriginalDemand)->bool {
        let originals:Vec<_>=demand.staged.iter().map(|(target,_,_,coordinates)|(*target,coordinates.clone())).collect();
        let continues=self.restore_preflight.as_ref().is_some_and(|restore|matches!(&restore.key,Key::Originals {originals:rebuilding,..}
            if originals.iter().all(|(target,coordinates)|rebuilding.iter().any(|(at,all)|at==target && coordinates.iter().all(|coordinate|all.contains(coordinate))))));
        if !continues {
            let mut staged=Vec::new();
            for (target,source,session,coordinates) in demand.staged {
                let data=match source.raster.try_data() {Some(Ok(data))=>data,Some(Err(_))=>return true,None=>return false,};
                staged.push(TargetRestore::originals(target,&source,session,data,&coordinates));
            }
            self.replace_restore(Key::Originals {originals,atlases:demand.atlases},Vec::new(),staged,None,Vec::new());
        }
        self.fund_close(packet,|finishes|self.closing_footprint(packet.scene,packet.stamp_publication,finishes));
        self.refresh_memory_limits();self.restore_ready();
        self.restore_preflight.as_ref().is_some_and(|restore|restore.failure.is_some())
    }
    pub(crate) fn non_stamp_publication<'a>(&self,packet:FramePacket<'a>)->Option<(SourceTarget,&'a RasterRevision)> {
        packet.stamp_publication.filter(|(t,r)|r.try_data().is_none() && self.stamp.merging_target()!=Some(*t) && !packet.dab_batches.iter().any(|b|b.kind==DabBatchKind::Persistent && uses_stamp_storage_batch(b) && b.stroke_end && b.target==*t))
    }
    fn prepare_native_admission_for_frame(&mut self,packet:FramePacket<'_>)->bool {
        if self.native_edit.is_none() || self.restore_preflight.as_ref().is_some_and(|restore|restore.native.is_some() || !restore.awaits_capture) {return true;}
        let outputs=match self.restore_preflight.as_ref().map(|restore|&restore.key) {
            Some(Key::Frame {outputs,..})=>outputs.clone(),_=>return true,
        };
        match self.prepare_native_admission(packet.scene,&outputs,self.non_stamp_publication(packet)) {
            Ok(admission)=>{
                let restore=self.restore_preflight.as_mut().unwrap();
                restore.native=Some(admission);
                restore.wait=Default::default();
                true
            },
            Err(error) if error.is_preparation_pending()=>{
                if self.restore_preflight.as_ref().is_some_and(|restore|restore.refused.is_none()) {
                    let published=self.raster_declarations();
                    self.restore_preflight.as_mut().unwrap().wait=crate::frame_demand::UnitWait::input(crate::frame_demand::Producer::Declaration(published));
                }
                false
            },
            Err(error)=>{self.restore_preflight.as_mut().unwrap().failure=Some(error);true},
        }
    }
    fn roots_await_capture(&self,roots:&[FrameRoot])->bool {
        let settled=self.settling.as_ref().and_then(|pending|pending.capture.as_ref());
        roots.iter().any(|root|root.published.is_none() && !settled.is_some_and(|job|job.publishes(root.target,root.revision)))
    }
    pub(crate) fn has_transform_commit(&self)->bool {self.restore_preflight.as_ref().is_some_and(|restore|restore.commit.is_some())}
    pub(crate) fn take_transform_commit(&mut self)->Option<paint_transform::PreparedTransformCommit> {self.restore_preflight.as_mut()?.commit.take()}
    pub(super) fn consume_restore_preflight(&mut self) {if let Some(restore)=&mut self.restore_preflight {restore.consumed=true;}}
    pub(crate) fn retire_consumed_restore_dependencies(&mut self) {
        if self.wash_work.is_none()
            && let Some(restore)=self.restore_preflight.as_mut().filter(|restore|restore.consumed && !restore.dependencies_retired)
        {
            restore.dependencies_retired=true;
            self.memory.forget_evictable_paint();
            self.memory.invalidate_limits();
        }
    }
    pub(crate) fn take_restore_failure(&mut self)->Option<GpuRasterError> {self.restore_preflight.as_mut().and_then(|restore|restore.failure.take())}
    pub(super) fn validate_restore_publication(&self)->Result<(),GpuRasterError> {
        if let Some(restore)=&self.restore_preflight {
            if !restore.complete() {return Err(GpuRasterError::NotReady);}
            for target in restore.targets.iter().flatten() {
                if !target.target.is_coverage() && !self.paint_layers.iter().any(|layer|layer.id==target.target) {return Err(GpuRasterError::MissingPaintLayer(target.target));}
            }
        }
        Ok(())
    }
    pub(crate) fn validate_raster_outputs(&self)->Result<(),GpuRasterError> {
        let Some(restore)=&self.restore_preflight else {return Ok(());};
        let Key::Frame {outputs,..}=&restore.key else {return Ok(());};
        for (target,output) in outputs {
            let coordinate=output.coordinate();
            let layer=self.paint_layers.iter().find(|layer|layer.id==*target);
            let color=||layer.and_then(|layer|layer.pages.at(coordinate));
            let ready=match output {
                Output::Color(_)=>color().is_some(),
                Output::Companion(_)=>color().is_some_and(|page|page.secondary.is_some()),
                Output::Coverage(_,slabs,rgba)=>layer.is_some_and(|layer|layer.coverage_pages.all_at(coordinate).any(|page|page.shape()==(*slabs,*rgba))),
                Output::Wetness(_)=>layer.is_some_and(|layer|layer.watercolor_wetness_pages.at(coordinate).is_some()),
                Output::Mask(..)=>self.layer_masks.pages.contains_key(&(*target,coordinate)),
                Output::StrokeStart(_,stroke,preview)=>color().map_or(!*preview,|page|page.stroke_start.as_ref().is_some_and(|start|start.state.stroke==*stroke))
                    || restore.starts.iter().any(|(id,c,s,p,_)|id==target && *c==coordinate && s==stroke && (*preview || p==preview)),
                output if output.preview()=>output.preview_present(self,*target,self.preview_level),
                _=>unreachable!(),
            };
            prepared_raster_output(ready.then_some(()))?;
        }
        Ok(())
    }
    pub(super) fn publish_prepared_restore(&mut self,target:SourceTarget,data:&Arc<RasterData>)->Result<(),GpuRasterError> {
        if let Some(error)=self.take_restore_failure() {return Err(error);}
        self.validate_restore_publication()?;
        let restore=self.restore_preflight.as_mut().ok_or(GpuRasterError::Invariant("prepared publish prepared restore state is inconsistent"))?;
        let index=restore.targets.iter().position(|entry|entry.as_ref().is_some_and(|entry|entry.replace && entry.target==target && Arc::ptr_eq(&entry.data,data)))
            .ok_or(GpuRasterError::Invariant("prepared publish prepared restore state is inconsistent"))?;
        if !restore.complete() {return Err(GpuRasterError::NotReady);}
        let target=restore.targets[index].take().unwrap();restore.consumed=true;
        self.publish_restored_pages(target.target,&target.selected,target.pages)?;
        if let Some(native)=&mut self.native_edit {native.backing.insert(target.target,data.clone());}
        Ok(())
    }
    pub(super) fn publish_warm_restore_pages(&mut self)->Result<(),GpuRasterError> {
        self.validate_restore_publication()?;
        let Some(restore)=&mut self.restore_preflight else {return Ok(());};
        let outputs=restore.targets.iter_mut().filter_map(|entry|entry.as_ref().is_some_and(|target|!target.replace && target.originals.is_none())
            .then(||entry.take().unwrap())).collect::<Vec<_>>();
        if !outputs.is_empty() {restore.consumed=true;}
        for target in outputs {self.append_prepared_pages(target.target,target.pages)?;}
        Ok(())
    }
    pub(super) fn append_prepared_pages(&mut self,target:SourceTarget,pages:PreparedPages)->Result<(),GpuRasterError> {
        let PreparedPages {colors,masks,wetness,coverage,companions,starts}=pages;
        if !colors.is_empty() || !wetness.is_empty() || !coverage.is_empty() || !companions.is_empty() {
            let layer=self.paint_layers.iter_mut().find(|layer|layer.id==target).ok_or(GpuRasterError::MissingPaintLayer(target))?;
            for page in colors {layer.pages.put(page);}
            for page in wetness {layer.watercolor_wetness_pages.put(page);}
            layer.coverage_pages.extend(coverage);
            for (c,surface) in companions {layer.pages.at_mut(c).ok_or(GpuRasterError::InvalidExtent)?.secondary=Some(surface);}
        }
        for (c,page) in masks {self.layer_masks.pages.insert((target,c),page);}
        if !starts.is_empty() {self.restore_preflight.as_mut().ok_or(GpuRasterError::InvalidExtent)?.starts.extend(starts.into_iter().map(|(c,id,preview,page)|(target,c,id,preview,page)));}
        Ok(())
    }
    pub(super) fn restore_direct(&mut self,target:SourceTarget,before:&RasterData,data:&RasterData)->Result<(),GpuRasterError> {
        let key=Key::Direct {color:self.document_color(),target,extent:self.target_extent(target),before:DataKey::new(before),after:DataKey::new(data)};
        if self.restore_preflight.as_ref().is_none_or(|restore|restore.key!=key || restore.consumed) {
            self.replace_restore(key,vec![Request {target,extent:self.target_extent(target),before:before.clone(),data:Arc::new(data.clone()),
                required:BTreeSet::new(),base:None,replace:true}],Vec::new(),None,Vec::new());
        }
        if !self.advance_restore()? {
            return Err(GpuRasterError::NotReady);
        }
        if let Some(error)=self.take_restore_failure() {return Err(error);}
        let data=self.restore_preflight.as_ref().unwrap().targets.iter().flatten().find(|entry|entry.target==target).unwrap().data.clone();
        self.publish_prepared_restore(target,&data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restore_pixel(x:u32)->[u8;4] {[32+40*x as u8,64,96,255]}

    #[test]
    fn a_growth_admission_keeps_a_resident_dependency_when_it_borrows_room() {
        let extent=[2*PAGE_SIZE,PAGE_SIZE];
        let mut document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let color=document.composition().color;let target=document.active_target().unwrap();
        let SourceTarget::Paint(handle)=target else {unreachable!()};
        let (resident,missing)=([0,0],[1,0]);
        let tile=RasterTile::backed(TileBlob::encode(color.paint_descriptor(),&restore_pixel(0).repeat(PAGE_SIZE.pow(2) as usize)).unwrap());
        document.artwork.paint.get_mut(handle).unwrap().raster=RasterRevision::backed(RasterData {
            tiles:[(TileKey {plane:RasterPlane::Color,coordinate:resident},tile)].into_iter().collect(),watercolor:None
        });
        let mut r=crate::memory::memory_tests::renderer(color,layer_core::DeviceMemoryFacts {budget_bytes:Some(1<<30),..Default::default()}).unwrap();
        crate::test_support::submit_settled(&mut r,crate::test_support::packet(document.scene(),extent));
        crate::test_support::complete(&r);
        let resident_pages=|r:&WgpuRasterizer|r.paint_layers.iter().find(|layer|layer.id==target).unwrap().pages.iter()
            .map(|page|page.coordinate).collect::<Vec<_>>();
        if !resident_pages(&r).contains(&resident) {
            let version=r.raster_version_for(document.scene(),target,RasterPlane::Color,resident).unwrap();
            let mut page=r.create_page(resident,"backed growth dependency");page.primary_needs_clear=false;
            let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
            let receipt=encoder.submission();let write=page.primary.initialize(&receipt).unwrap();
            {let _pass=encoder.color_pass("backed growth dependency",&write.value().view,wgpu::LoadOp::Clear(wgpu::Color {r:0.02,g:0.05,b:0.12,a:1.}));}
            write.encoded(version).publish(&encoder.submission());
            r.paint_layers.iter_mut().find(|layer|layer.id==target).unwrap().pages.push(page);
            encoder.submit(&r.queue);crate::test_support::complete(&r);
        }
        let data=r.native_backing(target).unwrap().clone();
        let key=|required:Vec<[u32;2]>,growth:Vec<(SourceTarget,[u32;2])>,outputs:Vec<(SourceTarget,Output)>|Key::Frame {
            color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),required:vec![(target,required)],
            outputs,growth,fresh_starts:Vec::new(),restored:Vec::new(),atlases:0
        };
        r.replace_restore(key(Vec::new(),Vec::new(),Vec::new()),Vec::new(),Vec::new(),None,Vec::new());
        assert_eq!(resident_pages(&r),vec![resident]);
        assert!(r.paint_memory_bytes().saturating_sub(r.pinned_paint_bytes())>=Output::Color(resident).bytes(&r,0),
            "the backed neighbor outside the old restore is evictable");
        let mut candidate=RestorePreflight::new(&mut r,key(vec![resident,missing],vec![(target,resident),(target,missing)],
            vec![(target,Output::Color(resident)),(target,Output::Color(missing))]),
            vec![Request {target,extent,before:RasterData::default(),data,required:[resident,missing].into_iter().collect(),base:None,replace:false}],
            Vec::new(),None,Vec::new());
        let entry=candidate.targets[0].as_ref().unwrap();
        assert_eq!(entry.pending.len(),1,"planning the missing backed page reuses the resident neighbor");
        assert_eq!(entry.pending[0].output().coordinate(),missing);
        let growth=entry.projected_bytes(&r).unwrap();
        assert_eq!(growth,Output::Color(missing).bytes(&r,0));
        r.publish_memory();r.factory.memory_budget().flush_reports();r.refresh_memory_limits();
        let limit=r.raster_tiers.raster.limit();
        let room=limit.checked_sub(r.raster_tiers.raster.used()).unwrap();
        let filler=room.checked_sub(growth/2).expect("room for the fixture pressure");
        let _held=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,filler).unwrap();
        r.publish_memory();r.factory.memory_budget().flush_reports();
        assert!(r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used())<growth);
        let before=crate::test_support::PassCounts::snapshot();
        let before_limit=r.raster_tiers.raster.limit();
        let admitted=candidate.reserve_growth(&mut r);
        assert!(admitted,"the missing output can borrow the display room: raster {} of {} (before {before_limit}), display {} of {}, pinned display {}, resident {:?}",
            r.raster_tiers.raster.used(),r.raster_tiers.raster.limit(),r.scene_tiers.display.used(),r.scene_tiers.display.limit(),
            r.current_display_memory_report().pinned_gpu_bytes,resident_pages(&r));
        let admissions=crate::test_support::PassCounts::snapshot().delta(before).raster_admissions;
        assert!(resident_pages(&r).contains(&resident),"ordinary admission cannot evict the backed neighbor omitted from the plan's restore work ({admissions} group admissions)");
        assert!(admissions>=2,"the output requires the lane's ordinary display-room loan");
        assert!(r.restore_preflight.as_ref().unwrap().dependencies()[0].1.is_empty(),"admission has not installed the candidate over the previous plan");
    }

    #[test]
    fn a_pending_capture_counts_its_prepaid_growth_output_once() {
        let extent=[2*PAGE_SIZE,PAGE_SIZE];
        let mut document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let color=document.composition().color;let target=document.active_target().unwrap();
        let mut r=crate::memory::memory_tests::renderer(color,layer_core::DeviceMemoryFacts {budget_bytes:Some(1<<30),..Default::default()}).unwrap();
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        let SourceTarget::Paint(handle)=target else {unreachable!()};
        let root=RasterRevision::pending();
        document.artwork.paint.get_mut(handle).unwrap().raster=root.clone();
        let (required,grown)=([0,0],[1,0]);
        let outputs=vec![(target,Output::Color(required)),(target,Output::Color(grown))];
        let key=Key::Frame {color,extent,reset:false,clear_starts:false,roots:vec![FrameRoot {target,revision:root.identity(),published:None,restore:None,extent}],bases:Vec::new(),
            required:vec![(target,vec![required,grown])],outputs:outputs.clone(),growth:vec![(target,grown)],fresh_starts:Vec::new(),restored:Vec::new(),atlases:0};
        let mut candidate=RestorePreflight::new(&mut r,key,vec![Request {target,extent,before:RasterData::default(),data:Arc::default(),
            required:[required,grown].into_iter().collect(),base:None,replace:false}],Vec::new(),None,Vec::new());
        assert!(candidate.awaits_capture);
        let entry=candidate.targets[0].as_ref().unwrap();
        let growth=Output::Color(grown).bytes(&r,0);
        let required=Output::Color(required).bytes(&r,0);
        assert_eq!(entry.projected_bytes(&r).unwrap(),required+growth);
        assert!(candidate.reserve_growth(&mut r));
        assert_eq!(candidate.growth.as_ref().unwrap().1.bytes(),growth);
        r.restore_preflight=Some(candidate);
        assert_eq!(r.projected_restore_bytes(),required);
        let capture=r.closing_capture(document.scene(),&outputs,None);
        assert!(capture>0,"the pending publication needs a capture");
        let room=capture+required;
        let display_room=r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
        let _display=r.scene_tiers.display.charge(display_room);
        r.publish_memory();r.factory.memory_budget().flush_reports();r.refresh_memory_limits();
        let available=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let _held=r.raster_tiers.paint.charge(available.checked_sub(room).expect("capture and the outstanding required output fit"));
        assert_eq!(r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used()),room);
        let held=r.admit_capture_window(capture,capture,r.projected_restore_bytes(),crate::frame_demand::Allowance::Fresh)
            .expect("the minimum capture and remaining output fit after the growth output was already admitted");
        assert_eq!(held.bytes(),capture);
    }

    fn fill_display_reserve(r:&mut WgpuRasterizer)->crate::residency::Charge {
        let publish=|r:&mut WgpuRasterizer| {r.publish_memory();r.factory.memory_budget().flush_reports();r.refresh_memory_limits();};
        publish(r);
        let held=r.scene_tiers.display.charge(r.current_display_memory_report().pinned_gpu_bytes.saturating_sub(r.scene_tiers.display.used()));
        publish(r);held
    }

    fn restore_window(count:u32)->(WgpuRasterizer,Arc<RasterData>) {
        let (mut r,data)=restore_request(count,|color,target,extent,previous,data|Key::Direct {color,target,extent,before:DataKey::new(previous),after:DataKey::new(data)});
        let outputs=r.projected_restore_bytes();
        let reservation=r.admit_raster_working(outputs,crate::frame_demand::Allowance::Fresh).unwrap();
        r.record_restore_uploads(|r,encoder| {
            let mut restore=r.restore_preflight.take().unwrap();
            let target=restore.targets[0].as_mut().unwrap();let result=target.allocate(r,encoder,target.pending.len());
            r.restore_preflight=Some(restore);result
        }).unwrap();
        r.commit_raster_working(reservation);
        (r,data)
    }

    fn restore_request(count:u32,key:impl FnOnce(layer_core::color::DocumentColor,SourceTarget,[u32;2],&RasterData,&RasterData)->Key)->(WgpuRasterizer,Arc<RasterData>) {
        let extent=[count*PAGE_SIZE,PAGE_SIZE];
        let document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let color=document.composition().color;let target=document.active_target().unwrap();
        let mut r=crate::memory::memory_tests::renderer(color,layer_core::DeviceMemoryFacts {unified:true,..Default::default()}).unwrap();
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        let tile=|x:u32|RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color),
            &restore_pixel(x).repeat(PAGE_SIZE.pow(2) as usize)).unwrap());
        let data=Arc::new(RasterData {tiles:(0..count).map(|x|(TileKey {plane:RasterPlane::Color,coordinate:[x,0]},tile(x))).collect(),watercolor:None});
        let warm=tile(count).wait_backing().unwrap();
        pollster::block_on(r.compilation.prepare_all(startup::SourceKinds::for_descriptor(warm.descriptor).pipelines(&r.scene_pipelines.source))).unwrap();
        let pixels=crate::object_image_mips::prepare_raster_tile(&warm,color.space,&r.device.source_samples).unwrap();
        let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
        scene::Scene::decode_prepared_raster(&mut r,&mut encoder,&warm,color.space,color.space,pixels,crate::residency::Class::Visible).unwrap();
        r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
        let previous=RasterData::default();
        r.replace_restore(key(color,target,extent,&previous,&data),
            vec![Request {target,extent,before:previous,data:data.clone(),required:(0..count).map(|x|[x,0]).collect(),base:None,replace:true}],Vec::new(),None,Vec::new());
        (r,data)
    }

    fn prepare_restore_prefix(r:&mut WgpuRasterizer,count:usize) {
        let color=r.document_color();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        loop {
            if r.restore_preflight.as_ref().unwrap().refused.is_some() && !r.lane_waits() {r.accept_restore_inputs().unwrap();}
            let inputs=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.clone();
            inputs.prepare(r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(r);
            let restore=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap();
            if restore.pending.iter().take(count).all(|source|restore.inputs.ready_for(&source.inputs(color.space).unwrap().unwrap())) {break;}
            assert!(std::time::Instant::now()<deadline,"the admitted prefix's decodes must become ready");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn assert_restore_pixels(r:&WgpuRasterizer,data:&RasterData) {
        let color=r.document_color();
        let restore=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap();
        assert_eq!(restore.pages.colors.len(),data.tiles.len());
        for page in &restore.pages.colors {
            let expected=data.tiles[&TileKey {plane:RasterPlane::Color,coordinate:page.coordinate}].content_version();
            let read=page.primary.read(expected,None).unwrap();let rgba=restore_pixel(page.coordinate[0]);
            let expected=[color.space.decode(f64::from(rgba[0])/255.) as f32,
                color.space.decode(f64::from(rgba[1])/255.) as f32,color.space.decode(f64::from(rgba[2])/255.) as f32,1.];
            for pixel in crate::test_support::float_pixels(r,&read.value().texture) {
                assert!(crate::test_support::max_error(&[pixel],&[expected])<2e-7,"page {:?}: {pixel:?}",page.coordinate);
            }
        }
    }

    #[test]
    fn a_restore_window_only_consumes_its_admitted_ready_prefix() {
        let (mut r,data)=restore_window(4);
        let held=fill_display_reserve(&mut r);let budget=r.factory.memory_budget().clone();
        let space=r.document_color().space;
        let allowance=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().pending[..2].iter()
            .map(|page|page.inputs(space).unwrap().unwrap().additional_bytes(&r.source_tiles.borrow())).sum::<u64>();
        let pressure=budget.admit_import(budget.import_headroom_bytes().checked_sub(allowance).unwrap()).unwrap();
        assert!(r.accept_restore_inputs().unwrap());
        let restore=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap();
        assert_eq!(restore.inputs.len(),2,"real Core working admission must accept two of the four source pages");
        assert_eq!(restore.next,0);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        prepare_restore_prefix(&mut r,2);
        let before=crate::test_support::PassCounts::snapshot();
        assert!(!r.advance_restore().expect("a refused suffix must wait instead of escaping the restore"));
        let restore=r.restore_preflight.as_ref().unwrap();
        assert!(restore.failure.is_none(),"an unaccepted suffix was consumed: {:?}",restore.failure);
        assert_eq!(restore.targets[0].as_ref().unwrap().next,2,"the accepted prefix must commit before the refused suffix");
        crate::test_support::complete(&r);drop((pressure,held));
        r.publish_memory();budget.flush_reports();r.refresh_memory_limits();
        loop {
            let complete=r.advance_restore().expect("a refused suffix must wait instead of escaping the restore");
            let restore=r.restore_preflight.as_ref().unwrap();
            assert!(restore.failure.is_none(),"an unaccepted suffix was consumed: {:?}",restore.failure);
            crate::test_support::complete(&r);
            if complete {break;}
            assert!(std::time::Instant::now()<deadline,"the restore must advance across admitted prefixes");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).source_input_misses,0);
        let restore=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap();
        assert_eq!(restore.next,4);
        assert_restore_pixels(&r,&data);
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_two_target_restore_finishes_in_room_too_small_for_both_targets_inputs_at_once() {
        let extent=[PAGE_SIZE;2];
        let mut document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let first=document.active_target().unwrap();
        let second=crate::test_support::add_paint(&mut document.artwork,"Second",extent).1;
        let color=document.composition().color;
        let mut r=crate::memory::memory_tests::renderer(color,layer_core::DeviceMemoryFacts {budget_bytes:Some(1<<30),..Default::default()}).unwrap();
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        let tile=|x:u32|RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color),&restore_pixel(x).repeat(PAGE_SIZE.pow(2) as usize)).unwrap());
        let data=|x:u32|Arc::new(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},tile(x))].into_iter().collect(),watercolor:None});
        let warm=tile(2).wait_backing().unwrap();
        pollster::block_on(r.compilation.prepare_all(startup::SourceKinds::for_descriptor(warm.descriptor).pipelines(&r.scene_pipelines.source))).unwrap();
        let request=|target,data:Arc<RasterData>|Request {target,extent,before:RasterData::default(),data,required:[[0,0]].into_iter().collect(),base:None,replace:true};
        r.replace_restore(Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(first,vec![[0,0]]),(second,vec![[0,0]])],outputs:Vec::new(),growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0},vec![request(first,data(0)),request(second,data(1))],Vec::new(),None,Vec::new());
        let (send,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
        let restore=r.restore_preflight.as_ref().unwrap();
        let output=restore.targets[0].as_ref().unwrap().projected_bytes(&r).unwrap();
        let input=restore.targets[0].as_ref().unwrap().pending[0].inputs(color.space).unwrap().unwrap().additional_bytes(&r.source_tiles.borrow());
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err(),"the lane borrows every working reservation the display can lend");
        let held=fill_display_reserve(&mut r);
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let filler=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,room-2*output-input*3/2).unwrap();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !r.restore_ready() {
            if r.restore_preparation()==Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)) {
                woken.recv_timeout(std::time::Duration::from_secs(5)).expect("room returning wakes the second target's group");
            }
            let inputs=r.restore_preflight.as_ref().unwrap().targets.iter().flatten().find(|target|!target.complete()).unwrap().inputs.clone();
            inputs.prepare(&mut r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(&r);r.refresh_memory_limits();
            assert!(std::time::Instant::now()<deadline,"the restore must finish by reusing the first target's input room: {:?} targets {:?} raster {} of {} display {} of {}",
                r.restore_preparation(),r.restore_preflight.as_ref().unwrap().targets.iter().flatten().map(|target|(target.next,target.pending.len(),target.pages.storage_bytes())).collect::<Vec<_>>(),
                r.raster_tiers.raster.used(),r.raster_tiers.raster.limit(),r.scene_tiers.display.used(),r.scene_tiers.display.limit());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let restore=r.restore_preflight.as_ref().unwrap();
        assert!(restore.failure.is_none() && restore.targets.iter().flatten().all(|target|target.complete() && target.pages.colors.len()==1),"{:?}",restore.failure);
        drop((filler,held));
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_restore_waiting_for_its_source_recipes_asks_for_no_frame_until_they_compile() {
        let extent=[PAGE_SIZE;2];
        let document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let color=document.composition().color;let target=document.active_target().unwrap();
        let mut r=crate::memory::memory_tests::renderer(color,layer_core::DeviceMemoryFacts {unified:true,..Default::default()}).unwrap();
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        r.set_preparation_wake(Arc::new(||{}));
        let tile=RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color),&restore_pixel(0).repeat(PAGE_SIZE.pow(2) as usize)).unwrap());
        let data=Arc::new(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},tile)].into_iter().collect(),watercolor:None});
        let previous=RasterData::default();
        let held=r.compilation.batch();
        r.replace_restore(Key::Direct {color,target,extent,before:DataKey::new(&previous),after:DataKey::new(&data)},
            vec![Request {target,extent,before:previous,data:data.clone(),required:[[0,0]].into_iter().collect(),base:None,replace:true}],Vec::new(),None,Vec::new());
        assert!(!r.restore_ready());
        assert_eq!(r.restore_preparation(),Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Compile)),"the restore waits on the recipes that read its sources");
        assert!(r.frame_demand()!=layer_render::FrameDemand::Work,"a restore waiting on its recipes asked for frames: {:?}",r.outstanding_terms());
        let blob=data.tiles.values().next().unwrap().wait_backing().unwrap();
        let pixels=object_image_mips::prepare_raster_tile(&blob,color.space,&r.device.source_samples);
        r.source_results.push_back((color.space,object_image_mips::PreparedImageWork::Raster(object_image_mips::PreparedRasterTile {
            class:crate::residency::Class::Authored,blob,space:color.space,destination:color.space,scalar:false,pixels}),r.scene_tiers.ram.charge(0)));
        let progress=r.preparation_progress();
        assert!(!r.restore_ready());
        assert!(r.held_result_ready() && !r.raster_preparation_ready(progress),"a decode held behind a compiling recipe counts as restore progress");
        drop(held);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !r.restore_ready() {
            let inputs=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.clone();
            inputs.prepare(&mut r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(&r);
            assert!(std::time::Instant::now()<deadline,"the restore must finish once its recipes compile: {:?}",r.restore_preparation());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(r.preparation_progress()>progress && r.restore_preflight.as_ref().unwrap().failure.is_none());
        assert_restore_pixels(&r,&data);
    }

    #[test]
    fn a_restore_reserves_only_the_preview_pages_it_lacks() {
        let (mut r,_)=restore_request(2,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,vec![[0,0],[1,0]])],outputs:vec![(target,Output::PreviewColor([0,0]))],growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        let page=Output::PreviewColor([0,0]).bytes(&r,0);
        assert_eq!(r.unreserved_preview_bytes(r.restore_preflight.as_ref().unwrap()),page);
        r.prepare_preview_outputs(r.preview_level).unwrap();
        let restore=r.restore_preflight.as_mut().unwrap();
        let target=restore.targets[0].as_ref().unwrap().target;
        let Key::Frame {outputs,..}=&mut restore.key else {unreachable!()};
        *outputs=vec![(target,Output::PreviewColor([0,0])),(target,Output::PreviewColor([1,0]))];
        assert_eq!(r.unreserved_preview_bytes(r.restore_preflight.as_ref().unwrap()),page,"a stroke's next frame reserves the preview page it adds, not the pages it already holds");
    }

    #[cfg(not(target_arch="wasm32"))]
    fn restore_pressure(r:&WgpuRasterizer,bytes:u64)->(crate::residency::Reservation,Arc<crate::residency::Lease>) {
        let filler=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,bytes).unwrap();
        let victim=r.raster_tiers.raster.heap().lease(&Arc::default());
        victim.offer(filler.bytes(),0);
        (filler,victim)
    }

    #[cfg(not(target_arch="wasm32"))]
    fn retire_restore_pressure(r:&WgpuRasterizer,filler:crate::residency::Reservation,victim:Arc<crate::residency::Lease>) {
        let hold=victim.take_batch().expect("the offered reservation belongs to this restore's reclaim");
        let edge=r.device.retirement_handle();
        edge.run(move||drop((filler,victim,hold)));
        edge.flush().unwrap();
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_refused_restore_group_holds_none_of_its_outputs_and_finishes_once_room_returns() {
        let (mut r,data)=restore_request(2,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,vec![[0,0],[1,0]])],outputs:vec![(target,Output::PreviewColor([0,0]))],growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        let (send,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
        let preview=r.unreserved_preview_bytes(r.restore_preflight.as_ref().unwrap());
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err(),"the lane borrows every working reservation the display can lend");
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let (filler,victim)=restore_pressure(&r,room-preview-preview/2);
        assert!(!r.restore_ready(),"the preview fits beside the held room but the whole group does not");
        assert!(victim.evicted(),"the restore marks the reservation that holds its room");
        assert_eq!(r.restore_preparation(),Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)));
        assert!(r.restore_preflight.as_ref().unwrap().preview.is_none(),"a refused group holds none of its preview outputs");
        assert_eq!(r.raster_tiers.admitted.used(),filler.bytes(),"a refused group holds no raster working memory");
        assert!(r.admit_display(None,crate::residency::Class::Authored,1,crate::frame_demand::Allowance::Fresh).is_err(),"display work waits behind the refused lane");
        r.device.retirement_handle().flush().unwrap();
        while woken.try_recv().is_ok() {}
        retire_restore_pressure(&r,filler,victim);
        assert!(woken.try_recv().is_ok(),"the released room wakes the refused group");
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !r.restore_ready() {
            let inputs=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.clone();
            inputs.prepare(&mut r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(&r);
            assert!(std::time::Instant::now()<deadline,"the admitted group must finish the restore");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let restore=r.restore_preflight.as_ref().unwrap();
        assert!(restore.failure.is_none() && restore.preview.is_some(),"the group keeps its preview outputs: {:?}",restore.failure);
        assert_restore_pixels(&r,&data);
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_restore_stages_the_pages_of_the_sources_it_admitted_while_the_rest_wait_for_room() {
        let (mut r,data)=restore_request(4,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,(0..4).map(|x|[x,0]).collect())],outputs:Vec::new(),growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        let page=r.projected_restore_bytes()/4;
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err(),"the lane borrows every working reservation the display can lend");
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let (filler,victim)=restore_pressure(&r,room-2*page-page/2);
        assert!(!r.restore_ready(),"four pages do not fit beside the held room");
        assert!(victim.evicted(),"the restore marks the reservation that holds its room");
        assert!(matches!(r.restore_preparation(),Some(crate::frame_demand::Outstanding::Runnable|crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Decode))),"the admitted sources go on without waiting for room");
        let staged=r.staged_restore_bytes();
        assert!(staged!=0 && staged<4*page && staged%page==0,"the restore stages the pages of the sources it admitted, not all four or none: {staged}");
        assert_eq!(r.projected_restore_bytes(),4*page-staged,"the restore still asks for the pages of the sources that wait");
        prepare_restore_prefix(&mut r,(staged/page) as usize);
        assert!(!r.restore_ready(),"the admitted prefix commits while the remaining pages still need room");
        assert!(!r.restore_ready(),"the next required page blocks on residency");
        assert_eq!(r.restore_preparation(),Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)));
        retire_restore_pressure(&r,filler,victim);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !r.restore_ready() {
            let inputs=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.clone();
            inputs.prepare(&mut r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(&r);
            assert!(std::time::Instant::now()<deadline,"the restore must finish once the room returns: {:?}",r.restore_preparation());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(r.restore_preflight.as_ref().unwrap().failure.is_none());
        assert_restore_pixels(&r,&data);
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_restore_refused_room_that_never_returns_ends_once_with_a_memory_refusal() {
        let (mut r,_)=restore_request(2,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,vec![[0,0],[1,0]])],outputs:Vec::new(),growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        r.set_preparation_wake(Arc::new(||{}));
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err(),"the lane borrows every working reservation the display can lend");
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let filler=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,room).unwrap();
        let before=crate::test_support::PassCounts::snapshot();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
        let mut failure=None;
        while failure.is_none() && std::time::Instant::now()<deadline {
            r.restore_ready();
            failure=r.take_restore_failure();
            crate::test_support::complete(&r);r.device.retirement_handle().flush().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let admissions=crate::test_support::PassCounts::snapshot().delta(before).raster_admissions;
        assert_eq!(failure,Some(GpuRasterError::StrokeMemory),"a restore refused room that never returns ends with one memory refusal, after {admissions} raster admissions");
        assert!(admissions<=6,"a refused restore searched for room {admissions} times before it ended");
        assert!(r.restore_preparation()!=Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)),"an ended restore no longer waits for room");
        drop(filler);
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn a_refused_restore_retires_its_display_victims_and_wakes_when_they_settle() {
        use crate::frame_demand::{Input,Outstanding};
        let (mut r,_)=restore_request(2,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,vec![[0,0],[1,0]])],outputs:Vec::new(),growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        let (send,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err(),"the lane borrows every working reservation the display can lend");
        let held=fill_display_reserve(&mut r);
        r.scene_tiers.display.heap().begin_frame();
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let filler=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,room).unwrap();
        while woken.try_recv().is_ok() {}
        let evictions=r.source_tiles.borrow().evictions;
        assert!(!r.restore_ready());
        assert!(r.source_tiles.borrow().evictions>evictions && !r.victims_marked(),"the refused restore retires the decode nothing shows without waiting for a frame");
        crate::test_support::complete(&r);r.device.retirement_handle().flush().unwrap();
        woken.recv_timeout(std::time::Duration::from_secs(5)).expect("the retired victims settle the restore's reclaim and wake it");
        assert!(r.restore_preparation()!=Some(Outstanding::Blocked(Input::Residency)),"a settled reclaim leaves the restore its recheck");
        drop((filler,held));
    }

    #[test]
    fn a_refused_restore_may_evict_the_decodes_its_earlier_steps_consumed() {
        let (mut r,_)=restore_window(2);
        let color=r.document_color();
        let consumed=RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color),&restore_pixel(5).repeat(PAGE_SIZE.pow(2) as usize)).unwrap()).wait_backing().unwrap();
        let pixels=crate::object_image_mips::prepare_raster_tile(&consumed,color.space,&r.device.source_samples).unwrap();
        let mut requested=scene::sources::Inputs::default();requested.raster(consumed.clone(),color.space,color.space);
        let ((),accepted)=requested.accept(&mut r,&mut (),|_,r,inputs| {
            let bytes=inputs.additional_bytes(&r.source_tiles.borrow());
            r.admit_display(None,crate::residency::Class::Authored,bytes,crate::frame_demand::Allowance::Fresh).ok()
        },|_,_|Ok(()),|_,_,_|Ok(())).unwrap().unwrap();
        let read=scene::sources::accepted_raster(&accepted,&consumed,color.space,color.space).unwrap();
        for pending in &read.pending {pending.set_prepared(Some(pixels.clone()));}
        let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
        assert!(read.encode(&mut r,&mut encoder,crate::residency::Class::Authored).unwrap());
        accepted.track(&mut encoder);r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
        let heap=r.scene_tiers.display.heap().clone();
        heap.evict(u64::MAX,crate::residency::Class::Authored);
        let refused=r.scene_tiers.display.blocked(crate::residency::Class::Authored,u64::MAX).unwrap();
        r.note_restore_admission::<()>(&Err(refused));
        assert!(heap.evict(u64::MAX,crate::residency::Class::Authored)>0,"the refused restore cannot take the decode an earlier step consumed");
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn consumed_restore_inputs_survive_until_their_reading_encoder_completes() {
        let (mut r,data)=restore_window(3);
        assert!(r.accept_restore_inputs().unwrap());
        assert_eq!(r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.len(),3);
        prepare_restore_prefix(&mut r,3);
        let validation=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let before=crate::test_support::PassCounts::snapshot();
        let mut consumer=submission::CommandEncoder::new(&r.device,&Default::default());
        let mut restore=r.restore_preflight.take().unwrap();
        let result=restore.targets[0].as_mut().unwrap().advance(&mut r,&mut consumer,&mut restore.originals);
        r.restore_preflight=Some(restore);result.unwrap();
        let target=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap();
        assert_eq!(target.next,3);
        assert!(target.inputs.is_empty(),"the window no longer owns the consumed prefix");
        r.uploads.finish(&consumer);
        crate::test_support::evict_sources(&mut r);
        consumer.submit(&r.queue);crate::test_support::complete(&r);
        let error=pollster::block_on(validation.pop());
        assert!(error.is_none(),"a consumed restore input was destroyed before its reading encoder submitted: {error:?}");
        assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).source_input_misses,0);
        assert_restore_pixels(&r,&data);
    }

    #[test]
    fn a_resident_destination_outside_the_accepted_unit_never_encodes() {
        let extent=[2*PAGE_SIZE,PAGE_SIZE];
        let document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let target=document.active_target().unwrap();
        let mut r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut seed=crate::tests::test_dab([PAGE_SIZE as f32,128.],[0.25,0.5,0.75,1.],1.);seed.radii=[300.;2];
        let style=crate::tests::test_style(BrushExecution::Dry);
        let seed_batch=crate::test_support::dab_batch(target,style.clone(),seed.bounds());
        let frame=crate::test_support::packet(document.scene(),extent);
        crate::test_support::submit_settled(&mut r,FramePacket {dabs:&[seed],dab_batches:&[seed_batch],..frame});
        assert!(r.paint_layers.iter().find(|layer|layer.id==target).unwrap().pages.iter().any(|page|page.coordinate==[1,0]));
        let dab=crate::tests::test_dab([64.,64.],[1.,0.,0.,1.],1.);
        let batch=crate::test_support::dab_batch(target,style,dab.bounds());
        let packet=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),reset_layers:false,composite_all:false,..frame};
        crate::test_support::prepare_raster(&mut r,|r|if r.raster_dependencies_ready(packet,None) {Ok(())}else {Err(GpuRasterError::NotReady)}).unwrap();
        let tile=BrushTile {coordinate:[1,0],local:PixelRect::full([PAGE_SIZE;2]),dabs:0..1,indices:Vec::new()};
        let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
        let before=crate::test_support::PassCounts::snapshot();
        let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||r.encode_material_batch(&mut encoder,0,&batch,
            BrushEncodingContext {source:packet.scene,batches:std::slice::from_ref(&batch),dabs:std::slice::from_ref(&dab),tiles:std::slice::from_ref(&tile),target_extent:extent,target:BrushEncodingTarget::Persistent})));
        if cfg!(debug_assertions) {assert!(result.is_err());}
        else {assert!(matches!(result,Ok(Err(GpuRasterError::Invariant(_)))));}
        assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).raster_output_misses,1);
        assert!(!encoder.has_work(),"unaccepted output must wait before any unit commands encode");
    }

    #[test]
    fn cold_authored_wetness_is_restored_instead_of_cleared() {
        let extent=[PAGE_SIZE;2];
        let doc=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut r=crate::memory::memory_tests::renderer(doc.composition().color,Default::default()).unwrap();
        r.ensure_document_metadata(extent,doc.scene()).unwrap();
        let target=doc.active_target().unwrap();let coordinate=[0;2];
        let key=TileKey {plane:RasterPlane::WatercolorWetness,coordinate};
        let blob=TileBlob::encode(key.plane.descriptor(doc.composition().color),&vec![93;PAGE_SIZE.pow(2) as usize]).unwrap();
        let data=Arc::new(RasterData {tiles:[(key,RasterTile::backed(blob))].into(),
            watercolor:Some(RasterWatercolor {wet_edge:0.5,burnt_edge:0.5,edge_width:2.})});
        let mut restore=TargetRestore::new(&mut r,Request {target,extent,before:(*data).clone(),data,
            required:[coordinate].into(),base:None,replace:false},None,&[]).unwrap();
        restore.add_outputs(&r,&[(target,Output::Wetness(coordinate))],&[],false,false,None,&[]);
        assert_eq!(restore.pending.len(),1);
        assert!(matches!(&restore.pending[0],SourcePage::Raster(key,_) if key.plane==RasterPlane::WatercolorWetness));
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn restore_lookahead_miss_stops_without_refusal_or_reclaim_on_claimed_lane() {
        let (mut r,data)=restore_request(4,|color,target,extent,_,_|Key::Frame {color,extent,reset:false,clear_starts:false,roots:Vec::new(),bases:Vec::new(),
            required:vec![(target,(0..4).map(|x|[x,0]).collect())],outputs:Vec::new(),growth:Vec::new(),fresh_starts:Vec::new(),restored:Vec::new(),atlases:0});
        let page=r.projected_restore_bytes()/4;
        assert!(r.admit_raster_working(u64::MAX/2,crate::frame_demand::Allowance::Fresh).is_err());
        let room=r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let filler=r.raster_tiers.admitted.admit(crate::residency::Class::Authored,room-2*page-page/2).unwrap();
        let stroke=layer_core::StrokeId(77);
        r.memory.claim(Some(stroke));
        assert!(r.accept_restore_inputs().unwrap());
        assert_eq!(r.staged_restore_bytes(),2*page);
        assert!(!r.lane_waits() && !r.lane_exhausted(),"lookahead miss must not hold or end the lane");
        assert!(r.restore_preflight.as_ref().unwrap().refused.is_none(),"lookahead miss must not record a restore refusal");
        prepare_restore_prefix(&mut r,2);
        assert!(!r.restore_ready());
        assert_eq!(r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().next,2);
        assert!(r.take_lane_failure(stroke).is_none());
        drop(filler);
        r.publish_memory();r.factory.memory_budget().flush_reports();r.refresh_memory_limits();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !r.restore_ready() {
            let inputs=r.restore_preflight.as_ref().unwrap().targets[0].as_ref().unwrap().inputs.clone();
            inputs.prepare(&mut r).unwrap();
            r.record_restore_uploads(|r,encoder|r.drain_image_decodes(encoder)).unwrap();
            crate::test_support::complete(&r);
            assert!(std::time::Instant::now()<deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        r.memory.claim(None);
        assert!(r.restore_preflight.as_ref().unwrap().failure.is_none());
        assert_restore_pixels(&r,&data);
    }
}
