use super::*;
use layer_render::{BrushStampRequest, MAX_BRUSH_PAD_DABS, MAX_BRUSH_STAMP_SIDE};
use wgpu::util::DeviceExt;

pub(super) struct BrushStamps {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: Vec<(u32, Deferred<wgpu::ComputePipeline>)>,
    pending: Option<stamp::StampPreview>,
}

fn shader_source(flags:u32) -> Cow<'static,str> {
    compose_wgsl(&[include_str!("brush_types.wgsl"),
        &include_str!("brush_textures.wgsl").replace("@group(3)","@group(1)"),
        &dry_material::coverage_source(flags),include_str!("brush_stamp.wgsl")])
}

impl BrushStamps {
    fn new(r: &WgpuRasterizer) -> Self {
        let entries=[0,1,2,3,4].map(|binding| bindings::buffer(binding,wgpu::ShaderStages::COMPUTE,
            match binding {1|4=>wgpu::BufferBindingType::Storage {read_only:true},3=>wgpu::BufferBindingType::Storage {read_only:false},
                _=>wgpu::BufferBindingType::Uniform},false,None));
        let layout=bindings::layout(&r.device,"brush stamp",&entries);
        let pipeline_layout=r.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label:Some("brush stamp"),bind_group_layouts:&[Some(&layout),Some(&r.advanced_texture_layout)],immediate_size:0,
        });
        Self {layout,pipeline_layout,pipelines:Vec::new(),pending:None}
    }

    fn request(&mut self,r:&mut WgpuRasterizer,id:u64,request:&BrushStampRequest)->Result<bool,GpuRasterError> {
        if self.pending.is_some() {return Ok(false);}
        let [width,height]=request.size;
        if request.dabs.len()>MAX_BRUSH_PAD_DABS || request.bounds.is_empty() || width%4!=0 || !(4..=MAX_BRUSH_STAMP_SIDE).contains(&width) || !(1..=MAX_BRUSH_STAMP_SIDE).contains(&height)
            || [request.bounds.min.x,request.bounds.min.y,request.bounds.max.x,request.bounds.max.y]
                .iter().any(|v|!v.is_finite())
            || request.shape_strength.is_some_and(|v|!(0.0..=1.0).contains(&v)) {return Err(GpuRasterError::InvalidImage);}
        if request.style.is_stamp() {
            let Some(pending) = r.request_stamp_preview(id, request)? else { return Ok(false); };
            self.pending = Some(pending);
            return Ok(true);
        }
        let completion=request.style.contact.is_some_and(|c|c.dry.is_some()) && request.dabs.iter().any(|d|d.is_completion());
        let fine=(request.style.contact.is_some_and(|c|c.dry.is_some_and(|d|d.corner==0.)) || completion)
            && request.dabs.iter().any(|d|(0..2).any(|i|0.5*(d.radii[i]+d.previous[i])<8.));
        let flags=dry_material::contact_flags(request.style.contact)
            | if request.style.rendering.accumulation==BrushAccumulation::Uniform {128} else {0}
            | if fine {16384} else {0}
            | if completion {dry_material::COMPLETION} else {0};
        let pipeline=if let Some(index)=self.pipelines.iter().position(|(key,_)|*key==flags) {
            self.pipelines.remove(index).1
        } else {
            let (device,layout)=(r.device.for_recipe(),self.pipeline_layout.clone());
            let shader_device=device.clone();
            let shader=Deferred::new(move||shader_device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label:Some("brush stamp"),source:wgpu::ShaderSource::Wgsl(dry_material::specialize_contact(shader_source(flags),flags)),
            }));
            Deferred::pipeline(move |mode|mode.compute(&device,&wgpu::ComputePipelineDescriptor {
                label:Some("brush stamp"),layout:Some(&layout),module:&shader,entry_point:Some("stamp"),
                compilation_options:Default::default(),cache:None,
            }))
        };
        if self.pipelines.len()==8 {self.pipelines.remove(0);}
        self.pipelines.push((flags,pipeline.clone()));
        if !r.background_pipeline_ready(&pipeline) || !r.paper_ready(&request.style, startup::OTHER)? {return Ok(false);}
        let key=r.ensure_texture_set(&request.style)?;
        let mut dabs:Vec<DabGpu>=request.dabs.iter().copied().map(DabGpu::from).collect();
        dry_material::prepare_geometry(&request.style,&mut dabs);
        let mut contacts=dab_bytes(&dabs).to_vec();
        contacts.resize(contacts.len().max(mem::size_of::<DabGpu>()),0);
        let mut extents:Vec<u8>=request.dabs.iter().map(|dab|dab.bounds())
            .flat_map(|bounds|[bounds.min.x,bounds.min.y,bounds.max.x,bounds.max.y]).flat_map(f32::to_ne_bytes).collect();
        extents.resize(extents.len().max(4*mem::size_of::<f32>()),0);
        let style=StyleGpu::for_brush(request.size,&request.style,0,request.dabs.len() as u32,&r.device,r.paper_style(&request.style));
        let params=[request.bounds.min.x.to_bits(),request.bounds.min.y.to_bits(),
            request.bounds.max.x.to_bits(),request.bounds.max.y.to_bits(),request.dabs.len() as u32,
            u32::from(request.shape_strength.is_some()),request.shape_strength.unwrap_or(1.).to_bits(),width,height,0,0,0];
        let params:Vec<u8>=params.iter().flat_map(|v|v.to_ne_bytes()).collect();
        let inputs=[(style_bytes(&style),wgpu::BufferUsages::UNIFORM),(contacts.as_slice(),wgpu::BufferUsages::STORAGE),
            (params.as_slice(),wgpu::BufferUsages::UNIFORM),(extents.as_slice(),wgpu::BufferUsages::STORAGE)].map(|(contents,usage)|
            r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label:Some("brush stamp input"),contents,usage,
            }));
        let output = r.create_stamp_output_buffer("brush stamp output", width, height);
        let mut entries:Vec<_>=inputs.iter().zip([0,1,2,4]).map(|(buffer,binding)|wgpu::BindGroupEntry {
            binding,resource:buffer.as_entire_binding(),
        }).collect();
        entries.push(wgpu::BindGroupEntry {binding:3,resource:output.as_entire_binding()});
        let binding=r.device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("brush stamp"),layout:&self.layout,entries:&entries});
        let group1 = r.texture_sets.iter().find(|set|set.key==key).unwrap().bind_group.clone();
        self.pending = Some(stamp::StampPreview::Reading(r.dispatch_stamp_readback(id, [width, height, 1], "brush stamp", &[(&*pipeline, &binding, &group1)], &output)));
        Ok(true)
    }
}

impl WgpuRasterizer {
    pub(super) fn create_stamp_output_buffer(&self, label: &str, width: u32, height: u32) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(width * height),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_stamp_readback(
        &mut self,
        id: u64,
        [width, height, channels]: [u32; 3],
        label: &str,
        passes: &[(&wgpu::ComputePipeline, &wgpu::BindGroup, &wgpu::BindGroup)],
        output: &wgpu::Buffer,
    ) -> crate::frame_demand::Delivery<ReadbackImage> {
        let size = u64::from(width * height * channels);
        let readback_label = format!("{label} readback");
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(&readback_label),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = submission::CommandEncoder::new(
            &self.device,
            &wgpu::CommandEncoderDescriptor { label: Some(label) },
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: None,
            });
            for &(pipeline, group0, group1) in passes {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, group1, &[]);
                pass.dispatch_workgroups((width / 4).div_ceil(64), height, 1);
            }
        }
        encoder.copy_buffer_to_buffer(output, 0, &readback, 0, size);
        self.last_submission = encoder.submit(&self.queue);
        let (tx, delivery) = crate::frame_demand::Delivery::channel(self.device.loss());
        raster::map_then(
            &self.device,
            None,
            &readback,
            size,
            move |data| {
                Ok(ReadbackImage {
                    request_id: id,
                    width,
                    height,
                    stride: width * channels,
                    bytes: data.to_vec(),
                })
            },
            move |result| {
                let _ = tx.send(result);
            },
        );
        delivery
    }
    pub(super) fn start_brush_stamp(&mut self,id:u64,request:&BrushStampRequest)->Result<bool,GpuRasterError> {
        let mut stamps=self.brush_stamps.take().unwrap_or_else(||BrushStamps::new(self));
        let result=stamps.request(self,id,request);self.brush_stamps=Some(stamps);result
    }
    pub(super) fn brush_stamp_pending(&self)->bool {self.brush_stamps.as_ref().is_some_and(|stamps|stamps.pending.is_some())}
    pub(super) fn brush_stamp_ready(&self)->bool {self.brush_stamps.as_ref().is_some_and(|stamps|stamps.pending.as_ref().is_some_and(stamp::StampPreview::ready))}
    pub(super) fn poll_brush_stamp(&mut self)->Option<Result<ReadbackImage,GpuRasterError>> {
        let preview=self.brush_stamps.as_mut()?.pending.take()?;
        let preview=self.step_stamp_preview(preview);
        if let stamp::StampPreview::Reading(delivery)=&preview && let Some(result)=delivery.take() {return Some(result);}
        self.brush_stamps.as_mut()?.pending=Some(preview);None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{DefaultBrushPreset, Point, Rect, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool};

    #[test]
    fn stamp_uses_valid_shared_coverage() {
        let module=naga::front::wgsl::parse_str(&super::shader_source(u32::MAX)).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::all()).validate(&module).unwrap();
    }

    #[test]
    fn every_stamp_preset_pad_preview_covers_its_stroke_extent() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            512,
            512,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let paper_surface = std::sync::Arc::new(doc.paper(doc.working.target));
        let aspect = 4.8_f32;
        let width = 1024u32;
        let height = (width as f32 / aspect).round() as u32;
        let samples = 160usize;
        let target = doc.working.target.unwrap_or(SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID));
        let mut req_id = 1u64;

        for preset in DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            if !brush.is_stamp() {
                continue;
            }
            let pad_height = brush.diameter.max(1.0) * 3.5;
            let pad_width = pad_height * aspect;
            for drawn in [false, true] {
                let points: Vec<StrokePoint> = if drawn {
                    (0..=12)
                        .map(|i| {
                            let t = i as f32 / 12.0;
                            StrokePoint {
                                position: Point {
                                    x: (0.15 + 0.7 * t) * pad_width,
                                    y: (0.5 + 0.3 * (t * std::f32::consts::TAU).sin()) * pad_height,
                                },
                                pressure: 1.0,
                                tilt: [std::f32::consts::FRAC_PI_4, 0.0],
                                twist: 0.0,
                                elapsed_micros: i as u32 * 4000,
                            }
                        })
                        .collect()
                } else {
                    (0..=samples)
                        .map(|i| {
                            let t = i as f32 / samples as f32;
                            let turn = std::f32::consts::TAU * t;
                            StrokePoint {
                                position: Point {
                                    x: (0.1 + 0.8 * t + 0.16 * turn.sin()) * pad_width,
                                    y: (0.5 + 0.28 * turn.cos()) * pad_height,
                                },
                                pressure: 0.15 + 0.85 * (std::f32::consts::PI * t).sin(),
                                tilt: [std::f32::consts::FRAC_PI_4, 0.0],
                                twist: 0.0,
                                elapsed_micros: i as u32 * 4000,
                            }
                        })
                        .collect()
                };
                let stroke = Stroke::new(
                    StrokeId(req_id),
                    target,
                    StrokeTool::Brush,
                    brush.clone(),
                    std::sync::Arc::<[StrokePoint]>::from(points),
                )
                .unwrap();
                let mut dabs = Vec::new();
                layer_engine::DabGenerator::generate(&stroke, doc.composition().color.space, &mut dabs);
                dabs.truncate(MAX_BRUSH_PAD_DABS);
                assert!(!dabs.is_empty(), "{preset:?} generated no pad dabs (drawn={drawn})");
                let swept_dabs = dabs.iter().fold(Rect::EMPTY, |b, d| b.union(d.bounds()));
                let base_rect = if drawn {
                    Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: pad_width, y: pad_height } }
                } else {
                    Rect::EMPTY
                };
                let swept = swept_dabs.union(base_rect);
                let center = Point {
                    x: (swept.min.x + swept.max.x) * 0.5,
                    y: (swept.min.y + swept.max.y) * 0.5,
                };
                let bh = ((swept.max.x - swept.min.x) / aspect)
                    .max(swept.max.y - swept.min.y)
                    .max(1.0)
                    * 1.08;
                let half = Point { x: bh * aspect * 0.5, y: bh * 0.5 };
                let bounds = Rect {
                    min: Point { x: center.x - half.x, y: center.y - half.y },
                    max: Point { x: center.x + half.x, y: center.y + half.y },
                };
                let mut style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
                if brush.grain.is_some() {
                    style.paper = Some(layer_core::paper::PaperBinding {
                        surface: paper_surface.clone(),
                        target_offset: [0; 2],
                    });
                }
                let req = BrushStampRequest {
                    style,
                    dabs: dabs.clone(),
                    bounds,
                    shape_strength: (preset == DefaultBrushPreset::Eraser).then_some(1.0),
                    size: [width, height],
                    colored_ground: false,
                };
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
                while !r.request_brush_stamp(req_id, &req).unwrap() {
                    assert!(std::time::Instant::now() < deadline, "{preset:?} pad preview timeout");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                let img = loop {
                    if let Some(res) = r.take_brush_stamp() {
                        break res.unwrap();
                    }
                    assert!(std::time::Instant::now() < deadline, "{preset:?} pad readback timeout");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                };
                let mut min_x = width;
                let mut max_x = 0u32;
                for y in 0..height {
                    for x in 0..width {
                        if img.bytes[(y * width + x) as usize] > 4 {
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                        }
                    }
                }
                let expected_span = (swept_dabs.max.x - swept_dabs.min.x) / (bounds.max.x - bounds.min.x) * width as f32;
                let actual_span = max_x.saturating_sub(min_x) as f32;
                assert!(
                    actual_span >= expected_span * 0.85,
                    "{preset:?} pad preview (drawn={drawn}) covered only {actual_span:.0}px ({min_x}..{max_x}) of expected {expected_span:.0}px (dabs={})",
                    dabs.len()
                );
                req_id += 1;
            }
        }
    }
}
