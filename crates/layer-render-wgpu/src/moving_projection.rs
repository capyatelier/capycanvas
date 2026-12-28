use crate::{GpuRasterError, object_image_mips};
use layer_core::{SceneScope, SceneView};
use std::sync::Arc;
pub(crate) type FailedImageTile = (layer_core::authored::PortableId, std::sync::Weak<layer_core::color::source::SourceImage>, [u32;2], layer_core::color::RgbSpace, String);
pub(crate) struct MovingProjection {
    artwork: layer_core::authored::PortableId,
    root: layer_core::authored::CompositionHandle,
    objects: layer_core::authored::Store<layer_core::authored::ImageObject>,
    vectors: layer_core::authored::Store<layer_core::authored::vector::VectorObject>,
    occurrences: layer_core::authored::Store<layer_core::authored::Occurrence>,
    stacks: layer_core::authored::Store<layer_core::authored::Stack>,
    compositions: layer_core::authored::Store<layer_core::authored::Composition>,
    scope: SceneScope,
    linear: [u32; 4],
    visible: crate::PixelRect,
    viewport: [u32;2],
    format: wgpu::TextureFormat,
    revision: (u64,u64),
    space: layer_core::color::RgbSpace,
    available: bool,
    moving: Option<layer_core::authored::OccurrenceHandle>,
    failures: usize,
    identities: Vec<(layer_core::authored::PortableId, std::sync::Weak<layer_core::color::source::SourceImage>)>,
    pub(crate) requests: Vec<object_image_mips::MovingRequest>,
}
impl MovingProjection {
    pub(crate) fn format_for(cache:Option<&Self>,scene:SceneView<'_>,precision:crate::display_precision::DisplayPrecision)->wgpu::TextureFormat {
        cache.filter(|projection|projection.revision==(scene.owner(),scene.revision()) && projection.format==precision.format())
            .map_or_else(||object_image_mips::MovingImages::format(precision),|projection|projection.format)
    }
    pub(crate) fn requests_image(&self, id: layer_core::authored::PortableId, source: &Arc<layer_core::color::source::SourceImage>) -> bool {
        self.requests.iter().any(|request| request.id == id && Arc::ptr_eq(&request.source, source) && !request.nearest)
    }
    #[allow(clippy::too_many_arguments)]
    fn matches(&self, scene: SceneView<'_>, linear: [u32;4], visible: crate::PixelRect, viewport: [u32;2], format: wgpu::TextureFormat, space: layer_core::color::RgbSpace, available: bool, failures: usize, moving:Option<layer_core::authored::OccurrenceHandle>) -> bool {
        let artwork = scene.artwork();
        self.artwork == artwork.id && self.root == artwork.root && self.objects.same_root(&artwork.objects)
            && self.vectors.same_root(&artwork.vectors)
            && self.occurrences.same_root(&artwork.occurrences)
            && self.stacks.same_root(&artwork.stacks) && self.compositions.same_root(&artwork.compositions)
            && scene.scope().unwrap_or(&SceneScope::All) == &self.scope && self.linear == linear
            && (self.visible == visible || !visible.is_empty() && self.visible.intersect(visible)==visible)
            && self.viewport == viewport && self.format == format
            && self.space == space && self.available == available && self.failures == failures && self.moving==moving
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(cache:&mut Option<Self>, scene:SceneView<'_>, view:layer_render::ViewState, space:layer_core::color::RgbSpace, available:bool, failed:&mut Vec<FailedImageTile>, moving:Option<layer_core::authored::OccurrenceHandle>, precision:crate::display_precision::DisplayPrecision) -> Result<bool,GpuRasterError> {
        use layer_core::authored::{Affine64, ImageInterpolation};
        let mapping=view.document_to_surface;
        let viewport=[view.width_px,view.height_px];
        let revision=(scene.owner(),scene.revision());
        let format=Self::format_for(cache.as_ref(),scene,precision);
        let extent=scene.composition().size;
        let visible=crate::display_mips::view_bounds(view,extent,0).unwrap_or(crate::PixelRect::EMPTY);
        let linear = std::array::from_fn(|i|mapping[i].to_bits());
        if cache.as_ref().is_some_and(|projection|projection.matches(scene,linear,visible,viewport,format,space,available,failed.len(),moving)) {
            cache.as_mut().unwrap().revision=revision;
            return Ok(false);
        }
        let inverse_view=Affine64(mapping.map(f64::from)).inverse();
        let usable=viewport.into_iter().all(|side|side>0) && inverse_view.is_some();
        let side=f64::from(1u32<<crate::display_mips::view_level(mapping,4).unwrap_or(0));
        let sample_to_document=Affine64([side,0.,0.,side,0.,0.]);
        let identities = if cache.as_ref().is_some_and(|projection|projection.artwork == scene.artwork().id
            && projection.objects.same_root(&scene.artwork().objects)
            && projection.vectors.same_root(&scene.artwork().vectors)) {
            std::mem::take(&mut cache.as_mut().unwrap().identities)
        } else {
            let mut map = std::collections::BTreeMap::new();
            for (_, _, object) in scene.artwork().objects.iter() {
                map.insert(object.image.id(), Arc::downgrade(object.image.storage()));
            }
            for (_, _, vector) in scene.artwork().vectors.iter() {
                if !vector.has_tree_or_text() {
                    continue;
                }
                for slot in vector.slots().iter() {
                    if let layer_core::authored::vector::Slot::Image(image) = slot {
                        map.insert(image.id(), Arc::downgrade(image.storage()));
                    }
                }
            }
            map.into_iter().collect::<Vec<_>>()
        };
        failed.retain(|(id, source, _, context, _)| *context == space
            && identities.binary_search_by_key(id,|(id,_)|*id).ok().is_some_and(|index|source.ptr_eq(&identities[index].1)));
        let failed_tiles = &*failed;
        let mut requests = std::collections::BTreeMap::<_,Vec<object_image_mips::MovingRequest>>::new();
        let mut add_request = |id: layer_core::authored::PortableId, source: &Arc<layer_core::color::source::SourceImage>, placement: Affine64, nearest: bool, rank: usize| -> Result<(), GpuRasterError> {
            if failed_tiles.iter().any(|(fid, fsrc, _, context, _)| *fid == id
                && fsrc.ptr_eq(&Arc::downgrade(source)) && *context == space) {
                return Ok(());
            }
            let Some(inverse) = placement.inverse() else { return Ok(()); };
            let level = if nearest { 0 } else { object_image_mips::MovingImages::level(inverse.compose(sample_to_document).0) };
            let local = inverse.compose(Affine64([1., 0., 0., 1., f64::from(visible.min_x()), f64::from(visible.min_y())]));
            let bounds = if visible.is_empty() { crate::PixelRect::EMPTY } else {
                crate::object_sampling::ObjectSampler::source_bounds(local.0, [visible.width(), visible.height()], nearest, source.extent)?
            };
            let group = requests.entry((id, level, nearest)).or_default();
            if let Some(request) = group.iter_mut().find(|request| request.bounds.union(bounds).area()
                == request.bounds.area() + bounds.area() - request.bounds.intersect(bounds).area()) {
                request.bounds = request.bounds.union(bounds);
                request.rank = request.rank.max(rank);
            } else {
                group.push(object_image_mips::MovingRequest {
                    id,
                    source: source.clone(),
                    level,
                    nearest,
                    bounds,
                    format: if nearest { object_image_mips::MovingImages::source_format(source) } else { format },
                    rank,
                });
            }
            Ok(())
        };
        for (position,&owner) in scene.order().iter().enumerate().filter(|(_,owner)| available && usable && scene.visible(**owner)) {
            let rank = if moving == Some(owner) { usize::MAX } else { scene.order().len() - position };
            if let Some(object) = scene.object_layer(owner) {
                let offset = scene.occurrence_offset64(owner);
                let placement = Affine64([1., 0., 0., 1., offset[0], offset[1]]).compose(object.affine);
                let nearest = object.interpolation == ImageInterpolation::Nearest;
                add_request(object.image.id(), object.image.storage(), placement, nearest, rank)?;
            } else if let Some(vector) = scene.vector_layer(owner)
                && vector.has_tree_or_text()
            {
                let plan = vector.draw_plan();
                if plan.bindings.is_empty() {
                    continue;
                }
                let offset = scene.occurrence_offset64(owner);
                let layer_placement = Affine64([1., 0., 0., 1., offset[0], offset[1]]).compose(vector.transform());
                for op in plan.ops.iter() {
                    let layer_core::authored::vector::PlanOp::Image { binding, suffix, .. } = op else {
                        continue;
                    };
                    let Some(b) = plan.bindings.get(binding.0 as usize) else { continue; };
                    if b.sampling == layer_core::authored::text::ImageSampling::Nearest {
                        continue;
                    }
                    let Some(aff) = plan.suffix_affine(*suffix) else { continue; };
                    let placement = layer_placement.compose(aff).compose(b.transform);
                    add_request(b.image.id(), b.image.storage(), placement, false, rank)?;
                }
            }
        }
        let artwork = scene.artwork();
        *cache = Some(MovingProjection {artwork:artwork.id,root:artwork.root,objects:artwork.objects.clone(),vectors:artwork.vectors.clone(),
            occurrences:artwork.occurrences.clone(),stacks:artwork.stacks.clone(),compositions:artwork.compositions.clone(),scope:scene.scope().cloned().unwrap_or_default(),
            linear,visible,viewport,format,revision,space,available,moving,failures:failed.len(),identities,requests:requests.into_values().flatten().collect()});
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{Document, Edit, RecordChange, authored::*};
    use layer_core::color::RgbSpace;
    #[test]
    fn paint_dabs_and_panning_reuse_image_requests_and_failure_identity_projection() {
        let mut artwork=Artwork::new([256;2]).unwrap();
        let image=Image::new(layer_core::color::source::rgba8_source([8;2],|_,_|[255;4]));
        let handles=(0..1024).map(|_|artwork.objects.insert(PortableId::random(),ImageObject::new(image.clone())).unwrap()).collect::<Vec<_>>();
        let owners=handles.iter().map(|&handle|artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(handle),"Image")).unwrap()).collect::<Vec<_>>();
        let paint=artwork.paint.insert(PortableId::random(),PaintSource {domain:[256;2],raster:Default::default(),base:None,operations:Arc::default()}).unwrap();
        let ink=artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Paint(paint),"Ink")).unwrap();
        let stack=artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(stack).unwrap().entries=owners;artwork.stacks.get_mut(stack).unwrap().entries.push(ink);
        let mut doc=Document::from_artwork(artwork).unwrap();
        let mut cache=None;let mut failures=Vec::new();
        let mapping=[0.25,0.,0.,0.25,0.,0.];
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:mapping},RgbSpace::Srgb,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        let before=cache.as_ref().unwrap();assert_eq!(before.requests.len(),1);assert_eq!(before.identities.len(),1);assert_eq!(before.requests[0].level,2);
        let requests=before.requests.as_ptr();let identities=before.identities.as_ptr();let capacity=[before.requests.capacity(),before.identities.capacity()];
        let mut source=doc.artwork.paint.get(paint).unwrap().clone();source.domain=[257,256];
        doc.apply(Edit::Paint(RecordChange::replace(&doc.artwork.paint,paint,Some(source)).unwrap())).unwrap();
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:[0.25,0.,0.,0.25,120.,-40.]},RgbSpace::Srgb,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        let painted=cache.as_ref().unwrap();assert_eq!(painted.requests.as_ptr(),requests);assert_eq!(painted.identities.as_ptr(),identities);assert_eq!([painted.requests.capacity(),painted.identities.capacity()],capacity);
        failures.push((image.id(),Arc::downgrade(image.storage()),[0;2],RgbSpace::Srgb,"Unavailable image tile".into()));
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:mapping},RgbSpace::Srgb,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        let failed=cache.as_ref().unwrap();assert!(failed.requests.is_empty());assert_eq!(failed.identities.as_ptr(),identities);assert_eq!(failures.len(),1);
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:mapping},RgbSpace::DisplayP3,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        assert!(failures.is_empty());assert_eq!(cache.as_ref().unwrap().requests.len(),1);assert_eq!(cache.as_ref().unwrap().identities.as_ptr(),identities);
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:[0.125,0.,0.,0.125,0.,0.]},RgbSpace::DisplayP3,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        assert_eq!(cache.as_ref().unwrap().requests[0].level,3);
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:[0.1597,0.,0.,0.1597,0.,0.]},RgbSpace::DisplayP3,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        assert_eq!(cache.as_ref().unwrap().requests[0].level,2);
        let mut changed=doc.artwork.stacks.get(stack).unwrap().clone();changed.entries=vec![ink];
        doc.apply(Edit::Stack(RecordChange::replace(&doc.artwork.stacks,stack,Some(changed)).unwrap())).unwrap();
        MovingProjection::update(&mut cache,doc.scene(),layer_render::ViewState {width_px:256,height_px:256,document_to_surface:mapping},RgbSpace::DisplayP3,true,&mut failures,None,crate::display_precision::DisplayPrecision::for_scene(doc.scene(),false)).unwrap();
        assert!(cache.as_ref().unwrap().requests.is_empty());
        assert_eq!(cache.as_ref().unwrap().identities.as_ptr(),identities);
    }
}
