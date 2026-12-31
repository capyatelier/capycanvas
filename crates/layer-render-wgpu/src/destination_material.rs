//! Smudge reads only the pre-batch pages around each page it writes, so one
//! compute pass dispatches every page job of a batch. A job writes its whole
//! inactive page: the material result inside its dirty rectangle and the
//! unchanged texel elsewhere, so no page copy precedes it.
use super::*;
use dry_material::Entries;
use material_sources::{elapsed, record, rect_words};

pub(super) const WORKGROUP: [u32; 2] = [16, 8];

fn job_extent(style: &layer_render::DabStyle, coordinate: [u32; 2]) -> [u32; 2] {
    if !blender(style).cells { return [PAGE_SIZE; 2]; }
    let cell = style.blender.cell_size as u32;
    if style.blender.kind == layer_core::BlenderKind::Scatter { [PAGE_SIZE.div_ceil(cell) + 1; 2] }
    else { coordinate.map(|coordinate| ((coordinate * PAGE_SIZE) % cell + PAGE_SIZE).div_ceil(cell)) }
}

pub(super) fn transported(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Smudge
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Entry {
    Color,
    Coverage,
    Display,
    DisplayCoverage,
}

impl Entry {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Color => "transport_color",
            Self::Coverage => "transport_coverage",
            Self::Display => "transport_display",
            Self::DisplayCoverage => "transport_display_coverage",
        }
    }
}

/// A blender kernel: its kind, whether it reads the paper and whether it
/// lifts pigment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Blender {
    pub kind: layer_core::BlenderKind,
    pub paper: bool,
    pub lift: bool,
    pub cells: bool,
    pub pigment: bool,
}

/// The blenders Smudge compiles a module for: every kind, with and without
/// the paper for kinds that touch it and with and without lifting for kinds
/// that lift.
pub(super) fn blenders() -> Vec<Blender> {
    use layer_core::BlenderKind;
    BlenderKind::ALL.into_iter().flat_map(|kind| {
        let papers = if kind.touches_paper() { &[false, true][..] } else { &[false][..] };
        let lifts = if kind.lifts() { &[false, true][..] } else { &[false][..] };
        let cells = match kind { BlenderKind::Dither => &[false, true][..], BlenderKind::Scatter => &[true][..], _ => &[false][..] };
        let pigments = if mixes_pigment(kind) { &[false, true][..] } else { &[false][..] };
        papers.iter().flat_map(move |&paper| lifts.iter().flat_map(move |&lift|
            cells.iter().flat_map(move |&cells| pigments.iter().map(move |&pigment| Blender { kind, paper, lift, cells, pigment }))))
    }).collect()
}

fn mixes_pigment(kind: layer_core::BlenderKind) -> bool {
    !matches!(kind, layer_core::BlenderKind::Dither | layer_core::BlenderKind::Scatter)
}

pub(super) fn modules(blender: Blender) -> impl Iterator<Item = (Entries, &'static [Entry])> {
    [(Entries::Blend(blender), &[Entry::Color, Entry::Coverage][..])].into_iter()
        .chain(mixes_pigment(blender.kind).then_some((Entries::BlendDisplay(blender), &[Entry::Display, Entry::DisplayCoverage][..])))
}

/// The blender kernel a style needs: it reads the paper when the kind
/// touches paper and the brush has Texture strength, and lifts when the kind
/// lifts and the brush sets a lift.
pub(super) fn blender(style: &layer_render::DabStyle) -> Blender {
    let kind = style.blender.kind;
    Blender {
        kind,
        paper: kind.touches_paper() && style.grain.as_ref().is_some_and(|grain| grain.depth > 0.0),
        lift: kind.lifts() && style.blender.lift > 0.0,
        cells: kind == layer_core::BlenderKind::Scatter || (ordered_dither(style) && style.blender.cell_size > 1.),
        pigment: mixes_pigment(kind) && style.wet_mix.mix_space == layer_core::ColorMixSpace::Paint,
    }
}

pub(super) fn rewritten(style: &layer_render::DabStyle, coordinate: [u32; 2], local: PixelRect, extent: [u32; 2]) -> Option<PixelRect> {
    if !blender(style).cells { return Some(local); }
    let cell = style.blender.cell_size as u32;
    if style.blender.kind == layer_core::BlenderKind::Scatter {
        let page = page_rect(coordinate);
        return (page.intersect(PixelRect::full(extent)) == page).then(|| local.expand(cell - 1, [PAGE_SIZE; 2]));
    }
    if local.is_empty() { return Some(local); }
    let origin = coordinate.map(|at| at * PAGE_SIZE);
    let low = |axis: usize, at: u32| ((origin[axis] + at) / cell * cell).saturating_sub(origin[axis]);
    let high = |axis: usize, at: u32| ((origin[axis] + at).div_ceil(cell) * cell - origin[axis]).min(PAGE_SIZE);
    Some(PixelRect::new(low(0, local.min_x()), low(1, local.min_y()), high(0, local.max_x()), high(1, local.max_y())))
}

/// The kernels a brush selection prepares for committed and predicted pages.
pub(super) fn selected(style: &layer_render::DabStyle, plan: BrushPassPlan, preview: bool) -> impl Iterator<Item = Entry> {
    let display = preview && mixes_pigment(style.blender.kind);
    [Entry::Color, Entry::Coverage, Entry::Display, Entry::DisplayCoverage].into_iter().filter(move |entry| match entry {
        Entry::Color => preview || !plan.coverage,
        Entry::Coverage => plan.coverage,
        Entry::Display => display && !plan.coverage,
        Entry::DisplayCoverage => display && plan.coverage,
    })
}

pub(super) fn display_sized(style: &layer_render::DabStyle) -> bool {
    transported(style) && mixes_pigment(style.blender.kind) && style.wide_on_screen
}

pub(super) fn preview_level_cap(style: &layer_render::DabStyle, [x, y]: [i64; 2]) -> u32 {
    if transported(style) { (x | y).trailing_zeros() } else { u32::MAX }
}

fn contact_flags(style: &layer_render::DabStyle) -> u32 {
    if style.contact.is_some() {
        u32::MAX
    } else if style.rendering.accumulation == layer_core::BrushAccumulation::Uniform {
        128
    } else {
        0
    }
}

type KernelKey = (u32, bool, Entry, u8, bool, bool, bool, bool);

#[derive(Clone)]
pub(super) struct Pipelines {
    layouts: [crate::bindings::Layout; 3],
    kernels: std::collections::BTreeMap<KernelKey, Deferred<wgpu::ComputePipeline>>,
}

impl Pipelines {
    /// `shared` holds the target, material source and texture layouts;
    /// `layouts` the write-only color and color-with-coverage outputs.
    pub fn new(device: &PipelineDevice, shared: [&wgpu::BindGroupLayout; 3], layouts: [crate::bindings::Layout; 2]) -> Self {
        let [color, coverage] = layouts;
        let layouts = [color, coverage, dry_material::dither_output_layout(device)];
        let pipeline_layouts: [_; 3] = std::array::from_fn(|outputs| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("destination material pages"),
            bind_group_layouts: &[Some(&layouts[outputs]), Some(shared[0]), Some(shared[1]), Some(shared[2])],
            immediate_size: 0,
        }));
        let mut kernels = std::collections::BTreeMap::new();
        for (contact, copies) in [0, 128, u32::MAX].into_iter().flat_map(|contact| [(contact, false), (contact, true)]) {
            for blender in blenders() {
                for (entries, entry_points) in modules(blender) {
                    let transport = dry_material::material_shader(device, entries, contact, copies, MaterialOperation::Smudge);
                    for &entry in entry_points {
                        let outputs = match entry {
                            Entry::Color | Entry::Display => 0,
                            Entry::Coverage | Entry::DisplayCoverage => 1 + usize::from(!mixes_pigment(blender.kind)),
                        };
                        kernels.insert((contact, copies, entry, blender.kind as u8, blender.paper, blender.lift, blender.cells, blender.pigment), Deferred::compute(device,
                            format!("destination material {} contact={contact:#x} copies={copies} {blender:?}", entry.name()),
                            &pipeline_layouts[outputs], &transport, entry.name()));
                    }
                }
            }
        }
        Self { layouts, kernels }
    }

    pub fn kernel(&self, style: &layer_render::DabStyle, entry: Entry) -> &Deferred<wgpu::ComputePipeline> {
        let blender = blender(style);
        &self.kernels[&(contact_flags(style), style.symmetry.is_some(), entry, blender.kind as u8, blender.paper, blender.lift, blender.cells, blender.pigment)]
    }

    fn output(&self,device:&PipelineDevice,style:&wgpu::Buffer,color:&resident::RasterWrite<'_,PageSurface>,
        coverage:Option<&resident::RasterWrite<'_,PageSurface>>) -> wgpu::BindGroup {
        let outputs = if coverage.is_some_and(|p| p.value().texture.format() == wgpu::TextureFormat::Rgba32Float) { 2 }
            else { usize::from(coverage.is_some()) };
        let layout = &self.layouts[outputs];
        dry_material::output_binding(device,style,layout,color,coverage,None)
    }
}

pub(super) struct Dispatch {
    entry: Entry,
    output: wgpu::BindGroup,
    sources: wgpu::BindGroup,
    coordinate: [u32; 2],
    record_offset: u32,
    extent: [u32; 2],
}

impl WgpuRasterizer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_transport_jobs(
        &mut self,
        encoder: &mut crate::submission::CommandEncoder,
        batch_index: usize,
        batch: &DabBatch,
        dabs: &[Dab],
        jobs: &[MaterialJob],
        layer_index: usize,
        target: BrushEncodingTarget,
    ) -> Result<(), GpuRasterError> {
        let preview = target.is_preview();
        let block = self.dry_material_block(batch);
        let copies = brush_tiles::copy_rects(batch, dabs, self.target_extent(batch.target));
        let painting = |job: &MaterialJob| copies.iter().enumerate().filter(|(_, rect)| !rect.intersect(page_rect(job.coordinate)).is_empty()).fold(0, |copies, (copy, _)| copies | 1 << copy);
        let shown = |[x, y]: [u32; 2]| (0..9).filter(|index| x.checked_add_signed(index % 3 - 1).zip(y.checked_add_signed(index / 3 - 1))
            .is_some_and(|(x, y)| self.reads_own_page(batch, batch_index, [x, y], target))).fold(0, |pages, index| pages | 1 << index);
        let records = jobs.iter().map(|job| record([job.dabs.start, job.dabs.end - job.dabs.start, painting(job), if block > 1 { shown(job.coordinate) } else { 0 }],
            [rect_words(job.local)])).collect::<Vec<_>>();
        let first_record = self.prepare_records(records.into_iter(), encoder)?;
        let mut publications=Vec::with_capacity(jobs.len()*2);
        let mut written=Vec::with_capacity(jobs.len()*2);
        let mut dispatches = Vec::with_capacity(jobs.len());
        let intents=jobs.iter().map(|job|self.raster_intent(batch.target,RasterPlane::Color,job.coordinate)).collect::<Result<Vec<_>,GpuRasterError>>()?;
        let source_keys=jobs.iter().zip(&intents).map(|(job,intent)|self.transport_sources(encoder,batch_index,batch,job.coordinate,target,intent))
            .collect::<Result<Vec<_>,GpuRasterError>>()?;
        for (record,((job,sources),intent)) in (first_record..).zip(jobs.iter().zip(source_keys).zip(intents)) {
            let color_ticket=preview.then(||self.preview_material_version(batch,batch_index,RasterPlane::Color,job.coordinate,scene::PreviewPass::Color,&intent)).transpose()?;
            let coverage_ticket=(preview && job.coverage_index.is_some()).then(||self.preview_material_version(batch,batch_index,RasterPlane::Color,job.coordinate,scene::PreviewPass::Coverage,&intent)).transpose()?;
            let receipt=encoder.submission();
            let delta=self.color_delta(batch,batch_index,target,job.coordinate,job.local,&receipt);
            let layer=&mut self.paint_layers[layer_index];
            let (color_pages,coverage_pages)=if preview {
                (&mut self.preview_layers.get_mut(&batch.target).ok_or(GpuRasterError::Invariant("prepared preview layer is missing"))?.pages, &mut self.preview_coverage_pages)
            } else {(&mut layer.pages,&mut layer.coverage_pages)};
            let page=&mut color_pages[job.page_index];
            let destination=if preview {page.surface_mut(job.destination_secondary).overwrite(&receipt)}
                else {page.write(job.destination_secondary,&intent,&receipt)}.ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?;
            let coverage=job.coverage_index.zip(job.coverage_destination_secondary).map(|(index,secondary)| {
                let page=&mut coverage_pages[index];let destination=if secondary {&mut page.secondary}else {&mut page.primary};
                destination.overwrite(&receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))
            }).transpose()?;
            let complete=sources.complete && destination.complete();
            let (destination,coverage)=(destination.completed(complete),coverage.map(|write|write.completed(complete)));
            let [color_ticket,coverage_ticket]=[color_ticket,coverage_ticket].map(|ticket|ticket.map(|ticket|ticket.written(complete)));
            destination.value().preview.set(None);
            let output=self.pipelines.destination_material.output(&self.device,&self.style_buffer,&destination,coverage.as_ref());
            let held=&coverage.as_ref().unwrap_or(&destination).value().material;
            self.material_holders.hold((!preview).then_some(batch.target),job.coordinate,held);
            let (sources,_)=held.inputs(sources,|key|create_material_inputs(&self.device,&self.material_layout,self.material_records.binding().size,key));
            let entry=match (block>1,coverage.is_some()) {
                (false,false)=>Entry::Color,(false,true)=>Entry::Coverage,(true,false)=>Entry::Display,(true,true)=>Entry::DisplayCoverage,
            };
            let next_publications=[
                Some(MaterialPublication {kind:MaterialOutputKind::Color,coordinate:job.coordinate,preview:color_ticket.clone(),input:intent.clone(),
                    encoding:destination.encoded(color_ticket.as_ref().map_or_else(||layer_core::raster::ContentName::fresh().into(),|ticket|ticket.version().clone())).certified(delta)}),
                coverage.map(|write|MaterialPublication {kind:MaterialOutputKind::Coverage,coordinate:job.coordinate,preview:coverage_ticket.clone(),input:intent,
                    encoding:write.encoded(coverage_ticket.as_ref().map_or_else(||layer_core::raster::ContentName::fresh().into(),|ticket|ticket.version().clone()))}),
            ];
            dispatches.push(Dispatch {entry,output,sources,coordinate:job.coordinate,record_offset:self.material_records.offset(record),extent:job_extent(&batch.style,job.coordinate).map(|side|side.div_ceil(block))});
            publications.extend(next_publications.into_iter().flatten());
        }
        self.encode_transport(encoder, batch_index, batch, &dispatches);
        let actual=encoder.submission();written.extend(publications.drain(..).map(|publication:MaterialPublication|publication.encoded(&actual)));
        self.publish_material(batch,written)
    }

    fn transport_sources(
        &mut self,
        encoder: &mut crate::submission::CommandEncoder,
        batch_index: usize,
        batch: &DabBatch,
        coordinate: [u32; 2],
        target: BrushEncodingTarget,
        intent: &crate::raster::contents::Intent,
    ) -> Result<crate::bindings::MaterialSources, GpuRasterError> {
        let timing = self.telemetry.enabled;
        let started = timing.then(web_time::Instant::now);
        let sources = self.material_bind_group(batch,batch_index, coordinate, target, intent, None, None, encoder)?;
        self.metrics.material_cpu_ms[4] += elapsed(started);
        Ok(sources)
    }

    fn encode_transport(&mut self, encoder: &mut crate::submission::CommandEncoder, batch_index: usize, batch: &DabBatch, dispatches: &[Dispatch]) {
        if dispatches.is_empty() {
            return;
        }
        let started = self.telemetry.enabled.then(web_time::Instant::now);
        let texture_key = Self::texture_set_key(&batch.style);
        let textures = &self.texture_sets.iter().find(|set| set.key == texture_key).unwrap().bind_group;
        let style_offset = batch_index as u32 * self.style_stride as u32;
        let [width, height] = WORKGROUP;
        let pass = encoder.compute_pass();
        pass.set_bind_group(3, textures, &[]);
        for dispatch in dispatches {
            pass.set_pipeline(self.pipelines.destination_material.kernel(&batch.style, dispatch.entry));
            pass.set_bind_group(0, &dispatch.output, &[style_offset]);
            pass.set_bind_group(1, self.paint_target_binding(&batch.style), &[self.layer_target_offset(batch.target, dispatch.coordinate)]);
            pass.set_bind_group(2, &dispatch.sources, &[dispatch.record_offset]);
            pass.dispatch_workgroups(dispatch.extent[0].div_ceil(width), dispatch.extent[1].div_ceil(height), 1);
        }
        self.metrics.material_cpu_ms[3] += elapsed(started);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::DefaultBrushPreset as Preset;

    #[test]
    fn selecting_a_transported_brush_compiles_only_its_page_kernels() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        for (preset, expected) in [(Preset::Smudge, 2), (Preset::NaturalBlender, 2), (Preset::ScatterBlender, 2), (Preset::DitherBlender, 2)] {
            let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
            renderer.shader_idle(false, false);
            let brush = layer_core::default_brush(preset);
            renderer.prepare_startup(&document, &brush, false).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("{preset:?} preparation timed out"));
            let ready = renderer.pipelines.destination_material.kernels.values().filter(|p| p.ready()).count();
            assert_eq!(ready, expected, "{preset:?} first ink waits only for its commit and prediction kernels");
        }
    }

    #[test]
    fn only_brushes_that_need_the_paper_or_lift_compile_those_kernels() {
        for preset in layer_core::DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            if !transported(&style) { continue; }
            let chosen = blender(&style);
            assert!(blenders().contains(&chosen), "{preset:?} has a kernel");
            assert_eq!(chosen.lift, brush.blender.lift > 0.0, "{preset:?} lifts only when it sets a lift");
            assert_eq!(chosen.paper, brush.blender.kind.touches_paper() && brush.grain.as_ref().is_some_and(|grain| grain.depth > 0.0),
                "{preset:?} reads the paper only with Texture strength");
        }
    }

    #[test]
    fn transport_kernels_declare_the_workgroup_they_are_dispatched_with() {
        let [width, height] = WORKGROUP;
        assert_eq!([PAGE_SIZE % width, PAGE_SIZE % height], [0; 2]);
        for contact in [0, 128, u32::MAX] {
            for blender in blenders() {
                for (entries, entry_points) in modules(blender) {
                    let source = dry_material::material_source(Default::default(), crate::pipeline_device::float_sampling_wgsl(true),
                        entries, contact, MaterialOperation::Smudge);
                    let module = naga::front::wgsl::parse_str(&source).unwrap();
                    for entry in entry_points {
                        let kernel = module.entry_points.iter().find(|e| e.name == entry.name()).unwrap();
                        assert_eq!(kernel.workgroup_size, [width, height, 1], "{contact:#x} {entry:?} {blender:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn destination_contact_specialization_selects_zero_uniform_and_dynamic_flags() {
        let renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let transport = &renderer.pipelines.destination_material;
        let dither = layer_render::DabStyle::for_brush(
            &layer_core::default_brush(Preset::DitherBlender),
            layer_core::StrokeTool::Brush,
        );
        let mut uniform = layer_render::DabStyle::for_brush(
            &layer_core::default_brush(Preset::Smudge),
            layer_core::StrokeTool::Brush,
        );
        let mut real_contact = uniform.clone();
        uniform.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
        real_contact.contact = Some(layer_core::BrushContact::default());

        for (style, entry, expected_flags) in [
            (&dither, Entry::Coverage, 0u32),
            (&uniform, Entry::Coverage, 128u32),
            (&real_contact, Entry::Color, u32::MAX),
        ] {
            assert_eq!(contact_flags(style), expected_flags);
            let b = blender(style);
            let expected_key = (expected_flags, false, entry, b.kind as u8, b.paper, b.lift, b.cells, b.pigment);
            assert!(std::ptr::eq(
                transport.kernel(style, entry),
                &transport.kernels[&expected_key],
            ));
            let source = dry_material::material_source(
                Default::default(),
                crate::pipeline_device::float_sampling_wgsl(true),
                Entries::Blend(b),
                expected_flags,
                MaterialOperation::Smudge,
            );
            if expected_flags == u32::MAX {
                assert!(source.contains("override CONTACT_FLAGS: u32 = 4294967295u;"));
            } else {
                assert!(source.contains(&format!("const CONTACT_FLAGS: u32 = {expected_flags}u;")));
            }
        }
    }
}
