//! One reusable, GPU-generated selection. Legacy masks use coverage nibbles;
//! feathered masks use bytes. Neither consumes a brush texture slot.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};
use wgpu::util::DeviceExt;

type CachedPixels = (Weak<layer_core::SelectionPixels>, wgpu::Buffer, u64);

pub(crate) fn addressing_wgsl() -> &'static str {
    let src = include_str!("selection_clip.wgsl");
    &src[..src.find("\nstruct BrushSelection").unwrap()]
}

pub(crate) fn binding_wgsl() -> &'static str {
    let src = include_str!("selection_clip.wgsl");
    &src[src.find("\nstruct BrushSelection").unwrap() + 1..]
}

pub(super) struct SelectionClip {
    pipelines: Arc<Pipelines>,
    pub buffer: Option<wgpu::Buffer>,
    pub binding: Option<wgpu::BindGroup>,
    buffer_shared: bool,
    geometry: Option<Arc<layer_core::Selection>>,
    region: Option<PixelRect>,
    extent: Option<[u32; 2]>,
    charge: crate::residency::Charge,
    pixels: BTreeMap<usize, CachedPixels>,
    pixel_clock: u64,
    pixels_charge: crate::residency::Charge,
}
pub(super) struct Pipelines {
    pub(super) crossings: Deferred<wgpu::ComputePipeline>,
    pub(super) fill: Deferred<wgpu::ComputePipeline>,
    pub(super) resample: Deferred<wgpu::ComputePipeline>,
    layout: crate::bindings::Layout,
    no_positions: wgpu::TextureView,
}
impl std::ops::Deref for SelectionClip {
    type Target = Pipelines;
    fn deref(&self) -> &Self::Target { &self.pipelines }
}
impl SelectionClip {
    pub fn sharing(&self, tier: &Arc<crate::residency::Tier>) -> Self { Self::from_pipelines(self.pipelines.clone(), tier) }
    pub fn from_pipelines(pipelines: Arc<Pipelines>, tier: &Arc<crate::residency::Tier>) -> Self {
        Self { pipelines, buffer: None, binding: None, buffer_shared: false, geometry: None, region: None, extent: None, charge: tier.charge(0),
            pixels: BTreeMap::new(), pixels_charge: tier.charge(0), pixel_clock: 0 }
    }
}
impl Pipelines {
    pub fn new(device: &PipelineDevice) -> Self {
        let layout = crate::bindings::layout(device, "selection raster inputs", &[
            buffer_entry(0, wgpu::BufferBindingType::Uniform),
            buffer_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
            buffer_entry(2, wgpu::BufferBindingType::Storage { read_only: false }),
            crate::bindings::texture(3, wgpu::ShaderStages::COMPUTE, false),
        ]);
        let shader = Deferred::wgsl(device, "packed selection coverage", compose_wgsl(&[
            include_str!("selection_clip_init.wgsl"),
            include_str!("selection_geometry.wgsl"),
        ]));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("selection raster layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry| Deferred::compute(device, "rasterize packed selection", &pipeline_layout, &shader, entry);
        let resample_shader = Deferred::wgsl(
            device,
            "resampled selection coverage",
            compose_wgsl(&[addressing_wgsl(), include_str!("selection_resample.wgsl")]),
        );
        Self {
            crossings: pipeline("crossings"),
            fill: pipeline("fill"),
            resample: Deferred::compute(device, "resample packed selection", &pipeline_layout, &resample_shader, "resample"),
            layout,
            no_positions: create_target(device, [1, 1], pixel_transform::POSITIONS_FORMAT, "selection resample without positions").1,
        }
    }
}
impl SelectionClip {
    pub fn pipelines(&self) -> [&Deferred<wgpu::ComputePipeline>; 3] {
        [&self.crossings, &self.fill, &self.resample]
    }

    pub fn reset(&mut self) {
        self.buffer = None;
        self.binding = None;
        self.buffer_shared = false;
        self.geometry = None;
        self.region = None;
        self.extent = None;
        self.charge.resize(0);
        self.prune_pixels();
    }

    pub fn matches(&self, extent: [u32; 2], geometry: &Arc<layer_core::Selection>) -> bool {
        self.extent == Some(extent)
            && self.region.is_none()
            && self.geometry.as_ref().is_some_and(|old| old.content_version().identity() == geometry.content_version().identity())
    }

    pub fn take_buffer(&mut self) -> Option<wgpu::Buffer> {
        let buffer = self.buffer.take()?;
        self.binding = None;
        self.buffer_shared = false;
        self.geometry = None;
        self.region = None;
        self.extent = None;
        self.charge.resize(0);
        Some(buffer)
    }

    pub fn share_buffer(&mut self) {
        if self.buffer.is_some() {
            self.buffer_shared = true;
        }
    }
    #[cfg(test)]
    pub fn storage_bytes(&self) -> u64 {
        self.charge.bytes() + self.pixels_charge.bytes()
    }
    pub(super) fn prune_pixels(&mut self) {
        self.pixels
            .retain(|_, (owner, _, _)| owner.strong_count() != 0);
        let mut bytes: u64 = self.pixels.values().map(|(_, b, _)| b.size()).sum();
        while bytes > 128 * 1024 * 1024 && self.pixels.len() > 1 {
            let key = *self
                .pixels
                .iter()
                .min_by_key(|(_, (_, _, used))| used)
                .unwrap()
                .0;
            bytes -= self.pixels.remove(&key).unwrap().1.size();
        }
        self.pixels_charge.resize(bytes);
    }

    pub(super) fn release_unused(&mut self, keep: &[&wgpu::Buffer]) {
        self.pixels.retain(|_, (_, b, _)| keep.iter().any(|k| *k == b));
        self.prune_pixels();
    }

    /// Share recent GPU coverage with consumers. Older undo masks and renderer
    /// recreation restore coverage from the durable core copy on demand.
    pub fn remember_pixels(
        &mut self,
        pixels: &Arc<layer_core::SelectionPixels>,
        buffer: wgpu::Buffer,
    ) {
        self.pixels
            .retain(|_, (owner, _, _)| owner.strong_count() != 0);
        self.pixel_clock += 1;
        self.pixels.insert(
            Arc::as_ptr(pixels) as usize,
            (Arc::downgrade(pixels), buffer, self.pixel_clock),
        );
        self.prune_pixels();
    }
    pub fn pixel_buffer(
        &mut self,
        device: &wgpu::Device,
        pixels: &Arc<layer_core::SelectionPixels>,
    ) -> wgpu::Buffer {
        let ptr = Arc::as_ptr(pixels) as usize;
        if let Some((_, buffer, used)) = self.pixels.get_mut(&ptr) {
            self.pixel_clock += 1;
            *used = self.pixel_clock;
            return buffer.clone();
        }
        let buffer = if pixels.is_paged() {
            let buf = build_paged_buffer(device, pixels);
            #[cfg(test)] crate::test_support::PassCounts {
                buffer_writes: 1, selection_gpu_alloc: buf.size(), selection_gpu_write: buf.size(),
                selection_cpu_alloc: buf.size(), selection_cpu_pages: pixels.paged_layout().map_or(0, |l| l.pages.len() as u64), ..Default::default()
            }.record();
            buf
        } else {
            pixel_region_buffer(device, pixels, PixelRect::full(pixels.extent()))
        };
        self.remember_pixels(pixels, buffer.clone());
        buffer
    }
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut crate::submission::CommandEncoder,
        extent: [u32; 2],
        geometry: &Arc<layer_core::Selection>,
    ) -> Result<(), GpuRasterError> {
        self.prepare_region(device, encoder, extent, geometry, None)
    }
    /// Preserve the ordinary GPU coverage rules while limiting preparation to
    /// a document-coordinate window. Packed source coverage is copied by rows;
    /// polygon rasterization and affine resampling remain on the GPU.
    pub fn prepare_region(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut crate::submission::CommandEncoder,
        extent: [u32; 2],
        geometry: &Arc<layer_core::Selection>,
        region: Option<PixelRect>,
    ) -> Result<(), GpuRasterError> {
        if self.extent == Some(extent)
            && self.region == region
            && self.geometry.as_ref().is_some_and(|old| old.content_version().identity() == geometry.content_version().identity())
        {
            return Ok(());
        }
        let inverse = geometry
            .affine
            .inverse()
            .ok_or(GpuRasterError::InvalidTransform(
                "Invalid selection transform",
            ))?
            .0;
        // Keep the zero-resample translation path (including layer offsets).
        // Other affine placements are prepared once, not evaluated per brush dab.
        let translation = geometry.affine.0[..4] == [1., 0., 0., 1.];
        let mut edges = Vec::<f32>::new();
        let mut copy_edges = Vec::<std::ops::Range<u32>>::new();
        for copy in geometry.copies() {
            let first = edges.len() as u32 / 4;
            for contour in geometry.contours() {
                for (a, b) in contour
                    .iter()
                    .zip(contour.iter().cycle().skip(1))
                    .take(contour.len())
                {
                    let a = geometry.affine.map(copy.point(*a));
                    let b = geometry.affine.map(copy.point(*b));
                    edges.extend([a.x, a.y, b.x, b.y]);
                }
            }
            copy_edges.push(first..edges.len() as u32 / 4);
        }
        let packing = match &geometry.shape {
            layer_core::SelectionShape::Pixels(p) => p.pixels_per_word(),
            _ => 8,
        };
        let paged_translation = region.is_none()
            && translation
            && matches!(&geometry.shape, layer_core::SelectionShape::Pixels(p) if p.is_paged());
        let paged_bytes = if paged_translation {
            let layer_core::SelectionShape::Pixels(pixels) = &geometry.shape else { unreachable!() };
            Some(pixels.gpu_buffer_bytes())
        } else {
            None
        };
        let format = match &geometry.shape {
            layer_core::SelectionShape::Pixels(p) if paged_translation => p.gpu_format(),
            layer_core::SelectionShape::Pixels(p) => p.coverage_format(),
            _ => 1,
        };
        let requested = region
            .unwrap_or(PixelRect::full(extent))
            .intersect(PixelRect::full(extent));
        let source_region = match &geometry.shape {
            layer_core::SelectionShape::Pixels(pixels) if region.is_some() => {
                let rect = requested.to_rect();
                let mut source = layer_core::Affine(inverse).bounds(rect);
                source.min.x -= 2.;
                source.min.y -= 2.;
                source.max.x += 2.;
                source.max.y += 2.;
                let bounds = if requested.is_empty() {
                    PixelRect::EMPTY
                } else {
                    pixel_rect(source, pixels.extent())
                };
                PixelRect::new(
                    bounds.min_x() / packing * packing,
                    bounds.min_y(),
                    bounds
                        .max_x()
                        .div_ceil(packing)
                        .saturating_mul(packing)
                        .min(pixels.extent()[0]),
                    bounds.max_y(),
                )
            }
            layer_core::SelectionShape::Pixels(pixels) => PixelRect::full(pixels.extent()),
            _ => PixelRect::EMPTY,
        };
        let bounds = match &geometry.shape {
            layer_core::SelectionShape::Pixels(_) if translation => source_region,
            _ => pixel_rect(geometry.bounds(), extent).intersect(requested),
        };
        let words =
            (u64::from(bounds.width().div_ceil(packing)) * u64::from(bounds.height())).max(1);
        let scratch = if copy_edges.len() > 1 { words } else { 0 };
        let bytes = if let Some(paged_bytes) = paged_bytes {
            paged_bytes
        } else {
            (32 + (words + scratch) * 4).next_multiple_of(16)
        };
        let cached_source = !translation
            && matches!(&geometry.shape, layer_core::SelectionShape::Pixels(p)
                if self.pixels.get(&(Arc::as_ptr(p) as usize)).is_some_and(|(w, _, _)| w.strong_count() != 0)
                    && p.gpu_buffer_bytes() <= device.limits().max_storage_buffer_binding_size);
        let source_bytes = match &geometry.shape {
            layer_core::SelectionShape::Pixels(p) if cached_source || (region.is_none() && p.is_paged()) => p.gpu_buffer_bytes(),
            layer_core::SelectionShape::Pixels(_) => (32
                + u64::from(source_region.width().div_ceil(packing))
                    * u64::from(source_region.height())
                    * 4)
            .max(36)
            .next_multiple_of(16),
            _ => edges.len() as u64 * 4,
        };
        let columns = device.limits().max_compute_workgroups_per_dimension;
        if bytes.max(source_bytes) > device.limits().max_storage_buffer_binding_size
            || (edges.len() / 4).div_ceil(columns as usize) > columns as usize
            || (!paged_translation && (bounds.height() > columns || bounds.width().div_ceil(512) > columns))
        {
            return Err(GpuRasterError::SizeOverflow);
        }
        if self.buffer_shared
            || bytes > self.charge.bytes()
            || self.buffer.is_none()
            || (region.is_some() && bytes != self.charge.bytes())
        {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("packed brush selection"),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            self.binding = None;
            self.buffer = Some(buffer);
            self.buffer_shared = false;
            self.charge.resize(bytes);
        }
        let offset = match geometry.shape {
            layer_core::SelectionShape::Pixels(_) if translation => layer_core::Point {
                x: geometry.affine.0[4],
                y: geometry.affine.0[5],
            },
            _ => layer_core::Point::default(),
        };
        let header = [
            bounds.min_x(),
            bounds.min_y(),
            bounds.width(),
            bounds.height(),
            u32::from(geometry.inverted),
            format,
            offset.x.to_bits(),
            offset.y.to_bits(),
        ];
        let mut header_bytes: Vec<_> = header.iter().flat_map(|v| v.to_ne_bytes()).collect();
        if !translation && matches!(geometry.shape, layer_core::SelectionShape::Pixels(_)) {
            let [a, b, c, d, x, y] = inverse;
            header_bytes.extend(resample_rows([[a, c, x], [b, d, y], [0., 0., 1.]]));
        }
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("selection raster geometry header"),
            contents: &header_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_SRC,
        });
        if let layer_core::SelectionShape::Pixels(pixels) = &geometry.shape {
            let source = if region.is_some() && !cached_source {
                pixel_region_buffer(device, pixels, source_region)
            } else {
                self.pixel_buffer(device, pixels)
            };
            let buffer = self.buffer.as_ref().unwrap();
            encoder.copy_buffer_to_buffer(&params, 0, buffer, 0, 32);
            if translation {
                let copy_len = if paged_translation { bytes - 32 } else { words * 4 };
                encoder.copy_buffer_to_buffer(&source, 32, buffer, 32, copy_len);
            } else if !bounds.is_empty() {
                let words = bounds.width().div_ceil(packing);
                self.dispatch_resample(device, encoder, &params, &source, buffer, None, [words, bounds.height()]);
            }
            self.extent = Some(extent);
            self.geometry = Some(geometry.clone());
            self.region = region;
            return Ok(());
        }
        if edges.is_empty() {
            edges.resize(4, 0.);
        }
        let edge_bytes: Vec<_> = edges.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let edge_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("selection contours"),
            contents: &edge_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let buffer = self.buffer.as_ref().unwrap();
        let copies: Vec<_> = copy_edges.iter().enumerate().map(|(copy, range)| {
            let last = u32::from(copy + 1 == copy_edges.len());
            let contents: Vec<u8> = header.into_iter().chain([range.start, range.end, scratch as u32, last]).flat_map(u32::to_ne_bytes).collect();
            let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("selection contour parameters"),
                contents: &contents,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            (range.len() as u32, crate::bindings::group(device, "selection raster inputs", &self.layout, [
                params.as_entire_binding(),
                edge_buffer.as_entire_binding(),
                buffer.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.no_positions),
            ]))
        }).collect();
        // Encoder-ordered writes are essential: replay can use several different
        // selections in one submission, including in the browser backend.
        encoder.copy_buffer_to_buffer(&params, 0, buffer, 0, 32);
        encoder.clear_buffer(buffer, 32, Some(bytes - 32));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("selection coverage initialization"),
            timestamp_writes: None,
        });
        for (edge_count, binding) in &copies {
            pass.set_bind_group(0, binding, &[]);
            if *edge_count > 0 {
                pass.set_pipeline(&self.crossings);
                pass.dispatch_workgroups((*edge_count).min(columns), edge_count.div_ceil(columns), 1);
            }
            if bounds.height() > 0 {
                pass.set_pipeline(&self.fill);
                pass.dispatch_workgroups(bounds.height(), 1, 1);
            }
        }
        self.extent = Some(extent);
        self.geometry = Some(geometry.clone());
        self.region = region;
        Ok(())
    }
    /// A pixel selection's coverage buffer and the rows mapping pixels of a
    /// map's output, or for a warp mesh its layer positions, to its pixels.
    pub fn mapped_source(
        &mut self,
        device: &wgpu::Device,
        selection: &layer_core::Selection,
        map: &layer_core::LayerPlacement,
    ) -> Result<(wgpu::Buffer, [[f32; 3]; 3]), GpuRasterError> {
        let layer_core::SelectionShape::Pixels(pixels) = &selection.shape else {
            return Err(GpuRasterError::InvalidTransform(
                "Contour selections map on the CPU",
            ));
        };
        let m = layer_core::Projective::from_affine(selection.affine)
            .then(map.projective().unwrap_or(layer_core::Projective::IDENTITY))
            .and_then(layer_core::Projective::inverse)
            .ok_or(GpuRasterError::InvalidTransform("Invalid selection transform"))?
            .0;
        Ok((self.pixel_buffer(device, pixels), [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]]))
    }
    /// Resample `rect` of a mapped selection's byte coverage into `output`:
    /// at each pixel center through the source's rows, or through the mesh
    /// positions rasterized for `rect` into an output `width` pixels wide.
    pub fn resample_window(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::submission::CommandEncoder,
        (source, rows): &(wgpu::Buffer, [[f32; 3]; 3]),
        output: &wgpu::Buffer,
        rect: PixelRect,
        positions: Option<(&wgpu::TextureView, u32)>,
    ) {
        let width = positions.map_or(0, |(_, width)| width);
        let header = [rect.min_x(), rect.min_y(), rect.width(), rect.height(), 0, 2, width, 0];
        let params: Vec<u8> = header
            .into_iter()
            .flat_map(u32::to_ne_bytes)
            .chain(resample_rows(*rows))
            .collect();
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mapped selection parameters"),
            contents: &params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let words = rect.width().div_ceil(4);
        self.dispatch_resample(device, encoder, &params, source, output, positions.map(|(view, _)| view), [words, rect.height()]);
    }
    #[allow(clippy::too_many_arguments)]
    fn dispatch_resample(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::submission::CommandEncoder,
        params: &wgpu::Buffer,
        source: &wgpu::Buffer,
        output: &wgpu::Buffer,
        positions: Option<&wgpu::TextureView>,
        [words, rows]: [u32; 2],
    ) {
        let binding = crate::bindings::group(device, "selection resample inputs", &self.layout, [
            params.as_entire_binding(),
            source.as_entire_binding(),
            output.as_entire_binding(),
            wgpu::BindingResource::TextureView(positions.unwrap_or(&self.no_positions)),
        ]);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("resample selection"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.resample);
        pass.set_bind_group(0, &binding, &[]);
        pass.dispatch_workgroups(words.div_ceil(64), rows, 1);
    }
}
/// Destination-to-source rows of the resample shader's parameters.
fn resample_rows(rows: [[f32; 3]; 3]) -> impl Iterator<Item = u8> {
    rows.into_iter()
        .flat_map(|[a, b, c]| [a, b, c, 0.])
        .flat_map(f32::to_ne_bytes)
}

pub(super) fn page_words_for<'a>(
    extent: [u32; 2],
    base: &layer_core::SelectionPageBase,
    pages: &'a layer_core::SelectionPages,
    coord: [u32; 2],
) -> std::borrow::Cow<'a, [u32]> {
    if let Some((page, _)) = pages.get(&coord) {
        return std::borrow::Cow::Borrowed(page);
    }
    let mut out = vec![0u32; layer_core::SELECTION_PAGE_WORDS];
    let (oy, col0) = (coord[1] * layer_core::SELECTION_PAGE_SIZE, (coord[0] * 64) as usize);
    let valid_cols = (extent[0].div_ceil(4) as usize).saturating_sub(col0).min(64);
    if valid_cols > 0 {
        for ly in 0..extent[1].saturating_sub(oy).min(layer_core::SELECTION_PAGE_SIZE) {
            base.copy_row_words(extent, oy + ly, col0, &mut out[ly as usize * 64..ly as usize * 64 + valid_cols]);
        }
    }
    std::borrow::Cow::Owned(out)
}

pub(super) fn paged_header_table(extent: [u32; 2], layout: &layer_core::PagedLayout) -> Vec<u32> {
    let [pw, ph] = layout.grid;
    let mut words = vec![0u32; 8 + (pw * ph) as usize];
    words[..8].copy_from_slice(&[0, 0, extent[0], extent[1], 0, layout.format, 0, 0]);
    for (idx, &coord) in layout.pages.iter().enumerate() {
        words[8 + (coord[1] * pw + coord[0]) as usize] = idx as u32 + 1;
    }
    words
}

fn build_paged_buffer(
    device: &wgpu::Device,
    pixels: &layer_core::SelectionPixels,
) -> wgpu::Buffer {
    let extent = pixels.extent();
    let layout = pixels.paged_layout().unwrap();
    let (base, pages) = pixels.paged_parts().unwrap();
    let mut bytes = Vec::with_capacity(layout.byte_size as usize);
    bytes.extend_from_slice(crate::stamp::binning::as_bytes(&paged_header_table(extent, &layout)));
    for &coord in &layout.pages {
        bytes.extend_from_slice(crate::stamp::binning::as_bytes(&page_words_for(extent, base, pages, coord)));
    }
    bytes.resize(layout.byte_size as usize, 0);
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("paged selection pixels"),
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    })
}

fn pixel_region_buffer(
    device: &wgpu::Device,
    pixels: &layer_core::SelectionPixels,
    bounds: PixelRect,
) -> wgpu::Buffer {
    let packing = pixels.pixels_per_word();
    let width = bounds.width().div_ceil(packing) as usize;
    let mut bytes = Vec::with_capacity(32 + width * bounds.height() as usize * 4);
    bytes.extend_from_slice(crate::stamp::binning::as_bytes(&[bounds.min_x(), bounds.min_y(), bounds.width(), bounds.height(), 0, pixels.coverage_format(), 0, 0]));
    let col_start = bounds.min_x() as usize / packing as usize;
    let mut row = vec![0u32; width];
    for y in bounds.min_y()..bounds.max_y() {
        pixels.copy_row_words(y, col_start, &mut row);
        bytes.extend_from_slice(crate::stamp::binning::as_bytes(&row));
    }
    bytes.resize(bytes.len().max(36).next_multiple_of(16), 0);
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("windowed selection pixels"),
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    #[cfg(test)] crate::test_support::PassCounts {
        buffer_writes: 1, selection_gpu_alloc: buffer.size(), selection_gpu_write: buffer.size(),
        selection_cpu_alloc: buffer.size(), ..Default::default()
    }.record();
    buffer
}

fn buffer_entry(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::buffer(binding, wgpu::ShaderStages::COMPUTE, ty, false, None)
}
