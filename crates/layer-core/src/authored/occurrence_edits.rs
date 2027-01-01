use super::*;
use crate::{Document, DocumentError, Edit};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

fn insert<T: Clone>(store: &mut Store<T>, value: T) -> Result<RecordChange<T>, DocumentError> {
    let change = RecordChange::insert(store, value);
    store.change(change.handle, change.id, change.value.clone())?;
    Ok(change)
}
fn copy_occurrence(source: &Artwork, target: &mut Artwork, id: OccurrenceHandle, edits: &mut Vec<Edit>, copies: &mut BTreeMap<OccurrenceHandle, OccurrenceHandle>, effects: &mut BTreeMap<EffectHandle, EffectHandle>) -> Result<OccurrenceHandle, DocumentError> {
    let mut occurrence = source.occurrences.get(id).ok_or(DocumentError::MissingOccurrence(id))?.clone();
    occurrence.content = match occurrence.content {
        OccurrenceContent::Paint(h) => {
            let change = insert(&mut target.paint, source.paint.get(h).ok_or(invalid("Unknown paint source"))?.clone())?;
            let content = OccurrenceContent::Paint(change.handle); edits.push(Edit::Paint(change)); content
        }
        OccurrenceContent::Objects(h) => {
            let change=insert(&mut target.objects, source.objects.get(h).ok_or(invalid("Unknown object source"))?.clone())?;
            let content=OccurrenceContent::Objects(change.handle);edits.push(Edit::ImageObject(change));content
        }
        OccurrenceContent::Vector(h) => {
            let change=insert(&mut target.vectors, source.vectors.get(h).ok_or(invalid("Unknown vector object"))?.clone())?;
            let content=OccurrenceContent::Vector(change.handle);edits.push(Edit::Vector(change));content
        }
        OccurrenceContent::Stack(h) => {
            let original = source.stacks.get(h).ok_or(invalid("Unknown stack"))?;
            let entries = original.entries.iter().map(|h| copy_occurrence(source, target, *h, edits, copies, effects)).collect::<Result<_, _>>()?;
            let change = insert(&mut target.stacks, Stack { entries })?;
            let content = OccurrenceContent::Stack(change.handle); edits.push(Edit::Stack(change)); content
        }
        OccurrenceContent::Effect(h) => {
            let change = insert(&mut target.effects, source.effects.get(h).ok_or(invalid("Unknown effect"))?.clone())?;
            effects.insert(h, change.handle);
            let content = OccurrenceContent::Effect(change.handle); edits.push(Edit::Effect(change)); content
        }
        OccurrenceContent::Selection(h) => {
            let change = insert(&mut target.selections, source.selections.get(h).ok_or(invalid("Unknown selection"))?.clone())?;
            let content = OccurrenceContent::Selection(change.handle); edits.push(Edit::SavedSelection(change)); content
        }
    };
    if let Some(mask) = &mut occurrence.mask {
        let change = insert(&mut target.coverage, source.coverage.get(mask.source).ok_or(invalid("Unknown coverage source"))?.clone())?;
        mask.source = change.handle; edits.push(Edit::Coverage(change));
    }
    let change = insert(&mut target.occurrences, occurrence)?;
    let handle = change.handle; copies.insert(id, handle); edits.push(Edit::Occurrence(change)); Ok(handle)
}

fn remap_imported_resources(document: &Document, history: &[&Edit], edits: &mut [Edit]) -> Result<(), DocumentError> {
    use crate::package::resources::{Payload, ResourceEntry};
    let mut dest_roots = crate::RootInventory::default();
    dest_roots.document(document);
    for edit in history { edit.roots(&mut dest_roots); }
    let (dest, remap) = {
        let mut batch_roots = crate::RootInventory::default();
        for edit in edits.iter() { edit.roots(&mut batch_roots); }
        let batch = batch_roots.collect_resources().map_err(DocumentError::InvalidArtwork)?;
        let wanted: std::collections::HashSet<PortableId, vector::IdBuild> = batch.resources.entries.keys()
            .chain(batch.resources.selection_chunks.keys())
            .chain(batch.chunks.keys())
            .chain(batch.opaque.keys())
            .chain(batch.images.keys())
            .copied()
            .collect();
        if wanted.is_empty() { return Ok(()); }
        let dest = dest_roots.collect_resources_matching(Some(&wanted),true).map_err(DocumentError::InvalidArtwork)?;
        let dest_record_ids: std::collections::HashSet<PortableId, vector::IdBuild> = dest_roots.record_ids.iter().copied().collect();
        let batch_record_ids: std::collections::HashSet<PortableId, vector::IdBuild> = batch_roots.record_ids.iter().copied().collect();
        let mut remap = BTreeMap::<PortableId, PortableId>::new();
        let mut mark = |id: PortableId, ok: bool| { if !ok { remap.entry(id).or_insert_with(PortableId::random); } };
        let collides_dest_obj = |id: PortableId| dest_record_ids.contains(&id) || dest_roots.indices.iter().any(|idx| idx.has_authored_id(id));
        let collides_obj = |id: PortableId| collides_dest_obj(id) || batch_record_ids.contains(&id);
        let dest_has_res = |id: PortableId| dest.resources.entries.contains_key(&id) || dest.resources.selection_chunks.contains_key(&id) || dest.chunks.contains_key(&id) || dest.opaque.contains_key(&id);
        let chunk_entry = |id: PortableId, ch: &Resource<vector::VectorChunk>| ResourceEntry {
            kind: "capy.vector-items/1", data: serde_json::json!({"records": ch.records().len()}),
            raw_encoding: "capy.vector-records/1", payload: Payload::Bytes(ch.wire_bytes(id)),
        };
        let entry_ok = |id: PortableId, entry: &ResourceEntry| {
            if collides_obj(id) || dest.images.contains_key(&id) { return false; }
            if let Some(op) = dest.opaque.get(&id) { return dest.resources.opaque_matches_entry_bytes(op, entry); }
            if let Some(ch) = dest.chunks.get(&id) {
                let ex = chunk_entry(id, ch);
                return ex.kind == entry.kind && ex.data == entry.data && ex.raw_encoding == entry.raw_encoding && ex.payload.reconcile(&entry.payload, false).is_ok();
            }
            dest.resources.entry_compatible(entry)
        };
        for (&id, entry) in &batch.resources.entries { mark(id, entry_ok(id, entry)); }
        for (&id, &(index, ref pixels)) in &batch.resources.selection_chunks {
            mark(id, !collides_obj(id) && !dest.chunks.contains_key(&id) && dest.resources.selection_chunk_compatible(id, index, pixels));
        }
        for (&id, ch) in &batch.chunks {
            let ok = !collides_obj(id) && !dest.images.contains_key(&id) && !dest.resources.selection_chunks.contains_key(&id)
                && if let Some(prev) = dest.chunks.get(&id) {
                    prev.same_owner(ch) || (**prev == **ch && (prev.wire_bytes_if_ready(id).is_none() && ch.wire_bytes_if_ready(id).is_none()
                        || Payload::Bytes(prev.wire_bytes(id)).reconcile(&Payload::Bytes(ch.wire_bytes(id)), false).is_ok()))
                } else if dest_has_res(id) {
                    entry_ok(id, &chunk_entry(id, ch))
                } else { true };
            mark(id, ok);
        }
        for (&id, res) in &batch.opaque {
            mark(id, !collides_obj(id) && !dest.images.contains_key(&id) && !dest.resources.selection_chunks.contains_key(&id)
                && if let Some(prev) = dest.opaque.get(&id) { prev.same_stored_bytes(res) }
                   else if let Some(ch) = dest.chunks.get(&id) { dest.resources.opaque_matches_entry_bytes(res, &chunk_entry(id, ch)) }
                   else if let Some(entry) = dest.resources.entries.get(&id) { dest.resources.opaque_matches_entry_bytes(res, entry) } else { true });
        }
        let img_bad: Vec<_> = batch.images.iter().filter_map(|(&id, img)| {
            let child_remapped = img.tiles.values().any(|t| remap.contains_key(&t.resource_id()))
                || matches!(&img.interpretation.profile, crate::color::ColorProfile::Icc(p) if remap.contains_key(&p.id()));
            let img_collides_obj = (!dest.images.contains_key(&id) && collides_dest_obj(id)) || batch_record_ids.contains(&id);
            (img_collides_obj || dest_has_res(id) || child_remapped || dest.images.get(&id).is_some_and(|prev| !prev.matches(img, true))).then_some(id)
        }).collect();
        for id in img_bad { remap.entry(id).or_insert_with(PortableId::random); }
        (dest, remap)
    };
    if remap.is_empty() && dest.resources.entries.is_empty() && dest.chunks.is_empty() && dest.opaque.is_empty() && dest.images.is_empty() {
        return Ok(());
    }
    let mut owners = super::objects::ImageResourceOwners::with_remap(&dest, remap);
    let err = DocumentError::InvalidArtwork;
    for edit in edits.iter_mut() {
        match edit {
            Edit::Paint(c) => if let Some(p) = &mut c.value {
                p.raster = owners.raster(&p.raster).map_err(err)?;
                if let Some(base) = &mut p.base { base.image = owners.image(&base.image).map_err(err)?; }
            },
            Edit::Coverage(c) => if let Some(cov) = &mut c.value { cov.raster = owners.raster(&cov.raster).map_err(err)?; },
            Edit::ImageObject(c) => if let Some(obj) = &mut c.value {
                obj.image = owners.image(&obj.image).map_err(err)?;
                if let Some(preserved) = &mut obj.vector {
                    let mut changed = false;
                    let items: Vec<_> = preserved.0.iter().map(|(d, b)| {
                        let n = owners.bytes(b)?; changed |= n.id() != b.id() || !n.same_owner(b); Ok((d.clone(), n))
                    }).collect::<Result<_, String>>().map_err(err)?;
                    if changed { preserved.0 = Arc::from(items); }
                    if let Some(slots) = owners.slots(&preserved.1, &dest.opaque).map_err(err)? { preserved.1 = slots; }
                }
            },
            Edit::Vector(c) => if let Some(v) = &mut c.value {
                let mut chunks_changed = false;
                let chunks: Vec<_> = v.chunks().iter().map(|ch| {
                    let id = ch.id();
                    let n = owners.remap().get(&id).map(|&nid| ch.alias(nid)).or_else(|| dest.chunks.get(&id).map(|c| (*c).clone())).unwrap_or_else(|| ch.clone());
                    chunks_changed |= n.id() != id || !n.same_owner(ch); n
                }).collect();
                let anchor = v.anchor_resource().map(|a| owners.bytes(a).map(|n| (n.id() != a.id() || !n.same_owner(a)).then_some(n))).transpose().map_err(err)?.flatten();
                let slots = owners.slots(v.slots(), &dest.opaque).map_err(err)?;
                let fallback = v.save_fallback_image().map(|i| owners.image(i).map(|n| (n.id() != i.id() || !n.same_owner(i)).then_some(n))).transpose().map_err(err)?.flatten();
                if chunks_changed || anchor.is_some() || slots.is_some() || fallback.is_some() {
                    *v = v.with_remapped_resources(chunks_changed.then_some(chunks), anchor, slots, fallback);
                }
            },
            Edit::Effect(c) => if let Some(e) = &mut c.value {
                for value in &mut e.values {
                    match value {
                        crate::EffectValue::Texture(Some(crate::TextureSource::Image(img))) => *img = owners.image(img).map_err(err)?,
                        crate::EffectValue::Lut3d(Some(lut)) => if let Some(r) = lut.resource() && let Some(&nid) = owners.remap().get(&r.id()) {
                            *lut = Arc::new(lut.alias_resource(nid).map_err(|e| err(e.into()))?);
                        },
                        _ => {}
                    }
                }
                if !owners.remap().is_empty() && !crate::bundled_effect_catalog().get(&e.program.id).is_some_and(|b| *e.program == *b.program()) {
                    let remap = owners.remap();
                    let remap_s = |s: &mut crate::EffectShader| match s {
                        crate::EffectShader::Code(c) => remap.get(&c.id()).is_some_and(|&nid| { *c = c.alias(nid); true }),
                        crate::EffectShader::Linked { sources } if sources.iter().any(|c| remap.contains_key(&c.id())) => {
                            *sources = sources.iter().map(|c| remap.get(&c.id()).map_or_else(|| c.clone(), |&nid| c.alias(nid))).collect(); true
                        }
                        _ => false,
                    };
                    let mut prog = (*e.program).clone();
                    let mut changed = remap_s(&mut prog.wgsl);
                    let mut lookups: Vec<_> = prog.lookups.iter().cloned().collect();
                    if lookups.iter_mut().fold(false, |acc, l| acc | remap_s(&mut l.wgsl)) { prog.lookups = Arc::from(lookups); changed = true; }
                    if changed { e.program = Arc::new(prog); }
                }
            },
            Edit::SavedSelection(c) => if let Some(s) = &mut c.value && !owners.remap().is_empty()
                && let crate::SelectionShape::Pixels(p) = &mut s.selection.shape
                && let Some(r) = p.remap_chunk_ids(|id| owners.remap().get(&id).copied().unwrap_or(id))
            { *p = Arc::new(r); },
            _ => {}
        }
    }
    Ok(())
}

fn content_position(scene:SceneView<'_>,entries:&[OccurrenceHandle],index:usize)->usize {
    let index=paper_position(scene,entries,index);
    let Some(next)=entries.get(index..).unwrap_or(&[]).iter().copied().find(|h|scene.occurrence(*h).is_some_and(|o|o.is_artwork())) else{return index;};
    let owner=scene.effect_owner(next).unwrap_or(next);
    entries.iter().position(|h|scene.effect_owner(*h)==Some(owner)).map_or(index,|top|top.min(index))
}
fn paper_position(scene:SceneView<'_>,entries:&[OccurrenceHandle],index:usize)->usize {
    entries.iter().position(|h|crate::paper::is_paper_layer(scene,*h)).map_or(index,|paper|index.min(paper))
}
fn clipping_gap(scene:SceneView<'_>,entries:&[OccurrenceHandle],index:usize)->bool {
    let content=|h:&OccurrenceHandle|scene.occurrence(*h).is_some_and(|o|o.is_artwork()&&o.attachment!=Attachment::Effect);
    let above=entries.get(..index).unwrap_or(&[]).iter().rev().copied().find(content);
    let below=entries.get(index..).unwrap_or(&[]).iter().copied().find(content);
    above.and_then(|h|scene.clipping_base(h)).is_some_and(|base|below.is_some_and(|h|h==base||scene.clipping_base(h)==Some(base)))
}
fn effect_gap_owner(scene:SceneView<'_>,entries:&[OccurrenceHandle],index:usize)->Option<OccurrenceHandle> {
    let below=*entries.get(index)?;
    let owner=scene.effect_owner(below).or_else(||scene.eligible_target(below).then_some(below))?;
    let above=index.checked_sub(1).and_then(|at|entries.get(at)).and_then(|h|scene.effect_owner(*h));
    (above==Some(owner)||clipping_gap(scene,entries,index)).then_some(owner)
}
fn drop_gap(scene:SceneView<'_>,moving:&[OccurrenceHandle])->Result<(OccurrenceHandle,OccurrenceDropPosition),DocumentError> {
    let first=*moving.first().ok_or(invalid("Select layers first"))?;
    let entries=scene.children(scene.parent(first));
    let at=entries.iter().position(|h|moving.contains(h)).ok_or(DocumentError::MissingOccurrence(first))?;
    if let Some(below)=entries[at..].iter().copied().find(|h|!moving.contains(h)) {
        Ok((below,OccurrenceDropPosition::Above))
    }else{
        Ok((*entries[..at].last().ok_or(DocumentError::MissingOccurrence(first))?,OccurrenceDropPosition::Below))
    }
}
fn invalid(message: &'static str) -> DocumentError { DocumentError::InvalidLayerOperation(message) }

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceDropPosition { Above, Below, Into, Attach }
#[derive(Clone, Debug)]
pub struct OccurrenceDropPlan {
    pub edit: Edit,
    pub target: OccurrenceHandle,
    pub position: OccurrenceDropPosition,
}

impl Document {
    pub fn without_path_selection(&self) -> Self {
        let mut document = self.clone();
        document.working.vector_items = None;
        document
    }
    pub fn group_blend_refusal(&self,id:OccurrenceHandle,blend:crate::LayerBlend)->Option<DocumentError> {
        let scene=self.scene();let Some(original)=scene.occurrence(id) else{return Some(DocumentError::MissingOccurrence(id));};
        if !matches!(original.content,OccurrenceContent::Stack(_)){return Some(invalid("Choose a group"));}
        if self.is_locked(id){return Some(DocumentError::ProtectedOccurrence(id));}
        if blend==crate::LayerBlend::PassThrough && (original.attachment!=Attachment::None || !scene.attached_effects(id).is_empty() || !scene.clipped(id).is_empty()) {return Some(invalid("Release the group's clipping and effects before using Pass Through"));}
        None
    }
    pub fn group_blend_edit(&self,id:OccurrenceHandle,blend:crate::LayerBlend)->Result<Edit,DocumentError> {
        if let Some(refusal)=self.group_blend_refusal(id,blend){return Err(refusal);}
        let mut occurrence=self.scene().occurrence(id).unwrap().clone();
        occurrence.blend=blend;
        Ok(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences,id,Some(occurrence))?))
    }
    pub fn attachment_candidate(&self,id:OccurrenceHandle)->Option<OccurrenceHandle> {
        let scene=self.scene();if !scene.occurrence(id)?.is_artwork(){return None;}
        self.attachment_target_below(id,!scene.effect(id).is_some_and(|e|e.program.kind==crate::EffectKind::Adjustment))
    }
    pub fn attachment_edit(&self,id:OccurrenceHandle,enabled:bool,isolate:bool)->Result<Edit,DocumentError> {
        let scene=self.scene();let original=scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        if self.is_locked(id){return Err(DocumentError::ProtectedOccurrence(id));}
        if !original.is_artwork(){return Err(invalid("Selection Layers cannot attach"));}
        let adjustment=scene.effect(id).is_some_and(|e|e.program.kind==crate::EffectKind::Adjustment);
        if enabled&&adjustment {
            let owner=self.attachment_target_below(id,false).ok_or(invalid("Choose paint or an isolated group below"))?;
            return self.attach_effect_edit(id,owner,scene.attached_effects(owner).iter().filter(|h|**h!=id).count(),isolate);
        }
        let mut occurrence=original.clone();let mut edits=Vec::new();
        if enabled {
            let target=self.attachment_target_below(id,true).ok_or(invalid("Choose paint or an isolated group below"))?;
            if original.passes_through(){if !isolate{return Err(invalid("Isolate the group before clipping"));}occurrence.blend=crate::LayerBlend::Normal;}
            if scene.occurrence(target).is_some_and(Occurrence::passes_through){if !isolate{return Err(invalid("Isolate the target group before attaching"));}edits.push(self.group_blend_edit(target,crate::LayerBlend::Normal)?);}
            occurrence.attachment=Attachment::Clip;
        } else {occurrence.attachment=Attachment::None;}
        edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences,id,Some(occurrence))?));
        if !enabled && original.attachment!=Attachment::None {
            let stack=scene.stack(id).ok_or(DocumentError::MissingOccurrence(id))?;let mut entries=self.artwork.stacks.get(stack).unwrap().clone();
            let owner=scene.effect_owner(id).unwrap_or(id);let base=scene.clipping_base(owner).unwrap_or(owner);
            let moving=if adjustment {vec![id]}else{let mut members=scene.attached_effects(id).to_vec();members.push(id);members.sort_by_key(|h|scene.position(*h));members};
            let top=self.clipping_stack_top(base).unwrap_or(base);let old_at=entries.entries.iter().position(|h|*h==top).unwrap();
            let at=entries.entries[..old_at].iter().filter(|h|!moving.contains(h)).count();entries.entries.retain(|h|!moving.contains(h));entries.entries.splice(at..at,moving.iter().copied());
            if self.artwork.stacks.get(stack)!=Some(&entries){edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks,stack,Some(entries))?));}
        }
        self.checked_relationship_edit(Edit::Batch(edits),&self.relationship_roots(&[id]))
    }
    pub(crate) fn attachment_target_below(&self,id:OccurrenceHandle,clip:bool)->Option<OccurrenceHandle> {
        let scene=self.scene();let siblings=scene.children(scene.parent(id));let at=siblings.iter().position(|h|*h==id)?;
        siblings[at+1..].iter().copied().find(|h|scene.occurrence(*h).is_some_and(|o|o.is_artwork()&&if clip{o.attachment==Attachment::None}else{o.attachment!=Attachment::Effect})).filter(|h|scene.occurrence(*h).is_some_and(|o|matches!(o.content,OccurrenceContent::Paint(_)|OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)|OccurrenceContent::Stack(_))))
    }
    pub fn content_insertion(&self,parent:Option<OccurrenceHandle>,index:usize)->(usize,Attachment) {
        let index=content_position(self.scene(),self.scene().children(parent),index);
        (index,self.insertion_attachment(parent,index))
    }
    pub fn insertion_attachment(&self,parent:Option<OccurrenceHandle>,index:usize)->Attachment {
        let scene=self.scene();
        if clipping_gap(scene,scene.children(parent),index){Attachment::Clip}else{Attachment::None}
    }
    pub fn verify_unrelated_relationships(&self, candidate: &Document, changed: &[OccurrenceHandle]) -> Result<(), DocumentError> {
        let old = self.scene();
        let new = candidate.scene();
        for &h in old.order() {
            if old.attached_effects(h) != new.attached_effects(h) && self.is_locked(h) {
                return Err(DocumentError::ProtectedOccurrence(h));
            }
            if !changed.contains(&h) && old.attachment_target(h) != new.attachment_target(h) {
                return Err(invalid("Keep unrelated layers with their current clipping base and effect owner"));
            }
        }
        Ok(())
    }
    pub(crate) fn checked_relationship_edit(&self, edit: Edit, changed: &[OccurrenceHandle]) -> Result<Edit, DocumentError> {
        let mut candidate = self.without_path_selection();
        candidate.apply(edit.clone())?;
        self.verify_unrelated_relationships(&candidate, changed)?;
        Ok(edit)
    }
    pub fn attach_effect_edit(&self,id:OccurrenceHandle,owner:OccurrenceHandle,index:usize,isolate:bool)->Result<Edit,DocumentError> {
        let scene=self.scene();let original=scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        if !scene.effect(id).is_some_and(|e|e.program.kind==crate::EffectKind::Adjustment){return Err(invalid("Choose an adjustment effect"));}
        if self.is_locked(id){return Err(DocumentError::ProtectedOccurrence(id));}
        if self.is_locked(owner){return Err(DocumentError::ProtectedOccurrence(owner));}
        let target=scene.occurrence(owner).ok_or(DocumentError::MissingOccurrence(owner))?;
        if !matches!(target.content,OccurrenceContent::Paint(_)|OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_)|OccurrenceContent::Stack(_)){return Err(invalid("Choose paint or an isolated group"));}
        let chain:Vec<_>=scene.attached_effects(owner).iter().copied().filter(|h|*h!=id).collect();
        if index>chain.len(){return Err(invalid("Invalid effect position"));}
        let old_stack=scene.stack(id).ok_or(DocumentError::MissingOccurrence(id))?;let stack=scene.stack(owner).ok_or(DocumentError::MissingOccurrence(owner))?;
        let mut destination=self.artwork.stacks.get(stack).unwrap().clone();destination.entries.retain(|h|*h!=id);
        let anchor=if index==0 {owner}else{chain[index-1]};let at=destination.entries.iter().position(|h|*h==anchor).unwrap();destination.entries.insert(at,id);
        let shift=crate::offsets::checked_sub(scene.layer_origin(scene.parent(id)),scene.layer_origin(scene.parent(owner))).ok_or(invalid("A layer offset exceeds the editor's range"))?;
        let mut occurrence=original.shifted(shift)?;occurrence.attachment=Attachment::Effect;
        let mut edits=vec![Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences,id,Some(occurrence))?),Edit::Stack(RecordChange::replace(&self.artwork.stacks,stack,Some(destination))?)];
        if old_stack!=stack {let mut old=self.artwork.stacks.get(old_stack).unwrap().clone();old.entries.retain(|h|*h!=id);edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks,old_stack,Some(old))?));}
        if target.passes_through(){if !isolate{return Err(invalid("Isolate the target group before attaching"));}edits.push(self.group_blend_edit(owner,crate::LayerBlend::Normal)?);}
        self.checked_relationship_edit(Edit::Batch(edits),&[id])
    }
    pub fn reparent_occurrence_edit(&self,id:OccurrenceHandle,parent:Option<OccurrenceHandle>,index:usize)->Result<Edit,DocumentError> {
        let scene=self.scene();scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        let old_stack=scene.stack(id).ok_or(DocumentError::MissingOccurrence(id))?;
        let moving=self.relationship_roots(&[id]);
        if parent.is_some_and(|h|self.layer_subtrees(&moving).contains(&h)){return Err(invalid("A group cannot contain itself"));}
        if let Some(parent)=parent && self.is_locked(parent){return Err(DocumentError::ProtectedOccurrence(parent));}
        for h in self.layer_subtrees(&moving) {if self.is_locked(h){return Err(DocumentError::ProtectedOccurrence(h));}}
        let new_stack=match parent {Some(h)=>match scene.occurrence(h).map(|o|&o.content){Some(OccurrenceContent::Stack(s))=>*s,_=>return Err(invalid("Choose a group"))},None=>self.composition().result};
        let mut destination=self.artwork.stacks.get(new_stack).unwrap().clone();destination.entries.retain(|h|!moving.contains(h));
        if index>destination.entries.len(){return Err(invalid("Invalid layer position"));}
        let original=scene.occurrence(id).unwrap();let adjustment=scene.effect(id).is_some_and(|e|e.program.kind==crate::EffectKind::Adjustment);
        let at=if adjustment{paper_position(scene,&destination.entries,index)}else{content_position(scene,&destination.entries,index)};
        if old_stack==new_stack&&scene.children(parent).get(at..at+moving.len())==Some(moving.as_slice()) {return Ok(Edit::Batch(Vec::new()));}
        let attachment=if !original.is_artwork(){Attachment::None}else if adjustment {
            if let Some(owner)=effect_gap_owner(scene,&destination.entries,at){
                if self.is_locked(owner){return Err(DocumentError::ProtectedOccurrence(owner));}Attachment::Effect
            }else{Attachment::None}
        }else if !original.passes_through()&&clipping_gap(scene,&destination.entries,at){Attachment::Clip}else{Attachment::None};
        destination.entries.splice(at..at,moving.iter().copied());
        let shift=crate::offsets::checked_sub(scene.layer_origin(scene.parent(id)),scene.layer_origin(parent)).ok_or(invalid("A layer offset exceeds the editor's range"))?;
        let mut edits=Vec::new();
        for &h in &moving {
            let mut shifted=self.shifted_occurrence_edits(h,shift)?;
            let mut occurrence=match shifted.pop() {Some(Edit::Occurrence(change))=>change.value.unwrap(),_=>scene.occurrence(h).unwrap().clone()};
            if h==id {occurrence.attachment=attachment;}
            edits.extend(shifted);
            if scene.occurrence(h)!=Some(&occurrence){edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences,h,Some(occurrence))?));}
        }
        if old_stack!=new_stack {let mut old=self.artwork.stacks.get(old_stack).unwrap().clone();old.entries.retain(|h|!moving.contains(h));edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks,old_stack,Some(old))?));}
        if self.artwork.stacks.get(new_stack)!=Some(&destination){edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks,new_stack,Some(destination))?));}
        self.checked_relationship_edit(Edit::Batch(edits),&moving)
    }

    pub fn drop_occurrence_edit(&self,id:OccurrenceHandle,target:OccurrenceHandle,position:OccurrenceDropPosition)->Result<OccurrenceDropPlan,DocumentError> {
        let scene=self.scene();scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;scene.occurrence(target).ok_or(DocumentError::MissingOccurrence(target))?;
        let moving=self.relationship_roots(&[id]);
        if moving.contains(&target){return Ok(OccurrenceDropPlan {edit:Edit::Batch(Vec::new()),target,position});}
        if position==OccurrenceDropPosition::Attach {
            let index=scene.attached_effects(target).iter().filter(|h|**h!=id).count();
            return Ok(OccurrenceDropPlan {edit:self.attach_effect_edit(id,target,index,false)?,target,position});
        }
        let into=position==OccurrenceDropPosition::Into;
        let parent=if into {Some(target)}else{scene.parent(target)};
        let siblings=scene.children(parent);
        let mut index=if into{0}else{siblings.iter().position(|h|*h==target).ok_or(DocumentError::MissingOccurrence(target))?+usize::from(position==OccurrenceDropPosition::Below)};
        if scene.parent(id)==parent {index-=siblings[..index].iter().filter(|h|moving.contains(h)).count();}
        let edit=self.reparent_occurrence_edit(id,parent,index)?;
        if into{return Ok(OccurrenceDropPlan{edit,target,position});}
        let mut candidate=self.without_path_selection();candidate.apply(edit.clone())?;
        let (target,position)=drop_gap(candidate.scene(),&moving)?;
        Ok(OccurrenceDropPlan{edit,target,position})
    }

    pub fn drop_layers_edit(&self, roots: &[OccurrenceHandle], target: OccurrenceHandle, position: OccurrenceDropPosition) -> Result<OccurrenceDropPlan, DocumentError> {
        let position = if position == OccurrenceDropPosition::Below && self.bottom_paper() == Some(target) { OccurrenceDropPosition::Above } else { position };
        let roots = self.layer_roots(&roots.iter().copied().collect());
        if roots.is_empty() { return Err(invalid("Select layers first")); }
        let moving = self.relationship_roots(&roots);
        if self.layer_subtrees(&moving).contains(&target) {
            return Ok(OccurrenceDropPlan { edit: Edit::Batch(Vec::new()), target, position });
        }
        let mut units: Vec<_> = roots.iter().copied().filter(|id|
            !roots.iter().any(|other| other != id && self.relationship_roots(&[*other]).contains(id))).collect();
        if position != OccurrenceDropPosition::Above { units.reverse(); }
        let mut candidate = self.without_path_selection();
        let mut edits = Vec::new();
        for id in units {
            let plan = candidate.drop_occurrence_edit(id, target, position)?;
            candidate.apply(plan.edit.clone())?;
            edits.push(plan.edit);
        }
        let hint=if matches!(position,OccurrenceDropPosition::Above|OccurrenceDropPosition::Below){drop_gap(candidate.scene(),&moving)?}else{(target,position)};
        Ok(OccurrenceDropPlan { edit: Edit::Batch(edits), target: hint.0, position: hint.1 })
    }

    pub fn import_layers_edit(&self, source: &SceneSnapshot, roots: &[OccurrenceHandle], parent: Option<OccurrenceHandle>, index: usize, delta: [i64; 2]) -> Result<(Edit, Vec<OccurrenceHandle>), DocumentError> {
        self.import_layers_edit_with_history(source, roots, parent, index, delta, &[])
    }
    pub fn paste_vector_items_edit(
        &self,
        source: &vector::VectorObject,
        ids: &BTreeSet<vector::ItemId>,
        target: OccurrenceHandle,
        affine: Option<Affine64>,
    ) -> Result<(Edit, BTreeSet<vector::ItemId>), DocumentError> {
        self.paste_vector_items_edit_with_history(source, ids, target, affine, &[])
    }
    pub(crate) fn paste_vector_items_edit_with_history(
        &self,
        source: &vector::VectorObject,
        ids: &BTreeSet<vector::ItemId>,
        target: OccurrenceHandle,
        affine: Option<Affine64>,
        history: &[&Edit],
    ) -> Result<(Edit, BTreeSet<vector::ItemId>), DocumentError> {
        if self.is_locked(target) { return Err(DocumentError::ProtectedOccurrence(target)); }
        let handle = self.scene().vector_handle(target).ok_or(invalid("Choose a vector layer"))?;
        let dest = self.artwork.vectors.get(handle).ok_or(invalid("Missing vector layer"))?;
        if source.same_root(dest) || source.shares_slots(dest) {
            let (fresh, updated) = source.copy_items_into(ids, dest, affine).map_err(invalid)?;
            return Ok((Edit::Vector(RecordChange::replace(&self.artwork.vectors, handle, Some(updated))?), fresh));
        }
        let (staged_ids, staged) = source.copy_items_into(ids, &vector::VectorObject::default(), affine).map_err(invalid)?;
        if staged_ids.is_empty() {
            return Ok((Edit::Vector(RecordChange::replace(&self.artwork.vectors, handle, Some(dest.clone()))?), staged_ids));
        }
        let mut staged_edits = vec![Edit::Vector(RecordChange::insert(&self.artwork.vectors, staged))];
        remap_imported_resources(self, history, &mut staged_edits)?;
        let Edit::Vector(change) = staged_edits.pop().unwrap() else { unreachable!() };
        let (fresh, updated) = change.value.unwrap().copy_items_into(&staged_ids, dest, None).map_err(invalid)?;
        Ok((Edit::Vector(RecordChange::replace(&self.artwork.vectors, handle, Some(updated))?), fresh))
    }
    pub(crate) fn import_layers_edit_with_history(&self, source: &SceneSnapshot, roots: &[OccurrenceHandle], parent: Option<OccurrenceHandle>, index: usize, delta: [i64; 2], history: &[&Edit]) -> Result<(Edit, Vec<OccurrenceHandle>), DocumentError> {
        if roots.is_empty() { return Err(invalid("Select layers first")); }
        let selected: BTreeSet<_> = roots.iter().copied().collect();
        if selected.len() != roots.len() { return Err(invalid("Choose distinct layer roots")); }
        for &id in roots {
            if source.view().position(id).is_none() { return Err(DocumentError::MissingOccurrence(id)); }
            let mut ancestor = source.view().parent(id);
            while let Some(parent) = ancestor {
                if selected.contains(&parent) { return Err(invalid("Choose distinct layer roots")); }
                ancestor = source.view().parent(parent);
            }
        }
        if source.view().composition().color != self.composition().color { return Err(invalid("Layer clipboard color settings differ")); }
        if parent.is_some_and(|h| self.is_locked(h)) { return Err(invalid("The destination group is locked")); }
        let stack = match parent { Some(h) => match self.scene().occurrence(h).map(|o| &o.content) { Some(OccurrenceContent::Stack(stack)) => *stack, _ => return Err(invalid("Choose a destination group")) }, None => self.composition().result };
        let mut entries = self.artwork.stacks.get(stack).ok_or(invalid("Missing destination stack"))?.clone();
        if index > entries.entries.len() { return Err(invalid("Invalid layer position")); }
        let index = paper_position(self.scene(), &entries.entries, index);
        let mut artwork = self.artwork.clone();
        let mut edits = Vec::new();
        let mut copies = BTreeMap::new();
        let mut effects = BTreeMap::new();
        for id in roots { copy_occurrence(&source.artwork, &mut artwork, *id, &mut edits, &mut copies, &mut effects)?; }
        let imported: Vec<_> = roots.iter().map(|h| copies[h]).collect();
        let destination = self.scene().layer_origin(parent);
        for (&original, &copied) in &copies {
            let occurrence = artwork.occurrences.get_mut(copied).unwrap();
            if let Some(target) = source.view().attachment_target(original) && !copies.contains_key(&target) { occurrence.attachment = Attachment::None; }
            if roots.contains(&original) {
                let origin = source.view().layer_origin(source.view().parent(original));
                let shift = crate::offsets::checked_add(origin, delta).and_then(|at| crate::offsets::checked_sub(at, destination)).ok_or(invalid("The layer position exceeds the editor's range"))?;
                *occurrence = occurrence.shifted(shift)?;
                if let OccurrenceContent::Selection(h) = occurrence.content {
                    let saved = artwork.selections.get_mut(h).unwrap();
                    saved.selection = saved.selection.translated(crate::offsets::point(shift));
                }
            }
        }
        for edit in &mut edits {
            match edit {
                Edit::Occurrence(change) => change.value = artwork.occurrences.get(change.handle).cloned(),
                Edit::SavedSelection(change) => change.value = artwork.selections.get(change.handle).cloned(),
                _ => {}
            }
        }
        remap_imported_resources(self, history, &mut edits)?;
        entries.entries.splice(index..index, imported.iter().copied());
        edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks, stack, Some(entries))?));
        for (h, _, output) in self.artwork.outputs.iter() {
            let additions: Vec<_> = source.context.phases.iter().filter_map(|(h, phase)| effects.get(h).map(|copy| (*copy, *phase))).collect();
            if !additions.is_empty() {
                let mut output = output.clone(); Arc::make_mut(&mut output.context.phases).extend(additions);
                edits.push(Edit::Output(RecordChange::replace(&self.artwork.outputs, h, Some(output))?));
            }
        }
        let mut working = self.working.clone();
        working.occurrence = imported.iter().copied().find(|h| artwork.occurrences.get(*h).is_some_and(|o|
            matches!(o.content, OccurrenceContent::Paint(_) | OccurrenceContent::Objects(_) | OccurrenceContent::Vector(_) | OccurrenceContent::Stack(_))))
            .or_else(|| imported.first().copied());
        working.target = working.occurrence.and_then(|h| artwork.occurrences.get(h)).and_then(|o| match o.content { OccurrenceContent::Paint(h) => Some(SourceTarget::Paint(h)), OccurrenceContent::Selection(h) => Some(SourceTarget::Selection(h)), _ => None });
        working.inspect_mask = None;
        working.layer_selection = imported.iter().copied().collect(); working.layer_anchor = working.occurrence;
        edits.push(Edit::Working(working));
        let edit = Edit::Batch(edits);
        let mut candidate = self.clone(); candidate.apply(edit.clone())?;
        for &h in self.scene().order() {
            if candidate.scene().attachment_target(h) != self.scene().attachment_target(h) { return Err(invalid("Paste outside the clipping and effect chain")); }
        }
        for (&original, &copied) in &copies {
            let expected = source.view().attachment_target(original).and_then(|h| copies.get(&h)).copied();
            if candidate.scene().attachment_target(copied) != expected { return Err(invalid("Include the complete clipping and effect chains")); }
        }
        Ok((edit, imported))
    }

    pub fn validate_duplicate_layers(&self, roots: &[OccurrenceHandle]) -> Result<(), DocumentError> {
        if roots.is_empty() { return Err(invalid("Select layers first")); }
        let scene = self.scene();
        for h in self.layer_subtrees(roots) {
            if crate::paper::is_paper_layer(scene,h) { return Err(DocumentError::ProtectedOccurrence(h)); }
        }
        for h in roots {
            scene.occurrence(*h).ok_or(DocumentError::MissingOccurrence(*h))?;
            if scene.stack(*h).is_none() { return Err(DocumentError::MissingOccurrence(*h)); }
            if scene.parent(*h).is_some_and(|parent| self.is_locked(parent)) { return Err(invalid("The destination group is locked")); }
        }
        Ok(())
    }

    pub fn duplicate_layers_edit(&self, roots: &[OccurrenceHandle], context: &EvaluationContext) -> Result<(Edit, Vec<OccurrenceHandle>), DocumentError> {
        self.validate_duplicate_layers(roots)?;
        let scene = self.scene();
        let selected_roots=self.layer_roots(&roots.iter().copied().collect());
        let roots = self.layer_roots(&self.relationship_roots(&selected_roots).into_iter().collect());
        let mut artwork = self.artwork.clone();
        let mut edits = Vec::new();
        let mut copies = BTreeMap::new();
        let mut effects = BTreeMap::new();
        for id in &roots {copy_occurrence(&self.artwork, &mut artwork, *id, &mut edits, &mut copies, &mut effects)?;}
        for (_, _, note) in self.artwork.import_notes.iter() {
            if let Some(&copied_occ) = copies.get(&note.occurrence) {
                let change = insert(
                    &mut artwork.import_notes,
                    super::ImportNoteRecord {
                        occurrence: copied_occ,
                        items: note.items.clone(),
                    },
                )?;
                edits.push(Edit::ImportNote(change));
            }
        }
        let duplicated=selected_roots.iter().map(|id|copies[id]).collect();
        let stacks: BTreeSet<_> = roots.iter().map(|h| scene.stack(*h).unwrap()).collect();
        for h in stacks {
            let mut stack = self.artwork.stacks.get(h).unwrap().clone();
            let members: Vec<_> = roots.iter().copied().filter(|id| scene.stack(*id) == Some(h)).collect();
            let first = members[0];
            let anchor = if scene.occurrence(first).unwrap().attachment.is_clip() { first } else { self.clipping_stack_top(first).unwrap_or(first) };
            let at = stack.entries.iter().position(|id| *id == anchor).unwrap();
            stack.entries.splice(at..at, members.iter().map(|id| copies[id]));
            edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks, h, Some(stack))?));
        }
        for (h, _, output) in self.artwork.outputs.iter() {
            let source = if h == self.artwork.default_output { &context.phases } else { &output.context.phases };
            let additions: Vec<_> = source.iter().filter_map(|(h, phase)| effects.get(h).map(|copy| (*copy, *phase))).collect();
            if !additions.is_empty() {
                let mut output = output.clone(); Arc::make_mut(&mut output.context.phases).extend(additions);
                edits.push(Edit::Output(RecordChange::replace(&self.artwork.outputs, h, Some(output))?));
            }
        }
        let edit = Edit::Batch(edits);
        let mut candidate = self.clone(); candidate.apply(edit.clone())?;
        for &h in scene.order() {
            let Some(target)=scene.attachment_target(h) else{continue;};
            if candidate.scene().attachment_target(h)!=Some(target){return Err(invalid("Include the complete clipping and effect chains"));}
            if let Some(copy)=copies.get(&h) {
                let expected=copies.get(&target).copied().unwrap_or(target);
                if candidate.scene().attachment_target(*copy)!=Some(expected){return Err(invalid("Include the complete clipping and effect chains"));}
            }
        }
        Ok((edit, duplicated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CoverageSnapshot, DocumentNames};
    use std::sync::Arc;

    fn document() -> Document {
        Document::new(PortableId::random(), 16, 16, DocumentNames { paint: "Ink".into(), paper: "Paper".into() })
    }
    fn group(doc: &mut Document, name: &str, offset: [i64; 2]) -> OccurrenceHandle {
        let stack = RecordChange::insert(&doc.artwork.stacks, Stack::default());
        let mut occurrence = Occurrence::new(OccurrenceContent::Stack(stack.handle), name);
        occurrence.offset = offset;
        let occurrence = RecordChange::insert(&doc.artwork.occurrences, occurrence);
        let h = occurrence.handle;
        let root = doc.composition().result;
        let mut entries = doc.artwork.stacks.get(root).unwrap().clone(); entries.entries.insert(0, h);
        doc.apply(Edit::Batch(vec![Edit::Stack(stack), Edit::Occurrence(occurrence), Edit::Stack(RecordChange::replace(&doc.artwork.stacks, root, Some(entries)).unwrap())])).unwrap();
        h
    }
    fn mask(doc: &mut Document, id: OccurrenceHandle, offset: [i64; 2]) -> CoverageHandle {
        let snapshot = CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), [16, 16], offset);
        let source = RecordChange::insert(&doc.artwork.coverage, snapshot.source);
        let mut occurrence = doc.scene().occurrence(id).unwrap().clone(); occurrence.mask = Some(snapshot.use_);
        let h = source.handle;
        doc.apply(Edit::Batch(vec![Edit::Coverage(source), Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, id, Some(occurrence)).unwrap())])).unwrap();
        h
    }

    #[test]
    fn relationship_edits_move_join_release_duplicate_and_delete_atomically() {
        use crate::{operation_test_support as f,LayerBlend};
        let mut doc=f::document([32,32],&["Clip","FX","Base","Lower","Group","Child"]);
        f::effect(&mut doc,"FX","gaussian_blur");f::nest(&mut doc,"Group",&["Child"]);
        let clip=f::id(&doc,"Clip");let fx=f::id(&doc,"FX");let base=f::id(&doc,"Base");let lower=f::id(&doc,"Lower");let group=f::id(&doc,"Group");
        doc.apply(doc.attachment_edit(fx,true,false).unwrap()).unwrap();doc.apply(doc.attachment_edit(clip,true,false).unwrap()).unwrap();
        assert!(doc.group_layers_edit(&[fx],LayerBlend::Normal,"Dangling effect").is_err());
        let before=doc.clone();let undo=doc.apply(doc.reparent_occurrence_edit(base,Some(group),0).unwrap()).unwrap();
        assert_eq!(doc.scene().children(Some(group)),[clip,fx,base,f::id(&doc,"Child")]);assert_eq!(doc.scene().clipping_base(clip),Some(base));doc.apply(undo).unwrap();f::restored(&before,&doc);
        let undo=doc.apply(doc.attachment_edit(base,true,false).unwrap()).unwrap();assert_eq!(doc.scene().clipping_base(clip),Some(lower));assert_eq!(doc.scene().clipping_base(base),Some(lower));doc.apply(undo).unwrap();
        let undo=doc.apply(doc.attachment_edit(fx,false,false).unwrap()).unwrap();assert_eq!(doc.scene().children(None)[0],fx);assert_eq!(doc.scene().clipping_base(clip),Some(base));doc.apply(undo).unwrap();
        let (edit,copies)=doc.duplicate_layers_edit(&[base],&doc.output().context).unwrap();let undo=doc.apply(edit).unwrap();let copied=copies[0];assert_eq!(doc.scene().attached_effects(copied).len(),1);assert_eq!(doc.scene().clipping_base(clip),Some(base));doc.apply(undo).unwrap();
        let undo=doc.apply(doc.delete_layers_edit(&[base]).unwrap()).unwrap();
        assert_eq!(doc.scene().occurrence(fx).unwrap().attachment,Attachment::None);
        assert_eq!(doc.scene().occurrence(clip).unwrap().attachment,Attachment::None);
        doc.apply(undo).unwrap();f::restored(&before,&doc);
        doc.apply(doc.group_blend_edit(group,LayerBlend::Multiply).unwrap()).unwrap();doc.apply(doc.group_blend_edit(group,LayerBlend::PassThrough).unwrap()).unwrap();
        assert!(doc.attach_effect_edit(fx,group,0,false).is_err());let undo=doc.apply(doc.attach_effect_edit(fx,group,0,true).unwrap()).unwrap();assert_eq!(doc.scene().occurrence(group).unwrap().blend,LayerBlend::Normal);assert!(doc.group_blend_edit(group,LayerBlend::PassThrough).is_err());
        doc.apply(undo).unwrap();
    }
    #[test]
    fn drop_plans_distinguish_owner_hits_and_chain_gaps_and_preserve_preview_targets() {
        use crate::{operation_test_support as f,LayerBlend};use OccurrenceDropPosition::*;
        let mut doc=f::document([32,32],&["Top","Curves","Saved","Blur","Shade","Base","Outside","Group","Child"]);
        f::effect(&mut doc,"Curves","exposure");f::effect(&mut doc,"Blur","gaussian_blur");f::saved(&mut doc,"Saved",crate::Selection::empty());f::nest(&mut doc,"Group",&["Child"]);
        let h=|name|f::id(&doc,name);let top=h("Top");let curves=h("Curves");let blur=h("Blur");let shade=h("Shade");let base=h("Base");let outside=h("Outside");let saved=h("Saved");let group=h("Group");
        for id in [blur,curves,shade,top]{doc.apply(doc.attachment_edit(id,true,false).unwrap()).unwrap();}
        assert_eq!(doc.attachment_candidate(curves),Some(shade));assert_eq!(doc.attachment_candidate(saved),None);
        let original=doc.clone();
        let plan=doc.drop_occurrence_edit(curves,blur,Below).unwrap();assert_eq!(plan.target,shade);assert_eq!(plan.position,Above);
        let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().attached_effects(shade),[curves,blur]);assert_eq!(doc.scene().effect_owner(blur),Some(shade));doc.apply(undo).unwrap();f::restored(&original,&doc);
        let plan=doc.drop_occurrence_edit(blur,outside,Attach).unwrap();assert_eq!((plan.target,plan.position),(outside,Attach));let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().effect_owner(blur),Some(outside));doc.apply(undo).unwrap();
        let plan=doc.drop_occurrence_edit(blur,outside,Below).unwrap();let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().effect_owner(blur),None);assert_eq!(doc.scene().clipping_base(top),Some(base));doc.apply(undo).unwrap();
        let plan=doc.drop_occurrence_edit(shade,group,Into).unwrap();let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().parent(shade),Some(group));assert_eq!(doc.scene().effect_owner(curves),Some(shade));assert_eq!(doc.scene().clipping_base(top),Some(base));doc.apply(undo).unwrap();
        let plan=doc.drop_occurrence_edit(base,group,Into).unwrap();let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().parent(top),Some(group));assert_eq!(doc.scene().clipping_base(top),Some(base));assert_eq!(doc.scene().effect_owner(blur),Some(shade));doc.apply(undo).unwrap();
        doc.apply(doc.group_blend_edit(group,LayerBlend::PassThrough).unwrap()).unwrap();assert_eq!(doc.attachment_candidate(outside),Some(group));assert!(doc.drop_occurrence_edit(blur,group,Attach).is_err());
        let plan=doc.drop_occurrence_edit(blur,group,Into).unwrap();let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().parent(blur),Some(group));doc.apply(undo).unwrap();
        doc.artwork.occurrences.get_mut(outside).unwrap().locked=true;assert!(doc.drop_occurrence_edit(blur,outside,Attach).is_err());
    }
    #[test]
    fn drop_gaps_join_only_inside_surviving_relationships() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        let mut original=f::document([32,32],&["Top A","FX A","Member A","Base A","Top B","FX B","Base B","Saved","Paint","Effect","Group","Group top","Group FX","Group base"]);
        for name in ["FX A","FX B","Effect","Group FX"]{f::effect(&mut original,name,"motion_blur");}
        f::saved(&mut original,"Saved",crate::Selection::empty());f::nest(&mut original,"Group",&["Group top","Group FX","Group base"]);
        for name in ["FX A","FX B","Group FX","Member A","Top A","Top B","Group top"]{let h=f::id(&original,name);original.apply(original.attachment_edit(h,true,false).unwrap()).unwrap();}
        for (source,target,position,attachment,owner) in [
            ("Paint","Top A",Above,Attachment::None,None),
            ("Effect","Top A",Above,Attachment::None,None),
            ("Paint","Top B",Above,Attachment::None,None),
            ("Paint","Base A",Below,Attachment::None,None),
            ("Effect","Top B",Above,Attachment::None,None),
            ("Paint","FX B",Above,Attachment::Clip,Some("Base B")),
            ("Paint","Member A",Above,Attachment::Clip,Some("Base A")),
            ("Paint","Base A",Above,Attachment::Clip,Some("Base A")),
            ("Effect","FX A",Below,Attachment::Effect,Some("Member A")),
            ("Effect","Member A",Above,Attachment::Effect,Some("Member A")),
            ("Paint","Group",Into,Attachment::None,None),
            ("Effect","Group",Into,Attachment::None,None),
            ("Top A","FX A",Above,Attachment::Clip,Some("Base A")),
            ("Effect","FX B",Above,Attachment::Effect,Some("Base B")),
            ("FX A","Member A",Above,Attachment::Effect,Some("Member A")),
            ("Effect","Base B",Attach,Attachment::Effect,Some("Base B")),
        ] {
            let mut doc=original.clone();let source=f::id(&doc,source);let target=f::id(&doc,target);let expected=owner.map(|name|f::id(&doc,name));
            let plan=doc.drop_occurrence_edit(source,target,position);
            let undo=doc.apply(plan.unwrap().edit).unwrap();
            assert_eq!(doc.scene().occurrence(source).unwrap().attachment,attachment);
            assert_eq!(doc.scene().attachment_target(source),expected);
            doc.apply(undo).unwrap();f::restored(&original,&doc);
        }
        for (target,attachment) in [("Top A",Attachment::None),("FX A",Attachment::Clip),("Base A",Attachment::Clip),("Top B",Attachment::None),("FX B",Attachment::Clip),("Saved",Attachment::None)] {
            let at=original.scene().children(None).iter().position(|h|*h==f::id(&original,target)).unwrap();
            assert_eq!(original.content_insertion(None,at).1,attachment,"{target}");
        }
        let effect=f::id(&original,"Effect");let saved=f::id(&original,"Saved");let top=f::id(&original,"Top A");
        original.apply(original.drop_occurrence_edit(saved,top,Above).unwrap().edit).unwrap();
        original.apply(original.drop_occurrence_edit(effect,saved,Above).unwrap().edit).unwrap();
        assert_eq!(&original.scene().children(None)[..2],&[effect,saved]);assert_eq!(original.scene().effect_owner(effect),None);
    }

    #[test]
    fn effect_outer_edges_detach_while_internal_gaps_reorder_and_respect_owner_locks() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        let mut doc=f::document([32,32],&["Saved","Upper FX","Lower FX","Owner","Free FX"]);
        f::saved(&mut doc,"Saved",crate::Selection::empty());let saved=f::id(&doc,"Saved");
        for name in ["Upper FX","Lower FX","Free FX"]{f::effect(&mut doc,name,"motion_blur");}
        let upper=f::id(&doc,"Upper FX");let lower=f::id(&doc,"Lower FX");let owner=f::id(&doc,"Owner");let free=f::id(&doc,"Free FX");
        for h in [lower,upper]{doc.apply(doc.attachment_edit(h,true,false).unwrap()).unwrap();}
        let undo=doc.apply(doc.drop_occurrence_edit(free,saved,Above).unwrap().edit).unwrap();
        assert_eq!(&doc.scene().children(None)[..2],&[free,saved]);assert_eq!(doc.scene().effect_owner(free),None);doc.apply(undo).unwrap();
        for source in [free,lower] {
            let undo=doc.apply(doc.drop_occurrence_edit(source,upper,Above).unwrap().edit).unwrap();
            assert_eq!(doc.scene().effect_owner(source),None);assert_eq!(doc.scene().effect_owner(upper),Some(owner));doc.apply(undo).unwrap();
        }
        let undo=doc.apply(doc.drop_occurrence_edit(upper,lower,Below).unwrap().edit).unwrap();assert_eq!(doc.scene().attached_effects(owner),[upper,lower]);doc.apply(undo).unwrap();
        let undo=doc.apply(doc.drop_occurrence_edit(free,owner,Below).unwrap().edit).unwrap();assert_eq!(doc.scene().effect_owner(free),None);doc.apply(undo).unwrap();
        doc.artwork.occurrences.get_mut(owner).unwrap().locked=true;
        assert!(doc.drop_occurrence_edit(free,lower,Above).is_err());assert!(doc.reparent_occurrence_edit(free,None,2).is_err());
        assert!(doc.drop_occurrence_edit(free,upper,Above).is_ok());
    }

    #[test]
    fn clipping_filter_gaps_resolve_adjacent_owners_and_keep_selection_boundaries() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        let mut original=f::document([32,32],&["Top","Saved","Member","Group","Child","Fill","Base","Free","Other"]);
        f::saved(&mut original,"Saved",crate::Selection::empty());f::nest(&mut original,"Group",&["Child"]);
        f::effect(&mut original,"Fill","solid_color");f::effect(&mut original,"Free","exposure");
        for name in ["Fill","Group","Member","Top"] {let h=f::id(&original,name);original.apply(original.attachment_edit(h,true,false).unwrap()).unwrap();}
        let free=f::id(&original,"Free");let base=f::id(&original,"Base");
        for hidden in [false,true] {
            for (target,position,owner) in [("Member",Above,"Member"),("Saved",Below,"Member"),("Member",Below,"Group"),("Group",Above,"Group"),("Fill",Below,"Base"),("Base",Above,"Base")] {
                let mut doc=original.clone();let owner=f::id(&doc,owner);doc.artwork.occurrences.get_mut(owner).unwrap().visible= !hidden;
                let before=doc.clone();let plan=doc.drop_occurrence_edit(free,f::id(&doc,target),position).unwrap();
                let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().effect_owner(free),Some(owner));
                for name in ["Top","Member","Group","Fill"] {assert_eq!(doc.scene().clipping_base(f::id(&doc,name)),Some(base));}
                let attached=doc.clone();let redo=doc.apply(undo).unwrap();f::restored(&before,&doc);doc.apply(redo).unwrap();f::restored(&attached,&doc);
                let reopened=f::roundtrip(&doc);assert_eq!(reopened.scene().effect_owner(f::id(&reopened,"Free")),Some(f::id(&reopened,&doc.scene().occurrence(owner).unwrap().name)));
            }
        }
        for (target,position) in [("Saved",Above),("Top",Below),("Fill",Above),("Group",Below)] {
            assert!(original.drop_occurrence_edit(free,f::id(&original,target),position).is_err(),"{target} {position:?}");
        }
        for (target,position) in [("Top",Above),("Base",Below),("Group",Into)] {
            let mut doc=original.clone();doc.apply(doc.drop_occurrence_edit(free,f::id(&doc,target),position).unwrap().edit).unwrap();assert_eq!(doc.scene().effect_owner(free),None);
        }
        let group=f::id(&original,"Group");assert!(original.drop_occurrence_edit(free,f::id(&original,"Fill"),Attach).is_err());
        assert!(original.group_blend_edit(group,crate::LayerBlend::PassThrough).is_err());
        let saved=f::id(&original,"Saved");let member=f::id(&original,"Member");
        original.apply(original.drop_occurrence_edit(free,member,Attach).unwrap().edit).unwrap();
        assert_eq!(original.scene().effect_owner(free),Some(member));assert_eq!(original.scene().position(saved).unwrap()+1,original.scene().position(free).unwrap());
    }

    #[test]
    fn filter_gap_noops_preserve_topmost_and_ordinary_owner_attachments() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        for clipped in [false,true] {
            let mut doc=f::document([32,32],&["FX","Owner","Base"]);f::effect(&mut doc,"FX","exposure");
            let fx=f::id(&doc,"FX");let owner=f::id(&doc,"Owner");
            if clipped {doc.apply(doc.attachment_edit(owner,true,false).unwrap()).unwrap();}
            doc.apply(doc.attachment_edit(fx,true,false).unwrap()).unwrap();let before=doc.clone();
            doc.apply(doc.drop_occurrence_edit(fx,owner,Above).unwrap().edit).unwrap();f::restored(&before,&doc);
            assert_eq!(doc.artwork,before.artwork);
        }
    }

    #[test]
    fn multi_filter_gaps_keep_order_and_anchor_feedback_outside_the_moving_rows() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        let mut original=f::document([32,32],&["Top","Existing","Owner","Base","A","Unselected","B"]);
        for name in ["Existing","A","B"] {f::effect(&mut original,name,"exposure");}
        for name in ["Existing","Owner","Top"] {original.apply(original.attachment_edit(f::id(&original,name),true,false).unwrap()).unwrap();}
        let owner=f::id(&original,"Owner");let a=f::id(&original,"A");let b=f::id(&original,"B");let existing=f::id(&original,"Existing");
        for (target,position) in [(existing,Below),(owner,Above)] {
            let mut doc=original.clone();let plan=doc.drop_layers_edit(&[b,a],target,position).unwrap();
            assert_eq!((plan.target,plan.position),(owner,Above));
            let undo=doc.apply(plan.edit).unwrap();assert_eq!(doc.scene().attached_effects(owner),[b,a,existing]);
            assert_eq!(f::names(&doc),["Top","Existing","A","B","Owner","Base","Unselected","Paper"]);
            doc.apply(undo).unwrap();f::restored(&original,&doc);
        }
        let mut doc=original.clone();doc.artwork.occurrences.get_mut(b).unwrap().locked=true;let before=doc.clone();
        assert!(doc.drop_layers_edit(&[a,b],owner,Above).is_err());assert_eq!(doc,before);
    }

    #[test]
    fn structural_filter_edits_protect_current_and_destination_owner_locks() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        let mut original=f::document([32,32],&["Top","A","B","Owner","Base","Free","Other"]);
        for name in ["A","B","Free"] {f::effect(&mut original,name,"exposure");}
        for name in ["B","A","Owner","Top"] {original.apply(original.attachment_edit(f::id(&original,name),true,false).unwrap()).unwrap();}
        let a=f::id(&original,"A");let b=f::id(&original,"B");let owner=f::id(&original,"Owner");let free=f::id(&original,"Free");let other=f::id(&original,"Other");
        original.artwork.occurrences.get_mut(owner).unwrap().locked=true;
        for (source,target,position) in [(a,other,Attach),(a,b,Below),(a,other,Above),(free,owner,Above),(free,a,Above),(free,owner,Attach)] {
            assert!(matches!(original.drop_occurrence_edit(source,target,position),Err(DocumentError::ProtectedOccurrence(h)) if h==owner));
        }
        assert!(original.attachment_edit(a,false,false).is_err());
        original.artwork.occurrences.get_mut(owner).unwrap().locked=false;
        original.artwork.occurrences.get_mut(owner).unwrap().alpha_locked=true;
        assert!(original.drop_occurrence_edit(free,owner,Above).is_ok());
        let base=f::id(&original,"Base");original.artwork.occurrences.get_mut(base).unwrap().locked=true;
        assert!(original.drop_occurrence_edit(free,owner,Above).is_ok());
    }

    #[test]
    fn masked_filter_transfer_preserves_world_placement_and_protects_both_groups() {
        use crate::operation_test_support as f;use OccurrenceDropPosition::*;
        for linked in [false,true] {
            let mut doc=f::document([32,32],&["From","FX","Old owner","To","Top","Member","Base"]);
            f::effect(&mut doc,"FX","exposure");f::nest(&mut doc,"From",&["FX","Old owner"]);f::nest(&mut doc,"To",&["Top","Member","Base"]);
            let fx=f::id(&doc,"FX");let from=f::id(&doc,"From");let to=f::id(&doc,"To");let member=f::id(&doc,"Member");
            for name in ["FX","Member","Top"] {doc.apply(doc.attachment_edit(f::id(&doc,name),true,false).unwrap()).unwrap();}
            for (id,offset) in [(from,[40,60]),(to,[-11,23])] {doc.artwork.occurrences.get_mut(id).unwrap().offset=offset;}
            let coverage=mask(&mut doc,fx,[19,23]);doc.artwork.occurrences.get_mut(fx).unwrap().mask.as_mut().unwrap().linked=linked;
            let before=doc.clone();let origin=doc.scene().target_origin(SourceTarget::Coverage(coverage));assert_eq!(origin,[59,83]);
            let undo=doc.apply(doc.drop_occurrence_edit(fx,member,Above).unwrap().edit).unwrap();
            assert_eq!(doc.scene().effect_owner(fx),Some(member));assert_eq!(doc.scene().parent(fx),Some(to));
            assert_eq!(doc.scene().occurrence(fx).unwrap().offset,[0,0]);assert_eq!(doc.scene().target_origin(SourceTarget::Coverage(coverage)),origin);
            assert_eq!(doc.scene().occurrence(fx).unwrap().mask.as_ref().unwrap().offset,[70,60]);
            let attached=doc.clone();let redo=doc.apply(undo).unwrap();f::restored(&before,&doc);doc.apply(redo).unwrap();f::restored(&attached,&doc);
            let reopened=f::roundtrip(&doc);let restored=f::id(&reopened,"FX");let restored_mask=reopened.scene().mask(restored).unwrap().0.source;
            assert_eq!(reopened.scene().target_origin(SourceTarget::Coverage(restored_mask)),origin);
            for locked in [from,to] {let mut doc=before.clone();doc.artwork.occurrences.get_mut(locked).unwrap().locked=true;assert!(doc.drop_occurrence_edit(fx,member,Above).is_err());}
        }
    }

    #[test]
    fn multi_row_drops_keep_order_and_protect_nested_locks() {
        use crate::operation_test_support as f;
        use OccurrenceDropPosition::*;
        let mut doc = f::document([32; 2], &["First", "Gap", "Second", "Group", "Child"]);
        f::nest(&mut doc, "Group", &["Child"]);
        let first = f::id(&doc, "First"); let second = f::id(&doc, "Second");
        let group = f::id(&doc, "Group"); let child = f::id(&doc, "Child");
        let before = doc.clone();
        for position in [Above, Below, Into] {
            let undo = doc.apply(doc.drop_layers_edit(&[first, second], group, position).unwrap().edit).unwrap();
            let order = if position == Into { doc.scene().children(Some(group)) } else { doc.scene().children(None) };
            assert_eq!(order.iter().position(|h| *h == second), order.iter().position(|h| *h == first).map(|at| at + 1));
            doc.apply(undo).unwrap(); f::restored(&before, &doc);
        }
        f::nest(&mut doc, "First", &["Group"]);
        doc.artwork.occurrences.get_mut(child).unwrap().locked = true;
        assert!(doc.drop_layers_edit(&[first, second], f::id(&doc, "Gap"), Below).is_err());
        assert!(doc.ungroup_layer_edit(first).is_err());
        assert!(!doc.can_delete_layers(&[first]));
    }
    #[test]
    fn saved_selections_stay_above_contiguous_effect_chains_and_undo_atomically() {
        use crate::operation_test_support as f;
        let mut doc=f::document([32,32],&["Curves","Saved","Blur","Shade","Base"]);
        f::effect(&mut doc,"Curves","exposure");f::effect(&mut doc,"Blur","gaussian_blur");f::saved(&mut doc,"Saved",crate::Selection::empty());
        let curves=f::id(&doc,"Curves");let blur=f::id(&doc,"Blur");let shade=f::id(&doc,"Shade");let base=f::id(&doc,"Base");let saved=f::id(&doc,"Saved");
        for id in [shade,blur]{doc.apply(doc.attachment_edit(id,true,false).unwrap()).unwrap();}
        let original=doc.clone();let undo=doc.apply(doc.attachment_edit(curves,true,false).unwrap()).unwrap();
        assert_eq!(&doc.scene().children(None)[..5],&[saved,curves,blur,shade,base]);assert_eq!(doc.scene().occurrence(saved),original.scene().occurrence(saved));
        assert_eq!(doc.artwork.selections,original.artwork.selections);assert_eq!(doc.scene().attached_effects(shade),[blur,curves]);assert_eq!(doc.scene().clipping_base(shade),Some(base));
        let normalized=doc.clone();doc.apply(undo).unwrap();f::restored(&original,&doc);doc=normalized;
        let undo=doc.apply(doc.reparent_occurrence_edit(saved,None,3).unwrap()).unwrap();assert_eq!(&doc.scene().children(None)[..5],&[curves,blur,shade,saved,base]);doc.apply(undo).unwrap();
        doc.apply(doc.reparent_occurrence_edit(saved,None,3).unwrap()).unwrap();let below=doc.clone();let undo=doc.apply(doc.reparent_occurrence_edit(saved,None,2).unwrap()).unwrap();
        assert_eq!(&doc.scene().children(None)[..5],&[saved,curves,blur,shade,base]);assert_eq!(doc.scene().occurrence(saved).unwrap().attachment,Attachment::None);assert_eq!(doc.scene().attached_effects(shade),[blur,curves]);
        let reopened=f::roundtrip(&doc);assert_eq!(f::names(&reopened),f::names(&doc));doc.apply(undo).unwrap();f::restored(&below,&doc);
        let mut invalid=doc.artwork.clone();let entries=&mut invalid.stacks.get_mut(doc.composition().result).unwrap().entries;entries.retain(|h|*h!=saved);entries.insert(1,saved);assert!(SceneIndex::build(&invalid).is_err());
    }
    #[test]
    fn imported_layers_keep_nested_sources_masks_positions_phases_and_atomic_undo() {
        use crate::operation_test_support as f;
        let mut source = f::document([32, 32], &["Outer", "Group", "FX", "Paint", "Saved", "Other"]);
        f::effect(&mut source, "FX", "gaussian_blur");
        f::saved(&mut source, "Saved", crate::Selection::polygon(crate::Rect::from_extent([4, 5]).corners().to_vec()).unwrap());
        f::nest(&mut source, "Group", &["FX", "Paint", "Saved"]);
        f::nest(&mut source, "Outer", &["Group"]);
        let outer = f::id(&source, "Outer"); let source_group = f::id(&source, "Group");
        let paint = f::id(&source, "Paint"); let fx = f::id(&source, "FX");
        source.artwork.occurrences.get_mut(outer).unwrap().offset = [71, -13];
        source.artwork.occurrences.get_mut(source_group).unwrap().offset = [9, 11];
        source.artwork.occurrences.get_mut(paint).unwrap().opacity = 0.375;
        source.artwork.occurrences.get_mut(paint).unwrap().blend = crate::LayerBlend::Multiply;
        let original = crate::color::source::rgba8_source([16, 16], |_, _| [17, 29, 47, 255]);
        let SourceTarget::Paint(p) = source.scene().source_target(paint).unwrap() else { unreachable!() };
        source.artwork.paint.get_mut(p).unwrap().base = Some(PaintBase::new(original.clone().into()));
        mask(&mut source, paint, [7, 5]);
        source.artwork.occurrences.get_mut(paint).unwrap().mask.as_mut().unwrap().linked = false;
        source.apply(source.attachment_edit(fx, true, false).unwrap()).unwrap();
        let mut snapshot = (*source.snapshot()).clone();
        let effect = source.scene().effect_handle(fx).unwrap();
        Arc::make_mut(&mut snapshot.context.phases).push((effect, 2.75));
        let mut destination = document(); let parent = group(&mut destination, "Destination", [-30, 50]);
        let before = destination.clone();
        let (edit, roots) = destination.import_layers_edit(&snapshot, &[source_group], Some(parent), 0, [12, -5]).unwrap();
        let undo = destination.apply(edit).unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(destination.layer_offset(roots[0]), [92, -7]);
        let children = destination.scene().children(Some(roots[0]));
        assert_eq!(children.len(), 3);
        let copied_paint = children[1]; let copied = destination.scene().occurrence(copied_paint).unwrap();
        assert_eq!((copied.opacity, copied.blend), (0.375, crate::LayerBlend::Multiply));
        assert_eq!(destination.scene().effect_owner(children[0]), Some(copied_paint));
        let copied_fx = destination.scene().effect_handle(children[0]).unwrap();
        assert!(destination.output().context.phases.contains(&(copied_fx, 2.75)));
        let SourceTarget::Paint(copied_source) = destination.scene().source_target(copied_paint).unwrap() else { unreachable!() };
        assert!(Arc::ptr_eq(destination.artwork.paint.get(copied_source).unwrap().base.as_ref().unwrap().image.storage(), &original));
        let source_mask = source.scene().mask(paint).unwrap().0.source;
        let copied_mask = destination.scene().mask(copied_paint).unwrap().0.source;
        assert_ne!(source.artwork.coverage.id(source_mask), destination.artwork.coverage.id(copied_mask));
        assert_eq!(destination.target_offset(SourceTarget::Coverage(copied_mask)), [99, -2]);
        assert!(destination.scene().order().iter().all(|h| destination.scene().occurrence(*h).unwrap().name.as_ref() != "Other"));
        destination.validate(Default::default()).unwrap();
        f::roundtrip(&destination);
        let redo = destination.apply(undo).unwrap(); f::restored(&before, &destination);
        destination.apply(redo).unwrap();
        assert_eq!(destination.scene().children(Some(parent)), roots);
        let (edit, copied) = destination.import_layers_edit(&snapshot, &[fx, paint], None, 0, [0; 2]).unwrap();
        destination.apply(edit).unwrap();
        assert_eq!(destination.working.occurrence, Some(copied[1]), "an attached effect does not take painting focus");
    }

    #[test]
    fn imported_layers_do_not_retarget_destination_clipping_and_detach_absent_sources() {
        use crate::operation_test_support as f;
        let mut source = f::document([16, 16], &["Clip", "Base"]);
        let clip = f::id(&source, "Clip"); source.apply(source.attachment_edit(clip, true, false).unwrap()).unwrap();
        let mut destination = source.clone();
        assert!(destination.import_layers_edit(&source.snapshot(), &[clip], None, 1, [0; 2]).is_err());
        let (edit, imported) = destination.import_layers_edit(&source.snapshot(), &[clip], None, 0, [0; 2]).unwrap();
        destination.apply(edit).unwrap();
        assert_eq!(destination.scene().attachment_target(imported[0]), None);
        assert_eq!(destination.scene().attachment_target(clip), Some(f::id(&source, "Base")));
        let snapshot = source.snapshot();
        source.artwork.compositions.get_mut(source.artwork.root).unwrap().color.depth = crate::color::SampleDepth::U16;
        assert!(source.import_layers_edit(&snapshot, &[clip], None, 0, [0; 2]).is_err());
    }

    #[test]
    fn imported_layers_reuse_destination_tile_and_image_owners() {
        use crate::{
            authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Record, Slot, Style, Subpath, VectorObject},
            raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey},
        };
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let encoded_paint = TileBlob::encode(descriptor, &vec![41; 256 * 256 * 4]).unwrap().memory_compressed().unwrap().unwrap();
        let mask_descriptor = RasterPlane::Mask.descriptor(Default::default());
        let encoded_mask = TileBlob::encode(mask_descriptor, &vec![83; 256 * 256]).unwrap().memory_compressed().unwrap().unwrap();
        let tile_id = PortableId::random();
        let mask_tile_id = PortableId::random();
        let base_tile_id = PortableId::random();
        let image_id = PortableId::random();
        let make_image = || {
            let mut source = (*crate::color::source::rgba8_source([16, 16], |_, _| [17, 29, 47, 255])).clone();
            let raw = source.tiles.values().next().unwrap().memory_compressed().unwrap().unwrap();
            let d = source.tiles.values().next().unwrap().descriptor;
            let blob = Arc::new(TileBlob::from_verified_resource(base_tile_id, d, raw.to_vec().into()).unwrap());
            source.tiles.insert([0, 0], blob);
            Image::with_id(image_id, Arc::new(source))
        };
        let build_doc = || {
            let mut doc = document();
            let paint_occ = doc.working.occurrence.unwrap();
            let paint_target = doc.working.target.unwrap();
            let tile = TileBlob::from_verified_resource(tile_id, descriptor, encoded_paint.to_vec().into()).unwrap();
            let data = RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(tile))].into(), watercolor: None };
            doc.apply(Edit::SetRaster { target: paint_target, revision: RasterRevision::backed(data) }).unwrap();
            let SourceTarget::Paint(p) = paint_target else { unreachable!() };
            let image = make_image();
            doc.artwork.paint.get_mut(p).unwrap().base = Some(PaintBase::new(image.clone()));
            let mask_cov = mask(&mut doc, paint_occ, [0, 0]);
            let mask_tile = TileBlob::from_verified_resource(mask_tile_id, mask_descriptor, encoded_mask.to_vec().into()).unwrap();
            let mask_data = RasterData { tiles: [(TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] }, RasterTile::backed(mask_tile))].into(), watercolor: None };
            doc.apply(Edit::SetRaster { target: SourceTarget::Coverage(mask_cov), revision: RasterRevision::backed(mask_data) }).unwrap();
            let (obj_occ, obj_edit) = doc.create_object_layer_edit("Photo", ImageObject::new(image.clone()), None, 0).unwrap();
            doc.apply(obj_edit).unwrap();
            let path = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([10., 10.])], false)]).unwrap()), Arc::new(Style::default()));
            let vector = VectorObject::with_slots(VectorObject::from_records(vec![Record::Path(path)]).chunks().to_vec(), Arc::from([Slot::Image(image.clone())]));
            let (vec_occ, vec_edit) = doc.create_vector_layer_edit("Vector", vector, None, 0).unwrap();
            doc.apply(vec_edit).unwrap();
            (doc, paint_occ, obj_occ, vec_occ)
        };
        let (src, src_paint, src_obj, src_vec) = build_doc();
        let (mut dst, dst_paint, dst_obj, dst_vec) = build_doc();
        let dst_paint_tile = dst.target_raster(dst.scene().source_target(dst_paint).unwrap()).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        let dst_mask_tile = dst.target_raster(SourceTarget::Coverage(dst.scene().mask(dst_paint).unwrap().0.source)).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        let dst_image = dst.artwork.objects.get(match dst.scene().occurrence(dst_obj).unwrap().content { OccurrenceContent::Objects(h) => h, _ => unreachable!() }).unwrap().image.clone();
        let (edit, imported) = dst.import_layers_edit(&src.snapshot(), &[src_vec, src_obj, src_paint], None, 0, [0, 0]).unwrap();
        dst.apply(edit).unwrap();
        let (imp_vec, imp_obj, imp_paint) = (imported[0], imported[1], imported[2]);
        let pasted_paint_tile = dst.target_raster(dst.scene().source_target(imp_paint).unwrap()).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        let pasted_mask_tile = dst.target_raster(SourceTarget::Coverage(dst.scene().mask(imp_paint).unwrap().0.source)).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        let SourceTarget::Paint(imp_p) = dst.scene().source_target(imp_paint).unwrap() else { unreachable!() };
        let pasted_base_image = &dst.artwork.paint.get(imp_p).unwrap().base.as_ref().unwrap().image;
        let pasted_obj_image = &dst.artwork.objects.get(match dst.scene().occurrence(imp_obj).unwrap().content { OccurrenceContent::Objects(h) => h, _ => unreachable!() }).unwrap().image;
        let pasted_vec = dst.artwork.vectors.get(match dst.scene().occurrence(imp_vec).unwrap().content { OccurrenceContent::Vector(h) => h, _ => unreachable!() }).unwrap();
        let [Slot::Image(pasted_vec_image)] = &pasted_vec.slots()[..] else { unreachable!() };
        let _ = dst_vec;
        assert!(Arc::ptr_eq(&dst_paint_tile, &pasted_paint_tile));
        assert!(Arc::ptr_eq(&dst_mask_tile, &pasted_mask_tile));
        assert!(dst_image.same_owner(pasted_base_image));
        assert!(dst_image.same_owner(pasted_obj_image));
        assert!(dst_image.same_owner(pasted_vec_image));

        let mut forged = document();
        let forged_tile = TileBlob::from_verified_resource(tile_id, descriptor, TileBlob::encode(descriptor, &vec![99; 256 * 256 * 4]).unwrap().memory_compressed().unwrap().unwrap()).unwrap();
        let forged_data = RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(forged_tile))].into(), watercolor: None };
        let forged_target = forged.working.target.unwrap();
        let forged_occ = forged.working.occurrence.unwrap();
        forged.apply(Edit::SetRaster { target: forged_target, revision: RasterRevision::backed(forged_data) }).unwrap();
        let (forged_edit, forged_imported) = dst.import_layers_edit(&forged.snapshot(), &[forged_occ], None, 0, [0, 0]).unwrap();
        dst.apply(forged_edit).unwrap();
        let remapped_tile = dst.target_raster(dst.scene().source_target(forged_imported[0]).unwrap()).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        assert_ne!(remapped_tile.resource_id(), tile_id);
        let still_dst_tile = dst.target_raster(dst.scene().source_target(dst_paint).unwrap()).unwrap().wait_data().unwrap().tiles.values().next().unwrap().try_backing().unwrap().unwrap();
        assert_eq!(still_dst_tile.resource_id(), tile_id);

        let (dup_edit, dup_occ) = forged.duplicate_layers_edit(&[forged_occ], &forged.output().context).unwrap();
        forged.apply(dup_edit).unwrap();
        let SourceTarget::Paint(dup_p) = forged.scene().source_target(dup_occ[0]).unwrap() else { unreachable!() };
        let clash_tile = TileBlob::from_verified_resource(tile_id, descriptor, TileBlob::encode(descriptor, &vec![77; 256 * 256 * 4]).unwrap().memory_compressed().unwrap().unwrap()).unwrap();
        let clash_data = RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(clash_tile))].into(), watercolor: None };
        forged.artwork.paint.get_mut(dup_p).unwrap().raster = RasterRevision::backed(clash_data);
        assert!(dst.import_layers_edit(&forged.snapshot(), &[forged_occ, dup_occ[0]], None, 0, [0, 0]).is_err());
    }

    #[test]
    fn duplicates_share_immutable_resources_but_own_edits_and_restore_exact_handles() {
        let mut doc = document();
        let id = doc.scene().order()[0];
        let original = crate::color::source::rgba8_source([16, 16], |_, _| [40, 80, 120, 255]);
        let OccurrenceContent::Paint(paint) = doc.scene().occurrence(id).unwrap().content else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(original.clone().into()));
        doc.artwork.occurrences.get_mut(id).unwrap().reference = true;
        let coverage = mask(&mut doc, id, [3, 4]);
        let unplaced = doc.artwork.paint.insert(PortableId::random(), doc.artwork.paint.get(paint).unwrap().clone()).unwrap();
        let note_id = PortableId::random();
        Arc::make_mut(&mut doc.artwork.extensions).records.insert(note_id, serde_json::json!({"id":note_id,"type":"test.note/1","ancillary":true,"copy_safe":true,"data":{"owner":{"ref":doc.artwork.occurrences.id(id).unwrap()}}}));
        let retained = doc.artwork.extensions.clone();
        let (edit, copies) = doc.duplicate_layers_edit(&[id], &doc.output().context).unwrap();
        let copied = copies[0];
        let inverse = doc.apply(edit).unwrap();
        let copied_id = doc.artwork.occurrences.id(copied).unwrap();
        let OccurrenceContent::Paint(copied_paint) = doc.scene().occurrence(copied).unwrap().content else { unreachable!() };
        let copied_mask = doc.scene().mask(copied).unwrap().0.source;
        assert_ne!(paint, copied_paint);
        assert_ne!(doc.artwork.paint.id(paint), doc.artwork.paint.id(copied_paint));
        assert_ne!(coverage, copied_mask);
        assert_ne!(doc.artwork.coverage.id(coverage), doc.artwork.coverage.id(copied_mask));
        assert!(doc.scene().occurrence(copied).unwrap().reference);
        assert!(Arc::ptr_eq(doc.artwork.paint.get(copied_paint).unwrap().base.as_ref().unwrap().image.storage(), &original));
        let tile = original.tiles.values().next().unwrap();
        assert_eq!(doc.artwork.paint.get(copied_paint).unwrap().base.as_ref().unwrap().image.storage().tiles.values().next().unwrap().resource_id(), tile.resource_id());
        assert!(doc.artwork.paint.get(unplaced).is_some());
        assert_eq!(doc.artwork.extensions, retained);
        let mut copy = doc.artwork.paint.get(copied_paint).unwrap().clone(); copy.base = None;
        let edit = Edit::Paint(RecordChange::replace(&doc.artwork.paint, copied_paint, Some(copy)).unwrap());
        let restore_copy = doc.apply(edit).unwrap();
        assert!(Arc::ptr_eq(doc.artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image.storage(), &original));
        doc.apply(restore_copy).unwrap();
        let redo = doc.apply(inverse).unwrap();
        assert!(doc.artwork.occurrences.get(copied).is_none());
        assert!(doc.artwork.paint.get(copied_paint).is_none());
        let (_, future) = doc.duplicate_layers_edit(&[id], &doc.output().context).unwrap();
        assert!(future[0].index() > copied.index());
        doc.apply(redo).unwrap();
        assert_eq!(doc.artwork.occurrences.id(copied), Some(copied_id));
        assert_eq!(doc.scene().mask(copied).unwrap().0.source, copied_mask);
    }

    #[test]
    fn duplicated_groups_copy_applications_selections_and_membership_with_shared_programs() {
        let mut doc = document();
        let paint = doc.scene().order()[0];
        let group_handle = group(&mut doc, "Group", [7, 11]);
        doc.apply(doc.reparent_occurrence_edit(paint, Some(group_handle), 0).unwrap()).unwrap();
        let program = crate::bundled_effect_catalog().get("unsharp_mask").unwrap().program();
        let draft = crate::EffectInstance::new(program.clone());

        let application = RecordChange::insert(&doc.artwork.effects, EffectApplication::new(program, draft.values, doc.composition().size));
        let effect = RecordChange::insert(&doc.artwork.occurrences, Occurrence::new(OccurrenceContent::Effect(application.handle), "Effect"));
        let effect_handle = effect.handle; let app_handle = application.handle;
        let selection = RecordChange::insert(&doc.artwork.selections, SavedSelection { selection: crate::Selection::empty(),});
        let selected = RecordChange { handle: OccurrenceHandle::from_index(effect.handle.index() + 1), id: PortableId::random(), value: Some(Occurrence::new(OccurrenceContent::Selection(selection.handle), "Selection")) };
        let selected_handle = selected.handle;
        let OccurrenceContent::Stack(stack) = doc.scene().occurrence(group_handle).unwrap().content else { unreachable!() };
        let output_handle = doc.artwork.default_output;
        let mut output = doc.output().clone(); Arc::make_mut(&mut output.context.phases).push((application.handle, 1.25));
        let entries = Stack { entries: vec![effect.handle, paint, selected.handle] };
        doc.apply(Edit::Batch(vec![Edit::Effect(application), Edit::Occurrence(effect), Edit::SavedSelection(selection), Edit::Occurrence(selected), Edit::Stack(RecordChange::replace(&doc.artwork.stacks, stack, Some(entries)).unwrap()), Edit::Output(RecordChange::replace(&doc.artwork.outputs, output_handle, Some(output)).unwrap())])).unwrap();
        let program = doc.artwork.effects.get(app_handle).unwrap().program.clone();
        let (edit, copies) = doc.duplicate_layers_edit(&[group_handle, paint], &doc.output().context).unwrap();
        assert_eq!(copies.len(), 1);
        doc.apply(edit).unwrap();
        let children = doc.scene().children(Some(copies[0]));
        assert_eq!(children.iter().map(|h| doc.scene().occurrence(*h).unwrap().name.as_ref()).collect::<Vec<_>>(), ["Effect", "Ink", "Selection"]);
        assert!(children.iter().all(|h| ![effect_handle, paint, selected_handle].contains(h)));
        assert_eq!(doc.layer_offset(children[1]), doc.layer_offset(paint));
        let copied_effect = doc.scene().effect_handle(children[0]).unwrap();
        assert_ne!(copied_effect, app_handle);
        assert!(Arc::ptr_eq(&doc.scene().effect_application(children[0]).unwrap().program, &doc.scene().effect_application(effect_handle).unwrap().program));
        assert!(doc.output().context.phases.contains(&(copied_effect, 1.25)));
        assert_ne!(doc.scene().source_target(children[2]), doc.scene().source_target(selected_handle));
        assert!(Arc::ptr_eq(&doc.artwork.effects.get(copied_effect).unwrap().program, &program));
    }

    #[test]
    fn reparent_preserves_content_and_unlinked_mask_world_placements_and_undo() {
        let mut doc = document();
        let paint = doc.scene().order()[0];
        let coverage = mask(&mut doc, paint, [19, 23]);
        let occurrence = doc.artwork.occurrences.get_mut(paint).unwrap();
        occurrence.offset = [5, 9]; occurrence.mask.as_mut().unwrap().linked = false;
        let group_handle = group(&mut doc, "Group", [40, 60]);
        let paint_target = doc.scene().source_target(paint).unwrap();
        let mask_target = SourceTarget::Coverage(coverage);
        let geometry = [doc.target_offset(paint_target), doc.target_offset(mask_target)];
        let order = doc.scene().order().to_vec();
        let edit = doc.reparent_occurrence_edit(paint, Some(group_handle), 0).unwrap();
        let inverse = doc.apply(edit).unwrap();
        assert_eq!([doc.target_offset(paint_target), doc.target_offset(mask_target)], geometry);
        assert_eq!(doc.scene().occurrence(paint).unwrap().offset, [-35, -51]);
        assert_eq!(doc.scene().occurrence(paint).unwrap().mask.as_ref().unwrap().offset, [-21, -37]);
        assert_eq!(doc.scene().children(Some(group_handle)), [paint]);
        doc.apply(inverse).unwrap();
        assert_eq!(doc.scene().order(), order);
        assert_eq!([doc.target_offset(paint_target), doc.target_offset(mask_target)], geometry);
        let child = group(&mut doc, "Child", [0, 0]);
        doc.apply(doc.reparent_occurrence_edit(child, Some(group_handle), 0).unwrap()).unwrap();
        assert!(doc.reparent_occurrence_edit(group_handle, Some(child), 0).is_err());
        doc.artwork.occurrences.get_mut(group_handle).unwrap().locked = true;
        assert!(doc.reparent_occurrence_edit(paint, Some(child), 0).is_err());
        assert!(doc.reparent_occurrence_edit(child, None, 0).is_err());
    }

    #[test]
    fn duplicate_and_move_preserve_clipping_bases_and_keep_paper_at_the_bottom() {
        let mut doc = document();
        let base = doc.scene().order()[0]; let paper = doc.scene().order()[1];
        let (edit, copies) = doc.duplicate_layers_edit(&[base], &doc.output().context).unwrap(); doc.apply(edit).unwrap(); let clipped = copies[0];
        doc.artwork.occurrences.get_mut(clipped).unwrap().attachment = crate::Attachment::Clip;
        let destination = group(&mut doc, "Group", [0, 0]);
        let inverse=doc.apply(doc.reparent_occurrence_edit(base,Some(destination),0).unwrap()).unwrap();
        assert_eq!(doc.scene().children(Some(destination)),[clipped,base]);
        assert_eq!(doc.scene().clipping_base(clipped),Some(base));doc.apply(inverse).unwrap();
        let inverse=doc.apply(doc.reparent_occurrence_edit(clipped,Some(destination),0).unwrap()).unwrap();
        assert_eq!(doc.scene().occurrence(clipped).unwrap().attachment,Attachment::None);doc.apply(inverse).unwrap();
        let before = doc.artwork.clone();
        assert!(doc.reparent_occurrence_edit(paper, None, 0).is_err());
        assert_eq!(doc.artwork, before);
        let (edit, copies) = doc.duplicate_layers_edit(&[clipped, base], &doc.output().context).unwrap(); doc.apply(edit).unwrap();
        assert_eq!(doc.clipping_base(clipped), Some(base));
        assert_eq!(doc.clipping_base(copies[0]), Some(copies[1]));
        let (edit, copied_base) = doc.duplicate_layers_edit(&[base], &doc.output().context).unwrap(); doc.apply(edit).unwrap();
        assert_eq!(doc.clipping_base(clipped), Some(base));
        let before = doc.artwork.clone();
        let undo = doc.apply(doc.reparent_occurrence_edit(copied_base[0], None, doc.scene().children(None).len() - doc.relationship_roots(&[copied_base[0]]).len()).unwrap()).unwrap();
        let root = doc.scene().children(None);
        assert_eq!(&root[root.len() - 2..], &[copied_base[0], paper]);
        assert_eq!(doc.clipping_base(clipped), Some(base));
        doc.apply(undo).unwrap();
        assert_eq!(doc.artwork, before);
    }

    #[test]
    fn duplicate_layer_and_group_preserve_import_notes_in_same_undo_batch() {
        let mut doc = document();
        let original = doc.scene().order()[0];
        doc.artwork
            .import_notes
            .insert(
                PortableId::random(),
                super::super::ImportNoteRecord {
                    occurrence: original,
                    items: vec![
                        super::super::ImportReportKind::Knockout,
                        super::super::ImportReportKind::BlendIf,
                    ],
                },
            )
            .unwrap();
        assert!(doc.import_note(original).is_some());

        let (dup_edit, copies) = doc.duplicate_layers_edit(&[original], &doc.output().context).unwrap();
        let undo_dup = doc.apply(dup_edit).unwrap();
        let copy = copies[0];
        assert_eq!(
            doc.import_note(copy).map(|n| n.items.clone()),
            Some(vec![
                super::super::ImportReportKind::Knockout,
                super::super::ImportReportKind::BlendIf,
            ])
        );

        let del_edit = doc.delete_layers_edit(&[original]).unwrap();
        let undo_del = doc.apply(del_edit).unwrap();
        assert!(doc.import_note(original).is_none());
        assert!(doc.import_note(copy).is_some());

        doc.apply(undo_del).unwrap();
        assert!(doc.import_note(original).is_some());
        assert!(doc.import_note(copy).is_some());

        doc.apply(undo_dup).unwrap();
        assert!(doc.import_note(original).is_some());
        assert_eq!(doc.artwork.import_notes.iter().count(), 1);
    }
}
