use super::answer::{AnswerJob, AnswerStep, DecodeRequest, PreviousMask, PromptPoint, answer_working_bytes, build_answer_steps};
use super::reading::{self, ReadingSizes, ReadingStatus};
use super::steps::{MAX_IN_FLIGHT, pipelines};
use super::weights::{S4, Weights, small_shape};
use crate::{
    FramePacket, GpuRasterError, PAGE_SIZE, PipelineDevice, PixelRect, WgpuRasterizer,
    analysis_compute::{Params, buffer},
    artwork, compile, deferred::Deferred, flood, frame_demand,
    region_requests::RegionRequests,
    selection_refine::{self, SelectionRefiner, Stage},
    startup,
    submission::CommandEncoder,
};
use layer_render::SnapSelectionRequest;
use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use wgpu::util::DeviceExt;

const WORKING_SIDE: u32 = 1024;
const EDGE_PASSES: u32 = 80;
const EDGE_PASSES_PER_CHUNK: u32 = 10;
const FINE_PAGES_PER_CHUNK: usize = 4;
const MAX_EDGE_TILES: u32 = 4096;
const COLOR_REACH: u32 = 4;
const WEIGHTS_DEFAULT_BYTES: u64 = 5 << 20;

const TEX_ENTRIES: [&str; 4] = [
    "copy_small_rgb",
    "accum_small_rgb",
    "edge_fine_hist_page",
    "edge_fine_halo_page",
];
const RW_ENTRIES: [&str; 24] = [
    "finalize_small_rgb",
    "apply_stroke_bits",
    "pack_selection_bits",
    "shrink_marks",
    "shrink_previous",
    "pick_best_guess",
    "upsample_guess",
    "upsample_line_chosen",
    "shrink_painted_coarse",
    "edge_mark_band",
    "edge_mark_ring",
    "edge_mark_tiles",
    "edge_count_tile_rows",
    "edge_scan_tile_rows",
    "edge_fill_tile_rows",
    "edge_hist_blur",
    "edge_init_links",
    "edge_init_state",
    "edge_dual_step",
    "edge_primal_step",
    "edge_extract_coarse",
    "edge_extract_wanted",
    "build_touching_inputs",
    "soft_change",
];
const ATOMIC_ENTRIES: [&str; 1] = ["edge_hist_accum_coarse"];

pub(crate) fn snap_fits(extent: [u32; 2], limits: &wgpu::Limits) -> bool {
    let [w, h] = extent;
    if w == 0 || h == 0 || w > 65535 || h > 65535 {
        return false;
    }
    let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
    let max_wg = limits.max_compute_workgroups_per_dimension;
    let stride = u64::from(w.div_ceil(32));
    let edge_masks = 3 * stride * u64::from(h) * 4;
    let soft_bytes = (32 + u64::from(w.div_ceil(4)) * u64::from(h) * 4 + 32).next_multiple_of(16);
    let max_tiles = (u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16))).min(u64::from(MAX_EDGE_TILES));
    let pool_b = max_tiles * 1536 * 4;
    let [sw, sh] = if w.max(h) > WORKING_SIDE { small_shape(w, h, WORKING_SIDE) } else { [w, h] };
    let small_accum = u64::from(sw) * u64::from(sh) * 16;
    edge_masks <= max_buf
        && soft_bytes <= max_buf
        && pool_b <= max_buf
        && small_accum <= max_buf
        && w <= limits.max_texture_dimension_2d
        && h <= limits.max_texture_dimension_2d
        && h <= max_wg
        && w.div_ceil(4).div_ceil(8) <= max_wg
        && h.div_ceil(8) <= max_wg
        && w.div_ceil(16).div_ceil(8) <= max_wg
        && h.div_ceil(16).div_ceil(8) <= max_wg
}

fn edge_solve_peak_bytes(ew: u32, eh: u32, is_fine: bool) -> u64 {
    let plane = u64::from(ew.div_ceil(32)) * u64::from(eh);
    let tiles_w = u64::from(ew.div_ceil(16));
    let tiles_h = u64::from(eh.div_ceil(16));
    let max_tiles = (tiles_w * tiles_h).clamp(1, u64::from(MAX_EDGE_TILES));
    let capture_page = if is_fine { u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 8 } else { 0 };
    plane * 3 * 4
        + (4100 + max_tiles) * 4
        + 16
        + tiles_w * tiles_h * 4
        + (8194 + 8192 + 8192) * 4
        + max_tiles * 1024 * 4
        + max_tiles * 1536 * 4
        + if is_fine { max_tiles * 400 * 4 } else { 0 }
        + capture_page
}

pub(crate) fn snap_working_bytes(
    extent: [u32; 2],
    limits: &wgpu::Limits,
    eb: u64,
    weights_bytes: Option<u64>,
) -> u64 {
    let [w, h] = extent;
    let needs_fine = w.max(h) > WORKING_SIDE;
    let [sw, sh] = if needs_fine { small_shape(w, h, WORKING_SIDE) } else { [w, h] };
    let reading_sizes = ReadingSizes::for_elem(eb);
    let small_rgb = u64::from(sw) * u64::from(sh) * 4;
    let small_accum = if needs_fine { u64::from(sw) * u64::from(sh) * 16 } else { 0 };
    let capture_page = u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 8;
    let reading_retained = reading_sizes.retained() + small_rgb;
    let reading_peak = reading_sizes.a + reading_sizes.b + reading_sizes.x * 2 + small_accum + reading_retained + capture_page;

    let plane_bytes = u64::from(w.div_ceil(32)) * u64::from(h) * 4;
    let s_plane_bytes = u64::from(sw.div_ceil(32)) * u64::from(sh) * 4;
    let prev_buf = (32 + u64::from(w.div_ceil(4)) * u64::from(h) * 4 + 32).next_multiple_of(16);
    let marks_f32 = u64::from(S4 * S4) * 2 * 4;
    let prev_hint = u64::from(S4 * S4) * 4;

    let answer_stage = reading_retained
        + answer_working_bytes(eb, 25)
        + plane_bytes * 4
        + marks_f32
        + prev_hint
        + prev_buf;
    let coarse_stage = reading_retained
        + plane_bytes * 4
        + prev_buf
        + u64::from(sw) * u64::from(sh) * 4
        + s_plane_bytes
        + if needs_fine { s_plane_bytes * 2 } else { 0 }
        + edge_solve_peak_bytes(sw, sh, false);
    let fine_stage = if needs_fine {
        reading_retained
            + plane_bytes * 4
            + prev_buf
            + u64::from(sw) * u64::from(sh) * 4
            + plane_bytes
            + edge_solve_peak_bytes(w, h, true)
    } else {
        0
    };
    let labels = flood::labels_bytes(extent, limits).unwrap_or(0);
    let fixed_small_storage = 128;
    let touch_stage = reading_retained + plane_bytes * 3 + prev_buf * 2;
    weights_bytes.unwrap_or(WEIGHTS_DEFAULT_BYTES)
        + labels
        + fixed_small_storage
        + reading_peak.max(answer_stage).max(coarse_stage).max(fine_stage).max(touch_stage)
}

fn pack_params(device: &PipelineDevice, label: &'static str, params: Params) -> wgpu::Buffer {
    let mut packed = [0u8; 64];
    packed[..16].copy_from_slice(params.size.map(u32::to_ne_bytes).as_flattened());
    packed[16..32].copy_from_slice(params.aux.map(u32::to_ne_bytes).as_flattened());
    packed[32..48].copy_from_slice(params.values.map(f32::to_ne_bytes).as_flattened());
    packed[48..].copy_from_slice(params.weights.map(f32::to_ne_bytes).as_flattened());
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &packed,
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

pub(super) enum DispatchGrid<'a> {
    Direct([u32; 2]),
    Indirect(&'a wgpu::Buffer),
}

pub(super) struct Dispatch<'a> {
    pub(super) entry: &'static str,
    pub(super) params: Params,
    pub(super) in0: Option<&'a wgpu::Buffer>,
    pub(super) in1: Option<&'a wgpu::Buffer>,
    pub(super) out0: Option<&'a wgpu::Buffer>,
    pub(super) out1: Option<&'a wgpu::Buffer>,
    pub(super) texture: Option<&'a wgpu::TextureView>,
    pub(super) grid: DispatchGrid<'a>,
}

pub(super) struct SnapPipelines {
    tex_layout: crate::bindings::Layout,
    buf_layout: crate::bindings::Layout,
    dummy_ro: wgpu::Buffer,
    dummy_rw0: wgpu::Buffer,
    dummy_rw1: wgpu::Buffer,
    pipes: HashMap<&'static str, crate::deferred::Deferred<wgpu::ComputePipeline>>,
    all: Vec<crate::deferred::Deferred<wgpu::ComputePipeline>>,
}

impl SnapPipelines {
    pub(super) fn new(device: &PipelineDevice) -> Self {
        let uniform = crate::bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, false, None);
        let ro = |b| crate::bindings::buffer(b, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None);
        let rw = |b| crate::bindings::buffer(b, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: false }, false, None);

        let tex_layout = crate::bindings::layout(device, "snap tex", &[
            uniform, ro(1), rw(2), rw(3),
            crate::bindings::texture(4, wgpu::ShaderStages::COMPUTE, false),
        ]);
        let buf_layout = crate::bindings::layout(device, "snap buf", &[uniform, ro(1), ro(2), rw(3), rw(4)]);

        let make_pl = |label, layout: &crate::bindings::Layout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            })
        };
        let tex_pl = make_pl("snap tex", &tex_layout);
        let buf_pl = make_pl("snap buf", &buf_layout);

        let tex_mod = crate::deferred::Deferred::wgsl(
            device,
            "snap tex shader",
            format!("{}\n{}", crate::working_color::shader(device), include_str!("snap_tex.wgsl")),
        );
        let rw_mod = crate::deferred::Deferred::wgsl(device, "snap rw shader", include_str!("snap_rw.wgsl"));
        let atomic_mod = crate::deferred::Deferred::wgsl(device, "snap atomic shader", include_str!("snap_atomic.wgsl"));

        let mut pipes = HashMap::new();
        let mut all = Vec::new();
        for (entries, pl, module) in [
            (TEX_ENTRIES.as_slice(), &tex_pl, &tex_mod),
            (RW_ENTRIES.as_slice(), &buf_pl, &rw_mod),
            (ATOMIC_ENTRIES.as_slice(), &buf_pl, &atomic_mod),
        ] {
            for &entry in entries {
                let p = crate::deferred::Deferred::compute(device, entry, pl, module, entry);
                all.push(p.clone());
                pipes.insert(entry, p);
            }
        }
        Self {
            tex_layout,
            buf_layout,
            dummy_ro: buffer(device, 16, "snap dummy ro"),
            dummy_rw0: buffer(device, 16, "snap dummy rw0"),
            dummy_rw1: buffer(device, 16, "snap dummy rw1"),
            pipes,
            all,
        }
    }

    pub(super) fn all(&self) -> &[crate::deferred::Deferred<wgpu::ComputePipeline>] {
        &self.all
    }

    pub(super) fn small_rgb_pipes(&self) -> [crate::deferred::Deferred<wgpu::ComputePipeline>; 3] {
        [
            self.pipes["copy_small_rgb"].clone(),
            self.pipes["accum_small_rgb"].clone(),
            self.pipes["finalize_small_rgb"].clone(),
        ]
    }

    pub(super) fn dispatch(&self, device: &PipelineDevice, encoder: &mut CommandEncoder, call: Dispatch<'_>) {
        let uniform = pack_params(device, call.entry, call.params);
        let group = if let Some(texture) = call.texture {
            crate::bindings::group(device, call.entry, &self.tex_layout, [
                uniform.as_entire_binding(),
                call.in0.unwrap_or(&self.dummy_ro).as_entire_binding(),
                call.out0.unwrap_or(&self.dummy_rw0).as_entire_binding(),
                call.out1.unwrap_or(&self.dummy_rw1).as_entire_binding(),
                wgpu::BindingResource::TextureView(texture),
            ])
        } else {
            crate::bindings::group(device, call.entry, &self.buf_layout, [
                uniform.as_entire_binding(),
                call.in0.unwrap_or(&self.dummy_ro).as_entire_binding(),
                call.in1.unwrap_or(&self.dummy_ro).as_entire_binding(),
                call.out0.unwrap_or(&self.dummy_rw0).as_entire_binding(),
                call.out1.unwrap_or(&self.dummy_rw1).as_entire_binding(),
            ])
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(call.entry), timestamp_writes: None });
        pass.set_pipeline(&self.pipes[call.entry]);
        pass.set_bind_group(0, &group, &[]);
        match call.grid {
            DispatchGrid::Direct([x, y]) => pass.dispatch_workgroups(x, y, 1),
            DispatchGrid::Indirect(ind) => pass.dispatch_workgroups_indirect(ind, 0),
        }
    }

    fn buf_group(
        &self,
        device: &PipelineDevice,
        label: &'static str,
        params: Params,
        bufs: [Option<&wgpu::Buffer>; 4],
    ) -> wgpu::BindGroup {
        let uniform = pack_params(device, label, params);
        crate::bindings::group(device, label, &self.buf_layout, [
            uniform.as_entire_binding(),
            bufs[0].unwrap_or(&self.dummy_ro).as_entire_binding(),
            bufs[1].unwrap_or(&self.dummy_ro).as_entire_binding(),
            bufs[2].unwrap_or(&self.dummy_rw0).as_entire_binding(),
            bufs[3].unwrap_or(&self.dummy_rw1).as_entire_binding(),
        ])
    }
}

pub(super) struct EdgeConfig {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) sw: u32,
    pub(super) sh: u32,
    pub(super) reach: u32,
    pub(super) is_fine: bool,
}

enum EdgeStage {
    BuildBand,
    SampleRgb,
    Init,
    Iterate,
    Done,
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
    pub(super) pool_a: wgpu::Buffer,
    pool_b: wgpu::Buffer,
    tile_rgb_halo: Option<wgpu::Buffer>,
}

impl EdgeSolve {
    pub(super) fn new(device: &PipelineDevice, cfg: EdgeConfig) -> Self {
        let stride = cfg.w.div_ceil(32);
        let plane = stride * cfg.h;
        let tiles_w = cfg.w.div_ceil(16);
        let tiles_h = cfg.h.div_ceil(16);
        let max_tiles = (tiles_w * tiles_h).clamp(1, MAX_EDGE_TILES);
        let mut pages = VecDeque::new();
        if cfg.is_fine {
            let mut ty0 = 0u32;
            while ty0 < cfg.h {
                let th = (cfg.h - ty0).min(PAGE_SIZE);
                let mut tx0 = 0u32;
                while tx0 < cfg.w {
                    let tw = (cfg.w - tx0).min(PAGE_SIZE);
                    pages.push_back([tx0, ty0, tw, th]);
                    tx0 += tw;
                }
                ty0 += th;
            }
        }
        let tile_meta = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge tile meta"),
            size: u64::from(4100 + max_tiles) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indirect = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap edge indirect"),
            size: 16,
            usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tile_rgb_halo = cfg.is_fine.then(|| buffer(device, u64::from(max_tiles) * 400 * 4, "snap edge tile halo"));
        Self {
            cfg,
            stride,
            plane,
            tiles_w,
            tiles_h,
            max_tiles,
            stage: EdgeStage::BuildBand,
            pass_index: 0,
            pages,
            capture: artwork::Capture::default(),
            edge_masks: buffer(device, u64::from(plane) * 3 * 4, "snap edge masks"),
            tile_meta,
            indirect,
            tile_map: buffer(device, u64::from(tiles_w * tiles_h) * 4, "snap edge tile map"),
            hist_counts: Some(buffer(device, 8194 * 4, "snap edge hist counts")),
            hist_a: Some(buffer(device, 8192 * 4, "snap edge hist a")),
            hist_b: Some(buffer(device, 8192 * 4, "snap edge hist b")),
            pool_a: buffer(device, u64::from(max_tiles) * 1024 * 4, "snap edge pool a"),
            pool_b: buffer(device, u64::from(max_tiles) * 1536 * 4, "snap edge pool b"),
            tile_rgb_halo,
        }
    }

    fn storage_bytes(&self) -> u64 {
        self.edge_masks.size()
            + self.tile_meta.size()
            + self.indirect.size()
            + self.tile_map.size()
            + self.hist_counts.as_ref().map_or(0, wgpu::Buffer::size)
            + self.hist_a.as_ref().map_or(0, wgpu::Buffer::size)
            + self.hist_b.as_ref().map_or(0, wgpu::Buffer::size)
            + self.pool_a.size()
            + self.pool_b.size()
            + self.tile_rgb_halo.as_ref().map_or(0, wgpu::Buffer::size)
            + self.capture.storage_bytes()
    }

    pub(super) fn step(
        &mut self,
        r: &mut WgpuRasterizer,
        snap: &SnapPipelines,
        encoder: &mut CommandEncoder,
        inputs: EdgeInputs<'_>,
    ) -> Result<bool, GpuRasterError> {
        match self.stage {
            EdgeStage::BuildBand => {
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_mark_band",
                    params: Params {
                        size: [self.cfg.w, self.cfg.h, self.stride, self.plane],
                        aux: [self.cfg.reach, 0, 0, 0],
                        ..Default::default()
                    },
                    in0: Some(inputs.chosen),
                    in1: Some(inputs.painted),
                    out0: Some(&self.edge_masks),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([self.stride.div_ceil(8), self.cfg.h.div_ceil(8)]),
                });
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_mark_ring",
                    params: Params {
                        size: [self.cfg.w, self.cfg.h, self.stride, self.plane],
                        aux: [self.cfg.reach * COLOR_REACH, 0, 0, 0],
                        ..Default::default()
                    },
                    in0: None,
                    in1: None,
                    out0: Some(&self.edge_masks),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([self.stride.div_ceil(8), self.cfg.h.div_ceil(8)]),
                });
                encoder.clear_buffer(self.hist_counts.as_ref().unwrap(), 0, None);
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_mark_tiles",
                    params: Params {
                        size: [self.cfg.w, self.cfg.h, self.stride, self.tiles_w],
                        aux: [self.tiles_h, 0, 0, 0],
                        ..Default::default()
                    },
                    in0: Some(&self.edge_masks),
                    in1: None,
                    out0: Some(&self.tile_map),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([self.tiles_w.div_ceil(8), self.tiles_h.div_ceil(8)]),
                });
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_count_tile_rows",
                    params: Params { size: [self.tiles_w, self.tiles_h, 0, 0], ..Default::default() },
                    in0: Some(&self.tile_map),
                    in1: None,
                    out0: Some(&self.tile_meta),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([self.tiles_h.div_ceil(64), 1]),
                });
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_scan_tile_rows",
                    params: Params { size: [self.tiles_h, self.max_tiles, 0, 0], ..Default::default() },
                    in0: None,
                    in1: None,
                    out0: Some(&self.tile_meta),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([1, 1]),
                });
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_fill_tile_rows",
                    params: Params { size: [self.tiles_w, self.tiles_h, self.max_tiles, 0], ..Default::default() },
                    in0: None,
                    in1: None,
                    out0: Some(&self.tile_meta),
                    out1: Some(&self.tile_map),
                    texture: None,
                    grid: DispatchGrid::Direct([self.tiles_h.div_ceil(64), 1]),
                });
                encoder.copy_buffer_to_buffer(&self.tile_meta, 4096 * 4, &self.indirect, 0, 12);
                self.stage = EdgeStage::SampleRgb;
                Ok(false)
            }
            EdgeStage::SampleRgb => {
                if !self.cfg.is_fine {
                    let rgb = inputs.rgb.ok_or(GpuRasterError::InvalidExtent)?;
                    snap.dispatch(&r.device, encoder, Dispatch {
                        entry: "edge_hist_accum_coarse",
                        params: Params {
                            size: [self.cfg.w, self.cfg.h, self.stride, self.plane],
                            ..Default::default()
                        },
                        in0: Some(rgb),
                        in1: Some(&self.edge_masks),
                        out0: self.hist_counts.as_ref(),
                        out1: None,
                        texture: None,
                        grid: DispatchGrid::Direct([self.cfg.w.div_ceil(8), self.cfg.h.div_ceil(8)]),
                    });
                    self.stage = EdgeStage::Init;
                    return Ok(false);
                }
                r.drain_image_decodes(encoder)?;
                let frame = inputs.frame.ok_or(GpuRasterError::InvalidExtent)?;
                let mut done_here = 0usize;
                while done_here < FINE_PAGES_PER_CHUNK {
                    let Some(&[tx0, ty0, tw, th]) = self.pages.front() else {
                        break;
                    };
                    let view = frame.scene.view();
                    let scoped = match inputs.scope {
                        Some(scope) => view.with_scope(scope),
                        None => view.with_scope(&frame.scope),
                    };
                    let packet = FramePacket { scene: scoped, ..frame.packet([self.cfg.w, self.cfg.h]) };
                    let rect = PixelRect::new(tx0, ty0, tx0 + tw, ty0 + th);
                    let tile = match self.capture.region(r, packet, rect, [PAGE_SIZE; 2], encoder) {
                        Ok(tile) => tile,
                        Err(err @ (GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished)) => {
                            if done_here > 0 {
                                return Ok(false);
                            }
                            return Err(err);
                        }
                        Err(err) => return Err(err),
                    };
                    self.pages.pop_front();
                    snap.dispatch(&r.device, encoder, Dispatch {
                        entry: "edge_fine_hist_page",
                        params: Params {
                            size: [self.cfg.w, self.cfg.h, self.stride, self.plane],
                            aux: [tx0, ty0, tw, th],
                            ..Default::default()
                        },
                        in0: Some(&self.edge_masks),
                        in1: None,
                        out0: None,
                        out1: self.hist_counts.as_ref(),
                        texture: Some(&tile.view),
                        grid: DispatchGrid::Direct([tw.div_ceil(8), th.div_ceil(8)]),
                    });
                    snap.dispatch(&r.device, encoder, Dispatch {
                        entry: "edge_fine_halo_page",
                        params: Params {
                            size: [self.cfg.w, self.cfg.h, self.tiles_w, self.tiles_h],
                            aux: [tx0, ty0, tw, th],
                            ..Default::default()
                        },
                        in0: Some(&self.tile_map),
                        in1: None,
                        out0: self.tile_rgb_halo.as_ref(),
                        out1: None,
                        texture: Some(&tile.view),
                        grid: DispatchGrid::Direct([tw.div_ceil(8), th.div_ceil(8)]),
                    });
                    done_here += 1;
                }
                if self.pages.is_empty() {
                    self.capture = artwork::Capture::default();
                    self.stage = EdgeStage::Init;
                }
                Ok(false)
            }
            EdgeStage::Init => {
                let counts = self.hist_counts.as_ref().unwrap();
                let ha = self.hist_a.as_ref().unwrap();
                let hb = self.hist_b.as_ref().unwrap();
                for (axis, in0, out0) in [(0, None, ha), (1, Some(ha), hb), (2, Some(hb), &self.tile_meta)] {
                    snap.dispatch(&r.device, encoder, Dispatch {
                        entry: "edge_hist_blur",
                        params: Params { size: [axis, 0, 0, 0], ..Default::default() },
                        in0,
                        in1: Some(counts),
                        out0: Some(out0),
                        out1: None,
                        texture: None,
                        grid: DispatchGrid::Direct([4096u32.div_ceil(64), 1]),
                    });
                }
                let rgb_src = if self.cfg.is_fine {
                    self.tile_rgb_halo.as_ref().unwrap()
                } else {
                    inputs.rgb.ok_or(GpuRasterError::InvalidExtent)?
                };
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_init_links",
                    params: Params {
                        size: [self.cfg.w, self.cfg.h, u32::from(self.cfg.is_fine), 0],
                        ..Default::default()
                    },
                    in0: Some(rgb_src),
                    in1: Some(&self.tile_meta),
                    out0: Some(&self.pool_a),
                    out1: Some(&self.pool_b),
                    texture: None,
                    grid: DispatchGrid::Indirect(&self.indirect),
                });
                snap.dispatch(&r.device, encoder, Dispatch {
                    entry: "edge_init_state",
                    params: Params {
                        size: [self.cfg.w, self.cfg.h, self.stride, self.plane],
                        aux: [self.cfg.sw, self.cfg.sh, u32::from(self.cfg.is_fine), 0],
                        ..Default::default()
                    },
                    in0: Some(inputs.certainty),
                    in1: Some(&self.edge_masks),
                    out0: Some(&self.pool_a),
                    out1: Some(&self.tile_meta),
                    texture: None,
                    grid: DispatchGrid::Indirect(&self.indirect),
                });
                self.hist_counts = None;
                self.hist_a = None;
                self.hist_b = None;
                self.tile_rgb_halo = None;
                self.stage = EdgeStage::Iterate;
                Ok(false)
            }
            EdgeStage::Iterate => {
                let end = (self.pass_index + EDGE_PASSES_PER_CHUNK).min(EDGE_PASSES);
                let group = snap.buf_group(
                    &r.device,
                    "snap edge iterate",
                    Params { size: [self.cfg.w, self.cfg.h, self.tiles_w, 0], ..Default::default() },
                    [Some(&self.tile_meta), Some(&self.tile_map), Some(&self.pool_a), Some(&self.pool_b)],
                );
                let dual = &snap.pipes["edge_dual_step"];
                let primal = &snap.pipes["edge_primal_step"];
                for _ in self.pass_index..end {
                    for (label, pipe) in [("edge_dual_step", dual), ("edge_primal_step", primal)] {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some(label),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(pipe);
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

pub(crate) fn snap_pipelines(device: &PipelineDevice, weights: &Weights) -> Result<Vec<Deferred<wgpu::ComputePipeline>>, GpuRasterError> {
    let pipes = pipelines(device);
    let elem_bytes = pipes.elem_bytes();
    let reading = reading::pipeline_keys(weights, elem_bytes)?;
    let mut answer = Vec::new();
    for has_previous in [false, true] {
        for step in build_answer_steps(&weights.tensors, 1, elem_bytes, has_previous, 0, true)? {
            step.push_keys(&mut answer);
        }
    }
    answer.retain(|key| !reading.contains(key));
    let mut all = pipes.collect(device, reading);
    all.extend(pipes.snap(device).all().iter().cloned());
    all.extend(pipes.collect(device, answer));
    Ok(all)
}

pub(crate) struct SnapRefineHandoff {
    pub(crate) request_id: u64,
    pub(crate) soft_change: wgpu::Buffer,
    pub(crate) previous: Option<wgpu::Buffer>,
    pub(crate) adding: bool,
    pub(crate) antialias: bool,
}

pub(crate) enum SnapAdvance {
    Pending,
    Refine(SnapRefineHandoff),
}

struct InFlightGuard(Arc<AtomicU32>);

impl InFlightGuard {
    fn acquire(counter: &Arc<AtomicU32>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter.clone())
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct PromptBuffers {
    small_rgb: wgpu::Buffer,
    small_extent: [u32; 2],
    painted_bits: wgpu::Buffer,
    state_bits: wgpu::Buffer,
    marks_f32: wgpu::Buffer,
    prev_buf: Option<wgpu::Buffer>,
}

struct CoarseBuffers {
    small_rgb: wgpu::Buffer,
    small_extent: [u32; 2],
    painted_bits: wgpu::Buffer,
    state_bits: wgpu::Buffer,
    prev_buf: Option<wgpu::Buffer>,
    coarse_cert: wgpu::Buffer,
    coarse_chosen: wgpu::Buffer,
    coarse_painted: Option<wgpu::Buffer>,
    solve: Box<EdgeSolve>,
}

struct FineBuffers {
    painted_bits: wgpu::Buffer,
    state_bits: wgpu::Buffer,
    prev_buf: Option<wgpu::Buffer>,
    coarse_line: wgpu::Buffer,
    fine_chosen: wgpu::Buffer,
    frame: Arc<artwork::Frame>,
    scope: Option<layer_core::authored::SceneScope>,
    solve: Box<EdgeSolve>,
}

enum SnapStage {
    WaitReading,
    PreparePrompts {
        small_rgb: wgpu::Buffer,
        small_extent: [u32; 2],
    },
    Answer {
        job: Box<AnswerJob>,
        bufs: Box<PromptBuffers>,
    },
    CoarseEdge(Box<CoarseBuffers>),
    FineEdge(Box<FineBuffers>),
    Touching {
        marked: Option<flood::MarkedAreas>,
        edge_masks: wgpu::Buffer,
        prev_buf: Option<wgpu::Buffer>,
    },
}

pub(crate) struct SnapJob {
    request: SnapSelectionRequest,
    extent: [u32; 2],
    stage: SnapStage,
    in_flight: Arc<AtomicU32>,
    waiting_decode: bool,
    recipes: Option<Arc<compile::Needs>>,
}

impl SnapJob {
    pub(crate) const STAGES: u16 = 6;

    pub(crate) fn new(request: SnapSelectionRequest, extent: [u32; 2]) -> Self {
        Self {
            request,
            extent,
            stage: SnapStage::WaitReading,
            in_flight: Arc::new(AtomicU32::new(0)),
            waiting_decode: false,
            recipes: None,
        }
    }

    fn adding(&self) -> bool {
        self.request.strokes.last().is_some_and(|s| s.adding)
    }

    pub(crate) fn stages_done(&self) -> u16 {
        match self.stage {
            SnapStage::WaitReading => 0,
            SnapStage::PreparePrompts { .. } => 1,
            SnapStage::Answer { .. } => 2,
            SnapStage::CoarseEdge(_) => 3,
            SnapStage::FineEdge(_) => 4,
            SnapStage::Touching { .. } => 5,
        }
    }

    pub(crate) fn prepare_refinement(
        &self,
        r: &WgpuRasterizer,
        refiner: &mut SelectionRefiner,
        handoff: SnapRefineHandoff,
    ) -> Result<(CommandEncoder, selection_refine::Job, u64), GpuRasterError> {
        let options = layer_render::SelectionRefinement {
            resize: 0,
            mode: if handoff.adding { layer_core::SelectionMode::Add } else { layer_core::SelectionMode::Subtract },
            antialias: handoff.antialias,
            feather: 0.0,
            previous: None,
            source_to_document: layer_core::Affine::IDENTITY,
            keep_canvas_edges: false,
        };
        let mut stage = Stage::refinement(&options);
        if handoff.previous.is_some() {
            stage.previous = Some(selection_refine::Input::External);
        }
        let [w, h] = self.extent;
        let mut encoder = CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("snap refine selection") },
        );
        let refine_job = refiner.job(
            &r.device,
            &mut encoder,
            self.extent,
            [0, 0, w, h],
            vec![stage],
            handoff.soft_change,
            handoff.previous,
            Vec::new(),
        )?;
        Ok((encoder, refine_job, handoff.request_id))
    }

    pub(crate) fn storage_bytes(&self) -> u64 {
        match &self.stage {
            SnapStage::WaitReading | SnapStage::PreparePrompts { .. } => 0,
            SnapStage::Answer { job, bufs } => {
                job.storage_bytes()
                    + bufs.painted_bits.size()
                    + bufs.state_bits.size()
                    + bufs.marks_f32.size()
                    + bufs.prev_buf.as_ref().map_or(0, wgpu::Buffer::size)
            }
            SnapStage::CoarseEdge(c) => {
                c.painted_bits.size()
                    + c.state_bits.size()
                    + c.prev_buf.as_ref().map_or(0, wgpu::Buffer::size)
                    + c.coarse_cert.size()
                    + c.coarse_chosen.size()
                    + c.coarse_painted.as_ref().map_or(0, wgpu::Buffer::size)
                    + c.solve.storage_bytes()
            }
            SnapStage::FineEdge(f) => {
                f.painted_bits.size()
                    + f.state_bits.size()
                    + f.prev_buf.as_ref().map_or(0, wgpu::Buffer::size)
                    + f.coarse_line.size()
                    + f.fine_chosen.size()
                    + f.solve.storage_bytes()
            }
            SnapStage::Touching { edge_masks, prev_buf, .. } => {
                edge_masks.size() + prev_buf.as_ref().map_or(0, wgpu::Buffer::size)
            }
        }
    }

    pub(crate) fn awaits_result(&self, r: &WgpuRasterizer) -> bool {
        if self.in_flight.load(Ordering::Acquire) > 0 {
            return true;
        }
        match &self.stage {
            SnapStage::WaitReading => r.object_reading_in_flight(),
            SnapStage::Answer { job, .. } => job.in_flight() > 0,
            _ => false,
        }
    }

    pub(crate) fn demand(&self, r: &WgpuRasterizer) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding};
        let gpu_wait = |ready: bool| -> Outstanding {
            if ready {
                return Outstanding::Runnable;
            }
            if let Some(wake) = &r.preparation_wake {
                r.device.on_next_completion(wake);
            }
            Outstanding::Blocked(Input::Gpu)
        };
        if self.waiting_decode {
            return Some(if r.image_decode_waiting() {
                Outstanding::Blocked(Input::Decode)
            } else {
                Outstanding::Runnable
            });
        }
        match &self.stage {
            SnapStage::WaitReading => r.snap_reading_demand(&self.request.source, self.extent),
            SnapStage::PreparePrompts { .. } if !self.recipes.as_ref().is_some_and(|recipes| recipes.ready() || recipes.failed()) => {
                Some(Outstanding::Blocked(Input::Compile))
            }
            SnapStage::Answer { job, .. } => Some(gpu_wait(!job.saturated())),
            _ => Some(gpu_wait(self.in_flight.load(Ordering::Acquire) < MAX_IN_FLIGHT)),
        }
    }

    fn submit(&self, r: &mut WgpuRasterizer, encoder: CommandEncoder) {
        if !encoder.has_work() {
            return;
        }
        r.uploads.finish(&encoder);
        r.metrics.command_passes += encoder.pass_count();
        encoder.hold(InFlightGuard::acquire(&self.in_flight));
        encoder.submit(&r.queue);
    }

    fn finish_edge(
        &mut self,
        r: &mut WgpuRasterizer,
        snap: &SnapPipelines,
        mut encoder: CommandEncoder,
        solve: EdgeSolve,
        bufs: (&wgpu::Buffer, &wgpu::Buffer, &wgpu::Buffer, Option<wgpu::Buffer>),
    ) {
        let (chosen, painted_bits, state_bits, prev_buf) = bufs;
        let [w, h] = self.extent;
        let stride = w.div_ceil(32);
        let plane = stride * h;
        snap.dispatch(&r.device, &mut encoder, Dispatch {
            entry: "edge_extract_wanted",
            params: Params {
                size: [w, h, solve.tiles_w, stride],
                aux: [plane, 0, 0, 0],
                ..Default::default()
            },
            in0: Some(&solve.tile_map),
            in1: Some(&solve.pool_a),
            out0: Some(&solve.edge_masks),
            out1: Some(chosen),
            texture: None,
            grid: DispatchGrid::Direct([stride.div_ceil(8), h.div_ceil(8)]),
        });
        snap.dispatch(&r.device, &mut encoder, Dispatch {
            entry: "build_touching_inputs",
            params: Params {
                size: [w, h, stride, plane],
                aux: [u32::from(self.adding()), 0, 0, 0],
                ..Default::default()
            },
            in0: Some(painted_bits),
            in1: Some(state_bits),
            out0: Some(&solve.edge_masks),
            out1: None,
            texture: None,
            grid: DispatchGrid::Direct([stride.div_ceil(8), h.div_ceil(8)]),
        });
        self.submit(r, encoder);
        self.stage = SnapStage::Touching { marked: None, edge_masks: solve.edge_masks, prev_buf };
    }

    pub(crate) fn advance(&mut self, r: &mut WgpuRasterizer, regions: &mut RegionRequests) -> Result<SnapAdvance, GpuRasterError> {
        r.compilation.check()?;
        self.waiting_decode = false;
        self.recipes = regions.snap_recipes(r)?;
        let Some(recipes) = &self.recipes else {
            return Ok(SnapAdvance::Pending);
        };
        let loaded = recipes.admit(&r.compilation, startup::BRUSH)?;
        regions.snap_loading |= !loaded;
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            return Ok(SnapAdvance::Pending);
        }
        let pipes = pipelines(&r.device).clone();
        let snap = pipes.snap(&r.device).clone();

        match std::mem::replace(&mut self.stage, SnapStage::WaitReading) {
            SnapStage::WaitReading => {
                match r.ensure_and_step_snap_reading(&self.request.source, self.extent)? {
                    ReadingStatus::Ready => {
                        let (small_rgb, small_extent) = r
                            .snap_reading_small_rgb(&self.request.source, self.extent)
                            .ok_or(GpuRasterError::NotReady)?;
                        self.stage = SnapStage::PreparePrompts { small_rgb, small_extent };
                        self.advance(r, regions)
                    }
                    ReadingStatus::Running | ReadingStatus::Empty => {
                        self.stage = SnapStage::WaitReading;
                        Ok(SnapAdvance::Pending)
                    }
                    ReadingStatus::Stale => {
                        self.stage = SnapStage::WaitReading;
                        Err(GpuRasterError::NotReady)
                    }
                }
            }
            SnapStage::PreparePrompts { small_rgb, small_extent } => {
                if !loaded {
                    self.stage = SnapStage::PreparePrompts { small_rgb, small_extent };
                    return Ok(SnapAdvance::Pending);
                }
                if self.request.strokes.is_empty() {
                    return Err(GpuRasterError::InvalidExtent);
                }
                let [w, h] = self.extent;
                let stride = w.div_ceil(32);
                let plane = stride * h;
                let painted_bits = buffer(&r.device, u64::from(plane) * 2 * 4, "snap painted bits");
                let state_bits = buffer(&r.device, u64::from(plane) * 2 * 4, "snap state bits");
                let marks_f32 = buffer(&r.device, u64::from(S4 * S4) * 2 * 4, "snap marks f32");
                let mut encoder = CommandEncoder::new(
                    &r.device,
                    &wgpu::CommandEncoderDescriptor { label: Some("snap prepare prompts") },
                );
                encoder.clear_buffer(&painted_bits, 0, None);
                encoder.clear_buffer(&state_bits, 0, None);

                let strokes = &self.request.strokes;
                for (idx, stroke) in strokes.iter().enumerate() {
                    r.selection_clip.prepare(&r.device, &mut encoder, self.extent, &stroke.footprint)?;
                    let src = r.selection_clip.buffer.as_ref().unwrap();
                    let is_last = idx + 1 == strokes.len();
                    snap.dispatch(&r.device, &mut encoder, Dispatch {
                        entry: "apply_stroke_bits",
                        params: Params {
                            size: [w, h, stride, plane],
                            aux: [u32::from(stroke.adding), u32::from(is_last), plane, 0],
                            ..Default::default()
                        },
                        in0: Some(src),
                        in1: None,
                        out0: Some(&painted_bits),
                        out1: Some(&state_bits),
                        texture: None,
                        grid: DispatchGrid::Direct([stride.div_ceil(8), h.div_ceil(8)]),
                    });
                }

                let [vw, vh] = small_shape(w, h, S4);
                let (prev_buf, prev_hint_f32) = if let Some(prev) = &self.request.previous {
                    r.selection_clip.prepare(&r.device, &mut encoder, self.extent, prev)?;
                    let clip_buf = r.selection_clip.buffer.as_ref().unwrap();
                    let copy = r.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("snap previous selection"),
                        size: clip_buf.size(),
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    encoder.copy_buffer_to_buffer(clip_buf, 0, &copy, 0, clip_buf.size());
                    snap.dispatch(&r.device, &mut encoder, Dispatch {
                        entry: "pack_selection_bits",
                        params: Params { size: [w, h, stride, 0], ..Default::default() },
                        in0: Some(&copy),
                        in1: None,
                        out0: Some(&state_bits),
                        out1: None,
                        texture: None,
                        grid: DispatchGrid::Direct([stride.div_ceil(8), h.div_ceil(8)]),
                    });
                    let hint = buffer(&r.device, u64::from(S4 * S4) * 4, "snap previous hint");
                    snap.dispatch(&r.device, &mut encoder, Dispatch {
                        entry: "shrink_previous",
                        params: Params { size: [w, h, 0, 0], aux: [vw, vh, S4, 0], ..Default::default() },
                        in0: Some(&copy),
                        in1: None,
                        out0: Some(&hint),
                        out1: None,
                        texture: None,
                        grid: DispatchGrid::Direct([S4.div_ceil(8), S4.div_ceil(8)]),
                    });
                    (Some(copy), Some(hint))
                } else {
                    (None, None)
                };

                snap.dispatch(&r.device, &mut encoder, Dispatch {
                    entry: "shrink_marks",
                    params: Params { size: [w, h, stride, plane], aux: [vw, vh, S4, 0], ..Default::default() },
                    in0: Some(&painted_bits),
                    in1: None,
                    out0: Some(&marks_f32),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([S4.div_ceil(8), S4.div_ceil(8)]),
                });
                self.submit(r, encoder);

                let pts: Vec<PromptPoint> = self
                    .request
                    .points
                    .iter()
                    .map(|p| PromptPoint { x: p.x, y: p.y, label: i32::from(p.adding) })
                    .collect();
                let prev_mask = prev_hint_f32.as_ref().map(|b| PreviousMask { buffer: b, index: 0 });
                let job = r.begin_object_answer(&DecodeRequest {
                    points: &pts,
                    marks: Some(&marks_f32),
                    previous_mask: prev_mask,
                })?;
                let bufs = Box::new(PromptBuffers {
                    small_rgb,
                    small_extent,
                    painted_bits,
                    state_bits,
                    marks_f32,
                    prev_buf,
                });
                self.stage = SnapStage::Answer { job, bufs };
                Ok(SnapAdvance::Pending)
            }
            SnapStage::Answer { job, bufs } => {
                match r.step_object_answer(job)? {
                    AnswerStep::Running(job) => {
                        self.stage = SnapStage::Answer { job, bufs };
                        Ok(SnapAdvance::Pending)
                    }
                    AnswerStep::Stale => Err(GpuRasterError::NotReady),
                    AnswerStep::Ready(decoded) => {
                        let [w, h] = self.extent;
                        let [sw, sh] = bufs.small_extent;
                        let [vw, vh] = small_shape(w, h, S4);
                        let s_stride = sw.div_ceil(32);
                        let s_plane = s_stride * sh;
                        let best_buf = buffer(&r.device, 16, "snap best guess");
                        let coarse_cert = buffer(&r.device, u64::from(sw * sh) * 4, "snap coarse cert");
                        let coarse_chosen = buffer(&r.device, u64::from(s_plane) * 4, "snap coarse chosen");
                        let needs_fine = w.max(h) > WORKING_SIDE;
                        let coarse_painted = needs_fine.then(|| {
                            buffer(&r.device, u64::from(s_plane) * 2 * 4, "snap coarse painted")
                        });
                        let mut encoder = CommandEncoder::new(
                            &r.device,
                            &wgpu::CommandEncoderDescriptor { label: Some("snap pick guess") },
                        );
                        snap.dispatch(&r.device, &mut encoder, Dispatch {
                            entry: "pick_best_guess",
                            params: Params { size: [S4, vw, vh, 0], ..Default::default() },
                            in0: Some(&decoded.masks),
                            in1: Some(&bufs.marks_f32),
                            out0: Some(&decoded.scores),
                            out1: Some(&best_buf),
                            texture: None,
                            grid: DispatchGrid::Direct([1, 1]),
                        });
                        snap.dispatch(&r.device, &mut encoder, Dispatch {
                            entry: "upsample_guess",
                            params: Params { size: [S4, vw, vh, 0], aux: [sw, sh, s_stride, 0], ..Default::default() },
                            in0: Some(&decoded.masks),
                            in1: Some(&best_buf),
                            out0: Some(&coarse_cert),
                            out1: Some(&coarse_chosen),
                            texture: None,
                            grid: DispatchGrid::Direct([s_stride.div_ceil(8), sh.div_ceil(8)]),
                        });
                        if let Some(cp) = &coarse_painted {
                            let full_stride = w.div_ceil(32);
                            let full_plane = full_stride * h;
                            snap.dispatch(&r.device, &mut encoder, Dispatch {
                                entry: "shrink_painted_coarse",
                                params: Params {
                                    size: [w, h, full_stride, full_plane],
                                    aux: [sw, sh, s_stride, s_plane],
                                    ..Default::default()
                                },
                                in0: Some(&bufs.painted_bits),
                                in1: None,
                                out0: Some(cp),
                                out1: None,
                                texture: None,
                                grid: DispatchGrid::Direct([s_stride.div_ceil(8), sh.div_ceil(8)]),
                            });
                        }
                        self.submit(r, encoder);
                        let reach = (f64::from(sw.max(sh)) / 256.0).round_ties_even() as u32 + 1;
                        let solve = Box::new(EdgeSolve::new(
                            &r.device,
                            EdgeConfig { w: sw, h: sh, sw, sh, reach, is_fine: false },
                        ));
                        self.stage = SnapStage::CoarseEdge(Box::new(CoarseBuffers {
                            small_rgb: bufs.small_rgb,
                            small_extent: bufs.small_extent,
                            painted_bits: bufs.painted_bits,
                            state_bits: bufs.state_bits,
                            prev_buf: bufs.prev_buf,
                            coarse_cert,
                            coarse_chosen,
                            coarse_painted,
                            solve,
                        }));
                        Ok(SnapAdvance::Pending)
                    }
                }
            }
            SnapStage::CoarseEdge(mut c) => {
                let mut encoder = CommandEncoder::new(
                    &r.device,
                    &wgpu::CommandEncoderDescriptor { label: Some("snap coarse edge") },
                );
                let painted = c.coarse_painted.as_ref().unwrap_or(&c.painted_bits);
                let done = c.solve.step(
                    r,
                    &snap,
                    &mut encoder,
                    EdgeInputs {
                        chosen: &c.coarse_chosen,
                        painted,
                        certainty: &c.coarse_cert,
                        rgb: Some(&c.small_rgb),
                        frame: None,
                        scope: None,
                    },
                )?;
                let [w, h] = self.extent;
                let [sw, sh] = c.small_extent;
                if !done {
                    self.submit(r, encoder);
                    self.stage = SnapStage::CoarseEdge(c);
                    return Ok(SnapAdvance::Pending);
                }
                if w.max(h) <= WORKING_SIDE {
                    let solve = *c.solve;
                    self.finish_edge(r, &snap, encoder, solve, (&c.coarse_chosen, &c.painted_bits, &c.state_bits, c.prev_buf));
                    Ok(SnapAdvance::Pending)
                } else {
                    let s_stride = sw.div_ceil(32);
                    let s_plane = s_stride * sh;
                    let coarse_line = buffer(&r.device, u64::from(sw * sh) * 4, "snap coarse line");
                    snap.dispatch(&r.device, &mut encoder, Dispatch {
                        entry: "edge_extract_coarse",
                        params: Params {
                            size: [sw, sh, c.solve.tiles_w, s_stride],
                            aux: [s_plane, 0, 0, 0],
                            ..Default::default()
                        },
                        in0: Some(&c.solve.tile_map),
                        in1: Some(&c.solve.pool_a),
                        out0: Some(&coarse_line),
                        out1: Some(&c.solve.edge_masks),
                        texture: None,
                        grid: DispatchGrid::Direct([sw.div_ceil(8), sh.div_ceil(8)]),
                    });
                    let full_stride = w.div_ceil(32);
                    let full_plane = full_stride * h;
                    let fine_chosen = buffer(&r.device, u64::from(full_plane) * 4, "snap fine chosen");
                    snap.dispatch(&r.device, &mut encoder, Dispatch {
                        entry: "upsample_line_chosen",
                        params: Params { size: [sw, sh, w, h], aux: [full_stride, 0, 0, 0], ..Default::default() },
                        in0: Some(&coarse_line),
                        in1: None,
                        out0: Some(&fine_chosen),
                        out1: None,
                        texture: None,
                        grid: DispatchGrid::Direct([full_stride.div_ceil(8), h.div_ceil(8)]),
                    });
                    self.submit(r, encoder);
                    let scale = f64::from(WORKING_SIDE) / f64::from(w.max(h));
                    let reach = (1.5 / scale).round_ties_even().max(1.0) as u32;
                    let (_, frame, scope) = r
                        .resolve_snap_frame(&self.request.source)
                        .ok_or(GpuRasterError::InvalidExtent)?;
                    let solve = Box::new(EdgeSolve::new(
                        &r.device,
                        EdgeConfig { w, h, sw, sh, reach, is_fine: true },
                    ));
                    self.stage = SnapStage::FineEdge(Box::new(FineBuffers {
                        painted_bits: c.painted_bits,
                        state_bits: c.state_bits,
                        prev_buf: c.prev_buf,
                        coarse_line,
                        fine_chosen,
                        frame,
                        scope,
                        solve,
                    }));
                    Ok(SnapAdvance::Pending)
                }
            }
            SnapStage::FineEdge(mut f) => {
                let mut encoder = CommandEncoder::new(
                    &r.device,
                    &wgpu::CommandEncoderDescriptor { label: Some("snap fine edge") },
                );
                let step_res = f.solve.step(
                    r,
                    &snap,
                    &mut encoder,
                    EdgeInputs {
                        chosen: &f.fine_chosen,
                        painted: &f.painted_bits,
                        certainty: &f.coarse_line,
                        rgb: None,
                        frame: Some(&f.frame),
                        scope: f.scope.as_ref(),
                    },
                );
                let done = match step_res {
                    Ok(done) => done,
                    Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished) => {
                        self.submit(r, encoder);
                        self.waiting_decode = r.image_decode_waiting();
                        self.stage = SnapStage::FineEdge(f);
                        return Ok(SnapAdvance::Pending);
                    }
                    Err(err) => return Err(err),
                };
                if !done {
                    self.submit(r, encoder);
                    self.stage = SnapStage::FineEdge(f);
                    return Ok(SnapAdvance::Pending);
                }
                let solve = *f.solve;
                self.finish_edge(r, &snap, encoder, solve, (&f.fine_chosen, &f.painted_bits, &f.state_bits, f.prev_buf));
                Ok(SnapAdvance::Pending)
            }
            SnapStage::Touching { mut marked, edge_masks, prev_buf } => {
                let mut encoder = CommandEncoder::new(
                    &r.device,
                    &wgpu::CommandEncoderDescriptor { label: Some("snap touching") },
                );
                let done = regions.flood.step_marked_areas(&r.device, &mut encoder, self.extent, &edge_masks, &mut marked)?;
                if !done {
                    self.submit(r, encoder);
                    self.stage = SnapStage::Touching { marked, edge_masks, prev_buf };
                    return Ok(SnapAdvance::Pending);
                }
                let [w, h] = self.extent;
                let stride = w.div_ceil(32);
                let plane = stride * h;
                let stride4 = w.div_ceil(4);
                let adding = self.adding();
                let soft_change = SelectionRefiner::coverage_buffer(&r.device, &mut encoder, [0; 2], [w, h], false, "snap soft change");
                snap.dispatch(&r.device, &mut encoder, Dispatch {
                    entry: "soft_change",
                    params: Params {
                        size: [w, h, stride, stride4],
                        aux: [u32::from(adding), plane, 0, 0],
                        ..Default::default()
                    },
                    in0: Some(&edge_masks),
                    in1: None,
                    out0: Some(&soft_change),
                    out1: None,
                    texture: None,
                    grid: DispatchGrid::Direct([stride4.div_ceil(8), h.div_ceil(8)]),
                });
                self.submit(r, encoder);
                Ok(SnapAdvance::Refine(SnapRefineHandoff {
                    request_id: self.request.request_id,
                    soft_change,
                    previous: prev_buf,
                    adding,
                    antialias: self.request.antialias,
                }))
            }
        }
    }
}
