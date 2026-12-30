use super::weights::{AffinePair, DECODER_HEADS, EMB_DIM, NormPair, TensorDesc, TensorMap};
use crate::{
    GpuRasterError, PipelineDevice,
    analysis_compute::{Params, buffer},
    compile,
    deferred::Deferred,
    submission::{CommandEncoder, Submission},
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicU32, Ordering}};

pub(super) const ACT_NONE: u32 = 0;
pub(super) const ACT_GELU: u32 = 1;
pub(super) const ACT_RELU: u32 = 2;

pub(super) const RES_NONE: u32 = 0;
pub(super) const RES_PRE_ACT: u32 = 1;
pub(super) const RES_POST_ACT: u32 = 2;

pub(super) const LN_EPS: f32 = 1e-5;
pub(super) const LN2D_EPS: f32 = 1e-6;

pub(crate) const MAX_IN_FLIGHT: u32 = 2;
pub(super) const PIECES_IN_FLIGHT: u32 = if cfg!(target_arch = "wasm32") { 8 } else { MAX_IN_FLIGHT };
pub(crate) const SUBMISSION_MS: f64 = 4.0;
pub(crate) const PASS_NOMINAL_MS: f64 = 0.72;
const WINDOWS: &str = include_str!("windows.wgsl");
const WORK_NOMINAL_MS: f64 = 62.5;
const LEAST_SLOWNESS: f64 = 0.001;
const MOST_SLOWNESS: f64 = 1.0;

pub(super) type Slot = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum PipeKey {
    Dense { qkind: u32, act: u32, res: u32, crop_in: bool },
    ConvKxk { qkind: u32, ksz: u32, stride: u32, act: u32 },
    Dw3x3 { qkind: u32, stride: u32, act: u32 },
    ConvT2x2 { act: u32 },
    LayerNorm { act: u32, has_res: bool },
    WinAttnQk,
    WinAttnPv,
    DecAttnQk,
    DecAttnPv,
    AttnSoftmax,
    ElementwiseAdd,
    SelectMaskHint,
    PromptPeGrid,
    PromptNoMask,
    PreprocessTile,
    DownsampleHalfTile,
    PreprocessHalf,
    FinalizeImage,
    MaskInPack,
    AnyPositive,
    PromptEmbedPts,
    MaskLogits,
    ScoresOut,
    OutlinePack,
}

impl PipeKey {
    fn entry(self) -> &'static str {
        match self {
            Self::Dense { .. } => "dense_8x4",
            Self::ConvKxk { .. } => "conv_kxk_4x4",
            Self::Dw3x3 { .. } => "dw_conv3x3_4x4",
            Self::ConvT2x2 { .. } => "conv_t2x2_4x4",
            Self::LayerNorm { .. } => "layer_norm",
            Self::WinAttnQk => "win_attn_qk",
            Self::WinAttnPv => "win_attn_pv",
            Self::DecAttnQk => "dec_attn_qk",
            Self::DecAttnPv => "dec_attn_pv",
            Self::AttnSoftmax => "attn_softmax",
            Self::ElementwiseAdd => "elementwise_add",
            Self::SelectMaskHint => "select_mask_hint",
            Self::PromptPeGrid => "prompt_pe_grid",
            Self::PromptNoMask => "prompt_no_mask",
            Self::PreprocessTile => "preprocess_tile",
            Self::DownsampleHalfTile => "downsample_half_tile",
            Self::PreprocessHalf => "preprocess_half",
            Self::FinalizeImage => "finalize_image",
            Self::MaskInPack => "mask_in_pack",
            Self::AnyPositive => "any_positive",
            Self::PromptEmbedPts => "prompt_embed_pts",
            Self::MaskLogits => "mask_logits",
            Self::ScoresOut => "scores_out",
            Self::OutlinePack => "outline_pack",
        }
    }

    fn constants(self) -> Vec<(&'static str, f64)> {
        match self {
            Self::Dense { qkind, act, res, crop_in } => vec![
                ("QKIND", f64::from(qkind)),
                ("ACT", f64::from(act)),
                ("RES", f64::from(res)),
                ("CROP_IN", f64::from(u32::from(crop_in))),
            ],
            Self::ConvKxk { qkind, ksz, stride, act } => vec![
                ("QKIND", f64::from(qkind)),
                ("KSZ", f64::from(ksz)),
                ("STRIDE", f64::from(stride)),
                ("ACT", f64::from(act)),
            ],
            Self::Dw3x3 { qkind, stride, act } => vec![
                ("QKIND", f64::from(qkind)),
                ("STRIDE", f64::from(stride)),
                ("ACT", f64::from(act)),
            ],
            Self::ConvT2x2 { act } => vec![("ACT", f64::from(act))],
            Self::LayerNorm { act, has_res } => vec![
                ("ACT", f64::from(act)),
                ("HAS_RES", f64::from(u32::from(has_res))),
            ],
            _ => Vec::new(),
        }
    }

    fn is_to_f32(self) -> bool {
        matches!(
            self,
            Self::PreprocessTile
                | Self::DownsampleHalfTile
                | Self::PreprocessHalf
                | Self::WinAttnQk
                | Self::DecAttnQk
                | Self::AttnSoftmax
                | Self::MaskLogits
                | Self::ScoresOut
                | Self::OutlinePack
        )
    }

    fn is_from_f32(self) -> bool {
        matches!(
            self,
            Self::FinalizeImage | Self::MaskInPack | Self::AnyPositive | Self::PromptEmbedPts
        )
    }
}

pub(super) struct Dispatch<'a> {
    pub(super) key: PipeKey,
    pub(super) params: Params,
    pub(super) inputs: [Option<&'a wgpu::Buffer>; 3],
    pub(super) output: &'a wgpu::Buffer,
    pub(super) texture: Option<&'a wgpu::TextureView>,
    pub(super) groups: [u32; 2],
}

pub(crate) struct Pipelines {
    layout: crate::bindings::Layout,
    pipeline_layout: wgpu::PipelineLayout,
    core_module: Deferred<wgpu::ShaderModule>,
    to_f32_module: Deferred<wgpu::ShaderModule>,
    from_f32_module: Deferred<wgpu::ShaderModule>,
    pub(super) dummy: wgpu::Buffer,
    texture: wgpu::TextureView,
    pub(super) use_f16: bool,
    pub(super) cache: Mutex<HashMap<PipeKey, Deferred<wgpu::ComputePipeline>>>,
    pub(super) slowness: Arc<Mutex<f64>>,
    snap_pipelines: std::sync::OnceLock<Arc<super::snap::SnapPipelines>>,
}

impl Pipelines {
    fn new(device: &PipelineDevice) -> Self {
        let mut entries = vec![crate::bindings::buffer(
            0,
            wgpu::ShaderStages::COMPUTE,
            wgpu::BufferBindingType::Uniform,
            false,
            None,
        )];
        for binding in 1..=4 {
            entries.push(crate::bindings::buffer(
                binding,
                wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Storage { read_only: binding != 4 },
                false,
                None,
            ));
        }
        entries.push(crate::bindings::texture(5, wgpu::ShaderStages::COMPUTE, false));
        let layout = crate::bindings::layout(device, "object network", &entries);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("object network"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let use_f16 = device.features().contains(wgpu::Features::SHADER_F16);
        let f_preamble = if use_f16 { "enable f16;\nalias F = f16;\n" } else { "alias F = f32;\n" };
        let core_preamble = if use_f16 {
            "enable f16;\nalias F = f16;\nalias ACC = f16;\n"
        } else {
            "alias F = f32;\nalias ACC = f32;\n"
        };
        let core_module = Deferred::wgsl(
            device,
            "object network core",
            format!("{core_preamble}{WINDOWS}{}", include_str!("core.wgsl")),
        );
        let to_f32_module = Deferred::wgsl(
            device,
            "object network to_f32",
            format!(
                "{f_preamble}{}\n{WINDOWS}{}",
                crate::working_color::shader(device),
                include_str!("to_f32.wgsl")
            ),
        );
        let from_f32_module = Deferred::wgsl(
            device,
            "object network from_f32",
            format!("{f_preamble}{}", include_str!("from_f32.wgsl")),
        );
        let texture = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("object network dummy tex"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            layout,
            pipeline_layout,
            core_module,
            to_f32_module,
            from_f32_module,
            dummy: buffer(device, 16, "object network dummy"),
            texture,
            use_f16,
            cache: Mutex::new(HashMap::new()),
            slowness: Arc::new(Mutex::new(1.0)),
            snap_pipelines: std::sync::OnceLock::new(),
        }
    }

    pub(super) fn snap(&self, device: &PipelineDevice) -> &Arc<super::snap::SnapPipelines> {
        self.snap_pipelines.get_or_init(|| Arc::new(super::snap::SnapPipelines::new(device)))
    }

    pub(crate) fn paint_failed(&self) -> bool {
        self.cache.lock().unwrap().iter().any(|(key, pipe)| *key != PipeKey::OutlinePack && pipe.error().is_some())
            || self.snap_pipelines.get().is_some_and(|snap| snap.all().iter().any(|pipe| pipe.error().is_some()))
    }

    pub(crate) fn outline_failed(&self) -> bool {
        self.cache.lock().unwrap().get(&PipeKey::OutlinePack).is_some_and(|pipe| pipe.error().is_some())
    }

    pub(super) fn elem_bytes(&self) -> u64 {
        if self.use_f16 { 2 } else { 4 }
    }

    pub(super) fn get(&self, device: &PipelineDevice, key: PipeKey) -> Deferred<wgpu::ComputePipeline> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(pipe) = cache.get(&key) {
            return pipe.clone();
        }
        let module = if key.is_to_f32() {
            &self.to_f32_module
        } else if key.is_from_f32() {
            &self.from_f32_module
        } else {
            &self.core_module
        };
        let pipe = Deferred::specialized(
            device,
            format!("object network {}", key.entry()),
            &self.pipeline_layout,
            module,
            key.entry(),
            key.constants(),
        );
        cache.insert(key, pipe.clone());
        pipe
    }

    pub(super) fn collect(
        &self,
        device: &PipelineDevice,
        keys: impl IntoIterator<Item = PipeKey>,
    ) -> Vec<Deferred<wgpu::ComputePipeline>> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for key in keys {
            if seen.insert(key) {
                out.push(self.get(device, key));
            }
        }
        out
    }


    pub(crate) fn slowness(&self) -> f64 { *self.slowness.lock().unwrap() }

    pub(super) fn encode(&self, device: &PipelineDevice, encoder: &mut CommandEncoder, call: Dispatch<'_>) {
        let pipeline = self.get(device, call.key);
        let label = call.key.entry();
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: true,
        });
        {
            let mut bytes = uniform.slice(..).get_mapped_range_mut().expect("new mapped uniform");
            let mut packed = [0u8; 64];
            packed[..16].copy_from_slice(call.params.size.map(u32::to_ne_bytes).as_flattened());
            packed[16..32].copy_from_slice(call.params.aux.map(u32::to_ne_bytes).as_flattened());
            packed[32..48].copy_from_slice(call.params.values.map(f32::to_ne_bytes).as_flattened());
            packed[48..].copy_from_slice(call.params.weights.map(f32::to_ne_bytes).as_flattened());
            bytes.copy_from_slice(&packed);
        }
        uniform.unmap();
        let group = crate::bindings::group(
            device,
            label,
            &self.layout,
            [
                uniform.as_entire_binding(),
                call.inputs[0].unwrap_or(&self.dummy).as_entire_binding(),
                call.inputs[1].unwrap_or(&self.dummy).as_entire_binding(),
                call.inputs[2].unwrap_or(&self.dummy).as_entire_binding(),
                call.output.as_entire_binding(),
                wgpu::BindingResource::TextureView(call.texture.unwrap_or(&self.texture)),
            ],
        );
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(call.groups[0], call.groups[1], 1);
    }
}

pub(crate) fn pipelines(device: &PipelineDevice) -> &Arc<Pipelines> {
    device.object_network_pipelines.get_or_init(|| Arc::new(Pipelines::new(device)))
}

#[derive(Clone, Default)]
pub(crate) struct InFlightCounter(Arc<AtomicU32>);

pub(crate) struct InFlightGuard(Arc<AtomicU32>);

impl InFlightCounter {
    pub(crate) fn count(&self) -> u32 { self.0.load(Ordering::Acquire) }
    pub(crate) fn active(&self) -> bool { self.count() > 0 }
    pub(crate) fn saturated(&self) -> bool { self.count() >= MAX_IN_FLIGHT }
    pub(crate) fn acquire(&self) -> InFlightGuard {
        self.0.fetch_add(1, Ordering::AcqRel);
        InFlightGuard(self.0.clone())
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}

pub(super) fn paced(slowness: f64, nominal_ms: f64, busy_ms: f64) -> f64 {
    (slowness * 0.75 + busy_ms / nominal_ms * 0.25).clamp(LEAST_SLOWNESS, MOST_SLOWNESS)
}

pub(super) struct InFlight {
    _guard: InFlightGuard,
    slowness: Arc<Mutex<f64>>,
    nominal_ms: f64,
    submitted: web_time::Instant,
    earlier: Arc<OnceLock<web_time::Instant>>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.nominal_ms > 0.0 {
            let busy_ms = crate::frame_pace::busy_ms(self.earlier.get().copied(), self.submitted, web_time::Instant::now());
            let mut slowness = self.slowness.lock().unwrap();
            *slowness = paced(*slowness, self.nominal_ms, busy_ms);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct DenseOp {
    pub(super) pair: AffinePair,
    pub(super) n: u32,
    pub(super) k: u32,
    pub(super) act: u32,
    pub(super) res: u32,
    pub(super) crop_in: bool,
    pub(super) in_off: u32,
    pub(super) out_off: u32,
    pub(super) out_w: u32,
    pub(super) in_w: u32,
    pub(super) in0: Slot,
    pub(super) in2: Option<Slot>,
    pub(super) out: Slot,
}

impl DenseOp {
    pub(super) fn key(self) -> PipeKey {
        PipeKey::Dense { qkind: self.pair.w.qkind, act: self.act, res: self.res, crop_in: self.crop_in }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ConvOp {
    pub(super) pair: AffinePair,
    pub(super) h_in: u32,
    pub(super) w_in: u32,
    pub(super) h_out: u32,
    pub(super) w_out: u32,
    pub(super) c_in: u32,
    pub(super) c_out: u32,
    pub(super) ksz: u32,
    pub(super) stride: u32,
    pub(super) act: u32,
    pub(super) in0: Slot,
    pub(super) out: Slot,
}

impl ConvOp {
    pub(super) fn key(self) -> PipeKey {
        PipeKey::ConvKxk { qkind: self.pair.w.qkind, ksz: self.ksz, stride: self.stride, act: self.act }
    }
}

#[derive(Clone, Copy)]
pub(super) struct DwOp {
    pub(super) pair: AffinePair,
    pub(super) h_in: u32,
    pub(super) w_in: u32,
    pub(super) h_out: u32,
    pub(super) w_out: u32,
    pub(super) ch: u32,
    pub(super) stride: u32,
    pub(super) act: u32,
    pub(super) top_halo: u32,
    pub(super) in0: Slot,
    pub(super) out: Slot,
}

impl DwOp {
    pub(super) fn key(self) -> PipeKey {
        PipeKey::Dw3x3 { qkind: self.pair.w.qkind, stride: self.stride, act: self.act }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ConvTOp {
    pub(super) pair: AffinePair,
    pub(super) h_in: u32,
    pub(super) w_in: u32,
    pub(super) c_in: u32,
    pub(super) c_out: u32,
    pub(super) act: u32,
    pub(super) in0: Slot,
    pub(super) skip: Slot,
    pub(super) out: Slot,
}

impl ConvTOp {
    pub(super) fn key(self) -> PipeKey {
        PipeKey::ConvT2x2 { act: self.act }
    }
}

#[derive(Clone, Copy)]
pub(super) struct LnOp {
    pub(super) norm: NormPair,
    pub(super) h_in: u32,
    pub(super) w_in: u32,
    pub(super) h_out: u32,
    pub(super) w_out: u32,
    pub(super) ch: u32,
    pub(super) act: u32,
    pub(super) eps: f32,
    pub(super) in0: Slot,
    pub(super) in2: Option<Slot>,
    pub(super) out: Slot,
}

impl LnOp {
    pub(super) fn key(self) -> PipeKey {
        PipeKey::LayerNorm { act: self.act, has_res: self.in2.is_some() }
    }
}

#[derive(Clone, Copy)]
pub(super) struct WindowAttnOp {
    pub(super) dims: [u32; 2],
    pub(super) padded: [u32; 2],
    pub(super) win: u32,
    pub(super) heads: u32,
    pub(super) hd4: u32,
    pub(super) bias_v2: u32,
    pub(super) qkv: Slot,
    pub(super) scores: Slot,
    pub(super) out: Slot,
}

#[derive(Clone, Copy)]
pub(super) struct DecAttnOp {
    pub(super) n_q: u32,
    pub(super) n_k: u32,
    pub(super) heads: u32,
    pub(super) hd4: u32,
    pub(super) q: Slot,
    pub(super) k: Slot,
    pub(super) v: Slot,
    pub(super) scores: Slot,
    pub(super) out: Slot,
}

#[derive(Clone, Copy)]
pub(super) struct SimpleOp {
    pub(super) key: PipeKey,
    pub(super) size: [u32; 4],
    pub(super) aux: [u32; 4],
    pub(super) values: [f32; 4],
    pub(super) in0: Option<Slot>,
    pub(super) use_weights: bool,
    pub(super) in2: Option<Slot>,
    pub(super) out: Slot,
    pub(super) groups: [u32; 2],
}

#[derive(Clone, Copy)]
pub(super) enum WorkKind {
    Dense(DenseOp),
    ConvKxk(ConvOp),
    Dw3x3(DwOp),
    ConvT2x2(ConvTOp),
    LayerNorm(LnOp),
    WindowAttn(WindowAttnOp),
    DecAttn(DecAttnOp),
    PreprocessHalf { w: u32, ww: u32, hh: u32, region: [u32; 4], half_extent: [u32; 2], out: Slot },
    FinalizeImage { w: u32, ww: u32, hh: u32, in0: Slot, out: Slot },
    Simple(SimpleOp),
}

pub(super) struct WorkStep {
    pub(super) kind: WorkKind,
    pub(super) cur: u32,
    pub(super) total: u32,
    pub(super) granularity: u32,
    pub(super) max_slice: u32,
    pub(super) work: f64,
}

pub(super) enum Step {
    Clear { dst: Slot, size: u64 },
    Copy { src: Slot, src_off: u64, dst: Slot, size: u64 },
    PreprocessTile { tx0: u32, ty0: u32, tw: u32, th: u32 },
    FillHalfTile { tx: u32, ty: u32 },
    Work(WorkStep),
}

impl Step {
    pub(super) fn push_keys(&self, out: &mut Vec<PipeKey>) {
        match self {
            Self::Clear { .. } | Self::Copy { .. } => {}
            Self::PreprocessTile { .. } => out.push(PipeKey::PreprocessTile),
            Self::FillHalfTile { .. } => out.push(PipeKey::DownsampleHalfTile),
            Self::Work(w) => match w.kind {
                WorkKind::Dense(op) => out.push(op.key()),
                WorkKind::ConvKxk(op) => out.push(op.key()),
                WorkKind::Dw3x3(op) => out.push(op.key()),
                WorkKind::ConvT2x2(op) => out.push(op.key()),
                WorkKind::LayerNorm(op) => out.push(op.key()),
                WorkKind::Simple(op) => out.push(op.key),
                WorkKind::WindowAttn(_) => {
                    out.extend_from_slice(&[PipeKey::WinAttnQk, PipeKey::AttnSoftmax, PipeKey::WinAttnPv]);
                }
                WorkKind::DecAttn(_) => {
                    out.extend_from_slice(&[PipeKey::DecAttnQk, PipeKey::AttnSoftmax, PipeKey::DecAttnPv]);
                }
                WorkKind::PreprocessHalf { .. } => out.push(PipeKey::PreprocessHalf),
                WorkKind::FinalizeImage { .. } => out.push(PipeKey::FinalizeImage),
            },
        }
    }
}

pub(super) fn collect_pipelines(
    device: &PipelineDevice,
    pipelines: &Pipelines,
    steps: &VecDeque<Step>,
) -> Vec<Deferred<wgpu::ComputePipeline>> {
    let mut keys = Vec::new();
    for step in steps {
        step.push_keys(&mut keys);
    }
    pipelines.collect(device, keys)
}

fn pad4(v: u32) -> u32 {
    v.div_ceil(4) * 4
}

pub(super) fn pad_to_window(side: u32, win: u32) -> u32 {
    side + ((win - (side % win)) % win)
}

fn dense_work(m: u32, n: u32, k: u32, elem_bytes: u64) -> f64 {
    let macs = f64::from(m) * f64::from(pad4(n)) * f64::from(pad4(k));
    let bytes = f64::from(m) * f64::from(pad4(n) + pad4(k)) * elem_bytes as f64;
    (macs + bytes) / 1e9
}

fn conv_work(h_out: u32, w_out: u32, c_in: u32, c_out: u32, ksz: u32, elem_bytes: u64) -> f64 {
    let pix = f64::from(h_out) * f64::from(w_out);
    let taps = f64::from(ksz * ksz);
    let macs = pix * f64::from(pad4(c_in)) * f64::from(pad4(c_out)) * taps;
    let tap_ops = pix * f64::from(pad4(c_out)) * taps * 8.0;
    let bytes = pix * f64::from(pad4(c_out) + pad4(c_in)) * elem_bytes as f64;
    (macs + tap_ops + bytes * 4.0) / 1e9
}

fn dw_work(h_out: u32, w_out: u32, ch: u32, elem_bytes: u64) -> f64 {
    let pix = f64::from(h_out) * f64::from(w_out);
    let macs = pix * f64::from(pad4(ch)) * 9.0;
    let bytes = pix * f64::from(pad4(ch)) * 2.0 * elem_bytes as f64;
    (macs * 2.5 + bytes * 3.0) / 1e9
}

fn conv_t_work(h_in: u32, w_in: u32, c_in: u32, c_out: u32, elem_bytes: u64) -> f64 {
    let macs = 4.0 * f64::from(h_in) * f64::from(w_in) * f64::from(pad4(c_in)) * f64::from(pad4(c_out));
    let bytes = f64::from(h_in * w_in) * f64::from(pad4(c_in) + 4 * pad4(c_out)) * elem_bytes as f64;
    (macs + bytes) / 1e9
}

fn ln_work(h_out: u32, w_out: u32, ch: u32, elem_bytes: u64) -> f64 {
    (f64::from(h_out) * f64::from(w_out) * f64::from(pad4(ch)) * elem_bytes as f64 * 6.0) / 1e9
}

fn win_attn_work(wh_total: u32, win: u32, hd: u32, elem_bytes: u64) -> f64 {
    let n_tok = f64::from(win * win);
    let half_macs = f64::from(wh_total) * n_tok * n_tok * f64::from(hd);
    let qk = half_macs * (1.25 * elem_bytes as f64);
    let pv = half_macs * 4.0;
    let soft = f64::from(wh_total) * n_tok * n_tok * 56.0;
    (qk + pv + soft) / 1e9
}

fn dec_attn_work(heads: u32, n_q: u32, n_k: u32, hd: u32, elem_bytes: u64) -> f64 {
    let pairs = f64::from(heads) * f64::from(n_q) * f64::from(n_k);
    let macs = pairs * f64::from(hd) * (4.0 + 1.25 * elem_bytes as f64);
    let soft = pairs * 400.0;
    (macs + soft) / 1e9
}

pub(super) struct Builder<'a> {
    pub(super) steps: &'a mut VecDeque<Step>,
    pub(super) weights: &'a TensorMap,
    pub(super) elem_bytes: u64,
}

impl<'a> Builder<'a> {
    pub(super) fn new(steps: &'a mut VecDeque<Step>, weights: &'a TensorMap, elem_bytes: u64) -> Self {
        Self { steps, weights, elem_bytes }
    }

    pub(super) fn get(&self, name: &str) -> Result<TensorDesc, GpuRasterError> {
        self.weights.exact(name)
    }

    pub(super) fn pair(&self, prefix: &str) -> Result<AffinePair, GpuRasterError> {
        self.weights.pair(prefix)
    }

    pub(super) fn norm_pair(&self, prefix: &str) -> Result<NormPair, GpuRasterError> {
        self.weights.norm(prefix)
    }

    pub(super) fn work(&mut self, kind: WorkKind, total: u32, granularity: u32, max_slice: u32, work: f64) {
        self.steps.push_back(Step::Work(WorkStep { kind, cur: 0, total, granularity, max_slice, work }));
    }

    pub(super) fn dense(&mut self, m: u32, op: DenseOp) {
        let work = dense_work(m, op.n, op.k, self.elem_bytes);
        self.work(WorkKind::Dense(op), m, 64, m, work);
    }

    pub(super) fn linear(
        &mut self,
        prefix: &str,
        dims: [u32; 3],
        act: u32,
        in0: Slot,
        out: Slot,
    ) -> Result<(), GpuRasterError> {
        let [m, n, k] = dims;
        let pair = self.pair(prefix)?;
        self.dense(
            m,
            DenseOp {
                pair, n, k, act, res: RES_NONE, crop_in: false,
                in_off: 0, out_off: 0, out_w: 0, in_w: 0, in0, in2: None, out,
            },
        );
        Ok(())
    }

    pub(super) fn conv(&mut self, op: ConvOp) {
        let tiles = op.h_out.div_ceil(2) * op.w_out.div_ceil(2);
        let work = conv_work(op.h_out, op.w_out, op.c_in, op.c_out, op.ksz, self.elem_bytes);
        self.work(WorkKind::ConvKxk(op), tiles, 16, tiles, work);
    }

    pub(super) fn dw(&mut self, op: DwOp) {
        let tiles = op.h_out.div_ceil(2) * op.w_out.div_ceil(2);
        let work = dw_work(op.h_out, op.w_out, op.ch, self.elem_bytes);
        self.work(WorkKind::Dw3x3(op), tiles, 16, tiles, work);
    }

    pub(super) fn conv_t(&mut self, op: ConvTOp) {
        let total = op.h_in * op.w_in;
        let work = conv_t_work(op.h_in, op.w_in, op.c_in, op.c_out, self.elem_bytes);
        self.work(WorkKind::ConvT2x2(op), total, 32, total, work);
    }

    pub(super) fn norm(&mut self, op: LnOp) {
        let total = op.h_out * op.w_out;
        let work = ln_work(op.h_out, op.w_out, op.ch, self.elem_bytes);
        self.work(WorkKind::LayerNorm(op), total, 64, total, work);
    }

    pub(super) fn norm_same(
        &mut self,
        prefix: &str,
        dims: [u32; 3],
        act: u32,
        eps: f32,
        slots: (Slot, Option<Slot>, Slot),
    ) -> Result<(), GpuRasterError> {
        let [h, w, ch] = dims;
        let norm = self.norm_pair(prefix)?;
        self.norm(LnOp { norm, h_in: h, w_in: w, h_out: h, w_out: w, ch, act, eps, in0: slots.0, in2: slots.1, out: slots.2 });
        Ok(())
    }

    pub(super) fn window_attn(&mut self, op: WindowAttnOp, a_bytes: u64) {
        let wh_total = (op.padded[0] / op.win) * (op.padded[1] / op.win) * op.heads;
        let n_tok = op.win * op.win;
        let bytes_per_wh = u64::from(n_tok) * u64::from(n_tok.div_ceil(4)) * 16;
        let max_wh = ((a_bytes / bytes_per_wh) as u32).clamp(1, wh_total);
        let work = win_attn_work(wh_total, op.win, op.hd4 * 4, self.elem_bytes);
        self.work(WorkKind::WindowAttn(op), wh_total, 1, max_wh, work);
    }

    pub(super) fn dec_attn(
        &mut self,
        prefix: &str,
        inner: u32,
        lens: [u32; 2],
        io: [Slot; 4],
        scratch: [Slot; 5],
    ) -> Result<(), GpuRasterError> {
        let [n_q, n_k] = lens;
        let [q_in, k_in, v_in, out] = io;
        let [sq, sk, sv, s_scores, s_out] = scratch;
        self.linear(&format!("{prefix}.q_proj"), [n_q, inner, EMB_DIM], ACT_NONE, q_in, sq)?;
        self.linear(&format!("{prefix}.k_proj"), [n_k, inner, EMB_DIM], ACT_NONE, k_in, sk)?;
        self.linear(&format!("{prefix}.v_proj"), [n_k, inner, EMB_DIM], ACT_NONE, v_in, sv)?;
        let hd = inner / DECODER_HEADS;
        let work = dec_attn_work(DECODER_HEADS, n_q, n_k, hd, self.elem_bytes);
        self.work(
            WorkKind::DecAttn(DecAttnOp {
                n_q, n_k, heads: DECODER_HEADS, hd4: hd / 4,
                q: sq, k: sk, v: sv, scores: s_scores, out: s_out,
            }),
            1,
            1,
            1,
            work,
        );
        self.linear(&format!("{prefix}.out_proj"), [n_q, EMB_DIM, inner], ACT_NONE, s_out, out)?;
        Ok(())
    }

    pub(super) fn add(&mut self, count4: u32, a: Slot, b: Slot, out: Slot) {
        let work = (f64::from(count4) * 4.0 * self.elem_bytes as f64 * 3.0) / 1e9;
        self.simple(
            SimpleOp {
                key: PipeKey::ElementwiseAdd,
                size: [count4, 0, 0, 0],
                aux: [0; 4],
                values: [0.0; 4],
                in0: Some(a),
                use_weights: false,
                in2: Some(b),
                out,
                groups: [count4.div_ceil(64), 1],
            },
            work,
        );
    }

    pub(super) fn simple(&mut self, op: SimpleOp, work: f64) {
        self.work(WorkKind::Simple(op), 1, 1, 1, work);
    }
}

pub(super) struct EncodeCtx<'a> {
    pub(super) device: &'a PipelineDevice,
    pub(super) pipelines: &'a Pipelines,
    pub(super) weights: &'a wgpu::Buffer,
    pub(super) bufs: &'a [&'a wgpu::Buffer],
    pub(super) texture: Option<&'a wgpu::TextureView>,
}

impl<'a> EncodeCtx<'a> {
    fn dispatch(
        &self,
        encoder: &mut CommandEncoder,
        key: PipeKey,
        params: Params,
        inputs: [Option<&'a wgpu::Buffer>; 3],
        output: &'a wgpu::Buffer,
        groups: [u32; 2],
    ) {
        self.pipelines.encode(
            self.device,
            encoder,
            Dispatch { key, params, inputs, output, texture: None, groups },
        );
    }
}

fn encode_work_slice(
    ctx: &EncodeCtx<'_>,
    encoder: &mut CommandEncoder,
    kind: WorkKind,
    range: [u32; 2],
) -> usize {
    let [start, end] = range;
    let b = ctx.bufs;
    let w = ctx.weights;
    match kind {
        WorkKind::Dense(op) => {
            let (n4, k4) = (op.n.div_ceil(4), op.k.div_ceil(4));
            let params = Params {
                size: [start, end, n4 | (k4 << 16), op.in_off | (op.out_off << 16)],
                aux: [op.pair.w.data_v2(), op.pair.w.scale_v2(), op.pair.b.data_v2(), op.out_w | (op.in_w << 16)],
                ..Default::default()
            };
            ctx.dispatch(
                encoder, op.key(), params,
                [Some(b[op.in0]), Some(w), op.in2.map(|s| b[s])],
                b[op.out], [n4.div_ceil(8), (end - start).div_ceil(64)],
            );
            1
        }
        WorkKind::ConvKxk(op) => {
            let (k4, n4) = (op.c_in.div_ceil(4), op.c_out.div_ceil(4));
            let params = Params {
                size: [op.h_in | (op.w_in << 16), op.h_out | (op.w_out << 16), k4 | (n4 << 16), start | (end << 16)],
                aux: [op.pair.w.data_v2(), op.pair.w.scale_v2(), op.pair.b.data_v2(), 0],
                ..Default::default()
            };
            ctx.dispatch(
                encoder, op.key(), params,
                [Some(b[op.in0]), Some(w), None],
                b[op.out], [n4.div_ceil(8), (end - start).div_ceil(8)],
            );
            1
        }
        WorkKind::Dw3x3(op) => {
            let c4 = op.ch.div_ceil(4);
            let params = Params {
                size: [op.h_in | (op.w_in << 16), op.h_out | (op.w_out << 16), c4 | (op.top_halo << 16), start | (end << 16)],
                aux: [op.pair.w.data_v2(), op.pair.w.scale_v2(), op.pair.b.data_v2(), 0],
                ..Default::default()
            };
            ctx.dispatch(
                encoder, op.key(), params,
                [Some(b[op.in0]), Some(w), None],
                b[op.out], [c4.div_ceil(8), (end - start).div_ceil(8)],
            );
            1
        }
        WorkKind::ConvT2x2(op) => {
            let (k4, n4) = (op.c_in.div_ceil(4), op.c_out.div_ceil(4));
            let params = Params {
                size: [op.h_in | (op.w_in << 16), k4 | (n4 << 16), start, end],
                aux: [op.pair.w.data_v2(), op.pair.w.scale_v2(), op.pair.b.data_v2(), 0],
                ..Default::default()
            };
            ctx.dispatch(
                encoder, op.key(), params,
                [Some(b[op.in0]), Some(w), Some(b[op.skip])],
                b[op.out], [(4 * n4).div_ceil(8), (end - start).div_ceil(4).div_ceil(8)],
            );
            1
        }
        WorkKind::LayerNorm(op) => {
            let c4 = op.ch.div_ceil(4);
            let params = Params {
                size: [op.h_in | (op.w_in << 16), op.h_out | (op.w_out << 16), c4, start | (end << 16)],
                aux: [op.norm.w.data_v2(), op.norm.b.data_v2(), 0, 0],
                values: [op.eps, 0.0, 0.0, 0.0],
                ..Default::default()
            };
            ctx.dispatch(
                encoder, op.key(), params,
                [Some(b[op.in0]), Some(w), op.in2.map(|s| b[s])],
                b[op.out], [(end - start).div_ceil(64), 1],
            );
            1
        }
        WorkKind::WindowAttn(op) => {
            let wh_cnt = end - start;
            let n_tok = op.win * op.win;
            let q_blks = n_tok.div_ceil(4);
            let size = [op.dims[0] | (op.dims[1] << 16), op.win | (op.heads << 16), op.hd4 | (q_blks << 16), start | (wh_cnt << 16)];
            ctx.dispatch(
                encoder, PipeKey::WinAttnQk,
                Params { size, aux: [op.bias_v2, op.padded[0], 0, 0], ..Default::default() },
                [Some(b[op.qkv]), Some(w), None], b[op.scores],
                [q_blks.div_ceil(8), (wh_cnt * q_blks).div_ceil(8)],
            );
            ctx.dispatch(
                encoder, PipeKey::AttnSoftmax,
                Params { size: [wh_cnt, n_tok, n_tok, q_blks * 4], aux: [size[0], size[1], start, op.padded[0]], ..Default::default() },
                [None, None, None], b[op.scores],
                [n_tok.div_ceil(64), wh_cnt],
            );
            ctx.dispatch(
                encoder, PipeKey::WinAttnPv,
                Params { size, aux: [0, op.padded[0], 0, 0], ..Default::default() },
                [Some(b[op.qkv]), Some(b[op.scores]), None], b[op.out],
                [op.hd4.div_ceil(8), (wh_cnt * q_blks).div_ceil(8)],
            );
            3
        }
        WorkKind::DecAttn(op) => {
            let (n_k4, q_blks) = (op.n_k.div_ceil(4), op.n_q.div_ceil(4));
            let size = [op.n_q, op.n_k, op.heads | (op.hd4 << 16), q_blks];
            ctx.dispatch(
                encoder, PipeKey::DecAttnQk,
                Params { size, ..Default::default() },
                [Some(b[op.q]), None, Some(b[op.k])], b[op.scores],
                [q_blks.div_ceil(8), (op.heads * n_k4).div_ceil(8)],
            );
            ctx.dispatch(
                encoder, PipeKey::AttnSoftmax,
                Params { size: [op.heads, op.n_q, op.n_k, q_blks * 4], ..Default::default() },
                [None, None, None], b[op.scores],
                [op.n_q.div_ceil(64), op.heads],
            );
            ctx.dispatch(
                encoder, PipeKey::DecAttnPv,
                Params { size, ..Default::default() },
                [Some(b[op.v]), Some(b[op.scores]), None], b[op.out],
                [op.hd4.div_ceil(8), (op.heads * q_blks).div_ceil(8)],
            );
            3
        }
        WorkKind::PreprocessHalf { w, ww, hh, region: [rx, ry, rw, rh], half_extent: [half_w, half_h], out } => {
            ctx.pipelines.encode(
                ctx.device,
                encoder,
                Dispatch {
                    key: PipeKey::PreprocessHalf,
                    params: Params {
                        size: [w, ww, hh, start | (end << 16)],
                        aux: [rx | (ry << 16), rw | (rh << 16), half_w | (half_h << 16), 0],
                        ..Default::default()
                    },
                    inputs: [None, None, None],
                    output: b[out],
                    texture: ctx.texture,
                    groups: [ww.div_ceil(8), (end - start).div_ceil(8)],
                },
            );
            1
        }
        WorkKind::FinalizeImage { w, ww, hh, in0, out } => {
            ctx.dispatch(
                encoder, PipeKey::FinalizeImage,
                Params { size: [w, ww, hh, start | (end << 16)], ..Default::default() },
                [Some(b[in0]), None, None], b[out],
                [w.div_ceil(8), (end - start).div_ceil(8)],
            );
            1
        }
        WorkKind::Simple(op) => {
            ctx.dispatch(
                encoder, op.key,
                Params { size: op.size, aux: op.aux, values: op.values, weights: [0.0; 4] },
                [op.in0.map(|s| b[s]), op.use_weights.then_some(w), op.in2.map(|s| b[s])],
                b[op.out], op.groups,
            );
            1
        }
    }
}

pub(super) struct ChunkStats {
    pub(super) nominal_ms: f64,
    pub(super) completed_steps: usize,
    pub(super) dispatches: usize,
}

pub(super) fn encode_steps(
    ctx: &EncodeCtx<'_>,
    steps: &mut VecDeque<Step>,
    encoder: &mut CommandEncoder,
    budget_ms: f64,
) -> ChunkStats {
    let mut nominal_ms = 0.0f64;
    let mut encoded_any = false;
    let mut completed_steps = 0usize;
    let mut dispatches = 0usize;

    while let Some(front) = steps.front() {
        if encoded_any && nominal_ms >= budget_ms {
            break;
        }
        match front {
            Step::PreprocessTile { .. } | Step::FillHalfTile { .. } => break,
            Step::Clear { dst, size } => {
                let (dst, size) = (*dst, *size);
                steps.pop_front();
                encoder.clear_buffer(ctx.bufs[dst], 0, Some(size));
            }
            Step::Copy { src, src_off, dst, size } => {
                let (src, src_off, dst, size) = (*src, *src_off, *dst, *size);
                steps.pop_front();
                encoder.copy_buffer_to_buffer(ctx.bufs[src], src_off, ctx.bufs[dst], 0, size);
            }
            Step::Work(ws) => {
                let (kind, cur, total, granularity, max_slice, step_work) =
                    (ws.kind, ws.cur, ws.total, ws.granularity, ws.max_slice, ws.work);
                let rem = total - cur;
                let unit_ms = step_work / f64::from(total) * WORK_NOMINAL_MS;
                let pass_count = match kind {
                    WorkKind::WindowAttn(_) | WorkKind::DecAttn(_) => 3,
                    _ => 1,
                };
                let pass_ms = f64::from(pass_count) * PASS_NOMINAL_MS;
                let avail = (budget_ms - nominal_ms).max(0.0);
                let min_unit = granularity.min(rem);
                if encoded_any && pass_ms + unit_ms * f64::from(min_unit) > avail {
                    break;
                }
                let usable = (avail - pass_ms).max(0.0);
                let raw = if unit_ms > 0.0 { (usable / unit_ms).floor() as u32 } else { rem };
                let mut take = (raw / granularity) * granularity;
                if take == 0 {
                    take = granularity;
                }
                take = take.min(rem).min(max_slice);
                let end = cur + take;
                dispatches += encode_work_slice(ctx, encoder, kind, [cur, end]);
                let Step::Work(ws) = steps.front_mut().unwrap() else { unreachable!() };
                ws.cur = end;
                nominal_ms += pass_ms + unit_ms * f64::from(take);
                encoded_any = true;
                if ws.cur >= total {
                    steps.pop_front();
                    completed_steps += 1;
                } else {
                    break;
                }
            }
        }
    }

    ChunkStats { nominal_ms, completed_steps, dispatches }
}

pub(super) struct StepRunner {
    pub(super) weights: Arc<super::weights::Weights>,
    pub(super) pipelines: Arc<Pipelines>,
    pub(super) needs: compile::Needs,
    pub(super) steps: VecDeque<Step>,
    in_flight: InFlightCounter,
}

pub(super) struct StepProgress {
    pub(super) submission: Submission,
    pub(super) command_passes: u64,
    pub(super) completed_steps: usize,
    pub(super) dispatches: usize,
    pub(super) done: bool,
}

impl StepRunner {
    pub(super) fn new(
        device: &PipelineDevice,
        weights: Arc<super::weights::Weights>,
        pipelines: Arc<Pipelines>,
        steps: VecDeque<Step>,
    ) -> Self {
        let needs = compile::Needs { compute: collect_pipelines(device, &pipelines, &steps), ..Default::default() };
        Self { weights, pipelines, needs, steps, in_flight: InFlightCounter::default() }
    }

    pub(super) fn in_flight(&self) -> u32 {
        self.in_flight.count()
    }

    pub(super) fn saturated(&self) -> bool {
        self.in_flight.count() >= PIECES_IN_FLIGHT
    }

    pub(super) fn pipelines_ready(&self, compilation: &compile::Scope, class: compile::Class) -> Result<bool, GpuRasterError> {
        self.needs.admit(compilation, class)
    }

    pub(super) fn ready_to_step(&self, compilation: &compile::Scope, class: compile::Class) -> Result<Option<f64>, GpuRasterError> {
        if !self.pipelines_ready(compilation, class)? {
            return Ok(None);
        }
        Ok((!self.saturated()).then(|| SUBMISSION_MS / *self.pipelines.slowness.lock().unwrap()))
    }

    pub(super) fn submit(
        &self,
        r: &crate::WgpuRasterizer,
        mut encoder: CommandEncoder,
        nominal_ms: f64,
    ) -> (Submission, u64) {
        let submission = encoder.submission();
        let command_passes = encoder.pass_count();
        encoder.hold(InFlight {
            _guard: self.in_flight.acquire(), slowness: self.pipelines.slowness.clone(), nominal_ms,
            submitted: web_time::Instant::now(), earlier: r.device.latest_completion(&r.queue),
        });
        encoder.submit(&r.queue);
        (submission, command_passes)
    }

    pub(super) fn step_work(
        &mut self,
        r: &crate::WgpuRasterizer,
        class: compile::Class,
        bufs: &[&wgpu::Buffer],
        texture: Option<&wgpu::TextureView>,
        label: &'static str,
        hold: Option<super::reading::ReservationHold>,
    ) -> Result<Option<StepProgress>, GpuRasterError> {
        let Some(budget_ms) = self.ready_to_step(&r.compilation, class)? else { return Ok(None); };
        let mut encoder = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some(label) });
        if let Some(hold) = hold { encoder.hold(hold); }
        let ctx = EncodeCtx { device: &r.device, pipelines: &self.pipelines, weights: &self.weights.buffer, bufs, texture };
        let stats = encode_steps(&ctx, &mut self.steps, &mut encoder, budget_ms);
        let done = self.steps.is_empty();
        Ok(if encoder.has_work() {
            let (submission, command_passes) = self.submit(r, encoder, stats.nominal_ms);
            Some(StepProgress {
                submission,
                command_passes,
                completed_steps: stats.completed_steps,
                dispatches: stats.dispatches,
                done,
            })
        } else if done {
            let submission = encoder.submission();
            encoder.submit(&r.queue);
            Some(StepProgress { submission, command_passes: 0, completed_steps: 0, dispatches: 0, done: true })
        } else {
            None
        })
    }
}
