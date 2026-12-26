use super::*;

fn capture_side(level: i32) -> u32 { if level <= 0 { PAGE_SIZE } else { 1 << level } }

fn capture_frame<'a>(packet: FramePacket<'a>, target: &Target, regions: &[DocRect]) -> Result<(FramePacket<'a>, display_mips::Plan, Vec<PixelRect>, [i64; 2]), GpuRasterError> {
    let canvas = DocRect::from(PixelRect::full(packet.document_extent));
    let reach = canvas.aligned(capture_side(target.plan.level));
    let within = reach.intersect(target.plan.doc_bounds);
    if within.min == target.plan.doc_bounds.min && regions.iter().all(|region| region.intersect(within) == *region) {
        let covered = if target.plan.level > 0 { canvas } else { reach };
        let plan = display_mips::Plan { bounds: reach.local(within), ..target.plan };
        return Ok((packet, plan, regions.iter().map(|region| covered.local(*region)).collect(), [0; 2]));
    }
    let origin = target.plan.doc_bounds.min;
    let size = target.plan.doc_bounds.size()?;
    let packet = FramePacket { scene: packet.scene.with_offset64(origin.map(|value| -(value as f64))), document_extent: size, ..packet };
    Ok((packet, display_mips::Plan::at(size, target.plan.level), regions.iter().map(|region| target.plan.doc_bounds.local(*region)).collect(), origin))
}

#[expect(clippy::too_many_arguments, reason = "Native capture keeps output ownership, initialized pages and exact regions explicit")]
#[cfg(test)]
pub(super) fn capture_native_effect(
    scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, handle: OccurrenceHandle,
    target: &Target, regions: &[DocRect], initialized: Option<&BTreeSet<[u32; 2]>>, encoder: &mut submission::CommandEncoder,
) -> Result<(), GpuRasterError> {
    let reserved = scene.used.clone();
    let (packet, plan, regions, _) = capture_frame(packet, target, regions)?;
    let initialized = initialized.filter(|_| target.plan.doc_bounds == DocRect::from(target.plan.bounds));
    let bounds = regions.iter().fold(PixelRect::EMPTY, |bounds, region| bounds.union(*region));
    let destination = Image { texture: target.view.texture().clone(), view: target.view.clone(), plan };
    let window = scene.cached_capture_window(packet.scene, bounds);
    let output=scene::Output::EffectComposite(handle);
    let result = scene.prepare_region_in_frame(r, packet, (bounds, window), PixelRect::EMPTY, false, encoder)
        .and_then(|()| scene.declare_capture(r,packet,&destination,&regions,output,Some(&reserved),initialized)?.accept_query(r,Some(scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh))
        .and_then(|mut accepted| {accepted.clone().track(encoder);
            scene.capture_prepared_regions_reuse(r, packet, &destination, &regions, output, false, Some(&reserved), initialized, encoder, &mut accepted)});
    scene.used.iter_mut().for_each(scratch::Usage::reset); scene.used[..reserved.len()].clone_from_slice(&reserved); scene.placement_display = true;
    result
}

pub(super) struct PendingEffect {
    handles: Vec<OccurrenceHandle>,
    boundary: bool,
    plan: display_mips::Plan,
    effect_level: u32,
    input_support: DocRect,
    regions: Vec<DocRect>,
    region: DocRect,
    masks: Vec<Option<graph::Node>>,
    output: Option<Target>,
    input: Option<Value>,
    views: Box<[wgpu::TextureView; crate::effects::MASK_SLOTS]>,
    slots: Vec<Slot>,
    present: u32,
    next: usize,
}

impl PendingEffect {
    pub(super) fn awaits_input(&self) -> bool { self.input.is_none() }
    pub(super) fn region(&self) -> DocRect { self.region }
}

impl Evaluator<'_> {
    pub(super) fn begin_effect(
        &mut self, input: &graph::Node, chain: &[(OccurrenceHandle, u64)], masks: &[Option<graph::Node>],
        output: Option<Target>,
    ) -> Result<Result<Value, Box<PendingEffect>>, GpuRasterError> {
        let handles: Vec<_> = chain.iter().map(|(handle, _)| *handle).collect();
        let effect = self.packet.scene.effect(handles[0]).unwrap();
        if super::cell_plan::resolution(self.packet.scene, &handles, self.cache.plan.level, self.cache.detail(self.r, self.packet)) == super::cell_plan::Resolution::Native {
            return self.native_effect(&handles, output).map(Ok);
        }
        let boundary = !effect.program.passes.is_empty();
        let plan = self.working_plan();
        let region = self.region;
        let effect_level = plan.level.max(0) as u32;
        let content = input.support(self.packet.scene, self.packet.document_extent, self.input.level.max(0) as u32);
        let input_support = crate::effects::input_support(effect, content, PixelRect::full(self.packet.document_extent).into(), effect_level);
        let regions = if boundary { crate::effects::document_pass_regions(effect, region, input_support, effect_level).into_iter().map(|region| region.intersect(plan.doc_bounds)).collect() } else { vec![region; 2] };
        self.region = regions[0];
        Ok(Err(Box::new(PendingEffect {
            handles, boundary, plan, effect_level, input_support, regions, region, masks: masks.to_vec(), output, input: None,
            views: Box::new(std::array::from_fn(|_| self.r.empty_view.clone())), slots: Vec::new(), present: 0, next: 0,
        })))
    }

    pub(super) fn effect_operand(&mut self, pending: &mut PendingEffect, value: Value) -> Result<(), GpuRasterError> {
        if pending.input.is_some() {
            let value = self.effect_input(value)?;
            pending.views[pending.next] = value.view().unwrap().clone();
            pending.present |= 1 << pending.next;
            pending.slots.extend(value.slot());
            pending.next += 1;
            return Ok(());
        }
        let effect = self.packet.scene.effect(pending.handles[0]).unwrap();
        let input = self.effect_input(value).and_then(|value| {
            if pending.boundary && Convert::filter_input(self.packet, effect.program.space) == Convert::Decode {
                self.draw(value, Value::Color([0.; 4]), layer_core::LayerBlend::Normal, 4096, 0, None)
            } else { Ok(value) }
        });
        self.region = pending.region;
        pending.input = Some(input?);
        Ok(())
    }

    pub(super) fn next_mask(pending: &mut PendingEffect) -> Option<graph::Node> {
        let (index, mask) = pending.masks.iter().enumerate().skip(pending.next).find_map(|(index, mask)| Some((index, mask.clone()?)))?;
        pending.next = index;
        Some(mask)
    }

    pub(super) fn finish_effect(&mut self, pending: PendingEffect) -> Result<Value, GpuRasterError> {
        let PendingEffect { handles, boundary, plan, effect_level, input_support, regions, output, input, views, slots, present, .. } = pending;
        let effect = self.packet.scene.effect(handles[0]).unwrap();
        let input = input.unwrap();
        let Target { view, slot, plan } = match output.as_ref().filter(|target| target.plan == plan).cloned() { Some(target) => target, None => self.target()? };
        let mut previous = input.view().unwrap().clone();
        let mut previous_slot = None;
        for (pass, &region) in regions[1..].iter().enumerate() {
            let last = pass + 2 == regions.len();
            let (target, temporary) = if last { (view.clone(), None) } else {
                let target = self.target()?;
                (target.view, target.slot)
            };
            let [x, y, width, height] = display_mips::texel_rect(plan.doc_bounds.local(region), plan.level);
            let mut front = plan;
            front.support = crate::effects::pass_input_support(effect, pass, input_support, effect_level).unwrap_or(input_support);
            let mut original = plan;
            original.support = input_support;
            let mut data = crate::effects::image_grid(plan, front, original);
            data[..4].copy_from_slice(&[x as f32, y as f32, width as f32, height as f32]);
            if boundary {
                data[11] = f32::from(last && present != 0);
            } else {
                data[6] = present as f32;
                data[8..11].fill(0.);
                data[16..24].fill(0.);
            }
            let stage = if boundary { crate::effects::Execution::Image(pass) } else { crate::effects::Execution::Fused };
            let prepared = self.scene.effects.prepare(self.r, self.packet.scene, &handles, stage, self.packet.time_seconds, effect_level, self.packet.blend_space)?;
            self.scene.jobs.push(Job::Effect {
                target: target.clone(), sources: [previous, input.view().unwrap().clone(), self.r.empty_view.clone(), self.r.empty_paper_view.clone()],
                data, prepared, masks: views.clone(),source_target:None,changed_cells:None,
            });
            self.release(previous_slot);
            previous_slot = temporary;
            previous = target;
        }
        for slot in input.slot().into_iter().chain(slots) { self.release(Some(slot)); }
        self.materialize(Value::Image { view, slot, opacity: 1., plan, preview: None, encode: false }, output)
    }

    fn native_effect(&mut self, handles: &[OccurrenceHandle], output: Option<Target>) -> Result<Value, GpuRasterError> {
        let target = match output { Some(target) => target, None => self.target()? };
        let handle = *handles.last().unwrap();
        if !self.packet.scene.effect(handle).unwrap().program.fusion_boundary() {
            let bounds = self.region.aligned(capture_side(target.plan.level)).intersect(target.plan.doc_bounds);
            self.capture_native_jobs(handle, &target, bounds)?;
        } else {
            if self.cache.exact_tile.is_none() {
                let strip = Image::new(self.r, display_mips::Plan::at(exact_strip(self.packet.document_extent), 0), "exact composition working strip");
                self.cache.output_charge.resize(self.cache.output_charge.bytes() + strip.bytes());
                self.cache.exact_tile = Some(strip);
            }
            let mut strip = self.cache.exact_tile.clone().unwrap();
            let side = display_mips::doc_align(target.plan.level);
            let region = self.region.aligned(side).intersect(target.plan.doc_bounds);
            for y in (region.min[1]..region.max[1]).step_by(strip.texture.height() as usize) {
                for x in (region.min[0]..region.max[0]).step_by(strip.texture.width() as usize) {
                    let bounds = DocRect { min: [x, y], max: [(x + i64::from(strip.texture.width())).min(region.max[0]), (y + i64::from(strip.texture.height())).min(region.max[1])] };
                    let size = bounds.size()?;
                    strip.plan = display_mips::Plan::window(self.packet.document_extent, 0, PixelRect::full(size));
                    strip.plan.doc_bounds = bounds;
                    self.capture_native_jobs(handle, &Target { view: strip.view.clone(), slot: None, plan: strip.plan }, bounds)?;
                    let [dx, dy, width, height] = paint_transform::texel_rect(target.plan.doc_bounds.local(bounds), side);
                    let mut values = [0; 24];
                    values[..8].copy_from_slice(&[dx, dy, width, height, size[0], size[1], side, 0]);
                    self.scene.jobs.push(Job::Reduce { output: target.view.clone(), values, size: [width, height], kernel: super::super::Reduction::Pages,format:target.view.texture().format(),
                        sources: [strip.view.clone(), self.r.empty_view.clone(), self.r.empty_view.clone(), self.r.empty_view.clone()] });
                }
            }
        }
        Ok(target.value())
    }

    fn capture_native_jobs(&mut self, handle: OccurrenceHandle, target: &Target, region: DocRect) -> Result<(), GpuRasterError> {
        let (packet, plan, regions, origin) = capture_frame(self.packet, target, &[region])?;
        let captured = regions.iter().fold(PixelRect::EMPTY, |bounds, region| bounds.union(*region));
        let initialized = self.r.changed_cells.as_ref().and_then(|cells| cells.baseline().cloned()).filter(|_| target.plan.doc_bounds == DocRect::from(target.plan.bounds))
            .and_then(|baseline| self.cache.evaluated_from(target, captured, &baseline));
        let destination = Image { texture: target.view.texture().clone(), view: target.view.clone(), plan };
        let previous = self.scene.images.doc_bounds;
        self.scene.images.doc_bounds = previous.translated(origin.map(|v| -v));
        let display = std::mem::replace(&mut self.scene.placement_display, false);
        let result = self.accepted.translated(origin, |accepted| {
            for tile in regions.iter().flat_map(|region| page_coordinates(*region)) {
                let covered = regions.iter().fold(PixelRect::EMPTY, |bounds, region| bounds.union(page_rect(tile).intersect(*region))).intersect(plan.bounds);
                if covered.is_empty() { continue; }
                match self.scene.capture_prepared_tile_jobs(self.r, packet, &destination, tile, covered, scene::Output::EffectComposite(handle), initialized.as_ref(), accepted) {
                    Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished) => self.unit.waiting = true,
                    result => result?,
                }
            }
            Ok(())
        });
        self.scene.images.doc_bounds = previous;
        self.scene.placement_display = display;
        result
    }

    fn effect_input(&mut self, value: Value) -> Result<Value, GpuRasterError> {
        let value = self.resample(value, None)?;
        if matches!(&value, Value::Image { opacity: 1., plan, preview: None, encode: false, .. } if *plan == self.working_plan()) { Ok(value) }
        else { self.draw(value, Value::Color([0.; 4]), layer_core::LayerBlend::Normal, 0, 0, None) }
    }
}
