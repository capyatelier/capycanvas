use super::snap::{Dispatch as SnapDispatch, DispatchGrid};
use super::steps::{
    ACT_GELU, ACT_NONE, Builder, ConvOp, ConvTOp, DenseOp, Dispatch, DwOp, EncodeCtx, LN2D_EPS,
    LN_EPS, LnOp, PASS_OVERHEAD_SECS, PipeKey, Pipelines, RES_NONE, RES_POST_ACT, RES_PRE_ACT,
    SimpleOp, Slot, Step, StepRunner, TARGET_SUB_SECS, WindowAttnOp, WorkKind, encode_steps,
    pad_to_window, pipelines,
};
use super::weights::{
    EMB_DIM, IMG_SIZE, OUTLINE_CELLS_C, OUTLINE_FINE_C, OUTLINE_MEDIUM_C, PATCH0_C, S2, S4, S8,
    S16, STAGE_DEPTHS, STAGE_HEADS, STAGE_WINS, UP0_C, UP3_C, WIDTHS, Weights, small_shape,
};
use crate::{
    FramePacket, GpuRasterError, PAGE_SIZE, PipelineDevice, PixelRect, SceneScope, WgpuRasterizer,
    analysis_compute::{Params, buffer},
    artwork, compile, frame_demand, startup,
    submission::{CommandEncoder, Submission},
};
use std::collections::VecDeque;
use std::sync::Arc;

const WORKING_SIDE: u32 = 1024;

const R_A: Slot = 0;
const R_B: Slot = 1;
const R_X: Slot = 2;
const R_ALT: Slot = 3;
const R_EMB: Slot = 4;
const R_PE: Slot = 5;
const R_SKIP4: Slot = 6;
const R_SKIP8: Slot = 7;
const R_FINE: Slot = 8;
const R_MEDIUM: Slot = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingStatus {
    Empty,
    Running,
    Ready,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadingInfo {
    pub revision: u64,
    pub region: [u32; 4],
    pub valid: [u32; 2],
    pub encoder_passes: usize,
    pub completed_passes: usize,
    pub peak_bytes: u64,
    pub retained_bytes: u64,
}

pub(super) struct ReadingSizes {
    pub(super) a: u64,
    pub(super) b: u64,
    pub(super) x: u64,
    pub(super) emb: u64,
    pub(super) skip4: u64,
    pub(super) skip8: u64,
    pub(super) fine: u64,
    pub(super) medium: u64,
}

impl ReadingSizes {
    pub(super) fn for_elem(eb: u64) -> Self {
        let a = (u64::from(IMG_SIZE) * u64::from(IMG_SIZE) * 16)
            .max(u64::from(S2) * u64::from(S2) * u64::from(PATCH0_C) * eb);
        let b = u64::from(S8) * u64::from(S8) * u64::from(WIDTHS[1] * 4) * eb;
        let x = u64::from(S4) * u64::from(S4) * u64::from(WIDTHS[0]) * eb;
        let emb = u64::from(S16) * u64::from(S16) * u64::from(EMB_DIM) * eb;
        let skip4 = u64::from(S4) * u64::from(S4) * u64::from(UP3_C) * eb;
        let skip8 = u64::from(S8) * u64::from(S8) * u64::from(UP0_C) * eb;
        let fine = u64::from(S4) * u64::from(S4) * u64::from(OUTLINE_FINE_C) * eb;
        let medium = u64::from(S8) * u64::from(S8) * u64::from(OUTLINE_MEDIUM_C) * eb;
        Self { a, b, x, emb, skip4, skip8, fine, medium }
    }

    pub(super) fn retained(&self) -> u64 {
        self.emb * 2 + self.skip4 + self.skip8
    }

    pub(super) fn outline_peak(&self) -> u64 {
        self.a + self.b + self.x * 2 + self.emb + self.fine + self.medium
    }

    fn max_buffer(&self) -> u64 {
        self.a.max(self.b).max(self.x)
    }
}

fn push_mbconv_strips(
    b: &mut Builder<'_>,
    prefix: &str,
    side: u32,
    c: u32,
    slots: [Slot; 2],
) -> Result<(), GpuRasterError> {
    let [src, dst] = slots;
    let conv1 = b.pair(&format!("{prefix}.conv1"))?;
    let conv2 = b.pair(&format!("{prefix}.conv2"))?;
    let conv3 = b.pair(&format!("{prefix}.conv3"))?;
    let hidden = c * 4;
    let strip_h = 64u32.min(side);
    let mut y0 = 0u32;
    while y0 < side {
        let cur_h = (side - y0).min(strip_h);
        let top_halo = u32::from(y0 > 0);
        let bot_halo = u32::from(y0 + cur_h < side);
        let y_in0 = y0 - top_halo;
        let h_in = cur_h + top_halo + bot_halo;
        b.dense(
            h_in * side,
            DenseOp {
                pair: conv1, n: hidden, k: c, act: ACT_GELU, res: RES_NONE,
                crop_in: false, in_off: y_in0 * side, out_off: 0, out_w: 0, in_w: 0,
                in0: src, in2: None, out: R_A,
            },
        );
        b.dw(DwOp {
            pair: conv2, h_in, w_in: side, h_out: cur_h, w_out: side,
            ch: hidden, stride: 1, act: ACT_GELU, top_halo, in0: R_A, out: R_B,
        });
        b.dense(
            cur_h * side,
            DenseOp {
                pair: conv3, n: c, k: hidden, act: ACT_GELU, res: RES_PRE_ACT,
                crop_in: false, in_off: 0, out_off: y0 * side, out_w: 0, in_w: 0,
                in0: R_B, in2: Some(src), out: dst,
            },
        );
        y0 += cur_h;
    }
    Ok(())
}

fn push_merge(
    b: &mut Builder<'_>,
    prefix: &str,
    dims: [u32; 4],
    slots: [Slot; 2],
) -> Result<(), GpuRasterError> {
    let [side, c_in, c_out, stride] = dims;
    let [src, dst] = slots;
    let out_side = side / stride;
    b.linear(&format!("{prefix}.conv1"), [side * side, c_out, c_in], ACT_GELU, src, R_A)?;
    b.dw(DwOp {
        pair: b.pair(&format!("{prefix}.conv2"))?, h_in: side, w_in: side,
        h_out: out_side, w_out: out_side, ch: c_out, stride, act: ACT_GELU,
        top_halo: 0, in0: R_A, out: R_B,
    });
    b.linear(&format!("{prefix}.conv3"), [out_side * out_side, c_out, c_out], ACT_NONE, R_B, dst)?;
    Ok(())
}

fn push_block(
    b: &mut Builder<'_>,
    prefix: &str,
    dims: [u32; 4],
    slots: [Slot; 2],
    a_bytes: u64,
) -> Result<(), GpuRasterError> {
    let [side, c, heads, win] = dims;
    let [src, mid] = slots;
    let hp = pad_to_window(side, win);
    let mlp_hidden = c * 4;

    b.norm(LnOp {
        norm: b.norm_pair(&format!("{prefix}.attn.norm"))?, h_in: side, w_in: side,
        h_out: hp, w_out: hp, ch: c, act: ACT_NONE, eps: LN_EPS,
        in0: src, in2: None, out: R_A,
    });
    b.linear(&format!("{prefix}.attn.qkv"), [hp * hp, 3 * c, c], ACT_NONE, R_A, R_B)?;
    b.window_attn(
        WindowAttnOp {
            hp, wp: hp, win, heads, hd4: (c / heads) / 4,
            bias_v2: b.get(&format!("{prefix}.attn.bias"))?.data_v2(),
            qkv: R_B, scores: R_A, out: mid,
        },
        a_bytes,
    );
    b.dense(
        side * side,
        DenseOp {
            pair: b.pair(&format!("{prefix}.attn.proj"))?, n: c, k: c, act: ACT_NONE,
            res: RES_POST_ACT, crop_in: true, in_off: 0, out_off: 0,
            out_w: side, in_w: hp, in0: mid, in2: Some(src), out: R_A,
        },
    );
    b.dw(DwOp {
        pair: b.pair(&format!("{prefix}.local_conv"))?, h_in: side, w_in: side,
        h_out: side, w_out: side, ch: c, stride: 1, act: ACT_NONE,
        top_halo: 0, in0: R_A, out: mid,
    });
    b.norm_same(&format!("{prefix}.mlp.norm"), [side, side, c], ACT_NONE, LN_EPS, (mid, None, R_A))?;
    b.linear(&format!("{prefix}.mlp.fc1"), [side * side, mlp_hidden, c], ACT_GELU, R_A, R_B)?;
    b.dense(
        side * side,
        DenseOp {
            pair: b.pair(&format!("{prefix}.mlp.fc2"))?, n: c, k: mlp_hidden, act: ACT_NONE,
            res: RES_POST_ACT, crop_in: false, in_off: 0, out_off: 0, out_w: 0, in_w: 0,
            in0: R_B, in2: Some(mid), out: src,
        },
    );
    Ok(())
}

pub(super) fn push_neural_steps(b: &mut Builder<'_>, outline: bool, valid: [u32; 2]) -> Result<(), GpuRasterError> {
    let a_bytes = ReadingSizes::for_elem(b.elem_bytes).a;
    if !outline {
        b.simple(
            SimpleOp {
                key: PipeKey::PromptPeGrid,
                size: [EMB_DIM / 4, S16, 0, 0],
                aux: [b.get("prompt.pe_gaussian")?.data_v2(), 0, 0, 0],
                values: [0.0; 4],
                in0: None,
                use_weights: true,
                in2: None,
                out: R_PE,
                groups: [(EMB_DIM / 8).div_ceil(32), (S16 * S16).div_ceil(2)],
            },
            0.002,
        );
    }
    b.conv(ConvOp {
        pair: b.pair("image_encoder.patch_embed.seq.0")?, h_in: IMG_SIZE, w_in: IMG_SIZE,
        h_out: S2, w_out: S2, c_in: 3, c_out: PATCH0_C, ksz: 3, stride: 2,
        act: ACT_GELU, in0: R_B, out: R_A,
    });
    b.conv(ConvOp {
        pair: b.pair("image_encoder.patch_embed.seq.2")?, h_in: S2, w_in: S2,
        h_out: S4, w_out: S4, c_in: PATCH0_C, c_out: WIDTHS[0], ksz: 3, stride: 2,
        act: ACT_NONE, in0: R_A, out: R_X,
    });

    let (mut cur, mut other) = (R_X, R_ALT);
    for i in 0..STAGE_DEPTHS[0] {
        push_mbconv_strips(b, &format!("image_encoder.layers.0.blocks.{i}"), S4, WIDTHS[0], [cur, other])?;
        std::mem::swap(&mut cur, &mut other);
    }
    if outline {
        b.linear("outline_decoder.fine", [S4 * S4, OUTLINE_FINE_C, WIDTHS[0]], ACT_NONE, cur, R_FINE)?;
    } else {
        b.linear("mask_decoder.skip4", [S4 * S4, UP3_C, WIDTHS[0]], ACT_NONE, cur, R_SKIP4)?;
    }

    push_merge(b, "image_encoder.layers.0.downsample", [S4, WIDTHS[0], WIDTHS[1], 2], [cur, other])?;
    std::mem::swap(&mut cur, &mut other);

    let stages = [
        (1usize, S8, 2u32, true),
        (2usize, S16, 1u32, false),
        (3usize, S16, 0u32, false),
    ];
    for (stage, side, down_stride, emit_skip8) in stages {
        let c = WIDTHS[stage];
        let heads = STAGE_HEADS[stage - 1];
        let win = STAGE_WINS[stage - 1];
        for i in 0..STAGE_DEPTHS[stage] {
            push_block(b, &format!("image_encoder.layers.{stage}.blocks.{i}"), [side, c, heads, win], [cur, other], a_bytes)?;
        }
        if emit_skip8 {
            if outline {
                b.linear("outline_decoder.medium", [S8 * S8, OUTLINE_MEDIUM_C, WIDTHS[1]], ACT_NONE, cur, R_MEDIUM)?;
            } else {
                b.linear("mask_decoder.skip8", [S8 * S8, UP0_C, WIDTHS[1]], ACT_NONE, cur, R_SKIP8)?;
            }
        }
        if down_stride > 0 {
            let dst = if down_stride == 2 { other } else { cur };
            push_merge(b, &format!("image_encoder.layers.{stage}.downsample"), [side, c, WIDTHS[stage + 1], down_stride], [cur, dst])?;
            if down_stride == 2 {
                std::mem::swap(&mut cur, &mut other);
            }
        }
    }

    b.linear("image_encoder.neck.0", [S16 * S16, EMB_DIM, WIDTHS[3]], ACT_NONE, cur, R_A)?;
    b.norm_same("image_encoder.neck.1", [S16, S16, EMB_DIM], ACT_NONE, LN2D_EPS, (R_A, None, R_B))?;
    b.conv(ConvOp {
        pair: b.pair("image_encoder.neck.2")?, h_in: S16, w_in: S16,
        h_out: S16, w_out: S16, c_in: EMB_DIM, c_out: EMB_DIM, ksz: 3, stride: 1,
        act: ACT_NONE, in0: R_B, out: R_A,
    });
    b.norm_same("image_encoder.neck.3", [S16, S16, EMB_DIM], ACT_NONE, LN2D_EPS, (R_A, None, R_EMB))?;
    if outline {
        b.conv_t(ConvTOp {
            pair: b.pair("outline_decoder.widen")?, h_in: S16, w_in: S16,
            c_in: EMB_DIM, c_out: OUTLINE_MEDIUM_C, act: ACT_GELU,
            in0: R_EMB, skip: R_MEDIUM, out: R_A,
        });
        b.conv_t(ConvTOp {
            pair: b.pair("outline_decoder.widen_again")?, h_in: S8, w_in: S8,
            c_in: OUTLINE_MEDIUM_C, c_out: OUTLINE_FINE_C, act: ACT_GELU,
            in0: R_A, skip: R_FINE, out: R_B,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.0")?, h_in: S4, w_in: S4, h_out: S4, w_out: S4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_B, out: R_A,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.1")?, h_in: S4, w_in: S4, h_out: S4, w_out: S4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_A, out: R_B,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.2")?, h_in: S4, w_in: S4, h_out: S4, w_out: S4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_B, out: R_A,
        });
        b.linear("outline_decoder.cells", [S4 * S4, OUTLINE_CELLS_C, OUTLINE_FINE_C], ACT_NONE, R_A, R_B)?;
        let n_words = (valid[0] * valid[1]).div_ceil(4);
        b.simple(
            SimpleOp {
                key: PipeKey::OutlinePack,
                size: [valid[0], valid[1], S4, 0],
                aux: [0; 4],
                values: [0.0; 4],
                in0: Some(R_B),
                use_weights: false,
                in2: None,
                out: R_A,
                groups: [n_words.div_ceil(64), 1],
            },
            0.004,
        );
    }
    Ok(())
}

pub(super) fn scaled_valid_extent(src_w: u32, src_h: u32) -> [u32; 2] {
    small_shape(src_w, src_h, IMG_SIZE)
}

pub(super) fn preprocess_dst_range(tx0: u32, tw: u32, src_len: u32, dst_len: u32, bilinear: bool) -> (u32, u32) {
    if !bilinear {
        let d0 = ((u64::from(tx0) * u64::from(dst_len)) / u64::from(src_len)) as u32;
        let d1 = ((u64::from(tx0 + tw) * u64::from(dst_len)).div_ceil(u64::from(src_len)) as u32).min(dst_len);
        (d0, d1)
    } else {
        let d0 = if tx0 == 0 {
            0
        } else {
            (((u64::from(tx0 - 1) * u64::from(dst_len)) / u64::from(src_len)) as u32).saturating_sub(1)
        };
        let d1 = (((u64::from(tx0 + tw + 1) * u64::from(dst_len)).div_ceil(u64::from(src_len)) as u32) + 1)
            .min(dst_len);
        (d0, d1)
    }
}

fn reading_bufs<'a>(
    scratch: &'a [Option<wgpu::Buffer>; 4],
    kept: &'a [Option<wgpu::Buffer>; 6],
    dummy: &'a wgpu::Buffer,
) -> [&'a wgpu::Buffer; 10] {
    std::array::from_fn(|i| {
        let slot = if i < 4 { &scratch[i] } else { &kept[i - 4] };
        slot.as_ref().unwrap_or(dummy)
    })
}

pub(super) type ReservationHold = Arc<(layer_core::MemoryReservation, Arc<()>)>;

pub(super) fn hold_reservation(reservation: layer_core::MemoryReservation) -> (ReservationHold, std::sync::Weak<()>) {
    let marker = Arc::new(());
    let retired = Arc::downgrade(&marker);
    (Arc::new((reservation, marker)), retired)
}

pub(super) struct ReadingJob {
    pub(super) run: StepRunner,
    outline: bool,
    revision: u64,
    region: [u32; 4],
    scope: Option<SceneScope>,
    source: Option<layer_render::RegionSource>,
    frame: Option<Arc<artwork::Frame>>,
    frame_eval: Option<Arc<artwork::Frame>>,
    pub(super) valid: [u32; 2],
    small_extent: [u32; 2],
    retained_bytes: u64,
    peak_bytes: u64,
    total_passes: usize,
    pub(super) completed_passes: usize,
    capture: artwork::Capture,
    pub(super) wait: frame_demand::UnitWait,
    pub(super) reservation: Option<ReservationHold>,
    pub(super) scratch: [Option<wgpu::Buffer>; 4],
    small_accum: Option<wgpu::Buffer>,
    small_rgb: Option<wgpu::Buffer>,
    kept: [Option<wgpu::Buffer>; 6],
}

struct ReadingConfig {
    revision: u64,
    region: [u32; 4],
    scope: Option<SceneScope>,
    source: Option<layer_render::RegionSource>,
    frame: Option<Arc<artwork::Frame>>,
    want_small_rgb: bool,
    outline: bool,
}

impl ReadingJob {
    pub(super) fn new(
        device: &PipelineDevice,
        weights: Arc<Weights>,
        revision: u64,
        region: [u32; 4],
        scope: Option<SceneScope>,
        frame: Option<Arc<artwork::Frame>>,
    ) -> Result<Self, GpuRasterError> {
        Self::new_with_config(
            device,
            weights,
            ReadingConfig { revision, region, scope, source: None, frame, want_small_rgb: false, outline: false },
        )
    }

    #[cfg(test)]
    pub(super) fn new_outline_normalized(
        device: &PipelineDevice,
        weights: Arc<Weights>,
        revision: u64,
        region: [u32; 4],
    ) -> Result<Self, GpuRasterError> {
        Self::new_with_config(
            device,
            weights,
            ReadingConfig { revision, region, scope: None, source: None, frame: None, want_small_rgb: false, outline: true },
        )
    }

    fn new_with_config(
        device: &PipelineDevice,
        weights: Arc<Weights>,
        cfg: ReadingConfig,
    ) -> Result<Self, GpuRasterError> {
        let ReadingConfig { revision, region, scope, source, frame, want_small_rgb, outline } = cfg;
        let [_, _, src_w, src_h] = region;
        if src_w == 0 || src_h == 0 || src_w > 65535 || src_h > 65535 {
            return Err(GpuRasterError::InvalidExtent);
        }
        let pipes = pipelines(device).clone();
        let eb = pipes.elem_bytes();
        let sizes = ReadingSizes::for_elem(eb);
        let limits = device.limits();
        let max_buf = sizes.max_buffer();
        if max_buf > limits.max_storage_buffer_binding_size || max_buf > limits.max_buffer_size {
            return Err(GpuRasterError::ExtentUnsupported);
        }
        let valid = scaled_valid_extent(src_w, src_h);
        let small_extent = if src_w.max(src_h) > WORKING_SIDE {
            small_shape(src_w, src_h, WORKING_SIDE)
        } else {
            [src_w, src_h]
        };
        let mut steps = VecDeque::new();
        {
            let mut b = Builder::new(&mut steps, &weights.tensors, eb);
            if frame.is_some() {
                b.steps.push_back(Step::Clear { dst: R_A, size: u64::from(IMG_SIZE) * u64::from(IMG_SIZE) * 16 });
                let mut ty0 = 0u32;
                while ty0 < src_h {
                    let th = (src_h - ty0).min(PAGE_SIZE);
                    let mut tx0 = 0u32;
                    while tx0 < src_w {
                        let tw = (src_w - tx0).min(PAGE_SIZE);
                        b.steps.push_back(Step::PreprocessTile { tx0, ty0, tw, th });
                        tx0 += tw;
                    }
                    ty0 += th;
                }
                b.work(WorkKind::FinalizeImage { ww: valid[0], hh: valid[1], in0: R_A, out: R_B }, IMG_SIZE, 8, IMG_SIZE, 0.14);
            }
            push_neural_steps(&mut b, outline, valid)?;
        }
        let total_passes = steps.iter().filter(|s| !matches!(s, Step::Clear { .. })).count();
        let mut run = StepRunner::new(device, weights, pipes.clone(), steps);
        let (small_accum, small_rgb) = if want_small_rgb && !outline {
            run.needs.compute.extend(pipes.snap(device).small_rgb_pipes());
            let rgb = buffer(device, u64::from(small_extent[0]) * u64::from(small_extent[1]) * 4, "object reading small rgb");
            let accum = (src_w.max(src_h) > WORKING_SIDE).then(|| {
                buffer(device, u64::from(small_extent[0]) * u64::from(small_extent[1]) * 16, "object reading small accum")
            });
            (accum, Some(rgb))
        } else {
            (None, None)
        };
        let small_rgb_bytes = small_rgb.as_ref().map_or(0, wgpu::Buffer::size);
        let small_accum_bytes = small_accum.as_ref().map_or(0, wgpu::Buffer::size);
        let retained_bytes = if outline { 0 } else { sizes.retained() + small_rgb_bytes };
        let peak_bytes = if outline {
            sizes.outline_peak()
        } else {
            sizes.a + sizes.b + sizes.x * 2 + small_accum_bytes + retained_bytes
        };
        let frame_eval = frame.clone();
        Ok(Self {
            run,
            outline,
            revision,
            region,
            scope,
            source,
            frame,
            frame_eval,
            valid,
            small_extent,
            retained_bytes,
            peak_bytes,
            scratch: [
                Some(buffer(device, sizes.a, "object network scratch a")),
                Some(buffer(device, sizes.b, "object network scratch b")),
                Some(buffer(device, sizes.x, "object network scratch x")),
                Some(buffer(device, sizes.x, "object network scratch alt")),
            ],
            small_accum,
            small_rgb,
            kept: [
                Some(buffer(device, sizes.emb, "object network emb")),
                (!outline).then(|| buffer(device, sizes.emb, "object network pe")),
                (!outline).then(|| buffer(device, sizes.skip4, "object network skip4")),
                (!outline).then(|| buffer(device, sizes.skip8, "object network skip8")),
                outline.then(|| buffer(device, sizes.fine, "object network outline fine")),
                outline.then(|| buffer(device, sizes.medium, "object network outline medium")),
            ],
            total_passes,
            completed_passes: 0,
            capture: artwork::Capture::default(),
            wait: frame_demand::UnitWait::default(),
            reservation: None,
        })
    }

    pub(super) fn storage_bytes(&self) -> u64 {
        let scratch: u64 = self.scratch.iter().flatten().map(wgpu::Buffer::size).sum();
        let kept: u64 = self.kept.iter().flatten().chain([&self.small_accum, &self.small_rgb].into_iter().flatten())
            .map(wgpu::Buffer::size)
            .sum();
        scratch + kept + self.capture.storage_bytes()
    }

    pub(super) fn peak_bytes(&self) -> u64 {
        self.peak_bytes.max(self.storage_bytes())
    }

    fn release_done_scratch(&mut self) {
        self.peak_bytes = self.peak_bytes();
        if !matches!(self.run.steps.front(), Some(Step::Clear { .. } | Step::PreprocessTile { .. }))
            && self.capture.storage_bytes() > 0
        {
            self.capture = artwork::Capture::default();
        }
        let rem = self.run.steps.len();
        if self.outline {
            if rem <= 10 {
                self.scratch[R_X] = None;
                self.scratch[R_ALT] = None;
            }
            if rem <= 6 {
                self.kept[R_EMB - 4] = None;
                self.kept[R_MEDIUM - 4] = None;
            }
            if rem <= 5 {
                self.kept[R_FINE - 4] = None;
            }
        } else {
            if rem <= 3 {
                self.scratch[R_X] = None;
            }
            if rem <= 2 {
                self.scratch[R_ALT] = None;
            }
            if rem <= 1 {
                self.scratch[R_B] = None;
            }
        }
    }

    fn finish(mut self, submission: Submission) -> Box<Reading> {
        let peak_bytes = self.peak_bytes();
        let emb = self.kept[R_EMB - 4].take().unwrap();
        let pe = self.kept[R_PE - 4].take().unwrap();
        let skip4 = self.kept[R_SKIP4 - 4].take().unwrap();
        let skip8 = self.kept[R_SKIP8 - 4].take().unwrap();
        Box::new(Reading {
            weights: self.run.weights,
            pipelines: self.run.pipelines,
            revision: self.revision,
            region: self.region,
            source: self.source,
            frame_eval: self.frame_eval,
            valid: self.valid,
            small_extent: self.small_extent,
            small_rgb: self.small_rgb,
            encoder_passes: self.total_passes,
            peak_bytes,
            emb,
            pe,
            skip4,
            skip8,
            _submission: submission,
        })
    }
}

pub(crate) struct OutlineJob {
    frame_eval: Option<Arc<artwork::Frame>>,
    pub(super) state: OutlineState,
}

pub(super) enum OutlineState {
    Running(Box<ReadingJob>),
    Readback([u32; 2], wgpu::Buffer, frame_demand::Delivery<Arc<[u8]>>),
    Done,
}

impl OutlineJob {
    fn done(frame_eval: Option<Arc<artwork::Frame>>) -> Self {
        Self { frame_eval, state: OutlineState::Done }
    }
    fn storage_bytes(&self) -> u64 {
        match &self.state {
            OutlineState::Running(job) => job.storage_bytes(),
            OutlineState::Readback(_, staging, _) => staging.size(),
            OutlineState::Done => 0,
        }
    }
    fn readback_ready(&self) -> bool {
        matches!(&self.state, OutlineState::Readback(_, _, rx) if rx.arrived())
    }
}

pub(super) struct Reading {
    pub(super) weights: Arc<Weights>,
    pub(super) pipelines: Arc<Pipelines>,
    pub(super) revision: u64,
    pub(super) region: [u32; 4],
    pub(super) source: Option<layer_render::RegionSource>,
    frame_eval: Option<Arc<artwork::Frame>>,
    pub(super) valid: [u32; 2],
    pub(super) small_extent: [u32; 2],
    pub(super) small_rgb: Option<wgpu::Buffer>,
    encoder_passes: usize,
    peak_bytes: u64,
    pub(super) emb: wgpu::Buffer,
    pub(super) pe: wgpu::Buffer,
    pub(super) skip4: wgpu::Buffer,
    pub(super) skip8: wgpu::Buffer,
    _submission: Submission,
}

impl Reading {
    fn retained_bytes(&self) -> u64 {
        self.emb.size()
            + self.pe.size()
            + self.skip4.size()
            + self.skip8.size()
            + self.small_rgb.as_ref().map_or(0, wgpu::Buffer::size)
    }
}

pub(super) enum RunnerState {
    Running(Box<ReadingJob>),
    Ready(Box<Reading>),
}

pub(crate) struct Runner(pub(super) RunnerState);

impl Runner {
    pub(crate) fn storage_bytes(&self) -> u64 {
        match &self.0 {
            RunnerState::Running(job) => job.storage_bytes(),
            RunnerState::Ready(reading) => reading.retained_bytes(),
        }
    }

    pub(super) fn revision(&self) -> u64 {
        match &self.0 {
            RunnerState::Running(job) => job.revision,
            RunnerState::Ready(reading) => reading.revision,
        }
    }

    fn matches_source(&self, r: &WgpuRasterizer, target: &layer_render::RegionSource, extent: [u32; 2]) -> bool {
        let (region, source, frame_eval, has_small) = match &self.0 {
            RunnerState::Running(job) => (job.region, &job.source, &job.frame_eval, job.small_rgb.is_some()),
            RunnerState::Ready(rd) => (rd.region, &rd.source, &rd.frame_eval, rd.small_rgb.is_some()),
        };
        if !has_small || region != [0, 0, extent[0], extent[1]] {
            return false;
        }
        let Some(old) = source else {
            return false;
        };
        let eval_ok = frame_eval.as_ref().zip(r.artwork_frame.as_ref()).is_none_or(|(old_f, new_f)| {
            old_f.same_evaluation(new_f.packet(extent))
        });
        eval_ok && crate::region_requests::same_region_source(r, old, target)
    }

    pub(super) fn has_source(&self) -> bool {
        match &self.0 {
            RunnerState::Running(job) => job.source.is_some(),
            RunnerState::Ready(rd) => rd.source.is_some(),
        }
    }

    pub(super) fn revision_stale(&self, artwork_revision: u64) -> bool {
        !self.has_source() && self.revision() != artwork_revision
    }

    fn info(&self) -> ReadingInfo {
        match &self.0 {
            RunnerState::Running(job) => ReadingInfo {
                revision: job.revision,
                region: job.region,
                valid: job.valid,
                encoder_passes: job.total_passes,
                completed_passes: job.completed_passes,
                peak_bytes: job.peak_bytes(),
                retained_bytes: job.retained_bytes,
            },
            RunnerState::Ready(r) => ReadingInfo {
                revision: r.revision,
                region: r.region,
                valid: r.valid,
                encoder_passes: r.encoder_passes,
                completed_passes: r.encoder_passes,
                peak_bytes: r.peak_bytes,
                retained_bytes: r.retained_bytes(),
            },
        }
    }
}

impl WgpuRasterizer {
    pub fn begin_object_reading(
        &mut self,
        weights: Arc<Weights>,
        region: [u32; 4],
        scope: Option<SceneScope>,
    ) -> Result<(), GpuRasterError> {
        let [rx, ry, rw, rh] = region;
        let [doc_w, doc_h] = self.document_extent;
        if rw == 0 || rh == 0 || rx.saturating_add(rw) > doc_w || ry.saturating_add(rh) > doc_h {
            return Err(GpuRasterError::InvalidExtent);
        }
        let frame = self.artwork_frame.clone().ok_or(GpuRasterError::InvalidExtent)?;
        let job = ReadingJob::new(&self.device, weights, self.artwork_revision, region, scope, Some(frame))?;
        self.object_reading = Some(Runner(RunnerState::Running(Box::new(job))));
        Ok(())
    }

    pub fn cancel_object_reading(&mut self) {
        self.object_reading = None;
    }

    pub fn object_reading_status(&self) -> ReadingStatus {
        match &self.object_reading {
            None => ReadingStatus::Empty,
            Some(runner) if runner.revision_stale(self.artwork_revision) => ReadingStatus::Stale,
            Some(Runner(RunnerState::Running(_))) => ReadingStatus::Running,
            Some(Runner(RunnerState::Ready(_))) => ReadingStatus::Ready,
        }
    }

    pub fn object_reading_ready(&self) -> bool {
        self.object_reading_status() == ReadingStatus::Ready
    }

    pub fn object_reading_saturated(&self) -> bool {
        matches!(&self.object_reading, Some(Runner(RunnerState::Running(job))) if job.run.saturated())
    }

    pub fn object_reading_info(&self) -> Option<ReadingInfo> {
        self.object_reading.as_ref().map(Runner::info)
    }

    pub fn object_reading_storage_bytes(&self) -> u64 {
        self.object_reading.as_ref().map_or(0, Runner::storage_bytes)
    }

    pub fn outline_map_storage_bytes(&self) -> u64 {
        self.outline_map_job.as_ref().map_or(0, OutlineJob::storage_bytes)
    }

    pub(crate) fn outline_map_in_flight(&self) -> bool {
        match self.outline_map_job.as_ref().map(|job| &job.state) {
            Some(OutlineState::Running(job)) => job.run.in_flight() > 0,
            Some(OutlineState::Readback(..)) => true,
            Some(OutlineState::Done) | None => !self.device_lost && self.outline_map_reservation.strong_count() > 0,
        }
    }

    pub(crate) fn outline_map_readback_ready(&self) -> bool {
        self.outline_map_ready.is_some()
            || self.outline_map_job.as_ref().is_some_and(OutlineJob::readback_ready)
    }

    pub(crate) fn refuse_failed_object_network(&mut self) -> bool {
        let failed = pipelines(&self.device).paint_failed();
        if failed {
            self.object_reading = None;
            self.outline_map_job = None;
            self.outline_map_ready = None;
            self.factory.refuse_object_network();
        }
        failed
    }

    pub fn step_object_reading(&mut self) -> Result<ReadingStatus, GpuRasterError> {
        self.step_object_reading_with(compile::Class::Visible)
    }

    fn step_object_reading_with(&mut self, class: compile::Class) -> Result<ReadingStatus, GpuRasterError> {
        let Some(runner) = self.object_reading.take() else {
            return Ok(ReadingStatus::Empty);
        };
        if runner.revision_stale(self.artwork_revision) {
            self.object_reading = match runner.0 {
                RunnerState::Running(_) => None,
                RunnerState::Ready(r) => Some(Runner(RunnerState::Ready(r))),
            };
            return Ok(ReadingStatus::Stale);
        }
        let job = match runner.0 {
            RunnerState::Ready(r) => {
                self.object_reading = Some(Runner(RunnerState::Ready(r)));
                return Ok(ReadingStatus::Ready);
            }
            RunnerState::Running(job) => job,
        };
        let (job, outcome) = self.step_reading_job(job, class, "object network reading");
        match outcome {
            Ok(Some(submission)) => {
                self.object_reading = Some(Runner(RunnerState::Ready(job.finish(submission))));
                Ok(ReadingStatus::Ready)
            }
            Ok(None) => {
                self.object_reading = Some(Runner(RunnerState::Running(job)));
                Ok(ReadingStatus::Running)
            }
            Err(err) => {
                self.object_reading = Some(Runner(RunnerState::Running(job)));
                Err(err)
            }
        }
    }

    pub(super) fn step_reading_job(
        &mut self,
        mut job: Box<ReadingJob>,
        class: compile::Class,
        label: &'static str,
    ) -> (Box<ReadingJob>, Result<Option<Submission>, GpuRasterError>) {
        if matches!(job.run.steps.front(), Some(Step::Clear { .. } | Step::PreprocessTile { .. })) {
            return self.step_job_tiles(job, class, label);
        }
        let progress = {
            let dummy = job.run.pipelines.dummy.clone();
            let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
            match job.run.step_work(self, class, &bufs, label, job.reservation.clone()) {
                Ok(p) => p,
                Err(err) => return (job, Err(err)),
            }
        };
        if let Some(p) = progress {
            self.metrics.command_passes += p.command_passes;
            job.completed_passes += p.completed_steps;
            job.release_done_scratch();
            if p.done {
                return (job, Ok(Some(p.submission)));
            }
        }
        (job, Ok(None))
    }

    fn step_job_tiles(
        &mut self,
        mut job: Box<ReadingJob>,
        class: compile::Class,
        label: &'static str,
    ) -> (Box<ReadingJob>, Result<Option<Submission>, GpuRasterError>) {
        let Some(allowance) = job.wait.eligible(self) else {
            return (job, Ok(None));
        };
        let rate = match job.run.ready_to_step(&self.compilation, class) {
            Ok(Some(rate)) => rate,
            Ok(None) => return (job, Ok(None)),
            Err(err) => return (job, Err(err)),
        };
        let mut encoder = CommandEncoder::new(
            &self.device,
            &wgpu::CommandEncoderDescriptor { label: Some(label) },
        );
        if let Some(reservation) = &job.reservation { encoder.hold(reservation.clone()); }
        if job.frame.is_some()
            && let Err(err) = self.drain_image_decodes(&mut encoder)
        {
            if encoder.has_work() {
                self.uploads.finish(&encoder);
                encoder.submit(&self.queue);
            }
            return (job, Err(err));
        }

        let mut encoded_work = 0.0f64;
        let mut encoded_secs = 0.0f64;
        let mut dispatches = 0usize;
        let mut encoded_any = false;
        let mut has_tile = false;
        let mut wait = None;

        while let Some(front) = job.run.steps.front() {
            match front {
                Step::Clear { dst, size } => {
                    let (dst, size) = (*dst, *size);
                    job.run.steps.pop_front();
                    let dummy = job.run.pipelines.dummy.clone();
                    let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
                    encoder.clear_buffer(bufs[dst], 0, Some(size));
                    if let Some(accum) = &job.small_accum {
                        encoder.clear_buffer(accum, 0, None);
                    }
                }
                Step::PreprocessTile { tx0, ty0, tw, th } => {
                    if encoded_any && encoded_secs >= TARGET_SUB_SECS {
                        break;
                    }
                    let (tx0, ty0, tw, th) = (*tx0, *ty0, *tw, *th);
                    let tile_work = 0.02 + 0.095 * (f64::from(tw) * f64::from(th)) / f64::from(PAGE_SIZE * PAGE_SIZE);
                    let tile_secs = PASS_OVERHEAD_SECS + tile_work / rate;
                    if encoded_any && tile_secs > (TARGET_SUB_SECS - encoded_secs).max(0.0) {
                        break;
                    }
                    let frame = match job.frame.clone() {
                        Some(frame) => frame,
                        None => return (job, Err(GpuRasterError::InvalidExtent)),
                    };
                    let view = frame.scene.view();
                    let scoped_view = match &job.scope {
                        Some(scope) => view.with_scope(scope),
                        None => view.with_scope(&frame.scope),
                    };
                    let packet = FramePacket { scene: scoped_view, ..frame.packet(self.document_extent) };
                    let rect = PixelRect::new(
                        job.region[0] + tx0,
                        job.region[1] + ty0,
                        job.region[0] + tx0 + tw,
                        job.region[1] + ty0 + th,
                    );
                    let tile = match job.capture.region(self, packet, rect, [PAGE_SIZE; 2], &mut encoder) {
                        Ok(tile) => tile,
                        Err(GpuRasterError::Waiting(waiting)) => {
                            let attempt = if encoded_any { frame_demand::Allowance::Fresh } else { allowance };
                            wait = Some(frame_demand::UnitWait::parked(waiting.need().clone(), attempt));
                            break;
                        }
                        Err(GpuRasterError::NotReady | GpuRasterError::NotPublished) => {
                            let producer = job.capture.awaiting().unwrap_or_else(|| frame_demand::Producer::decode(self));
                            wait = Some(frame_demand::UnitWait::input(producer));
                            break;
                        }
                        Err(err) => {
                            if encoder.has_work() {
                                self.uploads.finish(&encoder);
                                encoder.submit(&self.queue);
                            }
                            return (job, Err(err));
                        }
                    };
                    job.run.steps.pop_front();
                    let [_, _, src_w, src_h] = job.region;
                    let [ww, hh] = job.valid;
                    let bilinear = src_w.max(src_h) <= IMG_SIZE;
                    let (dx0, dx1) = preprocess_dst_range(tx0, tw, src_w, ww, bilinear);
                    let (dy0, dy1) = preprocess_dst_range(ty0, th, src_h, hh, bilinear);
                    if dx1 > dx0 && dy1 > dy0 {
                        let params = Params {
                            size: [IMG_SIZE, ww, hh, src_w | (src_h << 16)],
                            aux: [tx0 | (ty0 << 16), tw | (th << 16), dx0 | (dy0 << 16), u32::from(bilinear)],
                            ..Default::default()
                        };
                        job.run.pipelines.encode(
                            &self.device,
                            &mut encoder,
                            Dispatch {
                                key: PipeKey::PreprocessTile,
                                params,
                                inputs: [None, None, None],
                                output: job.scratch[R_A].as_ref().unwrap(),
                                texture: Some(&tile.view),
                                groups: [(dx1 - dx0).div_ceil(8), (dy1 - dy0).div_ceil(8)],
                            },
                        );
                    }
                    if let Some(accum) = &job.small_accum {
                        let [sw, sh] = job.small_extent;
                        let (sdx0, sdx1) = preprocess_dst_range(tx0, tw, src_w, sw, false);
                        let (sdy0, sdy1) = preprocess_dst_range(ty0, th, src_h, sh, false);
                        if sdx1 > sdx0 && sdy1 > sdy0 {
                            let snap = job.run.pipelines.snap(&self.device);
                            snap.dispatch(&self.device, &mut encoder, SnapDispatch {
                                entry: "accum_small_rgb",
                                params: Params {
                                    size: [sw, sh, src_w, src_h],
                                    aux: [tx0 | (ty0 << 16), tw | (th << 16), sdx0 | (sdy0 << 16), 0],
                                    ..Default::default()
                                },
                                in0: None,
                                in1: None,
                                out0: Some(accum),
                                out1: None,
                                texture: Some(&tile.view),
                                grid: DispatchGrid::Direct([(sdx1 - sdx0).div_ceil(8), (sdy1 - sdy0).div_ceil(8)]),
                            });
                        }
                    } else if let Some(rgb) = &job.small_rgb {
                        let snap = job.run.pipelines.snap(&self.device);
                        snap.dispatch(&self.device, &mut encoder, SnapDispatch {
                            entry: "copy_small_rgb",
                            params: Params {
                                size: [src_w, src_h, tx0, ty0],
                                aux: [tw, th, 0, 0],
                                ..Default::default()
                            },
                            in0: None,
                            in1: None,
                            out0: Some(rgb),
                            out1: None,
                            texture: Some(&tile.view),
                            grid: DispatchGrid::Direct([tw.div_ceil(8), th.div_ceil(8)]),
                        });
                    }
                    job.completed_passes += 1;
                    encoded_work += tile_work;
                    encoded_secs += tile_secs;
                    dispatches += 1;
                    encoded_any = true;
                    has_tile = true;
                }
                _ => break,
            }
        }

        if !matches!(job.run.steps.front(), Some(Step::Clear { .. } | Step::PreprocessTile { .. }))
            && let Some(accum) = job.small_accum.take()
            && let Some(rgb) = &job.small_rgb
        {
            let [sw, sh] = job.small_extent;
            let snap = job.run.pipelines.snap(&self.device);
            snap.dispatch(&self.device, &mut encoder, SnapDispatch {
                entry: "finalize_small_rgb",
                params: Params { size: [sw, sh, 0, 0], ..Default::default() },
                in0: Some(&accum),
                in1: None,
                out0: Some(rgb),
                out1: None,
                texture: None,
                grid: DispatchGrid::Direct([sw.div_ceil(8), sh.div_ceil(8)]),
            });
        }

        if !has_tile && wait.is_none() {
            let dummy = job.run.pipelines.dummy.clone();
            let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
            let ctx = EncodeCtx { device: &self.device, pipelines: &job.run.pipelines, weights: &job.run.weights.buffer, bufs: &bufs };
            let stats = encode_steps(&ctx, &mut job.run.steps, &mut encoder, rate);
            encoded_work += stats.work;
            dispatches += stats.dispatches;
            job.completed_passes += stats.completed_steps;
        }

        job.wait = wait.unwrap_or_default();
        if encoder.has_work() {
            self.uploads.finish(&encoder);
            if let Some(reservation) = &job.reservation { encoder.hold(reservation.clone()); }
            let (submission, command_passes) = job.run.submit(&self.queue, encoder, encoded_work, dispatches, !has_tile);
            self.metrics.command_passes += command_passes;
            job.release_done_scratch();
            if job.run.steps.is_empty() && matches!(job.wait, frame_demand::UnitWait::Ready(_)) {
                return (job, Ok(Some(submission)));
            }
        }
        (job, Ok(None))
    }

    pub(crate) fn resolve_snap_frame(
        &self,
        source: &layer_render::RegionSource,
    ) -> Option<(layer_render::RegionSource, Arc<artwork::Frame>, Option<SceneScope>)> {
        let base_frame = self.artwork_frame.as_ref()?;
        let (resolved, frame, scope) = match source {
            layer_render::RegionSource::Scene { snapshot, scope } => {
                let mut f = (**base_frame).clone();
                f.scene = snapshot.clone();
                (source.clone(), Arc::new(f), Some(scope.clone()))
            }
            layer_render::RegionSource::Composite => (
                layer_render::RegionSource::Scene { snapshot: base_frame.scene.clone(), scope: SceneScope::All },
                base_frame.clone(),
                Some(SceneScope::All),
            ),
            layer_render::RegionSource::Source(target) => {
                let scope = SceneScope::Raw(*target);
                (
                    layer_render::RegionSource::Scene { snapshot: base_frame.scene.clone(), scope: scope.clone() },
                    base_frame.clone(),
                    Some(scope),
                )
            }
            layer_render::RegionSource::Objects(id) => {
                let scope = SceneScope::RawObjects(*id);
                (
                    layer_render::RegionSource::Scene { snapshot: base_frame.scene.clone(), scope: scope.clone() },
                    base_frame.clone(),
                    Some(scope),
                )
            }
            _ => return None,
        };
        Some((resolved, frame, scope))
    }

    pub(crate) fn outline_map_device_lost(&mut self) -> bool {
        if !(self.device_lost || self.device.loss().error().is_some()) { return false; }
        self.outline_map_wish = None;
        self.outline_map_job = None;
        self.outline_map_ready = None;
        true
    }

    fn selection_paint_active(&self) -> bool {
        self.selection_painter.as_ref().is_some_and(|p| p.active.is_some())
    }

    pub(crate) fn set_outline_map_wish(&mut self, wish: Option<&layer_render::OutlineMapWish>) {
        if self.outline_map_device_lost() { return; }
        if !self.outline_map_wish.as_ref().zip(wish).is_some_and(|(old, new)| old.same_target(new)) {
            self.outline_map_job = None;
            self.outline_map_ready = None;
        }
        self.outline_map_wish = wish.cloned();
    }

    pub(crate) fn take_outline_map_ready(&mut self) -> Option<layer_render::OutlineMap> {
        if self.outline_map_device_lost() { return None; }
        self.poll_outline_readback();
        self.outline_map_ready.take()
    }

    fn eval_matches(&self, frame_eval: Option<&Arc<artwork::Frame>>) -> bool {
        frame_eval.zip(self.artwork_frame.as_ref()).is_none_or(|(old_f, new_f)| {
            old_f.same_evaluation(new_f.packet(self.document_extent))
        })
    }

    fn poll_outline_readback(&mut self) {
        if !matches!(&self.outline_map_job, Some(OutlineJob { state: OutlineState::Readback(_, _, rx), .. }) if rx.arrived()) {
            return;
        }
        let Some(OutlineJob { frame_eval, state: OutlineState::Readback(valid, staging, rx) }) = self.outline_map_job.take() else { return; };
        drop(staging);
        if let Some(Ok(bytes)) = rx.take()
            && let Some(wish) = &self.outline_map_wish
            && self.eval_matches(frame_eval.as_ref())
        {
            let ([rx0, ry0, rw, rh], [ww, hh]) = (wish.region, valid);
            if let Some(map) = layer_render::EdgeMap::new(bytes, ww, hh, [rx0 as f32, ry0 as f32], [ww as f32 / rw as f32, hh as f32 / rh as f32]) {
                self.outline_map_ready = Some(layer_render::OutlineMap { source: wish.source.clone(), map: Arc::new(map) });
            }
        }
        self.outline_map_job = Some(OutlineJob::done(frame_eval));
    }

    fn outline_map_active_wish(&self) -> Option<&layer_render::OutlineMapWish> {
        if self.device_lost || self.region_pending() || self.selection_paint_active()
            || !self.compilation.is_idle() || self.compilation.check().is_err()
            || matches!(&self.object_reading, Some(Runner(RunnerState::Running(_))))
        {
            return None;
        }
        let wish = self.outline_map_wish.as_ref()?;
        let extent_matches = !matches!(&wish.source, layer_render::RegionSource::Scene { snapshot, .. } if snapshot.view().composition().size != self.document_extent);
        (!wish.paused && extent_matches && self.factory.object_weights().is_some_and(|w| w.has_outline())
            && self.factory.snap_selection_available(self.document_extent) && self.artwork_frame.is_some())
            .then_some(wish)
    }

    fn outline_job_matches(&self) -> bool {
        self.outline_map_job.as_ref().is_some_and(|job| self.eval_matches(job.frame_eval.as_ref()))
    }

    fn reading_job_demand(&self, job: &ReadingJob, class: compile::Class) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding};
        if matches!(job.run.pipelines_ready(&self.compilation, class), Ok(false)) {
            return Some(Outstanding::Blocked(Input::Compile));
        }
        if job.run.saturated() {
            if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
            if job.run.saturated() { return Some(Outstanding::Blocked(Input::Gpu)); }
        }
        if !matches!(job.wait, frame_demand::UnitWait::Ready(_)) { return job.wait.demand(self); }
        if self.image_decode_waiting() { return Some(Outstanding::Blocked(Input::Decode)); }
        Some(Outstanding::Runnable)
    }

    pub(crate) fn outline_map_outstanding(&self) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding};
        if self.outline_map_ready.is_some() { return Some(Outstanding::Runnable); }
        if self.outline_map_wish.is_none() && self.outline_map_job.is_none() { return None; }
        if let Some(OutlineJob { state: OutlineState::Readback(_, _, rx), .. }) = &self.outline_map_job {
            if rx.arrived() { return Some(Outstanding::Runnable); }
            if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
            return Some(if rx.arrived() { Outstanding::Runnable } else { Outstanding::Blocked(Input::Gpu) });
        }
        if pipelines(&self.device).outline_failed() {
            return self.outline_map_job.as_ref().is_some_and(|job| !matches!(job.state, OutlineState::Done)).then_some(Outstanding::Runnable);
        }
        self.outline_map_active_wish()?;
        if self.outline_map_job.is_none() && self.outline_map_reservation.strong_count() > 0 {
            if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
            return Some(if self.outline_map_reservation.strong_count() > 0 { Outstanding::Blocked(Input::Gpu) } else { Outstanding::Runnable });
        }
        if !self.outline_job_matches() { return Some(Outstanding::Runnable); }
        match &self.outline_map_job.as_ref()?.state {
            OutlineState::Done | OutlineState::Readback(..) => None,
            OutlineState::Running(job) => self.reading_job_demand(job, startup::OTHER),
        }
    }

    pub(crate) fn prefetch_outline_map(&mut self, busy_interactive: bool) -> Result<(), GpuRasterError> {
        if self.outline_map_wish.is_none() && self.outline_map_job.is_none() { return Ok(()); }
        self.poll_outline_readback();
        if pipelines(&self.device).outline_failed() { self.outline_map_job = None; return Ok(()); }
        if busy_interactive || self.object_reading_outstanding().is_some() || self.outline_map_ready.is_some() { return Ok(()); }
        let Some(wish) = self.outline_map_active_wish().cloned() else { return Ok(()); };
        let Some(weights) = self.factory.object_weights().filter(|w| w.has_outline()) else { return Ok(()); };
        if !self.outline_job_matches() { self.outline_map_job = None; }
        let (job, frame_eval) = match self.outline_map_job.take() {
            Some(job @ OutlineJob { state: OutlineState::Readback(..) | OutlineState::Done, .. }) => {
                self.outline_map_job = Some(job);
                return Ok(());
            }
            Some(OutlineJob { frame_eval, state: OutlineState::Running(job) }) => (job, frame_eval),
            None => {
                if self.outline_map_reservation.strong_count() > 0 { return Ok(()); }
                let ([rx0, ry0, rw, rh], [doc_w, doc_h]) = (wish.region, self.document_extent);
                let sizes = ReadingSizes::for_elem(pipelines(&self.device).elem_bytes());
                let capture_page = crate::texture_bytes_for(wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 }, 1, wgpu::TextureDimension::D2, self.device.working_format());
                let budget = self.factory.memory_budget();
                let reservation = (rw > 0 && rh > 0 && rx0.saturating_add(rw) <= doc_w && ry0.saturating_add(rh) <= doc_h)
                    .then(|| budget.admit_covered_import(sizes.outline_peak() + capture_page)).flatten();
                let Some(reservation) = reservation else {
                    self.outline_map_job = Some(OutlineJob::done(self.artwork_frame.clone()));
                    return Ok(());
                };
                let Some((resolved, frame, scope)) = self.resolve_snap_frame(&wish.source) else { return Ok(()); };
                let cfg = ReadingConfig { revision: self.artwork_revision, region: wish.region, scope, source: Some(resolved), frame: Some(frame), want_small_rgb: false, outline: true };
                match ReadingJob::new_with_config(&self.device, weights, cfg) {
                    Ok(mut job) => {
                        let (hold, retired) = hold_reservation(reservation);
                        self.outline_map_reservation = retired;
                        job.reservation = Some(hold);
                        job.capture.image_limit = Some(budget.import_headroom_bytes().min(256 * 1024 * 1024));
                        let eval = job.frame_eval.clone();
                        (Box::new(job), eval)
                    }
                    Err(_) => { self.outline_map_job = Some(OutlineJob::done(self.artwork_frame.clone())); return Ok(()); }
                }
            }
        };

        let (mut job, outcome) = self.step_reading_job(job, startup::OTHER, "object network outline");
        match outcome {
            Ok(Some(_submission)) => {
                let valid = job.valid;
                let n_bytes = (valid[0] * valid[1]) as usize;
                let copy_size = u64::from((valid[0] * valid[1]).div_ceil(4)) * 4;
                let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("object network outline readback"), size: copy_size,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
                });
                let mut encoder = CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some("object network outline copy") });
                encoder.copy_buffer_to_buffer(job.scratch[R_A].as_ref().unwrap(), 0, &staging, 0, copy_size);
                let readback_hold = job.reservation.take();
                let (tx, rx) = frame_demand::Delivery::channel(self.device.loss());
                crate::raster::map_then(&self.device, Some(&encoder), &staging, copy_size, move |bytes| Ok(Arc::from(&bytes[..n_bytes])), move |result| { drop(readback_hold); let _ = tx.send(result); });
                encoder.submit(&self.queue);
                self.outline_map_job = Some(OutlineJob { frame_eval, state: OutlineState::Readback(valid, staging, rx) });
            }
            Ok(None) if matches!(job.wait, frame_demand::UnitWait::Parked(_)) => {
                self.outline_map_job = Some(OutlineJob::done(frame_eval));
            }
            Ok(None) | Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished) => {
                self.outline_map_job = Some(OutlineJob { frame_eval, state: OutlineState::Running(job) });
            }
            Err(_) => {
                if !self.refuse_failed_object_network() { self.outline_map_job = Some(OutlineJob::done(frame_eval)); }
            }
        }
        Ok(())
    }

    pub(crate) fn set_object_reading_source(&mut self, source: Option<&layer_render::RegionSource>) {
        self.object_reading_prepared = source.cloned();
        let Some(src) = source else {
            if matches!(&self.object_reading, Some(runner @ Runner(RunnerState::Running(_))) if runner.has_source()) {
                self.object_reading = None;
            }
            return;
        };
        if let Some((resolved, _, _)) = self.resolve_snap_frame(src)
            && let Some(runner) = &self.object_reading
            && runner.has_source()
            && matches!(runner.0, RunnerState::Running(_))
            && !runner.matches_source(self, &resolved, self.document_extent)
        {
            self.object_reading = None;
        }
    }

    pub(crate) fn object_reading_in_flight(&self) -> bool {
        matches!(&self.object_reading, Some(Runner(RunnerState::Running(job))) if job.run.in_flight() > 0)
    }

    fn ensure_snap_reading_started(
        &mut self,
        source: &layer_render::RegionSource,
        extent: [u32; 2],
    ) -> Result<bool, GpuRasterError> {
        let Some((resolved, frame, scope)) = self.resolve_snap_frame(source) else {
            return Err(if self.artwork_frame.is_none() {
                GpuRasterError::NotReady
            } else {
                GpuRasterError::InvalidExtent
            });
        };
        if self.object_reading.as_ref().is_some_and(|r| r.matches_source(self, &resolved, extent)) {
            return Ok(true);
        }
        let Some(weights) = self.factory.object_weights() else {
            return Ok(false);
        };
        let job = ReadingJob::new_with_config(
            &self.device,
            weights,
            ReadingConfig {
                revision: self.artwork_revision,
                region: [0, 0, extent[0], extent[1]],
                scope,
                source: Some(resolved),
                frame: Some(frame),
                want_small_rgb: true,
                outline: false,
            },
        )?;
        self.object_reading = Some(Runner(RunnerState::Running(Box::new(job))));
        Ok(true)
    }

    pub(super) fn ensure_and_step_snap_reading(
        &mut self,
        source: &layer_render::RegionSource,
        extent: [u32; 2],
    ) -> Result<ReadingStatus, GpuRasterError> {
        if !self.ensure_snap_reading_started(source, extent)? {
            return Ok(ReadingStatus::Empty);
        }
        self.step_object_reading_with(compile::Class::Visible)
    }

    pub(super) fn snap_reading_small_rgb(
        &self,
        source: &layer_render::RegionSource,
        extent: [u32; 2],
    ) -> Option<(wgpu::Buffer, [u32; 2])> {
        let (resolved, _, _) = self.resolve_snap_frame(source)?;
        let runner = self.object_reading.as_ref()?;
        if !runner.matches_source(self, &resolved, extent) {
            return None;
        }
        let Runner(RunnerState::Ready(rd)) = runner else {
            return None;
        };
        Some((rd.small_rgb.as_ref()?.clone(), rd.small_extent))
    }

    pub(super) fn snap_reading_demand(
        &self,
        source: &layer_render::RegionSource,
        extent: [u32; 2],
    ) -> Option<frame_demand::Outstanding> {
        self.reading_demand_for(source, extent, startup::BRUSH, true)
    }

    pub(crate) fn object_reading_outstanding(&self) -> Option<frame_demand::Outstanding> {
        if self.region_pending() || self.selection_paint_active() || !self.compilation.is_idle() || self.compilation.check().is_err() {
            return None;
        }
        let prepared = self.object_reading_prepared.as_ref()?;
        if !self.factory.object_weights_loaded()
            || !self.factory.snap_selection_available(self.document_extent)
            || self.artwork_frame.is_none()
        {
            return None;
        }
        self.reading_demand_for(prepared, self.document_extent, startup::OTHER, false)
    }

    fn reading_demand_for(
        &self,
        source: &layer_render::RegionSource,
        extent: [u32; 2],
        class: compile::Class,
        active: bool,
    ) -> Option<frame_demand::Outstanding> {
        if !self.factory.object_weights_loaded() { return None; }
        let (resolved, _, _) = self.resolve_snap_frame(source)?;
        match &self.object_reading {
            Some(runner) if runner.matches_source(self, &resolved, extent) => match &runner.0 {
                RunnerState::Ready(_) => active.then_some(frame_demand::Outstanding::Runnable),
                RunnerState::Running(job) => self.reading_job_demand(job, class),
            },
            _ => Some(frame_demand::Outstanding::Runnable),
        }
    }

    pub(crate) fn object_prefetch_outstanding(&self) -> Option<frame_demand::Outstanding> {
        self.object_reading_outstanding().or_else(|| self.outline_map_outstanding())
    }
    pub fn object_prefetch_runnable(&self) -> bool {
        self.object_prefetch_outstanding() == Some(frame_demand::Outstanding::Runnable)
    }
    pub fn step_object_prefetch(&mut self) -> Result<(), GpuRasterError> {
        self.prefetch_object_reading(false)?;
        self.prefetch_outline_map(false)?;
        self.refresh_memory_limits();
        self.refresh_storage_metrics();
        Ok(())
    }

    pub(crate) fn prefetch_object_reading(&mut self, busy_interactive: bool) -> Result<(), GpuRasterError> {
        if busy_interactive
            || self.region_pending()
            || self.selection_paint_active()
            || !self.compilation.is_idle()
            || self.compilation.check().is_err()
            || !self.factory.object_weights_loaded()
        {
            return Ok(());
        }
        let Some(prepared) = self.object_reading_prepared.clone() else {
            return Ok(());
        };
        if !self.factory.snap_selection_available(self.document_extent) {
            return Ok(());
        }
        let result = self.prepare_snap()
            .and_then(|()| self.ensure_snap_reading_started(&prepared, self.document_extent))
            .and_then(|started| if started { self.step_object_reading_with(startup::OTHER).map(|_| ()) } else { Ok(()) });
        match result {
            Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished | GpuRasterError::ExtentUnsupported) => Ok(()),
            Err(_) if self.refuse_failed_object_network() => Ok(()),
            result => result,
        }
    }
}

pub(super) fn pipeline_keys(weights: &Weights, elem_bytes: u64) -> Result<Vec<PipeKey>, GpuRasterError> {
    let mut steps = VecDeque::new();
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, elem_bytes), false, [IMG_SIZE, IMG_SIZE])?;
    let mut keys = vec![PipeKey::PreprocessTile, PipeKey::FinalizeImage];
    steps.iter().for_each(|step| step.push_keys(&mut keys));
    Ok(keys)
}
