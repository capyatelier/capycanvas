use super::*;
use layer_core::Rect;
use layer_render::{BrushStampRequest, MAX_BRUSH_STAMP_SIDE, MAX_STAMP_PAIRS_PER_SUBMISSION};
use std::collections::VecDeque;
use wgpu::util::DeviceExt;

pub(super) struct BrushStamps {
    layout: crate::bindings::Layout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: Vec<(u32, Deferred<wgpu::ComputePipeline>)>,
    pending: Option<stamp::StampPreview>,
}

fn pixel_footprint(dab:Dab,pixel:f32,swept:bool)->(Dab,f32) {
    let mut wide=dab;
    for radius in wide.radii.iter_mut().chain(wide.previous[..2].iter_mut().filter(|radius|**radius>0.)) {*radius=radius.max(0.5*pixel);}
    if pixel<=1. || (wide.radii==dab.radii && wide.previous==dab.previous) {return (dab,1.);}
    (wide,footprint_area(&dab,swept)/footprint_area(&wide,swept))
}

fn footprint_area(dab:&Dab,swept:bool)->f32 {
    let axes=[0,1].map(|i|if dab.previous[i]>0. {0.5*(dab.radii[i]+dab.previous[i])} else {dab.radii[i]}.max(0.005));
    let travel=if swept {dab.motion[0].hypot(dab.motion[1])} else {0.};
    let [cos,sin]=dab.rotation;
    let across=if travel>0. {
        let normal=[-dab.motion[1]/travel,dab.motion[0]/travel];
        (axes[0]*(normal[0]*cos+normal[1]*sin)).hypot(axes[1]*(normal[1]*cos-normal[0]*sin))
    } else {0.};
    std::f32::consts::PI*axes[0]*axes[1]+2.*across*travel
}

pub(crate) struct ContactStamp {
    id: u64,
    size: [u32; 2],
    pipeline: Deferred<wgpu::ComputePipeline>,
    textures: wgpu::BindGroup,
    bands: VecDeque<(wgpu::BindGroup, u32, u64)>,
    output: wgpu::Buffer,
    step: Option<submission::Submission>,
}

impl ContactStamp {
    pub(crate) fn step_done(&self) -> bool { self.step.as_ref().is_none_or(submission::Submission::complete) }
}

fn bands(bounds:Rect,[width,height]:[u32;2],extents:&[Rect])->Vec<([u32;2],Vec<u32>)> {
    let columns=(width/4) as usize;
    let scale=width as f32/(bounds.max.x-bounds.min.x);
    let spans:Vec<Option<[usize;2]>>=extents.iter().map(|extent|{
        let low=((extent.min.x-bounds.min.x)*scale-1.5).floor();
        let high=((extent.max.x-bounds.min.x)*scale+0.5).ceil();
        (high>=low.max(0.) && low<width as f32).then(||[low.max(0.) as usize/4,high.min(width as f32-1.) as usize/4])
    }).collect();
    let mut starts=vec![0u64;columns];
    let mut cover=vec![0i64;columns+1];
    for &[low,high] in spans.iter().flatten() {starts[low]+=1;cover[low]+=1;cover[high+1]-=1;}
    let cover:Vec<u64>=cover.iter().scan(0,|active,change|{*active+=change;Some(*active as u64)}).collect();
    let pairs=|groups:usize,count:u64|groups as u64*4*u64::from(height)*(count+1);
    let mut bands=Vec::new();
    let mut start=0;
    while start<columns {
        let (mut end,mut count)=(start+1,cover[start]);
        while end<columns && pairs(end+1-start,count+starts[end])<=MAX_STAMP_PAIRS_PER_SUBMISSION {count+=starts[end];end+=1;}
        let dabs=spans.iter().enumerate().filter(|(_,span)|span.is_some_and(|[low,high]|low<end && high>=start)).map(|(index,_)|index as u32).collect();
        bands.push(([start as u32,end as u32],dabs));
        start=end;
    }
    bands
}

fn shader_source(flags:u32) -> Cow<'static,str> {
    compose_wgsl(&[include_str!("brush_types.wgsl"),
        &include_str!("brush_textures.wgsl").replace("@group(3)","@group(1)"),
        &dry_material::coverage_source(flags),include_str!("brush_stamp.wgsl")])
}

impl BrushStamps {
    fn new(r: &WgpuRasterizer) -> Self {
        let entries=[0,1,2,3,4,5].map(|binding| bindings::buffer(binding,wgpu::ShaderStages::COMPUTE,
            match binding {1|4|5=>wgpu::BufferBindingType::Storage {read_only:true},3=>wgpu::BufferBindingType::Storage {read_only:false},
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
        if request.max_dabs().is_some_and(|max| request.dabs.len() > max)
            || request.bounds.is_empty() || width % 4 != 0
            || !(4..=MAX_BRUSH_STAMP_SIDE).contains(&width) || !(1..=MAX_BRUSH_STAMP_SIDE).contains(&height)
            || [request.bounds.min.x,request.bounds.min.y,request.bounds.max.x,request.bounds.max.y]
                .iter().any(|v|!v.is_finite())
            || request.shape_strength.is_some_and(|v|!(0.0..=1.0).contains(&v)) {return Err(GpuRasterError::InvalidImage);}
        if request.style.is_stamp() {
            let Some(pending) = r.request_stamp_preview(id, request)? else { return Ok(false); };
            self.pending = Some(pending);
            return Ok(true);
        }
        let step=[(request.bounds.max.x-request.bounds.min.x)/width as f32,(request.bounds.max.y-request.bounds.min.y)/height as f32];
        let (footprints,weights):(Vec<Dab>,Vec<f32>)=request.dabs.iter().map(|dab|pixel_footprint(*dab,step[0].max(step[1]),request.style.contact.is_some())).unzip();
        let completion=request.style.contact.is_some_and(|c|c.dry.is_some()) && footprints.iter().any(|d|d.is_completion());
        let fine=(request.style.contact.is_some_and(|c|c.dry.is_some_and(|d|d.corner==0.)) || completion)
            && footprints.iter().any(|d|(0..2).any(|i|0.5*(d.radii[i]+d.previous[i])<8.));
        let coarse=step[0].max(step[1])>1.;
        let flags=dry_material::style_flags(&request.style) & if coarse {!dry_material::HARD} else {!0}
            | if fine {16384} else {0}
            | if completion {dry_material::COMPLETION} else {0};
        let pipeline=if let Some(index)=self.pipelines.iter().position(|(key,_)|*key==flags) {
            self.pipelines.remove(index).1
        } else {
            let (device,layout)=(r.device.for_recipe(),self.pipeline_layout.clone());
            let shader_device=device.clone();
            let shader=Deferred::new(move||shader_device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label:Some("brush stamp"),source:wgpu::ShaderSource::Wgsl(dry_material::specialize_copies(dry_material::specialize_contact(shader_source(flags),flags),false)),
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
        let mut dabs:Vec<DabGpu>=footprints.iter().copied().map(DabGpu::from).collect();
        dry_material::prepare_geometry(&request.style,&mut dabs);
        let mut contacts=dab_bytes(&dabs).to_vec();
        contacts.resize(contacts.len().max(mem::size_of::<DabGpu>()),0);
        let bounds:Vec<Rect>=footprints.iter().map(|dab|dab.bounds()).collect();
        let mut extents:Vec<u8>=bounds.iter()
            .flat_map(|bounds|[bounds.min.x,bounds.min.y,bounds.max.x,bounds.max.y]).flat_map(f32::to_ne_bytes).collect();
        extents.resize(extents.len().max(4*mem::size_of::<f32>()),0);
        let bands=bands(request.bounds,request.size,&bounds);
        let mut entries:Vec<u8>=bands.iter().flat_map(|(_,dabs)|dabs).flat_map(|&dab|[dab,weights[dab as usize].to_bits()]).flat_map(u32::to_ne_bytes).collect();
        entries.resize(entries.len().max(2*mem::size_of::<u32>()),0);
        let grain=r.paper_style(&request.style);
        let textures=r.stamp_textures(&key,&grain.0,step)?;
        let style=StyleGpu::for_brush(request.size,&request.style,0,request.dabs.len() as u32,&r.device,grain);
        let shared=[(style_bytes(&style),wgpu::BufferUsages::UNIFORM),(contacts.as_slice(),wgpu::BufferUsages::STORAGE),
            (extents.as_slice(),wgpu::BufferUsages::STORAGE),(entries.as_slice(),wgpu::BufferUsages::STORAGE)].map(|(contents,usage)|
            r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label:Some("brush stamp input"),contents,usage,
            }));
        let output = r.create_stamp_output_buffer("brush stamp output", width, height);
        let mut first=0;
        let bands=bands.iter().map(|&([start,end],ref dabs)|{
            let params=[request.bounds.min.x.to_bits(),request.bounds.min.y.to_bits(),
                request.bounds.max.x.to_bits(),request.bounds.max.y.to_bits(),dabs.len() as u32,
                u32::from(request.shape_strength.is_some()),request.shape_strength.unwrap_or(1.).to_bits(),width,height,first,start,end-start];
            first+=dabs.len() as u32;
            let params=r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label:Some("brush stamp band"),contents:&params.iter().flat_map(|v|v.to_ne_bytes()).collect::<Vec<u8>>(),usage:wgpu::BufferUsages::UNIFORM,
            });
            let entries=[(0,&shared[0]),(1,&shared[1]),(2,&params),(3,&output),(4,&shared[2]),(5,&shared[3])]
                .map(|(binding,buffer)|wgpu::BindGroupEntry {binding,resource:buffer.as_entire_binding()});
            let group=r.device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("brush stamp"),layout:&self.layout,entries:&entries});
            (group,end-start,u64::from(end-start)*4*u64::from(height)*(dabs.len() as u64+1))
        }).collect();
        self.pending = Some(r.step_contact_stamp(Box::new(ContactStamp {id,size:request.size,pipeline,textures,bands,output,step:None})));
        Ok(true)
    }
}

impl WgpuRasterizer {
    fn stamp_textures(&self,key:&TextureSetKey,grain:&paper::Grain,step:[f32;2])->Result<wgpu::BindGroup,GpuRasterError> {
        let texture=self.texture_view(&key.grain)?.texture();
        let texels=[texture.width(),texture.height()];
        let rate=|i:usize|(grain.axes[i]*step[0]).hypot(grain.axes[i+2]*step[1])/grain.tile[i].max(1e-4)*texels[i] as f32;
        let level=(rate(0).max(rate(1)).max(1.).log2().round() as u32).min(texture.mip_level_count()-1);
        if level==0 {return Ok(self.texture_sets.iter().find(|set|set.key==*key).unwrap().bind_group.clone());}
        let grain_level=texture.create_view(&wgpu::TextureViewDescriptor {base_mip_level:level,mip_level_count:Some(1),..Default::default()});
        Ok(create_advanced_texture_bind_group(&self.device,&self.advanced_texture_layout,
            [self.texture_view(&key.primary)?,&grain_level],&self.brush_sampler))
    }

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
        self.read_stamp(encoder, id, [width, height, channels], &format!("{label} readback"), output)
    }
    fn read_stamp(
        &mut self,
        mut encoder: submission::CommandEncoder,
        id: u64,
        [width, height, channels]: [u32; 3],
        readback_label: &str,
        output: &wgpu::Buffer,
    ) -> crate::frame_demand::Delivery<ReadbackImage> {
        let size = u64::from(width * height * channels);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(readback_label),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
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
    fn step_contact_stamp(&mut self,mut stamp:Box<ContactStamp>)->stamp::StampPreview {
        if !stamp.step_done() {return stamp::StampPreview::Contact(stamp);}
        let mut encoder=submission::CommandEncoder::new(&self.device,&wgpu::CommandEncoderDescriptor {label:Some("brush stamp")});
        if let Some((group,columns,pairs))=stamp.bands.pop_front() {
            debug_assert!(pairs<=MAX_STAMP_PAIRS_PER_SUBMISSION || columns==1);
            #[cfg(test)] crate::test_support::record_brush_stamp_pairs(pairs);
            let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {label:Some("brush stamp"),timestamp_writes:None});
            pass.set_pipeline(&stamp.pipeline);
            pass.set_bind_group(0,&group,&[]);
            pass.set_bind_group(1,&stamp.textures,&[]);
            pass.dispatch_workgroups(columns.div_ceil(16),stamp.size[1].div_ceil(4),1);
        }
        if !stamp.bands.is_empty() {
            stamp.step=Some(encoder.submission());
            self.last_submission=encoder.submit(&self.queue);
            return stamp::StampPreview::Contact(stamp);
        }
        let [width,height]=stamp.size;
        stamp::StampPreview::Reading(self.read_stamp(encoder,stamp.id,[width,height,1],"brush stamp readback",&stamp.output))
    }
    pub(super) fn start_brush_stamp(&mut self,id:u64,request:&BrushStampRequest)->Result<bool,GpuRasterError> {
        let mut stamps=self.brush_stamps.take().unwrap_or_else(||BrushStamps::new(self));
        let result=stamps.request(self,id,request);self.brush_stamps=Some(stamps);result
    }
    pub(super) fn abort_brush_stamp(&mut self) {
        if let Some(stamp::StampPreview::Swatch(sw)) = self.brush_stamps.as_mut().and_then(|s| s.pending.take()) { self.stamp.recycle_swatch(sw); }
    }
    pub(super) fn brush_stamp_pending(&self)->bool {self.brush_stamps.as_ref().is_some_and(|stamps|stamps.pending.is_some())}
    pub(super) fn brush_stamp_ready(&self)->bool {self.brush_stamps.as_ref().is_some_and(|stamps|stamps.pending.as_ref().is_some_and(stamp::StampPreview::ready))}
    pub(super) fn brush_stamp_arrived(&self)->bool {
        matches!(self.brush_stamps.as_ref().and_then(|s| s.pending.as_ref()), Some(stamp::StampPreview::Reading(delivery)) if delivery.arrived())
    }
    pub fn take_arrived_brush_stamp(&mut self)->Option<Result<ReadbackImage,GpuRasterError>> {
        let stamps = self.brush_stamps.as_mut()?;
        let stamp::StampPreview::Reading(delivery) = stamps.pending.as_ref()? else { return None };
        let result = delivery.take()?;
        stamps.pending = None;
        Some(result)
    }
    pub(super) fn poll_brush_stamp(&mut self)->Option<Result<ReadbackImage,GpuRasterError>> {
        if let Some(result) = self.take_arrived_brush_stamp() { return Some(result); }
        let preview=match self.brush_stamps.as_mut()?.pending.take()? {
            stamp::StampPreview::Contact(contact)=>self.step_contact_stamp(contact),
            preview=>self.step_stamp_preview(preview),
        };
        self.brush_stamps.as_mut()?.pending=Some(preview);
        self.take_arrived_brush_stamp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{DefaultBrushPreset, Point, Rect, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool};
    use layer_render::MAX_BRUSH_PAD_DABS;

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
                let swept_dabs = dabs.iter().filter(|d| !d.is_second_tip()).fold(Rect::EMPTY, |b, d| b.union(d.bounds()));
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
                    shape_strength: brush.moves_paint_only().then_some(1.0),
                    size: [width, height],
                    colored_ground: None,
                    pad: true,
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
                        let a = if img.stride == width * 4 {
                            img.bytes[(y * img.stride + x * 4 + 3) as usize]
                        } else {
                            img.bytes[(y * img.stride + x) as usize]
                        };
                        if a > 4 {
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

    #[test]
    fn a_dense_contact_preview_submits_its_columns_in_bounded_bands() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            1600,
            320,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let brush = layer_core::BrushSnapshot { diameter: 40., ..layer_core::default_brush(DefaultBrushPreset::GPen) };
        let points: Vec<StrokePoint> = (0..=64)
            .map(|i| StrokePoint {
                position: Point { x: 40. + 1520. * i as f32 / 64., y: 160. + 90. * (i as f32 * 0.3).sin() },
                pressure: 1.,
                tilt: [0.; 2],
                twist: 0.,
                elapsed_micros: i * 4000,
            })
            .collect();
        let stroke = Stroke::new(StrokeId(1), doc.working.target.unwrap(), StrokeTool::Brush, brush.clone(), std::sync::Arc::from(points)).unwrap();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, doc.composition().color.space, &mut dabs);
        dabs.truncate(MAX_BRUSH_PAD_DABS);
        let size = [732, 128];
        let request = BrushStampRequest {
            style: layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush),
            dabs,
            bounds: Rect { min: Point { x: 0., y: 0. }, max: Point { x: 1600., y: 320. } },
            shape_strength: None,
            size,
            colored_ground: None,
            pad: false,
        };
        assert!(!request.style.is_stamp());
        let whole = u64::from(size[0] * size[1]) * (request.dabs.len() as u64 + 1);
        assert!(whole > MAX_STAMP_PAIRS_PER_SUBMISSION);
        crate::test_support::take_brush_stamp_pairs();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !r.request_brush_stamp(1, &request).unwrap() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let image = loop {
            if let Some(image) = r.take_brush_stamp() { break image.unwrap(); }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let pairs = crate::test_support::take_brush_stamp_pairs();
        assert!(pairs.iter().all(|&band| band <= MAX_STAMP_PAIRS_PER_SUBMISSION),
            "a brush preview submission evaluated more than {MAX_STAMP_PAIRS_PER_SUBMISSION} pixel-dab pairs: {pairs:?}");
        assert!(pairs.iter().sum::<u64>() < whole, "the bands evaluated {} of {whole} pixel-dab pairs", pairs.iter().sum::<u64>());
        assert!(image.bytes.iter().filter(|&&alpha| alpha > 128).count() > (size[0] * size[1] / 20) as usize);
    }
}
