use super::*;
use crate::frame_demand::{Allowance, Delivery, Outstanding, Producer, UnitWait};
use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileKey};
use layer_render::{RefineEdgeRequest, RefineEdgeResult};
use selection_refine::SelectionRefiner;
use std::collections::{BTreeSet, VecDeque};

mod steps;
#[cfg(test)]
mod tests;
pub(super) use steps::Pipelines;
use steps::{Grid, Solid, Steps, TILE, TileSet, page_texture, working_bytes};

const WORKING_SIDE: u32 = 1024;
const MARGIN: u32 = 24;
const PAGES_AT_ONCE: u32 = 2;
const COVERAGES: u64 = 8;

struct Layout {
    crop: [u32; 4],
    open: Vec<[u32; 4]>,
    levels: Vec<([u32; 2], TileSet)>,
}
impl Layout {
    fn new(extent: [u32; 2], open: &[[u32; 4]]) -> Self {
        let all = open.iter().fold([u32::MAX, u32::MAX, 0, 0], |all, open| [all[0].min(open[0]), all[1].min(open[1]), all[2].max(open[2]), all[3].max(open[3])]);
        let low = [0, 1].map(|axis| all[axis].saturating_sub(MARGIN));
        let size = [0, 1].map(|axis| (all[axis + 2] + MARGIN).min(extent[axis]) - low[axis]);
        let open: Vec<_> = open.iter().map(|open| [open[0] - low[0], open[1] - low[1], open[2] - low[0], open[3] - low[1]]).collect();
        let mut sizes = vec![size];
        let mut side = f64::from(extent[0].max(extent[1]));
        while side > f64::from(WORKING_SIDE) {
            sizes.push(sizes.last().unwrap().map(|length| length.div_ceil(2)));
            side /= 2.;
        }
        let working = sizes.len() - 1;
        let levels = sizes.into_iter().enumerate().map(|(level, grid)| (grid, TileSet::new(grid, size, &open, if level == working { 0 } else { MARGIN }))).collect();
        Self { crop: [low[0], low[1], size[0], size[1]], open, levels }
    }
    fn bytes(&self, extent: [u32; 2]) -> u64 {
        let ((size, _), sharpened) = self.levels.split_last().unwrap();
        let pictures: u64 = sharpened.iter().map(|(_, set)| set.picture_bytes()).sum();
        let solver = sharpened.iter().map(|(_, set)| set.solver_bytes()).max().unwrap_or(0);
        let coverage = u64::from(extent[0].div_ceil(4)) * u64::from(extent[1]) * 4;
        let [kept, solving] = working_bytes(*size, [self.crop[2], self.crop[3]], &self.open);
        pictures + kept + solving.max(solver) + coverage * COVERAGES
    }
}

struct Plan {
    crop: [u32; 4],
    open: Vec<[u32; 4]>,
    grids: Vec<Grid>,
    guide: Option<wgpu::Buffer>,
    solid: Option<Solid>,
    frame: Arc<artwork::Frame>,
    scope: Option<layer_core::authored::SceneScope>,
}
impl Plan {
    fn crop_size(&self) -> [u32; 2] { [self.crop[2], self.crop[3]] }
}
enum Part {
    Pages(VecDeque<[u32; 2]>),
    Quarter,
    Working,
    Paint(VecDeque<[u32; 2]>),
    Sharpen(usize),
    Cover(usize),
    Publish(wgpu::Buffer, bool),
}
enum Stage {
    Prepare,
    Locate([u32; 4], wgpu::Buffer),
    Located([u32; 4], Delivery<Vec<u32>>),
    Run(Option<Box<Plan>>, VecDeque<Part>),
}
enum Reading {
    Open([u32; 4], wgpu::Buffer),
    Result(flood::Region, wgpu::Buffer, bool),
}
struct Answer { pixels: Delivery<Arc<layer_core::SelectionPixels>>, coverage: wgpu::Buffer, colors: Option<RasterRevision>, finished: bool }
pub(super) struct RefineJob {
    request: RefineEdgeRequest,
    stage: Stage,
    masks: Option<[wgpu::Buffer; 2]>,
    chunks: flood::Chunks,
    capture: artwork::Capture,
    data: RasterData,
    native: Option<raster::NativeCapture>,
    colors: Option<RasterRevision>,
    reading: Option<Reading>,
    results: VecDeque<Answer>,
    wait: UnitWait,
    bytes: u64,
}

fn pages_over([x, y, w, h]: [u32; 4]) -> impl Iterator<Item = [u32; 2]> {
    (y / PAGE_SIZE..(y + h).div_ceil(PAGE_SIZE)).flat_map(move |row| (x / PAGE_SIZE..(x + w).div_ceil(PAGE_SIZE)).map(move |column| [column, row]))
}

impl RefineJob {
    pub(super) fn new(request: RefineEdgeRequest) -> Self {
        Self {
            request,
            stage: Stage::Prepare,
            masks: None,
            chunks: Default::default(),
            capture: Default::default(),
            data: Default::default(),
            native: None,
            colors: None,
            reading: None,
            results: Default::default(),
            wait: Default::default(),
            bytes: 0,
        }
    }
    pub(super) fn storage_bytes(&self) -> u64 {
        self.bytes + self.capture.storage_bytes()
    }
    pub(super) fn finished(&self) -> bool {
        self.encoded() && self.results.is_empty()
    }
    fn encoded(&self) -> bool {
        self.chunks.is_empty() && matches!(&self.stage, Stage::Run(_, parts) if parts.is_empty())
    }
    pub(super) fn awaits_result(&self) -> bool {
        !self.results.is_empty() || matches!(self.stage, Stage::Located(..))
    }
    fn arrived(&self) -> bool {
        self.results.front().is_some_and(|answer| answer.pixels.arrived()) || matches!(&self.stage, Stage::Located(_, open) if open.arrived())
    }
    pub(super) fn demand(&self, r: &WgpuRasterizer, regions: &RegionRequests, gpu_wait: &dyn Fn(&dyn Fn() -> bool) -> Outstanding) -> Option<Outstanding> {
        if self.arrived() || r.device.loss().error().is_some() { return Some(Outstanding::Runnable); }
        if self.encoded() || matches!(self.stage, Stage::Located(..)) { return Some(gpu_wait(&|| self.arrived())); }
        if let Outstanding::Blocked(input) = gpu_wait(&|| regions.slot_free()) { return Some(Outstanding::Blocked(input)); }
        self.wait.demand(r)
    }
    pub(super) fn advance(&mut self, r: &mut WgpuRasterizer, regions: &mut RegionRequests) -> Result<Option<RegionOutput>, GpuRasterError> {
        if let Some(pixels) = self.results.front().and_then(|answer| answer.pixels.take()) {
            let Answer { coverage, colors, finished, .. } = self.results.pop_front().unwrap();
            let pixels = pixels?;
            r.selection_clip.remember_pixels(&pixels, coverage);
            return Ok(Some(RegionOutput::RefineEdge(RefineEdgeResult { request_id: self.request.request_id, pixels, colors, finished })));
        }
        if let Some(error) = r.device.loss().error().cloned().or_else(|| self.wait.ended()) { return Err(error); }
        for _ in 0..selection_refine::CHUNKS_IN_FLIGHT {
            if self.encoded() || !regions.slot_free() { break; }
            let Some(allowance) = self.wait.eligible(r) else { break; };
            let mut encoder = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("refine edge") });
            self.wait = UnitWait::default();
            let result = self.encode(r, regions, &mut encoder, allowance);
            r.metrics.command_passes += encoder.pass_count();
            regions.submit(r, encoder);
            if let Some(reading) = self.reading.take() { self.read(r, reading); }
            match result {
                Ok(true) => {}
                Ok(false) => break,
                Err(GpuRasterError::Waiting(waiting)) => {
                    self.wait = UnitWait::refused(waiting.need().clone(), allowance);
                    break;
                }
                Err(GpuRasterError::NotReady | GpuRasterError::NotPublished) => {
                    self.wait = UnitWait::Input(self.capture.awaiting().unwrap_or_else(|| Producer::decode(r)), allowance);
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
    fn encode(&mut self, r: &mut WgpuRasterizer, regions: &mut RegionRequests, encoder: &mut crate::submission::CommandEncoder, allowance: Allowance) -> Result<bool, GpuRasterError> {
        r.compilation.check()?;
        if !self.chunks.is_empty() {
            let limit = regions.pace.lock().unwrap().limit;
            regions.planned = self.chunks.next_within(encoder, regions.pieces, limit);
            return Ok(true);
        }
        let extent = r.document_extent;
        let at_once = regions.pieces.min(PAGES_AT_ONCE) as usize;
        let pipelines = regions.refine_pipelines.get_or_insert_with(|| Arc::new(Pipelines::new(&r.device))).clone();
        let device = r.device.clone();
        let mut steps = Steps { device: &device, pipelines: &pipelines, chunks: &mut self.chunks };
        match &mut self.stage {
            Stage::Prepare => {
                let mut needs = pipelines.needs();
                needs.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
                needs.compute.push(regions.refiner(r).bounds_pipeline().clone());
                if self.request.colors {
                    needs.compute.extend(r.native_edit.as_ref().ok_or(GpuRasterError::InvalidExtent)?.required_pipelines(r.document_color.depth).cloned());
                    r.prepare_source_backing()?;
                }
                if !needs.require(&r.compilation, startup::BRUSH) {
                    self.wait = UnitWait::Input(Producer::RequestCompile(Arc::new(needs)), allowance);
                    return Ok(false);
                }
                let mut masks = Vec::with_capacity(2);
                for selection in [&self.request.opening, &self.request.open] {
                    r.selection_clip.prepare(&r.device, encoder, extent, selection)?;
                    masks.push(RegionRequests::copy(&r.device, encoder, r.selection_clip.buffer.as_ref().unwrap(), "refine edge coverage"));
                }
                let masks: [wgpu::Buffer; 2] = masks.try_into().unwrap();
                let open = &self.request.open;
                let area = if open.inverted { PixelRect::full(extent) } else { pixel_rect(open.bounds(), extent) };
                if area.is_empty() {
                    self.stage = Stage::Run(None, [Part::Cover(0)].into());
                } else {
                    let area = [area.min_x(), area.min_y(), area.width(), area.height()];
                    self.stage = Stage::Locate(area, steps.located(&masks, area));
                }
                self.masks = Some(masks);
            }
            Stage::Locate(area, tiles) => {
                let staging = staging(&r.device, tiles.size());
                encoder.copy_buffer_to_buffer(tiles, 0, &staging, 0, tiles.size());
                self.reading = Some(Reading::Open(*area, staging));
            }
            Stage::Located(area, tiles) => {
                let Some(tiles) = tiles.take() else { return Ok(false); };
                let area = *area;
                let wide = area[2].div_ceil(TILE);
                let open: Vec<_> = tiles?.into_iter().enumerate().filter(|(_, bounds)| *bounds != 0).map(|(at, bounds)| {
                    let corner = [area[0] + at as u32 % wide * TILE, area[1] + at as u32 / wide * TILE];
                    let side = |shift: u32| (bounds >> shift) & 15;
                    [corner[0] + side(0), corner[1] + side(4), corner[0] + side(8) + 1, corner[1] + side(12) + 1]
                }).collect();
                if open.is_empty() {
                    self.stage = Stage::Run(None, [Part::Cover(0)].into());
                    return Ok(true);
                }
                let layout = Layout::new(extent, &open);
                self.bytes = layout.bytes(extent);
                let limits = r.device.limits();
                let largest = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
                if r.factory.memory_budget().import_headroom_bytes() < self.bytes || layout.levels.iter().any(|(_, set)| set.largest_buffer() > largest) {
                    return Err(GpuRasterError::StrokeMemory);
                }
                let (_, frame, scope) = r.resolve_snap_frame(&self.request.source).ok_or(GpuRasterError::InvalidExtent)?;
                let working = layout.levels.len() - 1;
                let grids: Vec<_> = layout.levels.into_iter().enumerate().map(|(level, (size, set))| Grid::new(&r.device, size, set, level == working)).collect();
                for grid in &grids { grid.list_tiles(encoder); }
                let mut parts = VecDeque::from([Part::Pages(pages_over(layout.crop).collect()), Part::Quarter, Part::Cover(working + 1), Part::Working]);
                if self.request.colors {
                    let pages: BTreeSet<_> = open.iter().flat_map(|open| pages_over([open[0], open[1], open[2] - open[0], open[3] - open[1]])).collect();
                    parts.push_back(Part::Paint(pages.into_iter().collect()));
                }
                parts.push_back(Part::Cover(working));
                parts.extend((0..working).rev().map(Part::Sharpen));
                if working > 0 { parts.push_back(Part::Cover(0)); }
                self.stage = Stage::Run(Some(Box::new(Plan { crop: layout.crop, open: layout.open, grids, guide: None, solid: None, frame, scope })), parts);
            }
            Stage::Run(plan, parts) => {
                let masks = self.masks.as_ref().unwrap();
                match parts.front_mut().unwrap() {
                    Part::Pages(pages) => {
                        let plan = plan.as_ref().unwrap();
                        r.drain_image_decodes(encoder)?;
                        for _ in 0..at_once {
                            let Some(&page) = pages.front() else { break; };
                            let [x, y, w, h] = plan.crop;
                            let rect = page_rect(page).intersect(PixelRect::new(x, y, x + w, y + h));
                            let view = plan.frame.scene.view();
                            let scene = view.with_scope(plan.scope.as_ref().unwrap_or(&plan.frame.scope));
                            let tile = self.capture.region(r, FramePacket { scene, ..plan.frame.packet(extent) }, rect, [PAGE_SIZE; 2], encoder)?;
                            let inside = [rect.min_x() - x, rect.min_y() - y, rect.width(), rect.height()];
                            for grid in &plan.grids { steps.gathered(grid, masks, plan.crop, inside, &tile.view).encode(encoder); }
                            pages.pop_front();
                        }
                        if pages.is_empty() {
                            self.capture = Default::default();
                            parts.pop_front();
                        }
                        return Ok(true);
                    }
                    Part::Quarter => {
                        let plan = plan.as_mut().unwrap();
                        let working = plan.grids.last().unwrap();
                        steps.marked(working, masks, plan.crop);
                        let (guide, quarter) = steps.solved_quarter(working, &plan.open, plan.crop_size());
                        plan.guide = Some(guide);
                        plan.grids.push(quarter);
                    }
                    Part::Working => {
                        let plan = plan.as_mut().unwrap();
                        let before = (plan.guide.take().unwrap(), plan.grids.pop().unwrap());
                        plan.solid = Some(steps.solved_working(plan.grids.last().unwrap(), before, &plan.open, plan.crop_size()));
                    }
                    Part::Paint(pages) => {
                        let plan = plan.as_ref().unwrap();
                        if !pages.is_empty() {
                            let mut inputs = Vec::new();
                            let taken = at_once.min(pages.len());
                            for &page in pages.range(..taken) {
                                let texture = page_texture(&r.device, [PAGE_SIZE; 2], wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC);
                                steps.painted(plan.solid.as_ref().unwrap(), masks, plan.crop, page.map(|side| side * PAGE_SIZE), &texture.create_view(&Default::default())).encode(encoder);
                                let tile = RasterTile::pending(r.document_color().paint_descriptor());
                                self.data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: page }, tile.clone());
                                inputs.push((texture, tile));
                            }
                            let capture = r.encode_private_tiles(inputs, encoder)?;
                            pages.drain(..taken);
                            if let Some(native) = &mut self.native { native.append(capture); } else { self.native = Some(capture); }
                            return Ok(true);
                        }
                        r.submit_private_tiles(self.native.take().unwrap())?;
                        self.colors = Some(RasterRevision::backed(std::mem::take(&mut self.data)));
                    }
                    Part::Sharpen(level) => {
                        let plan = plan.as_ref().unwrap();
                        let [grid, from, ..] = &plan.grids[*level..] else { unreachable!() };
                        steps.marked(grid, masks, plan.crop);
                        steps.sharpened(grid, from, plan.solid.as_ref().unwrap());
                    }
                    Part::Cover(level) => {
                        let level = *level;
                        let output = SelectionRefiner::coverage_buffer(&r.device, encoder, [0; 2], extent, false, "refined edge coverage");
                        let (grid, crop) = plan.as_ref().map_or((None, [0; 4]), |plan| (Some(&plan.grids[level]), plan.crop));
                        steps.covered(grid, masks, crop, extent, &output);
                        parts.insert(1, Part::Publish(output, level == 0));
                    }
                    Part::Publish(output, finished) => {
                        let finished = *finished;
                        let region = regions.refiner(r).bounds_only(&r.device, encoder, extent, output.clone());
                        let staging = staging(&r.device, region.bounds_offset + 32);
                        encoder.copy_buffer_to_buffer(&region.coverage, 0, &staging, 0, staging.size());
                        self.reading = Some(Reading::Result(region, staging, finished));
                    }
                }
                parts.pop_front();
            }
        }
        Ok(true)
    }
    fn read(&mut self, r: &WgpuRasterizer, reading: Reading) {
        match reading {
            Reading::Open(area, staging) => {
                let (tx, rx) = Delivery::channel(r.device.loss());
                raster::map_then(&r.device, None, &staging, staging.size(),
                    |bytes| Ok(bytes.as_chunks::<4>().0.iter().map(|word| u32::from_ne_bytes(*word)).collect()),
                    move |tiles| { let _ = tx.send(tiles); });
                self.stage = Stage::Located(area, rx);
            }
            Reading::Result(region, staging, finished) => {
                let (tx, rx) = Delivery::channel(r.device.loss());
                let capture = selection_readback::Capture { size: staging.size(), buffer: staging, coverage_size: region.bounds_offset, underfill_offset: None, seal_records: 0, seed_offset: None, next: false };
                selection_readback::capture_selection(&r.device, r.factory.memory_budget().clone(), capture, r.document_extent, true, self.request.request_id, false, tx,
                    |result, _, _| result.pixels);
                self.results.push_back(Answer { pixels: rx, coverage: region.coverage, colors: self.colors.clone(), finished });
            }
        }
    }
}
fn staging(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("refine edge readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
