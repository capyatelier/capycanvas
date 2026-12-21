//! Native linear coverage for masks, stroke coverage and wet-state planes.
//! Packed buffers keep native payloads at one/two bytes per pixel without
//! requiring optional single-channel integer storage texture formats.
use super::{MAX_BATCH_TILES, buffer_entry};
use crate::{GpuRasterError, PipelineDevice};
use layer_core::color::{AlphaAssociation, SampleDepth, PixelDescriptor, TransferEncoding};

/// Exact native coverage restored into a private R32Float working candidate.
pub struct NativeScalarRestore<'a> {
    pub blob: &'a std::sync::Arc<layer_core::raster::TileBlob>,
    pub working: &'a wgpu::Texture,
}
impl crate::WgpuRasterizer {
    /// Cold restore work shares the source/raster upload ceiling. Call outside
    /// input handling. No live page or revision is replaced here; discard all
    /// private candidates on error, including any earlier drained batches.
    #[cfg(not(target_arch="wasm32"))]
    pub fn restore_native_scalars(
        &mut self,
        requests: &[NativeScalarRestore<'_>],
    ) -> Result<(), GpuRasterError> {
        if requests.len() > MAX_BATCH_TILES {
            return Err(GpuRasterError::Color(
                "Too many native scalar restorations".into(),
            ));
        }
        for (i, r) in requests.iter().enumerate() {
            let d = r.blob.descriptor;
            if d.sample != layer_core::color::SampleType::Unsigned
                || !scalar_dimensions(r.working)
                || !r.working.usage().contains(wgpu::TextureUsages::COPY_DST)
                || requests[..i].iter().any(|old| old.working == r.working)
                || d.channels != 1
                || !matches!(d.bits_per_channel, 8 | 16)
                || d.encoding != TransferEncoding::Linear
                || d.alpha != AlphaAssociation::None
            {
                return Err(GpuRasterError::Color(
                    "Invalid native scalar restoration".into(),
                ));
            }
        }
        if requests.is_empty() {
            return Ok(());
        }
        self.submit_restore(|r, scene, encoder| scene.restore_native_scalars(r, requests, encoder))
    }
}
pub(crate) const COVERAGE_TILE_BYTES: u64 = 256 * 256 * 4;
pub(crate) fn upload_coverage(
    r: &mut crate::WgpuRasterizer,
    encoder: &mut crate::submission::CommandEncoder,
    working: &wgpu::Texture,
    depth: SampleDepth,
    samples: &[u8],
    class: crate::residency::Class,
) -> Result<(), GpuRasterError> {
    let step = depth.bytes();
    let channels = samples.len() / (256 * 256 * step);
    if depth.is_float() || !matches!(channels, 1 | 4) || samples.len() != 256 * 256 * channels * step {
        return Err(GpuRasterError::Color("Invalid native coverage samples".into()));
    }
    let reservation = r.reserve_upload(class, COVERAGE_TILE_BYTES).ok_or(GpuRasterError::NotReady)?;
    let maximum = depth.maximum() as f32;
    r.uploads.write_texture(encoder, working, 1024, |mapped| {
        let mut row = [0u8; 1024];
        for (y, source) in samples.chunks_exact(256 * channels * step).enumerate() {
            for (target, sample) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.chunks_exact(channels * step))
            {
                let code = if step == 1 {
                    f32::from(sample[0])
                } else {
                    f32::from(u16::from_le_bytes([sample[0], sample[1]]))
                };
                *target = (code / maximum).to_le_bytes();
            }
            mapped.slice(y * 1024..(y + 1) * 1024).copy_from_slice(&row);
        }
    })?;
    r.charge_upload(encoder, reservation, COVERAGE_TILE_BYTES)?;
    Ok(())
}

/// Private publication candidates. Initialize both outputs from the previous
/// revision before partial writes. NaN stores as zero; coverage clamps to 0–1.
pub struct NativeScalarRequest<'a> {
    pub working: &'a wgpu::Texture,
    /// Exactly 256×256 native samples, little-endian, packed into storage words.
    pub encoded: &'a wgpu::Buffer,
    pub canonical: &'a wgpu::Texture,
    pub depth: SampleDepth,
    pub region: [u32; 4],
}
impl NativeScalarRequest<'_> {
    pub fn descriptor(&self) -> PixelDescriptor {
        PixelDescriptor {
            sample: layer_core::color::SampleType::Unsigned,
            channels: 1,
            bits_per_channel: self.depth.bits(),
            encoding: TransferEncoding::Linear,
            alpha: AlphaAssociation::None,
        }
    }
}
pub struct NativeScalarBatch {
    jobs: Vec<(wgpu::BindGroup, usize, u32, [u32; 3])>,
}
impl NativeScalarBatch {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}
pub struct NativeScalarEncoder {
    in_place: bool,
    comparison_scratch: wgpu::Buffer,
    layouts: Vec<crate::bindings::Layout>,
    pub(crate) pipelines: Vec<crate::Deferred<wgpu::ComputePipeline>>,
    tiles_per_dispatch: usize,
    full_parameters: wgpu::Buffer,
    parameter_stride: u32,
}
impl NativeScalarEncoder {
    pub(crate) fn private_pipeline(&self, count: usize) -> crate::Deferred<wgpu::ComputePipeline> {
        self.pipelines[count.min(self.tiles_per_dispatch) - 1].clone()
    }

    pub(crate) fn with_device(device: &PipelineDevice) -> Self {
        Self::with_mode(device, false)
    }
    /// Each invocation owns every pixel of one complete packed native word.
    pub(crate) fn in_place(device: &PipelineDevice) -> Self {
        assert!(
            device
                .features()
                .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        );
        Self::with_mode(device, true)
    }
    fn with_mode(device: &PipelineDevice, in_place: bool) -> Self {
        let bindings = if in_place { 2 } else { 3 };
        let tiles_per_dispatch = 2usize
            .min(device.limits().max_sampled_textures_per_shader_stage as usize)
            .min(device.limits().max_storage_textures_per_shader_stage as usize)
            .min(
                device
                    .limits()
                    .max_storage_buffers_per_shader_stage
                    .saturating_sub(1) as usize,
            );
        assert!(tiles_per_dispatch > 0);
        let mut layouts = Vec::new();
        let mut pipelines = Vec::new();
        for count in 1..=tiles_per_dispatch {
            let mut entries = Vec::new();
            let mut textures = String::new();
            let mut loads = String::new();
            let mut load_words = String::new();
            let mut store_words = String::new();
            let mut stores = String::new();
            for i in 0..count as u32 {
                let base = i * bindings;
                if in_place {
                    entries.push(crate::bindings::storage_texture(
                        base,
                        wgpu::ShaderStages::COMPUTE,
                        wgpu::TextureFormat::R32Float,
                        wgpu::StorageTextureAccess::ReadWrite,
                    ));
                    textures.push_str(&format!("@group(0) @binding({base}) var working{i}:texture_storage_2d<r32float,read_write>;\n"));
                    loads.push_str(&format!(
                        "case {i}u: {{ return textureLoad(working{i},pixel).r; }}\n"
                    ));
                } else {
                    entries.push(super::sampled_entry(base));
                    entries.push(super::storage_texture_entry(
                        base + 2,
                        wgpu::TextureFormat::R32Float,
                    ));
                    textures.push_str(&format!("@group(0) @binding({base}) var working{i}:texture_2d<f32>;\n@group(0) @binding({}) var canonical{i}:texture_storage_2d<r32float,write>;\n", base + 2));
                    loads.push_str(&format!(
                        "case {i}u: {{ return textureLoad(working{i},pixel,0).r; }}\n"
                    ));
                }
                entries.push(buffer_entry(
                    base + 1,
                    wgpu::BufferBindingType::Storage { read_only: false },
                    false,
                    65536,
                ));
                textures.push_str(&format!(
                    "@group(0) @binding({}) var<storage,read_write> encoded{i}:array<u32>;\n",
                    base + 1
                ));
                load_words.push_str(&format!("case {i}u: {{ return encoded{i}[address]; }}\n"));
                store_words.push_str(&format!("case {i}u: {{ encoded{i}[address]=word; }}\n"));
                let destination = if in_place { "working" } else { "canonical" };
                stores.push_str(&format!(
                    "case {i}u: {{ textureStore({destination}{i},pixel,value); }}\n"
                ));
            }
            let shared = count as u32 * bindings;
            entries.push(buffer_entry(shared, wgpu::BufferBindingType::Uniform, true, 32));
            entries.push(buffer_entry(shared+1,wgpu::BufferBindingType::Storage {read_only:false},false,count as u64*super::comparison::STRIDE));
            textures.push_str(&format!("@group(0) @binding({}) var<storage,read_write> canonical_changes:array<atomic<u32>>;\n",shared+1));
            let layout = crate::bindings::layout(device, "native scalar encoder inputs", &entries);
            let body = include_str!("scalar.wgsl")
                .replace("TEXTURES", &textures)
                .replace("LOAD_WORDS", &load_words)
                .replace("STORE_WORDS", &store_words)
                .replace("LOADS", &loads)
                .replace("STORES", &stores)
                .replace("SETTINGS_BINDING", &shared.to_string());
            let source = format!(
                "{}\n{}\n{}",
                include_str!("coverage.wgsl"),
                include_str!("validity.wgsl"),
                body
            );
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("native scalar writeback"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            pipelines.push(crate::Deferred::compute(device, "native scalar writeback", &pipeline_layout, &crate::Deferred::wgsl(device, "native scalar writeback", source), "main"));
            layouts.push(layout);
        }
        let records = [SampleDepth::U8, SampleDepth::U16].map(|depth| {
            [
                depth.maximum(),
                4 / depth.bytes() as u32,
                reciprocal(depth).to_bits(),
                0,
                0,
                0,
                256,
                256,
            ]
        });
        let compared=records.iter().copied().map(|mut record| {record[3]=1;record});
        let records=records.iter().copied().chain(compared).collect::<Vec<_>>();
        let (full_parameters, parameter_stride) = super::full_parameters(device, &records);
        Self {
            in_place,
            comparison_scratch: super::comparison::scratch(device),
            layouts,
            pipelines,
            tiles_per_dispatch,
            full_parameters,
            parameter_stride,
        }
    }
    pub(crate) fn storage_bytes(&self) -> u64 {
        self.full_parameters.size()+self.comparison_scratch.size()
    }
    pub(crate) fn prepare(
        &self,
        device: &wgpu::Device,
        requests: &[NativeScalarRequest<'_>],
        views: &mut crate::native_tiles::PublicationViews,
    ) -> Result<NativeScalarBatch, GpuRasterError> {
        self.prepare_compared(device,requests,views,None)
    }
    pub(crate) fn prepare_compared(
        &self,device:&wgpu::Device,requests:&[NativeScalarRequest<'_>],
        views:&mut crate::native_tiles::PublicationViews,
        comparison:Option<&super::comparison::CanonicalComparisons>,
    )->Result<NativeScalarBatch,GpuRasterError> {
        if comparison.is_some_and(|c|c.len()!=requests.len() || requests.iter().any(|r|r.region!=[0,0,256,256])) {return Err(GpuRasterError::InvalidExtent);}
        if requests.len() > MAX_BATCH_TILES {
            return Err(GpuRasterError::Color(
                "Too many native scalar tiles in one batch".into(),
            ));
        }
        for (i, r) in requests.iter().enumerate() {
            validate(r, self.in_place)?;
            if requests[..i].iter().any(|old| {
                old.encoded == r.encoded
                    || old.canonical == r.canonical
                    || old.working == r.canonical
                    || old.canonical == r.working
            }) {
                return Err(GpuRasterError::Color(
                    "Aliased native scalar publication candidates".into(),
                ));
            }
        }
        if requests.is_empty() {
            return Ok(NativeScalarBatch {
                jobs: Vec::new(),
            });
        }
        let full = requests.iter().all(|r| r.region == [0, 0, 256, 256]);
        let stride = self.parameter_stride;
        let parameters = if full {
            self.full_parameters.clone()
        } else {
            let size = u64::from(stride) * requests.len() as u64;
            let parameters = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("batched native scalar parameters"),
                size,
                usage: wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: true,
            });
            {
                let mut bytes = parameters
                    .get_mapped_range_mut(..)
                    .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?;
                for (i, r) in requests.iter().enumerate() {
                    let values = [
                        r.depth.maximum(),
                        4 / r.depth.bytes() as u32,
                        reciprocal(r.depth).to_bits(),
                        u32::from(comparison.is_some()),
                        r.region[0],
                        r.region[1],
                        r.region[2],
                        r.region[3],
                    ];
                    let data: Vec<_> = values.into_iter().flat_map(u32::to_le_bytes).collect();
                    let start = i * stride as usize;
                    bytes.slice(start..start + 32).copy_from_slice(&data);
                }
            }
            parameters.unmap();
            parameters
        };
        let mut jobs = Vec::new();
        let mut first = 0;
        while first < requests.len() {
            let r = &requests[first];
            let count = requests[first..]
                .iter()
                .take(self.tiles_per_dispatch)
                .take_while(|next| next.region == r.region && next.depth == r.depth)
                .count();
            let tile_views: Vec<_> = requests[first..first + count]
                .iter()
                .map(|r| [views.get(r.working), views.get(r.canonical)])
                .collect();
            let bindings = if self.in_place { 2 } else { 3 };
            let mut entries = Vec::new();
            for (i, (request, views)) in requests[first..first + count]
                .iter()
                .zip(&tile_views)
                .enumerate()
            {
                entries.extend([
                    wgpu::BindGroupEntry {
                        binding: i as u32 * bindings,
                        resource: wgpu::BindingResource::TextureView(&views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: i as u32 * bindings + 1,
                        resource: request.encoded.as_entire_binding(),
                    },
                ]);
                if !self.in_place {
                    entries.push(wgpu::BindGroupEntry {
                        binding: i as u32 * bindings + 2,
                        resource: wgpu::BindingResource::TextureView(&views[1]),
                    });
                }
            }
            let shared = count as u32 * bindings;
            entries.push(wgpu::BindGroupEntry {
                binding: shared,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &parameters,
                    offset: 0,
                    size: wgpu::BufferSize::new(32),
                }),
            });
            entries.push(wgpu::BindGroupEntry {binding:shared+1,
                resource:wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer:comparison.map_or(&self.comparison_scratch,|c|c.buffer()),
                    offset:comparison.map_or(0,|c|c.offset()+first as u64*super::comparison::STRIDE),
                    size:wgpu::BufferSize::new(count as u64*super::comparison::STRIDE)})});
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("native scalar writeback"),
                layout: &self.layouts[count - 1],
                entries: &entries,
            });
            let components = 4 / r.depth.bytes() as u32;
            let words = (r.region[0] + r.region[2]).div_ceil(components) - r.region[0] / components;
            jobs.push((
                binding,
                count - 1,
                if full {
                    (u32::from(r.depth == SampleDepth::U16)+if comparison.is_some() {2}else {0}) * stride
                } else {
                    first as u32 * stride
                },
                [
                    if r.region[2] == 0 {
                        0
                    } else {
                        words.div_ceil(8)
                    },
                    r.region[3].div_ceil(8),
                    count as u32,
                ],
            ));
            first += count;
        }
        Ok(NativeScalarBatch {
            jobs,
        })
    }
    pub fn encode(&self, pass: &mut wgpu::ComputePass<'_>, batch: &NativeScalarBatch) {
        if batch.is_empty() {
            return;
        }
        for (binding, pipeline, offset, groups) in &batch.jobs {
            if groups.contains(&0) {
                continue;
            }
            pass.set_pipeline(&self.pipelines[*pipeline]);
            pass.set_bind_group(0, binding, &[*offset]);
            pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
        }
    }
}
fn reciprocal(depth: SampleDepth) -> f32 {
    1. / depth.maximum() as f32
}
fn validate(r: &NativeScalarRequest<'_>, in_place: bool) -> Result<(), GpuRasterError> {
    if r.depth.is_float()
        || !scalar_dimensions(r.working)
        || !scalar_dimensions(r.canonical)
        || (r.working == r.canonical) != in_place
        || !r.working.usage().contains(if in_place {
            wgpu::TextureUsages::STORAGE_BINDING
        } else {
            wgpu::TextureUsages::TEXTURE_BINDING
        })
        || !r
            .canonical
            .usage()
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
        || !r.encoded.usage().contains(wgpu::BufferUsages::STORAGE)
        || r.encoded.size() != 65536 * r.depth.bytes() as u64
        || r.region[0].checked_add(r.region[2]).is_none_or(|v| v > 256)
        || r.region[1].checked_add(r.region[3]).is_none_or(|v| v > 256)
    {
        return Err(GpuRasterError::Color(
            "Invalid native scalar writeback request".into(),
        ));
    }
    Ok(())
}
fn scalar_dimensions(t: &wgpu::Texture) -> bool {
    t.dimension() == wgpu::TextureDimension::D2
        && t.width() == 256
        && t.height() == 256
        && t.depth_or_array_layers() == 1
        && t.sample_count() == 1
        && t.mip_level_count() == 1
        && t.format() == wgpu::TextureFormat::R32Float
}

#[cfg(test)]
mod tests;
