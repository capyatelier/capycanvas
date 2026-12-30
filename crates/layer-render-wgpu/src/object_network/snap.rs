use super::answer::answer_working_bytes;
use super::reading::{self, ReadingSizes};
use super::steps::{Dispatch, InFlightCounter, PipeKey, pipelines};
use super::weights::small_shape;
use crate::{
    FramePacket, GpuRasterError, PAGE_SIZE, PipelineDevice, PixelRect, WgpuRasterizer,
    analysis_compute::{Params, buffer},
    artwork, deferred::Deferred, frame_demand,
    submission::CommandEncoder,
};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use wgpu::util::DeviceExt;

const LOOK_SIDE: u32 = 640;
const WORKING_SIDE: u32 = 1024;
const EDGE_PASSES: u32 = 80;
const EDGE_PASSES_PER_CHUNK: u32 = 10;
const FINE_PAGES_PER_CHUNK: usize = 4;
const MAX_EDGE_TILES: u32 = 4096;
const COLOR_REACH: u32 = 4;
const WEIGHTS_DEFAULT_BYTES: u64 = 5 << 20;

const TEX_ENTRIES: [&str; 3] = ["accum_small_rgb", "edge_fine_hist_page", "edge_fine_halo_page"];
const RW_ENTRIES: [&str; 19] = [
    "finalize_small_rgb", "shrink_previous", "upsample_area", "upsample_marks",
    "edge_extract_coverage", "upsample_line_chosen", "edge_mark_band", "edge_mark_ring",
    "edge_mark_tiles", "edge_mark_pages", "edge_count_tile_rows", "edge_scan_tile_rows",
    "edge_fill_tile_rows", "edge_hist_blur", "edge_init_links", "edge_init_state",
    "edge_dual_step", "edge_primal_step", "edge_extract_coarse",
];
const ATOMIC_ENTRIES: [&str; 1] = ["edge_hist_accum_coarse"];

pub(crate) fn snap_fits(extent: [u32; 2], limits: &wgpu::Limits) -> bool {
    let [w, h] = extent;
    if w == 0 || h == 0 || w > 65535 || h > 65535 {
        return false;
    }
    let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
    let table = u64::from(w.div_ceil(PAGE_SIZE)) * u64::from(h.div_ceil(PAGE_SIZE)) * 4;
    let paint_out = 32 + table + 65_536;
    paint_out <= max_buf
        && w <= limits.max_texture_dimension_2d && h <= limits.max_texture_dimension_2d
        && edge_fits([w.min(WORKING_SIDE), h.min(WORKING_SIDE)], limits)
}

fn edge_solve_fixed_bytes(ew: u32, eh: u32) -> u64 {
    let plane = u64::from(ew.div_ceil(32)) * u64::from(eh);
    let (tiles_w, tiles_h) = (u64::from(ew.div_ceil(16)), u64::from(eh.div_ceil(16)));
    let max_tiles = (tiles_w * tiles_h).clamp(1, u64::from(MAX_EDGE_TILES));
    plane * 12 + (4100 + max_tiles) * 4 + 16 + tiles_w * tiles_h * 4 + 24578 * 4
}

fn edge_solve_pools_bytes(ew: u32, eh: u32) -> u64 {
    let max_tiles = (u64::from(ew.div_ceil(16)) * u64::from(eh.div_ceil(16))).clamp(1, u64::from(MAX_EDGE_TILES));
    max_tiles * (1024 + 1536) * 4
}

fn edge_solve_halo_bytes(ew: u32, eh: u32) -> u64 {
    let max_tiles = (u64::from(ew.div_ceil(16)) * u64::from(eh.div_ceil(16))).clamp(1, u64::from(MAX_EDGE_TILES));
    max_tiles * 400 * 4
}

pub(crate) fn snap_working_bytes(eb: u64, weights_bytes: Option<u64>) -> u64 {
    let reading_sizes = ReadingSizes::for_elem(eb, [LOOK_SIDE; 2]);
    let capture_page = u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 8;
    let reading_peak = reading_sizes.a + reading_sizes.b + reading_sizes.x * 2 + reading_sizes.retained() + capture_page;
    let s4 = u64::from(LOOK_SIDE / 4);
    let answer_peak = reading_sizes.retained() + answer_working_bytes(eb, [LOOK_SIDE; 2], 25) + s4 * s4 * 12;
    let edge_peak = edge_settle_peak_bytes([WORKING_SIDE, WORKING_SIDE], capture_page);
    weights_bytes.unwrap_or(WEIGHTS_DEFAULT_BYTES) + reading_peak.max(answer_peak).max(edge_peak)
}

fn pack_params(device: &PipelineDevice, label: &'static str, params: Params) -> wgpu::Buffer {
    let mut packed = [0u8; 64];
    packed[..16].copy_from_slice(params.size.map(u32::to_ne_bytes).as_flattened());
    packed[16..32].copy_from_slice(params.aux.map(u32::to_ne_bytes).as_flattened());
    packed[32..48].copy_from_slice(params.values.map(f32::to_ne_bytes).as_flattened());
    packed[48..].copy_from_slice(params.weights.map(f32::to_ne_bytes).as_flattened());
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label), contents: &packed, usage: wgpu::BufferUsages::UNIFORM,
    })
}

pub(super) struct SnapPipelines {
    tex_layout: crate::bindings::Layout,
    buf_layout: crate::bindings::Layout,
    dummy_ro: wgpu::Buffer,
    dummy_rw0: wgpu::Buffer,
    dummy_rw1: wgpu::Buffer,
    pipes: HashMap<&'static str, Deferred<wgpu::ComputePipeline>>,
    all: Vec<Deferred<wgpu::ComputePipeline>>,
}

impl SnapPipelines {
    pub(super) fn new(device: &PipelineDevice) -> Self {
        let uniform = crate::bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None);
        let ro = |b| crate::bindings::buffer(b, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None);
        let rw = |b| crate::bindings::buffer(b, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None);
        let tex_layout = crate::bindings::layout(device, "snap tex", &[
            uniform, ro(1), rw(2), rw(3), crate::bindings::texture(4, wgpu::ShaderStages::COMPUTE, false),
        ]);
        let buf_layout = crate::bindings::layout(device, "snap buf", &[uniform, ro(1), ro(2), rw(3), rw(4)]);
        let make_pl = |label, layout: &crate::bindings::Layout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label), bind_group_layouts: &[Some(layout)], immediate_size: 0,
            })
        };
        let (tex_pl, buf_pl) = (make_pl("snap tex", &tex_layout), make_pl("snap buf", &buf_layout));
        let tex_mod = Deferred::wgsl(device, "snap tex shader", format!("{}\n{}", crate::working_color::shader(device), include_str!("snap_tex.wgsl")));
        let rw_mod = Deferred::wgsl(
            device,
            "snap rw shader",
            crate::compose_wgsl(&[crate::selection_clip::addressing_wgsl(), include_str!("snap_rw.wgsl")]),
        );
        let atomic_mod = Deferred::wgsl(device, "snap atomic shader", include_str!("snap_atomic.wgsl"));
        let mut pipes = HashMap::new();
        let mut all = Vec::new();
        for (entries, pl, module) in [
            (TEX_ENTRIES.as_slice(), &tex_pl, &tex_mod),
            (RW_ENTRIES.as_slice(), &buf_pl, &rw_mod),
            (ATOMIC_ENTRIES.as_slice(), &buf_pl, &atomic_mod),
        ] {
            for &entry in entries {
                let p = Deferred::compute(device, entry, pl, module, entry);
                all.push(p.clone());
                pipes.insert(entry, p);
            }
        }
        Self {
            tex_layout, buf_layout,
            dummy_ro: buffer(device, 16, "snap dummy ro"),
            dummy_rw0: buffer(device, 16, "snap dummy rw0"),
            dummy_rw1: buffer(device, 16, "snap dummy rw1"),
            pipes, all,
        }
    }

    pub(super) fn all(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.all }

    pub(super) fn edge_pipes(&self) -> Vec<Deferred<wgpu::ComputePipeline>> {
        TEX_ENTRIES.iter().chain(RW_ENTRIES.iter().filter(|&&e| e != "shrink_previous")).chain(ATOMIC_ENTRIES.iter())
            .map(|entry| self.pipes[entry].clone()).collect()
    }

    pub(super) fn shrink_previous_pipe(&self) -> Deferred<wgpu::ComputePipeline> { self.pipes["shrink_previous"].clone() }

    fn buf_group(&self, device: &PipelineDevice, label: &'static str, params: Params, bufs: [Option<&wgpu::Buffer>; 4]) -> wgpu::BindGroup {
        let uniform = pack_params(device, label, params);
        crate::bindings::group(device, label, &self.buf_layout, [
            uniform.as_entire_binding(),
            bufs[0].unwrap_or(&self.dummy_ro).as_entire_binding(),
            bufs[1].unwrap_or(&self.dummy_ro).as_entire_binding(),
            bufs[2].unwrap_or(&self.dummy_rw0).as_entire_binding(),
            bufs[3].unwrap_or(&self.dummy_rw1).as_entire_binding(),
        ])
    }

    pub(super) fn buf(
        &self, device: &PipelineDevice, encoder: &mut CommandEncoder,
        entry: &'static str, params: Params, bufs: [Option<&wgpu::Buffer>; 4], [x, y]: [u32; 2],
    ) {
        let group = self.buf_group(device, entry, params, bufs);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_pipeline(&self.pipes[entry]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(x, y, 1);
    }

    fn buf_indirect(
        &self, device: &PipelineDevice, encoder: &mut CommandEncoder,
        entry: &'static str, params: Params, bufs: [Option<&wgpu::Buffer>; 4], indirect: &wgpu::Buffer,
    ) {
        let group = self.buf_group(device, entry, params, bufs);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_pipeline(&self.pipes[entry]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups_indirect(indirect, 0);
    }

    fn tex(
        &self, device: &PipelineDevice, encoder: &mut CommandEncoder,
        entry: &'static str, params: Params, bufs: [Option<&wgpu::Buffer>; 3],
        (texture, [x, y]): (&wgpu::TextureView, [u32; 2]),
    ) {
        let uniform = pack_params(device, entry, params);
        let group = crate::bindings::group(device, entry, &self.tex_layout, [
            uniform.as_entire_binding(),
            bufs[0].unwrap_or(&self.dummy_ro).as_entire_binding(),
            bufs[1].unwrap_or(&self.dummy_rw0).as_entire_binding(),
            bufs[2].unwrap_or(&self.dummy_rw1).as_entire_binding(),
            wgpu::BindingResource::TextureView(texture),
        ]);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_pipeline(&self.pipes[entry]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(x, y, 1);
    }
}

fn frame_packet<'a>(frame: &'a artwork::Frame, scope: Option<&'a layer_core::authored::SceneScope>, extent: [u32; 2]) -> FramePacket<'a> {
    let view = frame.scene.view();
    let scoped = match scope { Some(s) => view.with_scope(s), None => view.with_scope(&frame.scope) };
    FramePacket { scene: scoped, ..frame.packet(extent) }
}

pub(super) struct EdgeConfig {
    pub(super) origin: [u32; 2],
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) sw: u32,
    pub(super) sh: u32,
    pub(super) reach: u32,
    pub(super) paged_rgb: bool,
    pub(super) from_coarse: bool,
}

enum EdgeStage {
    BuildBand,
    MapPages(wgpu::Buffer),
    WaitPages(frame_demand::Delivery<Vec<u32>>),
    SampleRgb,
    Init,
    Iterate,
    Done,
}

fn read_u32_delivery(r: &WgpuRasterizer, staging: &wgpu::Buffer) -> frame_demand::Delivery<Vec<u32>> {
    let (tx, rx) = frame_demand::Delivery::channel(r.device.loss());
    crate::raster::map_then(
        &r.device,
        None,
        staging,
        staging.size(),
        |bytes| Ok(bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()),
        move |res| { let _ = tx.send(res); },
    );
    rx
}

fn filter_pages(w: u32, h: u32, flags: &[u32]) -> VecDeque<[u32; 4]> {
    region_pages(w, h)
        .into_iter()
        .enumerate()
        .filter_map(|(i, page)| flags.get(i).is_some_and(|&f| f != 0).then_some(page))
        .collect()
}

pub(super) struct EdgeSolve {
    cfg: EdgeConfig,
    stride: u32,
    plane: u32,
    tiles_w: u32,
    tiles_h: u32,
    max_tiles: u32,
    stage: EdgeStage,
    pass_index: u32,
    pages: VecDeque<[u32; 4]>,
    capture: artwork::Capture,
    pub(super) edge_masks: wgpu::Buffer,
    tile_meta: wgpu::Buffer,
    indirect: wgpu::Buffer,
    pub(super) tile_map: wgpu::Buffer,
    hist_counts: Option<wgpu::Buffer>,
    hist_a: Option<wgpu::Buffer>,
    hist_b: Option<wgpu::Buffer>,
    pub(super) pool_a: Option<wgpu::Buffer>,
    pool_b: Option<wgpu::Buffer>,
    tile_rgb_halo: Option<wgpu::Buffer>,
}

impl EdgeSolve {
    pub(super) fn new(device: &PipelineDevice, cfg: EdgeConfig) -> Self {
        Self::with_pools(device, cfg, None)
    }

    fn with_pools(device: &PipelineDevice, cfg: EdgeConfig, pools: Option<(wgpu::Buffer, wgpu::Buffer)>) -> Self {
        let stride = cfg.w.div_ceil(32);
        let plane = stride * cfg.h;
        let (tiles_w, tiles_h) = (cfg.w.div_ceil(16), cfg.h.div_ceil(16));
        let max_tiles = (tiles_w * tiles_h).clamp(1, MAX_EDGE_TILES);
        let tile_meta = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge tile meta"), size: u64::from(4100 + max_tiles) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let indirect = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge indirect"), size: 16,
            usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let need_a = u64::from(max_tiles) * 1024 * 4;
        let need_b = u64::from(max_tiles) * 1536 * 4;
        let (pool_a, pool_b) = match pools {
            Some((a, b)) if a.size() >= need_a && b.size() >= need_b => (Some(a), Some(b)),
            _ => (None, None),
        };
        Self {
            cfg, stride, plane, tiles_w, tiles_h, max_tiles, stage: EdgeStage::BuildBand, pass_index: 0,
            pages: VecDeque::new(),
            capture: artwork::Capture::default(),
            edge_masks: buffer(device, u64::from(plane) * 12, "snap edge masks"),
            tile_meta, indirect,
            tile_map: buffer(device, u64::from(tiles_w * tiles_h) * 4, "snap edge tile map"),
            hist_counts: Some(buffer(device, 8194 * 4, "snap edge hist counts")),
            hist_a: Some(buffer(device, 8192 * 4, "snap edge hist a")),
            hist_b: Some(buffer(device, 8192 * 4, "snap edge hist b")),
            pool_a, pool_b,
            tile_rgb_halo: None,
        }
    }

    fn take_pools(&mut self) -> Option<(wgpu::Buffer, wgpu::Buffer)> {
        self.pool_a.take().zip(self.pool_b.take())
    }

    fn build_band(
        &self, device: &PipelineDevice, snap: &SnapPipelines,
        encoder: &mut CommandEncoder, chosen: &wgpu::Buffer, painted: &wgpu::Buffer,
    ) {
        let (w, h) = (self.cfg.w, self.cfg.h);
        let p_band = Params { size: [w, h, self.stride, self.plane], aux: [self.cfg.reach, 0, 0, 0], ..Default::default() };
        snap.buf(device, encoder, "edge_mark_band", p_band,
            [Some(chosen), Some(painted), Some(&self.edge_masks), None],
            [self.stride.div_ceil(8), h.div_ceil(8)]);
        let p_ring = Params { size: [w, h, self.stride, self.plane], aux: [self.cfg.reach * COLOR_REACH, 0, 0, 0], ..Default::default() };
        snap.buf(device, encoder, "edge_mark_ring", p_ring,
            [None, None, Some(&self.edge_masks), None],
            [self.stride.div_ceil(8), h.div_ceil(8)]);
        encoder.clear_buffer(self.hist_counts.as_ref().unwrap(), 0, None);
        snap.buf(device, encoder, "edge_mark_tiles",
            Params { size: [w, h, self.stride, self.tiles_w], aux: [self.tiles_h, 0, 0, 0], ..Default::default() },
            [Some(&self.edge_masks), None, Some(&self.tile_map), None],
            [self.tiles_w.div_ceil(8), self.tiles_h.div_ceil(8)]);
        snap.buf(device, encoder, "edge_count_tile_rows",
            Params { size: [self.tiles_w, self.tiles_h, 0, 0], ..Default::default() },
            [Some(&self.tile_map), None, Some(&self.tile_meta), None],
            [self.tiles_h.div_ceil(64), 1]);
        snap.buf(device, encoder, "edge_scan_tile_rows",
            Params { size: [self.tiles_h, self.max_tiles, 0, 0], ..Default::default() },
            [None, None, Some(&self.tile_meta), None], [1, 1]);
        snap.buf(device, encoder, "edge_fill_tile_rows",
            Params { size: [self.tiles_w, self.tiles_h, self.max_tiles, 0], ..Default::default() },
            [None, None, Some(&self.tile_meta), Some(&self.tile_map)],
            [self.tiles_h.div_ceil(64), 1]);
        encoder.copy_buffer_to_buffer(&self.tile_meta, 4096 * 4, &self.indirect, 0, 12);
    }

    fn mark_rgb_pages(
        &self, device: &PipelineDevice, snap: &SnapPipelines,
        encoder: &mut CommandEncoder, rw: u32, rh: u32,
    ) -> wgpu::Buffer {
        let pages_w = rw.div_ceil(PAGE_SIZE);
        let pages_h = rh.div_ceil(PAGE_SIZE);
        let bytes = u64::from(pages_w * pages_h).max(1) * 4;
        let flags_gpu = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge page flags"), size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
        });
        snap.buf(device, encoder, "edge_mark_pages",
            Params { size: [self.cfg.w, self.cfg.h, rw, rh], aux: [self.stride, self.plane, self.tiles_w, self.tiles_h], ..Default::default() },
            [Some(&self.edge_masks), Some(&self.tile_map), Some(&flags_gpu), None],
            [pages_w.div_ceil(8), pages_h.div_ceil(8)]);
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge page flags staging"), size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&flags_gpu, 0, &staging, 0, bytes);
        staging
    }

    pub(super) fn finish_step(&mut self, r: &WgpuRasterizer) {
        if matches!(self.stage, EdgeStage::MapPages(_)) {
            let EdgeStage::MapPages(staging) = std::mem::replace(&mut self.stage, EdgeStage::Done) else { unreachable!() };
            self.stage = EdgeStage::WaitPages(read_u32_delivery(r, &staging));
        }
    }

    fn capture_awaiting(&self) -> Option<frame_demand::Producer> {
        self.capture.awaiting()
    }

    fn waiting_pages(&self) -> bool {
        matches!(self.stage, EdgeStage::WaitPages(_))
    }

    fn pages_ready(&self) -> bool {
        matches!(&self.stage, EdgeStage::WaitPages(rx) if rx.arrived())
    }

    pub(super) fn step(
        &mut self, r: &mut WgpuRasterizer, snap: &SnapPipelines,
        encoder: &mut CommandEncoder, inputs: EdgeInputs<'_>,
    ) -> Result<bool, GpuRasterError> {
        let (w, h) = (self.cfg.w, self.cfg.h);
        match &mut self.stage {
            EdgeStage::BuildBand => {
                self.build_band(&r.device, snap, encoder, inputs.chosen, inputs.painted);
                if self.cfg.paged_rgb {
                    let staging = self.mark_rgb_pages(&r.device, snap, encoder, w, h);
                    self.stage = EdgeStage::MapPages(staging);
                } else {
                    self.stage = EdgeStage::SampleRgb;
                }
                Ok(false)
            }
            EdgeStage::MapPages(_) => Ok(false),
            EdgeStage::WaitPages(rx) => {
                let Some(flags) = rx.take() else { return Ok(false); };
                self.pages = filter_pages(w, h, &flags?);
                self.stage = if self.pages.is_empty() { EdgeStage::Init } else { EdgeStage::SampleRgb };
                Ok(false)
            }
            EdgeStage::SampleRgb => {
                if !self.cfg.paged_rgb {
                    let rgb = inputs.rgb.ok_or(GpuRasterError::InvalidExtent)?;
                    snap.buf(&r.device, encoder, "edge_hist_accum_coarse",
                        Params { size: [w, h, self.stride, self.plane], ..Default::default() },
                        [Some(rgb), Some(&self.edge_masks), self.hist_counts.as_ref(), None],
                        [w.div_ceil(8), h.div_ceil(8)]);
                    self.stage = EdgeStage::Init;
                    return Ok(false);
                }
                r.drain_image_decodes(encoder)?;
                let frame = inputs.frame.ok_or(GpuRasterError::InvalidExtent)?;
                if !self.pages.is_empty() && self.tile_rgb_halo.is_none() {
                    self.tile_rgb_halo = Some(buffer(&r.device, u64::from(self.max_tiles) * 400 * 4, "snap edge tile halo"));
                }
                let mut done_here = 0usize;
                while done_here < FINE_PAGES_PER_CHUNK {
                    let Some(&[tx0, ty0, tw, th]) = self.pages.front() else { break; };
                    let packet = frame_packet(frame, inputs.scope, r.document_extent);
                    let [ox, oy] = self.cfg.origin;
                    let rect = PixelRect::new(ox + tx0, oy + ty0, ox + tx0 + tw, oy + ty0 + th);
                    let tile = match self.capture.region(r, packet, rect, [PAGE_SIZE; 2], encoder) {
                        Ok(tile) => tile,
                        Err(err @ (GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished)) => {
                            return if done_here > 0 { Ok(false) } else { Err(err) };
                        }
                        Err(err) => return Err(err),
                    };
                    self.pages.pop_front();
                    let grid = [tw.div_ceil(8), th.div_ceil(8)];
                    snap.tex(&r.device, encoder, "edge_fine_hist_page",
                        Params { size: [w, h, self.stride, self.plane], aux: [tx0, ty0, tw, th], ..Default::default() },
                        [Some(&self.edge_masks), None, self.hist_counts.as_ref()], (&tile.view, grid));
                    snap.tex(&r.device, encoder, "edge_fine_halo_page",
                        Params { size: [w, h, self.tiles_w, self.tiles_h], aux: [tx0, ty0, tw, th], ..Default::default() },
                        [Some(&self.tile_map), self.tile_rgb_halo.as_ref(), None], (&tile.view, grid));
                    done_here += 1;
                }
                if self.pages.is_empty() {
                    self.capture = artwork::Capture::default();
                    self.stage = EdgeStage::Init;
                }
                Ok(false)
            }
            EdgeStage::Init => {
                let pool_a = self.pool_a.get_or_insert_with(|| buffer(&r.device, u64::from(self.max_tiles) * 1024 * 4, "snap edge pool a"));
                let pool_b = self.pool_b.get_or_insert_with(|| buffer(&r.device, u64::from(self.max_tiles) * 1536 * 4, "snap edge pool b"));
                let (counts, ha, hb) = (self.hist_counts.as_ref().unwrap(), self.hist_a.as_ref().unwrap(), self.hist_b.as_ref().unwrap());
                for (axis, in0, out0) in [(0, None, ha), (1, Some(ha), hb), (2, Some(hb), &self.tile_meta)] {
                    snap.buf(&r.device, encoder, "edge_hist_blur",
                        Params { size: [axis, 0, 0, 0], ..Default::default() },
                        [in0, Some(counts), Some(out0), None], [4096u32.div_ceil(64), 1]);
                }
                let rgb_src = if self.cfg.paged_rgb { self.tile_rgb_halo.as_ref() } else { Some(inputs.rgb.ok_or(GpuRasterError::InvalidExtent)?) };
                snap.buf_indirect(&r.device, encoder, "edge_init_links",
                    Params { size: [w, h, u32::from(self.cfg.paged_rgb), 0], ..Default::default() },
                    [rgb_src, Some(&self.tile_meta), Some(&*pool_a), Some(&*pool_b)], &self.indirect);
                snap.buf_indirect(&r.device, encoder, "edge_init_state",
                    Params { size: [w, h, self.stride, self.plane], aux: [self.cfg.sw, self.cfg.sh, u32::from(self.cfg.from_coarse), 0], ..Default::default() },
                    [Some(inputs.certainty), Some(&self.edge_masks), Some(&*pool_a), Some(&self.tile_meta)], &self.indirect);
                (self.hist_counts, self.hist_a, self.hist_b, self.tile_rgb_halo) = (None, None, None, None);
                self.stage = EdgeStage::Iterate;
                Ok(false)
            }
            EdgeStage::Iterate => {
                let end = (self.pass_index + EDGE_PASSES_PER_CHUNK).min(EDGE_PASSES);
                let group = snap.buf_group(
                    &r.device, "snap edge iterate",
                    Params { size: [w, h, self.tiles_w, 0], ..Default::default() },
                    [Some(&self.tile_meta), Some(&self.tile_map), self.pool_a.as_ref(), self.pool_b.as_ref()],
                );
                for _ in self.pass_index..end {
                    for label in ["edge_dual_step", "edge_primal_step"] {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(label), timestamp_writes: None });
                        pass.set_pipeline(&snap.pipes[label]);
                        pass.set_bind_group(0, &group, &[]);
                        pass.dispatch_workgroups_indirect(&self.indirect, 0);
                    }
                }
                self.pass_index = end;
                if self.pass_index >= EDGE_PASSES {
                    self.stage = EdgeStage::Done;
                    return Ok(true);
                }
                Ok(false)
            }
            EdgeStage::Done => Ok(true),
        }
    }
}

pub(super) struct EdgeInputs<'a> {
    pub(super) chosen: &'a wgpu::Buffer,
    pub(super) painted: &'a wgpu::Buffer,
    pub(super) certainty: &'a wgpu::Buffer,
    pub(super) rgb: Option<&'a wgpu::Buffer>,
    pub(super) frame: Option<&'a Arc<artwork::Frame>>,
    pub(super) scope: Option<&'a layer_core::authored::SceneScope>,
}

pub(crate) fn edge_pipelines(device: &PipelineDevice) -> Vec<Deferred<wgpu::ComputePipeline>> {
    pipelines(device).snap(device).edge_pipes()
}

pub(crate) fn edge_fits([w, h]: [u32; 2], limits: &wgpu::Limits) -> bool {
    if w == 0 || h == 0 || w > 65535 || h > 65535 { return false; }
    let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
    let max_wg = limits.max_compute_workgroups_per_dimension;
    let edge_masks = 12 * u64::from(w.div_ceil(32)) * u64::from(h);
    let settled = 32 + u64::from(w.div_ceil(4)) * u64::from(h) * 4;
    let max_tiles = (u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16))).min(u64::from(MAX_EDGE_TILES));
    let small_accum = if w.max(h) > WORKING_SIDE { let [sw, sh] = small_shape(w, h, WORKING_SIDE); u64::from(sw) * u64::from(sh) * 16 } else { 0 };
    edge_masks <= max_buf && settled <= max_buf && max_tiles * 1536 * 4 <= max_buf && small_accum <= max_buf
        && w <= limits.max_texture_dimension_2d && h <= limits.max_texture_dimension_2d
        && w.div_ceil(4).div_ceil(8) <= max_wg && h.div_ceil(8) <= max_wg
        && w.div_ceil(16).div_ceil(8) <= max_wg && h.div_ceil(16).div_ceil(8) <= max_wg
}

fn edge_settle_peak_bytes([w, h]: [u32; 2], capture_page: u64) -> u64 {
    let settled = 32 + u64::from(w.div_ceil(4)) * u64::from(h) * 4;
    let f_plane = u64::from(w.div_ceil(32)) * u64::from(h) * 4;
    let page_flags = u64::from(w.div_ceil(PAGE_SIZE)) * u64::from(h.div_ceil(PAGE_SIZE)).max(1) * 8;
    let marks_overhead = 192 * 192 * 5;
    if w.max(h) <= WORKING_SIDE {
        u64::from(w) * u64::from(h) * 4
            + f_plane * 3
            + edge_solve_fixed_bytes(w, h)
            + edge_solve_pools_bytes(w, h)
            + (edge_solve_halo_bytes(w, h) + capture_page).max(settled)
            + page_flags
            + marks_overhead
    } else {
        let [sw, sh] = small_shape(w, h, WORKING_SIDE);
        let s_plane = u64::from(sw.div_ceil(32)) * u64::from(sh) * 4;
        let coarse_rgb = u64::from(sw) * u64::from(sh) * 24 + s_plane * 3 + edge_solve_fixed_bytes(sw, sh) + capture_page + page_flags + marks_overhead;
        let coarse_edge = u64::from(sw) * u64::from(sh) * 8 + s_plane * 3 + edge_solve_fixed_bytes(sw, sh) + edge_solve_pools_bytes(sw, sh) + marks_overhead;
        let handoff = u64::from(sw) * u64::from(sh) * 12
            + s_plane * 3
            + f_plane * 3
            + edge_solve_fixed_bytes(sw, sh)
            + edge_solve_fixed_bytes(w, h)
            + edge_solve_pools_bytes(sw, sh)
            + marks_overhead;
        let fine = u64::from(sw) * u64::from(sh) * 4
            + f_plane * 3
            + edge_solve_fixed_bytes(w, h)
            + edge_solve_pools_bytes(w, h)
            + (edge_solve_halo_bytes(w, h) + capture_page).max(settled)
            + page_flags;
        coarse_rgb.max(coarse_edge).max(handoff).max(fine)
    }
}

fn finalize_small_rgb(device: &PipelineDevice, snap: &SnapPipelines, encoder: &mut CommandEncoder, [w, h]: [u32; 2], accum: &wgpu::Buffer, rgb: &wgpu::Buffer) {
    snap.buf(device, encoder, "finalize_small_rgb", Params { size: [w, h, 0, 0], ..Default::default() },
        [Some(accum), None, Some(rgb), None], [w.div_ceil(8), h.div_ceil(8)]);
}

fn region_pages(w: u32, h: u32) -> VecDeque<[u32; 4]> {
    let mut pages = VecDeque::new();
    let mut ty0 = 0u32;
    while ty0 < h {
        let th = (h - ty0).min(PAGE_SIZE);
        let mut tx0 = 0u32;
        while tx0 < w {
            let tw = (w - tx0).min(PAGE_SIZE);
            pages.push_back([tx0, ty0, tw, th]);
            tx0 += tw;
        }
        ty0 += th;
    }
    pages
}

enum AreaSettleStage {
    Final { certainty: wgpu::Buffer, chosen: wgpu::Buffer, painted: wgpu::Buffer, solve: Box<EdgeSolve> },
    CoarseWaitPages {
        small_extent: [u32; 2], _staging: wgpu::Buffer, rx: frame_demand::Delivery<Vec<u32>>,
        small_accum: wgpu::Buffer, small_rgb: wgpu::Buffer,
        cert: wgpu::Buffer, chosen: wgpu::Buffer, painted: wgpu::Buffer, solve: Box<EdgeSolve>,
    },
    CoarseRgb {
        small_extent: [u32; 2], pages: VecDeque<[u32; 4]>, capture: Box<artwork::Capture>,
        small_accum: wgpu::Buffer, small_rgb: wgpu::Buffer,
        cert: wgpu::Buffer, chosen: wgpu::Buffer, painted: wgpu::Buffer, solve: Box<EdgeSolve>,
    },
    CoarseEdge {
        small_extent: [u32; 2], small_rgb: wgpu::Buffer,
        cert: wgpu::Buffer, chosen: wgpu::Buffer, painted: wgpu::Buffer, solve: Box<EdgeSolve>,
    },
    Done,
}

pub(crate) struct AreaSettle {
    region: [u32; 4],
    valid: [u32; 2],
    antialias: bool,
    frame: Arc<artwork::Frame>,
    scope: Option<layer_core::authored::SceneScope>,
    marks_buf: Option<wgpu::Buffer>,
    in_flight: InFlightCounter,
    wait: frame_demand::UnitWait,
    reservation: Arc<layer_core::MemoryReservation>,
    stage: AreaSettleStage,
}

impl AreaSettle {
    pub(crate) fn new(r: &mut WgpuRasterizer, stroke: u64, area: &layer_render::PaintArea, settle: &layer_render::PaintSettle) -> Result<Self, GpuRasterError> {
        let [rx, ry, rw, rh] = area.region;
        if rx.saturating_add(rw) > r.document_extent[0] || ry.saturating_add(rh) > r.document_extent[1] { return Err(GpuRasterError::InvalidExtent); }
        if !edge_fits([rw, rh], &r.device.limits()) { return Err(GpuRasterError::StrokeMemory); }
        let (resolved, frame, scope) = r.resolve_pinned_snap_frame(&settle.source, stroke).ok_or(GpuRasterError::InvalidExtent)?;
        let capture_page = crate::texture_bytes_for(wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 }, 1, wgpu::TextureDimension::D2, r.device.working_format());
        let peak = edge_settle_peak_bytes([rw, rh], capture_page);
        let reservation = Arc::new(
            r.retry_evicting_look(None, |r| r.factory.memory_budget().admit_covered_import(peak))
                .ok_or(GpuRasterError::StrokeMemory)?,
        );
        let (valid, needs_fine) = (area.grid(), rw.max(rh) > WORKING_SIDE);
        let [ew, eh] = if needs_fine { small_shape(rw, rh, WORKING_SIDE) } else { [rw, rh] };
        let (e_stride, e_plane) = (ew.div_ceil(32), ew.div_ceil(32) * eh);
        let cells_bytes: Vec<u8> = area.cells.iter().flat_map(|v| v.to_le_bytes()).collect();
        let cells_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("paint area cells"), contents: &cells_bytes, usage: wgpu::BufferUsages::STORAGE });
        let mut marks_bytes = settle.marks.to_vec();
        marks_bytes.resize(marks_bytes.len().next_multiple_of(4).max(4), 0);
        let marks_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("paint area marks"), contents: &marks_bytes, usage: wgpu::BufferUsages::STORAGE });
        let cert = buffer(&r.device, u64::from(ew) * u64::from(eh) * 4, "paint area cert");
        let chosen = buffer(&r.device, u64::from(e_plane) * 4, "paint area chosen");
        let painted = buffer(&r.device, u64::from(e_plane) * 8, "paint area painted");
        let snap = pipelines(&r.device).snap(&r.device).clone();
        let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paint area settle init") });
        let grid = [e_stride.div_ceil(8), eh.div_ceil(8)];
        snap.buf(&r.device, &mut encoder, "upsample_area",
            Params { size: [valid[0], valid[1], ew, eh], aux: [e_stride, 0, 0, 0], ..Default::default() },
            [Some(&cells_buf), None, Some(&cert), Some(&chosen)], grid);
        snap.buf(&r.device, &mut encoder, "upsample_marks",
            Params { size: [valid[0], valid[1], ew, eh], aux: [e_stride, e_plane, 0, 0], ..Default::default() },
            [Some(&marks_buf), None, Some(&painted), None], grid);
        let in_flight = InFlightCounter::default();
        let (stage, coarse_staging) = if !needs_fine {
            let reach = (f64::from(rw.max(rh)) / 256.0).round_ties_even() as u32 + 1;
            let solve = Box::new(EdgeSolve::new(&r.device, EdgeConfig { origin: [rx, ry], w: rw, h: rh, sw: rw, sh: rh, reach, paged_rgb: true, from_coarse: false }));
            (AreaSettleStage::Final { certainty: cert, chosen, painted, solve }, None)
        } else {
            let small_accum = buffer(&r.device, u64::from(ew) * u64::from(eh) * 16, "paint area small accum");
            let small_rgb = buffer(&r.device, u64::from(ew) * u64::from(eh) * 4, "paint area small rgb");
            let reach = (f64::from(ew.max(eh)) / 256.0).round_ties_even() as u32 + 1;
            let mut solve = Box::new(EdgeSolve::new(&r.device, EdgeConfig { origin: [rx, ry], w: ew, h: eh, sw: ew, sh: eh, reach, paged_rgb: false, from_coarse: false }));
            solve.build_band(&r.device, &snap, &mut encoder, &chosen, &painted);
            solve.stage = EdgeStage::SampleRgb;
            let half = if rw.max(rh) >= 2 * WORKING_SIDE { r.half_page_view(&resolved, stroke, area.region) } else { None };
            if let Some(half) = half {
                pipelines(&r.device).encode(&r.device, &mut encoder, Dispatch {
                    key: PipeKey::PreprocessHalf,
                    params: Params {
                        size: [ew, ew, eh, eh << 16],
                        aux: [rx | (ry << 16), rw | (rh << 16), r.document_extent[0].div_ceil(2) | (r.document_extent[1].div_ceil(2) << 16), 0],
                        ..Default::default()
                    },
                    inputs: [None, None, None],
                    output: &small_accum,
                    texture: Some(&half),
                    groups: [ew.div_ceil(8), eh.div_ceil(8)],
                });
                finalize_small_rgb(&r.device, &snap, &mut encoder, [ew, eh], &small_accum, &small_rgb);
                (AreaSettleStage::CoarseEdge { small_extent: [ew, eh], small_rgb, cert, chosen, painted, solve }, None)
            } else {
                encoder.clear_buffer(&small_accum, 0, None);
                let staging = solve.mark_rgb_pages(&r.device, &snap, &mut encoder, rw, rh);
                (AreaSettleStage::Done, Some((staging, small_accum, small_rgb, cert, chosen, painted, solve)))
            }
        };
        r.uploads.finish(&encoder);
        r.metrics.command_passes += encoder.pass_count();
        encoder.hold(in_flight.acquire());
        encoder.hold(reservation.clone());
        encoder.submit(&r.queue);
        let stage = if let Some((staging, small_accum, small_rgb, cert, chosen, painted, solve)) = coarse_staging {
            let rx = read_u32_delivery(r, &staging);
            AreaSettleStage::CoarseWaitPages { small_extent: [ew, eh], _staging: staging, rx, small_accum, small_rgb, cert, chosen, painted, solve }
        } else {
            stage
        };
        Ok(Self {
            region: area.region, valid, antialias: settle.antialias, frame, scope,
            marks_buf: needs_fine.then_some(marks_buf), in_flight, wait: frame_demand::UnitWait::default(), reservation, stage,
        })
    }

    fn waiting_pages(&self) -> bool {
        match &self.stage {
            AreaSettleStage::CoarseWaitPages { .. } => true,
            AreaSettleStage::Final { solve, .. } => solve.waiting_pages(),
            _ => false,
        }
    }

    fn pages_ready(&self) -> bool {
        match &self.stage {
            AreaSettleStage::CoarseWaitPages { rx, .. } => rx.arrived(),
            AreaSettleStage::Final { solve, .. } => solve.pages_ready(),
            _ => false,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.in_flight.active() || self.waiting_pages()
    }

    #[cfg(test)]
    pub(crate) fn reserved_bytes(&self) -> u64 {
        self.reservation.reserved_bytes()
    }

    #[cfg(test)]
    pub(super) fn live_buffers(&self) -> Vec<wgpu::Buffer> {
        let mut bufs = Vec::new();
        let mut push = |b: &wgpu::Buffer| {
            if !bufs.iter().any(|old| old == b) {
                bufs.push(b.clone());
            }
        };
        let push_solve = |s: &EdgeSolve, push: &mut dyn FnMut(&wgpu::Buffer)| {
            push(&s.edge_masks);
            push(&s.tile_meta);
            push(&s.indirect);
            push(&s.tile_map);
            for b in [&s.hist_counts, &s.hist_a, &s.hist_b, &s.tile_rgb_halo, &s.pool_a, &s.pool_b].into_iter().flatten() {
                push(b);
            }
            if let EdgeStage::MapPages(staging) = &s.stage {
                push(staging);
            }
        };
        if let Some(m) = &self.marks_buf {
            push(m);
        }
        match &self.stage {
            AreaSettleStage::Final { certainty, chosen, painted, solve } => {
                for b in [certainty, chosen, painted] { push(b); }
                push_solve(solve, &mut push);
            }
            AreaSettleStage::CoarseWaitPages { _staging, small_accum, small_rgb, cert, chosen, painted, solve, .. } => {
                for b in [_staging, small_accum, small_rgb, cert, chosen, painted] { push(b); }
                push_solve(solve, &mut push);
            }
            AreaSettleStage::CoarseRgb { small_accum, small_rgb, cert, chosen, painted, solve, .. } => {
                for b in [small_accum, small_rgb, cert, chosen, painted] { push(b); }
                push_solve(solve, &mut push);
            }
            AreaSettleStage::CoarseEdge { small_rgb, cert, chosen, painted, solve, .. } => {
                for b in [small_rgb, cert, chosen, painted] { push(b); }
                push_solve(solve, &mut push);
            }
            AreaSettleStage::Done => {}
        }
        bufs
    }

    #[cfg(test)]
    pub(super) fn uses_capture_page(&self) -> bool {
        matches!(&self.stage, AreaSettleStage::CoarseRgb { .. })
            || matches!(&self.stage, AreaSettleStage::Final { solve, .. } if matches!(solve.stage, EdgeStage::SampleRgb))
    }

    #[cfg(test)]
    pub(crate) fn on_last_final_chunk(&self) -> bool {
        matches!(&self.stage, AreaSettleStage::Final { solve, .. } if matches!(solve.stage, EdgeStage::Iterate) && solve.pass_index + EDGE_PASSES_PER_CHUNK >= EDGE_PASSES)
    }

    pub(crate) fn demand(&self, r: &WgpuRasterizer) -> frame_demand::Outstanding {
        if self.waiting_pages() {
            return r.gpu_wait_demand(|| !self.pages_ready());
        }
        if !matches!(self.wait, frame_demand::UnitWait::Ready(_)) {
            return self.wait.demand(r).unwrap_or(frame_demand::Outstanding::Runnable);
        }
        r.gpu_wait_demand(|| self.in_flight.saturated())
    }

    fn capture_wait(
        r: &WgpuRasterizer,
        err: GpuRasterError,
        awaiting: Option<frame_demand::Producer>,
        allowance: frame_demand::Allowance,
        progressed: bool,
    ) -> Result<frame_demand::UnitWait, GpuRasterError> {
        match err {
            GpuRasterError::Waiting(waiting) => {
                let attempt = if progressed { frame_demand::Allowance::Fresh } else { allowance };
                match frame_demand::UnitWait::parked(waiting.need().clone(), attempt) {
                    frame_demand::UnitWait::Parked(_) => Err(GpuRasterError::StrokeMemory),
                    wait => Ok(wait),
                }
            }
            GpuRasterError::CaptureBudget { .. } => Err(GpuRasterError::StrokeMemory),
            GpuRasterError::NotReady | GpuRasterError::NotPublished => {
                Ok(frame_demand::UnitWait::input(awaiting.unwrap_or_else(|| frame_demand::Producer::decode(r))))
            }
            err => Err(err),
        }
    }

    fn submit(&self, r: &mut WgpuRasterizer, encoder: CommandEncoder) {
        if !encoder.has_work() { return; }
        r.uploads.finish(&encoder);
        r.metrics.command_passes += encoder.pass_count();
        encoder.hold(self.in_flight.acquire());
        encoder.hold(self.reservation.clone());
        encoder.submit(&r.queue);
    }

    fn extract_settled(&self, r: &mut WgpuRasterizer, snap: &SnapPipelines, mut encoder: CommandEncoder, solve: &EdgeSolve, chosen: &wgpu::Buffer) -> wgpu::Buffer {
        let [rx, ry, rw, rh] = self.region;
        let (stride, stride4) = (rw.div_ceil(32), rw.div_ceil(4));
        let plane = stride * rh;
        encoder.copy_buffer_to_buffer(chosen, 0, &solve.edge_masks, u64::from(plane) * 8, u64::from(plane) * 4);
        let settled = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("settled paint area"), size: 32 + u64::from(stride4) * u64::from(rh) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let header: Vec<u8> = [rx, ry, rw, rh, 0, 2, 0, 0].into_iter().flat_map(u32::to_ne_bytes).collect();
        let header_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("settled paint area header"), contents: &header, usage: wgpu::BufferUsages::COPY_SRC,
        });
        encoder.copy_buffer_to_buffer(&header_buf, 0, &settled, 0, 32);
        snap.buf(&r.device, &mut encoder, "edge_extract_coverage",
            Params { size: [rw, rh, solve.tiles_w, stride], aux: [plane, stride4, u32::from(self.antialias), 0], ..Default::default() },
            [Some(&solve.tile_map), solve.pool_a.as_ref(), Some(&solve.edge_masks), Some(&settled)],
            [stride4.div_ceil(8), rh.div_ceil(8)]);
        self.submit(r, encoder);
        settled
    }

    pub(crate) fn step(&mut self, r: &mut WgpuRasterizer) -> Result<Option<(wgpu::Buffer, Arc<layer_core::MemoryReservation>)>, GpuRasterError> {
        let Some(allowance) = self.wait.eligible(r) else { return Ok(None); };
        if !self.waiting_pages() && self.in_flight.saturated() { return Ok(None); }
        self.wait = frame_demand::UnitWait::default();
        let snap = pipelines(&r.device).snap(&r.device).clone();
        let [rx, ry, rw, rh] = self.region;
        match std::mem::replace(&mut self.stage, AreaSettleStage::Done) {
            AreaSettleStage::Final { certainty, chosen, painted, mut solve } => {
                let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paint area final edge") });
                match solve.step(r, &snap, &mut encoder, EdgeInputs { chosen: &chosen, painted: &painted, certainty: &certainty, rgb: None, frame: Some(&self.frame), scope: self.scope.as_ref() }) {
                    Ok(true) => Ok(Some((self.extract_settled(r, &snap, encoder, &solve, &chosen), self.reservation.clone()))),
                    Ok(false) => {
                        self.submit(r, encoder);
                        solve.finish_step(r);
                        self.stage = AreaSettleStage::Final { certainty, chosen, painted, solve };
                        Ok(None)
                    }
                    Err(err) => {
                        let wait = Self::capture_wait(r, err, solve.capture_awaiting(), allowance, false)?;
                        self.submit(r, encoder);
                        self.wait = wait;
                        self.stage = AreaSettleStage::Final { certainty, chosen, painted, solve };
                        Ok(None)
                    }
                }
            }
            AreaSettleStage::CoarseWaitPages { small_extent: [sw, sh], _staging, rx, small_accum, small_rgb, cert, chosen, painted, solve } => {
                let Some(flags) = rx.take() else {
                    self.stage = AreaSettleStage::CoarseWaitPages { small_extent: [sw, sh], _staging, rx, small_accum, small_rgb, cert, chosen, painted, solve };
                    return Ok(None);
                };
                let pages = filter_pages(rw, rh, &flags?);
                if pages.is_empty() {
                    let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paint area coarse rgb empty") });
                    encoder.clear_buffer(&small_rgb, 0, None);
                    self.submit(r, encoder);
                    self.stage = AreaSettleStage::CoarseEdge { small_extent: [sw, sh], small_rgb, cert, chosen, painted, solve };
                } else {
                    self.stage = AreaSettleStage::CoarseRgb { small_extent: [sw, sh], pages, capture: Box::default(), small_accum, small_rgb, cert, chosen, painted, solve };
                }
                Ok(None)
            }
            AreaSettleStage::CoarseRgb { small_extent: [sw, sh], mut pages, mut capture, small_accum, small_rgb, cert, chosen, painted, solve } => {
                let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paint area coarse rgb") });
                r.drain_image_decodes(&mut encoder)?;
                let mut done_here = 0usize;
                while done_here < FINE_PAGES_PER_CHUNK {
                    let Some(&[tx0, ty0, tw, th]) = pages.front() else { break; };
                    let packet = frame_packet(&self.frame, self.scope.as_ref(), r.document_extent);
                    let rect = PixelRect::new(rx + tx0, ry + ty0, rx + tx0 + tw, ry + ty0 + th);
                    let tile = match capture.region(r, packet, rect, [PAGE_SIZE; 2], &mut encoder) {
                        Ok(tile) => tile,
                        Err(err) => {
                            let wait = Self::capture_wait(r, err, capture.awaiting(), allowance, done_here > 0)?;
                            self.submit(r, encoder);
                            self.wait = wait;
                            self.stage = AreaSettleStage::CoarseRgb { small_extent: [sw, sh], pages, capture, small_accum, small_rgb, cert, chosen, painted, solve };
                            return Ok(None);
                        }
                    };
                    pages.pop_front();
                    let (sdx0, sdx1) = reading::preprocess_dst_range(tx0, tw, rw, sw, false);
                    let (sdy0, sdy1) = reading::preprocess_dst_range(ty0, th, rh, sh, false);
                    if sdx1 > sdx0 && sdy1 > sdy0 {
                        snap.tex(&r.device, &mut encoder, "accum_small_rgb",
                            Params { size: [sw, sh, rw, rh], aux: [tx0 | (ty0 << 16), tw | (th << 16), sdx0 | (sdy0 << 16), 0], ..Default::default() },
                            [None, Some(&small_accum), None], (&tile.view, [(sdx1 - sdx0).div_ceil(8), (sdy1 - sdy0).div_ceil(8)]));
                    }
                    done_here += 1;
                }
                if pages.is_empty() {
                    finalize_small_rgb(&r.device, &snap, &mut encoder, [sw, sh], &small_accum, &small_rgb);
                    self.submit(r, encoder);
                    self.stage = AreaSettleStage::CoarseEdge { small_extent: [sw, sh], small_rgb, cert, chosen, painted, solve };
                } else {
                    self.submit(r, encoder);
                    self.stage = AreaSettleStage::CoarseRgb { small_extent: [sw, sh], pages, capture, small_accum, small_rgb, cert, chosen, painted, solve };
                }
                Ok(None)
            }
            AreaSettleStage::CoarseEdge { small_extent: [sw, sh], small_rgb, cert, chosen, painted, mut solve } => {
                let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paint area coarse edge") });
                if !solve.step(r, &snap, &mut encoder, EdgeInputs { chosen: &chosen, painted: &painted, certainty: &cert, rgb: Some(&small_rgb), frame: None, scope: None })? {
                    self.submit(r, encoder);
                    self.stage = AreaSettleStage::CoarseEdge { small_extent: [sw, sh], small_rgb, cert, chosen, painted, solve };
                    return Ok(None);
                }
                let (s_stride, full_stride) = (sw.div_ceil(32), rw.div_ceil(32));
                let (s_plane, full_plane) = (s_stride * sh, full_stride * rh);
                let coarse_line = buffer(&r.device, u64::from(sw) * u64::from(sh) * 4, "paint area coarse line");
                let fine_chosen = buffer(&r.device, u64::from(full_plane) * 4, "paint area fine chosen");
                let fine_painted = buffer(&r.device, u64::from(full_plane) * 8, "paint area fine painted");
                let marks_buf = self.marks_buf.take().ok_or(GpuRasterError::InvalidExtent)?;
                snap.buf(&r.device, &mut encoder, "edge_extract_coarse",
                    Params { size: [sw, sh, solve.tiles_w, s_stride], aux: [s_plane, 0, 0, 0], ..Default::default() },
                    [Some(&solve.tile_map), solve.pool_a.as_ref(), Some(&coarse_line), Some(&solve.edge_masks)],
                    [sw.div_ceil(8), sh.div_ceil(8)]);
                let fine_grid = [full_stride.div_ceil(8), rh.div_ceil(8)];
                snap.buf(&r.device, &mut encoder, "upsample_line_chosen",
                    Params { size: [sw, sh, rw, rh], aux: [full_stride, 0, 0, 0], ..Default::default() },
                    [Some(&coarse_line), None, Some(&fine_chosen), None], fine_grid);
                snap.buf(&r.device, &mut encoder, "upsample_marks",
                    Params { size: [self.valid[0], self.valid[1], rw, rh], aux: [full_stride, full_plane, 0, 0], ..Default::default() },
                    [Some(&marks_buf), None, Some(&fine_painted), None], fine_grid);
                self.submit(r, encoder);
                let pools = solve.take_pools();
                drop((solve, small_rgb, cert, chosen, painted, marks_buf));
                let reach = (1.5 * f64::from(rw.max(rh)) / f64::from(WORKING_SIDE)).round_ties_even().max(1.0) as u32;
                let fine_solve = Box::new(EdgeSolve::with_pools(&r.device, EdgeConfig { origin: [rx, ry], w: rw, h: rh, sw, sh, reach, paged_rgb: true, from_coarse: true }, pools));
                self.stage = AreaSettleStage::Final { certainty: coarse_line, chosen: fine_chosen, painted: fine_painted, solve: fine_solve };
                Ok(None)
            }
            AreaSettleStage::Done => Err(GpuRasterError::InvalidExtent),
        }
    }
}
