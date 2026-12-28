use super::answer::{AnswerStep, DecodeRequest, DecodedMasks, PreviousMask, PromptPoint, build_answer_steps};
use super::reading::{ReadingJob, ReadingStatus, Runner, RunnerState, preprocess_dst_range, push_neural_steps, scaled_valid_extent};
use super::steps::{ACT_NONE, Builder, Dispatch, PipeKey, RES_NONE, pipelines};
use super::weights::{FORMAT_VERSION, IMG_SIZE, MAGIC, TensorMap, Weights};
use crate::analysis_compute::{Params, buffer};
use crate::layer_tests::placement::{self, paint_document};
use crate::local_tone::read_buffer_async;
use crate::submission::CommandEncoder;
use crate::test_support::{packet, submit_ready};
use crate::{FramePacket, GpuRasterError, PAGE_SIZE, PixelRect, SceneScope, WgpuRasterizer, artwork};
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;

fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from((h >> 15) & 1) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let mant = u32::from(h & 0x3ff);
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3ff) << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

fn read_f32s(r: &WgpuRasterizer, buf: &wgpu::Buffer) -> Vec<f32> {
    let bytes = pollster::block_on(read_buffer_async(&r.device, &r.queue, buf)).unwrap();
    bytes.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect()
}

fn read_activations(r: &WgpuRasterizer, buf: &wgpu::Buffer) -> Vec<f32> {
    let bytes = pollster::block_on(read_buffer_async(&r.device, &r.queue, buf)).unwrap();
    if pipelines(&r.device).use_f16 {
        bytes.as_chunks::<2>().0.iter().copied().map(|b| f16_to_f32(u16::from_le_bytes(b))).collect()
    } else {
        bytes.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect()
    }
}

fn prepare_keys(r: &WgpuRasterizer, keys: &[PipeKey]) {
    let pipes = pipelines(&r.device).collect(&r.device, keys.iter().copied());
    for chunk in pipes.chunks(4) {
        pollster::block_on(r.device.compilation().unwrap().prepare_all(chunk)).unwrap();
    }
}

fn prepare_for_weights(r: &WgpuRasterizer, weights: &Weights) {
    let eb = pipelines(&r.device).elem_bytes();
    let mut steps = VecDeque::new();
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, eb), false, [IMG_SIZE, IMG_SIZE]).unwrap();
    steps.extend(build_answer_steps(&weights.tensors, 1, eb, true, 0, true).unwrap());
    steps.extend(build_answer_steps(&weights.tensors, 1, eb, false, 0, false).unwrap());
    let mut keys = vec![PipeKey::PreprocessTile, PipeKey::FinalizeImage];
    for step in &steps {
        step.push_keys(&mut keys);
    }
    prepare_keys(r, &keys);
}

struct RefFixture {
    img_size: u32,
    w: u32,
    h: u32,
    ww: u32,
    hh: u32,
    rgb: Vec<u8>,
    x_pad: Vec<f32>,
    pts: Vec<PromptPoint>,
    emb: Vec<f32>,
    masks1: Vec<f32>,
    scores1: Vec<f32>,
    prev_mask: Vec<f32>,
    marks: Vec<f32>,
    masks2: Vec<f32>,
    scores2: Vec<f32>,
}

fn load_ref(path: &str) -> RefFixture {
    let data = std::fs::read(path).expect("read reference fixture");
    assert_eq!(&data[..4], b"CMRF");
    let u32_at = |off: usize| u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
    assert_eq!(u32_at(4), 2);
    let img_size = u32_at(8);
    assert_eq!(img_size, IMG_SIZE);
    let (w, h, ww, hh) = (u32_at(12), u32_at(16), u32_at(20), u32_at(24));
    let n_pts = u32_at(28) as usize;
    let mut off = 32usize;

    let rgb_len = (w * h * 3) as usize;
    let rgb = data[off..off + rgb_len].to_vec();
    off += rgb_len;

    let take_f32s = |off: &mut usize, count: usize| -> Vec<f32> {
        let end = *off + count * 4;
        let out = data[*off..end].as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
        *off = end;
        out
    };
    let s16 = (img_size / 16) as usize;
    let s4 = (img_size / 4) as usize;
    let x_pad = take_f32s(&mut off, (img_size * img_size * 3) as usize);
    let pt_xy = take_f32s(&mut off, n_pts * 2);
    let mut pts = Vec::with_capacity(n_pts);
    let k = img_size as f32 / w.max(h) as f32;
    let shift = 0.5 / k - 0.5;
    for i in 0..n_pts {
        let lab = i32::from_le_bytes(data[off + i * 4..off + i * 4 + 4].try_into().unwrap());
        pts.push(PromptPoint { x: pt_xy[i * 2] + shift, y: pt_xy[i * 2 + 1] + shift, label: lab });
    }
    off += n_pts * 4;

    let emb = take_f32s(&mut off, s16 * s16 * 256);
    let masks1 = take_f32s(&mut off, 4 * s4 * s4);
    let scores1 = take_f32s(&mut off, 4);
    let prev_mask = take_f32s(&mut off, s4 * s4);
    let marks = take_f32s(&mut off, s4 * s4 * 2);
    let masks2 = take_f32s(&mut off, 4 * s4 * s4);
    let scores2 = take_f32s(&mut off, 4);
    assert_eq!(off, data.len());

    RefFixture { img_size, w, h, ww, hh, rgb, x_pad, pts, emb, masks1, scores1, prev_mask, marks, masks2, scores2 }
}

fn begin_from_normalized(r: &mut WgpuRasterizer, weights: Arc<Weights>, region: [u32; 4], x_pad: &[f32]) {
    prepare_keys(r, &[PipeKey::MaskInPack]);
    let job = ReadingJob::new(&r.device, weights, r.artwork_revision, region, None, None).unwrap();
    let bytes: Vec<u8> = x_pad.iter().flat_map(|v| v.to_le_bytes()).collect();
    let src_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network test x_pad"),
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let mut encoder = CommandEncoder::new(&r.device, &Default::default());
    let pix = IMG_SIZE * IMG_SIZE;
    pipelines(&r.device).encode(
        &r.device,
        &mut encoder,
        Dispatch {
            key: PipeKey::MaskInPack,
            params: Params { size: [2, pix, 0, 0], ..Default::default() },
            inputs: [Some(&src_buf), None, None],
            output: job.scratch[1].as_ref().unwrap(),
            texture: None,
            groups: [pix.div_ceil(64), 1],
        },
    );
    encoder.submit(&r.queue);
    let _ = r.device.wait_queue();
    r.object_reading = Some(Runner(RunnerState::Running(Box::new(job))));
}

fn run_to_ready(r: &mut WgpuRasterizer) -> usize {
    let mut calls = 0usize;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { let _ = tx.send(()); });
    loop {
        match r.step_object_reading().unwrap() {
            ReadingStatus::Ready => {
                let _ = r.device.wait_queue();
                return calls;
            }
            ReadingStatus::Running => {
                calls += 1;
                assert!(
                    std::time::Instant::now() < deadline,
                    "object reading timed out after {calls} calls: {:?}",
                    r.object_reading_info()
                );
                r.compilation.drive();
                if r.object_reading_saturated() {
                    let _ = r.device.on_next_completion(&wake);
                    let _ = rx.recv_timeout(std::time::Duration::from_millis(2));
                }
            }
            other => panic!("unexpected reading status: {other:?}"),
        }
    }
}

fn run_answer(r: &mut WgpuRasterizer, request: &DecodeRequest<'_>) -> Result<DecodedMasks, GpuRasterError> {
    let mut job = r.begin_object_answer(request)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { let _ = tx.send(()); });
    loop {
        match r.step_object_answer(job)? {
            AnswerStep::Ready(masks) => {
                let _ = r.device.wait_queue();
                return Ok(masks);
            }
            AnswerStep::Running(next) => {
                job = next;
                assert!(std::time::Instant::now() < deadline, "object answer timed out");
                r.compilation.drive();
                if job.saturated() {
                    let _ = r.device.on_next_completion(&wake);
                    let _ = rx.recv_timeout(std::time::Duration::from_millis(2));
                }
            }
            AnswerStep::Stale => return Err(GpuRasterError::Invariant("object reading is stale")),
        }
    }
}

fn mask_sign_agree(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    let same = a.iter().zip(b).filter(|(x, y)| (**x > 0.0) == (**y > 0.0)).count();
    same as f64 / a.len() as f64
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max)
}

struct SyntheticEntry<'a> {
    name: &'a str,
    bits: u32,
    data_off: u32,
    scale_off: u32,
    count: u32,
}

fn build_synthetic_file(entries: &[SyntheticEntry<'_>], payload_words: u32) -> Vec<u8> {
    let mut names = Vec::new();
    let mut dir = Vec::new();
    for e in entries {
        let name_off = names.len() as u32;
        names.extend_from_slice(e.name.as_bytes());
        for v in [name_off, e.name.len() as u32, e.bits, e.data_off, e.scale_off, e.count] {
            dir.extend_from_slice(&v.to_le_bytes());
        }
    }
    let names_offset = 24 + dir.len();
    let payload_offset = (names_offset + names.len() + 7) & !7;
    let pad = payload_offset - (names_offset + names.len());
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    for v in [
        FORMAT_VERSION, entries.len() as u32, names.len() as u32, payload_offset as u32, payload_words,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&dir);
    out.extend_from_slice(&names);
    out.resize(out.len() + pad + payload_words as usize * 4, 0);
    out
}

#[test]
fn header_validation_rejects_bad_magic_and_truncation() {
    assert!(Weights::parse_header(&[]).is_err());
    let mut hdr = [0u8; 24];
    hdr[..4].copy_from_slice(&MAGIC);
    hdr[4..8].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes());
    hdr[12..16].copy_from_slice(&4u32.to_le_bytes());
    hdr[16..20].copy_from_slice(&56u32.to_le_bytes());
    hdr[20..24].copy_from_slice(&2u32.to_le_bytes());
    assert!(Weights::parse_header(&hdr).is_err());

    let mut old_ver = hdr;
    old_ver[4..8].copy_from_slice(&3u32.to_le_bytes());
    assert!(Weights::parse_header(&old_ver).is_err());

    let odd_payload = build_synthetic_file(
        &[SyntheticEntry { name: "a", bits: 32, data_off: 0, scale_off: 0, count: 1 }],
        1,
    );
    assert!(Weights::parse_header(&odd_payload).is_err());

    let dup = build_synthetic_file(
        &[
            SyntheticEntry { name: "a", bits: 32, data_off: 0, scale_off: 0, count: 2 },
            SyntheticEntry { name: "a", bits: 32, data_off: 0, scale_off: 0, count: 2 },
        ],
        2,
    );
    let h_dup = Weights::parse_header(&dup).unwrap();
    assert!(TensorMap::parse(&dup, &h_dup).is_err());

    let odd_off = build_synthetic_file(
        &[SyntheticEntry { name: "a", bits: 32, data_off: 1, scale_off: 0, count: 1 }],
        2,
    );
    let h_odd = Weights::parse_header(&odd_off).unwrap();
    assert!(TensorMap::parse(&odd_off, &h_odd).is_err());

    let bad_bits = build_synthetic_file(
        &[SyntheticEntry { name: "a", bits: 5, data_off: 0, scale_off: 0, count: 4 }],
        2,
    );
    let h_bits = Weights::parse_header(&bad_bits).unwrap();
    assert!(TensorMap::parse(&bad_bits, &h_bits).is_err());

    let oob = build_synthetic_file(
        &[SyntheticEntry { name: "a", bits: 4, data_off: 0, scale_off: 0, count: 32 }],
        2,
    );
    let h_oob = Weights::parse_header(&oob).unwrap();
    assert!(TensorMap::parse(&oob, &h_oob).is_err());

    let missing = build_synthetic_file(
        &[SyntheticEntry { name: "only.one", bits: 32, data_off: 0, scale_off: 0, count: 2 }],
        2,
    );
    let h_miss = Weights::parse_header(&missing).unwrap();
    let (map, _) = TensorMap::parse(&missing, &h_miss).unwrap();
    assert!(map.verify_all_steps().is_err());
}

fn shipped_selection_weights() -> Vec<u8> {
    let path = std::env::var("CAPY_MOBILESAM_Q4").unwrap_or_else(|_| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/models/selection.bin")
            .to_string_lossy()
            .into_owned()
    });
    std::fs::read(&path).unwrap_or_else(|err| panic!("read weights at {path}: {err}"))
}

#[test]
fn every_step_tensor_exists_in_weights_file() {
    let bytes = shipped_selection_weights();
    let header = Weights::parse_header(&bytes).unwrap();
    let (mut map, _) = TensorMap::parse(&bytes, &header).unwrap();
    map.verify_all_steps().unwrap();
    map.verify_outline_steps().unwrap();

    for required in [
        "image_encoder.patch_embed.seq.0.w",
        "image_encoder.layers.2.blocks.5.attn.bias",
        "mask_decoder.skip4.w",
        "mask_decoder.skip8.w",
        "prompt_encoder.marks.0.w",
        "prompt.no_mask",
        "mask_decoder.output_hypernetworks_mlps.3.layers.2.w",
        "mask_decoder.iou_prediction_head.layers.2.b",
    ] {
        let removed = map.0.remove(required).expect("expected tensor in shipped file");
        assert!(map.verify_all_steps().is_err(), "dropping {required} should fail verification");
        map.0.insert(required.to_owned(), removed);
    }
    for required in [
        "outline_decoder.fine.w",
        "outline_decoder.fine.b",
        "outline_decoder.medium.w",
        "outline_decoder.medium.b",
        "outline_decoder.widen.w",
        "outline_decoder.widen.b",
        "outline_decoder.widen_again.w",
        "outline_decoder.widen_again.b",
        "outline_decoder.smooth.0.w",
        "outline_decoder.smooth.0.b",
        "outline_decoder.smooth.1.w",
        "outline_decoder.smooth.1.b",
        "outline_decoder.smooth.2.w",
        "outline_decoder.smooth.2.b",
        "outline_decoder.cells.w",
        "outline_decoder.cells.b",
    ] {
        let removed = map.0.remove(required).expect("expected outline tensor in shipped file");
        assert!(map.verify_outline_steps().is_err(), "dropping {required} should fail outline verification");
        map.0.insert(required.to_owned(), removed);
    }
    for (name, bad_qkind) in [
        ("mask_decoder.output_upscaling.0.w", 1),
        ("mask_decoder.output_upscaling.0.w", 3),
        ("image_encoder.layers.0.blocks.0.conv2.w", 3),
    ] {
        let orig = map.0[name];
        map.0.get_mut(name).unwrap().qkind = bad_qkind;
        assert!(map.verify_all_steps().is_err(), "{name} with qkind={bad_qkind} must be rejected");
        map.0.insert(name.to_owned(), orig);
    }
    for (name, bad_qkind) in [
        ("outline_decoder.widen.w", 1),
        ("outline_decoder.widen.w", 3),
        ("outline_decoder.widen_again.w", 1),
        ("outline_decoder.widen_again.w", 3),
    ] {
        let orig = map.0[name];
        map.0.get_mut(name).unwrap().qkind = bad_qkind;
        assert!(map.verify_outline_steps().is_err(), "{name} with qkind={bad_qkind} must be rejected");
        map.0.insert(name.to_owned(), orig);
    }
    map.verify_all_steps().unwrap();
    map.verify_outline_steps().unwrap();

    map.0.retain(|name, _| !name.starts_with("outline_decoder."));
    map.verify_all_steps().unwrap();
    assert!(map.verify_outline_steps().is_err());
}

#[test]
fn deferred_recipe_does_not_retain_owner_cache() {
    for compiled in [false, true] {
        let renderer = WgpuRasterizer::new_native_headless(DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::F32,
        })
        .unwrap();
        let owner = Arc::downgrade(&renderer.device.object_network_pipelines);
        let retained = pipelines(&renderer.device).clone();
        let keys = [
            PipeKey::Dense { qkind: 3, act: ACT_NONE, res: RES_NONE, crop_in: false },
            PipeKey::PreprocessTile,
            PipeKey::FinalizeImage,
        ];
        let _ = retained.collect(&renderer.device, keys);
        if compiled {
            prepare_keys(&renderer, &keys);
        }
        drop(renderer);
        assert!(owner.upgrade().is_none(), "object network deferred recipes retain owner cache; compiled={compiled}");
        drop(retained);
    }
}

#[test]
fn reference_q4() {
    let Ok(q4_path) = std::env::var("CAPY_MOBILESAM_Q4") else {
        eprintln!("skipping reference_q4: CAPY_MOBILESAM_Q4 unset");
        return;
    };
    let Ok(ref_path) = std::env::var("CAPY_MOBILESAM_REF") else {
        eprintln!("skipping reference_q4: CAPY_MOBILESAM_REF unset");
        return;
    };
    let fixture = load_ref(&ref_path);
    let s4 = (fixture.img_size / 4) as usize;
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    let use_f16 = pipelines(&r.device).use_f16;

    let prev_empty_bytes: Vec<u8> = vec![-8.0f32; s4 * s4].iter().flat_map(|v| v.to_le_bytes()).collect();
    let prev_empty_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network test empty prev"),
        contents: &prev_empty_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let prev_bytes: Vec<u8> = fixture.prev_mask.iter().flat_map(|v| v.to_le_bytes()).collect();
    let prev_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network test prev mask"),
        contents: &prev_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let marks_bytes: Vec<u8> = fixture.marks.iter().flat_map(|v| v.to_le_bytes()).collect();
    let marks_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network test marks"),
        contents: &marks_bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let zero_marks_buf = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("object network test zero marks"),
        size: (s4 * s4 * 2 * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });

    let bytes = std::fs::read(&q4_path).expect("read weights");
    let weights = Weights::from_bytes(&r.device, &bytes).unwrap();
    prepare_for_weights(&r, &weights);
    assert!(weights.tensor_bit_counts()[3] > 0);
    assert!(weights.tensor_bit_counts()[2] > 0);

    begin_from_normalized(&mut r, weights.clone(), [0, 0, fixture.w, fixture.h], &fixture.x_pad);
    let chunks = run_to_ready(&mut r);
    let info = r.object_reading_info().unwrap();
    assert_eq!(info.valid, [fixture.ww, fixture.hh]);

    let emb_gpu = match r.object_reading.as_ref().unwrap() {
        Runner(RunnerState::Ready(rd)) => read_activations(&r, &rd.emb),
        _ => unreachable!(),
    };
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);

    let dec1_none = run_answer(&mut r, &DecodeRequest {
        points: &fixture.pts, marks: None, previous_mask: None,
    }).unwrap();
    let m1_none = read_f32s(&r, &dec1_none.masks);
    let s1_none = read_f32s(&r, &dec1_none.scores);

    let dec1_neg = run_answer(&mut r, &DecodeRequest {
        points: &fixture.pts,
        marks: Some(&zero_marks_buf),
        previous_mask: Some(PreviousMask { buffer: &prev_empty_buf, index: 0 }),
    }).unwrap();
    let m1_neg = read_f32s(&r, &dec1_neg.masks);
    let empty_rule_diff = max_abs_diff(&m1_none, &m1_neg);
    assert!(empty_rule_diff < 1e-3, "all-negative previous mask diverged from None by {empty_rule_diff}");

    let dec2 = run_answer(&mut r, &DecodeRequest {
        points: &fixture.pts,
        marks: Some(&marks_buf),
        previous_mask: Some(PreviousMask { buffer: &prev_buf, index: 0 }),
    }).unwrap();
    let m2_gpu = read_f32s(&r, &dec2.masks);
    let s2_gpu = read_f32s(&r, &dec2.scores);

    let agree1 = mask_sign_agree(&m1_none, &fixture.masks1);
    let agree2 = mask_sign_agree(&m2_gpu, &fixture.masks2);
    let score1_diff = max_abs_diff(&s1_none, &fixture.scores1);
    let score2_diff = max_abs_diff(&s2_gpu, &fixture.scores2);

    eprintln!(
        "Q4 GPU (f16={use_f16}): file_mib={:.3} bits={:?} chunks={chunks} enc_passes={} dec1_passes={} dec2_passes={} peak_mib={:.2} retained_mib={:.2} emb_max_diff={emb_diff:.6} mask1_sign={:.3}% mask2_sign={:.3}% score1_diff={score1_diff:.6} score2_diff={score2_diff:.6} empty_rule_diff={empty_rule_diff:.6}",
        bytes.len() as f64 / (1024.0 * 1024.0),
        weights.tensor_bit_counts(),
        info.encoder_passes, dec1_none.passes, dec2.passes,
        info.peak_bytes as f64 / (1024.0 * 1024.0),
        info.retained_bytes as f64 / (1024.0 * 1024.0),
        agree1 * 100.0, agree2 * 100.0,
    );

    assert!(emb_diff < 3e-2, "emb_max_diff={emb_diff}");
    assert!(agree1 >= 0.999, "mask1 sign agreement {:.4}% < 99.9%", agree1 * 100.0);
    assert!(agree2 >= 0.999, "mask2 sign agreement {:.4}% < 99.9%", agree2 * 100.0);
    assert!(score1_diff <= 1e-2, "score1_diff={score1_diff}");
    assert!(score2_diff <= 1e-2, "score2_diff={score2_diff}");
}

#[test]
fn composed_region_stepping_staleness_and_drop() {
    let Ok(q4_path) = std::env::var("CAPY_MOBILESAM_Q4") else {
        eprintln!("skipping composed_region_stepping_staleness_and_drop: CAPY_MOBILESAM_Q4 unset");
        return;
    };
    let Ok(ref_path) = std::env::var("CAPY_MOBILESAM_REF") else {
        eprintln!("skipping composed_region_stepping_staleness_and_drop: CAPY_MOBILESAM_REF unset");
        return;
    };
    let fixture = load_ref(&ref_path);
    let extent = [fixture.w, fixture.h];
    let mut doc = paint_document(extent, "object network composed");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let i = ((y * fixture.w + x) * 3) as usize;
            [fixture.rgb[i], fixture.rgb[i + 1], fixture.rgb[i + 2], 255]
        }),
    );

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();

    let weights = Weights::from_bytes(&r.device, &std::fs::read(&q4_path).unwrap()).unwrap();
    prepare_for_weights(&r, &weights);
    assert_eq!(r.object_reading_status(), ReadingStatus::Empty);
    r.begin_object_reading(weights.clone(), [0, 0, fixture.w, fixture.h], None).unwrap();
    assert_eq!(r.object_reading_status(), ReadingStatus::Running);
    let running_bytes = r.object_reading_storage_bytes();
    let expected_retained = r.object_reading_info().unwrap().retained_bytes;
    assert!(running_bytes > expected_retained);
    assert!(running_bytes >= 28 << 20);
    assert!(!r.object_reading_ready());
    assert!(matches!(
        r.begin_object_answer(&DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }),
        Err(GpuRasterError::NotReady)
    ));

    let chunks = run_to_ready(&mut r);
    assert!(chunks >= 1);
    assert_eq!(r.object_reading_status(), ReadingStatus::Ready);
    assert!(r.object_reading_ready());
    assert_eq!(r.object_reading_storage_bytes(), expected_retained);
    assert!(expected_retained <= 12 << 20);

    let emb_gpu = match r.object_reading.as_ref().unwrap() {
        Runner(RunnerState::Ready(rd)) => read_activations(&r, &rd.emb),
        _ => unreachable!(),
    };
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);
    let dec = run_answer(&mut r, &DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    let m1_gpu = read_f32s(&r, &dec.masks);
    let agree1 = mask_sign_agree(&m1_gpu, &fixture.masks1);
    eprintln!(
        "Composed region ({}x{} -> {}, f16={}): chunks={chunks} emb_max_diff={emb_diff:.6} mask1_sign={:.3}% retained_mib={:.2}",
        fixture.w, fixture.h, IMG_SIZE, pipelines(&r.device).use_f16,
        agree1 * 100.0, expected_retained as f64 / (1024.0 * 1024.0),
    );
    assert!(emb_diff < 3e-2, "composed region emb diff {emb_diff}");
    assert!(agree1 >= 0.999, "composed region mask1 sign agreement {:.3}%", agree1 * 100.0);

    let marks_bytes: Vec<u8> = fixture.marks.iter().flat_map(|v| v.to_le_bytes()).collect();
    let marks_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network composed marks"),
        contents: &marks_bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let prev_bytes: Vec<u8> = fixture.prev_mask.iter().flat_map(|v| v.to_le_bytes()).collect();
    let prev_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network composed prev"),
        contents: &prev_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let dec_chain = run_answer(&mut r, &DecodeRequest {
        points: &fixture.pts,
        marks: Some(&marks_buf),
        previous_mask: Some(PreviousMask { buffer: &prev_buf, index: 0 }),
    }).unwrap();
    let m2_gpu = read_f32s(&r, &dec_chain.masks);
    let agree2 = mask_sign_agree(&m2_gpu, &fixture.masks2);
    assert!(agree2 >= 0.999, "chained prev-mask+marks sign agreement {:.3}%", agree2 * 100.0);

    let job_to_cancel = r.begin_object_answer(&DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    assert!(job_to_cancel.storage_bytes() > 0);
    let AnswerStep::Running(job_to_cancel) = r.step_object_answer(job_to_cancel).unwrap() else {
        panic!("expected answer job to take more than one step");
    };
    drop(job_to_cancel);

    let job_to_stale = r.begin_object_answer(&DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    let AnswerStep::Running(job_to_stale) = r.step_object_answer(job_to_stale).unwrap() else {
        panic!("expected answer job to take more than one step");
    };

    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [10, 20, 30, 255]));
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    assert!(matches!(r.step_object_answer(job_to_stale).unwrap(), AnswerStep::Stale));
    assert_eq!(r.object_reading_status(), ReadingStatus::Stale);
    assert!(!r.object_reading_ready());
    assert_eq!(r.step_object_reading().unwrap(), ReadingStatus::Stale);
    assert!(r.begin_object_answer(&DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).is_err());

    r.cancel_object_reading();
    assert_eq!(r.object_reading_status(), ReadingStatus::Empty);
    assert_eq!(r.object_reading_storage_bytes(), 0);
    assert!(r.object_reading_info().is_none());
}

#[test]
fn answer_interleaves_with_other_submissions() {
    let Ok(q4_path) = std::env::var("CAPY_MOBILESAM_Q4") else {
        eprintln!("skipping answer_interleaves_with_other_submissions: CAPY_MOBILESAM_Q4 unset");
        return;
    };
    let extent = [128u32, 96u32];
    let doc = paint_document(extent, "answer interleave");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    let weights = Weights::from_bytes(&r.device, &std::fs::read(&q4_path).unwrap()).unwrap();
    prepare_for_weights(&r, &weights);
    r.begin_object_reading(weights, [0, 0, extent[0], extent[1]], None).unwrap();
    run_to_ready(&mut r);

    let pts = [
        PromptPoint { x: 64.0, y: 48.0, label: 1 },
        PromptPoint { x: 16.0, y: 12.0, label: 0 },
    ];
    let job = r.begin_object_answer(&DecodeRequest { points: &pts, marks: None, previous_mask: None }).unwrap();
    let AnswerStep::Running(mut job) = r.step_object_answer(job).unwrap() else {
        panic!("expected answer to span multiple steps");
    };

    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let marker_buf = buffer(&r.device, 16, "interleaved marker");
    let mut second = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("interleaved submission") });
    second.clear_buffer(&marker_buf, 0, Some(16));
    {
        let order = order.clone();
        second.on_submitted_work_done(move || order.lock().unwrap().push("second"));
    }
    second.submit(&r.queue);
    let _ = r.device.wait_queue();
    assert_eq!(*order.lock().unwrap(), vec!["second"]);

    let mut steps = 1usize;
    let masks = loop {
        match r.step_object_answer(job).unwrap() {
            AnswerStep::Ready(masks) => break masks,
            AnswerStep::Running(next) => {
                steps += 1;
                job = next;
                if job.saturated() {
                    let _ = r.device.wait_queue();
                }
            }
            AnswerStep::Stale => panic!("unexpected stale answer"),
        }
    };
    let mut done_enc = CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("answer done marker") });
    done_enc.clear_buffer(&marker_buf, 0, Some(16));
    {
        let order = order.clone();
        done_enc.on_submitted_work_done(move || order.lock().unwrap().push("answer_done"));
    }
    done_enc.submit(&r.queue);
    let _ = r.device.wait_queue();

    assert!(steps >= 2, "expected multiple answer steps, got {steps}");
    assert_eq!(masks.size, IMG_SIZE / 4);
    assert_eq!(*order.lock().unwrap(), vec!["second", "answer_done"]);
}

#[test]
fn preprocess_area_and_subrect_matches_cpu() {
    let doc_ext = [1500u32, 700u32];
    let region = [100u32, 50u32, 1300u32, 600u32];
    let [rx, ry, src_w, src_h] = region;
    let pixel_at = |x: u32, y: u32| -> [u8; 4] {
        [
            ((x * 7 + y * 3) % 256) as u8,
            ((x * 5 + y * 11 + 40) % 256) as u8,
            ((x * 13 + y * 2 + 90) % 256) as u8,
            255,
        ]
    };
    let mut doc = paint_document(doc_ext, "object network area subrect");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(doc_ext, pixel_at));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipes = pipelines(&r.device).clone();
    prepare_keys(&r, &[PipeKey::PreprocessTile, PipeKey::FinalizeImage]);
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), doc_ext) }).unwrap();

    let [ww, hh] = scaled_valid_extent(src_w, src_h);
    assert_eq!(ww, IMG_SIZE);
    assert!(hh < IMG_SIZE);

    let eb = pipes.elem_bytes();
    let buf_a = buffer(&r.device, u64::from(IMG_SIZE) * u64::from(IMG_SIZE) * 16, "area a");
    let buf_b = buffer(&r.device, u64::from(IMG_SIZE) * u64::from(IMG_SIZE) * 4 * eb, "area b");
    let frame = r.artwork_frame.clone().unwrap();
    let mut capture = artwork::Capture::default();
    let mut encoder = CommandEncoder::new(&r.device, &Default::default());
    encoder.clear_buffer(&buf_a, 0, None);

    let mut ty0 = 0u32;
    while ty0 < src_h {
        let th = (src_h - ty0).min(PAGE_SIZE);
        let mut tx0 = 0u32;
        while tx0 < src_w {
            let tw = (src_w - tx0).min(PAGE_SIZE);
            let rect = PixelRect::new(rx + tx0, ry + ty0, rx + tx0 + tw, ry + ty0 + th);
            let tile = crate::test_support::query_ready(&mut r, &mut encoder, |r, encoder| {
                capture.region(r, frame.packet(doc_ext), rect, [PAGE_SIZE; 2], encoder)
            });
            let (dx0, dx1) = preprocess_dst_range(tx0, tw, src_w, ww, false);
            let (dy0, dy1) = preprocess_dst_range(ty0, th, src_h, hh, false);
            let params = Params {
                size: [IMG_SIZE, ww, hh, src_w | (src_h << 16)],
                aux: [tx0 | (ty0 << 16), tw | (th << 16), dx0 | (dy0 << 16), 0],
                ..Default::default()
            };
            pipes.encode(
                &r.device,
                &mut encoder,
                Dispatch {
                    key: PipeKey::PreprocessTile,
                    params,
                    inputs: [None, None, None],
                    output: &buf_a,
                    texture: Some(&tile.view),
                    groups: [(dx1 - dx0).div_ceil(8), (dy1 - dy0).div_ceil(8)],
                },
            );
            tx0 += tw;
        }
        ty0 += th;
    }
    pipes.encode(
        &r.device,
        &mut encoder,
        Dispatch {
            key: PipeKey::FinalizeImage,
            params: Params { size: [IMG_SIZE, ww, hh, IMG_SIZE << 16], ..Default::default() },
            inputs: [Some(&buf_a), None, None],
            output: &buf_b,
            texture: None,
            groups: [IMG_SIZE.div_ceil(8), IMG_SIZE.div_ceil(8)],
        },
    );
    r.uploads.finish(&encoder);
    encoder.submit(&r.queue);

    let gpu = read_activations(&r, &buf_b);
    let scale_x = src_w as f64 / ww as f64;
    let scale_y = src_h as f64 / hh as f64;
    let mean = [123.675f64, 116.28, 103.53];
    let std = [58.395f64, 57.12, 57.375];
    let mut max_err = 0.0f64;
    for &(dx, dy) in &[(0u32, 0u32), (150, 75), (383, 180), (IMG_SIZE - 1, hh - 1), (400, hh + 10)] {
        let base = ((dy * IMG_SIZE + dx) * 4) as usize;
        assert_eq!(gpu[base + 3], 0.0);
        if dx >= ww || dy >= hh {
            for c in 0..3 {
                max_err = max_err.max(f64::from(gpu[base + c]).abs());
            }
            continue;
        }
        let (sx0, sx1) = (f64::from(dx) * scale_x, f64::from(dx + 1) * scale_x);
        let (sy0, sy1) = (f64::from(dy) * scale_y, f64::from(dy + 1) * scale_y);
        let mut sum = [0.0f64; 3];
        let mut wsum = 0.0f64;
        for iy in (sy0.floor() as u32)..(sy1.ceil() as u32).min(src_h) {
            let wy = (f64::from(iy + 1).min(sy1) - f64::from(iy).max(sy0)).max(0.0);
            for ix in (sx0.floor() as u32)..(sx1.ceil() as u32).min(src_w) {
                let wx = (f64::from(ix + 1).min(sx1) - f64::from(ix).max(sx0)).max(0.0);
                let wt = wx * wy;
                let px = pixel_at(rx + ix, ry + iy);
                for c in 0..3 {
                    sum[c] += f64::from(px[c]) * wt;
                }
                wsum += wt;
            }
        }
        for c in 0..3 {
            let expected = (sum[c] / wsum - mean[c]) / std[c];
            max_err = max_err.max((f64::from(gpu[base + c]) - expected).abs());
        }
    }
    let tol = if pipes.use_f16 { 5e-3 } else { 1e-4 };
    assert!(max_err < tol, "area subrect preprocess max_err={max_err} (tol={tol})");
}

#[test]
fn f32_fallback_without_shader_f16() {
    let Ok(q4_path) = std::env::var("CAPY_MOBILESAM_Q4") else {
        eprintln!("skipping f32_fallback_without_shader_f16: CAPY_MOBILESAM_Q4 unset");
        return;
    };
    let Ok(ref_path) = std::env::var("CAPY_MOBILESAM_REF") else {
        eprintln!("skipping f32_fallback_without_shader_f16: CAPY_MOBILESAM_REF unset");
        return;
    };
    let fixture = load_ref(&ref_path);
    let mut r = WgpuRasterizer::native_headless_without(
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 },
        wgpu::Features::SHADER_F16,
    )
    .unwrap();
    assert!(!pipelines(&r.device).use_f16);
    let bytes = std::fs::read(&q4_path).expect("read weights");
    let weights = Weights::from_bytes(&r.device, &bytes).unwrap();
    prepare_for_weights(&r, &weights);
    begin_from_normalized(&mut r, weights, [0, 0, fixture.w, fixture.h], &fixture.x_pad);
    run_to_ready(&mut r);
    let info = r.object_reading_info().unwrap();
    let emb_gpu = match r.object_reading.as_ref().unwrap() {
        Runner(RunnerState::Ready(rd)) => read_activations(&r, &rd.emb),
        _ => unreachable!(),
    };
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);
    let dec1 = run_answer(&mut r, &DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    let m1 = read_f32s(&r, &dec1.masks);
    let s1 = read_f32s(&r, &dec1.scores);
    let agree1 = mask_sign_agree(&m1, &fixture.masks1);
    let score1_diff = max_abs_diff(&s1, &fixture.scores1);
    eprintln!(
        "F32 fallback Q4: retained_mib={:.2} emb_max_diff={emb_diff:.6} mask1_sign={:.3}% score1_diff={score1_diff:.6}",
        info.retained_bytes as f64 / (1024.0 * 1024.0), agree1 * 100.0,
    );
    assert!(emb_diff < 2e-2, "f32 fallback emb_diff={emb_diff}");
    assert!(agree1 >= 0.999, "f32 fallback mask1_sign={:.4}%", agree1 * 100.0);
    assert!(score1_diff <= 1e-2, "f32 fallback score1_diff={score1_diff}");
}

#[test]
fn cold_compile_runs_off_thread() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipes = pipelines(&r.device).collect(
        &r.device,
        [
            PipeKey::Dense { qkind: 3, act: ACT_NONE, res: RES_NONE, crop_in: false },
            PipeKey::PreprocessTile,
            PipeKey::FinalizeImage,
        ],
    );
    let t0 = std::time::Instant::now();
    assert!(!r.compilation.require(&pipes, crate::compile::Class::Visible));
    let nonblocking_us = t0.elapsed().as_secs_f64() * 1e6;
    assert!(nonblocking_us < 20_000.0, "require blocked calling thread for {nonblocking_us:.1} us");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !r.compilation.require(&pipes, crate::compile::Class::Visible) {
        assert!(std::time::Instant::now() < deadline, "background compilation timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    drop(r);

    let Ok(weights_path) = std::env::var("CAPY_MOBILESAM_BENCH") else {
        return;
    };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [128u32, 96u32];
    let doc = paint_document(extent, "cold compile");
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    let weights = Weights::from_bytes(&r.device, &std::fs::read(&weights_path).unwrap()).unwrap();

    r.begin_object_reading(weights, [0, 0, extent[0], extent[1]], None).unwrap();
    let tc = std::time::Instant::now();
    assert_eq!(r.step_object_reading().unwrap(), ReadingStatus::Running);
    assert!(tc.elapsed().as_secs_f64() * 1e6 < 20_000.0);
    run_to_ready(&mut r);

    let pts = [PromptPoint { x: 64.0, y: 48.0, label: 1 }];
    let mut job = r.begin_object_answer(&DecodeRequest { points: &pts, marks: None, previous_mask: None }).unwrap();
    let tc = std::time::Instant::now();
    let AnswerStep::Running(next) = r.step_object_answer(job).unwrap() else {
        panic!("expected cold answer to wait on off-thread compilation");
    };
    assert!(tc.elapsed().as_secs_f64() * 1e6 < 20_000.0);
    job = next;
    loop {
        match r.step_object_answer(job).unwrap() {
            AnswerStep::Ready(_) => break,
            AnswerStep::Running(next) => {
                job = next;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            AnswerStep::Stale => panic!("unexpected stale answer"),
        }
    }
}

fn drive_outline_map(
    r: &mut WgpuRasterizer,
    doc: &layer_core::Document,
    extent: [u32; 2],
    wish: &layer_render::OutlineMapWish,
) -> (layer_render::OutlineMap, u64) {
    use layer_render::CanvasRenderer;
    r.prepare_outline_map(Some(wish));
    let mut peak = 0u64;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        submit_ready(r, packet(doc.scene(), extent)).unwrap();
        peak = peak.max(r.outline_map_storage_bytes());
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(map) = r.take_outline_map() {
            return (map, peak);
        }
        assert!(std::time::Instant::now() < deadline, "outline map timed out");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn outline_map_matches_pytorch_reference() {
    let Ok(ref_path) = std::env::var("CAPY_MOBILESAM_REF") else {
        eprintln!("skipping outline_map_matches_pytorch_reference: CAPY_MOBILESAM_REF unset");
        return;
    };
    let outline_ref_path = std::path::Path::new(&ref_path).with_file_name("outline-reference.bin");
    let ref_bytes = std::fs::read(&outline_ref_path)
        .unwrap_or_else(|err| panic!("read outline reference at {}: {err}", outline_ref_path.display()));
    let ref_w = u32::from_le_bytes(ref_bytes[0..4].try_into().unwrap());
    let ref_h = u32::from_le_bytes(ref_bytes[4..8].try_into().unwrap());
    let ref_cells = &ref_bytes[8..];
    assert_eq!(ref_cells.len(), (ref_w * ref_h) as usize);

    let fixture = load_ref(&ref_path);
    assert_eq!([ref_w, ref_h], [fixture.ww, fixture.hh]);

    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    let weights = Weights::from_bytes(&r.device, &shipped_selection_weights()).unwrap();
    assert!(weights.has_outline());
    let eb = pipelines(&r.device).elem_bytes();
    let mut steps = VecDeque::new();
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, eb), true, [fixture.ww, fixture.hh]).unwrap();
    let mut keys = vec![PipeKey::MaskInPack];
    steps.iter().for_each(|step| step.push_keys(&mut keys));
    prepare_keys(&r, &keys);

    let mut job = Box::new(
        ReadingJob::new_outline_normalized(&r.device, weights, r.artwork_revision, [0, 0, fixture.w, fixture.h]).unwrap(),
    );
    let x_bytes: Vec<u8> = fixture.x_pad.iter().flat_map(|v| v.to_le_bytes()).collect();
    let src_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("outline test x_pad"),
        contents: &x_bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let mut encoder = CommandEncoder::new(&r.device, &Default::default());
    let pix = IMG_SIZE * IMG_SIZE;
    pipelines(&r.device).encode(
        &r.device,
        &mut encoder,
        Dispatch {
            key: PipeKey::MaskInPack,
            params: Params { size: [2, pix, 0, 0], ..Default::default() },
            inputs: [Some(&src_buf), None, None],
            output: job.scratch[1].as_ref().unwrap(),
            texture: None,
            groups: [pix.div_ceil(64), 1],
        },
    );
    encoder.submit(&r.queue);
    let _ = r.device.wait_queue();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        let (next, outcome) = r.step_reading_job(job, crate::compile::Class::Visible, "outline ref test");
        job = next;
        match outcome.unwrap() {
            Some(_) => {
                let _ = r.device.wait_queue();
                break;
            }
            None => {
                assert!(std::time::Instant::now() < deadline, "outline ref timed out");
                r.compilation.drive();
                if job.run.saturated() {
                    let _ = r.device.wait_queue();
                }
            }
        }
    }
    let n_bytes = (ref_w * ref_h) as usize;
    let raw = pollster::block_on(read_buffer_async(&r.device, &r.queue, job.scratch[0].as_ref().unwrap())).unwrap();
    let gpu_cells = &raw[..n_bytes];
    let over_6 = gpu_cells.iter().zip(ref_cells).filter(|(a, b)| a.abs_diff(**b) > 6).count();
    let max_diff = gpu_cells.iter().zip(ref_cells).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    let ratio = over_6 as f64 / n_bytes as f64;
    assert!(
        ratio <= 0.01,
        "outline map differs by > 6/255 on {:.3}% of cells (max_diff={max_diff}, f16={})",
        ratio * 100.0,
        pipelines(&r.device).use_f16
    );
}

#[test]
fn outline_map_off_center_non_square_crop_lands_on_disc_rim() {
    use layer_render::CanvasRenderer;
    let extent = [400u32, 300u32];
    let center = [250.0f32, 160.0f32];
    let radius = 60.0f32;
    let mut doc = paint_document(extent, "outline disc");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let d = (x as f32 + 0.5 - center[0]).hypot(y as f32 + 0.5 - center[1]);
            if d <= radius { [220, 60, 40, 255] } else { [245, 245, 245, 255] }
        }),
    );

    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();

    let region = [140u32, 80u32, 220u32, 160u32];
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region,
        paused: false,
    };
    let (outline, peak) = drive_outline_map(&mut r, &doc, extent, &wish);
    assert!(peak > 0);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert!(outline.map.covers_region(region));
    assert!(outline.map.sample(100.0, 160.0).is_none());
    assert!(outline.map.sample(380.0, 160.0).is_none());

    let mut max_err = 0.0f32;
    let mut min_peak = f32::INFINITY;
    for angle_deg in (0..360).step_by(30) {
        let a = (angle_deg as f32).to_radians();
        let mut best_val = -1.0f32;
        let mut best_r = 0.0f32;
        for step in 450..=750 {
            let rr = step as f32 * 0.1;
            let px = center[0] + rr * a.cos() - 0.5;
            let py = center[1] + rr * a.sin() - 0.5;
            let val = outline.map.sample(px, py).expect("inside crop");
            if val > best_val {
                best_val = val;
                best_r = rr;
            }
        }
        min_peak = min_peak.min(best_val);
        max_err = max_err.max((best_r - radius).abs());
    }
    assert!(min_peak > 0.25, "disc rim response too weak: {min_peak}");
    assert!(max_err <= 1.5, "disc rim peak error {max_err} > 1.5 px");
}

#[test]
fn outline_map_drop_frees_buffers_and_leaves_paint_selection_reading_untouched() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline lifecycle");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if (x as f32 - 64.0).hypot(y as f32 - 48.0) <= 30.0 { [200, 80, 60, 255] } else { [240, 240, 240, 255] }
        }),
    );

    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();

    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let wish = layer_render::OutlineMapWish { source: source.clone(), region: [0, 0, extent[0], extent[1]], paused: false };

    let (_before_map, peak_before) = drive_outline_map(&mut r, &doc, extent, &wish);
    assert!(peak_before > 0);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert_eq!(r.object_reading_status(), ReadingStatus::Empty);

    r.prepare_outline_map(None);
    r.prepare_object_reading(Some(&source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while r.object_reading_status() != ReadingStatus::Ready {
        crate::test_support::submit_settled(&mut r, packet(doc.scene(), extent));
        r.compilation.drive();
        assert!(std::time::Instant::now() < deadline, "paint reading timed out");
    }
    let reading_info = r.object_reading_info().unwrap();
    let reading_bytes = r.object_reading_storage_bytes();
    assert!(reading_bytes > 0);

    let crop_wish = layer_render::OutlineMapWish { source: source.clone(), region: [8, 8, 112, 80], paused: false };
    let (_after_map, peak_after) = drive_outline_map(&mut r, &doc, extent, &crop_wish);
    assert!(peak_after > 0);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert_eq!(r.object_reading_status(), ReadingStatus::Ready);
    assert_eq!(r.object_reading_info(), Some(reading_info));
    assert_eq!(r.object_reading_storage_bytes(), reading_bytes);

    let drop_wish = layer_render::OutlineMapWish { source: source.clone(), region: [4, 4, 120, 88], paused: false };
    r.prepare_outline_map(Some(&drop_wish));
    let mut saw_running = false;
    for _ in 0..20 {
        submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
        if r.outline_map_storage_bytes() > 0 {
            saw_running = true;
            break;
        }
        r.compilation.drive();
    }
    assert!(saw_running, "outline map job should allocate buffers while running");

    let paused_wish = layer_render::OutlineMapWish { paused: true, ..drop_wish.clone() };
    r.prepare_outline_map(Some(&paused_wish));
    let paused_bytes = r.outline_map_storage_bytes();
    assert!(paused_bytes > 0, "pausing keeps the outline job");
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    assert!(r.take_outline_map().is_none(), "paused wish does not advance or complete");

    r.prepare_outline_map(None);
    assert_eq!(r.outline_map_storage_bytes(), 0, "dropping wish halfway frees every outline buffer");
    assert_eq!(r.object_reading_status(), ReadingStatus::Ready);
    assert_eq!(r.object_reading_info(), Some(reading_info));

    let stripped = strip_outline_tensors(&shipped_selection_weights());
    let mut r_old = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r_old.load_object_weights(Arc::from(stripped)).unwrap();
    assert!(r_old.object_weights_loaded());
    assert!(!r_old.factory.object_weights().unwrap().has_outline());
    submit_ready(&mut r_old, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    r_old.prepare_outline_map(Some(&wish));
    for _ in 0..4 {
        submit_ready(&mut r_old, packet(doc.scene(), extent)).unwrap();
    }
    assert_eq!(r_old.outline_map_storage_bytes(), 0);
    assert!(r_old.take_outline_map().is_none());
    assert!(r_old.snap_selection_available(extent));

    r_old.prepare_object_reading(Some(&source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while r_old.object_reading_status() != ReadingStatus::Ready {
        crate::test_support::submit_settled(&mut r_old, packet(doc.scene(), extent));
        r_old.compilation.drive();
        assert!(std::time::Instant::now() < deadline, "paint reading with old weights timed out");
    }
}

#[test]
fn refused_paint_reading_tile_parks_without_asking_for_frames_or_submitting() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 128u32];
    let mut doc = paint_document(extent, "refused paint tile");
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let _ = r.device.wait_queue();
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "settled terms={:?}", r.outstanding_terms());

    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |_, _| [200, 80, 60, 255]),
    );
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    r.prepare_object_reading(Some(&source));

    let used = r.scene_tiers.display.used();
    r.scene_tiers.display.set_limit(used, 0);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        r.prefetch_object_reading(false).unwrap();
        r.compilation.drive();
        let _ = r.device.wait_queue();
        let parked = matches!(
            &r.object_reading,
            Some(Runner(RunnerState::Running(job)))
                if matches!(job.run.pipelines_ready(&r.compilation, crate::startup::OTHER), Ok(true))
                    && matches!(job.run.steps.front(), Some(super::steps::Step::PreprocessTile { .. }))
                    && !matches!(job.wait, crate::frame_demand::UnitWait::Reclaim(..))
        );
        if parked {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "timed out reaching refused tile");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    r.prefetch_object_reading(false).unwrap();
    let _ = r.device.wait_queue();

    assert_eq!(r.object_reading_info().unwrap().completed_passes, 0);
    assert_eq!(
        r.object_reading_outstanding(),
        None,
        "refused tile with nothing retiring must leave reading demand quiet"
    );
    assert_eq!(
        r.next_frame(),
        layer_render::FrameDemand::Wait,
        "refused tile with nothing retiring must leave frame demand quiet: terms={:?}",
        r.outstanding_terms()
    );
    let passes_before = r.metrics.command_passes;
    let uploads_before = r.metrics.source_upload_submissions;
    r.prefetch_object_reading(false).unwrap();
    assert_eq!(r.step_object_reading().unwrap(), ReadingStatus::Running);
    assert_eq!(r.metrics.command_passes, passes_before);
    assert_eq!(r.metrics.source_upload_submissions, uploads_before);

    r.scene_tiers.display.set_limit(used + 256 * 1024 * 1024, 0);
    assert_eq!(
        r.object_reading_outstanding(),
        Some(crate::frame_demand::Outstanding::Runnable),
        "releasing display room wakes the parked reading"
    );
}

#[test]
fn ready_outline_map_demands_frame_work_until_taken() {
    use layer_render::CanvasRenderer;
    let extent = [64u32, 64u32];
    let mut doc = paint_document(extent, "ready outline demand");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 32 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.outline_map_ready.is_none() {
        assert!(std::time::Instant::now() < deadline, "outline map never reached ready slot");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    assert_eq!(
        r.next_frame(),
        layer_render::FrameDemand::Work,
        "in-process renderer must demand a frame while a finished map waits in outline_map_ready"
    );
    assert!(r.take_outline_map().is_some());
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait);
}

#[test]
fn refused_outline_map_tile_ends_as_done_and_frees_buffers() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 128u32];
    let mut doc = paint_document(extent, "refused outline tile");
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let _ = r.device.wait_queue();

    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |_, _| [200, 80, 60, 255]),
    );
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));

    let used = r.scene_tiers.display.used();
    r.scene_tiers.display.set_limit(used, 0);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    for _ in 0..400 {
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.wait_queue();
        if r.outline_map_storage_bytes() == 0 && r.outline_map_outstanding().is_none() {
            break;
        }
        if r.outline_map_outstanding().is_none() && r.outline_map_storage_bytes() > 0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "timed out reaching refused outline tile");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        r.outline_map_storage_bytes(),
        0,
        "hard tile refusal on optional outline map must end as Done and free buffers"
    );
    assert_eq!(r.outline_map_outstanding(), None);
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait);
    r.step_object_prefetch().unwrap();
    assert_eq!(r.outline_map_storage_bytes(), 0);
}

#[test]
fn outline_pack_compile_failure_disables_only_outline_map_not_paint_selection() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline pack fail");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if (x as f32 - 64.).hypot(y as f32 - 48.) <= 30. { [200, 80, 60, 255] } else { [240, 240, 240, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    r.prepare_object_reading(Some(&source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.object_reading_status() != ReadingStatus::Ready {
        assert!(std::time::Instant::now() < deadline, "paint reading timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let reading_info = r.object_reading_info().unwrap();
    let reading_bytes = r.object_reading_storage_bytes();
    assert!(reading_bytes > 0);

    let broken = crate::Deferred::pipeline(|_| -> crate::Compilation<wgpu::ComputePipeline> {
        crate::Compilation::Failed(crate::deferred::Failure {
            message: "injected outline pack compile failure".into(),
            transient: false,
        })
    });
    pipelines(&r.device).cache.lock().unwrap().insert(PipeKey::OutlinePack, broken);

    let wish = layer_render::OutlineMapWish {
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));
    let fail_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !(r.outline_map_outstanding().is_none() && r.outline_map_storage_bytes() == 0) {
        assert!(std::time::Instant::now() < fail_deadline, "timed out settling outline pack compile failure");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    assert_eq!(r.outline_map_outstanding(), None);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert!(r.take_outline_map().is_none());
    assert_eq!(
        r.object_reading_status(),
        ReadingStatus::Ready,
        "OutlinePack failure must keep Paint selection reading ready"
    );
    assert_eq!(r.object_reading_info(), Some(reading_info));
    assert_eq!(r.object_reading_storage_bytes(), reading_bytes);
    assert!(
        r.snap_selection_available(extent),
        "OutlinePack failure must not disable Paint selection or color snapping"
    );
    let answer = run_answer(
        &mut r,
        &DecodeRequest {
            points: &[PromptPoint { x: 64., y: 48., label: 1 }],
            marks: None,
            previous_mask: None,
        },
    )
    .unwrap();
    assert!(!read_f32s(&r, &answer.scores).is_empty());

    let other_wish = layer_render::OutlineMapWish {
        source,
        region: [8, 8, 112, 80],
        paused: false,
    };
    r.prepare_outline_map(Some(&other_wish));
    assert_eq!(r.outline_map_outstanding(), None, "failed OutlinePack must not retry outline maps in this session");
    r.step_object_prefetch().unwrap();
    assert_eq!(r.outline_map_storage_bytes(), 0);
}

#[test]
fn outline_map_admission_counts_capture_page_and_holds_reservation() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline memory admission");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 64 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    r.prepare_object_reading(Some(&source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.object_reading_status() != ReadingStatus::Ready {
        assert!(std::time::Instant::now() < deadline, "paint reading timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }

    let sizes = super::reading::ReadingSizes::for_elem(pipelines(&r.device).elem_bytes());
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let required = sizes.outline_peak() + capture_page;
    let budget = r.factory.memory_budget().clone();
    let headroom = budget.import_headroom_bytes();
    assert!(headroom > required, "test requires headroom > {required}, got {headroom}");
    let pressure = budget.admit_import(headroom - (required - 4096)).unwrap();

    let wish = layer_render::OutlineMapWish {
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));
    r.step_object_prefetch().unwrap();
    assert_eq!(
        r.outline_map_storage_bytes(),
        0,
        "headroom below outline_peak + capture_page must refuse starting the outline map"
    );
    assert_eq!(r.outline_map_outstanding(), None);
    assert_eq!(r.object_reading_status(), ReadingStatus::Ready);

    drop(pressure);
    let wish2 = layer_render::OutlineMapWish {
        source,
        region: [4, 4, 120, 88],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish2));
    r.step_object_prefetch().unwrap();
    assert!(r.outline_map_storage_bytes() > 0, "with room restored, outline map allocates");
    assert!(!r.outline_map_in_flight(), "first step before OutlinePack compiles submits nothing");
    assert!(
        budget.snapshot().reserved_bytes >= required,
        "running outline map must hold its budget reservation of at least {required} bytes, got {}",
        budget.snapshot().reserved_bytes
    );
    r.prepare_outline_map(None);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert_eq!(
        budget.snapshot().reserved_bytes,
        0,
        "cancelling before anything was submitted frees its budget reservation at once"
    );

    r.prepare_outline_map(Some(&wish2));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        assert!(std::time::Instant::now() < deadline, "outline map never submitted neural compute");
        r.step_object_prefetch().unwrap();
        let on_neural = matches!(
            &r.outline_map_job,
            Some(super::reading::OutlineJob {
                state: super::reading::OutlineState::Running(job),
                ..
            }) if job.completed_passes > 1
        );
        if on_neural && r.outline_map_in_flight() {
            if r.outline_map_outstanding() == Some(crate::frame_demand::Outstanding::Runnable) {
                r.step_object_prefetch().unwrap();
            }
            break;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    r.prepare_outline_map(None);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert!(
        budget.snapshot().reserved_bytes >= required,
        "cancelling with GPU work outstanding must hold its reservation until completion, got {}",
        budget.snapshot().reserved_bytes
    );
    let _ = r.device.wait_queue();
    let release_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while budget.snapshot().reserved_bytes != 0 {
        assert!(
            std::time::Instant::now() < release_deadline,
            "completed cancelled GPU work must release its budget reservation, left {}",
            budget.snapshot().reserved_bytes
        );
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    r.prepare_outline_map(Some(&wish2));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        assert!(std::time::Instant::now() < deadline, "outline map never reached Readback");
        r.step_object_prefetch().unwrap();
        if matches!(
            &r.outline_map_job,
            Some(super::reading::OutlineJob { state: super::reading::OutlineState::Readback(..), .. })
        ) {
            break;
        }
        r.compilation.drive();
        if !r.object_prefetch_runnable() {
            let _ = r.device.poll(wgpu::PollType::Poll);
        }
    }
    let reserved_in_readback = budget.snapshot().reserved_bytes;
    let arrived_early = r.outline_map_readback_ready();
    assert!(
        arrived_early || reserved_in_readback >= required,
        "readback must keep reservation counted until mapping ends, got {reserved_in_readback}"
    );
    let _ = r.device.wait_queue();
    let finish_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !r.outline_map_readback_ready() {
        assert!(std::time::Instant::now() < finish_deadline, "readback mapping did not end");
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        budget.snapshot().reserved_bytes,
        0,
        "mapping completion must release reservation before delivery"
    );
    assert!(r.take_outline_map().is_some());
}

#[test]
fn outline_map_pan_with_tight_budget_waits_for_cancelled_reservation_and_finishes() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline pan tight budget");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 64 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.set_preparation_wake(Arc::new(|| {}));
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    r.prepare_object_reading(Some(&source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.object_reading_status() != ReadingStatus::Ready {
        assert!(std::time::Instant::now() < deadline, "paint reading timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let sizes = super::reading::ReadingSizes::for_elem(pipelines(&r.device).elem_bytes());
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let required = sizes.outline_peak() + capture_page;
    let budget = r.factory.memory_budget().clone();
    let headroom = budget.import_headroom_bytes();
    assert!(headroom > required + required / 2);
    let _pressure = budget.admit_import(headroom - (required + required / 2)).unwrap();

    let wish_a = layer_render::OutlineMapWish {
        source: source.clone(),
        region: [4, 4, 120, 88],
        paused: false,
    };
    let wish_b = layer_render::OutlineMapWish {
        source,
        region: [0, 0, 120, 88],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish_a));
    loop {
        assert!(std::time::Instant::now() < deadline, "wish A never submitted neural compute");
        r.step_object_prefetch().unwrap();
        let on_neural = matches!(
            &r.outline_map_job,
            Some(super::reading::OutlineJob {
                state: super::reading::OutlineState::Running(job),
                ..
            }) if job.completed_passes > 1
        );
        if on_neural && r.outline_map_in_flight() {
            if r.outline_map_outstanding() == Some(crate::frame_demand::Outstanding::Runnable) {
                r.step_object_prefetch().unwrap();
            }
            break;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }

    let Some(super::reading::OutlineJob { state: super::reading::OutlineState::Running(job), .. }) = &r.outline_map_job else { panic!("wish A is not running") };
    let retiring = job.reservation.clone();
    r.prepare_outline_map(Some(&wish_b));
    assert_eq!(
        r.outline_map_outstanding(),
        Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Gpu)),
        "new wish while cancelled job still holds reservation must wait on GPU"
    );
    assert!(
        r.outline_map_in_flight(),
        "retiring cancelled outline map reservation must count as in flight"
    );
    assert_eq!(
        r.host_frame_demand(),
        layer_render::FrameDemand::Wait,
        "retiring cancelled outline map reservation must not demand host frames"
    );
    r.step_object_prefetch().unwrap();
    assert!(
        !matches!(&r.outline_map_job, Some(super::reading::OutlineJob { state: super::reading::OutlineState::Done, .. })),
        "new wish behind our own retiring reservation must not be marked Done"
    );
    drop(retiring);

    let map = loop {
        assert!(std::time::Instant::now() < deadline, "wish B did not finish after wish A's reservation freed");
        if let Some(map) = r.take_outline_map() {
            break map;
        }
        assert!(
            r.outline_map_outstanding().is_some(),
            "wish B stopped without producing a map"
        );
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if !r.object_prefetch_runnable() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    assert!(map.map.covers_region(wish_b.region));
}

#[test]
fn outline_map_device_loss_clears_paused_running_and_readback_states() {
    use layer_render::CanvasRenderer;
    let extent = [64u32, 64u32];
    let mut doc = paint_document(extent, "outline device loss");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 32 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let view = layer_render::ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let wish = layer_render::OutlineMapWish { source, region: [0, 0, extent[0], extent[1]], paused: false };

    for mode in ["running", "paused", "readback"] {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::F32,
        })
        .unwrap();
        r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
        crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
        r.prepare_outline_map(Some(&wish));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        if mode == "readback" {
            while !r.outline_map_in_flight() || r.outline_map_storage_bytes() == 0 || r.outline_map_storage_bytes() > 1024 * 1024 {
                assert!(std::time::Instant::now() < deadline, "did not reach readback state");
                r.step_object_prefetch().unwrap();
                r.compilation.drive();
                let _ = r.device.poll(wgpu::PollType::Poll);
            }
        } else {
            while r.outline_map_storage_bytes() == 0 {
                assert!(std::time::Instant::now() < deadline, "did not reach running state");
                r.step_object_prefetch().unwrap();
                r.compilation.drive();
            }
            if mode == "paused" {
                r.prepare_outline_map(Some(&layer_render::OutlineMapWish { paused: true, ..wish.clone() }));
            }
        }
        assert!(r.outline_map_storage_bytes() > 0, "{mode}: expected allocated buffers before loss");

        r.factory.on_device_lost()("Canvas GPU stopped (Unknown): test".into());
        let _ = r.poll_pending(view);
        assert_eq!(r.outline_map_storage_bytes(), 0, "{mode}: device loss must release outline map buffers");
        assert_eq!(r.outline_map_outstanding(), None, "{mode}: device loss must leave demand quiet");
        assert!(r.take_outline_map().is_none(), "{mode}: device loss must yield no reply");
        assert!(r.outline_map_wish.is_none(), "{mode}: device loss must drop the wish");

        r.prepare_outline_map(Some(&wish));
        assert!(r.outline_map_wish.is_none(), "{mode}: lost device must ignore new wishes");
        assert_eq!(r.outline_map_storage_bytes(), 0);
        assert_eq!(r.outline_map_outstanding(), None);
    }
}

#[test]
fn outline_map_completes_from_frame_demand_and_completion_wakes_only() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline demand driven");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if (x as f32 - 64.).hypot(y as f32 - 48.) <= 30. { [220, 60, 40, 255] } else { [245, 245, 245, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = wake_tx.send(()); }));
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    while wake_rx.try_recv().is_ok() {}
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait);

    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work, "first wish must demand work");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut wakes = 0usize;
    let map = loop {
        assert!(std::time::Instant::now() < deadline, "demand-driven outline map timed out (wakes={wakes})");
        if let Some(map) = r.take_outline_map() {
            break map;
        }
        if r.next_frame() == layer_render::FrameDemand::Work {
            r.step_object_prefetch().unwrap();
            continue;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            wake_rx.recv_timeout(remaining).is_ok(),
            "renderer went quiet without a wake before outline map arrived"
        );
        wakes += 1;
        while wake_rx.try_recv().is_ok() {}
    };
    assert!(wakes > 0, "expected completion/compile wakes to drive the outline map");
    assert!(map.map.covers_region([0, 0, extent[0], extent[1]]));
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait);
}

#[test]
fn paused_outline_map_keeps_step_cursor_across_frames_then_resumes() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "outline pause cursor");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if (x as f32 - 64.).hypot(y as f32 - 48.) <= 30. { [220, 60, 40, 255] } else { [245, 245, 245, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));

    let running_cursor = |r: &WgpuRasterizer| match r.outline_map_job.as_ref().map(|j| &j.state) {
        Some(super::reading::OutlineState::Running(job)) => Some(job.completed_passes),
        _ => None,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while running_cursor(&r).is_none_or(|passes| passes == 0) {
        assert!(std::time::Instant::now() < deadline, "did not reach running step");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let paused = layer_render::OutlineMapWish { paused: true, ..wish.clone() };
    r.prepare_outline_map(Some(&paused));
    let _ = r.device.wait_queue();
    let cursor = running_cursor(&r).expect("paused job stays Running");
    assert!(cursor > 0);
    assert_eq!(r.outline_map_outstanding(), None);

    for _ in 0..5 {
        submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
        let _ = r.device.wait_queue();
        assert_eq!(running_cursor(&r), Some(cursor), "paused job must not advance across frames with completions");
        assert!(r.take_outline_map().is_none());
    }

    r.prepare_outline_map(Some(&wish));
    let (map, _) = drive_outline_map(&mut r, &doc, extent, &wish);
    assert!(map.map.covers_region([0, 0, extent[0], extent[1]]));
    assert_eq!(r.outline_map_storage_bytes(), 0);
}

#[test]
fn outline_map_handles_tiny_1x3_and_3x1_crops_65536_refusal_and_f32_without_f16() {
    use layer_render::CanvasRenderer;
    let extent = [64u32, 64u32];
    let mut doc = paint_document(extent, "tiny crops");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x == 10 && y == 10 { [20, 20, 20, 255] } else { [245, 245, 245, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    let weights_bytes: Arc<[u8]> = Arc::from(shipped_selection_weights());
    r.load_object_weights(weights_bytes.clone()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let weights = r.factory.object_weights().unwrap();
    assert!(matches!(
        ReadingJob::new_outline_normalized(&r.device, weights, 0, [0, 0, 65536, 16]),
        Err(GpuRasterError::InvalidExtent)
    ));
    assert_eq!(layer_render::small_shape(1, 3, layer_render::OUTLINE_MAP_SIDE), [256, 768]);
    assert_eq!(layer_render::small_shape(3, 1, layer_render::OUTLINE_MAP_SIDE), [768, 256]);
    for region in [[10, 10, 1, 3], [10, 10, 3, 1]] {
        let wish = layer_render::OutlineMapWish {
            source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
            region,
            paused: false,
        };
        r.prepare_outline_map(Some(&wish));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !matches!(r.outline_map_job.as_ref().map(|j| &j.state), Some(super::reading::OutlineState::Done)) {
            assert!(std::time::Instant::now() < deadline, "tiny crop {region:?} timed out");
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
        }
        let _ = r.take_outline_map();
        assert_eq!(r.outline_map_storage_bytes(), 0);
    }

    let disc_extent = [200u32, 160u32];
    let center = [100.0f32, 80.0f32];
    let radius = 45.0f32;
    let mut disc_doc = paint_document(disc_extent, "f32 outline disc");
    placement::set_source(
        &mut disc_doc,
        layer_core::color::source::rgba8_source(disc_extent, |x, y| {
            if (x as f32 + 0.5 - center[0]).hypot(y as f32 + 0.5 - center[1]) <= radius {
                [220, 60, 40, 255]
            } else {
                [245, 245, 245, 255]
            }
        }),
    );
    let mut r_f32 = WgpuRasterizer::native_headless_without(
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 },
        wgpu::Features::SHADER_F16,
    )
    .unwrap();
    assert!(!pipelines(&r_f32.device).use_f16);
    r_f32.load_object_weights(weights_bytes).unwrap();
    crate::test_support::submit_settled(&mut r_f32, FramePacket { reset_layers: true, ..packet(disc_doc.scene(), disc_extent) });
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: disc_doc.snapshot(), scope: SceneScope::All },
        region: [20, 10, 160, 140],
        paused: false,
    };
    let (outline, peak) = drive_outline_map(&mut r_f32, &disc_doc, disc_extent, &wish);
    assert!(peak > 0);
    assert_eq!(r_f32.outline_map_storage_bytes(), 0);
    let mut best_val = -1.0f32;
    let mut best_r = 0.0f32;
    for step in 300..=600 {
        let rr = step as f32 * 0.1;
        let val = outline.map.sample(center[0] + rr - 0.5, center[1] - 0.5).unwrap();
        if val > best_val { best_val = val; best_r = rr; }
    }
    assert!(best_val > 0.25, "f32 outline map rim too weak: {best_val}");
    assert!((best_r - radius).abs() <= 1.5, "f32 outline map rim error: best_r={best_r}");
}

#[test]
fn quiet_prefetch_steps_trim_decoded_tiles_without_demanding_display_retention_frames() {
    use layer_render::CanvasRenderer;
    let extent = [3072u32, 3072u32];
    let mut doc = paint_document(extent, "quiet prefetch retention");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let (dx, dy) = (x as i32 - 1536, y as i32 - 1536);
            if dx * dx + dy * dy <= 700 * 700 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }
        }),
    );
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(512 << 20),
        override_bytes: Some(512 << 20),
        ..Default::default()
    });
    let mut r = crate::memory::memory_tests::renderer_in_budget(
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 },
        layer_core::DeviceMemoryFacts { budget_bytes: Some(512 << 20), unified: true, ..Default::default() },
        budget,
    )
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    let mut frame = FramePacket { reset_layers: true, ..packet(doc.scene(), extent) };
    let scale = 512.0 / extent[0] as f32;
    frame.view.width_px = 512;
    frame.view.height_px = 512;
    frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);
    let _ = r.device.wait_queue();

    let decoded_tiles_bytes = u64::from((extent[0] / PAGE_SIZE) * (extent[1] / PAGE_SIZE))
        * crate::scene::sources::NORMALIZED_PAGE_BYTES;
    assert!(
        r.memory.retention_limit() < decoded_tiles_bytes,
        "display retention limit ({}) must be smaller than decoded tiles ({decoded_tiles_bytes})",
        r.memory.retention_limit()
    );

    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut steps = 0usize;
    let map = loop {
        assert!(std::time::Instant::now() < deadline, "quiet prefetch retention test timed out after {steps} steps");
        if let Some(map) = r.take_outline_map() {
            break map;
        }
        assert!(
            r.outline_map_outstanding().is_some(),
            "outline map stopped without producing a map after {steps} steps"
        );
        r.step_object_prefetch().unwrap();
        steps += 1;
        let terms = r.outstanding_terms();
        assert!(
            !terms.contains(&("display retention", crate::frame_demand::Outstanding::Runnable)),
            "step {steps}: quiet prefetch left display retention runnable: {terms:?}"
        );
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if !r.object_prefetch_runnable() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    assert!(map.map.covers_region([0, 0, extent[0], extent[1]]));
    assert_eq!(r.outline_map_storage_bytes(), 0);
}

#[test]
fn outline_map_waits_for_resized_canvas_frame_without_resending_wish() {
    use layer_render::CanvasRenderer;
    let initial = [512u32, 512u32];
    let mut doc = paint_document(initial, "outline resize initial");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(initial, |x, _| if x < 256 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), initial) });

    let enlarged = [640u32, 512u32];
    let mut resized = paint_document(enlarged, "outline resize enlarged");
    placement::set_source(
        &mut resized,
        layer_core::color::source::rgba8_source(enlarged, |x, _| if x < 320 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: resized.snapshot(), scope: SceneScope::All },
        region: [0, 0, enlarged[0], enlarged[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));

    assert_eq!(r.outline_map_outstanding(), None, "demand must wait until the renderer has the wished canvas size");
    r.step_object_prefetch().unwrap();
    assert!(r.outline_map_job.is_none(), "a wish waiting for a resized frame must not become Done");
    assert_eq!(r.outline_map_storage_bytes(), 0);

    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(resized.scene(), enlarged) }).unwrap();
    let _ = r.device.wait_queue();
    assert!(
        r.outline_map_outstanding().is_some() || r.outline_map_ready.is_some(),
        "matching resized frame must make the pending wish eligible"
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let map = loop {
        assert!(std::time::Instant::now() < deadline, "outline map after resize timed out");
        if let Some(map) = r.take_outline_map() {
            break map;
        }
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    };
    assert!(map.map.covers_region([0, 0, enlarged[0], enlarged[1]]));

    let invalid = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: resized.snapshot(), scope: SceneScope::All },
        region: [0, 0, enlarged[0] + 64, enlarged[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&invalid));
    r.step_object_prefetch().unwrap();
    assert!(
        matches!(&r.outline_map_job, Some(super::reading::OutlineJob { state: super::reading::OutlineState::Done, .. })),
        "real out-of-bounds refusal with matching canvas size must stay Done"
    );
    assert_eq!(r.outline_map_outstanding(), None);
}

#[test]
fn paint_selection_contact_pauses_quiet_reading_prefetch_while_pending_answer_stays_eligible() {
    use layer_render::CanvasRenderer;
    let extent = [128u32, 96u32];
    let mut doc = paint_document(extent, "paint contact gate");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 64 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    r.prepare_object_reading(Some(&source));

    let mut dab = crate::layer_tests::dab([1.; 4]);
    dab.radii = [12.; 2];
    dab.flow = 1.;
    dab.hardness = 1.;
    let contact = layer_render::SelectionPaint {
        id: 1,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.,
        gray: 0.5,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        gradient: None,
        dabs: vec![dab],
        enclosed: None,
        finish: false,
        restart: false,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !r.paint_selection(&contact).unwrap() {
        assert!(std::time::Instant::now() < deadline, "selection_paint compilation timed out");
        r.compilation.drive();
    }
    while !r.compilation.is_idle() {
        assert!(std::time::Instant::now() < deadline, "compilation did not idle");
        r.compilation.drive();
    }

    assert_eq!(r.object_reading_outstanding(), None, "held Paint selection contact must pause quiet prefetch");
    r.step_object_prefetch().unwrap();
    assert!(r.object_reading.is_none(), "step_object_prefetch must not start reading while Paint contact is held");
    assert_eq!(
        r.snap_reading_demand(&source, extent),
        Some(crate::frame_demand::Outstanding::Runnable),
        "an actual pending Snap answer stays eligible"
    );

    r.cancel_selection_paint();
    assert_eq!(
        r.object_reading_outstanding(),
        Some(crate::frame_demand::Outstanding::Runnable),
        "releasing Paint contact resumes quiet reading prefetch"
    );
}

#[test]
fn outline_map_is_not_handed_out_after_device_loss_before_poll_pending() {
    use layer_render::CanvasRenderer;
    let extent = [64u32, 64u32];
    let mut doc = paint_document(extent, "outline loss before poll_pending");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, _| if x < 32 { [220, 60, 40, 255] } else { [240, 240, 240, 255] }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let wish = layer_render::OutlineMapWish {
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [0, 0, extent[0], extent[1]],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.outline_map_ready.is_none() {
        assert!(std::time::Instant::now() < deadline, "outline map did not become ready");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }

    r.factory.on_device_lost()("Canvas GPU stopped (Unknown): test".into());
    assert!(
        r.take_outline_map().is_none(),
        "a ready outline map must not be handed out after device loss before poll_pending"
    );
    assert!(r.outline_map_ready.is_none());
}

fn strip_outline_tensors(bytes: &[u8]) -> Vec<u8> {
    let header = Weights::parse_header(bytes).unwrap();
    let names_off = header.names_offset();
    let pool = &bytes[names_off..names_off + header.names_bytes];
    let mut names = Vec::new();
    let mut dir = Vec::new();
    let mut kept = 0u32;
    for i in 0..header.tensor_count {
        let base = 24 + i * 24;
        let u = |k: usize| u32::from_le_bytes(bytes[base + k * 4..base + k * 4 + 4].try_into().unwrap());
        let (noff, nlen, bits, doff, soff, count) = (u(0), u(1), u(2), u(3), u(4), u(5));
        let name = &pool[noff as usize..(noff + nlen) as usize];
        if name.starts_with(b"outline_decoder.") {
            continue;
        }
        let new_noff = names.len() as u32;
        names.extend_from_slice(name);
        for v in [new_noff, nlen, bits, doff, soff, count] {
            dir.extend_from_slice(&v.to_le_bytes());
        }
        kept += 1;
    }
    let new_names_off = 24 + dir.len();
    let new_payload_off = (new_names_off + names.len() + 7) & !7;
    let pad = new_payload_off - (new_names_off + names.len());
    let mut out = Vec::with_capacity(new_payload_off + header.payload_words * 4);
    out.extend_from_slice(&MAGIC);
    for v in [FORMAT_VERSION, kept, names.len() as u32, new_payload_off as u32, header.payload_words as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&dir);
    out.extend_from_slice(&names);
    out.resize(out.len() + pad, 0);
    out.extend_from_slice(&bytes[header.payload_offset..]);
    out
}

#[test]
fn retired_reservation_marker_clears_only_after_budget_can_readmit() {
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(256 << 20),
        override_bytes: Some(256 << 20),
        ..Default::default()
    });
    let size = budget.import_headroom_bytes();
    assert!(size > 0);
    let check = budget.admit_covered_import(size).expect("fits once");
    assert!(budget.admit_covered_import(size).is_none(), "must not fit twice");
    drop(check);

    let (tx, rx) = std::sync::mpsc::channel::<super::reading::ReservationHold>();
    let dropper = std::thread::spawn(move || {
        while let Ok(hold) = rx.recv() {
            drop(hold);
        }
    });
    for round in 0..4000usize {
        let reservation = budget.admit_covered_import(size).expect("budget free at start of round");
        let (hold, retired) = super::reading::hold_reservation(reservation);
        tx.send(hold).unwrap();
        while retired.strong_count() > 0 {
            std::hint::spin_loop();
        }
        let next = budget.admit_covered_import(size);
        assert!(
            next.is_some(),
            "round {round}: marker cleared before reservation bytes were released back to budget"
        );
        drop(next);
    }
    drop(tx);
    dropper.join().unwrap();
}
