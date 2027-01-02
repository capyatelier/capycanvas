mod bent_gradient;
pub(crate) mod material;
pub(crate) mod tiles;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod bench;

use crate::{GpuRasterError, Uploads, deferred::Deferred, pipeline_device::PipelineDevice};
use layer_core::authored::{Affine64, Image, text::ImageSampling};
use std::collections::{BTreeMap, HashMap};
use tiles::{BEGIN, CONTINUE, END, GRADIENT_PAINT, IMAGE, ItemTile, LevelGeometry, SOLID, STROKE, TILE};

const SPILL_SLAB_BYTES: u64 = 8 * 1024 * 1024;
const SPILL_SLAB_VECS: u32 = (SPILL_SLAB_BYTES / 16) as u32;
const CHECKPOINT_VECS: u32 = 1024;
const RESUME_IN: u32 = 1;
const RESUME_OUT: u32 = 2;
const SUBRECT_FLAG: u32 = 4;
pub(crate) const MAX_SOURCE_ARRAY_LAYERS: u32 = 16;

type StagePages<'a> = &'a mut dyn FnMut(&mut crate::submission::CommandEncoder, &[(u64, [u32; 2])]) -> Result<(), GpuRasterError>;

pub(crate) struct Layer<'a> { pub geometry: &'a LevelGeometry, pub base: u32, pub colors: &'a [[f32; 4]] }

#[derive(Clone, Debug)]
pub(crate) struct BatchImage {
    pub image: Image,
    pub sampling: ImageSampling,
    pub inverse: Affine64,
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedImage {
    pub source_key: u64,
    pub inverse: Affine64,
    pub extent: [u32; 2],
    pub sampling: ImageSampling,
}

pub(crate) fn image_mip_level(inverse: [f64; 6], sampling: ImageSampling) -> Option<u32> {
    if sampling == ImageSampling::Nearest {
        return None;
    }
    let [a, b, c, d, _, _] = inverse;
    let major = ((a + d).hypot(b - c) + (a - d).hypot(b + c)) * 0.5;
    if major <= 0.0 || !major.is_finite() {
        return None;
    }
    let minor = (a * d - b * c).abs() / major;
    if !minor.is_finite() || minor < 1.5 {
        return None;
    }
    Some(minor.log2().round().clamp(1.0, f64::from(crate::display_mips::MAX_LEVEL)) as u32)
}

pub(crate) fn image_source_bounds(
    inverse: Affine64,
    origin: [i64; 2],
    size: [u32; 2],
    sampling: ImageSampling,
    extent: [u32; 2],
) -> crate::PixelRect {
    let [w, h] = extent;
    if w == 0 || h == 0 || size[0] == 0 || size[1] == 0 {
        return crate::PixelRect::EMPTY;
    }
    let x_lo = origin[0] as f64;
    let y_lo = origin[1] as f64;
    let x_hi = (origin[0] + i64::from(size[0])) as f64;
    let y_hi = (origin[1] + i64::from(size[1])) as f64;
    let corners = [[x_lo, y_lo], [x_hi, y_lo], [x_hi, y_hi], [x_lo, y_hi]];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for c in corners {
        let p = inverse.map(c);
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let pad = if sampling == ImageSampling::Linear { 1.0 } else { 0.0 };
    let x0 = (min_x - pad).floor().max(0.0).min(f64::from(w)) as u32;
    let y0 = (min_y - pad).floor().max(0.0).min(f64::from(h)) as u32;
    let x1 = (max_x + pad).ceil().max(0.0).min(f64::from(w)) as u32;
    let y1 = (max_y + pad).ceil().max(0.0).min(f64::from(h)) as u32;
    if x0 >= x1 || y0 >= y1 {
        return crate::PixelRect::EMPTY;
    }
    crate::PixelRect::new(x0, y0, x1, y1)
}

#[derive(Clone, Default)]
pub(crate) struct Batch {
    tiles: Vec<[i32; 4]>,
    tile_peaks: Vec<u32>,
    commands: Vec<[u32; 4]>,
    colors: Vec<[f32; 4]>,
    pub images: Vec<BatchImage>,
    pub gradients: Vec<material::PlannedGradient>,
    counts: Vec<u32>,
    floors: Vec<u32>,
    depths: Vec<u32>,
    peaks: Vec<u32>,
    starts: Vec<u32>,
    rich: bool,
    space: layer_core::color::RgbSpace,
    perceptual: bool,
    ink_palette: Option<(layer_core::color::RgbSpace, bool)>,
    pub size: [u32; 2],
    pub origin: [i64; 2],
}
impl Batch {
    pub fn tile_count(&self) -> usize { self.tiles.len() }
    pub fn is_rich(&self) -> bool { self.rich }
    pub fn set_palette(&mut self, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        self.space = palette.0;
        self.perceptual = palette.1 == layer_core::BlendSpace::Perceptual;
    }
    pub fn set_ink_palette(&mut self, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        self.ink_palette = Some((palette.0, palette.1 == layer_core::BlendSpace::Perceptual));
    }
    pub fn build(&mut self, layers: &[Layer], origin: [i64; 2], size: [u32; 2]) { self.build_within(layers, origin, size, None) }
    pub fn build_within(&mut self, layers: &[Layer], origin: [i64; 2], size: [u32; 2], mask: Option<&[bool]>) {
        self.tiles.clear();
        self.tile_peaks.clear();
        self.commands.clear();
        self.colors.clear();
        self.images.clear();
        self.gradients.clear();
        self.rich = layers.iter().any(|layer| layer.geometry.has_rich);
        self.size = size;
        self.origin = origin;
        let side = i64::from(TILE);
        let t0 = [origin[0].div_euclid(side) as i32, origin[1].div_euclid(side) as i32];
        let t1 = [
            (origin[0] + i64::from(size[0]) + side - 1).div_euclid(side) as i32,
            (origin[1] + i64::from(size[1]) + side - 1).div_euclid(side) as i32,
        ];
        let columns = (t1[0] - t0[0]).max(0) as usize;
        let count = columns * (t1[1] - t0[1]).max(0) as usize;
        if count == 0 {
            return;
        }
        let slot = |tile: [i32; 2]| (tile[1] - t0[1]) as usize * columns + (tile[0] - t0[0]) as usize;
        self.counts.clear();
        self.counts.resize(count, 0);
        self.floors.clear();
        self.floors.resize(count, 0);
        self.depths.clear();
        self.depths.resize(count, 0);
        self.peaks.clear();
        self.peaks.resize(count, 0);
        let mut reference = 0u32;
        for layer in layers {
            for tile in layer.geometry.tile_range(t0[1]..t1[1], t0[0]..t1[0]) {
                reference += 1;
                let s = slot(tile.tile);
                if mask.is_some_and(|mask| !mask[s]) {
                    continue;
                }
                let kind = tile.kind & 15;
                if kind == BEGIN {
                    self.depths[s] += 1;
                    self.peaks[s] = self.peaks[s].max(self.depths[s]);
                } else if kind == END {
                    self.depths[s] = self.depths[s].saturating_sub(1);
                } else if self.depths[s] == 0 && tile.kind == SOLID && layer.colors[tile.entry as usize][3] >= 1. {
                    self.floors[s] = reference;
                    self.counts[s] = 0;
                    self.peaks[s] = 0;
                }
                self.counts[s] += 1;
            }
        }
        self.starts.clear();
        self.starts.reserve(count + 1);
        self.starts.push(0);
        for s in 0..count {
            let next = self.starts[s] + self.counts[s];
            self.starts.push(next);
        }
        self.commands.resize(self.starts[count] as usize, [0; 4]);
        let (ink_space, ink_perceptual) = self.ink_palette.unwrap_or((self.space, self.perceptual));
        let mut ink_spaces: [Option<u32>; 4] = [None; 4];
        let mut reference = 0u32;
        for layer in layers {
            let mut palette: Option<u32> = None;
            let image_base = self.images.len() as u32;
            let mut used_images = false;
            let mut used_gradients: HashMap<u32, u32> = HashMap::new();
            for tile in layer.geometry.tile_range(t0[1]..t1[1], t0[0]..t1[0]) {
                reference += 1;
                let s = slot(tile.tile);
                if reference < self.floors[s] || mask.is_some_and(|mask| !mask[s]) {
                    continue;
                }
                let at = self.starts[s] as usize;
                self.starts[s] += 1;
                let kind = tile.kind & 15;
                let color = if kind == IMAGE {
                    used_images = true;
                    image_base + tile.entry
                } else if kind <= STROKE && (tile.kind & GRADIENT_PAINT) != 0 {
                    *used_gradients.entry(tile.entry).or_insert_with(|| {
                        self.gradients.push(layer.geometry.gradients[tile.entry as usize].clone());
                        self.gradients.len() as u32 - 1
                    })
                } else if tiles::is_ink_paint(tile.kind) {
                    let src_code = layer.geometry.words[tile.start as usize + 3].min(3) as usize;
                    *ink_spaces[src_code].get_or_insert_with(|| {
                        let base = self.colors.len() as u32;
                        let m = layer_core::color::RgbSpace::ALL[src_code].linear_transform(ink_space);
                        let dst = ink_space.shader_code() as f32;
                        let perc = if ink_perceptual { 1. } else { 0. };
                        self.colors.push([m[0][0] as f32, m[0][1] as f32, m[0][2] as f32, dst]);
                        self.colors.push([m[1][0] as f32, m[1][1] as f32, m[1][2] as f32, perc]);
                        self.colors.push([m[2][0] as f32, m[2][1] as f32, m[2][2] as f32, 0.]);
                        base
                    })
                } else if kind == BEGIN || kind == END {
                    tile.entry
                } else {
                    *palette.get_or_insert_with(|| {
                        let base = self.colors.len() as u32;
                        self.colors.extend_from_slice(layer.colors);
                        base
                    }) + tile.entry
                };
                self.commands[at] = command(tile, layer.base, color);
            }
            if used_images {
                for img in &layer.geometry.images {
                    self.images.push(BatchImage {
                        image: img.image.clone(),
                        sampling: img.sampling,
                        inverse: img.inverse,
                    });
                }
            }
        }
        let mut start = 0u32;
        for y in t0[1]..t1[1] {
            for x in t0[0]..t1[0] {
                let s = slot([x, y]);
                let end = self.starts[s];
                if end > start || mask.is_some_and(|mask| mask[s]) {
                    let offset = [i64::from(x) * side - origin[0], i64::from(y) * side - origin[1]];
                    self.tiles.push([offset[0] as i32, offset[1] as i32, start as i32, end as i32]);
                    self.tile_peaks.push(self.peaks[s]);
                }
                start = end;
            }
        }
    }
}
fn command(tile: &ItemTile, base: u32, color: u32) -> [u32; 4] {
    let kind = tile.kind & 15;
    if kind == BEGIN {
        return [BEGIN, 0, 0, 0];
    }
    let start = if tile.count > 0 || tiles::is_ink_paint(tile.kind) { base + tile.start } else { 0 };
    [tile.kind | (tile.count << 8), start, tile.backdrop as u32, color]
}

/// Geometry for every layer's derived paths, uploaded from the encoder's
/// prologue.
pub(crate) struct Pool {
    buffer: Option<wgpu::Buffer>,
    capacity: u32,
    limit: u32,
    free: BTreeMap<u32, u32>,
    pending: Vec<(u32, std::sync::Arc<LevelGeometry>)>,
    retired: Vec<(u32, u32)>,
    charge: crate::residency::Charge,
}
impl Pool {
    pub(crate) fn charged(limit_bytes: u64, tier: &std::sync::Arc<crate::residency::Tier>) -> Self { Self { buffer: None, capacity: 0, limit: (limit_bytes / 4).min(u64::from(u32::MAX)) as u32, free: BTreeMap::new(), pending: Vec::new(), retired: Vec::new(), charge: tier.charge(0) } }
    pub fn allocate(&mut self, geometry: &std::sync::Arc<LevelGeometry>) -> Option<u32> {
        let words = (geometry.words.len() as u32).max(1);
        let found = self.free.iter().find(|(_, len)| **len >= words).map(|(offset, len)| (*offset, *len));
        let offset = match found {
            Some((offset, len)) => { self.free.remove(&offset); if len > words { self.free.insert(offset + words, len - words); } offset }
            None => {
                let tail = self.free.last_key_value().filter(|(o, l)| **o + **l == self.capacity).map(|(o, _)| *o);
                let start = tail.unwrap_or(self.capacity);
                let needed = start.checked_add(words)?;
                if needed > self.limit { return None; }
                if let Some(tail) = tail { self.free.remove(&tail); }
                let grown = needed.max(self.capacity.saturating_mul(2)).max(1 << 20).min(self.limit);
                if grown > needed { self.free.insert(needed, grown - needed); }
                self.capacity = grown;
                start
            }
        };
        if !geometry.words.is_empty() { self.pending.push((offset, geometry.clone())); }
        Some(offset)
    }
    /// Free space that nothing this frame has read.
    pub fn release(&mut self, offset: u32, geometry: &LevelGeometry) { self.free_words(offset, (geometry.words.len() as u32).max(1)); }
    /// Free space this frame may have read once the next frame begins.
    pub fn retire(&mut self, offset: u32, geometry: &LevelGeometry) {
        self.retired.push((offset, (geometry.words.len() as u32).max(1)));
    }
    pub fn restart(&mut self) {
        for (offset, len) in std::mem::take(&mut self.retired) { self.free_words(offset, len); }
    }
    fn free_words(&mut self, offset: u32, len: u32) {
        let (mut offset, mut len) = (offset, len);
        if let Some((&before, &size)) = self.free.range(..offset).next_back() && before + size == offset { self.free.remove(&before); offset = before; len += size; }
        if let Some(&after) = self.free.get(&(offset + len)) { self.free.remove(&(offset + len)); len += after; }
        self.free.insert(offset, len);
        self.pending.retain(|(o, _)| *o < offset || *o >= offset + len);
    }
    pub fn flush(&mut self, device: &PipelineDevice, encoder: &mut crate::submission::CommandEncoder, uploads: &mut Uploads) -> Result<wgpu::Buffer, GpuRasterError> {
        let encoder = encoder.prologue();
        let bytes = u64::from(self.capacity.max(1024)) * 4;
        if self.buffer.as_ref().is_none_or(|b| b.size() < bytes) {
            let grown = device.create_buffer(&wgpu::BufferDescriptor { label: Some("vector geometry"), size: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
            if let Some(old) = &self.buffer { encoder.copy_buffer_to_buffer(old, 0, &grown, 0, old.size()); }
            self.charge.resize(grown.size());
            self.buffer = Some(grown);
        }
        let buffer = self.buffer.clone().unwrap();
        self.pending.sort_unstable_by_key(|(o, _)| *o);
        let mut index = 0;
        while index < self.pending.len() {
            let start = self.pending[index].0;
            let mut end = index;
            let mut words = 0u32;
            while end < self.pending.len() && self.pending[end].0 == start + words { words += self.pending[end].1.words.len() as u32; end += 1; }
            let run = &self.pending[index..end];
            uploads.write_mapped(encoder, &buffer, u64::from(start) * 4, u64::from(words) * 4, |mapped| {
                let mut offset = 0usize;
                for (_, geometry) in run {
                    for chunk in geometry.words.chunks(1024) {
                        let mut block = [0u8; 4096];
                        for (i, w) in chunk.iter().enumerate() { block[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes()); }
                        mapped.slice(offset..offset + chunk.len() * 4).copy_from_slice(&block[..chunk.len() * 4]);
                        offset += chunk.len() * 4;
                    }
                }
            })?;
            index = end;
        }
        self.pending.clear();
        Ok(buffer)
    }
}

#[derive(Clone)]
pub(crate) struct Kernel {
    layout: crate::bindings::Layout,
    pipeline: Deferred<wgpu::ComputePipeline>,
    rich_layout: crate::bindings::Layout,
    rich_pipeline: Deferred<wgpu::ComputePipeline>,
    dummy_sources: wgpu::TextureView,
    resample_layout: crate::bindings::Layout,
    resample: Deferred<wgpu::ComputePipeline>,
}
const ALIGNMENT: u64 = 256;
#[derive(Default)]
pub(crate) struct Arena {
    buffer: Option<wgpu::Buffer>,
    used: u64,
    charge: Option<crate::residency::Charge>,
    spill: Option<wgpu::Buffer>,
    spill_charge: Option<crate::residency::Charge>,
}
impl Arena {
    pub(crate) fn charged(tier: &std::sync::Arc<crate::residency::Tier>) -> Self {
        Self {
            charge: Some(tier.charge(0)),
            spill_charge: Some(tier.charge(0)),
            ..Default::default()
        }
    }
    pub fn restart(&mut self) { self.used = 0; }
    fn place(&mut self, device: &PipelineDevice, bytes: u64) -> Result<(wgpu::Buffer, u64), GpuRasterError> {
        let limit = device.limits().max_buffer_size;
        if bytes > limit { return Err(GpuRasterError::SizeOverflow); }
        let capacity = self.buffer.as_ref().map_or(0, wgpu::Buffer::size);
        if self.used + bytes > capacity {
            let size = (capacity * 2).max(bytes).max(1 << 20).min(limit);
            if let Some(charge) = &mut self.charge { charge.resize(size); }
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vector coverage batches"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.used = 0;
        }
        let offset = self.used;
        self.used += bytes.next_multiple_of(ALIGNMENT);
        Ok((self.buffer.clone().unwrap(), offset))
    }
    fn spill_buffer(&mut self, device: &PipelineDevice, needed_vecs: u32) -> Result<wgpu::Buffer, GpuRasterError> {
        let bytes = (u64::from(needed_vecs.max(16)) * 16).min(SPILL_SLAB_BYTES);
        let limit = device.limits().max_storage_buffer_binding_size;
        if bytes > limit {
            return Err(GpuRasterError::SizeOverflow);
        }
        if self.spill.as_ref().is_none_or(|b| b.size() < bytes) {
            let size = bytes.clamp(64 * 1024, SPILL_SLAB_BYTES).min(limit);
            if let Some(charge) = &mut self.spill_charge {
                charge.resize(size);
            }
            self.spill = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vector coverage spill"),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        Ok(self.spill.clone().unwrap())
    }
}
pub(crate) fn fill_words(mapped: &mut wgpu::BufferViewMut, start: usize, words: impl Iterator<Item = u32>) {
    let mut block = [0u8; 4096];
    let (mut filled, mut offset) = (0usize, start);
    for word in words {
        block[filled..filled + 4].copy_from_slice(&word.to_le_bytes());
        filled += 4;
        if filled == block.len() { mapped.slice(offset..offset + filled).copy_from_slice(&block); offset += filled; filled = 0; }
    }
    if filled > 0 { mapped.slice(offset..offset + filled).copy_from_slice(&block[..filled]); }
}
impl Kernel {
    pub fn new(device: &PipelineDevice) -> Self {
        let stage = wgpu::ShaderStages::COMPUTE;
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let read_write = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = crate::bindings::layout(device, "vector coverage", &[
            crate::bindings::buffer(0, stage, wgpu::BufferBindingType::Uniform, false, wgpu::BufferSize::new(32)),
            crate::bindings::buffer(1, stage, read, false, None),
            crate::bindings::buffer(2, stage, read, false, None),
            crate::bindings::buffer(3, stage, read, false, None),
            crate::bindings::buffer(4, stage, read, false, None),
            crate::bindings::storage_texture(5, stage, wgpu::TextureFormat::Rgba32Float, wgpu::StorageTextureAccess::WriteOnly),
        ]);
        let rich_layout = crate::bindings::layout(device, "vector coverage rich", &[
            crate::bindings::buffer(0, stage, wgpu::BufferBindingType::Uniform, false, wgpu::BufferSize::new(32)),
            crate::bindings::buffer(1, stage, read, false, None),
            crate::bindings::buffer(2, stage, read, false, None),
            crate::bindings::buffer(4, stage, read, false, None),
            crate::bindings::storage_texture(5, stage, wgpu::TextureFormat::Rgba32Float, wgpu::StorageTextureAccess::WriteOnly),
            crate::bindings::buffer(6, stage, read_write, false, None),
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: stage,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
        ]);
        let shader = Deferred::wgsl(device, "vector coverage", include_str!("coverage.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vector coverage"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = Deferred::compute(device, "vector coverage", &pipeline_layout, &shader, "main");
        let rich_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vector coverage rich"),
            bind_group_layouts: &[Some(&rich_layout)],
            immediate_size: 0,
        });
        let rich_pipeline = Deferred::compute(device, "vector coverage rich", &rich_pipeline_layout, &shader, "rich");
        let dummy_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vector coverage dummy sources"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dummy_sources = dummy_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let resample_layout = crate::bindings::layout(device, "display image resample", &[
            crate::bindings::buffer(0, stage, wgpu::BufferBindingType::Uniform, false, wgpu::BufferSize::new(64)),
            crate::bindings::texture(1, stage, false),
            crate::bindings::storage_texture(2, stage, wgpu::TextureFormat::Rgba32Float, wgpu::StorageTextureAccess::WriteOnly),
        ]);
        let resample_shader = Deferred::wgsl(device, "display image resample", include_str!("resample.wgsl"));
        let resample_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display image resample"),
            bind_group_layouts: &[Some(&resample_layout)],
            immediate_size: 0,
        });
        let resample = Deferred::compute(device, "display image resample", &resample_pipeline, &resample_shader, "main");
        Self { layout, pipeline, rich_layout, rich_pipeline, dummy_sources, resample_layout, resample }
    }
    pub fn pipeline_for(&self, rich: bool) -> &Deferred<wgpu::ComputePipeline> {
        if rich { &self.rich_pipeline } else { &self.pipeline }
    }
    pub fn resample_pipeline(&self) -> &Deferred<wgpu::ComputePipeline> { &self.resample }
    pub fn pipelines(&self) -> [&Deferred<wgpu::ComputePipeline>; 2] { [&self.pipeline, &self.resample] }
}
/// A display image whose texel (0, 0) starts at document `origin` and
/// covers `side` document pixels.
pub(crate) struct Placed<'a> { pub view: &'a wgpu::TextureView, pub origin: [i64; 2], pub side: f32 }
impl Kernel {
    /// Resample `source` through `inverse` into the `texels` of `output`.
    pub fn resample(&self, device: &PipelineDevice, encoder: &mut crate::submission::CommandEncoder, source: Placed<'_>, output: Placed<'_>,
        texels: crate::pixel_rect::PixelRect, inverse: layer_core::authored::Affine64) {
        let [a, b, c, d, x, y] = inverse.0.map(|v| v as f32);
        let size = [texels.width(), texels.height()];
        let values = [a, b, c, d, x, y, output.side, source.side, output.origin[0] as f32, output.origin[1] as f32, source.origin[0] as f32, source.origin[1] as f32]
            .map(f32::to_bits).into_iter().chain([size[0], size[1], texels.min_x(), texels.min_y()]);
        let bytes: Vec<u8> = values.flat_map(u32::to_le_bytes).collect();
        let uniform = wgpu::util::DeviceExt::create_buffer_init(&**device, &wgpu::util::BufferInitDescriptor { label: Some("display image resample"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM });
        let binding = crate::bindings::group(device, "display image resample", &self.resample_layout, [uniform.as_entire_binding(),
            wgpu::BindingResource::TextureView(source.view), wgpu::BindingResource::TextureView(output.view)]);
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.resample);
        pass.set_bind_group(0, &binding, &[]);
        pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
    }
    #[expect(clippy::too_many_arguments, reason = "One dispatch binds its batch, the frame's batches, geometry and both textures")]
    pub fn encode(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
    ) -> Result<(), GpuRasterError> {
        self.encode_with_resolved(
            device,
            encoder,
            uploads,
            arena,
            batch,
            pool,
            output,
            &[],
            &self.dummy_sources,
            MAX_SOURCE_ARRAY_LAYERS,
            |_, _| Ok(()),
        )
    }

    #[expect(clippy::too_many_arguments, reason = "Dispatch with R8 images stages bounded source page chunks into the source array")]
    pub fn encode_with_resolved(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        resolved: &[ResolvedImage],
        sources_view: &wgpu::TextureView,
        max_source_pages: u32,
        mut stage_pages: impl FnMut(&mut crate::submission::CommandEncoder, &[(u64, [u32; 2])]) -> Result<(), GpuRasterError>,
    ) -> Result<(), GpuRasterError> {
        if batch.tiles.is_empty() {
            return Ok(());
        }
        if batch.rich {
            let max_binding_vecs = ((device.limits().max_storage_buffer_binding_size / 16).min(u64::from(u32::MAX)) as u32).max(16);
            let max_spill_vecs = SPILL_SLAB_VECS.min(max_binding_vecs);
            return self.encode_rich_with_sources(
                device,
                encoder,
                uploads,
                arena,
                batch,
                pool,
                output,
                resolved,
                sources_view,
                max_source_pages.clamp(1, MAX_SOURCE_ARRAY_LAYERS) as usize,
                &mut stage_pages,
                max_binding_vecs,
                max_spill_vecs,
            );
        }
        let tiles = batch.tiles.len() as u32;
        let columns = tiles.min(32768);
        let rows = tiles.div_ceil(columns);
        let params: [u32; 8] = [
            batch.size[0],
            batch.size[1],
            tiles,
            columns,
            batch.origin[0] as i32 as u32,
            batch.origin[1] as i32 as u32,
            0,
            0,
        ];
        let sizes = [
            32,
            batch.tiles.len() as u64 * 16,
            batch.commands.len().max(1) as u64 * 16,
            batch.colors.len().max(1) as u64 * 16,
        ];
        let starts: Vec<u64> = sizes
            .iter()
            .scan(0, |at, size| {
                let start = *at;
                *at += size.next_multiple_of(ALIGNMENT);
                Some(start)
            })
            .collect();
        let total = starts[3] + sizes[3];
        let (buffer, offset) = arena.place(device, total)?;
        uploads.write_mapped(encoder.prologue(), &buffer, offset, total, |mapped| {
            fill_words(mapped, starts[0] as usize, params.into_iter());
            fill_words(mapped, starts[1] as usize, batch.tiles.iter().flat_map(|t| t.map(|v| v as u32)));
            fill_words(mapped, starts[2] as usize, batch.commands.iter().flatten().copied());
            fill_words(mapped, starts[3] as usize, batch.colors.iter().flatten().map(|v| v.to_bits()));
        })?;
        let parts = (0..4).map(|i| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: offset + starts[i],
                size: wgpu::BufferSize::new(sizes[i]),
            })
        });
        let binding = crate::bindings::group(
            device,
            "vector coverage",
            &self.layout,
            parts
                .chain([pool.as_entire_binding(), wgpu::BindingResource::TextureView(output)])
                .collect::<Vec<_>>(),
        );
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &binding, &[]);
        pass.dispatch_workgroups(columns, rows, 1);
        Ok(())
    }

    #[cfg(test)]
    #[expect(clippy::too_many_arguments, reason = "Rich dispatch forwards device, encoder, uploads, arena, batch, pool, output and chunk limits")]
    pub(crate) fn encode_rich_with_limits(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        max_cmd_vecs: u32,
        max_spill_vecs: u32,
    ) -> Result<(), GpuRasterError> {
        let mut noop = |_: &mut crate::submission::CommandEncoder, _: &[(u64, [u32; 2])]| Ok(());
        self.encode_rich_with_sources(
            device,
            encoder,
            uploads,
            arena,
            batch,
            pool,
            output,
            &[],
            &self.dummy_sources,
            MAX_SOURCE_ARRAY_LAYERS as usize,
            &mut noop,
            max_cmd_vecs,
            max_spill_vecs,
        )
    }

    #[expect(clippy::too_many_arguments, reason = "Rich dispatch with sources splits chunks by page cap, command budget and spill slab")]
    fn encode_rich_with_sources(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        resolved: &[ResolvedImage],
        sources_view: &wgpu::TextureView,
        max_source_pages: usize,
        stage_pages: StagePages<'_>,
        max_cmd_vecs: u32,
        max_spill_vecs: u32,
    ) -> Result<(), GpuRasterError> {
        let color_count = batch.colors.len() as u32;
        let (grad_records, grad_offsets) = material::build_gradient_records(&batch.gradients, batch.origin, batch.space, batch.perceptual);
        let grad_vecs = grad_records.len() as u32;
        let image_vecs = image_records_len(resolved);
        let static_vecs = color_count.saturating_add(grad_vecs).saturating_add(image_vecs);
        let cmd_budget = max_cmd_vecs.saturating_sub(static_vecs + 16).max(4);
        let mut idx = 0usize;
        let mut tile_pages: Vec<(u64, [u32; 2])> = Vec::new();
        while idx < batch.tiles.len() {
            let t = batch.tiles[idx];
            let tile_cmds = (t[3] - t[2]).max(0) as u32;
            let peak = batch.tile_peaks[idx];
            let single_spill = peak.saturating_sub(3).saturating_mul(256);
            tile_pages.clear();
            collect_command_pages(
                &batch.commands[t[2] as usize..t[3] as usize],
                resolved,
                batch.origin,
                batch.size,
                [t[0], t[1]],
                [0, 0, TILE as u32, TILE as u32],
                &mut tile_pages,
            );
            if tile_cmds * 2 > cmd_budget || tile_pages.len() > max_source_pages {
                let needed_spill = CHECKPOINT_VECS.saturating_add(single_spill);
                if needed_spill > max_spill_vecs {
                    return Err(GpuRasterError::SizeOverflow);
                }
                self.dispatch_split_tile_tree(
                    device,
                    encoder,
                    uploads,
                    arena,
                    batch,
                    pool,
                    output,
                    resolved,
                    &grad_records,
                    &grad_offsets,
                    sources_view,
                    max_source_pages,
                    stage_pages,
                    idx,
                    [0, 0, TILE as u32, TILE as u32],
                    false,
                    cmd_budget,
                    needed_spill,
                )?;
                idx += 1;
                continue;
            }
            let mut chunk_tiles: Vec<[i32; 4]> = Vec::new();
            let mut chunk_cmds: Vec<[u32; 4]> = Vec::new();
            let mut chunk_metas: Vec<[u32; 4]> = Vec::new();
            let mut chunk_pages: Vec<(u64, [u32; 2])> = Vec::new();
            let mut spill_cursor = 0u32;
            let mut begin_stack: Vec<u32> = Vec::new();
            let chunk_start = idx;
            while idx < batch.tiles.len() {
                let t = batch.tiles[idx];
                let t_start = t[2] as usize;
                let t_end = t[3] as usize;
                let t_len = (t_end - t_start) as u32;
                let t_spill = batch.tile_peaks[idx].saturating_sub(3).saturating_mul(256);
                let cut_count = batch.commands[t_start..t_end]
                    .iter()
                    .filter(|c| (c[0] & 15) == END && ((c[0] >> 5) & 3) != 0)
                    .count() as u32;
                let next_vecs = (chunk_cmds.len() as u32)
                    .saturating_add(t_len)
                    .saturating_add(chunk_metas.len() as u32)
                    .saturating_add(cut_count)
                    .saturating_add(static_vecs);
                if !chunk_tiles.is_empty() && (next_vecs > max_cmd_vecs || spill_cursor.saturating_add(t_spill) > max_spill_vecs) {
                    break;
                }
                tile_pages.clear();
                collect_command_pages(
                    &batch.commands[t_start..t_end],
                    resolved,
                    batch.origin,
                    batch.size,
                    [t[0], t[1]],
                    [0, 0, TILE as u32, TILE as u32],
                    &mut tile_pages,
                );
                if tile_pages.len() > max_source_pages {
                    break;
                }
                let added_pages = tile_pages.iter().filter(|p| !chunk_pages.contains(p)).count();
                if !chunk_tiles.is_empty() && chunk_pages.len() + added_pages > max_source_pages {
                    break;
                }
                if spill_cursor.saturating_add(t_spill) > max_spill_vecs {
                    return Err(GpuRasterError::SizeOverflow);
                }
                for &page in &tile_pages {
                    if !chunk_pages.contains(&page) {
                        chunk_pages.push(page);
                    }
                }
                let local_start = chunk_cmds.len() as u32;
                let tile_spill_base = spill_cursor;
                spill_cursor += t_spill;
                begin_stack.clear();
                for &raw in &batch.commands[t_start..t_end] {
                    let cur_idx = chunk_cmds.len() as u32;
                    let kind = raw[0] & 15;
                    if kind == BEGIN {
                        let d = begin_stack.len() as u32;
                        let s_off = if d >= 3 { tile_spill_base + (d - 3) * 256 } else { 0 };
                        begin_stack.push(cur_idx);
                        chunk_cmds.push([BEGIN, s_off, 0, 0]);
                    } else if kind == END {
                        let begin_idx = begin_stack.pop().unwrap_or(cur_idx);
                        let d = begin_stack.len() as u32;
                        let s_off = if d >= 3 { tile_spill_base + (d - 3) * 256 } else { 0 };
                        let cut_mode = (raw[0] >> 5) & 3;
                        if cut_mode == 0 {
                            chunk_cmds.push([raw[0], s_off, 0, raw[3]]);
                        } else {
                            let meta_slot = chunk_metas.len() as u32;
                            chunk_metas.push([raw[3], begin_idx, s_off, 0]);
                            chunk_cmds.push([raw[0], raw[1], raw[2], meta_slot]);
                        }
                    } else {
                        chunk_cmds.push(raw);
                    }
                }
                let local_end = chunk_cmds.len() as u32;
                chunk_tiles.push([t[0], t[1], local_start as i32, local_end as i32]);
                idx += 1;
            }
            if idx == chunk_start {
                return Err(GpuRasterError::SizeOverflow);
            }
            if !chunk_pages.is_empty() {
                stage_pages(encoder, &chunk_pages)?;
            }
            let chunk_slices: HashMap<(u64, [u32; 2]), u32> = chunk_pages
                .iter()
                .enumerate()
                .map(|(slice, &page)| (page, slice as u32))
                .collect();
            let (image_records, image_offsets) = build_image_records(batch, resolved, &chunk_slices);
            let color_base = chunk_cmds.len() as u32;
            let grad_base = color_base + color_count;
            let image_base = grad_base + grad_vecs;
            let meta_base = image_base + image_records.len() as u32;
            for cmd in &mut chunk_cmds {
                let kind = cmd[0] & 15;
                if kind == END && ((cmd[0] >> 5) & 3) != 0 {
                    cmd[3] += meta_base;
                } else if kind == IMAGE {
                    cmd[3] = image_base + image_offsets[cmd[3] as usize];
                } else if kind <= STROKE {
                    if (cmd[0] & GRADIENT_PAINT) != 0 {
                        cmd[3] = grad_base + grad_offsets[cmd[3] as usize];
                    } else {
                        cmd[3] += color_base;
                    }
                }
            }
            for color in &batch.colors {
                chunk_cmds.push(color.map(f32::to_bits));
            }
            material::append_rebased_gradients(&mut chunk_cmds, &grad_records, &grad_offsets, grad_base);
            append_rebased_images(&mut chunk_cmds, &image_records, &image_offsets, image_base);
            chunk_cmds.extend_from_slice(&chunk_metas);
            self.dispatch_rich_chunk(
                device,
                encoder,
                uploads,
                arena,
                batch,
                pool,
                output,
                sources_view,
                &chunk_tiles,
                &chunk_cmds,
                spill_cursor,
                0,
                0,
            )?;
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "Recursive subrect split bounds single-tile source pages under the array cap")]
    fn dispatch_split_tile_tree(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        resolved: &[ResolvedImage],
        grad_records: &[[u32; 4]],
        grad_offsets: &[u32],
        sources_view: &wgpu::TextureView,
        max_source_pages: usize,
        stage_pages: StagePages<'_>,
        tile_idx: usize,
        subrect: [u32; 4],
        use_subrect: bool,
        cmd_budget: u32,
        needed_spill: u32,
    ) -> Result<(), GpuRasterError> {
        let t = batch.tiles[tile_idx];
        let all_cmds = &batch.commands[t[2] as usize..t[3] as usize];
        let w = subrect[2] - subrect[0];
        let h = subrect[3] - subrect[1];
        if (w > 1 || h > 1) && has_oversized_minimal_slice(all_cmds, resolved, batch.origin, batch.size, [t[0], t[1]], subrect, max_source_pages) {
            if w >= h {
                let mid = subrect[0] + w / 2;
                self.dispatch_split_tile_tree(device, encoder, uploads, arena, batch, pool, output, resolved, grad_records, grad_offsets, sources_view, max_source_pages, stage_pages, tile_idx, [subrect[0], subrect[1], mid, subrect[3]], true, cmd_budget, needed_spill)?;
                return self.dispatch_split_tile_tree(device, encoder, uploads, arena, batch, pool, output, resolved, grad_records, grad_offsets, sources_view, max_source_pages, stage_pages, tile_idx, [mid, subrect[1], subrect[2], subrect[3]], true, cmd_budget, needed_spill);
            } else {
                let mid = subrect[1] + h / 2;
                self.dispatch_split_tile_tree(device, encoder, uploads, arena, batch, pool, output, resolved, grad_records, grad_offsets, sources_view, max_source_pages, stage_pages, tile_idx, [subrect[0], subrect[1], subrect[2], mid], true, cmd_budget, needed_spill)?;
                return self.dispatch_split_tile_tree(device, encoder, uploads, arena, batch, pool, output, resolved, grad_records, grad_offsets, sources_view, max_source_pages, stage_pages, tile_idx, [subrect[0], mid, subrect[2], subrect[3]], true, cmd_budget, needed_spill);
            }
        }
        self.dispatch_split_tile(
            device,
            encoder,
            uploads,
            arena,
            batch,
            pool,
            output,
            resolved,
            grad_records,
            grad_offsets,
            sources_view,
            max_source_pages,
            stage_pages,
            tile_idx,
            subrect,
            use_subrect,
            cmd_budget,
            needed_spill,
        )
    }

    #[expect(clippy::too_many_arguments, reason = "Split tile dispatch tracks checkpoint state and bounded source pages across op-boundary chunks")]
    fn dispatch_split_tile(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        resolved: &[ResolvedImage],
        grad_records: &[[u32; 4]],
        grad_offsets: &[u32],
        sources_view: &wgpu::TextureView,
        max_source_pages: usize,
        stage_pages: StagePages<'_>,
        tile_idx: usize,
        subrect: [u32; 4],
        use_subrect: bool,
        cmd_budget: u32,
        needed_spill: u32,
    ) -> Result<(), GpuRasterError> {
        let t = batch.tiles[tile_idx];
        let all_cmds = &batch.commands[t[2] as usize..t[3] as usize];
        let mut cursor = 0usize;
        let mut depth = 0u32;
        let mut first = true;
        let mut begin_stack: Vec<u32> = Vec::new();
        let mut slice_pages: Vec<(u64, [u32; 2])> = Vec::new();
        while cursor < all_cmds.len() {
            let mut end = cursor;
            let mut sim_depth = depth;
            let mut open_cuts = 0u32;
            let mut last_safe: Option<(usize, u32)> = None;
            let mut step = 0u32;
            slice_pages.clear();
            while end < all_cmds.len() {
                let raw = all_cmds[end];
                let kind = raw[0] & 15;
                if kind == BEGIN {
                    sim_depth += 1;
                } else if kind == END {
                    sim_depth = sim_depth.saturating_sub(1);
                    if ((raw[0] >> 5) & 3) != 0 {
                        open_cuts = open_cuts.saturating_sub(1);
                    }
                } else if kind == IMAGE {
                    collect_command_pages(
                        &all_cmds[end..=end],
                        resolved,
                        batch.origin,
                        batch.size,
                        [t[0], t[1]],
                        subrect,
                        &mut slice_pages,
                    );
                    if slice_pages.len() > max_source_pages && last_safe.is_some() {
                        break;
                    }
                }
                if kind == BEGIN && has_matching_cut(all_cmds, end) {
                    open_cuts += 1;
                }
                end += 1;
                step += 1;
                let is_cont = kind == STROKE && (raw[0] & CONTINUE) != 0;
                if !is_cont && open_cuts == 0 {
                    if slice_pages.len() <= max_source_pages || last_safe.is_none() {
                        last_safe = Some((end, sim_depth));
                    } else {
                        break;
                    }
                }
                if step >= cmd_budget && last_safe.is_some() {
                    break;
                }
            }
            let (slice_end, next_depth) = last_safe.unwrap_or((end, sim_depth));
            let is_last = slice_end >= all_cmds.len();
            slice_pages.clear();
            collect_command_pages(
                &all_cmds[cursor..slice_end],
                resolved,
                batch.origin,
                batch.size,
                [t[0], t[1]],
                subrect,
                &mut slice_pages,
            );
            if slice_pages.len() > max_source_pages {
                slice_pages.truncate(max_source_pages);
            }
            if !slice_pages.is_empty() {
                stage_pages(encoder, &slice_pages)?;
            }
            let chunk_slices: HashMap<(u64, [u32; 2]), u32> = slice_pages
                .iter()
                .enumerate()
                .map(|(slice, &page)| (page, slice as u32))
                .collect();
            let (image_records, image_offsets) = build_image_records(batch, resolved, &chunk_slices);
            let mut chunk_cmds: Vec<[u32; 4]> = Vec::new();
            let mut chunk_metas: Vec<[u32; 4]> = Vec::new();
            let mut local_depth = depth;
            begin_stack.clear();
            for &raw in &all_cmds[cursor..slice_end] {
                let cur_idx = chunk_cmds.len() as u32;
                let kind = raw[0] & 15;
                if kind == BEGIN {
                    let s_off = if local_depth >= 3 { CHECKPOINT_VECS + (local_depth - 3) * 256 } else { 0 };
                    begin_stack.push(cur_idx);
                    local_depth += 1;
                    chunk_cmds.push([BEGIN, s_off, 0, 0]);
                } else if kind == END {
                    local_depth = local_depth.saturating_sub(1);
                    let begin_idx = begin_stack.pop().unwrap_or(cur_idx);
                    let s_off = if local_depth >= 3 { CHECKPOINT_VECS + (local_depth - 3) * 256 } else { 0 };
                    let cut_mode = (raw[0] >> 5) & 3;
                    if cut_mode == 0 {
                        chunk_cmds.push([raw[0], s_off, 0, raw[3]]);
                    } else {
                        let meta_slot = chunk_metas.len() as u32;
                        chunk_metas.push([raw[3], begin_idx, s_off, 0]);
                        chunk_cmds.push([raw[0], raw[1], raw[2], meta_slot]);
                    }
                } else {
                    chunk_cmds.push(raw);
                }
            }
            let local_end = chunk_cmds.len() as u32;
            let color_base = local_end;
            let grad_base = color_base + batch.colors.len() as u32;
            let image_base = grad_base + grad_records.len() as u32;
            let meta_base = image_base + image_records.len() as u32;
            for cmd in &mut chunk_cmds {
                let kind = cmd[0] & 15;
                if kind == END && ((cmd[0] >> 5) & 3) != 0 {
                    cmd[3] += meta_base;
                } else if kind == IMAGE {
                    cmd[3] = image_base + image_offsets[cmd[3] as usize];
                } else if kind <= STROKE {
                    if (cmd[0] & GRADIENT_PAINT) != 0 {
                        cmd[3] = grad_base + grad_offsets[cmd[3] as usize];
                    } else {
                        cmd[3] += color_base;
                    }
                }
            }
            for color in &batch.colors {
                chunk_cmds.push(color.map(f32::to_bits));
            }
            material::append_rebased_gradients(&mut chunk_cmds, grad_records, grad_offsets, grad_base);
            append_rebased_images(&mut chunk_cmds, &image_records, &image_offsets, image_base);
            chunk_cmds.extend_from_slice(&chunk_metas);
            let mut flags = 0u32;
            let mut checkpoint = 0u32;
            if !first {
                flags |= RESUME_IN | (depth << 8);
            }
            if !is_last {
                flags |= RESUME_OUT;
            } else if use_subrect {
                flags |= SUBRECT_FLAG;
                checkpoint |= (subrect[0] & 15) << 16
                    | (subrect[1] & 15) << 20
                    | ((subrect[2] - 1) & 15) << 24
                    | ((subrect[3] - 1) & 15) << 28;
            }
            let single_tile = [[t[0], t[1], 0, local_end as i32]];
            self.dispatch_rich_chunk(
                device,
                encoder,
                uploads,
                arena,
                batch,
                pool,
                output,
                sources_view,
                &single_tile,
                &chunk_cmds,
                needed_spill,
                flags,
                checkpoint,
            )?;
            cursor = slice_end;
            depth = next_depth;
            first = false;
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "Chunk dispatch uploads one rich tile/command slice and binds the spill slab")]
    fn dispatch_rich_chunk(
        &self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        uploads: &mut Uploads,
        arena: &mut Arena,
        batch: &Batch,
        pool: &wgpu::Buffer,
        output: &wgpu::TextureView,
        sources_view: &wgpu::TextureView,
        chunk_tiles: &[[i32; 4]],
        chunk_cmds: &[[u32; 4]],
        needed_spill_vecs: u32,
        flags: u32,
        checkpoint: u32,
    ) -> Result<(), GpuRasterError> {
        let tiles = chunk_tiles.len() as u32;
        let columns = tiles.min(32768);
        let rows = tiles.div_ceil(columns);
        let params: [u32; 8] = [
            batch.size[0],
            batch.size[1],
            tiles,
            columns,
            batch.origin[0] as i32 as u32,
            batch.origin[1] as i32 as u32,
            flags,
            checkpoint,
        ];
        let sizes = [
            32,
            chunk_tiles.len() as u64 * 16,
            chunk_cmds.len().max(1) as u64 * 16,
        ];
        let starts: Vec<u64> = sizes
            .iter()
            .scan(0, |at, size| {
                let start = *at;
                *at += size.next_multiple_of(ALIGNMENT);
                Some(start)
            })
            .collect();
        let total = starts[2] + sizes[2];
        let (buffer, offset) = arena.place(device, total)?;
        let spill = arena.spill_buffer(device, needed_spill_vecs)?;
        uploads.write_mapped(encoder.prologue(), &buffer, offset, total, |mapped| {
            fill_words(mapped, starts[0] as usize, params.into_iter());
            fill_words(mapped, starts[1] as usize, chunk_tiles.iter().flat_map(|t| t.map(|v| v as u32)));
            fill_words(mapped, starts[2] as usize, chunk_cmds.iter().flatten().copied());
        })?;
        let binding = crate::bindings::group(
            device,
            "vector coverage rich",
            &self.rich_layout,
            [
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: offset + starts[0],
                    size: wgpu::BufferSize::new(sizes[0]),
                }),
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: offset + starts[1],
                    size: wgpu::BufferSize::new(sizes[1]),
                }),
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: offset + starts[2],
                    size: wgpu::BufferSize::new(sizes[2]),
                }),
                pool.as_entire_binding(),
                wgpu::BindingResource::TextureView(output),
                spill.as_entire_binding(),
                wgpu::BindingResource::TextureView(sources_view),
            ],
        );
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.rich_pipeline);
        pass.set_bind_group(0, &binding, &[]);
        pass.dispatch_workgroups(columns, rows, 1);
        Ok(())
    }
}

fn image_records_len(resolved: &[ResolvedImage]) -> u32 {
    let mut total = 0u32;
    for img in resolved {
        let pages_x = img.extent[0].div_ceil(crate::PAGE_SIZE);
        let pages_y = img.extent[1].div_ceil(crate::PAGE_SIZE);
        let table_vecs = (pages_x.saturating_mul(pages_y)).div_ceil(4);
        total = total.saturating_add(3).saturating_add(table_vecs);
    }
    total
}

fn collect_command_pages(
    cmds: &[[u32; 4]],
    resolved: &[ResolvedImage],
    batch_origin: [i64; 2],
    batch_size: [u32; 2],
    tile_origin: [i32; 2],
    subrect: [u32; 4],
    out: &mut Vec<(u64, [u32; 2])>,
) {
    if resolved.is_empty() {
        return;
    }
    let lx0 = (tile_origin[0] + subrect[0] as i32).clamp(0, batch_size[0] as i32);
    let ly0 = (tile_origin[1] + subrect[1] as i32).clamp(0, batch_size[1] as i32);
    let lx1 = (tile_origin[0] + subrect[2] as i32).clamp(0, batch_size[0] as i32);
    let ly1 = (tile_origin[1] + subrect[3] as i32).clamp(0, batch_size[1] as i32);
    if lx0 >= lx1 || ly0 >= ly1 {
        return;
    }
    let rect_origin = [batch_origin[0] + i64::from(lx0), batch_origin[1] + i64::from(ly0)];
    let rect_size = [(lx1 - lx0) as u32, (ly1 - ly0) as u32];
    let mut seen_imgs: Vec<u32> = Vec::new();
    for cmd in cmds {
        if (cmd[0] & 15) != IMAGE {
            continue;
        }
        let img_idx = cmd[3];
        if seen_imgs.contains(&img_idx) {
            continue;
        }
        seen_imgs.push(img_idx);
        let Some(img) = resolved.get(img_idx as usize) else {
            continue;
        };
        let bounds = image_source_bounds(img.inverse, rect_origin, rect_size, img.sampling, img.extent);
        if bounds.is_empty() {
            continue;
        }
        for coord in crate::page_coordinates(bounds) {
            let key = (img.source_key, coord);
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
}

fn has_oversized_minimal_slice(
    all_cmds: &[[u32; 4]],
    resolved: &[ResolvedImage],
    batch_origin: [i64; 2],
    batch_size: [u32; 2],
    tile_origin: [i32; 2],
    subrect: [u32; 4],
    max_source_pages: usize,
) -> bool {
    let mut cursor = 0usize;
    let mut pages = Vec::new();
    while cursor < all_cmds.len() {
        let mut end = cursor;
        let mut open_cuts = 0u32;
        while end < all_cmds.len() {
            let raw = all_cmds[end];
            let kind = raw[0] & 15;
            if kind == BEGIN && has_matching_cut(all_cmds, end) {
                open_cuts += 1;
            } else if kind == END && ((raw[0] >> 5) & 3) != 0 {
                open_cuts = open_cuts.saturating_sub(1);
            }
            end += 1;
            let is_cont = kind == STROKE && (raw[0] & CONTINUE) != 0;
            if !is_cont && open_cuts == 0 {
                break;
            }
        }
        pages.clear();
        collect_command_pages(&all_cmds[cursor..end], resolved, batch_origin, batch_size, tile_origin, subrect, &mut pages);
        if pages.len() > max_source_pages {
            return true;
        }
        cursor = end;
    }
    false
}

fn build_image_records(
    batch: &Batch,
    resolved: &[ResolvedImage],
    source_slices: &HashMap<(u64, [u32; 2]), u32>,
) -> (Vec<[u32; 4]>, Vec<u32>) {
    let mut records: Vec<[u32; 4]> = Vec::new();
    let mut offsets: Vec<u32> = Vec::with_capacity(resolved.len());
    let ox = batch.origin[0] as f64;
    let oy = batch.origin[1] as f64;
    for img in resolved {
        let start = records.len() as u32;
        offsets.push(start);
        let [a, b, c, d, tx, ty] = img.inverse.0;
        let rebased_tx = a * ox + c * oy + tx;
        let rebased_ty = b * ox + d * oy + ty;
        let [w, h] = img.extent;
        let pages_x = w.div_ceil(crate::PAGE_SIZE);
        let pages_y = h.div_ceil(crate::PAGE_SIZE);
        let mut flags = 0u32;
        if img.sampling == ImageSampling::Linear {
            flags |= 1;
        }
        if batch.perceptual {
            flags |= 2 | (batch.space.shader_code() << 2);
        }
        let table_rel = start + 3;
        records.push([
            (a as f32).to_bits(),
            (b as f32).to_bits(),
            (c as f32).to_bits(),
            (d as f32).to_bits(),
        ]);
        records.push([
            (rebased_tx as f32).to_bits(),
            (rebased_ty as f32).to_bits(),
            w,
            h,
        ]);
        records.push([flags, pages_x, pages_y, table_rel]);
        let total = (pages_x as usize) * (pages_y as usize);
        let vec_count = total.div_ceil(4);
        for v in 0..vec_count {
            let mut slot = [u32::MAX; 4];
            for (lane, dst) in slot.iter_mut().enumerate() {
                let flat = v * 4 + lane;
                if flat < total {
                    let px = (flat as u32) % pages_x;
                    let py = (flat as u32) / pages_x;
                    if let Some(&slice) = source_slices.get(&(img.source_key, [px, py])) {
                        *dst = slice;
                    }
                }
            }
            records.push(slot);
        }
    }
    (records, offsets)
}

fn append_rebased_images(
    out: &mut Vec<[u32; 4]>,
    records: &[[u32; 4]],
    offsets: &[u32],
    image_base: u32,
) {
    let start = out.len();
    out.extend_from_slice(records);
    for &rel in offsets {
        out[start + rel as usize + 2][3] += image_base;
    }
}

fn has_matching_cut(cmds: &[[u32; 4]], begin_at: usize) -> bool {
    let mut depth = 0u32;
    for cmd in &cmds[begin_at..] {
        let kind = cmd[0] & 15;
        if kind == BEGIN {
            depth += 1;
        } else if kind == END {
            depth -= 1;
            if depth == 0 {
                return ((cmd[0] >> 5) & 3) != 0;
            }
        }
    }
    false
}
