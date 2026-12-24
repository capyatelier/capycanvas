//! Bounded native SDR writeback primitives. Working pixels remain Float32 until
//! a publication boundary, which stores NaN as zero and clamps alpha to 0–1.
pub(crate) mod comparison;

use crate::{GpuRasterError, PipelineDevice};
use layer_core::color::{AlphaAssociation, SampleDepth, PixelDescriptor, TransferEncoding};
pub mod promote;
pub mod scalar;
pub(crate) mod transfer;
pub use transfer::NativeTransfer;

pub const MAX_BATCH_TILES: usize = 16;

pub(crate) fn depth_quant_words(depth: SampleDepth) -> [u32; 2] {
    if depth.is_float() {
        [0, u32::from(depth.bits())]
    } else {
        let max = depth.maximum();
        [max, 65535 / max]
    }
}

/// Full default views shared only while recording one bounded publication.
/// This owns no pixel allocation and is dropped before returning to input; it
/// cannot keep cold working pages resident between frames. Always construct
/// views here so caller-provided subresource/format views cannot bypass preflight.
#[derive(Default)]
pub(crate) struct PublicationViews(std::collections::HashMap<wgpu::Texture, wgpu::TextureView>);
impl PublicationViews {
    pub(crate) fn get(&mut self, texture: &wgpu::Texture) -> wgpu::TextureView {
        self.0
            .entry(texture.clone())
            .or_insert_with(|| texture.create_view(&Default::default()))
            .clone()
    }
}

/// Restore a committed integer tile into a private 256×256 RGBA32Float candidate.
/// Original images and native paint share the renderer's bounded decode cache.
/// The profile identities are explicit, independent of the integer descriptor.
pub struct NativeTileRestore<'a> {
    pub blob: &'a std::sync::Arc<layer_core::raster::TileBlob>,
    pub space: layer_core::color::RgbSpace,
    pub destination: layer_core::color::RgbSpace,
    pub working: &'a wgpu::Texture,
}
impl crate::WgpuRasterizer {
    /// Prepare and share the same transfer buffer used by source/raster decode
    /// with native writeback. Call during mode preparation, before interaction.
    pub fn prepare_native_transfer(
        &mut self,
        space: layer_core::color::RgbSpace,
    ) -> Result<NativeTransfer, GpuRasterError> {
        let mut scene = self
            .scene
            .take().map(Ok)
            .unwrap_or_else(|| crate::scene::Scene::new(self))?;
        let result = scene.prepare_native_transfer(self, space);
        self.scene = Some(scene);
        result
    }
    /// Queue at most sixteen restorations into caller-owned private candidates.
    /// This may drain pending decode uploads to preserve the staging ceiling;
    /// schedule cold batches outside input handling. On error discard all
    /// candidates. No document revision is published by this operation.
    pub fn restore_native_tiles(
        &mut self,
        requests: &[NativeTileRestore<'_>],
    ) -> Result<(), GpuRasterError> {
        if requests.len() > MAX_BATCH_TILES {
            return Err(GpuRasterError::Color(
                "Native restore batch exceeds sixteen tiles".into(),
            ));
        }
        for (i, request) in requests.iter().enumerate() {
            let t = request.working;
            if t.size()
                != (wgpu::Extent3d {
                    width: 256,
                    height: 256,
                    depth_or_array_layers: 1,
                })
                || t.dimension() != wgpu::TextureDimension::D2
                || t.mip_level_count() != 1
                || t.sample_count() != 1
                || t.format() != wgpu::TextureFormat::Rgba32Float
                || !t.usage().contains(wgpu::TextureUsages::COPY_DST)
                || requests[..i].iter().any(|old| old.working == t)
            {
                return Err(GpuRasterError::Color(
                    "Invalid or duplicate native restore destination".into(),
                ));
            }
        }
        if requests.is_empty() {
            return Ok(());
        }
        let inputs=self.prepare_raster_uploads(&requests.iter().map(|request|(request.blob.clone(),request.space,request.destination)).collect::<Vec<_>>())?;
        self.submit_restore(|r, scene, encoder| {
            scene.restore_native_tiles(r,requests,&inputs,encoder)?;
            inputs.track(encoder);Ok(())
        })
    }
    /// Restorations submit their own commands, possibly while a frame is still
    /// recording. Their uploads use a separate staging belt, so recalling it
    /// after they complete cannot remap chunks the frame still references.
    pub(crate) fn submit_restore(
        &mut self,
        encode: impl FnOnce(&mut Self, &mut crate::scene::Scene, &mut crate::submission::CommandEncoder) -> Result<(), GpuRasterError>,
    ) -> Result<(), GpuRasterError> {
        let mut scene = self
            .scene
            .take().map(Ok)
            .unwrap_or_else(|| crate::scene::Scene::new(self))?;
        let mut encoder = crate::submission::CommandEncoder::new(&self.device, &Default::default());
        std::mem::swap(&mut self.uploads, &mut self.restore_uploads);
        let result = encode(self, &mut scene, &mut encoder);
        self.uploads.finish(&encoder);
        std::mem::swap(&mut self.uploads, &mut self.restore_uploads);
        self.scene = Some(scene);
        result?;
        self.last_submission = Some(encoder.submit(&self.queue)
            .ok_or_else(|| GpuRasterError::WaitFailed("GPU device service retired".into()))?);
        self.metrics.native_restore_submissions += 1;
        Ok(())
    }
}

/// A working tile and its two publication candidates. Only `region` is written.
/// Initialize both destinations from their previous pixels to preserve others.
/// The canonical working result
/// agrees with decoding the native result, so save/reopen cannot reveal extra
/// precision that survived only in a live cache.
pub struct NativeTileRequest<'a> {
    pub working: &'a wgpu::Texture,
    pub encoded: &'a wgpu::Texture,
    pub canonical: &'a wgpu::Texture,
    pub transfer: &'a NativeTransfer,
    pub depth: SampleDepth,
    pub alpha: AlphaAssociation,
    /// x, y, width, height, in tile pixels.
    pub region: [u32; 4],
}
impl NativeTileRequest<'_> {
    pub fn descriptor(&self) -> PixelDescriptor {
        PixelDescriptor {
            channels: 4,
            bits_per_channel: self.depth.bits(),
            sample: if self.depth.is_float() { layer_core::color::SampleType::Float } else { layer_core::color::SampleType::Unsigned },
            encoding: if self.depth.is_float() { TransferEncoding::Linear } else { TransferEncoding::Profile },
            alpha: self.alpha,
        }
    }
}

struct Job {
    binding: wgpu::BindGroup,
    format: usize,
    offset: u32,
    groups: [u32; 3],
}
pub struct NativeTileBatch {
    jobs: Vec<Job>,
}
impl NativeTileBatch {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

/// Compile while preparing the document mode, never on a brush/commit hot path.
/// Pipelines are independent of working primaries, transfer curve and alpha.
pub struct NativeTileEncoder {
    in_place: bool,
    comparison_scratch: wgpu::Buffer,
    layouts: Vec<crate::bindings::Layout>,
    pub(crate) pipelines: Vec<crate::Deferred<wgpu::ComputePipeline>>,
    tiles_per_dispatch: usize,
    full_parameters: wgpu::Buffer,
    parameter_stride: u32,
}
impl NativeTileEncoder {
    fn pipeline_index(&self, depth: SampleDepth, tracked: bool, count: usize) -> usize {
        (depth.bytes().ilog2() as usize * 2 + usize::from(tracked)) * self.tiles_per_dispatch + count - 1
    }
    pub(crate) fn private_pipeline(&self, depth: SampleDepth) -> crate::Deferred<wgpu::ComputePipeline> {
        self.pipelines[self.pipeline_index(depth, false, 1)].clone()
    }
    pub(crate) fn pipelines_for_depth(&self, depth: SampleDepth) -> &[crate::Deferred<wgpu::ComputePipeline>] {
        let start = self.pipeline_index(depth, false, 1);
        &self.pipelines[start..start + 2 * self.tiles_per_dispatch]
    }
    pub(crate) fn new(device: &PipelineDevice, in_place: bool) -> Self {
        assert!(!in_place || device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES));
        let tiles_per_dispatch = 2usize
            .min(device.limits().max_sampled_textures_per_shader_stage as usize)
            .min(device.limits().max_storage_textures_per_shader_stage as usize / 2)
            .min(device.limits().max_storage_buffers_per_shader_stage.saturating_sub(2) as usize);
        assert!(tiles_per_dispatch > 0);
        let mut layouts = Vec::new();
        let mut pipelines = Vec::new();
        for (output_format, output_name) in [
            (wgpu::TextureFormat::Rgba8Uint, "rgba8uint"),
            (wgpu::TextureFormat::Rgba16Uint, "rgba16uint"),
            (wgpu::TextureFormat::Rgba32Uint, "rgba32uint"),
        ] {
            for tracked in [false, true] {
                for count in 1..=tiles_per_dispatch {
                    let (entries,source)=Self::pipeline_source(in_place,tracked,count,output_format,output_name);
                    let layout = crate::bindings::layout(device, "native tile encoder inputs", &entries);
                    let pipeline_layout =
                        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: Some("native SDR tile writeback"),
                            bind_group_layouts: &[Some(&layout)],
                            immediate_size: 0,
                        });
                    pipelines.push(crate::Deferred::compute(device, "native SDR tile writeback", &pipeline_layout, &crate::Deferred::wgsl(device, "native SDR tile writeback", source), "main"));
                    layouts.push(layout);
                }
            }
        }
        let records = std::array::from_fn::<_, 32, _>(|i| {
            let depth = [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32][i / 2 % 4];
            let [max, scale_or_bits] = depth_quant_words(depth);
            [max, scale_or_bits, (i / 8) as u32, (i % 2) as u32, 0, 0, 256, 256]
        });
        let compared=records.iter().copied().map(|mut record| {record[3]|=2;record});
        let records=records.iter().copied().chain(compared).collect::<Vec<_>>();
        let (full_parameters, parameter_stride) = full_parameters(device, &records);
        Self {
            in_place,
            comparison_scratch: comparison::scratch(device),
            layouts,
            pipelines,
            full_parameters,
            parameter_stride,
            tiles_per_dispatch,
        }
    }
    fn pipeline_source(in_place:bool,tracked:bool,count:usize,output_format:wgpu::TextureFormat,output_name:&str)
        -> (Vec<wgpu::BindGroupLayoutEntry>,String) {
        let bindings=if in_place {2} else {3};
        let mut entries = Vec::new();
        let mut textures = String::new();
        let mut loads = String::new();
        let mut stores = String::new();
        for i in 0..count as u32 {
            let base = i * bindings;
            if in_place {
                entries.push(crate::bindings::storage_texture(
                    base,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::TextureFormat::Rgba32Float,
                    wgpu::StorageTextureAccess::ReadWrite,
                ));
                textures.push_str(&format!("@group(0) @binding({base}) var working{i}:texture_storage_2d<rgba32float,read_write>;\n"));
                loads.push_str(&format!(
                    "case {i}u: {{ return textureLoad(working{i},pixel); }}\n"
                ));
            } else {
                entries.push(sampled_entry(base));
                entries.push(storage_texture_entry(
                    base + 2,
                    wgpu::TextureFormat::Rgba32Float,
                ));
                textures.push_str(&format!("@group(0) @binding({base}) var working{i}:texture_2d<f32>;\n@group(0) @binding({}) var canonical{i}:texture_storage_2d<rgba32float,write>;\n", base + 2));
                loads.push_str(&format!(
                    "case {i}u: {{ return textureLoad(working{i},pixel,0); }}\n"
                ));
            }
            let destination = if in_place { "working" } else { "canonical" };
            entries.push(storage_texture_entry(base + 1, output_format));
            textures.push_str(&format!("@group(0) @binding({}) var encoded{i}:texture_storage_2d<{output_name},write>;\n", base + 1));
            stores.push_str(&format!("case {i}u: {{ textureStore(encoded{i},pixel,result); textureStore({destination}{i},pixel,linear); }}\n"));
        }
        let shared = count as u32 * bindings;
        for i in 0..if tracked {count as u32} else {0} {
            entries.push(buffer_entry(shared+2+i,wgpu::BufferBindingType::Storage {read_only:false},false,20));
            textures.push_str(&format!("@group(0) @binding({}) var<storage,read_write> changes{i}:ChangedCells;\n",shared+2+i));
        }
        entries.push(buffer_entry(shared+2+if tracked {count as u32}else {0},wgpu::BufferBindingType::Storage {read_only:false},false,(count as u64)*comparison::STRIDE));
        textures.push_str(&format!("@group(0) @binding({}) var<storage,read_write> canonical_changes:array<atomic<u32>>;\n",shared+2+if tracked {count as u32}else {0}));
        let changed_cases=(0..if tracked {count} else {0}).map(|i|format!("case {i}u: {{if changes{i}.enabled!=0u && any(bitcast<vec4<u32>>(linear)!=bitcast<vec4<u32>>(original)) {{let c=pixel/changes{i}.side;atomicStore(&changes{i}.cells[c.y*(256u/changes{i}.side)+c.x],1u);}} }}")).collect::<String>();
        textures.push_str(&format!("fn mark_canonical(tile:u32,pixel:vec2<u32>,linear:vec4<f32>) {{if comparison_enabled() && any(bitcast<vec4<u32>>(linear)!=bitcast<vec4<u32>>(original)) {{atomicStore(&canonical_changes[tile*1024u+(pixel.y/8u)*32u+pixel.x/8u],1u);}} switch tile {{{changed_cases} default: {{}} }} }}\n"));
        entries.extend([
            buffer_entry(
                shared,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                transfer::TABLE_BYTES,
            ),
            buffer_entry(shared + 1, wgpu::BufferBindingType::Uniform, true, 32),
        ]);
        let body = include_str!("native_tiles/encode.wgsl")
            .replace("FLOAT_PUBLICATION", if output_format == wgpu::TextureFormat::Rgba8Uint { "" }
                else { include_str!("native_tiles/encode_float.wgsl") })
            .replace("TEXTURES", &textures)
            .replace("LOADS", &loads)
            .replace("STORES", &stores)
            .replace("TRANSFER_BINDING", &shared.to_string())
            .replace("SETTINGS_BINDING", &(shared + 1).to_string());
        let source = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            include_str!("sdr_color.wgsl"),
            include_str!("native_tiles/validity.wgsl"),
            include_str!("native_tiles/decode.wgsl"),
            include_str!("native_tiles/coverage.wgsl"),
            include_str!("native_tiles/quantize_sdr.wgsl"),
            body
        );
        (entries,source)
    }
    pub(crate) fn storage_bytes(&self) -> u64 {
        self.full_parameters.size()+self.comparison_scratch.size()
    }
    /// Prepare and validate the whole batch before recording any tile writes.
    /// Bindings and parameters can be reused while these resources/regions remain.
    pub(crate) fn prepare(
        &self,
        device: &wgpu::Device,
        requests: &[NativeTileRequest<'_>],
        views: &mut crate::native_tiles::PublicationViews,
    ) -> Result<NativeTileBatch, GpuRasterError> {
        self.prepare_compared(device,requests,views,&[],None)
    }
    pub(crate) fn prepare_compared(
        &self, device:&wgpu::Device, requests:&[NativeTileRequest<'_>],
        views:&mut PublicationViews, changes:&[Option<&wgpu::Buffer>],
        comparison:Option<&comparison::CanonicalComparisons>,
    )->Result<NativeTileBatch,GpuRasterError> {
        if comparison.is_some_and(|c|c.len()!=requests.len() || requests.iter().any(|r|r.region!=[0,0,256,256])) {return Err(GpuRasterError::InvalidExtent);}
        if !changes.is_empty() && changes.len()!=requests.len() {return Err(GpuRasterError::InvalidExtent);}
        if requests.len() > MAX_BATCH_TILES {
            return Err(GpuRasterError::Color(
                "Too many native tiles in one batch".into(),
            ));
        }
        for (i, request) in requests.iter().enumerate() {
            validate(request, self.in_place)?;
            if requests[..i].iter().any(|old| {
                old.encoded == request.encoded
                    || old.canonical == request.canonical
                    || old.working == request.canonical
                    || old.canonical == request.working
            }) {
                return Err(GpuRasterError::Color(
                    "Aliased native color publication candidates".into(),
                ));
            }
        }
        if requests.is_empty() {
            return Ok(NativeTileBatch {
                jobs: Vec::new(),
            });
        }
        let full = requests.iter().all(|r| r.region == [0, 0, 256, 256]);
        let stride = self.parameter_stride;
        let parameters = if full {
            self.full_parameters.clone()
        } else {
            let size = u64::from(stride) * requests.len() as u64;
            let mut bytes = vec![0; size as usize];
            for (i, r) in requests.iter().enumerate() {
                let values = [
                    if r.depth.is_float() { 0 } else { r.depth.maximum() },
                    if r.depth.is_float() { r.depth.bits() as u32 } else { 65535 / r.depth.maximum() },
                    r.transfer.curve,
                    u32::from(r.alpha == AlphaAssociation::Straight)|if comparison.is_some() {2}else {0},
                    r.region[0],
                    r.region[1],
                    r.region[2],
                    r.region[3],
                ];
                for (slot, value) in bytes[i * stride as usize..][..32]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(values)
                {
                    *slot = value.to_le_bytes();
                }
            }
            let parameters = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("batched native tile parameters"),
                size,
                usage: wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: true,
            });
            parameters
                .get_mapped_range_mut(..)
                .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?
                .copy_from_slice(&bytes);
            parameters.unmap();
            parameters
        };
        let mut jobs = Vec::new();
        let mut first = 0;
        while first < requests.len() {
            let r = &requests[first];
            let tracked=changes.get(first).copied().flatten().is_some();
            let count = requests[first..]
                .iter()
                .take(self.tiles_per_dispatch)
                .enumerate()
                .take_while(|(index,next)| {
                    changes.get(first + index).copied().flatten().is_some() == tracked
                        && next.region == r.region
                        && next.depth == r.depth
                        && next.alpha == r.alpha
                        && next.transfer == r.transfer
                })
                .count();
            let depth = match r.depth { SampleDepth::U8 => 0, SampleDepth::U16 => 1, SampleDepth::F16 => 2, SampleDepth::F32 => 3 };
            let format = self.pipeline_index(r.depth, tracked, count);
            let tile_views: Vec<_> = requests[first..first + count]
                .iter()
                .map(|r| {
                    let mut tile = vec![views.get(r.working), views.get(r.encoded)];
                    if !self.in_place { tile.push(views.get(r.canonical)); }
                    tile
                })
                .collect();
            let mut entries: Vec<_> = tile_views
                .iter()
                .flatten()
                .enumerate()
                .map(|(i, view)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: wgpu::BindingResource::TextureView(view),
                })
                .collect();
            let shared = count as u32 * if self.in_place { 2 } else { 3 };
            entries.extend([
                wgpu::BindGroupEntry {
                    binding: shared,
                    resource: r.transfer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: shared + 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &parameters,
                        offset: 0,
                        size: wgpu::BufferSize::new(32),
                    }),
                },
            ]);
            if tracked {
                entries.extend((0..count).map(|i|wgpu::BindGroupEntry {binding:shared+2+i as u32,
                    resource:changes[first+i].unwrap().as_entire_binding()}));
            }
            let status=comparison.map_or(&self.comparison_scratch,|c|c.buffer());
            entries.push(wgpu::BindGroupEntry {binding:shared+2+if tracked {count as u32}else {0},
                resource:wgpu::BindingResource::Buffer(wgpu::BufferBinding {buffer:status,
                    offset:comparison.map_or(0,|c|c.offset()+first as u64*comparison::STRIDE),
                    size:wgpu::BufferSize::new(count as u64*comparison::STRIDE)})});
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("native SDR tile writeback"),
                layout: &self.layouts[format],
                entries: &entries,
            });
            jobs.push(Job {
                binding,
                format,
                offset: if full {
                    (r.transfer.curve * 8 + depth as u32 * 2
                        + u32::from(r.alpha == AlphaAssociation::Straight)
                        + if comparison.is_some() {32}else {0})
                        * stride
                } else {
                    first as u32 * stride
                },
                groups: [
                    r.region[2].div_ceil(8),
                    r.region[3].div_ceil(8),
                    count as u32,
                ],
            });
            first += count;
        }
        Ok(NativeTileBatch {
            jobs,
        })
    }
    /// The submission owner starts the compute pass so its normal chunking,
    /// capture lifetimes and cancellation handling also apply to this work.
    pub fn encode(&self, pass: &mut wgpu::ComputePass<'_>, batch: &NativeTileBatch) {
        for job in &batch.jobs {
            if job.groups.contains(&0) {
                continue;
            }
            pass.set_pipeline(&self.pipelines[job.format]);
            pass.set_bind_group(0, &job.binding, &[job.offset]);
            pass.dispatch_workgroups(job.groups[0], job.groups[1], job.groups[2]);
        }
    }
}
/// Immutable full-tile records prepared with the mode's pipelines. Partial
/// rectangles still own their bounded parameter uploads; common publications
/// reuse these records across tiles, batches and frames.
fn full_parameters<const N: usize>(device: &wgpu::Device, records: &[[u32; N]]) -> (wgpu::Buffer, u32) {
    use wgpu::util::DeviceExt;
    let stride = (N as u32 * 4).next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
    let mut bytes = vec![0; stride as usize * records.len()];
    for (i, record) in records.iter().enumerate() {
        bytes[i * stride as usize..i * stride as usize + N * 4]
            .copy_from_slice(record.map(u32::to_le_bytes).as_flattened());
    }
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("immutable native full-tile parameters"),
        contents: &bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    (buffer, stride)
}

fn sampled_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::texture(binding, wgpu::ShaderStages::COMPUTE, false)
}
fn storage_texture_entry(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::storage_texture(
        binding,
        wgpu::ShaderStages::COMPUTE,
        format,
        wgpu::StorageTextureAccess::WriteOnly,
    )
}

/// Optional native feature for exact in-place SDR publication. Check formats as
/// well as the extension bit; hosts without it retain separate candidates.
pub fn native_in_place_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    in_place_features(adapter.features(), |format| adapter.get_texture_format_features(format))
}

fn in_place_features(features: wgpu::Features, mut format_features: impl FnMut(wgpu::TextureFormat) -> wgpu::TextureFormatFeatures) -> wgpu::Features {
    let feature = wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    if features.contains(feature)
        && [
            wgpu::TextureFormat::Rgba32Float,
            wgpu::TextureFormat::R32Float,
        ]
        .into_iter()
        .all(|format| {
            let caps = format_features(format);
            caps.allowed_usages
                .contains(wgpu::TextureUsages::STORAGE_BINDING)
                && caps
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::STORAGE_READ_WRITE)
        })
    {
        feature
    } else {
        wgpu::Features::empty()
    }
}

pub(crate) fn buffer_entry(
    binding: u32,
    ty: wgpu::BufferBindingType,
    dynamic: bool,
    bytes: u64,
) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::buffer(
        binding,
        wgpu::ShaderStages::COMPUTE,
        ty,
        dynamic,
        wgpu::BufferSize::new(bytes),
    )
}
fn validate(r: &NativeTileRequest<'_>, in_place: bool) -> Result<(), GpuRasterError> {
    let dimensions = |t: &wgpu::Texture| {
        t.dimension() == wgpu::TextureDimension::D2
            && t.width() == 256
            && t.height() == 256
            && t.depth_or_array_layers() == 1
            && t.sample_count() == 1
            && t.mip_level_count() == 1
    };
    let format = if r.depth == SampleDepth::U8 {
        wgpu::TextureFormat::Rgba8Uint
    } else if r.depth == SampleDepth::F32 {
        wgpu::TextureFormat::Rgba32Uint
    } else {
        wgpu::TextureFormat::Rgba16Uint
    };
    if !dimensions(r.working)
        || !dimensions(r.canonical)
        || r.working.format() != wgpu::TextureFormat::Rgba32Float
        || r.canonical.format() != wgpu::TextureFormat::Rgba32Float
        || (r.canonical == r.working) != in_place
        || !r.working.usage().contains(if in_place {
            wgpu::TextureUsages::STORAGE_BINDING
        } else {
            wgpu::TextureUsages::TEXTURE_BINDING
        })
        || !dimensions(r.encoded) || r.encoded.format() != format || !r.encoded.usage().contains(wgpu::TextureUsages::STORAGE_BINDING)
        || !r
            .canonical
            .usage()
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
        || (r.depth.is_float() && r.alpha != AlphaAssociation::Straight)
        || !matches!(
            r.alpha,
            AlphaAssociation::Straight | AlphaAssociation::PremultipliedLinear
        )
        || r.region[0].checked_add(r.region[2]).is_none_or(|v| v > 256)
        || r.region[1].checked_add(r.region[3]).is_none_or(|v| v > 256)
    {
        return Err(GpuRasterError::Color(
            "Invalid native tile writeback request".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
