//! Selection coverage applied to authored paint sources and occurrence masks.
use super::*;
use layer_core::{Affine, Edit, CoverageSnapshot, RasterOperation, RasterOperationKind, Point, Selection,
    authored::{CoverageSource, MaskUse, Occurrence, OccurrenceContent, OccurrenceHandle, PaintSource, RecordChange, SceneScope, SourceTarget}};
use std::{collections::BTreeSet,sync::Arc};

const NO_SELECTION: MessageId = MessageId::COMMANDS_MAKE_A_SELECTION_FIRST;

struct LayerCopy {
    paint:RecordChange<PaintSource>,
    occurrence:Occurrence,
    snapshot:Arc<layer_core::SceneSnapshot>,
    members:Vec<OccurrenceHandle>,
    origin:Point,
    extent:[u32;2],
    revealed:layer_core::authored::CoverageHandle,
}
impl LayerCopy {
    fn local(&self,selection:&Selection)->Selection {selection.translated(Point{x:-self.origin.x,y:-self.origin.y})}
}
pub(super) fn clipped_colors(artwork:&mut layer_core::authored::Artwork,colors:&layer_core::raster::RasterRevision,size:[u32;2],parent_origin:[i64;2])->Result<OccurrenceHandle,String> {
    let id=layer_core::authored::PortableId::random;
    let paint=artwork.paint.insert(id(),PaintSource {domain:size,raster:colors.clone(),base:None,operations:Arc::default()})?;
    let mut occurrence=Occurrence::new(OccurrenceContent::Paint(paint),"");
    occurrence.attachment=layer_core::Attachment::Clip;occurrence.offset=parent_origin.map(|v|-v);
    Ok(artwork.occurrences.insert(id(),occurrence)?)
}
pub(super) fn derived_document(doc:&Document,artwork:layer_core::authored::Artwork)->Result<Document,String> {
    let mut derived=Document::from_artwork(artwork).map_err(error)?.with_memory(doc.memory().clone());
    derived.owner=doc.owner;derived.revision=doc.revision;
    Ok(derived)
}

impl<R: CanvasRenderer> UiSession<R> {
    fn clear_targets(&self) -> Result<Vec<OccurrenceHandle>, layer_core::DrawingRefusal> {
        let doc=self.engine.document();
        if doc.active_alone().is_some_and(|h|doc.scene().occurrence(h).is_some_and(|o|o.kind()!=LayerKind::Group)) {
            return doc.try_drawing_content().and_then(|t|doc.scene().source_owner(t).ok_or(layer_core::DrawingRefusal::NoLayer)).map(|h|vec![h]);
        }
        doc.paint_leaves(&doc.selected_roots())
    }
    pub(super) fn clear_refusal(&self) -> Option<Arc<str>> {
        let l=self.localization();let doc=self.engine.document();
        if self.selection_masks.quick() {return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_QUICK_MASK_EDITS_THE_SELECTION_LEAVE_IT_TO_CLEAR_ARTWORK));}
        if self.selection_masks.target().is_some() {return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST));}
        if matches!(doc.working.target,Some(SourceTarget::Coverage(_))) {return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_MASKS_AREN_T_CLEARED_THIS_WAY_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST));}
        if doc.working.selection.is_none() {return Some(l.text(MessageId::COMMANDS_MAKE_A_SELECTION_FIRST));}
        let single_object=doc.active_alone().is_some_and(|h|doc.scene().occurrence(h).is_some_and(|o|o.kind()==LayerKind::Object));
        let leaves=match self.clear_targets() {
            Ok(leaves)=>leaves,
            Err(layer_core::DrawingRefusal::Object|layer_core::DrawingRefusal::Vector) if single_object=>return None,
            Err(reason)=>return Some(notices::drawing_refusal_for(doc,Some(&doc.selected_roots()),reason,l)),
        };
        leaves.iter().any(|h|doc.scene().occurrence(*h).is_some_and(|o|o.alpha_locked))
            .then_some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST))
    }
    pub(super) fn clear_layer_refusal(&self) -> Option<Arc<str>> {
        let l=self.localization();let doc=self.engine.document();
        if self.selection_masks.target().is_some() {return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST));}
        if matches!(doc.working.target,Some(SourceTarget::Coverage(_))) {return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST));}
        if let [handle]=doc.selected_roots().as_slice() {
            if doc.is_locked(*handle) {return Some(l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED));}
            if doc.scene().vector_layer(*handle).is_some() {return None;}
        }
        if doc.active_alone().is_some() && self.object_content() {return None;}
        let leaves=match self.clear_targets() {
            Ok(leaves)=>leaves,
            Err(reason)=>return Some(notices::drawing_refusal_for(doc,Some(&doc.selected_roots()),reason,l)),
        };
        leaves.iter().any(|h|doc.scene().occurrence(*h).is_some_and(|o|o.alpha_locked))
            .then_some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST))
    }
    /// Why the active content can't take a pixel write, other than holding images.
    fn pixel_write_refusal(&self)->Option<Arc<str>> {
        let doc = self.engine.document();
        match doc.try_drawing_content() {
            Ok(_)|Err(layer_core::DrawingRefusal::Object|layer_core::DrawingRefusal::Vector)=>None,
            Err(reason)=>Some(notices::drawing_refusal_for(doc,None,reason,self.localization())),
        }
    }
    pub(super) fn clear_selection(&mut self, outside: bool) -> Result<(),String> {
        refused(self.clear_refusal())?;
        if self.engine.document().active_alone().is_some_and(|h|self.engine.document().scene().occurrence(h).is_some_and(|o|o.kind()==LayerKind::Object)) && self.refuse_object_content() {return Ok(());}
        let leaves=self.clear_targets().map_err(|reason|notices::drawing_refusal_for(self.engine.document(),Some(&self.engine.document().selected_roots()),reason,self.localization()).to_string())?;
        let mut selection=self.engine.document().working.selection.clone().ok_or_else(||self.localization().text(NO_SELECTION).to_string())?;
        selection.inverted^=outside;
        let targets:Vec<_>=leaves.iter().map(|h|self.engine.document().scene().source_target(*h).ok_or_else(||"Select a drawing layer".to_string())).collect::<Result<_,_>>()?;
        let operations:Vec<_>=targets.into_iter().map(|target|Ok((target,self.erase_operation(target,&selection,false)?))).collect::<Result<_,String>>()?;
        self.engine.insert_with_operations(Vec::new(),operations,None).map_err(error)?;
        self.layer_interaction.changed=true;Ok(())
    }
    pub(super) fn clear_paint_layers(&mut self, leaves: &[OccurrenceHandle]) -> Result<(),String> {
        let doc=self.engine.document();
        let edits:Vec<_>=leaves.iter().map(|&id| {
            let OccurrenceContent::Paint(handle)=doc.scene().occurrence(id).ok_or("Unknown layer")?.content else {return Err("Choose a paint layer".into());};
            let mut source=doc.artwork.paint.get(handle).ok_or("Unknown source")?.clone();
            source.raster=Default::default();source.operations=Arc::default();source.base=None;
            Ok(Edit::Paint(RecordChange::replace(&doc.artwork.paint,handle,Some(source))?))
        }).collect::<Result<_,String>>()?;
        self.layer_edit(Edit::Batch(edits))
    }
    pub(super) fn clear_selected_layers(&mut self) -> Result<(),String> {
        refused(self.clear_layer_refusal())?;
        if let [id]=self.engine.document().selected_roots().as_slice() && let Some(handle)=self.engine.document().scene().vector_handle(*id) {
            let cleared = self.engine.document().artwork.vectors.get(handle).ok_or("Unknown vector layer")?.cleared();
            return self.layer_edit(Edit::Vector(RecordChange::replace(&self.engine.document().artwork.vectors,handle,Some(cleared))?));
        }
        if self.engine.document().active_alone().is_some_and(|h|self.engine.document().scene().occurrence(h).is_some_and(|o|o.kind()==LayerKind::Object)) && self.refuse_object_content() {return Ok(());}
        let leaves=self.clear_targets().map_err(|reason|notices::drawing_refusal_for(self.engine.document(),Some(&self.engine.document().selected_roots()),reason,self.localization()).to_string())?;
        self.clear_paint_layers(&leaves)
    }
    pub(super) fn erase_operation(&mut self,target:SourceTarget,selection:&Selection,alpha_locked:bool)->Result<RasterOperation,String> {
        let doc=self.engine.document();let domain=doc.target_extent(target);
        let inverse=Affine::translation(layer_core::offsets::point(doc.target_offset(target))).inverse().ok_or("Invalid layer placement")?;
        let mut coverage=CoverageSnapshot::reveal_all(self.engine.allocate_coverage_handle(),domain,[0;2]);
        coverage.source.default_coverage=f32::from(selection.inverted);
        coverage.selection=Some(selection.transformed(inverse).map_err(error)?);
        Ok(RasterOperation {placement:Affine::IDENTITY,coverage,kind:RasterOperationKind::Erase {alpha_locked}})
    }
    pub(super) fn selection_to_layer_refusal(&self,cut:bool)->Option<Arc<str>> {
        let l=self.localization();let doc=self.engine.document();let scene=doc.scene();
        if self.selection_masks.target().is_some() {return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST));}
        if matches!(doc.working.target,Some(SourceTarget::Coverage(_))) {return Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST));}
        if doc.working.selection.is_none() {
            if cut {return Some(l.text(MessageId::COMMANDS_MAKE_A_SELECTION_FIRST));}
            let mut selected=self.selected_layers().iter().filter_map(|h|scene.occurrence(*h));
            return match selected.next() {
                None=>Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_SELECT_LAYERS_FIRST)),
                Some(_)=>None,
            };
        }
        let Some(id)=doc.working.occurrence else {return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_SELECT_A_LAYER_FIRST));};
        let Some(o)=scene.occurrence(id) else {return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_SELECT_A_LAYER_FIRST));};
        match o.kind() {
            LayerKind::Paint|LayerKind::Object=>{},
            LayerKind::Group=>return Some(notices::drawing_refusal_text(layer_core::DrawingRefusal::Group,l)),
            LayerKind::Effect=>return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_AN_EFFECT_LAYER_HAS_NO_PIXELS_OF_ITS_OWN)),
            LayerKind::Selection=>return Some(notices::drawing_refusal_text(layer_core::DrawingRefusal::SelectionLayer,l)),
        }
        if scene.parent(id).is_some_and(|h|doc.is_locked(h)) {return Some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_THE_LAYER_S_GROUP_IS_LOCKED));}
        if cut && let Some(reason)=self.pixel_write_refusal() {return Some(reason);}
        (cut && o.alpha_locked).then_some(l.text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST))
    }
    pub(super) fn selection_to_layer(&mut self,cut:bool)->Result<(),String> {
        refused(self.selection_to_layer_refusal(cut))?;
        if cut && self.refuse_object_content() {return Ok(());}
        let Some(selection)=self.engine.document().working.selection.clone() else {return self.layer_action(LayerAction::DuplicateSelected);};
        let source=self.engine.document().working.occurrence.ok_or("Select a layer first")?;
        let copy=self.layer_copy(source,None)?;let local=copy.local(&selection);
        let top=self.engine.document().clipping_stack_top(source).ok_or("Unknown layer")?;
        let plan=self.copy_plan(copy,top,Some(&selection))?;
        if !cut {return self.insert_bake(plan,Some(local),Some(selection),Vec::new());}
        let scene=self.engine.document().scene();
        let target=scene.source_target(source).ok_or("Missing paint source")?;
        let alpha_locked=scene.occurrence(source).is_some_and(|o|o.alpha_locked);
        let operations=vec![(plan.target,plan.operation),(target,self.erase_operation(target,&selection,alpha_locked)?)];
        self.engine.insert_with_operations(plan.edits,operations,Some(None)).map_err(error)?;
        self.selection_masks.reselect=Some(selection);self.layer_interaction.changed=true;Ok(())
    }
    pub(super) fn masked_copy(&mut self,source:OccurrenceHandle,coverage:&Selection,colors:Option<&layer_core::raster::RasterRevision>)->Result<(),String> {
        let mut copy=self.layer_copy(source,colors)?;
        let doc=self.engine.document();
        let (mask,mask_use,operation)=selection_mask_for(doc,Some(coverage),&copy.occurrence,false,doc.scene().parent(source),copy.extent)?;
        copy.occurrence.mask=Some(mask_use);
        let mut original=doc.scene().occurrence(source).ok_or("Unknown layer")?.clone();original.visible=false;
        copy.occurrence.attachment=original.attachment;
        let edits=[Edit::Coverage(mask.clone()),Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,source,Some(original))?)];
        let mut plan=self.copy_plan(copy,source,None)?;plan.edits.splice(0..0,edits);
        self.insert_bake(plan,None,Some(coverage.clone()),operation.map(|operation|(SourceTarget::Coverage(mask.handle),operation)).into_iter().collect())
    }
    fn layer_copy(&mut self,source_id:OccurrenceHandle,colors:Option<&layer_core::raster::RasterRevision>)->Result<LayerCopy,String> {
        let revealed=self.engine.allocate_coverage_handle();
        let doc=self.engine.document();let scene=doc.scene();
        let source=scene.occurrence(source_id).ok_or("Select a layer first")?;
        let parent_origin=scene.layer_origin(scene.parent(source_id));
        let (origin,extent)=doc.bake_extent(&BTreeSet::from([source_id])).map_err(|_|self.localization().text(MessageId::COMMANDS_COPY_PIXELS_TOO_LARGE).to_string())?;
        let mut artwork=doc.artwork.clone();let mut members=vec![source_id];
        let mut within=Some(source_id);
        while let Some(h)=within {
            let o=artwork.occurrences.get_mut(h).ok_or("Missing capture occurrence")?;
            o.visible=true;o.opacity=1.;o.blend=layer_core::LayerBlend::Normal;o.attachment=layer_core::Attachment::None;o.color_reduction=None;
            if h!=source_id {o.mask=None;members.push(h);}
            within=scene.parent(h);
        }
        if let Some(colors)=colors {
            let stack=scene.stack(source_id).ok_or("Missing containing stack")?;
            let above=clipped_colors(&mut artwork,colors,doc.composition().size,parent_origin)?;
            let entries=&mut artwork.stacks.get_mut(stack).ok_or("Missing stack")?.entries;
            let index=entries.iter().position(|h|*h==source_id).ok_or("Unknown layer")?;entries.insert(index,above);
            members.insert(0,above);
        }
        let snapshot=derived_document(doc,artwork)?.snapshot();
        let paint=RecordChange::insert(&doc.artwork.paint,PaintSource { domain:extent,raster:Default::default(),base:None,operations:Arc::default()});
        let mut occurrence=Occurrence::new(OccurrenceContent::Paint(paint.handle),format!("{} copy",source.name));
        occurrence.opacity=source.opacity;occurrence.visible=source.visible;occurrence.blend=source.blend;occurrence.color_reduction=source.color_reduction;
        occurrence.offset=layer_core::offsets::exact(origin).and_then(|origin|layer_core::offsets::checked_sub(origin,parent_origin)).ok_or("The copied pixels exceed the editor's range")?;
        Ok(LayerCopy {paint,occurrence,snapshot,members,origin,extent,revealed})
    }
    fn copy_plan(&self,copy:LayerCopy,below:OccurrenceHandle,selection:Option<&Selection>)->Result<layer_core::MergePlan,String> {
        let offset=Point{x:-copy.origin.x,y:-copy.origin.y};
        let mut coverage=CoverageSnapshot::reveal_all(copy.revealed,copy.extent,[0;2]);
        if let Some(selection)=selection {
            coverage.source.default_coverage=f32::from(selection.inverted);
            coverage.selection=Some(selection.transformed(Affine::translation(offset)).map_err(error)?);
        }
        let doc=self.engine.document();
        let stack_handle=doc.scene().stack(below).ok_or("Missing containing stack")?;
        let mut stack=doc.artwork.stacks.get(stack_handle).ok_or("Missing stack")?.clone();
        let index=stack.entries.iter().position(|h|*h==below).ok_or("Unknown layer")?;
        let target=SourceTarget::Paint(copy.paint.handle);
        let occurrence=RecordChange::insert(&doc.artwork.occurrences,copy.occurrence);let result=occurrence.handle;
        stack.entries.insert(index,result);
        let mut working=doc.working.clone();working.occurrence=Some(result);working.target=Some(target);working.inspect_mask=None;
        working.layer_selection=BTreeSet::from([result]);working.layer_anchor=Some(result);
        let edits=vec![Edit::Paint(copy.paint),Edit::Occurrence(occurrence),Edit::Stack(RecordChange::replace(&doc.artwork.stacks,stack_handle,Some(stack)).map_err(error)?),Edit::Working(working)];
        let operation=RasterOperation {placement:Affine::IDENTITY,coverage,
            kind:RasterOperationKind::Bake {scene:copy.snapshot,scope:SceneScope::Members(copy.members.into()),offset}};
        Ok(layer_core::MergePlan {edits,result,target,operation})
    }
    /// A new mask for `owner`. With a selection, the returned operation
    /// stores the selection's coverage in the mask.
    pub(super) fn selection_mask(&self,owner:&Occurrence,hide:bool,parent:Option<OccurrenceHandle>,domain:[u32;2])
        ->Result<(RecordChange<CoverageSource>,MaskUse,Option<RasterOperation>),String> {
        let doc=self.engine.document();
        selection_mask_for(doc,doc.working.selection.as_ref(),owner,hide,parent,domain)
    }
}

pub(super) fn selection_mask_for(doc:&Document,selection:Option<&layer_core::Selection>,owner:&Occurrence,hide:bool,parent:Option<OccurrenceHandle>,domain:[u32;2])
    ->Result<(RecordChange<CoverageSource>,MaskUse,Option<RasterOperation>),String> {
    let handle=doc.artwork.coverage.next_handle();
    let mut coverage=CoverageSnapshot::reveal_all(handle,domain,owner.mask.as_ref().map_or([0;2],|m|m.offset));
    coverage.use_.linked=owner.mask.as_ref().is_none_or(|m|m.linked);
    let mut operation=None;
    if let Some(selection)=selection {
        let mut selection=selection.clone();selection.inverted^=hide;
        let parent_origin=doc.scene().layer_origin(parent);
        let frame=if coverage.use_.linked && owner.positioned() {layer_core::offsets::checked_add(parent_origin,owner.offset)} else {Some(parent_origin)};
        let origin=layer_core::offsets::point(frame.and_then(|frame|layer_core::offsets::checked_add(frame,coverage.use_.offset)).ok_or("A layer offset exceeds the editor's range")?);
        coverage.source.default_coverage=f32::from(selection.inverted);
        let mut stored=CoverageSnapshot::reveal_all(handle,domain,[0;2]);
        stored.source.default_coverage=coverage.source.default_coverage;
        stored.selection=Some(selection.translated(Point{x:-origin.x,y:-origin.y}));
        operation=Some(RasterOperation {placement:Affine::IDENTITY,coverage:stored,kind:RasterOperationKind::Coverage});
    }
    Ok((RecordChange::insert(&doc.artwork.coverage,coverage.source),coverage.use_,operation))
}
