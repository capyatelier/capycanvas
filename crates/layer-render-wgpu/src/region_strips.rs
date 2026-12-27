use super::*;
use super::areas::Steps;
use crate::analysis_compute::{Params, Pipelines, buffer, groups};
use crate::frame_demand::{Allowance, Delivery, Input, Outstanding, Producer};
use layer_render::EdgeStripRequest;
use std::collections::BTreeMap;

const PAGES_AT_ONCE: usize = 16;

pub(super) struct StripJob {
    request: EdgeStripRequest,
    frame: Arc<artwork::Frame>,
    scope: Option<SceneScope>,
    block: u32,
    pages: Vec<([u32; 2], [u32; 2])>,
    rows: wgpu::Buffer,
    blocks: wgpu::Buffer,
    colors: wgpu::Buffer,
    readback: wgpu::Buffer,
    written: bool,
    rx: Option<Delivery<Vec<[f32; 4]>>>,
    steps: Steps,
}

fn block_size(spacing: f32) -> u32 { 1 << (spacing.max(1.).log2().round_ties_even() as u32).min(7) }

fn crossed_pages(strip: &layer_render::EdgeStrip, extent: [u32; 2], block: u32) -> Vec<([u32; 2], [u32; 2])> {
    let mut pages = BTreeMap::<[u32; 2], [u32; 2]>::new();
    let pieces = (strip.side as f32 * strip.spacing / 64.).ceil().max(1.) as i32;
    let half = strip.side as f32 * strip.spacing / pieces as f32;
    let margin = half + 1.5 * block as f32 + 1.;
    for (row, &[x, y, nx, ny]) in (0u32..).zip(strip.rows.iter()) {
        for piece in 0..pieces {
            let away = (2 * piece + 1 - pieces) as f32 * half;
            let span = |at: f32, extent: u32| [at - margin, at + margin].map(|at| at.clamp(0., (extent - 1) as f32) as u32 / PAGE_SIZE);
            let ([left, right], [top, bottom]) = (span(x + nx * away, extent[0]), span(y + ny * away, extent[1]));
            for page in (top..=bottom).flat_map(|y| (left..=right).map(move |x| [y, x])) {
                pages.entry(page).or_insert([row, row + 1])[1] = row + 1;
            }
        }
    }
    pages.into_iter().rev().map(|([y, x], rows)| ([x, y], rows)).collect()
}

impl StripJob {
    pub fn new(r: &WgpuRasterizer, request: EdgeStripRequest) -> Result<Self, GpuRasterError> {
        let strip = &request.strip;
        let columns = strip.columns();
        let cells = u64::from(columns) * strip.rows.len() as u64;
        if cells == 0 || cells * 16 > r.device.limits().max_storage_buffer_binding_size || r.document_extent.contains(&0)
            || !strip.spacing.is_finite() || strip.rows.iter().flatten().any(|v| !v.is_finite()) {
            return Err(GpuRasterError::InvalidExtent);
        }
        let (_, frame, scope) = r.resolve_snap_frame(&request.source).ok_or(GpuRasterError::InvalidExtent)?;
        let block = block_size(strip.spacing);
        let side = u64::from(PAGE_SIZE / block);
        Ok(Self {
            pages: crossed_pages(strip, r.document_extent, block),
            rows: buffer(&r.device, strip.rows.len() as u64 * 16, "edge strip rows"),
            blocks: buffer(&r.device, side * side * 16, "edge strip page"),
            colors: buffer(&r.device, cells * 16, "edge strip colors"),
            readback: r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("edge strip readback"),
                size: cells * 16,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            request, frame, scope, block, written: false, rx: None, steps: Steps::default(),
        })
    }
    pub fn storage_bytes(&self) -> u64 {
        [&self.rows, &self.blocks, &self.colors, &self.readback].into_iter().map(wgpu::Buffer::size).sum()
    }
    pub fn demand(&self, r: &WgpuRasterizer) -> Option<Outstanding> {
        let Some(rx) = &self.rx else { return self.steps.demand(r); };
        if let Some(wake) = r.preparation_wake.as_ref().filter(|_| !rx.arrived()) { r.device.on_next_completion(wake); }
        Some(if rx.arrived() { Outstanding::Runnable } else { Outstanding::Blocked(Input::Gpu) })
    }
    pub fn awaits_result(&self) -> bool { self.rx.is_some() || self.steps.awaits_result() }
    pub fn advance(&mut self, r: &mut WgpuRasterizer, regions: &mut RegionRequests) -> Result<Option<RegionOutput>, GpuRasterError> {
        if let Some(rx) = &self.rx {
            let request_id = self.request.request_id;
            return rx.take().transpose().map(|colors| colors.map(|colors| RegionOutput::EdgeStrip { request_id, colors }));
        }
        let mut steps = mem::take(&mut self.steps);
        let result = steps.advance(r, regions, "edge strip", |r, regions, encoder, _: Allowance| self.encode(r, regions, encoder));
        self.steps = steps;
        result
    }
    fn encode(&mut self, r: &mut WgpuRasterizer, regions: &mut RegionRequests, encoder: &mut crate::submission::CommandEncoder) -> Result<Option<RegionOutput>, GpuRasterError> {
        r.compilation.check()?;
        let pipelines = regions.strip_pipelines.get_or_insert_with(|| Arc::new(Pipelines::new(&r.device, "edge strip",
            [&crate::working_color::shader(&r.device), include_str!("region_strips.wgsl")].concat(), &["shrink_page", "gather_strip"]))).clone();
        if !r.compilation.require(&pipelines.pipelines, startup::BRUSH) {
            regions.compiling = Some(RegionRequests::recipes(&pipelines.pipelines));
            return Err(GpuRasterError::NotReady);
        }
        r.drain_image_decodes(encoder)?;
        if !self.written {
            let rows: Vec<u8> = self.request.strip.rows.as_flattened().iter().flat_map(|v| v.to_ne_bytes()).collect();
            r.uploads.write(encoder, &self.rows, &rows)?;
            encoder.clear_buffer(&self.colors, 0, None);
            self.written = true;
        }
        for _ in 0..PAGES_AT_ONCE {
            let Some(&(page, rows)) = self.pages.last() else { break; };
            let rect = page_rect(page).intersect(PixelRect::full(r.document_extent));
            let scene = self.frame.scene.view().with_scope(self.scope.as_ref().unwrap_or(&self.frame.scope));
            let packet = FramePacket { scene, ..self.frame.packet(r.document_extent) };
            let tile = r.sampled_region(packet, rect, [PAGE_SIZE; 2], encoder);
            if matches!(tile, Err(GpuRasterError::NotReady)) && !encoder.has_work() {
                regions.awaiting = Some(r.color_sampler.awaiting().unwrap_or_else(|| Producer::decode(r)));
            }
            let tile = tile?;
            self.pages.pop();
            let count = [rect.width(), rect.height()].map(|n| n.div_ceil(self.block));
            let origin = page.map(|n| n * (PAGE_SIZE / self.block));
            let total = r.document_extent.map(|n| n.div_ceil(self.block));
            pipelines.encode(&r.device, encoder, 0, Params {
                size: [count[0], count[1], rect.width(), rect.height()],
                aux: [self.block, 0, 0, 0],
                ..Default::default()
            }, [None; 3], &self.blocks, Some(&tile.view), groups(count));
            pipelines.encode(&r.device, encoder, 1, Params {
                size: [count[0], count[1], origin[0], origin[1]],
                aux: [total[0], total[1], rows[0], rows[1]],
                values: [self.request.strip.spacing, self.block as f32, 0., 0.],
                weights: [self.request.strip.columns() as f32, 0., 0., 0.],
            }, [Some(&self.rows), Some(&self.blocks), None], &self.colors, None, groups([self.request.strip.columns(), rows[1] - rows[0]]));
        }
        if self.pages.is_empty() {
            encoder.copy_buffer_to_buffer(&self.colors, 0, &self.readback, 0, self.colors.size());
            let (tx, rx) = Delivery::channel(r.device.loss());
            crate::raster::map_then(&r.device, Some(encoder), &self.readback, self.readback.size(), |bytes| {
                Ok(bytes.as_chunks::<16>().0.iter().map(|cell| std::array::from_fn(|c| f32::from_ne_bytes(std::array::from_fn(|b| cell[c * 4 + b])))).collect())
            }, move |result| { let _ = tx.send(result); });
            self.rx = Some(rx);
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "region_strips_tests.rs"]
mod tests;
