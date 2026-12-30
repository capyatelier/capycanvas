use super::reading::{Reading, ReservationHold};
use super::steps::{
    ACT_GELU, ACT_NONE, ACT_RELU, Builder, ConvOp, ConvTOp, DenseOp, LN2D_EPS, LN_EPS, PipeKey,
    RES_NONE, RES_POST_ACT, SimpleOp, Slot, Step, StepRunner,
};
use super::weights::{
    CROSS_INNER, DECODER_HEADS, EMB_DIM, GUESSES, MD0_C, MD3_C, MK0_C, MK3_C, PE_COUNT,
    SELF_INNER, TWOWAY_LAYERS, TWOWAY_MLP, TensorMap, UP0_C, UP3_C,
};
use crate::{GpuRasterError, WgpuRasterizer, analysis_compute::buffer};
use std::collections::VecDeque;
use wgpu::util::DeviceExt;

const D_EMB: Slot = 0;
const D_PE: Slot = 1;
const D_SKIP4: Slot = 2;
const D_SKIP8: Slot = 3;
const D_PTS: Slot = 4;
const D_PREV: Slot = 5;
const D_MARKS: Slot = 6;
const D_T: Slot = 7;
const D_Q0: Slot = 8;
const D_Q1: Slot = 9;
const D_Q_PE: Slot = 10;
const D_Q_TMP: Slot = 11;
const D_Q_MLP: Slot = 12;
const D_K0: Slot = 13;
const D_K_PE: Slot = 14;
const D_K_TMP: Slot = 15;
const D_ATTN_Q: Slot = 16;
const D_ATTN_K: Slot = 17;
const D_ATTN_V: Slot = 18;
const D_ATTN_OUT: Slot = 19;
const D_SCORES: Slot = 20;
const D_FLAG: Slot = 21;
const D_U0: Slot = 22;
const D_H0: Slot = 23;
const D_H1: Slot = 24;
const D_WM: Slot = 25;
const D_MASKS_OUT: Slot = 26;
const D_SCORES_OUT: Slot = 27;
const D_SLOTS: usize = 28;

const ATTN_SCRATCH: [Slot; 5] = [D_ATTN_Q, D_ATTN_K, D_ATTN_V, D_SCORES, D_ATTN_OUT];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PromptPoint {
    pub x: f32,
    pub y: f32,
    pub label: i32,
}

#[derive(Clone, Copy)]
pub struct PreviousMask<'a> {
    pub buffer: &'a wgpu::Buffer,
    pub index: u32,
}

pub struct DecodeRequest<'a> {
    pub points: &'a [PromptPoint],
    pub marks: Option<&'a wgpu::Buffer>,
    pub previous_mask: Option<PreviousMask<'a>>,
}

pub struct DecodedMasks {
    pub masks: wgpu::Buffer,
    pub scores: wgpu::Buffer,
    pub size: [u32; 2],
    pub valid: [u32; 2],
    pub revision: u64,
    pub passes: usize,
}

pub struct AnswerJob {
    run: StepRunner,
    bufs: [wgpu::Buffer; D_SLOTS],
    dims: [u32; 2],
    revision: u64,
    valid: [u32; 2],
    passes: usize,
    storage_bytes: u64,
    reservation: Option<ReservationHold>,
}

impl AnswerJob {
    pub fn storage_bytes(&self) -> u64 {
        self.storage_bytes
    }

    pub fn saturated(&self) -> bool {
        self.run.saturated()
    }

    pub(super) fn in_flight(&self) -> u32 {
        self.run.in_flight()
    }

    pub(super) fn pipelines_ready(&self, compilation: &crate::compile::Scope, class: crate::compile::Class) -> Result<bool, GpuRasterError> {
        self.run.pipelines_ready(compilation, class)
    }

    pub(super) fn needs(&self) -> &crate::compile::Needs {
        &self.run.needs
    }

    fn finish(self) -> DecodedMasks {
        let mut iter = self.bufs.into_iter();
        let masks = iter.nth(D_MASKS_OUT).unwrap();
        let scores = iter.next().unwrap();
        DecodedMasks { masks, scores, size: self.dims.map(|d| d / 4), valid: self.valid, revision: self.revision, passes: self.passes }
    }
}

pub enum AnswerStep {
    Running(Box<AnswerJob>),
    Ready(DecodedMasks),
}

fn prepare_prompt_points(points: &[PromptPoint], region: [u32; 4], side: u32) -> Vec<f32> {
    let k = side as f32 / region[2].max(region[3]) as f32;
    let has_box = points.iter().any(|p| p.label == 2 || p.label == 3);
    let ends_pad = points.last().is_some_and(|p| p.label == -1);
    let extra = usize::from(!has_box && !ends_pad);
    let mut out = Vec::with_capacity((points.len() + extra) * 3);
    for p in points {
        out.push((p.x - region[0] as f32 + 0.5) * k - 0.5);
        out.push((p.y - region[1] as f32 + 0.5) * k - 0.5);
        out.push(p.label as f32);
    }
    if extra == 1 {
        out.extend_from_slice(&[0.0, 0.0, -1.0]);
    }
    out
}

pub(super) fn build_answer_steps(
    w: &TensorMap,
    side: u32,
    dims: [u32; 2],
    n_pts: u32,
    eb: u64,
    prev_off: Option<u64>,
    has_marks: bool,
) -> Result<VecDeque<Step>, GpuRasterError> {
    let ([w4, h4], [w8, h8], [w16, h16]) = (dims.map(|d| d / 4), dims.map(|d| d / 8), dims.map(|d| d / 16));
    let (n4, n_cells) = (w4 * h4, w16 * h16);
    let total_tok = 1 + GUESSES + n_pts;
    let d4 = EMB_DIM / 4;
    let mask_plane_f32_bytes = u64::from(n4) * 4;
    let mask_plane_vec4_bytes = u64::from(n4) * 4 * eb;

    let mut steps = VecDeque::new();
    let mut b = Builder::new(&mut steps, w, eb);
    let (mut q_cur, mut q_nxt) = (D_Q0, D_Q1);
    let (mut k_cur, mut k_pe) = (D_K0, D_K_PE);

    if let Some(src_off) = prev_off {
        b.steps.push_back(Step::Copy {
            src: D_PREV,
            src_off,
            dst: D_SCORES,
            size: mask_plane_f32_bytes,
        });
    }

    b.simple(
        SimpleOp {
            key: PipeKey::PromptEmbedPts,
            size: [d4 | (GUESSES << 16), n_pts, b.get("decoder.mask_tokens")?.data_v2(), PE_COUNT],
            aux: [
                b.get("prompt.pe_gaussian")?.data_v2(),
                b.get("prompt.point_embeddings")?.data_v2(),
                b.get("prompt.not_a_point")?.data_v2(),
                b.get("decoder.iou_token")?.data_v2(),
            ],
            values: [side as f32, 0.0, 0.0, 0.0],
            in0: Some(D_PTS),
            use_weights: true,
            in2: None,
            out: D_T,
            groups: [d4.div_ceil(64), total_tok],
        },
        0.001,
    );

    let no_mask_v2 = b.get("prompt.no_mask")?.data_v2();
    if prev_off.is_some() {
        b.simple(
            SimpleOp {
                key: PipeKey::AnyPositive,
                size: [n4, 0, 0, 0],
                aux: [0; 4],
                values: [0.0; 4],
                in0: Some(D_SCORES),
                use_weights: false,
                in2: None,
                out: D_FLAG,
                groups: [1, 1],
            },
            0.001,
        );
        b.simple(
            SimpleOp {
                key: PipeKey::MaskInPack,
                size: [0, n4, 0, 0],
                aux: [0; 4],
                values: [0.0; 4],
                in0: Some(D_SCORES),
                use_weights: false,
                in2: None,
                out: D_ATTN_Q,
                groups: [n4.div_ceil(64), 1],
            },
            0.002,
        );
        b.conv(ConvOp {
            pair: b.pair("prompt_encoder.mask_downscaling.0")?, h_in: h4, w_in: w4,
            h_out: h8, w_out: w8, c_in: 1, c_out: MD0_C, ksz: 2, stride: 2,
            act: ACT_NONE, in0: D_ATTN_Q, out: D_ATTN_K,
        });
        b.norm_same("prompt_encoder.mask_downscaling.1", [h8, w8, MD0_C], ACT_GELU, LN2D_EPS, (D_ATTN_K, None, D_ATTN_V))?;
        b.conv(ConvOp {
            pair: b.pair("prompt_encoder.mask_downscaling.3")?, h_in: h8, w_in: w8,
            h_out: h16, w_out: w16, c_in: MD0_C, c_out: MD3_C, ksz: 2, stride: 2,
            act: ACT_NONE, in0: D_ATTN_V, out: D_ATTN_K,
        });
        b.norm_same("prompt_encoder.mask_downscaling.4", [h16, w16, MD3_C], ACT_GELU, LN2D_EPS, (D_ATTN_K, None, D_ATTN_V))?;
        b.linear("prompt_encoder.mask_downscaling.6", [n_cells, EMB_DIM, MD3_C], ACT_NONE, D_ATTN_V, k_pe)?;
        b.simple(
            SimpleOp {
                key: PipeKey::SelectMaskHint,
                size: [n_cells, d4, 0, 0],
                aux: [no_mask_v2, 0, 0, 0],
                values: [0.0; 4],
                in0: Some(k_pe),
                use_weights: true,
                in2: Some(D_FLAG),
                out: D_K_TMP,
                groups: [d4.div_ceil(64), n_cells],
            },
            0.004,
        );
    } else {
        b.simple(
            SimpleOp {
                key: PipeKey::PromptNoMask,
                size: [n_cells, d4, 0, 0],
                aux: [no_mask_v2, 0, 0, 0],
                values: [0.0; 4],
                in0: None,
                use_weights: true,
                in2: None,
                out: D_K_TMP,
                groups: [d4.div_ceil(64), n_cells],
            },
            0.002,
        );
    }

    b.add(n_cells * d4, D_EMB, D_K_TMP, k_pe);
    if has_marks {
        b.simple(
            SimpleOp {
                key: PipeKey::MaskInPack,
                size: [1, n4, 0, 0],
                aux: [0; 4],
                values: [0.0; 4],
                in0: Some(D_MARKS),
                use_weights: false,
                in2: None,
                out: D_ATTN_Q,
                groups: [n4.div_ceil(64), 1],
            },
            0.002,
        );
    } else {
        b.steps.push_back(Step::Clear { dst: D_ATTN_Q, size: mask_plane_vec4_bytes });
    }
    b.conv(ConvOp {
        pair: b.pair("prompt_encoder.marks.0")?, h_in: h4, w_in: w4,
        h_out: h8, w_out: w8, c_in: 2, c_out: MK0_C, ksz: 2, stride: 2,
        act: ACT_NONE, in0: D_ATTN_Q, out: D_ATTN_K,
    });
    b.norm_same("prompt_encoder.marks.1", [h8, w8, MK0_C], ACT_GELU, LN2D_EPS, (D_ATTN_K, None, D_ATTN_V))?;
    b.conv(ConvOp {
        pair: b.pair("prompt_encoder.marks.3")?, h_in: h8, w_in: w8,
        h_out: h16, w_out: w16, c_in: MK0_C, c_out: MK3_C, ksz: 2, stride: 2,
        act: ACT_GELU, in0: D_ATTN_V, out: D_ATTN_K,
    });
    b.dense(
        n_cells,
        DenseOp {
            pair: b.pair("prompt_encoder.marks.5")?, n: EMB_DIM, k: MK3_C, act: ACT_NONE,
            res: RES_POST_ACT, crop_in: false, in_off: 0, out_off: 0, out_w: 0, in_w: 0,
            in0: D_ATTN_K, in2: Some(k_pe), out: k_cur,
        },
    );

    for layer in 0..TWOWAY_LAYERS {
        let p = format!("mask_decoder.transformer.layers.{layer}");
        if layer == 0 {
            b.dec_attn(&format!("{p}.self_attn"), SELF_INNER, [total_tok, total_tok], [D_T, D_T, D_T, D_Q_TMP], ATTN_SCRATCH)?;
            b.norm_same(&format!("{p}.norm1"), [1, total_tok, EMB_DIM], ACT_NONE, LN_EPS, (D_Q_TMP, None, q_cur))?;
        } else {
            b.dec_attn(&format!("{p}.self_attn"), SELF_INNER, [total_tok, total_tok], [D_Q_PE, D_Q_PE, q_cur, D_Q_TMP], ATTN_SCRATCH)?;
            b.norm_same(&format!("{p}.norm1"), [1, total_tok, EMB_DIM], ACT_NONE, LN_EPS, (D_Q_TMP, Some(q_cur), q_nxt))?;
            std::mem::swap(&mut q_cur, &mut q_nxt);
        }
        b.add(total_tok * d4, q_cur, D_T, D_Q_PE);
        b.add(n_cells * d4, k_cur, D_PE, k_pe);
        b.dec_attn(&format!("{p}.cross_attn_token_to_image"), CROSS_INNER, [total_tok, n_cells], [D_Q_PE, k_pe, k_cur, D_Q_TMP], ATTN_SCRATCH)?;
        b.norm_same(&format!("{p}.norm2"), [1, total_tok, EMB_DIM], ACT_NONE, LN_EPS, (D_Q_TMP, Some(q_cur), q_nxt))?;
        std::mem::swap(&mut q_cur, &mut q_nxt);
        b.linear(&format!("{p}.mlp.lin1"), [total_tok, TWOWAY_MLP, EMB_DIM], ACT_RELU, q_cur, D_Q_MLP)?;
        b.linear(&format!("{p}.mlp.lin2"), [total_tok, EMB_DIM, TWOWAY_MLP], ACT_NONE, D_Q_MLP, D_Q_TMP)?;
        b.norm_same(&format!("{p}.norm3"), [1, total_tok, EMB_DIM], ACT_NONE, LN_EPS, (D_Q_TMP, Some(q_cur), q_nxt))?;
        std::mem::swap(&mut q_cur, &mut q_nxt);
        b.add(total_tok * d4, q_cur, D_T, D_Q_PE);
        b.dec_attn(&format!("{p}.cross_attn_image_to_token"), CROSS_INNER, [n_cells, total_tok], [k_pe, D_Q_PE, q_cur, D_K_TMP], ATTN_SCRATCH)?;
        b.norm_same(&format!("{p}.norm4"), [h16, w16, EMB_DIM], ACT_NONE, LN_EPS, (D_K_TMP, Some(k_cur), k_pe))?;
        std::mem::swap(&mut k_cur, &mut k_pe);
    }

    b.add(n_cells * d4, k_cur, D_PE, k_pe);
    b.dec_attn("mask_decoder.transformer.final_attn_token_to_image", CROSS_INNER, [total_tok, n_cells], [D_Q_PE, k_pe, k_cur, D_Q_TMP], ATTN_SCRATCH)?;
    b.norm_same("mask_decoder.transformer.norm_final_attn", [1, total_tok, EMB_DIM], ACT_NONE, LN_EPS, (D_Q_TMP, Some(q_cur), q_nxt))?;
    std::mem::swap(&mut q_cur, &mut q_nxt);

    b.conv_t(ConvTOp {
        pair: b.pair("mask_decoder.output_upscaling.0")?, h_in: h16, w_in: w16,
        c_in: EMB_DIM, c_out: UP0_C, act: ACT_NONE, in0: k_cur, skip: D_SKIP8, out: k_pe,
    });
    b.norm_same("mask_decoder.output_upscaling.1", [h8, w8, UP0_C], ACT_GELU, LN2D_EPS, (k_pe, None, k_cur))?;
    b.conv_t(ConvTOp {
        pair: b.pair("mask_decoder.output_upscaling.3")?, h_in: h8, w_in: w8,
        c_in: UP0_C, c_out: UP3_C, act: ACT_GELU, in0: k_cur, skip: D_SKIP4, out: D_U0,
    });

    for h in 0..GUESSES {
        let p = format!("mask_decoder.output_hypernetworks_mlps.{h}.layers");
        b.dense(
            1,
            DenseOp {
                pair: b.pair(&format!("{p}.0"))?, n: EMB_DIM, k: EMB_DIM, act: ACT_RELU,
                res: RES_NONE, crop_in: false, in_off: 1 + h, out_off: 0, out_w: 0, in_w: 0,
                in0: q_cur, in2: None, out: D_H0,
            },
        );
        b.linear(&format!("{p}.1"), [1, EMB_DIM, EMB_DIM], ACT_RELU, D_H0, D_H1)?;
        b.dense(
            1,
            DenseOp {
                pair: b.pair(&format!("{p}.2"))?, n: UP3_C, k: EMB_DIM, act: ACT_NONE,
                res: RES_NONE, crop_in: false, in_off: 0, out_off: h, out_w: 0, in_w: 0,
                in0: D_H1, in2: None, out: D_WM,
            },
        );
    }

    b.simple(
        SimpleOp {
            key: PipeKey::MaskLogits,
            size: [h4, w4, UP3_C / 4, GUESSES],
            aux: [0; 4],
            values: [0.0; 4],
            in0: Some(D_U0),
            use_weights: false,
            in2: Some(D_WM),
            out: D_MASKS_OUT,
            groups: [w4.div_ceil(8), h4.div_ceil(8)],
        },
        0.015,
    );

    b.linear("mask_decoder.iou_prediction_head.layers.0", [1, EMB_DIM, EMB_DIM], ACT_RELU, q_cur, D_H0)?;
    b.linear("mask_decoder.iou_prediction_head.layers.1", [1, EMB_DIM, EMB_DIM], ACT_RELU, D_H0, D_H1)?;
    b.linear("mask_decoder.iou_prediction_head.layers.2", [1, GUESSES, EMB_DIM], ACT_NONE, D_H1, D_H0)?;
    b.simple(
        SimpleOp {
            key: PipeKey::ScoresOut,
            size: [GUESSES, 0, 0, 0],
            aux: [0; 4],
            values: [0.0; 4],
            in0: Some(D_H0),
            use_weights: false,
            in2: None,
            out: D_SCORES_OUT,
            groups: [GUESSES.div_ceil(64), 1],
        },
        0.001,
    );

    Ok(steps)
}

struct AnswerSizes {
    pts: u64,
    tok: u64,
    q_mlp: u64,
    k: u64,
    attn: u64,
    scores: u64,
    u0: u64,
    h: u64,
    wm: u64,
    masks: u64,
    scores_out: u64,
}

impl AnswerSizes {
    fn for_dims(eb: u64, dims: [u32; 2], n_pts: u32) -> Self {
        let ([w4, h4], [w16, h16]) = (dims.map(|d| d / 4), dims.map(|d| d / 16));
        let (n4, n_cells, total_tok) = (u64::from(w4) * u64::from(h4), w16 * h16, 1 + GUESSES + n_pts);
        let plane = n4 * 4;
        Self {
            pts: (u64::from(n_pts) * 12).max(16),
            tok: (u64::from(total_tok) * u64::from(EMB_DIM) * eb).max(16),
            q_mlp: (u64::from(total_tok) * u64::from(TWOWAY_MLP) * eb).max(16),
            k: u64::from(n_cells) * u64::from(EMB_DIM) * eb,
            attn: (u64::from(n_cells) * u64::from(CROSS_INNER) * eb).max(u64::from(total_tok) * u64::from(SELF_INNER) * eb),
            scores: plane
                .max(u64::from(DECODER_HEADS) * u64::from(total_tok) * u64::from(n_cells.div_ceil(4)) * 16)
                .max(u64::from(DECODER_HEADS) * u64::from(n_cells) * u64::from(total_tok.div_ceil(4)) * 16)
                .max(u64::from(DECODER_HEADS) * u64::from(total_tok) * u64::from(total_tok.div_ceil(4)) * 16),
            u0: n4 * u64::from(UP3_C) * eb,
            h: u64::from(EMB_DIM) * eb,
            wm: u64::from(GUESSES) * u64::from(UP3_C) * eb,
            masks: u64::from(GUESSES) * plane,
            scores_out: (u64::from(GUESSES) * 4).max(16),
        }
    }

    fn total(&self) -> u64 {
        self.pts + self.tok * 5 + self.q_mlp + self.k * 3 + self.attn * 4 + self.scores + 16 + self.u0 + self.h * 2 + self.wm + self.masks + self.scores_out
    }
}

pub(super) fn answer_working_bytes(eb: u64, dims: [u32; 2], n_pts: u32) -> u64 {
    AnswerSizes::for_dims(eb, dims, n_pts).total()
}

impl WgpuRasterizer {
    pub(super) fn begin_answer_for_reading(
        &self,
        reading: &Reading,
        request: &DecodeRequest<'_>,
        reservation: Option<ReservationHold>,
    ) -> Result<Box<AnswerJob>, GpuRasterError> {
        let (side, dims) = (reading.side, reading.dims);
        let plane = u64::from(dims[0] / 4) * u64::from(dims[1] / 4) * 4;
        let prev_off = match request.previous_mask {
            Some(prev) => {
                let off = u64::from(prev.index) * plane;
                if off + plane > prev.buffer.size() { return Err(GpuRasterError::InvalidExtent); }
                Some(off)
            }
            None => None,
        };
        if request.marks.is_some_and(|m| m.size() < plane * 2) { return Err(GpuRasterError::InvalidExtent); }
        let eb = reading.pipelines.elem_bytes();
        let pts_data = prepare_prompt_points(request.points, reading.region, side);
        let n_pts = (pts_data.len() / 3) as u32;
        let steps = build_answer_steps(&reading.weights.tensors, side, dims, n_pts, eb, prev_off, request.marks.is_some())?;
        let sz = AnswerSizes::for_dims(eb, dims, n_pts);
        let limits = self.device.limits();
        if sz.scores > limits.max_storage_buffer_binding_size || sz.scores > limits.max_buffer_size {
            return Err(GpuRasterError::ExtentUnsupported);
        }
        let pts_bytes: Vec<u8> = pts_data.iter().flat_map(|v| v.to_le_bytes()).collect();
        let pts_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("object network points"),
            contents: if pts_bytes.is_empty() { &[0u8; 16] } else { &pts_bytes },
            usage: wgpu::BufferUsages::STORAGE,
        });
        let dummy = &reading.pipelines.dummy;
        let flag_buf = if request.previous_mask.is_some() { buffer(&self.device, 16, "object network flag") } else { dummy.clone() };
        let bufs = [
            reading.emb.clone(), reading.pe.clone(), reading.skip4.clone(), reading.skip8.clone(), pts_buf,
            request.previous_mask.map_or_else(|| dummy.clone(), |p| p.buffer.clone()),
            request.marks.map_or_else(|| dummy.clone(), wgpu::Buffer::clone),
            buffer(&self.device, sz.tok, "object network tokens"),
            buffer(&self.device, sz.tok, "object network q0"),
            buffer(&self.device, sz.tok, "object network q1"),
            buffer(&self.device, sz.tok, "object network q pe"),
            buffer(&self.device, sz.tok, "object network q tmp"),
            buffer(&self.device, sz.q_mlp, "object network q mlp"),
            buffer(&self.device, sz.k, "object network k0"),
            buffer(&self.device, sz.k, "object network k pe"),
            buffer(&self.device, sz.k, "object network k tmp"),
            buffer(&self.device, sz.attn, "object network attn q"),
            buffer(&self.device, sz.attn, "object network attn k"),
            buffer(&self.device, sz.attn, "object network attn v"),
            buffer(&self.device, sz.attn, "object network attn out"),
            buffer(&self.device, sz.scores, "object network scores"),
            flag_buf,
            buffer(&self.device, sz.u0, "object network up"),
            buffer(&self.device, sz.h, "object network h0"),
            buffer(&self.device, sz.h, "object network h1"),
            buffer(&self.device, sz.wm, "object network wm"),
            buffer(&self.device, sz.masks, "object network masks"),
            buffer(&self.device, sz.scores_out, "object network scores out"),
        ];
        let storage_bytes = bufs[D_PTS].size() + bufs[D_T..].iter().map(wgpu::Buffer::size).sum::<u64>()
            - if request.previous_mask.is_some() { 0 } else { dummy.size() };
        let run = StepRunner::new(&self.device, reading.weights.clone(), reading.pipelines.clone(), steps);
        Ok(Box::new(AnswerJob { run, bufs, dims, revision: reading.revision, valid: reading.valid, passes: 0, storage_bytes, reservation }))
    }

    pub fn step_object_answer(&mut self, mut job: Box<AnswerJob>) -> Result<AnswerStep, GpuRasterError> {
        let progress = {
            let refs: [&wgpu::Buffer; D_SLOTS] = std::array::from_fn(|i| &job.bufs[i]);
            job.run.step_work(self, crate::startup::ORDERED, &refs, None, "object network answer", job.reservation.clone())?
        };
        if let Some(p) = progress {
            self.metrics.command_passes += p.command_passes;
            job.passes += p.dispatches;
            if p.done {
                return Ok(AnswerStep::Ready(job.finish()));
            }
        }
        Ok(AnswerStep::Running(job))
    }
}
