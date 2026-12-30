use super::answer::{AnswerJob, AnswerStep, DecodeRequest, PreviousMask, PromptPoint, answer_working_bytes};
use super::steps::{
    ACT_GELU, ACT_NONE, Builder, ConvOp, ConvTOp, DenseOp, Dispatch, DwOp, EncodeCtx, LN2D_EPS,
    LN_EPS, LnOp, PASS_NOMINAL_MS, PIECES_IN_FLIGHT, PipeKey, Pipelines, RES_NONE, RES_POST_ACT, RES_PRE_ACT,
    SimpleOp, Slot, Step, StepRunner, WindowAttnOp, WorkKind, encode_steps,
    pad_to_window, pipelines,
};
use super::weights::{
    EMB_DIM, GUESSES, OUTLINE_CELLS_C, OUTLINE_FINE_C, OUTLINE_MEDIUM_C, PATCH0_C, STAGE_DEPTHS, TensorMap,
    STAGE_HEADS, STAGE_WINS, UP0_C, UP3_C, WIDTHS, Weights, small_shape,
};
use crate::{
    FramePacket, GpuRasterError, PAGE_SIZE, PipelineDevice, PixelRect, SceneScope, WgpuRasterizer,
    analysis_compute::{Params, buffer},
    artwork, compile, frame_demand, startup,
    submission::{CommandEncoder, Submission},
};
use std::collections::VecDeque;
use std::sync::Arc;
use wgpu::util::DeviceExt;

const KEPT_LOOK_READINGS: usize = 8;
const LARGE_LOOK_SIDE: u32 = 384;
const LOOK_CAPTURE_LIMIT: u64 = 256 * 1024 * 1024;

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

const TILE_NOMINAL_MS: f64 = 1.3;

fn mbconv_strip_h(s4: u32) -> u32 { (s4 / 3).clamp(1, 64) }

impl ReadingSizes {
    pub(super) fn for_elem(eb: u64, dims: [u32; 2]) -> Self {
        let (d2, d4, d8, d16) = (dims.map(|d| d / 2), dims.map(|d| d / 4), dims.map(|d| d / 8), dims.map(|d| d / 16));
        let area = |[w, h]: [u32; 2]| u64::from(w) * u64::from(h);
        let strip_h = mbconv_strip_h(d4[1]);
        let mut a = (area(dims) * 16)
            .max(u64::from((PAGE_SIZE.div_ceil(2) * 4).next_multiple_of(256)) * u64::from(PAGE_SIZE.div_ceil(2)))
            .max(area(d2) * u64::from(PATCH0_C) * eb)
            .max(u64::from((strip_h + 2).min(d4[1])) * u64::from(d4[0]) * u64::from(WIDTHS[0] * 4) * eb)
            .max(area(d4) * u64::from(WIDTHS[1]) * eb);
        let mut b = (area(dims) * 4 * eb)
            .max(u64::from(strip_h) * u64::from(d4[0]) * u64::from(WIDTHS[0] * 4) * eb)
            .max(area(d8) * u64::from(WIDTHS[1] * 4) * eb);
        let mut x = area(d4) * u64::from(WIDTHS[0]) * eb;
        for (stage, st) in [d8, d16, d16].into_iter().enumerate() {
            let (win, c) = (STAGE_WINS[stage], WIDTHS[stage + 1]);
            let (padded, n_tok) = (area(st.map(|s| pad_to_window(s, win))), win * win);
            a = a.max(padded * u64::from(c) * eb).max(u64::from(n_tok) * u64::from(n_tok.div_ceil(4)) * 16);
            b = b.max(padded * u64::from(3 * c) * eb).max(area(st) * u64::from(4 * c) * eb);
            x = x.max(padded * u64::from(c) * eb);
        }
        let emb = area(d16) * u64::from(EMB_DIM) * eb;
        let skip4 = area(d4) * u64::from(UP3_C) * eb;
        let skip8 = area(d8) * u64::from(UP0_C) * eb;
        let fine = area(d4) * u64::from(OUTLINE_FINE_C) * eb;
        let medium = area(d8) * u64::from(OUTLINE_MEDIUM_C) * eb;
        Self { a: a.max(emb).max(fine), b: b.max(emb).max(fine), x, emb, skip4, skip8, fine, medium }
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
    [w, h]: [u32; 2],
    c: u32,
    slots: [Slot; 2],
) -> Result<(), GpuRasterError> {
    let [src, dst] = slots;
    let conv1 = b.pair(&format!("{prefix}.conv1"))?;
    let conv2 = b.pair(&format!("{prefix}.conv2"))?;
    let conv3 = b.pair(&format!("{prefix}.conv3"))?;
    let hidden = c * 4;
    let strip_h = mbconv_strip_h(h);
    let mut y0 = 0u32;
    while y0 < h {
        let cur_h = (h - y0).min(strip_h);
        let top_halo = u32::from(y0 > 0);
        let bot_halo = u32::from(y0 + cur_h < h);
        let y_in0 = y0 - top_halo;
        let h_in = cur_h + top_halo + bot_halo;
        b.dense(
            h_in * w,
            DenseOp {
                pair: conv1, n: hidden, k: c, act: ACT_GELU, res: RES_NONE,
                crop_in: false, in_off: y_in0 * w, out_off: 0, out_w: 0, in_w: 0,
                in0: src, in2: None, out: R_A,
            },
        );
        b.dw(DwOp {
            pair: conv2, h_in, w_in: w, h_out: cur_h, w_out: w,
            ch: hidden, stride: 1, act: ACT_GELU, top_halo, in0: R_A, out: R_B,
        });
        b.dense(
            cur_h * w,
            DenseOp {
                pair: conv3, n: c, k: hidden, act: ACT_GELU, res: RES_PRE_ACT,
                crop_in: false, in_off: 0, out_off: y0 * w, out_w: 0, in_w: 0,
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
    [w, h]: [u32; 2],
    [c_in, c_out, stride]: [u32; 3],
    slots: [Slot; 2],
) -> Result<(), GpuRasterError> {
    let ([src, dst], [ow, oh]) = (slots, [w / stride, h / stride]);
    b.linear(&format!("{prefix}.conv1"), [w * h, c_out, c_in], ACT_GELU, src, R_A)?;
    b.dw(DwOp {
        pair: b.pair(&format!("{prefix}.conv2"))?, h_in: h, w_in: w,
        h_out: oh, w_out: ow, ch: c_out, stride, act: ACT_GELU,
        top_halo: 0, in0: R_A, out: R_B,
    });
    b.linear(&format!("{prefix}.conv3"), [ow * oh, c_out, c_out], ACT_NONE, R_B, dst)?;
    Ok(())
}

fn push_block(
    b: &mut Builder<'_>,
    prefix: &str,
    [w, h]: [u32; 2],
    [c, heads, win]: [u32; 3],
    slots: [Slot; 2],
    a_bytes: u64,
) -> Result<(), GpuRasterError> {
    let ([src, mid], [wp, hp], mlp_hidden) = (slots, [pad_to_window(w, win), pad_to_window(h, win)], c * 4);

    b.norm(LnOp {
        norm: b.norm_pair(&format!("{prefix}.attn.norm"))?, h_in: h, w_in: w,
        h_out: hp, w_out: wp, ch: c, act: ACT_NONE, eps: LN_EPS,
        in0: src, in2: None, out: R_A,
    });
    b.linear(&format!("{prefix}.attn.qkv"), [wp * hp, 3 * c, c], ACT_NONE, R_A, R_B)?;
    b.window_attn(
        WindowAttnOp {
            dims: [w, h], padded: [wp, hp], win, heads, hd4: (c / heads) / 4,
            bias_v2: b.get(&format!("{prefix}.attn.bias"))?.data_v2(),
            qkv: R_B, scores: R_A, out: mid,
        },
        a_bytes,
    );
    b.dense(
        w * h,
        DenseOp {
            pair: b.pair(&format!("{prefix}.attn.proj"))?, n: c, k: c, act: ACT_NONE,
            res: RES_POST_ACT, crop_in: true, in_off: 0, out_off: 0,
            out_w: w, in_w: wp, in0: mid, in2: Some(src), out: R_A,
        },
    );
    b.dw(DwOp {
        pair: b.pair(&format!("{prefix}.local_conv"))?, h_in: h, w_in: w,
        h_out: h, w_out: w, ch: c, stride: 1, act: ACT_NONE,
        top_halo: 0, in0: R_A, out: mid,
    });
    b.norm_same(&format!("{prefix}.mlp.norm"), [h, w, c], ACT_NONE, LN_EPS, (mid, None, R_A))?;
    b.linear(&format!("{prefix}.mlp.fc1"), [w * h, mlp_hidden, c], ACT_GELU, R_A, R_B)?;
    b.dense(
        w * h,
        DenseOp {
            pair: b.pair(&format!("{prefix}.mlp.fc2"))?, n: c, k: mlp_hidden, act: ACT_NONE,
            res: RES_POST_ACT, crop_in: false, in_off: 0, out_off: 0, out_w: 0, in_w: 0,
            in0: R_B, in2: Some(mid), out: src,
        },
    );
    Ok(())
}

pub(super) fn push_neural_steps(b: &mut Builder<'_>, side: u32, dims: [u32; 2], outline: bool, valid: [u32; 2]) -> Result<(), GpuRasterError> {
    let ([w, h], [w2, h2], [w4, h4], [w8, h8], [w16, h16]) = (dims, dims.map(|d| d / 2), dims.map(|d| d / 4), dims.map(|d| d / 8), dims.map(|d| d / 16));
    let a_bytes = ReadingSizes::for_elem(b.elem_bytes, dims).a;
    if !outline {
        b.simple(
            SimpleOp {
                key: PipeKey::PromptPeGrid,
                size: [EMB_DIM / 4, w16, h16, side / 16],
                aux: [b.get("prompt.pe_gaussian")?.data_v2(), 0, 0, 0],
                values: [0.0; 4],
                in0: None,
                use_weights: true,
                in2: None,
                out: R_PE,
                groups: [(EMB_DIM / 8).div_ceil(32), (w16 * h16).div_ceil(2)],
            },
            0.002,
        );
    }
    b.conv(ConvOp {
        pair: b.pair("image_encoder.patch_embed.seq.0")?, h_in: h, w_in: w,
        h_out: h2, w_out: w2, c_in: 3, c_out: PATCH0_C, ksz: 3, stride: 2,
        act: ACT_GELU, in0: R_B, out: R_A,
    });
    b.conv(ConvOp {
        pair: b.pair("image_encoder.patch_embed.seq.2")?, h_in: h2, w_in: w2,
        h_out: h4, w_out: w4, c_in: PATCH0_C, c_out: WIDTHS[0], ksz: 3, stride: 2,
        act: ACT_NONE, in0: R_A, out: R_X,
    });

    let (mut cur, mut other) = (R_X, R_ALT);
    for i in 0..STAGE_DEPTHS[0] {
        push_mbconv_strips(b, &format!("image_encoder.layers.0.blocks.{i}"), [w4, h4], WIDTHS[0], [cur, other])?;
        std::mem::swap(&mut cur, &mut other);
    }
    if outline {
        b.linear("outline_decoder.fine", [w4 * h4, OUTLINE_FINE_C, WIDTHS[0]], ACT_NONE, cur, R_FINE)?;
    } else {
        b.linear("mask_decoder.skip4", [w4 * h4, UP3_C, WIDTHS[0]], ACT_NONE, cur, R_SKIP4)?;
    }

    push_merge(b, "image_encoder.layers.0.downsample", [w4, h4], [WIDTHS[0], WIDTHS[1], 2], [cur, other])?;
    std::mem::swap(&mut cur, &mut other);

    let stages = [
        (1usize, [w8, h8], 2u32, true),
        (2usize, [w16, h16], 1u32, false),
        (3usize, [w16, h16], 0u32, false),
    ];
    for (stage, st_dims, down_stride, emit_skip8) in stages {
        let c = WIDTHS[stage];
        let heads = STAGE_HEADS[stage - 1];
        let win = STAGE_WINS[stage - 1];
        for i in 0..STAGE_DEPTHS[stage] {
            push_block(b, &format!("image_encoder.layers.{stage}.blocks.{i}"), st_dims, [c, heads, win], [cur, other], a_bytes)?;
        }
        if emit_skip8 {
            if outline {
                b.linear("outline_decoder.medium", [w8 * h8, OUTLINE_MEDIUM_C, WIDTHS[1]], ACT_NONE, cur, R_MEDIUM)?;
            } else {
                b.linear("mask_decoder.skip8", [w8 * h8, UP0_C, WIDTHS[1]], ACT_NONE, cur, R_SKIP8)?;
            }
        }
        if down_stride > 0 {
            let dst = if down_stride == 2 { other } else { cur };
            push_merge(b, &format!("image_encoder.layers.{stage}.downsample"), st_dims, [c, WIDTHS[stage + 1], down_stride], [cur, dst])?;
            if down_stride == 2 {
                std::mem::swap(&mut cur, &mut other);
            }
        }
    }

    b.linear("image_encoder.neck.0", [w16 * h16, EMB_DIM, WIDTHS[3]], ACT_NONE, cur, R_A)?;
    b.norm_same("image_encoder.neck.1", [h16, w16, EMB_DIM], ACT_NONE, LN2D_EPS, (R_A, None, R_B))?;
    b.conv(ConvOp {
        pair: b.pair("image_encoder.neck.2")?, h_in: h16, w_in: w16,
        h_out: h16, w_out: w16, c_in: EMB_DIM, c_out: EMB_DIM, ksz: 3, stride: 1,
        act: ACT_NONE, in0: R_B, out: R_A,
    });
    b.norm_same("image_encoder.neck.3", [h16, w16, EMB_DIM], ACT_NONE, LN2D_EPS, (R_A, None, R_EMB))?;
    if outline {
        b.conv_t(ConvTOp {
            pair: b.pair("outline_decoder.widen")?, h_in: h16, w_in: w16,
            c_in: EMB_DIM, c_out: OUTLINE_MEDIUM_C, act: ACT_GELU,
            in0: R_EMB, skip: R_MEDIUM, out: R_A,
        });
        b.conv_t(ConvTOp {
            pair: b.pair("outline_decoder.widen_again")?, h_in: h8, w_in: w8,
            c_in: OUTLINE_MEDIUM_C, c_out: OUTLINE_FINE_C, act: ACT_GELU,
            in0: R_A, skip: R_FINE, out: R_B,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.0")?, h_in: h4, w_in: w4, h_out: h4, w_out: w4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_B, out: R_A,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.1")?, h_in: h4, w_in: w4, h_out: h4, w_out: w4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_A, out: R_B,
        });
        b.conv(ConvOp {
            pair: b.pair("outline_decoder.smooth.2")?, h_in: h4, w_in: w4, h_out: h4, w_out: w4,
            c_in: OUTLINE_FINE_C, c_out: OUTLINE_FINE_C, ksz: 3, stride: 1,
            act: ACT_GELU, in0: R_B, out: R_A,
        });
        b.linear("outline_decoder.cells", [w4 * h4, OUTLINE_CELLS_C, OUTLINE_FINE_C], ACT_NONE, R_A, R_B)?;
        let n_words = (valid[0] * valid[1]).div_ceil(4);
        b.simple(
            SimpleOp {
                key: PipeKey::OutlinePack,
                size: [valid[0], valid[1], w4, 0],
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

fn reading_steps(
    weights: &TensorMap,
    eb: u64,
    (side, dims): (u32, [u32; 2]),
    captured: Option<[u32; 4]>,
    half: Option<([u32; 2], Vec<[u32; 2]>)>,
    outline: bool,
    valid: [u32; 2],
) -> Result<VecDeque<Step>, GpuRasterError> {
    let mut steps = VecDeque::new();
    let mut b = Builder::new(&mut steps, weights, eb);
    if let Some(region @ [_, _, width, height]) = captured {
        if let Some((half_extent, missing)) = half {
            for [tx, ty] in missing {
                b.steps.push_back(Step::FillHalfTile { tx, ty });
            }
            let half_work = (f64::from(width.div_ceil(2)) * f64::from(height.div_ceil(2)) / 2e8).max(0.01);
            b.work(
                WorkKind::PreprocessHalf { w: dims[0], ww: valid[0], hh: valid[1], region, half_extent, out: R_A },
                valid[1],
                8,
                valid[1],
                half_work,
            );
        } else {
            b.steps.push_back(Step::Clear { dst: R_A, size: u64::from(dims[0]) * u64::from(dims[1]) * 16 });
            for ty0 in (0..height).step_by(PAGE_SIZE as usize) {
                for tx0 in (0..width).step_by(PAGE_SIZE as usize) {
                    b.steps.push_back(Step::PreprocessTile { tx0, ty0, tw: (width - tx0).min(PAGE_SIZE), th: (height - ty0).min(PAGE_SIZE) });
                }
            }
        }
        b.work(WorkKind::FinalizeImage { w: dims[0], ww: valid[0], hh: valid[1], in0: R_A, out: R_B }, dims[1], 8, dims[1], 0.14);
    }
    push_neural_steps(&mut b, side, dims, outline, valid)?;
    Ok(steps)
}

pub(super) fn scaled_valid_extent(src_w: u32, src_h: u32, side: u32) -> [u32; 2] {
    small_shape(src_w, src_h, side)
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
    side: u32,
    dims: [u32; 2],
    revision: u64,
    region: [u32; 4],
    scope: Option<SceneScope>,
    source: Option<layer_render::RegionSource>,
    frame: Option<Arc<artwork::Frame>>,
    frame_eval: Option<Arc<artwork::Frame>>,
    pub(super) valid: [u32; 2],
    #[cfg(test)]
    pub(super) retained_bytes: u64,
    peak_bytes: u64,
    #[cfg(test)]
    pub(super) total_passes: usize,
    pub(super) completed_passes: usize,
    capture: artwork::Capture,
    pub(super) wait: frame_demand::UnitWait,
    pub(super) reservation: Option<ReservationHold>,
    pub(super) scratch: [Option<wgpu::Buffer>; 4],
    kept: [Option<wgpu::Buffer>; 6],
}

struct ReadingConfig {
    side: u32,
    revision: u64,
    region: [u32; 4],
    scope: Option<SceneScope>,
    source: Option<layer_render::RegionSource>,
    frame: Option<Arc<artwork::Frame>>,
    half: Option<([u32; 2], Vec<[u32; 2]>)>,
    outline: bool,
}

impl ReadingJob {
    #[cfg(test)]
    pub(super) fn new(
        device: &PipelineDevice,
        weights: Arc<Weights>,
        side: u32,
        revision: u64,
        region: [u32; 4],
        scope: Option<SceneScope>,
        frame: Option<Arc<artwork::Frame>>,
    ) -> Result<Self, GpuRasterError> {
        Self::new_with_config(
            device,
            weights,
            ReadingConfig { side, revision, region, scope, source: None, frame, half: None, outline: false },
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
            ReadingConfig { side: layer_render::OUTLINE_MAP_SIDE, revision, region, scope: None, source: None, frame: None, half: None, outline: true },
        )
    }

    fn new_with_config(
        device: &PipelineDevice,
        weights: Arc<Weights>,
        cfg: ReadingConfig,
    ) -> Result<Self, GpuRasterError> {
        let ReadingConfig { side, revision, region, scope, source, frame, half, outline } = cfg;
        let [_, _, src_w, src_h] = region;
        if side < 16 || !side.is_multiple_of(16) || src_w == 0 || src_h == 0 || src_w > 65535 || src_h > 65535 {
            return Err(GpuRasterError::InvalidExtent);
        }
        let pipes = pipelines(device).clone();
        let eb = pipes.elem_bytes();
        let valid = scaled_valid_extent(src_w, src_h, side);
        let dims = valid.map(|n| n.next_multiple_of(16));
        let sizes = ReadingSizes::for_elem(eb, dims);
        let limits = device.limits();
        let max_buf = sizes.max_buffer();
        if max_buf > limits.max_storage_buffer_binding_size || max_buf > limits.max_buffer_size {
            return Err(GpuRasterError::ExtentUnsupported);
        }
        let steps = reading_steps(&weights.tensors, eb, (side, dims), frame.is_some().then_some(region), half, outline, valid)?;
        #[cfg(test)]
        let total_passes = steps.iter().filter(|s| !matches!(s, Step::Clear { .. })).count();
        let run = StepRunner::new(device, weights, pipes, steps);
        let retained_bytes = if outline { 0 } else { sizes.retained() };
        let peak_bytes = if outline {
            sizes.outline_peak()
        } else {
            sizes.a + sizes.b + sizes.x * 2 + retained_bytes
        };
        let frame_eval = frame.clone();
        Ok(Self {
            run,
            outline,
            side,
            dims,
            revision,
            region,
            scope,
            source,
            frame,
            frame_eval,
            valid,
            #[cfg(test)]
            retained_bytes,
            peak_bytes,
            scratch: [
                Some(buffer(device, sizes.a, "object network scratch a")),
                Some(buffer(device, sizes.b, "object network scratch b")),
                Some(buffer(device, sizes.x, "object network scratch x")),
                Some(buffer(device, sizes.x, "object network scratch alt")),
            ],
            kept: [
                Some(buffer(device, sizes.emb, "object network emb")),
                (!outline).then(|| buffer(device, sizes.emb, "object network pe")),
                (!outline).then(|| buffer(device, sizes.skip4, "object network skip4")),
                (!outline).then(|| buffer(device, sizes.skip8, "object network skip8")),
                outline.then(|| buffer(device, sizes.fine, "object network outline fine")),
                outline.then(|| buffer(device, sizes.medium, "object network outline medium")),
            ],
            #[cfg(test)]
            total_passes,
            completed_passes: 0,
            capture: artwork::Capture::default(),
            wait: frame_demand::UnitWait::default(),
            reservation: None,
        })
    }

    pub(super) fn storage_bytes(&self) -> u64 {
        let scratch: u64 = self.scratch.iter().flatten().map(wgpu::Buffer::size).sum();
        let kept: u64 = self.kept.iter().flatten().map(wgpu::Buffer::size).sum();
        scratch + kept + self.capture.storage_bytes()
    }

    pub(super) fn peak_bytes(&self) -> u64 {
        self.peak_bytes.max(self.storage_bytes())
    }

    fn release_done_scratch(&mut self) {
        self.peak_bytes = self.peak_bytes();
        if !matches!(self.run.steps.front(), Some(Step::Clear { .. } | Step::PreprocessTile { .. } | Step::FillHalfTile { .. }))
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

    pub(super) fn finish(mut self, submission: Submission) -> Box<Reading> {
        #[cfg(test)]
        let peak_bytes = self.peak_bytes();
        let emb = self.kept[R_EMB - 4].take().unwrap();
        let pe = self.kept[R_PE - 4].take().unwrap();
        let skip4 = self.kept[R_SKIP4 - 4].take().unwrap();
        let skip8 = self.kept[R_SKIP8 - 4].take().unwrap();
        Box::new(Reading {
            weights: self.run.weights,
            pipelines: self.run.pipelines,
            side: self.side,
            dims: self.dims,
            revision: self.revision,
            region: self.region,
            source: self.source,
            frame_eval: self.frame_eval,
            valid: self.valid,
            #[cfg(test)]
            encoder_passes: self.total_passes,
            #[cfg(test)]
            peak_bytes,
            emb,
            pe,
            skip4,
            skip8,
            _submission: submission,
        })
    }
}

pub(super) struct Readback<T> { staging: wgpu::Buffer, rx: frame_demand::Delivery<T> }

impl<T: Send + 'static> Readback<T> {
    fn submit<F: FnOnce(&[u8]) -> T + Send + 'static>(
        device: &PipelineDevice, queue: &wgpu::Queue, size: u64, label: &'static str,
        hold: Option<ReservationHold>, encode: impl FnOnce(&mut CommandEncoder, &wgpu::Buffer), unpack: F,
    ) -> Self {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label), size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let mut encoder = CommandEncoder::new(device, &wgpu::CommandEncoderDescriptor { label: Some(label) });
        encode(&mut encoder, &staging);
        let (tx, rx) = frame_demand::Delivery::channel(device.loss());
        crate::raster::map_then(device, Some(&encoder), &staging, size, move |bytes| Ok(unpack(bytes)), move |r| { drop(hold); let _ = tx.send(r); });
        encoder.submit(queue);
        Self { staging, rx }
    }
    fn arrived(&self) -> bool { self.rx.arrived() }
    fn storage_bytes(&self) -> u64 { self.staging.size() }
    fn finish(self) -> Option<T> { drop(self.staging); self.rx.take().and_then(Result::ok) }
}

type LookOutput = (Arc<[f32]>, [f32; 4], Option<Arc<[f32]>>);

#[derive(Clone)]
pub(super) struct LookPicture {
    source: layer_render::RegionSource,
    resolved: layer_render::RegionSource,
    frame_eval: Option<Arc<artwork::Frame>>,
    stroke: u64,
    animated: bool,
}

impl LookPicture {
    fn new(
        source: layer_render::RegionSource,
        resolved: layer_render::RegionSource,
        frame_eval: Option<Arc<artwork::Frame>>,
        stroke: u64,
    ) -> Self {
        let animated = frame_eval.as_ref().is_some_and(|f| crate::animates(f.scene.view()));
        Self { source, resolved, frame_eval, stroke, animated }
    }

    fn matches_target(&self, r: &WgpuRasterizer, target: &layer_render::RegionSource, stroke: u64) -> bool {
        (!self.animated || self.stroke == stroke)
            && r.look_eval_matches(self.frame_eval.as_ref())
            && crate::region_requests::same_region_source(r, &self.resolved, target)
    }

    fn matches_current(&self, r: &WgpuRasterizer, keep_strokes: [Option<u64>; 3]) -> bool {
        (!self.animated || keep_strokes.contains(&Some(self.stroke)))
            && r.look_eval_matches(self.frame_eval.as_ref())
            && r.resolve_snap_frame(&self.source)
                .is_some_and(|(resolved, _, _)| crate::region_requests::same_region_source(r, &self.resolved, &resolved))
    }

    fn matches_wish(&self, req: &layer_render::LookRequest) -> bool {
        self.source.same_content(&req.source) && (!self.animated || self.stroke == req.stroke)
    }

    fn keep_for_pin(&self, stroke: u64) -> bool { !self.animated || self.stroke == stroke }

    fn keep_for_stroke_end(&self, stroke: u64) -> bool { !(self.animated && self.stroke == stroke) }
}

pub(super) struct HalfPage {
    picture: LookPicture,
    extent: [u32; 2],
    half_extent: [u32; 2],
    tiles_w: u32,
    filled: Vec<u64>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    _reservation: layer_core::MemoryReservation,
}

impl HalfPage {
    fn new(
        device: &PipelineDevice,
        extent: [u32; 2],
        picture: LookPicture,
        reservation: layer_core::MemoryReservation,
    ) -> Self {
        let half_extent = [extent[0].div_ceil(2), extent[1].div_ceil(2)];
        let (tiles_w, tiles_h) = (extent[0].div_ceil(PAGE_SIZE), extent[1].div_ceil(PAGE_SIZE));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("object network half page"),
            size: wgpu::Extent3d { width: half_extent[0], height: half_extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self {
            picture,
            extent,
            half_extent,
            tiles_w,
            filled: vec![0u64; ((tiles_w * tiles_h) as usize).div_ceil(64)],
            texture,
            view,
            _reservation: reservation,
        }
    }

    fn has_tile(&self, tx: u32, ty: u32) -> bool {
        let idx = (ty * self.tiles_w + tx) as usize;
        (self.filled[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    fn set_tile(&mut self, tx: u32, ty: u32) {
        let idx = (ty * self.tiles_w + tx) as usize;
        self.filled[idx / 64] |= 1u64 << (idx % 64);
    }

    fn missing_tiles(&self, [rx, ry, rw, rh]: [u32; 4]) -> Vec<[u32; 2]> {
        let (tx0, tx1) = (rx / PAGE_SIZE, (rx + rw).div_ceil(PAGE_SIZE));
        let (ty0, ty1) = (ry / PAGE_SIZE, (ry + rh).div_ceil(PAGE_SIZE));
        let mut out = Vec::new();
        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                if !self.has_tile(tx, ty) {
                    out.push([tx, ty]);
                }
            }
        }
        out
    }

    #[cfg(test)]
    fn storage_bytes(&self) -> u64 { self._reservation.reserved_bytes() }
}

pub(super) struct KeptReading {
    pub(super) reading: Box<Reading>,
    picture: LookPicture,
    pub(super) previous: Option<(layer_core::raster::ContentStamp, wgpu::Buffer)>,
    reservation: layer_core::MemoryReservation,
}

impl KeptReading {
    fn matches_look(&self, r: &WgpuRasterizer, target: &layer_render::RegionSource, region: [u32; 4], side: u32, stroke: u64) -> bool {
        self.reading.side == side && self.reading.region == region && self.picture.matches_target(r, target, stroke)
    }
    fn cached_previous(&self, prev: &layer_core::Selection) -> Option<wgpu::Buffer> {
        let stamp = prev.content_version().identity();
        self.previous.as_ref().and_then(|(s, b)| (*s == stamp).then(|| b.clone()))
    }
    #[cfg(test)]
    fn storage_bytes(&self) -> u64 {
        self.reading.retained_bytes() + self.previous.as_ref().map_or(0, |(_, b)| b.size())
    }
}

#[derive(Default)]
pub(crate) struct NetworkWork {
    pub(super) outline_wish: Option<layer_render::OutlineMapWish>,
    pub(super) outline_done: Option<Option<Arc<artwork::Frame>>>,
    pub(super) outline_ready: Option<layer_render::OutlineMap>,
    pub(super) look_wish: Option<layer_render::LookRequest>,
    pub(super) look_ready: Option<layer_render::Look>,
    pub(super) look_answered_id: Option<u64>,
    pub(super) look_readings: Vec<KeptReading>,
    pub(super) half_page: Option<HalfPage>,
    pub(super) look_pinned_eval: Option<(u64, layer_render::RegionSource, Arc<artwork::Frame>)>,
    pub(super) active: Option<ActiveJob>,
    retiring: std::sync::Weak<()>,
}

pub(super) enum ActiveJob {
    Outline { frame_eval: Option<Arc<artwork::Frame>>, state: OutlineState },
    Look(Box<LookJob>),
}
pub(super) enum OutlineState { Running(Box<ReadingJob>), Readback([u32; 2], Readback<Arc<[u8]>>) }
pub(super) struct LookJob {
    pub(super) request: layer_render::LookRequest,
    resolved_source: layer_render::RegionSource,
    frame_eval: Option<Arc<artwork::Frame>>,
    valid: [u32; 2],
    reservation: Option<ReservationHold>,
    pub(super) state: LookState,
}
pub(super) enum LookState {
    Reading(Box<ReadingJob>),
    PreparePrevious,
    Answer { job: Box<AnswerJob>, _marks: Option<wgpu::Buffer>, previous: Option<wgpu::Buffer> },
    Readback(Readback<LookOutput>),
}

impl LookJob {
    fn source_matches(&self, r: &WgpuRasterizer) -> bool {
        r.look_eval_matches(self.frame_eval.as_ref()) && r.source_extent_ready(&self.resolved_source)
            && r.resolve_snap_frame(&self.request.source).is_some_and(|(resolved, _, _)| crate::region_requests::same_region_source(r, &self.resolved_source, &resolved))
    }
}

fn unpack_look(bytes: &[u8], [w4, h4]: [usize; 2], [vw, vh]: [usize; 2], has_prev: bool) -> LookOutput {
    let words = bytes.as_chunks::<4>().0;
    let f = |i: usize| f32::from_le_bytes(words[i]);
    let plane = w4 * h4;
    let mut guesses = Vec::with_capacity(4 * vw * vh);
    for g in 0..4 {
        for y in 0..vh { for x in 0..vw { guesses.push(f(g * plane + y * w4 + x)); } }
    }
    let scores_off = 4 * plane;
    let ratings = std::array::from_fn(|i| f(scores_off + i));
    let previous = has_prev.then(|| {
        let mut out = Vec::with_capacity(vw * vh);
        for y in 0..vh { for x in 0..vw { out.push(((f(scores_off + 4 + y * w4 + x) / 8.0) + 1.0) * 0.5); } }
        Arc::from(out)
    });
    (Arc::from(guesses), ratings, previous)
}

pub(super) fn look_peak_bytes(eb: u64, req: &layer_render::LookRequest, needs_reading: bool, capture_page: u64) -> u64 {
    let ([_, _, rw, rh], [w4, h4]) = (req.region, layer_render::look_cells(req.region[2], req.region[3], req.side));
    let (dims, plane) = ([w4 * 4, h4 * 4], u64::from(w4) * u64::from(h4) * 4);
    let sizes = ReadingSizes::for_elem(eb, dims);
    let marks = if !req.marks.is_empty() { plane * 2 } else { 0 };
    let prev_hint = if req.previous.is_some() { plane } else { 0 };
    let prev_clip = match req.previous.as_deref() {
        Some(prev) if matches!(&prev.shape, layer_core::SelectionShape::Pixels(_)) && prev.affine.0[..4] == [1., 0., 0., 1.] => 0,
        Some(_) => (32 + u64::from(rw.div_ceil(4)) * u64::from(rh) * 8).next_multiple_of(16),
        None => 0,
    };
    let answer_peak = if req.stroke == 0 { 0 } else { answer_working_bytes(eb, dims, (req.points.len() as u32).saturating_add(1)) + marks + prev_hint };
    let reading_peak = if needs_reading { sizes.a + sizes.b + sizes.x * 2 + sizes.retained() + capture_page } else { 0 };
    let kept = if needs_reading { sizes.retained() } else { 0 };
    reading_peak.max(kept + prev_hint + prev_clip).max(kept + answer_peak)
}

pub(super) struct Reading {
    pub(super) weights: Arc<Weights>,
    pub(super) pipelines: Arc<Pipelines>,
    pub(super) side: u32,
    pub(super) dims: [u32; 2],
    pub(super) revision: u64,
    pub(super) region: [u32; 4],
    pub(super) source: Option<layer_render::RegionSource>,
    pub(super) frame_eval: Option<Arc<artwork::Frame>>,
    pub(super) valid: [u32; 2],
    #[cfg(test)]
    pub(super) encoder_passes: usize,
    #[cfg(test)]
    pub(super) peak_bytes: u64,
    pub(super) emb: wgpu::Buffer,
    pub(super) pe: wgpu::Buffer,
    pub(super) skip4: wgpu::Buffer,
    pub(super) skip8: wgpu::Buffer,
    _submission: Submission,
}

impl Reading {
    pub(super) fn retained_bytes(&self) -> u64 {
        self.emb.size() + self.pe.size() + self.skip4.size() + self.skip8.size()
    }
}

impl WgpuRasterizer {
    pub fn outline_map_storage_bytes(&self) -> u64 {
        match &self.network_work.active {
            Some(ActiveJob::Outline { state: OutlineState::Running(job), .. }) => job.storage_bytes(),
            Some(ActiveJob::Outline { state: OutlineState::Readback(_, rb), .. }) => rb.storage_bytes(),
            _ => 0,
        }
    }
    #[cfg(test)]
    pub fn look_storage_bytes(&self) -> u64 {
        let active = match &self.network_work.active {
            Some(ActiveJob::Look(job)) => match &job.state {
                LookState::Reading(r) => r.storage_bytes(),
                LookState::PreparePrevious => 0,
                LookState::Answer { job: a, _marks, previous } => {
                    let cached = self.network_work.look_readings.last().and_then(|k| k.previous.as_ref()).map(|(_, b)| b);
                    let extra_prev = previous.as_ref().filter(|b| cached != Some(*b)).map_or(0, wgpu::Buffer::size);
                    a.storage_bytes() + _marks.as_ref().map_or(0, wgpu::Buffer::size) + extra_prev
                }
                LookState::Readback(rb) => rb.storage_bytes(),
            },
            _ => 0,
        };
        active
            + self.network_work.half_page.as_ref().map_or(0, HalfPage::storage_bytes)
            + self.network_work.look_readings.iter().map(KeptReading::storage_bytes).sum::<u64>()
    }
    pub(crate) fn network_work_in_flight(&self) -> bool {
        match &self.network_work.active {
            Some(ActiveJob::Outline { state: OutlineState::Running(job), .. }) => job.run.in_flight() > 0,
            Some(ActiveJob::Outline { state: OutlineState::Readback(..), .. }) => true,
            Some(ActiveJob::Look(job)) => match &job.state {
                LookState::Reading(r) => r.run.in_flight() > 0,
                LookState::PreparePrevious => false,
                LookState::Answer { job: a, .. } => a.in_flight() > 0,
                LookState::Readback(..) => true,
            },
            None => !self.device_lost && self.network_work.retiring.strong_count() > 0,
        }
    }
    pub(crate) fn network_work_readback_ready(&self) -> bool {
        self.network_work.outline_ready.is_some() || self.network_work.look_ready.is_some()
            || matches!(&self.network_work.active, Some(ActiveJob::Outline { state: OutlineState::Readback(_, rb), .. }) if rb.arrived())
            || matches!(&self.network_work.active, Some(ActiveJob::Look(job)) if matches!(&job.state, LookState::Readback(rb) if rb.arrived()))
    }
    pub(crate) fn refuse_failed_object_network(&mut self) -> bool {
        let failed = pipelines(&self.device).paint_failed();
        if failed {
            self.network_work.active = None;
            self.network_work.outline_ready = None;
            self.network_work.look_readings.clear();
            self.network_work.half_page = None;
            if let Some(req) = self.network_work.look_wish.take() { self.finish_look(layer_render::Look::refused(&req)); }
            self.factory.refuse_object_network();
        }
        failed
    }

    pub(crate) fn snap_loading(&self) -> Option<(u16, u16)> {
        if let Some(ActiveJob::Look(job)) = &self.network_work.active {
            match &job.state {
                LookState::Reading(r) if !r.run.needs.ready() => return Some(r.run.needs.progress()),
                LookState::PreparePrevious => {
                    let needs = self.look_previous_needs();
                    if !needs.ready() { return Some(needs.progress()); }
                }
                LookState::Answer { job: a, .. } if !a.needs().ready() => return Some(a.needs().progress()),
                _ => {}
            }
        }
        if let Some(needs) = self.selection_painter.as_ref().and_then(|p| p.compiling.as_ref())
            && !needs.ready()
        {
            return Some(needs.progress());
        }
        None
    }

    pub(super) fn step_reading_job(
        &mut self,
        mut job: Box<ReadingJob>,
        class: compile::Class,
        label: &'static str,
    ) -> (Box<ReadingJob>, Result<Option<Submission>, GpuRasterError>) {
        if matches!(job.run.steps.front(), Some(Step::Clear { .. } | Step::PreprocessTile { .. } | Step::FillHalfTile { .. })) {
            return self.step_job_tiles(job, class, label);
        }
        let half_view = self.network_work.half_page.as_ref().map(|h| h.view.clone());
        if matches!(job.run.steps.front(), Some(Step::Work(w)) if matches!(w.kind, WorkKind::PreprocessHalf { .. }))
            && half_view.is_none()
        {
            return (job, Err(GpuRasterError::StrokeMemory));
        }
        let progress = {
            let dummy = job.run.pipelines.dummy.clone();
            let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
            match job.run.step_work(self, class, &bufs, half_view.as_ref(), label, job.reservation.clone()) {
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
        let budget_ms = match job.run.ready_to_step(&self.compilation, class) {
            Ok(Some(budget_ms)) => budget_ms,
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

        let mut nominal_ms = 0.0f64;
        let mut has_tile = false;
        let mut wait = None;

        while let Some(front) = job.run.steps.front() {
            let (rect, tile_ms, tile_op) = match *front {
                Step::Clear { dst, size } => {
                    job.run.steps.pop_front();
                    let dummy = job.run.pipelines.dummy.clone();
                    let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
                    encoder.clear_buffer(bufs[dst], 0, Some(size));
                    continue;
                }
                Step::PreprocessTile { tx0, ty0, tw, th } => (
                    PixelRect::new(job.region[0] + tx0, job.region[1] + ty0, job.region[0] + tx0 + tw, job.region[1] + ty0 + th),
                    PASS_NOMINAL_MS + TILE_NOMINAL_MS * f64::from(tw * th) / f64::from(PAGE_SIZE * PAGE_SIZE),
                    Ok((tx0, ty0, tw, th)),
                ),
                Step::FillHalfTile { tx, ty } => {
                    if self.network_work.half_page.as_ref().is_some_and(|h| h.has_tile(tx, ty)) {
                        job.run.steps.pop_front();
                        continue;
                    }
                    let (tx0, ty0) = (tx * PAGE_SIZE, ty * PAGE_SIZE);
                    let (tw, th) = ((self.document_extent[0] - tx0).min(PAGE_SIZE), (self.document_extent[1] - ty0).min(PAGE_SIZE));
                    (
                        PixelRect::new(tx0, ty0, tx0 + tw, ty0 + th),
                        PASS_NOMINAL_MS + TILE_NOMINAL_MS * f64::from(tw * th) / f64::from(PAGE_SIZE * PAGE_SIZE),
                        Err((tx, ty, tw, th)),
                    )
                }
                _ => break,
            };
            if has_tile && nominal_ms + tile_ms > budget_ms {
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
            let tile = match job.capture.region(self, packet, rect, [PAGE_SIZE; 2], &mut encoder) {
                Ok(tile) => tile,
                Err(GpuRasterError::Waiting(waiting)) => {
                    let attempt = if has_tile { frame_demand::Allowance::Fresh } else { allowance };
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
            match tile_op {
                Ok((tx0, ty0, tw, th)) => {
                    let [_, _, src_w, src_h] = job.region;
                    let [ww, hh] = job.valid;
                    let bilinear = src_w.max(src_h) <= job.side;
                    let (dx0, dx1) = preprocess_dst_range(tx0, tw, src_w, ww, bilinear);
                    let (dy0, dy1) = preprocess_dst_range(ty0, th, src_h, hh, bilinear);
                    if dx1 > dx0 && dy1 > dy0 {
                        let params = Params {
                            size: [job.dims[0], ww, hh, src_w | (src_h << 16)],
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
                }
                Err((tx, ty, tw, th)) => {
                    let Some(half) = self.network_work.half_page.as_mut() else {
                        if encoder.has_work() {
                            self.uploads.finish(&encoder);
                            encoder.submit(&self.queue);
                        }
                        return (job, Err(GpuRasterError::StrokeMemory));
                    };
                    let (htw, hth) = (tw.div_ceil(2), th.div_ceil(2));
                    let bytes_per_row = (htw * 4).next_multiple_of(256);
                    let scratch_a = job.scratch[R_A].as_ref().unwrap();
                    job.run.pipelines.encode(
                        &self.device,
                        &mut encoder,
                        Dispatch {
                            key: PipeKey::DownsampleHalfTile,
                            params: Params { size: [tw, th, htw, hth], aux: [bytes_per_row / 4, 0, 0, 0], ..Default::default() },
                            inputs: [None, None, None],
                            output: scratch_a,
                            texture: Some(&tile.view),
                            groups: [htw.div_ceil(8), hth.div_ceil(8)],
                        },
                    );
                    encoder.copy_buffer_to_texture(
                        wgpu::TexelCopyBufferInfo {
                            buffer: scratch_a,
                            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(hth) },
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &half.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d { x: tx * (PAGE_SIZE / 2), y: ty * (PAGE_SIZE / 2), z: 0 },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d { width: htw, height: hth, depth_or_array_layers: 1 },
                    );
                    half.set_tile(tx, ty);
                }
            }
            job.completed_passes += 1;
            nominal_ms += tile_ms;
            has_tile = true;
        }

        if !has_tile && wait.is_none() {
            let half_view = self.network_work.half_page.as_ref().map(|h| h.view.clone());
            let dummy = job.run.pipelines.dummy.clone();
            let bufs = reading_bufs(&job.scratch, &job.kept, &dummy);
            let ctx = EncodeCtx { device: &self.device, pipelines: &job.run.pipelines, weights: &job.run.weights.buffer, bufs: &bufs, texture: half_view.as_ref() };
            let stats = encode_steps(&ctx, &mut job.run.steps, &mut encoder, budget_ms);
            nominal_ms = stats.nominal_ms;
            job.completed_passes += stats.completed_steps;
        }

        job.wait = wait.unwrap_or_default();
        if encoder.has_work() {
            self.uploads.finish(&encoder);
            if let Some(reservation) = &job.reservation { encoder.hold(reservation.clone()); }
            let (submission, command_passes) = job.run.submit(self, encoder, nominal_ms);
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
                let mut snap = (**snapshot).clone();
                snap.context = base_frame.scene.context.clone();
                f.scene = Arc::new(snap);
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

    pub(crate) fn resolve_pinned_snap_frame(
        &mut self,
        source: &layer_render::RegionSource,
        stroke: u64,
    ) -> Option<(layer_render::RegionSource, Arc<artwork::Frame>, Option<SceneScope>)> {
        let (resolved, mut frame, scope) = self.resolve_snap_frame(source)?;
        if let Some((pinned_stroke, pinned_src, pinned_frame)) = &self.network_work.look_pinned_eval
            && *pinned_stroke == stroke
            && pinned_frame.blend_space == frame.blend_space
            && crate::region_requests::same_region_source(self, pinned_src, &resolved)
        {
            let mut pinned = (*frame).clone();
            pinned.time = pinned_frame.time;
            let mut snap = (*pinned.scene).clone();
            snap.context = pinned_frame.scene.context.clone();
            pinned.scene = Arc::new(snap);
            frame = Arc::new(pinned);
        } else {
            self.network_work.look_readings.retain(|k| k.picture.keep_for_pin(stroke));
            if self.network_work.half_page.as_ref().is_some_and(|h| !h.picture.keep_for_pin(stroke)) {
                self.network_work.half_page = None;
            }
            self.network_work.look_pinned_eval = Some((stroke, resolved.clone(), frame.clone()));
        }
        Some((resolved, frame, scope))
    }

    pub(crate) fn end_snap_stroke_eval(&mut self, stroke: u64) {
        if self.network_work.look_pinned_eval.as_ref().is_some_and(|(id, _, _)| *id == stroke) {
            self.network_work.look_pinned_eval = None;
        }
        self.network_work.look_readings.retain(|k| k.picture.keep_for_stroke_end(stroke));
        if self.network_work.half_page.as_ref().is_some_and(|h| !h.picture.keep_for_stroke_end(stroke)) {
            self.network_work.half_page = None;
        }
    }

    pub(crate) fn network_work_device_lost(&mut self) -> bool {
        if !(self.device_lost || self.device.loss().error().is_some()) { return false; }
        self.network_work = NetworkWork::default();
        true
    }
    fn finish_look(&mut self, look: layer_render::Look) {
        self.network_work.look_answered_id = Some(look.id);
        self.network_work.look_ready = Some(look);
    }
    fn refuse_look(&mut self, req: &layer_render::LookRequest) {
        let _ = self.refuse_failed_object_network();
        self.finish_look(layer_render::Look::refused(req));
    }
    pub(crate) fn gpu_wait_demand(&self, waiting: impl Fn() -> bool) -> frame_demand::Outstanding {
        if !waiting() { return frame_demand::Outstanding::Runnable; }
        if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
        if waiting() { frame_demand::Outstanding::Blocked(frame_demand::Input::Gpu) } else { frame_demand::Outstanding::Runnable }
    }
    pub(crate) fn cancel_active_look(&mut self) {
        if matches!(&self.network_work.active, Some(ActiveJob::Look(_))) {
            self.network_work.active = None;
        }
        self.network_work.look_wish = None;
        self.network_work.look_ready = None;
    }
    pub(crate) fn look_retiring(&self) -> bool {
        self.network_work.active.is_none() && !self.device_lost && self.network_work.retiring.strong_count() > 0
    }
    fn is_short_lived_look(&self, region: [u32; 4], side: u32) -> bool {
        side > LARGE_LOOK_SIDE && region != [0, 0, self.document_extent[0], self.document_extent[1]]
    }
    fn evict_kept_reading(&mut self) -> bool {
        if self.network_work.look_readings.is_empty() { return false; }
        let at = self.network_work.look_readings.iter().position(|k| self.is_short_lived_look(k.reading.region, k.reading.side)).unwrap_or(0);
        self.network_work.look_readings.remove(at);
        true
    }
    pub(crate) fn retry_evicting_look<T>(
        &mut self,
        keep: Option<(&layer_render::RegionSource, [u32; 4], u32, u64)>,
        mut try_admit: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<T> {
        loop {
            if let Some(ok) = try_admit(self) { return Some(ok); }
            if self.network_work.half_page.take().is_some() { continue; }
            let evicted = match keep {
                Some((src, region, side, stroke)) => self
                    .evictable_look_reading(src, region, side, stroke)
                    .map(|at| { self.network_work.look_readings.remove(at); })
                    .is_some(),
                None => self.evict_kept_reading(),
            };
            if !evicted { return None; }
        }
    }
    pub(crate) fn warm_look_pipelines(&self) {
        let Some(weights) = self.factory.object_weights() else { return; };
        let (pipes, generation) = (pipelines(&self.device), self.compilation.generation());
        let (side, eb) = (384, pipes.elem_bytes());
        let reading = reading_steps(&weights.tensors, eb, (side, [side; 2]), Some([0, 0, side, side]), None, false, [side; 2]);
        for steps in [reading, super::answer::build_answer_steps(&weights.tensors, side, [side; 2], 2, eb, Some(0), true)].into_iter().flatten() {
            for p in super::steps::collect_pipelines(&self.device, pipes, &steps) {
                self.compilation.warm(&p, startup::OTHER, generation);
            }
        }
        for key in [PipeKey::PromptNoMask, PipeKey::DownsampleHalfTile, PipeKey::PreprocessHalf] {
            self.compilation.warm(&pipes.get(&self.device, key), startup::OTHER, generation);
        }
        for p in pipes.snap(&self.device).all() {
            self.compilation.warm(p, startup::OTHER, generation);
        }
        for p in self.selection_clip.pipelines() {
            self.compilation.warm(p, startup::OTHER, generation);
        }
    }
    fn network_capture_page_bytes(&self) -> u64 {
        crate::texture_bytes_for(wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 }, 1, wgpu::TextureDimension::D2, self.device.working_format())
    }
    fn admit_network_work(&mut self, bytes: u64) -> Option<ReservationHold> {
        let (hold, retired) = hold_reservation(self.factory.memory_budget().admit_covered_import(bytes)?);
        self.network_work.retiring = retired;
        Some(hold)
    }
    fn region_in_bounds(&self, [rx, ry, rw, rh]: [u32; 4]) -> bool {
        rw > 0 && rh > 0 && rx.saturating_add(rw) <= self.document_extent[0] && ry.saturating_add(rh) <= self.document_extent[1]
    }
    fn selection_paint_active(&self) -> bool { self.selection_painter.as_ref().is_some_and(|p| p.active.is_some()) }

    pub(crate) fn set_outline_map_wish(&mut self, wish: Option<&layer_render::OutlineMapWish>) {
        if self.network_work_device_lost() { return; }
        if !self.network_work.outline_wish.as_ref().zip(wish).is_some_and(|(old, new)| old.same_target(new)) {
            if matches!(&self.network_work.active, Some(ActiveJob::Outline { .. })) { self.network_work.active = None; }
            self.network_work.outline_done = None;
            self.network_work.outline_ready = None;
        }
        self.network_work.outline_wish = wish.cloned();
    }
    pub(crate) fn take_outline_map_ready(&mut self) -> Option<layer_render::OutlineMap> {
        if self.network_work_device_lost() { return None; }
        self.poll_network_readbacks();
        self.network_work.outline_ready.take()
    }
    pub(crate) fn set_look_request(&mut self, request: Option<&layer_render::LookRequest>) {
        if self.network_work_device_lost() { return; }
        let Some(req) = request else {
            self.network_work.look_wish = None;
            self.network_work.look_ready = None;
            self.network_work.look_answered_id = None;
            self.network_work.look_readings.clear();
            self.network_work.half_page = None;
            self.network_work.look_pinned_eval = None;
            if matches!(&self.network_work.active, Some(ActiveJob::Look(_))) { self.network_work.active = None; }
            return;
        };
        if self.network_work.look_answered_id == Some(req.id)
            || self.network_work.look_wish.as_ref().is_some_and(|w| w.id == req.id)
        { return; }
        let prev_len = self.network_work.look_readings.len();
        self.network_work.look_readings.retain(|k| k.picture.matches_wish(req));
        if self.network_work.half_page.as_ref().is_some_and(|h| !h.picture.matches_wish(req)) {
            self.network_work.half_page = None;
        }
        if self.network_work.look_readings.len() != prev_len { self.network_work.look_ready = None; }
        if let Some(ActiveJob::Look(job)) = &self.network_work.active {
            if job.request.id == req.id { return; }
            let continues_preread = job.request.stroke == 0
                && matches!(job.state, LookState::Reading(_))
                && job.request.region == req.region
                && job.request.side == req.side
                && job.request.source.same_content(&req.source)
                && !job.frame_eval.as_ref().is_some_and(|f| crate::animates(f.scene.view()));
            if !continues_preread
                && (job.request.stroke != req.stroke
                    || !job.request.source.same_content(&req.source)
                    || self.is_short_lived_look(job.request.region, job.request.side))
            {
                self.network_work.active = None;
                self.network_work.look_ready = None;
            }
        }
        if self.network_work.look_ready.as_ref().is_some_and(|ready| ready.id != req.id && self.is_short_lived_look(ready.region, ready.side)) {
            self.network_work.look_ready = None;
        }
        self.network_work.look_wish = Some(req.clone());
    }
    pub(crate) fn take_look_ready(&mut self) -> Option<layer_render::Look> {
        if self.network_work_device_lost() { return None; }
        self.poll_network_readbacks();
        self.network_work.look_ready.take()
    }
    fn eval_matches(&self, frame_eval: Option<&Arc<artwork::Frame>>) -> bool {
        frame_eval.zip(self.artwork_frame.as_ref()).is_none_or(|(old_f, new_f)| old_f.same_evaluation(new_f.packet(self.document_extent)))
    }
    fn look_eval_matches(&self, frame_eval: Option<&Arc<artwork::Frame>>) -> bool {
        frame_eval.zip(self.artwork_frame.as_ref()).is_none_or(|(old_f, new_f)| old_f.blend_space == new_f.blend_space)
    }
    fn source_extent_ready(&self, source: &layer_render::RegionSource) -> bool {
        self.artwork_frame.is_some() && !matches!(source, layer_render::RegionSource::Scene { snapshot, .. } if snapshot.view().composition().size != self.document_extent)
    }

    fn poll_network_readbacks(&mut self) {
        let arrived = match &self.network_work.active {
            Some(ActiveJob::Outline { state: OutlineState::Readback(_, rb), .. }) => rb.arrived(),
            Some(ActiveJob::Look(job)) => matches!(&job.state, LookState::Readback(rb) if rb.arrived()),
            _ => false,
        };
        if !arrived { return; }
        match self.network_work.active.take() {
            Some(ActiveJob::Outline { frame_eval, state: OutlineState::Readback(valid, rb) }) => {
                if let Some(bytes) = rb.finish() && let Some(wish) = &self.network_work.outline_wish && self.eval_matches(frame_eval.as_ref()) {
                    let ([rx0, ry0, rw, rh], [ww, hh]) = (wish.region, valid);
                    if let Some(map) = layer_render::EdgeMap::new(bytes, ww, hh, [rx0 as f32, ry0 as f32], [ww as f32 / rw as f32, hh as f32 / rh as f32]) {
                        self.network_work.outline_ready = Some(layer_render::OutlineMap { source: wish.source.clone(), map: Arc::new(map) });
                    }
                }
                self.network_work.outline_done = Some(frame_eval);
            }
            Some(ActiveJob::Look(job)) => {
                let matches = job.source_matches(self);
                if let LookState::Readback(rb) = job.state {
                    let result = rb.finish();
                    if matches {
                        self.finish_look(match result {
                            Some((guesses, ratings, previous)) => layer_render::Look { id: job.request.id, region: job.request.region, side: job.request.side, valid: job.valid, guesses: Some(guesses), ratings, previous },
                            None => layer_render::Look::refused(&job.request),
                        });
                    } else {
                        self.network_work.look_readings.clear();
                        self.network_work.half_page = None;
                        self.network_work.look_pinned_eval = None;
                        if self.network_work.look_wish.is_none() {
                            self.network_work.look_wish = Some(job.request);
                        }
                    }
                }
            }
            other => self.network_work.active = other,
        }
    }

    fn look_previous_needs(&self) -> compile::Needs {
        let mut needs = compile::Needs::default();
        needs.compute.extend(self.selection_clip.pipelines().into_iter().cloned());
        needs.compute.push(pipelines(&self.device).snap(&self.device).shrink_previous_pipe());
        needs
    }

    fn look_previous_ready(&self) -> Result<bool, GpuRasterError> {
        self.look_previous_needs().admit(&self.compilation, startup::ORDERED)
    }

    fn start_network_reading(
        &self, weights: Arc<Weights>, (side, region): (u32, [u32; 4]),
        target: (layer_render::RegionSource, Arc<artwork::Frame>, Option<SceneScope>),
        half: Option<([u32; 2], Vec<[u32; 2]>)>,
        outline: bool, hold: ReservationHold,
    ) -> Result<Box<ReadingJob>, GpuRasterError> {
        let (resolved, frame, scope) = target;
        let cfg = ReadingConfig { side, revision: self.artwork_revision, region, scope, source: Some(resolved), frame: Some(frame), half, outline };
        let mut rjob = ReadingJob::new_with_config(&self.device, weights, cfg)?;
        rjob.reservation = Some(hold);
        rjob.capture.image_limit = Some(self.factory.memory_budget().import_headroom_bytes().min(LOOK_CAPTURE_LIMIT));
        Ok(Box::new(rjob))
    }

    fn ensure_half_page(
        &mut self,
        req: &layer_render::LookRequest,
        resolved: &layer_render::RegionSource,
        frame: &Arc<artwork::Frame>,
    ) -> Option<([u32; 2], Vec<[u32; 2]>)> {
        if let Some(hp) = &self.network_work.half_page {
            return Some((hp.half_extent, hp.missing_tiles(req.region)));
        }
        let half_extent = [self.document_extent[0].div_ceil(2), self.document_extent[1].div_ceil(2)];
        let max_tex = self.device.limits().max_texture_dimension_2d;
        if half_extent[0] > max_tex || half_extent[1] > max_tex { return None; }
        let bytes = crate::texture_bytes_for(
            wgpu::Extent3d { width: half_extent[0], height: half_extent[1], depth_or_array_layers: 1 },
            1,
            wgpu::TextureDimension::D2,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        if self.factory.memory_budget().import_headroom_bytes() < bytes.saturating_add(LOOK_CAPTURE_LIMIT) {
            return None;
        }
        let reservation = self.factory.memory_budget().admit_covered_import(bytes)?;
        let picture = LookPicture::new(req.source.clone(), resolved.clone(), Some(frame.clone()), req.stroke);
        let hp = HalfPage::new(&self.device, self.document_extent, picture, reservation);
        let missing = hp.missing_tiles(req.region);
        self.network_work.half_page = Some(hp);
        Some((half_extent, missing))
    }

    pub(super) fn half_page_view(&self, target: &layer_render::RegionSource, stroke: u64, region: [u32; 4]) -> Option<wgpu::TextureView> {
        let half = self.network_work.half_page.as_ref()?;
        (half.extent == self.document_extent
            && half.picture.matches_target(self, target, stroke)
            && half.missing_tiles(region).is_empty()
            && pipelines(&self.device).get(&self.device, PipeKey::PreprocessHalf).ready())
            .then(|| half.view.clone())
    }

    fn keep_look_reading(&mut self, reading: Box<Reading>, source: layer_render::RegionSource, stroke: u64, hold: &ReservationHold) -> bool {
        let Some(resolved) = reading.source.clone() else { return false; };
        let picture = LookPicture::new(source, resolved, reading.frame_eval.clone(), stroke);
        while self.network_work.look_readings.len() >= KEPT_LOOK_READINGS {
            self.evict_kept_reading();
        }
        let (retained, prev) = (reading.retained_bytes(), hold.0.reserved_bytes());
        hold.0.resize(prev.saturating_sub(retained));
        match self.retry_evicting_look(None, |r| r.factory.memory_budget().admit_covered_import(retained)) {
            Some(reservation) => { self.network_work.look_readings.push(KeptReading { reading, picture, previous: None, reservation }); true }
            None => { let _ = hold.0.resize(prev); false }
        }
    }

    fn evictable_look_reading(&self, resolved: &layer_render::RegionSource, region: [u32; 4], side: u32, stroke: u64) -> Option<usize> {
        let non_matching = |k: &KeptReading| !k.matches_look(self, resolved, region, side, stroke);
        if let Some(at) = self.network_work.look_readings.iter().position(|k| self.is_short_lived_look(k.reading.region, k.reading.side) && non_matching(k)) {
            return Some(at);
        }
        if self.is_short_lived_look(region, side) {
            let small_count = self.network_work.look_readings.iter().filter(|k| !self.is_short_lived_look(k.reading.region, k.reading.side)).count();
            if small_count <= 2 { return None; }
        }
        self.network_work.look_readings.iter().position(non_matching)
    }

    fn begin_look_answer(&self, req: &layer_render::LookRequest, previous: Option<wgpu::Buffer>, hold: Option<ReservationHold>) -> Result<LookState, GpuRasterError> {
        let kept = self.network_work.look_readings.last().filter(|k| k.reading.region == req.region && k.reading.side == req.side).ok_or(GpuRasterError::NotPublished)?;
        let marks = (!req.marks.is_empty()).then(|| {
            let bytes: Vec<u8> = req.marks.iter().flat_map(|[a, b]| [a.to_le_bytes(), b.to_le_bytes()]).flatten().collect();
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("object network look marks"), contents: &bytes, usage: wgpu::BufferUsages::STORAGE })
        });
        let pts: Vec<PromptPoint> = req.points.iter().map(|p| PromptPoint { x: p.x, y: p.y, label: i32::from(p.adding) }).collect();
        let prev_mask = previous.as_ref().map(|b| PreviousMask { buffer: b, index: 0 });
        let job = self.begin_answer_for_reading(&kept.reading, &DecodeRequest { points: &pts, marks: marks.as_ref(), previous_mask: prev_mask }, hold)?;
        Ok(LookState::Answer { job, _marks: marks, previous })
    }

    fn after_look_reading(&self, req: &layer_render::LookRequest, hold: Option<ReservationHold>) -> Result<Option<LookState>, GpuRasterError> {
        let cached = req.previous.as_ref().and_then(|prev| {
            self.network_work.look_readings.last()
                .filter(|k| k.reading.region == req.region && k.reading.side == req.side)
                .and_then(|k| k.cached_previous(prev))
        });
        if req.previous.is_some() && cached.is_none() { Ok(Some(LookState::PreparePrevious)) }
        else if req.stroke == 0 { Ok(None) }
        else { self.begin_look_answer(req, cached, hold).map(Some) }
    }

    fn prepare_look_previous(&mut self, req: &layer_render::LookRequest, valid: [u32; 2], hold: Option<&ReservationHold>) -> Result<wgpu::Buffer, GpuRasterError> {
        let prev = req.previous.as_ref().ok_or(GpuRasterError::InvalidExtent)?;
        let ([rx, ry, rw, rh], [w4, h4], [vw, vh]) = (req.region, layer_render::look_cells(req.region[2], req.region[3], req.side), valid);
        let max_buf = self.device.limits().max_storage_buffer_binding_size.min(self.device.limits().max_buffer_size);
        let mut encoder = CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some("object network look previous") });
        if let Some(hold) = hold { encoder.hold(hold.clone()); }
        let (clip_buf, flags, values) = if let layer_core::SelectionShape::Pixels(pixels) = &prev.shape
            && prev.affine.0[..4] == [1., 0., 0., 1.]
            && pixels.gpu_buffer_bytes() <= max_buf
        {
            (
                self.selection_clip.pixel_buffer(&self.device, pixels),
                u32::from(prev.inverted) | 2,
                [prev.affine.0[4], prev.affine.0[5], 0.0, 0.0],
            )
        } else {
            self.selection_clip.prepare_region(&self.device, &mut encoder, self.document_extent, prev, Some(PixelRect::new(rx, ry, rx + rw, ry + rh)))?;
            (self.selection_clip.take_buffer().ok_or(GpuRasterError::InvalidExtent)?, 0, [0.0; 4])
        };
        let hint = buffer(&self.device, u64::from(w4) * u64::from(h4) * 4, "object network look previous hint");
        pipelines(&self.device).snap(&self.device).buf(
            &self.device, &mut encoder, "shrink_previous",
            Params { size: [rw, rh, rx, ry], aux: [vw, vh, w4 | (h4 << 16), flags], values, ..Default::default() },
            [Some(&clip_buf), None, Some(&hint), None],
            [w4.div_ceil(8), h4.div_ceil(8)],
        );
        encoder.submit(&self.queue);
        if let Some(kept) = self.network_work.look_readings.last_mut().filter(|k| k.reading.region == req.region && k.reading.side == req.side) {
            let (target, cur) = (kept.reading.retained_bytes() + hint.size(), kept.reservation.reserved_bytes());
            let resized = if target <= cur { kept.reservation.resize(target) } else if let Some(h) = hold {
                let prev_hold = h.0.reserved_bytes();
                h.0.resize(prev_hold.saturating_sub(target - cur));
                kept.reservation.resize(target) || { let _ = h.0.resize(prev_hold); false }
            } else { kept.reservation.resize(target) };
            if resized { kept.previous = Some((prev.content_version().identity(), hint.clone())); }
        }
        Ok(hint)
    }

    pub(super) fn try_start_look(&mut self) {
        if matches!(&self.network_work.active, Some(ActiveJob::Look(_)) | Some(ActiveJob::Outline { state: OutlineState::Readback(..), .. }))
            || self.network_work.look_ready.is_some() || self.compilation.check().is_err()
            || self.artwork_frame.is_none() || self.network_work.look_wish.is_none() { return; }
        if matches!(&self.network_work.active, Some(ActiveJob::Outline { .. })) { self.network_work.active = None; }
        if self.network_work.retiring.strong_count() > 0 { return; }
        let req = self.network_work.look_wish.take().unwrap();
        let ([_, _, rw, rh], [w4, h4]) = (req.region, layer_render::look_cells(req.region[2], req.region[3], req.side));
        let ok = req.side >= 16 && req.side.is_multiple_of(16) && rw <= 65535 && rh <= 65535 && self.region_in_bounds(req.region)
            && self.source_extent_ready(&req.source)
            && (req.marks.is_empty() || req.marks.len() == (w4 * h4) as usize)
            && !pipelines(&self.device).paint_failed() && self.factory.snap_selection_available(self.document_extent);
        let Some((weights, (resolved, frame, scope))) = ok.then(|| self.factory.object_weights().zip(self.resolve_pinned_snap_frame(&req.source, req.stroke))).flatten() else {
            self.finish_look(layer_render::Look::refused(&req));
            return;
        };
        if self.network_work.half_page.as_ref().is_some_and(|h| h.extent != self.document_extent || !h.picture.matches_target(self, &resolved, req.stroke)) {
            self.network_work.half_page = None;
        }
        let reuse = self.network_work.look_readings.iter().any(|k| k.matches_look(self, &resolved, req.region, req.side, req.stroke));
        let peak = look_peak_bytes(pipelines(&self.device).elem_bytes(), &req, !reuse, self.network_capture_page_bytes());
        let Some(hold) = self.retry_evicting_look(
            Some((&resolved, req.region, req.side, req.stroke)),
            |r| r.admit_network_work(peak),
        ) else { self.finish_look(layer_render::Look::refused(&req)); return; };
        let valid = small_shape(rw, rh, req.side / 4);
        let started = if reuse {
            let at = self.network_work.look_readings.iter().position(|k| k.matches_look(self, &resolved, req.region, req.side, req.stroke)).unwrap();
            let mut kept = self.network_work.look_readings.remove(at);
            if req.previous.is_none() && kept.previous.take().is_some() { kept.reservation.resize(kept.reading.retained_bytes()); }
            self.network_work.look_readings.push(kept);
            self.after_look_reading(&req, Some(hold.clone())).map(|s| s.map(|state| LookJob { request: req.clone(), resolved_source: resolved, frame_eval: Some(frame), valid, reservation: Some(hold), state }))
        } else {
            let halved = rw.max(rh) >= 4 * req.side;
            let covered = halved && self.network_work.half_page.as_ref().is_some_and(|page| page.missing_tiles(req.region).is_empty());
            if !covered && self.factory.memory_budget().import_headroom_bytes() < LOOK_CAPTURE_LIMIT {
                self.network_work.half_page = None;
            }
            let half = halved.then(|| self.ensure_half_page(&req, &resolved, &frame)).flatten();
            self.start_network_reading(weights.clone(), (req.side, req.region), (resolved.clone(), frame, scope), half, false, hold).map(|rjob| {
                let _ = rjob.run.pipelines_ready(&self.compilation, startup::ORDERED);
                Some(LookJob { request: req.clone(), resolved_source: resolved, frame_eval: rjob.frame_eval.clone(), valid, reservation: None, state: LookState::Reading(rjob) })
            })
        };
        match started {
            Ok(Some(job)) => {
                self.warm_look_pipelines();
                self.network_work.active = Some(ActiveJob::Look(Box::new(job)));
            }
            Ok(None) => self.network_work.look_answered_id = Some(req.id),
            Err(_) => self.finish_look(layer_render::Look::refused(&req)),
        }
    }

    pub(crate) fn look_outstanding(&self) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding};
        if self.device_lost { return None; }
        if self.network_work.look_ready.is_some() { return Some(Outstanding::Runnable); }
        match &self.network_work.active {
            Some(ActiveJob::Look(job)) if !job.source_matches(self) => Some(Outstanding::Runnable),
            Some(ActiveJob::Look(job)) => match &job.state {
                LookState::Reading(reading) => self.reading_job_demand(reading, startup::ORDERED),
                LookState::PreparePrevious => Some(if matches!(self.look_previous_ready(), Ok(false)) { Outstanding::Blocked(Input::Compile) } else { Outstanding::Runnable }),
                LookState::Answer { job: answer, .. } => Some(if matches!(answer.pipelines_ready(&self.compilation, startup::ORDERED), Ok(false)) { Outstanding::Blocked(Input::Compile) } else { self.gpu_wait_demand(|| answer.saturated()) }),
                LookState::Readback(rb) => Some(self.gpu_wait_demand(|| !rb.arrived())),
            },
            other => {
                if self.network_work.look_wish.is_none() || self.compilation.check().is_err() || self.artwork_frame.is_none() { return None; }
                match other {
                    Some(ActiveJob::Outline { state: OutlineState::Readback(_, rb), .. }) => Some(self.gpu_wait_demand(|| !rb.arrived())),
                    None => Some(self.gpu_wait_demand(|| self.network_work.retiring.strong_count() > 0)),
                    _ => Some(Outstanding::Runnable),
                }
            }
        }
    }

    pub(crate) fn step_look(&mut self) -> Result<(), GpuRasterError> {
        for _ in 0..PIECES_IN_FLIGHT {
            self.advance_look()?;
            if self.look_outstanding() != Some(frame_demand::Outstanding::Runnable) { break; }
        }
        Ok(())
    }
    fn advance_look(&mut self) -> Result<(), GpuRasterError> {
        if self.network_work_device_lost() { return Ok(()); }
        self.poll_network_readbacks();
        let keep_strokes = [
            self.network_work.look_pinned_eval.as_ref().map(|(s, _, _)| *s),
            self.network_work.look_wish.as_ref().map(|w| w.stroke),
            match &self.network_work.active {
                Some(ActiveJob::Look(job)) => Some(job.request.stroke),
                _ => None,
            },
        ];
        let mut readings = std::mem::take(&mut self.network_work.look_readings);
        readings.retain(|k| self.region_in_bounds(k.reading.region) && k.picture.matches_current(self, keep_strokes));
        self.network_work.look_readings = readings;
        if let Some(hp) = self.network_work.half_page.take()
            && hp.extent == self.document_extent
            && hp.picture.matches_current(self, keep_strokes)
        {
            self.network_work.half_page = Some(hp);
        }
        self.try_start_look();
        let Some(ActiveJob::Look(mut job)) = (if matches!(&self.network_work.active, Some(ActiveJob::Look(_))) { self.network_work.active.take() } else { None }) else { return Ok(()); };
        if !job.source_matches(self) {
            self.network_work.look_readings.clear();
            self.network_work.half_page = None;
            self.network_work.look_pinned_eval = None;
            if self.network_work.look_wish.is_none() {
                self.network_work.look_wish = Some(job.request);
            }
            self.try_start_look();
            return Ok(());
        }
        let next = match job.state {
            LookState::Readback(rb) => Some(LookState::Readback(rb)),
            LookState::Reading(rjob) => {
                let (mut rjob, outcome) = self.step_reading_job(rjob, startup::ORDERED, "object network look reading");
                match outcome {
                    Ok(Some(sub)) => {
                        job.reservation = rjob.reservation.take();
                        let kept = job.reservation.as_ref().is_some_and(|h| self.keep_look_reading(rjob.finish(sub), job.request.source.clone(), job.request.stroke, h));
                        if kept {
                            if job.request.stroke == 0 && self.network_work.look_wish.is_some() {
                                None
                            } else {
                                match self.after_look_reading(&job.request, job.reservation.clone()) {
                                    Ok(Some(state)) => Some(state),
                                    Ok(None) => { self.network_work.look_answered_id = Some(job.request.id); None }
                                    Err(_) => { self.refuse_look(&job.request); None }
                                }
                            }
                        } else { self.refuse_look(&job.request); None }
                    }
                    Ok(None) if matches!(rjob.wait, frame_demand::UnitWait::Parked(_)) => { self.finish_look(layer_render::Look::refused(&job.request)); None }
                    Ok(None) | Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished) => Some(LookState::Reading(rjob)),
                    Err(_) => { self.refuse_look(&job.request); None }
                }
            }
            LookState::PreparePrevious => match self.look_previous_ready() {
                Ok(false) => Some(LookState::PreparePrevious),
                Ok(true) => match self.prepare_look_previous(&job.request, job.valid, job.reservation.as_ref()) {
                    Ok(_) if job.request.stroke == 0 => { self.network_work.look_answered_id = Some(job.request.id); None }
                    Ok(hint) => self.begin_look_answer(&job.request, Some(hint), job.reservation.clone()).map_err(|_| self.refuse_look(&job.request)).ok(),
                    Err(_) => { self.refuse_look(&job.request); None }
                },
                Err(_) => { self.refuse_look(&job.request); None }
            },
            LookState::Answer { job: ajob, _marks, previous } => match self.step_object_answer(ajob) {
                Ok(AnswerStep::Running(ajob)) => Some(LookState::Answer { job: ajob, _marks, previous }),
                Ok(AnswerStep::Ready(decoded)) => {
                    let ([w4, h4], [vw, vh], has_prev) = (decoded.size, job.valid, previous.is_some());
                    let plane = u64::from(w4) * u64::from(h4) * 4;
                    let (masks_bytes, scores_bytes) = (u64::from(GUESSES) * plane, u64::from(GUESSES) * 4);
                    let copy_size = masks_bytes + scores_bytes + if has_prev { plane } else { 0 };
                    Some(LookState::Readback(Readback::submit(&self.device, &self.queue, copy_size, "object network look readback", job.reservation.take(), |enc, dst| {
                        enc.copy_buffer_to_buffer(&decoded.masks, 0, dst, 0, masks_bytes);
                        enc.copy_buffer_to_buffer(&decoded.scores, 0, dst, masks_bytes, scores_bytes);
                        if let Some(prev) = &previous { enc.copy_buffer_to_buffer(prev, 0, dst, masks_bytes + scores_bytes, plane); }
                    }, move |bytes| unpack_look(bytes, [w4 as usize, h4 as usize], [vw as usize, vh as usize], has_prev))))
                }
                Err(_) => { self.refuse_look(&job.request); None }
            },
        };
        if let Some(state) = next { job.state = state; self.network_work.active = Some(ActiveJob::Look(job)); }
        Ok(())
    }

    fn outline_map_active_wish(&self) -> Option<&layer_render::OutlineMapWish> {
        if self.device_lost || self.region_pending() || self.selection_paint_active()
            || !self.compilation.is_idle() || self.compilation.check().is_err()
            || self.network_work.look_wish.is_some() || matches!(&self.network_work.active, Some(ActiveJob::Look(_)))
        { return None; }
        let wish = self.network_work.outline_wish.as_ref()?;
        (!wish.paused && self.source_extent_ready(&wish.source)
            && self.factory.object_weights().is_some_and(|w| w.has_outline())
            && self.factory.snap_selection_available(self.document_extent)).then_some(wish)
    }

    fn outline_done_matches(&self) -> bool { self.network_work.outline_done.as_ref().is_some_and(|eval| self.eval_matches(eval.as_ref())) }

    fn reading_job_demand(&self, job: &ReadingJob, class: compile::Class) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding};
        if matches!(job.run.pipelines_ready(&self.compilation, class), Ok(false)) { return Some(Outstanding::Blocked(Input::Compile)); }
        if job.run.saturated() { return Some(self.gpu_wait_demand(|| job.run.saturated())); }
        if !matches!(job.wait, frame_demand::UnitWait::Ready(_)) { return job.wait.demand(self); }
        if self.image_decode_waiting() { return Some(Outstanding::Blocked(Input::Decode)); }
        Some(Outstanding::Runnable)
    }

    pub(crate) fn outline_map_outstanding(&self) -> Option<frame_demand::Outstanding> {
        use frame_demand::Outstanding;
        if self.network_work.outline_ready.is_some() { return Some(Outstanding::Runnable); }
        let active_outline = matches!(&self.network_work.active, Some(ActiveJob::Outline { .. }));
        if self.network_work.outline_wish.is_none() && !active_outline { return None; }
        if let Some(ActiveJob::Outline { state: OutlineState::Readback(_, rb), .. }) = &self.network_work.active {
            return Some(self.gpu_wait_demand(|| !rb.arrived()));
        }
        if pipelines(&self.device).outline_failed() { return active_outline.then_some(Outstanding::Runnable); }
        self.outline_map_active_wish()?;
        if !active_outline && self.network_work.retiring.strong_count() > 0 { return Some(self.gpu_wait_demand(|| self.network_work.retiring.strong_count() > 0)); }
        if self.outline_done_matches() { return None; }
        match &self.network_work.active {
            Some(ActiveJob::Outline { frame_eval, state: OutlineState::Running(job) }) => {
                if !self.eval_matches(frame_eval.as_ref()) { return Some(Outstanding::Runnable); }
                self.reading_job_demand(job, startup::OTHER)
            }
            Some(_) => None,
            None => Some(Outstanding::Runnable),
        }
    }

    pub(crate) fn prefetch_outline_map(&mut self, busy_interactive: bool) -> Result<(), GpuRasterError> {
        if self.network_work.outline_wish.is_none() && !matches!(&self.network_work.active, Some(ActiveJob::Outline { .. })) { return Ok(()); }
        self.poll_network_readbacks();
        if pipelines(&self.device).outline_failed() {
            if matches!(&self.network_work.active, Some(ActiveJob::Outline { .. })) { self.network_work.active = None; }
            return Ok(());
        }
        if busy_interactive || self.network_work.outline_ready.is_some() { return Ok(()); }
        let Some(wish) = self.outline_map_active_wish().cloned() else { return Ok(()); };
        let Some(weights) = self.factory.object_weights().filter(|w| w.has_outline()) else { return Ok(()); };
        if self.outline_done_matches() { return Ok(()); }
        self.network_work.outline_done = None;
        if matches!(&self.network_work.active, Some(ActiveJob::Outline { frame_eval, .. }) if !self.eval_matches(frame_eval.as_ref())) { self.network_work.active = None; }
        let (job, frame_eval) = match self.network_work.active.take() {
            Some(ActiveJob::Outline { frame_eval, state: OutlineState::Running(job) }) => (job, frame_eval),
            Some(other) => { self.network_work.active = Some(other); return Ok(()); }
            None => {
                if self.network_work.retiring.strong_count() > 0 { return Ok(()); }
                let side = layer_render::OUTLINE_MAP_SIDE;
                let dims = scaled_valid_extent(wish.region[2], wish.region[3], side).map(|n| n.next_multiple_of(16));
                let peak = ReadingSizes::for_elem(pipelines(&self.device).elem_bytes(), dims).outline_peak() + self.network_capture_page_bytes();
                let hold = self.region_in_bounds(wish.region).then(|| self.admit_network_work(peak)).flatten();
                let Some(hold) = hold else { self.network_work.outline_done = Some(self.artwork_frame.clone()); return Ok(()); };
                let Some(target) = self.resolve_snap_frame(&wish.source) else { return Ok(()); };
                match self.start_network_reading(weights, (side, wish.region), target, None, true, hold) {
                    Ok(job) => { let eval = job.frame_eval.clone(); (job, eval) }
                    Err(_) => { self.network_work.outline_done = Some(self.artwork_frame.clone()); return Ok(()); }
                }
            }
        };
        let (mut job, outcome) = self.step_reading_job(job, startup::OTHER, "object network outline");
        match outcome {
            Ok(Some(_)) => {
                let (valid, src) = (job.valid, job.scratch[R_A].as_ref().unwrap());
                let (n_bytes, copy_size) = ((valid[0] * valid[1]) as usize, u64::from((valid[0] * valid[1]).div_ceil(4)) * 4);
                let rb = Readback::submit(&self.device, &self.queue, copy_size, "object network outline readback", job.reservation.take(),
                    |enc, dst| enc.copy_buffer_to_buffer(src, 0, dst, 0, copy_size), move |bytes| Arc::from(&bytes[..n_bytes]));
                self.network_work.active = Some(ActiveJob::Outline { frame_eval, state: OutlineState::Readback(valid, rb) });
            }
            Ok(None) if matches!(job.wait, frame_demand::UnitWait::Parked(_)) => self.network_work.outline_done = Some(frame_eval),
            Ok(None) | Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished) => self.network_work.active = Some(ActiveJob::Outline { frame_eval, state: OutlineState::Running(job) }),
            Err(_) => if !self.refuse_failed_object_network() { self.network_work.outline_done = Some(frame_eval); },
        }
        Ok(())
    }

    pub(crate) fn object_prefetch_outstanding(&self) -> Option<frame_demand::Outstanding> {
        self.look_outstanding().or_else(|| self.outline_map_outstanding())
    }
    pub fn look_runnable(&self) -> bool { self.look_outstanding() == Some(frame_demand::Outstanding::Runnable) }
    pub fn object_prefetch_runnable(&self) -> bool {
        self.object_prefetch_outstanding() == Some(frame_demand::Outstanding::Runnable)
    }
    pub fn step_look_work(&mut self) -> Result<(), GpuRasterError> {
        self.step_look()?;
        self.refresh_memory_limits();
        self.refresh_storage_metrics();
        Ok(())
    }
    pub fn step_object_prefetch(&mut self) -> Result<(), GpuRasterError> {
        self.step_look()?;
        self.prefetch_outline_map(false)?;
        self.refresh_memory_limits();
        self.refresh_storage_metrics();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_snap_previous_grid(&mut self, extent: [u32; 2], sel: &layer_core::Selection) -> Vec<f32> {
        let s4 = 32u32;
        let pipes = pipelines(&self.device).snap(&self.device);
        pollster::block_on(self.compilation.prepare_all(pipes.all().iter().chain(self.selection_clip.pipelines()))).unwrap();
        let mut encoder = CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some("snap previous reader test") });
        self.selection_clip.prepare(&self.device, &mut encoder, extent, &Arc::new(sel.clone())).unwrap();
        let clip_buf = self.selection_clip.buffer.as_ref().unwrap();
        let hint = buffer(&self.device, u64::from(s4 * s4) * 4, "snap previous test hint");
        pipes.buf(
            &self.device, &mut encoder, "shrink_previous",
            Params { size: [extent[0], extent[1], 0, 0], aux: [s4, s4, s4 | (s4 << 16), 0], ..Default::default() },
            [Some(clip_buf), None, Some(&hint), None],
            [s4.div_ceil(8), s4.div_ceil(8)],
        );
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snap previous test readback"),
            size: u64::from(s4 * s4) * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&hint, 0, &readback, 0, u64::from(s4 * s4) * 4);
        encoder.submit(&self.queue);
        let (tx, rx) = std::sync::mpsc::channel();
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let values: Vec<f32> = {
            let data = readback.slice(..).get_mapped_range().unwrap();
            data.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
        };
        readback.unmap();
        values
    }
}
