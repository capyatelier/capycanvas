use super::*;
use crate::{EffectView, LayerKind, Point, raster::RasterRevision};
use std::{collections::BTreeSet,sync::Arc};

#[derive(Clone,Debug,Default,PartialEq)]
pub struct SceneIndex {
    order:Vec<OccurrenceHandle>,
    positions:Vec<Option<usize>>,
    parents:Vec<Option<OccurrenceHandle>>,
    containing:Vec<Option<StackHandle>>,
    paint_uses:Vec<Option<OccurrenceHandle>>,
    object_uses:Vec<Option<OccurrenceHandle>>,
    vector_uses:Vec<Option<OccurrenceHandle>>,
    coverage_uses:Vec<Option<OccurrenceHandle>>,
    selection_uses:Vec<Option<OccurrenceHandle>>,
    effect_owners:Vec<Option<OccurrenceHandle>>,
    attached_effects:Vec<Vec<OccurrenceHandle>>,
    clipping_bases:Vec<Option<OccurrenceHandle>>,
    clipped:Vec<Vec<OccurrenceHandle>>,
    authored_ids:BTreeSet<PortableId>,
}
impl SceneIndex {
    pub fn build(artwork:&Artwork)->Result<Self,String> {
        let shape=artwork.topology()?;
        let root=artwork.compositions.id(artwork.root).ok_or("Missing composition")?;
        if !matches!(shape.validate(root,Default::default())?,Support::Editable){return Err("Artwork is outside the editable subset".into());}
        let n=artwork.occurrences.capacity();
        let mut index=Self {order:Vec::with_capacity(artwork.occurrences.len()),positions:vec![None;n],parents:vec![None;n],containing:vec![None;n],
            paint_uses:vec![None;artwork.paint.capacity()],object_uses:vec![None;artwork.objects.capacity()],vector_uses:vec![None;artwork.vectors.capacity()],coverage_uses:vec![None;artwork.coverage.capacity()],selection_uses:vec![None;artwork.selections.capacity()],effect_owners:vec![None;n],attached_effects:vec![Vec::new();n],clipping_bases:vec![None;n],clipped:vec![Vec::new();n],
            authored_ids:shape.objects.keys().chain(artwork.extensions.records.keys()).copied().chain(std::iter::once(artwork.id)).collect()};
        fn visit(a:&Artwork,index:&mut SceneIndex,stack:StackHandle,parent:Option<OccurrenceHandle>)->Result<(),String>{
            for &h in &a.stacks.get(stack).ok_or("Missing stack")?.entries {
                let at=h.index() as usize;
                index.containing[at]=Some(stack);index.parents[at]=parent;
                index.positions[at]=Some(index.order.len());index.order.push(h);
                if let OccurrenceContent::Stack(child)=a.occurrences.get(h).ok_or("Missing occurrence")?.content {visit(a,index,child,Some(h))?;}
            }
            Ok(())
        }
        visit(artwork,&mut index,artwork.compositions.get(artwork.root).ok_or("Missing composition")?.result,None)?;
        for (_,_,stack) in artwork.stacks.iter() {
            let mut owner=None;let mut base=None;let mut barrier=false;
            for &h in stack.entries.iter().rev() {
                let o=artwork.occurrences.get(h).ok_or("Missing occurrence")?;
                if !o.is_artwork(){if o.attachment!=Attachment::None{return Err("Selection Layers cannot attach".into());}owner=None;continue;}
                let adjustment=match o.content {OccurrenceContent::Effect(e)=>artwork.effects.get(e).is_some_and(|d|d.program.kind==crate::EffectKind::Adjustment),_=>false};
                let eligible=matches!(o.content,OccurrenceContent::Paint(_)|OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)|OccurrenceContent::Stack(_))&&!o.passes_through();
                match o.attachment {
                    Attachment::Effect=>{
                        if !adjustment{return Err("Only adjustments can attach effects".into());}
                        let target=owner.ok_or("An attached effect needs paint or an isolated group below")?;
                        index.effect_owners[h.index() as usize]=Some(target);
                        index.attached_effects[target.index() as usize].push(h);
                    }
                    Attachment::Clip=>{
                        if adjustment||o.passes_through(){return Err("Only isolated content can clip".into());}
                        if barrier{return Err("A stack adjustment cannot split a clipping run".into());}
                        let target=base.ok_or("Clipped content needs paint or an isolated group below")?;
                        index.clipping_bases[h.index() as usize]=Some(target);
                        index.clipped[target.index() as usize].push(h);
                        owner=eligible.then_some(h);
                    }
                    Attachment::None=>{
                        if adjustment {owner=None;barrier=true;} else {owner=eligible.then_some(h);base=owner;barrier=false;}
                    }
                }
            }
        }
        for (h,_,o) in artwork.occurrences.iter() {
            if o.attachment!=Attachment::None && index.effect_owners[h.index() as usize].or(index.clipping_bases[h.index() as usize]).is_none(){return Err("An attachment needs a target in its stack".into());}
        }
        for &h in &index.order {
            let o=artwork.occurrences.get(h).ok_or("Missing placed occurrence")?;
            match o.content {
                OccurrenceContent::Paint(p)=>index.paint_uses[p.index() as usize]=Some(h),
                OccurrenceContent::Objects(p)=>index.object_uses[p.index() as usize]=Some(h),
                OccurrenceContent::Vector(p)=>index.vector_uses[p.index() as usize]=Some(h),
                OccurrenceContent::Selection(p)=>index.selection_uses[p.index() as usize]=Some(h),_=>(),
            }
            if let Some(mask)=&o.mask {index.coverage_uses[mask.source.index() as usize]=Some(h);}
        }
        Ok(index)
    }
    pub(crate) fn has_authored_id(&self,id:PortableId)->bool {self.authored_ids.contains(&id)}
}

#[derive(Clone,Debug,Default,PartialEq)]
pub enum SceneScope {
    #[default] All,
    Members(Arc<[OccurrenceHandle]>),
    Reference(OccurrenceHandle),
    Raw(SourceTarget),
    RawObjects(OccurrenceHandle),
    EffectInput(OccurrenceHandle),
}
#[derive(Clone,Debug)]
pub struct SceneSnapshot {
    pub artwork:Artwork,
    pub index:Arc<SceneIndex>,
    pub owner:u64,
    pub revision:u64,
    pub context:EvaluationContext,
    pub scope:SceneScope,
    pub offset:[f64;2],
    pub memory:Option<crate::DocumentMemory>,
}
impl SceneSnapshot {
    pub fn shown_pixels(self: &Arc<Self>, h: OccurrenceHandle, target: SourceTarget) -> (Arc<Self>, SceneScope) {
        if self.view().color_reduction(target).is_none() { return (self.clone(), SceneScope::Raw(target)); }
        let mut shown = self.clone();
        if let Some(o) = Arc::make_mut(&mut shown).artwork.occurrences.get_mut(h) {
            *o = Occurrence { color_reduction: o.color_reduction, offset: o.offset, ..Occurrence::new(o.content.clone(), o.name.clone()) };
        }
        (shown, SceneScope::Members(vec![h].into()))
    }
}
impl PartialEq for SceneSnapshot {
    fn eq(&self, other:&Self)->bool { self.artwork==other.artwork && self.index==other.index && self.owner==other.owner && self.revision==other.revision && self.context==other.context && self.scope==other.scope && self.offset==other.offset }
}
impl SceneSnapshot {
    pub fn new(artwork:Artwork,index:Arc<SceneIndex>,owner:u64,revision:u64,context:EvaluationContext)->Self {
        Self {artwork,index,owner,revision,context,scope:SceneScope::All,offset:[0.;2],memory:None}
    }
    pub fn view(&self)->SceneView<'_>{SceneView::new(&self.artwork,&self.index).with_memory(self.memory.as_ref()).with_owner(self.owner,self.revision).with_scope(&self.scope).with_offset64(self.offset).with_context(&self.context)}
    pub fn with_scope(mut self,scope:SceneScope)->Self{self.scope=scope;self}
    pub fn scoped_transfer_artwork(&self,required:&[SourceTarget])->Artwork {
        let mut artwork=self.artwork.clone();
        let paint:Vec<_>=artwork.paint.iter().map(|(h,_,_)|h).filter(|h|!required.contains(&SourceTarget::Paint(*h))).collect();
        for handle in paint {
            let source=artwork.paint.get_mut(handle).unwrap();
            source.raster=Default::default();source.base=None;source.operations=Arc::default();
        }
        let coverage:Vec<_>=artwork.coverage.iter().map(|(h,_,_)|h).filter(|h|!required.contains(&SourceTarget::Coverage(*h))).collect();
        for handle in coverage {
            let source=artwork.coverage.get_mut(handle).unwrap();
            source.raster=Default::default();source.operations=Arc::default();
        }
        artwork
    }
}
#[derive(Clone,Copy,Debug)]
pub struct SceneView<'a> {
    artwork:&'a Artwork,
    index:&'a Arc<SceneIndex>,
    scope:Option<&'a SceneScope>,
    owner:u64,
    revision:u64,
    offset:[f64;2],
    context:Option<&'a EvaluationContext>,
    memory:Option<&'a crate::DocumentMemory>,
}
impl<'a> SceneView<'a> {
    #[inline]
    pub fn new(artwork:&'a Artwork,index:&'a Arc<SceneIndex>)->Self{Self {artwork,index,scope:None,owner:0,revision:0,offset:[0.;2],context:None,memory:None}}
    #[inline]
    pub(crate) fn with_memory(mut self,memory:Option<&'a crate::DocumentMemory>)->Self{self.memory=memory;self}
    #[inline]
    pub fn with_context(mut self,context:&'a EvaluationContext)->Self{self.context=Some(context);self}
    #[inline]
    pub fn evaluation_context(self)->Option<&'a EvaluationContext>{self.context}
    #[inline]
    pub fn with_offset(self,offset:Point)->Self{self.with_offset64([f64::from(offset.x),f64::from(offset.y)])}
    pub fn with_offset64(mut self,offset:[f64;2])->Self{self.offset[0]+=offset[0];self.offset[1]+=offset[1];self}
    #[inline]
    pub fn with_owner(mut self,owner:u64,revision:u64)->Self{self.owner=owner;self.revision=revision;self}
    #[inline]
    pub fn with_scope(mut self,scope:&'a SceneScope)->Self{self.scope=Some(scope);self}
    pub fn snapshot(self)->SceneSnapshot{SceneSnapshot {artwork:self.artwork.clone(),index:self.index.clone(),owner:self.owner,revision:self.revision,context:self.context.cloned().unwrap_or_default(),scope:self.scope.cloned().unwrap_or_default(),offset:self.offset,memory:self.memory.map(crate::DocumentMemory::capture_current)}}
    #[inline]
    pub fn owner(self)->u64{self.owner}
    #[inline]
    pub fn revision(self)->u64{self.revision}
    #[inline]
    pub fn scope(self)->Option<&'a SceneScope>{self.scope}
    #[inline]
    pub fn offset(self)->[f64;2]{self.offset}
    #[inline]
    pub fn original(self,t:SourceTarget)->Option<&'a Arc<crate::color::source::SourceImage>>{match t{SourceTarget::Paint(h)=>Some(self.paint(h)?.base.as_ref()?.image.storage()),_=>None}}
    #[inline]
    pub fn paint_base(self,t:SourceTarget)->Option<&'a PaintBase>{match t{SourceTarget::Paint(h)=>self.paint(h)?.base.as_ref(),_=>None}}
    pub fn object_handle(self,h:OccurrenceHandle)->Option<ImageObjectHandle>{match self.occurrence(h)?.content{OccurrenceContent::Objects(h)=>Some(h),_=>None}}
    pub fn object_layer(self,h:OccurrenceHandle)->Option<&'a ImageObject>{self.object(self.object_handle(h)?)}
    pub fn object_owner(self,h:ImageObjectHandle)->Option<OccurrenceHandle>{self.index.object_uses.get(h.index() as usize).copied().flatten()}
    pub fn object(self,h:ImageObjectHandle)->Option<&'a ImageObject>{self.artwork.objects.get(h)}
    pub fn vector_handle(self,h:OccurrenceHandle)->Option<VectorHandle>{match self.occurrence(h)?.content{OccurrenceContent::Vector(h)=>Some(h),_=>None}}
    pub fn vector_layer(self,h:OccurrenceHandle)->Option<&'a vector::VectorObject>{self.vector(self.vector_handle(h)?)}
    pub fn vector_owner(self,h:VectorHandle)->Option<OccurrenceHandle>{self.index.vector_uses.get(h.index() as usize).copied().flatten()}
    pub fn vector(self,h:VectorHandle)->Option<&'a vector::VectorObject>{self.artwork.vectors.get(h)}
    pub fn holds_objects(self,h:OccurrenceHandle)->bool{matches!(self.occurrence(h).map(|o|&o.content),Some(OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)))}
    pub fn artwork(self)->&'a Artwork{self.artwork}
    #[inline]
    pub fn composition(self)->&'a Composition{self.artwork.compositions.get(self.artwork.root).expect("Admitted composition")}
    #[inline]
    pub fn output(self)->&'a Output{self.artwork.outputs.get(self.artwork.default_output).expect("Admitted output")}
    #[inline]
    pub fn order(self)->&'a [OccurrenceHandle]{&self.index.order}
    pub fn constant_backdrop(self)->&'a [OccurrenceHandle]{
        let roots=self.children(None);
        let count=roots.iter().rev().take_while(|&&h|self.includes(h)&&self.occurrence(h).is_some_and(|o|
            !o.attachment.is_clip()&&o.blend==crate::LayerBlend::Normal&&!o.mask.as_ref().is_some_and(|m|m.enabled)
                &&self.effect(h).is_some_and(|e|e.constant_color().is_some()))).count();
        &roots[roots.len()-count..]
    }
    #[inline]
    pub fn occurrence(self,h:OccurrenceHandle)->Option<&'a Occurrence>{self.artwork.occurrences.get(h)}
    #[inline]
    pub fn position(self,h:OccurrenceHandle)->Option<usize>{self.index.positions.get(h.index() as usize).copied().flatten()}
    #[inline]
    pub fn parent(self,h:OccurrenceHandle)->Option<OccurrenceHandle>{self.index.parents.get(h.index() as usize).copied().flatten()}
    #[inline]
    pub fn stack(self,h:OccurrenceHandle)->Option<StackHandle>{self.index.containing.get(h.index() as usize).copied().flatten()}
    #[inline]
    pub fn children(self,parent:Option<OccurrenceHandle>)->&'a [OccurrenceHandle]{
        let h=match parent {Some(h)=>match self.occurrence(h).map(|o|&o.content){Some(OccurrenceContent::Stack(s))=>*s,_=>return &[]},None=>self.composition().result};
        self.artwork.stacks.get(h).map_or(&[],|s|s.entries.as_slice())
    }
    #[inline]
    pub fn evaluation_parent(self,h:OccurrenceHandle)->Option<OccurrenceHandle>{
        let mut parent=self.parent(h);while let Some(h)=parent{if self.includes(h){return Some(h);}parent=self.parent(h);}None
    }
    #[inline]
    pub fn members(self,parent:Option<OccurrenceHandle>)->SceneChildren<'a>{
        if matches!(self.scope,Some(SceneScope::Members(_))|Some(SceneScope::Reference(_))|Some(SceneScope::Raw(_))|Some(SceneScope::RawObjects(_))){SceneChildren::Scoped{order:self.order().iter(),scene:self,parent}}
        else{SceneChildren::Stack(self.children(parent).iter())}
    }
    #[inline]
    pub fn effect_owner(self,h:OccurrenceHandle)->Option<OccurrenceHandle>{self.index.effect_owners.get(h.index() as usize).copied().flatten()}
    #[inline]
    pub fn attached_effects(self,h:OccurrenceHandle)->&'a [OccurrenceHandle]{self.index.attached_effects.get(h.index() as usize).map_or(&[],Vec::as_slice)}
    #[inline]
    pub fn clipping_base(self,h:OccurrenceHandle)->Option<OccurrenceHandle>{self.index.clipping_bases.get(h.index() as usize).copied().flatten()}
    #[inline]
    pub fn clipped(self,base:OccurrenceHandle)->&'a [OccurrenceHandle]{self.index.clipped.get(base.index() as usize).map_or(&[],Vec::as_slice)}
    #[inline]
    pub fn attachment_target(self,h:OccurrenceHandle)->Option<OccurrenceHandle>{self.effect_owner(h).or_else(||self.clipping_base(h))}
    pub fn attached(self,target:OccurrenceHandle)->impl Iterator<Item=OccurrenceHandle>+'a{self.attached_effects(target).iter().chain(self.clipped(target)).copied()}
    pub fn descendants(self,h:OccurrenceHandle)->Vec<OccurrenceHandle>{
        let mut found=Vec::new();let mut pending=self.children(Some(h)).to_vec();
        while let Some(child)=pending.pop(){found.push(child);pending.extend_from_slice(self.children(Some(child)));}
        found
    }
    #[inline]
    pub fn eligible_target(self,h:OccurrenceHandle)->bool{self.occurrence(h).is_some_and(|o|matches!(o.content,OccurrenceContent::Paint(_)|OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)|OccurrenceContent::Stack(_))&&!o.passes_through())}
    #[inline]
    pub fn effective_clipped(self,h:OccurrenceHandle)->bool{self.occurrence(h).is_some_and(|o|o.attachment.is_clip())&&self.clipping_base(h).is_some_and(|base|self.includes(base))}
    #[inline]
    pub fn paint(self,h:PaintHandle)->Option<&'a PaintSource>{self.artwork.paint.get(h)}
    #[inline]
    pub fn coverage(self,h:CoverageHandle)->Option<&'a CoverageSource>{self.artwork.coverage.get(h)}
    #[inline]
    pub fn paint_source(self,h:OccurrenceHandle)->Option<&'a PaintSource>{match self.occurrence(h)?.content{OccurrenceContent::Paint(p)=>self.paint(p),_=>None}}
    #[inline]
    pub fn evaluation_offset(self)->Point {Point {x:self.offset[0] as f32,y:self.offset[1] as f32}}
    pub fn evaluation_offset64(self)->[f64;2] {self.offset}
    #[inline]
    pub fn effect_handle(self,h:OccurrenceHandle)->Option<EffectHandle>{match self.occurrence(h)?.content{OccurrenceContent::Effect(e)=>Some(e),_=>None}}
    #[inline]
    pub fn effect_application(self,h:OccurrenceHandle)->Option<&'a EffectApplication>{self.artwork.effects.get(self.effect_handle(h)?)}
    #[inline]
    pub fn effect_by_handle(self,h:EffectHandle)->Option<EffectView<'a>>{
        let application=self.artwork.effects.get(h)?;
        Some(EffectView::new(&application.program,&application.values).with_spatial(application.spatial.as_ref()))
    }
    #[inline]
    pub fn effect(self,h:OccurrenceHandle)->Option<EffectView<'a>>{self.effect_by_handle(self.effect_handle(h)?)}
    pub fn has_animated_effects(self) -> bool {
        self.order().iter().copied().any(|h| self.visible(h) && self.effect(h).is_some_and(|e| e.animated()))
    }
    #[inline]
    pub fn mask(self,h:OccurrenceHandle)->Option<(&'a MaskUse,&'a CoverageSource)>{let mask=self.occurrence(h)?.mask.as_ref()?;Some((mask,self.coverage(mask.source)?))}
    #[inline]
    pub fn source_target(self,h:OccurrenceHandle)->Option<SourceTarget>{match self.occurrence(h)?.content{OccurrenceContent::Paint(p)=>Some(SourceTarget::Paint(p)),OccurrenceContent::Selection(s)=>Some(SourceTarget::Selection(s)),_=>None}}
    #[inline]
    pub fn source_owner(self,t:SourceTarget)->Option<OccurrenceHandle>{match t {
        SourceTarget::Paint(h)=>self.index.paint_uses.get(h.index() as usize),SourceTarget::Coverage(h)=>self.index.coverage_uses.get(h.index() as usize),SourceTarget::Selection(h)=>self.index.selection_uses.get(h.index() as usize),
    }.copied().flatten()}
    #[inline]
    pub fn targets(self)->impl Iterator<Item=SourceTarget>+'a{
        self.artwork.paint.iter().map(|(h,_,_)|SourceTarget::Paint(h)).chain(self.artwork.coverage.iter().map(|(h,_,_)|SourceTarget::Coverage(h))).chain(self.artwork.selections.iter().map(|(h,_,_)|SourceTarget::Selection(h)))
    }
    #[inline]
    pub fn raster(self,t:SourceTarget)->Option<&'a RasterRevision>{match t{SourceTarget::Paint(h)=>Some(&self.paint(h)?.raster),SourceTarget::Coverage(h)=>Some(&self.coverage(h)?.raster),SourceTarget::Selection(_)=>None}}
    #[inline]
    pub fn operations(self,t:SourceTarget)->Option<&'a [crate::RasterOperation]>{match t{SourceTarget::Paint(h)=>Some(&self.paint(h)?.operations),SourceTarget::Coverage(h)=>Some(&self.coverage(h)?.operations),SourceTarget::Selection(_)=>None}}
    #[inline]
    pub fn color_reduction(self, target: SourceTarget) -> Option<crate::color::ColorReduction> {
        if !matches!(target, SourceTarget::Paint(_)) || matches!(self.scope, Some(SceneScope::Raw(_))) { return None; }
        self.source_owner(target).and_then(|h| self.occurrence(h)).and_then(|o| o.color_reduction)
    }
    pub fn target_extent(self,t:SourceTarget)->[u32;2]{match t{SourceTarget::Paint(h)=>self.paint(h).map(|p|p.domain),SourceTarget::Coverage(h)=>self.coverage(h).map(|p|p.domain),SourceTarget::Selection(_)=>None}.unwrap_or(self.composition().size)}
    #[inline]
    pub fn local_extent(self,h:OccurrenceHandle)->[u32;2]{self.source_target(h).map(|t|self.target_extent(t)).unwrap_or(self.composition().size)}
    #[inline]
    pub fn includes(self,h:OccurrenceHandle)->bool{match self.scope{None|Some(SceneScope::All)|Some(SceneScope::EffectInput(_))=>true,Some(SceneScope::Members(m))=>m.contains(&h),Some(SceneScope::Reference(leaf))=>*leaf==h,Some(SceneScope::Raw(t))=>self.source_owner(*t)==Some(h),Some(SceneScope::RawObjects(owner))=>*owner==h}}
    #[inline]
    pub fn visible(self,h:OccurrenceHandle)->bool{
        if !self.includes(h){return false;}
        if let Some(SceneScope::EffectInput(target))=self.scope {
            let scene=Self{scope:None,..self};
            let required=if let Some(owner)=self.effect_owner(*target){crate::layers::local_input_contains(scene,*target,owner,h)||crate::descends_from(scene,owner,Some(h))}else{scene.effect(*target).is_some_and(|e|e.program.kind==crate::EffectKind::Adjustment)&&(crate::layers::backdrop_contains(scene,*target,h)||crate::descends_from(scene,*target,Some(h)))};
            if !required{return false;}
        }
        if let Some(owner)=self.effect_owner(h) && !self.visible(owner){return false;}
        if matches!(self.scope,Some(SceneScope::Raw(_))|Some(SceneScope::RawObjects(_))){return true;}let mut current=Some(h);
        while let Some(h)=current {if self.occurrence(h).is_none_or(|o|!o.visible){return false;}current=self.evaluation_parent(h);}true
    }
    #[inline]
    pub fn effect_input(self)->Option<OccurrenceHandle>{match self.scope{Some(SceneScope::EffectInput(h))=>Some(*h),_=>None}}
    #[inline]
    pub fn occurrence_offset(self,h:OccurrenceHandle)->[i64;2] {
        self.framed(self.layer_origin(Some(h)))
    }
    pub fn occurrence_offset64(self,h:OccurrenceHandle)->[f64;2] {
        let offset=self.layer_origin(Some(h));[self.offset[0]+offset[0] as f64,self.offset[1]+offset[1] as f64]
    }
    pub fn layer_origin(self,h:Option<OccurrenceHandle>)->[i64;2] {
        let mut origin=[0i64;2];let mut current=h;
        while let Some(h)=current {let Some(o)=self.occurrence(h) else{break;};origin=[origin[0]+o.offset[0],origin[1]+o.offset[1]];current=self.parent(h);}origin
    }
    pub fn mask_origin(self,h:OccurrenceHandle)->Option<[i64;2]> {
        let owner=self.occurrence(h)?;let mask=owner.mask.as_ref()?;
        let frame=if mask.linked {self.layer_origin(Some(h))} else {self.layer_origin(self.parent(h))};
        Some([frame[0]+mask.offset[0],frame[1]+mask.offset[1]])
    }
    pub fn target_origin(self,t:SourceTarget)->[i64;2] {
        let Some(h)=self.source_owner(t) else{return [0;2];};
        if matches!(t,SourceTarget::Coverage(_)) {self.mask_origin(h).unwrap_or_default()} else {self.layer_origin(Some(h))}
    }
    /// Where pixel (0, 0) of `t` lies in the frame this view evaluates.
    pub fn target_offset(self,t:SourceTarget)->[i64;2] {
        self.framed(self.target_origin(t))
    }
    fn framed(self,origin:[i64;2])->[i64;2] {[origin[0]+self.offset[0] as i64,origin[1]+self.offset[1] as i64]}
    pub fn references(self)->BTreeSet<OccurrenceHandle>{self.order().iter().copied().filter(|h|self.occurrence(*h).is_some_and(|o|o.reference)).collect()}
}
impl Occurrence {
    #[inline]
    pub fn kind(&self)->LayerKind {match self.content{OccurrenceContent::Paint(_)=>LayerKind::Paint,OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)=>LayerKind::Object,OccurrenceContent::Stack(_)=>LayerKind::Group,OccurrenceContent::Effect(_)=>LayerKind::Effect,OccurrenceContent::Selection(_)=>LayerKind::Selection}}
    #[inline]
    pub fn is_artwork(&self)->bool{!matches!(self.content,OccurrenceContent::Selection(_))}
    #[inline]
    pub fn positioned(&self)->bool{matches!(self.content,OccurrenceContent::Paint(_)|OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)|OccurrenceContent::Stack(_))}
    #[inline]
    pub fn passes_through(&self)->bool{matches!(self.content,OccurrenceContent::Stack(_)) && self.blend==crate::LayerBlend::PassThrough}
}
impl Default for SourceTarget {fn default()->Self{Self::Paint(PaintHandle::INVALID)}}
impl SourceTarget {
    pub fn wire_id(self)->u64{match self{Self::Paint(h)=>u64::from(h.index())+1,Self::Coverage(h)=>(1u64<<32)|(u64::from(h.index())+1),Self::Selection(h)=>(2u64<<32)|(u64::from(h.index())+1)}}
    pub fn from_wire_id(value:u64)->Option<Self>{let index=u32::try_from(value&u64::from(u32::MAX)).ok()?.checked_sub(1)?;Some(match value>>32{0=>Self::Paint(PaintHandle::from_index(index)),1=>Self::Coverage(CoverageHandle::from_index(index)),2=>Self::Selection(SelectionHandle::from_index(index)),_=>return None})}
    #[inline]
    pub fn is_coverage(self)->bool{matches!(self,Self::Coverage(_))}
}
impl super::Handle<super::ImageObject> {
    pub fn wire_id(self)->u64{(3u64<<32)|(u64::from(self.index())+1)}
    pub fn from_wire_id(value:u64)->Option<Self>{(value>>32==3).then(||u32::try_from(value&u64::from(u32::MAX)).ok()?.checked_sub(1)).flatten().map(Self::from_index)}
}
impl super::Handle<vector::VectorObject> {
    pub fn wire_id(self)->u64{(4u64<<32)|(u64::from(self.index())+1)}
    pub fn from_wire_id(value:u64)->Option<Self>{(value>>32==4).then(||u32::try_from(value&u64::from(u32::MAX)).ok()?.checked_sub(1)).flatten().map(Self::from_index)}
}

#[derive(Clone,Debug,PartialEq)]
pub struct EffectBaseline {pub occurrence:OccurrenceHandle,pub effect:EffectHandle,pub application:EffectApplication}

pub enum SceneChildren<'a>{Stack(std::slice::Iter<'a,OccurrenceHandle>),Scoped{order:std::slice::Iter<'a,OccurrenceHandle>,scene:SceneView<'a>,parent:Option<OccurrenceHandle>}}
impl Iterator for SceneChildren<'_>{
    type Item=OccurrenceHandle;
    #[inline]
    fn next(&mut self)->Option<Self::Item>{match self{Self::Stack(iter)=>iter.next().copied(),Self::Scoped{order,scene,parent}=>order.find(|h|scene.includes(**h)&&scene.evaluation_parent(**h)==*parent).copied()}}
}
impl DoubleEndedIterator for SceneChildren<'_>{
    #[inline]
    fn next_back(&mut self)->Option<Self::Item>{match self{Self::Stack(iter)=>iter.next_back().copied(),Self::Scoped{order,scene,parent}=>order.rfind(|h|scene.includes(**h)&&scene.evaluation_parent(**h)==*parent).copied()}}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn constant_backdrop_is_a_borrowed_contiguous_root_suffix() {
        let mut doc=crate::Document::new(PortableId::random(),16,16,crate::DocumentNames{paint:"Ink".into(),paper:"White fill".into()});
        let root=doc.composition().result;let fill=doc.scene().children(None)[1];
        let effect=doc.scene().effect_handle(fill).unwrap();
        let application=doc.artwork.effects.get_mut(effect).unwrap();
        application.program=crate::bundled_effect_catalog().get("solid_color").unwrap().program();
        application.values.truncate(1);application.spatial=None;
        assert_eq!(doc.scene().effect(fill).unwrap().constant_color(),Some(crate::color::RgbColor::WHITE));
        assert_eq!(doc.scene().constant_backdrop(),&[fill]);
        assert_eq!(doc.scene().constant_backdrop().as_ptr(),doc.scene().children(None)[1..].as_ptr());
        let (edit,copies)=doc.duplicate_layers_edit(&[fill],&doc.output().context).unwrap();doc.apply(edit).unwrap();
        assert_eq!(doc.scene().constant_backdrop(),&[copies[0],fill]);
        doc.artwork.occurrences.get_mut(copies[0]).unwrap().blend=crate::LayerBlend::Multiply;
        assert_eq!(doc.scene().constant_backdrop(),&[fill]);
        doc.artwork.occurrences.get_mut(copies[0]).unwrap().blend=crate::LayerBlend::Normal;
        doc.artwork.occurrences.get_mut(fill).unwrap().attachment = crate::Attachment::Clip;
        assert!(doc.scene().constant_backdrop().is_empty());
        doc.artwork.occurrences.get_mut(fill).unwrap().attachment = crate::Attachment::None;
        let coverage=doc.allocate_coverage_handle();let mask=crate::CoverageSnapshot::reveal_all(coverage,[16,16],[0;2]);
        doc.artwork.coverage.install(coverage,mask.source).unwrap();doc.artwork.occurrences.get_mut(fill).unwrap().mask=Some(mask.use_);
        assert!(doc.scene().constant_backdrop().is_empty());
        doc.artwork.occurrences.get_mut(fill).unwrap().mask.as_mut().unwrap().enabled=false;
        assert_eq!(doc.scene().constant_backdrop(),&[copies[0],fill]);
        let scope=SceneScope::Members(Arc::from([copies[0]]));
        assert!(doc.scene().with_scope(&scope).constant_backdrop().is_empty());
        doc.artwork.stacks.get_mut(root).unwrap().entries.swap(0,2);
        doc.scene_index=Arc::new(SceneIndex::build(&doc.artwork).unwrap());
        assert!(doc.scene().constant_backdrop().is_empty());
    }
    #[test]
    fn published_relationships_keep_common_bases_and_owner_local_inputs_when_hidden() {
        use crate::operation_test_support as f;
        let mut doc=f::document([32,32],&["Top","Curves","Saved","Blur","Shade","Base blur","Base","Backdrop"]);
        f::effect(&mut doc,"Curves","exposure");f::effect(&mut doc,"Blur","gaussian_blur");f::effect(&mut doc,"Base blur","gaussian_blur");f::saved(&mut doc,"Saved",crate::Selection::empty());
        for name in ["Base blur","Blur","Curves","Shade","Top"] {let h=f::id(&doc,name);doc.apply(doc.attachment_edit(h,true,false).unwrap()).unwrap();}
        let top=f::id(&doc,"Top");let shade=f::id(&doc,"Shade");let base=f::id(&doc,"Base");let blur=f::id(&doc,"Blur");let curves=f::id(&doc,"Curves");let base_blur=f::id(&doc,"Base blur");
        assert_eq!(doc.scene().clipping_base(top),Some(base));assert_eq!(doc.scene().clipping_base(shade),Some(base));
        assert_eq!(doc.scene().attached_effects(shade),[blur,curves]);assert_eq!(doc.scene().effect_owner(curves),Some(shade));
        assert_eq!(crate::composite_input_layers(doc.scene(),blur),[shade]);assert_eq!(crate::composite_input_layers(doc.scene(),curves),[blur,shade]);assert_eq!(crate::composite_input_layers(doc.scene(),base_blur),[base]);
        let at=doc.scene().children(None).iter().position(|h|*h==curves).unwrap();let undo=doc.apply(doc.attach_effect_edit(blur,shade,1,false).unwrap()).unwrap();assert_eq!(doc.scene().attached_effects(shade),[curves,blur]);doc.apply(undo).unwrap();
        assert_eq!(doc.content_insertion(None,doc.scene().children(None).iter().position(|h|*h==shade).unwrap()).0,at);
        for name in ["Blur","Shade"] {let h=f::id(&doc,name);let mut o=doc.scene().occurrence(h).unwrap().clone();o.visible=false;doc.apply(crate::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,h,Some(o)).unwrap())).unwrap();}
        assert_eq!(doc.scene().effect_owner(curves),Some(shade));assert!(!doc.scene().visible(curves));assert_eq!(doc.scene().clipping_base(top),Some(base));
        let reopened=f::roundtrip(&doc);let scene=reopened.scene();let owner=f::id(&reopened,"Shade");assert_eq!(scene.effect_owner(f::id(&reopened,"Curves")),Some(owner));assert_eq!(scene.attached_effects(owner).len(),2);
        let mut invalid=doc.scene().occurrence(base).unwrap().clone();invalid.attachment=Attachment::Effect;
        assert!(doc.apply(crate::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,base,Some(invalid)).unwrap())).is_err());
    }
    #[test]
    fn fill_routes_drawing_above_and_prefers_its_own_mask() {
        let mut doc=crate::Document::new(PortableId::random(),16,16,crate::DocumentNames{paint:"Ink".into(),paper:"White fill".into()});
        let fill=doc.scene().children(None)[1];doc.working.occurrence=Some(fill);doc.working.target=None;
        assert_eq!(doc.drawing_target(),doc.scene().source_target(doc.scene().children(None)[0]));
        let coverage=doc.allocate_coverage_handle();let mask=crate::CoverageSnapshot::reveal_all(coverage,[16,16],[0;2]);
        doc.artwork.coverage.install(coverage,mask.source).unwrap();doc.artwork.occurrences.get_mut(fill).unwrap().mask=Some(mask.use_);
        doc.scene_index=Arc::new(SceneIndex::build(&doc.artwork).unwrap());
        assert_eq!(doc.try_drawing_target(),Ok(SourceTarget::Coverage(coverage)));
    }
    #[test]
    fn unplaced_occurrences_retain_sources_without_entering_the_evaluation_index() {
        let mut artwork=Artwork::new([16,16]).unwrap();
        let paint=artwork.paint.insert(PortableId::random(),PaintSource { domain:[16,16],raster:Default::default(),base:None,operations:Arc::default()}).unwrap();
        let occurrence=artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Paint(paint),"Retained content")).unwrap();
        let index=Arc::new(SceneIndex::build(&artwork).unwrap());let scene=SceneView::new(&artwork,&index);
        assert!(scene.targets().any(|t|t==SourceTarget::Paint(paint)));
        assert!(scene.occurrence(occurrence).is_some());
        assert_eq!(scene.source_owner(SourceTarget::Paint(paint)),None);
        assert_eq!(scene.position(occurrence),None);
    }
}
